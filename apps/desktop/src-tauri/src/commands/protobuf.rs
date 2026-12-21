//! Desktop Protobuf / gRPC commands.
//!
//! The desktop is the local Inspector backend: it owns descriptor-set import,
//! session-level type confirmation and offline decoding of completed captures.
//! All type selection and decoding is delegated to `aiproxy-protobuf`; this
//! module only orchestrates storage, bounded body reads and the IPC contract.

use super::common::*;

mod live;
pub use live::*;
mod proto_source;
pub use proto_source::*;

use crate::bootstrap::converters::{detail_row_to_proxy, summary_row_to_proxy};
use crate::bootstrap::SessionCompletionRecord;
use aiproxy_db::body_store::BodyStore;
use aiproxy_db::protobuf::{DescriptorSetRow, SessionBindingRow};
use aiproxy_protobuf::{
    decode_protobuf, hex_sha256, BodyAvailability, DecodeLimits, DecodeRequest, Direction, Header,
    InputMetadata, ParsedDescriptorSet, ProjectionMode, ProtobufDecodeResult, ProtobufError,
    ProtobufErrorCode, ResolvedMethod, SensitiveKeyRedactor, TypeBinding,
};
use aiproxy_proxy_core::{
    BodyCaptureState, ProxyBodyReference, ProxyHeaderEntry, ProxySessionDetail, ProxySessionSummary,
};

/// Maximum captured body size the desktop decoder will read into memory. The
/// reference metadata is checked first, then file bodies are read in bounded
/// chunks through `BodyStore::read_body_range`.
const MAX_PROTOBUF_BODY_BYTES: usize = 16 * 1024 * 1024;
/// Chunk size for bounded file-body reads.
const PROTOBUF_BODY_READ_CHUNK_BYTES: usize = 1024 * 1024;
/// Maximum number of message type names returned for one descriptor set.
const MAX_PROTOBUF_MESSAGE_TYPES: usize = 5000;
/// Descriptor files larger than this are rejected before parsing.
const MAX_DESCRIPTOR_IMPORT_BYTES: usize = aiproxy_protobuf::MAX_DESCRIPTOR_SET_BYTES;
const DESCRIPTOR_DIALOG_TITLE: &str = "Import Protobuf descriptor set";

// ---------------------------------------------------------------------------
// IPC payload types (camelCase, matching packages/shared-types/src/protobuf.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtobufDescriptorSetSummary {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub sha256: String,
    pub size_bytes: usize,
    pub created_at: String,
    pub file_count: usize,
    pub message_count: usize,
    pub service_count: usize,
    pub package_names: Vec<String>,
    pub file_names: Vec<String>,
    pub methods: Vec<aiproxy_protobuf::MethodSummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportProtobufDescriptorSetResult {
    pub descriptor_set: ProtobufDescriptorSetSummary,
    pub duplicate: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DescriptorSetIdInput {
    pub descriptor_set_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtobufMessageTypes {
    pub descriptor_set_id: String,
    pub message_types: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListProtobufSessionBindingsInput {
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtobufSessionBinding {
    pub session_id: String,
    pub part: String,
    pub descriptor_set_id: String,
    pub descriptor_sha256: String,
    pub message_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method_name: Option<String>,
    pub confirmed_at: String,
    pub binding_version: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmProtobufSessionBindingInput {
    pub session_id: String,
    pub part: String,
    pub descriptor_set_id: String,
    pub message_type: String,
    pub service_name: Option<String>,
    pub method_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteProtobufSessionBindingInput {
    pub session_id: String,
    pub part: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodeSessionProtobufInput {
    pub session_id: String,
    pub part: String,
    pub descriptor_set_id: Option<String>,
    pub message_type: Option<String>,
    pub allow_unconfirmed_preview: Option<bool>,
}

/// One candidate in an ambiguity/unconfirmed error's `details.candidates`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProtobufTypeCandidate {
    descriptor_set_id: String,
    sha256: String,
    message_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    service: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    method: Option<String>,
}

// ---------------------------------------------------------------------------
// Structured error helpers
// ---------------------------------------------------------------------------

pub(super) fn protobuf_error_to_app_error(error: ProtobufError) -> String {
    let mut details = serde_json::Map::new();
    if let Some(offset) = error.offset {
        details.insert("offset".to_string(), serde_json::json!(offset));
    }
    if error.code == ProtobufErrorCode::TypeUnconfirmed {
        details.insert(
            "resolution".to_string(),
            serde_json::json!("unconfirmedType"),
        );
    }
    app_error_with_details(error.code.as_str(), &error.message, details.into())
}

fn session_not_found_error(session_id: &str) -> String {
    app_error_with_details(
        "SESSION_NOT_FOUND",
        &format!("Captured session {session_id} was not found."),
        serde_json::json!({ "sessionId": session_id }),
    )
}

fn session_not_completed_error(session_id: &str) -> String {
    app_error_with_details(
        "SESSION_NOT_COMPLETED",
        &format!(
            "Captured session {session_id} has not completed; only committed completed sessions can be decoded."
        ),
        serde_json::json!({ "sessionId": session_id }),
    )
}

fn descriptor_not_found_error(descriptor_set_id: &str) -> String {
    app_error_with_details(
        "PROTOBUF_DESCRIPTOR_NOT_FOUND",
        &format!("Protobuf descriptor set '{descriptor_set_id}' was not found."),
        serde_json::json!({ "descriptorSetId": descriptor_set_id }),
    )
}

fn descriptor_corrupt_error(descriptor_set_id: &str, message: &str, cause: &str) -> String {
    app_error_with_details(
        "PROTOBUF_DESCRIPTOR_INVALID",
        message,
        serde_json::json!({ "descriptorSetId": descriptor_set_id, "cause": cause }),
    )
}

fn descriptor_too_large_error(size_bytes: usize) -> String {
    app_error_with_details(
        "PROTOBUF_DESCRIPTOR_TOO_LARGE",
        &format!(
            "Descriptor set is {size_bytes} bytes; the limit is {MAX_DESCRIPTOR_IMPORT_BYTES} bytes."
        ),
        serde_json::json!({ "sizeBytes": size_bytes, "maxBytes": MAX_DESCRIPTOR_IMPORT_BYTES }),
    )
}

fn method_invalid_error(message: &str, details: serde_json::Value) -> String {
    app_error_with_details("PROTOBUF_METHOD_INVALID", message, details)
}

fn ambiguous_type_error(candidates: Vec<ProtobufTypeCandidate>, rpc_path: Option<&str>) -> String {
    let mut details = serde_json::json!({
        "resolution": "ambiguous",
        "candidates": candidates,
    });
    if let Some(rpc_path) = rpc_path {
        details["rpcPath"] = serde_json::json!(rpc_path);
    }
    app_error_with_details(
        "PROTOBUF_TYPE_AMBIGUOUS",
        "Multiple descriptor sets match this session part. Choose a descriptor set and message type explicitly.",
        details,
    )
}

fn unconfirmed_type_error(candidate: ProtobufTypeCandidate) -> String {
    app_error_with_details(
        "PROTOBUF_TYPE_UNCONFIRMED",
        "The Protobuf message type for this session part has not been confirmed. Confirm it in the desktop app or enable unconfirmed preview.",
        serde_json::json!({
            "resolution": "unconfirmedType",
            "candidates": [candidate],
        }),
    )
}

fn db_error(context: &str, error: aiproxy_db::DbError) -> String {
    app_error(ERR_INTERNAL, format!("{context}: {error}"))
}

// ---------------------------------------------------------------------------
// Descriptor summaries
// ---------------------------------------------------------------------------

pub(super) fn parse_stored_descriptor(
    row: &DescriptorSetRow,
) -> Result<ParsedDescriptorSet, String> {
    let parsed = ParsedDescriptorSet::parse(&row.descriptor_bytes).map_err(|error| {
        descriptor_corrupt_error(
            &row.id,
            &format!(
                "Stored Protobuf descriptor set '{}' is corrupt: {}",
                row.id, error.message
            ),
            error.code.as_str(),
        )
    })?;
    if parsed.sha256() != row.sha256 || parsed.size_bytes() != row.size_bytes {
        return Err(descriptor_corrupt_error(
            &row.id,
            &format!(
                "Stored Protobuf descriptor set '{}' failed its integrity check (bytes do not match the recorded sha256/size).",
                row.id
            ),
            "integrityMismatch",
        ));
    }
    Ok(parsed)
}

fn summary_from_parsed(
    row: &DescriptorSetRow,
    parsed: &ParsedDescriptorSet,
) -> ProtobufDescriptorSetSummary {
    let summary = parsed.summary();
    ProtobufDescriptorSetSummary {
        id: row.id.clone(),
        name: row.name.clone(),
        file_name: row.file_name.clone(),
        sha256: row.sha256.clone(),
        size_bytes: row.size_bytes,
        created_at: row.created_at.clone(),
        file_count: summary.file_count,
        message_count: summary.message_count,
        service_count: summary.service_count,
        package_names: summary.package_names.clone(),
        file_names: summary.file_names.clone(),
        methods: summary.methods.clone(),
    }
}

fn descriptor_summary_from_row(
    row: &DescriptorSetRow,
) -> Result<ProtobufDescriptorSetSummary, String> {
    let parsed = parse_stored_descriptor(row)?;
    Ok(summary_from_parsed(row, &parsed))
}

fn is_descriptor_set_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            extension.eq_ignore_ascii_case("pb") || extension.eq_ignore_ascii_case("protoset")
        })
        .unwrap_or(false)
}

fn normalize_import_file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("descriptor.pb")
        .to_string()
}

/// Display name rule: the file stem (`echo.pb` / `echo.protoset` -> `echo`);
/// when a stem is unavailable, fall back to the original file name.
fn descriptor_display_name(file_name: &str) -> String {
    let trimmed = file_name.trim();
    let stem = Path::new(trimmed)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::trim)
        .filter(|stem| !stem.is_empty());
    match stem {
        Some(stem) => stem.to_string(),
        None if !trimmed.is_empty() => trimmed.to_string(),
        None => "descriptor".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Session bindings
// ---------------------------------------------------------------------------

fn binding_version(row: &SessionBindingRow) -> String {
    hex_sha256(format!("{}\n{}", row.confirmed_at, row.descriptor_sha256).as_bytes())
}

fn session_binding_from_row(row: &SessionBindingRow) -> ProtobufSessionBinding {
    ProtobufSessionBinding {
        session_id: row.session_id.clone(),
        part: row.part.clone(),
        descriptor_set_id: row.descriptor_set_id.clone(),
        descriptor_sha256: row.descriptor_sha256.clone(),
        message_type: row.message_type.clone(),
        service_name: row.service_name.clone(),
        method_name: row.method_name.clone(),
        confirmed_at: row.confirmed_at.clone(),
        binding_version: binding_version(row),
    }
}

fn normalize_part(part: &str) -> Result<&'static str, String> {
    match part.trim().to_ascii_lowercase().as_str() {
        "request" => Ok("request"),
        "response" => Ok("response"),
        other => Err(app_error(
            ERR_INVALID_INPUT,
            format!("part must be 'request' or 'response', got '{other}'."),
        )),
    }
}

fn direction_for_part(part: &str) -> Direction {
    if part == "request" {
        Direction::Request
    } else {
        Direction::Response
    }
}

// ---------------------------------------------------------------------------
// Session classification and metadata
// ---------------------------------------------------------------------------

fn is_protobuf_mime_type(value: &str) -> bool {
    let mime = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "application/grpc"
            | "application/grpc+proto"
            | "application/grpc-web"
            | "application/grpc-web+proto"
            | "application/grpc-web-text"
            | "application/grpc-web-text+proto"
            | "application/x-protobuf"
            | "application/protobuf"
            | "application/vnd.google.protobuf"
    )
}

fn is_rpc_mime_type(value: &str) -> bool {
    let mime = value
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "application/grpc"
            | "application/grpc+proto"
            | "application/grpc-web"
            | "application/grpc-web+proto"
            | "application/grpc-web-text"
            | "application/grpc-web-text+proto"
    )
}

fn header_value<'a>(headers: &'a [ProxyHeaderEntry], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str())
}

fn direction_mime_type(detail: &ProxySessionDetail, part: &str) -> Option<String> {
    let (body, headers) = if part == "request" {
        (&detail.request_body, &detail.request_headers)
    } else {
        (&detail.response_body, &detail.response_headers)
    };
    body.as_ref()
        .and_then(|body| body.mime_type.clone())
        .or_else(|| {
            header_value(headers, "content-type")
                .map(|value| value.split(';').next().unwrap_or(value).trim().to_string())
        })
        .filter(|value| !value.is_empty())
        .or_else(|| {
            if part == "response" {
                detail.summary.response_mime_type.clone()
            } else {
                None
            }
        })
}

fn session_protocols(summary: &ProxySessionSummary) -> (String, String) {
    (
        summary.application_protocol.trim().to_ascii_lowercase(),
        summary.protocol.trim().to_ascii_lowercase(),
    )
}

