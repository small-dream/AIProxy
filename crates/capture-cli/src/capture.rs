use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aiproxy_adb::{prepare_usb_capture, Adb, ReverseCleanupReport, UsbProxySession};
use aiproxy_capture_store::{
    proxy_detail_to_row, proxy_summary_to_row, spill_session_bodies_to_disk, ws_message_to_row,
};
use aiproxy_db::{
    body_store::BodyStore, capture_runs, connection::open_database_in, rusqlite::Connection,
    sessions,
};
use aiproxy_mcp::{status::write_headless_status_for_run, AppPaths};
use aiproxy_proxy_core::{
    paired_rule_managers, start_loopback_proxy_server, ws::WsMessageData, MapManager, MapRule,
    ProxyConfig, ProxyManagers, ProxyRuntimeConfig, ProxySessionDetail, RewriteManager,
    RewriteRule, SslProxyingConfig, StartedProxyServer, TlsManager,
};
use serde_json::json;
use tokio::sync::oneshot;

use crate::{cert_storage, load_ca, print_json, Result};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);
const AGENT_RULES_FILE: &str = "headless-agent-rules.json";
const AGENT_RULES_APPLIED_FILE: &str = "headless-agent-rules-applied.json";

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentRuleFile {
    generation: u64,
    rules: Vec<AgentRuleEntry>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentRuleEntry {
    kind: String,
    host_lock: Option<String>,
    expires_at: Option<String>,
    rule: serde_json::Value,
}

#[derive(Debug, Clone)]
pub struct UsbCaptureOptions {
    pub serial: Option<String>,
    pub device_port: Option<u16>,
}

pub async fn run(
    paths: AppPaths,
    port: u16,
    intercept_hosts: Vec<String>,
    usb: Option<UsbCaptureOptions>,
    run_id: &str,
    agent_controlled: bool,
) -> Result<()> {
    let db = Arc::new(Mutex::new(open_database_in(&paths.data_dir)?));
    {
        let db = db.lock().map_err(|_| "capture database lock is poisoned")?;
        capture_runs::start_run(&db, run_id, &chrono::Utc::now().to_rfc3339())?;
    }
    let outcome = run_inner(
        paths,
        port,
        intercept_hosts,
        usb,
        run_id,
        agent_controlled,
        Arc::clone(&db),
    )
    .await;
    let status = if outcome.is_ok() {
        capture_runs::RUN_STATUS_COMPLETED
    } else {
        capture_runs::RUN_STATUS_FAILED
    };
    let reason = if outcome.is_ok() {
        Some("shutdown_requested")
    } else {
        Some("capture_failed")
    };
    let finished = db
        .lock()
        .map_err(|_| "capture database lock is poisoned".to_string())
        .and_then(|db| {
            capture_runs::finish_run(
                &db,
                run_id,
                status,
                reason,
                &chrono::Utc::now().to_rfc3339(),
            )
            .map_err(|error| error.to_string())
        });
    match (outcome, finished) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(format!("record capture run result: {error}").into()),
        (Err(error), Err(record)) => {
            Err(format!("{error}; record capture run result: {record}").into())
        }
    }
}

