//! Rust -> TypeScript contract fixture parity tests (P1-8 / 1-D).
//!
//! Each test below compares a JSON fixture under
//! `packages/shared-types/src/contract-fixtures/` with the serialization of the
//! real Rust type that produces it. The same fixture files are embedded by the
//! TypeScript `contract.test.ts` and fed to the runtime parsers, so a Rust field
//! add/rename/remove or a changed serde default fails a suite on the Rust side
//! instead of drifting silently past a hand-written fixture.
//!
//! Output-only DTOs (`Serialize`, no `Deserialize`) are constructed here from
//! the fixture fields and then compared as full `serde_json::Value`s. Struct
//! literals make added/renamed/removed Rust fields compile-time failures; the
//! deep equality assertion catches serde attribute/default changes.
//!
//! Fixtures intentionally NOT parity-tested against a Rust DTO:
//! - `workspace-legacy.json`: pre-H3 legacy shape accepted by the TS parser for
//!   backward compatibility only. Current `WorkspaceData` always serializes the
//!   H3/upstream-proxy fields, so this fixture is TS-only by design.
//! - `automation-changed-event.json`: the `automation-changed` event payload is
//!   assembled with `serde_json::json!` in `emit_automation_changed` and has no
//!   named serializable Rust DTO. It remains a TS parser fixture only.

use serde_json::Value;

use aiproxy_agent_control::AgentGrant;
use aiproxy_mcp::config::{AgentAccessLimits, AgentAccessPermissions, AgentAccessRedaction};
use aiproxy_proxy_core::ws::WsConnectionStatusPayload;
use aiproxy_proxy_core::{UpstreamProxyProbeResult, WsConnectionStatus, WsMessageData};
use aiproxy_tls_manager::CertificateStatus as TlsCertificateStatus;

use crate::agent_grants::AgentAccessGrantList;
use crate::automation::{
    AutomationApplyResult, AutomationChangeItemView, AutomationChangeView,
    ClearAgentAutomationResult,
};
use crate::bootstrap::{BootstrapStatus, CertificateStateSnapshot};
use crate::commands::{
    AgentAccessCheck, AgentAccessResidualEffects, AgentAccessSettings, AgentAccessTestResult,
    AgentAuditEntry, AgentAuditLog, AgentClientInfo, AutomationApprovedRootStatus, DiagnosticCheck,
    RevokeAgentControlResult, SetupDiagnostic, WsMessageOutput,
};
use crate::workspace::WorkspaceData;

/// Read a shared fixture into a `Value`. `include_str!` embeds the file and
/// makes it a rustc dependency, so edits/missing files are caught at build time.
macro_rules! fixture {
    ($file:literal) => {{
        let raw = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/shared-types/src/contract-fixtures/",
            $file
        ));
        serde_json::from_str::<Value>(raw).expect("contract fixture must be valid JSON")
    }};
}

#[test]
fn grpc_client_events_match_the_desktop_parser_fixture() {
    use aiproxy_proxy_core::grpc_client::{GrpcClientEvent, GrpcClientEventKind};

    let events = [
        GrpcClientEventKind::RequestMessage {
            index: 0,
            size_bytes: 0,
            message: serde_json::json!({}),
        },
        GrpcClientEventKind::ResponseMessage {
            index: 0,
            size_bytes: 2,
            message: None,
            decode_error: Some("PROTOBUF_DECODE_FAILED".into()),
            decode_error_message: Some("Invalid wire type".into()),
        },
        GrpcClientEventKind::Finished {
            ok: true,
            status_code: Some(0),
            duration_ms: 2,
            status_name: Some("OK".into()),
            status_message: None,
            error_code: None,
            trailers: vec![],
            metadata_truncated: false,
        },
    ];
    let payloads: Vec<_> = events
        .into_iter()
        .enumerate()
        .map(|(index, event)| GrpcClientEvent {
            call_id: "sample".into(),
            sequence: index as u64 + 1,
            elapsed_ms: index as u64,
            event,
        })
        .collect();

    assert_matches_fixture(
        &payloads,
        &fixture!("grpc-client-events.json"),
        "grpc-client-event",
    );
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("fixture field `{key}` must be a string"))
        .to_owned()
}

