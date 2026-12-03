import type { StopAgentThrottleEndpointsInput } from "@aiproxy/shared-types";
import { skipToken, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import {
  countAgentThrottleEndpoints,
  listAgentThrottleEndpoints,
  stopAgentThrottleEndpoints,
} from "@/services/commands";

export const AGENT_THROTTLE_ENDPOINTS_QUERY_KEY = ["agent-throttle-endpoints"] as const;
export const AGENT_THROTTLE_ENDPOINT_COUNT_QUERY_KEY = [
  ...AGENT_THROTTLE_ENDPOINTS_QUERY_KEY,
  "count",
] as const;
const REFRESH_INTERVAL_MS = 2_000;

export function useAgentThrottleEndpoints(workspaceId: string | undefined) {
  return useQuery({
    queryKey: [...AGENT_THROTTLE_ENDPOINTS_QUERY_KEY, "workspace", workspaceId],
    queryFn: workspaceId ? () => listAgentThrottleEndpoints(workspaceId) : skipToken,
    refetchInterval: REFRESH_INTERVAL_MS,
  });
}

export function useAgentThrottleEndpointCount(enabled: boolean) {
  return useQuery({
    queryKey: AGENT_THROTTLE_ENDPOINT_COUNT_QUERY_KEY,
    queryFn: countAgentThrottleEndpoints,
    enabled,
    refetchInterval: REFRESH_INTERVAL_MS,
  });
}

export function useStopAgentThrottleEndpoints() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: StopAgentThrottleEndpointsInput) => stopAgentThrottleEndpoints(input),
    onSuccess: (_, input) => {
      if (input.scope === "allWorkspaces") {
        queryClient.setQueryData(AGENT_THROTTLE_ENDPOINT_COUNT_QUERY_KEY, 0);
      }
      return queryClient.invalidateQueries({ queryKey: AGENT_THROTTLE_ENDPOINTS_QUERY_KEY });
    },
    meta: { suppressGlobalErrorNotification: true },
  });
}
