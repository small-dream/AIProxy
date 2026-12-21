use std::collections::{BTreeSet, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::agent_control_listener::ControlListener;
use aiproxy_agent_control::{
    operation_action_fingerprint, read_json_line, token_matches, write_json_line, AgentCapability,
    AgentGrantRequestPolicy, AgentGrantStatus, ConfigureWorkspaceParams, ControlError,
    ControlOperation, ControlPermission, ControlRequest, ControlResponse, DiagnosticLogLevel,
    ReadDiagnosticLogsParams, CONTROL_MAX_REQUEST_BYTES, CONTROL_MAX_RESPONSE_BYTES,
    CONTROL_PROTOCOL_VERSION, DIAGNOSTIC_AUDIT_MAX_ENTRIES, DIAGNOSTIC_LOG_MAX_BYTES,
    DIAGNOSTIC_LOG_MAX_LINES,
};
use aiproxy_mcp::audit::{AuditEntry, AuditLog};
use aiproxy_mcp::config::{read_config, AgentAccessConfig};
use interprocess::local_socket::tokio::Stream;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

use crate::agent_grants::{self, GrantRequester};
use crate::automation::{AutomationError, AutomationPermissions};
use crate::bootstrap::AppState;
use crate::commands::{
    disable_system_proxy_impl, enable_system_proxy_impl, generate_root_certificate_impl,
    get_certificate_status_impl, launch_certificate_installer_impl,
    open_certificate_install_guide_impl, remove_certificate_trust_impl, start_proxy_locked,
    stop_proxy_locked, update_workspace_impl, GenerateRootCertificateInput, StartProxyInput,
    UpdateWorkspaceInput,
};

static SERVER: OnceLock<Mutex<Option<ControlServerState>>> = OnceLock::new();
static RECENT_CONTROL_ACTIONS: OnceLock<Mutex<VecDeque<Value>>> = OnceLock::new();
const MAX_RECENT_CONTROL_ACTIONS: usize = 20;
const CONTROL_REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT_CONTROL_CONNECTIONS: usize = 16;

struct ControlServerState {
    stop: tokio::sync::oneshot::Sender<()>,
    task: tauri::async_runtime::JoinHandle<()>,
}

struct ControlConnectionPermit(Arc<AtomicUsize>);

impl Drop for ControlConnectionPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn acquire_connection_permit(
    active: &Arc<AtomicUsize>,
    limit: usize,
) -> Option<ControlConnectionPermit> {
    if active.fetch_add(1, Ordering::AcqRel) >= limit {
        active.fetch_sub(1, Ordering::AcqRel);
        return None;
    }
    Some(ControlConnectionPermit(Arc::clone(active)))
}

pub fn start(app: &AppHandle) -> Result<(), String> {
    let data_dir = aiproxy_db::connection::resolve_db_dir()
        .map_err(|error| format!("resolve AIProxy data directory: {error}"))?;
    let mut guard = SERVER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if guard.is_some() {
        return Ok(());
    }
    let channel = tauri::async_runtime::block_on(async { ControlListener::open(&data_dir) })?;
    let token = channel.descriptor().token.clone();
    let app = app.clone();
    let write_lock = Arc::new(tokio::sync::Mutex::new(()));
    let active = Arc::new(AtomicUsize::new(0));
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let task = tauri::async_runtime::spawn(channel.serve(stopped, move |connection| {
        let Some(permit) = acquire_connection_permit(&active, MAX_CONCURRENT_CONTROL_CONNECTIONS)
        else {
            tracing::warn!(
                event = "control_connection_rejected",
                "control_connection_rejected"
            );
            return;
        };
        let (app, token, directory, lock) = (
            app.clone(),
            token.clone(),
            data_dir.clone(),
            write_lock.clone(),
        );
        tauri::async_runtime::spawn_blocking(move || {
            let _permit = permit;
            handle_connection(app, connection, token, directory, lock);
        });
    }));
    *guard = Some(ControlServerState { stop, task });
    tracing::info!(
        component = "desktop.agent_control",
        event = "control_server_started",
        "control_server_started"
    );
    Ok(())
}

pub fn shutdown() {
    if let Some(server) = SERVER
        .get()
        .and_then(|slot| slot.lock().unwrap_or_else(|e| e.into_inner()).take())
    {
        let _ = server.stop.send(());
        if let Err(error) = tauri::async_runtime::block_on(server.task) {
            tracing::error!(event = "control_shutdown_failed", %error, "control_shutdown_failed");
        }
        tracing::info!(
            component = "desktop.agent_control",
            event = "control_server_stopped",
            "control_server_stopped"
        );
    }
}

async fn read_request_frame(connection: &mut Stream) -> std::io::Result<Vec<u8>> {
    tokio::time::timeout(CONTROL_REQUEST_READ_TIMEOUT, async {
        let mut bytes = Vec::new();
        let limited = connection.take((CONTROL_MAX_REQUEST_BYTES + 1) as u64);
        tokio::io::BufReader::new(limited)
            .read_until(b'\n', &mut bytes)
            .await?;
        read_json_line(&mut bytes.as_slice(), CONTROL_MAX_REQUEST_BYTES)
    })
    .await?
}

async fn send_response(connection: &mut Stream, response: &ControlResponse) -> std::io::Result<()> {
    let mut frame = Vec::new();
    write_json_line(&mut frame, response)?;
    tokio::time::timeout(CONTROL_REQUEST_READ_TIMEOUT, connection.write_all(&frame)).await?
}

fn handle_connection(
    app: AppHandle,
    mut connection: Stream,
    token: String,
    data_dir: PathBuf,
    write_lock: Arc<tokio::sync::Mutex<()>>,
) {
    let request_bytes = match tauri::async_runtime::block_on(read_request_frame(&mut connection)) {
        Ok(bytes) => bytes,
        Err(error) => {
            let response = ControlResponse::failure(
                String::new(),
                ControlError::new(
                    "INVALID_ARGUMENT",
                    format!("Read AIProxy control request: {error}"),
                ),
            );
            let _ = tauri::async_runtime::block_on(send_response(&mut connection, &response));
            return;
        }
    };

    let request = match parse_control_request(&request_bytes) {
        Ok(request) => request,
        Err(error) => {
            let response = ControlResponse::failure(String::new(), error);
            let _ = tauri::async_runtime::block_on(send_response(&mut connection, &response));
            return;
        }
    };
    let request_id = request.request_id.clone();
    let action_summary = request.operation.action_summary();
    let audit_tool = request.operation.audit_tool_name();
    let method = request.operation.method_name();
    let is_write = request.operation.is_write();
    let client_name = audit_identity(request.client_name.as_deref());
    let client_version = audit_identity(request.client_version.as_deref());

    let started = Instant::now();
    let execution = execute_request(&app, &token, &data_dir, request, &write_lock);
    let grant_ids = execution.reserved_grants;
    let action_succeeded = execution.result.is_ok();
    let mut response = match execution.result {
        Ok(data) => ControlResponse::success(request_id, data),
        Err(error) => ControlResponse::failure(request_id, error),
    };
    if is_write
        && let Err(error) = append_control_audit(
            &data_dir,
            &client_name,
            &client_version,
            audit_tool,
            &action_summary,
            started,
            &response,
        )
    {
        tracing::error!(
            component = "desktop.agent_control",
            event = "control_audit_write_failed",
            method,
            error = %error,
            "control_audit_write_failed"
        );
        // Preflight should make this rare. If the action already ran, tell
        // the Agent not to retry blindly rather than returning a false
        // success without an audit trail.
        if response.ok {
            response = ControlResponse::failure(
                    response.request_id,
                    ControlError::new(
                        "AUDIT_UNAVAILABLE",
                        "The action completed, but its Agent audit entry could not be written. Check AIProxy state before retrying a non-idempotent action, and fix the data-directory permissions.",
                    ),
                );
        }
    }
    let response = cap_response_size(response);
    let response_written =
        tauri::async_runtime::block_on(send_response(&mut connection, &response)).is_ok();
    if !grant_ids.is_empty() {
        let audit_failed_after_success = action_succeeded
            && !response.ok
            && response
                .error
                .as_ref()
                .is_some_and(|error| error.code == "AUDIT_UNAVAILABLE");
        let status = if response_written && response.ok {
            AgentGrantStatus::Succeeded
        } else if response_written && audit_failed_after_success {
            AgentGrantStatus::Unknown
        } else if response_written {
            AgentGrantStatus::Failed
        } else {
            AgentGrantStatus::Unknown
        };
        let _ = agent_grants::finish(&grant_ids, status);
    }

    if is_write && execution.notify_ui {
        let action_event = json!({
            "eventId": uuid::Uuid::new_v4().to_string(),
            "timestamp": chrono::Utc::now().to_rfc3339(),
            "method": method,
            "actionSummary": action_summary,
            "ok": response.ok,
            "errorCode": response.error.as_ref().map(|error| error.code.clone()),
            "durationMs": started.elapsed().as_millis() as u64,
        });
        remember_control_action(&action_event);
        let _ = app.emit("agent-control-action", action_event);
    }
    tracing::info!(
        component = "desktop.agent_control",
        event = "control_request_finished",
        method,
        action_summary = %action_summary,
        success = response.ok,
        duration_ms = started.elapsed().as_millis() as u64,
        "control_request_finished"
    );
}

fn audit_identity(value: Option<&str>) -> String {
    value
        .unwrap_or("unknown")
        .chars()
        .take(128)
        .collect::<String>()
}

fn append_control_audit(
    data_dir: &Path,
    client_name: &str,
    client_version: &str,
    tool: &str,
    action_summary: &str,
    started: Instant,
    response: &ControlResponse,
) -> Result<(), std::io::Error> {
    let returned_bytes = response
        .data
        .as_ref()
        .and_then(|data| serde_json::to_vec(data).ok())
        .map(|bytes| bytes.len());
    AuditLog::new(data_dir.join("agent-audit.jsonl")).append(&AuditEntry {
        timestamp: chrono::Utc::now().to_rfc3339(),
        client_name,
        client_version,
        tool,
        action_summary: Some(action_summary.to_string()),
        agent_control: true,
        outcome: if response.ok { "success" } else { "error" },
        duration_ms: started.elapsed().as_millis() as u64,
        returned_bytes,
        redacted: true,
        truncated: false,
        error_code: response.error.as_ref().map(|error| error.code.as_str()),
    })
}

struct ControlExecution {
    reserved_grants: Vec<String>,
    result: Result<Value, ControlError>,
    notify_ui: bool,
}

#[derive(Debug, Default)]
struct AuthorizedGrants {
    grant_ids: Vec<String>,
    capabilities: BTreeSet<AgentCapability>,
}

#[derive(Debug)]
struct Preflight {
    config: AgentAccessConfig,
    grants: AuthorizedGrants,
}

fn remember_control_action(event: &Value) {
    let mut actions = RECENT_CONTROL_ACTIONS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    actions.push_back(event.clone());
    while actions.len() > MAX_RECENT_CONTROL_ACTIONS {
        actions.pop_front();
    }
}

/// Return a bounded replay buffer for the renderer. The first Agent action can
/// finish before React has mounted its event listener when AIProxy was launched
/// on demand, so state refresh and the action notification would otherwise be
/// invisible. The renderer deduplicates by `eventId` against live events.
#[tauri::command]
pub fn get_recent_agent_control_actions() -> Vec<Value> {
    // Kept synchronous (P1-3 allowlist): clones the bounded (20-entry)
    // in-memory replay buffer; no DB, file, or subprocess work.
    RECENT_CONTROL_ACTIONS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .cloned()
        .collect()
}

fn cap_response_size(response: ControlResponse) -> ControlResponse {
    match serde_json::to_vec(&response) {
        Ok(bytes) if bytes.len() <= CONTROL_MAX_RESPONSE_BYTES => response,
        _ => ControlResponse::failure(
            response.request_id,
            ControlError::new(
                "RESULT_TOO_LARGE",
                "The AIProxy control response exceeds the configured size limit. Narrow the request and retry.",
            ),
        ),
    }
}

fn parse_control_request(bytes: &[u8]) -> Result<ControlRequest, ControlError> {
    match serde_json::from_slice::<ControlRequest>(bytes) {
        Ok(request) => Ok(request),
        Err(error) => Err(control_request_parse_error(error)),
    }
}

fn control_request_parse_error(error: serde_json::Error) -> ControlError {
    if error.to_string().contains("unknown variant `") {
        ControlError::new(
            "CONTROL_UNAVAILABLE",
            "This AIProxy build does not support the requested Agent control operation. Update AIProxy and the MCP sidecar together, restart the app, then retry.",
        )
    } else {
        ControlError::new(
            "INVALID_ARGUMENT",
            format!("Parse AIProxy control request: {error}"),
        )
    }
}

fn execute_request(
    app: &AppHandle,
    token: &str,
    data_dir: &Path,
    request: ControlRequest,
    write_lock: &Arc<tokio::sync::Mutex<()>>,
) -> ControlExecution {
    if let ControlOperation::RequestAgentGrant(params) = &request.operation {
        if let Err(error) = preflight_request(token, data_dir, &request) {
            return ControlExecution {
                result: Err(error),
                notify_ui: false,
                reserved_grants: Vec::new(),
            };
        }
        let agent_instance_id = request
            .agent_instance_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= 128)
            .unwrap_or("unknown");
        let result = agent_grants::request(
            app,
            params.clone(),
            GrantRequester {
                client_name: audit_identity(request.client_name.as_deref()),
                client_version: audit_identity(request.client_version.as_deref()),
                agent_instance_id: agent_instance_id.to_string(),
            },
        )
        .map(|grant| serde_json::json!({ "grant": grant }))
        .map_err(|error| ControlError::new("GRANT_REQUEST_FAILED", error));
        return ControlExecution {
            result,
            notify_ui: false,
            reserved_grants: Vec::new(),
        };
    }
    if let ControlOperation::ConsumeAgentGrant(params) = &request.operation {
        if let Err(error) = preflight_request(token, data_dir, &request) {
            return ControlExecution {
                result: Err(error),
                notify_ui: false,
                reserved_grants: Vec::new(),
            };
        }
        let agent_instance_id = request
            .agent_instance_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= 128)
            .unwrap_or("unknown");
        let result = agent_grants::consume(
            params.clone(),
            GrantRequester {
                client_name: audit_identity(request.client_name.as_deref()),
                client_version: audit_identity(request.client_version.as_deref()),
                agent_instance_id: agent_instance_id.to_string(),
            },
        )
        .map(|grant| serde_json::json!({ "grant": grant }))
        .map_err(|error| ControlError::new("GRANT_CONSUME_FAILED", error));
        return ControlExecution {
            result,
            notify_ui: false,
            reserved_grants: Vec::new(),
        };
    }
    let extra_permissions = conditional_permissions(app, &request.operation);
    // Waiting for a captured request only acquires the automation lock when
    // recording evidence. Keep control writes available during the wait.
    let mut reserved_grants = Vec::new();
    let result = if request.operation.is_write()
        && !matches!(&request.operation, ControlOperation::WaitForSessionPatch(_))
    {
        if let Err(error) =
            preflight_request_with_extra(token, data_dir, &request, &extra_permissions)
        {
            return ControlExecution {
                result: Err(error),
                notify_ui: false,
                reserved_grants: Vec::new(),
            };
        }
        let guard = tauri::async_runtime::block_on(write_lock.lock());
        // A request can wait behind another long write. Re-read the live
        // permissions and audit availability after acquiring the lock so a
        // revocation that happened while queued still stops this action.
        let result =
            match preflight_request_with_extra(token, data_dir, &request, &extra_permissions) {
                Ok(preflight) => execute_authorized_request(
                    app,
                    data_dir,
                    request,
                    preflight,
                    &mut reserved_grants,
                ),
                Err(error) => Err(error),
            };
        drop(guard);
        result
    } else {
        match preflight_request_with_extra(token, data_dir, &request, &extra_permissions) {
            Ok(preflight) => {
                execute_authorized_request(app, data_dir, request, preflight, &mut reserved_grants)
            }
            Err(error) => Err(error),
        }
    };
    ControlExecution {
        result,
        notify_ui: true,
        reserved_grants,
    }
}

