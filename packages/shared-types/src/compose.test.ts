import { describe, expect, it } from "vitest";

import { createMockComposeSessionDetail, isComposedRequestInput } from "./compose";

const baseInput = {
  workspaceId: "default",
  method: "POST",
  url: "https://api.example.com/upload",
  headers: [],
};

describe("isComposedRequestInput bodyBase64 guard", () => {
  it("accepts an absent or string bodyBase64", () => {
    expect(isComposedRequestInput(baseInput)).toBe(true);
    expect(isComposedRequestInput({ ...baseInput, bodyBase64: "AAEC" })).toBe(true);
  });

  it("rejects non-string bodyBase64 values", () => {
    expect(isComposedRequestInput({ ...baseInput, bodyBase64: 42 })).toBe(false);
    expect(isComposedRequestInput({ ...baseInput, bodyBase64: null })).toBe(false);
    expect(isComposedRequestInput({ ...baseInput, bodyBase64: { data: "AAEC" } })).toBe(false);
  });
});

describe("createMockComposeSessionDetail bodyBase64", () => {
  it("keeps raw base64 body bytes and their content type", () => {
    const detail = createMockComposeSessionDetail({
      ...baseInput,
      headers: [
        { name: "Content-Type", value: "multipart/form-data; boundary=abc" },
        { name: "Content-Length", value: "9999" },
      ],
      bodyBase64: "AAEC/w==",
    });

    expect(detail.requestBody).toEqual({
      base64Text: "AAEC/w==",
      sizeBytes: 4,
      mimeType: "multipart/form-data; boundary=abc",
    });
    expect(detail.requestBody?.inlineText).toBeUndefined();
  });

  it("keeps plain text bodies unchanged", () => {
    const detail = createMockComposeSessionDetail({ ...baseInput, body: '{"ok":true}' });

    expect(detail.requestBody).toEqual({
      inlineText: '{"ok":true}',
      sizeBytes: 11,
      mimeType: "text/plain",
    });
  });
});
