import { describe, expect, it } from "vitest";

import agentAccessGrantListFixture from "./contract-fixtures/agent-access-grant-list.json";
import agentAccessSettingsFixture from "./contract-fixtures/agent-access-settings.json";
import agentAccessTestResultFixture from "./contract-fixtures/agent-access-test-result.json";
import agentAuditLogFixture from "./contract-fixtures/agent-audit-log.json";
import agentGrantFixture from "./contract-fixtures/agent-grant.json";
import revokeAgentControlResultFixture from "./contract-fixtures/revoke-agent-control-result.json";
import {
  isAgentAccessGrantList,
  isAgentAccessSettings,
  isAgentAccessTestResult,
  isAgentAuditLog,
  isAgentGrant,
  isAgentGrantRequest,
  isInstallAgentClientConfigResult,
  isInstallAgentSkillResult,
  isRemoveAgentClientConfigResult,
  isRevokeAgentControlResult,
  parseAgentAccessGrantList,
  parseAgentAccessSettings,
  parseAgentAccessTestResult,
  parseAgentAuditLog,
  parseAgentGrant,
  parseAgentGrantRequest,
  parseInstallAgentClientConfigResult,
  parseInstallAgentSkillResult,
  parseRemoveAgentClientConfigResult,
  parseRevokeAgentControlResult,
} from "./index";

function mutableClone<T>(value: T): Record<string, unknown> {
  return structuredClone(value) as unknown as Record<string, unknown>;
}

function thrownCode(run: () => unknown): string | undefined {
  try {
    run();
  } catch (error) {
    return (error as { code?: string }).code;
  }
  throw new Error("expected the parser to throw");
}

describe("AgentAccessSettings runtime guard", () => {
  it("accepts the Rust-serialized fixture and omitted nullable optionals", () => {
    expect(isAgentAccessSettings(agentAccessSettingsFixture)).toBe(true);

    const omitted = structuredClone(agentAccessSettingsFixture) as unknown as Record<
      string,
      unknown
    >;
    delete omitted.updatedAt;
    delete omitted.configError;
    delete omitted.sidecarPath;
    delete omitted.sidecarVersion;
    delete omitted.captureCliPath;
    const clients = omitted.clients as Array<Record<string, unknown>>;
    for (const client of clients) delete client.skillVersion;
    expect(isAgentAccessSettings(omitted)).toBe(true);
    expect(parseAgentAccessSettings(omitted)).toEqual(omitted);
  });

  it.each([
    [
      "missing permission",
      (value: Record<string, unknown>) => {
        delete (value.permissions as Record<string, unknown>).manageRules;
      },
    ],
    [
      "non-boolean permission",
      (value: Record<string, unknown>) => {
        (value.permissions as Record<string, unknown>).readBodies = "yes";
      },
    ],
    [
      "missing limit",
      (value: Record<string, unknown>) => {
        delete (value.limits as Record<string, unknown>).maxBodyBytes;
      },
    ],
    [
      "invalid grant policy",
      (value: Record<string, unknown>) => {
        (value.grantRequestPolicy as Record<string, unknown>).readBodies = "always";
      },
    ],
    [
      "missing grant policy capability",
      (value: Record<string, unknown>) => {
        delete (value.grantRequestPolicy as Record<string, unknown>).manageGlobalAutomation;
      },
    ],
    [
      "invalid client",
      (value: Record<string, unknown>) => {
        (value.clients as Array<Record<string, unknown>>)[0]!.client = "unknown-client";
      },
    ],
    [
      "invalid client config format",
      (value: Record<string, unknown>) => {
        (value.clients as Array<Record<string, unknown>>)[0]!.configFormat = "ini";
      },
    ],
    [
      "invalid custom redaction action",
      (value: Record<string, unknown>) => {
        const redaction = value.redaction as {
          customPatterns: Array<Record<string, unknown>>;
        };
        redaction.customPatterns[0]!.action = "mask";
      },
    ],
    [
      "invalid updatedAt type",
      (value: Record<string, unknown>) => {
        value.updatedAt = 1700000000;
      },
    ],
    [
      "invalid root status",
      (value: Record<string, unknown>) => {
        (value.automationApprovedRootStatuses as Array<Record<string, unknown>>)[0]!.exists =
          "true";
      },
    ],
    [
      "renamed/legacy snake_case field",
      (value: Record<string, unknown>) => {
        value.data_dir = value.dataDir;
        delete value.dataDir;
      },
    ],
  ])("rejects %s", (_label, mutate) => {
    const candidate = mutableClone(agentAccessSettingsFixture);
    mutate(candidate);
    expect(isAgentAccessSettings(candidate)).toBe(false);
    expect(thrownCode(() => parseAgentAccessSettings(candidate))).toBe(
      "INVALID_AGENT_ACCESS_SETTINGS",
    );
  });

  it("reports a structured, bounded error instead of leaking the payload", () => {
    const candidate = {
      ...mutableClone(agentAccessSettingsFixture),
      dataDir: 42,
      secret: "s".repeat(5000),
    };
    try {
      parseAgentAccessSettings(candidate);
      throw new Error("expected parseAgentAccessSettings to throw");
    } catch (error) {
      const appError = error as {
        code?: string;
        message?: string;
        details?: { issue?: string; payloadPreview?: string };
      };
      expect(appError.code).toBe("INVALID_AGENT_ACCESS_SETTINGS");
      expect(appError.message).toContain("dataDir");
      expect(appError.details?.issue).toContain("dataDir");
      expect(appError.details?.payloadPreview?.length).toBeLessThanOrEqual(120);
      expect(appError.details?.payloadPreview).not.toContain("s".repeat(500));
    }
  });
});

