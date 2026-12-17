import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { DnsMappingRule } from "@aiproxy/shared-types";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { DnsMappingsPanel } from "./DnsMappingsPanel";

const rulesState: { current: DnsMappingRule[] } = { current: [] };
const activeWorkspaceState = vi.hoisted(() => ({ current: "default" }));
const saveMutateMock = vi.fn();
const deleteMutateMock = vi.fn();
const bulkMutateMock = vi.fn();
const deleteRuleMock = vi.hoisted(() => vi.fn(() => Promise.resolve()));

vi.mock("@/services/commands", () => ({
  deleteRule: deleteRuleMock,
}));

vi.mock("@/features/rules/use-rule-center", () => ({
  DNS_MAPPINGS_QUERY_KEY: ["dns-mappings"],
  useDnsMappings: () => ({ data: rulesState.current, isError: false }),
  useSaveDnsMapping: () => ({ mutate: saveMutateMock, isPending: false }),
  useDeleteManagedRule: () => ({ mutate: deleteMutateMock, isPending: false }),
  useBulkUpdateRules: () => ({ mutate: bulkMutateMock, isPending: false }),
}));

vi.mock("@/hooks/use-active-workspace", () => ({
  useActiveWorkspaceId: () => activeWorkspaceState.current,
}));

vi.mock("@tanstack/react-query", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@tanstack/react-query")>();
  return {
    ...actual,
    useQueryClient: () => ({ invalidateQueries: vi.fn(), setQueryData: vi.fn() }),
  };
});

vi.mock("react-router-dom", () => ({
  useLocation: () => ({ pathname: "/rules", state: null }),
  useNavigate: () => vi.fn(),
  useBlocker: () => ({ state: "unblocked" as const, proceed: vi.fn(), reset: vi.fn() }),
  useBeforeUnload: () => {},
}));

vi.mock("@/i18n", () => ({
  useI18n: () => ({
    t: (key: string, params?: Record<string, unknown>) => {
      if (!params) return key;
      const value = params.count ?? params.index;
      return value === undefined ? key : `${key}:${value}`;
    },
    tList: (key: string) => [key],
    locale: "en-US",
  }),
}));

function makeRule(overrides: Partial<DnsMappingRule> = {}): DnsMappingRule {
  return {
    id: crypto.randomUUID(),
    workspaceId: "ws-2",
    name: "DNS rule",
    enabled: true,
    priority: 100,
    hostPattern: "example.com",
    targetIp: "127.0.0.1",
    note: "",
    ...overrides,
  };
}

beforeEach(() => {
  rulesState.current = [];
  activeWorkspaceState.current = "default";
  saveMutateMock.mockClear();
  deleteMutateMock.mockClear();
  bulkMutateMock.mockClear();
  deleteRuleMock.mockClear();
});

describe("DnsMappingsPanel workspace scoping (P0-6)", () => {
  it("creates a new DNS rule draft in the active (non-default) workspace", async () => {
    activeWorkspaceState.current = "ws-2";
    rulesState.current = [makeRule({ id: "dns-ws2", name: "WS2 DNS" })];

    render(<DnsMappingsPanel />);

    fireEvent.click(screen.getByRole("button", { name: "rulesPage.dns.createRule" }));
    await waitFor(() =>
      expect(screen.getByLabelText(/rulesPage\.editor\.ruleName/)).toHaveValue(""),
    );
    fireEvent.change(screen.getByLabelText(/rulesPage\.editor\.ruleName/), {
      target: { value: "New WS2 DNS" },
    });
    fireEvent.change(screen.getByLabelText(/rulesPage\.dns\.hostPattern/), {
      target: { value: "api.example.com" },
    });
    fireEvent.change(screen.getByLabelText(/rulesPage\.dns\.targetIp/), {
      target: { value: "127.0.0.1" },
    });
    fireEvent.click(screen.getByRole("button", { name: "rulesPage.editor.saveRule" }));

    await waitFor(() => expect(saveMutateMock).toHaveBeenCalledTimes(1));
    expect((saveMutateMock.mock.calls[0]?.[0] as DnsMappingRule).workspaceId).toBe("ws-2");
  });

  it("passes the active workspace to batch deletes", async () => {
    activeWorkspaceState.current = "ws-2";
    rulesState.current = [makeRule({ id: "dns-ws2", name: "WS2 DNS" })];

    render(<DnsMappingsPanel />);

    fireEvent.click(screen.getByLabelText("rulesPage.batch.selectRule"));
    fireEvent.click(screen.getByRole("button", { name: "rulesPage.batch.delete" }));
    fireEvent.click(screen.getByRole("button", { name: "common.actions.delete" }));

    await waitFor(() =>
      expect(deleteRuleMock).toHaveBeenCalledWith({
        ruleId: "dns-ws2",
        ruleType: "dns",
        workspaceId: "ws-2",
      }),
    );
  });
});
