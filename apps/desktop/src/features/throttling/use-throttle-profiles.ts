import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ThrottleProfile, ThrottleRule } from "@aiproxy/shared-types";

import { useActiveWorkspaceId } from "@/hooks/use-active-workspace";
import {
  THROTTLE_PROFILES_QUERY_KEY,
  THROTTLE_RULES_QUERY_KEY,
  THROTTLE_STATS_QUERY_KEY,
} from "@/lib/workspace-query-keys";
import {
  deleteThrottleRule,
  getThrottleRuntimeStats,
  listThrottleProfiles,
  listThrottleRules,
  saveThrottleProfile,
  saveThrottleRule,
  setActiveThrottleProfile,
} from "@/services/commands";

export { THROTTLE_PROFILES_QUERY_KEY, THROTTLE_RULES_QUERY_KEY, THROTTLE_STATS_QUERY_KEY };

/** Workspace-scoped query keys (P0-6: throttling follows the active workspace). */
export function throttleProfilesQueryKey(workspaceId: string) {
  return [...THROTTLE_PROFILES_QUERY_KEY, workspaceId] as const;
}

export function throttleRulesQueryKey(workspaceId: string) {
  return [...THROTTLE_RULES_QUERY_KEY, workspaceId] as const;
}

/**
 * Runtime counters are owned by the single process-wide ThrottleManager and
 * have no workspace dimension in the command response. Keep one global cache
 * entry rather than pretending the same totals belong to each workspace.
 */
export function throttleStatsQueryKey() {
  return THROTTLE_STATS_QUERY_KEY;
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

/** Upsert one saved profile into the cached list (by id). */
function upsertById<T extends { id: string }>(list: T[], saved: T): T[] {
  const index = list.findIndex((item) => item.id === saved.id);
  if (index === -1) {
    return [...list, saved];
  }
  const next = list.slice();
  next[index] = saved;
  return next;
}

export function useThrottleProfiles(workspaceId?: string) {
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);
  return useQuery({
    queryKey: throttleProfilesQueryKey(resolvedWorkspaceId),
    queryFn: () => listThrottleProfiles(resolvedWorkspaceId),
    staleTime: Infinity,
  });
}

export function useSaveThrottleProfile(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    mutationFn: (input: Omit<ThrottleProfile, "id"> & { id?: string }) =>
      saveThrottleProfile({ ...input, workspaceId: resolvedWorkspaceId }),
    onSuccess: (saved) => {
      const targetWorkspaceId = saved.workspaceId ?? resolvedWorkspaceId;
      // N-1: write the saved profile into the cache IMMEDIATELY, before the
      // invalidate-triggered refetch lands. The editor's auto-select effect
      // guards on `profiles.some(id === selectedProfileId)`; with a stale
      // list at the moment the save succeeds, a freshly saved profile's
      // selection snapped back to the previously active profile (and a
      // further save would overwrite ITS data — the same class of bug H-1
      // fixed for handleNewProfile).
      queryClient.setQueryData<ThrottleProfile[]>(
        throttleProfilesQueryKey(targetWorkspaceId),
        (current) => (current ? upsertById(current, saved) : [saved]),
      );
      queryClient.invalidateQueries({ queryKey: throttleProfilesQueryKey(targetWorkspaceId) });
    },
    // Surfaced as the editor's profileSaveError alert.
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useSetActiveThrottleProfile(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    // P0-6: the backend scopes active-profile selection by workspaceId; omitting
    // it silently deactivated the default workspace's profile while the active
    // workspace kept its previous runtime selection.
    mutationFn: (profileId?: string) =>
      setActiveThrottleProfile({
        workspaceId: resolvedWorkspaceId,
        ...(profileId ? { profileId } : {}),
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: throttleProfilesQueryKey(resolvedWorkspaceId) });
      queryClient.invalidateQueries({ queryKey: throttleStatsQueryKey() });
    },
    // Surfaced as the page's setActiveError alert.
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useThrottleRules(workspaceId?: string) {
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);
  return useQuery({
    queryKey: throttleRulesQueryKey(resolvedWorkspaceId),
    queryFn: () => listThrottleRules(resolvedWorkspaceId),
    staleTime: Infinity,
  });
}

export function useSaveThrottleRule(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    mutationFn: (input: Omit<ThrottleRule, "id"> & { id?: string }) =>
      saveThrottleRule({ ...input, workspaceId: resolvedWorkspaceId }),
    onSuccess: (saved) => {
      const targetWorkspaceId = saved.workspaceId ?? resolvedWorkspaceId;
      // N-1: same synchronous cache write as useSaveThrottleProfile — the
      // rule editor's draft-sync effects read the rules list the instant the
      // per-mutation onSuccess runs, and invalidate alone leaves that list
      // stale for one render.
      queryClient.setQueryData<ThrottleRule[]>(
        throttleRulesQueryKey(targetWorkspaceId),
        (current) => (current ? upsertById(current, saved) : [saved]),
      );
      queryClient.invalidateQueries({ queryKey: throttleRulesQueryKey(targetWorkspaceId) });
    },
    // Surfaced as the editor's ruleSaveError alert.
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useDeleteThrottleRule(workspaceId?: string) {
  const queryClient = useQueryClient();
  const resolvedWorkspaceId = useResolvedWorkspaceId(workspaceId);

  return useMutation({
    mutationFn: (ruleId: string) => deleteThrottleRule(ruleId, resolvedWorkspaceId),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: throttleRulesQueryKey(resolvedWorkspaceId) });
    },
    // Surfaced inside the delete ConfirmDialog while it stays open on failure.
    meta: { suppressGlobalErrorNotification: true },
  });
}

export function useThrottleRuntimeStats() {
  return useQuery({
    queryKey: throttleStatsQueryKey(),
    queryFn: () => getThrottleRuntimeStats(),
    refetchInterval: 2_000,
  });
}
