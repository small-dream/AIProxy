import { describe, expect, it } from "vitest";

import { SESSION_DETAIL_ERROR_CODES, isRetryableSessionDetailError } from "./sessions";

describe("session detail error classification", () => {
  it("retries only the explicit transient storage errors", () => {
    expect(
      isRetryableSessionDetailError({
        code: SESSION_DETAIL_ERROR_CODES.busy,
        message: "Database is busy.",
      }),
    ).toBe(true);
    expect(
      isRetryableSessionDetailError({
        code: SESSION_DETAIL_ERROR_CODES.io,
        message: "Temporary I/O failure.",
      }),
    ).toBe(true);
    expect(
      isRetryableSessionDetailError(
        JSON.stringify({ code: "SESSION_DETAIL_BUSY", message: "busy" }),
      ),
    ).toBe(true);
  });

  it("treats decode, missing fragment, poison and legacy errors as deterministic", () => {
    for (const code of [
      SESSION_DETAIL_ERROR_CODES.decode,
      SESSION_DETAIL_ERROR_CODES.fragmentNotFound,
      "DB_POISONED",
      "INTERNAL_ERROR",
      "SESSION_NOT_FOUND",
      "UNKNOWN_ERROR",
    ]) {
      expect(isRetryableSessionDetailError({ code, message: code })).toBe(false);
    }
    expect(isRetryableSessionDetailError(new Error("network cancelled"))).toBe(false);
    expect(isRetryableSessionDetailError(undefined)).toBe(false);
  });
});
