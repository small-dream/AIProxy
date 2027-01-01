import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { SessionSummary } from "@aiproxy/shared-types";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "@/i18n";
import { useAppPreferencesStore } from "@/app/store/app-preferences.store";

import { useSessionContainerStore } from "@/features/sessions/session-container.store";

import { useInsightsFilterStore } from "./insights-filter.store";
import { useInsightsData } from "./use-insights-data";

function makeSummary(
  id: string,
  statusCode = 200,
  overrides: Partial<SessionSummary> = {},
): SessionSummary {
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
    statusCode,
    url: `https://api.example.com/${id}`,
    ...overrides,
  };
}

function setVisibleSessions(summaries: SessionSummary[]) {
  useSessionContainerStore.getState().setActiveSessionIds(summaries.map((summary) => summary.id));
  useSessionContainerStore.getState().setActiveSessionSummaries(summaries);
}

function makeHarSummary(id: string, statusCode: number): SessionSummary {
  return makeSummary(`imported-har-${id}`, statusCode, {
    host: "har.example.com",
    url: `https://har.example.com/${id}`,
  });
}

function createClient() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

function createWrapper(queryClient: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return (
      <QueryClientProvider client={queryClient}>
        <MemoryRouter>
          <I18nProvider>{children}</I18nProvider>
        </MemoryRouter>
      </QueryClientProvider>
    );
  };
}

beforeEach(() => {
  useSessionContainerStore.getState().clearSessions();
  useInsightsFilterStore.getState().resetFilters();
  setVisibleSessions([makeSummary("s1"), makeSummary("s2", 500)]);
});

afterEach(() => {
  vi.useRealTimers();
});

