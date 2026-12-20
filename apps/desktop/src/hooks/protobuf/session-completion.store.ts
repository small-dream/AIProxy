import type { SessionCompletionRecord } from "@aiproxy/shared-types";
import { create } from "zustand";

/**
 * Authoritative session completion state, seeded from the committed
 * `session_completions` rows and advanced only by the `session-completed`
 * event. A summary upsert or `finishedAt` value must never be treated as
 * completion evidence.
 *
 * Sequences are monotonic per session: replayed or out-of-order records never
 * lower the stored version.
 */
type SessionCompletionStoreState = {
  sequencesBySessionId: Record<string, number>;
  recordSessionCompletion: (record: SessionCompletionRecord) => void;
  hydrateSessionCompletions: (records: readonly SessionCompletionRecord[]) => void;
  resetSessionCompletions: () => void;
};

function isValidCompletionSequence(sequence: number): boolean {
  return Number.isInteger(sequence) && sequence >= 0;
}

export const useSessionCompletionStore = create<SessionCompletionStoreState>((set) => ({
  sequencesBySessionId: {},
  recordSessionCompletion: (record) => {
    if (!record.sessionId || !isValidCompletionSequence(record.sequence)) {
      return;
    }
    set((state) => {
      const current = state.sequencesBySessionId[record.sessionId];
      if (current !== undefined && current >= record.sequence) {
        return state;
      }
      return {
        sequencesBySessionId: {
          ...state.sequencesBySessionId,
          [record.sessionId]: record.sequence,
        },
      };
    });
  },
  hydrateSessionCompletions: (records) => {
    if (records.length === 0) {
      return;
    }
    set((state) => {
      let changed = false;
      const next = { ...state.sequencesBySessionId };
      for (const record of records) {
        if (!record.sessionId || !isValidCompletionSequence(record.sequence)) {
          continue;
        }
        const current = next[record.sessionId];
        if (current === undefined || record.sequence > current) {
          next[record.sessionId] = record.sequence;
          changed = true;
        }
      }
      return changed ? { sequencesBySessionId: next } : state;
    });
  },
  resetSessionCompletions: () => {
    set({ sequencesBySessionId: {} });
  },
}));

/** Non-reactive selector usable outside React (Compare, tests, helpers). */
export function getSessionCompletionSequence(sessionId: string): number | undefined {
  return useSessionCompletionStore.getState().sequencesBySessionId[sessionId];
}

export function selectSessionCompletionSequence(
  sessionId: string | undefined,
): (state: SessionCompletionStoreState) => number | undefined {
  return (state) => (sessionId === undefined ? undefined : state.sequencesBySessionId[sessionId]);
}
