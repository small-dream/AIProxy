use super::*;

/// Decide whether a CONNECT tunnel must be relayed blindly (no TLS
/// termination): either SSL interception is unavailable (no TLS manager) or
/// the target host is on the per-host blind list. Hostnames are compared
/// case-insensitively (whitespace-trimmed) against the workspace list.
pub(crate) fn is_ssl_blind_tunnel(
    tls_present: bool,
    host: &str,
    ssl_blind_hosts: &[String],
) -> bool {
    // Reuse the shared case-insensitive, whitespace-trimmed host comparison
    // (same helper as the upstream-TLS-verification allowlist).
    !tls_present || crate::timing_connector::host_in_allowlist(ssl_blind_hosts, host)
}

/// Decide whether a blind CONNECT belongs in the Sessions "Encrypted" group.
///
/// Only an Include allowlist miss qualifies: with interception globally off
/// there is no "missed decryption", a configured exclusion or blind host is a
/// deliberate choice, and a MITM host is decrypted (or failed during the client
/// TLS handshake, which keeps its existing failure session instead).
pub(crate) fn encrypted_tunnel_reason(
    tls_present: bool,
    host_is_ssl_blind: bool,
    decision: SslProxyingDecision,
) -> Option<EncryptedTunnelReason> {
    (tls_present && !host_is_ssl_blind && decision == SslProxyingDecision::IncludeMiss)
        .then_some(EncryptedTunnelReason::IncludeMiss)
}

static DIRECT_HTTP_CLIENT: OnceLock<Client> = OnceLock::new();

fn direct_http_client() -> Result<Client, String> {
    if let Some(client) = DIRECT_HTTP_CLIENT.get() {
        return Ok(client.clone());
    }

    // Bound the TCP connect phase so a hanging connect cannot block forever.
    // The full request/response timeout is enforced per-call in
    // send_direct_request via tokio::time::timeout (which respects the test
    // override), so we only set connect_timeout here to keep the static client
    // reusable across runs.
    let connect_timeout = crate::timeout_for(crate::TimeoutKind::UpstreamRequest);
    let client = crate::apply_default_reqwest_tls(Client::builder())
        .redirect(Policy::none())
        .no_proxy()
        .connect_timeout(connect_timeout)
        .build()
        .map_err(|e| format!("failed to create HTTP client: {e}"))?;
    let _ = DIRECT_HTTP_CLIENT.set(client);

    DIRECT_HTTP_CLIENT
        .get()
        .cloned()
        .ok_or_else(|| "failed to initialize HTTP client".to_string())
}

/// Initial delay after a failed `accept()`; doubles per consecutive failure
/// up to [`ACCEPT_ERROR_BACKOFF_MAX`]. A persistent accept failure (e.g. fd
/// exhaustion) must not hot-spin the listener loop at 100% CPU while flooding
/// the log.
const ACCEPT_ERROR_BACKOFF_INITIAL: Duration = Duration::from_millis(10);
const ACCEPT_ERROR_BACKOFF_MAX: Duration = Duration::from_secs(1);

/// Backoff delay for the `consecutive_errors`-th consecutive accept failure
/// (1-based): 10ms, 20ms, 40ms, ... capped at 1s. The counter resets on the
/// first successful accept.
fn accept_error_backoff(consecutive_errors: u32) -> Duration {
    let shift = consecutive_errors.saturating_sub(1).min(16);
    ACCEPT_ERROR_BACKOFF_INITIAL
        .saturating_mul(1u32 << shift)
        .min(ACCEPT_ERROR_BACKOFF_MAX)
}

pub async fn start_proxy_server(
    config: ProxyConfig,
    managers: ProxyManagers,
) -> Result<StartedProxyServer, String> {
    start_proxy_server_at(
        config,
        managers,
        DEFAULT_BIND_ADDRESS,
        crate::capture_budget::DEFAULT_CAPTURE_BYTE_BUDGET,
        None,
    )
    .await
}

/// Bind the replacement port now, but defer accepting connections until the
/// caller retires the old collector and its shared breakpoint waiters.
/// Sending `()` starts the accept loop. Dropping the sender cancels it.
pub async fn prepare_proxy_server(
    config: ProxyConfig,
    managers: ProxyManagers,
) -> Result<(StartedProxyServer, oneshot::Sender<()>), String> {
    let (activate, ready) = oneshot::channel();
    let server = start_proxy_server_at(
        config,
        managers,
        DEFAULT_BIND_ADDRESS,
        crate::capture_budget::DEFAULT_CAPTURE_BYTE_BUDGET,
        Some(ready),
    )
    .await?;
    Ok((server, activate))
}

/// Start an explicit loopback proxy, permitting an ephemeral port.
pub async fn start_loopback_proxy_server(
    config: ProxyConfig,
    managers: ProxyManagers,
) -> Result<StartedProxyServer, String> {
    start_proxy_server_at(
        config,
        managers,
        "127.0.0.1",
        crate::capture_budget::DEFAULT_CAPTURE_BYTE_BUDGET,
        None,
    )
    .await
}

