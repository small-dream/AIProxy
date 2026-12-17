import { describe, expect, it } from "vitest";

import automationApplyResultFixture from "./contract-fixtures/automation-apply-result.json";
import automationChangeViewFixture from "./contract-fixtures/automation-change-view.json";
import automationChangedEventFixture from "./contract-fixtures/automation-changed-event.json";
import clearAgentAutomationResultFixture from "./contract-fixtures/clear-agent-automation-result.json";
import {
  isAutomationApplyResult,
  isAutomationChangeView,
  isClearAgentAutomationResult,
  parseAutomationApplyResult,
  parseAutomationChangeView,
  parseAutomationChangeViews,
  parseAutomationChangedEvent,
  parseClearAgentAutomationResult,
} from "./index";

function mutableClone<T>(value: T): Record<string, unknown> {
  return structuredClone(value) as unknown as Record<string, unknown>;
}

function thrown(run: () => unknown): { code?: string; message?: string; details?: unknown } {
  try {
    run();
  } catch (error) {
    return error as { code?: string; message?: string; details?: unknown };
  }
  throw new Error("expected the parser to throw");
}

describe("AutomationChangeView runtime guard", () => {
  it("accepts the Rust-serialized change view", () => {
    expect(isAutomationChangeView(automationChangeViewFixture)).toBe(true);
    expect(parseAutomationChangeView(automationChangeViewFixture)).toEqual(
      automationChangeViewFixture,
    );
  });

  it("accepts nullable optional fields and absent experiment", () => {
    const candidate: Record<string, unknown> = {
      ...mutableClone(automationChangeViewFixture),
      workspaceId: null,
      runtimeGeneration: null,
      activatedAt: null,
      expiresAt: null,
      experiment: null,
      verifications: [],
    };
    expect(isAutomationChangeView(candidate)).toBe(true);
    delete candidate.workspaceId;
    delete candidate.runtimeGeneration;
    delete candidate.activatedAt;
    delete candidate.expiresAt;
    delete candidate.experiment;
    expect(isAutomationChangeView(candidate)).toBe(true);
  });

  it.each([
    [
      "missing rollbackScopeHash",
      (value: Record<string, unknown>) => {
        delete value.rollbackScopeHash;
      },
    ],
    [
      "legacy snake_case change id",
      (value: Record<string, unknown>) => {
        value.change_id = value.changeId;
        delete value.changeId;
      },
    ],
    [
      "invalid scope",
      (value: Record<string, unknown>) => {
        value.scope = "account";
      },
    ],
    [
      "invalid lifecycle",
      (value: Record<string, unknown>) => {
        value.lifecycle = "forever";
      },
    ],
    [
      "negative runtimeGeneration",
      (value: Record<string, unknown>) => {
        value.runtimeGeneration = -1;
      },
    ],
    [
      "items is not an array",
      (value: Record<string, unknown>) => {
        value.items = {};
      },
    ],
    [
      "invalid item resource kind",
      (value: Record<string, unknown>) => {
        (value.items as Array<Record<string, unknown>>)[0]!.resourceKind = "unknown";
      },
    ],
    [
      "invalid item operation",
      (value: Record<string, unknown>) => {
        (value.items as Array<Record<string, unknown>>)[0]!.operation = "upsert";
      },
    ],
    [
      "invalid item version",
      (value: Record<string, unknown>) => {
        (value.items as Array<Record<string, unknown>>)[0]!.versionBefore = 1;
      },
    ],
    [
      "corrupt experiment baseline JSON (Rust Value::Null)",
      (value: Record<string, unknown>) => {
        (value.experiment as Record<string, unknown>).baselineSessionIds = null;
      },
    ],
    [
      "corrupt verification result requests",
      (value: Record<string, unknown>) => {
        const verifications = value.verifications as Array<{
          result: Record<string, unknown>;
        }>;
        verifications[0]!.result.requests = null;
      },
    ],
    [
      "corrupt verification assertions",
      (value: Record<string, unknown>) => {
        (value.verifications as Array<Record<string, unknown>>)[0]!.assertions = null;
      },
    ],
    [
      "corrupt verification result status",
      (value: Record<string, unknown>) => {
        const verifications = value.verifications as Array<{
          result: Record<string, unknown>;
        }>;
        verifications[0]!.result.status = "done";
      },
    ],
    [
      "corrupt verification request ref",
      (value: Record<string, unknown>) => {
        const verifications = value.verifications as Array<{
          request: Array<Record<string, unknown>>;
        }>;
        delete verifications[0]!.request[0]!.ref;
      },
    ],
    [
      "invalid conflict candidate priority",
      (value: Record<string, unknown>) => {
        const verifications = value.verifications as Array<{
          result: {
            requests: Array<{ conflict: { candidates: Array<Record<string, unknown>> } }>;
          };
        }>;
        verifications[1]!.result.requests[0]!.conflict.candidates[0]!.priority = "high";
      },
    ],
    [
      "missing verifications array",
      (value: Record<string, unknown>) => {
        delete value.verifications;
      },
    ],
  ])("rejects %s with a structured error", (_label, mutate) => {
    const candidate = mutableClone(automationChangeViewFixture);
    mutate(candidate);
    expect(isAutomationChangeView(candidate)).toBe(false);
    const error = thrown(() => parseAutomationChangeView(candidate));
    expect(error.code).toBe("INVALID_AUTOMATION_CHANGE_VIEW");
    expect(typeof (error.details as { issue?: unknown }).issue).toBe("string");
  });

  it("rejects a malformed list and reports the failing index", () => {
    expect(thrown(() => parseAutomationChangeViews({})).code).toBe(
      "INVALID_AUTOMATION_CHANGE_VIEWS",
    );
    const second = mutableClone(automationChangeViewFixture);
    delete second.rollbackScopeHash;
    const error = thrown(() => parseAutomationChangeViews([automationChangeViewFixture, second]));
    expect(error.code).toBe("INVALID_AUTOMATION_CHANGE_VIEWS");
    expect(error.message).toContain("index 1");
    expect((error.details as { index?: number }).index).toBe(1);
  });
});

