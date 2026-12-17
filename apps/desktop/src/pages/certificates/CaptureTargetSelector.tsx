import CheckCircleRoundedIcon from "@mui/icons-material/CheckCircleRounded";
import ComputerRoundedIcon from "@mui/icons-material/ComputerRounded";
import PhoneIphoneRoundedIcon from "@mui/icons-material/PhoneIphoneRounded";
import { Box, Chip, Stack, Tab, Tabs, Typography } from "@mui/material";
import { alpha } from "@mui/material/styles";
import type { ReactNode } from "react";

import { useI18n, type TranslationKey } from "@/i18n";

export type CaptureTarget = "desktop" | "mobile";

export function captureTargetTabId(target: CaptureTarget) {
  return `certificates-capture-target-tab-${target}`;
}

export function captureTargetPanelId(target: CaptureTarget) {
  return `certificates-capture-target-panel-${target}`;
}

type StatusBadge = {
  label: string;
  color: "success" | "warning" | "default";
};

type Props = {
  value: CaptureTarget;
  onChange: (value: CaptureTarget) => void;
  certificate: {
    loading: boolean;
    hasCert: boolean;
    trusted: boolean;
    trustCheckFailed: boolean;
  };
};

function CaptureTargetCardContent({
  icon,
  title,
  description,
  selected,
  badge,
}: {
  icon: ReactNode;
  title: string;
  description: string;
  selected: boolean;
  badge?: StatusBadge;
}) {
  return (
    <Box
      component="span"
      sx={{
        display: "flex",
        alignItems: "center",
        gap: 1.25,
        width: "100%",
        minWidth: 0,
      }}
    >
      <Box
        component="span"
        aria-hidden
        sx={(theme) => ({
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          flexShrink: 0,
          width: 36,
          height: 36,
          borderRadius: 1.25,
          color: selected ? "primary.main" : "text.secondary",
          bgcolor: selected
            ? alpha(theme.palette.primary.main, theme.palette.mode === "dark" ? 0.2 : 0.12)
            : alpha(theme.palette.text.primary, theme.palette.mode === "dark" ? 0.08 : 0.05),
          transition: "background-color 140ms ease, color 140ms ease",
          "& svg": { fontSize: 20 },
        })}
      >
        {icon}
      </Box>
      <Box component="span" sx={{ flex: 1, minWidth: 0, textAlign: "left" }}>
        <Typography
          component="span"
          variant="body2"
          sx={{ display: "block", fontWeight: 600, lineHeight: 1.4 }}
        >
          {title}
        </Typography>
        <Typography
          component="span"
          variant="caption"
          sx={{ display: "block", color: "text.secondary", lineHeight: 1.4 }}
        >
          {description}
        </Typography>
      </Box>
      {badge ? (
        <Chip
          component="span"
          label={badge.label}
          size="small"
          color={badge.color}
          sx={{ flexShrink: 0, height: 22, fontWeight: 600 }}
        />
      ) : null}
      {selected ? (
        <CheckCircleRoundedIcon
          aria-hidden
          sx={{ flexShrink: 0, color: "primary.main", fontSize: 20 }}
        />
      ) : null}
    </Box>
  );
}

function resolveDesktopBadge(
  t: (key: TranslationKey) => string,
  certificate: Props["certificate"],
): StatusBadge {
  if (certificate.loading) {
    return { label: t("certificatesPage.targetPicker.status.checking"), color: "default" };
  }
  if (certificate.trustCheckFailed) {
    return { label: t("certificatesPage.targetPicker.status.trustUnverified"), color: "warning" };
  }
  if (certificate.trusted) {
    return { label: t("certificatesPage.targetPicker.status.ready"), color: "success" };
  }
  if (certificate.hasCert) {
    return { label: t("certificatesPage.targetPicker.status.pendingTrust"), color: "warning" };
  }
  return { label: t("certificatesPage.targetPicker.status.notGenerated"), color: "default" };
}

export function CaptureTargetSelector({ value, onChange, certificate }: Props) {
  const { t } = useI18n();

  return (
    <Stack spacing={1}>
      <Box>
        <Typography variant="subtitle2" component="h2" sx={{ fontWeight: 600 }}>
          {t("certificatesPage.targetPicker.title")}
        </Typography>
        <Typography variant="caption" sx={{ color: "text.secondary" }}>
          {t("certificatesPage.targetPicker.description")}
        </Typography>
      </Box>
      <Tabs
        value={value}
        onChange={(_, next: CaptureTarget) => onChange(next)}
        variant="fullWidth"
        aria-label={t("certificatesPage.targetPicker.ariaLabel")}
        sx={{
          minHeight: 0,
          // MUI v9 renamed the flex container class to `MuiTabs-list`; target the
          // tablist role so the spacing between the two cards does not depend on
          // an internal class name.
          "& [role='tablist']": {
            gap: 1.5,
            alignItems: "stretch",
          },
          "& .MuiTabs-indicator": {
            display: "none",
          },
          "& .MuiTab-root": {
            minWidth: 0,
            minHeight: 64,
            p: 1.25,
            border: "1px solid",
            borderColor: "divider",
            borderRadius: 1.5,
            bgcolor: "transparent",
            color: "text.primary",
            alignItems: "center",
            justifyContent: "flex-start",
            textAlign: "left",
            textTransform: "none",
            transition: "background-color 140ms ease, border-color 140ms ease",
            "&:hover": {
              bgcolor: "action.hover",
              borderColor: "text.disabled",
            },
            "&.Mui-selected": {
              color: "text.primary",
              bgcolor: (theme) =>
                alpha(theme.palette.primary.main, theme.palette.mode === "dark" ? 0.16 : 0.07),
              borderColor: "primary.main",
              boxShadow: (theme) => `inset 0 0 0 1px ${theme.palette.primary.main}`,
            },
            "&.Mui-focusVisible": {
              outline: "2px solid",
              outlineColor: "primary.main",
              outlineOffset: 2,
            },
          },
        }}
      >
        <Tab
          value="desktop"
          id={captureTargetTabId("desktop")}
          aria-controls={captureTargetPanelId("desktop")}
          label={
            <CaptureTargetCardContent
              icon={<ComputerRoundedIcon />}
              title={t("certificatesPage.targetPicker.desktop.title")}
              description={t("certificatesPage.targetPicker.desktop.description")}
              selected={value === "desktop"}
              badge={resolveDesktopBadge(t, certificate)}
            />
          }
        />
        <Tab
          value="mobile"
          id={captureTargetTabId("mobile")}
          aria-controls={captureTargetPanelId("mobile")}
          label={
            <CaptureTargetCardContent
              icon={<PhoneIphoneRoundedIcon />}
              title={t("certificatesPage.targetPicker.mobile.title")}
              description={t("certificatesPage.targetPicker.mobile.description")}
              selected={value === "mobile"}
            />
          }
        />
      </Tabs>
    </Stack>
  );
}
