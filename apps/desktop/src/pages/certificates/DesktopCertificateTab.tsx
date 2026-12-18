import CheckCircleRoundedIcon from "@mui/icons-material/CheckCircleRounded";
import ContentCopyRoundedIcon from "@mui/icons-material/ContentCopyRounded";
import ErrorOutlineRoundedIcon from "@mui/icons-material/ErrorOutlineRounded";
import RadioButtonUncheckedRoundedIcon from "@mui/icons-material/RadioButtonUncheckedRounded";
import WarningAmberRoundedIcon from "@mui/icons-material/WarningAmberRounded";
import { useState } from "react";
import {
  Alert,
  AlertTitle,
  Box,
  Button,
  CircularProgress,
  IconButton,
  Stack,
  Tooltip,
  Typography,
} from "@mui/material";
import { alpha } from "@mui/material/styles";
import { coerceAppError, type CertificateStatus } from "@aiproxy/shared-types";
import {
  certificateTrustError,
  resolveCertificateTrustState,
} from "@/features/certificate-center/setup-progress.helpers";
import { useDiagnoseCertificateSetup } from "@/features/certificate-center/use-certificate-status";
import { SectionCard } from "@/components/shared/SectionCard";
import { useI18n, type TranslationKey } from "@/i18n";
import { copyText } from "@/lib/clipboard";
import { fontFamilies } from "@/themes/fonts";

import { StepBadge } from "@/components/shared/StepBadge";

type Props = {
  status: CertificateStatus | undefined;
  loading: boolean;
  generating: boolean;
  installing: boolean;
  removing?: boolean;
  /**
   * Render the on-demand diagnostics card under the status card. The page
   * places it after the install guide so the setup flow stays primary.
   */
  showDiagnostics?: boolean;
  onGenerate: () => void;
  onInstall: () => void;
  onRefresh: () => void;
  onRemove?: () => void;
};

type StepTone = "success" | "warning" | "primary" | "idle";

function StatusStepTile({
  active,
  detail,
  done,
  error = false,
  label,
}: {
  active: boolean;
  detail: string;
  done: boolean;
  error?: boolean;
  label: string;
}) {
  const tone: StepTone = error ? "warning" : done ? "success" : active ? "primary" : "idle";
  const Icon = error
    ? WarningAmberRoundedIcon
    : done
      ? CheckCircleRoundedIcon
      : RadioButtonUncheckedRoundedIcon;

  return (
    <Box
      sx={(theme) => {
        const color =
          tone === "success"
            ? theme.palette.success
            : tone === "warning"
              ? theme.palette.warning
              : theme.palette.primary;
        const emphasized = tone !== "idle";

        return {
          alignItems: "center",
          bgcolor: emphasized
            ? alpha(color.main, theme.palette.mode === "dark" ? 0.14 : 0.06)
            : "transparent",
          border: "1px solid",
          borderColor: emphasized
            ? alpha(color.main, theme.palette.mode === "dark" ? 0.4 : 0.25)
            : "divider",
          borderRadius: 1.25,
          display: "flex",
          gap: 1.25,
          minWidth: 0,
          p: 1.25,
        };
      }}
    >
      <Icon
        sx={{
          color: tone === "idle" ? "text.disabled" : `${tone}.main`,
          flexShrink: 0,
          fontSize: 22,
        }}
      />
      <Box sx={{ minWidth: 0 }}>
        <Typography variant="body2" sx={{ fontWeight: 600, lineHeight: 1.35 }}>
          {label}
        </Typography>
        <Typography
          variant="caption"
          sx={{ color: "text.secondary", display: "block", lineHeight: 1.4 }}
        >
          {detail}
        </Typography>
      </Box>
    </Box>
  );
}

