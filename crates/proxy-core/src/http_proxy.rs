use super::*;
use crate::capture_budget::{log_capture_send_result, CaptureSendMode};
use crate::connection::{ConnectionContext, ConnectionMode};
use crate::grpc_live::{is_grpc, GrpcLiveSession};
use crate::request_stream::{GrpcActivity, RequestBodyCaptureState};
use crate::streaming::{
    ForwardedResponse, ResponseMode, StreamOutcome, StreamingBody, StreamingUpstreamResponse,
};
use crate::MAX_CAPTURED_BODY_BYTES;
use crate::{
    apply_request_script_rules, apply_request_throttle, apply_response_script_rules,
    build_cookie_entries, build_header_entries_from_map, build_pending_session_detail,
    build_query_params, build_raw_http_head, build_request_path, build_session_detail,
    evaluate_response_throttle, intercept_request_stage, intercept_response_stage,
    throttle_response_body, throttle_selection_matches_stage, BreakpointActionKind,
    ParsedProxyRequest, ProxySessionDetail, ProxyTimingBreakdown, RequestRuntimeOutcome,
    UpstreamResponse,
};
use aiproxy_protobuf::Direction;
use http_body_util::BodyExt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

const CLIENT_CLOSED_REQUEST_STATUS: u16 = 499;

/// Shorthand for the boxed response body type used throughout the proxy.
type ProxyResponse = hyper::Response<http_body_util::combinators::BoxBody<bytes::Bytes, String>>;

// ---------------------------------------------------------------------------
// HttpProxyService
// ---------------------------------------------------------------------------

/// A `hyper::service::Service` that processes each HTTP request arriving on
/// either a plain HTTP connection or a MITM'd TLS connection.
/// Generates per-request timing internally to avoid keep-alive pollution.
pub(crate) struct HttpProxyService {
    pub ctx: Arc<ConnectionContext>,
}

impl hyper::service::Service<hyper::Request<hyper::body::Incoming>> for HttpProxyService {
    type Response = hyper::Response<http_body_util::combinators::BoxBody<bytes::Bytes, String>>;
    type Error = String;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn call(&self, req: hyper::Request<hyper::body::Incoming>) -> Self::Future {
        let ctx = self.ctx.clone();
        Box::pin(async move {
            // A stream dispatched just before GOAWAY may first be polled
            // after the old listener and its collector have retired.
            if ctx.retired() {
                return Err("proxy listener retired".to_string());
            }
            // Per-request timing — NOT from connection context.
            // Each request on a keep-alive connection gets its own timing.
            let started_at = Utc::now();
            let started_at_instant = Instant::now();
            handle_http_request(req, &ctx, started_at, started_at_instant).await
        })
    }
}

// ---------------------------------------------------------------------------
// Core request handler — shared between plain HTTP and MITM paths
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Pure helpers extracted from handle_http_request
// ---------------------------------------------------------------------------

/// Build a `ParsedProxyRequest` from the raw hyper request parts and body.
fn build_parsed_request_from_hyper(
    parts: &hyper::http::request::Parts,
    body_bytes: bytes::Bytes,
    ctx: &ConnectionContext,
    request_id: &str,
) -> Result<ParsedProxyRequest, crate::ProxyError> {
    let method = Method::from_bytes(parts.method.as_str().as_bytes())
        .map_err(|e| crate::ProxyError::Other(format!("invalid HTTP method: {e}")))?;

    let is_h2 = ctx.mode.is_h2();

    // Build URL from hyper parts according to ConnectionMode.
    let url = build_url_from_hyper(parts, &ctx.mode)?;

    let host = url
        .host_str()
        .ok_or_else(|| crate::ProxyError::Other("target URL does not contain a host".to_string()))?
        .to_string();
    let path = build_request_path(&url);
    let query_params = build_query_params(&url);

    // Build header entries (for display/logging) and upstream HeaderMap.
    let request_headers = build_request_headers_from_hyper(parts, is_h2);
    let headers = build_upstream_headers_from_hyper(&parts.headers)?;

    let raw_request = build_raw_http_head(
        &format!(
            "{} {} HTTP/{}",
            method.as_str(),
            path,
            if is_h2 { "2" } else { "1.1" },
        ),
        &request_headers,
    );

    Ok(ParsedProxyRequest {
        body: body_bytes.to_vec(),
        body_size_bytes: body_bytes.len(),
        body_truncated: false,
        client_address: Some(ctx.client_addr.to_string()),
        headers,
        host: host.clone(),
        method,
        path,
        protocol: ctx.mode.protocol().to_string(),
        query_params,
        raw_request,
        request_headers,
        request_id: request_id.to_string(),
        url,
        tls_cipher_suite: match &ctx.mode {
            ConnectionMode::MitmHttps {
                tls_cipher_suite, ..
            } => tls_cipher_suite.clone(),
            ConnectionMode::PlainHttp => None,
        },
        tls_protocol: match &ctx.mode {
            ConnectionMode::MitmHttps { tls_protocol, .. } => tls_protocol.clone(),
            ConnectionMode::PlainHttp => None,
        },
    })
}

/// Build a 502 Bad Gateway response and emit the associated session + logs
/// when the upstream request fails entirely.
async fn build_upstream_error_response_and_session(
    request: &ParsedProxyRequest,
    host: &str,
    error: &crate::ProxyError,
    ctx: &ConnectionContext,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
) -> Result<
    hyper::Response<http_body_util::combinators::BoxBody<bytes::Bytes, String>>,
    crate::ProxyError,
> {
    // P0-4: a response-spool quota rejection is a proxy resource limit, not an
    // unreachable upstream. Keep the client-visible text explicit so a user
    // seeing this 502 can tell why a >20 MiB response was not delivered.
    let response_message = if crate::upstream::is_response_spool_quota_error(error) {
        "The proxy could not spool the upstream response because the temporary response quota was exceeded."
    } else {
        "The proxy could not reach the upstream server."
    };

    let mut detail = build_session_detail(
        request,
        StatusCode::BAD_GATEWAY.as_u16(),
        &HeaderMap::new(),
        response_message.as_bytes(),
        response_message.len(),
        started_at,
        started_at_instant,
        ProxyTimingBreakdown {
            connect_ms: None,
            connection_reused: None,
            connection_wait_ms: None,
            dns_ms: None,
            request_send_ms: None,
            response_read_ms: Some(0),
            tls_ms: None,
            total_ms: Some(started_at_instant.elapsed().as_millis()),
            waiting_ms: Some(started_at_instant.elapsed().as_millis()),
        },
        false,
        false, // M2 skip_bodies
    );
    detail.set_failure(Some(crate::SessionFailure::from_proxy_error(error)));
    log_capture_send_result(
        "session_send_dropped",
        ctx.send_session(detail, CaptureSendMode::Terminal).await,
    );

    tracing::error!(
        event = "upstream_request_failed",
        request_id = %request.request_id,
        host = %host,
        url = %request.url,
        error = %error,
        "upstream_request_failed"
    );

    build_plain_text_response(StatusCode::BAD_GATEWAY, response_message)
}

/// Build a `ProxySessionDetail` from an upstream response, attaching proxy
/// timing, trace metadata, and an optional timing-source marker.
#[allow(clippy::too_many_arguments)]
fn build_upstream_session_detail(
    request: &ParsedProxyRequest,
    upstream_response: &UpstreamResponse,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
    map_traces: Vec<crate::MapTrace>,
    rewrite_traces: Vec<crate::RewriteTrace>,
    script_traces: Vec<crate::ScriptTrace>,
    throttle_traces: Vec<crate::ThrottleTrace>,
    set_timing_source: bool,
) -> ProxySessionDetail {
    let mut detail = build_session_detail(
        request,
        upstream_response.status_code.as_u16(),
        &upstream_response.response_headers,
        &upstream_response.response_body,
        upstream_response.response_body_size_bytes,
        started_at,
        started_at_instant,
        ProxyTimingBreakdown {
            connect_ms: Some(upstream_response.connect_ms),
            connection_reused: upstream_response.connection_reused,
            connection_wait_ms: upstream_response.connection_wait_ms,
            dns_ms: Some(upstream_response.dns_ms),
            request_send_ms: upstream_response.request_send_ms,
            response_read_ms: Some(upstream_response.response_read_ms),
            tls_ms: upstream_response.tls_ms,
            total_ms: Some(started_at_instant.elapsed().as_millis()),
            waiting_ms: Some(upstream_response.waiting_ms),
        },
        upstream_response.body_truncated,
        false, // M2 skip_bodies
    );
    detail.map_traces = map_traces;
    detail.rewrite_traces = rewrite_traces;
    detail.script_traces = script_traces;
    detail.throttle_traces = throttle_traces;
    detail.trailers = upstream_response
        .trailers
        .as_ref()
        .map(build_header_entries_from_map);
    // Carries through as None for synthesized responses (mock / Map Local /
    // script override), which never made a routing decision.
    detail.via_upstream_proxy = upstream_response.via_upstream_proxy;
    if set_timing_source {
        detail.timing_source = Some("proxy".to_string());
    }
    detail
}

// ---------------------------------------------------------------------------
// Stage 1: Parse request
// ---------------------------------------------------------------------------

/// Return value for [`stage_parse_request`].
struct ParsedRequest {
    request: ParsedProxyRequest,
    ws_on_upgrade: Option<hyper::upgrade::OnUpgrade>,
}

/// The client request after splitting headers from the still-unread body.
///
/// `request` is fully populated except for the body fields (`body`,
/// `body_size_bytes`, `body_truncated`), which Stage 1 fills in once the body
/// has been read or a streaming plan has been chosen.
struct PreparedHttpRequest {
    request: ParsedProxyRequest,
    body: hyper::body::Incoming,
    ws_on_upgrade: Option<hyper::upgrade::OnUpgrade>,
    is_ws_upgrade: bool,
    declared_content_length: Option<u64>,
}

/// Outcome of Stage 1 (request body acquisition).
///
/// `Rejected` carries the already-built 408/413 response. A body exceeding
/// `MAX_CAPTURED_BODY_BYTES` is no longer rejected outright: when the
/// request-stage pipeline does not need the full body it streams upstream
/// through `Stage1Outcome::Streaming` (P1-2). Only bodies whose request-stage
/// rules require the complete body (rewrite / Map Local / script / breakpoint /
/// throttle), or WebSocket upgrades, keep the historical 413 path.
enum Stage1Outcome {
    Parsed(ParsedRequest),
    Streaming {
        request: ParsedProxyRequest,
        streaming: crate::request_stream::StreamingRequestBody,
    },
    Rejected(ProxyResponse),
}

/// Outcome of a legacy bounded buffered body read.
enum BufferedBodyOutcome {
    Buffered(ParsedProxyRequest),
    /// Body exceeded `MAX_CAPTURED_BODY_BYTES` on the buffered path.
    PayloadTooLarge {
        request: ParsedProxyRequest,
    },
    /// Client stalled before finishing the body within `ClientBodyRead`.
    RequestTimeout {
        request: ParsedProxyRequest,
    },
}

/// Record a Stage-1 rejection (413 / 408) as a session and build the plain-text
/// response. Shared by the body-too-large and body-read-timeout paths so both
/// stay visible in the Inspector for the same reasons.
async fn reject_stage1_request(
    ctx: &ConnectionContext,
    request: &ParsedProxyRequest,
    status: StatusCode,
    message: String,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
) -> Result<ProxyResponse, String> {
    let detail = build_session_detail(
        request,
        status.as_u16(),
        &HeaderMap::new(),
        message.as_bytes(),
        message.len(),
        started_at,
        started_at_instant,
        ProxyTimingBreakdown {
            connect_ms: None,
            connection_reused: None,
            connection_wait_ms: None,
            dns_ms: None,
            request_send_ms: None,
            response_read_ms: Some(0),
            tls_ms: None,
            total_ms: Some(started_at_instant.elapsed().as_millis()),
            waiting_ms: Some(started_at_instant.elapsed().as_millis()),
        },
        false,
        false, // M2 skip_bodies
    );
    log_capture_send_result(
        "session_send_dropped",
        ctx.send_session(detail, CaptureSendMode::Terminal).await,
    );
    build_plain_text_response(status, &message).map_err(|error| error.to_string())
}

/// Detect WebSocket upgrades, split headers from the body, and build the probe
/// [`ParsedProxyRequest`] used by the body-mode gate. Does NOT read the body.
fn stage_prepare_request(
    req: hyper::Request<hyper::body::Incoming>,
    ctx: &ConnectionContext,
) -> Result<PreparedHttpRequest, crate::ProxyError> {
    let request_id = Uuid::new_v4().to_string();

    // Detect WebSocket upgrade and capture OnUpgrade before consuming req.
    let is_ws_upgrade = req
        .headers()
        .get("upgrade")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        && req.headers().get("connection").is_some_and(|v| {
            v.to_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("upgrade")
        });

    let mut req = req;
    let ws_on_upgrade = if is_ws_upgrade {
        Some(hyper::upgrade::on(&mut req))
    } else {
        None
    };

    // A well-formed Content-Length lets the streaming path forward from the
    // first byte and preserve the upstream framing. Anything else is
    // prefetched up to the capture limit first.
    let declared_content_length = req
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());

    let (parts, body) = req.into_parts();
    let request = build_parsed_request_from_hyper(&parts, bytes::Bytes::new(), ctx, &request_id)?;
    Ok(PreparedHttpRequest {
        request,
        body,
        ws_on_upgrade,
        is_ws_upgrade,
        declared_content_length,
    })
}

/// Legacy bounded body read: collect the whole body, capped at
/// `MAX_CAPTURED_BODY_BYTES`, within one `ClientBodyRead` budget.
async fn stage_read_buffered_request_body(
    mut request: ParsedProxyRequest,
    body: hyper::body::Incoming,
) -> Result<BufferedBodyOutcome, crate::ProxyError> {
    let limited_body = http_body_util::Limited::new(body, MAX_CAPTURED_BODY_BYTES);
    // P2-2: bound the whole body read. Without this a client that sends the
    // headers and then stalls (phone sleep, Wi-Fi switch, half-open upload)
    // holds a connection permit forever, with no response, session or log.
    let body_read_timeout = crate::timeout_for(crate::TimeoutKind::ClientBodyRead);
    let body_bytes =
        match tokio::time::timeout(body_read_timeout, BodyExt::collect(limited_body)).await {
            Ok(Ok(collected)) => collected.to_bytes(),
            Ok(Err(error)) => {
                // R6-2: a `LengthLimitError` means the request body exceeded the
                // 20 MiB capture limit while a request-stage rule needs the full
                // body. Downgrade to a 413 + session instead of aborting the
                // connection. Any OTHER body-read error is still a hard failure.
                if error
                    .downcast_ref::<http_body_util::LengthLimitError>()
                    .is_some()
                {
                    return Ok(BufferedBodyOutcome::PayloadTooLarge { request });
                }
                return Err(crate::ProxyError::Other(format!(
                    "failed to read request body: {error}"
                )));
            }
            Err(_) => {
                // Timed out: record the request with an empty body so the client
                // gets a 408 and the Inspector shows what was attempted.
                return Ok(BufferedBodyOutcome::RequestTimeout { request });
            }
        };

    request.body = body_bytes.to_vec();
    request.body_size_bytes = request.body.len();
    request.body_truncated = false;
    Ok(BufferedBodyOutcome::Buffered(request))
}

