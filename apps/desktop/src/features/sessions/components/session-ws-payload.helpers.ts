/**
 * Pure payload formatting helpers for the WebSocket messages inspector.
 *
 * P1-6: the message detail pane used to format the same payload twice (once for
 * rendering and once for `copyTarget`) and then render every hex-dump line as
 * DOM nodes. The display path now formats only the bounded 512 KiB hex-view
 * prefix (at most 32,768 lines) and never builds the full-frame hex string;
 * the complete hex dump is generated on demand when the user clicks Copy.
 * Helpers stay pure and testable so call counts, payload byte lengths and line
 * budgets can be asserted directly.
 */

/** Payload formats supported by the detail pane's toggle. */
export type WsPayloadFormat = "text" | "json" | "hex";

export const WS_HEX_BYTES_PER_LINE = 16;

/**
 * Upper bound on the number of hex-dump lines formatted for the view.
 *
 * 32,768 lines cover 512 KiB of payload. Larger frames stay fully copyable (the
 * Copy button generates the complete hex dump on demand) but the Hex view only
 * formats/renders the first 512 KiB and surfaces an explicit truncation notice.
 * Only a small window of these lines (viewport + overscan) is ever mounted.
 */
export const WS_HEX_DISPLAY_LINE_BUDGET = 32_768;
export const WS_HEX_DISPLAY_BYTE_BUDGET = WS_HEX_DISPLAY_LINE_BUDGET * WS_HEX_BYTES_PER_LINE;

/** Format a JSON string with two-space indentation; leave non-JSON untouched. */
export function formatJsonPayload(text: string): string {
  try {
    return JSON.stringify(JSON.parse(text), null, 2);
  } catch {
    return text;
  }
}

const HEX_DIGITS = "0123456789abcdef";

/**
 * Format bytes as a classic hex dump: 16 bytes per line with an 8-digit offset,
 * space-separated lowercase hex bytes and an ASCII gutter. Kept byte-for-byte
 * compatible with the previous inline implementation (copy output and tests
 * rely on this exact layout). `offsetBase` keeps chunked formatting (see
 * `formatHexDumpAsync`) on absolute line offsets.
 */
function formatHexBytes(bytes: Uint8Array, offsetBase: number = 0): string[] {
  const lines: string[] = new Array(Math.ceil(bytes.length / WS_HEX_BYTES_PER_LINE));

  for (
    let lineIndex = 0, offset = 0;
    offset < bytes.length;
    lineIndex += 1, offset += WS_HEX_BYTES_PER_LINE
  ) {
    const end = Math.min(offset + WS_HEX_BYTES_PER_LINE, bytes.length);
    let hex = "";
    let ascii = "";

    for (let index = offset; index < end; index += 1) {
      const byte = bytes[index]!;
      if (index > offset) {
        hex += " ";
      }
      hex += HEX_DIGITS[byte >> 4]! + HEX_DIGITS[byte & 0x0f]!;
      ascii += byte >= 0x20 && byte < 0x7f ? String.fromCharCode(byte) : ".";
    }

    const absoluteOffset = offsetBase + offset;
    lines[lineIndex] =
      `${absoluteOffset.toString(16).padStart(8, "0")}  ${hex.padEnd(48, " ")}  |${ascii}|`;
  }

  return lines;
}

/**
 * Full hex dump for the Copy action (generated on demand on click, not kept in
 * display state). Kept identical to the former `toHexString` output.
 */
export function formatHexDump(text: string): string {
  return formatHexBytes(new TextEncoder().encode(text)).join("\n");
}

/** Options for the chunked async hex formatter used by the Copy action. */
export interface FormatHexDumpAsyncOptions {
  /** Lines formatted per chunk before yielding (default 4096 ≈ 64 KiB). */
  linesPerChunk?: number;
  /** Yield callback between chunks; defaults to a `setTimeout(0)` macrotask. */
  yieldBetweenChunks?: () => Promise<void>;
}