async fn start_proxy_server_at(
    mut config: ProxyConfig,
    managers: ProxyManagers,
    bind_addr: &str,
    capture_budget_bytes: usize,
    ready: Option<oneshot::Receiver<()>>,
) -> Result<StartedProxyServer, String> {
    let port = config.runtime.port;
    config
        .runtime
        .validate_for_listener(bind_addr != DEFAULT_BIND_ADDRESS)?;
    let listener = TcpListener::bind((bind_addr, port))
        .await
        .map_err(|error| format_listener_bind_error(bind_addr, port, &error))?;
    let bound_address = listener
        .local_addr()
        .map_err(|error| format!("failed to read proxy listener address: {error}"))?;
    let bound_port = bound_address.port();
    config.runtime.port = bound_port;
    // Reclaim response spool files left by a previously crashed process before
    // accepting any new response that might need the spool directory.
    crate::upstream::cleanup_response_spool_on_startup().await?;

    let (shutdown_sender, mut shutdown_receiver) = oneshot::channel::<()>();
    let (session_sender, session_receiver) =
        mpsc::channel(crate::capture_budget::SESSION_CAPTURE_CHANNEL_CAPACITY);
    // Capture is a side channel. Item-count bounds alone let the queue mirror
    // 4096 large (decoded) bodies into multi-GB memory; pair it with a shared
    // byte budget that admissions reserve and the receiver releases.
    //
    // The budget also owns the session channel's queue-slot credits: pending
    // admission parks a slot for its terminal, so a terminal for an admitted
    // pending record can always be enqueued even when every other slot is full.
    let capture_budget = Arc::new(crate::capture_budget::CaptureBudget::with_session_channel(
        capture_budget_bytes,
        crate::capture_budget::SESSION_CAPTURE_CHANNEL_CAPACITY,
    ));
    let (ws_message_sender, ws_message_receiver) = mpsc::channel(4096);
    // Encrypted-tunnel snapshots are tiny and batched by the desktop cache;
    // 4096 outstanding updates is far more than a UI frame can consume.
    let (encrypted_tunnel_sender, encrypted_tunnel_receiver) = mpsc::channel(4096);
    let connection_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));
    let upstream_pool = Arc::new(crate::upstream_pool::UpstreamConnectionPool::with_http2(
        config.runtime.http2_enabled.unwrap_or(true),
    ));
    let listener_pool = Arc::clone(&upstream_pool);
    let listener_capture_budget = Arc::clone(&capture_budget);
    let grpc_live = crate::GrpcLiveStore::default();
    let listener_grpc_live = grpc_live.clone();
    let join_handle = tokio::spawn(async move {
        if let Some(ready) = ready {
            tokio::select! {
                _ = &mut shutdown_receiver => return,
                activation = ready => {
                    if activation.is_err() {
                        return;
                    }
                }
            }
        }
        // A cancelled preparation must not leave an eviction task holding
        // the pool alive or report an active listener in diagnostics.
        listener_pool.start_eviction_timer(
            crate::timeout_for(crate::TimeoutKind::UpstreamPoolEvictionInterval),
            crate::timeout_for(crate::TimeoutKind::UpstreamPoolEvictionMaxIdle),
        );
        tracing::info!(
            event = "listener_started",
            host = %bound_address.ip(),
            port = bound_port,
            ssl_enabled = config.runtime.ssl_enabled,
            max_connections = MAX_CONCURRENT_CONNECTIONS,
            "listener_started"
        );
        let mut consecutive_accept_errors: u32 = 0;
        // Dropping the sole sender also retires keep-alive clients and h2
        // streams without interrupting upgraded WebSocket or blind relays.
        let (listener_lifetime, _) = tokio::sync::watch::channel(());
        loop {
            tokio::select! {
                biased;
                _ = &mut shutdown_receiver => {
                    tracing::info!(
                        event = "listener_stopped",
                        reason = "shutdown_requested",
                        "listener_stopped"
                    );
                    break;
                }
                accept_result = listener.accept() => {
                    match accept_result {
                        Ok((stream, client_addr)) => {
                            consecutive_accept_errors = 0;
                            let permit = match connection_semaphore.clone().try_acquire_owned() {
                                Ok(permit) => permit,
                                Err(_) => {
                                    tracing::warn!(
                                        event = "connection_rejected",
                                        client_addr = %client_addr,
                                        reason = "max_connections_reached",
                                        "connection_rejected"
                                    );
                                    continue;
                                }
                            };

                            let session_sender = session_sender.clone();
                            let ws_message_sender = ws_message_sender.clone();
                            let encrypted_tunnel_sender = encrypted_tunnel_sender.clone();
                            let capture_budget = Some(Arc::clone(&listener_capture_budget));
                            let grpc_live = listener_grpc_live.clone();
                            let managers = managers.clone();
                            let config = config.clone();
                            let upstream_pool = listener_pool.clone();
                            let connection_semaphore = connection_semaphore.clone();
                            let stopped = listener_lifetime.subscribe();

                            tokio::spawn(async move {
                                let _permit = permit;
                                if let Err(error) = handle_connection(
                                    stream,
                                    client_addr,
                                    session_sender,
                                    ws_message_sender,
                                    encrypted_tunnel_sender,
                                    capture_budget,
                                    grpc_live,
                                    managers,
                                    config,
                                    upstream_pool,
                                    connection_semaphore,
                                    stopped,
                                )
                                .await
                                {
                                    // A failed client TLS handshake was already
                                    // logged at the right severity by the
                                    // handshake path, which knows whether it was
                                    // a pinning client (expected) or an
                                    // untrusted root (actionable). Re-reporting
                                    // it as a connection error here would double
                                    // every such line and drown the real ones.
                                    if matches!(error, ProxyError::TlsError(_)) {
                                        tracing::debug!(
                                            event = "connection_failed",
                                            client_addr = %client_addr,
                                            error = %error,
                                            "connection_failed"
                                        );
                                    } else {
                                        tracing::error!(
                                            event = "connection_failed",
                                            client_addr = %client_addr,
                                            error = %error,
                                            "connection_failed"
                                        );
                                    }
                                }
                            });
                        }
                        Err(error) => {
                            // Back off exponentially on repeated accept
                            // failures: a persistent error (fd exhaustion is
                            // the classic case) would otherwise hot-spin this
                            // loop at 100% CPU while flooding the log. The
                            // count resets on the next successful accept.
                            consecutive_accept_errors =
                                consecutive_accept_errors.saturating_add(1);
                            let backoff = accept_error_backoff(consecutive_accept_errors);
                            tracing::error!(
                                event = "listener_accept_failed",
                                error = %error,
                                consecutive_errors = consecutive_accept_errors,
                                backoff_ms = backoff.as_millis() as u64,
                                "listener_accept_failed"
                            );
                            // Sleep in a nested select! so a shutdown request
                            // is honored promptly even mid-backoff.
                            tokio::select! {
                                _ = &mut shutdown_receiver => {
                                    tracing::info!(
                                        event = "listener_stopped",
                                        reason = "shutdown_requested",
                                        "listener_stopped"
                                    );
                                    break;
                                }
                                _ = tokio::time::sleep(backoff) => {}
                            }
                            continue;
                        }
                    }
                }
            }
        }
    });

    Ok(StartedProxyServer {
        bound_port,
        server_handle: ProxyServerHandle {
            shutdown_sender: Some(shutdown_sender),
            grpc_live,
            join_handle,
            upstream_pool: Some(upstream_pool),
        },
        session_receiver: crate::capture_budget::CaptureReceiver::new_session(
            session_receiver,
            Some(Arc::clone(&capture_budget)),
            crate::capture_budget::capture_cost_session,
        ),
        ws_message_receiver: crate::capture_budget::CaptureReceiver::new(
            ws_message_receiver,
            Some(capture_budget),
            crate::capture_budget::capture_cost_ws_message,
        ),
        encrypted_tunnel_receiver,
    })
}

fn format_listener_bind_error(bind_addr: &str, port: u16, error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::AddrInUse {
        return serde_json::json!({
            "code": "PORT_IN_USE",
            "message": format!("Port {port} is already in use."),
            "details": {
                "host": bind_addr,
                "port": port,
            }
        })
        .to_string();
    }

    format!("failed to bind proxy listener on {bind_addr}:{port}: {error}")
}

