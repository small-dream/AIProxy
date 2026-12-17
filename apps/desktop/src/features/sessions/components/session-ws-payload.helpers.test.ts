import { describe, expect, it } from "vitest";

import {
  buildHexDumpView,
  formatHexDump,
  formatHexDumpAsync,
  formatJsonPayload,
  utf8ByteLength,
  WS_HEX_BYTES_PER_LINE,
  WS_HEX_DISPLAY_BYTE_BUDGET,
  WS_HEX_DISPLAY_LINE_BUDGET,
} from "./session-ws-payload.helpers";

describe("formatJsonPayload", () => {
  it("pretty-prints valid JSON", () => {
    expect(formatJsonPayload('{"a":1}')).toBe('{\n  "a": 1\n}');
  });

  it("returns non-JSON text untouched", () => {
    expect(formatJsonPayload("not json")).toBe("not json");
  });
});

describe("formatHexDump", () => {
  it("formats bytes as offset + hex + ASCII gutter exactly as before", () => {
    // "AB" + NUL + 0x7f + "C" => 5 bytes on one line.
    const dump = formatHexDump("AB\u0000\u007fC");
    expect(dump.slice(0, 10)).toBe("00000000  ");
    expect(dump.slice(10, 58)).toBe("41 42 00 7f 43".padEnd(48));
    expect(dump.slice(60)).toBe("|AB..C|");
  });

  it("starts a new 16-byte line with a zero-padded offset", () => {
    const bytes = Array.from({ length: 33 }, (_, index) => index + 0x20);
    const dump = formatHexDump(String.fromCharCode(...bytes));
    const lines = dump.split("\n");
    expect(lines).toHaveLength(3);
    expect(lines[0]?.slice(0, 8)).toBe("00000000");
    expect(lines[1]?.slice(0, 8)).toBe("00000010");
    expect(lines[2]?.slice(0, 8)).toBe("00000020");
    expect(lines[2]).toContain("|@|");
  });

  it("returns an empty string for an empty payload", () => {
    expect(formatHexDump("")).toBe("");
  });
});

describe("formatHexDumpAsync", () => {
  it("produces byte-for-byte the same output as the sync formatter", async () => {
    const text = "héllo wörld — " + "payload ×".repeat(300);
    expect(await formatHexDumpAsync(text)).toBe(formatHexDump(text));
  });

  it("handles empty payloads and multi-byte boundaries across chunks", async () => {
    expect(await formatHexDumpAsync("")).toBe("");
    // 16-byte lines with a chunk size that splits multi-byte characters.
    const text = "é".repeat(40);
    expect(await formatHexDumpAsync(text, { linesPerChunk: 1 })).toBe(formatHexDump(text));
  });

  it("yields to the event loop between chunks so Copy cannot freeze the UI", async () => {
    const yields: number[] = [];
    const text = "x".repeat(WS_HEX_BYTES_PER_LINE * 20);
    const result = await formatHexDumpAsync(text, {
      linesPerChunk: 4,
      yieldBetweenChunks: async () => {
        yields.push(yields.length);
      },
    });
    expect(result).toBe(formatHexDump(text));
    // 20 lines / 4 per chunk = 5 chunks, yielding between each pair (4+).
    expect(yields.length).toBeGreaterThanOrEqual(4);
  });
});

describe("utf8ByteLength", () => {
  it.each([
    ["", 0],
    ["abc", 3],
    ["é", 2],
    ["你", 3],
    ["😀", 4],
    ["aé你😀", 1 + 2 + 3 + 4],
    // Lone surrogates are replaced with U+FFFD (3 bytes) by TextEncoder.
    ["\ud800", 3],
    ["\udc00", 3],
    ["a\ud800b", 5],
    ["\ud83d\ude00", 4],
  ])("matches TextEncoder for %j", (text, expected) => {
    expect(utf8ByteLength(text)).toBe(expected);
    expect(utf8ByteLength(text)).toBe(new TextEncoder().encode(text).length);
  });

  it("matches TextEncoder for mixed surrogate sequences", () => {
    const samples = [
      "\ud83d\ude00\ud83d\ude01",
      "\ud800\ud800\udc00",
      "\udc00\ud800",
      "x\ud83d\ude00y\ud800z",
    ];
    for (const sample of samples) {
      expect(utf8ByteLength(sample)).toBe(new TextEncoder().encode(sample).length);
    }
  });
});

