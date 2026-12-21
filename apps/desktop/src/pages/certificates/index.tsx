import { useRef, useState } from "react";
import ArrowForwardRoundedIcon from "@mui/icons-material/ArrowForwardRounded";
import PhoneIphoneRoundedIcon from "@mui/icons-material/PhoneIphoneRounded";
import { Alert, AlertTitle, Box, Button, Paper, Stack, Typography } from "@mui/material";
import { alpha } from "@mui/material/styles";
import { useLocation, useSearchParams } from "react-router-dom";
import {
  coerceAppError,
  DEFAULT_PROXY_PORT,
  isTrustRemovalReport,
  type TrustRemovalFailure,
} from "@aiproxy/shared-types";

import {
  useCertificateStatus,
  useGenerateRootCertificate,
  useLaunchCertificateInstaller,
  useRemoveCertificateTrust,
} from "@/features/certificate-center/use-certificate-status";
import { useProxyStatus } from "@/features/proxy-status/use-proxy-status";
import { useI18n, type TranslationKey } from "@/i18n";
import { useNotificationStore } from "@/services/notification.store";
import { ConfirmDialog } from "@/components/shared/ConfirmDialog";
import { fontFamilies } from "@/themes/fonts";

import { CertificateRiskNotes } from "./CertificateRiskNotes";
import {
  CaptureTargetSelector,
  captureTargetPanelId,
  captureTargetTabId,
  type CaptureTarget,
} from "./CaptureTargetSelector";
import { DesktopCertificateTab, DiagnosticsCard } from "./DesktopCertificateTab";
import { PlatformTrustGuide } from "./PlatformTrustGuide";
import { MobileSetupTab } from "./MobileSetupTab";
import type { MobilePlatform } from "./MobilePlatformSetupCard";

// Outcome of a completed (or failed) removal, rendered under the status card.
type RemoveFeedback =
  | { kind: "success" }
  | {
      kind: "partial";
      failed: TrustRemovalFailure[];
      fileRemovalError?: string;
      restartError?: string;
      systemProxyError?: string;
      workspacePersistWarning?: string;
    }
  | { kind: "error"; message: string };

// Manual removal commands for stores where the automated attempt is expected
// to fail without elevation (Windows LocalMachine, macOS system domain /
// System keychain, Linux system anchor dirs + CA store refresh). Store ids
// mirror `tls-manager::trust::trust_store`.
const MANUAL_COMMAND_KEYS: Record<string, TranslationKey> = {
  "windows.localMachineRoot": "certificatesPage.remove.manualCommands.windowsLocalMachine",
  "macos.systemDomain": "certificatesPage.remove.manualCommands.macosSystemDomain",
  "macos.loginKeychain": "certificatesPage.remove.manualCommands.macosLoginKeychain",
  "macos.systemKeychain": "certificatesPage.remove.manualCommands.macosSystemKeychain",
  "linux.anchors": "certificatesPage.remove.manualCommands.linuxAnchors",
  "linux.caStore": "certificatesPage.remove.manualCommands.linuxCaStore",
};

