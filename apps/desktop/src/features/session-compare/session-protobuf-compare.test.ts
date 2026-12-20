import type {
  ProtobufDecodeResult,
  ProtobufFrame,
  SessionDetail,
  SessionSummary,
} from "@aiproxy/shared-types";
import { describe, expect, it } from "vitest";

import { enMessages } from "@/i18n/messages/en";

import { buildSessionDiffPayload } from "./session-diff.helpers";

function summary(id: string): SessionSummary {
  return {
    id,
    method: "POST",
    host: "grpc.example.test",
    path: "/demo.EchoService/Unary",
    protocol: "h2",
    applicationProtocol: "grpc",
    startedAt: "2026-12-20T00:00:00Z",
    finishedAt: "2026-12-20T00:00:01Z",
    durationMs: 10,
    sizeBytes: 20,
    statusCode: 200,
    url: "https://grpc.example.test/demo.EchoService/Unary",
  };
}

function detail(id: string): SessionDetail {
  return {
    id,
    summary: summary(id),
    cookies: [],
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    responseBody: { sizeBytes: 20, mimeType: "application/grpc" },
  };
}

function frame(
  index: number,
  decoded: unknown,
  error?: ProtobufDecodeResult["frames"][number]["error"],
): ProtobufFrame {
  return {
    index,
    kind: "data",
    offset: index * 10,
    length: 8,
    compressed: false,
    decoded,
    ...(error ? { error } : {}),
  };
}

function result(
  overrides: Partial<ProtobufDecodeResult> = {},
  decoded: unknown = { id: "7", payload: { $type: "bytes", length: 4, omitted: true } },
): ProtobufDecodeResult {
  return {
    resolution: "confirmed",
    selection: {
      descriptorSetId: "set-1",
      sha256: "a".repeat(64),
      messageType: "demo.Echo",
      service: "demo.EchoService",
      method: "Unary",
      source: "sessionBinding",
    },
    frames: [frame(0, decoded)],
    status: { state: "ok", code: 0, source: "httpTrailer" },
    bodyAvailability: "present",
    bodyCoverage: { complete: true, decodedDataFrameIndexes: [0], reasons: {} },
    termination: { applicability: "responseRpc", trust: "valid", code: 0, source: "httpTrailer" },
    partial: false,
    omittedFields: [{ path: "$.payload", reason: "bytes", count: 1 }],
    ...overrides,
  };
}

const messages = enMessages.comparePage.diffText;

