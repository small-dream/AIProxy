import { useCallback, useState } from "react";
import type { SessionSummary } from "@aiproxy/shared-types";
import type { SessionDetail } from "@aiproxy/shared-types";
import { type QueryClient } from "@tanstack/react-query";

import { useI18n } from "@/i18n";
import { pickAndReadHarFile } from "@/services/commands";
import { upsertImportedSessions } from "@/features/sessions/imported-sessions.store";
import {
  invalidateSessionsDerivedCaches,
  SESSIONS_QUERY_KEY,
  upsertSessionSummary,
} from "@/features/sessions/session-cache.helpers";
import { useSessionContainerStore } from "@/features/sessions/session-container.store";
import {
  buildHarExportFilename,
  exportHarSessions,
} from "@/features/sessions/session-export.helpers";
import { HarImportError, parseHarArchive } from "@/features/sessions/session-import.helpers";
import {
  type SessionExportDialogScope,
  type SessionExportHostScope,
} from "@/features/sessions/components/SessionExportDialog";
import { SESSION_DETAIL_QUERY_KEY } from "@/features/sessions/use-session-detail";

export interface SessionImportExportState {
  exportDialogOpen: boolean;
  exportDialogInitialScope: SessionExportDialogScope | undefined;
  exportDialogHostScope: SessionExportHostScope | null;
  importSnackbarMessage: string | null;
  handleExportSession: (session: SessionSummary) => void;
  handleExportSessions: (sessions: SessionSummary[]) => void;
  handleExportHost: (host: string) => void;
  handleImportSessions: (details: SessionDetail[]) => void;
  handleImportHarPickerOpen: () => Promise<void>;
  handleOpenExportDialog: (scope?: SessionExportDialogScope) => void;
  setExportDialogOpen: (open: boolean) => void;
  setExportDialogInitialScope: (scope: SessionExportDialogScope | undefined) => void;
  setExportDialogHostScope: (scope: SessionExportHostScope | null) => void;
  setImportSnackbarMessage: (message: string | null) => void;
}

export interface UseSessionImportExportParams {
  queryClient: QueryClient;
  visibleSessions: SessionSummary[];
  /** Called after importing to update the store and container. */
  onImportComplete: (details: SessionDetail[]) => void;
}

