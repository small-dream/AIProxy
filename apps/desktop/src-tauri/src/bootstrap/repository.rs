use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use aiproxy_db::body_store::BodyStore;
use aiproxy_db::protobuf::{
    delete_descriptor_set, delete_session_binding, get_descriptor_set,
    get_descriptor_set_by_sha256, get_session_binding, insert_descriptor_set,
    list_all_session_bindings, list_descriptor_sets, list_session_bindings, upsert_session_binding,
    DescriptorSetRow, SessionBindingRow,
};
use aiproxy_db::rules::{
    MapRunRow, RewriteRunEntryRow, RewriteRunRow, ScriptRunEntryRow, ScriptRunRow, ThrottleRunRow,
};
use aiproxy_proxy_core::{
    MapTrace, ProxySessionSummary, RewriteTrace, ScriptLogLevel, ScriptRunEntryKind,
    ScriptRunOutcome, ScriptTrace, ScriptTraceStage, ThrottleTrace,
};
use serde::Serialize;

use crate::bootstrap::lock_recovery::{
    lock_db_best_effort as lock_best_effort_helper, lock_db_for_ipc as lock_for_ipc_helper,
    lock_db_or_recover as lock_db_or_recover_helper,
};

/// Encapsulates all direct database and body-store I/O.
///
/// `AppState` delegates persistence to this struct so that its own methods
/// focus on coordination (cache updates, event emission, status management).
#[derive(Debug)]
pub(crate) struct Repository {
    db: Arc<Mutex<aiproxy_db::rusqlite::Connection>>,
    body_store: Arc<BodyStore>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BodyDeleteFailure {
    pub session_id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClearSessionsStorageResult {
    pub deleted_count: usize,
    pub body_cleanup_error: Option<String>,
    pub db_lock_wait_ms: u64,
    pub db_delete_ms: u64,
    pub body_detach_ms: u64,
    pub gc_scheduled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeleteSessionsStorageResult {
    pub deleted_count: usize,
    pub missing_session_ids: Vec<String>,
    pub body_delete_failures: Vec<BodyDeleteFailure>,
}

/// One committed `session_completions` row: the authoritative signal that a
/// session's terminal summary + detail transaction has committed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCompletionRecord {
    pub session_id: String,
    pub sequence: i64,
}

/// Result of persisting one session. `completion_sequence` is read back from
/// `session_completions` only after the upsert transaction committed, so it is
/// `None` when the write failed or the session is not terminal yet.
#[derive(Debug, Clone)]
pub(crate) struct PersistedSessionOutcome {
    pub detail: ProxySessionDetail,
    pub completion_sequence: Option<i64>,
}

impl Repository {
    pub fn new(
        db: Arc<Mutex<aiproxy_db::rusqlite::Connection>>,
        body_store: Arc<BodyStore>,
    ) -> Self {
        Self { db, body_store }
    }

    /// Access the underlying DB connection. Prefer using the dedicated methods
    /// below; this accessor exists for callers that need the raw connection
    /// (e.g. `init_from_db` which populates in-memory managers).
    pub fn db(&self) -> &Arc<Mutex<aiproxy_db::rusqlite::Connection>> {
        &self.db
    }

    /// Acquire the DB connection lock for an IPC command handler. Returns a
    /// structured `DB_POISONED` error on poison (fail-closed): a poisoned
    /// `Connection` may have torn statement state and must not be reused for
    /// user-data writes. Use [`Self::lock_best_effort`] for best-effort
    /// internal write paths (which skip on poison) or [`Self::lock_or_recover`]
    /// for read-only paths.
    ///
    /// Thin wrapper over [`lock_recovery::lock_db_for_ipc`]. Command files
    /// that prefer to clone the `Arc` and call inside a `move` closure can
    /// use the free function directly.
    ///
    /// See ADR-005 for the policy rationale.
    pub fn lock_for_ipc(&self) -> Result<MutexGuard<'_, aiproxy_db::rusqlite::Connection>, String> {
        lock_for_ipc_helper(&self.db)
    }

    /// Acquire the DB connection lock for a **read-only** best-effort internal
    /// path (fail-open + log). Use this from session loaders and startup reads
    /// — paths that (a) have no `Result` channel to the user, AND (b) only
    /// **read** the DB. A poisoned `Connection` may return garbage rows, but
    /// the caller already handles DB errors via `tracing::*`.
    ///
    /// **Do NOT use for write paths** — use [`Self::lock_best_effort`] instead,
    /// which skips the write on poison to avoid corrupting user data.
    /// `category` identifies the caller in logs (e.g. `"startup_load"`).
    ///
    /// See ADR-005 for the policy rationale.
    pub fn lock_or_recover(
        &self,
        category: &'static str,
    ) -> MutexGuard<'_, aiproxy_db::rusqlite::Connection> {
        lock_db_or_recover_helper(&self.db, category)
    }

