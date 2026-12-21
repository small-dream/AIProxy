import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { SessionSummary } from "@aiproxy/shared-types";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useSessionContainerStore } from "./session-container.store";
import {
  advanceSessionsListGeneration,
  getSessionsListGeneration,
  getSessionsSnapshotGeneration,
  isSessionsSnapshotCurrent,
  SESSIONS_QUERY_KEY,
} from "./session-cache.helpers";
import { useSessionEvents } from "./use-session-events";
import { useSessions } from "./use-sessions";
import { onSessionRemove } from "@/services/events";

const commandMocks = vi.hoisted(() => ({
  listSessions: vi.fn(),
}));

vi.mock("@/services/commands", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/services/commands")>();
  return { ...actual, listSessions: commandMocks.listSessions };
});

vi.mock("@/services/events", () => ({
  onEncryptedTunnelUpsert: vi.fn(async () => () => {}),
  onEncryptedTunnelsRemoved: vi.fn(async () => () => {}),
  onSessionRemove: vi.fn(async () => () => {}),
  onSessionCompleted: vi.fn(async () => () => {}),
  onSessionUpsert: vi.fn(async () => () => {}),
  onSessionsCleared: vi.fn(async () => () => {}),
  onSessionsClearCommitted: vi.fn(async () => () => {}),
  onSessionsRemoved: vi.fn(async () => () => {}),
  onSessionsRestored: vi.fn(async () => () => {}),
}));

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
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

function latestRemoveHandler(): (sessionId: string) => void {
  const [handler] = vi.mocked(onSessionRemove).mock.calls.at(-1) ?? [];
  expect(handler).toBeDefined();
  return handler as (sessionId: string) => void;
}

beforeEach(() => {
  vi.clearAllMocks();
  commandMocks.listSessions.mockReset();
  useSessionContainerStore.getState().clearSessions();
  useSessionContainerStore.getState().init();
});

describe("useSessions snapshot generation", () => {
  it("keeps a fresh equal-content response reference instead of reusing an older array mark", async () => {
    const queryClient = createClient();
    const first = [buildSummary("s-same")];
    commandMocks.listSessions.mockResolvedValueOnce(first);
    const { result } = renderHook(() => useSessions(), {
      wrapper: createWrapper(queryClient),
    });

    await waitFor(() => {
      expect(result.current.data).toEqual(first);
    });
    const generationBefore = getSessionsListGeneration();

    // Simulate a destructive operation advancing the generation while the
    // previously accepted array is still the cached value.
    act(() => {
      advanceSessionsListGeneration();
    });
    const second = [buildSummary("s-same")];
    commandMocks.listSessions.mockResolvedValueOnce(second);

    await act(async () => {
      await result.current.refetch();
    });
    await waitFor(() => {
      expect(result.current.data).toBe(second);
    });

    const fresh = result.current.data;
    expect(fresh).toBe(second);
    expect(fresh).toEqual(second);
    expect(getSessionsSnapshotGeneration(fresh!)).toBe(generationBefore + 1);
    expect(isSessionsSnapshotCurrent(fresh!)).toBe(true);
  });

  it("discards an old-content response that resolves after the generation advanced", async () => {
    const queryClient = createClient();
    let resolveList!: (sessions: SessionSummary[]) => void;
    commandMocks.listSessions.mockReturnValueOnce(
      new Promise<SessionSummary[]>((resolve) => {
        resolveList = resolve;
      }),
    );
    const { result } = renderHook(() => useSessions(), {
      wrapper: createWrapper(queryClient),
    });
    await waitFor(() => expect(resolveList).toBeDefined());
    const generationBefore = getSessionsListGeneration();

    act(() => {
      advanceSessionsListGeneration();
    });
    await act(async () => {
      resolveList([buildSummary("old")]);
    });

    await waitFor(() => {
      expect(result.current.data).toEqual([]);
    });
    const cached = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
    expect(cached).toEqual([]);
    expect(getSessionsSnapshotGeneration(cached)).toBe(generationBefore);
    expect(isSessionsSnapshotCurrent(cached)).toBe(false);
  });

  it("filters multiple retention evictions out of a delayed list response without advancing the generation", async () => {
    const queryClient = createClient();
    const evicted = ["s-evict-1", "s-evict-2", "s-evict-3"].map(buildSummary);
    const keep = buildSummary("s-keep");
    useSessionContainerStore.getState().seedSessions([...evicted, keep]);

    let resolveList!: (sessions: SessionSummary[]) => void;
    commandMocks.listSessions.mockReturnValueOnce(
      new Promise<SessionSummary[]>((resolve) => {
        resolveList = resolve;
      }),
    );
    const { result } = renderHook(
      () => {
        useSessionEvents();
        return useSessions();
      },
      { wrapper: createWrapper(queryClient) },
    );
    await waitFor(() => expect(resolveList).toBeDefined());
    const remove = latestRemoveHandler();
    const generationBefore = getSessionsListGeneration();
    queryClient.setQueryData(["insights", ["s-evict-1"], "", null, []], { totalRequests: 1 });

    for (const summary of evicted) {
      remove(summary.id);
    }

    expect(getSessionsListGeneration()).toBe(generationBefore);
    expect(queryClient.getQueryCache().findAll({ queryKey: ["insights"] })).toHaveLength(0);

    await act(async () => {
      resolveList([...evicted, keep]);
      await new Promise((resolve) => setTimeout(resolve, 0));
    });

    await waitFor(() => {
      expect(useSessionContainerStore.getState().activeSessionIds).toEqual(["s-keep"]);
      expect(result.current.data?.map((summary) => summary.id)).toEqual(["s-keep"]);
    });
    const cached = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
    expect(cached.map((summary) => summary.id)).toEqual(["s-keep"]);
    expect(getSessionsListGeneration()).toBe(generationBefore);
  });
});
