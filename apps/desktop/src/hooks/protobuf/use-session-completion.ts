import { coerceAppError, type SessionCompletionRecord } from "@aiproxy/shared-types";
import { useEffect, useMemo } from "react";

import { listSessionCompletionRecords } from "@/services/commands";
import { onSessionCompleted } from "@/services/events";
import { logDevWarn } from "@/services/logger/dev-logger";

import {
  selectSessionCompletionSequence,
  useSessionCompletionStore,
} from "./session-completion.store";

function failureReason(error: unknown): string {
  return coerceAppError(error).message || String(error);
}

/**
 * Seeds committed completion records for historical sessions and keeps the
 * shared store updated from the authoritative `session-completed` event.
 *
 * Mounted once by `useSessionEvents` (which AppShell always keeps active), so
 * an already-open Inspector re-renders as soon as a completion commits — even
 * when the summary's HTTP status is still 0 for a terminal failure.
 */
export function useSessionCompletionSync(): void {
  useEffect(() => {
    let cancelled = false;
    const unlisteners: Array<() => void> = [];

    void listSessionCompletionRecords()
      .then((records) => {
        if (cancelled) return;
        useSessionCompletionStore.getState().hydrateSessionCompletions(records);
      })
      .catch((error: unknown) => {
        logDevWarn("ui.events", "session_completion_records_load_failed", {
          error: failureReason(error),
        });
      });

    void onSessionCompleted((record) => {
      if (cancelled) return;
      useSessionCompletionStore.getState().recordSessionCompletion(record);
    })
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
        } else {
          unlisteners.push(unlisten);
        }
      })
      .catch((error: unknown) => {
        logDevWarn("ui.events", "session_completed_listener_failed", {
          error: failureReason(error),
        });
      });

    return () => {
      cancelled = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, []);
}

export function useSessionCompletionSequence(sessionId: string | undefined): number | undefined {
  return useSessionCompletionStore((state) =>
    sessionId === undefined ? undefined : state.sequencesBySessionId[sessionId],
  );
}

export function useSessionCompletion(
  sessionId: string | undefined,
): SessionCompletionRecord | undefined {
  const sequence = useSessionCompletionSequence(sessionId);
  return useMemo(
    () => (sessionId !== undefined && sequence !== undefined ? { sessionId, sequence } : undefined),
    [sequence, sessionId],
  );
}

/** Completion version for dependency tracking; 0 means no committed record. */
export function useSessionCompletionVersion(sessionId: string | undefined): number {
  return useSessionCompletionSequence(sessionId) ?? 0;
}

export function useIsSessionCompleted(sessionId: string | undefined): boolean {
  return useSessionCompletionSequence(sessionId) !== undefined;
}

export { selectSessionCompletionSequence };
