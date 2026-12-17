import {
  DEFAULT_WORKSPACE_ID,
  type BreakpointRule,
  type DnsMappingRule,
  type MapRule,
  type RewriteRule,
  type RulesExportFile,
  type ScriptRule,
  type ThrottleProfile,
  type ThrottleRule,
} from "@aiproxy/shared-types";

export type RulesImportCounts = {
  breakpoint: number;
  dns: number;
  map: number;
  rewrite: number;
  script: number;
  throttle: number;
  throttleProfiles: number;
};

export function emptyImportCounts(): RulesImportCounts {
  return {
    breakpoint: 0,
    dns: 0,
    map: 0,
    rewrite: 0,
    script: 0,
    throttle: 0,
    throttleProfiles: 0,
  };
}

export type RulesImportPlan = {
  counts: RulesImportCounts;
  file: RulesExportFile;
};

export function collectRulesForExport(input: {
  breakpoint: BreakpointRule[];
  dns: DnsMappingRule[];
  map: MapRule[];
  rewrite: RewriteRule[];
  script: ScriptRule[];
  throttle: ThrottleRule[];
  throttleProfiles: ThrottleProfile[];
}): RulesExportFile {
  return {
    exportedAt: new Date().toISOString(),
    format: "aiproxy.rules",
    version: 1,
    rules: input,
  };
}

export function planRulesImport(file: RulesExportFile): RulesImportPlan {
  const counts: RulesImportCounts = {
    breakpoint: file.rules.breakpoint.length,
    dns: file.rules.dns.length,
    map: file.rules.map.length,
    rewrite: file.rules.rewrite.length,
    script: file.rules.script.length,
    throttle: file.rules.throttle.length,
    throttleProfiles: file.rules.throttleProfiles.length,
  };
  return { counts, file };
}

type RegenerableRule = {
  enabled: boolean;
  id: string;
  workspaceId: string;
};

/**
 * Imported rules get fresh ids, are disabled by default, and land in the
 * active workspace — they never overwrite existing rules or start applying
 * before the user reviews them (M6). P0-6: callers pass the workspace the
 * proxy is actually capturing into; omitting it keeps the historical default.
 */
export function regenerateImportedRules<T extends RegenerableRule>(
  rules: T[],
  workspaceId: string = DEFAULT_WORKSPACE_ID,
): T[] {
  return rules.map((rule) => ({
    ...rule,
    enabled: false,
    id: crypto.randomUUID(),
    workspaceId,
  }));
}

/**
 * Breakpoint rules have no workspaceId; they only need fresh ids + disabled.
 */
export function regenerateImportedBreakpointRules(rules: BreakpointRule[]): BreakpointRule[] {
  return rules.map((rule) => ({
    ...rule,
    enabled: false,
    id: crypto.randomUUID(),
  }));
}

/**
 * Map every imported profile's source id to the id it will have in the target
 * workspace.
 *
 * Profile ids are globally unique primary keys in SQLite. Preserving a profile
 * id that only exists in another workspace would make `save_throttle_profile`
 * move that row (and its workspace) into the import target. Only a profile
 * already present in the target workspace may keep its id (and is then skipped,
 * not overwritten); every other import gets a fresh id. Throttle rules must be
 * remapped through this table so they reference the imported profile.
 */
export function buildImportedProfileIdMap(
  profiles: ThrottleProfile[],
  existing: ThrottleProfile[],
  options: { generateForMissing?: boolean } = {},
): Map<string, string> {
  const generateForMissing = options.generateForMissing ?? true;
  const existingIds = new Set(existing.map((profile) => profile.id));
  const idMap = new Map<string, string>();
  for (const profile of profiles) {
    if (idMap.has(profile.id)) continue;
    if (existingIds.has(profile.id)) {
      idMap.set(profile.id, profile.id);
    } else if (generateForMissing) {
      idMap.set(profile.id, crypto.randomUUID());
    }
  }
  return idMap;
}

