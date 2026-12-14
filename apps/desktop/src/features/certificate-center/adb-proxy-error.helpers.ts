import { coerceAppError } from "@aiproxy/shared-types";

import type { TranslationKey, TranslationParams } from "@/i18n";
import { AppCommandError } from "@/services/commands/errors";

/**
 * Backend error code returned when the device refuses the ADB `settings put`
 * because its ROM withholds `android.permission.WRITE_SECURE_SETTINGS`.
 */
export const ADB_PROXY_PERMISSION_DENIED_CODE = "ADB_PROXY_PERMISSION_DENIED";

type Translate = (key: TranslationKey, params?: TranslationParams) => string;

type AndroidAdbProxyErrorContext = {
  host?: string | undefined;
  port?: number | undefined;
};

/**
 * Rewrites the backend's permission-denial error into localized, actionable
 * guidance. Devices can refuse `settings put global http_proxy` when their
 * vendor ROM withholds WRITE_SECURE_SETTINGS from the adb shell; retrying the
 * same command cannot succeed, so point at the OEM developer option and the
 * manual Wi-Fi proxy fallback instead. Other errors pass through untouched.
 */
export function localizeAndroidAdbProxyError(
  error: unknown,
  action: "set" | "clear",
  t: Translate,
  context: AndroidAdbProxyErrorContext = {},
): unknown {
  const normalized = coerceAppError(error);

  if (normalized.code !== ADB_PROXY_PERMISSION_DENIED_CODE) {
    return error;
  }

  const key: TranslationKey =
    action === "set"
      ? "certificatesPage.mobile.adbProxyPermissionDeniedSet"
      : "certificatesPage.mobile.adbProxyPermissionDeniedClear";

  return new AppCommandError(
    normalized.code,
    action === "set" ? t(key, { host: context.host ?? "", port: context.port ?? "" }) : t(key),
  );
}