describe("useInsightsData visible sessions", () => {
  it("forces an empty result as soon as the active session set is cleared", async () => {
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await waitFor(() => {
      expect(result.current.data.totalRequests).toBe(2);
    });
    expect(result.current.data.totalErrors).toBe(1);

    act(() => {
      useSessionContainerStore.getState().clearSessions();
    });

    expect(result.current.data.totalRequests).toBe(0);
    expect(result.current.data.totalErrors).toBe(0);
    expect(result.current.data.byHost).toEqual([]);
    expect(result.current.data.byMethod).toEqual([]);
    expect(result.current.data.slowRequests).toEqual([]);
  });

  it("keeps the empty result after clearing, even after the old backend window elapses", async () => {
    vi.useFakeTimers();
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    expect(result.current.data.totalRequests).toBe(2);

    act(() => {
      useSessionContainerStore.getState().clearSessions();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5200);
    });

    expect(result.current.data.totalRequests).toBe(0);
    expect(result.current.data.byHost).toEqual([]);
  });

  it("updates statistics when the same session id moves from pending to terminal", async () => {
    setVisibleSessions([makeSummary("s1", 0)]);
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await waitFor(() => {
      expect(result.current.data.totalRequests).toBe(1);
    });
    expect(result.current.data.totalErrors).toBe(0);

    act(() => {
      useSessionContainerStore.getState().setActiveSessionSummaries([makeSummary("s1", 500)]);
    });

    await waitFor(() => {
      expect(result.current.data.totalErrors).toBe(1);
    });
    expect(result.current.data.totalRequests).toBe(1);
    expect(result.current.data.byStatusCode).toEqual([{ statusCode: 500, count: 1 }]);
  });

  it("keeps a failed terminal-write summary in stats after the old five-second backend window", async () => {
    vi.useFakeTimers();
    setVisibleSessions([makeSummary("s1", 0), makeSummary("s2", 500)]);
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
    expect(result.current.data.totalErrors).toBe(1);

    act(() => {
      setVisibleSessions([makeSummary("s1", 500), makeSummary("s2", 500)]);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5200);
    });

    expect(result.current.data.totalRequests).toBe(2);
    expect(result.current.data.totalErrors).toBe(2);
  });

  it("recomputes slow-request order when startedAt changes for the same id", async () => {
    setVisibleSessions([
      makeSummary("a", 200, { durationMs: 100, startedAt: "2026-06-08T00:00:01.000Z" }),
      makeSummary("b", 200, { durationMs: 100, startedAt: "2026-06-08T00:00:03.000Z" }),
    ]);
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await waitFor(() => {
      expect(result.current.data.slowRequests.map((request) => request.sessionId)).toEqual([
        "b",
        "a",
      ]);
    });

    act(() => {
      setVisibleSessions([
        makeSummary("a", 200, { durationMs: 100, startedAt: "2026-06-08T00:00:05.000Z" }),
        makeSummary("b", 200, { durationMs: 100, startedAt: "2026-06-08T00:00:03.000Z" }),
      ]);
    });

    await waitFor(() => {
      expect(result.current.data.slowRequests.map((request) => request.sessionId)).toEqual([
        "a",
        "b",
      ]);
    });
  });

  it("counts frontend-only HAR imports and removes them when evicted from the visible set", async () => {
    const captured = Array.from({ length: 10 }, (_, index) =>
      makeSummary(`cap-${index}`, index === 0 ? 500 : 200),
    );
    const har = [
      makeHarSummary("1", 200),
      makeHarSummary("2", 500),
      makeHarSummary("3", 500),
      makeHarSummary("4", 200),
      makeHarSummary("5", 200),
    ];
    setVisibleSessions([...captured, ...har]);

    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await waitFor(() => {
      expect(result.current.data.totalRequests).toBe(15);
    });
    expect(result.current.data.totalErrors).toBe(3);

    act(() => {
      setVisibleSessions([...captured, ...har.slice(0, 4)]);
    });

    await waitFor(() => {
      expect(result.current.data.totalRequests).toBe(14);
    });
    expect(result.current.data.totalErrors).toBe(3);
  });

  it("computes stats for HAR-only session sets that never reach the backend", async () => {
    const har = [
      makeHarSummary("1", 200),
      makeHarSummary("2", 500),
      makeHarSummary("3", 500),
      makeHarSummary("4", 200),
      makeHarSummary("5", 200),
    ];
    setVisibleSessions(har);

    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await waitFor(() => {
      expect(result.current.data.totalRequests).toBe(5);
    });
    expect(result.current.data.totalErrors).toBe(2);
  });

  it("aggregates the full 15,000-session visible cap", async () => {
    setVisibleSessions(
      Array.from({ length: 15000 }, (_, index) =>
        makeSummary(`cap-${index}`, index % 100 === 0 ? 500 : 200),
      ),
    );
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await waitFor(() => {
      expect(result.current.data.totalRequests).toBe(15000);
    });
    expect(result.current.data.totalErrors).toBe(150);
  });
});

describe("useInsightsData host copy", () => {
  function stubClipboard(value: unknown) {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value,
    });
  }

  function removeClipboard() {
    // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
    delete navigator.clipboard;
  }

  beforeEach(() => {
    useAppPreferencesStore.getState().setLanguagePreference("en");
    removeClipboard();
  });

  afterEach(() => {
    useAppPreferencesStore.getState().setLanguagePreference("system");
    removeClipboard();
  });

  it("copies the host and reports success only after the write resolves", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard({ writeText });
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await act(async () => {
      await result.current.handleCopyHost("api.example.com");
    });

    expect(writeText).toHaveBeenCalledWith("api.example.com");
    expect(result.current.snackbarMessage).toBe("Copied to clipboard");
  });

  it("reports a copy failure instead of success when the Clipboard API is missing", async () => {
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await act(async () => {
      await result.current.handleCopyHost("api.example.com");
    });

    expect(result.current.snackbarMessage).toBe("Copy failed");
  });

  it("reports a copy failure when the clipboard write rejects", async () => {
    stubClipboard({ writeText: vi.fn().mockRejectedValue(new Error("document not focused")) });
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await act(async () => {
      await result.current.handleCopyHost("api.example.com");
    });

    expect(result.current.snackbarMessage).toBe("Copy failed");
  });
});
