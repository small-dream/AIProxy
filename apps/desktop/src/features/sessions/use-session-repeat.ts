import { useCallback, useSyncExternalStore } from "react";
import type { SessionSummary } from "@aiproxy/shared-types";

import type { SessionContainer } from "@/features/sessions/session-containers.helpers";
import { useSessionContainerStore } from "@/features/sessions/session-container.store";

// P1-7: Repeat triggers real (possibly non-idempotent) upstream requests. The
// in-flight lock is keyed by session id and lives at module scope so a second
// click in the same tick (before React disables the button), a remount, or a
// second hook instance can never start a duplicate repeat for the same session.
// The lock is released in a `finally` in `handleRepeatDirect`, so failures and
// cancellations always allow a retry.
const inFlightRepeatSessionIds = new Set<string>();
const pendingIdToRootSessionId = new Map<string, string>();
const repeatPendingListeners = new Set<() => void>();
let repeatPendingSnapshot: ReadonlySet<string> = new Set();

function notifyRepeatPending(): void {
  repeatPendingSnapshot = new Set(inFlightRepeatSessionIds);
  for (const listener of repeatPendingListeners) {
    listener();
  }
}

/** Acquire the per-session repeat lock. Returns false when already in flight. */
export function beginSessionRepeat(sessionId: string): boolean {
  if (inFlightRepeatSessionIds.has(sessionId)) {
    return false;
  }

  inFlightRepeatSessionIds.add(sessionId);
  notifyRepeatPending();
  return true;
}

/**
 * Associate the optimistic pending row created for a repeat with the root
 * session that owns the lock. The inspector selects the pending row while the
 * request is in flight, so repeating that row must also be blocked (and shown
 * as pending); otherwise a second click would bypass the root session lock.
 */
export function registerSessionRepeatPendingAlias(
  rootSessionId: string,
  pendingSessionId: string,
): void {
  if (!inFlightRepeatSessionIds.has(rootSessionId) || pendingSessionId === rootSessionId) {
    return;
  }

  pendingIdToRootSessionId.set(pendingSessionId, rootSessionId);
  inFlightRepeatSessionIds.add(pendingSessionId);
  notifyRepeatPending();
}

/** Release the per-session repeat lock (safe to call once per successful begin). */
export function finishSessionRepeat(sessionId: string): void {
  let changed = inFlightRepeatSessionIds.delete(sessionId);
  for (const [pendingSessionId, rootSessionId] of pendingIdToRootSessionId) {
    if (rootSessionId !== sessionId) {
      continue;
    }
    pendingIdToRootSessionId.delete(pendingSessionId);
    if (inFlightRepeatSessionIds.delete(pendingSessionId)) {
      changed = true;
    }
  }

  if (!changed) {
    return;
  }

  notifyRepeatPending();
}

export function isSessionRepeatPending(sessionId: string): boolean {
  return inFlightRepeatSessionIds.has(sessionId);
}

export function subscribeSessionRepeatPending(listener: () => void): () => void {
  repeatPendingListeners.add(listener);
  return () => {
    repeatPendingListeners.delete(listener);
  };
}

function getRepeatPendingSessionIds(): ReadonlySet<string> {
  return repeatPendingSnapshot;
}

/** Reactive set of session ids whose Repeat request is currently in flight. */
export function useSessionRepeatPendingSessionIds(): ReadonlySet<string> {
  return useSyncExternalStore(
    subscribeSessionRepeatPending,
    getRepeatPendingSessionIds,
    getRepeatPendingSessionIds,
  );
}

export interface SessionRepeatState {
  handleRepeatSession: (session: SessionSummary) => void;
  handleRepeat: () => void;
  /** Session ids whose repeat is in flight; repeated entries are ignored. */
  repeatPendingSessionIds: ReadonlySet<string>;
  isRepeatPending: (sessionId: string) => boolean;
}

export interface UseSessionRepeatParams {
  selectedSession: SessionSummary | undefined;
  /** The `handleRepeatDirect` callback from `useSessionContextActions`. */
  handleRepeatDirect: (
    session: SessionSummary,
    callbacks?: {
      onFailure?: (pendingSessionId: string) => void;
      onPending?: (summary: SessionSummary) => void;
      onSuccess?: (pendingSessionId: string, summary: SessionSummary) => void;
    },
  ) => Promise<SessionSummary | null>;
  /** A callback that updates the active container (typically aliased from the store). */
  updateContainer: (updater: (container: SessionContainer) => SessionContainer) => void;
  /** Called when the selection nonce should advance (so the inspector re-renders). */
  bumpSelectionNonce: () => void;
}

export function useSessionRepeat({
  selectedSession,
  handleRepeatDirect,
  updateContainer,
  bumpSelectionNonce,
}: UseSessionRepeatParams): SessionRepeatState {
  const store = useSessionContainerStore;
  const repeatPendingSessionIds = useSessionRepeatPendingSessionIds();
  const isRepeatPending = useCallback(
    (sessionId: string) => repeatPendingSessionIds.has(sessionId),
    [repeatPendingSessionIds],
  );

  const handleRepeatSession = useCallback(
    (session: SessionSummary) => {
      void handleRepeatDirect(session, {
        onFailure: (pendingSessionId) => {
          store.getState().removeSummary(pendingSessionId);
          updateContainer((c: SessionContainer) =>
            c.selectedSessionId === pendingSessionId ? { ...c, selectedSessionId: session.id } : c,
          );
        },
        onPending: (summary) => {
          store.getState().upsertSummary(summary);
          updateContainer((c: SessionContainer) => ({ ...c, selectedSessionId: summary.id }));
          bumpSelectionNonce();
        },
        onSuccess: (pendingSessionId, summary) => {
          store.getState().removeSummary(pendingSessionId);
          store.getState().upsertSummary(summary);
          updateContainer((c: SessionContainer) => ({ ...c, selectedSessionId: summary.id }));
          bumpSelectionNonce();
        },
      });
    },
    [handleRepeatDirect, updateContainer, bumpSelectionNonce, store],
  );

  const handleRepeat = useCallback(() => {
    if (!selectedSession) return;
    handleRepeatSession(selectedSession);
  }, [handleRepeatSession, selectedSession]);

  return { handleRepeatSession, handleRepeat, repeatPendingSessionIds, isRepeatPending };
}
