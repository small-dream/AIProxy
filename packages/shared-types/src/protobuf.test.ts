import { describe, expect, it } from "vitest";

import {
  isProtobufSession,
  parseLiveGrpcFrameDetail,
  parseLiveGrpcSnapshot,
  parseProtobufDecodeResult,
  parseProtobufDescriptorSetSummaries,
  parseProtobufSessionBindings,
  parseSessionCompletionRecords,
  type ProtobufDecodeResult,
} from "./protobuf";

const result: ProtobufDecodeResult = {
  resolution: "confirmed",
  selection: {
    descriptorSetId: "set-1",
    sha256: "a".repeat(64),
    messageType: "demo.Echo",
    service: "demo.EchoService",
    method: "Unary",
    source: "sessionBinding",
  },
  frames: [
    {
      index: 0,
      kind: "data",
      offset: 0,
      length: 3,
      compressed: false,
      decoded: { id: "7" },
    },
    {
      index: 1,
      kind: "trailer",
      offset: 8,
      length: 15,
      compressed: false,
      decoded: null,
    },
  ],
  status: {
    state: "ok",
    code: 0,
    name: "OK",
    source: "grpcWebTrailerFrame",
    detailsPresent: false,
  },
  bodyAvailability: "present",
  bodyCoverage: { complete: true, decodedDataFrameIndexes: [0], reasons: {} },
  termination: {
    applicability: "responseRpc",
    trust: "valid",
    source: "grpcWebTrailerFrame",
    code: 0,
  },
  partial: false,
  framing: {
    kind: "grpcWebBinary",
    offsetBasis: "body",
    encodingLayer: "identity",
    bodyLayerSource: "identity",
    originalBodySizeBytes: 28,
    decodedTransportSizeBytes: 28,
  },
};

