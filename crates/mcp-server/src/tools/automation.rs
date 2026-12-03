use aiproxy_agent_control::{
    ApplyAutomationPlanParams, ClearAgentAutomationParams, ControlOperation, ControlPermission,
    GetAutomationChangeParams, GetAutomationResourceParams, ListAutomationResourcesParams,
    RollbackAutomationChangeParams, ValidateAutomationPlanParams, VerifyAutomationChangeParams,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::context::AppContext;
use crate::control_client::{call_control, ControlCaller};
use crate::protocol::{ToolError, ToolMeta};
use crate::redaction::Redactor;
use crate::tools::control::{ensure_audit, ensure_permission, ensure_permissions, ToolResult};

pub async fn list_automation_resources(
    state: &AppContext,
    params: ListAutomationResourcesParams,
    caller: ControlCaller<'_>,
) -> ToolResult {
    run_control(
        state,
        ControlOperation::ListAutomationResources(params),
        caller,
        false,
    )
    .await
}

pub async fn get_automation_resource(
    state: &AppContext,
    params: GetAutomationResourceParams,
    caller: ControlCaller<'_>,
) -> ToolResult {
    run_control(
        state,
        ControlOperation::GetAutomationResource(params),
        caller,
        false,
    )
    .await
}

pub async fn validate_automation_plan(
    state: &AppContext,
    params: ValidateAutomationPlanParams,
    caller: ControlCaller<'_>,
) -> ToolResult {
    let plan = params.plan.clone();
    let (mut value, meta) = run_control(
        state,
        ControlOperation::ValidateAutomationPlan(params),
        caller,
        false,
    )
    .await?;
    // Hashes are desktop IPC preconditions. MCP callers only need the handle.
    let result = value.as_object_mut().ok_or_else(|| {
        ToolError::new(
            "INTERNAL_ERROR",
            "Desktop plan validation returned an invalid result.",
        )
    })?;
    let plan_hash = result.remove("planHash");
    let scope_hash = result.remove("scopeHash");
    if value.get("canApply").and_then(Value::as_bool) == Some(true) {
        if let (Some(Value::String(plan_hash)), Some(Value::String(scope_hash))) =
            (plan_hash, scope_hash)
        {
            let (plan_id, expires_at) =
                state
                    .plan_handles
                    .insert(plan, plan_hash, scope_hash, caller.name, caller.version);
            value["planId"] = json!(plan_id);
            value["expiresAt"] = json!(expires_at);
        } else {
            return Err(ToolError::new(
                "INTERNAL_ERROR",
                "Desktop plan validation returned incomplete apply preconditions.",
            ));
        }
    }
    Ok((value, meta))
}

/// v4.0 `apply_automation_plan` input: only the handle returned by
/// `validate_automation_plan`. The complete plan and both hashes stay in the
/// validation sidecar cache.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyAutomationPlanRequest {
    /// Opaque handle returned by validate_automation_plan.
    pub plan_id: String,
}

impl ApplyAutomationPlanRequest {
    fn resolve(
        self,
        handles: &crate::plan_handles::PlanHandleCache,
        caller: ControlCaller<'_>,
    ) -> Result<ApplyAutomationPlanParams, ToolError> {
        if self.plan_id.is_empty()
            || self.plan_id.len() > 64
            || !self
                .plan_id
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err(ToolError::invalid("planId is not a valid handle."));
        }
        let resolved = handles.resolve(&self.plan_id, caller.name, caller.version)?;
        Ok(ApplyAutomationPlanParams {
            plan: resolved.plan,
            expected_plan_hash: resolved.plan_hash,
            expected_scope_hash: resolved.scope_hash,
        })
    }
}

