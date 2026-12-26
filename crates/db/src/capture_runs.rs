use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::rules::{self, MapRunRow, RewriteRunEntryRow, RewriteRunRow};
use crate::{sessions, DbError, SessionDetailRow, SessionSummaryRow};

pub const RUN_STATUS_STARTING: &str = "starting";
pub const RUN_STATUS_RUNNING: &str = "running";
pub const RUN_STATUS_STOPPING: &str = "stopping";
pub const RUN_STATUS_COMPLETED: &str = "completed";
pub const RUN_STATUS_FAILED: &str = "failed";
pub const RUN_STATUS_INTERRUPTED: &str = "interrupted";

const ACTIVE_STATUSES: &str = "('starting','running','stopping')";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureRunRow {
    pub id: String,
    pub status: String,
    pub started_at: String,
    pub ready_at: Option<String>,
    pub ended_at: Option<String>,
    pub proxy_url: Option<String>,
    pub stop_reason: Option<String>,
}

fn map_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<CaptureRunRow> {
    Ok(CaptureRunRow {
        id: row.get(0)?,
        status: row.get(1)?,
        started_at: row.get(2)?,
        ready_at: row.get(3)?,
        ended_at: row.get(4)?,
        proxy_url: row.get(5)?,
        stop_reason: row.get(6)?,
    })
}

pub fn get_run(conn: &Connection, run_id: &str) -> Result<Option<CaptureRunRow>, DbError> {
    conn.query_row(
        "SELECT id, status, started_at, ready_at, ended_at, proxy_url, stop_reason
         FROM capture_runs WHERE id = ?1",
        [run_id],
        map_run,
    )
    .optional()
    .map_err(|error| DbError::query("read capture run", error))
}

/// Start a new run after marking every run left active by a previous owner as
/// interrupted. The data-directory ownership lock guarantees that no live
/// writer can still own one of those rows.
pub fn start_run(conn: &Connection, run_id: &str, now: &str) -> Result<(), DbError> {
    if get_run(conn, run_id)?.is_some() {
        return Err(DbError::Validation(format!(
            "Capture run '{run_id}' already exists."
        )));
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|error| DbError::query("begin capture run", error))?;
    tx.execute(
        &format!(
            "UPDATE capture_runs
                SET status = 'interrupted', ended_at = ?1,
                    stop_reason = 'capture_owner_lost'
              WHERE status IN {ACTIVE_STATUSES}"
        ),
        [now],
    )
    .map_err(|error| DbError::query("interrupt abandoned capture runs", error))?;
    tx.execute(
        "INSERT INTO capture_runs (id, status, started_at) VALUES (?1, ?2, ?3)",
        params![run_id, RUN_STATUS_STARTING, now],
    )
    .map_err(|error| DbError::query("insert capture run", error))?;
    tx.commit()
        .map_err(|error| DbError::query("commit capture run", error))
}

pub fn mark_running(
    conn: &Connection,
    run_id: &str,
    proxy_url: &str,
    now: &str,
) -> Result<(), DbError> {
    let changed = conn
        .execute(
            "UPDATE capture_runs
                SET status = ?2, ready_at = ?3, proxy_url = ?4
              WHERE id = ?1 AND status = ?5",
            params![
                run_id,
                RUN_STATUS_RUNNING,
                now,
                proxy_url,
                RUN_STATUS_STARTING
            ],
        )
        .map_err(|error| DbError::query("mark capture run running", error))?;
    if changed == 1 {
        Ok(())
    } else {
        Err(DbError::Validation(format!(
            "Capture run '{run_id}' is not starting."
        )))
    }
}

pub fn mark_stopping(conn: &Connection, run_id: &str) -> Result<(), DbError> {
    let changed = conn
        .execute(
            "UPDATE capture_runs
                SET status = ?2
              WHERE id = ?1 AND status = ?3",
            params![run_id, RUN_STATUS_STOPPING, RUN_STATUS_RUNNING],
        )
        .map_err(|error| DbError::query("mark capture run stopping", error))?;
    if changed == 1 {
        Ok(())
    } else {
        Err(DbError::Validation(format!(
            "Capture run '{run_id}' is not running."
        )))
    }
}

#[derive(Default)]
pub struct CaptureRuleEvidence {
    pub rewrites: Vec<RewriteRunRow>,
    pub rewrite_entries: Vec<RewriteRunEntryRow>,
    pub maps: Vec<MapRunRow>,
    /// Set before the capture queue can discard detailed traces to fit its budget.
    pub intervention_observed: bool,
}