#[allow(clippy::too_many_arguments)]
async fn handle_connection(
    mut stream: TcpStream,
    client_addr: SocketAddr,
    session_sender: mpsc::Sender<ProxySessionDetail>,
    ws_message_sender: mpsc::Sender<crate::ws::WsMessageData>,
    encrypted_tunnel_sender: mpsc::Sender<EncryptedTunnelSummary>,
    capture_budget: Option<Arc<crate::capture_budget::CaptureBudget>>,
    grpc_live: crate::GrpcLiveStore,
    managers: ProxyManagers,
    config: ProxyConfig,
    upstream_pool: Arc<crate::upstream_pool::UpstreamConnectionPool>,
    connection_semaphore: Arc<Semaphore>,
    mut stopped: tokio::sync::watch::Receiver<()>,
) -> Result<(), ProxyError> {
    let ProxyManagers {
        tls: tls_manager,
        breakpoint: breakpoint_manager,
        rewrite: rewrite_manager,
        map: map_manager,
        script: script_manager,
        throttle: throttle_manager,
        dns: dns_manager,
    } = managers;
    let workspace_id = config.workspace_id;
    let event_emitter = config.event_emitter;
    // H3: upstream TLS verification mode + per-host allowlist for this proxy
    // instance. The connector ORs the global flag with allowlist membership
    // per connection.
    let verify_upstream_tls = config.runtime.verify_upstream_tls;
    let tls_verify_hosts = Arc::clone(&config.runtime.tls_verify_hosts);
    // Upstream (chained) proxy for this proxy instance, or None for direct
    // egress. Fixed for the server's lifetime — changing it restarts the proxy.
    let upstream_proxy = config.runtime.upstream_proxy.clone();
    // Which hosts get decrypted. Also fixed for the server's lifetime.
    let ssl_proxying = config.runtime.ssl_proxying.clone();

    // Header-only probe — reads until \r\n\r\n, returns (request, consumed, leftover).
    // consumed = full header bytes up to and including \r\n\r\n.
    // leftover = bytes accidentally read past the header (body/TLS ClientHello).
    let header = tokio::select! {
        biased;
        _ = stopped.changed() => return Ok(()),
        result = read_header_only(&mut stream) => result,
    };
    let (mut request, consumed, leftover) = match header {
        Ok(request) => request,
        Err(error) => {
            write_plain_text_response(
                &mut stream,
                StatusCode::BAD_REQUEST,
                "Unable to parse the HTTP proxy request.",
            )
            .await?;

            tracing::warn!(
                event = "request_parse_failed",
                client_addr = %client_addr,
                error = %error,
                "request_parse_failed"
            );

            return Ok(());
        }
    };
    request.client_address = Some(client_addr.to_string());

    // Serve root CA certificate for mobile device download.
    // Mobile browsers hit http://<local-ip>:<port>/aiproxy-ca.crt directly (no proxy config yet).
    if request.method == Method::GET
        && (request.path == "/aiproxy-ca.crt" || request.path == "/aiproxy-ca.pem")
    {
        if let Some(ref mgr) = tls_manager {
            let cert_pem = mgr.root_ca.cert_pem();
            tracing::info!(
                event = "cert_served",
                client_addr = %client_addr,
                path = %request.path,
                "cert_served"
            );

            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/x-x509-ca-cert\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                cert_pem.len(),
                cert_pem
            );
            stream
                .write_all(response.as_bytes())
                .await
                .map_err(ProxyError::IoError)?;
            let _ = stream.shutdown().await;
            return Ok(());
        } else {
            write_plain_text_response(
                &mut stream,
                StatusCode::NOT_FOUND,
                "No root certificate available. Enable SSL and generate a certificate first.",
            )
            .await?;
            return Ok(());
        }
    }

    let active_workspace_id = workspace_id.unwrap_or_else(|| "default".to_string());

    if request.method == Method::CONNECT {
        let host = request.host.clone();
        let port = request.url.port().unwrap_or(DEFAULT_HTTPS_PORT);
        let tls_present = tls_manager.is_some();

        // A host the SSL proxying policy excludes is relayed blind even though
        // interception is on: pinning clients reject our certificate and a
        // rejected handshake kills the connection, so intercepting them would
        // break the app rather than merely fail to decrypt it.
        let ssl_proxying_decision = ssl_proxying
            .as_ref()
            .map_or(SslProxyingDecision::Intercept, |policy| {
                policy.decision(&host)
            });
        let policy_allows_mitm = ssl_proxying_decision == SslProxyingDecision::Intercept;
        let host_is_ssl_blind =
            is_ssl_blind_tunnel(tls_present, &host, &config.runtime.ssl_blind_hosts);

        tracing::debug!(
            event = "connect_received",
            request_id = %request.request_id,
            client_addr = %client_addr,
            host = %host,
            port = port,
            ssl_interception_enabled = tls_present,
            ssl_proxying_allowed = policy_allows_mitm,
            ssl_blind_host = host_is_ssl_blind,
            "connect_received"
        );

        // Replay ONLY leftover (TLS ClientHello bytes) into the stream.
        // TLS acceptor must NOT see the CONNECT request header.
        let prefixed = OwnedPrefixedStream::new(leftover, stream);

        let should_mitm = policy_allows_mitm && !host_is_ssl_blind;
        // Only an Include allowlist miss belongs in the Sessions "Encrypted"
        // group. Exclusions, the blind-host list and globally disabled
        // interception are deliberate configuration choices, not "unknown"
        // traffic, so they stay out of it.
        let encrypted_tunnel =
            encrypted_tunnel_reason(tls_present, host_is_ssl_blind, ssl_proxying_decision).map(
                |reason| crate::connect::EncryptedTunnelContext {
                    sender: encrypted_tunnel_sender.clone(),
                    workspace_id: active_workspace_id.clone(),
                    reason,
                },
            );

        match tls_manager.filter(|_| should_mitm) {
            None => {
                // Excluding a host is a deliberate configuration choice, so it
                // is not worth a warning; interception being off globally still
                // is, since then nothing is ever captured.
                if !tls_present {
                    tracing::warn!(
                        event = "connect_tunneling_without_mitm",
                        request_id = %request.request_id,
                        client_addr = %client_addr,
                        host = %host,
                        port = port,
                        "connect_tunneling_without_mitm"
                    );
                } else if host_is_ssl_blind {
                    tracing::info!(
                        event = "connect_tunneling_without_mitm",
                        request_id = %request.request_id,
                        client_addr = %client_addr,
                        host = %host,
                        port = port,
                        ssl_blind_host = true,
                        "connect_tunneling_without_mitm"
                    );
                } else {
                    tracing::debug!(
                        event = "connect_tunneling_ssl_proxying_excluded",
                        request_id = %request.request_id,
                        client_addr = %client_addr,
                        host = %host,
                        port = port,
                        "connect_tunneling_ssl_proxying_excluded"
                    );
                }

                return crate::connect::tunnel_blind_relay(
                    prefixed,
                    &dns_manager,
                    &active_workspace_id,
                    upstream_proxy,
                    crate::connect::TunnelConnectContext {
                        host: &host,
                        port,
                        session_sender: &session_sender,
                        capture_budget: capture_budget.as_deref(),
                        client_addr,
                    },
                    encrypted_tunnel,
                )
                .await
                .map_err(ProxyError::from);
            }
            Some(mgr) => {
                tracing::debug!(
                    event = "connect_mitm_started",
                    request_id = %request.request_id,
                    client_addr = %client_addr,
                    host = %host,
                    port = port,
                    "connect_mitm_started"
                );

                // MITM: TLS terminate, capture, forward
                return crate::connect::handle_connect_mitm(
                    prefixed,
                    host,
                    port,
                    mgr,
                    client_addr,
                    session_sender,
                    ws_message_sender,
                    breakpoint_manager,
                    rewrite_manager,
                    map_manager,
                    script_manager,
                    throttle_manager,
                    dns_manager,
                    active_workspace_id,
                    event_emitter,
                    upstream_pool,
                    verify_upstream_tls,
                    Arc::clone(&tls_verify_hosts),
                    upstream_proxy,
                    connection_semaphore,
                    capture_budget,
                    grpc_live,
                    stopped,
                )
                .await;
            }
        }
    }

    // === Non-CONNECT: hand off to hyper server ===
    // hyper needs the COMPLETE HTTP request — replay consumed + leftover.
    let ctx = Arc::new(ConnectionContext {
        mode: ConnectionMode::PlainHttp,
        stopped: Some(stopped.clone()),
        client_addr,
        session_sender,
        capture_budget,
        grpc_live,
        ws_message_sender,
        rewrite_manager,
        map_manager,
        script_manager,
        throttle_manager,
        breakpoint_manager,
        dns_manager,
        workspace_id: active_workspace_id,
        event_emitter,
        upstream_pool,
        verify_upstream_tls,
        tls_verify_hosts,
        upstream_proxy,
        connection_semaphore,
    });

    let service = HttpProxyService { ctx };
    let mut prefix = consumed;
    prefix.extend_from_slice(&leftover);
    let io = hyper_util::rt::TokioIo::new(OwnedPrefixedStream::new(prefix, stream));

    // P1-3: without an installed Timer hyper applies NO header read timeout,
    // so a client that connects and never sends request headers pins one of
    // the 1024 connection permits indefinitely (slow-loris style exhaustion).
    // Installing TokioTimer activates hyper's default 30s header-read ceiling
    // for both the first request and every kept-alive request after it; set
    // it explicitly to stay in lockstep with the pre-hyper probe above.
    let connection = hyper::server::conn::http1::Builder::new()
        .timer(hyper_util::rt::TokioTimer::new())
        .header_read_timeout(crate::timeout_for(crate::TimeoutKind::ClientHeaderRead))
        .serve_connection(io, service)
        .with_upgrades();
    serve_until_retired(connection, stopped, |conn| conn.graceful_shutdown())
        .await
        .map_err(|e| ProxyError::Other(format!("HTTP/1.1 server error: {e}")))?;

    Ok(())
}

