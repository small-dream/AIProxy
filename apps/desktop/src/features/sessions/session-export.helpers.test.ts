import type { HarExportInput, SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildCurlCommand,
  buildHarArchive,
  exportHarSessions,
  getBodyBase64,
  getBodyText,
  harBodyPayload,
  loadSessionDetailForHar,
  streamHarArchive,
} from "./session-export.helpers";
import { parseHarArchive } from "./session-import.helpers";

const ipc = vi.hoisted(() => ({
  invoke: vi.fn(),
  isTauriRuntime: vi.fn(() => false),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@/services/commands/runtime", () => ({
  detectBrowserPlatform: () => "linux",
  isTauriRuntime: ipc.isTauriRuntime,
  reportCommandFailure: vi.fn(),
}));

const commandMocks = vi.hoisted(() => ({
  getSessionDetail: vi.fn(),
  getSessionDetailContent: vi.fn(),
  isCapturedSessionNotFoundError: vi.fn(
    (error: unknown) => (error as { code?: string } | null)?.code === "SESSION_NOT_FOUND",
  ),
}));

vi.mock("@/services/commands/sessions", () => commandMocks);

vi.mock("@/lib/download", () => ({
  downloadTextFile: vi.fn().mockResolvedValue(undefined),
}));

type SaveFile = (input: { fileName: string; content: string }) => Promise<void>;
const createSaveFileMock = () => vi.fn<SaveFile>(async () => undefined);

function createSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    durationMs: 12,
    finishedAt: "2026-11-01T00:00:01.000Z",
    host: "api.example.com",
    id: "session-1",
    method: "GET",
    path: "/image.png",
    protocol: "HTTP/1.1",
    responseMimeType: "image/png",
    sizeBytes: 5,
    startedAt: "2026-11-01T00:00:00.000Z",
    statusCode: 200,
    url: "https://api.example.com/image.png",
    ...overrides,
  };
}

function createDetail(overrides: Partial<SessionDetail> = {}): SessionDetail {
  return {
    cookies: [],
    id: "session-1",
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    summary: createSummary(),
    ...overrides,
  };
}

// P3: binary bodies used to be `atob`-decoded into a Latin-1 string and written
// as plain UTF-8 text, so images/fonts were corrupted on export. HAR supports
// `encoding: "base64"` for exactly this case.
describe("buildHarArchive body encoding", () => {
  it("exports a binary response as base64 with the encoding marker", () => {
    const archive = buildHarArchive([
      createDetail({
        responseBody: {
          base64Text: "aGVsbG8=",
          mimeType: "image/png",
          sizeBytes: 5,
        },
      }),
    ]);

    const content = archive.log.entries[0]?.response.content;
    expect(content).toMatchObject({ encoding: "base64", text: "aGVsbG8=", size: 5 });
  });

  it("keeps text bodies readable and does not mark them as base64", () => {
    const archive = buildHarArchive([
      createDetail({
        responseBody: { inlineText: "hi", mimeType: "text/plain", sizeBytes: 2 },
      }),
    ]);

    const content = archive.log.entries[0]?.response.content;
    expect(content).not.toHaveProperty("encoding");
    expect(content?.text).toBe("hi");
  });

  it("encodes a base64 request body in postData too", () => {
    const archive = buildHarArchive([
      createDetail({
        requestBody: { base64Text: "/w==", mimeType: "application/octet-stream", sizeBytes: 1 },
      }),
    ]);

    expect(archive.log.entries[0]?.request.postData).toMatchObject({
      encoding: "base64",
      text: "/w==",
    });
  });

  it("round-trips a binary body through the app's own HAR importer", () => {
    const base64Text = Buffer.from([0x00, 0xff, 0x10, 0x80]).toString("base64");
    const archive = buildHarArchive([
      createDetail({
        responseBody: { base64Text, mimeType: "application/octet-stream", sizeBytes: 4 },
      }),
    ]);

    const imported = parseHarArchive(JSON.stringify(archive));
    expect(imported[0]?.responseBody).toMatchObject({ base64Text, sizeBytes: 4 });
  });

  it("returns an empty text body when the body reference is missing", () => {
    expect(harBodyPayload(undefined)).toEqual({ text: "" });
  });
});

