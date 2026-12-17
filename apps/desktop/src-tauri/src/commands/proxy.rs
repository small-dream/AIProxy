use super::certificates::try_load_tls_manager;
use super::common::*;
use crate::system_proxy_recovery;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartProxyInput {
    pub workspace_id: String,
    pub port: Option<u16>,
    pub enable_ssl: Option<bool>,
    pub enable_http2: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopProxyInput {
    pub workspace_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestUpstreamProxyInput {
    /// The settings to test. Sent from the Settings form rather than read from
    /// the workspace, so the user can verify a configuration before saving it.
    pub settings: aiproxy_proxy_core::UpstreamProxySettings,
    /// Host to open a tunnel to. Defaults to a well-known reachable target.
    pub probe_host: Option<String>,
    pub probe_port: Option<u16>,
}

/// The built-in SSL proxying exclusions, so the Settings page can offer to
/// restore them.
///
/// Served from the backend rather than duplicated in the frontend to keep one
/// source of truth: a host added to the Rust list would otherwise silently fail
/// to appear behind the "restore recommended" button.
#[tauri::command]
pub fn default_ssl_proxying_exclusions() -> Vec<String> {
    aiproxy_proxy_core::default_ssl_proxying_exclusions().to_vec()
}

/// Verify an upstream proxy configuration by opening a real tunnel through it.
///
/// Runs against the supplied settings regardless of their `enabled` flag: the
/// point is to validate the configuration before turning it on.
#[tauri::command]
pub async fn test_upstream_proxy(
    input: TestUpstreamProxyInput,
) -> Result<aiproxy_proxy_core::UpstreamProxyProbeResult, String> {
    let (default_host, default_port) = aiproxy_proxy_core::DEFAULT_PROBE_TARGET;
    let probe_host = input
        .probe_host
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default_host)
        .to_string();
    let probe_port = input.probe_port.unwrap_or(default_port);

    // Force `enabled` so a user can test a configuration they have not switched
    // on yet — otherwise `to_runtime_config` would return None and there would
    // be nothing to probe.
    let settings = aiproxy_proxy_core::UpstreamProxySettings {
        enabled: true,
        ..input.settings
    };
    let config = settings
        .to_runtime_config()
        .ok_or_else(|| "upstream proxy settings are incomplete".to_string())?;

    tracing::info!(
        component = "desktop.commands",
        event = "test_upstream_proxy_requested",
        protocol = %config.protocol.as_str(),
        proxy_host = %config.host,
        proxy_port = config.port,
        probe_host = %probe_host,
        probe_port,
        "test_upstream_proxy_requested"
    );

    let result = aiproxy_proxy_core::probe_upstream_proxy(&config, &probe_host, probe_port).await;

    tracing::info!(
        component = "desktop.commands",
        event = "test_upstream_proxy_completed",
        success = result.success,
        elapsed_ms = result.elapsed_ms,
        error = %result.error.as_deref().unwrap_or(""),
        "test_upstream_proxy_completed"
    );

    Ok(result)
}

#[tauri::command]
pub async fn start_proxy(
    input: StartProxyInput,
    state: State<'_, Arc<AppState>>,
) -> Result<BootstrapStatus, String> {
    start_proxy_impl(input, Arc::clone(state.inner())).await
}

#[tauri::command]
pub async fn stop_proxy(
    input: StopProxyInput,
    state: State<'_, Arc<AppState>>,
) -> Result<BootstrapStatus, String> {
    stop_proxy_impl(input, Arc::clone(state.inner())).await
}

#[tauri::command]
pub async fn enable_system_proxy(
    state: State<'_, Arc<AppState>>,
) -> Result<BootstrapStatus, String> {
    enable_system_proxy_impl(Arc::clone(state.inner())).await
}

#[tauri::command]
pub async fn disable_system_proxy(
    state: State<'_, Arc<AppState>>,
) -> Result<BootstrapStatus, String> {
    disable_system_proxy_impl(Arc::clone(state.inner())).await
}

#[tauri::command]
pub async fn get_local_ip() -> Vec<String> {
    // The Windows branch of get_local_ip_addresses (types_windows.rs) spawns a
    // PowerShell subprocess and can block for hundreds of ms; offload it so the
    // command — now async — does not park an async-runtime worker. The
    // non-Windows path (getifaddrs) is cheap and behaves exactly as before.
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(get_local_ip_addresses)
            .await
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        get_local_ip_addresses()
    }
}

/// Restart the proxy server using the currently-applied status (same port,
/// ssl/http2 settings, same workspace). Used when an underlying component the
/// running proxy captured at start time must be refreshed — notably the TLS
/// manager after a root-CA rotation (Finding #1): the running proxy's
/// `ServerConfig` embeds a `DynamicCertResolver` that holds the OLD
/// `root_ca_sign_data`, so a bare AppState swap + `clear_host_cache` would let
/// it re-sign host certs with the old root. Restarting rebuilds the server
/// config from the freshly-installed `TlsManager`.
///
/// No-op (returns Ok) when the proxy is not running. Errors propagate so the
/// caller can surface a notification; on error the proxy is left stopped.
pub(crate) async fn restart_proxy_if_running(state: Arc<AppState>) -> Result<(), String> {
    restart_proxy_with_ssl_override(state, None).await
}