/// Decide and perform the Stage 1 body read for `prepared`.
///
/// For the streaming gate:
/// - gRPC and a declared `Content-Length` over the limit stream from the first
///   byte (the client body itself still errors if it ends early);
/// - any other body is prefetched up to the limit: bodies that fit stay on the
///   exact legacy buffered path, and only a body that crosses the limit
///   continues as a prefix + tail stream.
///
/// For `BufferForFullBody` the legacy capped read applies and oversized bodies
/// still yield 413, so request-stage rewrite/script/breakpoint/throttle
/// semantics that rely on the complete body are unchanged.
async fn stage_acquire_request_body(
    prepared: PreparedHttpRequest,
    mode: crate::request_stream::RequestBodyMode,
    ctx: &ConnectionContext,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
) -> Result<Stage1Outcome, crate::ProxyError> {
    use crate::request_stream::{
        prefetch_request_body_up_to_limit, PrefetchOutcome, StreamingRequestBody,
    };

    let PreparedHttpRequest {
        mut request,
        body,
        ws_on_upgrade,
        is_ws_upgrade,
        declared_content_length,
    } = prepared;
    let limit = MAX_CAPTURED_BODY_BYTES;

    if mode.allows_streaming() && !is_ws_upgrade {
        // A client may wait for a reply to message one before sending
        // message two. Prefetching until EOF would deadlock such an RPC.
        let grpc = is_grpc(&request.headers);
        if grpc || declared_content_length.is_some_and(|len| len > limit as u64) {
            let streaming = StreamingRequestBody::from_start(body, declared_content_length, grpc);
            return Ok(Stage1Outcome::Streaming { request, streaming });
        }

        // Unknown (chunked / h2 without Content-Length) or small declared
        // length: read up to the cap. Bodies that fit keep every legacy
        // behaviour; only an overflow switches to streaming.
        match prefetch_request_body_up_to_limit(body).await {
            PrefetchOutcome::Complete { body } => {
                request.body_size_bytes = body.len();
                request.body = body;
                request.body_truncated = false;
                return Ok(Stage1Outcome::Parsed(ParsedRequest {
                    request,
                    ws_on_upgrade,
                }));
            }
            PrefetchOutcome::OverLimit(over_limit) => {
                let streaming = over_limit.into_streaming();
                return Ok(Stage1Outcome::Streaming { request, streaming });
            }
            PrefetchOutcome::Timeout => {
                let host = request.host.clone();
                let response_message = format!(
                    "Timed out after {}s while reading the request body.",
                    crate::timeout_for(crate::TimeoutKind::ClientBodyRead).as_secs()
                );
                tracing::warn!(
                    event = "request_body_read_timeout",
                    request_id = %request.request_id,
                    host = %host,
                    url = %request.url,
                    "request_body_read_timeout"
                );
                let response = reject_stage1_request(
                    ctx,
                    &request,
                    StatusCode::REQUEST_TIMEOUT,
                    response_message,
                    started_at,
                    started_at_instant,
                )
                .await
                .map_err(crate::ProxyError::Other)?;
                return Ok(Stage1Outcome::Rejected(response));
            }
            PrefetchOutcome::Error(message) => {
                return Err(crate::ProxyError::Other(message));
            }
        }
    }

    let buffer_reason = mode.reason();
    match stage_read_buffered_request_body(request, body).await? {
        BufferedBodyOutcome::Buffered(request) => Ok(Stage1Outcome::Parsed(ParsedRequest {
            request,
            ws_on_upgrade,
        })),
        BufferedBodyOutcome::PayloadTooLarge { request } => {
            let host = request.host.clone();
            let response_message = format!(
                "Request body exceeds the {} byte capture limit and was rejected: {} requires buffering the complete request body.",
                limit, buffer_reason
            );
            tracing::warn!(
                event = "request_body_too_large",
                request_id = %request.request_id,
                host = %host,
                url = %request.url,
                limit,
                reason = buffer_reason,
                "request_body_too_large"
            );
            let response = reject_stage1_request(
                ctx,
                &request,
                StatusCode::PAYLOAD_TOO_LARGE,
                response_message,
                started_at,
                started_at_instant,
            )
            .await
            .map_err(crate::ProxyError::Other)?;
            Ok(Stage1Outcome::Rejected(response))
        }
        BufferedBodyOutcome::RequestTimeout { request } => {
            let host = request.host.clone();
            let response_message = format!(
                "Timed out after {}s while reading the request body.",
                crate::timeout_for(crate::TimeoutKind::ClientBodyRead).as_secs()
            );
            tracing::warn!(
                event = "request_body_read_timeout",
                request_id = %request.request_id,
                host = %host,
                url = %request.url,
                "request_body_read_timeout"
            );
            let response = reject_stage1_request(
                ctx,
                &request,
                StatusCode::REQUEST_TIMEOUT,
                response_message,
                started_at,
                started_at_instant,
            )
            .await
            .map_err(crate::ProxyError::Other)?;
            Ok(Stage1Outcome::Rejected(response))
        }
    }
}

// ---------------------------------------------------------------------------
// Stage 2: Apply request rules
// ---------------------------------------------------------------------------

/// Return value for [`stage_apply_request_rules`].
struct RequestRulesResult {
    rule_snapshot: Arc<crate::RuntimeRuleSnapshot>,
    local_response: Option<UpstreamResponse>,
    map_traces: Vec<crate::MapTrace>,
    rewrite_traces: Vec<crate::RewriteTrace>,
    script_traces: Vec<aiproxy_rule_engine::ScriptTrace>,
    throttle_selection: Option<crate::ThrottleRuntimeSelection>,
}

/// Apply runtime rewrite/map/throttle rules, then script rules if no local response yet.
async fn stage_apply_request_rules(
    ctx: &ConnectionContext,
    rule_snapshot: Arc<crate::RuntimeRuleSnapshot>,
    request: &mut ParsedProxyRequest,
    is_h2: bool,
) -> Result<RequestRulesResult, crate::ProxyError> {
    let RequestRuntimeOutcome {
        local_response,
        map_traces,
        rewrite_traces,
        throttle_selection,
    } = crate::apply_request_runtime_rules_with_snapshot(
        &rule_snapshot,
        &ctx.throttle_manager,
        &ctx.workspace_id,
        request,
        is_h2,
    )
    .map_err(crate::ProxyError::RuleError)?;

    let mut local_response = local_response;
    let mut script_traces = Vec::new();

    if local_response.is_none() {
        // H6: script execution is now offloaded to spawn_blocking, so this
        // stage is async and must be awaited by its caller.
        let script_outcome =
            apply_request_script_rules(&ctx.script_manager, &ctx.workspace_id, request).await;
        local_response = script_outcome.local_response;
        script_traces.extend(script_outcome.traces);
    }

    Ok(RequestRulesResult {
        rule_snapshot,
        local_response,
        map_traces,
        rewrite_traces,
        script_traces,
        throttle_selection,
    })
}

// ---------------------------------------------------------------------------
// Stage 3: Request-stage breakpoint interception
// ---------------------------------------------------------------------------

/// Outcome of request-stage breakpoint interception.
//
// `Forward` carries several trace Vecs plus an edited request, making it much
// larger than Drop/Mock. Boxing those fields would ripple through every match
// arm and the pipeline callers, so for now we accept the size difference (the
// enum is constructed once per request and lives on the stack briefly). Box the
// `Forward` fields if this ever shows up in allocation profiling.
#[allow(clippy::large_enum_variant)]
enum BreakpointRequestOutcome {
    /// The request was dropped by a breakpoint.
    Drop(ProxyResponse),
    /// A mock response was produced by a breakpoint (session already sent).
    Mock(ProxyResponse),
    /// No breakpoint matched or Forward was chosen — continue the pipeline.
    Forward {
        map_traces: Vec<crate::MapTrace>,
        rewrite_traces: Vec<crate::RewriteTrace>,
        script_traces: Vec<aiproxy_rule_engine::ScriptTrace>,
        throttle_traces: Vec<crate::ThrottleTrace>,
        /// When a breakpoint Forward resolution carried user edits (header/
        /// query/body changes), the edited request is returned here so the
        /// caller forwards the modified request upstream instead of the
        /// original. `None` when no breakpoint matched or the resolution had
        /// no edits.
        edited_request: Option<ParsedProxyRequest>,
    },
}

/// Intercept the request at breakpoint stage. Handles Drop/Mock/Forward.
///
/// For Mock, also applies response rewrite/script rules and response throttle
/// (because a mock breakpoint directly creates a response).
#[allow(clippy::too_many_arguments)]
async fn stage_intercept_request_breakpoint(
    ctx: &ConnectionContext,
    rule_snapshot: &crate::RuntimeRuleSnapshot,
    request: &ParsedProxyRequest,
    is_h2: bool,
    throttle_selection: &Option<crate::ThrottleRuntimeSelection>,
    map_traces: Vec<crate::MapTrace>,
    rewrite_traces: Vec<crate::RewriteTrace>,
    script_traces: Vec<aiproxy_rule_engine::ScriptTrace>,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
) -> Result<BreakpointRequestOutcome, crate::ProxyError> {
    let mut rewrite_traces = rewrite_traces;
    let mut script_traces = script_traces;
    let mut throttle_traces = Vec::new();

    // Clone request mutably for intercept_request_stage (needs &mut).
    let mut request_mut = request.clone();
    let resolution = intercept_request_stage(
        &ctx.breakpoint_manager,
        &ctx.event_emitter,
        &mut request_mut,
        ctx.stopped.as_ref(),
    )
    .await
    .map_err(crate::ProxyError::Other)?;
    let Some(resolution) = resolution else {
        return Ok(BreakpointRequestOutcome::Forward {
            map_traces,
            rewrite_traces,
            script_traces,
            throttle_traces,
            edited_request: None,
        });
    };

    match resolution.action {
        BreakpointActionKind::Drop => {
            let message = "The request was dropped by the active breakpoint rule.";
            let drop_detail = build_breakpoint_drop_detail(
                &request_mut,
                started_at,
                started_at_instant,
                breakpoint_drop_status(ctx),
                message,
                None,
                map_traces,
                rewrite_traces,
                script_traces,
                throttle_traces,
            );
            log_capture_send_result(
                "session_send_dropped",
                ctx.send_session(drop_detail, CaptureSendMode::Terminal)
                    .await,
            );
            let response = handle_drop_action(ctx)?;
            Ok(BreakpointRequestOutcome::Drop(response))
        }
        BreakpointActionKind::Mock => {
            // Populated by the response throttle below; when Some, the mock
            // response body is wrapped with per-chunk download shaping.
            let mut response_download_kbps: Option<u32> = None;
            let Some(ref mock) = resolution.mock else {
                return Ok(BreakpointRequestOutcome::Forward {
                    map_traces,
                    rewrite_traces,
                    script_traces,
                    throttle_traces,
                    edited_request: None,
                });
            };

            // Apply request throttle if configured for request stage.
            if let Some(selection) = throttle_selection
                .as_ref()
                .filter(|s| throttle_selection_matches_stage(s, "request"))
            {
                match apply_request_throttle(selection, request.body.len()).await {
                    Ok(trace) => {
                        if let Some(manager) = ctx.throttle_manager.as_ref() {
                            manager.record_trace(&trace);
                        }
                        throttle_traces.push(trace);
                    }
                    Err(failure) => {
                        if let Some(manager) = ctx.throttle_manager.as_ref() {
                            manager.record_trace(&failure.trace);
                        }
                        throttle_traces.push(failure.trace);
                        let response = build_throttle_failure_response(
                            request,
                            ctx,
                            started_at,
                            started_at_instant,
                            &failure.error,
                            map_traces,
                            throttle_traces,
                        )
                        .await?;
                        return Ok(BreakpointRequestOutcome::Drop(response));
                    }
                }
            }

            let mut mock_response = crate::build_mock_upstream_response(mock);
            rewrite_traces.extend(
                crate::apply_response_rewrite_rules_with_snapshot(
                    rule_snapshot,
                    &ctx.workspace_id,
                    request,
                    &mut mock_response,
                    is_h2,
                )
                .map_err(crate::ProxyError::RuleError)?,
            );
            script_traces.extend(
                apply_response_script_rules(
                    &ctx.script_manager,
                    &ctx.workspace_id,
                    request,
                    &mut mock_response,
                )
                .await,
            );

            // Apply response throttle if configured for response stage.
            if let Some(selection) = throttle_selection
                .as_ref()
                .filter(|s| throttle_selection_matches_stage(s, "response"))
            {
                // Mock responses are never spooled/truncated, so the in-memory
                // body length IS the true wire size — this matches the upstream
                // path's `response_body_size_bytes` basis (M10 consistency).
                match evaluate_response_throttle(selection, mock_response.response_body.len()).await
                {
                    Ok(plan) => {
                        if let Some(manager) = ctx.throttle_manager.as_ref() {
                            manager.record_trace(&plan.trace);
                        }
                        // Stash the download rate so the response body can be
                        // wrapped per-chunk below (M5/M6: real bandwidth shaping
                        // instead of an upfront sleep).
                        response_download_kbps = Some(plan.download_kbps);
                        throttle_traces.push(plan.trace);
                    }
                    // M9: response-stage packet loss drops the response. Build a
                    // 504 detail that carries the response-stage message AND all
                    // traces accumulated so far (map + rewrite + script + the
                    // throttle drop trace), aligned with the upstream response
                    // drop path below. This intentionally does NOT reuse the
                    // request-stage `build_throttle_failure_response` helper,
                    // which would emit a "request was dropped" message and drop
                    // the already-executed rewrite/script traces.
                    Err(failure) => {
                        if let Some(manager) = ctx.throttle_manager.as_ref() {
                            manager.record_trace(&failure.trace);
                        }
                        throttle_traces.push(failure.trace);
                        let response_message =
                            "The response was dropped by the active throttle profile.";
                        let mut drop_detail = build_session_detail(
                            request,
                            StatusCode::GATEWAY_TIMEOUT.as_u16(),
                            &HeaderMap::new(),
                            response_message.as_bytes(),
                            response_message.len(),
                            started_at,
                            started_at_instant,
                            ProxyTimingBreakdown {
                                connect_ms: None,
                                connection_reused: None,
                                connection_wait_ms: None,
                                dns_ms: None,
                                request_send_ms: None,
                                response_read_ms: Some(0),
                                tls_ms: None,
                                total_ms: Some(started_at_instant.elapsed().as_millis()),
                                waiting_ms: Some(started_at_instant.elapsed().as_millis()),
                            },
                            false,
                            false, // M2 skip_bodies
                        );
                        drop_detail.map_traces = map_traces;
                        drop_detail.rewrite_traces = rewrite_traces;
                        drop_detail.script_traces = script_traces;
                        drop_detail.throttle_traces = throttle_traces;
                        drop_detail.set_failure(Some(crate::SessionFailure::proxy(
                            "throttled",
                            failure.error.clone(),
                        )));
                        log_capture_send_result(
                            "session_send_dropped",
                            ctx.send_session(drop_detail, CaptureSendMode::Terminal)
                                .await,
                        );
                        tracing::warn!(
                            event = "response_throttled",
                            request_id = %request.request_id,
                            url = %request.url,
                            error = %failure.error,
                            "response_throttled"
                        );
                        let response = build_plain_text_response(
                            StatusCode::GATEWAY_TIMEOUT,
                            response_message,
                        )?;
                        return Ok(BreakpointRequestOutcome::Drop(response));
                    }
                }
            }

            let detail = build_session_detail(
                request,
                mock_response.status_code.as_u16(),
                &mock_response.response_headers,
                &mock_response.response_body,
                mock_response.response_body_size_bytes,
                started_at,
                started_at_instant,
                ProxyTimingBreakdown {
                    connect_ms: None,
                    connection_reused: None,
                    connection_wait_ms: None,
                    dns_ms: None,
                    request_send_ms: None,
                    response_read_ms: Some(0),
                    tls_ms: None,
                    total_ms: Some(started_at_instant.elapsed().as_millis()),
                    waiting_ms: Some(0),
                },
                mock_response.body_truncated,
                false, // M2 skip_bodies
            );
            send_session(
                &ctx.session_sender,
                ctx.capture_budget.as_deref(),
                detail,
                map_traces,
                rewrite_traces,
                script_traces,
                throttle_traces,
            )
            .await;

            // M5/M6: wrap the mock body with per-chunk download throttling when
            // a rate is configured. throttle_response_body returns the body
            // unchanged (boxed) when download_kbps == 0, so the no-throttle path
            // stays allocation-cheap.
            let mock_body =
                http_body_util::Full::new(bytes::Bytes::from(mock_response.response_body.clone()))
                    .map_err(|e: std::convert::Infallible| e.to_string());
            let mock_body = throttle_response_body(mock_body, response_download_kbps.unwrap_or(0));

            let response = build_hyper_response_from_upstream(
                mock_response.status_code,
                &mock_response.response_headers,
                // M3: mock breakpoint bodies are in-memory and never spooled,
                // so wrap them in a Full<Bytes> BoxBody. No explicit
                // Content-Length needed — hyper derives it from Full.
                mock_body,
                None,
                false, // Mock bodies carry their own framing; no HEAD/304 passthrough.
            )?;
            Ok(BreakpointRequestOutcome::Mock(response))
        }
        BreakpointActionKind::Forward => Ok(BreakpointRequestOutcome::Forward {
            map_traces,
            rewrite_traces,
            script_traces,
            throttle_traces,
            // `intercept_request_stage` applied the user's header/query/body
            // edits to `request_mut` (a clone). Hand it back so the caller
            // forwards the modified request upstream — otherwise the edits are
            // silently discarded (H5).
            edited_request: Some(request_mut),
        }),
    }
}

// ---------------------------------------------------------------------------
// Stage 4: Pending session + request throttle
// ---------------------------------------------------------------------------

/// Outcome of [`stage_request_throttle`].
enum PendingThrottleOutcome {
    /// Throttle failed — caller must disarm the guard, then return the response.
    ThrottleFailed {
        response: ProxyResponse,
        guard: PendingRequestCancellationGuard,
    },
    /// Success — pending session sent, throttle applied (or not configured).
    Proceed {
        guard: PendingRequestCancellationGuard,
    },
}