async fn run_inner(
    paths: AppPaths,
    port: u16,
    intercept_hosts: Vec<String>,
    usb: Option<UsbCaptureOptions>,
    run_id: &str,
    agent_controlled: bool,
    db: Arc<Mutex<Connection>>,
) -> Result<()> {
    let bodies = Arc::new(BodyStore::new(paths.body_dir));
    bodies.ensure_dir()?;
    let tls = if intercept_hosts.is_empty() {
        None
    } else {
        let storage = cert_storage(&paths.data_dir);
        let root_ca = load_ca(&storage).map_err(|error| {
            format!("load capture CA: {error}. Run aiproxy-capture ca init first.")
        })?;
        storage.ensure_secure_permissions()?;
        let server_config = root_ca
            .create_server_config(&storage, Some(vec![b"h2".to_vec(), b"http/1.1".to_vec()]))?;
        Some(Arc::new(TlsManager {
            root_ca,
            storage: Arc::new(storage),
            server_config,
            http2_enabled: true,
        }))
    };
    let ssl_proxying = tls.as_ref().map(|_| {
        Arc::new(SslProxyingConfig {
            include_enabled: true,
            include: intercept_hosts.into(),
            ..Default::default()
        })
    });
    let config = ProxyConfig {
        runtime: ProxyRuntimeConfig {
            port,
            ssl_enabled: tls.is_some(),
            http2_enabled: Some(true),
            verify_upstream_tls: true,
            tls_verify_hosts: Arc::from([]),
            ssl_blind_hosts: Arc::from([]),
            upstream_proxy: None,
            ssl_proxying,
        },
        workspace_id: None,
        event_emitter: None,
    };
    let agent_managers = agent_controlled.then(paired_rule_managers);
    let managers = ProxyManagers {
        tls,
        breakpoint: None,
        rewrite: agent_managers
            .as_ref()
            .map(|(rewrite, _)| Arc::clone(rewrite)),
        map: agent_managers.as_ref().map(|(_, map)| Arc::clone(map)),
        script: None,
        throttle: None,
        dns: None,
    };
    if let Some((rewrite, map)) = agent_managers {
        spawn_agent_rule_watcher(paths.data_dir.clone(), rewrite, map);
    }
    let mut shutdown_signal = std::pin::pin!(shutdown_signal(agent_controlled));
    // Poll handlers once so they are installed before a CI client sees readiness.
    tokio::select! {
        biased;
        result = &mut shutdown_signal => return result.map_err(Into::into),
        _ = std::future::ready(()) => {}
    }
    write_headless_status_for_run(&paths.data_dir, None, Some(run_id))?;
    let usb_plan = if let Some(options) = usb {
        Some(
            tokio::task::spawn_blocking(move || {
                let adb = Adb::discover()?;
                prepare_usb_capture(&adb, options.serial.as_deref(), options.device_port)
            })
            .await
            .map_err(|error| format!("USB preflight task failed: {error}"))??,
        )
    } else {
        None
    };
    let StartedProxyServer {
        bound_port,
        server_handle,
        mut session_receiver,
        mut ws_message_receiver,
        mut encrypted_tunnel_receiver,
    } = start_loopback_proxy_server(config, managers).await?;
    let proxy_url = format!("http://127.0.0.1:{bound_port}");
    if let Err(error) = db
        .lock()
        .map_err(|_| "capture database lock is poisoned".to_string())
        .and_then(|db| {
            capture_runs::mark_running(&db, run_id, &proxy_url, &chrono::Utc::now().to_rfc3339())
                .map_err(|error| error.to_string())
        })
    {
        server_handle.shutdown().await;
        return Err(format!("record ready capture run: {error}").into());
    }
    let usb_start: std::result::Result<Option<UsbProxySession>, String> =
        if let Some(plan) = usb_plan {
            tokio::task::spawn_blocking(move || plan.start(bound_port).map(Some))
                .await
                .map_err(|error| format!("USB setup task failed: {error}"))
                .and_then(|result| result.map_err(|error| error.to_string()))
        } else {
            Ok(None)
        };
    let usb_session = match usb_start {
        Ok(session) => session,
        Err(error) => {
            server_handle.shutdown().await;
            return Err(error.into());
        }
    };
    let (stop_writer, mut stop_requested) = oneshot::channel();
    let writer_run_id = run_id.to_owned();
    let writer_db = Arc::clone(&db);
    let writer_bodies = Arc::clone(&bodies);
    let mut writer = tokio::spawn(async move {
        let mut stopping = false;
        let mut sessions_open = true;
        let mut frames_open = true;
        let mut tunnels_open = true;
        while sessions_open || frames_open || tunnels_open {
            // The proxy enqueues the 101 session before producing frames. Drain
            // session rows first so SQLite's foreign key holds for the frames.
            let event = tokio::select! {
                biased;
                _ = &mut stop_requested, if !stopping => {
                    stopping = true;
                    session_receiver.close();
                    ws_message_receiver.close();
                    encrypted_tunnel_receiver.close();
                    continue;
                }
                item = session_receiver.recv(), if sessions_open => match item {
                    Some(session) => Captured::Session(Box::new(session)),
                    None => { sessions_open = false; continue; }
                },
                item = ws_message_receiver.recv(), if frames_open => match item {
                    Some(frame) => Captured::Frame(frame),
                    None => { frames_open = false; continue; }
                },
                item = encrypted_tunnel_receiver.recv(), if tunnels_open => {
                    // Blind tunnel telemetry belongs to the desktop's transient cache.
                    tunnels_open = item.is_some();
                    continue;
                },
            };
            let mut earlier_sessions = Vec::new();
            if matches!(event, Captured::Frame(_)) {
                // A 101 can be queued between select polling the session and frame
                // receivers. It is visible by the time we dequeue its frame.
                for _ in 0..session_receiver.len() {
                    if let Ok(session) = session_receiver.try_recv() {
                        earlier_sessions.push(session);
                    }
                }
            }
            let db = Arc::clone(&writer_db);
            let bodies = Arc::clone(&writer_bodies);
            let run_id = writer_run_id.clone();
            tokio::task::spawn_blocking(move || {
                let db = db.lock().map_err(|_| "capture database lock is poisoned")?;
                for session in earlier_sessions {
                    persist_session(&db, &bodies, session, &run_id)?;
                }
                match event {
                    Captured::Session(session) => persist_session(&db, &bodies, *session, &run_id),
                    Captured::Frame(frame) => Ok(sessions::insert_ws_message(
                        &db,
                        &ws_message_to_row(&frame),
                    )?),
                }
            })
            .await??;
        }
        Ok::<_, crate::Error>(())
    });

    let mut writer_finished = false;
    let usb_ready = usb_session.as_ref().map(|session| {
        json!({
            "serial": session.serial(),
            "devicePort": session.device_port(),
            "proxyAddress": session.proxy_address(),
        })
    });
    let ready = write_headless_status_for_run(&paths.data_dir, Some(&proxy_url), Some(run_id))
        .map_err(crate::Error::from)
        .and_then(|()| {
            let mut event = json!({
                "event": "ready",
                "proxyUrl": proxy_url,
                "dataDir": paths.data_dir,
                "runId": run_id,
            });
            if let Some(usb) = usb_ready {
                event["usb"] = usb;
            }
            print_json(event)
        });
    let mut outcome = match ready {
        Err(error) => Err(error),
        Ok(()) => {
            let mut heartbeat = tokio::time::interval_at(
                tokio::time::Instant::now() + HEARTBEAT_INTERVAL,
                HEARTBEAT_INTERVAL,
            );
            loop {
                tokio::select! {
                    result = &mut shutdown_signal => break result.map_err(Into::into),
                    result = &mut writer => {
                        writer_finished = true;
                        break match result {
                            Ok(Ok(())) => Err("capture channels closed unexpectedly".into()),
                            Ok(Err(error)) => Err(format!("capture storage failed: {error}").into()),
                            Err(error) => Err(format!("capture writer failed: {error}").into()),
                        };
                    },
                    _ = heartbeat.tick() => {
                        if let Err(error) = write_headless_status_for_run(
                            &paths.data_dir,
                            Some(&proxy_url),
                            Some(run_id),
                        ) {
                            break Err(format!("publish capture heartbeat: {error}").into());
                        }
                    },
                }
            }
        }
    };
    let stopping = db
        .lock()
        .map_err(|_| "capture database lock is poisoned".to_string())
        .and_then(|db| capture_runs::mark_stopping(&db, run_id).map_err(|error| error.to_string()));
    if let Err(error) = stopping {
        if outcome.is_ok() {
            outcome = Err(format!("record capture stopping state: {error}").into());
        } else {
            tracing::debug!(component = "capture", event = "run_not_running", error = %error);
        }
    }

    let usb_session = usb_session.map(|session| Arc::new(Mutex::new(session)));
    let proxy_cleanup_error = if let Some(session) = usb_session.as_ref() {
        restore_usb_proxy(session)
            .await
            .err()
            .map(|error| format!("restore Android proxy failed: {error}"))
    } else {
        None
    };

    let drain = tokio::time::timeout(SHUTDOWN_TIMEOUT, async {
        server_handle.shutdown().await;
        let _ = stop_writer.send(());
        if !writer_finished {
            (&mut writer).await??;
        }
        Ok::<_, crate::Error>(())
    })
    .await;
    if drain.is_err() {
        writer.abort();
    }
    let (reverse_cleanup_error, reverse_cleanup_warnings) =
        if let Some(session) = usb_session.as_ref() {
            match remove_usb_reverse(session).await {
                Ok(report) => (None, report.warnings),
                Err(error) => (
                    Some(format!("remove USB reverse mapping failed: {error}")),
                    Vec::new(),
                ),
            }
        } else {
            (None, Vec::new())
        };
    for warning in &reverse_cleanup_warnings {
        tracing::warn!(
            component = "capture.usb",
            event = "usb_cleanup_warning",
            warning = %warning,
            "USB cleanup warning"
        );
    }
    let stopped = write_headless_status_for_run(&paths.data_dir, None, Some(run_id));

    let mut failures = Vec::new();
    if let Err(error) = outcome {
        failures.push(error.to_string());
    }
    if let Some(error) = proxy_cleanup_error {
        failures.push(error);
    }
    match drain {
        Ok(Ok(())) => {}
        Ok(Err(error)) => failures.push(error.to_string()),
        Err(_) => failures.push("timed out while draining captured traffic".to_string()),
    }
    if let Some(error) = reverse_cleanup_error {
        failures.push(error);
    }
    if let Err(error) = stopped {
        failures.push(error.to_string());
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; ").into())
    }
}

