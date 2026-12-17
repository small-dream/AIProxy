import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";

import { downloadTextFile } from "@/lib/download";

import { useSessionContextActions } from "./use-session-context-actions";
import { ensureSessionDetailContent } from "./session-detail-content";
import { finishSessionRepeat } from "./use-session-repeat";
import { sendComposedRequest } from "@/services/commands";

// Alias-registered (not relative) so the mock id matches regardless of the
// Windows drive-letter case in the test runner's cwd.
vi.mock("@/features/sessions/session-detail-content", () => ({
  ensureSessionDetailContent: vi.fn(),
}));

vi.mock("@/services/commands", () => ({
  saveSessionToCollection: vi.fn(),
  sendComposedRequest: vi.fn(),
}));

// Controllable proxy status: Repeat must target the workspace the proxy is
// actually running under, not a hardcoded "default".
const proxyStatusState: { current: { activeWorkspaceId?: string } | undefined } = {
  current: undefined,
};
vi.mock("@/features/proxy-status/use-proxy-status", () => ({
  useProxyStatus: () => ({ data: proxyStatusState.current }),
}));

function createSessionSummary(): SessionSummary {
  return {
    durationMs: 48,
    finishedAt: "2026-08-23T10:00:03.000Z",
    host: "api.example.com",
    id: "session-1",
    method: "GET",
    path: "/users",
    protocol: "https",
    responseMimeType: "application/json",
    sizeBytes: 512,
    startedAt: "2026-08-23T10:00:00.000Z",
    statusCode: 200,
    url: "https://api.example.com/users",
  };
}

function buildDetail(summary: SessionSummary): SessionDetail {
  return {
    cookies: [],
    id: summary.id,
    queryParams: [],
    rawRequest: "GET /users HTTP/1.1\nHost: api.example.com\n",
    requestHeaders: [],
    responseBody: {
      inlineText: '{"ok":true}',
      mimeType: "application/json",
      sizeBytes: 11,
    },
    responseHeaders: [],
    summary,
  };
}

type ContextActionsParams = Parameters<typeof useSessionContextActions>[0];

function renderActionsHook(overrides: Partial<ContextActionsParams> = {}) {
  const queryClient = new QueryClient();
  const loadFromSession = overrides.loadFromSession ?? vi.fn();
  const navigate = overrides.navigate ?? vi.fn();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>
      <I18nProvider>{children}</I18nProvider>
    </QueryClientProvider>
  );
  const hook = renderHook(
    () =>
      useSessionContextActions({
        loadFromSession,
        navigate,
        setFocusedHosts: overrides.setFocusedHosts ?? vi.fn(),
        setIgnoredHosts: overrides.setIgnoredHosts ?? vi.fn(),
      }),
    { wrapper },
  );
  return { ...hook, loadFromSession, navigate };
}

// P2 4.3-9: the copy-family context menu handlers run fire-and-forget from a
// click; a hydration or clipboard failure must surface as a snackbar instead
// of leaking an unhandled promise rejection.
describe("useSessionContextActions copy failure handling", () => {
  beforeEach(() => {
    vi.mocked(ensureSessionDetailContent).mockReset();
    useAppPreferencesStore.setState({ languagePreference: "en" });
  });

  it("reports a snackbar when request detail hydration fails", async () => {
    vi.mocked(ensureSessionDetailContent).mockRejectedValue(new Error("command failed"));
    const { result } = renderActionsHook();

    await act(async () => {
      await result.current.handleCopyRequest(createSessionSummary());
    });

    expect(result.current.snackbarMessage).toBe("Copy failed");
  });

  it("reports a snackbar when the clipboard write rejects", async () => {
    vi.mocked(ensureSessionDetailContent).mockResolvedValue(buildDetail(createSessionSummary()));
    const writeText = vi.fn(() => Promise.reject(new Error("document not focused")));
    Object.assign(navigator, { clipboard: { writeText } });
    const { result } = renderActionsHook();

    try {
      await act(async () => {
        await result.current.handleCopyRequest(createSessionSummary());
      });
    } finally {
      // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
      delete navigator.clipboard;
    }

    expect(writeText).toHaveBeenCalledTimes(1);
    await waitFor(() => {
      expect(result.current.snackbarMessage).toBe("Copy failed");
    });
  });
});

