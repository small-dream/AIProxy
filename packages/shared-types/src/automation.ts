import { createContractError, isRecord, previewContractPayload } from "./common";
import type { MatchType, MapRuleMode, RewriteAction, RewriteRuleType } from "./rules";
import type { HeaderEntry } from "./sessions";

export type AutomationScope = "workspace" | "global";
export type AutomationLifecycle = "persistent" | "ephemeral";
export type AutomationKind =
  | "rewrite"
  | "map"
  | "dns"
  | "script"
  | "throttleProfile"
  | "throttleRule"
  | "breakpoint";
export type AutomationVerificationMode = "offline" | "proxy" | "external";
export type AutomationVerificationStatus =
  | "passed"
  | "not_matched"
  | "shadowed"
  | "rule_failed"
  | "upstream_failed"
  | "assertion_failed"
  | "insufficient_evidence"
  | "expired";

export type AutomationRewriteMatch = {
  methods?: string[];
  stage?: string;
  urlPattern: string;
  matchType?: MatchType;
};

export type AutomationRewriteResource = {
  enabled?: boolean;
  name: string;
  note?: string;
  priority?: number;
  match: AutomationRewriteMatch;
  rewriteType?: RewriteRuleType;
  actions: RewriteAction[];
  payload?: Record<string, unknown>;
};

export type AutomationMapResource = {
  enabled?: boolean;
  mode: MapRuleMode;
  name: string;
  note?: string;
  preservePath?: boolean;
  preserveQuery?: boolean;
  priority?: number;
  sourcePattern: string;
  approvedPath?: string;
  targetValue?: string;
  managedAssetRef?: string;
  matchType?: MatchType;
};

export type AutomationAsset = {
  ref: string;
  fileName: string;
  contentBase64: string;
  contentType?: string;
};

export type AutomationUpsert<T> = {
  id?: string;
  expectedVersion?: string;
  ref?: string;
  resource: T;
};

export type AutomationUpserts = {
  rewrite?: AutomationUpsert<AutomationRewriteResource>[];
  map?: AutomationUpsert<AutomationMapResource>[];
  dns?: unknown[];
  script?: unknown[];
  throttleProfile?: unknown[];
  throttleRule?: unknown[];
  breakpoint?: unknown[];
};

export type AutomationDelete = {
  kind: AutomationKind;
  id: string;
  expectedVersion: string;
};

export type AutomationPlan = {
  scope: AutomationScope;
  workspaceId?: string;
  lifecycle: AutomationLifecycle;
  ttlSeconds?: number;
  idempotencyKey: string;
  upserts: AutomationUpserts;
  deletes?: AutomationDelete[];
  activation?: {
    throttleProfileId?: string | null;
    throttleProfileRef?: string;
    expectedActiveProfileId?: string | null;
  };
  assets?: AutomationAsset[];
};

export type ValidateAutomationPlanInput = {
  plan: AutomationPlan;
};

export type ApplyAutomationPlanInput = {
  plan: AutomationPlan;
  expectedPlanHash: string;
  expectedScopeHash: string;
};

export type ListAutomationResourcesInput = {
  scope?: AutomationScope;
  workspaceId?: string;
  kind?: AutomationKind;
  lifecycle?: AutomationLifecycle;
  cursor?: string;
  limit?: number;
};

export type GetAutomationResourceInput = {
  kind: AutomationKind;
  id: string;
};

export type AutomationResourceSummary = {
  kind: AutomationKind;
  id: string;
  version: string;
  name: string;
  enabled: boolean;
  priority: number;
  scope: AutomationScope;
  workspaceId?: string | null;
  owner: "agent" | "user";
  lifecycle: AutomationLifecycle;
  expiresAt?: string | null;
  changeId?: string | null;
  experimentStatus?: string | null;
};

export type AutomationResourceView = AutomationResourceSummary & {
  resource: AutomationRewriteResource | AutomationMapResource | Record<string, unknown>;
};

export type AutomationResourceList = {
  items: AutomationResourceSummary[];
  nextCursor?: string | null;
};

