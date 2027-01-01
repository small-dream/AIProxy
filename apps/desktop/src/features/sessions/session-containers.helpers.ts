import type { EncryptedTunnelSummary, SessionSummary } from "@aiproxy/shared-types";

import {
  DEFAULT_REQUEST_SPLIT_RATIO,
  type RequestInspectorTab,
  type ResponseInspectorTab,
} from "./components/session-inspector.helpers";
import { isEncryptedTunnelBeforeCutoff, mergeEncryptedTunnel } from "./encrypted-tunnels.helpers";

export const SESSION_SORT_ORDERS = ["capture", "newest", "duration", "size"] as const;
export type SessionSortOrder = (typeof SESSION_SORT_ORDERS)[number];
export type SessionListOptions = {
  sort: SessionSortOrder;
  pinnedIds: ReadonlySet<string>;
  markedIds: ReadonlySet<string>;
};

export type SessionContainer = {
  expandedHosts: string[];
  id: string;
  inspectorSplitRatio: number;
  labelNumber: number;
  listOptions: SessionListOptions;
  requestCollapsed: boolean;
  requestTab: RequestInspectorTab;
  responseTab: ResponseInspectorTab;
  searchValue: string;
  /** Selected Encrypted host group key (`host:port`); exclusive with session selection. */
  selectedEncryptedTunnelKey?: string;
  selectedSessionId?: string;
  sessionIds: string[];
};

export function toggleSessionFlag(
  container: SessionContainer,
  sessionId: string,
  flag: "pinnedIds" | "markedIds",
): SessionContainer {
  if (!container.sessionIds.includes(sessionId)) return container;
  const ids = new Set(container.listOptions[flag]);
  if (!ids.delete(sessionId)) ids.add(sessionId);
  return { ...container, listOptions: { ...container.listOptions, [flag]: ids } };
}

function retainListOptions(options: SessionListOptions, sessionIds: string[]): SessionListOptions {
  if (!options.pinnedIds.size && !options.markedIds.size) return options;
  const retained = new Set(sessionIds);
  const keep = (ids: ReadonlySet<string>) => new Set([...ids].filter((id) => retained.has(id)));
  return {
    sort: options.sort,
    pinnedIds: keep(options.pinnedIds),
    markedIds: keep(options.markedIds),
  };
}

export type SessionContainerState = {
  activeContainerId: string;
  /** Closed rows remain in global history until deletion or eviction. */
  closedSessionIds: ReadonlySet<string>;
  containers: SessionContainer[];
  /** Blind-relayed tunnels by connection id; owner is the first container that saw it. */
  encryptedTunnelById: Record<string, EncryptedTunnelSummary>;
  encryptedTunnelOwnerById: Record<string, string>;
  hydrated: boolean;
  nextContainerNumber: number;
  sessionOwnerById: Record<string, string>;
  sessionSummaryById: Record<string, SessionSummary>;
};

export type SessionClearSnapshot = Pick<
  SessionContainerState,
  "containers" | "encryptedTunnelOwnerById" | "closedSessionIds"
>;

type CreateSessionContainerOptions = {
  expandedHosts?: string[];
  inspectorSplitRatio?: number;
  labelNumber: number;
  requestCollapsed?: boolean;
  requestTab?: RequestInspectorTab;
  responseTab?: ResponseInspectorTab;
  selectedSessionId?: string;
};