describe("buildHexDumpView", () => {
  it("returns an empty view for an empty payload", () => {
    expect(buildHexDumpView("")).toEqual({
      lines: [],
      totalByteLength: 0,
      totalLineCount: 0,
      displayedByteCount: 0,
      displayedLineCount: 0,
      truncated: false,
    });
  });

  it("returns all lines for a small payload without truncation", () => {
    const text = "aé你😀";
    const view = buildHexDumpView(text, 10);
    const fullLines = formatHexDump(text).split("\n");

    expect(view.totalByteLength).toBe(new TextEncoder().encode(text).length);
    expect(view.totalLineCount).toBe(fullLines.length);
    expect(view.displayedByteCount).toBe(view.totalByteLength);
    expect(view.displayedLineCount).toBe(fullLines.length);
    expect(view.lines).toEqual(fullLines);
    expect(view.truncated).toBe(false);
  });

  it("keeps the partial final line and computes its total line from byte length", () => {
    const text = "a".repeat(17);
    const view = buildHexDumpView(text);
    const fullLines = formatHexDump(text).split("\n");

    expect(view.totalByteLength).toBe(17);
    expect(view.totalLineCount).toBe(2);
    expect(view.displayedByteCount).toBe(17);
    expect(view.displayedLineCount).toBe(2);
    expect(view.lines).toEqual(fullLines);
    expect(view.lines[1]?.slice(0, 8)).toBe("00000010");
    expect(view.lines[1]).toContain("|a|");
    expect(view.truncated).toBe(false);
  });

  it("formats only the line budget while deriving the full count from byte length", () => {
    const text = "b".repeat(WS_HEX_BYTES_PER_LINE * 100);
    const view = buildHexDumpView(text, 7);
    const fullLines = formatHexDump(text).split("\n");

    expect(view.totalByteLength).toBe(1600);
    expect(view.totalLineCount).toBe(100);
    expect(view.displayedByteCount).toBe(7 * 16);
    expect(view.displayedLineCount).toBe(7);
    expect(view.lines).toHaveLength(7);
    expect(view.lines).toEqual(fullLines.slice(0, 7));
    expect(view.lines[6]?.slice(0, 8)).toBe("00000060");
    expect(view.truncated).toBe(true);
  });

  it("splits at the byte budget even when it cuts through a multi-byte character", () => {
    // 20 × 3-byte CJK = 60 bytes / 4 lines. A 32-byte budget ends inside the
    // 11th character; the prefix must still equal the first 2 lines of the
    // complete dump byte-for-byte.
    const text = "你".repeat(20);
    const view = buildHexDumpView(text, 2);
    const fullLines = formatHexDump(text).split("\n");

    expect(view.totalByteLength).toBe(60);
    expect(view.totalLineCount).toBe(4);
    expect(view.displayedByteCount).toBe(32);
    expect(view.displayedLineCount).toBe(2);
    expect(view.lines).toEqual(fullLines.slice(0, 2));
    expect(view.truncated).toBe(true);
    // The partial 4th line of the full dump still has its real byte tail.
    expect(fullLines[3]?.slice(0, 8)).toBe("00000030");
  });

  it("uses the 512 KiB default byte budget at 16 bytes per line", () => {
    expect(WS_HEX_DISPLAY_LINE_BUDGET).toBe(32_768);
    expect(WS_HEX_DISPLAY_BYTE_BUDGET).toBe(512 * 1024);
    expect(WS_HEX_DISPLAY_LINE_BUDGET * WS_HEX_BYTES_PER_LINE).toBe(WS_HEX_DISPLAY_BYTE_BUDGET);
  });

  it("uses a large payload byte-length hint for O(1) total counting and prefix-only formatting", () => {
    const text = "b".repeat(WS_HEX_BYTES_PER_LINE * 100);
    // 1600 bytes > 7-line (112-byte) display budget: hint fast path.
    const view = buildHexDumpView(text, 7, 1600);
    const fullLines = formatHexDump(text).split("\n");

    expect(view.totalByteLength).toBe(1600);
    expect(view.totalLineCount).toBe(100);
    expect(view.displayedByteCount).toBe(112);
    expect(view.displayedLineCount).toBe(7);
    expect(view.lines).toEqual(fullLines.slice(0, 7));
    expect(view.truncated).toBe(true);
  });

  it("lets the actual encoded length win when a hint is small or stale", () => {
    // Small matching hint: payload fits; total line count reflects actual bytes.
    const small = buildHexDumpView("abc", 400, 3);
    expect(small.totalByteLength).toBe(3);
    expect(small.totalLineCount).toBe(1);
    expect(small.truncated).toBe(false);

    // Stale small hint must not under-count a larger body.
    const text = "x".repeat(20_000);
    const stale = buildHexDumpView(text, 7, 10);
    expect(stale.totalByteLength).toBe(20_000);
    expect(stale.totalLineCount).toBe(1_250);
    expect(stale.displayedByteCount).toBe(112);
    expect(stale.displayedLineCount).toBe(7);
    expect(stale.lines).toEqual(formatHexDump(text).split("\n").slice(0, 7));
    expect(stale.truncated).toBe(true);
  });

  it("ignores invalid byte-length hints and falls back to counted bytes", () => {
    const text = "c".repeat(WS_HEX_BYTES_PER_LINE * 20);
    const expected = buildHexDumpView(text, 5);
    expect(buildHexDumpView(text, 5, Number.NaN)).toEqual(expected);
    expect(buildHexDumpView(text, 5, -1)).toEqual(expected);
  });

  it("bounds a 16 MiB frame to the display prefix without building a full dump", () => {
    const text = "x".repeat(16 * 1024 * 1024);
    const startedAt = performance.now();
    const view = buildHexDumpView(text);
    const elapsedMs = performance.now() - startedAt;

    expect(view.totalByteLength).toBe(16 * 1024 * 1024);
    expect(view.totalLineCount).toBe(1_048_576);
    expect(view.displayedByteCount).toBe(512 * 1024);
    expect(view.displayedLineCount).toBe(32_768);
    expect(view.lines).toHaveLength(32_768);
    expect(view.lines[32_767]?.slice(0, 8)).toBe("0007fff0");
    expect(view.truncated).toBe(true);
    // Only 512 KiB is formatted; this must not be a full-frame dump pass.
    expect(elapsedMs).toBeLessThan(3_000);
  }, 15_000);
});
