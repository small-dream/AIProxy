import { invoke } from "@tauri-apps/api/core";

import {
  coerceAppError,
  parseInsightsResult,
  parseSessionDetailContentPatch,
  parseSessionDetail,
  mergeSessionDetailContent,
  type ClearSessionsInput,
  parseEncryptedTunnelSummaries,
  parseSessionSummaries,
  type EncryptedTunnelSummary,
  type InsightsResult,
  type GetInsightsInput,
  type SessionDetail,
  type SessionDetailContentPatch,
  type SessionDetailContentRequest,
  type SessionSummary,
} from "@aiproxy/shared-types";

import { logDevDebug, logDevInfo, logDevWarn } from "@/services/logger/dev-logger";

import {
  clearImportedSessions,
  currentImportRevision,
  getImportedSessionDetail,
  keepOnlyImportedSession,
  listImportedSessionSummaries,
  removeImportedSessions,
} from "@/features/sessions/imported-sessions.store";
import {
  advanceSessionsListGeneration,
  filterSessionsListTombstones,
  getSessionsListGeneration,
  isSessionsListGenerationCurrent,
  markSessionsSnapshotGeneration,
} from "@/features/sessions/session-cache.helpers";

import { isTauriRuntime, reportCommandFailure } from "./runtime";
import { AppCommandError } from "./errors";

export async function listSessions(): Promise<SessionSummary[]> {
  const generation = getSessionsListGeneration();
  const importedSessions = listImportedSessionSummaries();

  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "list_sessions_bypassed_non_tauri_runtime");
    return markSessionsSnapshotGeneration(
      filterSessionsListTombstones(importedSessions),
      generation,
    );
  }

  try {
    logDevDebug("ui.commands", "list_sessions_requested");
    const payload = await invoke<unknown>("list_sessions");
    if (!isSessionsListGenerationCurrent(generation)) {
      // A clear/delete/import advanced the list generation while this
      // snapshot was in flight. Discard it instead of resurrecting sessions
      // that no longer exist (or overwriting sessions just imported).
      logDevDebug("ui.commands", "list_sessions_discarded_stale_snapshot", {
        generation,
        currentGeneration: getSessionsListGeneration(),
      });
      return markSessionsSnapshotGeneration([], generation);
    }
    const sessions = filterSessionsListTombstones(
      mergeImportedSessionSummaries(parseSessionSummaries(payload), importedSessions),
    );

    logDevDebug("ui.commands", "list_sessions_succeeded", {
      sessionCount: sessions.length,
    });

    return markSessionsSnapshotGeneration(sessions, generation);
  } catch (error) {
    reportCommandFailure("list_sessions", error);
    throw coerceAppError(error);
  }
}

/**
 * Snapshot of blind-relayed CONNECT tunnels kept by the desktop runtime. Only
 * available inside Tauri: the browser dev shell has no proxy capture at all.
 */
export async function listEncryptedTunnels(): Promise<EncryptedTunnelSummary[]> {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "list_encrypted_tunnels_bypassed_non_tauri_runtime");
    return [];
  }

  try {
    logDevDebug("ui.commands", "list_encrypted_tunnels_requested");
    const payload = await invoke<unknown>("list_encrypted_tunnels");
    const tunnels = parseEncryptedTunnelSummaries(payload);

    logDevDebug("ui.commands", "list_encrypted_tunnels_succeeded", {
      tunnelCount: tunnels.length,
    });

    return tunnels;
  } catch (error) {
    reportCommandFailure("list_encrypted_tunnels", error);
    throw coerceAppError(error);
  }
}

export async function getSessionDetail(sessionId: string): Promise<SessionDetail> {
  const importedDetail = getImportedSessionDetail(sessionId);

  if (importedDetail) {
    return importedDetail;
  }

  if (!isTauriRuntime()) {
    throw new AppCommandError(
      "DESKTOP_RUNTIME_REQUIRED",
      "Session detail requires the Tauri desktop runtime.",
    );
  }

  try {
    logDevDebug("ui.commands", "get_session_detail_requested", {
      sessionId,
    });
    const payload = await invoke<unknown>("get_session_detail", {
      input: { sessionId },
    });
    const detail = parseSessionDetail(payload);

    logDevDebug("ui.commands", "get_session_detail_succeeded", {
      sessionId: detail.id,
      statusCode: detail.summary.statusCode,
    });

    return detail;
  } catch (error) {
    const appError = coerceAppError(error);
    if (isCapturedSessionNotFoundError(appError)) {
      logDevWarn("ui.commands", "session_detail_not_found", {
        commandName: "get_session_detail",
        errorCode: appError.code,
        message: appError.message,
        sessionId,
      });
    } else {
      reportCommandFailure("get_session_detail", error);
    }
    throw appError;
  }
}

