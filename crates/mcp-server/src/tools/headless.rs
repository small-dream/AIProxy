use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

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

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HeadlessRuleAction {
    SetResponseHeader { name: String, value: String },
    RemoveResponseHeader { name: String },
    ReplaceResponseBody { content_type: String, body: String },
    MapLocal { path: String },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CreateHeadlessRuleRequest {
    pub id: Option<String>,
    pub name: Option<String>,
    pub url_pattern: String,
    /// Uppercase HTTP methods for response rewrites. Omit or leave empty for mapLocal.
    #[serde(default)]
    pub methods: Vec<String>,
    pub ttl_seconds: Option<u64>,
    pub action: HeadlessRuleAction,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RemoveHeadlessRulesRequest {
    pub ids: Vec<String>,
}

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
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(ToolError::invalid(
            "id must use 1-128 ASCII letters, digits, '-' or '_'.",
        ));
    }
    let parsed = url::Url::parse(&request.url_pattern)
        .map_err(|_| ToolError::invalid("urlPattern must be an absolute http(s) URL pattern."))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || parsed.host_str().is_some_and(|host| host.contains('*'))
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(ToolError::invalid(
            "urlPattern must contain an exact host and no credentials.",
        ));
    }
    if !request.methods.is_empty() && matches!(&request.action, HeadlessRuleAction::MapLocal { .. })
    {
        return Err(ToolError::invalid(
            "mapLocal does not support method filtering. Omit methods or use an empty array.",
        ));
    }
    for method in &request.methods {
        if !matches!(
            method.as_str(),
            "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
        ) {
            return Err(ToolError::invalid(
                "methods must use uppercase HTTP method names.",
            ));
        }
    }
    let ttl = request.ttl_seconds.unwrap_or(600);
    if !(1..=3600).contains(&ttl) {
        return Err(ToolError::invalid("ttlSeconds must be between 1 and 3600."));
    }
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
            validate_header(&name, Some(&value))?;
            json!({"rewriteType":"header","payload":{"headerName":name,"operation":"set","target":"response","value":value}})
        }
        HeadlessRuleAction::RemoveResponseHeader { name } => {
            validate_header(&name, None)?;
            json!({"rewriteType":"header","payload":{"headerName":name,"operation":"remove","target":"response"}})
        }
        HeadlessRuleAction::ReplaceResponseBody { content_type, body } => {
            if content_type.is_empty()
                || content_type.len() > 256
                || content_type.contains('\r')
                || content_type.contains('\n')
            {
                return Err(ToolError::invalid("contentType is invalid."));
            }
            if body.len() > 256 * 1024 {
                return Err(ToolError::invalid("body exceeds 256 KiB."));
            }
            json!({"rewriteType":"body","payload":{"contentType":content_type,"mode":"replace","target":"response","text":body}})
        }
        HeadlessRuleAction::MapLocal { path } => {
            let path = std::fs::canonicalize(path)
                .map_err(|_| ToolError::invalid("mapLocal path must identify an existing file."))?;
            if !path.is_file() {
                return Err(ToolError::invalid("mapLocal path must identify a file."));
            }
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

fn validate_header(name: &str, value: Option<&str>) -> Result<(), ToolError> {
    if name.is_empty()
        || name.len() > 128
        || name.eq_ignore_ascii_case("host")
        || name.starts_with(':')
        || name
            .bytes()
            .any(|byte| byte <= b' ' || byte >= 0x7f || byte == b':')
    {
        return Err(ToolError::invalid("Header name is invalid or reserved."));
    }
    if value.is_some_and(|value| value.len() > 8192 || value.contains('\r') || value.contains('\n'))
    {
        return Err(ToolError::invalid("Header value is invalid."));
    }
    Ok(())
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
    use super::{build_rule, valid_host};
    use serde_json::json;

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
}
