import {
  Alert,
  Box,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControlLabel,
  Radio,
  RadioGroup,
  Stack,
  Typography,
} from "@mui/material";

import type { AgentAccessPermissions, AgentClientInfo } from "@aiproxy/shared-types";

import { useI18n } from "@/i18n";

import {
  AGENT_PERMISSION_PRESETS,
  permissionsForPreset,
  presetDescriptionKey,
  presetLabelKey,
  type AgentConnectPreset,
} from "./agent-access.helpers";

const CONNECT_PRESETS: readonly AgentConnectPreset[] = [...AGENT_PERMISSION_PRESETS, "custom"];

type AgentConnectDialogProps = {
  busy: boolean;
  clientLabel: string;
  currentPermissions: AgentAccessPermissions;
  errorMessage?: string | null;
  info: AgentClientInfo | null;
  onCancel: () => void;
  onChangePreset: (preset: AgentConnectPreset) => void;
  onConfirm: () => void;
  open: boolean;
  preset: AgentConnectPreset;
};

/**
 * Scope chooser shown before writing a client's MCP config. Picking a preset
 * both persists the matching permissions and writes the config, so the user
 * never connects a client with an unclear read scope.
 */
export function AgentConnectDialog({
  busy,
  clientLabel,
  currentPermissions,
  errorMessage,
  info,
  onCancel,
  onChangePreset,
  onConfirm,
  open,
  preset,
}: AgentConnectDialogProps) {
  const { t } = useI18n();
  const selectedPermissions =
    preset === "custom" ? currentPermissions : permissionsForPreset(preset);

  return (
    <Dialog fullWidth maxWidth="sm" onClose={onCancel} open={open}>
      <DialogTitle>
        {t("settingsPage.agentAccess.connectDialogTitle", { client: clientLabel })}
      </DialogTitle>
      <DialogContent>
        <Stack spacing={1.5}>
          <Typography
            variant="caption"
            sx={{ color: "text.secondary", display: "block", overflowWrap: "anywhere" }}
          >
            {t("settingsPage.agentAccess.connectDialogPath", { path: info?.configPath ?? "" })}
          </Typography>
          {info?.configExists ? (
            <Typography variant="caption" sx={{ color: "text.secondary" }}>
              {t("settingsPage.agentAccess.connectDialogBackup")}
            </Typography>
          ) : null}

          <Box>
            <Typography variant="subtitle2" sx={{ mb: 0.5 }}>
              {t("settingsPage.agentAccess.connectDialogScopeTitle")}
            </Typography>
            <RadioGroup
              aria-label={t("settingsPage.agentAccess.connectDialogScopeTitle")}
              value={preset}
              onChange={(_, value) => onChangePreset(value as AgentConnectPreset)}
            >
              {CONNECT_PRESETS.map((option) => (
                <FormControlLabel
                  key={option}
                  disabled={busy}
                  value={option}
                  control={<Radio size="small" />}
                  label={
                    <Box>
                      <Typography variant="body2">{t(presetLabelKey(option))}</Typography>
                      <Typography variant="caption" sx={{ color: "text.secondary" }}>
                        {t(
                          option === "custom"
                            ? "settingsPage.agentAccess.connectPresetCustomDescription"
                            : presetDescriptionKey(option),
                        )}
                      </Typography>
                    </Box>
                  }
                  sx={{ alignItems: "flex-start", m: 0, py: 0.5 }}
                />
              ))}
            </RadioGroup>
            <Typography
              variant="caption"
              sx={{ color: "text.secondary", display: "block", mt: 0.5 }}
            >
              {t("settingsPage.agentAccess.connectDialogScopeHint", {
                permissions: permissionsSummary(selectedPermissions, t),
              })}
            </Typography>
          </Box>

          {selectedPermissions.readRawBodies ? (
            <Alert severity="warning" variant="outlined" sx={{ py: 0.5 }}>
              {t("settingsPage.agentAccess.rawBodiesWarning")}
            </Alert>
          ) : null}
          <Alert severity="info" variant="outlined" sx={{ py: 0.5 }}>
            {t("settingsPage.agentAccess.connectDataFlowNote")}
          </Alert>
          <Alert severity="info" variant="outlined" sx={{ py: 0.5 }}>
            {t("settingsPage.agentAccess.connectPresetGlobalHint")}
          </Alert>
          {errorMessage ? <Alert severity="error">{errorMessage}</Alert> : null}
        </Stack>
      </DialogContent>
      <DialogActions sx={{ px: 3, pb: 2 }}>
        <Button disabled={busy} onClick={onCancel}>
          {t("common.actions.cancel")}
        </Button>
        <Button disabled={busy} onClick={onConfirm} variant="contained">
          {t("settingsPage.agentAccess.connectDialogConfirm")}
        </Button>
      </DialogActions>
    </Dialog>
  );
}

function permissionsSummary(
  permissions: AgentAccessPermissions,
  t: ReturnType<typeof useI18n>["t"],
) {
  const parts: string[] = [];
  if (permissions.readSessions) parts.push(t("settingsPage.agentAccess.readSessionsLabel"));
  if (permissions.readWebSocket) parts.push(t("settingsPage.agentAccess.readWebSocketLabel"));
  if (permissions.readRawBodies) {
    parts.push(t("settingsPage.agentAccess.readRawBodiesLabel"));
  } else if (permissions.readBodies) {
    parts.push(t("settingsPage.agentAccess.readBodiesLabel"));
  }
  if (parts.length === 0) {
    parts.push(t("settingsPage.agentAccess.connectDialogNoReadPermissions"));
  }
  const controlPermissionCount = [
    permissions.controlCapture,
    permissions.controlSystemProxy,
    permissions.manageThrottling,
    permissions.manageCertificates,
    permissions.deleteSessions,
  ].filter(Boolean).length;
  if (controlPermissionCount > 0) parts.push(t("settingsPage.agentAccess.controlPermissionsTitle"));
  return parts.join(" · ");
}
