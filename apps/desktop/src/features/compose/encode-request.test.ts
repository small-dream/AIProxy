import { describe, expect, it } from "vitest";

import { encodeComposedRequest } from "./encode-request";

function input(overrides: Partial<Parameters<typeof encodeComposedRequest>[0]> = {}) {
  return {
    body: "",
    bodyType: "none" as const,
    formDataEntries: [],
    headers: [],
    rawLanguage: "json" as const,
    url: "https://example.com",
    urlEncodedEntries: [],
    ...overrides,
  };
}

describe("encodeComposedRequest", () => {
  it("returns no body for bodyType none", () => {
    const result = encodeComposedRequest(input());
    expect(result.textBody).toBeUndefined();
    expect(result.multipartEntries).toBeUndefined();
  });

  it("encodes raw bodies and appends the matching Content-Type", () => {
    const result = encodeComposedRequest(
      input({ bodyType: "raw", rawLanguage: "json", body: '{"ok":true}' }),
    );
    expect(result.textBody).toBe('{"ok":true}');
    expect(result.headers).toEqual([{ name: "Content-Type", value: "application/json" }]);
  });

  it("does not override an existing Content-Type header", () => {
    const result = encodeComposedRequest(
      input({
        bodyType: "raw",
        rawLanguage: "json",
        body: "x",
        headers: [{ name: "content-type", value: "text/custom" }],
      }),
    );
    expect(result.headers).toEqual([{ name: "content-type", value: "text/custom" }]);
  });

  it("encodes urlencoded entries with URI encoding and filters empty names", () => {
    const result = encodeComposedRequest(
      input({
        bodyType: "urlencoded",
        urlEncodedEntries: [
          { name: "a b", value: "x&y" },
          { name: "  ", value: "ignored" },
        ],
      }),
    );
    expect(result.textBody).toBe("a%20b=x%26y");
    expect(result.headers).toEqual([
      { name: "Content-Type", value: "application/x-www-form-urlencoded" },
    ]);
  });

  it("emits multipart entries for formdata without a text body", () => {
    const result = encodeComposedRequest(
      input({
        bodyType: "formdata",
        formDataEntries: [
          { name: "field", value: "value" },
          { name: " ", value: "ignored" },
        ],
      }),
    );
    expect(result.multipartEntries).toHaveLength(1);
    expect(result.multipartEntries?.[0]).toMatchObject({
      kind: "text",
      name: "field",
      value: "value",
    });
    expect(result.textBody).toBeUndefined();
    // The multipart Content-Type is added by the Rust send path (C3).
    expect(result.headers).toEqual([]);
  });

  it("substitutes variables across headers, body, and form entries", () => {
    const vars = new Map([
      ["host", "api.example.com"],
      ["token", "secret"],
    ]);
    const result = encodeComposedRequest(
      input({
        bodyType: "raw",
        rawLanguage: "json",
        body: '{"token":"{{token}}"}',
        headers: [{ name: "x-host", value: "{{host}}" }],
      }),
      vars,
    );
    expect(result.textBody).toBe('{"token":"secret"}');
    expect(result.headers).toEqual([
      { name: "x-host", value: "api.example.com" },
      { name: "Content-Type", value: "application/json" },
    ]);
  });

  it("leaves file tokens untouched while substituting the part name", () => {
    const vars = new Map([["dir", "/tmp/aiproxy"]]);
    const result = encodeComposedRequest(
      input({
        bodyType: "formdata",
        formFiles: [{ name: "{{dir}}/upload", fileName: "a.txt", fileToken: "token-a" }],
      }),
      vars,
    );
    expect(result.multipartEntries?.[0]).toMatchObject({
      kind: "file",
      name: "/tmp/aiproxy/upload",
      fileToken: "token-a",
    });
  });

  it("substitutes variables in the url", () => {
    const result = encodeComposedRequest(
      input({
        url: "https://{{host}}/items/{{id}}",
      }),
      new Map([
        ["host", "api.example.com"],
        ["id", "42"],
      ]),
    );
    expect(result.url).toBe("https://api.example.com/items/42");
  });

  it("forwards a read-only binary body as untouched base64 with clean framing headers", () => {
    const raw = Buffer.from([0x00, 0xff, 0x80, 0xc3, 0x28, 0x0a, 0x0d, 0x7f]);
    const base64 = raw.toString("base64");
    const result = encodeComposedRequest(
      input({
        bodyType: "raw",
        bodyReadOnly: true,
        bodyBase64: base64,
        body: "",
        headers: [
          { name: "Content-Type", value: "multipart/form-data; boundary=xyz" },
          { name: "Content-Length", value: "1" },
          { name: "transfer-encoding", value: "chunked" },
          { name: "Content-Encoding", value: "gzip" },
          { name: "Content-MD5", value: "stale-md5" },
          { name: "Digest", value: "sha-256=stale" },
          { name: "Content-Digest", value: "sha-256=:stale:" },
          { name: "Repr-Digest", value: "sha-256=:stale:" },
          { name: "ETag", value: '"stale"' },
          { name: "X-Token", value: "{{token}}" },
        ],
      }),
      new Map([["token", "secret"]]),
    );

    expect(result.bodyBase64).toBe(base64);
    expect(result.textBody).toBeUndefined();
    expect(result.multipartEntries).toBeUndefined();
    expect(result.headers).toEqual([
      { name: "Content-Type", value: "multipart/form-data; boundary=xyz" },
      { name: "X-Token", value: "secret" },
    ]);
    expect(Buffer.from(result.bodyBase64!, "base64")).toEqual(raw);
  });

  it("does not append a text Content-Type for a read-only binary body", () => {
    const result = encodeComposedRequest(
      input({
        bodyType: "none",
        bodyReadOnly: true,
        bodyBase64: "AAEC/w==",
      }),
    );

    expect(result.bodyBase64).toBe("AAEC/w==");
    expect(result.headers).toEqual([]);
    expect(result.textBody).toBeUndefined();
  });

  it("preserves user-composed Content-Encoding and checksum headers for ordinary Compose", () => {
    const result = encodeComposedRequest(
      input({
        bodyType: "raw",
        rawLanguage: "text",
        body: "user-supplied-body",
        headers: [
          { name: "Content-Type", value: "application/octet-stream" },
          { name: "Content-Encoding", value: "gzip" },
          { name: "Content-MD5", value: "user-md5" },
          { name: "Digest", value: "sha-256=user-digest" },
          { name: "Content-Length", value: "18" },
        ],
      }),
    );

    expect(result.textBody).toBe("user-supplied-body");
    expect(result.bodyBase64).toBeUndefined();
    expect(result.headers).toEqual([
      { name: "Content-Type", value: "application/octet-stream" },
      { name: "Content-Encoding", value: "gzip" },
      { name: "Content-MD5", value: "user-md5" },
      { name: "Digest", value: "sha-256=user-digest" },
      { name: "Content-Length", value: "18" },
    ]);
  });
});
