use aiproxy_proxy_core::{EncryptedTunnelSummary, ProxySessionSummary};
use tauri::Emitter;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionsClearedPayload {
    encrypted_tunnel_cutoff: String,
}

/// Emit a `session-upsert` event to the frontend.
pub(crate) fn emit_session_upsert(handle: &tauri::AppHandle, summary: ProxySessionSummary) {
    let _ = handle.emit("session-upsert", summary);
}

/// Payload of the authoritative `session-completed` signal. It is derived only
/// from a committed `session_completions` row (never from `finished_at` alone),
/// so the frontend can enable Protobuf decoding for this exact sequence.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionCompletedPayload {
    pub session_id: String,
    pub sequence: i64,
}

/// Emit a `session-completed` event to the frontend.
pub(crate) fn emit_session_completed(handle: &tauri::AppHandle, payload: SessionCompletedPayload) {
    let _ = handle.emit("session-completed", payload);
}

/// Emit a `session-remove` event to the frontend for a single session.
pub(crate) fn emit_session_remove(handle: &tauri::AppHandle, session_id: &str) {
    let _ = handle.emit("session-remove", session_id);
}

/// Emit a `sessions-removed` event to the frontend for multiple sessions.
pub(crate) fn emit_sessions_removed(handle: &tauri::AppHandle, ids: Vec<String>) {
    let _ = handle.emit("sessions-removed", ids);
}

/// Emit a `sessions-cleared` event to the frontend.
///
/// The cutoff is measured by the backend at the clear operation itself. The
/// frontend must not substitute its own receipt time, which is later and would
/// hide new tunnels started between the clear and the event reaching the UI.
pub(crate) fn emit_sessions_cleared(handle: &tauri::AppHandle, encrypted_tunnel_cutoff: &str) {
    let _ = handle.emit(
        "sessions-cleared",
        SessionsClearedPayload {
            encrypted_tunnel_cutoff: encrypted_tunnel_cutoff.to_string(),
        },
    );
}

/// Emit a `sessions-restored` event carrying the summaries that are still
/// durable. Sent when a clear mirrored the cache optimistically but the
/// SQLite delete then failed, so the UI list must be rebuilt from the
/// surviving rows instead of staying empty.
pub(crate) fn emit_sessions_restored(
    handle: &tauri::AppHandle,
    summaries: Vec<ProxySessionSummary>,
) {
    let _ = handle.emit("sessions-restored", summaries);
}

/// Emit one blind-relayed tunnel snapshot (`active` / terminal state).
pub(crate) fn emit_encrypted_tunnel_upsert(
    handle: &tauri::AppHandle,
    summary: EncryptedTunnelSummary,
) {
    let _ = handle.emit("encrypted-tunnel-upsert", summary);
}

/// Emit the tunnel ids dropped by the retention cap.
pub(crate) fn emit_encrypted_tunnels_removed(handle: &tauri::AppHandle, ids: Vec<String>) {
    let _ = handle.emit("encrypted-tunnels-removed", ids);
}
