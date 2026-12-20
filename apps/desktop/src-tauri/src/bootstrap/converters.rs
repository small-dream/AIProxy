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
use aiproxy_protobuf::BodyLayerSource;
use aiproxy_proxy_core::{
    BodyCaptureState, BreakpointRule, BreakpointStage, CompiledScriptRule, DnsMappingRule, MapRule,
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

/// Structured IPC error for a DB row whose inline JSON cannot be decoded.
/// Corrupt rows must fail the read instead of quietly degrading to empty
/// headers/timing/trailers or a missing body reference.
fn detail_decode_error(field: &str, detail: impl std::fmt::Display) -> String {
    serde_json::json!({
        "code": "INTERNAL_ERROR",
        "message": format!("decode session detail field '{field}': {detail}"),
    })
    .to_string()
}

fn decode_json_field<T: serde::de::DeserializeOwned>(field: &str, json: &str) -> Result<T, String> {
    serde_json::from_str(json).map_err(|error| detail_decode_error(field, error))
}

/// JSON shape written by `capture-store::proxy_detail_to_row` for a body
/// reference. A typed struct makes wrong field types (not only malformed JSON)
/// a decode error instead of silently falling back to defaults.
#[derive(serde::Deserialize)]
struct SerializedBodyReference {
    #[serde(default)]
    size_bytes: u64,
    #[serde(default)]
    truncated: bool,
    file_path: Option<String>,
    inline_text: Option<String>,
    base64_text: Option<String>,
    mime_type: Option<String>,
    encoding: Option<String>,
    /// Written by capture-store as snake_case `body_layer_source`; accept the
    /// camelCase spelling too for older/forward-compatible JSON. Missing or
    /// unknown values stay `None`, which the shared decoder treats as `unknown`.
    #[serde(default, alias = "bodyLayerSource")]
    body_layer_source: Option<BodyLayerSource>,
}

/// JSON shape written by `capture-store::proxy_detail_to_row` for timing:
/// `ProxyTimingBreakdown` fields plus the optional `timing_source`.
#[derive(serde::Deserialize)]
struct SerializedTiming {
    connect_ms: Option<u64>,
    connection_reused: Option<bool>,
    connection_wait_ms: Option<u64>,
    dns_ms: Option<u64>,
    request_send_ms: Option<u64>,
    response_read_ms: Option<u64>,
    tls_ms: Option<u64>,
    total_ms: Option<u64>,
    waiting_ms: Option<u64>,
    timing_source: Option<String>,
}

fn body_ref_from_json(
    field: &str,
    json: Option<&str>,
    body_store: &BodyStore,
) -> Result<Option<ProxyBodyReference>, String> {
    let Some(json) = json else {
        return Ok(None);
    };
    let parsed: SerializedBodyReference = decode_json_field(field, json)?;
    let file_path = parsed.file_path.map(|path| {
        body_store
            .resolve_body_path(&path)
            .to_string_lossy()
            .into_owned()
    });

    ProxyBodyReference::from_serialized_fields(
        parsed.inline_text,
        parsed.base64_text,
        parsed.mime_type,
        parsed.encoding,
        parsed.size_bytes as usize,
        parsed.truncated,
        file_path,
        parsed.body_layer_source,
    )
    .map(Some)
    .ok_or_else(|| {
        detail_decode_error(
            field,
            "body reference has no file path and no decodable inline/base64 payload",
        )
    })
}

/// Parse the optional persisted capture-body state column. Old databases have
/// no such column (NULL) and unrecognised values degrade to "unknown" instead
/// of failing the whole detail read.
fn parse_body_capture_state(
    field: &str,
    session_id: &str,
    value: Option<&str>,
) -> Option<BodyCaptureState> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    match BodyCaptureState::parse(raw) {
        Some(state) => Some(state),
        None => {
            tracing::warn!(
                component = "desktop.converters",
                event = "session_body_state_unknown",
                field = %field,
                session_id = %session_id,
                "unrecognised persisted body capture state; treating as unknown"
            );
            None
        }
    }
}

/// Convert a stored detail row into the domain model.
///
/// Returns a structured `INTERNAL_ERROR` when a JSON column cannot be decoded,
/// so a corrupt row is surfaced as a failed read (`get_session_detail` returns
/// `INTERNAL_ERROR`, never `SESSION_NOT_FOUND` or a silently empty detail).
pub(crate) fn detail_row_to_proxy(
    row: &SessionDetailRow,
    summary: ProxySessionSummary,
    body_store: &BodyStore,
) -> Result<ProxySessionDetail, String> {
    let (timing, timing_source) = match row.timing.as_deref() {
        Some(json) => {
            let parsed: SerializedTiming = decode_json_field("timing", json)?;
            let timing_source = parsed.timing_source.clone();
            (
                Some(ProxyTimingBreakdown {
                    connect_ms: parsed.connect_ms.map(u128::from),
                    connection_reused: parsed.connection_reused,
                    connection_wait_ms: parsed.connection_wait_ms.map(u128::from),
                    dns_ms: parsed.dns_ms.map(u128::from),
                    request_send_ms: parsed.request_send_ms.map(u128::from),
                    response_read_ms: parsed.response_read_ms.map(u128::from),
                    tls_ms: parsed.tls_ms.map(u128::from),
                    total_ms: parsed.total_ms.map(u128::from),
                    waiting_ms: parsed.waiting_ms.map(u128::from),
                }),
                timing_source,
            )
        }
        None => (None, None),
    };

    let trailers = match row.trailers.as_deref() {
        Some(json) => Some(decode_json_field::<Vec<ProxyHeaderEntry>>(
            "trailers", json,
        )?),
        None => None,
    };
    let failure = summary.failure.clone();
    let request_body_state = parse_body_capture_state(
        "request_body_state",
        &row.session_summary_id,
        row.request_body_state.as_deref(),
    );
    let response_body_state = parse_body_capture_state(
        "response_body_state",
        &row.session_summary_id,
        row.response_body_state.as_deref(),
    );

    Ok(ProxySessionDetail {
        client_address: row.client_address.clone(),
        id: row.session_summary_id.clone(),
        query_params: decode_json_field::<Vec<ProxyHeaderEntry>>(
            "query_params",
            &row.query_params,
        )?,
        cookies: decode_json_field::<Vec<ProxyHeaderEntry>>("cookies", &row.cookies)?,
        raw_request_head: row.raw_request.as_deref().map(extract_raw_message_head),
        raw_response_head: row.raw_response.as_deref().map(extract_raw_message_head),
        request_body: body_ref_from_json(
            "request_body_ref",
            row.request_body_ref.as_deref(),
            body_store,
        )?,
        request_body_state,
        request_headers: decode_json_field::<Vec<ProxyHeaderEntry>>(
            "request_headers",
            &row.request_headers,
        )?,
        response_body: body_ref_from_json(
            "response_body_ref",
            row.response_body_ref.as_deref(),
            body_store,
        )?,
        response_body_state,
        response_headers: decode_json_field::<Vec<ProxyHeaderEntry>>(
            "response_headers",
            &row.response_headers,
        )?,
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
    })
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
        + row
            .request_body_state
            .as_ref()
            .map_or(0, |value| value.len())
        + row
            .response_body_state
            .as_ref()
            .map_or(0, |value| value.len())
}