export type AutomationPlanResource = {
  kind: AutomationKind;
  id?: string | null;
  ref?: string | null;
  operation: "create" | "update" | "delete";
  owner: "agent" | "user";
  version?: string | null;
};

export type AutomationValidationResult = {
  planHash: string;
  scopeHash: string;
  canApply: boolean;
  warnings: string[];
  resources: AutomationPlanResource[];
  summary: string;
};

export type AutomationApplyResult = {
  changeId: string;
  status: string;
  runtimeGeneration: number;
  resourceIdsByRef: Record<string, string>;
  expiresAt?: string | null;
  idempotent: boolean;
};

export type AutomationVerificationRequest = {
  ref: string;
  baselineSessionId?: string;
  method?: string;
  url?: string;
  headers?: HeaderEntry[];
  body?: string;
  jsonSet?: Record<string, unknown>;
};

export type AutomationAssertionSubject =
  | "status"
  | "requestHeader"
  | "responseHeader"
  | "responseBody"
  | "queryParam"
  | "ruleTrace"
  | "durationMs";

export type AutomationAssertionOperator =
  | "equals"
  | "contains"
  | "exists"
  | "notExists"
  | "gte"
  | "lte";

export type AutomationAssertion = {
  id: string;
  subject: AutomationAssertionSubject;
  path?: string;
  operator: AutomationAssertionOperator;
  expected?: unknown;
};

export type VerifyAutomationChangeInput = {
  changeId: string;
  mode: AutomationVerificationMode;
  baselineSessionIds?: string[];
  requests?: AutomationVerificationRequest[];
  externalSessionIds?: string[];
  assertions: AutomationAssertion[];
};

export type AutomationAssertionResult = {
  id: string;
  subject: AutomationAssertionSubject;
  path?: string | null;
  passed: boolean;
  message: string;
  actual?: unknown;
};

export type AutomationConflictCandidate = {
  ruleId: string;
  ruleName?: string;
  priority: number;
  matchType?: string;
  scope?: string;
  workspaceId?: string | null;
  sourcePattern?: string;
  outcome?: string;
  reason?: string;
};

export type AutomationConflictDiagnostic = {
  winningRuleId?: string | null;
  candidates?: AutomationConflictCandidate[];
};

export type AutomationVerificationRequestResult = {
  ref: string;
  status: AutomationVerificationStatus;
  matchedRuleIds: string[];
  assertions: AutomationAssertionResult[];
  evidenceSessionIds: string[];
  ruleTraceRefs: string[];
  responseStatus?: number | null;
  finalUrl?: string | null;
  conflict?: AutomationConflictDiagnostic | null;
};

export type AutomationVerificationResult = {
  verificationId?: string | null;
  changeId: string;
  experimentId: string;
  mode: AutomationVerificationMode;
  evidenceLevel: AutomationVerificationMode;
  runtimeGeneration: number;
  status: AutomationVerificationStatus;
  requests: AutomationVerificationRequestResult[];
  baselineSessionIds: string[];
  evidenceSessionIds: string[];
  limitations: string[];
};

export type AutomationExperiment = {
  id: string;
  changeId: string;
  objective: string;
  baselineSessionIds: string[];
  status: string;
  cleanupState: string;
  createdAt: string;
  updatedAt: string;
};

export type AutomationVerificationRecord = {
  id: string;
  experimentId: string;
  mode: AutomationVerificationMode;
  request: AutomationVerificationRequest[];
  assertions: AutomationAssertion[];
  result: AutomationVerificationResult;
  evidenceSessionIds: string[];
  limitations: string[];
  createdAt: string;
};

export type AutomationChangeItem = {
  resourceKind: AutomationKind;
  resourceId: string;
  operation: "create" | "update" | "delete";
  versionBefore?: string | null;
  versionAfter?: string | null;
  before?: unknown;
  after?: unknown;
  dependencies?: unknown;
};

export type AutomationChangeView = {
  changeId: string;
  scope: AutomationScope;
  workspaceId?: string | null;
  lifecycle: AutomationLifecycle;
  status: string;
  planHash: string;
  scopeHashBefore: string;
  scopeHashAfter: string;
  runtimeGeneration?: number | null;
  createdAt: string;
  activatedAt?: string | null;
  expiresAt?: string | null;
  items: AutomationChangeItem[];
  experiment?: AutomationExperiment | null;
  verifications: AutomationVerificationRecord[];
  rollbackScopeHash: string;
};