function DetailRow({
  copyLabel,
  label,
  mono = true,
  onCopy,
  value,
}: {
  copyLabel?: string;
  label: string;
  mono?: boolean;
  onCopy?: () => void;
  value: string;
}) {
  return (
    <Stack
      direction={{ xs: "column", sm: "row" }}
      spacing={{ xs: 0.25, sm: 2 }}
      sx={{ alignItems: { xs: "flex-start", sm: "center" } }}
    >
      <Typography
        variant="caption"
        sx={{ color: "text.secondary", flexShrink: 0, minWidth: { sm: 88 } }}
      >
        {label}
      </Typography>
      <Stack
        direction="row"
        spacing={0.5}
        sx={{ alignItems: "center", flex: 1, minWidth: 0, width: "100%" }}
      >
        <Typography
          variant="body2"
          sx={{
            flex: 1,
            fontFamily: mono ? fontFamilies.mono : undefined,
            fontSize: mono ? "0.8rem" : undefined,
            minWidth: 0,
            wordBreak: "break-all",
          }}
        >
          {value}
        </Typography>
        {copyLabel && onCopy ? (
          <Tooltip arrow title={copyLabel}>
            <IconButton aria-label={copyLabel} size="small" onClick={onCopy}>
              <ContentCopyRoundedIcon sx={{ fontSize: 16 }} />
            </IconButton>
          </Tooltip>
        ) : null}
      </Stack>
    </Stack>
  );
}

