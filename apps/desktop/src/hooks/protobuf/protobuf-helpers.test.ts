import type {
  BodyReference,
  ProtobufDecodeResult,
  ProtobufFramingInfo,
  SessionDetail,
  SessionSummary,
} from "@aiproxy/shared-types";
import { describe, expect, it } from "vitest";

import {
  HEX_PREVIEW_MAX_BYTES,
  buildBodyPrefixHexPreview,
  buildFrameHexPreview,
  describeGrpcStatus,
  formatHexPreviewRows,
  getProtobufCoverageReasons,
  getProtobufErrorHintKey,
  isGrpcProtobufSession,
  isPartialProtobufResult,
  readBodyByteRange,
  shortenSha256,
} from "./protobuf-helpers";

function makeSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id: "session-1",
    method: "POST",
    host: "grpc.example.test",
    path: "/demo.EchoService/Echo",
    protocol: "https",
    startedAt: "2026-12-20T00:00:00Z",
    finishedAt: "2026-12-20T00:00:01Z",
    durationMs: 100,
    sizeBytes: 128,
    statusCode: 200,
    url: "https://grpc.example.test/demo.EchoService/Echo",
    ...overrides,
  };
}

function makeDetail(overrides: Partial<SessionDetail> = {}): SessionDetail {
  return {
    id: "session-1",
    cookies: [],
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    summary: makeSummary(),
    ...overrides,
  };
}

function makeDecodeResult(overrides: Partial<ProtobufDecodeResult> = {}): ProtobufDecodeResult {
  return {
    resolution: "confirmed",
    frames: [],
    status: { state: "ok", code: 0, source: "trailers" },
    bodyAvailability: "present",
    bodyCoverage: { complete: true, decodedDataFrameIndexes: [], reasons: {} },
    termination: { applicability: "responseRpc", trust: "valid", code: 0, source: "trailers" },
    partial: false,
    ...overrides,
  };
}

function bytesOfLength(count: number): Uint8Array {
  const bytes = new Uint8Array(count);
  for (let index = 0; index < count; index += 1) {
    bytes[index] = index % 256;
  }
  return bytes;
}

describe("isGrpcProtobufSession", () => {
  it("recognizes gRPC and gRPC-Web protocols, headers, and MIME types", () => {
    expect(isGrpcProtobufSession(makeSummary({ applicationProtocol: "grpc" }))).toBe(true);
    expect(isGrpcProtobufSession(makeSummary({ protocol: "grpc-web" }))).toBe(true);
    expect(
      isGrpcProtobufSession(
        makeSummary(),
        makeDetail({
          responseHeaders: [{ name: "Content-Type", value: "application/grpc+proto" }],
        }),
      ),
    ).toBe(true);
    expect(
      isGrpcProtobufSession(makeSummary({ responseMimeType: "application/grpc-web-text" })),
    ).toBe(true);
  });

  it("does not classify bare Protobuf payloads as gRPC RPCs", () => {
    expect(
      isGrpcProtobufSession(
        makeSummary({ responseMimeType: "application/x-protobuf" }),
        makeDetail({
          requestBody: { mimeType: "application/x-protobuf", sizeBytes: 4 },
          responseBody: { mimeType: "application/x-protobuf", sizeBytes: 8 },
        }),
      ),
    ).toBe(false);
    expect(isGrpcProtobufSession(makeSummary({ responseMimeType: "application/json" }))).toBe(
      false,
    );
  });
});

