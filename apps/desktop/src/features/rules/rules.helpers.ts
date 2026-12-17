import {
  DEFAULT_WORKSPACE_ID,
  type BreakpointRule,
  type BreakpointStage,
  type DnsMappingRule,
  type MapRule,
  type RewriteAction,
  type RewriteRule,
  type RewriteRuleType,
  type RuleMatch,
  type ScriptRule,
} from "@aiproxy/shared-types";

import { useI18n } from "@/i18n";

import { DEFAULT_RULE_PRIORITY } from "@/features/rules/rules-priority.helpers";

export const HTTP_METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"] as const;

export type RulesTabValue = "automation" | "breakpoint" | "rewrite" | "mapping" | "script";
export type TranslationFn = ReturnType<typeof useI18n>["t"];

/**
 * P0-2 phase 2: imperative API every Rules tab panel exposes to the page.
 * Switching tabs unmounts the active panel, so the page asks it to confirm
 * before discarding an in-flight editor draft. (`RewriteRulesPanelHandle`
 * predates this shared shape and is structurally identical.)
 */
export type RulesPanelHandle = {
  /** True while the panel holds an unsaved editor draft. */
  isDirty: boolean;
  /** Resolves true when leaving is allowed (not dirty, or user discarded). */
  confirmLeave: () => Promise<boolean>;
};

/* ── Factory helpers ──────────────────────────────────────────────── */

function createEmptyRuleMatch(): RuleMatch {
  return { urlPattern: "", methods: [], stage: "either" };
}

export function createEmptyBreakpointRule(): BreakpointRule {
  return { id: crypto.randomUUID(), enabled: true, urlPattern: "", methods: [], stage: "request" };
}

export function createEmptyRewriteAction(rewriteType: RewriteRuleType): RewriteAction {
  switch (rewriteType) {
    case "query":
      return { rewriteType, payload: { operation: "set", paramName: "", value: "" } };
    case "body":
      return {
        rewriteType,
        payload: {
          contentType: "application/json",
          fields: [{ operation: "set", path: "", value: "", valueType: "string" }],
          mode: "replace",
          target: "response",
          text: "",
        },
      };
    case "redirect":
      return {
        rewriteType,
        payload: { preservePath: true, preserveQuery: true, targetUrl: "" },
      };
    case "header":
    default:
      return {
        rewriteType: "header",
        payload: { headerName: "", operation: "set", target: "request", value: "" },
      };
  }
}

export function createEmptyRewriteRule(
  rewriteType: RewriteRuleType = "header",
  workspaceId: string = DEFAULT_WORKSPACE_ID,
): RewriteRule {
  return {
    id: crypto.randomUUID(),
    workspaceId,
    name: "",
    enabled: true,
    priority: DEFAULT_RULE_PRIORITY,
    match: createEmptyRuleMatch(),
    note: "",
    rewriteType,
    actions: [createEmptyRewriteAction(rewriteType)],
  };
}

/* ── Dirty-check equality (P0-2) ──────────────────────────────────── */

/**
 * Field-by-field equality for the rewrite editor's unsaved-changes guard.
 * `id` is deliberately ignored — an unsaved draft carries a freshly minted
 * uuid, and comparing against an empty-rule baseline must not depend on it.
 * Optional fields are normalized so `undefined` equals the empty default the
 * editor form produces (`note`: "" vs undefined, `match.matchType`: unset vs
 * "contains").
 */
export function isRewriteRuleEqual(a: RewriteRule, b: RewriteRule): boolean {
  if (
    a.name !== b.name ||
    (a.note ?? "") !== (b.note ?? "") ||
    a.enabled !== b.enabled ||
    a.priority !== b.priority ||
    a.rewriteType !== b.rewriteType ||
    a.workspaceId !== b.workspaceId
  ) {
    return false;
  }
  if (!isRuleMatchEqual(a.match, b.match)) return false;
  return isJsonEqual(a.actions, b.actions);
}

function isRuleMatchEqual(a: RuleMatch, b: RuleMatch): boolean {
  // An unset matchType behaves as "contains" everywhere it is evaluated.
  const matchTypeA = a.matchType ?? "contains";
  const matchTypeB = b.matchType ?? "contains";
  return (
    a.urlPattern === b.urlPattern &&
    a.stage === b.stage &&
    matchTypeA === matchTypeB &&
    isJsonEqual(a.methods, b.methods)
  );
}

/** Structural equality for plain JSON data (actions payloads, method lists). */
function isJsonEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((item, index) => isJsonEqual(item, b[index]));
  }
  if (a !== null && b !== null && typeof a === "object" && typeof b === "object") {
    const keysA = Object.keys(a).sort();
    const keysB = Object.keys(b).sort();
    if (keysA.length !== keysB.length) return false;
    return keysA.every((key, index) => {
      const recordA = a as Record<string, unknown>;
      const recordB = b as Record<string, unknown>;
      return key === keysB[index] && isJsonEqual(recordA[key], recordB[key]);
    });
  }
  return false;
}

