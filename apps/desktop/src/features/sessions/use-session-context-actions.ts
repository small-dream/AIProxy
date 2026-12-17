import type {
  ComposedRequestInput,
  HeaderEntry,
  SessionDetail,
  SessionSummary,
} from "@aiproxy/shared-types";
import { coerceAppError, DEFAULT_WORKSPACE_ID } from "@aiproxy/shared-types";
import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useState } from "react";
import type { Dispatch, MouseEvent as ReactMouseEvent, SetStateAction } from "react";

import { useI18n } from "@/i18n";
import { copyText } from "@/lib/clipboard";
import { downloadTextFile } from "@/lib/download";
import { useProxyStatus } from "@/features/proxy-status/use-proxy-status";
import { saveSessionToCollection, sendComposedRequest } from "@/services/commands";
import { logDevWarn } from "@/services/logger/dev-logger";

/**
 * Outcome of the single-session "Save Response" action. `binaryBody` and
 * `missingBody` never write a file; callers surface the reason and route the
 * user to the binary-capable flows.
 */
export type SaveResponseOutcome = "saved" | "binaryBody" | "missingBody";

import { getRawMessageText } from "@/features/sessions/components/session-inspector.helpers";
import type { SaveResponseFilesTarget } from "@/features/sessions/components/SaveResponseFilesDialog";
import { stripStaleBinaryReplayHeaders, stripStaleDecodedBodyHeaders } from "@/lib/request-headers";
import type { BodyType, RawLanguage } from "@/features/compose/types";
import { buildComposeLoadInput } from "@/features/sessions/session-compose.helpers";
import {
  buildPendingComposedSessionDetail,
  removeSessionSummary,
  replaceSessionSummary,
  upsertSessionSummary,
} from "@/features/sessions/session-cache.helpers";
import { ensureSessionDetailContent } from "@/features/sessions/session-detail-content";
import { buildCurlCommand, getBodyText } from "@/features/sessions/session-export.helpers";
import { guessExtension } from "@/features/sessions/session-ui.helpers";
import { SESSION_DETAIL_QUERY_KEY } from "@/features/sessions/use-session-detail";
import {
  beginSessionRepeat,
  finishSessionRepeat,
  registerSessionRepeatPendingAlias,
} from "@/features/sessions/use-session-repeat";
import { SESSIONS_QUERY_KEY } from "@/features/sessions/use-sessions";

type LoadFromSessionInput = {
  bodyType?: BodyType;
  body?: string;
  formDataEntries?: HeaderEntry[];
  headers: HeaderEntry[];
  method: string;
  rawLanguage?: RawLanguage;
  url: string;
  urlEncodedEntries?: HeaderEntry[];
};

type UseSessionContextActionsParams = {
  loadFromSession: (input: LoadFromSessionInput) => void;
  navigate: (path: string) => void;
  setFocusedHosts: Dispatch<SetStateAction<Set<string>>>;
  setIgnoredHosts: Dispatch<SetStateAction<Set<string>>>;
};

type RepeatSessionCallbacks = {
  onFailure?: (pendingSessionId: string) => void;
  onPending?: (summary: SessionSummary) => void;
  onSuccess?: (pendingSessionId: string, summary: SessionSummary) => void;
};

function buildRepeatRequestInput(
  session: SessionSummary,
  detail: SessionDetail,
  workspaceId: string,
): ComposedRequestInput {
  const headers = detail.requestHeaders.map((header) => ({
    name: header.name,
    value: header.value,
  }));
  const requestBody = detail.requestBody;

  if (!requestBody) {
    return { workspaceId, method: session.method, url: session.url, headers };
  }

  if (requestBody.inlineText) {
    return {
      workspaceId,
      method: session.method,
      url: session.url,
      // The captured text is decoded: never replay the original Content-Encoding
      // or body checksum headers as if they described these plain bytes.
      headers: stripStaleDecodedBodyHeaders(headers),
      body: requestBody.inlineText,
    };
  }

  if (requestBody.base64Text !== undefined) {
    return {
      workspaceId,
      method: session.method,
      url: session.url,
      // P1-7: the decoded raw bytes must not inherit the captured
      // Content-Encoding/checksum headers, and the sender recomputes transport
      // framing from the actual bytes. Content-Type (e.g. the multipart
      // boundary) and other headers are preserved verbatim.
      headers: stripStaleBinaryReplayHeaders(headers),
      bodyBase64: requestBody.base64Text,
    };
  }

  throw new Error("Captured request body is not available as text or base64");
}

