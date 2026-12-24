use super::agent_access_probe::probe_sidecar;
use super::common::*;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::certificates::get_certificate_status_impl;
use aiproxy_agent_control::{
    AgentCapability, AgentGrantRequestPolicy, ListAutomationResourcesParams,
};
use aiproxy_mcp::config::{
    read_config, write_config, AgentAccessConfig, AgentAccessLimits, AgentAccessPermissions,
    AgentAccessRedaction, AppPaths, ConfigReadError, AGENT_ACCESS_CONFIG_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use toml_edit::{value, Array, DocumentMut, Item, Table};

const SKILL_MARKER: &str = "<!-- aiproxy-managed-skill: v1 -->";
const AGENT_SKILL_VERSION: &str = "4.6";
const SKILL_CONTENT: &str = include_str!("../../resources/agent-skill/aiproxy/SKILL.md");
const MAX_AUDIT_ENTRIES: usize = 200;
const DEEPSEEK_HARNESS_MCP_ID: &str = "mcp-aiproxy";
const DEEPSEEK_HARNESS_MCP_SERVER_NAME: &str = "aiproxy";
const DEEPSEEK_HARNESS_MCP_PLUGIN: &str = "@deepseek-ai/dsh-mcp-client";
const DEEPSEEK_HARNESS_MCP_MARKER_START: &str = "# >>> AIProxy managed MCP server: aiproxy";
const DEEPSEEK_HARNESS_MCP_MARKER_END: &str = "# <<< AIProxy managed MCP server: aiproxy";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentClient {
    Codex,
    Claude,
    Cursor,
    Antigravity,
    // The shared contract uses the all-lowercase "deepseek"; generic camelCase
    // conversion would otherwise produce "deepSeekHarness".
    #[serde(rename = "deepseekHarness")]
    DeepSeekHarness,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentClientInfo {
    pub client: AgentClient,
    pub config_path: String,
    pub config_exists: bool,
    pub config_installed: bool,
    pub skill_path: String,
    pub skill_installed: bool,
    pub skill_managed: bool,
    pub skill_version: Option<String>,
    pub bundled_skill_version: String,
    pub config_format: String,
    pub config_snippet: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccessSettings {
    pub version: u32,
    pub enabled: bool,
    pub transport: String,
    pub permissions: AgentAccessPermissions,
    pub limits: AgentAccessLimits,
    pub redaction: AgentAccessRedaction,
    pub automation_approved_roots: Vec<String>,
    pub proxied_verification_origins: Vec<String>,
    pub automation_cross_host_origins: Vec<String>,
    pub grant_request_policy: std::collections::BTreeMap<AgentCapability, AgentGrantRequestPolicy>,
    pub automation_approved_root_statuses: Vec<AutomationApprovedRootStatus>,
    pub updated_at: Option<String>,
    pub data_dir: String,
    pub database_path: String,
    pub config_path: String,
    pub audit_path: String,
    pub config_exists: bool,
    pub config_error: Option<String>,
    pub sidecar_path: Option<String>,
    pub sidecar_available: bool,
    pub sidecar_version: Option<String>,
    pub capture_cli_path: Option<String>,
    pub clients: Vec<AgentClientInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationApprovedRootStatus {
    pub path: String,
    pub exists: bool,
    pub is_directory: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccessResidualEffects {
    pub capture_running: bool,
    pub system_proxy_enabled: bool,
    pub workspace_id: Option<String>,
    pub certificate_trusted: bool,
    pub agent_rule_count: usize,
    pub agent_throttle_rule_count: usize,
    pub agent_automation_resource_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokeAgentControlResult {
    pub revoked_capabilities: Vec<AgentCapability>,
    pub retained_read_capabilities: Vec<AgentCapability>,
    pub active_effects: AgentAccessResidualEffects,
    pub grants_cleared: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateAgentAccessSettingsInput {
    pub enabled: bool,
    pub permissions: AgentAccessPermissions,
    pub limits: AgentAccessLimits,
    pub redaction: AgentAccessRedaction,
    #[serde(default)]
    pub automation_approved_roots: Vec<String>,
    #[serde(default)]
    pub proxied_verification_origins: Vec<String>,
    #[serde(default)]
    pub automation_cross_host_origins: Vec<String>,
    pub grant_request_policy: std::collections::BTreeMap<AgentCapability, AgentGrantRequestPolicy>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccessCheck {
    pub id: String,
    pub status: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAccessTestResult {
    pub ok: bool,
    pub message: String,
    pub sidecar_path: Option<String>,
    pub sidecar_version: Option<String>,
    pub checks: Vec<AgentAccessCheck>,
    pub details: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallAgentSkillInput {
    pub client: AgentClient,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallAgentSkillResult {
    pub status: String,
    pub client: AgentClient,
    pub path: String,
    pub managed_existing: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InstallAgentClientConfigInput {
    pub client: AgentClient,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallAgentClientConfigResult {
    pub status: String,
    pub client: AgentClient,
    pub path: String,
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuditEntry {
    pub timestamp: Option<String>,
    pub client_name: Option<String>,
    pub client_version: Option<String>,
    pub tool: Option<String>,
    pub action_summary: Option<String>,
    pub agent_control: Option<bool>,
    pub outcome: Option<String>,
    pub duration_ms: Option<u64>,
    pub returned_bytes: Option<usize>,
    pub redacted: Option<bool>,
    pub truncated: Option<bool>,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAuditLog {
    pub entries: Vec<AgentAuditEntry>,
    pub path: String,
    pub truncated: bool,
}

#[tauri::command]
pub async fn get_agent_access_settings() -> Result<AgentAccessSettings, String> {
    run_blocking_command("get_agent_access_settings", build_settings).await
}

/// Open the native folder picker for a Map Local approval root. The renderer
/// supplies only a localized title; the selected path is resolved and returned
/// by the backend so arbitrary renderer paths never enter this trust boundary.
#[tauri::command]
pub async fn pick_automation_approved_root(
    app: tauri::AppHandle,
    title: String,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title(title)
        .pick_folder(move |picked| {
            let _ = tx.send(picked);
        });
    let Some(picked) = rx
        .await
        .map_err(|error| app_error(ERR_INTERNAL, format!("dialog channel closed: {error}")))?
    else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|_| {
        app_error(
            ERR_INVALID_INPUT,
            "The selected root is not a local directory.",
        )
    })?;
    let canonical = std::fs::canonicalize(&path)
        .map_err(|error| app_error(ERR_INVALID_INPUT, format!("open selected root: {error}")))?;
    let metadata = std::fs::metadata(&canonical)
        .map_err(|error| app_error(ERR_INVALID_INPUT, format!("inspect selected root: {error}")))?;
    if !metadata.is_dir() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "The selected Map Local root must be a directory.",
        ));
    }
    Ok(Some(canonical.to_string_lossy().into_owned()))
}

#[tauri::command]
pub async fn update_agent_access_settings(
    input: UpdateAgentAccessSettingsInput,
) -> Result<AgentAccessSettings, String> {
    run_blocking_command("update_agent_access_settings", move || {
        let paths = resolved_paths()?;
        let mut config = read_existing_config(&paths);
        config.version = AGENT_ACCESS_CONFIG_VERSION;
        config.enabled = input.enabled;
        config.permissions = input.permissions;
        config.limits = input.limits;
        config.redaction = input.redaction;
        config.automation_approved_roots = input.automation_approved_roots;
        config.proxied_verification_origins = input.proxied_verification_origins;
        config.automation_cross_host_origins = input.automation_cross_host_origins;
        config.grant_request_policy = input.grant_request_policy;
        config.updated_at = Some(chrono::Utc::now().to_rfc3339());
        write_config(&paths.config_path, &config).map_err(|error| {
            tracing::error!(
                component = "desktop.agent_access",
                event = "agent_access_config_write_failed",
                error = %error,
                "agent_access_config_write_failed"
            );
            app_error(ERR_INTERNAL, error)
        })?;

        tracing::info!(
            component = "desktop.agent_access",
            event = "agent_access_config_updated",
            enabled = config.enabled,
            read_bodies = config.permissions.read_bodies,
            read_raw_bodies = config.permissions.read_raw_bodies,
            read_web_socket = config.permissions.read_web_socket,
            detect_sensitive_values = config.redaction.detect_sensitive_values,
            hash_identifiers = config.redaction.hash_identifiers,
            "agent_access_config_updated"
        );
        build_settings()
    })
    .await
}

#[tauri::command]
pub async fn revoke_agent_control_permissions(
    state: State<'_, Arc<AppState>>,
) -> Result<RevokeAgentControlResult, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("revoke_agent_control_permissions", move || {
        let endpoint_access = crate::agent_throttling::lock_endpoint_access();
        let paths = resolved_paths()?;
        let mut config = read_existing_config(&paths);
        let mut revoked_capabilities = Vec::new();
        let mut retained_read_capabilities = Vec::new();

        for (enabled, capability, read_only) in [
            (
                config.permissions.read_sessions,
                AgentCapability::ReadSessions,
                true,
            ),
            (
                config.permissions.read_bodies,
                AgentCapability::ReadBodies,
                true,
            ),
            (
                config.permissions.read_raw_bodies,
                AgentCapability::ReadRawBodies,
                true,
            ),
            (
                config.permissions.read_web_socket,
                AgentCapability::ReadWebSocket,
                true,
            ),
            (
                config.permissions.export_snapshots,
                AgentCapability::ExportSnapshots,
                true,
            ),
            (
                config.permissions.control_capture,
                AgentCapability::ControlCapture,
                false,
            ),
            (
                config.permissions.control_system_proxy,
                AgentCapability::ControlSystemProxy,
                false,
            ),
            (
                config.permissions.manage_throttling,
                AgentCapability::ManageThrottling,
                false,
            ),
            (
                config.permissions.manage_certificates,
                AgentCapability::ManageCertificates,
                false,
            ),
            (
                config.permissions.delete_sessions,
                AgentCapability::DeleteSessions,
                false,
            ),
            (
                config.permissions.send_requests,
                AgentCapability::SendRequests,
                false,
            ),
            (
                config.permissions.compose_requests,
                AgentCapability::ComposeRequests,
                false,
            ),
            (
                config.permissions.manage_rules,
                AgentCapability::ManageRules,
                false,
            ),
            (
                config.permissions.manage_automation,
                AgentCapability::ManageAutomation,
                false,
            ),
            (
                config.permissions.manage_user_automation,
                AgentCapability::ManageUserAutomation,
                false,
            ),
            (
                config.permissions.manage_scripts,
                AgentCapability::ManageScripts,
                false,
            ),
            (
                config.permissions.manage_cross_host_mappings,
                AgentCapability::ManageCrossHostMappings,
                false,
            ),
            (
                config.permissions.manage_proxied_verification,
                AgentCapability::ManageProxiedVerification,
                false,
            ),
            (
                config.permissions.manage_global_automation,
                AgentCapability::ManageGlobalAutomation,
                false,
            ),
        ] {
            if !enabled {
                continue;
            }
            if read_only {
                retained_read_capabilities.push(capability);
            } else {
                revoked_capabilities.push(capability);
            }
        }

        config.permissions.control_capture = false;
        config.permissions.control_system_proxy = false;
        config.permissions.manage_throttling = false;
        config.permissions.manage_certificates = false;
        config.permissions.delete_sessions = false;
        config.permissions.send_requests = false;
        config.permissions.compose_requests = false;
        config.permissions.manage_rules = false;
        config.permissions.manage_automation = false;
        config.permissions.manage_user_automation = false;
        config.permissions.manage_scripts = false;
        config.permissions.manage_cross_host_mappings = false;
        config.permissions.manage_proxied_verification = false;
        config.permissions.manage_global_automation = false;
        for capability in [
            AgentCapability::ControlCapture,
            AgentCapability::ControlSystemProxy,
            AgentCapability::ManageThrottling,
            AgentCapability::ManageCertificates,
            AgentCapability::DeleteSessions,
            AgentCapability::SendRequests,
            AgentCapability::ComposeRequests,
            AgentCapability::ManageRules,
            AgentCapability::ManageAutomation,
            AgentCapability::ManageUserAutomation,
            AgentCapability::ManageScripts,
            AgentCapability::ManageCrossHostMappings,
            AgentCapability::ManageProxiedVerification,
            AgentCapability::ManageGlobalAutomation,
        ] {
            // Immediate revoke must not leave a control capability in "ask" mode,
            // otherwise the UI would show it as blocked while the Agent could
            // still raise a temporary approval prompt.
            config
                .grant_request_policy
                .insert(capability, AgentGrantRequestPolicy::Deny);
        }
        config.version = AGENT_ACCESS_CONFIG_VERSION;
        config.updated_at = Some(chrono::Utc::now().to_rfc3339());
        write_config(&paths.config_path, &config).map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("revoke Agent control permissions: {error}"),
            )
        })?;

        let agent_throttle_rule_count = state.read_throttle_manager().count_agent_endpoints();
        let grants_cleared = crate::agent_grants::clear().is_ok();
        drop(endpoint_access);

        let bootstrap = state.read_status();
        let certificate_trusted =
            get_certificate_status_impl(Arc::clone(&state)).is_ok_and(|status| status.trusted);
        let agent_automation_resource_count = count_agent_automation_resources(&state);
        let agent_rule_count = state.read_agent_rule_registry().list().len();

        tracing::info!(
            component = "desktop.agent_access",
            event = "agent_control_permissions_revoked",
            revoked = ?revoked_capabilities,
            grants_cleared,
            capture_running = bootstrap.running,
            system_proxy_enabled = bootstrap.system_proxy_enabled,
            "agent_control_permissions_revoked"
        );

        Ok(RevokeAgentControlResult {
            revoked_capabilities,
            retained_read_capabilities,
            active_effects: AgentAccessResidualEffects {
                capture_running: bootstrap.running,
                system_proxy_enabled: bootstrap.system_proxy_enabled,
                workspace_id: bootstrap.active_workspace_id,
                certificate_trusted,
                agent_rule_count,
                agent_throttle_rule_count,
                agent_automation_resource_count,
            },
            grants_cleared,
        })
    })
    .await
}

fn count_agent_automation_resources(state: &AppState) -> usize {
    let mut cursor = None;
    let mut count = 0usize;
    for _ in 0..100 {
        let page = match state.list_automation_resources(ListAutomationResourcesParams {
            scope: None,
            workspace_id: None,
            kind: None,
            lifecycle: None,
            cursor: cursor.clone(),
            limit: 100,
        }) {
            Ok(page) => page,
            Err(_) => return count,
        };
        count += page
            .items
            .iter()
            .filter(|resource| resource.owner == "agent")
            .count();
        match page.next_cursor {
            Some(next) if Some(next.clone()) != cursor => cursor = Some(next),
            _ => break,
        }
    }
    count
}

#[tauri::command]
pub async fn test_agent_access() -> AgentAccessTestResult {
    run_blocking_command("test_agent_access", test_agent_access_blocking)
        .await
        .unwrap_or_else(|error| AgentAccessTestResult {
            ok: false,
            message: error,
            sidecar_path: None,
            sidecar_version: None,
            checks: vec![AgentAccessCheck {
                id: "sidecar".to_string(),
                status: "error".to_string(),
                detail: None,
            }],
            details: None,
        })
}

fn check(id: &str, status: &str, detail: Option<String>) -> AgentAccessCheck {
    AgentAccessCheck {
        id: id.to_string(),
        status: status.to_string(),
        detail,
    }
}

fn test_agent_access_blocking() -> Result<AgentAccessTestResult, String> {
    let sidecar = resolve_sidecar_path();
    let Some(sidecar_path) = sidecar.path else {
        let message = sidecar
            .error
            .clone()
            .unwrap_or_else(|| "aiproxy-mcp sidecar is unavailable.".into());
        return Ok(AgentAccessTestResult {
            ok: false,
            message,
            sidecar_path: None,
            sidecar_version: None,
            checks: vec![check("sidecar", "error", sidecar.error)],
            details: None,
        });
    };
    let paths = match resolved_paths() {
        Ok(paths) => paths,
        Err(error) => {
            return Ok(AgentAccessTestResult {
                ok: false,
                message: error,
                sidecar_path: Some(sidecar_path.display().to_string()),
                sidecar_version: None,
                checks: vec![check("dataDirectory", "error", None)],
                details: None,
            });
        }
    };

    let mut checks = Vec::new();
    let mut first_error: Option<String> = None;
    let mut push = |check: AgentAccessCheck| {
        if check.status == "error" && first_error.is_none() {
            first_error = check.detail.clone();
        }
        checks.push(check);
    };

    if !sidecar.available || !sidecar_path.is_file() {
        push(check("sidecar", "error", sidecar.error.clone()));
        return Ok(AgentAccessTestResult {
            ok: false,
            message: sidecar
                .error
                .unwrap_or_else(|| "aiproxy-mcp sidecar is unavailable.".into()),
            sidecar_path: Some(sidecar_path.display().to_string()),
            sidecar_version: None,
            checks,
            details: None,
        });
    }
    push(check("sidecar", "ok", None));

    let sidecar_version = run_sidecar(&sidecar_path, &["--version"]).version;
    let output = run_sidecar(
        &sidecar_path,
        &[
            "--data-dir",
            &paths.data_dir.display().to_string(),
            "--doctor",
        ],
    );
    let details = output
        .stdout
        .as_deref()
        .and_then(|stdout| serde_json::from_str::<Value>(stdout).ok());

    let doctor_data = details.as_ref().and_then(|value| value.get("data"));
    let enabled = doctor_data
        .and_then(|data| data.get("agentAccessEnabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let database_readable = doctor_data
        .and_then(|data| data.get("databaseReadable"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let schema_compatible = doctor_data
        .and_then(|data| data.get("schemaCompatible"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let doctor_error = details
        .as_ref()
        .and_then(|value| value.get("error"))
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .map(str::to_string);

    if details.is_none() {
        let detail = output
            .stderr
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string);
        push(check("doctor", "error", detail));
    } else {
        push(check("doctor", "ok", doctor_error));
    }

    push(check(
        "database",
        if database_readable { "ok" } else { "error" },
        None,
    ));
    push(check(
        "schema",
        if schema_compatible { "ok" } else { "error" },
        details
            .as_ref()
            .and_then(|value| value.get("issues"))
            .and_then(Value::as_array)
            .and_then(|issues| {
                let message = issues
                    .iter()
                    .find(|issue| issue["code"] == "SCHEMA_INCOMPATIBLE")
                    .and_then(|issue| issue["message"].as_str());
                message.map(str::to_string)
            }),
    ));
    push(check(
        "agentAccessEnabled",
        if enabled { "ok" } else { "error" },
        None,
    ));

    if enabled {
        let body_access = doctor_data
            .and_then(|data| data.get("permissions"))
            .and_then(|permissions| permissions.get("readBodies"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if body_access {
            push(check("bodyAccess", "ok", None));
        } else {
            push(check(
                "bodyAccess",
                "warning",
                Some(
                    "Body reading is disabled, so the Agent cannot inspect response payloads."
                        .into(),
                ),
            ));
        }

        match probe_sidecar(&sidecar_path, &paths.data_dir) {
            Ok(probe) => {
                push(check("handshake", "ok", probe.protocol_version.clone()));
                push(check(
                    "tools",
                    if probe.tool_count >= aiproxy_mcp::context::available_tools().len() {
                        "ok"
                    } else {
                        "warning"
                    },
                    Some(format!("{} tools", probe.tool_count)),
                ));
                push(check(
                    "sessions",
                    if probe.session_count > 0 {
                        "ok"
                    } else {
                        "warning"
                    },
                    Some(match (probe.session_count, &probe.latest_session_at) {
                        (0, _) => "search_sessions returned no sessions".to_string(),
                        (count, Some(timestamp)) => {
                            format!(
                                "search_sessions returned {count} session(s), latest {timestamp}"
                            )
                        }
                        (count, None) => format!("search_sessions returned {count} session(s)"),
                    }),
                ));

                match aiproxy_agent_control::read_descriptor(&paths.data_dir) {
                    Ok(descriptor)
                        if descriptor.protocol_version
                            == aiproxy_agent_control::CONTROL_PROTOCOL_VERSION =>
                    {
                        let probe = tauri::async_runtime::block_on(
                            aiproxy_mcp::control_client::try_control(
                                &paths,
                                aiproxy_agent_control::ControlOperation::GetStatus,
                            ),
                        );
                        match probe {
                            Ok(status) if status["controlAvailable"].as_bool() == Some(true) => {
                                push(check(
                                    "controlChannel",
                                    "ok",
                                    Some(format!(
                                        "Protocol {} · PID {}",
                                        descriptor.protocol_version, descriptor.pid
                                    )),
                                ));
                            }
                            Ok(_) => push(check(
                                "controlChannel",
                                "warning",
                                Some(
                                    "The control descriptor exists, but AIProxy did not report an active control channel. Restart AIProxy."
                                        .to_string(),
                                ),
                            )),
                            Err(error) => push(check(
                                "controlChannel",
                                if error.code == "CONTROL_UNAVAILABLE" {
                                    "warning"
                                } else {
                                    "error"
                                },
                                Some(format!(
                                    "The control descriptor exists, but a live status probe failed: {}: {}",
                                    error.code, error.message
                                )),
                            )),
                        }
                    }
                    Ok(descriptor) => push(check(
                        "controlChannel",
                        "error",
                        Some(format!(
                            "Unsupported control protocol {}. Update AIProxy and the MCP sidecar together.",
                            descriptor.protocol_version
                        )),
                    )),
                    Err(error) => push(check(
                        "controlChannel",
                        "warning",
                        Some(format!("AIProxy control channel is not active: {error}")),
                    )),
                }
                let controls = doctor_data
                    .and_then(|data| data.get("permissions"))
                    .map(|permissions| {
                        [
                            ("controlCapture", "capture control"),
                            ("controlSystemProxy", "system proxy"),
                            ("manageThrottling", "throttling"),
                            ("manageCertificates", "certificates"),
                            ("deleteSessions", "session deletion"),
                        ]
                        .into_iter()
                        .filter(|(key, _)| {
                            permissions.get(*key).and_then(Value::as_bool) == Some(true)
                        })
                        .map(|(_, label)| label)
                        .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                push(check(
                    "controlPermissions",
                    if controls.is_empty() { "warning" } else { "ok" },
                    Some(if controls.is_empty() {
                        "No control permissions are enabled; Agent tools remain read-only."
                            .to_string()
                    } else {
                        format!("Enabled: {}", controls.join(", "))
                    }),
                ));
            }
            Err(error) => {
                let status = if error.starts_with("PERMISSION_DENIED") {
                    "warning"
                } else {
                    "error"
                };
                push(check("handshake", status, Some(error)));
            }
        }
    } else {
        push(check(
            "handshake",
            "warning",
            Some("Skipped: Agent Access is off.".into()),
        ));
    }

    if let Ok(settings) = build_settings() {
        let installed = settings
            .clients
            .iter()
            .filter(|client| client.config_installed && client.skill_installed)
            .count();
        push(check(
            "clients",
            if installed > 0 { "ok" } else { "warning" },
            Some(format!(
                "{installed}/{} clients configured",
                settings.clients.len()
            )),
        ));
    }

    let ok = !checks.iter().any(|entry| entry.status == "error");
    let has_warnings = checks.iter().any(|entry| entry.status == "warning");
    let message = if ok && has_warnings {
        "Agent Access checks completed with warnings.".to_string()
    } else if ok {
        "All Agent Access checks passed.".to_string()
    } else {
        first_error
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| {
                "Agent Access checks failed. See the details for the failing step.".into()
            })
    };

    Ok(AgentAccessTestResult {
        ok,
        message,
        sidecar_path: Some(sidecar_path.display().to_string()),
        sidecar_version,
        checks,
        details,
    })
}

#[tauri::command]
pub async fn install_agent_skill(
    input: InstallAgentSkillInput,
) -> Result<InstallAgentSkillResult, String> {
    run_blocking_command("install_agent_skill", move || {
        install_agent_skill_blocking(input)
    })
    .await
}

fn install_agent_skill_blocking(
    input: InstallAgentSkillInput,
) -> Result<InstallAgentSkillResult, String> {
    let skill_path = skill_path(input.client)?;
    let existing = std::fs::read_to_string(&skill_path).ok();
    let managed_existing = existing.as_deref().is_some_and(is_managed_skill);
    let path_label = skill_path.display().to_string();

    if let Some(existing) = existing.as_deref() {
        if existing == SKILL_CONTENT {
            return Ok(InstallAgentSkillResult {
                status: "upToDate".to_string(),
                client: input.client,
                path: path_label,
                managed_existing,
            });
        }
        if !managed_existing && !input.overwrite {
            return Ok(InstallAgentSkillResult {
                status: "overwriteRequired".to_string(),
                client: input.client,
                path: path_label,
                managed_existing: false,
            });
        }
    }

    write_skill_file(&skill_path, SKILL_CONTENT.as_bytes()).map_err(|error| {
        app_error(
            ERR_INTERNAL,
            format!("install Agent Skill at {}: {error}", skill_path.display()),
        )
    })?;
    tracing::info!(
        component = "desktop.agent_access",
        event = "agent_skill_installed",
        client = ?input.client,
        path = %skill_path.display(),
        "agent_skill_installed"
    );
    Ok(InstallAgentSkillResult {
        status: "installed".to_string(),
        client: input.client,
        path: path_label,
        managed_existing,
    })
}

#[tauri::command]
pub async fn install_agent_client_config(
    input: InstallAgentClientConfigInput,
) -> Result<InstallAgentClientConfigResult, String> {
    run_blocking_command("install_agent_client_config", move || {
        install_agent_client_config_blocking(input)
    })
    .await
}

fn install_agent_client_config_blocking(
    input: InstallAgentClientConfigInput,
) -> Result<InstallAgentClientConfigResult, String> {
    let paths = resolved_paths()?;
    let sidecar = resolve_sidecar_path();
    let Some(sidecar_path) = sidecar.path.filter(|path| path.is_file()) else {
        return Err(app_error(
            ERR_INVALID_INPUT,
            sidecar
                .error
                .unwrap_or_else(|| "aiproxy-mcp sidecar is unavailable".to_string()),
        ));
    };

    let target_path = config_path(input.client)?;
    let command = sidecar_path.display().to_string();
    let data_dir = paths.data_dir.display().to_string();
    let result = install_client_config_at(&target_path, input.client, &command, &data_dir)?;
    if result.status == "installed" {
        tracing::info!(
            component = "desktop.agent_access",
            event = "agent_client_config_installed",
            client = ?input.client,
            path = %target_path.display(),
            "agent_client_config_installed"
        );
    }
    Ok(result)
}

fn install_client_config_at(
    target_path: &Path,
    client: AgentClient,
    command: &str,
    data_dir: &str,
) -> Result<InstallAgentClientConfigResult, String> {
    if std::fs::symlink_metadata(target_path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(app_error(
            ERR_INVALID_INPUT,
            format!(
                "refusing to replace a symlinked client configuration: {}",
                target_path.display()
            ),
        ));
    }

    let existing = match std::fs::read_to_string(target_path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(app_error(
                ERR_INTERNAL,
                format!("read Agent client configuration: {error}"),
            ))
        }
    };
    let (contents, changed) = render_client_config(client, existing.as_deref(), command, data_dir)?;

    let backup_path = if changed && existing.is_some() {
        let backup = next_backup_path(target_path);
        write_private_file_atomic(&backup, existing.as_deref().unwrap_or_default().as_bytes())?;
        Some(backup)
    } else {
        None
    };
    if changed {
        write_private_file_atomic(target_path, contents.as_bytes())?;
    }

    Ok(InstallAgentClientConfigResult {
        status: if changed { "installed" } else { "upToDate" }.to_string(),
        client,
        path: target_path.display().to_string(),
        backup_path: backup_path.map(|path| path.display().to_string()),
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoveAgentClientConfigInput {
    pub client: AgentClient,
    #[serde(default)]
    pub remove_skill: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveAgentClientConfigResult {
    pub status: String,
    pub client: AgentClient,
    pub path: String,
    pub backup_path: Option<String>,
    pub skill_removed: bool,
    pub skill_skipped: bool,
    pub skill_error: Option<String>,
}

#[derive(Debug)]
struct ConfigRemoval {
    status: String,
    path: String,
    backup_path: Option<String>,
}

#[tauri::command]
pub async fn remove_agent_client_config(
    input: RemoveAgentClientConfigInput,
) -> Result<RemoveAgentClientConfigResult, String> {
    run_blocking_command("remove_agent_client_config", move || {
        remove_agent_client_config_blocking(input)
    })
    .await
}

fn remove_agent_client_config_blocking(
    input: RemoveAgentClientConfigInput,
) -> Result<RemoveAgentClientConfigResult, String> {
    let target_path = config_path(input.client)?;
    let removal = remove_client_config_at(&target_path, input.client)?;
    // The configuration entry is already gone at this point. A Skill removal
    // failure must be reported as a partial success instead of failing the
    // whole command and leaving the UI thinking the client is still configured.
    let (skill_removed, skill_skipped, skill_error) = if input.remove_skill {
        match remove_managed_skill(input.client) {
            Ok((removed, skipped)) => (removed, skipped, None),
            Err(error) => (false, false, Some(error)),
        }
    } else {
        (false, false, None)
    };
    if removal.status == "removed" {
        tracing::info!(
            component = "desktop.agent_access",
            event = "agent_client_config_removed",
            client = ?input.client,
            path = %target_path.display(),
            skill_removed = skill_removed,
            "agent_client_config_removed"
        );
    }
    Ok(RemoveAgentClientConfigResult {
        status: removal.status,
        client: input.client,
        path: removal.path,
        backup_path: removal.backup_path,
        skill_removed,
        skill_skipped,
        skill_error,
    })
}

fn remove_client_config_at(
    target_path: &Path,
    client: AgentClient,
) -> Result<ConfigRemoval, String> {
    if std::fs::symlink_metadata(target_path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(app_error(
            ERR_INVALID_INPUT,
            format!(
                "refusing to modify a symlinked client configuration: {}",
                target_path.display()
            ),
        ));
    }

    let existing = match std::fs::read_to_string(target_path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ConfigRemoval {
                status: "notInstalled".to_string(),
                path: target_path.display().to_string(),
                backup_path: None,
            })
        }
        Err(error) => {
            return Err(app_error(
                ERR_INTERNAL,
                format!("read Agent client configuration: {error}"),
            ))
        }
    };

    let (contents, changed) = strip_client_config(client, &existing)?;
    if !changed {
        return Ok(ConfigRemoval {
            status: "notInstalled".to_string(),
            path: target_path.display().to_string(),
            backup_path: None,
        });
    }

    let backup = next_backup_path(target_path);
    write_private_file_atomic(&backup, existing.as_bytes())?;
    write_private_file_atomic(target_path, contents.as_bytes())?;

    Ok(ConfigRemoval {
        status: "removed".to_string(),
        path: target_path.display().to_string(),
        backup_path: Some(backup.display().to_string()),
    })
}

fn strip_client_config(client: AgentClient, existing: &str) -> Result<(String, bool), String> {
    match client {
        AgentClient::Codex => strip_codex_config(existing),
        AgentClient::Claude | AgentClient::Cursor | AgentClient::Antigravity => {
            strip_json_config(existing)
        }
        AgentClient::DeepSeekHarness => strip_deepseek_harness_config(existing),
    }
}

fn strip_codex_config(existing: &str) -> Result<(String, bool), String> {
    let mut document = existing.parse::<DocumentMut>().map_err(|error| {
        app_error(
            ERR_INVALID_INPUT,
            format!("parse Codex config.toml: {error}"),
        )
    })?;
    let Some(servers_item) = document.get_mut("mcp_servers") else {
        return Ok((existing.to_string(), false));
    };
    let servers = servers_item.as_table_mut().ok_or_else(|| {
        app_error(
            ERR_INVALID_INPUT,
            "Codex config.toml has a non-table mcp_servers value",
        )
    })?;
    if servers.remove("aiproxy").is_none() {
        return Ok((existing.to_string(), false));
    }
    if servers.is_empty() {
        document.as_table_mut().remove("mcp_servers");
    }

    let mut rendered = document.to_string();
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok((rendered, true))
}

fn strip_json_config(existing: &str) -> Result<(String, bool), String> {
    let mut root: Value = serde_json::from_str(existing).map_err(|error| {
        app_error(
            ERR_INVALID_INPUT,
            format!("parse Agent client JSON configuration: {error}"),
        )
    })?;
    let object = root.as_object_mut().ok_or_else(|| {
        app_error(
            ERR_INVALID_INPUT,
            "Agent client configuration root must be a JSON object",
        )
    })?;
    let Some(servers_value) = object.get_mut("mcpServers") else {
        return Ok((existing.to_string(), false));
    };
    let servers = servers_value.as_object_mut().ok_or_else(|| {
        app_error(
            ERR_INVALID_INPUT,
            "Agent client configuration mcpServers must be a JSON object",
        )
    })?;
    if servers.remove("aiproxy").is_none() {
        return Ok((existing.to_string(), false));
    }
    if servers.is_empty() {
        object.remove("mcpServers");
    }

    let mut rendered = serde_json::to_string_pretty(&root).map_err(|error| {
        app_error(
            ERR_INTERNAL,
            format!("serialize Agent client configuration: {error}"),
        )
    })?;
    rendered.push('\n');
    Ok((rendered, true))
}

fn remove_managed_skill(client: AgentClient) -> Result<(bool, bool), String> {
    remove_skill_at(&skill_path(client)?)
}

fn remove_skill_at(path: &Path) -> Result<(bool, bool), String> {
    match std::fs::read_to_string(path) {
        Ok(contents) if is_managed_skill(&contents) => {
            std::fs::remove_file(path).map_err(|error| {
                app_error(
                    ERR_INTERNAL,
                    format!("remove Agent Skill at {}: {error}", path.display()),
                )
            })?;
            Ok((true, false))
        }
        Ok(_) => Ok((false, true)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((false, false)),
        Err(error) => Err(app_error(
            ERR_INTERNAL,
            format!("read Agent Skill at {}: {error}", path.display()),
        )),
    }
}

#[tauri::command]
pub async fn get_agent_audit_log(limit: Option<usize>) -> Result<AgentAuditLog, String> {
    run_blocking_command("get_agent_audit_log", move || {
        get_agent_audit_log_blocking(limit)
    })
    .await
}

fn get_agent_audit_log_blocking(limit: Option<usize>) -> Result<AgentAuditLog, String> {
    let paths = resolved_paths()?;
    let path_label = paths.audit_path.display().to_string();
    let contents = match std::fs::read_to_string(&paths.audit_path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(AgentAuditLog {
                entries: Vec::new(),
                path: path_label,
                truncated: false,
            })
        }
        Err(error) => {
            return Err(app_error(
                ERR_INTERNAL,
                format!("read Agent Access audit log: {error}"),
            ))
        }
    };
    let limit = limit.unwrap_or(50).clamp(1, MAX_AUDIT_ENTRIES);
    let mut entries = contents
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<AgentAuditEntry>(line).ok())
        .collect::<Vec<_>>();
    let truncated = entries.len() > limit;
    if truncated {
        entries = entries.split_off(entries.len() - limit);
    }
    entries.reverse();
    Ok(AgentAuditLog {
        entries,
        path: path_label,
        truncated,
    })
}

fn build_settings() -> Result<AgentAccessSettings, String> {
    let paths = resolved_paths()?;
    let config_exists = paths.config_path.is_file();
    let (config, config_error) = match read_config(&paths.config_path) {
        Ok(config) => (config, None),
        Err(ConfigReadError::Missing) => (AgentAccessConfig::default(), None),
        Err(ConfigReadError::Invalid(message)) => (AgentAccessConfig::default(), Some(message)),
    };
    let sidecar = resolve_sidecar_path();
    let sidecar_version = sidecar
        .path
        .as_deref()
        .and_then(|path| run_sidecar(path, &["--version"]).version);
    // AIPROXY_MCP_PATH only overrides the MCP server. Never probe or start the CLI here.
    let capture_cli = resolve_bundled_binary("aiproxy-capture");

    let clients = [
        AgentClient::Codex,
        AgentClient::Claude,
        AgentClient::Cursor,
        AgentClient::Antigravity,
        AgentClient::DeepSeekHarness,
    ]
    .into_iter()
    .map(|client| client_info(client, sidecar.path.as_deref(), &paths.data_dir))
    .collect::<Result<Vec<_>, String>>()?;
    let automation_approved_root_statuses = config
        .automation_approved_roots
        .iter()
        .map(|path| {
            let metadata = std::fs::metadata(path).ok();
            AutomationApprovedRootStatus {
                path: path.clone(),
                exists: metadata.is_some(),
                is_directory: metadata.is_some_and(|metadata| metadata.is_dir()),
            }
        })
        .collect();

    Ok(AgentAccessSettings {
        version: config.version,
        enabled: config.enabled,
        transport: config.transport,
        permissions: config.permissions,
        limits: config.limits,
        redaction: config.redaction,
        automation_approved_roots: config.automation_approved_roots,
        proxied_verification_origins: config.proxied_verification_origins,
        automation_cross_host_origins: config.automation_cross_host_origins,
        grant_request_policy: config.grant_request_policy,
        automation_approved_root_statuses,
        updated_at: config.updated_at,
        data_dir: paths.data_dir.display().to_string(),
        database_path: paths.db_path.display().to_string(),
        config_path: paths.config_path.display().to_string(),
        audit_path: paths.audit_path.display().to_string(),
        config_exists,
        config_error,
        sidecar_path: sidecar.path.map(|path| path.display().to_string()),
        sidecar_available: sidecar.available,
        sidecar_version,
        capture_cli_path: capture_cli
            .path
            .filter(|_| capture_cli.available)
            .map(|path| path.display().to_string()),
        clients,
    })
}

fn resolved_paths() -> Result<AppPaths, String> {
    AppPaths::resolve(None, None).map_err(|error| app_error(ERR_INTERNAL, error))
}

fn read_existing_config(paths: &AppPaths) -> AgentAccessConfig {
    read_config(&paths.config_path).unwrap_or_default()
}

struct SidecarResolution {
    path: Option<PathBuf>,
    available: bool,
    error: Option<String>,
}

fn resolve_sidecar_path() -> SidecarResolution {
    if let Some(path) = std::env::var_os("AIPROXY_MCP_PATH") {
        let path = PathBuf::from(path);
        let available = path.is_file();
        return SidecarResolution {
            error: (!available).then(|| {
                format!(
                    "AIPROXY_MCP_PATH points to a missing file: {}",
                    path.display()
                )
            }),
            path: Some(path),
            available,
        };
    }

    resolve_bundled_binary("aiproxy-mcp")
}

fn resolve_bundled_binary(name: &str) -> SidecarResolution {
    match std::env::current_exe() {
        Ok(executable) => bundled_binary_next_to(&executable, name),
        Err(error) => SidecarResolution {
            path: None,
            available: false,
            error: Some(format!("resolve desktop executable: {error}")),
        },
    }
}

fn bundled_binary_next_to(executable: &Path, name: &str) -> SidecarResolution {
    let Some(parent) = executable.parent() else {
        return SidecarResolution {
            path: None,
            available: false,
            error: Some("desktop executable has no parent directory".to_string()),
        };
    };
    let path = parent.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let available = path.is_file();
    SidecarResolution {
        error: (!available).then(|| {
            format!(
                "{name} sidecar is missing next to the desktop executable: {}",
                path.display()
            )
        }),
        path: Some(path),
        available,
    }
}

struct SidecarOutput {
    stdout: Option<String>,
    stderr: Option<String>,
    version: Option<String>,
}

fn run_sidecar(path: &Path, args: &[&str]) -> SidecarOutput {
    let mut command = Command::new(path);
    command.args(args);
    configure_hidden_process(&mut command);
    match command.output() {
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let version = stdout.lines().next().and_then(|line| {
                let line = line.trim();
                (!line.is_empty()).then(|| line.to_string())
            });
            SidecarOutput {
                stdout: (!stdout.is_empty()).then_some(stdout),
                stderr: (!stderr.is_empty()).then_some(stderr),
                version,
            }
        }
        Err(error) => SidecarOutput {
            stdout: None,
            stderr: Some(format!("failed to start aiproxy-mcp: {error}")),
            version: None,
        },
    }
}

#[cfg(windows)]
fn configure_hidden_process(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn configure_hidden_process(_command: &mut Command) {}

fn client_info(
    client: AgentClient,
    sidecar_path: Option<&Path>,
    data_dir: &Path,
) -> Result<AgentClientInfo, String> {
    let skill_path = skill_path(client)?;
    let skill_contents = std::fs::read_to_string(&skill_path).ok();
    let config_path = config_path(client)?;
    let command = sidecar_path
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "<path-to-aiproxy-mcp>".to_string());
    let data_dir = data_dir.display().to_string();
    let config_installed = std::fs::read_to_string(&config_path)
        .ok()
        .and_then(|existing| {
            render_client_config(client, Some(&existing), &command, &data_dir)
                .ok()
                .map(|(_, changed)| !changed)
        })
        .unwrap_or(false);
    let (config_format, config_snippet) = match client {
        AgentClient::Codex => (
            "toml".to_string(),
            format!(
                "[mcp_servers.aiproxy]\ncommand = {}\nargs = [\"--data-dir\", {}]\n",
                toml_string(&command),
                toml_string(&data_dir)
            ),
        ),
        AgentClient::Claude => (
            "json".to_string(),
            serde_json::to_string_pretty(&json!({
                "mcpServers": {
                    "aiproxy": {
                        "type": "stdio",
                        "command": command,
                        "args": ["--data-dir", data_dir],
                    }
                }
            }))
            .map_err(|error| app_error(ERR_INTERNAL, format!("serialize Agent config: {error}")))?,
        ),
        AgentClient::Cursor | AgentClient::Antigravity => (
            "json".to_string(),
            serde_json::to_string_pretty(&json!({
                "mcpServers": {
                    "aiproxy": {
                        "command": command,
                        "args": ["--data-dir", data_dir],
                    }
                }
            }))
            .map_err(|error| app_error(ERR_INTERNAL, format!("serialize Agent config: {error}")))?,
        ),
        AgentClient::DeepSeekHarness => (
            "yaml".to_string(),
            deepseek_harness_patch_block(&command, &data_dir, "\n"),
        ),
    };

    Ok(AgentClientInfo {
        client,
        config_path: config_path.display().to_string(),
        config_exists: config_path.is_file(),
        config_installed,
        skill_path: skill_path.display().to_string(),
        skill_installed: skill_is_current(skill_contents.as_deref()),
        skill_managed: skill_contents.as_deref().is_some_and(is_managed_skill),
        skill_version: skill_contents.as_deref().and_then(skill_version),
        bundled_skill_version: AGENT_SKILL_VERSION.to_string(),
        config_format,
        config_snippet,
    })
}

fn config_path(client: AgentClient) -> Result<PathBuf, String> {
    match client {
        AgentClient::Codex => Ok(codex_home()?.join("config.toml")),
        AgentClient::Claude => claude_config_path(),
        AgentClient::Cursor => Ok(home_dir()?.join(".cursor").join("mcp.json")),
        AgentClient::Antigravity => antigravity_config_path(),
        AgentClient::DeepSeekHarness => Ok(deepseek_harness_home()?.join("cordis.patch.yml")),
    }
}

fn render_client_config(
    client: AgentClient,
    existing: Option<&str>,
    command: &str,
    data_dir: &str,
) -> Result<(String, bool), String> {
    match client {
        AgentClient::Codex => merge_codex_config(existing.unwrap_or_default(), command, data_dir),
        AgentClient::Claude => merge_json_config(
            existing.unwrap_or_default(),
            command,
            data_dir,
            Some("stdio"),
        ),
        AgentClient::Cursor | AgentClient::Antigravity => {
            merge_json_config(existing.unwrap_or_default(), command, data_dir, None)
        }
        AgentClient::DeepSeekHarness => {
            merge_deepseek_harness_config(existing.unwrap_or_default(), command, data_dir)
        }
    }
}

fn merge_codex_config(
    existing: &str,
    command: &str,
    data_dir: &str,
) -> Result<(String, bool), String> {
    let mut document = if existing.trim().is_empty() {
        DocumentMut::new()
    } else {
        existing.parse::<DocumentMut>().map_err(|error| {
            app_error(
                ERR_INVALID_INPUT,
                format!("parse Codex config.toml: {error}"),
            )
        })?
    };

    let servers_item = document
        .as_table_mut()
        .entry("mcp_servers")
        .or_insert(Item::Table(Table::new()));
    let servers = servers_item.as_table_mut().ok_or_else(|| {
        app_error(
            ERR_INVALID_INPUT,
            "Codex config.toml has a non-table mcp_servers value",
        )
    })?;
    let server_item = servers
        .entry("aiproxy")
        .or_insert(Item::Table(Table::new()));
    let server = server_item.as_table_mut().ok_or_else(|| {
        app_error(
            ERR_INVALID_INPUT,
            "Codex config.toml has a non-table mcp_servers.aiproxy value",
        )
    })?;

    let already_configured = server.get("command").and_then(Item::as_str) == Some(command)
        && server
            .get("args")
            .and_then(Item::as_array)
            .is_some_and(|args| {
                args.len() == 2
                    && args.get(0).and_then(toml_edit::Value::as_str) == Some("--data-dir")
                    && args.get(1).and_then(toml_edit::Value::as_str) == Some(data_dir)
            });
    if already_configured {
        return Ok((existing.to_string(), false));
    }

    server.insert("command", value(command));
    let mut args = Array::new();
    args.push("--data-dir");
    args.push(data_dir);
    server.insert("args", value(args));

    let mut rendered = document.to_string();
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok((rendered, true))
}

fn merge_json_config(
    existing: &str,
    command: &str,
    data_dir: &str,
    server_type: Option<&str>,
) -> Result<(String, bool), String> {
    let mut root: Value = if existing.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(existing).map_err(|error| {
            app_error(
                ERR_INVALID_INPUT,
                format!("parse Agent client JSON configuration: {error}"),
            )
        })?
    };
    let before = root.clone();
    let object = root.as_object_mut().ok_or_else(|| {
        app_error(
            ERR_INVALID_INPUT,
            "Agent client configuration root must be a JSON object",
        )
    })?;
    let servers = object
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            app_error(
                ERR_INVALID_INPUT,
                "Agent client configuration mcpServers must be a JSON object",
            )
        })?;
    let server = servers
        .entry("aiproxy")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            app_error(
                ERR_INVALID_INPUT,
                "Agent client configuration mcpServers.aiproxy must be a JSON object",
            )
        })?;
    server.insert("command".to_string(), Value::String(command.to_string()));
    server.insert("args".to_string(), json!(["--data-dir", data_dir]));
    match server_type {
        Some(server_type) => {
            server.insert("type".to_string(), Value::String(server_type.to_string()));
        }
        None => {
            server.remove("type");
        }
    }

    if root == before {
        return Ok((existing.to_string(), false));
    }
    let mut rendered = serde_json::to_string_pretty(&root).map_err(|error| {
        app_error(
            ERR_INTERNAL,
            format!("serialize Agent client configuration: {error}"),
        )
    })?;
    rendered.push('\n');
    Ok((rendered, true))
}

fn merge_deepseek_harness_config(
    existing: &str,
    command: &str,
    data_dir: &str,
) -> Result<(String, bool), String> {
    let eol = if existing.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let block = deepseek_harness_patch_block(command, data_dir, eol);
    if let Some((start, end)) = find_managed_deepseek_harness_block(existing)? {
        let mut rendered = String::with_capacity(existing.len() - (end - start) + block.len());
        rendered.push_str(&existing[..start]);
        rendered.push_str(&block);
        rendered.push_str(&existing[end..]);
        validate_deepseek_harness_patch(&rendered)?;
        let root = parse_deepseek_harness_patch(&rendered)?.unwrap_or(serde_yaml_ng::Value::Null);
        if deepseek_harness_aiproxy_count(&root) > 1 {
            return Err(deepseek_harness_unmanaged_conflict());
        }
        if rendered == existing {
            return Ok((existing.to_string(), false));
        }
        return Ok((rendered, true));
    }

    let root = parse_deepseek_harness_patch(existing)?;
    if let Some(root) = root.as_ref() {
        if deepseek_harness_aiproxy_count(root) > 0 {
            return Err(deepseek_harness_unmanaged_conflict());
        }
        // An explicit empty sequence is valid user content, but appending a second
        // root node would make the file invalid. Preserve comments and replace it
        // with the managed insert block.
        if root.as_sequence().is_some_and(|entries| entries.is_empty()) {
            let mut rendered = String::new();
            for line in existing.lines() {
                let trimmed = line.trim_start();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    rendered.push_str(line);
                    rendered.push_str(eol);
                }
            }
            rendered.push_str(&block);
            validate_deepseek_harness_patch(&rendered)?;
            return Ok((rendered, true));
        }
    }

    let mut rendered = existing.to_string();
    if !rendered.is_empty() && !rendered.ends_with('\n') {
        rendered.push_str(eol);
    }
    rendered.push_str(&block);
    validate_deepseek_harness_patch(&rendered)?;
    Ok((rendered, true))
}

fn strip_deepseek_harness_config(existing: &str) -> Result<(String, bool), String> {
    let Some((start, end)) = find_managed_deepseek_harness_block(existing)? else {
        return Ok((existing.to_string(), false));
    };
    let mut rendered = String::with_capacity(existing.len() - (end - start));
    rendered.push_str(&existing[..start]);
    rendered.push_str(&existing[end..]);
    validate_deepseek_harness_patch(&rendered)?;
    Ok((rendered, true))
}

fn parse_deepseek_harness_patch(existing: &str) -> Result<Option<serde_yaml_ng::Value>, String> {
    let has_content = existing.lines().any(|line| {
        let trimmed = line.trim_start();
        !trimmed.is_empty() && !trimmed.starts_with('#')
    });
    if !has_content {
        return Ok(None);
    }
    let root: serde_yaml_ng::Value = serde_yaml_ng::from_str(existing).map_err(|error| {
        app_error(
            ERR_INVALID_INPUT,
            format!("parse DeepSeek Harness cordis.patch.yml: {error}"),
        )
    })?;
    if !root.is_sequence() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "DeepSeek Harness cordis.patch.yml root must be a YAML sequence",
        ));
    }
    Ok(Some(root))
}

fn validate_deepseek_harness_patch(existing: &str) -> Result<(), String> {
    parse_deepseek_harness_patch(existing).map(|_| ())
}

fn find_managed_deepseek_harness_block(existing: &str) -> Result<Option<(usize, usize)>, String> {
    let starts = marker_line_positions(existing, DEEPSEEK_HARNESS_MCP_MARKER_START);
    let ends = marker_line_positions(existing, DEEPSEEK_HARNESS_MCP_MARKER_END);
    if starts.is_empty() && ends.is_empty() {
        return Ok(None);
    }
    if starts.len() != 1 || ends.len() != 1 || starts[0].0 >= ends[0].0 {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "DeepSeek Harness cordis.patch.yml has unbalanced AIProxy MCP markers",
        ));
    }
    Ok(Some((starts[0].0, ends[0].1)))
}

fn marker_line_positions(existing: &str, marker: &str) -> Vec<(usize, usize)> {
    let mut positions = Vec::new();
    let mut offset = 0;
    for line in existing.split_inclusive('\n') {
        let without_newline = line.strip_suffix('\n').unwrap_or(line);
        let without_carriage_return = without_newline
            .strip_suffix('\r')
            .unwrap_or(without_newline);
        if without_carriage_return == marker {
            positions.push((offset, offset + line.len()));
        }
        offset += line.len();
    }
    positions
}

fn deepseek_harness_patch_block(command: &str, data_dir: &str, eol: &str) -> String {
    let lines = [
        DEEPSEEK_HARNESS_MCP_MARKER_START.to_string(),
        "- insert:".to_string(),
        format!("    - id: {DEEPSEEK_HARNESS_MCP_ID}"),
        format!("      name: '{DEEPSEEK_HARNESS_MCP_PLUGIN}'"),
        "      config:".to_string(),
        format!("        serverName: {DEEPSEEK_HARNESS_MCP_SERVER_NAME}"),
        "        transport: stdio".to_string(),
        format!("        command: {}", yaml_single_quoted(command)),
        "        args:".to_string(),
        "          - '--data-dir'".to_string(),
        format!("          - {}", yaml_single_quoted(data_dir)),
        DEEPSEEK_HARNESS_MCP_MARKER_END.to_string(),
    ];
    format!("{}{}", lines.join(eol), eol)
}

fn yaml_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn deepseek_harness_aiproxy_count(root: &serde_yaml_ng::Value) -> usize {
    let Some(entries) = root.as_sequence() else {
        return 0;
    };
    entries
        .iter()
        .map(|entry| {
            let direct_id = usize::from(
                entry.get("id").and_then(serde_yaml_ng::Value::as_str)
                    == Some(DEEPSEEK_HARNESS_MCP_ID),
            );
            let inserted = entry
                .get("insert")
                .and_then(serde_yaml_ng::Value::as_sequence)
                .map_or(0, |rows| {
                    rows.iter()
                        .filter(|row| is_deepseek_harness_aiproxy_row(row))
                        .count()
                });
            direct_id + inserted
        })
        .sum()
}

fn deepseek_harness_unmanaged_conflict() -> String {
    app_error(
        ERR_INVALID_INPUT,
        "DeepSeek Harness cordis.patch.yml already contains an unmanaged aiproxy MCP server; remove that entry before connecting",
    )
}

fn is_deepseek_harness_aiproxy_row(row: &serde_yaml_ng::Value) -> bool {
    if row.get("id").and_then(serde_yaml_ng::Value::as_str) == Some(DEEPSEEK_HARNESS_MCP_ID) {
        return true;
    }
    row.get("name").and_then(serde_yaml_ng::Value::as_str) == Some(DEEPSEEK_HARNESS_MCP_PLUGIN)
        && row
            .get("config")
            .and_then(|config| config.get("serverName"))
            .and_then(serde_yaml_ng::Value::as_str)
            == Some(DEEPSEEK_HARNESS_MCP_SERVER_NAME)
}

fn next_backup_path(path: &Path) -> PathBuf {
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
    let mut file_name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    file_name.push(format!(".aiproxy-backup-{timestamp}"));
    path.with_file_name(file_name)
}

fn write_private_file_atomic(path: &Path, contents: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("create Agent client configuration directory: {error}"),
            )
        })?;
    }
    let mut file_name = path
        .file_name()
        .ok_or_else(|| app_error(ERR_INVALID_INPUT, "invalid Agent client configuration path"))?
        .to_os_string();
    file_name.push(format!(".tmp-{}", std::process::id()));
    let temp_path = path.with_file_name(file_name);

    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temp_path)?;
        file.write_all(contents)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o600))?;
        }
        replace_file(&temp_path, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result.map_err(|error| {
        app_error(
            ERR_INTERNAL,
            format!(
                "write Agent client configuration at {}: {error}",
                path.display()
            ),
        )
    })
}

fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(error) if cfg!(windows) && to.exists() => {
            std::fs::remove_file(to)?;
            std::fs::rename(from, to).map_err(|_| error)
        }
        Err(error) => Err(error),
    }
}

fn skill_path(client: AgentClient) -> Result<PathBuf, String> {
    let base = match client {
        AgentClient::Codex => codex_home()?,
        AgentClient::Claude => claude_home()?,
        AgentClient::Cursor => home_dir()?.join(".cursor"),
        AgentClient::Antigravity => home_dir()?.join(".gemini").join("config"),
        AgentClient::DeepSeekHarness => deepseek_harness_home()?,
    };
    Ok(base.join("skills").join("aiproxy").join("SKILL.md"))
}

fn antigravity_config_path() -> Result<PathBuf, String> {
    Ok(home_dir()?
        .join(".gemini")
        .join("config")
        .join("mcp_config.json"))
}

fn deepseek_harness_home() -> Result<PathBuf, String> {
    let configured = std::env::var_os("DSH_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    Ok(deepseek_harness_home_for(configured, &home_dir()?))
}

fn deepseek_harness_home_for(home_override: Option<PathBuf>, home: &Path) -> PathBuf {
    home_override.unwrap_or_else(|| home.join(".dsh"))
}

fn codex_home() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("CODEX_HOME") {
        return Ok(PathBuf::from(path));
    }
    Ok(home_dir()?.join(".codex"))
}

