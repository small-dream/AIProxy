use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aiproxy_db::body_store::BodyStore;
use aiproxy_db::connection::{
    inspect_schema, inspect_schema_version, open_read_only_database, SchemaCapabilities,
    SchemaVersionInfo,
};
use aiproxy_db::DbError;
use serde_json::{json, Value};

use crate::audit::{is_agent_control_tool, AuditEntry, AuditLog};
use crate::config::{
    read_config, AgentAccessConfig, AppPaths, ConfigReadError, DEFAULT_MAX_BODY_BYTES,
    DEFAULT_MAX_RESPONSE_BYTES, DEFAULT_MAX_SESSIONS,
};
use crate::control_client::{request_capability_grant, CapabilityGrantRequest, ControlCaller};
use crate::plan_handles::PlanHandleCache;
use crate::protocol::ToolError;
use crate::status::read_capture_status;
use aiproxy_agent_control::{AgentCapability, AgentGrantRequestPolicy, AgentGrantScope};

pub const TOOL_TIMEOUT: Duration = Duration::from_secs(15);

/// How often a failed schema probe is retried. The sidecar is long-lived: a
/// user who starts the MCP client before AIProxy (or upgrades the app) is told
/// to "open AIProxy once, then retry", so the cached failure must be re-checked
/// without restarting the sidecar. A short throttle keeps a broken database
/// from being reopened on every single tool call.
const SCHEMA_RECHECK_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct SchemaProbe {
    capabilities: Option<SchemaCapabilities>,
    schema_version: Option<SchemaVersionInfo>,
    startup_error: Option<ToolError>,
    last_checked: Option<Instant>,
}

#[derive(Clone)]
pub struct AppContext {
    pub paths: AppPaths,
    pub body_store: BodyStore,
    pub audit: Arc<AuditLog>,
    pub plan_handles: Arc<PlanHandleCache>,
    schema: Arc<Mutex<SchemaProbe>>,
    pub sidecar_version: String,
    pub headless_control: Arc<crate::headless_runtime::HeadlessController>,
}

pub struct AuditRecord<'a> {
    pub client_name: &'a str,
    pub client_version: &'a str,
    pub tool: &'a str,
    pub action_summary: Option<&'a str>,
    pub outcome: &'a str,
    pub returned_bytes: Option<usize>,
    pub redacted: bool,
    pub truncated: bool,
    pub error_code: Option<&'a str>,
}

/// Metadata placed on every tool result so an Agent can tell the user how old
/// the data is and whether capture is still running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Freshness {
    pub latest_session_at: Option<String>,
    pub capture_status: &'static str,
    pub capture_updated_at: Option<String>,
}

fn probe_schema(db_path: &Path) -> SchemaProbe {
    let (capabilities, schema_version, startup_error) = match open_read_only_database(db_path) {
        Ok(connection) => match inspect_schema_version(&connection) {
            Ok(schema_version) => {
                let (capabilities, startup_error) = match inspect_schema(&connection) {
                    Ok(capabilities) if capabilities.core_sessions => (Some(capabilities), None),
                    Ok(_) => (
                        None,
                        Some(ToolError::new(
                            "SCHEMA_INCOMPATIBLE",
                            "The AIProxy database is missing required session tables or columns. Open AIProxy once so it can run migrations, then retry.",
                        )),
                    ),
                    Err(error) => (None, Some(crate::protocol::map_db_error(error, false))),
                };
                (capabilities, Some(schema_version), startup_error)
            }
            Err(error) => (
                None,
                None,
                Some(crate::protocol::map_db_error(error, false)),
            ),
        },
        Err(DbError::Connection(message)) if message.contains("does not exist") => (
            None,
            None,
            Some(ToolError::new("AI_PROXY_NOT_INITIALIZED", message)),
        ),
        Err(error) => (
            None,
            None,
            Some(crate::protocol::map_db_error(error, false)),
        ),
    };

    SchemaProbe {
        capabilities,
        schema_version,
        startup_error,
        last_checked: Some(Instant::now()),
    }
}

