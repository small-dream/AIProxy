import { QueryClient } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { useEffect } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "@/i18n";

import {
  clearImportedSessions,
  getImportedSessionDetail,
  hasImportedSession,
} from "./imported-sessions.store";
import { SESSIONS_QUERY_KEY } from "./session-cache.helpers";
import { useSessionContainerStore } from "./session-container.store";
import { useSessionImportExport, type SessionImportExportState } from "./use-session-import-export";

const exportCommandMocks = vi.hoisted(() => ({
  getSessionDetail: vi.fn(),
  getSessionDetailContent: vi.fn(),
  isCapturedSessionNotFoundError: vi.fn(
    (error: unknown) => (error as { code?: string } | null)?.code === "SESSION_NOT_FOUND",
  ),
}));

vi.mock("@/services/commands/sessions", () => exportCommandMocks);

const downloadMocks = vi.hoisted(() => ({
  downloadTextFile: vi.fn(),
}));

vi.mock("@/lib/download", () => downloadMocks);

function buildDetail(index: number): SessionDetail {
  const id = `har-${String(index).padStart(3, "0")}`;
  const summary: SessionSummary = {
    id,
    method: "GET",
    host: "import.example.com",
    path: `/${id}`,
    protocol: "http",
    scheme: "https",
    httpVersion: "1.1",
    transportProtocol: "tcp",
    applicationProtocol: "http",
    startedAt: "2026-06-08T00:00:00.000Z",
    finishedAt: "2026-06-08T00:00:01.000Z",
    durationMs: 100,
    sizeBytes: 1024,
    statusCode: 200,
    url: `https://import.example.com/${id}`,
  };

  return {
    cookies: [],
    id,
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    summary,
  };
}

function buildCapturedSummary(id: string): SessionSummary {
  return {
    ...buildDetail(0).summary,
    id,
    path: `/${id}`,
    url: `https://api.example.com/${id}`,
  };
}

interface HarnessProps {
  apiRef: { current: SessionImportExportState | null };
  queryClient: QueryClient;
  overrideSelection?: boolean;
}

function ImportHarness({ apiRef, queryClient, overrideSelection = true }: HarnessProps) {
  const activeSessionSummaries = useSessionContainerStore((state) => state.activeSessionSummaries);
  const selectedSessionId = useSessionContainerStore(
    (state) =>
      state.containers.find((container) => container.id === state.activeContainerId)
        ?.selectedSessionId ?? null,
  );

  const state = useSessionImportExport({
    queryClient,
    visibleSessions: activeSessionSummaries,
    onImportComplete: (details) => {
      for (const detail of details) {
        useSessionContainerStore.getState().upsertSummary(detail.summary);
      }
      if (overrideSelection && details[0]?.id) {
        useSessionContainerStore.getState().updateActiveContainer((container) => ({
          ...container,
          selectedSessionId: details[0]!.id,
        }));
      }
    },
  });
  useEffect(() => {
    apiRef.current = state;
  });

  return (
    <div>
      <span data-testid="selected-session">{selectedSessionId ?? "none"}</span>
      <ul>
        {activeSessionSummaries.map((summary) => (
          <li data-testid="session-row" key={summary.id}>
            {summary.id}
          </li>
        ))}
      </ul>
    </div>
  );
}

function renderHarness(queryClient: QueryClient, overrideSelection = true) {
  const apiRef: { current: SessionImportExportState | null } = { current: null };
  render(
    <I18nProvider>
      <ImportHarness
        apiRef={apiRef}
        overrideSelection={overrideSelection}
        queryClient={queryClient}
      />
    </I18nProvider>,
  );
  return apiRef;
}

beforeEach(() => {
  clearImportedSessions();
  useSessionContainerStore.getState().clearSessions();
  useSessionContainerStore.getState().init();
  exportCommandMocks.getSessionDetail.mockReset();
  exportCommandMocks.getSessionDetailContent.mockReset();
  downloadMocks.downloadTextFile.mockReset().mockResolvedValue(undefined);
});