fn is_protobuf_session(summary: &ProxySessionSummary, detail: &ProxySessionDetail) -> bool {
    let (application_protocol, protocol) = session_protocols(summary);
    if matches!(application_protocol.as_str(), "grpc" | "grpc-web")
        || matches!(protocol.as_str(), "grpc" | "grpc-web")
    {
        return true;
    }
    if direction_mime_type(detail, "response")
        .as_deref()
        .is_some_and(is_protobuf_mime_type)
    {
        return true;
    }
    if direction_mime_type(detail, "request")
        .as_deref()
        .is_some_and(is_protobuf_mime_type)
    {
        return true;
    }
    false
}

fn is_rpc_session(summary: &ProxySessionSummary, detail: &ProxySessionDetail) -> bool {
    let (application_protocol, protocol) = session_protocols(summary);
    if matches!(application_protocol.as_str(), "grpc" | "grpc-web")
        || matches!(protocol.as_str(), "grpc" | "grpc-web")
    {
        return true;
    }
    if direction_mime_type(detail, "response")
        .as_deref()
        .is_some_and(is_rpc_mime_type)
    {
        return true;
    }
    if direction_mime_type(detail, "request")
        .as_deref()
        .is_some_and(is_rpc_mime_type)
    {
        return true;
    }
    false
}

fn grpc_request_path(summary: &ProxySessionSummary) -> Option<String> {
    let path = summary.path.trim();
    if path.is_empty() {
        return None;
    }
    if path.starts_with('/') {
        Some(path.to_string())
    } else {
        Some(format!("/{path}"))
    }
}

fn proxy_headers_to_input(headers: &[ProxyHeaderEntry]) -> Vec<Header> {
    headers
        .iter()
        .map(|header| Header {
            name: header.name.clone(),
            value: header.value.clone(),
        })
        .collect()
}

fn build_input_metadata(
    detail: &ProxySessionDetail,
    part: &str,
    body_ref: Option<&ProxyBodyReference>,
) -> InputMetadata {
    let (headers, trailers) = if part == "request" {
        (&detail.request_headers, Vec::new())
    } else {
        (
            &detail.response_headers,
            detail
                .trailers
                .as_deref()
                .map(proxy_headers_to_input)
                .unwrap_or_default(),
        )
    };
    InputMetadata {
        mime_type: direction_mime_type(detail, part),
        headers: proxy_headers_to_input(headers),
        trailers,
        body_layer_source: body_ref.and_then(|body| body.body_layer_source),
        capture_truncated: body_ref.is_some_and(|body| body.truncated),
        original_body_size_bytes: body_ref.map_or(0, |body| body.size_bytes),
    }
}

// ---------------------------------------------------------------------------
// Bounded body reads and availability
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum BodyReadError {
    TooLarge(String),
    ReadFailed(String),
}

/// Read one body reference with a hard upper bound. File-backed bodies are
/// streamed in chunks through `BodyStore::read_body_range`; `read_bytes` is
/// deliberately never used on this path.
fn read_body_bounded(
    body_store: &BodyStore,
    body: &ProxyBodyReference,
    max_bytes: usize,
) -> Result<Vec<u8>, BodyReadError> {
    if body.size_bytes > max_bytes {
        return Err(BodyReadError::TooLarge(format!(
            "Captured body is {} bytes; the Protobuf decode limit is {max_bytes} bytes.",
            body.size_bytes
        )));
    }
    if let Some(bytes) = body.in_memory_bytes() {
        if bytes.len() > max_bytes {
            return Err(BodyReadError::TooLarge(format!(
                "Captured body is {} bytes; the Protobuf decode limit is {max_bytes} bytes.",
                bytes.len()
            )));
        }
        return Ok(bytes.to_vec());
    }
    let Some(file_path) = body.file_path() else {
        return Err(BodyReadError::ReadFailed(
            "body reference has neither in-memory bytes nor a file path".to_string(),
        ));
    };
    let Some(relative_path) = body_store.relative_body_path(Path::new(file_path)) else {
        return Err(BodyReadError::ReadFailed(format!(
            "body file is missing or outside the body store: {file_path}"
        )));
    };
    let mut output = Vec::new();
    let mut offset = 0u64;
    loop {
        let remaining = max_bytes.saturating_sub(output.len());
        if remaining == 0 {
            // The budget is exhausted; probe one byte to distinguish an
            // exactly-at-limit body from an oversized one.
            match body_store.read_body_range(&relative_path, offset, 1) {
                Ok(range) if range.bytes.is_empty() => break,
                Ok(_) => {
                    return Err(BodyReadError::TooLarge(format!(
                        "Captured body exceeds the Protobuf decode limit of {max_bytes} bytes."
                    )));
                }
                Err(error) => {
                    return Err(BodyReadError::ReadFailed(format!(
                        "read body range at offset {offset}: {error}"
                    )));
                }
            }
        }
        let chunk_bytes = remaining.min(PROTOBUF_BODY_READ_CHUNK_BYTES);
        let range = body_store
            .read_body_range(&relative_path, offset, chunk_bytes)
            .map_err(|error| {
                BodyReadError::ReadFailed(format!("read body range at offset {offset}: {error}"))
            })?;
        if range.original_size_bytes > max_bytes as u64 {
            return Err(BodyReadError::TooLarge(format!(
                "Captured body file is {} bytes; the Protobuf decode limit is {max_bytes} bytes.",
                range.original_size_bytes
            )));
        }
        if range.bytes.is_empty() {
            break;
        }
        output.extend_from_slice(&range.bytes);
        offset = offset.saturating_add(range.returned_bytes as u64);
        if !range.truncated {
            break;
        }
    }
    if output.len() > max_bytes {
        return Err(BodyReadError::TooLarge(format!(
            "Captured body exceeds the Protobuf decode limit of {max_bytes} bytes."
        )));
    }
    Ok(output)
}

struct BodyReadOutcome {
    bytes: Option<Vec<u8>>,
    availability: BodyAvailability,
    reason: Option<String>,
}

fn read_session_body(
    body_store: &BodyStore,
    session_id: &str,
    part: &str,
    body_ref: Option<&ProxyBodyReference>,
    state: Option<BodyCaptureState>,
) -> Result<BodyReadOutcome, String> {
    if let Some(body_ref) = body_ref {
        return match read_body_bounded(body_store, body_ref, MAX_PROTOBUF_BODY_BYTES) {
            Ok(bytes) => Ok(BodyReadOutcome {
                bytes: Some(bytes),
                availability: BodyAvailability::Present,
                reason: None,
            }),
            Err(BodyReadError::TooLarge(message)) => Err(app_error_with_details(
                "BODY_TOO_LARGE",
                &message,
                serde_json::json!({
                    "sessionId": session_id,
                    "part": part,
                    "maxBytes": MAX_PROTOBUF_BODY_BYTES,
                    "sizeBytes": body_ref.size_bytes,
                }),
            )),
            Err(BodyReadError::ReadFailed(detail)) => {
                tracing::warn!(
                    component = "desktop.protobuf",
                    event = "protobuf_body_read_failed",
                    session_id = %session_id,
                    part = %part,
                    error = %detail,
                    "protobuf_body_read_failed"
                );
                Ok(BodyReadOutcome {
                    bytes: None,
                    availability: BodyAvailability::BodyUnavailable,
                    reason: Some("bodyReadFailed".to_string()),
                })
            }
        };
    }

    match state {
        Some(BodyCaptureState::Empty) => Ok(BodyReadOutcome {
            bytes: None,
            availability: BodyAvailability::ProvablyEmpty,
            reason: None,
        }),
        Some(BodyCaptureState::Dropped) => Ok(BodyReadOutcome {
            bytes: None,
            availability: BodyAvailability::BodyUnavailable,
            reason: Some("captureBodyDropped".to_string()),
        }),
        _ => Ok(BodyReadOutcome {
            bytes: None,
            availability: BodyAvailability::BodyUnavailable,
            reason: Some("captureStateUnknown".to_string()),
        }),
    }
}

// ---------------------------------------------------------------------------
// Completed-session loading (authoritative completion check)
// ---------------------------------------------------------------------------

struct CompletedSession {
    summary: ProxySessionSummary,
    detail: ProxySessionDetail,
}

/// Load a session only when `session_completions` proves it completed. Pending
/// rows are rejected even when `finished_at` is already populated; sessions
/// with HTTP status 0 but a committed terminal failure are accepted.
fn load_completed_session(
    conn: &aiproxy_db::rusqlite::Connection,
    body_store: &BodyStore,
    session_id: &str,
) -> Result<CompletedSession, String> {
    let summary_row = aiproxy_db::sessions::load_session_summary(conn, session_id)
        .map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("load session summary for session '{session_id}': {error}"),
            )
        })?
        .ok_or_else(|| session_not_found_error(session_id))?;
    let completed = aiproxy_db::session_completion::is_session_completed(conn, session_id)
        .map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("check session completion for session '{session_id}': {error}"),
            )
        })?;
    if !completed {
        return Err(session_not_completed_error(session_id));
    }
    let detail_row = aiproxy_db::sessions::load_session_detail(conn, session_id)
        .map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("load session detail for session '{session_id}': {error}"),
            )
        })?
        .ok_or_else(|| session_not_found_error(session_id))?;
    let summary = summary_row_to_proxy(summary_row);
    let detail = detail_row_to_proxy(&detail_row, summary.clone(), body_store)?;
    Ok(CompletedSession { summary, detail })
}

// ---------------------------------------------------------------------------
// Type selection for decode
// ---------------------------------------------------------------------------

struct CandidateDescriptor {
    parsed: ParsedDescriptorSet,
    descriptor_set_id: String,
    message_type: String,
}

struct DecodeSelection {
    parsed: ParsedDescriptorSet,
    requested_set_id: String,
    requested_type: String,
    confirmed: Option<TypeBinding>,
}

fn direction_type<'a>(method: &'a ResolvedMethod, part: &str) -> &'a str {
    if part == "request" {
        &method.input_type
    } else {
        &method.output_type
    }
}

fn candidate_details_from_method(
    row: &DescriptorSetRow,
    method: &ResolvedMethod,
    part: &str,
) -> ProtobufTypeCandidate {
    ProtobufTypeCandidate {
        descriptor_set_id: row.id.clone(),
        sha256: row.sha256.clone(),
        message_type: direction_type(method, part).to_string(),
        service: Some(method.service.clone()),
        method: Some(method.method.clone()),
    }
}

fn candidate_details_from_row(row: &DescriptorSetRow, message_type: &str) -> ProtobufTypeCandidate {
    ProtobufTypeCandidate {
        descriptor_set_id: row.id.clone(),
        sha256: row.sha256.clone(),
        message_type: message_type.to_string(),
        service: None,
        method: None,
    }
}

