import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { WsMessage } from "@aiproxy/shared-types";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { listWsMessages } from "@/services/commands/ws";

import { HexCodeBlock, SessionInspectorMessagesPane } from "./SessionInspectorMessagesPane";
import {
  formatHexDump,
  formatJsonPayload,
  WS_HEX_DISPLAY_BYTE_BUDGET,
  WS_HEX_DISPLAY_LINE_BUDGET,
} from "./session-ws-payload.helpers";

// P1-6: count how many times the detail pane formats a payload. The component
// imports these named exports directly, so wrapping the real implementations
// observes the production calls without a test-only switch in the component.
const formatterSpies = vi.hoisted(() => ({
  buildHexDumpView: vi.fn(),
  formatHexDump: vi.fn(),
  formatHexDumpAsync: vi.fn(),
  formatJsonPayload: vi.fn(),
}));

// Register through the `@/` alias rather than a relative specifier: the
// alias resolves to a canonical module id on Windows regardless of the drive
// letter's case in the test runner's cwd, so the mock reliably intercepts the
// component's `./session-ws-payload.helpers` import.
vi.mock("@/features/sessions/components/session-ws-payload.helpers", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./session-ws-payload.helpers")>();
  return {
    ...actual,
    buildHexDumpView: (text: string, maxLines?: number, totalByteLengthHint?: number) => {
      formatterSpies.buildHexDumpView(text, maxLines, totalByteLengthHint);
      return actual.buildHexDumpView(text, maxLines, totalByteLengthHint);
    },
    formatHexDump: (text: string) => {
      formatterSpies.formatHexDump(text);
      return actual.formatHexDump(text);
    },
    formatHexDumpAsync: async (text: string) => {
      formatterSpies.formatHexDumpAsync(text);
      return actual.formatHexDumpAsync(text);
    },
    formatJsonPayload: (text: string) => {
      formatterSpies.formatJsonPayload(text);
      return actual.formatJsonPayload(text);
    },
  };
});

// The message list remote mock returns every row (same as the other pane
// tests); the hex window is implemented in the component itself and is not
// affected by this mock, so its DOM budget can be asserted for real.
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getTotalSize: () => count * 42,
    getVirtualItems: () =>
      Array.from({ length: count }, (_, i) => ({
        index: i,
        key: `virtual-${i}`,
        start: i * 42,
        size: 42,
      })),
    scrollToIndex: vi.fn(),
  }),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue({ status: "closed" }),
}));

vi.mock("@/services/commands/ws", () => ({
  listWsMessages: vi.fn(),
  getWsConnectionStatus: vi.fn().mockResolvedValue("closed" as const),
  injectWsMessage: vi.fn().mockResolvedValue(undefined),
  searchWsMessages: vi.fn().mockResolvedValue([]),
}));

