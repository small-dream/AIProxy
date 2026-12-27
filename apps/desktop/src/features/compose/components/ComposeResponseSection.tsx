import { Alert, Box, CircularProgress, Stack, Typography } from "@mui/material";
import type { SessionDetail } from "@aiproxy/shared-types";
import { useMemo, type ReactNode } from "react";

import { SessionInspectorResponsePane } from "@/features/sessions/components/SessionInspectorResponsePane";
import {
  formatJsonText,
  getBodyText,
  parseJsonBody,
  type JsonParseResult,
  type ResponseInspectorTab,
} from "@/features/sessions/components/session-inspector.helpers";
import { useI18n } from "@/i18n";

export type ComposeResponseTab = ResponseInspectorTab;

type ComposeResponseSectionProps = {
  chromeless?: boolean;
  errorMessage: string | undefined;
  isError: boolean;
  isPending: boolean;
  onResponseTabChange: (tab: ComposeResponseTab) => void;
  responseDetail: SessionDetail | undefined;
  responseMeta?: ReactNode;
  responseTab: ComposeResponseTab;
};

export function ComposeResponseSection({
  chromeless = false,
  errorMessage,
  isError,
  isPending,
  onResponseTabChange,
  responseDetail,
  responseMeta,
  responseTab,
}: ComposeResponseSectionProps) {
  const { t } = useI18n();
  const responseBodyText = getBodyText(responseDetail?.responseBody);

  const responseJsonResult = useMemo<JsonParseResult>(() => {
    return parseJsonBody(responseDetail?.responseBody, responseBodyText, {
      responseErrorMessage: t("inspector.jsonParse.responseError"),
      tooLargeMessage: t("inspector.jsonParse.tooLarge"),
    });
  }, [responseBodyText, responseDetail?.responseBody, t]);

  const responseJsonDisplayText = useMemo(() => {
    if (responseJsonResult.status !== "success") {
      return undefined;
    }

    return formatJsonText(responseJsonResult.value);
  }, [responseJsonResult]);

  return (
    <Box
      sx={{
        bgcolor: "background.paper",
        border: chromeless ? 0 : 1,
        borderColor: chromeless ? "transparent" : "divider",
        borderRadius: chromeless ? 0 : 1,
        display: "flex",
        flexDirection: "column",
        height: "100%",
        minHeight: 0,
        overflow: "hidden",
      }}
    >
      {isPending ? (
        <Stack
          spacing={2}
          sx={{
            alignItems: "center",
            justifyContent: "center",
            flex: 1,
          }}
        >
          <CircularProgress size={32} />
          <Typography
            variant="body2"
            sx={{
              color: "text.secondary",
            }}
          >
            {t("composePage.sendingRequest")}
          </Typography>
        </Stack>
      ) : isError ? (
        <Box sx={{ overflow: "auto", overflowWrap: "anywhere", p: 2 }}>
          <Alert severity="error" variant="outlined">
            <Typography variant="subtitle2" sx={{ fontWeight: 600 }}>
              {t("composePage.requestFailed")}
            </Typography>
            <Typography variant="body2">{errorMessage || t("common.errors.unexpected")}</Typography>
          </Alert>
        </Box>
      ) : responseDetail ? (
        <SessionInspectorResponsePane
          detail={responseDetail}
          isResponseBodyBase64Loading={false}
          isResponseBodyLoading={false}
          isResponseRawLoading={false}
          onResponseTabChange={onResponseTabChange}
          responseMeta={responseMeta}
          responseJsonDisplayText={responseJsonDisplayText}
          responseJsonResult={responseJsonResult}
          responseTab={responseTab}
          session={responseDetail.summary}
        />
      ) : (
        <Stack
          spacing={0.75}
          sx={{
            alignItems: "center",
            justifyContent: "center",
            flex: 1,
            p: 2,
            textAlign: "center",
          }}
        >
          <Typography sx={{ fontSize: 16, fontWeight: 600 }} variant="body2">
            {t("composePage.responsePreviewTitle")}
          </Typography>
          <Typography
            variant="body2"
            sx={{
              color: "text.secondary",
            }}
          >
            {t("composePage.configureHint")}
          </Typography>
        </Stack>
      )}
    </Box>
  );
}
