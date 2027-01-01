//! Shared model and constraints for Headless Agent rules.
//!
//! The MCP creation boundary and the capture CLI snapshot boundary intentionally
//! validate different inputs, but both use the same DTOs, limits and field
//! validators. The published file/ACK protocol stays unchanged.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

pub const RULES_FILE: &str = "headless-agent-rules.json";
pub const RULES_APPLIED_FILE: &str = "headless-agent-rules-applied.json";

pub const HEADLESS_MAX_RULES: usize = 1024;
pub const HEADLESS_MAX_RULE_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const HEADLESS_MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;

const HEADLESS_HEADER_NAME_BYTES: usize = 128;
const HEADLESS_HEADER_VALUE_BYTES: usize = 8192;
const HEADLESS_CONTENT_TYPE_BYTES: usize = 256;
const HEADLESS_BODY_BYTES: usize = 256 * 1024;
const HEADLESS_ALLOWED_METHODS: &[&str] =
    &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadlessRuleEntry {
    pub id: String,
    pub kind: String,
    pub host_lock: Option<String>,
    pub expires_at: String,
    pub rule: Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadlessRuleSnapshot {
    pub run_id: String,
    pub generation: u64,
    pub rules: Vec<HeadlessRuleEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadlessRuleAck {
    pub run_id: String,
    pub generation: u64,
    pub ok: bool,
    pub error: Option<String>,
}

impl HeadlessRuleAck {
    pub fn write_to(&self, data_dir: &Path) -> io::Result<()> {
        write_rules_json(data_dir, RULES_APPLIED_FILE, self)
    }
}

/// Atomically replace a headless rules/ACK JSON file with a trailing newline.
pub fn write_rules_json(data_dir: &Path, name: &str, value: &impl Serialize) -> io::Result<()> {
    let mut temporary = tempfile::NamedTempFile::new_in(data_dir)?;
    serde_json::to_writer(&mut temporary, value)?;
    temporary.write_all(b"\n")?;
    temporary.persist(data_dir.join(name))?;
    Ok(())
}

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

pub fn validate_rule_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("id must use 1-128 ASCII letters, digits, '-' or '_'.".into());
    }
    Ok(())
}

pub fn validate_rule_url_pattern(url_pattern: &str) -> Result<(), String> {
    let parsed = Url::parse(url_pattern)
        .map_err(|_| "urlPattern must be an absolute http(s) URL pattern.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || parsed.host_str().is_some_and(|host| host.contains('*'))
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("urlPattern must contain an exact host and no credentials.".into());
    }
    Ok(())
}

pub fn validate_rule_methods(methods: &[String], map_local: bool) -> Result<(), String> {
    if map_local && !methods.is_empty() {
        return Err(
            "mapLocal does not support method filtering. Omit methods or use an empty array."
                .into(),
        );
    }
    if methods
        .iter()
        .any(|method| !HEADLESS_ALLOWED_METHODS.contains(&method.as_str()))
    {
        return Err("methods must use uppercase HTTP method names.".into());
    }
    Ok(())
}

pub fn resolve_rule_ttl_seconds(ttl: Option<u64>) -> Result<u64, String> {
    let ttl = ttl.unwrap_or(600);
    if !(1..=3600).contains(&ttl) {
        return Err("ttlSeconds must be between 1 and 3600.".into());
    }
    Ok(ttl)
}

pub fn validate_response_header(name: &str, value: Option<&str>) -> Result<(), String> {
    if name.is_empty()
        || name.len() > HEADLESS_HEADER_NAME_BYTES
        || name.eq_ignore_ascii_case("host")
        || name.starts_with(':')
        || name
            .bytes()
            .any(|byte| byte <= b' ' || byte >= 0x7f || byte == b':')
    {
        return Err("Header name is invalid or reserved.".into());
    }
    if value.is_some_and(|value| {
        value.len() > HEADLESS_HEADER_VALUE_BYTES || value.contains('\r') || value.contains('\n')
    }) {
        return Err("Header value is invalid.".into());
    }
    Ok(())
}

pub fn validate_response_body_fields(content_type: &str, body: &str) -> Result<(), String> {
    if content_type.is_empty()
        || content_type.len() > HEADLESS_CONTENT_TYPE_BYTES
        || content_type.contains('\r')
        || content_type.contains('\n')
    {
        return Err("contentType is invalid.".into());
    }
    if body.len() > HEADLESS_BODY_BYTES {
        return Err("body exceeds 256 KiB.".into());
    }
    Ok(())
}

pub fn resolve_map_local_path(path: &str) -> Result<PathBuf, String> {
    let path = fs::canonicalize(path)
        .map_err(|_| "mapLocal path must identify an existing file.".to_string())?;
    if !path.is_file() {
        return Err("mapLocal path must identify a file.".into());
    }
    Ok(path)
}

/// Enforce the bounds shared by MCP publishing and CLI snapshot consumption.
pub fn validate_headless_snapshot_limits(snapshot: &HeadlessRuleSnapshot) -> Result<(), String> {
    if snapshot.rules.len() > HEADLESS_MAX_RULES {
        return Err("headless rule snapshot exceeds maximum rule count".into());
    }
    for entry in &snapshot.rules {
        let rule_json = serde_json::to_vec(&entry.rule)
            .map_err(|error| format!("invalid agent rule JSON: {error}"))?;
        if rule_json.len() > HEADLESS_MAX_RULE_JSON_BYTES {
            return Err("agent rule JSON exceeds size limit".into());
        }
    }
    let serialized = serde_json::to_vec(snapshot)
        .map_err(|error| format!("invalid headless rule snapshot: {error}"))?;
    if serialized.len() > HEADLESS_MAX_SNAPSHOT_BYTES {
        return Err("headless rule snapshot exceeds size limit".into());
    }
    Ok(())
}

