import CheckCircleRoundedIcon from "@mui/icons-material/CheckCircleRounded";
import PlayCircleRoundedIcon from "@mui/icons-material/PlayCircleRounded";
import RadioButtonUncheckedRoundedIcon from "@mui/icons-material/RadioButtonUncheckedRounded";
import { Alert, AlertTitle, Button, Paper, Stack, Typography } from "@mui/material";
import { useNavigate } from "react-router-dom";
import { coerceAppError } from "@aiproxy/shared-types";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { useNotificationStore } from "@/services/notification.store";
import { type SetupStepKey } from "@/features/certificate-center/setup-progress.helpers";
import { useProxyStartStore } from "@/features/proxy-status/proxy-start.store";
import { useStartProxy } from "@/features/proxy-status/use-proxy-status";
import { useProxyStartDefaults } from "@/features/proxy-status/use-proxy-start-defaults";
import { useSetupWizard } from "@/features/setup-wizard/use-setup-wizard";
import { useI18n, type TranslationKey } from "@/i18n";

const STEP_LABEL_KEYS: Record<SetupStepKey, TranslationKey> = {
  certGenerated: "setupChecklist.steps.certGenerated",
  certTrusted: "setupChecklist.steps.certTrusted",
  proxyRunning: "setupChecklist.steps.proxyRunning",
  sslDecryption: "setupChecklist.steps.sslDecryption",
  systemProxyOrManual: "setupChecklist.steps.systemProxyOrManual",
};

const STEP_ORDER: readonly SetupStepKey[] = [
  "certGenerated",
  "certTrusted",
  "proxyRunning",
  "sslDecryption",
  "systemProxyOrManual",
];

// Persistent setup guide shown on the Sessions page whenever the user cannot yet
// capture HTTPS traffic (!captureReady), regardless of wizard dismiss/complete
// state. It is the recovery path for skipped or regressed setups. The wizard
// remains the first-run strong guide; this card is the honest, always-on reminder.
export function SetupChecklistCard() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { progress, shouldShowChecklist, acknowledgeManualProxy } = useSetupWizard();
  const startDefaults = useProxyStartDefaults();
  const resetSetupWizardState = useAppPreferencesStore((s) => s.resetSetupWizardState);
  const startProxyMutation = useStartProxy();
  const portInUse = useProxyStartStore((s) => s.portInUse);
  const requestOpenPortDialog = useProxyStartStore((s) => s.requestOpenPortDialog);
  const showManualProxyAction =
    progress.nextAction === "systemProxyOrManual" && progress.proxyRunning;
  // When the proxy step is the blocker, the primary action must start the proxy
  // (not "Open certificates"). If the last start failed because the port was
  // taken, surface it inline with a one-click path to change the port.
  const isProxyStep = progress.nextAction === "proxyRunning";
  const showPortInUseWarning = isProxyStep && portInUse !== null;

  if (!shouldShowChecklist) {
    return null;
  }

  return (
    <Paper variant="outlined" sx={{ px: 2, py: 1.5 }}>
      <Stack spacing={1.5}>
        <Stack spacing={0.25}>
          <Typography
            variant="subtitle1"
            sx={{
              fontWeight: 600,
            }}
          >
            {t("setupChecklist.title")}
          </Typography>
          <Typography
            variant="body2"
            sx={{
              color: "text.secondary",
            }}
          >
            {t("setupChecklist.subtitle")}
          </Typography>
        </Stack>

        <Stack direction="row" useFlexGap sx={{ columnGap: 2.5, rowGap: 1, flexWrap: "wrap" }}>
          {STEP_ORDER.map((step) => {
            const done = progress.steps[step];
            const current = progress.nextAction === step;
            const Icon = done
              ? CheckCircleRoundedIcon
              : current
                ? PlayCircleRoundedIcon
                : RadioButtonUncheckedRoundedIcon;
            const color = done ? "success.main" : current ? "primary.main" : "text.disabled";

            return (
              <Stack
                key={step}
                direction="row"
                spacing={0.75}
                sx={{
                  alignItems: "center",
                }}
              >
                <Icon sx={{ fontSize: 17, color }} />
                <Typography
                  variant="body2"
                  color={current ? "text.primary" : "text.secondary"}
                  sx={{ fontWeight: current ? 600 : 400 }}
                >
                  {t(STEP_LABEL_KEYS[step])}
                </Typography>
              </Stack>
            );
          })}
        </Stack>

        {showPortInUseWarning && portInUse ? (
          <Alert
            severity="warning"
            action={
              <Button
                color="inherit"
                size="small"
                variant="outlined"
                onClick={requestOpenPortDialog}
              >
                {t("setupChecklist.changePort")}
              </Button>
            }
          >
            <AlertTitle>{t("errorGuidance.reason.portInUse")}</AlertTitle>
            {t("appShell.proxyPortInUse", { port: portInUse.port })}
          </Alert>
        ) : null}

        <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
          {isProxyStep ? (
            <Button
              variant="contained"
              size="small"
              disabled={!startDefaults || startProxyMutation.isPending}
              onClick={() => {
                if (!startDefaults) return;
                startProxyMutation.mutate(startDefaults, {
                  // The hook opts out of the global MutationCache toast, so
                  // non-port failures need this local push to stay visible.
                  onError: (error) => {
                    useNotificationStore
                      .getState()
                      .push(coerceAppError(error).message || t("common.errors.generic"));
                  },
                });
              }}
            >
              {t("common.actions.startProxy")}
            </Button>
          ) : (
            <Button
              variant="contained"
              size="small"
              onClick={() => navigate("/certificates?tab=desktop")}
            >
              {t("setupChecklist.openCertificates")}
            </Button>
          )}
          {showManualProxyAction && (
            <Button
              variant="outlined"
              size="small"
              disabled={!startDefaults}
              onClick={() => {
                if (startDefaults)
                  acknowledgeManualProxy(startDefaults.port, startDefaults.workspaceId);
              }}
            >
              {t("setupChecklist.manualProxyConfigured")}
            </Button>
          )}
          <Button variant="text" size="small" color="inherit" onClick={resetSetupWizardState}>
            {t("setupChecklist.openWizard")}
          </Button>
        </Stack>
      </Stack>
    </Paper>
  );
}
