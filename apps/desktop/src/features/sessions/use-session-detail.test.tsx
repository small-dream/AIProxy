import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import type { SessionDetail } from "@aiproxy/shared-types";
import type { PropsWithChildren } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useSessionDetail } from "./use-session-detail";

const commandMocks = vi.hoisted(() => ({
  getSessionDetail: vi.fn(),
}));

vi.mock("@/services/commands", () => commandMocks);

const detail = {
  id: "session-1",
  cookies: [],
  queryParams: [],
  requestHeaders: [],
  responseHeaders: [],
  summary: {
    id: "session-1",
    method: "GET",
    host: "example.test",
    path: "/",
    protocol: "http",
    startedAt: "2026-12-01T00:00:00.000Z",
    finishedAt: "2026-12-01T00:00:01.000Z",
    durationMs: 1000,
    sizeBytes: 128,
    statusCode: 200,
    url: "http://example.test/",
  },
} as SessionDetail;

function createQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: {
        retryDelay: 0,
      },
    },
  });
}

function renderSessionDetail() {
  const queryClient = createQueryClient();
  const wrapper = ({ children }: PropsWithChildren) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
  return renderHook(() => useSessionDetail("session-1"), { wrapper });
}

describe("useSessionDetail retry policy", () => {
  beforeEach(() => {
    commandMocks.getSessionDetail.mockReset();
  });

  it("stops retrying after two retries (three total requests) on persistent transient errors", async () => {
    commandMocks.getSessionDetail.mockRejectedValue({
      code: "SESSION_DETAIL_BUSY",
      message: "The database is busy.",
    });

    const { result } = renderSessionDetail();

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(commandMocks.getSessionDetail).toHaveBeenCalledTimes(3);

    // Ensure no further background retry is scheduled after the terminal error.
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(commandMocks.getSessionDetail).toHaveBeenCalledTimes(3);
  });

  it("does not retry a missing captured session", async () => {
    commandMocks.getSessionDetail.mockRejectedValue({ code: "SESSION_NOT_FOUND" });

    const { result } = renderSessionDetail();

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(commandMocks.getSessionDetail).toHaveBeenCalledTimes(1);
  });

  it("recovers when a retry succeeds", async () => {
    commandMocks.getSessionDetail
      .mockRejectedValueOnce({ code: "SESSION_DETAIL_BUSY", message: "busy" })
      .mockResolvedValueOnce(detail);

    const { result } = renderSessionDetail();

    await waitFor(() => expect(result.current.data).toEqual(detail));
    expect(commandMocks.getSessionDetail).toHaveBeenCalledTimes(2);
    expect(result.current.isError).toBe(false);
  });

  it("does not retry a deterministic decode failure", async () => {
    commandMocks.getSessionDetail.mockRejectedValue({
      code: "SESSION_DETAIL_DECODE_ERROR",
      message: "decode session detail field 'timing': invalid type",
    });

    const { result } = renderSessionDetail();

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(commandMocks.getSessionDetail).toHaveBeenCalledTimes(1);
  });

  it("does not retry a poisoned database", async () => {
    commandMocks.getSessionDetail.mockRejectedValue({
      code: "DB_POISONED",
      message: "The database connection is poisoned.",
    });

    const { result } = renderSessionDetail();

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(commandMocks.getSessionDetail).toHaveBeenCalledTimes(1);
  });

  it("does not retry legacy or uncategorised errors", async () => {
    for (const code of ["INTERNAL_ERROR", "UNKNOWN_ERROR"]) {
      commandMocks.getSessionDetail.mockReset();
      commandMocks.getSessionDetail.mockRejectedValue({
        code,
        message: "legacy failure",
      });

      const { result, unmount } = renderSessionDetail();
      await waitFor(() => expect(result.current.isError).toBe(true));
      expect(commandMocks.getSessionDetail).toHaveBeenCalledTimes(1);
      unmount();
    }
  });

  it("does not retry a missing body fragment", async () => {
    commandMocks.getSessionDetail.mockRejectedValue({
      code: "SESSION_DETAIL_FRAGMENT_NOT_FOUND",
      message: "read session body fragment: missing",
    });

    const { result } = renderSessionDetail();

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(commandMocks.getSessionDetail).toHaveBeenCalledTimes(1);
  });
});
