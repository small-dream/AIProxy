import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";
import { useNotificationStore } from "@/services/notification.store";

import { NetworkInfoPanel } from "./NetworkInfoPanel";

vi.mock("@/services/logger/dev-logger", () => ({
  logDevDebug: vi.fn(),
  logDevInfo: vi.fn(),
  logDevWarn: vi.fn(),
  logDevError: vi.fn(),
}));

const PROXY_ADDRESS = "192.168.1.10:8899";

function renderPanel(proxyAddress: string | null = PROXY_ADDRESS) {
  useAppPreferencesStore.getState().setLanguagePreference("en");
  return render(
    <I18nProvider>
      <NetworkInfoPanel
        localIp="192.168.1.10"
        ips={["192.168.1.10"]}
        ipsLoading={false}
        proxyPort={8899}
        proxyAddress={proxyAddress}
      />
    </I18nProvider>,
  );
}

function removeClipboard() {
  // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
  delete navigator.clipboard;
}

beforeEach(() => {
  removeClipboard();
  useNotificationStore.setState({ queue: [] });
});

afterEach(() => {
  removeClipboard();
  useNotificationStore.setState({ queue: [] });
});

describe("NetworkInfoPanel proxy address copy", () => {
  it("reports success only after the clipboard write resolves", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    renderPanel();

    fireEvent.click(screen.getByRole("button", { name: "Copy Proxy Address" }));

    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith(PROXY_ADDRESS);
    });
    await waitFor(() => {
      expect(useNotificationStore.getState().queue).toEqual([
        { id: expect.any(String), message: "Copied to clipboard", severity: "success" },
      ]);
    });
  });

  it("reports a copy failure instead of success when the Clipboard API is missing", async () => {
    renderPanel();

    fireEvent.click(screen.getByRole("button", { name: "Copy Proxy Address" }));

    await waitFor(() => {
      expect(useNotificationStore.getState().queue).toEqual([
        { id: expect.any(String), message: "Copy failed", severity: "error" },
      ]);
    });
    expect(useNotificationStore.getState().queue).not.toContainEqual(
      expect.objectContaining({ message: "Copied to clipboard" }),
    );
  });

  it("reports a copy failure when the clipboard write rejects", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn().mockRejectedValue(new Error("permission denied")) },
    });
    renderPanel();

    fireEvent.click(screen.getByRole("button", { name: "Copy Proxy Address" }));

    await waitFor(() => {
      expect(useNotificationStore.getState().queue).toEqual([
        { id: expect.any(String), message: "Copy failed", severity: "error" },
      ]);
    });
  });

  it("does not render the copy action without a proxy address", () => {
    renderPanel(null);

    expect(screen.queryByRole("button", { name: "Copy Proxy Address" })).not.toBeInTheDocument();
  });
});
