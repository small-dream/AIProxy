use super::*;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

static CONNECT_FAILURE_THROTTLE: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
const CONNECT_FAILURE_THROTTLE_WINDOW: Duration = Duration::from_secs(10);

fn should_emit_connect_failure(host: &str) -> bool {
    let hosts = CONNECT_FAILURE_THROTTLE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut hosts = hosts
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let key = host.trim().to_ascii_lowercase();
    let now = Instant::now();
    hosts.retain(|_, last| now.duration_since(*last) < CONNECT_FAILURE_THROTTLE_WINDOW);
    if hosts.contains_key(&key) {
        return false;
    }
    hosts.insert(key, now);
    true
}

pub(crate) fn classify_upstream_failure(message: &str) -> &'static str {
    let message = message.to_ascii_lowercase();
    if message.contains("dns") || message.contains("resolve") {
        "dns"
    } else if message.contains("refused") {
        "connect_refused"
    } else if message.contains("timed out") || message.contains("timeout") {
        "connect_timeout"
    } else if message.contains("certificate") || message.contains("tls") {
        "upstream_tls"
    } else if message.contains("reset")
        || message.contains("closed before")
        || message.contains("unexpected eof")
    {
        "upstream_reset"
    } else {
        "other"
    }
}

async fn send_connect_failure_session(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: Option<&crate::capture_budget::CaptureBudget>,
    host: &str,
    port: u16,
    client_addr: SocketAddr,
    failure: crate::SessionFailure,
) {
    if !should_emit_connect_failure(host) {
        return;
    }
    let now = Utc::now();
    let id = Uuid::new_v4().to_string();
    let target = format!("{host}:{port}");
    let mut detail = ProxySessionDetail {
        client_address: Some(client_addr.to_string()),
        cookies: Vec::new(),
        id: id.clone(),
        query_params: Vec::new(),
        raw_request_head: Some(format!(
            "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"
        )),
        raw_response_head: None,
        request_body: None,
        request_body_state: None,
        request_headers: Vec::new(),
        response_body: None,
        response_body_state: None,
        response_headers: Vec::new(),
        map_traces: Vec::new(),
        rewrite_traces: Vec::new(),
        server_ip: None,
        tls_cipher_suite: None,
        tls_protocol: None,
        summary: ProxySessionSummary {
            id,
            method: "CONNECT".to_string(),
            host: host.to_string(),
            path: target.clone(),
            protocol: "http".to_string(),
            scheme: "https".to_string(),
            http_version: "1.1".to_string(),
            transport_protocol: "tcp".to_string(),
            application_protocol: "http".to_string(),
            started_at: now.to_rfc3339(),
            finished_at: now.to_rfc3339(),
            duration_ms: 0,
            size_bytes: 0,
            status_code: 0,
            url: format!("https://{target}"),
            response_mime_type: None,
            failure: None,
        },
        script_traces: Vec::new(),
        throttle_traces: Vec::new(),
        timing: Some(ProxyTimingBreakdown {
            connect_ms: None,
            connection_reused: None,
            connection_wait_ms: None,
            dns_ms: None,
            request_send_ms: None,
            response_read_ms: None,
            tls_ms: None,
            total_ms: Some(0),
            waiting_ms: None,
        }),
        timing_source: Some("proxy".to_string()),
        trailers: None,
        h2_stream_id: None,
        via_upstream_proxy: None,
        failure: None,
    };
    detail.set_failure(Some(failure));
    let result = crate::capture_budget::send_session_capture(
        sender,
        budget,
        detail,
        crate::capture_budget::CaptureSendMode::Terminal,
    )
    .await;
    crate::capture_budget::log_capture_send_result("session_send_dropped", result);
}

// ---------------------------------------------------------------------------
// CONNECT tunnel handling: blind relay, MITM, HTTPS WebSocket upgrade
// ---------------------------------------------------------------------------

/// How often the inbound h2 server probes an idle client connection with PING
/// frames. Without this a half-open MITM connection (peer vanished behind a
/// dropped NAT mapping, laptop asleep, middlebox silently discarding the flow)
/// is never detected: hyper keeps the connection open indefinitely and the
/// per-connection resources stay pinned. The interval and timeout are defined
/// in the centralized timeout matrix.
/// Why a client refused the certificate we presented.
///
/// The distinction matters for log severity: one case is a configuration
/// problem the user can fix, the other is a client working exactly as designed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientHandshakeRejection {
    /// The client could not build a trust chain to our root CA — the
    /// certificate is not installed, or not trusted for TLS on the device.
    /// Actionable, so it stays visible in the log.
    UntrustedRoot,
    /// The client rejected the certificate with a cert-specific alert.
    /// Usually certificate pinning (nothing the user can change will make it
    /// succeed), but be careful: OpenSSL-derived stacks also map some
    /// chain-validation failures (invalid CA, untrusted leaf) to
    /// `bad_certificate`, so this class must not be *reported* as pinning —
    /// only as "certificate rejected". Not worth a warning per connection.
    CertificateRejected,
    /// Anything else: a protocol-level failure, a truncated handshake, I/O.
    Other,
}

/// Classify a failed `TlsAcceptor::accept`.
///
/// The alert code is the useful signal and it is only available on the
/// underlying `rustls::Error`, so downcast rather than matching the formatted
/// string — the `Display` text is not a stable interface.
pub(crate) fn classify_client_handshake_error(error: &std::io::Error) -> ClientHandshakeRejection {
    let Some(rustls_error) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    else {
        return ClientHandshakeRejection::Other;
    };

    match rustls_error {
        rustls::Error::AlertReceived(alert) => match alert {
            // RFC 8446 §6.2: sent when the chain does not reach a trust anchor.
            rustls::AlertDescription::UnknownCA => ClientHandshakeRejection::UntrustedRoot,
            // "Chain verified, certificate still unacceptable" — the alert a
            // pinning implementation sends. `BadCertificate` and `AccessDenied`
            // show up from stricter stacks for the same reason; OpenSSL-based
            // stacks also use `bad_certificate` for chain failures, hence the
            // deliberately non-committal variant name.
            rustls::AlertDescription::CertificateUnknown
            | rustls::AlertDescription::BadCertificate
            | rustls::AlertDescription::AccessDenied => {
                ClientHandshakeRejection::CertificateRejected
            }
            _ => ClientHandshakeRejection::Other,
        },
        _ => ClientHandshakeRejection::Other,
    }
}