/// Same restart contract as [`restart_proxy_if_running`], but `ssl_override`
/// replaces the workspace's persisted `ssl_enabled` for the restart. The
/// certificate-removal flow passes `Some(false)`: the root CA files are gone,
/// so restarting with SSL on would immediately fail with ERR_CERT_NOT_FOUND
/// (see the TLS-manager resolution in `start_proxy_impl`).
pub(crate) async fn restart_proxy_with_ssl_override(
    state: Arc<AppState>,
    ssl_override: Option<bool>,
) -> Result<(), String> {
    let status = state.read_status();
    if !status.running {
        return Ok(());
    }
    let workspace_id = status
        .active_workspace_id
        .clone()
        .unwrap_or_else(|| "default".to_string());
    let input = StartProxyInput {
        workspace_id,
        port: Some(status.port),
        enable_ssl: ssl_override.or(Some(status.ssl_enabled)),
        enable_http2: Some(status.http2_enabled),
    };
    // start_proxy_impl shuts down any prior runtime before starting the new
    // one, so this is a clean rebuild with the current TlsManager.
    start_proxy_impl(input, state).await.map(|_| ())
}

pub(crate) async fn start_proxy_impl(
    input: StartProxyInput,
    state: Arc<AppState>,
) -> Result<BootstrapStatus, String> {
    // P2-17: serialize the whole lifecycle (see the field doc on
    // AppState::proxy_op_lock). This is acquired before any state is observed so
    // a concurrent stop cannot interleave with the shutdown/bind/install
    // sequence below and get lost.
    let _proxy_op_guard = state.proxy_op_lock().lock().await;

    // NOTE: do NOT snapshot `system_proxy_enabled` here. start/restart does
    // substantial async work (shutdown prior runtime, bind, start collectors)
    // before the system-proxy reapply decision; a concurrent enable/disable can
    // change the flag during that window. The reapply decision is made at the
    // very end, while holding `system_proxy_op_lock`, by re-reading the
    // authoritative current state (see the reapply block near the end).
    let port = input.port.unwrap_or(DEFAULT_PROXY_PORT);
    let enable_ssl = input.enable_ssl.unwrap_or(true);

    let http2_enabled = input.enable_http2;

    ProxyRuntimeConfig {
        port,
        ssl_enabled: enable_ssl,
        http2_enabled,
        // Pre-validation only checks the port; the real verify flag is
        // resolved from the workspace below and passed to start_proxy_server.
        verify_upstream_tls: false,
        tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
        ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
        upstream_proxy: None,
        ssl_proxying: None,
    }
    .validate()?;

    tracing::info!(
        component = "desktop.commands",
        event = "start_proxy_requested",
        workspace_id = %input.workspace_id,
        port = %port,
        ssl_enabled = %enable_ssl,
        "start_proxy_requested"
    );

    // P1-2: remember whether anything was actually running before the teardown
    // so a failed start can restore the reported state (see the guard below).
    let was_running = state.read_status().running;
    let previous_runtime_replaced = shutdown_proxy_runtime(Arc::clone(&state)).await;
    if previous_runtime_replaced {
        tracing::debug!(
            component = "desktop.commands",
            event = "previous_proxy_runtime_found",
            workspace_id = %input.workspace_id,
            "previous_proxy_runtime_found"
        );
    }

    // P1-2: from here on the previous listener is gone. If any step below fails
    // (missing root CA, port in use, invalid upstream proxy config, …) the guard
    // resets the reported state instead of leaving the UI, the Agent status file
    // and the system proxy pointing at a listener that no longer exists.
    let mut start_rollback =
        StartFailureRollback::new(Arc::clone(&state), input.workspace_id.clone());
    if was_running || previous_runtime_replaced {
        start_rollback.arm();
    }

    // Resolve TLS manager for SSL interception
    let tls_manager = if enable_ssl {
        let existing = state.read_tls_manager();
        let h2 = http2_enabled.unwrap_or(true);
        // Invalidate cached TLS manager if http2_enabled changed (ALPN config is baked in)
        let compatible = existing.as_ref().is_some_and(|m| m.http2_enabled == h2);
        if compatible {
            existing
        } else {
            // Rebuild TLS manager with current http2_enabled (ALPN config is baked in).
            // set_tls_manager atomically replaces the old one on success;
            // if loading fails, the old manager is preserved.
            match try_load_tls_manager(http2_enabled) {
                Ok(m) => {
                    state.set_tls_manager(Arc::clone(&m));
                    Some(m)
                }
                Err(_) => {
                    return Err(app_error(
                        ERR_CERT_NOT_FOUND,
                        "SSL interception requires a root certificate. Generate one on the Certificates page.",
                    ));
                }
            }
        }
    } else {
        None
    };

    let breakpoint_manager = state.read_breakpoint_manager();
    let rewrite_manager = state.read_rewrite_manager();
    let map_manager = state.read_map_manager();
    let script_manager = state.read_script_manager();
    let throttle_manager = state.read_throttle_manager();

    let event_emitter: Option<BreakpointEventEmitter> = state.read_app_handle().map(|handle| {
        Arc::new(move |event: &str, payload: serde_json::Value| {
            let _ = handle.emit(event, payload);
        }) as BreakpointEventEmitter
    });

    let dns_manager = state.read_dns_manager();

    // Load the workspace once and derive all runtime proxy configuration from
    // it. Falls back to historical defaults (off/empty) if the workspace can't
    // be loaded.
    let workspace_for_config = state.read_workspace_manager().load(&input.workspace_id);
    let (verify_upstream_tls, tls_verify_hosts, ssl_blind_hosts) = workspace_for_config
        .as_ref()
        .map(|ws| {
            let mut seen = std::collections::HashSet::new();
            let ssl_blind_hosts = ws
                .ssl_blind_hosts
                .iter()
                .map(|host| host.trim().to_string())
                .filter(|host| !host.is_empty() && seen.insert(host.clone()))
                .collect::<Vec<_>>();
            (
                ws.verify_upstream_tls,
                ws.tls_verify_hosts.clone(),
                ssl_blind_hosts,
            )
        })
        .unwrap_or_else(|| (false, Vec::new(), Vec::new()));

    // Resolve the per-workspace upstream (chained) proxy. `to_runtime_config`
    // returns None when the settings exist but are disabled, so a disabled
    // chain is indistinguishable from "never configured" at runtime.
    //
    // An invalid configuration fails the start instead of silently falling back
    // to direct egress: the user routed traffic through this proxy on purpose,
    // and quietly bypassing it would leak the traffic they meant to contain.
    let upstream_proxy = match workspace_for_config
        .as_ref()
        .and_then(|ws| ws.upstream_proxy.as_ref())
        .and_then(|settings| settings.to_runtime_config())
    {
        Some(config) => {
            config.validate().map_err(|message| {
                tracing::error!(
                    component = "desktop.commands",
                    event = "upstream_proxy_config_invalid",
                    workspace_id = %input.workspace_id,
                    error = %message,
                    "upstream_proxy_config_invalid"
                );
                message
            })?;
            tracing::info!(
                component = "desktop.commands",
                event = "upstream_proxy_configured",
                workspace_id = %input.workspace_id,
                protocol = %config.protocol.as_str(),
                proxy_host = %config.host,
                proxy_port = config.port,
                authenticated = config.username.is_some(),
                bypass_len = config.bypass.len(),
                "upstream_proxy_configured"
            );
            Some(std::sync::Arc::new(config))
        }
        None => None,
    };

    // Resolve the per-host SSL proxying policy. Only meaningful with
    // interception on, so skip it entirely when SSL is off — otherwise the log
    // would claim a policy is in effect while nothing is being decrypted.
    let ssl_proxying = if enable_ssl {
        let settings = workspace_for_config
            .as_ref()
            .and_then(|ws| ws.ssl_proxying.clone())
            .unwrap_or_default();
        let config = settings.to_runtime_config();
        tracing::info!(
            component = "desktop.commands",
            event = "ssl_proxying_configured",
            workspace_id = %input.workspace_id,
            include_enabled = config.include_enabled,
            exclude_enabled = config.exclude_enabled,
            include_len = config.include.len(),
            exclude_len = config.exclude.len(),
            // The include master switch decides the posture, not whether the
            // list happens to be empty: retained-but-disabled patterns must not
            // flip the behavior.
            mode = if config.include_enabled { "include_list" } else { "all_except_excluded" },
            "ssl_proxying_configured"
        );
        Some(std::sync::Arc::new(config))
    } else {
        None
    };

    if verify_upstream_tls || !tls_verify_hosts.is_empty() {
        tracing::info!(
            component = "desktop.commands",
            event = "upstream_tls_verification_configured",
            workspace_id = %input.workspace_id,
            verify_upstream_tls,
            allowlist_len = tls_verify_hosts.len(),
            "upstream_tls_verification_configured"
        );
    }

    let started_proxy_server = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port,
                ssl_enabled: enable_ssl,
                http2_enabled,
                verify_upstream_tls,
                tls_verify_hosts: std::sync::Arc::from(tls_verify_hosts),
                ssl_blind_hosts: std::sync::Arc::from(ssl_blind_hosts),
                upstream_proxy,
                ssl_proxying,
            },
            workspace_id: Some(input.workspace_id.clone()),
            event_emitter,
        },
        ProxyManagers {
            tls: tls_manager,
            breakpoint: Some(breakpoint_manager),
            rewrite: Some(rewrite_manager),
            map: Some(map_manager),
            script: Some(script_manager),
            throttle: Some(throttle_manager),
            dns: Some(dns_manager),
        },
    )
    .await?;

    let mut session_receiver = started_proxy_server.session_receiver;
    let mut ws_message_receiver = started_proxy_server.ws_message_receiver;
    let mut encrypted_tunnel_receiver = started_proxy_server.encrypted_tunnel_receiver;
    let state_for_collector = Arc::clone(&state);
    let state_for_ws = Arc::clone(&state);
    let collector_handle = tauri::async_runtime::spawn(async move {
        // H8: track in-flight WS insert tasks so persistence is decoupled from
        // the receive loop. Previously each insert was awaited inline, so the
        // loop could not recv() the next message until the DB insert (contending
        // for the global Connection mutex) completed. We cap the in-flight count
        // to apply backpressure (draining the oldest when full), mirroring how
        // the session branch backpressures via upsert_session_batch_async.
        const MAX_INFLIGHT_WS_INSERTS: usize = 64;
        let mut inflight_ws_inserts: Vec<tauri::async_runtime::JoinHandle<()>> = Vec::new();

        // P2-23: drain BOTH channels to completion. The old loop broke as soon
        // as EITHER receiver returned None, so once the session channel closed
        // the WS channel's already-queued frames (and vice versa) were dropped
        // on the floor during stop. Track each channel's closed state and stop
        // polling only the one that ended.
        let mut session_open = true;
        let mut ws_open = true;
        let mut encrypted_tunnels_open = true;

        loop {
            if !session_open && !ws_open && !encrypted_tunnels_open {
                break;
            }
            let session_generation = state_for_collector.session_generation();
            tokio::select! {
                session = session_receiver.recv(), if session_open => {
                    match session {
                        Some(first) => {
                            let mut batch = vec![first];
                            while batch.len() < SESSION_BATCH_SIZE {
                                match session_receiver.try_recv() {
                                    Ok(s) => batch.push(s),
                                    Err(_) => break,
                                }
                            }
                            state_for_collector
                                .upsert_session_batch_async_at_generation(batch, session_generation)
                                .await;
                        }
                        None => session_open = false,
                    }
                }
                ws_msg = ws_message_receiver.recv(), if ws_open => {
                    match ws_msg {
                        Some(msg) => {
                            let row = aiproxy_capture_store::ws_message_to_row(&msg);
                            // H8: do NOT await — spawn and track the handle so the
                            // receive loop can pull the next message immediately.
                            // The generation check shares the session lifecycle
                            // lock, so clear/delete cannot race this insert.
                            let state_for_ws_insert = Arc::clone(&state_for_ws);
                            let handle = tauri::async_runtime::spawn(async move {
                                state_for_ws_insert
                                    .insert_ws_message_at_generation(row, session_generation)
                                    .await;
                            });
                            inflight_ws_inserts.push(handle);
                            // H8: backpressure — if too many inserts are in flight,
                            // await the oldest to bound memory/task growth.
                            while inflight_ws_inserts.len() > MAX_INFLIGHT_WS_INSERTS {
                                if let Some(oldest) = inflight_ws_inserts.first_mut() {
                                    let _ = oldest.await;
                                }
                                inflight_ws_inserts.remove(0);
                            }

                            // Emit to frontend immediately (decoupled from DB persist).
                            if let Some(handle) = state_for_ws.read_app_handle() {
                                let _ = handle.emit("ws-message", serde_json::json!({
                                    "id": msg.id,
                                    "sessionId": msg.session_id,
                                    "direction": msg.direction,
                                    "timestamp": msg.timestamp,
                                    "opcode": msg.opcode,
                                    "payloadText": msg.payload_text,
                                    "payloadSize": msg.payload_size,
                                    "fin": msg.fin,
                                    "truncated": msg.truncated,
                                }));
                            }
                        }
                        None => ws_open = false,
                    }
                }
                encrypted_tunnel = encrypted_tunnel_receiver.recv(), if encrypted_tunnels_open => {
                    match encrypted_tunnel {
                        Some(update) => {
                            state_for_collector.apply_encrypted_tunnel_update(update);
                        }
                        None => encrypted_tunnels_open = false,
                    }
                }
            }
        }

        // H8: drain remaining in-flight inserts before the collector task exits.
        for handle in inflight_ws_inserts {
            let _ = handle.await;
        }
    });

    state.set_runtime(RuntimeHandles {
        collector_handle,
        proxy_server_handle: started_proxy_server.server_handle,
    });

    let status = state.start_proxy(
        started_proxy_server.bound_port,
        enable_ssl,
        http2_enabled.unwrap_or(true),
        input.workspace_id,
    );

    // System-proxy reapply. Always run this epilogue (not gated by a flag
    // snapshot taken at the top): a concurrent enable/disable can flip
    // `system_proxy_enabled` during the async start work above, in either
    // direction. Holding the op lock and re-reading the authoritative current
    // state covers every transition:
    //   - true→true: re-apply to the new `status.port` (e.g. restart on a port
    //     change, or root-CA rotation rebuild).
    //   - false→true: a concurrent enable applied the OLD (now-stale) port;
    //     re-apply to `status.port` so the OS proxy points at the live proxy.
    //   - true→false: a concurrent disable restored+cleared the snapshot; skip
    //     re-apply (do not re-enable the OS proxy the user just disabled).
    let _reapply_guard = state.system_proxy_op_lock().lock().await;
    let system_proxy_enabled = state.read_status().system_proxy_enabled;
    if system_proxy_enabled {
        // H11: apply spawns blocking platform I/O (networksetup/gsettings/
        // registry); offload so the tokio worker is not parked.
        let reapply_settings = SystemProxySettings::localhost(status.port);
        // H4: reapply failure must NOT abort an otherwise-successful start. By
        // this point the listener is bound, RuntimeHandles are registered, and
        // status is Running. Returning Err here would leave an orphaned proxy
        // the renderer cannot stop. Treat a reapply failure as a non-fatal
        // warning: log it and emit a frontend event so the UI can show a
        // banner, but return Ok(status).
        let state_for_warn = Arc::clone(&state);
        if let Err(error) = run_blocking_command("start_proxy_reapply_system_proxy", move || {
            apply_system_proxy_settings(&reapply_settings)
        })
        .await
        {
            tracing::warn!(
                component = "desktop.commands",
                event = "start_proxy_system_proxy_reapply_failed",
                error = %error,
                "system proxy reapply failed after successful proxy start; proxy is running but OS proxy may be stale"
            );
            if let Some(handle) = state_for_warn.read_app_handle() {
                let _ = handle.emit(
                    "system-proxy-warning",
                    serde_json::json!({"reason": "reapply_failed", "error": &error}),
                );
            }
        }
    } else {
        tracing::debug!(
            component = "desktop.commands",
            event = "start_proxy_system_proxy_reapply_skipped_disabled",
            "system proxy disabled; skipping reapply"
        );
    }

    tracing::info!(
        component = "desktop.commands",
        event = "start_proxy_succeeded",
        workspace_id = %status.active_workspace_id.clone().unwrap_or_default(),
        bound_port = %status.port,
        ssl_enabled = %status.ssl_enabled,
        "start_proxy_succeeded"
    );

    crate::agent_status::write_from_state(&state);
    // The runtime is installed and the status reports "running": nothing to roll
    // back on the way out (P1-2).
    start_rollback.disarm();
    Ok(status)
}

