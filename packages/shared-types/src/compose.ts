import {
  type BodyReference,
  type HeaderEntry,
  isHeaderEntry,
  type SessionDetail,
} from "./sessions";

export type ComposedRequestInput = {
  workspaceId: string;
  method: string;
  url: string;
  headers: HeaderEntry[];
  body?: string;
  /**
   * Raw request body bytes encoded as standard base64 (used by Repeat/Compose
   * for binary or base64-only captured bodies). When present it takes
   * precedence over `body` and is sent byte-for-byte.
   */
  bodyBase64?: string;
  /** Structured multipart parts for the Rust byte builder (C3/D1). */
  multipartEntries?: MultipartEntry[];
};

export type MultipartTextPart = {
  kind: "text";
  name: string;
  value: string;
};

export type MultipartFilePart = {
  kind: "file";
  name: string;
  fileName: string;
  fileToken: string;
  contentType?: string;
};

export type MultipartEntry = MultipartTextPart | MultipartFilePart;

/** Renderer-side representation of an attached file (metadata only, D1). */
export type FormFileEntry = {
  name: string;
  fileName: string;
  /** Backend-issued one-time capability; never a filesystem path. */
  fileToken: string;
  contentType?: string;
};

// ---------------------------------------------------------------------------
// Breakpoint types
// ---------------------------------------------------------------------------

export function isComposedRequestInput(value: unknown): value is ComposedRequestInput {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Partial<ComposedRequestInput>;
  return (
    typeof candidate.workspaceId === "string" &&
    typeof candidate.method === "string" &&
    typeof candidate.url === "string" &&
    Array.isArray(candidate.headers) &&
    candidate.headers.every(isHeaderEntry) &&
    (candidate.body === undefined || typeof candidate.body === "string") &&
    (candidate.bodyBase64 === undefined || typeof candidate.bodyBase64 === "string") &&
    (candidate.multipartEntries === undefined ||
      (Array.isArray(candidate.multipartEntries) &&
        candidate.multipartEntries.every(
          (entry) =>
            (entry.kind === "text" &&
              typeof entry.name === "string" &&
              typeof entry.value === "string") ||
            (entry.kind === "file" &&
              typeof entry.name === "string" &&
              typeof entry.fileName === "string" &&
              typeof entry.fileToken === "string"),
        )))
  );
}

function estimateBase64DecodedBytes(base64: string): number {
  const padding = base64.endsWith("==") ? 2 : base64.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((base64.length * 3) / 4) - padding);
}

export function createMockComposeSessionDetail(input: ComposedRequestInput): SessionDetail {
  const now = new Date().toISOString();
  const id = "mock-compose-" + Math.random().toString(36).slice(2, 10);
  const url = new URL(input.url);
  const scheme = url.protocol.replace(":", "");
  const contentTypeHeader = input.headers.find(
    (header) => header.name.toLowerCase() === "content-type",
  )?.value;
  const requestBody: BodyReference | undefined =
    input.bodyBase64 !== undefined && input.bodyBase64.length > 0
      ? {
          base64Text: input.bodyBase64,
          sizeBytes: estimateBase64DecodedBytes(input.bodyBase64),
          mimeType: contentTypeHeader ?? "application/octet-stream",
        }
      : input.body
        ? {
            inlineText: input.body,
            sizeBytes: input.body.length,
            mimeType: "text/plain",
          }
        : undefined;
  return {
    id,
    summary: {
      id,
      method: input.method,
      host: url.host,
      path: url.pathname,
      protocol: scheme,
      scheme: scheme === "https" ? "https" : "http",
      httpVersion: "1.1",
      transportProtocol: "tcp",
      applicationProtocol: "http",
      startedAt: now,
      finishedAt: now,
      durationMs: 42,
      sizeBytes: 128,
      statusCode: 200,
      url: input.url,
      responseMimeType: "application/json",
    },
    requestHeaders: input.headers,
    responseHeaders: [
      { name: "content-type", value: "application/json" },
      { name: "x-mock", value: "true" },
    ],
    queryParams: [],
    cookies: [],
    ...(requestBody ? { requestBody } : {}),
    responseBody: {
      inlineText: JSON.stringify(
        { ok: true, method: input.method, url: input.url, mock: true },
        null,
        2,
      ),
      sizeBytes: 128,
      mimeType: "application/json",
    },
    timing: { totalMs: 42, waitingMs: 30, responseReadMs: 12 },
  };
}
