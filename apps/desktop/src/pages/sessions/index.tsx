import { coerceAppError, DEFAULT_WORKSPACE_ID, isAppError } from "@aiproxy/shared-types";
import type { SessionSummary } from "@aiproxy/shared-types";
import DeleteSweepRoundedIcon from "@mui/icons-material/DeleteSweepRounded";
import { Snackbar, Stack } from "@mui/material";
import DownloadRoundedIcon from "@mui/icons-material/DownloadRounded";
import SpeedRoundedIcon from "@mui/icons-material/SpeedRounded";
import { useQueryClient } from "@tanstack/react-query";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { useLocation, useNavigate, useOutletContext } from "react-router-dom";
import { useShallow } from "zustand/react/shallow";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import type { AppShellOutletContext } from "@/components/layout/app-shell.types";
import { ConfirmDialog } from "@/components/shared/ConfirmDialog";
import { SetupChecklistCard } from "@/components/shared/SetupChecklistCard";
import { TopBarActionButton } from "@/components/shared/TopBarActionButton";
import { useProxyStatus, useStartProxy } from "@/features/proxy-status/use-proxy-status";
import { useClearSessions } from "@/features/proxy-status/use-proxy-status";
import { useUpdateWorkspace, useWorkspaces } from "@/features/workspace-manager/use-workspaces";
import { useComposeEditorStore } from "@/features/compose/compose-editor.store";
import { DomainContextMenu } from "@/features/sessions/components/DomainContextMenu";
import { EncryptedTunnelContextMenu } from "@/features/sessions/components/EncryptedTunnelContextMenu";
import { SessionContextMenu } from "@/features/sessions/components/SessionContextMenu";
import { SessionFolderContextMenu } from "@/features/sessions/components/SessionFolderContextMenu";
import { SaveToCollectionDialog } from "@/features/collections/components/SaveToCollectionDialog";
import {
  SaveResponseFilesDialog,
  type SaveResponseFilesTarget,
} from "@/features/sessions/components/SaveResponseFilesDialog";
import { SessionExportDialog } from "@/features/sessions/components/SessionExportDialog";
import type { WorkspaceHandle } from "@/features/sessions/components/SessionInspectorWorkspace";
import { SessionsWorkspacePanel } from "@/features/sessions/components/SessionsWorkspacePanel";
import { useSessionImportExport } from "@/features/sessions/use-session-import-export";
import {
  buildEncryptedTunnelGroups,
  ENCRYPTED_GROUP_KEY,
  planAddHostToInclude,
  type EncryptedTunnelGroup,
} from "@/features/sessions/encrypted-tunnels.helpers";
import { useSessionRepeat } from "@/features/sessions/use-session-repeat";
import {
  readSessionsHostFilterAction,
  readSessionsMenuAction,
} from "@/features/sessions/session-menu-actions";
import {
  readStorageValue,
  readStoredHosts,
  removeStorageValue,
  writeStorageValue,
} from "@/features/sessions/session-ui.helpers";
import { syncSessionCompareScopes } from "@/features/sessions/session-scope-registry";
import { useSessionContextActions } from "@/features/sessions/use-session-context-actions";
import { useSessionContainerStore } from "@/features/sessions/session-container.store";
import { SESSION_DETAIL_QUERY_KEY, useSessionDetail } from "@/features/sessions/use-session-detail";
import { useSessionFilters } from "@/features/sessions/use-session-filters";
import { useSessionSelection } from "@/features/sessions/use-session-selection";
import { usePendingSessionTimeout } from "@/features/sessions/use-pending-session-timeout";
import {
  useSessionExplorerLayout,
  EXPANDED_HOSTS_STORAGE_KEY,
  INSPECTOR_SPLIT_RATIO_STORAGE_KEY,
  REQUEST_COLLAPSED_STORAGE_KEY,
  SELECTED_SESSION_ID_STORAGE_KEY,
  FOCUSED_HOSTS_STORAGE_KEY,
} from "@/features/sessions/use-session-explorer-layout";
import { SESSIONS_QUERY_KEY, useSessions } from "@/features/sessions/use-sessions";
import {
  beginSessionsListInvalidation,
  filterSessionsListTombstones,
  getSessionsListGeneration,
  getSessionsSnapshotGeneration,
  invalidateInsightsCache,
  removeSessionSummaries,
  subscribeSessionsListGeneration,
} from "@/features/sessions/session-cache.helpers";
import { useEncryptedTunnels } from "@/features/sessions/use-encrypted-tunnels";
import { useI18n } from "@/i18n";
import { copyText } from "@/lib/clipboard";
import {
  deleteSessions,
  deleteSessionsExcept,
  isCapturedSessionNotFoundError,
  loadDefaultSslProxyingExclusions,
  setFocusedHosts as syncFocusedHosts,
} from "@/services/commands";
import { isTauriRuntime } from "@/services/commands/runtime";
import { hasImportedSession } from "@/features/sessions/imported-sessions.store";
import { logDevWarn } from "@/services/logger/dev-logger";
import {
  collectBranchSessions,
  collectVisibleSessionIds,
  reconcileExpandedKeys,
  resolveSessionHostUrl,
  type SessionPathBranch,
} from "@/features/sessions/session-explorer.helpers";
import {
  getSaveableSessions,
  hasSaveTargetConflicts,
} from "@/features/sessions/session-save-files.helpers";
import { saveResponseFiles, type SaveResponseFilesResult } from "@/services/commands";

const IGNORED_HOSTS_STORAGE_KEY = "aiproxy.sessions.ignoredHosts";
const COMPARE_BASE_SESSION_ID_STORAGE_KEY = "aiproxy.sessions.compareBaseSessionId";