/// Stop accepting new requests on an established HTTP connection. Hyper
/// drains work already in flight and sends GOAWAY for HTTP/2.
pub(crate) async fn serve_until_retired<F>(
    connection: F,
    mut stopped: tokio::sync::watch::Receiver<()>,
    shutdown: impl FnOnce(std::pin::Pin<&mut F>),
) -> Result<(), hyper::Error>
where
    F: std::future::Future<Output = Result<(), hyper::Error>>,
{
    tokio::pin!(connection);
    tokio::select! {
        biased;
        _ = stopped.changed() => {
            shutdown(connection.as_mut());
            connection.await
        }
        result = &mut connection => result,
    }
}

/// Header-only probe to detect CONNECT / CA cert requests.
///
/// Reads from the stream until `\r\n\r\n` is found, then parses the
/// request line and headers via httparse. Does NOT read the body.
///
/// Returns:
/// - `request`  — ParsedProxyRequest with method, path, URL, headers (body is empty)
/// - `consumed`  — all raw bytes read up to and including `\r\n\r\n`
/// - `leftover` — any bytes read PAST the header terminator (body prefix,
///   TLS ClientHello for CONNECT, etc.)
///
/// The caller MUST replay the appropriate bytes via PrefixedStream:
///   - CONNECT / MITM / tunnel: replay only `leftover`
///   - Non-CONNECT (hyper): replay `[consumed, leftover].concat()`
///   - CA cert: neither is replayed — `stream` is used directly, then closed.
async fn read_header_only<S: AsyncReadExt + AsyncWriteExt + Unpin>(
    stream: &mut S,
) -> Result<(ParsedProxyRequest, Vec<u8>, Vec<u8>), String> {
    let mut buffer = Vec::with_capacity(READ_BUFFER_BYTES);
    let mut chunk = vec![0_u8; READ_BUFFER_BYTES];
    // One total deadline, not a per-read timeout: rearming the timer on every
    // byte lets a slow-loris client (one byte per few seconds) keep a connection
    // permit forever. hyper's header_read_timeout is a single deadline too, so
    // the probe now matches it.
    let header_deadline =
        tokio::time::Instant::now() + crate::timeout_for(crate::TimeoutKind::ClientHeaderRead);
    let header_end = loop {
        let remaining = header_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err("timed out waiting for client request headers".to_string());
        }
        let read_result = timeout(remaining, stream.read(&mut chunk))
            .await
            .map_err(|_| "timed out waiting for client request headers".to_string())?;

        let bytes_read =
            read_result.map_err(|error| format!("failed to read from client stream: {error}"))?;

        if bytes_read == 0 {
            return Err("client disconnected before sending headers".to_string());
        }

        buffer.extend_from_slice(&chunk[..bytes_read]);

        if buffer.len() > MAX_HEADER_BYTES {
            return Err("request headers exceed the maximum supported size".to_string());
        }

        if let Some(header_end) = find_header_end(&buffer) {
            break header_end;
        }
    };

    let mut headers = [EMPTY_HEADER; MAX_REQUEST_HEADERS];
    let mut request = Request::new(&mut headers);
    let parse_status = request
        .parse(&buffer[..header_end])
        .map_err(|error| format!("failed to parse request line and headers: {error}"))?;

    if parse_status != Status::Complete(header_end) {
        return Err("request headers are incomplete".to_string());
    }

    let (method, raw_path, url, header_map, request_headers, host, path, protocol, query_params) = {
        let method = Method::from_bytes(
            request
                .method
                .ok_or_else(|| "request method is missing".to_string())?
                .as_bytes(),
        )
        .map_err(|error| format!("unsupported HTTP method: {error}"))?;
        let raw_path = request
            .path
            .ok_or_else(|| "request target is missing".to_string())?
            .to_string();
        let target_url = if method == Method::CONNECT {
            format!("http://{raw_path}")
        } else {
            resolve_target_url(&raw_path, request.headers)?
        };
        let url = Url::parse(&target_url)
            .map_err(|error| format!("invalid proxy target URL: {error}"))?;
        let header_map = build_upstream_headers(request.headers)?;
        let request_headers = build_header_entries_from_httparse_headers(request.headers);
        let host = url
            .host_str()
            .ok_or_else(|| "target URL does not contain a host".to_string())?
            .to_string();
        let path = if method == Method::CONNECT {
            raw_path.clone()
        } else {
            build_request_path(&url)
        };
        let protocol = if method == Method::CONNECT {
            "connect".to_string()
        } else {
            url.scheme().to_string()
        };
        let query_params = build_query_params(&url);

        (
            method,
            raw_path,
            url,
            header_map,
            request_headers,
            host,
            path,
            protocol,
            query_params,
        )
    };

    let consumed = buffer[..header_end].to_vec();
    let leftover = if buffer.len() > header_end {
        buffer[header_end..].to_vec()
    } else {
        Vec::new()
    };

    // Build minimal raw_request for logging/display.
    let request_version = request.version.unwrap_or(1);
    let raw_request = build_raw_http_head(
        &format!(
            "{} {} HTTP/1.{}",
            method.as_str(),
            raw_path,
            request_version,
        ),
        &request_headers,
    );

    let parsed = ParsedProxyRequest {
        body: Vec::new(),
        body_size_bytes: 0,
        body_truncated: false,
        client_address: None,
        headers: header_map,
        host,
        method,
        path,
        protocol,
        query_params,
        raw_request,
        request_headers,
        request_id: Uuid::new_v4().to_string(),
        url,
        tls_cipher_suite: None,
        tls_protocol: None,
    };

    Ok((parsed, consumed, leftover))
}