vi.mock("@/services/events", () => ({
  onWsMessage: vi.fn().mockResolvedValue(() => {}),
  onWsConnectionStatus: vi.fn().mockResolvedValue(() => {}),
  onSessionUpsert: vi.fn().mockResolvedValue(() => {}),
  onSessionRemove: vi.fn().mockResolvedValue(() => {}),
  onSessionsCleared: vi.fn().mockResolvedValue(() => {}),
  onSessionsRemoved: vi.fn().mockResolvedValue(() => {}),
  onBreakpointHit: vi.fn().mockResolvedValue(() => {}),
  onMenuEvent: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("@/services/logger/dev-logger", () => ({
  logDevDebug: vi.fn(),
  logDevInfo: vi.fn(),
  logDevWarn: vi.fn(),
  logDevError: vi.fn(),
}));

const SESSION_ID = "session-ws-large-frame";
const ONE_MIB = 1024 * 1024;

function buildMessage(
  id: string,
  payloadText: string,
  opcode: WsMessage["opcode"] = "text",
): WsMessage {
  return {
    id,
    sessionId: SESSION_ID,
    direction: "serverToClient",
    timestamp: new Date("2026-05-24T10:00:00.000Z").toISOString(),
    opcode,
    payloadText,
    payloadSize: new TextEncoder().encode(payloadText).length,
    fin: true,
    truncated: false,
  };
}

function renderPane() {
  return render(
    <AppProviders>
      <SessionInspectorMessagesPane sessionId={SESSION_ID} />
    </AppProviders>,
  );
}

function stubClipboard(writeText: ReturnType<typeof vi.fn>) {
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
}

function hexRowElements(): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>("[data-hex-line-index]"));
}

beforeEach(() => {
  useAppPreferencesStore.getState().setLanguagePreference("en");
  formatterSpies.buildHexDumpView.mockReset();
  formatterSpies.formatHexDump.mockReset();
  formatterSpies.formatHexDumpAsync.mockReset();
  formatterSpies.formatJsonPayload.mockReset();
  vi.mocked(listWsMessages).mockReset();
  // jsdom has no clipboard; every test that exercises copy stubs it explicitly.
  delete (navigator as { clipboard?: unknown }).clipboard;
});

describe("SessionInspectorMessagesPane large WebSocket frames", () => {
  it("formats only the bounded display prefix for a 1 MiB frame and builds the full hex on demand for Copy", async () => {
    const payload = "x".repeat(ONE_MIB);
    const fullHex = formatHexDump(payload);
    const expectedTotalLines = Math.ceil(ONE_MIB / 16);
    // Reset after computing the expectation so the assertions below count only
    // the component's own formatting calls.
    formatterSpies.formatHexDump.mockClear();
    formatterSpies.buildHexDumpView.mockClear();

    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard(writeText);
    vi.mocked(listWsMessages).mockResolvedValue([buildMessage("big-frame", payload)]);

    renderPane();
    const option = await screen.findByRole("option");
    fireEvent.click(option);
    // Text is the default view for a non-JSON payload; selecting the frame
    // must not format it as hex yet.
    expect(formatterSpies.formatHexDump).not.toHaveBeenCalled();

    const encodeSpy = vi.spyOn(TextEncoder.prototype, "encode");
    const formatStartedAt = performance.now();
    fireEvent.click(screen.getByRole("button", { name: "Hex" }));
    await waitFor(() => {
      expect(screen.getByTestId("ws-hex-viewport")).toBeInTheDocument();
    });
    const hexRenderElapsedMs = performance.now() - formatStartedAt;
    // Display only encodes the 512 KiB prefix — the full 1 MiB payload is
    // never handed to TextEncoder on entering Hex.
    const encodedInputLengths = encodeSpy.mock.calls.map(([input]) =>
      typeof input === "string" ? input.length : 0,
    );
    encodeSpy.mockRestore();
    expect(Math.max(0, ...encodedInputLengths)).toBeLessThanOrEqual(WS_HEX_DISPLAY_BYTE_BUDGET);

    // Entering Hex must not build the full 1 MiB hex dump. The display path
    // calls only the budgeted prefix builder (512 KiB / 32,768 lines).
    expect(formatterSpies.formatHexDump).not.toHaveBeenCalled();
    expect(formatterSpies.formatJsonPayload).not.toHaveBeenCalled();
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledTimes(1);
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledWith(
      payload,
      WS_HEX_DISPLAY_LINE_BUDGET,
      ONE_MIB,
    );

    // Rendering is windowed: only the viewport + overscan rows exist in the
    // DOM instead of all ~65k rows / ~260k spans of the old implementation.
    const initialRows = hexRowElements();
    expect(initialRows.length).toBeGreaterThan(0);
    expect(initialRows.length).toBeLessThanOrEqual(64);
    expect(initialRows.length).toBeLessThan(expectedTotalLines);
    expect(initialRows[0]).toHaveAttribute("data-hex-line-index", "0");

    // The display budget is explicit and the notice states exactly what was
    // withheld; Copy still owns the complete payload.
    const expectedDisplayedLines = WS_HEX_DISPLAY_LINE_BUDGET;
    expect(screen.getByText(/Large frame: hex view shows the first 512\.0 KB/)).toHaveTextContent(
      `(${expectedDisplayedLines} of ${expectedTotalLines} lines)`,
    );

    // The virtual window can reach the end of the display budget without
    // ever mounting rows past it.
    const viewport = screen.getByTestId("ws-hex-viewport");
    act(() => {
      viewport.scrollTop = (expectedDisplayedLines - 21) * 20;
      fireEvent.scroll(viewport);
    });
    await waitFor(() => {
      expect(document.querySelector('[data-hex-line-index="32767"]')).not.toBeNull();
    });
    expect(document.querySelector('[data-hex-line-index="32768"]')).toBeNull();
    expect(hexRowElements().length).toBeLessThanOrEqual(64);

    // Copy generates the complete hex dump on demand, chunked with event-loop
    // yields (not retained by the display state), and hands the exact full
    // value to the clipboard.
    fireEvent.click(screen.getByRole("button", { name: "Copy Payload" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith(fullHex);
    });
    expect(formatterSpies.formatHexDump).not.toHaveBeenCalled();
    expect(formatterSpies.formatHexDumpAsync).toHaveBeenCalledTimes(1);
    expect(formatterSpies.formatHexDumpAsync).toHaveBeenCalledWith(payload);
    // The copy action did not rebuild the display prefix.
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledTimes(1);
    expect(fullHex.split("\n")).toHaveLength(expectedTotalLines);
    expect(hexRenderElapsedMs).toBeLessThan(5_000);
  }, 20_000);

  it("keeps small-frame JSON/text/hex formatting and copy output unchanged", async () => {
    const jsonText = '{"hello":"world","n":1}';
    const plainText = "plain small frame";
    const expectedJson = formatJsonPayload(jsonText);
    const expectedHex = formatHexDump(jsonText);
    formatterSpies.formatJsonPayload.mockClear();
    formatterSpies.formatHexDump.mockClear();
    formatterSpies.buildHexDumpView.mockClear();
    vi.mocked(listWsMessages).mockResolvedValue([
      buildMessage("small-json", jsonText),
      buildMessage("small-plain", plainText),
    ]);
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard(writeText);

    renderPane();
    const jsonOption = await screen.findByRole("option", { name: /hello/ });
    fireEvent.click(jsonOption);

    // JSON is the default for a valid JSON text frame; formatted once.
    await waitFor(() => {
      expect(formatterSpies.formatJsonPayload).toHaveBeenCalledTimes(1);
    });
    expect(formatterSpies.formatHexDump).not.toHaveBeenCalled();
    expect(formatterSpies.buildHexDumpView).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Copy Payload" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith(expectedJson);
    });

    // Switching to Text reuses the raw payload and never re-runs JSON format.
    fireEvent.click(screen.getByRole("button", { name: "Text" }));
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "Text" })).toHaveAttribute("aria-pressed", "true");
    });
    fireEvent.click(screen.getByRole("button", { name: "Copy Payload" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenLastCalledWith(jsonText);
    });
    expect(formatterSpies.formatJsonPayload).toHaveBeenCalledTimes(1);

    // Hex on a small frame renders every line without a truncation notice
    // from a prefix view (still without calling the full formatter) and only
    // builds/copies the complete dump when Copy is clicked.
    fireEvent.click(screen.getByRole("button", { name: "Hex" }));
    await waitFor(() => {
      expect(hexRowElements().length).toBeGreaterThan(0);
    });
    expect(screen.queryByText(/Large frame: hex view/)).not.toBeInTheDocument();
    expect(formatterSpies.formatHexDump).not.toHaveBeenCalled();
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledTimes(1);
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledWith(
      jsonText,
      WS_HEX_DISPLAY_LINE_BUDGET,
      new TextEncoder().encode(jsonText).length,
    );
    expect(hexRowElements()).toHaveLength(expectedHex.split("\n").length);
    fireEvent.click(screen.getByRole("button", { name: "Copy Payload" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenLastCalledWith(expectedHex);
    });
    expect(formatterSpies.formatHexDump).not.toHaveBeenCalled();
    expect(formatterSpies.formatHexDumpAsync).toHaveBeenCalledTimes(1);
    expect(formatterSpies.formatHexDumpAsync).toHaveBeenCalledWith(jsonText);

    // Select a non-JSON small frame: it mounts with the text format directly
    // (no stale-format formatting pass) and copies its raw payload as-is.
    fireEvent.click(screen.getByRole("option", { name: /plain small frame/ }));
    await waitFor(() => {
      expect(document.body.textContent).toContain(plainText);
    });
    fireEvent.click(screen.getByRole("button", { name: "Copy Payload" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenLastCalledWith(plainText);
    });
    expect(formatterSpies.formatHexDumpAsync).toHaveBeenCalledTimes(1);
    expect(formatterSpies.formatJsonPayload).toHaveBeenCalledTimes(1);
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/Large frame: hex view/)).not.toBeInTheDocument();
  }, 15_000);

  it("ignores a second Copy click while a copy is still in flight", async () => {
    const jsonText = '{"deeply":{"nested":[1,2,3]}}';
    formatterSpies.formatHexDumpAsync.mockClear();
    vi.mocked(listWsMessages).mockResolvedValue([buildMessage("guard-frame", jsonText)]);
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard(writeText);

    renderPane();
    fireEvent.click(await screen.findByRole("option", { name: /deeply/ }));
    fireEvent.click(screen.getByRole("button", { name: "Hex" }));
    await waitFor(() => {
      expect(hexRowElements().length).toBeGreaterThan(0);
    });

    // Two rapid clicks while the async formatter is between chunks must not
    // stack a second formatting pass or a second clipboard write.
    fireEvent.click(screen.getByRole("button", { name: "Copy Payload" }));
    fireEvent.click(screen.getByRole("button", { name: "Copy Payload" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith(formatHexDump(jsonText));
    });
    expect(formatterSpies.formatHexDumpAsync).toHaveBeenCalledTimes(1);
    expect(writeText).toHaveBeenCalledTimes(1);
  }, 15_000);
});

