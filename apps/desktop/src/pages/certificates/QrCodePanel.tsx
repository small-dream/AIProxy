import ContentCopyRoundedIcon from "@mui/icons-material/ContentCopyRounded";
import { Box, Button, Stack, Typography } from "@mui/material";
import { QRCodeSVG } from "qrcode.react";

import { SectionCard } from "@/components/shared/SectionCard";
import { useI18n } from "@/i18n";
import { copyText } from "@/lib/clipboard";
import { fontFamilies } from "@/themes/fonts";

import { StepBadge } from "@/components/shared/StepBadge";

type Props = {
  certDownloadUrl: string | null;
  proxyAddress: string | null;
  sslEnabled: boolean;
  hasCert: boolean;
};

export function QrCodePanel({ certDownloadUrl, proxyAddress, sslEnabled, hasCert }: Props) {
  const { t } = useI18n();

  const showCertQr = sslEnabled && hasCert && certDownloadUrl;
  const showProxyQr = !sslEnabled && proxyAddress;
  const qrValue = showCertQr ? certDownloadUrl : showProxyQr ? `proxy:${proxyAddress}` : null;

  if (!qrValue) {
    return null;
  }

  const handleCopyCertificateUrl = () => {
    if (!certDownloadUrl) return;
    void copyText(certDownloadUrl, {
      successMessage: t("contextMenu.copiedToClipboard"),
      failureMessage: t("contextMenu.copyFailed"),
    });
  };

  return (
    <SectionCard
      compact
      title={
        showCertQr
          ? t("certificatesPage.mobile.certificateQrTitle")
          : t("certificatesPage.mobile.proxyQrTitle")
      }
      description={
        showCertQr
          ? t("certificatesPage.mobile.certificateQrDescription")
          : t("certificatesPage.mobile.proxyQrDescription")
      }
      leading={<StepBadge step={2} />}
    >
      <Stack
        direction={{ xs: "column", sm: "row" }}
        spacing={2}
        sx={{ alignItems: { xs: "center", sm: "flex-start" } }}
      >
        <Box
          sx={{
            alignItems: "center",
            alignSelf: { xs: "center", sm: "flex-start" },
            bgcolor: "common.white",
            border: "1px solid",
            borderColor: "divider",
            borderRadius: 1.5,
            display: "inline-flex",
            flexShrink: 0,
            justifyContent: "center",
            p: 1.5,
          }}
        >
          <QRCodeSVG value={qrValue} size={108} />
        </Box>

        <Stack spacing={1} sx={{ flex: 1, minWidth: 0, width: "100%" }}>
          <Typography variant="subtitle2">
            {showCertQr
              ? t("certificatesPage.mobile.certificateQrScanLabel")
              : t("certificatesPage.mobile.proxyQrScanLabel")}
          </Typography>

          {showCertQr && certDownloadUrl ? (
            <Stack
              direction={{ xs: "column", sm: "row" }}
              spacing={1}
              sx={{ alignItems: { xs: "stretch", sm: "center" } }}
            >
              <Typography
                variant="body2"
                sx={{
                  color: "text.secondary",
                  flex: 1,
                  fontFamily: fontFamilies.mono,
                  fontSize: 12,
                  minWidth: 0,
                  wordBreak: "break-all",
                }}
              >
                {certDownloadUrl}
              </Typography>
              <Button
                variant="outlined"
                size="small"
                startIcon={<ContentCopyRoundedIcon fontSize="small" />}
                onClick={handleCopyCertificateUrl}
                sx={{ alignSelf: { xs: "flex-start", sm: "center" }, flexShrink: 0 }}
              >
                {t("certificatesPage.mobile.copyCertificateUrl")}
              </Button>
            </Stack>
          ) : proxyAddress ? (
            <Typography
              variant="body2"
              sx={{
                color: "text.secondary",
                fontFamily: fontFamilies.mono,
                wordBreak: "break-all",
              }}
            >
              {proxyAddress}
            </Typography>
          ) : null}
        </Stack>
      </Stack>
    </SectionCard>
  );
}
