import { QueryClient } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { useEffect } from "react";
import { beforeEach, describe, expect, it } from "vitest";

import { I18nProvider } from "@/i18n";

import {
  clearImportedSessions,
  getImportedSessionDetail,
  hasImportedSession,
} from "./imported-sessions.store";
import { SESSIONS_QUERY_KEY } from "./session-cache.helpers";
import { useSessionContainerStore } from "./session-container.store";
import { useSessionImportExport, type SessionImportExportState } from "./use-session-import-export";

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