describe("HexCodeBlock display budget", () => {
  it("renders at most the line budget, only a window of it, and shows a clear notice", () => {
    // 1000 lines -> the test injects a 400-line budget so the behavior is
    // exercised without allocating another full 1 MiB fixture.
    const text = "a".repeat(1000 * 16);
    render(
      <AppProviders>
        <HexCodeBlock text={text} maxDisplayLines={400} totalByteLengthHint={text.length} />
      </AppProviders>,
    );

    const notice = screen.getByText(/Large frame: hex view shows the first/);
    expect(notice).toHaveTextContent("(400 of 1000 lines)");
    expect(formatterSpies.formatHexDump).not.toHaveBeenCalled();
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledTimes(1);
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledWith(text, 400, text.length);

    const rows = hexRowElements();
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.length).toBeLessThan(400);
    expect(rows.length).toBeLessThanOrEqual(64);
    expect(rows[0]).toHaveAttribute("data-hex-line-index", "0");
    expect(document.querySelector('[data-hex-line-index="400"]')).toBeNull();
  }, 10_000);

  it("bounds a 16 MiB frame to the 512 KiB display budget without formatting the full hex dump", () => {
    const text = "x".repeat(16 * 1024 * 1024);
    const encodeSpy = vi.spyOn(TextEncoder.prototype, "encode");
    render(
      <AppProviders>
        <HexCodeBlock text={text} totalByteLengthHint={text.length} />
      </AppProviders>,
    );
    const encodedInputLengths = encodeSpy.mock.calls.map(([input]) =>
      typeof input === "string" ? input.length : 0,
    );
    encodeSpy.mockRestore();

    const notice = screen.getByText(/Large frame: hex view shows the first 512\.0 KB/);
    expect(notice).toHaveTextContent("(32768 of 1048576 lines)");
    // Entering the 16 MiB view only encodes the 512 KiB prefix.
    expect(Math.max(0, ...encodedInputLengths)).toBeLessThanOrEqual(WS_HEX_DISPLAY_BYTE_BUDGET);

    const rows = hexRowElements();
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.length).toBeLessThanOrEqual(64);
    expect(rows[0]).toHaveAttribute("data-hex-line-index", "0");
    expect(formatterSpies.formatHexDump).not.toHaveBeenCalled();
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledTimes(1);
    expect(formatterSpies.buildHexDumpView).toHaveBeenCalledWith(
      text,
      WS_HEX_DISPLAY_LINE_BUDGET,
      text.length,
    );
  }, 15_000);
});