impl AppContext {
    pub fn new(paths: AppPaths) -> Self {
        let _ = crate::control_client::initialize_agent_instance_id();
        let schema = Arc::new(Mutex::new(probe_schema(&paths.db_path)));

        Self {
            body_store: BodyStore::new(paths.body_dir.clone()),
            audit: Arc::new(AuditLog::new(paths.audit_path.clone())),
            plan_handles: Arc::new(PlanHandleCache::new()),
            paths,
            schema,
            sidecar_version: env!("CARGO_PKG_VERSION").to_string(),
            headless_control: Arc::new(crate::headless_runtime::HeadlessController::default()),
        }
    }

    /// Cached schema capabilities, re-probed when the last probe failed and the
    /// retry throttle has elapsed.
    pub fn capabilities(&self) -> Option<SchemaCapabilities> {
        self.current_probe().capabilities
    }

    /// The cached startup failure, re-probed under the same throttle. `None`
    /// once the database/schema becomes usable.
    pub fn startup_error(&self) -> Option<ToolError> {
        self.current_probe().startup_error
    }

    fn current_probe(&self) -> SchemaProbe {
        let mut probe = self
            .schema
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let recheck = probe.startup_error.is_some()
            && probe
                .last_checked
                .is_none_or(|last| last.elapsed() >= SCHEMA_RECHECK_INTERVAL);
        if recheck {
            *probe = probe_schema(&self.paths.db_path);
        }
        probe.clone()
    }

    pub fn is_headless(&self) -> bool {
        aiproxy_db::connection::is_headless_dir(&self.paths.data_dir)
    }

    pub fn config(&self) -> Result<AgentAccessConfig, ToolError> {
        let disabled = || {
            if self.is_headless() {
                ToolError::new("AGENT_ACCESS_DISABLED", "Enable read-only access with aiproxy-capture agent-access enable for this data directory.")
            } else {
                ToolError::disabled()
            }
        };
        let config = self.config_for_doctor().map_err(|error| match error {
            ConfigReadError::Missing => disabled(),
            ConfigReadError::Invalid(message) => ToolError::new(
                "AGENT_ACCESS_DISABLED",
                format!("Agent Access configuration is invalid: {message}"),
            ),
        })?;
        if !config.enabled {
            return Err(disabled());
        }
        Ok(config)
    }

    pub async fn ensure_capability(
        &self,
        capability: AgentCapability,
        action_summary: String,
        scope: AgentGrantScope,
        reason: String,
        caller: ControlCaller<'_>,
    ) -> Result<AgentAccessConfig, ToolError> {
        let config = self.config()?;
        if config.permissions.allows(capability) {
            return Ok(config);
        }
        if config.grant_request_policy.get(&capability) != Some(&AgentGrantRequestPolicy::Ask) {
            return Err(ToolError::permission_denied(format!(
                "{} is disabled and is not allowed to request temporary approval. Enable it in AIProxy Settings > Agent Access.",
                capability.as_str()
            ))
            .with_details(json!({
                "capability": capability,
                "approvalRequired": false,
            })));
        }
        let grant = request_capability_grant(
            &self.paths,
            CapabilityGrantRequest {
                capability,
                action_summary,
                scope,
                reason,
                non_idempotent: false,
                resource_policy: None,
            },
            caller,
        )
        .await?;
        crate::control_client::consume_capability_grant(&self.paths, &grant, caller).await?;
        Ok(config)
    }

    pub fn config_for_doctor(&self) -> Result<AgentAccessConfig, ConfigReadError> {
        if !self.is_headless() {
            return read_config(&self.paths.config_path);
        }
        // A desktop or externally supplied config cannot elevate this mode.
        let mut config = read_config(&self.paths.data_dir.join("agent-access.json"))?;
        config.permissions = crate::config::AgentAccessPermissions {
            read_sessions: config.permissions.read_sessions,
            read_bodies: config.permissions.read_bodies,
            read_web_socket: config.permissions.read_web_socket,
            control_capture: config.permissions.control_capture,
            manage_rules: config.permissions.manage_rules,
            ..Default::default()
        };
        config.grant_request_policy.clear();
        Ok(config)
    }

