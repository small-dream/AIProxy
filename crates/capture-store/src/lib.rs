//! Shared conversion and persistence for captured proxy sessions.

use aiproxy_db::body_store::{BodyStore, BODY_FILE_THRESHOLD};
use aiproxy_db::rules::{MapRunRow, RewriteRunEntryRow, RewriteRunRow};
use aiproxy_db::sessions::{SessionDetailRow, SessionSummaryRow, WsMessageRow};
use aiproxy_proxy_core::{
    ws::WsMessageData, BodyCaptureState, BodyLayerSource, MapTrace, ProxyBodyReference,
    ProxySessionDetail, ProxySessionSummary, RewriteTrace,
};

pub fn rewrite_traces_to_rows(
    session_id: &str,
    workspace_id: &str,
    created_at: &str,
    traces: &[RewriteTrace],
) -> (Vec<RewriteRunRow>, Vec<RewriteRunEntryRow>) {
    let runs: Vec<RewriteRunRow> = traces
        .iter()
        .enumerate()
        .map(|(index, trace)| RewriteRunRow {
            id: format!("{session_id}-rewrite-run-{index}"),
            session_id: session_id.to_string(),
            rule_id: trace.rule_id.clone(),
            rule_name: trace.rule_name.clone(),
            workspace_id: workspace_id.to_string(),
            rewrite_type: trace.rewrite_type.clone(),
            stage: trace.stage.clone(),
            outcome: trace.outcome.clone(),
            duration_ms: trace.duration_ms,
            created_at: created_at.to_string(),
        })
        .collect();

    let entries: Vec<RewriteRunEntryRow> = traces
        .iter()
        .enumerate()
        .flat_map(|(run_index, trace)| {
            trace
                .entries
                .iter()
                .enumerate()
                .map(move |(entry_index, entry)| RewriteRunEntryRow {
                    id: format!("{session_id}-rewrite-run-{run_index}-entry-{entry_index}"),
                    run_id: format!("{session_id}-rewrite-run-{run_index}"),
                    kind: entry.kind.clone(),
                    key: entry.key.clone(),
                    before_value: entry.before.clone(),
                    after_value: entry.after.clone(),
                    message: entry.message.clone(),
                    seq: entry.sequence,
                })
        })
        .collect();
    (runs, entries)
}

