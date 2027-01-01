//! Streaming request-body passthrough with bounded prefix capture (P1-2).
//!
//! Historically the proxy buffered every client request body up to
//! `MAX_CAPTURED_BODY_BYTES` (20 MiB) before forwarding anything and answered
//! an oversized body with `413 Payload Too Large`. That made the capture cap a
//! forwarding cap: uploads over 20 MiB could not pass through the proxy even
//! though responses were already spooled/streamed and forwarded intact.
//!
//! This module splits the two limits for requests whose request-stage pipeline
//! does not need the complete body before forwarding:
//!
//! - [`request_body_mode_for_request`] decides from the request line, headers
//!   and the current rule snapshot (never from the body) whether the
//!   request-stage pipeline may observe the whole body. Any matching
//!   request-stage rewrite / Map Local / script / breakpoint / request throttle
//!   rule keeps the legacy buffered path (and its 20 MiB cap -> 413 behaviour),
//!   because those stages may read or mutate the complete body. Response-stage
//!   script rules also stay buffered: their `onResponse` hook receives the
//!   captured request body (e.g. for HMAC/signature checks), so it must not see
//!   a truncated prefix. WebSocket upgrades also stay buffered. Everything else
//!   is eligible for `StreamTee`:
//!   the body streams to the upstream through [`RequestTeeBody`], which only
//!   keeps the first `MAX_CAPTURED_BODY_BYTES` bytes and counts the true total.
//! - gRPC must forward the very first message without waiting for client EOF.
//!   A body with a known `Content-Length` over the limit also streams from the
//!   first byte. An ordinary unknown-length body (chunked, or h2 without
//!   `Content-Length`) is prefetched up to the limit first: if it fits, the
//!   request stays on the exact legacy buffered path (ordinary requests keep
//!   their previous behaviour); only once it crosses the limit does the
//!   remainder stream upstream with the already-read prefix forwarded first.
//!   Peak memory is bounded by `MAX_CAPTURED_BODY_BYTES` plus one frame, with a
//!   transient ~2x prefix during the hand-off that is freed as the prefix is
//!   forwarded.
//! - [`StreamingRequestBody::send_meta`] carries the shared capture state and
//!   the lazy `ClientBodyRead` budget into `upstream::forward_request`, which
//!   feeds the body to hyper's client connection (h1 or h2) instead of a
//!   `Full<Bytes>`.
//!
//! Error/timeout semantics: a client body read error is reported as
//! `ClientBodyError` in the capture state (the handler closes the connection
//! and the armed pending guard records `499 client_closed`); a client body
//! stall is reported as `ClientBodyTimeout` and mapped to the legacy
//! `408 Request Timeout` record. An upstream failure after partial forwarding
//! still produces the usual 502 session, now including the captured prefix,
//! the bytes actually read and the truncated marker. A successful oversized
//! upload returns the upstream response normally and records the captured
//! prefix with `truncated = true` and `size_bytes` equal to the full request
//! body size. Stalled/partial streams keep the existing "size = bytes actually
//! read" diagnostic (still `truncated = true`); only an upstream that answers
//! before ANY request-body byte is polled falls back to the client-declared
//! `Content-Length` so the request is not reported as bodyless.

use crate::*;
use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

/// Bytes of a prefetched prefix yielded per upstream frame during the
/// hand-off from the buffered prefetch path to streaming.
const PREFETCH_CHUNK_BYTES: usize = 64 * 1024;

/// Why a request body must be fully buffered before forwarding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequestBodyMode {
    /// Buffer the whole body (legacy path): a request-stage rule that may need
    /// or rewrite the complete body is active, or the request is a WebSocket
    /// upgrade. Bodies over the capture limit are still rejected with 413.
    BufferForFullBody(&'static str),
    /// No request-stage transformation needs the body. gRPC and bodies over
    /// the capture limit stream upstream while only a prefix is captured.
    StreamTee,
}

impl RequestBodyMode {
    /// `true` when an oversized body may stream instead of being rejected.
    pub(crate) fn allows_streaming(self) -> bool {
        matches!(self, Self::StreamTee)
    }

    /// Human-readable reason string for logs / 413 messages.
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Self::BufferForFullBody(reason) => reason,
            Self::StreamTee => "stream_tee",
        }
    }
}

/// Request-body gate decision plus the unique Map Remote rule that was
/// previewed against the route. When `mode` is `StreamTee` and the selected
/// rule is present, the streaming path applies that rule exactly once.
#[derive(Debug)]
pub(crate) struct RequestBodyGate {
    pub(crate) mode: RequestBodyMode,
    pub(crate) selected_remote_map_rule: Option<MapRule>,
}

impl RequestBodyGate {
    fn buffered(reason: &'static str) -> Self {
        Self {
            mode: RequestBodyMode::BufferForFullBody(reason),
            selected_remote_map_rule: None,
        }
    }
}