export function createInitialSessionContainerState(
  options?: Pick<
    CreateSessionContainerOptions,
    | "expandedHosts"
    | "inspectorSplitRatio"
    | "requestCollapsed"
    | "requestTab"
    | "responseTab"
    | "selectedSessionId"
  >,
): SessionContainerState {
  const initialContainerOptions: CreateSessionContainerOptions = {
    labelNumber: 1,
  };

  if (options?.expandedHosts) {
    initialContainerOptions.expandedHosts = options.expandedHosts;
  }

  if (typeof options?.inspectorSplitRatio === "number") {
    initialContainerOptions.inspectorSplitRatio = options.inspectorSplitRatio;
  }

  if (typeof options?.requestCollapsed === "boolean") {
    initialContainerOptions.requestCollapsed = options.requestCollapsed;
  }

  if (options?.requestTab) {
    initialContainerOptions.requestTab = options.requestTab;
  }

  if (options?.responseTab) {
    initialContainerOptions.responseTab = options.responseTab;
  }

  if (options?.selectedSessionId) {
    initialContainerOptions.selectedSessionId = options.selectedSessionId;
  }

  const initialContainer = createSessionContainer(initialContainerOptions);

  return {
    activeContainerId: initialContainer.id,
    closedSessionIds: new Set(),
    containers: [initialContainer],
    encryptedTunnelById: {},
    encryptedTunnelOwnerById: {},
    hydrated: false,
    nextContainerNumber: 2,
    sessionOwnerById: {},
    sessionSummaryById: {},
  };
}

export function createAdditionalSessionContainer(
  state: SessionContainerState,
): SessionContainerState {
  const activeContainer = getSessionContainerById(state, state.activeContainerId);
  const nextContainer = createSessionContainer({
    labelNumber: state.nextContainerNumber,
    ...(typeof activeContainer?.inspectorSplitRatio === "number"
      ? { inspectorSplitRatio: activeContainer.inspectorSplitRatio }
      : {}),
  });

  return {
    ...state,
    activeContainerId: nextContainer.id,
    containers: [...state.containers, nextContainer],
    nextContainerNumber: state.nextContainerNumber + 1,
  };
}

export function closeSessionContainer(
  state: SessionContainerState,
  containerId: string,
): SessionContainerState {
  if (state.containers.length <= 1) {
    return state;
  }

  const removedIndex = state.containers.findIndex((container) => container.id === containerId);

  if (removedIndex === -1) {
    return state;
  }

  const removedContainer = state.containers[removedIndex];

  if (!removedContainer) {
    return state;
  }

  const nextContainers = state.containers.filter((container) => container.id !== containerId);
  const nextActiveContainerId =
    state.activeContainerId === containerId
      ? (nextContainers[Math.max(0, removedIndex - 1)]?.id ?? nextContainers[0]!.id)
      : state.activeContainerId;

  const nextOwnerById = { ...state.sessionOwnerById };
  const nextSummaryById = { ...state.sessionSummaryById };
  const nextEncryptedTunnelById = { ...state.encryptedTunnelById };
  const nextEncryptedOwnerById = { ...state.encryptedTunnelOwnerById };
  const closedSessionIds = new Set(state.closedSessionIds);

  for (const sessionId of removedContainer.sessionIds) {
    if (!sessionId.startsWith("pending-")) closedSessionIds.add(sessionId);
    delete nextOwnerById[sessionId];
    delete nextSummaryById[sessionId];
  }
  for (const [tunnelId, ownerId] of Object.entries(nextEncryptedOwnerById)) {
    if (ownerId !== containerId) {
      continue;
    }
    delete nextEncryptedOwnerById[tunnelId];
    delete nextEncryptedTunnelById[tunnelId];
  }

  return {
    ...state,
    activeContainerId: nextActiveContainerId,
    closedSessionIds,
    containers: nextContainers,
    encryptedTunnelById: nextEncryptedTunnelById,
    encryptedTunnelOwnerById: nextEncryptedOwnerById,
    sessionOwnerById: nextOwnerById,
    sessionSummaryById: nextSummaryById,
  };
}

export function setActiveSessionContainer(
  state: SessionContainerState,
  containerId: string,
): SessionContainerState {
  if (!state.containers.some((container) => container.id === containerId)) {
    return state;
  }

  return {
    ...state,
    activeContainerId: containerId,
  };
}

export function updateActiveSessionContainer(
  state: SessionContainerState,
  updater: (container: SessionContainer) => SessionContainer,
): SessionContainerState {
  return updateSessionContainerById(state, state.activeContainerId, updater);
}

