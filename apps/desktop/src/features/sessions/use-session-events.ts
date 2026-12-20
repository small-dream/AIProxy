import type { EncryptedTunnelSummary, SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";

import { useSessionContainerStore } from "./session-container.store";
import { isEncryptedTunnelBeforeCutoff } from "./encrypted-tunnels.helpers";
import {
  beginSessionsListInvalidation,
  invalidateInsightsCache,
  invalidateSessionsDerivedCaches,
  markSessionsSnapshotGeneration,
  registerSessionsListTombstones,
  removeSessionSummaries,
  SESSIONS_QUERY_KEY,
  unregisterSessionsListTombstones,
  upsertSessionSummaries,
} from "./session-cache.helpers";
import { ENCRYPTED_TUNNELS_QUERY_KEY } from "./use-encrypted-tunnels";
import { SESSION_DETAIL_QUERY_KEY } from "./use-session-detail";
import {
  onEncryptedTunnelUpsert,
  onEncryptedTunnelsRemoved,
  onSessionUpsert,
  onSessionRemove,
  onSessionsCleared,
  onSessionsRemoved,
  onSessionsRestored,
} from "@/services/events";
import { useSessionCompletionSync } from "@/hooks/protobuf/use-session-completion";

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
  useSessionCompletionSync();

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
    let encryptedBuffer: EncryptedTunnelSummary[] = [];
    let encryptedFlushTimer: ReturnType<typeof setTimeout> | null = null;
    let encryptedClearRollback: { cutoff: string; addedTombstoneIds: string[] } | null = null;
    // Session IDs are UUIDs and are never reused. Keep tombstones for IDs
    // removed by a destructive operation so an already-queued backend upsert
    // cannot resurrect the deleted session after the remove/clear event.
    const removedSessionIds = new Set<string>();
    // The same tombstones filter in-flight `list_sessions` responses while
    // this hook is mounted, so retention evictions do not need to churn the
    // list generation or cancel the current list request.
    registerSessionsListTombstones(removedSessionIds);
    // Tunnels are keyed by a per-connection UUID, so the same tombstone
    // approach protects against a queued snapshot resurrecting a record the
    // retention cap or a clear already removed.
    const removedEncryptedTunnelIds = new Set<string>();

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

    function flushEncryptedBuffer() {
      encryptedFlushTimer = null;
      if (encryptedBuffer.length === 0) return;
      const batch = encryptedBuffer;
      encryptedBuffer = [];

      for (const tunnel of batch) {
        if (removedEncryptedTunnelIds.has(tunnel.id)) continue;
        useSessionContainerStore.getState().upsertEncryptedTunnel(tunnel);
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
      // Retention-cap evictions (`session-remove`) must not advance the list
      // generation or cancel an in-flight list request: a large batch would
      // otherwise repeatedly reject the same list snapshot. The registered
      // tombstone filters the evicted id from delayed list responses, and the
      // buffered removal below drops it from store/cache within 100ms.
      invalidateInsightsCache(queryClient);
      removeBuffer.add(sessionId);
      scheduleFlush();
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    onSessionsCleared((encryptedTunnelCutoff) => {
      if (cancelled) return;
      // A clear is a destructive boundary for derived caches: advance the list
      // generation, cancel in-flight list requests and drop old insights so a
      // delayed `list_sessions` response cannot resurrect the cleared list.
      invalidateSessionsDerivedCaches(queryClient);
      // A missing cutoff only happens with a malformed/legacy payload; keep the
      // old clear-all behavior in that case rather than resurrecting records.
      const clearedByCutoff = (tunnel: EncryptedTunnelSummary) =>
        encryptedTunnelCutoff.length === 0 ||
        isEncryptedTunnelBeforeCutoff(tunnel, encryptedTunnelCutoff);
      const currentStore = useSessionContainerStore.getState();
      const knownTunnels = Object.values(currentStore.encryptedTunnelById);
      const clearedTunnelIds = knownTunnels.filter(clearedByCutoff).map((tunnel) => tunnel.id);
      const addedTombstoneIds = clearedTunnelIds.filter((id) => !removedEncryptedTunnelIds.has(id));
      encryptedClearRollback = {
        cutoff: currentStore.encryptedTunnelCutoff,
        addedTombstoneIds,
      };
      const retainedTunnelsFromStore = knownTunnels.filter((tunnel) => !clearedByCutoff(tunnel));
      const currentIds = new Set([
        ...currentStore.activeSessionIds,
        ...upsertBuffer.map((summary) => summary.id),
        ...(queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? []).map(
          (summary) => summary.id,
        ),
      ]);
      rememberRemovedSessionIds(removedSessionIds, currentIds);
      rememberRemovedSessionIds(removedEncryptedTunnelIds, clearedTunnelIds);
      currentStore.rememberRemovedEncryptedTunnels(clearedTunnelIds);
      // Use the backend's cutoff. A receipt-time cutoff is later than the
      // clear itself and would permanently hide tunnels started in between.
      currentStore.setEncryptedTunnelCutoff(encryptedTunnelCutoff);
      upsertBuffer = [];
      removeBuffer = new Set();
      // The backend orders sessions-cleared before post-cutoff upserts. Keep
      // any newer buffered/store records anyway so a transport reorder cannot
      // permanently hide a tunnel that started after the clear.
      encryptedBuffer = encryptedBuffer.filter((tunnel) => !clearedByCutoff(tunnel));
      if (flushTimer) {
        clearTimeout(flushTimer);
        flushTimer = null;
      }
      if (encryptedBuffer.length === 0 && encryptedFlushTimer) {
        clearTimeout(encryptedFlushTimer);
        encryptedFlushTimer = null;
      }
      currentStore.clearSessions();
      if (retainedTunnelsFromStore.length > 0) {
        useSessionContainerStore.getState().seedEncryptedTunnels(retainedTunnelsFromStore);
      }
      queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, []);
      queryClient.setQueryData<EncryptedTunnelSummary[]>(
        ENCRYPTED_TUNNELS_QUERY_KEY,
        (currentTunnels = []) => currentTunnels.filter((tunnel) => !clearedByCutoff(tunnel)),
      );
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
      // The restore event is the authoritative post-failure snapshot. Advance
      // the generation so a list request started around the failed clear cannot
      // overwrite it, and drop any insights cached before the clear.
      beginSessionsListInvalidation(queryClient);
      invalidateInsightsCache(queryClient);
      // The clear failed, so its optimistic tunnel tombstones must not block
      // the snapshots the backend re-emits right after this event.
      const rollback = encryptedClearRollback;
      encryptedClearRollback = null;
      if (rollback) {
        for (const id of rollback.addedTombstoneIds) {
          removedEncryptedTunnelIds.delete(id);
        }
        useSessionContainerStore
          .getState()
          .forgetRemovedEncryptedTunnels(rollback.addedTombstoneIds);
        // The backend restores its previous cutoff too. Keep the earlier
        // generation boundary and eviction tombstones instead of widening the
        // accepted set to everything.
        useSessionContainerStore.getState().setEncryptedTunnelCutoff(rollback.cutoff);
      } else {
        removedEncryptedTunnelIds.clear();
        useSessionContainerStore.getState().clearEncryptedTunnelTombstones();
        useSessionContainerStore.getState().setEncryptedTunnelCutoff("");
      }
      // Nothing was deleted by the failed clear: restored ids are alive again
      // and must not stay filtered out of later list snapshots or events.
      for (const summary of summaries) {
        removedSessionIds.delete(summary.id);
      }
      useSessionContainerStore.getState().upsertSummaries(summaries);
      queryClient.setQueryData<SessionSummary[]>(
        SESSIONS_QUERY_KEY,
        markSessionsSnapshotGeneration(summaries),
      );
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    onSessionsRemoved((ids) => {
      if (cancelled) return;
      // Removing sessions changes the cached statistics; drop them together
      // with any in-flight list request before applying the removal.
      invalidateSessionsDerivedCaches(queryClient);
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

    onEncryptedTunnelUpsert((tunnel) => {
      if (cancelled) return;
      if (removedEncryptedTunnelIds.has(tunnel.id)) return;
      encryptedBuffer.push(tunnel);
      if (!encryptedFlushTimer) {
        encryptedFlushTimer = setTimeout(flushEncryptedBuffer, FLUSH_INTERVAL_MS);
      }
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    onEncryptedTunnelsRemoved((ids) => {
      if (cancelled) return;
      rememberRemovedSessionIds(removedEncryptedTunnelIds, ids);
      useSessionContainerStore.getState().rememberRemovedEncryptedTunnels(ids);
      const removedIds = new Set(ids);
      encryptedBuffer = encryptedBuffer.filter((tunnel) => !removedIds.has(tunnel.id));
      useSessionContainerStore.getState().removeEncryptedTunnels(ids);
      queryClient.setQueryData<EncryptedTunnelSummary[]>(
        ENCRYPTED_TUNNELS_QUERY_KEY,
        (currentTunnels = []) => currentTunnels.filter((tunnel) => !removedIds.has(tunnel.id)),
      );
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
      if (encryptedFlushTimer) {
        clearTimeout(encryptedFlushTimer);
        flushEncryptedBuffer();
      }
      for (const fn of unlistenFns) {
        fn();
      }
      unregisterSessionsListTombstones(removedSessionIds);
    };
  }, [queryClient]);
}
