import { beforeEach, describe, expect, it, vi } from "vitest";

import agentGrantFixture from "../../../../../packages/shared-types/src/contract-fixtures/agent-grant.json";
import automationChangedEventFixture from "../../../../../packages/shared-types/src/contract-fixtures/automation-changed-event.json";
import wsConnectionStatusFixture from "../../../../../packages/shared-types/src/contract-fixtures/ws-connection-status.json";
import wsMessageFixture from "../../../../../packages/shared-types/src/contract-fixtures/ws-message.json";

const listenState = vi.hoisted(() => ({
  eventName: undefined as string | undefined,
  handler: undefined as ((event: { payload: unknown }) => void) | undefined,
  unlisten: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((eventName: string, handler: (event: { payload: unknown }) => void) => {
    listenState.eventName = eventName;
    listenState.handler = handler;
    return Promise.resolve(listenState.unlisten);
  }),
}));

vi.mock("@/services/commands/runtime", () => ({
  isTauriRuntime: vi.fn(() => true),
}));

vi.mock("@/services/logger/dev-logger", () => ({
  logDevWarn: vi.fn(),
}));

import { logDevWarn } from "@/services/logger/dev-logger";

import {
  onAgentControlAction,
  onAgentGrantChanged,
  onAgentGrantRequested,
  onAutomationChanged,
  onGrpcClientEvent,
  onMenuEvent,
  onSessionCompleted,
  onSessionsCleared,
  onSessionsClearCommitted,
  onSystemProxyWarning,
  onWsConnectionStatus,
  onWsMessage,
  parseSystemProxyWarningPayload,
} from "./index";

