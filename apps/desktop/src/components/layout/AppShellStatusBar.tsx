import FiberManualRecordRoundedIcon from "@mui/icons-material/FiberManualRecordRounded";
import LanguageRoundedIcon from "@mui/icons-material/LanguageRounded";
import LockRoundedIcon from "@mui/icons-material/LockRounded";
import PauseCircleRoundedIcon from "@mui/icons-material/PauseCircleRounded";
import SettingsEthernetRoundedIcon from "@mui/icons-material/SettingsEthernetRounded";
import WarningAmberRoundedIcon from "@mui/icons-material/WarningAmberRounded";
import { Box, ButtonBase, Divider, Stack, Tooltip, Typography } from "@mui/material";
import type { CertificateStatus, ProxyStatus } from "@aiproxy/shared-types";
import type { ReactNode } from "react";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { computeSetupProgress } from "@/features/certificate-center/setup-progress.helpers";
import { useI18n } from "@/i18n";
import { defaultAppFontSize, fontFamilies } from "@/themes/fonts";

type StatusItemProps = {
  active?: boolean;
  icon?: ReactNode;
  /** Optional theme color override for the icon (e.g. "warning.main"). */
  iconColor?: string | undefined;
  label: string;
  monospaced?: boolean;
  onClick?: () => void;
  title?: string;
};

type AppShellStatusBarProps = {
  certificateStatus: CertificateStatus | undefined;
  locale: string;
  onCertificatesClick: () => void;
  onPortClick: () => void;
  onRulesClick: () => void;
  onSystemProxyToggle: () => void;
  onSystemProxyWarningClick: () => void;
  pendingBreakpointCount: number;
  port: number;
  proxyStatus: ProxyStatus | undefined;
};

function StatusSeparator() {
  return (
    <Box
      sx={{
        alignSelf: "center",
        bgcolor: "divider",
        flexShrink: 0,
        height: 16,
        opacity: 0.8,
        width: "1px",
      }}
    />
  );
}

function StatusItem({
  active = true,
  icon,
  iconColor,
  label,
  monospaced = false,
  onClick,
  title,
}: StatusItemProps) {
  const getStatusFontSize = (themeFontSize: number) =>
    `${(themeFontSize / defaultAppFontSize) * 12}px`;
  const content = (
    <Stack
      direction="row"
      spacing={0.625}
      sx={{
        alignItems: "center",
        color: active ? "text.primary" : "text.secondary",
        borderRadius: 0.75,
        minHeight: 24,
        minWidth: 0,
        px: 1,
        py: 0.25,
        whiteSpace: "nowrap",
      }}
    >
      {icon ? (
        <Box
          sx={{
            alignItems: "center",
            color: iconColor ?? (active ? "primary.main" : "text.disabled"),
            display: "flex",
            flexShrink: 0,
            "& > svg": {
              fontSize: 15,
            },
          }}
        >
          {icon}
        </Box>
      ) : null}
      <Typography
        sx={(theme) => ({
          fontFamily: monospaced ? fontFamilies.mono : "inherit",
          fontSize: getStatusFontSize(theme.typography.fontSize),
          fontVariantNumeric: "tabular-nums",
          fontWeight: 500,
          minWidth: 0,
          overflow: "hidden",
          textOverflow: "ellipsis",
        })}
      >
        {label}
      </Typography>
    </Stack>
  );

  if (!onClick) {
    return content;
  }

  const interactiveNode = (
    <ButtonBase
      onClick={onClick}
      sx={{
        borderRadius: 0.75,
        display: "block",
        flexShrink: 0,
        textAlign: "left",
        transition: "background-color 140ms ease, color 140ms ease",
        "&:hover": {
          bgcolor: "action.hover",
        },
        "&:focus-visible": {
          outline: "2px solid",
          outlineColor: "primary.main",
          outlineOffset: 1,
        },
      }}
    >
      {content}
    </ButtonBase>
  );

  return title ? (
    <Tooltip arrow title={title}>
      {interactiveNode}
    </Tooltip>
  ) : (
    interactiveNode
  );
}

