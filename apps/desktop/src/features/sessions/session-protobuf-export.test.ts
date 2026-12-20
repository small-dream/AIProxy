import type { ProtobufDecodeResult, SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { describe, expect, it, vi } from "vitest";

import {
  buildHarEntry,
  buildProtobufHarExtension,
  buildSessionSnapshot,
  exportHarSessions,
} from "./session-export.helpers";

function summary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    id: "grpc-1",
    method: "POST",
    host: "grpc.example.test",
    path: "/demo.EchoService/Unary",
    protocol: "h2",
    applicationProtocol: "grpc",
    startedAt: "2026-12-20T00:00:00Z",
    finishedAt: "2026-12-20T00:00:01Z",
    durationMs: 5,
    sizeBytes: 12,
    statusCode: 200,
    responseMimeType: "application/grpc",
    url: "https://grpc.example.test/demo.EchoService/Unary",
    ...overrides,
  };
}

function detail(overrides: Partial<SessionDetail> = {}): SessionDetail {
  const baseSummary = overrides.summary ?? summary();
  return {
    id: baseSummary.id,
    summary: baseSummary,
    cookies: [],
    queryParams: [],
    requestHeaders: [{ name: "content-type", value: "application/grpc" }],
    responseHeaders: [{ name: "content-type", value: "application/grpc" }],
    requestBody: { base64Text: "AAAAAA==", mimeType: "application/grpc", sizeBytes: 4 },
    responseBody: {
      base64Text: "AAAAAA==",
      mimeType: "application/grpc",
      sizeBytes: 4,
    },
    ...overrides,
  };
}

function decodedResult(overrides: Partial<ProtobufDecodeResult> = {}): ProtobufDecodeResult {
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
    frames: [
      { index: 0, kind: "data", offset: 0, length: 8, compressed: false, decoded: { id: "7" } },
      { index: 1, kind: "trailer", offset: 8, length: 15, compressed: false, decoded: null },
    ],
    status: { state: "ok", code: 0, name: "OK", source: "httpTrailer" },
    bodyAvailability: "present",
    bodyCoverage: { complete: true, decodedDataFrameIndexes: [0], reasons: {} },
    termination: { applicability: "responseRpc", trust: "valid", code: 0, source: "httpTrailer" },
    partial: false,
    omittedFields: [{ path: "$.payload", reason: "bytes", count: 1 }],
    ...overrides,
  };
}

describe("HAR Protobuf decode extension", () => {
  it("is off by default and preserves raw postData/content byte-for-byte", () => {
    const entry = detail();
    const without = buildHarEntry(entry);
    const withExtension = buildHarEntry(entry, {
      includeProtobufDecoded: true,
      protobufResults: { response: { result: decodedResult() } },
    });
    expect(without).not.toHaveProperty("_aiproxy");
    expect(withExtension.request.postData).toEqual(without.request.postData);
    expect(withExtension.response.content).toEqual(without.response.content);
    expect(withExtension.request.postData).toMatchObject({ encoding: "base64", text: "AAAAAA==" });
    expect((withExtension as Record<string, unknown>)._aiproxy).toMatchObject({
      protobuf: {
        projection: "redacted-text",
        visibleFieldsOnly: true,
        partial: false,
        response: { result: { resolution: "confirmed" } },
      },
    });
  });

  it("never exports an unconfirmed decoded result", () => {
    const extension = buildProtobufHarExtension({
      response: {
        result: decodedResult({
          resolution: "candidate",
          frames: [
            {
              index: 0,
              kind: "data",
              offset: 0,
              length: 8,
              compressed: false,
              decoded: { secret: "plaintext-must-not-leak" },
            },
          ],
        }),
      },
    });
    expect(extension.partial).toBe(true);
    expect(extension.errors[0]).toMatchObject({
      part: "response",
      code: "PROTOBUF_TYPE_UNCONFIRMED",
    });
    expect(JSON.stringify(extension)).not.toContain("plaintext-must-not-leak");
    expect(extension.response).toEqual({
      error: {
        code: "PROTOBUF_TYPE_UNCONFIRMED",
        message: "Only confirmed Protobuf bindings are included in exports.",
      },
    });
  });

  it("writes decode failures as extension reasons without failing the export", async () => {
    const decoder = vi.fn(async ({ part }: { part: string }) => {
      if (part === "request")
        throw { code: "HTTP_LAYER_UNRESOLVED", message: "outer layer unresolved" };
      return decodedResult();
    });
    const result = await exportHarSessions([summary()], {
      fileName: "out.har",
      includeProtobufDecoded: true,
      decodeProtobuf: decoder,
      loadDetail: async () => detail(),
      saveFile: async () => undefined,
    });
    expect(result?.sessionCount).toBe(1);
    expect(decoder).toHaveBeenCalledTimes(2);
    const entry = buildHarEntry(detail(), {
      includeProtobufDecoded: true,
      protobufResults: {
        request: { error: { code: "HTTP_LAYER_UNRESOLVED", message: "outer layer unresolved" } },
        response: { result: decodedResult() },
      },
    });
    const extension = (entry as Record<string, unknown>)._aiproxy as {
      protobuf: { partial: boolean; errors: unknown[] };
    };
    expect(extension.protobuf.partial).toBe(true);
    expect(extension.protobuf.errors).toHaveLength(1);
  });

  it("marks partial coverage and budget exhaustion, and snapshot keeps coverage/termination", async () => {
    const partial = decodedResult({
      bodyCoverage: {
        complete: false,
        decodedDataFrameIndexes: [0],
        reasons: { outputTruncated: true },
      },
      partial: true,
    });
    const extension = buildProtobufHarExtension({ response: { result: partial } });
    expect(extension.partial).toBe(true);
    expect(extension.bodyCoverage).toMatchObject({
      complete: false,
      reasons: ["outputTruncated"],
    });
    const snapshot = buildSessionSnapshot([detail()], {
      "grpc-1": { response: { result: partial } },
    });
    expect(JSON.stringify(snapshot)).toContain("bodyCoverage");
    expect(JSON.stringify(snapshot)).toContain("termination");
    expect(JSON.stringify(snapshot)).toContain("visibleFieldsOnly");

    const saved: string[] = [];
    const calls: string[] = [];
    await exportHarSessions([summary()], {
      fileName: "out.har",
      includeProtobufDecoded: true,
      protobufBatchBudgetBytes: 1,
      decodeProtobuf: async ({ part }) => {
        calls.push(part);
        return decodedResult();
      },
      loadDetail: async () => detail(),
      saveFile: async ({ content }) => {
        saved.push(content);
      },
    });
    const archive = JSON.parse(saved[0] ?? "") as {
      log: {
        entries: Array<{ _aiproxy?: { protobuf?: { partial: boolean; errors: unknown[] } } }>;
      };
    };
    expect(calls.length).toBeLessThanOrEqual(2);
    expect(archive.log.entries[0]?._aiproxy?.protobuf?.partial).toBe(true);
    expect(archive.log.entries[0]?._aiproxy?.protobuf?.errors.length).toBeGreaterThan(0);
  });
});
