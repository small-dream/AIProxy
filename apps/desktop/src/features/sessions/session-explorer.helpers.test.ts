import type { SessionSummary } from "@aiproxy/shared-types";
import { describe, expect, it } from "vitest";

import {
  buildSessionHostGroups,
  collectBranchSessions,
  collectVisibleSessionIds,
  getSessionResourceKind,
  matchesKeyword,
  reconcileExpandedKeys,
  resolveSessionHostUrl,
} from "./session-explorer.helpers";

function createSessionSummary(overrides: Partial<SessionSummary>): SessionSummary {
  return {
    durationMs: 42,
    finishedAt: "2026-04-11T10:00:03.000Z",
    host: "example.com",
    id: "session-1",
    method: "GET",
    path: "/",
    protocol: "HTTP/1.1",
    sizeBytes: 512,
    startedAt: "2026-04-11T10:00:00.000Z",
    statusCode: 200,
    url: "http://example.com/",
    ...overrides,
  };
}

describe("buildSessionHostGroups", () => {
  it("orders sub-millisecond starts and keeps equivalent instants stable across offsets", () => {
    const sessions = [
      createSessionSummary({ id: "a", startedAt: "2026-04-11T10:00:00.000100Z" }),
      createSessionSummary({ id: "b", startedAt: "2026-04-11T10:00:00.000100001+00:00" }),
      createSessionSummary({ id: "c", startedAt: "2026-04-11T11:00:00.000100000+01:00" }),
    ];
    const groups = buildSessionHostGroups(sessions, "", {
      listOptions: { sort: "newest", pinnedIds: new Set(), markedIds: new Set() },
    });
    expect(collectVisibleSessionIds(groups, ["example.com"])).toEqual(["b", "a", "c"]);
  });

  it("normalizes short and extended fractions before comparing the first nine digits", () => {
    const sessions = [
      createSessionSummary({ id: "a", startedAt: "2026-04-11T11:00:00.1+01:00" }),
      createSessionSummary({ id: "b", startedAt: "2026-04-11t10:00:00.1000000012z" }),
      createSessionSummary({ id: "c", startedAt: "2026-04-11T10:00:00.100000001Z" }),
    ];
    const groups = buildSessionHostGroups(sessions, "", {
      listOptions: { sort: "newest", pinnedIds: new Set(), markedIds: new Set() },
    });
    expect(collectVisibleSessionIds(groups, ["example.com"])).toEqual(["b", "c", "a"]);
  });

  it("pins individual siblings ahead of duration sorting and marks only the chosen id", () => {
    const sessions = [
      createSessionSummary({ id: "a", path: "/v1/users", durationMs: 10 }),
      createSessionSummary({ id: "b", path: "/v1/users", durationMs: 50 }),
      createSessionSummary({ id: "c", path: "/v1/users", durationMs: 5 }),
    ];

    const groups = buildSessionHostGroups(sessions, "", {
      listOptions: { sort: "duration", pinnedIds: new Set(["c"]), markedIds: new Set(["b"]) },
    });

    expect(collectVisibleSessionIds(groups, ["example.com", "example.com::v1"])).toEqual([
      "c",
      "b",
      "a",
    ]);
    const folder = groups[0]?.tree[0];
    if (folder?.kind !== "branch") throw new Error("Missing path folder");
    expect(folder.children.map((node) => node.kind === "leaf" && Boolean(node.marked))).toEqual([
      false,
      true,
      false,
    ]);
    expect(groups[0]?.sessions.map(({ id }) => id)).toEqual(["a", "b", "c"]);
  });

  it.each([
    ["capture", ["a", "b", "c"]],
    ["newest", ["b", "a", "c"]],
    ["size", ["c", "a", "b"]],
  ] as const)("uses stable %s ordering inside the current group", (sort, expected) => {
    const sessions = [
      createSessionSummary({ id: "a" }),
      createSessionSummary({ id: "b", startedAt: "2026-04-11T10:00:05Z" }),
      createSessionSummary({ id: "c", sizeBytes: 8192 }),
    ];
    const groups = buildSessionHostGroups(sessions, "", {
      listOptions: { sort, pinnedIds: new Set(), markedIds: new Set() },
    });
    expect(collectVisibleSessionIds(groups, ["example.com"])).toEqual(expected);
  });

  it("groups sessions by host and keeps host groups in first-seen order", () => {
    const sessions = [
      createSessionSummary({
        host: "assets.example.com",
        id: "session-2",
        path: "/logo.svg",
        startedAt: "2026-04-11T10:00:01.000Z",
        url: "http://assets.example.com/logo.svg",
      }),
      createSessionSummary({
        host: "api.example.com",
        id: "session-3",
        path: "/v1/users",
        startedAt: "2026-04-11T10:00:05.000Z",
        url: "http://api.example.com/v1/users",
      }),
      createSessionSummary({
        host: "assets.example.com",
        id: "session-4",
        path: "/fonts.woff2",
        startedAt: "2026-04-11T10:00:06.000Z",
        url: "http://assets.example.com/fonts.woff2",
      }),
    ];

    const groups = buildSessionHostGroups(sessions, "");

    expect(groups.map((group) => group.host)).toEqual(["assets.example.com", "api.example.com"]);
    expect(groups[0]?.sessions.map((session) => session.id)).toEqual(["session-2", "session-4"]);
  });

  it("filters sessions by keyword", () => {
    const sessions = [
      createSessionSummary({
        host: "api.example.com",
        id: "session-5",
        path: "/users",
        statusCode: 200,
        url: "http://api.example.com/users",
      }),
      createSessionSummary({
        host: "api.example.com",
        id: "session-6",
        path: "/error",
        statusCode: 502,
        url: "http://api.example.com/error",
      }),
      createSessionSummary({
        host: "socket.example.com",
        id: "session-7",
        path: "/connect",
        protocol: "WS",
        statusCode: 101,
        url: "ws://socket.example.com/connect",
      }),
    ];

    const groups = buildSessionHostGroups(sessions, "error");

    expect(groups).toHaveLength(1);
    expect(groups[0]?.host).toBe("api.example.com");
    expect(groups[0]?.sessions.map((session) => session.id)).toEqual(["session-6"]);
  });

  it("moves non-focused hosts into a single unfocused group", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          host: "api.example.com",
          id: "session-8",
          path: "/users",
          startedAt: "2026-04-11T10:00:08.000Z",
          url: "http://api.example.com/users",
        }),
        createSessionSummary({
          host: "assets.example.com",
          id: "session-9",
          path: "/logo.svg",
          startedAt: "2026-04-11T10:00:09.000Z",
          url: "http://assets.example.com/logo.svg",
        }),
        createSessionSummary({
          host: "cdn.example.com",
          id: "session-10",
          path: "/app.js",
          startedAt: "2026-04-11T10:00:10.000Z",
          url: "http://cdn.example.com/app.js",
        }),
      ],
      "",
      {
        focusedHosts: ["api.example.com"],
        unfocusedLabel: "UnFocus",
      },
    );

    expect(groups.map((group) => group.label)).toEqual(["api.example.com", "UnFocus"]);
    expect(groups[1]).toMatchObject({
      host: null,
      key: "__unfocused__",
      kind: "aggregate",
      tree: [
        { branchType: "host", host: "assets.example.com", segmentLabel: "assets.example.com" },
        { branchType: "host", host: "cdn.example.com", segmentLabel: "cdn.example.com" },
      ],
    });
  });

  it("keeps multiple focused hosts visible before the unfocused aggregate", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          host: "api.example.com",
          id: "session-16",
          path: "/users",
          startedAt: "2026-04-11T10:00:08.000Z",
          url: "http://api.example.com/users",
        }),
        createSessionSummary({
          host: "assets.example.com",
          id: "session-17",
          path: "/logo.svg",
          startedAt: "2026-04-11T10:00:09.000Z",
          url: "http://assets.example.com/logo.svg",
        }),
        createSessionSummary({
          host: "cdn.example.com",
          id: "session-18",
          path: "/app.js",
          startedAt: "2026-04-11T10:00:10.000Z",
          url: "http://cdn.example.com/app.js",
        }),
      ],
      "",
      {
        focusedHosts: ["api.example.com", "cdn.example.com"],
        unfocusedLabel: "UnFocus",
      },
    );

    expect(groups.map((group) => group.label)).toEqual([
      "api.example.com",
      "cdn.example.com",
      "UnFocus",
    ]);
    expect(groups[2]).toMatchObject({
      host: null,
      key: "__unfocused__",
      kind: "aggregate",
      tree: [
        { branchType: "host", host: "assets.example.com", segmentLabel: "assets.example.com" },
      ],
    });
  });

  it("builds a Charles-like host path tree", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          host: "api.example.com",
          id: "session-11",
          path: "/api/users/list",
          url: "http://api.example.com/api/users/list",
        }),
        createSessionSummary({
          host: "api.example.com",
          id: "session-12",
          path: "/api/users/detail?id=1",
          startedAt: "2026-04-11T10:00:08.000Z",
          url: "http://api.example.com/api/users/detail?id=1",
        }),
        createSessionSummary({
          host: "api.example.com",
          id: "session-13",
          path: "/health",
          url: "http://api.example.com/health",
        }),
      ],
      "",
    );

    expect(groups).toHaveLength(1);
    expect(groups[0]?.tree).toMatchObject([
      {
        branchType: "path",
        kind: "branch",
        pathKey: "api",
        segmentLabel: "api",
        children: [
          {
            branchType: "path",
            kind: "branch",
            pathKey: "api/users",
            segmentLabel: "users",
            children: [
              { kind: "leaf", segmentLabel: "list", session: { id: "session-11" } },
              { kind: "leaf", segmentLabel: "detail", session: { id: "session-12" } },
            ],
          },
        ],
      },
      { kind: "leaf", segmentLabel: "health", session: { id: "session-13" } },
    ]);
  });

  it("groups single-segment directory requests with query strings under a folder branch", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          host: "api.example.com",
          id: "session-14",
          path: "/api?_method=site.track_events&_app=Android",
          url: "http://api.example.com/api?_method=site.track_events&_app=Android",
        }),
        createSessionSummary({
          host: "api.example.com",
          id: "session-15",
          path: "/api?_method=app.launch&_app=Android",
          startedAt: "2026-04-11T10:00:08.000Z",
          url: "http://api.example.com/api?_method=app.launch&_app=Android",
        }),
      ],
      "",
    );

    expect(groups[0]?.tree).toMatchObject([
      {
        branchType: "path",
        kind: "branch",
        pathKey: "api",
        segmentLabel: "api",
        children: [
          { kind: "leaf", segmentLabel: "", session: { id: "session-14" } },
          { kind: "leaf", segmentLabel: "", session: { id: "session-15" } },
        ],
      },
    ]);
  });

  it("drops stale expanded keys and keeps valid host or branch keys", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          host: "api.example.com",
          id: "session-11",
          path: "/api/users",
          url: "http://api.example.com/api/users",
        }),
      ],
      "",
    );

    expect(reconcileExpandedKeys([], groups)).toEqual([]);
    expect(
      reconcileExpandedKeys(
        ["missing.example.com", "api.example.com", "api.example.com::api"],
        groups,
      ),
    ).toEqual(["api.example.com", "api.example.com::api"]);
  });

  it("keeps the Encrypted group key only when it is currently available", () => {
    const groups = buildSessionHostGroups(
      [createSessionSummary({ host: "api.example.com", id: "session-12" })],
      "",
    );

    expect(reconcileExpandedKeys(["__encrypted__"], groups, ["__encrypted__"])).toEqual([
      "__encrypted__",
    ]);
    expect(reconcileExpandedKeys(["__encrypted__"], groups)).toEqual([]);
  });

  it("keeps an expanded unfocused host open when focused sessions appear", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          host: "assets.example.com",
          id: "session-20",
          path: "/api/users",
          url: "http://assets.example.com/api/users",
        }),
        createSessionSummary({
          host: "api.example.com",
          id: "session-21",
          path: "/focus",
          url: "http://api.example.com/focus",
        }),
      ],
      "",
      {
        focusedHosts: ["api.example.com"],
        unfocusedLabel: "UnFocus",
      },
    );

    expect(reconcileExpandedKeys(["assets.example.com"], groups)).toEqual([
      "__unfocused__",
      "__unfocused__::host:assets.example.com",
    ]);
    expect(
      reconcileExpandedKeys(["assets.example.com", "assets.example.com::api"], groups),
    ).toEqual([
      "__unfocused__",
      "__unfocused__::host:assets.example.com",
      "__unfocused__::host:assets.example.com/api",
    ]);
  });

  it("restores aggregate child expansions when focused sessions disappear", () => {
    const groups = buildSessionHostGroups(
      [
        createSessionSummary({
          host: "assets.example.com",
          id: "session-22",
          path: "/api/users",
          url: "http://assets.example.com/api/users",
        }),
      ],
      "",
      {
        focusedHosts: ["api.example.com"],
        unfocusedLabel: "UnFocus",
      },
    );

    expect(
      reconcileExpandedKeys(
        [
          "__unfocused__",
          "__unfocused__::host:assets.example.com",
          "__unfocused__::host:assets.example.com/api",
        ],
        groups,
      ),
    ).toEqual(["assets.example.com", "assets.example.com::api"]);
  });
});

