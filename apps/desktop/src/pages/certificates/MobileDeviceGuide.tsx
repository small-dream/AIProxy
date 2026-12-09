import { useState } from "react";
import { Box, Stack, Tab, Tabs, Typography } from "@mui/material";
import { SectionCard } from "@/components/shared/SectionCard";
import { useI18n } from "@/i18n";

type MobileTab = "ios" | "android" | "harmony";

export function MobileDeviceGuide() {
  const { t, tList } = useI18n();
  const [activeTab, setActiveTab] = useState<MobileTab>("ios");

  const guideSteps =
    activeTab === "ios"
      ? tList("certificatesPage.mobile.iosSteps")
      : activeTab === "android"
        ? tList("certificatesPage.mobile.androidSteps")
        : tList("certificatesPage.mobile.harmonySteps");

  return (
    <SectionCard
      compact
      title={t("certificatesPage.mobile.setupGuide")}
      description={t("certificatesPage.mobile.sectionDescription")}
    >
      <Stack spacing={1.25}>
        <Tabs
          value={activeTab}
          onChange={(_, v: MobileTab) => setActiveTab(v)}
          sx={{ borderBottom: 1, borderColor: "divider" }}
        >
          <Tab label={t("certificatesPage.mobile.ios")} value="ios" />
          <Tab label={t("certificatesPage.mobile.android")} value="android" />
          <Tab label={t("certificatesPage.mobile.harmony")} value="harmony" />
        </Tabs>

        {activeTab === "ios" && (
          <>
            <Typography variant="body2" sx={{ fontWeight: 600 }}>
              {t("certificatesPage.mobile.iosSimulatorProxyHint", {
                status: t("appShell.systemProxyOff"),
              })}
            </Typography>
            <Typography variant="subtitle2">
              {t("certificatesPage.mobile.iosDeviceStepsTitle")}
            </Typography>
          </>
        )}
        {activeTab === "android" && (
          <Typography variant="body2" sx={{ fontWeight: 600 }}>
            {t("certificatesPage.mobile.androidEmulatorProxyHint", {
              action: t("certificatesPage.mobile.adbSetProxyAction"),
            })}
          </Typography>
        )}

        <Box
          component="ol"
          sx={{ maxHeight: { xl: 300 }, overflow: "auto", pl: 2.25, pr: 1, m: 0 }}
        >
          {guideSteps.map((step, index) => (
            <li key={`${activeTab}-${index}`}>
              <Typography variant="body2" sx={{ fontSize: 13, mb: 0.85 }}>
                {step}
              </Typography>
            </li>
          ))}
        </Box>
      </Stack>
    </SectionCard>
  );
}