async fn restore_usb_proxy(session: &Arc<Mutex<UsbProxySession>>) -> Result<()> {
    let session = Arc::clone(session);
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut session = session
            .lock()
            .map_err(|_| "USB proxy state lock was poisoned")?;
        session.restore_proxy()?;
        Ok(())
    })
    .await
    .map_err(|error| format!("USB proxy cleanup task failed: {error}"))??;
    Ok(())
}

async fn remove_usb_reverse(session: &Arc<Mutex<UsbProxySession>>) -> Result<ReverseCleanupReport> {
    let session = Arc::clone(session);
    let report = tokio::task::spawn_blocking(move || -> Result<ReverseCleanupReport> {
        let mut session = session
            .lock()
            .map_err(|_| "USB reverse state lock was poisoned")?;
        Ok(session.remove_reverse()?)
    })
    .await
    .map_err(|error| format!("USB reverse cleanup task failed: {error}"))??;
    Ok(report)
}

enum Captured {
    Session(Box<ProxySessionDetail>),
    Frame(WsMessageData),
}

fn persist_session(
    db: &Connection,
    bodies: &BodyStore,
    mut session: ProxySessionDetail,
    run_id: &str,
) -> Result<()> {
    spill_session_bodies_to_disk(&mut session, bodies)
        .map_err(|error| format!("store captured body: {error}"))?;
    let summary = proxy_summary_to_row(&session.summary);
    let detail = proxy_detail_to_row(&session, bodies);
    sessions::upsert_session(db, &summary, &detail)?;
    capture_runs::associate_session(db, run_id, &summary.id)?;
    Ok(())
}