    pub fn freshness(&self) -> Freshness {
        let latest_session_at = if self.startup_error().is_some() {
            None
        } else {
            match open_read_only_database(&self.paths.db_path) {
                Ok(connection) => connection
                    .query_row("SELECT MAX(started_at) FROM session_summaries", [], |row| {
                        row.get::<_, Option<String>>(0)
                    })
                    .unwrap_or_else(|error| {
                        tracing::warn!(
                            component = "mcp.freshness",
                            event = "latest_session_query_failed",
                            error = %error,
                            "latest_session_query_failed"
                        );
                        None
                    }),
                Err(error) => {
                    tracing::warn!(
                        component = "mcp.freshness",
                        event = "freshness_database_open_failed",
                        error = %error,
                        "freshness_database_open_failed"
                    );
                    None
                }
            }
        };
        let capture = read_capture_status(&self.paths.data_dir);
        Freshness {
            latest_session_at,
            capture_status: capture.status,
            capture_updated_at: capture.updated_at,
        }
    }

    pub async fn with_db<T, F>(&self, operation: F) -> Result<T, ToolError>
    where
        T: Send + 'static,
        F: FnOnce(&aiproxy_db::rusqlite::Connection) -> Result<T, DbError> + Send + 'static,
    {
        if let Some(error) = self.startup_error() {
            return Err(error);
        }
        let db_path = self.paths.db_path.clone();
        let task = tokio::task::spawn_blocking(move || {
            let connection = open_read_only_database(&db_path)?;
            operation(&connection)
        });
        match tokio::time::timeout(TOOL_TIMEOUT, task).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(error))) => Err(crate::protocol::map_db_error(error, false)),
            Ok(Err(error)) => Err(ToolError::new(
                "INTERNAL_ERROR",
                format!("database worker failed: {error}"),
            )),
            Err(_) => Err(ToolError::new(
                "TOOL_TIMEOUT",
                "The tool call timed out. Retry with a narrower query.",
            )
            .retryable(true)),
        }
    }

    pub fn max_sessions(&self) -> usize {
        self.config()
            .map(|config| config.limits.max_sessions)
            .unwrap_or(DEFAULT_MAX_SESSIONS)
    }

    pub fn max_body_bytes(&self) -> usize {
        self.config()
            .map(|config| config.limits.max_body_bytes)
            .unwrap_or(DEFAULT_MAX_BODY_BYTES)
    }

    pub fn max_response_bytes(&self) -> usize {
        self.config()
            .map(|config| config.limits.max_response_bytes)
            .unwrap_or(DEFAULT_MAX_RESPONSE_BYTES)
    }

    pub fn record_audit(&self, started: Instant, record: AuditRecord<'_>) -> bool {
        let entry = AuditEntry {
            timestamp: chrono::Utc::now().to_rfc3339(),
            client_name: record.client_name,
            client_version: record.client_version,
            tool: record.tool,
            action_summary: record.action_summary.map(str::to_string),
            agent_control: is_agent_control_tool(record.tool),
            outcome: record.outcome,
            duration_ms: started.elapsed().as_millis() as u64,
            returned_bytes: record.returned_bytes,
            redacted: record.redacted,
            truncated: record.truncated,
            error_code: record.error_code,
        };
        self.audit.append(&entry).is_ok()
    }

    pub fn doctor_result(&self) -> Value {
        let config = self.config_for_doctor();
        let probe = self.current_probe();
        let database_readable = probe.startup_error.is_none();
        let config_readable = config.is_ok();
        let capabilities = probe.capabilities;
        let schema_version = probe.schema_version;
        let schema_newer = schema_version.is_some_and(|value| value.is_newer);
        let schema_compatible = capabilities.is_some_and(|value| {
            value.core_sessions && value.session_details && value.body_references
        });
        let enabled = config.as_ref().is_ok_and(|value| value.enabled);
        let permissions = config.as_ref().ok().map(|value| {
            json!({
                "readSessions": value.permissions.read_sessions,
                "readBodies": value.permissions.read_bodies,
                "readRawBodies": value.permissions.read_raw_bodies,
                "readWebSocket": value.permissions.read_web_socket,
                "exportSnapshots": value.permissions.export_snapshots,
                "controlCapture": value.permissions.control_capture,
                "controlSystemProxy": value.permissions.control_system_proxy,
                "manageThrottling": value.permissions.manage_throttling,
                "manageCertificates": value.permissions.manage_certificates,
                "deleteSessions": value.permissions.delete_sessions,
                "sendRequests": value.permissions.send_requests,
                "composeRequests": value.permissions.compose_requests,
                "manageRules": value.permissions.manage_rules,
                "manageAutomation": value.permissions.manage_automation,
                "manageUserAutomation": value.permissions.manage_user_automation,
                "manageScripts": value.permissions.manage_scripts,
                "manageCrossHostMappings": value.permissions.manage_cross_host_mappings,
                "manageProxiedVerification": value.permissions.manage_proxied_verification,
                "manageGlobalAutomation": value.permissions.manage_global_automation,
            })
        });
        let mut issues: Vec<Value> = Vec::new();
        if !database_readable {
            issues.push(json!({
                "code": "DATABASE_UNREADABLE",
                "message": "The AIProxy database could not be opened in read-only mode.",
            }));
        }
        if let Some(error) = &probe.startup_error {
            issues.push(json!({
                "code": error.code,
                "message": error.message,
            }));
        } else if !schema_compatible {
            issues.push(json!({
                "code": "SCHEMA_INCOMPATIBLE",
                "message": "The AIProxy database schema is out of date. Open AIProxy once so it can run migrations.",
            }));
        } else if schema_newer {
            let found = schema_version
                .map(|value| value.database_version)
                .unwrap_or(0);
            let supported = schema_version
                .map(|value| value.supported_version)
                .unwrap_or(aiproxy_db::schema::CURRENT_SCHEMA_VERSION);
            issues.push(json!({
                "code": "SCHEMA_TOO_NEW",
                "message": format!(
                    "The AIProxy database schema version {found} was created by a newer app build (this build supports {supported}); read-only access is reported, but writable access requires updating AIProxy."
                ),
            }));
        }
        if capabilities.is_some_and(|value| !value.websocket_messages) {
            issues.push(json!({
                "code": "WEBSOCKET_SCHEMA_INCOMPATIBLE",
                "message": "WebSocket message reading is unavailable until AIProxy migrates the database.",
            }));
        }
        if capabilities.is_some_and(|value| !value.workspaces) {
            issues.push(json!({
                "code": "WORKSPACE_SCHEMA_INCOMPATIBLE",
                "message": "Workspace listing is unavailable until AIProxy migrates the database.",
            }));
        }
        match &config {
            Ok(value) if !value.enabled => issues.push(json!({
                "code": "AGENT_ACCESS_DISABLED",
                "message": if self.is_headless() {
                    "Agent Access is disabled. Use aiproxy-capture --data-dir DIR agent-access enable."
                } else {
                    "Agent Access is disabled. Enable it in AIProxy Settings > Agent Access."
                },
            })),
            Err(error) => issues.push(json!({
                "code": "AGENT_ACCESS_CONFIG_INVALID",
                "message": error.message(),
            })),
            _ => {}
        }

        let ok = database_readable && config_readable && enabled && schema_compatible;
        let mut body = json!({
            "ok": ok,
            "data": {
                "sidecarVersion": self.sidecar_version,
                "dataDir": self.paths.data_dir.display().to_string(),
                "databasePath": self.paths.db_path.display().to_string(),
                "databaseReadable": database_readable,
                "configReadable": config_readable,
                "agentAccessEnabled": enabled,
                "schemaCompatible": schema_compatible,
                "databaseSchemaVersion": schema_version.map(|value| value.database_version),
                "supportedDatabaseSchemaVersion": schema_version
                    .map(|value| value.supported_version)
                    .unwrap_or(aiproxy_db::schema::CURRENT_SCHEMA_VERSION),
                "schemaNewer": schema_newer,
                "capabilities": capabilities.map(capabilities_json),
                "permissions": permissions,
                "availableTools": if self.is_headless() {
                    let mut tools = crate::server::HEADLESS_TOOLS.to_vec();
                    tools.extend(
                        crate::tools::headless::HEADLESS_CONTROL_TOOLS
                            .iter()
                            .copied()
                            .filter(|name| crate::tools::headless::tool_allowed(self, name)),
                    );
                    tools
                } else {
                    available_tools()
                },
            },
        });
        if let Some(error) = &probe.startup_error {
            body["error"] = json!({ "code": error.code, "message": error.message });
        }
        if let Err(error) = &config {
            body["configError"] = json!(error.message());
        }
        body["issues"] = json!(issues);
        body
    }
}

