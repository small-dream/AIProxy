import {
  matchesHostPattern,
  type EncryptedTunnelStatus,
  type EncryptedTunnelSummary,
  type SslProxyingSettings,
} from "@aiproxy/shared-types";

/** Expansion key shared by the explorer tree and the container's expandedHosts. */
export const ENCRYPTED_GROUP_KEY = "__encrypted__";

/** Whether a snapshot belongs to a capture generation cleared at `cutoff`. */
export function isEncryptedTunnelBeforeCutoff(
  tunnel: Pick<EncryptedTunnelSummary, "startedAt">,
  cutoff: string,
): boolean {
  return cutoff.length > 0 && tunnel.startedAt < cutoff;
}

/**
 * Aggregated Encrypted entry: one normalized `host:port` within a session
 * container. Counters come from the per-connection summaries underneath it.
 */
export type EncryptedTunnelGroup = {
  key: string;
  host: string;
  port: number;
  tunnels: EncryptedTunnelSummary[];
  total: number;
  completed: number;
  active: number;
  failed: number;
  interrupted: number;
  sentBytes: number;
  receivedBytes: number;
  combinedBytes: number;
  startedAt: string;
  lastActivityAt: string;
  timespanMs: number;
  averageConnectMs: number | undefined;
};

type BuildEncryptedTunnelGroupsOptions = {
  /** Only include tunnels captured by this workspace (the active capture scope). */
  workspaceId?: string;
  ignoredHosts?: ReadonlySet<string>;
  keyword?: string;
};

/**
 * Merge two snapshots of the same connection.
 *
 * Events and the initial command snapshot can interleave, so an older snapshot
 * must never roll a tunnel back to an earlier state. Ordering uses
 * `lastActivityAt` (fixed-width RFC 3339 from the backend), terminal states are
 * sticky, and byte counters only grow.
 */
export function mergeEncryptedTunnel(
  current: EncryptedTunnelSummary | undefined,
  incoming: EncryptedTunnelSummary,
): EncryptedTunnelSummary {
  if (!current) {
    return incoming;
  }

  if (incoming.lastActivityAt < current.lastActivityAt) {
    return current;
  }

  const currentTerminal = isTerminalStatus(current.status);
  const incomingTerminal = isTerminalStatus(incoming.status);
  if (currentTerminal && !incomingTerminal) {
    return current;
  }

  return {
    ...incoming,
    status: incomingTerminal || !currentTerminal ? incoming.status : current.status,
    startedAt: current.startedAt <= incoming.startedAt ? current.startedAt : incoming.startedAt,
    lastActivityAt:
      current.lastActivityAt >= incoming.lastActivityAt
        ? current.lastActivityAt
        : incoming.lastActivityAt,
    sentBytes: Math.max(current.sentBytes, incoming.sentBytes),
    receivedBytes: Math.max(current.receivedBytes, incoming.receivedBytes),
    ...(incoming.connectMs !== undefined || current.connectMs !== undefined
      ? { connectMs: incoming.connectMs ?? current.connectMs }
      : {}),
    ...(incoming.finishedAt !== undefined || current.finishedAt !== undefined
      ? { finishedAt: incoming.finishedAt ?? current.finishedAt }
      : {}),
  };
}

function isTerminalStatus(status: EncryptedTunnelStatus): boolean {
  return status !== "active";
}

/**
 * Group tunnels by normalized host and port, then apply the explorer search and
 * ignore filters. Groups are ordered by first connection time so the list does
 * not jump when later connections open on an existing entry.
 */
export function buildEncryptedTunnelGroups(
  tunnels: readonly EncryptedTunnelSummary[],
  options: BuildEncryptedTunnelGroupsOptions = {},
): EncryptedTunnelGroup[] {
  const keyword = options.keyword?.trim().toLowerCase() ?? "";
  const ignoredHosts = options.ignoredHosts;
  const groups = new Map<string, EncryptedTunnelSummary[]>();

  for (const tunnel of tunnels) {
    const host = tunnel.host.trim().toLowerCase();
    if (!host) {
      continue;
    }
    if (options.workspaceId !== undefined && tunnel.workspaceId !== options.workspaceId) {
      continue;
    }
    if (ignoredHosts?.has(host)) {
      continue;
    }

    const key = `${host}:${tunnel.port}`;
    if (keyword && !matchesEncryptedKeyword(host, tunnel.port, keyword)) {
      continue;
    }

    const existing = groups.get(key) ?? [];
    existing.push({ ...tunnel, host });
    groups.set(key, existing);
  }

  const result: EncryptedTunnelGroup[] = [];
  for (const [key, groupedTunnels] of groups) {
    result.push(createEncryptedTunnelGroup(key, groupedTunnels));
  }

  return result.sort(
    (left, right) =>
      left.startedAt.localeCompare(right.startedAt) ||
      left.host.localeCompare(right.host) ||
      left.port - right.port,
  );
}