/// Connection metadata used to report blind-relay failures as sessions.
#[derive(Clone, Copy)]
pub(crate) struct TunnelConnectContext<'a> {
    pub(crate) host: &'a str,
    pub(crate) port: u16,
    pub(crate) session_sender: &'a mpsc::Sender<ProxySessionDetail>,
    pub(crate) capture_budget: Option<&'a crate::capture_budget::CaptureBudget>,
    pub(crate) client_addr: SocketAddr,
}

/// Optional telemetry sink for an Include-miss blind tunnel. Present only when
/// the tunnel qualifies for the Sessions "Encrypted" group.
#[derive(Clone)]
pub(crate) struct EncryptedTunnelContext {
    pub(crate) sender: mpsc::Sender<EncryptedTunnelSummary>,
    pub(crate) workspace_id: String,
    pub(crate) reason: EncryptedTunnelReason,
}

/// Blind TCP relay for CONNECT when SSL interception is disabled.
pub(crate) async fn tunnel_blind_relay<S: AsyncRead + AsyncWrite + Unpin>(
    mut client_stream: S,
    dns_manager: &Option<Arc<DnsManager>>,
    workspace_id: &str,
    upstream_proxy: Option<Arc<crate::upstream_proxy::UpstreamProxyConfig>>,
    connect: TunnelConnectContext<'_>,
    encrypted_tunnel: Option<EncryptedTunnelContext>,
) -> Result<(), String> {
    let TunnelConnectContext {
        host,
        port,
        session_sender,
        capture_budget,
        client_addr,
    } = connect;
    // Created before the dial so the Overview can show the attempt immediately,
    // including one that fails to connect.
    let mut encrypted_reporter = encrypted_tunnel.map(|context| {
        EncryptedTunnelReporter::new(
            context.sender,
            &context.workspace_id,
            host,
            port,
            context.reason,
            Some(client_addr.to_string()),
        )
    });
    // Resolve DNS override FIRST (must happen before connecting upstream),
    // then connect the upstream BEFORE telling the client the tunnel is up.
    // If the upstream is unreachable we reply 502 Bad Gateway so the client
    // gets real feedback instead of a fake 200 followed by a dead tunnel (M4).
    //
    // The override is passed to the dialer rather than pre-substituted into the
    // host, so that when an upstream proxy is in play the hostname still
    // reaches it verbatim (its routing rules need the domain, not an IP).
    let dns_override_ip = resolve_dns_override(dns_manager, workspace_id, host);
    if let Some(ip) = &dns_override_ip {
        tracing::info!(
            event = "dns_override_applied",
            host = %host,
            override_ip = %ip,
            "dns_override_applied"
        );
    }
    // Bound the upstream connect so a slow/unreachable target — or a stalled
    // upstream proxy handshake — cannot hold a connection permit indefinitely
    // (H4). On timeout we reply 504 Gateway Timeout, matching the
    // connect-failure path established in M4.
    let connect_result = timeout(
        crate::timeout_for(crate::TimeoutKind::ConnectTunnelConnect),
        crate::upstream_proxy::dial_target(upstream_proxy.as_deref(), host, port, dns_override_ip),
    )
    .await;
    let upstream = match connect_result {
        Ok(Ok((stream, route))) => {
            tracing::debug!(
                event = "connect_tunnel_upstream_connected",
                host = %host,
                port = port,
                via_upstream_proxy = matches!(route, crate::upstream_proxy::DialRoute::UpstreamProxy),
                "connect_tunnel_upstream_connected"
            );
            if let Some(reporter) = encrypted_reporter.as_mut() {
                reporter.mark_connected();
            }
            stream
        }
        Ok(Err(e)) => {
            tracing::warn!(
                event = "connect_tunnel_upstream_failed",
                host = %host,
                port = port,
                error = %e,
                "connect_tunnel_upstream_failed"
            );
            let message = format!("failed to connect to upstream {host}:{port}: {e}");
            send_connect_failure_session(
                session_sender,
                capture_budget,
                host,
                port,
                client_addr,
                crate::SessionFailure::upstream(classify_upstream_failure(&message), &message),
            )
            .await;
            if let Some(reporter) = encrypted_reporter.take() {
                reporter.finish(EncryptedTunnelStatus::Failed, 0, 0).await;
            }
            write_plain_text_response(&mut client_stream, StatusCode::BAD_GATEWAY, &message)
                .await
                .ok();
            return Err(message);
        }
        Err(_elapsed) => {
            tracing::warn!(
                event = "connect_tunnel_upstream_timeout",
                host = %host,
                port = port,
                timeout_secs = crate::timeout_for(crate::TimeoutKind::ConnectTunnelConnect).as_secs(),
                "connect_tunnel_upstream_timeout"
            );
            let message = format!(
                "timed out connecting to upstream {host}:{port} after {}s",
                crate::timeout_for(crate::TimeoutKind::ConnectTunnelConnect).as_secs()
            );
            send_connect_failure_session(
                session_sender,
                capture_budget,
                host,
                port,
                client_addr,
                crate::SessionFailure::upstream("connect_timeout", &message),
            )
            .await;
            if let Some(reporter) = encrypted_reporter.take() {
                reporter.finish(EncryptedTunnelStatus::Failed, 0, 0).await;
            }
            write_plain_text_response(&mut client_stream, StatusCode::GATEWAY_TIMEOUT, &message)
                .await
                .ok();
            return Err(message);
        }
    };

    // Upstream connected — now the tunnel is real. Tell the client. Bounded
    // (P0-2 residual): a client that stops reading here must not pin this
    // connection's permit forever.
    if let Err(error) = crate::http_io::write_pre_tunnel_bytes(
        &mut client_stream,
        b"HTTP/1.1 200 Connection Established\r\n\r\n",
    )
    .await
    {
        // The upstream dial succeeded but the client vanished before the tunnel
        // was announced; close the tunnel record explicitly so it cannot stay
        // "active" until the proxy stops.
        if let Some(reporter) = encrypted_reporter.take() {
            reporter.finish(EncryptedTunnelStatus::Failed, 0, 0).await;
        }
        return Err(error);
    }

    // Bidirectional relay with IDLE-RESET timeout, honoring TCP half-close.
    //
    // This is a hand-rolled select loop over `tokio::io::split` reader/writer
    // halves. It replaces an earlier design that wrapped the whole relay in a
    // single overall `timeout(idle, copy_bidirectional(...))` (H4). That overall
    // cap was a product regression for a Charles-like proxy: blind CONNECT
    // tunnels routinely carry LONG-LIVED connections (SSH-over-CONNECT, database
    // tunnels, websocket-over-CONNECT) that are legitimately quiet for >10 min
    // between bursts but must NOT be killed. An overall cap kills active
    // sessions; only an IDLE-RESET (timer reset whenever bytes flow in EITHER
    // direction) correctly distinguishes "hung/half-open" from "legitimately
    // quiet long-lived".
    //
    // Hand-writing the loop (rather than spawning `copy_bidirectional` + a
    // watchdog) is deliberate: it lets us preserve the TCP half-close semantics
    // that a prior audit fix (H6) relied on and that `copy_bidirectional`
    // already implements correctly. The rules:
    //   - On `Ok(0)` (EOF) from one reader: `shutdown` the OTHER side's writer
    //     (half-close) so a server waiting on EOF proceeds and returns its
    //     response, while continuing to flush in-flight data on the surviving
    //     direction. When both directions are done, break.
    //   - On error: break (dropping both streams closes both sides).
    //   - Idle deadline elapsed with NO activity in either direction since the
    //     last reset: break (hung/half-open peer; reclaim the permit).
    //
    // The idle deadline is reset to `now + crate::timeout_for(crate::TimeoutKind::TunnelIdle)` whenever ANY
    // non-zero chunk is relayed in EITHER direction. Default 10 min, so a truly
    // silent tunnel ends within that window instead of holding the connection
    // permit forever (max 1024 concurrent) and rejecting all new connections.
    //
    // P0-2: every write (data chunk and half-close shutdown) is bounded by the
    // same idle window, and the window restarts on each accepted partial write.
    // A peer that stops reading therefore cannot park the branch body (and the
    // connection permit) forever, while a slow peer that keeps draining bytes
    // is still treated as making progress and is NOT disconnected as idle.
    let idle = crate::timeout_for(crate::TimeoutKind::TunnelIdle);
    let result = idle_reset_relay(client_stream, upstream, idle, encrypted_reporter.as_mut()).await;

    match result {
        RelayOutcome::IdleTimeout {
            client_to_upstream_bytes,
            upstream_to_client_bytes,
        } => {
            tracing::warn!(
                event = "tunnel_relay_idle_timeout",
                host = %host,
                idle_timeout_secs = idle.as_secs(),
                "tunnel_relay_idle_timeout"
            );
            if let Some(reporter) = encrypted_reporter.take() {
                reporter
                    .finish(
                        EncryptedTunnelStatus::Interrupted,
                        client_to_upstream_bytes,
                        upstream_to_client_bytes,
                    )
                    .await;
            }
            // Returning drops both streams (closing both sides) and the permit.
            Ok(())
        }
        RelayOutcome::Error {
            error,
            client_to_upstream_bytes,
            upstream_to_client_bytes,
        } => {
            if let Some(reporter) = encrypted_reporter.take() {
                reporter
                    .finish(
                        EncryptedTunnelStatus::Failed,
                        client_to_upstream_bytes,
                        upstream_to_client_bytes,
                    )
                    .await;
            }
            Err(map_io_error(error))
        }
        RelayOutcome::Done {
            client_to_upstream_bytes,
            upstream_to_client_bytes,
        } => {
            tracing::debug!(
                event = "tunnel_relay_completed",
                host = %host,
                client_to_upstream_bytes = client_to_upstream_bytes,
                upstream_to_client_bytes = upstream_to_client_bytes,
                "tunnel_relay_completed"
            );
            if let Some(reporter) = encrypted_reporter.take() {
                reporter
                    .finish(
                        EncryptedTunnelStatus::Completed,
                        client_to_upstream_bytes,
                        upstream_to_client_bytes,
                    )
                    .await;
            }
            Ok(())
        }
    }
}

