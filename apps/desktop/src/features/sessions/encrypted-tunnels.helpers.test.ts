import { describe, expect, it } from "vitest";
import type { EncryptedTunnelSummary, SslProxyingSettings } from "@aiproxy/shared-types";

import {
  buildEncryptedTunnelGroups,
  mergeEncryptedTunnel,
  planAddHostToInclude,
} from "./encrypted-tunnels.helpers";

function buildTunnel(overrides: Partial<EncryptedTunnelSummary> = {}): EncryptedTunnelSummary {
  return {
    id: "tunnel-1",
    workspaceId: "default",
    host: "graph.facebook.com",
    port: 443,
    reason: "includeMiss",
    status: "active",
    startedAt: "2026-12-14T05:59:38.000Z",
    lastActivityAt: "2026-12-14T05:59:40.000Z",
    sentBytes: 0,
    receivedBytes: 0,
    ...overrides,
  };
}

function buildSettings(overrides: Partial<SslProxyingSettings> = {}): SslProxyingSettings {
  return {
    includeEnabled: true,
    excludeEnabled: true,
    include: [],
    exclude: [],
    ...overrides,
  };
}

describe("mergeEncryptedTunnel", () => {
  it("ignores an older snapshot so a delayed fetch cannot roll state back", () => {
    const current = buildTunnel({
      status: "completed",
      finishedAt: "2026-12-14T05:59:45.000Z",
      lastActivityAt: "2026-12-14T05:59:45.000Z",
      sentBytes: 10,
    });
    const stale = buildTunnel({ lastActivityAt: "2026-12-14T05:59:39.000Z" });

    expect(mergeEncryptedTunnel(current, stale)).toBe(current);
  });

  it("keeps a terminal status when a late active snapshot has the same timestamp", () => {
    const current = buildTunnel({
      status: "interrupted",
      finishedAt: "2026-12-14T05:59:40.000Z",
      sentBytes: 20,
    });
    const lateActive = buildTunnel({ sentBytes: 5 });
    const merged = mergeEncryptedTunnel(current, lateActive);

    expect(merged.status).toBe("interrupted");
    expect(merged.sentBytes).toBe(20);
    expect(merged.finishedAt).toBe("2026-12-14T05:59:40.000Z");
  });

  it("advances counters and keeps a measured connect duration", () => {
    const current = buildTunnel({ connectMs: 120 });
    const next = buildTunnel({
      connectMs: 160,
      lastActivityAt: "2026-12-14T05:59:50.000Z",
      receivedBytes: 2048,
      sentBytes: 1024,
    });

    expect(mergeEncryptedTunnel(current, next)).toMatchObject({
      connectMs: 160,
      receivedBytes: 2048,
      sentBytes: 1024,
      status: "active",
    });
  });
});

describe("buildEncryptedTunnelGroups", () => {
  const tunnels: EncryptedTunnelSummary[] = [
    buildTunnel({
      id: "a",
      connectMs: 100,
      sentBytes: 100,
      receivedBytes: 200,
      status: "completed",
      startedAt: "2026-12-14T05:59:38.000Z",
      lastActivityAt: "2026-12-14T06:01:45.000Z",
    }),
    buildTunnel({
      id: "b",
      connectMs: 200,
      sentBytes: 10,
      receivedBytes: 20,
      status: "active",
      startedAt: "2026-12-14T06:00:00.000Z",
      lastActivityAt: "2026-12-14T06:01:45.000Z",
    }),
    buildTunnel({
      id: "c",
      host: "API.Example.NET",
      port: 8443,
      startedAt: "2026-12-14T05:59:38.000Z",
    }),
  ];

  it("aggregates by normalized host and port with connection counters", () => {
    const groups = buildEncryptedTunnelGroups(tunnels);

    expect(groups).toHaveLength(2);
    const facebook = groups.find((group) => group.host === "graph.facebook.com")!;
    expect(facebook.key).toBe("graph.facebook.com:443");
    expect(facebook).toMatchObject({
      active: 1,
      averageConnectMs: 150,
      combinedBytes: 330,
      completed: 1,
      failed: 0,
      interrupted: 0,
      receivedBytes: 220,
      sentBytes: 110,
      total: 2,
    });
    expect(groups.find((group) => group.key === "api.example.net:8443")?.host).toBe(
      "api.example.net",
    );
  });

  it("computes the timespan from first start to last activity", () => {
    const group = buildEncryptedTunnelGroups(tunnels).find(
      (candidate) => candidate.host === "graph.facebook.com",
    )!;
    expect(group.startedAt).toBe("2026-12-14T05:59:38.000Z");
    expect(group.lastActivityAt).toBe("2026-12-14T06:01:45.000Z");
    expect(group.timespanMs).toBe(127_000);
  });

  it("applies port search and ignored-host filters", () => {
    expect(buildEncryptedTunnelGroups(tunnels, { keyword: "8443" })).toHaveLength(1);
    expect(buildEncryptedTunnelGroups(tunnels, { keyword: "facebook" })).toHaveLength(1);
    expect(
      buildEncryptedTunnelGroups(tunnels, { ignoredHosts: new Set(["api.example.net"]) }),
    ).toHaveLength(1);
  });

  it("keeps different workspaces isolated by filtering to the active capture scope", () => {
    const otherWorkspace = buildTunnel({
      id: "other-workspace",
      workspaceId: "workspace-b",
      sentBytes: 999,
    });
    const groups = buildEncryptedTunnelGroups([...tunnels, otherWorkspace], {
      workspaceId: "default",
    });

    expect(groups.reduce((total, group) => total + group.total, 0)).toBe(tunnels.length);
    const facebook = groups.find((group) => group.host === "graph.facebook.com")!;
    expect(facebook.sentBytes).toBe(110);
    expect(facebook.total).toBe(2);
  });
});

describe("planAddHostToInclude", () => {
  it("refuses a host covered by an enabled Exclude rule", () => {
    const settings = buildSettings({
      exclude: [{ pattern: "pinned.example.com", enabled: true }],
    });

    expect(planAddHostToInclude(settings, "pinned.example.com").status).toBe("excluded");
  });

  it("does not treat a disabled Exclude entry as a conflict", () => {
    const settings = buildSettings({
      exclude: [{ pattern: "api.example.com", enabled: false }],
    });

    expect(planAddHostToInclude(settings, "api.example.com").status).toBe("added");
  });

  it("re-enables an existing disabled entry instead of adding a duplicate", () => {
    const settings = buildSettings({
      include: [{ pattern: "API.example.com", enabled: false }],
    });
    const outcome = planAddHostToInclude(settings, "api.example.com");

    expect(outcome.status).toBe("enabled");
    if (outcome.status !== "enabled") throw new Error("expected enabled outcome");
    expect(outcome.settings.include).toHaveLength(1);
    expect(outcome.settings.include[0]).toEqual({ pattern: "API.example.com", enabled: true });
  });

  it("turns the Include master switch on for an already enabled entry", () => {
    const settings = buildSettings({
      include: [{ pattern: "api.example.com", enabled: true }],
      includeEnabled: false,
    });
    const outcome = planAddHostToInclude(settings, "api.example.com");

    expect(outcome.status).toBe("enabled");
    if (outcome.status !== "enabled") throw new Error("expected enabled outcome");
    expect(outcome.settings.includeEnabled).toBe(true);
  });

  it("reports no-op when the entry is already enabled and the list is active", () => {
    const settings = buildSettings({
      include: [{ pattern: "api.example.com", enabled: true }],
    });

    expect(planAddHostToInclude(settings, "api.example.com").status).toBe("included");
  });
});
