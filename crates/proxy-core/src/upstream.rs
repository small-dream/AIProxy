use super::*;
use crate::error::UpstreamFailureKind;
use crate::streaming::{ForwardedResponse, ResponseMode, StreamingUpstreamResponse};
use crate::MAX_CAPTURED_BODY_BYTES;

// Test-only instrumentation that tracks how many h1 conn-driver tasks are
// currently alive. The leak being fixed (H5) is an orphaned *task* (not just a
// half-open socket): on a timed-out request the spawned driver used to keep
// running until the peer FINs. Without observing task lifetime directly this
// is invisible, so we expose a counter for the regression test below.
#[cfg(test)]
static H1_ACTIVE_CONN_DRIVERS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
static H1_CONN_DRIVER_NATURAL_COMPLETIONS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
static H1_CONN_DRIVER_ABORTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
pub(crate) fn h1_active_conn_drivers_for_test() -> usize {
    H1_ACTIVE_CONN_DRIVERS.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(test)]
pub(crate) fn h1_conn_driver_completion_breakdown_for_test() -> (usize, usize) {
    (
        H1_CONN_DRIVER_NATURAL_COMPLETIONS.load(std::sync::atomic::Ordering::SeqCst),
        H1_CONN_DRIVER_ABORTS.load(std::sync::atomic::Ordering::SeqCst),
    )
}

#[cfg(test)]
pub(crate) fn h1_pool_driver_started_for_test() {
    H1_ACTIVE_CONN_DRIVERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
pub(crate) fn h1_pool_driver_natural_completion_for_test() {
    H1_ACTIVE_CONN_DRIVERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    H1_CONN_DRIVER_NATURAL_COMPLETIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
pub(crate) fn h1_pool_driver_aborted_for_test() {
    H1_ACTIVE_CONN_DRIVERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    H1_CONN_DRIVER_ABORTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// RAII guard that aborts a spawned h1 connection-driver task on drop, unless
/// explicitly disarmed on the success path.
///
/// The h1 conn driver (`hyper::client::conn::http1::Connection`) is spawned so
/// it can drive the response body independently of the request future. If the
/// request future is dropped early — most importantly when the
/// `upstream_request_timeout` wrapper in `http_proxy.rs` elapses and drops the
/// `forward_request` future — the driver must be aborted, otherwise it keeps
/// the underlying TCP socket open (waiting on the peer) and leaks a task plus a
/// file descriptor on every timed-out request.
///
/// `disarm()` must be called exactly once on the normal success path to let the
/// driver run to completion; any other drop (error return, panic, timeout-drop)
/// aborts the driver and releases the socket promptly.
struct ConnDriverAbortOnDrop(Option<tokio::task::JoinHandle<()>>);

impl ConnDriverAbortOnDrop {
    /// Consume the guard without aborting, returning the handle for the caller
    /// to optionally keep alive. On the success path we simply drop the handle:
    /// the task becomes detached and runs to its natural completion.
    fn disarm(mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.0.take()
    }
}

impl Drop for ConnDriverAbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
            // The aborted task body never runs to completion, so it will not
            // decrement the active-driver counter itself — do it here to keep
            // the test counter accurate on the leak path.
            #[cfg(test)]
            {
                H1_ACTIVE_CONN_DRIVERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                H1_CONN_DRIVER_ABORTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            tracing::debug!(
                event = "upstream_h1_conn_driver_aborted",
                "aborted leaked h1 conn driver on early request drop"
            );
        }
    }
}

/// Header names that must never be forwarded on an HTTP/2 request.
///
/// `host` is superseded by the `:authority` pseudo-header (RFC 9113 §8.3.1);
/// the rest are connection-specific and explicitly banned (§8.2.2). A strict
/// server answers a stream carrying any of them with PROTOCOL_ERROR rather
/// than ignoring them, so they have to be dropped when a request captured from
/// an h1 client is replayed onto an h2 upstream connection.
pub(crate) fn is_h2_forbidden_request_header(name: &str) -> bool {
    // Never relay arbitrary TE values. The h2 request builder generates
    // the only legal value, "trailers", when forwarding gRPC.
    const FORBIDDEN: [&str; 7] = [
        "host",
        "connection",
        "keep-alive",
        "proxy-connection",
        "transfer-encoding",
        "upgrade",
        "te",
    ];
    FORBIDDEN
        .iter()
        .any(|forbidden| name.eq_ignore_ascii_case(forbidden))
}

/// Build the absolute-form request URI for the h2 branch.
///
/// `:authority` is derived from this URI, so it must be absolute — but it must
/// also exclude the deprecated userinfo component (`user:pass@`, forbidden in
/// `:authority` by RFC 9113 §8.3.1) and the fragment, both of which
/// `Url::as_str()` would keep. `Url` never serializes a default port, which is
/// semantically equivalent, and `host_str()` keeps IPv6 brackets — valid in an
/// authority.
pub(crate) fn h2_request_uri(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    let mut uri = match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    };
    uri.push_str(url.path());
    if let Some(query) = url.query() {
        uri.push('?');
        uri.push_str(query);
    }
    uri
}

// ---------------------------------------------------------------------------
// Upstream request forwarding & response handling
// ---------------------------------------------------------------------------

/// Bound ONE head-phase step (TCP/TLS connect, HTTP handshake, or
/// request-send + response-head wait) by the upstream request timeout
/// (P1-5). Each phase gets its own full budget; only the head phases are
/// capped — the response body is bounded per-chunk by the response-body idle
/// ceiling so large downloads and slow SSE streams are never cut off at an
/// arbitrary total duration.
async fn bound_head_phase<F, T>(fut: F) -> Result<T, ProxyError>
where
    F: std::future::Future<Output = T>,
{
    bound_head_phase_with_timeout(fut, crate::timeout_for(crate::TimeoutKind::UpstreamRequest))
        .await
}

async fn bound_head_phase_with_timeout<F, T>(
    fut: F,
    deadline: std::time::Duration,
) -> Result<T, ProxyError>
where
    F: std::future::Future<Output = T>,
{
    match tokio::time::timeout(deadline, fut).await {
        Ok(value) => Ok(value),
        Err(_) => {
            let timeout_secs = deadline.as_secs();
            tracing::warn!(
                event = "upstream_head_phase_timed_out",
                timeout_secs,
                "upstream_head_phase_timed_out"
            );
            Err(ProxyError::UpstreamTimeout { timeout_secs })
        }
    }
}

/// Bound the request-send + response-head phase.
///
/// Buffered requests keep the historical single `UpstreamRequest` bound. A
/// streaming request body is bounded in two stages:
///
/// 1. **Body phase** — the tee body enforces the lazy `ClientBodyRead` deadline
///    itself; as an outer safety net (for an upstream that stops reading, so
///    hyper never polls the body) the send future may take at most
///    `ClientBodyRead + one UpstreamRequest` from the start of this phase. If
///    that safety net fires while the client body is still incomplete, the
///    stall is reported as a client body timeout (408). A gRPC call instead
///    renews its idle budget on progress so a long upload is not cut short.
/// 2. **Head phase** — once the body stream finishes (clean EOF or failure),
///    the upstream response head gets its OWN full `UpstreamRequest` budget,
///    measured from body completion. A fast body upload followed by a silent
///    upstream therefore times out after one `UpstreamRequest`, not
///    `ClientBodyRead + UpstreamRequest`.
async fn bound_send_phase<F, T>(
    fut: F,
    streaming: Option<&crate::request_stream::StreamingSendMeta>,
) -> Result<T, ProxyError>
where
    F: std::future::Future<Output = T>,
{
    bound_send_phase_with_head_timeout(
        fut,
        streaming,
        crate::timeout_for(crate::TimeoutKind::UpstreamRequest),
    )
    .await
}

async fn bound_send_phase_with_head_timeout<F, T>(
    fut: F,
    streaming: Option<&crate::request_stream::StreamingSendMeta>,
    head_timeout: std::time::Duration,
) -> Result<T, ProxyError>
where
    F: std::future::Future<Output = T>,
{
    let Some(streaming) = streaming else {
        return bound_head_phase_with_timeout(fut, head_timeout).await;
    };
    use crate::request_stream::RequestBodyCaptureFailure;

    let body_timeout_secs = streaming.body_budget.as_secs();

    fn body_failure_error(
        failure: Option<RequestBodyCaptureFailure>,
        body_timeout_secs: u64,
    ) -> ProxyError {
        match failure {
            Some(RequestBodyCaptureFailure::ClientBodyError) => {
                ProxyError::Other("failed to read client request body".to_string())
            }
            // `ClientBodyTimeout` (or a body that is not complete and carries no
            // explicit failure) is a client-side stall -> legacy 408.
            _ => ProxyError::RequestBodyTimeout {
                timeout_secs: body_timeout_secs,
            },
        }
    }

    let mut done = streaming.state.done_receiver();
    let mut fut = std::pin::pin!(fut);

    if !*done.borrow() {
        // Stage 1: body upload + (possibly early) response head.
        let mut outer_timeout = std::pin::pin!(async {
            if let Some(activity) = &streaming.state.grpc_activity {
                activity.touch();
                activity.wait_for_idle().await;
            } else {
                tokio::time::sleep(streaming.body_budget.saturating_add(head_timeout)).await;
            }
        });
        loop {
            tokio::select! {
                biased;
                result = &mut fut => return Ok(result),
                changed = done.changed() => {
                    if changed.is_err() || *done.borrow() {
                        break;
                    }
                }
                _ = &mut outer_timeout => {
                    match streaming.state.failure() {
                        Some(failure) => {
                            return Err(body_failure_error(Some(failure), body_timeout_secs));
                        }
                        None if !streaming.state.is_completed() => {
                            streaming.state.mark_client_timeout();
                            tracing::warn!(
                                event = "request_body_read_timeout",
                                timeout_secs = body_timeout_secs,
                                "request_body_read_timeout"
                            );
                            return Err(ProxyError::RequestBodyTimeout {
                                timeout_secs: body_timeout_secs,
                            });
                        }
                        // The body completed between the watch check and the
                        // safety-net timer firing: fall through to the head
                        // phase with a fresh `UpstreamRequest` budget.
                        None => break,
                    }
                }
            }
        }
    }

    // Body finished with a failure: classify promptly (the send future may not
    // resolve cleanly once the body errored).
    if let Some(failure) = streaming.state.failure() {
        return Err(body_failure_error(Some(failure), body_timeout_secs));
    }

    // Stage 2: body completed. Ordinary requests get a fresh `UpstreamRequest`
    // budget for the response head. A live gRPC call keeps the shared
    // two-direction idle deadline: silence in the response direction alone
    // must not cut off an interactive or server-streaming RPC sooner.
    let head_timeout_secs = head_timeout.as_secs();
    let (value, wait_secs) = if let Some(activity) = &streaming.state.grpc_activity {
        tokio::select! {
            value = &mut fut => (Some(value), activity.idle.as_secs()),
            _ = activity.wait_for_idle() => (None, activity.idle.as_secs()),
        }
    } else {
        (
            tokio::time::timeout(head_timeout, &mut fut).await.ok(),
            head_timeout_secs,
        )
    };
    match value {
        Some(value) => Ok(value),
        None => {
            if let Some(failure) = streaming.state.failure() {
                return Err(body_failure_error(Some(failure), body_timeout_secs));
            }
            tracing::warn!(
                event = "upstream_head_phase_timed_out",
                timeout_secs = wait_secs,
                "upstream_head_phase_timed_out"
            );
            Err(ProxyError::UpstreamTimeout {
                timeout_secs: wait_secs,
            })
        }
    }
}

