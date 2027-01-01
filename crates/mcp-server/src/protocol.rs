use std::sync::Arc;

use aiproxy_db::DbError;
use chrono::Utc;
use rmcp::model::{CallToolResult, JsonObject};
use serde_json::{json, Value};

use crate::context::Freshness;

pub const MCP_TOOL_SCHEMA_VERSION: &str = "4.2";

/// Stable envelope shared by every AIProxy MCP tool. Tool-specific payloads
/// live under `data`; this schema only promises the top-level result shape.
pub fn envelope_output_schema() -> Arc<JsonObject> {
    let schema = json!({
        "type": "object",
        "properties": {
            "ok": { "type": "boolean" },
            "data": { "type": "object" },
            "meta": {
                "type": "object",
                "properties": {
                    "schemaVersion": { "const": MCP_TOOL_SCHEMA_VERSION },
                    "tookMs": { "type": "integer", "minimum": 0 }
                },
                "required": ["schemaVersion", "tookMs"]
            },
            "error": {
                "type": "object",
                "properties": {
                    "code": { "type": "string" },
                    "message": { "type": "string" },
                    "retryable": { "type": "boolean" },
                    "details": { "type": "object" }
                },
                "required": ["code", "message", "retryable"],
                "additionalProperties": true
            }
        },
        "required": ["ok", "meta"],
        "oneOf": [
            { "properties": { "ok": { "const": true } }, "required": ["data"], "not": { "required": ["error"] } },
            { "properties": { "ok": { "const": false } }, "required": ["error"], "not": { "required": ["data"] } }
        ],
        "additionalProperties": false
    });
    Arc::new(schema.as_object().cloned().unwrap_or_default())
}

#[derive(Debug, Clone, Default)]
pub struct ToolMeta {
    pub truncated: bool,
    pub truncated_reason: Option<String>,
    pub redacted: bool,
    pub next_cursor: Option<String>,
    pub audit_degraded: bool,
    pub(crate) audit_recorded_remotely: Option<bool>,
    pub latest_session_at: Option<String>,
    pub capture_status: Option<&'static str>,
    pub capture_updated_at: Option<String>,
    pub watermark: Option<String>,
}

impl ToolMeta {
    pub fn new(truncated: bool, redacted: bool, next_cursor: Option<String>) -> Self {
        Self {
            truncated,
            redacted,
            next_cursor,
            ..Self::default()
        }
    }

    pub fn with_truncated_reason(mut self, reason: impl Into<String>) -> Self {
        self.truncated = true;
        self.truncated_reason = Some(reason.into());
        self
    }

    pub fn with_audit_degraded(mut self, degraded: bool) -> Self {
        self.audit_degraded = degraded;
        self
    }

    pub fn with_freshness(mut self, freshness: Freshness) -> Self {
        self.latest_session_at = freshness.latest_session_at;
        self.capture_status = Some(freshness.capture_status);
        self.capture_updated_at = freshness.capture_updated_at;
        self
    }

    pub fn with_watermark(mut self, watermark: impl Into<String>) -> Self {
        self.watermark = Some(watermark.into());
        self
    }

