import type { HeaderEntry } from "@aiproxy/shared-types";

// Header names are compared lower-cased: HTTP field names are case-insensitive.
const TRANSPORT_BODY_HEADERS: ReadonlySet<string> = new Set([
  "content-length",
  "transfer-encoding",
]);

// Captured bodies are stored after Content-Encoding (gzip/br/deflate) has been
// applied and chunked framing removed. Headers describing the original wire
// representation or its checksum no longer describe the decoded bytes.
// Content-Type is intentionally kept (e.g. multipart boundary).
const STALE_DECODED_BODY_HEADERS: ReadonlySet<string> = new Set([
  "content-encoding",
  "content-md5",
  "digest",
  "content-digest",
  "repr-digest",
  "etag",
]);

/**
 * Strip stale encoding/checksum headers from a captured body that is stored
 * decoded. Checksum headers are only dropped when the original request was
 * encoded; an uncompressed text request keeps accurate digest headers. When
 * the original wire request was encoded or chunked, its
 * Content-Length/Transfer-Encoding are stale too and removed. Ordinary text
 * Repeat/Compose without Content-Encoding keeps its original framing headers.
 *
 * Never call this for a hand-composed request: user-provided Content-Encoding
 * or checksum headers are intentional and must be preserved.
 */
export function stripStaleDecodedBodyHeaders(headers: HeaderEntry[]): HeaderEntry[] {
  let hadContentEncoding = false;
  let hadTransferEncoding = false;
  for (const header of headers) {
    const name = header.name.toLowerCase();
    if (name === "content-encoding") hadContentEncoding = true;
    if (name === "transfer-encoding") hadTransferEncoding = true;
  }
  const hadEncodedOrChunkedWireBody = hadContentEncoding || hadTransferEncoding;

  return headers.filter((header) => {
    const name = header.name.toLowerCase();
    if (name === "content-encoding") {
      return false;
    }
    if (hadContentEncoding && STALE_DECODED_BODY_HEADERS.has(name)) {
      return false;
    }
    if (hadEncodedOrChunkedWireBody && TRANSPORT_BODY_HEADERS.has(name)) {
      return false;
    }
    return true;
  });
}

/**
 * Strip both decoded-body metadata and transport framing headers. Used for
 * binary/base64 replay where the body is always the decoded captured bytes and
 * the sender recomputes Content-Length/Transfer-Encoding from those bytes.
 */
export function stripStaleBinaryReplayHeaders(headers: HeaderEntry[]): HeaderEntry[] {
  return headers.filter((header) => {
    const name = header.name.toLowerCase();
    return !TRANSPORT_BODY_HEADERS.has(name) && !STALE_DECODED_BODY_HEADERS.has(name);
  });
}