export function useSessionContextActions({
  loadFromSession,
  navigate,
  setFocusedHosts,
  setIgnoredHosts,
}: UseSessionContextActionsParams) {
  const { t } = useI18n();
  const queryClient = useQueryClient();
  const { data: proxyStatus } = useProxyStatus();
  // Repeat must target the currently active workspace, not the hardcoded
  // "default" — otherwise a repeated request lands in the wrong workspace
  // when the user runs the proxy under another one.
  const activeWorkspaceId = proxyStatus?.activeWorkspaceId ?? DEFAULT_WORKSPACE_ID;
  const [contextMenuAnchor, setContextMenuAnchor] = useState<{ left: number; top: number }>();
  const [contextMenuSession, setContextMenuSession] = useState<SessionSummary | null>(null);
  const [domainContextMenuAnchor, setDomainContextMenuAnchor] = useState<{
    left: number;
    top: number;
  }>();
  const [contextMenuHost, setContextMenuHost] = useState<string | null>(null);
  const [folderContextMenuAnchor, setFolderContextMenuAnchor] = useState<{
    left: number;
    top: number;
  }>();
  const [folderContextTarget, setFolderContextTarget] = useState<SaveResponseFilesTarget | null>(
    null,
  );
  const [snackbarMessage, setSnackbarMessage] = useState<string | null>(null);

  // Save-to-collection dialog state
  const [saveToCollectionSession, setSaveToCollectionSession] = useState<SessionSummary | null>(
    null,
  );

  // Only one of the three tree context menus may be open at a time, so each
  // opener clears the other two.
  const handleContextMenu = useCallback((session: SessionSummary, event: ReactMouseEvent) => {
    event.preventDefault();
    setDomainContextMenuAnchor(undefined);
    setContextMenuHost(null);
    setFolderContextMenuAnchor(undefined);
    setFolderContextTarget(null);
    setContextMenuAnchor({ left: event.clientX - 2, top: event.clientY - 4 });
    setContextMenuSession(session);
  }, []);

  const handleContextMenuClose = useCallback(() => {
    setContextMenuAnchor(undefined);
    setContextMenuSession(null);
  }, []);

  const handleHostContextMenu = useCallback((host: string, event: ReactMouseEvent) => {
    event.preventDefault();
    setContextMenuAnchor(undefined);
    setContextMenuSession(null);
    setFolderContextMenuAnchor(undefined);
    setFolderContextTarget(null);
    setDomainContextMenuAnchor({ left: event.clientX - 2, top: event.clientY - 4 });
    setContextMenuHost(host);
  }, []);

  const handleHostContextMenuClose = useCallback(() => {
    setDomainContextMenuAnchor(undefined);
    setContextMenuHost(null);
  }, []);

  const handleFolderContextMenu = useCallback(
    (target: SaveResponseFilesTarget, event: ReactMouseEvent) => {
      event.preventDefault();
      setContextMenuAnchor(undefined);
      setContextMenuSession(null);
      setDomainContextMenuAnchor(undefined);
      setContextMenuHost(null);
      setFolderContextMenuAnchor({ left: event.clientX - 2, top: event.clientY - 4 });
      setFolderContextTarget(target);
    },
    [],
  );

  const handleFolderContextMenuClose = useCallback(() => {
    setFolderContextMenuAnchor(undefined);
    setFolderContextTarget(null);
  }, []);

  const handleSnackbarClose = useCallback(() => {
    setSnackbarMessage(null);
  }, []);

  const showSnackbar = useCallback((message: string) => {
    setSnackbarMessage(message);
  }, []);

  const copyToClipboard = useCallback(
    async (text: string, message: string) => {
      if (!text) {
        return;
      }

      // P2 4.3-9: clipboard writes reject when the document loses focus or the
      // permission is denied, and a missing Clipboard API used to resolve as a
      // false success. The shared helper logs failures and reports success only
      // after `writeText` resolves.
      await copyText(text, {
        successMessage: message,
        failureMessage: t("contextMenu.copyFailed"),
        notify: (feedbackMessage) => showSnackbar(feedbackMessage),
      });
    },
    [showSnackbar, t],
  );

  const handleCopyUrl = useCallback(
    (session: SessionSummary) => {
      void copyToClipboard(session.url, t("contextMenu.copiedToClipboard"));
    },
    [copyToClipboard, t],
  );

  const handleCopyHostUrl = useCallback(
    (url: string) => {
      void copyToClipboard(url, t("contextMenu.copiedToClipboard"));
    },
    [copyToClipboard, t],
  );

  const handleCopyRequest = useCallback(
    async (session: SessionSummary) => {
      // P2 4.3-9: detail hydration can reject (command failure); report it via
      // snackbar instead of leaking an unhandled rejection from the menu click.
      try {
        let detail = await ensureSessionDetailContent(queryClient, session.id, {});
        let rawRequest = getRawMessageText(
          detail?.rawRequest,
          detail?.rawRequestHead,
          detail?.requestBody,
        );

        if (!rawRequest && detail?.requestBody?.textDeferred && detail.rawRequestHead) {
          detail = await ensureSessionDetailContent(queryClient, session.id, {
            includeRequestBodyText: true,
          });
          rawRequest = getRawMessageText(
            detail.rawRequest,
            detail.rawRequestHead,
            detail.requestBody,
          );
        }

        if (!rawRequest && detail?.rawRequestDeferred) {
          detail = await ensureSessionDetailContent(queryClient, session.id, {
            includeRawRequest: true,
          });
          rawRequest = getRawMessageText(
            detail.rawRequest,
            detail.rawRequestHead,
            detail.requestBody,
          );
        }

        if (!rawRequest) {
          return;
        }

        await copyToClipboard(rawRequest, t("contextMenu.copiedToClipboard"));
      } catch (error) {
        logDevWarn("ui.sessions", "context_menu_copy_failed", { error: String(error) });
        showSnackbar(t("contextMenu.copyFailed"));
      }
    },
    [copyToClipboard, queryClient, showSnackbar, t],
  );

  const handleCopyCurl = useCallback(
    async (session: SessionSummary) => {
      // P2 4.3-9: see handleCopyRequest — hydration failures must surface.
      try {
        const detail = await ensureSessionDetailContent(queryClient, session.id, {
          includeRequestBodyText: true,
        });

        if (!detail) {
          return;
        }

        await copyToClipboard(buildCurlCommand(detail), t("composePage.copiedCurl"));
      } catch (error) {
        logDevWarn("ui.sessions", "context_menu_copy_failed", { error: String(error) });
        showSnackbar(t("contextMenu.copyFailed"));
      }
    },
    [copyToClipboard, queryClient, showSnackbar, t],
  );

  const handleCopyResponse = useCallback(
    async (session: SessionSummary) => {
      // P2 4.3-9: see handleCopyRequest — hydration failures must surface.
      try {
        let detail = await ensureSessionDetailContent(queryClient, session.id, {});
        let rawResponse = getRawMessageText(
          detail?.rawResponse,
          detail?.rawResponseHead,
          detail?.responseBody,
        );

        if (!rawResponse && detail?.responseBody?.textDeferred && detail.rawResponseHead) {
          detail = await ensureSessionDetailContent(queryClient, session.id, {
            includeResponseBodyText: true,
          });
          rawResponse = getRawMessageText(
            detail.rawResponse,
            detail.rawResponseHead,
            detail.responseBody,
          );
        }

        if (!rawResponse && detail?.rawResponseDeferred) {
          detail = await ensureSessionDetailContent(queryClient, session.id, {
            includeRawResponse: true,
          });
          rawResponse = getRawMessageText(
            detail.rawResponse,
            detail.rawResponseHead,
            detail.responseBody,
          );
        }

        if (!rawResponse) {
          return;
        }

        await copyToClipboard(rawResponse, t("contextMenu.copiedToClipboard"));
      } catch (error) {
        logDevWarn("ui.sessions", "context_menu_copy_failed", { error: String(error) });
        showSnackbar(t("contextMenu.copyFailed"));
      }
    },
    [copyToClipboard, queryClient, showSnackbar, t],
  );

  // M7: "Save Response" writes text only. A base64-only body has no safe text
  // representation, and a session without a response body has nothing to
  // write; both used to fail silently (and the batch path counted them
  // nowhere). Callers route on the outcome: binary bodies belong to the
  // binary-capable "Save Response Files" / HAR export flows.
  const handleSaveResponse = useCallback(
    async (session: SessionSummary): Promise<SaveResponseOutcome> => {
      const detail = await ensureSessionDetailContent(queryClient, session.id, {
        includeResponseBodyText: true,
      });
      const bodyText = getBodyText(detail?.responseBody);

      if (!bodyText) {
        if (
          detail?.responseBody &&
          detail.responseBody.inlineText === undefined &&
          detail.responseBody.base64Text !== undefined
        ) {
          return "binaryBody";
        }
        return "missingBody";
      }

      const mimeType = detail?.responseBody?.mimeType ?? "application/octet-stream";
      const extension = guessExtension(mimeType);
      const filename = `${session.host.replace(/[^a-zA-Z0-9.-]/g, "_")}-${session.id.slice(0, 8)}.${extension}`;
      await downloadTextFile(filename, bodyText, mimeType);
      return "saved";
    },
    [queryClient],
  );

  const handleCompose = useCallback(
    async (session: SessionSummary) => {
      let detail = await ensureSessionDetailContent(queryClient, session.id, {
        includeRequestBodyText: true,
      });

      // base64-only / non-text bodies are not editable text: hydrate the raw
      // bytes so Compose can keep them read-only instead of dropping them or
      // corrupting them through a Latin-1 round-trip.
      if (
        detail?.requestBody &&
        detail.requestBody.inlineText === undefined &&
        detail.requestBody.base64Text === undefined
      ) {
        detail = await ensureSessionDetailContent(queryClient, session.id, {
          includeRequestBodyBase64: true,
        });
      }

      loadFromSession(buildComposeLoadInput(session, detail));
      navigate("/compose");
    },
    [loadFromSession, navigate, queryClient],
  );

  const handleRepeatDirect = useCallback(
    async (
      session: SessionSummary,
      callbacks: RepeatSessionCallbacks = {},
    ): Promise<SessionSummary | null> => {
      // P1-7: at most one in-flight repeat per session. A fast double click
      // reaches this guard synchronously before React can disable the button.
      if (!beginSessionRepeat(session.id)) {
        return null;
      }

      try {
        const pendingSessionId = `pending-repeat-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
        const pendingInput: ComposedRequestInput = {
          workspaceId: activeWorkspaceId,
          method: session.method,
          url: session.url,
          headers: [],
        };
        const pendingDetail = buildPendingComposedSessionDetail(pendingInput, pendingSessionId);

        if (!pendingDetail) {
          showSnackbar(t("contextMenu.repeatFailed"));
          return null;
        }

        // The optimistic pending row becomes the selected session while the
        // request is in flight; alias it to this lock so clicking Repeat on
        // that row cannot start a second upstream request.
        registerSessionRepeatPendingAlias(session.id, pendingSessionId);

        queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, (currentSessions = []) =>
          upsertSessionSummary(currentSessions, pendingDetail.summary),
        );
        queryClient.setQueryData([SESSION_DETAIL_QUERY_KEY, pendingSessionId], pendingDetail);
        callbacks.onPending?.(pendingDetail.summary);

        try {
          let detail = await ensureSessionDetailContent(queryClient, session.id, {
            includeRequestBodyText: true,
          });

          if (!detail) {
            throw new Error("Session detail is unavailable");
          }

          // A binary / base64-only request body has no inlineText. Fetch the
          // captured raw bytes so Repeat forwards them instead of dropping the
          // body while keeping its original headers.
          if (
            detail.requestBody &&
            detail.requestBody.inlineText === undefined &&
            detail.requestBody.base64Text === undefined
          ) {
            detail = await ensureSessionDetailContent(queryClient, session.id, {
              includeRequestBodyBase64: true,
            });
          }

          if (!detail) {
            throw new Error("Session detail is unavailable");
          }

          // A truncated capture cannot be repeated faithfully (same policy as
          // Agent replay); fail and release the lock instead of sending a
          // partial body as if it were complete.
          if (detail.requestBody?.truncated) {
            throw new Error(
              "Captured request body was truncated and cannot be repeated faithfully",
            );
          }

          const input = buildRepeatRequestInput(session, detail, activeWorkspaceId);
          const hydratedPendingDetail = buildPendingComposedSessionDetail(input, pendingSessionId);

          if (hydratedPendingDetail) {
            queryClient.setQueryData(
              [SESSION_DETAIL_QUERY_KEY, pendingSessionId],
              hydratedPendingDetail,
            );
          }

          const repeatedDetail = await sendComposedRequest(input);

          queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, (currentSessions = []) =>
            replaceSessionSummary(currentSessions, pendingSessionId, repeatedDetail.summary),
          );
          queryClient.removeQueries({ queryKey: [SESSION_DETAIL_QUERY_KEY, pendingSessionId] });
          queryClient.setQueryData([SESSION_DETAIL_QUERY_KEY, repeatedDetail.id], repeatedDetail);
          callbacks.onSuccess?.(pendingSessionId, repeatedDetail.summary);
          showSnackbar(t("contextMenu.repeatSucceeded"));
          return repeatedDetail.summary;
        } catch (error) {
          // M-low: the catch used to discard the error object entirely —
          // neither a log nor the message reached the user, so a repeat
          // failure (detail load, network, command error) was undiagnosable.
          logDevWarn("ui.sessions", "repeat_session_failed", {
            error: coerceAppError(error).message,
            sessionId: pendingSessionId,
          });
          queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, (currentSessions = []) =>
            removeSessionSummary(currentSessions, pendingSessionId),
          );
          queryClient.removeQueries({ queryKey: [SESSION_DETAIL_QUERY_KEY, pendingSessionId] });
          callbacks.onFailure?.(pendingSessionId);
          showSnackbar(t("contextMenu.repeatFailed"));
          return null;
        }
      } finally {
        finishSessionRepeat(session.id);
      }
    },
    [activeWorkspaceId, queryClient, showSnackbar, t],
  );

  const handleFocusDomain = useCallback(
    (host: string) => {
      setFocusedHosts((currentHosts) => {
        const nextHosts = new Set(currentHosts);

        if (nextHosts.has(host)) {
          nextHosts.delete(host);
        } else {
          nextHosts.add(host);
        }

        return nextHosts;
      });
    },
    [setFocusedHosts],
  );

  const handleUnfocusDomain = useCallback(
    (host: string) => {
      setFocusedHosts((currentHosts) => {
        if (!currentHosts.has(host)) {
          return currentHosts;
        }

        const nextHosts = new Set(currentHosts);
        nextHosts.delete(host);
        return nextHosts;
      });
    },
    [setFocusedHosts],
  );

  const handleIgnoreDomain = useCallback(
    (host: string) => {
      setFocusedHosts((currentHosts) => {
        if (!currentHosts.has(host)) {
          return currentHosts;
        }

        const nextHosts = new Set(currentHosts);
        nextHosts.delete(host);
        return nextHosts;
      });
      setIgnoredHosts((currentHosts) => {
        const nextHosts = new Set(currentHosts);
        nextHosts.add(host);
        return nextHosts;
      });
    },
    [setFocusedHosts, setIgnoredHosts],
  );

  const handleStopIgnoringDomain = useCallback(
    (host: string) => {
      setIgnoredHosts((currentHosts) => {
        const nextHosts = new Set(currentHosts);
        nextHosts.delete(host);
        return nextHosts;
      });
    },
    [setIgnoredHosts],
  );

  const handleFocusHost = useCallback(
    (session: SessionSummary) => {
      handleFocusDomain(session.host);
    },
    [handleFocusDomain],
  );

  const handleUnfocusHost = useCallback(
    (session: SessionSummary) => {
      handleUnfocusDomain(session.host);
    },
    [handleUnfocusDomain],
  );

  const handleIgnoreHost = useCallback(
    (session: SessionSummary) => {
      handleIgnoreDomain(session.host);
    },
    [handleIgnoreDomain],
  );

  const handleStopIgnoringHost = useCallback(
    (session: SessionSummary) => {
      handleStopIgnoringDomain(session.host);
    },
    [handleStopIgnoringDomain],
  );

  const handleSaveToCollection = useCallback((session: SessionSummary) => {
    setSaveToCollectionSession(session);
  }, []);

  const handleSaveToCollectionCancel = useCallback(() => {
    setSaveToCollectionSession(null);
  }, []);

  const handleSaveToCollectionConfirm = useCallback(
    async (collectionId: string, name?: string) => {
      if (!saveToCollectionSession) return;
      try {
        await saveSessionToCollection({
          sessionId: saveToCollectionSession.id,
          collectionId,
          ...(name ? { name } : {}),
        });
        showSnackbar(t("collectionsPage.saved"));
        setSaveToCollectionSession(null);
      } catch (error) {
        // M-low: surface the failure reason (session detail load, DB write,
        // command error) — the old catch dropped the error entirely.
        logDevWarn("ui.sessions", "save_to_collection_failed", {
          error: coerceAppError(error).message,
          sessionId: saveToCollectionSession.id,
          collectionId,
        });
        showSnackbar(t("collectionsPage.saveFailed"));
      }
    },
    [saveToCollectionSession, showSnackbar, t],
  );

  return {
    contextMenuAnchor,
    contextMenuHost,
    contextMenuSession,
    domainContextMenuAnchor,
    folderContextMenuAnchor,
    folderContextTarget,
    handleCompose,
    handleContextMenu,
    handleContextMenuClose,
    handleCopyCurl,
    handleCopyHostUrl,
    handleCopyRequest,
    handleCopyResponse,
    handleCopyUrl,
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
    snackbarMessage,
  };
}
