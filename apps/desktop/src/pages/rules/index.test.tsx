import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";

// Mount counters per panel: a remount (unmount + mount) increments the
// counter, so "the panel survived a workspace switch" is directly observable.
const counters = vi.hoisted(() => ({ breakpoint: 0, rewrite: 0 }));
const workspaceState = vi.hoisted(() => ({ id: "default" }));

vi.mock("@/hooks/use-active-workspace", () => ({
  useActiveWorkspaceId: () => workspaceState.id,
}));

vi.mock("@/features/rules/components/BreakpointRulesPanel", async () => {
  const React = await import("react");
  return {
    BreakpointRulesPanel: React.forwardRef(function MockBreakpointPanel(
      _props: Record<string, never>,
      ref: React.Ref<unknown>,
    ) {
      React.useImperativeHandle(ref, () => ({ confirmLeave: async () => true }));
      React.useEffect(() => {
        // Count real mounts (not re-renders): the panel body renders many
        // times, but this effect runs once per mounted instance.
        counters.breakpoint += 1;
        return () => {};
      }, []);
      return React.createElement("div", { "data-testid": "breakpoint-panel" }, "breakpoint");
    }),
  };
});

vi.mock("@/features/rules/components/RewriteRulesPanel", async () => {
  const React = await import("react");
  return {
    RewriteRulesPanel: React.forwardRef(function MockRewritePanel(
      _props: Record<string, never>,
      ref: React.Ref<unknown>,
    ) {
      React.useImperativeHandle(ref, () => ({ confirmLeave: async () => true }));
      React.useEffect(() => {
        counters.rewrite += 1;
        return () => {};
      }, []);
      return React.createElement("div", { "data-testid": "rewrite-panel" }, "rewrite");
    }),
  };
});

vi.mock("@/features/rules/components/MappingRulesPanel", () => ({
  MappingRulesPanel: () => null,
}));

vi.mock("@/features/rules/components/ScriptRulesPanel", () => ({
  ScriptRulesPanel: () => null,
}));

vi.mock("@/features/automation/AutomationChangesPanel", () => ({
  AutomationChangesPanel: () => null,
}));

vi.mock("@/features/rules/RulesImportExportButtons", () => ({
  RulesImportExportButtons: () => null,
}));

import { RulesPage } from "./index";

// The same wrapper element in render() and rerender() keeps the element tree
// structurally identical so a rerender updates in place instead of remounting.
const RouterWrap = ({ children }: { children: ReactNode }) => (
  <MemoryRouter initialEntries={["/rules"]}>{children}</MemoryRouter>
);

function rulesPageTree(): ReactNode {
  return (
    <AppProviders>
      <RouterWrap>
        <RulesPage />
      </RouterWrap>
    </AppProviders>
  );
}

function renderPage(): ReturnType<typeof render> {
  return render(rulesPageTree());
}

beforeEach(() => {
  counters.breakpoint = 0;
  counters.rewrite = 0;
  workspaceState.id = "default";
});

describe("RulesPage workspace switching", () => {
  it("keeps the workspace-independent breakpoint panel mounted across a workspace switch and announces the reset", async () => {
    const { rerender } = renderPage();

    // Land on the breakpoint tab (the default tab is rewrite).
    fireEvent.click(screen.getByRole("tab", { name: "Breakpoint" }));
    await waitFor(() => {
      expect(screen.getByTestId("breakpoint-panel")).toBeInTheDocument();
    });
    expect(counters.breakpoint).toBe(1);

    // An Agent switches the active workspace while the user edits a breakpoint
    // draft. The panel is workspace-independent, so it must NOT be remounted
    // (a remount would silently drop the in-progress draft).
    workspaceState.id = "ws-2";
    rerender(rulesPageTree());
    await waitFor(() => {
      expect(screen.getByText(/active workspace changed/i)).toBeInTheDocument();
    });
    expect(counters.breakpoint).toBe(1);
    // The switch is announced, not silent.
    expect(
      screen.getByText(/workspace-scoped drafts and selections were reset/i),
    ).toBeInTheDocument();

    // Workspace-scoped tabs still remount on every switch so their drafts
    // never leak across workspaces (P0-6 regression guard). The rewrite panel
    // has mounted twice so far: once on the initial render (its tab is the
    // default) and once on this tab switch.
    fireEvent.click(screen.getByRole("tab", { name: "Rewrite" }));
    await waitFor(() => {
      expect(screen.getByTestId("rewrite-panel")).toBeInTheDocument();
    });
    expect(counters.rewrite).toBe(2);

    workspaceState.id = "ws-3";
    rerender(rulesPageTree());
    await waitFor(() => {
      expect(counters.rewrite).toBe(3);
    });
  }, 15_000);
});
