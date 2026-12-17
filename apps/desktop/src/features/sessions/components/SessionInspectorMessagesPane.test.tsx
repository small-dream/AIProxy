import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { WsMessage } from "@aiproxy/shared-types";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { getWsConnectionStatus, listWsMessages } from "@/services/commands/ws";

import { SessionInspectorMessagesPane } from "./SessionInspectorMessagesPane";

// jsdom has no layout, so by default render every virtual item; a test can
// narrow `window` to simulate rows scrolling out of the virtual viewport and
// being unmounted while the selection stays in the filtered list.
const virtualListState = vi.hoisted(() => ({
  scrollToIndex: vi.fn(),
  window: null as { start: number; count: number } | null,
}));

vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => {
    const window = virtualListState.window;
    const indexes = window
      ? Array.from(
          { length: Math.max(0, Math.min(window.count, count - window.start)) },
          (_, offset) => window.start + offset,
        )
      : Array.from({ length: count }, (_, i) => i);

    return {
      getTotalSize: () => count * 42,
      getVirtualItems: () =>
        indexes.map((i) => ({
          index: i,
          key: `virtual-${i}`,
          start: i * 42,
          size: 42,
        })),
      scrollToIndex: virtualListState.scrollToIndex,
    };
  },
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

const SESSION_ID = "session-ws-messages";

function buildMessage(
  id: string,
  direction: WsMessage["direction"],
  payloadText: string,
  opcode: WsMessage["opcode"] = "text",
): WsMessage {
  return {
    id,
    sessionId: SESSION_ID,
    direction,
    timestamp: new Date("2026-05-24T10:00:00.000Z").toISOString(),
    opcode,
    payloadText,
    payloadSize: payloadText.length,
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

function stubClipboard(value: unknown) {
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value,
  });
}

function removeClipboard() {
  // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
  delete navigator.clipboard;
}

function directionTab(name: string) {
  const [tab] = screen.getAllByRole("tab", { name });
  if (!tab) throw new Error(`Direction tab not found: ${name}`);
  return tab;
}

beforeEach(() => {
  useAppPreferencesStore.getState().setLanguagePreference("en");
  vi.mocked(listWsMessages).mockReset();
  vi.mocked(getWsConnectionStatus).mockReset().mockResolvedValue("closed");
  virtualListState.window = null;
  virtualListState.scrollToIndex.mockClear();
  removeClipboard();
});

afterEach(() => {
  removeClipboard();
});

describe("SessionInspectorMessagesPane selection and filters", () => {
  it("resolves the detail from the filtered list and clears a filtered-out selection", async () => {
    vi.mocked(listWsMessages).mockResolvedValue([
      buildMessage("m1", "clientToServer", "client-hello"),
      buildMessage("m2", "serverToClient", "server-world"),
    ]);
    renderPane();

    const clientOption = await screen.findByRole("option", { name: /client-hello/ });
    fireEvent.click(clientOption);

    expect(clientOption).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByText("Frame Details")).toBeInTheDocument();
    expect(screen.getAllByText("client-hello").length).toBeGreaterThanOrEqual(2);

    // Filtering to the other direction hides the selected message; its detail
    // must disappear instead of staying inspectable/copyable.
    fireEvent.click(directionTab("Received"));

    await waitFor(() => {
      expect(screen.queryByText("Frame Details")).not.toBeInTheDocument();
    });
    expect(screen.queryByText("client-hello")).not.toBeInTheDocument();
    expect(screen.getByRole("option", { name: /server-world/ })).toHaveAttribute(
      "aria-selected",
      "false",
    );
    expect(screen.getByText("Select a message to inspect")).toBeInTheDocument();

    // Restoring the filter must not silently resurrect the old selection.
    fireEvent.click(directionTab("All"));
    await waitFor(() => {
      expect(screen.getAllByRole("option")).toHaveLength(2);
    });
    expect(screen.getByRole("option", { name: /client-hello/ })).toHaveAttribute(
      "aria-selected",
      "false",
    );
    expect(screen.queryByText("Frame Details")).not.toBeInTheDocument();
  });

  it("shows a filtered empty state and clears every filter from it", async () => {
    vi.mocked(listWsMessages).mockResolvedValue([
      buildMessage("m1", "clientToServer", "client-hello"),
      buildMessage("m2", "serverToClient", "server-world"),
    ]);
    renderPane();

    fireEvent.click(await screen.findByRole("option", { name: /client-hello/ }));
    expect(await screen.findByText("Frame Details")).toBeInTheDocument();

    fireEvent.click(directionTab("Received"));
    fireEvent.click(screen.getByRole("tab", { name: "Binary" }));

    expect(await screen.findByText("No Messages Match the Filters")).toBeInTheDocument();
    expect(screen.queryByRole("option")).not.toBeInTheDocument();
    expect(screen.queryByText("Frame Details")).not.toBeInTheDocument();
    expect(screen.queryByText("client-hello")).not.toBeInTheDocument();
    expect(screen.queryByText("server-world")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Clear Filters" }));

    await waitFor(() => {
      expect(screen.getAllByRole("option")).toHaveLength(2);
    });
    expect(screen.getByRole("listbox", { name: "WebSocket messages" })).toBeInTheDocument();
    expect(screen.getByText("Select a message to inspect")).toBeInTheDocument();
    expect(screen.getByRole("option", { name: /client-hello/ })).toHaveAttribute(
      "aria-selected",
      "false",
    );
  });
});

