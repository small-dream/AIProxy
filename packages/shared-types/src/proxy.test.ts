import { describe, expect, it } from "vitest";

import proxyStatusFixture from "./contract-fixtures/proxy-status.json";
import { createDefaultProxyStatus, isProxyStatus, parseLocalIps, parseProxyStatus } from "./index";

function thrown(run: () => unknown): { code?: string; message?: string; details?: unknown } {
  try {
    run();
  } catch (error) {
    return error as { code?: string; message?: string; details?: unknown };
  }
  throw new Error("expected the parser to throw");
}

describe("isProxyStatus http2Enabled guard (O-7)", () => {
  it("accepts the Rust payload and a legacy payload without http2Enabled", () => {
    expect(isProxyStatus(proxyStatusFixture)).toBe(true);
    const legacy = { ...createDefaultProxyStatus() };
    expect(isProxyStatus(legacy)).toBe(true);
    expect(isProxyStatus({ ...proxyStatusFixture, http2Enabled: false })).toBe(true);
  });

  it("accepts null for the optional field (existing Tauri-layer behavior)", () => {
    expect(isProxyStatus({ ...proxyStatusFixture, http2Enabled: null })).toBe(true);
    const parsed = parseProxyStatus({ ...proxyStatusFixture, http2Enabled: null });
    expect(parsed.http2Enabled).toBeUndefined();
  });

  it.each([
    ["string", "true"],
    ["number", 1],
    ["object", {}],
    ["array", []],
  ])("rejects http2Enabled %s", (_label, http2Enabled) => {
    expect(isProxyStatus({ ...proxyStatusFixture, http2Enabled })).toBe(false);
    expect(thrown(() => parseProxyStatus({ ...proxyStatusFixture, http2Enabled })).code).toBe(
      "INVALID_PROXY_STATUS",
    );
  });

  it("validates the other base fields and reports the failing field", () => {
    for (const overrides of [
      { running: "yes" },
      { port: 0 },
      { port: 65536 },
      { port: 8888.5 },
      { sslEnabled: null },
      { systemProxyEnabled: 0 },
      { activeWorkspaceId: 42 },
      { startedAt: 1700000000 },
      { systemProxyRecoveryWarning: { message: "stale" } },
      { launchSource: "system" },
    ]) {
      expect(isProxyStatus({ ...proxyStatusFixture, ...overrides })).toBe(false);
    }
    expect(isProxyStatus(null)).toBe(false);
    expect(isProxyStatus([])).toBe(false);
    expect(thrown(() => parseProxyStatus({ ...proxyStatusFixture, port: 0 })).code).toBe(
      "INVALID_PROXY_STATUS",
    );
  });

  it("normalizes optional values and preserves http2Enabled", () => {
    const parsed = parseProxyStatus({
      activeWorkspaceId: null,
      port: 8888,
      running: false,
      sslEnabled: true,
      systemProxyEnabled: false,
      http2Enabled: false,
      startedAt: null,
      systemProxyRecoveryWarning: null,
      launchSource: "agent",
    });
    expect(parsed).toEqual({
      port: 8888,
      running: false,
      sslEnabled: true,
      systemProxyEnabled: false,
      http2Enabled: false,
      launchSource: "agent",
    });
  });
});

describe("parseLocalIps", () => {
  it("accepts an array of strings", () => {
    expect(parseLocalIps(["192.168.1.10", "::1"])).toEqual(["192.168.1.10", "::1"]);
    expect(parseLocalIps([])).toEqual([]);
  });

  it("rejects non-arrays and non-string entries with a structured error", () => {
    for (const candidate of ["192.168.1.10", ["192.168.1.10", 7], null, { ips: [] }]) {
      const error = thrown(() => parseLocalIps(candidate));
      expect(error.code).toBe("INVALID_LOCAL_IPS");
    }
  });
});
