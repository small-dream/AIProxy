import { logDevWarn } from "@/services/logger/dev-logger";
import { useNotificationStore } from "@/services/notification.store";

export type CopyTextFailureReason = "empty" | "unavailable" | "rejected";

export type CopyTextResult =
  | { ok: true }
  | { ok: false; reason: CopyTextFailureReason; error?: unknown };

export type ReadClipboardTextResult =
  | { ok: true; text: string }
  | { ok: false; reason: "unavailable" | "rejected"; error?: unknown };

export type CopyFeedbackSeverity = "success" | "error";

export type CopyTextNotify = (message: string, severity: CopyFeedbackSeverity) => void;

export type CopyTextOptions = {
  successMessage: string;
  failureMessage: string;
  /**
   * Override the default app-level notification (used by panes that already
   * own a local Snackbar). The helper only reports success after `writeText`
   * actually resolves.
   */
  notify?: CopyTextNotify | undefined;
};

function describeError(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/**
 * O-8: single clipboard write that never throws and distinguishes a missing
 * Clipboard API from a rejected write. The previous `navigator.clipboard?.writeText`
 * calls treated a missing API as success and left rejections unhandled.
 */
export async function copyTextToClipboard(text: string): Promise<CopyTextResult> {
  if (!text) {
    return { ok: false, reason: "empty" };
  }

  const clipboard = typeof navigator === "undefined" ? undefined : navigator.clipboard;
  if (!clipboard || typeof clipboard.writeText !== "function") {
    logDevWarn("ui.clipboard", "write_text_unavailable", { textLength: text.length });
    return { ok: false, reason: "unavailable" };
  }

  try {
    await clipboard.writeText(text);
    return { ok: true };
  } catch (error) {
    logDevWarn("ui.clipboard", "write_text_failed", {
      error: describeError(error),
      textLength: text.length,
    });
    return { ok: false, reason: "rejected", error };
  }
}

/**
 * Read clipboard text without throwing. Missing APIs and permission/focus
 * rejections are logged separately so callers can preserve their own fallback
 * semantics (e.g. native edit-menu paste stays a no-op when unavailable).
 */
export async function readTextFromClipboard(): Promise<ReadClipboardTextResult> {
  const clipboard = typeof navigator === "undefined" ? undefined : navigator.clipboard;
  if (!clipboard || typeof clipboard.readText !== "function") {
    logDevWarn("ui.clipboard", "read_text_unavailable", {});
    return { ok: false, reason: "unavailable" };
  }

  try {
    return { ok: true, text: await clipboard.readText() };
  } catch (error) {
    logDevWarn("ui.clipboard", "read_text_failed", { error: describeError(error) });
    return { ok: false, reason: "rejected", error };
  }
}

/**
 * Copy text and surface exactly one user-facing outcome: success only when the
 * write resolved, failure when the Clipboard API is missing or rejects.
 */
export async function copyText(text: string, options: CopyTextOptions): Promise<boolean> {
  const result = await copyTextToClipboard(text);
  if (!result.ok && result.reason === "empty") {
    return false;
  }

  const notify: CopyTextNotify =
    options.notify ??
    ((message, severity) => {
      useNotificationStore.getState().push(message, severity);
    });

  if (result.ok) {
    notify(options.successMessage, "success");
    return true;
  }

  notify(options.failureMessage, "error");
  return false;
}
