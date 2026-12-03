use std::sync::{Arc, Mutex, MutexGuard};

use aiproxy_agent_control::{ControlError, SetThrottleEndpointParams, ThrottleStatusParams};
use aiproxy_proxy_core::{AgentThrottleEndpoint, ThrottleProfileData};
use serde::Serialize;
use serde_json::{json, Value};
use url::Url;

use crate::bootstrap::AppState;
use crate::commands::throttling::workspace_throttle_profiles;

// Serialize endpoint publication with immediate revocation. Desktop cleanup uses
// the throttle manager's own lock and remains available after revocation.
static ENDPOINT_ACCESS_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn lock_endpoint_access() -> MutexGuard<'static, ()> {
    ENDPOINT_ACCESS_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentThrottleEndpointInfo {
    rule_id: String,
    workspace_id: String,
    url: String,
    method: Option<String>,
    enabled: bool,
    latency_ms: u32,
    upload_kbps: u32,
    download_kbps: u32,
    packet_loss_percent: f32,
    expires_at: String,
}

impl From<AgentThrottleEndpoint> for AgentThrottleEndpointInfo {
    fn from(endpoint: AgentThrottleEndpoint) -> Self {
        Self {
            rule_id: endpoint.profile.id,
            workspace_id: endpoint.profile.workspace_id,
            url: endpoint.url.to_string(),
            method: endpoint.method,
            enabled: true,
            latency_ms: endpoint.profile.latency_ms,
            upload_kbps: endpoint.profile.upload_kbps,
            download_kbps: endpoint.profile.download_kbps,
            packet_loss_percent: endpoint.profile.packet_loss_ratio,
            expires_at: endpoint.expires_at.to_rfc3339(),
        }
    }
}

pub(crate) fn require_workspace(state: &AppState, workspace_id: &str) -> Result<(), ControlError> {
    if state.read_workspace_manager().load(workspace_id).is_none() {
        return Err(ControlError::new("NOT_FOUND", "Workspace was not found."));
    }
    Ok(())
}

pub(crate) fn get_throttle_status(
    state: &AppState,
    params: ThrottleStatusParams,
) -> Result<Value, ControlError> {
    let workspace_id = params
        .workspace_id
        .or_else(|| state.read_status().active_workspace_id)
        .ok_or_else(|| {
            ControlError::new("NOT_FOUND", "No workspace is active. Pass a workspaceId.")
        })?;
    require_workspace(state, &workspace_id)?;

    let profiles = workspace_throttle_profiles(state, &workspace_id);
    let active_profile_id = profiles
        .iter()
        .find(|profile| profile.enabled)
        .map(|profile| &profile.id);
    let profile_values = profiles
        .iter()
        .map(|profile| {
            json!({
                "id": profile.id,
                "name": profile.name,
                "preset": profile.preset,
                "latencyMs": profile.latency_ms,
                "uploadKbps": profile.upload_kbps,
                "downloadKbps": profile.download_kbps,
                "packetLossPercent": profile.packet_loss_ratio,
            })
        })
        .collect::<Vec<_>>();
    let endpoints = list_endpoints(state, &workspace_id);
    Ok(json!({
        "workspaceId": workspace_id,
        "activeProfileId": active_profile_id,
        "profiles": profile_values,
        "agentEndpoints": endpoints,
    }))
}

pub(crate) fn list_endpoints(
    state: &AppState,
    workspace_id: &str,
) -> Vec<AgentThrottleEndpointInfo> {
    state
        .read_throttle_manager()
        .list_agent_endpoints(workspace_id)
        .into_iter()
        .map(AgentThrottleEndpointInfo::from)
        .collect()
}

pub(crate) fn validate_endpoint_url(url: &str) -> Result<Url, ControlError> {
    Url::parse(url)
        .ok()
        .filter(|url| url.has_host())
        .ok_or_else(|| {
            ControlError::new(
                "INVALID_ARGUMENT",
                "url must have a valid hostname and port.",
            )
        })
}

pub(crate) fn set_throttle_endpoint(
    state: Arc<AppState>,
    params: SetThrottleEndpointParams,
) -> Result<Value, ControlError> {
    require_workspace(&state, &params.workspace_id)?;
    let url = validate_endpoint_url(&params.url)?;
    let method = params.method.map(|method| method.to_ascii_uppercase());
    let manager = state.read_throttle_manager();
    let Some(settings) = params.settings else {
        manager.remove_agent_endpoint(&params.workspace_id, &url, method.as_deref());
        return Ok(json!({
            "workspaceId": params.workspace_id,
            "url": url.as_str(),
            "method": method,
            "enabled": false,
        }));
    };

    let profile = ThrottleProfileData {
        id: format!("agent-throttle-{}", uuid::Uuid::new_v4().simple()),
        workspace_id: params.workspace_id,
        name: "Agent endpoint throttling".into(),
        note: None,
        enabled: true,
        preset: false,
        latency_ms: settings.latency_ms,
        upload_kbps: settings.upload_kbps,
        download_kbps: settings.download_kbps,
        packet_loss_ratio: settings.packet_loss_percent,
    };
    let endpoint = AgentThrottleEndpoint::new(url, method, profile, settings.ttl_seconds);
    let result = json!(AgentThrottleEndpointInfo::from(endpoint.clone()));
    if !manager.set_agent_endpoint(endpoint) {
        return Err(ControlError::new(
            "RULE_LIMIT_EXCEEDED",
            "Disable an existing Agent endpoint throttle rule before adding another.",
        ));
    }
    Ok(result)
}
