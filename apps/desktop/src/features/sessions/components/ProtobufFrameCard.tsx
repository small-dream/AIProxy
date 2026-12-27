import { Box, Chip, Paper, Stack, Typography } from "@mui/material";
import type { BodyReference, ProtobufFrame, ProtobufFramingInfo } from "@aiproxy/shared-types";
import { useMemo } from "react";

import { useI18n } from "@/i18n";
import { fontFamilies } from "@/themes/fonts";

import { buildFrameHexPreview, formatHexPreviewRows } from "@/hooks/protobuf/protobuf-helpers";
import { SessionInspectorJsonTree } from "./SessionInspectorJsonTree";
import type { JsonValue } from "./session-inspector.helpers";

export type ProtobufFrameCardProps = {
  body?: BodyReference | undefined;
  fit?: boolean;
  frame: ProtobufFrame;
  framing?: ProtobufFramingInfo | undefined;
  showHexPreview?: boolean;
};

export function ProtobufFrameCard({
  body,
  fit = false,
  frame,
  framing,
  showHexPreview = false,
}: ProtobufFrameCardProps) {
  const { t } = useI18n();
  const hexPreview = useMemo(
    () => (showHexPreview ? buildFrameHexPreview(body, frame, framing) : undefined),
    [body, frame, framing, showHexPreview],
  );
  const hexRows = useMemo(
    () => (hexPreview ? formatHexPreviewRows(hexPreview.bytes, hexPreview.startOffset) : []),
    [hexPreview],
  );

  const isTrailer = frame.kind === "trailer";
  const hasError = Boolean(frame.error);
  const decodedValue = frame.decoded as JsonValue | null;

  return (
    <Box
      data-testid={`protobuf-frame-card-${frame.index}`}
      sx={{
        flex: fit ? "1 1 auto" : undefined,
        minHeight: 0,
      }}
    >
      <Paper
        elevation={0}
        sx={(theme) => ({
          border: `1px solid ${theme.palette.divider}`,
          borderRadius: 1,
          p: 1.25,
        })}
        variant="outlined"
      >
        <Stack spacing={0.75}>
          <Stack
            direction="row"
            spacing={1}
            sx={{ alignItems: "center", flexWrap: "wrap", rowGap: 0.5 }}
          >
            <Typography sx={{ fontWeight: 600 }} variant="body2">
              {t("inspector.protobuf.frames.index", { index: frame.index })}
            </Typography>
            <Chip
              color={isTrailer ? "default" : "primary"}
              label={
                isTrailer
                  ? t("inspector.protobuf.frames.kindTrailer")
                  : t("inspector.protobuf.frames.kindData")
              }
              size="small"
              variant="outlined"
            />
            <Typography color="text.secondary" variant="caption">
              {t("inspector.protobuf.frames.offset", { value: frame.offset })}
            </Typography>
            <Typography color="text.secondary" variant="caption">
              {t("inspector.protobuf.frames.length", { value: frame.length })}
            </Typography>
            <Typography color="text.secondary" variant="caption">
              {frame.compressed
                ? t("inspector.protobuf.frames.compressed")
                : t("inspector.protobuf.frames.uncompressed")}
            </Typography>
          </Stack>

          {isTrailer ? (
            <Typography color="text.secondary" variant="body2">
              {t("inspector.protobuf.frames.trailerPlaceholder")}
            </Typography>
          ) : hasError && frame.error ? (
            <Stack spacing={0.25}>
              <Typography color="error.main" variant="body2">
                {t("inspector.protobuf.frames.decodeError")}
              </Typography>
              <Typography variant="body2">
                {t("inspector.protobuf.frames.errorCode", { code: frame.error.code })}
              </Typography>
              <Typography variant="body2">
                {t("inspector.protobuf.frames.errorMessage", {
                  message: frame.error.message,
                })}
              </Typography>
              {frame.error.offset !== undefined ? (
                <Typography color="text.secondary" variant="caption">
                  {t("inspector.protobuf.frames.errorOffset", {
                    offset: frame.error.offset,
                  })}
                </Typography>
              ) : null}
              <Typography color="text.secondary" variant="caption">
                {t("inspector.protobuf.frames.emptyFramePlaceholder")}
              </Typography>
            </Stack>
          ) : decodedValue === null || decodedValue === undefined ? (
            <Typography color="text.secondary" variant="body2">
              {t("inspector.protobuf.frames.emptyFramePlaceholder")}
            </Typography>
          ) : (
            <Box sx={{ maxHeight: fit ? 320 : 280, minHeight: 0, overflow: "auto" }}>
              <SessionInspectorJsonTree searchQuery="" value={decodedValue} />
            </Box>
          )}

          {showHexPreview ? (
            <Box
              data-testid={`protobuf-frame-hex-${frame.index}`}
              sx={(theme) => ({
                borderTop: `1px dashed ${theme.palette.divider}`,
                pt: 0.75,
              })}
            >
              {hexPreview ? (
                <Stack spacing={0.5}>
                  <Stack
                    direction="row"
                    spacing={0.75}
                    sx={{ alignItems: "center", flexWrap: "wrap", rowGap: 0.25 }}
                  >
                    <Typography color="text.secondary" variant="caption">
                      {t("inspector.protobuf.hex.frameCaption")}
                    </Typography>
                    {hexPreview.truncated ? (
                      <Chip
                        color="warning"
                        label={t("inspector.protobuf.hex.truncated")}
                        size="small"
                        variant="outlined"
                      />
                    ) : null}
                  </Stack>
                  <Box
                    component="pre"
                    data-testid="protobuf-frame-hex-content"
                    sx={{
                      fontFamily: fontFamilies.mono,
                      fontSize: 11.5,
                      lineHeight: 1.5,
                      m: 0,
                      overflowX: "auto",
                      whiteSpace: "pre",
                    }}
                  >
                    {hexRows.map((row) => `${row.offset}  ${row.hex}  ${row.ascii}`).join("\n")}
                  </Box>
                </Stack>
              ) : (
                <Typography color="text.secondary" variant="caption">
                  {t("inspector.protobuf.hex.frameUnavailable")}
                </Typography>
              )}
            </Box>
          ) : null}
        </Stack>
      </Paper>
    </Box>
  );
}
