import { getCurrentWindow } from "@tauri-apps/api/window";
import { Alert, Box, Button, Snackbar } from "@mui/material";
import type { ReactNode } from "react";
import { useEffect, useState } from "react";
import { Outlet, useLocation, useNavigate } from "react-router-dom";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { AppShellActivityBar } from "@/components/layout/AppShellActivityBar";
import { AndroidAdbDevicePickerDialog } from "@/components/layout/AndroidAdbDevicePickerDialog";
import { AppShellDialogs } from "@/components/layout/AppShellDialogs";
import { AppShellStatusBar } from "@/components/layout/AppShellStatusBar";
import type { AdbProxyAction } from "@/components/layout/hooks/use-adb-actions";
import {
  AppShellTopControls,
  NON_MACOS_TOP_CONTROLS_HEIGHT,
} from "@/components/layout/AppShellTopControls";
import {
  useAdbActions,
  useAgentControlEvents,
  useAutomationEvents,
  useMenuActions,
  useProxyLifecycle,
  useSystemProxyWarning,
  useWindowControls,
  useZoomControl,
} from "@/components/layout/hooks";
import { getErrorMessage, isMacPlatform, isTauriRuntime } from "@/components/layout/hooks/helpers";
import { ConfirmDialog } from "@/components/shared/ConfirmDialog";
import { AgentGrantApprovalHost } from "@/features/agent-access/AgentGrantApprovalHost";
import { useBreakpointEvents } from "@/features/breakpoints/use-breakpoint-events";
import { useBreakpointStore } from "@/features/breakpoints/breakpoint.store";
import { BreakpointInterceptPanel } from "@/features/breakpoints/components/BreakpointInterceptPanel";
import { useClearSessions } from "@/features/proxy-status/use-proxy-status";
import { SetupWizard } from "@/features/setup-wizard/SetupWizard";
import { useI18n } from "@/i18n";
import { useSessionEvents } from "@/features/sessions/use-session-events";
import { useNotificationStore } from "@/services/notification.store";
import { UpdateDialog } from "@/features/updater/UpdateDialog";
import { checkForUpdateAndStore } from "@/features/updater/update-status";
import { showLogFile } from "@/services/commands";

const MACOS_TITLEBAR_HEIGHT = 38;

