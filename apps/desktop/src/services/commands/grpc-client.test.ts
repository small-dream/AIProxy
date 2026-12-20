import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("./runtime", () => ({ isTauriRuntime: vi.fn(), reportCommandFailure: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";

import {
  cancelGrpcClientCall,
  halfCloseGrpcClientCall,
  sendGrpcClientMessage,
  startGrpcClientCall,
} from "./grpc-client";
import { isTauriRuntime } from "./runtime";

const started = {
  callId: "call-1",
  service: "test.EchoService",
  method: "Chat",
  path: "/test.EchoService/Chat",
  inputType: "test.Echo",
  outputType: "test.Echo",
  clientStreaming: true,
  serverStreaming: true,
};

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(isTauriRuntime).mockReturnValue(true);
});

describe("interactive gRPC command clients", () => {
  it("invokes start, send, half-close and cancel with the validated shape", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(started);
    const input = {
      callId: "call-1",
      url: "http://localhost:50051",
      methodPath: "/test.EchoService/Chat",
      descriptorSetId: "descriptor-1",
      metadata: [{ name: "x-test", value: "1" }],
      initialMessageJson: "{}",
    };
    await expect(startGrpcClientCall(input)).resolves.toEqual(started);
    expect(invoke).toHaveBeenCalledWith("start_grpc_client_call", { input });

    vi.mocked(invoke).mockResolvedValueOnce(undefined);
    await sendGrpcClientMessage({ callId: "call-1", messageJson: "{}" });
    expect(invoke).toHaveBeenLastCalledWith("send_grpc_client_message", {
      input: { callId: "call-1", messageJson: "{}" },
    });

    vi.mocked(invoke).mockResolvedValueOnce(true);
    await expect(halfCloseGrpcClientCall({ callId: "call-1" })).resolves.toBe(true);
    expect(invoke).toHaveBeenLastCalledWith("half_close_grpc_client_call", {
      input: { callId: "call-1" },
    });

    vi.mocked(invoke).mockResolvedValueOnce(false);
    await expect(cancelGrpcClientCall({ callId: "call-1" })).resolves.toBe(false);
    expect(invoke).toHaveBeenLastCalledWith("cancel_grpc_client_call", {
      input: { callId: "call-1" },
    });
  });

  it("surfaces malformed start results and coerces backend errors", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ callId: "call-1" });
    await expect(
      startGrpcClientCall({
        callId: "call-1",
        url: "http://localhost:50051",
        methodPath: "/test.EchoService/Chat",
        descriptorSetId: "descriptor-1",
        metadata: [],
      }),
    ).rejects.toMatchObject({ code: "INVALID_GRPC_CLIENT_PAYLOAD" });

    vi.mocked(invoke).mockRejectedValueOnce(
      JSON.stringify({ code: "GRPC_CALL_NOT_OPEN", message: "already closed" }),
    );
    await expect(
      sendGrpcClientMessage({ callId: "call-1", messageJson: "{}" }),
    ).rejects.toMatchObject({ code: "GRPC_CALL_NOT_OPEN", message: "already closed" });
  });

  it("requires the Tauri runtime in browser development mode", async () => {
    vi.mocked(isTauriRuntime).mockReturnValue(false);
    await expect(
      startGrpcClientCall({
        callId: "call-1",
        url: "http://localhost:50051",
        methodPath: "/test.EchoService/Chat",
        descriptorSetId: "descriptor-1",
        metadata: [],
      }),
    ).rejects.toMatchObject({ code: "DESKTOP_RUNTIME_REQUIRED" });
    expect(invoke).not.toHaveBeenCalled();
  });
});
