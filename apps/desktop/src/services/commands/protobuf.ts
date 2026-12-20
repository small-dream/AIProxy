import { invoke } from "@tauri-apps/api/core";

import {
  coerceAppError,
  parseImportProtobufDescriptorSetResult,
  parseLiveGrpcFrameDetail,
  parseLiveGrpcSnapshot,
  parseProtobufDecodeResult,
  parseProtobufDescriptorSetSummaries,
  parseProtobufMessageTypes,
  parseProtobufSessionBinding,
  parseProtobufSessionBindings,
  parseSessionCompletionRecords,
  type ConfirmProtobufSessionBindingInput,
  type DecodeSessionProtobufInput,
  type GetLiveGrpcFrameInput,
  type ImportProtobufDescriptorSetResult,
  type LiveGrpcFrameDetail,
  type LiveGrpcSnapshot,
  type ProtobufDecodeResult,
  type ProtobufDescriptorSetSummary,
  type ProtobufMessageTypes,
  type ProtobufPart,
  type ProtobufSessionBinding,
  type SessionCompletionRecord,
} from "@aiproxy/shared-types";

import { logDevDebug } from "@/services/logger/dev-logger";

import { AppCommandError } from "./errors";
import { isTauriRuntime, reportCommandFailure } from "./runtime";

const DESKTOP_RUNTIME_REQUIRED_MESSAGE = "Protobuf decoding requires the Tauri desktop runtime.";

function requireDesktopRuntime(commandName: string): void {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", `${commandName}_bypassed_non_tauri_runtime`);
    throw new AppCommandError("DESKTOP_RUNTIME_REQUIRED", DESKTOP_RUNTIME_REQUIRED_MESSAGE);
  }
}

export async function listProtobufDescriptorSets(): Promise<ProtobufDescriptorSetSummary[]> {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "list_protobuf_descriptor_sets_bypassed_non_tauri_runtime");
    return [];
  }

  try {
    const payload = await invoke<unknown>("list_protobuf_descriptor_sets");
    return parseProtobufDescriptorSetSummaries(payload);
  } catch (error) {
    reportCommandFailure("list_protobuf_descriptor_sets", error);
    throw coerceAppError(error);
  }
}

/**
 * Opens the backend descriptor file picker. A cancelled picker resolves to
 * `null`; a duplicate import resolves to the existing summary with
 * `duplicate: true`.
 */
export async function importProtobufDescriptorSet(): Promise<ImportProtobufDescriptorSetResult | null> {
  requireDesktopRuntime("import_protobuf_descriptor_set");

  try {
    const payload = await invoke<unknown>("import_protobuf_descriptor_set");
    if (payload === null || payload === undefined) {
      return null;
    }
    return parseImportProtobufDescriptorSetResult(payload);
  } catch (error) {
    reportCommandFailure("import_protobuf_descriptor_set", error);
    throw coerceAppError(error);
  }
}

export async function importProtobufProtoFile(): Promise<ImportProtobufDescriptorSetResult | null> {
  requireDesktopRuntime("import_protobuf_proto_file");

  try {
    const payload = await invoke<unknown>("import_protobuf_proto_file");
    if (payload === null || payload === undefined) {
      return null;
    }
    return parseImportProtobufDescriptorSetResult(payload);
  } catch (error) {
    reportCommandFailure("import_protobuf_proto_file", error);
    throw coerceAppError(error);
  }
}

export async function deleteProtobufDescriptorSet(descriptorSetId: string): Promise<boolean> {
  requireDesktopRuntime("delete_protobuf_descriptor_set");

  try {
    const payload = await invoke<unknown>("delete_protobuf_descriptor_set", {
      input: { descriptorSetId },
    });
    if (typeof payload !== "boolean") {
      throw new AppCommandError(
        "INVALID_PROTOBUF_PAYLOAD",
        "The delete_protobuf_descriptor_set result must be a boolean.",
      );
    }
    return payload;
  } catch (error) {
    reportCommandFailure("delete_protobuf_descriptor_set", error, { descriptorSetId });
    throw coerceAppError(error);
  }
}

export async function listProtobufMessageTypes(
  descriptorSetId: string,
): Promise<ProtobufMessageTypes> {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "list_protobuf_message_types_bypassed_non_tauri_runtime");
    return { descriptorSetId, messageTypes: [] };
  }

  try {
    const payload = await invoke<unknown>("list_protobuf_message_types", {
      input: { descriptorSetId },
    });
    const result = parseProtobufMessageTypes(payload);
    if (result.descriptorSetId !== descriptorSetId) {
      throw new AppCommandError(
        "INVALID_PROTOBUF_PAYLOAD",
        "The list_protobuf_message_types result does not match the requested descriptor set.",
      );
    }
    return result;
  } catch (error) {
    reportCommandFailure("list_protobuf_message_types", error, { descriptorSetId });
    throw coerceAppError(error);
  }
}