describe("HAR import derived cache consistency", () => {
  it("removes the oldest 20 of 120 batched entries from store, DOM and query cache", () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    queryClient.setQueryData(["insights", ["old"], "", null, []], { totalRequests: 9 });
    const apiRef = renderHarness(queryClient);

    const firstBatch = Array.from({ length: 60 }, (_, index) => buildDetail(index + 1));
    const secondBatch = Array.from({ length: 60 }, (_, index) => buildDetail(index + 61));

    act(() => {
      apiRef.current!.handleImportSessions(firstBatch);
    });
    expect(useSessionContainerStore.getState().activeSessionIds).toHaveLength(60);
    expect(screen.getAllByTestId("session-row")).toHaveLength(60);

    act(() => {
      apiRef.current!.handleImportSessions(secondBatch);
    });

    const expectedIds = Array.from(
      { length: 100 },
      (_, index) => `har-${String(index + 21).padStart(3, "0")}`,
    );
    const state = useSessionContainerStore.getState();
    expect(state.activeSessionIds).toEqual(expectedIds);
    expect(Object.keys(state.sessionSummaryById).sort()).toEqual([...expectedIds].sort());
    expect(state.sessionSummaryById["har-001"]).toBeUndefined();
    expect(state.sessionSummaryById["har-020"]).toBeUndefined();
    expect(state.sessionSummaryById["har-021"]).toBeDefined();

    const rows = screen.getAllByTestId("session-row");
    expect(rows.map((row) => row.textContent)).toEqual(expectedIds);
    const cached = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
    expect(cached.map((summary) => summary.id)).toEqual(expectedIds);
    for (let index = 1; index <= 20; index += 1) {
      const evictedId = `har-${String(index).padStart(3, "0")}`;
      expect(screen.queryByText(evictedId)).not.toBeInTheDocument();
      expect(getImportedSessionDetail(evictedId)).toBeUndefined();
      expect(hasImportedSession(evictedId)).toBe(false);
      expect(cached.some((summary) => summary.id === evictedId)).toBe(false);
      expect(queryClient.getQueryData(["session-detail", evictedId])).toBeUndefined();
    }

    expect(queryClient.getQueryData(["session-detail", "har-021"])).toBeDefined();
    expect(queryClient.getQueryCache().findAll({ queryKey: ["insights"] })).toHaveLength(0);
    expect(screen.getByTestId("selected-session")).toHaveTextContent("har-061");
  });

  it("clears evicted sessions from the store selection even without a page override", () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const apiRef = renderHarness(queryClient, false);
    const firstBatch = Array.from({ length: 60 }, (_, index) => buildDetail(index + 1));
    const secondBatch = Array.from({ length: 60 }, (_, index) => buildDetail(index + 61));

    act(() => {
      apiRef.current!.handleImportSessions(firstBatch);
    });
    act(() => {
      useSessionContainerStore.getState().updateActiveContainer((container) => ({
        ...container,
        selectedSessionId: "har-001",
      }));
    });
    expect(screen.getByTestId("selected-session")).toHaveTextContent("har-001");

    act(() => {
      apiRef.current!.handleImportSessions(secondBatch);
    });

    const selected = screen.getByTestId("selected-session").textContent;
    expect(selected).not.toBe("har-001");
    expect(selected).toBe("har-021");
    expect(useSessionContainerStore.getState().activeSessionIds).not.toContain("har-001");
  });

  it("cancels a delayed pre-import list snapshot so it cannot overwrite imported sessions", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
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

    const apiRef = renderHarness(queryClient);
    act(() => {
      apiRef.current!.handleImportSessions([buildDetail(1), buildDetail(2)]);
    });

    // The request started before the import; its old snapshot must be ignored.
    act(() => {
      resolveList([buildCapturedSummary("old-captured")]);
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });

    const cached = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
    expect(cached.map((summary) => summary.id)).toEqual(["har-001", "har-002"]);
    expect(useSessionContainerStore.getState().activeSessionIds).toEqual(["har-001", "har-002"]);
  });
});

