import type {
  BodyReference,
  ComposedRequestInput,
  HeaderEntry,
  SessionDetail,
  SessionSummary,
  TimingBreakdown,
} from "@aiproxy/shared-types";
import type { QueryClient } from "@tanstack/react-query";

import { inferProtocolMetadata } from "./session-protocol.helpers";

export const LONG_PENDING_SESSION_MS = 120_000;

// A native clear can originate in the renderer or in Agent control. The
// command result is a fallback for a missed commit event, not a second clear.
type SessionClearBuffers = {
  collect: (ids: Set<string>, tunnelIds: Set<string>) => void;
  discard: (ids: ReadonlySet<string>, tunnelIds: ReadonlySet<string>) => void;
};

type SessionClearState = {
  revision: number;
  commit?: () => void;
  buffers?: SessionClearBuffers;
};

const sessionClears = new WeakMap<QueryClient, SessionClearState>();

export function registerSessionClearBuffers(client: QueryClient, buffers: SessionClearBuffers) {
  const state = sessionClears.get(client) ?? { revision: 0 };
  sessionClears.set(client, { ...state, buffers });
  return () => {
    const current = sessionClears.get(client);
    if (current?.buffers === buffers) delete current.buffers;
  };
}

export function sessionClearBuffers(client: QueryClient) {
  return sessionClears.get(client)?.buffers;
}

export function sessionClearRevision(client: QueryClient): number {
  return sessionClears.get(client)?.revision ?? 0;
}

export function trackSessionClear(client: QueryClient, commit: () => void): void {
  sessionClears.set(client, {
    ...sessionClears.get(client),
    revision: sessionClearRevision(client) + 1,
    commit,
  });
}

export function settleSessionClear(client: QueryClient, committed: boolean): void {
  const clear = sessionClears.get(client);
  if (!clear?.commit) return;
  const commit = clear.commit;
  delete clear.commit;
  if (committed) commit();
}

export function isTemporarySessionId(id: string): boolean {
  return id.startsWith("pending-");
}

// Re-export the shared destructive-cache helpers so existing session callers
// keep their imports while the implementation stays free of feature deps.
export {
  advanceSessionsListGeneration,
  beginSessionsListInvalidation,
  filterSessionsListTombstones,
  getSessionsListGeneration,
  getSessionsSnapshotGeneration,
  INSIGHTS_QUERY_KEY,
  invalidateInsightsCache,
  invalidateSessionsDerivedCaches,
  isSessionListTombstoned,
  isSessionsListGenerationCurrent,
  isSessionsSnapshotCurrent,
  markSessionsSnapshotGeneration,
  registerSessionsListTombstones,
  SESSIONS_QUERY_KEY,
  subscribeSessionsListGeneration,
  unregisterSessionsListTombstones,
} from "@/lib/session-cache";

export function upsertSessionSummary(
  sessions: SessionSummary[],
  nextSession: SessionSummary,
): SessionSummary[] {
  const existingIndex = sessions.findIndex((session) => session.id === nextSession.id);

  if (existingIndex === -1) {
    return [...sessions, nextSession];
  }

  return sessions.map((session, index) => (index === existingIndex ? nextSession : session));
}

/** Same result as folding `upsertSessionSummary` over the batch, in one pass. */
export function upsertSessionSummaries(
  sessions: SessionSummary[],
  nextSessions: SessionSummary[],
): SessionSummary[] {
  if (nextSessions.length === 0) {
    return sessions;
  }

  // A Map keeps each id at its first position with its last value, which is
  // exactly where sequential upserts would append it.
  const pendingById = new Map(nextSessions.map((session) => [session.id, session]));
  const updated = sessions.map((session) => {
    const nextSession = pendingById.get(session.id);
    if (!nextSession) return session;
    pendingById.delete(session.id);
    return nextSession;
  });

  return pendingById.size === 0 ? updated : [...updated, ...pendingById.values()];
}

export function removeSessionSummary(
  sessions: SessionSummary[],
  sessionId: string,
): SessionSummary[] {
  return sessions.filter((session) => session.id !== sessionId);
}