describe("describeGrpcStatus", () => {
  it("returns null for notApplicable termination (requests and bare Protobuf)", () => {
    const result = makeDecodeResult({
      termination: { applicability: "notApplicable" },
      status: { state: "absent" },
    });
    expect(describeGrpcStatus(result)).toBeNull();
  });

  it("reports a valid ok status as success", () => {
    const summary = describeGrpcStatus(makeDecodeResult());
    expect(summary).toMatchObject({
      severity: "success",
      headlineKey: "inspector.protobuf.status.ok",
      trustKey: "inspector.protobuf.trust.valid",
    });
  });

  it("reports a valid error with code, name, message, and source", () => {
    const result = makeDecodeResult({
      status: {
        state: "error",
        code: 5,
        name: "NOT_FOUND",
        message: "missing resource",
        source: "trailers",
      },
      termination: {
        applicability: "responseRpc",
        trust: "valid",
        code: 5,
        source: "trailers",
      },
    });

    expect(describeGrpcStatus(result)).toMatchObject({
      code: 5,
      headlineKey: "inspector.protobuf.status.error",
      message: "missing resource",
      name: "NOT_FOUND",
      severity: "error",
      source: "trailers",
      trustKey: "inspector.protobuf.trust.valid",
    });
  });

  it("reports absent termination trust as unknown rather than success", () => {
    const result = makeDecodeResult({
      status: { state: "absent" },
      termination: { applicability: "responseRpc", trust: "absent" },
    });

    const summary = describeGrpcStatus(result);
    expect(summary).toMatchObject({
      headlineKey: "inspector.protobuf.status.absent",
      severity: "warning",
      trustKey: "inspector.protobuf.trust.absent",
    });
  });

  it("never reports success for invalid or conflicting trust, even with code 0", () => {
    const invalid = describeGrpcStatus(
      makeDecodeResult({
        status: { state: "ok", code: 0 },
        termination: {
          applicability: "responseRpc",
          trust: "invalid",
          code: 0,
          reason: "trailing data frame after trailer",
        },
      }),
    );
    expect(invalid).toMatchObject({
      headlineKey: "inspector.protobuf.status.invalid",
      reason: "trailing data frame after trailer",
      severity: "error",
      trustKey: "inspector.protobuf.trust.invalid",
    });

    const conflicting = describeGrpcStatus(
      makeDecodeResult({
        status: { state: "ok", code: 0 },
        termination: {
          applicability: "responseRpc",
          trust: "conflicting",
          code: 0,
          reason: "header conflicts with trailers",
        },
      }),
    );
    expect(conflicting).toMatchObject({
      headlineKey: "inspector.protobuf.status.conflicting",
      reason: "header conflicts with trailers",
      severity: "error",
      trustKey: "inspector.protobuf.trust.conflicting",
    });
  });

  it("treats an invalid status state as an error even when trust claims valid", () => {
    const summary = describeGrpcStatus(makeDecodeResult({ status: { state: "invalid", code: 0 } }));
    expect(summary?.headlineKey).toBe("inspector.protobuf.status.invalid");
    expect(summary?.severity).toBe("error");
  });
});

describe("coverage and partial classification", () => {
  it("does not mark notApplicable termination as partial when body coverage is complete", () => {
    const result = makeDecodeResult({
      termination: { applicability: "notApplicable" },
      bodyCoverage: { complete: true, decodedDataFrameIndexes: [0], reasons: {} },
    });
    expect(isPartialProtobufResult(result)).toBe(false);
  });

  it("marks incomplete coverage and unavailable bodies as partial", () => {
    expect(
      isPartialProtobufResult(
        makeDecodeResult({
          bodyCoverage: {
            complete: false,
            decodedDataFrameIndexes: [],
            reasons: { decodeLimit: true },
          },
        }),
      ),
    ).toBe(true);
    expect(
      isPartialProtobufResult(
        makeDecodeResult({
          bodyAvailability: "bodyUnavailable",
          bodyCoverage: {
            complete: false,
            decodedDataFrameIndexes: [],
            reasons: { bodyUnavailable: true },
          },
          partial: true,
        }),
      ),
    ).toBe(true);
    expect(isPartialProtobufResult(makeDecodeResult({ partial: true }))).toBe(true);
  });

  it("lists active coverage reasons in stable order with translation keys", () => {
    const reasons = getProtobufCoverageReasons({
      bodyUnavailable: true,
      captureTruncated: true,
      decodeLimit: true,
      httpLayerUnresolved: false,
      unknownFields: true,
    });
    expect(reasons.map((entry) => entry.key)).toEqual([
      "captureTruncated",
      "decodeLimit",
      "unknownFields",
      "bodyUnavailable",
    ]);
    expect(reasons.map((entry) => entry.labelKey)).toEqual([
      "inspector.protobuf.coverage.reasons.captureTruncated",
      "inspector.protobuf.coverage.reasons.decodeLimit",
      "inspector.protobuf.coverage.reasons.unknownFields",
      "inspector.protobuf.coverage.reasons.bodyUnavailable",
    ]);
  });
});

