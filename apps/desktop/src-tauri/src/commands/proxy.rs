use super::certificates::try_load_tls_manager;
use super::common::*;
use crate::system_proxy::{SystemProxyApplyFailure, SystemProxySnapshot};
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
    // Kept synchronous (P1-3 allowlist): copies a static in-memory host list.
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
/// Certificate changes hold the lifecycle lock from the first file operation
/// through this restart. Removal passes Some(false) because the CA is gone.
pub(super) async fn restart_proxy_locked(
    state: &Arc<AppState>,
    ssl_override: Option<bool>,
    guard: &tokio::sync::MutexGuard<'_, ()>,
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
        workspace_id: workspace_id.clone(),
        port: Some(status.port),
        enable_ssl: ssl_override.or(Some(status.ssl_enabled)),
        enable_http2: Some(status.http2_enabled),
    };
    // A same-port restart rebuilds the listener with the current TlsManager.
    let result = start_proxy_locked(input, Arc::clone(state), guard).await;
    if result.is_err() && status.ssl_enabled && state.read_status().running {
        // Invalid saved upstream settings can fail preflight before the old
        // listener is stopped. It must not keep signing with a retired root.
        stop_proxy_locked(state, workspace_id, "certificate_restart_failed", guard).await;
    }
    result.map(|_| ())
}

pub(crate) async fn start_proxy_impl(
    input: StartProxyInput,
    state: Arc<AppState>,
) -> Result<BootstrapStatus, String> {
    // P2-17: serialize the whole lifecycle (see the field doc on
    // AppState::proxy_op_lock). This is acquired before any state is observed so
    // a concurrent stop cannot interleave with the shutdown/bind/install
    // sequence below and get lost.
    let guard = state.proxy_op_lock().lock().await;
    start_proxy_locked(input, Arc::clone(&state), &guard).await
}