pub async fn apply_automation_plan(
    state: &AppContext,
    request: ApplyAutomationPlanRequest,
    caller: ControlCaller<'_>,
) -> ToolResult {
    // Permission is checked before the handle so a disabled permission reports
    // CONTROL_PERMISSION_DENIED rather than leaking handle state.
    let config = state.config()?;
    ensure_permissions(&config, &[ControlPermission::ManageAutomation])?;
    let params = request.resolve(&state.plan_handles, caller)?;
    run_control(
        state,
        ControlOperation::ApplyAutomationPlan(params),
        caller,
        true,
    )
    .await
}

pub async fn verify_automation_change(
    state: &AppContext,
    params: VerifyAutomationChangeParams,
    caller: ControlCaller<'_>,
) -> ToolResult {
    // A proxy verification is a controlled request even though the control
    // operation itself is classified as read-only for retry semantics.
    let is_write = params.mode == "proxy";
    run_control(
        state,
        ControlOperation::VerifyAutomationChange(params),
        caller,
        is_write,
    )
    .await
}

pub async fn get_automation_change(
    state: &AppContext,
    params: GetAutomationChangeParams,
    caller: ControlCaller<'_>,
) -> ToolResult {
    if params.include_body_values && !state.config()?.permissions.read_sessions {
        return Err(ToolError::permission_denied("Session reading is disabled."));
    }
    run_control(
        state,
        ControlOperation::GetAutomationChange(params),
        caller,
        false,
    )
    .await
}

pub async fn rollback_automation_change(
    state: &AppContext,
    params: RollbackAutomationChangeParams,
    caller: ControlCaller<'_>,
) -> ToolResult {
    run_control(
        state,
        ControlOperation::RollbackAutomationChange(params),
        caller,
        true,
    )
    .await
}

pub async fn clear_agent_automation(
    state: &AppContext,
    params: ClearAgentAutomationParams,
    caller: ControlCaller<'_>,
) -> ToolResult {
    run_control(
        state,
        ControlOperation::ClearAgentAutomation(params),
        caller,
        true,
    )
    .await
}

async fn run_control(
    state: &AppContext,
    operation: ControlOperation,
    caller: ControlCaller<'_>,
    requires_audit: bool,
) -> ToolResult {
    let config = state.config()?;
    ensure_permission(&config, &operation)?;
    if requires_audit {
        ensure_audit(state)?;
    }
    // Validation hashes must reach the handle cache exactly as the desktop
    // issued them, even when the user has a custom field redaction policy.
    let reference_fields: &[&str] = match &operation {
        ControlOperation::ValidateAutomationPlan(_) => &["planHash", "scopeHash", "changeId"],
        _ => &["changeId"],
    };
    let value = call_control(&state.paths, operation, true, caller).await?;
    let redactor = Redactor::from_config(&state.config()?, &state.paths.data_dir)
        .map_err(|error| ToolError::new("INVALID_REDACTION_CONFIG", error))?;
    let mut records = Vec::new();
    let mut value = value;
    redact_automation_fields(&mut value, "$", &redactor, &mut records, reference_fields);
    Ok((value, ToolMeta::new(false, !records.is_empty(), None)))
}

pub fn action_summary(operation: &ControlOperation) -> String {
    operation.action_summary()
}

#[allow(dead_code)]
fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::new("INVALID_ARGUMENT", message)
}

pub(super) fn redact_automation_value(
    value: &mut serde_json::Value,
    path: &str,
    redactor: &Redactor,
    records: &mut Vec<crate::redaction::RedactionRecord>,
) {
    redact_automation_fields(value, path, redactor, records, &[]);
}

