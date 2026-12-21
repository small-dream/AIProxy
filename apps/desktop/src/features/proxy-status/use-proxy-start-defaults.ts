import { useMemo } from "react";

import { DEFAULT_WORKSPACE_ID, type StartProxyInput, type Workspace } from "@aiproxy/shared-types";

import { useProxyStatus } from "@/features/proxy-status/use-proxy-status";
import { useWorkspaces } from "@/features/workspace-manager/use-workspaces";

// Only legacy workspace records without an HTTP/2 field default to enabled.
// A missing workspace must never start the listener with another preset.
export function proxyStartDefaults(workspace: Workspace): Required<StartProxyInput> {
  return {
    enableSsl: workspace.sslEnabled,
    enableHttp2: workspace.http2Enabled ?? true,
    port: workspace.proxyPort,
    workspaceId: workspace.id,
  };
}

export function useProxyStartDefaults() {
  const { data: proxyStatus, isError: statusError } = useProxyStatus();
  const { data: workspaces, isError: workspaceError } = useWorkspaces();
  const id = proxyStatus?.activeWorkspaceId ?? DEFAULT_WORKSPACE_ID;
  const workspace =
    proxyStatus && !statusError && !workspaceError
      ? workspaces?.find((item) => item.id === id)
      : undefined;
  // A failed port change keeps the old listener running. Setup and manual
  // acknowledgement must target that listener until the next successful bind.
  const boundPort = proxyStatus?.running ? proxyStatus.port : undefined;
  return useMemo(() => {
    if (!workspace) return null;
    return { ...proxyStartDefaults(workspace), port: boundPort ?? workspace.proxyPort };
  }, [workspace, boundPort]);
}
