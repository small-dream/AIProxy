import { QueryClient } from "@tanstack/react-query";
import type { SessionDetail } from "@aiproxy/shared-types";
import { describe, expect, it, vi } from "vitest";

import { cachedDetailsForHar, ensureSessionDetailContent } from "./session-detail-content";
import { SESSION_DETAIL_QUERY_KEY } from "./use-session-detail";
import { getSessionDetailContent } from "@/services/commands";

vi.mock("@/services/commands", () => ({
  getSessionDetail: vi.fn(),
  getSessionDetailContent: vi.fn(),
  isCapturedSessionNotFoundError: (error: unknown) =>
    typeof error === "object" &&
    error !== null &&
    "code" in error &&
    error.code === "SESSION_NOT_FOUND",
}));

describe("cachedDetailsForHar", () => {
  it("reuses a fresh completed capture with the same summary", () => {
    const queryClient = new QueryClient();
    const detail = createSessionDetail();
    queryClient.setQueryData([SESSION_DETAIL_QUERY_KEY, detail.id], detail);

    expect(cachedDetailsForHar(queryClient, [detail.summary])).toEqual([detail]);
  });

  it("rejects a pending cached detail when the exported summary is terminal", () => {
    const queryClient = new QueryClient();
    const detail = createSessionDetail();
    queryClient.setQueryData([SESSION_DETAIL_QUERY_KEY, detail.id], {
      ...detail,
      summary: { ...detail.summary, statusCode: 0 },
    });

    expect(cachedDetailsForHar(queryClient, [detail.summary])).toEqual([]);
  });

  it("reloads an in-flight capture even if the visible list is still pending", () => {
    const queryClient = new QueryClient();
    const detail = createSessionDetail();
    const summary = { ...detail.summary, statusCode: 0 };
    queryClient.setQueryData([SESSION_DETAIL_QUERY_KEY, detail.id], { ...detail, summary });

    expect(cachedDetailsForHar(queryClient, [summary])).toEqual([]);
  });

  it("rejects a matching cached summary while a detail refresh is running", async () => {
    const queryClient = new QueryClient();
    const detail = createSessionDetail();
    const key = [SESSION_DETAIL_QUERY_KEY, detail.id];
    queryClient.setQueryData(key, detail);
    const refresh = queryClient.fetchQuery({ queryKey: key, queryFn: async () => detail });

    const seeds = cachedDetailsForHar(queryClient, [detail.summary]);

    await refresh;
    expect(seeds).toEqual([]);
  });
});

describe("ensureSessionDetailContent", () => {
  it("keeps the response invalidated when a deferred request patch resolves late", async () => {
    const queryClient = new QueryClient();
    const detail = createSessionDetail({ requestBody: { sizeBytes: 4, textDeferred: true } });
    const key = [SESSION_DETAIL_QUERY_KEY, detail.id];
    queryClient.setQueryData(key, detail);
    vi.mocked(getSessionDetailContent).mockResolvedValueOnce({
      sessionId: detail.id,
      requestBody: { inlineText: "data", textDeferred: false },
    });

    const requestPatch = ensureSessionDetailContent(queryClient, detail.id, {
      includeRequestBodyText: true,
    });
    await queryClient.invalidateQueries({ queryKey: key });
    await requestPatch;

    expect(queryClient.getQueryState(key)?.isInvalidated).toBe(true);
  });

  it("keeps cached detail and clears deferred flags when the captured session is stale", async () => {
    const queryClient = new QueryClient();
    const detail = createSessionDetail({
      rawResponseDeferred: true,
      responseBody: {
        mimeType: "application/json",
        sizeBytes: 15,
        textDeferred: true,
      },
    });

    queryClient.setQueryData([SESSION_DETAIL_QUERY_KEY, detail.id], detail);
    vi.mocked(getSessionDetailContent).mockRejectedValueOnce({
      code: "SESSION_NOT_FOUND",
      message: `Captured session ${detail.id} was not found.`,
    });

    const result = await ensureSessionDetailContent(queryClient, detail.id, {
      includeRawResponse: true,
      includeResponseBodyText: true,
    });

    expect(result.id).toBe(detail.id);
    expect(result.rawResponseDeferred).toBeUndefined();
    expect(result.responseBody?.textDeferred).toBeUndefined();
    expect(queryClient.getQueryData([SESSION_DETAIL_QUERY_KEY, detail.id])).toMatchObject(result);
  });
});

function createSessionDetail(overrides: Partial<SessionDetail> = {}): SessionDetail {
  return {
    cookies: [],
    id: "b46162e2-658c-404f-a3c8-714f093d6b12",
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    summary: {
      durationMs: 42,
      finishedAt: "2026-06-01T00:00:00.000Z",
      host: "api.example.com",
      id: "b46162e2-658c-404f-a3c8-714f093d6b12",
      method: "GET",
      path: "/v1/test",
      protocol: "https",
      sizeBytes: 15,
      startedAt: "2026-06-01T00:00:00.000Z",
      statusCode: 200,
      url: "https://api.example.com/v1/test",
    },
    ...overrides,
  };
}
