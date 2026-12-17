import {
  coerceAppError,
  parseRulesExportFile,
  UNSUPPORTED_RULES_VERSION_CODE,
  type RulesExportFile,
} from "@aiproxy/shared-types";
import { describe, expect, it } from "vitest";

import {
  buildImportedProfileIdMap,
  collectRulesForExport,
  planImportedThrottleImport,
  planRulesImport,
  regenerateImportedBreakpointRules,
  regenerateImportedProfiles,
  regenerateImportedRules,
  regenerateImportedThrottleRules,
} from "./rules-import-export.helpers";

function sampleExport(overrides: Partial<RulesExportFile> = {}): RulesExportFile {
  return {
    exportedAt: "2026-08-18T00:00:00.000Z",
    format: "aiproxy.rules",
    version: 1,
    rules: {
      breakpoint: [],
      dns: [],
      map: [
        {
          id: "m1",
          workspaceId: "default",
          mode: "remote",
          name: "Map",
          enabled: true,
          priority: 100,
          sourcePattern: "example.com",
          targetValue: "https://staging.example.com",
          preservePath: true,
          preserveQuery: true,
          note: "",
        },
      ],
      rewrite: [],
      script: [],
      throttle: [],
      throttleProfiles: [
        {
          id: "p1",
          workspaceId: "default",
          name: "Slow",
          enabled: true,
          preset: false,
          latencyMs: 100,
          uploadKbps: 300,
          downloadKbps: 500,
          packetLossRatio: 0,
          note: "",
        },
      ],
    },
    ...overrides,
  };
}

describe("parseRulesExportFile", () => {
  it("accepts a well-formed export", () => {
    expect(() => parseRulesExportFile(sampleExport())).not.toThrow();
  });

  it("rejects a wrong format", () => {
    expect(() =>
      parseRulesExportFile(sampleExport({ format: "other" as "aiproxy.rules" })),
    ).toThrow();
  });

  it("rejects an unsupported version", () => {
    expect(() => parseRulesExportFile(sampleExport({ version: 99 as 1 }))).toThrow();
  });

  // N-3: a recognized aiproxy.rules file with an unsupported version must
  // carry the structured code so the import UI can show version-specific
  // guidance; every other malformed input keeps the generic error.
  it("classifies an unsupported version with a structured error code (N-3)", () => {
    let thrown: unknown;
    try {
      parseRulesExportFile(sampleExport({ version: 99 as 1 }));
    } catch (error) {
      thrown = error;
    }
    expect(thrown).toBeDefined();
    const appError = coerceAppError(thrown);
    expect(appError.code).toBe(UNSUPPORTED_RULES_VERSION_CODE);
    expect(appError.details).toMatchObject({ version: 99 });
  });

  it("keeps the generic error for a wrong format (N-3)", () => {
    let thrown: unknown;
    try {
      parseRulesExportFile(sampleExport({ format: "other" as "aiproxy.rules" }));
    } catch (error) {
      thrown = error;
    }
    expect(thrown).toBeDefined();
    expect(coerceAppError(thrown).code).not.toBe(UNSUPPORTED_RULES_VERSION_CODE);
  });
});

