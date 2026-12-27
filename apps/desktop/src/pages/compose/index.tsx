import ContentCopyRoundedIcon from "@mui/icons-material/ContentCopyRounded";
import BookmarkAddRoundedIcon from "@mui/icons-material/BookmarkAddRounded";
import TerminalRoundedIcon from "@mui/icons-material/TerminalRounded";
import SendRoundedIcon from "@mui/icons-material/SendRounded";
import {
  Box,
  Button,
  CircularProgress,
  Divider,
  IconButton,
  MenuItem,
  OutlinedInput,
  Select,
  Snackbar,
  Stack,
  ToggleButton,
  ToggleButtonGroup,
  Tooltip,
} from "@mui/material";
import { alpha } from "@mui/material/styles";
import {
  type PointerEvent as ReactPointerEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  readActiveEnvironmentId,
  writeActiveEnvironmentId,
} from "@/features/environments/active-environment";
import { EnvironmentSelector } from "@/features/environments/components/EnvironmentSelector";
import { EnvironmentManagerDialog } from "@/features/environments/components/EnvironmentManagerDialog";
import {
  buildMergedVariableMap,
  substituteVariables,
  useEnvironments,
  useEnvironmentVariables,
  useGlobalVariables,
} from "@/features/environments/use-environments";
import { useComposeEditorStore } from "@/features/compose/compose-editor.store";
import { encodeComposedRequest } from "@/features/compose/encode-request";
import { ComposeRequestSection } from "@/features/compose/components/ComposeRequestSection";
import { GrpcComposeWorkspace } from "@/features/compose/components/GrpcComposeWorkspace";
import {
  ComposeResponseSection,
  type ComposeResponseTab,
} from "@/features/compose/components/ComposeResponseSection";
import { generateCurlCommand } from "@/features/compose/curl-export";
import { CurlImportDialog } from "@/features/compose/components/CurlImportDialog";
import { useSendComposedRequest } from "@/features/compose/use-compose-request";
import { DEFAULT_WORKSPACE_ID } from "@aiproxy/shared-types";
import { useProxyStatus } from "@/features/proxy-status/use-proxy-status";
import { SaveToCollectionDialog } from "@/features/collections/components/SaveToCollectionDialog";
import { useUpsertCollectionItem } from "@/features/collections/use-collection-items";
import { useNotificationStore } from "@/services/notification.store";
import { useI18n } from "@/i18n";
import { copyText } from "@/lib/clipboard";
import { readStoredNumber, writeStorageValue } from "@/lib/storage";
import { appFontCssVars } from "@/themes/fonts";

const HTTP_METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

// Shared look for the icon buttons inside the toolbar's joined action group:
// square-ish cells with secondary ink that pick up the accent on hover.
const composeToolbarActionSx = {
  borderRadius: 0,
  color: "text.secondary",
  flex: "0 0 auto",
  height: 34,
  width: 34,
  "& .MuiSvgIcon-root": { fontSize: 18 },
  "&:hover": { color: "primary.main" },
  "&.Mui-disabled": { color: "action.disabled" },
} as const;

const COMPOSE_SPLIT_STORAGE_KEY = "aiproxy.compose.splitRatio";
const COMPOSE_SPLIT_MIN = 0.15;
const COMPOSE_SPLIT_MAX = 0.85;
const COMPOSE_SPLIT_DEFAULT = 0.45;

function clampSplitRatio(ratio: number): number {
  return Math.min(COMPOSE_SPLIT_MAX, Math.max(COMPOSE_SPLIT_MIN, ratio));
}

