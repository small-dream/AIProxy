import { invoke } from "@tauri-apps/api/core";

import {
  coerceAppError,
  type AgentAccessGrantInput,
  type AgentAccessGrantList,
  type AgentAccessSettings,
  type AgentAccessTestResult,
  type AgentAuditLog,
  type AgentClient,
  type AgentGrant,
  type AgentGrantRequestPolicyMap,
  type ApproveAgentAccessGrantInput,
  type InstallAgentClientConfigInput,
  type InstallAgentClientConfigResult,
  type InstallAgentSkillInput,
  type InstallAgentSkillResult,
  type RemoveAgentClientConfigInput,
  type RemoveAgentClientConfigResult,
  type RevokeAgentAccessGrantInput,
  type RevokeAgentControlResult,
  type UpdateAgentAccessSettingsInput,
} from "@aiproxy/shared-types";

import { logDevInfo } from "@/services/logger/dev-logger";

import { isTauriRuntime, reportCommandFailure } from "./runtime";

const defaultPermissions = {
  readSessions: true,
  readBodies: true,
  readRawBodies: false,
  readWebSocket: false,
  exportSnapshots: false,
  controlCapture: false,
  controlSystemProxy: false,
  manageThrottling: false,
  manageCertificates: false,
  deleteSessions: false,
  sendRequests: false,
  composeRequests: false,
  manageRules: false,
  manageAutomation: false,
  manageUserAutomation: false,
  manageScripts: false,
  manageCrossHostMappings: false,
  manageProxiedVerification: false,
  manageGlobalAutomation: false,
};

const defaultGrantRequestPolicy = Object.fromEntries(
  Object.keys(defaultPermissions).map((capability) => [
    capability,
    [
      "controlSystemProxy",
      "manageThrottling",
      "manageCertificates",
      "deleteSessions",
      "manageScripts",
      "manageCrossHostMappings",
      "manageUserAutomation",
      "manageGlobalAutomation",
    ].includes(capability)
      ? "deny"
      : "ask",
  ]),
) as AgentGrantRequestPolicyMap;

const fallbackGrants: AgentAccessGrantList = {
  grants: [],
  pendingCount: 0,
  storePath: "<path-to-aiproxy-data>/agent-grants.json",
};

const fallbackClients: AgentAccessSettings["clients"] = [
  {
    client: "codex",
    configPath: "~/.codex/config.toml",
    configExists: false,
    configInstalled: false,
    skillPath: "~/.codex/skills/aiproxy/SKILL.md",
    skillInstalled: false,
    skillManaged: false,
    skillVersion: null,
    bundledSkillVersion: "4.3",
    configFormat: "toml",
    configSnippet:
      '[mcp_servers.aiproxy]\ncommand = "<path-to-aiproxy-mcp>"\nargs = ["--data-dir", "<path-to-aiproxy-data>"]\n',
  },
  {
    client: "claude",
    configPath: "~/.claude.json",
    configExists: false,
    configInstalled: false,
    skillPath: "~/.claude/skills/aiproxy/SKILL.md",
    skillInstalled: false,
    skillManaged: false,
    skillVersion: null,
    bundledSkillVersion: "4.3",
    configFormat: "json",
    configSnippet: JSON.stringify(
      {
        mcpServers: {
          aiproxy: {
            type: "stdio",
            command: "<path-to-aiproxy-mcp>",
            args: ["--data-dir", "<path-to-aiproxy-data>"],
          },
        },
      },
      null,
      2,
    ),
  },
  {
    client: "cursor",
    configPath: "~/.cursor/mcp.json",
    configExists: false,
    configInstalled: false,
    skillPath: "~/.cursor/skills/aiproxy/SKILL.md",
    skillInstalled: false,
    skillManaged: false,
    skillVersion: null,
    bundledSkillVersion: "4.3",
    configFormat: "json",
    configSnippet: JSON.stringify(
      {
        mcpServers: {
          aiproxy: {
            command: "<path-to-aiproxy-mcp>",
            args: ["--data-dir", "<path-to-aiproxy-data>"],
          },
        },
      },
      null,
      2,
    ),
  },
  {
    client: "antigravity",
    configPath: "~/.gemini/config/mcp_config.json",
    configExists: false,
    configInstalled: false,
    skillPath: "~/.gemini/config/skills/aiproxy/SKILL.md",
    skillInstalled: false,
    skillManaged: false,
    skillVersion: null,
    bundledSkillVersion: "4.3",
    configFormat: "json",
    configSnippet: JSON.stringify(
      {
        mcpServers: {
          aiproxy: {
            command: "<path-to-aiproxy-mcp>",
            args: ["--data-dir", "<path-to-aiproxy-data>"],
          },
        },
      },
      null,
      2,
    ),
  },
  {
    client: "deepseekHarness",
    configPath: "~/.dsh/cordis.patch.yml",
    configExists: false,
    configInstalled: false,
    skillPath: "~/.dsh/skills/aiproxy/SKILL.md",
    skillInstalled: false,
    skillManaged: false,
    skillVersion: null,
    bundledSkillVersion: "4.3",
    configFormat: "yaml",
    configSnippet: [
      "# >>> AIProxy managed MCP server: aiproxy",
      "- insert:",
      "    - id: mcp-aiproxy",
      "      name: '@deepseek-ai/dsh-mcp-client'",
      "      config:",
      "        serverName: aiproxy",
      "        transport: stdio",
      "        command: '<path-to-aiproxy-mcp>'",
      "        args:",
      "          - '--data-dir'",
      "          - '<path-to-aiproxy-data>'",
      "# <<< AIProxy managed MCP server: aiproxy",
      "",
    ].join("\n"),
  },
];

