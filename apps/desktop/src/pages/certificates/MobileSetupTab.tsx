import ErrorOutlineRoundedIcon from "@mui/icons-material/ErrorOutlineRounded";
import { type RefObject, useEffect, useState } from "react";
import { Alert, AlertTitle, Box, CircularProgress, Stack, Typography } from "@mui/material";

import { SectionCard } from "@/components/shared/SectionCard";
import {
  computeMobilePreflight,
  type MobilePreflightGap,
} from "@/features/certificate-center/mobile-preflight.helpers";
import { resolveSelectedLocalIp } from "@/features/certificate-center/local-ip.helpers";
import { useLocalIp } from "@/features/certificate-center/use-mobile-setup";
import { useI18n, type TranslationKey } from "@/i18n";

import { MobilePlatformSetupCard, type MobilePlatform } from "./MobilePlatformSetupCard";
import { MobileTrafficCheckCard } from "./MobileTrafficCheckCard";
import { NetworkInfoPanel } from "./NetworkInfoPanel";
import { QrCodePanel } from "./QrCodePanel";

type Props = {
  proxyPort: number;
  proxyRunning: boolean;
  sslEnabled: boolean;
  hasCert: boolean;
  initialPanel?: MobilePlatform | null;
  onPlatformChange?: (platform: MobilePlatform) => void;
  platformSetupRef?: RefObject<HTMLDivElement | null>;
  scrollRequestKey?: string;
};

const GAP_LABEL_KEYS: Record<MobilePreflightGap, TranslationKey> = {
  certGenerated: "mobilePreflight.gaps.certGenerated",
  proxyRunning: "mobilePreflight.gaps.proxyRunning",
  localIp: "mobilePreflight.gaps.localIp",
};

const GAP_HINT_KEYS: Record<MobilePreflightGap, TranslationKey> = {
  certGenerated: "mobilePreflight.gaps.certGeneratedHint",
  proxyRunning: "mobilePreflight.gaps.proxyRunningHint",
  localIp: "mobilePreflight.gaps.localIpHint",
};

function MobilePreflightPanel({ gaps }: { gaps: readonly MobilePreflightGap[] }) {
  const { t } = useI18n();

  return (
    <Alert severity="warning">
      <AlertTitle>{t("mobilePreflight.title")}</AlertTitle>
      <Stack spacing={1} sx={{ mt: 0.5 }}>
        {gaps.map((gap) => (
          <Stack
            key={gap}
            direction="row"
            spacing={1}
            sx={{
              alignItems: "start",
            }}
          >
            <ErrorOutlineRoundedIcon sx={{ fontSize: 18, mt: 0.25, color: "warning.main" }} />
            <Stack spacing={0.25}>
              <Typography
                variant="body2"
                sx={{
                  fontWeight: 500,
                }}
              >
                {t(GAP_LABEL_KEYS[gap])}
              </Typography>
              <Typography
                variant="caption"
                sx={{
                  color: "text.secondary",
                }}
              >
                {t(GAP_HINT_KEYS[gap])}
              </Typography>
            </Stack>
          </Stack>
        ))}
      </Stack>
    </Alert>
  );
}

