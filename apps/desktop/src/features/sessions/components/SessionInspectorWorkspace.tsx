import FindInPageOutlinedIcon from "@mui/icons-material/FindInPageOutlined";
import { Alert, Box, Button, Divider, Typography } from "@mui/material";
import { alpha } from "@mui/material/styles";
import { useQueryClient } from "@tanstack/react-query";
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import type { SessionDetail, SessionSummary } from "@aiproxy/shared-types";

import { useI18n } from "@/i18n";
import { ensureSessionDetailContent } from "@/features/sessions/session-detail-content";
import { logDevError } from "@/services/logger/dev-logger";
import { type RequestPaneHandle, SessionInspectorRequestPane } from "./SessionInspectorRequestPane";
import {
  type ResponsePaneHandle,
  SessionInspectorResponsePane,
} from "./SessionInspectorResponsePane";
import { InspectorSummaryBar, SessionEmptyState } from "./SessionInspectorShared";
import {
  formatJsonText,
  getBodyText,
  getRawMessageText,
  parseFormEntries,
  parseJsonBody,
  type JsonParseResult,
  type RequestInspectorTab,
  type ResponseInspectorTab,
} from "./session-inspector.helpers";

export type WorkspaceHandle = {
  activateSearch: () => void;
};

type DeferredContentKey =
  | "requestBodyText"
  | "requestBodyBase64"
  | "requestRaw"
  | "responseBodyText"
  | "responseBodyBase64"
  | "responseRaw";

/**
 * Whether a requested deferred field is still missing after a content load.
 * Mirrors the load effect's conditions, so a resolved call that delivered nothing
 * is treated as a failure instead of re-arming the effect forever (P2-6).
 */
function deferredContentStillMissing(detail: SessionDetail, key: DeferredContentKey): boolean {
  switch (key) {
    case "requestBodyText":
      return (
        Boolean(detail.requestBody?.textDeferred) && detail.requestBody?.inlineText === undefined
      );
    case "requestBodyBase64":
      return (
        Boolean(detail.requestBody?.base64Deferred) && detail.requestBody?.base64Text === undefined
      );
    case "requestRaw":
      return (
        Boolean(detail.rawRequestDeferred) &&
        getRawMessageText(detail.rawRequest, detail.rawRequestHead, detail.requestBody) ===
          undefined
      );
    case "responseBodyText":
      return (
        Boolean(detail.responseBody?.textDeferred) && detail.responseBody?.inlineText === undefined
      );
    case "responseBodyBase64":
      return (
        Boolean(detail.responseBody?.base64Deferred) &&
        detail.responseBody?.base64Text === undefined
      );
    case "responseRaw":
      return (
        Boolean(detail.rawResponseDeferred) &&
        getRawMessageText(detail.rawResponse, detail.rawResponseHead, detail.responseBody) ===
          undefined
      );
  }
}

type SessionInspectorWorkspaceProps = {
  detailErrorMessage: string | undefined;
  inspectorSplitRatio: number;
  isDetailLoading: boolean;
  isDetailRetrying?: boolean;
  onCopyCurl?: (() => void) | undefined;
  onCopyUrl?: (() => void) | undefined;
  onInspectorResizeStart: (event: ReactPointerEvent<HTMLDivElement>) => void;
  onRepeat?: (() => void) | undefined;
  onRetryDetail?: (() => void) | undefined;
  onRequestCollapsedChange: (collapsed: boolean) => void;
  onRequestTabChange: (tab: RequestInspectorTab) => void;
  onResponseTabChange: (tab: ResponseInspectorTab) => void;
  requestCollapsed: boolean;
  requestTab: RequestInspectorTab;
  responseTab: ResponseInspectorTab;
  sessionSelectionNonce: number;
  selectedSession: SessionSummary | undefined;
  selectedSessionDetail: SessionDetail | undefined;
};

export const SessionInspectorWorkspace = forwardRef<
  WorkspaceHandle,
  SessionInspectorWorkspaceProps