fn execute_authorized_request(
    app: &AppHandle,
    data_dir: &Path,
    request: ControlRequest,
    preflight: Preflight,
    reserved_grants: &mut Vec<String>,
) -> Result<Value, ControlError> {
    if !preflight.grants.grant_ids.is_empty() {
        agent_grants::mark_executing(&preflight.grants.grant_ids)
            .map_err(|error| ControlError::new("APPROVAL_INVALID", error))?;
        reserved_grants.clone_from(&preflight.grants.grant_ids);
    }
    let created_by = audit_identity(request.client_name.as_deref());
    let client_version = audit_identity(request.client_version.as_deref());
    let state = Arc::clone(app.state::<Arc<AppState>>().inner());
    let requester = GrantRequester {
        client_name: created_by.clone(),
        client_version: client_version.clone(),
        agent_instance_id: request.agent_instance_id.clone().unwrap_or_default(),
    };
    tauri::async_runtime::block_on(dispatch(
        state,
        data_dir.to_path_buf(),
        request.operation,
        (&created_by, &client_version),
        automation_permissions(&preflight.config, &preflight.grants.capabilities),
        &requester,
        &preflight.grants.grant_ids,
    ))
}

/// Capabilities the action may need beyond its static requirement. Automation
/// apply/rollback can touch user-owned rules even though the control operation
/// only declares `manageAutomation`; inspect the persisted ownership so the
/// user is asked for `manageUserAutomation` only when it is really needed.
fn conditional_permissions(
    app: &AppHandle,
    operation: &ControlOperation,
) -> Vec<ControlPermission> {
    if operation_requires_user_automation(app, operation) {
        vec![ControlPermission::ManageUserAutomation]
    } else {
        Vec::new()
    }
}

fn operation_requires_user_automation(app: &AppHandle, operation: &ControlOperation) -> bool {
    // Only automation operations touch this probe. Keep read/status traffic
    // free of the global DB lock.
    if !matches!(
        operation,
        ControlOperation::ValidateAutomationPlan(_)
            | ControlOperation::ApplyAutomationPlan(_)
            | ControlOperation::RollbackAutomationChange(_)
    ) {
        return false;
    }
    let state = app.state::<Arc<AppState>>();
    let state = state.inner();
    let Ok(conn) = state.lock_db_for_ipc() else {
        tracing::warn!(
            component = "desktop.agent_control",
            event = "automation_ownership_probe_failed",
            "automation_ownership_probe_failed"
        );
        // Fail closed: ask for the grant instead of silently skipping the check.
        return true;
    };
    match operation {
        ControlOperation::ApplyAutomationPlan(
            aiproxy_agent_control::ApplyAutomationPlanParams { plan, .. },
        )
        | ControlOperation::ValidateAutomationPlan(
            aiproxy_agent_control::ValidateAutomationPlanParams { plan },
        ) => {
            let mut targets: Vec<(&str, &str)> = Vec::new();
            for upsert in &plan.upserts.rewrite {
                if let Some(id) = upsert.id.as_deref() {
                    targets.push(("rewrite", id));
                }
            }
            for upsert in &plan.upserts.map {
                if let Some(id) = upsert.id.as_deref() {
                    targets.push(("map", id));
                }
            }
            for delete in &plan.deletes {
                targets.push((delete.kind.as_str(), delete.id.as_str()));
            }
            targets.into_iter().any(|(kind, id)| {
                match aiproxy_db::automation::load_automation_resource(&conn, kind, id) {
                    Ok(Some(row)) if row.owner_kind == "agent" => false,
                    Ok(_) => true,
                    Err(error) => {
                        tracing::warn!(
                            component = "desktop.agent_control",
                            event = "automation_ownership_probe_failed",
                            error = %error,
                            "automation_ownership_probe_failed"
                        );
                        true
                    }
                }
            })
        }
        ControlOperation::RollbackAutomationChange(params) => {
            match aiproxy_db::automation::load_automation_change_items(&conn, &params.change_id) {
                Ok(items) => crate::automation::change_requires_user_automation(&items),
                Err(error) => {
                    tracing::warn!(
                        component = "desktop.agent_control",
                        event = "automation_ownership_probe_failed",
                        error = %error,
                        "automation_ownership_probe_failed"
                    );
                    true
                }
            }
        }
        _ => false,
    }
}

/// Validate everything that can deny a control action before any side effect
/// runs. Keeping this separate from `dispatch` makes the security boundary
/// testable without constructing a Tauri application.
fn preflight_request(
    token: &str,
    data_dir: &Path,
    request: &ControlRequest,
) -> Result<Preflight, ControlError> {
    preflight_request_with_extra(token, data_dir, request, &[])
}

fn preflight_request_with_extra(
    token: &str,
    data_dir: &Path,
    request: &ControlRequest,
    extra_permissions: &[ControlPermission],
) -> Result<Preflight, ControlError> {
    if request.protocol_version != CONTROL_PROTOCOL_VERSION {
        return Err(ControlError::new(
            "CONTROL_UNAVAILABLE",
            format!(
                "Unsupported Agent control protocol version {}. This AIProxy build supports version {CONTROL_PROTOCOL_VERSION}; update the desktop app and MCP sidecar together.",
                request.protocol_version
            ),
        ));
    }
    if request.request_id.trim().is_empty() || request.request_id.len() > 128 {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "Control requestId must be 1-128 bytes.",
        ));
    }
    if !token_matches(token, &request.token) {
        return Err(ControlError::new(
            "CONTROL_PERMISSION_DENIED",
            "The AIProxy control token is invalid. Restart AIProxy and retry.",
        ));
    }

    let config_path = data_dir.join("agent-access.json");
    let config = read_config(&config_path).map_err(|error| {
        ControlError::new(
            "CONTROL_PERMISSION_DENIED",
            format!("Agent Access is not available: {}", error.message()),
        )
    })?;
    let finishing_read = matches!(&request.operation, ControlOperation::ConsumeAgentGrant(p) if matches!(p.patch_read, Some(aiproxy_agent_control::PatchReadUse::Finish(_))));
    if !config.enabled && !finishing_read {
        return Err(ControlError::new(
            "CONTROL_PERMISSION_DENIED",
            "Agent Access is disabled. Enable it in AIProxy Settings > Agent Access.",
        ));
    }
    if let ControlOperation::RequestAgentGrant(params) = &request.operation {
        ensure_grant_request_allowed(&config, params.capability)?;
        return Ok(Preflight {
            config,
            grants: AuthorizedGrants::default(),
        });
    }
    if let ControlOperation::ConsumeAgentGrant(params) = &request.operation {
        if !finishing_read {
            ensure_grant_request_allowed(&config, params.capability)?;
        }
        return Ok(Preflight {
            config,
            grants: AuthorizedGrants::default(),
        });
    }
    let history_values = matches!(&request.operation, ControlOperation::GetAutomationChange(p) if p.include_body_values);
    if (history_values
        || matches!(
            &request.operation,
            ControlOperation::ResolvePatchScope(_)
                | ControlOperation::CreateSessionPatch(_)
                | ControlOperation::WaitForSessionPatch(_)
        ))
        && !config.permissions.read_sessions
    {
        return Err(ControlError::new(
            "PERMISSION_DENIED",
            "Session reading is disabled.",
        ));
    }
    ensure_permission(&config, &request.operation, extra_permissions)?;
    // Validate parameters before asking the user to approve anything, so an
    // invalid or impossible action never consumes an approval.
    validate_operation(&request.operation)?;
    let grants = ensure_approved_grants(&config, request, extra_permissions)?;

    if request.operation.is_write() {
        let audit = AuditLog::new(data_dir.join("agent-audit.jsonl"));
        audit.check_writable().map_err(|error| {
            ControlError::new(
                "AUDIT_UNAVAILABLE",
                format!(
                    "The Agent audit log is not writable, so the control action was not executed: {error}"
                ),
            )
        })?;
    }
    Ok(Preflight { config, grants })
}

fn ensure_grant_request_allowed(
    config: &AgentAccessConfig,
    capability: AgentCapability,
) -> Result<(), ControlError> {
    if config.grant_request_policy.get(&capability) == Some(&AgentGrantRequestPolicy::Ask) {
        Ok(())
    } else {
        Err(ControlError::new(
            "GRANT_POLICY_DENIED",
            format!(
                "This action is not configured to request temporary {} access. Change the request policy in AIProxy Settings > Agent Access.",
                capability.as_str()
            ),
        ))
    }
}

