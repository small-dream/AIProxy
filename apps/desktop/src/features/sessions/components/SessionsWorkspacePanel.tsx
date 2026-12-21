import { Alert, Box, Paper, Stack } from "@mui/material";
import { alpha } from "@mui/material/styles";
import type { PointerEvent as ReactPointerEvent, RefObject } from "react";
import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";

import { SessionContainerTabs } from "@/features/sessions/components/SessionContainerTabs";
import { EncryptedTunnelOverview } from "@/features/sessions/components/EncryptedTunnelOverview";
import { SessionExplorerPane } from "@/features/sessions/components/SessionExplorerPane";
import { SessionInspectorWorkspace } from "@/features/sessions/components/SessionInspectorWorkspace";
import type { WorkspaceHandle } from "@/features/sessions/components/SessionInspectorWorkspace";
import type {
  RequestInspectorTab,
  ResponseInspectorTab,
} from "@/features/sessions/components/session-inspector.helpers";
import type { EncryptedTunnelGroup } from "@/features/sessions/encrypted-tunnels.helpers";
import type { SessionSortOrder } from "../session-containers.helpers";
import type {
  SessionHostGroup,
  SessionPathBranch,
} from "@/features/sessions/session-explorer.helpers";

type SessionsWorkspacePanelProps = {
  activeContainerId: string;
  containerTabs: Array<{
    id: string;
    labelNumber: number;
  }>;
  detailErrorMessage: string | undefined;
  encryptedGroups: EncryptedTunnelGroup[];
  errorMessage: string | undefined;
  expandedHosts: string[];
  explorerWidth: number;
  focusedHosts: ReadonlySet<string>;
  groups: SessionHostGroup[];
  ignoredHosts: ReadonlySet<string>;
  inspectorSplitRatio: number;
  isDetailLoading: boolean;
  isLoading: boolean;
  multiSelectedSessionIds: ReadonlySet<string>;
  onAddContainer: () => void;
  onCloseContainer: (containerId: string) => void;
  onClearMultiSelection: () => void;
  onContextMenuFolder: (node: SessionPathBranch, event: React.MouseEvent) => void;
  onContextMenuHost: (host: string, event: React.MouseEvent) => void;
  onContextMenuEncryptedTunnel: (group: EncryptedTunnelGroup, event: React.MouseEvent) => void;
  onContextMenuSession: (session: SessionSummary, event: React.MouseEvent) => void;
  onCopyCurl: (() => void) | undefined;
  onCopyUrl: (() => void) | undefined;
  onDeleteSelected: () => void;
  onDisableThrottledOnly: () => void;
  onExportSelected: () => void;
  onInspectorResizeStart: (event: ReactPointerEvent<HTMLDivElement>) => void;
  onRepeat: (() => void) | undefined;
  onRequestCollapsedChange: (collapsed: boolean) => void;
  onRequestTabChange: (tab: RequestInspectorTab) => void;
  onResizeStart: (event: ReactPointerEvent<HTMLDivElement>) => void;
  onResponseTabChange: (tab: ResponseInspectorTab) => void;
  onSaveSelectedResponses: () => void;
  onSearchValueChange: (value: string) => void;
  onSortChange: (sort: SessionSortOrder) => void;
  sort: SessionSortOrder;
  onSelectContainer: (containerId: string) => void;
  onSelectSession: (sessionId: string, options?: { additive?: boolean; range?: boolean }) => void;
  onSelectEncryptedTunnel: (groupKey: string) => void;
  onStopIgnoringHost: (host: string) => void;
  onToggleHost: (host: string) => void;
  onUnfocusHost: (host: string) => void;
  requestCollapsed: boolean;
  requestTab: RequestInspectorTab;
  responseTab: ResponseInspectorTab;
  searchValue: string;
  sessionSelectionNonce: number;
  runtimeErrorMessage: string | undefined;
  selectedSession: SessionSummary | undefined;
  selectedSessionDetail: SessionDetail | undefined;
  selectedSessionId: string | undefined;
  selectedEncryptedTunnelGroup: EncryptedTunnelGroup | undefined;
  selectedEncryptedTunnelKey: string | undefined;
  showOnlyThrottled: boolean;
  visibleSessionOrder: string[];
  workspaceRef: RefObject<WorkspaceHandle | null>;
};