export function MobileSetupTab({
  proxyPort,
  proxyRunning,
  sslEnabled,
  hasCert,
  initialPanel,
  onPlatformChange,
  platformSetupRef,
  scrollRequestKey,
}: Props) {
  const { t } = useI18n();
  const { data: localIps, isLoading: ipsLoading } = useLocalIp();
  // Multi-adapter machines (VPN / virtual bridges) may rank an unreachable
  // address first; the user can switch to one the phone can actually reach.
  const [selectedIp, setSelectedIp] = useState<string | null>(null);
  const [activePlatform, setActivePlatform] = useState<MobilePlatform>(
    () => initialPanel ?? "android",
  );
  const localIp = resolveSelectedLocalIp(localIps, selectedIp);
  const certDownloadUrl =
    localIp && proxyRunning ? `http://${localIp}:${proxyPort}/aiproxy-ca.crt` : null;
  const proxyAddress = localIp ? `${localIp}:${proxyPort}` : null;

  const showCertQr = sslEnabled && hasCert && Boolean(certDownloadUrl);
  const showProxyQr = !sslEnabled && Boolean(proxyAddress);

  const preflight = computeMobilePreflight({
    hasCert,
    proxyRunning,
    localIp: localIp ?? null,
  });

  useEffect(() => {
    if (initialPanel) {
      setActivePlatform(initialPanel);
    }
  }, [initialPanel]);

  // The platform card only mounts after local-IP detection and the preflight
  // gate pass, so scrolling must wait for readiness instead of racing the
  // first render from the route effect.
  useEffect(() => {
    if (!initialPanel || ipsLoading || !preflight.ready) {
      return;
    }
    const target = platformSetupRef?.current;
    if (!target) {
      return;
    }
    const animationFrameId = window.requestAnimationFrame(() => {
      target.scrollIntoView({ behavior: "smooth", block: "start" });
    });
    return () => window.cancelAnimationFrame(animationFrameId);
  }, [initialPanel, ipsLoading, platformSetupRef, preflight.ready, scrollRequestKey]);

  const handlePlatformChange = (platform: MobilePlatform) => {
    setActivePlatform(platform);
    onPlatformChange?.(platform);
  };

  if (ipsLoading) {
    return (
      <SectionCard
        compact
        title={t("mobilePreflight.detectingTitle")}
        description={t("mobilePreflight.detectingBody")}
      >
        <Stack direction="row" spacing={1.25} sx={{ alignItems: "center" }}>
          <CircularProgress size={18} />
          <Typography variant="body2" sx={{ color: "text.secondary" }}>
            {t("common.states.detecting")}
          </Typography>
        </Stack>
      </SectionCard>
    );
  }

  // Preflight gate: until a cert exists, the proxy is running, and a local IP is
  // reachable, QR codes / ADB / Simulator panels would be useless or misleading.
  // Show a cohesive "complete these first" panel instead; unlock everything once ready.
  if (!preflight.ready) {
    return (
      <Stack spacing={1.5}>
        <MobilePreflightPanel gaps={preflight.gaps} />
      </Stack>
    );
  }

  return (
    <Stack spacing={1.5}>
      {proxyRunning && !sslEnabled && (
        <Alert severity="info">
          <AlertTitle>{t("certificatesPage.mobile.httpOnlyTitle")}</AlertTitle>
          {t("certificatesPage.mobile.httpOnlyBody")}
        </Alert>
      )}

      <Box
        sx={{
          alignItems: "start",
          display: "grid",
          gap: 1.5,
          gridTemplateColumns: {
            xs: "minmax(0, 1fr)",
            lg: "minmax(0, 1.12fr) minmax(340px, 0.88fr)",
          },
          gridTemplateAreas: {
            xs: '"network" "certificate" "platform" "verify"',
            lg: '"network certificate" "platform verify"',
          },
        }}
      >
        <Box sx={{ gridArea: "network", minWidth: 0 }}>
          <NetworkInfoPanel
            localIp={localIp ?? null}
            ips={localIps}
            ipsLoading={ipsLoading}
            onSelectIp={setSelectedIp}
            proxyPort={proxyPort}
            proxyAddress={proxyAddress}
          />
        </Box>

        {(showCertQr || showProxyQr) && (
          <Box sx={{ gridArea: "certificate", minWidth: 0 }}>
            <QrCodePanel
              certDownloadUrl={certDownloadUrl}
              proxyAddress={proxyAddress}
              sslEnabled={sslEnabled}
              hasCert={hasCert}
            />
          </Box>
        )}

        <Box ref={platformSetupRef} sx={{ gridArea: "platform", minWidth: 0, scrollMarginTop: 16 }}>
          <MobilePlatformSetupCard
            activePlatform={activePlatform}
            hasCert={hasCert}
            localIp={localIp ?? null}
            onPlatformChange={handlePlatformChange}
            proxyPort={proxyPort}
            proxyRunning={proxyRunning}
          />
        </Box>

        <Box sx={{ gridArea: "verify", minWidth: 0 }}>
          <MobileTrafficCheckCard proxyRunning={proxyRunning} />
        </Box>
      </Box>
    </Stack>
  );
}
