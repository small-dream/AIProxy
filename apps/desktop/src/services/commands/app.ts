import { invoke } from "@tauri-apps/api/core";

import { coerceAppError, parseAppBuildInfo, type AppBuildInfo } from "@aiproxy/shared-types";

import { logDevDebug, logDevInfo } from "@/services/logger/dev-logger";

import { isTauriRuntime, reportCommandFailure } from "./runtime";

const fallbackAppBuildInfo: AppBuildInfo = {
  // `__APP_VERSION__` is injected from apps/desktop/package.json at build time,
  // so the non-Tauri fallback cannot drift from the released version.
  version: __APP_VERSION__,
  buildNumber: "0",
  versionIdentifier: `${__APP_VERSION__}+0`,
  commitHash: "dev",
};

export async function getAppBuildInfo(): Promise<AppBuildInfo> {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "get_app_build_info_bypassed_non_tauri_runtime");
    return fallbackAppBuildInfo;
  }

  try {
    logDevDebug("ui.commands", "get_app_build_info_requested");
    return parseAppBuildInfo(await invoke<unknown>("get_app_build_info"));
  } catch (error) {
    reportCommandFailure("get_app_build_info", error);
    throw coerceAppError(error);
  }
}

export async function showLogFile(): Promise<string> {
  if (!isTauriRuntime()) {
    logDevDebug("ui.commands", "show_log_file_bypassed_non_tauri_runtime");
    return "";
  }

  try {
    logDevInfo("ui.commands", "show_log_file_requested");
    const logFile = await invoke<string>("show_log_file");
    logDevInfo("ui.commands", "show_log_file_succeeded", { logFile });
    return logFile;
  } catch (error) {
    reportCommandFailure("show_log_file", error);
    throw coerceAppError(error);
  }
}

/**
 * Explicit system proxy the updater should route its check/download through,
 * so it follows the same path to GitHub as the user's browser. Returns null
 * when updates should connect directly (no explicit proxy, a PAC script, or
 * the proxy is AIProxy's own listener) and on detection failure — proxy
 * discovery must never block an update.
 */
export async function getUpdateProxy(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }

  try {
    const proxy = await invoke<string | null>("get_update_proxy");
    logDevDebug("ui.commands", "get_update_proxy_resolved", {
      proxy: proxy ?? "direct",
    });
    return proxy ?? null;
  } catch (error) {
    reportCommandFailure("get_update_proxy", error);
    return null;
  }
}
