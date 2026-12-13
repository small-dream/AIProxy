import { relaunch } from "@tauri-apps/plugin-process";
import { check } from "@tauri-apps/plugin-updater";

import { coerceAppError } from "@aiproxy/shared-types";

import { getUpdateProxy } from "@/services/commands/app";
import { isTauriRuntime } from "@/services/commands/runtime";
import { logDevWarn } from "@/services/logger/dev-logger";

type PendingUpdate = NonNullable<Awaited<ReturnType<typeof check>>>;

let pendingUpdate: PendingUpdate | null = null;

// The updater reports progress once per network chunk (typically every few
// kilobytes). Writing each one into the store re-renders the update dialog and
// the settings row hundreds of times per second and starves the webview, which
// made large downloads feel stalled even on a fast connection. Coalesce them to
// a UI-friendly cadence; the byte counter itself stays exact.
const UPDATE_PROGRESS_INTERVAL_MS = 200;

// P2 4.3-6: single-flight guard for downloadAndInstall. Both the settings page
// and the update dialog can trigger an install, and nothing else serializes
// them — two overlapping installs used to download concurrently. Later callers
// join the in-flight promise instead of starting a second download (their own
// progress callback is simply not wired into the running one).
let installInFlight: Promise<void> | null = null;

export type AppUpdateInfo = {
  body?: string;
  currentVersion: string;
  date?: string;
  version: string;
};

export type AppUpdateProgress = {
  contentLength?: number;
  downloaded: number;
};

function createProgress(downloaded: number, contentLength?: number): AppUpdateProgress {
  return {
    downloaded,
    ...(contentLength === undefined ? {} : { contentLength }),
  };
}

/**
 * Run the update check through the detected system proxy, falling back to a
 * direct connection when the proxied attempt fails. A stale proxy setting (a
 * VPN client that exited without restoring the system proxy, a proxy that
 * needs credentials) must degrade to the previous behaviour instead of
 * disabling update checks entirely.
 */
async function checkUpdate(proxy: string | null): Promise<Awaited<ReturnType<typeof check>>> {
  try {
    return await check({ timeout: 30_000, ...(proxy ? { proxy } : {}) });
  } catch (error) {
    if (!proxy) throw error;
    logDevWarn("ui.updater", "update_check_proxy_failed", {
      error: coerceAppError(error).message,
    });
    return await check({ timeout: 30_000 });
  }
}

export async function checkForAppUpdate(): Promise<AppUpdateInfo | null> {
  if (!isTauriRuntime()) {
    throw new Error("Updates are available only in the desktop app.");
  }

  // reqwest (the updater's HTTP client) ignores the Windows/macOS system proxy,
  // so without this the download connects to GitHub directly while the browser
  // takes the fast proxied route. The plugin applies the proxy supplied at
  // check time to the later download of the same update handle.
  const proxy = await getUpdateProxy();

  let update: Awaited<ReturnType<typeof check>>;
  try {
    update = await checkUpdate(proxy);
  } catch (error) {
    // P2 4.3-6: a failed check must drop any stale pending handle — keeping
    // it would let a later install target an update object that may already
    // be installed or superseded.
    pendingUpdate = null;
    throw error;
  }
  pendingUpdate = update;

  if (!update) return null;

  return {
    currentVersion: update.currentVersion,
    version: update.version,
    ...(update.body === undefined ? {} : { body: update.body }),
    ...(update.date === undefined ? {} : { date: update.date }),
  };
}

export async function installPendingAppUpdate(
  onProgress?: (progress: AppUpdateProgress) => void,
): Promise<void> {
  // P2 4.3-6: never start a second concurrent downloadAndInstall.
  if (installInFlight) {
    return installInFlight;
  }

  if (!pendingUpdate) {
    // P2-35: a failed install/relaunch drops the handle, but the update dialog
    // keeps the failure visible and offers "retry". Re-check here so that retry
    // can succeed instead of permanently failing with "No pending update"
    // until the dialog is reopened.
    await checkForAppUpdate();
    if (!pendingUpdate) {
      throw new Error("No pending update is available. Check for updates first.");
    }
  }

  const update = pendingUpdate;
  let downloaded = 0;
  let contentLength: number | undefined;

  const install = (async () => {
    let lastProgressAt = 0;
    const reportProgress = (force: boolean) => {
      const now = Date.now();
      if (!force && now - lastProgressAt < UPDATE_PROGRESS_INTERVAL_MS) return;
      lastProgressAt = now;
      onProgress?.(createProgress(downloaded, contentLength));
    };

    await update.downloadAndInstall((event) => {
      switch (event.event) {
        case "Started":
          downloaded = 0;
          contentLength = event.data.contentLength ?? undefined;
          reportProgress(true);
          break;
        case "Progress":
          downloaded += event.data.chunkLength;
          reportProgress(false);
          break;
        case "Finished":
          reportProgress(true);
          break;
      }
    });

    await relaunch();
  })();

  installInFlight = install
    .catch((error: unknown) => {
      // A failed download/install (or relaunch) leaves the pending handle
      // stale — drop it so the next attempt re-checks instead of retrying an
      // update object that may already be superseded. Clear the single-flight
      // guard here too: a retry started right after the rejection must not join
      // the already-settled failed promise (P2-35).
      pendingUpdate = null;
      installInFlight = null;
      throw error;
    })
    .finally(() => {
      installInFlight = null;
    });

  // Await the guarded handle, not the raw install: the derived promise is what
  // concurrent joiners receive, and awaiting it here guarantees it always has
  // a handler — otherwise a failed install with no joiner would surface as an
  // unhandled rejection.
  await installInFlight;
}
