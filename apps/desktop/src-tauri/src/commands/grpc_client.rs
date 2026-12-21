//! Desktop commands for the local interactive gRPC request workbench.
//!
//! Calls are direct (they do not traverse the capture proxy or rewrite rules)
//! and are intentionally not persisted into Sessions, MCP or exports.

use super::common::*;
use super::protobuf::parse_stored_descriptor;
use aiproxy_proxy_core::grpc_client::{
    GrpcClientError, GrpcClientEvent, GrpcClientStartConfig, GrpcClientStarted,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcClientMetadataInput {
    name: String,
    value: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartGrpcClientCallInput {
    call_id: String,
    url: String,
    method_path: String,
    descriptor_set_id: String,
    #[serde(default)]
    metadata: Vec<GrpcClientMetadataInput>,
    initial_message_json: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendGrpcClientMessageInput {
    call_id: String,
    message_json: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcClientCallInput {
    call_id: String,
}

pub const GRPC_CLIENT_EVENT_NAME: &str = "grpc-client-event";

fn grpc_client_error_to_app_error(error: GrpcClientError) -> String {
    let mut details = serde_json::Map::new();
    if let GrpcClientError::Protobuf(protobuf) = &error
        && let Some(offset) = protobuf.offset
    {
        details.insert("offset".into(), serde_json::json!(offset));
    }
    app_error_with_details(error.code(), &error.to_string(), details.into())
}

fn checked_call_id(raw: &str) -> Result<String, String> {
    let id = raw.trim();
    if id.is_empty() {
        return Err(app_error(ERR_INVALID_INPUT, "callId must not be empty."));
    }
    Ok(id.to_string())
}

#[tauri::command]
pub async fn start_grpc_client_call(
    input: StartGrpcClientCallInput,
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<GrpcClientStarted, String> {
    let call_id = checked_call_id(&input.call_id)?;
    let descriptor_set_id = input.descriptor_set_id.trim().to_string();
    if descriptor_set_id.is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "descriptorSetId must not be empty.",
        ));
    }
    // Reserve before the first await. A protocol switch can then cancel the
    // call while this command is queued, reading SQLite, or parsing the set.
    let reservation = state
        .grpc_client_calls()
        .reserve(&call_id)
        .map_err(grpc_client_error_to_app_error)?;
    let state_handle = Arc::clone(state.inner());
    run_blocking_command("start_grpc_client_call", move || {
        reservation
            .ensure_pending()
            .map_err(grpc_client_error_to_app_error)?;
        let descriptor = {
            let conn = state_handle.lock_db_for_ipc()?;
            aiproxy_db::protobuf::get_descriptor_set(&conn, &descriptor_set_id)
                .map_err(|error| app_error(ERR_INTERNAL, format!("load descriptor: {error}")))?
        }
        .ok_or_else(|| {
            app_error_with_details(
                "PROTOBUF_DESCRIPTOR_NOT_FOUND",
                "The selected descriptor set no longer exists.",
                serde_json::json!({ "descriptorSetId": descriptor_set_id }),
            )
        })?;
        reservation
            .ensure_pending()
            .map_err(grpc_client_error_to_app_error)?;
        let descriptors = Arc::new(parse_stored_descriptor(&descriptor)?);
        let config = GrpcClientStartConfig {
            call_id,
            url: input.url,
            method_path: input.method_path,
            descriptors,
            metadata: input
                .metadata
                .into_iter()
                .map(|entry| (entry.name, entry.value))
                .collect(),
            initial_message_json: input.initial_message_json,
        };
        reservation
            .start(config, move |event: GrpcClientEvent| {
                let _ = app.emit(GRPC_CLIENT_EVENT_NAME, event);
            })
            .map_err(grpc_client_error_to_app_error)
    })
    .await
}

#[tauri::command]
pub async fn send_grpc_client_message(
    input: SendGrpcClientMessageInput,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    let call_id = checked_call_id(&input.call_id)?;
    let manager = state.grpc_client_calls().clone();
    manager
        .send_message(&call_id, &input.message_json)
        .await
        .map_err(grpc_client_error_to_app_error)
}

#[tauri::command]
pub async fn half_close_grpc_client_call(
    input: GrpcClientCallInput,
    state: State<'_, Arc<AppState>>,
) -> Result<bool, String> {
    let call_id = checked_call_id(&input.call_id)?;
    state
        .grpc_client_calls()
        .half_close(&call_id)
        .map_err(grpc_client_error_to_app_error)
}

#[tauri::command]
pub async fn cancel_grpc_client_call(
    input: GrpcClientCallInput,
    state: State<'_, Arc<AppState>>,
) -> Result<bool, String> {
    let call_id = checked_call_id(&input.call_id)?;
    Ok(state.grpc_client_calls().cancel(&call_id))
}
