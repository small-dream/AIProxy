import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type {
  ProtobufDecodeResult,
  ProtobufDescriptorSetSummary,
  ProtobufSessionBinding,
} from "@aiproxy/shared-types";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const commandMocks = vi.hoisted(() => ({
  confirmProtobufSessionBinding: vi.fn(),
  decodeSessionProtobuf: vi.fn(),
  deleteProtobufDescriptorSet: vi.fn(),
  deleteProtobufSessionBinding: vi.fn(),
  importProtobufDescriptorSet: vi.fn(),
  importProtobufProtoFile: vi.fn(),
  listProtobufDescriptorSets: vi.fn(),
  listProtobufMessageTypes: vi.fn(),
  listProtobufSessionBindings: vi.fn(),
  listSessionCompletionRecords: vi.fn(),
}));

vi.mock("@/services/commands", () => ({
  AppCommandError: class AppCommandError extends Error {
    readonly code: string;
    constructor(code: string, message: string) {
      super(message);
      this.name = "AppCommandError";
      this.code = code;
    }
  },
  ...commandMocks,
}));

import {
  PROTOBUF_MESSAGE_TYPES_QUERY_KEY,
  buildProtobufDecodeQueryKey,
  buildProtobufDescriptorSetsQueryKey,
  buildProtobufMessageTypesQueryKey,
  buildProtobufSessionBindingsQueryKey,
} from "./protobuf-query-keys";
import { useProtobufQueryVersionStore } from "./protobuf-version.store";
import { useSessionCompletionStore } from "./session-completion.store";
import {
  useConfirmProtobufSessionBinding,
  useDeleteProtobufDescriptorSet,
  useDeleteProtobufSessionBinding,
  useImportProtobufDescriptorSet,
  useImportProtobufProtoSource,
  useProtobufDecodeQuery,
  useProtobufDescriptorSets,
  useProtobufMessageTypes,
  useProtobufSessionBindings,
} from "./use-protobuf-queries";

const SHA_A = "a".repeat(64);
const SHA_B = "b".repeat(64);

const binding: ProtobufSessionBinding = {
  sessionId: "session-1",
  part: "response",
  descriptorSetId: "descriptor-1",
  descriptorSha256: SHA_A,
  messageType: "demo.Response",
  serviceName: "demo.EchoService",
  methodName: "Echo",
  confirmedAt: "2026-12-20T00:01:00Z",
  bindingVersion: `${SHA_A}:2026-12-20T00:01:00Z`,
};

const descriptor: ProtobufDescriptorSetSummary = {
  id: "descriptor-1",
  name: "demo",
  fileName: "demo.pb",
  sha256: SHA_A,
  sizeBytes: 100,
  createdAt: "2026-12-20T00:00:00Z",
  fileCount: 1,
  messageCount: 2,
  serviceCount: 1,
  packageNames: ["demo"],
  fileNames: ["demo.proto"],
  methods: [],
};

function decodeResult(overrides: Partial<ProtobufDecodeResult> = {}): ProtobufDecodeResult {
  return {
    resolution: "confirmed",
    frames: [],
    status: { state: "ok", code: 0, source: "trailers" },
    bodyAvailability: "present",
    bodyCoverage: { complete: true, decodedDataFrameIndexes: [], reasons: {} },
    termination: { applicability: "responseRpc", trust: "valid", code: 0, source: "trailers" },
    partial: false,
    ...overrides,
  };
}

function createWrapper(queryClient: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>;
  };
}