let fallbackSettings: AgentAccessSettings = {
  version: 5,
  enabled: false,
  transport: "stdio",
  permissions: defaultPermissions,
  limits: {
    maxSessions: 100,
    maxBodyBytes: 256 * 1024,
    maxResponseBytes: 1024 * 1024,
  },
  redaction: {
    detectSensitiveValues: true,
    hashIdentifiers: true,
    customSensitiveKeys: [],
    customPatterns: [],
  },
  updatedAt: null,
  dataDir: "<path-to-aiproxy-data>",
  databasePath: "<path-to-aiproxy-data>/aiproxy.db",
  configPath: "<path-to-aiproxy-data>/agent-access.json",
  auditPath: "<path-to-aiproxy-data>/agent-audit.jsonl",
  configExists: false,
  configError: null,
  sidecarPath: null,
  sidecarAvailable: false,
  sidecarVersion: null,
  captureCliPath: null,
  automationApprovedRoots: [],
  proxiedVerificationOrigins: [],
  automationCrossHostOrigins: [],
  grantRequestPolicy: defaultGrantRequestPolicy,
  automationApprovedRootStatuses: [],
  clients: fallbackClients,
};

export async function getAgentAccessSettings(): Promise<AgentAccessSettings> {
  if (!isTauriRuntime()) {
    return fallbackSettings;
  }

  try {
    return await invoke<AgentAccessSettings>("get_agent_access_settings");
  } catch (error) {
    reportCommandFailure("get_agent_access_settings", error);
    throw coerceAppError(error);
  }
}

export async function updateAgentAccessSettings(
  input: UpdateAgentAccessSettingsInput,
): Promise<AgentAccessSettings> {
  if (!isTauriRuntime()) {
    fallbackSettings = {
      ...fallbackSettings,
      enabled: input.enabled,
      permissions: input.permissions,
      limits: input.limits,
      redaction: input.redaction,
      grantRequestPolicy: input.grantRequestPolicy,
      updatedAt: new Date().toISOString(),
    };
    return fallbackSettings;
  }

  try {
    logDevInfo("ui.commands", "update_agent_access_settings_requested", {
      enabled: input.enabled,
      readBodies: input.permissions.readBodies,
      readRawBodies: input.permissions.readRawBodies,
      readWebSocket: input.permissions.readWebSocket,
    });
    return await invoke<AgentAccessSettings>("update_agent_access_settings", { input });
  } catch (error) {
    reportCommandFailure("update_agent_access_settings", error);
    throw coerceAppError(error);
  }
}

export async function listAgentAccessGrants(): Promise<AgentAccessGrantList> {
  if (!isTauriRuntime()) return fallbackGrants;
  try {
    return await invoke<AgentAccessGrantList>("list_agent_access_grants");
  } catch (error) {
    reportCommandFailure("list_agent_access_grants", error);
    throw coerceAppError(error);
  }
}

export async function approveAgentAccessGrant(
  input: ApproveAgentAccessGrantInput,
): Promise<AgentGrant> {
  if (!isTauriRuntime()) throw new Error("Agent approvals require the desktop runtime.");
  try {
    return await invoke<AgentGrant>("approve_agent_access_grant", { input });
  } catch (error) {
    reportCommandFailure("approve_agent_access_grant", error);
    throw coerceAppError(error);
  }
}

export async function denyAgentAccessGrant(input: AgentAccessGrantInput): Promise<AgentGrant> {
  if (!isTauriRuntime()) throw new Error("Agent approvals require the desktop runtime.");
  try {
    return await invoke<AgentGrant>("deny_agent_access_grant", { input });
  } catch (error) {
    reportCommandFailure("deny_agent_access_grant", error);
    throw coerceAppError(error);
  }
}

