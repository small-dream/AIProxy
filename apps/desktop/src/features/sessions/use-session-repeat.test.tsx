import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";

import { useSessionContextActions } from "./use-session-context-actions";
import { useSessionRepeat } from "./use-session-repeat";
import { ensureSessionDetailContent } from "./session-detail-content";
import { sendComposedRequest } from "@/services/commands";

vi.mock("./session-detail-content", () => ({
  ensureSessionDetailContent: vi.fn(),
}));

vi.mock("@/services/commands", () => ({
  saveSessionToCollection: vi.fn(),
  sendComposedRequest: vi.fn(),
}));

vi.mock("@/features/proxy-status/use-proxy-status", () => ({
  useProxyStatus: () => ({ data: { activeWorkspaceId: "default" } }),
}));

const containerStore = vi.hoisted(() => ({
  upsertSummary: vi.fn(),
  removeSummary: vi.fn(),
}));

vi.mock("./session-container.store", () => ({
  useSessionContainerStore: {
    getState: () => containerStore,
  },
}));

function createSessionSummary(): SessionSummary {
  return {
    durationMs: 48,
    finishedAt: "2026-08-23T10:00:03.000Z",
    host: "api.example.com",
    id: "session-1",
    method: "POST",
    path: "/orders",
    protocol: "https",
    responseMimeType: "application/json",
    sizeBytes: 512,
    startedAt: "2026-08-23T10:00:00.000Z",
    statusCode: 201,
    url: "https://api.example.com/orders",
  };
}

function buildDetail(summary: SessionSummary): SessionDetail {
  return {
    cookies: [],
    id: summary.id,
    queryParams: [],
    rawRequest: "POST /orders HTTP/1.1\nHost: api.example.com\n",
    requestHeaders: [{ name: "Content-Type", value: "application/json" }],
    requestBody: { inlineText: '{"item":1}', mimeType: "application/json", sizeBytes: 10 },
    responseBody: { inlineText: '{"ok":true}', mimeType: "application/json", sizeBytes: 11 },
    responseHeaders: [],
    summary,
  };
}

function renderRepeatHook() {
  const summary = createSessionSummary();
  const detail = buildDetail(summary);
  const repeatedDetail: SessionDetail = {
    ...detail,
    id: "session-repeated",
    summary: { ...summary, id: "session-repeated" },
  };
  vi.mocked(ensureSessionDetailContent).mockResolvedValue(detail);
  const updateContainer = vi.fn();
  const bumpSelectionNonce = vi.fn();
  const queryClient = new QueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>
      <I18nProvider>{children}</I18nProvider>
    </QueryClientProvider>
  );
  const hook = renderHook(
    () => {
      const actions = useSessionContextActions({
        loadFromSession: vi.fn(),
        navigate: vi.fn(),
        setFocusedHosts: vi.fn(),
        setIgnoredHosts: vi.fn(),
      });
      const repeat = useSessionRepeat({
        selectedSession: summary,
        handleRepeatDirect: actions.handleRepeatDirect,
        updateContainer,
        bumpSelectionNonce,
      });
      return { repeat };
    },
    { wrapper },
  );
  return { ...hook, summary, repeatedDetail, updateContainer, bumpSelectionNonce };
}

describe("useSessionRepeat in-flight state", () => {
  beforeEach(() => {
    vi.mocked(ensureSessionDetailContent).mockReset();
    vi.mocked(sendComposedRequest).mockReset();
    containerStore.upsertSummary.mockReset();
    containerStore.removeSummary.mockReset();
    useAppPreferencesStore.setState({ languagePreference: "en" });
  });

  it("exposes pending while repeating, sends once for a double trigger, and clears after success", async () => {
    const { result, summary, repeatedDetail } = renderRepeatHook();
    let resolveSend!: (detail: SessionDetail) => void;
    vi.mocked(sendComposedRequest).mockImplementation(
      () =>
        new Promise<SessionDetail>((resolve) => {
          resolveSend = resolve;
        }),
    );

    await act(async () => {
      result.current.repeat.handleRepeat();
      result.current.repeat.handleRepeat();
      await waitFor(() => expect(sendComposedRequest).toHaveBeenCalledTimes(1));
    });

    expect(result.current.repeat.isRepeatPending(summary.id)).toBe(true);
    expect(result.current.repeat.repeatPendingSessionIds.has(summary.id)).toBe(true);

    await act(async () => {
      resolveSend(repeatedDetail);
      await Promise.resolve();
    });
    await waitFor(() => expect(result.current.repeat.isRepeatPending(summary.id)).toBe(false));
    expect(result.current.repeat.repeatPendingSessionIds.has(summary.id)).toBe(false);
    expect(sendComposedRequest).toHaveBeenCalledTimes(1);

    // A new click after completion is allowed to repeat again.
    vi.mocked(sendComposedRequest).mockResolvedValue(repeatedDetail);
    await act(async () => {
      result.current.repeat.handleRepeat();
      await waitFor(() => expect(sendComposedRequest).toHaveBeenCalledTimes(2));
    });
    await waitFor(() => expect(result.current.repeat.isRepeatPending(summary.id)).toBe(false));
  });

  it("clears pending after a failure and allows retry", async () => {
    const { result, summary, repeatedDetail } = renderRepeatHook();
    vi.mocked(sendComposedRequest)
      .mockRejectedValueOnce(new Error("network down"))
      .mockResolvedValueOnce(repeatedDetail);

    await act(async () => {
      result.current.repeat.handleRepeat();
      await waitFor(() => expect(sendComposedRequest).toHaveBeenCalledTimes(1));
    });
    await waitFor(() => expect(result.current.repeat.isRepeatPending(summary.id)).toBe(false));
    expect(result.current.repeat.isRepeatPending(summary.id)).toBe(false);

    await act(async () => {
      result.current.repeat.handleRepeat();
      await waitFor(() => expect(sendComposedRequest).toHaveBeenCalledTimes(2));
    });
    await waitFor(() => expect(result.current.repeat.isRepeatPending(summary.id)).toBe(false));
    expect(containerStore.removeSummary).toHaveBeenCalled();
    expect(containerStore.upsertSummary).toHaveBeenCalled();
  });

  it("blocks re-triggering the optimistic pending row while the root session is in flight", async () => {
    const { result, summary, repeatedDetail } = renderRepeatHook();
    let resolveSend!: (detail: SessionDetail) => void;
    vi.mocked(sendComposedRequest).mockImplementation(
      () =>
        new Promise<SessionDetail>((resolve) => {
          resolveSend = resolve;
        }),
    );

    await act(async () => {
      result.current.repeat.handleRepeat();
      await waitFor(() => expect(sendComposedRequest).toHaveBeenCalledTimes(1));
    });

    const pendingSummary = containerStore.upsertSummary.mock.calls[0]![0] as SessionSummary;
    expect(pendingSummary.id).not.toBe(summary.id);
    expect(result.current.repeat.isRepeatPending(summary.id)).toBe(true);
    expect(result.current.repeat.isRepeatPending(pendingSummary.id)).toBe(true);

    // The inspector selects the optimistic pending row while waiting; its
    // Repeat trigger must not start a second upstream request either.
    await act(async () => {
      result.current.repeat.handleRepeatSession(pendingSummary);
      await Promise.resolve();
    });
    expect(sendComposedRequest).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveSend(repeatedDetail);
      await Promise.resolve();
    });
    await waitFor(() => expect(result.current.repeat.isRepeatPending(summary.id)).toBe(false));
    await waitFor(() =>
      expect(result.current.repeat.isRepeatPending(pendingSummary.id)).toBe(false),
    );
  });
});
