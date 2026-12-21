import type {
  BodyReference,
  HeaderEntry,
  SessionDetail,
  TimingBreakdown,
} from "@aiproxy/shared-types";

import { inferProtocolMetadata, resolveHttpVersion } from "./session-protocol.helpers";

type HarHeader = {
  name?: string;
  value?: string;
};

type HarBody = {
  _aiproxyTruncated?: boolean;
  comment?: string;
  encoding?: string;
  mimeType?: string;
  text?: string;
};

/**
 * Upper bound for one imported HAR body, aligned with the proxy's
 * decompressed-body ceiling (64 MiB) and the Compose `bodyBase64` budget: a
 * multi-hundred-MiB body would otherwise flow into the renderer store and
 * later Repeat/Compose with several simultaneous in-memory copies of the
 * JSON IPC payload.
 */
export const MAX_IMPORTED_BODY_BYTES = 64 * 1024 * 1024;

type HarEntry = {
  startedDateTime?: string;
  time?: number;
  timings?: {
    connect?: number;
    dns?: number;
    receive?: number;
    send?: number;
    ssl?: number;
    wait?: number;
  };
  request?: {
    bodySize?: number;
    headers?: HarHeader[];
    httpVersion?: string;
    method?: string;
    postData?: HarBody;
    queryString?: HarHeader[];
    url?: string;
  };
  response?: {
    content?: HarBody & { size?: number };
    headers?: HarHeader[];
    status?: number;
  };
};

function coerceHeaders(headers: HarHeader[] | undefined): HeaderEntry[] {
  if (!Array.isArray(headers)) {
    return [];
  }

  return headers.flatMap((header) => {
    if (typeof header.name !== "string" || typeof header.value !== "string") {
      return [];
    }

    return [{ name: header.name, value: header.value }];
  });
}

function buildBodyReference(
  body: HarBody | undefined,
  fallbackSize = 0,
  entryIndex = 0,
): BodyReference | undefined {
  if (!body || typeof body.text !== "string") {
    return undefined;
  }

  // P3: HAR `text` is a JS string. Measuring it with `.length` counts UTF-16
  // code units, not bytes — CJK text was under-counted (1 char = 3 UTF-8 bytes)
  // and base64 payloads were over-counted by ~1.37x. Every other size in the
  // app is a UTF-8 byte count, so convert properly and keep `content.size` as a
  // lower bound (it can be the compressed wire size).
  const textBytes =
    body.encoding === "base64"
      ? base64DecodedByteLength(body.text)
      : new TextEncoder().encode(body.text).length;
  if (textBytes > MAX_IMPORTED_BODY_BYTES) {
    throw new HarImportError("bodyTooLarge", entryIndex);
  }
  const sizeBytes = Math.max(textBytes, fallbackSize);
  // Older AIProxy exports only carried a human-readable HAR comment.
  const truncated =
    body._aiproxyTruncated === true ||
    (typeof body.comment === "string" &&
      (/^Body was truncated to the .+ HAR export budget; only a prefix is exported\.$/.test(
        body.comment,
      ) ||
        /^Captured body was truncated at the .+ capture limit; only the captured prefix is exported\.$/.test(
          body.comment,
        )));
  const coverage = truncated ? { truncated: true } : {};

  if (body.encoding === "base64") {
    return {
      ...(body.mimeType ? { mimeType: body.mimeType } : {}),
      base64Text: body.text,
      ...coverage,
      sizeBytes,
    };
  }

  return {
    ...(body.mimeType ? { mimeType: body.mimeType } : {}),
    inlineText: body.text,
    ...coverage,
    sizeBytes,
  };
}

function base64DecodedByteLength(value: string): number {
  // Some HAR writers wrap base64 text at 76 columns; whitespace is not payload.
  const compact = value.replace(/\s+/g, "");
  const padding = compact.endsWith("==") ? 2 : compact.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((compact.length * 3) / 4) - padding);
}

function buildTimingBreakdown(entry: HarEntry): TimingBreakdown | undefined {
  const timings = entry.timings;

  if (!timings) {
    return undefined;
  }

  const connectMs =
    typeof timings.connect === "number" && timings.connect >= 0 ? timings.connect : undefined;
  const dnsMs = typeof timings.dns === "number" && timings.dns >= 0 ? timings.dns : undefined;
  const requestSendMs =
    typeof timings.send === "number" && timings.send >= 0 ? timings.send : undefined;
  const responseReadMs =
    typeof timings.receive === "number" && timings.receive >= 0 ? timings.receive : undefined;
  const tlsMs = typeof timings.ssl === "number" && timings.ssl >= 0 ? timings.ssl : undefined;
  const waitingMs =
    typeof timings.wait === "number" && timings.wait >= 0 ? timings.wait : undefined;
  const totalMs =
    typeof entry.time === "number" && entry.time >= 0
      ? entry.time
      : [connectMs, dnsMs, requestSendMs, responseReadMs, tlsMs, waitingMs]
          .filter((value): value is number => typeof value === "number")
          .reduce((sum, value) => sum + value, 0);

  if (
    connectMs === undefined &&
    dnsMs === undefined &&
    requestSendMs === undefined &&
    responseReadMs === undefined &&
    tlsMs === undefined &&
    waitingMs === undefined &&
    totalMs === 0
  ) {
    return undefined;
  }

  return {
    ...(connectMs !== undefined ? { connectMs } : {}),
    ...(dnsMs !== undefined ? { dnsMs } : {}),
    ...(requestSendMs !== undefined ? { requestSendMs } : {}),
    ...(responseReadMs !== undefined ? { responseReadMs } : {}),
    ...(tlsMs !== undefined ? { tlsMs } : {}),
    totalMs,
    ...(waitingMs !== undefined ? { waitingMs } : {}),
  };
}

