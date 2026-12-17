# Rust → TypeScript contract fixtures

These fixtures are literal JSON shapes produced by the Rust `serde` structs
(camelCase, `Option` fields serialized as `null` unless the Rust field has
`skip_serializing_if`). They are consumed on both sides:

- `src/contract.test.ts` feeds them into the TypeScript runtime parsers.
- `apps/desktop/src-tauri/src/contract_parity_tests.rs` embeds the same files
  with `include_str!(concat!(env!("CARGO_MANIFEST_DIR"), ...))` and compares
  them with the real Rust DTO serialization (deserialize→re-serialize where the
  DTO derives `Deserialize`, otherwise construct the output DTO and compare the
  full `serde_json::Value`).
- `apps/desktop/src-tauri/src/commands/sessions.rs` additionally asserts
  `build_session_detail_payload` against both SessionDetail fixtures.

A fixture must never be edited to match a broken parser. Rust field
add/rename/remove or serde default changes must fail the Rust parity tests.

Sources:

- `agent-access-settings.json` — `AgentAccessSettings`, `AgentClientInfo`,
  `AutomationApprovedRootStatus` (`apps/desktop/src-tauri/src/commands/agent_access.rs`).
- `agent-grant.json` / `agent-access-grant-list.json` — `AgentGrant`,
  `AgentGrantScope`, `AgentGrantResourcePolicy`, `AgentAccessGrantList`
  (`crates/agent-control/src/grant.rs`, `apps/desktop/src-tauri/src/agent_grants.rs`).
- `agent-access-test-result.json`, `agent-audit-log.json`,
  `revoke-agent-control-result.json` — `AgentAccessTestResult`,
  `AgentAuditLog`, `RevokeAgentControlResult`
  (`apps/desktop/src-tauri/src/commands/agent_access.rs`).
- `automation-change-view.json`, `automation-apply-result.json`,
  `clear-agent-automation-result.json` — `AutomationChangeView` (including
  nested experiment/verification `serde_json::Value` payloads built by
  `change_view`), `AutomationApplyResult`, `ClearAgentAutomationResult`
  (`apps/desktop/src-tauri/src/automation.rs`).
- `automation-changed-event.json` — `automation-changed` event payload emitted
  by `emit_automation_changed` (`apps/desktop/src-tauri/src/automation.rs`);
  assembled with `serde_json::json!`, so no named Rust DTO exists to
  round-trip (TS-only parser fixture).
- `workspace.json` / `workspace-legacy.json` — `WorkspaceData`
  (`apps/desktop/src-tauri/src/workspace.rs`). The legacy fixture models a
  payload from before the optional H3/upstream-proxy fields existed; it is
  accepted by the TS parser for backward compatibility but is not current
  Rust output and is not parity-tested against `WorkspaceData`.
- `proxy-status.json` — `BootstrapStatus`
  (`apps/desktop/src-tauri/src/bootstrap/mod.rs`).
- `upstream-proxy-probe-result.json` — `UpstreamProxyProbeResult`
  (`crates/proxy-core/src/upstream_proxy.rs`).
- `ws-message.json` — `ws-message` event payload
  (`apps/desktop/src-tauri/src/commands/proxy.rs`); `ws-connection-status.json`
  — `WsConnectionStatusPayload` (`crates/proxy-core/src/ws.rs`).
- `certificate-status.json` — `CertificateStateSnapshot`
  (`apps/desktop/src-tauri/src/bootstrap/mod.rs`); `setup-diagnostic.json` —
  `SetupDiagnostic` / `DiagnosticCheck`
  (`apps/desktop/src-tauri/src/commands/certificates.rs`), including the O-2
  `trustCheckFailed`/`trustError` fields.
- `session-detail.json` / `session-detail-with-failure.json` —
  `SessionDetailPayload` / `ProxySessionSummary` serialized by
  `build_session_detail_payload`
  (`apps/desktop/src-tauri/src/commands/sessions.rs`). The two fixtures cover
  both `failure: None` (field omitted) and a forwarded `SessionFailure` on the
  detail and summary (P1-8 drift); both are asserted by the Rust parity test in
  `commands/sessions.rs` and by `src/contract.test.ts`.

## Rust parity coverage

`contract_parity_tests.rs` covers: `AgentAccessSettings` (nested
`AgentAccessPermissions`/`Limits`/`Redaction` decoded through their Rust
`Deserialize` impls), `AgentGrant`, `AgentAccessGrantList`,
`AgentAccessTestResult`, `AgentAuditLog`, `RevokeAgentControlResult`,
`AutomationChangeView` (typed outer DTO/items; nested `experiment` and
`verifications` are untyped `Value` pass-throughs by Rust design),
`AutomationApplyResult`, `ClearAgentAutomationResult`, `WorkspaceData`,
`BootstrapStatus`, `UpstreamProxyProbeResult`, `WsMessageData`,
`WsMessageOutput`, `WsConnectionStatusPayload`, `CertificateStateSnapshot`,
tls-manager `CertificateStatus`, and `SetupDiagnostic`.
`commands/sessions.rs` covers `SessionDetailPayload` / `ProxySessionSummary`
with and without `failure`.

Not Rust-parity-tested (intentional): `workspace-legacy.json` (TS
backward-compat shape) and `automation-changed-event.json` (unnamed `json!`
event literal).
