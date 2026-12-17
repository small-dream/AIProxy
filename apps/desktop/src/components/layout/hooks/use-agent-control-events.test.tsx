import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { AgentControlActionEvent } from "@aiproxy/shared-types";
import type { PropsWithChildren } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useNotificationStore } from "@/services/notification.store";

import { useAgentControlEvents } from "./use-agent-control-events";

const eventMocks = vi.hoisted(() => ({
  handler: undefined as ((event: AgentControlActionEvent) => void) | undefined,
  listenRejects: false,
  recentEvents: [] as AgentControlActionEvent[],
}));

vi.mock("@/services/events", () => ({
  onAgentControlAction: (handler: (event: AgentControlActionEvent) => void) => {
    if (eventMocks.listenRejects) {
      return Promise.reject(new Error("listener unavailable"));
    }
    eventMocks.handler = handler;
    return Promise.resolve(() => {});
  },
}));

vi.mock("@/services/commands", () => ({
  getRecentAgentControlActions: () => Promise.resolve(eventMocks.recentEvents),
}));

vi.mock("@/i18n", () => ({
  useI18n: () => ({
    t: (key: string, params?: Record<string, string>) =>
      `${key}:${params?.action ?? ""}${params?.code ? `:${params.code}` : ""}`,
  }),
}));