fn optional_text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn flag(value: &Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or_else(|| panic!("fixture field `{key}` must be a boolean"))
}

fn count(value: &Value, key: &str) -> u64 {
    value
        .get(key)
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("fixture field `{key}` must be a non-negative integer"))
}

fn objects<'a>(value: &'a Value, key: &str) -> &'a Vec<Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("fixture field `{key}` must be an array"))
}

fn decoded<T: serde::de::DeserializeOwned>(value: &Value, key: &str) -> T {
    serde_json::from_value(value[key].clone()).unwrap_or_else(|error| {
        panic!("fixture field `{key}` does not match the Rust type: {error}")
    })
}

fn assert_matches_fixture<T: serde::Serialize>(actual: &T, fixture: &Value, context: &str) {
    let serialized = serde_json::to_value(actual).expect("Rust DTO must serialize");
    assert_eq!(
        &serialized, fixture,
        "{context} drifted from its shared TypeScript contract fixture"
    );
}

#[test]
fn agent_access_settings_matches_shared_fixture() {
    let fixture = fixture!("agent-access-settings.json");
    let settings = AgentAccessSettings {
        version: count(&fixture, "version") as u32,
        enabled: flag(&fixture, "enabled"),
        transport: text(&fixture, "transport"),
        permissions: decoded::<AgentAccessPermissions>(&fixture, "permissions"),
        limits: decoded::<AgentAccessLimits>(&fixture, "limits"),
        redaction: decoded::<AgentAccessRedaction>(&fixture, "redaction"),
        automation_approved_roots: decoded(&fixture, "automationApprovedRoots"),
        proxied_verification_origins: decoded(&fixture, "proxiedVerificationOrigins"),
        automation_cross_host_origins: decoded(&fixture, "automationCrossHostOrigins"),
        grant_request_policy: decoded(&fixture, "grantRequestPolicy"),
        automation_approved_root_statuses: objects(&fixture, "automationApprovedRootStatuses")
            .iter()
            .map(|entry| AutomationApprovedRootStatus {
                path: text(entry, "path"),
                exists: flag(entry, "exists"),
                is_directory: flag(entry, "isDirectory"),
            })
            .collect(),
        updated_at: optional_text(&fixture, "updatedAt"),
        data_dir: text(&fixture, "dataDir"),
        database_path: text(&fixture, "databasePath"),
        config_path: text(&fixture, "configPath"),
        audit_path: text(&fixture, "auditPath"),
        config_exists: flag(&fixture, "configExists"),
        config_error: optional_text(&fixture, "configError"),
        sidecar_path: optional_text(&fixture, "sidecarPath"),
        sidecar_available: flag(&fixture, "sidecarAvailable"),
        sidecar_version: optional_text(&fixture, "sidecarVersion"),
        capture_cli_path: optional_text(&fixture, "captureCliPath"),
        clients: objects(&fixture, "clients")
            .iter()
            .map(|entry| AgentClientInfo {
                client: decoded(entry, "client"),
                config_path: text(entry, "configPath"),
                config_exists: flag(entry, "configExists"),
                config_installed: flag(entry, "configInstalled"),
                skill_path: text(entry, "skillPath"),
                skill_installed: flag(entry, "skillInstalled"),
                skill_managed: flag(entry, "skillManaged"),
                skill_version: optional_text(entry, "skillVersion"),
                bundled_skill_version: text(entry, "bundledSkillVersion"),
                config_format: text(entry, "configFormat"),
                config_snippet: text(entry, "configSnippet"),
            })
            .collect(),
    };
    assert_matches_fixture(&settings, &fixture, "AgentAccessSettings");
}

#[test]
fn agent_grant_roundtrips_shared_fixture() {
    let fixture = fixture!("agent-grant.json");
    let grant: AgentGrant = serde_json::from_value(fixture.clone())
        .expect("agent-grant fixture must deserialize into aiproxy_agent_control::AgentGrant");
    assert_matches_fixture(&grant, &fixture, "AgentGrant");
}

