import ExpandLessRoundedIcon from "@mui/icons-material/ExpandLessRounded";
import ExpandMoreRoundedIcon from "@mui/icons-material/ExpandMoreRounded";
import {
  Alert,
  Box,
  Button,
  Divider,
  MenuItem,
  Select,
  Stack,
  Tab,
  Tabs,
  TextField,
  ToggleButton,
  ToggleButtonGroup,
  Tooltip,
  Typography,
} from "@mui/material";
import { alpha } from "@mui/material/styles";
import type { HeaderEntry } from "@aiproxy/shared-types";
import { Fragment, useEffect, useRef, useState } from "react";

import type { FormFileEntry } from "@aiproxy/shared-types";
import type { BodyType, RawLanguage } from "@/features/compose/types";
import { RAW_LANGUAGES } from "@/features/compose/compose-editor.store";
import {
  inspectorPaneActionButtonSx,
  inspectorTabsSx,
} from "@/features/sessions/components/SessionInspectorShared";
import { useI18n, type TranslationKey } from "@/i18n";
import { appFontCssVars } from "@/themes/fonts";
import { EditableKeyValueTable } from "./EditableKeyValueTable";
import { MultipartEditor } from "./MultipartEditor";

const BODY_TYPE_KEYS: Record<BodyType, TranslationKey> = {
  none: "composePage.bodyTypes.none",
  formdata: "composePage.bodyTypes.formdata",
  urlencoded: "composePage.bodyTypes.urlencoded",
  raw: "composePage.bodyTypes.raw",
};

const BODY_TYPE_DESCRIPTION_KEYS: Record<BodyType, TranslationKey> = {
  none: "composePage.bodyTypeDescriptions.none",
  formdata: "composePage.bodyTypeDescriptions.formdata",
  urlencoded: "composePage.bodyTypeDescriptions.urlencoded",
  raw: "composePage.bodyTypeDescriptions.raw",
};

type ComposeRequestSectionProps = {
  activeTab: "headers" | "body" | "query";
  body: string;
  bodyMimeType?: string | undefined;
  bodyReadOnly?: boolean;
  bodySizeBytes?: number | undefined;
  bodyType: BodyType;
  chromeless?: boolean;
  formDataEntries: HeaderEntry[];
  formFiles: FormFileEntry[];
  headers: HeaderEntry[];
  onActiveTabChange: (tab: "headers" | "body" | "query") => void;
  onBodyChange: (body: string) => void;
  onBodyTypeChange: (bodyType: BodyType) => void;
  onFormDataEntriesChange: (entries: HeaderEntry[]) => void;
  onFormFilesChange: (files: FormFileEntry[]) => void;
  onHeadersChange: (entries: HeaderEntry[]) => void;
  onRequestCollapsedChange?: (collapsed: boolean) => void;
  onRawLanguageChange: (rawLanguage: RawLanguage) => void;
  onUrlChange: (url: string) => void;
  onUrlEncodedEntriesChange: (entries: HeaderEntry[]) => void;
  rawLanguage: RawLanguage;
  requestCollapsed?: boolean;
  url: string;
  urlEncodedEntries: HeaderEntry[];
};