describe("SessionInspectorMessagesPane keyboard and row actions", () => {
  it("selects rows with Enter/Space and arrow keys while keeping replay and copy usable", async () => {
    vi.mocked(getWsConnectionStatus).mockResolvedValue("active");
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard({ writeText });
    vi.mocked(listWsMessages).mockResolvedValue([
      buildMessage("m1", "clientToServer", "client-hello"),
      buildMessage("m2", "serverToClient", "server-world"),
    ]);
    renderPane();

    const first = await screen.findByRole("option", { name: /client-hello/ });
    const second = screen.getByRole("option", { name: /server-world/ });
    expect(first).toHaveAttribute("role", "option");
    expect(first).toHaveAttribute("aria-selected", "false");
    expect(first).toHaveAttribute("tabindex", "0");
    expect(second).toHaveAttribute("tabindex", "-1");

    act(() => first.focus());
    fireEvent.keyDown(first, { key: "Enter" });
    expect(first).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByText("Frame Details")).toBeInTheDocument();

    fireEvent.keyDown(first, { key: "ArrowDown" });
    await waitFor(() => {
      expect(second).toHaveAttribute("aria-selected", "true");
    });
    expect(first).toHaveAttribute("aria-selected", "false");
    expect(second).toHaveAttribute("tabindex", "0");

    fireEvent.keyDown(second, { key: "ArrowUp" });
    await waitFor(() => {
      expect(first).toHaveAttribute("aria-selected", "true");
    });

    fireEvent.keyDown(first, { key: "End" });
    await waitFor(() => {
      expect(second).toHaveAttribute("aria-selected", "true");
    });
    fireEvent.keyDown(second, { key: "Home" });
    await waitFor(() => {
      expect(first).toHaveAttribute("aria-selected", "true");
    });

    // Space activates the focused option as well.
    act(() => second.focus());
    fireEvent.keyDown(second, { key: " " });
    await waitFor(() => {
      expect(second).toHaveAttribute("aria-selected", "true");
    });

    // Replay action still works and does not fall through to row selection.
    const replay = within(second).getByRole("button", { name: "Replay" });
    fireEvent.click(replay);
    expect(await screen.findByText("Compose Message")).toBeInTheDocument();
    expect(screen.getByDisplayValue("server-world")).toBeInTheDocument();

    // Copy reports success only after the clipboard write resolves.
    fireEvent.click(screen.getByRole("button", { name: "Copy Payload" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("server-world");
    });
    expect(await screen.findByText("Copied to clipboard")).toBeInTheDocument();
    expect(screen.queryByText("Copy failed")).not.toBeInTheDocument();
  });

  it("shows a failure notice instead of success when the Clipboard API is missing", async () => {
    vi.mocked(listWsMessages).mockResolvedValue([
      buildMessage("m1", "clientToServer", "client-hello"),
    ]);
    renderPane();

    fireEvent.click(await screen.findByRole("option", { name: /client-hello/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Copy Payload" }));

    expect(await screen.findByText("Copy failed")).toBeInTheDocument();
    expect(screen.queryByText("Copied to clipboard")).not.toBeInTheDocument();
  });

  it("shows a failure notice instead of success when the clipboard write rejects", async () => {
    stubClipboard({ writeText: vi.fn().mockRejectedValue(new Error("document not focused")) });
    vi.mocked(listWsMessages).mockResolvedValue([
      buildMessage("m1", "clientToServer", "client-hello"),
    ]);
    renderPane();

    fireEvent.click(await screen.findByRole("option", { name: /client-hello/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Copy Payload" }));

    expect(await screen.findByText("Copy failed")).toBeInTheDocument();
    expect(screen.queryByText("Copied to clipboard")).not.toBeInTheDocument();
  });

  it("keeps a Tab entry and keyboard selection when the selected row unmounts from the virtual window", async () => {
    vi.mocked(listWsMessages).mockResolvedValue(
      Array.from({ length: 10 }, (_, index) =>
        buildMessage(
          `ws-${index}`,
          index % 2 === 0 ? "clientToServer" : "serverToClient",
          `payload-${index}`,
        ),
      ),
    );
    const view = renderPane();

    // Select a row near the top of the list.
    const selectedRow = await screen.findByRole("option", { name: /payload-0\b/ });
    fireEvent.click(selectedRow);
    expect(selectedRow).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByText("Frame Details")).toBeInTheDocument();

    // Simulate scrolling the selected row out of the virtualizer's mounted
    // window: it is now unmounted even though it remains the selection.
    virtualListState.window = { start: 5, count: 3 };
    view.rerender(
      <AppProviders>
        <SessionInspectorMessagesPane sessionId={SESSION_ID} />
      </AppProviders>,
    );

    expect(screen.queryByRole("option", { name: /payload-0\b/ })).not.toBeInTheDocument();
    expect(screen.getAllByRole("option")).toHaveLength(3);
    // The detail pane still resolves the selected message from the filtered
    // list, independent of whether its row is currently mounted.
    expect(screen.getByText("Frame Details")).toBeInTheDocument();

    // There is still exactly one Tab stop in the listbox: the first mounted row
    // takes over the roving tabindex while the real selection is off-window.
    const tabbableOptions = screen
      .getAllByRole("option")
      .filter((option) => option.getAttribute("tabindex") === "0");
    expect(tabbableOptions).toHaveLength(1);
    const fallbackOption = tabbableOptions[0]!;
    expect(fallbackOption).toHaveAccessibleName(/payload-5\b/);
    expect(fallbackOption).toHaveAttribute("aria-selected", "false");

    // Tab can enter the list again; Enter activates the mounted fallback row.
    act(() => fallbackOption.focus());
    expect(fallbackOption).toHaveFocus();
    fireEvent.keyDown(fallbackOption, { key: "Enter" });
    await waitFor(() => {
      expect(fallbackOption).toHaveAttribute("aria-selected", "true");
    });
    expect(screen.getAllByText("payload-5").length).toBeGreaterThanOrEqual(2);

    // Arrow movement still spans the filtered list and scrolls/focuses the next
    // mounted row.
    fireEvent.keyDown(fallbackOption, { key: "ArrowDown" });
    const nextOption = screen.getByRole("option", { name: /payload-6\b/ });
    await waitFor(() => {
      expect(nextOption).toHaveAttribute("aria-selected", "true");
    });
    expect(nextOption).toHaveAttribute("tabindex", "0");
    expect(fallbackOption).toHaveAttribute("tabindex", "-1");
    expect(virtualListState.scrollToIndex).toHaveBeenCalledWith(6);
    expect(screen.getByRole("option", { name: /payload-6\b/ })).toHaveFocus();
    expect(screen.getAllByText("payload-6").length).toBeGreaterThanOrEqual(2);

    // Space activates another focused mounted option.
    const thirdOption = screen.getByRole("option", { name: /payload-7\b/ });
    act(() => thirdOption.focus());
    fireEvent.keyDown(thirdOption, { key: " " });
    await waitFor(() => {
      expect(thirdOption).toHaveAttribute("aria-selected", "true");
    });
    expect(nextOption).toHaveAttribute("aria-selected", "false");
  });
});
