import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("./runtime", () => ({
  isTauriRuntime: vi.fn(),
  reportCommandFailure: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime } from "./runtime";
import { getRecentAgentControlActions } from "./agent-control";

const validAction = {
  eventId: "event-1",
  timestamp: "2026-12-17T04:00:00Z",
  method: "startCapture",
  actionSummary: "Start capture",
  ok: true,
  errorCode: null,
  durationMs: 12,
};

describe("getRecentAgentControlActions runtime parsing", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
    window.__AIPROXY_DEV_LOGS__ = [];
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("parses valid actions in the replay buffer", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([validAction]);
    await expect(getRecentAgentControlActions()).resolves.toEqual([validAction]);
  });

  it("skips malformed entries with a warning and keeps the valid ones", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([
      validAction,
      { ...validAction, eventId: "event-2", ok: "yes" },
      { ...validAction, eventId: "event-3", timestamp: "" },
    ]);

    await expect(getRecentAgentControlActions()).resolves.toEqual([validAction]);
    expect(window.__AIPROXY_DEV_LOGS__).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          component: "commands",
          event: "recent_agent_control_action_parse_failed",
          context: { index: 1 },
        }),
        expect.objectContaining({
          component: "commands",
          event: "recent_agent_control_action_parse_failed",
          context: { index: 2 },
        }),
      ]),
    );
  });

  it("returns an empty list and logs when the replay payload is not an array", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ events: [validAction] });
    await expect(getRecentAgentControlActions()).resolves.toEqual([]);
    expect(window.__AIPROXY_DEV_LOGS__).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          component: "commands",
          event: "recent_agent_control_actions_not_an_array",
        }),
      ]),
    );
  });
});
