import { act, fireEvent, render, screen, within } from "@testing-library/react";
import type { SessionSummary } from "@aiproxy/shared-types";
import type { ComponentProps } from "react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import { buildEncryptedTunnelGroups, ENCRYPTED_GROUP_KEY } from "../encrypted-tunnels.helpers";
import {
  buildSessionHostGroups,
  collectVisibleSessionIds,
  findSessionExplorerKeyboardEntry,
  getSessionExplorerFirstChildEntry,
  getSessionExplorerParentEntry,
  resolveSessionExplorerKeyboardEntry,
  type SessionExplorerKeyboardEntry,
  type SessionHostGroup,
} from "../session-explorer.helpers";
import { SessionExplorerPane } from "./SessionExplorerPane";

const ROW_HEIGHT = 26;

// Controllable virtualizer: by default every row is mounted (small fixtures),
// while the windowed test narrows `viewportRows` and relies on scrollToIndex
// to mount rows outside the initial window.
const virtualizerControl = vi.hoisted(() => ({
  overscan: 2,
  scrollToIndexCalls: [] as Array<{ index: number; options: unknown }>,
  viewportRows: 200,
}));

vi.mock("@tanstack/react-virtual", async () => {
  const React = await import("react");

  return {
    useVirtualizer: ({ count }: { count: number }) => {
      const [scrollOffset, setScrollOffset] = React.useState(0);
      const viewportRows = virtualizerControl.viewportRows;
      const overscan = virtualizerControl.overscan;
      const viewportSize = viewportRows * ROW_HEIGHT;
      const totalSize = count * ROW_HEIGHT;
      const maxOffset = Math.max(0, totalSize - viewportSize);
      const offset = Math.min(scrollOffset, maxOffset);
      const firstVisible = Math.floor(offset / ROW_HEIGHT);
      const lastVisible = Math.min(count, Math.ceil((offset + viewportSize) / ROW_HEIGHT));
      const startIndex = Math.max(0, firstVisible - overscan);
      const endIndex = Math.min(count, lastVisible + overscan);
      const virtualItems = Array.from({ length: Math.max(0, endIndex - startIndex) }, (_, i) => {
        const index = startIndex + i;
        return { index, key: `virtual-${index}`, size: ROW_HEIGHT, start: index * ROW_HEIGHT };
      });
      const scrollToIndex = (
        index: number,
        options?: { align?: "auto" | "center" | "end" | "start" },
      ) => {
        virtualizerControl.scrollToIndexCalls.push({ index, options });
        if (viewportRows >= count) return;

        const itemStart = index * ROW_HEIGHT;
        const itemEnd = itemStart + ROW_HEIGHT;
        const align = options?.align ?? "auto";
        setScrollOffset(() => {
          if (align === "start") {
            return Math.max(0, Math.min(itemStart, maxOffset));
          }
          if (align === "center") {
            return Math.max(0, Math.min(itemStart - (viewportSize - ROW_HEIGHT) / 2, maxOffset));
          }
          if (align === "end") {
            return Math.max(0, Math.min(itemEnd - viewportSize, maxOffset));
          }
          if (itemStart < offset) {
            return Math.max(0, Math.min(itemStart, maxOffset));
          }
          if (itemEnd > offset + viewportSize) {
            return Math.max(0, Math.min(itemEnd - viewportSize, maxOffset));
          }
          return offset;
        });
      };

      return {
        getTotalSize: () => totalSize,
        getVirtualItems: () => virtualItems,
        scrollToIndex,
      };
    },
  };
});

function createSessionSummary(overrides: Partial<SessionSummary>): SessionSummary {
  return {
    durationMs: 42,
    finishedAt: "2026-04-11T10:00:03.000Z",
    host: "api.example.com",
    id: "session-1",
    method: "GET",
    path: "/users",
    protocol: "HTTP/1.1",
    responseMimeType: "application/json; charset=utf-8",
    sizeBytes: 512,
    startedAt: "2026-04-11T10:00:00.000Z",
    statusCode: 200,
    url: "http://api.example.com/users",
    ...overrides,
  };
}

function createEncryptedGroups() {
  return buildEncryptedTunnelGroups([
    {
      id: "tunnel-1",
      workspaceId: "default",
      host: "graph.facebook.com",
      port: 443,
      reason: "includeMiss",
      status: "active",
      startedAt: "2026-12-14T05:59:38.000Z",
      lastActivityAt: "2026-12-14T05:59:39.000Z",
      sentBytes: 0,
      receivedBytes: 0,
    },
  ]);
}

function createWindowedSessions(count: number): SessionSummary[] {
  return Array.from({ length: count }, (_, index) => {
    const number = index + 1;
    return createSessionSummary({
      id: `session-${number}`,
      path: `/item-${number}`,
      startedAt: `2026-04-11T10:00:${String(index % 60).padStart(2, "0")}.000Z`,
      url: `http://api.example.com/item-${number}`,
    });
  });
}

function getSessionTreeItem(sessionId: string): HTMLElement {
  const wrapper = document.querySelector<HTMLElement>(`[data-session-id="${sessionId}"]`);
  if (!wrapper) throw new Error(`Session row is not mounted: ${sessionId}`);
  return within(wrapper).getByRole("treeitem");
}

function getEncryptedTreeItem(key: string): HTMLElement {
  const wrapper = document.querySelector<HTMLElement>(`[data-encrypted-key="${key}"]`);
  if (!wrapper) throw new Error(`Encrypted row is not mounted: ${key}`);
  return within(wrapper).getByRole("treeitem");
}