function createQueryClient() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("protobuf query keys", () => {
  it("covers every decode input in the decode query key", () => {
    const base = {
      sessionId: "session-1",
      part: "response" as const,
      descriptorSetId: "descriptor-1",
      messageType: "demo.Response",
      allowUnconfirmedPreview: false,
      bindingVersion: "0:binding-a",
      descriptorListVersion: 0,
      completionVersion: 1,
    };
    const baseKey = buildProtobufDecodeQueryKey(base);
    const variants = [
      { ...base, sessionId: "session-2" },
      { ...base, part: "request" as const },
      { ...base, descriptorSetId: "descriptor-2" },
      { ...base, messageType: "demo.Request" },
      { ...base, allowUnconfirmedPreview: true },
      { ...base, bindingVersion: "1:binding-b" },
      { ...base, descriptorListVersion: 1 },
      { ...base, completionVersion: 2 },
    ];

    const serialized = new Set(
      variants.map((variant) => JSON.stringify(buildProtobufDecodeQueryKey(variant))),
    );
    expect(serialized.size).toBe(variants.length);
    expect(serialized.has(JSON.stringify(baseKey))).toBe(false);
    expect(baseKey[0]).toBe("protobuf-decode");
    expect(baseKey).toContain("session-1");
    expect(baseKey).toContain("response");
    expect(baseKey).toContain("descriptor-1");
    expect(baseKey).toContain("demo.Response");
    expect(baseKey).toContain(false);
    expect(baseKey).toContain("0:binding-a");
    expect(baseKey).toContain(0);
    expect(baseKey).toContain(1);
  });

  it("separates list queries by their invalidation versions", () => {
    expect(buildProtobufDescriptorSetsQueryKey(0)).not.toEqual(
      buildProtobufDescriptorSetsQueryKey(1),
    );
    expect(buildProtobufSessionBindingsQueryKey("s1", 0, 0)).not.toEqual(
      buildProtobufSessionBindingsQueryKey("s1", 0, 1),
    );
    expect(buildProtobufSessionBindingsQueryKey("s1", 0, 0)).not.toEqual(
      buildProtobufSessionBindingsQueryKey("s2", 0, 0),
    );
    expect(buildProtobufMessageTypesQueryKey("descriptor-1", 0)).not.toEqual(
      buildProtobufMessageTypesQueryKey("descriptor-1", 1),
    );
  });
});

