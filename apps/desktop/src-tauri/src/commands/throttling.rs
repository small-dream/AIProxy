use super::common::*;
use crate::agent_throttling::{self, AgentThrottleEndpointInfo};
use aiproxy_db::rules::{self, ThrottleProfileRow};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListThrottleProfilesInput {
    pub workspace_id: String,
}

#[tauri::command]
pub fn list_throttle_profiles(
    input: ListThrottleProfilesInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ThrottleProfileData>, String> {
    // Kept synchronous (P1-3 allowlist): merges the in-memory throttle profile
    // list with three built-in presets; no DB or file access.
    if state
        .read_workspace_manager()
        .load(&input.workspace_id)
        .is_none()
    {
        return Ok(Vec::new());
    }
    Ok(workspace_throttle_profiles(&state, &input.workspace_id))
}

pub(crate) fn workspace_throttle_profiles(
    state: &AppState,
    workspace_id: &str,
) -> Vec<ThrottleProfileData> {
    let mut stored = state.read_throttle_manager().list_profiles();
    let mut profiles = Vec::from(builtin_profiles(workspace_id));
    for preset in &mut profiles {
        if stored
            .iter()
            .any(|p| p.id == preset.id && p.workspace_id != workspace_id)
        {
            preset.id = format!("{}:{workspace_id}", preset.id);
        }
        if let Some(index) = stored
            .iter()
            .position(|p| p.id == preset.id && p.workspace_id == workspace_id)
        {
            *preset = stored.remove(index);
        }
    }
    profiles.extend(
        stored
            .into_iter()
            .filter(|p| p.workspace_id == workspace_id),
    );
    profiles
}

fn builtin_profiles(workspace_id: &str) -> [ThrottleProfileData; 3] {
    // Keep the browser fallback presets in services/commands/throttling.ts aligned.
    [
        (
            "preset-fast-4g",
            "Fast 4G",
            80,
            1200,
            9000,
            0.2,
            "Balanced mobile profile for everyday app verification.",
        ),
        (
            "preset-slow-3g",
            "Slow 3G",
            300,
            320,
            768,
            1.2,
            "Useful for sign-in, skeleton loading, and retry validation.",
        ),
        (
            "preset-lossy-wifi",
            "Lossy Wi-Fi",
            45,
            6400,
            24000,
            3.5,
            "Good for reconnect logic and flaky LAN simulations.",
        ),
    ]
    .map(
        |(id, name, latency_ms, upload_kbps, download_kbps, packet_loss_ratio, note)| {
            ThrottleProfileData {
                id: if workspace_id == "default" {
                    id.into()
                } else {
                    format!("{id}:{workspace_id}")
                },
                workspace_id: workspace_id.into(),
                name: name.into(),
                note: Some(note.into()),
                enabled: false,
                preset: true,
                latency_ms,
                upload_kbps,
                download_kbps,
                packet_loss_ratio,
            }
        },
    )
}

fn profile_row(p: &ThrottleProfileData) -> ThrottleProfileRow {
    ThrottleProfileRow {
        id: p.id.clone(),
        workspace_id: p.workspace_id.clone(),
        name: p.name.clone(),
        note: p.note.clone(),
        enabled: p.enabled,
        preset: p.preset,
        latency_ms: p.latency_ms,
        upload_kbps: p.upload_kbps,
        download_kbps: p.download_kbps,
        packet_loss_ratio: p.packet_loss_ratio,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListThrottleRulesInput {
    pub workspace_id: String,
}

#[tauri::command]
pub fn list_throttle_rules(
    input: ListThrottleRulesInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ThrottleRuleData>, String> {
    // Kept synchronous (P1-3 allowlist): filters the in-memory throttle rule
    // list; no I/O.
    Ok(state
        .read_throttle_manager()
        .list_rules()
        .into_iter()
        .filter(|rule| rule.workspace_id == input.workspace_id)
        .collect())
}

#[tauri::command]
pub fn list_agent_throttle_endpoints(
    input: ListThrottleRulesInput,
    state: State<'_, Arc<AppState>>,
) -> Vec<AgentThrottleEndpointInfo> {
    // Kept synchronous (P1-3 allowlist): maps the in-memory agent endpoint
    // throttle rules; no I/O.
    agent_throttling::list_endpoints(&state, &input.workspace_id)
}

#[tauri::command]
pub fn count_agent_throttle_endpoints(state: State<'_, Arc<AppState>>) -> usize {
    // Kept synchronous (P1-3 allowlist): counts in-memory agent endpoints.
    state.read_throttle_manager().count_agent_endpoints()
}

#[derive(Deserialize)]
#[serde(
    tag = "scope",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum StopAgentThrottleEndpointsInput {
    Endpoint {
        workspace_id: String,
        rule_id: String,
    },
    Workspace {
        workspace_id: String,
    },
    AllWorkspaces,
}

#[tauri::command]
pub fn stop_agent_throttle_endpoints(
    input: StopAgentThrottleEndpointsInput,
    state: State<'_, Arc<AppState>>,
) -> usize {
    // Kept synchronous (P1-3 allowlist): removes/expires in-memory agent
    // endpoint throttle rules; no I/O.
    let (workspace_id, rule_id) = match &input {
        StopAgentThrottleEndpointsInput::Endpoint {
            workspace_id,
            rule_id,
        } => (Some(workspace_id.as_str()), Some(rule_id.as_str())),
        StopAgentThrottleEndpointsInput::Workspace { workspace_id } => {
            (Some(workspace_id.as_str()), None)
        }
        StopAgentThrottleEndpointsInput::AllWorkspaces => (None, None),
    };
    state
        .read_throttle_manager()
        .stop_agent_endpoints(workspace_id, rule_id)
}

#[tauri::command]
pub async fn save_throttle_profile(
    input: ThrottleProfileData,
    state: State<'_, Arc<AppState>>,
) -> Result<ThrottleProfileData, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("save_throttle_profile", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        rules::save_throttle_profile(&conn_guard, &profile_row(&input))
            .map_err(|error| app_error(ERR_INTERNAL, format!("save throttle profile: {error}")))?;
        Ok(state.read_throttle_manager().save_profile(input))
    })
    .await
}

#[tauri::command]
pub async fn save_throttle_rule(
    input: ThrottleRuleData,
    state: State<'_, Arc<AppState>>,
) -> Result<ThrottleRuleData, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("save_throttle_rule", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        let manager = state.read_throttle_manager();
        if !manager
            .list_profiles()
            .iter()
            .any(|profile| profile.id == input.profile_id)
        {
            if let Some(profile) = workspace_throttle_profiles(&state, &input.workspace_id)
                .into_iter()
                .find(|profile| profile.id == input.profile_id)
            {
                rules::save_throttle_profile(&conn_guard, &profile_row(&profile)).map_err(
                    |error| {
                        app_error(
                            ERR_INTERNAL,
                            format!("save built-in throttle profile: {error}"),
                        )
                    },
                )?;
                manager.save_profile(profile);
            }
        }
        let row = aiproxy_db::rules::ThrottleRuleRow {
            id: input.id.clone(),
            workspace_id: input.workspace_id.clone(),
            name: input.name.clone(),
            note: input.note.clone(),
            enabled: input.enabled,
            priority: input.priority,
            profile_id: input.profile_id.clone(),
            url_pattern: input.url_pattern.clone(),
            methods: serde_json::to_string(&input.methods).unwrap_or_else(|_| "[]".to_string()),
            stage: input.stage.clone(),
            match_type: input
                .match_type
                .clone()
                .unwrap_or_else(|| "contains".to_string()),
        };
        aiproxy_db::rules::save_throttle_rule(&conn_guard, &row)
            .map_err(|error| app_error(ERR_INTERNAL, format!("save throttle rule: {error}")))?;
        Ok(manager.save_rule(input))
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteThrottleRuleInput {
    pub rule_id: String,
}

#[tauri::command]
pub async fn delete_throttle_rule(
    input: DeleteThrottleRuleInput,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("delete_throttle_rule", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        aiproxy_db::rules::delete_throttle_rule(&conn_guard, &input.rule_id)
            .map_err(|error| app_error(ERR_INTERNAL, format!("delete throttle rule: {error}")))?;
        state.read_throttle_manager().delete_rule(&input.rule_id);
        Ok(())
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetActiveThrottleProfileInput {
    pub workspace_id: String,
    pub profile_id: Option<String>,
}

#[tauri::command]
pub async fn set_active_throttle_profile(
    input: SetActiveThrottleProfileInput,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    set_active_throttle_profile_impl(input, Arc::clone(state.inner())).await
}

pub(crate) async fn set_active_throttle_profile_impl(
    input: SetActiveThrottleProfileInput,
    state: Arc<AppState>,
) -> Result<(), String> {
    run_blocking_command("set_active_throttle_profile", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        let manager = state.read_throttle_manager();
        if let Some(id) = &input.profile_id {
            if !manager
                .list_profiles()
                .iter()
                .any(|profile| profile.id == *id && profile.workspace_id == input.workspace_id)
            {
                let mut profile = workspace_throttle_profiles(&state, &input.workspace_id)
                    .into_iter()
                    .find(|profile| profile.id == *id)
                    .ok_or_else(|| {
                        app_error(
                            "NOT_FOUND",
                            "Throttle profile was not found in this workspace.",
                        )
                    })?;
                profile.enabled = true;
                rules::save_throttle_profile(&conn_guard, &profile_row(&profile)).map_err(
                    |error| {
                        app_error(
                            ERR_INTERNAL,
                            format!("activate built-in throttle profile: {error}"),
                        )
                    },
                )?;
                manager.save_profile(profile);
                return Ok(());
            }
        }
        rules::set_active_throttle_profile(
            &conn_guard,
            &input.workspace_id,
            input.profile_id.as_deref(),
        )
        .map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("set active throttle profile: {error}"),
            )
        })?;
        manager.set_active_profile(&input.workspace_id, input.profile_id.as_deref());
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn get_throttle_runtime_stats(state: State<'_, Arc<AppState>>) -> ThrottleRuntimeStats {
    // Kept synchronous (P1-3 allowlist): reads in-memory runtime counters.
    state.read_throttle_manager().runtime_stats()
}
