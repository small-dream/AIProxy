import { beforeEach, describe, expect, it, vi } from "vitest";
import { relaunch } from "@tauri-apps/plugin-process";
import { check } from "@tauri-apps/plugin-updater";

import { getUpdateProxy } from "@/services/commands/app";

import { checkForAppUpdate, installPendingAppUpdate } from "./app-updater";

vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@/services/commands/runtime", () => ({ isTauriRuntime: () => true }));
vi.mock("@/services/commands/app", () => ({ getUpdateProxy: vi.fn() }));

type DownloadAndInstall = (onEvent?: (event: never) => void) => Promise<void>;

function makePendingUpdate(downloadAndInstall: DownloadAndInstall) {
  return {
    currentVersion: "0.1.23",
    version: "0.1.24",
    body: "release notes",
    date: undefined,
    downloadAndInstall,
  } as never;
}

/** A controllable downloadAndInstall: resolves when the returned trigger fires. */
function deferredDownload() {
  let resolve!: () => void;
  const fn = vi.fn(
    () =>
      new Promise<void>((res) => {
        resolve = res;
      }),
  ) as unknown as DownloadAndInstall & ReturnType<typeof vi.fn>;
  return { fn, resolve: () => resolve() };
}

// Module-level updater state (pendingUpdate / installInFlight) persists between
// tests in this file; the cases below are ordered to build on that deliberately
// and each documents the state it depends on.
describe("app-updater", () => {
  beforeEach(() => {
    vi.mocked(relaunch).mockReset();
    vi.mocked(check).mockReset();
    vi.mocked(getUpdateProxy).mockReset();
    // Default: no explicit system proxy, so these cases exercise direct
    // connections unless a test opts into a proxy.
    vi.mocked(getUpdateProxy).mockResolvedValue(null);
  });

  // P2 4.3-6: a failed check must drop a previously captured pending update —
  // otherwise a later install targets an object that may be installed or
  // superseded already.
  it("clears the stale pending update when a check fails", async () => {
    const good = deferredDownload();
    vi.mocked(check).mockResolvedValueOnce(makePendingUpdate(good.fn));
    await checkForAppUpdate();

    vi.mocked(check).mockRejectedValueOnce(new Error("registry unreachable"));
    await expect(checkForAppUpdate()).rejects.toThrow("registry unreachable");

    // With no valid snapshot the install must refuse instead of downloading.
    await expect(installPendingAppUpdate()).rejects.toThrow("No pending update");
    expect(good.fn).not.toHaveBeenCalled();
  });

  // P2 4.3-6: settings page and update dialog both funnel into this service;
  // overlapping calls must join one running install instead of starting a
  // second concurrent downloadAndInstall.
  it("joins an in-flight install instead of starting a second download", async () => {
    const download = deferredDownload();
    vi.mocked(check).mockResolvedValue(makePendingUpdate(download.fn));
    await checkForAppUpdate();

    const first = installPendingAppUpdate();
    const second = installPendingAppUpdate();
    await Promise.resolve();
    expect(download.fn).toHaveBeenCalledTimes(1);

    download.resolve();
    await Promise.all([first, second]);
    expect(relaunch).toHaveBeenCalledTimes(1);
  });

  // The single-flight guard must clear once the install settles, otherwise a
  // subsequent install attempt would silently no-op forever.
  it("allows a new install after the previous one completes", async () => {
    const download = deferredDownload();
    vi.mocked(check).mockResolvedValue(makePendingUpdate(download.fn));
    await checkForAppUpdate();

    const first = installPendingAppUpdate();
    download.resolve();
    await first;

    const second = installPendingAppUpdate();
    download.resolve(); // resolves the SECOND download created just above
    await second;
    expect(download.fn).toHaveBeenCalledTimes(2);
  });

  // Review follow-up (P2 4.3-6): the awaited promise must be the guarded
  // handle — awaiting only the raw install leaves installInFlight rejected
  // with no handler when there are no concurrent joiners, surfacing as an
  // unhandled rejection.
  it("propagates an install failure and keeps the guard reusable", async () => {
    const failing = vi.fn(async () => {
      throw new Error("download aborted");
    }) as unknown as DownloadAndInstall;
    vi.mocked(check).mockResolvedValue(makePendingUpdate(failing));
    await checkForAppUpdate();

    await expect(installPendingAppUpdate()).rejects.toThrow("download aborted");

    // The single-flight guard cleared even on the failure path, so the next
    // attempt starts a fresh download instead of joining a dead promise.
    const retry = deferredDownload();
    vi.mocked(check).mockResolvedValue(makePendingUpdate(retry.fn));
    await checkForAppUpdate();
    const next = installPendingAppUpdate();
    retry.resolve();
    await next;
    expect(retry.fn).toHaveBeenCalledTimes(1);
  });

  // Review follow-up: a failed download/install (or relaunch) must drop the
  // pending handle — retrying the stale object could target an update that is
  // already installed or superseded.
  it("clears the pending update after a failed install", async () => {
    const failing = vi.fn(async () => {
      throw new Error("download aborted");
    }) as unknown as DownloadAndInstall;
    vi.mocked(check).mockResolvedValue(makePendingUpdate(failing));
    await checkForAppUpdate();

    await expect(installPendingAppUpdate()).rejects.toThrow("download aborted");

    // The stale handle is gone; the retry re-checks. With no update available
    // it must still refuse instead of installing the dead object.
    vi.mocked(check).mockResolvedValueOnce(null);
    await expect(installPendingAppUpdate()).rejects.toThrow("No pending update");
    expect(failing).toHaveBeenCalledTimes(1);
  });

  // P2-35: the update dialog keeps the failure state and lets the user retry.
  // A retry after a failed install must re-check and install the fresh update
  // instead of failing forever with "No pending update".
  it("re-checks and installs on a retry after a failed install", async () => {
    const failing = vi.fn(async () => {
      throw new Error("download aborted");
    }) as unknown as DownloadAndInstall;
    vi.mocked(check).mockResolvedValueOnce(makePendingUpdate(failing));
    await checkForAppUpdate();

    await expect(installPendingAppUpdate()).rejects.toThrow("download aborted");

    const retry = deferredDownload();
    vi.mocked(check).mockResolvedValueOnce(makePendingUpdate(retry.fn));
    const install = installPendingAppUpdate();
    // The retry re-checks first, so the download starts after a microtask
    // chain; wait for it before resolving the deferred download.
    await vi.waitFor(() => expect(retry.fn).toHaveBeenCalledTimes(1));
    retry.resolve();
    await install;

    expect(retry.fn).toHaveBeenCalledTimes(1);
    expect(check).toHaveBeenCalledTimes(2);
  });

  it("clears the pending update when the relaunch fails", async () => {
    const download = deferredDownload();
    vi.mocked(check).mockResolvedValue(makePendingUpdate(download.fn));
    await checkForAppUpdate();

    vi.mocked(relaunch).mockRejectedValueOnce(new Error("relaunch denied"));
    const install = installPendingAppUpdate();
    download.resolve();
    await expect(install).rejects.toThrow("relaunch denied");

    // The handle is gone; a retry re-checks. With nothing available it refuses.
    vi.mocked(check).mockResolvedValueOnce(null);
    await expect(installPendingAppUpdate()).rejects.toThrow("No pending update");
  });

  // The updater's reqwest client ignores the Windows/macOS system proxy, so the
  // detected proxy has to travel through the plugin's check options (the same
  // update handle then downloads through it). Without this the download goes
  // direct to GitHub while the browser uses the fast proxied route.
  it("routes the update check through the detected system proxy", async () => {
    vi.mocked(getUpdateProxy).mockResolvedValueOnce("http://127.0.0.1:7897");
    vi.mocked(check).mockResolvedValueOnce(null);

    await checkForAppUpdate();

    expect(check).toHaveBeenCalledWith({
      timeout: 30_000,
      proxy: "http://127.0.0.1:7897",
    });
  });

  it("checks directly when no system proxy is detected", async () => {
    vi.mocked(getUpdateProxy).mockResolvedValueOnce(null);
    vi.mocked(check).mockResolvedValueOnce(null);

    await checkForAppUpdate();

    expect(check).toHaveBeenCalledWith({ timeout: 30_000 });
  });

  // A stale proxy setting (VPN client quit without restoring the system proxy,
  // proxy now demands credentials) must not disable update checks entirely.
  it("falls back to a direct check when the proxied check fails", async () => {
    vi.mocked(getUpdateProxy).mockResolvedValueOnce("http://127.0.0.1:7897");
    vi.mocked(check)
      .mockRejectedValueOnce(new Error("proxy unreachable"))
      .mockResolvedValueOnce(null);

    await expect(checkForAppUpdate()).resolves.toBeNull();

    expect(check).toHaveBeenNthCalledWith(1, {
      timeout: 30_000,
      proxy: "http://127.0.0.1:7897",
    });
    expect(check).toHaveBeenNthCalledWith(2, { timeout: 30_000 });
  });

  // A download emits one event per network chunk. Forwarding every one to the
  // store re-renders the dialog hundreds of times per second; coalescing keeps
  // the byte count exact while bounding UI work.
  it("coalesces per-chunk download progress before it reaches the store", async () => {
    const progress = vi.fn();
    let emit: ((event: unknown) => void) | undefined;
    let finish!: () => void;
    const download = vi.fn((onEvent?: (event: unknown) => void) => {
      emit = onEvent;
      return new Promise<void>((resolve) => {
        finish = resolve;
      });
    });
    vi.mocked(check).mockResolvedValueOnce(makePendingUpdate(download as never));
    await checkForAppUpdate();

    const now = vi.spyOn(Date, "now").mockReturnValue(1_000);
    try {
      const install = installPendingAppUpdate(progress);
      await vi.waitFor(() => expect(emit).toBeTypeOf("function"));

      emit?.({ event: "Started", data: { contentLength: 1_000_000 } });
      for (let index = 0; index < 50; index += 1) {
        emit?.({ event: "Progress", data: { chunkLength: 10_000 } });
      }
      // Started is force-reported; the 50 chunks inside the 200 ms window are
      // collapsed into it.
      expect(progress).toHaveBeenCalledTimes(1);
      expect(progress).toHaveBeenLastCalledWith({
        downloaded: 0,
        contentLength: 1_000_000,
      });

      now.mockReturnValue(1_300);
      emit?.({ event: "Progress", data: { chunkLength: 10_000 } });
      expect(progress).toHaveBeenCalledTimes(2);
      expect(progress).toHaveBeenLastCalledWith({
        downloaded: 510_000,
        contentLength: 1_000_000,
      });

      emit?.({ event: "Finished" });
      expect(progress).toHaveBeenCalledTimes(3);

      finish();
      await install;
    } finally {
      now.mockRestore();
    }
  });
});
