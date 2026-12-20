//! Server-Sent Events (SSE) and gRPC response passthrough.
//!
//! ## Scope
//!
//! Historically every HTTP response was read to completion in
//! `upstream::build_upstream_response_from_hyper` before a single byte was
//! returned to the client, which made SSE / long-lived streaming responses
//! unusable (P0-4). This module adds the **minimal** streaming path:
//!
//! - SSE and gRPC stream when no matching rule needs the whole response.
//!   Both support header rewrites and throttling. Only SSE can perform
//!   incremental field rewrites. All other responses stay buffered.
//! - The streamed body is tee'd into the usual 20 MiB capture buffer (first
//!   `MAX_CAPTURED_BODY_BYTES` bytes are kept, the rest is counted and marked
//!   truncated), the idle timeout (`ResponseBodyReadIdle`, or `GrpcIdle` for
//!   both RPC directions) is enforced, trailers are forwarded downstream, and the h1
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

use crate::request_stream::GrpcActivity;
use crate::*;
use bytes::Bytes;
use std::collections::VecDeque;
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
    /// Buffer the complete body: a response-stage script / breakpoint /
    /// whole-body rewrite (or a HEAD request) may need it.
    BufferForMutation(&'static str),
    /// SSE and gRPC may stream; response header rewrites and response-stage
    /// throttling still apply, but the response body itself is not rewritten.
    Passthrough,
    /// SSE responses may stream while matching response-body field rewrites
    /// transform each event incrementally (and response headers are
    /// pre-cleaned before the head is sent).
    StreamingBodyRewrite,
}

impl ResponseMode {
    pub(crate) fn allows_streaming(self) -> bool {
        matches!(self, Self::Passthrough | Self::StreamingBodyRewrite)
    }

    pub(crate) fn has_body_rewrite(self) -> bool {
        matches!(self, Self::StreamingBodyRewrite)
    }
}

/// Result of forwarding a request upstream.
pub(crate) enum ForwardedResponse {
    /// Full body read via the existing buffer/spool path.
    Buffered(UpstreamResponse),
    /// Body still connected to the upstream; see [`StreamingUpstreamResponse`].
    Streaming(StreamingUpstreamResponse),
}

/// Decide whether a request is allowed to use the streaming passthrough path.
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
    if response_script_matches(script_manager, workspace_id, request) {
        return ResponseMode::BufferForMutation("response_script_rule");
    }
    if let Some(manager) = breakpoint_manager
        && manager.should_break(
            &BreakpointStage::Response,
            request.method.as_str(),
            request.url.as_str(),
        )
    {
        return ResponseMode::BufferForMutation("response_breakpoint_rule");
    }
    // Response-stage throttle is stream-safe: latency/packet loss are handled
    // before the head is sent and bandwidth shaping wraps the live body.
    let _ = throttle_selection;
    match crate::streaming_response_rewrite_kind(rule_snapshot, workspace_id, request) {
        crate::StreamingRewriteKind::RequiresFullBody => {
            ResponseMode::BufferForMutation("response_rewrite_rule")
        }
        crate::StreamingRewriteKind::BodyFields => ResponseMode::StreamingBodyRewrite,
        crate::StreamingRewriteKind::HeaderOnly | crate::StreamingRewriteKind::None => {
            ResponseMode::Passthrough
        }
    }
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

/// Whether this upstream response is eligible for streaming.
///
/// Rejects bodyless responses (HEAD, 1xx, 204, 304) even when a buggy upstream
/// sends a streaming content type on them.
pub(crate) fn is_streamable_response(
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
    is_event_stream_content_type(headers) || crate::grpc_live::is_grpc(headers)
}