    fn to_json(&self, started: std::time::Instant) -> Value {
        json!({
            "schemaVersion": MCP_TOOL_SCHEMA_VERSION,
            "dataFreshness": "persisted",
            "latestSessionAt": self.latest_session_at,
            "captureStatus": self.capture_status.unwrap_or("unknown"),
            "captureUpdatedAt": self.capture_updated_at,
            "truncated": self.truncated,
            "truncatedReason": self.truncated_reason,
            "redacted": self.redacted,
            "nextCursor": self.next_cursor,
            "watermark": self.watermark,
            "tookMs": started.elapsed().as_millis() as u64,
            "readAt": Utc::now().to_rfc3339(),
            "auditDegraded": self.audit_degraded,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ToolError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub details: Option<Value>,
    /// Internal only: the desktop control channel already wrote the action
    /// audit entry, so the sidecar must not duplicate it.
    pub audit_recorded_remotely: bool,
}

impl ToolError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
            details: None,
            audit_recorded_remotely: false,
        }
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn with_remote_audit(mut self) -> Self {
        self.audit_recorded_remotely = true;
        self
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("INVALID_ARGUMENT", message)
    }

    pub fn permission_denied(message: impl Into<String>) -> Self {
        Self::new("PERMISSION_DENIED", message)
    }

    pub fn disabled() -> Self {
        Self::new(
            "AGENT_ACCESS_DISABLED",
            "Agent Access is disabled. Enable it in AIProxy Settings > Agent Access.",
        )
    }
}

pub fn success_result(data: Value, meta: ToolMeta, started: std::time::Instant) -> CallToolResult {
    CallToolResult::structured(json!({
        "ok": true,
        "data": data,
        "meta": meta.to_json(started),
    }))
}

pub fn error_result(error: ToolError, started: std::time::Instant) -> CallToolResult {
    let mut error_json = json!({
        "code": error.code,
        "message": error.message,
        "retryable": error.retryable,
    });
    if let Some(details) = error.details {
        error_json["details"] = details;
    }
    CallToolResult::structured_error(json!({
        "ok": false,
        "error": error_json,
        "meta": { "schemaVersion": MCP_TOOL_SCHEMA_VERSION, "tookMs": started.elapsed().as_millis() as u64 },
    }))
}

pub fn map_db_error(error: DbError, body_context: bool) -> ToolError {
    match error {
        DbError::Connection(message) => {
            if message.contains("does not exist") {
                ToolError::new(
                    "AI_PROXY_NOT_INITIALIZED",
                    "No AIProxy database was found. Open AIProxy and capture some traffic first.",
                )
                .with_details(json!({ "context": message }))
            } else {
                ToolError::new("INTERNAL_ERROR", message)
            }
        }
        DbError::Validation(message) => {
            if message.to_lowercase().contains("cursor") {
                ToolError::new("CURSOR_INVALID", message)
            } else {
                ToolError::new("INVALID_ARGUMENT", message)
            }
        }
        DbError::NotFound { entity, id } => ToolError::new(
            if entity == "session" {
                "SESSION_NOT_FOUND"
            } else {
                "INTERNAL_ERROR"
            },
            format!("{entity} not found: {id}"),
        ),
        DbError::Io(error) => ToolError::new(
            if body_context {
                "BODY_NOT_FOUND"
            } else {
                "INTERNAL_ERROR"
            },
            error.to_string(),
        ),
        DbError::SchemaTooNew { found, supported } => ToolError::new(
            "SCHEMA_TOO_NEW",
            format!(
                "The AIProxy database schema version {found} is newer than this build supports ({supported}). Update AIProxy before retrying."
            ),
        )
        .with_details(json!({
            "databaseSchemaVersion": found,
            "supportedDatabaseSchemaVersion": supported,
        })),
        DbError::QueryFailed { context, source } => match source.sqlite_error_code() {
            Some(aiproxy_db::rusqlite::ErrorCode::DatabaseBusy)
            | Some(aiproxy_db::rusqlite::ErrorCode::DatabaseLocked) => ToolError::new(
                "DB_BUSY",
                "The AIProxy database is busy. Retry the request.",
            )
            .retryable(true),
            _ if source.to_string().contains("no such table")
                || source.to_string().contains("no such column") =>
            {
                ToolError::new(
                    "SCHEMA_INCOMPATIBLE",
                    "The AIProxy database schema is out of date. Open AIProxy once so it can run migrations, then retry.",
                )
                .with_details(json!({ "context": context }))
            }
            _ => ToolError::new(
                "INTERNAL_ERROR",
                "The AIProxy database query failed. Open AIProxy once, then retry the tool call.",
            )
            .with_details(json!({ "context": context })),
        },
        other => ToolError::new("INTERNAL_ERROR", other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_too_new_maps_to_a_structured_tool_error() {
        let error = map_db_error(
            DbError::SchemaTooNew {
                found: 7,
                supported: 3,
            },
            false,
        );
        assert_eq!(error.code, "SCHEMA_TOO_NEW");
        assert!(!error.retryable);
        assert!(error.message.contains("version 7"));
        assert!(error.message.contains("(3)"));
        let details = error.details.expect("version details");
        assert_eq!(details["databaseSchemaVersion"], 7);
        assert_eq!(details["supportedDatabaseSchemaVersion"], 3);
    }
}
