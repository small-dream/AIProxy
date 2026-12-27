import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { AppProviders } from "@/app/providers/AppProviders";

import { SessionExportDialog } from "./SessionExportDialog";

const commandMocks = vi.hoisted(() => ({
  getSessionDetail: vi.fn(),
  getSessionDetailContent: vi.fn(),
  isCapturedSessionNotFoundError: vi.fn(
    (error: unknown) => (error as { code?: string } | null)?.code === "SESSION_NOT_FOUND",
  ),
}));

vi.mock("@/services/commands/sessions", () => commandMocks);

const downloadMocks = vi.hoisted(() => ({
  downloadTextFile: vi.fn(),
}));

vi.mock("@/lib/download", () => downloadMocks);

beforeEach(() => {
  commandMocks.getSessionDetail.mockReset();
  commandMocks.getSessionDetailContent.mockReset();
  downloadMocks.downloadTextFile.mockReset().mockResolvedValue(undefined);
});

function createSessionSummary(overrides: Partial<SessionSummary> = {}): SessionSummary {
  return {
    durationMs: 82,
    finishedAt: "2026-04-21T10:00:03.000Z",
    host: "api.example.com",
    id: "session-1",
    method: "GET",
    path: "/v1/some/really/long/path?with=long&query=string",
    protocol: "https",
    responseMimeType: "application/json",
    sizeBytes: 1024,
    startedAt: "2026-04-21T10:00:00.000Z",
    statusCode: 200,
    url: "https://api.example.com/v1/some/really/long/path?with=long&query=string",
    ...overrides,
  };
}

function createSessionDetail(overrides: Partial<SessionDetail> = {}): SessionDetail {
  return {
    cookies: [],
    id: "session-1",
    queryParams: [],
    requestHeaders: [],
    responseHeaders: [],
    summary: createSessionSummary(),
    ...overrides,
  };
}

