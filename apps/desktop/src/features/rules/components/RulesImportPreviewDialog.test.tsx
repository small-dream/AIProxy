import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useNotificationStore } from "@/services/notification.store";

import { RulesImportPreviewDialog } from "./RulesImportPreviewDialog";

const saveRewriteRule = vi.fn();
const setBreakpointRules = vi.fn();
const saveThrottleProfileMock = vi.hoisted(() =>
  vi.fn((input: unknown) => {
    void input;
    return Promise.resolve();
  }),
);
const saveThrottleRuleMock = vi.hoisted(() =>
  vi.fn((input: unknown) => {
    void input;
    return Promise.resolve();
  }),
);
const existingProfilesState = vi.hoisted(() => ({ current: [] as Array<Record<string, unknown>> }));
const invalidateQueriesMock = vi.hoisted(() => vi.fn(() => Promise.resolve()));

vi.mock("@/services/commands", () => ({
  saveDnsMapping: vi.fn().mockResolvedValue(undefined),
  saveMapRule: vi.fn().mockResolvedValue(undefined),
  saveRewriteRule: (rule: unknown) => saveRewriteRule(rule),
  saveScriptRule: vi.fn().mockResolvedValue(undefined),
  setBreakpointRules: (rules: unknown) => setBreakpointRules(rules),
}));

vi.mock("@/services/commands/throttling", () => ({
  saveThrottleProfile: saveThrottleProfileMock,
  saveThrottleRule: saveThrottleRuleMock,
}));

vi.mock("@/features/breakpoints/use-breakpoint-rules", () => ({
  BREAKPOINT_RULES_QUERY_KEY: ["breakpoint-rules"],
  useBreakpointRules: () => ({ data: [] }),
}));

vi.mock("@/features/throttling/use-throttle-profiles", () => ({
  useThrottleProfiles: () => ({ data: existingProfilesState.current }),
}));

vi.mock("@tanstack/react-query", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@tanstack/react-query")>();
  return {
    ...actual,
    useQueryClient: () => ({ invalidateQueries: invalidateQueriesMock }),
  };
});

// The real helpers are covered by their own unit tests. This mock mirrors the
// profile/rules plan closely enough to assert the dialog wiring (selection,
// target workspace, remapped profile ids and blocked dangling rules).
vi.mock("@/features/rules/rules-import-export.helpers", () => ({
  planRulesImport: (file: { rules: Record<string, unknown[]> }) => ({
    counts: {
      breakpoint: file.rules.breakpoint?.length ?? 0,
      dns: file.rules.dns?.length ?? 0,
      map: file.rules.map?.length ?? 0,
      rewrite: file.rules.rewrite?.length ?? 0,
      script: file.rules.script?.length ?? 0,
      throttle: file.rules.throttle?.length ?? 0,
      throttleProfiles: file.rules.throttleProfiles?.length ?? 0,
    },
    file,
  }),
  regenerateImportedBreakpointRules: (rules: unknown[]) => rules,
  regenerateImportedRules: (rules: unknown[], workspaceId: string) =>
    (rules as Array<Record<string, unknown>>).map((rule) => ({ ...rule, workspaceId })),
  planImportedThrottleImport: ({
    profiles,
    rules,
    existingProfiles,
    importProfiles,
    workspaceId,
  }: {
    profiles: Array<Record<string, unknown>>;
    rules: Array<Record<string, unknown>>;
    existingProfiles: Array<Record<string, unknown>>;
    importProfiles: boolean;
    workspaceId: string;
  }) => {
    const existingIds = new Set(existingProfiles.map((profile) => String(profile.id)));
    const profileIdMap = new Map<string, string>();
    for (const profile of profiles) {
      const id = String(profile.id);
      if (existingIds.has(id)) profileIdMap.set(id, id);
      else if (importProfiles) profileIdMap.set(id, `${id}-new`);
    }
    const plannedProfiles = importProfiles
      ? profiles
          .filter((profile) => !existingIds.has(String(profile.id)))
          .map((profile) => ({
            ...profile,
            id: profileIdMap.get(String(profile.id)),
            workspaceId,
          }))
      : [];
    const available = new Set([
      ...existingIds,
      ...plannedProfiles.map((profile) => String(profile.id)),
    ]);
    const acceptedRules: Array<Record<string, unknown>> = [];
    const skippedRules: Array<Record<string, unknown>> = [];
    for (const rule of rules) {
      const mapped = profileIdMap.get(String(rule.profileId)) ?? String(rule.profileId);
      if (available.has(mapped)) {
        acceptedRules.push({ ...rule, profileId: mapped, workspaceId });
      } else {
        skippedRules.push({ ...rule, profileId: mapped, workspaceId });
      }
    }
    return {
      profiles: plannedProfiles,
      profileIdMap,
      rules: acceptedRules,
      skippedRules,
    };
  },
}));

