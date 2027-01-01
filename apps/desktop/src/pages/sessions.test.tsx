import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { SessionSummary } from "@aiproxy/shared-types";
import type { PointerEvent as ReactPointerEvent } from "react";
import { useRef, type MouseEvent as ReactMouseEvent } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";
import type { EncryptedTunnelGroup } from "@/features/sessions/encrypted-tunnels.helpers";
import { SessionsPage } from "@/pages/sessions";
import {
  advanceSessionsListGeneration,
  getSessionsListGeneration,
  markSessionsSnapshotGeneration,
} from "@/features/sessions/session-cache.helpers";
import { useSessionContainerStore } from "@/features/sessions/session-container.store";
import {
  clearImportedSessions,
  upsertImportedSessions,
} from "@/features/sessions/imported-sessions.store";

const mockSetHeaderActions = vi.fn();
const mockLocation: { key: string; pathname: string; state: unknown } = {
  key: "default",
  pathname: "/",
  state: null,
};
const testState = vi.hoisted(() => ({
  runtimeSessions: [] as SessionSummary[],
  deleteSessions: vi.fn<(ids: string[]) => Promise<void>>().mockResolvedValue(undefined),
  deleteSessionsExcept: vi.fn<(keep: string) => Promise<void>>().mockResolvedValue(undefined),
  showSnackbar: vi.fn(),
  sessionDetail: {
    data: undefined as unknown,
    error: null as unknown,
    isFetching: false,
    isLoading: false,
    refetch: vi.fn(),
  },
  // P2-7: overridable query state so tests can reproduce a failed first load or
  // a cache that was warmed by events instead of a backend fetch.
  sessionsQuery: {
    error: null as unknown,
    isFetchedAfterMount: true,
    isFetching: false,
    isLoading: false,
    refetch: vi.fn(),
  },
}));
const EXPANDED_HOSTS_STORAGE_KEY = "aiproxy.sessions.expandedHosts";
const INSPECTOR_SPLIT_RATIO_STORAGE_KEY = "aiproxy.sessions.inspectorSplitRatio";
const SELECTED_SESSION_ID_STORAGE_KEY = "aiproxy.sessions.selectedSessionId";

vi.mock("react-router-dom", async () => {
  const actual = await vi.importActual<typeof import("react-router-dom")>("react-router-dom");

  return {
    ...actual,
    useLocation: () => mockLocation,
    useNavigate: () => vi.fn(),
    useOutletContext: () => ({ setHeaderActions: mockSetHeaderActions }),
  };
});

vi.mock("@/features/compose/compose-editor.store", () => ({
  useComposeEditorStore: (selector: (store: { loadFromSession: () => void }) => unknown) =>
    selector({ loadFromSession: vi.fn() }),
}));

vi.mock("@/features/compose/use-compose-request", () => ({
  useSendComposedRequest: () => ({ mutate: vi.fn() }),
}));

vi.mock("@/features/proxy-status/use-proxy-status", () => ({
  useClearSessions: () => ({ isPending: false, mutate: vi.fn() }),
  useProxyStatus: () => ({
    data: {
      activeWorkspaceId: "default",
      http2Enabled: true,
      port: 8888,
      running: false,
      sslEnabled: true,
    },
    error: null,
    isLoading: false,
  }),
  useStartProxy: () => ({ mutateAsync: vi.fn() }),
}));

vi.mock("@/features/workspace-manager/use-workspaces", () => ({
  useWorkspaces: () => ({
    data: [
      {
        createdAt: "2026-01-01T00:00:00Z",
        http2Enabled: true,
        id: "default",
        name: "Default",
        proxyPort: 8888,
        sslBlindHosts: [],
        sslEnabled: true,
        storagePath: "",
        systemProxyEnabled: false,
        updatedAt: "2026-01-01T00:00:00Z",
      },
    ],
  }),
  useUpdateWorkspace: () => ({ mutateAsync: vi.fn() }),
}));

