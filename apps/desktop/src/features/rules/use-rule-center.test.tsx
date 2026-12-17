import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { DnsMappingRule, MapRule, RewriteRule, ScriptRule } from "@aiproxy/shared-types";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DNS_MAPPINGS_QUERY_KEY,
  MAP_RULES_QUERY_KEY,
  REWRITE_RULES_QUERY_KEY,
  SCRIPT_RULES_QUERY_KEY,
  dnsMappingsQueryKey,
  mapRulesQueryKey,
  mapRulesWorkspaceQueryKey,
  rewriteRulesQueryKey,
  scriptRulesQueryKey,
  useBulkUpdateRules,
  useDeleteManagedRule,
  useDnsMappings,
  useMapRules,
  useRewriteRules,
  useSaveDnsMapping,
  useSaveMapRule,
  useSaveRewriteRule,
  useSaveScriptRule,
  useScriptRules,
} from "./use-rule-center";

const commandMocks = vi.hoisted(() => ({
  listRewriteRules: vi.fn(),
  listMapRules: vi.fn(),
  listDnsMappings: vi.fn(),
  listScriptRules: vi.fn(),
  saveRewriteRule: vi.fn(),
  saveMapRule: vi.fn(),
  saveDnsMapping: vi.fn(),
  saveScriptRule: vi.fn(),
  bulkUpdateRules: vi.fn(),
  deleteRule: vi.fn(),
  clearAgentRules: vi.fn(),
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

/** Convert a saved fixture into a "new rule" save input (no `id`). */
function withoutId<T extends { id: string }>(entity: T): Omit<T, "id"> {
  const rest = { ...entity } as Omit<T, "id"> & { id?: string };
  delete rest.id;
  return rest;
}

function makeRewrite(overrides: Partial<RewriteRule> = {}): RewriteRule {
  return {
    id: "rewrite-1",
    workspaceId: "default",
    name: "Rewrite",
    note: "",
    enabled: true,
    priority: 100,
    match: { urlPattern: "*", methods: [], stage: "either" },
    rewriteType: "header",
    actions: [
      {
        rewriteType: "header",
        payload: { target: "request", operation: "set", headerName: "x-test", value: "1" },
      },
    ],
    ...overrides,
  };
}

function makeMap(overrides: Partial<MapRule> = {}): MapRule {
  return {
    id: "map-1",
    workspaceId: "default",
    mode: "local",
    name: "Map",
    enabled: true,
    priority: 100,
    sourcePattern: "*",
    targetValue: "/tmp",
    preservePath: true,
    preserveQuery: true,
    note: "",
    ...overrides,
  };
}

function makeDns(overrides: Partial<DnsMappingRule> = {}): DnsMappingRule {
  return {
    id: "dns-1",
    workspaceId: "default",
    name: "DNS",
    enabled: true,
    priority: 100,
    hostPattern: "example.com",
    targetIp: "127.0.0.1",
    note: "",
    ...overrides,
  };
}

function makeScript(overrides: Partial<ScriptRule> = {}): ScriptRule {
  return {
    id: "script-1",
    workspaceId: "default",
    name: "Script",
    enabled: true,
    priority: 100,
    match: { urlPattern: "*", methods: [], stage: "either" },
    note: "",
    language: "javascript",
    sourceType: "inline",
    sourceCode: "",
    entrypoints: { onRequest: true, onResponse: false },
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  activeWorkspaceState.current = "default";
  commandMocks.listRewriteRules.mockResolvedValue([]);
  commandMocks.listMapRules.mockResolvedValue([]);
  commandMocks.listDnsMappings.mockResolvedValue([]);
  commandMocks.listScriptRules.mockResolvedValue([]);
  commandMocks.bulkUpdateRules.mockResolvedValue(1);
  commandMocks.deleteRule.mockResolvedValue(undefined);
  commandMocks.saveRewriteRule.mockImplementation(async (rule: RewriteRule) => rule);
  commandMocks.saveMapRule.mockImplementation(async (rule: MapRule) => rule);
  commandMocks.saveDnsMapping.mockImplementation(async (rule: DnsMappingRule) => rule);
  commandMocks.saveScriptRule.mockImplementation(async (rule: ScriptRule) => rule);
});

describe("rule query keys", () => {
  it("keeps the legacy base prefixes and appends the workspace id", () => {
    expect(REWRITE_RULES_QUERY_KEY).toEqual(["rewrite-rules"]);
    expect(MAP_RULES_QUERY_KEY).toEqual(["map-rules"]);
    expect(DNS_MAPPINGS_QUERY_KEY).toEqual(["dns-mappings"]);
    expect(SCRIPT_RULES_QUERY_KEY).toEqual(["script-rules"]);
    expect(rewriteRulesQueryKey("ws-2")).toEqual(["rewrite-rules", "ws-2"]);
    expect(mapRulesQueryKey("ws-2", "local")).toEqual(["map-rules", "ws-2", "local"]);
    expect(mapRulesWorkspaceQueryKey("ws-2")).toEqual(["map-rules", "ws-2"]);
    expect(dnsMappingsQueryKey("ws-2")).toEqual(["dns-mappings", "ws-2"]);
    expect(scriptRulesQueryKey("ws-2")).toEqual(["script-rules", "ws-2"]);
  });
});

describe("rule list hooks follow the active workspace (P0-6)", () => {
  it("queries every rule family with the non-default active workspace and isolates its cache", async () => {
    activeWorkspaceState.current = "ws-2";
    const rewrite = makeRewrite({ workspaceId: "ws-2" });
    const map = makeMap({ workspaceId: "ws-2" });
    const dns = makeDns({ workspaceId: "ws-2" });
    const script = makeScript({ workspaceId: "ws-2" });
    commandMocks.listRewriteRules.mockResolvedValue([rewrite]);
    commandMocks.listMapRules.mockResolvedValue([map]);
    commandMocks.listDnsMappings.mockResolvedValue([dns]);
    commandMocks.listScriptRules.mockResolvedValue([script]);

    const client = createClient();
    const wrapper = createWrapper(client);
    const rewriteHook = renderHook(() => useRewriteRules(), { wrapper });
    const mapHook = renderHook(() => useMapRules("local"), { wrapper });
    const dnsHook = renderHook(() => useDnsMappings(), { wrapper });
    const scriptHook = renderHook(() => useScriptRules(), { wrapper });

    await waitFor(() => expect(rewriteHook.result.current.data).toEqual([rewrite]));
    await waitFor(() => expect(mapHook.result.current.data).toEqual([map]));
    await waitFor(() => expect(dnsHook.result.current.data).toEqual([dns]));
    await waitFor(() => expect(scriptHook.result.current.data).toEqual([script]));

    expect(commandMocks.listRewriteRules).toHaveBeenCalledWith("ws-2");
    expect(commandMocks.listMapRules).toHaveBeenCalledWith({ workspaceId: "ws-2", mode: "local" });
    expect(commandMocks.listDnsMappings).toHaveBeenCalledWith({ workspaceId: "ws-2" });
    expect(commandMocks.listScriptRules).toHaveBeenCalledWith("ws-2");
    expect(commandMocks.listRewriteRules).not.toHaveBeenCalledWith("default");
    expect(commandMocks.listMapRules).not.toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "default" }),
    );

    expect(client.getQueryData(rewriteRulesQueryKey("ws-2"))).toEqual([rewrite]);
    expect(client.getQueryData(mapRulesQueryKey("ws-2", "local"))).toEqual([map]);
    expect(client.getQueryData(dnsMappingsQueryKey("ws-2"))).toEqual([dns]);
    expect(client.getQueryData(scriptRulesQueryKey("ws-2"))).toEqual([script]);
    // Nothing leaked into the default workspace keys.
    expect(client.getQueryData(rewriteRulesQueryKey("default"))).toBeUndefined();
    expect(client.getQueryData(mapRulesQueryKey("default", "local"))).toBeUndefined();
    expect(client.getQueryData(dnsMappingsQueryKey("default"))).toBeUndefined();
    expect(client.getQueryData(scriptRulesQueryKey("default"))).toBeUndefined();
  });

  it("switching back to default fetches default data without clobbering ws-2 caches", async () => {
    activeWorkspaceState.current = "ws-2";
    const ws2Rewrite = makeRewrite({ id: "r-ws2", workspaceId: "ws-2", name: "WS2" });
    commandMocks.listRewriteRules.mockResolvedValue([ws2Rewrite]);

    const client = createClient();
    const wrapper = createWrapper(client);
    const hook = renderHook(() => useRewriteRules(), { wrapper });
    await waitFor(() => expect(hook.result.current.data).toEqual([ws2Rewrite]));
    expect(client.getQueryData(rewriteRulesQueryKey("ws-2"))).toEqual([ws2Rewrite]);

    activeWorkspaceState.current = "default";
    const defaultRewrite = makeRewrite({ id: "r-default", workspaceId: "default" });
    commandMocks.listRewriteRules.mockResolvedValue([defaultRewrite]);
    hook.rerender();

    await waitFor(() => expect(hook.result.current.data).toEqual([defaultRewrite]));
    expect(commandMocks.listRewriteRules).toHaveBeenLastCalledWith("default");
    expect(client.getQueryData(rewriteRulesQueryKey("default"))).toEqual([defaultRewrite]);
    // The previous workspace's cache remains isolated under its own key.
    expect(client.getQueryData(rewriteRulesQueryKey("ws-2"))).toEqual([ws2Rewrite]);
  });
});