describe("resolveSessionHostUrl", () => {
  it("uses the latest matching session origin and keeps the port", () => {
    const sessions = [
      createSessionSummary({
        host: "api.example.com",
        id: "legacy",
        url: "http://api.example.com:8080/legacy",
      }),
      createSessionSummary({
        host: "api.example.com",
        id: "latest",
        url: "https://api.example.com/v1/users?page=1",
      }),
    ];

    expect(resolveSessionHostUrl(sessions, "api.example.com")).toBe("https://api.example.com");
    expect(
      resolveSessionHostUrl(
        [
          createSessionSummary({
            host: "localhost",
            id: "local",
            url: "http://localhost:3000/dashboard",
          }),
        ],
        "localhost",
      ),
    ).toBe("http://localhost:3000");
  });

  it("falls back to the host when no matching session or URL is available", () => {
    expect(resolveSessionHostUrl([], "api.example.com")).toBe("api.example.com");
    expect(
      resolveSessionHostUrl(
        [
          createSessionSummary({
            host: "api.example.com",
            id: "invalid-url",
            url: "not a url",
          }),
        ],
        "api.example.com",
      ),
    ).toBe("api.example.com");
    expect(resolveSessionHostUrl([], "  ")).toBeNull();
  });
});

describe("getSessionResourceKind", () => {
  it("uses response mime type for successful requests", () => {
    expect(
      getSessionResourceKind(
        createSessionSummary({
          path: "/users",
          responseMimeType: "application/json; charset=utf-8",
          statusCode: 200,
        }),
      ),
    ).toBe("api");

    expect(
      getSessionResourceKind(
        createSessionSummary({
          path: "/app.css",
          responseMimeType: "text/css",
          statusCode: 200,
        }),
      ),
    ).toBe("css");
  });

  it("falls back to pending and warning states", () => {
    expect(getSessionResourceKind(createSessionSummary({ statusCode: 0 }))).toBe("pending");
    expect(getSessionResourceKind(createSessionSummary({ statusCode: 499 }))).toBe("cancelled");
    expect(getSessionResourceKind(createSessionSummary({ statusCode: 500 }))).toBe("warning");
  });
});

