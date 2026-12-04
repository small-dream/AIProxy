use aiproxy_agent_control::WaitForSessionPatchParams;
use aiproxy_db::rules::{
    load_rewrite_run_entries, load_rewrite_runs_for_session, RewriteRunEntryRow, RewriteRunRow,
};
use aiproxy_db::session_completion::{
    read_completion_watermark, CompletionCursor, CompletionWatermark,
};
use aiproxy_db::session_search::{search_completed_sessions, SessionSearchFilter};
use aiproxy_proxy_core::{
    read_json_field, ProxySessionDetail, AGENT_REQUEST_MARKER_HEADER,
    AUTOMATION_VERIFICATION_HEADER,
};

use super::*;

const POLL_INTERVAL: Duration = Duration::from_millis(300);
const PAGE_SIZE: usize = 100;
const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

struct CapturedRewriteTrace {
    run: RewriteRunRow,
    entries: Vec<RewriteRunEntryRow>,
}

impl SessionPatchService<'_> {
    pub(crate) async fn wait(
        self,
        params: WaitForSessionPatchParams,
        permissions: AutomationPermissions,
        authorize: impl Fn(bool) -> Result<(), AutomationError>,
    ) -> Result<Value, AutomationError> {
        if !permissions.manage_automation {
            return Err(AutomationError::new(
                "CONTROL_PERMISSION_DENIED",
                "manageAutomation is disabled.",
            ));
        }
        if params.change_id.is_empty()
            || params.change_id.len() > 128
            || !(1000..=30_000).contains(&params.timeout_ms)
        {
            return Err(AutomationError::new(
                "INVALID_ARGUMENT",
                "changeId or timeoutMs is invalid.",
            ));
        }
        let cursor = params
            .after_watermark
            .as_deref()
            .map(CompletionCursor::parse)
            .transpose()
            .map_err(|error| AutomationError::new("INVALID_ARGUMENT", error.to_string()))?;
        let (target, initial_watermark) = {
            let conn = self
                .state
                .lock_db_for_ipc()
                .map_err(AutomationError::internal)?;
            let latest = read_completion_watermark(&conn)
                .map_err(|error| {
                    AutomationError::internal(format!("read completion watermark: {error}"))
                })?
                .ok_or_else(|| {
                    AutomationError::new(
                        "SCHEMA_INCOMPATIBLE",
                        "Session completion storage requires a database upgrade.",
                    )
                })?;
            let watermark = match cursor {
                Some(cursor) => cursor
                    .resolve(&latest)
                    .map_err(|error| AutomationError::new("CURSOR_INVALID", error.to_string()))?,
                None => latest.at(0),
            };
            let change = load_wait_change(&conn, &params.change_id)?.ok_or_else(|| {
                AutomationError::new("NOT_FOUND", "Temporary rewrite change not found.")
            })?;
            (load_session_rewrite_target(&conn, change)?, watermark)
        };
        let wait = RewriteEvidenceWait { initial_watermark };
        let Some(activated_at) = target.change.activated_at.as_deref().and_then(parse_time) else {
            return Ok(wait.result(&target, "expired", None));
        };
        let filter = SessionSearchFilter {
            host: target.pattern.host_str().map(str::to_owned),
            method: Some(target.method.clone()),
            path_contains: Some(target.pattern.path().to_owned()),
            query_params: target.pattern.query_pairs().into_owned().collect(),
            started_after: Some(activated_at.to_rfc3339()),
            ..SessionSearchFilter::default()
        };
        let deadline = tokio::time::Instant::now() + Duration::from_millis(params.timeout_ms);
        let mut scanned_through = wait.initial_watermark.sequence();

        loop {
            authorize(false)?;
            let Some(expires_at) = self.wait_expiry(&target)? else {
                return Ok(wait.result(&target, "expired", None));
            };
            loop {
                let page = {
                    let conn = self
                        .state
                        .lock_db_for_ipc()
                        .map_err(AutomationError::internal)?;
                    search_completed_sessions(&conn, &filter, PAGE_SIZE, scanned_through).map_err(
                        |error| {
                            AutomationError::internal(format!("search rewrite evidence: {error}"))
                        },
                    )?
                };
                for item in page.items {
                    scanned_through = item.sequence;
                    let row = item.summary;
                    let eligible = parse_time(&row.started_at)
                        .is_some_and(|start| start >= activated_at)
                        && Url::parse(&row.url)
                            .is_ok_and(|url| session_rewrite_url_matches(&target.pattern, &url));
                    if !eligible {
                        continue;
                    }
                    authorize(false)?;
                    let Some(detail) = self
                        .state
                        .read_session_detail(&row.id)
                        .map_err(AutomationError::internal)?
                    else {
                        continue;
                    };
                    if !is_external_capture(&detail) {
                        continue;
                    }
                    let trace = self.captured_rewrite_trace(&target, &detail.id)?;
                    if trace.is_none() && !current_listener_capture(self.state, &target, &detail) {
                        continue;
                    }

                    // All wait time stays outside the mutation lock. Once a
                    // candidate exists, recheck the activation before recording it.
                    let _automation = self.state.automation_mutation_lock().lock().await;
                    authorize(false)?;
                    if self.wait_expiry(&target)?.is_none() {
                        return Ok(wait.result(&target, "expired", None));
                    }
                    self.state
                        .ensure_verification_targets_current(&target.change)?;
                    return self.record_session_rewrite_verification(
                        &target,
                        &detail,
                        trace.as_ref(),
                        &wait,
                        item.sequence,
                        || authorize(true),
                    );
                }
                if tokio::time::Instant::now() >= deadline {
                    return Ok(wait.result(&target, "timed_out", Some(scanned_through)));
                }
                if !page.has_more {
                    break;
                }
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let until_expiry = (expires_at - Utc::now()).to_std().unwrap_or_default();
            tokio::time::sleep(POLL_INTERVAL.min(remaining).min(until_expiry)).await;
        }
    }

    fn wait_expiry(
        &self,
        target: &SessionRewriteTarget,
    ) -> Result<Option<DateTime<Utc>>, AutomationError> {
        let conn = self
            .state
            .lock_db_for_ipc()
            .map_err(AutomationError::internal)?;
        let expiry = load_wait_change(&conn, &target.change.id)?
            .filter(|change| {
                change.status == "active" && change.activated_at == target.change.activated_at
            })
            .and_then(|change| change.expires_at.as_deref().and_then(parse_time))
            .filter(|deadline| *deadline > Utc::now());
        Ok(expiry)
    }

    fn captured_rewrite_trace(
        &self,
        target: &SessionRewriteTarget,
        session_id: &str,
    ) -> Result<Option<CapturedRewriteTrace>, AutomationError> {
        // Session details loaded from SQLite omit rule traces, which have
        // their own persisted rows. Fetch the same trace the inspector shows.
        let conn = self
            .state
            .lock_db_for_ipc()
            .map_err(AutomationError::internal)?;
        let map_error =
            |error| AutomationError::internal(format!("read captured rewrite trace: {error}"));
        let run = load_rewrite_runs_for_session(&conn, session_id)
            .map_err(map_error)?
            .into_iter()
            .find(|run| {
                run.rule_id == target.rule.id
                    && run.workspace_id == target.rule.workspace_id
                    && run.stage == "response"
            });
        let Some(run) = run else { return Ok(None) };
        let entries =
            load_rewrite_run_entries(&conn, std::slice::from_ref(&run.id)).map_err(map_error)?;
        Ok(Some(CapturedRewriteTrace { run, entries }))
    }

    fn record_session_rewrite_verification(
        &self,
        target: &SessionRewriteTarget,
        detail: &ProxySessionDetail,
        trace: Option<&CapturedRewriteTrace>,
        wait: &RewriteEvidenceWait,
        sequence: i64,
        authorize_record: impl FnOnce() -> Result<(), AutomationError>,
    ) -> Result<Value, AutomationError> {
        let document = captured_document(detail);
        let document_available = document.is_some();
        let mut observations = Vec::with_capacity(target.fields.len());
        for field in &target.fields {
            let actual = document
                .as_ref()
                .and_then(|document| read_json_field(document, &field.path).cloned());
            let value_available = actual.is_some();
            let actual = actual.unwrap_or(Value::Null);
            let passed = value_available && actual == field.expected;
            observations.push(FieldObservation {
                path: &field.path,
                expected: &field.expected,
                actual,
                value_available,
                passed,
            });
        }
        let all_equal = observations.iter().all(|observation| observation.passed);
        let any_available = observations
            .iter()
            .any(|observation| observation.value_available);

        if self.wait_expiry(target)?.is_none() {
            return Ok(wait.result(target, "expired", None));
        }
        let (status, code, verification_status) = match trace
            .map(|trace| trace.run.outcome.as_str())
        {
            Some("skipped") => (
                "skipped",
                if is_http2(&detail.summary.http_version) && !supports_response_body_rewrite(true) {
                    "HTTP2_BODY_REWRITE_UNSUPPORTED"
                } else {
                    "REWRITE_SKIPPED"
                },
                "rule_failed",
            ),
            // A successful rule trace with no readable body cannot prove the
            // values, so it is not a mismatch.
            Some("success") if !document_available => (
                "insufficient_evidence",
                "RESPONSE_BODY_UNAVAILABLE",
                "insufficient_evidence",
            ),
            Some("success") if all_equal => ("verified", "VERIFIED", "passed"),
            Some("success") => (
                "mismatch",
                if any_available {
                    "VALUE_MISMATCH"
                } else {
                    "RESPONSE_FIELD_UNAVAILABLE"
                },
                "assertion_failed",
            ),
            Some(_) => ("mismatch", "REWRITE_FAILED", "rule_failed"),
            None if detail
                .failure
                .as_ref()
                .is_some_and(|failure| failure.origin == "upstream") =>
            {
                ("mismatch", "UPSTREAM_FAILED", "upstream_failed")
            }
            None => ("mismatch", "RULE_NOT_MATCHED", "not_matched"),
        };

        let session_id = detail.id.clone();
        let matched = trace
            .map(|trace| trace.run.rule_id.clone())
            .into_iter()
            .collect::<Vec<_>>();
        let expectations = observations
            .iter()
            .enumerate()
            .map(|(index, observation)| AutomationAssertion {
                id: assertion_id(index),
                subject: "responseBody".into(),
                path: Some(observation.path.to_string()),
                operator: "equals".into(),
                expected: Some(observation.expected.clone()),
            })
            .collect::<Vec<_>>();
        let assertion_results = observations
            .iter()
            .enumerate()
            .map(|(index, observation)| AutomationAssertionResult {
                id: assertion_id(index),
                subject: "responseBody".into(),
                path: Some(observation.path.to_string()),
                passed: observation.passed,
                message: if observation.passed {
                    "The captured JSON value matches."
                } else {
                    "The captured JSON value could not be confirmed."
                }
                .into(),
                actual: observation
                    .value_available
                    .then(|| observation.actual.clone()),
            })
            .collect::<Vec<_>>();
        let options = VerifyAutomationChangeParams {
            change_id: target.change.id.clone(),
            mode: "external".into(),
            baseline_session_ids: Vec::new(),
            requests: Vec::new(),
            external_session_ids: vec![session_id.clone()],
            assertions: expectations,
        };
        let evidence = AutomationVerificationRequestResult {
            r#ref: session_id.clone(),
            status: verification_status.into(),
            matched_rule_ids: matched,
            rule_trace_refs: trace
                .map(|trace| trace.run.id.clone())
                .into_iter()
                .collect(),
            assertions: assertion_results,
            evidence_session_ids: vec![session_id.clone()],
            response_status: Some(detail.summary.status_code),
            final_url: None,
            conflict: None,
        };
        authorize_record()?;
        let verified = self.state.persist_verification(
            &target.change,
            &options,
            target.change.runtime_generation.ok_or_else(|| {
                AutomationError::internal("Active patch is missing its runtime generation")
            })?,
            &[evidence],
            std::slice::from_ref(&session_id),
            &["External evidence covers the captured HTTP response and its rewrite trace.".into()],
        )?;
        let mut result = wait.result(target, status, Some(sequence));
        result["code"] = json!(code);
        result["sessionId"] = json!(session_id);
        result["responseStatus"] = json!(detail.summary.status_code);
        result["evidenceLevel"] = json!("external");
        result["verificationId"] = json!(verified.verification_id);
        result["ruleTrace"] = json!(trace.map(|trace| {
            json!({
                "id": trace.run.id, "ruleId": trace.run.rule_id,
                "outcome": trace.run.outcome, "stage": trace.run.stage,
                "entries": trace.entries.iter().map(|entry| {
                    json!({ "kind": entry.kind, "key": entry.key, "message": entry.message })
                }).collect::<Vec<_>>(),
            })
        }));
        let assertion_value = |observation: &FieldObservation| {
            json!({
                "subject": "responseBody", "path": observation.path,
                "actual": observation.actual, "expected": observation.expected,
                "valueAvailable": observation.value_available, "passed": observation.passed,
            })
        };
        result["assertions"] = json!(observations.iter().map(assertion_value).collect::<Vec<_>>());
        result["fieldCount"] = json!(target.fields.len());
        Ok(result)
    }
}