export function removeSessionSummaries(
  sessions: SessionSummary[],
  sessionIds: string[],
): SessionSummary[] {
  const idsSet = new Set(sessionIds);
  return sessions.filter((session) => !idsSet.has(session.id));
}

export function replaceSessionSummary(
  sessions: SessionSummary[],
  previousSessionId: string,
  nextSession: SessionSummary,
): SessionSummary[] {
  const existingIndex = sessions.findIndex((session) => session.id === previousSessionId);

  if (existingIndex === -1) {
    return upsertSessionSummary(sessions, nextSession);
  }

  return sessions.map((session, index) => (index === existingIndex ? nextSession : session));
}

export function isPendingSession(session: SessionSummary): boolean {
  return session.statusCode <= 0 && !session.failure;
}

export function pendingSessionHintAt(session: SessionSummary): number | undefined {
  if (!isPendingSession(session)) return undefined;
  const started = Date.parse(session.startedAt);
  return Number.isFinite(started) ? started + LONG_PENDING_SESSION_MS : undefined;
}

export function buildPendingComposedSessionDetail(
  input: ComposedRequestInput,
  sessionId: string,
): SessionDetail | undefined {
  let parsedUrl: URL;

  try {
    parsedUrl = new URL(input.url);
  } catch {
    return undefined;
  }

  const startedAt = new Date().toISOString();
  const path = `${parsedUrl.pathname || "/"}${parsedUrl.search}`;
  const bodyText = input.body ?? "";
  const contentType = findHeaderValue(input.headers, "content-type");

  const protocol = parsedUrl.protocol.replace(":", "");
  const protocolMetadata = inferProtocolMetadata(protocol, input.url);

  return {
    cookies: [],
    id: sessionId,
    queryParams: Array.from(parsedUrl.searchParams.entries()).map(([name, value]) => ({
      name,
      value,
    })),
    rawRequest: buildRawRequest(input.method, path, input.headers, bodyText),
    requestHeaders: input.headers,
    responseHeaders: [],
    summary: {
      durationMs: 0,
      finishedAt: startedAt,
      host: parsedUrl.host,
      id: sessionId,
      method: input.method,
      path,
      protocol,
      scheme: protocolMetadata.scheme,
      httpVersion: protocolMetadata.httpVersion,
      transportProtocol: protocolMetadata.transportProtocol,
      applicationProtocol: protocolMetadata.applicationProtocol,
      sizeBytes: 0,
      startedAt,
      statusCode: 0,
      url: input.url,
    },
    ...(bodyText
      ? {
          requestBody: buildInlineBodyReference(bodyText, contentType),
        }
      : {}),
    timing: buildPendingTiming(),
  };
}

function findHeaderValue(headers: HeaderEntry[], name: string): string | undefined {
  const normalizedName = name.toLowerCase();
  return headers.find((header) => header.name.toLowerCase() === normalizedName)?.value;
}

function buildRawRequest(
  method: string,
  path: string,
  headers: HeaderEntry[],
  bodyText: string,
): string {
  const headerLines = headers.map((header) => `${header.name}: ${header.value}`).join("\r\n");
  const headerSection = headerLines.length > 0 ? `${headerLines}\r\n` : "";
  const bodySection = bodyText.length > 0 ? bodyText : "";

  return `${method} ${path} HTTP/1.1\r\n${headerSection}\r\n${bodySection}`;
}

function buildInlineBodyReference(bodyText: string, mimeType: string | undefined): BodyReference {
  return {
    inlineText: bodyText,
    ...(mimeType ? { mimeType } : {}),
    // P2 4.3-8: sizeBytes is a byte count everywhere else. `string.length`
    // counts UTF-16 code units, which underestimates multi-byte UTF-8 payloads
    // and skewed large-body handling thresholds.
    sizeBytes: new TextEncoder().encode(bodyText).length,
  };
}

function buildPendingTiming(): TimingBreakdown {
  return {
    totalMs: 0,
  };
}