// P1-6: HAR export used to request raw + text + base64 for both directions and
// cache every hydrated detail in QueryClient. The loader now picks a single
// body representation per direction and the archive is serialized batch by
// batch without touching the query cache.
describe("loadSessionDetailForHar", () => {
  beforeEach(() => {
    commandMocks.getSessionDetail.mockReset();
    commandMocks.getSessionDetailContent.mockReset();
    commandMocks.isCapturedSessionNotFoundError.mockClear();
  });

  it("requests one text representation for deferred text bodies, never raw/base64", async () => {
    commandMocks.getSessionDetail.mockResolvedValue(
      createDetail({
        requestBody: {
          mimeType: "text/plain",
          sizeBytes: 7,
          textDeferred: true,
          base64Deferred: true,
        },
        responseBody: {
          mimeType: "application/json",
          sizeBytes: 8,
          textDeferred: true,
          base64Deferred: true,
        },
      }),
    );
    commandMocks.getSessionDetailContent.mockResolvedValue({
      sessionId: "session-1",
      requestBody: { inlineText: "request", textDeferred: false },
      responseBody: { inlineText: "response", textDeferred: false },
    });

    const detail = await loadSessionDetailForHar("session-1");

    expect(commandMocks.getSessionDetail).toHaveBeenCalledWith("session-1");
    expect(commandMocks.getSessionDetailContent).toHaveBeenCalledTimes(1);
    const request = commandMocks.getSessionDetailContent.mock.calls[0]?.[0] as Record<
      string,
      unknown
    >;
    expect(request).toEqual({
      sessionId: "session-1",
      includeRequestBodyText: true,
      includeResponseBodyText: true,
    });
    expect(request).not.toHaveProperty("includeRawRequest");
    expect(request).not.toHaveProperty("includeRawResponse");
    expect(request).not.toHaveProperty("includeRequestBodyBase64");
    expect(request).not.toHaveProperty("includeResponseBodyBase64");
    expect(detail.requestBody?.inlineText).toBe("request");
    expect(detail.requestBody?.base64Text).toBeUndefined();
    expect(detail.responseBody?.inlineText).toBe("response");
    expect(detail.responseBody?.base64Text).toBeUndefined();
    expect(detail.rawRequest).toBeUndefined();
    expect(detail.rawResponse).toBeUndefined();
  });

  it("falls back to base64 only for the body that has no renderable text", async () => {
    commandMocks.getSessionDetail.mockResolvedValue(
      createDetail({
        requestBody: { mimeType: "image/png", sizeBytes: 5, base64Deferred: true },
        responseBody: {
          mimeType: "text/plain",
          sizeBytes: 2,
          textDeferred: true,
          base64Deferred: true,
        },
      }),
    );
    commandMocks.getSessionDetailContent
      .mockResolvedValueOnce({
        sessionId: "session-1",
        responseBody: { inlineText: "ok", textDeferred: false },
      })
      .mockResolvedValueOnce({
        sessionId: "session-1",
        requestBody: { base64Text: "aGVsbG8=", base64Deferred: false },
      });

    const detail = await loadSessionDetailForHar("session-1");

    expect(commandMocks.getSessionDetailContent).toHaveBeenCalledTimes(2);
    expect(commandMocks.getSessionDetailContent.mock.calls[0]?.[0]).toEqual({
      sessionId: "session-1",
      includeResponseBodyText: true,
    });
    expect(commandMocks.getSessionDetailContent.mock.calls[1]?.[0]).toEqual({
      sessionId: "session-1",
      includeRequestBodyBase64: true,
    });
    expect(detail.requestBody?.base64Text).toBe("aGVsbG8=");
    expect(detail.requestBody?.inlineText).toBeUndefined();
    expect(detail.responseBody?.inlineText).toBe("ok");
    expect(detail.responseBody?.base64Text).toBeUndefined();
  });

  it("only requests base64 after a text request confirms the body is not text", async () => {
    commandMocks.getSessionDetail.mockResolvedValue(
      createDetail({
        requestBody: {
          mimeType: "application/octet-stream",
          sizeBytes: 4,
          textDeferred: true,
          base64Deferred: true,
        },
        responseBody: {
          mimeType: "text/plain",
          sizeBytes: 2,
          textDeferred: true,
          base64Deferred: true,
        },
      }),
    );
    commandMocks.getSessionDetailContent
      .mockResolvedValueOnce({
        sessionId: "session-1",
        requestBody: { textDeferred: false },
        responseBody: { inlineText: "ok", textDeferred: false },
      })
      .mockResolvedValueOnce({
        sessionId: "session-1",
        requestBody: { base64Text: "AAECAw==", base64Deferred: false },
      });

    const detail = await loadSessionDetailForHar("session-1");

    expect(commandMocks.getSessionDetailContent).toHaveBeenCalledTimes(2);
    expect(commandMocks.getSessionDetailContent.mock.calls[0]?.[0]).toEqual({
      sessionId: "session-1",
      includeRequestBodyText: true,
      includeResponseBodyText: true,
    });
    expect(commandMocks.getSessionDetailContent.mock.calls[1]?.[0]).toEqual({
      sessionId: "session-1",
      includeRequestBodyBase64: true,
    });
    expect(detail.requestBody?.base64Text).toBe("AAECAw==");
    expect(detail.responseBody?.inlineText).toBe("ok");
  });

  it("does not issue a content request when the lightweight detail already has text", async () => {
    commandMocks.getSessionDetail.mockResolvedValue(
      createDetail({
        requestBody: {
          mimeType: "text/plain",
          sizeBytes: 5,
          inlineText: "small",
          base64Deferred: true,
        },
        responseBody: {
          mimeType: "text/plain",
          sizeBytes: 6,
          inlineText: "answer",
          base64Deferred: true,
        },
      }),
    );

    const detail = await loadSessionDetailForHar("session-1");

    expect(commandMocks.getSessionDetailContent).not.toHaveBeenCalled();
    expect(detail.requestBody?.inlineText).toBe("small");
    expect(detail.responseBody?.inlineText).toBe("answer");
  });

  it("keeps summary-level data when the session vanishes before the content request", async () => {
    commandMocks.getSessionDetail.mockResolvedValue(
      createDetail({
        requestBody: {
          mimeType: "text/plain",
          sizeBytes: 5,
          textDeferred: true,
          base64Deferred: true,
        },
      }),
    );
    commandMocks.getSessionDetailContent.mockRejectedValue({ code: "SESSION_NOT_FOUND" });

    const detail = await loadSessionDetailForHar("session-1");

    expect(detail.id).toBe("session-1");
    const archive = buildHarArchive([detail]);
    expect(archive.log.entries[0]?.request.postData?._aiproxyTruncated).toBe(true);
    expect(parseHarArchive(JSON.stringify(archive))[0]?.requestBody).toMatchObject({
      sizeBytes: 5,
      truncated: true,
    });
    // No second (base64) request is issued for a session that no longer exists.
    expect(commandMocks.getSessionDetailContent).toHaveBeenCalledTimes(1);
  });

  it("propagates non-not-found content failures instead of exporting partial data", async () => {
    commandMocks.getSessionDetail.mockResolvedValue(
      createDetail({
        requestBody: {
          mimeType: "text/plain",
          sizeBytes: 5,
          textDeferred: true,
          base64Deferred: true,
        },
      }),
    );
    commandMocks.getSessionDetailContent.mockRejectedValue({
      code: "INTERNAL_ERROR",
      message: "db read failed",
    });

    await expect(loadSessionDetailForHar("session-1")).rejects.toEqual({
      code: "INTERNAL_ERROR",
      message: "db read failed",
    });
  });
});

