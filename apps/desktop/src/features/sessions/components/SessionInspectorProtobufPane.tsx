import { Alert, Box, Button, Chip, Paper, Stack, Typography } from "@mui/material";
import { useQueryClient } from "@tanstack/react-query";
import type {
  BodyReference,
  ProtobufDecodeResult,
  ProtobufPart,
  ProtobufSelection,
  SessionDetail,
  SessionSummary,
  TypeResolution,
} from "@aiproxy/shared-types";
import { coerceAppError } from "@aiproxy/shared-types";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { useI18n, type TranslationKey } from "@/i18n";
import { fontFamilies } from "@/themes/fonts";
import { ensureSessionDetailContent } from "@/features/sessions/session-detail-content";
import { logDevError } from "@/services/logger/dev-logger";

import {
  BODY_AVAILABILITY_LABEL_KEYS,
  BODY_AVAILABILITY_REASON_KEYS,
  BODY_LAYER_SOURCE_LABEL_KEYS,
  FRAMING_KIND_LABEL_KEYS,
  PROTOBUF_RESOLUTION_DESCRIPTION_KEYS,
  PROTOBUF_RESOLUTION_LABEL_KEYS,
  buildBodyPrefixHexPreview,
  describeGrpcStatus,
  formatCompactByteSize,
  formatHexPreviewRows,
  getProtobufCoverageReasons,
  getProtobufErrorHintKey,
  isGrpcProtobufSession,
  isPartialProtobufResult,
  isResolvedProtobufResolution,
  resolveDescriptorName,
  shortenSha256,
} from "@/hooks/protobuf/protobuf-helpers";
import {
  useProtobufDecodeQuery,
  useProtobufDescriptorSets,
  useProtobufSessionBindings,
} from "@/hooks/protobuf/use-protobuf-queries";
import { useSessionCompletionSequence } from "@/hooks/protobuf/use-session-completion";
import { LiveGrpcTimeline } from "./LiveGrpcTimeline";
import { ProtobufDescriptorManagerDialog } from "./ProtobufDescriptorManagerDialog";
import { ProtobufFrameCard } from "./ProtobufFrameCard";
import { InspectorScrollArea } from "./SessionInspectorShared";

export type SessionInspectorProtobufPaneProps = {
  detail: SessionDetail | undefined;
  part: ProtobufPart;
  session: SessionSummary;
};

const RESOLUTION_CHIP_COLORS: Record<TypeResolution, "default" | "success" | "warning" | "error"> =
  {
    ambiguous: "warning",
    candidate: "warning",
    confirmed: "success",
    missingDescriptor: "warning",
    missingType: "warning",
    unconfirmedType: "warning",
    unsupported: "error",
  };

function hasLocalBodyBytes(body: BodyReference | undefined): body is BodyReference {
  if (!body) return false;
  if (body.base64Text !== undefined && body.base64Text.length > 0) return true;
  return body.inlineText !== undefined && body.inlineText.length > 0;
}

function decodeFailureAlert(error: unknown, onRetry: () => void, retrying: boolean) {
  return <DecodeFailureAlert error={error} onRetry={onRetry} retrying={retrying} />;
}

function DecodeFailureAlert({
  error,
  onRetry,
  retrying,
}: {
  error: unknown;
  onRetry: () => void;
  retrying: boolean;
}) {
  const { t } = useI18n();
  const appError = coerceAppError(error);
  const hintKey = getProtobufErrorHintKey(appError.code);

  return (
    <Alert
      action={
        <Button color="inherit" disabled={retrying} onClick={onRetry} size="small">
          {t("common.actions.retry")}
        </Button>
      }
      data-testid="protobuf-decode-error"
      severity="error"
    >
      <Stack spacing={0.25}>
        <Typography sx={{ fontWeight: 600 }} variant="body2">
          {t("inspector.protobuf.error.title")}
        </Typography>
        <Typography variant="body2">{appError.message}</Typography>
        <Typography color="text.secondary" variant="caption">
          {t("inspector.protobuf.error.code", { code: appError.code })}
        </Typography>
        {hintKey ? (
          <Typography color="text.secondary" variant="caption">
            {t(hintKey)}
          </Typography>
        ) : null}
      </Stack>
    </Alert>
  );
}

