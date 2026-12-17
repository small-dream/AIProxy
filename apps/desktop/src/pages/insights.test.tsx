import type { SessionSummary } from "@aiproxy/shared-types";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import { useInsightsFilterStore } from "@/features/insights/insights-filter.store";
import { useSessionContainerFilterStore } from "@/features/sessions/session-container.store";
import { invokeGetInsights } from "@/services/commands/sessions";

import { InsightsPage } from "./insights";

const mockNavigate = vi.fn();

vi.mock("react-router-dom", async () => {
  const actual = await vi.importActual<typeof import("react-router-dom")>("react-router-dom");

  return {
    ...actual,
    useNavigate: () => mockNavigate,
  };
});

vi.mock("@/services/commands/sessions", () => ({
  invokeGetInsights: vi.fn(async () => ({
    totalRequests: 0,
    totalErrors: 0,
    errorRate: 0,
    avgDurationMs: 0,
    p50DurationMs: 0,
    p95DurationMs: 0,
    p99DurationMs: 0,
    totalBytes: 0,
    byHost: [],
    byStatusCode: [],
    byMethod: [],
    slowRequests: [],
    largestRequests: [],
  })),
}));

function summary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id: "session-1",
    method: "GET",
    host: "api.example.com",
    path: "/users",
    protocol: "HTTP/1.1",
    startedAt: "2026-05-25T00:00:00.000Z",
    finishedAt: "2026-05-25T00:00:01.000Z",
    durationMs: 100,
    sizeBytes: 128,
    statusCode: 200,
    url: "https://api.example.com/users",
    ...overrides,
  };
}

function renderInsights() {
  return render(
    <AppProviders>
      <InsightsPage />
    </AppProviders>,
  );
}

async function findHostTableCell(host: string) {
  const matches = await screen.findAllByText(host);
  const tableCellMatch = matches.find((match) => match.closest("td"));

  if (!tableCellMatch) {
    throw new Error(`Could not find host table cell for ${host}`);
  }

  return tableCellMatch;
}

beforeEach(() => {
  mockNavigate.mockReset();
  useSessionContainerFilterStore.setState({
    activeSessionIds: ["session-1", "session-2", "session-3"],
    activeSessionSummaries: [
      summary({ id: "session-1", host: "api.example.com", url: "https://api.example.com/users" }),
      summary({
        id: "session-2",
        host: "api.example.com",
        statusCode: 500,
        url: "https://api.example.com/errors",
      }),
      summary({ id: "session-3", host: "cdn.example.com", url: "https://cdn.example.com/app.js" }),
    ],
  });
});

afterEach(() => {
  useSessionContainerFilterStore.setState({
    activeSessionIds: [],
    activeSessionSummaries: [],
  });
  useInsightsFilterStore.getState().resetFilters();
  vi.restoreAllMocks();
});

describe("InsightsPage host filters", () => {
  it("filters and excludes hosts from the host context menu", async () => {
    renderInsights();

    expect(await findHostTableCell("api.example.com")).toBeInTheDocument();
    expect(await findHostTableCell("cdn.example.com")).toBeInTheDocument();

    fireEvent.contextMenu(await findHostTableCell("api.example.com"), {
      clientX: 120,
      clientY: 160,
    });
    fireEvent.click(await screen.findByText("Filter by this host"));

    await waitFor(() => {
      expect(screen.getByText("host = api.example.com")).toBeInTheDocument();
      expect(screen.queryByText("cdn.example.com")).not.toBeInTheDocument();
    });

    fireEvent.click(screen.getByText("Clear filters"));

    expect(await findHostTableCell("cdn.example.com")).toBeInTheDocument();

    fireEvent.contextMenu(await findHostTableCell("cdn.example.com"), {
      clientX: 120,
      clientY: 180,
    });
    fireEvent.click(await screen.findByText("Exclude this host"));

    await waitFor(() => {
      expect(screen.getByText("host != cdn.example.com")).toBeInTheDocument();
      expect(screen.queryByText("cdn.example.com")).not.toBeInTheDocument();
    });
  });

  it("uses selected host text as a contains filter", async () => {
    vi.spyOn(window, "getSelection").mockReturnValue({
      toString: () => "api",
    } as Selection);

    renderInsights();

    fireEvent.contextMenu(await findHostTableCell("api.example.com"), {
      clientX: 120,
      clientY: 160,
    });
    fireEvent.click(await screen.findByText("Filter by selected text"));

    await waitFor(() => {
      expect(screen.getByText("host contains api")).toBeInTheDocument();
      expect(screen.queryByText("cdn.example.com")).not.toBeInTheDocument();
    });
  });

  it("opens Sessions with the selected host filter", async () => {
    renderInsights();

    fireEvent.contextMenu(await findHostTableCell("api.example.com"), {
      clientX: 120,
      clientY: 160,
    });
    fireEvent.click(await screen.findByText("Show requests for this host"));

    expect(mockNavigate).toHaveBeenCalledWith("/", {
      state: {
        sessionHostFilter: {
          host: "api.example.com",
          requestedAt: expect.any(Number) as number,
        },
      },
    });
  });

  it("shows the empty state immediately after the active sessions are cleared", async () => {
    vi.mocked(invokeGetInsights).mockResolvedValueOnce({
      totalRequests: 2,
      totalErrors: 0,
      errorRate: 0,
      avgDurationMs: 100,
      p50DurationMs: 100,
      p95DurationMs: 150,
      p99DurationMs: 150,
      totalBytes: 256,
      byHost: [
        {
          host: "stale-backend.example.com",
          requestCount: 1,
          errorCount: 0,
          avgDurationMs: 100,
          p95DurationMs: 100,
          totalBytes: 128,
        },
        {
          host: "other-backend.example.com",
          requestCount: 1,
          errorCount: 0,
          avgDurationMs: 100,
          p95DurationMs: 100,
          totalBytes: 128,
        },
      ],
      byStatusCode: [{ statusCode: 200, count: 2 }],
      byMethod: [{ method: "GET", count: 2 }],
      slowRequests: [],
      largestRequests: [],
    });
    renderInsights();

    expect(await screen.findByText("stale-backend.example.com")).toBeInTheDocument();

    act(() => {
      useSessionContainerFilterStore.getState().clearSessions();
    });

    expect(await screen.findByText("No session data available")).toBeInTheDocument();
    expect(screen.queryByText("stale-backend.example.com")).not.toBeInTheDocument();
    expect(screen.queryByText("Total Requests")).not.toBeInTheDocument();
  });
});
