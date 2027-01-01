//! Application bootstrap: state management, proxy lifecycle, and coordination.
//!
//! This module owns the `AppState` struct and the top-level glue that ties
//! together persistence ([repository]), caching ([cache]), data conversion
//! ([converters]), and frontend event emission ([events]).
//!
//! Heavy persistence work (body spill, SQLite writes, trace persistence) lives
//! in [repository]; in-memory session caching and LRU eviction live in [cache].

mod cache;
pub(crate) mod converters;
mod encrypted_tunnels;
mod events;
pub(crate) mod lock_recovery;
mod repository;
pub(crate) mod session_detail_errors;

use cache::SessionCache;
use converters::{
    breakpoint_row_to_rule, detail_row_to_proxy, dns_mapping_row_to_rule, map_row_to_rule,
    rewrite_row_to_rule, script_row_to_rule, throttle_row_to_profile, throttle_row_to_rule,
    workspace_row_to_data,
};
use encrypted_tunnels::{
    merge_clear_rollback_snapshot, EncryptedTunnelCache, EncryptedTunnelClearState,
};
use events::{
    emit_encrypted_tunnel_upsert, emit_encrypted_tunnels_removed, emit_session_completed,
    emit_session_remove, emit_session_upsert, emit_sessions_clear_committed, emit_sessions_cleared,
    emit_sessions_removed, emit_sessions_restored, emit_ws_message, SessionCompletedPayload,
};
use repository::{DeleteSessionsStorageResult, PersistedSessionOutcome, Repository};

pub use repository::SessionCompletionRecord;

use aiproxy_proxy_core::{
    format_timestamp, paired_rule_managers, BreakpointManager, CaptureReceiver, DnsManager,
    EncryptedTunnelSummary, MapManager, ProxyServerHandle, ProxySessionDetail, ProxySessionSummary,
    RewriteManager, ScriptManager, ThrottleManager, TlsManager,
};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};
use tauri::async_runtime::JoinHandle;

use crate::agent_rules::AgentRuleRegistry;
use crate::system_proxy::SystemProxySnapshot;
use crate::workspace::WorkspaceManager;

pub(crate) const SESSION_BATCH_SIZE: usize = 50;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Snapshot of the certificate state for the frontend.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificateStateSnapshot {
    pub cert_path: Option<String>,
    pub fingerprint: Option<String>,
    pub trusted: bool,
    pub platform: String,
    /// True when the platform trust probe failed (O-2). `trusted` is then
    /// `false` only as a conservative default and must not be presented as an
    /// explicit "not trusted" state or trigger a re-install prompt.
    pub trust_check_failed: bool,
    /// Why the trust probe failed (only set when `trust_check_failed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapStatus {
    pub active_workspace_id: Option<String>,
    pub port: u16,
    pub running: bool,
    pub ssl_enabled: bool,
    pub http2_enabled: bool,
    pub system_proxy_enabled: bool,
    pub started_at: Option<String>,
    pub system_proxy_recovery_warning: Option<String>,
    pub launch_source: String,
}