function matchesEncryptedKeyword(host: string, port: number, keyword: string): boolean {
  return (
    host.includes(keyword) || String(port).includes(keyword) || `${host}:${port}`.includes(keyword)
  );
}

function createEncryptedTunnelGroup(
  key: string,
  tunnels: EncryptedTunnelSummary[],
): EncryptedTunnelGroup {
  let completed = 0;
  let active = 0;
  let failed = 0;
  let interrupted = 0;
  let sentBytes = 0;
  let receivedBytes = 0;
  let connectTotalMs = 0;
  let connectSampleCount = 0;
  let startedAt = tunnels[0]?.startedAt ?? "";
  let lastActivityAt = tunnels[0]?.lastActivityAt ?? "";

  for (const tunnel of tunnels) {
    if (tunnel.status === "completed") completed += 1;
    else if (tunnel.status === "active") active += 1;
    else if (tunnel.status === "failed") failed += 1;
    else interrupted += 1;

    sentBytes += tunnel.sentBytes;
    receivedBytes += tunnel.receivedBytes;
    if (tunnel.connectMs !== undefined) {
      connectTotalMs += tunnel.connectMs;
      connectSampleCount += 1;
    }
    if (tunnel.startedAt < startedAt) startedAt = tunnel.startedAt;
    if (tunnel.lastActivityAt > lastActivityAt) lastActivityAt = tunnel.lastActivityAt;
  }

  const first = tunnels[0]!;
  const startedMs = Date.parse(startedAt);
  const lastActivityMs = Date.parse(lastActivityAt);

  return {
    active,
    averageConnectMs:
      connectSampleCount > 0 ? Math.round(connectTotalMs / connectSampleCount) : undefined,
    combinedBytes: sentBytes + receivedBytes,
    completed,
    failed,
    host: first.host,
    interrupted,
    key,
    lastActivityAt,
    port: first.port,
    receivedBytes,
    sentBytes,
    startedAt,
    timespanMs:
      Number.isFinite(startedMs) && Number.isFinite(lastActivityMs)
        ? Math.max(0, lastActivityMs - startedMs)
        : 0,
    total: tunnels.length,
    tunnels,
  };
}

export type AddHostToIncludeOutcome =
  | { status: "excluded" }
  | { status: "included"; settings: SslProxyingSettings }
  | { status: "enabled"; settings: SslProxyingSettings }
  | { status: "added"; settings: SslProxyingSettings };

/**
 * Plan the Include-list mutation behind "Add to Include list".
 *
 * Exclude always wins, so a host covered by an enabled Exclude rule is refused
 * before anything is saved. An existing entry with the same pattern is reused
 * (re-enabled when it was disabled) instead of appending a duplicate.
 */
export function planAddHostToInclude(
  settings: SslProxyingSettings,
  host: string,
): AddHostToIncludeOutcome {
  const normalizedHost = host.trim().toLowerCase();
  const excludePatterns = settings.excludeEnabled
    ? settings.exclude.filter((entry) => entry.enabled).map((entry) => entry.pattern)
    : [];

  if (excludePatterns.length > 0 && matchesHostPattern(excludePatterns, normalizedHost)) {
    return { status: "excluded" };
  }

  const existingIndex = settings.include.findIndex(
    (entry) => entry.pattern.trim().toLowerCase() === normalizedHost,
  );
  if (existingIndex === -1) {
    return {
      status: "added",
      settings: {
        ...settings,
        includeEnabled: true,
        include: [...settings.include, { pattern: normalizedHost, enabled: true }],
      },
    };
  }

  if (settings.include[existingIndex]!.enabled) {
    return settings.includeEnabled
      ? { status: "included", settings }
      : { status: "enabled", settings: { ...settings, includeEnabled: true } };
  }

  const include = settings.include.map((entry, index) =>
    index === existingIndex ? { ...entry, enabled: true } : entry,
  );
  return {
    status: "enabled",
    settings: { ...settings, includeEnabled: true, include },
  };
}
