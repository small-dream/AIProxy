import { listen } from "@tauri-apps/api/event";
import {
  coerceAppError,
  GRPC_CLIENT_EVENT_NAME,
  isRecord,
  isSessionsClearedEvent,
  parseAgentGrant,
  type AgentGrant,
  parseEncryptedTunnelRemovedIds,
  parseGrpcClientEvent,
  parseEncryptedTunnelSummary,
  parseAgentControlActionEvent,
  parseAutomationChangedEvent,
  parseBreakpointHit,
  parseBreakpointReleased,
  parseSessionCompletionRecord,
  parseSessionSummary,
  parseWsConnectionStatusEvent,
  parseWsMessage,
  type AgentControlActionEvent,
  type GrpcClientEvent,
  type AutomationChangedEvent,
  type BreakpointHit,
  type BreakpointReleased,
  type EncryptedTunnelSummary,
  type SessionRemoveEvent,
  type SessionCompletionRecord,
  type SessionUpsertEvent,
  type WsConnectionStatusEvent,
  type WsMessage,
} from "@aiproxy/shared-types";
import { isTauriRuntime } from "@/services/commands/runtime";
import { logDevWarn } from "@/services/logger/dev-logger";

type Unlisten = () => void;

// L6: guard-based handlers have no thrown error to log; include a bounded
// preview of the rejected payload so the shape regression is still diagnosable.
function payloadPreview(payload: unknown): string {
  let serialized: string;
  try {
    serialized = JSON.stringify(payload) ?? String(payload);
  } catch {
    serialized = String(payload);
  }
  return serialized.length > 200 ? `${serialized.slice(0, 197)}...` : serialized;
}

function failureReason(error: unknown): string {
  return coerceAppError(error).message || String(error);
}

export type MenuEventPayload = {
  menuId: string;
};

export function onMenuEvent(callback: (payload: MenuEventPayload) => void): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("menu-event", (event) => {
    try {
      const payload = event.payload;
      if (isRecord(payload) && typeof payload.menuId === "string" && payload.menuId.length > 0) {
        callback({ menuId: payload.menuId });
      } else {
        logDevWarn("events", "menu_event_parse_failed", {
          payload: payloadPreview(event.payload),
        });
      }
    } catch (error) {
      // L6: surface malformed events to the dev log instead of silently
      // dropping them, so a backend/backend-shape regression is diagnosable.
      logDevWarn("events", "menu_event_parse_failed", { error: failureReason(error) });
    }
  });
}

export function onBreakpointHit(callback: (hit: BreakpointHit) => void): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("breakpoint-hit", (event) => {
    try {
      const hit = parseBreakpointHit(event.payload);
      callback(hit);
    } catch (error) {
      // L6: a silently-swallowed breakpoint hit would leave an interception
      // stuck with no UI feedback and no log; surface it instead.
      logDevWarn("events", "breakpoint_hit_parse_failed", { error: failureReason(error) });
    }
  });
}

/**
 * Fired when a pending breakpoint is released without a user resolution
 * (wait timeout / dropped sender): the request was forwarded unchanged and
 * the frontend must drop the stale hit (review §4.3).
 */
export function onBreakpointReleased(
  callback: (released: BreakpointReleased) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("breakpoint-released", (event) => {
    try {
      const released = parseBreakpointReleased(event.payload);
      callback(released);
    } catch (error) {
      logDevWarn("events", "breakpoint_released_parse_failed", { error: failureReason(error) });
    }
  });
}

export function onSessionUpsert(
  callback: (summary: SessionUpsertEvent) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("session-upsert", (event) => {
    try {
      callback(parseSessionSummary(event.payload));
    } catch (error) {
      // L6: surface malformed session-upsert events rather than dropping them.
      logDevWarn("events", "session_upsert_parse_failed", { error: failureReason(error) });
    }
  });
}

export function onSessionRemove(
  callback: (sessionId: SessionRemoveEvent) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("session-remove", (event) => {
    if (typeof event.payload === "string" && event.payload.length > 0) {
      callback(event.payload);
    } else {
      // L6: a silently-dropped remove leaves a ghost session in the tree.
      logDevWarn("events", "session_remove_parse_failed", {
        payload: payloadPreview(event.payload),
      });
    }
  });
}

/**
 * Fired only after a session's terminal detail and its `session_completions`
 * row have been committed. The payload is the committed record itself; callers
 * must not infer completion from `session-upsert` or `finished_at` instead.
 */