const HEX_LINES_PER_ASYNC_CHUNK = 4096;

/**
 * Full hex dump for the Copy action without freezing the main thread.
 *
 * P1-6 follow-up: a 16 MiB frame formats ~1M lines / ~80 MB of strings; doing
 * that synchronously in the click handler froze the UI for seconds. This
 * variant produces byte-for-byte the same output as `formatHexDump` but
 * formats in line chunks and yields to the event loop between chunks, so the
 * copy stays cancellable-feeling and re-clicks queue behind a disabled state
 * instead of stacking more synchronous work.
 */
export async function formatHexDumpAsync(
  text: string,
  options?: FormatHexDumpAsyncOptions,
): Promise<string> {
  const linesPerChunk = Math.max(
    1,
    Math.floor(options?.linesPerChunk ?? HEX_LINES_PER_ASYNC_CHUNK),
  );
  const yieldBetweenChunks =
    options?.yieldBetweenChunks ?? (() => new Promise<void>((resolve) => setTimeout(resolve, 0)));

  const bytes = new TextEncoder().encode(text);
  if (bytes.length === 0) {
    return "";
  }
  const totalLines = Math.ceil(bytes.length / WS_HEX_BYTES_PER_LINE);
  const chunks: string[] = [];
  for (let startLine = 0; startLine < totalLines; startLine += linesPerChunk) {
    const endLine = Math.min(startLine + linesPerChunk, totalLines);
    const startByte = startLine * WS_HEX_BYTES_PER_LINE;
    const endByte = Math.min(endLine * WS_HEX_BYTES_PER_LINE, bytes.length);
    chunks.push(formatHexBytes(bytes.subarray(startByte, endByte), startByte).join("\n"));
    if (endLine < totalLines) {
      await yieldBetweenChunks();
    }
  }
  return chunks.join("\n");
}

/**
 * UTF-8 byte length of `text` without allocating the encoded byte array.
 * Matches `new TextEncoder().encode(text).length`, including lone surrogates
 * (which TextEncoder replaces with the 3-byte U+FFFD).
 */
export function utf8ByteLength(text: string): number {
  let bytes = 0;

  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index);

    if (code < 0x80) {
      bytes += 1;
    } else if (code < 0x800) {
      bytes += 2;
    } else if (code >= 0xd800 && code <= 0xdbff) {
      // Surrogate pair = one 4-byte code point; an unpaired high surrogate is
      // replaced by U+FFFD (3 bytes), matching TextEncoder.
      const next = index + 1 < text.length ? text.charCodeAt(index + 1) : 0;
      if (next >= 0xdc00 && next <= 0xdfff) {
        bytes += 4;
        index += 1;
      } else {
        bytes += 3;
      }
    } else {
      // 3-byte BMP code point or an unpaired low surrogate (U+FFFD).
      bytes += 3;
    }
  }

  return bytes;
}

export interface HexDumpView {
  /** Prefix lines formatted for display (at most `maxLines`). */
  lines: string[];
  /** UTF-8 byte length of the complete payload. */
  totalByteLength: number;
  /** Line count of the complete payload's hex dump (`ceil(totalByteLength / 16)`). */
  totalLineCount: number;
  /** Number of payload bytes covered by `lines` (at most `maxLines * 16`). */
  displayedByteCount: number;
  /** Number of lines actually formatted for display. */
  displayedLineCount: number;
  /** True when the complete dump has more bytes than the display budget. */
  truncated: boolean;
}