/* ── Dirty-check equality for the other rule editors (P0-2 phase 2) ──
 *
 * Same contract as isRewriteRuleEqual: `id` is ignored (an unsaved draft
 * carries a freshly minted uuid), and optional fields are normalized to the
 * defaults the editor forms produce.
 */

export function isBreakpointRuleEqual(a: BreakpointRule, b: BreakpointRule): boolean {
  const matchTypeA = a.matchType ?? "contains";
  const matchTypeB = b.matchType ?? "contains";
  return (
    a.enabled === b.enabled &&
    a.urlPattern === b.urlPattern &&
    a.stage === b.stage &&
    matchTypeA === matchTypeB &&
    isJsonEqual(a.methods, b.methods)
  );
}

export function isMapRuleEqual(a: MapRule, b: MapRule): boolean {
  // An unset matchType behaves as "contains" everywhere it is evaluated.
  const matchTypeA = a.matchType ?? "contains";
  const matchTypeB = b.matchType ?? "contains";
  return (
    a.mode === b.mode &&
    a.name === b.name &&
    (a.note ?? "") === (b.note ?? "") &&
    a.enabled === b.enabled &&
    a.priority === b.priority &&
    a.workspaceId === b.workspaceId &&
    a.sourcePattern === b.sourcePattern &&
    a.targetValue === b.targetValue &&
    matchTypeA === matchTypeB &&
    a.preservePath === b.preservePath &&
    a.preserveQuery === b.preserveQuery
  );
}

export function isDnsMappingRuleEqual(a: DnsMappingRule, b: DnsMappingRule): boolean {
  const matchTypeA = a.matchType ?? "contains";
  const matchTypeB = b.matchType ?? "contains";
  return (
    a.name === b.name &&
    (a.note ?? "") === (b.note ?? "") &&
    a.enabled === b.enabled &&
    a.priority === b.priority &&
    a.workspaceId === b.workspaceId &&
    a.hostPattern === b.hostPattern &&
    a.targetIp === b.targetIp &&
    matchTypeA === matchTypeB
  );
}

export function isScriptRuleEqual(a: ScriptRule, b: ScriptRule): boolean {
  return (
    a.name === b.name &&
    (a.note ?? "") === (b.note ?? "") &&
    a.enabled === b.enabled &&
    a.priority === b.priority &&
    a.workspaceId === b.workspaceId &&
    a.language === b.language &&
    a.sourceType === b.sourceType &&
    a.sourceCode === b.sourceCode &&
    isRuleMatchEqual(a.match, b.match) &&
    isJsonEqual(a.entrypoints, b.entrypoints)
  );
}

export function createEmptyMapRule(
  mode: MapRule["mode"],
  workspaceId: string = DEFAULT_WORKSPACE_ID,
): MapRule {
  return {
    id: crypto.randomUUID(),
    workspaceId,
    mode,
    name: "",
    enabled: true,
    priority: DEFAULT_RULE_PRIORITY,
    sourcePattern: "",
    targetValue: "",
    preservePath: true,
    preserveQuery: true,
    note: "",
  };
}

export function createCatchAllRule(stage: BreakpointStage): BreakpointRule {
  return { id: crypto.randomUUID(), enabled: true, urlPattern: "*", methods: [], stage };
}

export function createEmptyDnsMappingRule(
  workspaceId: string = DEFAULT_WORKSPACE_ID,
): DnsMappingRule {
  return {
    id: crypto.randomUUID(),
    workspaceId,
    name: "",
    enabled: true,
    priority: DEFAULT_RULE_PRIORITY,
    hostPattern: "",
    targetIp: "",
    note: "",
  };
}

export function createEmptyScriptRule(
  language: ScriptRule["language"] = "typescript",
  workspaceId: string = DEFAULT_WORKSPACE_ID,
): ScriptRule {
  return {
    id: crypto.randomUUID(),
    workspaceId,
    name: "",
    enabled: true,
    priority: DEFAULT_RULE_PRIORITY,
    match: createEmptyRuleMatch(),
    note: "",
    language,
    sourceType: "inline",
    sourceCode:
      language === "typescript"
        ? 'export function onRequest(ctx) {\n  ctx.request.setHeader("x-script", "enabled");\n}\n'
        : 'export function onRequest(ctx) {\n  ctx.request.setHeader("x-script", "enabled");\n}\n',
    entrypoints: {
      onRequest: true,
      onResponse: false,
    },
  };
}

function isValidIpAddress(ip: string): boolean {
  // IPv4
  const ipv4 = /^(\d{1,3}\.){3}\d{1,3}$/;
  if (ipv4.test(ip)) {
    return ip.split(".").every((octet) => {
      const n = Number(octet);
      return n >= 0 && n <= 255;
    });
  }
  return isValidIpv6Address(ip);
}

