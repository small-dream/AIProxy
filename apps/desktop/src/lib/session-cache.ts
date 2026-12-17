import type { SessionSummary } from "@aiproxy/shared-types";
import type { QueryClient } from "@tanstack/react-query";

// Query-key roots shared by the cache invalidation helpers. The hooks keep
// their own exported constants with the same literal keys; keeping the roots
// here avoids a runtime import cycle between commands and session hooks.
export const SESSIONS_QUERY_KEY = ["sessions"] as const;
export const INSIGHTS_QUERY_KEY = ["insights"] as const;

// ---------------------------------------------------------------------------
// Destructive cache invalidation / list snapshot generation
// ---------------------------------------------------------------------------

/**
 * Monotonic generation for the `["sessions"]` list snapshot. Clear, delete and
 * import operations advance it so a `list_sessions` response or React snapshot
 * taken before the mutation cannot repopulate the cache or seed the store.
 */
let sessionsListGeneration = 0;
const sessionsListGenerationListeners = new Set<() => void>();

export function getSessionsListGeneration(): number {
  return sessionsListGeneration;
}

export function advanceSessionsListGeneration(): number {
  sessionsListGeneration += 1;
  for (const listener of Array.from(sessionsListGenerationListeners)) {
    listener();
  }
  return sessionsListGeneration;
}

export function isSessionsListGenerationCurrent(generation: number): boolean {
  return generation === sessionsListGeneration;
}

/** Subscribe to generation advances (used by the Sessions page seed guard). */
export function subscribeSessionsListGeneration(listener: () => void): () => void {
  sessionsListGenerationListeners.add(listener);
  return () => {
    sessionsListGenerationListeners.delete(listener);
  };
}

/**
 * Generation stamped on each list array returned by `list_sessions`. Arrays
 * written by event handlers are intentionally unmarked and treated as current;
 * page seeding only rejects an array explicitly stamped with an older
 * generation (a snapshot that started before a clear/delete/import).
 */
const sessionsSnapshotGenerationByList = new WeakMap<SessionSummary[], number>();
// The latest snapshot accepted for the current generation. Structural sharing
// can hand back an older equal-content array reference; comparing its content
// against this accepted snapshot lets that array still count as current.
let latestAcceptedSessionsSnapshot: { generation: number; sessions: SessionSummary[] } | null =
  null;

export function markSessionsSnapshotGeneration(
  sessions: SessionSummary[],
  generation = sessionsListGeneration,
): SessionSummary[] {
  sessionsSnapshotGenerationByList.set(sessions, generation);
  if (generation === sessionsListGeneration) {
    latestAcceptedSessionsSnapshot = {
      generation,
      sessions,
    };
  }
  return sessions;
}

export function isSessionsSnapshotCurrent(sessions: SessionSummary[]): boolean {
  const generation = sessionsSnapshotGenerationByList.get(sessions);
  if (generation === undefined || generation === sessionsListGeneration) {
    return true;
  }
  return matchesLatestAcceptedSessionsSnapshot(sessions);
}

/** The generation stamped on a list array, or undefined for event-written arrays. */
export function getSessionsSnapshotGeneration(sessions: SessionSummary[]): number | undefined {
  const generation = sessionsSnapshotGenerationByList.get(sessions);
  if (generation === undefined || generation === sessionsListGeneration) {
    return generation;
  }
  // A fresh response with identical content may have been folded onto this
  // older array reference by structural sharing; report the effective current
  // generation so legitimate refreshes are not dropped as stale.
  return matchesLatestAcceptedSessionsSnapshot(sessions) ? sessionsListGeneration : generation;
}

function matchesLatestAcceptedSessionsSnapshot(sessions: SessionSummary[]): boolean {
  const latest = latestAcceptedSessionsSnapshot;
  if (latest === null || latest.generation !== sessionsListGeneration) {
    return false;
  }
  if (latest.sessions === sessions) {
    return true;
  }
  return snapshotValuesEqual(latest.sessions, sessions);
}

/** Deep value equality for plain JSON-like snapshot values (no shared refs assumed). */
function snapshotValuesEqual(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) {
    return true;
  }
  if (typeof left !== "object" || typeof right !== "object" || left === null || right === null) {
    return false;
  }
  if (Array.isArray(left) !== Array.isArray(right)) {
    return false;
  }
  const leftRecord = left as Record<string, unknown>;
  const rightRecord = right as Record<string, unknown>;
  const leftKeys = Object.keys(leftRecord);
  if (leftKeys.length !== Object.keys(rightRecord).length) {
    return false;
  }
  for (const key of leftKeys) {
    if (!Object.prototype.hasOwnProperty.call(rightRecord, key)) {
      return false;
    }
    if (!snapshotValuesEqual(leftRecord[key], rightRecord[key])) {
      return false;
    }
  }
  return true;
}

/**
 * Advance the list generation first (synchronously, before any await) and
 * cancel every in-flight `["sessions"]` query so its late response can never
 * write a pre-mutation snapshot into the cache.
 */
export function beginSessionsListInvalidation(queryClient: QueryClient): number {
  const generation = advanceSessionsListGeneration();
  void queryClient.cancelQueries({ queryKey: SESSIONS_QUERY_KEY });
  return generation;
}

/**
 * Remove cached insights together with in-flight requests. Insights results are
 * keyed by the active session set, but with `keepPreviousData` a cleared set
 * would otherwise keep showing the previous backend result, and newly captured
 * sessions must never reuse statistics computed for an older set.
 */
export function invalidateInsightsCache(queryClient: QueryClient): void {
  void queryClient.cancelQueries({ queryKey: INSIGHTS_QUERY_KEY });
  queryClient.removeQueries({ queryKey: INSIGHTS_QUERY_KEY });
}

/** Clear/delete/import: reject pre-mutation list snapshots and insights cache. */
export function invalidateSessionsDerivedCaches(queryClient: QueryClient): number {
  const generation = beginSessionsListInvalidation(queryClient);
  invalidateInsightsCache(queryClient);
  return generation;
}

// ---------------------------------------------------------------------------
// Eviction tombstone filter for list snapshots
// ---------------------------------------------------------------------------

// The event hook registers its live removed-id tombstones while mounted. An
// in-flight `list_sessions` request started before a retention eviction can
// still contain the evicted id; filtering the response keeps `session-remove`
// from forcing list-generation churn while ensuring the old row cannot be
// written back or seeded.
const registeredSessionTombstoneSets = new Set<ReadonlySet<string>>();

export function registerSessionsListTombstones(tombstones: ReadonlySet<string>): void {
  registeredSessionTombstoneSets.add(tombstones);
}

export function unregisterSessionsListTombstones(tombstones: ReadonlySet<string>): void {
  registeredSessionTombstoneSets.delete(tombstones);
}

export function isSessionListTombstoned(sessionId: string): boolean {
  for (const tombstones of registeredSessionTombstoneSets) {
    if (tombstones.has(sessionId)) {
      return true;
    }
  }
  return false;
}

export function filterSessionsListTombstones(sessions: SessionSummary[]): SessionSummary[] {
  if (registeredSessionTombstoneSets.size === 0) {
    return sessions;
  }
  const filtered = sessions.filter((session) => !isSessionListTombstoned(session.id));
  if (filtered.length === sessions.length) {
    return sessions;
  }
  const generation = sessionsSnapshotGenerationByList.get(sessions);
  if (generation !== undefined) {
    sessionsSnapshotGenerationByList.set(filtered, generation);
  }
  return filtered;
}
