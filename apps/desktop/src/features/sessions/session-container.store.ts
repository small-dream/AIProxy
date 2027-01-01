import { create } from "zustand";
import type { EncryptedTunnelSummary, SessionSummary } from "@aiproxy/shared-types";

import {
  type SessionContainer,
  type SessionClearSnapshot,
  type SessionContainerState,
  clearActiveSessionContainer as clearActiveContainerHelper,
  clearOtherSessionsInActiveContainer as clearOtherSessionsHelper,
  closeSessionContainer as closeContainerHelper,
  createAdditionalSessionContainer as addContainerHelper,
  createInitialSessionContainerState,
  getSessionContainerById,
  hideSessionRowsForClear,
  removeEncryptedTunnelSummaries as removeEncryptedTunnelsHelper,
  removeSessionContainerSummaries as removeSummariesHelper,
  removeSessionContainerSummary as removeSummaryHelper,
  restoreSessionContainers,
  seedEncryptedTunnels as seedEncryptedTunnelsHelper,
  seedSessionContainers as seedHelper,
  selectEncryptedTunnelGroup as selectEncryptedTunnelGroupHelper,
  setActiveSessionContainer as selectContainerHelper,
  updateActiveSessionContainer as updateActiveHelper,
  upsertEncryptedTunnelSummary as upsertEncryptedTunnelHelper,
  upsertEncryptedTunnelSummaries as upsertEncryptedTunnelsHelper,
  upsertSessionContainerSummaries as upsertSummariesHelper,
  upsertSessionContainerSummary as upsertSummaryHelper,
} from "./session-containers.helpers";

// ---------------------------------------------------------------------------
// Derived data helpers
// ---------------------------------------------------------------------------

type DerivedActiveData = {
  activeEncryptedTunnels: EncryptedTunnelSummary[];
  activeSessionIds: string[];
  activeSessionSummaries: SessionSummary[];
};

/**
 * P0-3: content-equality cache for the derived active-container data.
 *
 * Every store action recomputes this derivation, and before the cache each
 * call returned fresh array references — so an unrelated write (selection,
 * search text, expanded hosts…) invalidated every downstream `useMemo` on the
 * Sessions page that depends on `activeSessionIds`/`activeSessionSummaries`,
 * re-running the whole filter/group pipeline at upsert frequency. When neither
 * input changed by content, the PREVIOUS references are handed back instead.
 */
let derivedActiveDataCache:
  | ({
      sourceActiveContainerId: string;
      sourceSessionIds: string[];
      sourceSummariesById: SessionContainerState["sessionSummaryById"];
      sourceEncryptedTunnelById: SessionContainerState["encryptedTunnelById"];
      sourceEncryptedTunnelOwnerById: SessionContainerState["encryptedTunnelOwnerById"];
    } & DerivedActiveData)
  | null = null;

