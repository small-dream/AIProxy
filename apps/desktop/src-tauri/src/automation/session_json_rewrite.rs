use std::collections::BTreeSet;

use aiproxy_agent_control::{
    AutomationRewriteMatch, AutomationUpsert, AutomationUpserts, CreateSessionPatchParams,
    SessionPatchMode, SessionPatchTargetType,
};
use aiproxy_db::sessions::load_session_summary;
use aiproxy_proxy_core::{
    session_rewrite_url_matches, supports_response_body_rewrite, ProxySessionSummary,
    AGENT_REQUEST_MARKER_HEADER, AUTOMATION_VERIFICATION_HEADER, SESSION_REWRITE_MATCH_TYPE,
};
use chrono::{DateTime, Utc};
use url::Url;

use super::*;

const RESOURCE_REF: &str = "session-json-rewrite";

mod renewal;
mod verification;

/// Borrows the desktop runtime. Patch ownership and evidence live in the repository,
/// so a new MCP connection can resume a change without retaining this service.
#[derive(Clone, Copy)]
pub(crate) struct SessionPatchService<'a> {
    state: &'a AppState,
}

impl AppState {
    pub(crate) fn session_patches(&self) -> SessionPatchService<'_> {
        SessionPatchService { state: self }
    }
}

impl SessionPatchService<'_> {
    pub(crate) fn resolve_scope(
        self,
        params: &aiproxy_agent_control::PatchSource,
    ) -> Result<Value, AutomationError> {
        let status = self.state.read_status();
        let Some(workspace) = status.active_workspace_id.as_deref() else {
            return Ok(capture_stopped());
        };
        match self.resolve_session_source(
            &params.session_id,
            params.match_query_keys.as_deref(),
            workspace,
        )? {
            Ok(source) => Ok(json!({"status":"ready", "match":source.match_scope})),
            Err(result) => Ok(result),
        }
    }

    pub(crate) async fn create(
        self,
        params: CreateSessionPatchParams,
        caller: (&str, &str),
        permissions: AutomationPermissions,
        authorize: impl Fn(&Value) -> Result<(), AutomationError>,
    ) -> Result<Value, AutomationError> {
        validate_patch_params(&params)?;
        if !permissions.manage_automation {
            return Err(AutomationError::new(
                "CONTROL_PERMISSION_DENIED",
                "manageAutomation is disabled",
            ));
        }

        let _proxy = self.state.proxy_op_lock().lock().await;
        let _automation = self.state.automation_mutation_lock().lock().await;
        let status = self.state.read_status();
        let Some(workspace_id) = status.active_workspace_id.as_deref() else {
            authorize(&Value::Null)?;
            return Ok(capture_stopped());
        };
        let source = match self
            .resolve_session_source(
                &params.session_id,
                params.match_query_keys.as_deref(),
                workspace_id,
            )
            .map_err(|error| match error.code.as_str() {
                "SESSION_NOT_FOUND" | "QUERY_PARAM_INVALID" | "INVALID_ARGUMENT" => {
                    AutomationError::new(
                        "SCOPE_CONFLICT",
                        "The previously resolved source match is no longer available.",
                    )
                }
                _ => error,
            })? {
            Ok(source) => source,
            Err(needs_input) => {
                authorize(&Value::Null)?;
                return Ok(needs_input);
            }
        };
        let match_scope = source.match_scope.clone();
        authorize(&match_scope)?;
        let plan = build_patch_plan(&params, workspace_id, &source.method, &source.pattern);
        if params.mode == SessionPatchMode::Create {
            validate_plan_shape(&plan)?;
            if let Some(existing) = self.find_session_rewrite_change(&plan, workspace_id)? {
                return existing_result(&existing, match_scope);
            }
        }
        if !status.running {
            return Ok(capture_stopped());
        }
        let preflight =
            self.session_rewrite_preflight(&status, workspace_id, &source.method, &source.pattern)?;
        if preflight["code"] == "HTTP2_BODY_REWRITE_UNSUPPORTED" {
            return Ok(
                json!({ "status": "blocked", "match": match_scope, "preflight": preflight }),
            );
        }
        if params.mode == SessionPatchMode::Preview {
            let ops = params
                .ops
                .iter()
                .map(|op| json!({ "jsonPath": op.json_path, "valueType": json_type(&op.value) }))
                .collect::<Vec<_>>();
            return Ok(json!({
                "status": "ready", "match": match_scope, "ops": ops,
                "preflight": preflight,
            }));
        }

        let mut prepared = self
            .state
            .prepare_automation_plan(&plan, caller, permissions)?;
        let activated = Utc::now();
        let activated_at = activated.to_rfc3339();
        let expires_at =
            (activated + chrono::Duration::seconds(params.ttl_seconds as i64)).to_rfc3339();
        prepared.expires_at = Some(expires_at.clone());
        for item in &mut prepared.items {
            if let Some(metadata) = item.metadata_after.as_mut() {
                metadata.expires_at = Some(expires_at.clone());
            }
        }
        authorize(&match_scope)?;
        self.state
            .commit_prepared_change(&prepared, caller, &HashMap::new())?;
        let generation = match self.state.publish_runtime(
            Some(workspace_id),
            Some(&prepared.change_id),
            Some((&prepared.change_id, &activated_at)),
        ) {
            Ok(generation) => generation,
            Err(error) => {
                self.abort_session_rewrite(&prepared.change_id)?;
                return Err(AutomationError::new(
                    "RUNTIME_PUBLISH_FAILED",
                    format!("Temporary patch was not published: {}", error.message),
                ));
            }
        };
        self.state.emit_automation_changed(
            "create_session_patch",
            std::slice::from_ref(&prepared.change_id),
            generation,
        );
        Ok(json!({
            "status": "active",
            "ruleId": prepared.resource_ids_by_ref.get(RESOURCE_REF),
            "changeId": prepared.change_id, "activatedAt": activated_at, "expiresAt": expires_at,
            "runtimeGeneration": generation, "idempotent": false,
            "match": match_scope, "preflight": preflight,
            "fieldCount": params.ops.len(), "verification": { "status": "pending" },
        }))
    }

    /// Resolve the captured session and derive the exact match scope. Returns
    /// `Ok(Err(needs_input))` when the caller must choose query discriminators.
    fn resolve_session_source(
        &self,
        session_id: &str,
        match_query_keys: Option<&[String]>,
        workspace_id: &str,
    ) -> Result<Result<ResolvedSessionSource, Value>, AutomationError> {
        let source = {
            let conn = self
                .state
                .lock_db_for_ipc()
                .map_err(AutomationError::internal)?;
            load_session_summary(&conn, session_id)
                .map_err(|error| {
                    AutomationError::internal(format!("load source session: {error}"))
                })?
                .ok_or_else(|| {
                    AutomationError::new("SESSION_NOT_FOUND", "Source session not found.")
                })?
        };
        let url = Url::parse(&source.url)
            .ok()
            .filter(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
            })
            .ok_or_else(|| {
                AutomationError::new(
                    "INVALID_ARGUMENT",
                    "Source session must have an HTTP or HTTPS origin.",
                )
            })?;
        if source.method == "CONNECT" || source.status_code == 0 {
            return Err(AutomationError::new(
                "INVALID_ARGUMENT",
                "Source session must contain a completed HTTP response.",
            ));
        }
        let query = match resolve_query_keys(&url, match_query_keys)? {
            Ok(query) => query,
            Err(keys) => {
                return Ok(Err(json!({
                    "status": "needs_input", "code": "QUERY_MATCH_REQUIRED",
                    "queryKeys": keys,
                })));
            }
        };
        let pattern = match_pattern(url, &query);
        let match_scope = json!({
            "urlPattern": pattern.as_str(), "scheme": pattern.scheme(), "host": pattern.host_str(),
            "port": pattern.port_or_known_default(), "path": pattern.path(),
            "method": source.method, "queryParams": query, "workspaceId": workspace_id,
        });
        Ok(Ok(ResolvedSessionSource {
            method: source.method,
            pattern,
            match_scope,
        }))
    }

    fn find_session_rewrite_change(
        &self,
        plan: &AutomationPlan,
        workspace_id: &str,
    ) -> Result<Option<AutomationChangeSetRow>, AutomationError> {
        let conn = self
            .state
            .lock_db_for_ipc()
            .map_err(AutomationError::internal)?;
        let change = automation::load_automation_change_by_idempotency(
            &conn,
            &format!("workspace:{workspace_id}"),
            &plan.idempotency_key,
        )
        .map_err(|error| {
            AutomationError::internal(format!("load temporary rewrite idempotency: {error}"))
        })?;
        if let Some(change) = &change {
            let plan_hash = hash_json(&serde_json::to_value(plan).map_err(|error| {
                AutomationError::internal(format!("serialize session rewrite plan: {error}"))
            })?)?;
            if change.plan_hash != plan_hash {
                return Err(AutomationError::new(
                    "IDEMPOTENCY_CONFLICT",
                    "idempotencyKey was already used for a different automation plan.",
                ));
            }
        }
        Ok(change)
    }

    fn abort_session_rewrite(&self, change_id: &str) -> Result<(), AutomationError> {
        let mut conn = self
            .state
            .lock_db_for_ipc()
            .map_err(AutomationError::internal)?;
        let tx = conn.transaction().map_err(|error| {
            AutomationError::internal(format!("begin unpublished rewrite cleanup: {error}"))
        })?;
        automation::delete_automation_resources_for_change(&tx, change_id)
            .and_then(|()| {
                automation::update_automation_change_status(
                    &tx,
                    change_id,
                    "aborted",
                    None,
                    None,
                    None,
                    Some(&Utc::now().to_rfc3339()),
                )
            })
            .map_err(|error| {
                AutomationError::internal(format!("abort unpublished rewrite: {error}"))
            })?;
        tx.commit().map_err(|error| {
            AutomationError::internal(format!("commit unpublished rewrite cleanup: {error}"))
        })
    }

    fn session_rewrite_preflight(
        &self,
        status: &crate::bootstrap::BootstrapStatus,
        workspace_id: &str,
        method: &str,
        pattern: &Url,
    ) -> Result<Value, AutomationError> {
        let saved_http2 = self
            .state
            .read_workspace_manager()
            .load(workspace_id)
            .map(|workspace| workspace.http2_enabled);
        let evidence = self.current_session_rewrite_evidence(status, method, pattern)?;
        Ok(protocol_preflight(
            workspace_id,
            saved_http2,
            status.http2_enabled,
            evidence.as_ref(),
        ))
    }

    fn current_session_rewrite_evidence(
        &self,
        status: &crate::bootstrap::BootstrapStatus,
        method: &str,
        pattern: &Url,
    ) -> Result<Option<ProxySessionSummary>, AutomationError> {
        let Some(started_at) = status.started_at.as_deref().and_then(parse_time) else {
            return Ok(None);
        };
        // The desktop has one local capture listener at a time. The listener
        // start boundary excludes sessions from the preceding workspace/runtime.
        let mut candidates = self.state.read_sessions();
        candidates.retain(|session| {
            session.status_code > 0
                && session.method == method
                && session
                    .host
                    .eq_ignore_ascii_case(pattern.host_str().unwrap_or_default())
                && parse_time(&session.started_at).is_some_and(|time| time >= started_at)
                && Url::parse(&session.url)
                    .is_ok_and(|url| session_rewrite_url_matches(pattern, &url))
        });
        candidates.sort_by_key(|session| {
            (
                !is_http2(&session.http_version),
                std::cmp::Reverse(parse_time(&session.started_at)),
            )
        });
        for session in candidates {
            let detail = self
                .state
                .read_session_detail(&session.id)
                .map_err(AutomationError::internal)?;
            if let Some(value) = detail {
                let agent_generated = matches!(
                    value.timing_source.as_deref(),
                    Some("compose" | "agentReplay")
                ) || value.request_headers.iter().any(|header| {
                    header
                        .name
                        .eq_ignore_ascii_case(AGENT_REQUEST_MARKER_HEADER)
                        || header
                            .name
                            .eq_ignore_ascii_case(AUTOMATION_VERIFICATION_HEADER)
                });
                if !agent_generated {
                    return Ok(Some(session));
                }
            }
        }
        Ok(None)
    }
}

