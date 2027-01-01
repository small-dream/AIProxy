use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aiproxy_adb::{prepare_usb_capture, Adb, ReverseCleanupReport, UsbProxySession};
use aiproxy_agent_control::{
    validate_headless_snapshot_limits, validate_published_rule_entry, HeadlessRuleAck,
    HeadlessRuleSnapshot, HEADLESS_MAX_SNAPSHOT_BYTES, RULES_FILE,
};
use aiproxy_capture_store::{
    map_traces_to_rows, proxy_detail_to_row, proxy_summary_to_row, rewrite_traces_to_rows,
    spill_session_bodies_to_disk, ws_message_to_row,
};
use aiproxy_db::{
    body_store::BodyStore, capture_runs, connection::open_database_in, rusqlite::Connection,
    sessions,
};
use aiproxy_mcp::{status::write_headless_status_for_run, AppPaths};
use aiproxy_proxy_core::{
    paired_rule_managers, start_loopback_proxy_server, ws::WsMessageData, CaptureSessionMetadata,
    MapManager, MapRule, ProxyConfig, ProxyManagers, ProxyRuntimeConfig, ProxySessionDetail,
    RewriteManager, RewriteRule, SslProxyingConfig, StartedProxyServer, TlsManager,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use crate::{cert_storage, load_ca, print_json, Result};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);