describe("streamHarArchive and exportHarSessions batching", () => {
  it("serializes each batch before hydrating the next so bodies are released early", async () => {
    const sessions = Array.from({ length: 5 }, (_, index) =>
      createSummary({
        id: `s-${index}`,
        url: `https://api.example.com/s-${index}`,
      }),
    );
    const events: string[] = [];
    let inFlight = 0;
    let maxInFlight = 0;
    const loadDetail = vi.fn(async (session: SessionSummary) => {
      inFlight += 1;
      maxInFlight = Math.max(maxInFlight, inFlight);
      events.push(`load:${session.id}`);
      await new Promise((resolve) => setTimeout(resolve, 0));
      inFlight -= 1;
      return createDetail({
        id: session.id,
        summary: session,
        requestBody: { inlineText: "req", sizeBytes: 3 },
        responseBody: { inlineText: "res", sizeBytes: 3 },
      });
    });
    const chunks: string[] = [];

    const summary = await streamHarArchive(sessions, {
      batchSize: 2,
      loadDetail,
      onChunk: (chunk) => {
        chunks.push(chunk);
        const match = /\/s-(\d+)/.exec(chunk);
        if (match) events.push(`emit:${match[1]}`);
      },
    });

    expect(summary.sessionCount).toBe(5);
    expect(maxInFlight).toBeLessThanOrEqual(2);
    // Entry serialization of a batch happens before the next batch is loaded.
    expect(events.indexOf("emit:1")).toBeLessThan(events.indexOf("load:s-2"));
    expect(events.indexOf("emit:3")).toBeLessThan(events.indexOf("load:s-4"));

    const archive = JSON.parse(chunks.join(""));
    expect(archive.log.entries).toHaveLength(5);
    expect(archive.log.entries[0].request.url).toBe("https://api.example.com/s-0");
    expect(archive.log.entries[4].response.content.text).toBe("res");
  });

  it("hydrates in bounded batches, saves one valid HAR once and reports progress", async () => {
    const sessions = Array.from({ length: 7 }, (_, index) =>
      createSummary({
        id: `s-${index}`,
        url: `https://api.example.com/s-${index}`,
      }),
    );
    const progress: Array<[number, number]> = [];
    let inFlight = 0;
    let maxInFlight = 0;
    const loadDetail = vi.fn(async (session: SessionSummary) => {
      inFlight += 1;
      maxInFlight = Math.max(maxInFlight, inFlight);
      await new Promise((resolve) => setTimeout(resolve, 0));
      inFlight -= 1;
      return createDetail({
        id: session.id,
        summary: session,
        requestBody: { inlineText: "body", sizeBytes: 4 },
      });
    });
    const saveFile = createSaveFileMock();

    const result = await exportHarSessions(sessions, {
      fileName: "sessions.har",
      batchSize: 3,
      loadDetail,
      saveFile,
      onProgress: (completed, total) => progress.push([completed, total]),
    });

    expect(maxInFlight).toBeLessThanOrEqual(3);
    expect(loadDetail).toHaveBeenCalledTimes(7);
    expect(saveFile).toHaveBeenCalledTimes(1);
    expect(progress).toEqual([
      [3, 7],
      [6, 7],
      [7, 7],
    ]);

    const saved = saveFile.mock.calls[0]?.[0];
    expect(saved?.fileName).toBe("sessions.har");
    const archive = JSON.parse(saved?.content ?? "{}");
    expect(archive.log.entries).toHaveLength(7);
    expect(archive.log.entries[6].request.postData).toMatchObject({ text: "body" });
    expect(result).toEqual({
      fileName: "sessions.har",
      sessionCount: 7,
      contentLength: saved?.content.length,
    });
  });

  it("routes the default export through the non-caching single-representation loader", async () => {
    commandMocks.getSessionDetail.mockReset();
    commandMocks.getSessionDetailContent.mockReset();
    const sessions = [
      createSummary({ id: "h-1", url: "https://api.example.com/h-1" }),
      createSummary({ id: "h-2", url: "https://api.example.com/h-2" }),
    ];
    commandMocks.getSessionDetail.mockImplementation(async (id: string) =>
      createDetail({
        id,
        summary: createSummary({ id, url: `https://api.example.com/${id}` }),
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
      }),
    );
    commandMocks.getSessionDetailContent.mockImplementation(
      async (input: { sessionId: string }) => ({
        sessionId: input.sessionId,
        requestBody: { inlineText: "req", textDeferred: false },
        responseBody: { inlineText: "res", textDeferred: false },
      }),
    );
    const saveFile = createSaveFileMock();

    await exportHarSessions(sessions, { fileName: "x.har", saveFile, batchSize: 2 });

    expect(commandMocks.getSessionDetailContent).toHaveBeenCalledTimes(2);
    for (const call of commandMocks.getSessionDetailContent.mock.calls) {
      const request = call[0] as Record<string, unknown>;
      expect(request).not.toHaveProperty("includeRawRequest");
      expect(request).not.toHaveProperty("includeRawResponse");
      expect(request).not.toHaveProperty("includeRequestBodyBase64");
      expect(request).not.toHaveProperty("includeResponseBodyBase64");
    }
    const archive = JSON.parse(saveFile.mock.calls[0]?.[0].content ?? "{}");
    expect(
      archive.log.entries.map((entry: { request: { url: string } }) => entry.request.url),
    ).toEqual(["https://api.example.com/h-1", "https://api.example.com/h-2"]);
  });

  it("does nothing for an empty selection and writes no partial file on failure", async () => {
    const saveFile = createSaveFileMock();

    expect(await exportHarSessions([], { fileName: "empty.har", saveFile })).toBeNull();
    expect(saveFile).not.toHaveBeenCalled();

    await expect(
      exportHarSessions([createSummary({ id: "broken" })], {
        fileName: "broken.har",
        saveFile,
        loadDetail: async () => {
          throw new Error("detail load failed");
        },
      }),
    ).rejects.toThrow("detail load failed");
    expect(saveFile).not.toHaveBeenCalled();
  });

  it("exports a caller-held detail (e.g. a pending frame) without querying the backend", async () => {
    commandMocks.getSessionDetail.mockReset().mockRejectedValue({ code: "SESSION_NOT_FOUND" });
    commandMocks.getSessionDetailContent.mockReset();
    const summary = createSummary({
      id: "pending-1",
      url: "https://api.example.com/pending",
    });
    const pendingDetail = createDetail({
      id: "pending-1",
      summary,
      rawRequest: "POST /pending HTTP/1.1\r\nHost: api.example.com\r\n\r\n",
      requestBody: { inlineText: "draft body", sizeBytes: 10, mimeType: "text/plain" },
    });
    const saveFile = createSaveFileMock();

    const result = await exportHarSessions([summary], {
      fileName: "pending.har",
      saveFile,
      initialDetails: [pendingDetail],
    });

    expect(commandMocks.getSessionDetail).not.toHaveBeenCalled();
    expect(commandMocks.getSessionDetailContent).not.toHaveBeenCalled();
    expect(result?.sessionCount).toBe(1);
    const archive = JSON.parse(saveFile.mock.calls[0]?.[0].content ?? "{}");
    expect(archive.log.entries[0].request.postData).toMatchObject({ text: "draft body" });
  });
});

