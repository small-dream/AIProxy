import type { AppError } from "./common";

/**
 * Lifecycle state of one blind-relayed CONNECT tunnel. `active` covers both
 * dialing and relaying; a tunnel that never ends stays active until the proxy
 * stops, at which point it becomes `interrupted`.
 */
export type EncryptedTunnelStatus = "active" | "completed" | "failed" | "interrupted";

/**
 * Why the CONNECT tunnel was relayed without TLS interception. The first
 * version only reports Include allowlist misses; deliberate exclusions and the
 * blind-host list never enter this model.
 */
export type EncryptedTunnelReason = "includeMiss";

/**
 * One blind-relayed CONNECT tunnel. The Overview aggregates these by
 * normalized `host:port`; a single tunnel may carry multiple HTTP requests, so
 * every counter here is per connection, not per request.
 */
export type EncryptedTunnelSummary = {
  id: string;
  workspaceId: string;
  host: string;
  port: number;
  reason: EncryptedTunnelReason;
  status: EncryptedTunnelStatus;
  startedAt: string;
  lastActivityAt: string;
  finishedAt?: string;
  /** Successful upstream dial duration, including an upstream-proxy handshake. */
  connectMs?: number;
  sentBytes: number;
  receivedBytes: number;
  clientAddress?: string;
};

const ENCRYPTED_TUNNEL_STATUSES: ReadonlySet<string> = new Set<EncryptedTunnelStatus>([
  "active",
  "completed",
  "failed",
  "interrupted",
]);

const FIXED_UTC_TIMESTAMP = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/;

function isFixedUtcTimestamp(value: unknown): value is string {
  if (typeof value !== "string" || !FIXED_UTC_TIMESTAMP.test(value)) {
    return false;
  }
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) && new Date(parsed).toISOString() === value;
}

function isOptionalString(value: unknown): value is string | undefined {
  return value === undefined || typeof value === "string";
}

function isOptionalNonNegativeInteger(value: unknown): value is number | undefined {
  return (
    value === undefined || (typeof value === "number" && Number.isInteger(value) && value >= 0)
  );
}

export function isEncryptedTunnelStatus(value: unknown): value is EncryptedTunnelStatus {
  return typeof value === "string" && ENCRYPTED_TUNNEL_STATUSES.has(value);
}

export function isEncryptedTunnelSummary(value: unknown): value is EncryptedTunnelSummary {
  if (typeof value !== "object" || value === null) {
    return false;
  }

  const candidate = value as Partial<EncryptedTunnelSummary>;

  return (
    typeof candidate.id === "string" &&
    candidate.id.length > 0 &&
    typeof candidate.workspaceId === "string" &&
    candidate.workspaceId.length > 0 &&
    typeof candidate.host === "string" &&
    candidate.host.trim().length > 0 &&
    typeof candidate.port === "number" &&
    Number.isInteger(candidate.port) &&
    candidate.port > 0 &&
    candidate.port <= 65_535 &&
    candidate.reason === "includeMiss" &&
    isEncryptedTunnelStatus(candidate.status) &&
    isFixedUtcTimestamp(candidate.startedAt) &&
    isFixedUtcTimestamp(candidate.lastActivityAt) &&
    (candidate.finishedAt === undefined || isFixedUtcTimestamp(candidate.finishedAt)) &&
    isOptionalNonNegativeInteger(candidate.connectMs) &&
    typeof candidate.sentBytes === "number" &&
    Number.isFinite(candidate.sentBytes) &&
    candidate.sentBytes >= 0 &&
    typeof candidate.receivedBytes === "number" &&
    Number.isFinite(candidate.receivedBytes) &&
    candidate.receivedBytes >= 0 &&
    isOptionalString(candidate.clientAddress)
  );
}

function previewPayload(value: unknown): string {
  let serialized: string;
  try {
    serialized = JSON.stringify(value) ?? String(value);
  } catch {
    serialized = String(value);
  }
  return serialized.length > 120 ? `${serialized.slice(0, 117)}...` : serialized;
}

export function parseEncryptedTunnelSummary(value: unknown): EncryptedTunnelSummary {
  if (isEncryptedTunnelSummary(value)) {
    return value;
  }

  throw {
    code: "INVALID_ENCRYPTED_TUNNEL",
    message: "The encrypted tunnel payload does not match the shared contract.",
    details: {
      payloadPreview: previewPayload(value),
    },
  } satisfies AppError;
}

export function parseEncryptedTunnelSummaries(value: unknown): EncryptedTunnelSummary[] {
  if (!Array.isArray(value)) {
    throw {
      code: "INVALID_ENCRYPTED_TUNNELS",
      message: "The encrypted tunnel list payload must be an array.",
      details: {
        payloadPreview: previewPayload(value),
      },
    } satisfies AppError;
  }

  if (value.every(isEncryptedTunnelSummary)) {
    return value;
  }

  throw {
    code: "INVALID_ENCRYPTED_TUNNELS",
    message: "One or more encrypted tunnels do not match the shared contract.",
    details: {
      payloadPreview: previewPayload(value),
    },
  } satisfies AppError;
}

/** Ids dropped by the backend retention cap; the frontend mirrors the removal. */
export function parseEncryptedTunnelRemovedIds(value: unknown): string[] | null {
  if (
    Array.isArray(value) &&
    value.every((id): id is string => typeof id === "string" && id.length > 0)
  ) {
    return value;
  }
  return null;
}