export function SessionsWorkspacePanel({
  activeContainerId,
  containerTabs,
  detailErrorMessage,
  encryptedGroups,
  errorMessage,
  expandedHosts,
  explorerWidth,
  focusedHosts,
  groups,
  ignoredHosts,
  inspectorSplitRatio,
  isDetailLoading,
  isLoading,
  multiSelectedSessionIds,
  onAddContainer,
  onCloseContainer,
  onClearMultiSelection,
  onContextMenuFolder,
  onContextMenuHost,
  onContextMenuEncryptedTunnel,
  onContextMenuSession,
  onCopyCurl,
  onCopyUrl,
  onDeleteSelected,
  onDisableThrottledOnly,
  onExportSelected,
  onInspectorResizeStart,
  onRepeat,
  onRequestCollapsedChange,
  onRequestTabChange,
  onResizeStart,
  onResponseTabChange,
  onSaveSelectedResponses,
  onSearchValueChange,
  onSortChange,
  sort,
  onSelectContainer,
  onSelectSession,
  onSelectEncryptedTunnel,
  onStopIgnoringHost,
  onToggleHost,
  onUnfocusHost,
  requestCollapsed,
  requestTab,
  responseTab,
  searchValue,
  sessionSelectionNonce,
  runtimeErrorMessage,
  selectedSession,
  selectedSessionDetail,
  selectedEncryptedTunnelGroup,
  selectedEncryptedTunnelKey,
  selectedSessionId,
  showOnlyThrottled,
  visibleSessionOrder,
  workspaceRef,
}: SessionsWorkspacePanelProps) {
  return (
    <Stack spacing={0.375} sx={{ height: "100%", minHeight: 0 }}>
      {runtimeErrorMessage ? <Alert severity="error">{runtimeErrorMessage}</Alert> : null}

      <Paper
        elevation={0}
        sx={(theme) => ({
          bgcolor: alpha(
            theme.palette.background.paper,
            theme.palette.mode === "dark" ? 0.94 : 0.98,
          ),
          flex: 1,
          border: "1px solid",
          borderColor: alpha(theme.palette.divider, theme.palette.mode === "dark" ? 0.78 : 0.92),
          borderRadius: 1.25,
          boxShadow:
            theme.palette.mode === "dark"
              ? "0 16px 44px rgba(0, 0, 0, 0.28)"
              : "0 16px 40px rgba(15, 23, 42, 0.08)",
          display: "flex",
          flexDirection: "column",
          minHeight: 0,
          overflow: "hidden",
        })}
        variant="outlined"
      >
        <Box
          sx={{
            display: "grid",
            flex: 1,
            gap: 0,
            gridTemplateColumns: {
              lg: `${explorerWidth}px 1px minmax(0, 1fr)`,
              xs: "1fr",
            },
            minHeight: 0,
          }}
        >
          <Box
            sx={{
              display: "flex",
              flexDirection: "column",
              minHeight: 0,
              minWidth: 0,
              overflow: "hidden",
            }}
          >
            <SessionContainerTabs
              containers={containerTabs.map((container) => ({
                ...container,
                isActive: container.id === activeContainerId,
              }))}
              onAddContainer={onAddContainer}
              onCloseContainer={onCloseContainer}
              onSelectContainer={onSelectContainer}
            />

            <SessionExplorerPane
              encryptedGroups={encryptedGroups}
              errorMessage={errorMessage}
              expandedHosts={expandedHosts}
              focusedHosts={focusedHosts}
              groups={groups}
              ignoredHosts={ignoredHosts}
              isLoading={isLoading}
              multiSelectedSessionIds={multiSelectedSessionIds}
              onClearMultiSelection={onClearMultiSelection}
              onDisableThrottledOnly={onDisableThrottledOnly}
              onDeleteSelected={onDeleteSelected}
              onExportSelected={onExportSelected}
              onContextMenuFolder={onContextMenuFolder}
              onContextMenuHost={onContextMenuHost}
              onContextMenuEncryptedTunnel={onContextMenuEncryptedTunnel}
              onContextMenuSession={onContextMenuSession}
              onSaveSelectedResponses={onSaveSelectedResponses}
              onSelectSession={onSelectSession}
              onSelectEncryptedTunnel={onSelectEncryptedTunnel}
              onSearchValueChange={onSearchValueChange}
              onSortChange={onSortChange}
              sort={sort}
              onStopIgnoringHost={onStopIgnoringHost}
              onToggleHost={onToggleHost}
              onUnfocusHost={onUnfocusHost}
              searchValue={searchValue}
              selectedSessionId={selectedSessionId}
              selectedEncryptedTunnelKey={selectedEncryptedTunnelKey}
              showOnlyThrottled={showOnlyThrottled}
              visibleSessionOrder={visibleSessionOrder}
            />
          </Box>

          <Box
            aria-hidden
            onPointerDown={onResizeStart}
            sx={{
              alignItems: "center",
              cursor: "col-resize",
              display: { lg: "flex", xs: "none" },
              justifyContent: "center",
              minHeight: 0,
              position: "relative",
              touchAction: "none",
              userSelect: "none",
              "&::before": {
                bgcolor: (theme) =>
                  alpha(theme.palette.divider, theme.palette.mode === "dark" ? 0.46 : 0.62),
                content: '""',
                height: "100%",
                opacity: 1,
                transition: "background-color 120ms ease, opacity 120ms ease",
                width: 1,
              },
              "&::after": {
                content: '""',
                inset: "0 -3px",
                position: "absolute",
              },
              "&:hover::before": {
                bgcolor: "primary.main",
                opacity: 1,
              },
            }}
          />

          {selectedEncryptedTunnelGroup ? (
            <EncryptedTunnelOverview group={selectedEncryptedTunnelGroup} />
          ) : (
            <SessionInspectorWorkspace
              ref={workspaceRef}
              detailErrorMessage={detailErrorMessage}
              inspectorSplitRatio={inspectorSplitRatio}
              isDetailLoading={isDetailLoading}
              onCopyCurl={onCopyCurl}
              onCopyUrl={onCopyUrl}
              onInspectorResizeStart={onInspectorResizeStart}
              onRepeat={onRepeat}
              onRequestCollapsedChange={onRequestCollapsedChange}
              onRequestTabChange={onRequestTabChange}
              onResponseTabChange={onResponseTabChange}
              requestCollapsed={requestCollapsed}
              requestTab={requestTab}
              responseTab={responseTab}
              sessionSelectionNonce={sessionSelectionNonce}
              selectedSessionDetail={selectedSessionDetail}
              selectedSession={selectedSession}
            />
          )}
        </Box>
      </Paper>
    </Stack>
  );
}