/// Resolve an unconfirmed candidate descriptor. Raw Protobuf never guesses:
/// without a matching confirmed binding it needs an explicit descriptor set and
/// message type. RPC paths may resolve a unique method across imported sets.
fn resolve_candidate_descriptor(
    rows: &[DescriptorSetRow],
    rpc_path: Option<&str>,
    requested_set_id: Option<&str>,
    requested_type: Option<&str>,
    binding: Option<&SessionBindingRow>,
    part: &str,
) -> Result<CandidateDescriptor, String> {
    // 1. Explicit descriptor set wins for unconfirmed previews.
    if let Some(set_id) = requested_set_id {
        let Some(row) = rows.iter().find(|row| row.id == set_id) else {
            return Err(descriptor_not_found_error(set_id));
        };
        let parsed = parse_stored_descriptor(row)?;
        let message_type = match requested_type {
            Some(message_type) => {
                parsed
                    .message(message_type)
                    .map_err(protobuf_error_to_app_error)?;
                message_type.to_string()
            }
            None => match rpc_path.and_then(|path| parsed.method_for_path(path)) {
                Some(method) => direction_type(&method, part).to_string(),
                None => {
                    return Err(app_error_with_details(
                        "PROTOBUF_MISSING_TYPE",
                        "An explicit message type is required for this descriptor set.",
                        serde_json::json!({
                            "descriptorSetId": row.id,
                            "rpcPath": rpc_path,
                        }),
                    ));
                }
            },
        };
        return Ok(CandidateDescriptor {
            parsed,
            descriptor_set_id: row.id.clone(),
            message_type,
        });
    }

    // 2. A binding that could not be confirmed (deleted/changed descriptor or
    //    mismatched request params) still gives the most relevant preview
    //    descriptor when the request did not name another set.
    if let Some(binding) = binding
        && let Some(row) = rows.iter().find(|row| row.id == binding.descriptor_set_id)
    {
        let parsed = parse_stored_descriptor(row)?;
        let message_type = requested_type
            .unwrap_or(binding.message_type.as_str())
            .to_string();
        parsed
            .message(&message_type)
            .map_err(protobuf_error_to_app_error)?;
        return Ok(CandidateDescriptor {
            parsed,
            descriptor_set_id: row.id.clone(),
            message_type,
        });
    }

    // 3. RPC path lookup across every imported descriptor set.
    if let Some(path) = rpc_path {
        if let Some(message_type) = requested_type {
            let mut path_hits: Vec<(usize, ResolvedMethod)> = Vec::new();
            let mut type_hits: Vec<usize> = Vec::new();
            for (index, row) in rows.iter().enumerate() {
                let parsed = parse_stored_descriptor(row)?;
                if let Some(method) = parsed.method_for_path(path)
                    && direction_type(&method, part) == message_type
                {
                    path_hits.push((index, method));
                }
                if parsed.message(message_type).is_ok() {
                    type_hits.push(index);
                }
            }
            if path_hits.len() == 1 {
                let (index, method) = &path_hits[0];
                let row = &rows[*index];
                let parsed = parse_stored_descriptor(row)?;
                return Ok(CandidateDescriptor {
                    parsed,
                    descriptor_set_id: row.id.clone(),
                    message_type: direction_type(method, part).to_string(),
                });
            }
            if path_hits.len() > 1 {
                let candidates = path_hits
                    .iter()
                    .map(|(index, method)| {
                        candidate_details_from_method(&rows[*index], method, part)
                    })
                    .collect();
                return Err(ambiguous_type_error(candidates, Some(path)));
            }
            if type_hits.len() == 1 {
                let row = &rows[type_hits[0]];
                let parsed = parse_stored_descriptor(row)?;
                return Ok(CandidateDescriptor {
                    parsed,
                    descriptor_set_id: row.id.clone(),
                    message_type: message_type.to_string(),
                });
            }
            if type_hits.len() > 1 {
                let candidates = type_hits
                    .iter()
                    .map(|index| candidate_details_from_row(&rows[*index], message_type))
                    .collect();
                return Err(ambiguous_type_error(candidates, Some(path)));
            }
            return Err(app_error_with_details(
                "PROTOBUF_MISSING_TYPE",
                &format!(
                    "Message type '{message_type}' is not defined by any stored descriptor set."
                ),
                serde_json::json!({ "messageType": message_type }),
            ));
        }

        let mut path_hits: Vec<(usize, ResolvedMethod)> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let parsed = parse_stored_descriptor(row)?;
            if let Some(method) = parsed.method_for_path(path) {
                path_hits.push((index, method));
            }
        }
        if path_hits.len() == 1 {
            let (index, method) = &path_hits[0];
            let row = &rows[*index];
            let parsed = parse_stored_descriptor(row)?;
            return Ok(CandidateDescriptor {
                parsed,
                descriptor_set_id: row.id.clone(),
                message_type: direction_type(method, part).to_string(),
            });
        }
        if path_hits.len() > 1 {
            let candidates = path_hits
                .iter()
                .map(|(index, method)| candidate_details_from_method(&rows[*index], method, part))
                .collect();
            return Err(ambiguous_type_error(candidates, Some(path)));
        }
        return Err(app_error_with_details(
            "PROTOBUF_MISSING_DESCRIPTOR",
            &format!(
                "No imported descriptor set defines a method for RPC path '{path}'. Import the matching descriptor set or choose a descriptor set and message type explicitly."
            ),
            serde_json::json!({ "rpcPath": path }),
        ));
    }

    // 4. Raw Protobuf never guesses a type.
    Err(app_error_with_details(
        "PROTOBUF_MISSING_DESCRIPTOR",
        "Raw Protobuf requires an explicit descriptor set and message type.",
        serde_json::json!({ "required": ["descriptorSetId", "messageType"] }),
    ))
}

fn resolve_decode_selection(
    rows: &[DescriptorSetRow],
    binding: Option<&SessionBindingRow>,
    rpc_path: Option<&str>,
    requested_set_id: Option<&str>,
    requested_type: Option<&str>,
    part: &str,
    allow_preview: bool,
) -> Result<DecodeSelection, String> {
    // Confirmed only when every request parameter agrees with the committed
    // binding and the descriptor bytes still hash to the recorded sha256.
    if let Some(binding) = binding {
        let params_match = requested_set_id.is_none_or(|id| id == binding.descriptor_set_id)
            && requested_type.is_none_or(|name| name == binding.message_type);
        if params_match
            && let Some(row) = rows.iter().find(|row| row.id == binding.descriptor_set_id)
        {
            let parsed = parse_stored_descriptor(row)?;
            if parsed.sha256() == binding.descriptor_sha256 {
                return Ok(DecodeSelection {
                    parsed,
                    requested_set_id: binding.descriptor_set_id.clone(),
                    requested_type: binding.message_type.clone(),
                    confirmed: Some(TypeBinding {
                        descriptor_set_id: binding.descriptor_set_id.clone(),
                        descriptor_sha256: binding.descriptor_sha256.clone(),
                        message_type: binding.message_type.clone(),
                        service: binding.service_name.clone(),
                        method: binding.method_name.clone(),
                    }),
                });
            }
        }
    }

    let candidate = resolve_candidate_descriptor(
        rows,
        rpc_path,
        requested_set_id,
        requested_type,
        binding,
        part,
    )?;
    if !allow_preview {
        let method = rpc_path.and_then(|path| candidate.parsed.method_for_path(path));
        let detail = ProtobufTypeCandidate {
            descriptor_set_id: candidate.descriptor_set_id.clone(),
            sha256: candidate.parsed.sha256().to_string(),
            message_type: candidate.message_type.clone(),
            service: method.as_ref().map(|method| method.service.clone()),
            method: method.as_ref().map(|method| method.method.clone()),
        };
        return Err(unconfirmed_type_error(detail));
    }
    Ok(DecodeSelection {
        parsed: candidate.parsed,
        requested_set_id: candidate.descriptor_set_id,
        requested_type: candidate.message_type,
        confirmed: None,
    })
}

// ---------------------------------------------------------------------------
// Command implementations (pure helpers over AppState, unit-testable)
// ---------------------------------------------------------------------------

fn list_protobuf_descriptor_sets_impl(
    state: &AppState,
) -> Result<Vec<ProtobufDescriptorSetSummary>, String> {
    let rows = state.list_protobuf_descriptor_sets()?;
    let mut summaries = Vec::with_capacity(rows.len());
    for row in &rows {
        summaries.push(descriptor_summary_from_row(row)?);
    }
    Ok(summaries)
}

fn descriptor_too_large_from_metadata(size_bytes: u64) -> String {
    descriptor_too_large_error(usize::try_from(size_bytes).unwrap_or(usize::MAX))
}

/// Read a picked descriptor file after canonicalization, extension and size
/// validation. Kept separate from the dialog so tests can exercise validation.
fn read_descriptor_import_file(path: &Path) -> Result<(String, Vec<u8>), String> {
    let canonical = std::fs::canonicalize(path).map_err(|_| {
        app_error(
            ERR_INVALID_INPUT,
            "The selected descriptor set cannot be resolved.",
        )
    })?;
    if !is_descriptor_set_extension(&canonical) {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "Only .pb and .protoset descriptor sets can be imported.",
        ));
    }
    let file_name = normalize_import_file_name(path);
    let metadata = std::fs::metadata(&canonical).map_err(|error| {
        app_error_with_details(
            "PROTOBUF_DESCRIPTOR_INVALID",
            &format!("Failed to inspect the descriptor set: {error}"),
            serde_json::json!({}),
        )
    })?;
    if metadata.len() > MAX_DESCRIPTOR_IMPORT_BYTES as u64 {
        return Err(descriptor_too_large_from_metadata(metadata.len()));
    }
    let bytes = std::fs::read(&canonical).map_err(|error| {
        app_error_with_details(
            "PROTOBUF_DESCRIPTOR_INVALID",
            &format!("Failed to read the descriptor set: {error}"),
            serde_json::json!({}),
        )
    })?;
    if bytes.len() > MAX_DESCRIPTOR_IMPORT_BYTES {
        return Err(descriptor_too_large_error(bytes.len()));
    }
    Ok((file_name, bytes))
}

fn import_protobuf_descriptor_bytes_impl(
    state: &AppState,
    file_name: &str,
    bytes: &[u8],
) -> Result<ImportProtobufDescriptorSetResult, String> {
    if bytes.len() > MAX_DESCRIPTOR_IMPORT_BYTES {
        return Err(descriptor_too_large_error(bytes.len()));
    }
    let parsed = ParsedDescriptorSet::parse(bytes).map_err(protobuf_error_to_app_error)?;
    let sha256 = parsed.sha256().to_string();
    if let Some(existing) = state.get_protobuf_descriptor_set_by_sha256(&sha256)? {
        return Ok(ImportProtobufDescriptorSetResult {
            descriptor_set: descriptor_summary_from_row(&existing)?,
            duplicate: true,
        });
    }
    let file_name = if file_name.trim().is_empty() {
        "descriptor.pb".to_string()
    } else {
        file_name.trim().to_string()
    };
    let row = DescriptorSetRow {
        id: uuid::Uuid::new_v4().to_string(),
        name: descriptor_display_name(&file_name),
        file_name,
        sha256,
        size_bytes: bytes.len(),
        descriptor_bytes: bytes.to_vec(),
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    let stored = state.insert_protobuf_descriptor_set(&row)?;
    // `insert_descriptor_set` returns the existing row on a sha256 race; its id
    // then differs from the candidate we just generated.
    let duplicate = stored.id != row.id;
    let summary = if duplicate {
        descriptor_summary_from_row(&stored)?
    } else {
        summary_from_parsed(&stored, &parsed)
    };
    Ok(ImportProtobufDescriptorSetResult {
        descriptor_set: summary,
        duplicate,
    })
}

fn delete_protobuf_descriptor_set_impl(
    state: &AppState,
    input: &DescriptorSetIdInput,
) -> Result<bool, String> {
    let descriptor_set_id = input.descriptor_set_id.trim();
    if descriptor_set_id.is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "descriptorSetId must not be empty.",
        ));
    }
    state.delete_protobuf_descriptor_set(descriptor_set_id)
}

fn list_protobuf_message_types_impl(
    state: &AppState,
    input: &DescriptorSetIdInput,
) -> Result<ProtobufMessageTypes, String> {
    let descriptor_set_id = input.descriptor_set_id.trim();
    if descriptor_set_id.is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "descriptorSetId must not be empty.",
        ));
    }
    let row = state
        .get_protobuf_descriptor_set(descriptor_set_id)?
        .ok_or_else(|| descriptor_not_found_error(descriptor_set_id))?;
    let parsed = parse_stored_descriptor(&row)?;
    Ok(ProtobufMessageTypes {
        descriptor_set_id: row.id,
        message_types: parsed.message_types(MAX_PROTOBUF_MESSAGE_TYPES),
    })
}

fn list_protobuf_session_bindings_impl(
    state: &AppState,
    input: Option<&ListProtobufSessionBindingsInput>,
) -> Result<Vec<ProtobufSessionBinding>, String> {
    let session_id = input
        .and_then(|input| input.session_id.as_deref())
        .map(str::trim)
        .filter(|session_id| !session_id.is_empty());
    let rows = state.list_protobuf_session_bindings(session_id)?;
    Ok(rows.iter().map(session_binding_from_row).collect())
}

fn validate_method_direction(
    method: &ResolvedMethod,
    part: &str,
    message_type: &str,
) -> Result<(), String> {
    let expected = direction_type(method, part);
    if expected != message_type {
        return Err(method_invalid_error(
            &format!(
                "Message type '{message_type}' does not match the {} message type '{expected}' of {}/{}.",
                if part == "request" { "request" } else { "response" },
                method.service,
                method.method
            ),
            serde_json::json!({
                "service": method.service,
                "method": method.method,
                "direction": part,
                "expectedType": expected,
                "actualType": message_type,
            }),
        ));
    }
    Ok(())
}

fn find_method_by_name(
    parsed: &ParsedDescriptorSet,
    service_name: &str,
    method_name: &str,
) -> Option<ResolvedMethod> {
    let service = service_name
        .trim()
        .trim_start_matches('/')
        .trim_start_matches('.');
    let method = method_name.trim();
    if service.is_empty() || method.is_empty() || method.contains('/') {
        return None;
    }
    parsed.method_for_path(&format!("/{service}/{method}"))
}