/// Forward a parsed proxy request to the upstream server and return the
/// full response (status, headers, body, timing).
///
/// `response_mode` comes from the response-stage gate in `streaming.rs`. When
/// the gate permits streaming an SSE or gRPC response, the returned variant
/// is [`ForwardedResponse::Streaming`] and the body has not been read yet.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn forward_request(
    request: &ParsedProxyRequest,
    dns_manager: &Option<Arc<DnsManager>>,
    workspace_id: &str,
    pool: Option<Arc<crate::upstream_pool::UpstreamConnectionPool>>,
    // H3: verify upstream TLS certs on new connections for this request.
    verify_upstream_tls: bool,
    // H3: per-host allowlist that forces verification even when
    // verify_upstream_tls is false.
    tls_verify_hosts: Arc<[String]>,
    // Upstream (chained) proxy to tunnel this request through, when configured.
    upstream_proxy: Option<Arc<crate::upstream_proxy::UpstreamProxyConfig>>,
    response_mode: ResponseMode,
    // P1-2: when `Some`, the client body is teed upstream instead of being
    // read from `request.body`. `None` keeps the legacy buffered forwarding.
    streaming_body: Option<crate::request_stream::StreamingRequestBody>,
) -> Result<ForwardedResponse, ProxyError> {
    use http_body_util::BodyExt;

    tracing::info!(
        event = "upstream_request_started",
        request_id = %request.request_id,
        method = %request.method,
        scheme = %request.url.scheme(),
        host = %request.host,
        url = %request.url,
        "upstream_request_started"
    );

    let dns_override_ip = resolve_dns_override(dns_manager, workspace_id, &request.host);
    if let Some(ip) = &dns_override_ip {
        tracing::info!(
            event = "dns_override_applied",
            host = %request.host,
            override_ip = %ip,
            "dns_override_applied"
        );
    }

    // Pool regular HTTP and HTTPS upstream requests. WebSocket upgrades use a
    // separate byte relay and never enter this function.
    let pool_key = crate::upstream_pool::UpstreamKey {
        scheme: request.url.scheme().to_string(),
        host: request.host.clone(),
        dns_override_ip,
        port: request.url.port().unwrap_or_else(|| {
            if request.url.scheme() == "http" {
                80
            } else {
                443
            }
        }),
    };
    let is_poolable_scheme = matches!(request.url.scheme(), "http" | "https");
    let mut streaming_body = streaming_body;
    // Snapshot the send-timing metadata at entry — BEFORE any request builder
    // consumes the streaming body. Both the h1 and h2 paths use this snapshot;
    // in particular the h2 builder `take()`s the body to attach it to the
    // request, so recomputing the meta after building the request would
    // silently drop the client-body safety net for h2 uploads.
    let streaming_send_meta = streaming_body
        .as_ref()
        .map(crate::request_stream::StreamingRequestBody::send_meta);
    let mut connection_wait_ms = 0;
    let mut pool_result = if is_poolable_scheme {
        if let Some(ref p) = pool {
            let (connection, waited_ms) = bound_head_phase(p.get_or_connect(
                &pool_key,
                verify_upstream_tls,
                Arc::clone(&tls_verify_hosts),
                upstream_proxy.clone(),
            ))
            .await?
            .map_err(ProxyError::from)?;
            connection_wait_ms = waited_ms;
            Some(connection)
        } else {
            None
        }
    } else {
        None
    };

    let h2_pooled = match pool_result.as_ref() {
        Some(crate::upstream_pool::UpstreamConnection::H2 { sender, timing }) => {
            Some((sender.clone(), timing.clone()))
        }
        _ => None,
    };
    if let Some((mut h2_sender, timing)) = h2_pooled {
        // Pooled h2 path — reuse the cached connection. A missing timing means
        // the pool handed back an already-established connection, i.e. this
        // request never dialed and has no fresh DNS/TCP/TLS numbers to report.
        let connection_reused = timing.is_none();
        let timing = timing.unwrap_or_else(|| crate::timing_connector::ConnectionTiming {
            dns_ms: 0,
            connect_ms: 0,
            tls_ms: None,
            alpn_protocol: Some("h2".to_string()),
            // A reused pooled connection carries no fresh timing, but it was
            // established under the same routing decision this request would
            // make, so report the route rather than defaulting to "direct".
            via_upstream_proxy: upstream_proxy
                .as_ref()
                .is_some_and(|proxy| !proxy.should_bypass(&request.host)),
        });

        // Factory that rebuilds the h2 request from scratch each call, so it can
        // be used for both the initial send and a single retry (M3). The h1
        // branch below still uses the shared `http_req_builder` since it sends
        // exactly once. A streaming request body (P1-2) is consumed by the
        // first build; streaming requests therefore never take the retry path.
        let h2_request_is_streaming = streaming_body.is_some();
        let build_h2_req = |streaming: &mut Option<crate::request_stream::StreamingRequestBody>| -> Result<
            http::Request<http_body_util::combinators::BoxBody<bytes::Bytes, String>>,
            ProxyError,
        > {
            // H2 carries the target in the `:authority` pseudo-header, which
            // hyper derives from the URI — so the URI must be absolute here,
            // unlike the origin-form request-target the h1 branch uses.
            let mut builder = http::Request::builder()
                .method(request.method.clone())
                .uri(h2_request_uri(&request.url));
            for (name, value) in &request.headers {
                // RFC 9113 §8.2.2/§8.3.1: an h2 request must not carry `Host`
                // (it is replaced by `:authority`) nor any connection-specific
                // header. Strict servers reject the whole stream with
                // PROTOCOL_ERROR when they appear — Google's endpoints do,
                // while others silently tolerate them, which is why this only
                // surfaced on some hosts.
                if is_h2_forbidden_request_header(name.as_str()) {
                    continue;
                }
                // Raw values keep legal non-UTF-8 bytes (obs-text) instead of
                // dropping the header.
                builder = builder.header(name.clone(), value.clone());
            }
            if crate::grpc_live::application_protocol(&request.headers) == Some("grpc") {
                // Native gRPC servers use this to detect intermediaries
                // that cannot carry the final status in HTTP/2 trailers.
                builder = builder.header(http::header::TE, "trailers");
            }
            if let Some(stream) = streaming.take() {
                // Preserve the client's declared length when known so the h2
                // upstream request carries the same framing metadata.
                if let Some(length) = stream.declared_content_length() {
                    builder = builder.header(CONTENT_LENGTH, length.to_string());
                }
                builder
                    .body::<http_body_util::combinators::BoxBody<bytes::Bytes, String>>(
                        stream.into_boxed_body(),
                    )
                    .map_err(|e| {
                        ProxyError::upstream(
                            UpstreamFailureKind::Other,
                            format!("failed to build upstream request body: {e}"),
                        )
                    })
            } else if request.body.is_empty() {
                builder
                    .body::<http_body_util::combinators::BoxBody<bytes::Bytes, String>>(
                        http_body_util::Empty::new()
                            .map_err(|_: std::convert::Infallible| unreachable!())
                            .boxed(),
                    )
                    .map_err(|e| {
                        ProxyError::upstream(
                            UpstreamFailureKind::Other,
                            format!("failed to build upstream request: {e}"),
                        )
                    })
            } else {
                builder
                    .body::<http_body_util::combinators::BoxBody<bytes::Bytes, String>>(
                        http_body_util::Full::new(bytes::Bytes::from(request.body.clone()))
                            .map_err(|_: std::convert::Infallible| unreachable!())
                            .boxed(),
                    )
                    .map_err(|e| {
                        ProxyError::upstream(
                            UpstreamFailureKind::Other,
                            format!("failed to build upstream request body: {e}"),
                        )
                    })
            }
        };

        // send_request + read
        let waiting_started_at = Instant::now();
        let initial_request = build_h2_req(&mut streaming_body)?;
        let response = match bound_send_phase(
            h2_sender.send_request(initial_request),
            streaming_send_meta.as_ref(),
        )
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(error)) => {
                // M3: the pooled connection is likely half-open (the local side
                // hasn't observed the peer's RST/FIN). Evict it. For safe/
                // idempotent methods we also retry ONCE on a freshly established
                // pooled connection so a stale pooled entry doesn't surface as a
                // spurious 502 for the first request after an idle period. We do
                // NOT retry non-idempotent methods (POST/PUT/PATCH) because the
                // upstream may already be processing the original request even
                // though the stream errored.
                if let Some(ref p) = pool {
                    p.evict_key(&pool_key).await;
                }
                if h2_request_is_streaming {
                    // The streaming body was consumed by the failed send; a
                    // retry would silently drop the body (and could duplicate an
                    // upload). Fail instead of retrying.
                    tracing::error!(
                        event = "upstream_request_send_failed",
                        request_id = %request.request_id,
                        method = %request.method,
                        scheme = %request.url.scheme(),
                        host = %request.host,
                        url = %request.url,
                        error = %error,
                        streaming_request_body = true,
                        "upstream_request_send_failed"
                    );
                    return Err(ProxyError::upstream_from_hyper(
                        "failed to send streaming upstream h2 request",
                        &error,
                    ));
                }
                let is_idempotent = matches!(
                    request.method.as_ref(),
                    "GET" | "HEAD" | "OPTIONS" | "DELETE" | "TRACE"
                );
                if !is_idempotent {
                    tracing::error!(
                        event = "upstream_request_send_failed",
                        request_id = %request.request_id,
                        method = %request.method,
                        scheme = %request.url.scheme(),
                        host = %request.host,
                        url = %request.url,
                        error = %error,
                        "upstream_request_send_failed"
                    );
                    return Err(ProxyError::upstream_from_hyper(
                        "failed to send upstream h2 request",
                        &error,
                    ));
                }
                tracing::warn!(
                    event = "upstream_request_send_failed_retrying",
                    request_id = %request.request_id,
                    method = %request.method,
                    host = %request.host,
                    url = %request.url,
                    error = %error,
                    "upstream_request_send_failed_retrying"
                );
                let retry_sender = match pool.as_ref() {
                    Some(p) => {
                        let connect = p.get_or_connect(
                            &pool_key,
                            verify_upstream_tls,
                            Arc::clone(&tls_verify_hosts),
                            upstream_proxy.clone(),
                        );
                        // The retry dial is a fresh DNS/TCP/TLS/h2 handshake, so
                        // it must be bounded exactly like the first dial above;
                        // an unbounded await here would hang the request forever
                        // on a stalled reconnect.
                        match bound_head_phase(connect).await {
                            Ok(Ok((
                                crate::upstream_pool::UpstreamConnection::H2 { sender, .. },
                                retry_wait_ms,
                            ))) => {
                                // The reconnect is a second pool checkout, so fold
                                // its queue time into the same phase rather than
                                // letting it vanish from the request's account.
                                connection_wait_ms += retry_wait_ms;
                                sender
                            }
                            Ok(Ok((crate::upstream_pool::UpstreamConnection::H1 { .. }, _))) => {
                                return Err(ProxyError::upstream(
                                    UpstreamFailureKind::Other,
                                    "upstream protocol changed from h2 to h1 during retry",
                                ));
                            }
                            Ok(Err(error)) => {
                                return Err(ProxyError::upstream(
                                    UpstreamFailureKind::Other,
                                    format!("failed to reconnect on retry: {error}"),
                                ));
                            }
                            Err(timeout @ ProxyError::UpstreamTimeout { .. }) => {
                                return Err(timeout)
                            }
                            Err(other) => return Err(other),
                        }
                    }
                    None => {
                        return Err(ProxyError::upstream(
                            UpstreamFailureKind::Other,
                            "h2 retry requested without an upstream pool",
                        ));
                    }
                };
                let mut fresh_sender = retry_sender;
                let retry_request = build_h2_req(&mut streaming_body)?;
                match bound_head_phase(fresh_sender.send_request(retry_request)).await {
                    Ok(Ok(r)) => r,
                    Ok(Err(retry_error)) => {
                        if let Some(ref p) = pool {
                            p.evict_key(&pool_key).await;
                        }
                        return Err(ProxyError::upstream_from_hyper(
                            "failed to send upstream h2 request after retry",
                            &retry_error,
                        ));
                    }
                    // P1-5: same eviction discipline as above when
                    // the retried connection also fails to produce a
                    // head in time.
                    Err(error @ ProxyError::UpstreamTimeout { .. }) => {
                        if let Some(ref p) = pool {
                            p.evict_key(&pool_key).await;
                        }
                        return Err(error);
                    }
                    Err(other) => return Err(other),
                }
            }
            // P1-5: no response head within the deadline — treat like a dead
            // pooled connection (evict so the next request dials fresh) but
            // report the Gateway Timeout cause.
            Err(error @ ProxyError::UpstreamTimeout { .. }) => {
                if let Some(ref p) = pool {
                    p.evict_key(&pool_key).await;
                }
                return Err(error);
            }
            Err(other) => {
                if let Some(ref p) = pool {
                    p.evict_key(&pool_key).await;
                }
                return Err(other);
            }
        };
        let waiting_ms = waiting_started_at.elapsed().as_millis();

        // SSE and gRPC responses that can stream are handed
        // back with their body still attached to the upstream (h2 stream reset
        // on drop is handled by hyper). Everything else is read fully here.
        let result: Result<ForwardedResponse, ProxyError> =
            if crate::streaming::should_stream_response(
                &response,
                &request.method,
                response_mode,
                &request.request_id,
            ) {
                Ok(ForwardedResponse::Streaming(
                    build_streaming_response_from_hyper(
                        response,
                        request,
                        timing,
                        connection_reused,
                        connection_wait_ms,
                        waiting_ms,
                        None,
                    ),
                ))
            } else {
                // Read the response body. M2: a body-read error mid-stream
                // (RST_STREAM, the pooled connection dying during the body)
                // must also evict the key — otherwise the next request to this
                // host reuses the now-broken pooled connection and fails again.
                build_upstream_response_from_hyper(
                    response,
                    request,
                    timing,
                    connection_reused,
                    connection_wait_ms,
                    waiting_ms,
                    response_mode,
                )
                .await
                .map(ForwardedResponse::Buffered)
            };
        if let Err(error) = &result {
            if let Some(ref p) = pool {
                p.evict_key(&pool_key).await;
            }
            tracing::error!(
                event = "upstream_response_read_failed",
                request_id = %request.request_id,
                method = %request.method,
                scheme = %request.url.scheme(),
                host = %request.host,
                url = %request.url,
                error = %error,
                "upstream_response_read_failed"
            );
        }
        return result;
    }

    let pooled_h1 = match pool_result.take() {
        Some(crate::upstream_pool::UpstreamConnection::H1 { lease, timing }) => {
            Some((lease, timing))
        }
        Some(crate::upstream_pool::UpstreamConnection::H2 { .. }) => {
            return Err(ProxyError::upstream(
                UpstreamFailureKind::Other,
                "upstream h2 connection was not handled",
            ));
        }
        None => None,
    };
    forward_h1_request(
        request,
        H1ForwardContext {
            pool,
            pool_key,
            dns_override_ip,
            verify_upstream_tls,
            tls_verify_hosts,
            upstream_proxy,
            connection_wait_ms,
        },
        pooled_h1,
        response_mode,
        streaming_body,
        streaming_send_meta,
    )
    .await
}

