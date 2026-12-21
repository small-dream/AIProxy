import type {
  ProtobufDecodeResult,
  ProtobufPart,
  SessionDetail,
  SessionSummary,
} from "@aiproxy/shared-types";
import { mergeSessionDetailContent } from "@aiproxy/shared-types";

import { generateCurlCommand } from "@/features/compose/curl-export";
import { downloadTextFile } from "@/lib/download";
import { openHarExport } from "@/services/commands/files";
import { isTauriRuntime } from "@/services/commands/runtime";
import {
  getSessionDetail,
  getSessionDetailContent,
  isCapturedSessionNotFoundError,
} from "@/services/commands/sessions";

import { getSessionProtocolMetadata } from "./session-protocol.helpers";
import { isProtobufSession } from "@aiproxy/shared-types";

/**
 * P1-6 export budgets and batching.
 *
 * The former `loadSessionDetailsBatched` requested raw + text + base64 for both
 * directions of every session and wrote all of them into the TanStack Query
 * cache, then built one giant `SessionDetail[]` + HAR object + JSON string.
 * The exporter now:
 *
 * - never asks for raw request/response text (HAR does not contain it);
 * - requests one representation per body direction — inline text first, and
 *   only falls back to base64 when the body is not renderable text — so the
 *   same body never exists as text + base64 at once;
 * - hydrates a bounded batch, serializes each entry to a JSON chunk, drops the
 *   detail reference, and only then fetches the next batch, never touching the
 *   Query cache;
 * - clips bodies to a documented export budget (matching the 20 MiB capture
 *   cap) and records a HAR `comment` whenever a body was cut or captured
 *   truncated, instead of silently emitting a partial body.
 *
 * Desktop exports write bounded IPC chunks. The browser preview and test
 * save callback still accept a single document.
 */
export const EXPORT_BATCH_SIZE = 5;

/** Per-body budget applied to request and response bodies in an exported HAR. */
export const HAR_EXPORT_BODY_BUDGET_BYTES = 20 * 1024 * 1024;

const HAR_EXPORT_BODY_BUDGET_LABEL = "20 MiB";

export function buildSessionSnapshot(
  details: SessionDetail[],
  protobufBySession?: Readonly<Record<string, HarProtobufEntryResults>>,
) {
  return {
    exportedAt: new Date().toISOString(),
    sessionCount: details.length,
    sessions: details.map((detail) => {
      const protobuf = protobufBySession?.[detail.id];
      if (!protobuf) return detail;
      const extension = buildProtobufHarExtension(protobuf);
      // Snapshot extension follows the same confirmed-only default projection
      // contract as the HAR extension; unconfirmed/error parts carry no values.
      return {
        ...detail,
        ...(extension.request || extension.response || extension.errors.length > 0
          ? {
              protobuf: {
                projection: extension.projection,
                visibleFieldsOnly: extension.visibleFieldsOnly,
                partial: extension.partial,
                ...(extension.bodyCoverage ? { bodyCoverage: extension.bodyCoverage } : {}),
                ...(extension.termination ? { termination: extension.termination } : {}),
                ...(extension.request ? { request: extension.request } : {}),
                ...(extension.response ? { response: extension.response } : {}),
                errors: extension.errors,
              },
            }
          : {}),
      };
    }),
  };
}

export function buildCurlCommand(detail: SessionDetail) {
  // Compute the text body once instead of calling the helper twice in the
  // conditional and the object literal.
  const bodyText = getBodyText(detail.requestBody);

  // A base64-only body has no safe text representation, so it is omitted
  // from the command. Say so with a shell comment instead of dropping the
  // body silently — the command stays valid and the reader knows where the
  // payload went.
  const note =
    !bodyText && detail.requestBody?.base64Text !== undefined
      ? "# binary request body omitted (base64-only captured body)\n"
      : "";

  return `${note}${generateCurlCommand({
    method: detail.summary.method,
    url: detail.summary.url,
    headers: detail.requestHeaders,
    ...(bodyText ? { body: bodyText } : {}),
  })}`;
}

export function buildCurlBundle(details: SessionDetail[]) {
  return details.map((detail) => buildCurlCommand(detail));
}