// Base props every render in this file shares.
function basePaneProps() {
  return {
    encryptedGroups: [],
    errorMessage: undefined,
    expandedHosts: [] as string[],
    focusedHosts: new Set<string>(),
    ignoredHosts: new Set<string>(),
    isLoading: false,
    multiSelectedSessionIds: new Set<string>(),
    onClearMultiSelection: () => {},
    onDisableThrottledOnly: () => {},
    onDeleteSelected: () => {},
    onExportSelected: () => {},
    onSaveSelectedResponses: () => {},
    onSelectSession: () => {},
    onSelectEncryptedTunnel: () => {},
    onSearchValueChange: () => {},
    onSortChange: () => {},
    sort: "capture" as const,
    onStopIgnoringHost: () => {},
    onToggleHost: () => {},
    onUnfocusHost: () => {},
    searchValue: "",
    selectedSessionId: undefined,
    selectedEncryptedTunnelKey: undefined,
    showOnlyThrottled: false,
    visibleSessionOrder: [] as string[],
  };
}

type StatefulExplorerProps = Partial<ComponentProps<typeof SessionExplorerPane>> & {
  groups: SessionHostGroup[];
  initialExpandedHosts?: string[];
  initialSelectedEncryptedTunnelKey?: string;
  initialSelectedSessionId?: string;
  onSelectEncryptedTunnel?: (key: string) => void;
  onSelectSession?: (sessionId: string, options?: { additive?: boolean; range?: boolean }) => void;
  onToggleHost?: (key: string) => void;
};

// Mirrors how the sessions page owns selection and expansion, so keyboard
// navigation/activation can be exercised end to end.
function StatefulExplorer({
  encryptedGroups = [],
  groups,
  initialExpandedHosts = [],
  initialSelectedEncryptedTunnelKey,
  initialSelectedSessionId,
  onSelectEncryptedTunnel,
  onSelectSession,
  onToggleHost,
  ...rest
}: StatefulExplorerProps) {
  const [expandedHosts, setExpandedHosts] = useState<string[]>(initialExpandedHosts);
  const [selectedSessionId, setSelectedSessionId] = useState<string | undefined>(
    initialSelectedSessionId,
  );
  const [selectedEncryptedTunnelKey, setSelectedEncryptedTunnelKey] = useState<string | undefined>(
    initialSelectedEncryptedTunnelKey,
  );

  return (
    <AppProviders>
      <SessionExplorerPane
        {...basePaneProps()}
        {...rest}
        encryptedGroups={encryptedGroups}
        expandedHosts={expandedHosts}
        groups={groups}
        onSelectEncryptedTunnel={(groupKey) => {
          onSelectEncryptedTunnel?.(groupKey);
          setSelectedEncryptedTunnelKey(groupKey);
          setSelectedSessionId(undefined);
        }}
        onSelectSession={(sessionId, options) => {
          if (options === undefined) {
            onSelectSession?.(sessionId);
          } else {
            onSelectSession?.(sessionId, options);
          }
          setSelectedSessionId(sessionId);
          setSelectedEncryptedTunnelKey(undefined);
        }}
        onToggleHost={(key) => {
          onToggleHost?.(key);
          setExpandedHosts((current) =>
            current.includes(key)
              ? current.filter((expandedKey) => expandedKey !== key)
              : [...current, key],
          );
        }}
        selectedEncryptedTunnelKey={selectedEncryptedTunnelKey}
        selectedSessionId={selectedSessionId}
      />
    </AppProviders>
  );
}

beforeEach(() => {
  virtualizerControl.overscan = 2;
  virtualizerControl.scrollToIndexCalls = [];
  virtualizerControl.viewportRows = 200;
});