export async function revokeAgentAccessGrant(
  input: RevokeAgentAccessGrantInput,
): Promise<AgentGrant> {
  if (!isTauriRuntime()) throw new Error("Agent approvals require the desktop runtime.");
  try {
    return await invoke<AgentGrant>("revoke_agent_access_grant", { input });
  } catch (error) {
    reportCommandFailure("revoke_agent_access_grant", error);
    throw coerceAppError(error);
  }
}

export async function revokeAgentControlPermissions(): Promise<RevokeAgentControlResult> {
  if (!isTauriRuntime()) {
    return {
      revokedCapabilities: [],
      retainedReadCapabilities: [],
      activeEffects: {
        captureRunning: false,
        systemProxyEnabled: false,
        workspaceId: null,
        certificateTrusted: false,
        agentRuleCount: 0,
        agentThrottleRuleCount: 0,
        agentAutomationResourceCount: 0,
      },
      grantsCleared: true,
    };
  }
  try {
    return await invoke<RevokeAgentControlResult>("revoke_agent_control_permissions");
  } catch (error) {
    reportCommandFailure("revoke_agent_control_permissions", error);
    throw coerceAppError(error);
  }
}

export async function testAgentAccess(): Promise<AgentAccessTestResult> {
  if (!isTauriRuntime()) {
    return {
      ok: false,
      message: "MCP diagnostics require the desktop runtime.",
      checks: [
        {
          id: "sidecar",
          status: "error",
          detail: "MCP diagnostics require the desktop runtime.",
        },
      ],
    };
  }

  try {
    logDevInfo("ui.commands", "test_agent_access_requested");
    return await invoke<AgentAccessTestResult>("test_agent_access");
  } catch (error) {
    reportCommandFailure("test_agent_access", error);
    throw coerceAppError(error);
  }
}

export async function installAgentSkill(
  input: InstallAgentSkillInput,
): Promise<InstallAgentSkillResult> {
  if (!isTauriRuntime()) {
    return {
      status: "installed",
      client: input.client,
      path: fallbackClients.find((client) => client.client === input.client)?.skillPath ?? "",
      managedExisting: false,
    };
  }

  try {
    logDevInfo("ui.commands", "install_agent_skill_requested", {
      client: input.client,
      overwrite: input.overwrite ?? false,
    });
    return await invoke<InstallAgentSkillResult>("install_agent_skill", { input });
  } catch (error) {
    reportCommandFailure("install_agent_skill", error);
    throw coerceAppError(error);
  }
}

export async function installAgentClientConfig(
  input: InstallAgentClientConfigInput,
): Promise<InstallAgentClientConfigResult> {
  if (!isTauriRuntime()) {
    return {
      status: "installed",
      client: input.client,
      path: fallbackClients.find((client) => client.client === input.client)?.configPath ?? "",
      backupPath: null,
    };
  }

  try {
    logDevInfo("ui.commands", "install_agent_client_config_requested", {
      client: input.client,
    });
    return await invoke<InstallAgentClientConfigResult>("install_agent_client_config", { input });
  } catch (error) {
    reportCommandFailure("install_agent_client_config", error);
    throw coerceAppError(error);
  }
}

export async function removeAgentClientConfig(
  input: RemoveAgentClientConfigInput,
): Promise<RemoveAgentClientConfigResult> {
  if (!isTauriRuntime()) {
    return {
      status: "removed",
      client: input.client,
      path: fallbackClients.find((client) => client.client === input.client)?.configPath ?? "",
      backupPath: null,
      skillRemoved: input.removeSkill ?? false,
      skillSkipped: false,
    };
  }

  try {
    logDevInfo("ui.commands", "remove_agent_client_config_requested", {
      client: input.client,
      removeSkill: input.removeSkill ?? false,
    });
    return await invoke<RemoveAgentClientConfigResult>("remove_agent_client_config", { input });
  } catch (error) {
    reportCommandFailure("remove_agent_client_config", error);
    throw coerceAppError(error);
  }
}

export async function getAgentAuditLog(limit = 50): Promise<AgentAuditLog> {
  if (!isTauriRuntime()) {
    return { entries: [], path: fallbackSettings.auditPath, truncated: false };
  }

  try {
    return await invoke<AgentAuditLog>("get_agent_audit_log", { limit });
  } catch (error) {
    reportCommandFailure("get_agent_audit_log", error);
    throw coerceAppError(error);
  }
}

export async function pickAutomationApprovedRoot(title: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }

  try {
    return await invoke<string | null>("pick_automation_approved_root", { title });
  } catch (error) {
    reportCommandFailure("pick_automation_approved_root", error);
    throw coerceAppError(error);
  }
}

export function isAgentClient(value: string): value is AgentClient {
  return (
    value === "codex" ||
    value === "claude" ||
    value === "cursor" ||
    value === "antigravity" ||
    value === "deepseekHarness"
  );
}
