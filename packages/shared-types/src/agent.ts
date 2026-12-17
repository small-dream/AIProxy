import { createContractError, isRecord, previewContractPayload } from "./common";

export type AgentClient = "codex" | "claude" | "cursor" | "antigravity" | "deepseekHarness";

export type AgentAccessPermissions = {
  readSessions: boolean;
  readBodies: boolean;
  readRawBodies: boolean;
  readWebSocket: boolean;
  exportSnapshots: boolean;
  controlCapture: boolean;
  controlSystemProxy: boolean;
  manageThrottling: boolean;
  manageCertificates: boolean;
  deleteSessions: boolean;
  sendRequests: boolean;
  composeRequests: boolean;
  manageRules: boolean;
  manageAutomation: boolean;
  manageUserAutomation: boolean;
  manageScripts: boolean;
  manageCrossHostMappings: boolean;
  manageProxiedVerification: boolean;
  manageGlobalAutomation: boolean;
};

export type AgentCapability = keyof AgentAccessPermissions;
export type AgentGrantRequestPolicy = "deny" | "ask";
export type AgentGrantRequestPolicyMap = Record<AgentCapability, AgentGrantRequestPolicy>;
export type AgentGrantStatus =
  | "pending"
  | "approved"
  | "executing"
  | "succeeded"
  | "failed"
  | "unknown"
  | "expired"
  | "revoked"
  | "denied"
  | "cancelled";
export type AgentGrantApprovalOption = "once" | "fifteenMinutes";

export type AgentGrantScope = {
  changeId?: string | null;
  sessionIds?: string[];
  connectionIds?: string[];
  host?: string | null;
  pathPrefix?: string | null;
  matchUrl?: string | null;
  methods?: string[];
  workspaceId?: string | null;
  automationRoots?: string[];
  origins?: string[];
};

export type AgentGrantResourcePolicy = {
  lifecycle: "ephemeral" | "persistent";
  ttlSeconds?: number | null;
  cleanup: "agentOwnedOnly" | "manual";
};

export type AgentGrantRequest = {
  capability: AgentCapability;
  actionFingerprint: string;
  actionSummary: string;
  scope: AgentGrantScope;
  reason: string;
  approvalOptions: AgentGrantApprovalOption[];
  expiresInSeconds: number;
  nonIdempotent: boolean;
  resourcePolicy?: AgentGrantResourcePolicy | null;
};

export type AgentGrant = {
  id: string;
  requestId: string;
  capability: AgentCapability;
  clientName: string;
  clientVersion: string;
  agentInstanceId: string;
  actionFingerprint: string;
  actionSummary: string;
  scope: AgentGrantScope;
  reason: string;
  createdAt: string;
  approvedAt?: string | null;
  expiresAt: string;
  maxUses: number;
  remainingUses: number;
  resourcePolicy?: AgentGrantResourcePolicy | null;
  status: AgentGrantStatus;
  approvalOption: AgentGrantApprovalOption;
  nonIdempotent: boolean;
  approvalOptions: AgentGrantApprovalOption[];
};

export type AgentAccessGrantList = {
  grants: AgentGrant[];
  pendingCount: number;
  storePath: string;
};

export type ApproveAgentAccessGrantInput = {
  requestId: string;
  option: AgentGrantApprovalOption;
};

export type AgentAccessGrantInput = {
  requestId: string;
};

export type RevokeAgentAccessGrantInput = {
  grantId: string;
};

export type AgentAccessGrantChangedEvent = {
  grant: AgentGrant;
};

export type AgentAccessResidualEffects = {
  captureRunning: boolean;
  systemProxyEnabled: boolean;
  workspaceId?: string | null;
  certificateTrusted: boolean;
  agentRuleCount: number;
  agentThrottleRuleCount: number;
  agentAutomationResourceCount: number;
};

export type RevokeAgentControlResult = {
  revokedCapabilities: AgentCapability[];
  retainedReadCapabilities: AgentCapability[];
  activeEffects: AgentAccessResidualEffects;
  grantsCleared: boolean;
};