/// Result of the idle-reset bidirectional relay.
enum RelayOutcome {
    /// Both directions reached EOF (or one EOF'd and the other then EOF'd after
    /// its in-flight data was flushed). Counts are bytes relayed per direction.
    Done {
        client_to_upstream_bytes: u64,
        upstream_to_client_bytes: u64,
    },
    /// No activity in either direction for the full idle window.
    IdleTimeout {
        client_to_upstream_bytes: u64,
        upstream_to_client_bytes: u64,
    },
    /// An I/O error occurred on either side.
    Error {
        client_to_upstream_bytes: u64,
        error: io::Error,
        upstream_to_client_bytes: u64,
    },
}

/// Idle-reset bidirectional relay over split halves, preserving TCP half-close.
///
/// See the comment block in `tunnel_blind_relay` for the full design rationale.
async fn idle_reset_relay<S, U>(
    client_stream: S,
    upstream: U,
    idle: Duration,
    mut reporter: Option<&mut EncryptedTunnelReporter>,
) -> RelayOutcome
where
    S: AsyncRead + AsyncWrite + Unpin,
    // Generic over the upstream too: it is a direct TCP stream when dialing the
    // origin, or a proxy-tunneled (possibly TLS-wrapped) stream when an
    // upstream proxy is configured.
    U: AsyncRead + AsyncWrite + Unpin,
{
    let (mut client_read, mut client_write) = tokio::io::split(client_stream);
    let (mut upstream_read, mut upstream_write) = tokio::io::split(upstream);

    let mut client_to_upstream_bytes: u64 = 0;
    let mut upstream_to_client_bytes: u64 = 0;

    // Track whether each direction's writer has been shut down (half-closed).
    // A direction is "done" once its SOURCE reader hits EOF; we then shut down
    // the OTHER side's writer and stop reading that source.
    let mut client_to_upstream_done = false; // client -> upstream direction finished?
    let mut upstream_to_client_done = false; // upstream -> client direction finished?

    let mut buf_client = [0u8; READ_BUFFER_BYTES];
    let mut buf_upstream = [0u8; READ_BUFFER_BYTES];

    let mut idle_deadline = Instant::now() + idle;

    loop {
        // If both directions are finished, the relay is complete.
        if client_to_upstream_done && upstream_to_client_done {
            return RelayOutcome::Done {
                client_to_upstream_bytes,
                upstream_to_client_bytes,
            };
        }

        let now = Instant::now();
        if now >= idle_deadline {
            return RelayOutcome::IdleTimeout {
                client_to_upstream_bytes,
                upstream_to_client_bytes,
            };
        }
        let remaining = idle_deadline - now;

        tokio::select! {
            // Idle deadline elapsed with no activity in either direction.
            _ = tokio::time::sleep(remaining) => {
                return RelayOutcome::IdleTimeout {
                    client_to_upstream_bytes,
                    upstream_to_client_bytes,
                };
            }

            // client -> upstream
            read_bytes = async {
                if client_to_upstream_done {
                    // Park forever; this branch must never win when done.
                    std::future::pending::<io::Result<usize>>().await
                } else {
                    client_read.read(&mut buf_client).await
                }
            } => {
                match read_bytes {
                    Ok(0) => {
                        // Client EOF: half-close the upstream writer so a server
                        // waiting on EOF proceeds, and stop reading the client.
                        if shutdown_relay_writer(&mut upstream_write, idle)
                            .await
                            .is_err()
                        {
                            return RelayOutcome::IdleTimeout {
                                client_to_upstream_bytes,
                                upstream_to_client_bytes,
                            };
                        }
                        client_to_upstream_done = true;
                    }
                    Ok(n) => {
                        // H4 I1: reset the idle deadline based on when the READ
                        // completed, not when the WRITE finishes. A slow peer
                        // (full TCP receive window / backpressure) must not be
                        // able to consume the idle budget during the write for
                        // data that has already arrived. Capturing this instant
                        // BEFORE write_all keeps slow-write long-lived tunnels
                        // alive — the core H4 guarantee.
                        let read_completed_at = Instant::now();
                        let write = write_chunk_counted_bounded(
                            &mut upstream_write,
                            &buf_client[..n],
                            idle,
                            read_completed_at,
                        )
                        .await;
                        client_to_upstream_bytes += write.written;
                        if let Some(reporter) = reporter.as_deref_mut() {
                            reporter.observe(
                                client_to_upstream_bytes,
                                upstream_to_client_bytes,
                                write.last_progress,
                            );
                        }
                        if let Err(error) = write.result {
                            if error.kind() == io::ErrorKind::TimedOut {
                                return RelayOutcome::IdleTimeout {
                                    client_to_upstream_bytes,
                                    upstream_to_client_bytes,
                                };
                            }
                            return RelayOutcome::Error {
                                client_to_upstream_bytes,
                                error,
                                upstream_to_client_bytes,
                            };
                        }
                        // Progress-aware idle reset (P0-2): the deadline follows
                        // the last accepted partial write, so a slow but
                        // continuously draining peer is never mistaken for an
                        // idle one even when the write outlasts the idle window.
                        idle_deadline = write.last_progress + idle;
                    }
                    Err(error) => return RelayOutcome::Error {
                        client_to_upstream_bytes,
                        error,
                        upstream_to_client_bytes,
                    },
                }
            }

            // upstream -> client
            read_bytes = async {
                if upstream_to_client_done {
                    std::future::pending::<io::Result<usize>>().await
                } else {
                    upstream_read.read(&mut buf_upstream).await
                }
            } => {
                match read_bytes {
                    Ok(0) => {
                        // Upstream EOF: half-close the client writer so the
                        // client learns the response is complete, and stop
                        // reading the upstream.
                        if shutdown_relay_writer(&mut client_write, idle)
                            .await
                            .is_err()
                        {
                            return RelayOutcome::IdleTimeout {
                                client_to_upstream_bytes,
                                upstream_to_client_bytes,
                            };
                        }
                        upstream_to_client_done = true;
                    }
                    Ok(n) => {
                        // H4 I1: same slow-write protection as the
                        // client->upstream direction — anchor the deadline on
                        // the read-completion instant, not post-write.
                        let read_completed_at = Instant::now();
                        let write = write_chunk_counted_bounded(
                            &mut client_write,
                            &buf_upstream[..n],
                            idle,
                            read_completed_at,
                        )
                        .await;
                        upstream_to_client_bytes += write.written;
                        if let Some(reporter) = reporter.as_deref_mut() {
                            reporter.observe(
                                client_to_upstream_bytes,
                                upstream_to_client_bytes,
                                write.last_progress,
                            );
                        }
                        if let Err(error) = write.result {
                            if error.kind() == io::ErrorKind::TimedOut {
                                return RelayOutcome::IdleTimeout {
                                    client_to_upstream_bytes,
                                    upstream_to_client_bytes,
                                };
                            }
                            return RelayOutcome::Error {
                                client_to_upstream_bytes,
                                error,
                                upstream_to_client_bytes,
                            };
                        }
                        idle_deadline = write.last_progress + idle;
                    }
                    Err(error) => return RelayOutcome::Error {
                        client_to_upstream_bytes,
                        error,
                        upstream_to_client_bytes,
                    },
                }
            }
        }
    }
}

