import ContentCopyRoundedIcon from "@mui/icons-material/ContentCopyRounded";
import FiberManualRecordRoundedIcon from "@mui/icons-material/FiberManualRecordRounded";
import PlayArrowRoundedIcon from "@mui/icons-material/PlayArrowRounded";
import SendRoundedIcon from "@mui/icons-material/SendRounded";
import {
  Alert,
  alpha,
  Box,
  Button,
  ButtonBase,
  Chip,
  Collapse,
  IconButton,
  Snackbar,
  Stack,
  Tab,
  Tabs,
  TextField,
  ToggleButton,
  ToggleButtonGroup,
  Tooltip,
  Typography,
  useTheme,
} from "@mui/material";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import {
  coerceAppError,
  type WsConnectionStatusValue,
  type WsMessage,
  type WsMessageDirection,
  type WsOpcode,
} from "@aiproxy/shared-types";

import { useI18n } from "@/i18n";
import { fontFamilies } from "@/themes/fonts";
import { useDebouncedValue } from "@/hooks/use-debounced-value";
import { copyText } from "@/lib/clipboard";
import { getWsConnectionStatus, injectWsMessage, listWsMessages } from "@/services/commands/ws";
import { onWsConnectionStatus, onWsMessage } from "@/services/events";
import { logDevWarn } from "@/services/logger/dev-logger";
import { SearchableCodeBlock, useVirtualWindow } from "./SessionInspectorShared";
import {
  buildHexDumpView,
  formatHexDumpAsync,
  formatJsonPayload,
  WS_HEX_DISPLAY_LINE_BUDGET,
} from "./session-ws-payload.helpers";

type DirectionFilter = "all" | "clientToServer" | "serverToClient";
type OpcodeFilter = "all" | "text" | "binary" | "control";
type PayloadFormat = "text" | "json" | "hex";
type ComposeOpcode = "text" | "ping" | "pong";

const CONTROL_OPCODES = new Set<WsOpcode>(["close", "ping", "pong"]);
const MAX_WS_MESSAGES_IN_MEMORY = 10_000;
const WS_WINDOW_PAYLOAD_BUDGET = 64 * 1024 * 1024;
const MESSAGE_ROW_HEIGHT = 42;
const MESSAGE_ROW_OVERSCAN = 8;

function frameCost(message: WsMessage): number {
  // Include encoded text (e.g. binary previews) without allocating a copy.
  return Math.max(message.payloadSize, (message.payloadText?.length ?? 0) * 2);
}

/**
 * P1-14: per-message lowercase cache. Every filter pass (each keystroke of the
 * debounced search, each appended batch) lowercases every payload; for large
 * payloads that dominates re-filtering. Message objects are immutable once
 * captured, so a WeakMap keyed by the object caches the work for its lifetime.
 */
const lowercasePayloadCache = new WeakMap<WsMessage, string>();

function lowercasePayload(msg: WsMessage): string {
  const cached = lowercasePayloadCache.get(msg);
  if (cached !== undefined) return cached;
  const lowered = msg.payloadText?.toLowerCase() ?? "";
  if (msg.payloadText !== undefined) {
    lowercasePayloadCache.set(msg, lowered);
  }
  return lowered;
}

/**
 * P1-14: micro-batch scheduler for live frame appends. Bursts of frames commit
 * in ONE setMessages per animation frame instead of one render per event.
 * Falls back to a coarse timer when rAF is unavailable (tests).
 */
const LIVE_FRAME_FLUSH_INTERVAL_MS = 50;

function scheduleLiveFlush(callback: () => void): () => void {
  if (typeof requestAnimationFrame === "function") {
    const handle = requestAnimationFrame(() => callback());
    return () => cancelAnimationFrame(handle);
  }
  const timer = setTimeout(callback, LIVE_FRAME_FLUSH_INTERVAL_MS);
  return () => clearTimeout(timer);
}

