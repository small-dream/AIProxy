import CancelOutlinedIcon from "@mui/icons-material/CancelOutlined";
import PlayArrowRoundedIcon from "@mui/icons-material/PlayArrowRounded";
import SendRoundedIcon from "@mui/icons-material/SendRounded";
import StopCircleOutlinedIcon from "@mui/icons-material/StopCircleOutlined";
import {
  Alert,
  Box,
  Button,
  Chip,
  MenuItem,
  Paper,
  Select,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import {
  coerceAppError,
  type GrpcClientEvent,
  type HeaderEntry,
  type ProtobufDescriptorSetSummary,
  type ProtobufMethodSummary,
} from "@aiproxy/shared-types";
import { type ReactNode, useEffect, useMemo, useState } from "react";

import {
  useImportProtobufDescriptorSet,
  useImportProtobufProtoSource,
  useProtobufDescriptorSets,
} from "@/hooks/protobuf/use-protobuf-queries";
import { useI18n } from "@/i18n";
import { isTauriRuntime } from "@/services/commands/runtime";

import { EditableKeyValueTable } from "./EditableKeyValueTable";
import { grpcClientCallFinished, grpcClientCallMetadata } from "../grpc-client-call";
import { useGrpcClientCall } from "../use-grpc-client-call";

type BusyAction = "start" | "send" | "halfClose" | "cancel" | null;

function streamMode(
  method: ProtobufMethodSummary,
): "unary" | "serverStream" | "clientStream" | "bidi" {
  if (method.clientStreaming && method.serverStreaming) return "bidi";
  if (method.clientStreaming) return "clientStream";
  if (method.serverStreaming) return "serverStream";
  return "unary";
}

function streamModeKey(method: ProtobufMethodSummary) {
  return `composePage.grpc.modes.${streamMode(method)}` as const;
}

function prettyJson(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2) ?? String(value);
  } catch {
    return String(value);
  }
}

function MetadataBlock({ title, entries }: { title: string; entries: HeaderEntry[] }) {
  if (entries.length === 0) return null;
  return (
    <Box>
      <Typography color="text.secondary" variant="caption">
        {title}
      </Typography>
      <Box
        component="pre"
        sx={{
          bgcolor: "action.hover",
          borderRadius: 1,
          fontFamily: "monospace",
          fontSize: 12,
          m: 0,
          mt: 0.5,
          maxHeight: 150,
          overflow: "auto",
          p: 1,
          whiteSpace: "pre-wrap",
          wordBreak: "break-all",
        }}
      >
        {entries.map((entry) => `${entry.name}: ${entry.value}`).join("\n")}
      </Box>
    </Box>
  );
}

function EventCard({ event }: { event: GrpcClientEvent }) {
  const { t } = useI18n();
  if (event.kind !== "requestMessage" && event.kind !== "responseMessage") return null;
  const outgoing = event.kind === "requestMessage";
  const error =
    event.kind === "responseMessage" ? (event.decodeErrorMessage ?? event.decodeError) : undefined;
  return (
    <Paper
      data-testid={`grpc-client-message-${outgoing ? "request" : "response"}-${event.index}`}
      sx={{ bgcolor: "background.paper", p: 1 }}
      variant="outlined"
    >
      <Stack
        direction="row"
        spacing={0.75}
        sx={{ alignItems: "center", flexWrap: "wrap", mb: 0.5, rowGap: 0.5 }}
      >
        <Chip
          color={outgoing ? "primary" : "success"}
          label={t(
            outgoing
              ? "composePage.grpc.directions.request"
              : "composePage.grpc.directions.response",
          )}
          size="small"
          variant="outlined"
        />
        <Typography color="text.secondary" variant="caption">
          {t("composePage.grpc.messageMeta", {
            index: event.index,
            ms: event.elapsedMs,
            size: event.sizeBytes,
          })}
        </Typography>
      </Stack>
      {error ? (
        <Alert severity="error">
          {t("composePage.grpc.decodeError")}
          {event.kind === "responseMessage" && event.decodeError ? ` · ${event.decodeError}` : ""}
          {event.kind === "responseMessage" && event.decodeErrorMessage
            ? ` · ${event.decodeErrorMessage}`
            : ""}
        </Alert>
      ) : (
        <Box
          component="pre"
          sx={{
            bgcolor: "action.hover",
            borderRadius: 1,
            fontFamily: "monospace",
            fontSize: 12,
            lineHeight: 1.5,
            m: 0,
            maxHeight: 260,
            overflow: "auto",
            p: 1,
            whiteSpace: "pre-wrap",
            wordBreak: "break-word",
          }}
        >
          {prettyJson(event.kind === "requestMessage" ? event.message : event.message)}
        </Box>
      )}
    </Paper>
  );
}