function RemoveFeedbackAlert({
  feedback,
  onDismiss,
}: {
  feedback: RemoveFeedback;
  onDismiss: () => void;
}) {
  const { t } = useI18n();

  if (feedback.kind === "error") {
    return (
      <Alert severity="error" onClose={onDismiss}>
        <AlertTitle>{t("certificatesPage.remove.errorTitle")}</AlertTitle>
        {feedback.message}
      </Alert>
    );
  }

  if (feedback.kind === "partial") {
    return (
      <Alert severity="warning" onClose={onDismiss}>
        <AlertTitle>{t("certificatesPage.remove.partialTitle")}</AlertTitle>
        {feedback.fileRemovalError && (
          <Typography variant="body2">
            {t("certificatesPage.remove.fileErrorHint", { error: feedback.fileRemovalError })}
          </Typography>
        )}
        {feedback.restartError && (
          <Typography variant="body2">
            {t("certificatesPage.remove.restartErrorHint", { error: feedback.restartError })}
          </Typography>
        )}
        {feedback.failed.length > 0 && (
          <Typography variant="body2" sx={{ mb: 1 }}>
            {t("certificatesPage.remove.manualHint")}
          </Typography>
        )}
        {feedback.failed.map((failure) => {
          const commandKey = MANUAL_COMMAND_KEYS[failure.store];
          return (
            <Stack key={failure.store} spacing={0.25} sx={{ mb: 1 }}>
              <Typography variant="body2">
                {t("certificatesPage.remove.storeLabel", {
                  store: failure.store,
                  error: failure.error,
                })}
              </Typography>
              {commandKey && (
                <Typography
                  variant="body2"
                  sx={{
                    color: "text.secondary",
                    fontFamily: fontFamilies.mono,
                    wordBreak: "break-all",
                  }}
                >
                  {t(commandKey)}
                </Typography>
              )}
            </Stack>
          );
        })}
        {feedback.systemProxyError && (
          <Typography variant="body2" sx={{ mt: feedback.failed.length > 0 ? 1 : 0 }}>
            {t("certificatesPage.remove.systemProxyErrorHint", {
              error: feedback.systemProxyError,
            })}
          </Typography>
        )}
        {feedback.workspacePersistWarning && (
          <Typography variant="body2" sx={{ mt: 1 }}>
            {t("certificatesPage.remove.workspacePersistWarningHint", {
              error: feedback.workspacePersistWarning,
            })}
          </Typography>
        )}
      </Alert>
    );
  }

  return (
    <Alert severity="success" onClose={onDismiss}>
      <AlertTitle>{t("certificatesPage.remove.successTitle")}</AlertTitle>
      {t("certificatesPage.remove.successBody")}
    </Alert>
  );
}

function MobileCaptureCallout({ onOpen }: { onOpen: () => void }) {
  const { t } = useI18n();

  return (
    <Stack
      direction={{ xs: "column", sm: "row" }}
      spacing={1.25}
      sx={{
        alignItems: { xs: "flex-start", sm: "center" },
        border: "1px solid",
        borderColor: "divider",
        borderRadius: 1.25,
        px: 1.5,
        py: 1.25,
        bgcolor: (theme) =>
          alpha(theme.palette.primary.main, theme.palette.mode === "dark" ? 0.08 : 0.04),
      }}
    >
      <Stack direction="row" spacing={1} sx={{ flex: 1, minWidth: 0, alignItems: "center" }}>
        <PhoneIphoneRoundedIcon
          aria-hidden
          sx={{ flexShrink: 0, color: "primary.main", fontSize: 20 }}
        />
        <Box sx={{ minWidth: 0 }}>
          <Typography variant="body2" sx={{ fontWeight: 600 }}>
            {t("certificatesPage.targetPicker.mobileCallout.title")}
          </Typography>
          <Typography variant="caption" sx={{ display: "block", color: "text.secondary" }}>
            {t("certificatesPage.targetPicker.mobileCallout.description")}
          </Typography>
        </Box>
      </Stack>
      <Button
        variant="outlined"
        size="small"
        onClick={onOpen}
        endIcon={<ArrowForwardRoundedIcon />}
        sx={{ flexShrink: 0 }}
      >
        {t("certificatesPage.targetPicker.mobileCallout.action")}
      </Button>
    </Stack>
  );
}

