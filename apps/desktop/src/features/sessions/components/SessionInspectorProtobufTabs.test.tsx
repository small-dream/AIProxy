import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const commandMocks = vi.hoisted(() => ({
  confirmProtobufSessionBinding: vi.fn(),
  decodeSessionProtobuf: vi.fn(),
  deleteProtobufDescriptorSet: vi.fn(),
  deleteProtobufSessionBinding: vi.fn(),
  importProtobufDescriptorSet: vi.fn(),
  importProtobufProtoFile: vi.fn(),
  listLiveGrpcFrames: vi.fn(async () => null),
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
import { useSessionCompletionStore } from "@/hooks/protobuf/session-completion.store";
import { SessionInspectorWorkspace } from "./SessionInspectorWorkspace";

function createSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id: "session-1",
    method: "POST",
    host: "api.example.com",
    path: "/demo.EchoService/Echo",
    protocol: "https",
    startedAt: "2026-12-20T00:00:00Z",
    finishedAt: "2026-12-20T00:00:01Z",
    durationMs: 100,
    sizeBytes: 128,
    statusCode: 200,
    url: "https://api.example.com/demo.EchoService/Echo",
    responseMimeType: "application/json",
    ...overrides,
  };
}

function createDetail(
  summary: SessionSummary,
  overrides: Partial<SessionDetail> = {},
): SessionDetail {
  return {
    id: summary.id,
    cookies: [],
    queryParams: [],
    requestHeaders: [
      { name: "content-type", value: summary.responseMimeType ?? "application/json" },
    ],
    responseHeaders: [
      { name: "content-type", value: summary.responseMimeType ?? "application/json" },
    ],
    summary,
    ...overrides,
  };
}

function renderWorkspace(
  session: SessionSummary,
  detail: SessionDetail,
  overrides: { requestTab?: "query" | "protobuf"; responseTab?: "overview" | "protobuf" } = {},
) {
  return render(
    <AppProviders>
      <SessionInspectorWorkspace
        detailErrorMessage={undefined}
        inspectorSplitRatio={0.4}
        isDetailLoading={false}
        onCopyCurl={undefined}
        onCopyUrl={undefined}
        onInspectorResizeStart={() => {}}
        onRepeat={undefined}
        onRequestCollapsedChange={() => {}}
        onRequestTabChange={() => {}}
        onResponseTabChange={() => {}}
        requestCollapsed={false}
        requestTab={overrides.requestTab ?? "query"}
        responseTab={overrides.responseTab ?? "overview"}
        selectedSession={session}
        selectedSessionDetail={detail}
        sessionSelectionNonce={0}
      />
    </AppProviders>,
  );
}

function tabLabels(tabListIndex: number): string[] {
  const tabLists = screen.getAllByRole("tablist");
  return within(tabLists[tabListIndex] as HTMLElement)
    .getAllByRole("tab")
    .map((tab) => tab.textContent);
}

describe("Protobuf Inspector tabs", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useSessionCompletionStore.getState().resetSessionCompletions();
    commandMocks.listProtobufDescriptorSets.mockResolvedValue([]);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([]);
    commandMocks.listProtobufMessageTypes.mockResolvedValue({
      descriptorSetId: "descriptor-1",
      messageTypes: [],
    });
  });

  it("shows the Protobuf tab for gRPC sessions in both request and response panes while keeping trailers", () => {
    const summary = createSummary({
      applicationProtocol: "grpc",
      responseMimeType: "application/grpc",
    });
    const detail = createDetail(summary, {
      responseHeaders: [{ name: "content-type", value: "application/grpc" }],
      trailers: [{ name: "grpc-status", value: "0" }],
    });

    renderWorkspace(summary, detail);

    expect(tabLabels(0)).toEqual(["Query", "Form", "Body", "Protobuf", "Headers", "Raw"]);
    expect(tabLabels(1)).toEqual([
      "Overview",
      "Protobuf",
      "Headers",
      "Raw",
      "Automation",
      "Trailers",
    ]);
  });

  it("shows the Protobuf tab for gRPC-Web and bare Protobuf sessions", () => {
    const summary = createSummary({
      responseMimeType: "application/grpc-web+proto",
    });
    const detail = createDetail(summary, {
      requestHeaders: [{ name: "content-type", value: "application/grpc-web+proto" }],
      responseHeaders: [{ name: "content-type", value: "application/grpc-web+proto" }],
    });

    const view = renderWorkspace(summary, detail);
    expect(tabLabels(0)).toContain("Protobuf");
    expect(tabLabels(1)).toContain("Protobuf");
    view.unmount();

    const bare = createSummary({
      protocol: "https",
      responseMimeType: "application/x-protobuf",
    });
    const bareDetail = createDetail(bare, {
      requestHeaders: [{ name: "content-type", value: "application/x-protobuf" }],
      responseHeaders: [{ name: "content-type", value: "application/x-protobuf" }],
    });
    renderWorkspace(bare, bareDetail);
    expect(tabLabels(0)).toContain("Protobuf");
    expect(tabLabels(1)).toContain("Protobuf");
  });

  it("keeps the Protobuf tab hidden for non-Protobuf traffic", () => {
    const summary = createSummary();
    renderWorkspace(summary, createDetail(summary));

    expect(tabLabels(0)).toEqual(["Query", "Form", "Body", "Headers", "Raw"]);
    expect(tabLabels(1)).toEqual(["Overview", "JSON", "JSON Text", "Headers", "Raw", "Automation"]);
  });

  it("renders the Protobuf pane inside the response tab when selected", async () => {
    const summary = createSummary({
      applicationProtocol: "grpc",
      responseMimeType: "application/grpc",
    });
    const detail = createDetail(summary, {
      responseHeaders: [{ name: "content-type", value: "application/grpc" }],
      trailers: [{ name: "grpc-status", value: "0" }],
    });

    renderWorkspace(summary, detail, { responseTab: "protobuf" });

    expect(await screen.findByText("Protobuf Decoding")).toBeInTheDocument();
    expect(await screen.findByTestId("protobuf-incomplete")).toBeInTheDocument();
  });
});
