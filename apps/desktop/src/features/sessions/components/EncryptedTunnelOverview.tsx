import LockRoundedIcon from "@mui/icons-material/LockRounded";
import { Box, Stack, Typography } from "@mui/material";
import { useMemo, useState } from "react";

import { useI18n } from "@/i18n";
import type { EncryptedTunnelGroup } from "@/features/sessions/encrypted-tunnels.helpers";
import { getWorkbenchFontSize, InspectorScrollArea } from "./SessionInspectorShared";
import {
  OverviewDefinitionList,
  OverviewTreeHeader,
  type OverviewItem,
} from "./SessionInspectorOverview";

/**
 * Detail view for one Encrypted `host:port` entry. It intentionally mirrors the
 * Inspector Overview's key/value grid and collapsible sections, but shows only
 * tunnel-level facts: there is no plaintext to inspect by definition.
 */
export function EncryptedTunnelOverview({ group }: { group: EncryptedTunnelGroup }) {
  const { t } = useI18n();
  const [collapsedSections, setCollapsedSections] = useState<Set<string>>(() => new Set());

  const sections = useMemo(() => {
    const general: OverviewItem[] = [
      [t("encryptedOverview.fields.host"), group.key],
      [t("encryptedOverview.fields.notes"), t("encryptedOverview.reason.includeMiss")],
      [t("encryptedOverview.fields.protocol"), t("encryptedOverview.protocol")],
    ];
    const connections: OverviewItem[] = [
      [t("encryptedOverview.fields.total"), String(group.total)],
      [t("encryptedOverview.fields.completed"), String(group.completed)],
      [t("encryptedOverview.fields.active"), String(group.active)],
      [t("encryptedOverview.fields.failed"), String(group.failed)],
      ...(group.interrupted > 0
        ? [[t("encryptedOverview.fields.interrupted"), String(group.interrupted)] as OverviewItem]
        : []),
    ];
    const timing: OverviewItem[] = [
      [t("encryptedOverview.fields.start"), formatTimestamp(group.startedAt, t)],
      [t("encryptedOverview.fields.lastActivity"), formatTimestamp(group.lastActivityAt, t)],
      [t("encryptedOverview.fields.timespan"), formatDuration(group.timespanMs, t)],
      [
        t("encryptedOverview.fields.averageConnect"),
        group.averageConnectMs === undefined
          ? t("encryptedOverview.fallback")
          : formatConnectDuration(group.averageConnectMs, t),
      ],
    ];
    const size: OverviewItem[] = [
      [t("encryptedOverview.fields.sent"), formatByteSize(group.sentBytes, t)],
      [t("encryptedOverview.fields.received"), formatByteSize(group.receivedBytes, t)],
      [t("encryptedOverview.fields.combined"), formatByteSize(group.combinedBytes, t)],
    ];

    return { connections, general, size, timing };
  }, [group, t]);

  const toggleSection = (key: string) => {
    setCollapsedSections((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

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
      <Stack
        direction="row"
        spacing={1}
        sx={{
          alignItems: "center",
          borderBottom: "1px solid",
          borderColor: "divider",
          flex: "0 0 auto",
          minHeight: 38,
          px: 1.5,
          py: 0.75,
        }}
      >
        <LockRoundedIcon sx={{ color: "warning.main", fontSize: 18 }} />
        <Typography
          noWrap
          sx={(theme) => ({
            flex: 1,
            fontFamily: theme.typography.fontFamily,
            fontSize: getWorkbenchFontSize(theme, 13.5),
            fontWeight: 600,
            minWidth: 0,
          })}
        >
          {group.key}
        </Typography>
        <Typography sx={{ color: "text.secondary", flex: "0 0 auto", fontSize: 12.5 }}>
          {t("encryptedOverview.connectionCount", { count: group.total })}
        </Typography>
      </Stack>

      <InspectorScrollArea>
        <Stack spacing={0} sx={{ pb: 1, pt: 0.25 }}>
          <Box sx={{ px: 1.5, pt: 0.25 }}>
            <OverviewDefinitionList indent={0} items={sections.general} />
          </Box>

          <Box sx={{ px: 1.5 }}>
            <OverviewTreeHeader
              expanded={!collapsedSections.has("connections")}
              onClick={() => toggleSection("connections")}
              title={t("encryptedOverview.sections.connections")}
              value={String(group.total)}
            />
            {collapsedSections.has("connections") ? null : (
              <OverviewDefinitionList indent={3.25} items={sections.connections} />
            )}
          </Box>

          <Box sx={{ px: 1.5 }}>
            <OverviewTreeHeader
              expanded={!collapsedSections.has("timing")}
              onClick={() => toggleSection("timing")}
              title={t("encryptedOverview.sections.timing")}
              value={formatDuration(group.timespanMs, t)}
            />
            {collapsedSections.has("timing") ? null : (
              <OverviewDefinitionList indent={3.25} items={sections.timing} />
            )}
          </Box>

          <Box sx={{ px: 1.5 }}>
            <OverviewTreeHeader
              expanded={!collapsedSections.has("size")}
              onClick={() => toggleSection("size")}
              title={t("encryptedOverview.sections.size")}
              value={formatByteSize(group.combinedBytes, t)}
            />
            {collapsedSections.has("size") ? null : (
              <OverviewDefinitionList indent={3.25} items={sections.size} />
            )}
          </Box>
        </Stack>
      </InspectorScrollArea>
    </Box>
  );
}

type Translate = ReturnType<typeof useI18n>["t"];

function formatByteSize(value: number, t: Translate): string {
  if (value < 1024) {
    return t("common.tech.bytes", { value });
  }
  if (value < 1024 * 1024) {
    return t("common.tech.kilobytes", { value: (value / 1024).toFixed(2) });
  }
  if (value < 1024 * 1024 * 1024) {
    return t("common.tech.megabytes", { value: (value / (1024 * 1024)).toFixed(2) });
  }
  return t("common.tech.gigabytes", { value: (value / (1024 * 1024 * 1024)).toFixed(2) });
}

function formatDuration(value: number, t: Translate): string {
  const totalSeconds = Math.max(0, Math.round(value / 1000));
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;

  if (hours > 0) {
    return t("encryptedOverview.duration.hoursMinutes", { hours, minutes });
  }
  if (minutes > 0) {
    return t("encryptedOverview.duration.minutesSeconds", { minutes, seconds });
  }
  return t("encryptedOverview.duration.seconds", { seconds });
}

function formatConnectDuration(value: number, t: Translate): string {
  return value <= 0
    ? t("common.tech.lessThanMillisecond")
    : t("common.tech.milliseconds", { value: Math.round(value) });
}

function formatTimestamp(value: string, t: Translate): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) {
    return t("encryptedOverview.fallback");
  }
  return new Intl.DateTimeFormat(undefined, {
    dateStyle: "short",
    hour12: false,
    timeStyle: "medium",
  }).format(date);
}
