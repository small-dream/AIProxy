import { describe, expect, it } from "vitest";

import upstreamProxyProbeResultFixture from "./contract-fixtures/upstream-proxy-probe-result.json";
import workspaceLegacyFixture from "./contract-fixtures/workspace-legacy.json";
import workspaceFixture from "./contract-fixtures/workspace.json";
import {
  isUpstreamProxySettings,
  isWorkspace,
  parseUpstreamProxyProbeResult,
  parseWorkspace,
  parseWorkspaces,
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

describe("isWorkspace optional fields (O-7)", () => {
  it("accepts the current Rust payload and a legacy payload without optional fields", () => {
    expect(isWorkspace(workspaceFixture)).toBe(true);
    expect(isWorkspace(workspaceLegacyFixture)).toBe(true);
    expect(parseWorkspace(workspaceFixture)).toEqual(workspaceFixture);
    expect(parseWorkspace(workspaceLegacyFixture)).toEqual(workspaceLegacyFixture);
  });

  it("accepts each optional field when present with a valid value", () => {
    const upstreamProxy = {
      enabled: true,
      protocol: "http",
      host: "127.0.0.1",
      port: 7890,
      username: null,
      password: null,
      bypass: [],
    };
    const sslProxying = {
      includeEnabled: false,
      excludeEnabled: true,
      include: [],
      exclude: [{ pattern: "*.tiktokv.com", enabled: true }],
    };
    for (const overrides of [
      { http2Enabled: false },
      { verifyUpstreamTls: true },
      { tlsVerifyHosts: ["pinned.example.com"] },
      { sslBlindHosts: [] },
      { upstreamProxy },
      { sslProxying },
      { http2Enabled: true, verifyUpstreamTls: false, tlsVerifyHosts: [], sslBlindHosts: [] },
    ]) {
      expect(isWorkspace({ ...workspaceLegacyFixture, ...overrides })).toBe(true);
    }
  });

  it.each([
    ["http2Enabled string", { http2Enabled: "true" }],
    ["http2Enabled null", { http2Enabled: null }],
    ["verifyUpstreamTls number", { verifyUpstreamTls: 1 }],
    ["verifyUpstreamTls null", { verifyUpstreamTls: null }],
    ["tlsVerifyHosts string", { tlsVerifyHosts: "pinned.example.com" }],
    ["tlsVerifyHosts mixed array", { tlsVerifyHosts: ["ok", 7] }],
    ["tlsVerifyHosts null", { tlsVerifyHosts: null }],
    ["sslBlindHosts object", { sslBlindHosts: {} }],
    ["upstreamProxy null", { upstreamProxy: null }],
    [
      "upstreamProxy bad protocol",
      { upstreamProxy: { ...workspaceFixture.upstreamProxy, protocol: "socks4" } },
    ],
    [
      "upstreamProxy bad port",
      { upstreamProxy: { ...workspaceFixture.upstreamProxy, port: "7891" } },
    ],
    [
      "upstreamProxy bad credentials",
      { upstreamProxy: { ...workspaceFixture.upstreamProxy, username: 7 } },
    ],
    [
      "upstreamProxy missing bypass",
      { upstreamProxy: { ...workspaceFixture.upstreamProxy, bypass: undefined } },
    ],
    ["sslProxying null", { sslProxying: null }],
    [
      "sslProxying malformed entry",
      { sslProxying: { ...workspaceFixture.sslProxying, include: [{ pattern: "x" }] } },
    ],
    [
      "sslProxying missing switch",
      { sslProxying: { includeEnabled: true, include: [], exclude: [] } },
    ],
  ])("rejects invalid optional field: %s", (_label, overrides) => {
    expect(isWorkspace({ ...workspaceLegacyFixture, ...overrides })).toBe(false);
  });

  it("rejects invalid base fields and legacy snake_case fields", () => {
    for (const overrides of [
      { proxyPort: 0 },
      { proxyPort: 65536 },
      { proxyPort: 8888.5 },
      { proxyPort: "8888" },
      { name: 42 },
      { sslEnabled: "yes" },
      { systemProxyEnabled: null },
      { storagePath: null },
    ]) {
      expect(isWorkspace({ ...workspaceLegacyFixture, ...overrides })).toBe(false);
    }

    const legacySnake = mutableClone(workspaceLegacyFixture);
    legacySnake.proxy_port = legacySnake.proxyPort;
    delete legacySnake.proxyPort;
    expect(isWorkspace(legacySnake)).toBe(false);
  });

  it("returns structured errors from parseWorkspace/parseWorkspaces", () => {
    const invalid = { ...workspaceLegacyFixture, http2Enabled: "yes" };
    const single = thrown(() => parseWorkspace(invalid));
    expect(single.code).toBe("INVALID_WORKSPACE");
    expect(single.message).toContain("http2Enabled");
    expect((single.details as { issue?: string }).issue).toContain("http2Enabled");

    expect(thrown(() => parseWorkspaces({})).code).toBe("INVALID_WORKSPACES");
    const list = thrown(() =>
      parseWorkspaces([workspaceLegacyFixture, { ...workspaceLegacyFixture, tlsVerifyHosts: "x" }]),
    );
    expect(list.code).toBe("INVALID_WORKSPACES");
    expect(list.message).toContain("index 1");
    expect((list.details as { index?: number }).index).toBe(1);
  });
});

describe("isUpstreamProxySettings optional credentials", () => {
  const base = {
    enabled: true,
    protocol: "http",
    host: "127.0.0.1",
    port: 7890,
    bypass: [],
  };

  it("accepts omitted, null and string credentials", () => {
    expect(isUpstreamProxySettings(base)).toBe(true);
    expect(isUpstreamProxySettings({ ...base, username: null, password: null })).toBe(true);
    expect(isUpstreamProxySettings({ ...base, username: "alice", password: "s3cret" })).toBe(true);
  });

  it("rejects non-string credentials, out-of-range ports and malformed fields", () => {
    for (const candidate of [
      { ...base, username: 7 },
      { ...base, password: false },
      { ...base, port: 0 },
      { ...base, port: 65536 },
      { ...base, port: 7890.5 },
      { ...base, enabled: "yes" },
      { ...base, host: null },
      { ...base, bypass: [1] },
      null,
    ]) {
      expect(isUpstreamProxySettings(candidate)).toBe(false);
    }
  });
});

describe("parseUpstreamProxyProbeResult optional error (O-7)", () => {
  it("accepts the Rust payload and all legal error states", () => {
    expect(parseUpstreamProxyProbeResult(upstreamProxyProbeResultFixture)).toEqual(
      upstreamProxyProbeResultFixture,
    );
    const withoutError = parseUpstreamProxyProbeResult({
      success: true,
      elapsedMs: 12,
      probeTarget: "www.apple.com:443",
    });
    expect(withoutError.error).toBeUndefined();
    const nullError = parseUpstreamProxyProbeResult({
      success: true,
      elapsedMs: 12,
      probeTarget: "www.apple.com:443",
      error: null,
    });
    expect(nullError.error).toBeUndefined();
    const emptyError = parseUpstreamProxyProbeResult({
      success: false,
      elapsedMs: 0,
      probeTarget: "www.apple.com:443",
      error: "",
    });
    expect(emptyError.error).toBe("");
  });

  it.each([
    ["error number", { ...upstreamProxyProbeResultFixture, error: 42 }],
    ["error boolean", { ...upstreamProxyProbeResultFixture, error: false }],
    ["error object", { ...upstreamProxyProbeResultFixture, error: { message: "nope" } }],
    ["error array", { ...upstreamProxyProbeResultFixture, error: ["nope"] }],
    ["elapsedMs string", { ...upstreamProxyProbeResultFixture, elapsedMs: "37" }],
    ["elapsedMs negative", { ...upstreamProxyProbeResultFixture, elapsedMs: -1 }],
    ["elapsedMs NaN", { ...upstreamProxyProbeResultFixture, elapsedMs: Number.NaN }],
    ["elapsedMs Infinity", { ...upstreamProxyProbeResultFixture, elapsedMs: Infinity }],
    ["success string", { ...upstreamProxyProbeResultFixture, success: "false" }],
    ["probeTarget number", { ...upstreamProxyProbeResultFixture, probeTarget: 443 }],
    ["missing probeTarget", { success: true, elapsedMs: 12, error: null }],
    ["non-object", "failure"],
  ])("rejects %s with a structured error", (_label, candidate) => {
    const error = thrown(() => parseUpstreamProxyProbeResult(candidate));
    expect(error.code).toBe("INVALID_UPSTREAM_PROXY_PROBE_RESULT");
    expect(typeof (error.details as { issue?: unknown }).issue).toBe("string");
  });
});