export type AgentAccessLimits = {
  maxSessions: number;
  maxBodyBytes: number;
  maxResponseBytes: number;
};

export type RedactionAction = "redact" | "hash";

export type RedactionPattern = {
  name: string;
  pattern: string;
  action: RedactionAction;
};

export type AgentAccessRedaction = {
  detectSensitiveValues: boolean;
  hashIdentifiers: boolean;
  customSensitiveKeys: string[];
  customPatterns: RedactionPattern[];
};

export type AgentClientInfo = {
  client: AgentClient;
  configPath: string;
  configExists: boolean;
  configInstalled: boolean;
  skillPath: string;
  skillInstalled: boolean;
  skillManaged: boolean;
  skillVersion?: string | null;
  bundledSkillVersion: string;
  configFormat: "json" | "toml" | "yaml";
  configSnippet: string;
};

export type AgentAccessSettings = {
  version: number;
  enabled: boolean;
  transport: string;
  permissions: AgentAccessPermissions;
  limits: AgentAccessLimits;
  redaction: AgentAccessRedaction;
  automationApprovedRoots: string[];
  proxiedVerificationOrigins: string[];
  automationCrossHostOrigins: string[];
  grantRequestPolicy: AgentGrantRequestPolicyMap;
  automationApprovedRootStatuses: AutomationApprovedRootStatus[];
  updatedAt?: string | null;
  dataDir: string;
  databasePath: string;
  configPath: string;
  auditPath: string;
  configExists: boolean;
  configError?: string | null;
  sidecarPath?: string | null;
  sidecarAvailable: boolean;
  sidecarVersion?: string | null;
  captureCliPath?: string | null;
  clients: AgentClientInfo[];
};

export type UpdateAgentAccessSettingsInput = {
  enabled: boolean;
  permissions: AgentAccessPermissions;
  limits: AgentAccessLimits;
  redaction: AgentAccessRedaction;
  automationApprovedRoots: string[];
  proxiedVerificationOrigins: string[];
  automationCrossHostOrigins: string[];
  grantRequestPolicy: AgentGrantRequestPolicyMap;
};

export type AutomationApprovedRootStatus = {
  path: string;
  exists: boolean;
  isDirectory: boolean;
};

export type AgentAccessCheckStatus = "ok" | "warning" | "error";

export type AgentAccessCheck = {
  id: string;
  status: AgentAccessCheckStatus;
  detail?: string | null;
};

export type AgentAccessTestResult = {
  ok: boolean;
  message: string;
  sidecarPath?: string | null;
  sidecarVersion?: string | null;
  checks: AgentAccessCheck[];
  details?: Record<string, unknown> | null;
};

export type InstallAgentSkillInput = {
  client: AgentClient;
  overwrite?: boolean;
};

export type InstallAgentSkillStatus = "installed" | "upToDate" | "overwriteRequired";

export type InstallAgentSkillResult = {
  status: InstallAgentSkillStatus;
  client: AgentClient;
  path: string;
  managedExisting: boolean;
};

export type InstallAgentClientConfigInput = {
  client: AgentClient;
};

export type InstallAgentClientConfigResult = {
  status: "installed" | "upToDate";
  client: AgentClient;
  path: string;
  backupPath?: string | null;
};

export type RemoveAgentClientConfigInput = {
  client: AgentClient;
  removeSkill?: boolean;
};

export type RemoveAgentClientConfigResult = {
  status: "removed" | "notInstalled";
  client: AgentClient;
  path: string;
  backupPath?: string | null;
  skillRemoved: boolean;
  skillSkipped: boolean;
  skillError?: string | null;
};

export type AgentAuditEntry = {
  timestamp?: string | null;
  clientName?: string | null;
  clientVersion?: string | null;
  tool?: string | null;
  actionSummary?: string | null;
  agentControl?: boolean | null;
  outcome?: string | null;
  durationMs?: number | null;
  returnedBytes?: number | null;
  redacted?: boolean | null;
  truncated?: boolean | null;
  errorCode?: string | null;
};

export type AgentAuditLog = {
  entries: AgentAuditEntry[];
  path: string;
  truncated: boolean;
};