fn claude_home() -> Result<PathBuf, String> {
    Ok(claude_home_for(
        std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from),
        &home_dir()?,
    ))
}

fn claude_config_path() -> Result<PathBuf, String> {
    Ok(claude_config_path_for(
        std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from),
        &home_dir()?,
    ))
}

fn claude_home_for(config_dir: Option<PathBuf>, home: &Path) -> PathBuf {
    config_dir.unwrap_or_else(|| home.join(".claude"))
}

fn claude_config_path_for(config_dir: Option<PathBuf>, home: &Path) -> PathBuf {
    config_dir
        .map(|path| path.join(".claude.json"))
        .unwrap_or_else(|| home.join(".claude.json"))
}

fn home_dir() -> Result<PathBuf, String> {
    dirs::home_dir().ok_or_else(|| app_error(ERR_INTERNAL, "resolve user home directory"))
}

fn is_managed_skill(contents: &str) -> bool {
    contents.contains(SKILL_MARKER)
}

/// Read `version:` from the YAML frontmatter of an installed Skill.
fn skill_version(contents: &str) -> Option<String> {
    let mut in_frontmatter = false;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed == "---" {
            if in_frontmatter {
                break;
            }
            in_frontmatter = true;
            continue;
        }
        if !in_frontmatter {
            continue;
        }
        if let Some(value) = trimmed.strip_prefix("version:") {
            let value = value.trim().trim_matches('"').trim_matches('\'');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn skill_is_current(contents: Option<&str>) -> bool {
    contents == Some(SKILL_CONTENT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ManagedSkillSyncOutcome {
    Missing,
    Current,
    Updated,
    SkippedUnmanaged,
    SkippedNewer,
}

/// Keep installed AIProxy-managed Skills aligned with the bundled version.
/// Missing files and custom Skills are intentionally left untouched.
pub fn auto_update_managed_agent_skills() {
    for client in [
        AgentClient::Codex,
        AgentClient::Claude,
        AgentClient::Cursor,
        AgentClient::Antigravity,
        AgentClient::DeepSeekHarness,
    ] {
        let path = match skill_path(client) {
            Ok(path) => path,
            Err(error) => {
                tracing::warn!(
                    component = "desktop.agent_access",
                    event = "agent_skill_auto_update_path_failed",
                    client = ?client,
                    error = %error,
                    "agent_skill_auto_update_path_failed"
                );
                continue;
            }
        };

        match sync_managed_skill_at(&path) {
            Ok(ManagedSkillSyncOutcome::Updated) => {
                tracing::info!(
                    component = "desktop.agent_access",
                    event = "agent_skill_auto_updated",
                    client = ?client,
                    path = %path.display(),
                    bundled_version = AGENT_SKILL_VERSION,
                    "agent_skill_auto_updated"
                );
            }
            Ok(ManagedSkillSyncOutcome::SkippedNewer) => {
                tracing::info!(
                    component = "desktop.agent_access",
                    event = "agent_skill_auto_update_skipped_newer",
                    client = ?client,
                    path = %path.display(),
                    bundled_version = AGENT_SKILL_VERSION,
                    "agent_skill_auto_update_skipped_newer"
                );
            }
            Ok(
                ManagedSkillSyncOutcome::Missing
                | ManagedSkillSyncOutcome::Current
                | ManagedSkillSyncOutcome::SkippedUnmanaged,
            ) => {}
            Err(error) => {
                tracing::warn!(
                    component = "desktop.agent_access",
                    event = "agent_skill_auto_update_failed",
                    client = ?client,
                    path = %path.display(),
                    error = %error,
                    "agent_skill_auto_update_failed"
                );
            }
        }
    }
}

fn sync_managed_skill_at(path: &Path) -> Result<ManagedSkillSyncOutcome, String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManagedSkillSyncOutcome::Missing)
        }
        Err(error) => {
            return Err(app_error(
                ERR_INTERNAL,
                format!("read Agent Skill at {}: {error}", path.display()),
            ))
        }
    };

    if existing == SKILL_CONTENT {
        return Ok(ManagedSkillSyncOutcome::Current);
    }
    if !is_managed_skill(&existing) {
        return Ok(ManagedSkillSyncOutcome::SkippedUnmanaged);
    }
    if installed_skill_is_newer(&existing) {
        return Ok(ManagedSkillSyncOutcome::SkippedNewer);
    }

    write_skill_file(path, SKILL_CONTENT.as_bytes()).map_err(|error| {
        app_error(
            ERR_INTERNAL,
            format!("auto-update Agent Skill at {}: {error}", path.display()),
        )
    })?;
    Ok(ManagedSkillSyncOutcome::Updated)
}

