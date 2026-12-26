import { Alert, Box, Button, MenuItem, Select, Stack, Typography } from "@mui/material";
import { coerceAppError, type LiveGrpcFrame } from "@aiproxy/shared-types";
import { useState } from "react";

import {
  formatLiveGrpcPayload,
  getProtobufErrorHintKey,
  resolveDescriptorName,
  shortenSha256,
} from "@/hooks/protobuf/protobuf-helpers";
import { useLiveGrpcFrame, useProtobufDescriptorSets } from "@/hooks/protobuf/use-protobuf-queries";
import { useI18n } from "@/i18n";
import { fontFamilies } from "@/themes/fonts";
import { ProtobufFrameCard } from "./ProtobufFrameCard";

function previewHint(code: string) {
  switch (code) {
    case "PROTOBUF_TYPE_AMBIGUOUS":
      return "inspector.protobuf.live.multipleMatches";
    case "PROTOBUF_DESCRIPTOR_NOT_FOUND":
    case "PROTOBUF_MISSING_DESCRIPTOR":
    case "PROTOBUF_MISSING_TYPE":
      return "inspector.protobuf.live.missingDescriptor";
    default:
      return getProtobufErrorHintKey(code) ?? "inspector.protobuf.frames.decodeError";
  }
}

export function LiveGrpcFrameDetails({
  sessionId,
  frame,
}: {
  sessionId: string;
  frame: LiveGrpcFrame;
}) {
  const { t } = useI18n();
  const [previewRequested, setPreviewRequested] = useState(false);
  const [descriptorId, setDescriptorId] = useState("");
  const descriptors = useProtobufDescriptorSets();
  const selected = descriptors.data?.find((set) => set.id === descriptorId);
  const query = useLiveGrpcFrame({
    sessionId,
    sequence: frame.sequence,
    ...(previewRequested ? { allowUnconfirmedPreview: true } : {}),
    ...(previewRequested && descriptorId ? { descriptorSetId: descriptorId } : {}),
  });
  const detail = query.data;
  const preview = detail?.preview;
  const part = t(`inspector.protobuf.selection.parts.${frame.part}`);
  const name = resolveDescriptorName(descriptors.data, preview?.descriptorSetId);

  return (
    <Stack data-testid="grpc-live-detail" spacing={1} sx={{ minWidth: 0 }}>
      <Typography variant="subtitle2">
        {[
          `#${frame.sequence}`,
          part,
          t("inspector.protobuf.frames.index", { index: frame.index }),
          t("inspector.protobuf.frames.offset", { value: frame.offset }),
          t("common.tech.bytes", { value: frame.length }),
          frame.compressed
            ? t("inspector.protobuf.frames.compressed")
            : t("inspector.protobuf.frames.uncompressed"),
        ].join(" · ")}
      </Typography>
      {frame.kind === "data" && detail !== null ? (
        <Stack direction="row" sx={{ alignItems: "center", flexWrap: "wrap", gap: 1 }}>
          <Select
            displayEmpty
            inputProps={{ "aria-label": t("inspector.protobuf.manager.descriptorLabel") }}
            onChange={(event) => {
              setDescriptorId(event.target.value);
              setPreviewRequested(false);
            }}
            size="small"
            sx={{ maxWidth: "100%", typography: "body2" }}
            value={descriptorId}
          >
            <MenuItem value="">{t("inspector.protobuf.live.auto")}</MenuItem>
            {descriptorId && !selected ? (
              <MenuItem disabled value={descriptorId}>
                {t("inspector.protobuf.selection.unavailableDescriptorSet")}
              </MenuItem>
            ) : null}
            {descriptors.data?.map((set) => (
              <MenuItem key={set.id} value={set.id}>
                {set.name} · {shortenSha256(set.sha256)}
              </MenuItem>
            ))}
          </Select>
          <Button
            aria-pressed={previewRequested}
            disabled={Boolean(!previewRequested && descriptorId && !selected)}
            onClick={() => setPreviewRequested(!previewRequested)}
            size="small"
            variant="outlined"
          >
            {previewRequested
              ? t("inspector.protobuf.live.hidePreview")
              : t("inspector.protobuf.previewCandidate")}
          </Button>
        </Stack>
      ) : null}
      {query.isLoading ? (
        <Typography variant="body2">{t("common.states.loading")}</Typography>
      ) : null}
      {query.isError ? (
        <Alert
          action={
            <Button color="inherit" onClick={() => void query.refetch()} size="small">
              {t("common.actions.retry")}
            </Button>
          }
          severity="error"
        >
          {coerceAppError(query.error).message}
        </Alert>
      ) : null}
      {detail === null ? (
        <Alert severity="info">{t("inspector.protobuf.live.expired")}</Alert>
      ) : null}
      {detail?.previewError ? (
        <Alert severity="warning">
          {t(previewHint(detail.previewError))} · {detail.previewError}
        </Alert>
      ) : null}
      {preview ? (
        <>
          <Alert severity="warning">
            <Typography sx={{ fontWeight: 600, overflowWrap: "anywhere" }} variant="body2">
              {t("inspector.protobuf.candidateLabel")} · {name ?? preview.descriptorSetId} ·{" "}
              {preview.messageType}
            </Typography>
            {t("inspector.protobuf.candidateNotice")}
            {preview.partial ? <div>{t("inspector.protobuf.coverage.partial")}</div> : null}
          </Alert>
          <ProtobufFrameCard frame={preview.frame} />
        </>
      ) : null}
      {detail ? (
        <Box>
          <Typography color="text.secondary" variant="caption">
            {t("inspector.protobuf.live.raw")}
            {frame.length > detail.hex.length / 2
              ? ` · ${t("inspector.protobuf.hex.truncated")}`
              : null}
          </Typography>
          <Box
            component="pre"
            sx={{
              bgcolor: "action.hover",
              borderRadius: 1,
              fontFamily: fontFamilies.mono,
              fontSize: 12,
              lineHeight: 1.5,
              m: 0,
              maxHeight: 220,
              overflow: "auto",
              p: 1,
            }}
          >
            {frame.length === 0
              ? t("inspector.protobuf.live.zeroBytes")
              : formatLiveGrpcPayload(detail.hex, frame.offset)}
          </Box>
        </Box>
      ) : null}
    </Stack>
  );
}