export type AgentControlActionEvent = {
  eventId: string;
  timestamp: string;
  method: string;
  actionSummary?: string | null;
  ok: boolean;
  errorCode?: string | null;
  durationMs: number;
};

export function parseAgentControlActionEvent(value: unknown): AgentControlActionEvent | null {
  if (typeof value !== "object" || value === null) return null;
  const candidate = value as Partial<AgentControlActionEvent>;
  if (
    typeof candidate.eventId !== "string" ||
    candidate.eventId.length === 0 ||
    typeof candidate.timestamp !== "string" ||
    candidate.timestamp.length === 0 ||
    typeof candidate.method !== "string" ||
    candidate.method.length === 0 ||
    (candidate.actionSummary !== undefined &&
      candidate.actionSummary !== null &&
      typeof candidate.actionSummary !== "string") ||
    typeof candidate.ok !== "boolean" ||
    (candidate.errorCode !== undefined &&
      candidate.errorCode !== null &&
      typeof candidate.errorCode !== "string") ||
    typeof candidate.durationMs !== "number" ||
    !Number.isFinite(candidate.durationMs)
  ) {
    return null;
  }
  return {
    eventId: candidate.eventId,
    timestamp: candidate.timestamp,
    method: candidate.method,
    actionSummary: typeof candidate.actionSummary === "string" ? candidate.actionSummary : null,
    ok: candidate.ok,
    errorCode: typeof candidate.errorCode === "string" ? candidate.errorCode : null,
    durationMs: candidate.durationMs,
  };
}

// ---------------------------------------------------------------------------
// Runtime contract guards and parsers (P1-8)
//
// Tauri command results and event payloads are untrusted at the renderer
// boundary: a renamed or dropped backend field must surface as a structured
// validation error (or a skipped + logged event), never as a value that merely
// looks like an AgentAccessSettings / AgentGrant because of a type assertion.
// ---------------------------------------------------------------------------

const AGENT_CLIENT_VALUES: readonly AgentClient[] = [
  "codex",
  "claude",
  "cursor",
  "antigravity",
  "deepseekHarness",
];
const AGENT_CLIENT_SET: ReadonlySet<string> = new Set(AGENT_CLIENT_VALUES);

export const AGENT_CAPABILITIES = [
  "readSessions",
  "readBodies",
  "readRawBodies",
  "readWebSocket",
  "exportSnapshots",
  "controlCapture",
  "controlSystemProxy",
  "manageThrottling",
  "manageCertificates",
  "deleteSessions",
  "sendRequests",
  "composeRequests",
  "manageRules",
  "manageAutomation",
  "manageUserAutomation",
  "manageScripts",
  "manageCrossHostMappings",
  "manageProxiedVerification",
  "manageGlobalAutomation",
] as const satisfies readonly AgentCapability[];
const AGENT_CAPABILITY_SET: ReadonlySet<string> = new Set(AGENT_CAPABILITIES);

const AGENT_GRANT_STATUS_SET: ReadonlySet<string> = new Set<AgentGrantStatus>([
  "pending",
  "approved",
  "executing",
  "succeeded",
  "failed",
  "unknown",
  "expired",
  "revoked",
  "denied",
  "cancelled",
]);
const AGENT_GRANT_APPROVAL_OPTION_SET: ReadonlySet<string> = new Set<AgentGrantApprovalOption>([
  "once",
  "fifteenMinutes",
]);
const AGENT_GRANT_REQUEST_POLICY_SET: ReadonlySet<string> = new Set<AgentGrantRequestPolicy>([
  "deny",
  "ask",
]);
const AGENT_CLIENT_FORMAT_SET: ReadonlySet<string> = new Set<string>(["json", "toml", "yaml"]);
const AGENT_CHECK_STATUS_SET: ReadonlySet<string> = new Set<AgentAccessCheckStatus>([
  "ok",
  "warning",
  "error",
]);
const REDACTION_ACTION_SET: ReadonlySet<string> = new Set<RedactionAction>(["redact", "hash"]);

function isNonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