describe("native HAR export", () => {
  it("writes bounded chunks without splitting Unicode characters", async () => {
    const actions: HarExportInput[] = [];
    ipc.isTauriRuntime.mockReturnValueOnce(true);
    ipc.invoke.mockImplementation(async (_name, { input }: { input: HarExportInput }) => {
      actions.push(input);
      return input.action === "begin" ? 7 : null;
    });
    const inlineText = "😀".repeat(300_000);

    await exportHarSessions([createSummary()], {
      fileName: "large.har",
      loadDetail: async () => createDetail({ requestBody: { inlineText, sizeBytes: 1_200_000 } }),
    });

    expect(actions[0]).toEqual({ action: "begin", fileName: "large.har" });
    const chunks = actions.flatMap((input) => (input.action === "append" ? [input.chunk] : []));
    expect(chunks.length).toBeGreaterThan(1);
    for (const chunk of chunks) {
      const bytes = new TextEncoder().encode(chunk);
      expect(bytes.length).toBeLessThanOrEqual(1024 * 1024);
      expect(new TextDecoder().decode(bytes)).toBe(chunk);
    }
    expect(parseHarArchive(chunks.join(""))[0]?.requestBody?.inlineText).toBe(inlineText);
    expect(actions.at(-1)).toEqual({ action: "finish", id: 7 });
  });

  it("releases the native resource when detail loading fails", async () => {
    ipc.isTauriRuntime.mockReturnValueOnce(true);
    ipc.invoke.mockResolvedValueOnce(9).mockResolvedValueOnce(null);

    await expect(
      exportHarSessions([createSummary()], {
        fileName: "error.har",
        loadDetail: async () => {
          throw new Error("detail unavailable");
        },
      }),
    ).rejects.toThrow("detail unavailable");

    expect(ipc.invoke).toHaveBeenLastCalledWith("write_har_export", {
      input: { action: "cancel", id: 9 },
    });
  });
});

