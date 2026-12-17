import type { SessionSummary } from "@aiproxy/shared-types";
import { useQuery } from "@tanstack/react-query";

import {
  filterSessionsListTombstones,
  getSessionsListGeneration,
  isSessionsListGenerationCurrent,
  markSessionsSnapshotGeneration,
} from "@/lib/session-cache";
import { listSessions } from "@/services/commands";

const SESSIONS_QUERY_KEY = ["sessions"] as const;

export { SESSIONS_QUERY_KEY };

/**
 * Query function for the session list snapshot. The command normally stamps
 * the snapshot generation, but wrapping it here also covers alternate command
 * implementations and filters eviction tombstones that arrived while the list
 * request was in flight.
 */
export async function loadSessionsListSnapshot(): Promise<SessionSummary[]> {
  const generation = getSessionsListGeneration();
  const sessions = await listSessions();
  if (!isSessionsListGenerationCurrent(generation)) {
    return markSessionsSnapshotGeneration([], generation);
  }
  return markSessionsSnapshotGeneration(filterSessionsListTombstones(sessions), generation);
}

export function useSessions() {
  return useQuery({
    queryFn: loadSessionsListSnapshot,
    queryKey: SESSIONS_QUERY_KEY,
    // The page seeds from this array and relies on the generation stamped in a
    // WeakMap. Structural sharing could swap in an older equal-content array
    // with its old generation mark, so keep the fresh snapshot reference.
    structuralSharing: false,
  });
}