describe("bounded local hex previews", () => {
  const bytes = bytesOfLength(1500);
  const body: BodyReference = {
    base64Text: Buffer.from(bytes).toString("base64"),
    mimeType: "application/grpc",
    sizeBytes: bytes.length,
  };
  const framing: ProtobufFramingInfo = {
    kind: "grpc",
    offsetBasis: "body",
    encodingLayer: "identity",
    bodyLayerSource: "identity",
    originalBodySizeBytes: 1500,
    decodedTransportSizeBytes: 1500,
  };

  it("limits the body prefix to 1 KiB and reports truncation", () => {
    const preview = buildBodyPrefixHexPreview(body);
    expect(preview).toBeDefined();
    expect(preview?.bytes).toHaveLength(HEX_PREVIEW_MAX_BYTES);
    expect(preview?.totalBytes).toBe(1500);
    expect(preview?.truncated).toBe(true);
    expect([...(preview?.bytes ?? [])].slice(0, 4)).toEqual([0, 1, 2, 3]);
    expect([...(preview?.bytes ?? [])].at(-1)).toBe(255);

    const rows = formatHexPreviewRows(preview?.bytes ?? new Uint8Array());
    expect(rows).toHaveLength(64);
    expect(rows[0]?.offset).toBe("00000000");
    expect(rows[0]?.hex.startsWith("00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f")).toBe(true);
  });

  it("does not mark a small body as truncated", () => {
    const small: BodyReference = {
      base64Text: Buffer.from([0x00, 0x01, 0x02, 0xff]).toString("base64"),
      sizeBytes: 4,
    };
    const preview = buildBodyPrefixHexPreview(small);
    expect(preview?.bytes).toEqual(new Uint8Array([0x00, 0x01, 0x02, 0xff]));
    expect(preview?.truncated).toBe(false);
    expect(formatHexPreviewRows(preview?.bytes ?? new Uint8Array())[0]?.ascii).toBe("....");
  });

  it("reads an aligned base64 range without decoding the whole body", () => {
    const range = readBodyByteRange(body, 2, 4);
    expect(range).toEqual(new Uint8Array([2, 3, 4, 5]));
  });

  it("maps a frame's body-relative offset and length into a bounded raw preview", () => {
    const preview = buildFrameHexPreview(body, { offset: 2, length: 8 }, framing);
    expect(preview?.startOffset).toBe(2);
    expect(preview?.totalBytes).toBe(13);
    expect(preview?.truncated).toBe(false);
    expect(preview?.bytes).toEqual(bytes.slice(2, 15));

    const truncatedFrame = buildFrameHexPreview(body, { offset: 10, length: 1300 }, framing);
    expect(truncatedFrame?.bytes).toHaveLength(HEX_PREVIEW_MAX_BYTES);
    expect(truncatedFrame?.truncated).toBe(true);
    expect(truncatedFrame?.totalBytes).toBe(1305);
  });

  it("treats raw Protobuf frames as headerless and refuses out-of-range or non-body bases", () => {
    const rawFraming: ProtobufFramingInfo = {
      kind: "rawProtobuf",
      offsetBasis: "body",
      encodingLayer: "identity",
      bodyLayerSource: "identity",
      originalBodySizeBytes: 1500,
      decodedTransportSizeBytes: 1500,
    };
    const preview = buildFrameHexPreview(body, { offset: 0, length: 3 }, rawFraming);
    expect(preview?.totalBytes).toBe(3);
    expect(preview?.bytes).toEqual(bytes.slice(0, 3));

    expect(buildFrameHexPreview(body, { offset: 1495, length: 10 }, framing)).toBeUndefined();
    expect(
      buildFrameHexPreview(body, { offset: 0, length: 3 }, { ...framing, offsetBasis: "decoded" }),
    ).toBeUndefined();
  });

  it("encodes inline text bodies and returns undefined without body bytes", () => {
    const inlineBody: BodyReference = { inlineText: "hello", sizeBytes: 5 };
    expect([...(readBodyByteRange(inlineBody, 1, 3) ?? [])]).toEqual([101, 108, 108]);
    expect(buildBodyPrefixHexPreview(inlineBody)?.bytes).toEqual(new TextEncoder().encode("hello"));
    expect(buildBodyPrefixHexPreview({ sizeBytes: 5 })).toBeUndefined();
    expect(buildBodyPrefixHexPreview(undefined)).toBeUndefined();
  });
});

describe("display helpers", () => {
  it("shortens hashes and maps known error codes to localized hints", () => {
    expect(shortenSha256("a".repeat(64))).toBe(`${"a".repeat(12)}…`);
    expect(shortenSha256("abc")).toBe("abc");
    expect(getProtobufErrorHintKey("SESSION_NOT_COMPLETED")).toBe(
      "inspector.protobuf.errorHints.sessionNotCompleted",
    );
    expect(getProtobufErrorHintKey("HTTP_LAYER_UNRESOLVED")).toBe(
      "inspector.protobuf.errorHints.httpLayerUnresolved",
    );
    expect(getProtobufErrorHintKey("PROTOBUF_PROTO_COMPILE_FAILED")).toBe(
      "inspector.protobuf.errorHints.protoCompileFailed",
    );
    expect(getProtobufErrorHintKey("PROTOBUF_PROTO_SOURCE_INVALID")).toBe(
      "inspector.protobuf.errorHints.protoSourceInvalid",
    );
    expect(getProtobufErrorHintKey("UNKNOWN_CODE")).toBeUndefined();
  });
});
