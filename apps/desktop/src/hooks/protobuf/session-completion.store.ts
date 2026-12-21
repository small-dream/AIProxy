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
  sequenceFor: (sessionId: string) => number | undefined;
  size: number;
  revision: number;
  recordSessionCompletion: (record: SessionCompletionRecord) => void;
  hydrateSessionCompletions: (records: readonly SessionCompletionRecord[]) => void;
  removeSessionCompletions: (ids: Iterable<string>) => void;
  takeSessionCompletions: (
    pending: Iterable<SessionCompletionRecord>,
  ) => ReadonlyMap<string, number>;
  resetSessionCompletions: () => void;
};

function isValidCompletionSequence(sequence: number): boolean {
  return Number.isInteger(sequence) && sequence >= 0;
}

export const useSessionCompletionStore = create<SessionCompletionStoreState>((set) => {
  // Keep the mutable index private. Consumers select a scalar sequence, never a
  // map reference; publish one revision per batch without copying every old key.
  let sequences = new Map<string, number>();
  function publish() {
    set((state) => ({ revision: state.revision + 1, size: sequences.size }));
  }

  function hydrateSessionCompletions(records: readonly SessionCompletionRecord[]) {
    let changed = false;
    for (const { sessionId, sequence } of records) {
      if (!sessionId || !isValidCompletionSequence(sequence)) continue;
      const current = sequences.get(sessionId);
      if (current === undefined || sequence > current) {
        sequences.set(sessionId, sequence);
        changed = true;
      }
    }
    if (changed) publish();
  }

  return {
    revision: 0,
    size: 0,
    sequenceFor: (id) => sequences.get(id),
    recordSessionCompletion: (record) => hydrateSessionCompletions([record]),
    hydrateSessionCompletions,
    removeSessionCompletions: (ids) => {
      let changed = false;
      for (const id of ids) {
        if (sequences.delete(id)) changed = true;
      }
      if (changed) publish();
    },
    takeSessionCompletions: (pending) => {
      const previous = sequences;
      sequences = new Map();
      if (previous.size) publish();
      for (const { sessionId, sequence } of pending) {
        if (
          sessionId &&
          isValidCompletionSequence(sequence) &&
          sequence > (previous.get(sessionId) ?? -1)
        ) {
          previous.set(sessionId, sequence);
        }
      }
      return previous;
    },
    resetSessionCompletions: () => {
      if (sequences.size === 0) return;
      sequences.clear();
      publish();
    },
  };
});

/** Non-reactive selector usable outside React (Compare, tests, helpers). */
export function getSessionCompletionSequence(sessionId: string): number | undefined {
  return useSessionCompletionStore.getState().sequenceFor(sessionId);
}

export function selectSessionCompletionSequence(
  sessionId: string | undefined,
): (state: SessionCompletionStoreState) => number | undefined {
  return (state) => (sessionId === undefined ? undefined : state.sequenceFor(sessionId));
}