struct H1ForwardContext {
    pool: Option<Arc<crate::upstream_pool::UpstreamConnectionPool>>,
    pool_key: crate::upstream_pool::UpstreamKey,
    dns_override_ip: Option<std::net::IpAddr>,
    verify_upstream_tls: bool,
    tls_verify_hosts: Arc<[String]>,
    upstream_proxy: Option<Arc<crate::upstream_proxy::UpstreamProxyConfig>>,
    /// Time spent queued in the connection pool before this request could take
    /// (or dial) its upstream connection.
    connection_wait_ms: u128,
}

struct H1LeaseEvictOnDrop {
    pool: Option<Arc<crate::upstream_pool::UpstreamConnectionPool>>,
    key: crate::upstream_pool::UpstreamKey,
    connection: Option<Arc<crate::upstream_pool::H1PooledConnection>>,
}

impl H1LeaseEvictOnDrop {
    fn disarm(&mut self) {
        self.connection = None;
    }

    async fn evict(&mut self) {
        if let (Some(pool), Some(connection)) = (&self.pool, &self.connection) {
            pool.evict_h1_connection(&self.key, connection).await;
        }
        self.disarm();
    }
}

impl Drop for H1LeaseEvictOnDrop {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else {
            return;
        };
        connection.close_and_abort();
    }
}

/// Handle to a live h1 upstream connection held by `forward_h1_request` while
/// the response head is obtained. A pooled lease keeps the connection's sender
/// mutex checked out; a direct connection keeps its hyper connection-driver
/// task alive through [`ConnDriverAbortOnDrop`].
enum H1SenderHandle {
    Pooled(crate::upstream_pool::H1Lease),
    Direct {
        sender: crate::upstream_pool::H1Sender,
        guard: ConnDriverAbortOnDrop,
    },
}

impl H1SenderHandle {
    fn sender_mut(&mut self) -> &mut crate::upstream_pool::H1Sender {
        match self {
            Self::Pooled(lease) => lease.sender_mut(),
            Self::Direct { sender, .. } => sender,
        }
    }

    /// Consume the handle on the buffered success path: a direct connection
    /// driver is detached so it finishes naturally, a pooled lease is returned
    /// to the pool.
    fn disarm_direct(self) {
        if let Self::Direct { guard, .. } = self {
            guard.disarm();
        }
    }

    fn is_pooled(&self) -> bool {
        matches!(self, Self::Pooled(_))
    }
}

/// Keeps an HTTP/1.1 upstream connection alive for the lifetime of a streamed
/// SSE response body (P0-4).
///
/// The buffered path evicts/disarms the connection right after reading the
/// body inside `forward_h1_request`. For streaming, the handler returns before
/// the body is consumed, so that responsibility moves into this guard, which
/// lives in [`crate::streaming::StreamingBody`]:
///
/// - clean EOF (`finish`): a reusable pooled connection is returned to the
///   pool; a direct driver is detached so it completes naturally.
/// - early drop / body error: the fields drop un-finished in declaration order,
///   so the eviction guard closes and aborts the pooled connection *before*
///   the lease releases its mutex to a waiting caller, and a direct driver is
///   aborted. A `Connection: close` response (`reusable == false`) also stays
///   armed so it is never returned to the pool.
pub(crate) struct H1StreamLifetime {
    // Declaration order is load-bearing: `evict_guard` must drop before
    // `sender_handle` so the pooled connection is marked closed/aborted before
    // the lease lets another waiter acquire it.
    evict_guard: Option<H1LeaseEvictOnDrop>,
    sender_handle: Option<H1SenderHandle>,
    reusable: bool,
}

impl H1StreamLifetime {
    fn new(
        sender_handle: H1SenderHandle,
        evict_guard: Option<H1LeaseEvictOnDrop>,
        reusable: bool,
    ) -> Self {
        Self {
            evict_guard,
            sender_handle: Some(sender_handle),
            reusable,
        }
    }

    /// Clean EOF from the upstream body. Leaves the fields armed when the
    /// connection is not reusable or when dropping was not a clean completion
    /// (this method is only called for a clean EOF; early drops go straight to
    /// `Drop`).
    pub(crate) fn finish(mut self) {
        if self.reusable {
            if let Some(mut guard) = self.evict_guard.take() {
                guard.disarm();
            }
            if let Some(handle) = self.sender_handle.take() {
                handle.disarm_direct();
            }
        }
    }
}

