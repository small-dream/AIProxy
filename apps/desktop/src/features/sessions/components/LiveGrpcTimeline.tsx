import ArrowDownwardRoundedIcon from "@mui/icons-material/ArrowDownwardRounded";
import ArrowUpwardRoundedIcon from "@mui/icons-material/ArrowUpwardRounded";
import PauseRoundedIcon from "@mui/icons-material/PauseRounded";
import PlayArrowRoundedIcon from "@mui/icons-material/PlayArrowRounded";
import {
  Alert,
  Box,
  Button,
  ButtonBase,
  Chip,
  Stack,
  ToggleButton,
  ToggleButtonGroup,
  Typography,
} from "@mui/material";
import {
  coerceAppError,
  type LiveGrpcFrame,
  type LiveGrpcSnapshot,
  type ProtobufPart,
} from "@aiproxy/shared-types";
import { useEffect, useState } from "react";

import { formatCompactByteSize } from "@/hooks/protobuf/protobuf-helpers";
import { useLiveGrpcFrames } from "@/hooks/protobuf/use-protobuf-queries";
import { useI18n } from "@/i18n";
import { LiveGrpcFrameDetails } from "./LiveGrpcFrameDetails";
import { useVirtualWindow } from "./SessionInspectorShared";

type Direction = "all" | ProtobufPart;
const ROW_HEIGHT = 32;

function FrameList({
  frames,
  onSelect,
  paused,
  selected,
}: {
  frames: LiveGrpcFrame[];
  onSelect: (sequence: number) => void;
  paused: boolean;
  selected: number | undefined;
}) {
  const { t } = useI18n();
  const { containerRef, startIndex, endIndex, offsetTop, totalHeight } = useVirtualWindow(
    frames.length,
    ROW_HEIGHT,
  );
  const latest = frames.at(-1)?.sequence;
  useEffect(() => {
    const list = containerRef.current;
    if (list && !paused) list.scrollTop = list.scrollHeight;
  }, [containerRef, latest, paused]);

  return (
    <Box
      ref={containerRef}
      sx={{
        border: 1,
        borderColor: "divider",
        borderRadius: 1,
        maxHeight: "clamp(128px, 22vh, 280px)",
        overflow: "auto",
      }}
    >
      <Box sx={{ height: totalHeight, minWidth: 410 }}>
        <Box sx={{ transform: `translateY(${offsetTop}px)` }}>
          {frames.slice(startIndex, endIndex).map((frame) => {
            const outgoing = frame.part === "request";
            const Arrow = outgoing ? ArrowUpwardRoundedIcon : ArrowDownwardRoundedIcon;
            return (
              <ButtonBase
                aria-pressed={selected === frame.sequence}
                data-testid={`grpc-live-frame-${frame.sequence}`}
                key={frame.sequence}
                onClick={() => onSelect(frame.sequence)}
                sx={{
                  "&:hover": { bgcolor: "action.hover" },
                  "&.Mui-focusVisible": { bgcolor: "action.focus" },
                  "&[aria-pressed=true]": { bgcolor: "action.selected" },
                  columnGap: 1,
                  display: "grid",
                  fontVariantNumeric: "tabular-nums",
                  gridTemplateColumns: "minmax(6ch, auto) 1fr 1fr 1fr 1.25fr",
                  height: ROW_HEIGHT,
                  px: 1,
                  textAlign: "left",
                  typography: "caption",
                  whiteSpace: "nowrap",
                  width: "100%",
                }}
              >
                <Box component="span" sx={{ color: "text.secondary" }}>
                  #{frame.sequence}
                </Box>
                <Box
                  component="span"
                  sx={{
                    alignItems: "center",
                    color: outgoing ? "primary.main" : "success.main",
                    display: "flex",
                    gap: 0.5,
                  }}
                >
                  <Arrow sx={{ fontSize: 15 }} />
                  {t(`inspector.protobuf.selection.parts.${frame.part}`)}
                </Box>
                <span>{t("inspector.protobuf.live.elapsed", { ms: frame.elapsedMs })}</span>
                <span>{formatCompactByteSize(frame.length)}</span>
                <Box
                  component="span"
                  sx={{ color: frame.available ? "text.secondary" : "warning.main" }}
                >
                  {!frame.available
                    ? t("inspector.protobuf.live.unavailableBytes")
                    : frame.kind === "trailer"
                      ? t("inspector.protobuf.frames.kindTrailer")
                      : frame.compressed
                        ? t("inspector.protobuf.frames.compressed")
                        : t("inspector.protobuf.frames.kindData")}
                </Box>
              </ButtonBase>
            );
          })}
        </Box>
      </Box>
    </Box>
  );
}

