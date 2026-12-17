import { coerceAppError, createContractError, isRecord, previewContractPayload } from "./common";
import defaultSslProxyingExclusionsJson from "./ssl-proxying-defaults.json";

/**
 * Recommended exclusions shipped with AIProxy.
 *
 * Keep this list narrow: an entry belongs here only when TLS interception is
 * known to break an app or platform flow. Using wildcards to suppress noisy
 * APIs would silently hide traffic the user may need to debug.
 *
 * The Rust proxy loads the same JSON file at compile time, so the desktop
 * runtime, settings fallback and tests cannot drift apart.
 */
export const DEFAULT_SSL_PROXYING_EXCLUSIONS: readonly string[] = Object.freeze([
  ...defaultSslProxyingExclusionsJson,
]);

/** Wire protocol spoken to an upstream (chained) proxy. */
export type UpstreamProxyProtocol = "http" | "https" | "socks5";

export const UPSTREAM_PROXY_PROTOCOLS: readonly UpstreamProxyProtocol[] = [
  "http",
  "https",
  "socks5",
];

/**
 * Upstream (chained) proxy settings for a workspace.
 *
 * When enabled, AIProxy still intercepts and decrypts traffic but delegates the
 * actual egress to this proxy — the typical case being a phone pointed at
 * AIProxy while a local rule-based proxy (Clash, Surge, …) does the routing.
 */
export type UpstreamProxySettings = {
  /** When false the settings are retained but every connection dials directly. */
  enabled: boolean;
  protocol: UpstreamProxyProtocol;
  host: string;
  port: number;
  username?: string | null;
  password?: string | null;
  /**
   * Host patterns that skip the proxy and are dialed directly. Supports exact
   * hostnames, `*.example.com` / `.example.com` suffixes, and CIDR ranges
   * (matched only against literal-IP targets).
   */
  bypass: string[];
};

/** Result of a one-shot upstream proxy connectivity check. */
export type UpstreamProxyProbeResult = {
  success: boolean;
  elapsedMs: number;
  error?: string | null;
  probeTarget: string;
};

/**
 * Per-host TLS interception policy for a workspace.
 *
 * A client that pins a certificate rejects ours by design, and a rejected
 * handshake tears the connection down — so intercepting such a host does not
 * merely fail to decrypt, it breaks the app. Excluding the host relays it blind
 * instead, trading visibility for the app continuing to work.
 */
export type SslProxyingSettings = {
  /**
   * Master switch for the include list. When on, only hosts matching an
   * enabled include entry are decrypted (allowlist mode); when off, everything
   * not excluded is decrypted. Kept independent of whether `include` is empty
   * so entries can be retained but toggled off without deleting them.
   */
  includeEnabled: boolean;
  /**
   * Master switch for the exclude list. The exclude list is the escape hatch
   * for pinning clients, so this defaults to on; switching it off is only for
   * users who understand the apps may break.
   */
  excludeEnabled: boolean;
  /**
   * Hosts to intercept. Only entries with `enabled: true` take effect, and
   * only when `includeEnabled` is on.
   */
  include: SslProxyEntry[];
  /** Hosts never intercepted, regardless of `include`. */
  exclude: SslProxyEntry[];
};

/**
 * A single SSL proxying rule: a host pattern plus an enable switch. Retaining
 * a disabled entry keeps the pattern around without applying it, so switching
 * between "just this domain" and "everything" does not require deleting and
 * re-adding patterns.
 */
export type SslProxyEntry = {
  pattern: string;
  enabled: boolean;
};

export function isSslProxyEntry(value: unknown): value is SslProxyEntry {
  if (typeof value !== "object" || value === null) return false;

  const candidate = value as Partial<SslProxyEntry>;

  return typeof candidate.pattern === "string" && typeof candidate.enabled === "boolean";
}

export function isSslProxyingSettings(value: unknown): value is SslProxyingSettings {
  if (typeof value !== "object" || value === null) return false;

  const candidate = value as Partial<SslProxyingSettings>;

  return (
    typeof candidate.includeEnabled === "boolean" &&
    typeof candidate.excludeEnabled === "boolean" &&
    Array.isArray(candidate.include) &&
    candidate.include.every(isSslProxyEntry) &&
    Array.isArray(candidate.exclude) &&
    candidate.exclude.every(isSslProxyEntry)
  );
}

export function parseSslProxyingExclusions(value: unknown): string[] {
  if (Array.isArray(value) && value.every((entry) => typeof entry === "string")) {
    return value;
  }

  throw coerceAppError(value);
}

export function isUpstreamProxyProtocol(value: unknown): value is UpstreamProxyProtocol {
  return (
    typeof value === "string" && UPSTREAM_PROXY_PROTOCOLS.includes(value as UpstreamProxyProtocol)
  );
}

export function isUpstreamProxySettings(value: unknown): value is UpstreamProxySettings {
  if (!isRecord(value)) return false;

  return (
    typeof value.enabled === "boolean" &&
    isUpstreamProxyProtocol(value.protocol) &&
    typeof value.host === "string" &&
    typeof value.port === "number" &&
    Number.isInteger(value.port) &&
    value.port >= 1 &&
    value.port <= 65535 &&
    (value.username === undefined ||
      value.username === null ||
      typeof value.username === "string") &&
    (value.password === undefined ||
      value.password === null ||
      typeof value.password === "string") &&
    Array.isArray(value.bypass) &&
    value.bypass.every((entry) => typeof entry === "string")
  );
}

function upstreamProxyProbeIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  if (typeof value.success !== "boolean") return "success must be a boolean";
  if (
    typeof value.elapsedMs !== "number" ||
    !Number.isFinite(value.elapsedMs) ||
    value.elapsedMs < 0
  ) {
    return "elapsedMs must be a non-negative finite number";
  }
  if (typeof value.probeTarget !== "string") return "probeTarget must be a string";
  if (value.error !== undefined && value.error !== null && typeof value.error !== "string") {
    return "error must be a string, null, or omitted";
  }
  return null;
}

export function parseUpstreamProxyProbeResult(value: unknown): UpstreamProxyProbeResult {
  const issue = upstreamProxyProbeIssue(value);
  if (issue === null && isRecord(value)) {
    return {
      success: value.success as boolean,
      elapsedMs: value.elapsedMs as number,
      probeTarget: value.probeTarget as string,
      ...(typeof value.error === "string" ? { error: value.error } : {}),
    };
  }

  throw createContractError(
    "INVALID_UPSTREAM_PROXY_PROBE_RESULT",
    `Upstream proxy probe payload failed validation: ${issue ?? "expected an object"}.`,
    { issue: issue ?? "expected an object", payloadPreview: previewContractPayload(value) },
  );
}

export type Workspace = {
  id: string;
  name: string;
  proxyPort: number;
  sslEnabled: boolean;
  systemProxyEnabled: boolean;
  http2Enabled?: boolean;
  /**
   * H3: when true the proxy verifies upstream TLS certificates against the OS
   * root store on new HTTPS/WSS connections. Optional for backward
   * compatibility with older persisted state (defaults to false = NoOp
   * verifier, the historical debug-proxy behavior).
   */
  verifyUpstreamTls?: boolean;
  /**
   * H3: hostnames always TLS-verified even when `verifyUpstreamTls` is false
   * (an allowlist of "verify these hosts regardless"). Optional for backward
   * compatibility (defaults to an empty array).
   */
  tlsVerifyHosts?: string[];
  /**
   * Hostnames for which SSL decryption (MITM) is disabled while the
   * workspace-level `sslEnabled` stays on. These hosts are tunneled blindly,
   * which is both a privacy control and a workaround for certificate pinning.
   * Optional for backward compatibility (defaults to an empty array).
   */
  sslBlindHosts?: string[];
  /**
   * Upstream (chained) proxy settings. Optional: workspaces that never
   * configured one omit the field entirely. Changes take effect on the next
   * proxy start/restart.
   */
  upstreamProxy?: UpstreamProxySettings;
  /**
   * Per-host SSL proxying policy. Optional: workspaces that never configured
   * one omit the field entirely and fall back to the recommended exclusions.
   * Changes take effect on the next proxy start/restart.
   */
  sslProxying?: SslProxyingSettings;
  storagePath: string;
  createdAt: string;
  updatedAt: string;
};

export function isWorkspace(value: unknown): value is Workspace {
  return workspaceIssue(value) === null;
}

function isStringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((entry) => typeof entry === "string");
}

function workspaceIssue(value: unknown): string | null {
  if (!isRecord(value)) return "expected an object";
  for (const key of ["id", "name", "storagePath", "createdAt", "updatedAt"] as const) {
    if (typeof value[key] !== "string") return `${key} must be a string`;
  }
  if (
    typeof value.proxyPort !== "number" ||
    !Number.isInteger(value.proxyPort) ||
    value.proxyPort < 1 ||
    value.proxyPort > 65535
  ) {
    return "proxyPort must be an integer between 1 and 65535";
  }
  if (typeof value.sslEnabled !== "boolean") return "sslEnabled must be a boolean";
  if (typeof value.systemProxyEnabled !== "boolean") {
    return "systemProxyEnabled must be a boolean";
  }
  for (const key of ["http2Enabled", "verifyUpstreamTls"] as const) {
    if (value[key] !== undefined && typeof value[key] !== "boolean") {
      return `${key} must be a boolean`;
    }
  }
  for (const key of ["tlsVerifyHosts", "sslBlindHosts"] as const) {
    if (value[key] !== undefined && !isStringArray(value[key])) {
      return `${key} must be an array of strings`;
    }
  }
  if (value.upstreamProxy !== undefined && !isUpstreamProxySettings(value.upstreamProxy)) {
    return "upstreamProxy is invalid";
  }
  if (value.sslProxying !== undefined && !isSslProxyingSettings(value.sslProxying)) {
    return "sslProxying is invalid";
  }
  return null;
}

export function parseWorkspaces(value: unknown): Workspace[] {
  if (!Array.isArray(value)) {
    throw createContractError(
      "INVALID_WORKSPACES",
      "Workspace list payload failed validation: expected an array.",
      { issue: "expected an array", payloadPreview: previewContractPayload(value) },
    );
  }

  for (const [index, entry] of value.entries()) {
    const issue = workspaceIssue(entry);
    if (issue) {
      throw createContractError(
        "INVALID_WORKSPACES",
        `Workspace list payload failed validation at index ${index}: ${issue}.`,
        { index, issue, payloadPreview: previewContractPayload(entry) },
      );
    }
  }

  return value as Workspace[];
}

export function parseWorkspace(value: unknown): Workspace {
  const issue = workspaceIssue(value);
  if (issue === null) {
    return value as Workspace;
  }

  throw createContractError("INVALID_WORKSPACE", `Workspace payload failed validation: ${issue}.`, {
    issue,
    payloadPreview: previewContractPayload(value),
  });
}

// ---------------------------------------------------------------------------
// WebSocket message types
// ---------------------------------------------------------------------------