#[test]
fn agent_access_grant_list_matches_shared_fixture() {
    let fixture = fixture!("agent-access-grant-list.json");
    let list = AgentAccessGrantList {
        grants: decoded(&fixture, "grants"),
        pending_count: count(&fixture, "pendingCount") as usize,
        store_path: text(&fixture, "storePath"),
    };
    assert_matches_fixture(&list, &fixture, "AgentAccessGrantList");
}

#[test]
fn agent_access_test_result_matches_shared_fixture() {
    let fixture = fixture!("agent-access-test-result.json");
    let result = AgentAccessTestResult {
        ok: flag(&fixture, "ok"),
        message: text(&fixture, "message"),
        sidecar_path: optional_text(&fixture, "sidecarPath"),
        sidecar_version: optional_text(&fixture, "sidecarVersion"),
        checks: objects(&fixture, "checks")
            .iter()
            .map(|entry| AgentAccessCheck {
                id: text(entry, "id"),
                status: text(entry, "status"),
                detail: optional_text(entry, "detail"),
            })
            .collect(),
        details: fixture
            .get("details")
            .filter(|value| !value.is_null())
            .cloned(),
    };
    assert_matches_fixture(&result, &fixture, "AgentAccessTestResult");
}

#[test]
fn agent_audit_log_matches_shared_fixture() {
    let fixture = fixture!("agent-audit-log.json");
    let log = AgentAuditLog {
        entries: decoded::<Vec<AgentAuditEntry>>(&fixture, "entries"),
        path: text(&fixture, "path"),
        truncated: flag(&fixture, "truncated"),
    };
    assert_matches_fixture(&log, &fixture, "AgentAuditLog");
}

#[test]
fn revoke_agent_control_result_matches_shared_fixture() {
    let fixture = fixture!("revoke-agent-control-result.json");
    let effects = &fixture["activeEffects"];
    let result = RevokeAgentControlResult {
        revoked_capabilities: decoded(&fixture, "revokedCapabilities"),
        retained_read_capabilities: decoded(&fixture, "retainedReadCapabilities"),
        active_effects: AgentAccessResidualEffects {
            capture_running: flag(effects, "captureRunning"),
            system_proxy_enabled: flag(effects, "systemProxyEnabled"),
            workspace_id: optional_text(effects, "workspaceId"),
            certificate_trusted: flag(effects, "certificateTrusted"),
            agent_rule_count: count(effects, "agentRuleCount") as usize,
            agent_throttle_rule_count: count(effects, "agentThrottleRuleCount") as usize,
            agent_automation_resource_count: count(effects, "agentAutomationResourceCount")
                as usize,
        },
        grants_cleared: flag(&fixture, "grantsCleared"),
    };
    assert_matches_fixture(&result, &fixture, "RevokeAgentControlResult");
}

#[test]
fn automation_change_view_matches_shared_fixture() {
    let fixture = fixture!("automation-change-view.json");
    let view = AutomationChangeView {
        change_id: text(&fixture, "changeId"),
        scope: text(&fixture, "scope"),
        workspace_id: optional_text(&fixture, "workspaceId"),
        lifecycle: text(&fixture, "lifecycle"),
        status: text(&fixture, "status"),
        plan_hash: text(&fixture, "planHash"),
        scope_hash_before: text(&fixture, "scopeHashBefore"),
        scope_hash_after: text(&fixture, "scopeHashAfter"),
        runtime_generation: fixture.get("runtimeGeneration").and_then(Value::as_u64),
        created_at: text(&fixture, "createdAt"),
        activated_at: optional_text(&fixture, "activatedAt"),
        expires_at: optional_text(&fixture, "expiresAt"),
        items: objects(&fixture, "items")
            .iter()
            .map(|item| AutomationChangeItemView {
                resource_kind: text(item, "resourceKind"),
                resource_id: text(item, "resourceId"),
                operation: text(item, "operation"),
                version_before: optional_text(item, "versionBefore"),
                version_after: optional_text(item, "versionAfter"),
                before: item.get("before").filter(|value| !value.is_null()).cloned(),
                after: item.get("after").filter(|value| !value.is_null()).cloned(),
                dependencies: item.get("dependencies").cloned().unwrap_or(Value::Null),
            })
            .collect(),
        // Rust stores these as untyped historical `Value` payloads (see
        // `change_view`), so the parity test covers the typed outer DTO and
        // passes the nested values through unchanged.
        experiment: fixture
            .get("experiment")
            .filter(|value| !value.is_null())
            .cloned(),
        verifications: objects(&fixture, "verifications").clone(),
        rollback_scope_hash: text(&fixture, "rollbackScopeHash"),
    };
    assert_matches_fixture(&view, &fixture, "AutomationChangeView");
}

