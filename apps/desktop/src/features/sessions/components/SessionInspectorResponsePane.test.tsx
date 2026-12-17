import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";

import { SessionInspectorResponsePane } from "./SessionInspectorResponsePane";
import type { ResponseInspectorTab } from "./session-inspector.helpers";

type PaneOptions = {
  detail?: SessionDetail | undefined;
  onResponseTabChange: (tab: ResponseInspectorTab) => void;
  responseTab: ResponseInspectorTab;
  session: SessionSummary;
};

function createSession(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    durationMs: 12,
    finishedAt: "2026-11-01T00:00:01.000Z",
    host: "api.example.com",
    id: "session-image",
    method: "GET",
    path: "/image.png",
    protocol: "HTTP/1.1",
    responseMimeType: "image/png",
    sizeBytes: 128,
    startedAt: "2026-11-01T00:00:00.000Z",
    statusCode: 200,
    url: "https://api.example.com/image.png",
    ...overrides,
  };
}

function paneQueryClient() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

function paneElement(queryClient: QueryClient, options: PaneOptions) {
  return (
    <QueryClientProvider client={queryClient}>
      <I18nProvider>
        <SessionInspectorResponsePane
          detail={options.detail}
          isResponseBodyBase64Loading={false}
          isResponseBodyLoading={false}
          isResponseRawLoading={false}
          onResponseTabChange={options.onResponseTabChange}
          responseJsonDisplayText={undefined}
          responseJsonResult={{ status: "idle" }}
          responseMeta={undefined}
          responseTab={options.responseTab}
          session={options.session}
        />
      </I18nProvider>
    </QueryClientProvider>
  );
}

// P2-9: a media response opens on the preview tab, but only once per session.
// The old effect re-ran whenever `responseTab` changed, so clicking "Overview"
// was immediately undone and that tab could never be reached.
describe("SessionInspectorResponsePane media auto-preview", () => {
  it("opens a media response on preview, then leaves the chosen tab alone", () => {
    const queryClient = paneQueryClient();
    const onResponseTabChange = vi.fn();
    const session = createSession();

    const view = render(
      paneElement(queryClient, { onResponseTabChange, responseTab: "overview", session }),
    );

    // Initial mount with the default "overview" tab → auto-open preview.
    expect(onResponseTabChange).toHaveBeenCalledTimes(1);
    expect(onResponseTabChange).toHaveBeenCalledWith("preview");

    // The parent applied "preview".
    view.rerender(
      paneElement(queryClient, { onResponseTabChange, responseTab: "preview", session }),
    );
    expect(onResponseTabChange).toHaveBeenCalledTimes(1);

    // User explicitly selects "Overview" → the pane must not bounce back.
    view.rerender(
      paneElement(queryClient, { onResponseTabChange, responseTab: "overview", session }),
    );
    expect(onResponseTabChange).toHaveBeenCalledTimes(1);

    // A different session opens on preview again.
    view.rerender(
      paneElement(queryClient, {
        onResponseTabChange,
        responseTab: "overview",
        session: createSession({ id: "session-image-2", path: "/other.png" }),
      }),
    );
    expect(onResponseTabChange).toHaveBeenCalledTimes(2);
    expect(onResponseTabChange).toHaveBeenLastCalledWith("preview");
  });
});

function createTextDetail(session: SessionSummary): SessionDetail {
  return {
    id: session.id,
    summary: session,
    cookies: [],
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    responseBody: {
      inlineText: "plain-text-response",
      mimeType: "text/plain",
      sizeBytes: 19,
    },
  };
}

describe("SessionInspectorResponsePane copy feedback", () => {
  function removeClipboard() {
    // @ts-expect-error -- jsdom has no clipboard; undo the test stub.
    delete navigator.clipboard;
  }

  function stubClipboard(value: unknown) {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value,
    });
  }

  function renderCopyPane() {
    useAppPreferencesStore.getState().setLanguagePreference("en");
    const session = createSession({ responseMimeType: "text/plain" });
    return render(
      paneElement(paneQueryClient(), {
        detail: createTextDetail(session),
        onResponseTabChange: vi.fn(),
        responseTab: "text",
        session,
      }),
    );
  }

  afterEach(() => {
    removeClipboard();
  });

  it("reports success only after the clipboard write resolves", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    stubClipboard({ writeText });
    renderCopyPane();

    fireEvent.click(screen.getByRole("button", { name: "Copy content" }));

    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("plain-text-response");
    });
    expect(await screen.findByText("Copied to clipboard")).toBeInTheDocument();
    expect(screen.queryByText("Copy failed")).not.toBeInTheDocument();
  });

  it("reports a failure when the clipboard write rejects", async () => {
    stubClipboard({ writeText: vi.fn().mockRejectedValue(new Error("document not focused")) });
    renderCopyPane();

    fireEvent.click(screen.getByRole("button", { name: "Copy content" }));

    expect(await screen.findByText("Copy failed")).toBeInTheDocument();
    expect(screen.queryByText("Copied to clipboard")).not.toBeInTheDocument();
  });

  it("reports a failure instead of success when the Clipboard API is missing", async () => {
    removeClipboard();
    renderCopyPane();

    fireEvent.click(screen.getByRole("button", { name: "Copy content" }));

    expect(await screen.findByText("Copy failed")).toBeInTheDocument();
    expect(screen.queryByText("Copied to clipboard")).not.toBeInTheDocument();
  });
});