/// Forward one request over a pooled or freshly established HTTP/1.1
/// connection. A pooled lease remains held through the complete response body
/// read, because hyper cannot safely multiplex h1 requests.
async fn forward_h1_request(
    request: &ParsedProxyRequest,
    context: H1ForwardContext,
    pooled: Option<(
        crate::upstream_pool::H1Lease,
        Option<crate::timing_connector::ConnectionTiming>,
    )>,
    response_mode: ResponseMode,
    mut streaming_body: Option<crate::request_stream::StreamingRequestBody>,
    streaming_send_meta: Option<crate::request_stream::StreamingSendMeta>,
) -> Result<ForwardedResponse, ProxyError> {
    use http_body_util::BodyExt;

    let H1ForwardContext {
        pool,
        pool_key,
        dns_override_ip,
        verify_upstream_tls,
        tls_verify_hosts,
        upstream_proxy,
        connection_wait_ms,
    } = context;

    let request_target = if request.url.query().is_some() {
        format!(
            "{}?{}",
            request.url.path(),
            request.url.query().unwrap_or("")
        )
    } else {
        request.url.path().to_string()
    };
    let mut http_req_builder = http::Request::builder()
        .method(request.method.clone())
        .uri(&request_target);
    for (name, value) in &request.headers {
        if name != http::header::HOST {
            http_req_builder = http_req_builder.header(name.clone(), value.clone());
        }
    }
    let host_header = match request.url.port() {
        Some(port) => format!("{}:{port}", request.host),
        None => request.host.clone(),
    };
    http_req_builder = http_req_builder.header("host", &host_header);
    let streaming_unknown_length = streaming_body
        .as_ref()
        .is_some_and(|stream| stream.declared_content_length().is_none());
    if streaming_unknown_length {
        // Hyper's h1 client sends no body at all for an unknown-length GET /
        // HEAD / CONNECT request (and otherwise adds `Transfer-Encoding:
        // chunked` itself). Be explicit for a streamed unknown-length body so
        // every method forwards the client's bytes.
        http_req_builder =
            http_req_builder.header(TRANSFER_ENCODING, HeaderValue::from_static("chunked"));
    }
    let http_req = if let Some(stream) = streaming_body.take() {
        http_req_builder
            .body::<crate::upstream_pool::H1RequestBody>(stream.into_boxed_body())
            .map_err(|e| format!("failed to build upstream request body: {e}"))?
    } else if request.body.is_empty() {
        http_req_builder
            .body::<crate::upstream_pool::H1RequestBody>(
                http_body_util::Empty::new()
                    .map_err(|_: std::convert::Infallible| unreachable!())
                    .boxed(),
            )
            .map_err(|e| format!("failed to build upstream request: {e}"))?
    } else {
        http_req_builder
            .body::<crate::upstream_pool::H1RequestBody>(
                http_body_util::Full::new(bytes::Bytes::from(request.body.clone()))
                    .map_err(|_: std::convert::Infallible| unreachable!())
                    .boxed(),
            )
            .map_err(|e| format!("failed to build upstream request body: {e}"))?
    };

    // A pooled lease without a timing was established by an earlier request, so
    // this one reused it; a lease that carries a fresh timing just dialed.
    let pooled_reused_connection = pooled.as_ref().is_some_and(|(_, timing)| timing.is_none());
    let pooled_timing = pooled.as_ref().and_then(|(_, timing)| timing.clone());
    let (mut sender_handle, direct_timing) = if let Some((lease, _)) = pooled {
        (H1SenderHandle::Pooled(lease), None)
    } else {
        let mut connector = crate::timing_connector::create_timing_connector(
            dns_override_ip,
            verify_upstream_tls,
            Arc::clone(&tls_verify_hosts),
            upstream_proxy.clone(),
        );
        let uri: http::Uri = request.url.to_string().parse().map_err(|e| {
            ProxyError::upstream(
                UpstreamFailureKind::Other,
                format!("failed to parse upstream URL '{}' as URI: {e}", request.url),
            )
        })?;
        let (timing_stream, connection_timing) =
            bound_head_phase(tower_service::Service::call(&mut connector, uri))
                .await?
                .map_err(|error| {
                    tracing::error!(
                        event = "upstream_connect_failed",
                        request_id = %request.request_id,
                        host = %request.host,
                        url = %request.url,
                        error = %error,
                        "upstream_connect_failed"
                    );
                    ProxyError::upstream(
                        UpstreamFailureKind::Other,
                        format!("failed to connect to upstream: {error}"),
                    )
                })?;
        let (sender, conn) = bound_head_phase(hyper::client::conn::http1::handshake(timing_stream))
            .await?
            .map_err(|error| {
                tracing::error!(
                    event = "upstream_http_handshake_failed",
                    request_id = %request.request_id,
                    host = %request.host,
                    error = %error,
                    "upstream_http_handshake_failed"
                );
                ProxyError::upstream_from_hyper("upstream HTTP handshake failed", &error)
            })?;
        let conn_handle = tokio::spawn(async move {
            let _ = conn.await;
            #[cfg(test)]
            {
                H1_ACTIVE_CONN_DRIVERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                H1_CONN_DRIVER_NATURAL_COMPLETIONS
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        });
        #[cfg(test)]
        H1_ACTIVE_CONN_DRIVERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (
            H1SenderHandle::Direct {
                sender,
                guard: ConnDriverAbortOnDrop(Some(conn_handle)),
            },
            Some(connection_timing),
        )
    };

    // Locals drop in reverse declaration order. On cancellation close the
    // connection BEFORE releasing its lease to a waiting request.
    let mut pooled_guard = match &sender_handle {
        H1SenderHandle::Pooled(lease) => Some(H1LeaseEvictOnDrop {
            pool,
            key: pool_key,
            connection: Some(lease.connection()),
        }),
        H1SenderHandle::Direct { .. } => None,
    };
    let was_pooled = sender_handle.is_pooled();
    let waiting_started_at = Instant::now();
    let response = match bound_send_phase(
        sender_handle.sender_mut().send_request(http_req),
        streaming_send_meta.as_ref(),
    )
    .await
    {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => {
            tracing::error!(
                event = "upstream_request_send_failed",
                request_id = %request.request_id,
                method = %request.method,
                scheme = %request.url.scheme(),
                host = %request.host,
                url = %request.url,
                error = %error,
                "upstream_request_send_failed"
            );
            if was_pooled && let Some(ref mut guard) = pooled_guard {
                guard.evict().await;
            }
            return Err(ProxyError::upstream_from_hyper(
                "failed to send upstream request",
                &error,
            ));
        }
        Err(error @ ProxyError::UpstreamTimeout { .. }) => {
            if was_pooled && let Some(ref mut guard) = pooled_guard {
                guard.evict().await;
            }
            return Err(error);
        }
        Err(other) => {
            if was_pooled && let Some(ref mut guard) = pooled_guard {
                guard.evict().await;
            }
            return Err(other);
        }
    };
    // Early responses (for example a 401 before an upload completes) can
    // leave the previous request body occupying the h1 transport indefinitely.
    let reusable = h1_response_can_reuse(&response)
        && streaming_send_meta
            .as_ref()
            .is_none_or(|meta| meta.state.is_completed());
    let waiting_ms = waiting_started_at.elapsed().as_millis();
    let connection_timing = direct_timing.or(pooled_timing).unwrap_or_else(|| {
        crate::timing_connector::ConnectionTiming {
            dns_ms: 0,
            connect_ms: 0,
            tls_ms: None,
            alpn_protocol: if request.url.scheme() == "https" {
                Some("http/1.1".to_string())
            } else {
                None
            },
            via_upstream_proxy: upstream_proxy
                .as_ref()
                .is_some_and(|proxy| !proxy.should_bypass(&request.host)),
        }
    });
    // SSE or gRPC with stream-safe rules → hand the live upstream body to
    // the caller. The connection lifetime (pooled lease / direct driver) moves
    // into the stream guard and is released when the body reaches EOF, or
    // closed/aborted when the client disconnects mid-stream.
    if crate::streaming::should_stream_response(
        &response,
        &request.method,
        response_mode,
        &request.request_id,
    ) {
        let lifetime = H1StreamLifetime::new(sender_handle, pooled_guard.take(), reusable);
        return Ok(ForwardedResponse::Streaming(
            build_streaming_response_from_hyper(
                response,
                request,
                connection_timing,
                pooled_reused_connection,
                connection_wait_ms,
                waiting_ms,
                Some(lifetime),
            ),
        ));
    }
    let result = build_upstream_response_from_hyper(
        response,
        request,
        connection_timing,
        pooled_reused_connection,
        connection_wait_ms,
        waiting_ms,
        response_mode,
    )
    .await
    .map(ForwardedResponse::Buffered);
    if was_pooled
        && (!reusable || result.is_err())
        && let Some(ref mut guard) = pooled_guard
    {
        guard.evict().await;
    }
    if result.is_ok() {
        if let Some(ref mut guard) = pooled_guard {
            guard.disarm();
        }
        // On success, let a direct driver's task finish naturally. On any
        // error the handle is dropped here, which aborts it and releases the
        // socket just like the pre-pool path.
        sender_handle.disarm_direct();
    }
    result
}

fn h1_response_can_reuse(response: &hyper::Response<hyper::body::Incoming>) -> bool {
    if response.version() != http::Version::HTTP_11 || response.status().is_informational() {
        return false;
    }
    !response
        .headers()
        .get_all(http::header::CONNECTION)
        .iter()
        .any(|value| {
            value
                .as_bytes()
                .split(|byte| *byte == b',')
                .any(|token| token.trim_ascii().eq_ignore_ascii_case(b"close"))
        })
}

/// Build an `UpstreamResponse` from a hyper response, reading the body and
/// extracting timing information.
async fn build_upstream_response_from_hyper(
    response: hyper::Response<hyper::body::Incoming>,
    request: &ParsedProxyRequest,
    connection_timing: crate::timing_connector::ConnectionTiming,
    connection_reused: bool,
    connection_wait_ms: u128,
    waiting_ms: u128,
    response_mode: ResponseMode,
) -> Result<UpstreamResponse, ProxyError> {
    let status_code =
        StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);

    // Collect response headers.
    let mut response_headers = HeaderMap::new();
    for (name, value) in response.headers() {
        if let Ok(header_name) = HeaderName::from_bytes(name.as_str().as_bytes()) {
            response_headers.append(header_name, value.clone());
        }
    }

    // Record why a normally streamable body was buffered.
    if let ResponseMode::BufferForMutation(reason) = response_mode
        && crate::streaming::is_streamable_response(&request.method, status_code, &response_headers)
    {
        tracing::info!(
            event = "response_streaming_skipped",
            request_id = %request.request_id,
            url = %request.url,
            status_code = status_code.as_u16(),
            reason = reason,
            "response_streaming_skipped"
        );
    }

    // Read full response body.
    let response_read_started_at = Instant::now();
    let (response_body, response_body_size_bytes, body_truncated, spooled_response_path, trailers) =
        read_hyper_response_body_with_limit(response, &request.request_id, true, None)
            .await
            .map_err(|error| {
                tracing::error!(
                    event = "upstream_response_read_failed",
                    request_id = %request.request_id,
                    method = %request.method,
                    scheme = %request.url.scheme(),
                    host = %request.host,
                    url = %request.url,
                    status_code = status_code.as_u16(),
                    error = %error,
                    "upstream_response_read_failed"
                );
                // A spool-quota rejection is a proxy resource-limit error, not
                // an upstream reset: keep the explicit message so the session
                // failure and the 502 log identify the actual cause.
                classify_response_body_read_error(&error)
            })?;
    let response_read_ms = response_read_started_at.elapsed().as_millis();

    // Surface both the declared and actually-captured body size so that an
    // "empty body" success (e.g. a 200 with zero DATA frames) can be told apart
    // from a capture failure directly from the logs, without inspecting the UI.
    let content_length = response_headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());

    tracing::info!(
        event = "upstream_request_succeeded",
        request_id = %request.request_id,
        method = %request.method,
        scheme = %request.url.scheme(),
        host = %request.host,
        url = %request.url,
        status_code = status_code.as_u16(),
        dns_ms = connection_timing.dns_ms,
        connect_ms = connection_timing.connect_ms,
        tls_ms = %connection_timing.tls_ms.map_or_else(|| "n/a".to_string(), |v| v.to_string()),
        waiting_ms = waiting_ms,
        response_read_ms = response_read_ms,
        response_body_size_bytes = response_body_size_bytes,
        content_length = %content_length.map_or_else(|| "n/a".to_string(), |v| v.to_string()),
        "upstream_request_succeeded"
    );

    Ok(UpstreamResponse {
        body_truncated,
        connect_ms: connection_timing.connect_ms,
        connection_reused: Some(connection_reused),
        connection_wait_ms: Some(connection_wait_ms),
        dns_ms: connection_timing.dns_ms,
        request_send_ms: None,
        response_body,
        response_body_size_bytes,
        response_headers,
        trailers,
        response_read_ms,
        spooled_response_path,
        status_code,
        tls_ms: connection_timing.tls_ms,
        waiting_ms,
        via_upstream_proxy: Some(connection_timing.via_upstream_proxy),
    })
}

