import { fireEvent, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useMenuActions } from "./use-menu-actions";

// The hook registers a Tauri menu-event listener on mount; capture the handler
// so tests can drive it without a real backend.
const menuEventHandler: { current?: (payload: { menuId: string }) => void } = {};
vi.mock("@/services/events", () => ({
  onMenuEvent: (handler: (payload: { menuId: string }) => void) => {
    menuEventHandler.current = handler;
    return Promise.resolve(() => undefined);
  },
}));

vi.mock("@/services/commands", () => ({
  showLogFile: vi.fn(),
}));

vi.mock("@/features/updater/update-status", () => ({
  checkForUpdateAndStore: vi.fn(),
}));

vi.mock("@/services/logger/dev-logger", () => ({
  logDevDebug: vi.fn(),
  logDevInfo: vi.fn(),
  logDevWarn: vi.fn(),
  logDevError: vi.fn(),
}));

vi.mock("@/i18n", () => ({
  useI18n: () => ({ t: (key: string) => key, tList: (key: string) => [key], locale: "en-US" }),
}));

const onRequestClearAllSessions = vi.fn();
const navigate = vi.fn();

function setup() {
  const onSnackbarMessage = vi.fn();
  const { result } = renderHook(() =>
    useMenuActions({
      navigate,
      proxyStatus: undefined,
      handleStartProxy: vi.fn(),
      handleStopProxy: vi.fn(),
      handleSystemProxyToggle: vi.fn(),
      handleAdbSetProxy: vi.fn(),
      handleAdbClearProxy: vi.fn(),
      runWindowCommand: vi.fn(),
      onSnackbarMessage,
      onRequestClearAllSessions,
    }),
  );
  return { handleMenuCommand: result.current.handleMenuCommand, onSnackbarMessage };
}

beforeEach(() => {
  onRequestClearAllSessions.mockClear();
  navigate.mockClear();
});

describe("useMenuActions", () => {
  it("routes clear_all_sessions to the confirmation request instead of clearing directly", () => {
    const { handleMenuCommand } = setup();

    handleMenuCommand("clear_all_sessions");

    expect(onRequestClearAllSessions).toHaveBeenCalledTimes(1);
  });

  it("routes clear_sessions to the same confirmation request", () => {
    const { handleMenuCommand } = setup();

    handleMenuCommand("clear_sessions");

    expect(onRequestClearAllSessions).toHaveBeenCalledTimes(1);
  });

  it("still routes navigation commands to navigate", () => {
    const { handleMenuCommand } = setup();

    handleMenuCommand("goto_settings");

    expect(navigate).toHaveBeenCalledWith("/settings");
  });

  it("keeps user guides reachable from the Help menu", () => {
    const { handleMenuCommand } = setup();

    handleMenuCommand("documentation");

    expect(navigate).toHaveBeenCalledWith("/docs");
  });

  it("keeps Ctrl/Cmd+9 out of the primary navigation shortcuts", () => {
    setup();

    fireEvent.keyDown(window, { ctrlKey: true, key: "9" });

    expect(navigate).not.toHaveBeenCalled();
  });
});

describe("useMenuActions clipboard edit commands", () => {
  let textarea: HTMLTextAreaElement;
  let writeText: ReturnType<typeof vi.fn>;
  let readText: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    textarea = document.createElement("textarea");
    textarea.value = "hello world";
    document.body.appendChild(textarea);
    textarea.focus();
    textarea.setSelectionRange(0, 5);
    writeText = vi.fn().mockResolvedValue(undefined);
    readText = vi.fn().mockResolvedValue("pasted ");
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText, readText },
    });
  });

  afterEach(() => {
    textarea.remove();
    // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
    delete navigator.clipboard;
  });

  it("copies the focused selection and reports success only after the write resolves", async () => {
    const { handleMenuCommand, onSnackbarMessage } = setup();

    handleMenuCommand("edit_copy");

    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("hello");
    });
    expect(onSnackbarMessage).toHaveBeenCalledWith("contextMenu.copiedToClipboard");
    expect(onSnackbarMessage).not.toHaveBeenCalledWith("contextMenu.copyFailed");
  });

  it("reports a copy failure when the Clipboard API is missing", async () => {
    // @ts-expect-error -- jsdom has no clipboard; exercise the unavailable path.
    delete navigator.clipboard;
    const { handleMenuCommand, onSnackbarMessage } = setup();

    handleMenuCommand("edit_copy");

    await waitFor(() => {
      expect(onSnackbarMessage).toHaveBeenCalledWith("contextMenu.copyFailed");
    });
    expect(onSnackbarMessage).not.toHaveBeenCalledWith("contextMenu.copiedToClipboard");
  });

  it("reports a copy failure when the clipboard write rejects", async () => {
    writeText.mockRejectedValueOnce(new Error("document not focused"));
    const { handleMenuCommand, onSnackbarMessage } = setup();

    handleMenuCommand("edit_copy");

    await waitFor(() => {
      expect(onSnackbarMessage).toHaveBeenCalledWith("contextMenu.copyFailed");
    });
    expect(onSnackbarMessage).not.toHaveBeenCalledWith("contextMenu.copiedToClipboard");
  });

  it("cuts the selection only after the clipboard write resolves", async () => {
    const { handleMenuCommand, onSnackbarMessage } = setup();

    handleMenuCommand("edit_cut");

    await waitFor(() => {
      expect(textarea.value).toBe(" world");
    });
    expect(writeText).toHaveBeenCalledWith("hello");
    expect(onSnackbarMessage).toHaveBeenCalledWith("contextMenu.copiedToClipboard");
  });

  it("keeps the selection when the cut copy fails", async () => {
    writeText.mockRejectedValueOnce(new Error("permission denied"));
    const { handleMenuCommand, onSnackbarMessage } = setup();

    handleMenuCommand("edit_cut");

    await waitFor(() => {
      expect(onSnackbarMessage).toHaveBeenCalledWith("contextMenu.copyFailed");
    });
    expect(textarea.value).toBe("hello world");
    expect(onSnackbarMessage).not.toHaveBeenCalledWith("contextMenu.copiedToClipboard");
  });

  it("pastes clipboard text into the focused selection", async () => {
    textarea.setSelectionRange(0, 0);
    const { handleMenuCommand, onSnackbarMessage } = setup();

    handleMenuCommand("edit_paste");

    await waitFor(() => {
      expect(textarea.value).toBe("pasted hello world");
    });
    expect(readText).toHaveBeenCalledTimes(1);
    expect(onSnackbarMessage).not.toHaveBeenCalled();
  });

  it("keeps paste a no-op when the Clipboard API is unavailable", async () => {
    // @ts-expect-error -- jsdom has no clipboard; exercise the unavailable path.
    delete navigator.clipboard;
    const { handleMenuCommand, onSnackbarMessage } = setup();

    handleMenuCommand("edit_paste");

    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(textarea.value).toBe("hello world");
    expect(onSnackbarMessage).not.toHaveBeenCalled();
  });

  it("surfaces a rejected clipboard read through the existing error path", async () => {
    readText.mockRejectedValueOnce(new Error("clipboard permission denied"));
    const { handleMenuCommand, onSnackbarMessage } = setup();

    handleMenuCommand("edit_paste");

    await waitFor(() => {
      expect(onSnackbarMessage).toHaveBeenCalledWith("clipboard permission denied");
    });
    expect(textarea.value).toBe("hello world");
  });
});
