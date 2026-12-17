import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { SessionSummary } from "@aiproxy/shared-types";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { SESSIONS_QUERY_KEY } from "@/features/sessions/session-cache.helpers";
import { useSessions } from "@/features/sessions/use-sessions";

import { useClearSessions } from "./use-proxy-status";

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

describe("useClearSessions derived cache invalidation", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    commandMocks.clearSessions.mockResolvedValue(undefined);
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