export function onSessionCompleted(
  callback: (record: SessionCompletionRecord) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("session-completed", (event) => {
    try {
      callback(parseSessionCompletionRecord(event.payload));
    } catch (error) {
      logDevWarn("events", "session_completed_parse_failed", {
        error: failureReason(error),
        payload: payloadPreview(event.payload),
      });
    }
  });
}

/**
 * The backend sends the cutoff it recorded for the clear operation. Callers
 * must use that value for ordering, not the time at which this event reaches
 * the webview.
 */
export function onSessionsCleared(
  callback: (encryptedTunnelCutoff: string, importCutoff?: number) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("sessions-cleared", (event) => {
    const payload = event.payload;
    const cutoff =
      isRecord(payload) && typeof payload.encryptedTunnelCutoff === "string"
        ? payload.encryptedTunnelCutoff
        : "";
    if (!cutoff) {
      logDevWarn("events", "sessions_cleared_cutoff_missing", {
        payload: payloadPreview(event.payload),
      });
    }
    if (isSessionsClearedEvent(payload) && payload.importCutoff !== undefined) {
      callback(cutoff, payload.importCutoff);
    } else if (isRecord(payload) && payload.importCutoff !== undefined) {
      // A malformed desktop cutoff must never broaden a clear to all imports.
      logDevWarn("events", "sessions_cleared_invalid_import_cutoff", {});
      callback(cutoff, 0);
    } else {
      callback(cutoff);
    }
  });
}

/** Only emitted after the SQLite clear commits, including body cleanup errors. */
export function onSessionsClearCommitted(callback: () => void): Promise<Unlisten> {
  if (!isTauriRuntime()) return Promise.resolve(() => {});
  return listen<null>("sessions-clear-committed", () => callback());
}

/**
 * Fired when a clear mirrored the UI optimistically but the SQLite delete
 * then failed: the payload carries the summaries that are still durable, and
 * the list must be rebuilt from it instead of staying empty.
 */
export function onSessionsRestored(
  callback: (summaries: SessionUpsertEvent[]) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("sessions-restored", (event) => {
    if (!Array.isArray(event.payload)) {
      // L6: a non-array restore would leave the list empty with nothing to
      // rebuild it from; surface the shape regression instead of ignoring it.
      logDevWarn("events", "sessions_restored_parse_failed", {
        payload: payloadPreview(event.payload),
      });
      return;
    }
    const summaries: SessionUpsertEvent[] = [];
    for (const item of event.payload) {
      try {
        summaries.push(parseSessionSummary(item));
      } catch (error) {
        // L6: keep the valid entries; one bad row must not drop the whole list.
        logDevWarn("events", "sessions_restored_entry_parse_failed", {
          error: failureReason(error),
        });
      }
    }
    callback(summaries);
  });
}

export function onSessionsRemoved(callback: (ids: string[]) => void): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("sessions-removed", (event) => {
    if (
      Array.isArray(event.payload) &&
      event.payload.every((id) => typeof id === "string" && id.length > 0)
    ) {
      callback(event.payload);
    } else {
      // L6: element-level check — a non-string id would silently miss every
      // cache removal and leave a ghost session behind.
      logDevWarn("events", "sessions_removed_parse_failed", {
        payload: payloadPreview(event.payload),
      });
    }
  });
}

/** One blind-relayed CONNECT tunnel snapshot (active or terminal state). */
export function onEncryptedTunnelUpsert(
  callback: (tunnel: EncryptedTunnelSummary) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("encrypted-tunnel-upsert", (event) => {
    try {
      callback(parseEncryptedTunnelSummary(event.payload));
    } catch (error) {
      logDevWarn("events", "encrypted_tunnel_upsert_parse_failed", {
        error: failureReason(error),
      });
    }
  });
}

/** Tunnel ids dropped by the backend retention cap; the UI mirrors the removal. */
export function onEncryptedTunnelsRemoved(callback: (ids: string[]) => void): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("encrypted-tunnels-removed", (event) => {
    const ids = parseEncryptedTunnelRemovedIds(event.payload);
    if (ids) {
      callback(ids);
    } else {
      logDevWarn("events", "encrypted_tunnels_removed_parse_failed", {
        payload: payloadPreview(event.payload),
      });
    }
  });
}

