import type { GrpcClientEvent, GrpcClientStarted } from "@aiproxy/shared-types";

/** Keep the live workbench responsive for very long streams. */
export const MAX_GRPC_CLIENT_VISIBLE_EVENTS = 1024;

export type GrpcClientCallView = {
  callId: string;
  started: GrpcClientStarted;
  events: GrpcClientEvent[];
  droppedEvents: number;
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
    lastSequence: 0,
    requestOpen: started.clientStreaming,
    ended: false,
  };
}

export function mergeGrpcClientEvent(
  state: GrpcClientCallView,
  event: GrpcClientEvent,
): GrpcClientCallView {
  if (event.callId !== state.callId) return state;
  if (state.events.some((existing) => existing.sequence === event.sequence)) return state;
  const events = [...state.events, event].sort((left, right) => left.sequence - right.sequence);
  let droppedEvents = state.droppedEvents;
  if (events.length > MAX_GRPC_CLIENT_VISIBLE_EVENTS) {
    const drop = events.length - MAX_GRPC_CLIENT_VISIBLE_EVENTS;
    events.splice(0, drop);
    droppedEvents += drop;
  }
  const ended = event.kind === "finished" || state.ended;
  return {
    ...state,
    events,
    droppedEvents,
    lastSequence: Math.max(state.lastSequence, event.sequence),
    requestOpen: event.kind === "finished" ? false : state.requestOpen,
    ended,
  };
}

export function markGrpcRequestClosed(state: GrpcClientCallView): GrpcClientCallView {
  return state.requestOpen ? { ...state, requestOpen: false } : state;
}

export function grpcClientCallFinished(state: GrpcClientCallView) {
  for (let index = state.events.length - 1; index >= 0; index -= 1) {
    const event = state.events[index];
    if (event?.kind === "finished") return event;
  }
  return undefined;
}

export function grpcClientCallMetadata(state: GrpcClientCallView) {
  const headers = state.events.find((event) => event.kind === "responseHeaders");
  const finished = grpcClientCallFinished(state);
  return {
    headers: headers?.kind === "responseHeaders" ? headers.headers : [],
    trailers: finished?.trailers ?? [],
  };
}