export interface BuildHarArchiveOptions {
  /** Per-body byte budget; exposed for tests. Defaults to 20 MiB. */
  bodyBytesBudget?: number | undefined;
  /** Explicit opt-in: add `_aiproxy.protobuf` decoded extension. Default off. */
  includeProtobufDecoded?: boolean | undefined;
  /** Pre-decoded results for one entry (batch export supplies these). */
  protobufResults?: HarProtobufEntryResults | undefined;
}

export type HarProtobufPartResult =
  | { result: ProtobufDecodeResult }
  | { error: { code: string; message: string } };

export interface HarProtobufEntryResults {
  request?: HarProtobufPartResult | undefined;
  response?: HarProtobufPartResult | undefined;
}

export type HarProtobufDecoder = (input: {
  sessionId: string;
  part: ProtobufPart;
}) => Promise<ProtobufDecodeResult>;

export interface HarProtobufExportExtension {
  projection: "redacted-text";
  partial: boolean;
  /** Only the type-aware default projection is exported; raw bytes/map keys stay out. */
  visibleFieldsOnly: true;
  bodyCoverage?: {
    request?: ProtobufDecodeResult["bodyCoverage"];
    response?: ProtobufDecodeResult["bodyCoverage"];
    complete: boolean;
    reasons: string[];
  };
  termination?: {
    request?: ProtobufDecodeResult["termination"];
    response?: ProtobufDecodeResult["termination"];
  };
  request?: HarProtobufPartResult | undefined;
  response?: HarProtobufPartResult | undefined;
  errors: Array<{ part: ProtobufPart; code: string; message: string }>;
}

export function buildHarEntry(detail: SessionDetail, options: BuildHarArchiveOptions = {}) {
  return buildHarEntryObject(detail, options);
}

function buildHarEntryObject(detail: SessionDetail, options: BuildHarArchiveOptions) {
  const protocolMetadata = getSessionProtocolMetadata(detail.summary);
  const httpVersion = `HTTP/${protocolMetadata.httpVersion}`;
  const bodyOptions: HarBodyPayloadOptions = {
    maxBytes: options.bodyBytesBudget ?? HAR_EXPORT_BODY_BUDGET_BYTES,
  };

  const protobufExtension =
    options.includeProtobufDecoded === true && options.protobufResults
      ? buildProtobufHarExtension(options.protobufResults)
      : undefined;
  return {
    startedDateTime: detail.summary.startedAt,
    time: detail.summary.durationMs,
    request: {
      method: detail.summary.method,
      url: detail.summary.url,
      httpVersion,
      headers: detail.requestHeaders.map((header) => ({
        name: header.name,
        value: header.value,
      })),
      queryString: detail.queryParams.map((query) => ({
        name: query.name,
        value: query.value,
      })),
      headersSize: -1,
      bodySize: detail.requestBody?.sizeBytes ?? 0,
      postData: detail.requestBody
        ? {
            mimeType: detail.requestBody.mimeType ?? "application/octet-stream",
            ...harBodyPayload(detail.requestBody, bodyOptions),
          }
        : undefined,
    },
    response: {
      status: detail.summary.statusCode,
      statusText: "",
      httpVersion,
      headers: detail.responseHeaders.map((header) => ({
        name: header.name,
        value: header.value,
      })),
      content: {
        size: detail.responseBody?.sizeBytes ?? detail.summary.sizeBytes,
        mimeType:
          detail.responseBody?.mimeType ??
          detail.summary.responseMimeType ??
          "application/octet-stream",
        ...harBodyPayload(detail.responseBody, bodyOptions),
      },
      redirectURL: "",
      headersSize: -1,
      bodySize: detail.responseBody?.sizeBytes ?? detail.summary.sizeBytes,
    },
    cache: {},
    timings: {
      blocked: 0,
      dns: detail.timing?.dnsMs ?? 0,
      connect: detail.timing?.connectMs ?? 0,
      send: detail.timing?.requestSendMs ?? 0,
      wait: detail.timing?.waitingMs ?? 0,
      receive: detail.timing?.responseReadMs ?? 0,
      ssl: detail.timing?.tlsMs ?? 0,
    },
    ...(protobufExtension ? { _aiproxy: { protobuf: protobufExtension } } : {}),
  };
}

