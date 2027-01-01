import { beforeEach, describe, expect, it } from "vitest";
import type { EncryptedTunnelSummary, SessionSummary } from "@aiproxy/shared-types";

import { useSessionContainerStore } from "./session-container.store";

function buildTunnel(overrides: Partial<EncryptedTunnelSummary> = {}): EncryptedTunnelSummary {
  return {
    id: "tunnel-1",
    workspaceId: "default",
    host: "graph.facebook.com",
    port: 443,
    reason: "includeMiss",
    status: "active",
    startedAt: "2026-12-14T05:59:38.000Z",
    lastActivityAt: "2026-12-14T05:59:39.000Z",
    sentBytes: 0,
    receivedBytes: 0,
    ...overrides,
  };
}

function buildSummary(id: string): SessionSummary {
  return {
    id,
    method: "GET",
    host: "api.example.com",
    path: "/",
    protocol: "HTTP/1.1",
    scheme: "https",
    httpVersion: "1.1",
    transportProtocol: "tcp",
    applicationProtocol: "http",
    startedAt: "2026-12-14T05:59:38.000Z",
    finishedAt: "2026-12-14T05:59:39.000Z",
    durationMs: 1000,
    sizeBytes: 1,
    statusCode: 200,
    url: "https://api.example.com/",
  };
}

