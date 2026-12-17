import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { DnsMappingRule, MapRule, RewriteRule, ScriptRule } from "@aiproxy/shared-types";

import { useActiveWorkspaceId } from "@/hooks/use-active-workspace";
import {
  DNS_MAPPINGS_QUERY_KEY,
  MAP_RULES_QUERY_KEY,
  REWRITE_RULES_QUERY_KEY,
  SCRIPT_RULES_QUERY_KEY,
} from "@/lib/workspace-query-keys";
import {
  bulkUpdateRules,
  clearAgentRules,
  deleteRule,
  listDnsMappings,
  listMapRules,
  listRewriteRules,
  listScriptRules,
  saveDnsMapping,
  saveMapRule,
  saveRewriteRule,
  saveScriptRule,
} from "@/services/commands";
import type { BulkRuleType, BulkRuleUpdate } from "@/services/commands/rules";

export {
  DNS_MAPPINGS_QUERY_KEY,
  MAP_RULES_QUERY_KEY,
  REWRITE_RULES_QUERY_KEY,
  SCRIPT_RULES_QUERY_KEY,
};

/** Workspace-scoped query keys (P0-6: rules are read/written per active workspace). */
export function rewriteRulesQueryKey(workspaceId: string) {
  return [...REWRITE_RULES_QUERY_KEY, workspaceId] as const;
}

export function mapRulesQueryKey(workspaceId: string, mode?: MapRule["mode"]) {
  return [...mapRulesWorkspaceQueryKey(workspaceId), mode ?? "all"] as const;
}

/** Prefix matching every mode (local/remote/all) for one workspace. */
export function mapRulesWorkspaceQueryKey(workspaceId: string) {
  return [...MAP_RULES_QUERY_KEY, workspaceId] as const;
}

export function dnsMappingsQueryKey(workspaceId: string) {
  return [...DNS_MAPPINGS_QUERY_KEY, workspaceId] as const;
}

export function scriptRulesQueryKey(workspaceId: string) {
  return [...SCRIPT_RULES_QUERY_KEY, workspaceId] as const;
}

/**
 * Explicit caller override wins; otherwise follow the workspace the proxy is
 * currently capturing into (`proxyStatus.activeWorkspaceId`, falling back to
 * `default` while status is loading).
 */
function useResolvedWorkspaceId(workspaceId?: string): string {
  const activeWorkspaceId = useActiveWorkspaceId();
  return workspaceId ?? activeWorkspaceId;
}

export function useRewriteRules(workspaceId?: string) {
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);
  return useQuery({
    queryKey: rewriteRulesQueryKey(resolvedWorkspaceId),
    queryFn: () => listRewriteRules(resolvedWorkspaceId),
    staleTime: Infinity,
  });
}

// The rule panels render save failures inline (saveError alert), so these
// mutations opt out of the global MutationCache toast to avoid double
// reporting (P1-19). Bulk updates and rule deletion have no inline rendering
// and keep the global toast as their only failure channel.
export function useSaveRewriteRule(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    // Pin the save to the active workspace so editing a draft can never write
    // it back to the default workspace after an active-workspace switch.
    mutationFn: (input: Omit<RewriteRule, "id"> & { id?: string }) =>
      saveRewriteRule({ ...input, workspaceId: resolvedWorkspaceId }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: rewriteRulesQueryKey(resolvedWorkspaceId) });
    },
    meta: { suppressGlobalErrorNotification: true },
  });
}

