import type { SessionSummary } from "@aiproxy/shared-types";
import { describe, expect, it, vi } from "vitest";

import {
  advanceSessionsListGeneration,
  buildPendingComposedSessionDetail,
  filterSessionsListTombstones,
  getSessionsListGeneration,
  getSessionsSnapshotGeneration,
  isSessionsSnapshotCurrent,
  markSessionsSnapshotGeneration,
  isPendingSession,
  isTemporarySessionId,
  pendingSessionHintAt,
  LONG_PENDING_SESSION_MS,
  registerSessionsListTombstones,
  subscribeSessionsListGeneration,
  unregisterSessionsListTombstones,
  upsertSessionSummaries,
  upsertSessionSummary,
} from "./session-cache.helpers";

describe("pending session hints", () => {
  it("keeps long-running streams pending without inventing an HTTP response", () => {
    const session = createSessionSummary({
      durationMs: 0,
      finishedAt: "2026-06-01T00:00:00.000Z",
      startedAt: "2026-06-01T00:00:00.000Z",
      statusCode: 0,
      responseMimeType: "text/event-stream",
    });

    expect(pendingSessionHintAt(session)).toBe(
      Date.parse(session.startedAt) + LONG_PENDING_SESSION_MS,
    );
    expect(session).toMatchObject({ statusCode: 0, durationMs: 0, finishedAt: session.startedAt });
    expect(isPendingSession(session)).toBe(true);
  });

  it("treats status zero with a recorded failure as terminal regardless of age", () => {
    const session = createSessionSummary({
      method: "CONNECT",
      statusCode: 0,
      failure: { origin: "upstream", kind: "connect_refused", message: "Connection refused" },
    });

    expect(isPendingSession(session)).toBe(false);
    expect(pendingSessionHintAt(session)).toBeUndefined();
  });

  it("does not schedule waiting hints for a real HTTP timeout", () => {
    expect(pendingSessionHintAt(createSessionSummary({ statusCode: 504 }))).toBeUndefined();
  });

  it("distinguishes temporary Compose and Repeat ids from imported or captured sessions", () => {
    expect(isTemporarySessionId("pending-123")).toBe(true);
    expect(isTemporarySessionId("pending-repeat-123")).toBe(true);
    expect(isTemporarySessionId("imported-har-123")).toBe(false);
    expect(isTemporarySessionId("session-123")).toBe(false);
  });
});

// P2 4.3-8: inline body sizeBytes must be a byte count — string.length counts
// UTF-16 code units and underestimates multi-byte UTF-8 payloads.
describe("buildPendingComposedSessionDetail inline body size", () => {
  it("reports the UTF-8 byte length, not the character count", () => {
    const detail = buildPendingComposedSessionDetail(
      {
        workspaceId: "ws-1",
        method: "POST",
        url: "https://api.example.com/upload",
        headers: [{ name: "Content-Type", value: "text/plain" }],
        body: "中文", // 2 code units but 6 UTF-8 bytes
      },
      "session-1",
    );

    expect(detail?.requestBody?.sizeBytes).toBe(6);
  });
});

describe("upsertSessionSummaries", () => {
  it("matches a run of single upserts, including repeated ids in one batch", () => {
    const sessions = [
      createSessionSummary({ id: "s1" }),
      createSessionSummary({ id: "s2" }),
      createSessionSummary({ id: "s3" }),
    ];
    const batch = [
      createSessionSummary({ id: "s4", statusCode: 0 }),
      createSessionSummary({ id: "s2", statusCode: 500 }),
      createSessionSummary({ id: "s5" }),
      createSessionSummary({ id: "s4", statusCode: 201 }),
      createSessionSummary({ id: "s2", statusCode: 404 }),
    ];

    expect(upsertSessionSummaries(sessions, batch)).toEqual(
      batch.reduce(upsertSessionSummary, sessions),
    );
  });

  it("returns the same array for an empty batch", () => {
    const sessions = [createSessionSummary({ id: "s1" })];

    expect(upsertSessionSummaries(sessions, [])).toBe(sessions);
  });
});

