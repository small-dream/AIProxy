import { invoke } from "@tauri-apps/api/core";

import {
  coerceAppError,
  parseGrpcClientStarted,
  type GrpcClientCallInput,
  type GrpcClientStarted,
  type SendGrpcClientMessageInput,
  type StartGrpcClientCallInput,
} from "@aiproxy/shared-types";

import { logDevDebug } from "@/services/logger/dev-logger";

import { AppCommandError } from "./errors";
import { isTauriRuntime, reportCommandFailure } from "./runtime";

function requireDesktopRuntime(commandName: string): void {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", `${commandName}_bypassed_non_tauri_runtime`);
    throw new AppCommandError(
      "DESKTOP_RUNTIME_REQUIRED",
      "The interactive gRPC client requires the Tauri desktop runtime.",
    );
  }
}

export async function startGrpcClientCall(
  input: StartGrpcClientCallInput,
): Promise<GrpcClientStarted> {
  requireDesktopRuntime("start_grpc_client_call");
  try {
    const payload = await invoke<unknown>("start_grpc_client_call", { input });
    return parseGrpcClientStarted(payload);
  } catch (error) {
    reportCommandFailure("start_grpc_client_call", error, {
      callId: input.callId,
      methodPath: input.methodPath,
    });
    throw coerceAppError(error);
  }
}

export async function sendGrpcClientMessage(input: SendGrpcClientMessageInput): Promise<void> {
  requireDesktopRuntime("send_grpc_client_message");
  try {
    await invoke("send_grpc_client_message", { input });
  } catch (error) {
    reportCommandFailure("send_grpc_client_message", error, { callId: input.callId });
    throw coerceAppError(error);
  }
}

export async function halfCloseGrpcClientCall(input: GrpcClientCallInput): Promise<boolean> {
  requireDesktopRuntime("half_close_grpc_client_call");
  try {
    return Boolean(await invoke<unknown>("half_close_grpc_client_call", { input }));
  } catch (error) {
    reportCommandFailure("half_close_grpc_client_call", error, { callId: input.callId });
    throw coerceAppError(error);
  }
}

export async function cancelGrpcClientCall(input: GrpcClientCallInput): Promise<boolean> {
  requireDesktopRuntime("cancel_grpc_client_call");
  try {
    return Boolean(await invoke<unknown>("cancel_grpc_client_call", { input }));
  } catch (error) {
    reportCommandFailure("cancel_grpc_client_call", error, { callId: input.callId });
    throw coerceAppError(error);
  }
}
