import type { EncryptedTunnelSummary, SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { useEffect } from "react";
import { useQueryClient } from "@tanstack/react-query";

import { useSessionContainerStore } from "./session-container.store";
import type { SessionClearSnapshot } from "./session-containers.helpers";
import { listImportedSessionSummaries, removeImportedSessions } from "./imported-sessions.store";
import { isEncryptedTunnelBeforeCutoff } from "./encrypted-tunnels.helpers";
import {
  beginSessionsListInvalidation,
  invalidateInsightsCache,
  invalidateSessionsDerivedCaches,
  isPendingSession,
  markSessionsSnapshotGeneration,
  registerSessionClearBuffers,
  registerSessionsListTombstones,
  removeSessionSummaries,
  SESSIONS_QUERY_KEY,
  settleSessionClear,
  trackSessionClear,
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
  onSessionsClearCommitted,
  onSessionsRemoved,
  onSessionsRestored,
} from "@/services/events";
import { startSessionCompletionSync } from "@/hooks/protobuf/use-session-completion";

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
    let encryptedBuffer: EncryptedTunnelSummary[] = [];
    let encryptedFlushTimer: ReturnType<typeof setTimeout> | null = null;
    let clearRollback:
      | (SessionClearSnapshot & {
          cutoff: string;
          addedTombstoneIds: string[];
          importedIds: Set<string>;
        })
      | null = null;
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

    const completions = startSessionCompletionSync(removedSessionIds, scheduleFlush);
    // A missing sessions-cleared event leaves both timers running. Snapshot
    // buffered rows before IPC, then discard only those ids on success.
    const unregisterClearBuffers = registerSessionClearBuffers(queryClient, {
      collect(ids, tunnelIds) {
        for (const row of upsertBuffer) ids.add(row.id);
        for (const tunnel of encryptedBuffer) tunnelIds.add(tunnel.id);
      },
      discard(ids, tunnelIds) {
        rememberRemovedSessionIds(removedSessionIds, ids);
        rememberRemovedSessionIds(removedEncryptedTunnelIds, tunnelIds);
        upsertBuffer = upsertBuffer.filter(({ id }) => !ids.has(id));
        encryptedBuffer = encryptedBuffer.filter(({ id }) => !tunnelIds.has(id));
        completions.remove([...ids]);
      },
    });

    function applyRemovals(ids: string[]) {
      completions.remove(ids);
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
      completions.flush();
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
        const key = [SESSION_DETAIL_QUERY_KEY, summary.id];
        const detailQuery = queryClient.getQueryState<SessionDetail>(key);
        const existingDetail = detailQuery?.data;
        if (!existingDetail) {
          if (!detailQuery || isPendingSession(summary)) continue;
          if (detailQuery.fetchStatus !== "idle") {
            // Invalidating alone would reuse the first request while it has
            // no data. Detach that pre-terminal result (including a late 404)
            // before refetching only if the inspector is still mounted.
            const filters = { queryKey: key, exact: true };
            void queryClient.cancelQueries(filters).then(() => {
              if (!cancelled && !removedSessionIds.has(summary.id)) {
                void queryClient.invalidateQueries(filters);
              }
            });
          } else if (detailQuery.status === "error") {
            void queryClient.invalidateQueries({ queryKey: key });
          }
          continue;
        }
        const completedNow = isPendingSession(existingDetail.summary) && !isPendingSession(summary);
        // setQueryData clears isInvalidated. A trailing summary cannot hydrate
        // an inactive detail, so leave it stale until a full read succeeds.
        if (!completedNow && detailQuery?.isInvalidated) continue;
        queryClient.setQueryData<SessionDetail>(key, {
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
        void queryClient.invalidateQueries({ queryKey: key });
      }
    }

    function flushEncryptedBuffer() {
      encryptedFlushTimer = null;
      if (encryptedBuffer.length === 0) return;
      const batch = encryptedBuffer;
      encryptedBuffer = [];

      const retained = batch.filter((tunnel) => !removedEncryptedTunnelIds.has(tunnel.id));
      if (retained.length === 0) return;
      useSessionContainerStore.getState().upsertEncryptedTunnels(retained);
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

    onSessionsCleared((encryptedTunnelCutoff, importCutoff) => {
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
      const globalRows = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
      const importedIds = new Set(listImportedSessionSummaries(importCutoff).map(({ id }) => id));
      const retainedImports = listImportedSessionSummaries().filter(
        ({ id }) => !importedIds.has(id),
      );
      const retainedIds = new Set(retainedImports.map(({ id }) => id));
      const knownTunnels = Object.values(currentStore.encryptedTunnelById);
      const clearedTunnelIds = knownTunnels.filter(clearedByCutoff).map((tunnel) => tunnel.id);
      const addedTombstoneIds = clearedTunnelIds.filter((id) => !removedEncryptedTunnelIds.has(id));
      clearRollback = {
        cutoff: currentStore.encryptedTunnelCutoff,
        addedTombstoneIds,
        containers: currentStore.containers,
        encryptedTunnelOwnerById: currentStore.encryptedTunnelOwnerById,
        importedIds,
        closedSessionIds: currentStore.closedSessionIds,
      };
      trackSessionClear(queryClient, commitClear);
      const retainedTunnelsFromStore = knownTunnels.filter((tunnel) => !clearedByCutoff(tunnel));
      const currentIds = new Set([
        ...Object.keys(currentStore.sessionSummaryById),
        ...upsertBuffer.map((summary) => summary.id),
        ...globalRows.map((summary) => summary.id),
      ]);
      for (const id of retainedIds) currentIds.delete(id);
      rememberRemovedSessionIds(removedSessionIds, currentIds);
      completions.clear();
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
      currentStore.hideSessionsForClear(retainedIds);
      if (retainedTunnelsFromStore.length > 0) {
        useSessionContainerStore.getState().seedEncryptedTunnels(retainedTunnelsFromStore);
      }
      queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, retainedImports);
      queryClient.setQueryData<EncryptedTunnelSummary[]>(
        ENCRYPTED_TUNNELS_QUERY_KEY,
        (currentTunnels = []) => currentTunnels.filter((tunnel) => !clearedByCutoff(tunnel)),
      );
      queryClient.removeQueries({
        queryKey: [SESSION_DETAIL_QUERY_KEY],
        predicate: (query) => !retainedIds.has(String(query.queryKey[1])),
      });
    }).then((fn) => {
      if (!cancelled) unlistenFns.push(fn);
      else fn();
    });

    function commitClear() {
      const rollback = clearRollback;
      clearRollback = null;
      completions.commit();
      if (!rollback) return;
      removeImportedSessions([...rollback.importedIds]);
      const current = useSessionContainerStore.getState();
      // The old single-tab reset is safe only if nothing new appeared while
      // the database was clearing. Do not erase a new import or a new tunnel.
      if (
        current.containers.length === rollback.containers.length &&
        current.containers.every(
          (tab, index) => !tab.sessionIds.length && rollback.containers[index]?.id === tab.id,
        ) &&
        Object.keys(current.encryptedTunnelById).length === 0
      ) {
        const tab = current.containers.find(({ id }) => id === current.activeContainerId);
        current.clearSessions(tab);
      }
    }

    onSessionsClearCommitted(() => {
      if (!cancelled) settleSessionClear(queryClient, true);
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
      const rollback = clearRollback;
      clearRollback = null;
      settleSessionClear(queryClient, false);
      const openTabs = new Set(useSessionContainerStore.getState().containers.map((tab) => tab.id));
      if (rollback) {
        const restoredTunnelIds = rollback.addedTombstoneIds.filter((id) => {
          const owner = rollback.encryptedTunnelOwnerById[id];
          return !owner || openTabs.has(owner);
        });
        for (const id of restoredTunnelIds) {
          removedEncryptedTunnelIds.delete(id);
        }
        useSessionContainerStore.getState().forgetRemovedEncryptedTunnels(restoredTunnelIds);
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
      // Imported rows have no SQLite counterpart. The import store remains
      // authoritative if another import evicted a row while the clear ran.
      const restoredImports = listImportedSessionSummaries().filter(({ id }) =>
        rollback?.importedIds.has(id),
      );
      const restored = [...summaries, ...restoredImports];
      for (const summary of restored) {
        removedSessionIds.delete(summary.id);
      }
      completions.restore(summaries.map(({ id }) => id));
      useSessionContainerStore.getState().restoreSessions(rollback, restored);
      const visible = Object.values(useSessionContainerStore.getState().sessionSummaryById);
      queryClient.setQueryData<SessionSummary[]>(
        SESSIONS_QUERY_KEY,
        // Restore the original order before appending concurrent arrivals.
        markSessionsSnapshotGeneration(upsertSessionSummaries(restored, visible)),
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
      completions.stop();
      unregisterClearBuffers();
      settleSessionClear(queryClient, false);
      for (const fn of unlistenFns) {
        fn();
      }
      unregisterSessionsListTombstones(removedSessionIds);
    };
  }, [queryClient]);
}