#[test]
fn automation_apply_and_clear_results_match_shared_fixtures() {
    let apply_fixture = fixture!("automation-apply-result.json");
    let apply = AutomationApplyResult {
        change_id: text(&apply_fixture, "changeId"),
        status: text(&apply_fixture, "status"),
        runtime_generation: count(&apply_fixture, "runtimeGeneration"),
        resource_ids_by_ref: decoded(&apply_fixture, "resourceIdsByRef"),
        expires_at: optional_text(&apply_fixture, "expiresAt"),
        idempotent: flag(&apply_fixture, "idempotent"),
    };
    assert_matches_fixture(&apply, &apply_fixture, "AutomationApplyResult");

    let clear_fixture = fixture!("clear-agent-automation-result.json");
    let clear = ClearAgentAutomationResult {
        cleared_change_ids: decoded(&clear_fixture, "clearedChangeIds"),
        cleared_resource_count: count(&clear_fixture, "clearedResourceCount") as usize,
        runtime_generation: count(&clear_fixture, "runtimeGeneration"),
    };
    assert_matches_fixture(&clear, &clear_fixture, "ClearAgentAutomationResult");
}

#[test]
fn workspace_roundtrips_shared_fixture() {
    let fixture = fixture!("workspace.json");
    // `WorkspaceData` derives both Serialize and Deserialize: round-tripping the
    // fixture through the real type catches field/rename/default drift.
    let raw = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../packages/shared-types/src/contract-fixtures/workspace.json"
    ));
    let workspace: WorkspaceData =
        serde_json::from_str(raw).expect("workspace fixture must deserialize into WorkspaceData");
    assert_matches_fixture(&workspace, &fixture, "WorkspaceData");
}

#[test]
fn proxy_status_matches_shared_fixture() {
    let fixture = fixture!("proxy-status.json");
    let status = BootstrapStatus {
        active_workspace_id: optional_text(&fixture, "activeWorkspaceId"),
        port: count(&fixture, "port") as u16,
        running: flag(&fixture, "running"),
        ssl_enabled: flag(&fixture, "sslEnabled"),
        http2_enabled: flag(&fixture, "http2Enabled"),
        system_proxy_enabled: flag(&fixture, "systemProxyEnabled"),
        started_at: optional_text(&fixture, "startedAt"),
        system_proxy_recovery_warning: optional_text(&fixture, "systemProxyRecoveryWarning"),
        launch_source: text(&fixture, "launchSource"),
    };
    assert_matches_fixture(&status, &fixture, "BootstrapStatus");
}

#[test]
fn upstream_proxy_probe_result_roundtrips_shared_fixture() {
    let fixture = fixture!("upstream-proxy-probe-result.json");
    let raw = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../packages/shared-types/src/contract-fixtures/upstream-proxy-probe-result.json"
    ));
    let probe: UpstreamProxyProbeResult = serde_json::from_str(raw)
        .expect("probe fixture must deserialize into UpstreamProxyProbeResult");
    assert_matches_fixture(&probe, &fixture, "UpstreamProxyProbeResult");
}

