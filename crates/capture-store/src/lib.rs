//! Shared conversion and persistence for captured proxy sessions.

use aiproxy_db::body_store::{BodyStore, BODY_FILE_THRESHOLD};
use aiproxy_db::sessions::{SessionDetailRow, SessionSummaryRow, WsMessageRow};
use aiproxy_proxy_core::{
    ws::WsMessageData, ProxyBodyReference, ProxySessionDetail, ProxySessionSummary,
};

pub fn ws_message_to_row(msg: &WsMessageData) -> WsMessageRow {
    WsMessageRow {
        id: msg.id.clone(),
        session_id: msg.session_id.clone(),
        direction: msg.direction.clone(),
        timestamp: msg.timestamp.clone(),
        opcode: msg.opcode.clone(),
        payload_text: msg.payload_text.clone(),
        payload_size: msg.payload_size,
        fin: msg.fin,
        truncated: msg.truncated,
    }
}

fn body_to_json(body: &Option<ProxyBodyReference>, body_store: &BodyStore) -> Option<String> {
    body.as_ref().map(|b| {
        let mut body_json = serde_json::json!({
            "size_bytes": b.size_bytes,
            "truncated": b.truncated,
        });
        if let Some(ref mime) = b.mime_type {
            body_json["mime_type"] = serde_json::Value::String(mime.clone());
        }
        if let Some(ref enc) = b.encoding {
            body_json["encoding"] = serde_json::Value::String(enc.clone());
        }
        if let Some(file_path) = b.file_path() {
            if let Some(relative_path) =
                body_store.relative_body_path(std::path::Path::new(file_path))
            {
                body_json["file_path"] = serde_json::Value::String(relative_path);
            }
        } else {
            if let Some(text) = b.inline_text() {
                body_json["inline_text"] = serde_json::Value::String(text);
            }
            if let Some(b64) = b.base64_text() {
                body_json["base64_text"] = serde_json::Value::String(b64);
            }
        }
        body_json.to_string()
    })
}

pub fn proxy_summary_to_row(summary: &ProxySessionSummary) -> SessionSummaryRow {
    SessionSummaryRow {
        id: summary.id.clone(),
        method: summary.method.clone(),
        host: summary.host.clone(),
        path: summary.path.clone(),
        protocol: summary.protocol.clone(),
        scheme: summary.scheme.clone(),
        http_version: summary.http_version.clone(),
        transport_protocol: summary.transport_protocol.clone(),
        application_protocol: summary.application_protocol.clone(),
        started_at: summary.started_at.clone(),
        finished_at: summary.finished_at.clone(),
        duration_ms: summary.duration_ms,
        size_bytes: summary.size_bytes,
        status_code: summary.status_code,
        url: summary.url.clone(),
        response_mime_type: summary.response_mime_type.clone(),
        failure_origin: summary
            .failure
            .as_ref()
            .map(|failure| failure.origin.clone()),
        failure_kind: summary.failure.as_ref().map(|failure| failure.kind.clone()),
        failure_message: summary
            .failure
            .as_ref()
            .map(|failure| failure.message.clone()),
    }
}

pub fn proxy_detail_to_row(
    detail: &ProxySessionDetail,
    body_store: &BodyStore,
) -> SessionDetailRow {
    let mut timing_json = detail.timing.as_ref().map(|t| {
        let mut v = serde_json::json!({});
        if let Some(ms) = t.connect_ms {
            v["connect_ms"] = serde_json::json!(ms);
        }
        if let Some(reused) = t.connection_reused {
            v["connection_reused"] = serde_json::json!(reused);
        }
        if let Some(ms) = t.connection_wait_ms {
            v["connection_wait_ms"] = serde_json::json!(ms);
        }
        if let Some(ms) = t.dns_ms {
            v["dns_ms"] = serde_json::json!(ms);
        }
        if let Some(ms) = t.request_send_ms {
            v["request_send_ms"] = serde_json::json!(ms);
        }
        if let Some(ms) = t.response_read_ms {
            v["response_read_ms"] = serde_json::json!(ms);
        }
        if let Some(ms) = t.tls_ms {
            v["tls_ms"] = serde_json::json!(ms);
        }
        if let Some(ms) = t.total_ms {
            v["total_ms"] = serde_json::json!(ms);
        }
        if let Some(ms) = t.waiting_ms {
            v["waiting_ms"] = serde_json::json!(ms);
        }
        if let Some(ref source) = detail.timing_source {
            v["timing_source"] = serde_json::json!(source);
        }
        v.to_string()
    });
    if timing_json.is_none() {
        if let Some(ref source) = detail.timing_source {
            timing_json = Some(serde_json::json!({ "timing_source": source }).to_string());
        }
    }

    SessionDetailRow {
        id: format!("{}-detail", detail.id),
        session_summary_id: detail.id.clone(),
        query_params: serde_json::to_string(&detail.query_params).unwrap_or_else(|_| "[]".into()),
        cookies: serde_json::to_string(&detail.cookies).unwrap_or_else(|_| "[]".into()),
        request_headers: serde_json::to_string(&detail.request_headers)
            .unwrap_or_else(|_| "[]".into()),
        response_headers: serde_json::to_string(&detail.response_headers)
            .unwrap_or_else(|_| "[]".into()),
        raw_request: detail.raw_request_head.clone(),
        raw_response: detail.raw_response_head.clone(),
        client_address: detail.client_address.clone(),
        server_ip: detail.server_ip.clone(),
        tls_cipher_suite: detail.tls_cipher_suite.clone(),
        tls_protocol: detail.tls_protocol.clone(),
        request_body_ref: body_to_json(&detail.request_body, body_store),
        response_body_ref: body_to_json(&detail.response_body, body_store),
        timing: timing_json,
        trailers: detail
            .trailers
            .as_ref()
            .map(|t| serde_json::to_string(t).unwrap_or_else(|_| "[]".into())),
        h2_stream_id: detail.h2_stream_id,
        via_upstream_proxy: detail.via_upstream_proxy,
        failure_message: detail
            .failure
            .as_ref()
            .map(|failure| failure.message.clone()),
    }
}

pub fn spill_session_bodies_to_disk(
    detail: &mut ProxySessionDetail,
    body_store: &BodyStore,
) -> Result<(), String> {
    spill_body_reference_to_disk(&detail.id, "request", &mut detail.request_body, body_store)?;
    spill_body_reference_to_disk(
        &detail.id,
        "response",
        &mut detail.response_body,
        body_store,
    )?;
    Ok(())
}

fn spill_body_reference_to_disk(
    session_id: &str,
    kind: &str,
    body: &mut Option<ProxyBodyReference>,
    body_store: &BodyStore,
) -> Result<(), String> {
    let Some(body) = body.as_mut() else {
        return Ok(());
    };

    if body.file_path().is_some() || body.size_bytes < BODY_FILE_THRESHOLD {
        return Ok(());
    }

    let Some(bytes) = body.in_memory_bytes() else {
        return Ok(());
    };

    let relative_path = body_store
        .write_body(session_id, kind, bytes)
        .map_err(|e| e.to_string())?;
    let full_path = body_store.resolve_body_path(&relative_path);
    body.replace_with_file_path(full_path.to_string_lossy().into_owned());
    Ok(())
}