export function DesktopCertificateTab({
  status,
  loading,
  generating,
  installing,
  removing = false,
  showDiagnostics = true,
  onGenerate,
  onInstall,
  onRefresh,
  onRemove,
}: Props) {
  const { t } = useI18n();
  const fingerprint = status?.fingerprint;
  const certPath = status?.certPath;
  const hasCert = !!certPath;
  const trustState = resolveCertificateTrustState(status);
  const trustCheckFailed = trustState === "unknown";
  const trustError = certificateTrustError(status);
  const isTrusted = trustState === "trusted";
  const supportsInstaller =
    status?.platform === "windows" || status?.platform === "macos" || status?.platform === "linux";
  // Unknown trust is not "not trusted": never lead with an install/trust CTA
  // until the probe returns a definitive state (O-2).
  const showInstallButton = supportsInstaller && hasCert && !isTrusted && !trustCheckFailed;

  const activeStep = trustCheckFailed ? -1 : isTrusted ? 2 : hasCert ? 1 : 0;
  const ready = hasCert && isTrusted;

  const copyValue = (value: string) => {
    void copyText(value, {
      successMessage: t("contextMenu.copiedToClipboard"),
      failureMessage: t("contextMenu.copyFailed"),
    });
  };

  const generateDetail = loading
    ? t("common.states.checking")
    : hasCert
      ? t("common.states.present")
      : t("certificatesPage.status.notGenerated");
  const trustDetail = loading
    ? t("common.states.checking")
    : trustCheckFailed
      ? t("certificatesPage.status.trustUnverified")
      : isTrusted
        ? t("common.states.trusted")
        : t("common.states.notTrusted");
  const readyDetail = trustCheckFailed
    ? t("certificatesPage.workflow.trustPending")
    : ready
      ? t("certificatesPage.workflow.readyDetail")
      : t("certificatesPage.workflow.waitingTrust");

  const generateButton = (
    <Button
      variant={hasCert ? "outlined" : "contained"}
      size="small"
      onClick={onGenerate}
      disabled={loading || generating || installing || (hasCert && isTrusted)}
      startIcon={generating ? <CircularProgress size={16} /> : undefined}
    >
      {generating
        ? t("certificatesPage.actions.generating")
        : hasCert
          ? t("certificatesPage.actions.regenerate")
          : t("certificatesPage.actions.generate")}
    </Button>
  );

  const installButton = showInstallButton ? (
    <Button
      variant="contained"
      color="success"
      size="small"
      onClick={onInstall}
      disabled={loading || installing || generating}
      startIcon={installing ? <CircularProgress size={16} /> : undefined}
    >
      {installing ? t("certificatesPage.actions.opening") : t("certificatesPage.actions.install")}
    </Button>
  ) : null;

  const refreshButton = (
    <Button
      variant="outlined"
      size="small"
      onClick={onRefresh}
      disabled={loading}
      startIcon={loading ? <CircularProgress size={16} /> : undefined}
    >
      {t("common.actions.refreshStatus")}
    </Button>
  );

  const removeButton =
    hasCert && onRemove ? (
      <Button
        variant="outlined"
        color="error"
        size="small"
        onClick={onRemove}
        disabled={loading || generating || installing || removing}
        startIcon={removing ? <CircularProgress size={16} /> : undefined}
      >
        {removing ? t("certificatesPage.remove.removing") : t("certificatesPage.remove.action")}
      </Button>
    ) : null;

  return (
    <Stack spacing={2}>
      <SectionCard
        compact
        leading={<StepBadge step={1} />}
        title={t("certificatesPage.status.title")}
        description={t("certificatesPage.status.description")}
        toolbar={
          <Stack
            direction="row"
            spacing={1}
            sx={{ flexWrap: "wrap", justifyContent: "flex-end", rowGap: 1 }}
          >
            {!hasCert ? generateButton : null}
            {installButton}
            {hasCert ? generateButton : null}
            {refreshButton}
            {removeButton}
          </Stack>
        }
      >
        <Stack spacing={1.5}>
          <Box
            sx={{
              display: "grid",
              gap: 1,
              gridTemplateColumns: { xs: "minmax(0, 1fr)", sm: "repeat(3, minmax(0, 1fr))" },
            }}
          >
            <StatusStepTile
              active={activeStep === 0}
              detail={generateDetail}
              done={hasCert}
              label={t("certificatesPage.workflow.generate")}
            />
            <StatusStepTile
              active={activeStep === 1}
              detail={trustDetail}
              done={isTrusted}
              error={trustCheckFailed}
              label={t("certificatesPage.workflow.trust")}
            />
            <StatusStepTile
              active={activeStep === 2}
              detail={readyDetail}
              done={ready}
              label={t("certificatesPage.workflow.ready")}
            />
          </Box>

          {trustCheckFailed && (
            <Alert
              severity="warning"
              action={
                <Button
                  size="small"
                  color="inherit"
                  onClick={onRefresh}
                  disabled={loading || generating || installing}
                >
                  {t("common.actions.retry")}
                </Button>
              }
            >
              <AlertTitle>{t("certificatesPage.status.trustCheckFailed")}</AlertTitle>
              <Typography variant="body2">
                {t("certificatesPage.trustCheckFailedDetail", {
                  error: trustError ?? t("common.states.unknown"),
                })}
              </Typography>
            </Alert>
          )}

          <Box
            sx={{
              border: "1px solid",
              borderColor: "divider",
              borderRadius: 1.25,
              p: 1.5,
            }}
          >
            <Stack spacing={1}>
              <DetailRow
                label={t("certificatesPage.status.platform")}
                mono={false}
                value={status?.platform ?? t("common.states.unknown")}
              />
              {fingerprint ? (
                <DetailRow
                  copyLabel={t("certificatesPage.status.copyFingerprint")}
                  label={t("certificatesPage.status.fingerprint")}
                  value={fingerprint}
                  onCopy={() => copyValue(fingerprint)}
                />
              ) : null}
              {certPath ? (
                <DetailRow
                  copyLabel={t("certificatesPage.status.copyCertificatePath")}
                  label={t("certificatesPage.status.certificatePath")}
                  value={certPath}
                  onCopy={() => copyValue(certPath)}
                />
              ) : null}
            </Stack>
          </Box>
        </Stack>
      </SectionCard>
      {showDiagnostics ? <DiagnosticsCard /> : null}
    </Stack>
  );
}

const DIAGNOSTIC_CHECK_KEYS: Record<string, TranslationKey> = {
  cert_present: "certificatesPage.diagnostics.checks.cert_present",
  cert_trusted: "certificatesPage.diagnostics.checks.cert_trusted",
  adb: "certificatesPage.diagnostics.checks.adb",
  hdc: "certificatesPage.diagnostics.checks.hdc",
  ios_simulator: "certificatesPage.diagnostics.checks.ios_simulator",
};