struct PatchFieldExpectation {
    path: String,
    expected: Value,
}

struct SessionRewriteTarget {
    change: AutomationChangeSetRow,
    rule: RewriteRule,
    pattern: Url,
    method: String,
    fields: Vec<PatchFieldExpectation>,
}

fn load_session_rewrite_target(
    conn: &aiproxy_db::rusqlite::Connection,
    change: AutomationChangeSetRow,
) -> Result<SessionRewriteTarget, AutomationError> {
    let unsupported = || {
        AutomationError::new(
            "UNSUPPORTED_REWRITE",
            "The requested change does not own a temporary session JSON rewrite.",
        )
    };
    let summary: Value = serde_json::from_str(&change.summary_json).map_err(|_| unsupported())?;
    let rule_id = summary["resourceIdsByRef"][RESOURCE_REF]
        .as_str()
        .filter(|_| change.lifecycle == "ephemeral" && change.scope == "workspace")
        .ok_or_else(unsupported)?;
    let items = automation::load_automation_change_items(conn, &change.id)
        .map_err(|error| AutomationError::internal(format!("load session rewrite: {error}")))?;
    let [item] = items.as_slice() else {
        return Err(unsupported());
    };
    let rule: RewriteRule = item
        .after_json
        .as_deref()
        .filter(|_| {
            item.resource_kind == "rewrite"
                && item.operation == "create"
                && item.resource_id == rule_id
        })
        .and_then(|value| serde_json::from_str(value).ok())
        .ok_or_else(unsupported)?;
    let [method] = rule.r#match.methods.as_slice() else {
        return Err(unsupported());
    };
    let pattern = Url::parse(&rule.r#match.url_pattern)
        .ok()
        .filter(|url| url.has_host() && matches!(url.scheme(), "http" | "https"))
        .filter(|_| {
            rule.enabled
                && rule.id == rule_id
                && change.workspace_id.as_deref() == Some(rule.workspace_id.as_str())
                && rule.r#match.stage == "response"
                && rule.r#match.match_type.as_deref() == Some(SESSION_REWRITE_MATCH_TYPE)
        })
        .ok_or_else(unsupported)?;
    let [action] = rule.actions.as_deref().unwrap_or_default() else {
        return Err(unsupported());
    };
    let field_values = action["payload"]["fields"]
        .as_array()
        .filter(|fields| !fields.is_empty() && fields.len() <= 30)
        .ok_or_else(unsupported)?;
    let mut fields = Vec::with_capacity(field_values.len());
    for field in field_values {
        let path = field["path"]
            .as_str()
            .filter(|_| {
                action["rewriteType"] == "body"
                    && action["payload"]["target"] == "response"
                    && action["payload"]["mode"] == "existingFields"
                    && field["operation"] == "set"
                    && field["valueType"] == "json"
            })
            .ok_or_else(unsupported)?
            .to_owned();
        let expected: Value = field["value"]
            .as_str()
            .and_then(|value| serde_json::from_str(value).ok())
            .filter(|value: &Value| {
                !value.is_object()
                    && (!value.is_array() || value.as_array().is_some_and(Vec::is_empty))
            })
            .ok_or_else(unsupported)?;
        fields.push(PatchFieldExpectation { path, expected });
    }
    // A persisted rule is trusted input, but a malformed group must not claim
    // to verify more than it can.
    for (index, field) in fields.iter().enumerate() {
        if fields.iter().skip(index + 1).any(|other| {
            aiproxy_proxy_core::json_field_paths_overlap(&field.path, &other.path).unwrap_or(true)
        }) {
            return Err(unsupported());
        }
    }
    Ok(SessionRewriteTarget {
        change,
        method: method.clone(),
        rule,
        pattern,
        fields,
    })
}