/// Result of a bounded, progress-aware relay chunk write.
struct BoundedRelayWrite {
    /// `Err(TimedOut)` means the peer accepted zero bytes for the whole stall
    /// window; the relay must return instead of parking indefinitely.
    result: io::Result<()>,
    /// Bytes the peer accepted, valid even on failure/timeout.
    written: u64,
    /// Instant of the most recent accepted write (or the read-completion time
    /// when no byte was accepted). Used to reset the relay idle deadline.
    last_progress: Instant,
}

/// Write a full chunk while reporting how many bytes the peer accepted even
/// when a later write fails, and bound how long the peer may accept NO bytes.
///
/// P0-2: `write_all` used to park the select! branch body forever when the
/// peer stopped reading, so neither the idle deadline nor the other direction
/// was polled and the connection permit stayed pinned. Each individual write
/// is now wrapped in the relay idle timeout; a successful (partial) write is
/// progress and restarts the clock, preserving H4 I1's "slow but alive is not
/// idle" guarantee while a peer that makes no progress for the whole window
/// makes the relay return.
async fn write_chunk_counted_bounded<W: AsyncWrite + Unpin>(
    writer: &mut W,
    mut data: &[u8],
    stall_timeout: Duration,
    started_at: Instant,
) -> BoundedRelayWrite {
    let mut written = 0_u64;
    let mut last_progress = started_at;
    while !data.is_empty() {
        match timeout(stall_timeout, writer.write(data)).await {
            Ok(Ok(0)) => {
                return BoundedRelayWrite {
                    result: Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write the whole relayed chunk",
                    )),
                    written,
                    last_progress,
                };
            }
            Ok(Ok(count)) => {
                written += count as u64;
                last_progress = Instant::now();
                data = &data[count..];
            }
            Ok(Err(error)) => {
                return BoundedRelayWrite {
                    result: Err(error),
                    written,
                    last_progress,
                };
            }
            Err(_elapsed) => {
                return BoundedRelayWrite {
                    result: Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("relay write stalled for {stall_timeout:?} with no accepted bytes"),
                    )),
                    written,
                    last_progress,
                };
            }
        }
    }
    BoundedRelayWrite {
        result: Ok(()),
        written,
        last_progress,
    }
}

