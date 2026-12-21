import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  coerceAppError,
  DEFAULT_PROXY_PORT,
  type EncryptedTunnelSummary,
  type ProxyStatus,
  type SessionSummary,
  type StartProxyInput,
} from "@aiproxy/shared-types";

import {
  clearSessions,
  disableSystemProxy,
  enableSystemProxy,
  getBootstrapStatus,
  startProxy,
  stopProxy,
} from "@/services/commands";
import { logDevError, logDevInfo } from "@/services/logger/dev-logger";
import { invalidateSessionsDerivedCaches } from "@/lib/session-cache";
import { SESSIONS_QUERY_KEY } from "@/features/sessions/use-sessions";
import { ENCRYPTED_TUNNELS_QUERY_KEY } from "@/features/sessions/use-encrypted-tunnels";
import {
  sessionClearBuffers,
  sessionClearRevision,
  settleSessionClear,
} from "@/features/sessions/session-cache.helpers";
import { useSessionContainerStore } from "@/features/sessions/session-container.store";
import { useSessionCompletionStore } from "@/hooks/protobuf/session-completion.store";
import { WORKSPACES_KEY } from "@/features/workspace-manager/use-workspaces";

import { isPortInUseError, readPortFromError } from "./proxy-start.helpers";
import { useProxyStartStore } from "./proxy-start.store";

// Exported so command flows that mutate proxy state (e.g. certificate removal)
// can invalidate the shared status cache.
export const PROXY_STATUS_QUERY_KEY = ["proxy-status"] as const;
const SESSION_DETAIL_QUERY_KEY = ["session-detail"] as const;

export function useProxyStatus() {
  return useQuery({
    queryFn: getBootstrapStatus,
    queryKey: PROXY_STATUS_QUERY_KEY,
    refetchInterval: 2_000,
    refetchIntervalInBackground: true,
  });
}