vi.mock("@/features/sessions/use-session-context-actions", () => ({
  useSessionContextActions: () => ({
    contextMenuAnchor: null,
    contextMenuHost: null,
    contextMenuSession: null,
    domainContextMenuAnchor: null,
    handleCompose: vi.fn(),
    handleContextMenu: vi.fn(),
    handleContextMenuClose: vi.fn(),
    handleCopyCurl: vi.fn(),
    handleCopyRequest: vi.fn(),
    handleCopyResponse: vi.fn(),
    handleCopyUrl: vi.fn(),
    handleFocusDomain: vi.fn(),
    handleFocusHost: vi.fn(),
    handleFolderContextMenuClose: vi.fn(),
    handleHostContextMenu: vi.fn(),
    handleHostContextMenuClose: vi.fn(),
    handleIgnoreDomain: vi.fn(),
    handleIgnoreHost: vi.fn(),
    handleRepeatDirect: vi.fn(),
    handleSaveResponse: vi.fn(),
    handleSaveToCollection: vi.fn(),
    handleSaveToCollectionCancel: vi.fn(),
    handleSaveToCollectionConfirm: vi.fn(),
    handleSnackbarClose: vi.fn(),
    handleStopIgnoringDomain: vi.fn(),
    handleStopIgnoringHost: vi.fn(),
    handleUnfocusDomain: vi.fn(),
    handleUnfocusHost: vi.fn(),
    saveToCollectionSession: null,
    snackbarMessage: null,
    showSnackbar: testState.showSnackbar,
  }),
}));

vi.mock("@/features/sessions/use-session-detail", () => ({
  SESSION_DETAIL_QUERY_KEY: "session-detail",
  useSessionDetail: () => testState.sessionDetail,
}));

vi.mock("@/features/sessions/use-session-events", () => ({
  useSessionEvents: () => undefined,
}));

vi.mock("@/features/sessions/use-sessions", () => ({
  useSessions: () => ({ data: testState.runtimeSessions, ...testState.sessionsQuery }),
}));

vi.mock("@/services/events", () => ({
  onSessionRemove: () => Promise.resolve(() => {}),
  onSessionsCleared: () => Promise.resolve(() => {}),
  onSessionsRemoved: () => Promise.resolve(() => {}),
  onSessionUpsert: () => Promise.resolve(() => {}),
}));

vi.mock("@/services/commands", () => ({
  deleteSessions: testState.deleteSessions,
  deleteSessionsExcept: testState.deleteSessionsExcept,
  isCapturedSessionNotFoundError: () => false,
  listEncryptedTunnels: () => Promise.resolve([]),
  setFocusedHosts: () => Promise.resolve(),
  setMenuLocale: () => Promise.resolve(),
}));

vi.mock("@/components/shared/SetupChecklistCard", () => ({
  SetupChecklistCard: () => null,
}));