function buildImportedId(index: number) {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `imported-har-${crypto.randomUUID()}`;
  }

  return `imported-har-${Date.now()}-${index}`;
}

/**
 * Structured HAR import failure kinds. The UI maps `kind` (plus
 * `entryIndex`) to a localized message — the parser itself must never
 * hardcode user-visible English text (review M-9).
 */
export type HarImportErrorKind =
  | "invalidJson"
  | "invalidHar"
  | "noEntries"
  | "invalidEntry"
  | "invalidUrl"
  | "bodyTooLarge";

export class HarImportError extends Error {
  readonly kind: HarImportErrorKind;
  // Zero-based index of the offending entry, when one can be named.
  // Declared `number | undefined` (not `?:`) because the repo compiles with
  // exactOptionalPropertyTypes.
  readonly entryIndex: number | undefined;

  constructor(kind: HarImportErrorKind, entryIndex?: number) {
    // English internal message: it surfaces in logs/dev console only — the
    // snackbar renders the localized message for `kind` instead.
    super(
      entryIndex === undefined
        ? `HAR import failed: ${kind}`
        : `HAR import failed: ${kind} (entry ${entryIndex + 1})`,
    );
    this.name = "HarImportError";
    this.kind = kind;
    this.entryIndex = entryIndex;
  }
}

/**
 * Parse an entry's request URL.
 *
 * P3: a single malformed URL used to throw the browser's bare `Invalid URL`
 * (English, no entry number), aborting the whole import with no hint about which
 * record was broken. Surface the entry number instead.
 */
function parseRequestUrl(url: string, index: number): URL {
  try {
    return new URL(url);
  } catch {
    throw new HarImportError("invalidUrl", index);
  }
}

function parseHarEntry(entry: HarEntry, index: number): SessionDetail {
  const request = entry.request;

  if (!request || typeof request.method !== "string" || typeof request.url !== "string") {
    throw new HarImportError("invalidEntry", index);
  }

  const parsedUrl = parseRequestUrl(request.url, index);
  const startedAt =
    typeof entry.startedDateTime === "string" &&
    !Number.isNaN(new Date(entry.startedDateTime).getTime())
      ? entry.startedDateTime
      : new Date().toISOString();
  const durationMs = typeof entry.time === "number" && entry.time >= 0 ? entry.time : 0;
  const finishedAt = new Date(new Date(startedAt).getTime() + durationMs).toISOString();
  const sessionId = buildImportedId(index);
  const queryParams =
    request.queryString && request.queryString.length > 0
      ? coerceHeaders(request.queryString)
      : Array.from(parsedUrl.searchParams.entries(), ([name, value]) => ({ name, value }));
  const requestHeaders = coerceHeaders(request.headers);
  const responseHeaders = coerceHeaders(entry.response?.headers);
  // Older exports could retain a positive wire size but lose postData while
  // fetching deferred content. A wire size of -1 means unknown in HAR.
  const declaredSize = request.bodySize;
  const requestSize =
    typeof declaredSize === "number" && Number.isSafeInteger(declaredSize) && declaredSize > 0
      ? declaredSize
      : 0;
  const parsedRequest = buildBodyReference(request.postData, 0, index);
  const requestBody =
    !parsedRequest?.sizeBytes && (requestSize > 0 || request.postData?._aiproxyTruncated === true)
      ? { ...parsedRequest, sizeBytes: requestSize, truncated: true }
      : parsedRequest;
  const responseBody = buildBodyReference(
    entry.response?.content,
    entry.response?.content?.size,
    index,
  );
  const timing = buildTimingBreakdown(entry);
  const protocol = parsedUrl.protocol.replace(":", "");
  const harHttpVersion = request?.httpVersion || "HTTP/1.1";
  const protocolMetadata = inferProtocolMetadata(protocol, request.url);

  return {
    cookies: [],
    id: sessionId,
    queryParams,
    ...(requestBody ? { requestBody } : {}),
    requestHeaders,
    ...(responseBody ? { responseBody } : {}),
    responseHeaders,
    summary: {
      durationMs,
      finishedAt,
      host: parsedUrl.host,
      id: sessionId,
      method: request.method,
      path: `${parsedUrl.pathname || "/"}${parsedUrl.search}`,
      protocol,
      scheme: protocolMetadata.scheme,
      httpVersion: resolveHttpVersion(harHttpVersion, harHttpVersion.toLowerCase()),
      transportProtocol: protocolMetadata.transportProtocol,
      applicationProtocol: protocolMetadata.applicationProtocol,
      sizeBytes:
        responseBody?.sizeBytes ??
        (typeof entry.response?.content?.size === "number" ? entry.response.content.size : 0),
      startedAt,
      statusCode: typeof entry.response?.status === "number" ? entry.response.status : 0,
      url: request.url,
      ...(entry.response?.content?.mimeType
        ? { responseMimeType: entry.response.content.mimeType }
        : {}),
    },
    ...(timing ? { timing } : {}),
  };
}

export function parseHarArchive(contents: string): SessionDetail[] {
  let parsed: unknown;

  try {
    parsed = JSON.parse(contents);
  } catch {
    throw new HarImportError("invalidJson");
  }

  if (
    typeof parsed !== "object" ||
    parsed === null ||
    !("log" in parsed) ||
    typeof parsed.log !== "object" ||
    parsed.log === null ||
    !("entries" in parsed.log) ||
    !Array.isArray(parsed.log.entries)
  ) {
    throw new HarImportError("invalidHar");
  }

  if (parsed.log.entries.length === 0) {
    throw new HarImportError("noEntries");
  }

  return parsed.log.entries.map((entry, index) => parseHarEntry(entry as HarEntry, index));
}