describe("planImportedThrottleImport", () => {
  const targetProfile = {
    id: "target-profile",
    workspaceId: "default",
    name: "Target",
    enabled: false,
    preset: false,
    latencyMs: 0,
    uploadKbps: 1000,
    downloadKbps: 1000,
    packetLossRatio: 0,
    note: "",
  };
  const sourceProfile = {
    ...targetProfile,
    id: "source-profile",
    workspaceId: "ws-2",
    name: "Source",
  };
  const sourceRule = {
    id: "rule-1",
    workspaceId: "ws-2",
    name: "Rule",
    enabled: true,
    priority: 100,
    urlPattern: "*",
    methods: ["GET"],
    stage: "both" as const,
    profileId: "source-profile",
  };

  it("never creates a fresh profile id when profile import is not selected", () => {
    const plan = planImportedThrottleImport({
      profiles: [sourceProfile],
      rules: [sourceRule],
      existingProfiles: [targetProfile],
      importProfiles: false,
      workspaceId: "default",
    });
    expect(plan.profiles).toEqual([]);
    expect(plan.profileIdMap.has("source-profile")).toBe(false);
    expect(plan.rules).toEqual([]);
    expect(plan.skippedRules).toHaveLength(1);
    expect(plan.skippedRules[0]!.workspaceId).toBe("default");
  });

  it("keeps a source profile reference when the target workspace already has that profile", () => {
    const plan = planImportedThrottleImport({
      profiles: [sourceProfile],
      rules: [sourceRule],
      existingProfiles: [{ ...sourceProfile, workspaceId: "default" }],
      importProfiles: false,
      workspaceId: "ws-2",
    });
    expect(plan.profiles).toEqual([]);
    expect(plan.rules).toHaveLength(1);
    expect(plan.rules[0]!.profileId).toBe("source-profile");
    expect(plan.rules[0]!.workspaceId).toBe("ws-2");
    expect(plan.skippedRules).toEqual([]);
  });

  it("remaps both imported profile and dependent rules to the same fresh id", () => {
    const plan = planImportedThrottleImport({
      profiles: [sourceProfile],
      rules: [sourceRule],
      existingProfiles: [targetProfile],
      importProfiles: true,
      workspaceId: "default",
    });
    expect(plan.profiles).toHaveLength(1);
    expect(plan.profiles[0]!.id).not.toBe("source-profile");
    expect(plan.profiles[0]!.id).not.toBe("target-profile");
    expect(plan.profiles[0]!.workspaceId).toBe("default");
    expect(plan.profiles[0]!.enabled).toBe(false);
    expect(plan.rules).toHaveLength(1);
    expect(plan.rules[0]!.profileId).toBe(plan.profiles[0]!.id);
    expect(plan.rules[0]!.id).not.toBe("rule-1");
    expect(plan.skippedRules).toEqual([]);
  });

  it("keeps a valid target profile reference for rules even when importing other profiles", () => {
    const plan = planImportedThrottleImport({
      profiles: [sourceProfile],
      rules: [{ ...sourceRule, profileId: "target-profile" }],
      existingProfiles: [targetProfile],
      importProfiles: true,
      workspaceId: "default",
    });
    expect(plan.rules).toHaveLength(1);
    expect(plan.rules[0]!.profileId).toBe("target-profile");
    expect(plan.profiles).toHaveLength(1);
    expect(plan.profiles[0]!.id).not.toBe("source-profile");
  });
});

describe("collectRulesForExport / planRulesImport", () => {
  it("round-trips counts for each rule kind", () => {
    const file = collectRulesForExport({
      breakpoint: [],
      dns: [],
      map: [],
      rewrite: [],
      script: [],
      throttle: [],
      throttleProfiles: [],
    });
    expect(file.format).toBe("aiproxy.rules");
    expect(file.version).toBe(1);

    const plan = planRulesImport(sampleExport());
    expect(plan.counts.map).toBe(1);
    expect(plan.counts.throttleProfiles).toBe(1);
    expect(plan.counts.rewrite).toBe(0);
  });
});

describe("regenerateImportedRules", () => {
  it("replaces ids, disables rules, and pins the default workspace", () => {
    const [rule] = regenerateImportedRules(sampleExport().rules.map);
    expect(rule).toBeDefined();
    expect(rule!.id).not.toBe("m1");
    expect(rule!.enabled).toBe(false);
    expect(rule!.workspaceId).toBe("default");
  });

  it("lands imported rules in the active (non-default) workspace (P0-6)", () => {
    const [rule] = regenerateImportedRules(sampleExport().rules.map, "ws-2");
    expect(rule).toBeDefined();
    expect(rule!.workspaceId).toBe("ws-2");
  });
});

describe("regenerateImportedBreakpointRules", () => {
  it("replaces ids and disables breakpoint rules without a workspace", () => {
    const [rule] = regenerateImportedBreakpointRules([
      { id: "b1", enabled: true, urlPattern: "*", methods: [], stage: "request" },
    ]);
    expect(rule!.id).not.toBe("b1");
    expect(rule!.enabled).toBe(false);
    expect(rule!.urlPattern).toBe("*");
  });
});