export function buildProtobufHarExtension(
  results: HarProtobufEntryResults,
): HarProtobufExportExtension {
  const errors: HarProtobufExportExtension["errors"] = [];
  const normalizePart = (
    part: ProtobufPart,
    value: HarProtobufPartResult | undefined,
  ): HarProtobufPartResult | undefined => {
    if (!value) return undefined;
    if ("error" in value) {
      errors.push({ part, ...value.error });
      return value;
    }
    if (value.result.resolution !== "confirmed") {
      const error = {
        code: "PROTOBUF_TYPE_UNCONFIRMED",
        message: "Only confirmed Protobuf bindings are included in exports.",
      };
      errors.push({ part, ...error });
      return { error };
    }
    return value;
  };
  const requestPart = normalizePart("request", results.request);
  const responsePart = normalizePart("response", results.response);
  const requestResult = requestPart && "result" in requestPart ? requestPart.result : undefined;
  const responseResult = responsePart && "result" in responsePart ? responsePart.result : undefined;
  const reasons = new Set<string>();
  for (const result of [requestResult, responseResult]) {
    if (!result) continue;
    for (const [key, enabled] of Object.entries(result.bodyCoverage.reasons)) {
      if (enabled) reasons.add(key);
    }
    if (result.bodyAvailability === "bodyUnavailable") reasons.add("bodyUnavailable");
    if (result.partial && reasons.size === 0) reasons.add("partial");
  }
  const complete =
    errors.length === 0 &&
    (!requestResult || requestResult.bodyCoverage.complete) &&
    (!responseResult || responseResult.bodyCoverage.complete) &&
    (!requestResult || !requestResult.partial) &&
    (!responseResult || !responseResult.partial);
  return {
    projection: "redacted-text",
    visibleFieldsOnly: true,
    partial: !complete,
    ...(requestResult || responseResult
      ? {
          bodyCoverage: {
            ...(requestResult ? { request: requestResult.bodyCoverage } : {}),
            ...(responseResult ? { response: responseResult.bodyCoverage } : {}),
            complete,
            reasons: Array.from(reasons),
          },
          termination: {
            ...(requestResult ? { request: requestResult.termination } : {}),
            ...(responseResult ? { response: responseResult.termination } : {}),
          },
        }
      : {}),
    ...(requestPart ? { request: requestPart } : {}),
    ...(responsePart ? { response: responsePart } : {}),
    errors,
  };
}

export function buildHarArchive(details: SessionDetail[], options: BuildHarArchiveOptions = {}) {
  return {
    log: {
      version: "1.2",
      creator: {
        name: "AIProxy",
        version: __APP_VERSION__,
      },
      entries: details.map((detail) => buildHarEntry(detail, options)),
    },
  };
}

export interface HarBodyPayloadOptions {
  /**
   * Maximum bytes of body content kept for this body. Content beyond the
   * budget is clipped on a UTF-8/base64 boundary and marked with a HAR
   * `comment`. Defaults to `HAR_EXPORT_BODY_BUDGET_BYTES` (20 MiB).
   */
  maxBytes?: number | undefined;
}

export type HarBodyPayload = {
  encoding?: "base64";
  text: string;
  comment?: string;
  _aiproxyTruncated?: true;
};

/**
 * HAR body payload for `postData` / `content`.
 *
 * P3: HAR allows `encoding: "base64"` for bodies that are not text. The exporter
 * used to run base64 through `atob` and write the resulting Latin-1 string as
 * plain UTF-8 text, so every binary body (images, fonts, archives) was corrupted
 * and could not round-trip through this app's own importer or another HAR tool.
 * Text bodies keep their readable inline text.
 *
 * P1-6: bodies above the export budget are clipped instead of allowing a
 * single body (e.g. an oversized imported HAR body) to bypass the documented
 * memory budget. A `comment` records both export clipping and capture-time
 * truncation so consumers can distinguish a complete body from a prefix.
 */