fn confirm_protobuf_session_binding_impl(
    state: &AppState,
    input: &ConfirmProtobufSessionBindingInput,
) -> Result<ProtobufSessionBinding, String> {
    let session_id = input.session_id.trim();
    if session_id.is_empty() {
        return Err(app_error(ERR_INVALID_INPUT, "sessionId must not be empty."));
    }
    let part = normalize_part(&input.part)?;
    let descriptor_set_id = input.descriptor_set_id.trim();
    if descriptor_set_id.is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "descriptorSetId must not be empty.",
        ));
    }
    let requested_type = input.message_type.trim().trim_start_matches('.');
    if requested_type.is_empty() {
        return Err(app_error(
            ERR_INVALID_INPUT,
            "messageType must not be empty.",
        ));
    }

    let conn = state.lock_db_for_ipc()?;
    let summary_row = aiproxy_db::sessions::load_session_summary(&conn, session_id)
        .map_err(|error| db_error("load session summary", error))?
        .ok_or_else(|| session_not_found_error(session_id))?;
    let completed = aiproxy_db::session_completion::is_session_completed(&conn, session_id)
        .map_err(|error| db_error("check session completion", error))?;
    if !completed {
        return Err(session_not_completed_error(session_id));
    }
    let row = aiproxy_db::protobuf::get_descriptor_set(&conn, descriptor_set_id)
        .map_err(|error| db_error("load protobuf descriptor set", error))?
        .ok_or_else(|| descriptor_not_found_error(descriptor_set_id))?;
    let parsed = parse_stored_descriptor(&row)?;
    let message = parsed
        .message(requested_type)
        .map_err(protobuf_error_to_app_error)?;
    let message_type = message.full_name().to_string();
    let summary = summary_row_to_proxy(summary_row);

    // If the session path resolves to an RPC method, the message type must
    // match the direction's input/output type.
    let rpc_path = grpc_request_path(&summary);
    let rpc_method = rpc_path
        .as_deref()
        .and_then(|path| parsed.method_for_path(path));
    let provided_service = input
        .service_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let provided_method = input
        .method_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let (service_name, method_name) = match (provided_service, provided_method) {
        (Some(service), Some(method)) => {
            let resolved = find_method_by_name(&parsed, service, method).ok_or_else(|| {
                method_invalid_error(
                    &format!(
                        "Method '{service}/{method}' is not defined by descriptor set '{}'.",
                        row.id
                    ),
                    serde_json::json!({
                        "descriptorSetId": row.id,
                        "serviceName": service,
                        "methodName": method,
                    }),
                )
            })?;
            validate_method_direction(&resolved, part, &message_type)?;
            if let Some(rpc_method) = &rpc_method
                && (rpc_method.service != resolved.service || rpc_method.method != resolved.method)
            {
                return Err(method_invalid_error(
                    &format!(
                        "Method '{}/{}' does not match the session RPC path '{}/{}'.",
                        resolved.service, resolved.method, rpc_method.service, rpc_method.method
                    ),
                    serde_json::json!({
                        "serviceName": resolved.service,
                        "methodName": resolved.method,
                        "rpcPath": rpc_path,
                        "rpcService": rpc_method.service,
                        "rpcMethod": rpc_method.method,
                    }),
                ));
            }
            (Some(resolved.service), Some(resolved.method))
        }
        (Some(_), None) | (None, Some(_)) => {
            return Err(app_error(
                ERR_INVALID_INPUT,
                "serviceName and methodName must be provided together.",
            ));
        }
        (None, None) => match rpc_method {
            Some(method) => {
                validate_method_direction(&method, part, &message_type)?;
                (Some(method.service), Some(method.method))
            }
            None => (None, None),
        },
    };

    let binding = SessionBindingRow {
        session_id: session_id.to_string(),
        part: part.to_string(),
        descriptor_set_id: row.id.clone(),
        descriptor_sha256: row.sha256.clone(),
        message_type,
        service_name,
        method_name,
        confirmed_at: chrono::Utc::now().to_rfc3339(),
    };
    let saved = aiproxy_db::protobuf::upsert_session_binding(&conn, &binding)
        .map_err(|error| db_error("save protobuf session binding", error))?;
    Ok(session_binding_from_row(&saved))
}

fn delete_protobuf_session_binding_impl(
    state: &AppState,
    input: &DeleteProtobufSessionBindingInput,
) -> Result<bool, String> {
    let session_id = input.session_id.trim();
    if session_id.is_empty() {
        return Err(app_error(ERR_INVALID_INPUT, "sessionId must not be empty."));
    }
    let part = normalize_part(&input.part)?;
    state.delete_protobuf_session_binding(session_id, part)
}

fn decode_session_protobuf_impl(
    state: &AppState,
    input: &DecodeSessionProtobufInput,
) -> Result<ProtobufDecodeResult, String> {
    let session_id = input.session_id.trim();
    if session_id.is_empty() {
        return Err(app_error(ERR_INVALID_INPUT, "sessionId must not be empty."));
    }
    let part = normalize_part(&input.part)?;
    let direction = direction_for_part(part);
    let allow_preview = input.allow_unconfirmed_preview.unwrap_or(false);
    let requested_set_id = input
        .descriptor_set_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let requested_type = input
        .message_type
        .as_deref()
        .map(|value| value.trim().trim_start_matches('.'))
        .filter(|value| !value.is_empty());

    let body_store = state.body_store().as_ref();
    let conn = state.lock_db_for_ipc()?;
    let session = load_completed_session(&conn, body_store, session_id)?;
    if !is_protobuf_session(&session.summary, &session.detail) {
        return Err(app_error_with_details(
            "PROTOBUF_NOT_APPLICABLE",
            "This session is not a Protobuf/gRPC capture; decoding is only available for Protobuf, gRPC and gRPC-Web sessions.",
            serde_json::json!({ "sessionId": session_id }),
        ));
    }
    let binding = aiproxy_db::protobuf::get_session_binding(&conn, session_id, part)
        .map_err(|error| db_error("load protobuf session binding", error))?;
    let descriptor_rows = aiproxy_db::protobuf::list_descriptor_sets(&conn)
        .map_err(|error| db_error("list protobuf descriptor sets", error))?;
    drop(conn);

    let rpc_path = if is_rpc_session(&session.summary, &session.detail) {
        grpc_request_path(&session.summary)
    } else {
        None
    };
    let selection = resolve_decode_selection(
        &descriptor_rows,
        binding.as_ref(),
        rpc_path.as_deref(),
        requested_set_id,
        requested_type,
        part,
        allow_preview,
    )?;

    let body_ref = if part == "request" {
        session.detail.request_body.as_ref()
    } else {
        session.detail.response_body.as_ref()
    };
    let body_state = if part == "request" {
        session.detail.request_body_state
    } else {
        session.detail.response_body_state
    };
    let metadata = build_input_metadata(&session.detail, part, body_ref);
    let BodyReadOutcome {
        bytes,
        availability,
        reason,
    } = read_session_body(body_store, session_id, part, body_ref, body_state)?;

    let mut request = DecodeRequest::new(
        direction,
        metadata,
        bytes.as_deref(),
        Some(&selection.parsed),
    );
    request.rpc_path = rpc_path.as_deref();
    request.body_availability = availability;
    request.body_availability_reason = reason;
    request.requested_descriptor_set_id = Some(selection.requested_set_id.as_str());
    request.requested_message_type = Some(selection.requested_type.as_str());
    request.binding = selection.confirmed.as_ref();
    request.allow_unconfirmed_preview = selection.confirmed.is_none();
    request.projection_mode = ProjectionMode::RedactedText;
    request.limits = DecodeLimits::default();

    decode_protobuf(&request, &SensitiveKeyRedactor).map_err(protobuf_error_to_app_error)
}

fn list_session_completion_records_impl(
    state: &AppState,
) -> Result<Vec<SessionCompletionRecord>, String> {
    state.list_session_completion_records()
}

// ---------------------------------------------------------------------------
// Tauri command wrappers
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_protobuf_descriptor_sets(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ProtobufDescriptorSetSummary>, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_protobuf_descriptor_sets", move || {
        list_protobuf_descriptor_sets_impl(state.as_ref())
    })
    .await
}

#[tauri::command]
pub async fn import_protobuf_descriptor_set(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
) -> Result<Option<ImportProtobufDescriptorSetResult>, String> {
    use tauri_plugin_dialog::DialogExt;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Protobuf descriptor set", &["pb", "protoset"])
        .set_title(DESCRIPTOR_DIALOG_TITLE)
        .pick_file(move |picked| {
            let _ = tx.send(picked);
        });
    let Some(picked) = rx
        .await
        .map_err(|error| app_error(ERR_INTERNAL, format!("dialog channel closed: {error}")))?
    else {
        return Ok(None);
    };
    let path_buf = picked.into_path().map_err(|_| {
        app_error(
            ERR_INVALID_INPUT,
            "The selected descriptor set is not a local file.",
        )
    })?;
    let state = Arc::clone(state.inner());
    let result = run_blocking_command("import_protobuf_descriptor_set", move || {
        let (file_name, bytes) = read_descriptor_import_file(&path_buf)?;
        import_protobuf_descriptor_bytes_impl(state.as_ref(), &file_name, &bytes)
    })
    .await?;
    Ok(Some(result))
}

#[tauri::command]
pub async fn delete_protobuf_descriptor_set(
    input: DescriptorSetIdInput,
    state: State<'_, Arc<AppState>>,
) -> Result<bool, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("delete_protobuf_descriptor_set", move || {
        delete_protobuf_descriptor_set_impl(state.as_ref(), &input)
    })
    .await
}

#[tauri::command]
pub async fn list_protobuf_message_types(
    input: DescriptorSetIdInput,
    state: State<'_, Arc<AppState>>,
) -> Result<ProtobufMessageTypes, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_protobuf_message_types", move || {
        list_protobuf_message_types_impl(state.as_ref(), &input)
    })
    .await
}

#[tauri::command]
pub async fn list_protobuf_session_bindings(
    input: Option<ListProtobufSessionBindingsInput>,
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ProtobufSessionBinding>, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_protobuf_session_bindings", move || {
        list_protobuf_session_bindings_impl(state.as_ref(), input.as_ref())
    })
    .await
}

#[tauri::command]
pub async fn confirm_protobuf_session_binding(
    input: ConfirmProtobufSessionBindingInput,
    state: State<'_, Arc<AppState>>,
) -> Result<ProtobufSessionBinding, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("confirm_protobuf_session_binding", move || {
        confirm_protobuf_session_binding_impl(state.as_ref(), &input)
    })
    .await
}

#[tauri::command]
pub async fn delete_protobuf_session_binding(
    input: DeleteProtobufSessionBindingInput,
    state: State<'_, Arc<AppState>>,
) -> Result<bool, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("delete_protobuf_session_binding", move || {
        delete_protobuf_session_binding_impl(state.as_ref(), &input)
    })
    .await
}

#[tauri::command]
pub async fn decode_session_protobuf(
    input: DecodeSessionProtobufInput,
    state: State<'_, Arc<AppState>>,
) -> Result<ProtobufDecodeResult, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("decode_session_protobuf", move || {
        decode_session_protobuf_impl(state.as_ref(), &input)
    })
    .await
}