pub async fn send_direct_request(
    method: String,
    url: String,
    headers: Vec<ProxyHeaderEntry>,
    body: Option<String>,
) -> Result<ProxySessionDetail, String> {
    let body_bytes = body.map(|b| b.into_bytes());
    send_direct_request_bytes(method, url, headers, body_bytes).await
}

/// Byte-body variant used by the multipart compose path (C3): the renderer
/// sends structured multipart entries, Rust builds the raw multipart bytes,
/// and the body never round-trips through a UTF-8 string.
pub async fn send_direct_request_bytes(
    method: String,
    url: String,
    headers: Vec<ProxyHeaderEntry>,
    body: Option<Vec<u8>>,
) -> Result<ProxySessionDetail, String> {
    let request_method = Method::from_bytes(method.as_bytes())
        .map_err(|e| format!("invalid HTTP method '{method}': {e}"))?;
    let request_url = Url::parse(&url).map_err(|e| format!("invalid URL '{url}': {e}"))?;

    let host = request_url
        .host_str()
        .ok_or_else(|| format!("URL '{url}' does not contain a host"))?
        .to_string();
    let path = build_request_path(&request_url);
    let protocol = request_url.scheme().to_string();
    let query_params = build_query_params(&request_url);
    let request_id = Uuid::new_v4().to_string();

    // Build header map, skipping hop-by-hop headers
    let mut header_map = HeaderMap::new();
    for header in &headers {
        // Strip h2 pseudo-headers (`:method`, `:path`, `:scheme`, `:authority`)
        // carried in from replayed/composed h2 sessions. They are illegal as
        // HTTP/1.1 header names (rejected by `HeaderName::from_bytes` below) and
        // redundant with the method/URL set above. Mirrors
        // `build_upstream_headers_from_hyper`.
        if is_pseudo_header_name(&header.name) {
            continue;
        }
        if should_skip_request_header(&header.name) {
            continue;
        }
        let header_name = HeaderName::from_bytes(header.name.as_bytes())
            .map_err(|e| format!("invalid header name '{}': {e}", header.name))?;
        let header_value = HeaderValue::from_str(&header.value)
            .map_err(|e| format!("invalid header value for '{}': {e}", header.name))?;
        header_map.append(header_name, header_value);
    }

    let body_bytes = body.filter(|b| !b.is_empty()).unwrap_or_default();

    let raw_request = build_raw_http_head(&format!("{method} {path} HTTP/1.1"), &headers);

    let client = direct_http_client()?;

    let mut request_builder = client.request(request_method.clone(), request_url.clone());
    request_builder = request_builder.headers(header_map.clone());

    if !body_bytes.is_empty() {
        request_builder = request_builder.body(body_bytes.clone());
    }

    let started_at = Utc::now();
    let started_at_instant = Instant::now();

    // Bound the upstream send + response so a hanging upstream (TCP open but
    // no response, or a slow body) cannot block the Compose/Replay command
    // forever. The test override flows through the centralized timeout matrix.
    let upstream_timeout = crate::timeout_for(crate::TimeoutKind::UpstreamRequest);
    let timeout_secs = upstream_timeout.as_secs();

    let waiting_started_at = Instant::now();
    let response = match tokio::time::timeout(upstream_timeout, request_builder.send()).await {
        Ok(result) => result.map_err(|e| format!("failed to send request to '{url}': {e}"))?,
        Err(_) => {
            tracing::warn!(
                event = "direct_request_timed_out",
                request_id = %request_id,
                url = %url,
                timeout_secs,
                stage = "send",
                "direct_request_timed_out"
            );
            return Err(format!(
                "upstream '{url}' did not respond within {timeout_secs}s."
            ));
        }
    };
    let waiting_ms = waiting_started_at.elapsed().as_millis();

    let status_code = response.status();
    let response_headers = response.headers().clone();

    let response_read_started_at = Instant::now();
    // P1-5: no outer total-duration cap on the body read — the reader bounds
    // each chunk by the response-body idle ceiling, so a slow-but-alive body
    // (large download) completes while a truly dead stream fails within the
    // idle ceiling.
    let (response_body, response_body_size_bytes, body_truncated, _) =
        crate::upstream::read_response_body_with_limit(response, &request_id, false)
            .await
            .map_err(|error| format!("failed to read response body: {error}"))?;
    let response_read_ms = response_read_started_at.elapsed().as_millis();

    tracing::debug!(
        event = "direct_request_completed",
        request_id = %request_id,
        method = %method,
        url = %url,
        status_code = status_code.as_u16(),
        waiting_ms = waiting_ms,
        response_read_ms = response_read_ms,
        "direct_request_completed"
    );

    let timing = ProxyTimingBreakdown {
        connect_ms: None,
        connection_reused: None,
        connection_wait_ms: None,
        dns_ms: None,
        request_send_ms: None,
        response_read_ms: Some(response_read_ms),
        tls_ms: None,
        total_ms: Some(started_at_instant.elapsed().as_millis()),
        waiting_ms: Some(waiting_ms),
    };

    let id = Uuid::new_v4().to_string();
    let response_header_entries = build_header_entries_from_map(&response_headers);
    let response_mime_type = response_headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);

    let summary = build_session_summary(SessionSummaryInput {
        id: id.clone(),
        method,
        host,
        path,
        protocol,
        url,
        status_code: status_code.as_u16(),
        size_bytes: response_body_size_bytes,
        response_mime_type,
        started_at,
        started_at_instant,
    });

    Ok(ProxySessionDetail {
        client_address: None,
        cookies: build_cookie_entries(&headers, &response_header_entries),
        id,
        query_params,
        raw_request_head: Some(raw_request),
        raw_response_head: Some(build_raw_http_head(
            &format!(
                "HTTP/1.1 {} {}",
                status_code.as_u16(),
                status_code.canonical_reason().unwrap_or("Unknown"),
            ),
            &response_header_entries,
        )),
        request_body: build_body_reference(&body_bytes, &header_map, body_bytes.len(), false),
        request_body_state: None,
        request_headers: headers,
        response_body: build_body_reference(
            &response_body,
            &response_headers,
            response_body_size_bytes,
            body_truncated,
        ),
        response_body_state: None,
        response_headers: response_header_entries,
        map_traces: Vec::new(),
        rewrite_traces: Vec::new(),
        server_ip: None,
        script_traces: Vec::new(),
        summary,
        throttle_traces: Vec::new(),
        tls_cipher_suite: None,
        tls_protocol: None,
        timing: Some(timing),
        timing_source: Some("compose".to_string()),
        trailers: None,
        h2_stream_id: None,
        // `send_direct_request` is the Compose/API-client path: it dials the
        // target itself and never consults the workspace's upstream proxy.
        via_upstream_proxy: None,
        failure: None,
    })
}