export function harBodyPayload(
  body: SessionDetail["requestBody"] | SessionDetail["responseBody"],
  options: HarBodyPayloadOptions = {},
): HarBodyPayload {
  if (!body) {
    return { text: "" };
  }

  const maxBytes = Math.max(0, Math.floor(options.maxBytes ?? HAR_EXPORT_BODY_BUDGET_BYTES));
  const captureTruncated = body.truncated === true;

  // The row can disappear between the metadata and deferred content reads.
  // Never turn a missing payload into an apparently complete empty request.
  if ((body.sizeBytes > 0 || captureTruncated) && !body.inlineText && !body.base64Text) {
    return {
      text: "",
      _aiproxyTruncated: true,
      comment: "Body content was unavailable during HAR export.",
    };
  }

  if (body.inlineText !== undefined && (body.inlineText || !body.base64Text)) {
    const clipped = truncateTextToUtf8Budget(body.inlineText, maxBytes);
    return attachHarTruncationComment(
      { text: clipped.text },
      clipped.truncated,
      captureTruncated,
      maxBytes,
    );
  }
  if (body.base64Text !== undefined) {
    const clipped = truncateBase64ToByteBudget(body.base64Text, maxBytes);
    return attachHarTruncationComment(
      { encoding: "base64" as const, text: clipped.text },
      clipped.truncated,
      captureTruncated,
      maxBytes,
    );
  }

  return { text: "" };
}

function attachHarTruncationComment(
  payload: { text: string; encoding?: "base64" },
  clippedByBudget: boolean,
  captureTruncated: boolean,
  maxBytes: number,
): HarBodyPayload {
  if (clippedByBudget) {
    return {
      ...payload,
      _aiproxyTruncated: true,
      comment: `Body was truncated to the ${formatBudgetLabel(maxBytes)} HAR export budget; only a prefix is exported.`,
    };
  }
  if (captureTruncated) {
    return { ...payload, _aiproxyTruncated: true, comment: buildCaptureTruncatedComment(maxBytes) };
  }
  return payload;
}

function buildCaptureTruncatedComment(maxBytes: number): string {
  return `Captured body was truncated at the ${formatBudgetLabel(maxBytes)} capture limit; only the captured prefix is exported.`;
}

function formatBudgetLabel(maxBytes: number): string {
  if (maxBytes === HAR_EXPORT_BODY_BUDGET_BYTES) {
    return HAR_EXPORT_BODY_BUDGET_LABEL;
  }
  if (maxBytes >= 1024 * 1024) {
    return `${Number((maxBytes / (1024 * 1024)).toFixed(1))} MiB`;
  }
  if (maxBytes >= 1024) {
    return `${Number((maxBytes / 1024).toFixed(1))} KiB`;
  }
  return `${maxBytes} bytes`;
}

function truncateTextToUtf8Budget(
  text: string,
  maxBytes: number,
): { text: string; truncated: boolean } {
  if (text.length === 0) {
    return { text, truncated: false };
  }
  if (maxBytes <= 0) {
    return { text: "", truncated: true };
  }

  // Fast paths for ordinary small bodies: every UTF-16 code unit encodes to at
  // most 3 UTF-8 bytes, and at least 1 byte, so these bounds decide without a
  // full encode copy.
  if (text.length * 3 <= maxBytes) {
    return { text, truncated: false };
  }

  // Every code unit costs at least one UTF-8 byte, so when the string itself is
  // longer than the byte budget, the cut lies inside its first `maxBytes` code
  // units. Encode only that prefix instead of copying a potentially unbounded
  // imported body in full.
  const prefixWasClipped = text.length > maxBytes;
  let candidate = prefixWasClipped ? text.slice(0, maxBytes) : text;
  if (prefixWasClipped) {
    const lastCodeUnit = candidate.charCodeAt(candidate.length - 1);
    if (lastCodeUnit >= 0xd800 && lastCodeUnit <= 0xdbff) {
      // Do not leave half of a surrogate pair: TextEncoder would turn it into
      // U+FFFD and the exported prefix would gain a replacement character.
      candidate = candidate.slice(0, -1);
    }
  }

  const encoded = new TextEncoder().encode(candidate);
  if (!prefixWasClipped && encoded.length <= maxBytes) {
    return { text, truncated: false };
  }

  if (prefixWasClipped && encoded.length <= maxBytes) {
    // All-ASCII candidate filled the budget exactly; the original is longer.
    return { text: candidate, truncated: true };
  }

  // Never cut through a multi-byte UTF-8 sequence: back up to the leading byte
  // of the code point that would have straddled the budget.
  let cut = Math.min(maxBytes, encoded.length);
  let lead = cut - 1;
  while (lead >= 0 && (encoded[lead]! & 0xc0) === 0x80) {
    lead -= 1;
  }
  if (lead >= 0) {
    const byte = encoded[lead]!;
    const sequenceLength =
      byte < 0x80 ? 1 : byte >= 0xf0 ? 4 : byte >= 0xe0 ? 3 : byte >= 0xc0 ? 2 : 1;
    if (lead + sequenceLength > cut) {
      cut = lead;
    }
  }

  return {
    text: new TextDecoder().decode(encoded.slice(0, cut)),
    truncated: true,
  };
}