fn ensure_approved_grants(
    config: &AgentAccessConfig,
    request: &ControlRequest,
    extra_permissions: &[ControlPermission],
) -> Result<AuthorizedGrants, ControlError> {
    let missing = required_permissions_for(&request.operation, extra_permissions)
        .into_iter()
        .filter(|permission| {
            !control_permission_enabled(config, *permission)
                && !request.operation.has_reserved_patch_read(*permission)
        })
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(AuthorizedGrants::default());
    }
    let missing_capabilities = missing
        .iter()
        .map(|permission| capability_for_control_permission(*permission))
        .collect::<Vec<_>>();
    if request.grant_ids.is_empty() {
        return Err(approval_required_error(&missing_capabilities));
    }
    let agent_instance_id = request
        .agent_instance_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 128)
        .ok_or_else(|| {
            ControlError::new(
                "APPROVAL_REQUIRED",
                "This MCP sidecar did not provide a stable instance id, so temporary approval cannot be bound safely. Restart the client and AIProxy.",
            )
        })?;
    let client_name = audit_identity(request.client_name.as_deref());
    let client_version = audit_identity(request.client_version.as_deref());
    let expected = operation_action_fingerprint(&request.operation);
    if request.action_fingerprint.as_deref() != Some(expected.as_str()) {
        return Err(ControlError::new(
            "APPROVAL_FINGERPRINT_MISMATCH",
            "The approved Agent request no longer matches the action parameters. Ask the user to approve the changed action again.",
        ));
    }
    let mut authorized = AuthorizedGrants::default();
    let mut not_requested = Vec::new();
    for capability in missing_capabilities {
        ensure_grant_request_allowed(config, capability)?;
        // A request may carry only the grants it already knows about. Report
        // the remaining capabilities so the sidecar can ask for them instead of
        // failing the whole action with APPROVAL_INVALID.
        if !agent_grants::has_grant_for_capability(&request.grant_ids, capability) {
            not_requested.push(capability);
            continue;
        }
        let grant_id = agent_grants::authorize(
            agent_instance_id,
            &client_name,
            &client_version,
            capability,
            &expected,
            &request.grant_ids,
        )
        .map_err(|error| ControlError::new("APPROVAL_INVALID", error))?;
        if !authorized.grant_ids.contains(&grant_id) {
            authorized.grant_ids.push(grant_id);
        }
        authorized.capabilities.insert(capability);
    }
    if !not_requested.is_empty() {
        return Err(approval_required_error(&not_requested));
    }
    Ok(authorized)
}

fn approval_required_error(capabilities: &[AgentCapability]) -> ControlError {
    ControlError::new(
        "APPROVAL_REQUIRED",
        "This Agent control action needs a short-lived desktop approval before it can run.",
    )
    .with_details(json!({
        "capabilities": capabilities
            .iter()
            .map(|capability| capability.as_str())
            .collect::<Vec<_>>(),
    }))
}

fn automation_permissions(
    config: &AgentAccessConfig,
    temporary_capabilities: &BTreeSet<AgentCapability>,
) -> AutomationPermissions {
    let temporarily_enabled = |capability| temporary_capabilities.contains(&capability);
    AutomationPermissions {
        manage_automation: config.permissions.manage_automation
            || temporarily_enabled(AgentCapability::ManageAutomation),
        manage_user_automation: config.permissions.manage_user_automation
            || temporarily_enabled(AgentCapability::ManageUserAutomation),
        manage_scripts: config.permissions.manage_scripts
            || temporarily_enabled(AgentCapability::ManageScripts),
        manage_cross_host_mappings: config.permissions.manage_cross_host_mappings
            || temporarily_enabled(AgentCapability::ManageCrossHostMappings),
        manage_proxied_verification: config.permissions.manage_proxied_verification
            || temporarily_enabled(AgentCapability::ManageProxiedVerification),
        manage_global_automation: config.permissions.manage_global_automation
            || temporarily_enabled(AgentCapability::ManageGlobalAutomation),
        automation_approved_roots: config.automation_approved_roots.clone(),
        proxied_verification_origins: config.proxied_verification_origins.clone(),
    }
}

fn live_agent_config(data_dir: &Path) -> Result<AgentAccessConfig, AutomationError> {
    read_config(&data_dir.join("agent-access.json"))
        .ok()
        .filter(|config| config.enabled)
        .ok_or_else(|| {
            AutomationError::new(
                "CONTROL_PERMISSION_DENIED",
                "Agent Access is disabled or unavailable.",
            )
        })
}

fn capability_is_live(config: &AgentAccessConfig, grants: &[String], cap: AgentCapability) -> bool {
    config.permissions.allows(cap)
        || (config.grant_request_policy.get(&cap) == Some(&AgentGrantRequestPolicy::Ask)
            && agent_grants::active_capability(grants, cap))
}

pub(crate) fn recheck_patch_access(
    data_dir: &Path,
    grants: &[String],
    write: bool,
) -> Result<(), AutomationError> {
    let live = live_agent_config(data_dir)?;
    if !capability_is_live(&live, grants, AgentCapability::ManageAutomation) {
        return Err(AutomationError::new(
            "CONTROL_PERMISSION_DENIED",
            "Automation access was revoked.",
        ));
    }
    if !live.permissions.read_sessions
        || !capability_is_live(&live, grants, AgentCapability::ReadBodies)
    {
        return Err(AutomationError::new(
            "PERMISSION_DENIED",
            "Patch evidence requires current session and body access.",
        ));
    }
    if write {
        AuditLog::new(data_dir.join("agent-audit.jsonl"))
            .check_writable()
            .map_err(|error| AutomationError::new("AUDIT_UNAVAILABLE", error.to_string()))?;
    }
    Ok(())
}

async fn dispatch(
    state: Arc<AppState>,
    data_dir: PathBuf,
    operation: ControlOperation,
    caller: (&str, &str),
    automation_permissions: AutomationPermissions,
    requester: &GrantRequester,
    grant_ids: &[String],
) -> Result<Value, ControlError> {
    match operation {
        ControlOperation::GetStatus => get_status(state).await,
        ControlOperation::ReadDiagnosticLogs(params) => read_diagnostic_logs(&data_dir, params),
        ControlOperation::ConfigureWorkspace(params) => configure_workspace(state, params).await,
        ControlOperation::CreateTestTimeline(params) => {
            let result = crate::commands::test_timelines::create(&state, params)?;
            Ok(serde_json::json!(result))
        }
        ControlOperation::MarkTestCase(params) => {
            let result = crate::commands::test_timelines::mark(&state, params)?;
            Ok(serde_json::json!(result))
        }
        ControlOperation::FinishTestTimeline(params) => {
            let result = crate::commands::test_timelines::finish(&state, params)?;
            Ok(serde_json::json!(result))
        }
        ControlOperation::StartCapture(params) => start_capture(state, params.workspace_id).await,
        ControlOperation::StopCapture(params) => stop_capture(state, params.workspace_id).await,
        ControlOperation::SetSystemProxy(params) => set_system_proxy(state, params.enabled).await,
        ControlOperation::GetThrottleStatus(params) => {
            crate::agent_throttling::get_throttle_status(&state, params)
        }
        ControlOperation::SetThrottleProfile(params) => {
            use crate::commands::throttling::{
                set_active_throttle_profile_impl, SetActiveThrottleProfileInput,
            };

            crate::agent_throttling::require_workspace(&state, &params.workspace_id)?;
            let workspace_id = params.workspace_id;
            let profile_id = params.profile_id;
            set_active_throttle_profile_impl(
                SetActiveThrottleProfileInput {
                    workspace_id: workspace_id.clone(),
                    profile_id: profile_id.clone(),
                },
                state,
            )
            .await
            .map_err(control_error)?;
            Ok(json!({ "workspaceId": workspace_id, "activeProfileId": profile_id }))
        }
        ControlOperation::SetThrottleEndpoint(params) => {
            let _access = crate::agent_throttling::lock_endpoint_access();
            let live = live_agent_config(&data_dir).map_err(automation_control_error)?;
            if !capability_is_live(&live, grant_ids, AgentCapability::ManageThrottling) {
                return Err(ControlError::new(
                    "CONTROL_PERMISSION_DENIED",
                    "Throttling access was revoked.",
                ));
            }
            crate::agent_throttling::set_throttle_endpoint(state, params)
        }
        ControlOperation::GenerateCertificate(params) => {
            let status = generate_root_certificate_impl(
                GenerateRootCertificateInput {
                    force_regenerate: Some(params.force_regenerate),
                },
                Arc::clone(&state),
            )
            .await
            .map_err(control_error)?;
            Ok(generate_certificate_payload(&status))
        }
        ControlOperation::OpenCertificateInstaller => {
            let guide_state = Arc::clone(&state);
            let guide = tauri::async_runtime::spawn_blocking(move || {
                open_certificate_install_guide_impl(guide_state)
            })
            .await
            .map_err(|error| {
                ControlError::new("INTERNAL_ERROR", format!("certificate guide task: {error}"))
            })?
            .map_err(control_error)?;
            let launch_state = Arc::clone(&state);
            tauri::async_runtime::spawn_blocking(move || {
                launch_certificate_installer_impl(launch_state)
            })
            .await
            .map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("certificate installer task: {error}"),
                )
            })?
            .map_err(control_error)?;
            Ok(json!({
                "opened": true,
                "userActionRequired": true,
                "platform": guide.get("platform").cloned().unwrap_or(Value::Null),
                "certPath": guide.get("certPath").cloned().unwrap_or(Value::Null),
                "steps": guide.get("steps").cloned().unwrap_or_else(|| json!([])),
            }))
        }
        ControlOperation::RemoveCertificateTrust => {
            let output = remove_certificate_trust_impl(Arc::clone(&state))
                .await
                .map_err(control_error)?;
            Ok(serde_json::to_value(output).map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("serialize certificate removal result: {error}"),
                )
            })?)
        }
        ControlOperation::ClearSessions => {
            let result = state.clear_sessions().await.map_err(control_error)?;
            Ok(serde_json::to_value(result).map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("serialize clear sessions result: {error}"),
                )
            })?)
        }
        ControlOperation::DeleteSessions(params) => {
            let result = state
                .delete_sessions(params.session_ids)
                .await
                .map_err(control_error)?;
            Ok(serde_json::to_value(result).map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("serialize delete sessions result: {error}"),
                )
            })?)
        }
        ControlOperation::ReplaySession(params) => {
            let result = crate::agent_replay::replay_session(Arc::clone(&state), params).await?;
            serde_json::to_value(result).map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("serialize replay result: {error}"),
                )
            })
        }
        ControlOperation::SendRequest(params) => {
            let result = crate::agent_send::send_request(Arc::clone(&state), params).await?;
            serde_json::to_value(result).map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("serialize send_request result: {error}"),
                )
            })
        }
        ControlOperation::CreateAgentRule(params) => {
            let _guard = state.automation_mutation_lock().lock().await;
            let workspace_id = state
                .read_status()
                .active_workspace_id
                .unwrap_or_else(|| "default".to_string());
            let info = state
                .read_agent_rule_registry()
                .create(params, &workspace_id, caller.0)
                .map_err(agent_rule_control_error)?;
            serde_json::to_value(info).map_err(|error| {
                ControlError::new("INTERNAL_ERROR", format!("serialize Agent rule: {error}"))
            })
        }
        ControlOperation::ListAgentRules => {
            let _guard = state.automation_mutation_lock().lock().await;
            let rules = state.read_agent_rule_registry().list();
            serde_json::to_value(rules).map_err(|error| {
                ControlError::new("INTERNAL_ERROR", format!("serialize Agent rules: {error}"))
            })
        }
        ControlOperation::RemoveAgentRules(params) => {
            let _guard = state.automation_mutation_lock().lock().await;
            let result = state.read_agent_rule_registry().remove(params.rule_ids);
            serde_json::to_value(result).map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("serialize Agent rule removal: {error}"),
                )
            })
        }
        ControlOperation::ListAutomationResources(params) => state
            .list_automation_resources(params)
            .and_then(to_control_value)
            .map_err(automation_control_error),
        ControlOperation::GetAutomationResource(params) => state
            .get_automation_resource(params)
            .and_then(to_control_value)
            .map_err(automation_control_error),
        ControlOperation::ValidateAutomationPlan(params) => state
            .validate_automation_plan(params, caller, automation_permissions)
            .await
            .and_then(to_control_value)
            .map_err(automation_control_error),
        ControlOperation::ApplyAutomationPlan(params) => state
            .apply_automation_plan(params, caller, automation_permissions)
            .await
            .and_then(to_control_value)
            .map_err(automation_control_error),
        ControlOperation::ResolvePatchScope(source) => state
            .session_patches()
            .resolve_scope(&source)
            .map_err(automation_control_error),
        ControlOperation::CreateSessionPatch(scoped) => {
            let mut grants = grant_ids.to_vec();
            if let Some(id) = &scoped.read_use_id {
                let body_grant =
                    agent_grants::claim_patch_read(id, &scoped.patch.session_id, requester)
                        .ok_or_else(|| {
                            ControlError::new(
                                "PERMISSION_DENIED",
                                "The patch body approval is no longer valid.",
                            )
                        })?;
                grants.push(body_grant);
            }
            let write = scoped.patch.mode == aiproxy_agent_control::SessionPatchMode::Create;
            state
                .session_patches()
                .create(
                    scoped.patch,
                    caller,
                    automation_permissions,
                    |current_scope| {
                        if &scoped.match_scope != current_scope {
                            return Err(AutomationError::new(
                                "SCOPE_CONFLICT",
                                "The approved workspace or captured match scope has changed.",
                            ));
                        }
                        recheck_patch_access(&data_dir, &grants, write)
                    },
                )
                .await
                .map_err(automation_control_error)
        }
        ControlOperation::ExtendSessionPatch(params) => state
            .session_patches()
            .extend(params, caller, automation_permissions)
            .await
            .map_err(automation_control_error),
        ControlOperation::WaitForSessionPatch(params) => state
            .session_patches()
            .wait(params, automation_permissions, |record| {
                recheck_patch_access(&data_dir, grant_ids, record)
            })
            .await
            .map_err(automation_control_error),
        ControlOperation::VerifyAutomationChange(params) => state
            .verify_automation_change(params, automation_permissions)
            .await
            .and_then(to_control_value)
            .map_err(automation_control_error),
        ControlOperation::GetAutomationChange(params) => {
            let require_values = params.include_body_values;
            let mut change = state
                .get_automation_change(params)
                .map_err(automation_control_error)?;
            let live = live_agent_config(&data_dir).map_err(automation_control_error)?;
            if !capability_is_live(&live, grant_ids, AgentCapability::ManageAutomation) {
                return Err(ControlError::new(
                    "CONTROL_PERMISSION_DENIED",
                    "Automation access was revoked.",
                ));
            }
            if !live.permissions.read_sessions
                || !capability_is_live(&live, grant_ids, AgentCapability::ReadBodies)
            {
                if require_values {
                    return Err(ControlError::new(
                        "PERMISSION_DENIED",
                        "Historical body access was revoked.",
                    ));
                }
                change.omit_captured_assertion_values();
            }
            to_control_value(change).map_err(automation_control_error)
        }
        ControlOperation::RollbackAutomationChange(params) => state
            .rollback_automation_change(params, Some(automation_permissions))
            .await
            .and_then(to_control_value)
            .map_err(automation_control_error),
        ControlOperation::ClearAgentAutomation(params) => state
            .clear_agent_automation(params)
            .await
            .and_then(to_control_value)
            .map_err(automation_control_error),
        ControlOperation::RequestAgentGrant(_) => Err(ControlError::new(
            "INVALID_ARGUMENT",
            "Agent grant requests are handled before control dispatch.",
        )),
        ControlOperation::ConsumeAgentGrant(_) => Err(ControlError::new(
            "INVALID_ARGUMENT",
            "Agent grant consumption is handled before control dispatch.",
        )),
    }
}

