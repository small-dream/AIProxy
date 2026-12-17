import ChevronRightRoundedIcon from "@mui/icons-material/ChevronRightRounded";
import DataObjectRoundedIcon from "@mui/icons-material/DataObjectRounded";
import DescriptionOutlinedIcon from "@mui/icons-material/DescriptionOutlined";
import ExpandMoreRoundedIcon from "@mui/icons-material/ExpandMoreRounded";
import FolderRoundedIcon from "@mui/icons-material/FolderRounded";
import KeyRoundedIcon from "@mui/icons-material/KeyRounded";
import {
  Box,
  IconButton,
  ListItemIcon,
  ListItemText,
  Menu,
  MenuItem,
  Snackbar,
  Tooltip,
  Typography,
} from "@mui/material";
import { alpha, useTheme } from "@mui/material/styles";
import type { Theme } from "@mui/material/styles";
import {
  useCallback,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { useI18n } from "@/i18n";
import { copyText } from "@/lib/clipboard";
import {
  buildContextMenuSlotProps,
  contextMenuItemTextProps,
  getContextMenuIconSx,
  getContextMenuItemSx,
} from "./context-menu.styles";
import {
  clampNumber,
  findNormalizedMatchIndex,
  formatJsonPrimitive,
  getJsonChildren,
  isJsonObject,
  normalizeSearch,
  serializeJsonNode,
  type JsonValue,
  type SearchMatcher,
} from "./session-inspector.helpers";
import {
  InspectorFlatTable,
  getWorkbenchFontSize,
  renderHighlightedText,
  useVirtualWindow,
} from "./SessionInspectorShared";

const JSON_TREE_ROW_HEIGHT = 20;
const JSON_TREE_FONT_SIZE = 12.5;
const JSON_TREE_NAME_COLUMN_RATIO_DEFAULT = 1 / 3;
const JSON_TREE_TYPE_COLUMN_RATIO_DEFAULT = 1 / 3;
const JSON_TREE_NAME_COLUMN_RATIO_MIN = 0.16;
const JSON_TREE_TYPE_COLUMN_RATIO_MIN = 0.12;
const JSON_TREE_VALUE_COLUMN_RATIO_MIN = 0.14;

type JsonTreeRow = {
  depth: number;
  hasChildren: boolean;
  isExpanded: boolean;
  name?: string;
  path: string;
  value: JsonValue;
};

type JsonTreeContextMenuState = {
  anchorPosition: { left: number; top: number };
  row: JsonTreeRow;
};

function rowMatchesTexts(matcher: SearchMatcher, texts: (string | undefined)[]): boolean {
  return texts.some((text) => text !== undefined && text.length > 0 && matcher(text).length > 0);
}

export function SessionInspectorJsonTree({
  currentMatchIndex,
  matcher,
  onMatchCountChange,
  searchQuery,
  value,
}: {
  currentMatchIndex?: number | undefined;
  matcher?: SearchMatcher | null | undefined;
  onMatchCountChange?: ((count: number) => void) | undefined;
  searchQuery: string;
  value: JsonValue;
}) {
  const { t } = useI18n();
  const theme = useTheme();
  const [expandedPaths, setExpandedPaths] = useState<Set<string>>(() => new Set(["root"]));
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [contextMenuState, setContextMenuState] = useState<JsonTreeContextMenuState | null>(null);
  const [snackbarMessage, setSnackbarMessage] = useState<string | null>(null);
  const [nameColumnRatio, setNameColumnRatio] = useState(JSON_TREE_NAME_COLUMN_RATIO_DEFAULT);
  const [typeColumnRatio, setTypeColumnRatio] = useState(JSON_TREE_TYPE_COLUMN_RATIO_DEFAULT);
  const [viewportHeight, setViewportHeight] = useState(0);
  const tableRef = useRef<HTMLDivElement | null>(null);
  const dragFrameRef = useRef<number | null>(null);
  // P3: tracks the active drag cleanup so a mid-drag unmount (switching the
  // selected session remounts the inspector) removes the window pointer
  // listeners AND restores `body` cursor/user-select. Without this the whole app
  // stayed in "col-resize / cannot select text" mode until another full drag.
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const deferredSearchQuery = useDeferredValue(searchQuery);
  const menuItemSx = getContextMenuItemSx(theme);
  const iconSx = getContextMenuIconSx(theme);

  useEffect(() => {
    setExpandedPaths(new Set(["root"]));
    setSelectedPath(null);
    setContextMenuState(null);
    setSnackbarMessage(null);
  }, [value]);

  useEffect(() => {
    return () => {
      if (dragFrameRef.current) {
        window.cancelAnimationFrame(dragFrameRef.current);
      }
    };
  }, []);

  const handleContextMenuOpen = useCallback((row: JsonTreeRow, event: ReactMouseEvent) => {
    event.preventDefault();
    setSelectedPath(row.path);
    setContextMenuState({
      anchorPosition: { left: event.clientX - 2, top: event.clientY - 4 },
      row,
    });
  }, []);

  const handleContextMenuClose = useCallback(() => {
    setContextMenuState(null);
  }, []);

  const handleCopyKey = useCallback(async () => {
    if (!contextMenuState) {
      return;
    }

    const copied = await copyText(contextMenuState.row.name ?? t("inspector.json.root"), {
      successMessage: t("contextMenu.copiedToClipboard"),
      failureMessage: t("contextMenu.copyFailed"),
      notify: (message) => setSnackbarMessage(message),
    });
    if (copied) {
      setContextMenuState(null);
    }
  }, [contextMenuState, t]);

  const handleCopyValue = useCallback(async () => {
    if (!contextMenuState) {
      return;
    }

    const copied = await copyText(serializeJsonNode(contextMenuState.row.value), {
      successMessage: t("contextMenu.copiedToClipboard"),
      failureMessage: t("contextMenu.copyFailed"),
      notify: (message) => setSnackbarMessage(message),
    });
    if (copied) {
      setContextMenuState(null);
    }
  }, [contextMenuState, t]);

  const togglePath = useCallback((path: string) => {
    setExpandedPaths((currentPaths) => {
      const nextPaths = new Set(currentPaths);

      if (nextPaths.has(path)) {
        nextPaths.delete(path);
      } else {
        nextPaths.add(path);
      }

      return nextPaths;
    });
  }, []);

  const autoExpandedPaths = useMemo(() => {
    const normalizedQuery = normalizeSearch(deferredSearchQuery);

    if (!normalizedQuery || normalizedQuery.length < 2) {
      return new Set<string>(["root"]);
    }

    const paths = new Set<string>(["root"]);
    collectMatchingExpansionPaths(value, normalizedQuery, "root", undefined, paths);
    return paths;
  }, [deferredSearchQuery, value]);

  const effectiveExpandedPaths = useMemo(() => {
    if (!matcher) return autoExpandedPaths;
    const paths = new Set(autoExpandedPaths);
    collectMatcherExpansionPaths(value, matcher, "root", undefined, paths);
    return paths;
  }, [autoExpandedPaths, matcher, value]);

  const rows = useMemo(
    () => buildVisibleJsonRows(value, expandedPaths, effectiveExpandedPaths),
    [effectiveExpandedPaths, expandedPaths, value],
  );

  const matchingRowPaths = useMemo(() => {
    if (!matcher) return [];
    const paths: string[] = [];
    for (const row of rows) {
      const displayName = row.name ?? t("inspector.json.root");
      const rowType = getJsonDisplayType(row.value, t);
      const rowValue = row.hasChildren ? "" : formatJsonPrimitive(row.value);
      if (rowMatchesTexts(matcher, [displayName, rowType, rowValue])) {
        paths.push(row.path);
      }
    }
    return paths;
  }, [matcher, rows, t]);

  useEffect(() => {
    if (onMatchCountChange) {
      onMatchCountChange(matchingRowPaths.length);
    }
  }, [matchingRowPaths.length, matcher, onMatchCountChange]);

  const { containerRef, endIndex, offsetTop, startIndex, totalHeight } = useVirtualWindow(
    rows.length,
    JSON_TREE_ROW_HEIGHT,
  );

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return undefined;

    const updateViewportHeight = () => {
      setViewportHeight(container.clientHeight);
    };

    updateViewportHeight();

    if (typeof ResizeObserver !== "undefined") {
      const resizeObserver = new ResizeObserver(updateViewportHeight);
      resizeObserver.observe(container);
      return () => resizeObserver.disconnect();
    }

    window.addEventListener("resize", updateViewportHeight);
    return () => window.removeEventListener("resize", updateViewportHeight);
  }, [containerRef]);

  useEffect(() => {
    if (!matcher || matchingRowPaths.length === 0 || currentMatchIndex === undefined) return;
    const targetPath = matchingRowPaths[currentMatchIndex];
    const targetRowIndex = targetPath ? rows.findIndex((row) => row.path === targetPath) : -1;

    if (targetPath) {
      setSelectedPath(targetPath);
    }

    const container = containerRef.current;
    if (!container || targetRowIndex === -1) {
      return;
    }

    const frameId = window.requestAnimationFrame(() => {
      const centeredScrollTop = Math.max(
        0,
        targetRowIndex * JSON_TREE_ROW_HEIGHT -
          Math.max(0, container.clientHeight - JSON_TREE_ROW_HEIGHT) / 2,
      );

      container.scrollTop = centeredScrollTop;
      container.dispatchEvent(new Event("scroll"));
    });

    return () => window.cancelAnimationFrame(frameId);
  }, [containerRef, currentMatchIndex, matcher, matchingRowPaths, rows]);

  const visibleRows = rows.slice(startIndex, endIndex);
  const valueColumnRatio = Math.max(
    JSON_TREE_VALUE_COLUMN_RATIO_MIN,
    1 - nameColumnRatio - typeColumnRatio,
  );
  const columnTemplate = `minmax(0, ${nameColumnRatio}fr) minmax(0, ${typeColumnRatio}fr) minmax(0, ${valueColumnRatio}fr)`;
  const typeDividerRatio = nameColumnRatio + typeColumnRatio;
  const virtualHeight = Math.max(totalHeight, viewportHeight);

  const startColumnResize = useCallback(
    (divider: "name" | "type", event: ReactPointerEvent<HTMLDivElement>) => {
      const container = containerRef.current;
      const table = tableRef.current;
      if (!container || !table) return;

      event.preventDefault();
      const pointerId = event.pointerId;
      event.currentTarget.setPointerCapture(pointerId);

      const updateColumnWidth = (clientX: number) => {
        const tableBounds = table.getBoundingClientRect();
        const totalWidth = Math.max(1, Math.min(table.clientWidth, container.clientWidth));
        const localRatio = (clientX - tableBounds.left) / totalWidth;

        if (dragFrameRef.current) {
          window.cancelAnimationFrame(dragFrameRef.current);
        }

        dragFrameRef.current = window.requestAnimationFrame(() => {
          if (divider === "name") {
            setNameColumnRatio(
              clampNumber(
                localRatio,
                JSON_TREE_NAME_COLUMN_RATIO_MIN,
                typeDividerRatio - JSON_TREE_TYPE_COLUMN_RATIO_MIN,
              ),
            );
            return;
          }

          const nextTypeDividerRatio = clampNumber(
            localRatio,
            nameColumnRatio + JSON_TREE_TYPE_COLUMN_RATIO_MIN,
            1 - JSON_TREE_VALUE_COLUMN_RATIO_MIN,
          );
          setTypeColumnRatio(nextTypeDividerRatio - nameColumnRatio);
        });
      };

      updateColumnWidth(event.clientX);

      const previousCursor = document.body.style.cursor;
      const previousUserSelect = document.body.style.userSelect;
      document.body.style.cursor = "col-resize";
      document.body.style.userSelect = "none";

      const handlePointerMove = (moveEvent: PointerEvent) => {
        updateColumnWidth(moveEvent.clientX);
      };

      const stopResize = () => {
        dragCleanupRef.current = null;
        document.body.style.cursor = previousCursor;
        document.body.style.userSelect = previousUserSelect;
        window.removeEventListener("pointermove", handlePointerMove);
        window.removeEventListener("pointerup", stopResize);
        window.removeEventListener("pointercancel", stopResize);
      };

      dragCleanupRef.current = stopResize;
      window.addEventListener("pointermove", handlePointerMove);
      window.addEventListener("pointerup", stopResize);
      window.addEventListener("pointercancel", stopResize);
    },
    [containerRef, nameColumnRatio, typeDividerRatio],
  );

  // P3: release a drag that was in flight when the tree unmounted.
  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
      if (dragFrameRef.current) {
        window.cancelAnimationFrame(dragFrameRef.current);
        dragFrameRef.current = null;
      }
    };
  }, []);

  return (
    <Box
      ref={containerRef}
      sx={{
        bgcolor: "transparent",
        flex: 1,
        minHeight: 0,
        overflow: "auto",
        position: "relative",
        px: 1.25,
        py: 0.5,
      }}
    >
      <Box
        ref={tableRef}
        sx={{
          height: virtualHeight,
          minWidth: 0,
          position: "relative",
          width: "100%",
        }}
      >
        <Box sx={{ left: 0, position: "absolute", right: 0, top: offsetTop }}>
          <InspectorFlatTable columnTemplate={columnTemplate}>
            {visibleRows.map((row) => (
              <JsonTreeRowView
                columnTemplate={columnTemplate}
                key={row.path}
                matcher={matcher}
                onContextMenuOpen={handleContextMenuOpen}
                onSelectPath={setSelectedPath}
                onTogglePath={togglePath}
                row={row}
                searchQuery={deferredSearchQuery}
                selectedPath={selectedPath}
              />
            ))}
          </InspectorFlatTable>
        </Box>
      </Box>

      <Box
        aria-hidden
        sx={{
          bottom: 0,
          left: (theme) => theme.spacing(1.25),
          pointerEvents: "none",
          position: "absolute",
          right: (theme) => theme.spacing(1.25),
          top: 0,
          zIndex: 2,
        }}
      >
        <JsonTreeColumnDivider
          left={`${nameColumnRatio * 100}%`}
          onPointerDown={(event) => startColumnResize("name", event)}
        />
        <JsonTreeColumnDivider
          left={`${typeDividerRatio * 100}%`}
          onPointerDown={(event) => startColumnResize("type", event)}
        />
      </Box>

      <Menu
        anchorPosition={contextMenuState?.anchorPosition ?? { left: 0, top: 0 }}
        anchorReference="anchorPosition"
        onClose={handleContextMenuClose}
        open={contextMenuState !== null}
        slotProps={buildContextMenuSlotProps(168)}
      >
        <MenuItem
          onClick={() => {
            void handleCopyKey();
          }}
          sx={menuItemSx}
        >
          <ListItemIcon sx={iconSx}>
            <KeyRoundedIcon fontSize="small" />
          </ListItemIcon>
          <ListItemText {...contextMenuItemTextProps}>{t("inspector.json.copyKey")}</ListItemText>
        </MenuItem>
        <MenuItem
          onClick={() => {
            void handleCopyValue();
          }}
          sx={menuItemSx}
        >
          <ListItemIcon sx={iconSx}>
            <DataObjectRoundedIcon fontSize="small" />
          </ListItemIcon>
          <ListItemText {...contextMenuItemTextProps}>{t("inspector.json.copyValue")}</ListItemText>
        </MenuItem>
      </Menu>

      <Snackbar
        autoHideDuration={1800}
        message={snackbarMessage}
        onClose={() => setSnackbarMessage(null)}
        open={snackbarMessage !== null}
      />
    </Box>
  );
}