export function deriveActiveData(state: SessionContainerState): DerivedActiveData {
  const activeContainer = getSessionContainerById(state, state.activeContainerId);
  const nextSessionIds = activeContainer?.sessionIds ?? [];
  const nextSummariesById = state.sessionSummaryById;
  const nextEncryptedTunnelById = state.encryptedTunnelById;
  const nextEncryptedTunnelOwnerById = state.encryptedTunnelOwnerById;

  const cached = derivedActiveDataCache;
  if (cached !== null && cached.sourceActiveContainerId === state.activeContainerId) {
    const sessionSourcesUnchanged =
      cached.sourceSummariesById === nextSummariesById &&
      areIdenticalStringArrays(cached.sourceSessionIds, nextSessionIds);
    const tunnelSourcesUnchanged =
      cached.sourceEncryptedTunnelById === nextEncryptedTunnelById &&
      cached.sourceEncryptedTunnelOwnerById === nextEncryptedTunnelOwnerById;

    if (sessionSourcesUnchanged && tunnelSourcesUnchanged) {
      // Same content — reuse the previous references but remember the new
      // source array so subsequent comparisons hit the cheap reference path.
      cached.sourceSessionIds = nextSessionIds;
      return {
        activeEncryptedTunnels: cached.activeEncryptedTunnels,
        activeSessionIds: cached.activeSessionIds,
        activeSessionSummaries: cached.activeSessionSummaries,
      };
    }

    if (sessionSourcesUnchanged) {
      // A tunnel-only update must not invalidate the session projections.
      cached.sourceSessionIds = nextSessionIds;
      cached.sourceEncryptedTunnelById = nextEncryptedTunnelById;
      cached.sourceEncryptedTunnelOwnerById = nextEncryptedTunnelOwnerById;
      cached.activeEncryptedTunnels = activeTunnelsForState(state);
      return {
        activeEncryptedTunnels: cached.activeEncryptedTunnels,
        activeSessionIds: cached.activeSessionIds,
        activeSessionSummaries: cached.activeSessionSummaries,
      };
    }

    if (tunnelSourcesUnchanged) {
      // A session-only update must not invalidate the tunnel projection.
      cached.sourceSummariesById = nextSummariesById;
      cached.sourceSessionIds = nextSessionIds;
      cached.activeSessionIds = nextSessionIds;
      cached.activeSessionSummaries = sessionSummariesForState(state, nextSessionIds);
      return {
        activeEncryptedTunnels: cached.activeEncryptedTunnels,
        activeSessionIds: cached.activeSessionIds,
        activeSessionSummaries: cached.activeSessionSummaries,
      };
    }
  }

  const activeSessionSummaries = sessionSummariesForState(state, nextSessionIds);
  const activeEncryptedTunnels = activeTunnelsForState(state);
  derivedActiveDataCache = {
    activeEncryptedTunnels,
    sourceActiveContainerId: state.activeContainerId,
    sourceSessionIds: nextSessionIds,
    sourceSummariesById: nextSummariesById,
    sourceEncryptedTunnelById: nextEncryptedTunnelById,
    sourceEncryptedTunnelOwnerById: nextEncryptedTunnelOwnerById,
    activeSessionIds: nextSessionIds,
    activeSessionSummaries,
  };

  return { activeEncryptedTunnels, activeSessionIds: nextSessionIds, activeSessionSummaries };
}

function sessionSummariesForState(
  state: SessionContainerState,
  sessionIds: string[],
): SessionSummary[] {
  return sessionIds
    .map((id) => state.sessionSummaryById[id])
    .filter((summary): summary is SessionSummary => Boolean(summary));
}

function activeTunnelsForState(state: SessionContainerState): EncryptedTunnelSummary[] {
  return Object.entries(state.encryptedTunnelOwnerById)
    .filter(([, ownerId]) => ownerId === state.activeContainerId)
    .map(([id]) => state.encryptedTunnelById[id])
    .filter((tunnel): tunnel is EncryptedTunnelSummary => Boolean(tunnel));
}

/** Length + element-wise string comparison (arrays are short; O(n) is fine). */
function areIdenticalStringArrays(left: string[], right: string[]): boolean {
  if (left.length !== right.length) {
    return false;
  }
  for (let index = 0; index < left.length; index += 1) {
    if (left[index] !== right[index]) {
      return false;
    }
  }
  return true;
}

// ---------------------------------------------------------------------------
// Store types
// ---------------------------------------------------------------------------

type InitOptions = Parameters<typeof createInitialSessionContainerState>[0];