function isOptionalString(value: unknown): value is string | null | undefined {
  return value === undefined || value === null || typeof value === "string";
}

function isStringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((entry) => typeof entry === "string");
}

function isNonNegativeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0;
}

export function isAgentClient(value: unknown): value is AgentClient {
  return typeof value === "string" && AGENT_CLIENT_SET.has(value);
}

function isAgentCapability(value: unknown): value is AgentCapability {
  return typeof value === "string" && AGENT_CAPABILITY_SET.has(value);
}

function isAgentGrantStatus(value: unknown): value is AgentGrantStatus {
  return typeof value === "string" && AGENT_GRANT_STATUS_SET.has(value);
}

function isAgentGrantApprovalOption(value: unknown): value is AgentGrantApprovalOption {
  return typeof value === "string" && AGENT_GRANT_APPROVAL_OPTION_SET.has(value);
}

function isAgentGrantRequestPolicy(value: unknown): value is AgentGrantRequestPolicy {
  return typeof value === "string" && AGENT_GRANT_REQUEST_POLICY_SET.has(value);
}

function agentGrantScopeIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  for (const key of ["changeId", "host", "pathPrefix", "matchUrl", "workspaceId"] as const) {
    if (!isOptionalString(value[key])) {
      return `${path}.${key} must be a string, null, or omitted`;
    }
  }
  for (const key of [
    "sessionIds",
    "connectionIds",
    "methods",
    "automationRoots",
    "origins",
  ] as const) {
    if (value[key] !== undefined && !isStringArray(value[key])) {
      return `${path}.${key} must be an array of strings`;
    }
  }
  return null;
}

export function isAgentGrantScope(value: unknown): value is AgentGrantScope {
  return agentGrantScopeIssue(value, "scope") === null;
}

function agentGrantResourcePolicyIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (value.lifecycle !== "ephemeral" && value.lifecycle !== "persistent") {
    return `${path}.lifecycle must be "ephemeral" or "persistent"`;
  }
  if (value.cleanup !== "agentOwnedOnly" && value.cleanup !== "manual") {
    return `${path}.cleanup must be "agentOwnedOnly" or "manual"`;
  }
  if (
    value.ttlSeconds !== undefined &&
    value.ttlSeconds !== null &&
    !isNonNegativeInteger(value.ttlSeconds)
  ) {
    return `${path}.ttlSeconds must be a non-negative integer, null, or omitted`;
  }
  return null;
}

export function isAgentGrantResourcePolicy(value: unknown): value is AgentGrantResourcePolicy {
  return agentGrantResourcePolicyIssue(value, "resourcePolicy") === null;
}

function agentGrantRequestIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  if (!isAgentCapability(value.capability)) return "capability is not a supported capability";
  for (const key of ["actionFingerprint", "actionSummary", "reason"] as const) {
    if (typeof value[key] !== "string") return `${key} must be a string`;
  }
  if (
    !Array.isArray(value.approvalOptions) ||
    value.approvalOptions.length === 0 ||
    !value.approvalOptions.every(isAgentGrantApprovalOption)
  ) {
    return "approvalOptions must be a non-empty array of supported approval options";
  }
  if (!isNonNegativeInteger(value.expiresInSeconds)) {
    return "expiresInSeconds must be a non-negative integer";
  }
  if (typeof value.nonIdempotent !== "boolean") return "nonIdempotent must be a boolean";
  const scopeIssue = agentGrantScopeIssue(value.scope, "scope");
  if (scopeIssue) return scopeIssue;
  if (
    value.resourcePolicy !== undefined &&
    value.resourcePolicy !== null &&
    !isAgentGrantResourcePolicy(value.resourcePolicy)
  ) {
    return "resourcePolicy is invalid";
  }
  return null;
}

export function isAgentGrantRequest(value: unknown): value is AgentGrantRequest {
  return agentGrantRequestIssue(value) === null;
}

function agentGrantIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  for (const key of ["id", "requestId", "agentInstanceId"] as const) {
    if (!isNonEmptyString(value[key])) return `${key} must be a non-empty string`;
  }
  for (const key of ["createdAt", "expiresAt"] as const) {
    if (!isNonEmptyString(value[key])) return `${key} must be a non-empty string`;
  }
  for (const key of [
    "clientName",
    "clientVersion",
    "actionFingerprint",
    "actionSummary",
    "reason",
  ] as const) {
    if (typeof value[key] !== "string") return `${key} must be a string`;
  }
  if (!isAgentCapability(value.capability)) return "capability is not a supported capability";
  if (!isAgentGrantStatus(value.status)) return "status is not a supported grant status";
  if (!isAgentGrantApprovalOption(value.approvalOption)) {
    return "approvalOption is not a supported approval option";
  }
  if (
    !Array.isArray(value.approvalOptions) ||
    value.approvalOptions.length === 0 ||
    !value.approvalOptions.every(isAgentGrantApprovalOption)
  ) {
    return "approvalOptions must be a non-empty array of supported approval options";
  }
  if (!isNonNegativeInteger(value.maxUses)) return "maxUses must be a non-negative integer";
  if (!isNonNegativeInteger(value.remainingUses)) {
    return "remainingUses must be a non-negative integer";
  }
  if (typeof value.nonIdempotent !== "boolean") return "nonIdempotent must be a boolean";
  const scopeIssue = agentGrantScopeIssue(value.scope, "scope");
  if (scopeIssue) return scopeIssue;
  if (!isOptionalString(value.approvedAt)) {
    return "approvedAt must be a string, null, or omitted";
  }
  if (
    value.resourcePolicy !== undefined &&
    value.resourcePolicy !== null &&
    !isAgentGrantResourcePolicy(value.resourcePolicy)
  ) {
    return "resourcePolicy is invalid";
  }
  return null;
}

export function isAgentGrant(value: unknown): value is AgentGrant {
  return agentGrantIssue(value) === null;
}

export function parseAgentGrant(value: unknown): AgentGrant {
  const issue = agentGrantIssue(value);
  if (issue) {
    throw createContractError(
      "INVALID_AGENT_GRANT",
      `Agent grant payload failed validation: ${issue}.`,
      { issue, payloadPreview: previewContractPayload(value) },
    );
  }
  return value as AgentGrant;
}

export function parseAgentGrantRequest(value: unknown): AgentGrantRequest {
  const issue = agentGrantRequestIssue(value);
  if (issue) {
    throw createContractError(
      "INVALID_AGENT_GRANT_REQUEST",
      `Agent grant request payload failed validation: ${issue}.`,
      { issue, payloadPreview: previewContractPayload(value) },
    );
  }
  return value as AgentGrantRequest;
}

export function isAgentAccessPermissions(value: unknown): value is AgentAccessPermissions {
  if (!isRecord(value)) return false;
  return AGENT_CAPABILITIES.every((capability) => typeof value[capability] === "boolean");
}

export function isAgentAccessLimits(value: unknown): value is AgentAccessLimits {
  if (!isRecord(value)) return false;
  return (
    isNonNegativeInteger(value.maxSessions) &&
    isNonNegativeInteger(value.maxBodyBytes) &&
    isNonNegativeInteger(value.maxResponseBytes)
  );
}

function redactionPatternIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (typeof value.name !== "string") return `${path}.name must be a string`;
  if (typeof value.pattern !== "string") return `${path}.pattern must be a string`;
  if (typeof value.action !== "string" || !REDACTION_ACTION_SET.has(value.action)) {
    return `${path}.action must be "redact" or "hash"`;
  }
  return null;
}

export function isAgentAccessRedaction(value: unknown): value is AgentAccessRedaction {
  if (!isRecord(value)) return false;
  if (
    typeof value.detectSensitiveValues !== "boolean" ||
    typeof value.hashIdentifiers !== "boolean" ||
    !isStringArray(value.customSensitiveKeys) ||
    !Array.isArray(value.customPatterns)
  ) {
    return false;
  }
  return value.customPatterns.every(
    (pattern, index) => redactionPatternIssue(pattern, `customPatterns[${index}]`) === null,
  );
}

function approvedRootStatusIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (typeof value.path !== "string") return `${path}.path must be a string`;
  if (typeof value.exists !== "boolean") return `${path}.exists must be a boolean`;
  if (typeof value.isDirectory !== "boolean") return `${path}.isDirectory must be a boolean`;
  return null;
}

function agentClientInfoIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isAgentClient(value.client)) return `${path}.client is not a supported client`;
  for (const key of ["configPath", "skillPath", "bundledSkillVersion", "configSnippet"] as const) {
    if (typeof value[key] !== "string") return `${path}.${key} must be a string`;
  }
  for (const key of [
    "configExists",
    "configInstalled",
    "skillInstalled",
    "skillManaged",
  ] as const) {
    if (typeof value[key] !== "boolean") return `${path}.${key} must be a boolean`;
  }
  if (!isOptionalString(value.skillVersion)) {
    return `${path}.skillVersion must be a string, null, or omitted`;
  }
  if (typeof value.configFormat !== "string" || !AGENT_CLIENT_FORMAT_SET.has(value.configFormat)) {
    return `${path}.configFormat must be "json", "toml", or "yaml"`;
  }
  return null;
}

function agentAccessSettingsIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  if (!isNonNegativeInteger(value.version)) return "version must be a non-negative integer";
  if (typeof value.enabled !== "boolean") return "enabled must be a boolean";
  if (typeof value.transport !== "string") return "transport must be a string";
  if (!isAgentAccessPermissions(value.permissions)) return "permissions is invalid";
  if (!isAgentAccessLimits(value.limits)) return "limits is invalid";
  if (!isAgentAccessRedaction(value.redaction)) return "redaction is invalid";
  for (const key of [
    "automationApprovedRoots",
    "proxiedVerificationOrigins",
    "automationCrossHostOrigins",
  ] as const) {
    if (!isStringArray(value[key])) return `${key} must be an array of strings`;
  }
  if (!isRecord(value.grantRequestPolicy)) return "grantRequestPolicy must be an object";
  for (const capability of AGENT_CAPABILITIES) {
    if (!isAgentGrantRequestPolicy(value.grantRequestPolicy[capability])) {
      return `grantRequestPolicy.${capability} must be "deny" or "ask"`;
    }
  }
  if (!Array.isArray(value.automationApprovedRootStatuses)) {
    return "automationApprovedRootStatuses must be an array";
  }
  for (const [index, status] of value.automationApprovedRootStatuses.entries()) {
    const issue = approvedRootStatusIssue(status, `automationApprovedRootStatuses[${index}]`);
    if (issue) return issue;
  }
  if (!isOptionalString(value.updatedAt)) return "updatedAt must be a string, null, or omitted";
  for (const key of ["dataDir", "databasePath", "configPath", "auditPath"] as const) {
    if (typeof value[key] !== "string") return `${key} must be a string`;
  }
  if (typeof value.configExists !== "boolean") return "configExists must be a boolean";
  for (const key of ["configError", "sidecarPath", "sidecarVersion", "captureCliPath"] as const) {
    if (!isOptionalString(value[key])) return `${key} must be a string, null, or omitted`;
  }
  if (typeof value.sidecarAvailable !== "boolean") return "sidecarAvailable must be a boolean";
  if (!Array.isArray(value.clients)) return "clients must be an array";
  for (const [index, client] of value.clients.entries()) {
    const issue = agentClientInfoIssue(client, `clients[${index}]`);
    if (issue) return issue;
  }
  return null;
}

export function isAgentAccessSettings(value: unknown): value is AgentAccessSettings {
  return agentAccessSettingsIssue(value) === null;
}

export function parseAgentAccessSettings(value: unknown): AgentAccessSettings {
  const issue = agentAccessSettingsIssue(value);
  if (issue) {
    throw createContractError(
      "INVALID_AGENT_ACCESS_SETTINGS",
      `Agent access settings payload failed validation: ${issue}.`,
      { issue, payloadPreview: previewContractPayload(value) },
    );
  }
  return value as AgentAccessSettings;
}