/// The named fields belong to the desktop result, not to the captured payload.
/// Nested objects always pass through the standard field and value redactor.
pub(super) fn redact_automation_fields(
    value: &mut serde_json::Value,
    path: &str,
    redactor: &Redactor,
    records: &mut Vec<crate::redaction::RedactionRecord>,
    reference_fields: &[&str],
) {
    match value {
        serde_json::Value::String(text) => {
            let redacted = redactor.redact_text(text);
            *text = redacted.value;
            records.extend(redacted.records);
        }
        serde_json::Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                redact_automation_value(item, &format!("{path}[{index}]"), redactor, records);
            }
        }
        serde_json::Value::Object(object) => {
            let named_value = ["headerName", "paramName", "name"]
                .iter()
                .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
                .map(str::to_string);
            if let (Some(name), Some(serde_json::Value::String(value))) =
                (named_value.as_deref(), object.get_mut("value"))
            {
                let redacted = redactor.redact_named_value(name, value);
                *value = redacted.value;
                records.extend(redacted.records);
            }
            if let Some(field_name) = assertion_sensitive_field_name(object, redactor) {
                for key in ["actual", "expected"] {
                    if let Some(item) = object.get_mut(key) {
                        redactor.redact_json_field(
                            &field_name,
                            item,
                            &format!("{path}.{key}"),
                            records,
                        );
                    }
                }
                if object.contains_key("actual") {
                    let passed = object
                        .get("passed")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    if let Some(message) = object.get_mut("message") {
                        *message = serde_json::Value::String(if passed {
                            "assertion passed; actual value redacted".to_string()
                        } else {
                            "assertion failed; actual value redacted".to_string()
                        });
                    }
                }
            }
            for (key, item) in object.iter_mut() {
                if reference_fields.contains(&key.as_str()) {
                    continue;
                }
                let next = format!("{path}.{key}");
                if matches!(
                    key.as_str(),
                    "url"
                        | "finalUrl"
                        | "mappedUrl"
                        | "targetUrl"
                        | "originalUrl"
                        | "redirectTarget"
                        | "requestUrl"
                        | "responseUrl"
                        | "sourcePattern"
                        | "targetValue"
                        | "approvedPath"
                ) {
                    if let serde_json::Value::String(url) = item {
                        let redacted = redactor.redact_url(url);
                        if redacted != *url {
                            records.push(crate::redaction::RedactionRecord {
                                path: next.clone(),
                                rule: "url-query".to_string(),
                                action: "redact".to_string(),
                            });
                            *url = redacted;
                        }
                        continue;
                    }
                }
                if redactor.redact_json_field(key, item, &next, records) {
                    continue;
                }
                redact_automation_value(item, &next, redactor, records);
            }
        }
        _ => {}
    }
}