/// A completion must never be visible without its run and rule evidence.
/// An empty terminal trace list cannot erase a pending record's evidence.
pub fn upsert_run_session(
    conn: &Connection,
    run_id: &str,
    summary: &SessionSummaryRow,
    detail: &SessionDetailRow,
    evidence: &CaptureRuleEvidence,
) -> Result<(), DbError> {
    let id = summary.id.as_str();
    if evidence.rewrites.iter().any(|row| row.session_id != id)
        || evidence.maps.iter().any(|row| row.session_id != id)
    {
        return Err(DbError::Validation("Capture rule session mismatch.".into()));
    }
    if !evidence.rewrite_entries.is_empty() {
        let run_ids: std::collections::HashSet<_> = evidence
            .rewrites
            .iter()
            .map(|row| row.id.as_str())
            .collect();
        if evidence
            .rewrite_entries
            .iter()
            .any(|entry| !run_ids.contains(entry.run_id.as_str()))
        {
            return Err(DbError::Validation(
                "Capture rewrite entry mismatch.".into(),
            ));
        }
    }
    let intervention = if evidence.intervention_observed
        || !evidence.rewrites.is_empty()
        || !evidence.maps.is_empty()
    {
        Some(true)
    } else if summary.status_code != 0 || summary.failure_kind.is_some() {
        Some(false)
    } else {
        None
    };
    let tx = conn
        .unchecked_transaction()
        .map_err(|error| DbError::query("begin capture session", error))?;
    sessions::upsert_session_in_tx(&tx, summary, detail)?;
    associate_session_with_evidence(&tx, run_id, id, intervention)?;
    if !evidence.rewrites.is_empty() {
        rules::replace_rewrite_runs_in_tx(&tx, id, &evidence.rewrites, &evidence.rewrite_entries)?;
    }
    if !evidence.maps.is_empty() {
        rules::replace_map_runs_in_tx(&tx, id, &evidence.maps)?;
    }
    tx.commit()
        .map_err(|error| DbError::query("commit capture session", error))
}