fn capture_stopped() -> Value {
    json!({
        "status": "blocked", "preflight": {
            "code": "CAPTURE_STOPPED", "appRunning": true, "controlAvailable": true,
            "recommendedAction": "Start capture in the target workspace.",
        },
    })
}

fn resolve_query_keys(
    url: &Url,
    requested: Option<&[String]>,
) -> Result<Result<BTreeMap<String, String>, Vec<String>>, AutomationError> {
    let pairs = url.query_pairs().collect::<Vec<_>>();
    let default = ["_method".to_owned()];
    let keys = match requested {
        Some(keys) => keys,
        None if pairs.is_empty() => &[],
        None if pairs.iter().filter(|(key, _)| key == "_method").count() == 1 => &default,
        None => {
            let names = pairs
                .iter()
                .map(|(key, _)| key.to_string())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .take(20)
                .collect();
            return Ok(Err(names));
        }
    };
    if keys.len() > 20 {
        return Err(AutomationError::new(
            "INVALID_ARGUMENT",
            "matchQueryKeys accepts at most 20 keys.",
        ));
    }
    let mut query = BTreeMap::new();
    for key in keys {
        let mut values = pairs.iter().filter(|(name, _)| name == key);
        let value = values.next().filter(|(_, value)| value.len() <= 1024);
        if let Some((_, value)) = value {
            if !key.is_empty()
                && key.len() <= 128
                && values.next().is_none()
                && query.insert(key.clone(), value.to_string()).is_none()
            {
                continue;
            }
        }
        return Err(AutomationError::new(
            "QUERY_PARAM_INVALID",
            "Each match key must appear exactly once in both the input and captured query.",
        ));
    }
    Ok(Ok(query))
}