fn to_control_value<T: serde::Serialize>(value: T) -> Result<Value, AutomationError> {
    serde_json::to_value(value)
        .map_err(|error| AutomationError::internal(format!("serialize automation result: {error}")))
}

fn automation_control_error(error: AutomationError) -> ControlError {
    let mut control = ControlError::new(error.code, error.message);
    if let Some(details) = error.details {
        control = control.with_details(details);
    }
    control
}

fn agent_rule_control_error(error: crate::agent_rules::AgentRuleError) -> ControlError {
    ControlError::new(error.code, error.message)
}

#[tauri::command]
pub async fn clear_agent_rules(state: tauri::State<'_, Arc<AppState>>) -> Result<Value, String> {
    let state = Arc::clone(state.inner());
    clear_agent_rules_offloaded(state).await
}

/// P1-3: `AgentRuleRegistry::clear` drains auxiliary rules and removes their
/// mock-body files from disk under the registry mutation lock. Offload the
/// whole cleanup so file I/O never runs on the IPC path.
async fn clear_agent_rules_offloaded(state: Arc<AppState>) -> Result<Value, String> {
    crate::commands::common::run_blocking_command("clear_agent_rules", move || {
        let result = state.read_agent_rule_registry().clear();
        serde_json::to_value(result)
            .map_err(|error| format!("serialize Agent rule cleanup: {error}"))
    })
    .await
}

fn read_diagnostic_logs(
    data_dir: &Path,
    params: ReadDiagnosticLogsParams,
) -> Result<Value, ControlError> {
    let query = params
        .query
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if query.is_some_and(|value| value.chars().count() > 128 || value.chars().any(char::is_control))
    {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "diagnostic query must be at most 128 characters and contain no control characters",
        ));
    }
    if params.max_lines == 0 || params.max_lines > DIAGNOSTIC_LOG_MAX_LINES {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            format!("diagnostic maxLines must be between 1 and {DIAGNOSTIC_LOG_MAX_LINES}."),
        ));
    }
    let max_lines = params.max_lines;
    let level = params.level.unwrap_or(DiagnosticLogLevel::Any);
    let app_logs = if params.include_app_log {
        read_app_log_evidence(query, level, max_lines)?
    } else {
        Vec::new()
    };
    let (audit_entries, audit_truncated) = if params.include_audit_log {
        read_audit_evidence(data_dir, query, max_lines)?
    } else {
        (Vec::new(), false)
    };
    Ok(json!({
        "available": true,
        "appLog": {
            "query": query,
            "level": serde_json::to_value(level).unwrap_or(Value::Null),
            "maxLines": max_lines,
            "files": app_logs,
        },
        "auditLog": {
            "query": query,
            "maxEntries": DIAGNOSTIC_AUDIT_MAX_ENTRIES,
            "truncated": audit_truncated,
            "entries": audit_entries,
        },
        "limits": {
            "maxLines": DIAGNOSTIC_LOG_MAX_LINES,
            "maxBytes": DIAGNOSTIC_LOG_MAX_BYTES,
            "maxAuditEntries": DIAGNOSTIC_AUDIT_MAX_ENTRIES,
        }
    }))
}

#[derive(Default)]
struct DiagnosticFileEvidence {
    path: String,
    matched_lines: usize,
    truncated: bool,
    lines: Vec<String>,
}

fn read_app_log_evidence(
    query: Option<&str>,
    level: DiagnosticLogLevel,
    max_lines: usize,
) -> Result<Vec<Value>, ControlError> {
    read_app_log_evidence_for_files(
        &crate::dev_logger::diagnostic_log_files(),
        query,
        level,
        max_lines,
    )
}

fn read_app_log_evidence_for_files(
    files: &[PathBuf],
    query: Option<&str>,
    level: DiagnosticLogLevel,
    max_lines: usize,
) -> Result<Vec<Value>, ControlError> {
    let mut remaining_lines = max_lines;
    let mut remaining_bytes = DIAGNOSTIC_LOG_MAX_BYTES;
    let mut evidence = Vec::new();
    for path in files {
        let mut file_evidence = DiagnosticFileEvidence {
            path: path.display().to_string(),
            ..DiagnosticFileEvidence::default()
        };
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(ControlError::new(
                    "LOG_UNAVAILABLE",
                    format!("read AIProxy log {}: {error}", path.display()),
                ))
            }
        };
        let reader = BufReader::new(file);
        let mut selected = VecDeque::new();
        for line in reader.lines() {
            let line = line.map_err(|error| {
                ControlError::new(
                    "LOG_UNAVAILABLE",
                    format!("read AIProxy log {}: {error}", path.display()),
                )
            })?;
            if !line_matches_query(&line, query) || !line_matches_level(&line, level) {
                continue;
            }
            file_evidence.matched_lines += 1;
            if selected.len() >= max_lines {
                file_evidence.truncated = true;
                selected.pop_front();
            }
            selected.push_back(line);
        }
        // Keep the newest matches first while preserving each file's order.
        let selected = selected.into_iter().rev().collect::<Vec<_>>();
        for line in selected {
            let line_bytes = line.len();
            if remaining_lines == 0 || line_bytes > remaining_bytes {
                file_evidence.truncated = true;
                break;
            }
            file_evidence.lines.push(line);
            remaining_lines -= 1;
            remaining_bytes -= line_bytes;
        }
        if !file_evidence.lines.is_empty() {
            evidence.push(json!({
                "path": file_evidence.path,
                "matchedLines": file_evidence.matched_lines,
                "returnedLines": file_evidence.lines.len(),
                "truncated": file_evidence.truncated,
                "lines": file_evidence.lines,
            }));
        }
        if remaining_lines == 0 || remaining_bytes == 0 {
            break;
        }
    }
    Ok(evidence)
}

fn read_audit_evidence(
    data_dir: &Path,
    query: Option<&str>,
    max_lines: usize,
) -> Result<(Vec<Value>, bool), ControlError> {
    let path = data_dir.join("agent-audit.jsonl");
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), false))
        }
        Err(error) => {
            return Err(ControlError::new(
                "LOG_UNAVAILABLE",
                format!("read Agent audit log {}: {error}", path.display()),
            ))
        }
    };
    let max_entries = max_lines
        .saturating_mul(2)
        .clamp(1, DIAGNOSTIC_AUDIT_MAX_ENTRIES);
    let reader = BufReader::new(file);
    let mut entries = VecDeque::new();
    let mut matched_entries = 0usize;
    for line in reader.lines() {
        let line = line.map_err(|error| {
            ControlError::new(
                "LOG_UNAVAILABLE",
                format!("read Agent audit log {}: {error}", path.display()),
            )
        })?;
        if line.trim().is_empty() {
            continue;
        }
        if !line_matches_query(&line, query) {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        matched_entries += 1;
        if entries.len() == max_entries {
            entries.pop_front();
        }
        entries.push_back(entry);
    }
    let truncated = matched_entries > max_entries;
    Ok((entries.into_iter().rev().collect(), truncated))
}

fn line_matches_query(line: &str, query: Option<&str>) -> bool {
    let Some(query) = query else {
        return true;
    };
    line.to_lowercase().contains(&query.to_lowercase())
}

fn line_matches_level(line: &str, level: DiagnosticLogLevel) -> bool {
    match level {
        DiagnosticLogLevel::Any => true,
        DiagnosticLogLevel::Error => line_has_level(line, "ERROR") || line_has_panic_event(line),
        DiagnosticLogLevel::Warning => {
            line_has_level(line, "WARN")
                || line_has_level(line, "ERROR")
                || line_has_panic_event(line)
        }
    }
}

fn line_has_panic_event(line: &str) -> bool {
    line.contains("event=\"panic\"") || line.contains("event=panic")
}

fn line_has_level(line: &str, level: &str) -> bool {
    let upper = line.to_ascii_uppercase();
    upper.starts_with(level)
        || upper.contains(&format!(" {level} "))
        || upper.ends_with(&format!(" {level}"))
}

async fn get_status(state: Arc<AppState>) -> Result<Value, ControlError> {
    let status = state.read_status();
    let workspaces = state
        .read_workspace_manager()
        .list()
        .iter()
        .map(|workspace| workspace_status_json(workspace, &status))
        .collect::<Vec<_>>();
    let cert_state = Arc::clone(&state);
    let certificate =
        tauri::async_runtime::spawn_blocking(move || get_certificate_status_impl(cert_state))
            .await
            .map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("certificate status task: {error}"),
                )
            })?
            .map_err(control_error)?;
    Ok(json!({
        "appRunning": true,
        "controlAvailable": true,
        "protocolVersion": CONTROL_PROTOCOL_VERSION,
        "appVersion": env!("CARGO_PKG_VERSION"),
        "capture": {
            "status": if status.running { "running" } else { "stopped" },
            "running": status.running,
            "port": status.port,
            "sslEnabled": status.ssl_enabled,
            "http2Enabled": status.http2_enabled,
            "startedAt": status.started_at,
        },
        "activeWorkspaceId": status.active_workspace_id,
        "workspaces": workspaces,
        "certificate": certificate,
        "systemProxy": {
            "known": true,
            "enabled": status.system_proxy_enabled,
        },
        "systemProxyRecoveryWarning": status.system_proxy_recovery_warning,
        "nextSteps": next_steps(&status, &certificate),
    }))
}