/// Read-only verification may encounter a database that has never been
/// opened by a writer with rule evidence support.
pub fn rule_intervention_marker(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<bool>, DbError> {
    if !crate::connection::table_has_columns(conn, "capture_run_sessions", &["rule_intervention"])?
    {
        return Ok(None);
    }
    conn.query_row(
        "SELECT rule_intervention FROM capture_run_sessions WHERE session_id = ?1",
        [session_id],
        |row| row.get(0),
    )
    .map_err(|error| DbError::query("read capture rule evidence", error))
}

/// Attach a session to the run that created it. The association is immutable:
/// a duplicate write by the same run is harmless, while claiming a session for
/// a different run is rejected.
pub fn associate_session(conn: &Connection, run_id: &str, session_id: &str) -> Result<(), DbError> {
    associate_session_with_evidence(conn, run_id, session_id, None)
}

fn associate_session_with_evidence(
    conn: &Connection,
    run_id: &str,
    session_id: &str,
    intervention: Option<bool>,
) -> Result<(), DbError> {
    let run = get_run(conn, run_id)?
        .ok_or_else(|| DbError::Validation(format!("Capture run '{run_id}' does not exist.")))?;
    if !matches!(
        run.status.as_str(),
        RUN_STATUS_STARTING | RUN_STATUS_RUNNING | RUN_STATUS_STOPPING
    ) {
        return Err(DbError::Validation(format!(
            "Capture run '{run_id}' is already closed."
        )));
    }
    let changed = conn
        .execute(
            "INSERT INTO capture_run_sessions (session_id, run_id, rule_intervention)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id) DO UPDATE SET
               rule_intervention = CASE
                 WHEN rule_intervention = 1 THEN 1
                 ELSE COALESCE(excluded.rule_intervention, rule_intervention)
               END
             WHERE run_id = excluded.run_id",
            params![session_id, run_id, intervention],
        )
        .map_err(|error| DbError::query("associate capture session", error))?;
    if changed == 1 {
        Ok(())
    } else {
        Err(DbError::Validation(format!(
            "Session '{session_id}' belongs to another capture run."
        )))
    }
}

/// Close a run. Terminal states are immutable; repeating the same close is
/// idempotent so cleanup can safely retry after a partial failure.
pub fn finish_run(
    conn: &Connection,
    run_id: &str,
    status: &str,
    stop_reason: Option<&str>,
    now: &str,
) -> Result<(), DbError> {
    if !matches!(
        status,
        RUN_STATUS_COMPLETED | RUN_STATUS_FAILED | RUN_STATUS_INTERRUPTED
    ) {
        return Err(DbError::Validation(format!(
            "Invalid terminal capture run status '{status}'."
        )));
    }
    let run = get_run(conn, run_id)?
        .ok_or_else(|| DbError::Validation(format!("Capture run '{run_id}' does not exist.")))?;
    if !matches!(
        run.status.as_str(),
        RUN_STATUS_STARTING | RUN_STATUS_RUNNING | RUN_STATUS_STOPPING
    ) {
        if run.status == status && run.stop_reason.as_deref() == stop_reason {
            return Ok(());
        }
        return Err(DbError::Validation(format!(
            "Capture run '{run_id}' is already closed as '{}'.",
            run.status
        )));
    }
    conn.execute(
        "UPDATE capture_runs
            SET status = ?2, ended_at = ?3, stop_reason = ?4
          WHERE id = ?1",
        params![run_id, status, now, stop_reason],
    )
    .map_err(|error| DbError::query("finish capture run", error))?;
    Ok(())
}

pub fn count_sessions(conn: &Connection, run_id: &str) -> Result<u64, DbError> {
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM capture_run_sessions WHERE run_id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .map_err(|error| DbError::query("count capture run sessions", error))?;
    Ok(count as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::upsert_session;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::run_migrations(&conn).unwrap();
        conn
    }

    fn summary(id: &str) -> SessionSummaryRow {
        SessionSummaryRow {
            id: id.into(),
            method: "GET".into(),
            host: "example.test".into(),
            path: "/".into(),
            protocol: "http".into(),
            scheme: "http".into(),
            http_version: "HTTP/1.1".into(),
            transport_protocol: "tcp".into(),
            application_protocol: "http".into(),
            started_at: "2026-12-24T00:00:00Z".into(),
            finished_at: "2026-12-24T00:00:00Z".into(),
            duration_ms: 1,
            size_bytes: 0,
            status_code: 200,
            url: "http://example.test/".into(),
            response_mime_type: None,
            failure_origin: None,
            failure_kind: None,
            failure_message: None,
        }
    }

    fn detail(id: &str) -> SessionDetailRow {
        SessionDetailRow {
            id: format!("{id}-detail"),
            session_summary_id: id.into(),
            query_params: "[]".into(),
            cookies: "[]".into(),
            request_headers: "[]".into(),
            response_headers: "[]".into(),
            raw_request: None,
            raw_response: None,
            client_address: None,
            server_ip: None,
            tls_cipher_suite: None,
            tls_protocol: None,
            request_body_ref: None,
            response_body_ref: None,
            timing: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
            failure_message: None,
            request_body_state: None,
            response_body_state: None,
        }
    }

    #[test]
    fn a_new_owner_interrupts_an_abandoned_run_and_run_ids_are_unique() {
        let conn = db();
        start_run(&conn, "old", "2026-12-24T00:00:00Z").unwrap();
        mark_running(&conn, "old", "http://127.0.0.1:1", "2026-12-24T00:00:01Z").unwrap();
        start_run(&conn, "new", "2026-12-24T00:00:02Z").unwrap();
        let old = get_run(&conn, "old").unwrap().unwrap();
        assert_eq!(old.status, RUN_STATUS_INTERRUPTED);
        assert_eq!(old.stop_reason.as_deref(), Some("capture_owner_lost"));
        assert!(start_run(&conn, "new", "2026-12-24T00:00:03Z").is_err());
    }

    #[test]
    fn run_conflict_rolls_back_session_and_intervention_changes() {
        let conn = db();
        start_run(&conn, "run-a", "2026-12-24T00:00:00Z").unwrap();
        let observed = CaptureRuleEvidence {
            intervention_observed: true,
            ..Default::default()
        };
        upsert_run_session(&conn, "run-a", &summary("s1"), &detail("s1"), &observed).unwrap();
        start_run(&conn, "run-b", "2026-12-24T00:00:01Z").unwrap();
        let mut changed = summary("s1");
        changed.status_code = 500;

        let clean = CaptureRuleEvidence::default();
        let result = upsert_run_session(&conn, "run-b", &changed, &detail("s1"), &clean);

        assert!(result.is_err());
        assert_eq!(count_sessions(&conn, "run-b").unwrap(), 0);
        let original = sessions::load_session_summary(&conn, "s1")
            .unwrap()
            .unwrap();
        assert_eq!(original.status_code, 200);
        assert_eq!(rule_intervention_marker(&conn, "s1").unwrap(), Some(true));
    }

    #[test]
    fn sessions_can_only_be_attached_once_and_only_while_the_run_is_open() {
        let conn = db();
        start_run(&conn, "run-a", "2026-12-24T00:00:00Z").unwrap();
        upsert_session(&conn, &summary("s1"), &detail("s1")).unwrap();
        associate_session(&conn, "run-a", "s1").unwrap();
        associate_session(&conn, "run-a", "s1").unwrap();
        assert_eq!(count_sessions(&conn, "run-a").unwrap(), 1);
        finish_run(
            &conn,
            "run-a",
            RUN_STATUS_COMPLETED,
            Some("signal"),
            "2026-12-24T00:00:02Z",
        )
        .unwrap();
        start_run(&conn, "run-b", "2026-12-24T00:00:03Z").unwrap();
        assert!(associate_session(&conn, "run-b", "s1").is_err());
        upsert_session(&conn, &summary("s2"), &detail("s2")).unwrap();
        associate_session(&conn, "run-b", "s2").unwrap();
        finish_run(
            &conn,
            "run-b",
            RUN_STATUS_COMPLETED,
            Some("signal"),
            "2026-12-24T00:00:04Z",
        )
        .unwrap();
        assert!(finish_run(
            &conn,
            "run-b",
            RUN_STATUS_FAILED,
            None,
            "2026-12-24T00:00:05Z"
        )
        .is_err());
    }
}