describe("useSessionContextActions host URL copy", () => {
  beforeEach(() => {
    useAppPreferencesStore.setState({ languagePreference: "en" });
  });

  it("copies the resolved host URL and reports success", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.assign(navigator, { clipboard: { writeText } });
    const { result } = renderActionsHook();

    try {
      await act(async () => {
        await result.current.handleCopyHostUrl("https://api.example.com");
      });
    } finally {
      // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
      delete navigator.clipboard;
    }

    expect(writeText).toHaveBeenCalledWith("https://api.example.com");
    expect(result.current.snackbarMessage).toBe("Copied to clipboard");
  });

  it("reports a failure instead of success when the Clipboard API is missing", async () => {
    // @ts-expect-error -- jsdom has no clipboard; make sure no previous stub lingers.
    delete navigator.clipboard;
    const { result } = renderActionsHook();

    await act(async () => {
      await result.current.handleCopyHostUrl("https://api.example.com");
    });

    expect(result.current.snackbarMessage).toBe("Copy failed");
  });
});

// P7: Repeat used to hardcode workspaceId "default", so a repeat fired while
// the proxy ran under another workspace landed in the wrong workspace.
describe("useSessionContextActions repeat workspace targeting", () => {
  beforeEach(() => {
    vi.mocked(ensureSessionDetailContent).mockReset();
    vi.mocked(sendComposedRequest).mockReset();
    useAppPreferencesStore.setState({ languagePreference: "en" });
  });

  function stubSuccessfulRepeat() {
    const summary = createSessionSummary();
    const detail = buildDetail(summary);
    vi.mocked(ensureSessionDetailContent).mockResolvedValue(detail);
    const repeatedDetail: SessionDetail = {
      ...detail,
      id: "session-repeated",
      summary: { ...summary, id: "session-repeated" },
    };
    vi.mocked(sendComposedRequest).mockResolvedValue(repeatedDetail);
    return summary;
  }

  it("sends the repeat request to proxyStatus.activeWorkspaceId", async () => {
    proxyStatusState.current = { activeWorkspaceId: "ws-42" };
    const summary = stubSuccessfulRepeat();
    const { result } = renderActionsHook();

    await act(async () => {
      await result.current.handleRepeatDirect(summary);
    });

    expect(sendComposedRequest).toHaveBeenCalledTimes(1);
    expect(vi.mocked(sendComposedRequest).mock.calls[0]![0]).toMatchObject({
      workspaceId: "ws-42",
    });
  });

  it("falls back to the default workspace when no activeWorkspaceId is reported", async () => {
    proxyStatusState.current = undefined;
    const summary = stubSuccessfulRepeat();
    const { result } = renderActionsHook();

    await act(async () => {
      await result.current.handleRepeatDirect(summary);
    });

    expect(sendComposedRequest).toHaveBeenCalledTimes(1);
    expect(vi.mocked(sendComposedRequest).mock.calls[0]![0]).toMatchObject({
      workspaceId: "default",
    });
  });
});

function releaseRepeatLocks() {
  finishSessionRepeat("session-1");
  finishSessionRepeat("session-2");
}

