import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { WORKSPACE_SCOPED_QUERY_KEYS } from "@/lib/workspace-query-keys";
import { useLoadWorkspace } from "./use-workspaces";

const commandMocks = vi.hoisted(() => ({
  createWorkspace: vi.fn(),
  listWorkspaces: vi.fn(),
  loadWorkspace: vi.fn(),
  updateWorkspace: vi.fn(),
}));

vi.mock("@/services/commands", () => ({
  ...commandMocks,
}));

function createWrapper(client: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  commandMocks.loadWorkspace.mockResolvedValue(undefined);
});

describe("useLoadWorkspace invalidation (P0-6)", () => {
  it("invalidates every workspace-scoped rule/throttling cache plus status and workspace-scoped session filters", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
    const invalidate = vi.spyOn(client, "invalidateQueries");
    // Seed caches for both the previously active and the target workspace, as
    // they would exist after the user had visited both workspaces.
    for (const queryKey of WORKSPACE_SCOPED_QUERY_KEYS) {
      client.setQueryData([...queryKey, "default"], []);
      client.setQueryData([...queryKey, "ws-2"], []);
    }
    client.setQueryData(["proxy-status"], { activeWorkspaceId: "default" });
    client.setQueryData(["throttled-session-ids", "ws-2"], []);

    const { result } = renderHook(() => useLoadWorkspace(), {
      wrapper: createWrapper(client),
    });

    await act(async () => {
      await result.current.mutateAsync("ws-2");
    });

    expect(commandMocks.loadWorkspace).toHaveBeenCalledWith("ws-2");
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["proxy-status"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["throttled-session-ids"] });
    for (const queryKey of WORKSPACE_SCOPED_QUERY_KEYS) {
      expect(invalidate).toHaveBeenCalledWith({ queryKey });
      // staleTime: Infinity lists must be marked stale under every workspace
      // key so switching back to a previously visited workspace refetches.
      expect(client.getQueryState([...queryKey, "ws-2"])?.isInvalidated).toBe(true);
      expect(client.getQueryState([...queryKey, "default"])?.isInvalidated).toBe(true);
    }
  });
});
