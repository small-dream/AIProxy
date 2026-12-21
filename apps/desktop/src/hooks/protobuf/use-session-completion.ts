import { coerceAppError, type SessionCompletionRecord } from "@aiproxy/shared-types";
import { useMemo } from "react";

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
 * Shares the session event buffer's lifecycle, flush timer and tombstones. A
 * failed optimistic clear reloads the committed rows rather than inferring a
 * completion from a restored summary.
 */
export function startSessionCompletionSync(
  removedIds: ReadonlySet<string>,
  scheduleFlush: () => void,
) {
  const store = useSessionCompletionStore.getState();
  const pending = new Map<string, SessionCompletionRecord>();
  let cancelled = false;
  let initialLoadNeeded = true;
  let highestSequence = -1;
  let clearedThrough = -1;
  let previousCutoff = -1;
  let rollback: ReadonlyMap<string, number> | undefined;
  let unlisten: (() => void) | undefined;
  // Keep deletions for the lifetime of a load, even if the normal tombstone
  // buffer rolls over. A clear or another load invalidates the old snapshot.
  let loading: Set<string> | undefined;

  function reload(restoredIds?: ReadonlySet<string>) {
    const removedDuringLoad = new Set<string>();
    loading = removedDuringLoad;
    void listSessionCompletionRecords()
      .then((records) => {
        if (loading !== removedDuringLoad) return;
        const retained = records.filter(
          ({ sessionId }) =>
            (!restoredIds || restoredIds.has(sessionId)) &&
            !removedDuringLoad.has(sessionId) &&
            !removedIds.has(sessionId),
        );
        for (const record of retained) {
          highestSequence = Math.max(highestSequence, record.sequence);
        }
        store.hydrateSessionCompletions(retained);
      })
      .catch((error: unknown) => {
        logDevWarn("ui.events", "session_completion_records_load_failed", {
          error: failureReason(error),
        });
      })
      .finally(() => {
        if (loading === removedDuringLoad) loading = undefined;
      });
  }

  void onSessionCompleted((record) => {
    if (cancelled || record.sequence <= clearedThrough || removedIds.has(record.sessionId)) return;
    highestSequence = Math.max(highestSequence, record.sequence);
    const previous = pending.get(record.sessionId);
    if (!previous || record.sequence > previous.sequence) {
      pending.set(record.sessionId, record);
      scheduleFlush();
    }
  })
    .then((stop) => {
      if (cancelled) stop();
      else unlisten = stop;
    })
    .catch((error: unknown) => {
      logDevWarn("ui.events", "session_completed_listener_failed", {
        error: failureReason(error),
      });
    })
    .finally(() => {
      if (!cancelled && initialLoadNeeded) reload();
    });

  return {
    restore(ids: readonly string[]) {
      clearedThrough = previousCutoff;
      // A second SQLite read can also fail. Reuse only confirmed sequences
      // for ids that survived the failed clear, never old summary status.
      const confirmed: SessionCompletionRecord[] = [];
      if (rollback) {
        for (const sessionId of ids) {
          const sequence = rollback.get(sessionId);
          if (sequence !== undefined) confirmed.push({ sessionId, sequence });
        }
      }
      rollback = undefined;
      store.hydrateSessionCompletions(confirmed);
      // The database may still contain history evicted by the desktop cap.
      // Restore only the rows the backend brought back into the list.
      if (ids.length > 0) reload(new Set(ids));
    },
    commit() {
      rollback = undefined;
    },
    flush() {
      if (pending.size === 0) return;
      store.hydrateSessionCompletions(Array.from(pending.values()));
      pending.clear();
    },
    remove(ids: readonly string[]) {
      for (const id of ids) {
        pending.delete(id);
        loading?.add(id);
      }
      store.removeSessionCompletions(ids);
    },
    clear() {
      initialLoadNeeded = false;
      // SQLite AUTOINCREMENT survives clear. This also rejects delayed
      // completions for rows older than the bounded renderer tombstones.
      previousCutoff = clearedThrough;
      clearedThrough = highestSequence;
      loading = undefined;
      // Include completions still waiting for the shared 100 ms flush.
      rollback = store.takeSessionCompletions(pending.values());
      pending.clear();
    },
    stop() {
      cancelled = true;
      loading = undefined;
      rollback = undefined;
      unlisten?.();
    },
  };
}

export function useSessionCompletionSequence(sessionId: string | undefined): number | undefined {
  return useSessionCompletionStore(selectSessionCompletionSequence(sessionId));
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
