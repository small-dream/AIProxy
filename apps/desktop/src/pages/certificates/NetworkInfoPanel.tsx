import ContentCopyRoundedIcon from "@mui/icons-material/ContentCopyRounded";
import { Box, Button, Chip, MenuItem, Select, Stack, Typography } from "@mui/material";
import { alpha } from "@mui/material/styles";

import { SectionCard } from "@/components/shared/SectionCard";
import { useI18n } from "@/i18n";
import { copyText } from "@/lib/clipboard";
import { fontFamilies } from "@/themes/fonts";

import { StepBadge } from "@/components/shared/StepBadge";

type Props = {
  localIp: string | null;
  /** Full detected address list; drives the multi-adapter switcher. */
  ips?: readonly string[] | undefined;
  ipsLoading: boolean;
  onSelectIp?: (ip: string) => void;
  proxyPort: number;
  proxyAddress: string | null;
};

export function NetworkInfoPanel({
  localIp,
  ips,
  ipsLoading,
  onSelectIp,
  proxyPort,
  proxyAddress,
}: Props) {
  const { t } = useI18n();

  const handleCopyProxy = () => {
    if (!proxyAddress) return;
    void copyText(proxyAddress, {
      successMessage: t("contextMenu.copiedToClipboard"),
      failureMessage: t("contextMenu.copyFailed"),
    });
  };

  const canSwitchIp = !ipsLoading && !!localIp && !!ips && ips.length > 1 && !!onSelectIp;

  return (
    <SectionCard
      compact
      title={t("certificatesPage.mobile.connectProxyTitle")}
      description={t("certificatesPage.mobile.connectProxyDescription")}
      leading={<StepBadge step={1} />}
    >
      <Stack spacing={1.5}>
        <Box
          sx={(theme) => ({
            alignItems: { xs: "stretch", sm: "center" },
            bgcolor: alpha(theme.palette.primary.main, theme.palette.mode === "dark" ? 0.12 : 0.05),
            border: "1px solid",
            borderColor: alpha(
              theme.palette.primary.main,
              theme.palette.mode === "dark" ? 0.35 : 0.22,
            ),
            borderRadius: 1.25,
            display: "flex",
            flexDirection: { xs: "column", sm: "row" },
            gap: 1.25,
            justifyContent: "space-between",
            p: 1.5,
          })}
        >
          <Box sx={{ minWidth: 0 }}>
            <Typography variant="caption" sx={{ color: "text.secondary", display: "block" }}>
              {t("certificatesPage.mobile.wifiProxy")}
            </Typography>
            {proxyAddress ? (
              <Typography
                sx={{
                  color: "primary.main",
                  fontFamily: fontFamilies.mono,
                  fontSize: 18,
                  fontWeight: 700,
                  lineHeight: 1.4,
                  wordBreak: "break-all",
                }}
              >
                {proxyAddress}
              </Typography>
            ) : (
              <Chip label={t("common.states.na")} size="small" />
            )}
          </Box>
          {proxyAddress ? (
            <Button
              aria-label={t("certificatesPage.mobile.copyProxyAddress")}
              variant="contained"
              size="small"
              startIcon={<ContentCopyRoundedIcon fontSize="small" />}
              onClick={handleCopyProxy}
              sx={{ alignSelf: { xs: "flex-start", sm: "center" }, flexShrink: 0 }}
            >
              {t("certificatesPage.mobile.copyAction")}
            </Button>
          ) : null}
        </Box>

        <Stack
          direction={{ xs: "column", sm: "row" }}
          spacing={{ xs: 1, sm: 2 }}
          sx={{ alignItems: { xs: "stretch", sm: "center" } }}
        >
          <Stack direction="row" spacing={1} sx={{ alignItems: "center", flex: 1, minWidth: 0 }}>
            <Typography variant="body2" sx={{ color: "text.secondary", flexShrink: 0 }}>
              {t("certificatesPage.mobile.localIp")}
            </Typography>
            {ipsLoading ? (
              <Chip label={t("common.states.detecting")} size="small" />
            ) : canSwitchIp ? (
              <Select
                size="small"
                value={localIp}
                onChange={(event) => onSelectIp(event.target.value)}
                title={t("certificatesPage.mobile.interfaceLabel")}
                sx={{
                  flex: 1,
                  fontFamily: fontFamilies.mono,
                  fontWeight: 600,
                  maxWidth: 240,
                  minWidth: 160,
                  "& .MuiSelect-select": {
                    fontFamily: fontFamilies.mono,
                    fontWeight: 600,
                  },
                }}
              >
                {ips.map((ip) => (
                  <MenuItem key={ip} value={ip} sx={{ fontFamily: fontFamilies.mono }}>
                    {ip}
                  </MenuItem>
                ))}
              </Select>
            ) : localIp ? (
              <Typography variant="body2" sx={{ fontFamily: fontFamilies.mono, fontWeight: 600 }}>
                {localIp}
              </Typography>
            ) : (
              <Chip label={t("common.states.notDetected")} color="error" size="small" />
            )}
          </Stack>

          <Stack direction="row" spacing={1} sx={{ alignItems: "center", flexShrink: 0 }}>
            <Typography variant="body2" sx={{ color: "text.secondary" }}>
              {t("certificatesPage.mobile.proxyPort")}
            </Typography>
            <Typography variant="body2" sx={{ fontFamily: fontFamilies.mono, fontWeight: 600 }}>
              {proxyPort}
            </Typography>
          </Stack>
        </Stack>

        {canSwitchIp ? (
          <Typography variant="caption" sx={{ color: "text.secondary" }}>
            {t("certificatesPage.mobile.interfaceLabel")}
          </Typography>
        ) : null}
      </Stack>
    </SectionCard>
  );
}