fn capabilities_json(capabilities: SchemaCapabilities) -> Value {
    json!({
        "coreSessions": capabilities.core_sessions,
        "sessionDetails": capabilities.session_details,
        "bodyReferences": capabilities.body_references,
        "webSocketMessages": capabilities.websocket_messages,
        "ruleTraces": capabilities.rule_traces,
        "workspaces": capabilities.workspaces,
        "sessionCompletions": capabilities.session_completions,
        "testTimelines": capabilities.test_timelines,
        "captureRuns": capabilities.capture_runs,
        "protobufDescriptors": capabilities.protobuf_descriptors,
    })
}

pub fn available_tools() -> Vec<&'static str> {
    vec![
        "list_workspaces",
        "search_sessions",
        "wait_for_sessions",
        "get_session",
        "export_session_as_curl",
        "get_session_body",
        "get_session_fields",
        "search_session_fields",
        "get_websocket_messages",
        "get_insights",
        "compare_sessions",
        "get_app_status",
        "diagnose_ai_proxy_issue",
        "configure_workspace",
        "list_test_timelines",
        "list_test_case_markers",
        "list_test_case_requests",
        "create_test_timeline",
        "mark_test_case",
        "finish_test_timeline",
        "start_capture",
        "stop_capture",
        "set_system_proxy",
        "get_throttle_status",
        "set_throttle_profile",
        "set_throttle_endpoint",
        "generate_certificate",
        "open_certificate_installer",
        "remove_certificate_trust",
        "clear_sessions",
        "delete_sessions",
        "replay_session",
        "send_request",
        "list_automation_resources",
        "get_automation_resource",
        "validate_automation_plan",
        "apply_automation_plan",
        "extend_session_patch",
        "wait_for_session_patch",
        "verify_automation_change",
        "get_automation_change",
        "rollback_automation_change",
        "clear_agent_automation",
        "create_agent_rule",
        "list_agent_rules",
        "remove_agent_rules",
        "create_session_patch",
        "list_protobuf_descriptors",
        "decode_session_protobuf",
    ]
}