export function isAgentAccessGrantList(value: unknown): value is AgentAccessGrantList {
  if (!isRecord(value)) return false;
  return (
    Array.isArray(value.grants) &&
    value.grants.every(isAgentGrant) &&
    isNonNegativeInteger(value.pendingCount) &&
    typeof value.storePath === "string"
  );
}

export function parseAgentAccessGrantList(value: unknown): AgentAccessGrantList {
  if (!isAgentAccessGrantList(value)) {
    const issue = !isRecord(value)
      ? "expected an object"
      : !Array.isArray(value.grants)
        ? "grants must be an array"
        : !value.grants.every(isAgentGrant)
          ? "grants contains an invalid grant"
          : !isNonNegativeInteger(value.pendingCount)
            ? "pendingCount must be a non-negative integer"
            : "storePath must be a string";
    throw createContractError(
      "INVALID_AGENT_ACCESS_GRANT_LIST",
      `Agent access grant list payload failed validation: ${issue}.`,
      { issue, payloadPreview: previewContractPayload(value) },
    );
  }
  return value;
}

export function isAgentAccessTestResult(value: unknown): value is AgentAccessTestResult {
  if (!isRecord(value)) return false;
  if (typeof value.ok !== "boolean" || typeof value.message !== "string") return false;
  if (!isOptionalString(value.sidecarPath) || !isOptionalString(value.sidecarVersion)) return false;
  if (!Array.isArray(value.checks)) return false;
  for (const check of value.checks) {
    if (!isRecord(check)) return false;
    if (typeof check.id !== "string") return false;
    if (typeof check.status !== "string" || !AGENT_CHECK_STATUS_SET.has(check.status)) {
      return false;
    }
    if (!isOptionalString(check.detail)) return false;
  }
  return value.details === undefined || value.details === null || isRecord(value.details);
}

export function parseAgentAccessTestResult(value: unknown): AgentAccessTestResult {
  if (!isAgentAccessTestResult(value)) {
    throw createContractError(
      "INVALID_AGENT_ACCESS_TEST_RESULT",
      "Agent access diagnostics payload failed validation.",
      { payloadPreview: previewContractPayload(value) },
    );
  }
  return value;
}

export function isAgentAccessResidualEffects(value: unknown): value is AgentAccessResidualEffects {
  if (!isRecord(value)) return false;
  return (
    typeof value.captureRunning === "boolean" &&
    typeof value.systemProxyEnabled === "boolean" &&
    isOptionalString(value.workspaceId) &&
    typeof value.certificateTrusted === "boolean" &&
    isNonNegativeInteger(value.agentRuleCount) &&
    isNonNegativeInteger(value.agentThrottleRuleCount) &&
    isNonNegativeInteger(value.agentAutomationResourceCount)
  );
}

export function isRevokeAgentControlResult(value: unknown): value is RevokeAgentControlResult {
  if (!isRecord(value)) return false;
  return (
    Array.isArray(value.revokedCapabilities) &&
    value.revokedCapabilities.every(isAgentCapability) &&
    Array.isArray(value.retainedReadCapabilities) &&
    value.retainedReadCapabilities.every(isAgentCapability) &&
    isAgentAccessResidualEffects(value.activeEffects) &&
    typeof value.grantsCleared === "boolean"
  );
}

export function parseRevokeAgentControlResult(value: unknown): RevokeAgentControlResult {
  if (!isRevokeAgentControlResult(value)) {
    throw createContractError(
      "INVALID_REVOKE_AGENT_CONTROL_RESULT",
      "Revoke Agent control permissions payload failed validation.",
      { payloadPreview: previewContractPayload(value) },
    );
  }
  return value;
}

export function isInstallAgentSkillResult(value: unknown): value is InstallAgentSkillResult {
  if (!isRecord(value)) return false;
  return (
    (value.status === "installed" ||
      value.status === "upToDate" ||
      value.status === "overwriteRequired") &&
    isAgentClient(value.client) &&
    typeof value.path === "string" &&
    typeof value.managedExisting === "boolean"
  );
}

