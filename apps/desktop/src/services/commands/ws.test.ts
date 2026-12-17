import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import wsMessageFixture from "../../../../../packages/shared-types/src/contract-fixtures/ws-message.json";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("./runtime", () => ({
  isTauriRuntime: vi.fn(),
  reportCommandFailure: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime, reportCommandFailure } from "./runtime";
import { getWsConnectionStatus, listWsMessages } from "./ws";

describe("ws commands runtime parsing", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
    window.__AIPROXY_DEV_LOGS__ = [];
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("parses WS messages and rejects invalid message payloads", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([wsMessageFixture]);
    await expect(listWsMessages("session-1")).resolves.toEqual([wsMessageFixture]);

    vi.mocked(invoke).mockResolvedValueOnce([{ ...wsMessageFixture, opcode: "reserved" }]);
    await expect(listWsMessages("session-1")).rejects.toMatchObject({
      code: "INVALID_WS_MESSAGES",
    });
    expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe("list_ws_messages");
  });

  it("parses the connection status and falls back to closed with a warning on bad data", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ status: "active" });
    await expect(getWsConnectionStatus("session-1")).resolves.toBe("active");
    vi.mocked(invoke).mockResolvedValueOnce({ status: "closed" });
    await expect(getWsConnectionStatus("session-1")).resolves.toBe("closed");

    vi.mocked(invoke).mockResolvedValueOnce({ status: "open" });
    await expect(getWsConnectionStatus("session-1")).resolves.toBe("closed");
    expect(window.__AIPROXY_DEV_LOGS__).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          component: "ui.commands",
          event: "get_ws_connection_status_treated_as_closed",
        }),
      ]),
    );

    vi.mocked(invoke).mockRejectedValueOnce(new Error("backend unavailable"));
    await expect(getWsConnectionStatus("session-1")).resolves.toBe("closed");
    expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe("get_ws_connection_status");
  });
});
