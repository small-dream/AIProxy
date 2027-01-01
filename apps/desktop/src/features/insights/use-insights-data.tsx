import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
} from "react";
import { useNavigate } from "react-router-dom";

import type { InsightsResult } from "@aiproxy/shared-types";

import {
  computeInsightsFromSummaries,
  EMPTY_INSIGHTS_RESULT,
  normalizeHostValue,
  type InsightsComputationFilters,
} from "@/features/insights/compute-insights.helpers";
import type { HostContextMenuState } from "@/features/insights/components/HostContextMenu";
import { useInsightsFilterStore } from "@/features/insights/insights-filter.store";
import { useSessionContainerStore } from "@/features/sessions/session-container.store";
import { useThrottledValue } from "@/hooks/use-throttled-value";
import { useI18n } from "@/i18n";
import { copyText } from "@/lib/clipboard";

export function useInsightsData() {
  const { t } = useI18n();
  const navigate = useNavigate();

  // --- Store state ---

  const activeSessionIds = useSessionContainerStore((s) => s.activeSessionIds);
  const activeSessionSummaries = useSessionContainerStore((s) => s.activeSessionSummaries);
  const domainFilter = useInsightsFilterStore((s) => s.domainFilter);
  const setDomainFilter = useInsightsFilterStore((s) => s.setDomainFilter);
  const excludedHosts = useInsightsFilterStore((s) => s.excludedHosts);
  const setExcludedHosts = useInsightsFilterStore((s) => s.setExcludedHosts);
  const hostExact = useInsightsFilterStore((s) => s.hostExact);
  const setHostExact = useInsightsFilterStore((s) => s.setHostExact);
  const resetFilters = useInsightsFilterStore((s) => s.resetFilters);

  // --- Local state ---

  const [debouncedDomain, setDebouncedDomain] = useState("");
  const [hostContextMenu, setHostContextMenu] = useState<HostContextMenuState | null>(null);
  const [snackbarMessage, setSnackbarMessage] = useState<string | null>(null);
  const debounceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // --- Callbacks ---

  const handleDomainChange = useCallback(
    (value: string) => {
      setDomainFilter(value);
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
      }
      debounceTimerRef.current = setTimeout(() => {
        setDebouncedDomain(value);
      }, 300);
    },
    [setDomainFilter],
  );

  const applyImmediateDomainFilter = useCallback(
    (value: string) => {
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }

      setDomainFilter(value);
      setDebouncedDomain(value);
    },
    [setDomainFilter],
  );

  const handleFilterHost = useCallback(
    (host: string) => {
      const trimmedHost = host.trim();

      if (!trimmedHost) {
        return;
      }

      setHostExact(trimmedHost);
      setExcludedHosts(
        excludedHosts.filter(
          (currentHost) => normalizeHostValue(currentHost) !== normalizeHostValue(trimmedHost),
        ),
      );
    },
    [setHostExact, setExcludedHosts, excludedHosts],
  );

  const handleFilterSelectedHostText = useCallback(
    (value: string) => {
      applyImmediateDomainFilter(value.trim());
      setHostExact(null);
    },
    [applyImmediateDomainFilter, setHostExact],
  );

  const handleExcludeHost = useCallback(
    (host: string) => {
      const trimmedHost = host.trim();

      if (!trimmedHost) {
        return;
      }

      setHostExact(
        normalizeHostValue(hostExact ?? "") === normalizeHostValue(trimmedHost) ? null : hostExact,
      );
      setExcludedHosts(
        excludedHosts.some(
          (currentHost) => normalizeHostValue(currentHost) === normalizeHostValue(trimmedHost),
        )
          ? excludedHosts
          : [...excludedHosts, trimmedHost],
      );
    },
    [setHostExact, setExcludedHosts, hostExact, excludedHosts],
  );

  const handleCopyHost = useCallback(
    async (host: string) => {
      // P2 4.3-9: await the shared clipboard helper and only announce success
      // when the write actually landed; missing APIs/rejections surface as a
      // failure message instead of a false success.
      await copyText(host, {
        successMessage: t("contextMenu.copiedToClipboard"),
        failureMessage: t("contextMenu.copyFailed"),
        notify: (message) => setSnackbarMessage(message),
      });
    },
    [t],
  );

  const handleOpenSessionsForHost = useCallback(
    (host: string) => {
      navigate("/", {
        state: {
          sessionHostFilter: {
            host,
            requestedAt: Date.now(),
          },
        },
      });
    },
    [navigate],
  );

  const handleHostContextMenu = useCallback((host: string, event: ReactMouseEvent) => {
    event.preventDefault();

    const selectedText = window.getSelection()?.toString().trim();
    const selectedHostText =
      selectedText && normalizeHostValue(host).includes(normalizeHostValue(selectedText))
        ? selectedText
        : undefined;
    setHostContextMenu({
      anchorPosition: { left: event.clientX - 2, top: event.clientY - 4 },
      host,
      ...(selectedHostText ? { selectedText: selectedHostText } : {}),
    });
  }, []);

  const handleHostContextMenuClose = useCallback(() => {
    setHostContextMenu(null);
  }, []);

  useEffect(() => {
    return () => {
      if (debounceTimerRef.current) {
        clearTimeout(debounceTimerRef.current);
      }
    };
  }, []);

  // --- Computed ---

  const insightsFilters = useMemo<InsightsComputationFilters>(
    () => ({
      excludedHosts,
      hostExact,
      hostKeyword: debouncedDomain,
    }),
    [debouncedDomain, excludedHosts, hostExact],
  );

  // Throttle the already-batched session summaries before recomputation so a
  // sustained burst of traffic cannot push the O(n) aggregation onto the main
  // thread faster than ~150ms per pass.
  const throttledSummaries = useThrottledValue(activeSessionSummaries, 150);
  const hasActiveSessions = activeSessionIds.length > 0;

  // Desktop Insights aggregate the sessions currently visible in the desktop.
  // This is the single authority for the page: it covers frontend-only HAR
  // imports and failed/uncommitted terminal-write summaries, which a delayed
  // query against persisted SQLite rows cannot prove it matches. Do not
  // reintroduce a persisted-backend result without an explicit consistency
  // proof for the exact visible summaries.
  const computedData = useMemo(
    () => computeInsightsFromSummaries(throttledSummaries, insightsFilters),
    [throttledSummaries, insightsFilters],
  );
  const data: InsightsResult = hasActiveSessions ? computedData : EMPTY_INSIGHTS_RESULT;
  const showLoading = false;
  const hasActiveFilters = Boolean(debouncedDomain.trim() || hostExact || excludedHosts.length > 0);
  const filteredOutAllData = hasActiveFilters && data.totalRequests === 0;

  return {
    // Data
    data,
    showLoading,
    hasActiveFilters,
    filteredOutAllData,

    // Filter state
    domainFilter,
    debouncedDomain,
    hostExact,
    excludedHosts,

    // Context menu
    hostContextMenu,

    // Snackbar
    snackbarMessage,

    // Callbacks
    handleDomainChange,
    applyImmediateDomainFilter,
    handleFilterHost,
    handleFilterSelectedHostText,
    handleExcludeHost,
    handleCopyHost,
    handleOpenSessionsForHost,
    handleHostContextMenu,
    handleHostContextMenuClose,
    setSnackbarMessage,
    setHostExact,
    setExcludedHosts,
    resetFilters,

    // i18n
    t,
  };
}
