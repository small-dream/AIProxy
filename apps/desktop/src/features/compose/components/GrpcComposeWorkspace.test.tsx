import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { GrpcClientEvent, ProtobufDescriptorSetSummary } from "@aiproxy/shared-types";

import { AppProviders } from "@/app/providers/AppProviders";
import { useAppPreferencesStore } from "@/app/store/app-preferences.store";

import { GrpcComposeWorkspace } from "./GrpcComposeWorkspace";

const mocks = vi.hoisted(() => ({
  start: vi.fn(),
  send: vi.fn(),
  halfClose: vi.fn(),
  cancel: vi.fn(),
  importDescriptor: vi.fn(),
  importProto: vi.fn(),
  refetchDescriptors: vi.fn(),
  onEvent: vi.fn(),
  unlisten: vi.fn(),
  eventCallback: null as ((event: GrpcClientEvent) => void) | null,
  descriptors: [] as ProtobufDescriptorSetSummary[],
}));

vi.mock("@/services/commands", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/services/commands")>();
  return {
    ...actual,
    setMenuLocale: vi.fn().mockResolvedValue(undefined),
    startGrpcClientCall: mocks.start,
    sendGrpcClientMessage: mocks.send,
    halfCloseGrpcClientCall: mocks.halfClose,
    cancelGrpcClientCall: mocks.cancel,
  };
});

vi.mock("@/services/commands/runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/services/commands/runtime")>();
  return { ...actual, isTauriRuntime: () => true };
});

vi.mock("@/services/events", () => ({
  onGrpcClientEvent: (callback: (event: GrpcClientEvent) => void) => {
    mocks.eventCallback = callback;
    return Promise.resolve(mocks.unlisten);
  },
}));

vi.mock("@/hooks/protobuf/use-protobuf-queries", () => ({
  useProtobufDescriptorSets: () => ({
    data: mocks.descriptors,
    error: null,
    isError: false,
    isLoading: false,
    refetch: mocks.refetchDescriptors,
  }),
  useImportProtobufDescriptorSet: () => ({
    isPending: false,
    mutateAsync: mocks.importDescriptor,
  }),
  useImportProtobufProtoSource: () => ({
    isPending: false,
    mutateAsync: mocks.importProto,
  }),
}));

const descriptor: ProtobufDescriptorSetSummary = {
  id: "descriptor-1",
  name: "echo",
  fileName: "echo.pb",
  sha256: "a".repeat(64),
  sizeBytes: 100,
  createdAt: "2026-12-20T00:00:00Z",
  fileCount: 1,
  messageCount: 2,
  serviceCount: 1,
  packageNames: ["test"],
  fileNames: ["echo.proto"],
  methods: [
    {
      service: "test.EchoService",
      method: "Chat",
      path: "/test.EchoService/Chat",
      inputType: "test.Echo",
      outputType: "test.Echo",
      clientStreaming: true,
      serverStreaming: true,
    },
    {
      service: "test.EchoService",
      method: "Unary",
      path: "/test.EchoService/Unary",
      inputType: "test.Echo",
      outputType: "test.Echo",
      clientStreaming: false,
      serverStreaming: false,
    },
  ],
};

function renderWorkspace() {
  useAppPreferencesStore.getState().setLanguagePreference("en");
  return render(
    <AppProviders>
      <GrpcComposeWorkspace
        environmentSelector={null}
        substitute={(value) => value.replaceAll("{{host}}", "localhost")}
      />
    </AppProviders>,
  );
}

async function enterUrlAndStart() {
  fireEvent.change(screen.getByLabelText("Server URL"), {
    target: { value: "http://{{host}}:50051" },
  });
  const start = screen.getByRole("button", { name: "Start call" });
  await waitFor(() => expect(start).toBeEnabled());
  fireEvent.click(start);
  await waitFor(() => expect(mocks.start).toHaveBeenCalledTimes(1));
  return mocks.start.mock.calls[0]?.[0] as {
    callId: string;
    descriptorSetId: string;
    initialMessageJson?: string;
    metadata: { name: string; value: string }[];
    methodPath: string;
    url: string;
  };
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.descriptors = [descriptor];
  mocks.eventCallback = null;
  mocks.start.mockImplementation(async (input: { callId: string; initialMessageJson?: string }) => {
    // The backend emits the initial request event before the start command
    // resolves. Simulate that race to prove the hook buffers it.
    if (input.initialMessageJson !== undefined)
      mocks.eventCallback?.({
        callId: input.callId,
        sequence: 1,
        elapsedMs: 1,
        kind: "requestMessage",
        index: 0,
        sizeBytes: 2,
        message: { message: "hello" },
      });
    return {
      callId: input.callId,
      service: "test.EchoService",
      method: "Chat",
      path: "/test.EchoService/Chat",
      inputType: "test.Echo",
      outputType: "test.Echo",
      clientStreaming: true,
      serverStreaming: true,
    };
  });
  mocks.send.mockResolvedValue(undefined);
  mocks.halfClose.mockResolvedValue(true);
  mocks.cancel.mockResolvedValue(true);
  mocks.importDescriptor.mockResolvedValue(null);
  mocks.importProto.mockResolvedValue(null);
});