describe("session container encrypted tunnels", () => {
  beforeEach(() => {
    useSessionContainerStore.getState().clearSessions();
    useSessionContainerStore.getState().clearEncryptedTunnelTombstones();
    useSessionContainerStore.getState().setEncryptedTunnelCutoff("");
    useSessionContainerStore.getState().init();
  });

  it("binds an unseen tunnel to the active container and keeps that owner", () => {
    const store = useSessionContainerStore.getState();
    store.upsertEncryptedTunnel(buildTunnel());
    const originalContainerId = useSessionContainerStore.getState().activeContainerId;

    useSessionContainerStore.getState().addContainer();
    const nextContainerId = useSessionContainerStore.getState().activeContainerId;
    expect(nextContainerId).not.toBe(originalContainerId);

    useSessionContainerStore
      .getState()
      .upsertEncryptedTunnel(buildTunnel({ status: "completed", sentBytes: 10 }));

    const state = useSessionContainerStore.getState();
    expect(state.encryptedTunnelOwnerById["tunnel-1"]).toBe(originalContainerId);
    expect(state.activeEncryptedTunnels).toHaveLength(0);

    useSessionContainerStore.getState().selectContainer(originalContainerId);
    expect(useSessionContainerStore.getState().activeEncryptedTunnels).toHaveLength(1);
    expect(useSessionContainerStore.getState().activeEncryptedTunnels[0]!.status).toBe("completed");
  });

  it("binds tunnels that arrive while another container is active to that container", () => {
    useSessionContainerStore.getState().addContainer();
    const secondContainerId = useSessionContainerStore.getState().activeContainerId;
    useSessionContainerStore.getState().upsertEncryptedTunnel(buildTunnel({ id: "second" }));

    expect(useSessionContainerStore.getState().encryptedTunnelOwnerById["second"]).toBe(
      secondContainerId,
    );
  });

  it("applies a batch with duplicate updates in one store update and keeps session references", () => {
    const store = useSessionContainerStore;
    store.getState().seedSessions([buildSummary("session-1")]);
    const before = store.getState().activeSessionSummaries;
    let storeUpdates = 0;
    const unsubscribe = store.subscribe(() => {
      storeUpdates += 1;
    });

    store.getState().upsertEncryptedTunnels([
      buildTunnel({
        id: "batch-1",
        status: "active",
        sentBytes: 10,
        receivedBytes: 2,
        lastActivityAt: "2026-12-14T05:59:39.000Z",
      }),
      buildTunnel({
        id: "batch-1",
        status: "completed",
        sentBytes: 42,
        receivedBytes: 5,
        lastActivityAt: "2026-12-14T05:59:41.000Z",
        finishedAt: "2026-12-14T05:59:42.000Z",
      }),
      buildTunnel({
        id: "batch-1",
        status: "active",
        sentBytes: 20,
        receivedBytes: 1,
        lastActivityAt: "2026-12-14T05:59:40.000Z",
      }),
      buildTunnel({ id: "batch-2", lastActivityAt: "2026-12-14T05:59:40.000Z" }),
    ]);
    unsubscribe();

    const state = store.getState();
    expect(storeUpdates).toBe(1);
    expect(state.activeSessionSummaries).toBe(before);
    expect(state.encryptedTunnelById["batch-1"]).toMatchObject({
      status: "completed",
      sentBytes: 42,
      receivedBytes: 5,
      lastActivityAt: "2026-12-14T05:59:41.000Z",
    });
    expect(state.encryptedTunnelById["batch-2"]).toBeDefined();
    expect(state.activeEncryptedTunnels.map((tunnel) => tunnel.id).sort()).toEqual([
      "batch-1",
      "batch-2",
    ]);
  });

  it("selecting a tunnel clears the session selection", () => {
    const store = useSessionContainerStore.getState();
    store.seedSessions([buildSummary("session-1")]);
    useSessionContainerStore.getState().updateActiveContainer((container) => ({
      ...container,
      selectedSessionId: "session-1",
    }));

    useSessionContainerStore.getState().selectEncryptedTunnel("graph.facebook.com:443");

    const container = useSessionContainerStore.getState().containers[0]!;
    expect(container.selectedSessionId).toBeUndefined();
    expect(container.selectedEncryptedTunnelKey).toBe("graph.facebook.com:443");
  });

  it("any later session selection clears the Encrypted selection", () => {
    const store = useSessionContainerStore.getState();
    store.seedSessions([buildSummary("session-1")]);
    store.selectEncryptedTunnel("graph.facebook.com:443");

    // Import HAR, repeat, and menu-driven selection all write through this
    // general container update instead of the row click handler.
    useSessionContainerStore.getState().updateActiveContainer((container) => ({
      ...container,
      selectedSessionId: "session-1",
    }));

    const container = useSessionContainerStore.getState().containers[0]!;
    expect(container.selectedSessionId).toBe("session-1");
    expect(container.selectedEncryptedTunnelKey).toBeUndefined();
  });

  it("seeding preserves an existing owner and merges older snapshots", () => {
    useSessionContainerStore
      .getState()
      .upsertEncryptedTunnel(buildTunnel({ status: "completed", sentBytes: 30 }));

    useSessionContainerStore
      .getState()
      .seedEncryptedTunnels([buildTunnel({ lastActivityAt: "2026-12-14T05:59:38.500Z" })]);

    const tunnel = useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]!;
    expect(tunnel.status).toBe("completed");
    expect(tunnel.sentBytes).toBe(30);
  });

  it("removing tunnels drops them from the active list", () => {
    useSessionContainerStore.getState().upsertEncryptedTunnel(buildTunnel());
    useSessionContainerStore.getState().removeEncryptedTunnels(["tunnel-1"]);

    expect(useSessionContainerStore.getState().activeEncryptedTunnels).toHaveLength(0);
    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toBeUndefined();
  });

  it("does not let an in-flight snapshot resurrect a removed tunnel", () => {
    useSessionContainerStore.getState().rememberRemovedEncryptedTunnels(["tunnel-1"]);
    useSessionContainerStore.getState().seedEncryptedTunnels([buildTunnel()]);
    useSessionContainerStore.getState().upsertEncryptedTunnel(buildTunnel());

    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toBeUndefined();

    useSessionContainerStore.getState().clearEncryptedTunnelTombstones();
    useSessionContainerStore.getState().seedEncryptedTunnels([buildTunnel()]);
    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toBeDefined();
  });

  it("drops records from before the last clear cutoff", () => {
    useSessionContainerStore.getState().setEncryptedTunnelCutoff("2026-12-14T05:59:39.500Z");

    useSessionContainerStore
      .getState()
      .upsertEncryptedTunnel(buildTunnel({ id: "before", startedAt: "2026-12-14T05:59:38.000Z" }));
    useSessionContainerStore
      .getState()
      .seedEncryptedTunnels([buildTunnel({ id: "after", startedAt: "2026-12-14T05:59:40.000Z" })]);

    expect(useSessionContainerStore.getState().encryptedTunnelById["before"]).toBeUndefined();
    expect(useSessionContainerStore.getState().encryptedTunnelById["after"]).toBeDefined();
  });

  it("closing a container drops the tunnels it owns", () => {
    useSessionContainerStore.getState().upsertEncryptedTunnel(buildTunnel());
    const originalContainerId = useSessionContainerStore.getState().activeContainerId;
    useSessionContainerStore.getState().addContainer();

    useSessionContainerStore.getState().closeContainer(originalContainerId);

    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toBeUndefined();
  });
});
