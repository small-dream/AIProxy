import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("./runtime", () => ({
  isTauriRuntime: vi.fn(),
  reportCommandFailure: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import {
  clearImportedSessions,
  listImportedSessionSummaries,
  upsertImportedSessions,
} from "@/features/sessions/imported-sessions.store";
import {
  advanceSessionsListGeneration,
  getSessionsListGeneration,
  isSessionsSnapshotCurrent,
  registerSessionsListTombstones,
  unregisterSessionsListTombstones,
} from "@/features/sessions/session-cache.helpers";
import { isTauriRuntime, reportCommandFailure } from "./runtime";
import {
  clearSessions,
  deleteSessions,
  deleteSessionsExcept,
  isCapturedSessionNotFoundError,
  listSessions,
} from "./sessions";

function summary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id: "session-1",
    method: "GET",
    host: "api.example.com",
    path: "/users",
    protocol: "https",
    startedAt: "2026-05-14T00:00:00.000Z",
    finishedAt: "2026-05-14T00:00:01.000Z",
    durationMs: 100,
    sizeBytes: 128,
    statusCode: 200,
    url: "https://api.example.com/users",
    ...overrides,
  };
}

function detail(overrides: Partial<SessionDetail> = {}): SessionDetail {
  const baseSummary = overrides.summary ?? summary();
  return {
    id: baseSummary.id,
    summary: baseSummary,
    cookies: [],
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    ...overrides,
  };
}

describe("isCapturedSessionNotFoundError", () => {
  it("detects structured session not found errors", () => {
    expect(
      isCapturedSessionNotFoundError({
        code: "SESSION_NOT_FOUND",
        message: "Captured session session-1 was not found.",
      }),
    ).toBe(true);
  });

  it("does not infer session not found from unstructured strings", () => {
    expect(isCapturedSessionNotFoundError("captured session session-1 was not found")).toBe(false);
  });
});

describe("deleteSessions", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    clearImportedSessions();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    clearImportedSessions();
    vi.restoreAllMocks();
  });

  it("invokes delete_sessions with the requested ids", async () => {
    await deleteSessions(["session-1", "session-2"]);

    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("delete_sessions", {
      input: { sessionIds: ["session-1", "session-2"] },
    });
  });

  it("bypasses invoke in non-Tauri runtime", async () => {
    vi.mocked(isTauriRuntime).mockReturnValue(false);

    await deleteSessions(["session-1"]);

    expect(invoke).not.toHaveBeenCalled();
  });

  it("drops matching imported sessions so a later refetch cannot resurrect them", async () => {
    upsertImportedSessions([
      detail({ id: "imported-1", summary: summary({ id: "imported-1" }) }),
      detail({ id: "imported-2", summary: summary({ id: "imported-2" }) }),
    ]);

    await deleteSessions(["imported-1"]);

    expect(listImportedSessionSummaries().map((s) => s.id)).toEqual(["imported-2"]);
  });

  it("reports and rethrows backend failures", async () => {
    const failure = { code: "DB_POISONED", message: "db lock poisoned" };
    vi.mocked(invoke).mockRejectedValueOnce(failure);

    await expect(deleteSessions(["session-1"])).rejects.toMatchObject({ code: "DB_POISONED" });
    expect(reportCommandFailure).toHaveBeenCalledWith("delete_sessions", failure);
  });

  it("keeps imported sessions when the backend fails before deleting storage", async () => {
    upsertImportedSessions([detail({ id: "imported-1", summary: summary({ id: "imported-1" }) })]);
    vi.mocked(invoke).mockRejectedValueOnce({ code: "DB_POISONED", message: "db lock poisoned" });

    await expect(deleteSessions(["imported-1"])).rejects.toMatchObject({ code: "DB_POISONED" });
    expect(listImportedSessionSummaries().map((session) => session.id)).toEqual(["imported-1"]);
  });

  it("drops imported sessions when the database was deleted but body cleanup failed", async () => {
    upsertImportedSessions([detail({ id: "imported-1", summary: summary({ id: "imported-1" }) })]);
    vi.mocked(invoke).mockRejectedValueOnce({
      code: "BODY_DELETE_FAILED",
      message: "body cleanup failed",
      details: { sessionsDeleted: true, deletedCount: 1 },
    });

    await expect(deleteSessions(["imported-1"])).rejects.toMatchObject({
      code: "BODY_DELETE_FAILED",
    });
    expect(listImportedSessionSummaries()).toEqual([]);
  });
});

describe("clearSessions", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    clearImportedSessions();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    clearImportedSessions();
    vi.restoreAllMocks();
  });

  it("clears imported sessions only after the backend clear succeeds", async () => {
    upsertImportedSessions([detail({ id: "imported-1", summary: summary({ id: "imported-1" }) })]);

    await clearSessions();

    expect(invoke).toHaveBeenCalledWith("clear_sessions", { importCutoff: expect.any(Number) });
    expect(listImportedSessionSummaries()).toEqual([]);
  });

  it.each(["clear", "clear others"])("keeps imports added while %s is pending", async (mode) => {
    upsertImportedSessions([detail({ summary: summary({ id: "before" }) })]);
    let finish!: () => void;
    vi.mocked(invoke).mockReturnValueOnce(
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
    );

    const operation = mode === "clear" ? clearSessions() : deleteSessionsExcept("captured");
    upsertImportedSessions([detail({ summary: summary({ id: "during" }) })]);
    finish();
    await operation;

    expect(listImportedSessionSummaries().map(({ id }) => id)).toEqual(["during"]);
  });

  it("keeps imported sessions when the backend clear fails before storage changes", async () => {
    upsertImportedSessions([detail({ id: "imported-1", summary: summary({ id: "imported-1" }) })]);
    vi.mocked(invoke).mockRejectedValueOnce({ code: "DB_POISONED", message: "db lock poisoned" });

    await expect(clearSessions()).rejects.toMatchObject({ code: "DB_POISONED" });
    expect(listImportedSessionSummaries().map((session) => session.id)).toEqual(["imported-1"]);
  });

  it("clears imported sessions after a committed database clear reports body errors", async () => {
    upsertImportedSessions([detail({ id: "imported-1", summary: summary({ id: "imported-1" }) })]);
    vi.mocked(invoke).mockRejectedValueOnce({
      code: "BODY_DELETE_FAILED",
      message: "body cleanup failed",
      details: { sessionsCleared: true, deletedCount: 1 },
    });

    await expect(clearSessions()).rejects.toMatchObject({ code: "BODY_DELETE_FAILED" });
    expect(listImportedSessionSummaries()).toEqual([]);
  });
});