#[test]
fn ws_message_and_connection_status_match_shared_fixtures() {
    let message_fixture = fixture!("ws-message.json");
    let raw_message = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../packages/shared-types/src/contract-fixtures/ws-message.json"
    ));
    // `WsMessageData` is the source DTO serialized into the `ws-message` event.
    let message: WsMessageData = serde_json::from_str(raw_message)
        .expect("ws-message fixture must deserialize into WsMessageData");
    assert_matches_fixture(&message, &message_fixture, "WsMessageData");

    // The `list_ws_messages` / `search_ws_messages` command DTO shares the same
    // IPC shape; keep both Rust representations pinned to the fixture.
    let output = WsMessageOutput {
        id: text(&message_fixture, "id"),
        session_id: text(&message_fixture, "sessionId"),
        direction: text(&message_fixture, "direction"),
        timestamp: text(&message_fixture, "timestamp"),
        opcode: text(&message_fixture, "opcode"),
        payload_text: optional_text(&message_fixture, "payloadText"),
        payload_size: count(&message_fixture, "payloadSize") as usize,
        fin: flag(&message_fixture, "fin"),
        truncated: flag(&message_fixture, "truncated"),
    };
    assert_matches_fixture(&output, &message_fixture, "WsMessageOutput");

    let status_fixture = fixture!("ws-connection-status.json");
    let status = WsConnectionStatusPayload {
        session_id: text(&status_fixture, "sessionId"),
        status: WsConnectionStatus::Active,
    };
    assert_matches_fixture(&status, &status_fixture, "WsConnectionStatusPayload");
}

#[test]
fn certificate_status_and_setup_diagnostic_match_shared_fixtures() {
    let cert_fixture = fixture!("certificate-status.json");
    let snapshot = CertificateStateSnapshot {
        cert_path: optional_text(&cert_fixture, "certPath"),
        fingerprint: optional_text(&cert_fixture, "fingerprint"),
        trusted: flag(&cert_fixture, "trusted"),
        platform: text(&cert_fixture, "platform"),
        trust_check_failed: flag(&cert_fixture, "trustCheckFailed"),
        trust_error: optional_text(&cert_fixture, "trustError"),
    };
    assert_matches_fixture(&snapshot, &cert_fixture, "CertificateStateSnapshot");

    // tls-manager's owned CertificateStatus must keep the same wire shape.
    let tls_status = TlsCertificateStatus {
        cert_path: optional_text(&cert_fixture, "certPath"),
        fingerprint: optional_text(&cert_fixture, "fingerprint"),
        trusted: flag(&cert_fixture, "trusted"),
        platform: text(&cert_fixture, "platform"),
        trust_check_failed: flag(&cert_fixture, "trustCheckFailed"),
        trust_error: optional_text(&cert_fixture, "trustError"),
    };
    assert_matches_fixture(&tls_status, &cert_fixture, "tls_manager::CertificateStatus");

    let diagnostic_fixture = fixture!("setup-diagnostic.json");
    let diagnostic = SetupDiagnostic {
        platform: text(&diagnostic_fixture, "platform"),
        cert_present: flag(&diagnostic_fixture, "certPresent"),
        cert_path: optional_text(&diagnostic_fixture, "certPath"),
        cert_trusted: flag(&diagnostic_fixture, "certTrusted"),
        trust_check_failed: flag(&diagnostic_fixture, "trustCheckFailed"),
        trust_error: optional_text(&diagnostic_fixture, "trustError"),
        adb_available: flag(&diagnostic_fixture, "adbAvailable"),
        hdc_available: flag(&diagnostic_fixture, "hdcAvailable"),
        ios_simulator_tooling: flag(&diagnostic_fixture, "iosSimulatorTooling"),
        checks: objects(&diagnostic_fixture, "checks")
            .iter()
            .map(|entry| DiagnosticCheck {
                key: text(entry, "key"),
                ok: flag(entry, "ok"),
                message: optional_text(entry, "message"),
            })
            .collect(),
    };
    assert_matches_fixture(&diagnostic, &diagnostic_fixture, "SetupDiagnostic");
}