    /// Acquire the DB connection lock for a best-effort **write** path. On
    /// poison, returns `Err(())` (after logging) so the caller can skip the
    /// write — never write through a poisoned `Connection`. Use this from
    /// session persisters, deleters, and the WS collector. `category`
    /// identifies the caller in logs (e.g. `"session_persistence"`).
    ///
    /// See ADR-005 for the policy rationale.
    pub fn lock_best_effort(
        &self,
        category: &'static str,
    ) -> Result<MutexGuard<'_, aiproxy_db::rusqlite::Connection>, ()> {
        lock_best_effort_helper(&self.db, category)
    }

    /// Access the body store.
    pub fn body_store(&self) -> &Arc<BodyStore> {
        &self.body_store
    }

    // ------------------------------------------------------------------
    // Protobuf descriptor sets, session bindings and completion records
    //
    // Every method acquires the same DB mutex as the rest of the desktop
    // persistence layer through `lock_for_ipc`; DB errors are mapped to the
    // structured IPC error contract instead of leaking a bare string.
    // ------------------------------------------------------------------

    fn protobuf_db_error(context: &str, error: aiproxy_db::DbError) -> String {
        persistence_error("INTERNAL_ERROR", format!("{context}: {error}"))
    }

    pub fn list_protobuf_descriptor_sets(&self) -> Result<Vec<DescriptorSetRow>, String> {
        let conn = self.lock_for_ipc()?;
        list_descriptor_sets(&conn)
            .map_err(|error| Self::protobuf_db_error("list protobuf descriptor sets", error))
    }

    pub fn get_protobuf_descriptor_set(
        &self,
        descriptor_set_id: &str,
    ) -> Result<Option<DescriptorSetRow>, String> {
        let conn = self.lock_for_ipc()?;
        get_descriptor_set(&conn, descriptor_set_id)
            .map_err(|error| Self::protobuf_db_error("get protobuf descriptor set", error))
    }

    pub fn get_protobuf_descriptor_set_by_sha256(
        &self,
        sha256: &str,
    ) -> Result<Option<DescriptorSetRow>, String> {
        let conn = self.lock_for_ipc()?;
        get_descriptor_set_by_sha256(&conn, sha256).map_err(|error| {
            Self::protobuf_db_error("get protobuf descriptor set by sha256", error)
        })
    }

    pub fn insert_protobuf_descriptor_set(
        &self,
        row: &DescriptorSetRow,
    ) -> Result<DescriptorSetRow, String> {
        let conn = self.lock_for_ipc()?;
        insert_descriptor_set(&conn, row)
            .map_err(|error| Self::protobuf_db_error("insert protobuf descriptor set", error))
    }

    pub fn delete_protobuf_descriptor_set(&self, descriptor_set_id: &str) -> Result<bool, String> {
        let conn = self.lock_for_ipc()?;
        delete_descriptor_set(&conn, descriptor_set_id)
            .map_err(|error| Self::protobuf_db_error("delete protobuf descriptor set", error))
    }

    pub fn list_protobuf_session_bindings(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<SessionBindingRow>, String> {
        let conn = self.lock_for_ipc()?;
        let result = match session_id {
            Some(session_id) => list_session_bindings(&conn, session_id),
            None => list_all_session_bindings(&conn),
        };
        result.map_err(|error| Self::protobuf_db_error("list protobuf session bindings", error))
    }

    #[allow(dead_code)] // confirm/decode read the binding inside their single atomic lock
    pub fn get_protobuf_session_binding(
        &self,
        session_id: &str,
        part: &str,
    ) -> Result<Option<SessionBindingRow>, String> {
        let conn = self.lock_for_ipc()?;
        get_session_binding(&conn, session_id, part)
            .map_err(|error| Self::protobuf_db_error("get protobuf session binding", error))
    }

    #[allow(dead_code)] // confirm writes the binding inside its single atomic lock
    pub fn upsert_protobuf_session_binding(
        &self,
        binding: &SessionBindingRow,
    ) -> Result<SessionBindingRow, String> {
        let conn = self.lock_for_ipc()?;
        upsert_session_binding(&conn, binding)
            .map_err(|error| Self::protobuf_db_error("upsert protobuf session binding", error))
    }

    pub fn delete_protobuf_session_binding(
        &self,
        session_id: &str,
        part: &str,
    ) -> Result<bool, String> {
        let conn = self.lock_for_ipc()?;
        delete_session_binding(&conn, session_id, part)
            .map_err(|error| Self::protobuf_db_error("delete protobuf session binding", error))
    }

    /// List committed completion records ordered by their durable sequence.
    /// Databases created before `session_completions` existed simply have no
    /// records; they must not fail the desktop startup history load.
    pub fn list_session_completion_records(&self) -> Result<Vec<SessionCompletionRecord>, String> {
        let conn = self.lock_for_ipc()?;
        read_session_completion_records(&conn)
            .map_err(|error| Self::protobuf_db_error("list session completion records", error))
    }

    // ------------------------------------------------------------------
    // Session storage lifecycle
    // ------------------------------------------------------------------

    /// Clear all session data from SQLite and BodyStore.
    ///
    /// M29: the DB clear and the body-store clear are not atomic. P2 4.2-7:
    /// they are ordered so a failure keeps both stores consistent — blob files
    /// are only reclaimed once the DB rows referencing them are gone. If the
    /// DB clear fails (poison or DB error) the body clear is skipped: deleting
    /// the files anyway would strand every surviving row behind dangling body
    /// refs, whereas keeping them merely delays reclamation until the next
    /// successful clear. The reverse failure (bodies fail after the rows are
    /// gone) leaves harmless orphans; the background rescan retries it once.
    pub fn clear_all_sessions(&self) {
        let started = Instant::now();

        // Fail-closed on poison (logged by lock_db_best_effort): skip the DB
        // clear rather than write through a potentially torn Connection — and
        // skip the body clear with it.
        let db_started = Instant::now();
        let db_cleared = match self.lock_best_effort("session_clear") {
            Ok(conn) => match aiproxy_db::sessions::clear_all_sessions(&conn)
                .and_then(|()| aiproxy_db::test_timelines::clear_all(&conn))
            {
                Ok(()) => true,
                Err(error) => {
                    tracing::error!(
                        component = "desktop.persistence",
                        event = "clear_session_storage_db_failed",
                        error = %error,
                        "clear_session_storage_db_failed"
                    );
                    false
                }
            },
            Err(()) => false,
        };
        let db_delete_ms = db_started.elapsed().as_millis() as u64;

        if !db_cleared {
            tracing::warn!(
                component = "desktop.persistence",
                event = "session_storage_clear_skipped",
                db_delete_ms,
                total_ms = started.elapsed().as_millis() as u64,
                "session_storage_clear_skipped"
            );
            return;
        }

        let detach_started = Instant::now();
        let (gc_scheduled, body_cleanup_error) = match self.body_store.detach_all_for_gc() {
            Ok(Some(tombstone)) => {
                tracing::info!(
                    component = "desktop.persistence",
                    event = "body_detach_succeeded",
                    tombstone = %tombstone.display(),
                    "body_detach_succeeded"
                );
                spawn_gc_purge(Arc::clone(&self.body_store), tombstone);
                (true, None)
            }
            Ok(None) => (false, None),
            Err(detach_error) => {
                tracing::warn!(
                    component = "desktop.persistence",
                    event = "body_detach_failed_falling_back",
                    error = %detach_error,
                    "body_detach_failed_falling_back"
                );
                let fallback_error = self.body_store.clear_all().err().map(|error| {
                    tracing::error!(
                        component = "desktop.persistence",
                        event = "clear_session_storage_bodies_failed",
                        error = %error,
                        "clear_session_storage_bodies_failed"
                    );
                    error.to_string()
                });
                (false, fallback_error)
            }
        };
        let body_detach_ms = detach_started.elapsed().as_millis() as u64;

        if body_cleanup_error.is_some() {
            // M29: fire-and-forget rescan so a transient FS error does not
            // leave orphan blobs indefinitely. The cloned Arcs keep the store
            // alive for the background task.
            //
            // M-1: snapshot the survivors at the point of failure. The retry
            // thread deletes ONLY these names, so bodies written by sessions
            // captured after this clear can never be wiped by the un-serialized
            // retry (fresh session directories have new UUID names that are
            // not in the snapshot).
            match self.body_store.snapshot_entry_names() {
                Ok(stale_entries) if !stale_entries.is_empty() => {
                    self.spawn_body_rescan(stale_entries);
                }
                Ok(_) => {
                    // Nothing survived the failed fallback clear — either the
                    // clear removed everything before its final (reported)
                    // error, or the store was empty. No retry target list, so
                    // nothing to rescan.
                    tracing::debug!(
                        component = "desktop.persistence",
                        event = "body_rescan_skipped_empty_snapshot",
                        "body rescan skipped: no stale body entries left to retry"
                    );
                }
                Err(error) => {
                    // No snapshot → no safe retry target list. Skip the retry
                    // entirely: orphan blobs persist until the next clear or
                    // the startup sweep, which is safer than an un-scoped wipe.
                    tracing::warn!(
                        component = "desktop.persistence",
                        event = "body_rescan_snapshot_failed",
                        error = %error,
                        "body rescan skipped: could not snapshot stale body entries"
                    );
                }
            }
        }

        tracing::info!(
            component = "desktop.persistence",
            event = "session_storage_cleared",
            db_delete_ms,
            body_detach_ms,
            gc_scheduled,
            total_ms = started.elapsed().as_millis() as u64,
            "session_storage_cleared"
        );
    }

    /// Clear every persisted session and body for Agent control. Unlike the
    /// startup cleanup path, failures are returned so an Agent never receives
    /// a false success when SQLite or the body store rejected the operation.
    pub async fn clear_all_sessions_result(&self) -> Result<ClearSessionsStorageResult, String> {
        let db = Arc::clone(&self.db);
        let body_store = Arc::clone(&self.body_store);
        tauri::async_runtime::spawn_blocking(move || {
            let lock_started = Instant::now();
            let conn = lock_for_ipc_helper(&db)?;
            let db_lock_wait_ms = lock_started.elapsed().as_millis() as u64;

            let db_started = Instant::now();
            let count = conn
                .query_row("SELECT COUNT(*) FROM session_summaries", [], |row| {
                    row.get::<_, i64>(0)
                })
                .map_err(|error| {
                    persistence_error("DB_ERROR", format!("count sessions: {error}"))
                })? as usize;
            aiproxy_db::sessions::clear_all_sessions(&conn).map_err(|error| {
                persistence_error("DB_ERROR", format!("clear sessions: {error}"))
            })?;
            aiproxy_db::test_timelines::clear_all(&conn).map_err(|error| {
                persistence_error("DB_ERROR", format!("clear test timelines: {error}"))
            })?;
            let db_delete_ms = db_started.elapsed().as_millis() as u64;
            // Release the global DB lock before deleting potentially many
            // body files. The database rows are already committed and the
            // body store has its own path isolation, so holding the connection
            // mutex here would only block unrelated reads and writes.
            drop(conn);

            let detach_started = Instant::now();
            let (gc_scheduled, body_cleanup_error) = match body_store.detach_all_for_gc() {
                Ok(Some(tombstone)) => {
                    tracing::info!(
                        component = "desktop.persistence",
                        event = "body_detach_succeeded",
                        tombstone = %tombstone.display(),
                        "body_detach_succeeded"
                    );
                    spawn_gc_purge(Arc::clone(&body_store), tombstone);
                    (true, None)
                }
                Ok(None) => (false, None),
                Err(detach_error) => {
                    tracing::warn!(
                        component = "desktop.persistence",
                        event = "body_detach_failed_falling_back",
                        error = %detach_error,
                        "body_detach_failed_falling_back"
                    );
                    let fallback_error = body_store.clear_all().err().map(|error| {
                        tracing::error!(
                            component = "desktop.persistence",
                            event = "clear_session_storage_bodies_failed",
                            error = %error,
                            "clear_session_storage_bodies_failed"
                        );
                        error.to_string()
                    });
                    (false, fallback_error)
                }
            };
            let body_detach_ms = detach_started.elapsed().as_millis() as u64;

            Ok(ClearSessionsStorageResult {
                deleted_count: count,
                body_cleanup_error,
                db_lock_wait_ms,
                db_delete_ms,
                body_detach_ms,
                gc_scheduled,
            })
        })
        .await
        .map_err(|error| {
            persistence_error("INTERNAL_ERROR", format!("clear sessions task: {error}"))
        })?
    }

    /// Remove tombstones left by a previous process before a new clear runs.
    /// Best-effort: a locked tombstone is reported but does not block startup.
    pub fn cleanup_stale_body_gc_dirs(&self) {
        match self.body_store.cleanup_stale_gc_dirs() {
            Ok(outcome) if outcome.failed > 0 => {
                tracing::warn!(
                    component = "desktop.persistence",
                    event = "body_gc_startup_cleanup_incomplete",
                    removed = outcome.removed,
                    failed = outcome.failed,
                    first_error = outcome.first_error.as_deref().unwrap_or(""),
                    "body_gc_startup_cleanup_incomplete"
                );
            }
            Ok(outcome) if outcome.removed > 0 => {
                tracing::info!(
                    component = "desktop.persistence",
                    event = "body_gc_startup_cleanup_completed",
                    removed = outcome.removed,
                    "body_gc_startup_cleanup_completed"
                );
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(
                    component = "desktop.persistence",
                    event = "body_gc_startup_cleanup_failed",
                    error = %error,
                    "body_gc_startup_cleanup_failed"
                );
            }
        }
    }

    /// M29: spawn a background task that retries the removal of body-store
    /// entries that survived a failed fallback clear, once after a short
    /// delay. Idempotent and best-effort — a second failure is logged and
    /// abandoned.
    ///
    /// M-1: `stale_entries` is the snapshot taken when the fallback clear
    /// failed. The retry deletes ONLY those names — it never runs a full
    /// `clear_all()`, which raced against sessions captured after the clear
    /// command returned and deleted their bodies while their DB rows stayed
    /// committed.
    fn spawn_body_rescan(&self, stale_entries: Vec<String>) {
        let body_store = Arc::clone(&self.body_store);
        std::thread::spawn(move || {
            // Brief back-off so a transient FS condition (e.g. an in-flight
            // writer finishing a create_dir_all) can clear before the retry.
            std::thread::sleep(std::time::Duration::from_millis(500));
            match body_store.remove_snapshotted_entries(&stale_entries) {
                Ok(()) => {
                    tracing::info!(
                        component = "desktop.persistence",
                        event = "body_rescan_clear_succeeded",
                        "body rescan retry cleared orphan blobs after initial failure"
                    );
                }
                Err(error) => {
                    tracing::error!(
                        component = "desktop.persistence",
                        event = "body_rescan_clear_failed",
                        error = %error,
                        "body rescan retry failed; orphan blobs may persist until next clear"
                    );
                }
            }
        });
    }

    /// Delete sessions by ID (DB + body files). Synchronous, best-effort variant
    /// kept for callers already on a blocking thread. The DB delete must succeed
    /// before any body file is touched: when SQLite fails (poison, lock, I/O) the
    /// surviving rows keep their bodies, so the failure stays recoverable instead
    /// of turning into dangling body references. Prefer the strict async
    /// [`Self::delete_sessions_and_bodies_result`] whenever the caller can
    /// observe a `Result`.
    #[allow(dead_code)] // synchronous API; the hot path uses delete_sessions_and_bodies_result
    pub fn delete_sessions_by_ids(&self, ids: &[String]) {
        // Fail-closed on poison: skip the DB delete and the body cleanup with it.
        let conn = match self.lock_best_effort("session_delete") {
            Ok(conn) => conn,
            Err(()) => return,
        };
        if let Err(error) = aiproxy_db::sessions::delete_sessions_by_ids(&conn, ids) {
            tracing::error!(
                component = "desktop.persistence",
                event = "clear_sessions_db_failed",
                error = %error,
                "clear_sessions_db_failed"
            );
            return;
        }
        // Release the global DB lock before touching the file system.
        drop(conn);

        for id in ids {
            if let Err(error) = self.body_store.remove_bodies(id) {
                tracing::error!(
                    component = "desktop.persistence",
                    event = "clear_sessions_body_remove_failed",
                    session_id = %id,
                    error = %error,
                    "clear_sessions_body_remove_failed"
                );
            }
        }
    }

    /// Delete explicit session ids strictly and return the ids that did not
    /// exist. This is the single delete path for the UI batch-delete command,
    /// "clear other sessions", Agent control and cache-cap eviction, so counts,
    /// missing ids, and storage failures are observable everywhere.
    ///
    /// Ordering is fail-safe: the DB rows are deleted and committed first; only
    /// then are body files removed (outside the DB lock). A DB failure returns
    /// `Err` before any body is touched, so the surviving rows keep their bodies.
    /// Body cleanup failures happen after the commit and are reported separately
    /// via [`DeleteSessionsStorageResult::body_delete_failures`].
    pub async fn delete_sessions_and_bodies_result(
        &self,
        ids: Vec<String>,
    ) -> Result<DeleteSessionsStorageResult, String> {
        let db = Arc::clone(&self.db);
        let body_store = Arc::clone(&self.body_store);
        tauri::async_runtime::spawn_blocking(move || delete_sessions_impl(&db, &body_store, &ids))
            .await
            .map_err(|error| {
                persistence_error("INTERNAL_ERROR", format!("delete sessions task: {error}"))
            })?
    }

    /// Load a session detail row from the database for an IPC-reachable path,
    /// with tracing. Fail-closed on poison: returns a structured `DB_POISONED`
    /// error so session-detail IPC commands stay consistent with all other IPC
    /// DB commands.
    ///
    /// Only a missing row returns `Ok(None)`. Query, row-decode, and I/O errors
    /// return a structured `INTERNAL_ERROR` so callers can distinguish "the
    /// session does not exist" from "the database could not be read" and never
    /// report a database failure as `SESSION_NOT_FOUND`. See ADR-005.
    pub fn load_session_detail_for_ipc(
        &self,
        session_id: &str,
    ) -> Result<Option<aiproxy_db::sessions::SessionDetailRow>, String> {
        let conn = self.lock_for_ipc()?;
        match aiproxy_db::sessions::load_session_detail(&conn, session_id) {
            Ok(Some(row)) => {
                tracing::debug!(
                    component = "desktop.persistence",
                    event = "session_detail_db_hit",
                    session_id = %session_id,
                    "session_detail_db_hit"
                );
                Ok(Some(row))
            }
            Ok(None) => {
                tracing::warn!(
                    component = "desktop.persistence",
                    event = "session_detail_db_miss",
                    session_id = %session_id,
                    "session_detail_db_miss"
                );
                Ok(None)
            }
            Err(error) => {
                tracing::error!(
                    component = "desktop.persistence",
                    event = "load_session_detail_failed",
                    session_id = %session_id,
                    error = %error,
                    "load_session_detail_failed"
                );
                Err(persistence_error(
                    "INTERNAL_ERROR",
                    format!("load session detail for session '{session_id}': {error}"),
                ))
            }
        }
    }

    /// Load a session summary row from the database for an IPC-reachable path,
    /// with tracing. Fail-closed on poison (returns `DB_POISONED`). Returns
    /// `Ok(None)` only when the row is missing; DB/query/decode errors are
    /// returned as structured `INTERNAL_ERROR`. See
    /// [`load_session_detail_for_ipc`]. See ADR-005.
    pub fn load_session_summary_for_ipc(
        &self,
        session_id: &str,
    ) -> Result<Option<aiproxy_db::sessions::SessionSummaryRow>, String> {
        let conn = self.lock_for_ipc()?;
        match aiproxy_db::sessions::load_session_summary(&conn, session_id) {
            Ok(Some(row)) => {
                tracing::debug!(
                    component = "desktop.persistence",
                    event = "session_summary_db_hit",
                    session_id = %session_id,
                    "session_summary_db_hit"
                );
                Ok(Some(row))
            }
            Ok(None) => {
                tracing::warn!(
                    component = "desktop.persistence",
                    event = "session_summary_db_miss",
                    session_id = %session_id,
                    "session_summary_db_miss"
                );
                Ok(None)
            }
            Err(error) => {
                tracing::error!(
                    component = "desktop.persistence",
                    event = "load_session_summary_failed",
                    session_id = %session_id,
                    error = %error,
                    "load_session_summary_failed"
                );
                Err(persistence_error(
                    "INTERNAL_ERROR",
                    format!("load session summary for session '{session_id}': {error}"),
                ))
            }
        }
    }

    // -- low-level accessors (kept for callers that need raw Result) -----

    /// Load a session detail row from the database.
    #[allow(dead_code)] // available for callers that want raw Result
    pub fn load_session_detail_row(
        &self,
        session_id: &str,
    ) -> Result<Option<aiproxy_db::sessions::SessionDetailRow>, String> {
        let conn = self.lock_or_recover("session_detail_row_load");
        aiproxy_db::sessions::load_session_detail(&conn, session_id).map_err(|e| e.to_string())
    }

    /// Load a session summary row from the database.
    #[allow(dead_code)] // available for callers that want raw Result
    pub fn load_session_summary_row(
        &self,
        session_id: &str,
    ) -> Result<Option<aiproxy_db::sessions::SessionSummaryRow>, String> {
        let conn = self.lock_or_recover("session_summary_row_load");
        aiproxy_db::sessions::load_session_summary(&conn, session_id).map_err(|e| e.to_string())
    }

    /// Persist a single session (summary + detail rows) to SQLite.
    /// Body spill MUST be done by the caller before calling this.
    #[allow(dead_code)] // transitional
    pub fn upsert_session_rows(
        &self,
        summary_row: &aiproxy_db::sessions::SessionSummaryRow,
        detail_row: &aiproxy_db::sessions::SessionDetailRow,
    ) {
        // Fail-closed on poison: skip the upsert rather than write through a
        // potentially torn Connection.
        let conn = match self.lock_best_effort("session_upsert") {
            Ok(conn) => conn,
            Err(()) => return,
        };
        if let Err(e) = aiproxy_db::sessions::upsert_session(&conn, summary_row, detail_row) {
            tracing::error!(
                component = "desktop.persistence",
                event = "session_upsert_db_failed",
                error = %e,
                "session_upsert_db_failed"
            );
        }
    }

    // ------------------------------------------------------------------
    // Trace persistence
    //
    // Low-level per-category methods have been removed in favour of
    // `persist_all_traces` which batches all four categories in one
    // pass and is called from `persist_session_full` /
    // `persist_session_batch_full`.  See the internal `_impl` helpers
    // at the bottom of the file for the actual DB interactions.
    // ------------------------------------------------------------------
}

