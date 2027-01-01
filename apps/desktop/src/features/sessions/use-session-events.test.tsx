import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { EncryptedTunnelSummary, SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useSessionContainerStore } from "./session-container.store";
import {
  clearImportedSessions,
  currentImportRevision,
  getImportedSessionDetail,
  upsertImportedSessions,
} from "./imported-sessions.store";
import { useSessionCompletionStore } from "@/hooks/protobuf/session-completion.store";
import { useClearSessions } from "@/features/proxy-status/use-proxy-status";
import { clearSessions } from "@/services/commands";
import { getSessionsListGeneration } from "./session-cache.helpers";
import { SESSION_DETAIL_QUERY_KEY } from "./use-session-detail";
import { useSessionEvents } from "./use-session-events";
import { SESSIONS_QUERY_KEY } from "./use-sessions";
import {
  onEncryptedTunnelUpsert,
  onEncryptedTunnelsRemoved,
  onSessionCompleted,
  onSessionRemove,
  onSessionUpsert,
  onSessionsCleared,
  onSessionsClearCommitted,
  onSessionsRemoved,
  onSessionsRestored,
} from "@/services/events";

vi.mock("@/services/commands", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/commands")>()),
  clearSessions: vi.fn(),
}));

vi.mock("@/services/events", () => ({
  onEncryptedTunnelUpsert: vi.fn(async () => () => {}),
  onEncryptedTunnelsRemoved: vi.fn(async () => () => {}),
  onSessionUpsert: vi.fn(async () => () => {}),
  onSessionRemove: vi.fn(async () => () => {}),
  onSessionsCleared: vi.fn(async () => () => {}),
  onSessionsClearCommitted: vi.fn(async () => () => {}),
  onSessionsRemoved: vi.fn(async () => () => {}),
  onSessionsRestored: vi.fn(async () => () => {}),
  onSessionCompleted: vi.fn(async () => () => {}),
}));

function createWrapper(queryClient: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>;
  };
}

function buildSummary(id: string, overrides?: Partial<SessionSummary>): SessionSummary {
  return {
    id,
    method: "GET",
    host: "api.example.com",
    path: "/v1/test",
    protocol: "HTTP/1.1",
    scheme: "https",
    httpVersion: "1.1",
    transportProtocol: "tcp",
    applicationProtocol: "http",
    startedAt: "2026-06-08T00:00:00Z",
    finishedAt: "2026-06-08T00:00:01Z",
    durationMs: 100,
    sizeBytes: 1024,
    statusCode: 200,
    url: "https://api.example.com/v1/test",
    responseMimeType: "application/json",
    ...overrides,
  };
}

function buildDetail(summary: SessionSummary): SessionDetail {
  return {
    cookies: [],
    id: summary.id,
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    summary,
  };
}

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

async function emitEncryptedUpsert(tunnel: EncryptedTunnelSummary) {
  const [handler] = vi.mocked(onEncryptedTunnelUpsert).mock.calls.at(-1) ?? [];
  expect(handler).toBeDefined();
  (handler as (tunnel: EncryptedTunnelSummary) => void)(tunnel);

  await waitFor(() => {
    expect(useSessionContainerStore.getState().encryptedTunnelById[tunnel.id]?.lastActivityAt).toBe(
      tunnel.lastActivityAt,
    );
  });
}

/** Emit an upsert through the registered event handler and wait for the flush. */
async function emitUpsert(summary: SessionSummary) {
  const [handler] = vi.mocked(onSessionUpsert).mock.calls.at(-1) ?? [];
  expect(handler).toBeDefined();
  (handler as (summary: SessionSummary) => void)(summary);

  await waitFor(() => {
    expect(useSessionContainerStore.getState().activeSessionIds).toContain(summary.id);
  });
}

/** The latest registered handlers, invoked directly (no flush wait) so tests
 * can interleave events inside the 100ms upsert-buffer window. */
function latestHandlers() {
  const [completed] = vi.mocked(onSessionCompleted).mock.calls.at(-1) ?? [];
  const [upsert] = vi.mocked(onSessionUpsert).mock.calls.at(-1) ?? [];
  const [remove] = vi.mocked(onSessionRemove).mock.calls.at(-1) ?? [];
  const [removed] = vi.mocked(onSessionsRemoved).mock.calls.at(-1) ?? [];
  const [cleared] = vi.mocked(onSessionsCleared).mock.calls.at(-1) ?? [];
  const [committed] = vi.mocked(onSessionsClearCommitted).mock.calls.at(-1) ?? [];
  const [restored] = vi.mocked(onSessionsRestored).mock.calls.at(-1) ?? [];
  const [encryptedUpsert] = vi.mocked(onEncryptedTunnelUpsert).mock.calls.at(-1) ?? [];
  const [encryptedRemoved] = vi.mocked(onEncryptedTunnelsRemoved).mock.calls.at(-1) ?? [];
  expect(upsert).toBeDefined();
  expect(remove).toBeDefined();
  expect(removed).toBeDefined();
  expect(cleared).toBeDefined();
  expect(restored).toBeDefined();
  expect(encryptedUpsert).toBeDefined();
  expect(encryptedRemoved).toBeDefined();
  return {
    completed: completed as (record: { sessionId: string; sequence: number }) => void,
    upsert: upsert as (summary: SessionSummary) => void,
    remove: remove as (sessionId: string) => void,
    removed: removed as (ids: string[]) => void,
    cleared: cleared as (cutoff: string, importCutoff?: number) => void,
    committed: committed as () => void,
    restored: restored as (summaries: SessionSummary[]) => void,
    encryptedUpsert: encryptedUpsert as (tunnel: EncryptedTunnelSummary) => void,
    encryptedRemoved: encryptedRemoved as (ids: string[]) => void,
  };
}

