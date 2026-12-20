import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MemoryRouter } from "react-router-dom";

import { AppProviders } from "@/app/providers/AppProviders";
import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { useComposeEditorStore } from "@/features/compose/compose-editor.store";

import { ComposePage } from "./index";

const sendComposedRequestMock = vi.hoisted(() => vi.fn());

vi.mock("@/services/commands/compose", () => ({
  sendComposedRequest: sendComposedRequestMock,
}));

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
  sendComposedRequestMock.mockReset();
});

afterEach(() => {
  removeClipboard();
  useComposeEditorStore.getState().reset();
});

describe("ComposePage copy cURL", () => {
  it("switches between the HTTP editor and the gRPC workbench", async () => {
    renderCompose();
    expect(screen.getByPlaceholderText("https://example.com/api/resource")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "gRPC" }));
    expect(await screen.findByText("gRPC request")).toBeInTheDocument();
    expect(
      screen.queryByPlaceholderText("https://example.com/api/resource"),
    ).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "HTTP" }));
    expect(
      await screen.findByPlaceholderText("https://example.com/api/resource"),
    ).toBeInTheDocument();
  });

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

describe("ComposePage base64-only request body", () => {
  const boundary = "----AIProxySyntheticBoundary7MA4YWxkTrZu0gW";
  const rawBody = Buffer.concat([
    Buffer.from(
      `--${boundary}\r\nContent-Disposition: form-data; name="file"; filename="blob.bin"\r\nContent-Type: application/octet-stream\r\n\r\n`,
    ),
    Buffer.from([0x00, 0xff, 0x80, 0xc3, 0x28, 0x0a, 0x0d, 0x7f]),
    Buffer.from(`\r\n--${boundary}--\r\n`),
  ]);
  const base64Body = rawBody.toString("base64");

  it("shows a read-only binary notice and sends the original bytes unchanged", async () => {
    sendComposedRequestMock.mockReturnValue(new Promise(() => undefined));
    renderCompose();

    act(() => {
      useComposeEditorStore.getState().loadFromSession({
        method: "POST",
        url: "https://api.example.com/upload",
        headers: [
          { name: "Content-Type", value: `multipart/form-data; boundary=${boundary}` },
          { name: "Content-Length", value: "1" },
          { name: "Content-Encoding", value: "gzip" },
          { name: "Content-MD5", value: "stale-md5" },
          { name: "Digest", value: "sha-256=stale" },
        ],
        bodyType: "raw",
        body: "",
        bodyReadOnly: true,
        bodyBase64: base64Body,
        bodySizeBytes: rawBody.length,
        bodyMimeType: `multipart/form-data; boundary=${boundary}`,
      });
    });

    expect(await screen.findByText("Non-text or binary")).toBeInTheDocument();
    expect(
      screen.getByText(
        "Body is captured but is not available as renderable text, so text diff is unavailable.",
      ),
    ).toBeInTheDocument();
    expect(
      screen.queryByPlaceholderText("Request body (JSON, plain text, etc.)"),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "raw" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Copy cURL" })).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    await waitFor(() => expect(sendComposedRequestMock).toHaveBeenCalledTimes(1));
    const input = sendComposedRequestMock.mock.calls[0]![0] as {
      body?: string;
      bodyBase64?: string;
      headers: { name: string; value: string }[];
      method: string;
      url: string;
      workspaceId: string;
    };
    expect(input).toMatchObject({
      workspaceId: "default",
      method: "POST",
      url: "https://api.example.com/upload",
      headers: [{ name: "Content-Type", value: `multipart/form-data; boundary=${boundary}` }],
    });
    expect(input.body).toBeUndefined();
    expect(input.bodyBase64).toBe(base64Body);
    expect(Buffer.from(input.bodyBase64!, "base64")).toEqual(rawBody);
    expect(input.headers).toEqual([
      { name: "Content-Type", value: `multipart/form-data; boundary=${boundary}` },
    ]);
  });

  it("preserves user-set Content-Encoding and checksum headers for hand-composed requests", async () => {
    sendComposedRequestMock.mockReturnValue(new Promise(() => undefined));
    renderCompose();
    const headers = [
      { name: "Content-Type", value: "application/octet-stream" },
      { name: "Content-Encoding", value: "gzip" },
      { name: "Content-MD5", value: "user-md5" },
      { name: "Digest", value: "sha-256=user-digest" },
    ];

    act(() => {
      useComposeEditorStore.getState().loadFromSession({
        method: "POST",
        url: "https://api.example.com/encoded",
        headers,
        bodyType: "raw",
        rawLanguage: "text",
        body: "user-supplied-body",
      });
    });

    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    await waitFor(() => expect(sendComposedRequestMock).toHaveBeenCalledTimes(1));
    const input = sendComposedRequestMock.mock.calls[0]![0] as {
      body?: string;
      bodyBase64?: string;
      headers: { name: string; value: string }[];
    };
    expect(input.body).toBe("user-supplied-body");
    expect(input.bodyBase64).toBeUndefined();
    expect(input.headers).toEqual(headers);
  });
});