export function AppShellStatusBar({
  certificateStatus,
  locale,
  onCertificatesClick,
  onPortClick,
  onRulesClick,
  onSystemProxyToggle,
  onSystemProxyWarningClick,
  pendingBreakpointCount,
  port,
  proxyStatus,
}: AppShellStatusBarProps) {
  const { t } = useI18n();
  // Use the same state model as the checklist/wizard so the cert chip stays in
  // lockstep — including SSL decryption and the manual-proxy acknowledgement,
  // which the previous inline logic ignored.
  const manualProxyAcknowledgedFor = useAppPreferencesStore(
    (state) => state.manualProxyAcknowledgedFor,
  );
  const setupProgress = computeSetupProgress(
    certificateStatus,
    proxyStatus,
    manualProxyAcknowledgedFor,
  );
  const certStageLabel = !setupProgress.certGenerated
    ? t("appShell.certStage.notInstalled")
    : setupProgress.trustCheckFailed
      ? t("appShell.certStage.trustCheckFailed")
      : !setupProgress.certTrusted
        ? t("appShell.certStage.installedNotTrusted")
        : !setupProgress.proxyRunning
          ? t("appShell.certStage.trustedProxyDown")
          : !setupProgress.sslEnabled
            ? t("appShell.certStage.trustedEnableSsl")
            : !setupProgress.proxySatisfied
              ? t("appShell.certStage.trustedNoRouting")
              : t("appShell.certStage.ready");
  const captureReady = setupProgress.captureReady;
  // Recording with the system proxy off captures only traffic explicitly
  // routed to the proxy port — surface that gap as a warning so "Recording"
  // is not mistaken for full-device capture.
  const systemProxyRoutingGap =
    (proxyStatus?.running ?? false) && !(proxyStatus?.systemProxyEnabled ?? false);

  return (
    <>
      <Divider />
      <Stack
        direction="row"
        spacing={0.5}
        sx={{
          alignItems: "center",
          bgcolor: "background.paper",
          flexShrink: 0,
          minHeight: 32,
          overflowX: "auto",
          px: 1,
          py: 0.375,
          whiteSpace: "nowrap",
        }}
      >
        <StatusItem
          active={proxyStatus?.running ?? false}
          icon={<FiberManualRecordRoundedIcon />}
          iconColor={proxyStatus?.running ? "error.main" : undefined}
          label={proxyStatus?.running ? t("common.states.recording") : t("common.states.idle")}
        />

        <StatusSeparator />

        <StatusItem
          icon={<SettingsEthernetRoundedIcon />}
          label={t("appShell.portStatus", { port })}
          monospaced
          onClick={onPortClick}
          title={t("appShell.changePortTitle")}
        />

        <StatusSeparator />

        <StatusItem
          active={proxyStatus?.systemProxyEnabled ?? false}
          icon={<LanguageRoundedIcon />}
          iconColor={
            systemProxyRoutingGap
              ? "warning.main"
              : proxyStatus?.systemProxyEnabled
                ? "success.main"
                : undefined
          }
          label={
            proxyStatus?.systemProxyEnabled
              ? t("appShell.systemProxyOn")
              : t("appShell.systemProxyOff")
          }
          onClick={onSystemProxyToggle}
          title={
            proxyStatus?.systemProxyEnabled
              ? t("appShell.statusDisableSystemProxy")
              : systemProxyRoutingGap
                ? t("appShell.systemProxyOffWhileRecording", { port })
                : proxyStatus?.running
                  ? t("appShell.statusEnableSystemProxy")
                  : t("appShell.startProxyBeforeSystemProxy")
          }
        />

        <StatusSeparator />

        <StatusItem
          active={captureReady}
          icon={<LockRoundedIcon />}
          iconColor={
            setupProgress.trustCheckFailed
              ? "warning.main"
              : captureReady
                ? "success.main"
                : undefined
          }
          label={certStageLabel}
          onClick={onCertificatesClick}
          title={
            setupProgress.trustCheckFailed
              ? t("certificatesPage.trustCheckFailedDetail", {
                  error: setupProgress.trustError ?? t("common.states.unknown"),
                })
              : t("appShell.openCertificatesPage")
          }
        />

        {/* Failed system-proxy recovery leaves the OS pointed at a dead port —
            effectively offline until addressed. That warning used to live only
            on the settings page; surface it globally with the reason in the
            tooltip and a jump to settings. */}
        {proxyStatus?.systemProxyRecoveryWarning && (
          <>
            <StatusSeparator />
            <StatusItem
              active
              icon={<WarningAmberRoundedIcon />}
              iconColor="warning.main"
              label={t("appShell.systemProxyRecoveryWarning")}
              onClick={onSystemProxyWarningClick}
              title={proxyStatus.systemProxyRecoveryWarning}
            />
          </>
        )}

        {pendingBreakpointCount > 0 && (
          <>
            <StatusSeparator />
            <StatusItem
              active
              icon={<PauseCircleRoundedIcon />}
              label={t("appShell.breakpointsPending", {
                count: pendingBreakpointCount,
                suffix: locale === "en" && pendingBreakpointCount > 1 ? "s" : "",
              })}
              onClick={onRulesClick}
              title={t("appShell.breakpointsPendingTitle")}
            />
          </>
        )}
      </Stack>
    </>
  );
}