/// Apply request throttle after admitting the pending capture.
///
/// On throttle failure, returns the response and guard so the caller can
/// disarm the guard before returning. On success, returns the guard.
/// `throttle_traces` is updated in place via mutable reference.
async fn stage_request_throttle(
    ctx: &ConnectionContext,
    request: &ParsedProxyRequest,
    throttle_selection: &Option<crate::ThrottleRuntimeSelection>,
    map_traces: &[crate::MapTrace],
    throttle_traces: &mut Vec<crate::ThrottleTrace>,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
) -> Result<PendingThrottleOutcome, crate::ProxyError> {
    let guard = PendingRequestCancellationGuard::new(
        request.clone(),
        ctx.session_sender.clone(),
        ctx.capture_budget.clone(),
        started_at,
        started_at_instant,
        map_traces.to_vec(),
    );

    // Apply request throttle.
    if let Some(selection) = throttle_selection
        .as_ref()
        .filter(|s| throttle_selection_matches_stage(s, "request"))
    {
        match apply_request_throttle(selection, request.body.len()).await {
            Ok(trace) => {
                if let Some(manager) = ctx.throttle_manager.as_ref() {
                    manager.record_trace(&trace);
                }
                throttle_traces.push(trace);
            }
            Err(failure) => {
                if let Some(manager) = ctx.throttle_manager.as_ref() {
                    manager.record_trace(&failure.trace);
                }
                throttle_traces.push(failure.trace.clone());
                let response = build_throttle_failure_response(
                    request,
                    ctx,
                    started_at,
                    started_at_instant,
                    &failure.error,
                    map_traces.to_vec(),
                    throttle_traces.clone(),
                )
                .await?;
                return Ok(PendingThrottleOutcome::ThrottleFailed { response, guard });
            }
        }
    }

    Ok(PendingThrottleOutcome::Proceed { guard })
}

// ---------------------------------------------------------------------------
// Stage 5: Forward upstream (WS dispatch + upstream forward + timeout)
// ---------------------------------------------------------------------------

/// Outcome of [`stage_forward_upstream`].
///
/// `ProxyResponse` stays inline because boxing it would add an allocation to
/// every terminal response on the forwarding hot path.
#[allow(clippy::large_enum_variant)]
enum ForwardOutcome {
    /// Upstream request completed — caller should process the response via
    /// Stage 6.
    Completed {
        upstream_response: ForwardedResponse,
        cancellation_guard: Box<PendingRequestCancellationGuard>,
    },
    /// A terminal response has been built (e.g. 504 Gateway Timeout).
    /// The guard was already disarmed.  The caller should return this response.
    Response(ProxyResponse),
    /// Upstream forward failed with an error.  The guard is passed back so the
    /// caller can disarm it before building the error response.
    UpstreamError {
        error: crate::ProxyError,
        cancellation_guard: Box<PendingRequestCancellationGuard>,
    },
}

/// Forward the request upstream with timeout handling.
///
/// If a `local_response` was produced by request rules it is wrapped in
/// [`ForwardOutcome::Completed`] without making an upstream call.
#[allow(clippy::too_many_arguments)]
async fn stage_forward_upstream(
    request: &mut ParsedProxyRequest,
    local_response: Option<UpstreamResponse>,
    response_mode: ResponseMode,
    ctx: &ConnectionContext,
    streaming_body: Option<crate::request_stream::StreamingRequestBody>,
    mut cancellation_guard: PendingRequestCancellationGuard,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
) -> Result<ForwardOutcome, crate::ProxyError> {
    let streaming_state = streaming_body
        .as_ref()
        .map(crate::request_stream::StreamingRequestBody::state);
    // --- Forward upstream ---
    // P1-5: no outer total-duration wrapper. forward_request bounds each head
    // phase (dial / handshake / head arrival) by the upstream request timeout
    // and reports elapse as ProxyError::UpstreamTimeout, while the body is
    // bounded per-chunk by the response-body idle ceiling — so a large or
    // slow-but-alive download is never cut off at an arbitrary deadline.
    let upstream_result: Result<ForwardedResponse, crate::ProxyError> = match local_response {
        Some(local_response) => Ok(ForwardedResponse::Buffered(local_response)),
        None => {
            let host = request.host.clone();
            match crate::upstream::forward_request(
                request,
                &ctx.dns_manager,
                &ctx.workspace_id,
                Some(ctx.upstream_pool.clone()),
                ctx.verify_upstream_tls,
                Arc::clone(&ctx.tls_verify_hosts),
                ctx.upstream_proxy.clone(),
                response_mode,
                streaming_body,
            )
            .await
            {
                Ok(result) => Ok(result),
                // A head phase exceeded its budget: keep the existing 504
                // gateway-timeout session/response behavior.
                Err(crate::ProxyError::UpstreamTimeout { timeout_secs }) => {
                    // A streamed oversized upload may have captured a prefix
                    // before the upstream head timed out; carry it into the
                    // 504 session (true total + truncated marker).
                    if let Some(state) = streaming_state.as_ref() {
                        state.apply_to_request(request);
                    }
                    let response_message =
                        format!("The upstream server did not respond within {timeout_secs}s.",);
                    tracing::warn!(
                        event = "upstream_request_timed_out",
                        request_id = %request.request_id,
                        host = %host,
                        url = %request.url,
                        timeout_secs = timeout_secs,
                        "upstream_request_timed_out"
                    );
                    let mut detail = build_session_detail(
                        request,
                        StatusCode::GATEWAY_TIMEOUT.as_u16(),
                        &HeaderMap::new(),
                        response_message.as_bytes(),
                        response_message.len(),
                        started_at,
                        started_at_instant,
                        ProxyTimingBreakdown {
                            connect_ms: None,
                            connection_reused: None,
                            connection_wait_ms: None,
                            dns_ms: None,
                            request_send_ms: None,
                            response_read_ms: Some(0),
                            tls_ms: None,
                            total_ms: Some(started_at_instant.elapsed().as_millis()),
                            waiting_ms: Some(started_at_instant.elapsed().as_millis()),
                        },
                        false,
                        false, // M2 skip_bodies
                    );
                    detail.set_failure(Some(crate::SessionFailure::upstream(
                        "upstream_timeout",
                        format!("The upstream did not respond within {timeout_secs}s."),
                    )));
                    log_session_send_dropped(
                        ctx.send_session(detail, CaptureSendMode::Terminal).await,
                    );
                    cancellation_guard.disarm();
                    let response =
                        build_plain_text_response(StatusCode::GATEWAY_TIMEOUT, &response_message)?;
                    return Ok(ForwardOutcome::Response(response));
                }
                result => result,
            }
        }
    };

    match upstream_result {
        Ok(upstream_response) => Ok(ForwardOutcome::Completed {
            upstream_response,
            cancellation_guard: Box::new(cancellation_guard),
        }),
        Err(error) => Ok(ForwardOutcome::UpstreamError {
            error,
            cancellation_guard: Box::new(cancellation_guard),
        }),
    }
}

// ---------------------------------------------------------------------------
// Stage 6: Process upstream response (rules + session + breakpoint + throttle)
// ---------------------------------------------------------------------------

async fn open_response_spool(path: &Path, expected_len: usize) -> io::Result<tokio::fs::File> {
    let file = tokio::fs::File::open(path).await?;
    let metadata = file.metadata().await?;
    if !metadata.is_file() || metadata.len() != expected_len as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "spooled response length differs from the upstream body",
        ));
    }
    Ok(file)
}

/// Apply response rewrite/script rules, build session detail, handle
/// response-stage breakpoint (Drop/Mock/Forward), apply response throttle,
/// build the hyper response, then publish the final session.
#[allow(clippy::too_many_arguments)]
async fn stage_process_upstream_response(
    request: &ParsedProxyRequest,
    mut upstream_response: UpstreamResponse,
    ctx: &ConnectionContext,
    rule_snapshot: &crate::RuntimeRuleSnapshot,
    is_h2: bool,
    map_traces: Vec<crate::MapTrace>,
    mut rewrite_traces: Vec<crate::RewriteTrace>,
    mut script_traces: Vec<crate::ScriptTrace>,
    mut throttle_traces: Vec<crate::ThrottleTrace>,
    throttle_selection: &Option<crate::ThrottleRuntimeSelection>,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
    mut cancellation_guard: PendingRequestCancellationGuard,
    host: &str,
) -> Result<ProxyResponse, crate::ProxyError> {
    let mut response_body_modified = false;
    if upstream_response.body_truncated {
        tracing::warn!(
            event = "response_body_passthrough_mode",
            request_id = %request.request_id,
            url = %request.url,
            reason = "response body exceeded capture limit; skipping response mutations",
            "response_body_passthrough_mode"
        );
    } else {
        let body_fingerprint_before = body_fingerprint(&upstream_response.response_body);
        let response_rewrite_traces = match crate::apply_response_rewrite_rules_with_snapshot(
            rule_snapshot,
            &ctx.workspace_id,
            request,
            &mut upstream_response,
            is_h2,
        ) {
            Ok(traces) => traces,
            Err(error) => {
                let response_message = "The proxy could not process the upstream response.";
                let mut detail = build_session_detail(
                    request,
                    StatusCode::BAD_GATEWAY.as_u16(),
                    &HeaderMap::new(),
                    response_message.as_bytes(),
                    response_message.len(),
                    started_at,
                    started_at_instant,
                    ProxyTimingBreakdown {
                        connect_ms: Some(upstream_response.connect_ms),
                        connection_reused: upstream_response.connection_reused,
                        connection_wait_ms: upstream_response.connection_wait_ms,
                        dns_ms: Some(upstream_response.dns_ms),
                        request_send_ms: upstream_response.request_send_ms,
                        response_read_ms: Some(upstream_response.response_read_ms),
                        tls_ms: upstream_response.tls_ms,
                        total_ms: Some(started_at_instant.elapsed().as_millis()),
                        waiting_ms: Some(upstream_response.waiting_ms),
                    },
                    false,
                    false, // M2 skip_bodies
                );
                detail.set_failure(Some(crate::SessionFailure::proxy(
                    "rewrite_failed",
                    error.to_string(),
                )));
                log_session_send_dropped(ctx.send_session(detail, CaptureSendMode::Terminal).await);
                tracing::error!(
                    event = "response_processing_failed",
                    request_id = %request.request_id,
                    host = %host,
                    url = %request.url,
                    error = %error,
                    "response_processing_failed"
                );
                cancellation_guard.disarm();
                return build_plain_text_response(StatusCode::BAD_GATEWAY, response_message);
            }
        };
        rewrite_traces.extend(response_rewrite_traces);
        script_traces.extend(
            apply_response_script_rules(
                &ctx.script_manager,
                &ctx.workspace_id,
                request,
                &mut upstream_response,
            )
            .await,
        );
        response_body_modified =
            body_fingerprint(&upstream_response.response_body) != body_fingerprint_before;
    }

    let mut session_detail = build_upstream_session_detail(
        request,
        &upstream_response,
        started_at,
        started_at_instant,
        map_traces.clone(),
        rewrite_traces.clone(),
        script_traces.clone(),
        throttle_traces.clone(),
        true,
    );

    // For h2, add response pseudo header :status.
    if is_h2 {
        session_detail.response_headers.insert(
            0,
            ProxyHeaderEntry {
                name: ":status".to_string(),
                value: upstream_response.status_code.as_u16().to_string(),
                is_pseudo: Some(true),
            },
        );
    }

    // --- Response-stage breakpoint ---
    let breakpoint_resolution = if upstream_response.body_truncated {
        None
    } else {
        match intercept_response_stage(
            &ctx.breakpoint_manager,
            &ctx.event_emitter,
            request,
            upstream_response.status_code.as_u16(),
            &upstream_response.response_headers,
            &upstream_response.response_body,
            ctx.stopped.as_ref(),
        )
        .await
        {
            Ok(resolution) => resolution,
            Err(error) => {
                log_session_send_dropped(
                    ctx.send_session(session_detail, CaptureSendMode::Terminal)
                        .await,
                );
                cancellation_guard.disarm();
                return Err(crate::ProxyError::Other(error));
            }
        }
    };

    if let Some(resolution) = breakpoint_resolution {
        match resolution.action {
            BreakpointActionKind::Drop => {
                let message = "The response was dropped by the active breakpoint rule.";
                let drop_detail = build_breakpoint_drop_detail(
                    request,
                    started_at,
                    started_at_instant,
                    breakpoint_drop_status(ctx),
                    message,
                    Some(&session_detail),
                    map_traces,
                    rewrite_traces,
                    script_traces,
                    throttle_traces,
                );
                log_capture_send_result(
                    "session_send_dropped",
                    ctx.send_session(drop_detail, CaptureSendMode::Terminal)
                        .await,
                );
                cancellation_guard.disarm();
                return handle_drop_action(ctx);
            }
            BreakpointActionKind::Mock => {
                if let Some(ref mock) = resolution.mock {
                    upstream_response = crate::build_mock_upstream_response(mock);
                    response_body_modified = true;
                    session_detail = build_upstream_session_detail(
                        request,
                        &upstream_response,
                        started_at,
                        started_at_instant,
                        map_traces.clone(),
                        rewrite_traces.clone(),
                        script_traces.clone(),
                        throttle_traces.clone(),
                        false,
                    );
                }
            }
            BreakpointActionKind::Forward => {
                crate::apply_response_resolution(&resolution, &mut upstream_response);
                if resolution.modified_response_body_base64.is_some() {
                    response_body_modified = true;
                    session_detail = build_upstream_session_detail(
                        request,
                        &upstream_response,
                        started_at,
                        started_at_instant,
                        map_traces.clone(),
                        rewrite_traces.clone(),
                        script_traces.clone(),
                        throttle_traces.clone(),
                        true,
                    );
                } else {
                    if resolution.modified_response_status_code.is_some() {
                        session_detail.summary.status_code = upstream_response.status_code.as_u16();
                    }
                    if resolution.modified_response_headers.is_some() {
                        session_detail.response_headers =
                            build_header_entries_from_map(&upstream_response.response_headers);
                        session_detail.cookies = build_cookie_entries(
                            &request.request_headers,
                            &session_detail.response_headers,
                        );
                    }
                    if resolution.modified_response_status_code.is_some()
                        || resolution.modified_response_headers.is_some()
                    {
                        session_detail.raw_response_head = Some(build_raw_http_head(
                            &format!(
                                "HTTP/1.1 {} {}",
                                upstream_response.status_code.as_u16(),
                                upstream_response
                                    .status_code
                                    .canonical_reason()
                                    .unwrap_or("Unknown"),
                            ),
                            &session_detail.response_headers,
                        ));
                    }
                }
            }
        }
    }

    // --- Response trailers: sanitize + capture + decide downstream forwarding ---
    // Keep the raw HeaderMap for the wire so non-UTF-8 trailer bytes are not
    // damaged by the display-oriented ProxyHeaderEntry conversion.
    let trailers_forward_supported = is_h2 || client_accepts_trailers(request);
    let raw_trailers = upstream_response.trailers.take();
    let mut session_trailer_entries = None;
    if let Some(raw) = raw_trailers {
        let (sanitized, entries, removed) = sanitize_trailer_headers(&raw, response_body_modified);
        if !removed.is_empty() {
            tracing::debug!(
                event = "response_trailers_invalid_removed",
                request_id = %request.request_id,
                removed = %removed.join(", "),
                body_modified = response_body_modified,
                "response trailers removed by sanitization"
            );
        }
        if !sanitized.is_empty() {
            upstream_response.trailers = Some(sanitized);
            if !entries.is_empty() {
                session_trailer_entries = Some(entries);
            }
        }
    }
    session_detail.trailers = session_trailer_entries;

    // --- Response throttle ---
    // M5/M6: evaluate_response_throttle sleeps only latency_ms here; the
    // transfer delay is applied per-chunk by wrapping the response body with
    // throttle_response_body below. `response_download_kbps` carries the rate
    // down to the body construction.
    let mut response_download_kbps: u32 = 0;
    if let Some(selection) = throttle_selection
        .as_ref()
        .filter(|s| throttle_selection_matches_stage(s, "response"))
    {
        match evaluate_response_throttle(selection, upstream_response.response_body_size_bytes)
            .await
        {
            Ok(plan) => {
                if let Some(manager) = ctx.throttle_manager.as_ref() {
                    manager.record_trace(&plan.trace);
                }
                response_download_kbps = plan.download_kbps;
                throttle_traces.push(plan.trace);
                session_detail.throttle_traces = throttle_traces.clone();
            }
            // M9: response-stage packet loss drops the response. Discard the
            // upstream body and return a 504 carrying the accumulated traces.
            // The spool file (if any) is cleaned up when `upstream_response`
            // is dropped on return.
            Err(failure) => {
                if let Some(manager) = ctx.throttle_manager.as_ref() {
                    manager.record_trace(&failure.trace);
                }
                throttle_traces.push(failure.trace);
                session_detail.throttle_traces = throttle_traces.clone();
                session_detail.rewrite_traces = rewrite_traces;
                session_detail.script_traces = script_traces;
                session_detail.map_traces = map_traces;
                session_detail.set_failure(Some(crate::SessionFailure::proxy(
                    "throttled",
                    failure.error.clone(),
                )));
                log_capture_send_result(
                    "session_send_dropped",
                    ctx.send_session(session_detail, CaptureSendMode::Terminal)
                        .await,
                );
                tracing::warn!(
                    event = "response_throttled",
                    request_id = %request.request_id,
                    url = %request.url,
                    error = %failure.error,
                    "response_throttled"
                );
                // Disarm the guard: we already sent the session detail above,
                // and an armed Drop would emit a second, conflicting
                // "client-closed" detail for the same request id.
                cancellation_guard.disarm();
                return build_plain_text_response(
                    StatusCode::GATEWAY_TIMEOUT,
                    "The response was dropped by the active throttle profile.",
                );
            }
        }
    }

    // M3: stream a spooled response body back to the client instead of reading
    // the whole file into memory. We take() the spool path out of the
    // UpstreamResponse so its Drop impl does NOT delete the file before the
    // body is fully read — the CleanupStream wrapper owns the file and removes
    // it when the body stream ends (EOF, client disconnect, or hyper dropping
    // the response body).
    let forward_trailer_map = if trailers_forward_supported {
        upstream_response.trailers.clone()
    } else {
        if upstream_response.trailers.is_some() {
            tracing::debug!(
                event = "trailers_dropped_client_unsupported",
                request_id = %request.request_id,
                "client did not negotiate HTTP/1.1 trailers; dropping response trailers on the wire"
            );
        }
        None
    };
    let has_forward_trailers = forward_trailer_map.is_some();

    let spool_path = upstream_response.spooled_response_path.take();
    let (mut response_body, streamed_content_length) = if let Some(spool_path) = spool_path {
        // P3: the path was taken out of the response, so its own Drop no longer
        // owns it. Keep a guard on it until the file is opened and handed to
        // `CleanupStream`: a failed open (fd exhaustion, AV deleting the temp
        // file, disk error) would otherwise leak the spool file forever.
        let mut spool_guard = crate::upstream::SpooledResponsePathGuard::new(spool_path.clone());
        // Open and verify the exact file we will stream before publishing a
        // successful terminal record. A local read failure is a proxy error.
        let expected_len = upstream_response.response_body_size_bytes;
        let file = match open_response_spool(&spool_path, expected_len).await {
            Ok(file) => file,
            Err(error) => {
                tracing::error!(
                    event = "response_spool_reopen_failed",
                    request_id = %request.request_id,
                    error = %error,
                    "failed to reopen the complete spooled response"
                );
                let message = "The proxy could not read the complete spooled response.";
                upstream_response.status_code = StatusCode::BAD_GATEWAY;
                upstream_response.response_headers.clear();
                upstream_response.trailers = None;
                upstream_response.replace_response_body(message.as_bytes().to_vec());
                let mut failed = build_upstream_session_detail(
                    request,
                    &upstream_response,
                    started_at,
                    started_at_instant,
                    map_traces,
                    rewrite_traces,
                    script_traces,
                    throttle_traces,
                    true,
                );
                failed.set_failure(Some(crate::SessionFailure::proxy(
                    "proxy_internal",
                    message,
                )));
                log_session_send_dropped(ctx.send_session(failed, CaptureSendMode::Terminal).await);
                cancellation_guard.disarm();
                return build_plain_text_response(StatusCode::BAD_GATEWAY, message);
            }
        };
        // The file opened: ownership moves to `CleanupStream` below.
        drop(spool_guard.take());
        let reader_stream = tokio_util::io::ReaderStream::new(file);
        let cleaned = CleanupStream::new(reader_stream, spool_path);
        // StreamBody frames a Stream<Result<Frame<Bytes>, E>> as a Body.
        // ReaderStream yields Result<Bytes, io::Error>; wrap each Bytes in
        // Frame::data and translate the io::Error into the String error
        // type the rest of the proxy uses for BoxBody<Bytes, String>.
        use futures_util::TryStreamExt;
        let framed = cleaned
            .map_ok(http_body::Frame::data)
            .map_err(|e| e.to_string());
        // M5/M6: wrap with per-chunk download throttling. throttle_response_body
        // boxes the body itself and is a no-op (boxed passthrough) when
        // response_download_kbps == 0.
        let throttled = throttle_response_body(
            http_body_util::StreamBody::new(framed),
            response_download_kbps,
        );
        let length = (!has_forward_trailers).then_some(expected_len as u64);
        (throttled, length)
    } else {
        // In-memory body (small responses / responses under the spool
        // threshold). Move into Bytes; no file to clean up. hyper derives
        // the Content-Length from the finite Full<Bytes> body.
        let in_memory = http_body_util::Full::new(bytes::Bytes::from(std::mem::take(
            &mut upstream_response.response_body,
        )))
        .map_err(|e: std::convert::Infallible| e.to_string());
        (
            throttle_response_body(in_memory, response_download_kbps),
            None,
        )
    };

    // HEAD responses and 304 Not Modified carry metadata without a body; the
    // upstream's declared Content-Length must survive the empty Full<Bytes>
    // body hyper would otherwise describe as `content-length: 0`.
    let is_bodyless_metadata_response = request.method == http::Method::HEAD
        || upstream_response.status_code == StatusCode::NOT_MODIFIED;
    if let Some(trailer_map) = forward_trailer_map {
        response_body = http_body_util::BodyExt::boxed(BodyWithTrailers {
            inner: response_body,
            trailers: Some(trailer_map),
        });
    }
    let mut response = build_hyper_response_from_upstream(
        upstream_response.status_code,
        &upstream_response.response_headers,
        response_body,
        streamed_content_length,
        is_bodyless_metadata_response,
    )?;
    if !is_h2
        && has_forward_trailers
        && let Some(trailers) = upstream_response.trailers.as_ref()
    {
        let mut names: Vec<&str> = Vec::new();
        for name in trailers.keys() {
            let name_str = name.as_str();
            if !names
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(name_str))
            {
                names.push(name_str);
            }
        }
        if !names.is_empty()
            && let Ok(value) = HeaderValue::from_str(&names.join(", "))
        {
            response.headers_mut().insert(http::header::TRAILER, value);
        }
    }
    send_session(
        &ctx.session_sender,
        ctx.capture_budget.as_deref(),
        session_detail,
        map_traces,
        rewrite_traces,
        script_traces,
        throttle_traces,
    )
    .await;
    cancellation_guard.disarm();
    tracing::debug!(
        event = "request_forwarded",
        request_id = %request.request_id,
        host = %host,
        method = %request.method,
        status_code = upstream_response.status_code.as_u16(),
        url = %request.url,
        "request_forwarded"
    );
    Ok(response)
}

