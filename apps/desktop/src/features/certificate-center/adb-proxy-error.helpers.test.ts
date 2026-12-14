import { beforeEach, describe, expect, it, vi } from "vitest";

import { AppCommandError } from "@/services/commands/errors";

import {
  ADB_PROXY_PERMISSION_DENIED_CODE,
  localizeAndroidAdbProxyError,
} from "./adb-proxy-error.helpers";

const t = vi.fn((key: string, params?: Record<string, unknown>) =>
  params ? `${key}:${JSON.stringify(params)}` : key,
);

const permissionDenied = {
  code: ADB_PROXY_PERMISSION_DENIED_CODE,
  message: "Android device denied adb shell: WRITE_SECURE_SETTINGS",
};

beforeEach(() => {
  t.mockClear();
});

describe("localizeAndroidAdbProxyError", () => {
  it("turns a set-proxy permission denial into localized guidance with host and port", () => {
    const localized = localizeAndroidAdbProxyError(permissionDenied, "set", t, {
      host: "192.168.0.107",
      port: 8888,
    });

    expect(localized).toBeInstanceOf(AppCommandError);
    expect((localized as AppCommandError).code).toBe(ADB_PROXY_PERMISSION_DENIED_CODE);
    expect((localized as AppCommandError).message).toContain(
      "certificatesPage.mobile.adbProxyPermissionDeniedSet",
    );
    expect((localized as AppCommandError).message).toContain("192.168.0.107");
    expect((localized as AppCommandError).message).toContain("8888");
  });

  it("uses clear-specific guidance for a clear-proxy permission denial", () => {
    const localized = localizeAndroidAdbProxyError(permissionDenied, "clear", t);

    expect((localized as AppCommandError).code).toBe(ADB_PROXY_PERMISSION_DENIED_CODE);
    expect((localized as AppCommandError).message).toBe(
      "certificatesPage.mobile.adbProxyPermissionDeniedClear",
    );
  });

  it("parses a JSON-encoded backend error string", () => {
    const localized = localizeAndroidAdbProxyError(JSON.stringify(permissionDenied), "set", t, {
      host: "10.0.0.8",
      port: 9090,
    });

    expect((localized as AppCommandError).code).toBe(ADB_PROXY_PERMISSION_DENIED_CODE);
    expect((localized as AppCommandError).message).toContain("10.0.0.8");
    expect((localized as AppCommandError).message).toContain("9090");
  });

  it("leaves unrelated errors untouched", () => {
    const other = { code: "INTERNAL_ERROR", message: "adb: device offline" };

    expect(localizeAndroidAdbProxyError(other, "set", t)).toBe(other);
    expect(t).not.toHaveBeenCalled();
  });
});