export function onWsMessage(callback: (message: WsMessage) => void): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("ws-message", (event) => {
    const message = parseWsMessage(event.payload);
    if (message) {
      callback(message);
    } else {
      // L6: a silently-dropped message loses captured WS traffic with no trace.
      logDevWarn("events", "ws_message_parse_failed", {
        payload: payloadPreview(event.payload),
      });
    }
  });
}

export function onGrpcClientEvent(callback: (event: GrpcClientEvent) => void): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>(GRPC_CLIENT_EVENT_NAME, (event) => {
    try {
      callback(parseGrpcClientEvent(event.payload));
    } catch (error) {
      // Do not log the raw payload: active calls carry request/response data.
      logDevWarn("events", "grpc_client_event_parse_failed", { error: failureReason(error) });
    }
  });
}

export type SystemProxyWarningPayload = {
  reason: string;
  error: string;
};

/**
 * Runtime guard for the `system-proxy-warning` event payload. Returns null so
 * the listener can skip malformed payloads and log a warning instead of
 * surfacing an empty banner or throwing inside the event callback.
 */
export function parseSystemProxyWarningPayload(value: unknown): SystemProxyWarningPayload | null {
  if (!isRecord(value)) return null;
  if (typeof value.reason !== "string" || value.reason.length === 0) return null;
  if (typeof value.error !== "string") return null;
  return { reason: value.reason, error: value.error };
}

export function onAgentControlAction(
  callback: (event: AgentControlActionEvent) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("agent-control-action", (event) => {
    const parsed = parseAgentControlActionEvent(event.payload);
    if (parsed) {
      callback(parsed);
    } else {
      logDevWarn("events", "agent_control_action_parse_failed", {
        payload: payloadPreview(event.payload),
      });
    }
  });
}

export function onAgentGrantRequested(callback: (grant: AgentGrant) => void): Promise<Unlisten> {
  if (!isTauriRuntime()) return Promise.resolve(() => {});
  return listen<unknown>("agent-access-grant-requested", (event) => {
    try {
      callback(parseAgentGrant(event.payload));
    } catch (error) {
      logDevWarn("events", "agent_grant_requested_parse_failed", {
        error: failureReason(error),
        payload: payloadPreview(event.payload),
      });
    }
  });
}

export function onAgentGrantChanged(callback: (grant: AgentGrant) => void): Promise<Unlisten> {
  if (!isTauriRuntime()) return Promise.resolve(() => {});
  return listen<unknown>("agent-access-grant-changed", (event) => {
    try {
      callback(parseAgentGrant(event.payload));
    } catch (error) {
      logDevWarn("events", "agent_grant_changed_parse_failed", {
        error: failureReason(error),
        payload: payloadPreview(event.payload),
      });
    }
  });
}

export function onAutomationChanged(
  callback: (event: AutomationChangedEvent) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("automation-changed", (event) => {
    const parsed = parseAutomationChangedEvent(event.payload);
    if (parsed) {
      callback(parsed);
    } else {
      logDevWarn("events", "automation_changed_parse_failed", {
        payload: payloadPreview(event.payload),
      });
    }
  });
}

/**
 * Emitted by the backend when the OS system proxy could not be re-applied
 * after an otherwise-successful proxy start/restart (see `start_proxy_impl`
 * in commands/proxy.rs). The proxy itself is running; only the OS-level
 * proxy settings may be stale.
 */
export function onSystemProxyWarning(
  callback: (warning: SystemProxyWarningPayload) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("system-proxy-warning", (event) => {
    const warning = parseSystemProxyWarningPayload(event.payload);
    if (warning) {
      callback(warning);
    } else {
      // L6: surface malformed events instead of dropping the only signal that
      // the OS proxy settings may be stale.
      logDevWarn("events", "system_proxy_warning_parse_failed", {
        payload: payloadPreview(event.payload),
      });
    }
  });
}

export function onWsConnectionStatus(
  callback: (event: WsConnectionStatusEvent) => void,
): Promise<Unlisten> {
  if (!isTauriRuntime()) {
    return Promise.resolve(() => {});
  }

  return listen<unknown>("ws-connection-status", (event) => {
    const status = parseWsConnectionStatusEvent(event.payload);
    if (status) {
      callback(status);
    } else {
      // L6: a dropped status event would leave the UI stuck on a stale state.
      logDevWarn("events", "ws_connection_status_parse_failed", {
        payload: payloadPreview(event.payload),
      });
    }
  });
}