describe("HAR export body budget and truncation markers", () => {
  it("marks missing binary content without blocking a genuinely empty body", () => {
    expect(harBodyPayload({ sizeBytes: 3, base64Deferred: true })).toMatchObject({
      _aiproxyTruncated: true,
    });
    expect(harBodyPayload({ sizeBytes: 0, inlineText: "" })).toEqual({ text: "" });
  });

  it("preserves a dropped capture even when zero bytes survived", () => {
    const archive = buildHarArchive([
      createDetail({ requestBody: { sizeBytes: 0, inlineText: "", truncated: true } }),
    ]);
    expect(parseHarArchive(JSON.stringify(archive))[0]?.requestBody?.truncated).toBe(true);
  });

  it("guards older HAR requests with a declared body but no exported content", () => {
    const archive = buildHarArchive([
      createDetail({ requestBody: { sizeBytes: 3, inlineText: "abc" } }),
    ]);
    const request = archive.log.entries[0]!.request;
    request.postData!.text = "";
    expect(parseHarArchive(JSON.stringify(archive))[0]?.requestBody?.truncated).toBe(true);
    request.postData = undefined;
    expect(parseHarArchive(JSON.stringify(archive))[0]?.requestBody?.truncated).toBe(true);
    request.bodySize = -1;
    expect(parseHarArchive(JSON.stringify(archive))[0]?.requestBody).toBeUndefined();
  });

  it.each([
    [1, "/w=="],
    [2, "//8="],
    [3, "////"],
  ] as const)("uses canonical Base64 for a %i-byte prefix", (maxBytes, expected) => {
    const body = { base64Text: "/////w==", sizeBytes: 4 };

    const payload = harBodyPayload(body, { maxBytes });

    expect(payload.text).toBe(expected);
    expect(payload._aiproxyTruncated).toBe(true);
  });

  it("cancels before saving when the last batch has already been serialized", async () => {
    const controller = new AbortController();
    const saveFile = createSaveFileMock();

    const pending = exportHarSessions([createSummary()], {
      fileName: "cancel.har",
      signal: controller.signal,
      loadDetail: async () => createDetail(),
      onProgress: () => controller.abort(),
      saveFile,
    });

    await expect(pending).rejects.toThrow();
    expect(saveFile).not.toHaveBeenCalled();
  });

  it("leaves bodies within budget untouched", () => {
    expect(harBodyPayload({ inlineText: "hello", sizeBytes: 5 }, { maxBytes: 10 })).toEqual({
      text: "hello",
    });
  });

  it("clips oversized text on a UTF-8 boundary and marks the body", () => {
    const payload = harBodyPayload({ inlineText: "你好世界", sizeBytes: 12 }, { maxBytes: 4 });
    expect(payload.text).toBe("你");
    expect(payload.comment).toContain("4 bytes HAR export budget");
  });

  it("clips oversized base64 on a complete-group boundary and preserves decoded bytes", () => {
    const bytes = Uint8Array.from({ length: 10 }, (_, index) => index);
    const base64Text = Buffer.from(bytes).toString("base64");
    const payload = harBodyPayload({ base64Text, sizeBytes: 10 }, { maxBytes: 5 });

    expect(payload.encoding).toBe("base64");
    expect(payload.text.length % 4).toBe(0);
    expect(payload.text.endsWith("=")).toBe(true);
    expect(Buffer.from(payload.text, "base64").equals(Buffer.from(bytes.slice(0, 5)))).toBe(true);
    expect(payload.comment).toContain("5 bytes HAR export budget");
  });

  it("keeps padded base64 and text unchanged when the body exactly fits the budget", () => {
    const bytes = Uint8Array.from({ length: 10 }, (_, index) => index);
    const base64Text = Buffer.from(bytes).toString("base64");
    expect(harBodyPayload({ base64Text, sizeBytes: 10 }, { maxBytes: 10 })).toEqual({
      encoding: "base64",
      text: base64Text,
    });
    expect(harBodyPayload({ inlineText: "abcd", sizeBytes: 4 }, { maxBytes: 4 })).toEqual({
      text: "abcd",
    });
  });

  it("records capture-time truncation in the exported HAR even under the budget", () => {
    const archive = buildHarArchive([
      createDetail({
        responseBody: { inlineText: "partial", sizeBytes: 100, truncated: true },
      }),
    ]);

    expect(archive.log.entries[0]?.response.content).toMatchObject({
      text: "partial",
      comment: expect.stringContaining("capture limit"),
    });
  });

  it("clips bodies through buildHarArchive with a custom budget and remains importable", () => {
    const clipped = buildHarArchive(
      [
        createDetail({
          requestBody: { inlineText: "abcdefghij", sizeBytes: 10 },
        }),
      ],
      { bodyBytesBudget: 4 },
    );

    expect(clipped.log.entries[0]?.request.postData).toMatchObject({
      text: "abcd",
      comment: expect.stringContaining("HAR export budget"),
    });
    const imported = parseHarArchive(JSON.stringify(clipped));
    expect(imported[0]?.requestBody?.inlineText).toBe("abcd");
    expect(imported[0]?.requestBody?.truncated).toBe(true);
    expect(buildHarArchive(imported).log.entries[0]?.request.postData?._aiproxyTruncated).toBe(
      true,
    );
  });

  it("recognizes an older clipped prefix using only the legacy comment", () => {
    const archive = buildHarArchive([
      createDetail({ requestBody: { inlineText: "first", sizeBytes: 12, truncated: true } }),
    ]);
    const body = archive.log.entries[0]?.request.postData;
    if (body) delete body._aiproxyTruncated;

    const imported = parseHarArchive(JSON.stringify(archive));

    expect(imported[0]?.requestBody?.truncated).toBe(true);
  });
});