/// Half-close a relay writer with the same idle window as data writes.
///
/// A TLS/upstream-proxy write half may try to flush a close_notify while the
/// peer has stopped reading; an unbounded `shutdown().await` would reintroduce
/// the P0-2 hang on the EOF path. Non-stall shutdown errors keep the previous
/// best-effort behavior (they are ignored); `Err(())` means the shutdown made
/// no progress for the full idle window and the relay must terminate.
async fn shutdown_relay_writer<W: AsyncWrite + Unpin>(
    writer: &mut W,
    idle: Duration,
) -> Result<(), ()> {
    match timeout(idle, writer.shutdown()).await {
        Ok(_result) => Ok(()),
        Err(_elapsed) => Err(()),
    }
}

/// Read a complete HTTP response head (status line + headers) from a stream.
/// Returns the raw head bytes (including the trailing \r\n\r\n) and any body
/// bytes that followed in the same read.
///
/// M4: the head is returned as raw bytes (not a `String`) because HTTP header
/// field values are opaque octets — obs-text / percent-encoded / Latin-1 are
/// legal in the wild (e.g. a `Content-Disposition: filename=` with raw bytes, a
/// Latin-1 status reason, or a non-ASCII `Sec-WebSocket-Protocol` echo). A strict
/// `String::from_utf8` here turned any such byte into a hard error that the WS
/// upgrade path converted into a synthetic 502, even for a perfectly valid 101.
/// Callers that need text (status parsing, logging) should use
/// `String::from_utf8_lossy`; the raw bytes are forwarded to the client verbatim.
pub(crate) async fn read_http_response_head<R: AsyncReadExt + Unpin>(
    reader: &mut R,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut buf = Vec::with_capacity(READ_BUFFER_BYTES);
    let mut chunk = [0u8; READ_BUFFER_BYTES];

    loop {
        let bytes_read = reader
            .read(&mut chunk)
            .await
            .map_err(|e| format!("read response head: {e}"))?;
        if bytes_read == 0 {
            return Err("upstream closed before response head completed".to_string());
        }

        buf.extend_from_slice(&chunk[..bytes_read]);
        if buf.len() > MAX_HEADER_BYTES {
            return Err(format!(
                "response head exceeded maximum size of {MAX_HEADER_BYTES} bytes"
            ));
        }

        if let Some(header_end) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
            let body_start = header_end + 4;
            let head = buf[..body_start].to_vec();
            let prefix = buf[body_start..].to_vec();
            return Ok((head, prefix));
        }
    }
}