/**
 * Build the display view for a hex frame under a line/byte budget.
 *
 * - The total line count comes from the payload's UTF-8 byte length only
 *   (`ceil(bytes / 16)`, including the partial final line); no full dump is
 *   built or scanned.
 * - When the caller supplies the payload byte length from WS frame metadata
 *   (`totalByteLengthHint`, e.g. `message.payloadSize`) and it exceeds the
 *   display budget, total counting is O(1) and the full text is not even
 *   scanned; otherwise the byte length is counted allocation-free.
 * - Only the first `maxLines * 16` bytes are encoded and formatted into lines.
 *   Prefix encoding is bounded (at most the first `displayedByteCount` UTF-16
 *   code units, which always encode to at least that many UTF-8 bytes), so the
 *   full payload is never copied into a full hex string.
 * - The formatted prefix is byte-for-byte the leading lines of the full dump,
 *   even when the budget boundary splits a multi-byte UTF-8 code point.
 */
export function buildHexDumpView(
  text: string,
  maxLines: number = WS_HEX_DISPLAY_LINE_BUDGET,
  totalByteLengthHint?: number,
): HexDumpView {
  const safeMaxLines = Math.max(1, Math.floor(maxLines));
  const displayByteBudget = safeMaxLines * WS_HEX_BYTES_PER_LINE;
  const hint =
    totalByteLengthHint !== undefined &&
    Number.isFinite(totalByteLengthHint) &&
    totalByteLengthHint >= 0
      ? Math.floor(totalByteLengthHint)
      : undefined;

  if (hint !== undefined && hint > displayByteBudget) {
    // Large-frame fast path: trust the frame metadata for the total line count
    // and encode only a bounded prefix of the payload text. No full-text scan,
    // full UTF-8 byte array or full hex string is produced for display.
    const prefixUnits = Math.min(text.length, displayByteBudget);
    const encoded = new TextEncoder().encode(text.slice(0, prefixUnits));
    const prefixBytes =
      encoded.length <= displayByteBudget ? encoded : encoded.subarray(0, displayByteBudget);
    const lines = formatHexBytes(prefixBytes);
    return {
      lines,
      totalByteLength: hint,
      totalLineCount: Math.ceil(hint / WS_HEX_BYTES_PER_LINE),
      displayedByteCount: prefixBytes.length,
      displayedLineCount: lines.length,
      truncated: hint > prefixBytes.length,
    };
  }

  // Small frame (or no metadata hint): encode the payload once to obtain its
  // exact byte length and full lines. A stale small hint cannot under-count:
  // the encoded byte length is authoritative here.
  const encodedFull = hint !== undefined ? new TextEncoder().encode(text) : undefined;
  const totalByteLength = encodedFull ? encodedFull.length : utf8ByteLength(text);

  if (totalByteLength === 0) {
    return {
      lines: [],
      totalByteLength: 0,
      totalLineCount: 0,
      displayedByteCount: 0,
      displayedLineCount: 0,
      truncated: false,
    };
  }

  const displayedByteCount = Math.min(totalByteLength, displayByteBudget);

  let prefixBytes: Uint8Array;
  if (encodedFull) {
    prefixBytes =
      displayedByteCount === encodedFull.length
        ? encodedFull
        : encodedFull.subarray(0, displayedByteCount);
  } else if (displayedByteCount >= totalByteLength) {
    // The complete payload fits in the display budget (at most 512 KiB).
    prefixBytes = new TextEncoder().encode(text);
  } else {
    // Every UTF-16 code unit encodes to at least one UTF-8 byte, so the first
    // `displayedByteCount` code units cover at least the byte budget. Encoding
    // this bounded prefix avoids encoding/slicing the full payload.
    const prefixUnits = Math.min(text.length, displayedByteCount);
    prefixBytes = new TextEncoder()
      .encode(text.slice(0, prefixUnits))
      .subarray(0, displayedByteCount);
  }

  const lines = formatHexBytes(prefixBytes);

  return {
    lines,
    totalByteLength,
    totalLineCount: Math.ceil(totalByteLength / WS_HEX_BYTES_PER_LINE),
    displayedByteCount,
    displayedLineCount: lines.length,
    truncated: totalByteLength > displayedByteCount,
  };
}
