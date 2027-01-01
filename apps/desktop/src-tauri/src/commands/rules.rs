use super::common::*;
use std::collections::HashMap;

use aiproxy_db::rusqlite::Connection;

#[derive(Debug, Clone)]
struct AutomationRuleAnnotation {
    metadata: aiproxy_db::automation::AutomationResourceRow,
    change: Option<aiproxy_db::automation::AutomationChangeSetRow>,
    experiment: Option<aiproxy_db::automation::AutomationExperimentRow>,
}

fn automation_rule_annotations(
    state: &AppState,
    kind: &str,
    workspace_id: &str,
) -> Result<HashMap<String, AutomationRuleAnnotation>, String> {
    let conn = state
        .lock_db_for_ipc()
        .map_err(|error| app_error(ERR_INTERNAL, format!("Open rules database: {error}")))?;
    let rows = aiproxy_db::automation::list_automation_resources(
        &conn,
        Some(&format!("workspace:{workspace_id}")),
        Some(kind),
        None,
        10_000,
    )
    .map_err(|error| app_error(ERR_INTERNAL, format!("Load automation metadata: {error}")))?;
    let mut annotations = HashMap::new();
    for metadata in rows {
        let change = metadata
            .change_id
            .as_deref()
            .map(|change_id| aiproxy_db::automation::load_automation_change_set(&conn, change_id))
            .transpose()
            .map_err(|error| app_error(ERR_INTERNAL, format!("Load automation change: {error}")))?
            .flatten();
        let experiment = metadata
            .change_id
            .as_deref()
            .map(|change_id| {
                aiproxy_db::automation::load_automation_experiment_by_change(&conn, change_id)
            })
            .transpose()
            .map_err(|error| {
                app_error(ERR_INTERNAL, format!("Load automation experiment: {error}"))
            })?
            .flatten();
        annotations.insert(
            metadata.resource_id.clone(),
            AutomationRuleAnnotation {
                metadata,
                change,
                experiment,
            },
        );
    }
    Ok(annotations)
}

#[tauri::command]
pub async fn list_script_session_trace(
    input: ListScriptSessionTraceInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ScriptSessionTraceOutput>, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_script_session_trace", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        load_script_session_trace_rows(&conn_guard, &input.session_id)
    })
    .await
}

#[tauri::command]
pub async fn list_rewrite_session_trace(
    input: ListRewriteSessionTraceInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<RewriteSessionTraceOutput>, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_rewrite_session_trace", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        load_rewrite_session_trace_rows(&conn_guard, &input.session_id)
    })
    .await
}

