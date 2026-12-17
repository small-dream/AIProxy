import {
  createContractError,
  DEFAULT_PROXY_PORT,
  DEFAULT_WORKSPACE_ID,
  isRecord,
  previewContractPayload,
} from "./common";

export type ProxyStatus = {
  running: boolean;
  port: number;
  sslEnabled: boolean;
  systemProxyEnabled: boolean;
  launchSource?: "user" | "agent";
  http2Enabled?: boolean;
  activeWorkspaceId?: string;
  startedAt?: string;
  systemProxyRecoveryWarning?: string;
};

export type StartProxyInput = {
  workspaceId: string;
  port?: number;
  enableSsl?: boolean;
  enableHttp2?: boolean;
};

export type StopProxyInput = {
  workspaceId: string;
};

export function createDefaultProxyStatus(): ProxyStatus {
  return {
    activeWorkspaceId: DEFAULT_WORKSPACE_ID,
    launchSource: "user",
    port: DEFAULT_PROXY_PORT,
    running: false,
    sslEnabled: true,
    systemProxyEnabled: false,
  };
}

export function isProxyStatus(value: unknown): value is ProxyStatus {
  return proxyStatusIssue(value) === null;
}

function proxyStatusIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  if (typeof value.running !== "boolean") return "running must be a boolean";
  if (
    typeof value.port !== "number" ||
    !Number.isInteger(value.port) ||
    value.port <= 0 ||
    value.port > 65535
  ) {
    return "port must be an integer between 1 and 65535";
  }
  if (typeof value.sslEnabled !== "boolean") return "sslEnabled must be a boolean";
  if (typeof value.systemProxyEnabled !== "boolean") {
    return "systemProxyEnabled must be a boolean";
  }
  if (
    value.http2Enabled !== undefined &&
    value.http2Enabled !== null &&
    typeof value.http2Enabled !== "boolean"
  ) {
    return "http2Enabled must be a boolean, null, or omitted";
  }
  for (const key of ["activeWorkspaceId", "startedAt", "systemProxyRecoveryWarning"] as const) {
    if (value[key] !== undefined && value[key] !== null && typeof value[key] !== "string") {
      return `${key} must be a string, null, or omitted`;
    }
  }
  if (
    value.launchSource !== undefined &&
    value.launchSource !== null &&
    value.launchSource !== "user" &&
    value.launchSource !== "agent"
  ) {
    return 'launchSource must be "user", "agent", null, or omitted';
  }
  return null;
}

export function parseProxyStatus(value: unknown): ProxyStatus {
  const issue = proxyStatusIssue(value);
  if (issue === null && isRecord(value)) {
    return {
      port: value.port as number,
      running: value.running as boolean,
      sslEnabled: value.sslEnabled as boolean,
      systemProxyEnabled: value.systemProxyEnabled as boolean,
      ...(typeof value.activeWorkspaceId === "string"
        ? { activeWorkspaceId: value.activeWorkspaceId }
        : {}),
      ...(typeof value.startedAt === "string" ? { startedAt: value.startedAt } : {}),
      ...(typeof value.systemProxyRecoveryWarning === "string"
        ? { systemProxyRecoveryWarning: value.systemProxyRecoveryWarning }
        : {}),
      ...(typeof value.http2Enabled === "boolean" ? { http2Enabled: value.http2Enabled } : {}),
      ...(value.launchSource === "user" || value.launchSource === "agent"
        ? { launchSource: value.launchSource }
        : {}),
    };
  }

  throw createContractError(
    "INVALID_PROXY_STATUS",
    `The proxy status payload does not match the shared contract: ${issue ?? "expected an object"}.`,
    {
      issue: issue ?? "expected an object",
      payloadPreview: previewContractPayload(value),
    },
  );
}

/** Validate the string list returned by `get_local_ip` (P1-8). */
export function parseLocalIps(value: unknown): string[] {
  if (Array.isArray(value) && value.every((entry) => typeof entry === "string")) {
    return value;
  }

  throw createContractError(
    "INVALID_LOCAL_IPS",
    "Local IP list payload failed validation: expected an array of strings.",
    {
      issue: "expected an array of strings",
      payloadPreview: previewContractPayload(value),
    },
  );
}

export function normalizeStartProxyInput(input: StartProxyInput): StartProxyInput {
  const normalizedPort = input.port ?? DEFAULT_PROXY_PORT;

  return {
    enableSsl: input.enableSsl ?? true,
    enableHttp2: input.enableHttp2 ?? true,
    port: normalizedPort,
    workspaceId: input.workspaceId.trim(),
  };
}

// --- Port occupant (for the "end the process holding the proxy port" flow) ---

export type PortOccupant = {
  pid: number;
  name: string;
};

export type KillPortProcessInput = {
  port: number;
  pid: number;
  name?: string;
};

export function isPortOccupant(value: unknown): value is PortOccupant {
  if (typeof value !== "object" || value === null) {
    return false;
  }

  const candidate = value as Partial<PortOccupant>;

  return (
    typeof candidate.pid === "number" &&
    Number.isInteger(candidate.pid) &&
    candidate.pid > 0 &&
    typeof candidate.name === "string" &&
    candidate.name.trim().length > 0
  );
}

// Defensive parser for the Tauri `get_port_occupant` payload: returns null for
// malformed data so the UI never trusts an anomalous pid/name.
export function parsePortOccupant(value: unknown): PortOccupant | null {
  if (!isPortOccupant(value)) {
    return null;
  }

  const candidate = value as PortOccupant;

  return { pid: candidate.pid, name: candidate.name };
}
