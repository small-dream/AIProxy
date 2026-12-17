import { useEffect, useMemo, useState } from "react";
import {
  Button,
  Checkbox,
  CircularProgress,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControlLabel,
  Stack,
  Typography,
} from "@mui/material";
import type { RulesExportFile } from "@aiproxy/shared-types";
import { useQueryClient } from "@tanstack/react-query";

import {
  BREAKPOINT_RULES_QUERY_KEY,
  useBreakpointRules,
} from "@/features/breakpoints/use-breakpoint-rules";
import { WORKSPACE_SCOPED_QUERY_KEYS } from "@/lib/workspace-query-keys";
import { useThrottleProfiles } from "@/features/throttling/use-throttle-profiles";
import {
  planImportedThrottleImport,
  planRulesImport,
  regenerateImportedBreakpointRules,
  regenerateImportedRules,
  type RulesImportCounts,
} from "@/features/rules/rules-import-export.helpers";
import {
  saveDnsMapping,
  saveMapRule,
  saveRewriteRule,
  saveScriptRule,
  setBreakpointRules,
} from "@/services/commands";
import { saveThrottleProfile, saveThrottleRule } from "@/services/commands/throttling";
import { useNotificationStore } from "@/services/notification.store";
import { useI18n, type TranslationKey } from "@/i18n";

type ImportKind = keyof RulesImportCounts;

const KIND_LABELS: Array<{ key: TranslationKey; kind: ImportKind }> = [
  { key: "rulesPage.tabs.rewrite", kind: "rewrite" },
  { key: "rulesPage.tabs.mapping", kind: "map" },
  { key: "rulesPage.tabs.script", kind: "script" },
  { key: "rulesPage.tabs.breakpoint", kind: "breakpoint" },
  { key: "rulesPage.importExport.throttleRules", kind: "throttle" },
  { key: "rulesPage.importExport.throttleProfiles", kind: "throttleProfiles" },
];