fn load_script_session_trace_rows(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<ScriptSessionTraceOutput>, String> {
    let runs = aiproxy_db::rules::load_script_runs_for_session(conn, session_id)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Load script runs: {error}")))?;
    let run_ids: Vec<String> = runs.iter().map(|run| run.id.clone()).collect();
    let entries = aiproxy_db::rules::load_script_run_entries(conn, &run_ids)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Load script run entries: {error}")))?;

    let mut entries_by_run: HashMap<String, Vec<ScriptRunEntryOutput>> = HashMap::new();
    for entry in entries {
        entries_by_run
            .entry(entry.run_id)
            .or_default()
            .push(ScriptRunEntryOutput {
                kind: entry.kind,
                level: entry.level,
                key: entry.key,
                message: entry.message,
                payload_json: entry.payload_json,
                sequence: entry.seq,
            });
    }

    Ok(runs
        .into_iter()
        .map(|run| ScriptSessionTraceOutput {
            duration_ms: run.duration_ms,
            entries: entries_by_run.remove(&run.id).unwrap_or_default(),
            outcome: run.outcome,
            rule_id: run.rule_id,
            stage: run.stage,
        })
        .collect())
}

fn load_rewrite_session_trace_rows(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<RewriteSessionTraceOutput>, String> {
    let runs = aiproxy_db::rules::load_rewrite_runs_for_session(conn, session_id)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Load rewrite runs: {error}")))?;
    let run_ids: Vec<String> = runs.iter().map(|run| run.id.clone()).collect();
    let entries = aiproxy_db::rules::load_rewrite_run_entries(conn, &run_ids)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Load rewrite run entries: {error}")))?;

    let mut entries_by_run: HashMap<String, Vec<RewriteRunEntryOutput>> = HashMap::new();
    for entry in entries {
        entries_by_run
            .entry(entry.run_id)
            .or_default()
            .push(RewriteRunEntryOutput {
                after: entry.after_value,
                before: entry.before_value,
                kind: entry.kind,
                key: entry.key,
                message: entry.message,
                sequence: entry.seq,
            });
    }

    Ok(runs
        .into_iter()
        .map(|run| RewriteSessionTraceOutput {
            duration_ms: run.duration_ms,
            entries: entries_by_run.remove(&run.id).unwrap_or_default(),
            outcome: run.outcome,
            rule_id: run.rule_id,
            rule_name: run.rule_name,
            rewrite_type: run.rewrite_type,
            stage: run.stage,
        })
        .collect())
}

#[tauri::command]
pub async fn list_map_session_trace(
    input: ListMapSessionTraceInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<MapSessionTraceOutput>, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_map_session_trace", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        let runs = aiproxy_db::rules::load_map_runs_for_session(&conn_guard, &input.session_id)
            .map_err(|error| app_error(ERR_INTERNAL, format!("Load map runs: {error}")))?;

        Ok(runs
            .into_iter()
            .map(|run| MapSessionTraceOutput {
                duration_ms: run.duration_ms,
                local_path: run.local_path,
                mapped_url: run.mapped_url,
                mode: run.mode,
                original_url: run.original_url,
                outcome: run.outcome,
                rule_id: run.rule_id,
                rule_name: run.rule_name,
                source_pattern: run.source_pattern,
                target_value: run.target_value,
            })
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn list_throttle_session_trace(
    input: ListThrottleSessionTraceInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ThrottleSessionTraceOutput>, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_throttle_session_trace", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        let runs =
            aiproxy_db::rules::load_throttle_runs_for_session(&conn_guard, &input.session_id)
                .map_err(|error| app_error(ERR_INTERNAL, format!("Load throttle runs: {error}")))?;

        Ok(runs
            .into_iter()
            .map(|run| ThrottleSessionTraceOutput {
                body_bytes: run.body_bytes,
                delay_ms: run.delay_ms,
                latency_ms: run.latency_ms,
                message: run.message,
                outcome: run.outcome,
                profile_id: run.profile_id,
                profile_name: run.profile_name,
                rule_id: run.rule_id,
                rule_name: run.rule_name,
                sequence: run.sequence,
                stage: run.stage,
                transfer_delay_ms: run.transfer_delay_ms,
            })
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn list_throttled_session_ids(
    input: ListThrottledSessionIdsInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<String>, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_throttled_session_ids", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        aiproxy_db::rules::load_throttled_session_ids(&conn_guard, &input.workspace_id).map_err(
            |error| app_error(ERR_INTERNAL, format!("Load throttled session IDs: {error}")),
        )
    })
    .await
}

#[tauri::command]
pub fn list_breakpoint_rules(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<BreakpointRule>, String> {
    // Kept synchronous (P1-3 allowlist): snapshots the in-memory
    // BreakpointManager rule list only; no DB, file, or network access.
    Ok(state.read_breakpoint_manager().list_rules())
}

#[tauri::command]
pub async fn set_breakpoint_rules(
    rules: Vec<BreakpointRule>,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    // Pre-compute the DB rows before the closure (manager mutation still needs
    // the original `rules` Vec outside the closure).
    let rows: Vec<aiproxy_db::rules::BreakpointRuleRow> = rules
        .iter()
        .map(|r| aiproxy_db::rules::BreakpointRuleRow {
            id: r.id.clone(),
            enabled: r.enabled,
            url_pattern: r.url_pattern.clone(),
            methods: serde_json::to_string(&r.methods).unwrap_or_default(),
            stage: match r.stage {
                BreakpointStage::Request => "Request".to_string(),
                BreakpointStage::Response => "Response".to_string(),
            },
            match_type: r
                .match_type
                .clone()
                .unwrap_or_else(|| "contains".to_string()),
        })
        .collect();

    let state = Arc::clone(state.inner());
    // Persist to DB on the blocking pool.
    run_blocking_command("set_breakpoint_rules", {
        let state = Arc::clone(&state);
        move || {
            let conn_guard = state.lock_db_for_ipc()?;
            aiproxy_db::rules::replace_breakpoint_rules(&conn_guard, &rows).map_err(|error| {
                app_error(ERR_INTERNAL, format!("Set breakpoint rules: {error}"))
            })?;
            Ok(())
        }
    })
    .await?;

    state.read_breakpoint_manager().set_rules(rules);
    Ok(())
}

#[tauri::command]
pub fn resolve_breakpoint(
    resolution: BreakpointResolution,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    // Kept synchronous (P1-3 allowlist): resolves an in-memory pending oneshot
    // channel; no I/O. The waiting proxy task is woken by the channel send.
    let session_id = resolution.session_id.clone();
    state
        .read_breakpoint_manager()
        .resolve(&session_id, resolution)
}

// --- Rewrite commands ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRewriteRulesInput {
    pub workspace_id: String,
}

#[tauri::command]
pub async fn list_rewrite_rules(
    input: ListRewriteRulesInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<serde_json::Value>, String> {
    let state = Arc::clone(state.inner());
    list_rewrite_rules_offloaded(state, input).await
}

/// P1-3: `automation_rule_annotations` reads automation resources, change sets
/// and experiments from SQLite while holding the global connection mutex. The
/// rule list can also be large JSON, so the whole query+build is offloaded.
async fn list_rewrite_rules_offloaded(
    state: Arc<AppState>,
    input: ListRewriteRulesInput,
) -> Result<Vec<serde_json::Value>, String> {
    run_blocking_command("list_rewrite_rules", move || {
        list_rewrite_rules_impl(state.as_ref(), &input)
    })
    .await
}

fn list_rewrite_rules_impl(
    state: &AppState,
    input: &ListRewriteRulesInput,
) -> Result<Vec<serde_json::Value>, String> {
    let registry = state.read_agent_rule_registry();
    let snapshot = registry.snapshot();
    let annotations = automation_rule_annotations(state, "rewrite", &input.workspace_id)?;
    Ok(state
        .read_rewrite_manager()
        .list_rules()
        .into_iter()
        .filter(|r| r.workspace_id == input.workspace_id)
        .filter(|rule| !snapshot.auxiliary_rule_ids.contains(&rule.id))
        .map(|rule| {
            annotate_agent_rule(
                &rule,
                snapshot.by_rule_id.get(&rule.id),
                annotations.get(&rule.id),
            )
        })
        .collect())
}

#[tauri::command]
pub async fn save_rewrite_rule(
    input: RewriteRule,
    state: State<'_, Arc<AppState>>,
) -> Result<RewriteRule, String> {
    let shared_state = Arc::clone(state.inner());
    let _guard = shared_state.automation_mutation_lock().lock().await;
    ensure_rule_is_user_editable(state.inner(), &input.id)?;
    aiproxy_proxy_core::validate_rewrite_rule_actions(&input)
        .map_err(|error| app_error(ERR_INVALID_INPUT, error))?;
    // Build the DB row up front so `input` stays available for the manager
    // mutation after the closure runs.
    let row = aiproxy_db::rules::RewriteRuleRow {
        id: input.id.clone(),
        workspace_id: input.workspace_id.clone(),
        name: input.name.clone(),
        note: input.note.clone(),
        enabled: input.enabled,
        priority: input.priority,
        match_methods: serde_json::to_string(&input.r#match.methods).unwrap_or_default(),
        match_stage: input.r#match.stage.clone(),
        match_url_pattern: input.r#match.url_pattern.clone(),
        match_type: input
            .r#match
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
        rewrite_type: input.rewrite_type.clone(),
        // D2: the DB payload column stores the ordered actions array in the
        // new format; legacy rows (a single action object) are normalized when
        // read back by the proxy-core rewrite_actions() expansion.
        payload: serde_json::to_string(&input.actions).unwrap_or_else(|_| "[]".to_string()),
    };

    let state = Arc::clone(state.inner());
    // Persist to DB on the blocking pool.
    run_blocking_command("save_rewrite_rule", {
        let state = Arc::clone(&state);
        move || {
            let conn_guard = state.lock_db_for_ipc()?;
            aiproxy_db::rules::save_rewrite_rule(&conn_guard, &row)
                .map_err(|error| app_error(ERR_INTERNAL, format!("Save rewrite rule: {error}")))?;
            Ok(())
        }
    })
    .await?;

    Ok(state.read_rewrite_manager().save_rule(input))
}

// --- Map commands ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListMapRulesInput {
    pub workspace_id: String,
    pub mode: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListScriptRulesInput {
    pub workspace_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickScriptFileInput {
    /// Localized title for the OS file dialog (supplied by the renderer for
    /// i18n; the renderer never supplies a path — see H10).
    pub title: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptSourceFileOutput {
    pub file_name: String,
    pub language: String,
    pub path: String,
    pub source_code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListScriptSessionTraceInput {
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRewriteSessionTraceInput {
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListMapSessionTraceInput {
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListThrottleSessionTraceInput {
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListThrottledSessionIdsInput {
    pub workspace_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptRunEntryOutput {
    pub kind: String,
    pub level: Option<String>,
    pub key: Option<String>,
    pub message: Option<String>,
    pub payload_json: Option<String>,
    pub sequence: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptSessionTraceOutput {
    pub duration_ms: u128,
    pub entries: Vec<ScriptRunEntryOutput>,
    pub outcome: String,
    pub rule_id: String,
    pub stage: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteRunEntryOutput {
    pub after: Option<String>,
    pub before: Option<String>,
    pub kind: String,
    pub key: Option<String>,
    pub message: Option<String>,
    pub sequence: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteSessionTraceOutput {
    pub duration_ms: u128,
    pub entries: Vec<RewriteRunEntryOutput>,
    pub outcome: String,
    pub rule_id: String,
    pub rule_name: String,
    pub rewrite_type: String,
    pub stage: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapSessionTraceOutput {
    pub duration_ms: u128,
    pub local_path: Option<String>,
    pub mapped_url: Option<String>,
    pub mode: String,
    pub original_url: String,
    pub outcome: String,
    pub rule_id: String,
    pub rule_name: String,
    pub source_pattern: String,
    pub target_value: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThrottleSessionTraceOutput {
    pub body_bytes: usize,
    pub delay_ms: u64,
    pub latency_ms: u64,
    pub message: Option<String>,
    pub outcome: String,
    pub profile_id: String,
    pub profile_name: String,
    pub rule_id: Option<String>,
    pub rule_name: Option<String>,
    pub sequence: u32,
    pub stage: String,
    pub transfer_delay_ms: u64,
}

#[tauri::command]
pub async fn list_map_rules(
    input: ListMapRulesInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<serde_json::Value>, String> {
    let state = Arc::clone(state.inner());
    list_map_rules_offloaded(state, input).await
}

/// P1-3: same SQLite automation-annotation read as `list_rewrite_rules`;
/// offloaded to the blocking pool.
async fn list_map_rules_offloaded(
    state: Arc<AppState>,
    input: ListMapRulesInput,
) -> Result<Vec<serde_json::Value>, String> {
    run_blocking_command("list_map_rules", move || {
        list_map_rules_impl(state.as_ref(), &input)
    })
    .await
}

fn list_map_rules_impl(
    state: &AppState,
    input: &ListMapRulesInput,
) -> Result<Vec<serde_json::Value>, String> {
    let registry = state.read_agent_rule_registry();
    let snapshot = registry.snapshot();
    let annotations = automation_rule_annotations(state, "map", &input.workspace_id)?;
    Ok(state
        .read_map_manager()
        .list_rules()
        .into_iter()
        .filter(|r| r.workspace_id == input.workspace_id)
        .filter(|r| match &input.mode {
            Some(mode) => r.mode == *mode,
            None => true,
        })
        .map(|rule| {
            annotate_agent_rule(
                &rule,
                snapshot.by_rule_id.get(&rule.id),
                annotations.get(&rule.id),
            )
        })
        .collect())
}

#[tauri::command]
pub async fn save_map_rule(
    input: MapRule,
    state: State<'_, Arc<AppState>>,
) -> Result<MapRule, String> {
    let shared_state = Arc::clone(state.inner());
    let _guard = shared_state.automation_mutation_lock().lock().await;
    ensure_rule_is_user_editable(state.inner(), &input.id)?;
    validate_map_rule(&input)?;

    // Build the DB row up front so `input` stays available for the manager
    // mutation after the closure runs.
    let row = aiproxy_db::rules::MapRuleRow {
        id: input.id.clone(),
        workspace_id: input.workspace_id.clone(),
        mode: input.mode.clone(),
        name: input.name.clone(),
        note: input.note.clone(),
        enabled: input.enabled,
        preserve_path: input.preserve_path,
        preserve_query: input.preserve_query,
        priority: input.priority,
        source_pattern: input.source_pattern.clone(),
        target_value: input.target_value.clone(),
        match_type: input
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
    };

    let state = Arc::clone(state.inner());
    // Persist to DB on the blocking pool.
    run_blocking_command("save_map_rule", {
        let state = Arc::clone(&state);
        move || {
            let conn_guard = state.lock_db_for_ipc()?;
            aiproxy_db::rules::save_map_rule(&conn_guard, &row)
                .map_err(|error| app_error(ERR_INTERNAL, format!("Save map rule: {error}")))?;
            Ok(())
        }
    })
    .await?;

    Ok(state.read_map_manager().save_rule(input))
}

fn validate_map_rule(input: &MapRule) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err(app_error(ERR_INVALID_INPUT, "Map rule name is required."));
    }
    if input.source_pattern.trim().is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "Map rule source pattern is required.",
        ));
    }
    if input.target_value.trim().is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "Map rule target value is required.",
        ));
    }

    match input.mode.as_str() {
        "remote" => {
            let url = Url::parse(input.target_value.trim()).map_err(|error| {
                app_error(
                    ERR_INVALID_INPUT,
                    format!("Map remote target URL is invalid: {error}"),
                )
            })?;
            if url.scheme() != "http" && url.scheme() != "https" {
                return Err(app_error(
                    ERR_INVALID_INPUT,
                    "Map remote target URL must start with http:// or https://.",
                ));
            }
        }
        "local" => {
            let path = Path::new(input.target_value.trim());
            if !path.exists() {
                return Err(app_error(
                    ERR_INVALID_INPUT,
                    format!("Map local target path does not exist: {}", path.display()),
                ));
            }
            if !path.is_file() && !path.is_dir() {
                return Err(app_error(
                    ERR_INVALID_INPUT,
                    format!(
                        "Map local target path must be a file or folder: {}",
                        path.display()
                    ),
                ));
            }
        }
        other => {
            return Err(app_error(
                ERR_INVALID_INPUT,
                format!("Unsupported map rule mode: {other}"),
            ))
        }
    }

    Ok(())
}

// --- Script rule commands ---

#[tauri::command]
pub fn list_script_rules(
    input: ListScriptRulesInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ScriptRule>, String> {
    // Kept synchronous (P1-3 allowlist): filters the in-memory ScriptManager
    // list; no DB/file/subprocess work and no automation annotation query.
    Ok(state
        .read_script_manager()
        .list_rules()
        .into_iter()
        .filter(|rule| rule.workspace_id == input.workspace_id)
        .collect())
}

#[tauri::command]
pub async fn save_script_rule(
    input: ScriptRule,
    state: State<'_, Arc<AppState>>,
) -> Result<ScriptRule, String> {
    let compiled = compile_script_rule(input)?;

    // Build the DB row up front from `compiled`; the manager mutation still
    // needs `compiled` outside the closure.
    let row = aiproxy_db::rules::ScriptRuleRow {
        id: compiled.rule.id.clone(),
        workspace_id: compiled.rule.workspace_id.clone(),
        name: compiled.rule.name.clone(),
        note: compiled.rule.note.clone(),
        enabled: compiled.rule.enabled,
        priority: compiled.rule.priority,
        match_methods: serde_json::to_string(&compiled.rule.r#match.methods).unwrap_or_default(),
        match_stage: compiled.rule.r#match.stage.clone(),
        match_url_pattern: compiled.rule.r#match.url_pattern.clone(),
        match_type: compiled
            .rule
            .r#match
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
        language: match compiled.rule.language {
            ScriptRuleLanguage::JavaScript => "javascript".to_string(),
            ScriptRuleLanguage::TypeScript => "typescript".to_string(),
        },
        source_type: match compiled.rule.source_type {
            ScriptRuleSourceType::Inline => "inline".to_string(),
            ScriptRuleSourceType::FileImport => "fileImport".to_string(),
        },
        source_code: compiled.rule.source_code.clone(),
        source_path: compiled.rule.source_path.clone(),
        entrypoints: serde_json::to_string(&compiled.rule.entrypoints)
            .unwrap_or_else(|_| "{}".to_string()),
        // M10: `compiled_code`/`source_map` are `Arc<String>`; deref to
        // owned String for the DB row.
        compiled_code: (*compiled.compiled_code).clone(),
        source_map: compiled.source_map.as_ref().map(|arc| (**arc).clone()),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };

    let state = Arc::clone(state.inner());
    // Persist to DB on the blocking pool.
    run_blocking_command("save_script_rule", {
        let state = Arc::clone(&state);
        move || {
            let conn_guard = state.lock_db_for_ipc()?;
            aiproxy_db::rules::save_script_rule(&conn_guard, &row)
                .map_err(|error| app_error(ERR_INTERNAL, format!("Save script rule: {error}")))?;
            Ok(())
        }
    })
    .await?;

    Ok(state.read_script_manager().save_rule(compiled))
}

/// H10 (closed): the backend owns the file dialog. The renderer supplies only a
/// localized dialog title — never a path — and the OS file picker is driven from
/// the Rust side via `tauri-plugin-dialog`. This closes the arbitrary-file-read
/// primitive under the compromised-renderer threat model: a malicious renderer
/// can trigger the dialog but cannot inject a path, because the picker result
/// never crosses the IPC boundary as input. Symlinks are resolved by
/// canonicalizing the picker result before read, so a swapped link target does
/// not redirect the read after selection. Returns `None` when the user cancels.
#[tauri::command]
pub async fn pick_and_read_script_file(
    app: tauri::AppHandle,
    input: PickScriptFileInput,
) -> Result<Option<ScriptSourceFileOutput>, String> {
    use tauri_plugin_dialog::DialogExt;

    // Bridge the callback-based picker into an awaitable future.
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Script", &["js", "mjs", "ts", "mts"])
        .set_title(input.title)
        .pick_file(move |picked| {
            let _ = tx.send(picked);
        });
    let Some(picked) = rx
        .await
        .map_err(|e| app_error(ERR_INTERNAL, format!("dialog channel closed: {e}")))?
    else {
        // User cancelled the picker.
        return Ok(None);
    };

    // Resolve the FilePath (Path or Url) to a filesystem path. The picker is
    // single-select, so this is always one path.
    let path_buf = match picked.into_path() {
        Ok(p) => p,
        Err(_) => return Err(err_invalid()),
    };

    // Canonicalize to resolve any symlink at the picked location, then verify
    // the extension on the canonical target (a symlink `innocent.js` pointing
    // at a non-script must still be rejected).
    let canon = std::fs::canonicalize(&path_buf).map_err(|_| err_invalid())?;
    let language = script_language_for(&canon).ok_or_else(err_invalid)?;

    // The actual file read happens off the async worker thread.
    let bytes = run_blocking_command("pick_and_read_script_file_read", move || {
        std::fs::read(&canon).map_err(|_| err_invalid())
    })
    .await?;
    if bytes.len() > MAX_IMPORTED_SCRIPT_BYTES {
        return Err(app_error(
            ERR_INVALID_INPUT,
            format!(
                "Script file exceeds the {} KB limit",
                MAX_IMPORTED_SCRIPT_BYTES / 1024
            ),
        ));
    }

    let source_code = String::from_utf8(bytes).map_err(|_| err_invalid())?;
    let file_name = path_buf
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("script")
        .to_string();

    Ok(Some(ScriptSourceFileOutput {
        file_name,
        language: language.to_string(),
        path: path_buf.to_string_lossy().into_owned(),
        source_code,
    }))
}

fn err_invalid() -> String {
    app_error(ERR_INVALID_INPUT, "Unsupported script file path.")
}

/// Resolve `path` to a script extension language, or `None` if not a script.
fn script_language_for(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "js" | "mjs" => Some("javascript"),
        "ts" | "mts" => Some("typescript"),
        _ => None,
    }
}

// --- Delete rule (shared for rewrite/map) ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRuleInput {
    pub rule_id: String,
    pub rule_type: String,
}

#[tauri::command]
pub async fn delete_rule(
    input: DeleteRuleInput,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let shared_state = Arc::clone(state.inner());
    let _guard = if matches!(input.rule_type.as_str(), "rewrite" | "map") {
        Some(shared_state.automation_mutation_lock().lock().await)
    } else {
        None
    };
    // Validate rule_type early to avoid double-wrapping with app_error
    match input.rule_type.as_str() {
        "rewrite" | "map" | "dns" | "script" => {}
        _ => {
            return Err(app_error(
                ERR_INVALID_INPUT,
                format!("Unknown rule type: {}", input.rule_type),
            ))
        }
    }
    // Deletion stays available for legacy Agent rules and user rules. Rules
    // owned by an automation change must be rolled back or cleared instead:
    // deleting them would leave the change permanently un-rollbackable.
    if matches!(input.rule_type.as_str(), "rewrite" | "map") {
        let conn = shared_state
            .lock_db_for_ipc()
            .map_err(|error| app_error(ERR_INTERNAL, format!("Open rules database: {error}")))?;
        let metadata = aiproxy_db::automation::load_automation_resource(
            &conn,
            &input.rule_type,
            &input.rule_id,
        )
        .map_err(|error| app_error(ERR_INTERNAL, format!("Load rule ownership: {error}")))?;
        if metadata.is_some_and(|row| row.owner_kind == "agent") {
            return Err(app_error(
                "RULE_READ_ONLY",
                "Agent automation resources are managed by an experiment. Roll back or clear the experiment instead of deleting the rule.",
            ));
        }
    }

    // Capture owned copies for the closure; `input` is reused for the
    // post-DB manager dispatch.
    let rule_type = input.rule_type.clone();
    let rule_id = input.rule_id.clone();
    let state = Arc::clone(state.inner());
    // Persist to DB on the blocking pool.
    run_blocking_command("delete_rule", {
        let state = Arc::clone(&state);
        move || {
            let conn_guard = state.lock_db_for_ipc()?;
            let db_result = match rule_type.as_str() {
                "rewrite" => aiproxy_db::rules::delete_rewrite_rule(&conn_guard, &rule_id),
                "map" => aiproxy_db::rules::delete_map_rule(&conn_guard, &rule_id),
                "dns" => aiproxy_db::rules::delete_dns_mapping(&conn_guard, &rule_id),
                "script" => aiproxy_db::rules::delete_script_rule(&conn_guard, &rule_id),
                _ => unreachable!("validated above"),
            };
            db_result.map_err(|error| app_error(ERR_INTERNAL, format!("Delete rule: {error}")))?;
            Ok(())
        }
    })
    .await?;

    match input.rule_type.as_str() {
        "rewrite" => {
            state.read_rewrite_manager().delete_rule(&input.rule_id);
            state
                .read_agent_rule_registry()
                .forget_deleted_rule(&input.rule_id);
        }
        "map" => {
            state.read_map_manager().delete_rule(&input.rule_id);
            state
                .read_agent_rule_registry()
                .forget_deleted_rule(&input.rule_id);
        }
        "dns" => state.read_dns_manager().delete_rule(&input.rule_id),
        "script" => state.read_script_manager().delete_rule(&input.rule_id),
        _ => unreachable!("validated above"),
    }

    Ok(())
}

fn annotate_agent_rule<T: serde::Serialize>(
    rule: &T,
    info: Option<&crate::agent_rules::AgentRuleInfo>,
    automation: Option<&AutomationRuleAnnotation>,
) -> serde_json::Value {
    let mut value = serde_json::to_value(rule).unwrap_or(serde_json::Value::Null);
    let Some(object) = value.as_object_mut() else {
        return value;
    };
    if let Some(info) = info {
        object.insert("source".to_string(), serde_json::json!("agent"));
        object.insert(
            "automationScope".to_string(),
            serde_json::json!("workspace"),
        );
        object.insert(
            "automationLifecycle".to_string(),
            serde_json::json!("ephemeral"),
        );
        object.insert(
            "expiresAt".to_string(),
            serde_json::json!(info.expires_at.as_str()),
        );
    }
    if let Some(annotation) =
        automation.filter(|annotation| annotation.metadata.owner_kind == "agent")
    {
        object.insert("source".to_string(), serde_json::json!("agent"));
        object.insert(
            "automationScope".to_string(),
            serde_json::json!(annotation.metadata.scope.clone()),
        );
        if let Some(change) = annotation.change.as_ref() {
            object.insert(
                "automationLifecycle".to_string(),
                serde_json::json!(change.lifecycle.clone()),
            );
            object.insert("changeId".to_string(), serde_json::json!(change.id.clone()));
        }
        if let Some(expires_at) = annotation.metadata.expires_at.as_ref() {
            object.insert(
                "expiresAt".to_string(),
                serde_json::json!(expires_at.clone()),
            );
        }
        if let Some(experiment) = annotation.experiment.as_ref() {
            object.insert(
                "experimentStatus".to_string(),
                serde_json::json!(experiment.status.clone()),
            );
        }
    }
    value
}

fn ensure_rule_is_user_editable(state: &AppState, rule_id: &str) -> Result<(), String> {
    if state.read_agent_rule_registry().contains_rule(rule_id) {
        return Err(app_error(
            "RULE_READ_ONLY",
            "Temporary Agent rules are read-only. Remove this rule and create a normal rule if it should persist.",
        ));
    }
    let conn = state
        .lock_db_for_ipc()
        .map_err(|error| app_error(ERR_INTERNAL, format!("Open rules database: {error}")))?;
    for kind in ["rewrite", "map"] {
        let metadata = aiproxy_db::automation::load_automation_resource(&conn, kind, rule_id)
            .map_err(|error| app_error(ERR_INTERNAL, format!("Load rule ownership: {error}")))?;
        if metadata.is_some_and(|metadata| metadata.owner_kind == "agent") {
            return Err(app_error(
                "RULE_READ_ONLY",
                "Agent-owned rules are read-only. Use Agent Experiments to roll back the change or convert it to your rules.",
            ));
        }
    }
    Ok(())
}

// --- Bulk updates (multi-select enable/disable + drag reorder) ---

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkRuleUpdate {
    pub id: String,
    pub enabled: Option<bool>,
    pub priority: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkUpdateRulesInput {
    pub rule_type: String,
    pub updates: Vec<BulkRuleUpdate>,
}

fn validate_bulk_rule_type(rule_type: &str) -> Result<(), String> {
    match rule_type {
        "rewrite" | "map" | "dns" | "script" | "throttle" => Ok(()),
        _ => Err(app_error(
            ERR_INVALID_INPUT,
            format!("Unknown rule type: {rule_type}"),
        )),
    }
}

trait RulePatchable {
    fn set_enabled(&mut self, enabled: bool);
    fn set_priority(&mut self, priority: u32);
}

impl RulePatchable for RewriteRule {
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn set_priority(&mut self, priority: u32) {
        self.priority = priority;
    }
}

impl RulePatchable for MapRule {
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn set_priority(&mut self, priority: u32) {
        self.priority = priority;
    }
}

impl RulePatchable for DnsMappingRule {
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn set_priority(&mut self, priority: u32) {
        self.priority = priority;
    }
}

impl RulePatchable for ScriptRule {
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn set_priority(&mut self, priority: u32) {
        self.priority = priority;
    }
}

impl RulePatchable for ThrottleRuleData {
    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }
    fn set_priority(&mut self, priority: u32) {
        self.priority = priority;
    }
}

fn apply_rule_patch<T: RulePatchable>(rule: &mut T, update: &BulkRuleUpdate) {
    if let Some(enabled) = update.enabled {
        rule.set_enabled(enabled);
    }
    if let Some(priority) = update.priority {
        rule.set_priority(priority);
    }
}

/// Applies a single bulk patch in one DB + manager transaction scope. Returns
/// true when the rule was found and patched. Unknown rule types are rejected
/// before any mutation (mirrors delete_rule).
#[tauri::command]
pub async fn bulk_update_rules(
    input: BulkUpdateRulesInput,
    state: State<'_, Arc<AppState>>,
) -> Result<usize, String> {
    let shared_state = Arc::clone(state.inner());
    let _guard = if matches!(input.rule_type.as_str(), "rewrite" | "map") {
        Some(shared_state.automation_mutation_lock().lock().await)
    } else {
        None
    };
    let rule_type = input.rule_type.clone();
    validate_bulk_rule_type(&rule_type)?;

    let updates = input.updates.clone();
    let state = Arc::clone(state.inner());
    if matches!(rule_type.as_str(), "rewrite" | "map") {
        let registry = state.read_agent_rule_registry();
        if updates
            .iter()
            .any(|update| registry.contains_rule(&update.id))
        {
            return Err(app_error(
                "RULE_READ_ONLY",
                "Temporary Agent rules are read-only and cannot be edited, reordered, or toggled from the rules page.",
            ));
        }
        for update in &updates {
            ensure_rule_is_user_editable(&state, &update.id)?;
        }
    }
    run_blocking_command("bulk_update_rules", {
        let state = Arc::clone(&state);
        move || {
            let conn_guard = state.lock_db_for_ipc()?;
            let mut applied = 0usize;
            for update in &updates {
                let patched = match rule_type.as_str() {
                    "rewrite" => bulk_patch_rewrite(&state, &conn_guard, update)?,
                    "map" => bulk_patch_map(&state, &conn_guard, update)?,
                    "dns" => bulk_patch_dns(&state, &conn_guard, update)?,
                    "script" => bulk_patch_script(&state, &conn_guard, update)?,
                    "throttle" => bulk_patch_throttle(&state, &conn_guard, update)?,
                    _ => unreachable!("validated above"),
                };
                if patched {
                    applied += 1;
                }
            }
            Ok(applied)
        }
    })
    .await
}

fn bulk_patch_rewrite(
    state: &AppState,
    conn: &Connection,
    update: &BulkRuleUpdate,
) -> Result<bool, String> {
    let mut rule = state
        .read_rewrite_manager()
        .list_rules()
        .into_iter()
        .find(|candidate| candidate.id == update.id);
    let Some(rule) = rule.as_mut() else {
        return Ok(false);
    };
    apply_rule_patch(rule, update);
    aiproxy_proxy_core::validate_rewrite_rule_actions(rule).map_err(|error| {
        app_error(
            ERR_INVALID_INPUT,
            format!("Bulk update rewrite rule: {error}"),
        )
    })?;
    let row = aiproxy_db::rules::RewriteRuleRow {
        id: rule.id.clone(),
        workspace_id: rule.workspace_id.clone(),
        name: rule.name.clone(),
        note: rule.note.clone(),
        enabled: rule.enabled,
        priority: rule.priority,
        match_methods: serde_json::to_string(&rule.r#match.methods).unwrap_or_default(),
        match_stage: rule.r#match.stage.clone(),
        match_url_pattern: rule.r#match.url_pattern.clone(),
        match_type: rule
            .r#match
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
        rewrite_type: rule.rewrite_type.clone(),
        // D2: persist the ordered actions array; a legacy in-memory rule
        // (actions=None) is expanded to a single-action array first so the DB
        // column stays in the new format.
        payload: match rule.actions.as_ref() {
            Some(actions) => serde_json::to_string(actions).unwrap_or_else(|_| "[]".to_string()),
            None => serde_json::json!([{
                "rewriteType": rule.rewrite_type,
                "payload": rule.payload,
            }])
            .to_string(),
        },
    };
    aiproxy_db::rules::save_rewrite_rule(conn, &row)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Bulk update rewrite rule: {error}")))?;
    state.read_rewrite_manager().save_rule(rule.clone());
    Ok(true)
}

fn bulk_patch_map(
    state: &AppState,
    conn: &Connection,
    update: &BulkRuleUpdate,
) -> Result<bool, String> {
    let mut rule = state
        .read_map_manager()
        .list_rules()
        .into_iter()
        .find(|candidate| candidate.id == update.id);
    let Some(rule) = rule.as_mut() else {
        return Ok(false);
    };
    apply_rule_patch(rule, update);
    let row = aiproxy_db::rules::MapRuleRow {
        id: rule.id.clone(),
        workspace_id: rule.workspace_id.clone(),
        mode: rule.mode.clone(),
        name: rule.name.clone(),
        note: rule.note.clone(),
        enabled: rule.enabled,
        preserve_path: rule.preserve_path,
        preserve_query: rule.preserve_query,
        priority: rule.priority,
        source_pattern: rule.source_pattern.clone(),
        target_value: rule.target_value.clone(),
        match_type: rule
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
    };
    aiproxy_db::rules::save_map_rule(conn, &row)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Bulk update map rule: {error}")))?;
    state.read_map_manager().save_rule(rule.clone());
    Ok(true)
}

fn bulk_patch_dns(
    state: &AppState,
    conn: &Connection,
    update: &BulkRuleUpdate,
) -> Result<bool, String> {
    let mut rule = state
        .read_dns_manager()
        .list_rules()
        .into_iter()
        .find(|candidate| candidate.id == update.id);
    let Some(rule) = rule.as_mut() else {
        return Ok(false);
    };
    apply_rule_patch(rule, update);
    let row = aiproxy_db::rules::DnsMappingRow {
        id: rule.id.clone(),
        workspace_id: rule.workspace_id.clone(),
        name: rule.name.clone(),
        note: rule.note.clone(),
        enabled: rule.enabled,
        priority: rule.priority,
        host_pattern: rule.host_pattern.clone(),
        target_ip: rule.target_ip.clone(),
        match_type: rule
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
    };
    aiproxy_db::rules::save_dns_mapping(conn, &row)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Bulk update DNS mapping: {error}")))?;
    state.read_dns_manager().save_rule(rule.clone());
    Ok(true)
}

fn bulk_patch_script(
    state: &AppState,
    conn: &Connection,
    update: &BulkRuleUpdate,
) -> Result<bool, String> {
    let Some(mut rule) = state
        .read_script_manager()
        .list_rules()
        .into_iter()
        .find(|candidate| candidate.id == update.id)
    else {
        return Ok(false);
    };
    apply_rule_patch(&mut rule, update);
    let compiled = compile_script_rule(rule)?;
    let row = aiproxy_db::rules::ScriptRuleRow {
        id: compiled.rule.id.clone(),
        workspace_id: compiled.rule.workspace_id.clone(),
        name: compiled.rule.name.clone(),
        note: compiled.rule.note.clone(),
        enabled: compiled.rule.enabled,
        priority: compiled.rule.priority,
        match_methods: serde_json::to_string(&compiled.rule.r#match.methods).unwrap_or_default(),
        match_stage: compiled.rule.r#match.stage.clone(),
        match_url_pattern: compiled.rule.r#match.url_pattern.clone(),
        match_type: compiled
            .rule
            .r#match
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
        language: match compiled.rule.language {
            ScriptRuleLanguage::JavaScript => "javascript".to_string(),
            ScriptRuleLanguage::TypeScript => "typescript".to_string(),
        },
        source_type: match compiled.rule.source_type {
            ScriptRuleSourceType::Inline => "inline".to_string(),
            ScriptRuleSourceType::FileImport => "fileImport".to_string(),
        },
        source_code: compiled.rule.source_code.clone(),
        source_path: compiled.rule.source_path.clone(),
        entrypoints: serde_json::to_string(&compiled.rule.entrypoints)
            .unwrap_or_else(|_| "{}".to_string()),
        compiled_code: (*compiled.compiled_code).clone(),
        source_map: compiled.source_map.as_ref().map(|arc| (**arc).clone()),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    aiproxy_db::rules::save_script_rule(conn, &row)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Bulk update script rule: {error}")))?;
    state.read_script_manager().save_rule(compiled);
    Ok(true)
}

fn bulk_patch_throttle(
    state: &AppState,
    conn: &Connection,
    update: &BulkRuleUpdate,
) -> Result<bool, String> {
    let mut rule = state
        .read_throttle_manager()
        .list_rules()
        .into_iter()
        .find(|candidate| candidate.id == update.id);
    let Some(rule) = rule.as_mut() else {
        return Ok(false);
    };
    apply_rule_patch(rule, update);
    let row = aiproxy_db::rules::ThrottleRuleRow {
        id: rule.id.clone(),
        workspace_id: rule.workspace_id.clone(),
        name: rule.name.clone(),
        note: rule.note.clone(),
        enabled: rule.enabled,
        priority: rule.priority,
        profile_id: rule.profile_id.clone(),
        url_pattern: rule.url_pattern.clone(),
        methods: serde_json::to_string(&rule.methods).unwrap_or_else(|_| "[]".to_string()),
        stage: rule.stage.clone(),
        match_type: rule
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
    };
    aiproxy_db::rules::save_throttle_rule(conn, &row)
        .map_err(|error| app_error(ERR_INTERNAL, format!("Bulk update throttle rule: {error}")))?;
    state.read_throttle_manager().save_rule(rule.clone());
    Ok(true)
}

// --- DNS mapping commands ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListDnsMappingsInput {
    pub workspace_id: String,
}

#[tauri::command]
pub fn list_dns_mappings(
    input: ListDnsMappingsInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<DnsMappingRule>, String> {
    // Kept synchronous (P1-3 allowlist): filters the in-memory DnsManager list
    // only; no I/O.
    let rules = state.read_dns_manager().list_rules();
    Ok(rules
        .into_iter()
        .filter(|r| r.workspace_id == input.workspace_id)
        .collect())
}

#[tauri::command]
pub async fn save_dns_mapping(
    input: DnsMappingRule,
    state: State<'_, Arc<AppState>>,
) -> Result<DnsMappingRule, String> {
    validate_dns_mapping(&input)?;

    let rule = input;

    // Build the DB row up front; `rule` is reused for the manager mutation and
    // the return value outside the closure.
    let row = aiproxy_db::rules::DnsMappingRow {
        id: rule.id.clone(),
        workspace_id: rule.workspace_id.clone(),
        name: rule.name.clone(),
        note: rule.note.clone(),
        enabled: rule.enabled,
        priority: rule.priority,
        host_pattern: rule.host_pattern.clone(),
        target_ip: rule.target_ip.clone(),
        match_type: rule
            .match_type
            .clone()
            .unwrap_or_else(|| "contains".to_string()),
    };

    let state = Arc::clone(state.inner());
    // Persist to DB on the blocking pool.
    run_blocking_command("save_dns_mapping", {
        let state = Arc::clone(&state);
        move || {
            let conn_guard = state.lock_db_for_ipc()?;
            aiproxy_db::rules::save_dns_mapping(&conn_guard, &row)
                .map_err(|error| app_error(ERR_INTERNAL, format!("Save DNS mapping: {error}")))?;
            Ok(())
        }
    })
    .await?;

    // Update in-memory manager
    state.read_dns_manager().save_rule(rule.clone());
    Ok(rule)
}

/// Validates a DNS mapping rule before persistence. Mirrors `validate_map_rule`:
/// required fields are checked, and `target_ip` must parse as a legal `IpAddr`.
/// Without this guard, a malformed IP is stored "successfully" but the runtime
/// resolver (`proxy-core/src/rules/mod.rs`) does `target_ip.parse().ok()` and
/// silently never matches, leaving the user with dead config and no feedback.
fn validate_dns_mapping(input: &DnsMappingRule) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "DNS mapping name is required.",
        ));
    }
    if input.host_pattern.trim().is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "DNS mapping host pattern is required.",
        ));
    }
    let target_ip = input.target_ip.trim();
    if target_ip.is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "DNS mapping target IP is required.",
        ));
    }
    if target_ip.parse::<std::net::IpAddr>().is_err() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            format!("DNS mapping target IP is not a valid IP address: {target_ip}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dns_mapping(target_ip: &str) -> DnsMappingRule {
        DnsMappingRule {
            id: "dns-1".to_string(),
            enabled: true,
            name: "Test DNS".to_string(),
            note: None,
            priority: 1,
            host_pattern: "example.com".to_string(),
            target_ip: target_ip.to_string(),
            match_type: None,
            workspace_id: "ws-1".to_string(),
        }
    }

    /// Parses an app_error() JSON string back into (code, message) for assertions.
    fn err_parts(err: &str) -> (String, String) {
        let parsed: serde_json::Value = serde_json::from_str(err).expect("valid JSON error");
        (
            parsed["code"].as_str().unwrap().to_string(),
            parsed["message"].as_str().unwrap().to_string(),
        )
    }

    #[test]
    fn validate_dns_mapping_accepts_valid_ipv4_and_ipv6() {
        assert!(validate_dns_mapping(&sample_dns_mapping("127.0.0.1")).is_ok());
        assert!(validate_dns_mapping(&sample_dns_mapping("10.0.0.1")).is_ok());
        assert!(validate_dns_mapping(&sample_dns_mapping("::1")).is_ok());
        assert!(validate_dns_mapping(&sample_dns_mapping("::ffff:192.0.2.1")).is_ok());
    }

    #[test]
    fn validate_dns_mapping_rejects_garbage_target_ip_with_structured_error() {
        let err = validate_dns_mapping(&sample_dns_mapping("not-an-ip"))
            .expect_err("garbage IP must be rejected");
        let (code, message) = err_parts(&err);
        assert_eq!(code, ERR_INVALID_INPUT);
        assert!(
            message.contains("not a valid IP address"),
            "message should explain the validation failure, got: {message}"
        );
        assert!(
            message.contains("not-an-ip"),
            "message should include the bad value"
        );
    }

    #[test]
    fn validate_bulk_rule_type_accepts_all_rule_kinds_and_rejects_unknown() {
        for kind in ["rewrite", "map", "dns", "script", "throttle"] {
            assert!(
                validate_bulk_rule_type(kind).is_ok(),
                "kind {kind} must be accepted"
            );
        }

        let err = validate_bulk_rule_type("unknown").expect_err("unknown kind must be rejected");
        let (code, message) = err_parts(&err);
        assert_eq!(code, ERR_INVALID_INPUT);
        assert!(message.contains("Unknown rule type"), "got: {message}");
    }

    #[test]
    fn apply_rule_patch_updates_only_present_fields() {
        let mut rule = sample_dns_mapping("127.0.0.1");
        rule.enabled = false;
        rule.priority = 5;

        apply_rule_patch(
            &mut rule,
            &BulkRuleUpdate {
                id: "dns-1".to_string(),
                enabled: Some(true),
                priority: None,
            },
        );
        assert!(rule.enabled);
        assert_eq!(
            rule.priority, 5,
            "priority untouched when the patch omits it"
        );

        apply_rule_patch(
            &mut rule,
            &BulkRuleUpdate {
                id: "dns-1".to_string(),
                enabled: None,
                priority: Some(99),
            },
        );
        assert!(rule.enabled, "enabled untouched when the patch omits it");
        assert_eq!(rule.priority, 99);
    }

    #[test]
    fn validate_dns_mapping_rejects_non_ip_strings_that_look_ipish() {
        // Hostnames, partial segments, and out-of-range octets must all be rejected.
        for bad in &[
            "localhost",
            "999.999.999.999",
            "1.2.3",
            "192.168.0.0/24",
            "[::1]",
        ] {
            let err =
                validate_dns_mapping(&sample_dns_mapping(bad)).expect_err("should be rejected");
            let (code, _msg) = err_parts(&err);
            assert_eq!(code, ERR_INVALID_INPUT, "rejected value: {bad}");
        }
    }

    #[test]
    fn validate_dns_mapping_rejects_empty_target_ip() {
        let err = validate_dns_mapping(&sample_dns_mapping("   "))
            .expect_err("empty IP must be rejected");
        let (code, message) = err_parts(&err);
        assert_eq!(code, ERR_INVALID_INPUT);
        assert!(message.contains("target IP is required"));
    }

    #[test]
    fn validate_dns_mapping_rejects_empty_name_and_host_pattern() {
        let mut rule = sample_dns_mapping("127.0.0.1");
        rule.name = "  ".to_string();
        let (code, _) = err_parts(&validate_dns_mapping(&rule).expect_err("empty name rejected"));
        assert_eq!(code, ERR_INVALID_INPUT);

        let mut rule = sample_dns_mapping("127.0.0.1");
        rule.host_pattern = "".to_string();
        let (code, _) =
            err_parts(&validate_dns_mapping(&rule).expect_err("empty host pattern rejected"));
        assert_eq!(code, ERR_INVALID_INPUT);
    }

    // H10 (closed): the dialog-owned command (pick_and_read_script_file) drives
    // the OS file picker from Rust and is covered end-to-end. The pure
    // extension classifier it shares with that command is unit-tested here.
    #[test]
    fn script_language_for_classifies_script_extensions_case_insensitively() {
        assert_eq!(script_language_for(Path::new("a.js")), Some("javascript"));
        assert_eq!(script_language_for(Path::new("a.MJS")), Some("javascript"));
        assert_eq!(script_language_for(Path::new("a.ts")), Some("typescript"));
        assert_eq!(
            script_language_for(Path::new("/x/y/z script.MTS")),
            Some("typescript")
        );
        // Non-script extensions and no extension are rejected.
        assert_eq!(script_language_for(Path::new("notes.txt")), None);
        assert_eq!(script_language_for(Path::new("id_rsa")), None);
        assert_eq!(script_language_for(Path::new(".js")), None);
    }

    #[test]
    fn err_invalid_returns_structured_invalid_input_error() {
        let (code, message) = err_parts(&err_invalid());
        assert_eq!(code, ERR_INVALID_INPUT);
        assert_eq!(message, "Unsupported script file path.");
    }

    // ── P1-3 async rule-list commands ───────────────────────────────────

    fn make_test_state() -> (AppState, tempfile::TempDir) {
        use aiproxy_db::body_store::BodyStore;
        use std::sync::Mutex;

        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let dir = tempfile::tempdir().expect("tempdir");
        let body_store = Arc::new(BodyStore::new(dir.path().join("bodies")));
        body_store.ensure_dir().unwrap();
        (AppState::new(Arc::new(Mutex::new(conn)), body_store), dir)
    }

    // P1-3: migrated rule-list commands keep the same empty result for a fresh
    // workspace and the same structured INTERNAL_ERROR when the automation
    // annotation query fails.
    #[test]
    fn async_rule_list_command_bodies_keep_outputs_and_db_error_contracts() {
        let (state, _dir) = make_test_state();
        let state = Arc::new(state);

        let rewrite_rules = tauri::async_runtime::block_on(list_rewrite_rules_offloaded(
            Arc::clone(&state),
            ListRewriteRulesInput {
                workspace_id: "default".to_string(),
            },
        ))
        .expect("fresh rewrite rule list");
        assert!(rewrite_rules.is_empty());

        let map_rules = tauri::async_runtime::block_on(list_map_rules_offloaded(
            Arc::clone(&state),
            ListMapRulesInput {
                workspace_id: "default".to_string(),
                mode: None,
            },
        ))
        .expect("fresh map rule list");
        assert!(map_rules.is_empty());

        // Breaking the annotation table makes the DB read fail; the async
        // command must surface the structured error instead of an empty list.
        {
            let conn = state.lock_db_for_ipc().expect("lock DB");
            conn.execute_batch(
                "ALTER TABLE automation_resources RENAME TO automation_resources_offline;",
            )
            .expect("rename automation_resources");
        }

        let rewrite_error = tauri::async_runtime::block_on(list_rewrite_rules_offloaded(
            Arc::clone(&state),
            ListRewriteRulesInput {
                workspace_id: "default".to_string(),
            },
        ))
        .expect_err("missing automation table must fail the rewrite list");
        let (code, message) = err_parts(&rewrite_error);
        assert_eq!(code, ERR_INTERNAL);
        assert!(
            message.contains("Load automation metadata"),
            "unexpected message: {message}"
        );

        let map_error = tauri::async_runtime::block_on(list_map_rules_offloaded(
            Arc::clone(&state),
            ListMapRulesInput {
                workspace_id: "default".to_string(),
                mode: Some("local".to_string()),
            },
        ))
        .expect_err("missing automation table must fail the map list");
        assert_eq!(err_parts(&map_error).0, ERR_INTERNAL);
    }

    // P1-3 regression: a contended DB mutex must not park the async executor
    // behind the rule-list query. The heartbeat can only observe the command
    // as pending if the DB wait happens on the blocking pool.
    #[test]
    fn rule_list_offload_keeps_async_executor_responsive_during_db_lock_contention() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let (state, _dir) = make_test_state();
        let state = Arc::new(state);

        let db = Arc::clone(state.read_db_connection());
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _guard = db.lock().expect("hold the DB connection");
            let _ = locked_tx.send(());
            // Released by the async heartbeat only after it observed the
            // command pending. If the command ran inline, the heartbeat could
            // not run and this holder would time out instead.
            let _ = release_rx.recv_timeout(Duration::from_secs(3));
        });
        locked_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("DB lock holder must acquire the connection first");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("build current-thread runtime");
        let query_finished = Arc::new(AtomicBool::new(false));

        let (query_result, heartbeat_saw_pending) = runtime.block_on(async {
            let query_finished_for_task = Arc::clone(&query_finished);
            let state_for_task = Arc::clone(&state);
            let query = async move {
                let result = list_rewrite_rules_offloaded(
                    state_for_task,
                    ListRewriteRulesInput {
                        workspace_id: "default".to_string(),
                    },
                )
                .await;
                query_finished_for_task.store(true, Ordering::SeqCst);
                result
            };
            let heartbeat = async {
                let mut saw_pending = false;
                for _ in 0..100 {
                    tokio::task::yield_now().await;
                    if !query_finished.load(Ordering::SeqCst) {
                        saw_pending = true;
                        // Let the DB holder finish; the command has already
                        // been observed waiting on the blocking pool.
                        let _ = release_tx.send(());
                        break;
                    }
                }
                saw_pending
            };
            let (query_result, heartbeat_saw_pending) = tokio::join!(query, heartbeat);
            (query_result, heartbeat_saw_pending)
        });

        holder.join().expect("DB lock holder thread joins");
        assert!(
            heartbeat_saw_pending,
            "the async executor must stay responsive while list_rewrite_rules waits on the DB lock"
        );
        assert!(query_result
            .expect("rule list completes once the lock is released")
            .is_empty());
    }

    // R19: the desktop trace endpoints consume the shared DB loaders and must
    // return runs in numeric order with each run's entries attached to it.
    #[test]
    fn session_trace_loaders_keep_numeric_order_and_entries_aligned() {
        use aiproxy_db::rusqlite::params;

        let conn = Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let session_id = "session-order";
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, started_at, finished_at,
                 duration_ms, size_bytes, status_code, url, response_mime_type)
             VALUES (?1, 'GET', 'example.com', '/api', 'https',
                     '2026-04-20T00:00:00Z', '2026-04-20T00:00:01Z',
                     12, 0, 200, 'https://example.com/api', 'application/json')",
            [session_id],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO workspaces (id, name, created_at, updated_at)
             VALUES ('default', 'Default', '2026-04-20T00:00:00Z', '2026-04-20T00:00:00Z');
             INSERT INTO script_rules
                (id, workspace_id, name, language, source_type, source_code,
                 compiled_code, updated_at)
             VALUES ('script-rule-order', 'default', 'Script order', 'javascript',
                     'inline', '', '', '2026-04-20T00:00:00Z');",
        )
        .unwrap();
        for index in 0..12 {
            let rewrite_run_id = format!("{session_id}-rewrite-run-{index}");
            conn.execute(
                "INSERT INTO rewrite_runs
                    (id, session_id, rule_id, rule_name, workspace_id, rewrite_type,
                     stage, outcome, duration_ms, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'default', 'header', 'response', 'applied', ?5,
                         '2026-04-20T00:00:01Z')",
                params![
                    rewrite_run_id,
                    session_id,
                    format!("rewrite-rule-{index}"),
                    format!("Rewrite {index}"),
                    index as i64
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO rewrite_run_entries
                    (id, run_id, kind, key, before_value, after_value, message, seq)
                 VALUES (?1, ?2, ?3, 'X-Order', NULL, NULL, 'ordered', 0)",
                params![
                    format!("{session_id}-rewrite-run-{index}-entry-0"),
                    rewrite_run_id,
                    format!("kind-{index}")
                ],
            )
            .unwrap();

            let script_run_id = format!("{session_id}-script-run-{index}");
            conn.execute(
                "INSERT INTO script_runs
                        (id, session_id, rule_id, workspace_id, stage, outcome, duration_ms,
                         created_at)
                     VALUES (?1, ?2, 'script-rule-order', 'default', 'response', 'success', ?3,
                         '2026-04-20T00:00:01Z')",
                params![script_run_id, session_id, index as i64],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO script_run_entries
                    (id, run_id, kind, level, key, message, payload_json, seq)
                 VALUES (?1, ?2, ?3, 'info', 'X-Order', 'ordered', NULL, 0)",
                params![
                    format!("{session_id}-script-run-{index}-entry-0"),
                    script_run_id,
                    format!("kind-{index}")
                ],
            )
            .unwrap();
        }

        let rewrites = load_rewrite_session_trace_rows(&conn, session_id).unwrap();
        assert_eq!(
            rewrites
                .iter()
                .map(|run| run.rule_id.as_str())
                .collect::<Vec<_>>(),
            (0..12)
                .map(|index| format!("rewrite-rule-{index}"))
                .collect::<Vec<_>>()
        );
        for (index, run) in rewrites.iter().enumerate() {
            assert_eq!(run.entries.len(), 1);
            assert_eq!(run.entries[0].kind, format!("kind-{index}"));
        }

        let scripts = load_script_session_trace_rows(&conn, session_id).unwrap();
        assert_eq!(scripts.len(), 12);
        for (index, run) in scripts.iter().enumerate() {
            assert_eq!(run.entries.len(), 1);
            assert_eq!(run.entries[0].kind, format!("kind-{index}"));
        }
    }
}