vi.mock("@/i18n", () => ({
  useI18n: () => ({
    t: (key: string, params?: Record<string, unknown>) =>
      params ? `${key}:${JSON.stringify(params)}` : key,
  }),
}));

const importFile = {
  exportedAt: "2026-11-01T00:00:00Z",
  format: "aiproxy.rules",
  rules: {
    breakpoint: [{ id: "bp-1" }, { id: "bp-2" }],
    dns: [],
    map: [],
    rewrite: [{ id: "rw-1" }, { id: "rw-2" }],
    script: [],
    throttle: [],
    throttleProfiles: [],
  },
  version: 1,
} as never;

const throttleImportFile = {
  exportedAt: "2026-11-01T00:00:00Z",
  format: "aiproxy.rules",
  rules: {
    breakpoint: [],
    dns: [],
    map: [],
    rewrite: [],
    script: [],
    throttle: [
      {
        id: "rule-1",
        workspaceId: "ws-2",
        profileId: "source-p",
        name: "Slow API",
        enabled: true,
        priority: 100,
        urlPattern: "*",
        methods: ["GET"],
        stage: "both",
      },
    ],
    throttleProfiles: [
      {
        id: "source-p",
        workspaceId: "ws-2",
        name: "Slow",
        enabled: true,
        preset: false,
        latencyMs: 100,
        uploadKbps: 100,
        downloadKbps: 100,
        packetLossRatio: 0,
      },
    ],
  },
  version: 1,
} as never;

function importButton() {
  return screen.getByRole("button", { name: /importButton/i });
}

beforeEach(() => {
  saveRewriteRule.mockReset();
  saveRewriteRule.mockResolvedValue(undefined);
  setBreakpointRules.mockReset();
  setBreakpointRules.mockResolvedValue(undefined);
  saveThrottleProfileMock.mockReset();
  saveThrottleProfileMock.mockResolvedValue(undefined);
  saveThrottleRuleMock.mockReset();
  saveThrottleRuleMock.mockResolvedValue(undefined);
  existingProfilesState.current = [];
  invalidateQueriesMock.mockClear();
  useNotificationStore.setState({ queue: [] });
});