/// `true` when the upstream response should be returned as a live stream.
/// `mode` is the pre-forwarding gate result ([`response_mode_for_request`]).
pub(crate) fn should_stream_response<B: http_body::Body>(
    response: &hyper::Response<B>,
    request_method: &http::Method,
    mode: ResponseMode,
    request_id: &str,
) -> bool {
    if !mode.allows_streaming()
        || !is_streamable_response(request_method, response.status(), response.headers())
    {
        return false;
    }
    if crate::grpc_live::is_grpc(response.headers()) {
        // Trailers-only RPCs must end on the initial HEADERS. A live body
        // wrapper would falsely imply DATA could follow the status.
        if http_body::Body::is_end_stream(response.body()) {
            return false;
        }
        if mode.has_body_rewrite() {
            tracing::info!(
                event = "response_streaming_skipped",
                request_id = %request_id,
                reason = "grpc_body_rewrite",
                "response_streaming_skipped"
            );
            return false;
        }
    } else if mode.has_body_rewrite()
        && crate::has_non_identity_content_encoding(response.headers())
    {
        tracing::info!(
            event = "response_streaming_skipped",
            request_id = %request_id,
            reason = "compressed_sse_body_rewrite",
            "response_streaming_skipped"
        );
        return false;
    }
    true
}

/// Upstream streaming response whose body has not been read yet.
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
    /// Sanitized trailers received before EOF, kept as raw HeaderMap values
    /// (captured for the session; forwarded downstream only when the client
    /// supports them).
    pub(crate) trailers: Option<HeaderMap>,
    /// Response-stage rewrite traces finalized when the stream ends/aborts.
    pub(crate) rewrite_traces: Vec<RewriteTrace>,
    /// `true` when an SSE event exceeded the rewrite buffer limit and parsing
    /// stopped (remaining bytes were passed through unchanged).
    pub(crate) sse_event_size_exceeded: bool,
}

/// Options for a streamed response body.
pub(crate) struct StreamingBodyOptions {
    pub(crate) grpc_activity: Option<GrpcActivity>,
    pub(crate) grpc_tap: Option<crate::grpc_live::GrpcLiveTap>,
    /// Optional incremental SSE response rewriter (header rewrites already
    /// applied by the caller; body field rewrites run per event here).
    pub(crate) rewriter: Option<StreamingResponseRewrite>,
    /// Whether upstream trailers may be forwarded on the wire (HTTP/2 always;
    /// HTTP/1.1 only when the client negotiated `TE: trailers` and the
    /// upstream declared the trailer names).
    pub(crate) forward_trailers: bool,
    /// HTTP/1.1 only: trailer names allowed by the response's `Trailer`
    /// declaration (hyper refuses to emit undeclared trailers on h1).
    pub(crate) trailer_allowlist: Option<Vec<String>>,
    /// Download pacing rate in kbps applied inside the pump (0 = no shaping).
    /// Pacing sleeps are intentionally separate from the downstream stall
    /// timeout so a slow-but-reading client is never marked stalled.
    pub(crate) download_kbps: u32,
    pub(crate) request_id: String,
}

impl Default for StreamingBodyOptions {
    fn default() -> Self {
        Self {
            grpc_activity: None,
            grpc_tap: None,
            rewriter: None,
            forward_trailers: true,
            trailer_allowlist: None,
            download_kbps: 0,
            request_id: String::new(),
        }
    }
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
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new(
        body: hyper::body::Incoming,
        h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
        completion: oneshot::Sender<StreamOutcome>,
    ) -> Self {
        let idle_ceiling = crate::timeout_for(crate::TimeoutKind::ResponseBodyReadIdle);
        Self::new_with_options_and_idle_ceiling(
            body,
            h1_lifetime,
            completion,
            StreamingBodyOptions::default(),
            idle_ceiling,
        )
    }

    pub(crate) fn new_with_options(
        body: hyper::body::Incoming,
        h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
        completion: oneshot::Sender<StreamOutcome>,
        options: StreamingBodyOptions,
    ) -> Self {
        let idle_ceiling = crate::timeout_for(crate::TimeoutKind::ResponseBodyReadIdle);
        Self::new_with_options_and_idle_ceiling(
            body,
            h1_lifetime,
            completion,
            options,
            idle_ceiling,
        )
    }