function truncateBase64ToByteBudget(
  base64: string,
  maxBytes: number,
): { text: string; truncated: boolean } {
  const compact = /\s/.test(base64) ? base64.replace(/\s+/g, "") : base64;
  const decodedBytes = compactBase64DecodedLength(compact);
  const safeMaxBytes = Math.max(0, Math.floor(maxBytes));

  if (decodedBytes <= safeMaxBytes) {
    return { text: base64, truncated: false };
  }

  const fullGroups = Math.floor(safeMaxBytes / 3);
  const remainderBytes = safeMaxBytes % 3;
  const end = fullGroups * 4;
  let clipped = compact.slice(0, end);
  if (remainderBytes !== 0) {
    // Re-encode only the last group so omitted bytes cannot leak into pad bits.
    const tail = atob(compact.slice(end, end + 4));
    clipped += btoa(tail.slice(0, remainderBytes));
  }
  return { text: clipped, truncated: true };
}

function compactBase64DecodedLength(compact: string): number {
  if (compact.length === 0) {
    return 0;
  }
  const padding = compact.endsWith("==") ? 2 : compact.endsWith("=") ? 1 : 0;
  return Math.max(0, Math.floor((compact.length * 3) / 4) - padding);
}

export function buildHarExportFilename(scope: "request" | "host" | "sessions", label?: string) {
  const normalizedLabel = label
    ?.replace(/[^a-zA-Z0-9.-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .toLowerCase();
  const filenameParts = ["aiproxy", scope];

  if (normalizedLabel) {
    filenameParts.push(normalizedLabel);
  }

  filenameParts.push(String(Date.now()));

  return `${filenameParts.join("-")}.har`;
}

/**
 * Lossless text view of a captured body, for callers that can only carry text
 * (cURL export, response-file text save).
 *
 * Only `inlineText` has an unambiguous string form. `base64Text` is raw bytes:
 * the old `atob` fallback returned a Latin-1 string which callers then encoded
 * as UTF-8, corrupting every byte >= 0x80. There is no lossless string form for
 * a binary body in a text channel, so this returns "" for base64-only bodies
 * instead of silently corrupting them; binary-safe callers must use
 * `getBodyBase64` (or the HAR exporter's `encoding: "base64"` path).
 */
export function getBodyText(body: SessionDetail["requestBody"] | SessionDetail["responseBody"]) {
  return body?.inlineText ?? "";
}

/**
 * Base64 view of a captured body for binary-preserving callers. Never decodes
 * to a Latin-1 string. Returns "" when the body has no captured base64 content.
 */
export function getBodyBase64(body: SessionDetail["requestBody"] | SessionDetail["responseBody"]) {
  return body?.base64Text ?? "";
}

export type HarExportDetailLoader = (
  session: SessionSummary,
  signal?: AbortSignal,
) => Promise<SessionDetail>;

function throwIfAborted(signal?: AbortSignal): void {
  if (!signal?.aborted) {
    return;
  }
  throw signal.reason instanceof Error ? signal.reason : new Error("HAR export aborted");
}

/**
 * Load the data a HAR entry needs without caching large bodies in QueryClient.
 *
 * HAR entries do not contain raw HTTP text, so raw request/response are never
 * requested. For each direction only one body representation is fetched:
 * inline text when the body is renderable text, otherwise its base64 form.
 * A second content request is only issued when the text request came back
 * without inline text (i.e. the body is not renderable as text).
 */
export async function loadSessionDetailForHar(
  session: SessionSummary | string,
  signal?: AbortSignal,
  initialDetail?: SessionDetail,
): Promise<SessionDetail> {
  const sessionId = typeof session === "string" ? session : session.id;
  throwIfAborted(signal);

  // A detail already held by the caller (e.g. the selected-session preview or
  // a pending composed frame that has no DB row yet) can seed the export. It
  // is read locally only; the loader never writes it back into QueryClient.
  let detail =
    initialDetail && initialDetail.id === sessionId
      ? initialDetail
      : await getSessionDetail(sessionId);
  throwIfAborted(signal);

  const needsRequestText = Boolean(
    detail.requestBody?.textDeferred && detail.requestBody.inlineText === undefined,
  );
  const needsResponseText = Boolean(
    detail.responseBody?.textDeferred && detail.responseBody.inlineText === undefined,
  );

  if (needsRequestText || needsResponseText) {
    try {
      const patch = await getSessionDetailContent({
        sessionId,
        ...(needsRequestText ? { includeRequestBodyText: true } : {}),
        ...(needsResponseText ? { includeResponseBodyText: true } : {}),
      });
      detail = mergeSessionDetailContent(detail, patch);
    } catch (error) {
      if (!isCapturedSessionNotFoundError(error)) {
        throw error;
      }
      // The session was deleted between the two commands. The summary-level
      // metadata already loaded is still exportable; do not fail the batch and
      // do not issue more body requests for a vanished row.
      return detail;
    }
    throwIfAborted(signal);
  }

  const needsRequestBase64 = bodyNeedsBase64(detail.requestBody);
  const needsResponseBase64 = bodyNeedsBase64(detail.responseBody);

  if (needsRequestBase64 || needsResponseBase64) {
    try {
      const patch = await getSessionDetailContent({
        sessionId,
        ...(needsRequestBase64 ? { includeRequestBodyBase64: true } : {}),
        ...(needsResponseBase64 ? { includeResponseBodyBase64: true } : {}),
      });
      detail = mergeSessionDetailContent(detail, patch);
    } catch (error) {
      if (!isCapturedSessionNotFoundError(error)) {
        throw error;
      }
    }
    throwIfAborted(signal);
  }

  return detail;
}

function bodyNeedsBase64(
  body: SessionDetail["requestBody"] | SessionDetail["responseBody"],
): boolean {
  return body !== undefined && body.inlineText === undefined && body.base64Text === undefined;
}

export interface StreamHarArchiveOptions {
  batchSize?: number | undefined;
  signal?: AbortSignal | undefined;
  /**
   * Details the caller already holds (one-shot seeds). They are consumed from
   * a local map and never written to QueryClient; entries without deferred
   * bodies need no IPC at all.
   */
  initialDetails?: readonly SessionDetail[] | undefined;
  /** Receives the JSON prefix, each serialized entry and the closing suffix. */
  onChunk: (chunk: string) => void | Promise<void>;
  /** Called after every batch's entries have been serialized and released. */
  onBatch?: ((completedSessions: number, totalSessions: number) => void) | undefined;
  loadDetail?: HarExportDetailLoader | undefined;
  bodyBytesBudget?: number | undefined;
  includeProtobufDecoded?: boolean | undefined;
  decodeProtobuf?: HarProtobufDecoder | undefined;
  protobufBatchBudgetBytes?: number | undefined;
}

export interface HarArchiveStreamSummary {
  sessionCount: number;
}

/**
 * Stream a HAR archive as JSON chunks while hydrating sessions in bounded
 * batches. Details from one batch are serialized one entry at a time and their
 * references dropped before the next batch is requested, so at most
 * `batchSize` hydrated details (and their bodies) are alive at once.
 */
export async function streamHarArchive(
  sessions: SessionSummary[],
  options: StreamHarArchiveOptions,
): Promise<HarArchiveStreamSummary> {
  const batchSize = Math.max(1, Math.floor(options.batchSize ?? EXPORT_BATCH_SIZE));
  const signal = options.signal;
  const initialById = new Map((options.initialDetails ?? []).map((detail) => [detail.id, detail]));
  const loadDetail =
    options.loadDetail ??
    ((session: SessionSummary, loaderSignal?: AbortSignal) => {
      const initialDetail = initialById.get(session.id);
      initialById.delete(session.id);
      return loadSessionDetailForHar(session, loaderSignal, initialDetail);
    });
  const protobufDecoder = options.decodeProtobuf;
  const protobufBudget = {
    remaining: Math.max(0, Math.floor(options.protobufBatchBudgetBytes ?? 32 * 1024 * 1024)),
  };
  // Avoid passing an explicit undefined through exactOptionalPropertyTypes when
  // no test budget was supplied.
  const entryOptions: BuildHarArchiveOptions =
    options.bodyBytesBudget === undefined ? {} : { bodyBytesBudget: options.bodyBytesBudget };

  await options.onChunk(harArchivePrefix());

  let completedSessions = 0;

  for (let start = 0; start < sessions.length; start += batchSize) {
    throwIfAborted(signal);
    const batch = sessions.slice(start, start + batchSize);
    const details = await Promise.all(
      batch.map((session) => (signal ? loadDetail(session, signal) : loadDetail(session))),
    );
    throwIfAborted(signal);

    const protobufByIndex = new Map<number, HarProtobufEntryResults>();
    if (options.includeProtobufDecoded) {
      await mapWithConcurrency(
        details.map((_, index) => index),
        2,
        async (index) => {
          throwIfAborted(signal);
          const detail = details[index];
          if (!detail) return;
          const results = await loadHarProtobufResults(
            detail,
            protobufDecoder,
            protobufBudget,
            signal,
          );
          if (results) protobufByIndex.set(index, results);
        },
      );
      throwIfAborted(signal);
    }

    for (let index = 0; index < details.length; index += 1) {
      throwIfAborted(signal);
      const protobufResults = protobufByIndex.get(index);
      const serializedEntry = serializeAndReleaseEntry(
        details,
        index,
        options.includeProtobufDecoded
          ? {
              ...entryOptions,
              includeProtobufDecoded: true,
              ...(protobufResults ? { protobufResults } : {}),
            }
          : entryOptions,
      );
      if (!serializedEntry) continue;
      await options.onChunk(`${completedSessions === 0 ? "" : ","}${serializedEntry}`);
      completedSessions += 1;
    }

    options.onBatch?.(completedSessions, sessions.length);
  }

  await options.onChunk(HAR_ARCHIVE_SUFFIX);

  return { sessionCount: completedSessions };
}

/**
 * Serialize one hydrated entry and drop every reference to it before returning:
 * the caller awaits `onChunk` afterwards, so the batch slot no longer keeps the
 * entry's body strings alive while the consumer flushes.
 */
function serializeAndReleaseEntry(
  details: SessionDetail[],
  index: number,
  options: BuildHarArchiveOptions,
): string {
  const detail = details[index];
  if (!detail) {
    return "";
  }
  details[index] = undefined as unknown as SessionDetail;
  return JSON.stringify(buildHarEntry(detail, options));
}

function harArchivePrefix(): string {
  const creator = JSON.stringify({ name: "AIProxy", version: __APP_VERSION__ });
  return `{"log":{"version":"1.2","creator":${creator},"entries":[`;
}

const HAR_ARCHIVE_SUFFIX = "]}}";

export interface ExportHarSessionsOptions {
  fileName: string;
  onSaving?: () => void;
  batchSize?: number | undefined;
  signal?: AbortSignal | undefined;
  initialDetails?: readonly SessionDetail[] | undefined;
  onProgress?: ((completedSessions: number, totalSessions: number) => void) | undefined;
  /** Injection seams for tests. */
  loadDetail?: HarExportDetailLoader | undefined;
  saveFile?: ((input: { fileName: string; content: string }) => Promise<void>) | undefined;
  bodyBytesBudget?: number | undefined;
  includeProtobufDecoded?: boolean | undefined;
  decodeProtobuf?: HarProtobufDecoder | undefined;
  protobufBatchBudgetBytes?: number | undefined;
}

export interface ExportHarSessionsResult {
  fileName: string;
  sessionCount: number;
  /** UTF-16 code units in the serialized HAR document. */
  contentLength: number;
}

async function defaultSaveHarFile(input: { fileName: string; content: string }): Promise<void> {
  await downloadTextFile(input.fileName, input.content, "application/json", {
    revealInFolder: true,
  });
}

/**
 * Export sessions as one HAR file through the bounded streaming pipeline.
 *
 * Returns `null` when there is nothing to export (no file is saved). A failure
 * while loading or serializing throws before `saveFile`, so no partial file is
 * written.
 */
export async function exportHarSessions(
  sessions: SessionSummary[],
  options: ExportHarSessionsOptions,
): Promise<ExportHarSessionsResult | null> {
  if (sessions.length === 0) {
    return null;
  }

  throwIfAborted(options.signal);
  const writer =
    !options.saveFile && isTauriRuntime() ? await openHarExport(options.fileName) : null;
  const chunks: string[] = [];
  let contentLength = 0;
  const abort = () => void writer?.cancel();
  options.signal?.addEventListener("abort", abort, { once: true });
  try {
    throwIfAborted(options.signal);
    const summary = await streamHarArchive(sessions, {
      ...options,
      onChunk: async (chunk) => {
        throwIfAborted(options.signal);
        contentLength += chunk.length;
        if (writer) await writer.append(chunk, options.signal);
        else chunks.push(chunk);
      },
      ...(options.onProgress ? { onBatch: options.onProgress } : {}),
    });
    throwIfAborted(options.signal);
    if (writer) {
      await writer.finish(options.signal, options.onSaving);
    } else {
      const saveFile = options.saveFile ?? defaultSaveHarFile;
      const content = chunks.join("");
      chunks.length = 0;
      throwIfAborted(options.signal);
      options.onSaving?.();
      await saveFile({ fileName: options.fileName, content });
    }
    return { fileName: options.fileName, sessionCount: summary.sessionCount, contentLength };
  } finally {
    options.signal?.removeEventListener("abort", abort);
    await writer?.cancel();
  }
}

async function mapWithConcurrency<T>(
  items: readonly T[],
  concurrency: number,
  worker: (item: T) => Promise<void>,
): Promise<void> {
  let next = 0;
  const runners = Array.from(
    { length: Math.min(Math.max(1, concurrency), items.length) },
    async () => {
      while (next < items.length) {
        const index = next;
        next += 1;
        const item = items[index];
        if (item !== undefined) await worker(item);
      }
    },
  );
  await Promise.all(runners);
}

async function loadHarProtobufResults(
  detail: SessionDetail,
  decoder: HarProtobufDecoder | undefined,
  budget: { remaining: number },
  signal?: AbortSignal,
): Promise<HarProtobufEntryResults | undefined> {
  if (!isProtobufSession(detail.summary, detail)) return undefined;
  if (!decoder) {
    return {
      request: {
        error: {
          code: "PROTOBUF_DECODER_UNAVAILABLE",
          message: "Decoded Protobuf export is unavailable in this runtime.",
        },
      },
      response: {
        error: {
          code: "PROTOBUF_DECODER_UNAVAILABLE",
          message: "Decoded Protobuf export is unavailable in this runtime.",
        },
      },
    };
  }
  const decodePart = async (part: ProtobufPart): Promise<HarProtobufPartResult> => {
    throwIfAborted(signal);
    if (budget.remaining <= 0) {
      return {
        error: {
          code: "BATCH_DECODE_BUDGET_EXCEEDED",
          message: "The Protobuf export decode budget was exhausted before this part was decoded.",
        },
      };
    }
    try {
      const result = await decoder({ sessionId: detail.id, part });
      throwIfAborted(signal);
      if (result.resolution !== "confirmed") {
        return {
          error: {
            code: "PROTOBUF_TYPE_UNCONFIRMED",
            message: "Only confirmed Protobuf bindings can be exported.",
          },
        };
      }
      const size = new TextEncoder().encode(JSON.stringify(result)).length;
      if (size > budget.remaining) {
        budget.remaining = 0;
        return {
          error: {
            code: "BATCH_DECODE_BUDGET_EXCEEDED",
            message: "The decoded Protobuf result exceeded the remaining export budget.",
          },
        };
      }
      budget.remaining -= size;
      return { result };
    } catch (error) {
      throwIfAborted(signal);
      const appError = coerceProtobufExportError(error);
      return {
        error: {
          code: appError.code,
          message: appError.message,
        },
      };
    }
  };
  const request = await decodePart("request");
  const response = await decodePart("response");
  return { request, response };
}

function coerceProtobufExportError(error: unknown): { code: string; message: string } {
  if (typeof error === "object" && error !== null) {
    const candidate = error as { code?: unknown; message?: unknown };
    return {
      code: typeof candidate.code === "string" ? candidate.code : "PROTOBUF_EXPORT_DECODE_FAILED",
      message:
        typeof candidate.message === "string"
          ? candidate.message
          : "Protobuf decoding failed during export.",
    };
  }
  return {
    code: "PROTOBUF_EXPORT_DECODE_FAILED",
    message: typeof error === "string" ? error : "Protobuf decoding failed during export.",
  };
}
