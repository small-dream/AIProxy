import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ThrottleProfile, ThrottleRule, ThrottleRuntimeStats } from "@aiproxy/shared-types";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  THROTTLE_PROFILES_QUERY_KEY,
  THROTTLE_RULES_QUERY_KEY,
  throttleProfilesQueryKey,
  throttleRulesQueryKey,
  throttleStatsQueryKey,
  useDeleteThrottleRule,
  useSaveThrottleProfile,
  useSaveThrottleRule,
  useSetActiveThrottleProfile,
  useThrottleProfiles,
  useThrottleRuntimeStats,
  useThrottleRules,
} from "./use-throttle-profiles";

const commandMocks = vi.hoisted(() => ({
  saveThrottleProfile: vi.fn(),
  saveThrottleRule: vi.fn(),
  listThrottleProfiles: vi.fn(),
  listThrottleRules: vi.fn(),
  deleteThrottleRule: vi.fn(),
  setActiveThrottleProfile: vi.fn(),
  getThrottleRuntimeStats: vi.fn(),
}));
const activeWorkspaceState = vi.hoisted(() => ({ current: "default" }));

vi.mock("@/services/commands", () => commandMocks);

vi.mock("@/hooks/use-active-workspace", () => ({
  useActiveWorkspaceId: () => activeWorkspaceState.current,
}));

function createWrapper(client: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  };
}

function createClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
}

const p1: ThrottleProfile = {
  id: "p1",
  name: "P1",
  workspaceId: "default",
  latencyMs: 0,
  uploadKbps: 1,
  downloadKbps: 1,
  packetLossRatio: 0,
  enabled: false,
  preset: false,
  note: "",
};

const r1: ThrottleRule = {
  id: "r1",
  name: "R1",
  workspaceId: "default",
  profileId: "p1",
  urlPattern: "*",
  enabled: true,
  priority: 100,
  methods: [],
  stage: "both",
  note: "",
};

const stats: ThrottleRuntimeStats = {
  droppedRequests: 0,
  matchedRequests: 0,
  requestDelayMs: 0,
  responseDelayMs: 0,
};

beforeEach(() => {
  vi.clearAllMocks();
  activeWorkspaceState.current = "default";
  commandMocks.listThrottleProfiles.mockResolvedValue([]);
  commandMocks.listThrottleRules.mockResolvedValue([]);
  commandMocks.getThrottleRuntimeStats.mockResolvedValue(stats);
  commandMocks.setActiveThrottleProfile.mockResolvedValue(undefined);
  commandMocks.deleteThrottleRule.mockResolvedValue(undefined);
});

describe("useSaveThrottleProfile (N-1)", () => {
  it("writes the saved profile into the cache immediately, before the refetch lands", async () => {
    const client = createClient();
    client.setQueryData<ThrottleProfile[]>(throttleProfilesQueryKey("default"), [p1]);

    const saved: ThrottleProfile = { ...p1, id: "new-id", name: "Brand New" };
    commandMocks.saveThrottleProfile.mockResolvedValue(saved);

    const { result } = renderHook(() => useSaveThrottleProfile(), {
      wrapper: createWrapper(client),
    });
    // Omit<ThrottleProfile, "id"> input — the exactOptionalPropertyTypes
    // build forbids `id: undefined`, so construct the fields explicitly.
    await act(async () => {
      await result.current.mutateAsync({
        name: "Brand New",
        workspaceId: "default",
        latencyMs: 0,
        uploadKbps: 1,
        downloadKbps: 1,
        packetLossRatio: 0,
        enabled: false,
        preset: false,
        note: "",
      });
    });

    // The editor's auto-select effect guards on profiles.some(id ===
    // selected). Before N-1 the cache was only invalidated, so the freshly
    // saved id was missing for a full render pass and the selection snapped
    // back to an existing profile.
    const cached = client.getQueryData<ThrottleProfile[]>(throttleProfilesQueryKey("default"));
    expect(cached?.some((profile) => profile.id === "new-id")).toBe(true);
    // The existing entry is preserved.
    expect(cached?.some((profile) => profile.id === "p1")).toBe(true);
  });
});