pub(crate) async fn start_proxy_locked(
    input: StartProxyInput,
    state: Arc<AppState>,
    _guard: &tokio::sync::MutexGuard<'_, ()>,
) -> Result<BootstrapStatus, String> {
    // Read the system proxy flag under system_proxy_op_lock after binding:
    // a standalone disable may restore the original settings during startup.
    let port = input.port.unwrap_or(DEFAULT_PROXY_PORT);
    let enable_ssl = input.enable_ssl.unwrap_or(true);

    let workspace_for_config = state
        .read_workspace_manager()
        .load_for_start(&input.workspace_id)
        .map_err(|error| app_error(ERR_INVALID_INPUT, error))?;
    let http2_enabled = input
        .enable_http2
        .or(Some(workspace_for_config.http2_enabled));

    ProxyRuntimeConfig {
        port,
        ssl_enabled: enable_ssl,
        http2_enabled,
        // Pre-validation only checks the port; the real verify flag is
        // resolved from the workspace below and passed to prepare_proxy_server.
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

    // Resolve TLS and validate all workspace settings before disturbing a live listener.
    let previous = state.read_status();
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
            match run_blocking_command("load_tls_manager", move || {
                try_load_tls_manager(http2_enabled)
            })
            .await
            {
                Ok(m) => Some(m),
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

    let verify_upstream_tls = workspace_for_config.verify_upstream_tls;
    let tls_verify_hosts = workspace_for_config.tls_verify_hosts;
    let mut seen = std::collections::HashSet::new();
    let ssl_blind_hosts = workspace_for_config
        .ssl_blind_hosts
        .iter()
        .map(|host| host.trim().to_string())
        .filter(|host| !host.is_empty() && seen.insert(host.clone()))
        .collect::<Vec<_>>();
    // Resolve the per-workspace upstream (chained) proxy. `to_runtime_config`
    // returns None when the settings exist but are disabled, so a disabled
    // chain is indistinguishable from "never configured" at runtime.
    //
    // An invalid configuration fails the start instead of silently falling back
    // to direct egress: the user routed traffic through this proxy on purpose,
    // and quietly bypassing it would leak the traffic they meant to contain.
    let upstream_proxy = match workspace_for_config
        .upstream_proxy
        .as_ref()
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
        let settings = workspace_for_config.ssl_proxying.unwrap_or_default();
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

    // Only a same-port restart has to release the previous socket before bind.
    let changing_port = previous.running && previous.port != port;
    let mut start_rollback = StartFailureRollback::new(
        Arc::clone(&state),
        previous
            .active_workspace_id
            .clone()
            .unwrap_or_else(|| input.workspace_id.clone()),
    );
    if !changing_port {
        if previous.running {
            start_rollback.arm();
        }
        if shutdown_proxy_runtime(Arc::clone(&state)).await {
            start_rollback.arm();
        }
    }

    let start_result = prepare_proxy_server(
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
            tls: tls_manager.clone(),
            breakpoint: Some(breakpoint_manager),
            rewrite: Some(rewrite_manager),
            map: Some(map_manager),
            script: Some(script_manager),
            throttle: Some(throttle_manager),
            dns: Some(dns_manager),
        },
    )
    .await;
    let (started_proxy_server, activate_listener) = match start_result {
        Ok(server) => server,
        Err(error) => {
            if start_rollback.armed {
                let _system_guard = state.system_proxy_op_lock().lock().await;
                if let Err(restore_error) = restore_after_listener_failure_locked(&state).await {
                    tracing::error!(
                        event = "restart_restore_failed",
                        %restore_error,
                        "Failed to restore system proxy after listener failure"
                    );
                }
            }
            return Err(error);
        }
    };

    // Keep the original listener until the OS accepts the new endpoint.
    // A platform rollback can itself fail after writing only some settings.
    let _reapply_guard = state.system_proxy_op_lock().lock().await;
    if changing_port {
        if state.read_status().system_proxy_enabled {
            let settings = SystemProxySettings::localhost(started_proxy_server.bound_port);
            let backend = PlatformEnableSystemProxyBackend {
                app_handle: state.read_app_handle(),
            };
            let switched = run_blocking_command("switch_system_proxy_port", move || {
                Ok(switch_system_proxy_port(&backend, &settings))
            })
            .await
            .unwrap_or_else(|error| {
                Err(SystemProxyApplyFailure::apply_and_rollback_failed(
                    error,
                    "could not confirm the platform rollback",
                ))
            });
            if let Err(failure) = switched {
                let mut message = format!(
                    "Could not switch the system proxy port. The previous listener is still running. {failure}"
                );
                if failure.rollback_error.is_some() {
                    // The OS may still target the replacement port. Try the
                    // original pre-enable snapshot before retiring that port.
                    match restore_after_listener_failure_locked(&state).await {
                        Ok(()) => message.push_str(" The original system settings were restored."),
                        Err(error) => {
                            message.push_str(&format!(
                                " Restoring the original settings failed ({error}). Check the system proxy settings or retry disabling the system proxy."
                            ));
                            state.set_system_proxy_recovery_warning(Some(message.clone()));
                        }
                    }
                } else if state.read_status().system_proxy_recovery_warning.is_none() {
                    state.set_system_proxy_recovery_warning(Some(message.clone()));
                }
                started_proxy_server.server_handle.shutdown().await;
                tracing::error!(
                    event = "switch_system_proxy_port_failed",
                    error = %message,
                    "Keeping previous listener after system proxy switch failed"
                );
                return Err(app_error(ERR_INTERNAL, message));
            }
        }
        start_rollback.arm();
        shutdown_proxy_runtime(Arc::clone(&state)).await;
    }
    if let Some(manager) = tls_manager {
        state.set_tls_manager(manager);
    }
    started_proxy_server.server_handle.live_grpc().enable();
    let mut session_receiver = started_proxy_server.session_receiver;
    let mut ws_message_receiver = started_proxy_server.ws_message_receiver;
    let mut encrypted_tunnel_receiver = started_proxy_server.encrypted_tunnel_receiver;
    let state_for_collector = Arc::clone(&state);
    let state_for_ws = Arc::clone(&state);
    // Keep receiving during SQLite writes, but serialize frame commits and
    // events in receive order. A full queue applies backpressure as before.
    const MAX_INFLIGHT_WS_INSERTS: usize = 64;
    let (ws_tx, mut ws_rx) = tokio::sync::mpsc::channel(MAX_INFLIGHT_WS_INSERTS);
    let receive = async move {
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
            tokio::select! {
                session = session_receiver.recv_with_epoch(), if session_open => {
                    match session {
                        Some(first) => {
                            let mut batch = vec![first];
                            while batch.len() < SESSION_BATCH_SIZE {
                                match session_receiver.try_recv_with_epoch() {
                                    Ok(s) => batch.push(s),
                                    Err(_) => break,
                                }
                            }
                            state_for_collector.upsert_captured_sessions(batch).await;
                        }
                        None => session_open = false,
                    }
                }
                ws_msg = ws_message_receiver.recv(), if ws_open => {
                    match ws_msg {
                        Some(msg) => {
                            // The proxy queues the handshake before the first frame, but
                            // select! can poll the frame channel first. Drain just the
                            // existing backlog in bounded batches until the parent exists.
                            let mut queued = session_receiver.len();
                            while queued > 0 && !state_for_collector.has_session(&msg.session_id) {
                                let batch: Vec<_> = (0..queued.min(SESSION_BATCH_SIZE))
                                    .map_while(|_| session_receiver.try_recv_with_epoch().ok())
                                    .collect();
                                if batch.is_empty() {
                                    break;
                                }
                                queued -= batch.len();
                                state_for_collector.upsert_captured_sessions(batch).await;
                            }
                            let session_generation =
                                aiproxy_proxy_core::CaptureReceiver::<ProxySessionDetail>::current_epoch();
                            let row = aiproxy_capture_store::ws_message_to_row(&msg);
                            drop(msg);
                            if ws_tx.send((row, session_generation)).await.is_err() {
                                tracing::error!(event = "ws_writer_closed", "WS writer closed");
                                ws_open = false;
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
        drop(ws_tx);
    };
    let collector_handle = tauri::async_runtime::spawn(async move {
        // Normal shutdown drains queued frames. A forced abort cancels
        // queued work, but an admitted blocking write keeps the lifecycle
        // lock through commit and notification before releasing it.
        tokio::join!(receive, async move {
            while let Some((row, generation)) = ws_rx.recv().await {
                state_for_ws
                    .insert_ws_message_at_generation(row, generation)
                    .await;
            }
        });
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

    // The two listeners share a breakpoint manager. No request on the new
    // port may reach it before the old runtime's cancel_all and collector join.
    if activate_listener.send(()).is_err() {
        start_rollback.arm();
        shutdown_proxy_runtime(Arc::clone(&state)).await;
        if let Err(error) = restore_after_listener_failure_locked(&state).await {
            tracing::error!(
                event = "activation_restore_failed",
                %error,
                "Failed to restore system proxy after listener activation failure"
            );
        }
        return Err(app_error(
            ERR_INTERNAL,
            "Proxy listener stopped before activation",
        ));
    }

    let system_proxy_enabled = state.read_status().system_proxy_enabled;
    if system_proxy_enabled && !changing_port {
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
        } else if state.has_system_proxy_snapshot() {
            state.clear_restart_warning();
        }
    } else if system_proxy_enabled && state.has_system_proxy_snapshot() {
        state.clear_restart_warning();
    }

    tracing::info!(
        component = "desktop.commands",
        event = "start_proxy_succeeded",
        workspace_id = %status.active_workspace_id.clone().unwrap_or_default(),
        bound_port = %status.port,
        ssl_enabled = %status.ssl_enabled,
        "start_proxy_succeeded"
    );

    publish_proxy_status(&state);
    // The runtime is installed and the status reports "running": nothing to roll
    // back on the way out (P1-2).
    start_rollback.disarm();
    Ok(state.read_status())
}

fn publish_proxy_status(state: &AppState) {
    // Synthetic lifecycle tests must not overwrite the desktop's status file.
    #[cfg(test)]
    if state.read_app_handle().is_none() {
        return;
    }
    crate::agent_status::write_from_state(state);
}

/// P1-2: resets the reported proxy state when a start/restart fails after the
/// previous listener was already stopped.
///
/// Same-port restarts must stop the old listener before binding. Keep a
/// synchronous fallback for errors or cancellation during that interval.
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
        publish_proxy_status(&self.state);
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
    let guard = state.proxy_op_lock().lock().await;
    Ok(stop_proxy_locked(&state, input.workspace_id, "user_request", &guard).await)
}

pub(crate) async fn stop_proxy_locked(
    state: &Arc<AppState>,
    workspace_id: String,
    reason: &'static str,
    _guard: &tokio::sync::MutexGuard<'_, ()>,
) -> BootstrapStatus {
    tracing::info!(
        component = "desktop.commands",
        event = "stop_proxy_requested",
        workspace_id = %workspace_id,
        reason,
        "stop_proxy_requested"
    );

    if state.read_status().system_proxy_enabled
        && let Err(error) = disable_system_proxy_impl(Arc::clone(state)).await
    {
        tracing::warn!(
            component = "desktop.commands",
            event = "stop_proxy_system_proxy_restore_failed",
            workspace_id = %workspace_id,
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

    let _ = shutdown_proxy_runtime(Arc::clone(state)).await;

    let status = state.stop_proxy(workspace_id);

    tracing::info!(
        component = "desktop.commands",
        event = "stop_proxy_succeeded",
        workspace_id = %status.active_workspace_id.clone().unwrap_or_default(),
        running = %status.running,
        "stop_proxy_succeeded"
    );

    publish_proxy_status(state);
    status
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

    state.release_stopped_capture_removals();

    // The tunnel collector is gone, so no further relay update can arrive. Any
    // tunnel still marked active belongs to a connection this stop just cut
    // off; report it as interrupted with its byte counters preserved.
    state.interrupt_active_encrypted_tunnels();

    true
}

/// Backend seam for the enable-system-proxy orchestration. Production wires the
/// real platform snapshot/apply/restore calls and the pending recovery file;
/// tests inject failures without touching the host's system proxy settings.
trait EnableSystemProxyBackend {
    fn capture_snapshot(&self) -> Result<SystemProxySnapshot, String>;
    fn persist_pending_snapshot(
        &self,
        workspace_id: Option<&str>,
        snapshot: &SystemProxySnapshot,
    ) -> Result<(), String>;
    fn apply_settings(
        &self,
        settings: &SystemProxySettings,
        snapshot: &SystemProxySnapshot,
    ) -> Result<(), SystemProxyApplyFailure>;
    fn restore_snapshot(&self, snapshot: &SystemProxySnapshot) -> Result<(), String>;
    fn clear_pending_snapshot(&self) -> Result<(), String>;
}

struct PlatformEnableSystemProxyBackend {
    app_handle: Option<tauri::AppHandle>,
}

impl EnableSystemProxyBackend for PlatformEnableSystemProxyBackend {
    fn capture_snapshot(&self) -> Result<SystemProxySnapshot, String> {
        capture_system_proxy_snapshot()
    }

    fn persist_pending_snapshot(
        &self,
        workspace_id: Option<&str>,
        snapshot: &SystemProxySnapshot,
    ) -> Result<(), String> {
        match &self.app_handle {
            Some(handle) => system_proxy_recovery::persist_pending_snapshot(
                handle,
                workspace_id.map(str::to_string),
                snapshot,
            ),
            // Non-Tauri callers/tests have no app-data directory; there is no
            // recovery file to write, and no OS proxy change is hidden.
            None => Ok(()),
        }
    }

    fn apply_settings(
        &self,
        settings: &SystemProxySettings,
        snapshot: &SystemProxySnapshot,
    ) -> Result<(), SystemProxyApplyFailure> {
        apply_system_proxy_settings_with_pre_snapshot(settings, snapshot.clone())
    }

    fn restore_snapshot(&self, snapshot: &SystemProxySnapshot) -> Result<(), String> {
        restore_system_proxy(snapshot)
    }

    fn clear_pending_snapshot(&self) -> Result<(), String> {
        match &self.app_handle {
            Some(handle) => system_proxy_recovery::clear_pending_snapshot(handle),
            None => Ok(()),
        }
    }
}

/// Snapshot the current endpoint for this switch only. The original settings
/// saved when the user enabled the proxy must survive failed port changes.
fn switch_system_proxy_port(
    backend: &impl EnableSystemProxyBackend,
    settings: &SystemProxySettings,
) -> Result<(), SystemProxyApplyFailure> {
    let previous = backend
        .capture_snapshot()
        .map_err(SystemProxyApplyFailure::apply_failed)?;
    match backend.apply_settings(settings, &previous) {
        Err(failure) if failure.rollback_error.is_some() => {
            match backend.restore_snapshot(&previous) {
                Ok(()) => {
                    tracing::warn!(
                        event = "switch_system_proxy_rollback_retried",
                        error = %failure,
                        "Restored the previous proxy endpoint on retry"
                    );
                    Err(SystemProxyApplyFailure::apply_failed(failure.apply_error))
                }
                Err(error) => Err(SystemProxyApplyFailure::apply_and_rollback_failed(
                    failure.to_string(),
                    format!("restoring the previous endpoint failed again: {error}"),
                )),
            }
        }
        result => result,
    }
}

#[derive(Debug)]
enum EnableSystemProxyAttemptOutcome {
    /// Capture, persist and apply all succeeded. The pending snapshot MUST stay
    /// on disk until disable/exit restores it.
    Applied(SystemProxySnapshot),
    /// Capture or recovery-file persist failed before the OS was touched.
    Aborted { error: String },
    /// Apply failed, the original OS settings were restored, and the pending
    /// snapshot was cleared so the next launch cannot overwrite later changes.
    RolledBack { error: String },
    /// Apply failed and was rolled back, but the pending snapshot could not be
    /// removed. The caller must surface an explicit recovery warning.
    RolledBackPendingClearFailed { error: String, clear_error: String },
    /// Apply failed AND restoring the original settings failed. The recovery
    /// snapshot is kept (and stored in memory) so shutdown/disable/next launch
    /// can retry; the caller must surface the warning and enabled state.
    RecoveryRequired {
        error: String,
        snapshot: SystemProxySnapshot,
    },
}

fn finish_rolled_back<B: EnableSystemProxyBackend>(
    backend: &B,
    error: String,
) -> EnableSystemProxyAttemptOutcome {
    match backend.clear_pending_snapshot() {
        Ok(()) => EnableSystemProxyAttemptOutcome::RolledBack { error },
        Err(clear_error) => {
            tracing::error!(
                component = "desktop.commands",
                event = "enable_system_proxy_clear_recovery_failed",
                error = %clear_error,
                "pending recovery snapshot could not be cleared after a successful rollback"
            );
            EnableSystemProxyAttemptOutcome::RolledBackPendingClearFailed { error, clear_error }
        }
    }
}

/// Shared warning for "OS proxy was restored successfully, but the pending
/// recovery snapshot could not be removed/invalidated". The stale file is only
/// a risk if the user changes the system proxy before the next launch, so the
/// message tells them to verify/confirm the settings before restarting.
fn pending_recovery_clear_warning(clear_error: &str) -> String {
    format!(
        "The original system proxy settings were restored, but the pending recovery snapshot could not be cleared ({clear_error}). Before restarting, confirm the system proxy settings are correct; otherwise AIProxy may try to restore the stale snapshot on the next launch."
    )
}

/// Capture -> persist pending snapshot -> apply, with failure-safe rollback.
///
/// Invariants:
/// * A capture/persist failure never calls apply (so no OS change to undo).
/// * If apply fails and the platform rollback succeeded, the pending snapshot
///   is cleared: leaving it would let the next startup overwrite a proxy the
///   user configured afterwards.
/// * If the platform rollback failed, retry restore once. If the retry also
///   fails, return `RecoveryRequired` with the snapshot so the caller stores it
///   in memory and leaves the pending file intact for a later retry.
fn enable_system_proxy_attempt<B: EnableSystemProxyBackend>(
    backend: &B,
    settings: &SystemProxySettings,
    workspace_id: Option<&str>,
) -> EnableSystemProxyAttemptOutcome {
    let snapshot = match backend.capture_snapshot() {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tracing::warn!(
                component = "desktop.commands",
                event = "enable_system_proxy_capture_failed",
                error = %error,
                "enable_system_proxy_capture_failed: OS proxy settings were not changed"
            );
            return EnableSystemProxyAttemptOutcome::Aborted { error };
        }
    };

    if let Err(error) = backend.persist_pending_snapshot(workspace_id, &snapshot) {
        tracing::error!(
            component = "desktop.commands",
            event = "enable_system_proxy_persist_recovery_failed",
            error = %error,
            "enable_system_proxy_persist_recovery_failed: apply skipped because the recovery snapshot could not be written"
        );
        return EnableSystemProxyAttemptOutcome::Aborted { error };
    }

    match backend.apply_settings(settings, &snapshot) {
        Ok(()) => EnableSystemProxyAttemptOutcome::Applied(snapshot),
        Err(failure) => {
            let apply_error = failure.apply_error;
            if let Some(first_rollback_error) = failure.rollback_error {
                // The platform already tried to restore; give the rollback one
                // more attempt to ride out a transient command/registry failure.
                // Only a successful restore allows the pending file to be
                // cleared — otherwise next startup keeps the recoverable state.
                match backend.restore_snapshot(&snapshot) {
                    Ok(()) => {
                        tracing::warn!(
                            component = "desktop.commands",
                            event = "enable_system_proxy_rollback_retry_succeeded",
                            first_rollback_error = %first_rollback_error,
                            "initial rollback failed but a retry restored the original system proxy settings"
                        );
                        let error = format!(
                            "{apply_error}; rollback initially failed ({first_rollback_error}) but a retry restored the original settings"
                        );
                        finish_rolled_back(backend, error)
                    }
                    Err(retry_rollback_error) => {
                        let error = format!(
                            "{apply_error}; rollback failed: {first_rollback_error}; rollback retry also failed: {retry_rollback_error}"
                        );
                        tracing::error!(
                            component = "desktop.commands",
                            event = "enable_system_proxy_rollback_failed",
                            error = %error,
                            "enable_system_proxy_rollback_failed: keeping recovery snapshot for retry on shutdown/disable/next launch"
                        );
                        EnableSystemProxyAttemptOutcome::RecoveryRequired { error, snapshot }
                    }
                }
            } else {
                finish_rolled_back(backend, apply_error)
            }
        }
    }
}

fn apply_enable_attempt_outcome(
    state: &AppState,
    outcome: EnableSystemProxyAttemptOutcome,
) -> Result<(), String> {
    match outcome {
        EnableSystemProxyAttemptOutcome::Applied(snapshot) => {
            state.store_system_proxy_snapshot(snapshot);
            Ok(())
        }
        EnableSystemProxyAttemptOutcome::Aborted { error }
        | EnableSystemProxyAttemptOutcome::RolledBack { error } => Err(error),
        EnableSystemProxyAttemptOutcome::RolledBackPendingClearFailed { error, clear_error } => {
            let warning = pending_recovery_clear_warning(&clear_error);
            state.set_system_proxy_recovery_warning(Some(warning));
            Err(format!(
                "{error}; original settings were restored but the pending recovery snapshot could not be cleared: {clear_error}"
            ))
        }
        EnableSystemProxyAttemptOutcome::RecoveryRequired { error, snapshot } => {
            state.store_system_proxy_snapshot(snapshot);
            // The OS may still point at AIProxy (or be half-applied): report
            // enabled so disable/stop/exit will retry the restore and the UI can
            // surface the warning. The pending file is intentionally kept.
            state.set_system_proxy_enabled(true);
            let warning = format!(
                "The system proxy could not be fully applied or restored ({error}). The original settings were saved and will be retried on the next launch or when the system proxy is turned off. If network access is broken, turn off the system proxy in Settings or restore it manually."
            );
            state.set_system_proxy_recovery_warning(Some(warning));
            Err(error)
        }
    }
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
        // P1-1: failures are reported as a structured outcome so the pending
        // snapshot can be cleared after a successful rollback (or explicitly
        // kept + surfaced when rollback failed).
        let settings_for_blocking = settings.clone();
        let workspace_id_for_blocking = workspace_id.clone();
        let backend = PlatformEnableSystemProxyBackend {
            app_handle: app_handle.clone(),
        };
        let outcome: EnableSystemProxyAttemptOutcome =
            run_blocking_command("enable_system_proxy_capture_apply", move || {
                Ok(enable_system_proxy_attempt(
                    &backend,
                    &settings_for_blocking,
                    workspace_id_for_blocking.as_deref(),
                ))
            })
            .await?;
        apply_enable_attempt_outcome(&state, outcome)?;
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
            persist_proxy_preference(&state_for_persist, &conn, &workspace_id, true)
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

fn persist_proxy_preference(
    state: &AppState,
    conn: &aiproxy_db::rusqlite::Connection,
    id: &str,
    enabled: bool,
) -> Result<(), String> {
    aiproxy_db::workspaces::set_workspace_system_proxy_enabled(conn, id, enabled)
        .map_err(|e| app_error(ERR_INTERNAL, format!("persist system_proxy_enabled: {e}")))?;
    state
        .read_workspace_manager()
        .set_system_proxy_enabled(id, enabled)
        .map_err(|e| app_error(ERR_INTERNAL, e))
}

fn build_disable_warning(
    persist_failed: bool,
    pending_clear_error: Option<&str>,
) -> Option<String> {
    let mut parts = Vec::new();
    if persist_failed {
        parts.push(
            "The system proxy was disabled, but the preference could not be saved. It may revert after restarting the app. Retry saving from Settings."
                .to_string(),
        );
    }
    if let Some(clear_error) = pending_clear_error {
        parts.push(pending_recovery_clear_warning(clear_error));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

/// Apply the final disabled state and any degraded-mode warnings.
///
/// `set_system_proxy_enabled(false)` clears an older recovery warning, so the
/// pending-clear warning MUST be applied afterwards; otherwise a restored OS
/// proxy whose stale pending file could not be cleared would silently look
/// healthy and could overwrite later user changes on the next launch.
fn finalize_disable_status(
    state: &AppState,
    persist_failed: bool,
    pending_clear_error: Option<&str>,
) -> BootstrapStatus {
    let mut status = state.set_system_proxy_enabled(false);
    if let Some(warning) = build_disable_warning(persist_failed, pending_clear_error) {
        status = state.set_system_proxy_recovery_warning(Some(warning));
    }
    status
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
    disable_system_proxy_locked(&state).await
}

/// The caller holds system_proxy_op_lock through the snapshot check and
/// restore. A concurrent disable can temporarily take the snapshot out of state.
async fn restore_after_listener_failure_locked(state: &Arc<AppState>) -> Result<(), String> {
    if !state.read_status().system_proxy_enabled {
        return Ok(());
    }
    if !state.has_system_proxy_snapshot() {
        // No evidence of restoration. Keep the flag, warning and recovery file.
        return Err("The original system proxy snapshot is unavailable.".to_string());
    }
    disable_system_proxy_locked(state).await.map(|_| ())
}

async fn disable_system_proxy_locked(state: &Arc<AppState>) -> Result<BootstrapStatus, String> {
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

    let mut pending_clear_error: Option<String> = None;
    if let Some(app_handle) = state.read_app_handle()
        && let Err(error) = run_blocking_command("disable_system_proxy_clear_recovery", move || {
            system_proxy_recovery::clear_pending_snapshot(&app_handle)
        })
        .await
    {
        tracing::error!(
            component = "desktop.commands",
            event = "disable_system_proxy_recovery_clear_failed",
            error = %error,
            "disable_system_proxy_recovery_clear_failed: OS proxy restored but the pending recovery snapshot could not be cleared"
        );
        pending_clear_error = Some(error);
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
        let state_for_persist = Arc::clone(state);
        let result = run_blocking_command("disable_system_proxy_persist", move || {
            let conn = state_for_persist.lock_db_for_ipc()?;
            persist_proxy_preference(&state_for_persist, &conn, &workspace_id, false)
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

    let status = finalize_disable_status(state, persist_failed, pending_clear_error.as_deref());
    Ok(status)
}

/// Maximum time exit cleanup waits for each lifecycle lock. A hung platform
/// command in an in-flight enable/stop must not block app exit forever; after
/// this bound we log an error and continue a best-effort restore without
/// waiting for any further lock.
const SHUTDOWN_LIFECYCLE_LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShutdownSystemProxyOutcome {
    /// No in-memory snapshot and the system proxy was not marked enabled.
    NotNeeded,
    /// The original system proxy settings were restored and the pending
    /// recovery file was cleared/invalidated.
    Restored,
    /// The OS proxy was restored, but the pending recovery file could not be
    /// cleared/invalidated. A recovery warning was set on the state; the caller
    /// should surface it/log it (the process may be exiting).
    RestoredPendingClearFailed,
    /// Restoring failed; the snapshot was put back so the pending recovery file
    /// and in-memory state stay consistent for the next launch/disable retry.
    RestoreFailed,
    /// The OS proxy was restored, but the exit cleanup could not acquire
    /// `proxy_op_lock` within its bounded wait, so an in-flight enable may
    /// still apply OS settings after this cleanup returns. The pending
    /// recovery file was deliberately RETAINED: if the late apply wins, the
    /// next launch's startup restore is the only path back to the user's
    /// original settings.
    RestoredPendingRetained,
    /// The status claimed the system proxy was enabled but no snapshot remained.
    SnapshotMissing,
}

/// Proxy teardown + system-proxy restore for the app-exit path.
///
/// P1-1/0-A: this used to bypass the lifecycle locks entirely, so an in-flight
/// enable/start/stop could interleave with the exit cleanup. It now acquires
/// `proxy_op_lock` -> `system_proxy_op_lock` (the same order as
/// enable/start/stop) and calls only lock-free internals while holding them:
/// `shutdown_proxy_runtime_with_grace`, `state.stop_proxy`, the injected restore
/// callback and the state snapshot accessors. Do NOT call `stop_proxy_impl` or
/// `disable_system_proxy_impl` from here: both would re-acquire a lock already
/// held and deadlock.
///
/// `restore` and `clear_pending` are parameters so tests can assert the
/// lock/state transitions without touching the host's system proxy settings or
/// app-data files; production passes `restore_system_proxy` and the pending
/// recovery-file cleanup.
///
/// Lock waits are bounded by [`SHUTDOWN_LIFECYCLE_LOCK_TIMEOUT`]: a hung
/// platform command in an in-flight enable/stop must not block app exit
/// forever. On timeout an error is logged and the remaining cleanup runs as a
/// best-effort pass without taking any further lock (never in reverse order).
pub(crate) async fn run_proxy_shutdown_cleanup<F, C>(
    state: Arc<AppState>,
    workspace_id: String,
    restore: F,
    clear_pending: C,
) -> ShutdownSystemProxyOutcome
where
    F: FnOnce(&SystemProxySnapshot) -> Result<(), String>,
    C: FnOnce() -> Result<(), String>,
{
    run_proxy_shutdown_cleanup_with_timeout(
        state,
        workspace_id,
        restore,
        clear_pending,
        SHUTDOWN_LIFECYCLE_LOCK_TIMEOUT,
    )
    .await
}

/// Each lifecycle lock is waited on independently: at most
/// `2 * lock_wait_timeout` when both are held by a stuck operation. If the
/// first lock times out, we do not attempt to acquire `system_proxy_op_lock`
/// on its own (that would be a reverse-order grab and could block behind an
/// in-flight enable waiting for the system lock); we simply continue the exit
/// cleanup unlocked, which is the only way to exit when an operation is hung.
async fn run_proxy_shutdown_cleanup_with_timeout<F, C>(
    state: Arc<AppState>,
    workspace_id: String,
    restore: F,
    clear_pending: C,
    lock_wait_timeout: std::time::Duration,
) -> ShutdownSystemProxyOutcome
where
    F: FnOnce(&SystemProxySnapshot) -> Result<(), String>,
    C: FnOnce() -> Result<(), String>,
{
    let lifecycle_guards = match tokio::time::timeout(
        lock_wait_timeout,
        state.proxy_op_lock().lock(),
    )
    .await
    {
        Ok(proxy_op_guard) => {
            match tokio::time::timeout(lock_wait_timeout, state.system_proxy_op_lock().lock()).await
            {
                Ok(system_proxy_op_guard) => Some((proxy_op_guard, Some(system_proxy_op_guard))),
                Err(_) => {
                    tracing::error!(
                        component = "desktop.app",
                        event = "shutdown_lifecycle_lock_timeout",
                        lock = "system_proxy_op_lock",
                        timeout_ms = lock_wait_timeout.as_millis() as u64,
                        "timed out waiting for system_proxy_op_lock during exit cleanup; continuing best-effort cleanup while holding proxy_op_lock"
                    );
                    Some((proxy_op_guard, None))
                }
            }
        }
        Err(_) => {
            tracing::error!(
                component = "desktop.app",
                event = "shutdown_lifecycle_lock_timeout",
                lock = "proxy_op_lock",
                timeout_ms = lock_wait_timeout.as_millis() as u64,
                "timed out waiting for proxy_op_lock during exit cleanup; continuing best-effort cleanup without lifecycle locks"
            );
            None
        }
    };
    // Holding `proxy_op_lock` proves no enable is executing (enable holds it
    // across its whole apply). Without it, a hung in-flight enable may apply
    // OS settings AFTER this cleanup restores them — see the retained-pending
    // branch below.
    let holds_proxy_op_lock = lifecycle_guards.is_some();
    // Keep the guards alive for the whole cleanup. They are dropped when this
    // function returns, including on the timeout/best-effort paths.
    let _lifecycle_guards = lifecycle_guards;

    // An in-flight start/stop may have changed the active workspace while this
    // cleanup waited for the locks; report the authoritative value.
    let workspace_id = state
        .read_status()
        .active_workspace_id
        .unwrap_or(workspace_id);

    // P2-1: no drain grace on exit — session storage is cleared on the next
    // launch, and a lingering WebSocket must not delay quitting.
    let runtime_stopped =
        shutdown_proxy_runtime_with_grace(Arc::clone(&state), std::time::Duration::ZERO).await;
    if runtime_stopped {
        let _ = state.stop_proxy(workspace_id.clone());
        tracing::info!(
            component = "desktop.app",
            event = "shutdown_proxy_runtime_stopped",
            workspace_id = %workspace_id,
            "shutdown_proxy_runtime_stopped"
        );
    }

    if let Some(snapshot) = state.take_system_proxy_snapshot() {
        match restore(&snapshot) {
            Ok(()) => {
                let _ = state.set_system_proxy_enabled(false);
                tracing::info!(
                    component = "desktop.app",
                    event = "shutdown_system_proxy_restored",
                    workspace_id = %workspace_id,
                    "shutdown_system_proxy_restored"
                );
                if !holds_proxy_op_lock {
                    // The exit cleanup could not acquire `proxy_op_lock`, so an
                    // in-flight enable may still be mid-apply; if its platform
                    // command lands after this restore, the OS proxy points at
                    // a port this process is about to close. Keep the pending
                    // recovery file so the next launch's startup restore can
                    // recover; restoring it again is idempotent when no late
                    // apply happened.
                    tracing::warn!(
                        component = "desktop.app",
                        event = "shutdown_pending_recovery_retained",
                        reason = "proxy_op_lock wait timed out; an in-flight \
                                  enable may still apply OS settings",
                        "shutdown_pending_recovery_retained: OS proxy restored but the pending recovery file was kept because a lifecycle lock timed out"
                    );
                    return ShutdownSystemProxyOutcome::RestoredPendingRetained;
                }
                match clear_pending() {
                    Ok(()) => ShutdownSystemProxyOutcome::Restored,
                    Err(clear_error) => {
                        // `set_system_proxy_enabled(false)` cleared any older
                        // warning, so install the clear-failure warning AFTER
                        // it. Otherwise the stale pending file could restore
                        // old settings over the user's later changes silently.
                        let warning = pending_recovery_clear_warning(&clear_error);
                        state.set_system_proxy_recovery_warning(Some(warning));
                        tracing::error!(
                            component = "desktop.app",
                            event = "shutdown_system_proxy_recovery_clear_failed",
                            error = %clear_error,
                            "shutdown_system_proxy_recovery_clear_failed: OS proxy restored but the pending recovery snapshot could not be cleared"
                        );
                        ShutdownSystemProxyOutcome::RestoredPendingClearFailed
                    }
                }
            }
            Err(error) => {
                state.store_system_proxy_snapshot(snapshot);
                tracing::error!(
                    component = "desktop.app",
                    event = "shutdown_system_proxy_restore_failed",
                    error = %error,
                    "shutdown_system_proxy_restore_failed"
                );
                ShutdownSystemProxyOutcome::RestoreFailed
            }
        }
    } else if state.read_status().system_proxy_enabled {
        let _ = state.set_system_proxy_enabled(false);
        tracing::warn!(
            component = "desktop.app",
            event = "shutdown_system_proxy_snapshot_missing",
            reason = "system proxy was enabled but no snapshot remained for restore",
            "shutdown_system_proxy_snapshot_missing"
        );
        ShutdownSystemProxyOutcome::SnapshotMissing
    } else {
        ShutdownSystemProxyOutcome::NotNeeded
    }
}

// --- Certificate command implementations ---

#[cfg(test)]
mod tests {
    use super::{
        apply_enable_attempt_outcome, enable_system_proxy_attempt, enable_system_proxy_impl,
        finalize_disable_status, pending_recovery_clear_warning, persist_proxy_preference,
        restart_proxy_locked, restore_after_listener_failure_locked, run_proxy_shutdown_cleanup,
        run_proxy_shutdown_cleanup_with_timeout, shutdown_proxy_runtime, start_proxy_impl,
        stop_proxy_impl, switch_system_proxy_port, EnableSystemProxyAttemptOutcome,
        EnableSystemProxyBackend, ShutdownSystemProxyOutcome, StartProxyInput, StopProxyInput,
        ERR_PROXY_NOT_RUNNING,
    };
    use crate::bootstrap::{AppState, RuntimeHandles};
    use crate::system_proxy::{SystemProxyApplyFailure, SystemProxySettings, SystemProxySnapshot};
    use aiproxy_db::body_store::BodyStore;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    // Minimal platform-valid snapshot payloads; tests only pass these to
    // injected fake backends/restore closures, never to the real OS backend.
    #[cfg(target_os = "windows")]
    fn test_system_proxy_snapshot() -> SystemProxySnapshot {
        serde_json::from_str(
            r#"{"auto_config_url":null,"auto_detect":null,"proxy_enable":0,"proxy_override":null,"proxy_server":null}"#,
        )
        .expect("valid Windows snapshot fixture")
    }
    #[cfg(target_os = "linux")]
    fn test_system_proxy_snapshot() -> SystemProxySnapshot {
        serde_json::from_str(r#"{"desktop":"Kde","gnome":null,"kde":null}"#)
            .expect("valid Linux snapshot fixture")
    }
    #[cfg(target_os = "macos")]
    fn test_system_proxy_snapshot() -> SystemProxySnapshot {
        serde_json::from_str(r#"{"services":[]}"#).expect("valid macOS snapshot fixture")
    }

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

    #[test]
    fn certificate_removal_restarts_http_only_under_the_existing_lifecycle_lock() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            let original = start_test_proxy_server().await;
            let port = original.bound_port;
            state.set_runtime(RuntimeHandles {
                collector_handle: tauri::async_runtime::spawn(async {}),
                proxy_server_handle: original.server_handle,
            });
            state.start_proxy(port, true, false, "default".to_string());
            let guard = state.proxy_op_lock().lock().await;

            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                restart_proxy_locked(&state, Some(false), &guard),
            )
            .await
            .expect("restart must not reacquire the lifecycle lock")
            .expect("HTTP-only restart");

            let status = state.read_status();
            assert!(status.running);
            assert!(!status.ssl_enabled);
            assert!(!status.http2_enabled);
            assert_eq!(status.port, port);
            drop(guard);
            assert!(shutdown_proxy_runtime(state).await);
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn failed_certificate_restart_does_not_keep_the_retired_tls_listener() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            let original = start_test_proxy_server().await;
            state.start_proxy(original.bound_port, true, false, "default".to_string());
            state.set_runtime(RuntimeHandles {
                collector_handle: tauri::async_runtime::spawn(async {}),
                proxy_server_handle: original.server_handle,
            });
            let manager = state.read_workspace_manager();
            let mut saved = manager.load("default").unwrap();
            saved.upstream_proxy = Some(aiproxy_proxy_core::UpstreamProxySettings {
                enabled: true,
                port: 0,
                ..Default::default()
            });
            manager.restore(&saved).unwrap();
            let guard = state.proxy_op_lock().lock().await;

            let result = restart_proxy_locked(&state, Some(false), &guard).await;

            assert!(result.unwrap_err().contains("upstream proxy port"));
            assert!(!state.read_status().running);
            assert!(state.take_runtime().is_none());
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn certificate_change_does_not_restart_a_stopped_proxy() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            state.start_proxy(8888, false, false, "default".to_string());
            state.stop_proxy("default".to_string());
            let guard = state.proxy_op_lock().lock().await;

            restart_proxy_locked(&state, None, &guard).await.unwrap();

            assert!(!state.read_status().running);
            assert!(state.take_runtime().is_none());
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn occupied_replacement_port_leaves_the_original_listener_running() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            let original = start_test_proxy_server().await;
            let previous_port = original.bound_port;
            state.set_runtime(RuntimeHandles {
                collector_handle: tauri::async_runtime::spawn(async {}),
                proxy_server_handle: original.server_handle,
            });
            state.start_proxy(previous_port, false, false, "default".to_string());
            let occupied = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
            let replacement = StartProxyInput {
                workspace_id: "default".to_string(),
                port: Some(occupied.local_addr().unwrap().port()),
                enable_ssl: Some(false),
                enable_http2: Some(false),
            };

            let result = start_proxy_impl(replacement, Arc::clone(&state)).await;

            assert!(result.is_err());
            assert!(state.read_status().running);
            assert_eq!(state.read_status().port, previous_port);
            let client = tokio::net::TcpStream::connect(("127.0.0.1", previous_port))
                .await
                .expect("the previous proxy must still accept connections");
            drop(client);
            assert!(shutdown_proxy_runtime(state).await);
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn restart_recovery_without_a_snapshot_keeps_the_warning_and_enabled_flag() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            let _guard = state.system_proxy_op_lock().lock().await;
            state.set_system_proxy_enabled(true);
            state.set_system_proxy_recovery_warning(Some("recovery required".to_string()));

            let restored = restore_after_listener_failure_locked(&state).await;

            assert!(restored.is_err());
            let status = state.read_status();
            assert!(status.system_proxy_enabled);
            assert_eq!(
                status.system_proxy_recovery_warning.as_deref(),
                Some("recovery required")
            );
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn persisted_system_proxy_toggle_updates_only_the_matching_workspace() {
        let (state, body_store_dir) = empty_state();
        let manager = state.read_workspace_manager();
        let target = manager.create("Target".to_string(), 8123, false, false);
        let other = manager.create("Other".to_string(), 8124, true, true);
        let conn = state.lock_db_for_ipc().unwrap();
        for workspace in [&target, &other] {
            conn.execute(
                "INSERT INTO workspaces (id, name, proxy_port, ssl_enabled, system_proxy_enabled,
                 storage_path, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 0, '', ?5, ?6)",
                aiproxy_db::rusqlite::params![
                    workspace.id,
                    workspace.name,
                    workspace.proxy_port,
                    workspace.ssl_enabled,
                    workspace.created_at,
                    workspace.updated_at,
                ],
            )
            .unwrap();
        }

        for enabled in [true, false] {
            persist_proxy_preference(&state, &conn, &target.id, enabled).unwrap();

            for (id, expected) in [(&target.id, enabled), (&other.id, false)] {
                let stored = aiproxy_db::workspaces::load_workspace(&conn, id)
                    .unwrap()
                    .unwrap();
                assert_eq!(stored.system_proxy_enabled, expected);
                assert_eq!(manager.load(id).unwrap().system_proxy_enabled, expected);
            }
        }
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn failed_preference_write_keeps_the_workspace_cache_unchanged() {
        let (state, body_store_dir) = empty_state();
        let manager = state.read_workspace_manager();
        let pending = manager.create("Not persisted".to_string(), 8123, false, false);
        let conn = state.lock_db_for_ipc().unwrap();

        let result = persist_proxy_preference(&state, &conn, &pending.id, true);

        assert!(result.is_err());
        assert!(!manager.load(&pending.id).unwrap().system_proxy_enabled);
        let _ = std::fs::remove_dir_all(body_store_dir);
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

    // --- P1-1: enable orchestration failure injection -----------------------

    struct FakeEnableBackend {
        snapshot: SystemProxySnapshot,
        capture_error: Option<String>,
        persist_error: Option<String>,
        apply_result: Option<Result<(), SystemProxyApplyFailure>>,
        restore_results: RefCell<Vec<Result<(), String>>>,
        clear_result: Option<Result<(), String>>,
        calls: RefCell<Vec<&'static str>>,
    }

    impl FakeEnableBackend {
        fn new() -> Self {
            Self {
                snapshot: test_system_proxy_snapshot(),
                capture_error: None,
                persist_error: None,
                apply_result: None,
                restore_results: RefCell::new(Vec::new()),
                clear_result: None,
                calls: RefCell::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls.borrow().clone()
        }
    }

    impl EnableSystemProxyBackend for FakeEnableBackend {
        fn capture_snapshot(&self) -> Result<SystemProxySnapshot, String> {
            self.calls.borrow_mut().push("capture");
            match &self.capture_error {
                Some(error) => Err(error.clone()),
                None => Ok(self.snapshot.clone()),
            }
        }

        fn persist_pending_snapshot(
            &self,
            _workspace_id: Option<&str>,
            _snapshot: &SystemProxySnapshot,
        ) -> Result<(), String> {
            self.calls.borrow_mut().push("persist");
            match &self.persist_error {
                Some(error) => Err(error.clone()),
                None => Ok(()),
            }
        }

        fn apply_settings(
            &self,
            _settings: &SystemProxySettings,
            _snapshot: &SystemProxySnapshot,
        ) -> Result<(), SystemProxyApplyFailure> {
            self.calls.borrow_mut().push("apply");
            self.apply_result.clone().unwrap_or(Ok(()))
        }

        fn restore_snapshot(&self, _snapshot: &SystemProxySnapshot) -> Result<(), String> {
            self.calls.borrow_mut().push("restore");
            let mut results = self.restore_results.borrow_mut();
            if results.is_empty() {
                Ok(())
            } else {
                results.remove(0)
            }
        }

        fn clear_pending_snapshot(&self) -> Result<(), String> {
            self.calls.borrow_mut().push("clear");
            self.clear_result.clone().unwrap_or(Ok(()))
        }
    }

    #[test]
    fn port_switch_retries_rollback_without_clearing_the_original_snapshot() {
        let mut backend = FakeEnableBackend::new();
        backend.apply_result = Some(Err(SystemProxyApplyFailure::apply_and_rollback_failed(
            "switch failed",
            "first rollback failed",
        )));

        let failure =
            switch_system_proxy_port(&backend, &SystemProxySettings::localhost(8123)).unwrap_err();

        assert_eq!(failure.apply_error, "switch failed");
        assert!(failure.rollback_error.is_none());
        assert_eq!(backend.calls(), ["capture", "apply", "restore"]);
    }

    #[test]
    fn port_switch_reports_when_the_previous_endpoint_could_not_be_restored() {
        let mut backend = FakeEnableBackend::new();
        backend.apply_result = Some(Err(SystemProxyApplyFailure::apply_and_rollback_failed(
            "switch failed",
            "first rollback failed",
        )));
        backend.restore_results = RefCell::new(vec![Err("retry failed".to_string())]);

        let failure =
            switch_system_proxy_port(&backend, &SystemProxySettings::localhost(8123)).unwrap_err();

        assert!(failure.rollback_error.unwrap().contains("retry failed"));
        assert_eq!(backend.calls(), ["capture", "apply", "restore"]);
    }

    #[test]
    fn enable_attempt_apply_failure_with_successful_rollback_clears_pending() {
        let mut backend = FakeEnableBackend::new();
        backend.apply_result = Some(Err(SystemProxyApplyFailure::apply_failed("apply boom")));

        let outcome = enable_system_proxy_attempt(
            &backend,
            &SystemProxySettings::localhost(8888),
            Some("default"),
        );

        match outcome {
            EnableSystemProxyAttemptOutcome::RolledBack { error } => {
                assert!(error.contains("apply boom"), "{error}");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert_eq!(
            backend.calls(),
            vec!["capture", "persist", "apply", "clear"],
            "a successful rollback must clear the pending snapshot without retrying restore"
        );
    }

    #[test]
    fn enable_attempt_rollback_retry_success_clears_pending() {
        let mut backend = FakeEnableBackend::new();
        backend.apply_result = Some(Err(SystemProxyApplyFailure::apply_and_rollback_failed(
            "apply boom",
            "first rollback boom",
        )));
        backend.restore_results = RefCell::new(vec![Ok(())]);

        let outcome =
            enable_system_proxy_attempt(&backend, &SystemProxySettings::localhost(8888), None);

        match outcome {
            EnableSystemProxyAttemptOutcome::RolledBack { error } => {
                assert!(error.contains("apply boom"), "{error}");
                assert!(error.contains("retry restored"), "{error}");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert_eq!(
            backend.calls(),
            vec!["capture", "persist", "apply", "restore", "clear"],
            "a successful rollback retry must also clear the pending snapshot"
        );
    }

    #[test]
    fn enable_attempt_restore_failure_keeps_pending_snapshot_for_recovery() {
        let mut backend = FakeEnableBackend::new();
        backend.apply_result = Some(Err(SystemProxyApplyFailure::apply_and_rollback_failed(
            "apply boom",
            "first rollback boom",
        )));
        backend.restore_results = RefCell::new(vec![Err("retry boom".to_string())]);

        let outcome =
            enable_system_proxy_attempt(&backend, &SystemProxySettings::localhost(8888), None);

        match outcome {
            EnableSystemProxyAttemptOutcome::RecoveryRequired { error, snapshot } => {
                assert!(error.contains("apply boom"), "{error}");
                assert!(error.contains("first rollback boom"), "{error}");
                assert!(error.contains("retry boom"), "{error}");
                assert_eq!(
                    serde_json::to_value(&snapshot).unwrap(),
                    serde_json::to_value(test_system_proxy_snapshot()).unwrap()
                );
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert_eq!(
            backend.calls(),
            vec!["capture", "persist", "apply", "restore"],
            "a failed rollback retry must keep (not clear) the pending snapshot"
        );
    }

    #[test]
    fn enable_attempt_pending_clear_failure_is_surfaced() {
        let mut backend = FakeEnableBackend::new();
        backend.apply_result = Some(Err(SystemProxyApplyFailure::apply_failed("apply boom")));
        backend.clear_result = Some(Err("clear boom".to_string()));

        let outcome =
            enable_system_proxy_attempt(&backend, &SystemProxySettings::localhost(8888), None);

        match outcome {
            EnableSystemProxyAttemptOutcome::RolledBackPendingClearFailed {
                error,
                clear_error,
            } => {
                assert_eq!(error, "apply boom");
                assert_eq!(clear_error, "clear boom");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert_eq!(
            backend.calls(),
            vec!["capture", "persist", "apply", "clear"]
        );
    }

    #[test]
    fn enable_attempt_capture_or_persist_failure_aborts_before_apply() {
        let mut capture_backend = FakeEnableBackend::new();
        capture_backend.capture_error = Some("capture boom".to_string());
        let outcome = enable_system_proxy_attempt(
            &capture_backend,
            &SystemProxySettings::localhost(8888),
            None,
        );
        assert!(matches!(
            outcome,
            EnableSystemProxyAttemptOutcome::Aborted { ref error } if error.contains("capture boom")
        ));
        assert_eq!(capture_backend.calls(), vec!["capture"]);

        let mut persist_backend = FakeEnableBackend::new();
        persist_backend.persist_error = Some("persist boom".to_string());
        let outcome = enable_system_proxy_attempt(
            &persist_backend,
            &SystemProxySettings::localhost(8888),
            None,
        );
        assert!(matches!(
            outcome,
            EnableSystemProxyAttemptOutcome::Aborted { ref error } if error.contains("persist boom")
        ));
        assert_eq!(
            persist_backend.calls(),
            vec!["capture", "persist"],
            "apply must not run when the recovery snapshot could not be persisted"
        );
    }

    #[test]
    fn enable_attempt_success_keeps_pending_snapshot() {
        let mut backend = FakeEnableBackend::new();
        backend.apply_result = Some(Ok(()));
        let outcome =
            enable_system_proxy_attempt(&backend, &SystemProxySettings::localhost(8888), None);
        assert!(matches!(
            outcome,
            EnableSystemProxyAttemptOutcome::Applied(_)
        ));
        assert_eq!(
            backend.calls(),
            vec!["capture", "persist", "apply"],
            "a successful apply must keep the pending snapshot until disable/exit"
        );
    }

    #[test]
    fn enable_outcome_apply_rollback_success_leaves_state_disabled_without_snapshot() {
        let (state, body_store_dir) = empty_state();
        let state = Arc::new(state);

        let error = apply_enable_attempt_outcome(
            &state,
            EnableSystemProxyAttemptOutcome::RolledBack {
                error: "apply boom".to_string(),
            },
        )
        .expect_err("failed enable must stay an error");

        assert!(error.contains("apply boom"), "{error}");
        assert!(!state.read_status().system_proxy_enabled);
        assert!(!state.has_system_proxy_snapshot());
        assert!(state.read_status().system_proxy_recovery_warning.is_none());
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn enable_outcome_restore_failure_keeps_snapshot_and_recovery_warning() {
        let (state, body_store_dir) = empty_state();
        let state = Arc::new(state);

        let error = apply_enable_attempt_outcome(
            &state,
            EnableSystemProxyAttemptOutcome::RecoveryRequired {
                error: "apply boom; rollback failed".to_string(),
                snapshot: test_system_proxy_snapshot(),
            },
        )
        .expect_err("unrecoverable enable must stay an error");

        assert!(error.contains("rollback failed"), "{error}");
        assert!(
            state.read_status().system_proxy_enabled,
            "a half-applied proxy must be reported enabled so disable/exit retries restore"
        );
        assert!(state.has_system_proxy_snapshot());
        let warning = state
            .read_status()
            .system_proxy_recovery_warning
            .expect("recovery warning must be explicit");
        assert!(warning.contains("retried"), "{warning}");
        assert!(warning.contains("rollback failed"), "{warning}");
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn enable_outcome_pending_clear_failure_sets_warning_without_enabling() {
        let (state, body_store_dir) = empty_state();
        let state = Arc::new(state);

        let error = apply_enable_attempt_outcome(
            &state,
            EnableSystemProxyAttemptOutcome::RolledBackPendingClearFailed {
                error: "apply boom".to_string(),
                clear_error: "clear boom".to_string(),
            },
        )
        .expect_err("failed enable must stay an error");

        assert!(error.contains("could not be cleared"), "{error}");
        assert!(!state.read_status().system_proxy_enabled);
        assert!(!state.has_system_proxy_snapshot());
        let warning = state
            .read_status()
            .system_proxy_recovery_warning
            .expect("stale pending snapshot must raise a recovery warning");
        assert!(warning.contains("could not be cleared"), "{warning}");
        assert!(warning.contains("restarting"), "{warning}");
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // --- P1-1/0-A: shutdown cleanup lifecycle locks -------------------------

    #[test]
    fn shutdown_cleanup_waits_for_proxy_op_lock_before_taking_system_lock() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            let proxy_guard = state.proxy_op_lock().lock().await;

            let (done_tx, mut done_rx) =
                tokio::sync::oneshot::channel::<ShutdownSystemProxyOutcome>();
            let cleanup_state = Arc::clone(&state);
            let cleanup_task = tauri::async_runtime::spawn(async move {
                let outcome = run_proxy_shutdown_cleanup(
                    cleanup_state,
                    "default".to_string(),
                    |_| Ok(()),
                    || Ok(()),
                )
                .await;
                let _ = done_tx.send(outcome);
            });

            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            assert!(
                done_rx.try_recv().is_err(),
                "shutdown cleanup must wait for an in-flight proxy lifecycle operation"
            );
            assert!(
                state.system_proxy_op_lock().try_lock().is_ok(),
                "shutdown cleanup must not take system_proxy_op_lock before proxy_op_lock"
            );

            drop(proxy_guard);
            let outcome = done_rx
                .await
                .expect("cleanup should finish after lock release");
            assert_eq!(outcome, ShutdownSystemProxyOutcome::NotNeeded);
            cleanup_task.await.expect("cleanup task should not panic");
            assert!(
                state.system_proxy_op_lock().try_lock().is_ok(),
                "shutdown cleanup must release both lifecycle locks"
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn shutdown_cleanup_serializes_with_enable_while_waiting_for_system_lock() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            // Park cleanup between its two locks: it owns proxy_op_lock and
            // waits for system_proxy_op_lock (held here by the test).
            let system_guard = state.system_proxy_op_lock().lock().await;

            let (cleanup_done_tx, mut cleanup_done_rx) =
                tokio::sync::oneshot::channel::<ShutdownSystemProxyOutcome>();
            let cleanup_state = Arc::clone(&state);
            let cleanup_task = tauri::async_runtime::spawn(async move {
                let outcome = run_proxy_shutdown_cleanup(
                    cleanup_state,
                    "default".to_string(),
                    |_| Ok(()),
                    || Ok(()),
                )
                .await;
                let _ = cleanup_done_tx.send(outcome);
            });
            assert!(
                wait_until_proxy_op_lock_is_held(&state).await,
                "cleanup must hold proxy_op_lock while waiting for system_proxy_op_lock"
            );

            let (enable_started_tx, enable_started_rx) = tokio::sync::oneshot::channel::<()>();
            let (enable_done_tx, mut enable_done_rx) = tokio::sync::oneshot::channel::<()>();
            let enable_state = Arc::clone(&state);
            let enable_task = tauri::async_runtime::spawn(async move {
                let _ = enable_started_tx.send(());
                let result = enable_system_proxy_impl(enable_state).await;
                let _ = enable_done_tx.send(());
                result
            });
            enable_started_rx.await.expect("enable task should start");
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            assert!(
                enable_done_rx.try_recv().is_err(),
                "enable must not run while exit cleanup holds the lifecycle locks"
            );
            assert!(
                cleanup_done_rx.try_recv().is_err(),
                "cleanup must still be waiting for system_proxy_op_lock"
            );

            drop(system_guard);
            let cleanup_outcome = cleanup_done_rx
                .await
                .expect("cleanup should finish after system lock release");
            assert_eq!(cleanup_outcome, ShutdownSystemProxyOutcome::NotNeeded);
            cleanup_task.await.expect("cleanup task should not panic");

            let enable_error = enable_task
                .await
                .expect("enable task should not panic")
                .expect_err("proxy is not running, so enable must fail after cleanup");
            assert!(
                enable_error.contains(ERR_PROXY_NOT_RUNNING),
                "unexpected enable error: {enable_error}"
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn shutdown_cleanup_restores_snapshot_and_reports_restored() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            state.store_system_proxy_snapshot(test_system_proxy_snapshot());
            state.set_system_proxy_enabled(true);

            let restore_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let restore_calls_for_callback = Arc::clone(&restore_calls);
            let outcome = run_proxy_shutdown_cleanup(
                Arc::clone(&state),
                "default".to_string(),
                move |_| {
                    restore_calls_for_callback.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                },
                || Ok(()),
            )
            .await;

            assert_eq!(outcome, ShutdownSystemProxyOutcome::Restored);
            assert_eq!(restore_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert!(!state.read_status().system_proxy_enabled);
            assert!(!state.has_system_proxy_snapshot());
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn shutdown_cleanup_restore_failure_keeps_snapshot_for_retry() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            state.store_system_proxy_snapshot(test_system_proxy_snapshot());
            state.set_system_proxy_enabled(true);

            let outcome = run_proxy_shutdown_cleanup(
                Arc::clone(&state),
                "default".to_string(),
                |_| Err("restore boom".to_string()),
                || panic!("clear must not run when restore failed"),
            )
            .await;

            assert_eq!(outcome, ShutdownSystemProxyOutcome::RestoreFailed);
            assert!(
                state.has_system_proxy_snapshot(),
                "failed restore must retain the snapshot for the next retry"
            );
            assert!(state.read_status().system_proxy_enabled);
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn shutdown_cleanup_reports_missing_snapshot_when_flag_still_enabled() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            state.set_system_proxy_enabled(true);

            let outcome = run_proxy_shutdown_cleanup(
                Arc::clone(&state),
                "default".to_string(),
                |_| panic!("there is no snapshot to restore"),
                || Ok(()),
            )
            .await;

            assert_eq!(outcome, ShutdownSystemProxyOutcome::SnapshotMissing);
            assert!(!state.read_status().system_proxy_enabled);
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn disable_pending_clear_failure_sets_warning_after_disabled_state() {
        let (state, body_store_dir) = empty_state();
        let state = Arc::new(state);
        state.set_system_proxy_recovery_warning(Some("older warning".to_string()));

        let status = finalize_disable_status(&state, false, Some("clear boom"));

        assert!(!status.system_proxy_enabled);
        let warning = status
            .system_proxy_recovery_warning
            .expect("pending clear failure must leave an explicit recovery warning");
        assert!(warning.contains("could not be cleared"), "{warning}");
        assert!(warning.contains("clear boom"), "{warning}");
        assert!(warning.contains("restarting"), "{warning}");
        assert_eq!(
            state
                .read_status()
                .system_proxy_recovery_warning
                .as_deref(),
            Some(warning.as_str()),
            "the warning must be applied after set_system_proxy_enabled(false) clears older warnings"
        );
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn disable_persist_and_pending_clear_failures_combine_warnings() {
        let (state, body_store_dir) = empty_state();
        let state = Arc::new(state);

        let status = finalize_disable_status(&state, true, Some("clear boom"));

        let warning = status
            .system_proxy_recovery_warning
            .expect("both degraded paths need a warning");
        assert!(
            warning.contains("preference could not be saved"),
            "{warning}"
        );
        assert!(warning.contains("could not be cleared"), "{warning}");
        assert!(warning.contains("clear boom"), "{warning}");
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn disable_success_clears_stale_recovery_warning() {
        let (state, body_store_dir) = empty_state();
        let state = Arc::new(state);
        state.set_system_proxy_recovery_warning(Some("older warning".to_string()));

        let status = finalize_disable_status(&state, false, None);

        assert!(!status.system_proxy_enabled);
        assert!(status.system_proxy_recovery_warning.is_none());
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn stop_proxy_status_passes_through_pending_clear_recovery_warning() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            let warning = pending_recovery_clear_warning("clear boom");
            state.set_system_proxy_recovery_warning(Some(warning.clone()));

            let status = stop_proxy_impl(
                StopProxyInput {
                    workspace_id: "default".to_string(),
                },
                state,
            )
            .await
            .expect("stop_proxy without an enabled system proxy should still succeed");

            assert!(!status.system_proxy_enabled);
            assert_eq!(
                status.system_proxy_recovery_warning.as_deref(),
                Some(warning.as_str()),
                "stop_proxy's BootstrapStatus must surface the warning set by disable/clear cleanup"
            );
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn shutdown_cleanup_pending_clear_failure_sets_warning_and_reports_outcome() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            state.store_system_proxy_snapshot(test_system_proxy_snapshot());
            state.set_system_proxy_enabled(true);

            let outcome = run_proxy_shutdown_cleanup(
                Arc::clone(&state),
                "default".to_string(),
                |_| Ok(()),
                || Err("clear boom".to_string()),
            )
            .await;

            assert_eq!(
                outcome,
                ShutdownSystemProxyOutcome::RestoredPendingClearFailed
            );
            assert!(!state.read_status().system_proxy_enabled);
            assert!(!state.has_system_proxy_snapshot());
            let warning = state
                .read_status()
                .system_proxy_recovery_warning
                .expect("pending clear failure must set an explicit recovery warning");
            assert!(warning.contains("could not be cleared"), "{warning}");
            assert!(warning.contains("clear boom"), "{warning}");
            assert!(warning.contains("restarting"), "{warning}");
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn shutdown_cleanup_times_out_on_held_proxy_lock_and_still_restores_snapshot() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            state.store_system_proxy_snapshot(test_system_proxy_snapshot());
            state.set_system_proxy_enabled(true);

            // Model an in-flight enable/stop that hung while holding both
            // lifecycle locks. Exit cleanup must not wait forever.
            let proxy_guard = state.proxy_op_lock().lock().await;
            let system_guard = state.system_proxy_op_lock().lock().await;

            let restore_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let restore_calls_for_callback = Arc::clone(&restore_calls);
            let started = std::time::Instant::now();
            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                run_proxy_shutdown_cleanup_with_timeout(
                    Arc::clone(&state),
                    "default".to_string(),
                    move |_| {
                        restore_calls_for_callback
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Ok(())
                    },
                    || Ok(()),
                    std::time::Duration::from_millis(50),
                ),
            )
            .await
            .expect("exit cleanup must return within its bounded lock wait");

            assert_eq!(
                outcome,
                ShutdownSystemProxyOutcome::RestoredPendingRetained,
                "without proxy_op_lock an in-flight enable may still apply OS \
                 settings, so the pending recovery file must be retained"
            );
            assert_eq!(
                restore_calls.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "timed-out lock wait must still attempt the exit restore"
            );
            assert!(
                started.elapsed() < std::time::Duration::from_secs(2),
                "exit cleanup must be bounded when proxy_op_lock is held"
            );
            assert!(!state.read_status().system_proxy_enabled);
            assert!(!state.has_system_proxy_snapshot());

            drop(system_guard);
            drop(proxy_guard);
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn shutdown_cleanup_retains_pending_snapshot_when_proxy_lock_times_out() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            state.store_system_proxy_snapshot(test_system_proxy_snapshot());
            state.set_system_proxy_enabled(true);

            // An in-flight enable (hung platform apply) holds proxy_op_lock, so
            // the exit cleanup times out and proceeds unlocked. That enable can
            // still write OS proxy settings AFTER this cleanup restores them;
            // clearing the pending recovery file here would remove the only
            // recovery path for the resulting dead-port configuration.
            let proxy_guard = state.proxy_op_lock().lock().await;
            let clear_pending_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let clear_pending_calls_for_callback = Arc::clone(&clear_pending_calls);

            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                run_proxy_shutdown_cleanup_with_timeout(
                    Arc::clone(&state),
                    "default".to_string(),
                    |_| Ok(()),
                    move || {
                        clear_pending_calls_for_callback
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Ok(())
                    },
                    std::time::Duration::from_millis(50),
                ),
            )
            .await
            .expect("exit cleanup must return within its bounded lock wait");

            assert_eq!(outcome, ShutdownSystemProxyOutcome::RestoredPendingRetained);
            assert_eq!(
                clear_pending_calls.load(std::sync::atomic::Ordering::SeqCst),
                0,
                "the pending recovery file must be retained when an in-flight \
                 enable may still apply OS settings after exit"
            );
            assert!(!state.read_status().system_proxy_enabled);

            drop(proxy_guard);
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    #[test]
    fn shutdown_cleanup_times_out_on_held_system_lock_and_releases_proxy_lock() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            let state = Arc::new(state);
            state.store_system_proxy_snapshot(test_system_proxy_snapshot());
            state.set_system_proxy_enabled(true);

            // A standalone disable (or a hung enable) holds only the system
            // lock. Cleanup acquires proxy_op_lock first, then times out on the
            // system lock without blocking forever or re-acquiring in reverse.
            let system_guard = state.system_proxy_op_lock().lock().await;
            let started = std::time::Instant::now();
            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                run_proxy_shutdown_cleanup_with_timeout(
                    Arc::clone(&state),
                    "default".to_string(),
                    |_| Ok(()),
                    || Ok(()),
                    std::time::Duration::from_millis(50),
                ),
            )
            .await
            .expect("exit cleanup must return within its bounded lock wait");

            assert_eq!(outcome, ShutdownSystemProxyOutcome::Restored);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(2),
                "exit cleanup must be bounded when system_proxy_op_lock is held"
            );
            assert!(
                state.proxy_op_lock().try_lock().is_ok(),
                "the proxy_op_lock guard acquired before the timeout must be released"
            );
            assert!(!state.read_status().system_proxy_enabled);
            assert!(!state.has_system_proxy_snapshot());

            drop(system_guard);
            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }
}