// ---------------------------------------------------------------------------
// Internal trace-persistence helpers (operate on a locked connection)
// ---------------------------------------------------------------------------

fn persist_script_traces_impl(
    conn: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
    workspace_id: &str,
    summary: &ProxySessionSummary,
    traces: &[ScriptTrace],
) -> Result<(), String> {
    let created_at = summary.finished_at.clone();
    let runs: Vec<ScriptRunRow> = traces
        .iter()
        .enumerate()
        .map(|(index, trace)| ScriptRunRow {
            id: format!("{session_id}-script-run-{index}"),
            session_id: session_id.to_string(),
            rule_id: trace.rule_id.clone(),
            workspace_id: workspace_id.to_string(),
            stage: match trace.stage {
                ScriptTraceStage::Request => "request".to_string(),
                ScriptTraceStage::Response => "response".to_string(),
            },
            outcome: match trace.outcome {
                ScriptRunOutcome::Success => "success".to_string(),
                ScriptRunOutcome::Skipped => "skipped".to_string(),
                ScriptRunOutcome::RuntimeError => "runtimeError".to_string(),
                ScriptRunOutcome::TimedOut => "timedOut".to_string(),
                ScriptRunOutcome::InvalidResult => "invalidResult".to_string(),
            },
            duration_ms: trace.duration_ms,
            created_at: created_at.clone(),
        })
        .collect();

    let entries: Vec<ScriptRunEntryRow> = traces
        .iter()
        .enumerate()
        .flat_map(|(run_index, trace)| {
            trace
                .entries
                .iter()
                .enumerate()
                .map(move |(entry_index, entry)| ScriptRunEntryRow {
                    id: format!("{session_id}-script-run-{run_index}-entry-{entry_index}"),
                    run_id: format!("{session_id}-script-run-{run_index}"),
                    kind: match entry.kind {
                        ScriptRunEntryKind::Log => "log".to_string(),
                        ScriptRunEntryKind::Extraction => "extraction".to_string(),
                        ScriptRunEntryKind::Error => "error".to_string(),
                    },
                    level: entry.level.as_ref().map(|level| match level {
                        ScriptLogLevel::Debug => "debug".to_string(),
                        ScriptLogLevel::Info => "info".to_string(),
                        ScriptLogLevel::Warn => "warn".to_string(),
                        ScriptLogLevel::Error => "error".to_string(),
                    }),
                    key: entry.key.clone(),
                    message: entry.message.clone(),
                    payload_json: entry.payload_json.clone(),
                    seq: entry.sequence,
                })
        })
        .collect();

    aiproxy_db::rules::replace_script_runs_for_session(conn, session_id, &runs, &entries)
        .map_err(|e| e.to_string())
}

