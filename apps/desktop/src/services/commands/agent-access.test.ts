import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ApproveAgentAccessGrantInput,
  InstallAgentClientConfigInput,
  InstallAgentSkillInput,
  RemoveAgentClientConfigInput,
  RevokeAgentAccessGrantInput,
  UpdateAgentAccessSettingsInput,
} from "@aiproxy/shared-types";

import agentAccessGrantListFixture from "../../../../../packages/shared-types/src/contract-fixtures/agent-access-grant-list.json";
import agentAccessSettingsFixture from "../../../../../packages/shared-types/src/contract-fixtures/agent-access-settings.json";
import agentAccessTestResultFixture from "../../../../../packages/shared-types/src/contract-fixtures/agent-access-test-result.json";
import agentAuditLogFixture from "../../../../../packages/shared-types/src/contract-fixtures/agent-audit-log.json";
import agentGrantFixture from "../../../../../packages/shared-types/src/contract-fixtures/agent-grant.json";
import revokeAgentControlResultFixture from "../../../../../packages/shared-types/src/contract-fixtures/revoke-agent-control-result.json";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("./runtime", () => ({
  isTauriRuntime: vi.fn(),
  reportCommandFailure: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime, reportCommandFailure } from "./runtime";
import {
  approveAgentAccessGrant,
  denyAgentAccessGrant,
  getAgentAccessSettings,
  getAgentAuditLog,
  installAgentClientConfig,
  installAgentSkill,
  isAgentClient,
  listAgentAccessGrants,
  pickAutomationApprovedRoot,
  removeAgentClientConfig,
  revokeAgentAccessGrant,
  revokeAgentControlPermissions,
  testAgentAccess,
  updateAgentAccessSettings,
} from "./agent-access";

const grantRequestId = agentGrantFixture.requestId;

function updateInput(): UpdateAgentAccessSettingsInput {
  return {
    enabled: false,
    permissions: { ...agentAccessSettingsFixture.permissions },
    limits: { ...agentAccessSettingsFixture.limits },
    redaction: structuredClone(agentAccessSettingsFixture.redaction),
    automationApprovedRoots: [],
    proxiedVerificationOrigins: [],
    automationCrossHostOrigins: [],
    grantRequestPolicy: { ...agentAccessSettingsFixture.grantRequestPolicy },
  } as unknown as UpdateAgentAccessSettingsInput;
}

describe("agent-access commands runtime parsing", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("parses settings from get/update and passes update input through", async () => {
    const input = updateInput();
    vi.mocked(invoke)
      .mockResolvedValueOnce(agentAccessSettingsFixture)
      .mockResolvedValueOnce({ ...agentAccessSettingsFixture, enabled: false });

    await expect(getAgentAccessSettings()).resolves.toEqual(agentAccessSettingsFixture);
    await expect(updateAgentAccessSettings(input)).resolves.toMatchObject({ enabled: false });
    expect(invoke).toHaveBeenNthCalledWith(1, "get_agent_access_settings");
    expect(invoke).toHaveBeenNthCalledWith(2, "update_agent_access_settings", { input });
  });

  it("parses grant lists and grant mutations", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(agentAccessGrantListFixture);
    await expect(listAgentAccessGrants()).resolves.toEqual(agentAccessGrantListFixture);
    expect(invoke).toHaveBeenLastCalledWith("list_agent_access_grants");

    const approveInput = {
      requestId: grantRequestId,
      option: "once",
    } as ApproveAgentAccessGrantInput;
    vi.mocked(invoke).mockResolvedValueOnce(agentGrantFixture);
    await expect(approveAgentAccessGrant(approveInput)).resolves.toEqual(agentGrantFixture);
    expect(invoke).toHaveBeenLastCalledWith("approve_agent_access_grant", { input: approveInput });

    vi.mocked(invoke).mockResolvedValueOnce(agentGrantFixture);
    await expect(denyAgentAccessGrant({ requestId: grantRequestId })).resolves.toEqual(
      agentGrantFixture,
    );
    expect(invoke).toHaveBeenLastCalledWith("deny_agent_access_grant", {
      input: { requestId: grantRequestId },
    });

    const revokeInput = { grantId: agentGrantFixture.id } as RevokeAgentAccessGrantInput;
    vi.mocked(invoke).mockResolvedValueOnce(agentGrantFixture);
    await expect(revokeAgentAccessGrant(revokeInput)).resolves.toEqual(agentGrantFixture);
    expect(invoke).toHaveBeenLastCalledWith("revoke_agent_access_grant", { input: revokeInput });
  });

  it("parses revoke-control results and diagnostics", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(revokeAgentControlResultFixture);
    await expect(revokeAgentControlPermissions()).resolves.toEqual(revokeAgentControlResultFixture);
    expect(invoke).toHaveBeenLastCalledWith("revoke_agent_control_permissions");

    vi.mocked(invoke).mockResolvedValueOnce(agentAccessTestResultFixture);
    await expect(testAgentAccess()).resolves.toEqual(agentAccessTestResultFixture);
    expect(invoke).toHaveBeenLastCalledWith("test_agent_access");
  });

  it("parses install/remove results", async () => {
    const skillInput = { client: "cursor", overwrite: true } as InstallAgentSkillInput;
    const skillResult = {
      status: "installed",
      client: "cursor",
      path: "/home/dev/.cursor/skills/aiproxy/SKILL.md",
      managedExisting: true,
    };
    vi.mocked(invoke).mockResolvedValueOnce(skillResult);
    await expect(installAgentSkill(skillInput)).resolves.toEqual(skillResult);
    expect(invoke).toHaveBeenLastCalledWith("install_agent_skill", { input: skillInput });

    const configInput = { client: "claude" } as InstallAgentClientConfigInput;
    const configResult = {
      status: "upToDate",
      client: "claude",
      path: "/home/dev/.claude.json",
      backupPath: null,
    };
    vi.mocked(invoke).mockResolvedValueOnce(configResult);
    await expect(installAgentClientConfig(configInput)).resolves.toEqual(configResult);
    expect(invoke).toHaveBeenLastCalledWith("install_agent_client_config", { input: configInput });

    const removeInput = {
      client: "antigravity",
      removeSkill: true,
    } as RemoveAgentClientConfigInput;
    const removeResult = {
      status: "removed",
      client: "antigravity",
      path: "/home/dev/.gemini/config/mcp_config.json",
      backupPath: null,
      skillRemoved: true,
      skillSkipped: false,
      skillError: null,
    };
    vi.mocked(invoke).mockResolvedValueOnce(removeResult);
    await expect(removeAgentClientConfig(removeInput)).resolves.toEqual(removeResult);
    expect(invoke).toHaveBeenLastCalledWith("remove_agent_client_config", {
      input: removeInput,
    });
  });

  it("parses the audit log and approved-root picker", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(agentAuditLogFixture);
    await expect(getAgentAuditLog(25)).resolves.toEqual(agentAuditLogFixture);
    expect(invoke).toHaveBeenLastCalledWith("get_agent_audit_log", { limit: 25 });

    vi.mocked(invoke).mockResolvedValueOnce("/workspace/fixtures");
    await expect(pickAutomationApprovedRoot("Choose root")).resolves.toBe("/workspace/fixtures");
    vi.mocked(invoke).mockResolvedValueOnce(null);
    await expect(pickAutomationApprovedRoot("Choose root")).resolves.toBeNull();
  });

  it("keeps the exported isAgentClient guard", () => {
    expect(isAgentClient("deepseekHarness")).toBe(true);
    expect(isAgentClient("codex")).toBe(true);
    expect(isAgentClient("unknown")).toBe(false);
  });

  it.each([
    [
      "getAgentAccessSettings",
      () => getAgentAccessSettings(),
      "get_agent_access_settings",
      "INVALID_AGENT_ACCESS_SETTINGS",
    ],
    [
      "updateAgentAccessSettings",
      () => updateAgentAccessSettings(updateInput()),
      "update_agent_access_settings",
      "INVALID_AGENT_ACCESS_SETTINGS",
    ],
    [
      "listAgentAccessGrants",
      () => listAgentAccessGrants(),
      "list_agent_access_grants",
      "INVALID_AGENT_ACCESS_GRANT_LIST",
    ],
    [
      "approveAgentAccessGrant",
      () => approveAgentAccessGrant({ requestId: "r1" } as ApproveAgentAccessGrantInput),
      "approve_agent_access_grant",
      "INVALID_AGENT_GRANT",
    ],
    [
      "denyAgentAccessGrant",
      () => denyAgentAccessGrant({ requestId: "r1" }),
      "deny_agent_access_grant",
      "INVALID_AGENT_GRANT",
    ],
    [
      "revokeAgentAccessGrant",
      () => revokeAgentAccessGrant({ grantId: "g1" }),
      "revoke_agent_access_grant",
      "INVALID_AGENT_GRANT",
    ],
    [
      "revokeAgentControlPermissions",
      () => revokeAgentControlPermissions(),
      "revoke_agent_control_permissions",
      "INVALID_REVOKE_AGENT_CONTROL_RESULT",
    ],
    [
      "testAgentAccess",
      () => testAgentAccess(),
      "test_agent_access",
      "INVALID_AGENT_ACCESS_TEST_RESULT",
    ],
    [
      "installAgentSkill",
      () => installAgentSkill({ client: "codex" }),
      "install_agent_skill",
      "INVALID_INSTALL_AGENT_SKILL_RESULT",
    ],
    [
      "installAgentClientConfig",
      () => installAgentClientConfig({ client: "codex" }),
      "install_agent_client_config",
      "INVALID_INSTALL_AGENT_CLIENT_CONFIG_RESULT",
    ],
    [
      "removeAgentClientConfig",
      () => removeAgentClientConfig({ client: "codex" }),
      "remove_agent_client_config",
      "INVALID_REMOVE_AGENT_CLIENT_CONFIG_RESULT",
    ],
    [
      "getAgentAuditLog",
      () => getAgentAuditLog(),
      "get_agent_audit_log",
      "INVALID_AGENT_AUDIT_LOG",
    ],
    [
      "pickAutomationApprovedRoot",
      () => pickAutomationApprovedRoot("Choose root"),
      "pick_automation_approved_root",
      "INVALID_APPROVED_ROOT_PATH",
    ],
  ])(
    "%s rejects a malformed payload with %s instead of returning it",
    async (_name, run, commandName, expectedCode) => {
      vi.mocked(invoke).mockResolvedValueOnce({});

      await expect(run()).rejects.toMatchObject({ code: expectedCode });
      expect(vi.mocked(invoke).mock.calls.at(-1)?.[0]).toBe(commandName);
      expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe(commandName);
    },
  );
});
