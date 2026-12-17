import AddRoundedIcon from "@mui/icons-material/AddRounded";
import ContentCopyRoundedIcon from "@mui/icons-material/ContentCopyRounded";
import DeleteRoundedIcon from "@mui/icons-material/DeleteRounded";
import FolderOpenRoundedIcon from "@mui/icons-material/FolderOpenRounded";
import MoreVertRoundedIcon from "@mui/icons-material/MoreVert";
import SaveRoundedIcon from "@mui/icons-material/SaveRounded";
import {
  Alert,
  Box,
  Button,
  IconButton,
  InputAdornment,
  Menu,
  MenuItem,
  Stack,
  TextField,
  Tooltip,
  Typography,
} from "@mui/material";
import { open } from "@tauri-apps/plugin-dialog";
import { coerceAppError, type MapRule, type SessionSummary } from "@aiproxy/shared-types";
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
import { useLocation, useNavigate } from "react-router-dom";

import { ConfirmDialog } from "@/components/shared/ConfirmDialog";
import { isMacPlatform } from "@/components/layout/hooks/helpers";
import { deleteRule } from "@/services/commands";
import { useUnsavedChangesGuard } from "@/hooks/use-unsaved-changes-guard";
import { useNotificationStore } from "@/services/notification.store";
import { useActiveWorkspaceId } from "@/hooks/use-active-workspace";
import { MatchTypeSelect } from "@/features/rules/components/MatchTypeSelect";
import {
  createEmptyMapRule,
  getMapValidationErrors,
  hasRuleFieldErrors,
  isMapRuleEqual,
  type RulesPanelHandle,
  ruleFieldProps,
} from "@/features/rules/rules.helpers";
import {
  AdvancedPriorityField,
  EditorActionBar,
  FieldGroup,
  formatRuleFieldLabel,
  InlineSwitch,
  isEditableTarget,
  ManagedRuleList,
  ManagedRulesWorkbench,
  RuleBatchBar,
  RuleEditorIdentity,
  RuleSection,
  UnsavedChangesIndicator,
  reorderShortcutLabel,
  useClearMutationErrorOnRuleChange,
} from "@/features/rules/components/RulesSharedUi";
import { AgentRuleReadOnlyNotice, AgentRulesNotice } from "@/features/rules/components/AgentRuleUi";
import {
  applyOrderedIdsWithinList,
  computeReorderedPriorities,
  moveRuleInOrder,
  nextAppendedPriority,
  resolveNewRulePriority,
} from "@/features/rules/rules-priority.helpers";
import {
  MAP_RULES_QUERY_KEY,
  useBulkUpdateRules,
  useDeleteManagedRule,
  useMapRules,
  useSaveMapRule,
} from "@/features/rules/use-rule-center";
import { useI18n } from "@/i18n";

type MapLocalSeed = Pick<SessionSummary, "host" | "method" | "path" | "url">;
type RulesLocationState = { mapLocalSeed?: MapLocalSeed } | null;

function createSeededMapRule(
  seed: MapLocalSeed,
  mode: MapRule["mode"],
  workspaceId: string,
): MapRule {
  const rule = createEmptyMapRule(mode, workspaceId);
  const pattern =
    seed.host && seed.path ? `${seed.host}${seed.path === "/" ? "" : seed.path}` : seed.url;

  return {
    ...rule,
    name: `Map Local ${seed.host || "request"}`,
    sourcePattern: pattern || seed.url,
  };
}