describe("useSessionEvents", () => {
  // The container store is module-level and shared across tests; stale ids
  // from an earlier test would let `emitUpsert`'s waitFor pass before the
  // 100ms flush timer has even fired.
  beforeEach(() => {
    useSessionCompletionStore.getState().resetSessionCompletions();
    clearImportedSessions();
    useSessionContainerStore.getState().clearSessions();
    useSessionContainerStore.getState().clearEncryptedTunnelTombstones();
    useSessionContainerStore.getState().setEncryptedTunnelCutoff("");
  });

  it("mounts without throwing", () => {
    const wrapper = createWrapper(new QueryClient());
    expect(() => renderHook(() => useSessionEvents(), { wrapper })).not.toThrow();
  });

  it("coalesces repeated completions and drops deleted, evicted and cleared entries", async () => {
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(new QueryClient()) });
    const handlers = latestHandlers();
    const store = useSessionCompletionStore.getState();
    handlers.completed({ sessionId: "a", sequence: 3 });
    handlers.completed({ sessionId: "a", sequence: 2 });
    handlers.completed({ sessionId: "b", sequence: 4 });
    handlers.completed({ sessionId: "c", sequence: 5 });
    handlers.remove("c");
    await waitFor(() => expect(store.sequenceFor("a")).toBe(3));
    expect(useSessionCompletionStore.getState().revision).toBe(store.revision + 1);
    expect(store.sequenceFor("c")).toBeUndefined();
    handlers.removed(["a"]);
    handlers.completed({ sessionId: "a", sequence: 6 });
    handlers.completed({ sessionId: "d", sequence: 7 });
    await waitFor(() => expect(store.sequenceFor("d")).toBe(7));
    expect(store.sequenceFor("a")).toBeUndefined();
    handlers.completed({ sessionId: "e", sequence: 8 });
    handlers.cleared("2026-12-14T06:00:00Z");
    // Neither "b" nor "e" has a summary in the tombstone set here.
    handlers.completed({ sessionId: "b", sequence: 4 });
    handlers.completed({ sessionId: "e", sequence: 8 });
    handlers.completed({ sessionId: "f", sequence: 9 });
    await waitFor(() => expect(store.sequenceFor("f")).toBe(9));
    expect(useSessionCompletionStore.getState().size).toBe(1);
  });

  it.each(["old snapshot", "not found"])(
    "refetches when an in-flight initial detail returns %s after the terminal event",
    async (resultKind) => {
      const queryClient = new QueryClient();
      const key = [SESSION_DETAIL_QUERY_KEY, "in-flight"];
      const terminal = buildSummary("in-flight");
      let finish!: () => void;
      const first = new Promise<SessionDetail>((resolve, reject) => {
        finish = () => {
          if (resultKind === "not found") reject({ code: "SESSION_NOT_FOUND" });
          else resolve(buildDetail({ ...terminal, statusCode: 0 }));
        };
      });
      const queryFn = vi.fn().mockReturnValueOnce(first).mockResolvedValue(buildDetail(terminal));
      renderHook(
        () => {
          useSessionEvents();
          return useQuery({ queryKey: key, queryFn, retry: false });
        },
        { wrapper: createWrapper(queryClient) },
      );
      expect(queryFn).toHaveBeenCalledTimes(1);

      await emitUpsert(terminal);
      await act(async () => {
        finish();
      });

      await waitFor(() => expect(queryClient.getQueryData(key)).toEqual(buildDetail(terminal)));
      expect(queryFn).toHaveBeenCalledTimes(2);
    },
  );

  it("refreshes an open pending detail when a terminal failure arrives without an HTTP code", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const key = [SESSION_DETAIL_QUERY_KEY, "s-failed"];
    const pending = buildSummary("s-failed", { statusCode: 0 });
    queryClient.setQueryData(key, buildDetail(pending));

    await emitUpsert({
      ...pending,
      failure: { origin: "upstream", kind: "connect_refused", message: "Connection refused" },
    });

    expect(queryClient.getQueryState(key)?.isInvalidated).toBe(true);
  });

  // P1-18: an upsert must merge into an ALREADY-CACHED detail in place rather
  // than invalidating it — the old invalidateQueries marked the entry stale on
  // every upsert of every session at batch frequency, forcing a refetch even
  // when nothing about the detail body changed.
  it("merges an upsert into a cached detail without invalidating it", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });

    const original = buildDetail(buildSummary("s1"));
    queryClient.setQueryData([SESSION_DETAIL_QUERY_KEY, "s1"], original);
    await emitUpsert(buildSummary("s1", { statusCode: 404 }));

    const detailKey = [SESSION_DETAIL_QUERY_KEY, "s1"];
    const cached = queryClient.getQueryData<SessionDetail>(detailKey);
    expect(cached?.summary.statusCode).toBe(404);
    expect(cached?.id).toBe("s1");
    // The merge keeps the entry fresh — no pending refetch is scheduled.
    expect(queryClient.getQueryState(detailKey)?.isInvalidated).toBe(false);
  });

  // No cached detail means no consumer: an inspector that opens later fetches
  // on mount, so writing a cache entry for every upserted session would just
  // grow the cache unboundedly.
  it("skips details that are not cached", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });

    await emitUpsert(buildSummary("unknown"));

    expect(
      queryClient
        .getQueryCache()
        .find({ exact: true, queryKey: [SESSION_DETAIL_QUERY_KEY, "unknown"] }),
    ).toBeUndefined();
  });

  // The backend refreshes its cached detail in place when an in-flight request
  // completes (the response body arrives), but the summary-only merge cannot
  // carry that body. The transition must schedule exactly one refetch so an
  // open inspector picks the body up instead of showing "empty body" forever.
  it("invalidates a cached detail exactly once when it completes", async () => {
    const queryClient = new QueryClient();
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries");
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });

    const detailKey = [SESSION_DETAIL_QUERY_KEY, "s-complete"];
    queryClient.setQueryData(detailKey, buildDetail(buildSummary("s-complete", { statusCode: 0 })));

    await emitUpsert(buildSummary("s-complete", { statusCode: 200 }));
    expect(queryClient.getQueryState(detailKey)?.isInvalidated).toBe(true);
    expect(queryClient.getQueryData<SessionDetail>(detailKey)?.summary.statusCode).toBe(200);

    // Trailing upserts for the already-completed session must not re-invalidate.
    await emitUpsert(buildSummary("s-complete", { durationMs: 150 }));
    await waitFor(() => {
      const latest = useSessionContainerStore.getState().sessionSummaryById["s-complete"];
      expect(latest?.durationMs).toBe(150);
    });
    expect(queryClient.getQueryState(detailKey)?.isInvalidated).toBe(true);
    expect(invalidateSpy).toHaveBeenCalledTimes(1);
  });

  // A completed session receiving further cosmetic updates (duration refresh)
  // never passes through the in-flight→completed transition, so its cached
  // detail stays fresh and merge-only.
  it("keeps merging without invalidating for details cached post-completion", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });

    const detailKey = [SESSION_DETAIL_QUERY_KEY, "s-post"];
    queryClient.setQueryData(detailKey, buildDetail(buildSummary("s-post", { statusCode: 200 })));

    await emitUpsert(buildSummary("s-post", { durationMs: 250 }));
    expect(queryClient.getQueryState(detailKey)?.isInvalidated).toBe(false);
    expect(queryClient.getQueryData<SessionDetail>(detailKey)?.summary.durationMs).toBe(250);
  });

  // P1-15: upserts flush on a 100ms timer while removes apply immediately. A
  // summary buffered BEFORE the remove must not flush AFTER it and resurrect
  // the deleted session in the store or the sessions query cache.
  it("does not resurrect a session removed while its upsert was still buffered", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    handlers.upsert(buildSummary("s-race"));
    handlers.remove("s-race");

    // Let the 100ms flush timer fire.
    await new Promise((resolve) => setTimeout(resolve, 150));

    expect(useSessionContainerStore.getState().activeSessionIds).not.toContain("s-race");
    const sessions = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
    expect(sessions.some((s) => s.id === "s-race")).toBe(false);
  });

  // The remove only filters its own id out of the buffer; upserts for other
  // sessions buffered in the same window must still flush.
  it("keeps buffered upserts for sessions that were not removed", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    handlers.upsert(buildSummary("s-keep"));
    handlers.upsert(buildSummary("s-drop"));
    handlers.remove("s-drop");

    await waitFor(() => {
      expect(useSessionContainerStore.getState().activeSessionIds).toContain("s-keep");
    });
    expect(useSessionContainerStore.getState().activeSessionIds).not.toContain("s-drop");
  });

  // Batch removals filter every listed id out of the pending buffer.
  it("drops buffered upserts for ids in a batch removal", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    handlers.upsert(buildSummary("s-b1"));
    handlers.upsert(buildSummary("s-b2"));
    handlers.removed(["s-b1", "s-b2"]);

    await new Promise((resolve) => setTimeout(resolve, 150));

    const ids = useSessionContainerStore.getState().activeSessionIds;
    expect(ids).not.toContain("s-b1");
    expect(ids).not.toContain("s-b2");
  });

  it("can schedule a later upsert after a removal emptied the buffer", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    handlers.upsert(buildSummary("s-first"));
    handlers.remove("s-first");

    // Let the now-empty timer fire. A stale flushTimer would prevent the next
    // upsert from scheduling its own timer.
    await new Promise((resolve) => setTimeout(resolve, 150));

    handlers.upsert(buildSummary("s-second"));
    await waitFor(() => {
      expect(useSessionContainerStore.getState().activeSessionIds).toContain("s-second");
    });
  });

  it("ignores an upsert that arrives after a session was removed", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    handlers.remove("s-tombstone");
    handlers.upsert(buildSummary("s-tombstone"));

    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(useSessionContainerStore.getState().activeSessionIds).not.toContain("s-tombstone");
  });

  it("ignores queued upserts after clear", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    handlers.upsert(buildSummary("s-clear-race"));
    handlers.cleared("2026-12-14T06:00:00.000Z");
    await new Promise((resolve) => setTimeout(resolve, 150));

    expect(useSessionContainerStore.getState().activeSessionIds).not.toContain("s-clear-race");
  });

  it("discards only pre-command buffered events when sessions-cleared was missed", async () => {
    vi.useFakeTimers();
    try {
      const client = new QueryClient();
      const { result } = renderHook(
        () => {
          useSessionEvents();
          return useClearSessions();
        },
        { wrapper: createWrapper(client) },
      );
      const handlers = latestHandlers();
      const store = useSessionContainerStore.getState();
      store.seedSessions([buildSummary("old", { statusCode: 0 })]);
      store.addContainer();
      const replacedTab = useSessionContainerStore.getState().activeContainerId;
      handlers.upsert(buildSummary("old"));
      handlers.upsert(buildSummary("buffered-only"));
      handlers.completed({ sessionId: "old", sequence: 3 });
      handlers.encryptedUpsert(buildTunnel({ id: "old-tunnel" }));
      vi.mocked(clearSessions).mockImplementationOnce(async () => {
        handlers.committed();
        store.closeContainer(replacedTab);
        store.addContainer();
        handlers.upsert(buildSummary("new"));
        handlers.completed({ sessionId: "new", sequence: 4 });
        handlers.encryptedUpsert(buildTunnel({ id: "new-tunnel" }));
      });

      await act(async () => {
        await result.current.mutateAsync(undefined);
        handlers.upsert(buildSummary("old"));
        handlers.completed({ sessionId: "old", sequence: 3 });
        await vi.advanceTimersByTimeAsync(150);
      });

      const current = useSessionContainerStore.getState();
      expect(current.containers).toHaveLength(2);
      expect(current.activeContainerId).not.toBe(replacedTab);
      expect(current.activeSessionIds).toEqual(["new"]);
      expect(current.activeEncryptedTunnels.map(({ id }) => id)).toEqual(["new-tunnel"]);
      expect(client.getQueryData(SESSIONS_QUERY_KEY)).toEqual([buildSummary("new")]);
      const completions = useSessionCompletionStore.getState();
      expect(completions.sequenceFor("old")).toBeUndefined();
      expect(completions.sequenceFor("new")).toBe(4);
    } finally {
      vi.useRealTimers();
    }
  });

  // A clear mirrors the UI before the SQLite delete runs; if that delete then
  // fails, the backend re-emits the pre-clear snapshot. Those ids were put in
  // the removedSessionIds tombstones by the cleared event, so the restore
  // must bypass that filter and rebuild the list from the payload.
  it("rebuilds the list from a restore event after a failed clear", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    handlers.upsert(buildSummary("s-restore"));
    await waitFor(() => {
      expect(useSessionContainerStore.getState().activeSessionIds).toContain("s-restore");
    });

    handlers.cleared("2026-12-14T06:00:00.000Z");
    expect(useSessionContainerStore.getState().activeSessionIds).not.toContain("s-restore");

    handlers.restored([buildSummary("s-restore")]);
    expect(useSessionContainerStore.getState().activeSessionIds).toContain("s-restore");
    const sessions = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
    expect(sessions.some((s) => s.id === "s-restore")).toBe(true);
  });

  it("restores container ownership, HAR rows and list options without losing new captures", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();
    const store = useSessionContainerStore.getState();
    const captured = buildSummary("captured");
    const imported = buildSummary("imported-har-old");
    upsertImportedSessions([buildDetail(imported)]);
    store.seedSessions([captured]);
    store.updateActiveContainer((tab) => ({
      ...tab,
      selectedSessionId: captured.id,
      listOptions: { ...tab.listOptions, sort: "size", pinnedIds: new Set([captured.id]) },
    }));
    store.addContainer();
    store.upsertSummary(imported);
    store.updateActiveContainer((tab) => ({
      ...tab,
      selectedSessionId: imported.id,
      listOptions: { ...tab.listOptions, sort: "duration", markedIds: new Set([imported.id]) },
    }));
    const second = useSessionContainerStore.getState().activeContainerId;

    handlers.cleared("2026-12-14T06:00:00Z");
    expect(useSessionContainerStore.getState().activeSessionIds).toEqual([]);
    await emitUpsert(buildSummary("new"));
    handlers.restored([captured]);

    const restored = useSessionContainerStore.getState();
    expect(restored.activeContainerId).toBe(second);
    expect(restored.activeSessionIds).toEqual([imported.id, "new"]);
    expect(restored.containers[0]).toMatchObject({
      sessionIds: [captured.id],
      selectedSessionId: captured.id,
      listOptions: { sort: "size", pinnedIds: new Set([captured.id]) },
    });
    expect(restored.containers[1]).toMatchObject({
      selectedSessionId: imported.id,
      listOptions: { sort: "duration", markedIds: new Set([imported.id]) },
    });
    expect(getImportedSessionDetail(imported.id)?.id).toBe(imported.id);
    const rows = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY);
    expect(rows?.map(({ id }) => id).sort()).toEqual(["captured", "imported-har-old", "new"]);
  });

  it("keeps a newly opened tab when a different one closed during clear", () => {
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(new QueryClient()) });
    const handlers = latestHandlers();
    const store = useSessionContainerStore.getState();
    store.addContainer();
    handlers.cleared("2026-12-14T06:00:00Z");
    store.closeContainer(useSessionContainerStore.getState().activeContainerId);
    store.addContainer();
    const created = useSessionContainerStore.getState().activeContainerId;

    handlers.committed();

    expect(useSessionContainerStore.getState().activeContainerId).toBe(created);
    expect(useSessionContainerStore.getState().containers).toHaveLength(2);
  });

  it.each(["commit", "rollback"])(
    "preserves imports between command and clear event on %s",
    (result) => {
      const client = new QueryClient();
      renderHook(() => useSessionEvents(), { wrapper: createWrapper(client) });
      const handlers = latestHandlers();
      const store = useSessionContainerStore.getState();
      const old = buildSummary("imported-har-old");
      const recent = buildSummary("imported-har-recent");
      upsertImportedSessions([buildDetail(old)]);
      store.seedSessions([old]);
      const cutoff = currentImportRevision();
      store.addContainer();
      upsertImportedSessions([buildDetail(recent)]);
      store.upsertSummary(recent);
      client.setQueryData(SESSIONS_QUERY_KEY, [old, recent]);
      client.setQueryData([SESSION_DETAIL_QUERY_KEY, recent.id], buildDetail(recent));

      handlers.cleared("2026-12-14T06:00:00Z", cutoff);
      if (result === "commit") handlers.committed();
      else handlers.restored([]);

      expect(useSessionContainerStore.getState().activeSessionIds).toEqual([recent.id]);
      expect(getImportedSessionDetail(recent.id)).toEqual(buildDetail(recent));
      expect(client.getQueryData([SESSION_DETAIL_QUERY_KEY, recent.id])).toEqual(
        buildDetail(recent),
      );
      expect(client.getQueryData(SESSIONS_QUERY_KEY)).toEqual(
        result === "commit" ? [recent] : [old, recent],
      );
    },
  );

  it("keeps previously closed rows global when rollback also restores buffered captures", () => {
    const client = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(client) });
    const handlers = latestHandlers();
    const store = useSessionContainerStore.getState();
    const kept = buildSummary("kept");
    const closed = buildSummary("closed");
    const buffered = buildSummary("buffered");
    store.seedSessions([kept]);
    store.addContainer();
    store.upsertSummary(closed);
    store.closeContainer(useSessionContainerStore.getState().activeContainerId);
    handlers.upsert(buffered);
    // A list read can include the new row before the 100ms event flush.
    client.setQueryData(SESSIONS_QUERY_KEY, [kept, closed, buffered]);

    handlers.cleared("2026-12-14T06:00:00Z");
    handlers.restored([kept, closed, buffered]);

    expect(useSessionContainerStore.getState().activeSessionIds).toEqual(["kept", "buffered"]);
    expect(client.getQueryData(SESSIONS_QUERY_KEY)).toEqual([kept, closed, buffered]);
    store.upsertSummary(closed);
    expect(useSessionContainerStore.getState().activeSessionIds).toEqual(["kept", "buffered"]);
    store.removeSummary(closed.id);
    expect(useSessionContainerStore.getState().closedSessionIds.has(closed.id)).toBe(false);
  });

  it("does not move closed-tab rows into another tab when a clear fails", () => {
    const client = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(client) });
    const handlers = latestHandlers();
    const store = useSessionContainerStore.getState();
    const kept = buildSummary("kept");
    const closed = buildSummary("closed");
    const buffered = buildSummary("buffered");
    store.seedSessions([kept]);
    store.addContainer();
    store.upsertSummary(closed);
    handlers.upsert(buffered);
    handlers.cleared("2026-12-14T06:00:00Z");
    store.closeContainer(useSessionContainerStore.getState().activeContainerId);

    handlers.restored([kept, closed, buffered]);

    expect(useSessionContainerStore.getState().activeSessionIds).toEqual(["kept", "buffered"]);
    expect(client.getQueryData(SESSIONS_QUERY_KEY)).toEqual([kept, closed, buffered]);
  });

  it("returns a restored encrypted tunnel to its original container", async () => {
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(new QueryClient()) });
    const handlers = latestHandlers();
    const store = useSessionContainerStore.getState();
    const tunnel = buildTunnel();
    store.upsertEncryptedTunnel(tunnel);
    store.addContainer();

    handlers.cleared("2026-12-14T06:00:00Z");
    handlers.restored([]);
    await emitEncryptedUpsert(tunnel);

    expect(useSessionContainerStore.getState().activeEncryptedTunnels).toEqual([]);
    store.selectContainer(store.activeContainerId);
    expect(useSessionContainerStore.getState().activeEncryptedTunnels).toEqual([tunnel]);
  });

  it("commits an Agent clear without removing a later import or completion", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();
    const store = useSessionContainerStore.getState();
    const old = buildSummary("imported-har-old");
    const added = buildSummary("imported-har-new");
    store.seedSessions([old]);
    upsertImportedSessions([buildDetail(old)]);
    handlers.completed({ sessionId: "old", sequence: 8 });

    handlers.cleared("2026-12-14T06:00:00Z");
    upsertImportedSessions([buildDetail(added)]);
    store.upsertSummary(added);
    handlers.completed({ sessionId: "new", sequence: 9 });
    handlers.committed();

    expect(getImportedSessionDetail(old.id)).toBeUndefined();
    expect(getImportedSessionDetail(added.id)?.id).toBe(added.id);
    expect(useSessionContainerStore.getState().activeSessionIds).toEqual([added.id]);
    await waitFor(() => expect(useSessionCompletionStore.getState().sequenceFor("new")).toBe(9));
    expect(useSessionCompletionStore.getState().sequenceFor("old")).toBeUndefined();
  });

  it("clears a delayed pre-clear list response and stale insights on clear", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    queryClient.setQueryData(["insights", ["s-old"], "", null, []], { totalRequests: 7 });
    let resolveList!: (sessions: SessionSummary[]) => void;
    const pendingList = queryClient.fetchQuery({
      queryKey: SESSIONS_QUERY_KEY,
      queryFn: () =>
        new Promise<SessionSummary[]>((resolve) => {
          resolveList = resolve;
        }),
    });
    pendingList.catch(() => undefined);
    await waitFor(() => expect(resolveList).toBeDefined());

    useSessionContainerStore.getState().seedSessions([buildSummary("s-old")]);
    queryClient.setQueryData(SESSIONS_QUERY_KEY, [buildSummary("s-old")]);

    handlers.cleared("2026-12-14T06:00:00.000Z");

    expect(useSessionContainerStore.getState().activeSessionIds).toEqual([]);
    expect(queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY)).toEqual([]);
    expect(queryClient.getQueryCache().findAll({ queryKey: ["insights"] })).toHaveLength(0);

    // The response was issued before the clear; it must not resurrect the list.
    resolveList([buildSummary("s-old"), buildSummary("s-also-old")]);
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(useSessionContainerStore.getState().activeSessionIds).toEqual([]);
    expect(queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY)).toEqual([]);
  });

  it("invalidates insights and cancels a delayed list when sessions are removed", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    const sDelete = buildSummary("s-delete");
    const sKeep = buildSummary("s-keep");
    useSessionContainerStore.getState().seedSessions([sDelete, sKeep]);
    queryClient.setQueryData(SESSIONS_QUERY_KEY, [sDelete, sKeep]);
    queryClient.setQueryData(["insights", ["s-delete", "s-keep"], "", null, []], {
      totalRequests: 2,
    });

    let resolveList!: (sessions: SessionSummary[]) => void;
    const pendingList = queryClient.fetchQuery({
      queryKey: ["sessions"],
      queryFn: () =>
        new Promise<SessionSummary[]>((resolve) => {
          resolveList = resolve;
        }),
    });
    pendingList.catch(() => undefined);
    await waitFor(() => expect(resolveList).toBeDefined());

    handlers.removed(["s-delete"]);

    expect(useSessionContainerStore.getState().activeSessionIds).toEqual(["s-keep"]);
    expect(queryClient.getQueryCache().findAll({ queryKey: ["insights"] })).toHaveLength(0);

    resolveList([sDelete, sKeep]);
    await new Promise((resolve) => setTimeout(resolve, 0));

    const cached = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
    expect(cached.map((session) => session.id)).toEqual(["s-keep"]);
  });

  it("keeps the list generation and in-flight list intact for a buffered retention eviction", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    const sEvict = buildSummary("s-evict");
    const generationBefore = getSessionsListGeneration();
    const cancelSpy = vi.spyOn(queryClient, "cancelQueries");
    useSessionContainerStore.getState().seedSessions([sEvict]);
    queryClient.setQueryData(SESSIONS_QUERY_KEY, [sEvict]);
    queryClient.setQueryData(["insights", ["s-evict"], "", null, []], { totalRequests: 1 });

    let resolveList!: (sessions: SessionSummary[]) => void;
    const pendingList = queryClient.fetchQuery({
      queryKey: SESSIONS_QUERY_KEY,
      queryFn: () =>
        new Promise<SessionSummary[]>((resolve) => {
          resolveList = resolve;
        }),
    });
    pendingList.catch(() => undefined);
    await waitFor(() => expect(resolveList).toBeDefined());

    // A retention eviction is coalesced into the 100ms flush and must not
    // advance the list generation or cancel the in-flight list request; the
    // registered tombstone filters the evicted id from that response instead.
    handlers.remove("s-evict");

    expect(getSessionsListGeneration()).toBe(generationBefore);
    expect(
      cancelSpy.mock.calls.some(
        ([filters]) =>
          JSON.stringify((filters as { queryKey?: unknown } | undefined)?.queryKey) ===
          JSON.stringify(["sessions"]),
      ),
    ).toBe(false);
    expect(queryClient.getQueryCache().findAll({ queryKey: ["insights"] })).toHaveLength(0);
    expect(queryClient.getQueryState(SESSIONS_QUERY_KEY)?.fetchStatus).toBe("fetching");

    resolveList([sEvict]);
    await new Promise((resolve) => setTimeout(resolve, 0));

    await waitFor(() => {
      expect(useSessionContainerStore.getState().activeSessionIds).toEqual([]);
    });
    expect(queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY)).toEqual([]);
    expect(getSessionsListGeneration()).toBe(generationBefore);
  });

  // Once the backend summary cap is reached every captured request evicts the
  // oldest session with its own session-remove event. Applying each remove
  // immediately copied the whole store and re-rendered the Sessions page per
  // event; under sustained capture the WebView fell behind and its memory grew
  // until macOS paused the app. A burst must cost one store update per flush.
  it("coalesces a burst of evictions and upserts into one update per flush", async () => {
    const queryClient = new QueryClient();
    renderHook(() => useSessionEvents(), { wrapper: createWrapper(queryClient) });
    const handlers = latestHandlers();

    const initial = Array.from({ length: 200 }, (_, index) => buildSummary(`s-${index}`));
    useSessionContainerStore.getState().seedSessions(initial);
    queryClient.setQueryData(SESSIONS_QUERY_KEY, initial);
    queryClient.setQueryData([SESSION_DETAIL_QUERY_KEY, "s-0"], buildDetail(initial[0]!));

    let storeUpdates = 0;
    const unsubscribe = useSessionContainerStore.subscribe(() => {
      storeUpdates += 1;
    });
    const setQueryDataSpy = vi.spyOn(queryClient, "setQueryData");

    for (let index = 0; index < 50; index += 1) {
      handlers.remove(`s-${index}`);
      handlers.upsert(buildSummary(`s-${200 + index}`));
    }

    await waitFor(() => {
      expect(useSessionContainerStore.getState().activeSessionIds).toContain("s-249");
    });
    unsubscribe();

    const ids = useSessionContainerStore.getState().activeSessionIds;
    expect(ids).toHaveLength(200);
    expect(ids[0]).toBe("s-50");
    expect(ids).not.toContain("s-0");
    const sessions = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
    expect(sessions.map((session) => session.id)).toEqual(ids);
    expect(queryClient.getQueryData([SESSION_DETAIL_QUERY_KEY, "s-0"])).toBeUndefined();

    expect(storeUpdates).toBeLessThanOrEqual(2);
    const sessionListWrites = setQueryDataSpy.mock.calls.filter(
      ([key]) => JSON.stringify(key) === JSON.stringify(SESSIONS_QUERY_KEY),
    );
    expect(sessionListWrites.length).toBeLessThanOrEqual(2);
  });

  it("flushes encrypted tunnel upserts into the container store", async () => {
    const wrapper = createWrapper(new QueryClient());
    renderHook(() => useSessionEvents(), { wrapper });

    await emitEncryptedUpsert(buildTunnel());
    expect(useSessionContainerStore.getState().activeEncryptedTunnels).toHaveLength(1);

    await emitEncryptedUpsert(
      buildTunnel({
        status: "completed",
        sentBytes: 42,
        lastActivityAt: "2026-12-14T05:59:41.000Z",
      }),
    );
    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toMatchObject({
      sentBytes: 42,
      status: "completed",
    });
  });

  it("coalesces encrypted tunnel events in one flush into one store update", async () => {
    const wrapper = createWrapper(new QueryClient());
    renderHook(() => useSessionEvents(), { wrapper });
    const handlers = latestHandlers();
    let storeUpdates = 0;
    const unsubscribe = useSessionContainerStore.subscribe(() => {
      storeUpdates += 1;
    });

    act(() => {
      handlers.encryptedUpsert(
        buildTunnel({ id: "batch-1", lastActivityAt: "2026-12-14T05:59:39.000Z" }),
      );
      handlers.encryptedUpsert(
        buildTunnel({
          id: "batch-1",
          status: "completed",
          sentBytes: 42,
          lastActivityAt: "2026-12-14T05:59:41.000Z",
        }),
      );
      handlers.encryptedUpsert(
        buildTunnel({ id: "batch-2", lastActivityAt: "2026-12-14T05:59:40.000Z" }),
      );
    });

    await waitFor(() => {
      expect(useSessionContainerStore.getState().encryptedTunnelById["batch-1"]?.status).toBe(
        "completed",
      );
      expect(useSessionContainerStore.getState().encryptedTunnelById["batch-2"]).toBeDefined();
    });
    unsubscribe();

    expect(storeUpdates).toBe(1);
  });

  it("mirrors retention removals and ignores later snapshots for removed tunnels", async () => {
    const wrapper = createWrapper(new QueryClient());
    renderHook(() => useSessionEvents(), { wrapper });
    const handlers = latestHandlers();

    await emitEncryptedUpsert(buildTunnel());
    handlers.encryptedRemoved(["tunnel-1"]);
    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toBeUndefined();

    // Clear the pending buffer window, then a late snapshot must stay gone.
    await new Promise((resolve) => setTimeout(resolve, 150));
    handlers.encryptedUpsert(buildTunnel({ sentBytes: 1 }));
    await new Promise((resolve) => setTimeout(resolve, 150));

    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toBeUndefined();
  });

  it("clears encrypted tunnels with sessions and restores them on a failed clear", async () => {
    const wrapper = createWrapper(new QueryClient());
    renderHook(() => useSessionEvents(), { wrapper });
    const handlers = latestHandlers();

    await emitEncryptedUpsert(buildTunnel());
    handlers.cleared("2026-12-14T06:00:00.000Z");
    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toBeUndefined();

    // A failed clear re-emits the tunnel snapshot right after sessions-restored;
    // its optimistic tombstone must have been dropped by then.
    handlers.restored([]);
    await emitEncryptedUpsert(buildTunnel());
    expect(useSessionContainerStore.getState().encryptedTunnelById["tunnel-1"]).toBeDefined();
  });

  it("uses the backend clear cutoff instead of the local event receipt time", async () => {
    const wrapper = createWrapper(new QueryClient());
    renderHook(() => useSessionEvents(), { wrapper });
    const handlers = latestHandlers();

    const cutoff = "2026-12-14T06:00:00.000Z";
    handlers.cleared(cutoff);
    expect(useSessionContainerStore.getState().encryptedTunnelCutoff).toBe(cutoff);

    handlers.encryptedUpsert(
      buildTunnel({
        id: "never-seen",
        startedAt: "2026-12-14T05:59:59.999Z",
        lastActivityAt: "2026-12-14T06:00:00.000Z",
      }),
    );
    handlers.encryptedUpsert(
      buildTunnel({
        id: "started-after-clear",
        startedAt: cutoff,
        lastActivityAt: cutoff,
      }),
    );

    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(useSessionContainerStore.getState().encryptedTunnelById["never-seen"]).toBeUndefined();
    expect(
      useSessionContainerStore.getState().encryptedTunnelById["started-after-clear"],
    ).toBeDefined();
  });

  it("keeps post-cutoff tunnels that reach the UI before the clear event", async () => {
    const wrapper = createWrapper(new QueryClient());
    renderHook(() => useSessionEvents(), { wrapper });
    const handlers = latestHandlers();
    const cutoff = "2026-12-14T06:00:00.000Z";

    await emitEncryptedUpsert(buildTunnel({ id: "cleared-tunnel" }));
    await emitEncryptedUpsert(
      buildTunnel({
        id: "new-in-store",
        startedAt: cutoff,
        lastActivityAt: cutoff,
        status: "completed",
        sentBytes: 42,
      }),
    );
    handlers.encryptedUpsert(
      buildTunnel({
        id: "new-in-buffer",
        startedAt: cutoff,
        lastActivityAt: cutoff,
      }),
    );

    handlers.cleared(cutoff);

    expect(
      useSessionContainerStore.getState().encryptedTunnelById["cleared-tunnel"],
    ).toBeUndefined();
    expect(useSessionContainerStore.getState().encryptedTunnelById["new-in-store"]).toMatchObject({
      status: "completed",
      sentBytes: 42,
    });

    await waitFor(() => {
      expect(
        useSessionContainerStore.getState().encryptedTunnelById["new-in-buffer"],
      ).toBeDefined();
    });
  });

  it("rolls back to the previous cutoff and keeps older tombstones after a failed clear", async () => {
    const wrapper = createWrapper(new QueryClient());
    renderHook(() => useSessionEvents(), { wrapper });
    const handlers = latestHandlers();
    const earlierCutoff = "2026-12-14T06:00:00.000Z";
    const failedClearCutoff = "2026-12-14T06:05:00.000Z";

    handlers.cleared(earlierCutoff);
    useSessionContainerStore.getState().rememberRemovedEncryptedTunnels(["evicted-earlier"]);
    handlers.cleared(failedClearCutoff);
    handlers.restored([]);

    expect(useSessionContainerStore.getState().encryptedTunnelCutoff).toBe(earlierCutoff);
    expect(useSessionContainerStore.getState().removedEncryptedTunnelIds).toContain(
      "evicted-earlier",
    );

    handlers.encryptedUpsert(
      buildTunnel({
        id: "from-an-older-generation",
        startedAt: "2026-12-14T05:59:59.000Z",
        lastActivityAt: "2026-12-14T06:00:00.000Z",
      }),
    );
    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(
      useSessionContainerStore.getState().encryptedTunnelById["from-an-older-generation"],
    ).toBeUndefined();
  });
});
