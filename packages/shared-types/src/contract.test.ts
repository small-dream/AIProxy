import { describe, expect, it } from "vitest";

import agentAccessGrantListFixture from "./contract-fixtures/agent-access-grant-list.json";
import agentAccessSettingsFixture from "./contract-fixtures/agent-access-settings.json";
import agentAccessTestResultFixture from "./contract-fixtures/agent-access-test-result.json";
import agentAuditLogFixture from "./contract-fixtures/agent-audit-log.json";
import agentGrantFixture from "./contract-fixtures/agent-grant.json";
import automationApplyResultFixture from "./contract-fixtures/automation-apply-result.json";
import automationChangeViewFixture from "./contract-fixtures/automation-change-view.json";
import automationChangedEventFixture from "./contract-fixtures/automation-changed-event.json";
import clearAgentAutomationResultFixture from "./contract-fixtures/clear-agent-automation-result.json";
import proxyStatusFixture from "./contract-fixtures/proxy-status.json";
import revokeAgentControlResultFixture from "./contract-fixtures/revoke-agent-control-result.json";
import sessionDetailFixture from "./contract-fixtures/session-detail.json";
import sessionDetailWithFailureFixture from "./contract-fixtures/session-detail-with-failure.json";
import upstreamProxyProbeResultFixture from "./contract-fixtures/upstream-proxy-probe-result.json";
import workspaceLegacyFixture from "./contract-fixtures/workspace-legacy.json";
import workspaceFixture from "./contract-fixtures/workspace.json";
import wsConnectionStatusFixture from "./contract-fixtures/ws-connection-status.json";
import wsMessageFixture from "./contract-fixtures/ws-message.json";
import {
  isAgentAccessSettings,
  isAgentGrant,
  isAutomationApplyResult,
  isAutomationChangeView,
  isSessionsClearedEvent,
  isWorkspace,
  parseAgentAccessGrantList,
  parseAgentAccessSettings,
  parseAgentAccessTestResult,
  parseAgentAuditLog,
  parseAgentGrant,
  parseAutomationApplyResult,
  parseAutomationChangeView,
  parseAutomationChangedEvent,
  parseClearAgentAutomationResult,
  parseHarExportId,
  parseProxyStatus,
  parseRevokeAgentControlResult,
  parseSessionDetail,
  parseUpstreamProxyProbeResult,
  parseWorkspace,
  parseWorkspaces,
  parseWsConnectionStatusEvent,
  parseWsMessage,
  parseWsMessages,
} from "./index";

describe("session clear events", () => {
  const event = { encryptedTunnelCutoff: "2026-12-17T04:00:00Z" };

  it("accepts native clears and a zero renderer import revision", () => {
    expect(isSessionsClearedEvent(event)).toBe(true);
    expect(isSessionsClearedEvent({ ...event, importCutoff: 0 })).toBe(true);
  });

  it.each([null, "0", -1, 0.5, Number.MAX_SAFE_INTEGER + 1])(
    "rejects cutoff %s",
    (importCutoff) => {
      expect(isSessionsClearedEvent({ ...event, importCutoff })).toBe(false);
    },
  );
});

describe("HAR export resource IDs", () => {
  it.each([0, 1, 0xffff_ffff])("accepts native resource %d", (id) => {
    expect(parseHarExportId(id)).toBe(id);
  });

  it.each([undefined, "1", -1, 1.5, 0x1_0000_0000])("rejects invalid resource %s", (id) => {
    expect(() => parseHarExportId(id)).toThrow();
  });
});

