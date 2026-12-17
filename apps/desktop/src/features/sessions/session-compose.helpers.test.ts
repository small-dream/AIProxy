import { describe, expect, it } from "vitest";
import type { BodyReference, SessionDetail, SessionSummary } from "@aiproxy/shared-types";

import { buildComposeLoadInput } from "./session-compose.helpers";

function createSessionSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    durationMs: 42,
    finishedAt: "2026-05-09T10:00:00.000Z",
    host: "api.example.com",
    id: "session-1",
    method: "POST",
    path: "/submit",
    protocol: "https",
    sizeBytes: 128,
    startedAt: "2026-05-09T10:00:00.000Z",
    statusCode: 200,
    url: "https://api.example.com/submit",
    ...overrides,
  };
}

function createSessionDetail(requestBody: BodyReference): SessionDetail {
  return {
    cookies: [],
    id: "session-1",
    queryParams: [],
    requestBody,
    requestHeaders: [{ name: "content-type", value: requestBody.mimeType ?? "" }],
    responseHeaders: [],
    summary: createSessionSummary(),
  };
}

describe("buildComposeLoadInput", () => {
  it("keeps urlencoded request bodies as structured compose form entries", () => {
    const input = buildComposeLoadInput(
      createSessionSummary(),
      createSessionDetail({
        inlineText: "_sessionKey=50%3A386&first_launch=0&experiment_names=%5B%22a%22%2C%22b%22%5D",
        mimeType: "application/x-www-form-urlencoded",
        sizeBytes: 78,
      }),
    );

    expect(input.bodyType).toBe("urlencoded");
    expect(input.urlEncodedEntries).toEqual([
      { name: "_sessionKey", value: "50:386" },
      { name: "first_launch", value: "0" },
      { name: "experiment_names", value: '["a","b"]' },
    ]);
  });

  it("keeps multipart text fields as structured compose form entries", () => {
    const input = buildComposeLoadInput(
      createSessionSummary(),
      createSessionDetail({
        inlineText:
          "--boundary\r\n" +
          'Content-Disposition: form-data; name="email"\r\n\r\n' +
          "user@example.com\r\n" +
          "--boundary--\r\n",
        mimeType: "multipart/form-data; boundary=boundary",
        sizeBytes: 93,
      }),
    );

    expect(input.bodyType).toBe("formdata");
    expect(input.formDataEntries).toEqual([{ name: "email", value: "user@example.com" }]);
  });

  it("falls back to raw text when multipart fields cannot be represented by the compose form editor", () => {
    const input = buildComposeLoadInput(
      createSessionSummary(),
      createSessionDetail({
        inlineText:
          "--boundary\r\n" +
          'Content-Disposition: form-data; name="upload"; filename="payload.bin"\r\n' +
          "Content-Type: application/octet-stream\r\n\r\n" +
          "abc\r\n" +
          "--boundary--\r\n",
        mimeType: "multipart/form-data; boundary=boundary",
        sizeBytes: 132,
      }),
    );

    expect(input.bodyType).toBe("raw");
    expect(input.rawLanguage).toBe("text");
  });

  it("keeps a base64-only multipart body read-only instead of dropping or corrupting it", () => {
    const raw = Buffer.from([
      ...Buffer.from(
        '--xyz\r\nContent-Disposition: form-data; name="file"; filename="blob.bin"\r\nContent-Type: application/octet-stream\r\n\r\n',
      ),
      0x00,
      0xff,
      0x80,
      0x0a,
      0x0d,
      ...Buffer.from("\r\n--xyz--\r\n"),
    ]);
    const base64 = raw.toString("base64");
    const input = buildComposeLoadInput(
      createSessionSummary(),
      createSessionDetail({
        base64Text: base64,
        mimeType: "multipart/form-data; boundary=xyz",
        sizeBytes: raw.length,
      }),
    );

    expect(input.bodyType).toBe("raw");
    expect(input.bodyReadOnly).toBe(true);
    expect(input.bodyBase64).toBe(base64);
    expect(input.body).toBe("");
    expect(input.bodySizeBytes).toBe(raw.length);
    expect(input.bodyMimeType).toBe("multipart/form-data; boundary=xyz");
    expect(Buffer.from(input.bodyBase64!, "base64")).toEqual(raw);
  });

  it("keeps plain text bodies editable when both inlineText and base64Text are present", () => {
    const input = buildComposeLoadInput(
      createSessionSummary(),
      createSessionDetail({
        inlineText: '{"ok":true}',
        base64Text: Buffer.from('{"ok":true}').toString("base64"),
        mimeType: "application/json",
        sizeBytes: 11,
      }),
    );

    expect(input.bodyReadOnly).toBeUndefined();
    expect(input.bodyBase64).toBeUndefined();
    expect(input.body).toBe('{"ok":true}');
    expect(input.bodyType).toBe("raw");
    expect(input.rawLanguage).toBe("json");
  });

  it("strips stale decoded-body headers when loading a captured encoded text request", () => {
    const detail = createSessionDetail({
      inlineText: '{"ok":true}',
      mimeType: "application/json",
      sizeBytes: 11,
    });
    const input = buildComposeLoadInput(createSessionSummary(), {
      ...detail,
      requestHeaders: [
        { name: "Content-Type", value: "application/json" },
        { name: "Content-Encoding", value: "gzip" },
        { name: "Content-MD5", value: "stale-md5" },
        { name: "Digest", value: "sha-256=stale" },
        { name: "Content-Digest", value: "sha-256=:stale:" },
        { name: "Repr-Digest", value: "sha-256=:stale:" },
        { name: "ETag", value: '"stale"' },
        { name: "Content-Length", value: "29" },
        { name: "Transfer-Encoding", value: "chunked" },
        { name: "X-Keep", value: "1" },
      ],
    });

    expect(input.body).toBe('{"ok":true}');
    expect(input.bodyBase64).toBeUndefined();
    expect(input.bodyReadOnly).toBeUndefined();
    expect(input.bodyType).toBe("raw");
    expect(input.headers).toEqual([
      { name: "Content-Type", value: "application/json" },
      { name: "X-Keep", value: "1" },
    ]);
  });

  it("strips stale decoded-body and framing headers when loading captured binary", () => {
    const raw = Buffer.from([0x00, 0xff, 0x80, 0x0a]);
    const detail = createSessionDetail({
      base64Text: raw.toString("base64"),
      mimeType: "application/octet-stream",
      sizeBytes: raw.length,
    });
    const input = buildComposeLoadInput(createSessionSummary(), {
      ...detail,
      requestHeaders: [
        { name: "Content-Type", value: "application/octet-stream" },
        { name: "Content-Encoding", value: "gzip" },
        { name: "Content-MD5", value: "stale-md5" },
        { name: "Digest", value: "sha-256=stale" },
        { name: "Content-Length", value: "999" },
        { name: "X-Keep", value: "1" },
      ],
    });

    expect(input.bodyReadOnly).toBe(true);
    expect(Buffer.from(input.bodyBase64!, "base64")).toEqual(raw);
    expect(input.headers).toEqual([
      { name: "Content-Type", value: "application/octet-stream" },
      { name: "X-Keep", value: "1" },
    ]);
  });

  it("keeps framing headers for ordinary uncompressed captured text", () => {
    const detail = createSessionDetail({
      inlineText: '{"ok":true}',
      mimeType: "application/json",
      sizeBytes: 11,
    });
    const headers = [
      { name: "Content-Type", value: "application/json" },
      { name: "Content-Length", value: "11" },
      { name: "X-Keep", value: "1" },
    ];
    const input = buildComposeLoadInput(createSessionSummary(), {
      ...detail,
      requestHeaders: headers,
    });

    expect(input.body).toBe('{"ok":true}');
    expect(input.headers).toEqual(headers);
  });
});