#[cfg(test)]
mod tests {
    use super::encrypted_tunnel_reason;
    use super::format_listener_bind_error;
    use super::Url;
    use super::{EncryptedTunnelReason, ProxySessionDetail, SslProxyingDecision};

    #[test]
    fn serializes_port_in_use_bind_failures_as_app_errors() {
        let error = std::io::Error::new(std::io::ErrorKind::AddrInUse, "Address already in use");
        let actual = format_listener_bind_error("127.0.0.1", 8888, &error);
        let parsed: serde_json::Value = serde_json::from_str(&actual).expect("valid json");

        assert_eq!(parsed["code"], "PORT_IN_USE");
        assert_eq!(parsed["details"]["port"], 8888);
        assert_eq!(parsed["details"]["host"], "127.0.0.1");
    }

    #[test]
    fn only_include_misses_are_reported_as_encrypted_tunnels() {
        assert_eq!(
            encrypted_tunnel_reason(true, false, SslProxyingDecision::IncludeMiss),
            Some(EncryptedTunnelReason::IncludeMiss)
        );
        // Global SSL decryption off, a configured exclusion, a per-host blind
        // entry, and a successfully intercepted host are all deliberate and
        // must not show up as "missed" decryption.
        assert_eq!(
            encrypted_tunnel_reason(false, false, SslProxyingDecision::IncludeMiss),
            None
        );
        assert_eq!(
            encrypted_tunnel_reason(true, false, SslProxyingDecision::Excluded),
            None
        );
        assert_eq!(
            encrypted_tunnel_reason(true, true, SslProxyingDecision::IncludeMiss),
            None
        );
        assert_eq!(
            encrypted_tunnel_reason(true, false, SslProxyingDecision::Intercept),
            None
        );
    }

    // -----------------------------------------------------------------------
    // CONNECT port parsing from URL
    // -----------------------------------------------------------------------

    #[test]
    fn connect_port_parsed_from_url() {
        // CONNECT target "example.com:8443" is parsed as "http://example.com:8443"
        // by read_proxy_request. Verify that url::Url extracts the custom port.
        let raw_path = "example.com:8443";
        let target_url = format!("http://{raw_path}");
        let url = Url::parse(&target_url).expect("valid URL");

        assert_eq!(url.port(), Some(8443));
        assert_eq!(url.host_str(), Some("example.com"));
    }

    #[test]
    fn connect_default_port_when_absent() {
        let raw_path = "example.com";
        let target_url = format!("http://{raw_path}");
        let url = Url::parse(&target_url).expect("valid URL");

        // No explicit port → url::Url returns None, proxy falls back to 443.
        assert_eq!(url.port(), None);
        assert_eq!(
            url.port().unwrap_or(super::DEFAULT_HTTPS_PORT),
            super::DEFAULT_HTTPS_PORT
        );
    }

    // -----------------------------------------------------------------------
    // accept_error_backoff
    // -----------------------------------------------------------------------

    #[test]
    fn accept_error_backoff_grows_exponentially_and_caps() {
        use super::{accept_error_backoff, ACCEPT_ERROR_BACKOFF_MAX};
        use std::time::Duration;

        assert_eq!(accept_error_backoff(1), Duration::from_millis(10));
        assert_eq!(accept_error_backoff(2), Duration::from_millis(20));
        assert_eq!(accept_error_backoff(3), Duration::from_millis(40));
        assert_eq!(accept_error_backoff(7), Duration::from_millis(640));
        // 8th consecutive failure would reach 1280ms — capped at 1s.
        assert_eq!(accept_error_backoff(8), ACCEPT_ERROR_BACKOFF_MAX);
        // Saturating: absurdly large counters still report the cap, no overflow.
        assert_eq!(accept_error_backoff(u32::MAX), ACCEPT_ERROR_BACKOFF_MAX);
    }