describe("HAR export from the sessions page hook", () => {
  it("exports the completed response for an inactive host row after switching selection", async () => {
    const queryClient = new QueryClient();
    const summary = { ...buildCapturedSummary("slow"), host: "api.example.com", sizeBytes: 5 };
    const other = buildCapturedSummary("other");
    const store = useSessionContainerStore.getState();
    store.upsertSummaries([summary, other]);
    store.updateActiveContainer((container) => ({ ...container, selectedSessionId: other.id }));
    // Completion merged the status into the pending detail, but the inspector
    // is now observing another row so the invalidation did not fetch a body.
    const key = ["session-detail", summary.id];
    queryClient.setQueryData(key, { ...buildDetail(0), id: summary.id, summary });
    await queryClient.invalidateQueries({ queryKey: key });
    const responseHeaders = [{ name: "x-result", value: "completed" }];
    exportCommandMocks.getSessionDetail.mockResolvedValueOnce({
      ...buildDetail(0),
      id: summary.id,
      summary,
      responseHeaders,
      responseBody: { textDeferred: true, mimeType: "text/plain", sizeBytes: 5 },
    });
    exportCommandMocks.getSessionDetailContent.mockResolvedValueOnce({
      sessionId: summary.id,
      responseBody: { inlineText: "ready", textDeferred: false },
    });
    const apiRef = renderHarness(queryClient);

    act(() => apiRef.current!.handleExportHost(summary.host));

    await waitFor(() => expect(downloadMocks.downloadTextFile).toHaveBeenCalledOnce());
    const archive = JSON.parse(downloadMocks.downloadTextFile.mock.calls[0]?.[1] as string);
    expect(archive.log.entries).toHaveLength(1);
    expect(archive.log.entries[0].response).toMatchObject({
      status: 200,
      headers: responseHeaders,
      content: { text: "ready" },
    });
    expect(queryClient.getQueryState(key)?.isInvalidated).toBe(true);
  });

  it("does not save an incomplete HAR if refreshing an invalidated detail fails", async () => {
    const queryClient = new QueryClient();
    const summary = buildCapturedSummary("unavailable");
    const key = ["session-detail", summary.id];
    queryClient.setQueryData(key, { ...buildDetail(0), id: summary.id, summary });
    await queryClient.invalidateQueries({ queryKey: key });
    exportCommandMocks.getSessionDetail.mockRejectedValueOnce(new Error("Detail unavailable"));
    const apiRef = renderHarness(queryClient);

    act(() => apiRef.current!.handleExportSession(summary));

    await waitFor(() => expect(apiRef.current!.importSnackbarMessage).toBe("Detail unavailable"));
    expect(downloadMocks.downloadTextFile).not.toHaveBeenCalled();
  });

  it("reuses imported details even if their query cache is invalidated", async () => {
    const queryClient = new QueryClient();
    const imported = buildDetail(1);
    const apiRef = renderHarness(queryClient);
    act(() => apiRef.current!.handleImportSessions([imported]));
    await queryClient.invalidateQueries({ queryKey: ["session-detail", imported.id] });

    act(() => apiRef.current!.handleExportSession(imported.summary));

    await waitFor(() => expect(downloadMocks.downloadTextFile).toHaveBeenCalledOnce());
    expect(exportCommandMocks.getSessionDetail).not.toHaveBeenCalled();
  });

  it("exports without retaining hydrated detail bodies in QueryClient", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    // A pre-existing cached detail must be left exactly as it was.
    queryClient.setQueryData(["session-detail", "api-1"], { id: "api-1", marker: "pre-existing" });

    exportCommandMocks.getSessionDetail.mockImplementation(async (sessionId: string) => ({
      ...buildDetail(0),
      id: sessionId,
      summary: buildCapturedSummary(sessionId),
      requestBody: {
        mimeType: "text/plain",
        sizeBytes: 3,
        textDeferred: true,
        base64Deferred: true,
      },
      responseBody: {
        mimeType: "text/plain",
        sizeBytes: 3,
        textDeferred: true,
        base64Deferred: true,
      },
    }));
    exportCommandMocks.getSessionDetailContent.mockImplementation(
      async (input: { sessionId: string }) => ({
        sessionId: input.sessionId,
        requestBody: { inlineText: "req", textDeferred: false },
        responseBody: { inlineText: "res", textDeferred: false },
      }),
    );

    const apiRef = renderHarness(queryClient);
    act(() => {
      apiRef.current!.handleExportSessions([
        buildCapturedSummary("api-1"),
        buildCapturedSummary("api-2"),
      ]);
    });

    await waitFor(() => {
      expect(downloadMocks.downloadTextFile).toHaveBeenCalledTimes(1);
    });
    const content = downloadMocks.downloadTextFile.mock.calls[0]?.[1] as string;
    const archive = JSON.parse(content);
    expect(archive.log.entries).toHaveLength(2);
    expect(archive.log.entries[0].request.postData).toMatchObject({ text: "req" });
    expect(archive.log.entries[1].response.content).toMatchObject({ text: "res" });

    // Export must not populate the query cache with hydrated bodies (or merge
    // them into an existing cached entry).
    expect(queryClient.getQueryData(["session-detail", "api-1"])).toEqual({
      id: "api-1",
      marker: "pre-existing",
    });
    expect(queryClient.getQueryData(["session-detail", "api-2"])).toBeUndefined();
    expect(queryClient.getQueryCache().findAll({ queryKey: ["session-detail"] })).toHaveLength(1);

    expect(exportCommandMocks.getSessionDetailContent).toHaveBeenCalledTimes(2);
    for (const call of exportCommandMocks.getSessionDetailContent.mock.calls) {
      const request = call[0] as Record<string, unknown>;
      expect(request).not.toHaveProperty("includeRawRequest");
      expect(request).not.toHaveProperty("includeRawResponse");
      expect(request).not.toHaveProperty("includeRequestBodyBase64");
      expect(request).not.toHaveProperty("includeResponseBodyBase64");
    }
  });

  it("reuses an already cached detail (pending frame) without refetching or rewriting it", async () => {
    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const summary: SessionSummary = {
      ...buildCapturedSummary("pending-1"),
      statusCode: 0,
    };
    const cachedDetail: SessionDetail = {
      ...buildDetail(0),
      id: "pending-1",
      summary,
      rawRequest: "POST /pending HTTP/1.1\r\nHost: api.example.com\r\n\r\n",
      requestBody: { inlineText: "draft body", mimeType: "text/plain", sizeBytes: 10 },
    };
    queryClient.setQueryData(["session-detail", "pending-1"], cachedDetail);
    exportCommandMocks.getSessionDetail.mockRejectedValue({ code: "SESSION_NOT_FOUND" });

    const apiRef = renderHarness(queryClient);
    act(() => {
      apiRef.current!.handleExportSessions([summary]);
    });

    await waitFor(() => {
      expect(downloadMocks.downloadTextFile).toHaveBeenCalledTimes(1);
    });
    expect(exportCommandMocks.getSessionDetail).not.toHaveBeenCalled();
    expect(exportCommandMocks.getSessionDetailContent).not.toHaveBeenCalled();
    const archive = JSON.parse(downloadMocks.downloadTextFile.mock.calls[0]?.[1] as string);
    expect(archive.log.entries).toHaveLength(1);
    expect(archive.log.entries[0].request.postData).toMatchObject({ text: "draft body" });
    // The seed is read-only: the cache keeps the exact same detail object.
    expect(queryClient.getQueryData(["session-detail", "pending-1"])).toBe(cachedDetail);
    expect(queryClient.getQueryCache().findAll({ queryKey: ["session-detail"] })).toHaveLength(1);
  });
});