export async function listProtobufSessionBindings(
  sessionId?: string,
): Promise<ProtobufSessionBinding[]> {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "list_protobuf_session_bindings_bypassed_non_tauri_runtime");
    return [];
  }

  try {
    const payload = await invoke<unknown>("list_protobuf_session_bindings", {
      input: sessionId ? { sessionId } : {},
    });
    return parseProtobufSessionBindings(payload);
  } catch (error) {
    reportCommandFailure("list_protobuf_session_bindings", error, { sessionId });
    throw coerceAppError(error);
  }
}

export async function confirmProtobufSessionBinding(
  input: ConfirmProtobufSessionBindingInput,
): Promise<ProtobufSessionBinding> {
  requireDesktopRuntime("confirm_protobuf_session_binding");

  try {
    const payload = await invoke<unknown>("confirm_protobuf_session_binding", { input });
    return parseProtobufSessionBinding(payload);
  } catch (error) {
    reportCommandFailure("confirm_protobuf_session_binding", error, {
      sessionId: input.sessionId,
      part: input.part,
      descriptorSetId: input.descriptorSetId,
      messageType: input.messageType,
    });
    throw coerceAppError(error);
  }
}

export async function deleteProtobufSessionBinding(input: {
  sessionId: string;
  part: ProtobufPart;
}): Promise<boolean> {
  requireDesktopRuntime("delete_protobuf_session_binding");

  try {
    const payload = await invoke<unknown>("delete_protobuf_session_binding", { input });
    if (typeof payload !== "boolean") {
      throw new AppCommandError(
        "INVALID_PROTOBUF_PAYLOAD",
        "The delete_protobuf_session_binding result must be a boolean.",
      );
    }
    return payload;
  } catch (error) {
    reportCommandFailure("delete_protobuf_session_binding", error, input);
    throw coerceAppError(error);
  }
}

export async function listLiveGrpcFrames(sessionId: string): Promise<LiveGrpcSnapshot | null> {
  if (!isTauriRuntime()) return null;

  try {
    const payload = await invoke<unknown>("list_live_grpc_frames", { input: { sessionId } });
    const result = parseLiveGrpcSnapshot(payload);
    if (result && result.sessionId !== sessionId) {
      throw new AppCommandError(
        "INVALID_PROTOBUF_PAYLOAD",
        "The live gRPC snapshot does not match the requested session.",
      );
    }
    return result;
  } catch (error) {
    reportCommandFailure("list_live_grpc_frames", error, { sessionId });
    throw coerceAppError(error);
  }
}

export async function getLiveGrpcFrame(
  input: GetLiveGrpcFrameInput,
): Promise<LiveGrpcFrameDetail | null> {
  requireDesktopRuntime("get_live_grpc_frame");

  try {
    const payload = await invoke<unknown>("get_live_grpc_frame", { input });
    const result = parseLiveGrpcFrameDetail(payload);
    if (
      result?.preview &&
      (!input.allowUnconfirmedPreview ||
        (input.descriptorSetId && input.descriptorSetId !== result.preview.descriptorSetId))
    ) {
      throw new AppCommandError(
        "INVALID_PROTOBUF_PAYLOAD",
        "The live gRPC preview does not match the requested selection.",
      );
    }
    return result;
  } catch (error) {
    reportCommandFailure("get_live_grpc_frame", error, {
      sessionId: input.sessionId,
      sequence: input.sequence,
    });
    throw coerceAppError(error);
  }
}

export async function decodeSessionProtobuf(
  input: DecodeSessionProtobufInput,
): Promise<ProtobufDecodeResult> {
  requireDesktopRuntime("decode_session_protobuf");

  try {
    const payload = await invoke<unknown>("decode_session_protobuf", { input });
    return parseProtobufDecodeResult(payload);
  } catch (error) {
    reportCommandFailure("decode_session_protobuf", error, {
      sessionId: input.sessionId,
      part: input.part,
      descriptorSetId: input.descriptorSetId,
      messageType: input.messageType,
      allowUnconfirmedPreview: input.allowUnconfirmedPreview,
    });
    throw coerceAppError(error);
  }
}

export async function listSessionCompletionRecords(): Promise<SessionCompletionRecord[]> {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "list_session_completion_records_bypassed_non_tauri_runtime");
    return [];
  }

  try {
    const payload = await invoke<unknown>("list_session_completion_records");
    return parseSessionCompletionRecords(payload);
  } catch (error) {
    reportCommandFailure("list_session_completion_records", error);
    throw coerceAppError(error);
  }
}
