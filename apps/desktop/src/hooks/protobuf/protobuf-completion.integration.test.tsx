import type {
  ProtobufDecodeResult,
  ProtobufSessionBinding,
  SessionDetail,
  SessionSummary,
} from "@aiproxy/shared-types";
import { act, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const commandMocks = vi.hoisted(() => ({
  confirmProtobufSessionBinding: vi.fn(),
  decodeSessionProtobuf: vi.fn(),
  deleteProtobufDescriptorSet: vi.fn(),
  deleteProtobufSessionBinding: vi.fn(),
  importProtobufDescriptorSet: vi.fn(),
  importProtobufProtoFile: vi.fn(),
  listLiveGrpcFrames: vi.fn(),
  listProtobufDescriptorSets: vi.fn(),
  listProtobufMessageTypes: vi.fn(),
  listProtobufSessionBindings: vi.fn(),
  listSessionCompletionRecords: vi.fn(),
  getSessionDetail: vi.fn(),
  getSessionDetailContent: vi.fn(),
  isCapturedSessionNotFoundError: vi.fn(() => false),
  setMenuLocale: vi.fn(async () => undefined),
}));

const eventHarness = vi.hoisted(() => {
  const handlers: Record<string, (payload: unknown) => void> = {};
  const subscribe = (name: string) =>
    vi.fn((callback: (payload: unknown) => void) => {
      handlers[name] = callback;
      return Promise.resolve(() => {});
    });
  return {
    handlers,
    onEncryptedTunnelUpsert: subscribe("encrypted-tunnel-upsert"),
    onEncryptedTunnelsRemoved: subscribe("encrypted-tunnels-removed"),
    onSessionCompleted: subscribe("session-completed"),
    onSessionRemove: subscribe("session-remove"),
    onSessionUpsert: subscribe("session-upsert"),
    onSessionsCleared: subscribe("sessions-cleared"),
    onSessionsClearCommitted: subscribe("sessions-clear-committed"),
    onSessionsRemoved: subscribe("sessions-removed"),
    onSessionsRestored: subscribe("sessions-restored"),
  };
});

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

vi.mock("@/services/events", () => ({
  onEncryptedTunnelUpsert: eventHarness.onEncryptedTunnelUpsert,
  onEncryptedTunnelsRemoved: eventHarness.onEncryptedTunnelsRemoved,
  onSessionCompleted: eventHarness.onSessionCompleted,
  onSessionRemove: eventHarness.onSessionRemove,
  onSessionUpsert: eventHarness.onSessionUpsert,
  onSessionsCleared: eventHarness.onSessionsCleared,
  onSessionsClearCommitted: eventHarness.onSessionsClearCommitted,
  onSessionsRemoved: eventHarness.onSessionsRemoved,
  onSessionsRestored: eventHarness.onSessionsRestored,
}));

import { AppProviders } from "@/app/providers/AppProviders";
import { SessionInspectorProtobufPane } from "@/features/sessions/components/SessionInspectorProtobufPane";
import { useSessionEvents } from "@/features/sessions/use-session-events";
import { useProtobufQueryVersionStore } from "./protobuf-version.store";
import { useSessionCompletionStore } from "./session-completion.store";

const SHA = "c".repeat(64);

const binding: ProtobufSessionBinding = {
  sessionId: "grpc-pending",
  part: "response",
  descriptorSetId: "descriptor-1",
  descriptorSha256: SHA,
  messageType: "demo.Response",
  serviceName: "demo.EchoService",
  methodName: "Echo",
  confirmedAt: "2026-12-20T00:01:00Z",
  bindingVersion: `${SHA}:2026-12-20T00:01:00Z`,
};

function terminalFailedSummary(): SessionSummary {
  return {
    id: "grpc-pending",
    method: "POST",
    host: "grpc.example.test",
    path: "/demo.EchoService/Echo",
    protocol: "https",
    applicationProtocol: "grpc",
    startedAt: "2026-12-20T00:00:00Z",
    finishedAt: "2026-12-20T00:00:00Z",
    durationMs: 50,
    sizeBytes: 0,
    statusCode: 0,
    failure: {
      origin: "upstream",
      kind: "timeout",
      message: "upstream deadline exceeded",
    },
    url: "https://grpc.example.test/demo.EchoService/Echo",
    responseMimeType: "application/grpc",
  };
}

function terminalFailedDetail(summary: SessionSummary): SessionDetail {
  return {
    id: summary.id,
    cookies: [],
    queryParams: [],
    requestHeaders: [{ name: "content-type", value: "application/grpc" }],
    responseHeaders: [{ name: "content-type", value: "application/grpc" }],
    summary,
  };
}

function decodeResult(marker: string): ProtobufDecodeResult {
  return {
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
        decoded: { versionMarker: marker },
      },
    ],
    status: { state: "error", code: 4, name: "DEADLINE_EXCEEDED", source: "trailers" },
    bodyAvailability: "present",
    bodyCoverage: { complete: true, decodedDataFrameIndexes: [0], reasons: {} },
    termination: {
      applicability: "responseRpc",
      trust: "valid",
      code: 4,
      source: "trailers",
    },
    partial: false,
  };
}