describe("protobuf query hooks", () => {
  let queryClient: QueryClient;

  beforeEach(() => {
    vi.clearAllMocks();
    queryClient = createQueryClient();
    useSessionCompletionStore.getState().resetSessionCompletions();
    useProtobufQueryVersionStore.getState().resetProtobufQueryVersions();
    commandMocks.listProtobufSessionBindings.mockResolvedValue([binding]);
    commandMocks.listProtobufDescriptorSets.mockResolvedValue([descriptor]);
    commandMocks.listProtobufMessageTypes.mockResolvedValue({
      descriptorSetId: "descriptor-1",
      messageTypes: ["demo.Request", "demo.Response"],
    });
    commandMocks.decodeSessionProtobuf.mockResolvedValue(decodeResult());
  });

  it("does not request a decode before an authoritative completion record exists", async () => {
    const { result } = renderHook(
      () =>
        useProtobufDecodeQuery({
          sessionId: "session-1",
          part: "response",
        }),
      { wrapper: createWrapper(queryClient) },
    );

    await waitFor(() => {
      expect(commandMocks.listProtobufSessionBindings).toHaveBeenCalled();
    });
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();
    expect(result.current.fetchStatus).toBe("idle");
  });

  it("does not request an unconfirmed decode unless candidate preview is enabled", async () => {
    commandMocks.listProtobufSessionBindings.mockResolvedValue([]);
    useSessionCompletionStore.getState().recordSessionCompletion({
      sessionId: "session-1",
      sequence: 1,
    });

    const { result, rerender } = renderHook(
      ({ allowPreview }: { allowPreview: boolean }) =>
        useProtobufDecodeQuery({
          sessionId: "session-1",
          part: "response",
          ...(allowPreview ? { allowUnconfirmedPreview: true } : {}),
        }),
      {
        initialProps: { allowPreview: false },
        wrapper: createWrapper(queryClient),
      },
    );

    await waitFor(() => {
      expect(commandMocks.listProtobufSessionBindings).toHaveBeenCalled();
    });
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();

    const candidate = decodeResult({ resolution: "candidate" });
    commandMocks.decodeSessionProtobuf.mockResolvedValueOnce(candidate);
    rerender({ allowPreview: true });

    await waitFor(() => {
      expect(result.current.data?.resolution).toBe("candidate");
    });
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledWith({
      allowUnconfirmedPreview: true,
      part: "response",
      sessionId: "session-1",
    });
  });

  it("requests a confirmed decode from an existing binding after completion", async () => {
    useSessionCompletionStore.getState().recordSessionCompletion({
      sessionId: "session-1",
      sequence: 1,
    });

    const { result } = renderHook(
      () =>
        useProtobufDecodeQuery({
          sessionId: "session-1",
          part: "response",
        }),
      { wrapper: createWrapper(queryClient) },
    );

    await waitFor(() => {
      expect(result.current.data?.resolution).toBe("confirmed");
    });
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledWith({
      part: "response",
      sessionId: "session-1",
    });
  });

  it("keeps fast-switching candidate responses isolated when an older request resolves last", async () => {
    commandMocks.listProtobufSessionBindings.mockResolvedValue([]);
    useSessionCompletionStore.getState().recordSessionCompletion({
      sessionId: "session-1",
      sequence: 1,
    });

    const first = deferred<ProtobufDecodeResult>();
    const second = deferred<ProtobufDecodeResult>();
    commandMocks.decodeSessionProtobuf.mockImplementation((input: { descriptorSetId?: string }) =>
      input.descriptorSetId === "descriptor-1" ? first.promise : second.promise,
    );

    const paramsA = {
      sessionId: "session-1",
      part: "response" as const,
      descriptorSetId: "descriptor-1",
      messageType: "demo.First",
      allowUnconfirmedPreview: true,
    };
    const paramsB = {
      sessionId: "session-1",
      part: "response" as const,
      descriptorSetId: "descriptor-2",
      messageType: "demo.Second",
      allowUnconfirmedPreview: true,
    };

    const { result, rerender } = renderHook(
      ({ params }: { params: typeof paramsA }) => useProtobufDecodeQuery(params),
      { initialProps: { params: paramsA }, wrapper: createWrapper(queryClient) },
    );

    await waitFor(() => {
      expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledWith({
        allowUnconfirmedPreview: true,
        descriptorSetId: "descriptor-1",
        messageType: "demo.First",
        part: "response",
        sessionId: "session-1",
      });
    });

    rerender({ params: paramsB });
    await waitFor(() => {
      expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledWith({
        allowUnconfirmedPreview: true,
        descriptorSetId: "descriptor-2",
        messageType: "demo.Second",
        part: "response",
        sessionId: "session-1",
      });
    });

    const resultB = decodeResult({
      resolution: "candidate",
      selection: { descriptorSetId: "descriptor-2", messageType: "demo.Second" },
    });
    const resultA = decodeResult({
      resolution: "candidate",
      selection: { descriptorSetId: "descriptor-1", messageType: "demo.First" },
    });

    await act(async () => {
      second.resolve(resultB);
    });
    await waitFor(() => {
      expect(result.current.data?.selection?.descriptorSetId).toBe("descriptor-2");
    });

    await act(async () => {
      first.resolve(resultA);
      await Promise.resolve();
    });
    expect(result.current.data?.selection?.descriptorSetId).toBe("descriptor-2");
    expect(result.current.data?.selection?.messageType).toBe("demo.Second");
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledTimes(2);
  });

  it("refetches with a new key when the completion sequence advances", async () => {
    useSessionCompletionStore.getState().recordSessionCompletion({
      sessionId: "session-j",
      sequence: 1,
    });
    commandMocks.listProtobufSessionBindings.mockResolvedValue([
      { ...binding, sessionId: "session-j" },
    ]);
    const first = decodeResult({ resolution: "confirmed", partial: false });
    const second = decodeResult({
      resolution: "confirmed",
      partial: true,
      bodyCoverage: {
        complete: false,
        decodedDataFrameIndexes: [],
        reasons: { decodeLimit: true },
      },
    });
    commandMocks.decodeSessionProtobuf.mockResolvedValueOnce(first).mockResolvedValueOnce(second);

    const { result } = renderHook(
      () =>
        useProtobufDecodeQuery({
          sessionId: "session-j",
          part: "response",
        }),
      { wrapper: createWrapper(queryClient) },
    );
    await waitFor(() => {
      expect(result.current.data?.partial).toBe(false);
    });

    act(() => {
      useSessionCompletionStore.getState().recordSessionCompletion({
        sessionId: "session-j",
        sequence: 2,
      });
    });

    await waitFor(() => {
      expect(result.current.data?.partial).toBe(true);
    });
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledTimes(2);
  });

  it("loads descriptor sets, bindings, and message types through the versioned queries", async () => {
    const { result } = renderHook(
      () => ({
        descriptors: useProtobufDescriptorSets(),
        bindings: useProtobufSessionBindings("session-1"),
        messageTypes: useProtobufMessageTypes("descriptor-1"),
      }),
      { wrapper: createWrapper(queryClient) },
    );

    await waitFor(() => {
      expect(result.current.descriptors.data).toEqual([descriptor]);
      expect(result.current.bindings.data).toEqual([binding]);
      expect(result.current.messageTypes.data?.messageTypes).toEqual([
        "demo.Request",
        "demo.Response",
      ]);
    });

    expect(commandMocks.listProtobufDescriptorSets).toHaveBeenCalledTimes(1);
    expect(commandMocks.listProtobufSessionBindings).toHaveBeenCalledWith("session-1");
    expect(commandMocks.listProtobufMessageTypes).toHaveBeenCalledWith("descriptor-1");
    expect(queryClient.getQueryData(buildProtobufDescriptorSetsQueryKey(0))).toEqual([descriptor]);
    expect(queryClient.getQueryData(buildProtobufMessageTypesQueryKey("descriptor-1", 0))).toEqual({
      descriptorSetId: "descriptor-1",
      messageTypes: ["demo.Request", "demo.Response"],
    });
  });

  it("skips message type loading until a descriptor is selected", async () => {
    const { result, rerender } = renderHook(
      ({ descriptorId }: { descriptorId: string | undefined }) =>
        useProtobufMessageTypes(descriptorId),
      {
        initialProps: { descriptorId: undefined as string | undefined },
        wrapper: createWrapper(queryClient),
      },
    );
    expect(commandMocks.listProtobufMessageTypes).not.toHaveBeenCalled();

    rerender({ descriptorId: "descriptor-1" });
    await waitFor(() => {
      expect(result.current.data?.messageTypes).toHaveLength(2);
    });
  });
});

