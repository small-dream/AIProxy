import type {
  LiveGrpcSnapshot,
  ProtobufDecodeResult,
  ProtobufFrame,
  ProtobufSessionBinding,
  SessionDetail,
  SessionSummary,
} from "@aiproxy/shared-types";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const commandMocks = vi.hoisted(() => ({
  confirmProtobufSessionBinding: vi.fn(),
  decodeSessionProtobuf: vi.fn(),
  deleteProtobufDescriptorSet: vi.fn(),
  deleteProtobufSessionBinding: vi.fn(),
  getLiveGrpcFrame: vi.fn(),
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

import { AppProviders } from "@/app/providers/AppProviders";
import { SessionInspectorProtobufPane } from "@/features/sessions/components/SessionInspectorProtobufPane";
import { useSessionCompletionStore } from "./session-completion.store";

const SHA_A = "a".repeat(64);

const descriptor = {
  id: "descriptor-1",
  name: "demo",
  fileName: "demo.pb",
  sha256: SHA_A,
  sizeBytes: 2048,
  createdAt: "2026-12-20T00:00:00Z",
  fileCount: 2,
  messageCount: 5,
  serviceCount: 1,
  packageNames: ["demo"],
  fileNames: ["demo.proto", "common.proto"],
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

const confirmedBinding: ProtobufSessionBinding = {
  sessionId: "grpc-session",
  part: "response",
  descriptorSetId: "descriptor-1",
  descriptorSha256: SHA_A,
  messageType: "demo.Response",
  serviceName: "demo.EchoService",
  methodName: "Echo",
  confirmedAt: "2026-12-20T00:01:00Z",
  bindingVersion: `${SHA_A}:2026-12-20T00:01:00Z`,
};

function grpcSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id: "grpc-session",
    method: "POST",
    host: "grpc.example.test",
    path: "/demo.EchoService/Echo",
    protocol: "https",
    applicationProtocol: "grpc",
    startedAt: "2026-12-20T00:00:00Z",
    finishedAt: "2026-12-20T00:00:01Z",
    durationMs: 100,
    sizeBytes: 128,
    statusCode: 200,
    url: "https://grpc.example.test/demo.EchoService/Echo",
    responseMimeType: "application/grpc",
    ...overrides,
  };
}

function rawProtobufSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  const summary = grpcSummary({
    path: "/upload",
    protocol: "https",
    responseMimeType: "application/x-protobuf",
    url: "https://api.example.test/upload",
    ...overrides,
  });
  delete summary.applicationProtocol;
  return summary;
}

function makeDetail(
  summary: SessionSummary,
  overrides: Partial<SessionDetail> = {},
): SessionDetail {
  return {
    id: summary.id,
    cookies: [],
    queryParams: [],
    requestHeaders: [
      { name: "content-type", value: summary.responseMimeType ?? "application/grpc" },
    ],
    responseHeaders: [
      { name: "content-type", value: summary.responseMimeType ?? "application/grpc" },
    ],
    summary,
    ...overrides,
  };
}

function baseResult(overrides: Partial<ProtobufDecodeResult> = {}): ProtobufDecodeResult {
  return {
    resolution: "confirmed",
    selection: {
      descriptorSetId: "descriptor-1",
      sha256: SHA_A,
      messageType: "demo.Response",
      service: "demo.EchoService",
      method: "Echo",
      source: "sessionBinding",
    },
    frames: [],
    status: { state: "ok", code: 0, source: "trailers" },
    bodyAvailability: "present",
    bodyCoverage: { complete: true, decodedDataFrameIndexes: [], reasons: {} },
    termination: { applicability: "responseRpc", trust: "valid", code: 0, source: "trailers" },
    partial: false,
    ...overrides,
  };
}

const dataFrame = (overrides: Partial<ProtobufFrame> = {}): ProtobufFrame => ({
  index: 0,
  kind: "data",
  offset: 5,
  length: 2,
  compressed: false,
  decoded: { ok: true },
  ...overrides,
});

function liveSnapshot(): LiveGrpcSnapshot {
  const frame = {
    sequence: 1,
    index: 0,
    kind: "data" as const,
    offset: 0,
    elapsedMs: 12,
    length: 2,
    available: true,
    compressed: false,
  };
  return {
    sessionId: "grpc-session",
    requestCount: 1,
    responseCount: 1,
    droppedCount: 0,
    issues: [],
    frames: [
      { ...frame, part: "request" },
      { ...frame, part: "response", sequence: 2, elapsedMs: 51 },
    ],
  };
}

function renderPane(
  session: SessionSummary,
  detail: SessionDetail | undefined,
  part: "request" | "response" = "response",
) {
  return render(
    <AppProviders>
      <SessionInspectorProtobufPane detail={detail} part={part} session={session} />
    </AppProviders>,
  );
}

function markCompleted(sessionId: string, sequence = 1) {
  useSessionCompletionStore.getState().recordSessionCompletion({ sessionId, sequence });
}

describe("SessionInspectorProtobufPane", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useSessionCompletionStore.getState().resetSessionCompletions();
    commandMocks.listLiveGrpcFrames.mockResolvedValue(null);
    commandMocks.getLiveGrpcFrame.mockResolvedValue({ hex: "0801" });
    commandMocks.listProtobufDescriptorSets.mockResolvedValue([descriptor]);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([]);
    commandMocks.listProtobufMessageTypes.mockResolvedValue({
      descriptorSetId: "descriptor-1",
      messageTypes: ["demo.Request", "demo.Response"],
    });
    commandMocks.decodeSessionProtobuf.mockResolvedValue(baseResult());
  });

  it("shows the pending live state and never requests a decode before completion", async () => {
    const summary = grpcSummary({ statusCode: 0 });
    renderPane(summary, makeDetail(summary));

    await waitFor(() =>
      expect(screen.getByTestId("protobuf-incomplete")).toHaveTextContent(
        "No live gRPC frames are available right now",
      ),
    );
    await waitFor(() => {
      expect(commandMocks.listProtobufSessionBindings).toHaveBeenCalled();
    });
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();
    expect(screen.queryByTestId("protobuf-bindings-required")).toBeNull();
  });

  it("shows both directions from pending request headers without reading any payload", async () => {
    const summary = grpcSummary({ statusCode: 0 });
    delete summary.applicationProtocol;
    delete summary.responseMimeType;
    commandMocks.listLiveGrpcFrames.mockResolvedValue(liveSnapshot());

    renderPane(summary, makeDetail(summary, { responseHeaders: [] }));

    expect(await screen.findByTestId("grpc-live-frame-1")).toHaveTextContent("Request");
    expect(screen.getByTestId("grpc-live-frame-2")).toHaveTextContent("Response");
    fireEvent.click(screen.getByRole("button", { name: "Responses 1" }));
    expect(screen.queryByTestId("grpc-live-frame-1")).toBeNull();
    expect(screen.getByTestId("grpc-live-frame-2")).toHaveTextContent("+51 ms");
    expect(commandMocks.getLiveGrpcFrame).not.toHaveBeenCalled();
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();
  });

  it("pins one frame and only decodes an unconfirmed preview on explicit request", async () => {
    const summary = grpcSummary({ statusCode: 0 });
    commandMocks.listLiveGrpcFrames.mockResolvedValue(liveSnapshot());
    commandMocks.getLiveGrpcFrame.mockResolvedValueOnce({ hex: "0801" }).mockResolvedValueOnce({
      hex: "0801",
      preview: {
        descriptorSetId: descriptor.id,
        messageType: "demo.Response",
        frame: dataFrame({ offset: 0, decoded: { text: "live-value" } }),
        partial: true,
      },
    });
    renderPane(summary, makeDetail(summary));

    fireEvent.click(await screen.findByTestId("grpc-live-frame-2"));

    expect(await screen.findByText(/00000005 +08 01/)).toBeInTheDocument();
    expect(commandMocks.getLiveGrpcFrame).toHaveBeenCalledWith({
      sessionId: summary.id,
      sequence: 2,
    });
    expect(screen.getByText("View paused")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Preview Unconfirmed Candidate" }));
    expect(await screen.findByText(/Unconfirmed preview \(view only\)/)).toBeInTheDocument();
    expect(screen.getByTestId("grpc-live-detail")).toHaveTextContent("live-value");
    expect(screen.getByTestId("grpc-live-detail")).toHaveTextContent("Partial result");
    expect(commandMocks.getLiveGrpcFrame).toHaveBeenLastCalledWith({
      sessionId: summary.id,
      sequence: 2,
      allowUnconfirmedPreview: true,
    });
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Resume Live" }));
    expect(screen.queryByTestId("grpc-live-detail")).toBeNull();
  });

  it("reports expired frame bytes instead of rendering an empty message", async () => {
    const summary = grpcSummary({ statusCode: 0 });
    commandMocks.listLiveGrpcFrames.mockResolvedValue(liveSnapshot());
    commandMocks.getLiveGrpcFrame.mockResolvedValueOnce(null);
    renderPane(summary, makeDetail(summary));

    fireEvent.click(await screen.findByTestId("grpc-live-frame-1"));

    expect(await screen.findByText(/This frame has left the live buffer/)).toBeInTheDocument();
    expect(screen.queryByText("The frame has an empty payload.")).toBeNull();
  });

  it("never polls the live gRPC buffer for pending bare Protobuf", async () => {
    const summary = rawProtobufSummary({ statusCode: 0 });

    renderPane(summary, makeDetail(summary));

    expect(await screen.findByTestId("protobuf-incomplete")).toBeInTheDocument();
    expect(commandMocks.listLiveGrpcFrames).not.toHaveBeenCalled();
  });

  it("requires an explicit type for bare Protobuf and never offers a guessed candidate preview", async () => {
    const summary = rawProtobufSummary();
    markCompleted(summary.id);
    renderPane(summary, makeDetail(summary));

    expect(await screen.findByTestId("protobuf-bindings-required")).toHaveTextContent(
      "No message type has been confirmed for this direction",
    );
    expect(
      screen.getByText(
        "Bare Protobuf is never auto-detected. Choose and confirm a message type for this session.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Preview Unconfirmed Candidate" })).toBeNull();
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();

    // The confirmation entry opens the descriptor manager dialog.
    fireEvent.click(screen.getByRole("button", { name: "Manage Descriptor Sets & Confirm Type" }));
    expect(await screen.findByRole("dialog")).toHaveTextContent("Protobuf Descriptor Sets");
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();
  });

  it("marks an unconfirmed gRPC candidate preview as view-only and requests it only on click", async () => {
    const summary = grpcSummary();
    markCompleted(summary.id);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        resolution: "candidate",
        selection: {
          descriptorSetId: "descriptor-1",
          sha256: SHA_A,
          messageType: "demo.Response",
          service: "demo.EchoService",
          method: "Echo",
          source: "rpcPath",
        },
        frames: [dataFrame({ decoded: { greeting: "hello" } })],
      }),
    );

    renderPane(summary, makeDetail(summary));

    expect(await screen.findByTestId("protobuf-bindings-required")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Preview Unconfirmed Candidate" }),
    ).toBeInTheDocument();
    expect(commandMocks.decodeSessionProtobuf).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Preview Unconfirmed Candidate" }));

    await waitFor(() => {
      expect(screen.getByTestId("protobuf-candidate-notice")).toBeInTheDocument();
    });
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledWith({
      allowUnconfirmedPreview: true,
      part: "response",
      sessionId: "grpc-session",
    });
    const notice = screen.getByTestId("protobuf-candidate-notice");
    expect(notice).toHaveTextContent("Unconfirmed preview (view only)");
    expect(notice).toHaveTextContent(
      "This decoding uses an unconfirmed candidate type. It is for viewing only and is not field evidence.",
    );
    expect(screen.getByTestId("protobuf-resolution-chip")).toHaveTextContent(
      "Unconfirmed preview (view only)",
    );
    const selection = screen.getByTestId("protobuf-selection-details");
    expect(selection).toHaveTextContent("demo");
    expect(selection).toHaveTextContent(`${SHA_A.slice(0, 12)}…`);
    expect(selection).toHaveTextContent("demo.Response");
    expect(selection).toHaveTextContent("demo.EchoService");
    expect(selection).toHaveTextContent("Echo");
    expect(screen.queryByText("Confirmed")).toBeNull();
  });

  it("renders a confirmed binding with decoded frames and preserves failed/trailer placeholders in order", async () => {
    const summary = grpcSummary();
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        frames: [
          dataFrame({ index: 0, offset: 5, length: 4, decoded: { id: "first" } }),
          dataFrame({
            index: 1,
            offset: 14,
            length: 3,
            decoded: null,
            error: { code: "PROTOBUF_DECODE_ERROR", message: "bad wire value", offset: 15 },
          }),
          {
            index: 2,
            kind: "trailer",
            offset: 22,
            length: 0,
            compressed: false,
            decoded: null,
          },
          dataFrame({ index: 3, offset: 27, length: 2, compressed: true, decoded: { id: "last" } }),
        ],
      }),
    );

    renderPane(summary, makeDetail(summary));

    await waitFor(() => {
      expect(screen.getByTestId("protobuf-frames")).toBeInTheDocument();
    });
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledWith({
      part: "response",
      sessionId: "grpc-session",
    });
    expect(screen.getByTestId("protobuf-resolution-chip")).toHaveTextContent("Confirmed");
    expect(screen.queryByTestId("protobuf-candidate-notice")).toBeNull();
    expect(screen.queryByTestId("protobuf-candidate-banner")).toBeNull();
    expect(screen.getByTestId("protobuf-grpc-status")).toHaveTextContent(
      "RPC succeeded (grpc-status 0).",
    );
    expect(screen.getByTestId("protobuf-grpc-status")).toHaveTextContent(
      "Termination evidence: Valid",
    );
    expect(screen.getByText("Body coverage is complete.")).toBeInTheDocument();
    expect(screen.getByText("Frames (4)")).toBeInTheDocument();

    const cards = screen.getAllByTestId(/^protobuf-frame-card-/);
    expect(cards.map((card) => card.getAttribute("data-testid"))).toEqual([
      "protobuf-frame-card-0",
      "protobuf-frame-card-1",
      "protobuf-frame-card-2",
      "protobuf-frame-card-3",
    ]);

    const first = cards[0] as HTMLElement;
    expect(first).toHaveTextContent("Frame 0");
    expect(first).toHaveTextContent("Data frame");
    expect(first).toHaveTextContent("Offset 5");
    expect(first).toHaveTextContent("Length 4");
    expect(first).toHaveTextContent("Not compressed");
    expect(first).toHaveTextContent("first");

    const failed = cards[1] as HTMLElement;
    expect(failed).toHaveTextContent("Frame 1");
    expect(failed).toHaveTextContent("Frame decode failed");
    expect(failed).toHaveTextContent("Error code: PROTOBUF_DECODE_ERROR");
    expect(failed).toHaveTextContent("Error message: bad wire value");
    expect(failed).toHaveTextContent("Error offset: 15");
    expect(failed).toHaveTextContent("No decoded value");

    const trailer = cards[2] as HTMLElement;
    expect(trailer).toHaveTextContent("Frame 2");
    expect(trailer).toHaveTextContent("Trailer frame");
    expect(trailer).toHaveTextContent("Trailer frame — no decoded message");

    const last = cards[3] as HTMLElement;
    expect(last).toHaveTextContent("Compressed");
    expect(last).toHaveTextContent("last");
  });

  it("shows candidate warning for a candidate result even if preview was not explicit", async () => {
    const summary = grpcSummary();
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        resolution: "candidate",
        selection: { descriptorSetId: "descriptor-1", messageType: "demo.Response" },
      }),
    );

    renderPane(summary, makeDetail(summary));

    expect(await screen.findByTestId("protobuf-candidate-notice")).toBeInTheDocument();
    expect(screen.queryByText("Confirmed")).toBeNull();
  });

  it.each([
    {
      label: "error",
      status: {
        state: "error" as const,
        code: 5,
        name: "NOT_FOUND",
        message: "missing",
        source: "trailers",
      },
      termination: {
        applicability: "responseRpc" as const,
        trust: "valid" as const,
        code: 5,
        source: "trailers",
      },
      expected: [
        "RPC failed with grpc-status 5.",
        "Status name: NOT_FOUND",
        "Status message: missing",
        "Source: trailers",
        "Termination evidence: Valid",
      ],
      severity: "error",
    },
    {
      label: "absent",
      status: { state: "absent" as const },
      termination: { applicability: "responseRpc" as const, trust: "absent" as const },
      expected: [
        "Response status unknown: no trustworthy gRPC status was captured.",
        "Termination evidence: Absent",
      ],
      severity: "warning",
    },
    {
      label: "invalid trust with code 0",
      status: { state: "ok" as const, code: 0 },
      termination: {
        applicability: "responseRpc" as const,
        trust: "invalid" as const,
        code: 0,
        reason: "trailer followed by data",
      },
      expected: [
        "Invalid gRPC termination structure. This response cannot be treated as successful.",
        "Termination evidence: Invalid",
        "Reason: trailer followed by data",
      ],
      severity: "error",
    },
    {
      label: "conflicting trust with code 0",
      status: { state: "ok" as const, code: 0 },
      termination: {
        applicability: "responseRpc" as const,
        trust: "conflicting" as const,
        code: 0,
        reason: "header and trailers disagree",
      },
      expected: [
        "Conflicting gRPC status sources. This response cannot be treated as successful.",
        "Termination evidence: Conflicting",
        "Reason: header and trailers disagree",
      ],
      severity: "error",
    },
  ])(
    "renders the gRPC status alert for $label",
    async ({ status, termination, expected, severity }) => {
      const summary = grpcSummary();
      markCompleted(summary.id);
      commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
      commandMocks.decodeSessionProtobuf.mockResolvedValue(baseResult({ status, termination }));

      renderPane(summary, makeDetail(summary));

      const alert = await screen.findByTestId("protobuf-grpc-status");
      for (const text of expected) {
        expect(alert).toHaveTextContent(text);
      }
      expect(alert.className.toLowerCase()).toContain(severity);
      expect(alert).not.toHaveTextContent("RPC succeeded");
    },
  );

  it("does not render a gRPC status alert or partial state for notApplicable termination", async () => {
    const summary = rawProtobufSummary();
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([
      { ...confirmedBinding, sessionId: summary.id, part: "response" },
    ]);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        status: { state: "absent" },
        termination: { applicability: "notApplicable" },
        frames: [dataFrame({ decoded: { ok: true } })],
      }),
    );

    renderPane(
      summary,
      makeDetail(summary, { responseBody: { base64Text: "AAAA", sizeBytes: 3 } }),
    );

    await waitFor(() => {
      expect(screen.getByTestId("protobuf-decoded-result")).toBeInTheDocument();
    });
    expect(screen.queryByTestId("protobuf-grpc-status")).toBeNull();
    expect(screen.queryByTestId("protobuf-partial-alert")).toBeNull();
    expect(screen.getByText("Body coverage is complete.")).toBeInTheDocument();
  });

  it("renders partial coverage with localized reasons", async () => {
    const summary = grpcSummary();
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        bodyCoverage: {
          complete: false,
          decodedDataFrameIndexes: [0],
          reasons: { captureTruncated: true, httpLayerUnresolved: true },
        },
        partial: true,
      }),
    );

    renderPane(summary, makeDetail(summary));

    const alert = await screen.findByTestId("protobuf-partial-alert");
    expect(alert).toHaveTextContent(
      "Partial result: coverage is incomplete. Do not treat missing fields as evidence.",
    );
    expect(screen.getByTestId("protobuf-partial-badge")).toHaveTextContent("Partial");
    expect(screen.getByText(/Body was truncated during capture\./)).toBeInTheDocument();
    expect(
      screen.getByText(/Outer HTTP content encoding could not be resolved/),
    ).toBeInTheDocument();
    expect(screen.getByText("Decoded data frame indexes: 0")).toBeInTheDocument();
    expect(screen.queryByText("Body coverage is complete.")).toBeNull();
  });

  it("does not present an unavailable body as zero frames or complete coverage", async () => {
    const summary = grpcSummary();
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        bodyAvailability: "bodyUnavailable",
        bodyAvailabilityReason: "captureBodyDropped",
        bodyCoverage: {
          complete: false,
          decodedDataFrameIndexes: [],
          reasons: { bodyUnavailable: true, captureTruncated: true },
        },
        frames: [],
        partial: true,
      }),
    );

    renderPane(summary, makeDetail(summary));

    await waitFor(() => {
      expect(screen.getByTestId("protobuf-partial-alert")).toBeInTheDocument();
    });
    expect(screen.getByText("Body availability: Unavailable")).toBeInTheDocument();
    expect(
      screen.getByText(/Body content was dropped by the capture budget\./),
    ).toBeInTheDocument();
    expect(screen.getByText(/Body content is unavailable\./)).toBeInTheDocument();
    expect(screen.queryByTestId("protobuf-empty-frames")).toBeNull();
    expect(screen.queryByText("No frames were decoded.")).toBeNull();
    expect(screen.queryByText("No body content was sent.")).toBeNull();
    expect(screen.queryByText("Body coverage is complete.")).toBeNull();
  });

  it("renders a provably empty body as an empty result with complete coverage", async () => {
    const summary = grpcSummary();
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        bodyAvailability: "provablyEmpty",
        bodyCoverage: { complete: true, decodedDataFrameIndexes: [], reasons: {} },
        frames: [],
        partial: false,
        termination: { applicability: "responseRpc", trust: "valid", code: 0, source: "headers" },
      }),
    );

    renderPane(summary, makeDetail(summary));

    expect(await screen.findByTestId("protobuf-empty-frames")).toHaveTextContent(
      "No body content was sent.",
    );
    expect(screen.queryByTestId("protobuf-partial-alert")).toBeNull();
    expect(screen.getByText("Body coverage is complete.")).toBeInTheDocument();
  });

  it("shows structured decode errors with a retry that recovers", async () => {
    const summary = grpcSummary();
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
    commandMocks.decodeSessionProtobuf
      .mockRejectedValueOnce({
        code: "HTTP_LAYER_UNRESOLVED",
        message: "outer content encoding cannot be resolved",
      })
      .mockResolvedValueOnce(baseResult({ frames: [dataFrame({ decoded: { ok: true } })] }));

    renderPane(summary, makeDetail(summary));

    const alert = await screen.findByTestId("protobuf-decode-error");
    expect(alert).toHaveTextContent("Failed to decode this session's Protobuf payload.");
    expect(alert).toHaveTextContent("outer content encoding cannot be resolved");
    expect(alert).toHaveTextContent("Error code: HTTP_LAYER_UNRESOLVED");
    expect(alert).toHaveTextContent(
      "The outer HTTP content encoding could not be resolved, so the payload was not decoded.",
    );

    fireEvent.click(within(alert).getByRole("button", { name: "Retry" }));

    await waitFor(() => {
      expect(screen.queryByTestId("protobuf-decode-error")).toBeNull();
      expect(screen.getByTestId("protobuf-frames")).toBeInTheDocument();
    });
    expect(commandMocks.decodeSessionProtobuf).toHaveBeenCalledTimes(2);
  });

  it("renders a bounded local hex preview and labels truncation", async () => {
    const summary = grpcSummary();
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
    const bytes = new Uint8Array(1500);
    for (let index = 0; index < bytes.length; index += 1) {
      bytes[index] = index % 256;
    }
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        frames: [dataFrame({ index: 0, offset: 5, length: 6, decoded: { ok: true } })],
        framing: {
          kind: "grpc",
          offsetBasis: "body",
          encodingLayer: "identity",
          bodyLayerSource: "identity",
          originalBodySizeBytes: bytes.length,
          decodedTransportSizeBytes: bytes.length,
        },
      }),
    );

    renderPane(
      summary,
      makeDetail(summary, {
        responseBody: {
          base64Text: Buffer.from(bytes).toString("base64"),
          mimeType: "application/grpc",
          sizeBytes: bytes.length,
        },
      }),
    );

    await screen.findByTestId("protobuf-frames");
    fireEvent.click(screen.getByRole("button", { name: "Show Hex Preview" }));

    expect(screen.getByTestId("protobuf-hex-truncated")).toHaveTextContent("Truncated at 1 KiB");
    const bodyHex = screen.getByTestId("protobuf-body-hex");
    const bodyLines = bodyHex.textContent?.split("\n") ?? [];
    expect(bodyLines).toHaveLength(64);
    expect(bodyLines[0]).toContain("00000000  00 01 02 03");

    const frameHex = screen.getByTestId("protobuf-frame-hex-0");
    expect(frameHex).toHaveTextContent("Raw frame bytes (first 1 KiB).");
    const frameHexContent = within(frameHex).getByTestId("protobuf-frame-hex-content");
    expect(frameHexContent.textContent).toContain("00000005  05 06 07 08 09 0a 0b 0c 0d 0e 0f");
    expect(within(frameHex).queryByTestId("protobuf-hex-truncated")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Hide Hex Preview" }));
    expect(screen.queryByTestId("protobuf-body-hex")).toBeNull();
  });

  it("does not fabricate frame hex bytes for a decoded-offset transport", async () => {
    const summary = grpcSummary({ responseMimeType: "application/grpc-web-text" });
    markCompleted(summary.id);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([confirmedBinding]);
    commandMocks.decodeSessionProtobuf.mockResolvedValue(
      baseResult({
        frames: [dataFrame({ index: 0, offset: 0, length: 4, decoded: { ok: true } })],
        framing: {
          kind: "grpcWebText",
          offsetBasis: "decoded",
          encodingLayer: "base64",
          bodyLayerSource: "identity",
          originalBodySizeBytes: 12,
          decodedTransportSizeBytes: 9,
        },
      }),
    );

    renderPane(
      summary,
      makeDetail(summary, {
        responseBody: {
          inlineText: "AAAAAA==",
          mimeType: "application/grpc-web-text",
          sizeBytes: 8,
        },
      }),
    );

    await screen.findByTestId("protobuf-frames");
    fireEvent.click(screen.getByRole("button", { name: "Show Hex Preview" }));

    expect(screen.getByTestId("protobuf-frame-hex-0")).toHaveTextContent(
      "Hex preview is unavailable for this frame because its offset basis is not the captured body.",
    );
    expect(screen.getByTestId("protobuf-body-hex").textContent).toContain("00000000  41 41 41 41");
  });
});