const HEADLESS_WORKSPACE_ID: &str = "default";
const AGENT_RULE_POLL: Duration = Duration::from_millis(100);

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
        spawn_agent_rule_watcher(paths.data_dir.clone(), run_id.to_owned(), rewrite, map);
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
                item = session_receiver.recv_with_metadata(), if sessions_open => match item {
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
                    if let Ok(session) = session_receiver.try_recv_with_metadata() {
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
    Session(Box<(CaptureSessionMetadata, ProxySessionDetail)>),
    Frame(WsMessageData),
}

pub(crate) fn persist_session(
    db: &Connection,
    bodies: &BodyStore,
    (metadata, mut session): (CaptureSessionMetadata, ProxySessionDetail),
    run_id: &str,
) -> Result<()> {
    spill_session_bodies_to_disk(&mut session, bodies)
        .map_err(|error| format!("store captured body: {error}"))?;
    let summary = proxy_summary_to_row(&session.summary);
    let detail = proxy_detail_to_row(&session, bodies);
    let (rewrites, rewrite_entries) = rewrite_traces_to_rows(
        &summary.id,
        HEADLESS_WORKSPACE_ID,
        &summary.finished_at,
        &session.rewrite_traces,
    );
    let maps = map_traces_to_rows(
        &summary.id,
        HEADLESS_WORKSPACE_ID,
        &summary.finished_at,
        &session.map_traces,
    );
    let evidence = capture_runs::CaptureRuleEvidence {
        rewrites,
        rewrite_entries,
        maps,
        intervention_observed: metadata.rule_intervention,
    };
    capture_runs::upsert_run_session(db, run_id, &summary, &detail, &evidence)?;
    Ok(())
}

fn spawn_agent_rule_watcher(
    data_dir: std::path::PathBuf,
    run_id: String,
    rewrite: Arc<RewriteManager>,
    map: Arc<MapManager>,
) {
    tokio::spawn(async move {
        let mut watcher = AgentRuleWatcher::default();
        loop {
            tokio::time::sleep(AGENT_RULE_POLL).await;
            watcher.poll(&data_dir, &run_id, &rewrite, &map, chrono::Utc::now());
        }
    });
}

#[derive(Default)]
struct AgentRuleWatcher {
    last_seen: u64,
    expiry: std::collections::HashMap<String, chrono::DateTime<chrono::Utc>>,
    pending_ack: Option<HeadlessRuleAck>,
    read_failed: bool,
    last_fingerprint: Option<[u8; 32]>,
    last_parse_failed: bool,
    parse_attempts: u64,
}

impl AgentRuleWatcher {
    fn poll(
        &mut self,
        data_dir: &std::path::Path,
        run_id: &str,
        rewrite: &RewriteManager,
        map: &MapManager,
        now: chrono::DateTime<chrono::Utc>,
    ) {
        let path = data_dir.join(RULES_FILE);
        let read_result = fs::metadata(&path)
            .and_then(|metadata| {
                if metadata.len() > HEADLESS_MAX_SNAPSHOT_BYTES as u64 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "headless rule snapshot exceeds size limit",
                    ))
                } else {
                    Ok(())
                }
            })
            .and_then(|_| fs::read(&path));
        let mut new_ack = false;
        match read_result {
            Ok(bytes) => {
                let fingerprint: [u8; 32] = Sha256::digest(&bytes).into();
                if self.last_fingerprint != Some(fingerprint) {
                    self.last_fingerprint = Some(fingerprint);
                    self.read_failed = false;
                    self.parse_attempts += 1;
                    match serde_json::from_slice::<HeadlessRuleSnapshot>(&bytes) {
                        Ok(file) => {
                            self.last_parse_failed = false;
                            if file.run_id == run_id && file.generation > self.last_seen {
                                self.last_seen = file.generation;
                                let error = self.apply(file, now, rewrite).err();
                                self.pending_ack = Some(HeadlessRuleAck {
                                    run_id: run_id.to_owned(),
                                    generation: self.last_seen,
                                    ok: error.is_none(),
                                    error,
                                });
                                new_ack = true;
                            }
                        }
                        Err(error) => {
                            self.last_parse_failed = true;
                            if !self.read_failed {
                                self.read_failed = true;
                                tracing::warn!(
                                    component = "capture",
                                    event = "agent_rules_read_failed",
                                    %error,
                                );
                            }
                        }
                    }
                } else {
                    self.read_failed = self.last_parse_failed;
                }
            }
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound && !self.read_failed {
                    self.read_failed = true;
                    tracing::warn!(component = "capture", event = "agent_rules_read_failed", %error);
                }
            }
        }

        // Expire the actual active snapshot even if the latest file is missing
        // or rejected. A failed acknowledgement must not disable expiry either.
        self.expire(now, rewrite, map);
        if let Some(ack) = self.pending_ack.take()
            && let Err(error) = ack.write_to(data_dir)
        {
            if new_ack {
                tracing::warn!(
                    component = "capture",
                    event = "agent_rules_ack_retry",
                    generation = ack.generation,
                    %error,
                );
            }
            self.pending_ack = Some(ack);
        }
    }

    fn apply(
        &mut self,
        file: HeadlessRuleSnapshot,
        now: chrono::DateTime<chrono::Utc>,
        rewrite: &RewriteManager,
    ) -> std::result::Result<(), String> {
        validate_headless_snapshot_limits(&file)?;
        let mut rewrite_rules = Vec::new();
        let mut map_rules = Vec::new();
        let mut expiry = std::collections::HashMap::new();
        for entry in file.rules {
            let Some(expires_at) = validate_published_rule_entry(&entry, now)? else {
                continue;
            };
            if expiry.contains_key(&entry.id) {
                return Err(format!("duplicate agent rule id '{}'", entry.id));
            }
            match entry.kind.as_str() {
                "rewrite" => {
                    let rule = serde_json::from_value::<RewriteRule>(entry.rule)
                        .map_err(|error| format!("invalid rewrite rule: {error}"))?;
                    expiry.insert(entry.id.clone(), expires_at);
                    rewrite_rules.push((rule, entry.host_lock));
                }
                "map" => {
                    let rule = serde_json::from_value::<MapRule>(entry.rule)
                        .map_err(|error| format!("invalid map rule: {error}"))?;
                    expiry.insert(entry.id.clone(), expires_at);
                    map_rules.push((rule, entry.host_lock));
                }
                _ => return Err("unknown agent rule kind".into()),
            }
        }
        rewrite.publish_rules_atomic_with_rewrite_expiry(
            rewrite_rules,
            map_rules,
            file.generation,
            &expiry,
        );
        self.expiry = expiry;
        Ok(())
    }

    fn expire(
        &mut self,
        now: chrono::DateTime<chrono::Utc>,
        rewrite: &RewriteManager,
        map: &MapManager,
    ) {
        let count = self.expiry.len();
        self.expiry.retain(|_, expires_at| *expires_at > now);
        if self.expiry.len() == count {
            return;
        }
        let mut rewrite_rules = rewrite.list_rules_with_host_locks();
        let mut map_rules = map.list_rules_with_host_locks();
        rewrite_rules.retain(|(rule, _)| self.expiry.contains_key(&rule.id));
        map_rules.retain(|(rule, _)| self.expiry.contains_key(&rule.id));
        rewrite.publish_rules_atomic_with_rewrite_expiry(
            rewrite_rules,
            map_rules,
            rewrite.runtime_generation(),
            &self.expiry,
        );
    }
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