/// HTTPS MITM: terminate TLS, capture decrypted traffic, forward upstream.
///
/// Uses a hyper server connection to parse HTTP requests from the TLS stream.
/// This allows handling both HTTP/1.1 and HTTP/2 (based on ALPN negotiation)
/// through the same `HttpProxyService` request handler.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_connect_mitm<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut stream: S,
    host: String,
    port: u16,
    tls_manager: Arc<TlsManager>,
    client_addr: SocketAddr,
    session_sender: mpsc::Sender<ProxySessionDetail>,
    ws_message_sender: mpsc::Sender<crate::ws::WsMessageData>,
    breakpoint_manager: Option<Arc<BreakpointManager>>,
    rewrite_manager: Option<Arc<RewriteManager>>,
    map_manager: Option<Arc<MapManager>>,
    script_manager: Option<Arc<ScriptManager>>,
    throttle_manager: Option<Arc<ThrottleManager>>,
    dns_manager: Option<Arc<DnsManager>>,
    workspace_id: String,
    event_emitter: Option<BreakpointEventEmitter>,
    upstream_pool: Arc<crate::upstream_pool::UpstreamConnectionPool>,
    // H3: whether new upstream HTTPS/WSS connections verify server certs.
    verify_upstream_tls: bool,
    // H3: per-host allowlist that forces verification even when the global
    // flag is off.
    tls_verify_hosts: Arc<[String]>,
    // Upstream (chained) proxy for outbound connections, or None for direct.
    upstream_proxy: Option<Arc<crate::upstream_proxy::UpstreamProxyConfig>>,
    // Server-level connection semaphore, forwarded into the ConnectionContext
    // so the WS relay can reserve a slot for its own lifetime.
    connection_semaphore: Arc<Semaphore>,
    // Byte budget shared with the capture queue, forwarded into the context.
    capture_budget: Option<Arc<crate::capture_budget::CaptureBudget>>,
    grpc_live: crate::GrpcLiveStore,
    mut stopped: tokio::sync::watch::Receiver<()>,
) -> Result<(), ProxyError> {
    // Send 200 Connection Established. Bounded (P0-2 residual): a client that
    // stops reading must not pin this connection's permit forever.
    crate::http_io::write_pre_tunnel_bytes(
        &mut stream,
        b"HTTP/1.1 200 Connection Established\r\n\r\n",
    )
    .await
    .map_err(|message| ProxyError::IoError(std::io::Error::other(message)))?;

    // P1-7: build the acceptor with the CONNECT target as the resolver
    // fallback. IP-literal clients never send SNI, so the shared config (whose
    // resolver only sees SNI) would otherwise fail every such handshake.
    let tls_acceptor =
        tokio_rustls::TlsAcceptor::from(tls_manager.server_config_for_connect(&host));
    let tls_instant = Instant::now();
    // P1-3: bound the MITM TLS handshake. A client that completes the CONNECT
    // but then never sends the TLS ClientHello would otherwise hold this
    // future (and its connection permit) forever.
    let handshake = tokio::select! {
        biased;
        _ = stopped.changed() => return Ok(()),
        result = timeout(
            crate::timeout_for(crate::TimeoutKind::ClientHeaderRead),
            tls_acceptor.accept(stream),
        ) => result,
    };
    let tls_stream = match handshake {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => {
            match classify_client_handshake_error(&error) {
                // Most often certificate pinning, in which case nothing the
                // user can change will make it succeed and a warning per
                // connection is pure noise. Not asserted as pinning though:
                // OpenSSL-derived stacks reuse `bad_certificate` for
                // chain-validation failures, which the untrusted-root branch
                // next to this one covers when the client sends `unknown_ca`.
                ClientHandshakeRejection::CertificateRejected => {
                    tracing::debug!(
                        event = "tls_handshake_rejected_by_client",
                        host = %host,
                        port = port,
                        error = %error,
                        "client rejected our certificate (certificate pinning, or strict \
                         validation); exclude this host from SSL proxying to let a pinned \
                         client connect — if captures fail broadly, verify the root CA is \
                         installed"
                    );
                }
                // This one IS fixable: the root CA is missing or not trusted on
                // the device. Keep it prominent.
                ClientHandshakeRejection::UntrustedRoot => {
                    tracing::warn!(
                        event = "tls_handshake_untrusted_root",
                        host = %host,
                        port = port,
                        error = %error,
                        "client does not trust the AIProxy root CA; install it and enable \
                         full trust for it on the device"
                    );
                }
                ClientHandshakeRejection::Other => {
                    tracing::warn!(
                        event = "tls_handshake_failed",
                        host = %host,
                        port = port,
                        error = %error,
                        "tls_handshake_failed"
                    );
                }
            }
            let kind = match classify_client_handshake_error(&error) {
                ClientHandshakeRejection::CertificateRejected => "client_tls_rejected",
                ClientHandshakeRejection::UntrustedRoot => "client_tls_untrusted_root",
                ClientHandshakeRejection::Other => "other",
            };
            send_connect_failure_session(
                &session_sender,
                capture_budget.as_deref(),
                &host,
                port,
                client_addr,
                crate::SessionFailure::client(
                    kind,
                    format!("TLS handshake failed for {host}:{port}: {error}"),
                ),
            )
            .await;
            return Err(ProxyError::TlsError(format!(
                "TLS handshake failed for {host}:{port}: {error}"
            )));
        }
        // P1-3: the client never started (or never finished) the handshake
        // within the ceiling — a slow-loris style stall. Log at debug: like
        // certificate pinning, this is usually a scanner or a broken client,
        // not something the user can act on.
        Err(_elapsed) => {
            tracing::debug!(
                event = "tls_handshake_timed_out",
                host = %host,
                port = port,
                timeout_secs = crate::timeout_for(crate::TimeoutKind::ClientHeaderRead).as_secs(),
                "client did not complete the TLS handshake in time"
            );
            send_connect_failure_session(
                &session_sender,
                capture_budget.as_deref(),
                &host,
                port,
                client_addr,
                crate::SessionFailure::client(
                    "other",
                    format!(
                        "TLS handshake timed out after {}s for {host}:{port}",
                        crate::timeout_for(crate::TimeoutKind::ClientHeaderRead).as_secs()
                    ),
                ),
            )
            .await;
            return Err(ProxyError::TlsError(format!(
                "TLS handshake timed out after {}s for {host}:{port}",
                crate::timeout_for(crate::TimeoutKind::ClientHeaderRead).as_secs()
            )));
        }
    };
    let tls_ms = tls_instant.elapsed().as_millis();
    let tls_protocol = tls_stream
        .get_ref()
        .1
        .protocol_version()
        .map(format_tls_protocol_version);
    let tls_cipher_suite = tls_stream
        .get_ref()
        .1
        .negotiated_cipher_suite()
        .map(|suite| format_tls_cipher_suite(suite.suite()));
    let alpn_protocol = tls_stream
        .get_ref()
        .1
        .alpn_protocol()
        .map(|proto| String::from_utf8_lossy(proto).to_string());

    tracing::debug!(
        event = "tls_handshake_succeeded",
        host = %host,
        port = port,
        alpn = %alpn_protocol.as_deref().unwrap_or("(none)"),
        "tls_handshake_succeeded"
    );

    let is_h2 = alpn_protocol.as_deref() == Some("h2");

    if is_h2 {
        tracing::info!(
            host = %host,
            alpn = ?alpn_protocol,
            "HTTP/2 negotiated for MITM connection"
        );
    }

    // Build shared connection context for this MITM connection.
    let ctx = Arc::new(ConnectionContext {
        stopped: Some(stopped.clone()),
        mode: ConnectionMode::MitmHttps {
            host: host.clone(),
            port,
            tls_protocol,
            tls_cipher_suite,
            tls_ms,
            alpn_protocol,
        },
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
        workspace_id,
        event_emitter,
        upstream_pool,
        verify_upstream_tls,
        tls_verify_hosts,
        upstream_proxy,
        connection_semaphore,
    });
    let service = HttpProxyService { ctx };

    // Use hyper server to handle the decrypted HTTP traffic.
    // Wrap the TLS stream in TokioIo to bridge tokio's AsyncRead/AsyncWrite
    // to hyper's Read/Write traits.
    let io = hyper_util::rt::TokioIo::new(tls_stream);

    if is_h2 {
        // P1-3: install a Timer so hyper's keep-alive/idle machinery works on
        // this connection (h2 has no header-read timeout, but the timer keeps
        // the builder's time-based options functional).
        //
        // P1-6: actually enable that machinery — probe idle connections with
        // PING frames so a half-open tunnel is detected and closed instead of
        // pinning its connection slot until the process exits.
        let executor = hyper_util::rt::TokioExecutor::new();
        let connection = hyper::server::conn::http2::Builder::new(executor)
            .timer(hyper_util::rt::TokioTimer::new())
            .keep_alive_interval(crate::timeout_for(
                crate::TimeoutKind::Http2KeepAliveInterval,
            ))
            .keep_alive_timeout(crate::timeout_for(
                crate::TimeoutKind::Http2KeepAliveTimeout,
            ))
            .serve_connection(io, service);
        crate::server::serve_until_retired(connection, stopped, |conn| conn.graceful_shutdown())
            .await
            .map_err(|e| {
                tracing::warn!(
                    event = "h2_serve_error",
                    host = %host,
                    error = %e,
                    "h2_serve_error"
                );
                ProxyError::Other(format!(
                    "HTTP/2 server connection error for {host}:{port}: {e}"
                ))
            })?;
    } else {
        // P1-3: without an installed Timer hyper applies NO header read
        // timeout — a MITM client that connects (TLS done) but never sends
        // request headers pins the connection forever. Mirror the plain-HTTP
        // path: TokioTimer + explicit 30s header-read ceiling covering every
        // request on the kept-alive connection.
        let connection = hyper::server::conn::http1::Builder::new()
            .timer(hyper_util::rt::TokioTimer::new())
            .header_read_timeout(crate::timeout_for(crate::TimeoutKind::ClientHeaderRead))
            .serve_connection(io, service)
            .with_upgrades();
        crate::server::serve_until_retired(connection, stopped, |conn| conn.graceful_shutdown())
            .await
            .map_err(|e| {
                tracing::warn!(
                    event = "h1_serve_error",
                    host = %host,
                    error = %e,
                    "h1_serve_error"
                );
                ProxyError::Other(format!(
                    "HTTP/1.1 server connection error for {host}:{port}: {e}"
                ))
            })?;
    }

    Ok(())
}