fn next_steps(
    status: &crate::bootstrap::BootstrapStatus,
    certificate: &crate::bootstrap::CertificateStateSnapshot,
) -> Vec<&'static str> {
    let trusted = certificate.trusted && !certificate.trust_check_failed;
    let mut steps = Vec::new();
    if certificate.cert_path.is_none() {
        steps.push("Generate a root certificate.");
    }
    if certificate.cert_path.is_some() && !trusted {
        if certificate.trust_check_failed {
            // O-2: an unverifiable probe must not send the user through the
            // install/trust prompt; ask for a retry/diagnosis instead.
            steps.push("Could not verify certificate trust on this platform. Retry the certificate status check instead of reinstalling the certificate.");
        } else {
            steps.push("Open the certificate installer and complete platform trust.");
        }
    }
    if !status.running {
        steps.push("Start capture using the saved workspace configuration.");
    } else if status.ssl_enabled && !trusted {
        if certificate.trust_check_failed {
            steps.push("HTTPS interception could not be verified: the certificate trust probe failed. Retry the certificate status check.");
        } else {
            steps.push(
                "HTTPS clients will reject interception until the root certificate is trusted.",
            );
        }
    }
    if status.running && !status.system_proxy_enabled {
        steps.push("Optionally enable the system proxy after certificate trust is verified.");
    }
    steps
}

/// O-2: GenerateCertificate payload. A failed trust probe is "unknown", not
/// "not trusted": keep `trusted=false` as the conservative status but do not
/// tell the Agent to send the user into the installer based on that alone.
fn generate_certificate_payload(status: &crate::bootstrap::CertificateStateSnapshot) -> Value {
    let trusted = status.trusted && !status.trust_check_failed;
    let next_step = if trusted {
        "Certificate is trusted. SSL capture can be enabled."
    } else if status.trust_check_failed {
        "Could not verify certificate trust on this platform. Retry certificate status and diagnostics before asking the user to reinstall the certificate."
    } else {
        "Call open_certificate_installer and have the user complete the platform certificate-trust prompt."
    };
    json!({
        "status": status,
        "userActionRequired": !trusted,
        "nextStep": next_step,
    })
}

/// O-2: start_capture warnings. A failed trust probe is surfaced as an
/// unverified state with its reason, never as an explicit "not trusted" warning
/// that implies the user has to install/trust the certificate again.
fn start_capture_warnings(
    ssl_enabled: bool,
    certificate: &crate::bootstrap::CertificateStateSnapshot,
) -> Vec<String> {
    let trusted = certificate.trusted && !certificate.trust_check_failed;
    if !ssl_enabled || trusted {
        return Vec::new();
    }
    if certificate.trust_check_failed {
        let reason = certificate
            .trust_error
            .as_deref()
            .unwrap_or("unknown probe failure");
        return vec![format!(
            "Capture is running, but certificate trust could not be verified on this platform ({reason}). Retry the certificate status check; do not reinstall the certificate based on this failure alone."
        )];
    }
    vec![
        "Capture is running, but the root certificate is not trusted. HTTPS clients will reject intercepted connections until trust is installed."
            .to_string(),
    ]
}

async fn configure_workspace(
    state: Arc<AppState>,
    params: ConfigureWorkspaceParams,
) -> Result<Value, ControlError> {
    // Keep the apply decision and the restart in the same lifecycle operation.
    // Otherwise a stop during persistence can be undone by the stale decision.
    let guard = state.proxy_op_lock().lock().await;
    let status = state.read_status();
    let workspace_id = params
        .workspace_id
        .or_else(|| status.active_workspace_id.clone())
        .unwrap_or_else(|| "default".to_string());
    if state.read_workspace_manager().load(&workspace_id).is_none() {
        return Err(ControlError::new(
            "WORKSPACE_NOT_FOUND",
            format!("Workspace not found: {workspace_id}"),
        ));
    }
    let workspace = update_workspace_impl(
        UpdateWorkspaceInput {
            workspace_id: workspace_id.clone(),
            name: None,
            proxy_port: params.proxy_port,
            ssl_enabled: params.ssl_enabled,
            http2_enabled: params.http2_enabled,
            verify_upstream_tls: None,
            tls_verify_hosts: None,
            ssl_blind_hosts: params.ssl_blind_hosts,
            upstream_proxy: None,
            ssl_proxying: params.ssl_proxying.map(|settings| {
                aiproxy_proxy_core::SslProxyingSettings {
                    include_enabled: settings.include_enabled,
                    exclude_enabled: settings.exclude_enabled,
                    include: settings
                        .include
                        .into_iter()
                        .map(|entry| aiproxy_proxy_core::SslProxyEntry {
                            pattern: entry.pattern,
                            enabled: entry.enabled,
                        })
                        .collect(),
                    exclude: settings
                        .exclude
                        .into_iter()
                        .map(|entry| aiproxy_proxy_core::SslProxyEntry {
                            pattern: entry.pattern,
                            enabled: entry.enabled,
                        })
                        .collect(),
                }
            }),
        },
        Arc::clone(&state),
    )
    .await
    .map_err(control_error)?;

    let apply_now = params.apply_now.unwrap_or(true);
    let should_restart = apply_now
        && status.running
        && status.active_workspace_id.as_deref() == Some(workspace_id.as_str());
    if !should_restart {
        let warning = if !apply_now {
            "The workspace configuration was saved. applyNow=false, so the running proxy was left unchanged."
        } else if status.running {
            "The running proxy belongs to a different workspace; the saved settings apply on its next start."
        } else {
            "The workspace configuration was saved and will apply on the next capture start."
        };
        return Ok(json!({
            "workspace": workspace_status_json(&workspace, &status),
            "saved": true,
            "applied": false,
            "restarted": false,
            "warning": warning,
        }));
    }

    let restart = start_proxy_locked(
        StartProxyInput {
            workspace_id,
            port: Some(workspace.proxy_port),
            enable_ssl: Some(workspace.ssl_enabled),
            enable_http2: Some(workspace.http2_enabled),
        },
        Arc::clone(&state),
        &guard,
    )
    .await;
    // Restart recovery can restore the OS proxy and update the workspace's
    // saved preference, even when the restart itself returns an error.
    let workspace = current_workspace_status(&state, &workspace.id)?;
    match restart {
        Ok(proxy_status) => Ok(json!({
            "workspace": workspace,
            "saved": true,
            "applied": true,
            "restarted": true,
            "proxyStatus": proxy_status,
        })),
        Err(error) => Ok(json!({
            "workspace": workspace,
            "saved": true,
            "applied": false,
            "restarted": false,
            "warning": "The workspace configuration was saved, but the proxy restart failed.",
            "restartError": control_error(error),
        })),
    }
}

async fn start_capture(
    state: Arc<AppState>,
    workspace_id: Option<String>,
) -> Result<Value, ControlError> {
    let guard = state.proxy_op_lock().lock().await;
    let status = state.read_status();
    let workspace_id = workspace_id
        .or_else(|| status.active_workspace_id.clone())
        .unwrap_or_else(|| "default".to_string());
    let workspace = state
        .read_workspace_manager()
        .load(&workspace_id)
        .ok_or_else(|| {
            ControlError::new(
                "WORKSPACE_NOT_FOUND",
                format!("Workspace not found: {workspace_id}"),
            )
        })?;
    let started = start_proxy_locked(
        StartProxyInput {
            workspace_id,
            port: Some(workspace.proxy_port),
            enable_ssl: Some(workspace.ssl_enabled),
            enable_http2: Some(workspace.http2_enabled),
        },
        Arc::clone(&state),
        &guard,
    )
    .await
    .map_err(control_error)?;
    drop(guard);
    let cert_state = Arc::clone(&state);
    let certificate =
        tauri::async_runtime::spawn_blocking(move || get_certificate_status_impl(cert_state))
            .await
            .map_err(|error| {
                ControlError::new(
                    "INTERNAL_ERROR",
                    format!("certificate status task: {error}"),
                )
            })?
            .map_err(control_error)?;
    let warnings = start_capture_warnings(started.ssl_enabled, &certificate);
    Ok(json!({
        "status": started,
        "certificate": certificate,
        "warnings": warnings,
    }))
}

async fn stop_capture(
    state: Arc<AppState>,
    workspace_id: Option<String>,
) -> Result<Value, ControlError> {
    let guard = state.proxy_op_lock().lock().await;
    let active_workspace_id = state
        .read_status()
        .active_workspace_id
        .unwrap_or_else(|| "default".to_string());
    ensure_active_workspace(workspace_id.as_deref(), &active_workspace_id)?;
    let status = stop_proxy_locked(&state, active_workspace_id, "agent_request", &guard).await;
    Ok(stop_capture_payload(status))
}

fn ensure_active_workspace(
    requested: Option<&str>,
    active_workspace_id: &str,
) -> Result<(), ControlError> {
    if requested.is_some_and(|requested| requested != active_workspace_id) {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            format!(
                "stopCapture only stops the active workspace ({active_workspace_id}). Omit workspaceId or pass the active workspace id."
            ),
        ));
    }
    Ok(())
}

fn stop_capture_payload(status: crate::bootstrap::BootstrapStatus) -> Value {
    let warnings = status
        .system_proxy_recovery_warning
        .iter()
        .cloned()
        .collect::<Vec<_>>();
    let system_proxy_restore_failed =
        status.system_proxy_enabled && status.system_proxy_recovery_warning.is_some();
    json!({
        "status": status,
        "systemProxyRestoreFailed": system_proxy_restore_failed,
        "warnings": warnings,
    })
}

async fn set_system_proxy(state: Arc<AppState>, enabled: bool) -> Result<Value, ControlError> {
    let status = if enabled {
        enable_system_proxy_impl(Arc::clone(&state)).await
    } else {
        disable_system_proxy_impl(Arc::clone(&state)).await
    }
    .map_err(control_error)?;
    Ok(json!({ "status": status }))
}

fn ensure_permission(
    config: &AgentAccessConfig,
    operation: &ControlOperation,
    extra_permissions: &[ControlPermission],
) -> Result<(), ControlError> {
    for permission in required_permissions_for(operation, extra_permissions) {
        if control_permission_enabled(config, permission) {
            continue;
        }
        let capability = capability_for_control_permission(permission);
        if config.grant_request_policy.get(&capability) != Some(&AgentGrantRequestPolicy::Ask) {
            return Err(ControlError::new(
                permission.denied_code(),
                format!(
                    "Agent control permission {} is disabled in AIProxy Settings > Agent Access.",
                    permission_name(permission)
                ),
            ));
        }
    }
    Ok(())
}

fn required_permissions_for(
    operation: &ControlOperation,
    extra_permissions: &[ControlPermission],
) -> Vec<ControlPermission> {
    let mut permissions = operation.required_permissions();
    for permission in extra_permissions {
        if !permissions.contains(permission) {
            permissions.push(*permission);
        }
    }
    permissions
}

fn control_permission_enabled(config: &AgentAccessConfig, permission: ControlPermission) -> bool {
    match permission {
        ControlPermission::ReadBodies => config.permissions.read_bodies,
        ControlPermission::ControlCapture => config.permissions.control_capture,
        ControlPermission::ControlSystemProxy => config.permissions.control_system_proxy,
        ControlPermission::ManageThrottling => config.permissions.manage_throttling,
        ControlPermission::ManageCertificates => config.permissions.manage_certificates,
        ControlPermission::DeleteSessions => config.permissions.delete_sessions,
        ControlPermission::SendRequests => config.permissions.send_requests,
        ControlPermission::ComposeRequests => config.permissions.compose_requests,
        ControlPermission::ManageRules => config.permissions.manage_rules,
        ControlPermission::ManageAutomation => config.permissions.manage_automation,
        ControlPermission::ManageUserAutomation => config.permissions.manage_user_automation,
        ControlPermission::ManageScripts => config.permissions.manage_scripts,
        ControlPermission::ManageCrossHostMappings => config.permissions.manage_cross_host_mappings,
        ControlPermission::ManageProxiedVerification => {
            config.permissions.manage_proxied_verification
        }
        ControlPermission::ManageGlobalAutomation => config.permissions.manage_global_automation,
    }
}

