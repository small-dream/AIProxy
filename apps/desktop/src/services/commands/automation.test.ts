import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RollbackAutomationChangeInput } from "@aiproxy/shared-types";

import automationApplyResultFixture from "../../../../../packages/shared-types/src/contract-fixtures/automation-apply-result.json";
import automationChangeViewFixture from "../../../../../packages/shared-types/src/contract-fixtures/automation-change-view.json";
import clearAgentAutomationResultFixture from "../../../../../packages/shared-types/src/contract-fixtures/clear-agent-automation-result.json";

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
  clearAgentAutomation,
  getAutomationChange,
  listAutomationChanges,
  promoteAutomationChange,
  rollbackAutomationChange,
} from "./automation";

describe("automation commands runtime parsing", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("parses list/get/promote change views", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([automationChangeViewFixture]);
    await expect(listAutomationChanges(10)).resolves.toEqual([automationChangeViewFixture]);
    expect(invoke).toHaveBeenLastCalledWith("list_automation_changes", { limit: 10 });

    vi.mocked(invoke).mockResolvedValueOnce(automationChangeViewFixture);
    await expect(getAutomationChange("chg-1d9a77")).resolves.toEqual(automationChangeViewFixture);
    expect(invoke).toHaveBeenLastCalledWith("get_automation_change", {
      changeId: "chg-1d9a77",
    });

    vi.mocked(invoke).mockResolvedValueOnce(automationChangeViewFixture);
    await expect(promoteAutomationChange("chg-1d9a77")).resolves.toEqual(
      automationChangeViewFixture,
    );
    expect(invoke).toHaveBeenLastCalledWith("promote_automation_change", {
      changeId: "chg-1d9a77",
    });
  });

  it("parses rollback and clear results", async () => {
    const input = {
      changeId: automationApplyResultFixture.changeId,
      expectedScopeHash: "sha256:2222",
    } as RollbackAutomationChangeInput;
    vi.mocked(invoke).mockResolvedValueOnce(automationApplyResultFixture);
    await expect(rollbackAutomationChange(input)).resolves.toEqual(automationApplyResultFixture);
    expect(invoke).toHaveBeenLastCalledWith("rollback_automation_change", { input });

    vi.mocked(invoke).mockResolvedValueOnce(clearAgentAutomationResultFixture);
    await expect(
      clearAgentAutomation({
        scope: "workspace",
        workspaceId: "default",
        lifecycle: "ephemeral",
      }),
    ).resolves.toEqual(clearAgentAutomationResultFixture);
    expect(invoke).toHaveBeenLastCalledWith("clear_agent_automation", {
      scope: "workspace",
      workspaceId: "default",
      lifecycle: "ephemeral",
    });
  });

  it.each([
    [
      "listAutomationChanges",
      () => listAutomationChanges(),
      "list_automation_changes",
      "INVALID_AUTOMATION_CHANGE_VIEWS",
    ],
    [
      "getAutomationChange",
      () => getAutomationChange("chg-1"),
      "get_automation_change",
      "INVALID_AUTOMATION_CHANGE_VIEW",
    ],
    [
      "rollbackAutomationChange",
      () =>
        rollbackAutomationChange({
          changeId: "chg-1",
          expectedScopeHash: "sha256:2222",
        } as RollbackAutomationChangeInput),
      "rollback_automation_change",
      "INVALID_AUTOMATION_APPLY_RESULT",
    ],
    [
      "promoteAutomationChange",
      () => promoteAutomationChange("chg-1"),
      "promote_automation_change",
      "INVALID_AUTOMATION_CHANGE_VIEW",
    ],
    [
      "clearAgentAutomation",
      () => clearAgentAutomation({ scope: "workspace", lifecycle: "all" }),
      "clear_agent_automation",
      "INVALID_CLEAR_AGENT_AUTOMATION_RESULT",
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
