import type {
  BodyReference,
  ComposedRequestInput,
  HeaderEntry,
  SessionDetail,
  SessionSummary,
  TimingBreakdown,
} from "@aiproxy/shared-types";

import { inferProtocolMetadata } from "./session-protocol.helpers";

export const PENDING_SESSION_TIMEOUT_MS = 120_000;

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

export function markTimedOutPendingSession(
  session: SessionSummary,
  nowMs = Date.now(),
  timeoutMs = PENDING_SESSION_TIMEOUT_MS,
): SessionSummary {
  if (!isPendingSessionTimedOut(session, nowMs, timeoutMs)) {
    return session;
  }

  const startedAtMs = Date.parse(session.startedAt);
  const durationMs = Number.isFinite(startedAtMs)
    ? Math.max(timeoutMs, nowMs - startedAtMs)
    : timeoutMs;

  return {
    ...session,
    durationMs,
    finishedAt: new Date(
      Number.isFinite(startedAtMs) ? startedAtMs + durationMs : nowMs,
    ).toISOString(),
    statusCode: 504,
  };
}

export function isPendingSessionTimedOut(
  session: SessionSummary,
  nowMs = Date.now(),
  timeoutMs = PENDING_SESSION_TIMEOUT_MS,
): boolean {
  if (session.statusCode > 0) {
    return false;
  }

  const startedAtMs = Date.parse(session.startedAt);
  if (!Number.isFinite(startedAtMs)) {
    return false;
  }

  return nowMs - startedAtMs >= timeoutMs;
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