/// P1-2: resets the reported proxy state when a start/restart fails after the
/// previous listener was already stopped.
///
/// `start_proxy_impl` tears the old runtime down before it can know whether the
/// new one binds, and its failure points are spread across TLS-manager
/// resolution, upstream-proxy validation, port binding and runtime installation.
/// A plain `?` cannot express "undo the teardown", so the guard performs it on
/// drop for every early return; `disarm()` runs once a start installed its
/// runtime.
struct StartFailureRollback {
    state: Arc<AppState>,
    workspace_id: String,
    armed: bool,
}

impl StartFailureRollback {
    fn new(state: Arc<AppState>, workspace_id: String) -> Self {
        Self {
            state,
            workspace_id,
            armed: false,
        }
    }

    fn arm(&mut self) {
        self.armed = true;
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StartFailureRollback {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }

        let status = self.state.rollback_failed_start(self.workspace_id.clone());
        tracing::warn!(
            component = "desktop.commands",
            event = "start_proxy_failed_after_shutdown",
            workspace_id = %self.workspace_id,
            system_proxy_enabled = status.system_proxy_enabled,
            "start failed after the previous listener was stopped; reported state rolled back to stopped"
        );
        crate::agent_status::write_from_state(&self.state);
    }
}

pub(crate) async fn stop_proxy_impl(
    input: StopProxyInput,
    state: Arc<AppState>,
) -> Result<BootstrapStatus, String> {
    // P2-17: serialize with start_proxy_impl. A stop that observed the proxy
    // mid-start used to take no runtime, report success, and then be overwritten
    // by the start's `running = true`, leaving the UI and the listener disagreeing.
    // P0-1: enable_system_proxy_impl now takes this lock too, so the
    // `system_proxy_enabled` read and the restore below cannot run while an
    // enable is still applying the OS proxy. Without that serialization stop
    // could see `false`, shut the listener down, and the enable would then
    // point the OS at a dead port.
    let _proxy_op_guard = state.proxy_op_lock().lock().await;

    tracing::info!(
        component = "desktop.commands",
        event = "stop_proxy_requested",
        workspace_id = %input.workspace_id,
        reason = "user_request",
        "stop_proxy_requested"
    );

    if state.read_status().system_proxy_enabled {
        if let Err(error) = disable_system_proxy_impl(Arc::clone(&state)).await {
            tracing::warn!(
                component = "desktop.commands",
                event = "stop_proxy_system_proxy_restore_failed",
                workspace_id = %input.workspace_id,
                error = %error,
                "stop_proxy_system_proxy_restore_failed"
            );
            // The proxy can still be stopped safely, but leaving the OS routed
            // to it would break network access after shutdown. Keep the flag
            // true and surface the failure through the existing recovery
            // warning so both the UI and Agent control callers can report it.
            state.set_system_proxy_recovery_warning(Some(format!(
                "Capture stopped, but the original system proxy could not be restored: {error}. Turn off the system proxy manually or retry from Settings."
            )));
        }
    }

    let _ = shutdown_proxy_runtime(Arc::clone(&state)).await;

    let status = state.stop_proxy(input.workspace_id);

    tracing::info!(
        component = "desktop.commands",
        event = "stop_proxy_succeeded",
        workspace_id = %status.active_workspace_id.clone().unwrap_or_default(),
        running = %status.running,
        "stop_proxy_succeeded"
    );

    crate::agent_status::write_from_state(&state);
    Ok(status)
}

