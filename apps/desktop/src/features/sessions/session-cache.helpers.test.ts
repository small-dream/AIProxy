import type { SessionSummary } from "@aiproxy/shared-types";
import { describe, expect, it } from "vitest";

import {
  buildPendingComposedSessionDetail,
  markTimedOutPendingSession,
  PENDING_SESSION_TIMEOUT_MS,
  upsertSessionSummaries,
  upsertSessionSummary,
} from "./session-cache.helpers";

describe("markTimedOutPendingSession", () => {
  it("marks old pending sessions as gateway timeouts", () => {
    const startedAtMs = Date.parse("2026-06-01T00:00:00.000Z");
    const session = createSessionSummary({
      durationMs: 0,
      finishedAt: "2026-06-01T00:00:00.000Z",
      startedAt: "2026-06-01T00:00:00.000Z",
      statusCode: 0,
    });

    const actual = markTimedOutPendingSession(
      session,
      startedAtMs + PENDING_SESSION_TIMEOUT_MS + 1_000,
    );

    expect(actual.statusCode).toBe(504);
    expect(actual.durationMs).toBe(PENDING_SESSION_TIMEOUT_MS + 1_000);
    expect(actual.finishedAt).toBe("2026-06-01T00:02:01.000Z");
  });

  it("leaves fresh pending sessions unchanged", () => {
    const startedAtMs = Date.parse("2026-06-01T00:00:00.000Z");
    const session = createSessionSummary({
      startedAt: "2026-06-01T00:00:00.000Z",
      statusCode: 0,
    });

    expect(markTimedOutPendingSession(session, startedAtMs + 30_000)).toBe(session);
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