/// Legacy gate entry point for unit tests that do not supply a throttle
/// manager. Production calls [`request_body_gate_with_throttle_manager`].
#[cfg(test)]
pub(crate) fn request_body_mode_for_request(
    request: &ParsedProxyRequest,
    is_ws_upgrade: bool,
    workspace_id: &str,
    rule_snapshot: &RuntimeRuleSnapshot,
    script_manager: &Option<Arc<ScriptManager>>,
    breakpoint_manager: &Option<Arc<BreakpointManager>>,
    throttle_selection: &Option<ThrottleRuntimeSelection>,
) -> RequestBodyMode {
    request_body_gate_with_throttle_manager(
        request,
        is_ws_upgrade,
        workspace_id,
        rule_snapshot,
        script_manager,
        breakpoint_manager,
        throttle_selection,
        &None,
    )
    .mode
}

/// Test-only compatibility variant that supplies the real throttle manager.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn request_body_mode_for_request_with_throttle_manager(
    request: &ParsedProxyRequest,
    is_ws_upgrade: bool,
    workspace_id: &str,
    rule_snapshot: &RuntimeRuleSnapshot,
    script_manager: &Option<Arc<ScriptManager>>,
    breakpoint_manager: &Option<Arc<BreakpointManager>>,
    throttle_selection: &Option<ThrottleRuntimeSelection>,
    throttle_manager: &Option<Arc<ThrottleManager>>,
) -> RequestBodyMode {
    request_body_gate_with_throttle_manager(
        request,
        is_ws_upgrade,
        workspace_id,
        rule_snapshot,
        script_manager,
        breakpoint_manager,
        throttle_selection,
        throttle_manager,
    )
    .mode
}

/// Decide, before the request body is consumed, whether it may take the
/// streaming tee path, and carry the unique winning Map Remote rule forward.
///
/// Conservative by design, mirroring `streaming::response_mode_for_request`:
/// if *any* request-stage rule that could observe or mutate the full body
/// matches, the request stays on the buffered path. A pure Map Remote is
/// previewed on a candidate request so scripts, breakpoints and request
/// throttling are evaluated against the mapped target with the real throttle
/// manager. This gate can only be *more* conservative than the request
/// pipeline, never less.
#[allow(clippy::too_many_arguments)]
pub(crate) fn request_body_gate_with_throttle_manager(
    request: &ParsedProxyRequest,
    is_ws_upgrade: bool,
    workspace_id: &str,
    rule_snapshot: &RuntimeRuleSnapshot,
    script_manager: &Option<Arc<ScriptManager>>,
    breakpoint_manager: &Option<Arc<BreakpointManager>>,
    throttle_selection: &Option<ThrottleRuntimeSelection>,
    throttle_manager: &Option<Arc<ThrottleManager>>,
) -> RequestBodyGate {
    // WebSocket upgrades need OnUpgrade handled by the legacy parser before
    // any body streaming; a WS upgrade request is always small in practice,
    // and the buffered path preserves the existing upgrade/timeout semantics.
    if is_ws_upgrade {
        return RequestBodyGate::buffered("a WebSocket upgrade");
    }
    if crate::request_rewrite_rules_match(rule_snapshot, workspace_id, request) {
        return RequestBodyGate::buffered("a matching request rewrite rule");
    }
    let (mapped_request, selected_remote_map_rule) =
        match crate::preview_request_map_rule(rule_snapshot, workspace_id, request) {
            crate::RequestMapPreview::None => (None, None),
            crate::RequestMapPreview::Local => {
                return RequestBodyGate::buffered("a matching Map Local rule");
            }
            crate::RequestMapPreview::RemoteFailed => {
                return RequestBodyGate::buffered("a Map Remote rule could not build its target");
            }
            crate::RequestMapPreview::Unsupported => {
                return RequestBodyGate::buffered("an unsupported Map rule");
            }
            crate::RequestMapPreview::Remote { rule, request } => (Some(request), Some(*rule)),
        };
    let effective_request = mapped_request.as_deref().unwrap_or(request);
    if crate::request_script_rules_match(script_manager, workspace_id, effective_request) {
        return RequestBodyGate::buffered("a matching request script rule");
    }
    // Response-stage scripts observe the captured request body as well (e.g.
    // signature/HMAC verification). Streaming would hand them only the first
    // 20 MiB prefix, so any matching response-stage script rule keeps the
    // full-body buffered path (oversized bodies still 413 with a reason).
    if crate::response_script_rules_match(script_manager, workspace_id, effective_request) {
        return RequestBodyGate::buffered("a matching response script rule");
    }
    if let Some(manager) = breakpoint_manager
        && manager.should_break(
            &BreakpointStage::Request,
            effective_request.method.as_str(),
            effective_request.url.as_str(),
        )
    {
        return RequestBodyGate::buffered("a matching request breakpoint rule");
    }
    let recomputed_selection = if mapped_request.is_some() && throttle_manager.is_some() {
        Some(crate::throttle_selection_for_request(
            throttle_manager,
            workspace_id,
            effective_request,
        ))
    } else {
        None
    };
    let effective_throttle_selection = recomputed_selection.as_ref().unwrap_or(throttle_selection);
    if let Some(selection) = effective_throttle_selection
        && throttle_selection_matches_stage(selection, "request")
    {
        return RequestBodyGate::buffered("a matching request throttle rule");
    }
    RequestBodyGate {
        mode: RequestBodyMode::StreamTee,
        selected_remote_map_rule,
    }
}

