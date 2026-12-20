import type {
  ProtobufDescriptorSetSummary,
  ProtobufSessionBinding,
  SessionSummary,
} from "@aiproxy/shared-types";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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
import { ProtobufDescriptorManagerDialog } from "@/features/sessions/components/ProtobufDescriptorManagerDialog";
import { useProtobufQueryVersionStore } from "./protobuf-version.store";

const SHA_A = "a".repeat(64);

const descriptorA: ProtobufDescriptorSetSummary = {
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
  methods: [],
};

const sessionSummary: SessionSummary = {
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
};

const existingBinding: ProtobufSessionBinding = {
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

function renderDialog(onClose: () => void = () => {}) {
  return render(
    <AppProviders>
      <ProtobufDescriptorManagerDialog
        onClose={onClose}
        open
        part="response"
        session={sessionSummary}
      />
    </AppProviders>,
  );
}

async function chooseDescriptor(name: string) {
  const combobox = await screen.findByRole("combobox", { name: "Descriptor set" });
  fireEvent.mouseDown(combobox);
  fireEvent.click(await screen.findByRole("option", { name }));
}

async function chooseMessageType(name: string) {
  const combobox = await screen.findByRole("combobox", { name: "Message type" });
  await waitFor(() => {
    expect(combobox).not.toHaveAttribute("aria-disabled", "true");
  });
  fireEvent.mouseDown(combobox);
  fireEvent.click(await screen.findByRole("option", { name }));
}

describe("ProtobufDescriptorManagerDialog", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useProtobufQueryVersionStore.getState().resetProtobufQueryVersions();
    commandMocks.listProtobufDescriptorSets.mockResolvedValue([descriptorA]);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([]);
    commandMocks.listProtobufMessageTypes.mockResolvedValue({
      descriptorSetId: "descriptor-1",
      messageTypes: ["demo.Request", "demo.Response"],
    });
    commandMocks.importProtobufDescriptorSet.mockResolvedValue(null);
    commandMocks.importProtobufProtoFile.mockResolvedValue(null);
    commandMocks.deleteProtobufDescriptorSet.mockResolvedValue(true);
    commandMocks.confirmProtobufSessionBinding.mockResolvedValue(existingBinding);
    commandMocks.deleteProtobufSessionBinding.mockResolvedValue(true);
  });

  it("lists descriptor sets, loads message types on selection, and confirms the type for the session", async () => {
    commandMocks.listProtobufSessionBindings
      .mockResolvedValueOnce([])
      .mockResolvedValue([existingBinding]);
    renderDialog();

    const card = await screen.findByTestId("protobuf-descriptor-descriptor-1");
    expect(card).toHaveTextContent("demo");
    expect(card).toHaveTextContent("demo.pb");
    expect(card).toHaveTextContent(`${SHA_A.slice(0, 12)}…`);
    expect(card).toHaveTextContent("2.00 KB");
    expect(card).toHaveTextContent("Files: 2");
    expect(card).toHaveTextContent("Messages: 5");
    expect(card).toHaveTextContent("Services: 1");
    expect(screen.getByText("No types confirmed for this session yet.")).toBeInTheDocument();
    expect(screen.getByText("Current direction: Response")).toBeInTheDocument();
    expect(commandMocks.listProtobufMessageTypes).not.toHaveBeenCalled();

    await chooseDescriptor("demo");

    await waitFor(() => {
      expect(commandMocks.listProtobufMessageTypes).toHaveBeenCalledWith("descriptor-1");
    });
    expect(
      await screen.findByText(
        "This list is capped; refine the descriptor set if the message type is not shown.",
      ),
    ).toBeInTheDocument();

    const confirmButton = screen.getByRole("button", { name: "Confirm for This Session" });
    expect(confirmButton).toBeDisabled();

    await chooseMessageType("demo.Response");
    expect(confirmButton).toBeEnabled();

    fireEvent.click(confirmButton);

    await waitFor(() => {
      expect(screen.getByTestId("protobuf-manager-feedback")).toHaveTextContent(
        "Message type confirmed for this session.",
      );
    });
    expect(commandMocks.confirmProtobufSessionBinding.mock.calls[0]?.[0]).toEqual({
      descriptorSetId: "descriptor-1",
      messageType: "demo.Response",
      part: "response",
      sessionId: "grpc-session",
    });
    const bindingCard = await screen.findByTestId("protobuf-binding-response");
    expect(bindingCard).toHaveTextContent("Response · demo.Response");
    expect(bindingCard).toHaveTextContent("demo");
    expect(bindingCard).toHaveTextContent(`${SHA_A.slice(0, 12)}…`);
    expect(screen.getByRole("button", { name: "Remove binding" })).toBeInTheDocument();
    expect(useProtobufQueryVersionStore.getState().bindingVersion).toBe(1);
  });

  it("pre-fills the current binding and reports a backend confirmation error", async () => {
    commandMocks.listProtobufSessionBindings.mockResolvedValue([existingBinding]);
    commandMocks.confirmProtobufSessionBinding.mockRejectedValue({
      code: "SESSION_NOT_COMPLETED",
      message: "session grpc-session is not completed",
    });

    renderDialog();

    const descriptorSelect = await screen.findByRole("combobox", { name: "Descriptor set" });
    await waitFor(() => {
      expect(descriptorSelect).toHaveTextContent("demo");
    });
    await waitFor(() => {
      expect(screen.getByRole("combobox", { name: "Message type" })).toHaveTextContent(
        "demo.Response",
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "Confirm for This Session" }));

    const errorAlert = await screen.findByTestId("protobuf-manager-error");
    expect(errorAlert).toHaveTextContent("Failed to confirm message type.");
    expect(errorAlert).toHaveTextContent("session grpc-session is not completed");
    expect(errorAlert).toHaveTextContent("Error code: SESSION_NOT_COMPLETED");
    expect(errorAlert).toHaveTextContent(
      "This session is not completed yet. Wait for its final details to be stored.",
    );
  });

  it("reports duplicate imports, import cancellation, and structured import failures", async () => {
    commandMocks.importProtobufDescriptorSet.mockResolvedValueOnce({
      descriptorSet: descriptorA,
      duplicate: true,
    });
    renderDialog();

    fireEvent.click(await screen.findByRole("button", { name: "Import Descriptor Set" }));
    expect(await screen.findByTestId("protobuf-manager-feedback")).toHaveTextContent(
      "This descriptor set is already imported.",
    );
    expect(useProtobufQueryVersionStore.getState().descriptorVersion).toBe(1);

    commandMocks.importProtobufDescriptorSet.mockResolvedValueOnce(null);
    fireEvent.click(screen.getByRole("button", { name: "Import Descriptor Set" }));
    await waitFor(() => {
      expect(screen.queryByTestId("protobuf-manager-feedback")).toBeNull();
    });
    expect(useProtobufQueryVersionStore.getState().descriptorVersion).toBe(1);

    commandMocks.importProtobufDescriptorSet.mockRejectedValueOnce({
      code: "PROTOBUF_DESCRIPTOR_INVALID",
      message: "descriptor set bytes are malformed",
    });
    fireEvent.click(screen.getByRole("button", { name: "Import Descriptor Set" }));

    const errorAlert = await screen.findByTestId("protobuf-manager-error");
    expect(errorAlert).toHaveTextContent("Failed to import descriptor set.");
    expect(errorAlert).toHaveTextContent("descriptor set bytes are malformed");
    expect(errorAlert).toHaveTextContent("Error code: PROTOBUF_DESCRIPTOR_INVALID");
    expect(errorAlert).toHaveTextContent(
      "The descriptor set is invalid or missing. Re-import it and confirm the type again.",
    );
  });

  it("compiles a .proto source import and shows compile failure hints", async () => {
    commandMocks.importProtobufProtoFile.mockResolvedValueOnce({
      descriptorSet: { ...descriptorA, fileName: "demo.proto" },
      duplicate: false,
    });
    renderDialog();

    fireEvent.click(await screen.findByRole("button", { name: "Import .proto Source" }));
    expect(await screen.findByTestId("protobuf-manager-feedback")).toHaveTextContent(
      "Descriptor set imported.",
    );
    expect(commandMocks.importProtobufProtoFile).toHaveBeenCalledTimes(1);
    expect(commandMocks.importProtobufDescriptorSet).not.toHaveBeenCalled();
    expect(useProtobufQueryVersionStore.getState().descriptorVersion).toBe(1);

    commandMocks.importProtobufProtoFile.mockRejectedValueOnce({
      code: "PROTOBUF_PROTO_COMPILE_FAILED",
      message: "Failed to compile Protobuf .proto sources: syntax error",
    });
    fireEvent.click(screen.getByRole("button", { name: "Import .proto Source" }));
    const errorAlert = await screen.findByTestId("protobuf-manager-error");
    expect(errorAlert).toHaveTextContent("syntax error");
    expect(errorAlert).toHaveTextContent("Error code: PROTOBUF_PROTO_COMPILE_FAILED");
    expect(errorAlert).toHaveTextContent(
      "Could not compile the .proto source. Check its syntax, imports, and size limits.",
    );
  });

  it("requires confirmation before deleting a descriptor set and removes invalidated bindings", async () => {
    commandMocks.listProtobufDescriptorSets
      .mockResolvedValueOnce([descriptorA])
      .mockResolvedValue([]);
    commandMocks.listProtobufSessionBindings
      .mockResolvedValueOnce([existingBinding])
      .mockResolvedValue([]);
    renderDialog();

    await screen.findByTestId("protobuf-descriptor-descriptor-1");
    await screen.findByTestId("protobuf-binding-response");

    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(screen.getByText("Delete “demo”?")).toBeInTheDocument();
    expect(
      screen.getByText(
        "Deleting this descriptor set invalidates every session binding that references it. Confirmed types will need to be reconfirmed.",
      ),
    ).toBeInTheDocument();
    expect(commandMocks.deleteProtobufDescriptorSet).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByText("Delete “demo”?")).toBeNull();
    expect(commandMocks.deleteProtobufDescriptorSet).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete Descriptor Set" }));

    await waitFor(() => {
      expect(screen.getByTestId("protobuf-manager-feedback")).toHaveTextContent(
        "Descriptor set deleted.",
      );
    });
    expect(commandMocks.deleteProtobufDescriptorSet.mock.calls[0]?.[0]).toBe("descriptor-1");
    expect(useProtobufQueryVersionStore.getState().descriptorVersion).toBe(1);
    expect(useProtobufQueryVersionStore.getState().bindingVersion).toBe(1);
    await waitFor(() => {
      expect(screen.queryByTestId("protobuf-descriptor-descriptor-1")).toBeNull();
      expect(screen.queryByTestId("protobuf-binding-response")).toBeNull();
    });
    expect(screen.getByText("No descriptor sets imported yet.")).toBeInTheDocument();
    expect(screen.getByText("No types confirmed for this session yet.")).toBeInTheDocument();
  });

  it("removes an existing session binding and reports removal failures", async () => {
    commandMocks.listProtobufSessionBindings
      .mockResolvedValueOnce([existingBinding])
      .mockResolvedValue([]);
    commandMocks.deleteProtobufSessionBinding
      .mockRejectedValueOnce({ code: "DB_ERROR", message: "delete failed" })
      .mockResolvedValueOnce(true);
    renderDialog();

    await screen.findByTestId("protobuf-binding-response");
    fireEvent.click(screen.getByRole("button", { name: "Remove binding" }));

    const errorAlert = await screen.findByTestId("protobuf-manager-error");
    expect(errorAlert).toHaveTextContent("Failed to remove session binding.");
    expect(errorAlert).toHaveTextContent("delete failed");
    expect(screen.getByTestId("protobuf-binding-response")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Remove binding" }));
    await waitFor(() => {
      expect(screen.getByTestId("protobuf-manager-feedback")).toHaveTextContent(
        "Session binding removed.",
      );
    });
    expect(commandMocks.deleteProtobufSessionBinding.mock.calls[1]?.[0]).toEqual({
      part: "response",
      sessionId: "grpc-session",
    });
    await waitFor(() => {
      expect(screen.queryByTestId("protobuf-binding-response")).toBeNull();
    });
    expect(useProtobufQueryVersionStore.getState().bindingVersion).toBe(1);
  });

  it("shows descriptor, binding, and message type load errors with retry actions", async () => {
    commandMocks.listProtobufDescriptorSets.mockRejectedValueOnce({
      code: "DB_ERROR",
      message: "descriptor query failed",
    });
    commandMocks.listProtobufSessionBindings.mockRejectedValueOnce({
      code: "DB_ERROR",
      message: "binding query failed",
    });
    commandMocks.listProtobufMessageTypes.mockRejectedValueOnce({
      code: "DB_ERROR",
      message: "message types failed",
    });
    commandMocks.listProtobufDescriptorSets.mockResolvedValue([descriptorA]);
    commandMocks.listProtobufSessionBindings.mockResolvedValue([]);
    commandMocks.listProtobufMessageTypes.mockResolvedValue({
      descriptorSetId: "descriptor-1",
      messageTypes: ["demo.Request"],
    });

    renderDialog();

    const descriptorError = await screen.findByText("Failed to load descriptor sets.");
    expect(descriptorError).toBeInTheDocument();
    expect(screen.getByText("descriptor query failed")).toBeInTheDocument();
    expect(screen.getByText("Failed to load session bindings.")).toBeInTheDocument();
    expect(screen.getByText("binding query failed")).toBeInTheDocument();

    const descriptorAlert = descriptorError.closest('[role="alert"]') as HTMLElement;
    fireEvent.click(within(descriptorAlert).getByRole("button", { name: "Retry" }));
    expect(await screen.findByTestId("protobuf-descriptor-descriptor-1")).toBeInTheDocument();

    const bindingAlert = screen
      .getByText("Failed to load session bindings.")
      .closest('[role="alert"]') as HTMLElement;
    fireEvent.click(within(bindingAlert).getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("No types confirmed for this session yet.")).toBeInTheDocument();

    await chooseDescriptor("demo");
    const typesError = await screen.findByText("Failed to load message types.");
    expect(typesError).toBeInTheDocument();
    expect(screen.getByText("message types failed")).toBeInTheDocument();
    const typesAlert = typesError.closest('[role="alert"]') as HTMLElement;
    fireEvent.click(within(typesAlert).getByRole("button", { name: "Retry" }));
    const messageTypeSelect = screen.getByRole("combobox", { name: "Message type" });
    await waitFor(() => {
      expect(messageTypeSelect).not.toHaveAttribute("aria-disabled", "true");
    });
    fireEvent.mouseDown(messageTypeSelect);
    expect(await screen.findByRole("option", { name: "demo.Request" })).toBeInTheDocument();
  });

  it("closes through the dialog action", async () => {
    const onClose = vi.fn();
    renderDialog(onClose);
    await screen.findByTestId("protobuf-descriptor-descriptor-1");
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
