import { useQueryClient } from "@tanstack/react-query";
import { parseAgentControlActionEvent } from "@aiproxy/shared-types";
import { useEffect } from "react";

import { CERTIFICATE_STATUS_QUERY_KEY } from "@/features/certificate-center/use-certificate-status";
import { PROXY_STATUS_QUERY_KEY } from "@/features/proxy-status/use-proxy-status";
import { MAP_RULES_QUERY_KEY, REWRITE_RULES_QUERY_KEY } from "@/features/rules/use-rule-center";
import { SESSION_DETAIL_QUERY_KEY } from "@/features/sessions/use-session-detail";
import { SESSIONS_QUERY_KEY } from "@/features/sessions/use-sessions";
import { AGENT_THROTTLE_ENDPOINTS_QUERY_KEY } from "@/features/throttling/use-agent-throttle-endpoints";
import {
  THROTTLE_PROFILES_QUERY_KEY,
  THROTTLE_STATS_QUERY_KEY,
} from "@/features/throttling/use-throttle-profiles";
import { WORKSPACES_KEY } from "@/features/workspace-manager/use-workspaces";
import { WORKSPACE_SCOPED_QUERY_KEYS } from "@/lib/workspace-query-keys";
import { useI18n, type TranslationKey } from "@/i18n";
import { getRecentAgentControlActions } from "@/services/commands";
import { onAgentControlAction } from "@/services/events";
import { logDevWarn } from "@/services/logger/dev-logger";
import { useNotificationStore } from "@/services/notification.store";

const SEEN_EVENTS_KEY = "aiproxy.agent-control.seen-events.v1";
const MAX_SEEN_EVENTS = 200;
// Agent actions that can move `proxyStatus.activeWorkspaceId` to another
// workspace. Workspace-scoped rule/throttle queries need an explicit
// invalidation because a previously visited workspace may still hold a
// `staleTime: Infinity` snapshot under its cache key.
const WORKSPACE_SWITCH_METHODS = new Set(["configureWorkspace", "startCapture"]);
const ACTION_LABEL_KEYS: Record<string, TranslationKey> = {
  clearSessions: "appShell.agentControlClearSessions",
  configureWorkspace: "appShell.agentControlConfigureWorkspace",
  createAgentRule: "appShell.agentControlCreateAgentRule",
  deleteSessions: "appShell.agentControlDeleteSessions",
  generateCertificate: "appShell.agentControlGenerateCertificate",
  openCertificateInstaller: "appShell.agentControlOpenCertificateInstaller",
  removeAgentRules: "appShell.agentControlRemoveAgentRules",
  removeCertificateTrust: "appShell.agentControlRemoveCertificateTrust",
  replaySession: "appShell.agentControlReplaySession",
  sendRequest: "appShell.agentControlSendRequest",
  setSystemProxy: "appShell.agentControlSetSystemProxy",
  setThrottleProfile: "appShell.agentControlSetThrottleProfile",
  setThrottleEndpoint: "appShell.agentControlSetThrottleEndpoint",
  startCapture: "appShell.agentControlStartCapture",
  stopCapture: "appShell.agentControlStopCapture",
};

function readSeenEventIds(): Set<string> {
  try {
    const raw = window.sessionStorage.getItem(SEEN_EVENTS_KEY);
    const parsed = raw ? (JSON.parse(raw) as unknown) : null;
    return new Set(
      Array.isArray(parsed)
        ? parsed.filter((value): value is string => typeof value === "string")
        : [],
    );
  } catch {
    return new Set();
  }
}

function rememberSeenEventId(seen: Set<string>, eventId: string) {
  seen.add(eventId);
  while (seen.size > MAX_SEEN_EVENTS) {
    const oldest = seen.values().next().value;
    if (typeof oldest !== "string") break;
    seen.delete(oldest);
  }
  try {
    window.sessionStorage.setItem(SEEN_EVENTS_KEY, JSON.stringify([...seen]));
  } catch {
    // Replay deduplication is best-effort; live event handling must continue.
  }
}

