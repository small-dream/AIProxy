//! Server-Sent Events (SSE) response passthrough.
//!
//! ## Scope
//!
//! Historically every HTTP response was read to completion in
//! `upstream::build_upstream_response_from_hyper` before a single byte was
//! returned to the client, which made SSE / long-lived streaming responses
//! unusable (P0-4). This module adds the **minimal** streaming path:
//!
//! - Only responses whose `Content-Type` media type is `text/event-stream`
//!   are streamed. Every other response keeps the existing full-buffer path
//!   (including the >20 MiB spool).
//! - Only requests for which the response stage is guaranteed not to mutate
//!   the response are streamed: no matching response rewrite rule, no
//!   matching response script rule, no response-stage breakpoint rule and no
//!   response-stage throttle selection. [`response_mode_for_request`] makes
//!   this decision conservatively before the upstream request is sent; anything
//!   that could need the full body (or the whole request/response pipeline
//!   order of rewrite → session → breakpoint → throttle) stays buffered so the
//!   existing semantics are unchanged.
//! - The streamed body is tee'd into the usual 20 MiB capture buffer (first
//!   `MAX_CAPTURED_BODY_BYTES` bytes are kept, the rest is counted and marked
//!   truncated), the per-chunk idle timeout (`ResponseBodyReadIdle`) is
//!   enforced while streaming, trailers are forwarded downstream, and the h1
//!   upstream connection lifetime (pooled lease / direct driver) is bound to
//!   the response body instead of the request handler.
//!
//! Because headers are returned to the client as soon as the upstream head
//! arrives, a body-read failure after that point can only abort the downstream
//! stream (the client already has the headers). Buffered responses keep their
//! existing "mid-body error becomes 502 before any bytes are sent" behaviour.
//! The terminal session record for a streamed response is emitted when the
//! body ends (or is dropped early); the pending record was already emitted
//! before forwarding.

use crate::*;
use bytes::Bytes;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// Why a response must stay on the full-buffer path.
///
/// A `BufferForMutation` reason is logged whenever an SSE response is skipped
/// because of it, so "why did my SSE wait for the whole stream?" is
/// diagnosable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResponseMode {
    /// Buffer the complete body: a response-stage rewrite / script /
    /// breakpoint / throttle (or a HEAD request) may need it.
    BufferForMutation(&'static str),
    /// No response-stage transformation applies; SSE responses may stream.
    Passthrough,
}

impl ResponseMode {
    pub(crate) fn is_passthrough(self) -> bool {
        matches!(self, Self::Passthrough)
    }
}

/// Result of forwarding a request upstream.
pub(crate) enum ForwardedResponse {
    /// Full body read via the existing buffer/spool path.
    Buffered(UpstreamResponse),
    /// SSE body still connected to the upstream; see [`StreamingUpstreamResponse`].
    Streaming(StreamingUpstreamResponse),
}

/// Decide whether a request is allowed to use the SSE passthrough path.
///
/// Conservative by design: if *any* response-stage rule that could observe or
/// change the response matches the request, we buffer the full body and run
/// the existing response pipeline. The gate mirrors the matching logic used by
/// the response pipeline (`active_rewrite_rules_for_snapshot`,
/// `active_script_rules_for_stage`, `should_break` and
/// `throttle_selection_matches_stage`) so it can only be *more* conservative,
/// never less.
pub(crate) fn response_mode_for_request(
    request: &ParsedProxyRequest,
    workspace_id: &str,
    rule_snapshot: &RuntimeRuleSnapshot,
    script_manager: &Option<Arc<ScriptManager>>,
    breakpoint_manager: &Option<Arc<BreakpointManager>>,
    throttle_selection: &Option<ThrottleRuntimeSelection>,
) -> ResponseMode {
    // HEAD responses carry no body; keep them on the buffered path so the
    // existing Content-Length preservation logic is untouched.
    if request.method == http::Method::HEAD {
        return ResponseMode::BufferForMutation("head_request");
    }
    if response_rewrite_matches(rule_snapshot, workspace_id, request) {
        return ResponseMode::BufferForMutation("response_rewrite_rule");
    }
    if response_script_matches(script_manager, workspace_id, request) {
        return ResponseMode::BufferForMutation("response_script_rule");
    }
    if let Some(manager) = breakpoint_manager {
        if manager.should_break(
            &BreakpointStage::Response,
            request.method.as_str(),
            request.url.as_str(),
        ) {
            return ResponseMode::BufferForMutation("response_breakpoint_rule");
        }
    }
    if let Some(selection) = throttle_selection {
        if throttle_selection_matches_stage(selection, "response") {
            return ResponseMode::BufferForMutation("response_throttle");
        }
    }
    ResponseMode::Passthrough
}