export function ComposeRequestSection({
  activeTab,
  body,
  bodyMimeType,
  bodyReadOnly = false,
  bodySizeBytes,
  bodyType,
  chromeless = false,
  formDataEntries,
  formFiles,
  headers,
  onActiveTabChange,
  onBodyChange,
  onBodyTypeChange,
  onFormDataEntriesChange,
  onFormFilesChange,
  onHeadersChange,
  onRequestCollapsedChange,
  onRawLanguageChange,
  onUrlChange,
  onUrlEncodedEntriesChange,
  rawLanguage,
  requestCollapsed = false,
  url,
  urlEncodedEntries,
}: ComposeRequestSectionProps) {
  const { t } = useI18n();
  const readOnlyMeta = [
    bodyMimeType,
    typeof bodySizeBytes === "number"
      ? t("comparePage.diffText.bytes", { value: bodySizeBytes })
      : undefined,
  ]
    .filter(Boolean)
    .join(" • ");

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
      <Box
        sx={(theme) => ({
          alignItems: "center",
          bgcolor: alpha(
            theme.palette.background.paper,
            theme.palette.mode === "dark" ? 0.72 : 0.9,
          ),
          display: "flex",
          minHeight: 42,
          pr: 0.75,
        })}
      >
        <Tabs
          onChange={(_, value) => onActiveTabChange(value)}
          sx={inspectorTabsSx}
          value={activeTab}
          variant="scrollable"
          scrollButtons="auto"
        >
          <Tab label={t("composePage.tabs.headers")} value="headers" />
          <Tab label={t("composePage.tabs.body")} value="body" />
          <Tab label={t("composePage.tabs.query")} value="query" />
        </Tabs>
        {onRequestCollapsedChange ? (
          <Button
            onClick={() => onRequestCollapsedChange(!requestCollapsed)}
            size="small"
            startIcon={requestCollapsed ? <ExpandMoreRoundedIcon /> : <ExpandLessRoundedIcon />}
            sx={inspectorPaneActionButtonSx}
            variant="text"
          >
            {requestCollapsed ? t("common.actions.expand") : t("common.actions.collapse")}
          </Button>
        ) : null}
      </Box>
      <Divider />
      {requestCollapsed ? null : (
        <Box sx={{ flex: 1, minHeight: 0, overflowY: "auto", pl: 2, pr: 0.5, pb: 2, pt: 1.5 }}>
          {activeTab === "headers" && (
            <EditableKeyValueTable
              items={headers}
              namePlaceholder={t("common.placeholders.headerName")}
              onChange={onHeadersChange}
              valuePlaceholder={t("common.placeholders.headerValue")}
            />
          )}

          {activeTab === "body" && (
            <Stack spacing={1.25}>
              <Stack
                direction="row"
                spacing={1}
                sx={{ alignItems: "center", flexWrap: "wrap", rowGap: 1 }}
              >
                <ToggleButtonGroup
                  disabled={bodyReadOnly}
                  exclusive
                  size="small"
                  sx={(theme) => ({
                    bgcolor: alpha(
                      theme.palette.text.primary,
                      theme.palette.mode === "dark" ? 0.05 : 0.035,
                    ),
                    borderRadius: 1,
                    gap: 0.25,
                    p: 0.25,
                    "& .MuiToggleButton-root": {
                      border: 0,
                      borderRadius: 0.75,
                      color: "text.secondary",
                      fontSize: 12,
                      fontWeight: 600,
                      letterSpacing: 0,
                      minHeight: 28,
                      px: 1.25,
                      textTransform: "none",
                      whiteSpace: "nowrap",
                      "&.Mui-selected": {
                        bgcolor: "background.paper",
                        color: "primary.main",
                        boxShadow:
                          theme.palette.mode === "dark"
                            ? "0 1px 8px rgba(0,0,0,0.24)"
                            : "0 1px 8px rgba(15,23,42,0.08)",
                      },
                    },
                  })}
                  value={bodyType}
                  onChange={(_, value: BodyType | null) => {
                    if (value) {
                      onBodyTypeChange(value);
                    }
                  }}
                >
                  {(["none", "formdata", "urlencoded", "raw"] as const).map((type) => {
                    const toggle = (
                      <ToggleButton value={type}>{t(BODY_TYPE_KEYS[type])}</ToggleButton>
                    );
                    // MUI Tooltip warns when wrapping a disabled child; a
                    // read-only binary body disables the whole group, so skip
                    // the descriptions instead of triggering that warning.
                    return bodyReadOnly ? (
                      <Fragment key={type}>{toggle}</Fragment>
                    ) : (
                      <Tooltip key={type} describeChild title={t(BODY_TYPE_DESCRIPTION_KEYS[type])}>
                        {toggle}
                      </Tooltip>
                    );
                  })}
                </ToggleButtonGroup>
                {bodyType === "raw" && (
                  <Select
                    size="small"
                    sx={{
                      height: 30,
                      fontFamily: appFontCssVars.content,
                      fontSize: 12,
                      fontWeight: 600,
                      "& .MuiSelect-select": { py: 0.5, pr: 3 },
                    }}
                    value={rawLanguage}
                    onChange={(event) => onRawLanguageChange(event.target.value as RawLanguage)}
                  >
                    {RAW_LANGUAGES.map((lang) => (
                      <MenuItem
                        key={lang.value}
                        sx={{ fontFamily: appFontCssVars.content, fontSize: 11 }}
                        value={lang.value}
                      >
                        {t(lang.labelKey)}
                      </MenuItem>
                    ))}
                  </Select>
                )}
              </Stack>

              <Divider />

              {bodyType === "none" && (
                <Typography
                  sx={{
                    color: "text.secondary",
                    fontSize: 13,
                    px: 1,
                    py: 2,
                  }}
                >
                  {t("composePage.noBody")}
                </Typography>
              )}

              {bodyType === "formdata" && (
                <MultipartEditor
                  entries={formDataEntries}
                  files={formFiles}
                  onEntriesChange={onFormDataEntriesChange}
                  onFilesChange={onFormFilesChange}
                />
              )}

              {bodyType === "urlencoded" && (
                <EditableKeyValueTable
                  items={urlEncodedEntries}
                  namePlaceholder={t("common.placeholders.paramName")}
                  onChange={onUrlEncodedEntriesChange}
                  valuePlaceholder={t("common.placeholders.paramValue")}
                />
              )}

              {bodyType === "raw" &&
                (bodyReadOnly ? (
                  // P1-7: base64-only/non-text bodies cannot be edited as text.
                  // Reuse existing bilingual keys until dedicated compose keys
                  // land; never decode raw bytes through a lossy string.
                  <Alert severity="info" variant="outlined">
                    <Stack spacing={0.5}>
                      <Typography sx={{ fontSize: 13, fontWeight: 600 }}>
                        {t("comparePage.diffText.binary")}
                      </Typography>
                      <Typography sx={{ fontSize: 12 }}>
                        {t("comparePage.diffText.notText")}
                      </Typography>
                      {readOnlyMeta ? (
                        <Typography sx={{ color: "text.secondary", fontSize: 12 }}>
                          {readOnlyMeta}
                        </Typography>
                      ) : null}
                    </Stack>
                  </Alert>
                ) : (
                  <TextField
                    fullWidth
                    minRows={8}
                    multiline
                    placeholder={t("composePage.bodyPlaceholder")}
                    size="small"
                    sx={{
                      fontFamily: appFontCssVars.content,
                      "& .MuiOutlinedInput-root": {
                        alignItems: "flex-start",
                      },
                      "& .MuiInputBase-input": {
                        fontFamily: appFontCssVars.content,
                        fontSize: 13,
                        lineHeight: 1.5,
                      },
                    }}
                    value={body}
                    onChange={(event) => onBodyChange(event.target.value)}
                  />
                ))}
            </Stack>
          )}

          {activeTab === "query" && (
            <QueryParamsEditor
              namePlaceholder={t("common.placeholders.paramName")}
              url={url}
              onUrlChange={onUrlChange}
              valuePlaceholder={t("common.placeholders.paramValue")}
            />
          )}
        </Box>
      )}
    </Box>
  );
}

