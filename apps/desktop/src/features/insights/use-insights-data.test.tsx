import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { InsightsResult, SessionSummary } from "@aiproxy/shared-types";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "@/i18n";
import { useAppPreferencesStore } from "@/app/store/app-preferences.store";

import { useSessionContainerStore } from "@/features/sessions/session-container.store";

import { useInsightsFilterStore } from "./insights-filter.store";
import { useInsightsData } from "./use-insights-data";

const mockInvokeGetInsights = vi.hoisted(() => vi.fn());

vi.mock("@/services/commands/sessions", () => ({
  invokeGetInsights: mockInvokeGetInsights,
}));

function makeSummary(id: string, statusCode = 200): SessionSummary {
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
  };
}

function makeResult(totalRequests: number): InsightsResult {
  return {
    totalRequests,
    totalErrors: 1,
    errorRate: 0.25,
    avgDurationMs: 120,
    p50DurationMs: 100,
    p95DurationMs: 200,
    p99DurationMs: 250,
    totalBytes: 2048,
    byHost: [
      {
        host: "api.example.com",
        requestCount: totalRequests,
        errorCount: 1,
        avgDurationMs: 120,
        p95DurationMs: 200,
        totalBytes: 2048,
      },
    ],
    byStatusCode: [{ statusCode: 200, count: totalRequests }],
    byMethod: [{ method: "GET", count: totalRequests }],
    slowRequests: [],
    largestRequests: [],
  };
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
  mockInvokeGetInsights.mockReset();
  useSessionContainerStore.getState().clearSessions();
  useInsightsFilterStore.getState().resetFilters();
  const summaries = [makeSummary("s1"), makeSummary("s2", 500)];
  useSessionContainerStore.setState({
    activeSessionIds: summaries.map((summary) => summary.id),
    activeSessionSummaries: summaries,
  });
});

afterEach(() => {
  vi.useRealTimers();
});

describe("useInsightsData cleared session set", () => {
  it("forces an empty result as soon as the active session set is cleared", async () => {
    mockInvokeGetInsights.mockResolvedValue(makeResult(3));
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await waitFor(() => {
      expect(result.current.data.totalRequests).toBe(3);
    });

    act(() => {
      useSessionContainerStore.getState().clearSessions();
    });

    expect(result.current.data.totalRequests).toBe(0);
    expect(result.current.data.totalErrors).toBe(0);
    expect(result.current.data.byHost).toEqual([]);
    expect(result.current.data.byMethod).toEqual([]);
    expect(result.current.data.slowRequests).toEqual([]);
  });

  it("keeps the empty result after debounce while the disabled query retains previous data", async () => {
    vi.useFakeTimers();
    mockInvokeGetInsights.mockResolvedValue(makeResult(4));
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });
    expect(result.current.data.totalRequests).toBe(4);

    act(() => {
      useSessionContainerStore.getState().clearSessions();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5200);
    });

    // The debounced ids have now settled to [], so the query is disabled and
    // keepPreviousData still holds the old backend result; it must be ignored.
    expect(result.current.data.totalRequests).toBe(0);
    expect(result.current.data.byHost).toEqual([]);
    expect(mockInvokeGetInsights).toHaveBeenCalledTimes(1);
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
    mockInvokeGetInsights.mockResolvedValue(makeResult(2));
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
    mockInvokeGetInsights.mockResolvedValue(makeResult(2));
    const { result } = renderHook(() => useInsightsData(), {
      wrapper: createWrapper(createClient()),
    });

    await act(async () => {
      await result.current.handleCopyHost("api.example.com");
    });

    expect(result.current.snackbarMessage).toBe("Copy failed");
  });

  it("reports a copy failure when the clipboard write rejects", async () => {
    mockInvokeGetInsights.mockResolvedValue(makeResult(2));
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
