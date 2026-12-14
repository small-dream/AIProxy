import { describe, expect, it } from "vitest";

import {
  isEncryptedTunnelSummary,
  parseEncryptedTunnelRemovedIds,
  parseEncryptedTunnelSummaries,
  parseEncryptedTunnelSummary,
} from "./encrypted-tunnels";

function makeTunnel(overrides: Record<string, unknown> = {}) {
  return {
    id: "tunnel-1",
    workspaceId: "default",
    host: "graph.facebook.com",
    port: 443,
    reason: "includeMiss",
    status: "active",
    startedAt: "2026-12-14T05:59:38.000Z",
    lastActivityAt: "2026-12-14T06:01:45.000Z",
    sentBytes: 0,
    receivedBytes: 0,
    ...overrides,
  };
}

describe("encrypted tunnel contract", () => {
  it("accepts a minimal active tunnel and omits optional fields", () => {
    const summary = parseEncryptedTunnelSummary(makeTunnel());

    expect(summary.status).toBe("active");
    expect(summary.finishedAt).toBeUndefined();
    expect(summary.connectMs).toBeUndefined();
  });

  it("accepts terminal tunnels with metrics", () => {
    expect(
      isEncryptedTunnelSummary(
        makeTunnel({
          connectMs: 162,
          finishedAt: "2026-12-14T06:01:45.000Z",
          receivedBytes: 57_540,
          sentBytes: 18_740,
          status: "completed",
        }),
      ),
    ).toBe(true);
  });

  it("rejects unknown reasons, statuses, and invalid ports", () => {
    expect(parseEncryptedTunnelRemovedIds([1])).toBeNull();

    for (const overrides of [
      { reason: "sslBlind" },
      { status: "connecting" },
      { port: 0 },
      { port: 70_000 },
      { sentBytes: -1 },
      { id: "" },
      { connectMs: null },
      { connectMs: -1 },
      { connectMs: 1.5 },
      { finishedAt: null },
      { clientAddress: null },
      { startedAt: "" },
      { startedAt: "2026-02-30T00:00:00.000Z" },
      { lastActivityAt: "not-a-timestamp" },
    ]) {
      expect(isEncryptedTunnelSummary(makeTunnel(overrides))).toBe(false);
    }
  });

  it("returns a structured error for a malformed list", () => {
    expect(() => parseEncryptedTunnelSummaries({})).toThrowError(
      expect.objectContaining({ code: "INVALID_ENCRYPTED_TUNNELS" }),
    );
  });

  it("parses retention-removal payloads", () => {
    expect(parseEncryptedTunnelRemovedIds(["a", "b"])).toEqual(["a", "b"]);
    expect(parseEncryptedTunnelRemovedIds([])).toEqual([]);
  });
});