// Parse only the query string of a URL into name/value entries. Returns null
// when the URL is not yet parseable (so the caller can keep the previous state
// instead of clearing the editor mid-typing).
function parseQueryParams(url: string): HeaderEntry[] | null {
  try {
    const parsed = new URL(url);
    return Array.from(parsed.searchParams.entries()).map(([name, value]) => ({ name, value }));
  } catch {
    return null;
  }
}

function decodeQueryComponent(value: string): string {
  const normalized = value.replace(/\+/g, " ");
  try {
    return decodeURIComponent(normalized);
  } catch {
    return normalized;
  }
}

/**
 * Rebuild a URL with the query taken from `params`.
 *
 * P2-14: untouched name/value pairs are kept **byte-for-byte** from the original
 * query and the base URL is spliced textually (no `new URL().toString()`), so
 * editing one parameter no longer re-encodes the rest (`%20` → `+`) or inserts a
 * `/` into an empty path — both break APIs that sign the raw query string.
 * Only new or changed pairs are encoded. Returns null when the URL is not
 * parseable.
 */
function buildUrlWithParams(url: string, params: HeaderEntry[]): string | null {
  try {
    new URL(url);
  } catch {
    return null;
  }

  const hashIndex = url.indexOf("#");
  const hash = hashIndex >= 0 ? url.slice(hashIndex) : "";
  const withoutHash = hashIndex >= 0 ? url.slice(0, hashIndex) : url;
  const queryIndex = withoutHash.indexOf("?");
  const base = queryIndex >= 0 ? withoutHash.slice(0, queryIndex) : withoutHash;
  const originalPairs =
    queryIndex >= 0
      ? withoutHash
          .slice(queryIndex + 1)
          .split("&")
          .filter((pair) => pair.length > 0)
      : [];

  const unusedPairs = [...originalPairs];
  const pairs: string[] = [];
  for (const entry of params) {
    if (!entry.name.trim()) continue;

    const originalIndex = unusedPairs.findIndex((pair) => {
      const equalIndex = pair.indexOf("=");
      const rawName = equalIndex < 0 ? pair : pair.slice(0, equalIndex);
      const rawValue = equalIndex < 0 ? "" : pair.slice(equalIndex + 1);
      return (
        decodeQueryComponent(rawName) === entry.name &&
        decodeQueryComponent(rawValue) === entry.value
      );
    });

    if (originalIndex >= 0) {
      pairs.push(unusedPairs.splice(originalIndex, 1)[0] ?? "");
      continue;
    }

    pairs.push(`${encodeURIComponent(entry.name)}=${encodeURIComponent(entry.value)}`);
  }

  return `${base}${pairs.length > 0 ? `?${pairs.join("&")}` : ""}${hash}`;
}