pub fn map_traces_to_rows(
    session_id: &str,
    workspace_id: &str,
    created_at: &str,
    traces: &[MapTrace],
) -> Vec<MapRunRow> {
    traces
        .iter()
        .enumerate()
        .map(|(index, trace)| MapRunRow {
            id: format!("{session_id}-map-run-{index}"),
            session_id: session_id.to_string(),
            workspace_id: workspace_id.to_string(),
            rule_id: trace.rule_id.clone(),
            rule_name: trace.rule_name.clone(),
            mode: trace.mode.clone(),
            outcome: trace.outcome.clone(),
            source_pattern: trace.source_pattern.clone(),
            target_value: trace.target_value.clone(),
            original_url: trace.original_url.clone(),
            mapped_url: trace.mapped_url.clone(),
            local_path: trace.local_path.clone(),
            duration_ms: trace.duration_ms,
            sequence: index as u32,
            created_at: created_at.to_string(),
        })
        .collect()
}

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
        if let Some(source) = b.body_layer_source {
            let label = match source {
                BodyLayerSource::Decoded => "decoded",
                BodyLayerSource::Identity => "identity",
                BodyLayerSource::Undecoded => "undecoded",
                BodyLayerSource::Unknown => "unknown",
            };
            body_json["body_layer_source"] = serde_json::Value::String(label.to_string());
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

/// Whether the detail carries a terminal marker. Pending rows are created with
/// `finished_at` already set to their start time, so `finished_at` alone is not
/// evidence of completion; the same `status_code != 0 || failure` predicate as
/// the `session_completions` trigger is used here.
fn is_terminal_detail(detail: &ProxySessionDetail) -> bool {
    detail.summary.status_code != 0 || detail.summary.failure.is_some() || detail.failure.is_some()
}

/// Resolve the persisted body-capture state for one direction.
///
/// - an attached body reference always means `present`;
/// - an explicit marker (notably `dropped` written before capture-budget
///   degradation cleared the reference) wins when no reference remains;
/// - a terminal detail with no reference and no explicit marker proves the
///   direction was empty;
/// - a pending detail without a marker stays `None` (not yet known), and a
///   legacy/manually built detail keeps its explicit value.
fn persisted_body_state(
    detail: &ProxySessionDetail,
    body: &Option<ProxyBodyReference>,
    explicit: Option<BodyCaptureState>,
) -> Option<BodyCaptureState> {
    if body.is_some() {
        return Some(BodyCaptureState::Present);
    }
    match explicit {
        Some(state) => Some(state),
        None if is_terminal_detail(detail) => Some(BodyCaptureState::Empty),
        None => None,
    }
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
    if timing_json.is_none()
        && let Some(ref source) = detail.timing_source
    {
        timing_json = Some(serde_json::json!({ "timing_source": source }).to_string());
    }

    let request_body_state =
        persisted_body_state(detail, &detail.request_body, detail.request_body_state)
            .map(|state| state.as_str().to_string());
    let response_body_state =
        persisted_body_state(detail, &detail.response_body, detail.response_body_state)
            .map(|state| state.as_str().to_string());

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
        request_body_state,
        response_body_state,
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

#[cfg(test)]
mod tests {
    use super::*;
    use aiproxy_db::connection::open_in_memory;
    use aiproxy_db::sessions::{load_session_detail, upsert_session};
    use aiproxy_proxy_core::{ProxyHeaderEntry, ProxyTimingBreakdown, SessionFailure};
    use serde_json::Value;

    fn store() -> BodyStore {
        BodyStore::new(std::env::temp_dir().join("aiproxy-capture-store-unit-tests"))
    }

    fn summary(id: &str, status_code: u16, failure: Option<SessionFailure>) -> ProxySessionSummary {
        ProxySessionSummary {
            id: id.to_string(),
            method: "POST".to_string(),
            host: "grpc.example.com".to_string(),
            path: "/test.Sample/Unary".to_string(),
            protocol: "HTTP/2".to_string(),
            scheme: "https".to_string(),
            http_version: "2".to_string(),
            transport_protocol: "tcp".to_string(),
            application_protocol: "grpc".to_string(),
            // Pending rows also carry a non-empty finished_at (their start
            // time), so persistence state must not key off it.
            started_at: "2026-12-20T10:00:00Z".to_string(),
            finished_at: "2026-12-20T10:00:00Z".to_string(),
            duration_ms: 100,
            size_bytes: 10,
            status_code,
            url: "https://grpc.example.com/test.Sample/Unary".to_string(),
            response_mime_type: Some("application/grpc".to_string()),
            failure,
        }
    }

    fn body(source: Option<BodyLayerSource>) -> ProxyBodyReference {
        ProxyBodyReference::from_decoded_bytes(
            b"hello body".to_vec(),
            Some("text/plain".to_string()),
            10,
            false,
            true,
            source,
        )
    }

    fn detail(id: &str, summary: ProxySessionSummary) -> ProxySessionDetail {
        ProxySessionDetail {
            client_address: None,
            cookies: Vec::new(),
            id: id.to_string(),
            query_params: Vec::new(),
            raw_request_head: None,
            raw_response_head: None,
            request_body: None,
            request_body_state: None,
            request_headers: Vec::new(),
            response_body: None,
            response_body_state: None,
            response_headers: Vec::new(),
            map_traces: Vec::new(),
            rewrite_traces: Vec::new(),
            server_ip: None,
            tls_cipher_suite: None,
            tls_protocol: None,
            summary,
            script_traces: Vec::new(),
            throttle_traces: Vec::new(),
            timing: Some(ProxyTimingBreakdown {
                connect_ms: None,
                connection_reused: None,
                connection_wait_ms: None,
                dns_ms: None,
                request_send_ms: None,
                response_read_ms: None,
                tls_ms: None,
                total_ms: Some(100),
                waiting_ms: None,
            }),
            timing_source: Some("proxy".to_string()),
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
            failure: None,
        }
    }

    fn json(value: &Option<String>) -> Value {
        serde_json::from_str(value.as_deref().expect("body ref JSON present"))
            .expect("body ref JSON parses")
    }

    #[test]
    fn body_to_json_records_body_layer_source_without_changing_existing_fields() {
        for (source, label) in [
            (BodyLayerSource::Decoded, "decoded"),
            (BodyLayerSource::Identity, "identity"),
            (BodyLayerSource::Undecoded, "undecoded"),
            (BodyLayerSource::Unknown, "unknown"),
        ] {
            let value = json(&body_to_json(&Some(body(Some(source))), &store()));
            assert_eq!(value["body_layer_source"], label);
            assert_eq!(value["inline_text"], "hello body");
            assert_eq!(value["base64_text"], "aGVsbG8gYm9keQ==");
            assert_eq!(value["mime_type"], "text/plain");
            assert_eq!(value["encoding"], "utf-8");
            assert_eq!(value["size_bytes"], 10);
            assert_eq!(value["truncated"], false);
        }

        // Legacy references without provenance keep their old JSON shape (the
        // optional key is omitted, never serialized as null or unknown).
        let legacy = json(&body_to_json(&Some(body(None)), &store()));
        assert!(legacy.get("body_layer_source").is_none());
        assert_eq!(legacy["inline_text"], "hello body");
        assert_eq!(legacy["size_bytes"], 10);
    }

    #[test]
    fn proxy_detail_to_row_persists_states_for_pending_and_terminal_details() {
        let store = store();

        // Pending: a request body is present, the response direction is simply
        // not known yet and must stay NULL (not "empty").
        let mut pending = detail("pending-1", summary("pending-1", 0, None));
        pending.request_body = Some(body(Some(BodyLayerSource::Identity)));
        let row = proxy_detail_to_row(&pending, &store);
        assert_eq!(row.request_body_state.as_deref(), Some("present"));
        assert_eq!(row.response_body_state, None);
        assert_eq!(json(&row.request_body_ref)["body_layer_source"], "identity");

        let pending_no_bodies = detail("pending-2", summary("pending-2", 0, None));
        let row = proxy_detail_to_row(&pending_no_bodies, &store);
        assert_eq!(row.request_body_state, None);
        assert_eq!(row.response_body_state, None);
        assert!(row.request_body_ref.is_none());
        assert!(row.response_body_ref.is_none());

        // Terminal 200: missing body reference with no marker proves empty;
        // an attached reference is present and carries its provenance.
        let mut terminal = detail("terminal-1", summary("terminal-1", 200, None));
        terminal.response_body = Some(body(Some(BodyLayerSource::Undecoded)));
        let row = proxy_detail_to_row(&terminal, &store);
        assert_eq!(row.request_body_state.as_deref(), Some("empty"));
        assert_eq!(row.response_body_state.as_deref(), Some("present"));
        assert_eq!(
            json(&row.response_body_ref)["body_layer_source"],
            "undecoded"
        );

        // Status 0 with a terminal failure is still terminal: both directions
        // without references are confirmed empty.
        let failure = SessionFailure::proxy("connect_failed", "upstream refused");
        let failed = detail("failed-1", summary("failed-1", 0, Some(failure.clone())));
        let row = proxy_detail_to_row(&failed, &store);
        assert_eq!(row.request_body_state.as_deref(), Some("empty"));
        assert_eq!(row.response_body_state.as_deref(), Some("empty"));

        // Budget degradation: explicit dropped markers survive even though the
        // body references were cleared.
        let mut dropped = detail("dropped-1", summary("dropped-1", 200, None));
        dropped.request_body_state = Some(BodyCaptureState::Dropped);
        dropped.response_body_state = Some(BodyCaptureState::Dropped);
        let row = proxy_detail_to_row(&dropped, &store);
        assert_eq!(row.request_body_state.as_deref(), Some("dropped"));
        assert_eq!(row.response_body_state.as_deref(), Some("dropped"));
        assert!(row.request_body_ref.is_none());
        assert!(row.response_body_ref.is_none());

        // Explicit markers on a pending detail are preserved too.
        let mut pending_dropped = detail("pending-3", summary("pending-3", 0, None));
        pending_dropped.request_body_state = Some(BodyCaptureState::Dropped);
        pending_dropped.response_body_state = Some(BodyCaptureState::Empty);
        let row = proxy_detail_to_row(&pending_dropped, &store);
        assert_eq!(row.request_body_state.as_deref(), Some("dropped"));
        assert_eq!(row.response_body_state.as_deref(), Some("empty"));

        // A body reference always means present, even if a stale marker says
        // otherwise.
        let mut stale = detail("stale-1", summary("stale-1", 200, None));
        stale.response_body = Some(body(Some(BodyLayerSource::Decoded)));
        stale.response_body_state = Some(BodyCaptureState::Dropped);
        let row = proxy_detail_to_row(&stale, &store);
        assert_eq!(row.response_body_state.as_deref(), Some("present"));
    }

    #[test]
    fn body_metadata_round_trips_through_session_detail_columns() {
        let conn = open_in_memory().expect("open in-memory database");
        let store = store();
        let mut terminal = detail("round-trip", summary("round-trip", 200, None));
        terminal.request_body = Some(body(Some(BodyLayerSource::Decoded)));
        terminal.response_body = Some(body(Some(BodyLayerSource::Unknown)));

        let summary_row = proxy_summary_to_row(&terminal.summary);
        let detail_row = proxy_detail_to_row(&terminal, &store);
        upsert_session(&conn, &summary_row, &detail_row).expect("persist session");

        let loaded = load_session_detail(&conn, "round-trip")
            .expect("load session detail")
            .expect("session detail exists");
        assert_eq!(loaded.request_body_state.as_deref(), Some("present"));
        assert_eq!(loaded.response_body_state.as_deref(), Some("present"));
        assert_eq!(
            json(&loaded.request_body_ref)["body_layer_source"],
            "decoded"
        );
        assert_eq!(
            json(&loaded.response_body_ref)["body_layer_source"],
            "unknown"
        );

        // Re-persisting a degraded terminal replaces the states with dropped
        // and clears the body JSON.
        let mut degraded = detail("round-trip", summary("round-trip", 200, None));
        degraded.request_body_state = Some(BodyCaptureState::Dropped);
        degraded.response_body_state = Some(BodyCaptureState::Dropped);
        upsert_session(&conn, &summary_row, &proxy_detail_to_row(&degraded, &store))
            .expect("persist degraded session");
        let loaded = load_session_detail(&conn, "round-trip")
            .expect("load degraded detail")
            .expect("degraded detail exists");
        assert_eq!(loaded.request_body_state.as_deref(), Some("dropped"));
        assert_eq!(loaded.response_body_state.as_deref(), Some("dropped"));
        assert!(loaded.request_body_ref.is_none());
        assert!(loaded.response_body_ref.is_none());
    }

    #[test]
    fn proxy_summary_to_row_keeps_failure_and_identity() {
        let failure = SessionFailure::proxy("connect_failed", "upstream refused");
        let source = summary("summary-1", 0, Some(failure));
        let row = proxy_summary_to_row(&source);
        assert_eq!(row.id, "summary-1");
        assert_eq!(row.status_code, 0);
        assert_eq!(row.failure_origin.as_deref(), Some("proxy"));
        assert_eq!(row.failure_kind.as_deref(), Some("connect_failed"));
        assert_eq!(row.failure_message.as_deref(), Some("upstream refused"));
        // Round trip keeps the header/cookie JSON shape untouched.
        let terminal = detail("summary-1", source);
        let detail_row = proxy_detail_to_row(&terminal, &store());
        assert_eq!(
            serde_json::from_str::<Value>(&detail_row.request_headers).unwrap(),
            serde_json::json!([])
        );
        assert_eq!(
            serde_json::from_str::<Vec<ProxyHeaderEntry>>(&detail_row.response_headers)
                .unwrap()
                .len(),
            0
        );
    }
}