export function seedSessionContainers(
  state: SessionContainerState,
  sessions: SessionSummary[],
): SessionContainerState {
  sessions = sessions.filter(({ id }) => !state.closedSessionIds.has(id));
  const nextSummaryById = Object.fromEntries(sessions.map((session) => [session.id, session]));
  const nextOwnerById = Object.fromEntries(
    sessions.map((session) => [session.id, state.activeContainerId]),
  );
  const sessionIds = sessions.map((session) => session.id);

  return {
    ...state,
    containers: state.containers.map((container) => {
      if (container.id !== state.activeContainerId) {
        return container;
      }

      const isSelectedSessionValid = container.selectedSessionId
        ? sessionIds.includes(container.selectedSessionId)
        : false;

      const next = {
        ...container,
        sessionIds,
        listOptions: retainListOptions(container.listOptions, sessionIds),
      };
      if (!isSelectedSessionValid) {
        delete next.selectedSessionId;
      }
      return next;
    }),
    hydrated: true,
    sessionOwnerById: nextOwnerById,
    sessionSummaryById: nextSummaryById,
  };
}

/** Hide the old rows during SQLite deletion. Retain the tabs so additions
 * during a clear cannot collide with a reused container id. */
export function hideSessionRowsForClear(
  state: SessionContainerState,
  retained: ReadonlySet<string> = new Set(),
): SessionContainerState {
  const sessionOwnerById: SessionContainerState["sessionOwnerById"] = {};
  const sessionSummaryById: SessionContainerState["sessionSummaryById"] = {};
  for (const id of retained) {
    const owner = state.sessionOwnerById[id];
    const summary = state.sessionSummaryById[id];
    if (owner && summary) {
      sessionOwnerById[id] = owner;
      sessionSummaryById[id] = summary;
    }
  }
  return {
    ...state,
    hydrated: true,
    closedSessionIds: new Set([...retained].filter((id) => state.closedSessionIds.has(id))),
    containers: state.containers.map((container) => {
      const ids = container.sessionIds.filter((id) => retained.has(id));
      const next = buildContainerWithSelection(container, ids);
      if (!next.selectedSessionId || !retained.has(next.selectedSessionId))
        delete next.selectedSessionId;
      delete next.selectedEncryptedTunnelKey;
      return next;
    }),
    sessionOwnerById,
    sessionSummaryById,
    encryptedTunnelById: {},
    encryptedTunnelOwnerById: {},
  };
}

/** Reattach surviving rows to their original tabs without replacing newer
 * captures, imports, tabs, or selections made during the failed clear. */
export function restoreSessionContainers(
  current: SessionContainerState,
  previous: SessionClearSnapshot | null,
  restored: SessionSummary[],
): SessionContainerState {
  const priorTabs = new Map(previous?.containers.map((tab) => [tab.id, tab]));
  const restoredById = new Map(restored.map((summary) => [summary.id, summary]));
  const sessionOwnerById = { ...current.sessionOwnerById };
  const sessionSummaryById = { ...current.sessionSummaryById };
  const containers = current.containers.map((container) => {
    const prior = priorTabs.get(container.id);
    if (!prior) return container;
    const restoredIds = prior.sessionIds.filter((id) => {
      const summary = restoredById.get(id);
      if (!summary || sessionOwnerById[id]) return false;
      sessionOwnerById[id] = container.id;
      sessionSummaryById[id] = summary;
      return true;
    });
    const sessionIds = [...restoredIds, ...container.sessionIds];
    const options = retainListOptions(prior.listOptions, restoredIds);
    const next = {
      ...container,
      expandedHosts: [...new Set([...prior.expandedHosts, ...container.expandedHosts])],
      sessionIds,
      listOptions: {
        sort: container.listOptions.sort,
        pinnedIds: new Set([...options.pinnedIds, ...container.listOptions.pinnedIds]),
        markedIds: new Set([...options.markedIds, ...container.listOptions.markedIds]),
      },
    };
    if (!next.selectedSessionId && !next.selectedEncryptedTunnelKey) {
      if (prior.selectedSessionId && restoredIds.includes(prior.selectedSessionId)) {
        next.selectedSessionId = prior.selectedSessionId;
      } else if (prior.selectedEncryptedTunnelKey) {
        next.selectedEncryptedTunnelKey = prior.selectedEncryptedTunnelKey;
      }
    }
    return next;
  });
  // The backend can also restore sessions still buffered at the time of clear.
  const unseen = restored.filter(({ id }) => !sessionOwnerById[id]);
  // Tunnel snapshots arrive immediately after sessions-restored. Bind them
  // back to surviving tabs instead of moving all of them to the active tab.
  const encryptedTunnelOwnerById = { ...current.encryptedTunnelOwnerById };
  const openTabs = new Set(containers.map((tab) => tab.id));
  const closedSessionIds = new Set(current.closedSessionIds);
  for (const id of previous?.closedSessionIds ?? []) {
    if (restoredById.has(id)) closedSessionIds.add(id);
  }
  for (const tab of previous?.containers ?? []) {
    if (!openTabs.has(tab.id)) {
      for (const id of tab.sessionIds) {
        if (restoredById.has(id)) closedSessionIds.add(id);
      }
    }
  }
  for (const [id, owner] of Object.entries(previous?.encryptedTunnelOwnerById ?? {})) {
    if (openTabs.has(owner)) encryptedTunnelOwnerById[id] = owner;
  }
  return upsertSessionContainerSummaries(
    {
      ...current,
      containers,
      closedSessionIds,
      encryptedTunnelOwnerById,
      sessionOwnerById,
      sessionSummaryById,
      hydrated: true,
    },
    unseen,
  );
}