fn match_pattern(mut url: Url, query: &BTreeMap<String, String>) -> Url {
    url.set_query(None);
    url.set_fragment(None);
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    url
}

struct ResolvedSessionSource {
    method: String,
    pattern: Url,
    match_scope: Value,
}

const MAX_PATCH_OPS: usize = 30;
const MAX_PATCH_VALUE_BYTES: usize = 64 * 1024;

fn validate_patch_params(params: &CreateSessionPatchParams) -> Result<(), AutomationError> {
    if params.session_id.is_empty()
        || !(60..=3600).contains(&params.ttl_seconds)
        || params.ops.is_empty()
        || params.ops.len() > MAX_PATCH_OPS
    {
        return Err(AutomationError::new(
            "INVALID_ARGUMENT",
            "Invalid session patch parameters.",
        ));
    }
    if params.mode == SessionPatchMode::Create {
        let valid_key = params
            .idempotency_key
            .as_ref()
            .is_some_and(|key| (16..=128).contains(&key.len()));
        if !valid_key {
            return Err(AutomationError::new(
                "INVALID_ARGUMENT",
                "create requires an idempotencyKey of 16–128 bytes.",
            ));
        }
    }
    let mut paths: Vec<&str> = Vec::with_capacity(params.ops.len());
    for op in &params.ops {
        if op.json_path == "$"
            || !op.json_path.starts_with('$')
            || op.json_path.len() > 1024
            || op.json_path.chars().any(char::is_control)
        {
            return Err(AutomationError::new(
                "JSON_PATH_INVALID",
                "Each patch target must select one existing JSON field.",
            ));
        }
        aiproxy_proxy_core::validate_json_field_path(&op.json_path).map_err(|_| {
            AutomationError::new(
                "JSON_PATH_INVALID",
                "Each patch target must select one existing JSON field.",
            )
        })?;
        if !valid_patch_value(&op.value) {
            return Err(AutomationError::new(
                "INVALID_ARGUMENT",
                "A patch value must be a JSON scalar (at most 64 KiB) or an empty array.",
            ));
        }
        if (op.existing_type == SessionPatchTargetType::Array) != op.value.is_array() {
            return Err(AutomationError::new(
                "INVALID_ARGUMENT",
                "A scalar target can only receive a scalar, and an array target can only be cleared to [].",
            ));
        }
        for other in &paths {
            if aiproxy_proxy_core::json_field_paths_overlap(other, &op.json_path).unwrap_or(true) {
                return Err(AutomationError::new(
                    "INVALID_ARGUMENT",
                    "Patch targets must be distinct and must not contain one another.",
                ));
            }
        }
        paths.push(&op.json_path);
    }
    Ok(())
}