export type SessionContainerStoreState = SessionContainerState & {
  activeEncryptedTunnels: EncryptedTunnelSummary[];
  /**
   * Connection ids removed by the retention cap or a session clear. They are
   * kept so a command snapshot that was already in flight cannot resurrect a
   * record the event stream has explicitly removed. Bounded by
   * `ENCRYPTED_TOMBSTONE_LIMIT`.
   */
  removedEncryptedTunnelIds: string[];
  /**
   * RFC 3339 timestamp of the last session clear. Tunnel snapshots that started
   * before it belong to the cleared generation and are dropped, so a delayed
   * event or an in-flight command response cannot resurrect them.
   */
  encryptedTunnelCutoff: string;
  activeSessionIds: string[];
  activeSessionSummaries: SessionSummary[];
  hydrated: boolean;

  /** Legacy passthrough — lets the Sessions page push manual sync until it migrates. */
  setActiveSessionIds: (ids: string[]) => void;
  /** Legacy passthrough — lets the Sessions page push manual sync until it migrates. */
  setActiveSessionSummaries: (summaries: SessionSummary[]) => void;

  init: (options?: InitOptions) => void;
  seedSessions: (sessions: SessionSummary[]) => void;
  upsertSummary: (summary: SessionSummary) => void;
  /** One store update for a whole event flush. */
  upsertSummaries: (summaries: SessionSummary[]) => void;
  removeSummary: (sessionId: string) => void;
  /** One store update for a whole event flush. */
  removeSummaries: (sessionIds: string[]) => void;
  addContainer: () => void;
  closeContainer: (containerId: string) => void;
  selectContainer: (containerId: string) => void;
  updateActiveContainer: (updater: (container: SessionContainer) => SessionContainer) => void;
  clearSessions: (options?: InitOptions) => void;
  hideSessionsForClear: (retained?: ReadonlySet<string>) => void;
  restoreSessions: (snapshot: SessionClearSnapshot | null, summaries: SessionSummary[]) => void;
  clearOtherSessions: (keepSessionId: string) => void;
  clearActiveContainerSessions: () => void;
  seedEncryptedTunnels: (tunnels: EncryptedTunnelSummary[]) => void;
  upsertEncryptedTunnel: (tunnel: EncryptedTunnelSummary) => void;
  /** One store update for a whole event flush. */
  upsertEncryptedTunnels: (tunnels: EncryptedTunnelSummary[]) => void;
  removeEncryptedTunnels: (tunnelIds: Iterable<string>) => void;
  selectEncryptedTunnel: (groupKey: string) => void;
  rememberRemovedEncryptedTunnels: (tunnelIds: Iterable<string>) => void;
  forgetRemovedEncryptedTunnels: (tunnelIds: Iterable<string>) => void;
  clearEncryptedTunnelTombstones: () => void;
  setEncryptedTunnelCutoff: (cutoff: string) => void;
};

const ENCRYPTED_TOMBSTONE_LIMIT = 5000;

// ---------------------------------------------------------------------------
// Legacy filter-only state type (kept for backward compatibility)
// ---------------------------------------------------------------------------

export type SessionContainerFilterState = {
  activeEncryptedTunnels: EncryptedTunnelSummary[];
  activeSessionIds: string[];
  activeSessionSummaries: SessionSummary[];
  setActiveSessionIds: (ids: string[]) => void;
  setActiveSessionSummaries: (summaries: SessionSummary[]) => void;
};

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

