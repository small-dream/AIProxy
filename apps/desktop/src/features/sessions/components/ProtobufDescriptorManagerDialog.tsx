import {
  Alert,
  Box,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControl,
  InputLabel,
  MenuItem,
  Paper,
  Select,
  Stack,
  Typography,
} from "@mui/material";
import {
  coerceAppError,
  type ProtobufDescriptorSetSummary,
  type ProtobufPart,
  type SessionSummary,
} from "@aiproxy/shared-types";
import { useEffect, useMemo, useState } from "react";

import { useI18n, type TranslationKey } from "@/i18n";

import {
  formatCompactByteSize,
  formatProtobufTimestamp,
  getProtobufErrorHintKey,
  shortenSha256,
} from "@/hooks/protobuf/protobuf-helpers";
import {
  useConfirmProtobufSessionBinding,
  useDeleteProtobufDescriptorSet,
  useDeleteProtobufSessionBinding,
  useImportProtobufDescriptorSet,
  useImportProtobufProtoSource,
  useProtobufDescriptorSets,
  useProtobufMessageTypes,
  useProtobufSessionBindings,
} from "@/hooks/protobuf/use-protobuf-queries";

export type ProtobufDescriptorManagerDialogProps = {
  onClose: () => void;
  open: boolean;
  part: ProtobufPart;
  session: SessionSummary;
};

type OperationScope = "import" | "delete" | "confirm" | "remove";

type OperationError = {
  code: string;
  message: string;
  scope: OperationScope;
};

type Feedback = {
  message: string;
  severity: "info" | "success";
};

const FAILURE_TITLE_KEYS: Record<OperationScope, TranslationKey> = {
  confirm: "inspector.protobuf.manager.confirmFailed",
  delete: "inspector.protobuf.manager.deleteFailed",
  import: "inspector.protobuf.manager.importFailed",
  remove: "inspector.protobuf.manager.removeBindingFailed",
};

function toOperationError(error: unknown, scope: OperationScope): OperationError {
  const appError = coerceAppError(error);
  return {
    code: appError.code,
    message: appError.message,
    scope,
  };
}