export function useStartProxy() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: StartProxyInput) => startProxy(input),
    onError: (error, input) => {
      logDevError("ui.proxy_status", "start_proxy_mutation_failed", {
        error,
        input,
      });
      // Surface port conflicts to the shared store so every UI surface
      // (status bar, SetupChecklistCard) reflects them consistently.
      if (isPortInUseError(error)) {
        useProxyStartStore
          .getState()
          .setPortInUse({ port: readPortFromError(error, input.port ?? DEFAULT_PROXY_PORT) });
      }
      // P1-2: a failed start/restart may have torn the previous listener down
      // and rolled the backend status back to "stopped". Refresh immediately
      // instead of waiting for the 2 s poll, so the UI never keeps showing a
      // running proxy (and an enabled system proxy) that no longer exists.
      queryClient.invalidateQueries({ queryKey: PROXY_STATUS_QUERY_KEY });
      // Recovery can also restore the OS settings and persist a disabled toggle.
      queryClient.invalidateQueries({ queryKey: WORKSPACES_KEY });
    },
    onSuccess: (status: ProxyStatus) => {
      logDevInfo("ui.proxy_status", "start_proxy_mutation_succeeded", status);
      queryClient.setQueryData(PROXY_STATUS_QUERY_KEY, status);
      queryClient.invalidateQueries({ queryKey: SESSIONS_QUERY_KEY });
      useProxyStartStore.getState().clearPortInUse();
    },
    // Settings, sessions, wizard, lifecycle and the checklist card all render
    // start failures themselves (port conflicts additionally land in the
    // shared store above).
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useStopProxy() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (workspaceId: string) => stopProxy({ workspaceId }),
    onError: (error, workspaceId) => {
      logDevError("ui.proxy_status", "stop_proxy_mutation_failed", {
        error,
        workspaceId,
      });
    },
    onSuccess: (status: ProxyStatus) => {
      logDevInfo("ui.proxy_status", "stop_proxy_mutation_succeeded", status);
      queryClient.setQueryData(PROXY_STATUS_QUERY_KEY, status);
      queryClient.invalidateQueries({ queryKey: WORKSPACES_KEY });
      queryClient.invalidateQueries({ queryKey: SESSIONS_QUERY_KEY });
    },
    // Wizard and lifecycle surfaces render this failure themselves.
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useEnableSystemProxy() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: enableSystemProxy,
    onError: (error) => {
      logDevError("ui.proxy_status", "enable_system_proxy_mutation_failed", {
        error,
      });
    },
    onSuccess: (status: ProxyStatus) => {
      logDevInfo("ui.proxy_status", "enable_system_proxy_mutation_succeeded", status);
      queryClient.setQueryData(PROXY_STATUS_QUERY_KEY, status);
      // The backend persists `system_proxy_enabled` on the workspace; refresh
      // the cached list so the next launch knows to restore the system proxy.
      queryClient.invalidateQueries({ queryKey: WORKSPACES_KEY });
    },
    // Wizard and lifecycle surfaces render this failure themselves.
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useDisableSystemProxy() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: disableSystemProxy,
    onError: (error) => {
      logDevError("ui.proxy_status", "disable_system_proxy_mutation_failed", {
        error,
      });
    },
    onSuccess: (status: ProxyStatus) => {
      logDevInfo("ui.proxy_status", "disable_system_proxy_mutation_succeeded", status);
      queryClient.setQueryData(PROXY_STATUS_QUERY_KEY, status);
      queryClient.invalidateQueries({ queryKey: WORKSPACES_KEY });
    },
    // Wizard and lifecycle surfaces render this failure themselves.
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useClearSessions() {
  const queryClient = useQueryClient();

  function finishClear(snapshot?: {
    revision: number;
    ids: Set<string>;
    tunnelIds: Set<string>;
    tabIds: string[];
  }) {
    if (!snapshot) return;
    const revision = sessionClearRevision(queryClient);
    if (revision !== snapshot.revision) {
      // A commit event normally released the snapshot already. A delayed IPC
      // result must never clear post-commit rows or settle a newer clear.
      if (revision === snapshot.revision + 1) settleSessionClear(queryClient, true);
      return;
    }

    // Browser mode (or a missed native event): only discard pre-command ids.
    invalidateSessionsDerivedCaches(queryClient);
    const { ids, tunnelIds } = snapshot;
    const buffers = sessionClearBuffers(queryClient);
    if (buffers) buffers.discard(ids, tunnelIds);
    else useSessionCompletionStore.getState().removeSessionCompletions(ids);
    queryClient.setQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY, (rows = []) =>
      rows.filter(({ id }) => !ids.has(id)),
    );
    queryClient.removeQueries({
      queryKey: SESSION_DETAIL_QUERY_KEY,
      predicate: (query) => ids.has(String(query.queryKey[1])),
    });
    const store = useSessionContainerStore.getState();
    store.removeSummaries([...ids]);
    if (tunnelIds.size) {
      store.rememberRemovedEncryptedTunnels(tunnelIds);
      store.removeEncryptedTunnels(tunnelIds);
      queryClient.setQueryData<EncryptedTunnelSummary[]>(ENCRYPTED_TUNNELS_QUERY_KEY, (rows) =>
        rows?.filter(({ id }) => !tunnelIds.has(id)),
      );
    }
    const current = useSessionContainerStore.getState();
    if (
      current.containers.length === snapshot.tabIds.length &&
      current.containers.every((tab, index) => tab.id === snapshot.tabIds[index]) &&
      !Object.keys(current.sessionSummaryById).length &&
      !Object.keys(current.encryptedTunnelById).length
    ) {
      const tab = current.containers.find(({ id }) => id === current.activeContainerId);
      current.clearSessions(tab);
    }
  }

  return useMutation({
    mutationFn: clearSessions,
    onMutate: () => {
      // The backend mirrors a clear optimistically before SQLite commits, so
      // reject pre-clear list snapshots and cached insights before the command
      // starts. A late `list_sessions` response must not repopulate the cache
      // or be seeded back into the store after the clear.
      invalidateSessionsDerivedCaches(queryClient);
      const rows = queryClient.getQueryData<SessionSummary[]>(SESSIONS_QUERY_KEY) ?? [];
      const current = useSessionContainerStore.getState();
      const ids = new Set(Object.keys(current.sessionSummaryById));
      for (const row of rows) ids.add(row.id);
      const tunnels = queryClient.getQueryData<EncryptedTunnelSummary[]>(
        ENCRYPTED_TUNNELS_QUERY_KEY,
      );
      const tunnelIds = new Set(Object.keys(current.encryptedTunnelById));
      for (const tunnel of tunnels ?? []) tunnelIds.add(tunnel.id);
      sessionClearBuffers(queryClient)?.collect(ids, tunnelIds);
      return {
        revision: sessionClearRevision(queryClient),
        ids,
        tunnelIds,
        tabIds: current.containers.map(({ id }) => id),
      };
    },
    onError: (error, _variables, snapshot) => {
      logDevError("ui.sessions", "clear_sessions_mutation_failed", {
        error,
      });
      // The database clear committed even though body cleanup reported an
      // error; mirror the partial success so stale caches cannot survive if
      // the backend event was delayed or missed.
      if (coerceAppError(error).details?.sessionsCleared === true) {
        finishClear(snapshot);
      }
    },
    onSuccess: (_data, _variables, snapshot) => {
      finishClear(snapshot);
      logDevInfo("ui.sessions", "clear_sessions_mutation_succeeded");
    },
    onSettled: (_data, _error, _variables, snapshot) => {
      snapshot?.ids.clear();
      snapshot?.tunnelIds.clear();
    },
  });
}