describe("AgentGrant runtime guard", () => {
  it("accepts a full grant and a grant whose optional fields were omitted", () => {
    expect(isAgentGrant(agentGrantFixture)).toBe(true);
    expect(parseAgentGrant(agentGrantFixture)).toEqual(agentGrantFixture);

    const minimal = mutableClone(agentGrantFixture);
    delete minimal.approvedAt;
    delete minimal.resourcePolicy;
    delete minimal.scope;
    const minimalWithEmptyScope = { ...minimal, scope: {} };
    expect(isAgentGrant(minimalWithEmptyScope)).toBe(true);
  });

  it.each([
    ["missing id", (value: Record<string, unknown>) => delete value.id],
    ["empty requestId", (value: Record<string, unknown>) => (value.requestId = "")],
    [
      "old snake_case request field",
      (value: Record<string, unknown>) => {
        value.request_id = value.requestId;
        delete value.requestId;
      },
    ],
    ["unknown capability", (value: Record<string, unknown>) => (value.capability = "rootShell")],
    ["unknown status", (value: Record<string, unknown>) => (value.status = "active")],
    [
      "unknown approval option",
      (value: Record<string, unknown>) => (value.approvalOption = "forever"),
    ],
    ["empty approvalOptions", (value: Record<string, unknown>) => (value.approvalOptions = [])],
    [
      "bad approvalOptions entry",
      (value: Record<string, unknown>) => (value.approvalOptions = ["once", "forever"]),
    ],
    ["negative maxUses", (value: Record<string, unknown>) => (value.maxUses = -1)],
    ["fractional remainingUses", (value: Record<string, unknown>) => (value.remainingUses = 1.5)],
    ["non-boolean nonIdempotent", (value: Record<string, unknown>) => (value.nonIdempotent = "no")],
    [
      "bad scope methods",
      (value: Record<string, unknown>) => {
        (value.scope as Record<string, unknown>).methods = "GET";
      },
    ],
    [
      "bad scope array entry",
      (value: Record<string, unknown>) => {
        (value.scope as Record<string, unknown>).sessionIds = ["sess-1", 2];
      },
    ],
    ["bad approvedAt", (value: Record<string, unknown>) => (value.approvedAt = 12)],
    [
      "bad resource policy lifecycle",
      (value: Record<string, unknown>) => {
        (value.resourcePolicy as Record<string, unknown>).lifecycle = "forever";
      },
    ],
    [
      "bad resource policy cleanup",
      (value: Record<string, unknown>) => {
        (value.resourcePolicy as Record<string, unknown>).cleanup = "deleteAll";
      },
    ],
    [
      "bad resource policy ttl",
      (value: Record<string, unknown>) => {
        (value.resourcePolicy as Record<string, unknown>).ttlSeconds = -5;
      },
    ],
  ])("rejects %s", (_label, mutate) => {
    const candidate = mutableClone(agentGrantFixture);
    mutate(candidate);
    expect(isAgentGrant(candidate)).toBe(false);
    expect(thrownCode(() => parseAgentGrant(candidate))).toBe("INVALID_AGENT_GRANT");
  });

  it("validates the grant request shape used by the sidecar contract", () => {
    const request = {
      capability: "manageRules",
      actionFingerprint: "fingerprint-1",
      actionSummary: "Create a temporary rule",
      scope: { host: "api.example.com", methods: ["GET"] },
      reason: "Verify a rule change",
      approvalOptions: ["once"],
      expiresInSeconds: 30,
      nonIdempotent: false,
      resourcePolicy: { lifecycle: "ephemeral", ttlSeconds: 60, cleanup: "agentOwnedOnly" },
    };
    expect(isAgentGrantRequest(request)).toBe(true);
    expect(parseAgentGrantRequest(request)).toEqual(request);
    expect(isAgentGrantRequest({ ...request, expiresInSeconds: 0.5 })).toBe(false);
    expect(isAgentGrantRequest({ ...request, approvalOptions: ["forever"] })).toBe(false);
    expect(thrownCode(() => parseAgentGrantRequest({ ...request, capability: "root" }))).toBe(
      "INVALID_AGENT_GRANT_REQUEST",
    );
  });
});