describe("useSaveThrottleRule (N-1)", () => {
  it("writes the saved rule into the cache immediately, before the refetch lands", async () => {
    const client = createClient();
    client.setQueryData<ThrottleRule[]>(throttleRulesQueryKey("default"), [r1]);

    const saved: ThrottleRule = { ...r1, id: "new-rule", name: "Edited" };
    commandMocks.saveThrottleRule.mockResolvedValue(saved);

    const { result } = renderHook(() => useSaveThrottleRule(), {
      wrapper: createWrapper(client),
    });
    // Omit<ThrottleRule, "id"> input — explicit fields, no `id: undefined`
    // (forbidden by exactOptionalPropertyTypes).
    await act(async () => {
      await result.current.mutateAsync({
        name: "Edited",
        workspaceId: "default",
        profileId: "p1",
        urlPattern: "*",
        enabled: true,
        priority: 100,
        methods: [],
        stage: "both",
        note: "",
      });
    });

    const cached = client.getQueryData<ThrottleRule[]>(throttleRulesQueryKey("default"));
    expect(cached?.some((rule) => rule.id === "new-rule")).toBe(true);
    expect(cached?.some((rule) => rule.id === "r1")).toBe(true);
  });
});

describe("throttling workspace scoping (P0-6)", () => {
  it("lists profiles and rules for the active workspace and keeps caches isolated across switches", async () => {
    activeWorkspaceState.current = "ws-2";
    const ws2Profile: ThrottleProfile = { ...p1, id: "p-ws2", workspaceId: "ws-2" };
    const ws2Rule: ThrottleRule = { ...r1, id: "r-ws2", workspaceId: "ws-2" };
    commandMocks.listThrottleProfiles.mockResolvedValue([ws2Profile]);
    commandMocks.listThrottleRules.mockResolvedValue([ws2Rule]);

    const client = createClient();
    const wrapper = createWrapper(client);
    const profilesHook = renderHook(() => useThrottleProfiles(), { wrapper });
    const rulesHook = renderHook(() => useThrottleRules(), { wrapper });

    await waitFor(() => expect(profilesHook.result.current.data).toEqual([ws2Profile]));
    await waitFor(() => expect(rulesHook.result.current.data).toEqual([ws2Rule]));

    expect(commandMocks.listThrottleProfiles).toHaveBeenCalledWith("ws-2");
    expect(commandMocks.listThrottleRules).toHaveBeenCalledWith("ws-2");
    expect(client.getQueryData(throttleProfilesQueryKey("ws-2"))).toEqual([ws2Profile]);
    expect(client.getQueryData(throttleRulesQueryKey("ws-2"))).toEqual([ws2Rule]);
    // No query was issued for (or cached under) the default workspace.
    expect(commandMocks.listThrottleProfiles).not.toHaveBeenCalledWith("default");
    expect(client.getQueryData(throttleProfilesQueryKey("default"))).toBeUndefined();

    // Switch back to the default workspace: its own list is fetched and the
    // cached ws-2 snapshot stays isolated under its workspace-scoped key.
    activeWorkspaceState.current = "default";
    commandMocks.listThrottleProfiles.mockResolvedValue([p1]);
    commandMocks.listThrottleRules.mockResolvedValue([r1]);
    profilesHook.rerender();
    rulesHook.rerender();

    await waitFor(() => expect(profilesHook.result.current.data).toEqual([p1]));
    await waitFor(() => expect(rulesHook.result.current.data).toEqual([r1]));
    expect(commandMocks.listThrottleProfiles).toHaveBeenLastCalledWith("default");
    expect(commandMocks.listThrottleRules).toHaveBeenLastCalledWith("default");
    expect(client.getQueryData(throttleProfilesQueryKey("ws-2"))).toEqual([ws2Profile]);
    expect(client.getQueryData(throttleRulesQueryKey("ws-2"))).toEqual([ws2Rule]);
    expect(client.getQueryData(throttleProfilesQueryKey("default"))).toEqual([p1]);
  });

  it("pins profile saves to the active workspace and updates only that workspace's cache", async () => {
    activeWorkspaceState.current = "ws-2";
    const client = createClient();
    client.setQueryData<ThrottleProfile[]>(throttleProfilesQueryKey("default"), [p1]);
    const saved: ThrottleProfile = {
      ...p1,
      id: "new-profile",
      name: "WS-2 Profile",
      workspaceId: "ws-2",
    };
    commandMocks.saveThrottleProfile.mockResolvedValue(saved);

    const { result } = renderHook(() => useSaveThrottleProfile(), {
      wrapper: createWrapper(client),
    });

    await act(async () => {
      // Even a stale draft carrying "default" is pinned to the active workspace.
      await result.current.mutateAsync({ ...p1, name: "WS-2 Profile", workspaceId: "default" });
    });

    expect(commandMocks.saveThrottleProfile).toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "ws-2", name: "WS-2 Profile" }),
    );
    expect(client.getQueryData<ThrottleProfile[]>(throttleProfilesQueryKey("ws-2"))).toEqual([
      saved,
    ]);
    // The default workspace cache is untouched.
    expect(client.getQueryData<ThrottleProfile[]>(throttleProfilesQueryKey("default"))).toEqual([
      p1,
    ]);
  });

  it("pins rule saves to the active workspace and updates only that workspace's cache", async () => {
    activeWorkspaceState.current = "ws-2";
    const client = createClient();
    client.setQueryData<ThrottleRule[]>(throttleRulesQueryKey("default"), [r1]);
    const saved: ThrottleRule = {
      ...r1,
      id: "new-rule",
      name: "WS-2 Rule",
      workspaceId: "ws-2",
    };
    commandMocks.saveThrottleRule.mockResolvedValue(saved);

    const { result } = renderHook(() => useSaveThrottleRule(), {
      wrapper: createWrapper(client),
    });

    await act(async () => {
      await result.current.mutateAsync({ ...r1, name: "WS-2 Rule", workspaceId: "default" });
    });

    expect(commandMocks.saveThrottleRule).toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "ws-2", name: "WS-2 Rule" }),
    );
    expect(client.getQueryData<ThrottleRule[]>(throttleRulesQueryKey("ws-2"))).toEqual([saved]);
    expect(client.getQueryData<ThrottleRule[]>(throttleRulesQueryKey("default"))).toEqual([r1]);
  });

  it("sends set_active_throttle_profile with the active workspaceId and invalidates its scoped caches", async () => {
    activeWorkspaceState.current = "ws-2";
    const client = createClient();
    const invalidate = vi.spyOn(client, "invalidateQueries");

    const { result } = renderHook(() => useSetActiveThrottleProfile(), {
      wrapper: createWrapper(client),
    });

    await act(async () => {
      await result.current.mutateAsync("p-ws2");
    });

    expect(commandMocks.setActiveThrottleProfile).toHaveBeenCalledWith({
      workspaceId: "ws-2",
      profileId: "p-ws2",
    });
    expect(invalidate).toHaveBeenCalledWith({
      queryKey: throttleProfilesQueryKey("ws-2"),
    });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: throttleStatsQueryKey() });
    // The default workspace's active-profile command must never be triggered.
    expect(commandMocks.setActiveThrottleProfile).not.toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "default" }),
    );

    // Disabling sends the workspace but no profileId, still scoped to ws-2.
    commandMocks.setActiveThrottleProfile.mockClear();
    await act(async () => {
      await result.current.mutateAsync(undefined);
    });
    expect(commandMocks.setActiveThrottleProfile).toHaveBeenCalledWith({ workspaceId: "ws-2" });
  });

  it("deletes throttle rules in the active workspace and invalidates its scoped list", async () => {
    activeWorkspaceState.current = "ws-2";
    const client = createClient();
    const invalidate = vi.spyOn(client, "invalidateQueries");

    const { result } = renderHook(() => useDeleteThrottleRule(), {
      wrapper: createWrapper(client),
    });

    await act(async () => {
      await result.current.mutateAsync("r-ws2");
    });

    expect(commandMocks.deleteThrottleRule).toHaveBeenCalledWith("r-ws2", "ws-2");
    expect(invalidate).toHaveBeenCalledWith({ queryKey: throttleRulesQueryKey("ws-2") });
  });

  it("exports the legacy base keys unchanged so event invalidation still matches scoped keys", () => {
    expect(THROTTLE_PROFILES_QUERY_KEY).toEqual(["throttle-profiles"]);
    expect(THROTTLE_RULES_QUERY_KEY).toEqual(["throttle-rules"]);
    expect(throttleProfilesQueryKey("ws-2")).toEqual(["throttle-profiles", "ws-2"]);
    expect(throttleRulesQueryKey("ws-2")).toEqual(["throttle-rules", "ws-2"]);
    expect(throttleStatsQueryKey()).toEqual(["throttle-runtime-stats"]);
  });

  it("uses one process-global cache entry for runtime stats across workspace switches", async () => {
    activeWorkspaceState.current = "ws-2";
    const client = createClient();
    const { result, rerender } = renderHook(() => useThrottleRuntimeStats(), {
      wrapper: createWrapper(client),
    });
    await waitFor(() => expect(result.current.data).toEqual(stats));

    activeWorkspaceState.current = "default";
    rerender();
    await waitFor(() => expect(commandMocks.getThrottleRuntimeStats).toHaveBeenCalled());

    const statsQueries = client
      .getQueryCache()
      .getAll()
      .filter((query) => query.queryKey[0] === "throttle-runtime-stats");
    expect(statsQueries).toHaveLength(1);
    expect(statsQueries[0]?.queryKey).toEqual(["throttle-runtime-stats"]);
    expect(client.getQueryData(throttleStatsQueryKey())).toEqual(stats);
  });
});