    /// Explicit-ceiling constructor: lets tests exercise the mid-stream idle
    /// timeout deterministically without mutating the process-global timeout
    /// override slots (which other parallel tests also arm).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new_with_idle_ceiling(
        body: hyper::body::Incoming,
        h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
        completion: oneshot::Sender<StreamOutcome>,
        idle_ceiling: Duration,
    ) -> Self {
        Self::new_with_options_and_idle_ceiling(
            body,
            h1_lifetime,
            completion,
            StreamingBodyOptions::default(),
            idle_ceiling,
        )
    }

    pub(crate) fn new_with_options_and_idle_ceiling(
        body: hyper::body::Incoming,
        h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
        completion: oneshot::Sender<StreamOutcome>,
        options: StreamingBodyOptions,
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
            options,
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
    grpc_tap: &mut Option<crate::grpc_live::GrpcLiveTap>,
) {
    if let Some(tap) = grpc_tap {
        tap.push(data);
    }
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
    trailers: &mut Option<HeaderMap>,
    fatal_error: &Arc<Mutex<Option<String>>>,
    rewriter: &mut Option<StreamingResponseRewrite>,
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
    let (rewrite_traces, sse_event_size_exceeded) = match rewriter.take() {
        Some(rewriter) => {
            let exceeded = rewriter.size_exceeded();
            (rewriter.into_traces(), exceeded)
        }
        None => (Vec::new(), false),
    };
    if let Some(tx) = completion.take() {
        let _ = tx.send(StreamOutcome {
            body: std::mem::take(capture),
            body_size_bytes,
            body_truncated,
            completed: clean,
            error,
            trailers: trailers.take(),
            rewrite_traces,
            sse_event_size_exceeded,
        });
    }
}

fn combine_stream_outputs(outputs: Vec<Bytes>) -> Bytes {
    if outputs.is_empty() {
        return Bytes::new();
    }
    if outputs.len() == 1 {
        return outputs.into_iter().next().unwrap_or_default();
    }
    let mut buffer = Vec::new();
    for output in outputs {
        buffer.extend_from_slice(&output);
    }
    Bytes::from(buffer)
}

enum PendingOutput {
    Data(Bytes),
    Trailers(HeaderMap),
}

fn enqueue_paced_data(queue: &mut VecDeque<PendingOutput>, data: Bytes, download_kbps: u32) {
    if data.is_empty() {
        return;
    }
    if download_kbps == 0 {
        queue.push_back(PendingOutput::Data(data));
        return;
    }
    let mut offset = 0usize;
    while offset < data.len() {
        let len = (data.len() - offset).min(crate::THROTTLE_CHUNK_BYTES);
        queue.push_back(PendingOutput::Data(data.slice(offset..offset + len)));
        offset += len;
    }
}