describe("Automation result parsers", () => {
  it("validates apply results", () => {
    expect(isAutomationApplyResult(automationApplyResultFixture)).toBe(true);
    expect(parseAutomationApplyResult(automationApplyResultFixture)).toEqual(
      automationApplyResultFixture,
    );
    for (const candidate of [
      { ...automationApplyResultFixture, resourceIdsByRef: null },
      { ...automationApplyResultFixture, resourceIdsByRef: { ref: 7 } },
      { ...automationApplyResultFixture, runtimeGeneration: "8" },
      { ...automationApplyResultFixture, expiresAt: 42 },
      { ...automationApplyResultFixture, idempotent: "no" },
    ]) {
      expect(isAutomationApplyResult(candidate)).toBe(false);
      expect(thrown(() => parseAutomationApplyResult(candidate)).code).toBe(
        "INVALID_AUTOMATION_APPLY_RESULT",
      );
    }
  });

  it("validates clear results", () => {
    expect(isClearAgentAutomationResult(clearAgentAutomationResultFixture)).toBe(true);
    expect(parseClearAgentAutomationResult(clearAgentAutomationResultFixture)).toEqual(
      clearAgentAutomationResultFixture,
    );
    for (const candidate of [
      { ...clearAgentAutomationResultFixture, clearedChangeIds: "chg-2" },
      { ...clearAgentAutomationResultFixture, clearedChangeIds: [1] },
      { ...clearAgentAutomationResultFixture, clearedResourceCount: -1 },
      { ...clearAgentAutomationResultFixture, runtimeGeneration: 1.5 },
      null,
    ]) {
      expect(isClearAgentAutomationResult(candidate)).toBe(false);
      expect(thrown(() => parseClearAgentAutomationResult(candidate)).code).toBe(
        "INVALID_CLEAR_AGENT_AUTOMATION_RESULT",
      );
    }
  });
});

describe("AutomationChangedEvent parser", () => {
  it("accepts the Rust-serialized event and null optionals", () => {
    expect(parseAutomationChangedEvent(automationChangedEventFixture)).toEqual(
      automationChangedEventFixture,
    );
    const nullable = {
      ...mutableClone(automationChangedEventFixture),
      changeId: null,
      scope: null,
      workspaceId: null,
      lifecycle: null,
      status: null,
      experimentId: null,
      cleanupState: null,
      affectedResources: undefined,
    };
    const parsed = parseAutomationChangedEvent(nullable);
    expect(parsed).not.toBeNull();
    expect(parsed?.changeId).toBeUndefined();
    expect(parsed?.scope).toBeUndefined();
    expect(parsed?.lifecycle).toBeUndefined();
    expect(parsed?.affectedResources).toBeUndefined();
  });

  it.each([
    ["non-object", null],
    ["missing changeIds", { ...automationChangedEventFixture, changeIds: undefined }],
    [
      "old snake_case changeIds",
      { ...automationChangedEventFixture, changeIds: undefined, change_ids: ["chg-2"] },
    ],
    ["invalid scope", { ...automationChangedEventFixture, scope: "account" }],
    ["invalid lifecycle", { ...automationChangedEventFixture, lifecycle: "forever" }],
    ["negative runtimeGeneration", { ...automationChangedEventFixture, runtimeGeneration: -1 }],
    ["fractional runtimeGeneration", { ...automationChangedEventFixture, runtimeGeneration: 1.5 }],
    ["empty timestamp", { ...automationChangedEventFixture, timestamp: "" }],
    ["missing reason", { ...automationChangedEventFixture, reason: undefined }],
    [
      "bad affected resource kind",
      {
        ...automationChangedEventFixture,
        affectedResources: [{ kind: "compile", id: "r1", operation: "create" }],
      },
    ],
    [
      "affectedResources not an array",
      { ...automationChangedEventFixture, affectedResources: "rewrite" },
    ],
  ])("skips %s payloads (returns null)", (_label, candidate) => {
    expect(parseAutomationChangedEvent(candidate)).toBeNull();
  });
});
