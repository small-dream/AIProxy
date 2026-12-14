import type { EncryptedTunnelSummary, SessionSummary } from "@aiproxy/shared-types";

import {
  DEFAULT_REQUEST_SPLIT_RATIO,
  type RequestInspectorTab,
  type ResponseInspectorTab,
} from "./components/session-inspector.helpers";
import { isEncryptedTunnelBeforeCutoff, mergeEncryptedTunnel } from "./encrypted-tunnels.helpers";

export type SessionContainer = {
  expandedHosts: string[];
  id: string;
  inspectorSplitRatio: number;
  labelNumber: number;
  requestCollapsed: boolean;
  requestTab: RequestInspectorTab;
  responseTab: ResponseInspectorTab;
  searchValue: string;
  /** Selected Encrypted host group key (`host:port`); exclusive with session selection. */
  selectedEncryptedTunnelKey?: string;
  selectedSessionId?: string;
  sessionIds: string[];
};

export type SessionContainerState = {
  activeContainerId: string;
  containers: SessionContainer[];
  /** Blind-relayed tunnels by connection id; owner is the first container that saw it. */
  encryptedTunnelById: Record<string, EncryptedTunnelSummary>;
  encryptedTunnelOwnerById: Record<string, string>;
  hydrated: boolean;
  nextContainerNumber: number;
  sessionOwnerById: Record<string, string>;
  sessionSummaryById: Record<string, SessionSummary>;
};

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

  for (const sessionId of removedContainer.sessionIds) {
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

      const next = { ...container, sessionIds };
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
  const ownerContainerId = state.sessionOwnerById[summary.id] ?? state.activeContainerId;
  const nextSummaryById = {
    ...state.sessionSummaryById,
    [summary.id]: summary,
  };

  const nextState = {
    ...state,
    sessionOwnerById: {
      ...state.sessionOwnerById,
      [summary.id]: ownerContainerId,
    },
    sessionSummaryById: nextSummaryById,
  };

  return updateSessionContainerById(nextState, ownerContainerId, (container) => {
    if (container.sessionIds.includes(summary.id)) {
      return container;
    }

    return {
      ...container,
      sessionIds: [...container.sessionIds, summary.id],
    };
  });
}

export function removeSessionContainerSummary(
  state: SessionContainerState,
  sessionId: string,
): SessionContainerState {
  const ownerContainerId = state.sessionOwnerById[sessionId];
  const nextOwnerById = { ...state.sessionOwnerById };
  const nextSummaryById = { ...state.sessionSummaryById };

  delete nextOwnerById[sessionId];
  delete nextSummaryById[sessionId];

  if (!ownerContainerId) {
    return {
      ...state,
      sessionOwnerById: nextOwnerById,
      sessionSummaryById: nextSummaryById,
    };
  }

  return updateSessionContainerById(
    {
      ...state,
      sessionOwnerById: nextOwnerById,
      sessionSummaryById: nextSummaryById,
    },
    ownerContainerId,
    (container) => {
      const removedIndex = container.sessionIds.indexOf(sessionId);

      if (removedIndex === -1) {
        return container;
      }

      const nextSessionIds = container.sessionIds.filter((id) => id !== sessionId);
      const nextSelectedSessionId =
        container.selectedSessionId === sessionId
          ? nextSessionIds[Math.min(removedIndex, nextSessionIds.length - 1)]
          : container.selectedSessionId;

      return buildContainerWithSelection(container, nextSessionIds, nextSelectedSessionId);
    },
  );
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
    sessionIds,
    ...(selectedSessionId ? { selectedSessionId } : {}),
  };
}