/// Build a [`StreamingUpstreamResponse`] from a hyper response without reading
/// the body (P0-4).
///
/// Called when `should_stream_response` accepts an SSE or gRPC response.
/// Streaming header rules and throttling run in the response stage.
fn build_streaming_response_from_hyper(
    response: hyper::Response<hyper::body::Incoming>,
    request: &ParsedProxyRequest,
    connection_timing: crate::timing_connector::ConnectionTiming,
    connection_reused: bool,
    connection_wait_ms: u128,
    waiting_ms: u128,
    h1_lifetime: Option<H1StreamLifetime>,
) -> StreamingUpstreamResponse {
    let status_code =
        StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response_headers = HeaderMap::new();
    for (name, value) in response.headers() {
        if let Ok(header_name) = HeaderName::from_bytes(name.as_str().as_bytes()) {
            response_headers.append(header_name, value.clone());
        }
    }
    let content_length = response_headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());

    tracing::info!(
        event = "response_streaming_passthrough",
        request_id = %request.request_id,
        method = %request.method,
        scheme = request.url.scheme(),
        host = %request.host,
        url = %request.url,
        status_code = status_code.as_u16(),
        content_length = %content_length.map_or_else(|| "n/a".to_string(), |v| v.to_string()),
        waiting_ms = waiting_ms,
        "response_streaming_passthrough"
    );

    StreamingUpstreamResponse {
        status_code,
        response_headers,
        connect_ms: connection_timing.connect_ms,
        connection_reused: Some(connection_reused),
        connection_wait_ms: Some(connection_wait_ms),
        dns_ms: connection_timing.dns_ms,
        request_send_ms: None,
        tls_ms: connection_timing.tls_ms,
        waiting_ms,
        via_upstream_proxy: Some(connection_timing.via_upstream_proxy),
        response_read_started_at: Instant::now(),
        body: response.into_body(),
        h1_lifetime,
    }
}

/// Read the full body from a reqwest Response, with spool-to-disk for large bodies.
pub(crate) async fn read_response_body_with_limit(
    response: reqwest::Response,
    request_id: &str,
    preserve_full_body: bool,
) -> Result<(Vec<u8>, usize, bool, Option<PathBuf>), String> {
    read_response_body_with_limit_inner(response, request_id, preserve_full_body, None).await
}

async fn read_response_body_with_limit_inner(
    mut response: reqwest::Response,
    request_id: &str,
    preserve_full_body: bool,
    quota_limit_override: Option<u64>,
) -> Result<(Vec<u8>, usize, bool, Option<PathBuf>), String> {
    let mut response_body = Vec::new();
    let mut response_body_size_bytes = 0usize;
    let mut body_truncated = false;
    // P1-4: owns the spool path until the reader completes successfully, so
    // any `?` exit or cancellation deletes the partial file.
    let mut spooled_guard = SpooledResponsePathGuard(None);
    let mut spooled_file: Option<tokio::fs::File> = None;

    if let Some(content_length) = response.content_length() {
        response_body.reserve((content_length as usize).min(MAX_CAPTURED_BODY_BYTES));
    }

    // P1-5: per-chunk idle ceiling instead of a total-duration cap. A body
    // that keeps producing chunks may legitimately take arbitrarily long
    // (large download, slow SSE); a body that goes silent mid-stream is
    // abandoned after the ceiling.
    let idle_ceiling = crate::timeout_for(crate::TimeoutKind::ResponseBodyReadIdle);
    loop {
        // chunk() yields Result<Option<Bytes>>; timeout wraps it with the idle
        // ceiling (P1-5).
        let chunk = match tokio::time::timeout(idle_ceiling, response.chunk()).await {
            Ok(inner) => match inner.map_err(|error| format!("read response chunk: {error}"))? {
                Some(chunk) => chunk,
                None => break,
            },
            Err(_) => {
                return Err(format!(
                    "response body idle timed out after {}s",
                    idle_ceiling.as_secs()
                ));
            }
        };
        if preserve_full_body {
            if body_truncated {
                if let Some(file) = spooled_file.as_mut() {
                    append_spooled_chunk(
                        file,
                        request_id,
                        spooled_guard.path(),
                        &chunk,
                        quota_limit_override,
                    )
                    .await
                    .map_err(|error| format!("write spooled response chunk: {error}"))?;
                }
            } else if response_body_size_bytes + chunk.len() > MAX_CAPTURED_BODY_BYTES {
                let (mut file, path) = create_response_spool_file(request_id).await?;
                spooled_guard = SpooledResponsePathGuard(Some(path.clone()));
                if !response_body.is_empty() {
                    append_spooled_chunk(
                        &mut file,
                        request_id,
                        &path,
                        &response_body,
                        quota_limit_override,
                    )
                    .await
                    .map_err(|error| format!("seed spooled response body: {error}"))?;
                }
                append_spooled_chunk(&mut file, request_id, &path, &chunk, quota_limit_override)
                    .await
                    .map_err(|error| format!("write spooled response chunk: {error}"))?;
                spooled_file = Some(file);
                body_truncated = true;
            }
        } else if !body_truncated
            && response_body_size_bytes + chunk.len() > MAX_CAPTURED_BODY_BYTES
        {
            body_truncated = true;
        }

        response_body_size_bytes += chunk.len();

        if response_body.len() < MAX_CAPTURED_BODY_BYTES {
            let remaining = MAX_CAPTURED_BODY_BYTES - response_body.len();
            response_body.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
        }
    }

    if let Some(file) = spooled_file.as_mut() {
        file.flush()
            .await
            .map_err(|error| format!("flush spooled response body: {error}"))?;
    }

    // Flush succeeded: hand the spool to the caller. From here on cleanup is
    // UpstreamResponse's responsibility (clear_spooled_response).
    let spooled_response_path = spooled_guard.take();

    if body_truncated {
        tracing::warn!(
            event = "response_body_truncated",
            request_id = %request_id,
            original_size = response_body_size_bytes,
            captured_size = MAX_CAPTURED_BODY_BYTES,
            spooled = preserve_full_body,
            "response_body_truncated"
        );
    }

    Ok((
        response_body,
        response_body_size_bytes,
        body_truncated,
        spooled_response_path,
    ))
}