pub fn config_is_readable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> AppPaths {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("aiproxy_mcp_ctx_{name}_{unique}"));
        std::fs::create_dir_all(&directory).unwrap();
        AppPaths::resolve(Some(directory), None).unwrap()
    }

    #[test]
    fn headless_access_ignores_external_config_and_only_honors_directory_grant() {
        use crate::config::write_config;
        use aiproxy_db::connection::{mark_headless_dir, DataDirOwner};
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("data");
        let owner = DataDirOwner::claim(&data_dir).unwrap().unwrap();
        mark_headless_dir(&data_dir, &owner).unwrap();
        let config_path = root.path().join("custom.json");
        let paths = AppPaths::resolve(Some(data_dir.clone()), Some(config_path.clone())).unwrap();
        let mut config = AgentAccessConfig {
            enabled: true,
            ..Default::default()
        };
        config.permissions.control_capture = true;
        config.permissions.read_raw_bodies = true;
        config.permissions.read_web_socket = true;
        write_config(&config_path, &config).unwrap();
        let context = AppContext::new(paths);
        assert_eq!(context.config().unwrap_err().code, "AGENT_ACCESS_DISABLED");
        write_config(&data_dir.join("agent-access.json"), &config).unwrap();
        let effective = context.config().unwrap();
        assert!(effective.permissions.read_web_socket);
        assert!(effective.permissions.control_capture);
        assert!(!effective.permissions.read_raw_bodies);
        assert!(effective.grant_request_policy.is_empty());
        let expected = crate::server::HEADLESS_TOOLS
            .iter()
            .copied()
            .chain(
                crate::tools::headless::HEADLESS_CONTROL_TOOLS
                    .iter()
                    .copied()
                    .filter(|name| crate::tools::headless::tool_allowed(&context, name)),
            )
            .collect::<Vec<_>>();
        assert_eq!(
            context.doctor_result()["data"]["availableTools"],
            json!(expected)
        );
    }

    // P1-8: the sidecar is long-lived and its error message tells the user to
    // open AIProxy (run migrations) and retry. The probe must therefore be
    // re-run instead of caching the startup failure for the process lifetime.
    #[tokio::test]
    async fn reprobes_schema_after_the_database_is_initialized() {
        let paths = temp_paths("reprobe");
        let db_path = paths.db_path.clone();
        let context = AppContext::new(paths);

        assert!(
            context.startup_error().is_some(),
            "a missing database must start in the error state"
        );
        assert!(context.capabilities().is_none());

        // Simulate the user opening AIProxy, which creates/migrates the DB.
        let connection = aiproxy_db::rusqlite::Connection::open(&db_path).unwrap();
        aiproxy_db::schema::run_migrations(&connection).unwrap();
        drop(connection);

        // Skip the retry throttle without sleeping.
        context
            .schema
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .last_checked = None;

        assert!(
            context.startup_error().is_none(),
            "the sidecar must recover without a restart"
        );
        assert!(context
            .capabilities()
            .is_some_and(|capabilities| capabilities.core_sessions));

        // The same refresh is what `with_db` gates on.
        let value = context
            .with_db(|connection| {
                connection
                    .query_row("SELECT 1", [], |row| row.get::<_, i64>(0))
                    .map_err(|error| DbError::query("select 1", error))
            })
            .await
            .expect("tools must work after the schema becomes usable");
        assert_eq!(value, 1);

        let _ = std::fs::remove_dir_all(context.paths.data_dir.clone());
    }

    #[test]
    fn doctor_reports_a_newer_database_without_blocking_read_only_access() {
        let paths = temp_paths("newer");
        let future = aiproxy_db::schema::CURRENT_SCHEMA_VERSION + 1;
        {
            let connection = aiproxy_db::rusqlite::Connection::open(&paths.db_path).unwrap();
            aiproxy_db::schema::run_migrations(&connection).unwrap();
            connection
                .pragma_update(None, "user_version", i64::from(future))
                .unwrap();
        }

        let context = AppContext::new(paths);
        assert!(
            context.startup_error().is_none(),
            "a newer schema must remain readable in read-only mode"
        );
        let doctor = context.doctor_result();
        assert_eq!(doctor["data"]["databaseSchemaVersion"], future);
        assert_eq!(
            doctor["data"]["supportedDatabaseSchemaVersion"],
            aiproxy_db::schema::CURRENT_SCHEMA_VERSION
        );
        assert_eq!(doctor["data"]["schemaNewer"], true);
        assert_eq!(doctor["data"]["capabilities"]["coreSessions"], true);
        let issues = doctor["issues"].as_array().expect("doctor issues");
        assert!(
            issues.iter().any(|issue| issue["code"] == "SCHEMA_TOO_NEW"),
            "expected a SCHEMA_TOO_NEW issue, got: {issues:?}"
        );

        let _ = std::fs::remove_dir_all(context.paths.data_dir.clone());
    }
}