function JsonTreeColumnDivider({
  left,
  onPointerDown,
}: {
  left: string;
  onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => void;
}) {
  return (
    <Box
      aria-hidden
      onPointerDown={onPointerDown}
      sx={{
        bottom: 0,
        cursor: "col-resize",
        left,
        pointerEvents: "auto",
        position: "absolute",
        top: 0,
        transform: "translateX(-50%)",
        touchAction: "none",
        userSelect: "none",
        width: "9px",
        zIndex: 2,
        "&::before": {
          bgcolor: (theme) =>
            alpha(theme.palette.divider, theme.palette.mode === "dark" ? 0.46 : 0.62),
          bottom: 0,
          content: '""',
          left: "50%",
          position: "absolute",
          top: 0,
          transform: "translateX(-50%)",
          transition: "background-color 120ms ease, opacity 120ms ease",
          width: "1px",
        },
        "&:hover::before": {
          bgcolor: "primary.main",
        },
      }}
    />
  );
}

function buildVisibleJsonRows(
  value: JsonValue,
  expandedPaths: Set<string>,
  autoExpandedPaths: Set<string>,
) {
  const rows: JsonTreeRow[] = [];
  const rootChildren = getJsonChildren(value);

  if (rootChildren.length === 0) {
    appendVisibleJsonRows(rows, value, "root", 0, expandedPaths, autoExpandedPaths, "root");
    return rows;
  }

  rootChildren.forEach(([childName, childValue]) => {
    appendVisibleJsonRows(
      rows,
      childValue,
      `root.${childName}`,
      0,
      expandedPaths,
      autoExpandedPaths,
      childName,
    );
  });

  return rows;
}

