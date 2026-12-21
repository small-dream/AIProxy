import { createContractError, isRecord } from "./common";
import { isHeaderEntry, type HeaderEntry } from "./sessions";

/** Mirrored from aiproxy-protobuf / aiproxy-proxy-core. */
export const GRPC_CLIENT_EVENT_NAME = "grpc-client-event";
export const GRPC_CLIENT_MAX_MESSAGE_JSON_BYTES = 8 * 1024 * 1024;
export const GRPC_CLIENT_MAX_MESSAGE_BYTES = 4 * 1024 * 1024;
export const GRPC_CLIENT_MAX_ACTIVE_CALLS = 16;
export const GRPC_CLIENT_MAX_METADATA_ENTRIES = 256;

export type StartGrpcClientCallInput = {
  callId: string;
  /** Server origin only, for example https://127.0.0.1:50051 */
  url: string;
  /** Fully-qualified RPC path from the selected descriptor method. */
  methodPath: string;
  descriptorSetId: string;
  metadata: HeaderEntry[];
  initialMessageJson?: string;
};

export type GrpcClientStarted = {
  callId: string;
  service: string;
  method: string;
  path: string;
  inputType: string;
  outputType: string;
  clientStreaming: boolean;
  serverStreaming: boolean;
};

export type SendGrpcClientMessageInput = {
  callId: string;
  messageJson: string;
};

export type GrpcClientCallInput = {
  callId: string;
};

export type GrpcClientEvent =
  | {
      callId: string;
      sequence: number;
      elapsedMs: number;
      kind: "responseHeaders";
      headers: HeaderEntry[];
      metadataTruncated?: boolean;
    }
  | {
      callId: string;
      sequence: number;
      elapsedMs: number;
      kind: "requestMessage";
      index: number;
      sizeBytes: number;
      message: unknown;
    }
  | {
      callId: string;
      sequence: number;
      elapsedMs: number;
      kind: "responseMessage";
      index: number;
      sizeBytes: number;
      message?: unknown;
      decodeError?: string;
      decodeErrorMessage?: string;
    }
  | {
      callId: string;
      sequence: number;
      elapsedMs: number;
      kind: "finished";
      ok: boolean;
      statusCode?: number;
      statusName?: string;
      statusMessage?: string;
      errorCode?: string;
      trailers: HeaderEntry[];
      metadataTruncated?: boolean;
      durationMs: number;
    };

function invalidField(field: string) {
  return createContractError(
    "INVALID_GRPC_CLIENT_PAYLOAD",
    `The gRPC client payload field '${field}' is missing or has an invalid type.`,
    { field },
  );
}

function isNonNegativeSafeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isOptionalString(value: unknown): value is string | undefined {
  return value === undefined || typeof value === "string";
}

function parseMetadataList(value: unknown, field: string): HeaderEntry[] {
  if (!Array.isArray(value) || !value.every(isHeaderEntry)) throw invalidField(field);
  return value;
}

export function parseGrpcClientStarted(value: unknown): GrpcClientStarted {
  if (
    !isRecord(value) ||
    typeof value.callId !== "string" ||
    !value.callId ||
    typeof value.service !== "string" ||
    typeof value.method !== "string" ||
    typeof value.path !== "string" ||
    !value.path.startsWith("/") ||
    typeof value.inputType !== "string" ||
    typeof value.outputType !== "string" ||
    typeof value.clientStreaming !== "boolean" ||
    typeof value.serverStreaming !== "boolean"
  ) {
    throw invalidField("started");
  }
  return value as GrpcClientStarted;
}

/**
 * Parse one `grpc-client-event`. Deliberately never includes the raw event in
 * the error details: request/response messages can contain sensitive fields.
 */
export function parseGrpcClientEvent(value: unknown): GrpcClientEvent {
  if (
    !isRecord(value) ||
    typeof value.callId !== "string" ||
    !value.callId ||
    !isNonNegativeSafeInteger(value.sequence) ||
    value.sequence < 1 ||
    !isNonNegativeSafeInteger(value.elapsedMs)
  ) {
    throw invalidField("envelope");
  }
  switch (value.kind) {
    case "responseHeaders":
    case "finished": {
      if (value.metadataTruncated !== undefined && typeof value.metadataTruncated !== "boolean") {
        throw invalidField("metadataTruncated");
      }
      if (
        value.kind === "finished" &&
        (typeof value.ok !== "boolean" ||
          (value.statusCode !== undefined &&
            (!isNonNegativeSafeInteger(value.statusCode) || value.statusCode > 16)) ||
          !isOptionalString(value.statusName) ||
          !isOptionalString(value.statusMessage) ||
          !isOptionalString(value.errorCode) ||
          (value.errorCode !== undefined && !value.errorCode) ||
          !isNonNegativeSafeInteger(value.durationMs) ||
          (value.ok && (value.statusCode !== 0 || value.errorCode !== undefined)))
      ) {
        throw invalidField("finished");
      }
      const key = value.kind === "finished" ? "trailers" : "headers";
      const entries = parseMetadataList(value[key], key);
      // Older native builds can emit unbounded lists. Keep the terminal state.
      if (entries.length > GRPC_CLIENT_MAX_METADATA_ENTRIES) {
        return {
          ...value,
          [key]: entries.slice(0, GRPC_CLIENT_MAX_METADATA_ENTRIES),
          metadataTruncated: true,
        } as GrpcClientEvent;
      }
      break;
    }
    case "requestMessage":
      if (
        !isNonNegativeSafeInteger(value.index) ||
        !isNonNegativeSafeInteger(value.sizeBytes) ||
        !("message" in value)
      ) {
        throw invalidField("requestMessage");
      }
      break;
    case "responseMessage": {
      const hasMessage = Object.prototype.hasOwnProperty.call(value, "message");
      const hasDecodeError = value.decodeError !== undefined;
      if (
        !isNonNegativeSafeInteger(value.index) ||
        !isNonNegativeSafeInteger(value.sizeBytes) ||
        hasMessage === hasDecodeError ||
        (hasDecodeError &&
          (typeof value.decodeError !== "string" ||
            !value.decodeError ||
            !isOptionalString(value.decodeErrorMessage)))
      ) {
        throw invalidField("responseMessage");
      }
      break;
    }
    default:
      throw invalidField("kind");
  }
  return value as GrpcClientEvent;
}