/**
 * IPv6 validation (review low): the old regex allowed repeated empty hextets
 * (`"::::"`, `":1:2"`), accepting garbage that then failed at runtime when the
 * mapping was applied. Rules: exactly 8 groups when fully written, or 1–7
 * groups plus a single "::" compression (which may also lead or trail).
 */
function isValidIpv6Address(ip: string): boolean {
  const value = ip.toLowerCase();
  if (!/^[0-9a-f:.]+$/.test(value)) {
    return false;
  }
  if (!value.includes(":")) {
    return false;
  }
  const doubleColonCount = (value.match(/::/g) ?? []).length;
  if (doubleColonCount > 1) {
    return false;
  }
  const [left, right] = doubleColonCount === 1 ? value.split("::") : [value, undefined];
  const groups: string[] = [];
  for (const side of [left, right]) {
    if (side === undefined) {
      continue;
    }
    // "::" at the start/end yields an empty side — that side contributes no
    // groups. A single bare ":" (e.g. ":1:2") fails the group checks below.
    if (side === "") {
      continue;
    }
    if (side.startsWith(":") || side.endsWith(":")) {
      return false;
    }
    for (const group of side.split(":")) {
      if (!/^[0-9a-f]{1,4}$/.test(group)) {
        return false;
      }
      groups.push(group);
    }
  }
  if (doubleColonCount === 1) {
    // 0 groups is the bare "::" (unspecified address) — valid, if unusual.
    return groups.length <= 7;
  }
  return groups.length === 8;
}

function isValidHttpUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:";
  } catch {
    return false;
  }
}

export function getDnsMappingValidationErrors(
  rule: DnsMappingRule,
  t: TranslationFn,
): RuleFieldErrors {
  const errors: RuleFieldErrors = {};
  if (!rule.name.trim()) errors.name = t("rulesPage.validation.ruleNameRequired");
  if (!rule.hostPattern.trim())
    errors.hostPattern = t("rulesPage.validation.dnsHostPatternRequired");
  if (!rule.targetIp.trim()) {
    errors.targetIp = t("rulesPage.validation.dnsTargetIpRequired");
  } else if (!isValidIpAddress(rule.targetIp.trim())) {
    errors.targetIp = t("rulesPage.validation.dnsTargetIpInvalid");
  }
  return errors;
}

/* ── Validation helpers ───────────────────────────────────────────── */

export function getRewriteValidationErrors(rule: RewriteRule, t: TranslationFn): RuleFieldErrors {
  const errors: RuleFieldErrors = {};
  if (!rule.name.trim()) errors.name = t("rulesPage.validation.ruleNameRequired");
  if (!rule.match.urlPattern.trim())
    errors["match.urlPattern"] = t("rulesPage.validation.urlPatternRequired");
  if (rule.match.matchType === "regex" && rule.match.urlPattern.trim()) {
    try {
      new RegExp(rule.match.urlPattern.trim());
    } catch {
      errors["match.urlPattern"] = t("rulesPage.validation.regexPatternInvalid");
    }
  }

  if (rule.actions.length === 0) {
    errors.actions = t("rulesPage.rewrite.actionsRequired");
  }

  rule.actions.forEach((action, actionIndex) => {
    const key = (field: string) => `actions.${actionIndex}.payload.${field}`;
    if (action.rewriteType === "header") {
      if (!action.payload.headerName.trim())
        errors[key("headerName")] = t("rulesPage.validation.headerNameRequired");
      if (action.payload.operation === "set" && !(action.payload.value ?? "").trim())
        errors[key("value")] = t("rulesPage.validation.headerValueRequired");
    }
    if (action.rewriteType === "query") {
      if (!action.payload.paramName.trim())
        errors[key("paramName")] = t("rulesPage.validation.queryNameRequired");
      if (action.payload.operation === "set" && !(action.payload.value ?? "").trim())
        errors[key("value")] = t("rulesPage.validation.queryValueRequired");
    }
    if (action.rewriteType === "body") {
      const mode = action.payload.mode ?? "replace";
      if (mode === "replace" && !(action.payload.text ?? "").trim())
        errors[key("text")] = t("rulesPage.validation.bodyTextRequired");
      if (mode === "fields") {
        const fields = action.payload.fields ?? [];
        if (fields.length === 0) {
          errors[key("fields")] = t("rulesPage.validation.bodyFieldPathRequired");
        } else {
          fields.forEach((field, fieldIndex) => {
            if (!field.path.trim()) {
              errors[`${key("fields")}.${fieldIndex}.path`] = t(
                "rulesPage.validation.bodyFieldPathRequired",
              );
            }
          });
        }
        fields.forEach((field, fieldIndex) => {
          if (
            field.operation === "set" &&
            field.valueType !== "null" &&
            !(field.value ?? "").trim()
          ) {
            errors[`${key("fields")}.${fieldIndex}.value`] = t(
              "rulesPage.validation.bodyFieldValueRequired",
            );
          }
        });
      }
    }
    if (action.rewriteType === "redirect" && !action.payload.targetUrl.trim())
      errors[key("targetUrl")] = t("rulesPage.validation.redirectTargetRequired");
  });

  return errors;
}