export async function getSessionDetailContent(
  input: SessionDetailContentRequest,
): Promise<SessionDetailContentPatch> {
  const importedDetail = getImportedSessionDetail(input.sessionId);

  if (importedDetail) {
    return {
      sessionId: input.sessionId,
      ...(input.includeRawRequest && importedDetail.rawRequest !== undefined
        ? { rawRequest: importedDetail.rawRequest }
        : {}),
      ...(input.includeRawRequest && importedDetail.rawRequestDeferred !== undefined
        ? { rawRequestDeferred: importedDetail.rawRequestDeferred }
        : {}),
      ...(input.includeRawResponse && importedDetail.rawResponse !== undefined
        ? { rawResponse: importedDetail.rawResponse }
        : {}),
      ...(input.includeRawResponse && importedDetail.rawResponseDeferred !== undefined
        ? { rawResponseDeferred: importedDetail.rawResponseDeferred }
        : {}),
      ...(input.includeRequestBodyText || input.includeRequestBodyBase64
        ? {
            requestBody: {
              ...(input.includeRequestBodyText &&
              importedDetail.requestBody?.inlineText !== undefined
                ? { inlineText: importedDetail.requestBody.inlineText }
                : {}),
              ...(input.includeRequestBodyText &&
              importedDetail.requestBody?.textDeferred !== undefined
                ? { textDeferred: importedDetail.requestBody.textDeferred }
                : {}),
              ...(input.includeRequestBodyBase64 &&
              importedDetail.requestBody?.base64Text !== undefined
                ? { base64Text: importedDetail.requestBody.base64Text }
                : {}),
              ...(input.includeRequestBodyBase64 &&
              importedDetail.requestBody?.base64Deferred !== undefined
                ? { base64Deferred: importedDetail.requestBody.base64Deferred }
                : {}),
            },
          }
        : {}),
      ...(input.includeResponseBodyText || input.includeResponseBodyBase64
        ? {
            responseBody: {
              ...(input.includeResponseBodyText &&
              importedDetail.responseBody?.inlineText !== undefined
                ? { inlineText: importedDetail.responseBody.inlineText }
                : {}),
              ...(input.includeResponseBodyText &&
              importedDetail.responseBody?.textDeferred !== undefined
                ? { textDeferred: importedDetail.responseBody.textDeferred }
                : {}),
              ...(input.includeResponseBodyBase64 &&
              importedDetail.responseBody?.base64Text !== undefined
                ? { base64Text: importedDetail.responseBody.base64Text }
                : {}),
              ...(input.includeResponseBodyBase64 &&
              importedDetail.responseBody?.base64Deferred !== undefined
                ? { base64Deferred: importedDetail.responseBody.base64Deferred }
                : {}),
            },
          }
        : {}),
    };
  }

  if (!isTauriRuntime()) {
    throw new AppCommandError(
      "DESKTOP_RUNTIME_REQUIRED",
      "Session detail content requires the Tauri desktop runtime.",
    );
  }

  try {
    logDevDebug("ui.commands", "get_session_detail_content_requested", input);
    const payload = await invoke<unknown>("get_session_detail_content", {
      input,
    });
    const patch = parseSessionDetailContentPatch(payload);

    logDevDebug("ui.commands", "get_session_detail_content_succeeded", {
      sessionId: patch.sessionId,
    });

    return patch;
  } catch (error) {
    const appError = coerceAppError(error);
    if (isCapturedSessionNotFoundError(appError)) {
      logDevWarn("ui.commands", "session_detail_not_found", {
        commandName: "get_session_detail_content",
        errorCode: appError.code,
        message: appError.message,
        request: input,
        sessionId: input.sessionId,
      });
    } else {
      reportCommandFailure("get_session_detail_content", error);
    }
    throw appError;
  }
}

export function isCapturedSessionNotFoundError(error: unknown): boolean {
  return coerceAppError(error).code === "SESSION_NOT_FOUND";
}

export async function getSessionDetailWithContent(
  sessionId: string,
  contentRequest: Omit<SessionDetailContentRequest, "sessionId">,
): Promise<SessionDetail> {
  const detail = await getSessionDetail(sessionId);
  const patch = await getSessionDetailContent({
    sessionId,
    ...contentRequest,
  });

  return mergeSessionDetailContent(detail, patch);
}

export async function clearSessions(): Promise<void> {
  if (!isTauriRuntime()) {
    advanceSessionsListGeneration();
    clearImportedSessions();
    logDevDebug("ui.commands", "clear_sessions_bypassed_non_tauri_runtime");
    return;
  }

  const importCutoff = currentImportRevision();
  const importedIds = listImportedSessionSummaries(importCutoff).map(({ id }) => id);
  try {
    logDevInfo("ui.commands", "clear_sessions_requested");
    await invoke("clear_sessions", { importCutoff } satisfies ClearSessionsInput);
    advanceSessionsListGeneration();
    removeImportedSessions(importedIds);
    logDevInfo("ui.commands", "clear_sessions_succeeded");
  } catch (error) {
    const appError = coerceAppError(error);
    // The backend can commit the database clear and still report a body-file
    // cleanup failure. Keep renderer-only imports in sync with that partial
    // success, while retaining them when the database operation itself failed.
    if (appError.details?.sessionsCleared === true) {
      advanceSessionsListGeneration();
      removeImportedSessions(importedIds);
    }
    reportCommandFailure("clear_sessions", error);
    throw appError;
  }
}