describe("protobuf shared contract", () => {
  it("preserves live frame positions and reports a dropped prefix", () => {
    const snapshot = {
      sessionId: "s1",
      requestCount: 1,
      responseCount: 1,
      droppedCount: 1,
      issues: [{ part: "response", reason: "frameTooLarge" }],
      frames: [
        {
          sequence: 2,
          part: "response",
          kind: "data",
          index: 0,
          offset: 0,
          elapsedMs: 3,
          length: 300000,
          compressed: false,
          available: false,
        },
      ],
    };

    expect(parseLiveGrpcSnapshot(snapshot)).toEqual(snapshot);
    expect(parseLiveGrpcSnapshot(null)).toBeNull();
    expect(() =>
      parseLiveGrpcSnapshot({ ...snapshot, frames: [...snapshot.frames, ...snapshot.frames] }),
    ).toThrow();
    expect(() =>
      parseLiveGrpcSnapshot({ ...snapshot, issues: [{ part: "response", reason: "unknown" }] }),
    ).toThrow();
    expect(() =>
      parseLiveGrpcSnapshot({ ...snapshot, frames: [{ ...snapshot.frames[0], hex: "ab" }] }),
    ).toThrow();
    expect(() => parseLiveGrpcSnapshot({ ...snapshot, droppedCount: 0 })).toThrow();
    expect(() =>
      parseLiveGrpcSnapshot({
        ...snapshot,
        frames: [{ ...snapshot.frames[0], sequence: 3 }],
      }),
    ).toThrow();
    expect(() =>
      parseLiveGrpcSnapshot({ ...snapshot, requestCount: Number.MAX_SAFE_INTEGER }),
    ).toThrow();
  });

  it("distinguishes evicted frames from empty payloads and checks live preview limits", () => {
    expect(parseLiveGrpcFrameDetail(null)).toBeNull();
    expect(parseLiveGrpcFrameDetail({ hex: "" })).toEqual({ hex: "" });
    expect(parseLiveGrpcFrameDetail({ hex: "ab".repeat(1024) })?.hex).toHaveLength(2048);
    expect(() => parseLiveGrpcFrameDetail({ hex: "ab".repeat(1025) })).toThrow();
    expect(() => parseLiveGrpcFrameDetail({ hex: "abc" })).toThrow();
    expect(() => parseLiveGrpcFrameDetail({ hex: "xx" })).toThrow();
    expect(() => parseLiveGrpcFrameDetail({ hex: "ab", preview: { partial: true } })).toThrow();
  });

  it("accepts the stable frames[] result and preserves trailer placeholders", () => {
    const parsed = parseProtobufDecodeResult(result);
    expect(parsed.frames[1]).toMatchObject({ index: 1, kind: "trailer", decoded: null });
    const withUnknownFields = parseProtobufDecodeResult({
      ...result,
      bodyCoverage: {
        complete: false,
        decodedDataFrameIndexes: [0],
        reasons: { unknownFields: true },
      },
      partial: true,
    });
    expect(withUnknownFields.bodyCoverage.reasons.unknownFields).toBe(true);
  });

  it("rejects malformed optional fields instead of silently dropping them", () => {
    expect(() =>
      parseProtobufDecodeResult({
        ...result,
        bodyCoverage: { ...result.bodyCoverage, complete: "yes" },
      }),
    ).toThrow();
    expect(() =>
      parseProtobufDecodeResult({ ...result, frames: [{ ...result.frames[0], index: "0" }] }),
    ).toThrow();
    expect(() =>
      parseProtobufDecodeResult({
        ...result,
        termination: { applicability: "notApplicable", trust: "valid" },
      }),
    ).toThrow();
  });

  it("accepts legacy omitted optional fields and notApplicable without trust", () => {
    const minimal: Record<string, unknown> = {
      resolution: "candidate",
      frames: [],
      status: { state: "absent" },
      bodyAvailability: "provablyEmpty",
      bodyCoverage: { complete: true, decodedDataFrameIndexes: [], reasons: {} },
      termination: { applicability: "notApplicable" },
      partial: false,
    };
    const parsed = parseProtobufDecodeResult(minimal);
    expect(parsed.selection).toBeUndefined();
    expect(parsed.termination).toEqual({ applicability: "notApplicable" });
  });

  it("parses descriptor summaries, bindings and committed completion records", () => {
    const descriptor = {
      id: "set-1",
      name: "demo.pb",
      fileName: "demo.pb",
      sha256: "b".repeat(64),
      sizeBytes: 120,
      createdAt: "2026-12-20T00:00:00Z",
      fileCount: 1,
      messageCount: 1,
      serviceCount: 1,
      packageNames: ["demo"],
      fileNames: ["demo.proto"],
      methods: [],
    };
    expect(parseProtobufDescriptorSetSummaries([descriptor])[0]?.id).toBe("set-1");
    expect(() =>
      parseProtobufDescriptorSetSummaries([{ ...descriptor, sha256: "short" }]),
    ).toThrow();
    expect(
      parseProtobufSessionBindings([
        {
          sessionId: "s1",
          part: "response",
          descriptorSetId: "set-1",
          descriptorSha256: "b".repeat(64),
          messageType: "demo.Echo",
          confirmedAt: "2026-12-20T00:00:00Z",
          bindingVersion: "v1",
        },
      ])[0]?.messageType,
    ).toBe("demo.Echo");
    expect(parseSessionCompletionRecords([{ sessionId: "s1", sequence: 0 }])).toHaveLength(1);
    expect(() => parseSessionCompletionRecords([{ sessionId: "s1", sequence: -1 }])).toThrow();
  });

  it("recognizes gRPC, gRPC-Web and raw Protobuf sessions without touching others", () => {
    const base = {
      id: "s1",
      method: "POST",
      host: "example.test",
      path: "/demo.EchoService/Unary",
      protocol: "h2",
      startedAt: "2026-12-20T00:00:00Z",
      finishedAt: "2026-12-20T00:00:01Z",
      durationMs: 1,
      sizeBytes: 1,
      statusCode: 200,
      url: "https://example.test/demo.EchoService/Unary",
    };
    expect(isProtobufSession({ ...base, applicationProtocol: "grpc" })).toBe(true);
    expect(
      isProtobufSession({
        ...base,
        applicationProtocol: "http",
        responseMimeType: "application/grpc-web+proto",
      }),
    ).toBe(true);
    expect(
      isProtobufSession({
        ...base,
        applicationProtocol: "http",
        responseMimeType: "application/json",
      }),
    ).toBe(false);
  });
});