fn persist_rewrite_traces_impl(
    conn: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
    workspace_id: &str,
    summary: &ProxySessionSummary,
    traces: &[RewriteTrace],
) -> Result<(), String> {
    let created_at = summary.finished_at.clone();
    let runs: Vec<RewriteRunRow> = traces
        .iter()
        .enumerate()
        .map(|(index, trace)| RewriteRunRow {
            id: format!("{session_id}-rewrite-run-{index}"),
            session_id: session_id.to_string(),
            rule_id: trace.rule_id.clone(),
            rule_name: trace.rule_name.clone(),
            workspace_id: workspace_id.to_string(),
            rewrite_type: trace.rewrite_type.clone(),
            stage: trace.stage.clone(),
            outcome: trace.outcome.clone(),
            duration_ms: trace.duration_ms,
            created_at: created_at.clone(),
        })
        .collect();

    let entries: Vec<RewriteRunEntryRow> = traces
        .iter()
        .enumerate()
        .flat_map(|(run_index, trace)| {
            trace
                .entries
                .iter()
                .enumerate()
                .map(move |(entry_index, entry)| RewriteRunEntryRow {
                    id: format!("{session_id}-rewrite-run-{run_index}-entry-{entry_index}"),
                    run_id: format!("{session_id}-rewrite-run-{run_index}"),
                    kind: entry.kind.clone(),
                    key: entry.key.clone(),
                    before_value: entry.before.clone(),
                    after_value: entry.after.clone(),
                    message: entry.message.clone(),
                    seq: entry.sequence,
                })
        })
        .collect();

    aiproxy_db::rules::replace_rewrite_runs_for_session(conn, session_id, &runs, &entries)
        .map_err(|e| e.to_string())
}

fn persist_map_traces_impl(
    conn: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
    workspace_id: &str,
    summary: &ProxySessionSummary,
    traces: &[MapTrace],
) -> Result<(), String> {
    let created_at = summary.finished_at.clone();
    let runs: Vec<MapRunRow> = traces
        .iter()
        .enumerate()
        .map(|(index, trace)| MapRunRow {
            id: format!("{session_id}-map-run-{index}"),
            session_id: session_id.to_string(),
            workspace_id: workspace_id.to_string(),
            rule_id: trace.rule_id.clone(),
            rule_name: trace.rule_name.clone(),
            mode: trace.mode.clone(),
            outcome: trace.outcome.clone(),
            source_pattern: trace.source_pattern.clone(),
            target_value: trace.target_value.clone(),
            original_url: trace.original_url.clone(),
            mapped_url: trace.mapped_url.clone(),
            local_path: trace.local_path.clone(),
            duration_ms: trace.duration_ms,
            sequence: index as u32,
            created_at: created_at.clone(),
        })
        .collect();

    aiproxy_db::rules::replace_map_runs_for_session(conn, session_id, &runs)
        .map_err(|e| e.to_string())
}