describe("SessionExplorerPane", () => {
  it("shows pins and marks only on their own rows without changing selection", () => {
    const groups = buildSessionHostGroups(
      [createSessionSummary({ id: "a" }), createSessionSummary({ id: "b" })],
      "",
      { listOptions: { sort: "size", pinnedIds: new Set(["b"]), markedIds: new Set(["a"]) } },
    );
    render(
      <StatefulExplorer
        groups={groups}
        initialExpandedHosts={["api.example.com"]}
        initialSelectedSessionId="a"
      />,
    );
    expect(within(getSessionTreeItem("b")).getByTitle("Pinned")).toBeInTheDocument();
    expect(within(getSessionTreeItem("a")).getByTitle("Marked")).toBeInTheDocument();
    expect(getSessionTreeItem("a")).toHaveAttribute("aria-selected", "true");
  });

  it("switches sorting from the search bar", () => {
    const onSortChange = vi.fn();
    render(<StatefulExplorer groups={[]} onSortChange={onSortChange} />);
    fireEvent.mouseDown(screen.getByRole("combobox", { name: "Sort requests within each group" }));
    fireEvent.click(screen.getByRole("option", { name: "Newest first" }));
    expect(onSortChange).toHaveBeenCalledWith("newest");
  });

  it("renders a JSON icon for successful JSON responses", () => {
    const groups = buildSessionHostGroups([createSessionSummary({})], "");

    render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          expandedHosts={[groups[0]!.key]}
          groups={groups}
        />
      </AppProviders>,
    );

    expect(screen.getByTestId("json-file-icon")).toBeInTheDocument();
  });

  it("renders a focus icon for focused hosts and a separate icon for the unfocused aggregate", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          host: "api.example.com",
          id: "session-1",
          url: "http://api.example.com/users",
        }),
        createSessionSummary({
          host: "cdn.example.com",
          id: "session-2",
          url: "http://cdn.example.com/app.js",
          path: "/app.js",
        }),
      ],
      "",
      {
        focusedHosts: ["api.example.com"],
        unfocusedLabel: "Unfocused",
      },
    );

    render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          expandedHosts={groups.map((group) => group.key)}
          groups={groups}
        />
      </AppProviders>,
    );

    expect(screen.getByTestId("focused-host-icon")).toBeInTheDocument();
    expect(screen.getByTestId("unfocused-group-icon")).toBeInTheDocument();
    expect(screen.getByTestId("aggregate-host-icon")).toBeInTheDocument();
  });

  it("renders the bottom search filter and forwards changes to the full-field search", () => {
    vi.useFakeTimers();
    const handleSearchValueChange = vi.fn();

    render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          groups={[]}
          onSearchValueChange={handleSearchValueChange}
          searchValue="api"
        />
      </AppProviders>,
    );

    const input = screen.getByPlaceholderText(/Search URL/);
    expect(input).toHaveValue("api");

    fireEvent.change(input, { target: { value: "assets" } });
    act(() => {
      vi.advanceTimersByTime(200);
    });

    expect(handleSearchValueChange).toHaveBeenCalledWith("assets");
  });

  it("navigates sessions with ArrowDown/ArrowUp in visual tree order", () => {
    const handleSelectSession = vi.fn();
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({ id: "session-1" }),
        createSessionSummary({
          id: "session-2",
          path: "/posts",
          url: "http://api.example.com/posts",
        }),
      ],
      "",
    );

    const { rerender } = render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          expandedHosts={[groups[0]!.key]}
          groups={groups}
          onSelectSession={handleSelectSession}
          visibleSessionOrder={["session-1", "session-2"]}
        />
      </AppProviders>,
    );

    const tree = screen.getByRole("tree");

    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("session-1");
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 1,
      options: { align: "auto" },
    });

    // The container applies the selection on the next render (as in the real
    // app); re-render with the updated single selection before the next arrow.
    rerender(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          expandedHosts={[groups[0]!.key]}
          groups={groups}
          onSelectSession={handleSelectSession}
          selectedSessionId="session-1"
          visibleSessionOrder={["session-1", "session-2"]}
        />
      </AppProviders>,
    );

    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("session-2");
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 2,
      options: { align: "auto" },
    });

    // Move the selection to the last item, then ArrowUp must go back to the
    // first visual item.
    rerender(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          expandedHosts={[groups[0]!.key]}
          groups={groups}
          onSelectSession={handleSelectSession}
          selectedSessionId="session-2"
          visibleSessionOrder={["session-1", "session-2"]}
        />
      </AppProviders>,
    );

    fireEvent.keyDown(tree, { key: "ArrowUp" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("session-1");
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 1,
      options: { align: "auto" },
    });
  });

  it("exposes consistent tree/treeitem selection semantics across hosts, branches, leaves and encrypted rows", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          id: "s-alpha",
          path: "/alpha",
          url: "http://api.example.com/alpha",
        }),
        createSessionSummary({
          id: "s-gamma",
          path: "/reports/gamma",
          url: "http://api.example.com/reports/gamma",
        }),
        createSessionSummary({
          id: "s-delta",
          path: "/reports/delta",
          url: "http://api.example.com/reports/delta",
        }),
        createSessionSummary({
          host: "cdn.example.com",
          id: "s-asset",
          path: "/app.js",
          responseMimeType: "application/javascript",
          url: "http://cdn.example.com/app.js",
        }),
      ],
      "",
    );
    const apiKey = groups[0]!.key;
    const cdnKey = groups[1]!.key;
    const expandedHosts = [apiKey, cdnKey, `${apiKey}::reports`, ENCRYPTED_GROUP_KEY];
    const encryptedGroups = createEncryptedGroups();

    const { rerender } = render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          encryptedGroups={encryptedGroups}
          expandedHosts={expandedHosts}
          groups={groups}
          selectedSessionId="s-alpha"
        />
      </AppProviders>,
    );

    const tree = screen.getByRole("tree", { name: "Sessions" });
    expect(tree).toHaveAttribute("tabindex", "0");
    expect(tree).toHaveAttribute("aria-multiselectable", "true");
    expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
    expect(screen.queryByRole("option")).not.toBeInTheDocument();

    const treeitems = within(tree).getAllByRole("treeitem");
    // Single tab stop: the tree container owns the tab stop and all treeitems
    // stay out of the tab sequence (roving via aria-activedescendant).
    expect(treeitems.every((row) => row.tabIndex === -1)).toBe(true);

    const apiHostRow = screen.getByRole("treeitem", { name: "api.example.com" });
    expect(apiHostRow).toHaveAttribute("aria-expanded", "true");
    expect(apiHostRow).toHaveAttribute("aria-level", "1");
    expect(apiHostRow).not.toHaveAttribute("aria-selected");

    const branchRow = screen.getByRole("treeitem", { name: "reports" });
    expect(branchRow).toHaveAttribute("aria-expanded", "true");
    expect(branchRow).toHaveAttribute("aria-level", "2");
    expect(branchRow).not.toHaveAttribute("aria-selected");

    const alphaRow = getSessionTreeItem("s-alpha");
    expect(alphaRow).toHaveAttribute("aria-selected", "true");
    expect(alphaRow).toHaveAttribute("aria-level", "2");
    expect(alphaRow).not.toHaveAttribute("aria-expanded");

    const gammaRow = getSessionTreeItem("s-gamma");
    expect(gammaRow).toHaveAttribute("aria-selected", "false");
    expect(gammaRow).toHaveAttribute("aria-level", "3");

    const encryptedGroupRow = screen.getByRole("treeitem", { name: "Encrypted (1)" });
    expect(encryptedGroupRow).toHaveAttribute("aria-expanded", "true");
    expect(encryptedGroupRow).toHaveAttribute("aria-level", "1");
    expect(encryptedGroupRow).not.toHaveAttribute("aria-selected");

    const tunnelRow = getEncryptedTreeItem("graph.facebook.com:443");
    expect(tunnelRow).toHaveAttribute("aria-selected", "false");
    expect(tunnelRow).toHaveAttribute("aria-level", "2");

    // The active descendant must resolve to the selected session row.
    const activeId = tree.getAttribute("aria-activedescendant");
    expect(activeId).toBeTruthy();
    expect(document.getElementById(activeId!)).toBe(alphaRow);
    expect(alphaRow.id).toBe(activeId);

    // Selecting an encrypted tunnel moves both aria-selected and the active
    // descendant to the tunnel row.
    rerender(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          encryptedGroups={encryptedGroups}
          expandedHosts={expandedHosts}
          groups={groups}
          selectedEncryptedTunnelKey="graph.facebook.com:443"
        />
      </AppProviders>,
    );

    expect(getSessionTreeItem("s-alpha")).toHaveAttribute("aria-selected", "false");
    const selectedTunnelRow = getEncryptedTreeItem("graph.facebook.com:443");
    expect(selectedTunnelRow).toHaveAttribute("aria-selected", "true");
    const updatedTree = screen.getByRole("tree", { name: "Sessions" });
    expect(updatedTree.getAttribute("aria-activedescendant")).toBe(selectedTunnelRow.id);
  });

  it("marks every multi-selected session leaf as aria-selected", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({ id: "s-one", path: "/one", url: "http://api.example.com/one" }),
        createSessionSummary({ id: "s-two", path: "/two", url: "http://api.example.com/two" }),
        createSessionSummary({
          id: "s-three",
          path: "/three",
          url: "http://api.example.com/three",
        }),
      ],
      "",
    );

    render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          expandedHosts={[groups[0]!.key]}
          groups={groups}
          multiSelectedSessionIds={new Set(["s-one", "s-two"])}
          selectedSessionId="s-one"
        />
      </AppProviders>,
    );

    expect(getSessionTreeItem("s-one")).toHaveAttribute("aria-selected", "true");
    expect(getSessionTreeItem("s-two")).toHaveAttribute("aria-selected", "true");
    expect(getSessionTreeItem("s-three")).toHaveAttribute("aria-selected", "false");
  });

  it("activates sessions, branches and encrypted rows from the keyboard without breaking toggles", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          id: "s-alpha",
          path: "/alpha",
          url: "http://api.example.com/alpha",
        }),
        createSessionSummary({
          id: "s-gamma",
          path: "/reports/gamma",
          url: "http://api.example.com/reports/gamma",
        }),
      ],
      "",
    );
    const apiKey = groups[0]!.key;
    const handleSelectSession = vi.fn();
    const handleSelectEncryptedTunnel = vi.fn();
    const handleToggleHost = vi.fn();

    render(
      <StatefulExplorer
        encryptedGroups={createEncryptedGroups()}
        groups={groups}
        initialExpandedHosts={[apiKey, ENCRYPTED_GROUP_KEY]}
        onSelectEncryptedTunnel={handleSelectEncryptedTunnel}
        onSelectSession={handleSelectSession}
        onToggleHost={handleToggleHost}
      />,
    );

    // Row-focused Enter on a session leaf activates it through the button.
    const alphaRow = getSessionTreeItem("s-alpha");
    alphaRow.focus();
    fireEvent.keyDown(alphaRow, { key: "Enter" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-alpha", {
      additive: false,
      range: false,
    });
    expect(getSessionTreeItem("s-alpha")).toHaveAttribute("aria-selected", "true");

    // Row-focused Space activates the next selectable row and the tree's
    // active descendant follows the selection.
    const tunnelRow = getEncryptedTreeItem("graph.facebook.com:443");
    tunnelRow.focus();
    fireEvent.keyDown(tunnelRow, { key: " " });
    fireEvent.keyUp(tunnelRow, { key: " " });
    expect(handleSelectEncryptedTunnel).toHaveBeenCalledWith("graph.facebook.com:443");
    expect(getEncryptedTreeItem("graph.facebook.com:443")).toHaveAttribute("aria-selected", "true");
    const tree = screen.getByRole("tree");
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      getEncryptedTreeItem("graph.facebook.com:443").id,
    );

    // Encrypted group collapse/expand still works from the keyboard.
    const encryptedGroupRow = screen.getByRole("treeitem", { name: "Encrypted (1)" });
    encryptedGroupRow.focus();
    fireEvent.keyDown(encryptedGroupRow, { key: "Enter" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(ENCRYPTED_GROUP_KEY);
    expect(screen.getByRole("treeitem", { name: "Encrypted (1)" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(document.querySelector('[data-encrypted-key="graph.facebook.com:443"]')).toBeNull();

    fireEvent.click(screen.getByRole("treeitem", { name: "Encrypted (1)" }));
    expect(screen.getByRole("treeitem", { name: "Encrypted (1)" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );

    // Collapsed path branch: Enter toggles it open, Space toggles it closed.
    const branchRow = screen.getByRole("treeitem", { name: "reports" });
    expect(branchRow).toHaveAttribute("aria-expanded", "false");
    expect(document.querySelector('[data-session-id="s-gamma"]')).toBeNull();

    branchRow.focus();
    fireEvent.keyDown(branchRow, { key: "Enter" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(`${apiKey}::reports`);
    const expandedBranchRow = screen.getByRole("treeitem", { name: "reports" });
    expect(expandedBranchRow).toHaveAttribute("aria-expanded", "true");
    const gammaRow = getSessionTreeItem("s-gamma");
    expect(gammaRow).toHaveAttribute("aria-level", "3");
    expect(gammaRow).toHaveAttribute("aria-selected", "false");

    expandedBranchRow.focus();
    fireEvent.keyDown(expandedBranchRow, { key: " " });
    fireEvent.keyUp(expandedBranchRow, { key: " " });
    expect(handleToggleHost).toHaveBeenLastCalledWith(`${apiKey}::reports`);
    expect(screen.getByRole("treeitem", { name: "reports" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(document.querySelector('[data-session-id="s-gamma"]')).toBeNull();

    // Click toggling the host branch remains intact.
    fireEvent.click(screen.getByRole("treeitem", { name: "reports" }));
    expect(screen.getByRole("treeitem", { name: "reports" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
  });

  it("walks collapsed hosts and branches from the tree container with the real keyboard path", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          id: "s-gamma",
          path: "/reports/gamma",
          url: "http://api.example.com/reports/gamma",
        }),
        createSessionSummary({
          id: "s-delta",
          path: "/reports/delta",
          url: "http://api.example.com/reports/delta",
        }),
        createSessionSummary({
          id: "s-alpha",
          path: "/alpha",
          url: "http://api.example.com/alpha",
        }),
      ],
      "",
    );
    const apiKey = groups[0]!.key;
    const handleSelectSession = vi.fn();
    const handleToggleHost = vi.fn();

    render(
      <StatefulExplorer
        groups={groups}
        onSelectSession={handleSelectSession}
        onToggleHost={handleToggleHost}
      />,
    );

    // Everything is collapsed by default: only the host treeitem is visible.
    const tree = screen.getByRole("tree", { name: "Sessions" });
    tree.focus();
    expect(document.activeElement).toBe(tree);
    const hostRow = screen.getByRole("treeitem", { name: "api.example.com" });
    expect(hostRow).toHaveAttribute("aria-expanded", "false");
    expect(tree.getAttribute("aria-activedescendant")).toBe(hostRow.id);
    expect(screen.queryByText("reports")).not.toBeInTheDocument();
    expect(document.querySelector('[data-session-id="s-gamma"]')).toBeNull();

    // ArrowDown stays on the collapsed host and does not select hidden leaves.
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(hostRow.id);
    expect(handleSelectSession).not.toHaveBeenCalled();

    // Enter expands the host, revealing the collapsed branch.
    fireEvent.keyDown(tree, { key: "Enter" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(apiKey);
    expect(screen.getByRole("treeitem", { name: "api.example.com" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    const branchRow = screen.getByRole("treeitem", { name: "reports" });
    expect(branchRow).toHaveAttribute("aria-expanded", "false");
    expect(document.querySelector('[data-session-id="s-gamma"]')).toBeNull();

    // ArrowDown moves active focus from the host to the collapsed branch.
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(branchRow.id);
    expect(handleSelectSession).not.toHaveBeenCalled();
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 1,
      options: { align: "auto" },
    });

    // Enter expands the branch; leaves mount while the branch remains active.
    fireEvent.keyDown(tree, { key: "Enter" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(`${apiKey}::reports`);
    expect(screen.getByRole("treeitem", { name: "reports" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(getSessionTreeItem("s-gamma")).toHaveAttribute("aria-selected", "false");

    // ArrowDown reaches the first leaf and selects it.
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-gamma");
    const gammaRow = getSessionTreeItem("s-gamma");
    expect(gammaRow).toHaveAttribute("aria-selected", "true");
    expect(tree.getAttribute("aria-activedescendant")).toBe(gammaRow.id);
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 2,
      options: { align: "auto" },
    });

    // ArrowLeft moves from the leaf to its parent branch, then collapses it.
    fireEvent.keyDown(tree, { key: "ArrowLeft" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "reports" }).id,
    );
    fireEvent.keyDown(tree, { key: "ArrowLeft" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(`${apiKey}::reports`);
    expect(screen.getByRole("treeitem", { name: "reports" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(document.querySelector('[data-session-id="s-gamma"]')).toBeNull();

    // ArrowRight re-expands the branch; a second ArrowRight enters its first
    // child leaf.
    fireEvent.keyDown(tree, { key: "ArrowRight" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(`${apiKey}::reports`);
    expect(screen.getByRole("treeitem", { name: "reports" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(getSessionTreeItem("s-gamma")).toBeInTheDocument();
    fireEvent.keyDown(tree, { key: "ArrowRight" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(getSessionTreeItem("s-gamma").id);

    // ArrowUp returns to the host; ArrowLeft collapses it again.
    fireEvent.keyDown(tree, { key: "ArrowLeft" });
    fireEvent.keyDown(tree, { key: "ArrowUp" });
    const activeHost = screen.getByRole("treeitem", { name: "api.example.com" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(activeHost.id);
    fireEvent.keyDown(tree, { key: "ArrowLeft" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(apiKey);
    expect(screen.getByRole("treeitem", { name: "api.example.com" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(document.querySelector('[data-session-id="s-gamma"]')).toBeNull();
  });

  it("walks multiple host rows and the Encrypted group with Enter and Left/Right expansion", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          id: "s-api",
          path: "/alpha",
          url: "http://api.example.com/alpha",
        }),
        createSessionSummary({
          host: "cdn.example.com",
          id: "s-cdn",
          path: "/app.js",
          responseMimeType: "application/javascript",
          url: "http://cdn.example.com/app.js",
        }),
      ],
      "",
    );
    const handleSelectSession = vi.fn();
    const handleSelectEncryptedTunnel = vi.fn();
    const handleToggleHost = vi.fn();

    render(
      <StatefulExplorer
        encryptedGroups={createEncryptedGroups()}
        groups={groups}
        onSelectEncryptedTunnel={handleSelectEncryptedTunnel}
        onSelectSession={handleSelectSession}
        onToggleHost={handleToggleHost}
      />,
    );

    const tree = screen.getByRole("tree", { name: "Sessions" });
    tree.focus();
    const apiHostRow = screen.getByRole("treeitem", { name: "api.example.com" });
    const encryptedGroupRow = screen.getByRole("treeitem", { name: "Encrypted (1)" });

    // Collapsed hosts and the collapsed Encrypted group are all traversable.
    expect(tree.getAttribute("aria-activedescendant")).toBe(apiHostRow.id);
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "cdn.example.com" }).id,
    );
    expect(handleSelectSession).not.toHaveBeenCalled();
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "Encrypted (1)" }).id,
    );
    expect(handleToggleHost).not.toHaveBeenCalled();
    expect(encryptedGroupRow).toHaveAttribute("aria-expanded", "false");

    // Enter expands the Encrypted group; ArrowDown selects its tunnel.
    fireEvent.keyDown(tree, { key: "Enter" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(ENCRYPTED_GROUP_KEY);
    expect(screen.getByRole("treeitem", { name: "Encrypted (1)" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(handleSelectEncryptedTunnel).toHaveBeenLastCalledWith("graph.facebook.com:443");
    const tunnelRow = getEncryptedTreeItem("graph.facebook.com:443");
    expect(tunnelRow).toHaveAttribute("aria-selected", "true");
    expect(tree.getAttribute("aria-activedescendant")).toBe(tunnelRow.id);

    // ArrowLeft moves to the group; another ArrowLeft collapses it, and
    // ArrowRight reopens it.
    fireEvent.keyDown(tree, { key: "ArrowLeft" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "Encrypted (1)" }).id,
    );
    fireEvent.keyDown(tree, { key: "ArrowLeft" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(ENCRYPTED_GROUP_KEY);
    expect(screen.getByRole("treeitem", { name: "Encrypted (1)" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(document.querySelector('[data-encrypted-key="graph.facebook.com:443"]')).toBeNull();
    fireEvent.keyDown(tree, { key: "ArrowRight" });
    expect(screen.getByRole("treeitem", { name: "Encrypted (1)" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(getEncryptedTreeItem("graph.facebook.com:443")).toBeInTheDocument();

    // ArrowUp walks back through both host rows; Enter expands the API host
    // and ArrowDown selects its leaf.
    fireEvent.keyDown(tree, { key: "ArrowUp" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "cdn.example.com" }).id,
    );
    fireEvent.keyDown(tree, { key: "ArrowUp" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "api.example.com" }).id,
    );
    fireEvent.keyDown(tree, { key: "Enter" });
    expect(handleToggleHost).toHaveBeenLastCalledWith(groups[0]!.key);
    expect(handleSelectSession).not.toHaveBeenCalled();
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-api");
    expect(getSessionTreeItem("s-api")).toHaveAttribute("aria-selected", "true");
  });

  it("scrolls 40+ virtualized sessions with ArrowDown/Home/End to off-screen rows", () => {
    virtualizerControl.viewportRows = 5;
    const sessions = createWindowedSessions(40);
    const groups = buildSessionHostGroups(sessions, "");
    const expandedHosts = [groups[0]!.key];
    const visibleSessionOrder = collectVisibleSessionIds(groups, expandedHosts);
    const handleSelectSession = vi.fn();

    render(
      <StatefulExplorer
        initialExpandedHosts={expandedHosts}
        groups={groups}
        onSelectSession={handleSelectSession}
        visibleSessionOrder={visibleSessionOrder}
      />,
    );

    // Sanity check: the initial virtual window only mounts the first rows.
    expect(screen.getByText("item-1")).toBeInTheDocument();
    expect(screen.queryByText("item-30")).not.toBeInTheDocument();

    for (let step = 0; step < 30; step += 1) {
      fireEvent.keyDown(screen.getByRole("tree"), { key: "ArrowDown" });
    }

    expect(handleSelectSession).toHaveBeenLastCalledWith("session-30");
    expect(virtualizerControl.scrollToIndexCalls).toHaveLength(30);
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 30,
      options: { align: "auto" },
    });

    // Row 30 was outside the initial window: it is now mounted and selected,
    // while the first leaf has been unmounted.
    const selectedRowAfterArrows = screen.getByRole("treeitem", { selected: true });
    expect(selectedRowAfterArrows).toHaveTextContent("item-30");
    expect(selectedRowAfterArrows).toHaveAttribute(
      "id",
      screen.getByRole("tree").getAttribute("aria-activedescendant"),
    );
    expect(screen.queryByText("item-1")).not.toBeInTheDocument();

    // End jumps to the last leaf (flattened row index 40: host row + 40 leaves)
    // and brings it into the virtual window.
    fireEvent.keyDown(screen.getByRole("tree"), { key: "End" });
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 40,
      options: { align: "auto" },
    });
    const selectedRowAfterEnd = screen.getByRole("treeitem", { selected: true });
    expect(selectedRowAfterEnd).toHaveTextContent("item-40");
    expect(screen.getByText("item-40")).toBeInTheDocument();
    expect(screen.queryByText("item-30")).not.toBeInTheDocument();

    // Home jumps back to the first tree row (the host, index 0) and scrolls it
    // into view; the first leaf is one ArrowDown away.
    fireEvent.keyDown(screen.getByRole("tree"), { key: "Home" });
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 0,
      options: { align: "auto" },
    });
    const activeHostAfterHome = screen.getByRole("treeitem", { name: "api.example.com" });
    expect(screen.getByRole("tree").getAttribute("aria-activedescendant")).toBe(
      activeHostAfterHome.id,
    );
    expect(screen.getByText("item-1")).toBeInTheDocument();
    expect(screen.queryByText("item-40")).not.toBeInTheDocument();
    expect(screen.queryByRole("treeitem", { selected: true })).not.toBeInTheDocument();

    fireEvent.keyDown(screen.getByRole("tree"), { key: "ArrowDown" });
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 1,
      options: { align: "auto" },
    });
    const selectedRowAfterHome = screen.getByRole("treeitem", { selected: true });
    expect(selectedRowAfterHome).toHaveTextContent("item-1");
  });

  it("keeps keyboard navigation order aligned with filtered visible rows", () => {
    const allSessions = [
      createSessionSummary({
        id: "s-profile",
        method: "GET",
        path: "/users/profile",
        url: "http://api.example.com/users/profile",
      }),
      createSessionSummary({
        host: "cdn.example.com",
        id: "s-cdn",
        path: "/assets/app.js",
        responseMimeType: "application/javascript",
        url: "http://cdn.example.com/assets/app.js",
      }),
      createSessionSummary({
        id: "s-order",
        method: "POST",
        path: "/orders",
        url: "http://api.example.com/orders",
      }),
      createSessionSummary({
        id: "s-details",
        method: "GET",
        path: "/users/details",
        url: "http://api.example.com/users/details",
      }),
    ];
    const groups = buildSessionHostGroups(allSessions, "users");
    const apiKey = groups[0]!.key;
    const expandedHosts = [apiKey, `${apiKey}::users`];
    const handleSelectSession = vi.fn();

    render(
      <StatefulExplorer
        initialExpandedHosts={expandedHosts}
        groups={groups}
        onSelectSession={handleSelectSession}
        visibleSessionOrder={collectVisibleSessionIds(groups, expandedHosts)}
      />,
    );

    // Filtered-out rows are absent; the visible tree order is:
    // host (0), branch users (1), leaf profile (2), leaf details (3).
    expect(screen.queryByText("app.js")).not.toBeInTheDocument();
    expect(screen.queryByText("orders")).not.toBeInTheDocument();
    const tree = screen.getByRole("tree", { name: "Sessions" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "api.example.com" }).id,
    );
    expect(getSessionTreeItem("s-profile")).toHaveAttribute("aria-selected", "false");

    // ArrowDown reaches the expanded branch row first; no session selected yet.
    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "users" }).id,
    );
    expect(handleSelectSession).not.toHaveBeenCalled();
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 1,
      options: { align: "auto" },
    });

    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-profile");
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 2,
      options: { align: "auto" },
    });

    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-details");
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 3,
      options: { align: "auto" },
    });

    fireEvent.keyDown(tree, { key: "ArrowUp" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-profile");
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 2,
      options: { align: "auto" },
    });

    fireEvent.keyDown(tree, { key: "End" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-details");
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 3,
      options: { align: "auto" },
    });
    expect(getSessionTreeItem("s-details")).toHaveAttribute("aria-selected", "true");
    expect(getSessionTreeItem("s-profile")).toHaveAttribute("aria-selected", "false");

    // Home lands on the filtered host row; the selected details leaf remains
    // selected until navigation lands on another selectable row.
    fireEvent.keyDown(tree, { key: "Home" });
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 0,
      options: { align: "auto" },
    });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "api.example.com" }).id,
    );
    expect(getSessionTreeItem("s-details")).toHaveAttribute("aria-selected", "true");

    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(tree.getAttribute("aria-activedescendant")).toBe(
      screen.getByRole("treeitem", { name: "users" }).id,
    );
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-details");

    fireEvent.keyDown(tree, { key: "ArrowDown" });
    expect(handleSelectSession).toHaveBeenLastCalledWith("s-profile");
    expect(getSessionTreeItem("s-profile")).toHaveAttribute("aria-selected", "true");
    expect(getSessionTreeItem("s-details")).toHaveAttribute("aria-selected", "false");
  });

  it("renders the Encrypted group after normal hosts and selects a tunnel", () => {
    const handleSelectEncryptedTunnel = vi.fn();
    const encryptedGroups = createEncryptedGroups();
    const groups = buildSessionHostGroups([createSessionSummary({})], "");

    render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          encryptedGroups={encryptedGroups}
          expandedHosts={[groups[0]!.key, ENCRYPTED_GROUP_KEY]}
          groups={groups}
          onSelectEncryptedTunnel={handleSelectEncryptedTunnel}
        />
      </AppProviders>,
    );

    expect(screen.getByText("Encrypted (1)")).toBeInTheDocument();
    expect(getEncryptedTreeItem("graph.facebook.com:443")).toHaveAttribute(
      "aria-selected",
      "false",
    );
    fireEvent.click(screen.getByText("graph.facebook.com:443"));
    expect(handleSelectEncryptedTunnel).toHaveBeenCalledWith("graph.facebook.com:443");
  });

  it("reaches expanded Encrypted entries with keyboard navigation when there are no sessions", () => {
    const handleSelectEncryptedTunnel = vi.fn();
    const encryptedGroups = createEncryptedGroups();

    render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          encryptedGroups={encryptedGroups}
          expandedHosts={[ENCRYPTED_GROUP_KEY]}
          groups={[]}
          onSelectEncryptedTunnel={handleSelectEncryptedTunnel}
        />
      </AppProviders>,
    );

    fireEvent.keyDown(screen.getByRole("tree"), { key: "ArrowDown" });
    expect(handleSelectEncryptedTunnel).toHaveBeenLastCalledWith("graph.facebook.com:443");
    // Flattened rows: encrypted group (0), tunnel (1).
    expect(virtualizerControl.scrollToIndexCalls.at(-1)).toEqual({
      index: 1,
      options: { align: "auto" },
    });
  });

  it("keeps Encrypted entries visible when the regular sessions list fails to load", () => {
    const encryptedGroups = createEncryptedGroups();

    render(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          encryptedGroups={encryptedGroups}
          errorMessage="Sessions failed to load"
          expandedHosts={[ENCRYPTED_GROUP_KEY]}
          groups={[]}
        />
      </AppProviders>,
    );

    expect(screen.getByText("Sessions failed to load")).toBeInTheDocument();
    expect(screen.getByText("graph.facebook.com:443")).toBeInTheDocument();
    const tree = screen.getByRole("tree", { name: "Sessions" });
    // The error Alert is a sibling of the tree, never a non-treeitem child.
    expect(screen.getByRole("alert")).toHaveTextContent("Sessions failed to load");
    expect(within(tree).queryByText("Sessions failed to load")).not.toBeInTheDocument();
  });

  it("keeps loading and empty states outside the tree role", () => {
    const { rerender } = render(
      <AppProviders>
        <SessionExplorerPane {...basePaneProps()} groups={[]} isLoading />
      </AppProviders>,
    );

    expect(screen.getByText("Loading captured sessions...")).toBeInTheDocument();
    expect(screen.queryByRole("tree")).not.toBeInTheDocument();

    rerender(
      <AppProviders>
        <SessionExplorerPane {...basePaneProps()} groups={[]} />
      </AppProviders>,
    );

    expect(screen.getByText("No captured sessions yet.")).toBeInTheDocument();
    expect(screen.queryByRole("tree")).not.toBeInTheDocument();

    rerender(
      <AppProviders>
        <SessionExplorerPane
          {...basePaneProps()}
          errorMessage="Sessions failed to load"
          groups={[]}
        />
      </AppProviders>,
    );

    expect(screen.getByRole("alert")).toHaveTextContent("Sessions failed to load");
    expect(screen.queryByRole("tree")).not.toBeInTheDocument();
  });

  afterEach(() => {
    vi.useRealTimers();
  });
});

describe("session explorer keyboard helpers", () => {
  const entries: SessionExplorerKeyboardEntry[] = [
    {
      expanded: false,
      expandKey: "api.example.com",
      kind: "host",
      level: 1,
      rowIndex: 0,
      rowKey: "host:api.example.com",
    },
    {
      expanded: false,
      expandKey: "api.example.com::reports",
      kind: "branch",
      level: 2,
      rowIndex: 1,
      rowKey: "branch:api.example.com::reports",
    },
    { kind: "leaf", level: 3, rowIndex: 2, rowKey: "leaf:s-1", sessionId: "s-1" },
    { kind: "leaf", level: 3, rowIndex: 3, rowKey: "leaf:s-2", sessionId: "s-2" },
    {
      expanded: false,
      expandKey: "__encrypted__",
      kind: "encrypted-group",
      level: 1,
      rowIndex: 4,
      rowKey: "encrypted-group",
    },
    {
      kind: "encrypted-tunnel",
      level: 2,
      rowIndex: 5,
      rowKey: "encrypted-tunnel:graph.facebook.com:443",
      tunnelKey: "graph.facebook.com:443",
    },
  ];

  it("resolves previous/next/Home/End traversal across expandable rows", () => {
    expect(resolveSessionExplorerKeyboardEntry(entries, 0, "down")).toEqual(entries[1]);
    expect(resolveSessionExplorerKeyboardEntry(entries, 1, "down")).toEqual(entries[2]);
    expect(resolveSessionExplorerKeyboardEntry(entries, 2, "up")).toEqual(entries[1]);
    expect(resolveSessionExplorerKeyboardEntry(entries, 0, "up")).toEqual(entries[0]);
    expect(resolveSessionExplorerKeyboardEntry(entries, 2, "home")).toEqual(entries[0]);
    expect(resolveSessionExplorerKeyboardEntry(entries, 2, "end")).toEqual(entries[5]);
    expect(resolveSessionExplorerKeyboardEntry(entries, 5, "down")).toEqual(entries[5]);
    expect(resolveSessionExplorerKeyboardEntry(entries, -1, "down")).toEqual(entries[0]);
    expect(resolveSessionExplorerKeyboardEntry([], 0, "down")).toBeUndefined();
  });

  it("finds parents and first children using tree levels", () => {
    expect(getSessionExplorerParentEntry(entries, 0)).toBeUndefined();
    // Host -> collapsed branch -> leaf, and the top-level Encrypted group.
    expect(getSessionExplorerParentEntry(entries, 1)).toEqual(entries[0]);
    expect(getSessionExplorerParentEntry(entries, 2)).toEqual(entries[1]);
    expect(getSessionExplorerParentEntry(entries, 3)).toEqual(entries[1]);
    expect(getSessionExplorerParentEntry(entries, 4)).toBeUndefined();
    expect(getSessionExplorerParentEntry(entries, 5)).toEqual(entries[4]);

    expect(getSessionExplorerFirstChildEntry(entries, 0)).toEqual(entries[1]);
    expect(getSessionExplorerFirstChildEntry(entries, 1)).toEqual(entries[2]);
    expect(getSessionExplorerFirstChildEntry(entries, 2)).toBeUndefined();
    expect(getSessionExplorerFirstChildEntry(entries, 4)).toEqual(entries[5]);
    expect(getSessionExplorerFirstChildEntry(entries, 5)).toBeUndefined();
  });

  it("finds the active selectable leaf or tunnel for a selection", () => {
    expect(findSessionExplorerKeyboardEntry(entries, { sessionId: "s-2" })).toEqual(entries[3]);
    expect(
      findSessionExplorerKeyboardEntry(entries, {
        encryptedTunnelKey: "graph.facebook.com:443",
      }),
    ).toEqual(entries[5]);
    expect(findSessionExplorerKeyboardEntry(entries, { sessionId: "missing" })).toBeUndefined();
    expect(findSessionExplorerKeyboardEntry(entries, {})).toBeUndefined();
  });
});