impl Default for BootstrapStatus {
    fn default() -> Self {
        Self {
            active_workspace_id: Some("default".to_string()),
            port: 8888,
            running: false,
            ssl_enabled: true,
            http2_enabled: true,
            system_proxy_enabled: false,
            started_at: None,
            system_proxy_recovery_warning: None,
            launch_source: "user".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearSessionsResult {
    pub deleted_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionsResult {
    pub deleted_count: usize,
    pub missing_session_ids: Vec<String>,
}

/// Test-only record of session lifecycle event emissions. The production path
/// only emits through a real `tauri::AppHandle`; bootstrap tests run without the
/// Tauri runtime, so AppState's event wrappers append here (under `cfg(test)`)
/// before handing off to the handle when one exists. This lets tests assert the
/// ordering between a storage commit and a UI removal without constructing a
/// real app.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SessionEventRecord {
    SessionUpsert(String),
    SessionRemove(String),
    SessionsRemoved(Vec<String>),
    SessionsClearCommitted,
    SessionCompleted { session_id: String, sequence: i64 },
}

#[derive(Debug)]
pub struct RuntimeHandles {
    pub collector_handle: JoinHandle<()>,
    pub proxy_server_handle: ProxyServerHandle,
}

#[derive(Debug, PartialEq, Eq)]
enum PendingCapture {
    Retained,
    Deleted,
}

#[derive(Debug, Default)]
struct PendingCaptures {
    // The collector owns these ids from pending admission through terminal
    // processing, including time spent waiting for the lifecycle lock.
    ids: HashMap<String, PendingCapture>,
}

impl PendingCaptures {
    fn remember_removals(&mut self, removed: Vec<ProxySessionSummary>) {
        for summary in removed {
            if let Some(state) = self.ids.get_mut(&summary.id) {
                *state = PendingCapture::Deleted;
            }
        }
    }

    fn accepts(&mut self, detail: &ProxySessionDetail) -> bool {
        if detail.summary.status_code != 0
            || detail.failure.is_some()
            || detail.summary.failure.is_some()
        {
            self.ids.remove(&detail.id) != Some(PendingCapture::Deleted)
        } else {
            matches!(
                self.ids
                    .entry(detail.id.clone())
                    .or_insert(PendingCapture::Retained),
                PendingCapture::Retained
            )
        }
    }
}

// ---------------------------------------------------------------------------
// AppState
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct AppState {
    runtime: Mutex<Option<RuntimeHandles>>,
    cache: SessionCache,
    status: Mutex<BootstrapStatus>,
    system_proxy_snapshot: Mutex<Option<SystemProxySnapshot>>,
    // M17: serializes enable/disable/restart of the system proxy so overlapping
    // IPC calls (menu toggle + stop_proxy, double-click, etc.) cannot interleave
    // and desynchronize the captured snapshot from the actually-applied state.
    // Held for the whole operation; the platform calls are blocking either way.
    system_proxy_op_lock: Arc<tokio::sync::Mutex<()>>,
    // P2-17: serializes the whole proxy start/stop lifecycle, not just the
    // system-proxy epilogue. Without it a stop that lands between "take the old
    // runtime" and "install the new one" during a start was silently dropped:
    // `stop_proxy_impl` saw no runtime, returned success, and the start then set
    // `running = true` — leaving the UI reporting a live proxy with no listener
    // (or, in the other interleaving, a listener with `running = false`).
    // Lock order: certificate_op_lock → proxy_op_lock → system_proxy_op_lock.
    proxy_op_lock: tokio::sync::Mutex<()>,
    // Serialize CA mutations without reserving the listener during trust probes.
    certificate_op_lock: tokio::sync::Mutex<()>,
    tls_manager: Mutex<Option<Arc<TlsManager>>>,
    cert_status_cache: Mutex<Option<CertificateStateSnapshot>>,
    breakpoint_manager: Arc<BreakpointManager>,
    rewrite_manager: Arc<RewriteManager>,
    map_manager: Arc<MapManager>,
    agent_rule_registry: Arc<AgentRuleRegistry>,
    script_manager: Arc<ScriptManager>,
    throttle_manager: Arc<ThrottleManager>,
    dns_manager: Arc<DnsManager>,
    workspace_manager: Arc<WorkspaceManager>,
    app_handle: Mutex<Option<tauri::AppHandle>>,
    focused_hosts: Mutex<HashSet<String>>,
    // Serializes all automation writes from both the UI and Agent control.
    // A single lock is intentionally stricter than per-scope locking: it
    // guarantees a change set never interleaves with a UI save while the
    // first version only publishes Rewrite and Map rules.
    automation_mutation_lock: tokio::sync::Mutex<()>,
    automation_asset_root: PathBuf,
    // Serialize persistence and destructive session operations so an older
    // in-flight upsert cannot emit after clear/delete has completed.
    session_lifecycle_lock: Arc<tokio::sync::Mutex<()>>,
    // A stopped collector can release its pending ids without waiting for
    // an unrelated SQLite clear. Never hold this mutex across storage I/O.
    pending_captures: Mutex<PendingCaptures>,
    session_generation: AtomicU64,
    encrypted_tunnels: EncryptedTunnelCache,
    grpc_client_calls: aiproxy_proxy_core::GrpcClientManager,
    // Cutoff, plus the bounded set of updates received for pre-clear tunnels
    // while a session clear is waiting on SQLite. Both are guarded together so
    // the collector and clear/rollback cannot interleave.
    encrypted_tunnel_clear: Mutex<EncryptedTunnelClearState>,
    repository: Repository,
    #[cfg(test)]
    session_events: Mutex<Vec<SessionEventRecord>>,
}

/// Startup rule loading used to be `if let Ok(rows)`, so one unreadable row
/// silently left the whole category empty (P1-9). Keep failing open, but make
/// the failure visible in the log with the dataset name.
fn log_startup_load_failure(dataset: &'static str, error: &aiproxy_db::DbError) {
    tracing::error!(
        component = "desktop.bootstrap",
        event = "startup_load_failed",
        dataset = %dataset,
        error = %error,
        "startup_load_failed"
    );
}

impl AppState {
    pub fn new(
        db: Arc<Mutex<aiproxy_db::rusqlite::Connection>>,
        body_store: Arc<aiproxy_db::body_store::BodyStore>,
    ) -> Self {
        let (rewrite_manager, map_manager) = paired_rule_managers();
        let agent_data_dir = body_store
            .base_dir()
            .parent()
            .unwrap_or_else(|| body_store.base_dir())
            .to_path_buf();
        let agent_rule_registry = Arc::new(AgentRuleRegistry::new(
            Arc::clone(&rewrite_manager),
            Arc::clone(&map_manager),
            agent_data_dir,
        ));
        let automation_asset_root = body_store
            .base_dir()
            .parent()
            .unwrap_or_else(|| body_store.base_dir())
            .join("automation-assets");
        let state = Self {
            runtime: Mutex::new(None),
            cache: SessionCache::new(),
            status: Mutex::new(BootstrapStatus::default()),
            system_proxy_snapshot: Mutex::new(None),
            system_proxy_op_lock: Arc::new(tokio::sync::Mutex::new(())),
            proxy_op_lock: tokio::sync::Mutex::new(()),
            certificate_op_lock: tokio::sync::Mutex::new(()),
            tls_manager: Mutex::new(None),
            cert_status_cache: Mutex::new(None),
            breakpoint_manager: Arc::new(BreakpointManager::new()),
            rewrite_manager,
            map_manager,
            agent_rule_registry,
            script_manager: Arc::new(ScriptManager::new()),
            throttle_manager: Arc::new(ThrottleManager::new()),
            dns_manager: Arc::new(DnsManager::new()),
            workspace_manager: Arc::new(WorkspaceManager::new()),
            app_handle: Mutex::new(None),
            focused_hosts: Mutex::new(HashSet::new()),
            automation_mutation_lock: tokio::sync::Mutex::new(()),
            automation_asset_root,
            session_lifecycle_lock: Arc::new(tokio::sync::Mutex::new(())),
            pending_captures: Mutex::new(PendingCaptures::default()),
            session_generation: AtomicU64::new(0),
            encrypted_tunnels: EncryptedTunnelCache::new(),
            grpc_client_calls: aiproxy_proxy_core::GrpcClientManager::default(),
            encrypted_tunnel_clear: Mutex::new(EncryptedTunnelClearState::default()),
            repository: Repository::new(db, body_store),
            #[cfg(test)]
            session_events: Mutex::new(Vec::new()),
        };

        state.init_from_db();
        state
    }

    // ── initialisation ──────────────────────────────────────────────

    /// Clear all session data from SQLite and BodyStore.
    /// Used at startup and shutdown to ensure no session data persists across restarts.
    pub fn clear_session_storage(&self) {
        self.repository.clear_all_sessions();
    }

    /// Load all persisted data from SQLite into the in-memory managers.
    fn init_from_db(&self) {
        self.repository.cleanup_stale_body_gc_dirs();
        self.clear_session_storage();

        let conn = self.repository.lock_or_recover("startup_load");

        match aiproxy_db::workspaces::load_all_workspaces(&conn) {
            Ok(rows) if !rows.is_empty() => {
                self.workspace_manager
                    .set_workspaces(rows.into_iter().map(workspace_row_to_data).collect());
            }
            Ok(_) => {}
            Err(error) => {
                // The synthetic default is only valid for a confirmed empty table.
                self.workspace_manager.set_workspaces(Vec::new());
                log_startup_load_failure("workspaces", &error);
            }
        }
        match aiproxy_db::rules::load_all_rewrite_rules(&conn) {
            Ok(rows) => self
                .rewrite_manager
                .set_rules(rows.into_iter().map(rewrite_row_to_rule).collect()),
            Err(error) => log_startup_load_failure("rewrite_rules", &error),
        }
        match aiproxy_db::rules::load_all_map_rules(&conn) {
            Ok(rows) => self
                .map_manager
                .set_rules(rows.into_iter().map(map_row_to_rule).collect()),
            Err(error) => log_startup_load_failure("map_rules", &error),
        }
        match aiproxy_db::rules::load_all_script_rules(&conn) {
            Ok(rows) => self
                .script_manager
                .set_rules(rows.into_iter().map(script_row_to_rule).collect()),
            Err(error) => log_startup_load_failure("script_rules", &error),
        }
        match aiproxy_db::rules::load_all_throttle_profiles(&conn) {
            Ok(rows) => self
                .throttle_manager
                .set_profiles(rows.into_iter().map(throttle_row_to_profile).collect()),
            Err(error) => log_startup_load_failure("throttle_profiles", &error),
        }
        match aiproxy_db::rules::load_all_throttle_rules(&conn) {
            Ok(rows) => self
                .throttle_manager
                .set_rules(rows.into_iter().map(throttle_row_to_rule).collect()),
            Err(error) => log_startup_load_failure("throttle_rules", &error),
        }
        match aiproxy_db::rules::load_breakpoint_rules(&conn) {
            Ok(rows) => self
                .breakpoint_manager
                .set_rules(rows.into_iter().map(breakpoint_row_to_rule).collect()),
            Err(error) => log_startup_load_failure("breakpoint_rules", &error),
        }
        match aiproxy_db::rules::load_all_dns_mappings(&conn) {
            Ok(rows) => self
                .dns_manager
                .set_rules(rows.into_iter().map(dns_mapping_row_to_rule).collect()),
            Err(error) => log_startup_load_failure("dns_mappings", &error),
        }
    }

    // ── status ──────────────────────────────────────────────────────

    pub fn read_status(&self) -> BootstrapStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_launch_source(&self, source: impl Into<String>) {
        self.status
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .launch_source = source.into();
    }

    pub fn read_sessions(&self) -> Vec<ProxySessionSummary> {
        self.cache.read_summaries()
    }

    // ── encrypted tunnels ──────────────────────────────────────────

    pub fn read_encrypted_tunnels(&self) -> Vec<EncryptedTunnelSummary> {
        self.encrypted_tunnels.read_all()
    }

    /// Apply one tunnel snapshot and mirror the result to the frontend: one
    /// `encrypted-tunnel-upsert` plus, when the retention cap evicted records,
    /// one `encrypted-tunnels-removed` batch.
    pub fn apply_encrypted_tunnel_update(&self, update: EncryptedTunnelSummary) {
        // Hold the clear-state lock across the cache insert and event emit: a
        // clear updates the cutoff and empties the cache under the same lock,
        // so the clear event is always ordered before any accepted update.
        let mut clear = self
            .encrypted_tunnel_clear
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !clear.cutoff.is_empty() && update.started_at < clear.cutoff {
            if let Some(pending_updates) = clear.pending_updates.as_mut() {
                // A clear is in flight. Keep the latest per-tunnel snapshot so
                // a failed DB clear can restore terminal states and bytes seen
                // during the delete instead of reverting to the stale snapshot.
                pending_updates.insert(update.id.clone(), update);
                return;
            }
            tracing::debug!(
                component = "desktop.sessions",
                event = "encrypted_tunnel_update_dropped",
                reason = "started_before_clear_cutoff",
                "encrypted_tunnel_update_dropped"
            );
            return;
        }
        let outcome = self.encrypted_tunnels.apply(update, &clear.cutoff);
        if !outcome.accepted {
            tracing::debug!(
                component = "desktop.sessions",
                event = "encrypted_tunnel_update_dropped",
                reason = "connection_id_was_evicted",
                "encrypted_tunnel_update_dropped"
            );
            return;
        }

        // Keep the clear-state guard until the event is emitted: a clear running
        // concurrently waits for this guard, so it cannot clear the cache and
        // then let this upsert reach the frontend afterwards.
        if let Some(handle) = self.read_app_handle() {
            if let Some(summary) = outcome.upserted {
                emit_encrypted_tunnel_upsert(&handle, summary);
            }
            if !outcome.removed.is_empty() {
                tracing::warn!(
                    component = "desktop.sessions",
                    event = "encrypted_tunnel_evicted",
                    evicted_count = outcome.removed.len(),
                    "encrypted tunnel cache cap reached; oldest finished tunnels were recycled"
                );
                emit_encrypted_tunnels_removed(&handle, outcome.removed);
            }
        }
    }

    /// Optimistically clear tunnels for a session clear and remember the cutoff
    /// so already-queued updates cannot resurrect them. The `sessions-cleared`
    /// event is emitted while holding the guard so every accepted post-cutoff
    /// upsert is guaranteed to reach the frontend after the clear event.
    fn clear_encrypted_tunnels_for_clear(
        &self,
        import_cutoff: Option<u64>,
    ) -> (Vec<EncryptedTunnelSummary>, String) {
        let mut clear = self
            .encrypted_tunnel_clear
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous_cutoff = clear.cutoff.clone();
        let next_cutoff = format_timestamp(chrono::Utc::now());
        clear.cutoff = next_cutoff.clone();
        clear.pending_updates = Some(HashMap::new());
        let snapshot = self.encrypted_tunnels.clear();
        if let Some(handle) = self.read_app_handle() {
            emit_sessions_cleared(&handle, &next_cutoff, import_cutoff);
        }
        (snapshot, previous_cutoff)
    }

    fn discard_encrypted_clear_pending(&self) {
        let mut clear = self
            .encrypted_tunnel_clear
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        clear.pending_updates = None;
    }

    fn restore_encrypted_tunnels(
        &self,
        snapshot: Vec<EncryptedTunnelSummary>,
        previous_cutoff: String,
    ) {
        let mut clear = self
            .encrypted_tunnel_clear
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let pending_updates = clear.pending_updates.take().unwrap_or_default();
        clear.cutoff = previous_cutoff;
        let rollback_snapshot = merge_clear_rollback_snapshot(snapshot, pending_updates);
        let (restored, removed) = self.encrypted_tunnels.restore(rollback_snapshot);
        drop(clear);
        if let Some(handle) = self.read_app_handle() {
            for summary in restored {
                emit_encrypted_tunnel_upsert(&handle, summary);
            }
            if !removed.is_empty() {
                tracing::warn!(
                    component = "desktop.sessions",
                    event = "encrypted_tunnel_evicted",
                    evicted_count = removed.len(),
                    "encrypted tunnel cache cap reached while restoring after a failed clear"
                );
                emit_encrypted_tunnels_removed(&handle, removed);
            }
        }
    }

    /// Stop the capture statistic when the proxy shuts down: active tunnels can
    /// never reach a terminal state afterwards, so report them as interrupted
    /// with their forwarded bytes preserved.
    pub fn interrupt_active_encrypted_tunnels(&self) {
        let finished_at = format_timestamp(chrono::Utc::now());
        let changed = self.encrypted_tunnels.mark_active_interrupted(&finished_at);
        if changed.is_empty() {
            return;
        }
        tracing::info!(
            component = "desktop.sessions",
            event = "encrypted_tunnels_interrupted",
            count = changed.len(),
            "encrypted_tunnels_interrupted"
        );
        if let Some(handle) = self.read_app_handle() {
            for summary in changed {
                emit_encrypted_tunnel_upsert(&handle, summary);
            }
        }
    }

    /// Test-only: shrink the summary cache cap so eviction is reachable without
    /// materialising 15 000 sessions.
    #[cfg(test)]
    pub(crate) fn set_summary_max_for_tests(&self, summary_max: usize) {
        self.cache.set_summary_max_for_tests(summary_max);
    }

    pub(crate) fn session_generation(&self) -> u64 {
        self.session_generation.load(Ordering::Acquire)
    }

    fn pending_captures(&self) -> std::sync::MutexGuard<'_, PendingCaptures> {
        self.pending_captures
            .lock()
            .unwrap_or_else(|e| lock_recovery::recover_guard(e, "pending_captures"))
    }

    /// Called between joining the old collector and starting a replacement.
    /// No terminal can still arrive for a deleted id from that listener.
    pub(crate) fn release_stopped_capture_removals(&self) {
        *self.pending_captures() = PendingCaptures::default();
    }

    // ── session detail ──────────────────────────────────────────────

    pub fn read_session_detail(
        &self,
        session_id: &str,
    ) -> Result<Option<ProxySessionDetail>, String> {
        self.cache.get_or_load_detail(session_id, || {
            tracing::debug!(
                component = "desktop.sessions",
                event = "session_detail_memory_cache_miss",
                session_id = %session_id,
                "session_detail_memory_cache_miss"
            );
            let Some((row, summary)) = self.repository.load_session_snapshot_for_ipc(session_id)?
            else {
                return Ok(None);
            };
            detail_row_to_proxy(&row, summary, self.repository.body_store().as_ref())
                .map(Some)
                .inspect_err(|error| {
                    tracing::error!(
                        component = "desktop.sessions",
                        event = "session_detail_row_decode_failed",
                        session_id = %session_id,
                        error = %error,
                        "session_detail_row_decode_failed"
                    );
                })
        })
    }

    // ── session lifecycle ───────────────────────────────────────────

    pub async fn clear_sessions(&self) -> Result<ClearSessionsResult, String> {
        self.clear_sessions_with_import_cutoff(None).await
    }

    pub(crate) async fn clear_sessions_with_import_cutoff(
        &self,
        import_cutoff: Option<u64>,
    ) -> Result<ClearSessionsResult, String> {
        let started = Instant::now();
        let lock_started = Instant::now();
        let _lifecycle = self.session_lifecycle_lock.lock().await;
        let cutoff = CaptureReceiver::<ProxySessionDetail>::begin_clear();
        let lock_wait_ms = lock_started.elapsed().as_millis() as u64;
        tracing::info!(
            component = "desktop.sessions",
            event = "clear_sessions_started",
            lock_wait_ms,
            "clear_sessions_started"
        );
        // Mirror the intended state in the cache and notify the UI BEFORE the
        // SQLite delete runs. That delete is O(total row bytes): with a large
        // history the cascade commit takes seconds, and the list must not stay
        // populated for that long after the user confirmed the clear. The
        // repository still only returns once the transaction commits, so a
        // successful clear remains durable and the command result (including
        // Agent control) is unchanged — only the event timing moves.
        let cleared_snapshot = self.cache.read_summaries();
        let cache_started = Instant::now();
        self.cache.clear_summaries();
        self.cache.invalidate_persisted_details();
        let cache_clear_ms = cache_started.elapsed().as_millis() as u64;

        // Clear tunnels and emit `sessions-cleared` under the clear-state guard
        // only after the session cache is already empty. Updates accepted after
        // this point necessarily emit after the clear event, and updates for
        // pre-clear tunnels are retained for rollback if the DB delete fails.
        let (encrypted_snapshot, previous_encrypted_cutoff) =
            self.clear_encrypted_tunnels_for_clear(import_cutoff);

        // The snapshot exists only to undo the optimistic mirror above if the
        // DB clear fails: the rows are still durable then, so the cache and
        // UI list must be rebuilt from them.
        let storage_result = match self.repository.clear_all_sessions_result().await {
            Ok(result) => result,
            Err(error) => {
                let restored_count = cleared_snapshot.len();
                self.cache.seed_summaries(cleared_snapshot.clone());
                if let Some(handle) = self.read_app_handle() {
                    emit_sessions_restored(&handle, cleared_snapshot);
                }
                // Restore after `sessions-restored`: the frontend clears its
                // tunnel tombstones on that event, so these upserts are accepted.
                self.restore_encrypted_tunnels(encrypted_snapshot, previous_encrypted_cutoff);
                tracing::error!(
                    component = "desktop.sessions",
                    event = "clear_sessions_failed",
                    lock_wait_ms,
                    restored_count,
                    total_ms = started.elapsed().as_millis() as u64,
                    error = %error,
                    "clear_sessions_failed"
                );
                return Err(error);
            }
        };
        // The database clear committed (body cleanup may still report a
        // non-fatal error below), so pre-clear tunnel updates must not return.
        self.session_generation.store(cutoff, Ordering::Release);
        self.pending_captures().ids.clear();
        // A concurrent reader may have read the old DB after the optimistic
        // clear and before commit. Invalidate both cached and in-flight fills.
        self.cache.clear_details();
        self.discard_encrypted_clear_pending();
        if let Some(store) = self.live_grpc_store() {
            store.remove_before_epoch(cutoff);
        }
        #[cfg(test)]
        self.record_session_event(SessionEventRecord::SessionsClearCommitted);
        if let Some(handle) = self.read_app_handle() {
            emit_sessions_clear_committed(&handle);
        }
        let body_cleanup_error = storage_result.body_cleanup_error.clone();

        if let Some(body_cleanup_error) = body_cleanup_error {
            tracing::warn!(
                component = "desktop.sessions",
                event = "clear_sessions_completed_with_body_cleanup_error",
                deleted_count = storage_result.deleted_count,
                lock_wait_ms,
                db_lock_wait_ms = storage_result.db_lock_wait_ms,
                db_delete_ms = storage_result.db_delete_ms,
                body_detach_ms = storage_result.body_detach_ms,
                cache_clear_ms,
                gc_scheduled = storage_result.gc_scheduled,
                total_ms = started.elapsed().as_millis() as u64,
                error = %body_cleanup_error,
                "clear_sessions_completed_with_body_cleanup_error"
            );
            return Err(serde_json::json!({
                "code": "BODY_DELETE_FAILED",
                "message": format!(
                    "All {} sessions were removed from the database, but some body files could not be deleted: {body_cleanup_error}",
                    storage_result.deleted_count
                ),
                "details": {
                    "deletedCount": storage_result.deleted_count,
                    "sessionsCleared": true,
                    "bodyCleanupError": body_cleanup_error,
                },
            })
            .to_string());
        }
        tracing::info!(
            component = "desktop.sessions",
            event = "clear_sessions_completed",
            deleted_count = storage_result.deleted_count,
            lock_wait_ms,
            db_lock_wait_ms = storage_result.db_lock_wait_ms,
            db_delete_ms = storage_result.db_delete_ms,
            body_detach_ms = storage_result.body_detach_ms,
            cache_clear_ms,
            gc_scheduled = storage_result.gc_scheduled,
            total_ms = started.elapsed().as_millis() as u64,
            "clear_sessions_completed"
        );
        Ok(ClearSessionsResult {
            deleted_count: storage_result.deleted_count,
        })
    }

    // M14: async variant of "clear other sessions". The heavy DB delete +
    // body-file removal is offloaded to `spawn_blocking` through the strict
    // `delete_sessions_and_bodies_result`; the cache update and the
    // `sessions-removed` event happen only after the SQLite delete committed.
    // A DB failure therefore leaves cache, UI, rows and bodies untouched and
    // returns Err so the renderer surfaces `clearOthersFailed`. A body cleanup
    // failure after the commit is reported as the structured
    // `BODY_DELETE_FAILED` (+ `sessionsDeleted: true`) payload while the cache,
    // event and durable rows still agree that the rows are gone.
    pub async fn delete_sessions_except(&self, keep_session_id: &str) -> Result<(), String> {
        let _lifecycle = self.session_lifecycle_lock.lock().await;

        // Snapshot the ids without mutating the cache: the cache/UI mirror is
        // only updated after the strict storage delete returns.
        let ids_to_remove = self.cache.ids_except(keep_session_id).ok_or_else(|| {
            serde_json::json!({
                "code": "SESSION_NOT_FOUND",
                "message": "Retained session is unavailable.",
            })
            .to_string()
        })?;

        let storage_result = self
            .repository
            .delete_sessions_guarded(ids_to_remove.clone(), Some(keep_session_id.to_owned()))
            .await?;

        if ids_to_remove.is_empty() {
            return Ok(());
        }
        let ids_set: HashSet<String> = ids_to_remove.iter().cloned().collect();
        let removed = self.cache.remove_summaries(&ids_set);
        self.pending_captures().remember_removals(removed);
        self.cache.remove_details(&ids_set);
        self.remove_live_grpc_sessions(&ids_set);
        self.emit_sessions_removed_event(ids_to_remove);

        if let Some(error) = body_delete_failed_error(&storage_result) {
            return Err(error);
        }
        Ok(())
    }

    // H4: explicit-id variant of `delete_sessions_except` for multi-select
    // deletion. Same M14 shape: cache update + event emission inline, heavy
    // DB + body-file deletion offloaded to `spawn_blocking`.
    //
    // The emitted `sessions-removed` payload echoes the REQUESTED ids (not
    // only the ids found in the cache): the frontend passes every selected id,
    // including import-only sessions the backend never saw, and relies on this
    // event to drop them from its own stores.
    pub async fn delete_sessions(
        &self,
        session_ids: Vec<String>,
    ) -> Result<DeleteSessionsResult, String> {
        let mut unique_ids = Vec::with_capacity(session_ids.len());
        let mut seen = HashSet::with_capacity(session_ids.len());
        for id in session_ids {
            let id = id.trim().to_string();
            if !id.is_empty() && seen.insert(id.clone()) {
                unique_ids.push(id);
            }
        }
        let _lifecycle = self.session_lifecycle_lock.lock().await;
        // Keep the visible cache and events unchanged if the SQLite delete
        // fails. After a successful commit, mirror that durable state in the
        // cache and events even if body-file cleanup reports a partial failure.
        let storage_result = self
            .repository
            .delete_sessions_and_bodies_result(unique_ids.clone())
            .await?;

        let ids_set: HashSet<String> = unique_ids.iter().cloned().collect();
        let removed = self.cache.remove_summaries(&ids_set);
        self.pending_captures().remember_removals(removed);
        self.cache.remove_details(&ids_set);
        self.remove_live_grpc_sessions(&ids_set);

        self.emit_sessions_removed_event(unique_ids);
        if let Some(error) = body_delete_failed_error(&storage_result) {
            return Err(error);
        }
        Ok(DeleteSessionsResult {
            deleted_count: storage_result.deleted_count,
            missing_session_ids: storage_result.missing_session_ids,
        })
    }

    /// Persist one session (async).  All blocking IO is offloaded to the
    /// repository's internal `spawn_blocking`.  Cache update and event emission
    /// happen in the async context after persistence completes.
    pub async fn upsert_session_async(&self, detail: ProxySessionDetail) {
        let generation = CaptureReceiver::<ProxySessionDetail>::current_epoch();
        let _lifecycle = self.session_lifecycle_lock.lock().await;
        if generation < self.session_generation() || !self.pending_captures().accepts(&detail) {
            return;
        }
        let active_workspace_id = self
            .read_status()
            .active_workspace_id
            .unwrap_or_else(|| "default".to_string());

        let outcome = self
            .repository
            .persist_session_full(detail, &active_workspace_id)
            .await;
        self.update_session_cache_and_emit(std::slice::from_ref(&outcome))
            .await;
    }

    pub(crate) async fn upsert_captured_sessions(
        self: &Arc<Self>,
        batch: Vec<(u64, ProxySessionDetail)>,
    ) {
        let lifecycle = Arc::clone(&self.session_lifecycle_lock).lock_owned().await;
        let cutoff = self.session_generation();
        let sessions: Vec<_> = {
            let mut pending = self.pending_captures();
            batch
                .into_iter()
                .filter(|(epoch, detail)| *epoch >= cutoff && pending.accepts(detail))
                .map(|(_, detail)| detail)
                .collect()
        };
        if sessions.is_empty() {
            return;
        }
        let active_workspace_id = self
            .read_status()
            .active_workspace_id
            .unwrap_or_else(|| "default".to_string());

        // A forced collector stop can cancel the waiter, but cannot stop an
        // already running blocking write. Transfer the guard together with the
        // admitted batch, through eviction, cache updates and notifications.
        // Waiting for admission stays cancellable, so at most one write is left
        // to finish and a replacement collector cannot overtake it.
        let state = Arc::clone(self);
        let write = tauri::async_runtime::spawn(async move {
            let _lifecycle = lifecycle;
            let outcomes = state
                .repository
                .persist_session_batch_full(sessions, &active_workspace_id)
                .await;
            state.update_session_cache_and_emit(&outcomes).await;
        });
        if let Err(error) = write.await {
            tracing::error!(
                component = "desktop.sessions",
                event = "capture_batch_task_failed",
                %error,
                "capture_batch_task_failed"
            );
        }
    }

    pub(crate) fn has_session(&self, id: &str) -> bool {
        self.cache.contains_summary(id)
    }

    /// The epoch guards scheduled inserts. A frame already queued at clear time
    /// can be received later, so also require its unique parent session id.
    pub(crate) async fn insert_ws_message_at_generation(
        &self,
        row: aiproxy_db::sessions::WsMessageRow,
        generation: u64,
    ) {
        let lifecycle = Arc::clone(&self.session_lifecycle_lock).lock_owned().await;
        if generation < self.session_generation() || !self.has_session(&row.session_id) {
            tracing::debug!(
                component = "desktop.ws_collector",
                event = "insert_ws_message_skipped_stale_session",
                session_id = %row.session_id,
                "insert_ws_message_skipped_stale_session"
            );
            return;
        }

        let db = Arc::clone(self.read_db_connection());
        let handle = self.read_app_handle();
        let result = tauri::async_runtime::spawn_blocking(move || {
            // The frame commit and event must stay ordered with removal even
            // when Stop aborts the collector awaiting this blocking task.
            let _lifecycle = lifecycle;
            // Fail-closed on poison: skip the insert rather than write through a
            // poisoned Connection.
            let conn = crate::bootstrap::lock_recovery::lock_db_best_effort(&db, "ws_collector")
                .map_err(|()| "database lock unavailable".to_string())?;
            aiproxy_db::sessions::insert_ws_message(&conn, &row)
                .map_err(|error| error.to_string())?;
            drop(conn);
            if let Some(handle) = handle {
                emit_ws_message(&handle, &row);
            }
            Ok::<_, String>(())
        })
        .await;

        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::error!(
                component = "desktop.ws_collector",
                event = "insert_ws_message_failed",
                error = %error,
                "insert_ws_message_failed"
            ),
            Err(error) => tracing::error!(
                component = "desktop.ws_collector",
                event = "insert_ws_message_task_failed",
                error = %error,
                "insert_ws_message_task_failed"
            ),
        }
    }

    /// Update the in-memory caches and emit frontend events for persisted
    /// session details.
    ///
    /// A new detail is NOT inserted into the detail LRU here — only the summary
    /// cache is; details enter the LRU only when explicitly viewed via
    /// `read_session_detail()`. An already-cached detail for this session is,
    /// however, refreshed in place so a viewer does not keep reading a stale
    /// snapshot (e.g. one captured before the response body arrived).
    /// Writes that rolled back use a separate bounded fallback so a cache miss
    /// cannot reveal an older pending row as the latest detail.
    ///
    /// P2-3: the summary cache is bounded (`SESSION_SUMMARY_MAX`, 15 000). An
    /// evicted summary is a session the UI no longer lists, so its persisted row
    /// and body files are removed as well. Eviction uses the strict delete path
    /// and only mirrors the removal (detail cache, `session-remove` events)
    /// after SQLite committed:
    ///
    /// - DB delete fails: the repository has not touched any body file. The
    ///   evicted summaries are rolled back into the cache at the front of the
    ///   eviction order and re-emitted via `session-upsert` (in case a list read
    ///   raced the failed delete); no `session-remove` event is emitted. The
    ///   cache may sit above its cap temporarily, and the next upsert evicts the
    ///   restored oldest summaries again, retrying the strict storage delete.
    /// - DB delete commits but body cleanup fails: the rows are gone, so the
    ///   cache/UI still drop the sessions (truthful) and the orphaned body dirs
    ///   are logged; they are reclaimed by the next clear or startup cleanup.
    ///
    /// Runs while the caller holds `session_lifecycle_lock`, so evictions are
    /// serialized with other upserts/deletes.
    async fn update_session_cache_and_emit(&self, outcomes: &[PersistedSessionOutcome]) {
        if outcomes.is_empty() {
            return;
        }
        let focused_hosts = self.read_focused_hosts();
        let mut evicted_summaries: Vec<ProxySessionSummary> = Vec::new();
        let mut upserted_summaries = Vec::with_capacity(outcomes.len());

        for outcome in outcomes {
            let session_detail = &outcome.detail;
            let session_summary = session_detail.summary.clone();
            let removed = self
                .cache
                .upsert_summary(session_summary.clone(), &focused_hosts);

            // A session update (e.g. the response arriving for a request that was
            // captured while still in flight) makes any previously-cached detail
            // stale. Refresh it in place if present so viewers do not keep reading
            // the old snapshot; unviewed sessions are left out of the LRU.
            if outcome.committed {
                self.cache
                    .refresh_detail_if_cached(&session_detail.id, session_detail);
            } else {
                self.cache.remember_failed_write(session_detail);
            }

            if !removed.is_empty() {
                tracing::warn!(
                    component = "desktop.sessions",
                    event = "session_summary_evicted",
                    session_id = %session_detail.id,
                    removed_count = removed.len(),
                    removed_session_ids = %removed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(","),
                    focused_hosts_count = focused_hosts.len(),
                    focused_hosts_sample = %focused_hosts.iter().take(10).cloned().collect::<Vec<_>>().join(","),
                    "session_summary_evicted"
                );
            }
            evicted_summaries.extend(removed);
            // Keep the sequence with the exact write that committed it. A
            // pending and its terminal can share the same id in one batch.
            upserted_summaries.push((session_summary, outcome.completion_sequence));
        }

        // Guard against an id that was evicted and re-inserted by a later item
        // in the same batch: it is live in the cache again, so it must not be
        // deleted from storage.
        // If an entry was evicted twice, keep the newest snapshot for rollback.
        let mut removed_set = HashSet::new();
        evicted_summaries.reverse();
        evicted_summaries
            .retain(|s| !self.cache.contains_summary(&s.id) && removed_set.insert(s.id.clone()));
        evicted_summaries.reverse();

        if evicted_summaries.is_empty() {
            for (summary, sequence) in upserted_summaries {
                self.emit_session_upsert_and_completion(summary, sequence);
            }
            return;
        }

        let evicted_ids: Vec<String> = evicted_summaries.iter().map(|s| s.id.clone()).collect();
        match self
            .repository
            .delete_sessions_and_bodies_result(evicted_ids.clone())
            .await
        {
            Ok(storage_result) => {
                tracing::warn!(
                    component = "desktop.sessions",
                    event = "session_summary_evicted_and_deleted",
                    evicted_count = evicted_ids.len(),
                    deleted_count = storage_result.deleted_count,
                    "session summary cache cap reached; evicted sessions are removed from storage"
                );
                self.pending_captures().remember_removals(evicted_summaries);
                self.cache.remove_details(&removed_set);
                self.remove_live_grpc_sessions(&removed_set);
                for removed_id in &evicted_ids {
                    self.emit_session_remove_event(removed_id);
                }
                if !storage_result.body_delete_failures.is_empty() {
                    let failed_session_ids = storage_result
                        .body_delete_failures
                        .iter()
                        .map(|failure| failure.session_id.clone())
                        .collect::<Vec<_>>();
                    tracing::error!(
                        component = "desktop.sessions",
                        event = "evicted_session_body_delete_failed",
                        evicted_count = evicted_ids.len(),
                        deleted_count = storage_result.deleted_count,
                        failed_body_session_ids = %failed_session_ids.join(","),
                        "evicted session rows were deleted, but some body directories could not be removed; they are orphaned until the next clear or startup cleanup"
                    );
                }
                for (summary, sequence) in upserted_summaries {
                    // A summary upserted earlier in this batch may itself have
                    // been evicted later in the same batch. Its storage row was
                    // just deleted, so never follow its `session-remove` with a
                    // resurrecting `session-upsert`.
                    if removed_set.contains(&summary.id) {
                        continue;
                    }
                    self.emit_session_upsert_and_completion(summary, sequence);
                }
            }
            Err(error) => {
                // The strict delete failed before touching any body file and the
                // rows are still durable. Roll the evicted summaries back to the
                // front of the cache so cache/UI/DB keep agreeing.
                let current = self.cache.read_summaries();
                let current_ids: HashSet<String> =
                    current.iter().map(|summary| summary.id.clone()).collect();
                let restored: Vec<ProxySessionSummary> = evicted_summaries
                    .into_iter()
                    .filter(|summary| !current_ids.contains(&summary.id))
                    .collect();
                let mut combined = restored.clone();
                combined.extend(current);
                self.cache.seed_summaries(combined);

                tracing::error!(
                    component = "desktop.sessions",
                    event = "evicted_session_delete_failed",
                    evicted_count = evicted_ids.len(),
                    restored_count = restored.len(),
                    retry = "next_upsert",
                    evicted_session_ids = %evicted_ids.join(","),
                    error = %error,
                    "session eviction storage delete failed; evicted summaries were restored to the cache and deletion will be retried on the next upsert"
                );

                // Re-assert the restored summaries: while the delete was in
                // flight the cache omitted them, so a concurrent list read may
                // have dropped them from the UI. No `session-remove` was sent.
                // Only rows committed in this batch have a new completion to
                // announce. A restored id may have both pending and terminal
                // writes here. Emit its latest state and sequence exactly once.
                let restored_ids: HashSet<String> =
                    restored.iter().map(|summary| summary.id.clone()).collect();
                let mut restored_sequences: HashMap<_, _> = upserted_summaries
                    .iter()
                    .filter(|(summary, _)| restored_ids.contains(&summary.id))
                    .filter_map(|(summary, sequence)| sequence.map(|seq| (summary.id.clone(), seq)))
                    .collect();
                for summary in restored {
                    let sequence = restored_sequences.remove(&summary.id);
                    self.emit_session_upsert_and_completion(summary, sequence);
                }
                for (summary, sequence) in upserted_summaries {
                    if restored_ids.contains(&summary.id) {
                        continue;
                    }
                    self.emit_session_upsert_and_completion(summary, sequence);
                }
            }
        }
    }

    pub fn read_db_connection(&self) -> &Arc<Mutex<aiproxy_db::rusqlite::Connection>> {
        self.repository.db()
    }

    /// Acquire the DB connection lock for an IPC command handler (fail-closed
    /// on poison — returns a structured `DB_POISONED` error). Thin proxy over
    /// [`Repository::lock_for_ipc`] so command files don't need to import the
    /// `Repository` type. See ADR-005.
    pub fn lock_db_for_ipc(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, aiproxy_db::rusqlite::Connection>, String> {
        self.repository.lock_for_ipc()
    }

    pub fn grpc_client_calls(&self) -> &aiproxy_proxy_core::GrpcClientManager {
        &self.grpc_client_calls
    }

    /// Shared body store used by bounded Protobuf body reads.
    pub(crate) fn body_store(&self) -> &Arc<aiproxy_db::body_store::BodyStore> {
        self.repository.body_store()
    }

    // ── Protobuf descriptors, session bindings and completion records ──

    pub fn list_protobuf_descriptor_sets(
        &self,
    ) -> Result<Vec<aiproxy_db::protobuf::DescriptorSetRow>, String> {
        self.repository.list_protobuf_descriptor_sets()
    }

    pub fn get_protobuf_descriptor_set(
        &self,
        descriptor_set_id: &str,
    ) -> Result<Option<aiproxy_db::protobuf::DescriptorSetRow>, String> {
        self.repository
            .get_protobuf_descriptor_set(descriptor_set_id)
    }

    pub fn get_protobuf_descriptor_set_by_sha256(
        &self,
        sha256: &str,
    ) -> Result<Option<aiproxy_db::protobuf::DescriptorSetRow>, String> {
        self.repository
            .get_protobuf_descriptor_set_by_sha256(sha256)
    }

    pub fn insert_protobuf_descriptor_set(
        &self,
        row: &aiproxy_db::protobuf::DescriptorSetRow,
    ) -> Result<aiproxy_db::protobuf::DescriptorSetRow, String> {
        self.repository.insert_protobuf_descriptor_set(row)
    }

    pub fn delete_protobuf_descriptor_set(&self, descriptor_set_id: &str) -> Result<bool, String> {
        self.repository
            .delete_protobuf_descriptor_set(descriptor_set_id)
    }

    pub fn list_protobuf_session_bindings(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<aiproxy_db::protobuf::SessionBindingRow>, String> {
        self.repository.list_protobuf_session_bindings(session_id)
    }

    pub fn delete_protobuf_session_binding(
        &self,
        session_id: &str,
        part: &str,
    ) -> Result<bool, String> {
        self.repository
            .delete_protobuf_session_binding(session_id, part)
    }

    pub fn list_session_completion_records(&self) -> Result<Vec<SessionCompletionRecord>, String> {
        self.repository.list_session_completion_records()
    }

    /// M17: returns the lock that serializes system-proxy enable/disable/restart.
    pub fn system_proxy_op_lock(&self) -> &Arc<tokio::sync::Mutex<()>> {
        &self.system_proxy_op_lock
    }

    /// P2-17: returns the lock that serializes the proxy start/stop lifecycle.
    pub fn proxy_op_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.proxy_op_lock
    }

    pub fn certificate_op_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.certificate_op_lock
    }

    pub fn automation_mutation_lock(&self) -> &tokio::sync::Mutex<()> {
        &self.automation_mutation_lock
    }

    pub fn automation_asset_root(&self) -> &PathBuf {
        &self.automation_asset_root
    }

    // ── runtime handles ─────────────────────────────────────────────

    fn live_grpc_store(&self) -> Option<aiproxy_proxy_core::GrpcLiveStore> {
        self.runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|runtime| runtime.proxy_server_handle.live_grpc().clone())
    }