fn persist_throttle_traces_impl(
    conn: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
    workspace_id: &str,
    traces: &[ThrottleTrace],
) -> Result<(), String> {
    let now = chrono::Utc::now().to_rfc3339();
    let runs: Vec<ThrottleRunRow> = traces
        .iter()
        .enumerate()
        .map(|(index, trace)| ThrottleRunRow {
            id: format!("{session_id}-throttle-{index}"),
            session_id: session_id.to_string(),
            workspace_id: workspace_id.to_string(),
            profile_id: trace.profile_id.clone(),
            profile_name: trace.profile_name.clone(),
            rule_id: trace.rule_id.clone(),
            rule_name: trace.rule_name.clone(),
            stage: trace.stage.clone(),
            outcome: trace.outcome.clone(),
            delay_ms: trace.delay_ms,
            latency_ms: trace.latency_ms,
            transfer_delay_ms: trace.transfer_delay_ms,
            body_bytes: trace.body_bytes,
            message: trace.message.clone(),
            sequence: index as u32,
            created_at: now.clone(),
        })
        .collect();

    aiproxy_db::rules::replace_throttle_runs_for_session(conn, session_id, &runs)
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// High-level convenience methods — full session persistence
// ---------------------------------------------------------------------------

use aiproxy_db::sessions::SessionDetailRow;
use aiproxy_proxy_core::ProxySessionDetail;

use crate::session_stats;

impl Repository {
    /// Full persistence of a single session: spill bodies → build rows →
    /// upsert summary+detail → persist all traces.  Runs everything inside
    /// `spawn_blocking` so the async runtime stays free.
    pub async fn persist_session_full(
        &self,
        mut detail: ProxySessionDetail,
        workspace_id: &str,
    ) -> PersistedSessionOutcome {
        let db = Arc::clone(&self.db);
        let body_store = Arc::clone(&self.body_store);
        let wid = workspace_id.to_string();
        // Keep a fallback copy: if spawn_blocking panics (JoinError), return the
        // session unchanged so the collector task survives instead of crashing
        // (H9). The session simply won't be persisted in that rare case.
        let fallback = detail.clone();

        match tauri::async_runtime::spawn_blocking(move || {
            // Spill bodies
            let spill_started_at = Instant::now();
            if let Err(error) =
                crate::bootstrap::converters::spill_session_bodies_to_disk(&mut detail, &body_store)
            {
                tracing::error!(
                    component = "desktop.persistence",
                    event = "session_body_spill_failed",
                    error = %error,
                    "session_body_spill_failed"
                );
            }
            let spill_elapsed_us = spill_started_at.elapsed().as_micros();

            let summary_row = crate::bootstrap::converters::proxy_summary_to_row(&detail.summary);
            let row_build_started_at = Instant::now();
            let detail_row =
                crate::bootstrap::converters::proxy_detail_to_row(&detail, &body_store);
            let row_build_elapsed_us = row_build_started_at.elapsed().as_micros();
            log_storage_stats(&detail, &detail_row, spill_elapsed_us, row_build_elapsed_us);

            // Fail-closed on poison: skip the write rather than mutate user
            // data through a potentially torn Connection. Return the detail
            // unchanged (same as the JoinError fallback) — the session simply
            // isn't persisted in this rare case.
            let conn = match crate::bootstrap::lock_recovery::lock_db_best_effort(
                &db,
                "session_persist_full",
            ) {
                Ok(conn) => conn,
                Err(()) => {
                    return PersistedSessionOutcome {
                        detail,
                        completion_sequence: None,
                    };
                }
            };
            let completion_sequence =
                match aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row) {
                    Ok(()) => match session_completion_sequence(&conn, &detail.id) {
                        Ok(sequence) => sequence,
                        Err(error) => {
                            tracing::error!(
                                component = "desktop.persistence",
                                event = "session_completion_sequence_read_failed",
                                session_id = %detail.id,
                                error = %error,
                                "session_completion_sequence_read_failed"
                            );
                            None
                        }
                    },
                    Err(e) => {
                        tracing::error!(
                            component = "desktop.persistence",
                            event = "session_upsert_db_failed",
                            session_id = %detail.id,
                            error = %e,
                            "session_upsert_db_failed"
                        );
                        None
                    }
                };

            persist_all_traces(
                &conn,
                &detail.id,
                &wid,
                &detail.summary,
                &detail.script_traces,
                &detail.rewrite_traces,
                &detail.map_traces,
                &detail.throttle_traces,
            );

            PersistedSessionOutcome {
                detail,
                completion_sequence,
            }
        })
        .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                tracing::error!(
                    component = "desktop.persistence",
                    event = "persist_session_spawn_failed",
                    error = %error,
                    "persist_session_full spawn_blocking failed; returning unpersisted session"
                );
                PersistedSessionOutcome {
                    detail: fallback,
                    completion_sequence: None,
                }
            }
        }
    }

    /// Full persistence of a batch of sessions.  Same pipeline as
    /// `persist_session_full` but acquires the DB lock once for all sessions.
    pub async fn persist_session_batch_full(
        &self,
        mut sessions: Vec<ProxySessionDetail>,
        workspace_id: &str,
    ) -> Vec<PersistedSessionOutcome> {
        let db = Arc::clone(&self.db);
        let body_store = Arc::clone(&self.body_store);
        let wid = workspace_id.to_string();
        // Fallback copy in case spawn_blocking panics (H9): return the sessions
        // unchanged so the collector survives instead of crashing.
        let fallback = sessions.clone();

        match tauri::async_runtime::spawn_blocking(move || {
            for session in sessions.iter_mut() {
                if let Err(error) =
                    crate::bootstrap::converters::spill_session_bodies_to_disk(session, &body_store)
                {
                    tracing::error!(
                        component = "desktop.persistence",
                        event = "session_body_spill_failed",
                        error = %error,
                        "session_body_spill_failed"
                    );
                }
            }

            // Fail-closed on poison: skip the batch write rather than mutate
            // user data through a potentially torn Connection. Return sessions
            // unchanged — they simply aren't persisted in this rare case.
            let conn = match crate::bootstrap::lock_recovery::lock_db_best_effort(
                &db,
                "session_persist_batch",
            ) {
                Ok(conn) => conn,
                Err(()) => {
                    return sessions
                        .into_iter()
                        .map(|detail| PersistedSessionOutcome {
                            detail,
                            completion_sequence: None,
                        })
                        .collect();
                }
            };
            let mut outcomes = Vec::with_capacity(sessions.len());
            for session in sessions {
                let summary_row =
                    crate::bootstrap::converters::proxy_summary_to_row(&session.summary);
                let detail_row =
                    crate::bootstrap::converters::proxy_detail_to_row(&session, &body_store);

                let completion_sequence =
                    match aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row) {
                        Ok(()) => match session_completion_sequence(&conn, &session.id) {
                            Ok(sequence) => sequence,
                            Err(error) => {
                                tracing::error!(
                                    component = "desktop.persistence",
                                    event = "session_completion_sequence_read_failed",
                                    session_id = %session.id,
                                    error = %error,
                                    "session_completion_sequence_read_failed"
                                );
                                None
                            }
                        },
                        Err(e) => {
                            tracing::error!(
                                component = "desktop.persistence",
                                event = "session_upsert_db_failed",
                                session_id = %session.id,
                                error = %e,
                                "session_upsert_db_failed"
                            );
                            None
                        }
                    };

                persist_all_traces(
                    &conn,
                    &session.id,
                    &wid,
                    &session.summary,
                    &session.script_traces,
                    &session.rewrite_traces,
                    &session.map_traces,
                    &session.throttle_traces,
                );

                outcomes.push(PersistedSessionOutcome {
                    detail: session,
                    completion_sequence,
                });
            }

            outcomes
        })
        .await
        {
            Ok(outcomes) => outcomes,
            Err(error) => {
                tracing::error!(
                    component = "desktop.persistence",
                    event = "persist_session_batch_spawn_failed",
                    error = %error,
                    "persist_session_batch_full spawn_blocking failed; returning unpersisted sessions"
                );
                fallback
                    .into_iter()
                    .map(|detail| PersistedSessionOutcome {
                        detail,
                        completion_sequence: None,
                    })
                    .collect()
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn log_storage_stats(
    detail: &ProxySessionDetail,
    row: &SessionDetailRow,
    spill_elapsed_us: u128,
    row_build_elapsed_us: u128,
) {
    if !session_stats::is_enabled() {
        return;
    }

    let request_body_storage = detail
        .request_body
        .as_ref()
        .map_or("none", |body| body.storage_kind());
    let response_body_storage = detail
        .response_body
        .as_ref()
        .map_or("none", |body| body.storage_kind());
    let request_body_resident_bytes = detail
        .request_body
        .as_ref()
        .map_or(0, |body| body.resident_memory_bytes_estimate());
    let response_body_resident_bytes = detail
        .response_body
        .as_ref()
        .map_or(0, |body| body.resident_memory_bytes_estimate());

    session_stats::record(
        "session_storage_stats",
        &[
            ("session_id", detail.id.clone()),
            ("method", detail.summary.method.clone()),
            ("status_code", detail.summary.status_code.to_string()),
            (
                "resident_memory_bytes_estimate",
                detail.resident_memory_bytes_estimate().to_string(),
            ),
            (
                "summary_memory_bytes_estimate",
                detail.summary.resident_memory_bytes_estimate().to_string(),
            ),
            ("request_body_storage", request_body_storage.to_string()),
            (
                "request_body_resident_bytes",
                request_body_resident_bytes.to_string(),
            ),
            ("response_body_storage", response_body_storage.to_string()),
            (
                "response_body_resident_bytes",
                response_body_resident_bytes.to_string(),
            ),
            (
                "db_row_text_bytes",
                crate::bootstrap::converters::estimate_session_detail_row_text_bytes(row)
                    .to_string(),
            ),
            (
                "request_body_ref_bytes",
                row.request_body_ref
                    .as_ref()
                    .map_or(0, |value| value.len())
                    .to_string(),
            ),
            (
                "response_body_ref_bytes",
                row.response_body_ref
                    .as_ref()
                    .map_or(0, |value| value.len())
                    .to_string(),
            ),
            (
                "raw_request_head_bytes",
                row.raw_request
                    .as_ref()
                    .map_or(0, |value| value.len())
                    .to_string(),
            ),
            (
                "raw_response_head_bytes",
                row.raw_response
                    .as_ref()
                    .map_or(0, |value| value.len())
                    .to_string(),
            ),
            ("spill_elapsed_us", spill_elapsed_us.to_string()),
            ("row_build_elapsed_us", row_build_elapsed_us.to_string()),
        ],
    );
}

/// Delete a detached body directory in the background.
///
/// The caller has already atomically moved the live `bodies/` directory to a
/// sibling tombstone and recreated an empty live directory. A failure here is
/// intentionally non-fatal for the clear command: the DB is already committed
/// and old bodies are no longer reachable, so the tombstone is simply retried
/// by startup cleanup on the next run.
fn spawn_gc_purge(body_store: Arc<BodyStore>, tombstone: PathBuf) {
    let label = tombstone
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| tombstone.display().to_string());
    std::thread::spawn(move || {
        let started = Instant::now();
        tracing::info!(
            component = "desktop.persistence",
            event = "body_gc_started",
            tombstone = %label,
            "body_gc_started"
        );
        match body_store.purge_gc_dir(&tombstone) {
            Ok(()) => tracing::info!(
                component = "desktop.persistence",
                event = "body_gc_succeeded",
                tombstone = %label,
                duration_ms = started.elapsed().as_millis() as u64,
                "body_gc_succeeded"
            ),
            Err(error) => tracing::error!(
                component = "desktop.persistence",
                event = "body_gc_failed",
                tombstone = %label,
                duration_ms = started.elapsed().as_millis() as u64,
                error = %error,
                "body_gc_failed"
            ),
        }
    });
}

/// Strict delete implementation shared by every explicit/eviction delete path.
///
/// The DB transaction is committed before any body directory is removed. If the
/// lock is poisoned or the SQLite work fails (busy/locked, I/O, trigger abort),
/// the `?` returns before the body cleanup loop, leaving every body file in
/// place for the still-durable row. Body cleanup only ever targets ids that were
/// present in `session_summaries` at delete time, so missing/invalid ids never
/// reach `BodyStore::remove_bodies`.
fn delete_sessions_impl(
    db: &Arc<Mutex<aiproxy_db::rusqlite::Connection>>,
    body_store: &Arc<BodyStore>,
    ids: &[String],
) -> Result<DeleteSessionsStorageResult, String> {
    let conn = lock_for_ipc_helper(db)?;
    let mut existing = Vec::new();
    for chunk in ids.chunks(200) {
        let placeholders = (0..chunk.len())
            .map(|index| format!("?{}", index + 1))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!("SELECT id FROM session_summaries WHERE id IN ({placeholders})");
        let params = chunk
            .iter()
            .map(|id| id as &dyn aiproxy_db::rusqlite::types::ToSql)
            .collect::<Vec<_>>();
        let mut statement = conn.prepare(&sql).map_err(|error| {
            persistence_error("DB_ERROR", format!("prepare session lookup: {error}"))
        })?;
        let rows = statement
            .query_map(params.as_slice(), |row| row.get::<_, String>(0))
            .map_err(|error| {
                persistence_error("DB_ERROR", format!("query session ids: {error}"))
            })?;
        for row in rows {
            existing.push(row.map_err(|error| {
                persistence_error("DB_ERROR", format!("read session id: {error}"))
            })?);
        }
    }
    let deleted_count = aiproxy_db::sessions::delete_sessions_by_ids(&conn, ids)
        .map_err(|error| persistence_error("DB_ERROR", format!("delete sessions: {error}")))?;
    // DB rows are committed; release the global lock before removing bodies.
    drop(conn);

    let mut body_delete_failures = Vec::new();
    for id in &existing {
        if let Err(error) = body_store.remove_bodies(id) {
            tracing::error!(
                component = "desktop.persistence",
                event = "delete_session_bodies_failed",
                session_id = %id,
                error = %error,
                "delete_session_bodies_failed"
            );
            body_delete_failures.push(BodyDeleteFailure {
                session_id: id.clone(),
                message: error.to_string(),
            });
        }
    }
    let existing = existing
        .into_iter()
        .collect::<std::collections::HashSet<_>>();
    let missing = ids
        .iter()
        .filter(|id| !existing.contains(*id))
        .cloned()
        .collect::<Vec<_>>();
    Ok(DeleteSessionsStorageResult {
        deleted_count,
        missing_session_ids: missing,
        body_delete_failures,
    })
}

fn persistence_error(code: &str, message: impl AsRef<str>) -> String {
    serde_json::json!({
        "code": code,
        "message": message.as_ref(),
    })
    .to_string()
}

fn completion_table_exists(
    conn: &aiproxy_db::rusqlite::Connection,
) -> Result<bool, aiproxy_db::DbError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='session_completions')",
        [],
        |row| row.get::<_, i64>(0),
    )
    .map(|value| value != 0)
    .map_err(|error| aiproxy_db::DbError::query("inspect session_completions table", error))
}

