import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";

import { useSessionContainerStore } from "./session-container.store";
import { removeSessionSummaries, upsertSessionSummaries } from "./session-cache.helpers";
import { SESSIONS_QUERY_KEY } from "./use-sessions";
import { SESSION_DETAIL_QUERY_KEY } from "./use-session-detail";
import {
  onSessionUpsert,
  onSessionRemove,
  onSessionsCleared,
  onSessionsRemoved,
  onSessionsRestored,
} from "@/services/events";

const FLUSH_INTERVAL_MS = 100;

/**
 * Cap for the removed-session tombstone set. IDs are UUIDs and never reused,
 * so the oldest tombstones only protect against upserts that have long since
 * been flushed or dropped — evicting them cannot resurrect anything. The cap
 * bounds an otherwise unbounded Set in long capture sessions with many
 * clears/batch deletes (review low).
 */
export const REMOVED_SESSION_TOMBSTONE_LIMIT = 5000;

/**
 * Record session ids removed by a destructive operation (pure, exported for
 * tests). Evicts the OLDEST tombstones (insertion order) once the cap is
 * exceeded.
 */
export function rememberRemovedSessionIds(tombstones: Set<string>, newIds: Iterable<string>): void {
  for (const id of newIds) {
    tombstones.add(id);
  }
  if (tombstones.size > REMOVED_SESSION_TOMBSTONE_LIMIT) {
    for (const id of tombstones) {
      if (tombstones.size <= REMOVED_SESSION_TOMBSTONE_LIMIT) {
        break;
      }
      tombstones.delete(id);
    }
  }
}

export function useSessionEvents() {
  const queryClient = useQueryClient();

  useEffect(() => {
    let cancelled = false;
    const unlistenFns: Array<() => void> = [];
    let upsertBuffer: SessionSummary[] = [];
    // Once the backend summary cap is reached, every captured request evicts
    // the oldest session with its own session-remove event. Applying each one
    // on arrival copied the whole store and re-rendered the Sessions page per
    // event; under sustained capture the WebView fell behind the event stream
    // and its memory grew until the OS paused the app. Removes therefore join
    // the upsert flush so a burst costs one update per interval.
    let removeBuffer = new Set<string>();
    let flushTimer: ReturnType<typeof setTimeout> | null = null;
    // Session IDs are UUIDs and are never reused. Keep tombstones for IDs
    // removed by a destructive operation so an already-queued backend upsert
    // cannot resurrect the deleted session after the remove/clear event.
    const removedSessionIds = new Set<string>();

    function scheduleFlush() {
      if (!flushTimer) {
        flushTimer = setTimeout(flushBuffers, FLUSH_INTERVAL_MS);
      }
    }

    function applyRemovals(ids: string[]) {
      useSessionContainerStore.getState().removeSummaries(ids);
      queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, (currentSessions = []) =>
        removeSessionSummaries(currentSessions, ids),
      );
      for (const id of ids) {
        queryClient.removeQueries({ queryKey: [SESSION_DETAIL_QUERY_KEY, id] });
      }
    }

    function flushBuffers() {
      // The timer may fire after a clear emptied the buffers. Clear the handle
      // first so a later event can schedule a fresh flush.
      flushTimer = null;
      const removedIds = removeBuffer;
      removeBuffer = new Set();
      // P1-15: an upsert buffered BEFORE its session's remove must not
      // resurrect it; upserts arriving after the remove are already dropped
      // by the tombstone check.
      const batch = upsertBuffer.filter((summary) => !removedIds.has(summary.id));
      upsertBuffer = [];

      if (removedIds.size > 0) {
        applyRemovals([...removedIds]);
      }
      if (batch.length === 0) return;

      useSessionContainerStore.getState().upsertSummaries(batch);
      queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, (currentSessions = []) =>
        upsertSessionSummaries(currentSessions, batch),
      );

      for (const summary of batch) {
        // P1-18: merge the fresh summary into an already-cached detail instead
        // of invalidating it. A blind invalidate marked the entry stale on
        // every upsert of every session at batch frequency, refetching details
        // nobody is inspecting and re-parsing the inspector's memos. When
        // nothing is cached there is no consumer — an inspector that opens
        // later fetches on mount — so skip entirely.
        const existingDetail = queryClient.getQueryData<SessionDetail>([
          SESSION_DETAIL_QUERY_KEY,
          summary.id,
        ]);
        if (!existingDetail) continue;
        const completedNow = existingDetail.summary.statusCode <= 0 && summary.statusCode > 0;
        queryClient.setQueryData<SessionDetail>([SESSION_DETAIL_QUERY_KEY, summary.id], {
          ...existingDetail,
          summary,
        });
        if (!completedNow) continue;
        // The backend refreshes its cached detail in place when a captured
        // request completes (the response body arrives), and a summary-only
        // merge cannot carry that body over. Invalidate once on the
        // in-flight→completed transition so an open inspector refetches the
        // full detail; later upserts see a completed cached summary and never
        // reach this point, keeping the old batch-frequency refetch storm out.
        queryClient.invalidateQueries({ queryKey: [SESSION_DETAIL_QUERY_KEY, summary.id] });
      }
    }

    onSessionUpsert((summary) => {
      if (cancelled) return;
      if (removedSessionIds.has(summary.id)) return;
      upsertBuffer.push(summary);
      scheduleFlush();
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    onSessionRemove((sessionId) => {
      if (cancelled) return;
      rememberRemovedSessionIds(removedSessionIds, [sessionId]);
      removeBuffer.add(sessionId);
      scheduleFlush();
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    onSessionsCleared(() => {
      if (cancelled) return;
      const currentIds = new Set([
        ...useSessionContainerStore.getState().activeSessionIds,
        ...upsertBuffer.map((summary) => summary.id),
        ...(queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? []).map(
          (summary) => summary.id,
        ),
      ]);
      rememberRemovedSessionIds(removedSessionIds, currentIds);
      upsertBuffer = [];
      removeBuffer = new Set();
      if (flushTimer) {
        clearTimeout(flushTimer);
        flushTimer = null;
      }
      useSessionContainerStore.getState().clearSessions();
      queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, []);
      queryClient.removeQueries({ queryKey: [SESSION_DETAIL_QUERY_KEY] });
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    // A clear mirrors the UI before the SQLite delete runs; if that delete
    // then fails the rows are still durable and this event rebuilds the list
    // from them. It must bypass the removedSessionIds tombstones on purpose —
    // those ids are alive again because nothing was actually deleted.
    onSessionsRestored((summaries) => {
      if (cancelled) return;
      useSessionContainerStore.getState().upsertSummaries(summaries);
      queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, summaries);
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    onSessionsRemoved((ids) => {
      if (cancelled) return;
      // P1-15: same buffered-upsert race as onSessionRemove — drop buffered
      // entries for the removed ids so a later flush cannot resurrect them.
      const removedIds = new Set(ids);
      rememberRemovedSessionIds(removedSessionIds, removedIds);
      upsertBuffer = upsertBuffer.filter((summary) => !removedIds.has(summary.id));
      applyRemovals(ids);
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    return () => {
      cancelled = true;
      if (flushTimer) {
        clearTimeout(flushTimer);
        flushBuffers();
      }
      for (const fn of unlistenFns) {
        fn();
      }
    };
  }, [queryClient]);
}