export type GetAutomationChangeInput = {
  changeId: string;
};

export type RollbackAutomationChangeInput = {
  changeId: string;
  expectedScopeHash: string;
};

export type ClearAgentAutomationInput = {
  scope: AutomationScope;
  workspaceId?: string;
  lifecycle: AutomationLifecycle | "all";
};

export type ClearAgentAutomationResult = {
  clearedChangeIds: string[];
  clearedResourceCount: number;
  runtimeGeneration: number;
};

export type AutomationChangedEvent = {
  reason: string;
  changeId?: string | null;
  changeIds: string[];
  runtimeGeneration: number;
  scope?: AutomationScope | null;
  workspaceId?: string | null;
  lifecycle?: AutomationLifecycle | null;
  status?: string | null;
  affectedResources?: Array<{
    kind: AutomationKind;
    id: string;
    operation: string;
  }>;
  experimentId?: string | null;
  cleanupState?: string | null;
  timestamp: string;
};

export function parseAutomationChangedEvent(value: unknown): AutomationChangedEvent | null {
  if (!isRecord(value)) return null;
  if (typeof value.reason !== "string") return null;
  if (!isStringArray(value.changeIds)) return null;
  if (!isNonNegativeInteger(value.runtimeGeneration)) return null;
  if (typeof value.timestamp !== "string" || value.timestamp.length === 0) return null;
  for (const key of [
    "changeId",
    "workspaceId",
    "status",
    "experimentId",
    "cleanupState",
  ] as const) {
    if (!isOptionalNullableString(value[key])) return null;
  }
  if (value.scope !== undefined && value.scope !== null && !isAutomationScope(value.scope)) {
    return null;
  }
  if (
    value.lifecycle !== undefined &&
    value.lifecycle !== null &&
    !isAutomationLifecycle(value.lifecycle)
  ) {
    return null;
  }
  if (value.affectedResources !== undefined) {
    if (!Array.isArray(value.affectedResources)) return null;
    for (const resource of value.affectedResources) {
      if (!isRecord(resource)) return null;
      if (!isAutomationKind(resource.kind)) return null;
      if (typeof resource.id !== "string") return null;
      if (typeof resource.operation !== "string") return null;
    }
  }
  return {
    reason: value.reason,
    ...(typeof value.changeId === "string" ? { changeId: value.changeId } : {}),
    changeIds: value.changeIds,
    runtimeGeneration: value.runtimeGeneration,
    ...(value.scope === "workspace" || value.scope === "global" ? { scope: value.scope } : {}),
    ...(typeof value.workspaceId === "string" ? { workspaceId: value.workspaceId } : {}),
    ...(value.lifecycle === "ephemeral" || value.lifecycle === "persistent"
      ? { lifecycle: value.lifecycle }
      : {}),
    ...(typeof value.status === "string" ? { status: value.status } : {}),
    ...(value.affectedResources !== undefined
      ? {
          affectedResources: value.affectedResources.map((resource) => {
            const entry = resource as Record<string, unknown>;
            return {
              kind: entry.kind as AutomationKind,
              id: entry.id as string,
              operation: entry.operation as string,
            };
          }),
        }
      : {}),
    ...(typeof value.experimentId === "string" ? { experimentId: value.experimentId } : {}),
    ...(typeof value.cleanupState === "string" ? { cleanupState: value.cleanupState } : {}),
    timestamp: value.timestamp,
  };
}

// ---------------------------------------------------------------------------
// Runtime contract guards and parsers (P1-8)
// ---------------------------------------------------------------------------