export const MapRulesPanel = forwardRef<RulesPanelHandle, { mode: MapRule["mode"] }>(
  function MapRulesPanel({ mode }, ref) {
    const { t } = useI18n();
    // Platform-aware glyph for the Save tooltip (⌘S on macOS, Ctrl+S elsewhere).
    const saveShortcutLabel = isMacPlatform() ? "⌘S" : "Ctrl+S";
    const queryClient = useQueryClient();
    const location = useLocation();
    const navigate = useNavigate();
    const workspaceId = useActiveWorkspaceId();
    const { data: rules = [], isError: isRulesError } = useMapRules(mode, workspaceId);
    const saveMutation = useSaveMapRule(workspaceId);
    const deleteMutation = useDeleteManagedRule(workspaceId);
    const bulkMutation = useBulkUpdateRules(workspaceId);
    const [searchValue, setSearchValue] = useState("");
    const [selectedRuleId, setSelectedRuleId] = useState<string>();
    const [selectedRuleIds, setSelectedRuleIds] = useState<Set<string>>(new Set());
    const [deleteConfirmOpen, setDeleteConfirmOpen] = useState(false);
    const [batchDeleteConfirmOpen, setBatchDeleteConfirmOpen] = useState(false);
    const [actionsMenuAnchor, setActionsMenuAnchor] = useState<HTMLElement | null>(null);
    const [advancedOpen, setAdvancedOpen] = useState(false);
    const [draft, setDraft] = useState<MapRule>(() => createEmptyMapRule(mode, workspaceId));
    const [validationAttempted, setValidationAttempted] = useState(false);
    // Priority handed to the current draft while it is still unsaved, so the
    // save path can re-derive "append at the end" against the list as it looks
    // THEN (see resolveNewRulePriority).
    const autoPriorityRef = useRef<number | null>(null);
    // M22: track the last id we synced a draft FROM, so a TanStack Query refetch
    // (new rules[]/filteredRules[] array identity) does NOT re-run the draft-
    // sync and clobber an in-flight edit. Mirrors `use-throttle-editor.ts`.
    const lastSyncedRuleIdRef = useRef<string | undefined>(undefined);
    const previousWorkspaceIdRef = useRef(workspaceId);

    // P0-6: reset selection/draft when the active workspace changes so a rule
    // draft from the previous workspace cannot be saved into the new one.
    useEffect(() => {
      if (previousWorkspaceIdRef.current === workspaceId) return;
      previousWorkspaceIdRef.current = workspaceId;
      autoPriorityRef.current = null;
      lastSyncedRuleIdRef.current = undefined;
      setSelectedRuleId(undefined);
      setSelectedRuleIds(new Set());
      setDraft(createEmptyMapRule(mode, workspaceId));
      setValidationAttempted(false);
    }, [mode, workspaceId]);

    const filteredRules = useMemo(() => {
      const q = searchValue.trim().toLowerCase();
      return [...rules]
        .sort((a, b) => b.priority - a.priority)
        .filter((r) => {
          if (!q) return true;
          return `${r.name} ${r.sourcePattern} ${r.targetValue}`.toLowerCase().includes(q);
        });
    }, [rules, searchValue]);
    const temporaryAgentRuleCount = rules.filter(
      (rule) => rule.source === "agent" && rule.automationLifecycle !== "persistent",
    ).length;
    const persistentAgentRuleCount = rules.filter(
      (rule) => rule.source === "agent" && rule.automationLifecycle === "persistent",
    ).length;
    const isAgentRule = draft.source === "agent";

    useEffect(() => {
      if (draft.mode !== mode) {
        lastSyncedRuleIdRef.current = undefined;
        setDraft(createEmptyMapRule(mode, workspaceId));
        setSelectedRuleId(undefined);
        setValidationAttempted(false);
      }
    }, [draft.mode, mode, workspaceId]);

    useEffect(() => {
      // M22: only sync the draft when the selection actually changes — NOT on
      // every rules[] refetch. Protects in-flight edits from being clobbered.
      const selectionValid =
        selectedRuleId &&
        (rules.some((r) => r.id === selectedRuleId) || draft.id === selectedRuleId);
      if (selectionValid) {
        lastSyncedRuleIdRef.current = selectedRuleId;
        return;
      }
      const next = filteredRules[0];
      if (next) {
        if (lastSyncedRuleIdRef.current === next.id) return;
        lastSyncedRuleIdRef.current = next.id;
        setSelectedRuleId(next.id);
        setDraft(next);
        setValidationAttempted(false);
        return;
      }
      if (lastSyncedRuleIdRef.current === undefined) return;
      lastSyncedRuleIdRef.current = undefined;
      setSelectedRuleId(undefined);
      setValidationAttempted(false);
    }, [draft.id, filteredRules, rules, selectedRuleId]);

    // P0-2 phase 2: the draft is "dirty" when it differs from its baseline — the
    // saved rule for an existing selection, or an empty rule for a new/seeded
    // draft. Mirrors the rewrite editor.
    const selectedSavedRule = useMemo(
      () => rules.find((rule) => rule.id === selectedRuleId),
      [rules, selectedRuleId],
    );
    const isDirty = useMemo(() => {
      if (isAgentRule) return false;
      const baseline = selectedSavedRule ?? createEmptyMapRule(mode, workspaceId);
      return !isMapRuleEqual(draft, baseline);
    }, [draft, isAgentRule, mode, selectedSavedRule, workspaceId]);

    // Guards route navigation away AND in-component transitions that would
    // replace the in-flight draft; both share one confirmation dialog.
    const guard = useUnsavedChangesGuard(isDirty);

    useImperativeHandle(ref, () => ({ isDirty, confirmLeave: guard.confirmLeave }), [
      guard.confirmLeave,
      isDirty,
    ]);

    useClearMutationErrorOnRuleChange(saveMutation, selectedRuleId);

    // M-rules: when the user triggers "Map Local" from a captured request, the
    // sessions page navigates here with a mapLocalSeed; pre-fill the draft with
    // the request's host+path so the user only picks the local file. Only local
    // mode consumes the seed (remote/DNS mode ignores it).
    // Consuming the seed replaces the in-flight draft, so a dirty editor vetoes
    // through the same guard as every other draft-discarding transition. The
    // page-level handler only guards when it actually switches tabs; when the
    // mapping tab is already active this effect IS the discard point.
    // Keyed by the history entry so a vetoed seed is not re-prompted on every
    // later re-render; a veto leaves the seed in history state, unconsumed.
    const lastHandledSeedKeyRef = useRef<string | null>(null);
    const seedHandlingRef = useRef(false);
    // Destructured so the effect can depend on the stable callback directly
    // (useCallback with no deps) instead of the per-render `guard` object.
    const confirmLeave = guard.confirmLeave;
    useEffect(() => {
      const state = location.state as RulesLocationState;
      if (!state?.mapLocalSeed || mode !== "local") return;
      if (lastHandledSeedKeyRef.current === location.key) return;
      if (seedHandlingRef.current) return;
      seedHandlingRef.current = true;

      const seed = state.mapLocalSeed;
      void (async () => {
        if (!(await confirmLeave())) {
          seedHandlingRef.current = false;
          return;
        }
        const seededRule = createSeededMapRule(seed, mode, workspaceId);
        // Seeded drafts keep their own priority: only create / duplicate /
        // template drafts are auto-appended by the save path.
        autoPriorityRef.current = null;
        lastSyncedRuleIdRef.current = seededRule.id;
        setSelectedRuleId(seededRule.id);
        setDraft(seededRule);
        setValidationAttempted(false);
        lastHandledSeedKeyRef.current = location.key;
        seedHandlingRef.current = false;
        navigate(location.pathname, { replace: true, state: null });
      })();
    }, [
      location.pathname,
      location.state,
      location.key,
      mode,
      navigate,
      confirmLeave,
      workspaceId,
    ]);

    async function selectRule(rule: MapRule) {
      if (!(await guard.confirmLeave())) return;
      lastSyncedRuleIdRef.current = rule.id;
      setSelectedRuleId(rule.id);
      setDraft(rule);
      setValidationAttempted(false);
    }

    async function handleCreateRule() {
      if (!(await guard.confirmLeave())) return;
      const d = createEmptyMapRule(mode, workspaceId);
      // New rules append at the END of the list; that priority is resolved at
      // save time so the untouched draft still matches its empty-rule baseline.
      autoPriorityRef.current = d.priority;
      lastSyncedRuleIdRef.current = d.id;
      setSelectedRuleId(d.id);
      setDraft(d);
      setValidationAttempted(false);
    }

    async function handleDuplicateRule() {
      if (!(await guard.confirmLeave())) return;
      const priority = nextAppendedPriority(rules.map((rule) => rule.priority));
      const copy: MapRule = {
        ...draft,
        workspaceId,
        id: crypto.randomUUID(),
        name: `${draft.name.trim() || t("rulesPage.untitledRule")}${t("rulesPage.copySuffix")}`,
        priority,
      };
      delete copy.source;
      delete copy.expiresAt;
      autoPriorityRef.current = priority;
      lastSyncedRuleIdRef.current = copy.id;
      setSelectedRuleId(copy.id);
      setDraft(copy);
      setValidationAttempted(false);
    }

    function handleSave() {
      if (isRulesError || isAgentRule) return;
      setValidationAttempted(true);
      if (hasRuleFieldErrors(errors)) return;
      const priority = resolveNewRulePriority(draft, rules, autoPriorityRef.current);
      saveMutation.mutate(
        { ...draft, priority },
        {
          onSuccess: (saved) => {
            autoPriorityRef.current = null;
            lastSyncedRuleIdRef.current = saved.id;
            setSelectedRuleId(saved.id);
            setDraft(saved);
            setValidationAttempted(false);
            useNotificationStore.getState().push(t("rulesPage.savedSuccess"), "success");
          },
        },
      );
    }

    function handleDelete() {
      if (isRulesError) return;
      const selectedRule = rules.find((rule) => rule.id === selectedRuleId);
      if (selectedRule?.changeId) return;
      if (!selectedRuleId || !rules.some((r) => r.id === selectedRuleId)) {
        lastSyncedRuleIdRef.current = undefined;
        setDraft(createEmptyMapRule(mode, workspaceId));
        setSelectedRuleId(undefined);
        setValidationAttempted(false);
        return;
      }
      // Destructive: confirm before the persisted rule is removed.
      setDeleteConfirmOpen(true);
    }

    function confirmDelete() {
      if (!selectedRuleId) return;
      deleteMutation.mutate(
        { ruleId: selectedRuleId, ruleType: "map" },
        {
          onSuccess: () => {
            lastSyncedRuleIdRef.current = undefined;
            setSelectedRuleId(undefined);
            setDraft(createEmptyMapRule(mode, workspaceId));
            setValidationAttempted(false);
            setDeleteConfirmOpen(false);
          },
        },
      );
    }

    const errors = getMapValidationErrors(draft, t);
    const saveError = saveMutation.error ? coerceAppError(saveMutation.error).message : undefined;
    const isLocal = mode === "local";

    const handlePickFile = useCallback(async () => {
      const selected = await open({
        directory: false,
        multiple: false,
        title: t("rulesPage.mapLocal.pickFile"),
      });
      if (selected) {
        setDraft((d) => ({ ...d, targetValue: selected }));
      }
    }, [t]);

    const handlePickFolder = useCallback(async () => {
      const selected = await open({
        directory: true,
        multiple: false,
        title: t("rulesPage.mapLocal.pickFolder"),
      });
      if (selected) {
        setDraft((d) => ({ ...d, targetValue: selected }));
      }
    }, [t]);

    function toggleSelect(id: string) {
      setSelectedRuleIds((previous) => {
        const next = new Set(previous);
        if (next.has(id)) {
          next.delete(id);
        } else {
          next.add(id);
        }
        return next;
      });
    }

    function clearSelection() {
      setSelectedRuleIds(new Set());
    }

    function handleBatchEnabled(enabled: boolean) {
      const updates = [...selectedRuleIds].map((id) => ({ id, enabled }));
      if (updates.length === 0) return;
      bulkMutation.mutate(
        { ruleType: "map", updates },
        {
          onSettled: () => clearSelection(),
        },
      );
    }

    // Batch delete is as destructive as single delete, so it goes through the
    // same confirmation step (previously it deleted immediately).
    function handleBatchDelete() {
      if (selectedRuleIds.size === 0) return;
      setBatchDeleteConfirmOpen(true);
    }

    function confirmBatchDelete() {
      const ids = [...selectedRuleIds];
      if (ids.length === 0) {
        setBatchDeleteConfirmOpen(false);
        return;
      }
      void Promise.allSettled(
        ids.map((ruleId) => deleteRule({ ruleId, ruleType: "map", workspaceId })),
      ).then((results) => {
        const failed = results.filter((result) => result.status === "rejected").length;
        useNotificationStore.getState().push(
          failed > 0
            ? t("rulesPage.batch.resultPartial", {
                applied: ids.length - failed,
                total: ids.length,
              })
            : t("rulesPage.batch.resultSuccess", { count: ids.length }),
        );
        clearSelection();
        setBatchDeleteConfirmOpen(false);
        // `deleteRule` is a raw command (no mutation hook invalidation), and
        // list queries use staleTime: Infinity. Refresh this workspace's cache
        // so deleted rules cannot linger and be re-saved with the same id.
        void queryClient.invalidateQueries({
          queryKey: [...MAP_RULES_QUERY_KEY, workspaceId],
        });
      });
    }

    function handleReorder(orderedIds: string[]) {
      // The list is reorderable while a search filter hides rules, so map the
      // visible order back onto the full list before renumbering: hidden rules
      // keep their slots and the priorities stay a complete, collision-free set.
      const fullOrder = applyOrderedIdsWithinList(rules, orderedIds).map((rule) => rule.id);
      const currentPriorities = new Map(rules.map((rule) => [rule.id, rule.priority]));
      const updates = computeReorderedPriorities(fullOrder, currentPriorities).filter(
        (update) => rules.find((rule) => rule.id === update.id)?.source !== "agent",
      );
      if (updates.length === 0) return;

      const previous = rules;
      const reordered = fullOrder
        .map((id) => rules.find((rule) => rule.id === id))
        .filter((rule): rule is MapRule => rule !== undefined);
      const queryKey = [...MAP_RULES_QUERY_KEY, workspaceId, mode ?? "all"];
      queryClient.setQueryData(queryKey, reordered);
      bulkMutation.mutate(
        { ruleType: "map", updates },
        {
          onError: () => {
            queryClient.setQueryData(queryKey, previous);
            queryClient.invalidateQueries({ queryKey: [...MAP_RULES_QUERY_KEY, workspaceId] });
          },
        },
      );
    }

    // Page-scoped keyboard shortcuts (panel unmounts detach them): Cmd/Ctrl+S
    // saves (safe even inside text fields), Alt+ArrowUp/ArrowDown reorders the
    // selected rule. Everything except Cmd/Ctrl+S is ignored while focus is in
    // an editable control.
    const shortcutStateRef = useRef({ isDirty, selectedRuleId, filteredRules });
    useEffect(() => {
      shortcutStateRef.current = { isDirty, selectedRuleId, filteredRules };
    }, [isDirty, selectedRuleId, filteredRules]);
    const handleSaveRef = useRef(handleSave);
    useEffect(() => {
      handleSaveRef.current = handleSave;
    });
    const reorderRef = useRef(handleReorder);
    useEffect(() => {
      reorderRef.current = handleReorder;
    });
    useEffect(() => {
      function handleKeyDown(event: KeyboardEvent) {
        const isMod = event.metaKey || event.ctrlKey;
        if (isMod && event.key.toLowerCase() === "s") {
          event.preventDefault();
          if (shortcutStateRef.current.isDirty) handleSaveRef.current();
          return;
        }
        // List-row Alt+Arrow reorder marks the event handled; don't double-move.
        if (event.defaultPrevented) return;
        if (isEditableTarget(event.target)) return;
        if (event.altKey && (event.key === "ArrowUp" || event.key === "ArrowDown")) {
          const { selectedRuleId: selected, filteredRules: list } = shortcutStateRef.current;
          if (!selected) return;
          if (list.find((rule) => rule.id === selected)?.source === "agent") return;
          const next = moveRuleInOrder(
            list.map((rule) => rule.id),
            selected,
            event.key === "ArrowUp" ? -1 : 1,
          );
          if (!next) return;
          event.preventDefault();
          reorderRef.current(next);
        }
      }
      window.addEventListener("keydown", handleKeyDown);
      return () => window.removeEventListener("keydown", handleKeyDown);
    }, []);

    return (
      <>
        {isRulesError && (
          <Alert severity="error" sx={{ mb: 1 }}>
            {t("common.errors.generic")}
          </Alert>
        )}
        <ManagedRulesWorkbench
          batchBar={
            selectedRuleIds.size > 0 ? (
              <RuleBatchBar
                count={selectedRuleIds.size}
                deletePending={false}
                onDelete={handleBatchDelete}
                onDisable={() => handleBatchEnabled(false)}
                onDone={clearSelection}
                onEnable={() => handleBatchEnabled(true)}
              />
            ) : undefined
          }
          searchPlaceholder={
            isLocal
              ? t("rulesPage.mapLocal.searchPlaceholder")
              : t("rulesPage.mapRemote.searchPlaceholder")
          }
          listControlsHidden={rules.length === 0}
          searchValue={searchValue}
          onSearchChange={setSearchValue}
          createActions={
            <Button
              size="small"
              variant="contained"
              disabled={isRulesError}
              startIcon={<AddRoundedIcon />}
              onClick={handleCreateRule}
            >
              {isLocal ? t("rulesPage.mapLocal.createRule") : t("rulesPage.mapRemote.createRule")}
            </Button>
          }
          list={
            <Stack spacing={1}>
              <AgentRulesNotice
                persistentCount={persistentAgentRuleCount}
                temporaryCount={temporaryAgentRuleCount}
              />
              <ManagedRuleList
                emptyActions={
                  <Button
                    size="small"
                    variant="contained"
                    disabled={isRulesError}
                    startIcon={<AddRoundedIcon />}
                    onClick={handleCreateRule}
                  >
                    {isLocal
                      ? t("rulesPage.mapLocal.createRule")
                      : t("rulesPage.mapRemote.createRule")}
                  </Button>
                }
                emptyDescription={
                  isLocal
                    ? t("rulesPage.mapLocal.emptyDescription")
                    : t("rulesPage.mapRemote.emptyDescription")
                }
                onReorder={handleReorder}
                selectedIds={selectedRuleIds}
                items={filteredRules.map((rule) => ({
                  id: rule.id,
                  active: rule.id === selectedRuleId,
                  automationLifecycle: rule.automationLifecycle,
                  automationScope: rule.automationScope,
                  changeId: rule.changeId,
                  enabled: rule.enabled,
                  experimentStatus: rule.experimentStatus,
                  expiresAt: rule.expiresAt,
                  name: rule.name || t("rulesPage.untitledRule"),
                  subtitle: `${rule.sourcePattern || "*"} → ${rule.targetValue || t("rulesPage.notConfigured")}`,
                  source: rule.source,
                  onClick: () => selectRule(rule),
                  onSelectToggle: rule.source === "agent" ? undefined : () => toggleSelect(rule.id),
                  reorderable: rule.source !== "agent",
                  // Persist the SAVED rule (not the in-flight draft) so the toggle
                  // takes effect immediately (review §4.1).
                  onToggleEnabled:
                    rule.source === "agent"
                      ? undefined
                      : (enabled) => saveMutation.mutate({ ...rule, enabled }),
                }))}
              />
            </Stack>
          }
          listFooter={
            rules.length > 0 ? (
              <Typography variant="caption" sx={{ color: "text.secondary", lineHeight: 1.4 }}>
                {t("rulesPage.listReorderHint", { alt: reorderShortcutLabel() })}
              </Typography>
            ) : undefined
          }
          editorFooter={
            <EditorActionBar>
              {isDirty && (
                <UnsavedChangesIndicator label={t("rulesPage.unsavedChangesIndicator")} />
              )}
              <Box sx={{ flex: 1 }} />
              <Tooltip title={saveShortcutLabel}>
                <span>
                  <Button
                    size="small"
                    variant="contained"
                    startIcon={<SaveRoundedIcon />}
                    onClick={handleSave}
                    disabled={saveMutation.isPending || isRulesError || isAgentRule}
                  >
                    {t("rulesPage.editor.saveRule")}
                  </Button>
                </span>
              </Tooltip>
              <IconButton
                size="small"
                aria-label={t("rulesPage.ruleActions")}
                aria-haspopup="menu"
                disabled={isRulesError}
                onClick={(event) => setActionsMenuAnchor(event.currentTarget)}
              >
                <MoreVertRoundedIcon fontSize="small" />
              </IconButton>
            </EditorActionBar>
          }
          editor={
            <Stack
              spacing={2}
              sx={{
                opacity: isAgentRule ? 0.78 : 1,
                pointerEvents: isAgentRule ? "none" : undefined,
              }}
            >
              {isAgentRule && (
                <AgentRuleReadOnlyNotice
                  expiresAt={draft.expiresAt}
                  lifecycle={draft.automationLifecycle}
                />
              )}
              <RuleEditorIdentity
                advanced={
                  <AdvancedPriorityField
                    value={draft.priority}
                    onCommit={(priority) => setDraft({ ...draft, priority })}
                  />
                }
                advancedOpen={advancedOpen}
                enabled={draft.enabled}
                name={draft.name}
                nameFieldProps={ruleFieldProps(errors, validationAttempted, "name")}
                onNameChange={(name) => setDraft({ ...draft, name })}
                onToggleAdvanced={() => setAdvancedOpen((open) => !open)}
                onToggleEnabled={(enabled) => setDraft({ ...draft, enabled })}
              />

              {saveError && (
                <Alert severity="error" variant="outlined">
                  {saveError}
                </Alert>
              )}

              {/* Mapping config */}
              <RuleSection>
                <FieldGroup title={t("rulesPage.mapEditor.matchTitle")}>
                  <TextField
                    size="small"
                    label={formatRuleFieldLabel(
                      t("rulesPage.mapEditor.sourcePattern"),
                      "required",
                      t,
                    )}
                    value={draft.sourcePattern}
                    onChange={(e) => setDraft({ ...draft, sourcePattern: e.target.value })}
                    {...ruleFieldProps(errors, validationAttempted, "sourcePattern")}
                    placeholder={t("rulesPage.mapEditor.sourcePatternExample")}
                    fullWidth
                  />
                  <MatchTypeSelect
                    value={draft.matchType}
                    onChange={(matchType) => setDraft({ ...draft, matchType })}
                  />
                  <TextField
                    size="small"
                    label={formatRuleFieldLabel(
                      isLocal
                        ? t("rulesPage.mapLocal.targetPath")
                        : t("rulesPage.mapRemote.targetUrl"),
                      "required",
                      t,
                    )}
                    value={draft.targetValue}
                    onChange={(e) => setDraft({ ...draft, targetValue: e.target.value })}
                    {...ruleFieldProps(errors, validationAttempted, "targetValue")}
                    placeholder={
                      isLocal
                        ? t("rulesPage.mapLocal.targetPathExample")
                        : t("rulesPage.mapRemote.targetUrlExample")
                    }
                    fullWidth
                    slotProps={
                      isLocal
                        ? {
                            input: {
                              endAdornment: (
                                <InputAdornment position="end" sx={{ mr: -0.5 }}>
                                  <Stack direction="row" spacing={0.25}>
                                    <Tooltip title={t("rulesPage.mapLocal.pickFile")}>
                                      <IconButton size="small" onClick={handlePickFile}>
                                        <FolderOpenRoundedIcon sx={{ fontSize: 18 }} />
                                      </IconButton>
                                    </Tooltip>
                                    <Tooltip title={t("rulesPage.mapLocal.pickFolder")}>
                                      <IconButton size="small" onClick={handlePickFolder}>
                                        <FolderOpenRoundedIcon
                                          sx={{ fontSize: 18, opacity: 0.6 }}
                                        />
                                      </IconButton>
                                    </Tooltip>
                                  </Stack>
                                </InputAdornment>
                              ),
                            },
                          }
                        : undefined
                    }
                  />
                  <Stack direction="row" spacing={2}>
                    <InlineSwitch
                      label={t("rulesPage.mapEditor.preservePath")}
                      checked={draft.preservePath}
                      onChange={(v) => setDraft({ ...draft, preservePath: v })}
                    />
                    <InlineSwitch
                      label={t("rulesPage.mapEditor.preserveQuery")}
                      checked={draft.preserveQuery}
                      onChange={(v) => setDraft({ ...draft, preserveQuery: v })}
                    />
                  </Stack>
                </FieldGroup>
              </RuleSection>
            </Stack>
          }
        />

        <ConfirmDialog
          cancelLabel={t("common.actions.keepEditing")}
          confirmColor="warning"
          confirmLabel={t("common.actions.discard")}
          message={t("rulesPage.unsavedChangesMessage")}
          onCancel={guard.handleCancel}
          onConfirm={guard.handleConfirm}
          open={guard.dialogOpen}
          title={t("rulesPage.unsavedChangesTitle")}
        />

        <ConfirmDialog
          open={deleteConfirmOpen}
          title={t("rulesPage.deleteRuleTitle")}
          message={t("common.confirmDeleteMessage", {
            name: draft.name.trim() || draft.sourcePattern,
          })}
          onConfirm={confirmDelete}
          onCancel={() => setDeleteConfirmOpen(false)}
          isConfirming={deleteMutation.isPending}
        />

        <ConfirmDialog
          open={batchDeleteConfirmOpen}
          title={t("rulesPage.batch.deleteConfirmTitle")}
          message={t("rulesPage.batch.deleteConfirmMessage", { count: selectedRuleIds.size })}
          onConfirm={confirmBatchDelete}
          onCancel={() => setBatchDeleteConfirmOpen(false)}
        />

        <Menu
          anchorEl={actionsMenuAnchor}
          open={actionsMenuAnchor !== null}
          onClose={() => setActionsMenuAnchor(null)}
        >
          <MenuItem
            onClick={() => {
              setActionsMenuAnchor(null);
              void handleDuplicateRule();
            }}
          >
            <ContentCopyRoundedIcon fontSize="small" sx={{ mr: 1 }} />
            {t("rulesPage.duplicateRule")}
          </MenuItem>
          <MenuItem
            disabled={
              deleteMutation.isPending ||
              Boolean(rules.find((rule) => rule.id === selectedRuleId)?.changeId)
            }
            onClick={() => {
              setActionsMenuAnchor(null);
              handleDelete();
            }}
            sx={{ color: "error.main" }}
          >
            <DeleteRoundedIcon fontSize="small" sx={{ mr: 1 }} />
            {t("common.actions.remove")}
          </MenuItem>
        </Menu>
      </>
    );
  },
);