fn capability_for_control_permission(permission: ControlPermission) -> AgentCapability {
    match permission {
        ControlPermission::ReadBodies => AgentCapability::ReadBodies,
        ControlPermission::ControlCapture => AgentCapability::ControlCapture,
        ControlPermission::ControlSystemProxy => AgentCapability::ControlSystemProxy,
        ControlPermission::ManageThrottling => AgentCapability::ManageThrottling,
        ControlPermission::ManageCertificates => AgentCapability::ManageCertificates,
        ControlPermission::DeleteSessions => AgentCapability::DeleteSessions,
        ControlPermission::SendRequests => AgentCapability::SendRequests,
        ControlPermission::ComposeRequests => AgentCapability::ComposeRequests,
        ControlPermission::ManageRules => AgentCapability::ManageRules,
        ControlPermission::ManageAutomation => AgentCapability::ManageAutomation,
        ControlPermission::ManageUserAutomation => AgentCapability::ManageUserAutomation,
        ControlPermission::ManageScripts => AgentCapability::ManageScripts,
        ControlPermission::ManageCrossHostMappings => AgentCapability::ManageCrossHostMappings,
        ControlPermission::ManageProxiedVerification => AgentCapability::ManageProxiedVerification,
        ControlPermission::ManageGlobalAutomation => AgentCapability::ManageGlobalAutomation,
    }
}

fn permission_name(permission: ControlPermission) -> &'static str {
    match permission {
        ControlPermission::ReadBodies => "readBodies",
        ControlPermission::ControlCapture => "controlCapture",
        ControlPermission::ControlSystemProxy => "controlSystemProxy",
        ControlPermission::ManageThrottling => "manageThrottling",
        ControlPermission::ManageCertificates => "manageCertificates",
        ControlPermission::DeleteSessions => "deleteSessions",
        ControlPermission::SendRequests => "sendRequests",
        ControlPermission::ComposeRequests => "composeRequests",
        ControlPermission::ManageRules => "manageRules",
        ControlPermission::ManageAutomation => "manageAutomation",
        ControlPermission::ManageUserAutomation => "manageUserAutomation",
        ControlPermission::ManageScripts => "manageScripts",
        ControlPermission::ManageCrossHostMappings => "manageCrossHostMappings",
        ControlPermission::ManageProxiedVerification => "manageProxiedVerification",
        ControlPermission::ManageGlobalAutomation => "manageGlobalAutomation",
    }
}