describe("protobuf mutation hooks", () => {
  let queryClient: QueryClient;

  beforeEach(() => {
    vi.clearAllMocks();
    queryClient = createQueryClient();
    useSessionCompletionStore.getState().resetSessionCompletions();
    useProtobufQueryVersionStore.getState().resetProtobufQueryVersions();
  });

  it("bumps the descriptor version and invalidates list queries after import", async () => {
    commandMocks.importProtobufDescriptorSet.mockResolvedValue({
      descriptorSet: descriptor,
      duplicate: false,
    });
    const descriptorKey = buildProtobufDescriptorSetsQueryKey(0);
    queryClient.setQueryData(descriptorKey, []);

    const { result } = renderHook(() => useImportProtobufDescriptorSet(), {
      wrapper: createWrapper(queryClient),
    });
    await act(async () => {
      await result.current.mutateAsync();
    });

    expect(useProtobufQueryVersionStore.getState().descriptorVersion).toBe(1);
    expect(queryClient.getQueryState(descriptorKey)?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState([PROTOBUF_MESSAGE_TYPES_QUERY_KEY])).toBeUndefined();
  });

  it("does not bump versions when an import is cancelled", async () => {
    commandMocks.importProtobufDescriptorSet.mockResolvedValue(null);
    const { result } = renderHook(() => useImportProtobufDescriptorSet(), {
      wrapper: createWrapper(queryClient),
    });
    await act(async () => {
      await result.current.mutateAsync();
    });
    expect(useProtobufQueryVersionStore.getState().descriptorVersion).toBe(0);
  });

  it("bumps the descriptor version after a compiled .proto import", async () => {
    commandMocks.importProtobufProtoFile.mockResolvedValue({
      descriptorSet: { ...descriptor, fileName: "demo.proto" },
      duplicate: false,
    });
    const descriptorKey = buildProtobufDescriptorSetsQueryKey(0);
    queryClient.setQueryData(descriptorKey, []);

    const { result } = renderHook(() => useImportProtobufProtoSource(), {
      wrapper: createWrapper(queryClient),
    });
    await act(async () => {
      await result.current.mutateAsync();
    });

    expect(commandMocks.importProtobufProtoFile).toHaveBeenCalledTimes(1);
    expect(useProtobufQueryVersionStore.getState().descriptorVersion).toBe(1);
    expect(queryClient.getQueryState(descriptorKey)?.isInvalidated).toBe(true);
  });

  it("removes bindings of a deleted descriptor set and bumps both versions", async () => {
    commandMocks.deleteProtobufDescriptorSet.mockResolvedValue(true);
    const bindingKey = buildProtobufSessionBindingsQueryKey("session-1", 0, 0);
    queryClient.setQueryData(bindingKey, [
      binding,
      { ...binding, part: "request", descriptorSetId: "descriptor-other" },
    ]);

    const { result } = renderHook(() => useDeleteProtobufDescriptorSet(), {
      wrapper: createWrapper(queryClient),
    });
    await act(async () => {
      await result.current.mutateAsync("descriptor-1");
    });

    expect(useProtobufQueryVersionStore.getState().descriptorVersion).toBe(1);
    expect(useProtobufQueryVersionStore.getState().bindingVersion).toBe(1);
    const cached = queryClient.getQueryData<ProtobufSessionBinding[]>(bindingKey);
    expect(cached?.map((entry) => entry.descriptorSetId)).toEqual(["descriptor-other"]);
    expect(queryClient.getQueryState(bindingKey)?.isInvalidated).toBe(true);
  });

  it("updates the bindings cache and binding version after confirmation", async () => {
    const confirmed: ProtobufSessionBinding = {
      ...binding,
      bindingVersion: `${SHA_B}:2026-12-20T00:02:00Z`,
      descriptorSha256: SHA_B,
      descriptorSetId: "descriptor-2",
      messageType: "demo.OtherResponse",
    };
    commandMocks.confirmProtobufSessionBinding.mockResolvedValue(confirmed);
    const bindingKey = buildProtobufSessionBindingsQueryKey("session-1", 0, 0);
    queryClient.setQueryData(bindingKey, []);
    const input = {
      sessionId: "session-1",
      part: "response" as const,
      descriptorSetId: "descriptor-2",
      messageType: "demo.OtherResponse",
    };

    const { result } = renderHook(() => useConfirmProtobufSessionBinding(), {
      wrapper: createWrapper(queryClient),
    });
    await act(async () => {
      await result.current.mutateAsync(input);
    });

    expect(commandMocks.confirmProtobufSessionBinding.mock.calls[0]?.[0]).toEqual(input);
    expect(useProtobufQueryVersionStore.getState().bindingVersion).toBe(1);
    expect(queryClient.getQueryData<ProtobufSessionBinding[]>(bindingKey)).toEqual([confirmed]);
    expect(queryClient.getQueryState(bindingKey)?.isInvalidated).toBe(true);
  });

  it("removes a deleted session binding from the cache and bumps the version", async () => {
    commandMocks.deleteProtobufSessionBinding.mockResolvedValue(true);
    const bindingKey = buildProtobufSessionBindingsQueryKey("session-1", 0, 0);
    queryClient.setQueryData(bindingKey, [
      binding,
      { ...binding, part: "request", messageType: "demo.Request" },
    ]);

    const { result } = renderHook(() => useDeleteProtobufSessionBinding(), {
      wrapper: createWrapper(queryClient),
    });
    await act(async () => {
      await result.current.mutateAsync({ sessionId: "session-1", part: "response" });
    });

    expect(useProtobufQueryVersionStore.getState().bindingVersion).toBe(1);
    expect(queryClient.getQueryData<ProtobufSessionBinding[]>(bindingKey)).toEqual([
      expect.objectContaining({ part: "request" }),
    ]);
    expect(queryClient.getQueryState(bindingKey)?.isInvalidated).toBe(true);
  });
});
