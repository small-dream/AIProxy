import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import proxyStatusFixture from "../../../../../packages/shared-types/src/contract-fixtures/proxy-status.json";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("./runtime", () => ({
  isTauriRuntime: vi.fn(),
  reportCommandFailure: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime, reportCommandFailure } from "./runtime";
import { getBootstrapStatus, getLocalIp } from "./proxy";

describe("proxy commands runtime parsing", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("parses BootstrapStatus including http2Enabled", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(proxyStatusFixture);
    await expect(getBootstrapStatus()).resolves.toMatchObject({
      running: true,
      port: 8888,
      http2Enabled: true,
      launchSource: "user",
    });
    expect(invoke).toHaveBeenLastCalledWith("get_bootstrap_status");
  });

  it("rejects a malformed BootstrapStatus with a structured error", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ ...proxyStatusFixture, http2Enabled: "yes" });
    await expect(getBootstrapStatus()).rejects.toMatchObject({ code: "INVALID_PROXY_STATUS" });
    expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe("get_bootstrap_status");
  });

  it("parses get_local_ip and rejects malformed lists", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(["192.168.1.10", "::1"]);
    await expect(getLocalIp()).resolves.toEqual(["192.168.1.10", "::1"]);
    expect(invoke).toHaveBeenLastCalledWith("get_local_ip");

    vi.mocked(invoke).mockResolvedValueOnce([192, "192.168.1.10"]);
    await expect(getLocalIp()).rejects.toMatchObject({ code: "INVALID_LOCAL_IPS" });
    expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe("get_local_ip");
  });
});
