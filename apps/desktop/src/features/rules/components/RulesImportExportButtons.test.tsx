import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useNotificationStore } from "@/services/notification.store";

import { RulesImportExportButtons } from "./RulesImportExportButtons";

const activeWorkspaceState = vi.hoisted(() => ({ current: "default" }));
const pickAndReadRulesFile = vi.hoisted(() => vi.fn());
const saveRewriteRule = vi.hoisted(() =>
  vi.fn((input: unknown) => {
    void input;
    return Promise.resolve();
  }),
);

vi.mock("@/hooks/use-active-workspace", () => ({
  useActiveWorkspaceId: () => activeWorkspaceState.current,
}));

vi.mock("@/features/rules/use-rule-center", () => ({
  useRewriteRules: () => ({ data: [] }),
  useMapRules: () => ({ data: [] }),
  useDnsMappings: () => ({ data: [] }),
  useScriptRules: () => ({ data: [] }),
}));

vi.mock("@/features/breakpoints/use-breakpoint-rules", () => ({
  BREAKPOINT_RULES_QUERY_KEY: ["breakpoint-rules"],
  useBreakpointRules: () => ({ data: [] }),
}));

vi.mock("@/features/throttling/use-throttle-profiles", () => ({
  useThrottleProfiles: () => ({ data: [] }),
  useThrottleRules: () => ({ data: [] }),
}));

vi.mock("@/services/commands/files", () => ({
  pickAndReadRulesFile,
}));

vi.mock("@/services/commands", () => ({
  saveDnsMapping: vi.fn().mockResolvedValue(undefined),
  saveMapRule: vi.fn().mockResolvedValue(undefined),
  saveRewriteRule,
  saveScriptRule: vi.fn().mockResolvedValue(undefined),
  setBreakpointRules: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@/services/commands/throttling", () => ({
  saveThrottleProfile: vi.fn().mockResolvedValue(undefined),
  saveThrottleRule: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@/services/commands/runtime", () => ({
  isTauriRuntime: () => true,
}));

vi.mock("@tanstack/react-query", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@tanstack/react-query")>();
  return {
    ...actual,
    useQueryClient: () => ({ invalidateQueries: vi.fn(() => Promise.resolve()) }),
  };
});

vi.mock("@/i18n", () => ({
  useI18n: () => ({ t: (key: string) => key }),
}));

const exportedRulesFile = {
  exportedAt: "2026-11-01T00:00:00Z",
  format: "aiproxy.rules",
  version: 1,
  rules: {
    breakpoint: [],
    dns: [],
    map: [],
    rewrite: [
      {
        id: "rw-source",
        workspaceId: "ws-source",
        name: "Header rewrite",
        enabled: true,
        priority: 100,
        note: "",
        match: { urlPattern: "*", methods: [], stage: "request" },
        actions: [
          {
            rewriteType: "header",
            payload: {
              headerName: "X-Import-Test",
              operation: "set",
              target: "request",
              value: "1",
            },
          },
        ],
      },
    ],
    script: [],
    throttle: [],
    throttleProfiles: [],
  },
};

beforeEach(() => {
  activeWorkspaceState.current = "default";
  pickAndReadRulesFile.mockReset();
  saveRewriteRule.mockClear();
  useNotificationStore.setState({ queue: [] });
});

describe("RulesImportExportButtons workspace capture", () => {
  // The page used to mount the dialog permanently, so the target workspace was
  // captured at page-mount time. It must instead be captured when the preview
  // opens and stay fixed even if an Agent switches workspace while it is open.
  it("uses the workspace active when the preview opens, not page-mount or later switches", async () => {
    pickAndReadRulesFile.mockResolvedValue({
      contents: JSON.stringify(exportedRulesFile),
    });
    const { rerender } = render(<RulesImportExportButtons />);

    activeWorkspaceState.current = "ws-2";
    rerender(<RulesImportExportButtons />);
    fireEvent.click(screen.getByRole("button", { name: "rulesPage.importExport.import" }));

    const dialogImport = await screen.findByRole("button", {
      name: /rulesPage\.importExport\.importButton/,
    });
    activeWorkspaceState.current = "ws-3";
    rerender(<RulesImportExportButtons />);
    fireEvent.click(dialogImport);

    await waitFor(() => expect(saveRewriteRule).toHaveBeenCalledTimes(1));
    expect(saveRewriteRule.mock.calls[0]?.[0]).toEqual(
      expect.objectContaining({ workspaceId: "ws-2" }),
    );
  });
});