fn read_session_completion_records(
    conn: &aiproxy_db::rusqlite::Connection,
) -> Result<Vec<SessionCompletionRecord>, aiproxy_db::DbError> {
    if !completion_table_exists(conn)? {
        return Ok(Vec::new());
    }
    let mut statement = conn
        .prepare(
            "SELECT session_id, sequence FROM session_completions
             ORDER BY sequence ASC, session_id ASC",
        )
        .map_err(|error| aiproxy_db::DbError::query("prepare list session completions", error))?;
    let rows = statement
        .query_map([], |row| {
            Ok(SessionCompletionRecord {
                session_id: row.get(0)?,
                sequence: row.get(1)?,
            })
        })
        .map_err(|error| aiproxy_db::DbError::query("query session completions", error))?;
    rows.map(|row| {
        row.map_err(|error| aiproxy_db::DbError::query("decode session completion row", error))
    })
    .collect()
}

/// Read the committed completion sequence for one session. The caller invokes
/// this only after `upsert_session` committed successfully, so `Some` is the
/// authoritative post-commit completion signal for that write.
fn session_completion_sequence(
    conn: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
) -> Result<Option<i64>, aiproxy_db::DbError> {
    use aiproxy_db::rusqlite::OptionalExtension;
    if !completion_table_exists(conn)? {
        return Ok(None);
    }
    conn.query_row(
        "SELECT sequence FROM session_completions WHERE session_id = ?1",
        [session_id],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map_err(|error| aiproxy_db::DbError::query("read session completion sequence", error))
}

/// Persist all four trace categories for a session, logging each failure
/// individually (matching the pre-refactor behaviour so operators can see
/// *which* trace type failed).
#[allow(clippy::too_many_arguments)]
fn persist_all_traces(
    conn: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
    workspace_id: &str,
    summary: &ProxySessionSummary,
    script_traces: &[ScriptTrace],
    rewrite_traces: &[RewriteTrace],
    map_traces: &[MapTrace],
    throttle_traces: &[ThrottleTrace],
) {
    if let Err(e) =
        persist_script_traces_impl(conn, session_id, workspace_id, summary, script_traces)
    {
        tracing::error!(
            component = "desktop.persistence",
            event = "script_trace_upsert_db_failed",
            error = %e,
            "script_trace_upsert_db_failed"
        );
    }
    if let Err(e) =
        persist_rewrite_traces_impl(conn, session_id, workspace_id, summary, rewrite_traces)
    {
        tracing::error!(
            component = "desktop.persistence",
            event = "rewrite_trace_upsert_db_failed",
            error = %e,
            "rewrite_trace_upsert_db_failed"
        );
    }
    if let Err(e) = persist_map_traces_impl(conn, session_id, workspace_id, summary, map_traces) {
        tracing::error!(
            component = "desktop.persistence",
            event = "map_trace_upsert_db_failed",
            error = %e,
            "map_trace_upsert_db_failed"
        );
    }
    if let Err(e) = persist_throttle_traces_impl(conn, session_id, workspace_id, throttle_traces) {
        tracing::error!(
            component = "desktop.persistence",
            event = "throttle_trace_upsert_db_failed",
            error = %e,
            "throttle_trace_upsert_db_failed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_repository(conn: aiproxy_db::rusqlite::Connection) -> (Repository, std::path::PathBuf) {
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-repo-clear-{}", uuid::Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        (
            Repository::new(Arc::new(Mutex::new(conn)), Arc::clone(&body_store)),
            body_store_dir,
        )
    }

    fn poison_db(db: &Arc<Mutex<aiproxy_db::rusqlite::Connection>>) {
        let db_clone = Arc::clone(db);
        let handle = std::thread::spawn(move || {
            let _guard = db_clone.lock().unwrap();
            panic!("intentional poison for test");
        });
        handle.join().ok();
    }

    fn insert_summary_row(conn: &aiproxy_db::rusqlite::Connection, id: &str) {
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, started_at, finished_at, url)
             VALUES (?1, 'GET', 'api.example.com', '/', 'HTTP/1.1',
                     '2026-04-15T00:00:00Z', '2026-04-15T00:00:01Z',
                     'https://api.example.com/')",
            aiproxy_db::rusqlite::params![id],
        )
        .unwrap();
    }

    fn insert_detail_row(conn: &aiproxy_db::rusqlite::Connection, id: &str) {
        conn.execute(
            "INSERT INTO session_details
                (id, session_summary_id, query_params, cookies, request_headers, response_headers)
             VALUES (?1, ?2, '[]', '[]', '[]', '[]')",
            aiproxy_db::rusqlite::params![format!("{id}-detail"), id],
        )
        .unwrap();
    }

    fn migrated_repository() -> (Repository, std::path::PathBuf) {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        make_repository(conn)
    }

    fn error_payload(error: &str) -> serde_json::Value {
        serde_json::from_str(error).expect("DB loader errors must be structured JSON")
    }

    /// `SessionDetailRow` has no `Debug` impl (so `expect_err` cannot print its
    /// `Ok` value). Project the `Ok` payload to a debug-friendly id; the error
    /// type stays `String`.
    fn expect_detail_loader_error(
        result: Result<Option<aiproxy_db::sessions::SessionDetailRow>, String>,
        message: &str,
    ) -> String {
        result
            .map(|row| row.map(|row| row.session_summary_id))
            .expect_err(message)
    }

    fn summary_row_count(repository: &Repository, id: &str) -> i64 {
        let conn = repository.lock_or_recover("test_verify");
        conn.query_row(
            "SELECT COUNT(*) FROM session_summaries WHERE id = ?1",
            [id],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    }

    // P2 4.2-7: when the DB clear cannot run (poisoned connection), the body
    // clear must be skipped as well — deleting blob files whose rows survive
    // would strand every remaining session behind dangling body refs.
    #[test]
    fn clear_all_sessions_skips_body_clear_when_db_is_poisoned() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        let (repository, body_store_dir) = make_repository(conn);
        let relative_path = repository
            .body_store()
            .write_body("session-1", "request", b"payload")
            .unwrap();

        let db = Arc::clone(repository.db());
        poison_db(&db);

        repository.clear_all_sessions();

        assert!(
            body_store_dir.join("session-1").exists(),
            "body files must survive when the DB clear was skipped"
        );
        assert!(repository.body_store().read_body(&relative_path).is_ok());

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // Control for the case above: a healthy DB clear still reclaims bodies.
    #[test]
    fn clear_all_sessions_removes_bodies_when_db_clear_succeeds() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let (repository, body_store_dir) = make_repository(conn);
        let relative_path = repository
            .body_store()
            .write_body("session-1", "request", b"payload")
            .unwrap();

        repository.clear_all_sessions();

        // The live directory is detached synchronously, so the old session
        // path is unreachable as soon as clear_all_sessions returns. The
        // tombstone itself is deleted later by the background GC.
        assert!(
            !body_store_dir.join("session-1").exists(),
            "detached body files must leave the live directory immediately"
        );
        assert!(repository.body_store().read_body(&relative_path).is_err());
        assert!(
            body_store_dir.is_dir(),
            "a fresh live body directory must be recreated"
        );

        let prefix = format!(
            "{}.gc-",
            body_store_dir
                .file_name()
                .expect("body store dir name")
                .to_string_lossy()
        );
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let has_tombstone = std::fs::read_dir(body_store_dir.parent().unwrap())
                .unwrap()
                .filter_map(Result::ok)
                .any(|entry| entry.file_name().to_string_lossy().starts_with(&prefix));
            if !has_tombstone {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "background GC did not remove the detached body directory in time"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // P0-5: the strict delete must not touch body files when the DB delete can
    // fail (poisoned connection). The surviving row keeps its body so the
    // session remains readable; the error is returned to the caller.
    #[test]
    fn delete_sessions_result_skips_body_removal_when_db_is_poisoned() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        insert_summary_row(&conn, "session-1");
        let (repository, body_store_dir) = make_repository(conn);
        let relative_path = repository
            .body_store()
            .write_body("session-1", "request", b"payload")
            .unwrap();

        let db = Arc::clone(repository.db());
        poison_db(&db);

        let error = tauri::async_runtime::block_on(
            repository.delete_sessions_and_bodies_result(vec!["session-1".to_string()]),
        )
        .expect_err("poisoned DB delete must fail instead of reporting success");
        let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(payload["code"], "DB_POISONED");

        assert!(
            body_store_dir.join("session-1").exists(),
            "body files must survive a poisoned DB delete"
        );
        assert!(repository.body_store().read_body(&relative_path).is_ok());
        assert_eq!(summary_row_count(&repository, "session-1"), 1);

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // P0-5: a real SQLite DELETE error (trigger abort, same error channel as
    // SQLITE_BUSY/IO) must keep both rows' bodies. After the error clears, the
    // same strict call deletes DB rows first and then removes the bodies.
    #[test]
    fn delete_sessions_result_keeps_bodies_when_db_delete_fails_and_cleans_up_on_retry() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        insert_summary_row(&conn, "session-1");
        insert_summary_row(&conn, "session-2");
        conn.execute_batch(
            "CREATE TRIGGER reject_session_delete BEFORE DELETE ON session_summaries \
             WHEN OLD.id = 'session-1' BEGIN SELECT RAISE(ABORT, 'injected delete failure'); END;",
        )
        .unwrap();
        let (repository, body_store_dir) = make_repository(conn);
        let first_path = repository
            .body_store()
            .write_body("session-1", "request", b"payload-1")
            .unwrap();
        let second_path = repository
            .body_store()
            .write_body("session-2", "request", b"payload-2")
            .unwrap();

        let error =
            tauri::async_runtime::block_on(repository.delete_sessions_and_bodies_result(vec![
                "session-1".to_string(),
                "session-2".to_string(),
            ]))
            .expect_err("a failed SQLite delete must surface an error");
        let payload: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(payload["code"], "DB_ERROR");

        assert!(body_store_dir.join("session-1").exists());
        assert!(body_store_dir.join("session-2").exists());
        assert!(repository.body_store().read_body(&first_path).is_ok());
        assert!(repository.body_store().read_body(&second_path).is_ok());
        assert_eq!(summary_row_count(&repository, "session-1"), 1);
        assert_eq!(summary_row_count(&repository, "session-2"), 1);

        repository
            .lock_or_recover("test_retry_setup")
            .execute_batch("DROP TRIGGER reject_session_delete;")
            .unwrap();

        let result =
            tauri::async_runtime::block_on(repository.delete_sessions_and_bodies_result(vec![
                "session-1".to_string(),
                "session-2".to_string(),
            ]))
            .expect("retry after the DB error clears succeeds");
        assert_eq!(result.deleted_count, 2);
        assert!(result.missing_session_ids.is_empty());
        assert!(result.body_delete_failures.is_empty());
        assert!(!body_store_dir.join("session-1").exists());
        assert!(!body_store_dir.join("session-2").exists());
        assert_eq!(summary_row_count(&repository, "session-1"), 0);
        assert_eq!(summary_row_count(&repository, "session-2"), 0);

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // P0-5: the synchronous best-effort helper has the same ordering guarantee:
    // on a poisoned DB lock it skips both the row delete and the body cleanup.
    #[test]
    fn sync_delete_sessions_by_ids_skips_body_removal_when_db_is_poisoned() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        insert_summary_row(&conn, "session-1");
        let (repository, body_store_dir) = make_repository(conn);
        let relative_path = repository
            .body_store()
            .write_body("session-1", "request", b"payload")
            .unwrap();

        let db = Arc::clone(repository.db());
        poison_db(&db);

        repository.delete_sessions_by_ids(&["session-1".to_string()]);

        assert!(
            body_store_dir.join("session-1").exists(),
            "body files must survive when the best-effort DB delete is skipped"
        );
        assert!(repository.body_store().read_body(&relative_path).is_ok());
        assert_eq!(summary_row_count(&repository, "session-1"), 1);

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // O-4: both IPC loaders must report a genuinely absent row as `Ok(None)` so
    // the command layer can map only that case to SESSION_NOT_FOUND.
    #[test]
    fn ipc_session_loaders_return_none_only_when_the_row_is_missing() {
        let (repository, body_store_dir) = migrated_repository();

        assert!(repository
            .load_session_detail_for_ipc("missing")
            .expect("missing detail row is not an error")
            .is_none());
        assert!(repository
            .load_session_summary_for_ipc("missing")
            .expect("missing summary row is not an error")
            .is_none());

        {
            let conn = repository.lock_or_recover("test_insert");
            insert_summary_row(&conn, "session-1");
            insert_detail_row(&conn, "session-1");
        }

        let detail = repository
            .load_session_detail_for_ipc("session-1")
            .expect("stored detail must load")
            .expect("stored detail row must exist");
        assert_eq!(detail.session_summary_id, "session-1");

        let summary = repository
            .load_session_summary_for_ipc("session-1")
            .expect("stored summary must load")
            .expect("stored summary row must exist");
        assert_eq!(summary.id, "session-1");

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // O-4: a row that exists but cannot be decoded is a query/decode failure,
    // not a missing session. The loader must surface INTERNAL_ERROR.
    #[test]
    fn ipc_detail_loader_returns_internal_error_on_decode_failure() {
        let (repository, body_store_dir) = migrated_repository();
        {
            let conn = repository.lock_or_recover("test_insert");
            insert_summary_row(&conn, "session-1");
            insert_detail_row(&conn, "session-1");
            conn.execute(
                "UPDATE session_details SET via_upstream_proxy = 'not-an-integer'
                 WHERE session_summary_id = 'session-1'",
                [],
            )
            .unwrap();
        }

        let error = expect_detail_loader_error(
            repository.load_session_detail_for_ipc("session-1"),
            "a detail decode failure must not be reported as a missing row",
        );
        let payload = error_payload(&error);
        assert_eq!(payload["code"], "INTERNAL_ERROR");
        assert_ne!(payload["code"], "SESSION_NOT_FOUND");
        let message = payload["message"].as_str().expect("error message string");
        assert!(
            message.contains("load session detail"),
            "unexpected message: {message}"
        );

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn ipc_summary_loader_returns_internal_error_on_decode_failure() {
        let (repository, body_store_dir) = migrated_repository();
        {
            let conn = repository.lock_or_recover("test_insert");
            insert_summary_row(&conn, "session-1");
            conn.execute(
                "UPDATE session_summaries SET status_code = 'not-an-integer' WHERE id = 'session-1'",
                [],
            )
            .unwrap();
        }

        let error = repository
            .load_session_summary_for_ipc("session-1")
            .expect_err("a summary decode failure must not be reported as a missing row");
        let payload = error_payload(&error);
        assert_eq!(payload["code"], "INTERNAL_ERROR");
        assert_ne!(payload["code"], "SESSION_NOT_FOUND");
        let message = payload["message"].as_str().expect("error message string");
        assert!(
            message.contains("load session summary"),
            "unexpected message: {message}"
        );

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // O-4: real SQLite query errors (here: the table vanished mid-read) must
    // also surface INTERNAL_ERROR instead of being swallowed as `Ok(None)`.
    #[test]
    fn ipc_detail_loader_returns_internal_error_on_query_failure() {
        let (repository, body_store_dir) = migrated_repository();
        {
            let conn = repository.lock_or_recover("test_insert");
            insert_summary_row(&conn, "session-1");
            insert_detail_row(&conn, "session-1");
            conn.execute_batch("DROP TABLE session_details;").unwrap();
        }

        let error = expect_detail_loader_error(
            repository.load_session_detail_for_ipc("session-1"),
            "a detail query failure must not be reported as a missing row",
        );
        let payload = error_payload(&error);
        assert_eq!(payload["code"], "INTERNAL_ERROR");
        assert_ne!(payload["code"], "SESSION_NOT_FOUND");

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    #[test]
    fn ipc_summary_loader_returns_internal_error_on_query_failure() {
        let (repository, body_store_dir) = migrated_repository();
        {
            let conn = repository.lock_or_recover("test_insert");
            insert_summary_row(&conn, "session-1");
            conn.execute_batch("DROP TABLE session_summaries;").unwrap();
        }

        let error = repository
            .load_session_summary_for_ipc("session-1")
            .expect_err("a summary query failure must not be reported as a missing row");
        let payload = error_payload(&error);
        assert_eq!(payload["code"], "INTERNAL_ERROR");
        assert_ne!(payload["code"], "SESSION_NOT_FOUND");

        let _ = std::fs::remove_dir_all(body_store_dir);
    }

    // ADR-005: poison must stay fail-closed for both IPC loaders. It must not be
    // remapped to INTERNAL_ERROR, SESSION_NOT_FOUND, or an empty `Ok(None)`.
    #[test]
    fn ipc_session_loaders_keep_db_poisoned_error() {
        let (repository, body_store_dir) = migrated_repository();
        let db = Arc::clone(repository.db());
        poison_db(&db);

        let detail_error = expect_detail_loader_error(
            repository.load_session_detail_for_ipc("session-1"),
            "poisoned detail load must fail",
        );
        assert_eq!(error_payload(&detail_error)["code"], "DB_POISONED");

        let summary_error = repository
            .load_session_summary_for_ipc("session-1")
            .expect_err("poisoned summary load must fail");
        assert_eq!(error_payload(&summary_error)["code"], "DB_POISONED");

        let _ = std::fs::remove_dir_all(body_store_dir);
    }
}
