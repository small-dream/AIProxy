import { describe, expect, it } from "vitest";

import type { GrpcClientStarted } from "@aiproxy/shared-types";

import {
  createGrpcClientCallView,
  grpcClientCallFinished,
  grpcClientCallMetadata,
  type GrpcClientMessageEvent,
  grpcClientMessagePreview,
  markGrpcRequestClosed,
  mergeGrpcClientEvent,
  MAX_GRPC_CLIENT_HISTORY_BYTES,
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

function message(sequence: number, direction: "request" | "response"): GrpcClientMessageEvent {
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
    expect(mergeGrpcClientEvent(state, message(1, "response"))).toBe(state);
    expect(mergeGrpcClientEvent(state, message(3, "response"))).toBe(state);
  });

  it("accounts for the UTF-8 display text when it exceeds the wire size", () => {
    const event = { ...message(1, "response"), message: { reply: "你好" } };

    const state = mergeGrpcClientEvent(createGrpcClientCallView(started()), event);

    const expected = JSON.stringify(event.message, null, 2);
    expect(grpcClientMessagePreview(event).text).toBe(expected);
    expect(state.retainedMessageBytes).toBe(new TextEncoder().encode(expected).byteLength);
  });

  it("retains late headers and terminal status while trimming the oldest message by bytes", () => {
    let state = createGrpcClientCallView(started());
    const sizeBytes = MAX_GRPC_CLIENT_HISTORY_BYTES / 4;
    for (let sequence = 2; sequence <= 5; sequence += 1) {
      state = mergeGrpcClientEvent(state, { ...message(sequence, "response"), sizeBytes });
    }
    expect(state.retainedMessageBytes).toBe(MAX_GRPC_CLIENT_HISTORY_BYTES);
    expect(state.droppedEvents).toBe(0);

    state = mergeGrpcClientEvent(state, { ...message(6, "response"), sizeBytes });
    state = mergeGrpcClientEvent(state, {
      callId: "call-1",
      sequence: 1,
      elapsedMs: 1,
      kind: "responseHeaders",
      headers: [{ name: "x-header", value: "one" }],
      metadataTruncated: true,
    });
    state = mergeGrpcClientEvent(state, {
      callId: "call-1",
      sequence: 7,
      elapsedMs: 7,
      kind: "finished",
      ok: true,
      statusCode: 0,
      durationMs: 7,
      trailers: [],
    });

    expect(state.events.map((event) => event.sequence)).toEqual([1, 3, 4, 5, 6, 7]);
    expect(state.responseHeaders?.metadataTruncated).toBe(true);
    expect(state.ended).toBe(true);
    expect(state.droppedEvents).toBe(1);
    expect(state.responseCount).toBe(5);
    expect(state.retainedMessageBytes).toBe(MAX_GRPC_CLIENT_HISTORY_BYTES);
  });

  it("keeps an oversized newest message and discards it once a newer message arrives", () => {
    let state = createGrpcClientCallView(started());
    state = mergeGrpcClientEvent(state, message(1, "request"));
    state = mergeGrpcClientEvent(state, {
      callId: "call-1",
      sequence: 2,
      elapsedMs: 2,
      kind: "responseHeaders",
      headers: [],
    });
    state = mergeGrpcClientEvent(state, message(3, "response"));

    state = mergeGrpcClientEvent(state, {
      ...message(5, "response"),
      sizeBytes: MAX_GRPC_CLIENT_HISTORY_BYTES + 1,
    });
    state = mergeGrpcClientEvent(state, message(4, "request"));
    expect(state.events.map((event) => event.sequence)).toEqual([2, 5]);
    expect(state.droppedEvents).toBe(3);

    const newest = message(6, "request");
    state = mergeGrpcClientEvent(state, newest);
    expect(state.events.map((event) => event.sequence)).toEqual([2, 6]);
    expect(state.retainedMessageBytes).toBe(grpcClientMessagePreview(newest).bytes);
    expect(state.droppedEvents).toBe(4);
  });
});