describe("sessions list snapshot generation", () => {
  it("rejects a list snapshot once a destructive operation advances the generation", () => {
    const snapshot = [createSessionSummary({ id: "stale" })];
    markSessionsSnapshotGeneration(snapshot, getSessionsListGeneration());
    expect(isSessionsSnapshotCurrent(snapshot)).toBe(true);

    advanceSessionsListGeneration();

    expect(isSessionsSnapshotCurrent(snapshot)).toBe(false);
  });

  it("treats unmarked event-written snapshots as current and marks new ones current", () => {
    const eventSnapshot = [createSessionSummary({ id: "event" })];
    expect(isSessionsSnapshotCurrent(eventSnapshot)).toBe(true);

    advanceSessionsListGeneration();
    const freshSnapshot = [createSessionSummary({ id: "fresh" })];
    markSessionsSnapshotGeneration(freshSnapshot);

    expect(isSessionsSnapshotCurrent(freshSnapshot)).toBe(true);
    expect(isSessionsSnapshotCurrent(eventSnapshot)).toBe(true);
  });

  it("accepts an older equal-content array after a fresh snapshot for the new generation", () => {
    const generationBefore = getSessionsListGeneration();
    const olderSame = [createSessionSummary({ id: "s-shared" })];
    const olderDifferent = [createSessionSummary({ id: "s-other" })];
    const olderSameIdChangedFields = [createSessionSummary({ id: "s-shared", statusCode: 500 })];
    markSessionsSnapshotGeneration(olderSame, generationBefore);
    markSessionsSnapshotGeneration(olderDifferent, generationBefore);
    markSessionsSnapshotGeneration(olderSameIdChangedFields, generationBefore);

    advanceSessionsListGeneration();
    const freshSame = [createSessionSummary({ id: "s-shared" })];
    markSessionsSnapshotGeneration(freshSame);
    const currentGeneration = getSessionsListGeneration();

    // Structural sharing can return the older array for a new equal-content
    // response; its content now matches the snapshot accepted for this gen.
    expect(getSessionsSnapshotGeneration(olderSame)).toBe(currentGeneration);
    expect(isSessionsSnapshotCurrent(olderSame)).toBe(true);
    // Older arrays with different content remain stale.
    expect(getSessionsSnapshotGeneration(olderDifferent)).toBe(generationBefore);
    expect(isSessionsSnapshotCurrent(olderDifferent)).toBe(false);
    // The same id with stale fields is not interchangeable with the new snapshot.
    expect(getSessionsSnapshotGeneration(olderSameIdChangedFields)).toBe(generationBefore);
    expect(isSessionsSnapshotCurrent(olderSameIdChangedFields)).toBe(false);
  });

  it("notifies subscribers when the generation advances and stops after unsubscribe", () => {
    const listener = vi.fn();
    const unsubscribe = subscribeSessionsListGeneration(listener);
    try {
      advanceSessionsListGeneration();
      expect(listener).toHaveBeenCalledTimes(1);
      unsubscribe();
      advanceSessionsListGeneration();
      expect(listener).toHaveBeenCalledTimes(1);
    } finally {
      unsubscribe();
    }
  });
});

describe("sessions list tombstone filtering", () => {
  it("filters registered removal tombstones and preserves the snapshot mark", () => {
    const tombstones = new Set(["s-evicted"]);
    registerSessionsListTombstones(tombstones);
    try {
      const snapshot = [
        createSessionSummary({ id: "s-evicted" }),
        createSessionSummary({ id: "s-keep" }),
      ];
      const generation = getSessionsListGeneration();
      markSessionsSnapshotGeneration(snapshot, generation);

      const filtered = filterSessionsListTombstones(snapshot);

      expect(filtered.map((session) => session.id)).toEqual(["s-keep"]);
      expect(getSessionsSnapshotGeneration(filtered)).toBe(generation);
      expect(isSessionsSnapshotCurrent(filtered)).toBe(true);
      expect(filtered).not.toBe(snapshot);
    } finally {
      unregisterSessionsListTombstones(tombstones);
    }
  });
});

function createSessionSummary(overrides: Partial<SessionSummary>): SessionSummary {
  return {
    durationMs: 42,
    finishedAt: "2026-06-01T00:00:01.000Z",
    host: "api.example.com",
    id: "session-1",
    method: "GET",
    path: "/api",
    protocol: "https",
    sizeBytes: 128,
    startedAt: "2026-06-01T00:00:00.000Z",
    statusCode: 200,
    url: "https://api.example.com/api",
    ...overrides,
  };
}