describe("rule mutations are pinned to the active workspace (P0-6)", () => {
  it("saves every rule type into the active workspace and invalidates only that workspace's scoped key", async () => {
    activeWorkspaceState.current = "ws-2";
    const client = createClient();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    const wrapper = createWrapper(client);

    const saveRewrite = renderHook(() => useSaveRewriteRule(), { wrapper });
    const saveMap = renderHook(() => useSaveMapRule(), { wrapper });
    const saveDns = renderHook(() => useSaveDnsMapping(), { wrapper });
    const saveScript = renderHook(() => useSaveScriptRule(), { wrapper });

    // Stale drafts carry "default"; the hooks must pin them to the active ws-2.
    await act(async () => {
      await saveRewrite.result.current.mutateAsync(
        withoutId(makeRewrite({ workspaceId: "default" })),
      );
    });
    await act(async () => {
      await saveMap.result.current.mutateAsync(withoutId(makeMap({ workspaceId: "default" })));
    });
    await act(async () => {
      await saveDns.result.current.mutateAsync(withoutId(makeDns({ workspaceId: "default" })));
    });
    await act(async () => {
      await saveScript.result.current.mutateAsync(
        withoutId(makeScript({ workspaceId: "default" })),
      );
    });

    expect(commandMocks.saveRewriteRule).toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "ws-2" }),
    );
    expect(commandMocks.saveMapRule).toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "ws-2" }),
    );
    expect(commandMocks.saveDnsMapping).toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "ws-2" }),
    );
    expect(commandMocks.saveScriptRule).toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "ws-2" }),
    );

    expect(invalidate).toHaveBeenCalledWith({ queryKey: rewriteRulesQueryKey("ws-2") });
    expect(invalidate).toHaveBeenCalledWith({
      queryKey: mapRulesWorkspaceQueryKey("ws-2"),
    });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: dnsMappingsQueryKey("ws-2") });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: scriptRulesQueryKey("ws-2") });
    expect(invalidate).not.toHaveBeenCalledWith({
      queryKey: rewriteRulesQueryKey("default"),
    });
  });

  it("passes the active workspace to bulk updates and invalidates that workspace's family", async () => {
    activeWorkspaceState.current = "ws-2";
    const client = createClient();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    const { result } = renderHook(() => useBulkUpdateRules(), {
      wrapper: createWrapper(client),
    });

    await act(async () => {
      await result.current.mutateAsync({
        ruleType: "rewrite",
        updates: [{ id: "r-ws2", enabled: false }],
      });
    });

    expect(commandMocks.bulkUpdateRules).toHaveBeenCalledWith(
      "rewrite",
      [{ id: "r-ws2", enabled: false }],
      "ws-2",
    );
    expect(invalidate).toHaveBeenCalledWith({ queryKey: rewriteRulesQueryKey("ws-2") });

    invalidate.mockClear();
    await act(async () => {
      await result.current.mutateAsync({
        ruleType: "map",
        updates: [{ id: "m-ws2", priority: 10 }],
      });
    });
    expect(commandMocks.bulkUpdateRules).toHaveBeenLastCalledWith(
      "map",
      [{ id: "m-ws2", priority: 10 }],
      "ws-2",
    );
    // Map has one query per mode; the workspace prefix covers local+remote.
    expect(invalidate).toHaveBeenCalledWith({
      queryKey: mapRulesWorkspaceQueryKey("ws-2"),
    });
  });

  it("passes the active workspace to managed deletes and invalidates the matching scoped cache", async () => {
    activeWorkspaceState.current = "ws-2";
    const client = createClient();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    const { result } = renderHook(() => useDeleteManagedRule(), {
      wrapper: createWrapper(client),
    });

    await act(async () => {
      await result.current.mutateAsync({ ruleId: "r-ws2", ruleType: "rewrite" });
    });
    expect(commandMocks.deleteRule).toHaveBeenCalledWith({
      ruleId: "r-ws2",
      ruleType: "rewrite",
      workspaceId: "ws-2",
    });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: rewriteRulesQueryKey("ws-2") });

    invalidate.mockClear();
    await act(async () => {
      await result.current.mutateAsync({ ruleId: "m-ws2", ruleType: "map" });
    });
    expect(commandMocks.deleteRule).toHaveBeenLastCalledWith({
      ruleId: "m-ws2",
      ruleType: "map",
      workspaceId: "ws-2",
    });
    expect(invalidate).toHaveBeenCalledWith({
      queryKey: mapRulesWorkspaceQueryKey("ws-2"),
    });

    invalidate.mockClear();
    await act(async () => {
      await result.current.mutateAsync({ ruleId: "d-ws2", ruleType: "dns" });
    });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: dnsMappingsQueryKey("ws-2") });

    invalidate.mockClear();
    await act(async () => {
      await result.current.mutateAsync({ ruleId: "s-ws2", ruleType: "script" });
    });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: scriptRulesQueryKey("ws-2") });
  });
});