export function LiveGrpcTimeline({ sessionId }: { sessionId: string }) {
  const { t } = useI18n();
  const [direction, setDirection] = useState<Direction>("all");
  const [selected, setSelected] = useState<number>();
  // The opposite Inspector pane can keep polling the same query while this view is paused.
  const [frozen, setFrozen] = useState<LiveGrpcSnapshot>();
  const query = useLiveGrpcFrames(sessionId, Boolean(frozen));
  const snapshot = frozen ?? query.data;
  if (!frozen && query.isError) {
    return (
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
    );
  }
  if (!snapshot) {
    return (
      <Alert severity="info">
        {query.isLoading ? t("common.states.loading") : t("inspector.protobuf.live.unavailable")}
      </Alert>
    );
  }

  const { requestCount, responseCount, issues, droppedCount } = snapshot;
  const frames = snapshot.frames.filter((frame) => direction === "all" || frame.part === direction);
  const selectedFrame = frames.find((frame) => frame.sequence === selected);

  return (
    <Stack data-testid="grpc-live-timeline" spacing={1}>
      <Stack direction="row" sx={{ alignItems: "center", flexWrap: "wrap", gap: 1 }}>
        <Chip
          color={frozen ? "default" : "info"}
          label={frozen ? t("inspector.protobuf.live.paused") : t("inspector.protobuf.live.title")}
          size="small"
        />
        <ToggleButtonGroup
          aria-label={t("inspector.protobuf.live.direction")}
          exclusive
          onChange={(_, value: Direction | null) => {
            if (value) {
              setDirection(value);
              if (value !== "all" && selectedFrame?.part !== value) setSelected(undefined);
            }
          }}
          size="small"
          sx={{ "& button": { px: 1, py: 0.25, textTransform: "none" } }}
          value={direction}
        >
          <ToggleButton value="all">
            {t("inspector.protobuf.live.all", { count: requestCount + responseCount })}
          </ToggleButton>
          <ToggleButton value="request">
            {t("inspector.protobuf.live.request", { count: requestCount })}
          </ToggleButton>
          <ToggleButton value="response">
            {t("inspector.protobuf.live.response", { count: responseCount })}
          </ToggleButton>
        </ToggleButtonGroup>
        <Button
          onClick={() => {
            setSelected(undefined);
            setFrozen(frozen ? undefined : snapshot);
          }}
          size="small"
          startIcon={frozen ? <PlayArrowRoundedIcon /> : <PauseRoundedIcon />}
          sx={{ ml: "auto" }}
        >
          {frozen ? t("inspector.protobuf.live.resume") : t("inspector.protobuf.live.pause")}
        </Button>
      </Stack>
      {droppedCount > 0 || issues.length > 0 ? (
        <Alert severity="warning" sx={{ py: 0 }}>
          {droppedCount > 0 && t("inspector.protobuf.live.dropped", { count: droppedCount })}
          {issues.map(({ part, reason }) => (
            <div key={`${part}-${reason}`}>
              {t(`inspector.protobuf.selection.parts.${part}`)} ·{" "}
              {t(`inspector.protobuf.live.issues.${reason}`)}
            </div>
          ))}
        </Alert>
      ) : null}
      {frames.length > 0 ? (
        <Box
          sx={{
            display: "grid",
            gap: 1,
            gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 420px), 1fr))",
          }}
        >
          <FrameList
            frames={frames}
            key={direction}
            onSelect={(sequence) => {
              setFrozen(snapshot);
              setSelected(sequence);
            }}
            paused={Boolean(frozen)}
            selected={selected}
          />
          {selectedFrame ? (
            selectedFrame.available ? (
              <LiveGrpcFrameDetails
                frame={selectedFrame}
                key={selectedFrame.sequence}
                sessionId={sessionId}
              />
            ) : (
              <Alert severity="info">{t("inspector.protobuf.live.unavailableBytes")}</Alert>
            )
          ) : null}
        </Box>
      ) : (
        <Typography color="text.secondary" variant="body2">
          {direction === "all"
            ? t("inspector.protobuf.live.empty")
            : t("inspector.protobuf.live.emptyDirection")}
        </Typography>
      )}
      {!selectedFrame && frames.length > 0 ? (
        <Typography color="text.secondary" variant="caption">
          {t("inspector.protobuf.live.hint")}
        </Typography>
      ) : null}
    </Stack>
  );
}