>(function SessionInspectorWorkspace(
  {
    detailErrorMessage,
    inspectorSplitRatio,
    isDetailLoading,
    isDetailRetrying = false,
    onCopyCurl,
    onCopyUrl,
    onInspectorResizeStart,
    onRepeat,
    onRetryDetail,
    onRequestCollapsedChange,
    onRequestTabChange,
    onResponseTabChange,
    requestCollapsed,
    requestTab,
    responseTab,
    sessionSelectionNonce,
    selectedSession,
    selectedSessionDetail,
  },
  ref,
) {
  const { t } = useI18n();
  const queryClient = useQueryClient();
  const [activePane, setActivePane] = useState<"request" | "response">("response");
  const [contentLoading, setContentLoading] = useState<Record<string, boolean>>({});
  // P2-6: deferred-content keys whose last load failed. The load effect depends
  // on the loading flags, and the loading flag is cleared in `finally`, so a
  // permanently failing IPC call re-armed itself on every render (an unbounded
  // request loop with an unhandled rejection). Remember the failure instead and
  // let the user retry explicitly.
  const [failedContentKeys, setFailedContentKeys] = useState<Set<string>>(() => new Set());
  const requestPaneRef = useRef<RequestPaneHandle>(null);
  const responsePaneRef = useRef<ResponsePaneHandle>(null);

  const detail =
    selectedSessionDetail && selectedSession && selectedSessionDetail.id === selectedSession.id
      ? selectedSessionDetail
      : undefined;

  useEffect(() => {
    setContentLoading({});
    setFailedContentKeys((current) => (current.size === 0 ? current : new Set()));
  }, [selectedSession?.id]);

  const requestBodyText = getBodyText(detail?.requestBody);
  const responseBodyText = getBodyText(detail?.responseBody);
  const isMultipartRequestBody = (detail?.requestBody?.mimeType?.toLowerCase() ?? "").includes(
    "multipart/form-data",
  );
  const requestFormEntries = useMemo(
    () => parseFormEntries(detail?.requestBody),
    [detail?.requestBody],
  );

  const responseJsonResult = useMemo<JsonParseResult>(() => {
    if (responseTab !== "json" && responseTab !== "jsonText") {
      return { status: "idle" };
    }

    return parseJsonBody(detail?.responseBody, responseBodyText, {
      responseErrorMessage: t("inspector.jsonParse.responseError"),
      tooLargeMessage: t("inspector.jsonParse.tooLarge"),
      truncatedMessage: t("inspector.jsonParse.truncated"),
    });
  }, [detail?.responseBody, responseBodyText, responseTab, t]);

  const responseJsonDisplayText = useMemo(() => {
    if (responseJsonResult.status !== "success") {
      return undefined;
    }

    return formatJsonText(responseJsonResult.value);
  }, [responseJsonResult]);

  const requestBodyDisplayText = useMemo(() => {
    if (!requestBodyText) {
      return t("inspector.request.bodyUnavailable");
    }

    const parsedRequestJson = parseJsonBody(detail?.requestBody, requestBodyText, {
      allowLargeTextFallback: true,
      preferSoftWarning: false,
      requestFallbackMessage: t("inspector.jsonParse.requestFallback"),
      tooLargeMessage: t("inspector.jsonParse.tooLarge"),
      truncatedMessage: t("inspector.jsonParse.truncated"),
    });

    if (parsedRequestJson.status === "success") {
      return formatJsonText(parsedRequestJson.value);
    }

    return requestBodyText;
  }, [detail?.requestBody, requestBodyText, t]);

  const activateSearch = useCallback(() => {
    if (activePane === "request") {
      requestPaneRef.current?.activateSearch();
    } else {
      responsePaneRef.current?.activateSearch();
    }
  }, [activePane]);

  // P2-6: clearing the failure memory re-arms the load effect for those keys.
  const retryFailedContent = useCallback(() => {
    setFailedContentKeys(new Set());
  }, []);

  const loadDeferredContent = useCallback(
    async (
      key: DeferredContentKey,
      request: {
        includeRequestBodyText?: boolean;
        includeRequestBodyBase64?: boolean;
        includeRawRequest?: boolean;
        includeResponseBodyText?: boolean;
        includeResponseBodyBase64?: boolean;
        includeRawResponse?: boolean;
      },
    ) => {
      if (!selectedSession) {
        return;
      }

      setContentLoading((current) => {
        if (current[key]) {
          return current;
        }

        return {
          ...current,
          [key]: true,
        };
      });

      try {
        const nextDetail = await ensureSessionDetailContent(
          queryClient,
          selectedSession.id,
          request,
        );
        // P2-6: a resolved call can still leave the field missing when the stored
        // body disappeared between the detail fetch and the content fetch. Treat
        // that like a rejection — otherwise the load effect would re-arm on the
        // next render and call again forever.
        if (deferredContentStillMissing(nextDetail, key)) {
          setFailedContentKeys((current) =>
            current.has(key) ? current : new Set(current).add(key),
          );
          return;
        }

        setFailedContentKeys((current) => {
          if (!current.has(key)) {
            return current;
          }

          const next = new Set(current);
          next.delete(key);
          return next;
        });
      } catch (error) {
        // P2-6: record the failure so the load effect stops retrying. The pane
        // renders its normal "body unavailable" state and the alert below offers
        // an explicit retry.
        logDevError("ui.sessions", "session_detail_content_load_failed", {
          key,
          sessionId: selectedSession.id,
          error,
        });
        setFailedContentKeys((current) => {
          if (current.has(key)) {
            return current;
          }

          return new Set(current).add(key);
        });
      } finally {
        setContentLoading((current) => {
          if (!current[key]) {
            return current;
          }

          const next = { ...current };
          delete next[key];
          return next;
        });
      }
    },
    [queryClient, selectedSession],
  );

  useEffect(() => {
    if (!selectedSession || !detail) {
      return;
    }

    if (
      (requestTab === "body" || requestTab === "form") &&
      !isMultipartRequestBody &&
      detail.requestBody?.textDeferred &&
      detail.requestBody.inlineText === undefined &&
      !contentLoading.requestBodyText &&
      !contentLoading.requestRaw &&
      !failedContentKeys.has("requestBodyText")
    ) {
      void loadDeferredContent("requestBodyText", { includeRequestBodyText: true });
    }

    if (
      requestTab === "form" &&
      isMultipartRequestBody &&
      detail.requestBody?.base64Deferred &&
      detail.requestBody.base64Text === undefined &&
      !contentLoading.requestBodyBase64 &&
      !failedContentKeys.has("requestBodyBase64")
    ) {
      void loadDeferredContent("requestBodyBase64", { includeRequestBodyBase64: true });
    }

    if (
      requestTab === "raw" &&
      detail.rawRequestDeferred &&
      getRawMessageText(detail.rawRequest, detail.rawRequestHead, detail.requestBody) ===
        undefined &&
      !contentLoading.requestRaw &&
      !(detail.requestBody?.textDeferred && contentLoading.requestBodyText) &&
      !failedContentKeys.has("requestRaw")
    ) {
      void loadDeferredContent(
        "requestRaw",
        detail.requestBody?.textDeferred && detail.rawRequestHead
          ? { includeRequestBodyText: true }
          : { includeRawRequest: true },
      );
    }

    if (
      (responseTab === "text" || responseTab === "json" || responseTab === "jsonText") &&
      detail.responseBody?.textDeferred &&
      detail.responseBody.inlineText === undefined &&
      !contentLoading.responseBodyText &&
      !contentLoading.responseRaw &&
      !failedContentKeys.has("responseBodyText")
    ) {
      void loadDeferredContent("responseBodyText", { includeResponseBodyText: true });
    }

    if (
      responseTab === "raw" &&
      detail.rawResponseDeferred &&
      getRawMessageText(detail.rawResponse, detail.rawResponseHead, detail.responseBody) ===
        undefined &&
      !contentLoading.responseRaw &&
      !(detail.responseBody?.textDeferred && contentLoading.responseBodyText) &&
      !failedContentKeys.has("responseRaw")
    ) {
      void loadDeferredContent(
        "responseRaw",
        detail.responseBody?.textDeferred && detail.rawResponseHead
          ? { includeResponseBodyText: true }
          : { includeRawResponse: true },
      );
    }

    if (
      responseTab === "preview" &&
      detail.responseBody?.base64Deferred &&
      detail.responseBody.base64Text === undefined &&
      !contentLoading.responseBodyBase64 &&
      !failedContentKeys.has("responseBodyBase64")
    ) {
      void loadDeferredContent("responseBodyBase64", { includeResponseBodyBase64: true });
    }
  }, [
    contentLoading.requestBodyText,
    contentLoading.requestBodyBase64,
    contentLoading.requestRaw,
    contentLoading.responseBodyText,
    contentLoading.responseBodyBase64,
    contentLoading.responseRaw,
    detail,
    failedContentKeys,
    isMultipartRequestBody,
    loadDeferredContent,
    requestBodyText,
    requestTab,
    responseBodyText,
    responseTab,
    selectedSession,
  ]);

  const isRequestBodyLoading = Boolean(contentLoading.requestBodyText);
  const isRequestFormLoading = isMultipartRequestBody
    ? Boolean(contentLoading.requestBodyBase64)
    : Boolean(contentLoading.requestBodyText);
  const isRequestRawLoading = Boolean(contentLoading.requestRaw);
  const isResponseBodyLoading = Boolean(contentLoading.responseBodyText);
  const isResponseBodyBase64Loading = Boolean(contentLoading.responseBodyBase64);
  const isResponseRawLoading = Boolean(contentLoading.responseRaw);

  useImperativeHandle(ref, () => ({ activateSearch }), [activateSearch]);

  if (!selectedSession) {
    return (
      <Box sx={{ bgcolor: "background.paper", flex: 1, minHeight: 0, overflow: "auto" }}>
        <SessionEmptyState
          description={t("inspector.workspace.emptyDescription")}
          icon={<FindInPageOutlinedIcon />}
          title={t("inspector.workspace.emptyTitle")}
        />
      </Box>
    );
  }

  return (
    <Box
      sx={{
        bgcolor: "background.paper",
        display: "flex",
        flexDirection: "column",
        minHeight: 0,
        overflow: "hidden",
      }}
    >
      <InspectorSummaryBar
        detail={detail}
        onCopyCurl={onCopyCurl}
        onCopyUrl={onCopyUrl}
        onRepeat={onRepeat}
        session={selectedSession}
      />
      <Divider />
      {detailErrorMessage ? (
        <Alert
          action={
            onRetryDetail ? (
              <Button
                color="inherit"
                disabled={isDetailRetrying}
                onClick={onRetryDetail}
                size="small"
              >
                {t("inspector.workspace.reloadDetail")}
              </Button>
            ) : undefined
          }
          severity="error"
          sx={{ borderRadius: 0 }}
        >
          {detailErrorMessage}
        </Alert>
      ) : null}
      {failedContentKeys.size > 0 ? (
        <Alert
          severity="warning"
          action={
            <Button color="inherit" onClick={retryFailedContent} size="small">
              {t("common.actions.retry")}
            </Button>
          }
          sx={{ borderRadius: 0 }}
        >
          {t("inspector.workspace.contentLoadFailed")}
        </Alert>
      ) : null}
      {isDetailLoading && !detail ? (
        <Box sx={{ p: 2 }}>
          <Typography
            variant="body2"
            sx={{
              color: "text.secondary",
            }}
          >
            {t("inspector.workspace.loading")}
          </Typography>
        </Box>
      ) : null}
      <Box
        data-testid="session-inspector-grid"
        sx={{
          display: "grid",
          flex: 1,
          gridTemplateRows: requestCollapsed
            ? "auto 1px minmax(0, 1fr)"
            : `${inspectorSplitRatio}fr 1px ${1 - inspectorSplitRatio}fr`,
          minHeight: 0,
          overflow: "hidden",
        }}
      >
        <Box
          onClick={() => setActivePane("request")}
          sx={{
            minHeight: 0,
            overflow: "hidden",
          }}
        >
          <SessionInspectorRequestPane
            key={`${selectedSession.id}:${sessionSelectionNonce}:request`}
            detail={detail}
            ref={requestPaneRef}
            onRequestCollapsedChange={onRequestCollapsedChange}
            onRequestTabChange={onRequestTabChange}
            isRequestBodyLoading={isRequestBodyLoading}
            isRequestFormLoading={isRequestFormLoading}
            isRequestRawLoading={isRequestRawLoading}
            requestBodyDisplayText={requestBodyDisplayText}
            requestCollapsed={requestCollapsed}
            requestFormEntries={requestFormEntries}
            requestTab={requestTab}
            session={selectedSession}
          />
        </Box>

        {requestCollapsed ? (
          <Divider />
        ) : (
          <Box
            aria-hidden
            data-testid="session-inspector-splitter"
            onPointerDown={onInspectorResizeStart}
            sx={{
              alignItems: "center",
              cursor: "row-resize",
              display: "flex",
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
        )}

        <Box
          onClick={() => setActivePane("response")}
          sx={{
            minHeight: 0,
            overflow: "hidden",
          }}
        >
          <SessionInspectorResponsePane
            key={`${selectedSession.id}:${sessionSelectionNonce}:response`}
            detail={detail}
            ref={responsePaneRef}
            isResponseBodyBase64Loading={isResponseBodyBase64Loading}
            isResponseBodyLoading={isResponseBodyLoading}
            isResponseRawLoading={isResponseRawLoading}
            onResponseTabChange={onResponseTabChange}
            responseJsonDisplayText={responseJsonDisplayText}
            responseJsonResult={responseJsonResult}
            responseTab={responseTab}
            session={selectedSession}
          />
        </Box>
      </Box>
    </Box>
  );
});