export function GrpcComposeWorkspace({
  substitute,
  environmentSelector,
}: {
  substitute: (value: string) => string;
  environmentSelector: ReactNode;
}) {
  const { t } = useI18n();
  const desktopAvailable = isTauriRuntime();
  const descriptorsQuery = useProtobufDescriptorSets();
  const importMutation = useImportProtobufDescriptorSet();
  const protoImportMutation = useImportProtobufProtoSource();
  const { call, listenerReady, commandError, startCall, sendMessage, halfClose, cancelCall } =
    useGrpcClientCall();

  const [descriptorSetId, setDescriptorSetId] = useState("");
  const [methodPath, setMethodPath] = useState("");
  const [url, setUrl] = useState("");
  const [metadata, setMetadata] = useState<HeaderEntry[]>([]);
  const [messageJson, setMessageJson] = useState("{}");
  const [busy, setBusy] = useState<BusyAction>(null);
  const [importNotice, setImportNotice] = useState<string | null>(null);

  const descriptors: ProtobufDescriptorSetSummary[] = useMemo(
    () => descriptorsQuery.data ?? [],
    [descriptorsQuery.data],
  );
  const selectedDescriptor = useMemo(
    () => descriptors.find((descriptor) => descriptor.id === descriptorSetId),
    [descriptorSetId, descriptors],
  );
  const methods = useMemo(() => selectedDescriptor?.methods ?? [], [selectedDescriptor]);
  const selectedMethod = useMemo(
    () => methods.find((method) => method.path === methodPath) ?? methods[0],
    [methodPath, methods],
  );

  useEffect(() => {
    if (!descriptorSetId && descriptors[0]) {
      setDescriptorSetId(descriptors[0].id);
      setMethodPath(descriptors[0].methods[0]?.path ?? "");
    }
  }, [descriptorSetId, descriptors]);

  useEffect(() => {
    if (selectedDescriptor && !selectedDescriptor.methods.some((m) => m.path === methodPath)) {
      setMethodPath(selectedDescriptor.methods[0]?.path ?? "");
    }
  }, [methodPath, selectedDescriptor]);

  const active = Boolean(call && !call.ended);
  const finished = call ? grpcClientCallFinished(call) : undefined;
  const metadataBlocks = call
    ? grpcClientCallMetadata(call)
    : { headers: [] as HeaderEntry[], trailers: [] as HeaderEntry[] };
  const messageEvents = (call?.events ?? []).filter(
    (event): event is Extract<GrpcClientEvent, { kind: "requestMessage" | "responseMessage" }> =>
      event.kind === "requestMessage" || event.kind === "responseMessage",
  );
  const requestCount = messageEvents.filter((event) => event.kind === "requestMessage").length;
  const responseCount = messageEvents.filter((event) => event.kind === "responseMessage").length;

  const configLocked = active || busy !== null;
  const canStart =
    desktopAvailable &&
    listenerReady &&
    !configLocked &&
    Boolean(selectedDescriptor) &&
    Boolean(selectedMethod) &&
    Boolean(url.trim()) &&
    Boolean(messageJson.trim());
  const canSendMore =
    desktopAvailable &&
    listenerReady &&
    busy === null &&
    Boolean(call?.requestOpen) &&
    Boolean(messageJson.trim());

  function cleanMetadata(entries: HeaderEntry[]): HeaderEntry[] {
    return entries
      .map((entry) => ({
        name: entry.name.trim(),
        value: entry.value.trim(),
      }))
      .filter((entry) => entry.name.length > 0);
  }

  async function handleStart() {
    if (!canStart || !selectedDescriptor || !selectedMethod) return;
    setBusy("start");
    try {
      const callId = crypto.randomUUID();
      const ok = await startCall({
        callId,
        url: substitute(url.trim()),
        methodPath: selectedMethod.path,
        descriptorSetId: selectedDescriptor.id,
        metadata: cleanMetadata(metadata).map((entry) => ({
          name: substitute(entry.name),
          value: substitute(entry.value),
        })),
        initialMessageJson: substitute(messageJson),
      });
      if (!ok) return;
    } finally {
      setBusy(null);
    }
  }

  async function handleSendMore() {
    if (!canSendMore) return;
    setBusy("send");
    try {
      const ok = await sendMessage(substitute(messageJson));
      if (ok) setMessageJson("{}");
    } finally {
      setBusy(null);
    }
  }

  async function handleHalfClose() {
    if (busy !== null) return;
    setBusy("halfClose");
    try {
      await halfClose();
    } finally {
      setBusy(null);
    }
  }

  async function handleCancel() {
    if (busy !== null) return;
    setBusy("cancel");
    try {
      await cancelCall();
    } finally {
      setBusy(null);
    }
  }

  async function handleImportDescriptor() {
    setImportNotice(null);
    try {
      const result = await importMutation.mutateAsync();
      if (result) {
        setImportNotice(
          t(
            result.duplicate
              ? "composePage.grpc.descriptorDuplicate"
              : "composePage.grpc.descriptorImported",
            { name: result.descriptorSet.name },
          ),
        );
        setDescriptorSetId(result.descriptorSet.id);
        setMethodPath(result.descriptorSet.methods[0]?.path ?? "");
      }
    } catch (error) {
      setImportNotice(coerceAppError(error).message);
    }
  }

  async function handleImportProto() {
    setImportNotice(null);
    try {
      const result = await protoImportMutation.mutateAsync();
      if (result) {
        setImportNotice(
          t(
            result.duplicate
              ? "composePage.grpc.descriptorDuplicate"
              : "composePage.grpc.descriptorImported",
            { name: result.descriptorSet.name },
          ),
        );
        setDescriptorSetId(result.descriptorSet.id);
        setMethodPath(result.descriptorSet.methods[0]?.path ?? "");
      }
    } catch (error) {
      setImportNotice(coerceAppError(error).message);
    }
  }

  function finishedHeading() {
    if (!finished) return "";
    if (finished.ok) return t("composePage.grpc.status.succeeded");
    if (finished.statusCode === 1) return t("composePage.grpc.status.cancelled");
    if (finished.errorCode) return t("composePage.grpc.status.transportFailed");
    return t("composePage.grpc.status.failed");
  }

  return (
    <Box
      sx={{
        display: "grid",
        flex: "1 1 0",
        gap: 1,
        gridTemplateColumns: { lg: "minmax(0, 0.95fr) minmax(0, 1.05fr)", xs: "1fr" },
        minHeight: 0,
        overflow: "hidden",
      }}
    >
      <Paper
        component="section"
        sx={{ display: "flex", flexDirection: "column", minHeight: 0, overflow: "auto", p: 1.5 }}
        variant="outlined"
      >
        <Stack spacing={1}>
          <Box>
            <Typography variant="subtitle2">{t("composePage.grpc.requestTitle")}</Typography>
            <Typography color="text.secondary" variant="caption">
              {t("composePage.grpc.requestHint")}
            </Typography>
          </Box>

          {!desktopAvailable ? (
            <Alert severity="info">{t("composePage.grpc.desktopOnly")}</Alert>
          ) : null}

          <Stack
            direction="row"
            spacing={0.75}
            sx={{ alignItems: "center", flexWrap: "wrap", rowGap: 0.75 }}
          >
            {environmentSelector}
            <Button
              disabled={
                configLocked ||
                importMutation.isPending ||
                protoImportMutation.isPending ||
                !desktopAvailable
              }
              onClick={() => void handleImportDescriptor()}
              size="small"
              variant="outlined"
            >
              {importMutation.isPending
                ? t("composePage.grpc.importingDescriptor")
                : t("composePage.grpc.importDescriptor")}
            </Button>
            <Button
              disabled={
                configLocked ||
                importMutation.isPending ||
                protoImportMutation.isPending ||
                !desktopAvailable
              }
              onClick={() => void handleImportProto()}
              size="small"
              variant="outlined"
            >
              {protoImportMutation.isPending
                ? t("composePage.grpc.importingProto")
                : t("composePage.grpc.importProto")}
            </Button>
          </Stack>
          {importNotice ? (
            <Typography color="text.secondary" variant="caption">
              {importNotice}
            </Typography>
          ) : null}

          {descriptorsQuery.isLoading && descriptors.length === 0 ? (
            <Typography color="text.secondary" variant="body2">
              {t("common.states.loading")}
            </Typography>
          ) : null}
          {descriptorsQuery.isError ? (
            <Alert
              action={
                <Button
                  color="inherit"
                  onClick={() => void descriptorsQuery.refetch()}
                  size="small"
                >
                  {t("common.actions.retry")}
                </Button>
              }
              severity="error"
            >
              {coerceAppError(descriptorsQuery.error).message}
            </Alert>
          ) : null}
          {!descriptorsQuery.isLoading && descriptors.length === 0 ? (
            <Alert severity="info">{t("composePage.grpc.noDescriptors")}</Alert>
          ) : null}

          {descriptors.length > 0 ? (
            <>
              <Stack
                direction="row"
                spacing={1}
                sx={{ alignItems: "flex-start", flexWrap: "wrap" }}
              >
                <Box sx={{ flex: "1 1 180px", minWidth: 0 }}>
                  <Typography color="text.secondary" variant="caption">
                    {t("composePage.grpc.descriptorLabel")}
                  </Typography>
                  <Select
                    disabled={configLocked}
                    displayEmpty
                    fullWidth
                    inputProps={{ "aria-label": t("composePage.grpc.descriptorLabel") }}
                    onChange={(event) => {
                      const id = event.target.value as string;
                      setDescriptorSetId(id);
                      setMethodPath(
                        descriptors.find((descriptor) => descriptor.id === id)?.methods[0]?.path ??
                          "",
                      );
                    }}
                    size="small"
                    value={selectedDescriptor?.id ?? ""}
                  >
                    {descriptors.map((descriptor) => (
                      <MenuItem key={descriptor.id} value={descriptor.id}>
                        {descriptor.name}
                      </MenuItem>
                    ))}
                  </Select>
                </Box>
                <Box sx={{ flex: "1.5 1 240px", minWidth: 0 }}>
                  <Typography color="text.secondary" variant="caption">
                    {t("composePage.grpc.methodLabel")}
                  </Typography>
                  <Select
                    disabled={configLocked || methods.length === 0}
                    displayEmpty
                    fullWidth
                    inputProps={{ "aria-label": t("composePage.grpc.methodLabel") }}
                    onChange={(event) => setMethodPath(event.target.value as string)}
                    size="small"
                    value={selectedMethod?.path ?? ""}
                  >
                    {methods.map((method) => (
                      <MenuItem key={method.path} value={method.path}>
                        {method.service}/{method.method}
                      </MenuItem>
                    ))}
                  </Select>
                </Box>
              </Stack>
              {selectedMethod ? (
                <Stack
                  direction="row"
                  spacing={0.75}
                  sx={{ alignItems: "center", flexWrap: "wrap", rowGap: 0.5 }}
                >
                  <Chip
                    color="primary"
                    label={t(streamModeKey(selectedMethod))}
                    size="small"
                    variant="outlined"
                  />
                  <Typography color="text.secondary" variant="caption">
                    {selectedMethod.inputType} → {selectedMethod.outputType}
                  </Typography>
                </Stack>
              ) : null}
            </>
          ) : null}

          <TextField
            disabled={configLocked}
            fullWidth
            helperText={t("composePage.grpc.urlHint")}
            label={t("composePage.grpc.urlLabel")}
            onChange={(event) => setUrl(event.target.value)}
            placeholder="https://localhost:50051"
            size="small"
            value={url}
          />

          <Box>
            <Typography variant="subtitle2">{t("composePage.grpc.metadataLabel")}</Typography>
            <Typography color="text.secondary" variant="caption">
              {t("composePage.grpc.metadataHint")}
            </Typography>
            <Box sx={{ mt: 0.5, pointerEvents: configLocked ? "none" : "auto" }}>
              <EditableKeyValueTable
                items={metadata}
                namePlaceholder={t("composePage.grpc.metadataName")}
                onChange={setMetadata}
                valuePlaceholder={t("composePage.grpc.metadataValue")}
              />
            </Box>
          </Box>

          <TextField
            fullWidth
            helperText={
              selectedMethod
                ? t("composePage.grpc.messageHint", { type: selectedMethod.inputType })
                : t("composePage.grpc.messageHintNoType")
            }
            label={t("composePage.grpc.messageLabel")}
            minRows={5}
            multiline
            onChange={(event) => setMessageJson(event.target.value)}
            slotProps={{
              input: {
                sx: { alignItems: "flex-start", fontFamily: "monospace", fontSize: 12.5 },
              },
            }}
            spellCheck={false}
            value={messageJson}
          />

          {commandError ? <Alert severity="error">{commandError}</Alert> : null}

          <Stack direction="row" spacing={0.75} sx={{ flexWrap: "wrap", rowGap: 0.75 }}>
            <Button
              disabled={!canStart}
              onClick={() => void handleStart()}
              size="small"
              startIcon={<PlayArrowRoundedIcon />}
              variant="contained"
            >
              {busy === "start" ? t("composePage.grpc.starting") : t("composePage.grpc.startCall")}
            </Button>
            {active && call?.requestOpen ? (
              <>
                <Button
                  disabled={!canSendMore}
                  onClick={() => void handleSendMore()}
                  size="small"
                  startIcon={<SendRoundedIcon />}
                  variant="contained"
                >
                  {t("composePage.grpc.sendMessage")}
                </Button>
                <Button
                  disabled={busy !== null}
                  onClick={() => void handleHalfClose()}
                  size="small"
                  startIcon={<StopCircleOutlinedIcon />}
                  variant="outlined"
                >
                  {t("composePage.grpc.halfClose")}
                </Button>
              </>
            ) : null}
            {active ? (
              <Button
                color="error"
                disabled={busy !== null}
                onClick={() => void handleCancel()}
                size="small"
                startIcon={<CancelOutlinedIcon />}
                variant="outlined"
              >
                {t("composePage.grpc.cancel")}
              </Button>
            ) : null}
          </Stack>

          <Typography color="text.secondary" variant="caption">
            {t("composePage.grpc.directNotice")}
          </Typography>
        </Stack>
      </Paper>

      <Paper
        component="section"
        sx={{ display: "flex", flexDirection: "column", minHeight: 0, overflow: "auto", p: 1.5 }}
        variant="outlined"
      >
        <Stack spacing={1}>
          <Stack
            direction="row"
            spacing={1}
            sx={{ alignItems: "center", justifyContent: "space-between" }}
          >
            <Box>
              <Typography variant="subtitle2">{t("composePage.grpc.responseTitle")}</Typography>
              <Typography color="text.secondary" variant="caption">
                {call?.started.path ?? t("composePage.grpc.responseIdle")}
              </Typography>
            </Box>
            {call ? (
              <Typography color="text.secondary" variant="caption">
                {t("composePage.grpc.counts", {
                  request: requestCount,
                  response: responseCount,
                })}
              </Typography>
            ) : null}
          </Stack>

          {!call ? (
            <Typography color="text.secondary" variant="body2">
              {t("composePage.grpc.empty")}
            </Typography>
          ) : null}

          {call && active && !listenerReady ? (
            <Typography color="text.secondary" variant="body2">
              {t("composePage.grpc.listenerStarting")}
            </Typography>
          ) : null}

          {call && call.droppedEvents > 0 ? (
            <Alert severity="info">
              {t("composePage.grpc.droppedEvents", { count: call.droppedEvents })}
            </Alert>
          ) : null}

          {finished ? (
            <Alert data-testid="grpc-client-finished" severity={finished.ok ? "success" : "error"}>
              <Typography sx={{ fontWeight: 600 }} variant="body2">
                {finishedHeading()}
              </Typography>
              <Typography variant="body2">
                {finished.statusName
                  ? `${finished.statusName} (${finished.statusCode ?? "?"})`
                  : null}
                {finished.statusName ? " · " : null}
                {t("composePage.grpc.duration", { ms: finished.durationMs })}
              </Typography>
              {finished.statusMessage ? (
                <Typography variant="body2">{finished.statusMessage}</Typography>
              ) : null}
              {finished.errorCode ? (
                <Typography variant="caption">
                  {t("composePage.grpc.errorCode", { code: finished.errorCode })}
                </Typography>
              ) : null}
            </Alert>
          ) : null}

          <MetadataBlock entries={metadataBlocks.headers} title={t("composePage.grpc.headers")} />

          {messageEvents.map((event) => (
            <EventCard event={event} key={`${event.kind}-${event.sequence}`} />
          ))}

          {call && active && finished === undefined && !call.requestOpen && responseCount === 0 ? (
            <Typography color="text.secondary" variant="body2">
              {t("composePage.grpc.waitingResponse")}
            </Typography>
          ) : null}

          {finished && responseCount === 0 && finished.ok ? (
            <Typography color="text.secondary" variant="body2">
              {t("composePage.grpc.finishedWithoutMessage")}
            </Typography>
          ) : null}

          <MetadataBlock entries={metadataBlocks.trailers} title={t("composePage.grpc.trailers")} />
        </Stack>
      </Paper>
    </Box>
  );
}