/// How long a stopping proxy may take to flush sessions it already captured
/// before its collector is force-aborted (see `shutdown_proxy_runtime`). Long
/// enough for a queued batch write, short enough that Stop stays responsive.
const COLLECTOR_DRAIN_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

pub(crate) async fn shutdown_proxy_runtime(state: Arc<AppState>) -> bool {
    shutdown_proxy_runtime_with_grace(state, COLLECTOR_DRAIN_GRACE).await
}

/// Same as [`shutdown_proxy_runtime`] with an explicit collector drain grace.
///
/// The app-exit path passes `Duration::ZERO`: session storage is cleared on the
/// next launch, so persisting the last queued captures is pointless there and a
/// lingering WebSocket must not delay quitting. Stop/restart use
/// `COLLECTOR_DRAIN_GRACE` so a burst captured just before Stop is not lost.
pub(crate) async fn shutdown_proxy_runtime_with_grace(
    state: Arc<AppState>,
    collector_grace: std::time::Duration,
) -> bool {
    let Some(runtime_handles) = state.take_runtime() else {
        return false;
    };

    state.read_breakpoint_manager().cancel_all();

    // P2-1: stop the listener BEFORE the collector. Shutting the server down
    // drops the session/WS senders owned by the accept loop, so the collector's
    // channels close, its loop exits normally and it runs the in-flight drain at
    // the end of the collector task. Aborting first — the previous order —
    // discarded every queued session and WS frame (the channels are bounded at
    // 4096) and made that drain unreachable.
    runtime_handles.proxy_server_handle.shutdown().await;

    // Connections that were already accepted hold their own sender clones and
    // can outlive the listener (a long-lived WebSocket, a hanging upstream), so
    // the channels are not guaranteed to be closed yet. Give the collector a
    // bounded grace period to persist what it already has, then abort it so Stop
    // cannot hang on a peer that never drains.
    let mut collector = runtime_handles.collector_handle;
    let collector_abort = collector.inner().abort_handle();
    if collector_grace.is_zero() {
        collector_abort.abort();
        // Wait until the task is actually gone before the caller marks
        // remaining tunnels interrupted. `abort()` only requests cancellation;
        // a concurrently polled collector could otherwise apply one last
        // snapshot and overwrite the interrupted state.
        let _ = collector.await;
    } else if tokio::time::timeout(collector_grace, &mut collector)
        .await
        .is_err()
    {
        tracing::warn!(
            component = "desktop.commands",
            event = "collector_drain_timeout",
            grace_ms = collector_grace.as_millis() as u64,
            "collector still running after the drain grace period; aborting it"
        );
        collector_abort.abort();
        // Join the cancelled task for the same reason as the zero-grace path:
        // no old-runtime tunnel update may land after the interruption pass.
        let _ = collector.await;
    }

    // The tunnel collector is gone, so no further relay update can arrive. Any
    // tunnel still marked active belongs to a connection this stop just cut
    // off; report it as interrupted with its byte counters preserved.
    state.interrupt_active_encrypted_tunnels();

    true
}