/**
 * Merge a command snapshot into the store. A tunnel already bound to a
 * container keeps that owner; unseen tunnels bind to the active container.
 * Existing records win when the snapshot is older (see `mergeEncryptedTunnel`).
 */
export function seedEncryptedTunnels(
  state: SessionContainerState,
  tunnels: EncryptedTunnelSummary[],
  removedIds: ReadonlySet<string> = new Set(),
  cutoff = "",
): SessionContainerState {
  if (tunnels.length === 0) {
    return state;
  }

  const nextTunnelById = { ...state.encryptedTunnelById };
  const nextOwnerById = { ...state.encryptedTunnelOwnerById };

  for (const tunnel of tunnels) {
    if (removedIds.has(tunnel.id) || isEncryptedTunnelBeforeCutoff(tunnel, cutoff)) {
      continue;
    }
    nextTunnelById[tunnel.id] = mergeEncryptedTunnel(nextTunnelById[tunnel.id], tunnel);
    nextOwnerById[tunnel.id] = nextOwnerById[tunnel.id] ?? state.activeContainerId;
  }

  return {
    ...state,
    encryptedTunnelById: nextTunnelById,
    encryptedTunnelOwnerById: nextOwnerById,
  };
}

/**
 * Apply a live tunnel snapshot. The owner is bound on first receipt and kept
 * afterwards, so switching containers never moves traffic between containers.
 */
export function upsertEncryptedTunnelSummary(
  state: SessionContainerState,
  tunnel: EncryptedTunnelSummary,
  removedIds: ReadonlySet<string> = new Set(),
  cutoff = "",
): SessionContainerState {
  if (removedIds.has(tunnel.id) || isEncryptedTunnelBeforeCutoff(tunnel, cutoff)) {
    return state;
  }
  const existingOwner = state.encryptedTunnelOwnerById[tunnel.id];
  const ownerContainerId =
    existingOwner !== undefined &&
    state.containers.some((container) => container.id === existingOwner)
      ? existingOwner
      : state.activeContainerId;

  return {
    ...state,
    encryptedTunnelById: {
      ...state.encryptedTunnelById,
      [tunnel.id]: mergeEncryptedTunnel(state.encryptedTunnelById[tunnel.id], tunnel),
    },
    // Keep the owner map reference stable for the common progress-update path;
    // otherwise every update invalidates the derived active-tunnel cache.
    ...(ownerContainerId === existingOwner
      ? {}
      : {
          encryptedTunnelOwnerById: {
            ...state.encryptedTunnelOwnerById,
            [tunnel.id]: ownerContainerId,
          },
        }),
  };
}

/**
 * Apply one flushed batch of live tunnel snapshots with a single copy of each
 * affected map. Repeated ids in the batch merge in arrival order through
 * {@link mergeEncryptedTunnel}, preserving terminal state and monotonic byte
 * counters. The owner map copy is skipped when every tunnel keeps its owner.
 */
