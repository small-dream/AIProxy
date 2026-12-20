//! Read-only, local inspection of an active RPC. The completed-session commands
//! and their binding, export and MCP guarantees are intentionally independent.

use super::*;
use aiproxy_protobuf::{BodyLayerSource, FrameKind, ProtobufFrame, MAX_CONCURRENT_DECODES};
use aiproxy_proxy_core::{LiveGrpcMessage, LiveGrpcSnapshot};
use std::fmt::Write;

const HEX_BYTES: usize = 1024;
const PREVIEW_BYTES: usize = 256 * 1024;
static PREVIEWS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_CONCURRENT_DECODES);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListLiveGrpcFramesInput {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetLiveGrpcFrameInput {
    session_id: String,
    sequence: u64,
    #[serde(default)]
    allow_unconfirmed_preview: bool,
    descriptor_set_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveGrpcFrameDetail {
    hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<LiveGrpcPreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveGrpcPreview {
    message_type: String,
    descriptor_set_id: String,
    frame: ProtobufFrame,
    partial: bool,
}

#[tauri::command]
pub async fn list_live_grpc_frames(
    input: ListLiveGrpcFramesInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<LiveGrpcSnapshot>, String> {
    let id = input.session_id.trim();
    if id.is_empty() {
        return Err(app_error(ERR_INVALID_INPUT, "sessionId must not be empty."));
    }
    Ok(state
        .live_grpc_for_session(id)
        .and_then(|store| store.snapshot(id)))
}

#[tauri::command]
pub async fn get_live_grpc_frame(
    input: GetLiveGrpcFrameInput,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<LiveGrpcFrameDetail>, String> {
    if input.session_id.trim().is_empty() || input.sequence == 0 {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "Expected a sessionId and a positive sequence.",
        ));
    }
    let permit = if input.allow_unconfirmed_preview {
        Some(
            PREVIEWS
                .acquire()
                .await
                .map_err(|_| app_error(ERR_INTERNAL, "The gRPC preview queue is closed."))?,
        )
    } else {
        None
    };
    let state = Arc::clone(state.inner());
    run_blocking_command("get_live_grpc_frame", move || {
        let _permit = permit;
        let id = input.session_id.trim();
        let Some(message) = state
            .live_grpc_for_session(id)
            .and_then(|store| store.message(id, input.sequence))
        else {
            return Ok(None);
        };
        frame_detail(
            &state,
            &message,
            input.allow_unconfirmed_preview,
            input.descriptor_set_id.as_deref(),
        )
        .map(Some)
    })
    .await
}

pub(super) fn frame_detail(
    state: &AppState,
    message: &LiveGrpcMessage,
    preview: bool,
    descriptor_id: Option<&str>,
) -> Result<LiveGrpcFrameDetail, String> {
    let mut hex = String::with_capacity(message.payload.len().min(HEX_BYTES) * 2);
    for byte in message.payload.iter().take(HEX_BYTES) {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    let mut detail = LiveGrpcFrameDetail {
        hex,
        preview: None,
        preview_error: None,
    };
    if !preview || message.info.kind != FrameKind::Data {
        return Ok(detail);
    }

    let descriptor_id = descriptor_id.map(str::trim).filter(|id| !id.is_empty());
    let rows = {
        let conn = state.lock_db_for_ipc()?;
        if let Some(id) = descriptor_id {
            aiproxy_db::protobuf::get_descriptor_set(&conn, id)
                .map_err(|error| db_error("load protobuf descriptor set", error))?
                .into_iter()
                .collect()
        } else {
            aiproxy_db::protobuf::list_descriptor_sets(&conn)
                .map_err(|error| db_error("list protobuf descriptor sets", error))?
        }
    };

    match preview_message(&rows, message, descriptor_id) {
        Ok(preview) => detail.preview = Some(preview),
        Err(error) => {
            // Keep Hex usable when type selection fails. Never include
            // descriptor contents, RPC path or raw bytes in diagnostics.
            let failure: serde_json::Value = serde_json::from_str(&error)
                .map_err(|_| app_error(ERR_INTERNAL, "Invalid gRPC preview error."))?;
            detail.preview_error = Some(failure["code"].as_str().unwrap_or(ERR_INTERNAL).into());
        }
    }
    Ok(detail)
}

fn preview_message(
    rows: &[DescriptorSetRow],
    message: &LiveGrpcMessage,
    descriptor_id: Option<&str>,
) -> Result<LiveGrpcPreview, String> {
    let part = match message.info.part {
        Direction::Request => "request",
        Direction::Response => "response",
    };
    let candidate = resolve_candidate_descriptor(
        rows,
        Some(&message.rpc_path),
        descriptor_id,
        None,
        None,
        part,
    )?;

    // The live framer already removed Web Text encoding. A single DATA
    // envelope lets the shared decoder apply gzip, limits and redaction once.
    // Do not infer RPC termination from this isolated message.
    let mut body = Vec::with_capacity(5 + message.payload.len());
    body.push(u8::from(message.info.compressed));
    body.extend_from_slice(&(message.payload.len() as u32).to_be_bytes());
    body.extend_from_slice(&message.payload);
    let metadata = InputMetadata {
        mime_type: Some("application/grpc".into()),
        headers: vec![Header {
            name: "grpc-encoding".into(),
            value: message.grpc_encoding.into(),
        }],
        body_layer_source: Some(BodyLayerSource::Identity),
        ..Default::default()
    };
    let mut request = DecodeRequest::new(
        message.info.part,
        metadata,
        Some(&body),
        Some(&candidate.parsed),
    );
    request.rpc_path = Some(&message.rpc_path);
    request.requested_descriptor_set_id = Some(&candidate.descriptor_set_id);
    request.requested_message_type = Some(&candidate.message_type);
    request.allow_unconfirmed_preview = true;
    request.projection_mode = ProjectionMode::RedactedText;
    request.output_budget_bytes = Some(PREVIEW_BYTES);
    let mut result =
        decode_protobuf(&request, &SensitiveKeyRedactor).map_err(protobuf_error_to_app_error)?;
    let mut frame = result.frames.pop().ok_or_else(|| {
        app_error(
            ProtobufErrorCode::OutputLimit.as_str(),
            "Live preview exceeds the output limit.",
        )
    })?;
    frame.index = message.info.index;
    frame.offset = message.info.offset;
    // The shared decoder saw a synthetic single-frame body starting at zero.
    // Translate any frame-relative / payload-relative error position back to
    // the original direction's decoded transport layer before returning it.
    if let Some(error) = frame.error.as_mut()
        && let Some(offset) = error.offset.as_mut()
    {
        *offset = offset.saturating_add(message.info.offset);
    }
    Ok(LiveGrpcPreview {
        message_type: candidate.message_type,
        descriptor_set_id: candidate.descriptor_set_id,
        frame,
        partial: result.partial,
    })
}