pub(crate) async fn enable_system_proxy_impl(
    state: Arc<AppState>,
) -> Result<BootstrapStatus, String> {
    // P0-1: take the lifecycle lock BEFORE the system-proxy lock, the same
    // order used by start_proxy_impl (proxy_op_lock, then the reapply epilogue's
    // system_proxy_op_lock) and stop_proxy_impl (proxy_op_lock, then
    // disable_system_proxy_impl's system_proxy_op_lock). Both guards stay held
    // until the OS proxy has been applied, the snapshot stored and the
    // `system_proxy_enabled` flag set, so a concurrent stop waits for the whole
    // enable instead of reading a stale `false` and killing the listener under
    // the newly-installed OS proxy. `disable_system_proxy_impl` intentionally
    // never takes `proxy_op_lock`, so this order cannot deadlock.
    let _proxy_op_guard = state.proxy_op_lock().lock().await;
    // M17: serialize against concurrent disable/restart so overlapping IPC
    // calls cannot interleave snapshot capture/restore and desynchronize the
    // snapshot from the actually-applied state.
    let _op_guard = state.system_proxy_op_lock().lock().await;

    let status = state.read_status();

    if !status.running {
        tracing::warn!(
            component = "desktop.commands",
            event = "enable_system_proxy_rejected",
            reason = "proxy_must_be_running_before_enabling_system_proxy",
            "enable_system_proxy_rejected"
        );
        return Err(app_error(
            ERR_PROXY_NOT_RUNNING,
            "Proxy must be running before enabling the system proxy.",
        ));
    }

    let settings = SystemProxySettings::localhost(status.port);
    let workspace_id = status.active_workspace_id.clone();
    let app_handle = state.read_app_handle();
    let already_has_snapshot = state.has_system_proxy_snapshot();

    if already_has_snapshot {
        // H11: capture/apply spawn `networksetup`/`gsettings`/registry I/O and
        // must not block the tokio worker thread.
        let settings_for_blocking = settings.clone();
        run_blocking_command("enable_system_proxy_reapply", move || {
            apply_system_proxy_settings(&settings_for_blocking)
        })
        .await?;
    } else {
        // H11: snapshot capture + persist + apply are all blocking; run them in
        // one spawn_blocking task so the ordering (persist-before-apply, see
        // system_proxy_recovery) is preserved without parking a worker thread.
        let settings_for_blocking = settings.clone();
        let app_handle_for_blocking = app_handle.clone();
        let workspace_id_for_blocking = workspace_id.clone();
        let snapshot = run_blocking_command(
            "enable_system_proxy_capture_apply",
            move || -> Result<crate::system_proxy::SystemProxySnapshot, String> {
                let snapshot = capture_system_proxy_snapshot()?;
                if let Some(handle) = &app_handle_for_blocking {
                    system_proxy_recovery::persist_pending_snapshot(
                        handle,
                        workspace_id_for_blocking.clone(),
                        &snapshot,
                    )?;
                }
                apply_system_proxy_settings_with_pre_snapshot(
                    &settings_for_blocking,
                    snapshot.clone(),
                )?;
                Ok(snapshot)
            },
        )
        .await?;
        state.store_system_proxy_snapshot(snapshot);
    }

    tracing::info!(
        component = "desktop.commands",
        event = "enable_system_proxy_succeeded",
        port = %status.port,
        endpoint = %settings.endpoint(),
        "enable_system_proxy_succeeded"
    );

    state.set_system_proxy_recovery_warning(None);

    // M9: persist the toggle to the workspace row so it survives restart. The
    // OS proxy has already been applied at this point. If the DB write fails we
    // cannot silently proceed — the in-memory status would say enabled while
    // the workspace row stays stale, recreating the exact cross-restart drift
    // M9 was meant to fix. Rather than roll back the already-applied OS proxy
    // (which is more disruptive than the drift itself), we surface a DEGRADED
    // state: the toggle is enabled in memory AND a recovery warning is set so
    // the UI can prompt the user to retry. The next successful persist or
    // restart re-syncs.
    let persist_failed = if let Some(workspace_id) = &workspace_id {
        let workspace_id = workspace_id.clone();
        let state_for_persist = Arc::clone(&state);
        let result = run_blocking_command("enable_system_proxy_persist", move || {
            let conn = state_for_persist.lock_db_for_ipc()?;
            aiproxy_db::workspaces::set_workspace_system_proxy_enabled(&conn, &workspace_id, true)
                .map_err(|e| app_error(ERR_INTERNAL, format!("persist system_proxy_enabled: {e}")))
        })
        .await;
        if let Err(error) = &result {
            tracing::warn!(
                component = "desktop.commands",
                event = "enable_system_proxy_persist_failed",
                error = %error,
                "enable_system_proxy_persist_failed: OS proxy applied but the workspace toggle was NOT persisted; UI is degraded"
            );
        }
        result.is_err()
    } else {
        false
    };

    let mut status = state.set_system_proxy_enabled(true);
    if persist_failed {
        status = state.set_system_proxy_recovery_warning(Some(
            "The system proxy was enabled, but the preference could not be saved. It may revert after restarting the app. Retry saving from Settings.".to_string(),
        ));
    }
    Ok(status)
}