export function getBreakpointValidationErrors(
  rule: BreakpointRule,
  t: TranslationFn,
): RuleFieldErrors {
  const errors: RuleFieldErrors = {};
  if (!rule.urlPattern.trim()) errors.urlPattern = t("rulesPage.validation.urlPatternRequired");
  if (rule.matchType === "regex" && rule.urlPattern.trim()) {
    try {
      new RegExp(rule.urlPattern.trim());
    } catch {
      errors.urlPattern = t("rulesPage.validation.regexPatternInvalid");
    }
  }
  return errors;
}

export function getMapValidationErrors(rule: MapRule, t: TranslationFn): RuleFieldErrors {
  const errors: RuleFieldErrors = {};
  if (!rule.name.trim()) errors.name = t("rulesPage.validation.ruleNameRequired");
  if (!rule.sourcePattern.trim())
    errors.sourcePattern = t("rulesPage.validation.mapSourceRequired");
  if (!rule.targetValue.trim()) {
    errors.targetValue =
      rule.mode === "local"
        ? t("rulesPage.validation.localTargetRequired")
        : t("rulesPage.validation.remoteTargetRequired");
  } else if (rule.mode === "remote" && !isValidHttpUrl(rule.targetValue.trim())) {
    errors.targetValue = t("rulesPage.validation.remoteTargetInvalid");
  }
  return errors;
}

export function getScriptValidationErrors(rule: ScriptRule, t: TranslationFn): RuleFieldErrors {
  const errors: RuleFieldErrors = {};
  if (!rule.name.trim()) errors.name = t("rulesPage.validation.ruleNameRequired");
  if (!rule.match.urlPattern.trim())
    errors["match.urlPattern"] = t("rulesPage.validation.urlPatternRequired");
  if (!rule.sourceCode.trim()) errors.sourceCode = t("rulesPage.validation.scriptSourceRequired");
  return errors;
}

/**
 * Field-level validation result shared by the rule editors. Each validator
 * returns a map from a stable field key (e.g. `name`, `sourcePattern`,
 * `match.urlPattern`, `payload.fields.2.value`) to a localized message; this
 * helper adapts that map to MUI TextField props.
 */
export type RuleFieldErrors = Record<string, string>;

export function ruleFieldProps(
  errors: RuleFieldErrors,
  attempted: boolean,
  key: string,
): { error: boolean; helperText?: string } {
  const message = attempted ? errors[key] : undefined;
  return message ? { error: true, helperText: message } : { error: false };
}

export function hasRuleFieldErrors(errors: RuleFieldErrors): boolean {
  return Object.values(errors).some(Boolean);
}

/* ── Label / format helpers ───────────────────────────────────────── */

export function getRewriteTypeLabel(rewriteType: RewriteRuleType, t: TranslationFn) {
  switch (rewriteType) {
    case "header":
      return t("rulesPage.rewrite.types.header");
    case "query":
      return t("rulesPage.rewrite.types.query");
    case "body":
      return t("rulesPage.rewrite.types.body");
    case "redirect":
      return t("rulesPage.rewrite.types.redirect");
  }
}

export function formatRuleMatch(match: RuleMatch): string {
  const methods = match.methods.length === 0 ? "ALL" : match.methods.join(", ");
  return `${methods} • ${match.urlPattern || "*"}`;
}

export function wildcardMatch(pattern: string, candidate: string, matchType?: string): boolean {
  const normalized = pattern.trim();
  const mt = matchType || "contains";

  switch (mt) {
    case "exact":
      return candidate === normalized;
    case "regex": {
      try {
        return new RegExp(normalized).test(candidate);
      } catch {
        return false;
      }
    }
    case "wildcard": {
      if (!normalized || normalized === "*") return true;
      const parts = normalized.split("*").filter(Boolean);
      let cursor = 0;
      for (const [index, part] of parts.entries()) {
        const found = candidate.slice(cursor).indexOf(part);
        if (found < 0) return false;
        const absolute = cursor + found;
        if (index === 0 && !normalized.startsWith("*") && absolute !== 0) return false;
        cursor = absolute + part.length;
      }
      return normalized.endsWith("*") || candidate.endsWith(parts.at(-1) ?? "");
    }
    default: {
      if (!normalized || normalized === "*") return true;
      return candidate.includes(normalized);
    }
  }
}