// Advanced, on-demand environment check backed by `diagnose_certificate_setup`.
// Surfaces cert presence/trust, adb, and iOS Simulator tooling so users can
// self-diagnose "installed but not capturing" situations.
export function DiagnosticsCard() {
  const { t } = useI18n();
  const [enabled, setEnabled] = useState(false);
  // P1-27: a failed diagnostic run used to fall back to the hint text with no
  // trace of the error; surface it and let the same button retry.
  const { data, error, isError, isFetching, refetch } = useDiagnoseCertificateSetup({ enabled });

  const handleRun = () => {
    if (!enabled) {
      setEnabled(true);
    }
    void refetch();
  };

  const checks = data?.checks ?? [];
  const passed = checks.filter((check) => check.ok).length;
  const diagnosticError = isError && error ? coerceAppError(error).message : undefined;
  const trustCheckFailed = data?.trustCheckFailed === true;
  const trustError = trustCheckFailed ? (data?.trustError ?? undefined) : undefined;

  return (
    <SectionCard
      compact
      title={t("certificatesPage.diagnostics.title")}
      toolbar={
        <Button
          variant="outlined"
          size="small"
          onClick={handleRun}
          disabled={isFetching}
          startIcon={isFetching ? <CircularProgress size={16} /> : undefined}
        >
          {isFetching
            ? t("certificatesPage.diagnostics.running")
            : diagnosticError
              ? t("common.actions.retry")
              : t("certificatesPage.diagnostics.run")}
        </Button>
      }
    >
      {diagnosticError ? <Alert severity="error">{diagnosticError}</Alert> : null}
      {trustCheckFailed ? (
        <Alert severity="warning">
          <AlertTitle>{t("certificatesPage.status.trustCheckFailed")}</AlertTitle>
          <Typography variant="body2">
            {t("certificatesPage.trustCheckFailedDetail", {
              error: trustError ?? t("common.states.unknown"),
            })}
          </Typography>
        </Alert>
      ) : null}
      {data ? (
        <Stack spacing={1}>
          <Typography
            variant="body2"
            sx={{
              color: "text.secondary",
            }}
          >
            {t("certificatesPage.diagnostics.summary", { passed, total: checks.length })}
          </Typography>
          {checks.map((check) => {
            const trustUnknownCheck = check.key === "cert_trusted" && trustCheckFailed;
            const Icon = check.ok
              ? CheckCircleRoundedIcon
              : trustUnknownCheck
                ? WarningAmberRoundedIcon
                : ErrorOutlineRoundedIcon;
            const labelKey = DIAGNOSTIC_CHECK_KEYS[check.key];
            const label = trustUnknownCheck
              ? t("certificatesPage.status.trustCheckFailed")
              : labelKey
                ? t(labelKey)
                : check.key;
            return (
              <Stack
                key={check.key}
                direction="row"
                spacing={1}
                sx={{
                  alignItems: "start",
                }}
              >
                <Icon
                  sx={{
                    fontSize: 18,
                    mt: 0.25,
                    color: check.ok
                      ? "success.main"
                      : trustUnknownCheck
                        ? "warning.main"
                        : "error.main",
                  }}
                />
                <Stack spacing={0.25}>
                  <Typography variant="body2">{label}</Typography>
                  {check.message && !check.ok && (
                    <Typography
                      variant="caption"
                      sx={{
                        color: "text.secondary",
                      }}
                    >
                      {check.message}
                    </Typography>
                  )}
                </Stack>
              </Stack>
            );
          })}
        </Stack>
      ) : (
        <Typography
          variant="body2"
          sx={{
            color: "text.secondary",
          }}
        >
          {t("certificatesPage.diagnostics.hint")}
        </Typography>
      )}
    </SectionCard>
  );
}