const AUTOMATION_SCOPE_SET: ReadonlySet<string> = new Set<AutomationScope>(["workspace", "global"]);
const AUTOMATION_LIFECYCLE_SET: ReadonlySet<string> = new Set<AutomationLifecycle>([
  "persistent",
  "ephemeral",
]);
const AUTOMATION_KIND_SET: ReadonlySet<string> = new Set<AutomationKind>([
  "rewrite",
  "map",
  "dns",
  "script",
  "throttleProfile",
  "throttleRule",
  "breakpoint",
]);
const AUTOMATION_VERIFICATION_MODE_SET: ReadonlySet<string> = new Set<AutomationVerificationMode>([
  "offline",
  "proxy",
  "external",
]);
const AUTOMATION_VERIFICATION_STATUS_SET: ReadonlySet<string> =
  new Set<AutomationVerificationStatus>([
    "passed",
    "not_matched",
    "shadowed",
    "rule_failed",
    "upstream_failed",
    "assertion_failed",
    "insufficient_evidence",
    "expired",
  ]);
const AUTOMATION_ASSERTION_SUBJECT_SET: ReadonlySet<string> = new Set<AutomationAssertionSubject>([
  "status",
  "requestHeader",
  "responseHeader",
  "responseBody",
  "queryParam",
  "ruleTrace",
  "durationMs",
]);
const AUTOMATION_ASSERTION_OPERATOR_SET: ReadonlySet<string> = new Set<AutomationAssertionOperator>(
  ["equals", "contains", "exists", "notExists", "gte", "lte"],
);
const AUTOMATION_CHANGE_OPERATION_SET: ReadonlySet<string> = new Set([
  "create",
  "update",
  "delete",
]);

function isNonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

function isStringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((entry) => typeof entry === "string");
}

function isOptionalNullableString(value: unknown): value is string | null | undefined {
  return value === undefined || value === null || typeof value === "string";
}

function isNonNegativeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0;
}

function isAutomationScope(value: unknown): value is AutomationScope {
  return typeof value === "string" && AUTOMATION_SCOPE_SET.has(value);
}

function isAutomationLifecycle(value: unknown): value is AutomationLifecycle {
  return typeof value === "string" && AUTOMATION_LIFECYCLE_SET.has(value);
}

function isAutomationKind(value: unknown): value is AutomationKind {
  return typeof value === "string" && AUTOMATION_KIND_SET.has(value);
}

function isAutomationVerificationMode(value: unknown): value is AutomationVerificationMode {
  return typeof value === "string" && AUTOMATION_VERIFICATION_MODE_SET.has(value);
}

function isAutomationVerificationStatus(value: unknown): value is AutomationVerificationStatus {
  return typeof value === "string" && AUTOMATION_VERIFICATION_STATUS_SET.has(value);
}

function isAutomationAssertionSubject(value: unknown): value is AutomationAssertionSubject {
  return typeof value === "string" && AUTOMATION_ASSERTION_SUBJECT_SET.has(value);
}

function isAutomationAssertionOperator(value: unknown): value is AutomationAssertionOperator {
  return typeof value === "string" && AUTOMATION_ASSERTION_OPERATOR_SET.has(value);
}

function isAutomationHeaderEntry(value: unknown): value is HeaderEntry {
  if (!isRecord(value)) return false;
  return (
    typeof value.name === "string" &&
    typeof value.value === "string" &&
    (value.isPseudo === undefined || typeof value.isPseudo === "boolean")
  );
}

function verificationRequestBodyIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isNonEmptyString(value.ref)) return `${path}.ref must be a non-empty string`;
  for (const key of ["baselineSessionId", "method", "url", "body"] as const) {
    if (!isOptionalNullableString(value[key])) {
      return `${path}.${key} must be a string, null, or omitted`;
    }
  }
  if (
    value.headers !== undefined &&
    value.headers !== null &&
    (!Array.isArray(value.headers) || !value.headers.every(isAutomationHeaderEntry))
  ) {
    return `${path}.headers must be an array of header entries`;
  }
  if (value.jsonSet !== undefined && value.jsonSet !== null && !isRecord(value.jsonSet)) {
    return `${path}.jsonSet must be an object`;
  }
  return null;
}

function verificationAssertionIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isNonEmptyString(value.id)) return `${path}.id must be a non-empty string`;
  if (!isAutomationAssertionSubject(value.subject)) {
    return `${path}.subject is not a supported assertion subject`;
  }
  if (!isOptionalNullableString(value.path)) {
    return `${path}.path must be a string, null, or omitted`;
  }
  if (!isAutomationAssertionOperator(value.operator)) {
    return `${path}.operator is not a supported assertion operator`;
  }
  return null;
}

function assertionResultIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isNonEmptyString(value.id)) return `${path}.id must be a non-empty string`;
  if (!isAutomationAssertionSubject(value.subject)) {
    return `${path}.subject is not a supported assertion subject`;
  }
  if (!isOptionalNullableString(value.path)) {
    return `${path}.path must be a string, null, or omitted`;
  }
  if (typeof value.passed !== "boolean") return `${path}.passed must be a boolean`;
  if (typeof value.message !== "string") return `${path}.message must be a string`;
  return null;
}

function conflictCandidateIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (typeof value.ruleId !== "string") return `${path}.ruleId must be a string`;
  if (!isNonNegativeInteger(value.priority)) {
    return `${path}.priority must be a non-negative integer`;
  }
  for (const key of [
    "ruleName",
    "matchType",
    "scope",
    "workspaceId",
    "sourcePattern",
    "outcome",
    "reason",
  ] as const) {
    if (!isOptionalNullableString(value[key])) {
      return `${path}.${key} must be a string, null, or omitted`;
    }
  }
  return null;
}

function conflictDiagnosticIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isOptionalNullableString(value.winningRuleId)) {
    return `${path}.winningRuleId must be a string, null, or omitted`;
  }
  if (value.candidates === undefined || value.candidates === null) return null;
  if (!Array.isArray(value.candidates)) return `${path}.candidates must be an array`;
  for (const [index, candidate] of value.candidates.entries()) {
    const issue = conflictCandidateIssue(candidate, `${path}.candidates[${index}]`);
    if (issue) return issue;
  }
  return null;
}

function verificationRequestResultIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isNonEmptyString(value.ref)) return `${path}.ref must be a non-empty string`;
  if (!isAutomationVerificationStatus(value.status)) {
    return `${path}.status is not a supported verification status`;
  }
  for (const key of ["matchedRuleIds", "evidenceSessionIds", "ruleTraceRefs"] as const) {
    if (!isStringArray(value[key])) return `${path}.${key} must be an array of strings`;
  }
  if (!Array.isArray(value.assertions)) return `${path}.assertions must be an array`;
  for (const [index, assertion] of value.assertions.entries()) {
    const issue = assertionResultIssue(assertion, `${path}.assertions[${index}]`);
    if (issue) return issue;
  }
  if (
    value.responseStatus !== undefined &&
    value.responseStatus !== null &&
    !isNonNegativeInteger(value.responseStatus)
  ) {
    return `${path}.responseStatus must be a non-negative integer, null, or omitted`;
  }
  if (!isOptionalNullableString(value.finalUrl)) {
    return `${path}.finalUrl must be a string, null, or omitted`;
  }
  if (value.conflict !== undefined && value.conflict !== null) {
    const issue = conflictDiagnosticIssue(value.conflict, `${path}.conflict`);
    if (issue) return issue;
  }
  return null;
}

function verificationResultIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isOptionalNullableString(value.verificationId)) {
    return `${path}.verificationId must be a string, null, or omitted`;
  }
  if (!isNonEmptyString(value.changeId)) return `${path}.changeId must be a non-empty string`;
  if (!isNonEmptyString(value.experimentId)) {
    return `${path}.experimentId must be a non-empty string`;
  }
  if (!isAutomationVerificationMode(value.mode)) {
    return `${path}.mode is not a supported verification mode`;
  }
  if (!isAutomationVerificationMode(value.evidenceLevel)) {
    return `${path}.evidenceLevel is not a supported verification mode`;
  }
  if (!isNonNegativeInteger(value.runtimeGeneration)) {
    return `${path}.runtimeGeneration must be a non-negative integer`;
  }
  if (!isAutomationVerificationStatus(value.status)) {
    return `${path}.status is not a supported verification status`;
  }
  if (!Array.isArray(value.requests)) return `${path}.requests must be an array`;
  for (const [index, request] of value.requests.entries()) {
    const issue = verificationRequestResultIssue(request, `${path}.requests[${index}]`);
    if (issue) return issue;
  }
  for (const key of ["baselineSessionIds", "evidenceSessionIds", "limitations"] as const) {
    if (!isStringArray(value[key])) return `${path}.${key} must be an array of strings`;
  }
  return null;
}

function verificationRecordIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isNonEmptyString(value.id)) return `${path}.id must be a non-empty string`;
  if (!isNonEmptyString(value.experimentId)) {
    return `${path}.experimentId must be a non-empty string`;
  }
  if (!isAutomationVerificationMode(value.mode)) {
    return `${path}.mode is not a supported verification mode`;
  }
  if (!Array.isArray(value.request)) return `${path}.request must be an array`;
  for (const [index, request] of value.request.entries()) {
    const issue = verificationRequestBodyIssue(request, `${path}.request[${index}]`);
    if (issue) return issue;
  }
  if (!Array.isArray(value.assertions)) return `${path}.assertions must be an array`;
  for (const [index, assertion] of value.assertions.entries()) {
    const issue = verificationAssertionIssue(assertion, `${path}.assertions[${index}]`);
    if (issue) return issue;
  }
  const resultIssue = verificationResultIssue(value.result, `${path}.result`);
  if (resultIssue) return resultIssue;
  for (const key of ["evidenceSessionIds", "limitations"] as const) {
    if (!isStringArray(value[key])) return `${path}.${key} must be an array of strings`;
  }
  if (!isNonEmptyString(value.createdAt)) {
    return `${path}.createdAt must be a non-empty string`;
  }
  return null;
}

function automationExperimentIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  for (const key of ["id", "changeId", "objective", "status", "cleanupState"] as const) {
    if (typeof value[key] !== "string") return `${path}.${key} must be a string`;
  }
  if (!isStringArray(value.baselineSessionIds)) {
    return `${path}.baselineSessionIds must be an array of strings`;
  }
  for (const key of ["createdAt", "updatedAt"] as const) {
    if (typeof value[key] !== "string") return `${path}.${key} must be a string`;
  }
  return null;
}

function automationChangeItemIssue(value: unknown, path: string): string | null {
  if (!isRecord(value)) return `${path} must be an object`;
  if (!isAutomationKind(value.resourceKind)) {
    return `${path}.resourceKind is not a supported automation kind`;
  }
  if (typeof value.resourceId !== "string") return `${path}.resourceId must be a string`;
  if (
    typeof value.operation !== "string" ||
    !AUTOMATION_CHANGE_OPERATION_SET.has(value.operation)
  ) {
    return `${path}.operation must be "create", "update", or "delete"`;
  }
  for (const key of ["versionBefore", "versionAfter"] as const) {
    if (!isOptionalNullableString(value[key])) {
      return `${path}.${key} must be a string, null, or omitted`;
    }
  }
  return null;
}

function automationChangeViewIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  if (!isNonEmptyString(value.changeId)) return "changeId must be a non-empty string";
  if (!isAutomationScope(value.scope)) return 'scope must be "workspace" or "global"';
  if (!isAutomationLifecycle(value.lifecycle)) {
    return 'lifecycle must be "persistent" or "ephemeral"';
  }
  for (const key of [
    "status",
    "planHash",
    "scopeHashBefore",
    "scopeHashAfter",
    "rollbackScopeHash",
    "createdAt",
  ] as const) {
    if (typeof value[key] !== "string") return `${key} must be a string`;
  }
  if (!isOptionalNullableString(value.workspaceId)) {
    return "workspaceId must be a string, null, or omitted";
  }
  if (
    value.runtimeGeneration !== undefined &&
    value.runtimeGeneration !== null &&
    !isNonNegativeInteger(value.runtimeGeneration)
  ) {
    return "runtimeGeneration must be a non-negative integer, null, or omitted";
  }
  for (const key of ["activatedAt", "expiresAt"] as const) {
    if (!isOptionalNullableString(value[key])) {
      return `${key} must be a string, null, or omitted`;
    }
  }
  if (!Array.isArray(value.items)) return "items must be an array";
  for (const [index, item] of value.items.entries()) {
    const issue = automationChangeItemIssue(item, `items[${index}]`);
    if (issue) return issue;
  }
  if (value.experiment !== undefined && value.experiment !== null) {
    const issue = automationExperimentIssue(value.experiment, "experiment");
    if (issue) return issue;
  }
  if (!Array.isArray(value.verifications)) return "verifications must be an array";
  for (const [index, record] of value.verifications.entries()) {
    const issue = verificationRecordIssue(record, `verifications[${index}]`);
    if (issue) return issue;
  }
  return null;
}

