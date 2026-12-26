import LanguageRoundedIcon from "@mui/icons-material/LanguageRounded";
import PlayArrowRoundedIcon from "@mui/icons-material/PlayArrowRounded";
import StopRoundedIcon from "@mui/icons-material/StopRounded";
import { Box, Stack } from "@mui/material";
import type { ReactNode } from "react";

import {
  AppShellWindowsMenuBar,
  WINDOWS_TOP_CONTROLS_HEIGHT,
} from "@/components/layout/AppShellWindowsMenuBar";
import { TopBarActionButton } from "@/components/shared/TopBarActionButton";
import { RecordingDurationIndicator } from "@/components/layout/RecordingDurationIndicator";
import { UpdateAvailableButton } from "@/features/updater/UpdateAvailableButton";

const TOP_CONTROLS_VERTICAL_OFFSET = 2;
const MACOS_WINDOW_CONTROLS_SAFE_WIDTH = 112;

type AppShellTopControlsProps = {
  headerActions: ReactNode | null;
  isProxyBusy: boolean;
  macosTitlebarEnabled: boolean;
  onStartProxy: () => void;
  onStopProxy: () => void;
  onMenuAction: (menuId: string) => void;
  onSystemProxyToggle: () => void;
  proxyRunning: boolean;
  /** RFC3339 start timestamp used by the recording-duration indicator. */
  recordingStartedAt?: string | undefined;
  /**
   * Render the centered proxy/session controls. Only the Sessions workspace
   * owns this row; other routes keep a clean menu bar and use the Proxy menu or
   * the status bar instead.
   */
  showControls?: boolean;
  startProxyLabel: string;
  stopProxyLabel: string;
  systemProxyActionDisabled: boolean;
  systemProxyEnabled: boolean;
  systemProxyOffLabel: string;
  systemProxyOnLabel: string;
  workspaceConfigUnavailable?: boolean;
};

export function AppShellTopControls({
  headerActions,
  isProxyBusy,
  macosTitlebarEnabled,
  onStartProxy,
  onStopProxy,
  onMenuAction,
  onSystemProxyToggle,
  proxyRunning,
  recordingStartedAt,
  showControls = true,
  startProxyLabel,
  stopProxyLabel,
  systemProxyActionDisabled,
  systemProxyEnabled,
  systemProxyOffLabel,
  systemProxyOnLabel,
  workspaceConfigUnavailable = false,
}: AppShellTopControlsProps) {
  function renderControls(variant: "floating" | "commandBar") {
    if (!showControls) {
      return null;
    }

    return (
      <Stack
        direction="row"
        spacing={0.75}
        sx={{
          alignItems: "center",
          justifyContent: "center",
          flexWrap: "wrap",
          rowGap: 0.5,
          ...(variant === "floating" && {
            bgcolor: "background.paper",
            border: 1,
            borderColor: "divider",
            borderRadius: 999,
            px: 0.5,
            py: 0.25,
          }),
        }}
      >
        {proxyRunning ? (
          <TopBarActionButton
            disabled={isProxyBusy}
            icon={<StopRoundedIcon />}
            label={stopProxyLabel}
            onClick={onStopProxy}
            size="medium"
            tone="error"
            variant="filled"
          />
        ) : (
          <TopBarActionButton
            disabled={isProxyBusy || workspaceConfigUnavailable}
            icon={<PlayArrowRoundedIcon />}
            label={startProxyLabel}
            onClick={onStartProxy}
            size="medium"
            tone="primary"
            variant="filled"
          />
        )}
        {proxyRunning && recordingStartedAt ? (
          <RecordingDurationIndicator startedAt={recordingStartedAt} />
        ) : null}
        <TopBarActionButton
          ariaPressed={systemProxyEnabled}
          disabled={systemProxyActionDisabled}
          icon={<LanguageRoundedIcon />}
          label={systemProxyEnabled ? systemProxyOffLabel : systemProxyOnLabel}
          onClick={onSystemProxyToggle}
          tone={systemProxyEnabled ? "success" : "default"}
          variant={systemProxyEnabled ? "filled" : "outlined"}
        />
        {headerActions}
      </Stack>
    );
  }

  if (macosTitlebarEnabled) {
    return (
      <Box
        sx={{
          bgcolor: "background.default",
          height: 38,
          left: 0,
          position: "fixed",
          right: 0,
          top: 0,
          zIndex: (theme) => theme.zIndex.appBar + 1,
        }}
      >
        <Box
          data-tauri-drag-region
          sx={{
            height: "100%",
            inset: 0,
            position: "absolute",
          }}
        />
        <Box
          sx={{
            alignItems: "center",
            display: "flex",
            height: "100%",
            left: 0,
            justifyContent: "center",
            pointerEvents: "none",
            position: "absolute",
            right: 0,
            transform: `translateY(${TOP_CONTROLS_VERTICAL_OFFSET}px)`,
          }}
        >
          <Box
            sx={{
              display: "flex",
              justifyContent: "center",
              maxWidth: `calc(100vw - ${MACOS_WINDOW_CONTROLS_SAFE_WIDTH * 2}px)`,
              pointerEvents: "auto",
              width: `calc(100vw - ${MACOS_WINDOW_CONTROLS_SAFE_WIDTH * 2}px)`,
            }}
          >
            {renderControls("floating")}
          </Box>
        </Box>
        <Box
          sx={{
            alignItems: "center",
            display: "flex",
            height: "100%",
            pointerEvents: "auto",
            position: "absolute",
            right: MACOS_WINDOW_CONTROLS_SAFE_WIDTH,
            top: 0,
            transform: `translateY(${TOP_CONTROLS_VERTICAL_OFFSET}px)`,
          }}
        >
          <UpdateAvailableButton />
        </Box>
      </Box>
    );
  }

  return (
    <AppShellWindowsMenuBar
      centerControls={renderControls("commandBar")}
      onMenuAction={onMenuAction}
      rightControls={<UpdateAvailableButton />}
    />
  );
}

export const NON_MACOS_TOP_CONTROLS_HEIGHT = WINDOWS_TOP_CONTROLS_HEIGHT;