describe("Protobuf compare payload", () => {
  it("reports visible fields without implying hidden bytes are equal", () => {
    const left = result();
    const right = result();
    const payload = buildSessionDiffPayload(detail("a"), detail("b"), {
      includeBodyForAi: true,
      redact: true,
      messages: messages as never,
      protobuf: { response: { left, right } },
    });
    expect(payload.coverage?.complete).toBe(true);
    expect(payload.comparison?.visibleFieldsEqual).toBe(true);
    expect(payload.comparison?.omittedFields).toEqual([
      { path: "$.payload", reason: "bytes", count: 2 },
    ]);
    expect(payload.schemaComparison?.sameSchema).toBe(true);
    const section = payload.sections.find((item) => item.key === "responseBody");
    expect(section?.partial).toBeUndefined();
    const visibleEntry = section?.protobuf?.metadataEntries.find((entry) =>
      entry.path.endsWith(".visibleFields"),
    );
    expect(visibleEntry).toMatchObject({ kind: "unchanged" });
    expect(visibleEntry?.before).toContain("Visible fields unchanged");
    expect(JSON.stringify(payload)).not.toContain("bodies equal");
    expect(JSON.stringify(payload)).not.toContain("body equal");
  });

  it("shows schema differences even when projected fields are identical", () => {
    const payload = buildSessionDiffPayload(detail("a"), detail("b"), {
      includeBodyForAi: true,
      redact: true,
      messages: messages as never,
      protobuf: {
        response: {
          left: result(),
          right: result({
            selection: {
              descriptorSetId: "set-2",
              sha256: "b".repeat(64),
              messageType: "other.Echo",
              service: "other.EchoService",
              method: "Unary",
              source: "sessionBinding",
            },
          }),
        },
      },
    });
    expect(payload.schemaComparison?.sameSchema).toBe(false);
    expect(payload.schemaComparison?.differences).toEqual(
      expect.arrayContaining(["messageType", "descriptorSetId", "descriptorSha256", "rpcMethod"]),
    );
    const section = payload.sections.find((item) => item.key === "responseBody");
    expect(
      section?.protobuf?.metadataEntries.find((entry) => entry.path.endsWith(".schema"))?.kind,
    ).toBe("changed");
    expect(
      section?.protobuf?.metadataEntries.find((entry) => entry.path.endsWith(".schemaMatches")),
    ).toMatchObject({ kind: "unchanged" });
    expect(
      section?.protobuf?.metadataEntries.find((entry) => entry.path.endsWith(".schemaMatches"))
        ?.before,
    ).toContain("Schema differs");
  });

  it("marks incomplete coverage as partial and never reports full equality", () => {
    const right = result({
      frames: [
        frame(0, { id: "7", payload: { $type: "bytes", length: 4, omitted: true } }),
        frame(1, null, { code: "PROTOBUF_TRUNCATED_FRAME", message: "tail" }),
      ],
      bodyCoverage: {
        complete: false,
        decodedDataFrameIndexes: [0],
        reasons: { captureTruncated: true, decodeErrorFrames: true, unknownFields: true },
      },
      partial: true,
    });
    const payload = buildSessionDiffPayload(detail("a"), detail("b"), {
      includeBodyForAi: true,
      redact: true,
      messages: messages as never,
      protobuf: { response: { left: result(), right } },
    });
    expect(payload.coverage?.partial).toBe(true);
    expect(payload.coverage?.reasons).toEqual(
      expect.arrayContaining(["captureTruncated", "decodeErrorFrames", "unknownFields"]),
    );
    expect(payload.coverage?.uncomparedFrameIndexes).toContain(1);
    expect(payload.comparison?.visibleFieldsEqual).toBe(false);
    expect(payload.sections.find((item) => item.key === "responseBody")?.partial).toBe(true);
  });

  it("drops all decoded content, frame paths and status text when includeBodyForAi is off", () => {
    const sensitive = result({}, { token: "super-secret-token-value", nested: { password: "pw" } });
    const options = {
      includeBodyForAi: true as boolean,
      redact: true,
      messages: messages as never,
      protobuf: { response: { left: sensitive, right: sensitive } },
    };
    const viewed = buildSessionDiffPayload(detail("a"), detail("b"), options);
    expect(JSON.stringify(viewed)).toContain("super-secret-token-value");
    const sent = buildSessionDiffPayload(detail("a"), detail("b"), {
      ...options,
      includeBodyForAi: false,
    });
    const serialized = JSON.stringify(sent);
    expect(serialized).not.toContain("super-secret-token-value");
    expect(serialized).not.toContain("password");
    expect(serialized).not.toContain("frames[");
    expect(serialized).not.toContain("protobuf.");
    expect(sent.coverage).toBeUndefined();
    expect(sent.comparison).toBeUndefined();
    expect(sent.schemaComparison).toBeUndefined();
  });

  it("keeps notApplicable termination independent from complete body coverage", () => {
    const request = result({
      status: { state: "absent" },
      termination: { applicability: "notApplicable" },
      selection: {
        descriptorSetId: "set-1",
        sha256: "a".repeat(64),
        messageType: "demo.EchoRequest",
        source: "sessionBinding",
      },
    });
    const payload = buildSessionDiffPayload(detail("a"), detail("b"), {
      includeBodyForAi: true,
      redact: true,
      messages: messages as never,
      protobuf: { request: { left: request, right: request } },
    });
    expect(payload.coverage?.complete).toBe(true);
    expect(payload.coverage?.partial).toBe(false);
    const section = payload.sections.find((item) => item.key === "requestBody");
    expect(section?.partial).toBeUndefined();
    expect(
      section?.protobuf?.metadataEntries.find((entry) => entry.path.endsWith(".termination")),
    ).toMatchObject({
      kind: "unchanged",
      before: "Not applicable",
      after: "Not applicable",
    });
  });
});
