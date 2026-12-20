import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("./runtime", () => ({
  isTauriRuntime: vi.fn(),
  reportCommandFailure: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime, reportCommandFailure } from "./runtime";
import {
  confirmProtobufSessionBinding,
  decodeSessionProtobuf,
  deleteProtobufDescriptorSet,
  deleteProtobufSessionBinding,
  getLiveGrpcFrame,
  importProtobufDescriptorSet,
  importProtobufProtoFile,
  listLiveGrpcFrames,
  listProtobufDescriptorSets,
  listProtobufMessageTypes,
  listProtobufSessionBindings,
  listSessionCompletionRecords,
} from "./protobuf";

const SHA = "a".repeat(64);

const descriptorSummary = {
  id: "descriptor-1",
  name: "demo",
  fileName: "demo.pb",
  sha256: SHA,
  sizeBytes: 120,
  createdAt: "2026-12-20T00:00:00Z",
  fileCount: 1,
  messageCount: 2,
  serviceCount: 1,
  packageNames: ["demo"],
  fileNames: ["demo.proto"],
  methods: [
    {
      service: "demo.EchoService",
      method: "Echo",
      path: "/demo.EchoService/Echo",
      inputType: "demo.Request",
      outputType: "demo.Response",
      clientStreaming: false,
      serverStreaming: false,
    },
  ],
};

const binding = {
  sessionId: "session-1",
  part: "response",
  descriptorSetId: "descriptor-1",
  descriptorSha256: SHA,
  messageType: "demo.Response",
  serviceName: "demo.EchoService",
  methodName: "Echo",
  confirmedAt: "2026-12-20T00:01:00Z",
  bindingVersion: `${SHA}:2026-12-20T00:01:00Z`,
};

const decodeResult = {
  resolution: "confirmed",
  selection: {
    descriptorSetId: "descriptor-1",
    sha256: SHA,
    messageType: "demo.Response",
    service: "demo.EchoService",
    method: "Echo",
    source: "sessionBinding",
  },
  frames: [
    {
      index: 0,
      kind: "data",
      offset: 5,
      length: 2,
      compressed: false,
      decoded: { ok: true },
    },
  ],
  status: { state: "ok", code: 0, source: "trailers" },
  bodyAvailability: "present",
  bodyCoverage: { complete: true, decodedDataFrameIndexes: [0], reasons: {} },
  termination: { applicability: "responseRpc", trust: "valid", code: 0, source: "trailers" },
  partial: false,
};

describe("protobuf commands", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("lists descriptor sets with a no-argument invoke and parses the summaries", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([descriptorSummary]);

    const sets = await listProtobufDescriptorSets();

    expect(invoke).toHaveBeenCalledWith("list_protobuf_descriptor_sets");
    expect(sets).toEqual([descriptorSummary]);
  });

  it("rejects a live snapshot that belongs to another session", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      sessionId: "other-session",
      requestCount: 0,
      responseCount: 0,
      droppedCount: 0,
      frames: [],
      issues: [],
    });

    await expect(listLiveGrpcFrames("session-1")).rejects.toMatchObject({
      code: "INVALID_PROTOBUF_PAYLOAD",
    });
    expect(invoke).toHaveBeenCalledWith("list_live_grpc_frames", {
      input: { sessionId: "session-1" },
    });
  });

  it("rejects a live candidate preview unless explicitly requested", async () => {
    const result = {
      hex: "0801",
      preview: {
        descriptorSetId: descriptorSummary.id,
        messageType: "demo.Response",
        frame: decodeResult.frames[0],
        partial: false,
      },
    };
    const input = { sessionId: "session-1", sequence: 1 };
    vi.mocked(invoke).mockResolvedValue(result);

    await expect(getLiveGrpcFrame(input)).rejects.toMatchObject({
      code: "INVALID_PROTOBUF_PAYLOAD",
    });
    await expect(getLiveGrpcFrame({ ...input, allowUnconfirmedPreview: true })).resolves.toEqual(
      result,
    );
    expect(invoke).toHaveBeenLastCalledWith("get_live_grpc_frame", {
      input: { ...input, allowUnconfirmedPreview: true },
    });
  });

  it("lists session bindings with the input wrapper for both scoped and unscoped calls", async () => {
    vi.mocked(invoke).mockResolvedValue([binding]);

    await listProtobufSessionBindings("session-1");
    await listProtobufSessionBindings();

    expect(invoke).toHaveBeenNthCalledWith(1, "list_protobuf_session_bindings", {
      input: { sessionId: "session-1" },
    });
    expect(invoke).toHaveBeenNthCalledWith(2, "list_protobuf_session_bindings", {
      input: {},
    });
  });

  it("imports a descriptor set and treats a cancelled picker as null", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      descriptorSet: descriptorSummary,
      duplicate: false,
    });
    await expect(importProtobufDescriptorSet()).resolves.toEqual({
      descriptorSet: descriptorSummary,
      duplicate: false,
    });
    expect(invoke).toHaveBeenCalledWith("import_protobuf_descriptor_set");

    vi.mocked(invoke).mockResolvedValueOnce(null);
    await expect(importProtobufDescriptorSet()).resolves.toBeNull();

    vi.mocked(invoke).mockResolvedValueOnce({
      descriptorSet: descriptorSummary,
      duplicate: true,
    });
    await expect(importProtobufProtoFile()).resolves.toEqual({
      descriptorSet: descriptorSummary,
      duplicate: true,
    });
    expect(invoke).toHaveBeenLastCalledWith("import_protobuf_proto_file");
  });

  it("deletes descriptor sets and session bindings with wrapped inputs", async () => {
    vi.mocked(invoke).mockResolvedValue(true);

    await expect(deleteProtobufDescriptorSet("descriptor-1")).resolves.toBe(true);
    await expect(
      deleteProtobufSessionBinding({ sessionId: "session-1", part: "request" }),
    ).resolves.toBe(true);

    expect(invoke).toHaveBeenNthCalledWith(1, "delete_protobuf_descriptor_set", {
      input: { descriptorSetId: "descriptor-1" },
    });
    expect(invoke).toHaveBeenNthCalledWith(2, "delete_protobuf_session_binding", {
      input: { sessionId: "session-1", part: "request" },
    });
  });

  it("rejects non-boolean delete results as structured contract errors", async () => {
    vi.mocked(invoke).mockResolvedValueOnce("yes");

    await expect(deleteProtobufDescriptorSet("descriptor-1")).rejects.toMatchObject({
      code: "INVALID_PROTOBUF_PAYLOAD",
    });
    expect(reportCommandFailure).toHaveBeenCalledWith(
      "delete_protobuf_descriptor_set",
      expect.objectContaining({ code: "INVALID_PROTOBUF_PAYLOAD" }),
      { descriptorSetId: "descriptor-1" },
    );
  });

  it("lists message types and rejects a mismatched descriptor result", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      descriptorSetId: "descriptor-1",
      messageTypes: ["demo.Request", "demo.Response"],
    });

    await expect(listProtobufMessageTypes("descriptor-1")).resolves.toEqual({
      descriptorSetId: "descriptor-1",
      messageTypes: ["demo.Request", "demo.Response"],
    });
    expect(invoke).toHaveBeenCalledWith("list_protobuf_message_types", {
      input: { descriptorSetId: "descriptor-1" },
    });

    vi.mocked(invoke).mockResolvedValueOnce({
      descriptorSetId: "descriptor-other",
      messageTypes: ["demo.Request"],
    });
    await expect(listProtobufMessageTypes("descriptor-1")).rejects.toMatchObject({
      code: "INVALID_PROTOBUF_PAYLOAD",
    });
  });

  it("confirms a binding and decodes a session with the shared parsers", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(binding).mockResolvedValueOnce(decodeResult);
    const confirmInput = {
      sessionId: "session-1",
      part: "response" as const,
      descriptorSetId: "descriptor-1",
      messageType: "demo.Response",
    };

    await expect(confirmProtobufSessionBinding(confirmInput)).resolves.toEqual(binding);
    expect(invoke).toHaveBeenNthCalledWith(1, "confirm_protobuf_session_binding", {
      input: confirmInput,
    });

    const decodeInput = {
      sessionId: "session-1",
      part: "response" as const,
      allowUnconfirmedPreview: true,
    };
    await expect(decodeSessionProtobuf(decodeInput)).resolves.toEqual(decodeResult);
    expect(invoke).toHaveBeenNthCalledWith(2, "decode_session_protobuf", {
      input: decodeInput,
    });
  });

  it("reports malformed decode payloads as INVALID_PROTOBUF_PAYLOAD", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ resolution: "confirmed" });

    await expect(
      decodeSessionProtobuf({ sessionId: "session-1", part: "response" }),
    ).rejects.toMatchObject({ code: "INVALID_PROTOBUF_PAYLOAD" });
    expect(reportCommandFailure).toHaveBeenCalledWith(
      "decode_session_protobuf",
      expect.objectContaining({ code: "INVALID_PROTOBUF_PAYLOAD" }),
      expect.objectContaining({ sessionId: "session-1", part: "response" }),
    );
  });

  it("lists committed session completion records with a no-argument invoke", async () => {
    vi.mocked(invoke).mockResolvedValueOnce([{ sessionId: "session-1", sequence: 3 }]);

    await expect(listSessionCompletionRecords()).resolves.toEqual([
      { sessionId: "session-1", sequence: 3 },
    ]);
    expect(invoke).toHaveBeenCalledWith("list_session_completion_records");

    vi.mocked(invoke).mockResolvedValueOnce([{ sessionId: "session-1", sequence: -1 }]);
    await expect(listSessionCompletionRecords()).rejects.toMatchObject({
      code: "INVALID_PROTOBUF_PAYLOAD",
    });
  });

  it("rethrows backend errors with their structured code and reports them", async () => {
    const failure = { code: "SESSION_NOT_COMPLETED", message: "session is pending" };
    vi.mocked(invoke).mockRejectedValueOnce(failure);

    await expect(
      confirmProtobufSessionBinding({
        sessionId: "session-1",
        part: "response",
        descriptorSetId: "descriptor-1",
        messageType: "demo.Response",
      }),
    ).rejects.toMatchObject({ code: "SESSION_NOT_COMPLETED" });
    expect(reportCommandFailure).toHaveBeenCalledWith(
      "confirm_protobuf_session_binding",
      failure,
      expect.objectContaining({ sessionId: "session-1" }),
    );
  });

  it("returns empty reads in a non-Tauri runtime and rejects mutations", async () => {
    vi.mocked(isTauriRuntime).mockReturnValue(false);

    await expect(listProtobufDescriptorSets()).resolves.toEqual([]);
    await expect(listProtobufSessionBindings("session-1")).resolves.toEqual([]);
    await expect(listSessionCompletionRecords()).resolves.toEqual([]);
    await expect(listLiveGrpcFrames("session-1")).resolves.toBeNull();
    await expect(importProtobufDescriptorSet()).rejects.toMatchObject({
      code: "DESKTOP_RUNTIME_REQUIRED",
    });
    await expect(
      decodeSessionProtobuf({ sessionId: "session-1", part: "response" }),
    ).rejects.toMatchObject({ code: "DESKTOP_RUNTIME_REQUIRED" });

    expect(invoke).not.toHaveBeenCalled();
  });
});