fn valid_patch_value(value: &Value) -> bool {
    match value {
        Value::Object(_) => false,
        Value::Array(items) => items.is_empty(),
        Value::String(text) => text.len() <= MAX_PATCH_VALUE_BYTES,
        _ => true,
    }
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn build_patch_plan(
    params: &CreateSessionPatchParams,
    workspace_id: &str,
    method: &str,
    pattern: &Url,
) -> AutomationPlan {
    let fields = params
        .ops
        .iter()
        .map(|op| {
            json!({
                "operation": "set", "path": op.json_path, "existingType": op.existing_type,
                "valueType": "json", "value": op.value.to_string(),
            })
        })
        .collect::<Vec<_>>();
    AutomationPlan {
        scope: "workspace".to_owned(),
        workspace_id: Some(workspace_id.to_owned()),
        lifecycle: "ephemeral".to_owned(),
        ttl_seconds: Some(params.ttl_seconds),
        idempotency_key: params.idempotency_key.clone().unwrap_or_default(),
        upserts: AutomationUpserts {
            rewrite: vec![AutomationUpsert {
                id: None,
                expected_version: None,
                r#ref: Some(RESOURCE_REF.to_owned()),
                resource: AutomationRewriteResource {
                    enabled: Some(true),
                    name: "Session JSON response patch".to_owned(),
                    note: Some(format!("Source session {}", params.session_id)),
                    priority: 0,
                    r#match: AutomationRewriteMatch {
                        methods: vec![method.to_owned()],
                        stage: "response".to_owned(),
                        url_pattern: pattern.to_string(),
                        match_type: Some(SESSION_REWRITE_MATCH_TYPE.to_owned()),
                    },
                    rewrite_type: Some("body".to_owned()),
                    payload: Value::Null,
                    actions: vec![json!({
                        "rewriteType": "body",
                        "payload": {
                            "target": "response", "contentType": "application/json",
                            "mode": "existingFields", "requireAllExisting": true,
                            "fields": fields,
                        },
                    })],
                },
            }],
            ..AutomationUpserts::default()
        },
        ..AutomationPlan::default()
    }
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.to_utc())
}