pub(crate) async fn disable_system_proxy_impl(
    state: Arc<AppState>,
) -> Result<BootstrapStatus, String> {
    // M17: serialize against concurrent enable/restart (see enable_system_proxy_impl).
    // P0-1: keep this lock (only) as-is. stop_proxy_impl calls this while already
    // holding `proxy_op_lock`; taking the lifecycle lock here would invert the
    // documented order (`proxy_op_lock` -> `system_proxy_op_lock`) and deadlock.
    // A standalone disable does not need the lifecycle lock: start re-reads
    // `system_proxy_enabled` under this lock before reapplying the OS proxy.
    let _op_guard = state.system_proxy_op_lock().lock().await;

    // M9: capture the workspace id before the restore so we can persist the
    // toggle after the system-proxy restore succeeds.
    let workspace_id = state.read_status().active_workspace_id.clone();

    if let Some(snapshot) = state.take_system_proxy_snapshot() {
        // H11: restore spawns blocking subprocesses (networksetup/gsettings)
        // or synchronous registry I/O; offload so the tokio worker is not parked.
        // Keep a clone so we can put the original snapshot back on restore
        // failure (the moved copy travels into the spawn_blocking task).
        let snapshot_for_restore = snapshot.clone();
        let restore_result = run_blocking_command("disable_system_proxy_restore", move || {
            restore_system_proxy(&snapshot_for_restore)
        })
        .await;

        if let Err(error) = restore_result {
            // Put the original snapshot back so a later disable/restart can retry.
            state.store_system_proxy_snapshot(snapshot);

            tracing::error!(
                component = "desktop.commands",
                event = "disable_system_proxy_restore_failed",
                error = %error,
                "disable_system_proxy_restore_failed"
            );

            return Err(error);
        }
    }

    if let Some(app_handle) = state.read_app_handle() {
        if let Err(error) = run_blocking_command("disable_system_proxy_clear_recovery", move || {
            system_proxy_recovery::clear_pending_snapshot(&app_handle)
        })
        .await
        {
            tracing::warn!(
                component = "desktop.commands",
                event = "disable_system_proxy_recovery_clear_failed",
                error = %error,
                "disable_system_proxy_recovery_clear_failed"
            );
        }
    }

    tracing::info!(
        component = "desktop.commands",
        event = "disable_system_proxy_succeeded",
        reason = "user_request",
        "disable_system_proxy_succeeded"
    );

    // M9: persist the disabled toggle to the workspace row so it survives
    // restart. The OS proxy has already been restored at this point. If the DB
    // write fails we surface a DEGRADED state (recovery warning) rather than
    // silently leaving the workspace row stale — see enable_system_proxy_impl
    // for the full rationale.
    let persist_failed = if let Some(workspace_id) = &workspace_id {
        let workspace_id = workspace_id.clone();
        let state_for_persist = Arc::clone(&state);
        let result = run_blocking_command("disable_system_proxy_persist", move || {
            let conn = state_for_persist.lock_db_for_ipc()?;
            aiproxy_db::workspaces::set_workspace_system_proxy_enabled(&conn, &workspace_id, false)
                .map_err(|e| app_error(ERR_INTERNAL, format!("persist system_proxy_enabled: {e}")))
        })
        .await;
        if let Err(error) = &result {
            tracing::warn!(
                component = "desktop.commands",
                event = "disable_system_proxy_persist_failed",
                error = %error,
                "disable_system_proxy_persist_failed: OS proxy restored but the workspace toggle was NOT persisted; UI is degraded"
            );
        }
        result.is_err()
    } else {
        false
    };

    let mut status = state.set_system_proxy_enabled(false);
    if persist_failed {
        status = state.set_system_proxy_recovery_warning(Some(
            "The system proxy was disabled, but the preference could not be saved. It may revert after restarting the app. Retry saving from Settings.".to_string(),
        ));
    }
    Ok(status)
}