/// Mirrors `rules::active_rewrite_rules_for_snapshot(..., "response", ...)`
/// (which is private to the rules module) using only pub(crate) helpers.
fn response_rewrite_matches(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> bool {
    let now = chrono::Utc::now();
    snapshot.rewrite.iter().any(|compiled| {
        let rule = &compiled.rule;
        rule.enabled
            && compiled.expires_at.is_none_or(|deadline| deadline > now)
            && rule.workspace_id == workspace_id
            && rule_stage_matches(&rule.r#match.stage, "response")
            && method_matches(&rule.r#match.methods, &request.method)
            && compiled
                .host_lock
                .as_deref()
                .is_none_or(|locked| locked.eq_ignore_ascii_case(&request.host))
            && match rule.r#match.match_type.as_deref() {
                Some("regex") => compiled
                    .compiled_match
                    .as_ref()
                    .is_some_and(|regex| regex.is_match(request.url.as_str())),
                Some(SESSION_REWRITE_MATCH_TYPE) => compiled
                    .session_url
                    .as_ref()
                    .is_some_and(|expected| session_rewrite_url_matches(expected, &request.url)),
                _ => pattern_matches(
                    &rule.r#match.url_pattern,
                    request.url.as_str(),
                    rule.r#match.match_type.as_deref(),
                ),
            }
    })
}

/// Mirrors `rules::active_script_rules_for_stage(..., "response", ...)`.
fn response_script_matches(
    script_manager: &Option<Arc<ScriptManager>>,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> bool {
    let Some(manager) = script_manager else {
        return false;
    };
    let rules = manager.compiled_rules();
    rules.iter().any(|compiled| {
        let rule = &compiled.rule;
        rule.enabled
            && rule.workspace_id == workspace_id
            && rule_stage_matches(&rule.r#match.stage, "response")
            && method_matches(&rule.r#match.methods, &request.method)
            && match rule.r#match.match_type.as_deref() {
                Some("regex") => compiled
                    .compiled_match
                    .as_ref()
                    .is_some_and(|regex| regex.is_match(request.url.as_str())),
                _ => pattern_matches(
                    &rule.r#match.url_pattern,
                    request.url.as_str(),
                    rule.r#match.match_type.as_deref(),
                ),
            }
    })
}

/// Whether `headers` declare an SSE response (`text/event-stream`, ignoring
/// parameters such as `; charset=utf-8` and surrounding whitespace).
pub(crate) fn is_event_stream_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/event-stream"))
}

/// Whether this upstream response is eligible for the SSE streaming path.
///
/// Rejects bodyless responses (HEAD, 1xx, 204, 304) even when a buggy upstream
/// sends an SSE content type on them.
pub(crate) fn is_streamable_sse_response(
    request_method: &http::Method,
    status: StatusCode,
    headers: &HeaderMap,
) -> bool {
    if *request_method == http::Method::HEAD
        || status.is_informational()
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED
    {
        return false;
    }
    is_event_stream_content_type(headers)
}

/// `true` when the upstream response should be returned as a live stream.
/// `mode` is the pre-forwarding gate result ([`response_mode_for_request`]).
pub(crate) fn should_stream_response(
    response: &hyper::Response<hyper::body::Incoming>,
    request_method: &http::Method,
    mode: ResponseMode,
) -> bool {
    mode.is_passthrough()
        && is_streamable_sse_response(request_method, response.status(), response.headers())
}

/// Upstream SSE response whose body has not been read yet.
///
/// The body keeps the upstream connection alive: for h1, `h1_lifetime` holds
/// the pooled connection lease (or the direct connection-driver guard) until
/// the stream ends. Dropping this value before the body is consumed drops that
/// lifetime, which evicts/aborts the upstream connection.
pub(crate) struct StreamingUpstreamResponse {
    pub(crate) status_code: StatusCode,
    pub(crate) response_headers: HeaderMap,
    pub(crate) connect_ms: u128,
    pub(crate) connection_reused: Option<bool>,
    pub(crate) connection_wait_ms: Option<u128>,
    pub(crate) dns_ms: u128,
    pub(crate) request_send_ms: Option<u128>,
    pub(crate) tls_ms: Option<u128>,
    pub(crate) waiting_ms: u128,
    pub(crate) via_upstream_proxy: Option<bool>,
    /// Start of the body-read timing window (response head arrival).
    pub(crate) response_read_started_at: Instant,
    pub(crate) body: hyper::body::Incoming,
    pub(crate) h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
}

/// How a streamed response ended. Sent once over the oneshot channel when the
/// body reaches EOF, errors, or is dropped (client disconnect / shutdown).
pub(crate) struct StreamOutcome {
    /// First `MAX_CAPTURED_BODY_BYTES` bytes of the streamed body.
    pub(crate) body: Vec<u8>,
    /// Total bytes received from upstream (may exceed `body.len()`).
    pub(crate) body_size_bytes: usize,
    pub(crate) body_truncated: bool,
    /// `true` only when the upstream body reached a clean EOF.
    pub(crate) completed: bool,
    /// Body-read error (upstream reset / idle timeout), when one occurred.
    pub(crate) error: Option<String>,
    /// Trailers received before EOF, if any (also forwarded downstream).
    pub(crate) trailers: Option<Vec<ProxyHeaderEntry>>,
}

/// Frames buffered between the independent upstream pump and the client body.
/// Small enough that a stalled reader is detected promptly; large enough to
/// decouple normal SSE flush bursts from hyper's downstream polling.
const STREAM_CHANNEL_CAPACITY: usize = 16;

type StreamFrame = http_body::Frame<Bytes>;

/// Client-facing body backed by an **independent** upstream pump task.
///
/// The pump owns the upstream `Incoming` body, the capture buffer and the h1
/// connection lifetime. It reads frames continuously and feeds a bounded
/// channel. This is deliberate: previously the idle timer lived in
/// `StreamingBody::poll_frame`, so when a client kept its socket open but
/// stopped reading, hyper stopped polling the response body and the timeout
/// never ran — pinning the upstream connection / pool lease indefinitely.
///
/// With the pump:
/// - upstream silence is detected even when nobody polls the client body;
/// - a full downstream channel (client not reading) is bounded by the same
///   idle ceiling and terminates the stream;
/// - the timeout path drops the un-finished h1 lifetime, releasing the pooled
///   lease / aborting the direct driver before the terminal outcome is sent;
/// - dropping the client body closes the channel and makes the pump finish as
///   a client disconnect (`client_closed`).
pub(crate) struct StreamingBody {
    receiver: mpsc::Receiver<StreamFrame>,
    fatal_error: Arc<Mutex<Option<String>>>,
    finished: bool,
}

impl StreamingBody {
    pub(crate) fn new(
        body: hyper::body::Incoming,
        h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
        completion: oneshot::Sender<StreamOutcome>,
    ) -> Self {
        let idle_ceiling = crate::timeout_for(crate::TimeoutKind::ResponseBodyReadIdle);
        Self::new_with_idle_ceiling(body, h1_lifetime, completion, idle_ceiling)
    }

    /// Explicit-ceiling constructor: lets tests exercise the mid-stream idle
    /// timeout deterministically without mutating the process-global timeout
    /// override slots (which other parallel tests also arm).
    pub(crate) fn new_with_idle_ceiling(
        body: hyper::body::Incoming,
        h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
        completion: oneshot::Sender<StreamOutcome>,
        idle_ceiling: Duration,
    ) -> Self {
        let (tx, receiver) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let fatal_error = Arc::new(Mutex::new(None));
        tokio::spawn(pump_stream(
            body,
            h1_lifetime,
            tx,
            Some(completion),
            idle_ceiling,
            Arc::clone(&fatal_error),
        ));
        Self {
            receiver,
            fatal_error,
            finished: false,
        }
    }
}

impl http_body::Body for StreamingBody {
    type Data = Bytes;
    type Error = String;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, String>>> {
        let this = self.get_mut();
        if this.finished {
            return Poll::Ready(None);
        }
        if let Some(error) = this
            .fatal_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            this.finished = true;
            return Poll::Ready(Some(Err(error)));
        }
        match this.receiver.poll_recv(cx) {
            Poll::Ready(Some(frame)) => Poll::Ready(Some(Ok(frame))),
            Poll::Ready(None) => {
                this.finished = true;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.finished
    }

    fn size_hint(&self) -> http_body::SizeHint {
        // Unknown length: downstream framing is re-derived by hyper (chunked
        // for HTTP/1.1, DATA frames + END_STREAM for HTTP/2).
        http_body::SizeHint::default()
    }
}

impl Drop for StreamingBody {
    fn drop(&mut self) {
        // Dropping the receiver closes the channel; `pump_stream` observes
        // `tx.closed()` / a failed reserve and records `client_closed`.
    }
}

fn capture_stream_data(
    capture: &mut Vec<u8>,
    body_size_bytes: &mut usize,
    body_truncated: &mut bool,
    data: &Bytes,
) {
    if capture.len() < MAX_CAPTURED_BODY_BYTES {
        let remaining = MAX_CAPTURED_BODY_BYTES - capture.len();
        capture.extend_from_slice(&data[..remaining.min(data.len())]);
    }
    *body_size_bytes = body_size_bytes.saturating_add(data.len());
    if *body_size_bytes > MAX_CAPTURED_BODY_BYTES {
        *body_truncated = true;
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_stream_pump(
    h1_lifetime: &mut Option<crate::upstream::H1StreamLifetime>,
    completion: &mut Option<oneshot::Sender<StreamOutcome>>,
    capture: &mut Vec<u8>,
    body_size_bytes: usize,
    body_truncated: bool,
    trailers: &mut Option<Vec<ProxyHeaderEntry>>,
    fatal_error: &Arc<Mutex<Option<String>>>,
    completed: bool,
    error: Option<String>,
) {
    let clean = completed && error.is_none();
    if let Some(error) = error.as_ref() {
        *fatal_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error.clone());
    }
    if let Some(lifetime) = h1_lifetime.take() {
        if clean {
            lifetime.finish();
        } else {
            // Dropping un-finished closes/evicts pooled connections and aborts
            // direct connection drivers before the session task is notified.
            drop(lifetime);
        }
    }
    if let Some(tx) = completion.take() {
        let _ = tx.send(StreamOutcome {
            body: std::mem::take(capture),
            body_size_bytes,
            body_truncated,
            completed: clean,
            error,
            trailers: trailers.take(),
        });
    }
}

/// Owns the upstream connection and reads it independently of downstream
/// polling. See [`StreamingBody`] for the timeout/cancellation contract.
async fn pump_stream(
    mut inner: hyper::body::Incoming,
    mut h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
    tx: mpsc::Sender<StreamFrame>,
    mut completion: Option<oneshot::Sender<StreamOutcome>>,
    idle_ceiling: Duration,
    fatal_error: Arc<Mutex<Option<String>>>,
) {
    use http_body_util::BodyExt;

    let mut capture: Vec<u8> = Vec::new();
    let mut body_size_bytes = 0usize;
    let mut body_truncated = false;
    let mut trailers: Option<Vec<ProxyHeaderEntry>> = None;
    let mut timeout_at = Box::pin(tokio::time::sleep_until(
        tokio::time::Instant::now() + idle_ceiling,
    ));

    loop {
        // Reserve downstream capacity first. If the client stops reading and
        // the bounded channel fills, this wait is bounded by the idle ceiling
        // and does not depend on hyper polling the client body.
        let permit = tokio::select! {
            biased;
            _ = timeout_at.as_mut() => {
                let message = format!(
                    "response stream consumer stalled for {}s",
                    idle_ceiling.as_secs()
                );
                finish_stream_pump(
                    &mut h1_lifetime,
                    &mut completion,
                    &mut capture,
                    body_size_bytes,
                    body_truncated,
                    &mut trailers,
                    &fatal_error,
                    false,
                    Some(message),
                );
                return;
            }
            _ = tx.closed() => {
                finish_stream_pump(
                    &mut h1_lifetime,
                    &mut completion,
                    &mut capture,
                    body_size_bytes,
                    body_truncated,
                    &mut trailers,
                    &fatal_error,
                    false,
                    None,
                );
                return;
            }
            result = tx.clone().reserve_owned() => match result {
                Ok(permit) => permit,
                Err(_) => {
                    finish_stream_pump(
                        &mut h1_lifetime,
                        &mut completion,
                        &mut capture,
                        body_size_bytes,
                        body_truncated,
                        &mut trailers,
                        &fatal_error,
                        false,
                        None,
                    );
                    return;
                }
            },
        };

        let frame_result = tokio::select! {
            biased;
            _ = timeout_at.as_mut() => {
                let message = format!(
                    "response body idle timed out after {}s",
                    idle_ceiling.as_secs()
                );
                // The fatal error is delivered through the shared slot when
                // the client body is next polled; never block the pump on a
                // full downstream channel to deliver it.
                drop(permit);
                finish_stream_pump(
                    &mut h1_lifetime,
                    &mut completion,
                    &mut capture,
                    body_size_bytes,
                    body_truncated,
                    &mut trailers,
                    &fatal_error,
                    false,
                    Some(message),
                );
                return;
            }
            _ = tx.closed() => {
                drop(permit);
                finish_stream_pump(
                    &mut h1_lifetime,
                    &mut completion,
                    &mut capture,
                    body_size_bytes,
                    body_truncated,
                    &mut trailers,
                    &fatal_error,
                    false,
                    None,
                );
                return;
            }
            frame = inner.frame() => frame,
        };

        match frame_result {
            Some(Ok(frame)) => {
                // Any upstream progress (and the successful delivery to the
                // client-side channel below) resets the idle ceiling.
                timeout_at
                    .as_mut()
                    .reset(tokio::time::Instant::now() + idle_ceiling);
                match frame.into_data() {
                    Ok(data) => {
                        capture_stream_data(
                            &mut capture,
                            &mut body_size_bytes,
                            &mut body_truncated,
                            &data,
                        );
                        // `OwnedPermit::send` is synchronous. If the receiver
                        // closed concurrently the next loop iteration detects
                        // it through `tx.closed()` / `reserve_owned` and
                        // records a client disconnect.
                        let _ = permit.send(http_body::Frame::data(data));
                    }
                    Err(frame) => match frame.into_trailers() {
                        Ok(trailers_frame) => {
                            let names = trailers_frame
                                .keys()
                                .map(|name| name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ");
                            tracing::debug!(
                                trailer_count = trailers_frame.len(),
                                trailer_names = %names,
                                event = "upstream_response_trailers_forwarded",
                                "forwarding streamed response trailers to the client"
                            );
                            trailers = Some(build_header_entries_from_map(&trailers_frame));
                            let _ = permit.send(http_body::Frame::trailers(trailers_frame));
                        }
                        // An unrecognised frame kind carries nothing we can
                        // forward; drop the reserved slot and continue.
                        Err(_) => drop(permit),
                    },
                }
            }
            Some(Err(error)) => {
                drop(permit);
                let message = format!("read hyper response frame: {error}");
                finish_stream_pump(
                    &mut h1_lifetime,
                    &mut completion,
                    &mut capture,
                    body_size_bytes,
                    body_truncated,
                    &mut trailers,
                    &fatal_error,
                    false,
                    Some(message),
                );
                return;
            }
            None => {
                drop(permit);
                finish_stream_pump(
                    &mut h1_lifetime,
                    &mut completion,
                    &mut capture,
                    body_size_bytes,
                    body_truncated,
                    &mut trailers,
                    &fatal_error,
                    true,
                    None,
                );
                return;
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn event_stream_media_type_ignores_parameters_and_case() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("Text/Event-Stream; charset=utf-8"),
        );
        assert!(is_event_stream_content_type(&headers));

        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        assert!(!is_event_stream_content_type(&headers));
    }

    #[test]
    fn bodyless_sse_responses_are_not_streamable() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream; charset=utf-8"),
        );
        assert!(is_streamable_sse_response(
            &http::Method::GET,
            StatusCode::OK,
            &headers
        ));
        assert!(!is_streamable_sse_response(
            &http::Method::HEAD,
            StatusCode::OK,
            &headers
        ));
        assert!(!is_streamable_sse_response(
            &http::Method::GET,
            StatusCode::NO_CONTENT,
            &headers
        ));
        assert!(!is_streamable_sse_response(
            &http::Method::GET,
            StatusCode::NOT_MODIFIED,
            &headers
        ));
    }
}