describe("useAgentControlEvents", () => {
  beforeEach(() => {
    eventMocks.handler = undefined;
    eventMocks.listenRejects = false;
    eventMocks.recentEvents = [];
    window.sessionStorage.clear();
    useNotificationStore.setState({ queue: [] });
  });

  it("refreshes agent-controlled data and shows a completion notification", async () => {
    const queryClient = new QueryClient();
    const invalidate = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );

    renderHook(() => useAgentControlEvents(), { wrapper });
    await waitFor(() => expect(eventMocks.handler).toBeTypeOf("function"));

    act(() => {
      eventMocks.handler?.({
        eventId: "event-1",
        timestamp: "2026-10-26T00:00:00Z",
        actionSummary: "Start capture for workspace default",
        durationMs: 12,
        errorCode: null,
        method: "startCapture",
        ok: true,
      });
    });

    // Base refreshes (proxy status, workspaces, certificate, sessions) plus
    // the six workspace-scoped rule/throttling base keys invalidated on
    // startCapture. Runtime stats are process-global and not workspace-scoped.
    await waitFor(() => expect(invalidate).toHaveBeenCalledTimes(10));
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["rewrite-rules"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["map-rules"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["dns-mappings"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["script-rules"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["throttle-profiles"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["throttle-rules"] });
    expect(useNotificationStore.getState().queue[0]).toMatchObject({
      message: "appShell.agentControlActionSuccess:appShell.agentControlStartCapture:",
      severity: "success",
    });
  });

  it("reports control errors with their error code", async () => {
    const queryClient = new QueryClient();
    vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );

    renderHook(() => useAgentControlEvents(), { wrapper });
    await waitFor(() => expect(eventMocks.handler).toBeTypeOf("function"));

    act(() => {
      eventMocks.handler?.({
        eventId: "event-2",
        timestamp: "2026-10-26T00:00:01Z",
        actionSummary: "Set system proxy enabled=true",
        durationMs: 20,
        errorCode: "CONTROL_PERMISSION_DENIED",
        method: "setSystemProxy",
        ok: false,
      });
    });

    await waitFor(() => expect(useNotificationStore.getState().queue).toHaveLength(1));
    expect(useNotificationStore.getState().queue[0]).toMatchObject({
      message:
        "appShell.agentControlActionFailure:appShell.agentControlSetSystemProxy::CONTROL_PERMISSION_DENIED",
      severity: "error",
    });
  });

  it("refreshes both rule lists after an Agent rule mutation", async () => {
    const queryClient = new QueryClient();
    const invalidate = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );

    renderHook(() => useAgentControlEvents(), { wrapper });
    await waitFor(() => expect(eventMocks.handler).toBeTypeOf("function"));

    act(() => {
      eventMocks.handler?.({
        eventId: "event-agent-rule",
        timestamp: "2026-10-30T00:00:00Z",
        actionSummary: "Create temporary Agent rule",
        durationMs: 9,
        errorCode: null,
        method: "createAgentRule",
        ok: true,
      });
    });

    await waitFor(() => expect(invalidate).toHaveBeenCalledTimes(6));
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["rewrite-rules"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["map-rules"] });
  });

  it("replays an action that completed before the renderer mounted", async () => {
    const queryClient = new QueryClient();
    const invalidate = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue();
    eventMocks.recentEvents = [
      {
        eventId: "replayed-event",
        timestamp: "2026-10-26T00:00:00Z",
        actionSummary: "Generate root certificate",
        durationMs: 15,
        errorCode: null,
        method: "generateCertificate",
        ok: true,
      },
    ];
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );

    renderHook(() => useAgentControlEvents(), { wrapper });

    await waitFor(() => expect(invalidate).toHaveBeenCalledTimes(4));
    expect(useNotificationStore.getState().queue[0]?.message).toContain(
      "appShell.agentControlGenerateCertificate",
    );
  });

  it("does not show a replayed event twice when the live event arrives too", async () => {
    const queryClient = new QueryClient();
    vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue();
    const event: AgentControlActionEvent = {
      eventId: "duplicate-event",
      timestamp: "2026-10-26T00:00:00Z",
      actionSummary: "Start capture",
      durationMs: 12,
      errorCode: null,
      method: "startCapture",
      ok: true,
    };
    eventMocks.recentEvents = [event];
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );

    renderHook(() => useAgentControlEvents(), { wrapper });
    await waitFor(() => expect(eventMocks.handler).toBeTypeOf("function"));

    act(() => {
      eventMocks.handler?.(event);
    });

    await waitFor(() => expect(useNotificationStore.getState().queue).toHaveLength(1));
  });

  it("still replays a completed action when live registration fails", async () => {
    eventMocks.listenRejects = true;
    eventMocks.recentEvents = [
      {
        eventId: "replay-without-listener",
        timestamp: "2026-10-26T00:00:00Z",
        actionSummary: "Start capture",
        durationMs: 12,
        errorCode: null,
        method: "startCapture",
        ok: true,
      },
    ];
    const queryClient = new QueryClient();
    const invalidate = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );

    renderHook(() => useAgentControlEvents(), { wrapper });

    await waitFor(() => expect(invalidate).toHaveBeenCalledTimes(10));
    expect(useNotificationStore.getState().queue[0]?.message).toContain(
      "appShell.agentControlStartCapture",
    );
  });

  it("skips malformed replayed and live events with a warning and keeps handling valid ones", async () => {
    const queryClient = new QueryClient();
    const invalidate = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue();
    const malformedReplay = {
      eventId: "bad-replay",
      timestamp: "2026-10-26T00:00:00Z",
      method: "startCapture",
      ok: "yes",
      durationMs: 12,
    } as unknown as AgentControlActionEvent;
    eventMocks.recentEvents = [malformedReplay];
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    );

    renderHook(() => useAgentControlEvents(), { wrapper });
    await waitFor(() => expect(eventMocks.handler).toBeTypeOf("function"));

    act(() => {
      eventMocks.handler?.({
        eventId: "bad-live",
        timestamp: "",
        method: "startCapture",
        ok: true,
        durationMs: 12,
      } as unknown as AgentControlActionEvent);
    });

    await waitFor(() =>
      expect(
        window.__AIPROXY_DEV_LOGS__?.filter(
          (entry) =>
            entry.component === "events" && entry.event === "agent_control_action_parse_failed",
        ),
      ).toHaveLength(2),
    );
    expect(invalidate).not.toHaveBeenCalled();
    expect(useNotificationStore.getState().queue).toHaveLength(0);

    act(() => {
      eventMocks.handler?.({
        eventId: "good-live",
        timestamp: "2026-10-26T00:00:01Z",
        actionSummary: "Start capture",
        durationMs: 12,
        errorCode: null,
        method: "startCapture",
        ok: true,
      });
    });

    await waitFor(() => expect(invalidate).toHaveBeenCalledTimes(10));
    expect(useNotificationStore.getState().queue).toHaveLength(1);
  });
});