#[cfg(test)]
mod agent_rule_tests {
    use std::path::Path;

    use aiproxy_agent_control::{HeadlessRuleEntry, RULES_APPLIED_FILE};
    use aiproxy_proxy_core::evaluate_offline;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use chrono::{DateTime, Utc};

    use super::*;

    fn map_rule(id: &str, expires_at: DateTime<Utc>) -> HeadlessRuleEntry {
        HeadlessRuleEntry {
            id: id.to_owned(),
            kind: "map".into(),
            host_lock: None,
            expires_at: expires_at.to_rfc3339(),
            rule: json!({
                "id": id, "enabled": true, "mode": "local", "name": id,
                "preservePath": false, "preserveQuery": false, "priority": 100,
                "sourcePattern": "https://example.test/data", "targetValue": id,
                "matchType": "wildcard", "workspaceId": "default"
            }),
        }
    }

    fn stage(dir: &Path, run_id: &str, generation: u64, entry: HeadlessRuleEntry) {
        stage_rules(dir, run_id, generation, vec![entry]);
    }

    fn stage_rules(dir: &Path, run_id: &str, generation: u64, rules: Vec<HeadlessRuleEntry>) {
        let file = HeadlessRuleSnapshot {
            run_id: run_id.into(),
            generation,
            rules,
        };
        fs::write(dir.join(RULES_FILE), serde_json::to_vec(&file).unwrap()).unwrap();
    }

    fn rewrite_rule(id: &str, expires_at: DateTime<Utc>) -> HeadlessRuleEntry {
        HeadlessRuleEntry {
            id: id.to_owned(),
            kind: "rewrite".into(),
            host_lock: None,
            expires_at: expires_at.to_rfc3339(),
            rule: json!({
                "id": id, "enabled": true, "name": id, "note": null, "priority": 100,
                "workspaceId": "default", "rewriteType": "header", "payload": null,
                "actions": [{
                    "rewriteType": "header",
                    "payload": {
                        "headerName": "X-Headless", "operation": "set",
                        "target": "response", "value": "ok"
                    }
                }],
                "match": {
                    "methods": ["GET"], "stage": "response",
                    "urlPattern": "https://example.test/data", "matchType": "wildcard"
                }
            }),
        }
    }

    fn acknowledgement(dir: &Path) -> HeadlessRuleAck {
        serde_json::from_slice(&fs::read(dir.join(RULES_APPLIED_FILE)).unwrap()).unwrap()
    }

    #[test]
    fn failed_ack_write_is_retried_for_the_same_applied_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        let target = dir.path().join(RULES_APPLIED_FILE);
        fs::create_dir(&target).unwrap();
        let expires = now + chrono::Duration::minutes(1);
        stage(dir.path(), "run", 1, map_rule("A", expires));
        watcher.poll(dir.path(), "run", &rewrite, &map, now);
        assert_eq!(map.list_rules()[0].id, "A");
        assert!(watcher.pending_ack.is_some());

        fs::rename(&target, dir.path().join("unblocked")).unwrap();
        watcher.poll(dir.path(), "run", &rewrite, &map, now);