// ---------------------------------------------------------------------------
// Stage 6 (streaming): SSE / gRPC passthrough response
// ---------------------------------------------------------------------------

/// Finish a response that the gate selected for streaming.
///
/// After header rules and throttle selection, the handler returns the head and
/// hands the live body to hyper; a spawned task waits for the stream wrapper's
/// completion signal and then emits the terminal session record with the
/// captured prefix (up to `MAX_CAPTURED_BODY_BYTES`), total size, timing and
/// trailers.
///
/// Failure semantics differ from the buffered path on purpose: headers are
/// already on the wire, so a mid-body upstream reset/idle timeout can only
/// abort the downstream body (and is recorded as the session failure); it can
/// no longer be turned into a 502 before the first byte.
#[allow(clippy::too_many_arguments)]
async fn stage_process_streaming_response(
    mut request: ParsedProxyRequest,
    stream: StreamingUpstreamResponse,
    request_capture: Option<Arc<RequestBodyCaptureState>>,
    grpc_session: Option<GrpcLiveSession>,
    ctx: &ConnectionContext,
    rule_snapshot: &crate::RuntimeRuleSnapshot,
    throttle_selection: &Option<crate::ThrottleRuntimeSelection>,
    is_h2: bool,
    map_traces: Vec<crate::MapTrace>,
    rewrite_traces: Vec<crate::RewriteTrace>,
    script_traces: Vec<crate::ScriptTrace>,
    throttle_traces: Vec<crate::ThrottleTrace>,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
    mut cancellation_guard: PendingRequestCancellationGuard,
    host: &str,
) -> Result<ProxyResponse, crate::ProxyError> {
    let StreamingUpstreamResponse {
        status_code,
        mut response_headers,
        connect_ms,
        connection_reused,
        connection_wait_ms,
        dns_ms,
        request_send_ms,
        tls_ms,
        waiting_ms,
        via_upstream_proxy,
        response_read_started_at,
        body,
        h1_lifetime,
    } = stream;

    let grpc_response = is_grpc(&response_headers);
    let grpc_activity = grpc_response.then(|| {
        request_capture
            .as_ref()
            .and_then(|state| state.grpc_activity.clone())
            .unwrap_or_else(GrpcActivity::new)
    });
    let grpc_tap = grpc_session
        .as_ref()
        .and_then(|session| session.tap(Direction::Response, &response_headers));

    tracing::debug!(
        event = "request_forwarded",
        request_id = %request.request_id,
        host = %host,
        method = %request.method,
        status_code = status_code.as_u16(),
        url = %request.url,
        streaming = true,
        "request_forwarded"
    );

    // --- Streaming response rules ---
    // Header rewrites apply before the response head is sent. When body field
    // rewrites are planned, strip upstream length/integrity metadata first
    // (the body may change after the head is already on the wire); explicit
    // header rewrite actions then run and may set a header intentionally.
    let rewrite_kind =
        crate::streaming_response_rewrite_kind(rule_snapshot, &ctx.workspace_id, &request);
    if rewrite_kind == crate::StreamingRewriteKind::BodyFields {
        crate::strip_streaming_body_rewrite_headers(&mut response_headers);
    }
    let rewriter = crate::StreamingResponseRewrite::new(
        rule_snapshot,
        &ctx.workspace_id,
        &request,
        &mut response_headers,
    );

    // --- Response throttle (stream-safe) ---
    let mut throttle_traces = throttle_traces;
    let mut response_download_kbps = 0u32;
    if let Some(selection) = throttle_selection
        .as_ref()
        .filter(|s| throttle_selection_matches_stage(s, "response"))
    {
        match evaluate_response_throttle(selection, 0).await {
            Ok(plan) => {
                if let Some(manager) = ctx.throttle_manager.as_ref() {
                    manager.record_trace(&plan.trace);
                }
                response_download_kbps = plan.download_kbps;
                throttle_traces.push(plan.trace);
            }
            Err(failure) => {
                if let Some(manager) = ctx.throttle_manager.as_ref() {
                    manager.record_trace(&failure.trace);
                }
                throttle_traces.push(failure.trace);
                if let Some(state) = &request_capture {
                    state.apply_to_request(&mut request);
                }
                let message = "The response was dropped by the active throttle profile.";
                let mut detail = build_session_detail(
                    &request,
                    StatusCode::GATEWAY_TIMEOUT.as_u16(),
                    &HeaderMap::new(),
                    message.as_bytes(),
                    message.len(),
                    started_at,
                    started_at_instant,
                    ProxyTimingBreakdown {
                        connect_ms: Some(connect_ms),
                        connection_reused,
                        connection_wait_ms,
                        dns_ms: Some(dns_ms),
                        request_send_ms,
                        response_read_ms: Some(0),
                        tls_ms,
                        total_ms: Some(started_at_instant.elapsed().as_millis()),
                        waiting_ms: Some(waiting_ms),
                    },
                    false,
                    false,
                );
                detail.map_traces = map_traces;
                let mut all_rewrite_traces = rewrite_traces;
                all_rewrite_traces.extend(rewriter.into_traces());
                detail.rewrite_traces = all_rewrite_traces;
                detail.script_traces = script_traces;
                detail.throttle_traces = throttle_traces;
                detail.set_failure(Some(crate::SessionFailure::proxy(
                    "throttled",
                    failure.error.clone(),
                )));
                log_capture_send_result(
                    "session_send_dropped",
                    ctx.send_session(detail, CaptureSendMode::Terminal).await,
                );
                tracing::warn!(
                    event = "response_throttled",
                    request_id = %request.request_id,
                    url = %request.url,
                    error = %failure.error,
                    "response_throttled"
                );
                cancellation_guard.disarm();
                // Dropping `body`/`h1_lifetime` releases the upstream stream.
                return build_plain_text_response(StatusCode::GATEWAY_TIMEOUT, message);
            }
        }
    }

    let client_accepts_trailers = client_accepts_trailers(&request);
    let declared_trailer_names = declared_trailer_names(&response_headers);
    let forward_trailers = is_h2 || (client_accepts_trailers && !declared_trailer_names.is_empty());
    if !is_h2 && client_accepts_trailers && declared_trailer_names.is_empty() {
        tracing::debug!(
            request_id = %request.request_id,
            event = "trailers_dropped_no_declaration",
            "HTTP/1.1 streamed response has no Trailer declaration; trailers remain capture-only"
        );
    }
    let trailer_allowlist = if is_h2 {
        None
    } else {
        Some(declared_trailer_names.clone())
    };
    let mut rewrite_traces = rewrite_traces;
    let rewriter = if grpc_activity.is_some() {
        // Only header actions are allowed for a streamed RPC. Finalize their
        // traces here and keep the binary payload out of the SSE parser.
        rewrite_traces.extend(rewriter.into_traces());
        None
    } else {
        Some(rewriter)
    };
    let (completion_tx, completion_rx) = tokio::sync::oneshot::channel::<StreamOutcome>();
    let body = StreamingBody::new_with_options(
        body,
        h1_lifetime,
        completion_tx,
        crate::streaming::StreamingBodyOptions {
            grpc_activity,
            grpc_tap,
            rewriter,
            forward_trailers,
            trailer_allowlist,
            download_kbps: response_download_kbps,
            request_id: request.request_id.clone(),
        },
    );
    // The body is a live frame pump: hyper frames it as chunked for HTTP/1.1
    // (no Content-Length hint is passed) and as DATA frames + END_STREAM for
    // HTTP/2. Download rate shaping happens inside the pump so its pacing
    // sleep is separate from the downstream-stall idle timeout.
    let response_body = body.boxed();
    let mut response = build_hyper_response_from_upstream(
        status_code,
        &response_headers,
        response_body,
        None,
        false,
    )?;
    if !is_h2 && forward_trailers && !declared_trailer_names.is_empty() {
        // Insert AFTER build_hyper_response_from_upstream, whose hop-by-hop
        // filter strips any upstream `Trailer` header. Hyper's h1 encoder
        // only emits trailers that this declaration lists.
        if let Ok(value) = HeaderValue::from_str(&declared_trailer_names.join(", ")) {
            response.headers_mut().insert(http::header::TRAILER, value);
        }
    }

    // Returning the response head completes this handler future before the
    // body has been sent. Disarm the pending-request guard so it does not
    // treat that as a client cancellation; ownership of the terminal session
    // record moves to the task below, driven by the body's completion signal.
    cancellation_guard.disarm();

    let session_sender = ctx.session_sender.clone();
    let capture_budget = ctx.capture_budget.clone();
    let response_headers_for_session = response_headers;
    tokio::spawn(async move {
        let outcome = completion_rx.await;
        // The request may still have been uploading when the server sent
        // the head. Snapshot the tee only once the RPC has ended.
        if let Some(state) = &request_capture {
            state.apply_to_request(&mut request);
        }
        drop(grpc_session);
        let Ok(outcome) = outcome else {
            // The pump owns the only completion sender. If it disappears without
            // reporting an outcome (e.g. runtime shutdown or a panic), the
            // pending record admitted at stage 4 must not be left pending
            // forever: emit a terminal error record for the same session id.
            let mut detail = build_session_detail(
                &request,
                status_code.as_u16(),
                &response_headers_for_session,
                &[],
                0,
                started_at,
                started_at_instant,
                ProxyTimingBreakdown {
                    connect_ms: Some(connect_ms),
                    connection_reused,
                    connection_wait_ms,
                    dns_ms: Some(dns_ms),
                    request_send_ms,
                    response_read_ms: Some(response_read_started_at.elapsed().as_millis()),
                    tls_ms,
                    total_ms: Some(started_at_instant.elapsed().as_millis()),
                    waiting_ms: Some(waiting_ms),
                },
                false,
                true, // the streamed body never produced a captured payload
            );
            detail.rewrite_traces = rewrite_traces;
            detail.throttle_traces = throttle_traces;
            detail.set_failure(Some(crate::SessionFailure::proxy(
                "stream_pump_ended",
                "The streamed response ended without a completion signal.",
            )));
            let result = crate::capture_budget::send_session_capture(
                &session_sender,
                capture_budget.as_deref(),
                detail,
                CaptureSendMode::Terminal,
            )
            .await;
            log_capture_send_result("session_send_dropped", result);
            return;
        };
        rewrite_traces.extend(outcome.rewrite_traces.iter().cloned());
        if outcome.sse_event_size_exceeded {
            tracing::warn!(
                event = "sse_event_size_exceeded",
                request_id = %request.request_id,
                max_bytes = crate::MAX_SSE_EVENT_BYTES,
                "SSE event exceeded the streaming rewrite buffer limit; remaining bytes passed through"
            );
        }
        if response_download_kbps > 0
            && let Some(trace) = throttle_traces
                .iter_mut()
                .rev()
                .find(|trace| trace.stage == "response" && trace.outcome == "applied")
        {
            let transfer =
                crate::transfer_delay_ms(outcome.body_size_bytes, response_download_kbps);
            trace.body_bytes = outcome.body_size_bytes;
            trace.transfer_delay_ms = transfer;
            trace.delay_ms = trace.latency_ms.saturating_add(transfer);
        }
        let response_read_ms = response_read_started_at.elapsed().as_millis();
        if outcome.body_truncated {
            tracing::warn!(
                event = "response_body_truncated",
                request_id = %request.request_id,
                original_size = outcome.body_size_bytes,
                captured_size = MAX_CAPTURED_BODY_BYTES,
                spooled = false,
                streamed = true,
                "response_body_truncated"
            );
        }
        tracing::debug!(
            event = "response_streaming_finished",
            request_id = %request.request_id,
            status_code = status_code.as_u16(),
            completed = outcome.completed,
            body_size_bytes = outcome.body_size_bytes,
            body_truncated = outcome.body_truncated,
            error = outcome.error.as_deref().unwrap_or(""),
            "response_streaming_finished"
        );

        // Build the terminal detail from the captured prefix / total size.
        // `response_read_ms` covers the whole stream duration (head arrival to
        // EOF/abort), matching the buffered path's body-read timing window.
        let upstream_response = UpstreamResponse {
            // Even a frame-aligned prefix is partial on reset or timeout.
            body_truncated: outcome.body_truncated || (grpc_response && !outcome.completed),
            connect_ms,
            connection_reused,
            connection_wait_ms,
            dns_ms,
            request_send_ms,
            response_body: outcome.body,
            response_body_size_bytes: outcome.body_size_bytes,
            response_headers: response_headers_for_session,
            trailers: outcome.trailers,
            response_read_ms,
            spooled_response_path: None,
            status_code,
            tls_ms,
            waiting_ms,
            via_upstream_proxy,
        };
        let mut detail = build_upstream_session_detail(
            &request,
            &upstream_response,
            started_at,
            started_at_instant,
            map_traces,
            rewrite_traces,
            script_traces,
            throttle_traces,
            true,
        );
        if is_h2 {
            detail.response_headers.insert(
                0,
                ProxyHeaderEntry {
                    name: ":status".to_string(),
                    value: status_code.as_u16().to_string(),
                    is_pseudo: Some(true),
                },
            );
        }
        if let Some(error) = outcome.error.as_deref() {
            let failure = if error.starts_with("response stream consumer stalled") {
                crate::SessionFailure::client("client_write_stalled", error)
            } else if error.starts_with("response body idle timed out") {
                crate::SessionFailure::upstream("upstream_timeout", error)
            } else {
                crate::SessionFailure::upstream("upstream_reset", error)
            };
            detail.set_failure(Some(failure));
        } else if !outcome.completed {
            detail.set_failure(Some(crate::SessionFailure::client(
                "client_closed",
                "The client disconnected before the streamed response completed.",
            )));
        }

        let result = crate::capture_budget::send_session_capture(
            &session_sender,
            capture_budget.as_deref(),
            detail,
            CaptureSendMode::Terminal,
        )
        .await;
        log_capture_send_result("session_send_dropped", result);
    });

    Ok(response)
}