describe("Rust-serialized fixtures accepted by runtime parsers (P1-8 / 1-D)", () => {
  it("AgentAccess settings: full Rust payload with null optional scalar fields", () => {
    expect(isAgentAccessSettings(agentAccessSettingsFixture)).toBe(true);
    expect(parseAgentAccessSettings(agentAccessSettingsFixture)).toEqual(
      agentAccessSettingsFixture,
    );
    const parsed = parseAgentAccessSettings(agentAccessSettingsFixture);
    expect(parsed.permissions.manageRules).toBe(true);
    expect(parsed.grantRequestPolicy.readSessions).toBe("deny");
    expect(parsed.clients[1]?.client).toBe("deepseekHarness");
    expect(parsed.clients[1]?.skillVersion).toBeNull();
    expect(parsed.configError).toBeNull();
  });

  it("AgentAccess grants: full grant, list, diagnostics, audit log and revoke result", () => {
    expect(isAgentGrant(agentGrantFixture)).toBe(true);
    expect(parseAgentGrant(agentGrantFixture)).toEqual(agentGrantFixture);
    expect(parseAgentAccessGrantList(agentAccessGrantListFixture)).toEqual(
      agentAccessGrantListFixture,
    );
    expect(parseAgentAccessTestResult(agentAccessTestResultFixture)).toEqual(
      agentAccessTestResultFixture,
    );
    expect(parseAgentAuditLog(agentAuditLogFixture)).toEqual(agentAuditLogFixture);
    expect(parseRevokeAgentControlResult(revokeAgentControlResultFixture)).toEqual(
      revokeAgentControlResultFixture,
    );
  });

  it("AgentAccess grant: omitted Option fields (Rust skip_serializing_if) are accepted", () => {
    const minimal = structuredClone(agentGrantFixture) as Record<string, unknown>;
    delete minimal.approvedAt;
    delete minimal.resourcePolicy;
    delete (minimal.scope as Record<string, unknown>).pathPrefix;
    delete (minimal.scope as Record<string, unknown>).automationRoots;
    delete (minimal.scope as Record<string, unknown>).origins;
    expect(isAgentGrant(minimal)).toBe(true);
    expect(parseAgentGrant(minimal)).toEqual(minimal);
  });

  it("Automation: change view with nested experiment/verification/conflict values", () => {
    expect(isAutomationChangeView(automationChangeViewFixture)).toBe(true);
    const parsed = parseAutomationChangeView(automationChangeViewFixture);
    expect(parsed).toEqual(automationChangeViewFixture);
    expect(parsed.items[0]?.resourceKind).toBe("rewrite");
    expect(parsed.experiment?.baselineSessionIds).toEqual(["sess-baseline-1"]);
    expect(parsed.verifications).toHaveLength(2);
    expect(parsed.verifications[1]?.result.requests[0]?.conflict?.winningRuleId).toBe(
      "rule-agent-1",
    );
  });

  it("Automation: apply/clear results and changed event", () => {
    expect(isAutomationApplyResult(automationApplyResultFixture)).toBe(true);
    expect(parseAutomationApplyResult(automationApplyResultFixture)).toEqual(
      automationApplyResultFixture,
    );
    expect(parseClearAgentAutomationResult(clearAgentAutomationResultFixture)).toEqual(
      clearAgentAutomationResultFixture,
    );
    expect(parseAutomationChangedEvent(automationChangedEventFixture)).toEqual(
      automationChangedEventFixture,
    );
  });

  it("Workspace: current payload and pre-H3 legacy payload without optional fields", () => {
    expect(isWorkspace(workspaceFixture)).toBe(true);
    expect(parseWorkspace(workspaceFixture)).toEqual(workspaceFixture);
    expect(parseWorkspaces([workspaceFixture, workspaceLegacyFixture])).toEqual([
      workspaceFixture,
      workspaceLegacyFixture,
    ]);
    const legacy = parseWorkspace(workspaceLegacyFixture);
    expect(legacy.http2Enabled).toBeUndefined();
    expect(legacy.verifyUpstreamTls).toBeUndefined();
    expect(legacy.tlsVerifyHosts).toBeUndefined();
    expect(legacy.upstreamProxy).toBeUndefined();
    expect(legacy.sslProxying).toBeUndefined();
  });

  it("ProxyStatus: full BootstrapStatus with http2Enabled and nullable fields", () => {
    const parsed = parseProxyStatus(proxyStatusFixture);
    expect(parsed.port).toBe(8888);
    expect(parsed.running).toBe(true);
    expect(parsed.http2Enabled).toBe(true);
    expect(parsed.launchSource).toBe("user");
    expect(parsed.activeWorkspaceId).toBe("default");
    expect(parsed.startedAt).toBe("2026-12-17T03:00:00Z");
    // `systemProxyRecoveryWarning: null` is normalized away by the parser.
    expect(parsed.systemProxyRecoveryWarning).toBeUndefined();
  });

  it("Upstream proxy probe: Rust emits error: null on success", () => {
    expect(parseUpstreamProxyProbeResult(upstreamProxyProbeResultFixture)).toEqual(
      upstreamProxyProbeResultFixture,
    );
    const success = parseUpstreamProxyProbeResult({
      ...upstreamProxyProbeResultFixture,
      success: true,
      elapsedMs: 0,
      error: null,
    });
    expect(success.success).toBe(true);
    expect(success.error).toBeUndefined();
  });

  it("WebSocket events: message and connection-status payloads", () => {
    expect(parseWsMessage(wsMessageFixture)).toEqual(wsMessageFixture);
    expect(parseWsMessages([wsMessageFixture])).toEqual([wsMessageFixture]);
    expect(parseWsConnectionStatusEvent(wsConnectionStatusFixture)).toEqual(
      wsConnectionStatusFixture,
    );
    // proxy.rs emits `payloadText: null` for binary frames without text.
    const binary = parseWsMessage({ ...wsMessageFixture, opcode: "binary", payloadText: null });
    expect(binary).not.toBeNull();
    expect(binary?.opcode).toBe("binary");
    expect(binary).not.toHaveProperty("payloadText");
  });

  it("SessionDetail: Rust payload without failure and with failure both parse", () => {
    const noFailure = parseSessionDetail(sessionDetailFixture);
    expect(noFailure.id).toBe("session-1");
    expect(noFailure.summary.responseMimeType).toBeNull();
    expect(noFailure.failure).toBeUndefined();
    expect(noFailure.summary.failure).toBeUndefined();

    const withFailure = parseSessionDetail(sessionDetailWithFailureFixture);
    expect(withFailure.failure).toEqual({
      origin: "upstream",
      kind: "connect_timeout",
      message: "The upstream connection timed out.",
    });
    expect(withFailure.summary.failure).toEqual(withFailure.failure);
  });
});