    fn loopback_fixture() -> (crate::ProxyConfig, crate::ProxyManagers) {
        use crate::{ProxyConfig, ProxyManagers, ProxyRuntimeConfig};
        let config = ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: 0,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        };
        let managers = ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        };
        (config, managers)
    }

    async fn prepare_loopback() -> (crate::StartedProxyServer, tokio::sync::oneshot::Sender<()>) {
        let (config, managers) = loopback_fixture();
        let (activate, ready) = tokio::sync::oneshot::channel();
        let proxy = super::start_proxy_server_at(
            config,
            managers,
            "127.0.0.1",
            crate::capture_budget::DEFAULT_CAPTURE_BYTE_BUDGET,
            Some(ready),
        )
        .await
        .expect("reserve port");
        (proxy, activate)
    }

    #[tokio::test]
    async fn replacement_listener_defers_queued_requests_until_activation() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (proxy, activate) = prepare_loopback().await;
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", proxy.bound_port))
            .await
            .unwrap();
        client
            .write_all(b"GET /aiproxy-ca.crt HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut head = [0; 12];
        assert!(
            tokio::time::timeout(Duration::from_millis(50), client.read(&mut head))
                .await
                .is_err()
        );

        activate.send(()).unwrap();

        tokio::time::timeout(Duration::from_secs(2), client.read_exact(&mut head))
            .await
            .expect("queued request should now be served")
            .unwrap();
        assert_eq!(&head, b"HTTP/1.1 404");
        proxy.server_handle.shutdown().await;
    }

    #[tokio::test]
    async fn retiring_a_listener_closes_connections_waiting_for_a_header() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (proxy, activate) = prepare_loopback().await;
        let address = ("127.0.0.1", proxy.bound_port);
        activate.send(()).unwrap();
        let mut pending = tokio::net::TcpStream::connect(address).await.unwrap();
        // Wait for a later connection to be served before retiring the listener.
        let mut probe = tokio::net::TcpStream::connect(address).await.unwrap();
        probe
            .write_all(b"GET /aiproxy-ca.crt HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), probe.read_u8())
            .await
            .unwrap()
            .unwrap();

        proxy.server_handle.shutdown().await;

        let mut byte = [0];
        let read = tokio::time::timeout(Duration::from_secs(2), pending.read(&mut byte))
            .await
            .expect("the old listener must not wait for another request");
        assert_eq!(read.unwrap(), 0);
    }

    #[tokio::test]
    async fn retiring_a_listener_closes_established_keepalive_connections() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let upstream = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = upstream.local_addr().unwrap();
        let (proxy, activate) = prepare_loopback().await;
        activate.send(()).unwrap();
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", proxy.bound_port))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            client
                .write_all(
                    format!("GET http://{addr}/first HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes(),
                )
                .await
                .unwrap();
            let (mut peer, _) = upstream.accept().await.unwrap();
            let mut request = [0; 512];
            assert!(peer.read(&mut request).await.unwrap() > 0);
            peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            let mut response = Vec::new();
            while !response.ends_with(b"\r\n\r\n") {
                response.push(client.read_u8().await.unwrap());
            }
            assert!(response.starts_with(b"HTTP/1.1 200"));
            assert!(futures_util::poll!(std::pin::pin!(client.read_u8())).is_pending());

            proxy.server_handle.shutdown().await;

            assert_eq!(client.read(&mut [0]).await.unwrap(), 0);
        })
        .await
        .expect("keepalive client must see EOF when the listener retires");
    }

    #[tokio::test]
    async fn failed_switch_can_shut_down_a_listener_before_activation() {
        let (proxy, activate) = prepare_loopback().await;

        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            proxy.server_handle.shutdown(),
        )
        .await
        .expect("shutdown must not wait for activation");

        assert!(activate.send(()).is_err());
    }

    /// P0-3 regression: a full capture byte budget must never stall the data
    /// path or let item count alone mirror large bodies into memory. The
    /// collector is intentionally not polled while eight 48 KiB POSTs run
    /// against a 64 KiB budget: every client must still receive its 200 reply
    /// promptly and only one pending capture may be admitted.
    ///
    /// P0-3 residual: the admitted pending record must NOT be left without a
    /// terminal. Its terminal is guaranteed by the byte reserve taken at
    /// pending admission; because the full request body no longer fits, that
    /// terminal is degraded to a bodyless summary (status 200, original
    /// `size_bytes`, matching session id). Pending captures that could not be
    /// admitted are dropped up front, so draining the receiver yields no
    /// pending-only (status 0, no failure) record. Once drained, all reserved
    /// bytes return and a follow-up request captures pending + terminal again.
    #[tokio::test]
    async fn capture_budget_drops_overflow_without_stalling_forwarding() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let upstream_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = upstream_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut content_length = 0usize;
                    let mut header_end = None;
                    let mut chunk = [0u8; 4096];
                    loop {
                        let Ok(read) = stream.read(&mut chunk).await else {
                            return;
                        };
                        if read == 0 {
                            return;
                        }
                        request.extend_from_slice(&chunk[..read]);
                        if header_end.is_none()
                            && let Some(position) =
                                request.windows(4).position(|window| window == b"\r\n\r\n")
                        {
                            header_end = Some(position + 4);
                            let head = String::from_utf8_lossy(&request[..position]);
                            content_length = head
                                .lines()
                                .find_map(|line| {
                                    let (name, value) = line.split_once(':')?;
                                    name.eq_ignore_ascii_case("content-length")
                                        .then(|| value.trim().parse::<usize>().ok())
                                        .flatten()
                                })
                                .unwrap_or(0);
                        }
                        if let Some(end) = header_end
                            && request.len() >= end + content_length
                        {
                            break;
                        }
                    }
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let (config, managers) = loopback_fixture();
        const BUDGET_BYTES: usize = 64 * 1024;
        let mut proxy =
            super::start_proxy_server_at(config, managers, "127.0.0.1", BUDGET_BYTES, None)
                .await
                .expect("loopback proxy starts");
        let proxy_port = proxy.bound_port;

        let body = "x".repeat(48 * 1024);
        let mut clients = Vec::new();
        for _ in 0..8 {
            let body = body.clone();
            clients.push(tokio::spawn(async move {
                let mut client = TcpStream::connect(("127.0.0.1", proxy_port))
                    .await
                    .unwrap();
                let request = format!(
                    "POST http://127.0.0.1:{upstream_port}/budget HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                client.write_all(request.as_bytes()).await.unwrap();
                client.write_all(body.as_bytes()).await.unwrap();
                let mut response = String::new();
                let read = tokio::time::timeout(
                    Duration::from_secs(2),
                    client.read_to_string(&mut response),
                )
                .await
                .expect("client must not wait for capture budget");
                read.unwrap();
                assert!(
                    response.contains("HTTP/1.1 200 OK"),
                    "unexpected response: {response}"
                );
            }));
        }
        for client in clients {
            tokio::time::timeout(Duration::from_secs(4), client)
                .await
                .expect("all clients finish within the bound")
                .unwrap();
        }

        // The collector has not polled the receiver yet: the admitted pending
        // capture and its reserved terminal bytes hold most of the byte budget.
        assert!(
            proxy
                .session_receiver
                .available_budget_bytes()
                .expect("server receiver is budgeted")
                < BUDGET_BYTES
        );

        let mut admitted = Vec::new();
        loop {
            match tokio::time::timeout(Duration::from_millis(80), proxy.session_receiver.recv())
                .await
            {
                Ok(Some(detail)) => admitted.push(detail),
                Ok(None) => break,
                Err(_) => break,
            }
        }
        // Invariant: every pending-only record (status 0 without failure) must
        // be closed by a terminal record for the same session id.
        let pending_only: Vec<&ProxySessionDetail> = admitted
            .iter()
            .filter(|detail| detail.summary.status_code == 0 && detail.failure.is_none())
            .collect();
        assert_eq!(
            pending_only.len(),
            1,
            "only one 48 KiB pending capture fits a 64 KiB budget alongside its terminal reserve; got {admitted:?}"
        );
        let pending = pending_only[0];
        let terminal = admitted
            .iter()
            .find(|detail| {
                detail.id == pending.id
                    && (detail.summary.status_code > 0 || detail.failure.is_some())
            })
            .unwrap_or_else(|| {
                panic!(
                    "pending session {} was left without a terminal record; admitted statuses: {:?}",
                    pending.id,
                    admitted
                        .iter()
                        .map(|detail| (
                            detail.id.as_str(),
                            detail.summary.status_code,
                            detail.failure.is_some()
                        ))
                        .collect::<Vec<_>>()
                )
            });
        assert_eq!(
            terminal.summary.status_code, 200,
            "degraded terminal must keep the terminal status"
        );
        assert_eq!(
            terminal.summary.size_bytes, 2,
            "degraded terminal must keep the response size in the summary"
        );
        assert_eq!(
            admitted.len(),
            2,
            "expected one admitted pending record plus its degraded terminal record"
        );
        assert!(
            terminal.request_body.is_none(),
            "a 48 KiB body cannot fit the terminal reserve under a 64 KiB budget; the terminal must be bodyless"
        );
        assert!(
            terminal.response_body.is_none(),
            "the degraded terminal must not carry a response body either"
        );
        assert!(
            admitted
                .iter()
                .filter(|detail| detail.id != pending.id)
                .all(|detail| detail.summary.status_code > 0 || detail.failure.is_some()),
            "over-budget pending captures must be dropped instead of leaving pending-only records"
        );
        assert_eq!(
            proxy.session_receiver.available_budget_bytes(),
            Some(BUDGET_BYTES),
            "receiving pending + terminal returns both the pending quota and the unused terminal reserve"
        );

        // Budget restored: a small follow-up request captures both its pending
        // and full terminal records (FIFO order) and returns a normal 200.
        let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
        let request = format!(
            "GET http://127.0.0.1:{upstream_port}/after-budget HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        tokio::time::timeout(Duration::from_secs(2), client.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(response.contains("HTTP/1.1 200 OK"));

        let recovered_pending =
            tokio::time::timeout(Duration::from_secs(2), proxy.session_receiver.recv())
                .await
                .expect("pending capture is admitted again after budget drain")
                .expect("session receiver still open");
        assert_eq!(recovered_pending.summary.status_code, 0);
        let final_detail =
            tokio::time::timeout(Duration::from_secs(2), proxy.session_receiver.recv())
                .await
                .expect("completed session is captured after budget drain")
                .expect("session receiver still open");
        assert_eq!(final_detail.id, recovered_pending.id);
        assert_eq!(final_detail.summary.status_code, 200);
        assert!(
            final_detail.request_body.is_none(),
            "the follow-up GET has no request body"
        );
        assert!(
            final_detail.response_body.is_some(),
            "with the budget restored the terminal keeps its response body"
        );
        assert_eq!(
            proxy.session_receiver.available_budget_bytes(),
            Some(BUDGET_BYTES)
        );

        proxy.server_handle.shutdown().await;
        upstream_task.abort();
    }

    /// P0-3 residual: a client that disconnects after its pending capture was
    /// admitted must not leave a pending-only record behind. Hyper cancels the
    /// in-flight handler, the pending-request cancellation guard's Drop runs,
    /// and its terminal (499 + `client_closed`) is emitted through the
    /// reservation taken at pending admission. Draining the receiver therefore
    /// shows a pending record immediately followed by its terminal record.
    #[tokio::test]
    async fn cancelled_client_session_gets_terminal_instead_of_pending_only() {
        use crate::{ProxyConfig, ProxyManagers, ProxyRuntimeConfig};
        use std::time::Duration;
        use tokio::io::AsyncWriteExt;
        use tokio::net::{TcpListener, TcpStream};

        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let upstream_task = tokio::spawn(async move {
            // Accept and hold the upstream connection without responding: the
            // request stays in the upstream wait until the client cancels.
            let mut held = Vec::new();
            while let Ok((stream, _)) = upstream_listener.accept().await {
                held.push(stream);
            }
        });

        let config = ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: 0,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        };
        let managers = ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        };
        let mut proxy = super::start_loopback_proxy_server(config, managers)
            .await
            .expect("loopback proxy starts");
        let proxy_port = proxy.bound_port;

        let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
        let request = format!(
            "GET http://127.0.0.1:{upstream_port}/cancel HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await.unwrap();

        // Wait until the pending capture was admitted: at that point the
        // request is in the upstream wait with an armed cancellation guard.
        let pending = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let detail = proxy
                    .session_receiver
                    .recv()
                    .await
                    .expect("session receiver open");
                if detail.summary.status_code == 0 {
                    break detail;
                }
            }
        })
        .await
        .expect("pending capture admitted before client cancellation");
        assert!(pending.failure.is_none());

        // Drop the client connection entirely so hyper cancels the in-flight
        // handler and drops its PendingRequestCancellationGuard.
        drop(client);

        let terminal = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let detail = proxy
                    .session_receiver
                    .recv()
                    .await
                    .expect("session receiver open");
                if detail.id == pending.id
                    && (detail.summary.status_code > 0 || detail.failure.is_some())
                {
                    break detail;
                }
            }
        })
        .await
        .expect("cancelled request must emit a terminal capture instead of leaving pending-only");
        assert_eq!(terminal.summary.status_code, 499);
        let failure = terminal
            .failure
            .as_ref()
            .expect("cancellation terminal must carry a failure marker");
        assert_eq!(failure.origin, "client");
        assert_eq!(failure.kind, "client_closed");
        assert_eq!(
            terminal.summary.failure.as_ref().map(|f| f.kind.as_str()),
            Some("client_closed")
        );

        // No other pending-only records remain after a short drain.
        let mut pending_only = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(150);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, proxy.session_receiver.recv()).await {
                Ok(Some(detail)) => {
                    if detail.summary.status_code == 0 && detail.failure.is_none() {
                        pending_only.push(detail.id);
                    }
                }
                _ => break,
            }
        }
        assert!(
            pending_only.is_empty(),
            "cancellation left pending-only captures: {pending_only:?}"
        );

        proxy.server_handle.shutdown().await;
        upstream_task.abort();
    }
}