fn is_http2(version: &str) -> bool {
    matches!(version, "2" | "2.0" | "HTTP/2" | "h2")
}

fn protocol_preflight(
    workspace_id: &str,
    saved_http2: Option<bool>,
    runtime_http2: bool,
    evidence: Option<&ProxySessionSummary>,
) -> Value {
    let mut result = json!({
        "workspaceId": workspace_id, "savedHttp2Enabled": saved_http2,
        "runtimeHttp2Enabled": runtime_http2, "appRunning": true, "controlAvailable": true,
        "observedProtocol": evidence.map(|session| if is_http2(&session.http_version) {
            "h2"
        } else {
            session.http_version.as_str()
        }),
        "evidenceSessionId": evidence.map(|session| &session.id),
    });
    if !supports_response_body_rewrite(true) {
        if evidence.is_some_and(|session| is_http2(&session.http_version)) {
            result["code"] = json!("HTTP2_BODY_REWRITE_UNSUPPORTED");
            result["recommendedAction"] = json!(if saved_http2 == Some(false) {
                "Reapply the workspace's saved HTTP/2-off setting, then retry."
            } else {
                "Disable HTTP/2 for the workspace and restart capture, then retry."
            });
        } else if runtime_http2 {
            result["warnings"] = json!(["HTTP2_MAY_SKIP_BODY_REWRITE"]);
        }
    }
    result
}

fn existing_result(
    change: &AutomationChangeSetRow,
    match_scope: Value,
) -> Result<Value, AutomationError> {
    if change.status != "active"
        || change
            .expires_at
            .as_deref()
            .and_then(parse_time)
            .is_none_or(|deadline| deadline <= Utc::now())
    {
        return Err(AutomationError::new(
            "CHANGE_NOT_APPLICABLE",
            "This temporary rewrite is no longer active. Use a new idempotencyKey to create another rule.",
        ).with_details(json!({ "changeId": change.id })));
    }
    let summary: Value = serde_json::from_str(&change.summary_json).map_err(|error| {
        AutomationError::internal(format!("read temporary rewrite summary: {error}"))
    })?;
    Ok(json!({
        "status": "active", "ruleId": summary["resourceIdsByRef"][RESOURCE_REF],
        "changeId": change.id, "activatedAt": change.activated_at, "expiresAt": change.expires_at,
        "runtimeGeneration": change.runtime_generation, "idempotent": true,
        "match": match_scope, "verification": { "status": "pending" },
    }))
}

#[cfg(test)]
#[path = "session_json_rewrite_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "session_json_rewrite_lifecycle_tests.rs"]
mod lifecycle_tests;