/** Snapshot ∪ live-buffer merge: dedupe by id, ordered by timestamp. */
function mergeSnapshotWithBuffer(
  snapshot: WsMessage[],
  buffered: Map<string, WsMessage>,
): WsMessage[] {
  if (buffered.size === 0) return snapshot;

  const mergedById = new Map<string, WsMessage>();
  for (const msg of snapshot) {
    mergedById.set(msg.id, msg);
  }
  // Live frames win on conflict: they are at least as recent as the snapshot.
  for (const [id, msg] of buffered) {
    mergedById.set(id, msg);
  }

  const merged = [...mergedById.values()].sort((a, b) =>
    a.timestamp < b.timestamp ? -1 : a.timestamp > b.timestamp ? 1 : 0,
  );
  return merged;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function opcodeColor(opcode: WsOpcode): "success" | "info" | "default" | "warning" {
  if (opcode === "text") return "success";
  if (opcode === "binary") return "info";
  if (opcode === "close") return "warning";
  return "default";
}

function formatTimestamp(isoString: string): string {
  const d = new Date(isoString);
  return d.toLocaleTimeString(undefined, {
    hour12: false,
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

function isJsonString(text: string | undefined): boolean {
  if (!text) return false;
  try {
    JSON.parse(text);
    return true;
  } catch {
    return false;
  }
}

export function SessionInspectorMessagesPane({ sessionId }: { sessionId: string }) {
  const { t } = useI18n();
  const theme = useTheme();
  const [messages, setMessages] = useState<WsMessage[]>([]);
  const [windowTrimmed, setWindowTrimmed] = useState(false);
  const [directionFilter, setDirectionFilter] = useState<DirectionFilter>("all");
  const [opcodeFilter, setOpcodeFilter] = useState<OpcodeFilter>("all");
  const [search, setSearch] = useState("");
  const debouncedSearch = useDebouncedValue(search, 150);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [snackbarOpen, setSnackbarOpen] = useState(false);
  const [snackbarMsg, setSnackbarMsg] = useState("");
  const listContainerRef = useRef<HTMLDivElement | null>(null);

  // Connection status
  const [connection, setConnection] = useState<{
    sessionId: string;
    status: WsConnectionStatusValue;
  } | null>(null);

  // Compose panel state
  const [composeOpen, setComposeOpen] = useState(false);
  const [composeDirection, setComposeDirection] = useState<WsMessageDirection>("clientToServer");
  const [composeOpcode, setComposeOpcode] = useState<ComposeOpcode>("text");
  const [composePayload, setComposePayload] = useState("");
  const [injecting, setInjecting] = useState(false);

  // Snapshot load + live updates (P0-4). The two raced before: frames arriving
  // between `listWsMessages` issuing and resolving were either dropped (they
  // appended into a state the stale snapshot then overwrote). Subscribe FIRST,
  // buffer pre-snapshot live frames by id, and merge them into the snapshot
  // when it lands; post-snapshot frames append through a micro-batched flush.
  const [loadError, setLoadError] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState(0);

  useEffect(() => {
    let cancelled = false;
    let snapshotLoaded = false;
    // One bounded window covers the pending snapshot, paused animation frames
    // and visible history. Never accumulate a second unbounded payload queue.
    const frames = new Map<string, WsMessage>();
    let oldestFrames = frames.values();
    let bytes = 0;
    let trimmed = false;
    let cancelFlush: (() => void) | null = null;
    let unlisten: (() => void) | undefined;

    setMessages([]);
    setWindowTrimmed(false);
    setSelectedId(null);
    setComposeOpen(false);
    setLoadError(null);

    const retain = (msg: WsMessage) => {
      if (frames.has(msg.id)) return false;
      const cost = frameCost(msg);
      if (cost > WS_WINDOW_PAYLOAD_BUDGET) {
        trimmed = true;
        return true;
      }
      while (frames.size >= MAX_WS_MESSAGES_IN_MEMORY || bytes + cost > WS_WINDOW_PAYLOAD_BUDGET) {
        const oldest = oldestFrames.next().value;
        if (!oldest) break;
        frames.delete(oldest.id);
        bytes -= frameCost(oldest);
        trimmed = true;
      }
      frames.set(msg.id, msg);
      bytes += cost;
      return true;
    };

    const flushLiveFrames = () => {
      cancelFlush = null;
      if (cancelled || !snapshotLoaded) return;
      setMessages([...frames.values()]);
      setWindowTrimmed(trimmed);
    };

    void onWsMessage((msg) => {
      if (cancelled || msg.sessionId !== sessionId) return;
      if (retain(msg) && snapshotLoaded && !cancelFlush) {
        cancelFlush = scheduleLiveFlush(flushLiveFrames);
      }
    })
      .then(async (stop) => {
        if (cancelled) return stop();
        unlisten = stop;
        const loaded = await listWsMessages(sessionId);
        if (cancelled) return;
        const merged = mergeSnapshotWithBuffer(loaded, frames);
        frames.clear();
        oldestFrames = frames.values();
        bytes = 0;
        for (const frame of merged) retain(frame);
        snapshotLoaded = true;
        flushLiveFrames();
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        unlisten?.();
        unlisten = undefined;
        frames.clear();
        setLoadError(coerceAppError(error).message.trim() || t("websocket.loadFailed"));
      });

    return () => {
      cancelled = true;
      cancelFlush?.();
      unlisten?.();
    };
  }, [sessionId, reloadNonce, t]);

  // Install the listener before reading the snapshot. A late snapshot
  // must not re-enable injection after a live close event.
  useEffect(() => {
    let cancelled = false;
    let receivedLiveStatus = false;
    let unlisten: (() => void) | undefined;
    setConnection(null);
    void onWsConnectionStatus((evt) => {
      if (cancelled || evt.sessionId !== sessionId) return;
      receivedLiveStatus = true;
      setConnection(evt);
    })
      .then(async (stop) => {
        if (cancelled) return stop();
        unlisten = stop;
        if (receivedLiveStatus) return;
        const status = await getWsConnectionStatus(sessionId);
        if (!cancelled && !receivedLiveStatus) setConnection({ sessionId, status });
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        logDevWarn("ui.sessions", "ws_connection_status_unavailable", {
          sessionId,
          code: coerceAppError(error).code,
        });
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [sessionId, reloadNonce]);

  const connectionStatus = connection?.sessionId === sessionId ? connection.status : undefined;
  const isActive = connectionStatus === "active";
  const statusLabel = !connectionStatus
    ? t("websocket.connectionUnknown")
    : isActive
      ? t("websocket.connectionActive")
      : t("websocket.connectionClosed");

  const filtered = useMemo(() => {
    return messages.filter((msg) => {
      if (directionFilter !== "all" && msg.direction !== directionFilter) return false;
      if (opcodeFilter === "text" && msg.opcode !== "text" && msg.opcode !== "continuation")
        return false;
      if (opcodeFilter === "binary" && msg.opcode !== "binary") return false;
      if (opcodeFilter === "control" && !CONTROL_OPCODES.has(msg.opcode as WsOpcode)) return false;
      if (debouncedSearch) {
        const q = debouncedSearch.toLowerCase();
        // P1-14: lowercase is cached per message object, so re-filtering on a
        // new search term does not re-lowercase every payload.
        if (!lowercasePayload(msg).includes(q) && !msg.opcode.includes(q)) return false;
      }
      return true;
    });
  }, [messages, directionFilter, opcodeFilter, debouncedSearch]);

  // The inspector must resolve selection from the filtered list: a direction,
  // opcode, or search change can hide the selected row while `messages` still
  // contains it. Deriving from `filtered` means the detail pane can never show
  // a message that is not visible in the list.
  const selected = useMemo(() => filtered.find((m) => m.id === selectedId), [filtered, selectedId]);

  // Once a filter hides the selected row, clear the stale selection so
  // restoring the filter does not silently re-open it.
  useEffect(() => {
    if (selectedId !== null && !filtered.some((message) => message.id === selectedId)) {
      setSelectedId(null);
    }
  }, [filtered, selectedId]);

  const listVirtualizer = useVirtualizer({
    count: filtered.length,
    getScrollElement: () => listContainerRef.current,
    estimateSize: () => MESSAGE_ROW_HEIGHT,
    overscan: MESSAGE_ROW_OVERSCAN,
  });
  const virtualItems = listVirtualizer.getVirtualItems();
  // Roving tabindex needs a mounted owner. When the selected row scrolls out
  // of the virtual window it is unmounted, so every rendered option would have
  // tabIndex=-1 and Tab could never re-enter the listbox. Hand the single tab
  // stop to the first mounted option in that case; arrow/Home/End selection
  // still moves through the full filtered list via `handleMoveSelection`.
  const hasMountedSelection =
    selectedId !== null &&
    virtualItems.some((virtualItem) => filtered[virtualItem.index]?.id === selectedId);
  const fallbackTabStopIndex = hasMountedSelection ? undefined : virtualItems[0]?.index;

  const handleDirectionChange = useCallback((_: unknown, val: string) => {
    setDirectionFilter(val as DirectionFilter);
  }, []);

  const handleOpcodeChange = useCallback((_: unknown, val: string) => {
    setOpcodeFilter(val as OpcodeFilter);
  }, []);

  const handleClearFilters = useCallback(() => {
    setDirectionFilter("all");
    setOpcodeFilter("all");
    setSearch("");
    setSelectedId(null);
  }, []);

  const handleMoveSelection = useCallback(
    (index: number) => {
      const next = filtered[index];
      if (!next) return;
      setSelectedId(next.id);
      listVirtualizer.scrollToIndex(index);
      const row = listContainerRef.current?.querySelector<HTMLElement>(
        `[data-ws-message-index="${index}"]`,
      );
      if (row) {
        row.focus();
        return;
      }
      // Focus after the virtualizer has had a chance to render the target row.
      requestAnimationFrame(() => {
        listContainerRef.current
          ?.querySelector<HTMLElement>(`[data-ws-message-index="${index}"]`)
          ?.focus();
      });
    },
    [filtered, listVirtualizer],
  );

  const handleCopy = useCallback(
    async (text: string) => {
      if (!text) return;
      await copyText(text, {
        successMessage: t("contextMenu.copiedToClipboard"),
        failureMessage: t("contextMenu.copyFailed"),
        notify: (message) => {
          setSnackbarMsg(message);
          setSnackbarOpen(true);
        },
      });
    },
    [t],
  );

  const handleEditReplay = useCallback((msg: WsMessage) => {
    if (!msg.payloadText) return;
    setComposeDirection(msg.direction);
    setComposePayload(msg.payloadText);
    setComposeOpcode(
      msg.opcode === "ping" || msg.opcode === "pong" ? (msg.opcode as ComposeOpcode) : "text",
    );
    setComposeOpen(true);
  }, []);

  const handleCompose = useCallback(() => {
    setComposeDirection("clientToServer");
    setComposeOpcode("text");
    setComposePayload("");
    setComposeOpen(true);
  }, []);

  const handleInject = useCallback(async () => {
    if (!isActive || injecting || !composePayload.trim()) return;
    setInjecting(true);
    try {
      await injectWsMessage({
        sessionId,
        direction: composeDirection,
        opcode: composeOpcode,
        payload: composePayload,
        fin: true,
      });
      setComposeOpen(false);
      setComposePayload("");
    } catch {
      setSnackbarMsg(t("websocket.injectionFailed"));
      setSnackbarOpen(true);
    } finally {
      setInjecting(false);
    }
  }, [sessionId, composeDirection, composeOpcode, composePayload, isActive, injecting, t]);

  // P0-4: snapshot load failure is recoverable — show the error with a retry
  // affordance instead of the "no messages" empty state.
  if (loadError) {
    return (
      <Stack
        sx={{
          alignItems: "center",
          justifyContent: "center",
          flex: 1,
          gap: 1.5,
          py: 4,
          px: 2,
        }}
      >
        <Typography variant="body1" sx={{ color: "error.main" }}>
          {t("websocket.loadFailedTitle")}
        </Typography>
        <Typography variant="body2" sx={{ color: "text.secondary", textAlign: "center" }}>
          {loadError}
        </Typography>
        <Button size="small" variant="outlined" onClick={() => setReloadNonce((n) => n + 1)}>
          {t("websocket.retry")}
        </Button>
      </Stack>
    );
  }

  if (messages.length === 0 && !windowTrimmed) {
    return (
      <Stack
        sx={{
          alignItems: "center",
          justifyContent: "center",
          flex: 1,
          gap: 1,
          py: 4,
        }}
      >
        <Typography
          variant="body1"
          sx={{
            color: "text.secondary",
          }}
        >
          {t("websocket.emptyTitle")}
        </Typography>
        <Typography
          variant="body2"
          sx={{
            color: "text.secondary",
          }}
        >
          {t("websocket.emptyDescription")}
        </Typography>
      </Stack>
    );
  }

  return (
    <Stack sx={{ flex: 1, minHeight: 0, overflowY: "auto" }}>
      {windowTrimmed && (
        <Typography variant="caption" sx={{ px: 1, color: "text.secondary" }}>
          {t("websocket.windowTrimmed")}
        </Typography>
      )}
      {/* Filter bar */}
      <Stack
        direction="row"
        spacing={1}
        useFlexGap
        sx={{
          px: 1,
          py: 0.5,
          alignItems: "center",
          flexWrap: "wrap",
          flexShrink: 0,
          rowGap: 0.5,
          "& .MuiTabs-root": { minHeight: 28, flexShrink: 0, maxWidth: "100%" },
          "& .MuiTab-root": { px: 1 },
        }}
      >
        <Tabs onChange={handleDirectionChange} variant="scrollable" value={directionFilter}>
          <Tab label={t("websocket.directionAll")} sx={{ minHeight: 28, py: 0 }} value="all" />
          <Tab
            label={t("websocket.directionSent")}
            sx={{ minHeight: 28, py: 0 }}
            value="clientToServer"
          />
          <Tab
            label={t("websocket.directionReceived")}
            sx={{ minHeight: 28, py: 0 }}
            value="serverToClient"
          />
        </Tabs>
        <Tabs onChange={handleOpcodeChange} variant="scrollable" value={opcodeFilter}>
          <Tab label={t("websocket.opcodeAll")} sx={{ minHeight: 28, py: 0 }} value="all" />
          <Tab label={t("websocket.opcodeText")} sx={{ minHeight: 28, py: 0 }} value="text" />
          <Tab label={t("websocket.opcodeBinary")} sx={{ minHeight: 28, py: 0 }} value="binary" />
          <Tab label={t("websocket.opcodeControl")} sx={{ minHeight: 28, py: 0 }} value="control" />
        </Tabs>
        <TextField
          size="small"
          placeholder={t("websocket.searchPlaceholder")}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          sx={{
            flex: "1 1 160px",
            minWidth: 120,
            "& .MuiInputBase-input": { py: 0.5, fontSize: 13 },
          }}
        />
        {/* Connection status */}
        <Tooltip arrow title={t("websocket.connectionStatusTooltip", { status: statusLabel })}>
          <Stack
            direction="row"
            spacing={0.5}
            sx={{
              alignItems: "center",
              cursor: "default",
              whiteSpace: "nowrap",
            }}
          >
            <FiberManualRecordRoundedIcon
              sx={{ fontSize: 12, color: isActive ? "success.main" : "action.disabled" }}
            />
            <Typography
              variant="caption"
              sx={{
                color: "text.secondary",
              }}
            >
              {statusLabel}
            </Typography>
          </Stack>
        </Tooltip>
        {/* Compose button */}
        <Tooltip arrow title={t("websocket.composeButton")}>
          <span>
            <IconButton
              aria-label={t("websocket.composeButton")}
              size="small"
              onClick={handleCompose}
              disabled={!isActive}
              sx={{ p: 0.5 }}
            >
              <SendRoundedIcon fontSize="small" />
            </IconButton>
          </span>
        </Tooltip>
      </Stack>
      {/* Message list + detail */}
      {filtered.length === 0 ? (
        <Stack
          role="status"
          sx={{
            alignItems: "center",
            flex: 1,
            gap: 1,
            justifyContent: "center",
            px: 2,
            py: 4,
            textAlign: "center",
          }}
        >
          <Typography variant="body1" sx={{ color: "text.secondary" }}>
            {t("websocket.filteredEmptyTitle")}
          </Typography>
          <Typography variant="body2" sx={{ color: "text.secondary" }}>
            {t("websocket.filteredEmptyDescription")}
          </Typography>
          <Button size="small" variant="outlined" onClick={handleClearFilters}>
            {t("websocket.clearFilters")}
          </Button>
        </Stack>
      ) : (
        <Box sx={{ display: "flex", flex: 1, minHeight: MESSAGE_ROW_HEIGHT, overflow: "hidden" }}>
          <Box
            ref={listContainerRef}
            role="listbox"
            aria-label={t("websocket.messagesListLabel")}
            sx={{
              flex: 1,
              minWidth: "min(58%, 18em)",
              borderRight: 1,
              borderColor: "divider",
              overflow: "auto",
            }}
          >
            <Box sx={{ height: listVirtualizer.getTotalSize(), position: "relative" }}>
              {virtualItems.map((virtualItem) => {
                const msg = filtered[virtualItem.index];
                if (!msg) return null;

                return (
                  <Box
                    key={virtualItem.key}
                    data-index={virtualItem.index}
                    style={{
                      position: "absolute",
                      top: virtualItem.start,
                      left: 0,
                      width: "100%",
                      height: virtualItem.size,
                    }}
                  >
                    <MessageRow
                      count={filtered.length}
                      index={virtualItem.index}
                      message={msg}
                      selected={msg.id === selected?.id}
                      tabIndex={
                        msg.id === selected?.id
                          ? 0
                          : virtualItem.index === fallbackTabStopIndex
                            ? 0
                            : -1
                      }
                      isActive={isActive}
                      onMoveSelection={handleMoveSelection}
                      onSelect={() => setSelectedId(msg.id)}
                      onReplay={handleEditReplay}
                    />
                  </Box>
                );
              })}
            </Box>
          </Box>

          <Box sx={{ flex: 1, minHeight: 0, overflow: "auto", p: 1.5 }}>
            {selected ? (
              // Key by frame id: local format state is initialised from the
              // frame's opcode/JSON-ness, so remounting avoids one stale-format
              // render (which would format the new payload in the previous
              // frame's format before the reset effect ran).
              <MessageDetail key={selected.id} message={selected} onCopy={handleCopy} />
            ) : (
              <Typography
                variant="body2"
                sx={{
                  color: "text.secondary",
                  pt: 2,
                  textAlign: "center",
                }}
              >
                {t("websocket.selectMessage")}
              </Typography>
            )}
          </Box>
        </Box>
      )}
      {/* Compose panel */}
      <Collapse
        in={composeOpen}
        sx={{ flexShrink: 0 }}
        onEntered={(panel) => {
          const pane = panel.parentElement;
          if (pane) pane.scrollTop = pane.scrollHeight;
        }}
      >
        <Stack
          spacing={1}
          sx={{
            px: 1.5,
            py: 1,
            borderTop: 1,
            borderColor: "divider",
            bgcolor: alpha(theme.palette.background.default, 0.5),
          }}
        >
          <Typography
            variant="caption"
            sx={{
              fontWeight: 500,
            }}
          >
            {t("websocket.composeTitle")}
          </Typography>
          <Stack
            direction="row"
            spacing={1}
            useFlexGap
            sx={{
              alignItems: "center",
              flexWrap: "wrap",
            }}
          >
            <ToggleButtonGroup
              size="small"
              value={composeDirection}
              exclusive
              onChange={(_, val) => {
                if (val) setComposeDirection(val as WsMessageDirection);
              }}
              sx={{ height: 28 }}
            >
              <ToggleButton
                value="clientToServer"
                sx={{ px: 1.5, py: 0.25, fontSize: 12, textTransform: "none" }}
              >
                {t("websocket.sendToServer")}
              </ToggleButton>
              <ToggleButton
                value="serverToClient"
                sx={{ px: 1.5, py: 0.25, fontSize: 12, textTransform: "none" }}
              >
                {t("websocket.sendToClient")}
              </ToggleButton>
            </ToggleButtonGroup>
            <ToggleButtonGroup
              size="small"
              value={composeOpcode}
              exclusive
              onChange={(_, val) => {
                if (val) setComposeOpcode(val as ComposeOpcode);
              }}
              sx={{ height: 28 }}
            >
              <ToggleButton
                value="text"
                sx={{ px: 1.5, py: 0.25, fontSize: 12, textTransform: "none" }}
              >
                {t("websocket.composeOpcodeText")}
              </ToggleButton>
              <ToggleButton
                value="ping"
                sx={{ px: 1.5, py: 0.25, fontSize: 12, textTransform: "none" }}
              >
                {t("websocket.composeOpcodePing")}
              </ToggleButton>
              <ToggleButton
                value="pong"
                sx={{ px: 1.5, py: 0.25, fontSize: 12, textTransform: "none" }}
              >
                {t("websocket.composeOpcodePong")}
              </ToggleButton>
            </ToggleButtonGroup>
          </Stack>
          <TextField
            multiline
            minRows={2}
            maxRows={6}
            size="small"
            placeholder={t("websocket.payloadPlaceholder")}
            value={composePayload}
            onChange={(e) => setComposePayload(e.target.value)}
            sx={{ "& .MuiInputBase-input": { fontSize: 13, fontFamily: fontFamilies.mono } }}
          />
          <Stack
            direction="row"
            spacing={1}
            sx={{
              justifyContent: "flex-end",
            }}
          >
            <Button
              size="small"
              onClick={() => setComposeOpen(false)}
              sx={{ textTransform: "none" }}
            >
              {t("common.actions.cancel")}
            </Button>
            <Button
              size="small"
              variant="contained"
              disabled={!isActive || !composePayload.trim() || injecting}
              onClick={handleInject}
              startIcon={<SendRoundedIcon fontSize="small" />}
              sx={{ textTransform: "none" }}
            >
              {t("websocket.sendButton")}
            </Button>
          </Stack>
        </Stack>
      </Collapse>
      <Snackbar
        autoHideDuration={1800}
        message={snackbarMsg}
        onClose={() => setSnackbarOpen(false)}
        open={snackbarOpen}
      />
    </Stack>
  );
}

function MessageRowImpl({
  count,
  index,
  message,
  selected,
  tabIndex,
  isActive,
  onMoveSelection,
  onSelect,
  onReplay,
}: {
  count: number;
  index: number;
  message: WsMessage;
  selected: boolean;
  tabIndex: number;
  isActive: boolean;
  onMoveSelection: (index: number) => void;
  onSelect: () => void;
  onReplay: (msg: WsMessage) => void;
}) {
  const { t } = useI18n();
  const theme = useTheme();
  const isSent = message.direction === "clientToServer";
  const preview = message.payloadText
    ? message.payloadText.length > 60
      ? message.payloadText.slice(0, 60) + "..."
      : message.payloadText
    : `[Binary ${formatBytes(message.payloadSize)}]`;

  const canReplay = isActive && !!message.payloadText;

  const handleKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      // The replay button owns its own keyboard activation.
      if (event.target !== event.currentTarget) return;
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        onSelect();
        return;
      }
      if (
        event.key !== "ArrowDown" &&
        event.key !== "ArrowUp" &&
        event.key !== "Home" &&
        event.key !== "End"
      ) {
        return;
      }
      event.preventDefault();
      const nextIndex =
        event.key === "ArrowDown"
          ? Math.min(index + 1, count - 1)
          : event.key === "ArrowUp"
            ? Math.max(index - 1, 0)
            : event.key === "Home"
              ? 0
              : count - 1;
      if (nextIndex !== index) {
        onMoveSelection(nextIndex);
      }
    },
    [count, index, onMoveSelection, onSelect],
  );

  return (
    <ButtonBase
      component="div"
      role="option"
      aria-selected={selected}
      data-ws-message-index={index}
      tabIndex={tabIndex}
      onClick={onSelect}
      onKeyDown={handleKeyDown}
      sx={{
        alignItems: "center",
        borderRadius: 1,
        boxSizing: "border-box",
        cursor: "pointer",
        display: "flex",
        gap: message.truncated ? 0.5 : 0.75,
        justifyContent: "flex-start",
        px: 1,
        py: 0.75,
        mx: 0.5,
        my: 0.25,
        textAlign: "left",
        width: "calc(100% - 8px)",

        bgcolor: selected
          ? "action.selected"
          : isSent
            ? alpha(theme.palette.primary.main, 0.06)
            : "transparent",

        borderLeft: 2,
        borderColor: isSent ? "primary.main" : "transparent",

        "&:hover": {
          bgcolor: selected
            ? "action.selected"
            : isSent
              ? alpha(theme.palette.primary.main, 0.1)
              : "action.hover",
        },
        "&:focus-visible": {
          outline: "2px solid",
          outlineColor: "primary.main",
          outlineOffset: -2,
        },
      }}
    >
      <Typography
        variant="caption"
        sx={{
          color: "text.secondary",
          minWidth: 52,
          flexShrink: 0,
          fontVariantNumeric: "tabular-nums",
        }}
      >
        {formatTimestamp(message.timestamp)}
      </Typography>
      <Chip
        size="small"
        label={message.opcode}
        color={opcodeColor(message.opcode as WsOpcode)}
        sx={{ height: 20, fontSize: 11, minWidth: 44 }}
      />
      {message.truncated && (
        <Tooltip arrow title={t("websocket.truncatedTooltip")}>
          <Chip
            size="small"
            label={t("websocket.truncated")}
            color="warning"
            variant="outlined"
            sx={{ height: 20, fontSize: 11, "& .MuiChip-label": { px: 0.5 } }}
          />
        </Tooltip>
      )}
      <Typography
        variant="caption"
        sx={{
          flex: 1,
          minWidth: 0,
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {preview}
      </Typography>
      <Typography
        variant="caption"
        sx={{
          color: "text.secondary",
          fontVariantNumeric: "tabular-nums",
          whiteSpace: "nowrap",
        }}
      >
        {formatBytes(message.payloadSize)}
      </Typography>
      {canReplay && (
        <Tooltip arrow title={t("websocket.replayTooltip")}>
          <IconButton
            aria-label={t("websocket.replayButton")}
            size="small"
            onClick={(e) => {
              e.stopPropagation();
              onReplay(message);
            }}
            onKeyDown={(event) => event.stopPropagation()}
            sx={{ p: 0.25 }}
          >
            <PlayArrowRoundedIcon sx={{ fontSize: 16 }} />
          </IconButton>
        </Tooltip>
      )}
    </ButtonBase>
  );
}

const MessageRow = memo(MessageRowImpl);

function MessageDetail({
  message,
  onCopy,
}: {
  message: WsMessage;
  onCopy: (text: string) => void;
}) {
  const { t } = useI18n();
  const isSent = message.direction === "clientToServer";
  const canJson = useMemo(() => isJsonString(message.payloadText), [message.payloadText]);
  const defaultFormat: PayloadFormat =
    message.opcode === "binary" ? "hex" : canJson ? "json" : "text";
  const [format, setFormat] = useState<PayloadFormat>(defaultFormat);

  // Reset format when selected message changes
  useEffect(() => {
    setFormat(message.opcode === "binary" ? "hex" : canJson ? "json" : "text");
  }, [message.id, message.opcode, canJson]);

  const payloadText = message.payloadText ?? "";

  // P1-6: JSON/text formatting is memoised once per (format, payload) and Copy
  // reuses it. Hex is never formatted here: HexCodeBlock formats only the
  // bounded 512 KiB display prefix, and the complete hex dump is generated on
  // demand inside the Copy click handler (never stored in display state).
  const formattedTextPayload = useMemo(() => {
    if (format === "json" && payloadText) {
      return formatJsonPayload(payloadText);
    }
    if (format === "hex") {
      return "";
    }
    return payloadText;
  }, [format, payloadText]);

  const [copyingPayload, setCopyingPayload] = useState(false);

  // P1-6 follow-up: the complete hex dump for a large frame is formatted in
  // chunks with event-loop yields (see formatHexDumpAsync); the button stays
  // disabled while the copy is in flight so re-clicks cannot stack more
  // formatting work on the main thread.
  const handleCopyPayload = useCallback(async () => {
    if (!payloadText || copyingPayload) {
      return;
    }
    setCopyingPayload(true);
    try {
      const value = format === "hex" ? await formatHexDumpAsync(payloadText) : formattedTextPayload;
      onCopy(value);
    } finally {
      setCopyingPayload(false);
    }
  }, [copyingPayload, format, formattedTextPayload, onCopy, payloadText]);

  const isBinaryWithoutText = message.opcode === "binary" && !message.payloadText;

  return (
    <Stack spacing={1.5}>
      {/* Frame metadata card */}
      <Box
        sx={{
          border: 1,
          borderColor: "divider",
          borderRadius: 1,
          p: 1.5,
        }}
      >
        <Typography
          variant="caption"
          sx={{
            color: "text.secondary",
            mb: 0.75,
            display: "block",
            fontWeight: 500,
          }}
        >
          {t("websocket.frameDetails")}
        </Typography>
        <Stack
          direction="row"
          spacing={2}
          useFlexGap
          sx={{
            flexWrap: "wrap",
          }}
        >
          <Stack
            direction="row"
            spacing={0.5}
            sx={{
              alignItems: "center",
            }}
          >
            <Typography
              variant="caption"
              sx={{
                color: "text.secondary",
              }}
            >
              {t("websocket.direction")}:
            </Typography>
            <Chip
              size="small"
              label={isSent ? t("websocket.directionSent") : t("websocket.directionReceived")}
              color={isSent ? "primary" : "secondary"}
              variant="outlined"
              sx={{ height: 20, fontSize: 11 }}
            />
          </Stack>
          <Stack
            direction="row"
            spacing={0.5}
            sx={{
              alignItems: "center",
            }}
          >
            <Typography
              variant="caption"
              sx={{
                color: "text.secondary",
              }}
            >
              {t("websocket.opcode")}:
            </Typography>
            <Chip
              size="small"
              label={message.opcode}
              color={opcodeColor(message.opcode as WsOpcode)}
              sx={{ height: 20, fontSize: 11 }}
            />
          </Stack>
          <Stack
            direction="row"
            spacing={0.5}
            sx={{
              alignItems: "center",
            }}
          >
            <Typography
              variant="caption"
              sx={{
                color: "text.secondary",
              }}
            >
              {t("websocket.fin")}:
            </Typography>
            <Typography
              variant="caption"
              sx={{
                fontWeight: 500,
              }}
            >
              {message.fin ? "true" : "false"}
            </Typography>
          </Stack>
          <Stack
            direction="row"
            spacing={0.5}
            sx={{
              alignItems: "center",
            }}
          >
            <Typography
              variant="caption"
              sx={{
                color: "text.secondary",
              }}
            >
              {t("websocket.timestamp")}:
            </Typography>
            <Typography
              variant="caption"
              sx={{
                fontFamily: fontFamilies.mono,
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {new Date(message.timestamp).toLocaleString()}
            </Typography>
          </Stack>
          <Stack
            direction="row"
            spacing={0.5}
            sx={{
              alignItems: "center",
            }}
          >
            <Typography
              variant="caption"
              sx={{
                color: "text.secondary",
              }}
            >
              {t("websocket.payloadSize")}:
            </Typography>
            <Typography
              variant="caption"
              sx={{
                fontWeight: 500,
              }}
            >
              {formatBytes(message.payloadSize)}
            </Typography>
          </Stack>
        </Stack>
      </Box>
      {/* P2 4.1-7: reassembly hit the capture cap — the payload below is only
          a prefix of the original message, never present it as complete. */}
      {message.truncated && (
        <Alert severity="warning" variant="outlined" icon={false} sx={{ py: 0.5 }}>
          {t("websocket.truncatedNotice", { size: formatBytes(message.payloadSize) })}
        </Alert>
      )}
      {/* Format toggle + copy */}
      <Stack
        direction="row"
        spacing={1}
        sx={{
          alignItems: "center",
          justifyContent: "space-between",
        }}
      >
        <ToggleButtonGroup
          size="small"
          value={format}
          exclusive
          onChange={(_, val) => {
            if (val) setFormat(val as PayloadFormat);
          }}
          sx={{ height: 28 }}
        >
          <ToggleButton
            value="text"
            sx={{ px: 1.5, py: 0.25, fontSize: 12, textTransform: "none" }}
          >
            {t("websocket.formatText")}
          </ToggleButton>
          <ToggleButton
            value="json"
            disabled={!canJson}
            sx={{ px: 1.5, py: 0.25, fontSize: 12, textTransform: "none" }}
          >
            {t("websocket.formatJson")}
          </ToggleButton>
          <ToggleButton value="hex" sx={{ px: 1.5, py: 0.25, fontSize: 12, textTransform: "none" }}>
            {t("websocket.formatHex")}
          </ToggleButton>
        </ToggleButtonGroup>

        <Tooltip arrow title={t("websocket.copyPayload")}>
          <span>
            <IconButton
              aria-label={t("websocket.copyPayload")}
              disabled={!payloadText || copyingPayload}
              onClick={handleCopyPayload}
              size="small"
              sx={{ p: 0.75 }}
            >
              <ContentCopyRoundedIcon fontSize="small" />
            </IconButton>
          </span>
        </Tooltip>
      </Stack>
      {/* Payload content */}
      <Box
        sx={{
          flex: 1,
          minHeight: 0,
          overflow: "auto",
          borderRadius: 1,
          bgcolor: "background.paper",
        }}
      >
        {isBinaryWithoutText ? (
          <Typography
            variant="body2"
            sx={{
              color: "text.secondary",
              p: 2,
              textAlign: "center",
            }}
          >
            {t("websocket.binaryHexUnavailable", { size: formatBytes(message.payloadSize) })}
          </Typography>
        ) : format === "json" && canJson ? (
          <SearchableCodeBlock code={formattedTextPayload} language="json" searchQuery="" />
        ) : format === "hex" ? (
          <HexCodeBlock
            text={payloadText}
            totalByteLengthHint={message.opcode === "text" ? message.payloadSize : undefined}
          />
        ) : (
          <SearchableCodeBlock code={formattedTextPayload} language="plain" searchQuery="" />
        )}
      </Box>
    </Stack>
  );
}

const HEX_LINE_HEIGHT = 20;
const HEX_VIRTUALIZE_LINE_THRESHOLD = 320;
const HEX_VIEWPORT_HEIGHT = 420;

/**
 * P1-6: Hex view for WebSocket frames.
 *
 * The former implementation split the complete hex dump into lines and mapped
 * every one of them to several spans — a 1 MiB frame produced ~65k rows and
 * ~260k DOM nodes. The view now builds only the documented display prefix
 * (`WS_HEX_DISPLAY_LINE_BUDGET` = 512 KiB / 32,768 lines) without constructing
 * the full-frame hex string, and only mounts the lines inside the viewport
 * window. Larger frames show an explicit notice; the Copy button (owned by
 * `MessageDetail`) generates the complete hex dump on demand.
 */
export function HexCodeBlock({
  text,
  maxDisplayLines = WS_HEX_DISPLAY_LINE_BUDGET,
  totalByteLengthHint,
}: {
  text: string;
  /** Test seam: defaults to the production 32,768-line display budget. */
  maxDisplayLines?: number;
  /**
   * Frame metadata byte length (for text frames `message.payloadSize`). When
   * it exceeds the display budget, the view formats only the prefix and
   * derives the total line count without scanning the full payload text.
   */
  totalByteLengthHint?: number | undefined;
}) {
  const { t } = useI18n();
  const theme = useTheme();
  const view = useMemo(
    () => buildHexDumpView(text, maxDisplayLines, totalByteLengthHint),
    [text, maxDisplayLines, totalByteLengthHint],
  );
  const virtualize = view.displayedLineCount > HEX_VIRTUALIZE_LINE_THRESHOLD;
  const { containerRef, endIndex, offsetTop, startIndex, totalHeight } = useVirtualWindow(
    view.displayedLineCount,
    HEX_LINE_HEIGHT,
  );

  // Selecting another frame (or narrowing the budget) keeps the same component
  // instance: reset the scroll offset so a stale window cannot point past the
  // end of the new dump and render an empty viewport.
  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    container.scrollTop = 0;
    container.dispatchEvent(new Event("scroll"));
  }, [containerRef, text, maxDisplayLines, totalByteLengthHint]);

  const visibleRows = virtualize
    ? view.lines
        .slice(startIndex, endIndex)
        .map((line, offset) => ({ index: startIndex + offset, line }))
    : view.lines.map((line, index) => ({ index, line }));

  const renderRow = ({ index, line }: { index: number; line: string }) => (
    <Box
      component="div"
      data-hex-line-index={index}
      key={index}
      sx={{
        display: "block",
        height: HEX_LINE_HEIGHT,
        lineHeight: `${HEX_LINE_HEIGHT}px`,
        whiteSpace: "pre",
      }}
    >
      <Box component="span" sx={{ color: theme.palette.text.secondary, userSelect: "none" }}>
        {line.slice(0, 10)}
      </Box>
      <Box component="span" sx={{ color: "text.primary" }}>
        {line.slice(10, 58)}
      </Box>
      <Box component="span" sx={{ color: theme.palette.text.secondary, userSelect: "none" }}>
        {line.slice(58)}
      </Box>
    </Box>
  );

  const monospaceSx = {
    bgcolor: "background.paper",
    color: "text.primary",
    fontFamily: fontFamilies.mono,
    fontSize: 12.5,
    lineHeight: 1.6,
    m: 0,
    minHeight: 0,
    overflow: "auto",
    px: 1,
    py: 0.75,
    whiteSpace: "pre",
    wordBreak: "keep-all",
  } as const;

  return (
    <Stack spacing={1}>
      {view.truncated ? (
        <Alert severity="info" variant="outlined" icon={false} sx={{ py: 0.5 }}>
          {t("websocket.hexViewLimited", {
            size: formatBytes(view.displayedByteCount),
            shownLines: view.displayedLineCount,
            totalLines: view.totalLineCount,
          })}
        </Alert>
      ) : null}
      {/* The scroll container stays mounted across the plain/virtual switch so
          the shared virtual-window listeners keep observing the same node. */}
      <Box
        ref={containerRef}
        data-testid="ws-hex-viewport"
        sx={
          virtualize
            ? {
                ...monospaceSx,
                height: HEX_VIEWPORT_HEIGHT,
                maxHeight: "60vh",
                overflow: "auto",
                borderRadius: 1,
              }
            : monospaceSx
        }
      >
        {virtualize ? (
          <Box
            component="pre"
            sx={{
              m: 0,
              minWidth: "100%",
              position: "relative",
              width: "max-content",
              height: totalHeight,
            }}
          >
            <Box sx={{ left: 0, position: "absolute", right: 0, top: offsetTop }}>
              {visibleRows.map(renderRow)}
            </Box>
          </Box>
        ) : (
          <Box component="pre" sx={{ m: 0 }}>
            {visibleRows.map(renderRow)}
          </Box>
        )}
      </Box>
    </Stack>
  );
}