describe("deleteSessionsExcept", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    clearImportedSessions();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    clearImportedSessions();
    vi.restoreAllMocks();
  });

  it("invokes delete_sessions_except with the kept id", async () => {
    await deleteSessionsExcept("keep-1");

    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("delete_sessions_except", {
      input: { keepSessionId: "keep-1" },
    });
  });

  it("bypasses invoke in non-Tauri runtime", async () => {
    vi.mocked(isTauriRuntime).mockReturnValue(false);

    await deleteSessionsExcept("keep-1");

    expect(invoke).not.toHaveBeenCalled();
  });

  it("keeps only the kept imported session", async () => {
    upsertImportedSessions([
      detail({ id: "keep-1", summary: summary({ id: "keep-1" }) }),
      detail({ id: "imported-2", summary: summary({ id: "imported-2" }) }),
    ]);

    await deleteSessionsExcept("keep-1");

    expect(listImportedSessionSummaries().map((s) => s.id)).toEqual(["keep-1"]);
  });

  // P2-22: imports are renderer-only, so they must survive a failed backend
  // delete — pruning before the invoke lost them for good (the backend never
  // knew about them and cannot restore them).
  it("keeps imported sessions when the backend delete fails", async () => {
    upsertImportedSessions([
      detail({ id: "keep-1", summary: summary({ id: "keep-1" }) }),
      detail({ id: "imported-2", summary: summary({ id: "imported-2" }) }),
    ]);
    vi.mocked(invoke).mockRejectedValueOnce(new Error("database is locked"));

    await expect(deleteSessionsExcept("keep-1")).rejects.toBeTruthy();

    expect(
      listImportedSessionSummaries()
        .map((s) => s.id)
        .sort(),
    ).toEqual(["imported-2", "keep-1"]);
  });

  it("keeps only the kept import after a committed delete reports body cleanup errors", async () => {
    upsertImportedSessions([
      detail({ id: "keep-1", summary: summary({ id: "keep-1" }) }),
      detail({ id: "imported-2", summary: summary({ id: "imported-2" }) }),
    ]);
    vi.mocked(invoke).mockRejectedValueOnce({
      code: "BODY_DELETE_FAILED",
      message: "body cleanup failed",
      details: { sessionsDeleted: true, deletedCount: 1 },
    });

    await expect(deleteSessionsExcept("keep-1")).rejects.toMatchObject({
      code: "BODY_DELETE_FAILED",
    });
    expect(listImportedSessionSummaries().map((s) => s.id)).toEqual(["keep-1"]);
  });
});

describe("listSessions snapshot generation", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    clearImportedSessions();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    clearImportedSessions();
    vi.restoreAllMocks();
  });

  it("discards a list response whose generation was advanced while it was in flight", async () => {
    let resolveInvoke!: (value: unknown) => void;
    vi.mocked(invoke).mockReturnValueOnce(
      new Promise((resolve) => {
        resolveInvoke = resolve;
      }),
    );

    const pending = listSessions();
    advanceSessionsListGeneration();
    resolveInvoke([summary({ id: "stale-session" })]);

    const sessions = await pending;

    expect(sessions).toEqual([]);
    expect(isSessionsSnapshotCurrent(sessions)).toBe(false);
  });

  it("marks a current list snapshot so the page may seed it", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([summary({ id: "fresh-session" })]);

    const sessions = await listSessions();

    expect(sessions.map((session) => session.id)).toEqual(["fresh-session"]);
    expect(isSessionsSnapshotCurrent(sessions)).toBe(true);
  });

  it("advances the generation when a destructive command commits", async () => {
    const beforeClear = getSessionsListGeneration();
    await clearSessions();
    const afterClear = getSessionsListGeneration();
    expect(afterClear).toBeGreaterThan(beforeClear);

    const beforeDelete = getSessionsListGeneration();
    await deleteSessions(["session-1"]);
    const afterDelete = getSessionsListGeneration();
    expect(afterDelete).toBeGreaterThan(beforeDelete);
  });

  it("filters registered eviction tombstones from the backend list snapshot", async () => {
    const tombstones = new Set(["s-evicted"]);
    registerSessionsListTombstones(tombstones);
    try {
      vi.mocked(invoke).mockResolvedValueOnce([
        summary({ id: "s-evicted" }),
        summary({ id: "s-keep" }),
      ]);

      const sessions = await listSessions();

      expect(sessions.map((session) => session.id)).toEqual(["s-keep"]);
      expect(isSessionsSnapshotCurrent(sessions)).toBe(true);
    } finally {
      unregisterSessionsListTombstones(tombstones);
    }
  });
});