fn installed_skill_is_newer(existing: &str) -> bool {
    let Some(installed) = skill_version(existing).and_then(|value| parse_skill_version(&value))
    else {
        return false;
    };
    let Some(bundled) = parse_skill_version(AGENT_SKILL_VERSION) else {
        return false;
    };
    installed > bundled
}

fn parse_skill_version(value: &str) -> Option<Vec<u64>> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let mut parts = value
        .split('.')
        .map(|part| part.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    while parts.len() > 1 && parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

fn write_skill_file(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file_name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid skill path"))?
        .to_os_string();
    file_name.push(format!(".tmp-{}", std::process::id()));
    let temp_path = path.with_file_name(file_name);
    std::fs::write(&temp_path, contents)?;
    match std::fs::rename(&temp_path, path) {
        Ok(()) => Ok(()),
        Err(error) if cfg!(windows) && path.exists() => {
            std::fs::remove_file(path)?;
            std::fs::rename(&temp_path, path).map_err(|_| error)
        }
        Err(error) => {
            let _ = std::fs::remove_file(&temp_path);
            Err(error)
        }
    }
}

fn toml_string(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deepseek_harness_aiproxy_rows(root: &serde_yaml_ng::Value) -> Vec<&serde_yaml_ng::Value> {
        root.as_sequence()
            .unwrap()
            .iter()
            .filter_map(|entry| entry.get("insert"))
            .filter_map(serde_yaml_ng::Value::as_sequence)
            .flatten()
            .filter(|row| is_deepseek_harness_aiproxy_row(row))
            .collect()
    }

    #[test]
    fn client_identifiers_match_the_shared_contract() {
        let cases = [
            (AgentClient::Codex, "codex"),
            (AgentClient::Claude, "claude"),
            (AgentClient::Cursor, "cursor"),
            (AgentClient::Antigravity, "antigravity"),
            (AgentClient::DeepSeekHarness, "deepseekHarness"),
        ];

        for (client, expected) in cases {
            let serialized = serde_json::to_string(&client).unwrap();
            assert_eq!(serialized, format!("\"{expected}\""));
            let round_trip: AgentClient = serde_json::from_str(&serialized).unwrap();
            assert_eq!(round_trip, client);

            let input: InstallAgentClientConfigInput =
                serde_json::from_value(json!({ "client": expected })).unwrap();
            assert_eq!(input.client, client);
        }
    }

    #[test]
    fn capture_cli_is_resolved_next_to_the_desktop_binary() {
        let dir = tempfile::tempdir().unwrap();
        let desktop = dir.path().join("AIProxy");
        let cli = dir.path().join(if cfg!(windows) {
            "aiproxy-capture.exe"
        } else {
            "aiproxy-capture"
        });
        std::fs::write(&cli, b"").unwrap();

        let resolved = bundled_binary_next_to(&desktop, "aiproxy-capture");

        assert!(resolved.available);
        assert_eq!(resolved.path, Some(cli));
    }

    #[test]
    fn bundled_mcp_does_not_stand_in_for_a_missing_capture_cli() {
        let dir = tempfile::tempdir().unwrap();
        let desktop = dir.path().join("AIProxy");
        let mcp = dir
            .path()
            .join(format!("aiproxy-mcp{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(mcp, b"").unwrap();

        let resolved = bundled_binary_next_to(&desktop, "aiproxy-capture");

        assert!(!resolved.available);
        assert!(resolved.error.unwrap().contains("aiproxy-capture"));
    }

    #[test]
    fn config_snippets_escape_paths_and_use_stdio() {
        let path = Path::new("/tmp/AI Proxy/aiproxy-mcp");
        let data_dir = Path::new("/tmp/AI Proxy/data");
        let codex = client_info(AgentClient::Codex, Some(path), data_dir).unwrap();
        assert!(codex.config_snippet.contains("[mcp_servers.aiproxy]"));
        assert!(codex.config_snippet.contains("--data-dir"));

        let cursor = client_info(AgentClient::Cursor, Some(path), data_dir).unwrap();
        let parsed: Value = serde_json::from_str(&cursor.config_snippet).unwrap();
        assert_eq!(
            parsed["mcpServers"]["aiproxy"]["command"],
            path.display().to_string()
        );
        assert!(parsed["mcpServers"]["aiproxy"].get("type").is_none());
    }

    #[test]
    fn additional_official_client_snippets_use_their_current_formats() {
        let path = Path::new(r"C:\Program Files\AI Proxy\aiproxy-mcp.exe");
        let data_dir = Path::new(r"C:\Users\dev\AI Proxy Data");

        let antigravity = client_info(AgentClient::Antigravity, Some(path), data_dir).unwrap();
        assert_eq!(antigravity.config_format, "json");
        let parsed: Value = serde_json::from_str(&antigravity.config_snippet).unwrap();
        assert_eq!(
            parsed["mcpServers"]["aiproxy"]["command"],
            path.display().to_string()
        );
        assert_eq!(
            parsed["mcpServers"]["aiproxy"]["args"],
            json!(["--data-dir", data_dir.display().to_string()])
        );
        assert!(parsed["mcpServers"]["aiproxy"].get("type").is_none());

        let harness = client_info(AgentClient::DeepSeekHarness, Some(path), data_dir).unwrap();
        assert_eq!(harness.config_format, "yaml");
        let root: serde_yaml_ng::Value = serde_yaml_ng::from_str(&harness.config_snippet).unwrap();
        let row = deepseek_harness_aiproxy_rows(&root)[0];
        assert_eq!(
            row.get("id").and_then(serde_yaml_ng::Value::as_str),
            Some(DEEPSEEK_HARNESS_MCP_ID)
        );
        assert_eq!(
            row.get("name").and_then(serde_yaml_ng::Value::as_str),
            Some(DEEPSEEK_HARNESS_MCP_PLUGIN)
        );
        let config = row.get("config").unwrap();
        assert_eq!(
            config
                .get("serverName")
                .and_then(serde_yaml_ng::Value::as_str),
            Some("aiproxy")
        );
        assert_eq!(
            config
                .get("transport")
                .and_then(serde_yaml_ng::Value::as_str),
            Some("stdio")
        );
        assert_eq!(
            config.get("command").and_then(serde_yaml_ng::Value::as_str),
            Some(path.display().to_string().as_str())
        );
        let args = config
            .get("args")
            .and_then(serde_yaml_ng::Value::as_sequence)
            .unwrap();
        assert_eq!(
            args.iter()
                .map(|value| value.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["--data-dir", data_dir.display().to_string().as_str()]
        );
    }

    #[test]
    fn windows_style_toml_paths_are_escaped() {
        assert_eq!(
            toml_string(r"C:\Users\dev\aiproxy-mcp.exe"),
            r#""C:\\Users\\dev\\aiproxy-mcp.exe""#
        );
    }

    #[test]
    fn claude_paths_respect_config_dir_override() {
        let home = Path::new("/home/dev");
        assert_eq!(
            claude_home_for(None, home),
            PathBuf::from("/home/dev/.claude")
        );
        assert_eq!(
            claude_home_for(Some(PathBuf::from("/tmp/claude-work")), home),
            PathBuf::from("/tmp/claude-work")
        );
        assert_eq!(
            claude_config_path_for(None, home),
            PathBuf::from("/home/dev/.claude.json")
        );
        assert_eq!(
            claude_config_path_for(Some(PathBuf::from("/tmp/claude-work")), home),
            PathBuf::from("/tmp/claude-work/.claude.json")
        );
    }

    #[test]
    fn deepseek_harness_paths_respect_dsh_home_override() {
        let home = Path::new("/home/dev");
        assert_eq!(
            deepseek_harness_home_for(None, home),
            PathBuf::from("/home/dev/.dsh")
        );
        assert_eq!(
            deepseek_harness_home_for(Some(PathBuf::from("/tmp/dsh-profile")), home),
            PathBuf::from("/tmp/dsh-profile")
        );
    }

    #[test]
    fn skill_marker_detects_managed_content() {
        assert!(is_managed_skill(SKILL_CONTENT));
        assert!(!is_managed_skill("# my custom skill"));
    }

    #[test]
    fn skill_version_is_read_from_frontmatter() {
        assert_eq!(
            skill_version(SKILL_CONTENT).as_deref(),
            Some(AGENT_SKILL_VERSION)
        );
        assert_eq!(
            skill_version("---\nname: aiproxy\nversion: 9.9\n---\nbody"),
            Some("9.9".to_string())
        );
        assert_eq!(skill_version("# no frontmatter"), None);
    }

    #[test]
    fn skill_declares_protobuf_schema_and_headless_limitation() {
        assert!(SKILL_CONTENT.contains("mcpSchemaMin: 4.2"));
        assert!(SKILL_CONTENT.contains("decode_session_protobuf"));
        assert!(SKILL_CONTENT.contains("list_protobuf_descriptors"));
        assert!(SKILL_CONTENT.contains("FEATURE_NOT_AVAILABLE"));
    }

    #[test]
    fn skill_installation_requires_current_content() {
        assert!(skill_is_current(Some(SKILL_CONTENT)));
        assert!(!skill_is_current(Some("# my custom skill")));
        assert!(!skill_is_current(None));
    }

    #[test]
    fn managed_skill_auto_updates_older_managed_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("skills/aiproxy/SKILL.md");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "---\nname: aiproxy\nversion: 3.0\n---\n<!-- aiproxy-managed-skill: v1 -->\nold\n",
        )
        .unwrap();

        assert_eq!(
            sync_managed_skill_at(&path).unwrap(),
            ManagedSkillSyncOutcome::Updated
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SKILL_CONTENT);
    }

    #[test]
    fn managed_skill_auto_update_leaves_missing_and_custom_files_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing/SKILL.md");
        assert_eq!(
            sync_managed_skill_at(&missing).unwrap(),
            ManagedSkillSyncOutcome::Missing
        );
        assert!(!missing.exists());

        let custom = dir.path().join("custom/SKILL.md");
        std::fs::create_dir_all(custom.parent().unwrap()).unwrap();
        let custom_content = "# my custom skill\n";
        std::fs::write(&custom, custom_content).unwrap();
        assert_eq!(
            sync_managed_skill_at(&custom).unwrap(),
            ManagedSkillSyncOutcome::SkippedUnmanaged
        );
        assert_eq!(std::fs::read_to_string(&custom).unwrap(), custom_content);
    }

    #[test]
    fn managed_skill_auto_update_does_not_downgrade_newer_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("SKILL.md");
        let newer =
            "---\nname: aiproxy\nversion: 99.0\n---\n<!-- aiproxy-managed-skill: v1 -->\nnewer\n";
        std::fs::write(&path, newer).unwrap();

        assert_eq!(
            sync_managed_skill_at(&path).unwrap(),
            ManagedSkillSyncOutcome::SkippedNewer
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn skill_versions_compare_numerically() {
        assert!(parse_skill_version("3.10").unwrap() > parse_skill_version("3.4").unwrap());
        assert_eq!(
            parse_skill_version("3.4.0").unwrap(),
            parse_skill_version("3.4").unwrap()
        );
        assert!(parse_skill_version("not-a-version").is_none());
    }

    #[test]
    fn codex_config_merge_preserves_other_sections_and_is_idempotent() {
        let existing = r#"model = "gpt-5"

# keep this comment
[mcp_servers.other]
command = "other-mcp"
"#;
        let (rendered, changed) =
            merge_codex_config(existing, "/tmp/aiproxy-mcp", "/tmp/aiproxy-data").unwrap();
        assert!(changed);
        assert!(rendered.contains("model = \"gpt-5\""));
        assert!(rendered.contains("# keep this comment"));
        assert!(rendered.contains("[mcp_servers.other]"));
        assert!(rendered.contains("[mcp_servers.aiproxy]"));
        assert!(rendered.contains("--data-dir"));

        let (again, changed) =
            merge_codex_config(&rendered, "/tmp/aiproxy-mcp", "/tmp/aiproxy-data").unwrap();
        assert!(!changed);
        assert_eq!(again, rendered);
    }

    #[test]
    fn codex_config_merge_updates_existing_server_without_dropping_extra_keys() {
        let existing = r#"[mcp_servers.aiproxy]
command = "old"
args = []
env = { RUST_LOG = "info" }
"#;
        let (rendered, changed) =
            merge_codex_config(existing, "/tmp/aiproxy-mcp", "/tmp/aiproxy-data").unwrap();
        assert!(changed);
        assert!(rendered.contains("/tmp/aiproxy-mcp"));
        assert!(rendered.contains("RUST_LOG = \"info\""));
    }

    #[test]
    fn json_config_merge_preserves_other_servers_and_fields() {
        let existing = r#"{
  "mcpServers": {
    "other": { "command": "other-mcp" },
    "aiproxy": { "command": "old", "args": [], "env": { "A": "B" } }
  }
}"#;
        let (cursor, changed) =
            merge_json_config(existing, "/tmp/aiproxy-mcp", "/tmp/aiproxy-data", None).unwrap();
        assert!(changed);
        assert!(cursor.contains("other-mcp"));
        assert!(cursor.contains("\"A\": \"B\""));
        assert!(!cursor.contains("\"type\""));

        let (claude, _) = merge_json_config(
            &cursor,
            "/tmp/aiproxy-mcp",
            "/tmp/aiproxy-data",
            Some("stdio"),
        )
        .unwrap();
        let parsed: Value = serde_json::from_str(&claude).unwrap();
        assert_eq!(parsed["mcpServers"]["aiproxy"]["type"], "stdio");
        assert_eq!(parsed["mcpServers"]["aiproxy"]["env"]["A"], "B");
    }

    #[test]
    fn deepseek_harness_merge_preserves_patches_comments_and_is_idempotent() {
        let existing = concat!(
            "# Keep this profile comment.\n",
            "- id: ui-chat\n",
            "  name: \"@deepseek-ai/dsh-client-ui-chat\"\n",
            "  config:\n",
            "    enabled: true\n",
            "- insert:\n",
            "    - id: mcp-other\n",
            "      name: '@deepseek-ai/dsh-mcp-client'\n",
            "      config:\n",
            "        serverName: other\n",
            "        transport: stdio\n",
            "        command: 'other-mcp'\n",
            "        env:\n",
            "          TOKEN: !!js process.env.TOKEN\n",
        );
        let (rendered, changed) = merge_deepseek_harness_config(
            existing,
            r"C:\Users\O'Brien\AI Proxy\aiproxy-mcp.exe",
            r"C:\Users\O'Brien\AI Proxy Data",
        )
        .unwrap();
        assert!(changed);
        assert!(rendered.starts_with(existing));
        assert!(rendered.contains("# Keep this profile comment."));
        assert!(rendered.contains("TOKEN: !!js process.env.TOKEN"));

        let root: serde_yaml_ng::Value = serde_yaml_ng::from_str(&rendered).unwrap();
        assert_eq!(root.as_sequence().unwrap().len(), 3);
        let rows = deepseek_harness_aiproxy_rows(&root);
        assert_eq!(rows.len(), 1);
        let config = rows[0].get("config").unwrap();
        assert_eq!(
            config.get("command").and_then(serde_yaml_ng::Value::as_str),
            Some(r"C:\Users\O'Brien\AI Proxy\aiproxy-mcp.exe")
        );
        let args = config
            .get("args")
            .and_then(serde_yaml_ng::Value::as_sequence)
            .unwrap();
        assert_eq!(
            args.iter()
                .map(|value| value.as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["--data-dir", r"C:\Users\O'Brien\AI Proxy Data"]
        );

        let (again, changed) = merge_deepseek_harness_config(
            &rendered,
            r"C:\Users\O'Brien\AI Proxy\aiproxy-mcp.exe",
            r"C:\Users\O'Brien\AI Proxy Data",
        )
        .unwrap();
        assert!(!changed);
        assert_eq!(again, rendered);
    }

    #[test]
    fn deepseek_harness_merge_updates_only_the_managed_block() {
        let existing = "# user patch\n- id: ui-chat\n  config:\n    enabled: true\n";
        let (first, _) =
            merge_deepseek_harness_config(existing, "/old/aiproxy-mcp", "/old/data").unwrap();
        let (updated, changed) =
            merge_deepseek_harness_config(&first, "/new/aiproxy-mcp", "/new/data").unwrap();
        assert!(changed);
        assert!(!updated.contains("/old/aiproxy-mcp"));
        assert!(!updated.contains("/old/data"));
        assert!(updated.contains("- id: ui-chat\n  config:\n    enabled: true\n"));
        assert_eq!(
            updated.matches(DEEPSEEK_HARNESS_MCP_MARKER_START).count(),
            1
        );

        let root: serde_yaml_ng::Value = serde_yaml_ng::from_str(&updated).unwrap();
        let row = deepseek_harness_aiproxy_rows(&root)[0];
        let config = row.get("config").unwrap();
        assert_eq!(
            config.get("command").and_then(serde_yaml_ng::Value::as_str),
            Some("/new/aiproxy-mcp")
        );
    }

    #[test]
    fn deepseek_harness_removal_preserves_user_patches_and_is_idempotent() {
        let existing = "# user patch\n- id: ui-chat\n  config:\n    enabled: true\n";
        let (merged, _) =
            merge_deepseek_harness_config(existing, "/opt/aiproxy-mcp", "/tmp/data").unwrap();
        let (removed, changed) = strip_deepseek_harness_config(&merged).unwrap();
        assert!(changed);
        assert_eq!(removed, existing);
        let (again, changed) = strip_deepseek_harness_config(&removed).unwrap();
        assert!(!changed);
        assert_eq!(again, removed);
    }

    #[test]
    fn deepseek_harness_merge_rejects_invalid_or_unmanaged_aiproxy_entries() {
        let unmanaged = concat!(
            "- insert:\n",
            "    - id: mcp-aiproxy\n",
            "      name: '@deepseek-ai/dsh-mcp-client'\n",
            "      config:\n",
            "        serverName: aiproxy\n",
            "        transport: stdio\n",
            "        command: '/tmp/user-managed'\n",
        );
        let error =
            merge_deepseek_harness_config(unmanaged, "/opt/aiproxy-mcp", "/tmp/data").unwrap_err();
        assert!(error.contains("unmanaged aiproxy"));

        let (managed, _) =
            merge_deepseek_harness_config("- id: ui-chat\n", "/opt/aiproxy-mcp", "/tmp/data")
                .unwrap();
        let with_manual_duplicate = format!("{managed}{unmanaged}");
        let error =
            merge_deepseek_harness_config(&with_manual_duplicate, "/opt/aiproxy-mcp", "/tmp/data")
                .unwrap_err();
        assert!(error.contains("unmanaged aiproxy"));

        let error = merge_deepseek_harness_config("not: [valid", "/opt/aiproxy-mcp", "/tmp/data")
            .unwrap_err();
        assert!(error.contains("cordis.patch.yml"));
        let error =
            merge_deepseek_harness_config("mcpServers: {}\n", "/opt/aiproxy-mcp", "/tmp/data")
                .unwrap_err();
        assert!(error.contains("YAML sequence"));
    }

    #[test]
    fn deepseek_harness_merge_preserves_crlf_and_handles_comments_only_files() {
        let existing = "# user patch\r\n- id: ui-chat\r\n  config:\r\n    enabled: true\r\n";
        let (merged, _) =
            merge_deepseek_harness_config(existing, "/opt/aiproxy-mcp", "/tmp/data").unwrap();
        assert!(merged.starts_with(existing));
        assert!(merged.ends_with("\r\n"));
        let (again, changed) =
            merge_deepseek_harness_config(&merged, "/opt/aiproxy-mcp", "/tmp/data").unwrap();
        assert!(!changed);
        assert_eq!(again, merged);

        let (comments_only, changed) = merge_deepseek_harness_config(
            "# no MCP servers yet\n",
            "/opt/aiproxy-mcp",
            "/tmp/data",
        )
        .unwrap();
        assert!(changed);
        assert!(comments_only.starts_with("# no MCP servers yet\n"));
        serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&comments_only).unwrap();

        let (empty_sequence, changed) = merge_deepseek_harness_config(
            "# no MCP servers yet\n[]\n",
            "/opt/aiproxy-mcp",
            "/tmp/data",
        )
        .unwrap();
        assert!(changed);
        assert!(empty_sequence.starts_with("# no MCP servers yet\n"));
        let root: serde_yaml_ng::Value = serde_yaml_ng::from_str(&empty_sequence).unwrap();
        assert_eq!(deepseek_harness_aiproxy_rows(&root).len(), 1);
    }

    #[test]
    fn malformed_client_config_is_not_overwritten() {
        assert!(merge_codex_config("not = [valid", "mcp", "data").is_err());
        assert!(merge_json_config("{", "mcp", "data", None).is_err());
        assert!(merge_json_config("[]", "mcp", "data", None).is_err());
    }

    fn backup_files(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.contains(".aiproxy-backup-"))
            })
            .collect()
    }

    #[test]
    fn codex_install_writes_config_file_without_backup_for_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config.toml");

        let result = install_client_config_at(
            &target,
            AgentClient::Codex,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();

        assert_eq!(result.status, "installed");
        assert!(result.backup_path.is_none());
        let written = std::fs::read_to_string(&target).unwrap();
        assert!(written.contains("[mcp_servers.aiproxy]"));
        assert!(written.contains("/opt/aiproxy/aiproxy-mcp"));
        assert!(backup_files(dir.path()).is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn codex_install_backs_up_original_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config.toml");
        let original = "model = \"gpt-5\"\n";
        std::fs::write(&target, original).unwrap();

        let first = install_client_config_at(
            &target,
            AgentClient::Codex,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();
        assert_eq!(first.status, "installed");
        let backup_path = PathBuf::from(first.backup_path.clone().unwrap());
        assert_eq!(std::fs::read_to_string(&backup_path).unwrap(), original);
        assert_eq!(backup_files(dir.path()).len(), 1);
        let after_first = std::fs::read_to_string(&target).unwrap();

        let second = install_client_config_at(
            &target,
            AgentClient::Codex,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();
        assert_eq!(second.status, "upToDate");
        assert!(second.backup_path.is_none());
        assert_eq!(backup_files(dir.path()).len(), 1);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), after_first);
    }

    #[test]
    fn cursor_install_merges_into_existing_mcp_json() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("mcp.json");
        std::fs::write(&target, r#"{"mcpServers":{"other":{"command":"other"}}}"#).unwrap();

        let result = install_client_config_at(
            &target,
            AgentClient::Cursor,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();

        assert_eq!(result.status, "installed");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(parsed["mcpServers"]["other"]["command"], "other");
        assert_eq!(
            parsed["mcpServers"]["aiproxy"]["command"],
            "/opt/aiproxy/aiproxy-mcp"
        );
        assert!(parsed["mcpServers"]["aiproxy"].get("type").is_none());
    }

    #[test]
    fn claude_install_merges_user_config_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(".claude.json");
        std::fs::write(
            &target,
            r#"{
  "numStartups": 12,
  "projects": { "/work/app": { "allowedTools": [] } },
  "mcpServers": { "other": { "command": "other" } }
}"#,
        )
        .unwrap();

        let first = install_client_config_at(
            &target,
            AgentClient::Claude,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();

        assert_eq!(first.status, "installed");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(parsed["numStartups"], 12);
        assert_eq!(parsed["projects"]["/work/app"]["allowedTools"], json!([]));
        assert_eq!(parsed["mcpServers"]["other"]["command"], "other");
        assert_eq!(parsed["mcpServers"]["aiproxy"]["type"], "stdio");
        assert_eq!(
            parsed["mcpServers"]["aiproxy"]["command"],
            "/opt/aiproxy/aiproxy-mcp"
        );

        let second = install_client_config_at(
            &target,
            AgentClient::Claude,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();
        assert_eq!(second.status, "upToDate");
        assert!(second.backup_path.is_none());
        assert_eq!(backup_files(dir.path()).len(), 1);
    }

    #[test]
    fn official_google_and_deepseek_client_configs_install_and_disconnect() {
        let dir = tempfile::tempdir().unwrap();

        let antigravity_target = dir.path().join("mcp_config.json");
        std::fs::write(
            &antigravity_target,
            r#"{"mcpServers":{"other":{"command":"other"}},"theme":"dark"}"#,
        )
        .unwrap();
        let installed = install_client_config_at(
            &antigravity_target,
            AgentClient::Antigravity,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();
        assert_eq!(installed.status, "installed");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&antigravity_target).unwrap()).unwrap();
        assert_eq!(parsed["mcpServers"]["other"]["command"], "other");
        assert_eq!(parsed["theme"], "dark");
        assert!(parsed["mcpServers"]["aiproxy"].get("type").is_none());
        assert_eq!(
            parsed["mcpServers"]["aiproxy"]["command"],
            "/opt/aiproxy/aiproxy-mcp"
        );
        let up_to_date = install_client_config_at(
            &antigravity_target,
            AgentClient::Antigravity,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();
        assert_eq!(up_to_date.status, "upToDate");

        let harness_target = dir.path().join("cordis.patch.yml");
        let original = "# keep\n- id: ui-chat\n  config:\n    enabled: true\n";
        std::fs::write(&harness_target, original).unwrap();
        let installed = install_client_config_at(
            &harness_target,
            AgentClient::DeepSeekHarness,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap();
        assert_eq!(installed.status, "installed");
        assert!(installed.backup_path.is_some());
        let root: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&std::fs::read_to_string(&harness_target).unwrap()).unwrap();
        assert_eq!(deepseek_harness_aiproxy_rows(&root).len(), 1);
        let removed =
            remove_client_config_at(&harness_target, AgentClient::DeepSeekHarness).unwrap();
        assert_eq!(removed.status, "removed");
        assert_eq!(std::fs::read_to_string(&harness_target).unwrap(), original);

        let antigravity_removed =
            remove_client_config_at(&antigravity_target, AgentClient::Antigravity).unwrap();
        assert_eq!(antigravity_removed.status, "removed");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&antigravity_target).unwrap()).unwrap();
        assert_eq!(parsed["mcpServers"]["other"]["command"], "other");
        assert!(parsed["mcpServers"].get("aiproxy").is_none());
    }

    #[test]
    fn install_refuses_to_follow_symlinked_config() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        let link = dir.path().join("config.toml");
        std::fs::write(&real, "model = \"gpt-5\"\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_file(&real, &link).is_err() {
                return;
            }
        }

        let error = install_client_config_at(
            &link,
            AgentClient::Codex,
            "/opt/aiproxy/aiproxy-mcp",
            "/tmp/aiproxy-data",
        )
        .unwrap_err();

        assert!(error.contains("symlinked"));
        assert_eq!(
            std::fs::read_to_string(&real).unwrap(),
            "model = \"gpt-5\"\n"
        );
    }

    #[test]
    fn codex_removal_strips_only_aiproxy_and_keeps_other_config() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("config.toml");
        let original = r#"model = "gpt-5"