describe("AgentAccess result parsers", () => {
  it("validates grant lists", () => {
    expect(isAgentAccessGrantList(agentAccessGrantListFixture)).toBe(true);
    expect(parseAgentAccessGrantList(agentAccessGrantListFixture)).toEqual(
      agentAccessGrantListFixture,
    );

    const badGrants = { ...agentAccessGrantListFixture, grants: [{ id: "incomplete" }] };
    const badCount = { ...agentAccessGrantListFixture, pendingCount: -1 };
    const badPath = { ...agentAccessGrantListFixture, storePath: 42 };
    for (const candidate of [badGrants, badCount, badPath, []]) {
      expect(isAgentAccessGrantList(candidate)).toBe(false);
      expect(thrownCode(() => parseAgentAccessGrantList(candidate))).toBe(
        "INVALID_AGENT_ACCESS_GRANT_LIST",
      );
    }
  });

  it("validates AgentAccess diagnostics", () => {
    expect(isAgentAccessTestResult(agentAccessTestResultFixture)).toBe(true);
    expect(parseAgentAccessTestResult(agentAccessTestResultFixture)).toEqual(
      agentAccessTestResultFixture,
    );
    const badStatus = {
      ...agentAccessTestResultFixture,
      checks: [{ id: "sidecar", status: "maybe", detail: null }],
    };
    const badCheck = { ...agentAccessTestResultFixture, checks: ["sidecar"] };
    const badDetail = {
      ...agentAccessTestResultFixture,
      checks: [{ id: "sidecar", status: "ok", detail: 42 }],
    };
    for (const candidate of [badStatus, badCheck, badDetail, { ok: true }]) {
      expect(isAgentAccessTestResult(candidate)).toBe(false);
      expect(thrownCode(() => parseAgentAccessTestResult(candidate))).toBe(
        "INVALID_AGENT_ACCESS_TEST_RESULT",
      );
    }
  });

  it("validates revoke results", () => {
    expect(isRevokeAgentControlResult(revokeAgentControlResultFixture)).toBe(true);
    expect(parseRevokeAgentControlResult(revokeAgentControlResultFixture)).toEqual(
      revokeAgentControlResultFixture,
    );
    const badCapability = {
      ...revokeAgentControlResultFixture,
      revokedCapabilities: ["rootShell"],
    };
    const badEffects = {
      ...revokeAgentControlResultFixture,
      activeEffects: {
        ...revokeAgentControlResultFixture.activeEffects,
        agentRuleCount: -1,
      },
    };
    const badFlag = { ...revokeAgentControlResultFixture, grantsCleared: "yes" };
    for (const candidate of [badCapability, badEffects, badFlag, null]) {
      expect(isRevokeAgentControlResult(candidate)).toBe(false);
      expect(thrownCode(() => parseRevokeAgentControlResult(candidate))).toBe(
        "INVALID_REVOKE_AGENT_CONTROL_RESULT",
      );
    }
  });

  it("validates install/remove result variants", () => {
    const skill = {
      status: "overwriteRequired",
      client: "cursor",
      path: "/home/dev/.cursor/skills/aiproxy/SKILL.md",
      managedExisting: false,
    };
    expect(isInstallAgentSkillResult(skill)).toBe(true);
    expect(parseInstallAgentSkillResult(skill)).toEqual(skill);
    expect(isInstallAgentSkillResult({ ...skill, status: "done" })).toBe(false);
    expect(thrownCode(() => parseInstallAgentSkillResult({ ...skill, client: "other" }))).toBe(
      "INVALID_INSTALL_AGENT_SKILL_RESULT",
    );

    const config = {
      status: "upToDate",
      client: "claude",
      path: "/home/dev/.claude.json",
      backupPath: null,
    };
    expect(isInstallAgentClientConfigResult(config)).toBe(true);
    expect(parseInstallAgentClientConfigResult(config)).toEqual(config);
    expect(isInstallAgentClientConfigResult({ ...config, status: "removed" })).toBe(false);
    expect(
      thrownCode(() => parseInstallAgentClientConfigResult({ ...config, backupPath: 7 })),
    ).toBe("INVALID_INSTALL_AGENT_CLIENT_CONFIG_RESULT");

    const removal = {
      status: "notInstalled",
      client: "antigravity",
      path: "/home/dev/.gemini/config/mcp_config.json",
      backupPath: null,
      skillRemoved: false,
      skillSkipped: true,
      skillError: null,
    };
    expect(isRemoveAgentClientConfigResult(removal)).toBe(true);
    expect(parseRemoveAgentClientConfigResult(removal)).toEqual(removal);
    expect(isRemoveAgentClientConfigResult({ ...removal, status: "installed" })).toBe(false);
    expect(isRemoveAgentClientConfigResult({ ...removal, skillRemoved: "no" })).toBe(false);
    expect(
      thrownCode(() => parseRemoveAgentClientConfigResult({ ...removal, skillError: 7 })),
    ).toBe("INVALID_REMOVE_AGENT_CLIENT_CONFIG_RESULT");
  });

  it("validates the audit log and rejects malformed entries", () => {
    expect(isAgentAuditLog(agentAuditLogFixture)).toBe(true);
    expect(parseAgentAuditLog(agentAuditLogFixture)).toEqual(agentAuditLogFixture);
    const badDuration = mutableClone(agentAuditLogFixture);
    (badDuration.entries as Array<Record<string, unknown>>)[0]!.durationMs = 1.5;
    const badOutcome = mutableClone(agentAuditLogFixture);
    (badOutcome.entries as Array<Record<string, unknown>>)[0]!.outcome = 42;
    const badFlag = { ...agentAuditLogFixture, truncated: "no" };
    for (const candidate of [badDuration, badOutcome, badFlag, { entries: [] }]) {
      expect(isAgentAuditLog(candidate)).toBe(false);
      expect(thrownCode(() => parseAgentAuditLog(candidate))).toBe("INVALID_AGENT_AUDIT_LOG");
    }
  });
});
