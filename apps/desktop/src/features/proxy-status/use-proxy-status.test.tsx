import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { EncryptedTunnelSummary, SessionSummary } from "@aiproxy/shared-types";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  SESSIONS_QUERY_KEY,
  settleSessionClear,
  trackSessionClear,
} from "@/features/sessions/session-cache.helpers";
import { useSessionContainerStore } from "@/features/sessions/session-container.store";
import { ENCRYPTED_TUNNELS_QUERY_KEY } from "@/features/sessions/use-encrypted-tunnels";
import { useSessions } from "@/features/sessions/use-sessions";
import { WORKSPACES_KEY } from "@/features/workspace-manager/use-workspaces";

import { useClearSessions, useStartProxy, useStopProxy } from "./use-proxy-status";
import { useProxyStartDefaults } from "./use-proxy-start-defaults";

const commandMocks = vi.hoisted(() => ({
  clearSessions: vi.fn(),
  createWorkspace: vi.fn(),
  disableSystemProxy: vi.fn(),
  enableSystemProxy: vi.fn(),
  getBootstrapStatus: vi.fn(),
  listSessions: vi.fn(),
  listWorkspaces: vi.fn(),
  loadWorkspace: vi.fn(),
  startProxy: vi.fn(),
  stopProxy: vi.fn(),
  updateWorkspace: vi.fn(),
}));

vi.mock("@/services/commands", () => ({
  ...commandMocks,
}));

const INSIGHTS_KEY = ["insights", ["old-cached"], "", null, []] as const;
const INSIGHTS_RESULT = { totalRequests: 5 };

function buildSummary(id: string): SessionSummary {
  return {
    id,
    method: "GET",
    host: "api.example.com",
    path: `/${id}`,
    protocol: "HTTP/1.1",
    scheme: "https",
    httpVersion: "1.1",
    transportProtocol: "tcp",
    applicationProtocol: "http",
    startedAt: "2026-06-08T00:00:00.000Z",
    finishedAt: "2026-06-08T00:00:01.000Z",
    durationMs: 100,
    sizeBytes: 1024,
    statusCode: 200,
    url: `https://api.example.com/${id}`,
  };
}

function createWrapper(queryClient: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>;
  };
}

function createClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
}

describe("system proxy preference cache", () => {
  it.each([true, false])("uses the bound port only while running (%s)", async (running) => {
    const client = createClient();
    commandMocks.getBootstrapStatus.mockResolvedValueOnce({
      running,
      port: 8888,
      activeWorkspaceId: "mobile",
    });
    client.setQueryData(WORKSPACES_KEY, [
      { id: "mobile", proxyPort: 9999, sslEnabled: false, http2Enabled: false },
    ]);
    const { result } = renderHook(() => useProxyStartDefaults(), {
      wrapper: createWrapper(client),
    });
    await waitFor(() =>
      expect(result.current).toEqual({
        workspaceId: "mobile",
        port: running ? 8888 : 9999,
        enableSsl: false,
        enableHttp2: false,
      }),
    );
  });

  it("refreshes workspaces after a failed restart may have restored the OS settings", async () => {
    const client = createClient();
    client.setQueryData(WORKSPACES_KEY, [{ id: "default", systemProxyEnabled: true }]);
    commandMocks.startProxy.mockRejectedValueOnce(new Error("listener failed"));
    const { result } = renderHook(() => useStartProxy(), { wrapper: createWrapper(client) });

    await act(async () => {
      await expect(result.current.mutateAsync({ workspaceId: "default" })).rejects.toThrow(
        "listener failed",
      );
    });

    expect(client.getQueryState(WORKSPACES_KEY)?.isInvalidated).toBe(true);
  });

  it("refreshes workspaces when stopping the proxy also disables the system proxy", async () => {
    const client = createClient();
    client.setQueryData(WORKSPACES_KEY, [{ id: "default", systemProxyEnabled: true }]);
    commandMocks.stopProxy.mockResolvedValueOnce({ running: false, systemProxyEnabled: false });
    const { result } = renderHook(() => useStopProxy(), { wrapper: createWrapper(client) });

    await act(async () => {
      await result.current.mutateAsync("default");
    });

    expect(client.getQueryState(WORKSPACES_KEY)?.isInvalidated).toBe(true);
  });
});