// ---------------------------------------------------------------------------
// Core request handler
// ---------------------------------------------------------------------------

pub(crate) async fn handle_http_request(
    req: hyper::Request<hyper::body::Incoming>,
    ctx: &ConnectionContext,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
) -> Result<ProxyResponse, String> {
    // --- Stage 1: Prepare request, gate the body mode, acquire the body ---
    //
    // The request-stage rule snapshot is taken BEFORE the body is consumed so
    // the streaming gate, the buffered request pipeline and the response gate
    // all agree on one rule generation for this request (P1-2).
    let prepared = stage_prepare_request(req, ctx)?;
    let is_ws_upgrade = prepared.is_ws_upgrade;
    let probe_request = &prepared.request;
    let rule_snapshot_pre_body =
        crate::capture_rule_snapshot(&ctx.rewrite_manager, &ctx.map_manager);
    let probe_throttle_selection = crate::throttle_selection_for_request(
        &ctx.throttle_manager,
        &ctx.workspace_id,
        probe_request,
    );
    let crate::request_stream::RequestBodyGate {
        mode: body_mode,
        selected_remote_map_rule,
    } = crate::request_stream::request_body_gate_with_throttle_manager(
        probe_request,
        is_ws_upgrade,
        &ctx.workspace_id,
        &rule_snapshot_pre_body,
        &ctx.script_manager,
        &ctx.breakpoint_manager,
        &probe_throttle_selection,
        &ctx.throttle_manager,
    );
    if !body_mode.allows_streaming() {
        tracing::debug!(
            event = "request_body_buffered_for_rules",
            request_id = %probe_request.request_id,
            url = %probe_request.url,
            reason = body_mode.reason(),
            "request_body_buffered_for_rules"
        );
    }

    let (mut request, ws_on_upgrade, mut streaming_body) =
        match stage_acquire_request_body(prepared, body_mode, ctx, started_at, started_at_instant)
            .await?
        {
            // 413/408 rejections are already recorded as a terminal session.
            Stage1Outcome::Rejected(response) => return Ok(response),
            Stage1Outcome::Parsed(ParsedRequest {
                request,
                ws_on_upgrade,
            }) => (request, ws_on_upgrade, None),
            Stage1Outcome::Streaming { request, streaming } => (request, None, Some(streaming)),
        };
    let is_streaming = streaming_body.is_some();
    let streaming_state = streaming_body
        .as_ref()
        .map(crate::request_stream::StreamingRequestBody::state);

    let host = request.host.clone();
    let is_h2 = ctx.mode.is_h2();

    // --- Stage 2 & 3: Apply request rules + request-stage breakpoint ---
    // The streaming gate guarantees that no request-stage rewrite, Map Local,
    // script, breakpoint or request-throttle rule matches a streaming request
    // (after the previewed Map Remote target). For a streaming request we apply
    // the already selected Map Remote rule exactly once, then recompute the
    // throttle selection on the mapped request; scripts and the breakpoint
    // remain skipped because the gate proved none match the final target.
    let mut throttle_traces: Vec<crate::ThrottleTrace> = Vec::new();
    let RequestRulesResult {
        rule_snapshot,
        local_response,
        map_traces,
        rewrite_traces,
        script_traces,
        throttle_selection,
    } = if is_streaming {
        let map_traces = selected_remote_map_rule
            .map(|rule| crate::apply_selected_remote_map_rule(&rule, &mut request))
            .unwrap_or_default();
        let throttle_selection = crate::throttle_selection_for_request(
            &ctx.throttle_manager,
            &ctx.workspace_id,
            &request,
        );
        RequestRulesResult {
            rule_snapshot: rule_snapshot_pre_body,
            local_response: None,
            map_traces,
            rewrite_traces: Vec::new(),
            script_traces: Vec::new(),
            throttle_selection,
        }
    } else {
        let applied =
            stage_apply_request_rules(ctx, rule_snapshot_pre_body, &mut request, is_h2).await?;
        match stage_intercept_request_breakpoint(
            ctx,
            &applied.rule_snapshot,
            &request,
            is_h2,
            &applied.throttle_selection,
            applied.map_traces,
            applied.rewrite_traces,
            applied.script_traces,
            started_at,
            started_at_instant,
        )
        .await?
        {
            BreakpointRequestOutcome::Drop(response) => return Ok(response),
            BreakpointRequestOutcome::Mock(response) => return Ok(response),
            BreakpointRequestOutcome::Forward {
                map_traces,
                rewrite_traces,
                script_traces,
                throttle_traces: forward_throttle_traces,
                edited_request,
            } => {
                // Adopt the breakpoint-edited request (if any) so stages 4/5
                // and the upstream forward see the user's modifications (H5).
                if let Some(edited) = edited_request {
                    request = edited;
                }
                throttle_traces = forward_throttle_traces;
                RequestRulesResult {
                    rule_snapshot: applied.rule_snapshot,
                    local_response: applied.local_response,
                    map_traces,
                    rewrite_traces,
                    script_traces,
                    throttle_selection: applied.throttle_selection,
                }
            }
        }
    };

    // Bind the live view to the final request identity before publishing the
    // pending session. No live body is stored in pending session records.
    let grpc_session = if local_response.is_none() && !is_ws_upgrade {
        ctx.grpc_live
            .begin(&request.request_id, &request.headers, request.url.path())
    } else {
        None
    };

    // --- Stage 4: Pending session + request throttle ---
    let mut pending_detail = build_pending_session_detail(&request, started_at);
    pending_detail.map_traces = map_traces.clone();
    log_capture_send_result(
        "session_send_dropped",
        crate::capture_budget::send_session_capture_with_epoch(
            &ctx.session_sender,
            ctx.capture_budget.as_deref(),
            pending_detail,
            CaptureSendMode::Pending,
            grpc_session.as_ref().map(|session| session.epoch),
        )
        .await,
    );
    let mut cancellation_guard = match stage_request_throttle(
        ctx,
        &request,
        &throttle_selection,
        &map_traces,
        &mut throttle_traces,
        started_at,
        started_at_instant,
    )
    .await?
    {
        PendingThrottleOutcome::ThrottleFailed {
            response,
            mut guard,
        } => {
            guard.disarm();
            return Ok(response);
        }
        PendingThrottleOutcome::Proceed { guard } => guard,
    };
    if let Some(state) = &streaming_state
        && state.grpc_activity.is_some()
    {
        cancellation_guard.grpc_request_capture = Some(Arc::clone(state));
    }

    // --- Stage 5a: WebSocket upgrade (after full request-stage pipeline) ---
    // Only enter WS relay if no local response was produced by rules.
    if let Some(on_upgrade) = ws_on_upgrade
        && local_response.is_none()
    {
        // Do NOT disarm the cancellation_guard before entering WS relay:
        // the handler handles all upstream failures internally (sending 502
        // sessions) and returns Ok. The guard remains as a last-resort for
        // truly unexpected errors only.
        match crate::ws_upgrade::handle_ws_upgrade_via_hyper(
            on_upgrade,
            request,
            ctx,
            started_at,
            started_at_instant,
            map_traces,
            rewrite_traces,
            script_traces,
            throttle_traces,
        )
        .await
        {
            Ok(response) => {
                cancellation_guard.disarm();
                return Ok(response);
            }
            Err(e) => {
                // Unreachable in normal operation — all upstream errors are
                // handled inside the WS handler and return Ok(502). If we
                // reach here, it's an unexpected internal error; the guard
                // will send a 499 session as a last resort.
                cancellation_guard.mark_proxy_internal(e.to_string());
                return Err(e.into());
            }
        }
    }
    // local_response is set — fall through to normal response handling below.

    // --- Stage 5b: Forward upstream ---
    // Tee streamed requests as hyper consumes them. For a request that was
    // buffered for rules, inspect only the final bytes sent upstream.
    if let Some(mut tap) = grpc_session
        .as_ref()
        .and_then(|session| session.tap(Direction::Request, &request.headers))
    {
        if let Some(body) = &mut streaming_body {
            body.set_grpc_tap(tap);
        } else {
            tap.push(&request.body);
        }
    }
    let response_mode = if local_response.is_some() {
        ResponseMode::BufferForMutation("local_response")
    } else {
        crate::streaming::response_mode_for_request(
            &request,
            &ctx.workspace_id,
            &rule_snapshot,
            &ctx.script_manager,
            &ctx.breakpoint_manager,
            &throttle_selection,
        )
    };
    let (forwarded_response, cancellation_guard) = match stage_forward_upstream(
        &mut request,
        local_response,
        response_mode,
        ctx,
        streaming_body.take(),
        cancellation_guard,
        started_at,
        started_at_instant,
    )
    .await?
    {
        ForwardOutcome::Response(response) => return Ok(response),
        ForwardOutcome::UpstreamError {
            error,
            mut cancellation_guard,
        } => {
            // Snapshot the captured prefix + true total before building ANY
            // terminal record for a streamed request.
            if let Some(state) = streaming_state.as_ref() {
                state.apply_to_request(&mut request);
            }
            let client_failure = streaming_state.as_ref().and_then(|state| state.failure());
            let is_body_timeout = matches!(error, crate::ProxyError::RequestBodyTimeout { .. })
                || client_failure
                    == Some(crate::request_stream::RequestBodyCaptureFailure::ClientBodyTimeout);
            if is_body_timeout {
                let budget = streaming_state
                    .as_ref()
                    .and_then(|state| state.grpc_activity.as_ref())
                    .map_or_else(
                        || crate::timeout_for(crate::TimeoutKind::ClientBodyRead),
                        |a| a.idle,
                    );
                let response_message = format!(
                    "Timed out after {}s while reading the request body.",
                    budget.as_secs()
                );
                tracing::warn!(
                    event = "request_body_read_timeout",
                    request_id = %request.request_id,
                    host = %host,
                    url = %request.url,
                    "request_body_read_timeout"
                );
                cancellation_guard.disarm();
                return reject_stage1_request(
                    ctx,
                    &request,
                    StatusCode::REQUEST_TIMEOUT,
                    response_message,
                    started_at,
                    started_at_instant,
                )
                .await;
            }
            if client_failure
                == Some(crate::request_stream::RequestBodyCaptureFailure::ClientBodyError)
            {
                // Client reset / broken body mid-upload: like the legacy
                // Stage-1 body read error, close the connection without a
                // response. Leave the guard armed so its Drop emits the
                // terminal 499 client_closed record that closes the pending row.
                tracing::warn!(
                    event = "request_body_read_failed",
                    request_id = %request.request_id,
                    host = %host,
                    url = %request.url,
                    error = %error,
                    "request_body_read_failed"
                );
                return Err(error.to_string());
            }
            cancellation_guard.disarm();
            return build_upstream_error_response_and_session(
                &request,
                &host,
                &error,
                ctx,
                started_at,
                started_at_instant,
            )
            .await
            .map_err(String::from);
        }
        ForwardOutcome::Completed {
            upstream_response,
            cancellation_guard,
        } => {
            if let Some(state) = streaming_state.as_ref()
                && !(state.grpc_activity.is_some()
                    && matches!(&upstream_response, ForwardedResponse::Streaming(_)))
            {
                let completed = state.is_completed();
                state.apply_to_request(&mut request);
                if !completed {
                    // The upstream answered before the client finished sending
                    // (e.g. an early 4xx/redirect). Capture holds only what was
                    // forwarded so far; mark it truncated (apply_to_request
                    // already does) and make the early-response case visible.
                    tracing::warn!(
                        event = "request_body_forwarding_incomplete",
                        request_id = %request.request_id,
                        url = %request.url,
                        captured_size = request.body.len(),
                        total_size = request.body_size_bytes,
                        "request_body_forwarding_incomplete"
                    );
                }
            }
            (upstream_response, *cancellation_guard)
        }
    };

    // --- Stage 6: Process upstream response ---
    match forwarded_response {
        ForwardedResponse::Buffered(upstream_response) => stage_process_upstream_response(
            &request,
            upstream_response,
            ctx,
            &rule_snapshot,
            is_h2,
            map_traces,
            rewrite_traces,
            script_traces,
            throttle_traces,
            &throttle_selection,
            started_at,
            started_at_instant,
            cancellation_guard,
            &host,
        )
        .await
        .map_err(String::from),
        ForwardedResponse::Streaming(streaming_response) => stage_process_streaming_response(
            request,
            streaming_response,
            streaming_state,
            grpc_session,
            ctx,
            &rule_snapshot,
            &throttle_selection,
            is_h2,
            map_traces,
            rewrite_traces,
            script_traces,
            throttle_traces,
            started_at,
            started_at_instant,
            cancellation_guard,
            &host,
        )
        .await
        .map_err(String::from),
    }
}