/// Owns the upstream connection and reads it independently of downstream
/// polling. See [`StreamingBody`] for the timeout/cancellation contract.
///
/// Download throttling is paced here rather than by wrapping the client body:
/// the pace sleep is not governed by the downstream-stall idle timeout, so a
/// slow rate cannot falsely terminate a client that is still reading.
async fn pump_stream(
    mut inner: hyper::body::Incoming,
    mut h1_lifetime: Option<crate::upstream::H1StreamLifetime>,
    tx: mpsc::Sender<StreamFrame>,
    mut completion: Option<oneshot::Sender<StreamOutcome>>,
    idle_ceiling: Duration,
    fatal_error: Arc<Mutex<Option<String>>>,
    options: StreamingBodyOptions,
) {
    use http_body_util::BodyExt;

    let mut rewriter = options.rewriter;
    let mut grpc_tap = options.grpc_tap;
    let grpc_activity = options.grpc_activity;
    if let Some(activity) = &grpc_activity {
        activity.touch();
    }
    let forward_trailers = options.forward_trailers;
    let trailer_allowlist = options.trailer_allowlist;
    let download_kbps = options.download_kbps;
    let request_id = options.request_id;
    let mut capture: Vec<u8> = Vec::new();
    let mut body_size_bytes = 0usize;
    let mut body_truncated = false;
    let mut trailers: Option<HeaderMap> = None;
    let mut pending_output: VecDeque<PendingOutput> = VecDeque::new();
    let mut pending_input: Bytes = Bytes::new();
    let mut upstream_done = false;
    let mut logged_output_size_exceeded = false;
    let mut timeout_at = Box::pin(tokio::time::sleep_until(
        tokio::time::Instant::now() + idle_ceiling,
    ));

    loop {
        if upstream_done && pending_output.is_empty() {
            // Flush any final unpadded gRPC-Web text quantum before the
            // completion task releases this call's live timeline.
            drop(grpc_tap);
            finish_stream_pump(
                &mut h1_lifetime,
                &mut completion,
                &mut capture,
                body_size_bytes,
                body_truncated,
                &mut trailers,
                &fatal_error,
                &mut rewriter,
                true,
                None,
            );
            return;
        }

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
                    &mut rewriter,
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
                    &mut rewriter,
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
                        &mut rewriter,
                        false,
                        None,
                    );
                    return;
                }
            },
        };

        // Deliver queued output (parser tail / throttled chunks / trailers)
        // before polling the upstream again. This keeps frame order strict:
        // parser tail DATA is always queued before trailer HEADERS/frames.
        if let Some(item) = pending_output.pop_front() {
            match item {
                PendingOutput::Data(chunk) => {
                    if download_kbps > 0 {
                        let delay_ms = crate::chunk_delay_ms(chunk.len(), download_kbps);
                        if delay_ms > 0 {
                            let mut sleep =
                                Box::pin(tokio::time::sleep(Duration::from_millis(delay_ms)));
                            let client_closed = tokio::select! {
                                _ = tx.closed() => true,
                                _ = sleep.as_mut() => false,
                            };
                            if client_closed {
                                drop(permit);
                                finish_stream_pump(
                                    &mut h1_lifetime,
                                    &mut completion,
                                    &mut capture,
                                    body_size_bytes,
                                    body_truncated,
                                    &mut trailers,
                                    &fatal_error,
                                    &mut rewriter,
                                    false,
                                    None,
                                );
                                return;
                            }
                        }
                    }
                    capture_stream_data(
                        &mut capture,
                        &mut body_size_bytes,
                        &mut body_truncated,
                        &chunk,
                        &mut grpc_tap,
                    );
                    let _ = permit.send(http_body::Frame::data(chunk));
                    timeout_at
                        .as_mut()
                        .reset(tokio::time::Instant::now() + idle_ceiling);
                    continue;
                }
                PendingOutput::Trailers(map) => {
                    let _ = permit.send(http_body::Frame::trailers(map));
                    timeout_at
                        .as_mut()
                        .reset(tokio::time::Instant::now() + idle_ceiling);
                    continue;
                }
            }
        }

        // Parse/transform only one output at a time, after downstream capacity
        // has been reserved. This gives transformed SSE output real
        // backpressure instead of materializing a whole upstream frame's
        // expanded events in memory first.
        if !pending_input.is_empty() {
            let outputs = match rewriter.as_mut() {
                Some(rewriter) => {
                    let outputs = rewriter.transform_partial(&mut pending_input);
                    if rewriter.output_size_exceeded() && !logged_output_size_exceeded {
                        logged_output_size_exceeded = true;
                        tracing::warn!(
                            event = "sse_rewrite_output_exceeded",
                            request_id = %request_id,
                            max_bytes = crate::MAX_SSE_REWRITE_OUTPUT_BYTES,
                            "rewritten SSE event exceeded the output limit and was passed through unchanged"
                        );
                    }
                    outputs
                }
                None => Vec::new(),
            };
            for output in outputs {
                enqueue_paced_data(&mut pending_output, output, download_kbps);
            }
            drop(permit);
            continue;
        }

        let frame_result = tokio::select! {
            biased;
            _ = async {
                if let Some(activity) = &grpc_activity {
                    activity.wait_for_idle().await;
                } else {
                    timeout_at.as_mut().await;
                }
            } => {
                let message = format!(
                    "response body idle timed out after {}s",
                    grpc_activity.as_ref().map_or(idle_ceiling, |a| a.idle).as_secs()
                );
                drop(permit);
                finish_stream_pump(
                    &mut h1_lifetime,
                    &mut completion,
                    &mut capture,
                    body_size_bytes,
                    body_truncated,
                    &mut trailers,
                    &fatal_error,
                    &mut rewriter,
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
                    &mut rewriter,
                    false,
                    None,
                );
                return;
            }
            frame = inner.frame() => frame,
        };

        match frame_result {
            Some(Ok(frame)) => {
                timeout_at
                    .as_mut()
                    .reset(tokio::time::Instant::now() + idle_ceiling);
                match frame.into_data() {
                    Ok(data) => {
                        if !data.is_empty()
                            && let Some(activity) = &grpc_activity
                        {
                            activity.touch();
                        }
                        if rewriter.is_some() {
                            // Transform incrementally in the next loop iteration
                            // with downstream capacity already reserved.
                            pending_input = data;
                            drop(permit);
                            continue;
                        }
                        if data.is_empty() {
                            drop(permit);
                            continue;
                        }
                        if download_kbps == 0 {
                            capture_stream_data(
                                &mut capture,
                                &mut body_size_bytes,
                                &mut body_truncated,
                                &data,
                                &mut grpc_tap,
                            );
                            let _ = permit.send(http_body::Frame::data(data));
                        } else {
                            enqueue_paced_data(&mut pending_output, data, download_kbps);
                            drop(permit);
                        }
                    }
                    Err(frame) => match frame.into_trailers() {
                        Ok(trailers_frame) => {
                            // A gRPC client may drop the body immediately
                            // after receiving the final status. Treat that
                            // trailer as EOF before observing tx.closed().
                            if grpc_activity.is_some() {
                                upstream_done = true;
                            }
                            // Flush any parser tail BEFORE queuing trailers so
                            // DATA cannot be sent after trailers (which ends the
                            // stream on HTTP/2).
                            let tail = match rewriter.as_mut() {
                                Some(rewriter) => combine_stream_outputs(rewriter.finish()),
                                None => Bytes::new(),
                            };
                            let strip_integrity = rewriter
                                .as_ref()
                                .is_some_and(|rewriter| rewriter.body_changed());
                            if !tail.is_empty() {
                                enqueue_paced_data(&mut pending_output, tail, download_kbps);
                            }
                            let (captured, _entries, removed) =
                                sanitize_trailer_headers(&trailers_frame, strip_integrity);
                            if !removed.is_empty() {
                                tracing::debug!(
                                    request_id = %request_id,
                                    removed = %removed.join(", "),
                                    body_changed = strip_integrity,
                                    event = "response_trailers_invalid_removed",
                                    "streamed response trailers removed by sanitization"
                                );
                            }
                            if captured.is_empty() {
                                drop(permit);
                                continue;
                            }
                            // Session capture always keeps every legal captured
                            // trailer, independent of what the downstream wire
                            // negotiation allows.
                            trailers = Some(captured.clone());
                            if forward_trailers {
                                let mut forwarded = captured;
                                let mut undeclared = Vec::new();
                                if let Some(allowlist) = trailer_allowlist.as_deref() {
                                    let before: Vec<String> = forwarded
                                        .keys()
                                        .map(|name| name.as_str().to_string())
                                        .collect();
                                    forwarded.retain(|name, _| {
                                        allowlist.iter().any(|allowed| {
                                            allowed.eq_ignore_ascii_case(name.as_str())
                                        })
                                    });
                                    for name in before {
                                        if !forwarded.contains_key(name.as_str()) {
                                            undeclared.push(name);
                                        }
                                    }
                                }
                                if !undeclared.is_empty() {
                                    tracing::debug!(
                                        request_id = %request_id,
                                        undeclared = %undeclared.join(", "),
                                        event = "response_trailers_undeclared_not_forwarded",
                                        "HTTP/1.1 Trailer declaration excluded captured trailers from the wire"
                                    );
                                }
                                if !forwarded.is_empty() {
                                    let names = forwarded
                                        .keys()
                                        .map(|name| name.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    tracing::debug!(
                                        request_id = %request_id,
                                        trailer_count = forwarded.len(),
                                        trailer_names = %names,
                                        event = "upstream_response_trailers_forwarded",
                                        "forwarding streamed response trailers to the client"
                                    );
                                    pending_output.push_back(PendingOutput::Trailers(forwarded));
                                }
                            } else {
                                tracing::debug!(
                                    request_id = %request_id,
                                    trailer_count = captured.len(),
                                    event = "trailers_dropped_client_unsupported",
                                    "client did not negotiate HTTP/1.1 trailers; dropping streamed response trailers on the wire"
                                );
                            }
                            drop(permit);
                        }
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
                    &mut rewriter,
                    false,
                    Some(message),
                );
                return;
            }
            None => {
                upstream_done = true;
                let tail = match rewriter.as_mut() {
                    Some(rewriter) => combine_stream_outputs(rewriter.finish()),
                    None => Bytes::new(),
                };
                if !tail.is_empty() {
                    enqueue_paced_data(&mut pending_output, tail, download_kbps);
                }
                drop(permit);
            }
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn grpc_body_field_rules_cannot_apply_the_sse_rewriter() {
        for mime in [
            "application/grpc+proto",
            "application/grpc-web",
            "application/grpc-web-text+proto; charset=utf-8",
        ] {
            let response = hyper::Response::builder()
                .header(CONTENT_TYPE, mime)
                .body(http_body_util::Full::new(Bytes::from_static(b"\0\0\0\0\0")))
                .unwrap();
            assert!(should_stream_response(
                &response,
                &Method::POST,
                ResponseMode::Passthrough,
                "test"
            ));
            assert!(!should_stream_response(
                &response,
                &Method::POST,
                ResponseMode::StreamingBodyRewrite,
                "test"
            ));
        }
    }

    #[test]
    fn grpc_trailers_only_response_keeps_end_stream_on_headers() {
        let response = hyper::Response::builder()
            .header(CONTENT_TYPE, "application/grpc")
            .header("grpc-status", "7")
            .body(http_body_util::Empty::<Bytes>::new())
            .unwrap();
        assert!(!should_stream_response(
            &response,
            &Method::POST,
            ResponseMode::Passthrough,
            "test"
        ));
    }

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
    fn non_identity_content_encoding_blocks_streaming_body_rewrite() {
        let mut headers = HeaderMap::new();
        assert!(!crate::has_non_identity_content_encoding(&headers));
        headers.insert(CONTENT_ENCODING, HeaderValue::from_static("identity"));
        assert!(!crate::has_non_identity_content_encoding(&headers));
        headers.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip, identity"));
        assert!(crate::has_non_identity_content_encoding(&headers));
        headers.insert(CONTENT_ENCODING, HeaderValue::from_static("br"));
        assert!(crate::has_non_identity_content_encoding(&headers));
    }

    #[test]
    fn bodyless_sse_responses_are_not_streamable() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream; charset=utf-8"),
        );
        assert!(is_streamable_response(
            &http::Method::GET,
            StatusCode::OK,
            &headers
        ));
        assert!(!is_streamable_response(
            &http::Method::HEAD,
            StatusCode::OK,
            &headers
        ));
        assert!(!is_streamable_response(
            &http::Method::GET,
            StatusCode::NO_CONTENT,
            &headers
        ));
        assert!(!is_streamable_response(
            &http::Method::GET,
            StatusCode::NOT_MODIFIED,
            &headers
        ));
    }
}