function SelectionDetails({
  descriptorSets,
  part,
  selection,
}: {
  descriptorSets: ReturnType<typeof useProtobufDescriptorSets>["data"];
  part: ProtobufPart;
  selection: ProtobufSelection | undefined;
}) {
  const { t } = useI18n();
  const partLabel = t(`inspector.protobuf.selection.parts.${part}` as TranslationKey);

  if (!selection) {
    return (
      <Typography color="text.secondary" variant="caption">
        {t("inspector.protobuf.selection.title")}: {partLabel}
      </Typography>
    );
  }

  const descriptorName = resolveDescriptorName(descriptorSets, selection.descriptorSetId);
  const rows: Array<{ label: string; value: string; mono?: boolean; title?: string }> = [];

  if (selection.descriptorSetId) {
    rows.push({
      label: t("inspector.protobuf.selection.descriptorSet"),
      value:
        descriptorName ??
        (descriptorSets
          ? t("inspector.protobuf.selection.unavailableDescriptorSet")
          : selection.descriptorSetId),
    });
  }
  if (selection.sha256) {
    rows.push({
      label: t("inspector.protobuf.selection.sha256"),
      mono: true,
      title: selection.sha256,
      value: shortenSha256(selection.sha256),
    });
  }
  if (selection.messageType) {
    rows.push({
      label: t("inspector.protobuf.selection.messageType"),
      value: selection.messageType,
    });
  }
  if (selection.service) {
    rows.push({ label: t("inspector.protobuf.selection.service"), value: selection.service });
  }
  if (selection.method) {
    rows.push({ label: t("inspector.protobuf.selection.method"), value: selection.method });
  }
  if (selection.source) {
    rows.push({ label: t("inspector.protobuf.selection.source"), value: selection.source });
  }
  rows.push({ label: t("inspector.protobuf.selection.title"), value: partLabel });

  return (
    <Paper
      data-testid="protobuf-selection-details"
      elevation={0}
      sx={(theme) => ({
        border: `1px solid ${theme.palette.divider}`,
        borderRadius: 1,
        p: 1,
      })}
      variant="outlined"
    >
      <Stack spacing={0.25}>
        {rows.map((row) => (
          <Stack
            direction="row"
            key={`${row.label}:${row.value}`}
            spacing={1}
            sx={{ alignItems: "baseline", minWidth: 0 }}
          >
            <Typography
              color="text.secondary"
              sx={{ flex: "0 0 auto", minWidth: 96 }}
              variant="caption"
            >
              {row.label}
            </Typography>
            <Typography
              sx={{
                fontFamily: row.mono ? fontFamilies.mono : undefined,
                fontSize: row.mono ? 11.5 : undefined,
                wordBreak: "break-word",
              }}
              title={row.title}
              variant="caption"
            >
              {row.value}
            </Typography>
          </Stack>
        ))}
      </Stack>
    </Paper>
  );
}

function GrpcStatusAlert({ result }: { result: ProtobufDecodeResult }) {
  const { t } = useI18n();
  const summary = useMemo(() => describeGrpcStatus(result), [result]);

  if (!summary) return null;

  const headline = t(summary.headlineKey, { code: summary.code ?? "?" });

  return (
    <Alert data-testid="protobuf-grpc-status" severity={summary.severity}>
      <Stack spacing={0.25}>
        <Typography sx={{ fontWeight: 600 }} variant="body2">
          {t("inspector.protobuf.status.title")}
        </Typography>
        <Typography variant="body2">{headline}</Typography>
        <Typography color="text.secondary" variant="caption">
          {t("inspector.protobuf.status.terminationLabel", {
            trust: t(summary.trustKey),
          })}
        </Typography>
        {summary.name ? (
          <Typography color="text.secondary" variant="caption">
            {t("inspector.protobuf.status.name", { name: summary.name })}
          </Typography>
        ) : null}
        {summary.message ? (
          <Typography color="text.secondary" variant="caption">
            {t("inspector.protobuf.status.message", { message: summary.message })}
          </Typography>
        ) : null}
        {summary.source ? (
          <Typography color="text.secondary" variant="caption">
            {t("inspector.protobuf.status.source", { source: summary.source })}
          </Typography>
        ) : null}
        {summary.reason ? (
          <Typography color="text.secondary" variant="caption">
            {t("inspector.protobuf.status.reason", { reason: summary.reason })}
          </Typography>
        ) : null}
        {summary.detailsLength !== undefined ? (
          <Typography color="text.secondary" variant="caption">
            {t("inspector.protobuf.status.details", { bytes: summary.detailsLength })}
          </Typography>
        ) : null}
      </Stack>
    </Alert>
  );
}