vi.mock("@/features/sessions/components/SessionsWorkspacePanel", () => ({
  SessionsWorkspacePanel: ({
    detailErrorMessage,
    expandedHosts,
    groups,
    inspectorSplitRatio,
    onInspectorResizeStart,
    onContextMenuEncryptedTunnel,
    onSelectSession,
    onRetryDetail,
    onToggleHost,
    searchValue,
    selectedSessionId,
  }: {
    detailErrorMessage: string | undefined;
    expandedHosts: string[];
    groups: unknown[];
    inspectorSplitRatio: number;
    onInspectorResizeStart: (event: ReactPointerEvent<HTMLDivElement>) => void;
    onContextMenuEncryptedTunnel: (group: EncryptedTunnelGroup, event: ReactMouseEvent) => void;
    onSelectSession: (sessionId: string) => void;
    onRetryDetail?: () => void;
    onToggleHost: (host: string) => void;
    searchValue: string;
    selectedSessionId: string | undefined;
  }) => {
    const gridRef = useRef<HTMLDivElement | null>(null);
    const splitterRef = useRef<HTMLDivElement | null>(null);

    return (
      <div>
        <div data-testid="expanded-hosts">{expandedHosts.join("|")}</div>
        <div data-testid="search-value">{searchValue}</div>
        <div data-testid="group-count">{String(groups.length)}</div>
        <div data-testid="inspector-ratio">{String(inspectorSplitRatio)}</div>
        <div data-testid="selected-session-id">{selectedSessionId ?? "none"}</div>
        {detailErrorMessage ? <div data-testid="detail-error">{detailErrorMessage}</div> : null}
        {onRetryDetail ? (
          <button data-testid="retry-session-detail" onClick={onRetryDetail} type="button">
            reload detail
          </button>
        ) : null}
        <div data-testid="inspector-grid" ref={gridRef}>
          <div
            data-testid="session-inspector-splitter"
            ref={splitterRef}
            onPointerDown={onInspectorResizeStart}
          />
        </div>
        <button
          data-testid="trigger-inspector-resize"
          onClick={() => {
            Object.defineProperty(gridRef.current, "getBoundingClientRect", {
              configurable: true,
              value: () => ({
                bottom: 400,
                height: 400,
                left: 0,
                right: 800,
                top: 0,
                width: 800,
                x: 0,
                y: 0,
                toJSON: () => ({}),
              }),
            });

            onInspectorResizeStart({
              clientY: 280,
              currentTarget: splitterRef.current,
              pointerId: 1,
              preventDefault: () => {},
            } as ReactPointerEvent<HTMLDivElement>);
          }}
          type="button"
        >
          resize
        </button>
        <button
          data-testid="toggle-api-host"
          onClick={() => onToggleHost("api.example.com")}
          type="button"
        >
          toggle host
        </button>
        <button
          data-testid="select-session"
          onClick={() => onSelectSession("session-1")}
          type="button"
        >
          select session
        </button>
        <button
          data-testid="open-encrypted-menu"
          onClick={(event) =>
            onContextMenuEncryptedTunnel(
              {
                active: 1,
                averageConnectMs: undefined,
                combinedBytes: 0,
                completed: 0,
                failed: 0,
                host: "encrypted.example.com",
                interrupted: 0,
                key: "encrypted:encrypted.example.com:443",
                lastActivityAt: "2026-04-11T10:00:00.000Z",
                port: 443,
                receivedBytes: 0,
                sentBytes: 0,
                startedAt: "2026-04-11T10:00:00.000Z",
                timespanMs: 0,
                total: 1,
                tunnels: [],
              } satisfies EncryptedTunnelGroup,
              event,
            )
          }
          type="button"
        >
          open encrypted menu
        </button>
      </div>
    );
  },
}));

vi.mock("@/features/sessions/components/SessionExportDialog", () => ({
  SessionExportDialog: () => null,
}));

vi.mock("@/features/sessions/components/SessionContextMenu", () => ({
  SessionContextMenu: ({
    onClearOthers,
  }: {
    onClearOthers: (session: SessionSummary) => Promise<void>;
  }) => (
    <button
      type="button"
      data-testid="clear-others"
      onClick={() => void onClearOthers(testState.runtimeSessions[0]!)}
    >
      Clear Others
    </button>
  ),
}));

vi.mock("@/features/sessions/components/DomainContextMenu", () => ({
  DomainContextMenu: () => null,
}));

vi.mock("@/features/collections/components/SaveToCollectionDialog", () => ({
  SaveToCollectionDialog: () => null,
}));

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