export function upsertEncryptedTunnelSummaries(
  state: SessionContainerState,
  tunnels: EncryptedTunnelSummary[],
  removedIds: ReadonlySet<string> = new Set(),
  cutoff = "",
): SessionContainerState {
  if (tunnels.length === 0) {
    return state;
  }

  let nextTunnelById = state.encryptedTunnelById;
  let nextOwnerById = state.encryptedTunnelOwnerById;
  let tunnelsChanged = false;
  let ownersChanged = false;

  for (const tunnel of tunnels) {
    if (removedIds.has(tunnel.id) || isEncryptedTunnelBeforeCutoff(tunnel, cutoff)) {
      continue;
    }

    const currentTunnel = nextTunnelById[tunnel.id];
    const merged = mergeEncryptedTunnel(currentTunnel, tunnel);
    if (merged !== currentTunnel) {
      if (!tunnelsChanged) {
        nextTunnelById = { ...nextTunnelById };
        tunnelsChanged = true;
      }
      nextTunnelById[tunnel.id] = merged;
    }

    const existingOwner = nextOwnerById[tunnel.id];
    const ownerContainerId =
      existingOwner !== undefined &&
      state.containers.some((container) => container.id === existingOwner)
        ? existingOwner
        : state.activeContainerId;
    if (existingOwner !== ownerContainerId) {
      if (!ownersChanged) {
        nextOwnerById = { ...nextOwnerById };
        ownersChanged = true;
      }
      nextOwnerById[tunnel.id] = ownerContainerId;
    }
  }

  if (!tunnelsChanged && !ownersChanged) {
    return state;
  }

  return {
    ...state,
    ...(tunnelsChanged ? { encryptedTunnelById: nextTunnelById } : {}),
    ...(ownersChanged ? { encryptedTunnelOwnerById: nextOwnerById } : {}),
  };
}

export function removeEncryptedTunnelSummaries(
  state: SessionContainerState,
  tunnelIds: Iterable<string>,
): SessionContainerState {
  const ids = new Set(tunnelIds);
  if (ids.size === 0) {
    return state;
  }

  const nextTunnelById = { ...state.encryptedTunnelById };
  const nextOwnerById = { ...state.encryptedTunnelOwnerById };
  let changed = false;

  for (const id of ids) {
    if (id in nextTunnelById) {
      delete nextTunnelById[id];
      changed = true;
    }
    if (id in nextOwnerById) {
      delete nextOwnerById[id];
      changed = true;
    }
  }

  if (!changed) {
    return state;
  }

  return {
    ...state,
    encryptedTunnelById: nextTunnelById,
    encryptedTunnelOwnerById: nextOwnerById,
  };
}

/** Select an Encrypted host group in the active container, clearing session selection. */
export function selectEncryptedTunnelGroup(
  state: SessionContainerState,
  groupKey: string,
): SessionContainerState {
  return updateSessionContainerById(state, state.activeContainerId, (container) => {
    const next = { ...container, selectedEncryptedTunnelKey: groupKey };
    delete next.selectedSessionId;
    return next;
  });
}

export function upsertSessionContainerSummary(
  state: SessionContainerState,
  summary: SessionSummary,
): SessionContainerState {
  return upsertSessionContainerSummaries(state, [summary]);
}

/**
 * Batch upsert: copies the lookup maps once per batch instead of once per
 * session, so a flush stays O(sessions + batch) at the 15 000-session cap.
 */