export function SessionInspectorProtobufPane({
  detail,
  part,
  session,
}: SessionInspectorProtobufPaneProps) {
  const { t } = useI18n();
  const queryClient = useQueryClient();
  const [managerOpen, setManagerOpen] = useState(false);
  const [previewRequested, setPreviewRequested] = useState(false);
  const [hexPreviewOpen, setHexPreviewOpen] = useState(false);
  const [loadedHexBody, setLoadedHexBody] = useState<BodyReference | undefined>();
  const [hexLoadState, setHexLoadState] = useState<"idle" | "loading" | "failed">("idle");
  const hexLoadTokenRef = useRef(0);

  const completionSequence = useSessionCompletionSequence(session.id);
  const completed = completionSequence !== undefined;
  const isGrpc = isGrpcProtobufSession(session, detail);
  const bindingsQuery = useProtobufSessionBindings(session.id);
  const descriptorSetsQuery = useProtobufDescriptorSets();
  const binding = bindingsQuery.data?.find((entry) => entry.part === part);
  const previewActive = completed && !binding && previewRequested && isGrpc;
  const decodeQuery = useProtobufDecodeQuery(
    completed
      ? {
          sessionId: session.id,
          part,
          ...(previewActive ? { allowUnconfirmedPreview: true } : {}),
        }
      : null,
  );
  const result = decodeQuery.data;
  const detailBody = part === "request" ? detail?.requestBody : detail?.responseBody;
  const effectiveHexBody = hasLocalBodyBytes(detailBody) ? detailBody : loadedHexBody;

  useEffect(() => {
    hexLoadTokenRef.current += 1;
    setPreviewRequested(false);
    setHexPreviewOpen(false);
    setLoadedHexBody(undefined);
    setHexLoadState("idle");
  }, [part, session.id]);

  useEffect(() => {
    if (binding) {
      setPreviewRequested(false);
    }
  }, [binding]);

  const loadHexBody = useCallback(async () => {
    const deferredBase64 =
      part === "request"
        ? detail?.requestBody?.base64Deferred
        : detail?.responseBody?.base64Deferred;
    const deferredText =
      part === "request" ? detail?.requestBody?.textDeferred : detail?.responseBody?.textDeferred;
    const request =
      part === "request"
        ? {
            ...(deferredBase64 ? { includeRequestBodyBase64: true } : {}),
            ...(deferredText ? { includeRequestBodyText: true } : {}),
          }
        : {
            ...(deferredBase64 ? { includeResponseBodyBase64: true } : {}),
            ...(deferredText ? { includeResponseBodyText: true } : {}),
          };
    if (!deferredBase64 && !deferredText) {
      return;
    }

    const token = ++hexLoadTokenRef.current;
    setHexLoadState("loading");
    try {
      const nextDetail = await ensureSessionDetailContent(queryClient, session.id, request);
      if (hexLoadTokenRef.current !== token) return;
      const nextBody = part === "request" ? nextDetail.requestBody : nextDetail.responseBody;
      setLoadedHexBody(hasLocalBodyBytes(nextBody) ? nextBody : undefined);
      setHexLoadState("idle");
    } catch (error) {
      if (hexLoadTokenRef.current !== token) return;
      logDevError("ui.sessions", "protobuf_hex_body_load_failed", {
        error: coerceAppError(error).message,
        part,
        sessionId: session.id,
      });
      setHexLoadState("failed");
    }
  }, [detail, part, queryClient, session.id]);

  function handleToggleHexPreview() {
    const nextOpen = !hexPreviewOpen;
    setHexPreviewOpen(nextOpen);
    if (nextOpen && !effectiveHexBody) {
      void loadHexBody();
    }
  }

  const bodyHexPreview = useMemo(
    () => (hexPreviewOpen ? buildBodyPrefixHexPreview(effectiveHexBody) : undefined),
    [effectiveHexBody, hexPreviewOpen],
  );
  const bodyHexRows = useMemo(
    () =>
      bodyHexPreview ? formatHexPreviewRows(bodyHexPreview.bytes, bodyHexPreview.startOffset) : [],
    [bodyHexPreview],
  );

  const availabilityLabel = result
    ? t(BODY_AVAILABILITY_LABEL_KEYS[result.bodyAvailability])
    : undefined;
  const availabilityReason = result?.bodyAvailabilityReason;
  const availabilityReasonKey = availabilityReason
    ? BODY_AVAILABILITY_REASON_KEYS[availabilityReason]
    : undefined;
  const coverageReasons = result ? getProtobufCoverageReasons(result.bodyCoverage.reasons) : [];
  const partial = result ? isPartialProtobufResult(result) : false;
  const resolved = result ? isResolvedProtobufResolution(result.resolution) : false;
  const resultSelection: ProtobufSelection | undefined = result
    ? (result.selection ??
      (result.resolution === "confirmed" && binding
        ? {
            descriptorSetId: binding.descriptorSetId,
            sha256: binding.descriptorSha256,
            messageType: binding.messageType,
            ...(binding.serviceName ? { service: binding.serviceName } : {}),
            ...(binding.methodName ? { method: binding.methodName } : {}),
            source: "sessionBinding",
          }
        : undefined))
    : undefined;

  return (
    <>
      <InspectorScrollArea>
        <Stack spacing={1.25} sx={{ pb: 1, pr: 0.5 }}>
          <Stack
            direction="row"
            spacing={1}
            sx={{
              alignItems: "center",
              flexWrap: "wrap",
              justifyContent: "space-between",
              rowGap: 0.5,
            }}
          >
            <Typography variant="subtitle2">{t("inspector.protobuf.title")}</Typography>
            <Button onClick={() => setManagerOpen(true)} size="small" variant="outlined">
              {t("inspector.protobuf.manageDescriptors")}
            </Button>
          </Stack>

          {!completed ? (
            <Box data-testid="protobuf-incomplete">
              {isGrpc ? (
                <LiveGrpcTimeline key={session.id} sessionId={session.id} />
              ) : (
                <Alert severity="info">{t("inspector.protobuf.incomplete")}</Alert>
              )}
            </Box>
          ) : (
            <>
              {bindingsQuery.isLoading && !bindingsQuery.data ? (
                <Typography
                  color="text.secondary"
                  data-testid="protobuf-bindings-loading"
                  variant="body2"
                >
                  {t("inspector.protobuf.loadingBindings")}
                </Typography>
              ) : null}

              {bindingsQuery.isError && !bindingsQuery.data ? (
                <Alert
                  action={
                    <Button
                      color="inherit"
                      onClick={() => void bindingsQuery.refetch()}
                      size="small"
                    >
                      {t("common.actions.retry")}
                    </Button>
                  }
                  data-testid="protobuf-bindings-error"
                  severity="error"
                >
                  <Stack spacing={0.25}>
                    <Typography variant="body2">
                      {t("inspector.protobuf.bindingsLoadFailed")}
                    </Typography>
                    <Typography variant="body2">
                      {coerceAppError(bindingsQuery.error).message}
                    </Typography>
                  </Stack>
                </Alert>
              ) : null}

              {!binding && !bindingsQuery.isLoading && !bindingsQuery.isError ? (
                <Stack spacing={0.75} data-testid="protobuf-bindings-required">
                  <Alert severity="info">{t("inspector.protobuf.bindingsRequired")}</Alert>
                  {!isGrpc ? (
                    <Typography color="text.secondary" variant="caption">
                      {t("inspector.protobuf.bareProtobufHint")}
                    </Typography>
                  ) : null}
                  <Stack direction="row" spacing={1} sx={{ flexWrap: "wrap", rowGap: 0.5 }}>
                    <Button onClick={() => setManagerOpen(true)} size="small" variant="contained">
                      {t("inspector.protobuf.manageAndConfirm")}
                    </Button>
                    {isGrpc && !previewRequested ? (
                      <Button
                        onClick={() => setPreviewRequested(true)}
                        size="small"
                        variant="outlined"
                      >
                        {t("inspector.protobuf.previewCandidate")}
                      </Button>
                    ) : null}
                  </Stack>
                </Stack>
              ) : null}

              {bindingsQuery.isError && bindingsQuery.data && !binding ? (
                <Alert
                  action={
                    <Button
                      color="inherit"
                      onClick={() => void bindingsQuery.refetch()}
                      size="small"
                    >
                      {t("common.actions.retry")}
                    </Button>
                  }
                  severity="error"
                >
                  {t("inspector.protobuf.bindingsLoadFailed")}
                </Alert>
              ) : null}

              {previewActive && !result ? (
                <Alert data-testid="protobuf-candidate-banner" severity="warning">
                  <Stack spacing={0.25}>
                    <Typography sx={{ fontWeight: 600 }} variant="body2">
                      {t("inspector.protobuf.candidateLabel")}
                    </Typography>
                    <Typography variant="caption">
                      {t("inspector.protobuf.candidateNotice")}
                    </Typography>
                  </Stack>
                </Alert>
              ) : null}

              {decodeQuery.isLoading && completed ? (
                <Typography color="text.secondary" data-testid="protobuf-decoding" variant="body2">
                  {t("inspector.protobuf.decoding")}
                </Typography>
              ) : null}

              {decodeQuery.isError
                ? decodeFailureAlert(
                    decodeQuery.error,
                    () => void decodeQuery.refetch(),
                    decodeQuery.isFetching,
                  )
                : null}

              {result ? (
                <Stack spacing={1.25} data-testid="protobuf-decoded-result">
                  {result.resolution === "candidate" ? (
                    <Alert data-testid="protobuf-candidate-notice" severity="warning">
                      <Stack spacing={0.25}>
                        <Typography sx={{ fontWeight: 600 }} variant="body2">
                          {t("inspector.protobuf.candidateLabel")}
                        </Typography>
                        <Typography variant="caption">
                          {t("inspector.protobuf.candidateNotice")}
                        </Typography>
                      </Stack>
                    </Alert>
                  ) : result.resolution !== "confirmed" ? (
                    <Alert
                      data-testid="protobuf-resolution-alert"
                      severity={result.resolution === "unsupported" ? "error" : "warning"}
                    >
                      <Stack spacing={0.25}>
                        <Typography sx={{ fontWeight: 600 }} variant="body2">
                          {t(PROTOBUF_RESOLUTION_LABEL_KEYS[result.resolution])}
                        </Typography>
                        {PROTOBUF_RESOLUTION_DESCRIPTION_KEYS[result.resolution] ? (
                          <Typography variant="caption">
                            {t(PROTOBUF_RESOLUTION_DESCRIPTION_KEYS[result.resolution])}
                          </Typography>
                        ) : null}
                      </Stack>
                    </Alert>
                  ) : null}

                  <Stack spacing={0.75} data-testid="protobuf-resolution">
                    <Stack
                      direction="row"
                      spacing={0.75}
                      sx={{ alignItems: "center", flexWrap: "wrap", rowGap: 0.5 }}
                    >
                      <Typography variant="subtitle2">
                        {t("inspector.protobuf.selection.title")}
                      </Typography>
                      <Chip
                        color={RESOLUTION_CHIP_COLORS[result.resolution]}
                        data-testid="protobuf-resolution-chip"
                        label={t(PROTOBUF_RESOLUTION_LABEL_KEYS[result.resolution])}
                        size="small"
                        variant={result.resolution === "confirmed" ? "filled" : "outlined"}
                      />
                    </Stack>
                    <SelectionDetails
                      descriptorSets={descriptorSetsQuery.data}
                      part={part}
                      selection={resultSelection}
                    />
                  </Stack>

                  <GrpcStatusAlert result={result} />

                  <Paper
                    elevation={0}
                    sx={(theme) => ({
                      border: `1px solid ${theme.palette.divider}`,
                      borderRadius: 1,
                      p: 1,
                    })}
                    variant="outlined"
                  >
                    <Stack spacing={0.75} data-testid="protobuf-coverage">
                      <Stack
                        direction="row"
                        spacing={0.75}
                        sx={{ alignItems: "center", flexWrap: "wrap", rowGap: 0.5 }}
                      >
                        <Typography variant="subtitle2">
                          {t("inspector.protobuf.coverage.title")}
                        </Typography>
                        {partial ? (
                          <Chip
                            color="warning"
                            data-testid="protobuf-partial-badge"
                            label={t("inspector.protobuf.coverage.partialBadge")}
                            size="small"
                          />
                        ) : null}
                      </Stack>
                      <Typography color="text.secondary" variant="caption">
                        {t("inspector.protobuf.availability.label", {
                          value: availabilityLabel ?? "",
                        })}
                      </Typography>
                      {availabilityReason ? (
                        <Typography color="text.secondary" variant="caption">
                          {t("inspector.protobuf.availability.reason", {
                            reason: availabilityReasonKey
                              ? t(availabilityReasonKey)
                              : availabilityReason,
                          })}
                        </Typography>
                      ) : null}
                      {partial ? (
                        <Alert data-testid="protobuf-partial-alert" severity="warning">
                          {t("inspector.protobuf.coverage.partial")}
                        </Alert>
                      ) : (
                        <Typography color="text.secondary" variant="caption">
                          {t("inspector.protobuf.coverage.complete")}
                        </Typography>
                      )}
                      {coverageReasons.map((reason) => (
                        <Typography color="text.secondary" key={reason.key} variant="caption">
                          • {t(reason.labelKey)}
                        </Typography>
                      ))}
                      {result.bodyCoverage.decodedDataFrameIndexes.length > 0 ? (
                        <Typography color="text.secondary" variant="caption">
                          {t("inspector.protobuf.coverage.decodedIndexes", {
                            indexes: result.bodyCoverage.decodedDataFrameIndexes.join(", "),
                          })}
                        </Typography>
                      ) : null}
                    </Stack>
                  </Paper>

                  {result.framing ? (
                    <Paper
                      elevation={0}
                      sx={(theme) => ({
                        border: `1px solid ${theme.palette.divider}`,
                        borderRadius: 1,
                        p: 1,
                      })}
                      variant="outlined"
                    >
                      <Stack spacing={0.25} data-testid="protobuf-framing">
                        <Typography variant="subtitle2">
                          {t("inspector.protobuf.framing.title")}
                        </Typography>
                        <Typography color="text.secondary" variant="caption">
                          {t("inspector.protobuf.framing.kindLabel", {
                            kind: t(FRAMING_KIND_LABEL_KEYS[result.framing.kind]),
                          })}
                        </Typography>
                        <Typography color="text.secondary" variant="caption">
                          {t("inspector.protobuf.framing.bodyLayerSourceLabel", {
                            source: t(BODY_LAYER_SOURCE_LABEL_KEYS[result.framing.bodyLayerSource]),
                          })}
                        </Typography>
                        <Typography color="text.secondary" variant="caption">
                          {t("inspector.protobuf.framing.originalSize", {
                            bytes: formatCompactByteSize(result.framing.originalBodySizeBytes),
                          })}
                        </Typography>
                        <Typography color="text.secondary" variant="caption">
                          {t("inspector.protobuf.framing.decodedTransportSize", {
                            bytes: formatCompactByteSize(result.framing.decodedTransportSizeBytes),
                          })}
                        </Typography>
                      </Stack>
                    </Paper>
                  ) : null}

                  <Stack spacing={0.75} data-testid="protobuf-hex-section">
                    <Box>
                      <Button
                        aria-pressed={hexPreviewOpen}
                        onClick={handleToggleHexPreview}
                        size="small"
                        variant="text"
                      >
                        {hexPreviewOpen
                          ? t("inspector.protobuf.hex.hide")
                          : t("inspector.protobuf.hex.show")}
                      </Button>
                    </Box>
                    {hexPreviewOpen ? (
                      <Paper
                        elevation={0}
                        sx={(theme) => ({
                          border: `1px solid ${theme.palette.divider}`,
                          borderRadius: 1,
                          p: 1,
                        })}
                        variant="outlined"
                      >
                        {hexLoadState === "loading" ? (
                          <Typography color="text.secondary" variant="body2">
                            {t("inspector.protobuf.hex.loading")}
                          </Typography>
                        ) : hexLoadState === "failed" ? (
                          <Alert severity="warning">{t("inspector.protobuf.hex.loadFailed")}</Alert>
                        ) : bodyHexPreview ? (
                          <Stack spacing={0.5}>
                            <Stack
                              direction="row"
                              spacing={0.75}
                              sx={{ alignItems: "center", flexWrap: "wrap", rowGap: 0.25 }}
                            >
                              <Typography color="text.secondary" variant="caption">
                                {t("inspector.protobuf.hex.caption")}
                              </Typography>
                              {bodyHexPreview.truncated ? (
                                <Chip
                                  color="warning"
                                  data-testid="protobuf-hex-truncated"
                                  label={t("inspector.protobuf.hex.truncated")}
                                  size="small"
                                  variant="outlined"
                                />
                              ) : null}
                            </Stack>
                            <Box
                              component="pre"
                              data-testid="protobuf-body-hex"
                              sx={{
                                fontFamily: fontFamilies.mono,
                                fontSize: 11.5,
                                lineHeight: 1.5,
                                m: 0,
                                overflowX: "auto",
                                whiteSpace: "pre",
                              }}
                            >
                              {bodyHexRows
                                .map((row) => `${row.offset}  ${row.hex}  ${row.ascii}`)
                                .join("\n")}
                            </Box>
                          </Stack>
                        ) : (
                          <Typography
                            color="text.secondary"
                            data-testid="protobuf-hex-unavailable"
                            variant="caption"
                          >
                            {t("inspector.protobuf.hex.unavailable")}
                          </Typography>
                        )}
                      </Paper>
                    ) : null}
                  </Stack>

                  {resolved ? (
                    result.bodyAvailability === "bodyUnavailable" ? null : result.frames.length >
                      0 ? (
                      <Stack spacing={1} data-testid="protobuf-frames">
                        <Typography variant="subtitle2">
                          {t("inspector.protobuf.frames.title", {
                            count: result.frames.length,
                          })}
                        </Typography>
                        {result.frames.map((frame, position) => (
                          <ProtobufFrameCard
                            body={effectiveHexBody}
                            frame={frame}
                            framing={result.framing}
                            key={`${frame.index}:${frame.kind}:${position}`}
                            showHexPreview={hexPreviewOpen}
                          />
                        ))}
                      </Stack>
                    ) : (
                      <Typography
                        color="text.secondary"
                        data-testid="protobuf-empty-frames"
                        variant="body2"
                      >
                        {result.bodyAvailability === "provablyEmpty"
                          ? t("inspector.protobuf.bodyEmpty")
                          : t("inspector.protobuf.frames.noFrames")}
                      </Typography>
                    )
                  ) : null}
                </Stack>
              ) : null}
            </>
          )}
        </Stack>
      </InspectorScrollArea>
      <ProtobufDescriptorManagerDialog
        onClose={() => setManagerOpen(false)}
        open={managerOpen}
        part={part}
        session={session}
      />
    </>
  );
}