/// Read the full body from a hyper Response, with spool-to-disk for large bodies.
async fn read_hyper_response_body_with_limit(
    response: hyper::Response<hyper::body::Incoming>,
    request_id: &str,
    preserve_full_body: bool,
    quota_limit_override: Option<u64>,
) -> Result<(Vec<u8>, usize, bool, Option<PathBuf>, Option<HeaderMap>), String> {
    use http_body_util::BodyExt;

    let mut response_body = Vec::new();
    let mut trailers: Option<HeaderMap> = None;
    let mut response_body_size_bytes = 0usize;
    let mut body_truncated = false;
    // P1-4: owns the spool path until the reader completes successfully, so
    // any `?` exit or cancellation deletes the partial file.
    let mut spooled_guard = SpooledResponsePathGuard(None);
    let mut spooled_file: Option<tokio::fs::File> = None;

    let mut body_stream = std::pin::pin!(response.into_body());

    // P1-5: per-chunk idle ceiling instead of a total-duration cap — same
    // contract as the reqwest reader above.
    let idle_ceiling = crate::timeout_for(crate::TimeoutKind::ResponseBodyReadIdle);
    loop {
        let frame = match tokio::time::timeout(idle_ceiling, body_stream.frame()).await {
            Ok(Some(frame_result)) => {
                frame_result.map_err(|error| format!("read hyper response frame: {error}"))?
            }
            Ok(None) => break,
            Err(_) => {
                return Err(format!(
                    "response body idle timed out after {}s",
                    idle_ceiling.as_secs()
                ));
            }
        };

        let chunk = match frame.into_data() {
            Ok(data) => data,
            // A non-data frame here is a trailers frame (e.g. the grpc-status
            // trailer on every native gRPC response). Capture it for the
            // session record and downstream forwarding instead of dropping it.
            Err(frame) => match frame.into_trailers() {
                Ok(trailers_frame) => {
                    let trailer_names = trailers_frame
                        .keys()
                        .map(|name| name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    tracing::debug!(
                        request_id = %request_id,
                        trailer_count = trailers_frame.len(),
                        trailer_names = %trailer_names,
                        event = "upstream_response_trailers_captured",
                        "response trailers captured"
                    );
                    match trailers.as_mut() {
                        Some(existing) => {
                            for (name, value) in &trailers_frame {
                                existing.append(name.clone(), value.clone());
                            }
                        }
                        None => trailers = Some(trailers_frame),
                    }
                    continue;
                }
                // Unreachable in practice: a frame that is not data must be
                // trailers. Keep the old skip semantics rather than failing
                // the response over an impossible shape.
                Err(_) => continue,
            },
        };

        if preserve_full_body {
            if body_truncated {
                if let Some(file) = spooled_file.as_mut() {
                    append_spooled_chunk(
                        file,
                        request_id,
                        spooled_guard.path(),
                        &chunk,
                        quota_limit_override,
                    )
                    .await
                    .map_err(|error| format!("write spooled response chunk: {error}"))?;
                }
            } else if response_body_size_bytes + chunk.len() > MAX_CAPTURED_BODY_BYTES {
                let (mut file, path) = create_response_spool_file(request_id).await?;
                spooled_guard = SpooledResponsePathGuard(Some(path.clone()));
                if !response_body.is_empty() {
                    append_spooled_chunk(
                        &mut file,
                        request_id,
                        &path,
                        &response_body,
                        quota_limit_override,
                    )
                    .await
                    .map_err(|error| format!("seed spooled response body: {error}"))?;
                }
                append_spooled_chunk(&mut file, request_id, &path, &chunk, quota_limit_override)
                    .await
                    .map_err(|error| format!("write spooled response chunk: {error}"))?;
                spooled_file = Some(file);
                body_truncated = true;
            }
        } else if !body_truncated
            && response_body_size_bytes + chunk.len() > MAX_CAPTURED_BODY_BYTES
        {
            body_truncated = true;
        }

        response_body_size_bytes += chunk.len();

        if response_body.len() < MAX_CAPTURED_BODY_BYTES {
            let remaining = MAX_CAPTURED_BODY_BYTES - response_body.len();
            response_body.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
        }
    }

    if let Some(file) = spooled_file.as_mut() {
        file.flush()
            .await
            .map_err(|error| format!("flush spooled response body: {error}"))?;
    }

    // Flush succeeded: hand the spool to the caller. From here on cleanup is
    // UpstreamResponse's responsibility (clear_spooled_response).
    let spooled_response_path = spooled_guard.take();

    if body_truncated {
        tracing::warn!(
            event = "response_body_truncated",
            request_id = %request_id,
            original_size = response_body_size_bytes,
            captured_size = MAX_CAPTURED_BODY_BYTES,
            spooled = preserve_full_body,
            "response_body_truncated"
        );
    }

    Ok((
        response_body,
        response_body_size_bytes,
        body_truncated,
        spooled_response_path,
        trailers,
    ))
}

// ---------------------------------------------------------------------------
// Response spool quota / cleanup (P0-4)
// ---------------------------------------------------------------------------
//
// Responses larger than MAX_CAPTURED_BODY_BYTES use a private instance
// directory under `%TEMP%/aiproxy-response-spool`. Clients receive the complete
// body while capture keeps only the first 20 MiB. Before P0-4 these files had
// no global byte cap, world-readable permissions, and no cleanup for a
// crashed process. This section adds:
//
// - a process-wide ledger with a hard total byte cap; a write that would
//   exceed it fails with an explicit "response spool quota exceeded" error and
//   the partial file is removed by `SpooledResponsePathGuard`, so the proxy
//   answers 502 instead of filling the disk;
// - Unix 0600 files in a 0700 directory;
// - startup removal of abandoned instances after acquiring the owner's lock,
//   plus a rate-limited TTL sweep for unowned files in the current directory.
//
// Concurrency: reservations are made under one mutex, so concurrent large
// responses cannot jointly exceed the cap. A single spool file is written by
// one response task only (unique UUID name). Cancellation/error paths release
// the file's reservation through the guard's `Drop`; a response that is handed
// to `UpstreamResponse` releases when the spool stream (`CleanupStream`) drops
// or when the response is discarded. Active reservations stay charged even
// if another program unlinks the file while its handle is still open.

/// Prefix used to classify a spool-quota rejection in the reader error string.
const RESPONSE_SPOOL_QUOTA_ERROR_PREFIX: &str = "response spool quota exceeded";

/// Whether `error` is a response-spool quota rejection (P0-4), as opposed to a
/// genuine upstream reset. The proxy layer uses this to return a client-visible
/// message that names the resource limit instead of the generic 502 text.
pub(crate) fn is_response_spool_quota_error(error: &ProxyError) -> bool {
    matches!(
        error,
        ProxyError::UpstreamError { message, .. }
            if message.contains(RESPONSE_SPOOL_QUOTA_ERROR_PREFIX)
    )
}

/// Classify an error returned by the buffered response-body reader.
///
/// The reader adds phase context around a reservation failure
/// (`write spooled response chunk: response spool quota exceeded...`
/// / `seed spooled response body: ...`), so the quota marker is matched
/// anywhere in the chain. The explicit quota message is preserved so the
/// client 502 text, session failure kind and diagnostics can tell a local
/// spool limit apart from an upstream reset.
pub(crate) fn classify_response_body_read_error(error: &str) -> ProxyError {
    if error.contains(RESPONSE_SPOOL_QUOTA_ERROR_PREFIX) {
        ProxyError::upstream(UpstreamFailureKind::Other, error)
    } else {
        ProxyError::upstream(
            UpstreamFailureKind::UpstreamReset,
            "failed to read upstream response body",
        )
    }
}

/// Default process-wide cap for all live response spool files. One 1 GiB spool
/// directory is enough for several concurrent 20 MiB+ responses while still
/// bounding a runaway upstream to a small fraction of the disk.
pub(crate) const MAX_RESPONSE_SPOOL_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// Retry removal of unowned files after the normal drop cleanup failed.
const RESPONSE_SPOOL_FILE_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const RESPONSE_SPOOL_SWEEP_INTERVAL: Duration = Duration::from_secs(5 * 60);

const RESPONSE_SPOOL_DIR_NAME: &str = "aiproxy-response-spool";
const SPOOL_INSTANCE_PREFIX: &str = "instance-";
const SPOOL_OWNER_FILE: &str = "owner.lock";

fn response_spool_root() -> PathBuf {
    env::temp_dir().join(RESPONSE_SPOOL_DIR_NAME)
}

/// One locked directory per process. Listeners can restart or coexist without
/// dropping the lock while old response bodies are still being delivered.
struct SpoolInstance {
    dir: PathBuf,
    owner: fs::File,
    last_sweep: Mutex<Instant>,
}

impl SpoolInstance {
    fn create(root: &Path) -> io::Result<Self> {
        let dir = root.join(format!("{SPOOL_INSTANCE_PREFIX}{}", Uuid::new_v4()));
        let mut builder = fs::DirBuilder::new();
        let mut options = fs::File::options();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            builder.mode(0o700);
            options.mode(0o600);
        }
        builder.recursive(true).create(root)?;
        builder.recursive(false).create(&dir)?;
        let owner = options
            .create_new(true)
            .read(true)
            .write(true)
            .open(dir.join(SPOOL_OWNER_FILE))?;
        owner.try_lock().map_err(io::Error::other)?;
        // Publish ownership only after taking the lock. A sweep racing with
        // initialization must never acquire and unlink a newly created lock.
        owner.set_len(1)?;
        Ok(Self {
            dir,
            owner,
            last_sweep: Mutex::new(Instant::now()),
        })
    }

    fn still_owned(&self) -> io::Result<bool> {
        let path = self.dir.join(SPOOL_OWNER_FILE);
        let current = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let held = self.owner.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if current.dev() != held.dev() || current.ino() != held.ino() {
                return Ok(false);
            }
        }
        Ok(current.len() == 1 && held.len() == 1)
    }

    fn sweep_due(&self) -> bool {
        let mut last = self.last_sweep.lock().unwrap_or_else(|e| e.into_inner());
        if last.elapsed() < RESPONSE_SPOOL_SWEEP_INTERVAL {
            return false;
        }
        *last = Instant::now();
        true
    }
}

static SPOOL_INSTANCE: Mutex<Option<Arc<SpoolInstance>>> = Mutex::new(None);

// A temp cleaner can unlink the entire directory even with the lease open.
// Check once per file on the blocking pool and never reuse a lost lease path.
fn open_spool_file(
    root: &Path,
    slot: &Mutex<Option<Arc<SpoolInstance>>>,
    request_id: &str,
) -> io::Result<(fs::File, SpooledResponsePathGuard, Arc<SpoolInstance>)> {
    let mut options = fs::File::options();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut retried = false;
    loop {
        let instance = {
            let mut current = slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = current.as_ref()
                && existing.still_owned()?
            {
                Arc::clone(existing)
            } else {
                let fresh = Arc::new(SpoolInstance::create(root)?);
                *current = Some(Arc::clone(&fresh));
                fresh
            }
        };
        let path = instance
            .dir
            .join(format!("{request_id}-{}.body", Uuid::new_v4()));
        match options.open(&path) {
            Ok(file) => {
                register_response_spool_path(request_id, &path, Arc::clone(&instance));
                return Ok((file, SpooledResponsePathGuard::new(path), instance));
            }
            Err(error) if !retried && error.kind() == io::ErrorKind::NotFound => {
                retried = true;
            }
            Err(error) => return Err(error),
        }
    }
}

struct ResponseSpoolEntry {
    bytes: u64,
    request_id: String,
    // Retiring the active directory must not release leases of older bodies.
    _instance: Arc<SpoolInstance>,
}

struct ResponseSpoolLedger {
    entries: HashMap<PathBuf, ResponseSpoolEntry>,
    total_bytes: u64,
    limit_bytes: u64,
}

static RESPONSE_SPOOL_LEDGER: OnceLock<Mutex<ResponseSpoolLedger>> = OnceLock::new();

fn response_spool_ledger() -> &'static Mutex<ResponseSpoolLedger> {
    RESPONSE_SPOOL_LEDGER.get_or_init(|| {
        Mutex::new(ResponseSpoolLedger {
            entries: HashMap::new(),
            total_bytes: 0,
            limit_bytes: MAX_RESPONSE_SPOOL_TOTAL_BYTES,
        })
    })
}

/// Register after the file is created, with no cancellation point before
/// ownership passes to the reader's drop guard.
fn register_response_spool_path(request_id: &str, path: &Path, instance: Arc<SpoolInstance>) {
    let mut ledger = response_spool_ledger()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    ledger
        .entries
        .entry(path.to_path_buf())
        .or_insert_with(|| ResponseSpoolEntry {
            bytes: 0,
            request_id: request_id.to_string(),
            _instance: instance,
        });
}

/// Reserve `bytes` more spool-disk capacity for `request_id`/`path`.
///
/// The reservation is taken BEFORE the write so a quota error never writes the
/// offending bytes. `quota_limit_override` exists only for deterministic tests
/// of a single request: it applies a tighter per-request limit counted over
/// that request's own entries, while the global cap still applies.
fn reserve_response_spool_bytes(
    request_id: &str,
    path: &Path,
    bytes: u64,
    quota_limit_override: Option<u64>,
) -> Result<(), String> {
    let mut ledger = response_spool_ledger()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let new_total = ledger
        .total_bytes
        .checked_add(bytes)
        .ok_or_else(|| format!("{RESPONSE_SPOOL_QUOTA_ERROR_PREFIX}: byte accounting overflow"))?;
    if let Some(limit) = quota_limit_override {
        let request_used: u64 = ledger
            .entries
            .values()
            .filter(|entry| entry.request_id == request_id)
            .map(|entry| entry.bytes)
            .sum();
        let request_total = request_used.saturating_add(bytes);
        if request_total > limit {
            return Err(format!(
                "{RESPONSE_SPOOL_QUOTA_ERROR_PREFIX}: request {request_id} would spool {request_total} bytes (limit {limit} bytes)"
            ));
        }
    }
    if new_total > ledger.limit_bytes {
        return Err(format!(
            "{RESPONSE_SPOOL_QUOTA_ERROR_PREFIX}: global limit {} bytes reached (used {} bytes, requested {} bytes)",
            ledger.limit_bytes, ledger.total_bytes, bytes
        ));
    }
    let entry = ledger
        .entries
        .get_mut(path)
        .ok_or_else(|| "response spool reservation has no active owner".to_string())?;
    entry.bytes += bytes;
    ledger.total_bytes = new_total;
    Ok(())
}

