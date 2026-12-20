import { describe, expect, it } from "vitest";

import type { GrpcClientEvent, GrpcClientStarted } from "@aiproxy/shared-types";

import {
  createGrpcClientCallView,
  grpcClientCallFinished,
  grpcClientCallMetadata,
  markGrpcRequestClosed,
  mergeGrpcClientEvent,
  MAX_GRPC_CLIENT_VISIBLE_EVENTS,
} from "./grpc-client-call";

function started(clientStreaming = true): GrpcClientStarted {
  return {
    callId: "call-1",
    service: "test.EchoService",
    method: "Chat",
    path: "/test.EchoService/Chat",
    inputType: "test.Echo",
    outputType: "test.Echo",
    clientStreaming,
    serverStreaming: true,
  };
}

function message(sequence: number, direction: "request" | "response"): GrpcClientEvent {
  const common = { callId: "call-1", sequence, elapsedMs: sequence };
  return direction === "request"
    ? {
        ...common,
        kind: "requestMessage",
        index: sequence,
        sizeBytes: 2,
        message: { message: `req-${sequence}` },
      }
    : {
        ...common,
        kind: "responseMessage",
        index: sequence,
        sizeBytes: 2,
        message: { message: `res-${sequence}` },
      };
}

describe("gRPC client call view", () => {
  it("orders by sequence, ignores duplicates and keeps the stream open until half-close", () => {
    let state = createGrpcClientCallView(started());
    expect(state.requestOpen).toBe(true);
    state = mergeGrpcClientEvent(state, message(2, "response"));
    state = mergeGrpcClientEvent(state, message(1, "request"));
    state = mergeGrpcClientEvent(state, message(1, "request"));
    expect(state.events.map((event) => event.sequence)).toEqual([1, 2]);
    expect(state.requestOpen).toBe(true);
    state = markGrpcRequestClosed(state);
    expect(state.requestOpen).toBe(false);
  });

  it("records headers, trailers and terminal status separately", () => {
    let state = createGrpcClientCallView(started(false));
    expect(state.requestOpen).toBe(false);
    state = mergeGrpcClientEvent(state, {
      callId: "call-1",
      sequence: 1,
      elapsedMs: 1,
      kind: "responseHeaders",
      headers: [{ name: "x-header", value: "one" }],
    });
    state = mergeGrpcClientEvent(state, {
      callId: "call-1",
      sequence: 2,
      elapsedMs: 2,
      kind: "finished",
      ok: false,
      statusCode: 5,
      statusName: "NOT_FOUND",
      statusMessage: "missing",
      trailers: [{ name: "x-trailer", value: "two" }],
      durationMs: 4,
    });
    expect(state.ended).toBe(true);
    expect(grpcClientCallFinished(state)).toMatchObject({ ok: false, statusCode: 5 });
    expect(grpcClientCallMetadata(state)).toEqual({
      headers: [{ name: "x-header", value: "one" }],
      trailers: [{ name: "x-trailer", value: "two" }],
    });
  });

  it("ignores other call ids and bounds retained events with a dropped count", () => {
    let state = createGrpcClientCallView(started());
    state = mergeGrpcClientEvent(state, { ...message(1, "request"), callId: "other" });
    expect(state.events).toEqual([]);
    for (let sequence = 1; sequence <= MAX_GRPC_CLIENT_VISIBLE_EVENTS + 2; sequence += 1) {
      state = mergeGrpcClientEvent(state, message(sequence, "response"));
    }
    expect(state.events).toHaveLength(MAX_GRPC_CLIENT_VISIBLE_EVENTS);
    expect(state.droppedEvents).toBe(2);
    expect(state.events[0]?.sequence).toBe(3);
  });
});