        let ack = acknowledgement(dir.path());
        assert!(ack.ok);
        assert_eq!(ack.run_id, "run");
        assert_eq!(ack.generation, map.runtime_generation());
        assert!(watcher.pending_ack.is_none());
        assert_eq!(
            watcher.parse_attempts, 1,
            "ACK retry on an unchanged file must not re-parse it"
        );
    }

    #[test]
    fn same_count_replacement_supersedes_an_unacknowledged_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        let expires = now + chrono::Duration::minutes(1);
        let target = dir.path().join(RULES_APPLIED_FILE);
        fs::create_dir(&target).unwrap();
        stage(dir.path(), "run", 1, map_rule("A", expires));
        watcher.poll(dir.path(), "run", &rewrite, &map, now);
        fs::rename(&target, dir.path().join("unblocked")).unwrap();
        let file = dir.path().join("B.txt");
        fs::write(&file, b"replacement").unwrap();
        let mut replacement = map_rule("B", expires);
        replacement.rule["targetValue"] = json!(file);

        stage(dir.path(), "run", 3, replacement);
        watcher.poll(dir.path(), "run", &rewrite, &map, now);

        let ack = acknowledgement(dir.path());
        assert!(ack.ok);
        assert_eq!(ack.generation, 3);
        assert_eq!(map.runtime_generation(), 3);
        assert_eq!(map.list_rules()[0].id, "B");
        let request = serde_json::from_value(json!({
            "workspaceId": "default",
            "request": {"method": "GET", "url": "https://example.test/data"}
        }))
        .unwrap();
        let response = evaluate_offline(request, rewrite, map).unwrap();
        assert_eq!(
            response.response_body_base64,
            STANDARD.encode(b"replacement")
        );
    }

    #[test]
    fn stale_or_foreign_snapshots_cannot_replace_current_rules() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        let expires = now + chrono::Duration::minutes(1);
        stage(dir.path(), "run", 2, map_rule("current", expires));
        watcher.poll(dir.path(), "run", &rewrite, &map, now);

        for (run_id, generation) in [("run", 1), ("run", 2), ("other", 3)] {
            stage(dir.path(), run_id, generation, map_rule("stale", expires));
            watcher.poll(dir.path(), "run", &rewrite, &map, now);

            assert_eq!(map.list_rules()[0].id, "current");
            assert_eq!(acknowledgement(dir.path()).generation, 2);
        }
    }

    #[test]
    fn rejected_snapshot_does_not_prevent_expiry_of_the_active_rule() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        let expires = now + chrono::Duration::seconds(1);
        stage(dir.path(), "run", 1, map_rule("A", expires));
        watcher.poll(dir.path(), "run", &rewrite, &map, now);
        let mut malformed = map_rule("B", expires);
        malformed.kind = "unknown".into();
        stage(dir.path(), "run", 2, malformed);
        watcher.poll(dir.path(), "run", &rewrite, &map, now);
        let ack = acknowledgement(dir.path());
        assert!(!ack.ok);
        assert_eq!(ack.generation, 2);
        assert_eq!(map.list_rules()[0].id, "A");

        watcher.poll(dir.path(), "run", &rewrite, &map, expires);

        assert!(map.list_rules().is_empty());
        assert_eq!(map.runtime_generation(), 1);
        assert!(!acknowledgement(dir.path()).ok);
    }

    #[test]
    fn unchanged_snapshot_skips_reparse_but_still_expires_and_handles_new_generation() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        let expires = now + chrono::Duration::seconds(1);
        stage(dir.path(), "run", 1, map_rule("A", expires));
        watcher.poll(dir.path(), "run", &rewrite, &map, now);
        assert_eq!(watcher.parse_attempts, 1);
        assert_eq!(map.list_rules()[0].id, "A");

        watcher.poll(
            dir.path(),
            "run",
            &rewrite,
            &map,
            now + chrono::Duration::milliseconds(500),
        );
        assert_eq!(watcher.parse_attempts, 1);
        assert_eq!(map.list_rules()[0].id, "A");

        watcher.poll(dir.path(), "run", &rewrite, &map, expires);
        assert_eq!(watcher.parse_attempts, 1);
        assert!(map.list_rules().is_empty());
        assert_eq!(map.runtime_generation(), 1);

        stage(
            dir.path(),
            "run",
            2,
            map_rule("B", now + chrono::Duration::minutes(1)),
        );
        watcher.poll(dir.path(), "run", &rewrite, &map, expires);
        assert_eq!(watcher.parse_attempts, 2);
        assert_eq!(map.list_rules()[0].id, "B");
        assert_eq!(acknowledgement(dir.path()).generation, 2);
    }

    #[test]
    fn unchanged_malformed_snapshot_is_parsed_once() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        fs::write(dir.path().join(RULES_FILE), b"not json").unwrap();

        watcher.poll(dir.path(), "run", &rewrite, &map, now);
        watcher.poll(dir.path(), "run", &rewrite, &map, now);

        assert_eq!(watcher.parse_attempts, 1);
        assert!(watcher.read_failed);
        assert!(map.list_rules().is_empty());
    }

    #[test]
    fn invalid_snapshot_entries_are_rejected_as_a_whole() {
        let now = Utc::now();
        let expires = now + chrono::Duration::minutes(1);
        let cases: Vec<(&str, HeadlessRuleEntry, &str)> = vec![
            (
                "invalid expiry",
                HeadlessRuleEntry {
                    expires_at: "not-a-timestamp".into(),
                    ..map_rule("A", expires)
                },
                "invalid rule expiry",
            ),
            (
                "id mismatch",
                HeadlessRuleEntry {
                    rule: json!({
                        "id": "other", "enabled": true, "mode": "local", "name": "A",
                        "preservePath": false, "preserveQuery": false, "priority": 100,
                        "sourcePattern": "https://example.test/data", "targetValue": "A",
                        "matchType": "wildcard", "workspaceId": "default"
                    }),
                    ..map_rule("A", expires)
                },
                "agent rule id mismatch",
            ),
            (
                "map remote capability",
                HeadlessRuleEntry {
                    rule: {
                        let mut rule = map_rule("A", expires).rule;
                        rule["mode"] = json!("remote");
                        rule
                    },
                    ..map_rule("A", expires)
                },
                "headless map rules must use local mode",
            ),
            (
                "host lock mismatch",
                HeadlessRuleEntry {
                    host_lock: Some("other.test".into()),
                    ..map_rule("A", expires)
                },
                "hostLock does not match",
            ),
            (
                "invalid map rule",
                HeadlessRuleEntry {
                    rule: {
                        let mut rule = map_rule("A", expires).rule;
                        rule.as_object_mut().unwrap().remove("enabled");
                        rule
                    },
                    ..map_rule("A", expires)
                },
                "invalid map rule",
            ),
            (
                "unsupported rewrite stage",
                HeadlessRuleEntry {
                    rule: {
                        let mut rule = rewrite_rule("A", expires).rule;
                        rule["match"]["stage"] = json!("request");
                        rule
                    },
                    ..rewrite_rule("A", expires)
                },
                "response stage",
            ),
        ];

        for (label, entry, expected_error) in cases {
            let dir = tempfile::tempdir().unwrap();
            let (rewrite, map) = paired_rule_managers();
            let mut watcher = AgentRuleWatcher::default();
            stage(dir.path(), "run", 1, entry);

            watcher.poll(dir.path(), "run", &rewrite, &map, now);

            let ack = acknowledgement(dir.path());
            assert!(!ack.ok, "{label}: snapshot must be rejected");
            assert!(
                ack.error
                    .as_deref()
                    .is_some_and(|error| error.contains(expected_error)),
                "{label}: unexpected error {:?}",
                ack.error
            );
            assert!(map.list_rules().is_empty(), "{label}: no partial publish");
            assert!(
                rewrite.list_rules().is_empty(),
                "{label}: no partial publish"
            );
        }
    }

    #[test]
    fn natural_expiry_is_ignored_while_valid_entries_publish() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        let valid = now + chrono::Duration::minutes(1);
        stage_rules(
            dir.path(),
            "run",
            1,
            vec![
                map_rule("expired", now - chrono::Duration::seconds(1)),
                map_rule("active", valid),
            ],
        );

        watcher.poll(dir.path(), "run", &rewrite, &map, now);

        let ack = acknowledgement(dir.path());
        assert!(ack.ok);
        assert_eq!(map.list_rules().len(), 1);
        assert_eq!(map.list_rules()[0].id, "active");
        assert_eq!(watcher.parse_attempts, 1);
    }

    #[test]
    fn valid_response_rewrite_snapshot_with_matching_host_lock_publishes() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        let mut entry = rewrite_rule("R", now + chrono::Duration::minutes(1));
        entry.host_lock = Some("example.test".into());
        stage(dir.path(), "run", 1, entry);

        watcher.poll(dir.path(), "run", &rewrite, &map, now);

        let ack = acknowledgement(dir.path());
        assert!(ack.ok, "unexpected rejection: {:?}", ack.error);
        assert_eq!(rewrite.list_rules().len(), 1);
        assert_eq!(rewrite.list_rules()[0].id, "R");
    }

    #[test]
    fn duplicate_active_rule_ids_and_excess_received_rules_are_rejected() {
        let now = Utc::now();
        let expires = now + chrono::Duration::minutes(1);

        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        stage_rules(
            dir.path(),
            "run",
            1,
            vec![map_rule("A", expires), map_rule("A", expires)],
        );
        watcher.poll(dir.path(), "run", &rewrite, &map, now);
        let ack = acknowledgement(dir.path());
        assert!(!ack.ok);
        assert!(ack.error.unwrap().contains("duplicate agent rule id"));
        assert!(map.list_rules().is_empty());

        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let too_many = (0..=aiproxy_agent_control::HEADLESS_MAX_RULES)
            .map(|index| map_rule(&format!("R{index}"), expires))
            .collect();
        stage_rules(dir.path(), "run", 1, too_many);
        watcher.poll(dir.path(), "run", &rewrite, &map, now);
        let ack = acknowledgement(dir.path());
        assert!(!ack.ok);
        assert!(ack.error.unwrap().contains("maximum rule count"));
        assert!(map.list_rules().is_empty());
    }

    #[test]
    fn expired_same_id_rule_is_fully_rebuilt_by_a_new_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let (rewrite, map) = paired_rule_managers();
        let mut watcher = AgentRuleWatcher::default();
        let now = Utc::now();
        let expires = now + chrono::Duration::seconds(1);
        let old_file = dir.path().join("old.txt");
        fs::write(&old_file, b"old body").unwrap();
        let mut old = map_rule("A", expires);
        old.rule["targetValue"] = json!(old_file);
        stage(dir.path(), "run", 1, old);
        watcher.poll(dir.path(), "run", &rewrite, &map, now);

        watcher.poll(dir.path(), "run", &rewrite, &map, expires);
        assert!(map.list_rules().is_empty());

        let new_file = dir.path().join("new.txt");
        fs::write(&new_file, b"new body").unwrap();
        let mut rebuilt = map_rule("A", now + chrono::Duration::minutes(1));
        rebuilt.rule["targetValue"] = json!(new_file);
        stage(dir.path(), "run", 2, rebuilt);
        watcher.poll(dir.path(), "run", &rewrite, &map, expires);

        assert_eq!(map.list_rules().len(), 1);
        assert_eq!(map.list_rules()[0].id, "A");
        let ack = acknowledgement(dir.path());
        assert!(ack.ok);
        assert_eq!(ack.generation, 2);
        let request = serde_json::from_value(json!({
            "workspaceId": "default",
            "request": {"method": "GET", "url": "https://example.test/data"}
        }))
        .unwrap();
        let response = evaluate_offline(request, rewrite, map).unwrap();
        assert_eq!(response.response_body_base64, STANDARD.encode(b"new body"));
    }
}