describe("useSessionContextActions repeat in-flight protection", () => {
  beforeEach(() => {
    vi.mocked(ensureSessionDetailContent).mockReset();
    vi.mocked(sendComposedRequest).mockReset();
    proxyStatusState.current = { activeWorkspaceId: "default" };
    useAppPreferencesStore.setState({ languagePreference: "en" });
  });

  afterEach(() => {
    releaseRepeatLocks();
  });

  function stubSuccessfulRepeat() {
    const summary = createSessionSummary();
    const detail = buildDetail(summary);
    vi.mocked(ensureSessionDetailContent).mockResolvedValue(detail);
    const repeatedDetail: SessionDetail = {
      ...detail,
      id: "session-repeated",
      summary: { ...summary, id: "session-repeated" },
    };
    return { summary, detail, repeatedDetail };
  }

  it("sends once for a fast double Repeat and allows a retry after it resolves", async () => {
    const { summary, repeatedDetail } = stubSuccessfulRepeat();
    let resolveSend!: (detail: SessionDetail) => void;
    vi.mocked(sendComposedRequest).mockImplementation(
      () =>
        new Promise<SessionDetail>((resolve) => {
          resolveSend = resolve;
        }),
    );
    const { result } = renderActionsHook();

    let firstPromise!: Promise<SessionSummary | null>;
    let secondPromise!: Promise<SessionSummary | null>;
    await act(async () => {
      firstPromise = result.current.handleRepeatDirect(summary);
      secondPromise = result.current.handleRepeatDirect(summary);
      await expect(secondPromise).resolves.toBeNull();
      await waitFor(() => expect(sendComposedRequest).toHaveBeenCalledTimes(1));
    });

    const firstResult = await act(async () => {
      resolveSend(repeatedDetail);
      return firstPromise;
    });

    expect(firstResult?.id).toBe("session-repeated");
    expect(sendComposedRequest).toHaveBeenCalledTimes(1);

    // Once the in-flight request settles, Repeat is available again.
    vi.mocked(sendComposedRequest).mockResolvedValue(repeatedDetail);
    await act(async () => {
      await expect(result.current.handleRepeatDirect(summary)).resolves.toMatchObject({
        id: "session-repeated",
      });
    });
    expect(sendComposedRequest).toHaveBeenCalledTimes(2);
  });

  it("releases the session lock after a send failure so the user can retry", async () => {
    const { summary, repeatedDetail } = stubSuccessfulRepeat();
    vi.mocked(sendComposedRequest)
      .mockRejectedValueOnce(new Error("network down"))
      .mockResolvedValueOnce(repeatedDetail);
    const { result } = renderActionsHook();

    const failedResult = await act(async () => result.current.handleRepeatDirect(summary));
    expect(failedResult).toBeNull();
    expect(result.current.snackbarMessage).toBe("Repeat request failed");
    expect(sendComposedRequest).toHaveBeenCalledTimes(1);

    const retriedResult = await act(async () => result.current.handleRepeatDirect(summary));
    expect(retriedResult?.id).toBe("session-repeated");
    expect(sendComposedRequest).toHaveBeenCalledTimes(2);
  });

  it("releases the session lock when detail hydration fails", async () => {
    const { summary, detail, repeatedDetail } = stubSuccessfulRepeat();
    vi.mocked(ensureSessionDetailContent)
      .mockRejectedValueOnce(new Error("database unavailable"))
      .mockResolvedValueOnce(detail);
    vi.mocked(sendComposedRequest).mockResolvedValue(repeatedDetail);
    const { result } = renderActionsHook();

    await act(async () => {
      await expect(result.current.handleRepeatDirect(summary)).resolves.toBeNull();
    });
    expect(sendComposedRequest).not.toHaveBeenCalled();

    await act(async () => {
      await expect(result.current.handleRepeatDirect(summary)).resolves.toMatchObject({
        id: "session-repeated",
      });
    });
    expect(sendComposedRequest).toHaveBeenCalledTimes(1);
  });

  it("blocks only the session whose repeat is in flight", async () => {
    const summary = createSessionSummary();
    const otherSummary: SessionSummary = {
      ...summary,
      id: "session-2",
      path: "/orders",
      url: "https://api.example.com/orders",
    };
    const detail = buildDetail(summary);
    const otherDetail: SessionDetail = {
      ...buildDetail(otherSummary),
      summary: otherSummary,
    };
    vi.mocked(ensureSessionDetailContent).mockImplementation(async (_client, sessionId) =>
      sessionId === summary.id ? detail : otherDetail,
    );
    let resolveFirst!: (detail: SessionDetail) => void;
    vi.mocked(sendComposedRequest)
      .mockImplementationOnce(
        () =>
          new Promise<SessionDetail>((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockResolvedValueOnce({
        ...otherDetail,
        id: "session-2-repeated",
        summary: { ...otherSummary, id: "session-2-repeated" },
      });
    const { result } = renderActionsHook();

    let firstPromise!: Promise<SessionSummary | null>;
    await act(async () => {
      firstPromise = result.current.handleRepeatDirect(summary);
      await waitFor(() => expect(sendComposedRequest).toHaveBeenCalledTimes(1));
      await expect(result.current.handleRepeatDirect(summary)).resolves.toBeNull();
      await expect(result.current.handleRepeatDirect(otherSummary)).resolves.toMatchObject({
        id: "session-2-repeated",
      });
      await waitFor(() => expect(sendComposedRequest).toHaveBeenCalledTimes(2));
    });

    await act(async () => {
      resolveFirst({
        ...detail,
        id: "session-repeated",
        summary: { ...summary, id: "session-repeated" },
      });
      await firstPromise;
    });
    expect(sendComposedRequest).toHaveBeenCalledTimes(2);
  });
});

describe("useSessionContextActions repeat binary body fidelity", () => {
  const boundary = "----AIProxySyntheticBoundary7MA4YWxkTrZu0gW";
  const multipartBytes = Buffer.concat([
    Buffer.from(
      `--${boundary}\r\nContent-Disposition: form-data; name="file"; filename="blob.bin"\r\nContent-Type: application/octet-stream\r\n\r\n`,
    ),
    Buffer.from([0x00, 0xff, 0x80, 0xc3, 0x28, 0x0a, 0x0d, 0x7f]),
    Buffer.from(`\r\n--${boundary}--\r\n`),
  ]);
  const multipartBase64 = multipartBytes.toString("base64");
  const multipartHeaders = [
    { name: "Content-Type", value: `multipart/form-data; boundary=${boundary}` },
    { name: "Content-Length", value: "1" },
    { name: "Transfer-Encoding", value: "chunked" },
    { name: "Content-Encoding", value: "gzip" },
    { name: "Content-MD5", value: "stale-md5" },
    { name: "Digest", value: "sha-256=stale" },
    { name: "ETag", value: '"stale"' },
    { name: "X-Custom", value: "kept" },
  ];

  beforeEach(() => {
    vi.mocked(ensureSessionDetailContent).mockReset();
    vi.mocked(sendComposedRequest).mockReset();
    proxyStatusState.current = { activeWorkspaceId: "default" };
    useAppPreferencesStore.setState({ languagePreference: "en" });
  });

  afterEach(() => {
    releaseRepeatLocks();
  });

  function buildBinaryDetail(includeBase64: boolean): SessionDetail {
    const summary = createSessionSummary();
    const detail = buildDetail(summary);
    return {
      ...detail,
      requestHeaders: multipartHeaders.map((header) => ({ ...header })),
      requestBody: {
        mimeType: `multipart/form-data; boundary=${boundary}`,
        sizeBytes: multipartBytes.length,
        ...(includeBase64 ? { base64Text: multipartBase64 } : { base64Deferred: true }),
      },
    };
  }

  function buildRepeatedDetail(summary: SessionSummary): SessionDetail {
    return {
      ...buildDetail(summary),
      id: "session-repeated",
      summary: { ...summary, id: "session-repeated" },
    };
  }

  it("hydrates base64Text for a base64-only body and repeats the exact bytes", async () => {
    const summary = createSessionSummary();
    const withoutBase64 = buildBinaryDetail(false);
    const withBase64 = buildBinaryDetail(true);
    vi.mocked(ensureSessionDetailContent)
      .mockResolvedValueOnce(withoutBase64)
      .mockResolvedValueOnce(withBase64);
    vi.mocked(sendComposedRequest).mockResolvedValue(buildRepeatedDetail(summary));
    const { result } = renderActionsHook();

    await act(async () => {
      await expect(result.current.handleRepeatDirect(summary)).resolves.toMatchObject({
        id: "session-repeated",
      });
    });

    expect(ensureSessionDetailContent).toHaveBeenNthCalledWith(1, expect.anything(), summary.id, {
      includeRequestBodyText: true,
    });
    expect(ensureSessionDetailContent).toHaveBeenNthCalledWith(2, expect.anything(), summary.id, {
      includeRequestBodyBase64: true,
    });
    expect(sendComposedRequest).toHaveBeenCalledTimes(1);
    const input = vi.mocked(sendComposedRequest).mock.calls[0]![0];
    expect(input.body).toBeUndefined();
    expect(input.bodyBase64).toBe(multipartBase64);
    expect(Buffer.from(input.bodyBase64!, "base64")).toEqual(multipartBytes);
    // Stale transport framing, encoding and checksum headers are removed;
    // Content-Type keeps its boundary.
    expect(input.headers).toEqual([
      { name: "Content-Type", value: `multipart/form-data; boundary=${boundary}` },
      { name: "X-Custom", value: "kept" },
    ]);
  });

  it("uses already cached base64Text without re-fetching body content", async () => {
    const summary = createSessionSummary();
    vi.mocked(ensureSessionDetailContent).mockResolvedValue(buildBinaryDetail(true));
    vi.mocked(sendComposedRequest).mockResolvedValue(buildRepeatedDetail(summary));
    const { result } = renderActionsHook();

    await act(async () => {
      await result.current.handleRepeatDirect(summary);
    });

    expect(ensureSessionDetailContent).toHaveBeenCalledTimes(1);
    expect(ensureSessionDetailContent).toHaveBeenCalledWith(expect.anything(), summary.id, {
      includeRequestBodyText: true,
    });
    const input = vi.mocked(sendComposedRequest).mock.calls[0]![0];
    expect(Buffer.from(input.bodyBase64!, "base64")).toEqual(multipartBytes);
  });

  it("keeps plain text Repeat input unchanged", async () => {
    const summary = createSessionSummary();
    const detail = buildDetail(summary);
    const textHeaders = [
      { name: "Content-Type", value: "application/json" },
      { name: "Content-Length", value: "11" },
    ];
    vi.mocked(ensureSessionDetailContent).mockResolvedValue({
      ...detail,
      requestHeaders: textHeaders,
      requestBody: { inlineText: '{"ok":true}', mimeType: "application/json", sizeBytes: 11 },
    });
    vi.mocked(sendComposedRequest).mockResolvedValue(buildRepeatedDetail(summary));
    const { result } = renderActionsHook();

    await act(async () => {
      await result.current.handleRepeatDirect(summary);
    });

    expect(ensureSessionDetailContent).toHaveBeenCalledTimes(1);
    const input = vi.mocked(sendComposedRequest).mock.calls[0]![0];
    expect(input).toEqual({
      workspaceId: "default",
      method: "GET",
      url: "https://api.example.com/users",
      headers: textHeaders,
      body: '{"ok":true}',
    });
    expect(input.bodyBase64).toBeUndefined();
  });

  it("strips stale Content-Encoding/checksum headers when repeating a gzip text request", async () => {
    const summary = createSessionSummary();
    const detail = buildDetail(summary);
    vi.mocked(ensureSessionDetailContent).mockResolvedValue({
      ...detail,
      requestHeaders: [
        { name: "Content-Type", value: "application/json" },
        { name: "Content-Encoding", value: "gzip" },
        { name: "Content-MD5", value: "stale-md5" },
        { name: "Digest", value: "sha-256=stale" },
        { name: "Content-Digest", value: "sha-256=:stale:" },
        { name: "Repr-Digest", value: "sha-256=:stale:" },
        { name: "ETag", value: '"stale"' },
        // Compressed wire length: stale once the captured body is decoded.
        { name: "Content-Length", value: "29" },
        { name: "X-Keep", value: "1" },
      ],
      requestBody: { inlineText: '{"ok":true}', mimeType: "application/json", sizeBytes: 11 },
    });
    vi.mocked(sendComposedRequest).mockResolvedValue(buildRepeatedDetail(summary));
    const { result } = renderActionsHook();

    await act(async () => {
      await result.current.handleRepeatDirect(summary);
    });

    const input = vi.mocked(sendComposedRequest).mock.calls[0]![0];
    expect(input.body).toBe('{"ok":true}');
    expect(input.bodyBase64).toBeUndefined();
    expect(input.headers).toEqual([
      { name: "Content-Type", value: "application/json" },
      { name: "X-Keep", value: "1" },
    ]);
  });

  it("refuses to repeat a truncated body and releases the lock for a later retry", async () => {
    const summary = createSessionSummary();
    const truncated = buildBinaryDetail(false);
    vi.mocked(ensureSessionDetailContent).mockResolvedValueOnce({
      ...truncated,
      requestBody: {
        ...truncated.requestBody!,
        base64Text: multipartBase64.slice(0, 12),
        truncated: true,
      },
    });
    const { result } = renderActionsHook();

    await act(async () => {
      await expect(result.current.handleRepeatDirect(summary)).resolves.toBeNull();
    });
    expect(sendComposedRequest).not.toHaveBeenCalled();
    expect(result.current.snackbarMessage).toBe("Repeat request failed");

    vi.mocked(ensureSessionDetailContent).mockResolvedValueOnce(buildBinaryDetail(true));
    vi.mocked(sendComposedRequest).mockResolvedValue(buildRepeatedDetail(summary));
    await act(async () => {
      await expect(result.current.handleRepeatDirect(summary)).resolves.toMatchObject({
        id: "session-repeated",
      });
    });
    expect(sendComposedRequest).toHaveBeenCalledTimes(1);
  });
});

describe("useSessionContextActions Compose loading for base64-only bodies", () => {
  beforeEach(() => {
    vi.mocked(ensureSessionDetailContent).mockReset();
    vi.mocked(sendComposedRequest).mockReset();
    proxyStatusState.current = { activeWorkspaceId: "default" };
    useAppPreferencesStore.setState({ languagePreference: "en" });
  });

  it("hydrates base64 for a base64-only body and loads Compose read-only with exact bytes", async () => {
    const summary = createSessionSummary();
    const raw = Buffer.from([0x00, 0xff, 0x80, 0x0a, 0x0d]);
    const base64 = raw.toString("base64");
    const detail = buildDetail(summary);
    const withoutBase64: SessionDetail = {
      ...detail,
      requestHeaders: [
        { name: "Content-Type", value: "application/octet-stream" },
        { name: "Content-Encoding", value: "gzip" },
        { name: "Content-MD5", value: "stale-md5" },
        { name: "Digest", value: "sha-256=stale" },
        { name: "Content-Length", value: "999" },
        { name: "X-Keep", value: "1" },
      ],
      requestBody: {
        mimeType: "application/octet-stream",
        sizeBytes: raw.length,
        base64Deferred: true,
      },
    };
    const withBase64: SessionDetail = {
      ...withoutBase64,
      requestBody: { ...withoutBase64.requestBody!, base64Text: base64 },
    };
    vi.mocked(ensureSessionDetailContent)
      .mockResolvedValueOnce(withoutBase64)
      .mockResolvedValueOnce(withBase64);
    const loadFromSession = vi.fn();
    const navigate = vi.fn();
    const { result } = renderActionsHook({ loadFromSession, navigate });

    await act(async () => {
      await result.current.handleCompose(summary);
    });

    expect(ensureSessionDetailContent).toHaveBeenNthCalledWith(1, expect.anything(), summary.id, {
      includeRequestBodyText: true,
    });
    expect(ensureSessionDetailContent).toHaveBeenNthCalledWith(2, expect.anything(), summary.id, {
      includeRequestBodyBase64: true,
    });
    expect(navigate).toHaveBeenCalledWith("/compose");
    expect(loadFromSession).toHaveBeenCalledTimes(1);
    const loaded = vi.mocked(loadFromSession).mock.calls[0]![0] as {
      body: string;
      bodyBase64?: string;
      bodyMimeType?: string;
      bodyReadOnly?: boolean;
      bodySizeBytes?: number;
      bodyType: string;
      headers: { name: string; value: string }[];
    };
    expect(loaded).toMatchObject({
      bodyType: "raw",
      body: "",
      bodyReadOnly: true,
      bodyBase64: base64,
      bodySizeBytes: raw.length,
      bodyMimeType: "application/octet-stream",
    });
    expect(loaded.headers).toEqual([
      { name: "Content-Type", value: "application/octet-stream" },
      { name: "X-Keep", value: "1" },
    ]);
    expect(Buffer.from(loaded.bodyBase64!, "base64")).toEqual(raw);
  });

  it("keeps ordinary text Compose loading to a single text hydration", async () => {
    const summary = createSessionSummary();
    const detail = buildDetail(summary);
    vi.mocked(ensureSessionDetailContent).mockResolvedValue({
      ...detail,
      requestHeaders: [{ name: "Content-Type", value: "application/json" }],
      requestBody: { inlineText: '{"ok":true}', mimeType: "application/json", sizeBytes: 11 },
    });
    const loadFromSession = vi.fn();
    const navigate = vi.fn();
    const { result } = renderActionsHook({ loadFromSession, navigate });

    await act(async () => {
      await result.current.handleCompose(summary);
    });

    expect(ensureSessionDetailContent).toHaveBeenCalledTimes(1);
    expect(ensureSessionDetailContent).toHaveBeenCalledWith(expect.anything(), summary.id, {
      includeRequestBodyText: true,
    });
    const loaded = vi.mocked(loadFromSession).mock.calls[0]![0] as Record<string, unknown>;
    expect(loaded).toMatchObject({ body: '{"ok":true}', bodyType: "raw" });
    expect(loaded.bodyReadOnly).toBeUndefined();
    expect(loaded.bodyBase64).toBeUndefined();
  });

  it("strips stale Content-Encoding/checksum headers when loading a captured gzip text request", async () => {
    const summary = createSessionSummary();
    const detail = buildDetail(summary);
    vi.mocked(ensureSessionDetailContent).mockResolvedValue({
      ...detail,
      requestHeaders: [
        { name: "Content-Type", value: "application/json" },
        { name: "Content-Encoding", value: "gzip" },
        { name: "Content-MD5", value: "stale-md5" },
        { name: "Digest", value: "sha-256=stale" },
        { name: "Content-Length", value: "29" },
        { name: "X-Keep", value: "1" },
      ],
      requestBody: { inlineText: '{"ok":true}', mimeType: "application/json", sizeBytes: 11 },
    });
    const loadFromSession = vi.fn();
    const navigate = vi.fn();
    const { result } = renderActionsHook({ loadFromSession, navigate });

    await act(async () => {
      await result.current.handleCompose(summary);
    });

    const loaded = vi.mocked(loadFromSession).mock.calls[0]![0] as {
      body?: string;
      bodyBase64?: string;
      bodyReadOnly?: boolean;
      bodyType: string;
      headers: { name: string; value: string }[];
    };
    expect(loaded).toMatchObject({ body: '{"ok":true}', bodyType: "raw" });
    expect(loaded.bodyReadOnly).toBeUndefined();
    expect(loaded.bodyBase64).toBeUndefined();
    expect(loaded.headers).toEqual([
      { name: "Content-Type", value: "application/json" },
      { name: "X-Keep", value: "1" },
    ]);
  });
});

vi.mock("@/lib/download", () => ({
  downloadTextFile: vi.fn(),
}));

// M7: base64-only response bodies used to make "Save Response" fail silently
// (and the batch path counted them nowhere). The handler must classify the
// outcome so callers can route the user to the binary-capable flows.
describe("useSessionContextActions save response outcomes", () => {
  beforeEach(() => {
    vi.mocked(ensureSessionDetailContent).mockReset();
    vi.mocked(downloadTextFile).mockClear();
    useAppPreferencesStore.setState({ languagePreference: "en" });
  });

  it("classifies base64-only bodies as binaryBody without writing a text file", async () => {
    const detail = buildDetail(createSessionSummary());
    detail.responseBody = {
      base64Text: "aGVsbG8=",
      mimeType: "application/octet-stream",
      sizeBytes: 5,
    };
    vi.mocked(ensureSessionDetailContent).mockResolvedValue(detail);
    const { result } = renderActionsHook();

    let outcome: string | undefined;
    await act(async () => {
      outcome = await result.current.handleSaveResponse(createSessionSummary());
    });

    expect(outcome).toBe("binaryBody");
    expect(downloadTextFile).not.toHaveBeenCalled();
  });

  it("reports missingBody when the session has no response body", async () => {
    const detail = buildDetail(createSessionSummary());
    delete detail.responseBody;
    vi.mocked(ensureSessionDetailContent).mockResolvedValue(detail);
    const { result } = renderActionsHook();

    let outcome: string | undefined;
    await act(async () => {
      outcome = await result.current.handleSaveResponse(createSessionSummary());
    });

    expect(outcome).toBe("missingBody");
    expect(downloadTextFile).not.toHaveBeenCalled();
  });

  it("saves textual bodies and returns saved", async () => {
    vi.mocked(ensureSessionDetailContent).mockResolvedValue(buildDetail(createSessionSummary()));
    const { result } = renderActionsHook();

    let outcome: string | undefined;
    await act(async () => {
      outcome = await result.current.handleSaveResponse(createSessionSummary());
    });

    expect(outcome).toBe("saved");
    expect(downloadTextFile).toHaveBeenCalledTimes(1);
    expect(downloadTextFile).toHaveBeenCalledWith(
      expect.stringContaining(".json"),
      '{"ok":true}',
      "application/json",
    );
  });
});