describe("matchesKeyword", () => {
  it("matches HTTP/2 sessions by httpVersion field", () => {
    const session = createSessionSummary({ protocol: "h2", httpVersion: "2" });
    expect(matchesKeyword(session, "2")).toBe(true);
    expect(matchesKeyword(session, "h2")).toBe(false);
  });
});

describe("collectBranchSessions", () => {
  it("collects every session under a folder, including nested subfolders", () => {
    const sessions = [
      createSessionSummary({
        id: "root-level",
        path: "/static/app.js",
        url: "http://example.com/static/app.js",
      }),
      createSessionSummary({
        id: "nested-a",
        path: "/static/img/logo.png",
        url: "http://example.com/static/img/logo.png",
      }),
      createSessionSummary({
        id: "nested-b",
        path: "/static/img/icons/star.svg",
        url: "http://example.com/static/img/icons/star.svg",
      }),
      createSessionSummary({
        id: "outside",
        path: "/api/users",
        url: "http://example.com/api/users",
      }),
    ];
    const [group] = buildSessionHostGroups(sessions, "");
    const staticBranch = group?.tree.find(
      (node) => node.kind === "branch" && node.segmentLabel === "static",
    );

    expect(staticBranch).toBeDefined();
    // Ordering follows the tree layout, which is not part of this contract —
    // what matters is that the whole subtree is covered and nothing outside it.
    expect(
      collectBranchSessions(staticBranch!)
        .map((session) => session.id)
        .sort(),
    ).toEqual(["nested-a", "nested-b", "root-level"]);
  });

  it("returns the single session of a leaf node", () => {
    const session = createSessionSummary({ id: "only", path: "/a.json" });
    const [group] = buildSessionHostGroups([session], "");
    const leaf = group?.tree[0];

    expect(leaf?.kind).toBe("leaf");
    expect(collectBranchSessions(leaf!)).toEqual([session]);
  });
});