/// Release every byte reserved for `path` (idempotent).
pub(crate) fn release_response_spool_bytes(path: &Path) {
    let mut ledger = response_spool_ledger()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(entry) = ledger.entries.remove(path) {
        ledger.total_bytes = ledger.total_bytes.saturating_sub(entry.bytes);
    }
}

/// Reserve quota for `chunk` and append it to the spool file.
///
/// If the reservation fails, nothing is written; the caller propagates the
/// error and the owning `SpooledResponsePathGuard` removes the partial file and
/// releases earlier reservations.
async fn append_spooled_chunk(
    file: &mut tokio::fs::File,
    request_id: &str,
    path: &Path,
    chunk: &[u8],
    quota_limit_override: Option<u64>,
) -> Result<(), String> {
    reserve_response_spool_bytes(request_id, path, chunk.len() as u64, quota_limit_override)?;
    file.write_all(chunk)
        .await
        .map_err(|error| format!("write spooled response chunk: {error}"))
}

/// Reclaim only positively identified, abandoned spool instances. Flat files
/// from older releases have no lease and may still be open in another process.
pub(crate) async fn cleanup_response_spool_on_startup() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        cleanup_response_spool_with(&response_spool_root(), |path| fs::remove_file(path))
    })
    .await
    .map_err(|error| format!("response spool startup cleanup task: {error}"))?
    .map_err(|error| format!("read response spool directory: {error}"))
}

fn cleanup_response_spool_with(
    root: &Path,
    remove: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix(SPOOL_INSTANCE_PREFIX))
            .is_some_and(|id| Uuid::parse_str(id).is_ok())
            || SPOOL_INSTANCE
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|current| current.dir == path)
        {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {}
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
        if let Err(error) = cleanup_abandoned_spool(&path, &remove)
            && error.kind() != io::ErrorKind::NotFound
        {
            // An inaccessible lease or file must not block another listener.
            tracing::warn!(
                event = "response_spool_orphan_remove_skipped",
                path = %path.display(),
                error = %error,
                "failed to remove orphaned response spool; skipping it"
            );
        }
    }
    Ok(())
}

fn cleanup_abandoned_spool(
    dir: &Path,
    remove: &impl Fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let lock_path = dir.join(SPOOL_OWNER_FILE);
    let metadata = fs::symlink_metadata(&lock_path)?;
    if !metadata.is_file() || metadata.len() != 1 {
        return Ok(());
    }
    let owner = fs::File::options()
        .read(true)
        .write(true)
        .open(&lock_path)?;
    match owner.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => return Ok(()),
        Err(fs::TryLockError::Error(error)) => return Err(error),
    }

    // Only the original process ever writes here. Hold its lock through
    // cleanup, leaving it available for a later retry if any removal fails.
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path == lock_path {
            continue;
        }
        if !entry.file_type()?.is_file() || path.extension().is_none_or(|ext| ext != "body") {
            return Err(io::Error::other("unexpected response spool entry"));
        }
        if let Err(error) = remove(&path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error);
        }
    }
    // Windows may require closing the handle before deleting the lock file.
    // Instance names are unique and never reused by a later writer.
    drop(owner);
    fs::remove_file(lock_path)?;
    fs::remove_dir(dir)
}

/// Periodic fallback for failed drop cleanup in this process only. A long
/// download can outlive the TTL, so never unlink a registered response.
async fn cleanup_expired_response_spool_files(dir: &Path) -> io::Result<()> {
    let mut entries = tokio::fs::read_dir(dir).await?;
    let now = std::time::SystemTime::now();
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "body") {
            continue;
        }
        let metadata = match entry.metadata().await {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !metadata.is_file()
            || now.duration_since(metadata.modified()?).unwrap_or_default()
                <= RESPONSE_SPOOL_FILE_TTL
        {
            continue;
        }
        let active = response_spool_ledger()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .contains_key(&path);
        if !active
            && let Err(error) = tokio::fs::remove_file(&path).await
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(
                event = "response_spool_expired_remove_failed",
                error = %error,
                "failed to remove expired response spool file"
            );
        }
    }
    Ok(())
}

async fn create_response_spool_file(
    request_id: &str,
) -> Result<(tokio::fs::File, PathBuf), String> {
    let request_id = request_id.to_owned();
    let (file, mut guard, instance) = tokio::task::spawn_blocking(move || {
        open_spool_file(&response_spool_root(), &SPOOL_INSTANCE, &request_id)
    })
    .await
    .map_err(|error| format!("create response spool task: {error}"))?
    .map_err(|error| format!("create spooled response file: {error}"))?;
    if instance.sweep_due()
        && let Err(error) = cleanup_expired_response_spool_files(&instance.dir).await
    {
        tracing::warn!(
            event = "response_spool_ttl_sweep_failed",
            error = %error,
            "failed to sweep the response spool directory"
        );
    }
    let path = guard.take().expect("new spool guard owns its path");
    Ok((tokio::fs::File::from_std(file), path))
}

/// Test-only access to the spool internals, used by the dedicated
/// `streaming_tests` module so quota/permission/cleanup regressions can be
/// exercised without a multi-gigabyte response.
#[cfg(test)]
pub(crate) mod spool_test_support {
    use super::*;

    pub(crate) fn dir() -> PathBuf {
        SPOOL_INSTANCE
            .lock()
            .unwrap()
            .as_ref()
            .expect("initialized spool")
            .dir
            .clone()
    }

    pub(crate) async fn create_file(request_id: &str) -> (tokio::fs::File, PathBuf) {
        create_response_spool_file(request_id)
            .await
            .expect("create response spool file")
    }

    pub(crate) async fn write_chunk(
        file: &mut tokio::fs::File,
        request_id: &str,
        path: &Path,
        bytes: &[u8],
        quota_limit_override: Option<u64>,
    ) -> Result<(), String> {
        append_spooled_chunk(file, request_id, path, bytes, quota_limit_override).await?;
        // `tokio::fs::File` copies small writes into an internal buffer and
        // finishes them on the blocking pool after `write_all` returns. Flush
        // so tests observe the bytes on disk as soon as the chunk is written.
        file.flush()
            .await
            .map_err(|error| format!("flush spooled response chunk: {error}"))
    }

    pub(crate) async fn cleanup_expired() {
        cleanup_expired_response_spool_files(&dir()).await.unwrap();
    }

    pub(crate) fn usage_bytes_for_request(request_id: &str) -> u64 {
        let ledger = response_spool_ledger()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        ledger
            .entries
            .values()
            .filter(|entry| entry.request_id == request_id)
            .map(|entry| entry.bytes)
            .sum()
    }
}

/// Test-only entry point for the hyper body reader with an explicit per-request
/// spool quota. Used by `streaming_tests` to prove the real reader fails with a
/// clear quota error and leaves no partial file behind.
#[cfg(test)]
pub(crate) async fn read_hyper_response_body_with_limit_for_test(
    response: hyper::Response<hyper::body::Incoming>,
    request_id: &str,
    preserve_full_body: bool,
    quota_limit: u64,
) -> Result<(Vec<u8>, usize, bool, Option<PathBuf>, Option<HeaderMap>), String> {
    read_hyper_response_body_with_limit(response, request_id, preserve_full_body, Some(quota_limit))
        .await
}

/// RAII holder for a spool file path while the body is still being written.
///
/// P1-4: between `create_response_spool_file` and the successful return of a
/// body reader there are several fallible steps (seed write, chunk writes,
/// flush) plus the possibility of the whole future being cancelled. Any of
/// those exits previously leaked the partial spool file into the temp dir.
/// The guard deletes it on drop; the success path calls [`take`](Self::take)
/// to hand ownership to the returned `UpstreamResponse`.
pub(crate) struct SpooledResponsePathGuard(Option<PathBuf>);

impl SpooledResponsePathGuard {
    /// Own `path` until [`take`](Self::take) hands it on. Callers that took a
    /// spool path out of an `UpstreamResponse` use this so an early `?` deletes
    /// the file instead of leaking it (P3).
    pub(crate) fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    pub(crate) fn take(&mut self) -> Option<PathBuf> {
        self.0.take()
    }

    /// Path of the spool file currently held by this guard (used to account
    /// each appended chunk to the right ledger entry). Empty once taken.
    pub(crate) fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or_else(|| Path::new(""))
    }
}

impl Drop for SpooledResponsePathGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            // Release the quota reservation as soon as ownership ends; even if
            // the file removal below fails or is still queued on the blocking
            // pool, the TTL sweep will reclaim the bytes on disk.
            release_response_spool_bytes(&path);
            // Same offload rationale as
            // UpstreamResponse::clear_spooled_response (L1): a blocking
            // remove on a Tokio worker stalls it, but during teardown no
            // runtime may exist, in which case remove inline rather than
            // leak the temp file.
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let _ = fs::remove_file(path);
                });
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }
}

#[cfg(test)]
mod spool_guard_tests {
    use super::*;

    #[test]
    fn missing_path_stays_charged_until_its_owner_drops() {
        let root = tempfile::tempdir().unwrap();
        let request_id = Uuid::new_v4().to_string();
        let path = root.path().join("unlinked.body");
        let instance = Arc::new(SpoolInstance::create(root.path()).unwrap());
        register_response_spool_path(&request_id, &path, instance);
        let guard = SpooledResponsePathGuard::new(path.clone());
        reserve_response_spool_bytes(&request_id, &path, 600, Some(1000)).unwrap();

        let error = reserve_response_spool_bytes(&request_id, &path, 500, Some(1000))
            .expect_err("an unlinked file can still consume space through its open handle");

        assert!(error.contains(RESPONSE_SPOOL_QUOTA_ERROR_PREFIX));
        assert_eq!(
            spool_test_support::usage_bytes_for_request(&request_id),
            600
        );
        drop(guard);
        assert_eq!(spool_test_support::usage_bytes_for_request(&request_id), 0);
    }

    #[tokio::test]
    async fn guard_deletes_the_spool_file_when_dropped_without_take() {
        let request_id = "guard-drop-test";
        let (file, path) = create_response_spool_file(request_id).await.unwrap();
        assert!(path.exists());
        drop(file);

        // Simulate the error/cancellation path: the reader ends without
        // calling take(), so Drop must remove the partial spool.
        {
            let _guard = SpooledResponsePathGuard(Some(path.clone()));
        }
        // Deletion is offloaded to the blocking pool (see Drop); wait briefly
        // for it to land rather than asserting synchronously.
        for _ in 0..100 {
            if !path.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !path.exists(),
            "dropped guard must delete the partial spool file"
        );
    }