describe("Tauri event payload runtime guards (P1-8)", () => {
  it("delivers the clear commit separately from the optimistic clear", async () => {
    const committed = vi.fn();
    await onSessionsClearCommitted(committed);
    expect(listenState.eventName).toBe("sessions-clear-committed");
    listenState.handler?.({ payload: null });
    expect(committed).toHaveBeenCalledOnce();
  });

  beforeEach(() => {
    vi.clearAllMocks();
    listenState.eventName = undefined;
    listenState.handler = undefined;
  });

  it("delivers a valid AgentGrant request and then skips malformed/legacy payloads with a warning", async () => {
    const callback = vi.fn();
    await onAgentGrantRequested(callback);
    expect(listenState.eventName).toBe("agent-access-grant-requested");
    const send = (payload: unknown) => listenState.handler?.({ payload });

    send(agentGrantFixture);
    expect(callback).toHaveBeenCalledOnce();
    expect(callback).toHaveBeenCalledWith(agentGrantFixture);

    const legacy = structuredClone(agentGrantFixture) as unknown as Record<string, unknown>;
    legacy.request_id = legacy.requestId;
    delete legacy.requestId;
    send({ ...legacy, id: "legacy-grant" });
    send({ id: "missing-fields" });
    send(null);

    expect(callback).toHaveBeenCalledOnce();
    expect(logDevWarn).toHaveBeenCalledTimes(3);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "agent_grant_requested_parse_failed",
      expect.objectContaining({
        error: expect.stringContaining("requestId"),
        payload: expect.any(String),
      }),
    );
    expect(logDevWarn).toHaveBeenNthCalledWith(
      3,
      "events",
      "agent_grant_requested_parse_failed",
      expect.objectContaining({ payload: "null" }),
    );
  });

  it("delivers a valid AgentGrant change and skips malformed payloads", async () => {
    const callback = vi.fn();
    await onAgentGrantChanged(callback);
    expect(listenState.eventName).toBe("agent-access-grant-changed");
    const send = (payload: unknown) => listenState.handler?.({ payload });

    send({ ...agentGrantFixture, status: "revoked" });
    expect(callback).toHaveBeenCalledWith({ ...agentGrantFixture, status: "revoked" });
    send({ ...agentGrantFixture, status: "active" });
    send({ ...agentGrantFixture, capability: "rootShell" });

    expect(callback).toHaveBeenCalledOnce();
    expect(logDevWarn).toHaveBeenCalledTimes(2);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "agent_grant_changed_parse_failed",
      expect.objectContaining({ error: expect.stringContaining("status") }),
    );
  });

  it("delivers valid WS messages, normalizes null payloadText, and skips invalid frames", async () => {
    const callback = vi.fn();
    await onWsMessage(callback);
    expect(listenState.eventName).toBe("ws-message");
    const send = (payload: unknown) => listenState.handler?.({ payload });

    send(wsMessageFixture);
    send({ ...wsMessageFixture, id: "ws-binary", opcode: "binary", payloadText: null });
    send({ ...wsMessageFixture, id: "ws-bad", direction: "upstream" });
    send({ ...wsMessageFixture, id: "ws-bad-opcode", opcode: "reserved" });

    expect(callback).toHaveBeenCalledTimes(2);
    expect(callback).toHaveBeenNthCalledWith(1, wsMessageFixture);
    const binary = callback.mock.calls[1]?.[0] as Record<string, unknown>;
    expect(binary.id).toBe("ws-binary");
    expect(binary).not.toHaveProperty("payloadText");
    expect(logDevWarn).toHaveBeenCalledTimes(2);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "ws_message_parse_failed",
      expect.objectContaining({ payload: expect.any(String) }),
    );
  });

  it("delivers valid WS connection status and skips invalid status payloads", async () => {
    const callback = vi.fn();
    await onWsConnectionStatus(callback);
    expect(listenState.eventName).toBe("ws-connection-status");
    const send = (payload: unknown) => listenState.handler?.({ payload });

    send(wsConnectionStatusFixture);
    send({ sessionId: "session-2", status: "closed" });
    send({ sessionId: "session-3", status: "open" });
    send({ status: "active" });

    expect(callback).toHaveBeenCalledTimes(2);
    expect(callback).toHaveBeenNthCalledWith(1, wsConnectionStatusFixture);
    expect(logDevWarn).toHaveBeenCalledTimes(2);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      2,
      "events",
      "ws_connection_status_parse_failed",
      expect.objectContaining({ payload: expect.any(String) }),
    );
  });

  it("delivers valid Agent control actions and skips malformed payloads", async () => {
    const callback = vi.fn();
    await onAgentControlAction(callback);
    expect(listenState.eventName).toBe("agent-control-action");
    const send = (payload: unknown) => listenState.handler?.({ payload });
    const valid = {
      eventId: "event-1",
      timestamp: "2026-12-17T04:00:00Z",
      method: "startCapture",
      actionSummary: "Start capture",
      ok: true,
      errorCode: null,
      durationMs: 12,
    };

    send(valid);
    send({ ...valid, eventId: "event-2", ok: "yes" });
    send(null);

    expect(callback).toHaveBeenCalledOnce();
    expect(callback).toHaveBeenCalledWith(valid);
    expect(logDevWarn).toHaveBeenCalledTimes(2);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "agent_control_action_parse_failed",
      expect.objectContaining({ payload: expect.any(String) }),
    );
  });

  it("delivers valid automation-changed events and skips invalid ones", async () => {
    const callback = vi.fn();
    await onAutomationChanged(callback);
    expect(listenState.eventName).toBe("automation-changed");
    const send = (payload: unknown) => listenState.handler?.({ payload });

    send(automationChangedEventFixture);
    send({ ...automationChangedEventFixture, scope: "account" });
    send({ ...automationChangedEventFixture, changeIds: undefined, change_ids: ["chg-2"] });

    expect(callback).toHaveBeenCalledOnce();
    expect(callback).toHaveBeenCalledWith(automationChangedEventFixture);
    expect(logDevWarn).toHaveBeenCalledTimes(2);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "automation_changed_parse_failed",
      expect.objectContaining({ payload: expect.any(String) }),
    );
  });

  it("validates system-proxy-warning payloads", async () => {
    const callback = vi.fn();
    await onSystemProxyWarning(callback);
    expect(listenState.eventName).toBe("system-proxy-warning");
    const send = (payload: unknown) => listenState.handler?.({ payload });

    send({ reason: "reapply_failed", error: "permission denied" });
    send({ reason: "reapply_failed" });
    send({ reason: "reapply_failed", error: 42 });
    send({ reason: "", error: "bad" });
    send("reapply_failed");

    expect(callback).toHaveBeenCalledOnce();
    expect(callback).toHaveBeenCalledWith({
      reason: "reapply_failed",
      error: "permission denied",
    });
    expect(logDevWarn).toHaveBeenCalledTimes(4);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "system_proxy_warning_parse_failed",
      expect.objectContaining({ payload: expect.any(String) }),
    );
    expect(parseSystemProxyWarningPayload({ reason: "x", error: "y" })).toEqual({
      reason: "x",
      error: "y",
    });
    expect(parseSystemProxyWarningPayload({ reason: "x", error: null })).toBeNull();
  });

  it("validates menu-event and sessions-cleared payloads without unsafe casts", async () => {
    const menuCallback = vi.fn();
    await onMenuEvent(menuCallback);
    expect(listenState.eventName).toBe("menu-event");
    listenState.handler?.({ payload: { menuId: "open-settings" } });
    listenState.handler?.({ payload: null });
    listenState.handler?.({ payload: { menuId: 42 } });
    listenState.handler?.({ payload: { menuId: "" } });
    expect(menuCallback).toHaveBeenCalledOnce();
    expect(menuCallback).toHaveBeenCalledWith({ menuId: "open-settings" });
    expect(logDevWarn).toHaveBeenCalledTimes(3);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "menu_event_parse_failed",
      expect.objectContaining({ payload: "null" }),
    );

    vi.mocked(logDevWarn).mockClear();
    const clearedCallback = vi.fn();
    await onSessionsCleared(clearedCallback);
    expect(listenState.eventName).toBe("sessions-cleared");
    listenState.handler?.({ payload: { encryptedTunnelCutoff: "2026-12-17T04:00:00Z" } });
    listenState.handler?.({ payload: {} });
    listenState.handler?.({ payload: null });
    expect(clearedCallback).toHaveBeenNthCalledWith(1, "2026-12-17T04:00:00Z");
    expect(clearedCallback).toHaveBeenNthCalledWith(2, "");
    expect(clearedCallback).toHaveBeenNthCalledWith(3, "");
    listenState.handler?.({ payload: { encryptedTunnelCutoff: "cutoff", importCutoff: 0 } });
    expect(clearedCallback).toHaveBeenNthCalledWith(4, "cutoff", 0);
    expect(logDevWarn).toHaveBeenCalledTimes(2);
    listenState.handler?.({ payload: { encryptedTunnelCutoff: "cutoff", importCutoff: -1 } });
    expect(clearedCallback).toHaveBeenNthCalledWith(5, "cutoff", 0);
    expect(logDevWarn).toHaveBeenCalledWith("events", "sessions_cleared_invalid_import_cutoff", {});
  });

  it("delivers committed session-completed records and skips malformed payloads", async () => {
    const callback = vi.fn();
    await onSessionCompleted(callback);
    expect(listenState.eventName).toBe("session-completed");
    const send = (payload: unknown) => listenState.handler?.({ payload });

    send({ sessionId: "session-failed", sequence: 0 });
    send({ sessionId: "session-1", sequence: 4 });
    send({ sessionId: "session-1" });
    send({ sessionId: "session-1", sequence: -1 });
    send({ sessionId: "session-1", sequence: 1.5 });
    send(null);

    expect(callback).toHaveBeenCalledTimes(2);
    expect(callback).toHaveBeenNthCalledWith(1, { sessionId: "session-failed", sequence: 0 });
    expect(callback).toHaveBeenNthCalledWith(2, { sessionId: "session-1", sequence: 4 });
    expect(logDevWarn).toHaveBeenCalledTimes(4);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "session_completed_parse_failed",
      expect.objectContaining({ payload: expect.any(String) }),
    );
  });

  it("delivers valid gRPC client events and rejects malformed ones without logging payloads", async () => {
    const callback = vi.fn();
    await onGrpcClientEvent(callback);
    expect(listenState.eventName).toBe("grpc-client-event");
    const send = (payload: unknown) => listenState.handler?.({ payload });
    const event = {
      callId: "call-1",
      sequence: 1,
      elapsedMs: 4,
      kind: "requestMessage",
      index: 0,
      sizeBytes: 3,
      message: { message: "secret-value" },
    };

    send(event);
    expect(callback).toHaveBeenCalledOnce();
    expect(callback).toHaveBeenCalledWith(event);

    send({ ...event, kind: "finished", ok: true, statusCode: 5, trailers: [], durationMs: 4 });
    send({ ...event, sequence: 0 });

    expect(callback).toHaveBeenCalledOnce();
    expect(logDevWarn).toHaveBeenCalledTimes(2);
    expect(logDevWarn).toHaveBeenNthCalledWith(
      1,
      "events",
      "grpc_client_event_parse_failed",
      expect.objectContaining({ error: expect.stringContaining("finished") }),
    );
    expect(JSON.stringify(vi.mocked(logDevWarn).mock.calls)).not.toContain("secret-value");
  });
});
