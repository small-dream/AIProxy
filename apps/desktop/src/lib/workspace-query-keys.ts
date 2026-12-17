/**
 * Base TanStack Query keys for workspace-scoped rules and throttling data.
 *
 * The feature hooks append the active workspace id to these prefixes so
 * switching workspaces isolates cached data. Prefix invalidation (automation
 * events, Agent control events, workspace switches) still matches every
 * workspace variant because TanStack Query matches keys by prefix.
 *
 * Kept in the shared lib layer so workspace-switch flows and feature hooks
 * can invalidate these keys without importing the rules/throttling hook
 * modules (which would create cross-feature edges and an import cycle through
 * `useActiveWorkspaceId`).
 */

export const REWRITE_RULES_QUERY_KEY = ["rewrite-rules"] as const;
export const MAP_RULES_QUERY_KEY = ["map-rules"] as const;
export const DNS_MAPPINGS_QUERY_KEY = ["dns-mappings"] as const;
export const SCRIPT_RULES_QUERY_KEY = ["script-rules"] as const;

export const THROTTLE_PROFILES_QUERY_KEY = ["throttle-profiles"] as const;
export const THROTTLE_RULES_QUERY_KEY = ["throttle-rules"] as const;
/** Process-wide runtime counters (not scoped to a workspace). */
export const THROTTLE_STATS_QUERY_KEY = ["throttle-runtime-stats"] as const;

/** Base prefixes for every workspace-scoped rules/throttling query family. */
export const WORKSPACE_SCOPED_QUERY_KEYS = [
  REWRITE_RULES_QUERY_KEY,
  MAP_RULES_QUERY_KEY,
  DNS_MAPPINGS_QUERY_KEY,
  SCRIPT_RULES_QUERY_KEY,
  THROTTLE_PROFILES_QUERY_KEY,
  THROTTLE_RULES_QUERY_KEY,
] as const;