export function SessionsPage() {
  const { t } = useI18n();
  const location = useLocation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const { setHeaderActions } = useOutletContext<AppShellOutletContext>();
  const loadFromSession = useComposeEditorStore((s) => s.loadFromSession);
  const { mutate: clearSessions, isPending: isClearingSessions } = useClearSessions();
  // Destructive: clearing the active container requires confirmation unless the
  // user opted out via the dialog checkbox (re-enablable in Settings).
  const [clearConfirmOpen, setClearConfirmOpen] = useState(false);
  const [clearDontAskAgain, setClearDontAskAgain] = useState(false);
  const [batchDeleteConfirmOpen, setBatchDeleteConfirmOpen] = useState(false);
  const skipClearSessionsConfirm = useAppPreferencesStore((s) => s.skipClearSessionsConfirm);
  const setSkipClearSessionsConfirm = useAppPreferencesStore((s) => s.setSkipClearSessionsConfirm);
  const { data: proxyStatus, error, isLoading } = useProxyStatus();
  const { data: workspaces = [] } = useWorkspaces();
  const updateWorkspaceMutation = useUpdateWorkspace();
  const startProxyMutation = useStartProxy();
  const {
    data: runtimeSessions = [],
    error: sessionsError,
    isFetchedAfterMount: sessionsFetchedAfterMount,
    isFetching: areSessionsFetching,
    isLoading: areSessionsLoading,
    refetch: refetchSessions,
  } = useSessions();
  const { data: encryptedTunnelSnapshot = [], error: encryptedTunnelsError } =
    useEncryptedTunnels();

  const lastHandledHostFilterActionRef = useRef(0);
  const lastHandledSessionSelectRef = useRef(0);

  // P0-3: fine-grained subscriptions instead of a whole-store `store()`
  // call. A full subscription re-rendered this page on EVERY store write
  // (including 10Hz summary upserts) even when none of the consumed fields
  // changed. Data fields get single-value selectors; actions are defined
  // once at store creation (stable references) so they share one `useShallow`
  // selector.
  const activeContainerId = useSessionContainerStore((s) => s.activeContainerId);
  const containers = useSessionContainerStore((s) => s.containers);
  const hydrated = useSessionContainerStore((s) => s.hydrated);
  // Consume the store's cached `activeSessionSummaries` derivation rather than
  // subscribing to the raw `sessionSummaryById` map. A raw-map subscription
  // handed this page a new reference on every upsert, so the page re-rendered
  // AND re-derived the active-session list (~10Hz under traffic) even though
  // the store already computes exactly this array once per write; the
  // store-side content cache also keeps the reference stable across unrelated
  // writes (selection, search text, expanded hosts…).
  const activeSessions = useSessionContainerStore((s) => s.activeSessionSummaries);
  const activeEncryptedTunnels = useSessionContainerStore((s) => s.activeEncryptedTunnels);
  const {
    seedSessions,
    addContainer,
    closeContainer,
    selectContainer,
    updateActiveContainer: updateContainer,
    clearOtherSessions,
    removeSummary: removeSummaryFromStore,
    clearSessions: clearStoreSessions,
    seedEncryptedTunnels,
    selectEncryptedTunnel,
  } = useSessionContainerStore(
    useShallow((s) => ({
      seedSessions: s.seedSessions,
      addContainer: s.addContainer,
      closeContainer: s.closeContainer,
      selectContainer: s.selectContainer,
      updateActiveContainer: s.updateActiveContainer,
      clearOtherSessions: s.clearOtherSessions,
      removeSummary: s.removeSummary,
      clearSessions: s.clearSessions,
      seedEncryptedTunnels: s.seedEncryptedTunnels,
      selectEncryptedTunnel: s.selectEncryptedTunnel,
    })),
  );

  const lastHandledMenuActionRef = useRef(0);

  // Workspace ref for Cmd+F
  const workspaceRef = useRef<WorkspaceHandle>(null);

  const activeContainer = containers.find((c) => c.id === activeContainerId) ?? containers[0];
  const activeWorkspaceId = proxyStatus?.activeWorkspaceId ?? DEFAULT_WORKSPACE_ID;
  const hasEncryptedTunnels = useMemo(
    () => activeEncryptedTunnels.some((tunnel) => tunnel.workspaceId === activeWorkspaceId),
    [activeEncryptedTunnels, activeWorkspaceId],
  );
  const currentWorkspace = useMemo(
    () =>
      workspaces.find((workspace) => workspace.id === activeWorkspaceId) ??
      workspaces.find((workspace) => workspace.id === DEFAULT_WORKSPACE_ID) ??
      null,
    [activeWorkspaceId, workspaces],
  );

  // Active sessions come straight from the store's cached derivation (see the
  // subscription note above) — no page-local re-derivation.

  // ═══ extracted hooks ════════════════════════════════════════════
  // Order matters: timeout hook produces displayActiveSessions which
  // the filter hook consumes for its ignore/throttle/domain pipelines.

  const { locallyTimedOutSessionIds, displayActiveSessions, markSessionLocallyTimedOut } =
    usePendingSessionTimeout({ activeSessions });

  const {
    focusedHosts,
    setFocusedHosts,
    ignoredHosts,
    setIgnoredHosts,
    showOnlyThrottled,
    setShowOnlyThrottled,
    compareBaseSessionId,
    setCompareBaseSessionId,
    hostGroups,
    visibleSessions,
    toggleHost,
  } = useSessionFilters({
    activeWorkspaceId: proxyStatus?.activeWorkspaceId,
    displayActiveSessions,
    updateContainer,
    searchValue: activeContainer?.searchValue ?? "",
  });

  const normalizedIgnoredHosts = useMemo(
    () => new Set(Array.from(ignoredHosts, (host) => host.trim().toLowerCase())),
    [ignoredHosts],
  );

  // The Encrypted group is intentionally outside `hostGroups`: it has no
  // Request/Response detail, its own selection, and its own Overview. Filtering
  // it here keeps the normal session pipeline untouched.
  const encryptedGroups = useMemo(() => {
    if (showOnlyThrottled) {
      return [];
    }
    return buildEncryptedTunnelGroups(activeEncryptedTunnels, {
      workspaceId: activeWorkspaceId,
      ignoredHosts: normalizedIgnoredHosts,
      keyword: activeContainer?.searchValue ?? "",
    });
  }, [
    activeContainer?.searchValue,
    activeEncryptedTunnels,
    activeWorkspaceId,
    normalizedIgnoredHosts,
    showOnlyThrottled,
  ]);

  const selectedEncryptedTunnelKey = activeContainer?.selectedEncryptedTunnelKey;
  const selectedEncryptedTunnelGroup = useMemo(
    () =>
      selectedEncryptedTunnelKey
        ? encryptedGroups.find((group) => group.key === selectedEncryptedTunnelKey)
        : undefined,
    [encryptedGroups, selectedEncryptedTunnelKey],
  );

  useEffect(() => {
    if (encryptedTunnelSnapshot.length > 0) {
      seedEncryptedTunnels(encryptedTunnelSnapshot);
    }
  }, [encryptedTunnelSnapshot, seedEncryptedTunnels]);

  useEffect(() => {
    if (!encryptedTunnelsError) {
      return;
    }
    logDevWarn("ui.sessions", "encrypted_tunnels_snapshot_failed", {
      error: coerceAppError(encryptedTunnelsError).message,
    });
  }, [encryptedTunnelsError]);

  // A filtered-out / evicted / cleared group must not keep a stale Overview
  // selection around.
  useEffect(() => {
    if (!selectedEncryptedTunnelKey || selectedEncryptedTunnelGroup) {
      return;
    }
    updateContainer((container) => {
      if (container.selectedEncryptedTunnelKey !== selectedEncryptedTunnelKey) {
        return container;
      }
      const next = { ...container };
      delete next.selectedEncryptedTunnelKey;
      return next;
    });
  }, [selectedEncryptedTunnelGroup, selectedEncryptedTunnelKey, updateContainer]);

  // Visual tree order of the currently visible leaves — the single source of
  // truth for keyboard navigation and Shift+click range selection.
  const visibleSessionOrder = useMemo(
    () => collectVisibleSessionIds(hostGroups, activeContainer?.expandedHosts ?? []),
    [activeContainer?.expandedHosts, hostGroups],
  );

  const {
    selectedSession,
    selectedRawSession,
    isSelectedSessionLocallyTimedOut,
    sessionSelectionNonce,
    multiSelectedSessionIds,
    handleSelectedSessionChange,
    clearMultiSelection,
    bumpSelectionNonce,
  } = useSessionSelection({
    visibleSessions,
    visibleSessionOrder,
    activeSessions,
    selectedSessionId: activeContainer?.selectedSessionId,
    locallyTimedOutSessionIds,
    updateContainer,
  });

  const {
    explorerWidth,
    defaultInspectorSplitRatio,
    startExplorerResize,
    startInspectorResize,
    handleRequestCollapsedChange,
    handleSearchValueChange,
    handleRequestTabChange,
    handleResponseTabChange,
  } = useSessionExplorerLayout({
    updateContainer,
    requestCollapsed: activeContainer?.requestCollapsed ?? false,
  });

  const selectedSessionIdValue = selectedSession?.id;
  const {
    data: selectedSessionDetail,
    error: sessionDetailError,
    isLoading: isSessionDetailLoading,
  } = useSessionDetail(isSelectedSessionLocallyTimedOut ? undefined : selectedSessionIdValue);
  const isStaleSessionDetailError = isCapturedSessionNotFoundError(sessionDetailError);

  // ── existing imperative handlers ─────────────────────────────────

  useEffect(() => {
    if (useSessionContainerStore.getState().hydrated) return;
    const storedSessionId = readStorageValue(SELECTED_SESSION_ID_STORAGE_KEY);
    useSessionContainerStore.getState().init({
      expandedHosts: readStoredHosts(EXPANDED_HOSTS_STORAGE_KEY),
      inspectorSplitRatio: defaultInspectorSplitRatio,
      requestCollapsed: readStorageValue(REQUEST_COLLAPSED_STORAGE_KEY) === "true",
      requestTab: "query",
      responseTab: "overview",
      ...(storedSessionId ? { selectedSessionId: storedSessionId } : {}),
    });
  }, [defaultInspectorSplitRatio]);

  useEffect(() => {
    if (
      !selectedSessionIdValue ||
      !selectedSession ||
      !selectedRawSession ||
      selectedRawSession.statusCode > 0 ||
      !isStaleSessionDetailError
    ) {
      return;
    }

    logDevWarn("ui.sessions", "selected_pending_session_detail_missing", {
      host: selectedSession.host,
      method: selectedSession.method,
      path: selectedSession.path,
      sessionId: selectedSession.id,
      startedAt: selectedSession.startedAt,
      statusCode: selectedSession.statusCode,
      url: selectedSession.url,
    });
    markSessionLocallyTimedOut(selectedSession.id);
    queryClient.removeQueries({ queryKey: [SESSION_DETAIL_QUERY_KEY, selectedSessionIdValue] });
  }, [
    isStaleSessionDetailError,
    markSessionLocallyTimedOut,
    queryClient,
    selectedRawSession,
    selectedSession,
    selectedSessionIdValue,
  ]);

  const sessionsErrorMessage = getOperationErrorMessage(
    sessionsError,
    t("sessionsPage.sessionsLoadError"),
  );

  // P2-7: `hydrated` is a one-way latch, so only seed it from a list the backend
  // actually produced for this page:
  //  - a failed first `list_sessions` must not latch an empty list (history would
  //    stay invisible until the app restarts);
  //  - the `["sessions"]` cache can be created before this lazy-loaded page
  //    mounts (AppShell's `useSessionEvents` calls `setQueryData` on every
  //    upsert), and a fresh 60s-stale entry would otherwise seed one session and
  //    skip the backend list entirely.
  // When the cache was not filled by a fetch after this page mounted, ask for one
  // once; a genuinely fetched list then seeds normally.
  const listGeneration = useSyncExternalStore(
    subscribeSessionsListGeneration,
    getSessionsListGeneration,
    getSessionsListGeneration,
  );
  const refetchSessionsRequestedRef = useRef(false);
  // Stale retries are allowed once per list generation (not once per mount):
  // another clear/delete/import advances the generation and triggers a fresh
  // retry; a failed retry clears the latch so a later recovery can try again;
  // seeding a current snapshot resets it.
  const staleRetryGenerationRef = useRef<number | null>(null);
  const pageMountedGenerationRef = useRef(listGeneration);

  useEffect(() => {
    if (sessionsError) {
      // A failed list request (including a stale-snapshot retry) must not
      // leave the retry latch closed; a later recovery can try again.
      staleRetryGenerationRef.current = null;
      return;
    }
    if (areSessionsLoading || areSessionsFetching) {
      return;
    }
    if (useSessionContainerStore.getState().hydrated) {
      return;
    }

    // An array marked with an older generation is definitely stale. Unmarked
    // arrays come from event handlers/query-cache writes; they are current only
    // when the page has not observed a destructive generation change since it
    // mounted (empty post-clear lists are always safe to seed). A fresh
    // equal-content response may reuse an older array reference under
    // structural sharing; getSessionsSnapshotGeneration resolves that to the
    // current generation when its content matches the latest accepted snapshot.
    const snapshotGeneration = getSessionsSnapshotGeneration(runtimeSessions);
    const snapshotIsCurrent =
      snapshotGeneration !== undefined
        ? snapshotGeneration === listGeneration
        : listGeneration === pageMountedGenerationRef.current || runtimeSessions.length === 0;
    if (!snapshotIsCurrent) {
      // A list snapshot accepted before a clear/delete/import must never seed
      // the store again. Ask for one fresh authoritative list instead of
      // latching stale rows back into Zustand.
      if (staleRetryGenerationRef.current !== listGeneration) {
        staleRetryGenerationRef.current = listGeneration;
        const retry = refetchSessions();
        if (retry && typeof retry.then === "function") {
          void retry.then(
            (result) => {
              const resultError = (result as { error?: unknown } | undefined)?.error;
              if (resultError && staleRetryGenerationRef.current === listGeneration) {
                staleRetryGenerationRef.current = null;
              }
            },
            () => {
              if (staleRetryGenerationRef.current === listGeneration) {
                staleRetryGenerationRef.current = null;
              }
            },
          );
        }
      }
      return;
    }
    staleRetryGenerationRef.current = null;

    if (!sessionsFetchedAfterMount) {
      if (!refetchSessionsRequestedRef.current) {
        refetchSessionsRequestedRef.current = true;
        void refetchSessions();
      }
      return;
    }

    // Keep sessions that arrived through events between the fetch and this seed:
    // the snapshot cannot contain a capture that completed after it was taken.
    // Eviction tombstones recorded after this render must also stay out of the
    // store even if the rendered snapshot predates them.
    const seedableRuntimeSessions = filterSessionsListTombstones(runtimeSessions);
    const knownIds = new Set(seedableRuntimeSessions.map((session) => session.id));
    const storeOnlySessions = filterSessionsListTombstones(
      Object.values(useSessionContainerStore.getState().sessionSummaryById).filter(
        (session) => !knownIds.has(session.id),
      ),
    );

    seedSessions([...seedableRuntimeSessions, ...storeOnlySessions]);
  }, [
    areSessionsFetching,
    areSessionsLoading,
    listGeneration,
    refetchSessions,
    runtimeSessions,
    seedSessions,
    sessionsError,
    sessionsFetchedAfterMount,
  ]);

  // Persist focused / ignored hosts
  useEffect(() => {
    if (focusedHosts.size > 0) {
      writeStorageValue(FOCUSED_HOSTS_STORAGE_KEY, JSON.stringify(Array.from(focusedHosts)));
      return;
    }
    removeStorageValue(FOCUSED_HOSTS_STORAGE_KEY);
  }, [focusedHosts]);

  useEffect(() => {
    void syncFocusedHosts(Array.from(focusedHosts)).catch(() => {
      // Session focus is a best-effort optimization for Rust-side eviction.
    });
  }, [focusedHosts]);

  useEffect(() => {
    if (ignoredHosts.size === 0) {
      removeStorageValue(IGNORED_HOSTS_STORAGE_KEY);
      return;
    }
    writeStorageValue(IGNORED_HOSTS_STORAGE_KEY, JSON.stringify(Array.from(ignoredHosts)));
  }, [ignoredHosts]);

  // Persist container state
  useEffect(() => {
    const expandedHosts = activeContainer?.expandedHosts ?? [];
    if (expandedHosts.length === 0) {
      removeStorageValue(EXPANDED_HOSTS_STORAGE_KEY);
      return;
    }
    writeStorageValue(EXPANDED_HOSTS_STORAGE_KEY, JSON.stringify(expandedHosts));
  }, [activeContainer?.expandedHosts]);

  useEffect(() => {
    writeStorageValue(
      INSPECTOR_SPLIT_RATIO_STORAGE_KEY,
      String(activeContainer?.inspectorSplitRatio ?? defaultInspectorSplitRatio),
    );
  }, [activeContainer?.inspectorSplitRatio, defaultInspectorSplitRatio]);

  useEffect(() => {
    writeStorageValue(
      REQUEST_COLLAPSED_STORAGE_KEY,
      String(activeContainer?.requestCollapsed ?? false),
    );
  }, [activeContainer?.requestCollapsed]);

  // The `containers` array identity changes on every high-frequency session
  // update (~10Hz under load); only rewrite the compare scopes when the synced
  // content (id, label, sessionIds) actually changes. Compare a content
  // signature instead of the array identity.
  const compareScopesSignature = useMemo(
    () =>
      JSON.stringify(
        containers.map((container) => [
          container.id,
          t("sessionsPage.containers.sessionTitle", { index: container.labelNumber }),
          container.sessionIds,
        ]),
      ),
    [containers, t],
  );
  const lastSyncedCompareScopesRef = useRef<string | null>(null);

  useEffect(() => {
    if (lastSyncedCompareScopesRef.current === compareScopesSignature) return;
    lastSyncedCompareScopesRef.current = compareScopesSignature;
    syncSessionCompareScopes(
      containers.map((container) => ({
        id: container.id,
        label: t("sessionsPage.containers.sessionTitle", { index: container.labelNumber }),
        sessionIds: container.sessionIds,
        updatedAt: new Date().toISOString(),
      })),
    );
  }, [compareScopesSignature, containers, t]);

  // Cmd+F / Ctrl+F to activate inspector search
  useEffect(() => {
    function handleKeyDown(event: KeyboardEvent) {
      if ((event.metaKey || event.ctrlKey) && event.key === "f") {
        event.preventDefault();
        workspaceRef.current?.activateSearch();
      }
    }
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, []);

  useEffect(() => {
    if (!hydrated || !activeContainer) return;

    const nextExpandedHosts = reconcileExpandedKeys(
      activeContainer.expandedHosts,
      hostGroups,
      // Keep the user's expanded state while search/ignore/throttle filters
      // temporarily hide the group. Only evict it when the active workspace
      // actually has no encrypted tunnels (e.g. after Clear).
      hasEncryptedTunnels ? [ENCRYPTED_GROUP_KEY] : [],
    );
    if (areStringArraysEqual(nextExpandedHosts, activeContainer.expandedHosts)) return;

    updateContainer((container) => ({
      ...container,
      expandedHosts: nextExpandedHosts,
    }));
  }, [activeContainer, hasEncryptedTunnels, hostGroups, hydrated, updateContainer]);

  const {
    contextMenuAnchor,
    contextMenuHost,
    contextMenuSession,
    domainContextMenuAnchor,
    snackbarMessage,
    handleCompose,
    handleContextMenu,
    handleContextMenuClose,
    handleCopyCurl,
    handleCopyHostUrl,
    handleCopyRequest,
    handleCopyResponse,
    handleCopyUrl,
    folderContextMenuAnchor,
    folderContextTarget,
    handleFocusDomain,
    handleFocusHost,
    handleFolderContextMenu,
    handleFolderContextMenuClose,
    handleHostContextMenu,
    handleHostContextMenuClose,
    handleIgnoreDomain,
    handleIgnoreHost,
    handleRepeatDirect,
    handleSaveResponse,
    handleSaveToCollection,
    handleSaveToCollectionCancel,
    handleSaveToCollectionConfirm,
    handleSnackbarClose,
    showSnackbar,
    handleStopIgnoringDomain,
    handleStopIgnoringHost,
    handleUnfocusDomain,
    handleUnfocusHost,
    saveToCollectionSession,
  } = useSessionContextActions({
    loadFromSession,
    navigate,
    setFocusedHosts,
    setIgnoredHosts,
  });

  const [encryptedContextMenu, setEncryptedContextMenu] = useState<{
    anchor: { left: number; top: number };
    group: EncryptedTunnelGroup;
  } | null>(null);

  const handleSelectEncryptedTunnel = useCallback(
    (groupKey: string) => {
      selectEncryptedTunnel(groupKey);
      clearMultiSelection();
    },
    [clearMultiSelection, selectEncryptedTunnel],
  );

  const handleEncryptedContextMenu = useCallback(
    (group: EncryptedTunnelGroup, event: React.MouseEvent) => {
      event.preventDefault();
      handleContextMenuClose();
      handleHostContextMenuClose();
      handleFolderContextMenuClose();
      setEncryptedContextMenu({
        anchor: { left: event.clientX - 2, top: event.clientY - 4 },
        group,
      });
    },
    [handleContextMenuClose, handleFolderContextMenuClose, handleHostContextMenuClose],
  );

  const handleEncryptedContextMenuClose = useCallback(() => {
    setEncryptedContextMenu(null);
  }, []);

  useEffect(() => {
    // Keep the tree's context menus mutually exclusive: opening a session or
    // domain menu closes a still-open Encrypted menu.
    if (contextMenuAnchor || domainContextMenuAnchor || folderContextMenuAnchor) {
      setEncryptedContextMenu(null);
    }
  }, [contextMenuAnchor, domainContextMenuAnchor, folderContextMenuAnchor]);

  const handleCopyEncryptedHost = useCallback(
    (host: string) => {
      void copyText(host, {
        successMessage: t("contextMenu.copiedToClipboard"),
        failureMessage: t("contextMenu.copyFailed"),
        notify: (message) => showSnackbar(message),
      });
    },
    [showSnackbar, t],
  );

  const contextMenuHostUrl = useMemo(
    () => resolveSessionHostUrl(visibleSessions, contextMenuHost),
    [contextMenuHost, visibleSessions],
  );

  // ═══ repeat & import/export hooks ═══════════════════════════════

  const { handleRepeatSession, handleRepeat } = useSessionRepeat({
    selectedSession,
    handleRepeatDirect,
    updateContainer,
    bumpSelectionNonce,
  });

  const {
    exportDialogOpen,
    exportDialogInitialScope,
    exportDialogHostScope,
    importSnackbarMessage,
    handleExportSession,
    handleExportSessions,
    handleExportHost,
    handleImportHarPickerOpen,
    handleOpenExportDialog,
    setExportDialogOpen,
    setExportDialogInitialScope,
    setExportDialogHostScope,
    setImportSnackbarMessage,
  } = useSessionImportExport({
    queryClient,
    visibleSessions,
    onImportComplete: (details) => {
      clearMultiSelection();
      for (const d of details) {
        useSessionContainerStore.getState().upsertSummary(d.summary);
      }
      updateContainer((c) => ({
        ...c,
        ...(details[0]?.id ? { selectedSessionId: details[0].id } : {}),
      }));
      bumpSelectionNonce();
    },
  });

  const handleClearOthers = useCallback(
    async (session: SessionSummary) => {
      // Imported (HAR) sessions have no backend row, so the `sessions-removed`
      // event cannot cover them; they are removed from the store locally once
      // the backend delete succeeds.
      const importedIdsToRemove = useSessionContainerStore
        .getState()
        .activeSessionIds.filter((id) => id !== session.id && hasImportedSession(id));
      const pruneImportedFromUi = () => {
        const store = useSessionContainerStore.getState();
        for (const id of importedIdsToRemove) {
          store.removeSummary(id);
        }
        queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, (current = []) =>
          removeSessionSummaries(current, importedIdsToRemove),
        );
      };
      beginSessionsListInvalidation(queryClient);
      try {
        await deleteSessionsExcept(session.id);
      } catch (error) {
        logDevWarn("ui.sessions", "clear_other_sessions_failed", {
          error,
          keepSessionId: session.id,
        });
        // The backend can commit the DB delete and still report body-file
        // cleanup failures. That partial success (sessionsDeleted=true) must
        // still prune renderer-only imports from the container store and the
        // sessions query cache; the service already removed their detail map.
        if (coerceAppError(error).details?.sessionsDeleted === true) {
          invalidateInsightsCache(queryClient);
          pruneImportedFromUi();
        }
        showSnackbar(t("sessionsPage.clearOthersFailed"));
        return;
      }
      invalidateInsightsCache(queryClient);
      if (!isTauriRuntime()) {
        // No backend events outside the Tauri runtime; remove locally.
        clearOtherSessions(session.id);
        return;
      }
      pruneImportedFromUi();
    },
    [clearOtherSessions, queryClient, showSnackbar, t],
  );

  // Sessions visible in the current filtered tree that are part of the
  // multi-selection (Cmd/Ctrl+click). Shared by the batch action bar.
  const selectedMultiSessions = useMemo(
    () => visibleSessions.filter((session) => multiSelectedSessionIds.has(session.id)),
    [multiSelectedSessionIds, visibleSessions],
  );

  const handleExportSelected = useCallback(() => {
    if (selectedMultiSessions.length === 0) return;
    handleExportSessions(selectedMultiSessions);
  }, [handleExportSessions, selectedMultiSessions]);

  const handleSaveSelectedResponses = useCallback(async () => {
    if (selectedMultiSessions.length === 0) return;

    let savedCount = 0;
    let failedCount = 0;
    let skippedCount = 0;
    for (const session of selectedMultiSessions) {
      try {
        // M7: binary or missing bodies are skipped-with-reason instead of
        // vanishing from every count — the user is routed to the
        // binary-capable Save Response Files flow.
        const outcome = await handleSaveResponse(session);
        if (outcome === "saved") {
          savedCount += 1;
        } else {
          skippedCount += 1;
        }
      } catch (error) {
        // M-low: a failed save (e.g. detail load error) used to be skipped
        // silently — the user only saw "saved N" with no hint that any
        // failed or why. Log each failure and surface the count.
        failedCount += 1;
        logDevWarn("ui.sessions", "batch_save_response_failed", {
          error: String(error),
          sessionId: session.id,
        });
      }
    }
    if (failedCount > 0) {
      showSnackbar(
        t("sessionsPage.batchSaveResponsesDoneWithFailures", {
          count: savedCount,
          failedCount: String(failedCount),
        }),
      );
      return;
    }
    if (skippedCount > 0) {
      showSnackbar(
        t("sessionsPage.batchSaveResponsesDoneWithSkips", {
          count: savedCount,
          skippedCount: String(skippedCount),
        }),
      );
      return;
    }
    showSnackbar(t("sessionsPage.batchSaveResponsesDone", { count: savedCount }));
  }, [handleSaveResponse, selectedMultiSessions, showSnackbar, t]);

  // M7: the context menu used to drop the save result on the floor, so a
  // binary-only body failed with no feedback at all. Announce the outcome
  // and route the user to the binary-capable flows.
  const handleSaveResponseFromMenu = useCallback(
    async (session: SessionSummary) => {
      const outcome = await handleSaveResponse(session).catch(() => "failed" as const);
      if (outcome === "binaryBody") {
        showSnackbar(t("sessionsPage.saveResponseBinaryBody"));
        return;
      }
      if (outcome === "missingBody") {
        showSnackbar(t("sessionsPage.saveResponseNoBody"));
      }
    },
    [handleSaveResponse, showSnackbar, t],
  );

  const handleRequestDeleteSelected = useCallback(() => {
    if (selectedMultiSessions.length === 0) return;
    setBatchDeleteConfirmOpen(true);
  }, [selectedMultiSessions.length]);

  const handleConfirmDeleteSelected = useCallback(async () => {
    const count = selectedMultiSessions.length;
    if (count === 0) {
      setBatchDeleteConfirmOpen(false);
      return;
    }

    const ids = selectedMultiSessions.map((session) => session.id);
    beginSessionsListInvalidation(queryClient);
    try {
      await deleteSessions(ids);
    } catch (error) {
      logDevWarn("ui.sessions", "batch_delete_sessions_failed", {
        error,
        sessionCount: count,
      });
      showSnackbar(t("sessionsPage.batchDeleteFailed"));
      return;
    }

    invalidateInsightsCache(queryClient);
    if (!isTauriRuntime()) {
      // No backend events outside the Tauri runtime; remove locally.
      for (const id of ids) {
        removeSummaryFromStore(id);
      }
    }
    // In the Tauri runtime the backend's `sessions-removed` event drives the
    // local store/query removal (and tombstones the ids against late upserts).
    clearMultiSelection();
    setBatchDeleteConfirmOpen(false);
    showSnackbar(t("sessionsPage.batchDeleteDone", { count }));
  }, [
    clearMultiSelection,
    queryClient,
    removeSummaryFromStore,
    selectedMultiSessions,
    showSnackbar,
    t,
  ]);

  // ═══ save captured files (tree folder → directory) ══════════════

  const [saveFilesTarget, setSaveFilesTarget] = useState<SaveResponseFilesTarget | null>(null);

  const handleContextMenuFolder = useCallback(
    (node: SessionPathBranch, event: React.MouseEvent) => {
      handleFolderContextMenu(
        { label: node.segmentLabel, sessions: collectBranchSessions(node) },
        event,
      );
    },
    [handleFolderContextMenu],
  );

  const handleSaveFilesCompleted = useCallback(
    (result: SaveResponseFilesResult) => {
      setSaveFilesTarget(null);

      // A run where nothing was written is one of two very different
      // outcomes: every write failed (a disk/permission problem worth its own
      // message) versus genuinely nothing to save (WebSocket/empty bodies).
      if (result.savedCount === 0) {
        showSnackbar(
          result.failedCount > 0
            ? t("sessionsSaveFiles.messages.allFailed", { directory: result.directory })
            : t("sessionsSaveFiles.messages.nothingSaved"),
        );
        return;
      }

      // Write failures are never "skipped": skipped means there was nothing to
      // write, failed means we tried and could not.
      let message =
        result.failedCount > 0
          ? t("sessionsSaveFiles.messages.savedWithFailures", {
              count: result.savedCount,
              directory: result.directory,
              failed: result.failedCount,
            })
          : result.skippedCount > 0
            ? t("sessionsSaveFiles.messages.savedPartial", {
                count: result.savedCount,
                directory: result.directory,
                skipped: result.skippedCount,
              })
            : t("sessionsSaveFiles.messages.saved", {
                count: result.savedCount,
                directory: result.directory,
              });

      if (result.truncatedCount > 0) {
        message +=
          " " +
          t("sessionsSaveFiles.messages.truncatedNote", {
            count: result.truncatedCount,
          });
      }

      showSnackbar(message);
    },
    [showSnackbar, t],
  );

  /**
   * Entry point for both folder and host "Save All Files...". The conflict
   * strategy only matters when two requests would land on the same file, so
   * when nothing collides the dialog is skipped and the OS directory picker
   * opens straight away.
   */
  const handleRequestSaveFiles = useCallback(
    (target: SaveResponseFilesTarget) => {
      const saveableSessions = getSaveableSessions(target.sessions);

      if (saveableSessions.length === 0) {
        showSnackbar(t("sessionsSaveFiles.messages.nothingSaved"));
        return;
      }

      if (hasSaveTargetConflicts(saveableSessions)) {
        setSaveFilesTarget(target);
        return;
      }

      // The precheck found no collisions. keepAll is the safe implicit choice:
      // if the backend's normalization still collides two paths (see
      // `hasSaveTargetConflicts`), suffixes preserve everything.
      void saveResponseFiles({
        sessionIds: saveableSessions.map((session) => session.id),
        conflictStrategy: "keepAll",
        title: t("sessionsSaveFiles.pickerTitle"),
      })
        .then((result) => {
          if (result) {
            handleSaveFilesCompleted(result);
          }
        })
        .catch((error: unknown) => {
          // Command wrappers throw plain `AppError` objects (never `Error`
          // instances); extract the message the way the rest of the app does.
          showSnackbar(coerceAppError(error).message.trim() || t("common.errors.generic"));
        });
    },
    [handleSaveFilesCompleted, showSnackbar, t],
  );

  const handleSaveHostFiles = useCallback(
    (host: string) => {
      handleRequestSaveFiles({
        label: host,
        sessions: visibleSessions.filter((session) => session.host === host),
      });
    },
    [handleRequestSaveFiles, visibleSessions],
  );

  const handleGoToBreakpoints = useCallback(() => {
    navigate("/rules");
  }, [navigate]);

  const handleGoToRules = useCallback(() => {
    navigate("/rules");
  }, [navigate]);

  const handleCreateRewrite = useCallback(
    (session: SessionSummary) => {
      navigate("/rules", {
        state: {
          rewriteSeed: {
            host: session.host,
            method: session.method,
            path: session.path,
            url: session.url,
          },
        },
      });
    },
    [navigate],
  );

  const handleCreateMapLocal = useCallback(
    (session: SessionSummary) => {
      navigate("/rules", {
        state: {
          mapLocalSeed: {
            host: session.host,
            method: session.method,
            path: session.path,
            url: session.url,
          },
        },
      });
    },
    [navigate],
  );

  const handleToggleSslDecrypt = useCallback(
    async (host: string) => {
      if (!currentWorkspace || !host) return;

      const currentList = currentWorkspace.sslBlindHosts ?? [];
      const isDisabling = !currentList.includes(host);
      const nextList = isDisabling
        ? [...currentList, host]
        : currentList.filter((candidate) => candidate !== host);

      try {
        await updateWorkspaceMutation.mutateAsync({
          workspaceId: currentWorkspace.id,
          sslBlindHosts: nextList,
        });

        // Applying the new per-host setting requires a proxy restart so fresh
        // CONNECT tunnels pick up the updated blind list (same pattern as the
        // global SSL toggle on the settings page).
        if (proxyStatus?.running) {
          await startProxyMutation.mutateAsync({
            enableHttp2: proxyStatus.http2Enabled ?? true,
            enableSsl: proxyStatus.sslEnabled,
            port: proxyStatus.port,
            workspaceId: currentWorkspace.id,
          });
        }

        showSnackbar(
          t(isDisabling ? "sessionsPage.sslDecryptDisabled" : "sessionsPage.sslDecryptEnabled", {
            host,
          }),
        );
      } catch (error) {
        // M-low: the failure spans two commands (workspace update + proxy
        // restart); the old catch dropped the reason for both.
        logDevWarn("ui.sessions", "ssl_decrypt_toggle_failed", {
          error: coerceAppError(error).message,
          host,
          workspaceId: currentWorkspace.id,
        });
        showSnackbar(t("sessionsPage.sslDecryptToggleFailed"));
      }
    },
    [currentWorkspace, proxyStatus, showSnackbar, startProxyMutation, t, updateWorkspaceMutation],
  );

  const handleAddToIncludeList = useCallback(
    async (host: string) => {
      if (!currentWorkspace || !host) return;

      // A workspace that never configured SSL proxying falls back to the
      // recommended exclusions (matching the settings section), so saving a
      // policy from the context menu must not silently drop those built-in
      // protections.
      let current = currentWorkspace.sslProxying;
      if (!current) {
        try {
          current = {
            includeEnabled: false,
            excludeEnabled: true,
            include: [],
            exclude: (await loadDefaultSslProxyingExclusions()).map((pattern) => ({
              pattern,
              enabled: true,
            })),
          };
        } catch (error) {
          logDevWarn("ui.sessions", "add_to_include_list_defaults_failed", {
            error: coerceAppError(error).message,
            host,
            workspaceId: currentWorkspace.id,
          });
          showSnackbar(t("sessionsPage.addToIncludeListSaveFailed", { host }));
          return;
        }
      }
      const plan = planAddHostToInclude(current, host);
      // A host on the blind list is relayed blind regardless of the proxying
      // policy, so adding it to Include would silently do nothing unless it is
      // removed here.
      const sslBlindHosts = (currentWorkspace.sslBlindHosts ?? []).filter(
        (candidate) => candidate.toLowerCase() !== host.toLowerCase(),
      );
      const blindListChanged = (currentWorkspace.sslBlindHosts ?? []).some(
        (candidate) => candidate.toLowerCase() === host.toLowerCase(),
      );

      if (plan.status === "excluded") {
        showSnackbar(t("sessionsPage.addToIncludeListExcluded", { host }));
        return;
      }
      if (plan.status === "included" && !blindListChanged) {
        showSnackbar(t("sessionsPage.addToIncludeListAlready", { host }));
        return;
      }

      try {
        await updateWorkspaceMutation.mutateAsync({
          workspaceId: currentWorkspace.id,
          sslBlindHosts,
          sslProxying: plan.settings,
        });
      } catch (error) {
        logDevWarn("ui.sessions", "add_to_include_list_save_failed", {
          error: coerceAppError(error).message,
          host,
          workspaceId: currentWorkspace.id,
        });
        showSnackbar(t("sessionsPage.addToIncludeListSaveFailed", { host }));
        return;
      }

      // The policy is captured when the proxy starts, so a running proxy has to
      // be restarted before the allowlist change takes effect. The save has
      // already succeeded, so a restart failure gets its own message.
      if (proxyStatus?.running) {
        try {
          await startProxyMutation.mutateAsync({
            enableHttp2: proxyStatus.http2Enabled ?? true,
            enableSsl: proxyStatus.sslEnabled,
            port: proxyStatus.port,
            workspaceId: currentWorkspace.id,
          });
        } catch (error) {
          logDevWarn("ui.sessions", "add_to_include_list_restart_failed", {
            error: coerceAppError(error).message,
            host,
            workspaceId: currentWorkspace.id,
          });
          showSnackbar(t("sessionsPage.addToIncludeListRestartFailed", { host }));
          return;
        }
      }

      showSnackbar(t("sessionsPage.addedToIncludeList", { host }));
    },
    [currentWorkspace, proxyStatus, showSnackbar, startProxyMutation, t, updateWorkspaceMutation],
  );

  const handleCreateThrottleRule = useCallback(
    (session: SessionSummary) => {
      navigate("/throttling", {
        state: {
          throttleSeed: {
            host: session.host,
            method: session.method,
            path: session.path,
            url: session.url,
          },
        },
      });
    },
    [navigate],
  );

  const handleSetCompareBase = useCallback(
    (session: SessionSummary) => {
      setCompareBaseSessionId(session.id);
      writeStorageValue(COMPARE_BASE_SESSION_ID_STORAGE_KEY, session.id);
      setImportSnackbarMessage(
        t("sessionsPage.compareBaseSet", {
          method: session.method,
          path: session.path,
        }),
      );
    },
    [setCompareBaseSessionId, setImportSnackbarMessage, t],
  );

  const handleCompareWith = useCallback(
    (session: SessionSummary) => {
      const left =
        compareBaseSessionId && compareBaseSessionId !== session.id
          ? compareBaseSessionId
          : selectedSession?.id && selectedSession.id !== session.id
            ? selectedSession.id
            : "";

      if (!left) {
        handleSetCompareBase(session);
        return;
      }

      navigate(`/compare?left=${encodeURIComponent(left)}&right=${encodeURIComponent(session.id)}`);
    },
    [compareBaseSessionId, handleSetCompareBase, navigate, selectedSession],
  );

  const handleAddContainer = useCallback(() => {
    addContainer();
  }, [addContainer]);

  const handleSelectContainer = useCallback(
    (containerId: string) => {
      selectContainer(containerId);
    },
    [selectContainer],
  );

  const handleCloseContainer = useCallback(
    (containerId: string) => {
      closeContainer(containerId);
    },
    [closeContainer],
  );

  // ── note: handleSelectedSessionChange / handleRequestTabChange /
  //          handleResponseTabChange / handleRequestCollapsedChange /
  //          handleDomainFilterChange / handleInspectorSplitRatioChange
  //          are now provided by useSessionSelection / useSessionExplorerLayout

  const handleClearActiveContainer = useCallback(() => {
    clearSessions(undefined, {
      onSuccess: () => {
        removeStorageValue(SELECTED_SESSION_ID_STORAGE_KEY);
        clearStoreSessions({
          inspectorSplitRatio: activeContainer?.inspectorSplitRatio ?? defaultInspectorSplitRatio,
          requestCollapsed:
            activeContainer?.requestCollapsed ??
            readStorageValue(REQUEST_COLLAPSED_STORAGE_KEY) === "true",
          requestTab: activeContainer?.requestTab ?? "headers",
          responseTab: activeContainer?.responseTab ?? "overview",
        });
        showSnackbar(t("sessionsPage.clearSessionsDone"));
      },
    });
  }, [
    clearSessions,
    clearStoreSessions,
    defaultInspectorSplitRatio,
    activeContainer,
    showSnackbar,
    t,
  ]);

  // Honor the persisted "don't ask again" opt-out from the clear dialog.
  const requestClearActiveContainer = useCallback(() => {
    if (skipClearSessionsConfirm) {
      handleClearActiveContainer();
      return;
    }
    setClearDontAskAgain(false);
    setClearConfirmOpen(true);
  }, [skipClearSessionsConfirm, handleClearActiveContainer]);

  const headerActions = useMemo(
    () => (
      <Stack
        direction="row"
        spacing={1.25}
        sx={{
          flexWrap: "wrap",
        }}
      >
        <TopBarActionButton
          onClick={() => setShowOnlyThrottled((value) => !value)}
          disabled={activeSessions.length === 0}
          icon={<SpeedRoundedIcon />}
          label={
            showOnlyThrottled
              ? t("sessionsPage.filterAllSessions")
              : t("sessionsPage.filterThrottled")
          }
        />
        <TopBarActionButton
          onClick={requestClearActiveContainer}
          disabled={(activeSessions.length === 0 && !hasEncryptedTunnels) || isClearingSessions}
          icon={<DeleteSweepRoundedIcon />}
          label={t("sessionsPage.containers.clearCurrent")}
        />
        <TopBarActionButton
          onClick={() => handleOpenExportDialog()}
          disabled={activeSessions.length === 0}
          icon={<DownloadRoundedIcon />}
          label={t("sessionsPage.export")}
        />
      </Stack>
    ),
    [
      activeSessions.length,
      hasEncryptedTunnels,
      handleOpenExportDialog,
      isClearingSessions,
      requestClearActiveContainer,
      setShowOnlyThrottled,
      showOnlyThrottled,
      t,
    ],
  );

  useLayoutEffect(() => {
    setHeaderActions(headerActions);

    return () => {
      setHeaderActions(null);
    };
  }, [headerActions, setHeaderActions]);

  // ── resize handlers and effect wrappers are provided by useSessionExplorerLayout

  useEffect(() => {
    const menuAction = readSessionsMenuAction(location.state);

    if (!menuAction || menuAction.requestedAt <= lastHandledMenuActionRef.current) {
      return;
    }

    lastHandledMenuActionRef.current = menuAction.requestedAt;

    if (menuAction.kind === "import-har") {
      handleImportHarPickerOpen();
      return;
    }

    handleOpenExportDialog();
  }, [handleImportHarPickerOpen, handleOpenExportDialog, location.key, location.state]);

  useEffect(() => {
    const hostFilterAction = readSessionsHostFilterAction(location.state);

    if (
      !hostFilterAction ||
      hostFilterAction.requestedAt <= lastHandledHostFilterActionRef.current
    ) {
      return;
    }

    lastHandledHostFilterActionRef.current = hostFilterAction.requestedAt;

    updateContainer((container) => ({
      ...container,
      searchValue: hostFilterAction.host,
      expandedHosts: container.expandedHosts.includes(hostFilterAction.host)
        ? container.expandedHosts
        : [...container.expandedHosts, hostFilterAction.host],
    }));
  }, [location.key, location.state, updateContainer]);

  useEffect(() => {
    const action = location.state?.sessionSelect;
    if (!action || typeof action !== "object") return;
    if (action.requestedAt <= lastHandledSessionSelectRef.current) return;
    lastHandledSessionSelectRef.current = action.requestedAt;

    const sessionId = action.sessionId;
    if (typeof sessionId !== "string" || !sessionId) return;

    const current = useSessionContainerStore.getState();
    const container = current.containers.find((c) => c.id === current.activeContainerId);
    if (container?.sessionIds.includes(sessionId)) {
      const summary = current.sessionSummaryById[sessionId];
      const host = summary?.host;
      const pathKeys: string[] = [];
      if (host) {
        pathKeys.push(host);
        if (summary.path) {
          const segments = summary.path.replace(/^\//, "").split("/").filter(Boolean);
          for (let i = 1; i < segments.length; i++) {
            pathKeys.push(`${host}::${segments.slice(0, i).join("/")}`);
          }
        }
      }
      updateContainer((c) => {
        const existing = new Set(c.expandedHosts);
        const merged = [...c.expandedHosts];
        for (const key of pathKeys) {
          if (!existing.has(key)) {
            merged.push(key);
          }
        }
        return { ...c, selectedSessionId: sessionId, expandedHosts: merged };
      });
      writeStorageValue(SELECTED_SESSION_ID_STORAGE_KEY, sessionId);
    }
  }, [location.key, location.state, updateContainer]);

  return (
    <Stack spacing={0.375} sx={{ height: "100%", minHeight: 0 }}>
      <SetupChecklistCard />
      <SessionsWorkspacePanel
        activeContainerId={activeContainerId}
        containerTabs={containers.map((container) => ({
          id: container.id,
          labelNumber: container.labelNumber,
        }))}
        detailErrorMessage={
          sessionDetailError && !(isStaleSessionDetailError && selectedRawSession?.statusCode === 0)
            ? getOperationErrorMessage(sessionDetailError, t("sessionsPage.detailLoadError"))
            : undefined
        }
        encryptedGroups={encryptedGroups}
        errorMessage={sessionsError ? sessionsErrorMessage : undefined}
        expandedHosts={activeContainer?.expandedHosts ?? []}
        explorerWidth={explorerWidth}
        focusedHosts={focusedHosts}
        groups={hostGroups}
        ignoredHosts={ignoredHosts}
        inspectorSplitRatio={activeContainer?.inspectorSplitRatio ?? defaultInspectorSplitRatio}
        isDetailLoading={isSessionDetailLoading}
        isLoading={isLoading || areSessionsLoading}
        multiSelectedSessionIds={multiSelectedSessionIds}
        onAddContainer={handleAddContainer}
        onCloseContainer={handleCloseContainer}
        onClearMultiSelection={clearMultiSelection}
        onContextMenuFolder={handleContextMenuFolder}
        onContextMenuHost={handleHostContextMenu}
        onContextMenuEncryptedTunnel={handleEncryptedContextMenu}
        onContextMenuSession={handleContextMenu}
        onCopyCurl={
          selectedSession
            ? () => {
                void handleCopyCurl(selectedSession);
              }
            : undefined
        }
        onCopyUrl={
          selectedSession
            ? () => {
                handleCopyUrl(selectedSession);
              }
            : undefined
        }
        onDeleteSelected={handleRequestDeleteSelected}
        onDisableThrottledOnly={() => setShowOnlyThrottled(false)}
        onExportSelected={handleExportSelected}
        onInspectorResizeStart={startInspectorResize}
        onRepeat={selectedSession ? handleRepeat : undefined}
        onRequestCollapsedChange={handleRequestCollapsedChange}
        onRequestTabChange={handleRequestTabChange}
        onResizeStart={startExplorerResize}
        onResponseTabChange={handleResponseTabChange}
        onSaveSelectedResponses={handleSaveSelectedResponses}
        onSearchValueChange={handleSearchValueChange}
        onSelectContainer={handleSelectContainer}
        onSelectSession={handleSelectedSessionChange}
        onSelectEncryptedTunnel={handleSelectEncryptedTunnel}
        onStopIgnoringHost={handleStopIgnoringDomain}
        onToggleHost={toggleHost}
        onUnfocusHost={handleUnfocusDomain}
        requestCollapsed={activeContainer?.requestCollapsed ?? false}
        requestTab={activeContainer?.requestTab ?? "headers"}
        responseTab={activeContainer?.responseTab ?? "overview"}
        searchValue={activeContainer?.searchValue ?? ""}
        sessionSelectionNonce={sessionSelectionNonce}
        runtimeErrorMessage={error ? t("sessionsPage.runtimeError") : undefined}
        selectedSession={selectedSession}
        selectedEncryptedTunnelGroup={selectedEncryptedTunnelGroup}
        selectedEncryptedTunnelKey={selectedEncryptedTunnelKey}
        selectedSessionDetail={selectedSessionDetail}
        selectedSessionId={selectedSessionIdValue}
        showOnlyThrottled={showOnlyThrottled}
        visibleSessionOrder={visibleSessionOrder}
        workspaceRef={workspaceRef}
      />

      <SessionExportDialog
        allSessions={displayActiveSessions}
        filteredSessions={visibleSessions}
        {...(exportDialogHostScope ? { hostScope: exportDialogHostScope } : {})}
        {...(exportDialogInitialScope ? { initialScope: exportDialogInitialScope } : {})}
        onClose={() => {
          setExportDialogOpen(false);
          setExportDialogInitialScope(undefined);
          setExportDialogHostScope(null);
        }}
        open={exportDialogOpen}
        selectedSession={selectedSession}
        selectedSessionDetail={selectedSessionDetail}
      />

      <SessionContextMenu
        anchorPosition={contextMenuAnchor}
        isHostFocused={contextMenuSession ? focusedHosts.has(contextMenuSession.host) : false}
        isHostIgnored={contextMenuSession ? ignoredHosts.has(contextMenuSession.host) : false}
        onClose={handleContextMenuClose}
        onClearOthers={handleClearOthers}
        onCompose={handleCompose}
        onCompareWith={handleCompareWith}
        onCopyCurl={handleCopyCurl}
        onCopyRequest={handleCopyRequest}
        onCopyResponse={handleCopyResponse}
        onCopyUrl={handleCopyUrl}
        onCreateMapLocal={handleCreateMapLocal}
        onCreateRewrite={handleCreateRewrite}
        onCreateThrottleRule={handleCreateThrottleRule}
        onExportSession={handleExportSession}
        onFocusHost={handleFocusHost}
        onGoToBreakpoints={handleGoToBreakpoints}
        onGoToRules={handleGoToRules}
        onIgnoreHost={handleIgnoreHost}
        onRepeat={handleRepeatSession}
        onSaveResponse={handleSaveResponseFromMenu}
        onSaveToCollection={handleSaveToCollection}
        onSetCompareBase={handleSetCompareBase}
        onStopIgnoringHost={handleStopIgnoringHost}
        onUnfocusHost={handleUnfocusHost}
        session={contextMenuSession}
      />

      <SaveToCollectionDialog
        open={saveToCollectionSession !== null}
        sessionName={
          saveToCollectionSession
            ? `${saveToCollectionSession.method} ${saveToCollectionSession.host}${saveToCollectionSession.path}`
            : ""
        }
        onCancel={handleSaveToCollectionCancel}
        onConfirm={handleSaveToCollectionConfirm}
      />

      <SessionFolderContextMenu
        anchorPosition={folderContextMenuAnchor}
        onClose={handleFolderContextMenuClose}
        onSaveFiles={() => {
          if (folderContextTarget) {
            handleRequestSaveFiles(folderContextTarget);
          }
        }}
        target={
          folderContextTarget
            ? {
                label: folderContextTarget.label,
                sessionCount: folderContextTarget.sessions.length,
              }
            : null
        }
      />

      <SaveResponseFilesDialog
        onClose={() => setSaveFilesTarget(null)}
        onCompleted={handleSaveFilesCompleted}
        open={saveFilesTarget !== null}
        target={saveFilesTarget}
      />

      <DomainContextMenu
        anchorPosition={domainContextMenuAnchor}
        host={contextMenuHost}
        hostUrl={contextMenuHostUrl}
        isHostFocused={contextMenuHost ? focusedHosts.has(contextMenuHost) : false}
        isHostIgnored={contextMenuHost ? ignoredHosts.has(contextMenuHost) : false}
        isHostSslDecryptDisabled={
          contextMenuHost
            ? (currentWorkspace?.sslBlindHosts ?? []).includes(contextMenuHost)
            : false
        }
        onClose={handleHostContextMenuClose}
        onAddToIncludeList={handleAddToIncludeList}
        onCopyHostUrl={handleCopyHostUrl}
        onExportHost={handleExportHost}
        onFocusHost={handleFocusDomain}
        onIgnoreHost={handleIgnoreDomain}
        onSaveHostFiles={handleSaveHostFiles}
        onStopIgnoringHost={handleStopIgnoringDomain}
        onToggleSslDecrypt={handleToggleSslDecrypt}
        onUnfocusHost={handleUnfocusDomain}
      />

      <EncryptedTunnelContextMenu
        anchorPosition={encryptedContextMenu?.anchor}
        host={encryptedContextMenu?.group.host ?? null}
        isHostIgnored={
          encryptedContextMenu ? normalizedIgnoredHosts.has(encryptedContextMenu.group.host) : false
        }
        onAddToIncludeList={(host) => {
          void handleAddToIncludeList(host);
        }}
        onClose={handleEncryptedContextMenuClose}
        onCopyHost={handleCopyEncryptedHost}
        onIgnoreHost={handleIgnoreDomain}
        onStopIgnoringHost={(host) => {
          const normalized = host.toLowerCase();
          setIgnoredHosts((currentHosts) => {
            if (!Array.from(currentHosts).some((value) => value.toLowerCase() === normalized)) {
              return currentHosts;
            }
            return new Set(
              Array.from(currentHosts).filter((value) => value.toLowerCase() !== normalized),
            );
          });
        }}
      />

      <Snackbar
        anchorOrigin={{ horizontal: "center", vertical: "bottom" }}
        autoHideDuration={2000}
        onClose={handleSnackbarClose}
        open={snackbarMessage !== null}
        message={snackbarMessage}
      />

      <Snackbar
        anchorOrigin={{ horizontal: "center", vertical: "bottom" }}
        autoHideDuration={2400}
        onClose={() => setImportSnackbarMessage(null)}
        open={importSnackbarMessage !== null}
        message={importSnackbarMessage}
      />

      <ConfirmDialog
        open={clearConfirmOpen}
        title={t("sessionsPage.clearSessionsTitle")}
        message={t("sessionsPage.clearSessionsConfirm")}
        confirmLabel={t("common.actions.clearSessions")}
        dontAskAgainLabel={t("sessionsPage.clearSessionsDontAskAgain")}
        dontAskAgainChecked={clearDontAskAgain}
        onDontAskAgainChange={setClearDontAskAgain}
        onConfirm={() => {
          if (clearDontAskAgain) {
            setSkipClearSessionsConfirm(true);
          }
          setClearConfirmOpen(false);
          handleClearActiveContainer();
        }}
        onCancel={() => setClearConfirmOpen(false)}
        isConfirming={isClearingSessions}
      />

      <ConfirmDialog
        open={batchDeleteConfirmOpen}
        title={t("sessionsPage.batchDeleteTitle")}
        message={t("sessionsPage.batchDeleteConfirm", { count: selectedMultiSessions.length })}
        confirmLabel={t("sessionsPage.batchDelete")}
        onConfirm={handleConfirmDeleteSelected}
        onCancel={() => setBatchDeleteConfirmOpen(false)}
      />
    </Stack>
  );
}

function areStringArraysEqual(left: string[], right: string[]) {
  if (left.length !== right.length) {
    return false;
  }

  return left.every((value, index) => value === right[index]);
}

function getOperationErrorMessage(error: unknown, fallbackMessage: string): string {
  if (!error) {
    return fallbackMessage;
  }

  if (isAppError(error)) {
    return error.message;
  }

  if (error instanceof Error) {
    return error.message;
  }

  const coercedError = coerceAppError(error);

  return coercedError.message || fallbackMessage;
}