export function upsertSessionContainerSummaries(
  state: SessionContainerState,
  summaries: SessionSummary[],
): SessionContainerState {
  if (summaries.length === 0) {
    return state;
  }

  const nextOwnerById = { ...state.sessionOwnerById };
  const nextSummaryById = { ...state.sessionSummaryById };
  const knownIdsByContainer = new Map<string, Set<string>>();
  const appendedIdsByContainer = new Map<string, string[]>();

  for (const summary of summaries) {
    if (state.closedSessionIds.has(summary.id)) continue;
    const ownerContainerId = nextOwnerById[summary.id] ?? state.activeContainerId;
    nextOwnerById[summary.id] = ownerContainerId;
    nextSummaryById[summary.id] = summary;

    let knownIds = knownIdsByContainer.get(ownerContainerId);
    if (!knownIds) {
      knownIds = new Set(getSessionContainerById(state, ownerContainerId)?.sessionIds);
      knownIdsByContainer.set(ownerContainerId, knownIds);
    }
    if (knownIds.has(summary.id)) {
      continue;
    }
    knownIds.add(summary.id);
    const appendedIds = appendedIdsByContainer.get(ownerContainerId) ?? [];
    appendedIds.push(summary.id);
    appendedIdsByContainer.set(ownerContainerId, appendedIds);
  }

  let nextState: SessionContainerState = {
    ...state,
    sessionOwnerById: nextOwnerById,
    sessionSummaryById: nextSummaryById,
  };
  for (const [containerId, appendedIds] of appendedIdsByContainer) {
    nextState = updateSessionContainerById(nextState, containerId, (container) => ({
      ...container,
      sessionIds: [...container.sessionIds, ...appendedIds],
    }));
  }
  return nextState;
}

export function removeSessionContainerSummary(
  state: SessionContainerState,
  sessionId: string,
): SessionContainerState {
  return removeSessionContainerSummaries(state, [sessionId]);
}

/** Batch remove with the same selection fallback as a run of single removes. */
export function removeSessionContainerSummaries(
  state: SessionContainerState,
  sessionIds: string[],
): SessionContainerState {
  const nextOwnerById = { ...state.sessionOwnerById };
  const nextSummaryById = { ...state.sessionSummaryById };
  const removedIdsByContainer = new Map<string, Set<string>>();
  let closedSessionIds: Set<string> | undefined;

  for (const sessionId of sessionIds) {
    if (state.closedSessionIds.has(sessionId)) {
      closedSessionIds ??= new Set(state.closedSessionIds);
      closedSessionIds.delete(sessionId);
    }
    const ownerContainerId = state.sessionOwnerById[sessionId];
    delete nextOwnerById[sessionId];
    delete nextSummaryById[sessionId];
    if (!ownerContainerId) {
      continue;
    }
    const removedIds = removedIdsByContainer.get(ownerContainerId) ?? new Set<string>();
    removedIds.add(sessionId);
    removedIdsByContainer.set(ownerContainerId, removedIds);
  }

  let nextState: SessionContainerState = {
    ...state,
    closedSessionIds: closedSessionIds ?? state.closedSessionIds,
    sessionOwnerById: nextOwnerById,
    sessionSummaryById: nextSummaryById,
  };
  for (const [containerId, removedIds] of removedIdsByContainer) {
    nextState = updateSessionContainerById(nextState, containerId, (container) => {
      const nextSessionIds = container.sessionIds.filter((id) => !removedIds.has(id));

      if (nextSessionIds.length === container.sessionIds.length) {
        return container;
      }

      const nextSelectedSessionId =
        container.selectedSessionId && removedIds.has(container.selectedSessionId)
          ? findNearestRemainingSessionId(
              container.sessionIds,
              removedIds,
              container.selectedSessionId,
            )
          : container.selectedSessionId;

      const nextContainer = buildContainerWithSelection(
        container,
        nextSessionIds,
        nextSelectedSessionId,
      );
      // Nothing left to fall back to: drop the selection instead of keeping a
      // removed id, so batch and one-by-one removal end in the same state.
      if (!nextSelectedSessionId) {
        delete nextContainer.selectedSessionId;
      }
      return nextContainer;
    });
  }
  return nextState;
}

export function clearActiveSessionContainer(state: SessionContainerState): SessionContainerState {
  const activeContainer = getSessionContainerById(state, state.activeContainerId);

  if (!activeContainer) {
    return state;
  }

  const nextOwnerById = { ...state.sessionOwnerById };
  const nextSummaryById = { ...state.sessionSummaryById };

  for (const sessionId of activeContainer.sessionIds) {
    delete nextOwnerById[sessionId];
    delete nextSummaryById[sessionId];
  }

  return updateSessionContainerById(
    {
      ...state,
      sessionOwnerById: nextOwnerById,
      sessionSummaryById: nextSummaryById,
    },
    state.activeContainerId,
    (container) =>
      buildContainerWithSelection(
        {
          ...container,
          expandedHosts: [],
          searchValue: "",
        },
        [],
      ),
  );
}