# keep this comment
[mcp_servers.other]
command = "other-mcp"

[mcp_servers.aiproxy]
command = "/opt/aiproxy/aiproxy-mcp"
args = ["--data-dir", "/tmp/aiproxy-data"]
"#;
        std::fs::write(&target, original).unwrap();

        let result = remove_client_config_at(&target, AgentClient::Codex).unwrap();
        assert_eq!(result.status, "removed");
        assert_eq!(backup_files(dir.path()).len(), 1);
        let written = std::fs::read_to_string(&target).unwrap();
        assert!(written.contains("model = \"gpt-5\""));
        assert!(written.contains("# keep this comment"));
        assert!(written.contains("[mcp_servers.other]"));
        assert!(!written.contains("aiproxy"));

        let again = remove_client_config_at(&target, AgentClient::Codex).unwrap();
        assert_eq!(again.status, "notInstalled");
        assert!(again.backup_path.is_none());
        assert_eq!(backup_files(dir.path()).len(), 1);
    }

    #[test]
    fn json_removal_preserves_other_servers_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("mcp.json");
        std::fs::write(
            &target,
            r#"{
  "mcpServers": {
    "other": { "command": "other-mcp" },
    "aiproxy": { "command": "aiproxy-mcp", "args": [] }
  },
  "theme": "dark"
}"#,
        )
        .unwrap();

        let result = remove_client_config_at(&target, AgentClient::Cursor).unwrap();
        assert_eq!(result.status, "removed");
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(parsed["mcpServers"]["other"]["command"], "other-mcp");
        assert!(parsed["mcpServers"].get("aiproxy").is_none());
        assert_eq!(parsed["theme"], "dark");

        let again = remove_client_config_at(&target, AgentClient::Cursor).unwrap();
        assert_eq!(again.status, "notInstalled");
    }

    #[test]
    fn removal_clears_empty_mcp_servers_container() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("mcp.json");
        std::fs::write(
            &target,
            r#"{"mcpServers":{"aiproxy":{"command":"aiproxy-mcp"}}}"#,
        )
        .unwrap();

        remove_client_config_at(&target, AgentClient::Cursor).unwrap();
        let parsed: Value =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert!(parsed.get("mcpServers").is_none());
    }

    #[test]
    fn removal_refuses_to_follow_symlinked_config() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        let link = dir.path().join("config.toml");
        std::fs::write(&real, "[mcp_servers.aiproxy]\ncommand = \"mcp\"\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_file(&real, &link).is_err() {
                return;
            }
        }

        let error = remove_client_config_at(&link, AgentClient::Codex).unwrap_err();
        assert!(error.contains("symlinked"));
        assert!(std::fs::read_to_string(&real)
            .unwrap()
            .contains("[mcp_servers.aiproxy]"));
    }

    #[test]
    fn removal_only_deletes_managed_skill_files() {
        let dir = tempfile::tempdir().unwrap();
        let managed = dir.path().join("managed.md");
        let custom = dir.path().join("custom.md");
        std::fs::write(&managed, SKILL_CONTENT).unwrap();
        std::fs::write(&custom, "# my own skill\n").unwrap();

        assert_eq!(remove_skill_at(&managed).unwrap(), (true, false));
        assert!(!managed.exists());
        assert_eq!(remove_skill_at(&custom).unwrap(), (false, true));
        assert!(custom.exists());
        assert_eq!(
            remove_skill_at(&dir.path().join("missing.md")).unwrap(),
            (false, false)
        );
    }
}