function appendVisibleJsonRows(
  rows: JsonTreeRow[],
  value: JsonValue,
  path: string,
  depth: number,
  expandedPaths: Set<string>,
  autoExpandedPaths: Set<string>,
  name?: string,
) {
  const children = getJsonChildren(value);
  const hasChildren = children.length > 0;
  const isExpanded = hasChildren && (expandedPaths.has(path) || autoExpandedPaths.has(path));

  rows.push({
    depth,
    hasChildren,
    isExpanded,
    path,
    value,
    ...(name !== undefined ? { name } : {}),
  });

  if (!isExpanded) {
    return;
  }

  children.forEach(([childName, childValue]) => {
    appendVisibleJsonRows(
      rows,
      childValue,
      `${path}.${childName}`,
      depth + 1,
      expandedPaths,
      autoExpandedPaths,
      childName,
    );
  });
}

function getJsonDisplayType(value: JsonValue, t: ReturnType<typeof useI18n>["t"]): string {
  if (Array.isArray(value)) {
    return t("inspector.json.array", { count: value.length });
  }

  if (isJsonObject(value)) {
    return t("inspector.json.object", { count: Object.keys(value).length });
  }

  if (value === null) {
    return t("inspector.json.null");
  }

  if (typeof value === "string") {
    return t("inspector.json.string");
  }

  if (typeof value === "number") {
    return t("inspector.json.number");
  }

  if (typeof value === "boolean") {
    return t("inspector.json.boolean");
  }

  return t("inspector.json.unknown");
}

