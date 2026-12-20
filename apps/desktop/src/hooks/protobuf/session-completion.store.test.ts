import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";

import {
  getSessionCompletionSequence,
  useSessionCompletionStore,
} from "./session-completion.store";
import {
  useIsSessionCompleted,
  useSessionCompletion,
  useSessionCompletionSequence,
  useSessionCompletionVersion,
} from "./use-session-completion";

describe("session completion store", () => {
  beforeEach(() => {
    useSessionCompletionStore.getState().resetSessionCompletions();
  });

  it("hydrates committed historical records", () => {
    act(() => {
      useSessionCompletionStore.getState().hydrateSessionCompletions([
        { sessionId: "session-1", sequence: 2 },
        { sessionId: "session-2", sequence: 0 },
      ]);
    });

    expect(getSessionCompletionSequence("session-1")).toBe(2);
    expect(getSessionCompletionSequence("session-2")).toBe(0);
    expect(getSessionCompletionSequence("session-3")).toBeUndefined();
  });

  it("keeps only the maximum sequence per session for realtime and replayed records", () => {
    act(() => {
      useSessionCompletionStore
        .getState()
        .hydrateSessionCompletions([{ sessionId: "session-1", sequence: 3 }]);
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "session-1",
        sequence: 2,
      });
    });
    expect(getSessionCompletionSequence("session-1")).toBe(3);

    act(() => {
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "session-1",
        sequence: 5,
      });
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "session-1",
        sequence: 4,
      });
    });
    expect(getSessionCompletionSequence("session-1")).toBe(5);

    // A late-replayed historical snapshot must not lower a newer realtime value.
    act(() => {
      useSessionCompletionStore.getState().hydrateSessionCompletions([
        { sessionId: "session-1", sequence: 1 },
        { sessionId: "session-failed", sequence: 1 },
      ]);
    });
    expect(getSessionCompletionSequence("session-1")).toBe(5);
    expect(getSessionCompletionSequence("session-failed")).toBe(1);
  });

  it("ignores invalid sequences and resets cleanly for tests", () => {
    act(() => {
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "session-1",
        sequence: -1,
      });
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "",
        sequence: 1,
      });
    });
    expect(getSessionCompletionSequence("session-1")).toBeUndefined();

    act(() => {
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "session-1",
        sequence: 1,
      });
      useSessionCompletionStore.getState().resetSessionCompletions();
    });
    expect(getSessionCompletionSequence("session-1")).toBeUndefined();
  });

  it("exposes reactive hooks for completion records and versions", () => {
    const { result, rerender } = renderHook(
      ({ sessionId }: { sessionId: string | undefined }) => ({
        completed: useIsSessionCompleted(sessionId),
        record: useSessionCompletion(sessionId),
        sequence: useSessionCompletionSequence(sessionId),
        version: useSessionCompletionVersion(sessionId),
      }),
      { initialProps: { sessionId: "session-1" as string | undefined } },
    );

    expect(result.current).toEqual({
      completed: false,
      record: undefined,
      sequence: undefined,
      version: 0,
    });

    act(() => {
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "session-1",
        sequence: 0,
      });
    });
    expect(result.current).toEqual({
      completed: true,
      record: { sessionId: "session-1", sequence: 0 },
      sequence: 0,
      version: 0,
    });

    act(() => {
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "session-1",
        sequence: 2,
      });
    });
    expect(result.current.record).toEqual({ sessionId: "session-1", sequence: 2 });
    expect(result.current.version).toBe(2);

    rerender({ sessionId: undefined });
    expect(result.current.record).toBeUndefined();
    expect(result.current.completed).toBe(false);
  });
});
