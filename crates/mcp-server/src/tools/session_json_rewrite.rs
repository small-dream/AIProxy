use aiproxy_agent_control::{
    AgentCapability, AgentGrantRequestPolicy, AgentGrantScope, ControlOperation, ControlPermission,
    CreateSessionPatchParams, ExtendSessionPatchParams, PatchReadUse, PatchSource,
    ScopedSessionPatch, SessionPatchMode, SessionPatchOp, SessionPatchTargetType,
    WaitForSessionPatchParams,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};
use url::Url;

use crate::context::AppContext;
use crate::control_client::{
    call_control, request_capability_grant, use_capability_grant, CapabilityGrantRequest,
    ControlCaller,
};
use crate::protocol::{ToolError, ToolMeta};
use crate::redaction::Redactor;

use super::automation::redact_automation_fields;
use super::body::{
    json_type_name, load_required_body_reference, parse_json_paths, read_body_bytes,
    render_json_path, require_session_details, BodyPart, JsonPathSegment,
};
use super::control::{
    ensure_audit, ensure_permission, ensure_permissions, get_app_status, ToolResult,
};
use super::sessions::{parse_watermark, require_session_id};

const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_VALUE_BYTES: usize = 64 * 1024;
const MAX_CANDIDATES: usize = 10;
const MAX_PREVIEW_VALUE_BYTES: usize = 1024;
const MAX_PATCH_OPS: usize = 30;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum SessionJsonRewriteTarget {
    Key {
        key: String,
    },
    Path {
        #[serde(rename = "jsonPath")]
        json_path: String,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionPatchOpRequest {
    /// Only `set` is supported in this release.
    #[serde(rename = "op")]
    pub operation: String,
    /// Exactly one of key or jsonPath.
    pub target: SessionJsonRewriteTarget,
    /// Replacement JSON scalar, explicit null, or an empty array.
    pub value: Value,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResponsePatchRequest {
    /// One to thirty atomic field replacements.
    pub json_ops: Vec<SessionPatchOpRequest>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSessionPatchRequest {
    /// Preview is read-only and is the default. Create publishes a temporary rule.
    #[serde(default)]
    pub mode: SessionPatchMode,
    /// Exact session ID or a unique prefix of at least 8 characters.
    pub session_id: String,
    /// Multi-field response patch definition.
    pub response_patch: ResponsePatchRequest,
    /// Pick query keys from the capture. Defaults to the single _method key.
    pub match_query_keys: Option<Vec<String>>,
    /// Temporary rule lifetime, 60–3600 seconds. Defaults to 600.
    #[schemars(range(min = 60, max = 3600))]
    pub ttl_seconds: Option<u64>,
    /// Required for create, 16–128 bytes. Reuse the key when retrying.
    pub idempotency_key: Option<String>,
}

struct ResolvedPatchOp {
    json_path: String,
    segments: Vec<JsonPathSegment>,
    value: Value,
    existing_type: SessionPatchTargetType,
    original: Value,
}

enum PatchResolution {
    Ready(Vec<ResolvedPatchOp>),
    NeedsInput {
        op_index: usize,
        candidates: Vec<Value>,
        has_more: bool,
    },
}

pub async fn create_session_patch(
    state: &AppContext,
    request: CreateSessionPatchRequest,
    caller: ControlCaller<'_>,
) -> ToolResult {
    validate_patch_request(&request)?;
    let config = state.config()?;
    if !config.permissions.read_sessions {
        return Err(ToolError::permission_denied(
            "Session reading is disabled. Enable readSessions in AIProxy Settings > Agent Access.",
        ));
    }
    ensure_permissions(
        &config,
        &[
            ControlPermission::ManageAutomation,
            ControlPermission::ReadBodies,
        ],
    )?;
    require_session_details(state)?;
    let session_id = require_session_id(state, &request.session_id).await?;
    let scope = AgentGrantScope {
        session_ids: vec![session_id.clone()],
        ..AgentGrantScope::default()
    };
    let source = PatchSource {
        session_id: session_id.clone(),
        match_query_keys: request.match_query_keys.clone(),
    };
    let initial_scope = call_control(
        &state.paths,
        ControlOperation::ResolvePatchScope(source),
        false,
        caller,
    )
    .await;
    let initial_scope = match initial_scope {
        Err(error) if error.code != "CONTROL_UNAVAILABLE" => return Err(error),
        result => result,
    };
    let body_read = if config.permissions.read_bodies {
        None
    } else {
        if config
            .grant_request_policy
            .get(&AgentCapability::ReadBodies)
            != Some(&AgentGrantRequestPolicy::Ask)
        {
            return Err(ToolError::permission_denied("Body reading is disabled."));
        }
        let grant = request_capability_grant(
            &state.paths,
            CapabilityGrantRequest {
                capability: AgentCapability::ReadBodies,
                action_summary: "Read the JSON response fields for a temporary patch".into(),
                scope,
                reason: "Resolve and authorize fields from one captured response.".into(),
                non_idempotent: false,
                resource_policy: None,
            },
            caller,
        )
        .await?;
        let id = uuid::Uuid::new_v4().to_string();
        use_capability_grant(
            &state.paths,
            &grant,
            caller,
            Some(PatchReadUse::Begin(id.clone())),
        )
        .await?;
        Some((grant, id))
    };
    let result = resolve_and_submit_patch(
        state,
        request,
        caller,
        session_id,
        initial_scope,
        body_read.as_ref().map(|(_, id)| id.clone()),
    )
    .await;
    // Release the reservation on every resolution, rejection, and IPC error path.
    if let Some((grant, id)) = &body_read {
        use_capability_grant(
            &state.paths,
            grant,
            caller,
            Some(PatchReadUse::Finish(id.clone())),
        )
        .await?;
    }
    if result.is_ok() {
        patch_read_config(state, body_read.is_some())?;
    }
    result
}

fn patch_read_config(
    state: &AppContext,
    reserved: bool,
) -> Result<crate::config::AgentAccessConfig, ToolError> {
    let live = state.config()?;
    let approved_read = reserved
        && live.grant_request_policy.get(&AgentCapability::ReadBodies)
            == Some(&AgentGrantRequestPolicy::Ask);
    if !live.permissions.read_sessions || !(live.permissions.read_bodies || approved_read) {
        return Err(ToolError::permission_denied(
            "Patch evidence requires current session and body access.",
        ));
    }
    ensure_permissions(&live, &[ControlPermission::ManageAutomation])?;
    Ok(live)
}

async fn resolve_and_submit_patch(
    state: &AppContext,
    request: CreateSessionPatchRequest,
    caller: ControlCaller<'_>,
    session_id: String,
    initial_scope: Result<Value, ToolError>,
    read_use_id: Option<String>,
) -> ToolResult {
    let scope = AgentGrantScope {
        session_ids: vec![session_id.clone()],
        ..Default::default()
    };
    let config = patch_read_config(state, read_use_id.is_some())?;
    ensure_audit(state)?;
    let redactor = Redactor::from_config(&config, &state.paths.data_dir)
        .map_err(|error| ToolError::new("INVALID_REDACTION_CONFIG", error))?;
    ensure_safe_query_scope(
        state,
        &session_id,
        request.match_query_keys.as_deref(),
        &redactor,
    )
    .await?;

    let reference = load_required_body_reference(state, &session_id, BodyPart::Response).await?;
    let store = state.body_store.clone();
    let targets = request
        .response_patch
        .json_ops
        .iter()
        .map(|op| op.target.clone())
        .collect::<Vec<_>>();
    let values = request
        .response_patch
        .json_ops
        .iter()
        .map(|op| op.value.clone())
        .collect::<Vec<_>>();
    let task_redactor = redactor.clone();
    let resolution = tokio::task::spawn_blocking(move || {
        let body = read_body_bytes(&store, &reference, 0, MAX_BODY_BYTES)?;
        if body.capture_truncated {
            return Err(ToolError::new(
                "BODY_CAPTURE_TRUNCATED",
                "The complete response JSON is required. Capture the response again.",
            ));
        }
        if body.has_more {
            return Err(ToolError::new(
                "BODY_TOO_LARGE",
                "The response JSON exceeds 8 MiB.",
            ));
        }
        let document: Value = serde_json::from_slice(&body.bytes).map_err(|_| {
            ToolError::new("BODY_NOT_JSON", "The captured response is not valid JSON.")
        })?;
        resolve_patch_ops(&document, &targets, &values, &task_redactor)
    })
    .await
    .map_err(|_| ToolError::new("INTERNAL_ERROR", "The JSON patch resolution task failed."))??;

    let ops = match resolution {
        PatchResolution::Ready(ops) => ops,
        PatchResolution::NeedsInput {
            op_index,
            candidates,
            has_more,
        } => {
            state
                .ensure_capability(
                    AgentCapability::ManageAutomation,
                    "Preview candidate patch paths for one capture".into(),
                    scope,
                    "The patch target needs a more specific path before a rule can be created."
                        .into(),
                    caller,
                )
                .await?;
            let mut meta = ToolMeta::new(has_more, false, None);
            meta.audit_recorded_remotely = Some(false);
            return Ok((
                json!({
                    "status": "needs_input", "code": "JSON_FIELD_AMBIGUOUS",
                    "sessionId": session_id, "opIndex": op_index,
                    "candidates": candidates, "hasMore": has_more,
                }),
                meta,
            ));
        }
    };

    let params = CreateSessionPatchParams {
        mode: request.mode,
        session_id: session_id.clone(),
        ops: ops
            .iter()
            .map(|op| SessionPatchOp {
                json_path: op.json_path.clone(),
                value: op.value.clone(),
                existing_type: op.existing_type,
            })
            .collect(),
        match_query_keys: request.match_query_keys,
        ttl_seconds: request.ttl_seconds.unwrap_or(600),
        idempotency_key: request.idempotency_key,
    };
    let summaries = ops.iter().map(patch_op_summary).collect::<Vec<_>>();
    let operation = match initial_scope {
        Ok(resolved) if resolved["status"] == "ready" => {
            if resolved["match"]["queryParams"]
                .as_object()
                .into_iter()
                .flatten()
                .any(|(key, value)| {
                    value.as_str().is_none_or(|value| {
                        !redactor.redact_named_value(key, value).records.is_empty()
                    })
                })
            {
                return Err(ToolError::permission_denied(
                    "Sensitive query parameters cannot be used as rewrite match criteria.",
                ));
            }
            Ok(ControlOperation::CreateSessionPatch(ScopedSessionPatch {
                patch: params,
                match_scope: resolved["match"].clone(),
                read_use_id,
            }))
        }
        Ok(mut result) => {
            state
                .ensure_capability(
                    AgentCapability::ManageAutomation,
                    "Inspect patch scope".into(),
                    scope,
                    "Inspect the captured patch scope.".into(),
                    caller,
                )
                .await?;
            result["sessionId"] = json!(session_id);
            result["ops"] = json!(summaries);
            return Ok((result, ToolMeta::new(false, false, None)));
        }
        Err(error) => Err(error),
    };
    let mut meta = ToolMeta::new(false, false, None);
    meta.audit_recorded_remotely = Some(false);
    let outcome = match operation {
        Ok(operation) => call_control(&state.paths, operation, false, caller).await,
        Err(error) => Err(error),
    };
    let mut data = match outcome {
        Ok(data) => {
            meta.audit_recorded_remotely = Some(request.mode == SessionPatchMode::Create);
            data
        }
        Err(error) if error.code == "CONTROL_UNAVAILABLE" => {
            let (status, _) = get_app_status(state).await?;
            if status["controlAvailable"] == true {
                return Err(error);
            }
            state
                .ensure_capability(
                    AgentCapability::ManageAutomation,
                    "Inspect patch preflight".into(),
                    scope,
                    "Inspect the captured patch preflight.".into(),
                    caller,
                )
                .await?;
            json!({
                "status": "blocked",
                "preflight": {
                    "code": error.code, "appRunning": status["appRunning"],
                    "controlAvailable": false, "message": status["controlError"]["message"],
                    "recommendedAction": if status["appRunning"] == true {
                        "Keep capture running and check get_app_status again after the desktop restores the local Agent control channel."
                    } else {
                        "Open AIProxy and start capture."
                    },
                },
            })
        }
        Err(error) => return Err(error),
    };
    data["sessionId"] = json!(session_id);
    data["ops"] = json!(summaries);
    Ok((data, meta))
}

fn validate_patch_request(request: &CreateSessionPatchRequest) -> Result<(), ToolError> {
    if request.session_id.trim().is_empty() {
        return Err(ToolError::invalid("sessionId is required."));
    }
    let ops = &request.response_patch.json_ops;
    if ops.is_empty() || ops.len() > MAX_PATCH_OPS {
        return Err(ToolError::invalid(
            "responsePatch.jsonOps requires between 1 and 30 operations.",
        ));
    }
    if !matches!(request.ttl_seconds.unwrap_or(600), 60..=3600) {
        return Err(ToolError::invalid(
            "ttlSeconds must be between 60 and 3600.",
        ));
    }
    if request.mode == SessionPatchMode::Create
        && !request
            .idempotency_key
            .as_ref()
            .is_some_and(|key| (16..=128).contains(&key.len()))
    {
        return Err(ToolError::invalid(
            "create requires an idempotencyKey of 16–128 bytes.",
        ));
    }
    for op in ops {
        if op.operation != "set" {
            return Err(ToolError::invalid(
                "Only responsePatch.jsonOps op=set is supported.",
            ));
        }
        if audit_patch_replacement(&op.value).is_err() {
            return Err(ToolError::invalid(
                "Each patch value must be a JSON scalar, explicit null, or an empty array.",
            ));
        }
    }
    Ok(())
}

fn audit_patch_replacement(value: &Value) -> Result<(), ()> {
    match value {
        Value::Object(_) => Err(()),
        Value::Array(items) if !items.is_empty() => Err(()),
        Value::String(text) if text.len() > MAX_VALUE_BYTES => Err(()),
        _ => Ok(()),
    }
}

fn resolve_patch_ops(
    document: &Value,
    targets: &[SessionJsonRewriteTarget],
    values: &[Value],
    redactor: &Redactor,
) -> Result<PatchResolution, ToolError> {
    let mut resolved: Vec<ResolvedPatchOp> = Vec::with_capacity(targets.len());
    for (index, (target, replacement)) in targets.iter().zip(values).enumerate() {
        let (json_path, segments, original) =
            match resolve_patch_target(document, target, redactor)? {
                PatchTarget::Unique {
                    path,
                    segments,
                    value,
                } => (path, segments, value),
                PatchTarget::Ambiguous {
                    candidates,
                    has_more,
                } => {
                    return Ok(PatchResolution::NeedsInput {
                        op_index: index,
                        candidates,
                        has_more,
                    });
                }
            };
        let existing_type = if original.is_array() {
            SessionPatchTargetType::Array
        } else if original.is_object() {
            return Err(ToolError::new(
                "UNSUPPORTED_FIELD_TYPE",
                "Patch targets must be existing JSON scalars or arrays.",
            ));
        } else {
            SessionPatchTargetType::Scalar
        };
        if (existing_type == SessionPatchTargetType::Array) != replacement.is_array() {
            return Err(ToolError::invalid(
                "A scalar target can only receive a scalar, and an array target can only be cleared to [].",
            ));
        }
        if path_is_sensitive(redactor, &segments)
            || value_hits_redaction(redactor, &json_path, original)
            || value_hits_redaction(redactor, &json_path, replacement)
        {
            return Err(ToolError::permission_denied(
                "Patch targets and values must not match sensitive-field rules.",
            ));
        }
        if resolved
            .iter()
            .any(|existing| paths_overlap(&existing.segments, &segments))
        {
            return Err(ToolError::invalid(
                "Patch targets must be distinct and must not contain one another.",
            ));
        }
        resolved.push(ResolvedPatchOp {
            json_path,
            segments,
            value: replacement.clone(),
            existing_type,
            original: original.clone(),
        });
    }
    Ok(PatchResolution::Ready(resolved))
}

enum PatchTarget<'a> {
    Unique {
        path: String,
        segments: Vec<JsonPathSegment>,
        value: &'a Value,
    },
    Ambiguous {
        candidates: Vec<Value>,
        has_more: bool,
    },
}

fn resolve_patch_target<'a>(
    document: &'a Value,
    target: &SessionJsonRewriteTarget,
    redactor: &Redactor,
) -> Result<PatchTarget<'a>, ToolError> {
    match target {
        SessionJsonRewriteTarget::Key { key } => {
            if key.len() > 256 || key.chars().any(char::is_control) {
                return Err(ToolError::invalid(
                    "key must be at most 256 bytes and contain no control characters.",
                ));
            }
            let mut matches = Vec::new();
            find_key(document, key, redactor, &mut Vec::new(), &mut matches);
            if matches.is_empty() {
                return Err(ToolError::new(
                    "JSON_FIELD_NOT_FOUND",
                    "The response does not contain the selected JSON field.",
                ));
            }
            let has_more = matches.len() > MAX_CANDIDATES;
            if matches.len() > 1 {
                let candidates = matches
                    .into_iter()
                    .take(MAX_CANDIDATES)
                    .map(|(path, value)| patch_candidate(path, value, redactor))
                    .collect();
                return Ok(PatchTarget::Ambiguous {
                    candidates,
                    has_more,
                });
            }
            let (path, value) = matches.pop().expect("one match");
            let segments = parse_json_paths(std::slice::from_ref(&path))?
                .pop()
                .expect("one parsed path");
            Ok(PatchTarget::Unique {
                path,
                segments,
                value,
            })
        }
        SessionJsonRewriteTarget::Path { json_path } => {
            let segments = parse_json_paths(std::slice::from_ref(json_path))?
                .pop()
                .expect("one parsed path");
            if segments.is_empty() || segments.contains(&JsonPathSegment::Wildcard) {
                return Err(ToolError::invalid(
                    "jsonPath must select a single existing JSON field.",
                ));
            }
            if path_is_sensitive(redactor, &segments) {
                return Err(ToolError::permission_denied(
                    "This JSON field is sensitive.",
                ));
            }
            let mut selected = Some(document);
            for segment in &segments {
                selected = match segment {
                    JsonPathSegment::Key(key) => {
                        selected.and_then(|value| value.as_object()?.get(key))
                    }
                    JsonPathSegment::Index(index) => selected.and_then(|value| value.get(*index)),
                    JsonPathSegment::Wildcard => unreachable!(),
                };
            }
            let Some(value) = selected else {
                return Err(ToolError::new(
                    "JSON_FIELD_NOT_FOUND",
                    "The response does not contain the selected JSON field.",
                ));
            };
            Ok(PatchTarget::Unique {
                path: render_json_path(&segments),
                segments,
                value,
            })
        }
    }
}

fn patch_candidate(path: String, value: &Value, redactor: &Redactor) -> Value {
    let sensitive = value_hits_redaction(redactor, &path, value);
    let mut candidate = json!({
        "jsonPath": path, "valueType": json_type_name(value),
    });
    let omitted = value.is_object()
        || value.is_array()
        || value
            .as_str()
            .is_some_and(|text| text.len() > MAX_PREVIEW_VALUE_BYTES)
        || sensitive;
    if omitted {
        candidate["valueOmitted"] = json!(true);
    } else {
        candidate["value"] = value.clone();
    }
    candidate
}

fn path_is_sensitive(redactor: &Redactor, segments: &[JsonPathSegment]) -> bool {
    segments.iter().any(|segment| match segment {
        JsonPathSegment::Key(key) => {
            redactor.is_sensitive_name(key) || !redactor.redact_text(key).records.is_empty()
        }
        _ => false,
    })
}

fn value_hits_redaction(redactor: &Redactor, path: &str, value: &Value) -> bool {
    if value
        .as_str()
        .is_some_and(|text| !redactor.redact_text(text).records.is_empty())
    {
        return true;
    }
    let mut records = Vec::new();
    let mut probe = value.clone();
    redactor.redact_json_value(&mut probe, path, &mut records);
    !records.is_empty()
}

fn paths_overlap(left: &[JsonPathSegment], right: &[JsonPathSegment]) -> bool {
    let (shorter, longer) = if left.len() <= right.len() {
        (left, right)
    } else {
        (right, left)
    };
    longer.starts_with(shorter)
}

fn patch_op_summary(op: &ResolvedPatchOp) -> Value {
    let mut summary = json!({
        "jsonPath": op.json_path, "valueType": json_type_name(&op.value),
        "existingType": op.existing_type,
    });
    if op.original.is_array() {
        summary["originalType"] = json!("array");
    } else {
        summary["original"] = op.original.clone();
    }
    summary["value"] = op.value.clone();
    summary
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitForSessionPatchRequest {
    /// Change ID returned by create_session_patch.
    pub change_id: String,
    /// Optional session watermark. Omit to consider captures since activation.
    pub after_watermark: Option<String>,
    /// Wait between 1000 and 30000 ms. Defaults to 15000.
    #[schemars(range(min = 1000, max = 30000))]
    pub timeout_ms: Option<u64>,
}

pub async fn extend_session_patch(
    state: &AppContext,
    request: ExtendSessionPatchParams,
    caller: ControlCaller<'_>,
) -> ToolResult {
    session_rewrite_control(state, ControlOperation::ExtendSessionPatch(request), caller).await
}

pub async fn wait_for_session_patch(
    state: &AppContext,
    request: WaitForSessionPatchRequest,
    caller: ControlCaller<'_>,
) -> ToolResult {
    let timeout_ms = request.timeout_ms.unwrap_or(15_000);
    if request.change_id.is_empty()
        || request.change_id.len() > 128
        || !request
            .change_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
        || !(1000..=30_000).contains(&timeout_ms)
    {
        return Err(ToolError::invalid("changeId or timeoutMs is invalid."));
    }
    if let Some(watermark) = request.after_watermark.as_deref() {
        parse_watermark(watermark)?;
    }
    let operation = ControlOperation::WaitForSessionPatch(WaitForSessionPatchParams {
        change_id: request.change_id.clone(),
        after_watermark: request.after_watermark,
        timeout_ms,
    });
    let config = state.config()?;
    if !config.permissions.read_sessions {
        return Err(ToolError::permission_denied(
            "Session reading is disabled. Enable readSessions in AIProxy Settings > Agent Access.",
        ));
    }
    ensure_permission(&config, &operation)?;
    require_session_details(state)?;
    session_rewrite_control(state, operation, caller).await
}

async fn session_rewrite_control(
    state: &AppContext,
    operation: ControlOperation,
    caller: ControlCaller<'_>,
) -> ToolResult {
    let config = state.config()?;
    ensure_permission(&config, &operation)?;
    ensure_audit(state)?;
    let wait = matches!(operation, ControlOperation::WaitForSessionPatch(_));
    let mut value = call_control(&state.paths, operation, false, caller).await?;
    let live = state.config()?;
    if wait {
        if !live.permissions.read_sessions {
            return Err(ToolError::permission_denied("Session reading is disabled."));
        }
        ensure_permissions(
            &live,
            &[
                ControlPermission::ReadBodies,
                ControlPermission::ManageAutomation,
            ],
        )?;
    }
    let redactor = Redactor::from_config(&live, &state.paths.data_dir)
        .map_err(|error| ToolError::new("INVALID_REDACTION_CONFIG", error))?;
    let mut records = Vec::new();
    redact_automation_fields(
        &mut value,
        "$",
        &redactor,
        &mut records,
        &[
            "sessionId",
            "changeId",
            "ruleId",
            "verificationId",
            "watermark",
        ],
    );
    let mut meta = ToolMeta::new(false, !records.is_empty(), None);
    if let Some(watermark) = value["watermark"].as_str() {
        meta = meta.with_watermark(watermark.to_owned());
    }
    Ok((value, meta))
}

async fn ensure_safe_query_scope(
    state: &AppContext,
    session_id: &str,
    keys: Option<&[String]>,
    redactor: &Redactor,
) -> Result<(), ToolError> {
    let session_id = session_id.to_owned();
    let session = state
        .with_db(move |conn| aiproxy_db::sessions::load_session_summary(conn, &session_id))
        .await?
        .ok_or_else(|| ToolError::new("SESSION_NOT_FOUND", "The source session is unavailable."))?;
    let url = Url::parse(&session.url)
        .map_err(|_| ToolError::invalid("The source session must have an HTTP or HTTPS URL."))?;
    for (key, value) in url.query_pairs() {
        let selected = keys
            .map(|names| names.iter().any(|name| name == &key))
            .unwrap_or(key == "_method");
        if selected && !redactor.redact_named_value(&key, &value).records.is_empty() {
            return Err(ToolError::permission_denied(
                "Sensitive query parameters cannot be used as rewrite match criteria.",
            ));
        }
    }
    Ok(())
}

fn find_key<'a>(
    body: &'a Value,
    target: &str,
    redactor: &Redactor,
    path: &mut Vec<JsonPathSegment>,
    matches: &mut Vec<(String, &'a Value)>,
) {
    match body {
        Value::Object(fields) => {
            for (key, value) in fields {
                if matches.len() > MAX_CANDIDATES {
                    return;
                }
                if redactor.is_sensitive_name(key) {
                    continue;
                }
                path.push(JsonPathSegment::Key(key.clone()));
                if key == target {
                    matches.push((render_json_path(path), value));
                }
                find_key(value, target, redactor, path, matches);
                path.pop();
            }
        }
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                if matches.len() > MAX_CANDIDATES {
                    return;
                }
                path.push(JsonPathSegment::Index(index));
                find_key(value, target, redactor, path, matches);
                path.pop();
            }
        }
        _ => {}
    }
}