fn spawn_agent_rule_watcher(
    data_dir: std::path::PathBuf,
    rewrite: Arc<RewriteManager>,
    _map: Arc<MapManager>,
) {
    tokio::spawn(async move {
        let mut applied: Option<(u64, usize)> = None;
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let Ok(contents) = fs::read_to_string(data_dir.join(AGENT_RULES_FILE)) else {
                continue;
            };
            let file: AgentRuleFile = match serde_json::from_str(&contents) {
                Ok(file) => file,
                Err(error) => {
                    let _ = write_agent_rules_ack(&data_dir, None, Some(&error.to_string()));
                    continue;
                }
            };
            let now = chrono::Utc::now();
            let mut rewrite_rules = Vec::new();
            let mut map_rules = Vec::new();
            let mut expiry = std::collections::HashMap::new();
            let mut failed = None;
            for entry in file.rules {
                if let Some(expires_at) = entry.expires_at.as_deref() {
                    let expires_at = match chrono::DateTime::parse_from_rfc3339(expires_at) {
                        Ok(value) => value.with_timezone(&chrono::Utc),
                        Err(error) => {
                            failed = Some(format!("invalid rule expiry: {error}"));
                            break;
                        }
                    };
                    if expires_at <= now {
                        continue;
                    }
                    expiry.insert(
                        entry
                            .rule
                            .get("id")
                            .and_then(|value| value.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        expires_at,
                    );
                }
                match entry.kind.as_str() {
                    "rewrite" => match serde_json::from_value::<RewriteRule>(entry.rule) {
                        Ok(rule) => {
                            rewrite_rules.push((rule, entry.host_lock));
                        }
                        Err(error) => {
                            failed = Some(format!("invalid rewrite rule: {error}"));
                            break;
                        }
                    },
                    "map" => match serde_json::from_value::<MapRule>(entry.rule) {
                        Ok(rule) => map_rules.push((rule, entry.host_lock)),
                        Err(error) => {
                            failed = Some(format!("invalid map rule: {error}"));
                            break;
                        }
                    },
                    _ => {
                        failed = Some("unknown agent rule kind".to_string());
                        break;
                    }
                }
            }
            if let Some(error) = failed {
                let _ = write_agent_rules_ack(&data_dir, Some(file.generation), Some(&error));
                continue;
            }
            let count = rewrite_rules.len() + map_rules.len();
            if applied == Some((file.generation, count)) {
                continue;
            }
            rewrite.publish_rules_atomic_with_rewrite_expiry(
                rewrite_rules,
                map_rules,
                file.generation,
                &expiry,
            );
            applied = Some((file.generation, count));
            let _ = write_agent_rules_ack(&data_dir, Some(file.generation), None);
        }
    });
}