export function AppShell() {
  const { locale, t } = useI18n();
  const location = useLocation();
  const navigate = useNavigate();
  const isSessionsWorkspace = location.pathname === "/";
  const isCompactWorkspace =
    isSessionsWorkspace ||
    location.pathname === "/compose" ||
    location.pathname === "/collections" ||
    location.pathname === "/compare" ||
    location.pathname === "/rules" ||
    location.pathname === "/throttling" ||
    location.pathname === "/certificates";
  useBreakpointEvents();
  useAgentControlEvents();
  useAutomationEvents();
  useSessionEvents();
  useSystemProxyWarning();
  const pendingBreakpointCount = useBreakpointStore((s) => s.pendingHits.length);

  // --- Snackbar message shared across hooks ---
  const [menuSnackbarMessage, setMenuSnackbarMessage] = useState<string | null>(null);

  // --- Clear-all-sessions confirmation (menu entry) ---
  const [clearSessionsConfirmOpen, setClearSessionsConfirmOpen] = useState(false);
  const [clearSessionsDontAskAgain, setClearSessionsDontAskAgain] = useState(false);
  const skipClearSessionsConfirm = useAppPreferencesStore((s) => s.skipClearSessionsConfirm);
  const setSkipClearSessionsConfirm = useAppPreferencesStore((s) => s.setSkipClearSessionsConfirm);
  const clearSessionsMutation = useClearSessions();

  function handleConfirmClearAllSessions() {
    clearSessionsMutation.mutate(undefined, {
      onSuccess: () => setMenuSnackbarMessage(t("sessionsPage.clearSessionsDone")),
      onError: (error) =>
        setMenuSnackbarMessage(getErrorMessage(error, t("common.errors.generic"))),
    });
  }

  // Session data is re-capturable, so users may opt out of the confirm dialog
  // (persisted preference, re-enablable in Settings). See UI_GUIDELINES §11.4.
  function requestClearAllSessions() {
    if (skipClearSessionsConfirm) {
      handleConfirmClearAllSessions();
      return;
    }
    setClearSessionsDontAskAgain(false);
    setClearSessionsConfirmOpen(true);
  }

  // --- Global notification queue (fed by reportCommandFailure etc.) ---
  const notificationQueue = useNotificationStore((s) => s.queue);
  const shiftNotification = useNotificationStore((s) => s.shift);
  const activeNotification = notificationQueue[0] ?? null;
  const snackbarMessage = menuSnackbarMessage ?? activeNotification?.message ?? null;
  const snackbarSeverity = menuSnackbarMessage ? "info" : (activeNotification?.severity ?? "info");

  // --- Proxy lifecycle ---
  const {
    proxyStatus,
    certificateStatus,
    port,
    isProxyBusy,
    isBusy,
    workspaceConfigUnavailable,
    systemProxyActionDisabled,
    portDialogOpen,
    portDraft,
    portDialogError,
    setPortDialogOpen,
    setPortDraft,
    setPortDialogError,
    openPortDialog,
    portInUse,
    occupant,
    occupantLoading,
    killConfirmOpen,
    setKillConfirmOpen,
    handleKillAndRestart,
    isKilling,
    handleStartProxy,
    handleStopProxy,
    handlePortApply,
    handleSystemProxyToggle,
  } = useProxyLifecycle({ onSnackbarMessage: setMenuSnackbarMessage });

  // --- ADB actions ---
  const [adbPickerOpen, setAdbPickerOpen] = useState(false);
  const [adbPickerAction, setAdbPickerAction] = useState<AdbProxyAction | null>(null);
  const { adbMenuActionPending, handleAdbSetProxy, handleAdbClearProxy, handleAdbProxyForDevice } =
    useAdbActions({
      port,
      proxyStatus,
      onMultipleDevices: (action) => {
        setAdbPickerAction(action);
        setAdbPickerOpen(true);
      },
      onSnackbarMessage: setMenuSnackbarMessage,
    });

  function handleAdbPickerCancel() {
    setAdbPickerOpen(false);
    setAdbPickerAction(null);
  }

  async function handleAdbPickerConfirm(deviceSerial: string) {
    if (!adbPickerAction) return;
    const succeeded = await handleAdbProxyForDevice(adbPickerAction, deviceSerial);
    if (succeeded) {
      setAdbPickerOpen(false);
      setAdbPickerAction(null);
    }
  }

  // --- Window controls ---
  const { runWindowCommand } = useWindowControls();

  // --- Menu actions ---
  const { handleMenuCommand } = useMenuActions({
    navigate,
    proxyStatus,
    handleStartProxy,
    handleStopProxy,
    handleSystemProxyToggle,
    handleAdbSetProxy,
    handleAdbClearProxy,
    runWindowCommand,
    onSnackbarMessage: setMenuSnackbarMessage,
    onRequestClearAllSessions: requestClearAllSessions,
  });

  // --- Zoom control ---
  useZoomControl();

  // --- Header actions (injected by child pages via Outlet context) ---
  const [headerActions, setHeaderActions] = useState<ReactNode | null>(null);

  // --- Platform layout ---
  const macosTitlebarEnabled = isTauriRuntime() && isMacPlatform();
  const topInset = macosTitlebarEnabled ? MACOS_TITLEBAR_HEIGHT : 0;
  const mainTopOffset = macosTitlebarEnabled ? topInset : NON_MACOS_TOP_CONTROLS_HEIGHT;
  const activityBarTopOffset = mainTopOffset;

  useEffect(() => {
    if (!macosTitlebarEnabled) {
      return;
    }

    void getCurrentWindow()
      .setTitleBarStyle("overlay")
      .catch(() => {
        // Keep the default title bar if the platform does not accept overlay mode.
      });
  }, [macosTitlebarEnabled]);

  useEffect(() => {
    void checkForUpdateAndStore();
  }, []);

  return (
    <Box
      sx={(theme) => ({
        bgcolor: "background.default",
        display: "flex",
        height: "100vh",
        overflow: "hidden",
        position: "relative",
        backgroundImage:
          theme.palette.mode === "dark"
            ? "linear-gradient(180deg, rgba(96, 165, 250, 0.06), rgba(13, 17, 23, 0) 220px)"
            : "linear-gradient(180deg, rgba(37, 99, 235, 0.045), rgba(244, 247, 251, 0) 220px)",
      })}
    >
      <AppShellTopControls
        headerActions={headerActions}
        isProxyBusy={isProxyBusy}
        workspaceConfigUnavailable={workspaceConfigUnavailable}
        macosTitlebarEnabled={macosTitlebarEnabled}
        onMenuAction={handleMenuCommand}
        onStartProxy={() => {
          void handleStartProxy();
        }}
        onStopProxy={() => {
          void handleStopProxy();
        }}
        onSystemProxyToggle={() => {
          void handleSystemProxyToggle();
        }}
        proxyRunning={proxyStatus?.running ?? false}
        recordingStartedAt={proxyStatus?.startedAt}
        showControls={isSessionsWorkspace}
        startProxyLabel={
          certificateStatus?.trusted
            ? t("common.actions.startHttpsProxy")
            : t("common.actions.startProxy")
        }
        stopProxyLabel={t("common.actions.stopProxy")}
        systemProxyActionDisabled={systemProxyActionDisabled}
        systemProxyEnabled={proxyStatus?.systemProxyEnabled ?? false}
        systemProxyOffLabel={t("appShell.stopSystemProxyAction")}
        systemProxyOnLabel={t("appShell.startSystemProxyAction")}
      />

      <AppShellActivityBar
        locationPathname={location.pathname}
        pendingBreakpointCount={pendingBreakpointCount}
        topLayoutHeight={activityBarTopOffset}
      />

      <Box
        component="main"
        sx={{
          display: "flex",
          flex: 1,
          flexDirection: "column",
          mt: `${mainTopOffset}px`,
          minHeight: 0,
          minWidth: 0,
          overflow: "hidden",
          position: "relative",
        }}
      >
        <Box
          sx={{
            flex: 1,
            minHeight: 0,
            overflow: "auto",
            p: isCompactWorkspace ? 1 : 2,
          }}
        >
          <Outlet context={{ setHeaderActions }} />
        </Box>

        <Box
          sx={{
            position: "absolute",
            right: 0,
            top: 0,
            height: "calc(100% - 40px)",
            width: {
              xs: "100%",
              sm: "min(100%, 640px)",
              lg: "calc(100% - 420px)",
            },
            maxWidth: "100%",
            zIndex: (theme) => theme.zIndex.drawer,
            transition: "transform 300ms ease",
            transform: pendingBreakpointCount > 0 ? "translateX(0)" : "translateX(100%)",
            pointerEvents: pendingBreakpointCount > 0 ? "auto" : "none",
          }}
        >
          {pendingBreakpointCount > 0 && <BreakpointInterceptPanel />}
        </Box>

        <AppShellStatusBar
          certificateStatus={certificateStatus}
          locale={locale}
          onCertificatesClick={() => navigate("/certificates")}
          onPortClick={openPortDialog}
          onRulesClick={() => navigate("/rules")}
          onSystemProxyToggle={() => {
            void handleSystemProxyToggle();
          }}
          onSystemProxyWarningClick={() => navigate("/settings")}
          pendingBreakpointCount={pendingBreakpointCount}
          port={port}
          proxyStatus={proxyStatus}
        />
      </Box>

      <AndroidAdbDevicePickerDialog
        open={adbPickerOpen}
        action={adbPickerAction}
        pending={adbMenuActionPending}
        onCancel={handleAdbPickerCancel}
        onConfirm={(deviceSerial) => {
          void handleAdbPickerConfirm(deviceSerial);
        }}
      />

      <AgentGrantApprovalHost />

      <AppShellDialogs
        isBusy={isBusy}
        isRunning={proxyStatus?.running ?? false}
        onClosePortDialog={() => setPortDialogOpen(false)}
        onPortApply={handlePortApply}
        onPortDraftChange={(value) => {
          setPortDraft(value);
          if (portDialogError) {
            setPortDialogError(null);
          }
        }}
        portDialogError={portDialogError}
        portDialogOpen={portDialogOpen}
        portDraft={portDraft}
        portInUse={portInUse}
        occupant={occupant}
        occupantLoading={occupantLoading}
        killConfirmOpen={killConfirmOpen}
        onOpenKillConfirm={() => setKillConfirmOpen(true)}
        onCloseKillConfirm={() => setKillConfirmOpen(false)}
        onKillAndRestart={() => {
          void handleKillAndRestart();
        }}
        isKilling={isKilling}
      />

      <SetupWizard />

      <UpdateDialog />

      <ConfirmDialog
        open={clearSessionsConfirmOpen}
        title={t("sessionsPage.clearSessionsTitle")}
        message={t("sessionsPage.clearSessionsConfirm")}
        confirmLabel={t("common.actions.clearSessions")}
        dontAskAgainLabel={t("sessionsPage.clearSessionsDontAskAgain")}
        dontAskAgainChecked={clearSessionsDontAskAgain}
        onDontAskAgainChange={setClearSessionsDontAskAgain}
        onConfirm={() => {
          if (clearSessionsDontAskAgain) {
            setSkipClearSessionsConfirm(true);
          }
          setClearSessionsConfirmOpen(false);
          handleConfirmClearAllSessions();
        }}
        onCancel={() => setClearSessionsConfirmOpen(false)}
        isConfirming={clearSessionsMutation.isPending}
      />

      <Snackbar
        key={menuSnackbarMessage ?? activeNotification?.id ?? "snackbar"}
        autoHideDuration={4000}
        anchorOrigin={{ vertical: "bottom", horizontal: "right" }}
        onClose={() => {
          if (menuSnackbarMessage !== null) {
            setMenuSnackbarMessage(null);
          } else if (activeNotification !== null) {
            shiftNotification();
          }
        }}
        open={snackbarMessage !== null}
        sx={{ mb: 4 }}
      >
        <Alert
          action={
            snackbarSeverity === "error" ? (
              <Button
                color="inherit"
                onClick={() => {
                  void showLogFile().catch((error) => {
                    setMenuSnackbarMessage(getErrorMessage(error, t("common.errors.unexpected")));
                  });
                }}
                size="small"
              >
                {t("appShell.viewLogsAction")}
              </Button>
            ) : undefined
          }
          onClose={() => {
            if (menuSnackbarMessage !== null) {
              setMenuSnackbarMessage(null);
            } else if (activeNotification !== null) {
              shiftNotification();
            }
          }}
          severity={snackbarSeverity}
          sx={{
            alignItems: "center",
            boxShadow: 3,
            maxWidth: 520,
          }}
        >
          {snackbarMessage}
        </Alert>
      </Snackbar>
    </Box>
  );
}
