pub(crate) use aiproxy_capture_store::{
    proxy_detail_to_row, proxy_summary_to_row, spill_session_bodies_to_disk,
};
use aiproxy_db::body_store::BodyStore;
use aiproxy_db::rules::{
    BreakpointRuleRow, DnsMappingRow, MapRuleRow, RewriteRuleRow, ScriptRuleRow,
    ThrottleProfileRow, ThrottleRuleRow,
};
use aiproxy_db::sessions::{SessionDetailRow, SessionSummaryRow};
use aiproxy_db::workspaces::WorkspaceRow;
use aiproxy_proxy_core::{
    BreakpointRule, BreakpointStage, CompiledScriptRule, DnsMappingRule, MapRule,
    ProxyBodyReference, ProxyHeaderEntry, ProxySessionDetail, ProxySessionSummary,
    ProxyTimingBreakdown, RewriteRule, RewriteRuleMatch, ScriptEntrypoints, ScriptRule,
    ScriptRuleLanguage, ScriptRuleSourceType, SessionFailure, ThrottleProfileData,
    ThrottleRuleData,
};

use crate::workspace::WorkspaceData;

// ---------------------------------------------------------------------------
// Conversion helpers: DB rows <-> domain types
// ---------------------------------------------------------------------------

pub(crate) fn workspace_row_to_data(row: WorkspaceRow) -> WorkspaceData {
    // The DB column stores tls_verify_hosts as a JSON-encoded string (so it
    // round-trips a list through a TEXT column). The IPC-facing WorkspaceData
    // exposes a Vec<String>, so deserialize here. A malformed/empty column
    // degrades to an empty list rather than poisoning the workspace.
    let tls_verify_hosts: Vec<String> =
        serde_json::from_str(&row.tls_verify_hosts).unwrap_or_default();
    let ssl_blind_hosts: Vec<String> =
        serde_json::from_str(&row.ssl_blind_hosts).unwrap_or_default();
    // The upstream proxy column is an empty string for workspaces that never
    // configured one. A malformed payload degrades to "not configured" (and is
    // logged) rather than poisoning the whole workspace load — the user can
    // re-enter the settings, but losing the workspace would be unrecoverable.
    let upstream_proxy = if row.upstream_proxy.trim().is_empty() {
        None
    } else {
        match serde_json::from_str(&row.upstream_proxy) {
            Ok(settings) => Some(settings),
            Err(error) => {
                tracing::warn!(
                    event = "workspace_upstream_proxy_decode_failed",
                    workspace_id = %row.id,
                    error = %error,
                    "workspace_upstream_proxy_decode_failed"
                );
                None
            }
        }
    };
    // Same empty-string-means-unconfigured convention as the upstream proxy
    // column. `None` here resolves to the built-in defaults at start time, so an
    // existing workspace picks up the recommended exclusions.
    let ssl_proxying = if row.ssl_proxying.trim().is_empty() {
        None
    } else {
        match serde_json::from_str(&row.ssl_proxying) {
            Ok(settings) => Some(settings),
            Err(error) => {
                tracing::warn!(
                    event = "workspace_ssl_proxying_decode_failed",
                    workspace_id = %row.id,
                    error = %error,
                    "workspace_ssl_proxying_decode_failed"
                );
                None
            }
        }
    };
    WorkspaceData {
        id: row.id,
        name: row.name,
        proxy_port: row.proxy_port,
        ssl_enabled: row.ssl_enabled,
        http2_enabled: row.http2_enabled,
        system_proxy_enabled: row.system_proxy_enabled,
        verify_upstream_tls: row.verify_upstream_tls,
        tls_verify_hosts,
        ssl_blind_hosts,
        upstream_proxy,
        ssl_proxying,
        storage_path: row.storage_path,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

pub(crate) fn rewrite_row_to_rule(row: RewriteRuleRow) -> RewriteRule {
    let stored = serde_json::from_str(&row.payload).unwrap_or(serde_json::Value::Null);
    // D2: new rows persist `actions` as a JSON array; legacy rows persist a
    // single action object and rely on the rewrite_type column. The proxy-core
    // runtime expands both shapes via rewrite_actions().
    let actions = stored
        .as_array()
        .filter(|actions| !actions.is_empty())
        .cloned();
    RewriteRule {
        actions: actions.clone(),
        id: row.id,
        enabled: row.enabled,
        name: row.name,
        note: row.note,
        priority: row.priority,
        r#match: RewriteRuleMatch {
            methods: serde_json::from_str(&row.match_methods).unwrap_or_default(),
            stage: row.match_stage,
            url_pattern: row.match_url_pattern,
            match_type: if row.match_type.is_empty() {
                None
            } else {
                Some(row.match_type)
            },
        },
        rewrite_type: row.rewrite_type,
        workspace_id: row.workspace_id,
        payload: if actions.is_some() {
            serde_json::Value::Null
        } else {
            stored
        },
    }
}

pub(crate) fn map_row_to_rule(row: MapRuleRow) -> MapRule {
    MapRule {
        id: row.id,
        enabled: row.enabled,
        mode: row.mode,
        name: row.name,
        note: row.note,
        preserve_path: row.preserve_path,
        preserve_query: row.preserve_query,
        priority: row.priority,
        source_pattern: row.source_pattern,
        target_value: row.target_value,
        match_type: if row.match_type.is_empty() {
            None
        } else {
            Some(row.match_type)
        },
        workspace_id: row.workspace_id,
    }
}

pub(crate) fn throttle_row_to_profile(row: ThrottleProfileRow) -> ThrottleProfileData {
    ThrottleProfileData {
        id: row.id,
        download_kbps: row.download_kbps,
        enabled: row.enabled,
        latency_ms: row.latency_ms,
        name: row.name,
        note: row.note,
        packet_loss_ratio: row.packet_loss_ratio,
        preset: row.preset,
        upload_kbps: row.upload_kbps,
        workspace_id: row.workspace_id,
    }
}

pub(crate) fn throttle_row_to_rule(row: ThrottleRuleRow) -> ThrottleRuleData {
    ThrottleRuleData {
        id: row.id,
        enabled: row.enabled,
        methods: serde_json::from_str(&row.methods).unwrap_or_default(),
        name: row.name,
        note: row.note,
        priority: row.priority,
        profile_id: row.profile_id,
        stage: row.stage,
        url_pattern: row.url_pattern,
        match_type: if row.match_type.is_empty() {
            None
        } else {
            Some(row.match_type)
        },
        workspace_id: row.workspace_id,
    }
}

pub(crate) fn breakpoint_row_to_rule(row: BreakpointRuleRow) -> BreakpointRule {
    BreakpointRule {
        id: row.id,
        enabled: row.enabled,
        url_pattern: row.url_pattern,
        methods: serde_json::from_str(&row.methods).unwrap_or_default(),
        stage: match row.stage.as_str() {
            "Response" => BreakpointStage::Response,
            _ => BreakpointStage::Request,
        },
        match_type: if row.match_type.is_empty() {
            None
        } else {
            Some(row.match_type)
        },
    }
}

pub(crate) fn summary_row_to_proxy(row: SessionSummaryRow) -> ProxySessionSummary {
    ProxySessionSummary {
        id: row.id,
        method: row.method,
        host: row.host,
        path: row.path,
        protocol: row.protocol,
        scheme: row.scheme,
        http_version: row.http_version,
        transport_protocol: row.transport_protocol,
        application_protocol: row.application_protocol,
        started_at: row.started_at,
        finished_at: row.finished_at,
        duration_ms: row.duration_ms,
        size_bytes: row.size_bytes,
        status_code: row.status_code,
        url: row.url,
        response_mime_type: row.response_mime_type,
        failure: match (row.failure_origin, row.failure_kind) {
            (Some(origin), Some(kind)) => Some(SessionFailure::new(
                origin,
                kind,
                row.failure_message.unwrap_or_default(),
            )),
            _ => None,
        },
    }
}

fn headers_from_json(json: &str) -> Vec<ProxyHeaderEntry> {
    serde_json::from_str(json).unwrap_or_default()
}

fn body_ref_from_json(json: Option<&str>, body_store: &BodyStore) -> Option<ProxyBodyReference> {
    json.and_then(|j| {
        let v: serde_json::Value = serde_json::from_str(j).ok()?;
        let file_path = v
            .get("file_path")
            .and_then(|value| value.as_str())
            .map(|path| {
                body_store
                    .resolve_body_path(path)
                    .to_string_lossy()
                    .into_owned()
            });

        ProxyBodyReference::from_serialized_fields(
            v.get("inline_text")
                .and_then(|value| value.as_str())
                .map(String::from),
            v.get("base64_text")
                .and_then(|value| value.as_str())
                .map(String::from),
            v.get("mime_type")
                .and_then(|value| value.as_str())
                .map(String::from),
            v.get("encoding")
                .and_then(|value| value.as_str())
                .map(String::from),
            v.get("size_bytes")
                .and_then(|value| value.as_u64())
                .unwrap_or(0) as usize,
            v.get("truncated")
                .and_then(|value| value.as_bool())
                .unwrap_or(false),
            file_path,
        )
    })
}

pub(crate) fn detail_row_to_proxy(
    row: &SessionDetailRow,
    summary: ProxySessionSummary,
    body_store: &BodyStore,
) -> ProxySessionDetail {
    let timing_json_value = row.timing.as_ref().and_then(|j| {
        let v: serde_json::Value = serde_json::from_str(j).ok()?;
        Some(v)
    });

    let timing = timing_json_value.as_ref().map(|v| ProxyTimingBreakdown {
        connect_ms: v
            .get("connect_ms")
            .and_then(|v| v.as_u64())
            .map(|v| v as u128),
        connection_reused: v.get("connection_reused").and_then(|v| v.as_bool()),
        connection_wait_ms: v
            .get("connection_wait_ms")
            .and_then(|v| v.as_u64())
            .map(|v| v as u128),
        dns_ms: v.get("dns_ms").and_then(|v| v.as_u64()).map(|v| v as u128),
        request_send_ms: v
            .get("request_send_ms")
            .and_then(|v| v.as_u64())
            .map(|v| v as u128),
        response_read_ms: v
            .get("response_read_ms")
            .and_then(|v| v.as_u64())
            .map(|v| v as u128),
        tls_ms: v.get("tls_ms").and_then(|v| v.as_u64()).map(|v| v as u128),
        total_ms: v
            .get("total_ms")
            .and_then(|v| v.as_u64())
            .map(|v| v as u128),
        waiting_ms: v
            .get("waiting_ms")
            .and_then(|v| v.as_u64())
            .map(|v| v as u128),
    });

    let timing_source = timing_json_value
        .as_ref()
        .and_then(|v| v.get("timing_source"))
        .and_then(|v| v.as_str())
        .map(String::from);

    let trailers = row
        .trailers
        .as_ref()
        .and_then(|json| serde_json::from_str(json).ok());
    let failure = summary.failure.clone();

    ProxySessionDetail {
        client_address: row.client_address.clone(),
        id: row.session_summary_id.clone(),
        query_params: headers_from_json(&row.query_params),
        cookies: headers_from_json(&row.cookies),
        raw_request_head: row.raw_request.as_deref().map(extract_raw_message_head),
        raw_response_head: row.raw_response.as_deref().map(extract_raw_message_head),
        request_body: body_ref_from_json(row.request_body_ref.as_deref(), body_store),
        request_headers: headers_from_json(&row.request_headers),
        response_body: body_ref_from_json(row.response_body_ref.as_deref(), body_store),
        response_headers: headers_from_json(&row.response_headers),
        map_traces: Vec::new(),
        rewrite_traces: Vec::new(),
        server_ip: row.server_ip.clone(),
        script_traces: Vec::new(),
        summary,
        throttle_traces: Vec::new(),
        tls_cipher_suite: row.tls_cipher_suite.clone(),
        tls_protocol: row.tls_protocol.clone(),
        timing,
        timing_source,
        trailers,
        h2_stream_id: row.h2_stream_id,
        via_upstream_proxy: row.via_upstream_proxy,
        failure,
    }
}

pub(crate) fn extract_raw_message_head(raw_message: &str) -> String {
    match raw_message.find("\r\n\r\n") {
        Some(index) => raw_message[..index + 4].to_string(),
        None => raw_message.to_string(),
    }
}

pub(crate) fn dns_mapping_row_to_rule(row: DnsMappingRow) -> DnsMappingRule {
    DnsMappingRule {
        id: row.id,
        enabled: row.enabled,
        name: row.name,
        note: row.note,
        priority: row.priority,
        host_pattern: row.host_pattern,
        target_ip: row.target_ip,
        match_type: if row.match_type.is_empty() {
            None
        } else {
            Some(row.match_type)
        },
        workspace_id: row.workspace_id,
    }
}

pub(crate) fn script_row_to_rule(row: ScriptRuleRow) -> CompiledScriptRule {
    let language = match row.language.as_str() {
        "typescript" => ScriptRuleLanguage::TypeScript,
        _ => ScriptRuleLanguage::JavaScript,
    };
    let source_type = match row.source_type.as_str() {
        "fileImport" => ScriptRuleSourceType::FileImport,
        _ => ScriptRuleSourceType::Inline,
    };
    let entrypoints: ScriptEntrypoints =
        serde_json::from_str(&row.entrypoints).unwrap_or(ScriptEntrypoints {
            on_request: false,
            on_response: false,
        });

    CompiledScriptRule {
        rule: ScriptRule {
            id: row.id,
            workspace_id: row.workspace_id,
            name: row.name,
            note: row.note,
            enabled: row.enabled,
            priority: row.priority,
            r#match: aiproxy_proxy_core::ScriptRuleMatch {
                url_pattern: row.match_url_pattern,
                methods: serde_json::from_str(&row.match_methods).unwrap_or_default(),
                stage: row.match_stage,
                match_type: if row.match_type.is_empty() {
                    None
                } else {
                    Some(row.match_type)
                },
            },
            language,
            source_type,
            source_code: row.source_code,
            source_path: row.source_path,
            entrypoints,
        },
        compiled_code: std::sync::Arc::new(row.compiled_code),
        source_map: row.source_map.map(std::sync::Arc::new),
        compiled_match: None,
    }
}

/// Estimate the text bytes of a session detail row for logging purposes.
pub(crate) fn estimate_session_detail_row_text_bytes(row: &SessionDetailRow) -> usize {
    row.id.len()
        + row.session_summary_id.len()
        + row.query_params.len()
        + row.cookies.len()
        + row.request_headers.len()
        + row.response_headers.len()
        + row.raw_request.as_ref().map_or(0, |value| value.len())
        + row.raw_response.as_ref().map_or(0, |value| value.len())
        + row.client_address.as_ref().map_or(0, |value| value.len())
        + row.server_ip.as_ref().map_or(0, |value| value.len())
        + row.tls_cipher_suite.as_ref().map_or(0, |value| value.len())
        + row.tls_protocol.as_ref().map_or(0, |value| value.len())
        + row.request_body_ref.as_ref().map_or(0, |value| value.len())
        + row
            .response_body_ref
            .as_ref()
            .map_or(0, |value| value.len())
        + row.timing.as_ref().map_or(0, |value| value.len())
        + row.trailers.as_ref().map_or(0, |value| value.len())
}