describe("GrpcComposeWorkspace", () => {
  it("retries a missed cancellation if start finishes after leaving the workbench", async () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    mocks.start.mockImplementationOnce(async ({ callId }: { callId: string }) => {
      await gate;
      return { ...descriptor.methods[0], callId };
    });
    mocks.cancel.mockResolvedValueOnce(false);
    const view = renderWorkspace();
    const { callId } = await enterUrlAndStart();

    view.unmount();
    await act(async () => {
      release();
    });

    await waitFor(() => expect(mocks.cancel).toHaveBeenCalledTimes(2));
    expect(mocks.cancel).toHaveBeenLastCalledWith({ callId });
  });

  it("unlocks the next call when terminal metadata is truncated", async () => {
    renderWorkspace();
    const { callId } = await enterUrlAndStart();
    await screen.findByTestId("grpc-client-message-request-0");

    act(() => {
      mocks.eventCallback?.({
        callId,
        sequence: 2,
        elapsedMs: 2,
        kind: "finished",
        ok: true,
        statusCode: 0,
        trailers: [],
        metadataTruncated: true,
        durationMs: 2,
      });
    });

    expect(await screen.findByText(/Only the first 256 entries/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start call" })).toBeEnabled();
  });

  it("fills a late response gap without reopening a finished call", async () => {
    renderWorkspace();
    const { callId } = await enterUrlAndStart();
    await screen.findByTestId("grpc-client-message-request-0");

    act(() => {
      mocks.eventCallback?.({
        callId,
        sequence: 3,
        elapsedMs: 3,
        kind: "finished",
        ok: true,
        statusCode: 0,
        trailers: [],
        durationMs: 3,
      });
      mocks.eventCallback?.({
        callId,
        sequence: 2,
        elapsedMs: 2,
        kind: "responseMessage",
        index: 0,
        sizeBytes: 2,
        message: {},
      });
    });

    expect(await screen.findByTestId("grpc-client-message-response-0")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start call" })).toBeEnabled();
  });

  it("opens a client stream without sending an empty request when the editor is blank", async () => {
    renderWorkspace();
    fireEvent.change(screen.getByLabelText("Message (Protobuf JSON)"), { target: { value: " " } });

    const input = await enterUrlAndStart();

    expect(input).not.toHaveProperty("initialMessageJson");
    expect(await screen.findByRole("button", { name: "Send message" })).toBeDisabled();
    expect(screen.queryByTestId("grpc-client-message-request-0")).not.toBeInTheDocument();
  });

  it("starts a client-streaming call, buffers an early event, sends, half-closes and shows status", async () => {
    renderWorkspace();
    const input = await enterUrlAndStart();
    expect(input).toMatchObject({
      url: "http://localhost:50051",
      methodPath: "/test.EchoService/Chat",
      descriptorSetId: "descriptor-1",
      initialMessageJson: "{}",
      metadata: [],
    });
    expect(input.callId).toBeTruthy();

    expect(await screen.findByTestId("grpc-client-message-request-0")).toHaveTextContent(
      '"message": "hello"',
    );
    expect(screen.getByRole("button", { name: "Send message" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "End requests" })).toBeInTheDocument();

    const editor = screen.getByLabelText("Message (Protobuf JSON)");
    fireEvent.change(editor, { target: { value: '{"message":"second"}' } });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    await waitFor(() =>
      expect(mocks.send).toHaveBeenCalledWith({
        callId: input.callId,
        messageJson: '{"message":"second"}',
      }),
    );
    await waitFor(() => expect(editor).toHaveValue("{}"));

    fireEvent.click(screen.getByRole("button", { name: "End requests" }));
    await waitFor(() => expect(mocks.halfClose).toHaveBeenCalledWith({ callId: input.callId }));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Send message" })).not.toBeInTheDocument(),
    );
    expect(screen.getByRole("button", { name: "Cancel call" })).toBeInTheDocument();

    act(() => {
      const base = { callId: input.callId, elapsedMs: 5 };
      mocks.eventCallback?.({
        ...base,
        sequence: 2,
        kind: "responseHeaders",
        headers: [{ name: "x-echo-header", value: "header-value" }],
      });
      mocks.eventCallback?.({
        ...base,
        sequence: 3,
        kind: "responseMessage",
        index: 0,
        sizeBytes: 12,
        message: { reply: "world" },
      });
      mocks.eventCallback?.({
        ...base,
        sequence: 4,
        kind: "finished",
        ok: true,
        statusCode: 0,
        statusName: "OK",
        trailers: [{ name: "x-echo-trailer", value: "trailer-value" }],
        durationMs: 18,
      });
    });

    expect(await screen.findByText("RPC succeeded")).toBeInTheDocument();
    expect(screen.getByTestId("grpc-client-message-response-0")).toHaveTextContent(
      '"reply": "world"',
    );
    expect(screen.getByText(/x-echo-header: header-value/)).toBeInTheDocument();
    expect(screen.getByText(/x-echo-trailer: trailer-value/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Cancel call" })).not.toBeInTheDocument();
  });

  it("formats a retained message only once across later stream updates and editor changes", async () => {
    const toJSON = vi.fn(() => ({ reply: "first" }));
    renderWorkspace();
    const { callId } = await enterUrlAndStart();
    await screen.findByTestId("grpc-client-message-request-0");
    act(() => {
      mocks.eventCallback?.({
        callId,
        sequence: 2,
        elapsedMs: 2,
        kind: "responseMessage",
        index: 0,
        sizeBytes: 5,
        message: { toJSON },
      });
    });
    expect(await screen.findByTestId("grpc-client-message-response-0")).toHaveTextContent(
      '"reply": "first"',
    );

    act(() => {
      mocks.eventCallback?.({
        callId,
        sequence: 3,
        elapsedMs: 3,
        kind: "responseMessage",
        index: 1,
        sizeBytes: 6,
        message: { reply: "second" },
      });
    });
    fireEvent.change(screen.getByLabelText("Message (Protobuf JSON)"), { target: { value: " " } });

    expect(await screen.findByTestId("grpc-client-message-response-1")).toHaveTextContent(
      '"reply": "second"',
    );
    expect(toJSON).toHaveBeenCalledTimes(1);
  });

  it("keeps the draft after a send failure and reports cancellation", async () => {
    mocks.send.mockRejectedValueOnce(new Error("message rejected locally"));
    renderWorkspace();
    const input = await enterUrlAndStart();
    const editor = screen.getByLabelText("Message (Protobuf JSON)");
    fireEvent.change(editor, { target: { value: '{"message":"keep-me"}' } });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    expect(await screen.findByText("message rejected locally")).toBeInTheDocument();
    expect(editor).toHaveValue('{"message":"keep-me"}');

    fireEvent.click(screen.getByRole("button", { name: "Cancel call" }));
    await waitFor(() => expect(mocks.cancel).toHaveBeenCalledWith({ callId: input.callId }));
    act(() => {
      mocks.eventCallback?.({
        callId: input.callId,
        sequence: 2,
        elapsedMs: 8,
        kind: "finished",
        ok: false,
        statusCode: 1,
        statusName: "CANCELLED",
        statusMessage: "The call was cancelled.",
        trailers: [],
        durationMs: 8,
      });
    });
    expect(await screen.findByText("Call cancelled")).toBeInTheDocument();
  });

  it("does not show streaming send controls for a unary method", async () => {
    mocks.descriptors = [
      { ...descriptor, methods: descriptor.methods.filter((method) => method.method === "Unary") },
    ];
    mocks.start.mockImplementationOnce(async (input: { callId: string }) => {
      mocks.eventCallback?.({
        callId: input.callId,
        sequence: 1,
        elapsedMs: 1,
        kind: "requestMessage",
        index: 0,
        sizeBytes: 2,
        message: { message: "hello" },
      });
      return {
        callId: input.callId,
        service: "test.EchoService",
        method: "Unary",
        path: "/test.EchoService/Unary",
        inputType: "test.Echo",
        outputType: "test.Echo",
        clientStreaming: false,
        serverStreaming: false,
      };
    });
    renderWorkspace();
    const input = await enterUrlAndStart();
    expect(input.methodPath).toBe("/test.EchoService/Unary");
    await screen.findByTestId("grpc-client-message-request-0");
    expect(screen.queryByRole("button", { name: "Send message" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "End requests" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Cancel call" })).toBeInTheDocument();

    act(() => {
      mocks.eventCallback?.({
        callId: input.callId,
        sequence: 2,
        elapsedMs: 3,
        kind: "finished",
        ok: false,
        statusCode: 5,
        statusName: "NOT_FOUND",
        statusMessage: "missing",
        trailers: [],
        durationMs: 9,
      });
    });
    expect(await screen.findByText("RPC failed")).toBeInTheDocument();
    expect(screen.getByText(/NOT_FOUND \(5\)/)).toBeInTheDocument();
  });
});