describe("useClearSessions derived cache invalidation", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useSessionContainerStore.getState().clearSessions();
    commandMocks.clearSessions.mockResolvedValue(undefined);
  });

  it.each([true, false])(
    "keeps post-clear data when the commit event was delivered: %s",
    async (delivered) => {
      const queryClient = createClient();
      const committed = vi.fn();
      const fresh = buildSummary("new");
      commandMocks.clearSessions.mockImplementationOnce(async () => {
        trackSessionClear(queryClient, committed);
        if (delivered) settleSessionClear(queryClient, true);
        queryClient.setQueryData(SESSIONS_QUERY_KEY, [fresh]);
        useSessionContainerStore.getState().upsertSummary(fresh);
      });
      const { result } = renderHook(() => useClearSessions(), {
        wrapper: createWrapper(queryClient),
      });

      await act(async () => {
        await result.current.mutateAsync(undefined);
      });

      expect(committed).toHaveBeenCalledTimes(1);
      expect(queryClient.getQueryData(SESSIONS_QUERY_KEY)).toEqual([fresh]);
      expect(useSessionContainerStore.getState().activeSessionIds).toEqual([fresh.id]);
    },
  );

  it("keeps rows added during the command when no native events are available", async () => {
    const queryClient = createClient();
    const old = buildSummary("old");
    const fresh = buildSummary("new");
    useSessionContainerStore.getState().seedSessions([old]);
    queryClient.setQueryData(SESSIONS_QUERY_KEY, [old]);
    commandMocks.clearSessions.mockImplementationOnce(async () => {
      queryClient.setQueryData(SESSIONS_QUERY_KEY, [old, fresh]);
      useSessionContainerStore.getState().upsertSummary(fresh);
    });
    const { result } = renderHook(() => useClearSessions(), {
      wrapper: createWrapper(queryClient),
    });

    await act(async () => {
      await result.current.mutateAsync(undefined);
    });

    expect(queryClient.getQueryData(SESSIONS_QUERY_KEY)).toEqual([fresh]);
    expect(useSessionContainerStore.getState().activeSessionIds).toEqual([fresh.id]);
  });

  it("does not drop new encrypted tunnels if clear events were missed", async () => {
    const client = createClient();
    const store = useSessionContainerStore.getState();
    const old: EncryptedTunnelSummary = {
      id: "old-tunnel",
      workspaceId: "default",
      host: "example.com",
      port: 443,
      reason: "includeMiss",
      status: "active",
      receivedBytes: 0,
      sentBytes: 0,
      startedAt: "2026-12-14T05:59:38Z",
      lastActivityAt: "2026-12-14T05:59:38Z",
    };
    const fresh = { ...old, id: "new-tunnel", startedAt: "2026-12-14T06:00:01Z" };
    store.upsertEncryptedTunnel(old);
    commandMocks.clearSessions.mockImplementationOnce(async () => {
      store.upsertEncryptedTunnel(fresh);
      client.setQueryData(ENCRYPTED_TUNNELS_QUERY_KEY, [old, fresh]);
    });
    const { result } = renderHook(() => useClearSessions(), { wrapper: createWrapper(client) });

    await act(async () => {
      await result.current.mutateAsync(undefined);
    });

    expect(client.getQueryData(ENCRYPTED_TUNNELS_QUERY_KEY)).toEqual([fresh]);
    expect(useSessionContainerStore.getState().activeEncryptedTunnels).toEqual([fresh]);
  });

  it("cancels a delayed list_sessions response and clears sessions/insights caches", async () => {
    let resolveList!: (sessions: SessionSummary[]) => void;
    commandMocks.listSessions.mockReturnValueOnce(
      new Promise<SessionSummary[]>((resolve) => {
        resolveList = resolve;
      }),
    );
    const queryClient = createClient();
    const cancelSpy = vi.spyOn(queryClient, "cancelQueries");
    const oldSessions = [buildSummary("old-cached")];
    queryClient.setQueryData(SESSIONS_QUERY_KEY, oldSessions);
    queryClient.setQueryData(INSIGHTS_KEY, INSIGHTS_RESULT);
    queryClient.setQueryData(["session-detail", "old-cached"], { id: "old-cached" });

    const wrapper = createWrapper(queryClient);
    const { result: sessionsResult } = renderHook(() => useSessions(), { wrapper });
    const { result: clearResult } = renderHook(() => useClearSessions(), { wrapper });
    await waitFor(() => expect(resolveList).toBeDefined());

    await act(async () => {
      await clearResult.current.mutateAsync(undefined);
    });

    expect(cancelSpy).toHaveBeenCalledWith({ queryKey: ["sessions"] });
    expect(cancelSpy).toHaveBeenCalledWith({ queryKey: ["insights"] });
    expect(queryClient.getQueryData(SESSIONS_QUERY_KEY)).toEqual([]);
    expect(queryClient.getQueryCache().findAll({ queryKey: ["insights"] })).toHaveLength(0);
    expect(queryClient.getQueryCache().findAll({ queryKey: ["session-detail"] })).toHaveLength(0);

    // The pre-clear request resolves late; it must not restore the old list.
    await act(async () => {
      resolveList([buildSummary("old-cached"), buildSummary("late-old")]);
      await new Promise((resolve) => setTimeout(resolve, 0));
    });

    expect(queryClient.getQueryData(SESSIONS_QUERY_KEY)).toEqual([]);
    expect(sessionsResult.current.data).toEqual([]);
  });

  it("clears caches when body cleanup fails after the database clear committed", async () => {
    commandMocks.clearSessions.mockRejectedValueOnce({
      code: "BODY_DELETE_FAILED",
      message: "body cleanup failed",
      details: { sessionsCleared: true, deletedCount: 1 },
    });
    const queryClient = createClient();
    queryClient.setQueryData(SESSIONS_QUERY_KEY, [buildSummary("old-cached")]);
    queryClient.setQueryData(INSIGHTS_KEY, INSIGHTS_RESULT);

    const { result } = renderHook(() => useClearSessions(), {
      wrapper: createWrapper(queryClient),
    });

    await act(async () => {
      await expect(result.current.mutateAsync(undefined)).rejects.toMatchObject({
        code: "BODY_DELETE_FAILED",
      });
    });

    expect(queryClient.getQueryData(SESSIONS_QUERY_KEY)).toEqual([]);
    expect(queryClient.getQueryCache().findAll({ queryKey: ["insights"] })).toHaveLength(0);
  });

  it("keeps the sessions list when the clear fails before storage changes", async () => {
    commandMocks.clearSessions.mockRejectedValueOnce({
      code: "DB_POISONED",
      message: "db lock poisoned",
    });
    const queryClient = createClient();
    const oldSessions = [buildSummary("old-cached")];
    queryClient.setQueryData(SESSIONS_QUERY_KEY, oldSessions);

    const { result } = renderHook(() => useClearSessions(), {
      wrapper: createWrapper(queryClient),
    });

    await act(async () => {
      await expect(result.current.mutateAsync(undefined)).rejects.toMatchObject({
        code: "DB_POISONED",
      });
    });

    expect(queryClient.getQueryData(SESSIONS_QUERY_KEY)).toEqual(oldSessions);
  });
});
