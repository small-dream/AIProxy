import type { GrpcClientEvent, GrpcClientStarted } from "@aiproxy/shared-types";

/** Keep the live workbench responsive for very long streams. */
export const MAX_GRPC_CLIENT_VISIBLE_EVENTS = 1024;
export const MAX_GRPC_CLIENT_HISTORY_BYTES = 16 * 1024 * 1024;

export type GrpcClientMessageEvent = Extract<
  GrpcClientEvent,
  { kind: "requestMessage" | "responseMessage" }
>;

function isMessage(event: GrpcClientEvent): event is GrpcClientMessageEvent {
  return event.kind === "requestMessage" || event.kind === "responseMessage";
}

const encoder = new TextEncoder();
const previews = new WeakMap<GrpcClientMessageEvent, { text: string; bytes: number }>();

/** Share the formatted text between accounting and rendering without pinning evicted events. */
export function grpcClientMessagePreview(event: GrpcClientMessageEvent) {
  const cached = previews.get(event);
  if (cached) return cached;

  let text: string;
  if (event.kind === "responseMessage" && event.decodeError) {
    text = [event.decodeError, event.decodeErrorMessage].filter(Boolean).join(" · ");
  } else {
    try {
      text = JSON.stringify(event.message, null, 2) ?? String(event.message);
    } catch {
      text = String(event.message);
    }
  }
  const preview = { text, bytes: Math.max(event.sizeBytes, encoder.encode(text).byteLength) };
  previews.set(event, preview);
  return preview;
}

export type GrpcClientCallView = {
  callId: string;
  started: GrpcClientStarted;
  events: GrpcClientEvent[];
  droppedEvents: number;
  droppedThroughSequence: number;
  retainedMessageBytes: number;
  requestCount: number;
  responseCount: number;
  responseHeaders: Extract<GrpcClientEvent, { kind: "responseHeaders" }> | undefined;
  finished: Extract<GrpcClientEvent, { kind: "finished" }> | undefined;
  lastSequence: number;
  requestOpen: boolean;
  ended: boolean;
};

export function createGrpcClientCallView(started: GrpcClientStarted): GrpcClientCallView {
  return {
    callId: started.callId,
    started,
    events: [],
    droppedEvents: 0,
    droppedThroughSequence: 0,
    retainedMessageBytes: 0,
    requestCount: 0,
    responseCount: 0,
    responseHeaders: undefined,
    finished: undefined,
    lastSequence: 0,
    requestOpen: started.clientStreaming,
    ended: false,
  };
}

export function mergeGrpcClientEvent(
  state: GrpcClientCallView,
  event: GrpcClientEvent,
): GrpcClientCallView {
  if (event.callId !== state.callId || event.sequence === state.lastSequence) return state;
  if (state.finished && event.sequence >= state.finished.sequence) return state;
  if (isMessage(event) && event.sequence <= state.droppedThroughSequence) return state;
  if (event.kind === "responseHeaders" && state.responseHeaders) return state;
  if (event.kind === "finished" && state.finished) return state;

  // The native stream normally appends. Only search the window for late arrivals.
  let position = state.events.length;
  if (event.sequence < state.lastSequence) {
    let low = 0;
    while (low < position) {
      const mid = Math.floor((low + position) / 2);
      const sequence = state.events[mid]!.sequence;
      if (sequence === event.sequence) return state;
      if (sequence < event.sequence) low = mid + 1;
      else position = mid;
    }
  }
  let events = state.events.slice();
  events.splice(position, 0, event);
  const responseHeaders = event.kind === "responseHeaders" ? event : state.responseHeaders;
  const finished = event.kind === "finished" ? event : state.finished;
  let retainedMessageBytes =
    state.retainedMessageBytes + (isMessage(event) ? grpcClientMessagePreview(event).bytes : 0);
  let droppedThroughSequence = state.droppedThroughSequence;
  const messageCount = events.length - (responseHeaders ? 1 : 0) - (finished ? 1 : 0);
  let drop = 0;
  let cursor = 0;
  // Keep headers, terminal status and at least the newest message, even if oversized.
  while (
    messageCount - drop > 1 &&
    (events.length - drop > MAX_GRPC_CLIENT_VISIBLE_EVENTS ||
      retainedMessageBytes > MAX_GRPC_CLIENT_HISTORY_BYTES)
  ) {
    const oldest = events[cursor++]!;
    if (!isMessage(oldest)) continue;
    retainedMessageBytes -= grpcClientMessagePreview(oldest).bytes;
    droppedThroughSequence = oldest.sequence;
    drop += 1;
  }
  if (drop === 1) events.splice(cursor - 1, 1);
  else if (drop > 1) {
    events = events.filter((entry) => !isMessage(entry) || entry.sequence > droppedThroughSequence);
  }
  return {
    ...state,
    events,
    responseHeaders,
    finished,
    retainedMessageBytes,
    droppedThroughSequence,
    droppedEvents: state.droppedEvents + drop,
    requestCount: state.requestCount + (event.kind === "requestMessage" ? 1 : 0),
    responseCount: state.responseCount + (event.kind === "responseMessage" ? 1 : 0),
    lastSequence: Math.max(state.lastSequence, event.sequence),
    requestOpen: !finished && state.requestOpen,
    ended: Boolean(finished),
  };
}

export function markGrpcRequestClosed(state: GrpcClientCallView): GrpcClientCallView {
  return state.requestOpen ? { ...state, requestOpen: false } : state;
}

export function grpcClientCallFinished(state: GrpcClientCallView) {
  return state.finished;
}

export function grpcClientCallMetadata(state: GrpcClientCallView) {
  return {
    headers: state.responseHeaders?.headers ?? [],
    trailers: state.finished?.trailers ?? [],
  };
}