export function CertificatesPage() {
  const { t } = useI18n();
  const location = useLocation();
  const [searchParams, setSearchParams] = useSearchParams();
  const { data: status, isLoading, refetch } = useCertificateStatus();
  // P1-27: failures push a localized notification here; the meta opt-out
  // keeps the global MutationCache from raising the same failure twice.
  const generateMutation = useGenerateRootCertificate({
    meta: { suppressGlobalErrorNotification: true },
  });
  const installMutation = useLaunchCertificateInstaller({
    meta: { suppressGlobalErrorNotification: true },
  });
  const removeMutation = useRemoveCertificateTrust();
  const [removeConfirmOpen, setRemoveConfirmOpen] = useState(false);
  const [removeFeedback, setRemoveFeedback] = useState<RemoveFeedback | null>(null);
  const { data: proxyStatus } = useProxyStatus();
  const mobilePlatformRef = useRef<HTMLDivElement | null>(null);

  const requestedTab = searchParams.get("tab");
  const tab: CaptureTarget = requestedTab === "mobile" ? "mobile" : "desktop";
  const requestedPanel = searchParams.get("panel");
  const initialPanel: MobilePlatform | null =
    requestedPanel === "ios" || requestedPanel === "android" || requestedPanel === "harmony"
      ? requestedPanel
      : null;

  // The selected capture target lives in `?tab=` so the mobile flow can be
  // deep-linked (Tools menu, setup wizard, docs) and survives reloads.
  const handleTabChange = (next: CaptureTarget) => {
    if (next === tab) return;
    const nextParams = new URLSearchParams(searchParams);
    if (next === "desktop") {
      nextParams.delete("tab");
    } else {
      nextParams.set("tab", next);
    }
    nextParams.delete("panel");
    setSearchParams(nextParams, { replace: true });
  };

  const handleGenerate = () => {
    setRemoveFeedback(null);
    generateMutation.mutate(
      { forceRegenerate: Boolean(status?.certPath) },
      {
        onSuccess: () => {
          refetch();
        },
        onError: (error) => {
          useNotificationStore
            .getState()
            .push(
              `${t("certificatesPage.actions.generateError")}: ${coerceAppError(error).message}`,
            );
        },
      },
    );
  };

  const handleInstall = () => {
    installMutation.mutate(undefined, {
      onError: (error) => {
        useNotificationStore
          .getState()
          .push(`${t("certificatesPage.actions.installError")}: ${coerceAppError(error).message}`);
      },
    });
  };

  const handleRefresh = () => {
    refetch();
  };

  // A platform deep link is consumed once the user picks a platform in the
  // unified device setup card; drop `panel` so a reload no longer forces it.
  const handleMobilePlatformChange = () => {
    if (!searchParams.has("panel")) {
      return;
    }
    const nextParams = new URLSearchParams(searchParams);
    nextParams.delete("panel");
    setSearchParams(nextParams, { replace: true });
  };

  const handleRequestRemove = () => {
    setRemoveFeedback(null);
    setRemoveConfirmOpen(true);
  };

  // Removal is confirmed in the dialog; the mutation revokes trust, deletes
  // the files and restarts the proxy HTTP-only (see remove_certificate_trust).
  // Either a per-store trust failure or a failed system-proxy hand-back makes
  // the result "partial" — the hand-back failure leaves the machine routed
  // through the now-untrusted proxy, so it must be surfaced, not logged away.
  const handleRemove = () => {
    removeMutation.mutate(undefined, {
      onSuccess: (output) => {
        setRemoveConfirmOpen(false);
        const hasIssues =
          output.trustRemoval.failed.length > 0 ||
          !!output.systemProxyHandbackError ||
          !!output.workspacePersistWarning;
        setRemoveFeedback(
          hasIssues
            ? {
                kind: "partial",
                failed: output.trustRemoval.failed,
                ...(output.systemProxyHandbackError
                  ? { systemProxyError: output.systemProxyHandbackError }
                  : {}),
                ...(output.workspacePersistWarning
                  ? { workspacePersistWarning: output.workspacePersistWarning }
                  : {}),
              }
            : { kind: "success" },
        );
      },
      onError: (error) => {
        setRemoveConfirmOpen(false);
        const { message, details } = coerceAppError(error);
        if (!details || !isTrustRemovalReport(details.trustRemoval)) {
          setRemoveFeedback({ kind: "error", message });
          return;
        }
        const {
          fileRemovalError,
          restartError,
          systemProxyHandbackError,
          workspacePersistWarning,
        } = details;
        setRemoveFeedback({
          kind: "partial",
          failed: details.trustRemoval.failed,
          ...(typeof fileRemovalError === "string" && { fileRemovalError }),
          ...(typeof restartError === "string" && { restartError }),
          ...(typeof systemProxyHandbackError === "string" && {
            systemProxyError: systemProxyHandbackError,
          }),
          ...(typeof workspacePersistWarning === "string" && { workspacePersistWarning }),
        });
      },
    });
  };

  return (
    <Stack spacing={0.375} sx={{ height: "100%", minHeight: 0 }}>
      <Paper
        elevation={0}
        sx={(theme) => ({
          bgcolor: alpha(
            theme.palette.background.paper,
            theme.palette.mode === "dark" ? 0.94 : 0.98,
          ),
          border: "1px solid",
          borderColor: alpha(theme.palette.divider, theme.palette.mode === "dark" ? 0.78 : 0.92),
          borderRadius: 1.25,
          boxShadow:
            theme.palette.mode === "dark"
              ? "0 16px 44px rgba(0, 0, 0, 0.28)"
              : "0 16px 40px rgba(15, 23, 42, 0.08)",
          display: "flex",
          flex: 1,
          flexDirection: "column",
          minHeight: 0,
          overflow: "hidden",
        })}
        variant="outlined"
      >
        <Box
          sx={{
            bgcolor: (theme) =>
              theme.palette.mode === "dark"
                ? alpha(theme.palette.background.default, 0.28)
                : alpha(theme.palette.background.default, 0.62),
            borderBottom: 1,
            borderColor: "divider",
            minWidth: 0,
            px: 1.5,
            pt: 1.25,
            pb: 1.25,
          }}
        >
          <CaptureTargetSelector
            value={tab}
            onChange={handleTabChange}
            certificate={{
              loading: isLoading,
              hasCert: Boolean(status?.certPath),
              trusted: Boolean(status?.trusted),
              trustCheckFailed: status?.trustCheckFailed === true,
            }}
          />
        </Box>

        <Box
          id={captureTargetPanelId(tab)}
          role="tabpanel"
          aria-labelledby={captureTargetTabId(tab)}
          sx={{ flex: 1, minHeight: 0, overflow: "auto", p: 1.5 }}
        >
          {tab === "desktop" && (
            <Stack spacing={1.5}>
              <DesktopCertificateTab
                status={status}
                loading={isLoading}
                generating={generateMutation.isPending}
                installing={installMutation.isPending}
                removing={removeMutation.isPending}
                showDiagnostics={false}
                onGenerate={handleGenerate}
                onInstall={handleInstall}
                onRefresh={handleRefresh}
                onRemove={handleRequestRemove}
              />
              {removeFeedback && (
                <RemoveFeedbackAlert
                  feedback={removeFeedback}
                  onDismiss={() => setRemoveFeedback(null)}
                />
              )}
              {status?.trusted && !status?.trustCheckFailed && (
                <MobileCaptureCallout onOpen={() => handleTabChange("mobile")} />
              )}
              <PlatformTrustGuide currentPlatform={status?.platform ?? "windows"} />
              <DiagnosticsCard />
              <CertificateRiskNotes />
            </Stack>
          )}

          {tab === "mobile" && (
            <MobileSetupTab
              initialPanel={initialPanel}
              onPlatformChange={handleMobilePlatformChange}
              platformSetupRef={mobilePlatformRef}
              scrollRequestKey={location.key}
              proxyPort={proxyStatus?.port ?? DEFAULT_PROXY_PORT}
              proxyRunning={proxyStatus?.running ?? false}
              sslEnabled={proxyStatus?.sslEnabled ?? false}
              hasCert={!!status?.certPath}
            />
          )}
        </Box>
      </Paper>

      <ConfirmDialog
        open={removeConfirmOpen}
        title={t("certificatesPage.remove.confirmTitle")}
        message={t("certificatesPage.remove.confirmMessage")}
        confirmLabel={t("certificatesPage.remove.action")}
        isConfirming={removeMutation.isPending}
        onCancel={() => setRemoveConfirmOpen(false)}
        onConfirm={handleRemove}
      />
    </Stack>
  );
}