struct FieldObservation<'a> {
    path: &'a str,
    expected: &'a Value,
    actual: Value,
    value_available: bool,
    passed: bool,
}

fn assertion_id(index: usize) -> String {
    if index == 0 {
        "response-json-field".to_string()
    } else {
        format!("response-json-field-{}", index + 1)
    }
}

fn load_wait_change(
    conn: &aiproxy_db::rusqlite::Connection,
    id: &str,
) -> Result<Option<AutomationChangeSetRow>, AutomationError> {
    automation::load_automation_change_set(conn, id)
        .map_err(|error| AutomationError::internal(format!("load temporary rewrite: {error}")))
}

struct RewriteEvidenceWait {
    initial_watermark: CompletionWatermark,
}

impl RewriteEvidenceWait {
    fn result(&self, target: &SessionRewriteTarget, status: &str, sequence: Option<i64>) -> Value {
        let watermark = self
            .initial_watermark
            .at(sequence.unwrap_or(self.initial_watermark.sequence()))
            .encode();
        json!({
            "status": status, "ruleId": target.rule.id, "changeId": target.change.id,
            "activatedAt": target.change.activated_at, "runtimeGeneration": target.change.runtime_generation,
            "watermark": watermark, "assertions": [],
        })
    }
}

fn is_external_capture(detail: &ProxySessionDetail) -> bool {
    !matches!(
        detail.timing_source.as_deref(),
        Some("compose" | "agentReplay")
    ) && !detail.request_headers.iter().any(|header| {
        header
            .name
            .eq_ignore_ascii_case(AUTOMATION_VERIFICATION_HEADER)
            || header
                .name
                .eq_ignore_ascii_case(AGENT_REQUEST_MARKER_HEADER)
    })
}

fn current_listener_capture(
    state: &AppState,
    target: &SessionRewriteTarget,
    detail: &ProxySessionDetail,
) -> bool {
    // Without a trace, use only the current listener to attribute the request
    // to the target workspace. Older sessions have no persisted workspace ID.
    let status = state.read_status();
    status.running
        && status.active_workspace_id.as_deref() == Some(target.rule.workspace_id.as_str())
        && status
            .started_at
            .as_deref()
            .and_then(parse_time)
            .zip(parse_time(&detail.summary.started_at))
            .is_some_and(|(listener_start, request_start)| request_start >= listener_start)
}

fn captured_document(detail: &ProxySessionDetail) -> Option<Value> {
    let body = detail.response_body.as_ref()?;
    if body.truncated {
        return None;
    }
    if let Some(bytes) = body.in_memory_bytes() {
        if bytes.len() > MAX_BODY_BYTES {
            return None;
        }
        serde_json::from_slice(bytes).ok()
    } else {
        let file = std::fs::File::open(body.file_path()?).ok()?;
        if file.metadata().ok()?.len() > MAX_BODY_BYTES as u64 {
            return None;
        }
        serde_json::from_reader(std::io::BufReader::new(file)).ok()
    }
}
