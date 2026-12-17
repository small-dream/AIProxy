import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import upstreamProxyProbeResultFixture from "../../../../../packages/shared-types/src/contract-fixtures/upstream-proxy-probe-result.json";
import workspaceFixture from "../../../../../packages/shared-types/src/contract-fixtures/workspace.json";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("./runtime", () => ({
  isTauriRuntime: vi.fn(),
  reportCommandFailure: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime, reportCommandFailure } from "./runtime";
import { listWorkspaces, testUpstreamProxy } from "./workspaces";

describe("workspace commands runtime parsing", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("parses workspace lists and rejects malformed optional fields", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([workspaceFixture]);
    await expect(listWorkspaces()).resolves.toEqual([workspaceFixture]);
    expect(invoke).toHaveBeenLastCalledWith("list_workspaces");

    vi.mocked(invoke).mockResolvedValueOnce([
      { ...workspaceFixture, tlsVerifyHosts: "pinned.example.com" },
    ]);
    await expect(listWorkspaces()).rejects.toMatchObject({ code: "INVALID_WORKSPACES" });
    expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe("list_workspaces");
  });

  it("parses upstream proxy probes and rejects a malformed optional error", async () => {
    const input = {
      settings: {
        enabled: true,
        protocol: "socks5" as const,
        host: "127.0.0.1",
        port: 7891,
        username: "alice",
        password: "s3cret",
        bypass: [],
      },
      probeHost: "www.apple.com",
      probePort: 443,
    };
    vi.mocked(invoke).mockResolvedValueOnce(upstreamProxyProbeResultFixture);
    await expect(testUpstreamProxy(input)).resolves.toEqual(upstreamProxyProbeResultFixture);
    expect(invoke).toHaveBeenLastCalledWith("test_upstream_proxy", { input });

    vi.mocked(invoke).mockResolvedValueOnce({
      ...upstreamProxyProbeResultFixture,
      error: 42,
    });
    await expect(testUpstreamProxy(input)).rejects.toMatchObject({
      code: "INVALID_UPSTREAM_PROXY_PROBE_RESULT",
    });
    expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe("test_upstream_proxy");
  });
});