export function RulesImportPreviewDialog(props: {
  file: RulesExportFile | null;
  /**
   * Workspace captured when the preview opened. The dialog stays mounted for
   * the lifetime of the Rules page in some callers, so reading the live active
   * workspace here would follow later Agent switches instead of the target
   * the user saw when picking the file.
   */
  workspaceId: string;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { file, workspaceId: importWorkspaceId, onClose } = props;
  const queryClient = useQueryClient();
  const plan = useMemo(() => (file ? planRulesImport(file) : null), [file]);
  const [selected, setSelected] = useState<Set<ImportKind>>(new Set());
  // P2-19: guard against a second click while the (sequential, awaited) import
  // is still running. Two concurrent runs each regenerate fresh rule ids, so a
  // double click really did import every rule twice.
  const [importing, setImporting] = useState(false);

  const { data: existingBreakpoints = [] } = useBreakpointRules();
  const { data: existingProfiles = [] } = useThrottleProfiles(importWorkspaceId);

  useEffect(() => {
    if (!plan) return;
    setSelected(
      new Set((Object.keys(plan.counts) as ImportKind[]).filter((kind) => plan.counts[kind] > 0)),
    );
  }, [plan]);

  const selectedTotal = useMemo(() => {
    if (!plan) return 0;
    return (Object.keys(plan.counts) as ImportKind[]).reduce(
      (sum, kind) => (selected.has(kind) ? sum + plan.counts[kind] : sum),
      0,
    );
  }, [plan, selected]);

  if (!file || !plan) {
    return null;
  }

  function toggle(kind: ImportKind) {
    setSelected((previous) => {
      const next = new Set(previous);
      if (next.has(kind)) {
        next.delete(kind);
      } else {
        next.add(kind);
      }
      return next;
    });
  }

  async function applyImport() {
    if (importing) {
      return;
    }
    if (!file || selectedTotal === 0) {
      useNotificationStore.getState().push(t("rulesPage.importExport.nothingSelected"));
      return;
    }

    setImporting(true);
    // Count per imported entry, not per awaited promise: a batch API such as
    // `setBreakpointRules` covers N rules with a single promise, and the old
    // "one rejected promise = one failure" count under-reported it (P2-19).
    let succeeded = 0;
    let failed = 0;
    const settle = async (promise: Promise<unknown>, count = 1) => {
      try {
        await promise;
        succeeded += count;
      } catch {
        failed += count;
      }
    };

    try {
      // Resolve profiles and rules together before saving anything: rule
      // references never point at a profile that is neither imported nor
      // already present in the target workspace.
      const throttlePlan = planImportedThrottleImport({
        profiles: file.rules.throttleProfiles,
        rules: file.rules.throttle,
        existingProfiles,
        importProfiles: selected.has("throttleProfiles"),
        workspaceId: importWorkspaceId,
      });
      const failedProfileIds = new Set<string>();
      if (selected.has("rewrite")) {
        for (const rule of regenerateImportedRules(file.rules.rewrite, importWorkspaceId)) {
          await settle(saveRewriteRule(rule));
        }
      }
      if (selected.has("map")) {
        for (const rule of regenerateImportedRules(file.rules.map, importWorkspaceId)) {
          await settle(saveMapRule(rule));
        }
      }
      if (selected.has("dns")) {
        for (const rule of regenerateImportedRules(file.rules.dns, importWorkspaceId)) {
          await settle(saveDnsMapping(rule));
        }
      }
      if (selected.has("script")) {
        for (const rule of regenerateImportedRules(file.rules.script, importWorkspaceId)) {
          await settle(saveScriptRule(rule));
        }
      }
      if (selected.has("throttleProfiles")) {
        for (const profile of throttlePlan.profiles) {
          try {
            await saveThrottleProfile(profile);
            succeeded += 1;
          } catch {
            failed += 1;
            failedProfileIds.add(profile.id);
          }
        }
      }
      if (selected.has("throttle")) {
        // A rule whose profile import was skipped or failed is not saved with
        // a dangling profileId; it counts as a failed rule instead.
        failed += throttlePlan.skippedRules.length;
        for (const rule of throttlePlan.rules) {
          if (failedProfileIds.has(rule.profileId)) {
            failed += 1;
            continue;
          }
          await settle(saveThrottleRule(rule));
        }
      }
      if (selected.has("breakpoint")) {
        const imported = regenerateImportedBreakpointRules(file.rules.breakpoint);
        await settle(setBreakpointRules([...existingBreakpoints, ...imported]), imported.length);
      }

      // Imports bypass the normal mutation hooks, so invalidate the workspace-
      // scoped rule/throttling/throttle-profile caches explicitly; otherwise
      // staleTime: Infinity lists keep showing the pre-import data.
      await Promise.all([
        ...WORKSPACE_SCOPED_QUERY_KEYS.map((queryKey) =>
          queryClient.invalidateQueries({ queryKey }),
        ),
        queryClient.invalidateQueries({ queryKey: BREAKPOINT_RULES_QUERY_KEY }),
      ]);

      useNotificationStore
        .getState()
        .push(
          failed > 0
            ? t("rulesPage.importExport.importedPartial", { failed, success: succeeded })
            : t("rulesPage.importExport.imported", { count: succeeded }),
        );
      onClose();
    } finally {
      setImporting(false);
    }
  }

  return (
    <Dialog fullWidth maxWidth="sm" open onClose={onClose}>
      <DialogTitle>{t("rulesPage.importExport.previewTitle")}</DialogTitle>
      <DialogContent>
        <Stack spacing={1} sx={{ pb: 1 }}>
          <Typography variant="body2" sx={{ color: "text.secondary", fontSize: 13 }}>
            {t("rulesPage.importExport.previewHint")}
          </Typography>
          <Stack spacing={0.25}>
            {KIND_LABELS.filter(({ kind }) => plan.counts[kind] > 0).map(({ key, kind }) => (
              <FormControlLabel
                key={kind}
                control={
                  <Checkbox
                    size="small"
                    checked={selected.has(kind)}
                    onChange={() => toggle(kind)}
                  />
                }
                label={t("rulesPage.importExport.countLabel", {
                  count: plan.counts[kind],
                  kind: t(key),
                })}
              />
            ))}
          </Stack>
        </Stack>
      </DialogContent>
      <DialogActions>
        <Button disabled={importing} onClick={onClose}>
          {t("common.actions.cancel")}
        </Button>
        <Button
          startIcon={importing ? <CircularProgress color="inherit" size={16} /> : undefined}
          variant="contained"
          disabled={importing || selectedTotal === 0}
          onClick={() => void applyImport()}
        >
          {t("rulesPage.importExport.importButton", { count: selectedTotal })}
        </Button>
      </DialogActions>
    </Dialog>
  );
}