/** Shared bulk patch (multi-select enable/disable + drag reorder, R5/R4b). */
export function useBulkUpdateRules(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    mutationFn: (input: { ruleType: BulkRuleType; updates: BulkRuleUpdate[] }) =>
      bulkUpdateRules(input.ruleType, input.updates, resolvedWorkspaceId),
    onSuccess: (_count, variables) => {
      // Throttle rules keep their own store/hook family and are excluded from
      // the rules-page batch UI (R5).
      if (variables.ruleType === "rewrite") {
        queryClient.invalidateQueries({ queryKey: rewriteRulesQueryKey(resolvedWorkspaceId) });
      } else if (variables.ruleType === "map") {
        queryClient.invalidateQueries({ queryKey: mapRulesWorkspaceQueryKey(resolvedWorkspaceId) });
      } else if (variables.ruleType === "dns") {
        queryClient.invalidateQueries({ queryKey: dnsMappingsQueryKey(resolvedWorkspaceId) });
      } else if (variables.ruleType === "script") {
        queryClient.invalidateQueries({ queryKey: scriptRulesQueryKey(resolvedWorkspaceId) });
      }
    },
  });
}

export function useMapRules(mode?: MapRule["mode"], workspaceId?: string) {
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);
  return useQuery({
    queryKey: mapRulesQueryKey(resolvedWorkspaceId, mode),
    queryFn: () => listMapRules({ workspaceId: resolvedWorkspaceId, ...(mode ? { mode } : {}) }),
    staleTime: Infinity,
  });
}

export function useSaveMapRule(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    mutationFn: (input: Omit<MapRule, "id"> & { id?: string }) =>
      saveMapRule({ ...input, workspaceId: resolvedWorkspaceId }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: mapRulesWorkspaceQueryKey(resolvedWorkspaceId) });
    },
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useScriptRules(workspaceId?: string) {
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);
  return useQuery({
    queryKey: scriptRulesQueryKey(resolvedWorkspaceId),
    queryFn: () => listScriptRules(resolvedWorkspaceId),
    staleTime: Infinity,
  });
}

export function useSaveScriptRule(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    mutationFn: (input: Omit<ScriptRule, "id"> & { id?: string }) =>
      saveScriptRule({ ...input, workspaceId: resolvedWorkspaceId }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: scriptRulesQueryKey(resolvedWorkspaceId) });
    },
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useDnsMappings(workspaceId?: string) {
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);
  return useQuery({
    queryKey: dnsMappingsQueryKey(resolvedWorkspaceId),
    queryFn: () => listDnsMappings({ workspaceId: resolvedWorkspaceId }),
    staleTime: Infinity,
  });
}

export function useSaveDnsMapping(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    mutationFn: (input: Omit<DnsMappingRule, "id"> & { id?: string }) =>
      saveDnsMapping({ ...input, workspaceId: resolvedWorkspaceId }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: dnsMappingsQueryKey(resolvedWorkspaceId) });
    },
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useDeleteManagedRule(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    mutationFn: (input: { ruleId: string; ruleType: "rewrite" | "map" | "dns" | "script" }) =>
      deleteRule({ ...input, workspaceId: resolvedWorkspaceId }),
    onSuccess: (_, input) => {
      if (input.ruleType === "rewrite") {
        queryClient.invalidateQueries({ queryKey: rewriteRulesQueryKey(resolvedWorkspaceId) });
        return;
      }

      if (input.ruleType === "dns") {
        queryClient.invalidateQueries({ queryKey: dnsMappingsQueryKey(resolvedWorkspaceId) });
        return;
      }

      if (input.ruleType === "script") {
        queryClient.invalidateQueries({ queryKey: scriptRulesQueryKey(resolvedWorkspaceId) });
        return;
      }

      queryClient.invalidateQueries({ queryKey: mapRulesWorkspaceQueryKey(resolvedWorkspaceId) });
    },
  });
}

export function useClearAgentRules() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: clearAgentRules,
    onSuccess: () => {
      // Agent rules are cleared globally across workspaces, so invalidate every
      // workspace-scoped rewrite/map query via their base prefixes.
      queryClient.invalidateQueries({ queryKey: REWRITE_RULES_QUERY_KEY });
      queryClient.invalidateQueries({ queryKey: MAP_RULES_QUERY_KEY });
    },
  });
}