    pub(crate) fn live_grpc_for_session(
        &self,
        session_id: &str,
    ) -> Option<aiproxy_proxy_core::GrpcLiveStore> {
        // Never expose unadmitted captures or a session hidden by an
        // optimistic clear. A rollback restores access to the same timeline.
        self.cache.find_summary(session_id)?;
        self.live_grpc_store()
    }

    fn remove_live_grpc_sessions(&self, ids: &HashSet<String>) {
        if let Some(store) = self.live_grpc_store() {
            store.remove_sessions(ids);
        }
    }

    pub fn set_runtime(&self, runtime_handles: RuntimeHandles) {
        let mut runtime = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        *runtime = Some(runtime_handles);
    }

    pub fn take_runtime(&self) -> Option<RuntimeHandles> {
        self.runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    // ── system proxy snapshot ───────────────────────────────────────

    pub fn has_system_proxy_snapshot(&self) -> bool {
        self.system_proxy_snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub fn store_system_proxy_snapshot(&self, snapshot: SystemProxySnapshot) {
        let mut guard = self
            .system_proxy_snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(snapshot);
        }
    }

    pub fn take_system_proxy_snapshot(&self) -> Option<SystemProxySnapshot> {
        self.system_proxy_snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    // ── proxy lifecycle ─────────────────────────────────────────────

    pub fn start_proxy(
        &self,
        port: u16,
        enable_ssl: bool,
        http2_enabled: bool,
        workspace_id: String,
    ) -> BootstrapStatus {
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.port = port;
        status.running = true;
        status.ssl_enabled = enable_ssl;
        status.http2_enabled = http2_enabled;
        status.active_workspace_id = Some(workspace_id);
        status.started_at = Some(chrono::Utc::now().to_rfc3339());
        status.clone()
    }

    pub fn stop_proxy(&self, workspace_id: String) -> BootstrapStatus {
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.running = false;
        status.active_workspace_id = Some(workspace_id);
        status.started_at = None;
        status.clone()
    }

    /// Clear only warnings caused by replacing the listener. Other warnings
    /// (such as a failed preference write) still need user attention.
    pub(crate) fn clear_restart_warning(&self) {
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if status
            .system_proxy_recovery_warning
            .as_deref()
            .is_some_and(|warning| {
                warning.starts_with("Proxy start failed after the previous listener was stopped.")
                    || warning.starts_with("Could not switch the system proxy port.")
            })
        {
            status.system_proxy_recovery_warning = None;
        }
    }

    /// Last resort when a restart loses its listener and recovery did not succeed.
    pub(crate) fn rollback_failed_start(&self, workspace_id: String) -> BootstrapStatus {
        let status = self.stop_proxy(workspace_id);
        if !status.system_proxy_enabled {
            return status;
        }

        self.set_system_proxy_recovery_warning(Some(
            "Proxy start failed after the previous listener was stopped. If the system proxy is \
             enabled it may still point at AIProxy, which can break network access — start the \
             proxy again or turn the system proxy off in Settings."
                .to_string(),
        ))
    }

    pub fn set_system_proxy_enabled(&self, enabled: bool) -> BootstrapStatus {
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.system_proxy_enabled = enabled;
        if !enabled {
            status.system_proxy_recovery_warning = None;
        }
        status.clone()
    }

    pub fn set_system_proxy_recovery_warning(&self, warning: Option<String>) -> BootstrapStatus {
        let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.system_proxy_recovery_warning = warning;
        status.clone()
    }

    // ── TLS / cert ──────────────────────────────────────────────────

    pub fn set_tls_manager(&self, manager: Arc<TlsManager>) {
        let mut tls = self.tls_manager.lock().unwrap_or_else(|e| e.into_inner());
        *tls = Some(manager);
    }

    pub fn read_tls_manager(&self) -> Option<Arc<TlsManager>> {
        self.tls_manager
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Drop the TLS manager (certificate-removal flow). A running proxy still
    /// holds its own `Arc<TlsManager>` captured at start time, so the caller
    /// MUST restart it HTTP-only afterwards — otherwise it keeps signing with
    /// the deleted root until it is stopped. Symmetric to `set_tls_manager`
    /// swaps on generation/rotation.
    pub fn clear_tls_manager(&self) {
        let mut tls = self.tls_manager.lock().unwrap_or_else(|e| e.into_inner());
        *tls = None;
    }

    pub fn update_cert_status(&self, status: CertificateStateSnapshot) {
        let mut cache = self
            .cert_status_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *cache = Some(status);
    }

    // ── manager accessors ───────────────────────────────────────────

    pub fn read_breakpoint_manager(&self) -> Arc<BreakpointManager> {
        Arc::clone(&self.breakpoint_manager)
    }
    pub fn read_rewrite_manager(&self) -> Arc<RewriteManager> {
        Arc::clone(&self.rewrite_manager)
    }
    pub fn read_map_manager(&self) -> Arc<MapManager> {
        Arc::clone(&self.map_manager)
    }
    pub fn read_agent_rule_registry(&self) -> Arc<AgentRuleRegistry> {
        Arc::clone(&self.agent_rule_registry)
    }
    pub fn read_throttle_manager(&self) -> Arc<ThrottleManager> {
        Arc::clone(&self.throttle_manager)
    }
    pub fn read_script_manager(&self) -> Arc<ScriptManager> {
        Arc::clone(&self.script_manager)
    }
    pub fn read_dns_manager(&self) -> Arc<DnsManager> {
        Arc::clone(&self.dns_manager)
    }
    pub fn read_workspace_manager(&self) -> Arc<WorkspaceManager> {
        Arc::clone(&self.workspace_manager)
    }

    // ── app handle ──────────────────────────────────────────────────

    pub fn set_app_handle(&self, handle: tauri::AppHandle) {
        let mut guard = self.app_handle.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(handle);
    }

    pub fn read_app_handle(&self) -> Option<tauri::AppHandle> {
        self.app_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    // ── session events ──────────────────────────────────────────────

    /// Emit `sessions-removed` and, under `cfg(test)`, record the emission so
    /// bootstrap tests can assert that a DB failure never emits it early.
    fn emit_sessions_removed_event(&self, ids: Vec<String>) {
        #[cfg(test)]
        {
            self.record_session_event(SessionEventRecord::SessionsRemoved(ids.clone()));
        }
        if let Some(handle) = self.read_app_handle() {
            emit_sessions_removed(&handle, ids);
        }
    }

    fn emit_session_remove_event(&self, session_id: &str) {
        #[cfg(test)]
        {
            self.record_session_event(SessionEventRecord::SessionRemove(session_id.to_string()));
        }
        if let Some(handle) = self.read_app_handle() {
            emit_session_remove(&handle, session_id);
        }
    }

    fn emit_session_upsert_event(&self, summary: ProxySessionSummary) {
        #[cfg(test)]
        {
            self.record_session_event(SessionEventRecord::SessionUpsert(summary.id.clone()));
        }
        if let Some(handle) = self.read_app_handle() {
            emit_session_upsert(&handle, summary);
        }
    }

    /// Announce a persisted session and, only when this exact write committed a
    /// completion record, follow it with the authoritative `session-completed`
    /// signal carrying that record's durable sequence.
    fn emit_session_upsert_and_completion(
        &self,
        summary: ProxySessionSummary,
        completion_sequence: Option<i64>,
    ) {
        let completion = completion_sequence.map(|sequence| (summary.id.clone(), sequence));
        self.emit_session_upsert_event(summary);
        if let Some((session_id, sequence)) = completion {
            self.emit_session_completed_event(&session_id, sequence);
        }
    }

    fn emit_session_completed_event(&self, session_id: &str, sequence: i64) {
        #[cfg(test)]
        {
            self.record_session_event(SessionEventRecord::SessionCompleted {
                session_id: session_id.to_string(),
                sequence,
            });
        }
        if let Some(handle) = self.read_app_handle() {
            emit_session_completed(
                &handle,
                SessionCompletedPayload {
                    session_id: session_id.to_string(),
                    sequence,
                },
            );
        }
    }

    #[cfg(test)]
    fn record_session_event(&self, event: SessionEventRecord) {
        self.session_events
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(event);
    }

    /// Test-only: drain the recorded session events in emission order.
    #[cfg(test)]
    pub(crate) fn take_session_events(&self) -> Vec<SessionEventRecord> {
        std::mem::take(
            &mut *self
                .session_events
                .lock()
                .unwrap_or_else(|error| error.into_inner()),
        )
    }

    // ── focused hosts ───────────────────────────────────────────────

    pub fn set_focused_hosts(&self, hosts: Vec<String>) {
        let mut focused_hosts = self.focused_hosts.lock().unwrap_or_else(|e| e.into_inner());
        *focused_hosts = normalize_hosts(hosts);
    }

    pub fn read_focused_hosts(&self) -> HashSet<String> {
        self.focused_hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn normalize_optional_host(host: Option<String>) -> Option<String> {
    host.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn normalize_hosts(hosts: Vec<String>) -> HashSet<String> {
    hosts
        .into_iter()
        .filter_map(|host| normalize_optional_host(Some(host)))
        .collect()
}

/// Build the structured partial-success error shared by explicit batch delete
/// and "clear other sessions": the SQLite rows were committed, but at least one
/// body directory could not be removed. `sessionsDeleted: true` tells callers
/// that the durable removal happened even though an error is returned.
fn body_delete_failed_error(storage_result: &DeleteSessionsStorageResult) -> Option<String> {
    if storage_result.body_delete_failures.is_empty() {
        return None;
    }
    let body_delete_failures = storage_result
        .body_delete_failures
        .iter()
        .map(|failure| {
            serde_json::json!({
                "sessionId": failure.session_id,
                "message": failure.message,
            })
        })
        .collect::<Vec<_>>();
    Some(
        serde_json::json!({
            "code": "BODY_DELETE_FAILED",
            "message": format!(
                "{} sessions were removed from the database, but {} body directory cleanup operation(s) failed.",
                storage_result.deleted_count,
                body_delete_failures.len()
            ),
            "details": {
                "deletedCount": storage_result.deleted_count,
                "missingSessionIds": storage_result.missing_session_ids,
                "sessionsDeleted": true,
                "bodyDeleteFailures": body_delete_failures,
            },
        })
        .to_string(),
    )
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::converters::{proxy_detail_to_row, proxy_summary_to_row};
    use super::{AppState, SessionEventRecord};
    use aiproxy_db::body_store::BodyStore;
    use aiproxy_proxy_core::{
        format_timestamp, EncryptedTunnelSummary, ProxyBodyReference, ProxySessionDetail,
        ProxySessionSummary,
    };
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    #[test]
    fn reads_session_detail_from_db_when_cache_is_empty() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();

        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();

        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        let summary = build_summary("db-session", "api.example.com");
        let detail = build_detail(&summary);
        let summary_row = proxy_summary_to_row(&summary);
        let detail_row = proxy_detail_to_row(&detail, state.repository.body_store().as_ref());
        {
            let conn = state
                .repository
                .db()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row).unwrap();
        }

        state.cache.clear_summaries();
        state.cache.clear_details();

        let loaded = state
            .read_session_detail("db-session")
            .expect("db read should not surface a poison error")
            .expect("detail should load from db");

        assert_eq!(loaded.id, "db-session");
        assert_eq!(loaded.summary.host, "api.example.com");
        assert_eq!(loaded.server_ip.as_deref(), Some("1.2.3.4"));

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // H4: `delete_sessions` must remove the requested ids from both the
    // in-memory cache and the persisted DB rows, leaving other sessions
    // untouched.
    #[test]
    fn delete_sessions_removes_requested_ids_from_cache_and_db() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();

        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();

        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        let deleted = build_summary("del-1", "delete.example.com");
        let kept = build_summary("keep-1", "keep.example.com");
        for summary in [&deleted, &kept] {
            let detail = build_detail(summary);
            let summary_row = proxy_summary_to_row(summary);
            let detail_row = proxy_detail_to_row(&detail, state.repository.body_store().as_ref());
            let conn = state
                .repository
                .db()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row).unwrap();
        }
        state
            .cache
            .seed_summaries(vec![deleted.clone(), kept.clone()]);

        let result = tauri::async_runtime::block_on(
            state.delete_sessions(vec!["del-1".to_string(), "missing-1".to_string()]),
        )
        .expect("strict delete succeeds");

        assert_eq!(result.deleted_count, 1);
        assert_eq!(result.missing_session_ids, vec!["missing-1".to_string()]);

        let remaining = state.read_sessions();
        assert!(remaining.iter().all(|s| s.id != "del-1"));
        assert!(remaining.iter().any(|s| s.id == "keep-1"));
        assert!(
            state
                .read_session_detail("del-1")
                .expect("db read should not surface a poison error")
                .is_none(),
            "deleted session must not be reloadable from the db"
        );
        assert!(
            state
                .read_session_detail("keep-1")
                .expect("db read should not surface a poison error")
                .is_some(),
            "unrelated session must survive"
        );

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn clear_sessions_returns_the_persisted_count_and_clears_cache() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        let first = build_summary("clear-1", "one.example.com");
        let second = build_summary("clear-2", "two.example.com");
        for summary in [&first, &second] {
            let detail = build_detail(summary);
            let summary_row = proxy_summary_to_row(summary);
            let detail_row = proxy_detail_to_row(&detail, state.repository.body_store().as_ref());
            let conn = state
                .repository
                .db()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row).unwrap();
        }
        state.cache.seed_summaries(vec![first, second]);

        let result =
            tauri::async_runtime::block_on(state.clear_sessions()).expect("strict clear succeeds");
        assert_eq!(result.deleted_count, 2);
        assert_eq!(
            state.take_session_events(),
            [SessionEventRecord::SessionsClearCommitted]
        );
        assert!(state.read_sessions().is_empty());
        assert!(state
            .read_session_detail("clear-1")
            .expect("db read succeeds")
            .is_none());

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn clear_sessions_updates_cache_when_body_cleanup_fails_after_db_commit() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        std::fs::write(&body_store_dir, b"not a directory").unwrap();
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        let summary = build_summary("body-fail-1", "body-fail.example.com");
        let detail = build_detail(&summary);
        let summary_row = proxy_summary_to_row(&summary);
        let detail_row = proxy_detail_to_row(&detail, state.repository.body_store().as_ref());
        let conn = state
            .repository
            .db()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row).unwrap();
        drop(conn);
        state.cache.seed_summaries(vec![summary]);

        let error = tauri::async_runtime::block_on(state.clear_sessions())
            .expect_err("body cleanup failure must be surfaced");
        let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(payload["code"], "BODY_DELETE_FAILED");
        assert_eq!(payload["details"]["deletedCount"], 1);
        assert_eq!(payload["details"]["sessionsCleared"], true);
        assert_eq!(
            state.take_session_events(),
            [SessionEventRecord::SessionsClearCommitted]
        );

        assert!(state.read_sessions().is_empty());
        assert!(state
            .read_session_detail("body-fail-1")
            .expect("db read succeeds")
            .is_none());

        let _ = std::fs::remove_file(body_store_dir);
    }

    #[test]
    fn clear_sessions_restores_cache_when_db_clear_fails() {
        // The clear mirrors the cache (and notifies the UI) before the SQLite
        // delete runs so the list reacts instantly. When that delete then
        // fails (poisoned connection), the rows are still durable, so the
        // cache must be re-seeded from the pre-clear snapshot instead of
        // staying empty over surviving rows.
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        state.cache.seed_summaries(vec![
            build_summary("restore-1", "one.example.com"),
            build_summary("restore-2", "two.example.com"),
        ]);

        // Poison the DB-connection mutex so the strict clear fails closed.
        let db = Arc::clone(state.repository.db());
        let poison_handle = {
            let db_clone = Arc::clone(&db);
            std::thread::spawn(move || {
                let _guard = db_clone.lock().unwrap();
                panic!("intentional poison for test");
            })
        };
        poison_handle.join().ok();

        let error = tauri::async_runtime::block_on(state.clear_sessions())
            .expect_err("poisoned DB clear must fail");
        let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(payload["code"], "DB_POISONED");

        let restored = state.read_sessions();
        let restored_ids: std::collections::HashSet<String> =
            restored.iter().map(|s| s.id.clone()).collect();
        assert!(restored_ids.contains("restore-1"));
        assert!(restored_ids.contains("restore-2"));

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn delete_sessions_removes_db_rows_and_cache_before_reporting_body_failures() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        let deleted = build_summary("body-fail-delete", "delete.example.com");
        let kept = build_summary("body-keep", "keep.example.com");
        for summary in [&deleted, &kept] {
            let detail = build_detail(summary);
            let summary_row = proxy_summary_to_row(summary);
            let detail_row = proxy_detail_to_row(&detail, state.repository.body_store().as_ref());
            let conn = state
                .repository
                .db()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row).unwrap();
        }
        std::fs::write(body_store_dir.join("body-fail-delete"), b"not a directory").unwrap();
        state
            .cache
            .seed_summaries(vec![deleted.clone(), kept.clone()]);

        let error = tauri::async_runtime::block_on(
            state.delete_sessions(vec!["body-fail-delete".to_string()]),
        )
        .expect_err("body cleanup failure must be surfaced");
        let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(payload["code"], "BODY_DELETE_FAILED");
        assert_eq!(payload["details"]["deletedCount"], 1);
        assert_eq!(payload["details"]["sessionsDeleted"], true);
        assert_eq!(
            payload["details"]["bodyDeleteFailures"][0]["sessionId"],
            "body-fail-delete"
        );

        let remaining = state.read_sessions();
        assert!(remaining
            .iter()
            .all(|session| session.id != "body-fail-delete"));
        assert!(remaining.iter().any(|session| session.id == "body-keep"));
        assert!(state
            .read_session_detail("body-fail-delete")
            .expect("db read succeeds")
            .is_none());

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn delete_sessions_treats_invalid_missing_ids_as_missing_without_body_cleanup() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        let result = tauri::async_runtime::block_on(
            state.delete_sessions(vec!["../not-a-session".to_string()]),
        )
        .expect("missing ids must not trigger body-path validation errors");
        assert_eq!(result.deleted_count, 0);
        assert_eq!(
            result.missing_session_ids,
            vec!["../not-a-session".to_string()]
        );

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn websocket_inserts_skip_a_stale_session_generation() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

        let summary = build_summary("ws-session", "ws.example.com");
        let detail = build_detail(&summary);
        let summary_row = proxy_summary_to_row(&summary);
        let detail_row = proxy_detail_to_row(&detail, state.repository.body_store().as_ref());
        {
            let conn = state
                .repository
                .db()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row).unwrap();
        }

        let generation = state.session_generation();
        state.cache.seed_summaries(vec![summary.clone()]);
        let current = aiproxy_db::sessions::WsMessageRow {
            id: "ws-current".to_string(),
            session_id: summary.id.clone(),
            direction: "clientToServer".to_string(),
            timestamp: "2026-04-15T00:00:00Z".to_string(),
            opcode: "text".to_string(),
            payload_text: Some("current".to_string()),
            payload_size: 7,
            fin: true,
            truncated: false,
        };
        tauri::async_runtime::block_on(state.insert_ws_message_at_generation(current, generation));

        state
            .session_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let stale = aiproxy_db::sessions::WsMessageRow {
            id: "ws-stale".to_string(),
            session_id: summary.id.clone(),
            direction: "serverToClient".to_string(),
            timestamp: "2026-04-15T00:00:01Z".to_string(),
            opcode: "text".to_string(),
            payload_text: Some("stale".to_string()),
            payload_size: 5,
            fin: true,
            truncated: false,
        };
        tauri::async_runtime::block_on(state.insert_ws_message_at_generation(stale, generation));

        let conn = state
            .repository
            .db()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        assert_eq!(
            aiproxy_db::sessions::count_ws_messages(&conn, &summary.id).unwrap(),
            1
        );

        drop(conn);
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    fn build_summary(id: &str, host: &str) -> ProxySessionSummary {
        ProxySessionSummary {
            id: id.to_string(),
            method: "GET".to_string(),
            host: host.to_string(),
            path: "/".to_string(),
            protocol: "HTTP/1.1".to_string(),
            scheme: "https".to_string(),
            http_version: "1.1".to_string(),
            transport_protocol: "tcp".to_string(),
            application_protocol: "http".to_string(),
            started_at: "2026-04-15T00:00:00Z".to_string(),
            finished_at: "2026-04-15T00:00:01Z".to_string(),
            duration_ms: 1,
            size_bytes: 1,
            status_code: 200,
            url: format!("https://{host}/"),
            response_mime_type: Some("application/json".to_string()),
            failure: None,
        }
    }

    fn build_detail(summary: &ProxySessionSummary) -> ProxySessionDetail {
        ProxySessionDetail {
            client_address: Some("127.0.0.1:54321".to_string()),
            failure: None,
            id: summary.id.clone(),
            query_params: Vec::new(),
            cookies: Vec::new(),
            raw_request_head: Some("GET / HTTP/1.1".to_string()),
            raw_response_head: Some("HTTP/1.1 200 OK".to_string()),
            request_body: None,
            request_body_state: None,
            request_headers: Vec::new(),
            response_body: None,
            response_body_state: None,
            response_headers: Vec::new(),
            map_traces: Vec::new(),
            rewrite_traces: Vec::new(),
            server_ip: Some("1.2.3.4".to_string()),
            script_traces: Vec::new(),
            summary: summary.clone(),
            throttle_traces: Vec::new(),
            tls_cipher_suite: Some("TLS_AES_128_GCM_SHA256".to_string()),
            tls_protocol: Some("TLSv1.3".to_string()),
            timing: None,
            timing_source: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
        }
    }

    // P2-3: when the bounded summary cache evicts a session, the session must
    // also disappear from storage. Previously the row, its bodies and its
    // WebSocket messages stayed behind for the rest of the run — invisible in
    // the list but still counted by `get_insights` / `search_sessions`, and still
    // consuming disk.
    #[test]
    fn evicting_a_session_also_removes_its_row_and_body_files() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            state.set_summary_max_for_tests(2);

            for (id, with_large_body) in [("s-1", true), ("s-2", false)] {
                let summary = build_summary(id, "api.example.com");
                let mut detail = build_detail(&summary);
                if with_large_body {
                    detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
                        vec![b'x'; 300 * 1024],
                        Some("text/plain".to_string()),
                        300 * 1024,
                        false,
                        true,
                        None,
                    ));
                }
                state.upsert_session_async(detail).await;
            }

            assert!(
                body_store_dir.join("s-1").is_dir(),
                "fixture body must be spilled to disk before eviction"
            );

            // The third summary pushes the cache over its cap and evicts s-1.
            let summary = build_summary("s-3", "api.example.com");
            state.upsert_session_async(build_detail(&summary)).await;

            assert_eq!(
                state
                    .read_sessions()
                    .into_iter()
                    .map(|session| session.id)
                    .collect::<Vec<_>>(),
                vec!["s-2".to_string(), "s-3".to_string()],
                "only the two newest summaries may remain in the cache"
            );
            assert!(
                state.read_session_detail("s-1").unwrap().is_none(),
                "an evicted session must not stay readable from the database"
            );
            assert!(
                !body_store_dir.join("s-1").exists(),
                "an evicted session's body files must be removed with it"
            );
            assert!(state.read_session_detail("s-2").unwrap().is_some());

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    /// Minimal state for proxy-lifecycle tests: an empty in-memory DB plus a
    /// throwaway body directory (the status fields under test never touch them).
    fn empty_state() -> (Arc<AppState>, std::path::PathBuf) {
        let conn = aiproxy_db::connection::open_in_memory().unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        (
            Arc::new(AppState::new(Arc::new(Mutex::new(conn)), body_store)),
            body_store_dir,
        )
    }

    /// A session whose response body is large enough to be spilled into the
    /// BodyStore, so tests can assert that a failed delete leaves it on disk.
    fn spilled_detail(id: &str, host: &str) -> ProxySessionDetail {
        let summary = build_summary(id, host);
        let mut detail = build_detail(&summary);
        detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            vec![b'x'; 300 * 1024],
            Some("text/plain".to_string()),
            300 * 1024,
            false,
            true,
            None,
        ));
        detail
    }

    fn session_ids(state: &AppState) -> Vec<String> {
        state
            .read_sessions()
            .into_iter()
            .map(|session| session.id)
            .collect()
    }

    fn session_row_count(state: &AppState) -> usize {
        let conn = state
            .repository
            .db()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        conn.query_row("SELECT COUNT(*) FROM session_summaries", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap() as usize
    }

    fn completion_sequence(state: &AppState, session_id: &str) -> Option<i64> {
        use aiproxy_db::rusqlite::OptionalExtension;
        let conn = state
            .repository
            .db()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        conn.query_row(
            "SELECT sequence FROM session_completions WHERE session_id = ?1",
            [session_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .unwrap()
    }

    /// Inject a real SQLite error for matching DELETE statements without
    /// poisoning the connection or blocking the lock. `DELETE` failures use the
    /// same strict error path as a lock conflict or I/O failure.
    fn install_delete_abort_trigger(state: &AppState, condition: &str) {
        let conn = state
            .repository
            .db()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        conn.execute_batch(&format!(
            "CREATE TRIGGER reject_session_delete BEFORE DELETE ON session_summaries \
             WHEN {condition} BEGIN SELECT RAISE(ABORT, 'injected delete failure'); END;"
        ))
        .unwrap();
    }

    fn drop_delete_abort_trigger(state: &AppState) {
        let conn = state
            .repository
            .db()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        conn.execute_batch("DROP TRIGGER reject_session_delete;")
            .unwrap();
    }

    #[test]
    fn clear_rolls_back_sessions_and_markers_when_timeline_delete_fails() {
        use aiproxy_db::test_timelines::{self, MarkerMetadata};
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            state
                .upsert_session_async(spilled_detail("old", "a.example"))
                .await;
            let epoch = state.session_generation();
            {
                let mut conn = state.lock_db_for_ipc().unwrap();
                test_timelines::create(&conn, "run", "Run", 1).unwrap();
                test_timelines::mark(&mut conn, "m", "run", "Case", MarkerMetadata::default(), 2)
                    .unwrap();
                conn.execute_batch(
                    "CREATE TRIGGER reject_timeline_delete BEFORE DELETE ON test_timelines
                     BEGIN SELECT RAISE(ABORT, 'injected timeline failure'); END;",
                )
                .unwrap();
            }

            state.take_session_events();
            let error = state.clear_sessions().await.unwrap_err();

            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&error).unwrap()["code"],
                "DB_ERROR"
            );
            assert!(state.take_session_events().is_empty());
            assert_eq!(state.session_generation(), epoch);
            assert_eq!(session_ids(&state), ["old"]);
            assert_eq!(session_row_count(&state), 1);
            assert!(state.read_session_detail("old").unwrap().is_some());
            assert!(dir.join("old").is_dir());
            let conn = state.lock_db_for_ipc().unwrap();
            assert_eq!(test_timelines::list(&conn).unwrap().len(), 1);
            assert_eq!(test_timelines::markers(&conn, "run").unwrap().len(), 1);
            drop(conn);
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn clear_others_with_expired_target_leaves_existing_sessions_untouched() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            for id in ["original", "repeat"] {
                state
                    .upsert_session_async(spilled_detail(id, "a.example"))
                    .await;
            }
            state.take_session_events();

            let error = state
                .delete_sessions_except("pending-repeat-expired")
                .await
                .unwrap_err();

            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&error).unwrap()["code"],
                "SESSION_NOT_FOUND"
            );
            assert_eq!(session_ids(&state), ["original", "repeat"]);
            assert_eq!(session_row_count(&state), 2);
            assert!(dir.join("original").is_dir() && dir.join("repeat").is_dir());
            assert!(state.take_session_events().is_empty());
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn clear_others_rejects_a_cached_target_missing_from_storage() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            state
                .upsert_session_async(spilled_detail("saved", "a.example"))
                .await;
            state.cache.seed_summaries(vec![
                build_summary("saved", "a.example"),
                build_summary("failed", "b.example"),
            ]);

            let error = state.delete_sessions_except("failed").await.unwrap_err();

            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&error).unwrap()["code"],
                "SESSION_NOT_FOUND"
            );
            assert_eq!(session_row_count(&state), 1);
            assert!(state.read_session_detail("saved").unwrap().is_some());
            assert!(dir.join("saved").is_dir());
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    fn pending_detail(id: &str) -> ProxySessionDetail {
        let mut summary = build_summary(id, "a.example");
        summary.status_code = 0;
        build_detail(&summary)
    }

    // Poll through admission, then drop the collector future while the actual
    // write cannot yet commit. No scheduler timing or real Stop is required.
    fn cancel_admitted_write(state: &AppState, write: impl std::future::Future<Output = ()>) {
        let _db = state.lock_db_for_ipc().unwrap();
        let mut write = Box::pin(write);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(write.as_mut().poll(&mut cx).is_pending());
        drop(write);
        state.release_stopped_capture_removals();
        assert!(state.session_lifecycle_lock.try_lock().is_err());
    }

    #[test]
    fn cancelled_collector_finishes_its_batch_before_clear() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let epoch = state.session_generation();
            state
                .upsert_captured_sessions(vec![(epoch, pending_detail("old"))])
                .await;
            state.take_session_events();

            cancel_admitted_write(
                &state,
                state.upsert_captured_sessions(vec![(epoch, spilled_detail("old", "a.example"))]),
            );
            state.clear_sessions().await.unwrap();

            assert_eq!(session_row_count(&state), 0);
            assert!(completion_sequence(&state, "old").is_none());
            assert!(state.read_session_detail("old").unwrap().is_none());
            assert!(!dir.join("old").exists());
            assert!(matches!(
                state.take_session_events().as_slice(),
                [
                    SessionEventRecord::SessionUpsert(_),
                    SessionEventRecord::SessionCompleted { .. },
                    SessionEventRecord::SessionsClearCommitted
                ]
            ));
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn cancelled_collector_finishes_its_frame_before_parent_deletion() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let epoch = state.session_generation();
            state
                .upsert_captured_sessions(vec![(epoch, pending_detail("ws"))])
                .await;
            let frame = aiproxy_db::sessions::WsMessageRow {
                id: "frame".into(),
                session_id: "ws".into(),
                direction: "clientToServer".into(),
                timestamp: "2026-04-15T00:00:00Z".into(),
                opcode: "text".into(),
                payload_text: Some("hello".into()),
                payload_size: 5,
                fin: true,
                truncated: false,
            };

            cancel_admitted_write(&state, state.insert_ws_message_at_generation(frame, epoch));
            state.delete_sessions(vec!["ws".into()]).await.unwrap();

            assert_eq!(session_row_count(&state), 0);
            let conn = state.lock_db_for_ipc().unwrap();
            assert_eq!(
                aiproxy_db::sessions::count_ws_messages(&conn, "ws").unwrap(),
                0
            );
            drop(conn);
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn failed_terminal_write_serves_the_same_latest_detail_for_cold_and_warm_reads() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let epoch = state.session_generation();
            state
                .upsert_captured_sessions(vec![
                    (epoch, pending_detail("cold")),
                    (epoch, pending_detail("warm")),
                ])
                .await;
            let warm = state.read_session_detail("warm").unwrap().unwrap();
            assert_eq!(warm.summary.status_code, 0);
            state
                .lock_db_for_ipc()
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER reject_terminal BEFORE INSERT ON session_details
                 BEGIN SELECT RAISE(ABORT, 'injected terminal failure'); END;",
                )
                .unwrap();

            state
                .upsert_captured_sessions(vec![
                    (epoch, spilled_detail("cold", "a.example")),
                    (epoch, spilled_detail("warm", "a.example")),
                ])
                .await;

            for id in ["cold", "warm"] {
                let (_, stored) = state
                    .repository
                    .load_session_snapshot_for_ipc(id)
                    .unwrap()
                    .unwrap();
                assert_eq!(stored.status_code, 0);
                assert!(completion_sequence(&state, id).is_none());
                let visible = state.read_session_detail(id).unwrap().unwrap();
                assert_eq!(visible.summary.status_code, 200);
                assert!(visible.response_body.is_some());
            }
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn failed_detail_survives_clear_rollback_but_not_commit() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            state.upsert_session_async(pending_detail("id")).await;
            state
                .lock_db_for_ipc()
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER reject_terminal BEFORE INSERT ON session_details
                 BEGIN SELECT RAISE(ABORT, 'injected terminal failure'); END;",
                )
                .unwrap();
            state
                .upsert_session_async(spilled_detail("id", "a.example"))
                .await;
            install_delete_abort_trigger(&state, "1");

            assert!(state.clear_sessions().await.is_err());
            let visible = state.read_session_detail("id").unwrap().unwrap();
            assert_eq!(visible.summary.status_code, 200);
            assert!(visible.response_body.is_some());
            drop_delete_abort_trigger(&state);
            state.clear_sessions().await.unwrap();

            assert!(state.read_session_detail("id").unwrap().is_none());
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn joining_a_stopped_collector_releases_unfinished_deletions() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let epoch = state.session_generation();
            state
                .upsert_captured_sessions(vec![
                    (epoch, pending_detail("old")),
                    (epoch, pending_detail("retained")),
                ])
                .await;
            state.delete_sessions(vec!["old".into()]).await.unwrap();
            assert_eq!(
                state.pending_captures().ids.get("old"),
                Some(&super::PendingCapture::Deleted)
            );

            state.release_stopped_capture_removals();

            assert!(state.pending_captures().ids.is_empty());
            state
                .delete_sessions(vec!["retained".into()])
                .await
                .unwrap();
            assert!(state.pending_captures().ids.is_empty());
            state
                .upsert_captured_sessions(vec![(epoch, pending_detail("new"))])
                .await;
            state.delete_sessions(vec!["new".into()]).await.unwrap();
            state
                .upsert_captured_sessions(vec![(
                    epoch,
                    build_detail(&build_summary("new", "a.example")),
                )])
                .await;
            assert!(state.read_sessions().is_empty());
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn failed_eviction_announces_the_restored_terminal_once() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            state.set_summary_max_for_tests(1);
            state.set_focused_hosts(vec!["focused.example".to_string()]);
            state
                .upsert_session_async(build_detail(&build_summary("keep", "focused.example")))
                .await;
            install_delete_abort_trigger(&state, "OLD.id = 'other'");
            state.take_session_events();
            let epoch = state.session_generation();

            state
                .upsert_captured_sessions(vec![
                    (epoch, pending_detail("other")),
                    (epoch, build_detail(&build_summary("other", "a.example"))),
                ])
                .await;

            let sequence = completion_sequence(&state, "other").unwrap();
            assert_eq!(state.cache.find_summary("other").unwrap().status_code, 200);
            assert_eq!(
                state.take_session_events(),
                [
                    SessionEventRecord::SessionUpsert("other".into()),
                    SessionEventRecord::SessionCompleted {
                        session_id: "other".into(),
                        sequence,
                    },
                ]
            );
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn pending_and_terminal_in_one_batch_emit_completion_only_after_terminal() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let epoch = state.session_generation();
            let terminal = build_detail(&build_summary("a", "a.example"));

            state
                .upsert_captured_sessions(vec![(epoch, pending_detail("a")), (epoch, terminal)])
                .await;

            let sequence = completion_sequence(&state, "a").unwrap();
            assert_eq!(
                state.take_session_events(),
                vec![
                    SessionEventRecord::SessionUpsert("a".into()),
                    SessionEventRecord::SessionUpsert("a".into()),
                    SessionEventRecord::SessionCompleted {
                        session_id: "a".into(),
                        sequence,
                    },
                ]
            );
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn delete_one_filters_only_its_own_late_terminal_in_a_mixed_batch() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let epoch = state.session_generation();
            state
                .upsert_captured_sessions(vec![
                    (epoch, pending_detail("a")),
                    (epoch, pending_detail("b")),
                ])
                .await;
            state.delete_sessions(vec!["a".into()]).await.unwrap();
            state.take_session_events();

            state
                .upsert_captured_sessions(vec![
                    (epoch, spilled_detail("a", "a.example")),
                    (epoch, spilled_detail("b", "a.example")),
                ])
                .await;

            assert_eq!(session_ids(&state), ["b"]);
            assert!(!dir.join("a").exists());
            assert_eq!(session_row_count(&state), 1);
            let sequence = completion_sequence(&state, "b").unwrap();
            assert_eq!(
                state.take_session_events(),
                vec![
                    SessionEventRecord::SessionUpsert("b".into()),
                    SessionEventRecord::SessionCompleted {
                        session_id: "b".into(),
                        sequence
                    },
                ]
            );
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn clear_others_keeps_the_retained_pending_session_and_its_frames() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let epoch = state.session_generation();
            state
                .upsert_captured_sessions(vec![
                    (epoch, pending_detail("remove")),
                    (epoch, pending_detail("keep")),
                ])
                .await;
            let frame = aiproxy_db::WsMessageRow {
                id: "frame".into(),
                session_id: "keep".into(),
                direction: "clientToServer".into(),
                timestamp: "2026-04-15T00:00:00Z".into(),
                opcode: "text".into(),
                payload_text: Some("ok".into()),
                payload_size: 2,
                fin: true,
                truncated: false,
            };

            state.delete_sessions_except("keep").await.unwrap();
            let mut handshake = build_summary("keep", "a.example");
            handshake.status_code = 101;
            state
                .upsert_captured_sessions(vec![
                    (epoch, build_detail(&handshake)),
                    (epoch, spilled_detail("remove", "a.example")),
                ])
                .await;
            state.insert_ws_message_at_generation(frame, epoch).await;

            assert_eq!(session_ids(&state), ["keep"]);
            assert_eq!(session_row_count(&state), 1);
            assert!(completion_sequence(&state, "keep").is_some());
            let conn = state.lock_db_for_ipc().unwrap();
            assert_eq!(
                aiproxy_db::sessions::count_ws_messages(&conn, "keep").unwrap(),
                1
            );
            drop(conn);
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn failed_delete_does_not_suppress_pending_completion() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let epoch = state.session_generation();
            state
                .upsert_captured_sessions(vec![(epoch, pending_detail("a"))])
                .await;
            install_delete_abort_trigger(&state, "OLD.id = 'a'");

            assert!(state.delete_sessions(vec!["a".into()]).await.is_err());
            state
                .upsert_captured_sessions(vec![(epoch, spilled_detail("a", "a.example"))])
                .await;

            assert!(completion_sequence(&state, "a").is_some());
            assert_eq!(state.read_sessions()[0].status_code, 200);
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn clear_preserves_new_terminal_only_events_and_filters_older_queued_items() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            let before = state.session_generation();
            state
                .upsert_captured_sessions(vec![(before, pending_detail("old"))])
                .await;
            state.clear_sessions().await.unwrap();
            let after = state.session_generation();
            let mut failure = pending_detail("fresh");
            failure.set_failure(Some(aiproxy_proxy_core::SessionFailure::proxy(
                "connect_failed",
                "Synthetic CONNECT failure",
            )));

            state
                .upsert_captured_sessions(vec![
                    (before, pending_detail("queued")),
                    (after, failure),
                    (before, spilled_detail("old", "a.example")),
                ])
                .await;

            assert_eq!(session_ids(&state), ["fresh"]);
            assert_eq!(session_row_count(&state), 1);
            assert!(completion_sequence(&state, "fresh").is_some());
            assert!(!dir.join("old").exists());
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    #[test]
    fn eviction_does_not_delete_a_session_reinserted_in_the_same_batch() {
        tauri::async_runtime::block_on(async {
            let (state, dir) = empty_state();
            state.set_summary_max_for_tests(1);
            let epoch = state.session_generation();
            state
                .upsert_captured_sessions(vec![(epoch, pending_detail("old"))])
                .await;

            state
                .upsert_captured_sessions(vec![
                    (epoch, spilled_detail("new", "a.example")),
                    (epoch, spilled_detail("old", "a.example")),
                ])
                .await;

            assert_eq!(session_ids(&state), ["old"]);
            assert_eq!(session_row_count(&state), 1);
            assert!(completion_sequence(&state, "old").is_some());
            assert!(dir.join("old").is_dir());
            assert!(!dir.join("new").exists());
            let _ = std::fs::remove_dir_all(dir);
        });
    }

    // P1-2: a failed start/restart must not keep reporting `running = true`
    // after the previous listener was torn down — the renderer polled "running",
    // the Agent status file claimed capture was live, and the OS proxy could stay
    // pointed at a dead port.
    #[test]
    fn failed_start_rollback_clears_running_status() {
        let (state, body_store_dir) = empty_state();
        state.start_proxy(8080, true, true, "default".to_string());
        assert!(state.read_status().running);

        let status = state.rollback_failed_start("default".to_string());

        assert!(!status.running, "a failed start must not stay 'running'");
        assert!(!state.read_status().running);
        assert!(status.started_at.is_none());
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // P1-2: when the OS proxy is still applied we keep the flag (the user may
    // retry, which reapplies it) but surface the recovery warning so the UI can
    // explain that the setting may now point at a stopped proxy.
    #[test]
    fn failed_start_rollback_warns_when_system_proxy_is_enabled() {
        let (state, body_store_dir) = empty_state();
        state.start_proxy(8080, true, true, "default".to_string());
        state.set_system_proxy_enabled(true);

        let status = state.rollback_failed_start("default".to_string());

        assert!(!status.running);
        assert!(status.system_proxy_enabled);
        assert!(
            status
                .system_proxy_recovery_warning
                .as_deref()
                .is_some_and(|warning| warning.contains("system proxy")),
            "expected a recovery warning, got {:?}",
            status.system_proxy_recovery_warning
        );
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn failed_clear_restores_terminal_tunnel_updates_received_while_deleting() {
        let (state, body_store_dir) = empty_state();
        let started_at = format_timestamp(chrono::Utc::now() - chrono::Duration::seconds(1));
        let finished_at = format_timestamp(chrono::Utc::now());
        let active = EncryptedTunnelSummary {
            id: "clear-window-tunnel".to_string(),
            workspace_id: "default".to_string(),
            host: "api.example.com".to_string(),
            port: 443,
            reason: aiproxy_proxy_core::EncryptedTunnelReason::IncludeMiss,
            status: aiproxy_proxy_core::EncryptedTunnelStatus::Active,
            started_at: started_at.clone(),
            last_activity_at: started_at.clone(),
            finished_at: None,
            connect_ms: Some(12),
            sent_bytes: 10,
            received_bytes: 20,
            client_address: None,
        };
        state.apply_encrypted_tunnel_update(active);

        let (snapshot, previous_cutoff) = state.clear_encrypted_tunnels_for_clear(None);
        assert!(state.read_encrypted_tunnels().is_empty());

        let mut completed = snapshot[0].clone();
        completed.status = aiproxy_proxy_core::EncryptedTunnelStatus::Completed;
        completed.last_activity_at = finished_at.clone();
        completed.finished_at = Some(finished_at);
        completed.sent_bytes = 4096;
        completed.received_bytes = 8192;
        state.apply_encrypted_tunnel_update(completed);
        assert!(
            state.read_encrypted_tunnels().is_empty(),
            "pre-clear updates stay hidden while the SQLite delete is in flight"
        );

        state.restore_encrypted_tunnels(snapshot, previous_cutoff);
        let restored = state.read_encrypted_tunnels();
        assert_eq!(restored.len(), 1);
        assert_eq!(
            restored[0].status,
            aiproxy_proxy_core::EncryptedTunnelStatus::Completed
        );
        assert_eq!(restored[0].sent_bytes, 4096);
        assert_eq!(restored[0].received_bytes, 8192);
        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // P0-5: "clear other sessions" must commit the SQLite delete before it
    // touches the cache, emits `sessions-removed`, or reports success. A DB
    // error (injected here via a DELETE trigger, which takes the same strict
    // error path as a lock or I/O failure) leaves rows, bodies, cache and UI
    // unchanged and returns Err (the renderer's existing catch shows
    // `clearOthersFailed`). A retry after the error clears must remove all four
    // representations together.
    #[test]
    fn delete_sessions_except_db_failure_keeps_rows_bodies_cache_and_emits_no_removal() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            for id in ["s-1", "s-2", "s-3"] {
                let detail = if id == "s-2" {
                    build_detail(&build_summary(id, "keep.example.com"))
                } else {
                    spilled_detail(id, "api.example.com")
                };
                state.upsert_session_async(detail).await;
            }
            state.take_session_events();
            assert!(body_store_dir.join("s-1").is_dir());
            assert!(body_store_dir.join("s-3").is_dir());

            install_delete_abort_trigger(&state, "OLD.id <> 's-2'");
            let error = state
                .delete_sessions_except("s-2")
                .await
                .expect_err("a failed DB delete must not report success");
            let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
            assert_eq!(payload["code"], "DB_ERROR");

            assert_eq!(
                session_ids(&state),
                vec!["s-1".to_string(), "s-2".to_string(), "s-3".to_string()],
                "cache must not drop sessions whose DB rows survived"
            );
            assert_eq!(session_row_count(&state), 3, "all DB rows must survive");
            assert!(
                body_store_dir.join("s-1").is_dir() && body_store_dir.join("s-3").is_dir(),
                "DB failure must not delete body directories"
            );
            assert!(
                state.read_session_detail("s-1").unwrap().is_some()
                    && state.read_session_detail("s-3").unwrap().is_some(),
                "surviving rows must still be readable with their bodies"
            );
            assert!(
                state.take_session_events().is_empty(),
                "no sessions-removed event may be emitted before the DB commit"
            );

            drop_delete_abort_trigger(&state);
            state
                .delete_sessions_except("s-2")
                .await
                .expect("retry after the DB error is cleared must succeed");

            assert_eq!(session_ids(&state), vec!["s-2".to_string()]);
            assert_eq!(session_row_count(&state), 1);
            assert!(!body_store_dir.join("s-1").exists());
            assert!(!body_store_dir.join("s-3").exists());
            assert!(state.read_session_detail("s-1").unwrap().is_none());
            assert!(state.read_session_detail("s-3").unwrap().is_none());
            assert!(state.read_session_detail("s-2").unwrap().is_some());
            assert_eq!(
                state.take_session_events(),
                vec![SessionEventRecord::SessionsRemoved(vec![
                    "s-1".to_string(),
                    "s-3".to_string()
                ])],
                "the removal event follows the successful DB delete"
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    // P0-5: same contract under a real SQLite lock conflict. A second connection
    // holds the write lock; the SELECT half of the strict delete still runs, but
    // the DELETE fails with SQLITE_BUSY, so no body may be deleted and the cache
    // must keep both sessions. Releasing the lock and retrying must converge.
    #[test]
    fn delete_sessions_except_sqlite_lock_conflict_keeps_rows_bodies_cache_and_retries() {
        tauri::async_runtime::block_on(async {
            let db_dir = std::env::temp_dir().join(format!("aiproxy-db-lock-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&db_dir).unwrap();
            let db_path = db_dir.join("aiproxy.db");
            let conn = aiproxy_db::rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=50;",
            )
            .unwrap();
            aiproxy_db::schema::run_migrations(&conn).unwrap();
            let body_store_dir =
                std::env::temp_dir().join(format!("aiproxy-body-store-{}", Uuid::new_v4()));
            let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
            body_store.ensure_dir().unwrap();
            let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);

            state
                .upsert_session_async(spilled_detail("s-1", "api.example.com"))
                .await;
            state
                .upsert_session_async(build_detail(&build_summary("s-2", "keep.example.com")))
                .await;
            state.take_session_events();
            assert!(body_store_dir.join("s-1").is_dir());

            let blocker = aiproxy_db::rusqlite::Connection::open(&db_path).unwrap();
            blocker.execute_batch("BEGIN IMMEDIATE;").unwrap();
            let error = state
                .delete_sessions_except("s-2")
                .await
                .expect_err("a held SQLite write lock must fail the strict delete");
            let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
            assert_eq!(payload["code"], "DB_ERROR");

            assert_eq!(
                session_ids(&state),
                vec!["s-1".to_string(), "s-2".to_string()]
            );
            assert_eq!(session_row_count(&state), 2);
            assert!(
                body_store_dir.join("s-1").is_dir(),
                "a locked DB must not lose body files"
            );
            assert!(state.read_session_detail("s-1").unwrap().is_some());
            assert!(state.take_session_events().is_empty());

            blocker.execute_batch("ROLLBACK;").unwrap();
            drop(blocker);

            state
                .delete_sessions_except("s-2")
                .await
                .expect("retry after the lock is released succeeds");
            assert_eq!(session_ids(&state), vec!["s-2".to_string()]);
            assert_eq!(session_row_count(&state), 1);
            assert!(!body_store_dir.join("s-1").exists());
            assert_eq!(
                state.take_session_events(),
                vec![SessionEventRecord::SessionsRemoved(vec!["s-1".to_string()])]
            );

            drop(state);
            let _ = std::fs::remove_dir_all(body_store_dir);
            let _ = std::fs::remove_dir_all(db_dir);
        });
    }

    // P0-5: partial success after a DB commit. The rows are gone, so the cache
    // and UI must mirror that removal and the event must be emitted; the error
    // must still be structured with `sessionsDeleted: true` and the failing
    // body cleanup reported, rather than pretending the whole command failed
    // with rows still present.
    #[test]
    fn delete_sessions_except_body_cleanup_failure_reports_partial_success_and_mirrors_commit() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            for id in ["s-1", "s-2"] {
                state
                    .upsert_session_async(build_detail(&build_summary(id, "api.example.com")))
                    .await;
            }
            // A regular file at the session's body-dir path makes `remove_bodies`
            // fail after the DB rows have already been committed as deleted.
            std::fs::write(body_store_dir.join("s-1"), b"not a directory").unwrap();
            state.take_session_events();

            let error = state
                .delete_sessions_except("s-2")
                .await
                .expect_err("body cleanup failure must be surfaced after the DB commit");
            let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
            assert_eq!(payload["code"], "BODY_DELETE_FAILED");
            assert_eq!(payload["details"]["sessionsDeleted"], true);
            assert_eq!(payload["details"]["deletedCount"], 1);
            assert_eq!(
                payload["details"]["bodyDeleteFailures"][0]["sessionId"],
                "s-1"
            );

            assert_eq!(session_ids(&state), vec!["s-2".to_string()]);
            assert_eq!(session_row_count(&state), 1);
            assert!(state.read_session_detail("s-1").unwrap().is_none());
            assert!(state.read_session_detail("s-2").unwrap().is_some());
            assert_eq!(
                state.take_session_events(),
                vec![SessionEventRecord::SessionsRemoved(vec!["s-1".to_string()])],
                "cache/UI mirror the durable deletion even when body cleanup is partial"
            );
            assert!(
                body_store_dir.join("s-1").exists(),
                "the undeletable body path remains for the next clear/startup cleanup"
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    // P0-5: cache-cap eviction uses the same strict delete. When the DB delete
    // fails, the evicted summary is rolled back into the cache (at the front of
    // the eviction order), its body and row survive, and no `session-remove`
    // event is emitted. The next upsert re-evicts those restored oldest
    // summaries and retries the delete, converging DB/body/cache/events.
    #[test]
    fn eviction_db_failure_rolls_back_to_cache_and_retries_on_next_upsert() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            state.set_summary_max_for_tests(2);
            state
                .upsert_session_async(spilled_detail("s-1", "api.example.com"))
                .await;
            state
                .upsert_session_async(build_detail(&build_summary("s-2", "api.example.com")))
                .await;
            state.take_session_events();
            assert!(body_store_dir.join("s-1").is_dir());

            install_delete_abort_trigger(&state, "OLD.id = 's-1'");
            state
                .upsert_session_async(build_detail(&build_summary("s-3", "api.example.com")))
                .await;

            assert_eq!(
                session_ids(&state),
                vec!["s-1".to_string(), "s-2".to_string(), "s-3".to_string()],
                "a failed eviction must keep the evicted summary visible in the cache"
            );
            assert_eq!(session_row_count(&state), 3);
            assert!(
                body_store_dir.join("s-1").is_dir(),
                "a failed eviction must not remove body files"
            );
            assert!(
                state.read_session_detail("s-1").unwrap().is_some(),
                "the still-durable row must remain readable with its body"
            );
            let failed_events = state.take_session_events();
            assert!(
                !failed_events.iter().any(|event| {
                    matches!(event, SessionEventRecord::SessionRemove(id) if id == "s-1")
                }),
                "no session-remove event may be emitted for a failed eviction, got {failed_events:?}"
            );
            assert!(
                failed_events.contains(&SessionEventRecord::SessionUpsert("s-3".to_string())),
                "the newly persisted session is still announced"
            );

            drop_delete_abort_trigger(&state);
            state
                .upsert_session_async(build_detail(&build_summary("s-4", "api.example.com")))
                .await;

            assert_eq!(
                session_ids(&state),
                vec!["s-3".to_string(), "s-4".to_string()],
                "the next upsert retries and completes the pending evictions"
            );
            assert_eq!(session_row_count(&state), 2);
            assert!(!body_store_dir.join("s-1").exists());
            assert!(state.read_session_detail("s-1").unwrap().is_none());
            assert!(state.read_session_detail("s-2").unwrap().is_none());
            assert!(state.read_session_detail("s-3").unwrap().is_some());
            assert!(state.read_session_detail("s-4").unwrap().is_some());
            let s4_sequence =
                completion_sequence(&state, "s-4").expect("s-4 has a committed completion record");
            assert_eq!(
                state.take_session_events(),
                vec![
                    SessionEventRecord::SessionRemove("s-1".to_string()),
                    SessionEventRecord::SessionRemove("s-2".to_string()),
                    SessionEventRecord::SessionUpsert("s-4".to_string()),
                    SessionEventRecord::SessionCompleted {
                        session_id: "s-4".to_string(),
                        sequence: s4_sequence,
                    },
                ]
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    // P0-5 regression guard for the existing strict explicit-id delete: a DB
    // failure must keep the row, body, cache and UI untouched and return Err;
    // after the error clears the retry must still produce the existing success
    // result/event shape.
    #[test]
    fn delete_sessions_db_failure_keeps_rows_bodies_cache_and_emits_no_removal() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            state
                .upsert_session_async(spilled_detail("s-1", "api.example.com"))
                .await;
            state
                .upsert_session_async(build_detail(&build_summary("s-2", "api.example.com")))
                .await;
            state.take_session_events();
            assert!(body_store_dir.join("s-1").is_dir());

            install_delete_abort_trigger(&state, "OLD.id = 's-1'");
            let error = state
                .delete_sessions(vec!["s-1".to_string()])
                .await
                .expect_err("explicit delete must keep its strict DB error semantics");
            let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
            assert_eq!(payload["code"], "DB_ERROR");

            assert_eq!(
                session_ids(&state),
                vec!["s-1".to_string(), "s-2".to_string()]
            );
            assert_eq!(session_row_count(&state), 2);
            assert!(body_store_dir.join("s-1").is_dir());
            assert!(state.read_session_detail("s-1").unwrap().is_some());
            assert!(state.take_session_events().is_empty());

            drop_delete_abort_trigger(&state);
            let result = state
                .delete_sessions(vec!["s-1".to_string()])
                .await
                .expect("retry after the DB error clears succeeds");
            assert_eq!(result.deleted_count, 1);
            assert!(result.missing_session_ids.is_empty());
            assert_eq!(session_ids(&state), vec!["s-2".to_string()]);
            assert_eq!(session_row_count(&state), 1);
            assert!(!body_store_dir.join("s-1").exists());
            assert_eq!(
                state.take_session_events(),
                vec![SessionEventRecord::SessionsRemoved(vec!["s-1".to_string()])]
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }

    // P0-5 regression: when the cache cap evicts the summary upserted in the
    // same call (focused older host protected), that summary must be removed
    // without a trailing `session-upsert` resurrecting an id whose storage row
    // was just deleted.
    #[test]
    fn eviction_of_the_new_summary_emits_only_remove_never_remove_then_upsert() {
        tauri::async_runtime::block_on(async {
            let (state, body_store_dir) = empty_state();
            state.set_summary_max_for_tests(1);
            state.set_focused_hosts(vec!["focused.example.com".to_string()]);
            state
                .upsert_session_async(build_detail(&build_summary("s-1", "focused.example.com")))
                .await;
            state.take_session_events();

            state
                .upsert_session_async(build_detail(&build_summary("s-2", "other.example.com")))
                .await;

            assert_eq!(session_ids(&state), vec!["s-1".to_string()]);
            assert_eq!(session_row_count(&state), 1);
            assert!(state.read_session_detail("s-2").unwrap().is_none());
            assert_eq!(
                state.take_session_events(),
                vec![SessionEventRecord::SessionRemove("s-2".to_string())],
                "evicting a newly upserted summary must not follow remove with upsert"
            );

            let _ = std::fs::remove_dir_all(body_store_dir);
        });
    }
}