export function ProtobufDescriptorManagerDialog({
  onClose,
  open,
  part,
  session,
}: ProtobufDescriptorManagerDialogProps) {
  const { locale, t } = useI18n();
  const descriptorSetsQuery = useProtobufDescriptorSets();
  const bindingsQuery = useProtobufSessionBindings(session.id);
  const importMutation = useImportProtobufDescriptorSet();
  const protoImportMutation = useImportProtobufProtoSource();
  const deleteMutation = useDeleteProtobufDescriptorSet();
  const confirmMutation = useConfirmProtobufSessionBinding();
  const deleteBindingMutation = useDeleteProtobufSessionBinding();

  const [selectedDescriptorId, setSelectedDescriptorId] = useState("");
  const [selectedMessageType, setSelectedMessageType] = useState("");
  const [pendingDelete, setPendingDelete] = useState<ProtobufDescriptorSetSummary | null>(null);
  const [feedback, setFeedback] = useState<Feedback | null>(null);
  const [operationError, setOperationError] = useState<OperationError | null>(null);

  const descriptorSets = descriptorSetsQuery.data;
  const messageTypesQuery = useProtobufMessageTypes(selectedDescriptorId || undefined);
  const messageTypes = messageTypesQuery.data?.messageTypes;
  const bindings = bindingsQuery.data;
  const currentBinding = bindings?.find((entry) => entry.part === part);
  const isBusy =
    importMutation.isPending ||
    protoImportMutation.isPending ||
    deleteMutation.isPending ||
    confirmMutation.isPending ||
    deleteBindingMutation.isPending;
  const partLabel = t(`inspector.protobuf.selection.parts.${part}` as TranslationKey);

  // Reset transient state each time the dialog opens for a session/direction.
  useEffect(() => {
    if (!open) return;
    setSelectedDescriptorId("");
    setSelectedMessageType("");
    setPendingDelete(null);
    setFeedback(null);
    setOperationError(null);
  }, [open, part, session.id]);

  // Pre-fill the form from the current binding once bindings are available.
  useEffect(() => {
    if (!open) return;
    if (currentBinding) {
      setSelectedDescriptorId(currentBinding.descriptorSetId);
      setSelectedMessageType(currentBinding.messageType);
    } else {
      setSelectedDescriptorId("");
      setSelectedMessageType("");
    }
  }, [currentBinding, open]);

  // Drop a selection whose descriptor was deleted or disappeared.
  useEffect(() => {
    if (!open || !selectedDescriptorId || !descriptorSets) return;
    if (!descriptorSets.some((entry) => entry.id === selectedDescriptorId)) {
      setSelectedDescriptorId("");
      setSelectedMessageType("");
    }
  }, [descriptorSets, open, selectedDescriptorId]);

  // Clear a message type that no longer exists in the loaded descriptor set.
  useEffect(() => {
    if (!selectedMessageType || !messageTypes) return;
    if (!messageTypes.includes(selectedMessageType)) {
      setSelectedMessageType("");
    }
  }, [messageTypes, selectedMessageType]);

  const descriptorNameById = useMemo(() => {
    const byId = new Map<string, string>();
    for (const descriptor of descriptorSets ?? []) {
      byId.set(descriptor.id, descriptor.name);
    }
    return byId;
  }, [descriptorSets]);

  function clearMessages() {
    setFeedback(null);
    setOperationError(null);
  }

  function handleOpenChange(nextOpen: boolean) {
    if (!nextOpen && !isBusy) {
      onClose();
    }
  }

  async function handleImport() {
    clearMessages();
    try {
      const result = await importMutation.mutateAsync();
      if (result === null) return;
      setSelectedDescriptorId(result.descriptorSet.id);
      setSelectedMessageType("");
      setFeedback({
        severity: result.duplicate ? "info" : "success",
        message: t(
          result.duplicate
            ? "inspector.protobuf.manager.importDuplicate"
            : "inspector.protobuf.manager.importSuccess",
        ),
      });
    } catch (error) {
      setOperationError(toOperationError(error, "import"));
    }
  }

  async function handleProtoImport() {
    clearMessages();
    try {
      const result = await protoImportMutation.mutateAsync();
      if (result === null) return;
      setSelectedDescriptorId(result.descriptorSet.id);
      setSelectedMessageType("");
      setFeedback({
        severity: result.duplicate ? "info" : "success",
        message: t(
          result.duplicate
            ? "inspector.protobuf.manager.importDuplicate"
            : "inspector.protobuf.manager.importSuccess",
        ),
      });
    } catch (error) {
      setOperationError(toOperationError(error, "import"));
    }
  }

  async function handleDelete(descriptor: ProtobufDescriptorSetSummary) {
    clearMessages();
    try {
      const deleted = await deleteMutation.mutateAsync(descriptor.id);
      if (!deleted) return;
      setPendingDelete(null);
      if (selectedDescriptorId === descriptor.id) {
        setSelectedDescriptorId("");
        setSelectedMessageType("");
      }
      setFeedback({ severity: "success", message: t("inspector.protobuf.manager.deleteSuccess") });
    } catch (error) {
      setOperationError(toOperationError(error, "delete"));
    }
  }

  async function handleConfirm() {
    if (!selectedDescriptorId || !selectedMessageType) return;
    clearMessages();
    try {
      await confirmMutation.mutateAsync({
        sessionId: session.id,
        part,
        descriptorSetId: selectedDescriptorId,
        messageType: selectedMessageType,
      });
      setFeedback({ severity: "success", message: t("inspector.protobuf.manager.confirmSuccess") });
    } catch (error) {
      setOperationError(toOperationError(error, "confirm"));
    }
  }

  async function handleRemoveBinding(removePart: ProtobufPart) {
    clearMessages();
    try {
      const removed = await deleteBindingMutation.mutateAsync({
        sessionId: session.id,
        part: removePart,
      });
      if (!removed) return;
      setFeedback({
        severity: "success",
        message: t("inspector.protobuf.manager.removeBindingSuccess"),
      });
    } catch (error) {
      setOperationError(toOperationError(error, "remove"));
    }
  }

  function handleDescriptorChange(nextId: string) {
    clearMessages();
    setSelectedDescriptorId(nextId);
    setSelectedMessageType("");
  }

  function handleMessageTypeChange(nextType: string) {
    clearMessages();
    setSelectedMessageType(nextType);
  }

  const errorHintKey = operationError ? getProtobufErrorHintKey(operationError.code) : undefined;
  const removingPart =
    deleteBindingMutation.isPending && deleteBindingMutation.variables
      ? deleteBindingMutation.variables.part
      : null;

  return (
    <Dialog
      aria-labelledby="protobuf-descriptor-manager-title"
      fullWidth
      maxWidth="md"
      onClose={handleOpenChange}
      open={open}
    >
      <DialogTitle id="protobuf-descriptor-manager-title">
        {t("inspector.protobuf.manager.title")}
      </DialogTitle>
      <DialogContent dividers>
        <Stack spacing={2}>
          <Typography color="text.secondary" variant="body2">
            {t("inspector.protobuf.manager.description")}
          </Typography>

          {feedback ? (
            <Alert data-testid="protobuf-manager-feedback" severity={feedback.severity}>
              {feedback.message}
            </Alert>
          ) : null}

          {operationError ? (
            <Alert data-testid="protobuf-manager-error" severity="error">
              <Stack spacing={0.25}>
                <Typography variant="body2">
                  {t(FAILURE_TITLE_KEYS[operationError.scope])}
                </Typography>
                <Typography variant="body2">{operationError.message}</Typography>
                <Typography color="text.secondary" variant="caption">
                  {t("inspector.protobuf.error.code", { code: operationError.code })}
                </Typography>
                {errorHintKey ? (
                  <Typography color="text.secondary" variant="caption">
                    {t(errorHintKey)}
                  </Typography>
                ) : null}
              </Stack>
            </Alert>
          ) : null}

          <Stack spacing={1}>
            <Stack
              direction="row"
              spacing={1}
              sx={{ alignItems: "center", justifyContent: "space-between" }}
            >
              <Typography variant="subtitle2">
                {t("inspector.protobuf.manager.descriptorsTitle")}
              </Typography>
              <Stack direction="row" spacing={1}>
                <Button
                  disabled={importMutation.isPending || protoImportMutation.isPending}
                  onClick={() => void handleImport()}
                  size="small"
                  variant="contained"
                >
                  {importMutation.isPending
                    ? t("inspector.protobuf.manager.importing")
                    : t("inspector.protobuf.manager.importButton")}
                </Button>
                <Button
                  disabled={importMutation.isPending || protoImportMutation.isPending}
                  onClick={() => void handleProtoImport()}
                  size="small"
                  variant="outlined"
                >
                  {protoImportMutation.isPending
                    ? t("inspector.protobuf.manager.importingProto")
                    : t("inspector.protobuf.manager.importProtoButton")}
                </Button>
              </Stack>
            </Stack>

            {descriptorSetsQuery.isLoading ? (
              <Typography color="text.secondary" variant="body2">
                {t("inspector.protobuf.manager.descriptorsLoading")}
              </Typography>
            ) : null}

            {descriptorSetsQuery.isError ? (
              <Alert
                action={
                  <Button
                    color="inherit"
                    onClick={() => void descriptorSetsQuery.refetch()}
                    size="small"
                  >
                    {t("common.actions.retry")}
                  </Button>
                }
                severity="error"
              >
                <Stack spacing={0.25}>
                  <Typography variant="body2">
                    {t("inspector.protobuf.manager.descriptorsLoadFailed")}
                  </Typography>
                  <Typography variant="body2">
                    {coerceAppError(descriptorSetsQuery.error).message}
                  </Typography>
                </Stack>
              </Alert>
            ) : null}

            {!descriptorSetsQuery.isLoading &&
            !descriptorSetsQuery.isError &&
            (descriptorSets?.length ?? 0) === 0 ? (
              <Typography color="text.secondary" variant="body2">
                {t("inspector.protobuf.manager.descriptorsEmpty")}
              </Typography>
            ) : null}

            {(descriptorSets ?? []).map((descriptor) => {
              const isPendingDelete = pendingDelete?.id === descriptor.id;
              return (
                <Paper
                  data-testid={`protobuf-descriptor-${descriptor.id}`}
                  elevation={0}
                  key={descriptor.id}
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
                      sx={{ alignItems: "center", justifyContent: "space-between" }}
                    >
                      <Box sx={{ minWidth: 0 }}>
                        <Typography
                          sx={{ fontWeight: 600, wordBreak: "break-word" }}
                          variant="body2"
                        >
                          {descriptor.name}
                        </Typography>
                        <Typography color="text.secondary" variant="caption">
                          {t("inspector.protobuf.manager.fields.fileName")}: {descriptor.fileName}
                        </Typography>
                      </Box>
                      {pendingDelete === null || isPendingDelete ? (
                        <Button
                          color="error"
                          disabled={deleteMutation.isPending}
                          onClick={() => {
                            clearMessages();
                            setPendingDelete(descriptor);
                          }}
                          size="small"
                        >
                          {t("inspector.protobuf.manager.deleteButton")}
                        </Button>
                      ) : null}
                    </Stack>

                    <Typography color="text.secondary" title={descriptor.sha256} variant="caption">
                      {t("inspector.protobuf.manager.fields.sha256")}:{" "}
                      {shortenSha256(descriptor.sha256)}
                    </Typography>
                    <Typography color="text.secondary" variant="caption">
                      {t("inspector.protobuf.manager.fields.size")}:{" "}
                      {formatCompactByteSize(descriptor.sizeBytes)} ·{" "}
                      {t("inspector.protobuf.manager.fields.importedAt")}:{" "}
                      {formatProtobufTimestamp(descriptor.createdAt, locale)}
                    </Typography>
                    <Typography color="text.secondary" variant="caption">
                      {t("inspector.protobuf.manager.fields.files")}: {descriptor.fileCount} ·{" "}
                      {t("inspector.protobuf.manager.fields.messages")}: {descriptor.messageCount} ·{" "}
                      {t("inspector.protobuf.manager.fields.services")}: {descriptor.serviceCount}
                    </Typography>

                    {isPendingDelete ? (
                      <Alert
                        action={
                          <Stack direction="row" spacing={0.5}>
                            <Button
                              color="inherit"
                              disabled={deleteMutation.isPending}
                              onClick={() => setPendingDelete(null)}
                              size="small"
                            >
                              {t("common.actions.cancel")}
                            </Button>
                            <Button
                              color="error"
                              disabled={deleteMutation.isPending}
                              onClick={() => void handleDelete(descriptor)}
                              size="small"
                              variant="contained"
                            >
                              {deleteMutation.isPending
                                ? t("inspector.protobuf.manager.deleting")
                                : t("inspector.protobuf.manager.deleteConfirmAction")}
                            </Button>
                          </Stack>
                        }
                        severity="warning"
                      >
                        <Stack spacing={0.25}>
                          <Typography variant="body2">
                            {t("inspector.protobuf.manager.deleteConfirmTitle", {
                              name: descriptor.name,
                            })}
                          </Typography>
                          <Typography variant="body2">
                            {t("inspector.protobuf.manager.deleteConfirmMessage")}
                          </Typography>
                        </Stack>
                      </Alert>
                    ) : null}
                  </Stack>
                </Paper>
              );
            })}
          </Stack>

          <Stack spacing={1}>
            <Typography variant="subtitle2">
              {t("inspector.protobuf.manager.bindingsTitle")}
            </Typography>
            {bindingsQuery.isLoading ? (
              <Typography color="text.secondary" variant="body2">
                {t("inspector.protobuf.manager.bindingsLoading")}
              </Typography>
            ) : null}
            {bindingsQuery.isError ? (
              <Alert
                action={
                  <Button color="inherit" onClick={() => void bindingsQuery.refetch()} size="small">
                    {t("common.actions.retry")}
                  </Button>
                }
                severity="error"
              >
                <Stack spacing={0.25}>
                  <Typography variant="body2">
                    {t("inspector.protobuf.manager.bindingsLoadFailed")}
                  </Typography>
                  <Typography variant="body2">
                    {coerceAppError(bindingsQuery.error).message}
                  </Typography>
                </Stack>
              </Alert>
            ) : null}
            {!bindingsQuery.isLoading && !bindingsQuery.isError && (bindings?.length ?? 0) === 0 ? (
              <Typography color="text.secondary" variant="body2">
                {t("inspector.protobuf.manager.bindingsEmpty")}
              </Typography>
            ) : null}
            {(bindings ?? []).map((binding) => {
              const descriptorName = descriptorNameById.get(binding.descriptorSetId);
              const isRemoving = removingPart === binding.part;
              return (
                <Paper
                  data-testid={`protobuf-binding-${binding.part}`}
                  elevation={0}
                  key={`${binding.sessionId}:${binding.part}`}
                  sx={(theme) => ({
                    border: `1px solid ${theme.palette.divider}`,
                    borderRadius: 1,
                    p: 1,
                  })}
                  variant="outlined"
                >
                  <Stack
                    direction="row"
                    spacing={1}
                    sx={{ alignItems: "center", justifyContent: "space-between" }}
                  >
                    <Stack spacing={0.25} sx={{ minWidth: 0 }}>
                      <Typography sx={{ fontWeight: 600 }} variant="body2">
                        {t(`inspector.protobuf.selection.parts.${binding.part}` as TranslationKey)}{" "}
                        · {binding.messageType}
                      </Typography>
                      <Typography color="text.secondary" variant="caption">
                        {descriptorName ??
                          t("inspector.protobuf.selection.unavailableDescriptorSet")}
                      </Typography>
                      <Typography color="text.secondary" variant="caption">
                        {t("inspector.protobuf.manager.fields.sha256")}:{" "}
                        {shortenSha256(binding.descriptorSha256)}
                      </Typography>
                    </Stack>
                    <Button
                      color="error"
                      disabled={isRemoving}
                      onClick={() => void handleRemoveBinding(binding.part)}
                      size="small"
                    >
                      {isRemoving
                        ? t("inspector.protobuf.manager.removingBinding")
                        : t("inspector.protobuf.manager.removeBinding")}
                    </Button>
                  </Stack>
                </Paper>
              );
            })}
          </Stack>

          <Stack spacing={1}>
            <Typography variant="subtitle2">
              {t("inspector.protobuf.manager.chooseTitle")}
            </Typography>
            <Typography color="text.secondary" variant="body2">
              {t("inspector.protobuf.manager.chooseHint")}
            </Typography>
            <Typography color="text.secondary" variant="caption">
              {t("inspector.protobuf.manager.currentDirection", { part: partLabel })}
            </Typography>

            <FormControl fullWidth size="small">
              <InputLabel shrink id="protobuf-manager-descriptor-label">
                {t("inspector.protobuf.manager.descriptorLabel")}
              </InputLabel>
              <Select
                displayEmpty
                label={t("inspector.protobuf.manager.descriptorLabel")}
                labelId="protobuf-manager-descriptor-label"
                onChange={(event) => handleDescriptorChange(String(event.target.value))}
                renderValue={(value) => {
                  const selectedId = String(value ?? "");
                  if (!selectedId) {
                    return (
                      <Typography color="text.secondary" variant="body2">
                        {t("inspector.protobuf.manager.descriptorPlaceholder")}
                      </Typography>
                    );
                  }
                  return descriptorNameById.get(selectedId) ?? selectedId;
                }}
                value={selectedDescriptorId}
              >
                {(descriptorSets ?? []).map((descriptor) => (
                  <MenuItem key={descriptor.id} value={descriptor.id}>
                    {descriptor.name}
                  </MenuItem>
                ))}
              </Select>
            </FormControl>

            <FormControl
              disabled={!selectedDescriptorId || messageTypesQuery.isLoading}
              fullWidth
              size="small"
            >
              <InputLabel shrink id="protobuf-manager-message-type-label">
                {t("inspector.protobuf.manager.messageTypeLabel")}
              </InputLabel>
              <Select
                displayEmpty
                label={t("inspector.protobuf.manager.messageTypeLabel")}
                labelId="protobuf-manager-message-type-label"
                onChange={(event) => handleMessageTypeChange(String(event.target.value))}
                renderValue={(value) => {
                  const selectedType = String(value ?? "");
                  if (!selectedType) {
                    return (
                      <Typography color="text.secondary" variant="body2">
                        {t("inspector.protobuf.manager.messageTypePlaceholder")}
                      </Typography>
                    );
                  }
                  return selectedType;
                }}
                value={selectedMessageType}
              >
                {(messageTypes ?? []).map((messageType) => (
                  <MenuItem key={messageType} value={messageType}>
                    {messageType}
                  </MenuItem>
                ))}
              </Select>
            </FormControl>

            {selectedDescriptorId && messageTypesQuery.isLoading ? (
              <Typography color="text.secondary" variant="body2">
                {t("inspector.protobuf.manager.typesLoading")}
              </Typography>
            ) : null}

            {selectedDescriptorId && messageTypesQuery.isError ? (
              <Alert
                action={
                  <Button
                    color="inherit"
                    onClick={() => void messageTypesQuery.refetch()}
                    size="small"
                  >
                    {t("common.actions.retry")}
                  </Button>
                }
                severity="error"
              >
                <Stack spacing={0.25}>
                  <Typography variant="body2">
                    {t("inspector.protobuf.manager.typesLoadFailed")}
                  </Typography>
                  <Typography variant="body2">
                    {coerceAppError(messageTypesQuery.error).message}
                  </Typography>
                </Stack>
              </Alert>
            ) : null}

            {selectedDescriptorId &&
            !messageTypesQuery.isLoading &&
            !messageTypesQuery.isError &&
            messageTypes &&
            messageTypes.length === 0 ? (
              <Typography color="text.secondary" variant="body2">
                {t("inspector.protobuf.manager.typesEmpty")}
              </Typography>
            ) : null}

            {messageTypes && messageTypes.length > 0 ? (
              <Typography color="text.secondary" variant="caption">
                {t("inspector.protobuf.manager.typesLimit")}
              </Typography>
            ) : null}

            <Box>
              <Button
                disabled={
                  !selectedDescriptorId || !selectedMessageType || confirmMutation.isPending
                }
                onClick={() => void handleConfirm()}
                size="small"
                variant="contained"
              >
                {confirmMutation.isPending
                  ? t("inspector.protobuf.manager.confirming")
                  : t("inspector.protobuf.manager.confirmButton")}
              </Button>
            </Box>
          </Stack>
        </Stack>
      </DialogContent>
      <DialogActions>
        <Button disabled={isBusy} onClick={() => handleOpenChange(false)}>
          {t("common.actions.close")}
        </Button>
      </DialogActions>
    </Dialog>
  );
}
