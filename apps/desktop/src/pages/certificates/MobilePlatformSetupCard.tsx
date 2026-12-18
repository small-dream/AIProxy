import { Box, Divider, Stack, Tab, Tabs, Typography } from "@mui/material";

import { SectionCard } from "@/components/shared/SectionCard";
import { useI18n } from "@/i18n";

import { AndroidQuickActionsPanel } from "./AndroidQuickActionsPanel";
import { HarmonyQuickActionsPanel } from "./HarmonyQuickActionsPanel";
import { IosQuickActionsPanel } from "./IosQuickActionsPanel";
import { StepBadge } from "@/components/shared/StepBadge";

export type MobilePlatform = "ios" | "android" | "harmony";

type Props = {
  activePlatform: MobilePlatform;
  hasCert: boolean;
  localIp: string | null;
  onPlatformChange: (platform: MobilePlatform) => void;
  proxyPort: number;
  proxyRunning: boolean;
};

export function MobilePlatformSetupCard({
  activePlatform,
  hasCert,
  localIp,
  onPlatformChange,
  proxyPort,
  proxyRunning,
}: Props) {
  const { t, tList } = useI18n();

  const guideSteps =
    activePlatform === "ios"
      ? tList("certificatesPage.mobile.iosSteps")
      : activePlatform === "android"
        ? tList("certificatesPage.mobile.androidSteps")
        : tList("certificatesPage.mobile.harmonySteps");

  return (
    <SectionCard
      compact
      title={t("certificatesPage.mobile.platformSetupTitle")}
      description={t("certificatesPage.mobile.platformSetupDescription")}
      leading={<StepBadge step={3} />}
    >
      <Stack spacing={2}>
        <Tabs
          value={activePlatform}
          onChange={(_, next: MobilePlatform) => onPlatformChange(next)}
          aria-label={t("certificatesPage.mobile.platformTabsLabel")}
          variant="fullWidth"
          sx={{
            borderBottom: 1,
            borderColor: "divider",
            minHeight: 0,
            "& .MuiTab-root": {
              minHeight: 36,
              minWidth: 0,
              px: 1.5,
              py: 0.5,
              textTransform: "none",
            },
          }}
        >
          <Tab
            id="mobile-platform-tab-ios"
            aria-controls="mobile-platform-panel-ios"
            label={t("certificatesPage.mobile.ios")}
            value="ios"
          />
          <Tab
            id="mobile-platform-tab-android"
            aria-controls="mobile-platform-panel-android"
            label={t("certificatesPage.mobile.android")}
            value="android"
          />
          <Tab
            id="mobile-platform-tab-harmony"
            aria-controls="mobile-platform-panel-harmony"
            label={t("certificatesPage.mobile.harmony")}
            value="harmony"
          />
        </Tabs>

        {/* Keep all three panels mounted so in-flight device mutations and
            their success/error feedback survive tab switches. */}
        <Box
          id="mobile-platform-panel-ios"
          role="tabpanel"
          aria-labelledby="mobile-platform-tab-ios"
          sx={{ display: activePlatform === "ios" ? "block" : "none", minWidth: 0 }}
        >
          <IosQuickActionsPanel embedded hasCert={hasCert} />
        </Box>
        <Box
          id="mobile-platform-panel-android"
          role="tabpanel"
          aria-labelledby="mobile-platform-tab-android"
          sx={{ display: activePlatform === "android" ? "block" : "none", minWidth: 0 }}
        >
          <AndroidQuickActionsPanel
            embedded
            hasCert={hasCert}
            localIp={localIp}
            proxyPort={proxyPort}
            proxyRunning={proxyRunning}
          />
        </Box>
        <Box
          id="mobile-platform-panel-harmony"
          role="tabpanel"
          aria-labelledby="mobile-platform-tab-harmony"
          sx={{ display: activePlatform === "harmony" ? "block" : "none", minWidth: 0 }}
        >
          <HarmonyQuickActionsPanel
            embedded
            hasCert={hasCert}
            localIp={localIp}
            proxyPort={proxyPort}
            proxyRunning={proxyRunning}
          />
        </Box>

        <Divider />

        <Stack spacing={1.25}>
          <Typography variant="subtitle2">
            {t("certificatesPage.mobile.platformManualStepsLabel")}
          </Typography>

          {activePlatform === "ios" ? (
            <>
              <Typography variant="body2" sx={{ fontWeight: 600 }}>
                {t("certificatesPage.mobile.iosSimulatorProxyHint", {
                  status: t("appShell.systemProxyOff"),
                })}
              </Typography>
              <Typography variant="subtitle2" sx={{ color: "text.secondary" }}>
                {t("certificatesPage.mobile.iosDeviceStepsTitle")}
              </Typography>
            </>
          ) : null}
          {activePlatform === "android" ? (
            <Typography variant="body2" sx={{ fontWeight: 600 }}>
              {t("certificatesPage.mobile.androidEmulatorProxyHint", {
                action: t("certificatesPage.mobile.adbSetProxyAction"),
              })}
            </Typography>
          ) : null}

          <Box
            component="ol"
            sx={{
              m: 0,
              pl: 2.25,
              pr: 0.5,
              "& > li": { mb: 0.75 },
              "& > li:last-child": { mb: 0 },
            }}
          >
            {guideSteps.map((step, index) => (
              <Typography
                component="li"
                key={`${activePlatform}-${index}`}
                variant="body2"
                sx={{ fontSize: 13, lineHeight: 1.5 }}
              >
                {step}
              </Typography>
            ))}
          </Box>
        </Stack>
      </Stack>
    </SectionCard>
  );
}