// Binary bodies must never go through `atob` → Latin-1 → UTF-8: that corrupts
// every byte >= 0x80. Text-only callers get "" for base64-only bodies; binary
// callers use the untouched base64 text / HAR `encoding: "base64"` path.
describe("body text helpers do not corrupt binary content", () => {
  const binaryBytes = Uint8Array.from([0x00, 0xff, 0x10, 0x80, 0x41]);
  const base64Text = Buffer.from(binaryBytes).toString("base64");

  it("returns inline text unchanged", () => {
    expect(getBodyText({ inlineText: "hello", sizeBytes: 5 })).toBe("hello");
    expect(getBodyText(undefined)).toBe("");
  });

  it("does not atob-decode base64-only bodies into a lossy Latin-1 string", () => {
    expect(getBodyText({ base64Text, sizeBytes: binaryBytes.length })).toBe("");
    expect(getBodyText({ inlineText: "", base64Text, sizeBytes: binaryBytes.length })).toBe("");
  });

  it("exposes the untouched base64 for binary-preserving callers", () => {
    expect(getBodyBase64({ base64Text, sizeBytes: binaryBytes.length })).toBe(base64Text);
    expect(getBodyBase64({ inlineText: "hello", sizeBytes: 5 })).toBe("");
    expect(getBodyBase64(undefined)).toBe("");
    expect(Buffer.from(getBodyBase64({ base64Text, sizeBytes: 5 }), "base64")).toEqual(
      Buffer.from(binaryBytes),
    );
  });

  it("does not inject corrupted Latin-1 bytes when building a cURL command for a base64 body", () => {
    const detail = createDetail({
      requestBody: { base64Text, mimeType: "application/octet-stream", sizeBytes: 5 },
    });
    const command = buildCurlCommand(detail);

    expect(command).toContain("curl");
    expect(command).not.toContain("ÿ");
    expect(command).not.toContain("\u00ff");
    // No lossy text body is emitted for binary content.
    expect(command).not.toContain("-d ");
    // The omission must be stated, not silent: a shell comment keeps the
    // command valid while telling the reader where the body went.
    expect(command).toContain("# binary request body omitted");
    expect(getBodyBase64(detail.requestBody)).toBe(base64Text);
  });

  it("still emits textual request bodies in cURL commands", () => {
    const detail = createDetail({
      requestBody: { inlineText: "plain body", mimeType: "text/plain", sizeBytes: 10 },
    });
    expect(buildCurlCommand(detail)).toContain("plain body");
  });
});