fn write_agent_rules_ack(
    data_dir: &std::path::Path,
    generation: Option<u64>,
    error: Option<&str>,
) -> std::io::Result<()> {
    let contents = serde_json::to_vec(
        &json!({ "generation": generation, "ok": error.is_none(), "error": error }),
    )?;
    fs::write(data_dir.join(AGENT_RULES_APPLIED_FILE), contents)?;
    Ok(())
}

async fn shutdown_signal(agent_controlled: bool) -> std::io::Result<()> {
    let supervisor = async {
        #[cfg(unix)]
        {
            let mut terminate =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            tokio::select! {
                result = tokio::signal::ctrl_c() => result,
                _ = terminate.recv() => Ok(()),
            }
        }
        #[cfg(windows)]
        {
            let mut ctrl_break = tokio::signal::windows::ctrl_break()?;
            tokio::select! {
                result = tokio::signal::ctrl_c() => result,
                _ = ctrl_break.recv() => Ok(()),
            }
        }
    };
    if !agent_controlled {
        return supervisor.await;
    }
    let (closed, receiver) = oneshot::channel();
    std::thread::Builder::new()
        .name("agent-control-stdin".into())
        .spawn(move || {
            use std::io::BufRead;
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                match line {
                    Ok(line) if line.trim() == "stop" => break,
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
            let _ = closed.send(());
        })?;
    tokio::select! {
        result = supervisor => result,
        _ = receiver => Ok(()),
    }
}