describe("regenerateImportedProfiles", () => {
  it("skips target profiles and gives every other imported profile a fresh id", () => {
    const existing = [
      {
        id: "p1",
        workspaceId: "default",
        name: "Slow",
        enabled: true,
        preset: false,
        latencyMs: 100,
        uploadKbps: 300,
        downloadKbps: 500,
        packetLossRatio: 0,
        note: "",
      },
    ];
    const extra = {
      id: "p2",
      workspaceId: "default",
      name: "Fast",
      enabled: true,
      preset: false,
      latencyMs: 0,
      uploadKbps: 10000,
      downloadKbps: 20000,
      packetLossRatio: 0,
      note: "",
    };

    const added = regenerateImportedProfiles([existing[0]!, extra], existing);
    expect(added).toHaveLength(1);
    expect(added[0]!.id).not.toBe("p2");
    expect(added[0]!.id).not.toBe("p1");
    expect(added[0]!.enabled).toBe(false);
    expect(added[0]!.workspaceId).toBe("default");
  });

  it("lands imported profiles in the active (non-default) workspace (P0-6)", () => {
    const extra = {
      id: "p2",
      workspaceId: "default",
      name: "Fast",
      enabled: true,
      preset: false,
      latencyMs: 0,
      uploadKbps: 10000,
      downloadKbps: 20000,
      packetLossRatio: 0,
      note: "",
    };
    const added = regenerateImportedProfiles([extra], [], "ws-2");
    expect(added).toHaveLength(1);
    expect(added[0]!.workspaceId).toBe("ws-2");
  });

  it("remaps cross-workspace profile ids instead of moving the source row", () => {
    const targetProfile = {
      id: "target-only",
      workspaceId: "default",
      name: "Target",
      enabled: false,
      preset: false,
      latencyMs: 0,
      uploadKbps: 1000,
      downloadKbps: 1000,
      packetLossRatio: 0,
      note: "",
    };
    const sourceProfile = {
      ...targetProfile,
      id: "source-profile",
      workspaceId: "ws-2",
      name: "Source",
    };

    const idMap = buildImportedProfileIdMap([sourceProfile], [targetProfile]);
    expect(idMap.get("source-profile")).toBeDefined();
    expect(idMap.get("source-profile")).not.toBe("source-profile");
    expect(idMap.get("source-profile")).not.toBe("target-only");

    const added = regenerateImportedProfiles([sourceProfile], [targetProfile], "default", idMap);
    expect(added).toHaveLength(1);
    expect(added[0]!.id).toBe(idMap.get("source-profile"));
    expect(added[0]!.workspaceId).toBe("default");

    const [rule] = regenerateImportedThrottleRules(
      [
        {
          id: "rule-1",
          workspaceId: "ws-2",
          name: "Rule",
          enabled: true,
          priority: 100,
          urlPattern: "*",
          methods: ["GET"],
          stage: "both",
          profileId: "source-profile",
        },
      ],
      idMap,
      "default",
    );
    expect(rule).toBeDefined();
    expect(rule!.id).not.toBe("rule-1");
    expect(rule!.profileId).toBe(idMap.get("source-profile"));
    expect(rule!.workspaceId).toBe("default");
  });

  it("keeps a target-workspace profile id when that profile is already present", () => {
    const targetProfile = {
      id: "shared-id",
      workspaceId: "default",
      name: "Target",
      enabled: false,
      preset: false,
      latencyMs: 0,
      uploadKbps: 1000,
      downloadKbps: 1000,
      packetLossRatio: 0,
      note: "",
    };
    const idMap = buildImportedProfileIdMap(
      [{ ...targetProfile, workspaceId: "ws-2" }],
      [targetProfile],
    );
    expect(idMap.get("shared-id")).toBe("shared-id");
    expect(
      regenerateImportedProfiles(
        [{ ...targetProfile, workspaceId: "ws-2" }],
        [targetProfile],
        "default",
        idMap,
      ),
    ).toEqual([]);
  });
});