export function clearOtherSessionsInActiveContainer(
  state: SessionContainerState,
  keepSessionId: string,
): SessionContainerState {
  const activeContainer = getSessionContainerById(state, state.activeContainerId);

  if (!activeContainer || !activeContainer.sessionIds.includes(keepSessionId)) {
    return state;
  }

  const nextOwnerById = { ...state.sessionOwnerById };
  const nextSummaryById = { ...state.sessionSummaryById };

  for (const sessionId of activeContainer.sessionIds) {
    if (sessionId === keepSessionId) {
      continue;
    }

    delete nextOwnerById[sessionId];
    delete nextSummaryById[sessionId];
  }

  return updateSessionContainerById(
    {
      ...state,
      sessionOwnerById: nextOwnerById,
      sessionSummaryById: nextSummaryById,
    },
    state.activeContainerId,
    (container) => buildContainerWithSelection(container, [keepSessionId], keepSessionId),
  );
}

export function getSessionContainerById(
  state: SessionContainerState,
  containerId: string,
): SessionContainer | undefined {
  return state.containers.find((container) => container.id === containerId);
}

function createSessionContainer({
  expandedHosts = [],
  inspectorSplitRatio = DEFAULT_REQUEST_SPLIT_RATIO,
  labelNumber,
  requestCollapsed = false,
  requestTab = "query",
  responseTab = "overview",
  selectedSessionId,
}: CreateSessionContainerOptions): SessionContainer {
  return {
    expandedHosts,
    id: `session-container-${labelNumber}`,
    inspectorSplitRatio,
    labelNumber,
    listOptions: { sort: "capture", pinnedIds: new Set(), markedIds: new Set() },
    requestCollapsed,
    requestTab,
    responseTab,
    searchValue: "",
    sessionIds: [],
    ...(selectedSessionId ? { selectedSessionId } : {}),
  };
}

function updateSessionContainerById(
  state: SessionContainerState,
  containerId: string,
  updater: (container: SessionContainer) => SessionContainer,
): SessionContainerState {
  let hasUpdated = false;

  const nextContainers = state.containers.map((container) => {
    if (container.id !== containerId) {
      return container;
    }

    hasUpdated = true;
    const updated = updater(container);
    // Session selection and Encrypted selection are mutually exclusive.
    // Enforce that invariant for every caller (import, repeat, menu actions),
    // not only the two primary click handlers.
    if (!updated.selectedSessionId || !updated.selectedEncryptedTunnelKey) {
      return updated;
    }
    const next = { ...updated };
    delete next.selectedEncryptedTunnelKey;
    return next;
  });

  if (!hasUpdated) {
    return state;
  }

  return {
    ...state,
    containers: nextContainers,
  };
}

function buildContainerWithSelection(
  container: Omit<SessionContainer, "selectedSessionId" | "sessionIds"> & {
    selectedSessionId?: string;
    sessionIds: string[];
  },
  sessionIds: string[],
  selectedSessionId?: string,
): SessionContainer {
  return {
    ...container,
    listOptions: retainListOptions(container.listOptions, sessionIds),
    sessionIds,
    ...(selectedSessionId ? { selectedSessionId } : {}),
  };
}

/** First remaining id after the removed selection, else the last one before it. */
function findNearestRemainingSessionId(
  sessionIds: string[],
  removedIds: Set<string>,
  selectedSessionId: string,
): string | undefined {
  const selectedIndex = sessionIds.indexOf(selectedSessionId);
  const after = sessionIds.slice(selectedIndex + 1).find((id) => !removedIds.has(id));
  return (
    after ?? [...sessionIds.slice(0, selectedIndex)].reverse().find((id) => !removedIds.has(id))
  );
}