/// Why a streaming request body did not complete normally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequestBodyCaptureFailure {
    /// The client did not finish sending the body within `ClientBodyRead`.
    ClientBodyTimeout,
    /// The client body errored (reset / premature EOF / malformed framing).
    ClientBodyError,
}

/// A single inactivity deadline shared by the two halves of a gRPC call.
/// The request tee, send-phase safety net and response pump observe updates
/// lazily when their timers expire, without waking one another for each DATA.
#[derive(Clone)]
pub(crate) struct GrpcActivity {
    deadline: Arc<Mutex<tokio::time::Instant>>,
    pub(crate) idle: Duration,
}

impl GrpcActivity {
    pub(crate) fn new() -> Self {
        Self::with_idle(crate::timeout_for(TimeoutKind::GrpcIdle))
    }

    fn with_idle(idle: Duration) -> Self {
        Self {
            deadline: Arc::new(Mutex::new(tokio::time::Instant::now() + idle)),
            idle,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_idle_for_test(idle: Duration) -> Self {
        Self::with_idle(idle)
    }

    pub(crate) fn touch(&self) {
        let mut deadline = self.deadline.lock().unwrap_or_else(|e| e.into_inner());
        *deadline = tokio::time::Instant::now() + self.idle;
    }

    fn deadline(&self) -> tokio::time::Instant {
        *self.deadline.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) async fn wait_for_idle(&self) {
        loop {
            let deadline = self.deadline();
            tokio::time::sleep_until(deadline).await;
            if self.deadline() <= tokio::time::Instant::now() {
                return;
            }
        }
    }
}

struct CaptureInner {
    /// Captured prefix, at most `MAX_CAPTURED_BODY_BYTES` bytes.
    captured: Vec<u8>,
    /// Total bytes read from the client (full body size once completed).
    total_bytes: usize,
    /// Client-declared request body size (`Content-Length`), when known. Kept
    /// separate from `total_bytes` so an upstream response that arrives before
    /// the body is polled (or before all of it is forwarded) still reports the
    /// full request size and marks the capture truncated/incomplete instead of
    /// looking like a bodyless request.
    declared_total: usize,
    completed: bool,
    failure: Option<RequestBodyCaptureFailure>,
    applied: bool,
}

/// Shared capture state for one streaming request body.
///
/// The tee body records every chunk it yields from the client; the handler
/// reads the final prefix/total/truncated snapshot once the upstream request
/// has finished (or failed) and moves it into the session's
/// `ParsedProxyRequest`.
pub(crate) struct RequestBodyCaptureState {
    inner: Mutex<CaptureInner>,
    pub(crate) grpc_activity: Option<GrpcActivity>,
    /// Flips to `true` once the body stream finishes (clean EOF or failure), so
    /// the send-phase timer can start a fresh `UpstreamRequest` budget for the
    /// response head after the request body has been delivered.
    done: tokio::sync::watch::Sender<bool>,
}

impl RequestBodyCaptureState {
    fn new(initial_captured: Vec<u8>, initial_total: usize, declared_total: Option<usize>) -> Self {
        debug_assert!(initial_captured.len() <= MAX_CAPTURED_BODY_BYTES);
        debug_assert!(initial_captured.len() <= initial_total);
        let (done, _) = tokio::sync::watch::channel(false);
        Self {
            grpc_activity: None,
            inner: Mutex::new(CaptureInner {
                captured: initial_captured,
                total_bytes: initial_total,
                declared_total: declared_total.unwrap_or(0).max(initial_total),
                completed: false,
                failure: None,
                applied: false,
            }),
            done,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CaptureInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Record a data chunk yielded from the live client body.
    fn record(&self, data: &[u8]) {
        let mut inner = self.lock();
        if inner.applied {
            // A terminal response may close the call before the client does.
            // The snapshot has already consumed our prefix in that case.
            return;
        }
        let remaining = MAX_CAPTURED_BODY_BYTES.saturating_sub(inner.captured.len());
        if remaining > 0 {
            inner
                .captured
                .extend_from_slice(&data[..remaining.min(data.len())]);
        }
        inner.total_bytes = inner.total_bytes.saturating_add(data.len());
    }

    fn finish_ok(&self) {
        self.lock().completed = true;
        self.done.send_replace(true);
    }

    fn finish_error(&self, failure: RequestBodyCaptureFailure) {
        {
            let mut inner = self.lock();
            if inner.failure.is_none() {
                inner.failure = Some(failure);
            }
        }
        self.done.send_replace(true);
    }

    /// The request body stream reached its clean EOF.
    pub(crate) fn is_completed(&self) -> bool {
        self.lock().completed
    }

    pub(crate) fn has_body_bytes(&self) -> bool {
        self.lock().total_bytes > 0
    }

    /// The failure that aborted the body stream, if any.
    pub(crate) fn failure(&self) -> Option<RequestBodyCaptureFailure> {
        self.lock().failure
    }

    /// Record that the client stalled past `ClientBodyRead` (used by the
    /// outer send-phase deadline when hyper never polled the body, e.g. an
    /// upstream that stopped reading the request).
    pub(crate) fn mark_client_timeout(&self) {
        self.finish_error(RequestBodyCaptureFailure::ClientBodyTimeout);
    }

    /// Notification that the body stream has finished (clean EOF or failure).
    pub(crate) fn done_receiver(&self) -> tokio::sync::watch::Receiver<bool> {
        self.done.subscribe()
    }

    #[cfg(test)]
    pub(crate) fn test_new(declared_total: Option<usize>) -> Self {
        Self::new(Vec::new(), 0, declared_total)
    }

    #[cfg(test)]
    pub(crate) fn test_finish_ok(&self) {
        self.finish_ok();
    }

    #[cfg(test)]
    pub(crate) fn test_finish_error(&self, failure: RequestBodyCaptureFailure) {
        self.finish_error(failure);
    }

    /// Move the captured prefix and its true total size into `request`.
    ///
    /// Idempotent: the first call wins, so a timeout/error path that already
    /// snapshotted the capture is not overwritten by a later call. The
    /// captured bytes are the first `min(total, MAX_CAPTURED_BODY_BYTES)` bytes
    /// read from the client; `body_truncated` is set when the body exceeded the
    /// capture limit or when streaming ended before the client body completed.
    ///
    /// `body_size_bytes` keeps the existing "bytes actually read" semantics for
    /// stalled/partial streams (`truncated = true` flags the incomplete
    /// capture). Only when the upstream answered before ANY body byte was read
    /// (`total_bytes == 0 && !completed`) is the client-declared
    /// `Content-Length` used, so an early 401/413 to a 21 MiB upload still
    /// produces a truncated `requestBody` with the declared size instead of a
    /// bodyless request.
    pub(crate) fn apply_to_request(&self, request: &mut ParsedProxyRequest) {
        let mut inner = self.lock();
        if inner.applied {
            return;
        }
        inner.applied = true;
        let read_total = inner.total_bytes;
        let declared_total = inner.declared_total;
        let completed = inner.completed;
        let captured = std::mem::take(&mut inner.captured);
        // Preserve the historical "size = bytes actually read" diagnostics for
        // stalled/partial streams; only an early response before any body byte
        // was polled falls back to the declared length so the request does not
        // look bodyless (the truncation flags still report the gap).
        let total = if read_total == 0 && !completed {
            declared_total
        } else {
            read_total
        };
        debug_assert!(captured.len() <= total, "captured prefix must fit in total");
        let over_limit = read_total > MAX_CAPTURED_BODY_BYTES;
        let incomplete = !completed && total > 0;
        let declared_exceeds_captured = declared_total > captured.len();
        request.body = captured;
        request.body_size_bytes = total;
        request.body_truncated = over_limit || incomplete || declared_exceeds_captured;
    }
}

/// Why a send phase that streams a request body ended.
pub(crate) struct StreamingSendMeta {
    pub(crate) state: Arc<RequestBodyCaptureState>,
    pub(crate) body_budget: Duration,
}

/// The body handed to hyper's upstream client (h1/h2) for an oversized request.
///
/// Yields any prefetched prefix/leftover first (already read from the client
/// and counted in the capture state), then streams the remaining client
/// `Incoming` frames. Each live frame is passed through unchanged after being
/// recorded (up to the capture cap). The `ClientBodyRead` deadline is lazy:
/// it starts when the upstream client first polls the body, so a slow upstream
/// dial (bounded separately by `UpstreamRequest`) does not consume the client
/// body budget.
pub(crate) struct RequestTeeBody<B> {
    inner: B,
    state: Arc<RequestBodyCaptureState>,
    // Keep the streaming path's enum and future sizes small; the tap is only
    // present for an enabled live gRPC capture.
    grpc_tap: Option<Box<crate::grpc_live::GrpcLiveTap>>,
    /// Prefetched 20 MiB prefix (`state` already holds a copy); yielded in
    /// `PREFETCH_CHUNK_BYTES` slices.
    prefix: Option<(Bytes, usize)>,
    /// Remainder of the frame that crossed the capture limit during prefetch.
    leftover: Option<Bytes>,
    deadline: Option<Pin<Box<tokio::time::Sleep>>>,
    body_budget: Duration,
    /// Remaining bytes expected from a Content-Length-framed client. Doubles as
    /// the body's exact size hint (so hyper preserves Content-Length upstream)
    /// and as early-EOF detection.
    expected_remaining: Option<u64>,
    done: bool,
}

impl<B> RequestTeeBody<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
{
    /// Poll the next data frame from the live inner body. Non-data frames
    /// (request trailers / unknown frames) are skipped, matching the legacy
    /// `BodyExt::collect` path which ignored request trailers.
    fn poll_inner_data(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Bytes, String>>> {
        loop {
            match Pin::new(&mut self.inner).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some(Ok(frame))) => match frame.into_data() {
                    Ok(data) => return Poll::Ready(Some(Ok(data))),
                    Err(_) => continue,
                },
                Poll::Ready(Some(Err(error))) => {
                    return Poll::Ready(Some(Err(format!(
                        "failed to read client request body: {error}"
                    ))));
                }
            }
        }
    }
}

impl<B> Body for RequestTeeBody<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
{
    type Data = Bytes;
    type Error = String;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, String>>> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(None);
        }

        // 1. Prefetched prefix (already counted in the capture state's total).
        if let Some((bytes, offset)) = this.prefix.as_mut() {
            if *offset < bytes.len() {
                let end = (*offset + PREFETCH_CHUNK_BYTES).min(bytes.len());
                let chunk = bytes.slice(*offset..end);
                *offset = end;
                return Poll::Ready(Some(Ok(Frame::data(chunk))));
            }
            this.prefix = None;
        }
        // 2. Remainder of the frame that crossed the capture limit (also
        //    already read and counted during prefetch).
        if let Some(leftover) = this.leftover.take()
            && !leftover.is_empty()
        {
            return Poll::Ready(Some(Ok(Frame::data(leftover))));
        }

        // 3. Lazy ClientBodyRead deadline, armed on the first poll so upstream
        //    connect time (bounded separately) does not consume it.
        let deadline = this.deadline.get_or_insert_with(|| {
            if let Some(activity) = &this.state.grpc_activity {
                activity.touch();
            }
            Box::pin(tokio::time::sleep(this.body_budget))
        });
        while deadline.as_mut().poll(cx).is_ready() {
            if let Some(activity) = &this.state.grpc_activity {
                let next = activity.deadline();
                if next > tokio::time::Instant::now() {
                    deadline.as_mut().reset(next);
                    continue;
                }
            }
            this.done = true;
            this.state
                .finish_error(RequestBodyCaptureFailure::ClientBodyTimeout);
            let secs = this.body_budget.as_secs();
            return Poll::Ready(Some(Err(format!(
                "client request body read timed out after {secs}s"
            ))));
        }

        // 4. Stream the rest of the client body.
        match this.poll_inner_data(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Some(Ok(data))) => {
                this.state.record(&data);
                if !data.is_empty() {
                    if let Some(activity) = &this.state.grpc_activity {
                        activity.touch();
                    }
                    if let Some(tap) = &mut this.grpc_tap {
                        tap.push(&data);
                    }
                }
                if let Some(expected) = this.expected_remaining.as_mut() {
                    *expected = expected.saturating_sub(data.len() as u64);
                }
                // Hyper can stop polling once the final DATA carries
                // END_STREAM, particularly for known-length gRPC-Web calls.
                if this.state.grpc_activity.is_some()
                    && this.expected_remaining.unwrap_or_default() == 0
                    && this.inner.is_end_stream()
                {
                    this.done = true;
                    this.grpc_tap = None;
                    this.state.finish_ok();
                }
                Poll::Ready(Some(Ok(Frame::data(data))))
            }
            Poll::Ready(Some(Err(error))) => {
                this.done = true;
                this.state
                    .finish_error(RequestBodyCaptureFailure::ClientBodyError);
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(None) => {
                // A Content-Length body that ends before delivering all declared
                // bytes is a truncated client upload, not a clean end.
                if this
                    .expected_remaining
                    .is_some_and(|remaining| remaining > 0)
                {
                    let remaining = this.expected_remaining.unwrap_or_default();
                    this.done = true;
                    this.state
                        .finish_error(RequestBodyCaptureFailure::ClientBodyError);
                    return Poll::Ready(Some(Err(format!(
                        "client request body ended {remaining} bytes early"
                    ))));
                }
                this.done = true;
                this.grpc_tap = None;
                this.state.finish_ok();
                Poll::Ready(None)
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.done
    }

    fn size_hint(&self) -> SizeHint {
        // Only the from-the-start streaming path knows the exact remaining
        // length; the prefetch hand-off has already consumed an unknown tail of
        // a chunked body. Hyper derives `Content-Length` upstream from this
        // exact hint when no framing header is set.
        match self.expected_remaining {
            Some(remaining) if self.prefix.is_none() && self.leftover.is_none() => {
                SizeHint::with_exact(remaining)
            }
            _ => SizeHint::default(),
        }
    }
}

/// Request body in streaming mode plus the metadata the forwarding layer needs.
pub(crate) struct StreamingRequestBody {
    state: Arc<RequestBodyCaptureState>,
    body: RequestTeeBody<hyper::body::Incoming>,
    declared_content_length: Option<u64>,
    body_budget: Duration,
}

impl StreamingRequestBody {
    /// Stream a body from its first byte. The declared
    /// length is trusted only to size the upstream framing/size hint; the body
    /// still errors if the client ends early.
    pub(crate) fn from_start(
        incoming: hyper::body::Incoming,
        declared_content_length: Option<u64>,
        grpc: bool,
    ) -> Self {
        let declared_total =
            declared_content_length.map(|length| usize::try_from(length).unwrap_or(usize::MAX));
        let mut state = RequestBodyCaptureState::new(Vec::new(), 0, declared_total);
        state.grpc_activity = grpc.then(GrpcActivity::new);
        let body_budget = state.grpc_activity.as_ref().map_or_else(
            || crate::timeout_for(TimeoutKind::ClientBodyRead),
            |a| a.idle,
        );
        let state = Arc::new(state);
        let body = RequestTeeBody {
            inner: incoming,
            state: Arc::clone(&state),
            grpc_tap: None,
            prefix: None,
            leftover: None,
            deadline: None,
            body_budget,
            expected_remaining: declared_content_length,
            done: false,
        };
        Self {
            state,
            body,
            declared_content_length,
            body_budget,
        }
    }

    /// Continue streaming after a prefetch crossed the capture limit: yield the
    /// already-read prefix and crossing-frame remainder first, then the live
    /// tail of the client body.
    pub(crate) fn after_prefetch(
        incoming: hyper::body::Incoming,
        prefix: Vec<u8>,
        leftover: Bytes,
        total_read: usize,
        body_budget: Duration,
    ) -> Self {
        let prefix_bytes = Bytes::from(prefix.clone());
        let state = Arc::new(RequestBodyCaptureState::new(prefix, total_read, None));
        let body = RequestTeeBody {
            inner: incoming,
            state: Arc::clone(&state),
            grpc_tap: None,
            prefix: Some((prefix_bytes, 0)),
            leftover: Some(leftover),
            deadline: None,
            body_budget,
            // The tail of a chunked / unknown-length body has no declared size.
            expected_remaining: None,
            done: false,
        };
        Self {
            state,
            body,
            declared_content_length: None,
            body_budget,
        }
    }

    pub(crate) fn state(&self) -> Arc<RequestBodyCaptureState> {
        Arc::clone(&self.state)
    }

    pub(crate) fn set_grpc_tap(&mut self, tap: crate::grpc_live::GrpcLiveTap) {
        self.body.grpc_tap = Some(Box::new(tap));
    }

    pub(crate) fn declared_content_length(&self) -> Option<u64> {
        self.declared_content_length
    }

    pub(crate) fn send_meta(&self) -> StreamingSendMeta {
        StreamingSendMeta {
            state: Arc::clone(&self.state),
            body_budget: self.body_budget,
        }
    }

    /// Consume the tee body into the boxed body type hyper's client expects.
    pub(crate) fn into_boxed_body(self) -> http_body_util::combinators::BoxBody<Bytes, String> {
        http_body_util::BodyExt::boxed(self.body)
    }
}

/// Result of prefetching an unknown-length request body up to the capture cap.
pub(crate) enum PrefetchOutcome {
    /// The whole body fit under the capture limit: stay on the legacy path.
    Complete { body: Vec<u8> },
    /// The body crossed the capture limit. `prefix` holds the first
    /// `MAX_CAPTURED_BODY_BYTES` bytes and `tail` the still-live body.
    OverLimit(PrefetchedOverLimit),
    /// `ClientBodyRead` elapsed before the body completed.
    Timeout,
    /// The client body errored (non-timeout).
    Error(String),
}

pub(crate) struct PrefetchedOverLimit {
    pub(crate) prefix: Vec<u8>,
    pub(crate) leftover: Bytes,
    pub(crate) total_read: usize,
    pub(crate) tail: hyper::body::Incoming,
    pub(crate) remaining_budget: Duration,
}

impl PrefetchedOverLimit {
    pub(crate) fn into_streaming(self) -> StreamingRequestBody {
        StreamingRequestBody::after_prefetch(
            self.tail,
            self.prefix,
            self.leftover,
            self.total_read,
            self.remaining_budget,
        )
    }
}

/// Read an unknown-length request body until it completes or crosses
/// `MAX_CAPTURED_BODY_BYTES`, bounded by one `ClientBodyRead` budget.
///
/// This preserves the legacy behaviour for every body that fits: it is read to
/// completion within the same deadline (and then goes through the exact same
/// buffered path), so ordinary requests are not affected by the streaming
/// feature. Only when the body crosses the capture limit does the caller switch
/// to streaming the prefix + tail upstream.
pub(crate) async fn prefetch_request_body_up_to_limit(
    mut body: hyper::body::Incoming,
) -> PrefetchOutcome {
    use http_body_util::BodyExt;

    let budget = crate::timeout_for(TimeoutKind::ClientBodyRead);
    let deadline = tokio::time::Instant::now() + budget;
    let mut prefix: Vec<u8> = Vec::new();
    loop {
        let frame = match tokio::time::timeout_at(deadline, body.frame()).await {
            Err(_) => return PrefetchOutcome::Timeout,
            Ok(None) => return PrefetchOutcome::Complete { body: prefix },
            Ok(Some(Err(error))) => {
                return PrefetchOutcome::Error(format!("failed to read request body: {error}"));
            }
            Ok(Some(Ok(frame))) => frame,
        };
        let Ok(data) = frame.into_data() else {
            // Request trailers / unknown frames are not forwarded (legacy
            // collect ignored them too); keep reading for the remaining data.
            continue;
        };
        if prefix.len().saturating_add(data.len()) > MAX_CAPTURED_BODY_BYTES {
            let take = MAX_CAPTURED_BODY_BYTES - prefix.len();
            prefix.extend_from_slice(&data[..take]);
            let leftover = data.slice(take..);
            let total_read = prefix.len() + leftover.len();
            let remaining_budget = deadline.saturating_duration_since(tokio::time::Instant::now());
            return PrefetchOutcome::OverLimit(PrefetchedOverLimit {
                prefix,
                leftover,
                total_read,
                tail: body,
                remaining_budget,
            });
        }
        prefix.extend_from_slice(&data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: &str, url: &str) -> ParsedProxyRequest {
        ParsedProxyRequest {
            body: Vec::new(),
            body_size_bytes: 0,
            body_truncated: false,
            client_address: None,
            headers: HeaderMap::new(),
            host: "example.test".to_string(),
            method: Method::from_bytes(method.as_bytes()).unwrap(),
            path: "/".to_string(),
            protocol: "http".to_string(),
            query_params: Vec::new(),
            raw_request: String::new(),
            request_headers: Vec::new(),
            request_id: "req-gate".to_string(),
            url: Url::parse(url).unwrap(),
            tls_cipher_suite: None,
            tls_protocol: None,
        }
    }

    fn empty_snapshot() -> RuntimeRuleSnapshot {
        RuntimeRuleSnapshot {
            generation: 0,
            rewrite: Arc::new(Vec::new()),
            map: Arc::new(Vec::new()),
        }
    }

    #[test]
    fn empty_rules_allow_streaming_tee() {
        let req = request("POST", "http://example.test/upload");
        let mode = request_body_mode_for_request(
            &req,
            false,
            "default",
            &empty_snapshot(),
            &None,
            &None,
            &None,
        );
        assert_eq!(mode, RequestBodyMode::StreamTee);
        assert!(mode.allows_streaming());
    }

    #[test]
    fn websocket_upgrade_keeps_the_buffered_path() {
        let req = request("GET", "http://example.test/ws");
        let mode = request_body_mode_for_request(
            &req,
            true,
            "default",
            &empty_snapshot(),
            &None,
            &None,
            &None,
        );
        assert!(!mode.allows_streaming());
        assert!(mode.reason().contains("WebSocket"));
    }

    #[test]
    fn state_captures_prefix_and_reports_true_total() {
        let state = RequestBodyCaptureState::new(Vec::new(), 0, None);
        state.record(&vec![b'a'; MAX_CAPTURED_BODY_BYTES]);
        state.record(b"tail-bytes");
        state.finish_ok();
        let mut req = request("POST", "http://example.test/upload");
        state.apply_to_request(&mut req);
        assert_eq!(req.body.len(), MAX_CAPTURED_BODY_BYTES);
        assert_eq!(
            req.body_size_bytes,
            MAX_CAPTURED_BODY_BYTES + b"tail-bytes".len()
        );
        assert!(req.body_truncated);
        assert!(state.is_completed());
        assert_eq!(state.failure(), None);
    }

    #[test]
    fn state_marks_incomplete_capture_as_truncated() {
        let state = RequestBodyCaptureState::new(Vec::new(), 0, None);
        state.record(b"partial");
        state.finish_error(RequestBodyCaptureFailure::ClientBodyTimeout);
        let mut req = request("POST", "http://example.test/upload");
        state.apply_to_request(&mut req);
        assert_eq!(req.body, b"partial");
        assert_eq!(req.body_size_bytes, 7);
        assert!(req.body_truncated);
        assert_eq!(
            state.failure(),
            Some(RequestBodyCaptureFailure::ClientBodyTimeout)
        );
    }

    #[test]
    fn state_snapshot_is_idempotent() {
        let state = RequestBodyCaptureState::new(Vec::new(), 0, None);
        state.record(b"hello");
        state.finish_ok();
        let mut req = request("POST", "http://example.test/upload");
        state.apply_to_request(&mut req);
        let snapshot = (req.body.clone(), req.body_size_bytes, req.body_truncated);
        req.body = b"mutated".to_vec();
        state.apply_to_request(&mut req);
        assert_eq!(req.body, b"mutated");
        assert_eq!(
            (req.body.clone(), req.body_size_bytes, req.body_truncated),
            (b"mutated".to_vec(), snapshot.1, snapshot.2),
            "an earlier snapshot must not be overwritten"
        );
    }

    #[tokio::test]
    async fn prefetched_handoff_yields_prefix_and_tail_and_totals_both() {
        use http_body_util::BodyExt;

        // Drive RequestTeeBody over a synthetic in-memory tail. In production
        // the prefetched prefix is always exactly the capture cap, so the live
        // tail is counted but never appended to the captured prefix.
        let prefix = vec![b'p'; MAX_CAPTURED_BODY_BYTES];
        let leftover = Bytes::from_static(b"leftover");
        let state = Arc::new(RequestBodyCaptureState::new(
            prefix.clone(),
            prefix.len() + leftover.len(),
            None,
        ));
        let mut body = RequestTeeBody {
            inner: http_body_util::StreamBody::new(futures_util::stream::iter(vec![Ok::<
                Frame<Bytes>,
                String,
            >(
                Frame::data(Bytes::from_static(b"tail")),
            )])),
            state: Arc::clone(&state),
            grpc_tap: None,
            prefix: Some((Bytes::from(prefix.clone()), 0)),
            leftover: Some(leftover.clone()),
            deadline: None,
            body_budget: Duration::from_secs(30),
            expected_remaining: None,
            done: false,
        };
        let mut collected: Vec<u8> = Vec::new();
        let mut frames = 0usize;
        while let Some(frame) = body.frame().await {
            frames += 1;
            collected.extend_from_slice(&frame.expect("tee body frame").into_data().unwrap());
        }
        let mut expected = prefix.clone();
        expected.extend_from_slice(&leftover);
        expected.extend_from_slice(b"tail");
        assert_eq!(collected, expected);
        assert!(frames >= 2);
        assert!(state.is_completed());
        let mut req = request("POST", "http://example.test/upload");
        // The tee body already finished the state; the handler snapshot moves
        // it into the request.
        state.apply_to_request(&mut req);
        assert_eq!(req.body, prefix);
        assert_eq!(req.body_size_bytes, expected.len());
        assert!(req.body_truncated);
    }

    #[test]
    fn early_response_with_declared_length_reports_full_size_and_truncation() {
        // An upstream that answers before any body byte is polled (e.g. an
        // immediate 401/413 to a 21 MiB upload) must not make the request look
        // bodyless: declared length drives sizeBytes and the truncated flag.
        let declared = MAX_CAPTURED_BODY_BYTES + 1024 * 1024;
        let state = RequestBodyCaptureState::new(Vec::new(), 0, Some(declared));
        let mut req = request("POST", "http://example.test/upload");
        state.apply_to_request(&mut req);
        assert!(req.body.is_empty());
        assert_eq!(req.body_size_bytes, declared);
        assert!(
            req.body_truncated,
            "declared-but-uncaptured body must be marked truncated"
        );

        // A few bytes were polled before the early response: the existing
        // "bytes actually read" size semantics are preserved, while the
        // truncated flag still reflects that the declared body is incomplete.
        let state = RequestBodyCaptureState::new(Vec::new(), 0, Some(declared));
        state.record(&[b'q'; 4096]);
        let mut req = request("POST", "http://example.test/upload");
        state.apply_to_request(&mut req);
        assert_eq!(req.body.len(), 4096);
        assert_eq!(req.body_size_bytes, 4096);
        assert!(req.body_truncated);
    }

    #[test]
    fn declared_length_does_not_double_count_a_completed_body() {
        let declared = MAX_CAPTURED_BODY_BYTES + 64;
        let state = RequestBodyCaptureState::new(Vec::new(), 0, Some(declared));
        state.record(&vec![b'q'; MAX_CAPTURED_BODY_BYTES]);
        state.record(&[b'q'; 64]);
        state.finish_ok();
        let mut req = request("POST", "http://example.test/upload");
        state.apply_to_request(&mut req);
        assert_eq!(req.body.len(), MAX_CAPTURED_BODY_BYTES);
        assert_eq!(req.body_size_bytes, declared);
        assert!(req.body_truncated);
    }

    #[tokio::test]
    async fn finish_notifies_done_receiver() {
        let state = RequestBodyCaptureState::test_new(Some(1024));
        let mut done = state.done_receiver();
        assert!(!*done.borrow());
        state.test_finish_ok();
        assert!(done.changed().await.is_ok());
        assert!(*done.borrow());
        // A receiver subscribed after the transition observes it immediately.
        assert!(*state.done_receiver().borrow());
    }
}