    #[tokio::test]
    async fn guard_take_hands_ownership_to_the_caller() {
        let request_id = "guard-take-test";
        let (file, path) = create_response_spool_file(request_id).await.unwrap();
        assert!(path.exists());
        drop(file);

        let mut guard = SpooledResponsePathGuard(Some(path.clone()));
        let taken = guard.take().unwrap();
        assert_eq!(taken, path);
        // Success path: dropping the emptied guard must NOT delete the file —
        // cleanup is now UpstreamResponse's responsibility.
        drop(guard);
        assert!(path.exists(), "taken path must survive the guard drop");

        let _ = fs::remove_file(&path);
        release_response_spool_bytes(&path);
    }

    #[cfg(unix)]
    #[test]
    fn spool_recreates_a_missing_directory_without_restarting_the_listener() {
        let root = tempfile::tempdir().unwrap();
        let old = SpoolInstance::create(root.path()).unwrap();
        let old_dir = old.dir.clone();
        let slot = Mutex::new(Some(Arc::new(old)));
        fs::remove_file(old_dir.join(SPOOL_OWNER_FILE)).unwrap();
        fs::remove_dir(&old_dir).unwrap();

        let (file, guard, new) = open_spool_file(root.path(), &slot, "recovered").unwrap();

        assert_ne!(new.dir, old_dir);
        assert!(new.still_owned().unwrap());
        assert!(guard.path().is_file());
        drop(file);
    }

    #[test]
    fn startup_cleanup_keeps_another_instances_spool_between_write_and_reopen() {
        let root = tempfile::tempdir().unwrap();
        let active = SpoolInstance::create(root.path()).unwrap();
        let path = active.dir.join("response.body");
        fs::write(&path, b"complete response").unwrap();

        cleanup_response_spool_with(root.path(), |_| panic!("live spool removed")).unwrap();

        assert_eq!(fs::read(path).unwrap(), b"complete response");
    }

    #[test]
    fn startup_cleanup_leaves_legacy_files_without_ownership_evidence() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("legacy.body");
        fs::write(&path, b"possibly active").unwrap();

        cleanup_response_spool_with(root.path(), |_| panic!("legacy spool removed")).unwrap();

        assert!(path.exists());
    }

    #[test]
    fn startup_cleanup_skips_undeletable_orphans_instead_of_failing() {
        let root = tempfile::tempdir().unwrap();
        let abandoned = SpoolInstance::create(root.path()).unwrap();
        let path = abandoned.dir.join("locked.body");
        fs::write(&path, b"pending removal").unwrap();
        drop(abandoned);
        let attempted = std::cell::Cell::new(false);

        let result = cleanup_response_spool_with(root.path(), |_| {
            attempted.set(true);
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "sharing violation (simulated live owner)",
            ))
        });

        assert!(attempted.get());
        assert!(
            result.is_ok(),
            "startup cleanup must survive undeletable spool files: {result:?}"
        );
        assert!(
            path.exists(),
            "the undeletable orphan must be left in place for its live owner"
        );
        assert!(path.parent().unwrap().join(SPOOL_OWNER_FILE).exists());
    }

    /// The sweep still deletes orphans whose removal succeeds.
    #[test]
    fn startup_cleanup_removes_orphans_when_removal_succeeds() {
        let root = tempfile::tempdir().unwrap();
        let abandoned = SpoolInstance::create(root.path()).unwrap();
        let path = abandoned.dir.join("orphan.body");
        fs::write(&path, b"left by a crashed process").unwrap();
        drop(abandoned);

        let result = cleanup_response_spool_with(root.path(), |path| fs::remove_file(path));

        assert!(result.is_ok(), "cleanup must succeed: {result:?}");
        assert!(
            !path.exists(),
            "a removable orphan must be deleted by the sweep"
        );
        assert!(!path.parent().unwrap().exists());
    }
}

#[cfg(test)]
mod streaming_send_tests {
    use super::*;
    use crate::request_stream::{
        GrpcActivity, RequestBodyCaptureFailure, RequestBodyCaptureState, StreamingSendMeta,
    };
    use std::time::Duration;

    fn meta(state: Arc<RequestBodyCaptureState>, body_budget: Duration) -> StreamingSendMeta {
        StreamingSendMeta { state, body_budget }
    }

    /// Regression (staged timeout): a request body that completes quickly must
    /// get a FRESH `UpstreamRequest` budget for the response head, counted from
    /// body completion — not `body_budget + head_timeout` from the send start.
    /// Before the staged rewrite, a fast upload with a silent upstream would
    /// have waited `body_budget` (5s here) + head timeout before timing out.
    #[tokio::test]
    async fn head_timeout_is_counted_from_body_completion_not_send_start() {
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard =
            override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_millis(200));
        let state = Arc::new(RequestBodyCaptureState::test_new(Some(1024)));
        let send_meta = meta(Arc::clone(&state), Duration::from_secs(5));
        let finisher = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            finisher.test_finish_ok();
        });

        let started = tokio::time::Instant::now();
        let result: Result<(), ProxyError> =
            bound_send_phase(std::future::pending::<()>(), Some(&send_meta)).await;
        let elapsed = started.elapsed();
        assert!(
            matches!(result, Err(ProxyError::UpstreamTimeout { .. })),
            "a silent upstream head after body completion must be an upstream timeout, got {result:?}"
        );
        assert!(
            elapsed >= Duration::from_millis(180),
            "head timeout fired before the UpstreamRequest budget elapsed: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_millis(1500),
            "the head budget must not be inflated by body_budget (5s): took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn grpc_response_head_keeps_the_shared_idle_budget_after_body_completion() {
        let mut state = RequestBodyCaptureState::test_new(Some(1024));
        state.grpc_activity = Some(GrpcActivity::with_idle_for_test(Duration::from_millis(350)));
        let state = Arc::new(state);
        let send_meta = meta(Arc::clone(&state), Duration::from_secs(5));
        let finisher = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            finisher.test_finish_ok();
        });

        let started = tokio::time::Instant::now();
        let result: Result<(), ProxyError> = bound_send_phase_with_head_timeout(
            std::future::pending::<()>(),
            Some(&send_meta),
            Duration::from_millis(80),
        )
        .await;
        let elapsed = started.elapsed();

        assert!(
            matches!(result, Err(ProxyError::UpstreamTimeout { .. })),
            "a silent gRPC response head must use the shared idle timeout, got {result:?}"
        );
        assert!(
            elapsed >= Duration::from_millis(300) && elapsed < Duration::from_millis(1200),
            "the gRPC idle budget must outlast UpstreamRequest after body completion: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn grpc_response_head_may_arrive_after_the_upstream_request_budget() {
        let mut state = RequestBodyCaptureState::test_new(Some(1024));
        state.grpc_activity = Some(GrpcActivity::with_idle_for_test(Duration::from_millis(500)));
        let state = Arc::new(state);
        let send_meta = meta(Arc::clone(&state), Duration::from_secs(5));
        let finisher = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            finisher.test_finish_ok();
        });

        let started = tokio::time::Instant::now();
        let result = bound_send_phase_with_head_timeout(
            async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Ok::<u8, hyper::Error>(7)
            },
            Some(&send_meta),
            Duration::from_millis(60),
        )
        .await;

        assert!(matches!(result, Ok(Ok(7))), "unexpected result: {result:?}");
        assert!(
            started.elapsed() >= Duration::from_millis(180),
            "the response head should still arrive after the ordinary request budget"
        );
    }

    /// A body that never finishes (e.g. hyper stops polling because the
    /// upstream is not reading) is still caught by the outer safety net and
    /// classified as a client body timeout (legacy 408), not as a head timeout.
    #[tokio::test]
    async fn stalled_body_without_completion_hits_client_body_timeout_safety_net() {
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard =
            override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_millis(100));
        let state = Arc::new(RequestBodyCaptureState::test_new(Some(1024)));
        let send_meta = meta(Arc::clone(&state), Duration::from_millis(150));

        let started = tokio::time::Instant::now();
        let result: Result<(), ProxyError> =
            bound_send_phase(std::future::pending::<()>(), Some(&send_meta)).await;
        let elapsed = started.elapsed();
        assert!(
            matches!(result, Err(ProxyError::RequestBodyTimeout { .. })),
            "expected RequestBodyTimeout, got {result:?}"
        );
        assert_eq!(
            state.failure(),
            Some(RequestBodyCaptureFailure::ClientBodyTimeout)
        );
        assert!(!state.is_completed());
        assert!(
            elapsed >= Duration::from_millis(200) && elapsed < Duration::from_millis(1200),
            "outer safety net should fire at ~body_budget + head_timeout: {elapsed:?}"
        );
    }

    /// A body failure reported by the tee body is classified promptly instead
    /// of waiting for the head phase to elapse.
    #[tokio::test]
    async fn body_failure_is_classified_promptly() {
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard =
            override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_secs(5));
        let state = Arc::new(RequestBodyCaptureState::test_new(Some(1024)));
        let send_meta = meta(Arc::clone(&state), Duration::from_secs(30));
        let finisher = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            finisher.test_finish_error(RequestBodyCaptureFailure::ClientBodyTimeout);
        });

        let started = tokio::time::Instant::now();
        let result: Result<(), ProxyError> =
            bound_send_phase(std::future::pending::<()>(), Some(&send_meta)).await;
        assert!(
            matches!(result, Err(ProxyError::RequestBodyTimeout { .. })),
            "client body timeout must map to RequestBodyTimeout, got {result:?}"
        );
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "classification should not wait for the head budget"
        );
    }

    #[tokio::test]
    async fn body_read_error_is_reported_as_other_not_upstream_timeout() {
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard =
            override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_secs(5));
        let state = Arc::new(RequestBodyCaptureState::test_new(Some(1024)));
        let send_meta = meta(Arc::clone(&state), Duration::from_secs(30));
        let finisher = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            finisher.test_finish_error(RequestBodyCaptureFailure::ClientBodyError);
        });
        let result: Result<(), ProxyError> =
            bound_send_phase(std::future::pending::<()>(), Some(&send_meta)).await;
        assert!(
            matches!(result, Err(ProxyError::Other(_))),
            "client body read error must not masquerade as a timeout, got {result:?}"
        );
    }

    /// An upstream that answers before the request body completes (early
    /// 401/413) resolves the send future immediately; the body is then reported
    /// as incomplete rather than waiting for the body/head deadlines.
    #[tokio::test]
    async fn early_response_resolves_before_body_completes() {
        let state = Arc::new(RequestBodyCaptureState::test_new(Some(
            MAX_CAPTURED_BODY_BYTES + 1024 * 1024,
        )));
        let send_meta = meta(Arc::clone(&state), Duration::from_secs(30));
        let result = bound_send_phase(
            std::future::ready(Ok::<u16, hyper::Error>(401)),
            Some(&send_meta),
        )
        .await;
        assert_eq!(result.unwrap().unwrap(), 401);
        assert!(!state.is_completed());
    }
}
