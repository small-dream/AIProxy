use std::collections::HashMap;
use std::time::{Duration, Instant};

use aiproxy_db::rules::{
    load_map_runs_for_session, load_rewrite_run_entries, load_rewrite_runs_for_session,
};
use aiproxy_db::session_completion::{
    completed_header_candidates, is_session_completed, read_completion_watermark,
    CompletionWatermark,
};
use aiproxy_db::sessions::load_migrated_session_snapshot;
use aiproxy_proxy_core::{
    MapTrace, ProxySessionDetail, RewriteTrace, RewriteTraceEntry, AUTOMATION_VERIFICATION_HEADER,
};

use super::{AutomationError, PROXY_SESSION_WAIT};
use crate::bootstrap::converters::{detail_row_to_proxy, summary_row_to_proxy};
use crate::bootstrap::AppState;

fn evidence_error(error: aiproxy_db::DbError) -> AutomationError {
    AutomationError::internal(format!("read verification evidence: {error}"))
}

impl AppState {
    // The inspector's lazy detail cache is not authoritative for rule runs.
    // Take the rows under the writer's lock, then decode outside the lock.
    pub(super) fn verification_detail(
        &self,
        session_id: &str,
        workspace_id: Option<&str>,
    ) -> Result<ProxySessionDetail, AutomationError> {
        let ((row, summary), rewrites, entries, maps) = {
            let conn = self.lock_db_for_ipc()?;
            let snapshot = load_migrated_session_snapshot(&conn, session_id)
                .map_err(evidence_error)?
                .ok_or_else(|| {
                    AutomationError::new("NOT_FOUND", format!("session {session_id} not found"))
                })?;
            if !is_session_completed(&conn, session_id).map_err(evidence_error)? {
                return Err(AutomationError::new(
                    "INSUFFICIENT_EVIDENCE",
                    "The session has no committed completion record.",
                ));
            }
            let mut rewrites =
                load_rewrite_runs_for_session(&conn, session_id).map_err(evidence_error)?;
            let mut maps = load_map_runs_for_session(&conn, session_id).map_err(evidence_error)?;
            if let Some(workspace) = workspace_id {
                rewrites.retain(|run| run.workspace_id == workspace);
                maps.retain(|run| run.workspace_id == workspace);
            }
            let ids = rewrites
                .iter()
                .map(|run| run.id.clone())
                .collect::<Vec<_>>();
            let entries = load_rewrite_run_entries(&conn, &ids).map_err(evidence_error)?;
            (snapshot, rewrites, entries, maps)
        };
        let mut detail =
            detail_row_to_proxy(&row, summary_row_to_proxy(summary), self.body_store())?;
        let mut by_run = HashMap::<String, Vec<RewriteTraceEntry>>::new();
        for entry in entries {
            by_run
                .entry(entry.run_id)
                .or_default()
                .push(RewriteTraceEntry {
                    after: entry.after_value,
                    before: entry.before_value,
                    kind: entry.kind,
                    key: entry.key,
                    message: entry.message,
                    sequence: entry.seq,
                });
        }
        detail.rewrite_traces = rewrites
            .into_iter()
            .map(|run| RewriteTrace {
                duration_ms: run.duration_ms,
                entries: by_run.remove(&run.id).unwrap_or_default(),
                outcome: run.outcome,
                rule_id: run.rule_id,
                rule_name: run.rule_name,
                rewrite_type: run.rewrite_type,
                stage: run.stage,
            })
            .collect();
        detail.map_traces = maps
            .into_iter()
            .map(|run| MapTrace {
                duration_ms: run.duration_ms,
                failure_reason: None,
                local_path: run.local_path,
                mapped_url: run.mapped_url,
                mode: run.mode,
                original_url: run.original_url,
                outcome: run.outcome,
                rule_id: run.rule_id,
                rule_name: run.rule_name,
                source_pattern: run.source_pattern,
                target_value: run.target_value,
            })
            .collect();
        Ok(detail)
    }

    pub(super) fn verification_watermark(&self) -> Result<CompletionWatermark, AutomationError> {
        let conn = self.lock_db_for_ipc()?;
        read_completion_watermark(&conn)
            .map_err(evidence_error)?
            .ok_or_else(|| AutomationError::new("INSUFFICIENT_EVIDENCE", "No completion history."))
    }

    pub(super) fn completed_verification(
        &self,
        after: &mut CompletionWatermark,
        marker: &str,
        workspace_id: Option<&str>,
    ) -> Result<Option<ProxySessionDetail>, AutomationError> {
        let through = self.verification_watermark()?;
        let candidates = {
            let conn = self.lock_db_for_ipc()?;
            completed_header_candidates(&conn, after, &through, marker).map_err(evidence_error)?
        };
        *after = through;
        for id in candidates {
            let detail = self.verification_detail(&id, workspace_id)?;
            if detail.request_headers.iter().any(|header| {
                header
                    .name
                    .eq_ignore_ascii_case(AUTOMATION_VERIFICATION_HEADER)
                    && header.value == marker
            }) {
                return Ok(Some(detail));
            }
        }
        Ok(None)
    }

    pub(super) async fn find_verification_session(
        &self,
        mut after: CompletionWatermark,
        marker: &str,
        workspace_id: Option<&str>,
    ) -> Result<Option<ProxySessionDetail>, AutomationError> {
        let started = Instant::now();
        loop {
            let detail = self.completed_verification(&mut after, marker, workspace_id)?;
            if detail.is_some() || started.elapsed() >= PROXY_SESSION_WAIT {
                return Ok(detail);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}