export function ComposePage() {
  const { t } = useI18n();
  const sendMutation = useSendComposedRequest();
  const [protocol, setProtocol] = useState<"http" | "grpc">("http");
  const upsertItemMutation = useUpsertCollectionItem();
  // M-7: composed sends must target the active workspace (see handleSend).
  const { data: proxyStatus } = useProxyStatus();

  const environmentsQuery = useEnvironments();
  const [activeEnvironmentId, setActiveEnvironmentId] = useState<string | null>(() =>
    readActiveEnvironmentId(),
  );
  const envVarsQuery = useEnvironmentVariables(activeEnvironmentId);
  const globalVarsQuery = useGlobalVariables();
  const mergedVarMap = useMemo(
    () => buildMergedVariableMap(envVarsQuery.data ?? [], globalVarsQuery.data ?? []),
    [envVarsQuery.data, globalVarsQuery.data],
  );
  const [manageEnvDialogOpen, setManageEnvDialogOpen] = useState(false);
  const [saveDialogOpen, setSaveDialogOpen] = useState(false);
  const [curlImportOpen, setCurlImportOpen] = useState(false);

  useEffect(() => {
    writeActiveEnvironmentId(activeEnvironmentId);
  }, [activeEnvironmentId]);

  const method = useComposeEditorStore((s) => s.method);
  const url = useComposeEditorStore((s) => s.url);
  const headers = useComposeEditorStore((s) => s.headers);
  const body = useComposeEditorStore((s) => s.body);
  const bodyReadOnly = useComposeEditorStore((s) => s.bodyReadOnly);
  const bodyBase64 = useComposeEditorStore((s) => s.bodyBase64);
  const bodySizeBytes = useComposeEditorStore((s) => s.bodySizeBytes);
  const bodyMimeType = useComposeEditorStore((s) => s.bodyMimeType);
  const bodyType = useComposeEditorStore((s) => s.bodyType);
  const rawLanguage = useComposeEditorStore((s) => s.rawLanguage);
  const urlEncodedEntries = useComposeEditorStore((s) => s.urlEncodedEntries);
  const formDataEntries = useComposeEditorStore((s) => s.formDataEntries);
  const formFiles = useComposeEditorStore((s) => s.formFiles);
  const activeTab = useComposeEditorStore((s) => s.activeTab);
  const setMethod = useComposeEditorStore((s) => s.setMethod);
  const setUrl = useComposeEditorStore((s) => s.setUrl);
  const setHeaders = useComposeEditorStore((s) => s.setHeaders);
  const setBody = useComposeEditorStore((s) => s.setBody);
  const setBodyType = useComposeEditorStore((s) => s.setBodyType);
  const setRawLanguage = useComposeEditorStore((s) => s.setRawLanguage);
  const setUrlEncodedEntries = useComposeEditorStore((s) => s.setUrlEncodedEntries);
  const setFormDataEntries = useComposeEditorStore((s) => s.setFormDataEntries);
  const setFormFiles = useComposeEditorStore((s) => s.setFormFiles);
  const setActiveTab = useComposeEditorStore((s) => s.setActiveTab);

  const responseDetail = sendMutation.data;
  const [responseTab, setResponseTab] = useState<ComposeResponseTab>("overview");
  const [snackbarOpen, setSnackbarOpen] = useState(false);
  const [snackbarMessage, setSnackbarMessage] = useState("");
  // P2-4: read the saved split lazily so a missing key keeps the designed
  // default (the old effect parsed `Number(null)` as 0 and clamped to 15%).
  const [splitRatio, setSplitRatio] = useState(() =>
    clampSplitRatio(readStoredNumber(COMPOSE_SPLIT_STORAGE_KEY, COMPOSE_SPLIT_DEFAULT)),
  );
  const dragFrameRef = useRef<number | null>(null);
  const gridRef = useRef<HTMLDivElement>(null);
  // M21: tracks the active resize cleanup fn so a mid-drag unmount can remove
  // the window pointer listeners (and cancel the pending animation frame)
  // instead of leaking them until some unrelated pointerup elsewhere fires.
  const resizeCleanupRef = useRef<(() => void) | null>(null);

  // Persist split ratio
  useEffect(() => {
    writeStorageValue(COMPOSE_SPLIT_STORAGE_KEY, String(splitRatio));
  }, [splitRatio]);

  // Cleanup animation frame and any in-flight resize listeners (M21).
  useEffect(() => {
    return () => {
      if (dragFrameRef.current) {
        window.cancelAnimationFrame(dragFrameRef.current);
        dragFrameRef.current = null;
      }
      const resizeCleanup = resizeCleanupRef.current;
      if (resizeCleanup) resizeCleanup();
      resizeCleanupRef.current = null;
    };
  }, []);

  const encodeBody = useCallback(() => {
    return encodeComposedRequest(
      {
        headers,
        body,
        bodyReadOnly,
        ...(bodyBase64 !== undefined ? { bodyBase64 } : {}),
        bodyType,
        rawLanguage,
        url,
        formDataEntries,
        formFiles,
        urlEncodedEntries,
      },
      mergedVarMap,
    );
  }, [
    headers,
    body,
    bodyReadOnly,
    bodyBase64,
    bodyType,
    rawLanguage,
    url,
    urlEncodedEntries,
    formDataEntries,
    formFiles,
    mergedVarMap,
  ]);

  const handleSend = useCallback(() => {
    const {
      multipartEntries,
      textBody: encodedBody,
      bodyBase64: encodedBodyBase64,
      headers: finalHeaders,
      url: finalUrl,
    } = encodeBody();
    // M-7: send to the CURRENTLY ACTIVE workspace, not a hardcoded
    // "default" — a composed request would otherwise land in the wrong
    // workspace when the user runs the proxy under another one (matches
    // the repeat flow's contract, see use-session-context-actions.ts).
    sendMutation.mutate({
      workspaceId: proxyStatus?.activeWorkspaceId ?? DEFAULT_WORKSPACE_ID,
      method,
      url: finalUrl,
      headers: finalHeaders,
      ...(encodedBodyBase64 !== undefined ? { bodyBase64: encodedBodyBase64 } : {}),
      ...(encodedBody !== undefined && encodedBodyBase64 === undefined
        ? { body: encodedBody }
        : {}),
      ...(multipartEntries && multipartEntries.length > 0 ? { multipartEntries } : {}),
    });
  }, [sendMutation, method, encodeBody, proxyStatus]);

  const handleExportCurl = useCallback(async () => {
    const {
      multipartEntries,
      textBody: encodedBody,
      headers: finalHeaders,
      url: finalUrl,
    } = encodeBody();
    const cmd = generateCurlCommand({
      method,
      url: finalUrl,
      headers: finalHeaders,
      ...(encodedBody !== undefined ? { body: encodedBody } : {}),
      ...(multipartEntries && multipartEntries.length > 0 ? { multipartEntries } : {}),
    });
    // P2 4.3-9: announce success only after the shared clipboard helper
    // confirms the write landed; missing APIs and rejections surface as
    // failures instead of leaking or reporting a false success.
    await copyText(cmd, {
      successMessage: t("composePage.copiedCurl"),
      failureMessage: t("contextMenu.copyFailed"),
      notify: (message) => {
        setSnackbarMessage(message);
        setSnackbarOpen(true);
      },
    });
  }, [method, encodeBody, t]);

  const handleSaveToCollection = useCallback(
    (collectionId: string, name?: string) => {
      upsertItemMutation.mutate(
        {
          collectionId,
          name: name?.trim() || `${method} ${url}`.trim(),
          method,
          url,
          headers,
          body,
          bodyType,
          rawLanguage,
          formData: formDataEntries,
          urlEncoded: urlEncodedEntries,
          formFiles,
        },
        {
          onSuccess: () => {
            useNotificationStore.getState().push(
              t("composePage.savedToCollection", {
                name: name?.trim() || `${method} ${url}`.trim(),
              }),
            );
            setSaveDialogOpen(false);
          },
        },
      );
    },
    [
      body,
      bodyType,
      formDataEntries,
      formFiles,
      headers,
      method,
      rawLanguage,
      t,
      upsertItemMutation,
      url,
      urlEncodedEntries,
    ],
  );

  function startResize(event: ReactPointerEvent<HTMLDivElement>) {
    const container = gridRef.current;
    if (!container) return;

    event.preventDefault();
    const pointerId = event.pointerId;
    event.currentTarget.setPointerCapture(pointerId);

    const updateRatio = (clientY: number) => {
      const bounds = container.getBoundingClientRect();
      const ratio = clampSplitRatio((clientY - bounds.top) / bounds.height);

      if (dragFrameRef.current) {
        window.cancelAnimationFrame(dragFrameRef.current);
      }

      dragFrameRef.current = window.requestAnimationFrame(() => {
        setSplitRatio(ratio);
      });
    };

    updateRatio(event.clientY);

    const handlePointerMove = (moveEvent: PointerEvent) => {
      updateRatio(moveEvent.clientY);
    };

    const target = event.currentTarget;
    // M21: store the cleanup on the ref so the unmount effect can run it if
    // the page is torn down mid-drag, cancel the pending animation frame, and
    // release the pointer capture so it does not outlive the drag.
    const stopResize = () => {
      window.removeEventListener("pointermove", handlePointerMove);
      window.removeEventListener("pointerup", stopResize);
      window.removeEventListener("pointercancel", stopResize);
      if (dragFrameRef.current) {
        window.cancelAnimationFrame(dragFrameRef.current);
        dragFrameRef.current = null;
      }
      try {
        target.releasePointerCapture(pointerId);
      } catch {
        // releasePointerCapture throws if the capture was already released;
        // the capture is gone either way.
      }
      if (resizeCleanupRef.current === stopResize) {
        resizeCleanupRef.current = null;
      }
    };
    resizeCleanupRef.current = stopResize;

    window.addEventListener("pointermove", handlePointerMove);
    window.addEventListener("pointerup", stopResize);
    window.addEventListener("pointercancel", stopResize);
  }

  return (
    <Stack spacing={1} sx={{ height: "100%", minHeight: 0 }}>
      <ToggleButtonGroup
        exclusive
        aria-label={t("composePage.protocolLabel")}
        onChange={(_event, value: "http" | "grpc" | null) => {
          if (value) setProtocol(value);
        }}
        size="small"
        sx={{ alignSelf: "flex-start", flexShrink: 0 }}
        value={protocol}
      >
        <ToggleButton sx={{ px: 1.5, textTransform: "none" }} value="http">
          {t("composePage.protocols.http")}
        </ToggleButton>
        <ToggleButton sx={{ px: 1.5, textTransform: "none" }} value="grpc">
          {t("composePage.protocols.grpc")}
        </ToggleButton>
      </ToggleButtonGroup>
      {protocol === "http" ? (
        <>
          <Box
            sx={{
              bgcolor: "background.paper",
              border: 1,
              borderColor: "divider",
              borderRadius: 1,
              flexShrink: 0,
              p: 0.75,
            }}
          >
            <Stack direction="row" spacing={0.75} sx={{ alignItems: "center", minWidth: 0 }}>
              <Select
                size="small"
                sx={{
                  flex: "0 0 108px",
                  fontFamily: appFontCssVars.content,
                  fontSize: 13,
                  fontWeight: 600,
                  height: 36,
                  "& .MuiSelect-select": {
                    alignItems: "center",
                    boxSizing: "border-box",
                    display: "flex",
                    height: 34,
                    py: 0,
                  },
                }}
                value={method}
                onChange={(e) => setMethod(e.target.value)}
              >
                {HTTP_METHODS.map((m) => (
                  <MenuItem
                    key={m}
                    sx={{ fontFamily: appFontCssVars.content, fontSize: 13 }}
                    value={m}
                  >
                    {m}
                  </MenuItem>
                ))}
              </Select>
              <OutlinedInput
                placeholder={t("composePage.urlPlaceholder")}
                size="small"
                sx={{
                  bgcolor: (theme) =>
                    alpha(
                      theme.palette.background.default,
                      theme.palette.mode === "dark" ? 0.34 : 0.52,
                    ),
                  flex: "1 1 160px",
                  fontFamily: appFontCssVars.content,
                  fontSize: 13,
                  height: 36,
                  minWidth: 0,
                  "& .MuiOutlinedInput-input": {
                    py: 0.875,
                  },
                }}
                value={url}
                onChange={(e) => setUrl(e.target.value)}
                onKeyDown={(e) => {
                  // M-low: match the send button's disabled guard — a request
                  // in flight plus repeated Enter used to bypass it and fire
                  // concurrent duplicate sends.
                  if (e.key === "Enter" && url.trim() && !sendMutation.isPending) handleSend();
                }}
              />
              <EnvironmentSelector
                activeEnvironmentId={activeEnvironmentId}
                compact
                environments={environmentsQuery.data ?? []}
                hasEnvError={environmentsQuery.isError}
                onEnvironmentChange={setActiveEnvironmentId}
                onManageEnvironments={() => setManageEnvDialogOpen(true)}
              />
              <Box
                sx={{
                  alignItems: "stretch",
                  border: 1,
                  borderColor: "divider",
                  borderRadius: 1,
                  display: "flex",
                  flex: "0 0 auto",
                  height: 36,
                  overflow: "hidden",
                }}
              >
                <Tooltip title={t("composePage.importCurl")}>
                  <span style={{ display: "flex" }}>
                    <IconButton
                      aria-label={t("composePage.importCurl")}
                      onClick={() => setCurlImportOpen(true)}
                      size="small"
                      sx={composeToolbarActionSx}
                    >
                      <TerminalRoundedIcon />
                    </IconButton>
                  </span>
                </Tooltip>
                <Divider flexItem orientation="vertical" sx={{ my: 0.75 }} />
                <Tooltip title={t("collectionsPage.saveToCollection")}>
                  <span style={{ display: "flex" }}>
                    <IconButton
                      aria-label={t("collectionsPage.saveToCollection")}
                      disabled={!url.trim() || bodyReadOnly}
                      onClick={() => setSaveDialogOpen(true)}
                      size="small"
                      sx={composeToolbarActionSx}
                    >
                      <BookmarkAddRoundedIcon />
                    </IconButton>
                  </span>
                </Tooltip>
                <Divider flexItem orientation="vertical" sx={{ my: 0.75 }} />
                <Tooltip title={t("composePage.copyAsCurl")}>
                  <span style={{ display: "flex" }}>
                    <IconButton
                      aria-label={t("composePage.copyAsCurl")}
                      disabled={!url.trim() || bodyReadOnly}
                      onClick={() => void handleExportCurl()}
                      size="small"
                      sx={composeToolbarActionSx}
                    >
                      <ContentCopyRoundedIcon />
                    </IconButton>
                  </span>
                </Tooltip>
              </Box>
              <Tooltip title={t("common.actions.send")}>
                <span>
                  <Button
                    disabled={!url.trim() || sendMutation.isPending}
                    onClick={handleSend}
                    size="small"
                    startIcon={sendMutation.isPending ? undefined : <SendRoundedIcon />}
                    sx={{
                      flex: "0 0 auto",
                      height: 36,
                      minWidth: 88,
                      px: 1.75,
                      "& .MuiButton-startIcon": {
                        mr: 0.5,
                      },
                    }}
                    variant="contained"
                  >
                    {sendMutation.isPending ? (
                      <CircularProgress size={18} color="inherit" />
                    ) : (
                      t("common.actions.send")
                    )}
                  </Button>
                </span>
              </Tooltip>
            </Stack>
          </Box>

          <SaveToCollectionDialog
            open={saveDialogOpen}
            saving={upsertItemMutation.isPending}
            sessionName={`${method} ${url}`.trim() || t("composePage.untitledRequest")}
            onCancel={() => setSaveDialogOpen(false)}
            onConfirm={handleSaveToCollection}
          />
          <CurlImportDialog open={curlImportOpen} onClose={() => setCurlImportOpen(false)} />

          <Box
            ref={gridRef}
            sx={{
              display: "grid",
              flex: "1 1 0",
              gap: 0,
              gridTemplateRows: `${splitRatio}fr 1px ${1 - splitRatio}fr`,
              minHeight: 0,
            }}
          >
            <ComposeRequestSection
              activeTab={activeTab}
              body={body}
              bodyMimeType={bodyMimeType}
              bodyReadOnly={bodyReadOnly}
              bodySizeBytes={bodySizeBytes}
              bodyType={bodyType}
              formDataEntries={formDataEntries}
              formFiles={formFiles}
              headers={headers}
              onActiveTabChange={setActiveTab}
              onBodyChange={setBody}
              onBodyTypeChange={setBodyType}
              onFormDataEntriesChange={setFormDataEntries}
              onFormFilesChange={setFormFiles}
              onHeadersChange={setHeaders}
              onRawLanguageChange={setRawLanguage}
              onUrlChange={setUrl}
              onUrlEncodedEntriesChange={setUrlEncodedEntries}
              rawLanguage={rawLanguage}
              url={url}
              urlEncodedEntries={urlEncodedEntries}
            />

            {/* Draggable Divider */}
            <Box
              aria-hidden
              onPointerDown={startResize}
              sx={{
                cursor: "row-resize",
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
                minHeight: 0,
                position: "relative",
                touchAction: "none",
                userSelect: "none",
                "&::before": {
                  bgcolor: (theme) =>
                    alpha(theme.palette.divider, theme.palette.mode === "dark" ? 0.76 : 1),
                  content: '""',
                  height: 1,
                  opacity: 1,
                  transition: "background-color 120ms ease, opacity 120ms ease",
                  width: "100%",
                },
                "&::after": {
                  content: '""',
                  inset: "-3px 0",
                  position: "absolute",
                },
                "&:hover::before": {
                  bgcolor: "primary.main",
                  opacity: 1,
                },
              }}
            />

            <ComposeResponseSection
              errorMessage={sendMutation.error?.message}
              isError={sendMutation.isError}
              isPending={sendMutation.isPending}
              onResponseTabChange={setResponseTab}
              responseDetail={responseDetail}
              responseTab={responseTab}
            />
          </Box>
        </>
      ) : (
        <>
          <GrpcComposeWorkspace
            environmentSelector={
              <EnvironmentSelector
                activeEnvironmentId={activeEnvironmentId}
                compact
                environments={environmentsQuery.data ?? []}
                hasEnvError={environmentsQuery.isError}
                onEnvironmentChange={setActiveEnvironmentId}
                onManageEnvironments={() => setManageEnvDialogOpen(true)}
              />
            }
            substitute={(value) => substituteVariables(value, mergedVarMap)}
          />
        </>
      )}
      <EnvironmentManagerDialog
        open={manageEnvDialogOpen}
        onClose={() => setManageEnvDialogOpen(false)}
      />

      <Snackbar
        anchorOrigin={{ horizontal: "center", vertical: "bottom" }}
        autoHideDuration={2000}
        message={snackbarMessage}
        onClose={() => setSnackbarOpen(false)}
        open={snackbarOpen}
      />
    </Stack>
  );
}
