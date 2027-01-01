use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use aiproxy_agent_control::{
    resolve_map_local_path, resolve_rule_ttl_seconds, validate_response_body_fields,
    validate_response_header, validate_rule_id, validate_rule_methods, validate_rule_url_pattern,
};
pub use aiproxy_agent_control::{
    CreateHeadlessRuleRequest, HeadlessRuleAction, RemoveHeadlessRulesRequest,
};

use crate::context::AppContext;
use crate::headless_runtime::HeadlessRuleEntry;
use crate::protocol::{ToolError, ToolMeta};
use crate::tools::control::ToolResult;

pub const HEADLESS_CONTROL_TOOLS: &[&str] = &[
    "headless_start",
    "headless_stop",
    "headless_list_rules",
    "headless_create_rule",
    "headless_remove_rule",
];

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HeadlessStartRequest {
    /// Exact DNS hostnames or IP addresses to decrypt. Repeat none to tunnel HTTPS.
    #[serde(default)]
    pub intercept_hosts: Vec<String>,
    /// Loopback port. Omit or use 0 to let the OS choose an available port.
    pub port: Option<u16>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HeadlessStopRequest {}

pub fn control_allowed(state: &AppContext) -> bool {
    state.is_headless()
        && state
            .config()
            .is_ok_and(|config| config.enabled && config.permissions.control_capture)
}

fn ensure_control(state: &AppContext) -> Result<(), ToolError> {
    if !state.is_headless() {
        return Err(ToolError::new(
            "FEATURE_NOT_AVAILABLE",
            "Headless lifecycle tools are only available with an independent capture directory.",
        ));
    }
    let config = state.config()?;
    if !config.enabled {
        return Err(ToolError::permission_denied(
            "Agent Access is disabled for this capture directory.",
        ));
    }
    if !config.permissions.control_capture {
        return Err(ToolError::permission_denied(
            "Control capture is not enabled for this capture directory.",
        ));
    }
    Ok(())
}

pub fn rules_allowed(state: &AppContext) -> bool {
    state.is_headless()
        && state
            .config()
            .is_ok_and(|config| config.enabled && config.permissions.manage_rules)
}

pub fn tool_allowed(state: &AppContext, name: &str) -> bool {
    match name {
        "headless_start" | "headless_stop" => control_allowed(state),
        "headless_list_rules" | "headless_create_rule" | "headless_remove_rule" => {
            rules_allowed(state)
        }
        _ => false,
    }
}

fn ensure_rules(state: &AppContext) -> Result<(), ToolError> {
    if !state.is_headless() {
        return Err(ToolError::invalid(
            "Rule tools require an independent capture directory.",
        ));
    }
    if !rules_allowed(state) {
        return Err(ToolError::permission_denied(
            "manageRules is not enabled for this independent capture directory.",
        ));
    }
    Ok(())
}

pub async fn start(state: &AppContext, request: HeadlessStartRequest) -> ToolResult {
    ensure_control(state)?;
    if request.intercept_hosts.len() > 64 {
        return Err(ToolError::invalid(
            "interceptHosts accepts at most 64 exact hosts.",
        ));
    }
    let mut hosts = Vec::new();
    for host in request.intercept_hosts {
        if !valid_host(&host) {
            return Err(ToolError::invalid(
                "interceptHosts entries must be exact hostnames or IP addresses without a scheme, port or path.",
            ));
        }
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    let info = state
        .headless_control
        .start(&state.paths.data_dir, hosts, request.port.unwrap_or(0))
        .await?;
    Ok((json!(info), ToolMeta::new(false, false, None)))
}

pub async fn stop(state: &AppContext) -> ToolResult {
    ensure_control(state)?;
    let stopped = state.headless_control.stop().await?;
    Ok((
        json!({ "stopped": stopped.is_some(), "run": stopped }),
        ToolMeta::new(false, false, None),
    ))
}

pub async fn list_rules(state: &AppContext) -> ToolResult {
    ensure_rules(state)?;
    let rules = state.headless_control.list_rules().await?;
    Ok((json!({ "rules": rules }), ToolMeta::new(false, false, None)))
}

pub async fn create_rule(state: &AppContext, request: CreateHeadlessRuleRequest) -> ToolResult {
    ensure_rules(state)?;
    let entry = build_rule(request)?;
    let (rule, count) = state.headless_control.create_rule(entry).await?;
    Ok((
        json!({"rule": rule, "ruleCount": count}),
        ToolMeta::new(false, false, None),
    ))
}

fn build_rule(request: CreateHeadlessRuleRequest) -> Result<HeadlessRuleEntry, ToolError> {
    let id = request
        .id
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    validate_rule_id(&id).map_err(ToolError::invalid)?;
    validate_rule_url_pattern(&request.url_pattern).map_err(ToolError::invalid)?;
    validate_rule_methods(
        &request.methods,
        matches!(&request.action, HeadlessRuleAction::MapLocal { .. }),
    )
    .map_err(ToolError::invalid)?;
    let ttl = resolve_rule_ttl_seconds(request.ttl_seconds).map_err(ToolError::invalid)?;
    let expires_at = (chrono::Utc::now() + chrono::Duration::seconds(ttl as i64)).to_rfc3339();
    let name = request.name.unwrap_or_else(|| id.clone());
    let mut entry = HeadlessRuleEntry {
        id: id.clone(),
        kind: "rewrite".into(),
        // The pattern is pinned to this exact host; runtime host checks include
        // ports, while URL patterns retain the user-selected port.
        host_lock: None,
        expires_at,
        rule: serde_json::Value::Null,
    };
    let payload = match request.action {
        HeadlessRuleAction::SetResponseHeader { name, value } => {
            validate_response_header(&name, Some(&value)).map_err(ToolError::invalid)?;
            json!({"rewriteType":"header","payload":{"headerName":name,"operation":"set","target":"response","value":value}})
        }
        HeadlessRuleAction::RemoveResponseHeader { name } => {
            validate_response_header(&name, None).map_err(ToolError::invalid)?;
            json!({"rewriteType":"header","payload":{"headerName":name,"operation":"remove","target":"response"}})
        }
        HeadlessRuleAction::ReplaceResponseBody { content_type, body } => {
            validate_response_body_fields(&content_type, &body).map_err(ToolError::invalid)?;
            json!({"rewriteType":"body","payload":{"contentType":content_type,"mode":"replace","target":"response","text":body}})
        }
        HeadlessRuleAction::MapLocal { path } => {
            let path = resolve_map_local_path(&path).map_err(ToolError::invalid)?;
            entry.kind = "map".into();
            entry.rule = json!({
                "id": id, "enabled": true, "mode": "local", "name": name,
                "note": "Temporary headless Agent rule", "preservePath": false,
                "preserveQuery": false, "priority": 100, "sourcePattern": request.url_pattern,
                "targetValue": path, "matchType": "wildcard", "workspaceId": "default"
            });
            return Ok(entry);
        }
    };
    let rewrite_type = payload
        .get("rewriteType")
        .and_then(|value| value.as_str())
        .unwrap_or("header")
        .to_string();
    entry.rule = json!({
        "id": id, "enabled": true, "name": name, "note": "Temporary headless Agent rule",
        "priority": 100, "workspaceId": "default", "rewriteType": rewrite_type,
        "payload": null, "actions": [payload],
        "match": {"methods": request.methods, "stage": "response", "urlPattern": request.url_pattern, "matchType": "wildcard"}
    });
    Ok(entry)
}

pub async fn remove_rules(state: &AppContext, request: RemoveHeadlessRulesRequest) -> ToolResult {
    ensure_rules(state)?;
    if request.ids.is_empty() || request.ids.len() > 20 {
        return Err(ToolError::invalid("ids must contain 1-20 rule ids."));
    }
    let (removed, count) = state.headless_control.remove_rules(&request.ids).await?;
    Ok((
        json!({"removed": removed, "ruleCount": count}),
        ToolMeta::new(false, false, None),
    ))
}

fn valid_host(value: &str) -> bool {
    let literal = value
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(value);
    if literal.parse::<std::net::IpAddr>().is_ok() || value.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    let host = value.strip_suffix('.').unwrap_or(value);
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::{build_rule, valid_host, CreateHeadlessRuleRequest};
    use serde_json::json;

    fn build_from(
        request: serde_json::Value,
    ) -> Result<super::HeadlessRuleEntry, crate::protocol::ToolError> {
        build_rule(serde_json::from_value::<CreateHeadlessRuleRequest>(request).unwrap())
    }

    #[test]
    fn map_local_rejects_methods_before_resolving_the_file() {
        let request = serde_json::from_value(json!({
            "urlPattern": "https://example.test/data",
            "methods": ["GET"],
            "action": {"type": "mapLocal", "path": ""}
        }))
        .unwrap();

        let error = build_rule(request).unwrap_err();

        assert_eq!(error.code, "INVALID_ARGUMENT");
        assert!(error
            .message
            .contains("mapLocal does not support method filtering"));
    }

    #[test]
    fn map_local_accepts_omitted_or_empty_methods() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let omitted = json!({
            "urlPattern": "https://example.test/data",
            "action": {"type": "mapLocal", "path": file.path()}
        });
        let mut empty = omitted.clone();
        empty["methods"] = json!([]);
        for request in [omitted, empty] {
            let entry = build_rule(serde_json::from_value(request).unwrap()).unwrap();

            assert_eq!(entry.kind, "map");
            assert_eq!(entry.rule["mode"], "local");
        }
    }

    #[test]
    fn response_rewrites_keep_their_method_filter() {
        let request = serde_json::from_value(json!({
            "urlPattern": "https://example.test/data",
            "methods": ["GET", "HEAD"],
            "action": {"type": "removeResponseHeader", "name": "X-Test"}
        }))
        .unwrap();

        let entry = build_rule(request).unwrap();

        assert_eq!(entry.rule["match"]["methods"], json!(["GET", "HEAD"]));
    }

    #[test]
    fn hosts_are_exact_names_or_ip_addresses() {
        assert!(valid_host("api.example.test"));
        assert!(valid_host("API.EXAMPLE.TEST."));
        assert!(valid_host("127.0.0.1"));
        assert!(valid_host("[::1]"));
        assert!(!valid_host("*.example.test"));
        assert!(!valid_host("https://api.example.test"));
        assert!(!valid_host("api.example.test:443"));
        assert!(!valid_host("api.example.test/path"));
        assert!(!valid_host(""));
    }

    #[test]
    fn ttl_boundaries_are_enforced() {
        for ttl in [0, 3601] {
            let error = build_from(json!({
                "urlPattern": "https://example.test/data",
                "ttlSeconds": ttl,
                "action": {"type": "removeResponseHeader", "name": "X-Test"}
            }))
            .unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT");
            assert!(error
                .message
                .contains("ttlSeconds must be between 1 and 3600"));
        }
        for ttl in [1, 3600] {
            let entry = build_from(json!({
                "urlPattern": "https://example.test/data",
                "ttlSeconds": ttl,
                "action": {"type": "removeResponseHeader", "name": "X-Test"}
            }))
            .unwrap();
            chrono::DateTime::parse_from_rfc3339(&entry.expires_at).unwrap();
        }
    }

    #[test]
    fn rule_id_and_url_pattern_validation_rejects_unsafe_inputs() {
        for id in ["", "has space", "slash/id", &"a".repeat(129)] {
            let error = build_from(json!({
                "id": id,
                "urlPattern": "https://example.test/data",
                "action": {"type": "removeResponseHeader", "name": "X-Test"}
            }))
            .unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT");
            assert!(error.message.contains("id must use 1-128"));
        }
        let accepted = build_from(json!({
            "id": format!("id_{}", "a".repeat(125)),
            "urlPattern": "https://example.test/data",
            "action": {"type": "removeResponseHeader", "name": "X-Test"}
        }))
        .unwrap();
        assert_eq!(accepted.id.len(), 128);

        for pattern in [
            "/relative",
            "ftp://example.test/data",
            "https://*.example.test/data",
            "https://user:pass@example.test/data",
        ] {
            let error = build_from(json!({
                "urlPattern": pattern,
                "action": {"type": "removeResponseHeader", "name": "X-Test"}
            }))
            .unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT", "{pattern}");
        }
        let accepted = build_from(json!({
            "urlPattern": "http://127.0.0.1:8080/data",
            "action": {"type": "removeResponseHeader", "name": "X-Test"}
        }))
        .unwrap();
        assert_eq!(accepted.kind, "rewrite");
    }

    #[test]
    fn methods_must_be_uppercase_allowlisted_names() {
        for method in ["get", "TRACE", "CONNECT"] {
            let error = build_from(json!({
                "urlPattern": "https://example.test/data",
                "methods": [method],
                "action": {"type": "removeResponseHeader", "name": "X-Test"}
            }))
            .unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT");
            assert!(error.message.contains("uppercase HTTP method names"));
        }
        let accepted = build_from(json!({
            "urlPattern": "https://example.test/data",
            "methods": ["GET", "POST", "PATCH", "DELETE"],
            "action": {"type": "removeResponseHeader", "name": "X-Test"}
        }))
        .unwrap();
        assert_eq!(
            accepted.rule["match"]["methods"].as_array().unwrap().len(),
            4
        );
    }

    #[test]
    fn response_header_name_and_value_limits_reject_injection() {
        let invalid_names = [
            "Host".to_string(),
            ":pseudo".to_string(),
            "bad name".to_string(),
            "bad:name".to_string(),
            "x".repeat(129),
        ];
        for name in invalid_names {
            let error = build_from(json!({
                "urlPattern": "https://example.test/data",
                "action": {"type": "setResponseHeader", "name": name, "value": "ok"}
            }))
            .unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT");
            assert!(error.message.contains("Header name is invalid or reserved"));
        }
        for value in ["line\r\nInjected: 1".to_string(), "v".repeat(8193)] {
            let error = build_from(json!({
                "urlPattern": "https://example.test/data",
                "action": {"type": "setResponseHeader", "name": "X-Test", "value": value}
            }))
            .unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT");
            assert!(error.message.contains("Header value is invalid"));
        }
        let accepted = build_from(json!({
            "urlPattern": "https://example.test/data",
            "action": {"type": "setResponseHeader", "name": "X-Order", "value": "v".repeat(8192)}
        }))
        .unwrap();
        assert_eq!(accepted.kind, "rewrite");
    }

    #[test]
    fn response_body_limits_and_content_type_are_enforced() {
        for content_type in ["", "text/plain\r\nX: 1", &"t".repeat(257)] {
            let error = build_from(json!({
                "urlPattern": "https://example.test/data",
                "action": {
                    "type": "replaceResponseBody",
                    "contentType": content_type,
                    "body": "ok"
                }
            }))
            .unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT");
            assert!(error.message.contains("contentType is invalid"));
        }
        let allowed = "a".repeat(256 * 1024);
        build_from(json!({
            "urlPattern": "https://example.test/data",
            "action": {
                "type": "replaceResponseBody",
                "contentType": "text/plain",
                "body": allowed
            }
        }))
        .unwrap();
        let error = build_from(json!({
            "urlPattern": "https://example.test/data",
            "action": {
                "type": "replaceResponseBody",
                "contentType": "text/plain",
                "body": "a".repeat(256 * 1024 + 1)
            }
        }))
        .unwrap_err();
        assert_eq!(error.code, "INVALID_ARGUMENT");
        assert!(error.message.contains("body exceeds 256 KiB"));
    }

    #[test]
    fn map_local_requires_an_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        for path in [
            directory.path().join("missing.bin"),
            directory.path().to_path_buf(),
        ] {
            let error = build_from(json!({
                "urlPattern": "https://example.test/data",
                "action": {"type": "mapLocal", "path": path}
            }))
            .unwrap_err();
            assert_eq!(error.code, "INVALID_ARGUMENT");
            assert!(error.message.contains("mapLocal path must identify"));
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        let entry = build_from(json!({
            "urlPattern": "https://example.test/data",
            "action": {"type": "mapLocal", "path": file.path()}
        }))
        .unwrap();
        assert_eq!(entry.kind, "map");
        assert_eq!(entry.rule["mode"], "local");
    }
}