export const useSessionContainerStore = create<SessionContainerStoreState>((set, get) => {
  const initialState = createInitialSessionContainerState();
  const derived = deriveActiveData(initialState);

  return {
    ...initialState,
    ...derived,
    removedEncryptedTunnelIds: [],
    encryptedTunnelCutoff: "",

    setActiveSessionIds(ids: string[]) {
      set({ activeSessionIds: ids });
    },
    setActiveSessionSummaries(summaries: SessionSummary[]) {
      set({ activeSessionSummaries: summaries });
    },

    init(options?: InitOptions) {
      const current = get();
      if (current.hydrated) return;
      const next = createInitialSessionContainerState(options);
      set({ ...next, ...deriveActiveData(next) });
    },

    seedSessions(sessions: SessionSummary[]) {
      const next = seedHelper(get(), sessions);
      set({ ...next, ...deriveActiveData(next) });
    },

    upsertSummary(summary: SessionSummary) {
      const next = upsertSummaryHelper(get(), summary);
      set({ ...next, ...deriveActiveData(next) });
    },

    upsertSummaries(summaries: SessionSummary[]) {
      const next = upsertSummariesHelper(get(), summaries);
      set({ ...next, ...deriveActiveData(next) });
    },

    removeSummary(sessionId: string) {
      const next = removeSummaryHelper(get(), sessionId);
      set({ ...next, ...deriveActiveData(next) });
    },

    removeSummaries(sessionIds: string[]) {
      const next = removeSummariesHelper(get(), sessionIds);
      set({ ...next, ...deriveActiveData(next) });
    },

    addContainer() {
      const next = addContainerHelper(get());
      set({ ...next, ...deriveActiveData(next) });
    },

    closeContainer(containerId: string) {
      const next = closeContainerHelper(get(), containerId);
      set({ ...next, ...deriveActiveData(next) });
    },

    selectContainer(containerId: string) {
      const next = selectContainerHelper(get(), containerId);
      set({ ...next, ...deriveActiveData(next) });
    },

    updateActiveContainer(updater: (container: SessionContainer) => SessionContainer) {
      const next = updateActiveHelper(get(), updater);
      set({ ...next, ...deriveActiveData(next) });
    },

    clearSessions(options?: InitOptions) {
      const next = createInitialSessionContainerState(options);
      set({ ...next, ...deriveActiveData(next) });
    },

    hideSessionsForClear(retained) {
      const next = hideSessionRowsForClear(get(), retained);
      set({ ...next, ...deriveActiveData(next) });
    },

    restoreSessions(snapshot, summaries) {
      const next = restoreSessionContainers(get(), snapshot, summaries);
      set({ ...next, ...deriveActiveData(next) });
    },

    clearOtherSessions(keepSessionId: string) {
      const next = clearOtherSessionsHelper(get(), keepSessionId);
      set({ ...next, ...deriveActiveData(next) });
    },

    clearActiveContainerSessions() {
      const next = clearActiveContainerHelper(get());
      set({ ...next, ...deriveActiveData(next) });
    },

    seedEncryptedTunnels(tunnels: EncryptedTunnelSummary[]) {
      const next = seedEncryptedTunnelsHelper(
        get(),
        tunnels,
        new Set(get().removedEncryptedTunnelIds),
        get().encryptedTunnelCutoff,
      );
      set({ ...next, ...deriveActiveData(next) });
    },

    upsertEncryptedTunnel(tunnel: EncryptedTunnelSummary) {
      const next = upsertEncryptedTunnelHelper(
        get(),
        tunnel,
        new Set(get().removedEncryptedTunnelIds),
        get().encryptedTunnelCutoff,
      );
      set({ ...next, ...deriveActiveData(next) });
    },

    upsertEncryptedTunnels(tunnels: EncryptedTunnelSummary[]) {
      const current = get();
      const next = upsertEncryptedTunnelsHelper(
        current,
        tunnels,
        new Set(current.removedEncryptedTunnelIds),
        current.encryptedTunnelCutoff,
      );
      if (next === current) return;
      set({ ...next, ...deriveActiveData(next) });
    },

    removeEncryptedTunnels(tunnelIds: Iterable<string>) {
      const next = removeEncryptedTunnelsHelper(get(), tunnelIds);
      set({ ...next, ...deriveActiveData(next) });
    },

    selectEncryptedTunnel(groupKey: string) {
      const next = selectEncryptedTunnelGroupHelper(get(), groupKey);
      set({ ...next, ...deriveActiveData(next) });
    },

    rememberRemovedEncryptedTunnels(tunnelIds: Iterable<string>) {
      const next = new Set(get().removedEncryptedTunnelIds);
      for (const id of tunnelIds) {
        next.add(id);
      }
      if (next.size > ENCRYPTED_TOMBSTONE_LIMIT) {
        for (const id of next) {
          if (next.size <= ENCRYPTED_TOMBSTONE_LIMIT) break;
          next.delete(id);
        }
      }
      set({ removedEncryptedTunnelIds: Array.from(next) });
    },

    forgetRemovedEncryptedTunnels(tunnelIds: Iterable<string>) {
      const forget = new Set(tunnelIds);
      if (forget.size === 0) return;
      const current = get().removedEncryptedTunnelIds;
      const next = current.filter((id) => !forget.has(id));
      if (next.length !== current.length) {
        set({ removedEncryptedTunnelIds: next });
      }
    },

    clearEncryptedTunnelTombstones() {
      if (get().removedEncryptedTunnelIds.length === 0) {
        return;
      }
      set({ removedEncryptedTunnelIds: [] });
    },

    setEncryptedTunnelCutoff(cutoff: string) {
      if (get().encryptedTunnelCutoff === cutoff) {
        return;
      }
      set({ encryptedTunnelCutoff: cutoff });
    },
  };
});

// ---------------------------------------------------------------------------
// Legacy alias — existing consumers (Insights page, Sessions page) still
// import `useSessionContainerFilterStore`. It points to the same store so
// the derived `activeSessionIds` / `activeSessionSummaries` fields are
// always in sync.
// ---------------------------------------------------------------------------

export const useSessionContainerFilterStore: typeof useSessionContainerStore =
  useSessionContainerStore;