function collectMatchingExpansionPaths(
  value: JsonValue,
  searchQuery: string,
  path: string,
  name: string | undefined,
  expandedPaths: Set<string>,
): boolean {
  const selfMatches =
    (name ? findNormalizedMatchIndex(name, searchQuery) !== -1 : false) ||
    (typeof value === "string"
      ? findNormalizedMatchIndex(value, searchQuery) !== -1
      : typeof value === "number" || typeof value === "boolean" || value === null
        ? findNormalizedMatchIndex(String(value), searchQuery) !== -1
        : false);

  if (Array.isArray(value)) {
    let hasMatchingDescendant = false;

    value.forEach((childValue, index) => {
      const childName = `[${index}]`;
      const childPath = `${path}.${childName}`;
      if (
        collectMatchingExpansionPaths(childValue, searchQuery, childPath, childName, expandedPaths)
      ) {
        hasMatchingDescendant = true;
      }
    });

    if (hasMatchingDescendant) {
      expandedPaths.add(path);
    }

    return selfMatches || hasMatchingDescendant;
  }

  if (isJsonObject(value)) {
    let hasMatchingDescendant = false;

    Object.entries(value).forEach(([childName, childValue]) => {
      const childPath = `${path}.${childName}`;
      if (
        collectMatchingExpansionPaths(childValue, searchQuery, childPath, childName, expandedPaths)
      ) {
        hasMatchingDescendant = true;
      }
    });

    if (hasMatchingDescendant) {
      expandedPaths.add(path);
    }

    return selfMatches || hasMatchingDescendant;
  }

  return selfMatches;
}