// P2-19: the import runs rule-by-rule with awaits, and a second click during
// that window started a second concurrent run — every rule got a fresh id, so
// the file really was imported twice.
describe("RulesImportPreviewDialog pending guard", () => {
  it("runs the import once even when the button is clicked twice", async () => {
    let releaseFirstSave: (() => void) | undefined;
    const firstSave = new Promise<void>((resolve) => {
      releaseFirstSave = resolve;
    });
    saveRewriteRule.mockImplementationOnce(() => firstSave);

    render(<RulesImportPreviewDialog file={importFile} workspaceId="default" onClose={vi.fn()} />);

    fireEvent.click(importButton());
    await waitFor(() => expect(saveRewriteRule).toHaveBeenCalledTimes(1));

    fireEvent.click(importButton());
    expect(saveRewriteRule).toHaveBeenCalledTimes(1);

    releaseFirstSave?.();
    await waitFor(() => expect(setBreakpointRules).toHaveBeenCalledTimes(1));
    // Both rewrite rules were imported exactly once.
    expect(saveRewriteRule).toHaveBeenCalledTimes(2);
  });

  it("counts a failed batched breakpoint import per rule", async () => {
    setBreakpointRules.mockRejectedValue(new Error("busy"));

    render(<RulesImportPreviewDialog file={importFile} workspaceId="default" onClose={vi.fn()} />);

    fireEvent.click(importButton());

    await waitFor(() => expect(useNotificationStore.getState().queue).toHaveLength(1));
    const message = useNotificationStore.getState().queue[0]?.message ?? "";

    // Two rewrite rules saved, both breakpoint rules failed as one batch.
    expect(message).toContain("rulesPage.importExport.importedPartial");
    expect(message).toContain('"success":2');
    expect(message).toContain('"failed":2');
  });

  it("imports into the active workspace and invalidates workspace-scoped caches", async () => {
    render(<RulesImportPreviewDialog file={importFile} workspaceId="ws-2" onClose={vi.fn()} />);

    fireEvent.click(importButton());

    await waitFor(() => expect(saveRewriteRule).toHaveBeenCalledTimes(2));
    for (const call of saveRewriteRule.mock.calls) {
      expect((call[0] as { workspaceId?: string }).workspaceId).toBe("ws-2");
    }
    await waitFor(() =>
      expect(invalidateQueriesMock).toHaveBeenCalledWith({ queryKey: ["rewrite-rules"] }),
    );
    expect(invalidateQueriesMock).toHaveBeenCalledWith({ queryKey: ["throttle-profiles"] });
    expect(invalidateQueriesMock).toHaveBeenCalledWith({ queryKey: ["breakpoint-rules"] });
  });

  it("keeps a target-workspace profile reference when importing only throttle rules", async () => {
    existingProfilesState.current = [{ id: "source-p", workspaceId: "default" }];
    render(
      <RulesImportPreviewDialog
        file={throttleImportFile}
        workspaceId="default"
        onClose={vi.fn()}
      />,
    );

    // Checkbox order follows KIND_LABELS: throttle, throttleProfiles.
    const checkboxes = screen.getAllByRole("checkbox");
    fireEvent.click(checkboxes[1]!); // uncheck "throttle profiles"
    fireEvent.click(importButton());

    await waitFor(() => expect(saveThrottleRuleMock).toHaveBeenCalledTimes(1));
    expect(saveThrottleProfileMock).not.toHaveBeenCalled();
    expect(saveThrottleRuleMock).toHaveBeenCalledWith(
      expect.objectContaining({ profileId: "source-p", workspaceId: "default" }),
    );
  });

  it("skips throttle rules whose profile is not imported and not in the target workspace", async () => {
    render(
      <RulesImportPreviewDialog
        file={throttleImportFile}
        workspaceId="default"
        onClose={vi.fn()}
      />,
    );
    fireEvent.click(screen.getAllByRole("checkbox")[1]!);
    fireEvent.click(importButton());

    await waitFor(() => expect(useNotificationStore.getState().queue).toHaveLength(1));
    expect(saveThrottleRuleMock).not.toHaveBeenCalled();
    const message = useNotificationStore.getState().queue[0]?.message ?? "";
    expect(message).toContain("rulesPage.importExport.importedPartial");
    expect(message).toContain('"failed":1');
  });

  it("remaps imported profiles and throttle rules to the same fresh id", async () => {
    render(
      <RulesImportPreviewDialog file={throttleImportFile} workspaceId="ws-2" onClose={vi.fn()} />,
    );
    fireEvent.click(importButton());

    await waitFor(() => expect(saveThrottleProfileMock).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(saveThrottleRuleMock).toHaveBeenCalledTimes(1));
    const savedProfile = saveThrottleProfileMock.mock.calls[0]?.[0] as {
      id: string;
      workspaceId: string;
    };
    const savedRule = saveThrottleRuleMock.mock.calls[0]?.[0] as {
      profileId: string;
      workspaceId: string;
    };
    expect(savedProfile.id).toBe("source-p-new");
    expect(savedProfile.workspaceId).toBe("ws-2");
    expect(savedRule.profileId).toBe(savedProfile.id);
    expect(savedRule.workspaceId).toBe("ws-2");
  });

  it("skips dependent throttle rules when the imported profile fails to save", async () => {
    saveThrottleProfileMock.mockRejectedValueOnce(new Error("disk full"));
    render(
      <RulesImportPreviewDialog
        file={throttleImportFile}
        workspaceId="default"
        onClose={vi.fn()}
      />,
    );
    fireEvent.click(importButton());

    await waitFor(() => expect(useNotificationStore.getState().queue).toHaveLength(1));
    expect(saveThrottleProfileMock).toHaveBeenCalledTimes(1);
    expect(saveThrottleRuleMock).not.toHaveBeenCalled();
    expect(useNotificationStore.getState().queue[0]?.message ?? "").toContain(
      "rulesPage.importExport.importedPartial",
    );
  });
});
