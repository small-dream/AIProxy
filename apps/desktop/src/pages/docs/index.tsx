import MenuBookRoundedIcon from "@mui/icons-material/MenuBookRounded";
import {
  Box,
  FormControl,
  InputLabel,
  List,
  ListItemButton,
  ListItemText,
  ListSubheader,
  MenuItem,
  Paper,
  Select,
  Stack,
  Typography,
} from "@mui/material";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Fragment, useEffect, useMemo, useRef } from "react";
import { useSearchParams } from "react-router-dom";

import { MarkdownRenderer } from "@/components/shared/MarkdownRenderer";
import { getDocContent } from "@/features/docs/docs-content";
import { docsEntries, docsGroupTitleKey } from "@/features/docs/docs-manifest";
import {
  groupDocsEntries,
  resolveDocLink,
  resolveInitialSlug,
} from "@/features/docs/docs-navigation";
import { useI18n } from "@/i18n";

export function DocsPage() {
  const { t, locale } = useI18n();
  const [searchParams, setSearchParams] = useSearchParams();
  const viewportRef = useRef<HTMLDivElement | null>(null);

  const rawSlug = searchParams.get("doc");
  const anchor = searchParams.get("anchor");
  const activeSlug = useMemo(() => resolveInitialSlug(rawSlug), [rawSlug]);
  const grouped = useMemo(() => groupDocsEntries(), []);
  const content = getDocContent(activeSlug, locale);

  // Normalize the URL when the ?doc= param is missing or points to an unknown
  // guide. Preserve a ?anchor= deep link (used by e.g. the setup wizard's
  // "open troubleshooting guide" action) through the rewrite.
  useEffect(() => {
    if (rawSlug !== activeSlug) {
      setSearchParams(anchor ? { doc: activeSlug, anchor } : { doc: activeSlug }, {
        replace: true,
      });
    }
  }, [rawSlug, activeSlug, anchor, setSearchParams]);

  // Reset the article scroll position when switching documents or language —
  // unless a deep-linked anchor will scroll to its own section right after.
  useEffect(() => {
    if (anchor) {
      return;
    }
    viewportRef.current?.scrollTo({ top: 0 });
  }, [activeSlug, locale, anchor]);

  // Scroll a deep-linked anchor (`?anchor=<id>`) into view once the article
  // has rendered. The markdown renders synchronously but the element must be
  // in the DOM, so retry a few animation frames before giving up (same idea
  // as MarkdownRenderer's in-article anchor handling).
  useEffect(() => {
    if (!anchor) {
      return undefined;
    }
    let attempts = 0;
    let frame = 0;
    const tryScroll = () => {
      const target = document.getElementById(anchor);
      if (target) {
        target.scrollIntoView({ behavior: "smooth", block: "start" });
        return;
      }
      attempts += 1;
      if (attempts < 10) {
        frame = window.requestAnimationFrame(tryScroll);
      }
    };
    frame = window.requestAnimationFrame(tryScroll);
    return () => window.cancelAnimationFrame(frame);
  }, [anchor, activeSlug, locale]);

  function handleSelect(slug: string) {
    setSearchParams({ doc: slug });
  }

  function handleInternalLink(slug: string, linkAnchor?: string) {
    // Only navigate to slugs that actually exist as guides. A cross-guide
    // `#heading` anchor is carried in the URL so the target section scrolls into
    // view once the article renders (P3 — the fragment used to be dropped).
    if (docsEntries.some((entry) => entry.slug === slug)) {
      setSearchParams(linkAnchor ? { anchor: linkAnchor, doc: slug } : { doc: slug });
    }
  }

  function handleExternalLink(href: string) {
    void openUrl(href);
  }

  return (
    <Stack
      spacing={2}
      sx={{ height: "100%", minHeight: 0, maxWidth: 1180, mx: "auto", width: "100%" }}
    >
      <Stack
        direction="row"
        spacing={1}
        sx={{
          alignItems: "center",
          flexShrink: 0,
        }}
      >
        <MenuBookRoundedIcon sx={{ color: "primary.main", fontSize: 24 }} />
        <Stack spacing={0.25}>
          <Typography variant="h4">{t("docsPage.title")}</Typography>
          <Typography
            variant="body2"
            sx={{
              color: "text.secondary",
            }}
          >
            {t("docsPage.subtitle")}
          </Typography>
        </Stack>
      </Stack>
      {/* Narrow-screen guide selector (replaces the sidebar below the md breakpoint) */}
      <FormControl size="small" sx={{ display: { xs: "flex", md: "none" }, flexShrink: 0 }}>
        <InputLabel>{t("docsPage.tocSelectLabel")}</InputLabel>
        <Select
          label={t("docsPage.tocSelectLabel")}
          value={activeSlug}
          onChange={(event) => handleSelect(event.target.value)}
        >
          {grouped.flatMap((group) => [
            <ListSubheader key={`group-${group.group}`}>
              {t(docsGroupTitleKey[group.group])}
            </ListSubheader>,
            ...group.entries.map((entry) => (
              <MenuItem key={entry.slug} value={entry.slug}>
                {t(entry.titleKey)}
              </MenuItem>
            )),
          ])}
        </Select>
      </FormControl>
      <Box
        sx={{
          display: "grid",
          gap: 2,
          gridTemplateColumns: { xs: "1fr", md: "260px minmax(0, 1fr)" },
          flex: 1,
          minHeight: 0,
          alignItems: "stretch",
        }}
      >
        {/* Sidebar table of contents (md+) */}
        <Paper
          variant="outlined"
          sx={{
            display: { xs: "none", md: "flex" },
            flexDirection: "column",
            minHeight: 0,
            borderRadius: 1,
            overflow: "hidden",
          }}
        >
          <Typography
            variant="subtitle2"
            sx={{ borderBottom: 1, borderColor: "divider", px: 2, py: 1.5, flexShrink: 0 }}
          >
            {t("docsPage.tocTitle")}
          </Typography>
          <List dense disablePadding sx={{ minHeight: 0, overflowY: "auto" }}>
            {grouped.map((group) => (
              <Fragment key={group.group}>
                <ListSubheader
                  sx={{
                    typography: "caption",
                    fontWeight: 600,
                    pt: 1.5,
                    pb: 0.75,
                    bgcolor: "background.paper",
                  }}
                >
                  {t(docsGroupTitleKey[group.group])}
                </ListSubheader>
                {group.entries.map((entry) => (
                  <ListItemButton
                    key={entry.slug}
                    sx={{ mx: 1, px: 1, py: 0.375, borderRadius: 0.75 }}
                    selected={entry.slug === activeSlug}
                    onClick={() => handleSelect(entry.slug)}
                  >
                    <ListItemText
                      primary={t(entry.titleKey)}
                      slotProps={{ primary: { variant: "body2" } }}
                    />
                  </ListItemButton>
                ))}
              </Fragment>
            ))}
          </List>
        </Paper>

        {/* Article viewport */}
        <Paper
          ref={viewportRef}
          variant="outlined"
          sx={{ borderRadius: 1, overflowY: "auto", minHeight: 0 }}
        >
          <Box sx={{ p: { xs: 2, md: 3.5 }, maxWidth: 820, mx: "auto", overflowWrap: "anywhere" }}>
            {content ? (
              <MarkdownRenderer
                key={`${activeSlug}:${locale}`}
                allowHtml
                density="comfortable"
                resolveInternalLink={resolveDocLink}
                onInternalLink={handleInternalLink}
                onExternalLink={handleExternalLink}
              >
                {content}
              </MarkdownRenderer>
            ) : null}
          </Box>
        </Paper>
      </Box>
    </Stack>
  );
}