describe("SessionExportDialog", () => {
  it("keeps decoded Protobuf export off by default and warns only when enabled", () => {
    const selectedSession = createSessionSummary();
    render(
      <AppProviders>
        <SessionExportDialog
          allSessions={[selectedSession]}
          filteredSessions={[selectedSession]}
          onClose={vi.fn()}
          open
          selectedSession={selectedSession}
          selectedSessionDetail={createSessionDetail()}
        />
      </AppProviders>,
    );
    const toggle = screen.getByRole("switch", {
      name: "Include decoded Protobuf results",
    });
    expect(toggle).not.toBeChecked();
    expect(
      screen.queryByText(
        "Exported files will include decoded values and therefore sensitive data.",
      ),
    ).not.toBeInTheDocument();
    fireEvent.click(toggle);
    expect(toggle).toBeChecked();
    expect(
      screen.getByText("Exported files will include decoded values and therefore sensitive data."),
    ).toBeInTheDocument();
  });

  it("renders a compact selected-session preview and supports host scope", () => {
    const selectedSession = createSessionSummary();

    render(
      <AppProviders>
        <SessionExportDialog
          allSessions={[selectedSession]}
          filteredSessions={[selectedSession]}
          hostScope={{
            host: "api.example.com",
            sessions: [selectedSession],
          }}
          initialScope="host"
          onClose={vi.fn()}
          open
          selectedSession={selectedSession}
          selectedSessionDetail={createSessionDetail()}
        />
      </AppProviders>,
    );

    expect(screen.getByText("Selected Domain")).toBeInTheDocument();
    expect(screen.getByText("api.example.com")).toBeInTheDocument();
    expect(
      screen.getByText("/v1/some/really/long/path?with=long&query=string"),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByText("Selected Session"));

    expect(screen.getByText("GET")).toBeInTheDocument();
  });

  it("cancels pending detail loading without saving or closing a later export", async () => {
    const session = createSessionSummary();
    let resolve!: (value: SessionDetail) => void;
    const pending = new Promise<SessionDetail>((done) => {
      resolve = done;
    });
    commandMocks.getSessionDetail
      .mockReturnValueOnce(pending)
      .mockResolvedValue(createSessionDetail());
    const onClose = vi.fn();
    render(
      <AppProviders>
        <SessionExportDialog
          open
          allSessions={[session]}
          filteredSessions={[session]}
          selectedSession={session}
          selectedSessionDetail={undefined}
          onClose={onClose}
        />
      </AppProviders>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Export HAR" }));
    await waitFor(() => expect(commandMocks.getSessionDetail).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    resolve(createSessionDetail());
    fireEvent.click(screen.getByRole("button", { name: "Export HAR" }));

    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(2));
    expect(downloadMocks.downloadTextFile).toHaveBeenCalledOnce();
  });

  it("exports the host scope through the batched HAR pipeline without requesting raw/base64", async () => {
    const firstSession = createSessionSummary({
      id: "session-1",
      path: "/one",
      url: "https://api.example.com/one",
    });
    const secondSession = createSessionSummary({
      id: "session-2",
      path: "/two",
      url: "https://api.example.com/two",
    });
    commandMocks.getSessionDetail.mockImplementation(async (sessionId: string) =>
      createSessionDetail({
        id: sessionId,
        summary: createSessionSummary({ id: sessionId }),
        requestBody: {
          mimeType: "text/plain",
          sizeBytes: 3,
          textDeferred: true,
          base64Deferred: true,
        },
        responseBody: {
          mimeType: "text/plain",
          sizeBytes: 3,
          textDeferred: true,
          base64Deferred: true,
        },
      }),
    );
    commandMocks.getSessionDetailContent.mockImplementation(
      async (input: { sessionId: string }) => ({
        sessionId: input.sessionId,
        requestBody: { inlineText: "req", textDeferred: false },
        responseBody: { inlineText: "res", textDeferred: false },
      }),
    );
    const onClose = vi.fn();

    render(
      <AppProviders>
        <SessionExportDialog
          allSessions={[firstSession, secondSession]}
          filteredSessions={[firstSession, secondSession]}
          hostScope={{ host: "api.example.com", sessions: [firstSession, secondSession] }}
          initialScope="host"
          onClose={onClose}
          open
          selectedSession={firstSession}
          selectedSessionDetail={createSessionDetail()}
        />
      </AppProviders>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Export HAR" }));

    await waitFor(() => {
      expect(downloadMocks.downloadTextFile).toHaveBeenCalledTimes(1);
    });
    const [fileName, content, mimeType, options] = downloadMocks.downloadTextFile.mock.calls[0]!;
    expect(fileName).toMatch(/^aiproxy-sessions-\d+\.har$/);
    expect(mimeType).toBe("application/json");
    expect(options).toEqual({ revealInFolder: true });
    const archive = JSON.parse(content as string);
    expect(archive.log.entries).toHaveLength(2);
    expect(archive.log.entries[0].request.postData).toMatchObject({ text: "req" });
    expect(archive.log.entries[1].response.content).toMatchObject({ text: "res" });
    expect(commandMocks.getSessionDetailContent).toHaveBeenCalledTimes(2);
    for (const call of commandMocks.getSessionDetailContent.mock.calls) {
      const request = call[0] as Record<string, unknown>;
      expect(request).not.toHaveProperty("includeRawRequest");
      expect(request).not.toHaveProperty("includeRawResponse");
      expect(request).not.toHaveProperty("includeRequestBodyBase64");
      expect(request).not.toHaveProperty("includeResponseBodyBase64");
    }
    await waitFor(() => expect(onClose).toHaveBeenCalled());
  });

  it("refreshes an invalidated selected preview before exporting its response", async () => {
    const queryClient = new QueryClient();
    const preview = createSessionDetail();
    const key = ["session-detail", preview.id];
    queryClient.setQueryData(key, preview);
    await queryClient.invalidateQueries({ queryKey: key });
    commandMocks.getSessionDetail.mockResolvedValueOnce({
      ...preview,
      responseBody: { inlineText: "ready", mimeType: "text/plain", sizeBytes: 5 },
    });
    render(
      <AppProviders>
        <QueryClientProvider client={queryClient}>
          <SessionExportDialog
            allSessions={[preview.summary]}
            filteredSessions={[preview.summary]}
            initialScope="selected"
            onClose={vi.fn()}
            open
            selectedSession={preview.summary}
            selectedSessionDetail={preview}
          />
        </QueryClientProvider>
      </AppProviders>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Export HAR" }));

    await waitFor(() => expect(downloadMocks.downloadTextFile).toHaveBeenCalledOnce());
    const archive = JSON.parse(downloadMocks.downloadTextFile.mock.calls[0]?.[1] as string);
    expect(archive.log.entries[0].response.content.text).toBe("ready");
  });

  it("seeds the selected scope from the already-held detail (pending frame)", async () => {
    const pendingSession = createSessionSummary({
      id: "pending-repeat-1",
      statusCode: 0,
      url: "https://api.example.com/pending",
    });
    const pendingDetail = createSessionDetail({
      id: pendingSession.id,
      summary: pendingSession,
      rawRequest: "POST /pending HTTP/1.1\r\nHost: api.example.com\r\n\r\n",
      requestBody: { inlineText: "draft body", mimeType: "text/plain", sizeBytes: 10 },
    });
    commandMocks.getSessionDetail.mockRejectedValue({ code: "SESSION_NOT_FOUND" });

    render(
      <AppProviders>
        <SessionExportDialog
          allSessions={[pendingSession]}
          filteredSessions={[pendingSession]}
          initialScope="selected"
          onClose={vi.fn()}
          open
          selectedSession={pendingSession}
          selectedSessionDetail={pendingDetail}
        />
      </AppProviders>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Export HAR" }));

    await waitFor(() => {
      expect(downloadMocks.downloadTextFile).toHaveBeenCalledTimes(1);
    });
    expect(commandMocks.getSessionDetail).not.toHaveBeenCalled();
    expect(commandMocks.getSessionDetailContent).not.toHaveBeenCalled();
    const archive = JSON.parse(downloadMocks.downloadTextFile.mock.calls[0]?.[1] as string);
    expect(archive.log.entries).toHaveLength(1);
    expect(archive.log.entries[0].request.postData).toMatchObject({ text: "draft body" });
  });
});
