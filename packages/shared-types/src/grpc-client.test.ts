import { describe, expect, it } from "vitest";

import capturedEvents from "./contract-fixtures/grpc-client-events.json";
import { parseGrpcClientEvent, parseGrpcClientStarted, type GrpcClientEvent } from "./grpc-client";

const base = { callId: "call-1", sequence: 1, elapsedMs: 12 };

describe("gRPC client shared contract", () => {
  it("accepts the exact event payloads serialized by the desktop", () => {
    expect(capturedEvents.map(parseGrpcClientEvent)).toEqual(capturedEvents);
  });

  it("parses all event kinds without echoing message values in errors", () => {
    const events: GrpcClientEvent[] = [
      { ...base, kind: "responseHeaders", headers: [{ name: "x-test", value: "ok" }] },
      {
        ...base,
        kind: "requestMessage",
        index: 0,
        sizeBytes: 4,
        message: { message: "secret-value" },
      },
      {
        ...base,
        kind: "responseMessage",
        index: 0,
        sizeBytes: 7,
        message: { reply: "ok" },
      },
      {
        ...base,
        kind: "responseMessage",
        index: 1,
        sizeBytes: 2,
        decodeError: "PROTOBUF_DECODE_FAILED",
        decodeErrorMessage: "bad wire bytes",
      },
      {
        ...base,
        kind: "finished",
        ok: true,
        statusCode: 0,
        statusName: "OK",
        trailers: [{ name: "grpc-status", value: "0" }],
        durationMs: 30,
      },
      {
        ...base,
        kind: "finished",
        ok: false,
        statusCode: 5,
        statusName: "NOT_FOUND",
        statusMessage: "missing",
        trailers: [],
        durationMs: 30,
      },
    ];
    for (const event of events) {
      expect(parseGrpcClientEvent(event)).toEqual(event);
    }

    let caught: unknown;
    try {
      parseGrpcClientEvent({
        ...base,
        kind: "requestMessage",
        index: -1,
        sizeBytes: 4,
        message: "secret-value",
      });
    } catch (error) {
      caught = error;
    }
    expect(caught).toBeDefined();
    expect(JSON.stringify(caught)).not.toContain("secret-value");
  });

  it("keeps the terminal state when a legacy server sends excess metadata", () => {
    const trailers = Array.from({ length: 257 }, () => ({ name: "x-id-bin", value: "YQ==" }));
    const result = parseGrpcClientEvent({
      ...base,
      kind: "finished",
      ok: true,
      statusCode: 0,
      durationMs: 5,
      trailers,
    });
    expect(result).toEqual({
      ...base,
      kind: "finished",
      ok: true,
      statusCode: 0,
      durationMs: 5,
      metadataTruncated: true,
      trailers: trailers.slice(0, 256),
    });
  });

  it("rejects malformed event shapes and inconsistent terminal successes", () => {
    const bad: unknown[] = [
      null,
      { ...base, kind: "unknown" },
      { ...base, sequence: 0, kind: "responseHeaders", headers: [] },
      { ...base, kind: "responseHeaders", headers: "no" },
      { ...base, kind: "responseHeaders", headers: [], metadataTruncated: "yes" },
      { ...base, kind: "requestMessage", index: 0, sizeBytes: 1 },
      { ...base, kind: "responseMessage", index: 0, sizeBytes: 1 },
      {
        ...base,
        kind: "responseMessage",
        index: 0,
        sizeBytes: 1,
        message: null,
        decodeError: "PROTOBUF_DECODE_FAILED",
      },
      { ...base, kind: "finished", ok: true, statusCode: 0, durationMs: 1 },
      {
        ...base,
        kind: "finished",
        ok: true,
        statusCode: 5,
        trailers: [],
        durationMs: 1,
      },
      {
        ...base,
        kind: "finished",
        ok: false,
        statusCode: 17,
        trailers: [],
        durationMs: 1,
      },
    ];
    for (const event of bad) {
      expect(() => parseGrpcClientEvent(event)).toThrow();
    }
  });

  it("validates the start result shape", () => {
    const started = {
      callId: "call-1",
      service: "test.EchoService",
      method: "Chat",
      path: "/test.EchoService/Chat",
      inputType: "test.Echo",
      outputType: "test.Echo",
      clientStreaming: true,
      serverStreaming: true,
    };
    expect(parseGrpcClientStarted(started)).toEqual(started);
    expect(() => parseGrpcClientStarted({ ...started, path: "relative" })).toThrow();
    expect(() => parseGrpcClientStarted({ ...started, clientStreaming: "yes" })).toThrow();
  });
});