fn validate_operation(operation: &ControlOperation) -> Result<(), ControlError> {
    match operation {
        ControlOperation::SendRequest(params) => crate::agent_send::validate_params(params)?,
        ControlOperation::GetThrottleStatus(params) => {
            if let Some(id) = &params.workspace_id {
                validate_id(id, "workspaceId")?;
            }
        }
        ControlOperation::SetThrottleProfile(params) => {
            validate_id(&params.workspace_id, "workspaceId")?;
            params
                .validate()
                .map_err(|message| ControlError::new("INVALID_ARGUMENT", message))?;
            if let Some(id) = &params.profile_id {
                validate_id(id, "profileId")?;
            }
        }
        ControlOperation::SetThrottleEndpoint(params) => {
            validate_id(&params.workspace_id, "workspaceId")?;
            params
                .validate()
                .map_err(|message| ControlError::new("INVALID_ARGUMENT", message))?;
            crate::agent_throttling::validate_endpoint_url(&params.url)?;
        }
        ControlOperation::ConfigureWorkspace(params) => {
            if !has_workspace_change(params) {
                return Err(ControlError::new(
                    "INVALID_ARGUMENT",
                    "configureWorkspace requires at least one workspace setting to change.",
                ));
            }
            if params.proxy_port == Some(0) {
                return Err(ControlError::new(
                    "INVALID_ARGUMENT",
                    "proxyPort must be between 1 and 65535.",
                ));
            }
            if let Some(id) = &params.workspace_id {
                validate_id(id, "workspaceId")?;
            }
            if params
                .ssl_blind_hosts
                .as_ref()
                .is_some_and(|hosts| hosts.len() > 500)
            {
                return Err(ControlError::new(
                    "INVALID_ARGUMENT",
                    "sslBlindHosts accepts at most 500 entries.",
                ));
            }
            if params
                .ssl_blind_hosts
                .as_ref()
                .is_some_and(|hosts| hosts.iter().any(|host| host.trim().is_empty()))
            {
                return Err(ControlError::new(
                    "INVALID_ARGUMENT",
                    "sslBlindHosts must not contain empty entries.",
                ));
            }
            if let Some(policy) = &params.ssl_proxying {
                if policy.include.len() > 500 || policy.exclude.len() > 500 {
                    return Err(ControlError::new(
                        "INVALID_ARGUMENT",
                        "SSL proxying include/exclude lists accept at most 500 entries each.",
                    ));
                }
                if policy
                    .include
                    .iter()
                    .chain(policy.exclude.iter())
                    .any(|entry| entry.pattern.len() > 1024)
                {
                    return Err(ControlError::new(
                        "INVALID_ARGUMENT",
                        "An SSL proxying pattern exceeds the 1024 byte limit.",
                    ));
                }
                if policy
                    .include
                    .iter()
                    .chain(policy.exclude.iter())
                    .any(|entry| entry.pattern.trim().is_empty())
                {
                    return Err(ControlError::new(
                        "INVALID_ARGUMENT",
                        "SSL proxying patterns must not be empty.",
                    ));
                }
            }
        }
        ControlOperation::StartCapture(params) | ControlOperation::StopCapture(params) => {
            if let Some(id) = &params.workspace_id {
                validate_id(id, "workspaceId")?;
            }
        }
        ControlOperation::DeleteSessions(params) => {
            if params.session_ids.is_empty() || params.session_ids.len() > 200 {
                return Err(ControlError::new(
                    "INVALID_ARGUMENT",
                    "deleteSessions accepts 1-200 session ids.",
                ));
            }
            if params
                .session_ids
                .iter()
                .any(|id| id.trim().is_empty() || id.len() > 256)
            {
                return Err(ControlError::new(
                    "INVALID_ARGUMENT",
                    "Each session id must be 1-256 bytes.",
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

fn has_workspace_change(params: &ConfigureWorkspaceParams) -> bool {
    params.proxy_port.is_some()
        || params.ssl_enabled.is_some()
        || params.http2_enabled.is_some()
        || params.ssl_blind_hosts.is_some()
        || params.ssl_proxying.is_some()
}

fn validate_id(id: &str, field: &str) -> Result<(), ControlError> {
    if id.trim().is_empty() || id.len() > 128 {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            format!("{field} must be 1-128 bytes."),
        ));
    }
    Ok(())
}

fn control_error(error: impl Into<String>) -> ControlError {
    let message = error.into();
    if let Ok(value) = serde_json::from_str::<Value>(&message)
        && let (Some(code), Some(message)) = (
            value.get("code").and_then(Value::as_str),
            value.get("message").and_then(Value::as_str),
        )
    {
        let mut control_error = ControlError::new(code, message);
        if let Some(details) = value.get("details") {
            control_error = control_error.with_details(details.clone());
        }
        return control_error;
    }
    ControlError::new("INTERNAL_ERROR", message)
}

fn current_workspace_status(state: &AppState, id: &str) -> Result<Value, ControlError> {
    let workspace = state.read_workspace_manager().load(id).ok_or_else(|| {
        ControlError::new("WORKSPACE_NOT_FOUND", format!("Workspace not found: {id}"))
    })?;
    Ok(workspace_status_json(&workspace, &state.read_status()))
}

/// Return only workspace state that is useful for Agent decisions. In
/// particular, never include upstream-proxy credentials in a control response.
fn workspace_status_json(
    workspace: &crate::workspace::WorkspaceData,
    status: &crate::bootstrap::BootstrapStatus,
) -> Value {
    let runtime_status = if status.active_workspace_id.as_deref() != Some(workspace.id.as_str()) {
        "unknown"
    } else if status.running {
        "running"
    } else {
        "stopped"
    };
    json!({
        "workspaceId": workspace.id,
        "name": workspace.name,
        "proxyPort": workspace.proxy_port,
        "sslEnabled": workspace.ssl_enabled,
        "http2Enabled": workspace.http2_enabled,
        "systemProxyEnabled": workspace.system_proxy_enabled,
        "verifyUpstreamTls": workspace.verify_upstream_tls,
        "tlsVerifyHosts": workspace.tls_verify_hosts,
        "sslBlindHosts": workspace.ssl_blind_hosts,
        "sslProxying": workspace.ssl_proxying,
        "upstreamProxyConfigured": workspace.upstream_proxy.is_some(),
        "upstreamProxyEnabled": workspace
            .upstream_proxy
            .as_ref()
            .is_some_and(|settings| settings.enabled),
        "runtimeStatus": runtime_status,
    })
}

#[cfg(test)]
#[path = "agent_control_patch_reconnect_tests.rs"]
mod patch_reconnect_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use aiproxy_mcp::config::{write_config, AgentAccessConfig, AgentAccessPermissions};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn control_request(operation: ControlOperation) -> ControlRequest {
        ControlRequest {
            protocol_version: CONTROL_PROTOCOL_VERSION,
            request_id: "request-1".to_string(),
            token: TOKEN.to_string(),
            client_name: Some("codex".to_string()),
            client_version: Some("1.0".to_string()),
            agent_instance_id: None,
            grant_ids: Vec::new(),
            action_fingerprint: None,
            operation,
        }
    }

    fn write_agent_config(data_dir: &Path, enabled: bool, permissions: AgentAccessPermissions) {
        write_config(
            &data_dir.join("agent-access.json"),
            &AgentAccessConfig {
                enabled,
                permissions,
                ..AgentAccessConfig::default()
            },
        )
        .unwrap();
    }

    fn all_control_permissions() -> AgentAccessPermissions {
        AgentAccessPermissions {
            control_capture: true,
            control_system_proxy: true,
            manage_certificates: true,
            delete_sessions: true,
            ..AgentAccessPermissions::default()
        }
    }

    #[test]
    fn patch_wait_rechecks_read_permissions_on_desktop() {
        let directory = tempfile::tempdir().unwrap();
        let request = control_request(ControlOperation::WaitForSessionPatch(
            aiproxy_agent_control::WaitForSessionPatchParams {
                change_id: "change-1".into(),
                timeout_ms: 1000,
                after_watermark: None,
            },
        ));
        let mut config = AgentAccessConfig {
            enabled: true,
            ..Default::default()
        };
        config.permissions.manage_automation = true;
        config
            .grant_request_policy
            .insert(AgentCapability::ReadBodies, AgentGrantRequestPolicy::Deny);
        for (sessions, bodies, code) in [
            (false, true, "PERMISSION_DENIED"),
            (true, false, "PERMISSION_DENIED"),
        ] {
            config.permissions.read_sessions = sessions;
            config.permissions.read_bodies = bodies;
            write_config(&directory.path().join("agent-access.json"), &config).unwrap();
            assert_eq!(
                preflight_request(TOKEN, directory.path(), &request)
                    .unwrap_err()
                    .code,
                code
            );
        }
    }

    #[test]
    fn explicit_history_body_values_require_both_read_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let history = |required| {
            control_request(ControlOperation::GetAutomationChange(
                aiproxy_agent_control::GetAutomationChangeParams {
                    change_id: "change".into(),
                    include_body_values: required,
                },
            ))
        };
        let mut config = AgentAccessConfig {
            enabled: true,
            ..Default::default()
        };
        config.permissions.manage_automation = true;
        config
            .grant_request_policy
            .insert(AgentCapability::ReadBodies, AgentGrantRequestPolicy::Deny);
        for (sessions, bodies) in [(false, true), (true, false)] {
            config.permissions.read_sessions = sessions;
            config.permissions.read_bodies = bodies;
            write_config(&dir.path().join("agent-access.json"), &config).unwrap();
            assert_eq!(
                preflight_request(TOKEN, dir.path(), &history(true))
                    .unwrap_err()
                    .code,
                "PERMISSION_DENIED"
            );
            preflight_request(TOKEN, dir.path(), &history(false)).unwrap();
        }
        config
            .grant_request_policy
            .insert(AgentCapability::ReadBodies, AgentGrantRequestPolicy::Ask);
        write_config(&dir.path().join("agent-access.json"), &config).unwrap();
        assert_eq!(
            preflight_request(TOKEN, dir.path(), &history(true))
                .unwrap_err()
                .code,
            "APPROVAL_REQUIRED"
        );
    }

    #[test]
    fn preflight_accepts_an_authorized_control_request() {
        let directory = tempfile::tempdir().unwrap();
        write_agent_config(directory.path(), true, all_control_permissions());
        let request = control_request(ControlOperation::StopCapture(
            aiproxy_agent_control::WorkspaceParams::default(),
        ));

        preflight_request(TOKEN, directory.path(), &request).unwrap();
        assert!(directory.path().join("agent-audit.jsonl").is_file());
    }

    #[test]
    fn temporary_capabilities_are_forwarded_to_the_automation_domain() {
        let config = AgentAccessConfig::default();
        let mut temporary = BTreeSet::new();
        temporary.insert(AgentCapability::ManageAutomation);
        temporary.insert(AgentCapability::ManageProxiedVerification);

        let permissions = automation_permissions(&config, &temporary);

        assert!(permissions.manage_automation);
        assert!(permissions.manage_proxied_verification);
        assert!(!permissions.manage_user_automation);
    }

    #[test]
    fn consuming_a_grant_rechecks_the_current_request_policy() {
        let directory = tempfile::tempdir().unwrap();
        let mut config = AgentAccessConfig {
            enabled: true,
            ..AgentAccessConfig::default()
        };
        config
            .grant_request_policy
            .insert(AgentCapability::ReadBodies, AgentGrantRequestPolicy::Deny);
        write_config(&directory.path().join("agent-access.json"), &config).unwrap();
        let mut request = control_request(ControlOperation::ConsumeAgentGrant(
            aiproxy_agent_control::ConsumeAgentGrantParams {
                patch_read: None,
                grant_id: "grant_1".to_string(),
                capability: AgentCapability::ReadBodies,
                action_fingerprint: "sha256:a".to_string(),
            },
        ));
        request.agent_instance_id = Some("mcp_1".to_string());

        assert_eq!(
            preflight_request(TOKEN, directory.path(), &request)
                .unwrap_err()
                .code,
            "GRANT_POLICY_DENIED"
        );
    }

    #[test]
    fn preflight_rejects_protocol_and_token_mismatches() {
        let directory = tempfile::tempdir().unwrap();
        write_agent_config(directory.path(), true, all_control_permissions());
        let mut request = control_request(ControlOperation::ClearSessions);
        for version in [CONTROL_PROTOCOL_VERSION - 1, CONTROL_PROTOCOL_VERSION + 1] {
            request.protocol_version = version;
            assert_eq!(
                preflight_request(TOKEN, directory.path(), &request)
                    .unwrap_err()
                    .code,
                "CONTROL_UNAVAILABLE"
            );
        }

        request.protocol_version = CONTROL_PROTOCOL_VERSION;
        request.token = "fedcba9876543210fedcba9876543210".to_string();
        assert_eq!(
            preflight_request(TOKEN, directory.path(), &request)
                .unwrap_err()
                .code,
            "CONTROL_PERMISSION_DENIED"
        );
    }

    #[test]
    fn preflight_rejects_disabled_agent_access_and_disabled_permission_groups() {
        let directory = tempfile::tempdir().unwrap();
        write_agent_config(directory.path(), false, all_control_permissions());
        let request = control_request(ControlOperation::ClearSessions);
        assert_eq!(
            preflight_request(TOKEN, directory.path(), &request)
                .unwrap_err()
                .code,
            "CONTROL_PERMISSION_DENIED"
        );

        write_agent_config(directory.path(), true, AgentAccessPermissions::default());
        assert_eq!(
            preflight_request(TOKEN, directory.path(), &request)
                .unwrap_err()
                .code,
            "CONTROL_PERMISSION_DENIED"
        );
    }

    #[test]
    fn preflight_rejects_invalid_delete_arguments_before_dispatch() {
        let directory = tempfile::tempdir().unwrap();
        write_agent_config(directory.path(), true, all_control_permissions());
        let request = control_request(ControlOperation::DeleteSessions(
            aiproxy_agent_control::DeleteSessionsParams {
                session_ids: vec![" ".to_string()],
            },
        ));
        assert_eq!(
            preflight_request(TOKEN, directory.path(), &request)
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn preflight_rejects_an_empty_workspace_update() {
        let directory = tempfile::tempdir().unwrap();
        write_agent_config(directory.path(), true, all_control_permissions());
        let request = control_request(ControlOperation::ConfigureWorkspace(
            aiproxy_agent_control::ConfigureWorkspaceParams::default(),
        ));
        assert_eq!(
            preflight_request(TOKEN, directory.path(), &request)
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn preflight_rejects_empty_ssl_entries() {
        let directory = tempfile::tempdir().unwrap();
        write_agent_config(directory.path(), true, all_control_permissions());
        let empty_blind_host = control_request(ControlOperation::ConfigureWorkspace(
            aiproxy_agent_control::ConfigureWorkspaceParams {
                ssl_blind_hosts: Some(vec![" ".to_string()]),
                ..aiproxy_agent_control::ConfigureWorkspaceParams::default()
            },
        ));
        assert_eq!(
            preflight_request(TOKEN, directory.path(), &empty_blind_host)
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );

        let empty_pattern = control_request(ControlOperation::ConfigureWorkspace(
            aiproxy_agent_control::ConfigureWorkspaceParams {
                ssl_proxying: Some(aiproxy_agent_control::SslProxyingSettingsDto {
                    include_enabled: true,
                    exclude_enabled: false,
                    include: vec![aiproxy_agent_control::SslProxyEntryDto {
                        pattern: " ".to_string(),
                        enabled: true,
                    }],
                    exclude: Vec::new(),
                }),
                ..aiproxy_agent_control::ConfigureWorkspaceParams::default()
            },
        ));
        assert_eq!(
            preflight_request(TOKEN, directory.path(), &empty_pattern)
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn preflight_rejects_a_workspace_id_without_settings() {
        let directory = tempfile::tempdir().unwrap();
        write_agent_config(directory.path(), true, all_control_permissions());
        let request = control_request(ControlOperation::ConfigureWorkspace(
            aiproxy_agent_control::ConfigureWorkspaceParams {
                workspace_id: Some("default".to_string()),
                ..aiproxy_agent_control::ConfigureWorkspaceParams::default()
            },
        ));
        assert_eq!(
            preflight_request(TOKEN, directory.path(), &request)
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn stop_capture_only_accepts_the_active_workspace() {
        assert!(ensure_active_workspace(None, "default").is_ok());
        assert!(ensure_active_workspace(Some("default"), "default").is_ok());
        assert_eq!(
            ensure_active_workspace(Some("other"), "default")
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn stop_capture_payload_exposes_a_failed_system_proxy_restore() {
        let status = crate::bootstrap::BootstrapStatus {
            system_proxy_enabled: true,
            system_proxy_recovery_warning: Some("restore failed".to_string()),
            ..crate::bootstrap::BootstrapStatus::default()
        };
        let payload = stop_capture_payload(status);
        assert_eq!(payload["systemProxyRestoreFailed"], true);
        assert_eq!(payload["warnings"][0], "restore failed");
    }

    fn certificate_snapshot(
        cert_path: Option<&str>,
        trusted: bool,
        trust_check_failed: bool,
        trust_error: Option<&str>,
    ) -> crate::bootstrap::CertificateStateSnapshot {
        crate::bootstrap::CertificateStateSnapshot {
            cert_path: cert_path.map(str::to_string),
            fingerprint: cert_path.map(|_| "AA:BB".to_string()),
            trusted,
            platform: "windows".to_string(),
            trust_check_failed,
            trust_error: trust_error.map(str::to_string),
        }
    }

    // O-2: Agent control diagnostics must not send an Agent through the
    // install/trust prompt when the platform trust probe failed (Unknown).
    #[test]
    fn next_steps_unknown_trust_probe_does_not_ask_for_install() {
        let status = crate::bootstrap::BootstrapStatus::default();
        let certificate = certificate_snapshot(
            Some("cert.pem"),
            false,
            true,
            Some("powershell trust check: exit code Some(5): access denied"),
        );

        let steps = next_steps(&status, &certificate);

        assert!(steps
            .iter()
            .any(|step| step.contains("Could not verify certificate trust on this platform.")));
        assert!(steps.iter().any(
            |step| step.contains("Retry the certificate status check instead of reinstalling")
        ));
        assert!(!steps
            .iter()
            .any(|step| step.contains("Open the certificate installer")));
        assert!(!steps
            .iter()
            .any(|step| step.contains("until the root certificate is trusted")));
    }

    #[test]
    fn next_steps_not_trusted_keeps_install_and_ssl_warnings() {
        let status = crate::bootstrap::BootstrapStatus {
            running: true,
            ssl_enabled: true,
            system_proxy_enabled: true,
            ..crate::bootstrap::BootstrapStatus::default()
        };
        let certificate = certificate_snapshot(Some("cert.pem"), false, false, None);

        let steps = next_steps(&status, &certificate);

        assert!(steps
            .iter()
            .any(|step| step == &"Open the certificate installer and complete platform trust."));
        assert!(steps.iter().any(|step| {
            step == &"HTTPS clients will reject interception until the root certificate is trusted."
        }));
        assert!(!steps.iter().any(|step| step.contains("Could not verify")));

        // Unknown wins even if a backend conservatively reports trusted=true.
        let unknown = certificate_snapshot(Some("cert.pem"), true, true, Some("probe crashed"));
        let unknown_steps = next_steps(&status, &unknown);
        assert!(unknown_steps
            .iter()
            .any(|step| step.contains("Could not verify certificate trust on this platform.")));
        assert!(!unknown_steps
            .iter()
            .any(|step| step.contains("Open the certificate installer")));
    }

    #[test]
    fn next_steps_trusted_is_clean() {
        let status = crate::bootstrap::BootstrapStatus {
            running: true,
            ssl_enabled: true,
            system_proxy_enabled: true,
            ..crate::bootstrap::BootstrapStatus::default()
        };
        let certificate = certificate_snapshot(Some("cert.pem"), true, false, None);

        assert!(next_steps(&status, &certificate).is_empty());
    }

    #[test]
    fn generate_certificate_payload_unknown_trust_does_not_direct_to_installer() {
        let unknown = certificate_snapshot(
            Some("cert.pem"),
            false,
            true,
            Some("powershell trust check: exit code Some(5): access denied"),
        );
        let payload = generate_certificate_payload(&unknown);
        assert_eq!(payload["userActionRequired"], true);
        assert_eq!(payload["status"]["trustCheckFailed"], true);
        assert_eq!(
            payload["status"]["trustError"],
            "powershell trust check: exit code Some(5): access denied"
        );
        let next_step = payload["nextStep"].as_str().expect("nextStep string");
        assert!(next_step.contains("Could not verify certificate trust"));
        assert!(next_step.contains("Retry certificate status and diagnostics"));
        assert!(!next_step.contains("open_certificate_installer"));

        let unknown_with_trusted =
            certificate_snapshot(Some("cert.pem"), true, true, Some("probe crashed"));
        let payload = generate_certificate_payload(&unknown_with_trusted);
        assert_eq!(payload["userActionRequired"], true);
        assert!(payload["nextStep"]
            .as_str()
            .unwrap()
            .contains("Could not verify certificate trust"));

        let trusted = generate_certificate_payload(&certificate_snapshot(
            Some("cert.pem"),
            true,
            false,
            None,
        ));
        assert_eq!(trusted["userActionRequired"], false);
        assert_eq!(
            trusted["nextStep"],
            "Certificate is trusted. SSL capture can be enabled."
        );

        let not_trusted = generate_certificate_payload(&certificate_snapshot(
            Some("cert.pem"),
            false,
            false,
            None,
        ));
        assert_eq!(not_trusted["userActionRequired"], true);
        assert!(not_trusted["nextStep"]
            .as_str()
            .unwrap()
            .contains("open_certificate_installer"));
    }

    #[test]
    fn start_capture_warnings_distinguish_unknown_from_not_trusted() {
        let unknown = certificate_snapshot(
            Some("cert.pem"),
            false,
            true,
            Some("powershell trust check: exit code Some(5): access denied"),
        );
        let warnings = start_capture_warnings(true, &unknown);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("certificate trust could not be verified"));
        assert!(warnings[0].contains("powershell trust check: exit code Some(5): access denied"));
        assert!(warnings[0].contains("do not reinstall"));
        assert!(!warnings[0].contains("not trusted"));

        let not_trusted = certificate_snapshot(Some("cert.pem"), false, false, None);
        let warnings = start_capture_warnings(true, &not_trusted);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("root certificate is not trusted"));
        assert!(warnings[0].contains("until trust is installed"));

        let trusted = certificate_snapshot(Some("cert.pem"), true, false, None);
        assert!(start_capture_warnings(true, &trusted).is_empty());
        assert!(start_capture_warnings(false, &not_trusted).is_empty());

        // A failed probe without a reason still warns as unverified.
        let no_reason = certificate_snapshot(Some("cert.pem"), false, true, None);
        let warnings = start_capture_warnings(true, &no_reason);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("unknown probe failure"));

        // Unknown wins even if trusted was conservatively reported as true.
        let unknown_with_trusted =
            certificate_snapshot(Some("cert.pem"), true, true, Some("probe crashed"));
        let warnings = start_capture_warnings(true, &unknown_with_trusted);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("certificate trust could not be verified"));
    }

    #[test]
    fn preflight_refuses_a_write_when_the_audit_destination_is_unavailable() {
        let directory = tempfile::tempdir().unwrap();
        write_agent_config(directory.path(), true, all_control_permissions());
        std::fs::create_dir(directory.path().join("agent-audit.jsonl")).unwrap();
        let request = control_request(ControlOperation::ClearSessions);

        assert_eq!(
            preflight_request(TOKEN, directory.path(), &request)
                .unwrap_err()
                .code,
            "AUDIT_UNAVAILABLE"
        );
    }

    #[test]
    fn control_audit_records_success_failure_identity_and_error_code() {
        let directory = tempfile::tempdir().unwrap();
        let started = Instant::now();
        append_control_audit(
            directory.path(),
            "codex",
            "1.0",
            "delete_sessions",
            "Delete 2 sessions by id",
            started,
            &ControlResponse::success(
                "request-1".to_string(),
                json!({ "deletedCount": 2, "requestSecret": "do-not-audit" }),
            ),
        )
        .unwrap();
        append_control_audit(
            directory.path(),
            "claude",
            "2.0",
            "start_capture",
            "Start capture for workspace default",
            started,
            &ControlResponse::failure(
                "request-2".to_string(),
                ControlError::new("PROXY_START_FAILED", "port is already in use"),
            ),
        )
        .unwrap();

        let contents = std::fs::read_to_string(directory.path().join("agent-audit.jsonl")).unwrap();
        let entries = contents
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["clientName"], "codex");
        assert_eq!(entries[0]["tool"], "delete_sessions");
        assert_eq!(entries[0]["agentControl"], true);
        assert_eq!(entries[0]["outcome"], "success");
        assert_eq!(entries[1]["clientName"], "claude");
        assert_eq!(entries[1]["outcome"], "error");
        assert_eq!(entries[1]["errorCode"], "PROXY_START_FAILED");
        assert!(!contents.contains("requestSecret"));
        assert!(!contents.contains("do-not-audit"));
    }

    #[test]
    fn audit_identity_is_bounded() {
        assert_eq!(audit_identity(None), "unknown");
        assert_eq!(audit_identity(Some("codex")), "codex");
        assert_eq!(audit_identity(Some(&"x".repeat(300))).len(), 128);
    }

    #[test]
    fn diagnostic_log_level_filter_keeps_warnings_and_errors() {
        assert!(line_matches_level(
            "2026-10-29 WARN disk space low",
            DiagnosticLogLevel::Warning
        ));
        assert!(line_matches_level(
            "2026-10-29 ERROR port in use",
            DiagnosticLogLevel::Warning
        ));
        assert!(!line_matches_level(
            "2026-10-29 INFO started",
            DiagnosticLogLevel::Warning
        ));
        assert!(!line_matches_level(
            "2026-10-29 WARN disk space low",
            DiagnosticLogLevel::Error
        ));
        assert!(line_matches_level(
            "2026-10-29 INFO started",
            DiagnosticLogLevel::Any
        ));
        assert!(line_matches_level(
            "ERROR capture start failed",
            DiagnosticLogLevel::Error
        ));
        assert!(line_matches_level(
            "WARN port in use",
            DiagnosticLogLevel::Warning
        ));
        assert!(line_matches_level(
            "2026-10-29 error lowercase failure",
            DiagnosticLogLevel::Error
        ));
        assert!(!line_matches_level(
            "2026-10-29 INFO errorCode=PANIC handled",
            DiagnosticLogLevel::Error
        ));
    }

    #[test]
    fn diagnostic_audit_evidence_is_newest_first_and_bounded() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("agent-audit.jsonl");
        let mut contents = String::new();
        for index in 0..60 {
            contents.push_str(&format!(
                "{{\"tool\":\"search_sessions\",\"outcome\":\"error\",\"errorCode\":\"E{index}\"}}\n"
            ));
        }
        std::fs::write(&path, contents).unwrap();
        let (entries, truncated) = read_audit_evidence(directory.path(), None, 5).unwrap();
        assert!(truncated);
        assert_eq!(entries.len(), 10);
        assert_eq!(entries[0]["errorCode"], "E59");
        assert_eq!(entries[9]["errorCode"], "E50");
    }

    #[test]
    fn diagnostic_audit_truncation_requires_a_dropped_matching_entry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("agent-audit.jsonl");
        std::fs::write(
            &path,
            concat!(
                "{\"errorCode\":\"E1\"}\n",
                "{\"errorCode\":\"E2\"}\n",
                "{\"partial\":\n",
            ),
        )
        .unwrap();

        let (entries, truncated) = read_audit_evidence(directory.path(), None, 1).unwrap();
        assert!(!truncated);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["errorCode"], "E2");
    }

    #[test]
    fn control_request_parse_errors_preserve_compatibility_and_argument_codes() {
        #[derive(Debug, serde::Deserialize)]
        #[serde(tag = "method", content = "params", rename_all = "camelCase")]
        enum OlderControlOperation {
            GetStatus,
        }

        let error = serde_json::from_value::<OlderControlOperation>(json!({
            "method": "readDiagnosticLogs",
            "params": {}
        }))
        .unwrap_err();
        assert_eq!(
            control_request_parse_error(error).code,
            "CONTROL_UNAVAILABLE"
        );

        assert_eq!(
            parse_control_request(br#"{"protocolVersion":"invalid"}"#)
                .unwrap_err()
                .code,
            "INVALID_ARGUMENT"
        );
    }

    #[test]
    fn diagnostic_log_response_reports_availability() {
        let directory = tempfile::tempdir().unwrap();
        let response = read_diagnostic_logs(
            directory.path(),
            ReadDiagnosticLogsParams {
                query: None,
                max_lines: 5,
                level: Some(DiagnosticLogLevel::Warning),
                include_app_log: false,
                include_audit_log: false,
            },
        )
        .unwrap();

        assert_eq!(response["available"], true);
        assert_eq!(response["appLog"]["files"], json!([]));
        assert_eq!(response["auditLog"]["entries"], json!([]));
    }

    #[test]
    fn diagnostic_log_read_rejects_zero_and_oversized_limits() {
        for max_lines in [0, DIAGNOSTIC_LOG_MAX_LINES + 1] {
            let result = read_diagnostic_logs(
                Path::new("."),
                ReadDiagnosticLogsParams {
                    query: None,
                    max_lines,
                    level: Some(DiagnosticLogLevel::Any),
                    include_app_log: false,
                    include_audit_log: false,
                },
            );
            assert_eq!(result.unwrap_err().code, "INVALID_ARGUMENT");
        }
    }

    #[test]
    fn diagnostic_app_log_budget_returns_the_newest_lines_without_overshoot() {
        let directory = tempfile::tempdir().unwrap();
        let log_path = directory.path().join("aiproxy-desktop-dev.log");
        let rotated_path = directory.path().join("aiproxy-desktop-dev.2026-10-29.log");
        let mut contents = String::new();
        for index in 0..5 {
            contents.push_str(&format!("2026-10-29 ERROR failure-{index}\n"));
        }
        std::fs::write(&rotated_path, contents).unwrap();
        let files = crate::dev_logger::diagnostic_log_files_for_base_path(&log_path);

        let evidence =
            read_app_log_evidence_for_files(&files, None, DiagnosticLogLevel::Error, 3).unwrap();
        assert_eq!(evidence[0]["returnedLines"], 3);
        assert_eq!(evidence[0]["truncated"], true);
        assert_eq!(evidence[0]["lines"][0], "2026-10-29 ERROR failure-4");
        assert_eq!(evidence[0]["lines"][2], "2026-10-29 ERROR failure-2");
    }

    #[test]
    fn connection_permit_enforces_the_limit_and_releases_slots() {
        let active = Arc::new(AtomicUsize::new(0));
        let first = acquire_connection_permit(&active, 2).unwrap();
        let second = acquire_connection_permit(&active, 2).unwrap();
        assert!(acquire_connection_permit(&active, 2).is_none());
        assert_eq!(active.load(Ordering::Acquire), 2);

        drop(first);
        let replacement = acquire_connection_permit(&active, 2).unwrap();
        assert_eq!(active.load(Ordering::Acquire), 2);

        drop(second);
        drop(replacement);
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    #[test]
    fn workspace_status_omits_upstream_proxy_credentials() {
        let workspace = crate::workspace::WorkspaceData {
            invalid_settings: Vec::new(),
            id: "default".to_string(),
            name: "Default".to_string(),
            proxy_port: 8888,
            ssl_enabled: true,
            http2_enabled: true,
            system_proxy_enabled: false,
            verify_upstream_tls: false,
            tls_verify_hosts: Vec::new(),
            ssl_blind_hosts: Vec::new(),
            upstream_proxy: Some(aiproxy_proxy_core::UpstreamProxySettings {
                enabled: true,
                username: Some("workspace-user".to_string()),
                password: Some("workspace-secret".to_string()),
                ..aiproxy_proxy_core::UpstreamProxySettings::default()
            }),
            ssl_proxying: None,
            storage_path: "/tmp/aiproxy".to_string(),
            created_at: "2026-10-26T00:00:00Z".to_string(),
            updated_at: "2026-10-26T00:00:00Z".to_string(),
        };

        let rendered = workspace_status_json(&workspace, &Default::default()).to_string();
        assert!(rendered.contains("upstreamProxyEnabled"));
        assert!(!rendered.contains("workspace-user"));
        assert!(!rendered.contains("workspace-secret"));
    }

    #[test]
    fn configured_workspace_reports_restored_preference_and_stopped_runtime() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let body_store = Arc::new(aiproxy_db::body_store::BodyStore::new(
            directory.path().join("bodies"),
        ));
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);
        let manager = state.read_workspace_manager();
        manager.set_system_proxy_enabled("default", true).unwrap();
        state.start_proxy(8888, false, false, "default".to_string());
        let saved = manager.load("default").unwrap();

        manager.set_system_proxy_enabled(&saved.id, false).unwrap();
        state.rollback_failed_start(saved.id.clone());
        let reported = current_workspace_status(&state, &saved.id).unwrap();

        assert!(saved.system_proxy_enabled);
        assert_eq!(reported["systemProxyEnabled"], false);
        assert_eq!(reported["runtimeStatus"], "stopped");
    }

    #[test]
    fn conditional_permissions_are_deduplicated_and_reported() {
        let permissions = required_permissions_for(
            &ControlOperation::GetStatus,
            &[
                ControlPermission::ManageUserAutomation,
                ControlPermission::ManageUserAutomation,
            ],
        );
        assert_eq!(permissions, vec![ControlPermission::ManageUserAutomation]);

        let error = approval_required_error(&[AgentCapability::ManageUserAutomation]);
        assert_eq!(error.code, "APPROVAL_REQUIRED");
        assert_eq!(
            error.details.as_ref().unwrap()["capabilities"][0],
            "manageUserAutomation"
        );
    }

    // P1-3: the migrated `clear_agent_rules` body must keep the exact
    // camelCase JSON result while running the cleanup on the blocking pool.
    #[test]
    fn clear_agent_rules_async_body_keeps_removed_count_json_contract() {
        use aiproxy_db::body_store::BodyStore;

        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let directory = tempfile::tempdir().expect("tempdir");
        let body_store = Arc::new(BodyStore::new(directory.path().join("bodies")));
        body_store.ensure_dir().unwrap();
        let state = Arc::new(AppState::new(Arc::new(Mutex::new(conn)), body_store));

        let result = tauri::async_runtime::block_on(clear_agent_rules_offloaded(state))
            .expect("clearing an empty Agent rule registry succeeds");
        assert_eq!(result["removedCount"], serde_json::json!(0));
        assert_eq!(
            result.as_object().map(|object| object.len()),
            Some(1),
            "the result shape must stay {{ removedCount }}: {result}"
        );
    }
}