// --- Certificate command implementations ---

#[cfg(test)]
mod tests {
    use super::{
        enable_system_proxy_impl, shutdown_proxy_runtime, stop_proxy_impl, StopProxyInput,
        ERR_PROXY_NOT_RUNNING,
    };
    use crate::bootstrap::{AppState, RuntimeHandles};
    use aiproxy_db::body_store::BodyStore;
    use std::sync::{Arc, Mutex};

    fn empty_state() -> (AppState, std::path::PathBuf) {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", uuid::Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        (
            AppState::new(Arc::new(Mutex::new(conn)), body_store),
            body_store_dir,
        )
    }

    async fn start_test_proxy_server() -> aiproxy_proxy_core::StartedProxyServer {
        let managers = aiproxy_proxy_core::ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        };

        let mut last_error = String::new();
        for _ in 0..5 {
            let probe = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("ephemeral port");
            let port = probe.local_addr().expect("local addr").port();
            drop(probe);

            let config = aiproxy_proxy_core::ProxyConfig {
                runtime: aiproxy_proxy_core::ProxyRuntimeConfig {
                    port,
                    ssl_enabled: false,
                    http2_enabled: Some(false),
                    verify_upstream_tls: false,
                    tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                    ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                    upstream_proxy: None,
                    ssl_proxying: None,
                },
                workspace_id: Some("default".to_string()),
                event_emitter: None,
            };

            match aiproxy_proxy_core::start_proxy_server(config, managers.clone()).await {
                Ok(started) => return started,
                // Another process may have taken the probed port in between.
                Err(error) => last_error = error,
            }
        }

        panic!("could not start a test proxy server: {last_error}");
    }

    /// Bounded wait for another task to acquire `proxy_op_lock`. Used only to
    /// observe a lock hand-off; returns false on timeout.
    async fn wait_until_proxy_op_lock_is_held(state: &AppState) -> bool {
        for _ in 0..300 {
            if state.proxy_op_lock().try_lock().is_err() {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        false
    }

    // P0-1: enable must participate in the proxy-lifecycle lock, not just the
    // system-proxy lock. While a start/stop/enable holds `proxy_op_lock`,
    // enable must not enter its system-proxy critical section or return. A
    // non-running state keeps the test free of real OS proxy side effects: once
    // the lock is released enable fails fast with PROXY_NOT_RUNNING.
    #[test]
    fn enable_system_proxy_waits_for_proxy_op_lock() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            let proxy_guard = state.proxy_op_lock().lock().await;

            let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
            let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<()>();
            let enable_state = Arc::clone(&state);
            let enable_task = tauri::async_runtime::spawn(async move {
                let _ = started_tx.send(());
                let result = enable_system_proxy_impl(enable_state).await;
                let _ = done_tx.send(());
                result
            });
            started_rx.await.expect("enable task should start");

            // Give the task a fair chance to run while the lifecycle lock is
            // held. The old (buggy) implementation only took
            // `system_proxy_op_lock` and would finish here and return
            // PROXY_NOT_RUNNING.
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            assert!(
                done_rx.try_recv().is_err(),
                "enable_system_proxy must wait for proxy_op_lock"
            );
            assert!(
                state.system_proxy_op_lock().try_lock().is_ok(),
                "enable_system_proxy must not take system_proxy_op_lock before proxy_op_lock"
            );

            drop(proxy_guard);
            let result = enable_task.await.expect("enable task should not panic");
            let error = result.expect_err("the proxy is not running, so enable must fail");
            assert!(
                error.contains(ERR_PROXY_NOT_RUNNING),
                "unexpected error after releasing the lock: {error}"
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    // P0-1 regression: while enable is between its two locks (it holds
    // `proxy_op_lock`, waiting on `system_proxy_op_lock`), a concurrent stop
    // must block instead of reading `system_proxy_enabled == false`, shutting
    // the runtime down and returning before enable finishes. This reproduces
    // the P0-1 interleaving without touching the real OS proxy: the test holds
    // `system_proxy_op_lock` briefly and the state is not running, so enable
    // returns PROXY_NOT_RUNNING once it can proceed.
    #[test]
    fn stop_proxy_waits_for_inflight_enable() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            // Park enable after it acquired proxy_op_lock.
            let system_guard = state.system_proxy_op_lock().lock().await;

            let enable_state = Arc::clone(&state);
            let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
            let enable_task = tauri::async_runtime::spawn(async move {
                let _ = started_tx.send(());
                enable_system_proxy_impl(enable_state).await
            });
            started_rx.await.expect("enable task should start");
            assert!(
                wait_until_proxy_op_lock_is_held(&state).await,
                "enable_system_proxy must hold proxy_op_lock while waiting for system_proxy_op_lock"
            );

            // Launch stop at the vulnerable point: enable owns the lifecycle
            // lock but has not applied anything or set the flag yet.
            let (stop_started_tx, stop_started_rx) = tokio::sync::oneshot::channel::<()>();
            let (stop_done_tx, mut stop_done_rx) = tokio::sync::oneshot::channel::<()>();
            let stop_state = Arc::clone(&state);
            let stop_task = tauri::async_runtime::spawn(async move {
                let _ = stop_started_tx.send(());
                let result = stop_proxy_impl(
                    StopProxyInput {
                        workspace_id: "default".to_string(),
                    },
                    stop_state,
                )
                .await;
                let _ = stop_done_tx.send(());
                result
            });
            stop_started_rx.await.expect("stop task should start");

            // Without the P0-1 fix enable would not hold proxy_op_lock, so stop
            // would finish here and enable would afterwards point the OS proxy
            // at the already-stopped listener.
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            assert!(
                stop_done_rx.try_recv().is_err(),
                "stop_proxy must not run while enable_system_proxy holds proxy_op_lock"
            );

            // Simulate the flag an enable publishes after applying the OS proxy:
            // the stop unblocks only after enable releases the lifecycle lock,
            // and it must observe the flag and restore/clear it.
            state.set_system_proxy_enabled(true);
            drop(system_guard);

            let enable_result = enable_task.await.expect("enable task should not panic");
            assert!(enable_result
                .expect_err("enable must fail while the proxy is not running")
                .contains(ERR_PROXY_NOT_RUNNING));

            let status = stop_task
                .await
                .expect("stop task should not panic")
                .expect("stop must succeed once enable released the lifecycle lock");
            assert!(!status.running);
            assert!(
                !status.system_proxy_enabled,
                "stop must clear the system-proxy flag after waiting for enable"
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    // P2-1: stopping the proxy must let the collector exit through its
    // channel-close path — the only path that reaches the in-flight drain —
    // instead of aborting it first. Queued sessions/WS frames (up to the 4096
    // channel bound) were silently discarded on every Stop/restart before.
    #[test]
    fn stopping_the_proxy_drains_the_collector_instead_of_aborting_it() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let started = start_test_proxy_server().await;

            // Shaped like the real collector: it records "drained" only after
            // both channels close, which is exactly what the abort used to
            // prevent.
            let (drained_tx, drained_rx) = tokio::sync::oneshot::channel::<()>();
            let collector = tauri::async_runtime::spawn(async move {
                let mut session_rx = started.session_receiver;
                let mut ws_rx = started.ws_message_receiver;
                loop {
                    tokio::select! {
                        session = session_rx.recv() => {
                            if session.is_none() {
                                break;
                            }
                        }
                        message = ws_rx.recv() => {
                            if message.is_none() {
                                break;
                            }
                        }
                    }
                }
                let _ = drained_tx.send(());
            });

            let state = Arc::new(state);
            state.set_runtime(RuntimeHandles {
                collector_handle: collector,
                proxy_server_handle: started.server_handle,
            });

            assert!(shutdown_proxy_runtime(Arc::clone(&state)).await);
            assert!(
                drained_rx.await.is_ok(),
                "the collector must finish through the channel-close drain, not an abort"
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }
}
