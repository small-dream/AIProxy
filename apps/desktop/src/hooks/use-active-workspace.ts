import { DEFAULT_WORKSPACE_ID } from "@aiproxy/shared-types";

import { useProxyStatus } from "@/features/proxy-status/use-proxy-status";

/**
 * The workspace that the desktop/browser proxy is currently capturing into.
 *
 * `activeWorkspaceId` can move away from `DEFAULT_WORKSPACE_ID` at runtime
 * (Agent `start_capture(workspace_id)` / `configure_workspace`, workspace
 * presets), and is reported through `proxyStatus.activeWorkspaceId`. Rules and
 * throttling data must be scoped to this value instead of assuming "default".
 *
 * Falls back to the default workspace while proxy status is still loading or
 * when a backend status omits the field (legacy status payloads).
 */
export function useActiveWorkspaceId(): string {
  const { data: proxyStatus } = useProxyStatus();
  return proxyStatus?.activeWorkspaceId ?? DEFAULT_WORKSPACE_ID;
}