// H4: deletion must round-trip through the backend so the in-memory cache, the
// persisted rows and the removal tombstones stay consistent — a store-only
// removal lets the next session-upsert event (or the next app launch) bring
// the "deleted" session back. On success the backend's `sessions-removed`
// event drives the local store/query cleanup.
export async function deleteSessions(sessionIds: string[]): Promise<void> {
  if (!isTauriRuntime()) {
    // Imported (HAR) sessions live only in the renderer; the backend never saw
    // them, so they are dropped from the import store here.
    advanceSessionsListGeneration();
    removeImportedSessions(sessionIds);
    logDevDebug("ui.commands", "delete_sessions_bypassed_non_tauri_runtime", {
      sessionCount: sessionIds.length,
    });
    return;
  }

  try {
    logDevInfo("ui.commands", "delete_sessions_requested", {
      sessionCount: sessionIds.length,
    });
    await invoke("delete_sessions", { input: { sessionIds } });
    advanceSessionsListGeneration();
    removeImportedSessions(sessionIds);
    logDevInfo("ui.commands", "delete_sessions_succeeded", {
      sessionCount: sessionIds.length,
    });
  } catch (error) {
    const appError = coerceAppError(error);
    // Preserve imports when the backend failed before deleting storage. A body
    // cleanup failure happens after the database commit and is marked so the
    // renderer can still discard the matching imported sessions.
    if (appError.details?.sessionsDeleted === true) {
      advanceSessionsListGeneration();
      removeImportedSessions(sessionIds);
    }
    reportCommandFailure("delete_sessions", error);
    throw appError;
  }
}

export async function deleteSessionsExcept(keepSessionId: string): Promise<void> {
  if (!isTauriRuntime()) {
    // Imported (HAR) sessions live only in the renderer; the backend never saw
    // them, so the web fallback drops them directly.
    advanceSessionsListGeneration();
    keepOnlyImportedSession(keepSessionId);
    logDevDebug("ui.commands", "delete_sessions_except_bypassed_non_tauri_runtime", {
      keepSessionId,
    });
    return;
  }

  // The picker can finish another import while the native delete is pending.
  const importedIds = listImportedSessionSummaries()
    .map(({ id }) => id)
    .filter((id) => id !== keepSessionId);
  try {
    logDevInfo("ui.commands", "delete_sessions_except_requested", { keepSessionId });
    await invoke("delete_sessions_except", { input: { keepSessionId } });
    // Only prune renderer-only imports once the backend delete committed: a
    // failed invoke must not destroy imported sessions the backend never knew
    // about (mirrors deleteSessions / clearSessions).
    advanceSessionsListGeneration();
    removeImportedSessions(importedIds);
    logDevInfo("ui.commands", "delete_sessions_except_succeeded", { keepSessionId });
  } catch (error) {
    const appError = coerceAppError(error);
    // The backend can commit the database delete and still fail while removing
    // body files. That is a partial success (`sessionsDeleted: true`): the
    // rows are gone, so renderer-only imports must be pruned too. Only a
    // failure before the commit keeps imported sessions intact.
    if (appError.details?.sessionsDeleted === true) {
      advanceSessionsListGeneration();
      removeImportedSessions(importedIds);
    }
    reportCommandFailure("delete_sessions_except", error);
    throw appError;
  }
}

function mergeImportedSessionSummaries(
  sessions: SessionSummary[],
  importedSessions: SessionSummary[],
): SessionSummary[] {
  if (importedSessions.length === 0) {
    return sessions;
  }

  const sessionsById = new Map<string, SessionSummary>();

  for (const session of sessions) {
    sessionsById.set(session.id, session);
  }

  for (const importedSession of importedSessions) {
    sessionsById.set(importedSession.id, importedSession);
  }

  return Array.from(sessionsById.values());
}

export async function setFocusedHosts(hosts: string[]): Promise<void> {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "set_focused_hosts_bypassed_non_tauri_runtime", { hosts });
    return;
  }

  try {
    logDevDebug("ui.commands", "set_focused_hosts_requested", { hosts });
    await invoke("set_focused_hosts", {
      input: { hosts },
    });
    logDevDebug("ui.commands", "set_focused_hosts_succeeded", { hosts });
  } catch (error) {
    reportCommandFailure("set_focused_hosts", error);
    throw coerceAppError(error);
  }
}

export async function invokeGetInsights(input: GetInsightsInput): Promise<InsightsResult> {
  if (!isTauriRuntime()) {
    throw new AppCommandError(
      "DESKTOP_RUNTIME_REQUIRED",
      "Insights requires the Tauri desktop runtime.",
    );
  }

  try {
    logDevDebug("ui.commands", "get_insights_requested", {
      excludedHosts: input.excludedHosts,
      hostExact: input.hostExact,
      sessionCount: input.sessionIds.length,
      hostKeyword: input.hostKeyword,
    });
    const payload = await invoke<unknown>("get_insights", { input });
    const result = parseInsightsResult(payload);

    logDevDebug("ui.commands", "get_insights_succeeded", {
      totalRequests: result.totalRequests,
    });

    return result;
  } catch (error) {
    reportCommandFailure("get_insights", error);
    throw coerceAppError(error);
  }
}