fn assertion_sensitive_field_name(
    object: &serde_json::Map<String, serde_json::Value>,
    redactor: &Redactor,
) -> Option<String> {
    let subject = object.get("subject").and_then(serde_json::Value::as_str)?;
    let path = object
        .get("path")
        .and_then(serde_json::Value::as_str)?
        .trim();
    if path.is_empty() {
        return None;
    }
    let field_name = match subject {
        "requestHeader" | "responseHeader" | "queryParam" => path,
        "responseBody" | "ruleTrace" => path
            .rsplit(['.', '[', ']'])
            .find(|segment| !segment.is_empty())?
            .trim_matches(['\'', '"']),
        _ => return None,
    };
    redactor
        .is_sensitive_name(field_name)
        .then(|| field_name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentAccessConfig;
    use aiproxy_agent_control::AutomationPlan;

    fn plan(key: &str) -> AutomationPlan {
        AutomationPlan {
            scope: "workspace".to_string(),
            workspace_id: Some("ws-1".to_string()),
            lifecycle: "ephemeral".to_string(),
            ttl_seconds: Some(600),
            idempotency_key: key.to_string(),
            ..AutomationPlan::default()
        }
    }

    #[test]
    fn apply_rejects_a_malformed_or_unknown_handle() {
        let cache = crate::plan_handles::PlanHandleCache::new();
        let caller = ControlCaller {
            name: "client",
            version: "1.0",
        };
        let error = ApplyAutomationPlanRequest {
            plan_id: "not-a-handle!".to_string(),
        }
        .resolve(&cache, caller)
        .unwrap_err();
        assert_eq!(error.code, "INVALID_ARGUMENT");

        let error = ApplyAutomationPlanRequest {
            plan_id: "ph_missing".to_string(),
        }
        .resolve(&cache, caller)
        .unwrap_err();
        assert_eq!(error.code, "PLAN_HANDLE_EXPIRED");
    }

    #[test]
    fn apply_only_accepts_a_plan_id_field() {
        assert!(
            serde_json::from_value::<ApplyAutomationPlanRequest>(serde_json::json!({
                "planId": "ph_example",
            }))
            .is_ok()
        );
        // The retired v3.4 shape and any extra field are rejected before any
        // control call, so a legacy apply writes nothing.
        for value in [
            serde_json::json!({
                "planId": "ph_example", "expectedPlanHash": "ph", "expectedScopeHash": "sh"
            }),
            serde_json::json!({
                "plan": {}, "expectedPlanHash": "ph", "expectedScopeHash": "sh"
            }),
            serde_json::json!({ "planId": "ph_example", "extra": true }),
        ] {
            assert!(serde_json::from_value::<ApplyAutomationPlanRequest>(value).is_err());
        }
    }

    #[test]
    fn apply_by_handle_recovers_the_original_plan_hashes_and_idempotency_key() {
        let cache = crate::plan_handles::PlanHandleCache::new();
        let caller = ControlCaller {
            name: "client",
            version: "1.0",
        };
        let (plan_id, _) = cache.insert(
            plan("key-000000000001"),
            "ph".to_string(),
            "sh".to_string(),
            caller.name,
            caller.version,
        );
        let params = ApplyAutomationPlanRequest { plan_id }
            .resolve(&cache, caller)
            .unwrap();
        assert_eq!(params.plan.idempotency_key, "key-000000000001");
        assert_eq!(params.expected_plan_hash, "ph");
        assert_eq!(params.expected_scope_hash, "sh");
    }

    #[test]
    fn patch_session_reference_survives_redaction_only_at_the_root() {
        let directory = tempfile::tempdir().unwrap();
        let redactor =
            Redactor::from_config(&AgentAccessConfig::default(), directory.path()).unwrap();
        let mut value =
            json!({"sessionId": "external-session", "body": {"sessionId": "external-session"}});
        let mut records = Vec::new();
        redact_automation_fields(&mut value, "$", &redactor, &mut records, &["sessionId"]);
        assert_eq!(value["sessionId"], "external-session");
        assert_ne!(value["body"]["sessionId"], "external-session");
        assert!(!records.is_empty());
    }

    #[test]
    fn automation_output_redacts_header_and_body_secrets() {
        let directory = tempfile::tempdir().unwrap();
        let redactor =
            Redactor::from_config(&AgentAccessConfig::default(), directory.path()).unwrap();
        let mut value = serde_json::json!({
            "headers": [
                { "name": "Authorization", "value": "Bearer secret-value" }
            ],
            "rewrite": {
                "actions": [{
                    "rewriteType": "header",
                    "payload": {
                        "headerName": "Authorization",
                        "value": "another-secret-value"
                    }
                }]
            },
            "jsonProperty": {
                "access_token": "json-property-secret"
            },
            "redirect": {
                "targetUrl": "https://api.example.com/callback?access_token=url-query-secret"
            },
            "assertions": [{
                "id": "authorization-header",
                "subject": "responseHeader",
                "path": "Authorization",
                "passed": false,
                "message": "expected equals Bearer assertion-secret, actual Bearer assertion-secret",
                "actual": "Bearer assertion-secret"
            }],
            "actual": {
                "body": "{\"access_token\":\"secret-value\"}"
            }
        });
        let mut records = Vec::new();
        redact_automation_value(&mut value, "$", &redactor, &mut records);
        let rendered = value.to_string();
        for secret in [
            "secret-value",
            "another-secret-value",
            "json-property-secret",
            "url-query-secret",
            "assertion-secret",
        ] {
            assert!(!rendered.contains(secret), "{secret} leaked: {rendered}");
        }
        assert!(!records.is_empty());
    }
}