#[tauri::command]
pub async fn list_session_completion_records(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<SessionCompletionRecord>, String> {
    let state = Arc::clone(state.inner());
    run_blocking_command("list_session_completion_records", move || {
        list_session_completion_records_impl(state.as_ref())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bootstrap::converters::{detail_row_to_proxy, proxy_detail_to_row};
    use crate::bootstrap::SessionEventRecord;
    use aiproxy_db::sessions::SessionDetailRow;
    use aiproxy_protobuf::{
        BodyLayerSource, StatusState, Termination, TerminationTrust, TypeResolution,
    };
    use aiproxy_proxy_core::SessionFailure;
    use prost::Message as _;
    use prost_types::{
        field_descriptor_proto::{Label, Type},
        DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
        MethodDescriptorProto, ServiceDescriptorProto,
    };
    use std::sync::Mutex;

    // ------------------------------------------------------------------
    // Synthetic descriptor sets and gRPC frames
    // ------------------------------------------------------------------

    fn field(
        name: &str,
        number: i32,
        kind: Type,
        label: Label,
        type_name: Option<&str>,
    ) -> FieldDescriptorProto {
        FieldDescriptorProto {
            name: Some(name.into()),
            number: Some(number),
            label: Some(label as i32),
            r#type: Some(kind as i32),
            type_name: type_name.map(str::to_string),
            json_name: Some(name.into()),
            ..Default::default()
        }
    }

    fn message(name: &str, fields: Vec<FieldDescriptorProto>) -> DescriptorProto {
        DescriptorProto {
            name: Some(name.into()),
            field: fields,
            ..Default::default()
        }
    }

    fn service(methods: Vec<MethodDescriptorProto>) -> ServiceDescriptorProto {
        ServiceDescriptorProto {
            name: Some("EchoService".into()),
            method: methods,
            ..Default::default()
        }
    }

    fn method(
        name: &str,
        input: &str,
        output: &str,
        server_streaming: bool,
    ) -> MethodDescriptorProto {
        MethodDescriptorProto {
            name: Some(name.into()),
            input_type: Some(input.into()),
            output_type: Some(output.into()),
            server_streaming: Some(server_streaming),
            ..Default::default()
        }
    }

    /// Primary descriptor: `test.EchoService/Unary` (EchoRequest -> EchoResponse)
    /// and `test.EchoService/Alt` (OtherRequest -> OtherResponse).
    fn primary_descriptor_bytes() -> Vec<u8> {
        FileDescriptorSet {
            file: vec![FileDescriptorProto {
                name: Some("echo.proto".into()),
                package: Some("test".into()),
                syntax: Some("proto3".into()),
                message_type: vec![
                    message(
                        "EchoRequest",
                        vec![
                            field("text", 1, Type::String, Label::Optional, None),
                            field("count", 2, Type::Int32, Label::Optional, None),
                        ],
                    ),
                    message(
                        "EchoResponse",
                        vec![
                            field("text", 1, Type::String, Label::Optional, None),
                            field("id", 2, Type::Int64, Label::Optional, None),
                            field("secret", 3, Type::String, Label::Optional, None),
                        ],
                    ),
                    message(
                        "OtherRequest",
                        vec![field("value", 1, Type::String, Label::Optional, None)],
                    ),
                    message(
                        "OtherResponse",
                        vec![field("value", 1, Type::String, Label::Optional, None)],
                    ),
                ],
                service: vec![service(vec![
                    method("Unary", ".test.EchoRequest", ".test.EchoResponse", false),
                    method("Alt", ".test.OtherRequest", ".test.OtherResponse", false),
                ])],
                ..Default::default()
            }],
        }
        .encode_to_vec()
    }

    /// Second descriptor defining the same RPC path with different message
    /// shapes, used for ambiguity and mismatched-binding tests.
    fn alternate_descriptor_bytes() -> Vec<u8> {
        FileDescriptorSet {
            file: vec![FileDescriptorProto {
                name: Some("alternate.proto".into()),
                package: Some("test".into()),
                syntax: Some("proto3".into()),
                message_type: vec![
                    message(
                        "EchoRequest",
                        vec![field("alt", 1, Type::String, Label::Optional, None)],
                    ),
                    message(
                        "EchoResponse",
                        vec![field("alt", 1, Type::String, Label::Optional, None)],
                    ),
                ],
                service: vec![service(vec![method(
                    "Unary",
                    ".test.EchoRequest",
                    ".test.EchoResponse",
                    false,
                )])],
                ..Default::default()
            }],
        }
        .encode_to_vec()
    }

    fn push_string_field(output: &mut Vec<u8>, tag: u8, value: &str) {
        output.push(tag);
        prost::encoding::encode_varint(value.len() as u64, output);
        output.extend_from_slice(value.as_bytes());
    }

    fn push_varint_field(output: &mut Vec<u8>, tag: u8, value: u64) {
        output.push(tag);
        prost::encoding::encode_varint(value, output);
    }

    fn echo_request_payload(text: &str, count: i32) -> Vec<u8> {
        let mut output = Vec::new();
        push_string_field(&mut output, 0x0a, text);
        push_varint_field(&mut output, 0x10, count as u64);
        output
    }

    fn echo_response_payload(text: &str, id: i64, secret: &str) -> Vec<u8> {
        let mut output = Vec::new();
        push_string_field(&mut output, 0x0a, text);
        push_varint_field(&mut output, 0x10, id as u64);
        push_string_field(&mut output, 0x1a, secret);
        output
    }

    fn field_one_payload(value: &str) -> Vec<u8> {
        let mut output = Vec::new();
        push_string_field(&mut output, 0x0a, value);
        output
    }

    fn grpc_frame(payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0u8];
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(payload);
        frame
    }

    // ------------------------------------------------------------------
    // State / session / error helpers
    // ------------------------------------------------------------------

    fn test_state() -> (AppState, tempfile::TempDir) {
        let conn = aiproxy_db::connection::open_in_memory().expect("in-memory DB");
        let dir = tempfile::tempdir().expect("tempdir");
        let body_store = Arc::new(BodyStore::new(dir.path().join("bodies")));
        body_store.ensure_dir().unwrap();
        (AppState::new(Arc::new(Mutex::new(conn)), body_store), dir)
    }

    fn error_payload(error: &str) -> serde_json::Value {
        serde_json::from_str(error).expect("structured JSON error payload")
    }

    fn error_code(error: &str) -> String {
        error_payload(error)["code"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn header(name: &str, value: &str) -> ProxyHeaderEntry {
        ProxyHeaderEntry {
            name: name.into(),
            value: value.into(),
            is_pseudo: None,
        }
    }

    fn grpc_summary(id: &str, rpc_path: &str) -> ProxySessionSummary {
        ProxySessionSummary {
            id: id.into(),
            method: "POST".into(),
            host: "grpc.example.com".into(),
            path: rpc_path.into(),
            protocol: "HTTP/2".into(),
            scheme: "https".into(),
            http_version: "2".into(),
            transport_protocol: "tcp".into(),
            application_protocol: "grpc".into(),
            started_at: "2026-12-20T10:00:00Z".into(),
            finished_at: "2026-12-20T10:00:01Z".into(),
            duration_ms: 100,
            size_bytes: 128,
            status_code: 200,
            url: format!("https://grpc.example.com{rpc_path}"),
            response_mime_type: Some("application/grpc".into()),
            failure: None,
        }
    }

    fn http_summary(
        id: &str,
        status_code: u16,
        failure: Option<SessionFailure>,
    ) -> ProxySessionSummary {
        ProxySessionSummary {
            id: id.into(),
            method: "GET".into(),
            host: "api.example.com".into(),
            path: "/api/items".into(),
            protocol: "HTTP/1.1".into(),
            scheme: "https".into(),
            http_version: "1.1".into(),
            transport_protocol: "tcp".into(),
            application_protocol: "http".into(),
            started_at: "2026-12-20T10:00:00Z".into(),
            finished_at: "2026-12-20T10:00:01Z".into(),
            duration_ms: 10,
            size_bytes: 0,
            status_code,
            url: "https://api.example.com/api/items".into(),
            response_mime_type: Some("application/json".into()),
            failure,
        }
    }

    fn base_detail(summary: &ProxySessionSummary) -> ProxySessionDetail {
        ProxySessionDetail {
            client_address: None,
            cookies: Vec::new(),
            id: summary.id.clone(),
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
            summary: summary.clone(),
            script_traces: Vec::new(),
            throttle_traces: Vec::new(),
            timing: None,
            timing_source: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
            failure: None,
        }
    }

    fn base_grpc_detail(summary: &ProxySessionSummary) -> ProxySessionDetail {
        let mut detail = base_detail(summary);
        detail.request_headers = vec![header("content-type", "application/grpc")];
        detail.response_headers = vec![header("content-type", "application/grpc")];
        detail
    }

    fn base_http_detail(summary: &ProxySessionSummary) -> ProxySessionDetail {
        let mut detail = base_detail(summary);
        detail.request_headers = vec![header("content-type", "application/json")];
        detail.response_headers = vec![header("content-type", "application/json")];
        detail
    }

    fn persist_detail(state: &AppState, detail: &ProxySessionDetail) {
        let summary_row = crate::bootstrap::converters::proxy_summary_to_row(&detail.summary);
        let detail_row = proxy_detail_to_row(detail, state.body_store().as_ref());
        let conn = state.lock_db_for_ipc().unwrap();
        aiproxy_db::sessions::upsert_session(&conn, &summary_row, &detail_row).unwrap();
    }

    fn import_descriptor(state: &AppState, bytes: &[u8], file_name: &str) -> String {
        import_protobuf_descriptor_bytes_impl(state, file_name, bytes)
            .expect("descriptor import succeeds")
            .descriptor_set
            .id
    }

    fn confirm_input(
        session_id: &str,
        part: &str,
        descriptor_set_id: &str,
        message_type: &str,
    ) -> ConfirmProtobufSessionBindingInput {
        ConfirmProtobufSessionBindingInput {
            session_id: session_id.into(),
            part: part.into(),
            descriptor_set_id: descriptor_set_id.into(),
            message_type: message_type.into(),
            service_name: None,
            method_name: None,
        }
    }

    fn decode_input(
        session_id: &str,
        part: &str,
        descriptor_set_id: Option<&str>,
        message_type: Option<&str>,
        allow_unconfirmed_preview: Option<bool>,
    ) -> DecodeSessionProtobufInput {
        DecodeSessionProtobufInput {
            session_id: session_id.into(),
            part: part.into(),
            descriptor_set_id: descriptor_set_id.map(str::to_string),
            message_type: message_type.map(str::to_string),
            allow_unconfirmed_preview,
        }
    }

    fn completion_sequence(state: &AppState, session_id: &str) -> Option<i64> {
        use aiproxy_db::rusqlite::OptionalExtension;
        let conn = state.lock_db_for_ipc().unwrap();
        conn.query_row(
            "SELECT sequence FROM session_completions WHERE session_id = ?1",
            [session_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .unwrap()
    }

    // ------------------------------------------------------------------
    // Descriptor import / summary tests
    // ------------------------------------------------------------------

    #[test]
    fn import_validates_limits_deduplicates_and_lists_summaries() {
        let (state, _dir) = test_state();
        let bytes = primary_descriptor_bytes();
        let imported = import_protobuf_descriptor_bytes_impl(&state, "echo.pb", &bytes).unwrap();
        assert!(!imported.duplicate);
        let summary = &imported.descriptor_set;
        assert_eq!(summary.name, "echo");
        assert_eq!(summary.file_name, "echo.pb");
        assert_eq!(summary.sha256.len(), 64);
        assert_eq!(summary.size_bytes, bytes.len());
        assert!(!summary.created_at.is_empty());
        assert_eq!(summary.file_count, 1);
        assert_eq!(summary.message_count, 4);
        assert_eq!(summary.service_count, 1);
        assert_eq!(summary.package_names, vec!["test".to_string()]);
        assert_eq!(summary.file_names, vec!["echo.proto".to_string()]);
        let paths: Vec<&str> = summary.methods.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["/test.EchoService/Alt", "/test.EchoService/Unary"]
        );
        let unary = summary
            .methods
            .iter()
            .find(|method| method.method == "Unary")
            .unwrap();
        assert_eq!(unary.service, "test.EchoService");
        assert_eq!(unary.input_type, "test.EchoRequest");
        assert_eq!(unary.output_type, "test.EchoResponse");
        assert!(!unary.client_streaming);
        assert!(!unary.server_streaming);

        // sha256 dedupe returns the original record, not the new file metadata.
        let duplicate =
            import_protobuf_descriptor_bytes_impl(&state, "renamed.protoset", &bytes).unwrap();
        assert!(duplicate.duplicate);
        assert_eq!(duplicate.descriptor_set.id, summary.id);
        assert_eq!(duplicate.descriptor_set.name, "echo");
        assert_eq!(duplicate.descriptor_set.file_name, "echo.pb");
        let listed = list_protobuf_descriptor_sets_impl(&state).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, summary.id);

        let error = import_protobuf_descriptor_bytes_impl(&state, "bad.pb", b"not a descriptor")
            .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_DESCRIPTOR_INVALID");
        let too_large = vec![0u8; MAX_DESCRIPTOR_IMPORT_BYTES + 1];
        let error =
            import_protobuf_descriptor_bytes_impl(&state, "big.pb", &too_large).unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_DESCRIPTOR_TOO_LARGE");

        let types = list_protobuf_message_types_impl(
            &state,
            &DescriptorSetIdInput {
                descriptor_set_id: summary.id.clone(),
            },
        )
        .unwrap();
        assert_eq!(types.descriptor_set_id, summary.id);
        assert_eq!(
            types.message_types,
            vec![
                "test.EchoRequest",
                "test.EchoResponse",
                "test.OtherRequest",
                "test.OtherResponse"
            ]
        );
        let error = list_protobuf_message_types_impl(
            &state,
            &DescriptorSetIdInput {
                descriptor_set_id: "missing-set".into(),
            },
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_DESCRIPTOR_NOT_FOUND");
    }

    #[test]
    fn descriptor_file_validation_and_corrupt_rows_are_structured_errors() {
        let (state, dir) = test_state();
        let bytes = primary_descriptor_bytes();
        let pb_path = dir.path().join("echo.pb");
        std::fs::write(&pb_path, &bytes).unwrap();
        let (file_name, read) = read_descriptor_import_file(&pb_path).unwrap();
        assert_eq!(file_name, "echo.pb");
        assert_eq!(read, bytes);
        let imported = import_protobuf_descriptor_bytes_impl(&state, &file_name, &read).unwrap();
        assert!(!imported.duplicate);

        let wrong_extension = dir.path().join("echo.txt");
        std::fs::write(&wrong_extension, &bytes).unwrap();
        let error = read_descriptor_import_file(&wrong_extension).unwrap_err();
        assert_eq!(error_code(&error), "INVALID_INPUT");

        let oversized = dir.path().join("big.pb");
        std::fs::write(&oversized, vec![0u8; MAX_DESCRIPTOR_IMPORT_BYTES + 1]).unwrap();
        let error = read_descriptor_import_file(&oversized).unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_DESCRIPTOR_TOO_LARGE");

        // A stored row whose bytes no longer parse must fail listing with a
        // structured error instead of being silently skipped.
        let garbage = b"corrupt descriptor bytes".to_vec();
        let corrupt = DescriptorSetRow {
            id: "corrupt-set".into(),
            name: "corrupt".into(),
            file_name: "corrupt.pb".into(),
            sha256: hex_sha256(&garbage),
            size_bytes: garbage.len(),
            descriptor_bytes: garbage,
            created_at: "2026-12-20T00:00:00Z".into(),
        };
        let conn = state.lock_db_for_ipc().unwrap();
        aiproxy_db::protobuf::insert_descriptor_set(&conn, &corrupt).unwrap();
        drop(conn);
        let error = list_protobuf_descriptor_sets_impl(&state).unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_DESCRIPTOR_INVALID");
        assert_eq!(
            error_payload(&error)["details"]["descriptorSetId"],
            "corrupt-set"
        );
    }

    // ------------------------------------------------------------------
    // Session-level confirmation tests
    // ------------------------------------------------------------------

    #[test]
    fn confirm_binding_validates_completion_descriptor_and_method_direction() {
        let (state, _dir) = test_state();
        let descriptor_id = import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");

        // Pending rows already carry finished_at but have no completion record.
        let mut pending = grpc_summary("pending-1", "/test.EchoService/Unary");
        pending.status_code = 0;
        persist_detail(&state, &base_grpc_detail(&pending));
        let error = confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("pending-1", "response", &descriptor_id, "test.EchoResponse"),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "SESSION_NOT_COMPLETED");

        let error = confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("missing", "response", &descriptor_id, "test.EchoResponse"),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "SESSION_NOT_FOUND");

        let done = grpc_summary("done-1", "/test.EchoService/Unary");
        persist_detail(&state, &base_grpc_detail(&done));

        let binding = confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("done-1", "response", &descriptor_id, "test.EchoResponse"),
        )
        .unwrap();
        assert_eq!(binding.session_id, "done-1");
        assert_eq!(binding.part, "response");
        assert_eq!(binding.descriptor_set_id, descriptor_id);
        assert_eq!(binding.descriptor_sha256.len(), 64);
        assert_eq!(binding.message_type, "test.EchoResponse");
        assert_eq!(binding.service_name.as_deref(), Some("test.EchoService"));
        assert_eq!(binding.method_name.as_deref(), Some("Unary"));
        assert!(!binding.confirmed_at.is_empty());
        assert!(!binding.binding_version.is_empty());

        let listed = list_protobuf_session_bindings_impl(&state, None).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], binding);
        let filtered = list_protobuf_session_bindings_impl(
            &state,
            Some(&ListProtobufSessionBindingsInput {
                session_id: Some("done-1".into()),
            }),
        )
        .unwrap();
        assert_eq!(filtered.len(), 1);
        let other = list_protobuf_session_bindings_impl(
            &state,
            Some(&ListProtobufSessionBindingsInput {
                session_id: Some("other".into()),
            }),
        )
        .unwrap();
        assert!(other.is_empty());

        let error = confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("done-1", "response", &descriptor_id, "test.Missing"),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_MISSING_TYPE");

        let mut bad_method =
            confirm_input("done-1", "response", &descriptor_id, "test.EchoResponse");
        bad_method.service_name = Some("test.EchoService".into());
        bad_method.method_name = Some("Nope".into());
        let error = confirm_protobuf_session_binding_impl(&state, &bad_method).unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_METHOD_INVALID");

        // Direction mismatch: Unary's request message is EchoRequest, not EchoResponse.
        let error = confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("done-1", "request", &descriptor_id, "test.EchoResponse"),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_METHOD_INVALID");
        assert_eq!(
            error_payload(&error)["details"]["expectedType"],
            "test.EchoRequest"
        );

        // A provided method that does not match the session RPC path is rejected.
        let mut path_mismatch =
            confirm_input("done-1", "response", &descriptor_id, "test.OtherResponse");
        path_mismatch.service_name = Some("test.EchoService".into());
        path_mismatch.method_name = Some("Alt".into());
        let error = confirm_protobuf_session_binding_impl(&state, &path_mismatch).unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_METHOD_INVALID");

        // A completed session with status 0 but a committed terminal failure is decodable.
        let mut failed = grpc_summary("failed-1", "/test.EchoService/Unary");
        failed.status_code = 0;
        failed.failure = Some(SessionFailure::upstream(
            "connect_timeout",
            "The upstream connection timed out.",
        ));
        persist_detail(&state, &base_grpc_detail(&failed));
        let failed_binding = confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("failed-1", "response", &descriptor_id, "test.EchoResponse"),
        )
        .unwrap();
        assert_eq!(failed_binding.session_id, "failed-1");

        // Request-direction confirmation records the input message type.
        let request_binding = confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("done-1", "request", &descriptor_id, "test.EchoRequest"),
        )
        .unwrap();
        assert_eq!(request_binding.message_type, "test.EchoRequest");

        assert!(delete_protobuf_session_binding_impl(
            &state,
            &DeleteProtobufSessionBindingInput {
                session_id: "done-1".into(),
                part: "response".into(),
            },
        )
        .unwrap());
        assert!(!delete_protobuf_session_binding_impl(
            &state,
            &DeleteProtobufSessionBindingInput {
                session_id: "done-1".into(),
                part: "response".into(),
            },
        )
        .unwrap());

        // Deleting the descriptor set cascades every binding that referenced it.
        assert!(delete_protobuf_descriptor_set_impl(
            &state,
            &DescriptorSetIdInput {
                descriptor_set_id: descriptor_id.clone(),
            },
        )
        .unwrap());
        assert!(list_protobuf_session_bindings_impl(&state, None)
            .unwrap()
            .is_empty());
        assert!(!delete_protobuf_descriptor_set_impl(
            &state,
            &DescriptorSetIdInput {
                descriptor_set_id: descriptor_id,
            },
        )
        .unwrap());
    }

    // ------------------------------------------------------------------
    // Decode tests
    // ------------------------------------------------------------------

    fn live_response(payload: Vec<u8>) -> aiproxy_proxy_core::LiveGrpcMessage {
        aiproxy_proxy_core::LiveGrpcMessage {
            info: aiproxy_proxy_core::LiveGrpcFrameInfo {
                sequence: 12,
                part: Direction::Response,
                elapsed_ms: 35,
                index: 7,
                kind: aiproxy_protobuf::FrameKind::Data,
                offset: 125,
                length: payload.len(),
                compressed: false,
                available: true,
            },
            rpc_path: Arc::from("/test.EchoService/Unary"),
            grpc_encoding: "identity",
            payload: payload.into(),
        }
    }

    #[test]
    fn live_inspection_defaults_to_a_bounded_hex_prefix() {
        let (state, _dir) = test_state();
        let message = live_response(vec![0xab; 1025]);

        let detail = live::frame_detail(&state, &message, false, None).unwrap();

        let json = serde_json::to_value(detail).unwrap();
        assert_eq!(json, serde_json::json!({ "hex": "ab".repeat(1024) }));
    }

    #[test]
    fn live_candidate_uses_response_schema_and_redaction_without_a_binding() {
        let (state, _dir) = test_state();
        let id = import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");
        let message = live_response(echo_response_payload("hi", 11, "synthetic"));

        let detail = live::frame_detail(&state, &message, true, None).unwrap();

        let json = serde_json::to_value(detail).unwrap();
        let preview = &json["preview"];
        assert_eq!(preview["descriptorSetId"], id);
        assert_eq!(preview["messageType"], "test.EchoResponse");
        assert_eq!(preview["frame"]["index"], 7);
        assert_eq!(preview["frame"]["offset"], 125);
        assert_eq!(preview["frame"]["decoded"]["text"], "hi");
        assert_eq!(preview["frame"]["decoded"]["secret"], "[REDACTED]");
        assert!(preview.get("termination").is_none());
    }

    #[test]
    fn live_candidate_rebases_frame_error_offsets_to_the_original_transport() {
        let (state, _dir) = test_state();
        import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");
        let message = live_response(vec![0xff]);

        let detail = live::frame_detail(&state, &message, true, None).unwrap();

        let json = serde_json::to_value(detail).unwrap();
        assert_eq!(json["preview"]["frame"]["offset"], 125);
        assert_eq!(json["preview"]["frame"]["error"]["offset"], 125);
    }

    #[test]
    fn live_ambiguous_method_returns_hex_and_an_error_code() {
        let (state, _dir) = test_state();
        import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");
        import_descriptor(&state, &alternate_descriptor_bytes(), "other.pb");
        let message = live_response(field_one_payload("hi"));

        let detail = live::frame_detail(&state, &message, true, None).unwrap();

        assert_eq!(
            serde_json::to_value(detail).unwrap(),
            serde_json::json!({ "hex": "0a026869", "previewError": "PROTOBUF_TYPE_AMBIGUOUS" })
        );
    }

    #[test]
    fn decode_confirmed_session_uses_binding_and_reports_coverage_and_termination() {
        let (state, _dir) = test_state();
        let descriptor_id = import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");
        let summary = grpc_summary("grpc-1", "/test.EchoService/Unary");
        let mut detail = base_grpc_detail(&summary);
        let request_bytes = grpc_frame(&echo_request_payload("hello", 7));
        let response_bytes = grpc_frame(&echo_response_payload("world", 42, "hunter2"));
        detail.request_body = Some(ProxyBodyReference::from_decoded_bytes(
            request_bytes.clone(),
            Some("application/grpc".into()),
            request_bytes.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            response_bytes.clone(),
            Some("application/grpc".into()),
            response_bytes.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        detail.trailers = Some(vec![header("grpc-status", "0")]);
        persist_detail(&state, &detail);

        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("grpc-1", "response", &descriptor_id, "test.EchoResponse"),
        )
        .unwrap();
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("grpc-1", "request", &descriptor_id, "test.EchoRequest"),
        )
        .unwrap();

        let response = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-1", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(response.resolution, TypeResolution::Confirmed);
        let selection = response.selection.as_ref().unwrap();
        assert_eq!(
            selection.descriptor_set_id.as_deref(),
            Some(descriptor_id.as_str())
        );
        assert_eq!(selection.message_type.as_deref(), Some("test.EchoResponse"));
        assert_eq!(selection.source.as_deref(), Some("sessionBinding"));
        assert_eq!(response.frames.len(), 1);
        let decoded = response.frames[0].decoded.as_ref().unwrap();
        assert_eq!(decoded["text"], "world");
        assert_eq!(decoded["id"], "42");
        assert_eq!(decoded["secret"], "[REDACTED]");
        assert_eq!(response.body_availability, BodyAvailability::Present);
        assert!(response.body_coverage.complete);
        assert!(!response.partial);
        assert_eq!(response.status.state, StatusState::Ok);
        assert_eq!(response.status.code, Some(0));
        assert_eq!(response.termination.trust(), Some(TerminationTrust::Valid));
        let json = serde_json::to_string(&response).unwrap();
        assert!(!json.contains("hunter2"));

        let request = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-1", "request", None, None, None),
        )
        .unwrap();
        assert_eq!(request.resolution, TypeResolution::Confirmed);
        let decoded = request.frames[0].decoded.as_ref().unwrap();
        assert_eq!(decoded["text"], "hello");
        assert_eq!(decoded["count"], 7);
        assert_eq!(request.termination, Termination::NotApplicable);
        assert!(request.body_coverage.complete);
        assert!(!request.partial);
    }

    #[test]
    fn decode_rejects_pending_and_accepts_committed_status_zero_failure() {
        let (state, _dir) = test_state();
        import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");

        let mut pending = grpc_summary("pending-decode", "/test.EchoService/Unary");
        pending.status_code = 0;
        let mut pending_detail = base_grpc_detail(&pending);
        let frame = grpc_frame(&echo_response_payload("partial", 1, "x"));
        pending_detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            frame.clone(),
            Some("application/grpc".into()),
            frame.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &pending_detail);
        assert!(!pending.finished_at.is_empty());
        let error = decode_session_protobuf_impl(
            &state,
            &decode_input("pending-decode", "response", None, None, Some(true)),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "SESSION_NOT_COMPLETED");

        let mut failed = grpc_summary("failed-decode", "/test.EchoService/Unary");
        failed.status_code = 0;
        failed.failure = Some(SessionFailure::upstream(
            "connect_timeout",
            "The upstream connection timed out.",
        ));
        let mut failed_detail = base_grpc_detail(&failed);
        let frame = grpc_frame(&echo_response_payload("failed", 9, "x"));
        failed_detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            frame.clone(),
            Some("application/grpc".into()),
            frame.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &failed_detail);

        // A candidate without preview is rejected; with preview it decodes.
        let error = decode_session_protobuf_impl(
            &state,
            &decode_input("failed-decode", "response", None, None, Some(false)),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_TYPE_UNCONFIRMED");
        assert_eq!(
            error_payload(&error)["details"]["resolution"],
            "unconfirmedType"
        );
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("failed-decode", "response", None, None, Some(true)),
        )
        .unwrap();
        assert_eq!(result.resolution, TypeResolution::Candidate);
        assert_eq!(result.frames[0].decoded.as_ref().unwrap()["text"], "failed");
        assert_eq!(result.body_availability, BodyAvailability::Present);
        assert!(result.body_coverage.complete);
        assert!(!result.partial);

        let history = list_session_completion_records_impl(&state).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|record| record.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["failed-decode"]
        );
    }

    #[test]
    fn decode_parameter_mismatch_only_previews_and_never_confirms() {
        let (state, _dir) = test_state();
        let primary_id = import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");
        let alternate_id =
            import_descriptor(&state, &alternate_descriptor_bytes(), "alternate.protoset");
        let summary = grpc_summary("grpc-mismatch", "/test.EchoService/Unary");
        let mut detail = base_grpc_detail(&summary);
        let frame = grpc_frame(&field_one_payload("alt"));
        detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            frame.clone(),
            Some("application/grpc".into()),
            frame.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-mismatch",
                "response",
                &primary_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();

        // Same descriptor set, different message type: never confirmed.
        let error = decode_session_protobuf_impl(
            &state,
            &decode_input(
                "grpc-mismatch",
                "response",
                Some(&primary_id),
                Some("test.OtherResponse"),
                Some(false),
            ),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_TYPE_UNCONFIRMED");
        assert_eq!(
            error_payload(&error)["details"]["candidates"][0]["messageType"],
            "test.OtherResponse"
        );
        let preview = decode_session_protobuf_impl(
            &state,
            &decode_input(
                "grpc-mismatch",
                "response",
                Some(&primary_id),
                Some("test.OtherResponse"),
                Some(true),
            ),
        )
        .unwrap();
        assert_eq!(preview.resolution, TypeResolution::Candidate);
        assert_eq!(
            preview.selection.as_ref().unwrap().message_type.as_deref(),
            Some("test.OtherResponse")
        );
        assert_eq!(preview.frames[0].decoded.as_ref().unwrap()["value"], "alt");

        // Different descriptor set: candidate preview uses that descriptor and
        // its schema, never the confirmed binding.
        let error = decode_session_protobuf_impl(
            &state,
            &decode_input(
                "grpc-mismatch",
                "response",
                Some(&alternate_id),
                Some("test.EchoResponse"),
                Some(false),
            ),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_TYPE_UNCONFIRMED");
        let preview = decode_session_protobuf_impl(
            &state,
            &decode_input(
                "grpc-mismatch",
                "response",
                Some(&alternate_id),
                Some("test.EchoResponse"),
                Some(true),
            ),
        )
        .unwrap();
        assert_eq!(preview.resolution, TypeResolution::Candidate);
        let selection = preview.selection.as_ref().unwrap();
        assert_eq!(
            selection.descriptor_set_id.as_deref(),
            Some(alternate_id.as_str())
        );
        assert_ne!(selection.source.as_deref(), Some("sessionBinding"));
        assert_eq!(preview.frames[0].decoded.as_ref().unwrap()["alt"], "alt");

        // Omitting parameters still confirms the exact binding.
        let confirmed = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-mismatch", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(confirmed.resolution, TypeResolution::Confirmed);
        assert_eq!(confirmed.frames[0].decoded.as_ref().unwrap()["text"], "alt");
    }

    #[test]
    fn decode_candidate_ambiguity_raw_protobuf_and_not_applicable_rules() {
        let (state, _dir) = test_state();
        let primary_id = import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");
        let summary = grpc_summary("grpc-candidate", "/test.EchoService/Unary");
        let mut detail = base_grpc_detail(&summary);
        let frame = grpc_frame(&echo_response_payload("world", 1, "x"));
        detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            frame.clone(),
            Some("application/grpc".into()),
            frame.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &detail);

        let error = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-candidate", "response", None, None, Some(false)),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_TYPE_UNCONFIRMED");
        assert_eq!(
            error_payload(&error)["details"]["candidates"][0]["descriptorSetId"],
            primary_id
        );
        let candidate = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-candidate", "response", None, None, Some(true)),
        )
        .unwrap();
        assert_eq!(candidate.resolution, TypeResolution::Candidate);
        let selection = candidate.selection.as_ref().unwrap();
        assert_eq!(
            selection.descriptor_set_id.as_deref(),
            Some(primary_id.as_str())
        );
        assert_eq!(selection.message_type.as_deref(), Some("test.EchoResponse"));
        assert_eq!(selection.service.as_deref(), Some("test.EchoService"));
        assert_eq!(selection.method.as_deref(), Some("Unary"));
        assert_eq!(selection.source, None);
        assert_eq!(
            candidate.frames[0].decoded.as_ref().unwrap()["text"],
            "world"
        );

        // Importing a second set for the same RPC path makes the path ambiguous.
        let alternate_id =
            import_descriptor(&state, &alternate_descriptor_bytes(), "alternate.protoset");
        let error = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-candidate", "response", None, None, Some(true)),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_TYPE_AMBIGUOUS");
        let candidates = error_payload(&error)["details"]["candidates"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(candidates.len(), 2);
        let ids: Vec<&str> = candidates
            .iter()
            .map(|candidate| candidate["descriptorSetId"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&primary_id.as_str()));
        assert!(ids.contains(&alternate_id.as_str()));

        // Raw Protobuf: never auto-guessed, explicit descriptor + type required.
        let raw = http_summary("raw-1", 200, None);
        let mut raw = ProxySessionSummary {
            response_mime_type: Some("application/x-protobuf".into()),
            path: "/raw/echo".into(),
            url: "https://api.example.com/raw/echo".into(),
            ..raw
        };
        raw.protocol = "HTTP/1.1".into();
        let mut raw_detail = base_detail(&raw);
        raw_detail.request_headers = vec![header("content-type", "application/x-protobuf")];
        raw_detail.response_headers = vec![header("content-type", "application/x-protobuf")];
        let raw_payload = echo_response_payload("raw", 5, "s");
        raw_detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            raw_payload.clone(),
            Some("application/x-protobuf".into()),
            raw_payload.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &raw_detail);

        let error = decode_session_protobuf_impl(
            &state,
            &decode_input("raw-1", "response", None, None, Some(true)),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_MISSING_DESCRIPTOR");
        let error = decode_session_protobuf_impl(
            &state,
            &decode_input(
                "raw-1",
                "response",
                None,
                Some("test.EchoResponse"),
                Some(true),
            ),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_MISSING_DESCRIPTOR");

        let error = decode_session_protobuf_impl(
            &state,
            &decode_input(
                "raw-1",
                "response",
                Some(&primary_id),
                Some("test.EchoResponse"),
                Some(false),
            ),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_TYPE_UNCONFIRMED");
        let raw_candidate = decode_session_protobuf_impl(
            &state,
            &decode_input(
                "raw-1",
                "response",
                Some(&primary_id),
                Some("test.EchoResponse"),
                Some(true),
            ),
        )
        .unwrap();
        assert_eq!(raw_candidate.resolution, TypeResolution::Candidate);
        assert_eq!(
            raw_candidate.frames[0].decoded.as_ref().unwrap()["text"],
            "raw"
        );
        assert_eq!(raw_candidate.termination, Termination::NotApplicable);

        // Confirming the raw session makes the same decode confirmed.
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("raw-1", "response", &primary_id, "test.EchoResponse"),
        )
        .unwrap();
        let confirmed = decode_session_protobuf_impl(
            &state,
            &decode_input("raw-1", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(confirmed.resolution, TypeResolution::Confirmed);
        assert_eq!(confirmed.termination, Termination::NotApplicable);

        // Non-Protobuf sessions are rejected before decoding.
        let json = http_summary("json-1", 200, None);
        persist_detail(&state, &base_http_detail(&json));
        let error = decode_session_protobuf_impl(
            &state,
            &decode_input("json-1", "response", None, None, Some(true)),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "PROTOBUF_NOT_APPLICABLE");
    }

    #[test]
    fn decode_body_availability_states_http_layer_and_trailers() {
        let (state, _dir) = test_state();
        let descriptor_id = import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");

        // 1. Budget-dropped body: capture-store persists the dropped marker.
        let dropped = grpc_summary("grpc-dropped", "/test.EchoService/Unary");
        let mut dropped_detail = base_grpc_detail(&dropped);
        dropped_detail.response_body = None;
        dropped_detail.response_body_state = Some(BodyCaptureState::Dropped);
        dropped_detail
            .response_headers
            .push(header("grpc-status", "0"));
        persist_detail(&state, &dropped_detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-dropped",
                "response",
                &descriptor_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-dropped", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(result.body_availability, BodyAvailability::BodyUnavailable);
        assert_eq!(
            result.body_availability_reason.as_deref(),
            Some("captureBodyDropped")
        );
        assert!(result.frames.is_empty());
        assert!(!result.body_coverage.complete);
        assert!(result.body_coverage.reasons.body_unavailable);
        assert!(result.partial);
        assert_eq!(result.status.code, Some(0));
        assert_eq!(result.termination.trust(), Some(TerminationTrust::Invalid));

        // 2. Legacy row without a state column or body reference: unknown, not empty.
        let legacy_summary = grpc_summary("grpc-legacy", "/test.EchoService/Unary");
        let summary_row = crate::bootstrap::converters::proxy_summary_to_row(&legacy_summary);
        let legacy_row = SessionDetailRow {
            id: "grpc-legacy-detail".into(),
            session_summary_id: "grpc-legacy".into(),
            query_params: "[]".into(),
            cookies: "[]".into(),
            request_headers: r#"[{"name":"content-type","value":"application/grpc"}]"#.into(),
            response_headers: r#"[{"name":"content-type","value":"application/grpc"}]"#.into(),
            raw_request: None,
            raw_response: None,
            client_address: None,
            server_ip: None,
            tls_cipher_suite: None,
            tls_protocol: None,
            request_body_ref: None,
            response_body_ref: None,
            timing: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
            failure_message: None,
            request_body_state: None,
            response_body_state: None,
        };
        {
            let conn = state.lock_db_for_ipc().unwrap();
            aiproxy_db::sessions::upsert_session(&conn, &summary_row, &legacy_row).unwrap();
        }
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-legacy",
                "response",
                &descriptor_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-legacy", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(result.body_availability, BodyAvailability::BodyUnavailable);
        assert_eq!(
            result.body_availability_reason.as_deref(),
            Some("captureStateUnknown")
        );
        assert!(!result.body_coverage.complete);
        assert!(result.partial);

        // 3. Proven-empty trailers-only response: empty frames with trusted status.
        let empty = grpc_summary("grpc-empty", "/test.EchoService/Unary");
        let mut empty_detail = base_grpc_detail(&empty);
        empty_detail.response_body = None;
        empty_detail.response_body_state = Some(BodyCaptureState::Empty);
        empty_detail.response_headers = vec![
            header("content-type", "application/grpc"),
            header("grpc-status", "5"),
            header("grpc-message", "not%20found"),
        ];
        persist_detail(&state, &empty_detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-empty",
                "response",
                &descriptor_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-empty", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(result.body_availability, BodyAvailability::ProvablyEmpty);
        assert!(result.frames.is_empty());
        assert!(result.body_coverage.complete);
        assert!(!result.partial);
        assert_eq!(result.status.state, StatusState::Error);
        assert_eq!(result.status.code, Some(5));
        assert_eq!(result.status.message.as_deref(), Some("not found"));
        assert_eq!(result.termination.trust(), Some(TerminationTrust::Valid));

        // 4. Unknown outer Content-Encoding layer: present bytes, no guessing,
        //    coverage incomplete, captured status preserved.
        let unresolved = grpc_summary("grpc-unresolved", "/test.EchoService/Unary");
        let mut unresolved_detail = base_grpc_detail(&unresolved);
        let frame = grpc_frame(&echo_response_payload("world", 1, "x"));
        unresolved_detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            frame.clone(),
            Some("application/grpc".into()),
            frame.len(),
            false,
            false,
            Some(BodyLayerSource::Unknown),
        ));
        unresolved_detail.response_headers = vec![
            header("content-type", "application/grpc"),
            header("content-encoding", "gzip"),
            header("grpc-status", "0"),
        ];
        persist_detail(&state, &unresolved_detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-unresolved",
                "response",
                &descriptor_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-unresolved", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(result.body_availability, BodyAvailability::Present);
        assert!(!result.body_coverage.complete);
        assert!(result.body_coverage.reasons.http_layer_unresolved);
        assert!(result.partial);
        assert!(result.frames.is_empty());
        assert_eq!(result.status.code, Some(0));
        assert_eq!(result.termination.trust(), Some(TerminationTrust::Invalid));

        // 5. Proven decoded layer with the same Content-Encoding header decodes.
        let decoded_summary = grpc_summary("grpc-decoded", "/test.EchoService/Unary");
        let mut decoded_detail = base_grpc_detail(&decoded_summary);
        decoded_detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            frame.clone(),
            Some("application/grpc".into()),
            frame.len(),
            false,
            false,
            Some(BodyLayerSource::Decoded),
        ));
        decoded_detail.response_headers = vec![
            header("content-type", "application/grpc"),
            header("content-encoding", "gzip"),
        ];
        decoded_detail.trailers = Some(vec![header("grpc-status", "0")]);
        persist_detail(&state, &decoded_detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-decoded",
                "response",
                &descriptor_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-decoded", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(result.body_availability, BodyAvailability::Present);
        assert!(result.body_coverage.complete);
        assert!(!result.body_coverage.reasons.http_layer_unresolved);
        assert_eq!(result.frames[0].decoded.as_ref().unwrap()["text"], "world");
        assert_eq!(result.termination.trust(), Some(TerminationTrust::Valid));

        // 6. Capture-truncated bodies keep their decoded prefix but report partial.
        let truncated = grpc_summary("grpc-truncated", "/test.EchoService/Unary");
        let mut truncated_detail = base_grpc_detail(&truncated);
        truncated_detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            frame.clone(),
            Some("application/grpc".into()),
            frame.len() + 100,
            true,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &truncated_detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-truncated",
                "response",
                &descriptor_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-truncated", "response", None, None, None),
        )
        .unwrap();
        assert!(result.body_coverage.reasons.capture_truncated);
        assert!(!result.body_coverage.complete);
        assert!(result.partial);
        assert_eq!(result.frames[0].decoded.as_ref().unwrap()["text"], "world");
    }

    #[test]
    fn decode_enforces_bounded_body_reads_and_supports_file_backed_bodies() {
        let (state, _dir) = test_state();
        let descriptor_id = import_descriptor(&state, &primary_descriptor_bytes(), "echo.pb");

        // Metadata larger than the decode limit is rejected before reading.
        let oversized = grpc_summary("grpc-oversized", "/test.EchoService/Unary");
        let mut oversized_detail = base_grpc_detail(&oversized);
        oversized_detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            vec![0u8; 8],
            Some("application/grpc".into()),
            MAX_PROTOBUF_BODY_BYTES + 1,
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &oversized_detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-oversized",
                "response",
                &descriptor_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();
        let error = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-oversized", "response", None, None, None),
        )
        .unwrap_err();
        assert_eq!(error_code(&error), "BODY_TOO_LARGE");
        assert_eq!(
            error_payload(&error)["details"]["maxBytes"],
            serde_json::json!(MAX_PROTOBUF_BODY_BYTES)
        );

        // File-backed body decode through the bounded range reader.
        let store = state.body_store();
        let frame = grpc_frame(&echo_response_payload("file-backed", 3, "x"));
        let relative = store.write_body("grpc-file", "response", &frame).unwrap();
        let full_path = store.resolve_body_path(&relative);
        let file_summary = grpc_summary("grpc-file", "/test.EchoService/Unary");
        let mut file_detail = base_grpc_detail(&file_summary);
        file_detail.response_body = Some(ProxyBodyReference::from_file_path(
            full_path.to_string_lossy().into_owned(),
            Some("application/grpc".into()),
            None,
            frame.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &file_detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input("grpc-file", "response", &descriptor_id, "test.EchoResponse"),
        )
        .unwrap();
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-file", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(result.body_availability, BodyAvailability::Present);
        assert_eq!(
            result.frames[0].decoded.as_ref().unwrap()["text"],
            "file-backed"
        );

        // A body file that disappears after persistence is reported as
        // bodyUnavailable (with a reason), never as a proven-empty body.
        let missing_summary = grpc_summary("grpc-missing-file", "/test.EchoService/Unary");
        let missing_relative = store
            .write_body("grpc-missing-file", "response", &frame)
            .unwrap();
        let missing_full = store.resolve_body_path(&missing_relative);
        let mut missing_detail = base_grpc_detail(&missing_summary);
        missing_detail.response_body = Some(ProxyBodyReference::from_file_path(
            missing_full.to_string_lossy().into_owned(),
            Some("application/grpc".into()),
            None,
            frame.len(),
            false,
            false,
            Some(BodyLayerSource::Identity),
        ));
        persist_detail(&state, &missing_detail);
        confirm_protobuf_session_binding_impl(
            &state,
            &confirm_input(
                "grpc-missing-file",
                "response",
                &descriptor_id,
                "test.EchoResponse",
            ),
        )
        .unwrap();
        std::fs::remove_file(&missing_full).unwrap();
        let result = decode_session_protobuf_impl(
            &state,
            &decode_input("grpc-missing-file", "response", None, None, None),
        )
        .unwrap();
        assert_eq!(result.body_availability, BodyAvailability::BodyUnavailable);
        assert_eq!(
            result.body_availability_reason.as_deref(),
            Some("bodyReadFailed")
        );
        assert!(result.frames.is_empty());
        assert!(!result.body_coverage.complete);
        assert!(result.partial);

        // Direct bounded-reader checks: chunked file read, actual-size overflow
        // despite a lying metadata size, and a missing file.
        let large_bytes = vec![b'x'; 2 * 1024 * 1024 + 512 * 1024];
        let large_relative = store
            .write_body("bounded", "response", &large_bytes)
            .unwrap();
        let large_path = store.resolve_body_path(&large_relative);
        let large_body = ProxyBodyReference::from_file_path(
            large_path.to_string_lossy().into_owned(),
            None,
            None,
            large_bytes.len(),
            false,
            false,
            None,
        );
        let read = read_body_bounded(store, &large_body, 3 * 1024 * 1024).unwrap();
        assert_eq!(read.len(), large_bytes.len());
        assert_eq!(read, large_bytes);

        let lying_body = ProxyBodyReference::from_file_path(
            large_path.to_string_lossy().into_owned(),
            None,
            None,
            10,
            false,
            false,
            None,
        );
        match read_body_bounded(store, &lying_body, 1024 * 1024) {
            Err(BodyReadError::TooLarge(_)) => {}
            _ => panic!("actual file size above the limit must be rejected"),
        }

        let missing_body = ProxyBodyReference::from_file_path(
            _dir.path()
                .join("bodies")
                .join("missing")
                .join("response.body")
                .to_string_lossy()
                .into_owned(),
            None,
            None,
            10,
            false,
            false,
            None,
        );
        match read_body_bounded(store, &missing_body, 1024) {
            Err(BodyReadError::ReadFailed(_)) => {}
            _ => panic!("a missing body file must be reported as unreadable"),
        }
    }

    // ------------------------------------------------------------------
    // Completion signal tests
    // ------------------------------------------------------------------

    #[test]
    fn completion_signal_skips_failed_batch_item_and_replays_on_retry() {
        tauri::async_runtime::block_on(async {
            let (state, _dir) = test_state();
            let state = Arc::new(state);
            {
                let conn = state.lock_db_for_ipc().unwrap();
                conn.execute_batch(
                    "CREATE TRIGGER reject_fail_detail
                     BEFORE INSERT ON session_details
                     WHEN NEW.session_summary_id = 's-fail'
                     BEGIN SELECT RAISE(ABORT, 'injected detail failure'); END;",
                )
                .unwrap();
            }
            let ok = http_summary("s-ok", 200, None);
            let fail = http_summary("s-fail", 200, None);
            let epoch = state.session_generation();
            let sessions = vec![
                (epoch, base_http_detail(&ok)),
                (epoch, base_http_detail(&fail)),
            ];
            state.upsert_captured_sessions(sessions).await;

            let ok_sequence = completion_sequence(&state, "s-ok")
                .expect("the committed session has a completion sequence");
            assert!(
                completion_sequence(&state, "s-fail").is_none(),
                "the failed write must not leave a completion record"
            );
            {
                let conn = state.lock_db_for_ipc().unwrap();
                assert!(
                    aiproxy_db::session_completion::is_session_completed(&conn, "s-ok").unwrap()
                );
                assert!(
                    !aiproxy_db::session_completion::is_session_completed(&conn, "s-fail").unwrap()
                );
            }
            assert_eq!(
                state.take_session_events(),
                vec![
                    SessionEventRecord::SessionUpsert("s-ok".to_string()),
                    SessionEventRecord::SessionCompleted {
                        session_id: "s-ok".to_string(),
                        sequence: ok_sequence,
                    },
                    SessionEventRecord::SessionUpsert("s-fail".to_string()),
                ],
                "the failed item gets no authoritative completion signal and must not disturb its sibling"
            );

            // Clear the injected failure and retry: the committed retry emits
            // the completion signal it previously could not.
            let fallback = state.read_session_detail("s-fail").unwrap().unwrap();
            assert_eq!(fallback.summary.status_code, 200);
            state
                .lock_db_for_ipc()
                .unwrap()
                .execute_batch("DROP TRIGGER reject_fail_detail;")
                .unwrap();
            let retry = http_summary("s-fail", 204, None);
            state.upsert_session_async(base_http_detail(&retry)).await;
            let committed = state.read_session_detail("s-fail").unwrap().unwrap();
            assert_eq!(committed.summary.status_code, 204);
            let fail_sequence = completion_sequence(&state, "s-fail")
                .expect("the retried session has a completion sequence");
            assert_eq!(
                state.take_session_events(),
                vec![
                    SessionEventRecord::SessionUpsert("s-fail".to_string()),
                    SessionEventRecord::SessionCompleted {
                        session_id: "s-fail".to_string(),
                        sequence: fail_sequence,
                    },
                ]
            );
            assert_eq!(
                list_session_completion_records_impl(&state).unwrap(),
                vec![
                    SessionCompletionRecord {
                        session_id: "s-ok".to_string(),
                        sequence: ok_sequence,
                    },
                    SessionCompletionRecord {
                        session_id: "s-fail".to_string(),
                        sequence: fail_sequence,
                    },
                ]
            );
        });
    }

    #[test]
    fn pending_finished_at_is_not_a_completion_but_terminal_failure_is() {
        tauri::async_runtime::block_on(async {
            let (state, _dir) = test_state();
            let pending = http_summary("s-pending", 0, None);
            assert!(!pending.finished_at.is_empty());
            state.upsert_session_async(base_http_detail(&pending)).await;
            assert!(completion_sequence(&state, "s-pending").is_none());
            assert_eq!(
                state.take_session_events(),
                vec![SessionEventRecord::SessionUpsert("s-pending".to_string())],
                "a pending row with finished_at set must not emit session-completed"
            );

            let failed = http_summary(
                "s-failed",
                0,
                Some(SessionFailure::upstream(
                    "connect_timeout",
                    "The upstream connection timed out.",
                )),
            );
            state.upsert_session_async(base_http_detail(&failed)).await;
            let failed_sequence = completion_sequence(&state, "s-failed")
                .expect("status 0 with a terminal failure still commits a completion");
            assert_eq!(
                state.take_session_events(),
                vec![
                    SessionEventRecord::SessionUpsert("s-failed".to_string()),
                    SessionEventRecord::SessionCompleted {
                        session_id: "s-failed".to_string(),
                        sequence: failed_sequence,
                    },
                ]
            );
            assert_eq!(
                list_session_completion_records_impl(&state).unwrap(),
                vec![SessionCompletionRecord {
                    session_id: "s-failed".to_string(),
                    sequence: failed_sequence,
                }]
            );

            // A later successful terminal write for the same pending id emits
            // the completion that was missing earlier.
            let mut completed = pending;
            completed.status_code = 200;
            state
                .upsert_session_async(base_http_detail(&completed))
                .await;
            let pending_sequence = completion_sequence(&state, "s-pending")
                .expect("the terminal retry commits a completion");
            assert_eq!(
                state.take_session_events(),
                vec![
                    SessionEventRecord::SessionUpsert("s-pending".to_string()),
                    SessionEventRecord::SessionCompleted {
                        session_id: "s-pending".to_string(),
                        sequence: pending_sequence,
                    },
                ]
            );
        });
    }

    // ------------------------------------------------------------------
    // Legacy data / converter compatibility tests
    // ------------------------------------------------------------------

    #[test]
    fn converters_read_body_layer_source_and_legacy_state_columns() {
        let dir = tempfile::tempdir().unwrap();
        let store = BodyStore::new(dir.path().join("bodies"));
        store.ensure_dir().unwrap();
        let summary = http_summary("legacy-1", 200, None);
        let mut row = SessionDetailRow {
            id: "legacy-1-detail".into(),
            session_summary_id: "legacy-1".into(),
            query_params: "[]".into(),
            cookies: "[]".into(),
            request_headers: "[]".into(),
            response_headers: "[]".into(),
            raw_request: None,
            raw_response: None,
            client_address: None,
            server_ip: None,
            tls_cipher_suite: None,
            tls_protocol: None,
            // camelCase alias accepted for the IPC-style spelling.
            request_body_ref: Some(
                r#"{"size_bytes":4,"truncated":false,"inline_text":"abcd","bodyLayerSource":"decoded"}"#
                    .into(),
            ),
            // capture-store writes snake_case into SQLite.
            response_body_ref: Some(
                r#"{"size_bytes":0,"truncated":false,"inline_text":"","body_layer_source":"identity"}"#
                    .into(),
            ),
            timing: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
            failure_message: None,
            request_body_state: None,
            response_body_state: Some("dropped".into()),
        };
        let detail = detail_row_to_proxy(&row, summary.clone(), &store).unwrap();
        assert_eq!(
            detail.request_body.as_ref().unwrap().body_layer_source,
            Some(BodyLayerSource::Decoded)
        );
        assert_eq!(
            detail.response_body.as_ref().unwrap().body_layer_source,
            Some(BodyLayerSource::Identity)
        );
        assert_eq!(detail.request_body_state, None);
        assert_eq!(detail.response_body_state, Some(BodyCaptureState::Dropped));

        // Old JSON without body_layer_source / state columns stays readable.
        row.request_body_ref =
            Some(r#"{"size_bytes":2,"truncated":false,"inline_text":"hi"}"#.into());
        row.response_body_ref = None;
        row.response_body_state = Some("unrecognised".into());
        let detail = detail_row_to_proxy(&row, summary, &store).unwrap();
        assert_eq!(detail.request_body.unwrap().body_layer_source, None);
        assert_eq!(detail.response_body_state, None);
        assert_eq!(detail.request_body_state, None);
    }

    #[test]
    fn legacy_database_without_protobuf_tables_is_handled() {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_summaries (
                id TEXT NOT NULL PRIMARY KEY,
                method TEXT NOT NULL,
                host TEXT NOT NULL,
                path TEXT NOT NULL,
                protocol TEXT NOT NULL,
                started_at TEXT NOT NULL,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                status_code INTEGER NOT NULL DEFAULT 0,
                url TEXT NOT NULL
            );
            CREATE TABLE session_details (
                id TEXT NOT NULL PRIMARY KEY,
                session_summary_id TEXT NOT NULL,
                request_headers TEXT NOT NULL DEFAULT '[]',
                response_headers TEXT NOT NULL DEFAULT '[]',
                request_body_ref TEXT,
                response_body_ref TEXT
            );",
        )
        .unwrap();
        let capabilities = aiproxy_db::connection::inspect_schema(&conn).unwrap();
        assert!(capabilities.core_sessions);
        assert!(!capabilities.protobuf_descriptors);
        assert!(!capabilities.session_completions);

        let dir = tempfile::tempdir().unwrap();
        let body_store = Arc::new(BodyStore::new(dir.path().join("bodies")));
        body_store.ensure_dir().unwrap();
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);
        assert!(list_session_completion_records_impl(&state)
            .unwrap()
            .is_empty());
        let error = list_protobuf_descriptor_sets_impl(&state).unwrap_err();
        assert_eq!(error_code(&error), "INTERNAL_ERROR");
    }
}