export function parseInstallAgentSkillResult(value: unknown): InstallAgentSkillResult {
  if (!isInstallAgentSkillResult(value)) {
    throw createContractError(
      "INVALID_INSTALL_AGENT_SKILL_RESULT",
      "Install Agent skill payload failed validation.",
      { payloadPreview: previewContractPayload(value) },
    );
  }
  return value;
}

export function isInstallAgentClientConfigResult(
  value: unknown,
): value is InstallAgentClientConfigResult {
  if (!isRecord(value)) return false;
  return (
    (value.status === "installed" || value.status === "upToDate") &&
    isAgentClient(value.client) &&
    typeof value.path === "string" &&
    isOptionalString(value.backupPath)
  );
}

export function parseInstallAgentClientConfigResult(
  value: unknown,
): InstallAgentClientConfigResult {
  if (!isInstallAgentClientConfigResult(value)) {
    throw createContractError(
      "INVALID_INSTALL_AGENT_CLIENT_CONFIG_RESULT",
      "Install Agent client config payload failed validation.",
      { payloadPreview: previewContractPayload(value) },
    );
  }
  return value;
}

export function isRemoveAgentClientConfigResult(
  value: unknown,
): value is RemoveAgentClientConfigResult {
  if (!isRecord(value)) return false;
  return (
    (value.status === "removed" || value.status === "notInstalled") &&
    isAgentClient(value.client) &&
    typeof value.path === "string" &&
    isOptionalString(value.backupPath) &&
    typeof value.skillRemoved === "boolean" &&
    typeof value.skillSkipped === "boolean" &&
    isOptionalString(value.skillError)
  );
}

export function parseRemoveAgentClientConfigResult(value: unknown): RemoveAgentClientConfigResult {
  if (!isRemoveAgentClientConfigResult(value)) {
    throw createContractError(
      "INVALID_REMOVE_AGENT_CLIENT_CONFIG_RESULT",
      "Remove Agent client config payload failed validation.",
      { payloadPreview: previewContractPayload(value) },
    );
  }
  return value;
}

function agentAuditEntryIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  for (const key of [
    "timestamp",
    "clientName",
    "clientVersion",
    "tool",
    "actionSummary",
    "outcome",
    "errorCode",
  ] as const) {
    if (!isOptionalString(value[key])) return `${path}.${key} must be a string, null, or omitted`;
  }
  for (const key of ["agentControl", "redacted", "truncated"] as const) {
    if (value[key] !== undefined && value[key] !== null && typeof value[key] !== "boolean") {
      return `${path}.${key} must be a boolean, null, or omitted`;
    }
  }
  for (const key of ["durationMs", "returnedBytes"] as const) {
    if (value[key] !== undefined && value[key] !== null && !isNonNegativeInteger(value[key])) {
      return `${path}.${key} must be a non-negative integer, null, or omitted`;
    }
  }
  return null;
}

export function isAgentAuditLog(value: unknown): value is AgentAuditLog {
  if (!isRecord(value)) return false;
  if (!Array.isArray(value.entries) || typeof value.path !== "string") return false;
  if (typeof value.truncated !== "boolean") return false;
  return value.entries.every(
    (entry, index) => agentAuditEntryIssue(entry, `entries[${index}]`) === null,
  );
}

export function parseAgentAuditLog(value: unknown): AgentAuditLog {
  if (!isAgentAuditLog(value)) {
    let issue = "expected an object";
    if (isRecord(value)) {
      if (!Array.isArray(value.entries)) issue = "entries must be an array";
      else if (typeof value.path !== "string") issue = "path must be a string";
      else if (typeof value.truncated !== "boolean") issue = "truncated must be a boolean";
      else {
        const badIndex = value.entries.findIndex(
          (entry, index) => agentAuditEntryIssue(entry, `entries[${index}]`) !== null,
        );
        issue = agentAuditEntryIssue(value.entries[badIndex], `entries[${badIndex}]`) ?? issue;
      }
    }
    throw createContractError(
      "INVALID_AGENT_AUDIT_LOG",
      `Agent audit log payload failed validation: ${issue}.`,
      { issue, payloadPreview: previewContractPayload(value) },
    );
  }
  return value;
}
