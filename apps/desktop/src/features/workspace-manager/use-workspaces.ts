import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { SslProxyingSettings, UpstreamProxySettings } from "@aiproxy/shared-types";

import {
  createWorkspace,
  listWorkspaces,
  loadWorkspace,
  updateWorkspace,
} from "@/services/commands";

import { WORKSPACE_SCOPED_QUERY_KEYS } from "@/lib/workspace-query-keys";

// Exported for cross-feature cache invalidation: enable/disable system proxy
// rewrites the persisted `system_proxy_enabled` workspace field.
export const WORKSPACES_KEY = ["workspaces"] as const;
const PROXY_STATUS_KEY = ["proxy-status"] as const;

export function useWorkspaces() {
  return useQuery({
    queryKey: WORKSPACES_KEY,
    queryFn: () => listWorkspaces(),
    staleTime: Infinity,
  });
}

export function useCreateWorkspace() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: { name: string; proxyPort: number; sslEnabled?: boolean }) =>
      createWorkspace(input),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: WORKSPACES_KEY });
    },
  });
}

export function useLoadWorkspace() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (workspaceId: string) => loadWorkspace(workspaceId),
    onSuccess: () => {
      // Switching the active workspace changes the workspace context for proxy
      // status, rules and throttling. Workspace-scoped query keys isolate the
      // cached data, and invalidating every workspace-scoped family marks
      // staleTime: Infinity rule/throttle lists stale so a previously visited
      // workspace is refetched when it becomes active again. Runtime stats are
      // process-wide (global key) and deliberately excluded.
      return Promise.all([
        queryClient.invalidateQueries({ queryKey: PROXY_STATUS_KEY }),
        ...WORKSPACE_SCOPED_QUERY_KEYS.map((queryKey) =>
          queryClient.invalidateQueries({ queryKey }),
        ),
        queryClient.invalidateQueries({ queryKey: ["throttled-session-ids"] }),
      ]);
    },
  });
}

export function useUpdateWorkspace() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: {
      workspaceId: string;
      name?: string;
      proxyPort?: number;
      sslEnabled?: boolean;
      http2Enabled?: boolean;
      /** H3: enable/disable upstream TLS verification. */
      verifyUpstreamTls?: boolean;
      /** H3: hostnames always TLS-verified (array form). */
      tlsVerifyHosts?: string[];
      /** Hostnames for which SSL decryption is disabled (privacy / pinning). */
      sslBlindHosts?: string[];
      /**
       * Upstream (chained) proxy settings. Takes effect on the next proxy
       * start/restart.
       */
      upstreamProxy?: UpstreamProxySettings;
      /**
       * Per-host SSL proxying policy. Takes effect on the next proxy
       * start/restart.
       */
      sslProxying?: SslProxyingSettings;
    }) => updateWorkspace(input),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: WORKSPACES_KEY });
    },
    // Every caller (settings sections, sessions SSL toggle, proxy lifecycle)
    // catches and surfaces the failure itself.
    meta: { suppressGlobalErrorNotification: true },
  });
}
