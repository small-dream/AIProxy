import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { logDevWarnMock } = vi.hoisted(() => ({ logDevWarnMock: vi.fn() }));

vi.mock("@/services/logger/dev-logger", () => ({ logDevWarn: logDevWarnMock }));

import { useNotificationStore } from "@/services/notification.store";

import { copyText, copyTextToClipboard, readTextFromClipboard } from "./clipboard";

function stubClipboard(value: unknown) {
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value,
  });
}

function removeClipboard() {
  // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
  delete navigator.clipboard;
}

const MESSAGES = { successMessage: "Copied to clipboard", failureMessage: "Copy failed" };

beforeEach(() => {
  logDevWarnMock.mockReset();
  useNotificationStore.setState({ queue: [] });
  removeClipboard();
});

afterEach(() => {
  removeClipboard();
});

describe("copyTextToClipboard", () => {
  it("writes through navigator.clipboard and reports success", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard({ writeText });

    const result = await copyTextToClipboard("hello");

    expect(result).toEqual({ ok: true });
    expect(writeText).toHaveBeenCalledWith("hello");
    expect(logDevWarnMock).not.toHaveBeenCalled();
  });

  it("reports an unavailable Clipboard API instead of succeeding silently", async () => {
    const result = await copyTextToClipboard("hello");

    expect(result).toEqual({ ok: false, reason: "unavailable" });
    expect(logDevWarnMock).toHaveBeenCalledWith("ui.clipboard", "write_text_unavailable", {
      textLength: 5,
    });
  });

  it("treats a clipboard object without writeText as unavailable", async () => {
    stubClipboard({});

    const result = await copyTextToClipboard("hello");

    expect(result).toEqual({ ok: false, reason: "unavailable" });
    expect(logDevWarnMock).toHaveBeenCalledWith("ui.clipboard", "write_text_unavailable", {
      textLength: 5,
    });
  });

  it("logs and returns the rejection when writeText fails", async () => {
    const error = new Error("document not focused");
    stubClipboard({ writeText: vi.fn().mockRejectedValue(error) });

    const result = await copyTextToClipboard("hello");

    expect(result).toEqual({ ok: false, reason: "rejected", error });
    expect(logDevWarnMock).toHaveBeenCalledWith("ui.clipboard", "write_text_failed", {
      error: "document not focused",
      textLength: 5,
    });
  });

  it("does not touch the clipboard for empty text", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard({ writeText });

    const result = await copyTextToClipboard("");

    expect(result).toEqual({ ok: false, reason: "empty" });
    expect(writeText).not.toHaveBeenCalled();
    expect(logDevWarnMock).not.toHaveBeenCalled();
  });
});

describe("copyText", () => {
  it("pushes a success notification only after the write resolves", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard({ writeText });

    const copied = await copyText("hello", MESSAGES);

    expect(copied).toBe(true);
    expect(useNotificationStore.getState().queue).toEqual([
      { id: expect.any(String), message: "Copied to clipboard", severity: "success" },
    ]);
  });

  it("shows the failure message and never a success message when the API is missing", async () => {
    const copied = await copyText("hello", MESSAGES);

    expect(copied).toBe(false);
    expect(useNotificationStore.getState().queue).toEqual([
      { id: expect.any(String), message: "Copy failed", severity: "error" },
    ]);
  });

  it("shows the failure message and never a success message when writeText rejects", async () => {
    stubClipboard({ writeText: vi.fn().mockRejectedValue(new Error("permission denied")) });

    const copied = await copyText("hello", MESSAGES);

    expect(copied).toBe(false);
    expect(useNotificationStore.getState().queue).toEqual([
      { id: expect.any(String), message: "Copy failed", severity: "error" },
    ]);
  });

  it("uses a caller-provided notify callback instead of the global queue", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard({ writeText });
    const notify = vi.fn();

    await expect(copyText("hello", { ...MESSAGES, notify })).resolves.toBe(true);
    expect(notify).toHaveBeenCalledWith("Copied to clipboard", "success");
    expect(useNotificationStore.getState().queue).toEqual([]);

    writeText.mockRejectedValueOnce(new Error("denied"));
    await expect(copyText("hello", { ...MESSAGES, notify })).resolves.toBe(false);
    expect(notify).toHaveBeenLastCalledWith("Copy failed", "error");
    expect(useNotificationStore.getState().queue).toEqual([]);
  });

  it("does not notify for empty text", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard({ writeText });
    const notify = vi.fn();

    await expect(copyText("", { ...MESSAGES, notify })).resolves.toBe(false);

    expect(notify).not.toHaveBeenCalled();
    expect(useNotificationStore.getState().queue).toEqual([]);
  });
});

describe("readTextFromClipboard", () => {
  it("returns clipboard text and keeps the read result", async () => {
    const readText = vi.fn().mockResolvedValue("pasted text");
    stubClipboard({ readText });

    await expect(readTextFromClipboard()).resolves.toEqual({ ok: true, text: "pasted text" });
    expect(readText).toHaveBeenCalledTimes(1);
    expect(logDevWarnMock).not.toHaveBeenCalled();
  });

  it("distinguishes a missing Clipboard API from an empty clipboard", async () => {
    await expect(readTextFromClipboard()).resolves.toEqual({
      ok: false,
      reason: "unavailable",
    });
    expect(logDevWarnMock).toHaveBeenCalledWith("ui.clipboard", "read_text_unavailable", {});
  });

  it("treats a clipboard object without readText as unavailable", async () => {
    stubClipboard({});

    await expect(readTextFromClipboard()).resolves.toEqual({
      ok: false,
      reason: "unavailable",
    });
    expect(logDevWarnMock).toHaveBeenCalledWith("ui.clipboard", "read_text_unavailable", {});
  });

  it("logs and returns the rejection when readText fails", async () => {
    const error = new Error("clipboard permission denied");
    stubClipboard({ readText: vi.fn().mockRejectedValue(error) });

    await expect(readTextFromClipboard()).resolves.toEqual({
      ok: false,
      reason: "rejected",
      error,
    });
    expect(logDevWarnMock).toHaveBeenCalledWith("ui.clipboard", "read_text_failed", {
      error: "clipboard permission denied",
    });
  });
});