function collectMatcherExpansionPaths(
  value: JsonValue,
  matcher: SearchMatcher,
  path: string,
  name: string | undefined,
  expandedPaths: Set<string>,
): boolean {
  const selfMatches = rowMatchesTexts(matcher, [
    name,
    typeof value === "string" ? value : undefined,
    typeof value === "number" || typeof value === "boolean" || value === null
      ? String(value)
      : undefined,
  ]);

  if (Array.isArray(value)) {
    let hasMatchingDescendant = false;

    value.forEach((childValue, index) => {
      const childName = `[${index}]`;
      const childPath = `${path}.${childName}`;
      if (collectMatcherExpansionPaths(childValue, matcher, childPath, childName, expandedPaths)) {
        hasMatchingDescendant = true;
      }
    });

    if (hasMatchingDescendant) {
      expandedPaths.add(path);
    }

    return selfMatches || hasMatchingDescendant;
  }

  if (isJsonObject(value)) {
    let hasMatchingDescendant = false;

    Object.entries(value).forEach(([childName, childValue]) => {
      const childPath = `${path}.${childName}`;
      if (collectMatcherExpansionPaths(childValue, matcher, childPath, childName, expandedPaths)) {
        hasMatchingDescendant = true;
      }
    });

    if (hasMatchingDescendant) {
      expandedPaths.add(path);
    }

    return selfMatches || hasMatchingDescendant;
  }

  return selfMatches;
}

