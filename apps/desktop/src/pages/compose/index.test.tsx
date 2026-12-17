import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryRouter } from "react-router-dom";

import { AppProviders } from "@/app/providers/AppProviders";
import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { useComposeEditorStore } from "@/features/compose/compose-editor.store";

import { ComposePage } from "./index";

vi.mock("@/services/logger/dev-logger", () => ({
  logDevDebug: vi.fn(),
  logDevInfo: vi.fn(),
  logDevWarn: vi.fn(),
  logDevError: vi.fn(),
}));

function removeClipboard() {
  // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
  delete navigator.clipboard;
}

function renderCompose() {
  useAppPreferencesStore.getState().setLanguagePreference("en");
  useComposeEditorStore.getState().reset();
  useComposeEditorStore.getState().setUrl("https://api.example.com/users");
  return render(
    <AppProviders>
      <MemoryRouter>
        <ComposePage />
      </MemoryRouter>
    </AppProviders>,
  );
}

beforeEach(() => {
  removeClipboard();
});

afterEach(() => {
  removeClipboard();
  useComposeEditorStore.getState().reset();
});

describe("ComposePage copy cURL", () => {
  it("reports success only after the clipboard write resolves", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    renderCompose();

    fireEvent.click(screen.getByRole("button", { name: "Copy cURL" }));

    await waitFor(() => {
      expect(writeText).toHaveBeenCalledTimes(1);
    });
    expect(writeText.mock.calls[0]?.[0]).toContain("https://api.example.com/users");
    expect(await screen.findByText("Copied cURL")).toBeInTheDocument();
    expect(screen.queryByText("Copy failed")).not.toBeInTheDocument();
  });

  it("reports a copy failure instead of success when the Clipboard API is missing", async () => {
    renderCompose();

    fireEvent.click(screen.getByRole("button", { name: "Copy cURL" }));

    expect(await screen.findByText("Copy failed")).toBeInTheDocument();
    expect(screen.queryByText("Copied cURL")).not.toBeInTheDocument();
  });

  it("reports a copy failure when the clipboard write rejects", async () => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn().mockRejectedValue(new Error("document not focused")) },
    });
    renderCompose();

    fireEvent.click(screen.getByRole("button", { name: "Copy cURL" }));

    expect(await screen.findByText("Copy failed")).toBeInTheDocument();
    expect(screen.queryByText("Copied cURL")).not.toBeInTheDocument();
  });
});