/**
 * Profiles already in the target workspace are skipped so re-importing into
 * the same workspace does not duplicate existing rows. Every other imported
 * profile is disabled and assigned the fresh id from `profileIdMap` (or a new
 * id when called without one), so a cross-workspace import never moves or
 * overwrites the source workspace's profile row.
 */
export function regenerateImportedProfiles(
  profiles: ThrottleProfile[],
  existing: ThrottleProfile[],
  workspaceId: string = DEFAULT_WORKSPACE_ID,
  profileIdMap?: ReadonlyMap<string, string>,
): ThrottleProfile[] {
  const existingIds = new Set(existing.map((profile) => profile.id));
  const idMap = profileIdMap ?? buildImportedProfileIdMap(profiles, existing);
  return profiles
    .filter((profile) => !existingIds.has(profile.id))
    .map((profile) => ({
      ...profile,
      id: idMap.get(profile.id) ?? crypto.randomUUID(),
      enabled: false,
      workspaceId,
    }));
}

/**
 * Regenerate imported throttle rules with fresh rule ids in the active
 * workspace and remap each `profileId` through the same id map used for the
 * imported profiles.
 */
export function regenerateImportedThrottleRules(
  rules: ThrottleRule[],
  profileIdMap: ReadonlyMap<string, string>,
  workspaceId: string = DEFAULT_WORKSPACE_ID,
): ThrottleRule[] {
  return regenerateImportedRules(rules, workspaceId).map((rule) => ({
    ...rule,
    profileId: profileIdMap.get(rule.profileId) ?? rule.profileId,
  }));
}

export type ImportedThrottleImportPlan = {
  /** Disabled profiles to save into the target workspace (fresh ids). */
  profiles: ThrottleProfile[];
  /** Source profile id → target id (only resolvable profiles are mapped). */
  profileIdMap: Map<string, string>;
  /** Rules whose profile reference resolves in the target workspace. */
  rules: ThrottleRule[];
  /** Rules blocked because their profile is neither imported nor in target. */
  skippedRules: ThrottleRule[];
};

/**
 * Resolve the throttle profiles/rules portion of an import for the selected
 * checkboxes without ever emitting a rule that references a missing profile:
 *
 * - A profile already present in the target workspace keeps its id and is not
 *   overwritten; existing target profiles remain valid references for rules.
 * - When profile import is selected, every other file profile gets a fresh id
 *   and the corresponding rule is remapped through that id.
 * - When profile import is NOT selected, a source profile that the target
 *   workspace does not already have cannot be referenced: the dependent rule
 *   is returned in `skippedRules` instead of being saved with a dangling id.
 */
export function planImportedThrottleImport(input: {
  profiles: ThrottleProfile[];
  rules: ThrottleRule[];
  existingProfiles: ThrottleProfile[];
  importProfiles: boolean;
  workspaceId?: string;
}): ImportedThrottleImportPlan {
  const workspaceId = input.workspaceId ?? DEFAULT_WORKSPACE_ID;
  const existingIds = new Set(input.existingProfiles.map((profile) => profile.id));
  const profileIdMap = buildImportedProfileIdMap(input.profiles, input.existingProfiles, {
    generateForMissing: input.importProfiles,
  });
  const profiles = input.importProfiles
    ? input.profiles
        .filter((profile) => !existingIds.has(profile.id))
        .map((profile) => ({
          ...profile,
          id: profileIdMap.get(profile.id) ?? crypto.randomUUID(),
          enabled: false,
          workspaceId,
        }))
    : [];
  const availableProfileIds = new Set(existingIds);
  for (const profile of profiles) {
    availableProfileIds.add(profile.id);
  }

  const rules: ThrottleRule[] = [];
  const skippedRules: ThrottleRule[] = [];
  for (const rule of regenerateImportedRules(input.rules, workspaceId)) {
    const mappedProfileId = profileIdMap.get(rule.profileId) ?? rule.profileId;
    if (!availableProfileIds.has(mappedProfileId)) {
      skippedRules.push({ ...rule, profileId: mappedProfileId });
      continue;
    }
    rules.push({ ...rule, profileId: mappedProfileId });
  }

  return { profiles, profileIdMap, rules, skippedRules };
}