function getJsonTypeTone(theme: Theme) {
  return {
    color: theme.palette.mode === "dark" ? theme.palette.text.secondary : "#111111",
  };
}

function JsonTreeRowView({
  columnTemplate,
  matcher,
  onContextMenuOpen,
  onSelectPath,
  onTogglePath,
  row,
  searchQuery,
  selectedPath,
}: {
  columnTemplate: string;
  matcher?: SearchMatcher | null | undefined;
  onContextMenuOpen: (row: JsonTreeRow, event: ReactMouseEvent) => void;
  onSelectPath: (path: string) => void;
  onTogglePath: (path: string) => void;
  row: JsonTreeRow;
  searchQuery: string;
  selectedPath: string | null;
}) {
  const { t } = useI18n();
  const { depth, hasChildren, isExpanded, name, path, value } = row;
  const theme = useTheme();
  const rowValue = hasChildren ? "" : formatJsonPrimitive(value);
  const rowType = getJsonDisplayType(value, t);
  const displayName = name ?? t("inspector.json.root");
  const isSelected = selectedPath === path;
  const selectedRowBackground = theme.palette.mode === "dark" ? "#0A64C9" : "#0069D9";
  const selectedRowHoverBackground = theme.palette.mode === "dark" ? "#0B72E3" : "#0069D9";
  const hoverBackground =
    theme.palette.mode === "dark" ? alpha("#FFFFFF", 0.06) : alpha("#000000", 0.035);
  const bodyTextColor = theme.palette.mode === "dark" ? theme.palette.text.primary : "#111111";
  const selectedTextColor = "#FFFFFF";
  const valueColor = isSelected ? selectedTextColor : bodyTextColor;
  const typeTone = getJsonTypeTone(theme);
  const valueRef = useRef<HTMLSpanElement | null>(null);
  const [isValueOverflowing, setIsValueOverflowing] = useState(false);

  useEffect(() => {
    const element = valueRef.current;
    if (!element) return undefined;

    const updateOverflow = () => {
      setIsValueOverflowing(element.scrollWidth > element.clientWidth);
    };

    updateOverflow();

    if (typeof ResizeObserver !== "undefined") {
      const resizeObserver = new ResizeObserver(updateOverflow);
      resizeObserver.observe(element);
      return () => resizeObserver.disconnect();
    }

    window.addEventListener("resize", updateOverflow);
    return () => window.removeEventListener("resize", updateOverflow);
  }, [rowValue]);

  function highlight(text: string) {
    if (matcher) {
      return renderHighlightedText(text, undefined, matcher);
    }
    return renderHighlightedText(text, searchQuery);
  }

  return (
    <Box
      sx={{
        backgroundColor: isSelected ? selectedRowBackground : "transparent",
        borderRadius: isSelected ? 0.75 : 0,
        cursor: "pointer",
        display: "grid",
        gridTemplateColumns: columnTemplate,
        minHeight: JSON_TREE_ROW_HEIGHT,
        transition: "background-color 80ms ease",
        "&:hover": {
          backgroundColor: isSelected ? selectedRowHoverBackground : hoverBackground,
        },
      }}
      onClick={() => onSelectPath(path)}
      onContextMenu={(event) => onContextMenuOpen(row, event)}
    >
      <Box
        sx={{
          alignItems: "center",
          display: "flex",
          minWidth: 0,
          pl: depth * 1.9 + 1.2,
          pr: 0.75,
        }}
      >
        {hasChildren ? (
          <IconButton
            onClick={(event) => {
              event.stopPropagation();
              onTogglePath(path);
            }}
            size="small"
            sx={{
              color: isSelected
                ? selectedTextColor
                : alpha(theme.palette.text.primary, theme.palette.mode === "dark" ? 0.78 : 0.45),
              mr: 0.15,
              p: 0,
              width: 14,
              "& .MuiSvgIcon-root": {
                fontSize: 16,
              },
            }}
          >
            {isExpanded ? (
              <ExpandMoreRoundedIcon fontSize="small" />
            ) : (
              <ChevronRightRoundedIcon fontSize="small" />
            )}
          </IconButton>
        ) : (
          <Box sx={{ flex: "0 0 14px", mr: 0.15 }} />
        )}

        <Box
          sx={{
            alignItems: "center",
            color: isSelected
              ? selectedTextColor
              : hasChildren
                ? theme.palette.mode === "dark"
                  ? "#6FD6F4"
                  : "#5CC8E6"
                : theme.palette.mode === "dark"
                  ? "#AAB4C3"
                  : "#C8D0DA",
            display: "flex",
            flex: "0 0 auto",
            mr: 0.55,
          }}
        >
          {hasChildren ? (
            <FolderRoundedIcon sx={{ fontSize: 17 }} />
          ) : (
            <DescriptionOutlinedIcon sx={{ fontSize: 15.5 }} />
          )}
        </Box>

        <Typography
          sx={{
            color: isSelected ? selectedTextColor : bodyTextColor,
            fontSize: getWorkbenchFontSize(theme, JSON_TREE_FONT_SIZE),
            fontWeight: hasChildren ? 500 : 400,
            lineHeight: `${JSON_TREE_ROW_HEIGHT}px`,
            minWidth: 0,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {highlight(displayName)}
        </Typography>
      </Box>

      <Box
        sx={{
          alignItems: "center",
          display: "flex",
          minWidth: 0,
          px: 0.625,
        }}
      >
        <Typography
          sx={{
            color: isSelected ? selectedTextColor : typeTone.color,
            fontSize: getWorkbenchFontSize(theme, JSON_TREE_FONT_SIZE),
            fontWeight: 400,
            lineHeight: `${JSON_TREE_ROW_HEIGHT}px`,
            maxWidth: "100%",
            minWidth: 0,
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
          variant="body2"
        >
          {highlight(rowType)}
        </Typography>
      </Box>

      <Box
        sx={{
          alignItems: "center",
          color: valueColor,
          display: "flex",
          minWidth: 0,
          px: 0.75,
        }}
      >
        {rowValue ? (
          <Tooltip arrow placement="top-start" title={isValueOverflowing ? rowValue : ""}>
            <Typography
              ref={valueRef}
              sx={{
                color: valueColor,
                fontSize: getWorkbenchFontSize(theme, JSON_TREE_FONT_SIZE),
                fontWeight: 400,
                lineHeight: `${JSON_TREE_ROW_HEIGHT}px`,
                minWidth: 0,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
              variant="body2"
            >
              {highlight(rowValue)}
            </Typography>
          </Tooltip>
        ) : null}
      </Box>
    </Box>
  );
}