fn format_tls_protocol_version(version: tokio_rustls::rustls::ProtocolVersion) -> String {
    match version {
        tokio_rustls::rustls::ProtocolVersion::TLSv1_2 => "TLSv1.2".to_string(),
        tokio_rustls::rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3".to_string(),
        other => format!("{other:?}"),
    }
}

fn format_tls_cipher_suite(suite: tokio_rustls::rustls::CipherSuite) -> String {
    let suite_name = format!("{suite:?}");

    suite_name
        .strip_prefix("TLS13_")
        .or_else(|| suite_name.strip_prefix("TLS12_"))
        .unwrap_or(&suite_name)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    // M4: `read_http_response_head` must accept a head containing non-UTF-8
    // bytes (legal HTTP obs-text in header values) and return the raw bytes
    // rather than erroring. Previously a strict String::from_utf8 turned any
    // such byte into a hard error that broke valid 101 WS upgrades.
    #[tokio::test]
    async fn read_response_head_accepts_non_utf8_header_bytes() {
        // A 101 with a header value containing a raw 0xE9 byte (Latin-1 'é'),
        // which is invalid UTF-8 on its own.
        let input: &[u8] = b"HTTP/1.1 101 Switching Protocols\r\n\
                             Sec-WebSocket-Protocol: chat-\xE9\r\n\
                             Upgrade: websocket\r\n\
                             \r\n";
        let (head, prefix) = read_http_response_head(&mut &input[..]).await.unwrap();

        // Raw bytes are preserved verbatim.
        assert!(head.starts_with(b"HTTP/1.1 101"));
        assert!(head.contains(&0xE9), "raw non-UTF-8 byte must be preserved");
        assert!(head.ends_with(b"\r\n\r\n"));
        assert!(prefix.is_empty(), "no body bytes in this input");
    }

    #[tokio::test]
    async fn read_response_head_returns_leftover_body_bytes() {
        let input: &[u8] = b"HTTP/1.1 101 Switching Protocols\r\n\r\nextra-body-bytes";
        let (head, prefix) = read_http_response_head(&mut &input[..]).await.unwrap();
        assert!(head.ends_with(b"\r\n\r\n"));
        assert_eq!(prefix, b"extra-body-bytes");
    }

    // -----------------------------------------------------------------------
    // P0-2: bounded, progress-aware CONNECT relay writes
    // -----------------------------------------------------------------------

    /// Peer whose read half yields `read` once and then stays pending, and
    /// whose write half never accepts a byte (the peer stopped reading).
    struct PendingWritePeer {
        read: Vec<u8>,
        read_offset: usize,
    }

    impl PendingWritePeer {
        fn with_read(read: Vec<u8>) -> Self {
            Self {
                read,
                read_offset: 0,
            }
        }

        fn silent() -> Self {
            Self {
                read: Vec::new(),
                read_offset: 0,
            }
        }
    }

    impl AsyncRead for PendingWritePeer {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let this = self.get_mut();
            if this.read_offset < this.read.len() {
                let remaining = &this.read[this.read_offset..];
                let n = remaining.len().min(buf.remaining());
                buf.put_slice(&remaining[..n]);
                this.read_offset += n;
                Poll::Ready(Ok(()))
            } else {
                // Still open, just quiet: wait forever like a stalled peer.
                Poll::Pending
            }
        }
    }

    impl AsyncWrite for PendingWritePeer {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Pending
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    /// Upstream whose read half stays pending and whose write half accepts
    /// bytes but never completes `shutdown()` (e.g. a pending close_notify /
    /// FIN with the peer no longer reading).
    struct StallingShutdownUpstream;

    impl AsyncRead for StallingShutdownUpstream {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    impl AsyncWrite for StallingShutdownUpstream {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    #[tokio::test]
    async fn idle_reset_relay_returns_when_peer_stops_reading() {
        // The client sends one chunk; the upstream peer never accepts a byte.
        // Before P0-2 the branch body sat in `write(...).await` forever while
        // the idle timer and the other direction were never polled. The relay
        // runs in its own task holding a connection-slot permit (mirroring the
        // server's per-connection permit) so we can assert both the task and
        // the permit are released.
        let idle = Duration::from_millis(100);
        let started = Instant::now();
        let semaphore = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = semaphore.clone().acquire_owned().await.unwrap();
        let relay_task = tokio::spawn(async move {
            let _permit = permit;
            idle_reset_relay(
                PendingWritePeer::with_read(b"a full chunk".to_vec()),
                PendingWritePeer::silent(),
                idle,
                None,
            )
            .await
        });
        let outcome = timeout(Duration::from_secs(2), relay_task)
            .await
            .expect("relay task must not hang when the write peer stops reading")
            .expect("relay task must not panic");
        let elapsed = started.elapsed();

        match outcome {
            RelayOutcome::IdleTimeout {
                client_to_upstream_bytes,
                upstream_to_client_bytes,
            } => {
                assert_eq!(client_to_upstream_bytes, 0);
                assert_eq!(upstream_to_client_bytes, 0);
            }
            _ => panic!("stalled write must end the relay as an idle timeout"),
        }
        assert!(
            elapsed >= idle,
            "relay returned before the write-stall window elapsed: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "stalled write must be bounded by the idle window, took {elapsed:?}"
        );
        assert_eq!(
            semaphore.available_permits(),
            1,
            "the connection-slot permit must be released once the relay task returns"
        );
    }

    #[tokio::test]
    async fn idle_reset_relay_bounds_half_close_shutdown_stall() {
        // Client EOF asks the relay to half-close the upstream writer. The
        // upstream never completes shutdown; the relay must return within the
        // idle window instead of parking in `shutdown().await`.
        let idle = Duration::from_millis(100);
        let started = Instant::now();
        let outcome = timeout(
            Duration::from_secs(2),
            idle_reset_relay(tokio::io::empty(), StallingShutdownUpstream, idle, None),
        )
        .await
        .expect("relay must not hang in a stalled half-close shutdown");
        let elapsed = started.elapsed();

        assert!(
            matches!(outcome, RelayOutcome::IdleTimeout { .. }),
            "stalled shutdown must end the relay as an idle timeout"
        );
        assert!(
            elapsed >= idle && elapsed < Duration::from_secs(1),
            "stalled shutdown must be bounded by the idle window, took {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn idle_reset_relay_keeps_slow_progressing_write_alive() {
        // H4 I1 + P0-2: a peer that drains its TCP window slowly but keeps
        // making progress for LONGER than the idle window must NOT be treated
        // as idle. Here the upstream reads 8 bytes every 25ms while the idle
        // window is 120ms: each chunk's 256-byte write takes ~800ms (6x the
        // idle window) yet every write makes progress within the window.
        //
        // The second chunk is queued as soon as the relay reads the first, so
        // an implementation that anchors the deadline at read-completion time
        // expires right after the first slow write and never forwards chunk 2.
        let idle = Duration::from_millis(120);
        const CHUNK: usize = 256;
        const TOTAL: usize = CHUNK * 2;
        let (mut client_outer, client_inner) = tokio::io::duplex(CHUNK);
        let (upstream_outer, upstream_inner) = tokio::io::duplex(16);

        // Fill the client buffer with chunk 1 before the relay starts. Once
        // the relay reads it, the feeder can enqueue chunk 2 immediately.
        client_outer.write_all(&vec![b'a'; CHUNK]).await.unwrap();
        let feeder = tokio::spawn(async move {
            // Wakes when the relay drains chunk 1 from the client buffer.
            let _ = client_outer.write_all(&vec![b'b'; CHUNK]).await;
            let _ = client_outer.shutdown().await;
            // Keep the client read half open so the relay ends via EOF/other
            // direction rather than this handle being dropped mid-test.
            sleep(Duration::from_secs(4)).await;
        });

        let received = Arc::new(AtomicUsize::new(0));
        let received_reader = Arc::clone(&received);
        let reader = tokio::spawn(async move {
            let mut upstream_outer = upstream_outer;
            let mut buf = [0u8; 8];
            let mut count = 0usize;
            while count < TOTAL {
                match upstream_outer.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        count += n;
                        received_reader.store(count, Ordering::SeqCst);
                        if count < TOTAL {
                            // Slow reader: progress every 25ms, never idle for
                            // the 120ms window, but the whole write outlasts it.
                            sleep(Duration::from_millis(25)).await;
                        }
                    }
                }
            }
            // Dropping the handle lets the relay's upstream read observe EOF.
        });

        let outcome = timeout(
            Duration::from_secs(6),
            idle_reset_relay(client_inner, upstream_inner, idle, None),
        )
        .await
        .expect("relay must not hang with a slow but progressing peer");

        let reader_finished = timeout(Duration::from_secs(2), reader).await;
        feeder.abort();

        assert!(
            reader_finished.is_ok(),
            "slow reader should finish after the relay exits"
        );
        assert!(
            matches!(outcome, RelayOutcome::Done { .. }),
            "slow but progressing writes must finish as Done, not IdleTimeout"
        );
        assert_eq!(
            received.load(Ordering::SeqCst),
            TOTAL,
            "both slowly-written chunks must reach the peer"
        );
    }
}
