import { Alert, Box, Button, List, ListItem, Stack, Typography } from "@mui/material";
import { useEffect, useId, useState } from "react";

import {
  useAgentThrottleEndpoints,
  useStopAgentThrottleEndpoints,
} from "@/features/throttling/use-agent-throttle-endpoints";
import { useI18n } from "@/i18n";
import { fontFamilies } from "@/themes/fonts";

export function AgentThrottleEndpointsPanel({ workspaceId }: { workspaceId: string }) {
  const { locale, t } = useI18n();
  const titleId = useId();
  const endpoints = useAgentThrottleEndpoints(workspaceId);
  const stop = useStopAgentThrottleEndpoints();
  const hasEndpoints = !!endpoints.data?.length;
  const [now, setNow] = useState(Date.now);

  useEffect(() => {
    if (!hasEndpoints) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [hasEndpoints]);

  const formatRemaining = (expiresAt: string) => {
    const seconds = Math.max(0, Math.ceil((Date.parse(expiresAt) - now) / 1_000));
    const unit = seconds >= 60 ? "minute" : "second";
    const duration = new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "short" });
    return duration.format(unit === "minute" ? Math.ceil(seconds / 60) : seconds);
  };
  const formatBandwidth = (kbps: number) =>
    kbps ? `${kbps} kbps` : t("throttlingPage.agentEndpointUnlimited");

  return (
    <Box component="section" aria-labelledby={titleId} sx={{ px: 1.5, py: 1 }}>
      <Stack direction="row" spacing={1} useFlexGap sx={{ alignItems: "center", flexWrap: "wrap" }}>
        <Typography component="h2" variant="subtitle2" id={titleId}>
          {t("throttlingPage.agentEndpointsTitle")}
        </Typography>
        <Typography variant="caption" color="text.secondary" role="status">
          {endpoints.isPending
            ? t("throttlingPage.agentEndpointsLoading")
            : endpoints.data &&
              t("throttlingPage.agentEndpointsCount", { count: endpoints.data.length })}
        </Typography>
        {hasEndpoints && (
          <Button
            size="small"
            variant="outlined"
            sx={{ ml: "auto" }}
            disabled={stop.isPending}
            onClick={() => stop.mutate({ scope: "workspace", workspaceId })}
          >
            {t("throttlingPage.stopWorkspaceEndpoints")}
          </Button>
        )}
      </Stack>
      {endpoints.isError && (
        <Alert
          severity="error"
          sx={{ mt: 0.75 }}
          action={
            <Button color="inherit" size="small" onClick={() => void endpoints.refetch()}>
              {t("common.actions.retry")}
            </Button>
          }
        >
          {t("throttlingPage.agentEndpointsLoadError")}
        </Alert>
      )}
      {stop.isError && (
        <Alert severity="error" sx={{ mt: 0.75 }} onClose={stop.reset}>
          {t("throttlingPage.agentEndpointsStopError")}
        </Alert>
      )}
      {hasEndpoints && (
        <List
          dense
          disablePadding
          aria-labelledby={titleId}
          sx={{ maxHeight: 192, overflowY: "auto", mt: 0.5 }}
        >
          {endpoints.data?.map((rule) => {
            const method = rule.method ?? t("throttlingPage.anyMethod");
            return (
              <ListItem disableGutters divider key={rule.ruleId} sx={{ gap: 1 }}>
                <Box sx={{ minWidth: 0, flex: 1 }}>
                  <Typography variant="body2" noWrap title={`${method} ${rule.url}`}>
                    <Box component="span" sx={{ fontWeight: 600, mr: 1 }}>
                      {method}
                    </Box>
                    <Box component="span" sx={{ fontFamily: fontFamilies.mono }}>
                      {rule.url}
                    </Box>
                  </Typography>
                  <Typography variant="caption" color="text.secondary" component="div">
                    {t("throttlingPage.agentEndpointNetwork", {
                      latency: rule.latencyMs,
                      upload: formatBandwidth(rule.uploadKbps),
                      download: formatBandwidth(rule.downloadKbps),
                      loss: rule.packetLossPercent,
                    })}
                    {" · "}
                    {t("throttlingPage.agentEndpointRemaining", {
                      duration: formatRemaining(rule.expiresAt),
                    })}
                  </Typography>
                </Box>
                <Button
                  size="small"
                  disabled={stop.isPending}
                  aria-label={t("throttlingPage.stopEndpointLabel", { method, url: rule.url })}
                  onClick={() =>
                    stop.mutate({ scope: "endpoint", workspaceId, ruleId: rule.ruleId })
                  }
                >
                  {t("throttlingPage.stopEndpoint")}
                </Button>
              </ListItem>
            );
          })}
        </List>
      )}
    </Box>
  );
}
