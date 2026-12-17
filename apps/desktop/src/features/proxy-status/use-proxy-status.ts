import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  coerceAppError,
  DEFAULT_PROXY_PORT,
  type ProxyStatus,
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

  return useMutation({
    mutationFn: clearSessions,
    onMutate: () => {
      // The backend mirrors a clear optimistically before SQLite commits, so
      // reject pre-clear list snapshots and cached insights before the command
      // starts. A late `list_sessions` response must not repopulate the cache
      // or be seeded back into the store after the clear.
      invalidateSessionsDerivedCaches(queryClient);
    },
    onError: (error) => {
      logDevError("ui.sessions", "clear_sessions_mutation_failed", {
        error,
      });
      // The database clear committed even though body cleanup reported an
      // error; mirror the partial success so stale caches cannot survive if
      // the backend event was delayed or missed.
      if (coerceAppError(error).details?.sessionsCleared === true) {
        invalidateSessionsDerivedCaches(queryClient);
        queryClient.setQueryData(SESSIONS_QUERY_KEY, []);
        queryClient.removeQueries({ queryKey: SESSION_DETAIL_QUERY_KEY });
      }
    },
    onSuccess: () => {
      invalidateSessionsDerivedCaches(queryClient);
      queryClient.setQueryData(SESSIONS_QUERY_KEY, []);
      queryClient.removeQueries({ queryKey: SESSION_DETAIL_QUERY_KEY });
      logDevInfo("ui.sessions", "clear_sessions_mutation_succeeded");
    },
  });
}