/**
 * Keeps the UI consistent with Agent control actions executed by the desktop
 * process, which bypass the normal React mutation hooks.
 */
export function useAgentControlEvents() {
  const queryClient = useQueryClient();
  const { t } = useI18n();

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    const seen = readSeenEventIds();

    // Both the live listener and the replay buffer cross the IPC boundary.
    // Re-validate here so a malformed entry (for example from an older backend
    // or a test seam) is skipped with a warning instead of partially updating
    // query cache or notification state.
    const processEvent = (value: unknown) => {
      const event = parseAgentControlActionEvent(value);
      if (!event) {
        logDevWarn("events", "agent_control_action_parse_failed", { source: "hook" });
        return;
      }
      if (cancelled || seen.has(event.eventId)) return;
      rememberSeenEventId(seen, event.eventId);

      // Reading status is observational and does not change any query data.
      if (event.method === "getStatus") return;

      void Promise.all([
        queryClient.invalidateQueries({ queryKey: PROXY_STATUS_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: WORKSPACES_KEY }),
        queryClient.invalidateQueries({ queryKey: CERTIFICATE_STATUS_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: SESSIONS_QUERY_KEY }),
      ]).catch((error) => {
        logDevWarn("events", "agent_control_action_refresh_failed", { error });
      });
      if (event.method === "deleteSessions" || event.method === "clearSessions") {
        queryClient.removeQueries({ queryKey: [SESSION_DETAIL_QUERY_KEY] });
      }
      if (event.method === "createAgentRule" || event.method === "removeAgentRules") {
        void Promise.all([
          queryClient.invalidateQueries({ queryKey: REWRITE_RULES_QUERY_KEY }),
          queryClient.invalidateQueries({ queryKey: MAP_RULES_QUERY_KEY }),
        ]).catch((error) => {
          logDevWarn("events", "agent_control_rule_refresh_failed", { error });
        });
      }
      if (WORKSPACE_SWITCH_METHODS.has(event.method)) {
        void Promise.all(
          WORKSPACE_SCOPED_QUERY_KEYS.map((queryKey) =>
            queryClient.invalidateQueries({ queryKey }),
          ),
        ).catch((error) => {
          logDevWarn("events", "agent_control_workspace_refresh_failed", { error });
        });
      }
      if (event.method === "setThrottleProfile" || event.method === "setThrottleEndpoint") {
        void Promise.all([
          queryClient.invalidateQueries({ queryKey: THROTTLE_PROFILES_QUERY_KEY }),
          queryClient.invalidateQueries({ queryKey: THROTTLE_STATS_QUERY_KEY }),
          queryClient.invalidateQueries({ queryKey: AGENT_THROTTLE_ENDPOINTS_QUERY_KEY }),
        ]).catch((error) => {
          logDevWarn("events", "agent_control_throttle_refresh_failed", { error });
        });
      }

      const labelKey = ACTION_LABEL_KEYS[event.method];
      const action = labelKey ? t(labelKey) : event.actionSummary?.trim() || event.method;
      if (event.ok) {
        useNotificationStore
          .getState()
          .push(t("appShell.agentControlActionSuccess", { action }), "success");
      } else {
        useNotificationStore.getState().push(
          t("appShell.agentControlActionFailure", {
            action,
            code: event.errorCode ?? "UNKNOWN",
          }),
          "error",
        );
      }
    };

    void onAgentControlAction(processEvent)
      .catch((error) => {
        logDevWarn("events", "agent_control_action_listen_failed", { error });
        return () => {};
      })
      .then((fn) => {
        if (cancelled) {
          fn();
        } else {
          unlisten = fn;
        }
        // Replay remains useful even if the live listener could not be
        // registered, so fetch it after either outcome.
        return getRecentAgentControlActions();
      })
      .then((events) => {
        if (cancelled) return;
        for (const event of events) {
          processEvent(event);
        }
      });

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [queryClient, t]);
}
