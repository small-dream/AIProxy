import {
  coerceAppError,
  createContractError,
  isNullableString,
  isRecord,
  previewContractPayload,
  type AppError,
} from "./common";

export type WsMessageDirection = "clientToServer" | "serverToClient";
export type WsOpcode = "text" | "binary" | "close" | "ping" | "pong" | "continuation";

const WS_DIRECTION_SET: ReadonlySet<string> = new Set<WsMessageDirection>([
  "clientToServer",
  "serverToClient",
]);
const WS_OPCODE_SET: ReadonlySet<string> = new Set<WsOpcode>([
  "text",
  "binary",
  "close",
  "ping",
  "pong",
  "continuation",
]);

export type WsMessage = {
  id: string;
  sessionId: string;
  direction: WsMessageDirection;
  timestamp: string;
  opcode: WsOpcode;
  payloadText?: string;
  payloadSize: number;
  fin: boolean;
  /** True when reassembly hit the capture cap — the payload is only a prefix of the original message. */
  truncated: boolean;
};

export function isWsMessage(value: unknown): value is WsMessage {
  return wsMessageIssue(value) === null;
}

function wsMessageIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  for (const key of ["id", "sessionId", "timestamp"] as const) {
    if (typeof value[key] !== "string" || value[key].length === 0) {
      return `${key} must be a non-empty string`;
    }
  }
  if (typeof value.direction !== "string" || !WS_DIRECTION_SET.has(value.direction)) {
    return 'direction must be "clientToServer" or "serverToClient"';
  }
  if (typeof value.opcode !== "string" || !WS_OPCODE_SET.has(value.opcode)) {
    return "opcode is not a supported WebSocket opcode";
  }
  if (!isNullableString(value.payloadText)) {
    return "payloadText must be a string, null, or omitted";
  }
  if (
    typeof value.payloadSize !== "number" ||
    !Number.isInteger(value.payloadSize) ||
    value.payloadSize < 0
  ) {
    return "payloadSize must be a non-negative integer";
  }
  if (typeof value.fin !== "boolean") return "fin must be a boolean";
  if (typeof value.truncated !== "boolean") return "truncated must be a boolean";
  return null;
}

function normalizeValidatedWsMessage(value: unknown): WsMessage {
  const record = value as Record<string, unknown>;
  return {
    id: record.id as string,
    sessionId: record.sessionId as string,
    direction: record.direction as WsMessageDirection,
    timestamp: record.timestamp as string,
    opcode: record.opcode as WsOpcode,
    ...(typeof record.payloadText === "string" ? { payloadText: record.payloadText } : {}),
    payloadSize: record.payloadSize as number,
    fin: record.fin as boolean,
    truncated: record.truncated as boolean,
  };
}

/**
 * Event-boundary parser: returns null for a malformed payload so listeners can
 * skip it and log a warning without throwing inside the Tauri event callback.
 */
export function parseWsMessage(value: unknown): WsMessage | null {
  if (wsMessageIssue(value) !== null || !isRecord(value)) {
    return null;
  }
  return normalizeValidatedWsMessage(value);
}

// P2 4.3-1: a batch that fails validation used to throw coerceAppError(array),
// which collapses to "An unexpected error occurred." with no hint at what was
// wrong or where. The structured code below carries the failing indexes and
// bounded previews so callers can diagnose a malformed payload.
export const INVALID_WS_MESSAGES = "INVALID_WS_MESSAGES";

/** How many invalid entries are listed in the message and previewed in details. */
const MAX_REPORTED_INVALID_WS_MESSAGES = 5;

function previewWsMessageEntry(entry: unknown): string {
  let serialized: string;
  try {
    serialized = JSON.stringify(entry) ?? String(entry);
  } catch {
    serialized = String(entry);
  }
  return serialized.length > 120 ? `${serialized.slice(0, 117)}...` : serialized;
}

export function parseWsMessages(value: unknown): WsMessage[] {
  if (!Array.isArray(value)) {
    throw coerceAppError(value);
  }
  if (value.every(isWsMessage)) {
    return value.map((entry) => normalizeValidatedWsMessage(entry));
  }

  const invalidIndexes: number[] = [];
  const samples: string[] = [];
  value.forEach((entry, index) => {
    if (isWsMessage(entry)) {
      return;
    }
    invalidIndexes.push(index);
    if (samples.length < MAX_REPORTED_INVALID_WS_MESSAGES) {
      samples.push(`[${index}] ${previewWsMessageEntry(entry)}`);
    }
  });

  const listedIndexes = invalidIndexes.slice(0, MAX_REPORTED_INVALID_WS_MESSAGES).join(", ");
  const omitted = invalidIndexes.length > MAX_REPORTED_INVALID_WS_MESSAGES ? ", ..." : "";

  const error: AppError = {
    code: INVALID_WS_MESSAGES,
    message: `${invalidIndexes.length} of ${value.length} WebSocket messages failed validation at indexes [${listedIndexes}${omitted}].`,
    details: {
      totalCount: value.length,
      invalidCount: invalidIndexes.length,
      invalidIndexes,
      samples,
    },
  };
  throw error;
}

// ---------------------------------------------------------------------------
// WebSocket connection status and injection types
// ---------------------------------------------------------------------------

export type WsConnectionStatusValue = "active" | "closed";

export type WsConnectionStatusEvent = {
  sessionId: string;
  status: WsConnectionStatusValue;
};

export type WsInjectInput = {
  sessionId: string;
  direction: WsMessageDirection;
  opcode: "text" | "binary" | "close" | "ping" | "pong";
  payload: string;
  fin?: boolean;
};

export function isWsConnectionStatusEvent(value: unknown): value is WsConnectionStatusEvent {
  return wsConnectionStatusEventIssue(value) === null;
}

function wsConnectionStatusEventIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  if (typeof value.sessionId !== "string" || value.sessionId.length === 0) {
    return "sessionId must be a non-empty string";
  }
  if (value.status !== "active" && value.status !== "closed") {
    return 'status must be "active" or "closed"';
  }
  return null;
}

/** Event-boundary parser; returns null (skip + warn) instead of throwing. */
export function parseWsConnectionStatusEvent(value: unknown): WsConnectionStatusEvent | null {
  if (wsConnectionStatusEventIssue(value) !== null || !isRecord(value)) {
    return null;
  }
  return {
    sessionId: value.sessionId as string,
    status: value.status as WsConnectionStatusValue,
  };
}

/**
 * Parser for the `get_ws_connection_status` command result
 * (`{ status: "active" | "closed" }`). Unlike the event parser this does not
 * carry a session id.
 */
export function parseWsConnectionStatusValue(value: unknown): WsConnectionStatusValue {
  if (isRecord(value) && (value.status === "active" || value.status === "closed")) {
    return value.status;
  }

  throw createContractError(
    "INVALID_WS_CONNECTION_STATUS",
    'WebSocket connection status payload failed validation: expected status "active" or "closed".',
    { payloadPreview: previewContractPayload(value) },
  );
}