/// Validate one published entry metadata envelope. Returns `None` for a
/// naturally expired entry (which is ignored, not an error), or the expiry for
/// an active entry.
pub fn validate_published_rule_entry(
    entry: &HeadlessRuleEntry,
    now: DateTime<Utc>,
) -> Result<Option<DateTime<Utc>>, String> {
    let expires_at = DateTime::parse_from_rfc3339(&entry.expires_at)
        .map_err(|error| format!("invalid rule expiry: {error}"))?
        .with_timezone(&Utc);
    if expires_at <= now {
        return Ok(None);
    }
    if entry.rule.get("id").and_then(Value::as_str) != Some(entry.id.as_str()) {
        return Err("agent rule id mismatch".into());
    }
    let rule_json = serde_json::to_vec(&entry.rule)
        .map_err(|error| format!("invalid agent rule JSON: {error}"))?;
    if rule_json.len() > HEADLESS_MAX_RULE_JSON_BYTES {
        return Err("agent rule JSON exceeds size limit".into());
    }
    match entry.kind.as_str() {
        "rewrite" => {
            validate_headless_rewrite_rule(&entry.rule)?;
            validate_host_lock(entry, "rewrite")?;
        }
        "map" => {
            if entry.rule.get("mode").and_then(Value::as_str) != Some("local") {
                return Err("headless map rules must use local mode".into());
            }
            validate_host_lock(entry, "map")?;
        }
        _ => return Err("unknown agent rule kind".into()),
    }
    Ok(Some(expires_at))
}

fn validate_headless_rewrite_rule(rule: &Value) -> Result<(), String> {
    let stage = rule
        .get("match")
        .and_then(|value| value.get("stage"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if stage != "response" {
        return Err("headless rewrite rules must target the response stage".into());
    }
    let mut actions = Vec::new();
    if let Some(array) = rule
        .get("actions")
        .and_then(Value::as_array)
        .filter(|actions| !actions.is_empty())
    {
        for action in array {
            let rewrite_type = action
                .get("rewriteType")
                .and_then(Value::as_str)
                .ok_or_else(|| "headless rewrite action is missing rewriteType".to_string())?;
            let payload = action
                .get("payload")
                .ok_or_else(|| "headless rewrite action is missing payload".to_string())?;
            actions.push((rewrite_type, payload));
        }
    } else {
        let rewrite_type = rule
            .get("rewriteType")
            .and_then(Value::as_str)
            .ok_or_else(|| "invalid rewrite rule: missing rewriteType".to_string())?;
        let payload = rule
            .get("payload")
            .ok_or_else(|| "invalid rewrite rule: missing payload".to_string())?;
        actions.push((rewrite_type, payload));
    }
    for (rewrite_type, payload) in actions {
        if payload.get("target").and_then(Value::as_str) != Some("response") {
            return Err("headless rewrite actions must target the response".into());
        }
        match rewrite_type {
            "header" => {
                let name = payload
                    .get("headerName")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "headless header action is missing headerName".to_string())?;
                match payload.get("operation").and_then(Value::as_str) {
                    Some("set") => {
                        let value = payload
                            .get("value")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        validate_response_header(name, Some(value))?;
                    }
                    Some("remove") => validate_response_header(name, None)?,
                    _ => {
                        return Err(
                            "headless header action must set or remove a response header".into(),
                        );
                    }
                }
            }
            "body" => {
                let content_type = payload
                    .get("contentType")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "headless body action is missing contentType".to_string())?;
                if payload
                    .get("mode")
                    .and_then(Value::as_str)
                    .is_some_and(|mode| mode != "replace")
                {
                    return Err("headless body action must replace the response body".into());
                }
                let text = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                validate_response_body_fields(content_type, text)?;
            }
            other => return Err(format!("unsupported headless rewrite type: {other}")),
        }
    }
    Ok(())
}

fn validate_host_lock(entry: &HeadlessRuleEntry, kind: &str) -> Result<(), String> {
    let Some(lock) = entry.host_lock.as_deref() else {
        return Ok(());
    };
    if lock.is_empty()
        || lock.contains('*')
        || lock.contains('/')
        || lock.chars().any(char::is_whitespace)
    {
        return Err("agent rule hostLock is invalid".into());
    }
    let pattern = match kind {
        "rewrite" => entry
            .rule
            .get("match")
            .and_then(|value| value.get("urlPattern"))
            .and_then(Value::as_str),
        _ => entry.rule.get("sourcePattern").and_then(Value::as_str),
    }
    .ok_or_else(|| "agent rule hostLock cannot be checked without a URL pattern".to_string())?;
    let host = Url::parse(pattern)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .ok_or_else(|| "agent rule hostLock cannot be checked without an exact host".to_string())?;
    if !host.eq_ignore_ascii_case(lock) {
        return Err("agent rule hostLock does not match the rule host".into());
    }
    Ok(())
}