function CompletionHarness() {
  useSessionEvents();
  const summary = terminalFailedSummary();
  return (
    <SessionInspectorProtobufPane
      detail={terminalFailedDetail(summary)}
      part="response"
      session={summary}
    />
  );
}

function renderHarness() {
  return render(
    <AppProviders>
      <CompletionHarness />
    </AppProviders>,
  );
}

describe("Protobuf completion signal integration", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    for (const name of Object.keys(eventHarness.handlers)) {
      delete eventHarness.handlers[name];
    }
    useSessionCompletionStore.getState().resetSessionCompletions();
    useProtobufQueryVersionStore.getState().resetProtobufQueryVersions();
    commandMocks.listSessionCompletionRecords.mockResolvedValue([]);
    commandMocks.listLiveGrpcFrames.mockResolvedValue({
      sessionId: "grpc-pending",
      requestCount: 0,
      responseCount: 0,
      droppedCount: 0,
      frames: [],
      issues: [],
    });
    commandMocks.listProtobufDescriptorSets.mockResolvedValue([]);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([binding]);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(decodeResult("initial-version"));
  });

  it("hydrates historical completion records and decodes a status-code-0 terminal failure", async () => {
    commandMocks.listSessionCompletionRecords.mockResolvedValue([
      { sessionId: "grpc-pending", sequence: 1 },
    ]);

    renderHarness();

    await waitFor(() => {
      expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledWith({
        part: "response",
        sessionId: "grpc-pending",
      });
    });
    expect(await screen.findByTestId("protobuf-frames")).toBeInTheDocument();
    expect(screen.queryByTestId("protobuf-incomplete")).toBeNull();
    expect(screen.getByTestId("protobuf-grpc-status")).toHaveTextContent(
      "RPC failed with grpc-status 4.",
    );
    expect(screen.getByTestId("protobuf-grpc-status")).not.toHaveTextContent("RPC succeeded");
  });

  it("ignores a pre-clear snapshot and reloads committed completions after a failed clear", async () => {
    const records = [
      { sessionId: "evicted", sequence: 2 },
      { sessionId: "grpc-pending", sequence: 8 },
    ];
    let release!: (value: typeof records) => void;
    commandMocks.listSessionCompletionRecords
      .mockReturnValueOnce(
        new Promise<typeof records>((resolve) => {
          release = resolve;
        }),
      )
      .mockResolvedValueOnce(records);
    renderHarness();
    await waitFor(() => expect(commandMocks.listSessionCompletionRecords).toHaveBeenCalledTimes(1));

    await act(async () => {
      eventHarness.handlers["sessions-cleared"]?.("2026-12-21T00:00:00Z");
      release(records);
      await Promise.resolve();
    });
    expect(useSessionCompletionStore.getState().size).toBe(0);

    act(() => {
      eventHarness.handlers["sessions-restored"]?.([terminalFailedSummary()]);
    });
    await waitFor(() => {
      expect(useSessionCompletionStore.getState().sequenceFor("grpc-pending")).toBe(8);
    });
    expect(useSessionCompletionStore.getState().sequenceFor("evicted")).toBeUndefined();
  });

  it("preserves confirmed completion sequences if the rollback reload also fails", async () => {
    commandMocks.listSessionCompletionRecords
      .mockResolvedValueOnce([{ sessionId: "grpc-pending", sequence: 4 }])
      .mockRejectedValueOnce({ code: "DB_BUSY", message: "Database busy" });
    renderHarness();
    await waitFor(() => {
      expect(useSessionCompletionStore.getState().sequenceFor("grpc-pending")).toBe(4);
    });

    await act(async () => {
      eventHarness.handlers["session-completed"]?.({ sessionId: "grpc-pending", sequence: 7 });
      eventHarness.handlers["sessions-cleared"]?.("2026-12-21T00:00:00Z");
      expect(useSessionCompletionStore.getState().size).toBe(0);
      eventHarness.handlers["sessions-restored"]?.([terminalFailedSummary()]);
    });

    expect(commandMocks.listSessionCompletionRecords).toHaveBeenCalledTimes(2);
    expect(useSessionCompletionStore.getState().sequenceFor("grpc-pending")).toBe(7);
    await waitFor(() => expect(screen.getByTestId("protobuf-frames")).toBeInTheDocument());
  });

  it("enables an already-open pending Inspector on session-completed and ignores session-upsert", async () => {
    commandMocks.decodeSessionProtobuf
      .mockResolvedValueOnce(decodeResult("first-version"))
      .mockResolvedValueOnce(decodeResult("second-version"));

    renderHarness();

    expect(await screen.findByTestId("protobuf-incomplete")).toBeInTheDocument();
    expect(await screen.findByTestId("grpc-live-timeline")).toBeInTheDocument();
    await waitFor(() => {
      expect(eventHarness.handlers["session-completed"]).toBeTypeOf("function");
      expect(eventHarness.handlers["session-upsert"]).toBeTypeOf("function");
    });
    expect(commandMocks.listSessionCompletionRecords).toHaveBeenCalled();
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();

    // A normal summary upsert with a positive status is not completion evidence.
    const updatedSummary = { ...terminalFailedSummary(), statusCode: 200, failure: undefined };
    act(() => {
      eventHarness.handlers["session-upsert"]?.(updatedSummary);
    });
    await new Promise((resolve) => setTimeout(resolve, 160));
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();
    expect(screen.getByTestId("protobuf-incomplete")).toBeInTheDocument();

    // The authoritative record arrives for the already-open session (statusCode stays 0).
    act(() => {
      eventHarness.handlers["session-completed"]?.({
        sessionId: "grpc-pending",
        sequence: 1,
      });
    });

    await waitFor(() => {
      expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId("protobuf-frames")).toBeInTheDocument();
    });
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenNthCalledWith(1, {
      part: "response",
      sessionId: "grpc-pending",
    });
    expect(screen.queryByTestId("protobuf-incomplete")).toBeNull();
    expect(screen.queryByTestId("grpc-live-timeline")).toBeNull();
    expect(screen.getByTestId("protobuf-decoded-result")).toHaveTextContent("first-version");

    // A replayed lower/equal sequence does not refetch or rewrite the result.
    act(() => {
      eventHarness.handlers["session-completed"]?.({
        sessionId: "grpc-pending",
        sequence: 1,
      });
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledTimes(1);

    // A later committed sequence (retry commit) refreshes the open Inspector.
    act(() => {
      eventHarness.handlers["session-completed"]?.({
        sessionId: "grpc-pending",
        sequence: 2,
      });
    });

    await waitFor(() => {
      expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledTimes(2);
      expect(screen.getByTestId("protobuf-decoded-result")).toHaveTextContent("second-version");
    });
  });

  it("does not start decoding before the authoritative signal even when a binding is cached", async () => {
    renderHarness();

    expect(await screen.findByTestId("protobuf-incomplete")).toBeInTheDocument();
    await waitFor(() => {
      expect(commandMocks.listProtobufSessionBindings).toHaveBeenCalled();
      expect(eventHarness.handlers["session-completed"]).toBeTypeOf("function");
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();
    expect(screen.queryByTestId("protobuf-frames")).toBeNull();
  });
});