// ---------------------------------------------------------------------------
// URL construction from hyper parts
// ---------------------------------------------------------------------------

/// Build the target URL from hyper request parts according to ConnectionMode.
///
/// ### PlainHttp
/// - **absolute-form** (`GET http://example.com/path HTTP/1.1`): used as-is.
/// - **origin-form** (`GET /path HTTP/1.1`): reconstructed from Host header
///   as `http://<Host>/path`.
///
/// ### MitmHttps (h1)
/// - **absolute-form**: used as-is.
/// - **origin-form**: reconstructed as `https://<effective_host>/path`.
///   Host priority: URI authority > Host header > CONNECT host.
///
/// ### MitmHttps (h2)
/// - Uses `:authority` and `:path` pseudo-headers to build
///   `https://<authority><path>`.
fn build_url_from_hyper(
    parts: &hyper::http::request::Parts,
    mode: &ConnectionMode,
) -> Result<Url, crate::ProxyError> {
    match mode {
        ConnectionMode::PlainHttp => {
            let uri_str = parts.uri.to_string();
            if uri_str.starts_with("http://")
                || uri_str.starts_with("https://")
                || uri_str.starts_with("ws://")
                || uri_str.starts_with("wss://")
            {
                // absolute-form — use as-is
                Url::parse(&uri_str).map_err(|e| {
                    crate::ProxyError::Other(format!("invalid absolute-form URL: {e}"))
                })
            } else {
                // origin-form — reconstruct from Host header
                let host = parts
                    .headers
                    .get("host")
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| {
                        crate::ProxyError::Other(
                            "Host header is required for origin-form requests".to_string(),
                        )
                    })?;
                Url::parse(&format!("http://{host}{uri_str}"))
                    .map_err(|e| crate::ProxyError::Other(format!("invalid origin-form URL: {e}")))
            }
        }
        ConnectionMode::MitmHttps {
            host,
            alpn_protocol,
            ..
        } => {
            if alpn_protocol.as_deref() == Some("h2") {
                // h2: :authority + :path pseudo-headers
                let authority = parts.uri.authority().map(|a| a.as_str()).unwrap_or(host);
                let path = parts
                    .uri
                    .path_and_query()
                    .map(|pq| pq.as_str())
                    .unwrap_or("/");
                let target = format!("https://{authority}{path}");
                Url::parse(&target).map_err(|e| {
                    crate::ProxyError::Other(format!("invalid h2 URL '{target}': {e}"))
                })
            } else {
                // h1 MITM: URI may be absolute-form or origin-form
                let uri_str = parts.uri.to_string();
                let target = if uri_str.starts_with("http://")
                    || uri_str.starts_with("https://")
                    || uri_str.starts_with("ws://")
                    || uri_str.starts_with("wss://")
                {
                    uri_str
                } else if uri_str.starts_with('/') {
                    // origin-form — host priority: URI authority > Host header > CONNECT host
                    let authority = parts.uri.authority().map(|a| a.as_str());
                    let host_header = parts.headers.get("host").and_then(|v| v.to_str().ok());
                    let effective_host = authority.or(host_header).unwrap_or(host);
                    format!("https://{effective_host}{uri_str}")
                } else {
                    // authority-form (unlikely for MITM after CONNECT but handle)
                    format!("https://{uri_str}/")
                };
                Url::parse(&target).map_err(|e| {
                    crate::ProxyError::Other(format!("invalid h1 URL '{target}': {e}"))
                })
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Helper: build request headers from hyper parts
// ---------------------------------------------------------------------------

/// Build `ProxyHeaderEntry` list from hyper request parts.
/// For h2, synthesizes pseudo-headers (:method, :scheme, :authority, :path).
fn build_request_headers_from_hyper(
    parts: &hyper::http::request::Parts,
    is_h2: bool,
) -> Vec<ProxyHeaderEntry> {
    let mut request_headers: Vec<ProxyHeaderEntry> = Vec::new();

    if is_h2 {
        request_headers.push(ProxyHeaderEntry {
            name: ":method".to_string(),
            value: parts.method.as_str().to_string(),
            is_pseudo: Some(true),
        });
        request_headers.push(ProxyHeaderEntry {
            name: ":scheme".to_string(),
            value: "https".to_string(),
            is_pseudo: Some(true),
        });
        if let Some(authority) = parts.uri.authority() {
            request_headers.push(ProxyHeaderEntry {
                name: ":authority".to_string(),
                value: authority.as_str().to_string(),
                is_pseudo: Some(true),
            });
        }
        if let Some(pq) = parts.uri.path_and_query() {
            request_headers.push(ProxyHeaderEntry {
                name: ":path".to_string(),
                value: pq.as_str().to_string(),
                is_pseudo: Some(true),
            });
        }
    }

    for (name, value) in &parts.headers {
        let value_str = value
            .to_str()
            .map(str::to_string)
            .unwrap_or_else(|_| String::from_utf8_lossy(value.as_bytes()).to_string());
        request_headers.push(ProxyHeaderEntry {
            name: name.as_str().to_string(),
            value: value_str,
            is_pseudo: if name.as_str().starts_with(':') {
                Some(true)
            } else {
                None
            },
        });
    }

    request_headers
}

// ---------------------------------------------------------------------------
// Upstream header building
// ---------------------------------------------------------------------------

/// Build a `HeaderMap` from hyper headers, filtering out pseudo-headers
/// and hop-by-hop headers that should not be forwarded upstream.
fn build_upstream_headers_from_hyper(
    headers: &hyper::http::HeaderMap,
) -> Result<HeaderMap, crate::ProxyError> {
    let is_ws_upgrade = headers
        .get("upgrade")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    // H2: RFC 7230 §6.1 — strip headers named in `Connection` plus the standard
    // hop-by-hop set.
    let strip =
        crate::hop_by_hop_strip_set(headers.iter().map(|(n, v)| (n.as_str(), v.as_bytes())));

    let mut header_map = HeaderMap::new();
    for (name, value) in headers {
        // Skip pseudo-headers (h2).
        if name.as_str().starts_with(':') {
            continue;
        }
        if should_skip_hyper_header(name, is_ws_upgrade) {
            continue;
        }
        if crate::should_strip_hop_by_hop(name.as_str(), &strip, is_ws_upgrade) {
            continue;
        }
        header_map.append(name.clone(), value.clone());
    }
    Ok(header_map)
}

fn should_skip_hyper_header(name: &hyper::http::header::HeaderName, is_ws_upgrade: bool) -> bool {
    let name_str = name.as_str();
    if !is_ws_upgrade {
        return name_str.eq_ignore_ascii_case("host")
            || name_str.eq_ignore_ascii_case("connection")
            || name_str.eq_ignore_ascii_case("proxy-connection")
            || name_str.eq_ignore_ascii_case("content-length")
            || name_str.eq_ignore_ascii_case("transfer-encoding");
    }
    // For WS upgrades, skip host + proxy-connection + content-length + transfer-encoding.
    name_str.eq_ignore_ascii_case("host")
        || name_str.eq_ignore_ascii_case("proxy-connection")
        || name_str.eq_ignore_ascii_case("content-length")
        || name_str.eq_ignore_ascii_case("transfer-encoding")
}

// ---------------------------------------------------------------------------
// Hyper response building helpers
// ---------------------------------------------------------------------------

/// M3: a stream wrapper that owns a spool file and deletes it when dropped.
///
/// `tokio_util::io::ReaderStream` produces a `Stream<Result<Bytes, io::Error>>`
/// from a `tokio::fs::File`. This wrapper transparently forwards the stream
/// and, on drop — which happens when the body reaches EOF, the client
/// disconnects, or hyper drops the response body — removes the spool file via
/// `spawn_blocking` (mirroring `UpstreamResponse::clear_spooled_response` so
/// the worker thread is not blocked on a slow temp dir / AV scan). This is the
/// only owner of the spool path once it is `take()`n from `UpstreamResponse`,
/// so the file is never deleted before the body is fully streamed.
/// A response body that emits a trailers frame after the inner body ends.
/// `size_hint` becomes unknown while trailers are pending so HTTP/1.1 uses
/// chunked framing (required for trailers) and HTTP/2 emits DATA + trailing
/// HEADERS with END_STREAM.
struct BodyWithTrailers {
    inner: http_body_util::combinators::BoxBody<bytes::Bytes, String>,
    trailers: Option<http::HeaderMap>,
}

impl http_body::Body for BodyWithTrailers {
    type Data = bytes::Bytes;
    type Error = String;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_frame(cx) {
            std::task::Poll::Ready(Some(result)) => std::task::Poll::Ready(Some(result)),
            std::task::Poll::Ready(None) => {
                if let Some(trailers) = this.trailers.take() {
                    if trailers.is_empty() {
                        std::task::Poll::Ready(None)
                    } else {
                        std::task::Poll::Ready(Some(Ok(http_body::Frame::trailers(trailers))))
                    }
                } else {
                    std::task::Poll::Ready(None)
                }
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.trailers.is_none() && self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        if self.trailers.is_some() {
            http_body::SizeHint::default()
        } else {
            self.inner.size_hint()
        }
    }
}

/// Cheap content fingerprint used to tell whether a rule actually changed the
/// response body (so integrity/signature trailers can be invalidated only when
/// the body changed).
fn body_fingerprint(bytes: &[u8]) -> (usize, u64) {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (bytes.len(), hash)
}

struct CleanupStream<S> {
    inner: S,
    spool_path: Option<std::path::PathBuf>,
}

impl<S> CleanupStream<S> {
    fn new(inner: S, spool_path: std::path::PathBuf) -> Self {
        Self {
            inner,
            spool_path: Some(spool_path),
        }
    }
}

impl<S, B, E> futures_util::Stream for CleanupStream<S>
where
    S: futures_util::Stream<Item = Result<B, E>> + Unpin,
{
    type Item = Result<B, E>;

    fn poll_next(
        self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        // CleanupStream only forwards the inner stream; the spool_path lives
        // solely in Drop. We require S: Unpin so a simple &mut projection is
        // sound without pin-projecting. ReaderStream (our only use) is Unpin.
        let this = self.get_mut();
        Pin::new(&mut this.inner).poll_next(cx)
    }
}

impl<S> Drop for CleanupStream<S> {
    fn drop(&mut self) {
        if let Some(path) = self.spool_path.take() {
            // Release the global spool byte reservation as soon as this
            // response stream stops owning the file (P0-4), including when a
            // slow client disconnects partway through the transfer.
            crate::upstream::release_response_spool_bytes(&path);
            // Offload the remove_file so the dropping thread (a Tokio worker
            // finishing the body pump) is not blocked. Fall back to an inline
            // remove if there is no runtime (e.g. process teardown), matching
            // UpstreamResponse::clear_spooled_response.
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let _ = std::fs::remove_file(path);
                });
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Build a `hyper::Response` from an upstream status code, headers and a
/// pre-built body.
///
/// M3: the body is now passed as an already-constructed `BoxBody` so callers
/// can choose between an in-memory `Full<Bytes>` (small bodies) and a streamed
/// `StreamBody` backed by a spool file (large bodies), instead of this helper
/// always buffering the body into a `Vec<u8>`.
///
/// When `streamed_content_length` is `Some(n)` (the spooled-body case, where we
/// know the exact byte count from the spool file size), a `Content-Length:
/// n` header is emitted. This matters for the streamed path: a `StreamBody`
/// has no inherent length, so without an explicit Content-Length hyper falls
/// back to chunked transfer-encoding, which a raw-TCP client reading to EOF
/// would mis-read. The in-memory `Full<Bytes>` path needs no hint (hyper
/// derives the length from the finite body).
///
/// When `preserve_declared_content_length` is true (HEAD responses and 304
/// Not Modified), the upstream's declared Content-Length is re-emitted even
/// though the body hyper sees is empty — otherwise hyper would emit
/// `content-length: 0`, breaking HEAD metadata and 304 cache-validation
/// semantics (RFC 9110 §9.3.2 / §15.4.5).
pub(crate) fn build_hyper_response_from_upstream(
    status_code: StatusCode,
    headers: &HeaderMap,
    body: http_body_util::combinators::BoxBody<bytes::Bytes, String>,
    streamed_content_length: Option<u64>,
    preserve_declared_content_length: bool,
) -> Result<
    hyper::Response<http_body_util::combinators::BoxBody<bytes::Bytes, String>>,
    crate::ProxyError,
> {
    let mut builder = hyper::Response::builder().status(status_code);

    // H2: strip hop-by-hop headers before forwarding the response downstream
    // (RFC 7230 §6.1). This covers both the standard hop-by-hop set and any
    // header the upstream named in its `Connection` header (e.g. a custom
    // `x-foo` listed in `Connection: keep-alive, x-foo`). A 101 Switching
    // Protocols response is treated like a WS upgrade: the `Connection` and
    // `Upgrade` handshake headers are preserved.
    let is_upgrade_response = status_code == StatusCode::SWITCHING_PROTOCOLS;
    let strip =
        crate::hop_by_hop_strip_set(headers.iter().map(|(n, v)| (n.as_str(), v.as_bytes())));

    let mut declared_content_length: Option<u64> = None;
    for (name, value) in headers {
        // Content-Length and Transfer-Encoding are always dropped here; the
        // framing is re-derived below (M3) or by the body type.
        if name == CONTENT_LENGTH {
            if let Some(len) = std::str::from_utf8(value.as_bytes())
                .ok()
                .and_then(|s| s.parse().ok())
            {
                declared_content_length = Some(len);
            }
            continue;
        }
        if name == TRANSFER_ENCODING {
            continue;
        }
        if crate::should_strip_hop_by_hop(name.as_str(), &strip, is_upgrade_response) {
            continue;
        }
        builder = builder.header(name, value);
    }

    // M3: restore a Content-Length for streamed bodies so hyper uses a
    // fixed-length response instead of chunked encoding.
    if let Some(len) = streamed_content_length {
        builder = builder.header(CONTENT_LENGTH, len);
    } else if preserve_declared_content_length && let Some(len) = declared_content_length {
        builder = builder.header(CONTENT_LENGTH, len);
    }

    builder
        .body(body)
        .map_err(crate::ProxyError::ResponseBuildError)
}

/// Log a dropped session send on the failure paths that used to swallow it.
///
/// The success/terminal paths all record `session_send_dropped` when the
/// collector has disconnected; these three failure-path sends silently
/// dropped the same condition (review low batch). Kept tiny so each call
/// site stays readable.
fn log_session_send_dropped(send_result: Result<(), crate::capture_budget::CaptureSendFailure>) {
    crate::capture_budget::log_capture_send_result("session_send_dropped", send_result);
}

/// Build the session detail for a breakpoint Drop. The client receives no
/// upstream response (plain HTTP is closed; MITM gets 204), so the recorded
/// session must not keep the upstream status/body it was about to receive.
#[allow(clippy::too_many_arguments)]
fn build_breakpoint_drop_detail(
    request: &ParsedProxyRequest,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
    status_code: u16,
    message: &str,
    base: Option<&ProxySessionDetail>,
    map_traces: Vec<crate::MapTrace>,
    rewrite_traces: Vec<crate::RewriteTrace>,
    script_traces: Vec<crate::ScriptTrace>,
    throttle_traces: Vec<crate::ThrottleTrace>,
) -> ProxySessionDetail {
    let mut detail = build_session_detail(
        request,
        status_code,
        &HeaderMap::new(),
        message.as_bytes(),
        message.len(),
        started_at,
        started_at_instant,
        ProxyTimingBreakdown {
            connect_ms: None,
            connection_reused: None,
            connection_wait_ms: None,
            dns_ms: None,
            request_send_ms: None,
            response_read_ms: Some(0),
            tls_ms: None,
            total_ms: Some(started_at_instant.elapsed().as_millis()),
            waiting_ms: Some(started_at_instant.elapsed().as_millis()),
        },
        false,
        false,
    );
    if let Some(base) = base {
        detail.via_upstream_proxy = base.via_upstream_proxy;
        detail.timing_source = base.timing_source.clone();
    }
    detail.map_traces = map_traces;
    detail.rewrite_traces = rewrite_traces;
    detail.script_traces = script_traces;
    detail.throttle_traces = throttle_traces;
    detail.set_failure(Some(crate::SessionFailure::proxy(
        "breakpoint_dropped",
        message.to_string(),
    )));
    detail
}

fn breakpoint_drop_status(ctx: &ConnectionContext) -> u16 {
    match ctx.mode {
        ConnectionMode::PlainHttp => 0,
        ConnectionMode::MitmHttps { .. } => StatusCode::NO_CONTENT.as_u16(),
    }
}

/// Handle a Drop breakpoint action.
///
/// For plain HTTP connections, returns an error which causes hyper to
/// close the TCP connection without sending a response — matching the
/// old `stream.shutdown()` behavior.
///
/// For MITM connections, returns a 204 No Content response, consistent
/// with the original MITM path behavior.
fn handle_drop_action(
    ctx: &ConnectionContext,
) -> Result<
    hyper::Response<http_body_util::combinators::BoxBody<bytes::Bytes, String>>,
    crate::ProxyError,
> {
    match ctx.mode {
        ConnectionMode::PlainHttp => Err(crate::ProxyError::RequestDropped),
        ConnectionMode::MitmHttps { .. } => Ok(build_empty_response(StatusCode::NO_CONTENT)),
    }
}

/// Build an empty response with the given status code.
pub(crate) fn build_empty_response(
    status_code: StatusCode,
) -> hyper::Response<http_body_util::combinators::BoxBody<bytes::Bytes, String>> {
    hyper::Response::builder()
        .status(status_code)
        .header("Content-Length", "0")
        .body(
            http_body_util::Empty::<bytes::Bytes>::new()
                .map_err(|_: std::convert::Infallible| unreachable!())
                .boxed(),
        )
        .expect("static response builder is infallible")
}

/// Build a plain text response (e.g. for errors).
pub(crate) fn build_plain_text_response(
    status_code: StatusCode,
    message: &str,
) -> Result<
    hyper::Response<http_body_util::combinators::BoxBody<bytes::Bytes, String>>,
    crate::ProxyError,
> {
    hyper::Response::builder()
        .status(status_code)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Content-Length", message.len())
        .body(
            http_body_util::Full::new(bytes::Bytes::from(message.to_string()))
                .map_err(|e: std::convert::Infallible| e.to_string())
                .boxed(),
        )
        .map_err(crate::ProxyError::ResponseBuildError)
}

/// Build a throttle-failure response and emit the session.
async fn build_throttle_failure_response(
    request: &ParsedProxyRequest,
    ctx: &ConnectionContext,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
    error: &str,
    map_traces: Vec<crate::MapTrace>,
    throttle_traces: Vec<crate::ThrottleTrace>,
) -> Result<
    hyper::Response<http_body_util::combinators::BoxBody<bytes::Bytes, String>>,
    crate::ProxyError,
> {
    let response_message = "The request was dropped by the active throttle profile.";

    let mut detail = build_session_detail(
        request,
        StatusCode::GATEWAY_TIMEOUT.as_u16(),
        &HeaderMap::new(),
        response_message.as_bytes(),
        response_message.len(),
        started_at,
        started_at_instant,
        ProxyTimingBreakdown {
            connect_ms: None,
            connection_reused: None,
            connection_wait_ms: None,
            dns_ms: None,
            request_send_ms: None,
            response_read_ms: Some(0),
            tls_ms: None,
            total_ms: Some(started_at_instant.elapsed().as_millis()),
            waiting_ms: Some(started_at_instant.elapsed().as_millis()),
        },
        false,
        false, // M2 skip_bodies
    );
    detail.map_traces = map_traces;
    detail.throttle_traces = throttle_traces;
    detail.set_failure(Some(crate::SessionFailure::proxy("throttled", error)));
    log_capture_send_result(
        "session_send_dropped",
        ctx.send_session(detail, CaptureSendMode::Terminal).await,
    );

    tracing::warn!(
        event = "request_throttled",
        request_id = %request.request_id,
        url = %request.url,
        error = %error,
        "request_throttled"
    );

    build_plain_text_response(StatusCode::GATEWAY_TIMEOUT, response_message)
}

// ---------------------------------------------------------------------------
// Session helper
// ---------------------------------------------------------------------------

/// Send a session detail, attaching the provided traces.
async fn send_session(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: Option<&crate::capture_budget::CaptureBudget>,
    mut detail: ProxySessionDetail,
    map_traces: Vec<crate::MapTrace>,
    rewrite_traces: Vec<crate::RewriteTrace>,
    script_traces: Vec<aiproxy_rule_engine::ScriptTrace>,
    throttle_traces: Vec<crate::ThrottleTrace>,
) {
    if !map_traces.is_empty() {
        detail.map_traces = map_traces;
    }
    if !rewrite_traces.is_empty() {
        detail.rewrite_traces = rewrite_traces;
    }
    if !script_traces.is_empty() {
        detail.script_traces = script_traces;
    }
    if !throttle_traces.is_empty() {
        detail.throttle_traces = throttle_traces;
    }

    log_session_send_dropped(
        crate::capture_budget::send_session_capture(
            sender,
            budget,
            detail,
            CaptureSendMode::Terminal,
        )
        .await,
    );
}

// ---------------------------------------------------------------------------
// PendingRequestCancellationGuard
// ---------------------------------------------------------------------------

struct PendingRequestCancellationGuard {
    disarmed: bool,
    failure: crate::SessionFailure,
    grpc_request_capture: Option<Arc<RequestBodyCaptureState>>,
    map_traces: Vec<crate::MapTrace>,
    request: ParsedProxyRequest,
    sender: mpsc::Sender<ProxySessionDetail>,
    capture_budget: Option<Arc<crate::capture_budget::CaptureBudget>>,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
}

impl PendingRequestCancellationGuard {
    fn new(
        request: ParsedProxyRequest,
        sender: mpsc::Sender<ProxySessionDetail>,
        capture_budget: Option<Arc<crate::capture_budget::CaptureBudget>>,
        started_at: DateTime<Utc>,
        started_at_instant: Instant,
        map_traces: Vec<crate::MapTrace>,
    ) -> Self {
        Self {
            disarmed: false,
            grpc_request_capture: None,
            failure: crate::SessionFailure::client(
                "client_closed",
                "The client disconnected or the request was cancelled before a response completed.",
            ),
            map_traces,
            request,
            sender,
            capture_budget,
            started_at,
            started_at_instant,
        }
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }

    fn mark_proxy_internal(&mut self, message: impl Into<String>) {
        self.failure = crate::SessionFailure::proxy("proxy_internal", message);
    }
}

impl Drop for PendingRequestCancellationGuard {
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }

        let elapsed_ms = self.started_at_instant.elapsed().as_millis();
        let mut detail = build_session_detail(
            &self.request,
            CLIENT_CLOSED_REQUEST_STATUS,
            &HeaderMap::new(),
            &[],
            0,
            self.started_at,
            self.started_at_instant,
            ProxyTimingBreakdown {
                connect_ms: None,
                connection_reused: None,
                connection_wait_ms: None,
                dns_ms: None,
                request_send_ms: None,
                response_read_ms: Some(0),
                tls_ms: None,
                total_ms: Some(elapsed_ms),
                waiting_ms: Some(elapsed_ms),
            },
            false,
            true, // M2 skip_bodies
        );
        detail.map_traces = self.map_traces.clone();
        detail.timing_source = Some("proxy".to_string());
        detail.set_failure(Some(self.failure.clone()));
        // `skip_bodies` intentionally builds a bodyless terminal, but the
        // pending capture already had (or was tracking) a request body. Record
        // it as dropped so persistence does not report a confirmed empty body;
        // the response direction never arrived and stays unset here.
        if !self.request.body.is_empty()
            || (self.request.body_truncated && self.request.body_size_bytes > 0)
            || self
                .grpc_request_capture
                .as_ref()
                .is_some_and(|state| state.has_body_bytes())
        {
            detail.request_body_state = Some(crate::BodyCaptureState::Dropped);
        }

        let request_id = self.request.request_id.clone();
        let host = self.request.host.clone();
        let method = self.request.method.to_string();
        let url = self.request.url.to_string();
        let sender = self.sender.clone();
        let capture_budget = self.capture_budget.clone();

        tokio::spawn(async move {
            let result = crate::capture_budget::send_session_capture(
                &sender,
                capture_budget.as_deref(),
                detail,
                CaptureSendMode::Terminal,
            )
            .await;
            log_capture_send_result("session_send_dropped", result);

            tracing::warn!(
                event = "upstream_request_cancelled",
                request_id = %request_id,
                method = %method,
                host = %host,
                url = %url,
                reason = "client_disconnected_or_request_cancelled",
                elapsed_ms = elapsed_ms,
                "upstream_request_cancelled"
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::ConnectionMode;
    use std::sync::Arc;

    fn make_ctx(mode: ConnectionMode) -> ConnectionContext {
        let (session_sender, _) = mpsc::channel(1);
        let (ws_sender, _) = mpsc::channel(1);
        let pool = Arc::new(crate::upstream_pool::UpstreamConnectionPool::new());
        ConnectionContext {
            stopped: None,
            mode,
            grpc_live: Default::default(),
            client_addr: "127.0.0.1:0".parse().unwrap(),
            session_sender,
            capture_budget: None,
            ws_message_sender: ws_sender,
            rewrite_manager: None,
            map_manager: None,
            script_manager: None,
            throttle_manager: None,
            breakpoint_manager: None,
            dns_manager: None,
            workspace_id: "test".to_string(),
            event_emitter: None,
            upstream_pool: pool,
            verify_upstream_tls: false,
            upstream_proxy: None,
            tls_verify_hosts: Arc::from(Vec::<String>::new()),
            connection_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS)),
        }
    }

    #[tokio::test]
    async fn retired_http2_service_rejects_a_stream_before_dispatch() {
        use hyper_util::rt::{TokioExecutor, TokioIo};

        let (lifetime, stopped) = tokio::sync::watch::channel(());
        let mut ctx = make_ctx(ConnectionMode::MitmHttps {
            host: "127.0.0.1".into(),
            port: 443,
            tls_protocol: None,
            tls_cipher_suite: None,
            tls_ms: 0,
            alpn_protocol: Some("h2".into()),
        });
        ctx.stopped = Some(stopped);
        let (tx, mut sessions) = mpsc::channel(2);
        ctx.session_sender = tx;
        let (client, proxy) = tokio::io::duplex(65536);
        let service = HttpProxyService { ctx: Arc::new(ctx) };
        let server = tokio::spawn(async move {
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(proxy), service)
                .await;
        });
        let (mut sender, conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(client))
                .await
                .unwrap();
        let client = tokio::spawn(conn);
        // Exercise the service guard independently of GOAWAY delivery.
        drop(lifetime);
        let request = hyper::Request::builder()
            .uri("https://127.0.0.1/")
            .body(http_body_util::Empty::<bytes::Bytes>::new())
            .unwrap();

        let result = tokio::time::timeout(Duration::from_secs(2), sender.send_request(request))
            .await
            .unwrap();
        assert!(result.is_err());
        assert!(sessions.try_recv().is_err());
        client.abort();
        server.abort();
    }

    #[tokio::test]
    async fn grpc_duplex_forwards_and_inspects_messages_before_client_half_close() {
        use bytes::Bytes;
        use futures_util::{StreamExt, TryStreamExt};
        use http_body::Frame;
        use http_body_util::StreamBody;
        use hyper_util::rt::{TokioExecutor, TokioIo};

        let root = aiproxy_tls_manager::RootCaPair::generate().unwrap();
        let storage = Arc::new(aiproxy_tls_manager::CertStorage::new_in_temp_dir());
        let config = root
            .create_server_config_for_host(&storage, Some(vec![b"h2".to_vec()]), Some("127.0.0.1"))
            .unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let upstream = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let tls = tokio_rustls::TlsAcceptor::from(config)
                .accept(socket)
                .await
                .unwrap();
            let echo = hyper::service::service_fn(
                |req: hyper::Request<hyper::body::Incoming>| async move {
                    assert_eq!(req.headers()[http::header::TE], "trailers");
                    let mut trailers = HeaderMap::new();
                    trailers.insert("grpc-status", HeaderValue::from_static("0"));
                    let frames = req
                        .into_body()
                        .into_data_stream()
                        .map_ok(Frame::data)
                        .chain(futures_util::stream::iter([Ok(Frame::trailers(trailers))]));
                    hyper::Response::builder()
                        .header(CONTENT_TYPE, "application/grpc")
                        .body(StreamBody::new(frames))
                },
            );
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(tls), echo)
                .await;
        });

        let mut ctx = make_ctx(ConnectionMode::MitmHttps {
            host: "127.0.0.1".to_owned(),
            port,
            tls_protocol: None,
            tls_cipher_suite: None,
            tls_ms: 0,
            alpn_protocol: Some("h2".to_owned()),
        });
        let (tx, mut sessions) = mpsc::channel(2);
        ctx.session_sender = tx;
        let live = ctx.grpc_live.clone();
        live.enable();
        let (client, proxy) = tokio::io::duplex(65536);
        let service = HttpProxyService { ctx: Arc::new(ctx) };
        tokio::spawn(async move {
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(proxy), service)
                .await;
        });

        tokio::time::timeout(Duration::from_secs(10), async {
            let (mut sender, conn) =
                hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(client))
                    .await
                    .unwrap();
            tokio::spawn(conn);
            let (input, rx) = mpsc::channel::<Bytes>(1);
            let frames = futures_util::stream::unfold(rx, |mut rx| async move {
                let data = rx.recv().await?;
                Some((Ok::<_, std::convert::Infallible>(Frame::data(data)), rx))
            });
            let request = hyper::Request::builder()
                .method("POST")
                .uri(format!("https://127.0.0.1:{port}/test.Echo/Chat"))
                .header(CONTENT_TYPE, "application/grpc+proto")
                .body(StreamBody::new(Box::pin(frames)))
                .unwrap();
            let first = Bytes::from_static(b"\0\0\0\0\x02\x08\x01");
            let second = Bytes::from_static(b"\0\0\0\0\x02\x08\x02");
            input.send(first.clone()).await.unwrap();
            let mut response = sender.send_request(request).await.unwrap().into_body();
            let pending = sessions.recv().await.unwrap();
            assert_eq!(pending.summary.status_code, 0);
            assert_eq!(pending.summary.application_protocol, "grpc");

            // Each message must be observable in both directions before
            // the next request message is written or the client sends EOF.
            let mut received = Vec::new();
            for (n, expected) in [first, second].into_iter().enumerate() {
                if n > 0 {
                    input.send(expected.clone()).await.unwrap();
                }
                let start = received.len();
                while received.len() - start < expected.len() {
                    let frame = response.frame().await.unwrap().unwrap();
                    received.extend_from_slice(&frame.into_data().unwrap());
                }
                assert_eq!(&received[start..], expected.as_ref());
                let snapshot = live.snapshot(&pending.id).unwrap();
                assert_eq!(snapshot.request_count, (n + 1) as u64);
                assert_eq!(snapshot.response_count, (n + 1) as u64);
            }
            drop(input);
            let tail = response.collect().await.unwrap();
            assert_eq!(tail.trailers().unwrap()["grpc-status"], "0");
            let terminal = sessions.recv().await.unwrap();
            assert_eq!(pending.id, terminal.id);
            assert!(terminal.failure.is_none());
            assert_eq!(
                terminal.request_body.unwrap().read_bytes().unwrap(),
                received
            );
            assert_eq!(
                terminal.response_body.unwrap().read_bytes().unwrap(),
                received
            );
            assert!(live.snapshot(&terminal.id).is_none());
        })
        .await
        .expect("RPC blocked waiting for the other half of the stream to close");
        upstream.abort();
    }

    // -----------------------------------------------------------------------
    // handle_drop_action
    // -----------------------------------------------------------------------

    #[test]
    fn drop_action_plain_http_returns_error() {
        let ctx = make_ctx(ConnectionMode::PlainHttp);
        let result = handle_drop_action(&ctx);
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            crate::ProxyError::RequestDropped
        ));
    }

    #[test]
    fn drop_action_mitm_returns_204() {
        let ctx = make_ctx(ConnectionMode::MitmHttps {
            host: "example.com".to_string(),
            port: 443,
            tls_protocol: None,
            tls_cipher_suite: None,
            tls_ms: 0,
            alpn_protocol: None,
        });
        let result = handle_drop_action(&ctx);
        assert!(result.is_ok());
        let response = result.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    // -----------------------------------------------------------------------
    // resolve_target_url — ws:// / wss:// support
    // -----------------------------------------------------------------------

    #[test]
    fn resolves_ws_absolute_form() {
        use crate::http_io::resolve_target_url;
        let result = resolve_target_url("ws://echo.example.com/chat", &[]).unwrap();
        assert_eq!(result, "ws://echo.example.com/chat");
    }

    #[test]
    fn resolves_wss_absolute_form() {
        use crate::http_io::resolve_target_url;
        let result = resolve_target_url("wss://echo.example.com/chat", &[]).unwrap();
        assert_eq!(result, "wss://echo.example.com/chat");
    }

    // M3: CleanupStream must forward all bytes from the inner stream AND delete
    // the spool file when dropped. We drive the stream to completion inside a
    // tokio runtime (Drop spawns the file removal on the blocking pool), then
    // assert the file is gone and the bytes match the input.
    #[tokio::test]
    async fn m3_cleanup_stream_forwards_bytes_and_deletes_spool_file() {
        use futures_util::StreamExt;
        use std::io::Write;

        // Write a small "spool" file with known content.
        let mut tmp = std::env::temp_dir();
        tmp.push(format!(
            "aiproxy-m3-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let content = b"hello spooled world";
        {
            let mut f = std::fs::File::create(&tmp).unwrap();
            f.write_all(content).unwrap();
        }
        assert!(tmp.exists(), "precondition: spool file exists");

        let path = tmp.clone();
        // Build a stream of Result<Bytes, io::Error> (ReaderStream shape) by
        // mapping a simple vec stream; CleanupStream is generic over the inner
        // stream.
        let inner = futures_util::stream::iter(vec![Ok::<bytes::Bytes, std::io::Error>(
            bytes::Bytes::from_static(content),
        )]);
        let mut cleaned = CleanupStream::new(inner, path);

        let mut collected = Vec::new();
        while let Some(item) = cleaned.next().await {
            collected.extend_from_slice(&item.unwrap());
        }
        // Drop happens implicitly when `cleaned` goes out of scope at the end;
        // the spawn_blocking removal runs asynchronously, so give it a moment.
        drop(cleaned);
        // The Drop spawns the removal on the blocking pool; poll briefly.
        for _ in 0..50 {
            if !tmp.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        assert_eq!(collected, content);
        assert!(
            !tmp.exists(),
            "M3: CleanupStream must delete the spool file on drop"
        );
    }

    // M9 regression: a mock response that is dropped at the RESPONSE throttle
    // stage must (a) return a 504 with the response-stage message, not the
    // request-stage "request was dropped" message, and (b) preserve the
    // rewrite/script traces that already executed. The earlier implementation
    // reused the request-stage failure helper, which emitted the wrong message
    // and dropped the rewrite/script traces.
    #[tokio::test]
    async fn m9_mock_response_throttle_drop_returns_504_with_response_message_and_traces() {
        use crate::rules::ThrottleRuntimeSelection;

        let _bp_lock = crate::BREAKPOINT_WAIT_TEST_LOCK.lock().await;
        // Long breakpoint wait so the resolution (Mock) is what drives the
        // stage, not a timeout.
        let _wait_guard = crate::override_timeout_for_test(
            crate::TimeoutKind::BreakpointWait,
            std::time::Duration::from_secs(30),
        );

        // Breakpoint manager with one matching rule (matches example.com).
        let breakpoint_manager = Arc::new(BreakpointManager::new());
        breakpoint_manager.set_rules(vec![BreakpointRule {
            id: "bp-1".to_string(),
            enabled: true,
            url_pattern: "example.com".to_string(),
            methods: vec![],
            stage: BreakpointStage::Request,
            match_type: None,
        }]);

        // Throttle manager so `record_trace` is exercised (not strictly required
        // for the assertions, but mirrors production wiring).
        let throttle_manager = Arc::new(ThrottleManager::new());

        // Capture the session detail emitted by the mock-drop path.
        let (session_sender, mut session_receiver) = mpsc::channel(8);
        let pool = Arc::new(crate::upstream_pool::UpstreamConnectionPool::new());
        let (ws_sender, _) = mpsc::channel(1);
        let ctx = ConnectionContext {
            stopped: None,
            mode: ConnectionMode::PlainHttp,
            grpc_live: Default::default(),
            client_addr: "127.0.0.1:0".parse().unwrap(),
            session_sender,
            capture_budget: None,
            ws_message_sender: ws_sender,
            rewrite_manager: None,
            map_manager: None,
            script_manager: None,
            throttle_manager: Some(throttle_manager),
            breakpoint_manager: Some(breakpoint_manager.clone()),
            dns_manager: None,
            workspace_id: "test".to_string(),
            event_emitter: None,
            upstream_pool: pool,
            verify_upstream_tls: false,
            upstream_proxy: None,
            tls_verify_hosts: Arc::from(Vec::<String>::new()),
            connection_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS)),
        };

        // Throttle selection with 100% packet loss and a response-stage rule.
        // `evaluate_response_throttle` rolls the loss BEFORE sleeping latency, so
        // the response is dropped on the first call. The configured unit is
        // percent, so 100.0 (not 1.0) is a guaranteed drop.
        let throttle_selection = Some(ThrottleRuntimeSelection {
            profile: ThrottleProfileData {
                id: "p1".to_string(),
                download_kbps: 0,
                enabled: true,
                latency_ms: 0,
                name: "lossy".to_string(),
                note: None,
                packet_loss_ratio: 100.0,
                preset: false,
                upload_kbps: 0,
                workspace_id: "test".to_string(),
            },
            rule: Some(ThrottleRuleData {
                id: "tr-1".to_string(),
                enabled: true,
                methods: vec![],
                name: "lossy-rule".to_string(),
                note: None,
                priority: 1,
                profile_id: "p1".to_string(),
                stage: "response".to_string(),
                url_pattern: "example.com".to_string(),
                workspace_id: "test".to_string(),
                match_type: None,
            }),
        });

        // Pre-existing rewrite + script traces that the mock-drop path MUST
        // preserve on the emitted 504 session detail.
        let rewrite_traces = vec![RewriteTrace {
            duration_ms: 1,
            entries: Vec::new(),
            outcome: "applied".to_string(),
            rule_id: "rw-1".to_string(),
            rule_name: "rewrite".to_string(),
            rewrite_type: "header".to_string(),
            stage: "response".to_string(),
        }];
        let script_traces = vec![ScriptTrace {
            duration_ms: 1,
            entries: Vec::new(),
            outcome: ScriptRunOutcome::Success,
            rule_id: "sc-1".to_string(),
            rule_name: "script".to_string(),
            stage: ScriptTraceStage::Response,
        }];

        let started_at = chrono::Utc::now();
        let started_at_instant = Instant::now();

        // Drive the breakpoint mock stage. The interceptor registers a pending
        // entry keyed on the request id, so resolve it with a Mock action once
        // the task has had a chance to register. The ctx is moved into the
        // task (it owns the session_sender half); we keep `breakpoint_manager`
        // separately (it's an Arc) to resolve the pending entry.
        let request_clone = make_proxy_request_for_mock_drop_test("sess-m9-mock");
        let rule_snapshot = crate::capture_rule_snapshot(&ctx.rewrite_manager, &ctx.map_manager);
        let handle = tokio::spawn(async move {
            stage_intercept_request_breakpoint(
                &ctx,
                &rule_snapshot,
                &request_clone,
                false,
                &throttle_selection,
                Vec::new(),
                rewrite_traces,
                script_traces,
                started_at,
                started_at_instant,
            )
            .await
        });

        // Give the interceptor a moment to register its pending entry, then
        // resolve with a Mock action (200 OK mock body).
        for _ in 0..50 {
            if breakpoint_manager.pending_contains("sess-m9-mock") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let mock_resolution = BreakpointResolution {
            session_id: "sess-m9-mock".to_string(),
            action: BreakpointActionKind::Mock,
            mock: Some(MockResponse {
                status_code: 200,
                headers: Vec::new(),
                body_base64: None,
            }),
            modified_request_headers: None,
            modified_request_query_params: None,
            modified_request_body_base64: None,
            modified_response_body_base64: None,
            modified_response_headers: None,
            modified_response_status_code: None,
        };
        breakpoint_manager
            .resolve("sess-m9-mock", mock_resolution)
            .expect("resolve must succeed");

        let outcome = handle.await.expect("task must not panic").expect("ok");
        match outcome {
            BreakpointRequestOutcome::Drop(response) => {
                // 504, not the mock 200.
                assert_eq!(
                    response.status(),
                    StatusCode::GATEWAY_TIMEOUT,
                    "mock dropped at response throttle stage must return 504"
                );
            }
            BreakpointRequestOutcome::Mock(_) => panic!("expected Drop, got Mock"),
            BreakpointRequestOutcome::Forward { .. } => panic!("expected Drop, got Forward"),
        }

        // The emitted session detail must carry the RESPONSE-stage message and
        // preserve the rewrite + script traces.
        let detail = session_receiver
            .recv()
            .await
            .expect("a 504 session detail must be emitted");

        // Body carries the response-stage message (not "request was dropped").
        let body_text = detail
            .response_body
            .as_ref()
            .and_then(|b| b.inline_text())
            .unwrap_or_default();
        assert!(
            body_text.contains("response was dropped"),
            "mock-drop 504 body must use the response-stage message; got: {body_text:?}"
        );
        assert!(
            !body_text.contains("request was dropped"),
            "mock-drop 504 body must NOT use the request-stage message; got: {body_text:?}"
        );

        // Rewrite + script traces preserved (the request-stage helper dropped them).
        assert_eq!(
            detail.summary.status_code,
            StatusCode::GATEWAY_TIMEOUT.as_u16(),
            "session detail status must be 504"
        );
        assert!(
            detail.rewrite_traces.iter().any(|t| t.rule_id == "rw-1"),
            "rewrite trace must be preserved on the mock-drop detail"
        );
        assert!(
            detail.script_traces.iter().any(|t| t.rule_id == "sc-1"),
            "script trace must be preserved on the mock-drop detail"
        );
        assert!(
            detail
                .throttle_traces
                .iter()
                .any(|t| t.stage == "response" && t.outcome == "dropped"),
            "a response-stage dropped throttle trace must be present"
        );
    }

    /// Minimal `ParsedProxyRequest` for the M9 mock-drop test (matches the
    /// breakpoint rule's `example.com` pattern).
    fn make_proxy_request_for_mock_drop_test(session_id: &str) -> ParsedProxyRequest {
        let parsed_url = Url::parse("http://example.com/test").unwrap();
        ParsedProxyRequest {
            body: Vec::new(),
            body_size_bytes: 0,
            body_truncated: false,
            client_address: Some("127.0.0.1:54321".to_string()),
            headers: HeaderMap::new(),
            host: "example.com".to_string(),
            method: Method::GET,
            path: build_request_path(&parsed_url),
            protocol: "http".to_string(),
            query_params: build_query_params(&parsed_url),
            raw_request: "GET /test HTTP/1.1\r\nHost: example.com\r\n\r\n".to_string(),
            request_headers: Vec::new(),
            request_id: session_id.to_string(),
            url: parsed_url,
            tls_cipher_suite: None,
            tls_protocol: None,
        }
    }

    #[tokio::test]
    async fn missing_spool_reports_proxy_failure_instead_of_success() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = make_ctx(ConnectionMode::PlainHttp);
        let (sender, mut sessions) = mpsc::channel(2);
        ctx.session_sender = sender;
        let request = make_proxy_request_for_mock_drop_test("missing-spool");
        let started = Utc::now();
        let instant = Instant::now();
        let guard = PendingRequestCancellationGuard::new(
            request.clone(),
            ctx.session_sender.clone(),
            None,
            started,
            instant,
            Vec::new(),
        );
        let mut upstream = crate::build_mock_upstream_response(&crate::MockResponse {
            status_code: 200,
            headers: Vec::new(),
            body_base64: None,
        });
        upstream.spooled_response_path = Some(dir.path().join("missing.body"));
        upstream.body_truncated = true;
        upstream.response_body_size_bytes = MAX_CAPTURED_BODY_BYTES + 1;
        let rules = crate::capture_rule_snapshot(&ctx.rewrite_manager, &ctx.map_manager);

        let response = stage_process_upstream_response(
            &request,
            upstream,
            &ctx,
            &rules,
            false,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            &None,
            started,
            instant,
            guard,
            &request.host,
        )
        .await
        .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let detail = sessions.try_recv().unwrap();
        assert_eq!(detail.summary.status_code, 502);
        assert_eq!(detail.failure.unwrap().origin, "proxy");
        assert!(sessions.try_recv().is_err());
    }

    #[tokio::test]
    async fn reopened_spool_must_have_the_complete_response_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("short.body");
        tokio::fs::write(&path, b"prefix").await.unwrap();

        let error = open_response_spool(&path, 12).await.unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn breakpoint_drop_detail_does_not_keep_the_upstream_response() {
        let request = make_proxy_request_for_mock_drop_test("sess-drop");
        let detail = build_breakpoint_drop_detail(
            &request,
            Utc::now(),
            Instant::now(),
            0,
            "The response was dropped by the active breakpoint rule.",
            None,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );

        assert_eq!(detail.summary.status_code, 0);
        assert!(detail.failure.is_some());
        let body = detail
            .response_body
            .as_ref()
            .and_then(|body| body.inline_text())
            .unwrap_or_default();
        assert!(body.contains("dropped"), "unexpected body: {body:?}");
    }

    #[test]
    fn breakpoint_drop_detail_records_the_mitm_204() {
        let request = make_proxy_request_for_mock_drop_test("sess-drop-204");
        let detail = build_breakpoint_drop_detail(
            &request,
            Utc::now(),
            Instant::now(),
            204,
            "The response was dropped by the active breakpoint rule.",
            None,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );

        assert_eq!(detail.summary.status_code, 204);
    }

    /// P0-3 residual: when a request is cancelled after its pending capture was
    /// admitted, the cancellation guard's Drop must still emit a terminal
    /// (499 + client_closed failure) even though the shared capture budget has
    /// been fully consumed by other traffic. The pending admission's reservation
    /// is what makes this terminal guaranteed; it is degraded rather than
    /// dropped, so draining the receiver yields no pending-only record.
    #[tokio::test]
    async fn cancelled_request_emits_terminal_under_capture_budget_pressure() {
        use crate::capture_budget::{
            capture_cost_session, send_session_capture, CaptureBudget, CaptureReceiver,
        };

        let limit = 64 * 1024;
        let budget = Arc::new(CaptureBudget::with_session_channel(limit, 4));
        let (sender, receiver) = mpsc::channel::<ProxySessionDetail>(4);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);

        let mut request = make_proxy_request_for_mock_drop_test("sess-cancel");
        // A 48 KiB request body makes the pending capture consume most of the
        // 64 KiB budget, mirroring the budget-pressure scenario from the server
        // regression test.
        request.body = vec![b'x'; 48 * 1024];
        let started_at = Utc::now();
        let started_at_instant = Instant::now();

        let pending_detail = build_pending_session_detail(&request, started_at);
        send_session_capture(
            &sender,
            Some(&budget),
            pending_detail,
            CaptureSendMode::Pending,
        )
        .await
        .expect("pending should be admitted within the 64 KiB budget");
        assert_eq!(budget.pending_reservation_count(), 1);

        // Consume every byte left outside the pending's terminal reserve.
        let held_outside_reserve = budget
            .hold_available_bytes_for_test()
            .expect("the 48 KiB pending leaves some non-reserved budget to consume");
        assert_eq!(budget.available_bytes(), 0);

        // An armed guard dropped here is the cancellation path: its Drop spawns
        // the terminal send for `client_closed`.
        {
            let guard = PendingRequestCancellationGuard::new(
                request.clone(),
                sender.clone(),
                Some(Arc::clone(&budget)),
                started_at,
                started_at_instant,
                Vec::new(),
            );
            drop(guard);
        }

        let pending = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .expect("pending capture is delivered")
            .expect("session receiver open");
        assert_eq!(pending.id, "sess-cancel");
        assert_eq!(pending.summary.status_code, 0);
        assert!(pending.failure.is_none());

        let terminal = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .expect("cancelled session's terminal must still be captured")
            .expect("session receiver open");
        assert_eq!(terminal.id, "sess-cancel");
        assert_eq!(terminal.summary.status_code, CLIENT_CLOSED_REQUEST_STATUS);
        let failure = terminal
            .failure
            .as_ref()
            .expect("cancellation terminal carries a failure marker");
        assert_eq!(failure.origin, "client");
        assert_eq!(failure.kind, "client_closed");
        assert_eq!(
            terminal.summary.failure.as_ref().map(|f| f.kind.as_str()),
            Some("client_closed")
        );
        // The guard already built a bodyless detail; budget pressure may strip
        // more auxiliary metadata, but the terminal marker and id survive.
        assert!(terminal.request_body.is_none());
        assert!(terminal.response_body.is_none());
        assert_eq!(
            terminal.request_body_state,
            Some(crate::BodyCaptureState::Dropped),
            "a skipped request body must not be reported as confirmed empty"
        );
        assert!(rx.try_recv().is_err(), "no duplicate terminal records");

        drop(held_outside_reserve);
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.available_bytes(), limit);
        assert_eq!(budget.session_slots_available(), Some(4));
    }
}
