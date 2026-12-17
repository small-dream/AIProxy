import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useActiveWorkspaceId } from "./use-active-workspace";

const proxyStatusState = vi.hoisted(() => ({
  current: undefined as { activeWorkspaceId?: string } | undefined,
}));

vi.mock("@/features/proxy-status/use-proxy-status", () => ({
  useProxyStatus: () => ({ data: proxyStatusState.current }),
}));

beforeEach(() => {
  proxyStatusState.current = undefined;
});

describe("useActiveWorkspaceId", () => {
  it("follows proxyStatus.activeWorkspaceId when the backend switched workspaces", () => {
    proxyStatusState.current = { activeWorkspaceId: "ws-2" };
    const { result } = renderHook(() => useActiveWorkspaceId());
    expect(result.current).toBe("ws-2");
  });

  it("falls back to the default workspace while proxy status is loading", () => {
    proxyStatusState.current = undefined;
    const { result } = renderHook(() => useActiveWorkspaceId());
    expect(result.current).toBe("default");
  });

  it("falls back to the default workspace when a legacy status omits activeWorkspaceId", () => {
    proxyStatusState.current = {};
    const { result } = renderHook(() => useActiveWorkspaceId());
    expect(result.current).toBe("default");
  });

  it("returns the default workspace when status reports default", () => {
    proxyStatusState.current = { activeWorkspaceId: "default" };
    const { result } = renderHook(() => useActiveWorkspaceId());
    expect(result.current).toBe("default");
  });
});