export function isAutomationChangeView(value: unknown): value is AutomationChangeView {
  return automationChangeViewIssue(value) === null;
}

export function parseAutomationChangeView(value: unknown): AutomationChangeView {
  const issue = automationChangeViewIssue(value);
  if (issue) {
    throw createContractError(
      "INVALID_AUTOMATION_CHANGE_VIEW",
      `Automation change payload failed validation: ${issue}.`,
      { issue, payloadPreview: previewContractPayload(value) },
    );
  }
  return value as AutomationChangeView;
}

export function parseAutomationChangeViews(value: unknown): AutomationChangeView[] {
  if (!Array.isArray(value)) {
    throw createContractError(
      "INVALID_AUTOMATION_CHANGE_VIEWS",
      "Automation change list payload failed validation: expected an array.",
      { payloadPreview: previewContractPayload(value) },
    );
  }
  return value.map((entry, index) => {
    const issue = automationChangeViewIssue(entry);
    if (issue) {
      throw createContractError(
        "INVALID_AUTOMATION_CHANGE_VIEWS",
        `Automation change list payload failed validation at index ${index}: ${issue}.`,
        { index, issue, payloadPreview: previewContractPayload(entry) },
      );
    }
    return entry as AutomationChangeView;
  });
}

function automationApplyResultIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  if (!isNonEmptyString(value.changeId)) return "changeId must be a non-empty string";
  if (typeof value.status !== "string") return "status must be a string";
  if (!isNonNegativeInteger(value.runtimeGeneration)) {
    return "runtimeGeneration must be a non-negative integer";
  }
  if (!isRecord(value.resourceIdsByRef)) return "resourceIdsByRef must be an object";
  for (const [key, id] of Object.entries(value.resourceIdsByRef)) {
    if (typeof id !== "string") return `resourceIdsByRef.${key} must be a string`;
  }
  if (!isOptionalNullableString(value.expiresAt)) {
    return "expiresAt must be a string, null, or omitted";
  }
  if (typeof value.idempotent !== "boolean") return "idempotent must be a boolean";
  return null;
}

export function isAutomationApplyResult(value: unknown): value is AutomationApplyResult {
  return automationApplyResultIssue(value) === null;
}

export function parseAutomationApplyResult(value: unknown): AutomationApplyResult {
  const issue = automationApplyResultIssue(value);
  if (issue) {
    throw createContractError(
      "INVALID_AUTOMATION_APPLY_RESULT",
      `Automation apply result payload failed validation: ${issue}.`,
      { issue, payloadPreview: previewContractPayload(value) },
    );
  }
  return value as AutomationApplyResult;
}

function clearAgentAutomationResultIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  if (!isStringArray(value.clearedChangeIds)) return "clearedChangeIds must be an array of strings";
  if (!isNonNegativeInteger(value.clearedResourceCount)) {
    return "clearedResourceCount must be a non-negative integer";
  }
  if (!isNonNegativeInteger(value.runtimeGeneration)) {
    return "runtimeGeneration must be a non-negative integer";
  }
  return null;
}

export function isClearAgentAutomationResult(value: unknown): value is ClearAgentAutomationResult {
  return clearAgentAutomationResultIssue(value) === null;
}

export function parseClearAgentAutomationResult(value: unknown): ClearAgentAutomationResult {
  const issue = clearAgentAutomationResultIssue(value);
  if (issue) {
    throw createContractError(
      "INVALID_CLEAR_AGENT_AUTOMATION_RESULT",
      `Clear Agent automation result payload failed validation: ${issue}.`,
      { issue, payloadPreview: previewContractPayload(value) },
    );
  }
  return value as ClearAgentAutomationResult;
}