describe("SessionsPage inspector split ratio", () => {
  beforeEach(() => {
    mockSetHeaderActions.mockReset();
    testState.deleteSessions.mockClear();
    testState.deleteSessionsExcept.mockClear();
    testState.showSnackbar.mockClear();
    testState.sessionDetail = {
      data: undefined,
      error: null,
      isFetching: false,
      isLoading: false,
      refetch: vi.fn(),
    };
    // @ts-expect-error -- jsdom has no clipboard; start each test without a stub.
    delete navigator.clipboard;
    mockLocation.key = "default";
    mockLocation.pathname = "/";
    mockLocation.state = null;
    testState.runtimeSessions = [];
    testState.sessionsQuery = {
      error: null,
      isFetchedAfterMount: true,
      isFetching: false,
      isLoading: false,
      refetch: vi.fn(),
    };
    useSessionContainerStore.getState().clearSessions();
    const storage = new Map<string, string>();

    Object.defineProperty(window, "localStorage", {
      configurable: true,
      value: {
        getItem: (key: string) => storage.get(key) ?? null,
        removeItem: (key: string) => {
          storage.delete(key);
        },
        setItem: (key: string, value: string) => {
          storage.set(key, value);
        },
      },
    });

    Object.defineProperty(HTMLElement.prototype, "setPointerCapture", {
      configurable: true,
      value: vi.fn(),
    });
  });

  afterEach(() => {
    clearImportedSessions();
    // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
    delete navigator.clipboard;
  });

  it("refuses a stale Repeat placeholder after the real request replaces it", async () => {
    const pending = createSessionSummary({ id: "pending-repeat-1", statusCode: 0 });
    testState.runtimeSessions = [pending, createSessionSummary({ id: "source" })];
    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );
    await waitFor(() => expect(useSessionContainerStore.getState().hydrated).toBe(true));
    act(() => {
      const store = useSessionContainerStore.getState();
      store.removeSummary(pending.id);
      store.upsertSummary(createSessionSummary({ id: "real" }));
    });

    fireEvent.click(screen.getByTestId("clear-others"));

    expect(testState.deleteSessionsExcept).not.toHaveBeenCalled();
    expect(testState.deleteSessions).not.toHaveBeenCalled();
  });

  it("keeps a renderer-only HAR session by deleting explicit other ids", async () => {
    const summary = createSessionSummary({ id: "imported-har-1" });
    testState.runtimeSessions = [
      summary,
      createSessionSummary({ id: "captured" }),
      createSessionSummary({ id: "pending-repeat-1" }),
    ];
    upsertImportedSessions([
      {
        id: summary.id,
        summary,
        cookies: [],
        queryParams: [],
        requestHeaders: [],
        responseHeaders: [],
      },
    ]);
    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );
    await waitFor(() => expect(useSessionContainerStore.getState().hydrated).toBe(true));

    fireEvent.click(screen.getByTestId("clear-others"));
    await waitFor(() => expect(testState.deleteSessions).toHaveBeenCalledWith(["captured"]));
    expect(testState.deleteSessionsExcept).not.toHaveBeenCalled();
  });

  it("loads the stored inspector split ratio on first render", () => {
    window.localStorage.setItem(INSPECTOR_SPLIT_RATIO_STORAGE_KEY, "0.62");

    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    expect(screen.getByTestId("inspector-ratio")).toHaveTextContent("0.62");
  });

  it("persists the updated inspector split ratio after dragging the splitter", async () => {
    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    fireEvent.click(screen.getByTestId("trigger-inspector-resize"));

    await waitFor(() => {
      expect(screen.getByTestId("inspector-ratio")).toHaveTextContent("0.7");
      expect(window.localStorage.getItem(INSPECTOR_SPLIT_RATIO_STORAGE_KEY)).toBe("0.7");
    });
  });

  it("restores expanded session domains after the sessions page remounts", async () => {
    testState.runtimeSessions = [createSessionSummary({})];
    window.localStorage.setItem(EXPANDED_HOSTS_STORAGE_KEY, JSON.stringify(["api.example.com"]));

    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("group-count")).toHaveTextContent("1");
      expect(screen.getByTestId("expanded-hosts")).toHaveTextContent("api.example.com");
      expect(window.localStorage.getItem(EXPANDED_HOSTS_STORAGE_KEY)).toBe(
        JSON.stringify(["api.example.com"]),
      );
    });
  });

  it("persists selectedSessionId to localStorage when a session is selected", async () => {
    testState.runtimeSessions = [createSessionSummary({})];

    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("group-count")).toHaveTextContent("1");
    });

    fireEvent.click(screen.getByTestId("select-session"));

    await waitFor(() => {
      expect(window.localStorage.getItem(SELECTED_SESSION_ID_STORAGE_KEY)).toBe("session-1");
    });
  });

  it("restores selectedSessionId after the sessions page remounts", async () => {
    testState.runtimeSessions = [createSessionSummary({})];
    window.localStorage.setItem(SELECTED_SESSION_ID_STORAGE_KEY, "session-1");

    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("selected-session-id")).toHaveTextContent("session-1");
    });
  });

  it("applies a host filter passed from the insights page", async () => {
    testState.runtimeSessions = [createSessionSummary({})];
    mockLocation.key = "host-filter";
    mockLocation.state = {
      sessionHostFilter: {
        host: "api.example.com",
        requestedAt: 1,
      },
    };

    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("search-value")).toHaveTextContent("api.example.com");
      expect(screen.getByTestId("expanded-hosts")).toHaveTextContent("api.example.com");
    });
  });

  // P2-7: `hydrated` is a one-way latch. A failed first load used to seed an
  // empty list and mark the page hydrated, hiding every historical session for
  // the rest of the run (until the app restarted).
  it("does not latch hydration when the first session load fails", async () => {
    testState.sessionsQuery = {
      error: new Error("list_sessions failed"),
      isFetchedAfterMount: false,
      isFetching: false,
      isLoading: false,
      refetch: vi.fn(),
    };

    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => {
      expect(useSessionContainerStore.getState().hydrated).toBe(false);
    });
  });

  // P2-7: the sessions cache can be created by `setQueryData` from session
  // events before this lazy-loaded page mounts. Seeding from it skipped the
  // backend list entirely; the page must ask for an authoritative fetch first.
  it("refetches before seeding a cache that was warmed by events", async () => {
    testState.runtimeSessions = [createSessionSummary({})];
    // A fresh cache entry created by `setQueryData` was not produced by a fetch
    // after this page mounted.
    testState.sessionsQuery = {
      ...testState.sessionsQuery,
      isFetchedAfterMount: false,
    };

    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => {
      expect(testState.sessionsQuery.refetch).toHaveBeenCalledTimes(1);
      expect(useSessionContainerStore.getState().hydrated).toBe(false);
    });
  });

  // A list snapshot accepted before a clear/delete/import must never seed the
  // store back from a stale render closure; the page asks for one fresh list.
  it("does not seed a list snapshot whose generation was superseded", async () => {
    const staleSessions = [createSessionSummary({ id: "stale-session" })];
    markSessionsSnapshotGeneration(staleSessions, getSessionsListGeneration());
    advanceSessionsListGeneration();
    testState.runtimeSessions = staleSessions;
    testState.sessionsQuery = {
      ...testState.sessionsQuery,
      isFetchedAfterMount: true,
      refetch: vi.fn(),
    };

    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => {
      expect(testState.sessionsQuery.refetch).toHaveBeenCalledTimes(1);
    });
    expect(useSessionContainerStore.getState().hydrated).toBe(false);
    expect(useSessionContainerStore.getState().activeSessionIds).toEqual([]);
    expect(screen.getByTestId("group-count")).toHaveTextContent("0");
  });

  it("does not seed an unmarked snapshot rendered before a generation change", async () => {
    const oldSessions = [createSessionSummary({ id: "old-before-clear" })];
    testState.runtimeSessions = oldSessions;
    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );
    await waitFor(() => {
      expect(screen.getByTestId("group-count")).toHaveTextContent("1");
      expect(useSessionContainerStore.getState().hydrated).toBe(true);
    });

    testState.sessionsQuery = {
      ...testState.sessionsQuery,
      isFetchedAfterMount: true,
      refetch: vi.fn(),
    };
    await act(async () => {
      advanceSessionsListGeneration();
      useSessionContainerStore.getState().clearSessions();
    });

    await waitFor(() => {
      expect(testState.sessionsQuery.refetch).toHaveBeenCalledTimes(1);
    });
    expect(useSessionContainerStore.getState().hydrated).toBe(false);
    expect(useSessionContainerStore.getState().activeSessionIds).toEqual([]);
    expect(screen.getByTestId("group-count")).toHaveTextContent("0");
  });

  it("retries a stale snapshot after further generation advances and seeds a current one", async () => {
    const staleSessions = [createSessionSummary({ id: "stale-session" })];
    markSessionsSnapshotGeneration(staleSessions, getSessionsListGeneration());
    advanceSessionsListGeneration();
    testState.runtimeSessions = staleSessions;
    const refetch = vi.fn();
    testState.sessionsQuery = {
      ...testState.sessionsQuery,
      isFetchedAfterMount: true,
      refetch,
    };

    const view = render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => expect(refetch).toHaveBeenCalledTimes(1));
    expect(useSessionContainerStore.getState().hydrated).toBe(false);

    // Another clear/delete/import advances the generation while the first
    // stale retry is pending; the retry latch must follow the new generation.
    act(() => {
      advanceSessionsListGeneration();
    });
    await waitFor(() => expect(refetch).toHaveBeenCalledTimes(2));

    act(() => {
      advanceSessionsListGeneration();
    });
    await waitFor(() => expect(refetch).toHaveBeenCalledTimes(3));

    // A current snapshot for the latest generation arrives and seeds normally.
    const freshSessions = [createSessionSummary({ id: "fresh-session" })];
    markSessionsSnapshotGeneration(freshSessions);
    testState.runtimeSessions = freshSessions;
    view.rerender(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    await waitFor(() => {
      expect(useSessionContainerStore.getState().hydrated).toBe(true);
      expect(useSessionContainerStore.getState().activeSessionIds).toEqual(["fresh-session"]);
    });
    expect(screen.getByTestId("group-count")).toHaveTextContent("1");
    expect(refetch).toHaveBeenCalledTimes(3);
  });

  it("allows the stale retry again after a failed refresh recovers", async () => {
    const staleSessions = [createSessionSummary({ id: "stale-before-failure" })];
    markSessionsSnapshotGeneration(staleSessions, getSessionsListGeneration());
    advanceSessionsListGeneration();
    testState.runtimeSessions = staleSessions;
    const refetch = vi.fn();
    testState.sessionsQuery = {
      ...testState.sessionsQuery,
      isFetchedAfterMount: true,
      refetch,
    };

    const view = render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );
    await waitFor(() => expect(refetch).toHaveBeenCalledTimes(1));

    // The stale retry fails and surfaces sessionsError; the retry latch resets.
    testState.sessionsQuery = {
      ...testState.sessionsQuery,
      error: new Error("list_sessions failed"),
    };
    view.rerender(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );
    await waitFor(() => {
      expect(useSessionContainerStore.getState().hydrated).toBe(false);
    });

    // Once the error clears, the same stale snapshot is retried again rather
    // than being locked out for the rest of the generation.
    testState.sessionsQuery = {
      ...testState.sessionsQuery,
      error: null,
    };
    view.rerender(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );
    await waitFor(() => expect(refetch).toHaveBeenCalledTimes(2));
  });

  it("refetches the entire detail query when reload detail is requested", async () => {
    testState.runtimeSessions = [createSessionSummary({})];
    const refetch = vi.fn();
    testState.sessionDetail = {
      data: undefined,
      error: {
        code: "SESSION_DETAIL_DECODE_ERROR",
        message: "decode session detail field 'timing': invalid type",
      },
      isFetching: false,
      isLoading: false,
      refetch,
    };
    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    fireEvent.click(screen.getByTestId("select-session"));
    await waitFor(() =>
      expect(screen.getByTestId("detail-error")).toHaveTextContent(
        "decode session detail field 'timing': invalid type",
      ),
    );

    fireEvent.click(screen.getByTestId("retry-session-detail"));
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it("copies an encrypted tunnel host and reports success only after the write resolves", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    fireEvent.click(screen.getByTestId("open-encrypted-menu"));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Copy Host" }));

    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("encrypted.example.com");
    });
    expect(testState.showSnackbar).toHaveBeenCalledWith("Copied to clipboard");
    expect(testState.showSnackbar).not.toHaveBeenCalledWith("Copy failed");
  });

  it("reports a copy failure instead of success when the Clipboard API is missing", async () => {
    // @ts-expect-error -- jsdom has no clipboard; exercise the unavailable path.
    delete navigator.clipboard;
    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    fireEvent.click(screen.getByTestId("open-encrypted-menu"));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Copy Host" }));

    await waitFor(() => {
      expect(testState.showSnackbar).toHaveBeenCalledWith("Copy failed");
    });
    expect(testState.showSnackbar).not.toHaveBeenCalledWith("Copied to clipboard");
  });

  it("reports a copy failure when the clipboard write rejects", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn().mockRejectedValue(new Error("document not focused")) },
    });
    render(
      <AppProviders>
        <SessionsPage />
      </AppProviders>,
    );

    fireEvent.click(screen.getByTestId("open-encrypted-menu"));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Copy Host" }));

    await waitFor(() => {
      expect(testState.showSnackbar).toHaveBeenCalledWith("Copy failed");
    });
    expect(testState.showSnackbar).not.toHaveBeenCalledWith("Copied to clipboard");
  });
});