export function useSessionImportExport({
  queryClient,
  visibleSessions,
  onImportComplete,
}: UseSessionImportExportParams): SessionImportExportState {
  const { t } = useI18n();

  const [exportDialogOpen, setExportDialogOpen] = useState(false);
  const [exportDialogInitialScope, setExportDialogInitialScope] =
    useState<SessionExportDialogScope>();
  const [exportDialogHostScope, setExportDialogHostScope] = useState<SessionExportHostScope | null>(
    null,
  );
  const [importSnackbarMessage, setImportSnackbarMessage] = useState<string | null>(null);

  const handleExportSession = useCallback(
    (session: SessionSummary) => {
      // P1-6: export goes through the bounded HAR pipeline (batched detail
      // hydration without raw/base64 duplication and without populating the
      // Query cache) instead of retaining the whole archive in QueryClient.
      void exportHarSessions([session], {
        fileName: buildHarExportFilename("request", session.host),
        ...withCachedInitialDetails(queryClient, [session]),
      }).catch((error) => {
        setImportSnackbarMessage(
          error instanceof Error ? error.message : t("common.errors.unexpected"),
        );
      });
    },
    [queryClient, t],
  );

  const handleExportSessions = useCallback(
    (sessions: SessionSummary[]) => {
      void exportHarSessions(sessions, {
        fileName: buildHarExportFilename("sessions"),
        ...withCachedInitialDetails(queryClient, sessions),
      }).catch((error) => {
        setImportSnackbarMessage(
          error instanceof Error ? error.message : t("common.errors.unexpected"),
        );
      });
    },
    [queryClient, t],
  );

  const handleOpenExportDialog = useCallback((scope?: SessionExportDialogScope) => {
    setExportDialogHostScope(null);
    setExportDialogInitialScope(scope);
    setExportDialogOpen(true);
  }, []);

  const handleExportHost = useCallback(
    (host: string) => {
      const hostSessions = visibleSessions.filter((s) => s.host === host);
      void exportHarSessions(hostSessions, {
        fileName: buildHarExportFilename("host", host),
        ...withCachedInitialDetails(queryClient, hostSessions),
      }).catch((error) => {
        setImportSnackbarMessage(
          error instanceof Error ? error.message : t("common.errors.unexpected"),
        );
      });
    },
    [queryClient, t, visibleSessions],
  );

  const handleImportSessions = useCallback(
    (details: SessionDetail[]) => {
      if (details.length === 0) return;

      // An import changes the active session set: reject pre-import list
      // snapshots, cancel any in-flight list request and clear cached insights
      // before writing the new sessions into the caches.
      invalidateSessionsDerivedCaches(queryClient);

      const evictedIds = upsertImportedSessions(details);
      const evicted = new Set(evictedIds);
      // Sessions evicted by the memory cap must not stay in the list, the
      // container store, or the query cache: their detail is gone, so opening
      // or exporting them fails (P2-26). Only retained details are surfaced.
      const retained = details.filter((detail) => !evicted.has(detail.id));

      if (evictedIds.length > 0) {
        // Drop evicted summaries from the container store too. The store
        // adjusts any selection that pointed at an evicted session, so no
        // ghost row without a detail remains in the visible tree.
        useSessionContainerStore.getState().removeSummaries(evictedIds);
      }

      queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, (current = []) => {
        let next = current;
        for (const detail of retained) {
          next = upsertSessionSummary(next, detail.summary);
        }
        if (evicted.size > 0) {
          next = next.filter((summary) => !evicted.has(summary.id));
        }
        return next;
      });

      for (const id of evictedIds) {
        queryClient.removeQueries({ queryKey: ["session-detail", id] });
      }
      for (const detail of retained) {
        queryClient.setQueryData(["session-detail", detail.id], detail);
      }

      onImportComplete(retained);

      setImportSnackbarMessage(t("sessionsImport.messages.importedHar", { count: details.length }));
    },
    [queryClient, t, onImportComplete],
  );

  const handleImportHarPickerOpen = useCallback(async () => {
    try {
      // H3: the backend owns the OS file dialog and the read, returning the
      // picked file's contents. The renderer never supplies a path, closing
      // the arbitrary-file-read primitive of the old read_har_file(path).
      const result = await pickAndReadHarFile(t("sessionsImport.title"));
      if (!result) return; // user cancelled the dialog

      const details = parseHarArchive(result.contents);
      handleImportSessions(details);
    } catch (error) {
      // M-9: parse failures carry a structured kind — render them through
      // the bilingual message catalog instead of the parser's internal
      // English text so the zh-CN UI shows Chinese messages.
      if (error instanceof HarImportError) {
        const index = error.entryIndex !== undefined ? String(error.entryIndex + 1) : undefined;
        switch (error.kind) {
          case "invalidJson":
            setImportSnackbarMessage(t("sessionsImport.messages.invalidJson"));
            break;
          case "invalidHar":
            setImportSnackbarMessage(t("sessionsImport.messages.invalidHar"));
            break;
          case "noEntries":
            setImportSnackbarMessage(t("sessionsImport.messages.noEntries"));
            break;
          case "invalidEntry":
            setImportSnackbarMessage(
              t("sessionsImport.messages.invalidEntry", { index: index ?? "1" }),
            );
            break;
          case "invalidUrl":
            setImportSnackbarMessage(
              t("sessionsImport.messages.invalidUrl", { index: index ?? "1" }),
            );
            break;
          case "bodyTooLarge":
            setImportSnackbarMessage(
              t("sessionsImport.messages.bodyTooLarge", { index: index ?? "1" }),
            );
            break;
        }
        return;
      }
      setImportSnackbarMessage(
        error instanceof Error ? error.message : t("common.errors.unexpected"),
      );
    }
  }, [handleImportSessions, t]);

  return {
    exportDialogOpen,
    exportDialogInitialScope,
    exportDialogHostScope,
    importSnackbarMessage,
    handleExportSession,
    handleExportSessions,
    handleExportHost,
    handleImportSessions,
    handleImportHarPickerOpen,
    handleOpenExportDialog,
    setExportDialogOpen,
    setExportDialogInitialScope,
    setExportDialogHostScope,
    setImportSnackbarMessage,
  };
}

/**
 * Details already held in the query cache (for example the selected frame or
 * a pending composed frame with no backend row) are passed to the exporter as
 * one-shot seeds. The exporter reads them without writing hydrated bodies
 * back, so suspended/partial cached entries keep working instead of failing
 * with SESSION_NOT_FOUND.
 */
function withCachedInitialDetails(
  queryClient: QueryClient,
  sessions: SessionSummary[],
): { initialDetails?: SessionDetail[] } {
  const initialDetails = sessions.flatMap((session) => {
    const detail = queryClient.getQueryData<SessionDetail>([SESSION_DETAIL_QUERY_KEY, session.id]);
    return detail && detail.id === session.id && detail.summary ? [detail] : [];
  });
  return initialDetails.length > 0 ? { initialDetails } : {};
}