export function QueryParamsEditor({
  namePlaceholder,
  onUrlChange,
  url,
  valuePlaceholder,
}: {
  namePlaceholder: string;
  onUrlChange: (url: string) => void;
  url: string;
  valuePlaceholder: string;
}) {
  // H12: previously this editor re-derived `params` from `new URL(url)` on EVERY
  // render and pushed every keystroke back into the URL store. The URL round
  // trip (encoding is non-idempotent: spaces, `+`, special chars) made the
  // downstream table's `sameEntries` sync effect see a foreign value on each
  // key, regenerate row ids, and remount the focused input — so typing a param
  // value was effectively impossible.
  //
  // Now the editor owns a LOCAL params draft that is the single source for the
  // rendered rows. It only re-parses the URL when the change did NOT originate
  // here (e.g. the user edits the URL bar, or a saved request is loaded). Local
  // edits update the draft and write back to the URL, but the draft is NOT
  // re-parsed from the URL we just emitted.
  const [params, setParams] = useState<HeaderEntry[]>(() => parseQueryParams(url) ?? []);
  // Track the last URL we produced ourselves so we can distinguish our own
  // writes from external URL changes and avoid the round trip.
  const lastEmittedUrlRef = useRef<string>(url);

  // Re-sync the draft from the URL only on EXTERNAL changes. After we emit a
  // new URL via onChange we record it here, so the next render's `url` matches
  // and we skip the re-parse (preserving row identity / focus).
  useEffect(() => {
    if (url === lastEmittedUrlRef.current) return;
    const parsed = parseQueryParams(url);
    if (parsed) {
      setParams(parsed);
    }
    lastEmittedUrlRef.current = url;
  }, [url]);

  function handleParamsChange(newParams: HeaderEntry[]) {
    setParams(newParams);
    const nextUrl = buildUrlWithParams(url, newParams);
    if (nextUrl !== null) {
      lastEmittedUrlRef.current = nextUrl;
      onUrlChange(nextUrl);
    }
  }

  // The downstream `EditableKeyValueTable` already mirrors its `items` into
  // stable-keyed rows. The loss-of-focus bug came from us feeding it a freshly
  // URL-derived array on every keystroke; now `params` keeps a stable identity
  // across our own edits, so the table's sync effect sees no foreign value and
  // the focused input survives.
  return (
    <EditableKeyValueTable
      items={params}
      namePlaceholder={namePlaceholder}
      onChange={handleParamsChange}
      valuePlaceholder={valuePlaceholder}
    />
  );
}
