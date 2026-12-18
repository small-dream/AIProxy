import { useState } from "react";
import ExpandMoreRoundedIcon from "@mui/icons-material/ExpandMoreRounded";
import { Box, Button, Chip, Collapse, Tab, Tabs, Typography } from "@mui/material";

import { SectionCard } from "@/components/shared/SectionCard";
import { useI18n } from "@/i18n";

import { StepBadge } from "@/components/shared/StepBadge";

type Step = { order: number; description: string };

function StepList({ steps }: { steps: Step[] }) {
  return (
    <Box
      component="ol"
      sx={{
        m: 0,
        pl: 2.25,
        "& > li": { mb: 0.75 },
        "& > li:last-child": { mb: 0 },
      }}
    >
      {steps.map((step) => (
        <Typography
          component="li"
          key={step.order}
          variant="body2"
          sx={{ fontSize: 13, lineHeight: 1.5 }}
        >
          {step.description}
        </Typography>
      ))}
    </Box>
  );
}

const PLATFORMS = ["windows", "macos", "linux"] as const;
type PlatformKey = (typeof PLATFORMS)[number];

type Props = {
  currentPlatform: string;
};

export function PlatformTrustGuide({ currentPlatform }: Props) {
  const { t, tList } = useI18n();
  const detectedPlatform = PLATFORMS.includes(currentPlatform as PlatformKey)
    ? (currentPlatform as PlatformKey)
    : "windows";
  const [showOthers, setShowOthers] = useState(false);
  const [otherTab, setOtherTab] = useState<PlatformKey | null>(null);

  const platformSteps: Record<PlatformKey, Step[]> = {
    windows: tList("certificatesPage.platformSteps.windows").map((desc, i) => ({
      order: i + 1,
      description: desc,
    })),
    macos: tList("certificatesPage.platformSteps.macos").map((desc, i) => ({
      order: i + 1,
      description: desc,
    })),
    linux: tList("certificatesPage.platformSteps.linux").map((desc, i) => ({
      order: i + 1,
      description: desc,
    })),
  };

  const platformLabels: Record<PlatformKey, string> = {
    windows: t("certificatesPage.platformLabels.windows"),
    macos: t("certificatesPage.platformLabels.macos"),
    linux: t("certificatesPage.platformLabels.linux"),
  };

  const otherPlatforms = PLATFORMS.filter((p) => p !== detectedPlatform);
  const effectiveOtherTab =
    otherTab && otherPlatforms.includes(otherTab)
      ? otherTab
      : (otherPlatforms[0] ?? detectedPlatform);

  return (
    <SectionCard
      compact
      leading={<StepBadge step={2} />}
      title={t("certificatesPage.guideTitle")}
      description={t("certificatesPage.guideDescription")}
    >
      <Chip
        label={platformLabels[detectedPlatform]}
        color="primary"
        size="small"
        variant="outlined"
        sx={{ alignSelf: "flex-start", fontWeight: 600, mb: 1 }}
      />
      <StepList steps={platformSteps[detectedPlatform]} />

      <Button
        size="small"
        variant="text"
        onClick={() => setShowOthers((v) => !v)}
        endIcon={
          <ExpandMoreRoundedIcon
            sx={{
              transform: showOthers ? "rotate(180deg)" : "rotate(0deg)",
              transition: "transform 160ms ease",
            }}
          />
        }
        sx={{ alignSelf: "flex-start", mt: 1, px: 0.5 }}
      >
        {showOthers
          ? t("certificatesPage.hideOtherPlatforms")
          : t("certificatesPage.showOtherPlatforms")}
      </Button>

      <Collapse in={showOthers}>
        <Box sx={{ mt: 1 }}>
          <Tabs
            value={effectiveOtherTab}
            onChange={(_, v: PlatformKey) => setOtherTab(v)}
            sx={{ borderBottom: 1, borderColor: "divider", mb: 1, minHeight: 36 }}
          >
            {otherPlatforms.map((p) => (
              <Tab
                key={p}
                label={platformLabels[p]}
                value={p}
                sx={{ minHeight: 36, textTransform: "none" }}
              />
            ))}
          </Tabs>
          <StepList steps={platformSteps[effectiveOtherTab]} />
        </Box>
      </Collapse>
    </SectionCard>
  );
}
