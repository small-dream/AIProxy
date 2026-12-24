use std::io::Cursor;

use aiproxy_db::body_store::BodyStore;
use aiproxy_db::rusqlite::OptionalExtension;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::form_urlencoded;

use crate::config::AgentAccessConfig;
use crate::context::AppContext;
use crate::control_client::ControlCaller;
use crate::protocol::{ToolError, ToolMeta};
use crate::redaction::Redactor;

use super::body_stream::{
    empty_json_path_results, extract_json_paths_with_budget, MAX_JSON_PATH_SCAN_BYTES,
};
use super::field_search_stream::{scan_json, FieldCondition, FieldTarget};
use super::sessions::{lookup_session_id, require_session_id, SessionIdLookup};
use super::text_search::{search_text, text_query_scan_limit_error, MAX_TEXT_QUERY_SCAN_BYTES};

const MAX_BODY_SCAN_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_BATCH_JSON_SCAN_BYTES: u64 = 256 * 1024 * 1024;
const DEFAULT_CONTEXT_BYTES: usize = 120;
const MAX_CONTEXT_BYTES: usize = 1024;
const MAX_BATCH_SESSIONS: usize = 20;
const MAX_JSON_PATHS: usize = 20;
const MAX_FORM_PARAMS: usize = 200;
const MAX_FORM_PARAM_NAMES: usize = 20;
const MAX_FORM_PARAM_NAME_CHARS: usize = 256;
const MAX_FORM_VALUE_BYTES: usize = 64 * 1024;
const MAX_FORM_TOTAL_BYTES: usize = 512 * 1024;
const MAX_JSON_PATH_VALUE_BYTES: usize = 64 * 1024;
/// Serialized size of `{"items":[]}`.
const ITEMS_WRAPPER_BYTES: usize = 12;
/// Room kept for the `hasMore` / `nextSessionIndex` fields when a fields page
/// stops at the response budget.
const TRUNCATION_METADATA_RESERVE_BYTES: usize = 128;
/// Minimum room needed beyond the fixed path placeholders before scanning a
/// body is worth it.
const MIN_EXTRACTION_HEADROOM_BYTES: usize = 64;
/// Fixed metadata around one side of a `part=both` response.
const SIDE_WRAPPER_RESERVE_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BodyPart {
    /// The captured request body.
    Request,
    /// The captured response body.
    Response,
}

impl BodyPart {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Response => "response",
        }
    }
}

/// `get_session_body` part selector. `Both` is only valid with explicit
/// requestJsonPaths and responseJsonPaths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SessionBodyPart {
    /// The captured request body.
    Request,
    /// The captured response body.
    Response,
    /// Read selected fields from both sides in one call.
    Both,
}

impl SessionBodyPart {
    pub(crate) fn single(self) -> Option<BodyPart> {
        match self {
            Self::Request => Some(BodyPart::Request),
            Self::Response => Some(BodyPart::Response),
            Self::Both => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, serde::Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum BodyRedactionMode {
    /// Return only size, type, encoding, and capture status metadata.
    Metadata,
    /// Return UTF-8 text with sensitive values redacted. This is the default.
    #[default]
    RedactedText,
    /// Return base64 decoded bytes. Requires readRawBodies.
    Base64,
    /// Return the decoded body without redaction. Requires readRawBodies.
    Raw,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GetSessionBodyRequest {
    /// Exact session id or a unique prefix of at least 8 characters.
    pub session_id: String,
    /// Which captured body to read: request, response, or both. `both` is only
    /// valid with requestJsonPaths and responseJsonPaths.
    pub part: SessionBodyPart,
    /// When set, locate 1-5 exact keys in the selected single-side JSON body
    /// instead of extracting jsonPaths. Returns jsonPath and valueType per hit.
    #[serde(default)]
    pub find_keys: Vec<String>,
    /// JSON fields to read from the request body; requires part=both.
    #[serde(default)]
    pub request_json_paths: Vec<String>,
    /// JSON fields to read from the response body; requires part=both.
    #[serde(default)]
    pub response_json_paths: Vec<String>,
    /// Output representation. Defaults to redactedText.
    #[serde(default)]
    pub redaction_mode: BodyRedactionMode,
    /// Byte offset in the selected representation. Defaults to 0.
    pub offset: Option<u64>,
    /// Maximum bytes to return, 1-8388608. Defaults to the Agent Access body limit.
    #[schemars(range(min = 1, max = 8388608))]
    pub max_bytes: Option<usize>,
    /// At most 20 JSONPath expressions beginning with $; requires a JSON body.
    #[serde(default)]
    pub json_paths: Vec<String>,
    /// Case-insensitive substring to find in a UTF-8 text body, at most 256 characters.
    pub text_query: Option<String>,
    /// Context bytes around each text match, 0-1024; default 120.
    #[schemars(range(min = 0, max = 1024))]
    pub context_bytes: Option<usize>,
    /// Return every form field as name/value pairs. Defaults to false because it
    /// changes the body interpretation from raw text to a structured list.
    #[serde(default)]
    pub include_form_params: bool,
    /// At most 20 form field names to extract. Cannot be combined with includeFormParams.
    #[serde(default)]
    pub form_param_names: Vec<String>,
    /// Optional decoded view. `protobuf` decodes the completed session with its
    /// confirmed session-level type binding instead of reading raw body text;
    /// omitting it keeps the historical body behaviour unchanged.
    #[serde(default)]
    pub decode: Option<crate::tools::protobuf::DecodeKind>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GetSessionFieldsRequest {
    /// One to twenty exact session ids or unique prefixes of at least 8 characters.
    pub session_ids: Vec<String>,
    /// Which captured body to read from every session: request or response.
    pub part: BodyPart,
    /// At most 20 JSONPath expressions beginning with $.
    pub json_paths: Vec<String>,
    /// Output representation. Defaults to redactedText; raw requires readRawBodies.
    #[serde(default)]
    pub redaction_mode: BodyRedactionMode,
    /// Optional decoded view. `protobuf` extracts jsonPaths from the
    /// canonical `{"frames":[...]}` structure decoded with the confirmed
    /// session-level type binding; omitting it keeps the historical behaviour.
    #[serde(default)]
    pub decode: Option<crate::tools::protobuf::DecodeKind>,
}

#[derive(Debug, Clone)]
pub(crate) struct StoredBodyReference {
    pub file_path: Option<String>,
    pub inline_text: Option<String>,
    pub base64_text: Option<String>,
    pub mime_type: Option<String>,
    pub encoding: Option<String>,
    pub size_bytes: u64,
    pub truncated: bool,
    /// Capture-proven outer HTTP encoding source. `None` for old rows and
    /// treated by the decoder as `unknown`.
    pub body_layer_source: Option<aiproxy_protobuf::BodyLayerSource>,
}

#[derive(Debug)]
pub(crate) struct BodyBytes {
    pub bytes: Vec<u8>,
    pub decoded_size_bytes: u64,
    pub wire_size_bytes: u64,
    pub offset: u64,
    pub returned_bytes: usize,
    pub has_more: bool,
    pub capture_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JsonPathSegment {
    Key(String),
    Index(usize),
    Wildcard,
}

#[derive(Debug, Clone, Copy)]
struct BodySizes {
    wire_size_bytes: u64,
    decoded_size_bytes: u64,
    capture_truncated: bool,
}

/// Every body/field read tool requires session access. `readSessions` is a
/// hard boolean (never temporarily grantable), so check it up front for all
/// body modes instead of only for `findKeys` / `part=both`.
pub(crate) fn ensure_session_read_permission(config: &AgentAccessConfig) -> Result<(), ToolError> {
    if !config.permissions.read_sessions {
        return Err(ToolError::permission_denied(
            "Session reading is disabled. Enable readSessions in AIProxy Settings > Agent Access.",
        ));
    }
    Ok(())
}

/// Return the live config after confirming that session and body access still
/// hold. `initial` is the pre-grant snapshot: when `readBodies` (or
/// `readRawBodies`) was disabled there, a successful `ensure_capability` call
/// represents a consumed temporary grant, so the live flag may legitimately
/// remain false under the `Ask` policy. Revocation after that returns
/// `PERMISSION_DENIED` for every body mode.
pub(crate) fn confirm_body_read_config(
    state: &AppContext,
    initial: &AgentAccessConfig,
    raw_required: bool,
) -> Result<AgentAccessConfig, ToolError> {
    let live = state.config()?;
    ensure_session_read_permission(&live)
        .map_err(|_| ToolError::permission_denied("Session or body access was revoked."))?;
    let body_authorized = live.permissions.read_bodies
        || (!initial.permissions.read_bodies
            && live
                .grant_request_policy
                .get(&aiproxy_agent_control::AgentCapability::ReadBodies)
                == Some(&aiproxy_agent_control::AgentGrantRequestPolicy::Ask));
    if !body_authorized {
        return Err(ToolError::permission_denied(
            "Session or body access was revoked.",
        ));
    }
    if raw_required {
        let raw_authorized = live.permissions.read_raw_bodies
            || (!initial.permissions.read_raw_bodies
                && live
                    .grant_request_policy
                    .get(&aiproxy_agent_control::AgentCapability::ReadRawBodies)
                    == Some(&aiproxy_agent_control::AgentGrantRequestPolicy::Ask));
        if !raw_authorized {
            return Err(ToolError::permission_denied("Raw body access was revoked."));
        }
    }
    Ok(live)
}

pub async fn get_session_body(
    state: &AppContext,
    request: GetSessionBodyRequest,
    caller: ControlCaller<'_>,
) -> Result<(Value, ToolMeta), ToolError> {
    if request.decode.is_some() {
        return super::protobuf::get_session_body_protobuf(state, request, caller).await;
    }
    let mode = parse_body_read_mode(&request)?;
    require_session_details(state)?;
    let initial = state.config()?;
    ensure_session_read_permission(&initial)?;
    let (part_label_text, raw) = match &mode {
        BodyReadMode::Single { part, .. } => (
            part.label().to_string(),
            matches!(
                request.redaction_mode,
                BodyRedactionMode::Raw | BodyRedactionMode::Base64
            ),
        ),
        BodyReadMode::FindKeys { part, .. } => (part.label().to_string(), false),
        BodyReadMode::Both { .. } => ("request and response".to_string(), false),
    };
    let session_id = require_session_id(state, &request.session_id).await?;
    let scope = aiproxy_agent_control::AgentGrantScope {
        session_ids: vec![session_id.clone()],
        ..Default::default()
    };
    state
        .ensure_capability(
            aiproxy_agent_control::AgentCapability::ReadBodies,
            format!(
                "Read the {part_label_text} body for session {}",
                request.session_id
            ),
            scope.clone(),
            "Reading this response field requires temporary body access.".to_string(),
            caller,
        )
        .await?;
    if raw {
        state
            .ensure_capability(
                aiproxy_agent_control::AgentCapability::ReadRawBodies,
                format!(
                    "Read the unredacted {part_label_text} body for session {}",
                    request.session_id
                ),
                scope,
                "Raw body access can expose credentials and personal data.".to_string(),
                caller,
            )
            .await?;
    }
    // Re-read the live configuration after the possible temporary grants so a
    // revocation that lands while the grant is being approved cannot leave a
    // body read running. This applies to every body mode and to `get_session_fields`.
    let config = confirm_body_read_config(state, &initial, raw)?;
    let max_response_bytes = config.limits.max_response_bytes;
    let redactor = Redactor::from_config(&config, &state.paths.data_dir)
        .map_err(|message| ToolError::new("INVALID_REDACTION_CONFIG", message))?;

    let (part, json_paths, text_query, form_param_names, form_requested) = match mode {
        BodyReadMode::Both {
            request_paths,
            response_paths,
        } => {
            return read_both_sides(
                state,
                &session_id,
                request_paths,
                response_paths,
                &redactor,
                max_response_bytes,
            )
            .await;
        }
        BodyReadMode::FindKeys { part, keys } => {
            let reference = load_required_body_reference(state, &session_id, part).await?;
            let sizes = body_sizes(&state.body_store, &reference)?;
            let store = state.body_store.clone();
            let task_session_id = session_id.clone();
            let task_reference = reference.clone();
            let task_redactor = redactor.clone();
            return run_blocking(move || {
                find_keys_in_body(
                    &store,
                    &task_session_id,
                    part,
                    &task_reference,
                    &sizes,
                    &keys,
                    &task_redactor,
                )
            })
            .await;
        }
        BodyReadMode::Single {
            part,
            json_paths,
            text_query,
            form_param_names,
            form_requested,
        } => (
            part,
            json_paths,
            text_query,
            form_param_names,
            form_requested,
        ),
    };

    let reference = load_required_body_reference(state, &session_id, part).await?;
    let sizes = body_sizes(&state.body_store, &reference)?;

    if sizes.decoded_size_bytes == 0 {
        return Err(body_error(
            "BODY_NOT_FOUND",
            "The requested body is empty.",
            "empty",
            part,
        ));
    }

    if request.redaction_mode == BodyRedactionMode::Metadata {
        let data = json!({
            "sessionId": session_id,
            "part": part_label(part),
            "contentType": reference.mime_type,
            "contentEncoding": reference.encoding,
            "encoding": "metadata",
            "isUtf8": Value::Null,
            "text": Value::Null,
            "base64": Value::Null,
            "jsonPaths": [],
            "textMatches": [],
            "wireSizeBytes": sizes.wire_size_bytes,
            "decodedSizeBytes": sizes.decoded_size_bytes,
            "viewSizeBytes": Value::Null,
            "offsetUnit": "none",
            "offset": 0,
            "returnedBytes": 0,
            "nextOffset": Value::Null,
            "hasMore": false,
            "captureTruncated": sizes.capture_truncated,
            "scanTruncated": false,
            "truncatedReasons": if sizes.capture_truncated { vec!["captureLimit"] } else { Vec::<&str>::new() },
            "redactedFields": [],
            "structureParsed": false,
            "hash": Value::Null,
        });
        let meta = if sizes.capture_truncated {
            ToolMeta::new(true, false, None).with_truncated_reason("captureLimit")
        } else {
            ToolMeta::new(false, false, None)
        };
        return Ok((data, meta));
    }

    if form_requested {
        let store = state.body_store.clone();
        let task_request = request.clone();
        let task_session_id = session_id.clone();
        let task_reference = reference.clone();
        let task_names = form_param_names.clone();
        let task_redactor = redactor.clone();
        return run_blocking(move || {
            extract_form_body(
                &store,
                &task_request,
                &task_session_id,
                part,
                &task_reference,
                &sizes,
                &task_names,
                &task_redactor,
            )
        })
        .await;
    }

    if !json_paths.is_empty() || text_query.is_some() {
        let store = state.body_store.clone();
        let task_request = request;
        let task_session_id = session_id.clone();
        let task_reference = reference.clone();
        let task_paths = json_paths.clone();
        let task_query = text_query.clone();
        let task_redactor = redactor.clone();
        return run_blocking(move || {
            extract_body(
                &store,
                &task_request,
                &task_session_id,
                part,
                &task_reference,
                &sizes,
                &task_paths,
                task_query.as_deref(),
                &task_redactor,
                max_response_bytes,
            )
        })
        .await;
    }

    let store = state.body_store.clone();
    let task_session_id = session_id.clone();
    let task_reference = reference.clone();
    let task_redactor = redactor.clone();
    let configured_max_bytes = config.limits.max_body_bytes;
    run_blocking(move || {
        read_body_page(
            &store,
            request,
            &task_session_id,
            part,
            &task_reference,
            &sizes,
            &task_redactor,
            configured_max_bytes,
        )
    })
    .await
}

const MAX_FIND_KEYS: usize = 5;
const MAX_FIND_KEY_BYTES: usize = 256;
const MAX_BOTH_SIDE_PATHS: usize = 20;

enum BodyReadMode {
    Single {
        part: BodyPart,
        json_paths: Vec<Vec<JsonPathSegment>>,
        text_query: Option<String>,
        form_param_names: Vec<String>,
        form_requested: bool,
    },
    FindKeys {
        part: BodyPart,
        keys: Vec<String>,
    },
    Both {
        request_paths: Vec<Vec<JsonPathSegment>>,
        response_paths: Vec<Vec<JsonPathSegment>>,
    },
}

fn parse_body_read_mode(request: &GetSessionBodyRequest) -> Result<BodyReadMode, ToolError> {
    let new_usage_only = request.redaction_mode == BodyRedactionMode::RedactedText;
    let paginated = request.offset.is_some() || request.max_bytes.is_some();
    let form_requested = request.include_form_params || !request.form_param_names.is_empty();
    let both_paths =
        !request.request_json_paths.is_empty() || !request.response_json_paths.is_empty();
    let incompatible_new_usage = || {
        ToolError::invalid(
            "findKeys and part=both support only the default redacted-text output with no pagination, form, or textQuery parameters.",
        )
    };

    if request.part == SessionBodyPart::Both {
        if !request.find_keys.is_empty() || !request.json_paths.is_empty() {
            return Err(ToolError::invalid(
                "part=both cannot be combined with findKeys or jsonPaths.",
            ));
        }
        if request.request_json_paths.is_empty() || request.response_json_paths.is_empty() {
            return Err(ToolError::invalid(
                "part=both requires non-empty requestJsonPaths and responseJsonPaths.",
            ));
        }
        if request.request_json_paths.len() > MAX_BOTH_SIDE_PATHS
            || request.response_json_paths.len() > MAX_BOTH_SIDE_PATHS
        {
            return Err(ToolError::invalid(
                "requestJsonPaths and responseJsonPaths accept at most 20 paths each.",
            ));
        }
        if !new_usage_only
            || paginated
            || form_requested
            || request.text_query.is_some()
            || request.context_bytes.is_some()
        {
            return Err(incompatible_new_usage());
        }
        return Ok(BodyReadMode::Both {
            request_paths: parse_json_paths(&request.request_json_paths)?,
            response_paths: parse_json_paths(&request.response_json_paths)?,
        });
    }

    let part = request
        .part
        .single()
        .expect("the both variant returned above");
    if both_paths {
        return Err(ToolError::invalid(
            "requestJsonPaths and responseJsonPaths require part=both.",
        ));
    }
    if !request.find_keys.is_empty() {
        if !request.json_paths.is_empty()
            || !new_usage_only
            || paginated
            || form_requested
            || request.text_query.is_some()
            || request.context_bytes.is_some()
        {
            return Err(incompatible_new_usage());
        }
        return Ok(BodyReadMode::FindKeys {
            part,
            keys: validate_find_keys(&request.find_keys)?,
        });
    }

    if request.redaction_mode == BodyRedactionMode::Metadata
        && (!request.json_paths.is_empty() || request.text_query.is_some() || form_requested)
    {
        return Err(ToolError::invalid(
            "metadata mode cannot be combined with jsonPaths, textQuery, or form parameters.",
        ));
    }
    if matches!(
        request.redaction_mode,
        BodyRedactionMode::Metadata | BodyRedactionMode::Base64
    ) && !request.json_paths.is_empty()
    {
        return Err(ToolError::invalid(
            "jsonPaths is supported only in redacted-text or raw mode.",
        ));
    }
    let json_paths = parse_json_paths(&request.json_paths)?;
    let form_param_names = validate_form_param_names(&request.form_param_names)?;
    if request.include_form_params && !form_param_names.is_empty() {
        return Err(ToolError::invalid(
            "includeFormParams cannot be combined with formParamNames.",
        ));
    }
    let text_query = validate_text_query(request.text_query.as_deref())?.map(str::to_string);
    if form_requested && (!json_paths.is_empty() || text_query.is_some()) {
        return Err(ToolError::invalid(
            "Form parameter extraction cannot be combined with jsonPaths or textQuery.",
        ));
    }
    if form_requested
        && !matches!(
            request.redaction_mode,
            BodyRedactionMode::RedactedText | BodyRedactionMode::Raw
        )
    {
        return Err(ToolError::invalid(
            "Form parameter extraction supports redacted-text or raw mode.",
        ));
    }
    Ok(BodyReadMode::Single {
        part,
        json_paths,
        text_query,
        form_param_names,
        form_requested,
    })
}

pub(crate) fn validate_find_keys(keys: &[String]) -> Result<Vec<String>, ToolError> {
    if keys.is_empty() || keys.len() > MAX_FIND_KEYS {
        return Err(ToolError::invalid(
            "findKeys requires between 1 and 5 exact key names.",
        ));
    }
    let mut unique = Vec::new();
    for key in keys {
        if key.is_empty() || key.len() > MAX_FIND_KEY_BYTES || key.chars().any(char::is_control) {
            return Err(ToolError::invalid(
                "Each findKeys entry must be 1-256 bytes without control characters.",
            ));
        }
        if !unique.contains(key) {
            unique.push(key.clone());
        }
    }
    Ok(unique)
}

fn find_keys_in_body(
    store: &BodyStore,
    session_id: &str,
    part: BodyPart,
    reference: &StoredBodyReference,
    sizes: &BodySizes,
    keys: &[String],
    redactor: &Redactor,
) -> Result<(Value, ToolMeta), ToolError> {
    if sizes.decoded_size_bytes > MAX_JSON_PATH_SCAN_BYTES as u64 {
        return Err(ToolError::new(
            "BODY_TOO_LARGE",
            format!(
                "Key discovery requires scanning the complete body, but it exceeds {} bytes.",
                MAX_JSON_PATH_SCAN_BYTES
            ),
        )
        .with_details(json!({
            "reason": "scanLimit",
            "decodedSizeBytes": sizes.decoded_size_bytes,
            "scanLimitBytes": MAX_JSON_PATH_SCAN_BYTES,
        })));
    }
    let target = FieldTarget::Keys(keys.to_vec());
    let matches = if let Some(path) = &reference.file_path {
        let reader = store.open_body_reader(path).map_err(|error| {
            ToolError::new(
                "BODY_NOT_FOUND",
                format!("The stored body file is unavailable: {error}"),
            )
            .with_details(json!({ "reason": "fileMissing", "part": part.label() }))
        })?;
        scan_json(reader, &target, &FieldCondition::Exists, redactor)
    } else {
        let bytes = decode_inline_reference(reference)?;
        scan_json(
            Cursor::new(bytes),
            &target,
            &FieldCondition::Exists,
            redactor,
        )
    }
    .map_err(|error| json_scan_error(error, part))?;

    let mut reasons = Vec::new();
    if sizes.capture_truncated {
        reasons.push("captureLimit");
    }
    if matches.limited {
        reasons.push("resultLimit");
    }
    let truncated = !reasons.is_empty();
    let mut meta = ToolMeta::new(truncated, true, None);
    if let Some(reason) = reasons.first() {
        meta = meta.with_truncated_reason(*reason);
    }
    Ok((
        json!({
            "sessionId": session_id,
            "part": part.label(),
            "matches": matches.items,
            "resultLimit": matches.limited,
            "decodedSizeBytes": sizes.decoded_size_bytes,
            "captureTruncated": sizes.capture_truncated,
            "truncatedReasons": reasons,
        }),
        meta,
    ))
}

fn json_scan_error(error: serde_json::Error, part: BodyPart) -> ToolError {
    let message = error.to_string();
    let code = if error.is_io() {
        "BODY_NOT_FOUND"
    } else if message.contains("recursion limit exceeded") {
        "JSON_TOO_DEEP"
    } else {
        "BODY_NOT_JSON"
    };
    ToolError::new(
        code,
        if code == "BODY_NOT_JSON" {
            "The captured body is not valid JSON.".to_string()
        } else if code == "JSON_TOO_DEEP" {
            "The captured JSON body exceeds the supported nesting depth.".to_string()
        } else {
            "The captured body could not be read.".to_string()
        },
    )
    .with_details(json!({ "part": part.label() }))
}

async fn read_both_sides(
    state: &AppContext,
    session_id: &str,
    request_paths: Vec<Vec<JsonPathSegment>>,
    response_paths: Vec<Vec<JsonPathSegment>>,
    redactor: &Redactor,
    max_response_bytes: usize,
) -> Result<(Value, ToolMeta), ToolError> {
    let query_id = session_id.to_string();
    let (request_reference, response_reference) = state
        .with_db(move |connection| {
            Ok((
                load_body_reference(connection, &query_id, BodyPart::Request)?,
                load_body_reference(connection, &query_id, BodyPart::Response)?,
            ))
        })
        .await?;
    let store = state.body_store.clone();
    let task_id = session_id.to_string();
    let task_redactor = redactor.clone();
    // Share one response budget across both sides: the request side is
    // extracted first, and the response side only receives what remains.
    let wrapper_bytes = serialized_len(&json!({
        "sessionId": session_id,
        "part": "both",
        "request": {},
        "response": {},
    }));
    let sides_budget = max_response_bytes
        .saturating_sub(wrapper_bytes)
        .saturating_sub(16);
    let (request_side, response_side) = run_blocking(move || {
        let request_side = side_fields(
            &store,
            &task_id,
            BodyPart::Request,
            request_reference.as_ref(),
            &request_paths,
            &task_redactor,
            sides_budget.saturating_sub(SIDE_WRAPPER_RESERVE_BYTES),
        );
        let request_bytes = serialized_len(&request_side);
        let response_result_budget = sides_budget
            .saturating_sub(request_bytes)
            .saturating_sub(16)
            .saturating_sub(SIDE_WRAPPER_RESERVE_BYTES);
        let response_side = side_fields(
            &store,
            &task_id,
            BodyPart::Response,
            response_reference.as_ref(),
            &response_paths,
            &task_redactor,
            response_result_budget,
        );
        Ok((request_side, response_side))
    })
    .await?;
    let truncated = side_is_truncated(&request_side) || side_is_truncated(&response_side);
    let data = json!({
        "sessionId": session_id,
        "part": "both",
        "request": request_side,
        "response": response_side,
    });
    if serialized_len(&data) > max_response_bytes {
        return Err(ToolError::new(
            "RESULT_TOO_LARGE",
            "The tool result exceeds the configured Agent Access response limit. Narrow the query or request fewer fields.",
        )
        .with_details(json!({
            "resultBytes": serialized_len(&data),
            "maxResponseBytes": max_response_bytes,
            "reason": "responseBudget",
        })));
    }
    Ok((data, ToolMeta::new(truncated, true, None)))
}

fn side_fields(
    store: &BodyStore,
    session_id: &str,
    part: BodyPart,
    reference: Option<&StoredBodyReference>,
    paths: &[Vec<JsonPathSegment>],
    redactor: &Redactor,
    result_budget_bytes: usize,
) -> Value {
    let Some(reference) = reference else {
        return side_error(
            part,
            "BODY_NOT_FOUND",
            "The requested body was not captured for this session.",
            json!({ "reason": "notCaptured" }),
        );
    };
    let sizes = match body_sizes(store, reference) {
        Ok(sizes) => sizes,
        Err(error) => return side_tool_error(part, &error),
    };
    if sizes.decoded_size_bytes == 0 {
        return side_error(
            part,
            "BODY_NOT_FOUND",
            "The requested body is empty.",
            json!({ "reason": "empty" }),
        );
    }
    match extract_json_paths_with_budget(
        store,
        reference,
        sizes.decoded_size_bytes,
        paths,
        false,
        redactor,
        result_budget_bytes,
    ) {
        Ok(extraction) => {
            let mut reasons = Vec::new();
            if sizes.capture_truncated {
                reasons.push("captureLimit");
            }
            if extraction.truncated {
                reasons.push("resultLimit");
            }
            json!({
                "sessionId": session_id,
                "part": part.label(),
                "fields": extraction.values,
                "structureParsed": true,
                "decodedSizeBytes": sizes.decoded_size_bytes,
                "captureTruncated": sizes.capture_truncated,
                "truncated": extraction.truncated,
                "truncatedReasons": reasons,
                "redactedFields": extraction.redacted_fields,
            })
        }
        Err(error) => side_tool_error(part, &error),
    }
}

fn side_is_truncated(side: &Value) -> bool {
    side.get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || side
            .get("captureTruncated")
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

fn side_error(part: BodyPart, code: &str, message: &str, details: Value) -> Value {
    json!({
        "part": part.label(),
        "error": { "code": code, "message": message, "details": details },
    })
}

fn side_tool_error(part: BodyPart, error: &ToolError) -> Value {
    let mut value = json!({
        "part": part.label(),
        "error": { "code": error.code, "message": error.message },
    });
    if let Some(details) = &error.details {
        value["error"]["details"] = details.clone();
    }
    value
}

pub(crate) fn serialized_len(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

/// Append one fields item if it fits the remaining per-item response budget.
pub(crate) fn try_push_fields_item(
    items: &mut Vec<Value>,
    used_bytes: &mut usize,
    remaining_for_item: usize,
    item: Value,
) -> bool {
    let item_bytes = serialized_len(&item);
    if item_bytes > remaining_for_item {
        return false;
    }
    let comma = usize::from(!items.is_empty());
    *used_bytes = used_bytes.saturating_add(comma).saturating_add(item_bytes);
    items.push(item);
    true
}

pub async fn get_session_fields(
    state: &AppContext,
    request: GetSessionFieldsRequest,
    caller: ControlCaller<'_>,
) -> Result<(Value, ToolMeta), ToolError> {
    if super::protobuf::headless_protobuf_blocked(state, request.decode) {
        return Err(super::protobuf::feature_not_available_error());
    }
    let is_protobuf = super::protobuf::is_protobuf_requested(request.decode);
    require_session_details(state)?;
    let initial = state.config()?;
    ensure_session_read_permission(&initial)?;
    if is_protobuf {
        super::protobuf::require_protobuf_schema(state)?;
    }
    if is_protobuf && request.redaction_mode == BodyRedactionMode::Base64 {
        return Err(super::protobuf::invalid_combination(
            "get_session_fields does not support redactionMode=base64 with decode=protobuf; use redacted-text or raw.",
        ));
    }
    if !matches!(
        request.redaction_mode,
        BodyRedactionMode::RedactedText | BodyRedactionMode::Raw
    ) {
        return Err(ToolError::invalid(
            "get_session_fields supports redacted-text or raw mode.",
        ));
    }
    if request.session_ids.is_empty() {
        return Err(ToolError::invalid("sessionIds must not be empty."));
    }
    if request.session_ids.len() > MAX_BATCH_SESSIONS {
        return Err(ToolError::invalid(format!(
            "sessionIds accepts at most {MAX_BATCH_SESSIONS} values."
        )));
    }
    let json_paths = parse_json_paths(&request.json_paths)?;
    if json_paths.is_empty() {
        return Err(ToolError::invalid("jsonPaths must not be empty."));
    }
    let raw = request.redaction_mode == BodyRedactionMode::Raw;
    let scope = aiproxy_agent_control::AgentGrantScope {
        session_ids: request.session_ids.clone(),
        ..aiproxy_agent_control::AgentGrantScope::default()
    };
    state
        .ensure_capability(
            aiproxy_agent_control::AgentCapability::ReadBodies,
            format!(
                "Extract fields from {} session bodies",
                request.session_ids.len()
            ),
            scope.clone(),
            "Field extraction reads persisted request or response bodies.".to_string(),
            caller,
        )
        .await?;
    if raw {
        state
            .ensure_capability(
                aiproxy_agent_control::AgentCapability::ReadRawBodies,
                format!(
                    "Extract unredacted fields from {} session bodies",
                    request.session_ids.len()
                ),
                scope,
                "Raw field extraction can expose credentials and personal data.".to_string(),
                caller,
            )
            .await?;
    }
    let config = confirm_body_read_config(state, &initial, raw)?;
    let max_response_bytes = config.limits.max_response_bytes;
    let redactor = Redactor::from_config(&config, &state.paths.data_dir)
        .map_err(|message| ToolError::new("INVALID_REDACTION_CONFIG", message))?;
    if is_protobuf {
        return super::protobuf::get_session_fields_protobuf(state, request, &config, &redactor)
            .await;
    }
    let requested_ids = request.session_ids.clone();
    let lookups = state
        .with_db(move |connection| {
            requested_ids
                .iter()
                .map(|requested| {
                    lookup_session_id(connection, requested)
                        .map(|lookup| (requested.clone(), lookup))
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .await?;
    let part = request.part;
    let items_budget = max_response_bytes
        .saturating_sub(ITEMS_WRAPPER_BYTES)
        .saturating_sub(TRUNCATION_METADATA_RESERVE_BYTES);
    let placeholder_values = empty_json_path_results(&json_paths);
    let mut items: Vec<Value> = Vec::with_capacity(lookups.len());
    let mut any_truncated = false;
    let mut batch_scanned_bytes = 0u64;
    let mut used_bytes = 0usize;
    let mut next_session_index: Option<usize> = None;
    let mut required_bytes_hint = 0usize;

    for (index, (requested, lookup)) in lookups.into_iter().enumerate() {
        let comma = usize::from(!items.is_empty());
        let Some(remaining_for_item) = items_budget
            .checked_sub(used_bytes)
            .and_then(|remaining| remaining.checked_sub(comma))
        else {
            next_session_index = Some(index);
            required_bytes_hint = ITEMS_WRAPPER_BYTES
                .saturating_add(used_bytes)
                .saturating_add(comma)
                .saturating_add(1);
            break;
        };
        match lookup {
            SessionIdLookup::NotFound => {
                let item = field_item_error(
                    &requested,
                    None,
                    "SESSION_NOT_FOUND",
                    "Session not found.",
                    None,
                );
                let item_bytes = serialized_len(&item);
                if !try_push_fields_item(&mut items, &mut used_bytes, remaining_for_item, item) {
                    required_bytes_hint = ITEMS_WRAPPER_BYTES
                        .saturating_add(used_bytes)
                        .saturating_add(comma)
                        .saturating_add(item_bytes)
                        .saturating_add(TRUNCATION_METADATA_RESERVE_BYTES);
                    next_session_index = Some(index);
                    break;
                }
            }
            SessionIdLookup::Ambiguous(candidates) => {
                let item = json!({
                    "requestedSessionId": requested,
                    "error": {
                        "code": "SESSION_ID_AMBIGUOUS",
                        "message": "The sessionId prefix matches more than one session.",
                        "details": { "candidates": candidates },
                    }
                });
                let item_bytes = serialized_len(&item);
                if !try_push_fields_item(&mut items, &mut used_bytes, remaining_for_item, item) {
                    required_bytes_hint = ITEMS_WRAPPER_BYTES
                        .saturating_add(used_bytes)
                        .saturating_add(comma)
                        .saturating_add(item_bytes)
                        .saturating_add(TRUNCATION_METADATA_RESERVE_BYTES);
                    next_session_index = Some(index);
                    break;
                }
            }
            SessionIdLookup::Found(id) => {
                // Load only the current body reference; never keep all inline
                // payloads of the batch resident at the same time.
                let id_for_query = id.clone();
                let reference = state
                    .with_db(move |connection| load_body_reference(connection, &id_for_query, part))
                    .await?;
                let Some(reference) = reference else {
                    let item = field_item_error(
                        &requested,
                        Some(&id),
                        "BODY_NOT_FOUND",
                        "The requested body is not captured.",
                        None,
                    );
                    let item_bytes = serialized_len(&item);
                    if !try_push_fields_item(&mut items, &mut used_bytes, remaining_for_item, item)
                    {
                        required_bytes_hint = ITEMS_WRAPPER_BYTES
                            .saturating_add(used_bytes)
                            .saturating_add(comma)
                            .saturating_add(item_bytes)
                            .saturating_add(TRUNCATION_METADATA_RESERVE_BYTES);
                        next_session_index = Some(index);
                        break;
                    }
                    continue;
                };
                let sizes = match body_sizes(&state.body_store, &reference) {
                    Ok(sizes) => sizes,
                    Err(error) => {
                        let item = field_item_error(
                            &requested,
                            Some(&id),
                            &error.code,
                            &error.message,
                            error.details,
                        );
                        let item_bytes = serialized_len(&item);
                        if !try_push_fields_item(
                            &mut items,
                            &mut used_bytes,
                            remaining_for_item,
                            item,
                        ) {
                            required_bytes_hint = ITEMS_WRAPPER_BYTES
                                .saturating_add(used_bytes)
                                .saturating_add(comma)
                                .saturating_add(item_bytes)
                                .saturating_add(TRUNCATION_METADATA_RESERVE_BYTES);
                            next_session_index = Some(index);
                            break;
                        }
                        continue;
                    }
                };
                batch_scanned_bytes =
                    match charge_batch_scan_budget(batch_scanned_bytes, sizes.decoded_size_bytes) {
                        Ok(next_scanned) => next_scanned,
                        Err(error) => {
                            let item = field_item_error(
                                &requested,
                                Some(&id),
                                &error.code,
                                &error.message,
                                error.details,
                            );
                            let item_bytes = serialized_len(&item);
                            if !try_push_fields_item(
                                &mut items,
                                &mut used_bytes,
                                remaining_for_item,
                                item,
                            ) {
                                required_bytes_hint = ITEMS_WRAPPER_BYTES
                                    .saturating_add(used_bytes)
                                    .saturating_add(comma)
                                    .saturating_add(item_bytes)
                                    .saturating_add(TRUNCATION_METADATA_RESERVE_BYTES);
                                next_session_index = Some(index);
                                break;
                            }
                            continue;
                        }
                    };

                // Measure the fixed item overhead (all paths missing) before
                // extracting. The remaining room becomes the extraction budget,
                // so a later path is omitted instead of assembling an oversized
                // item and only then failing the whole call.
                let placeholder_item = json!({
                    "requestedSessionId": requested.clone(),
                    "sessionId": id.clone(),
                    "part": part_label(part),
                    "values": placeholder_values.clone(),
                });
                let placeholder_bytes = serialized_len(&placeholder_item);
                if remaining_for_item
                    < placeholder_bytes.saturating_add(MIN_EXTRACTION_HEADROOM_BYTES)
                {
                    required_bytes_hint = ITEMS_WRAPPER_BYTES
                        .saturating_add(used_bytes)
                        .saturating_add(comma)
                        .saturating_add(placeholder_bytes)
                        .saturating_add(MIN_EXTRACTION_HEADROOM_BYTES)
                        .saturating_add(TRUNCATION_METADATA_RESERVE_BYTES);
                    next_session_index = Some(index);
                    break;
                }
                // `match_storage_bytes` already includes a per-match margin, so
                // pass the remaining room minus only the fixed placeholders.
                let extraction_budget = remaining_for_item.saturating_sub(placeholder_bytes);
                let store = state.body_store.clone();
                let task_session_id = id.clone();
                let task_reference = reference.clone();
                let task_paths = json_paths.clone();
                let task_redactor = redactor.clone();
                let decoded_size_bytes = sizes.decoded_size_bytes;
                let extracted = run_blocking(move || {
                    extract_fields_from_reference(
                        &store,
                        &task_session_id,
                        &task_reference,
                        decoded_size_bytes,
                        &task_paths,
                        raw,
                        &task_redactor,
                        extraction_budget,
                    )
                })
                .await;
                // When every requested path was omitted because the remaining
                // response budget could not hold even one value, do not emit a
                // hollow item: stop the page here so the caller can resume with
                // the remaining session ids and a fresh budget.
                if let Ok((values, _)) = &extracted
                    && !values.is_empty()
                    && values.iter().all(|value| {
                        value.get("omittedByResultLimit").and_then(Value::as_bool) == Some(true)
                    })
                {
                    required_bytes_hint = ITEMS_WRAPPER_BYTES
                        .saturating_add(used_bytes)
                        .saturating_add(comma)
                        .saturating_add(placeholder_bytes)
                        .saturating_add(MIN_EXTRACTION_HEADROOM_BYTES)
                        .saturating_add(TRUNCATION_METADATA_RESERVE_BYTES);
                    next_session_index = Some(index);
                    break;
                }
                let (item, truncated) = match extracted {
                    Ok((values, truncated)) => (
                        json!({
                            "requestedSessionId": requested,
                            "sessionId": id,
                            "part": part_label(part),
                            "values": values,
                        }),
                        truncated,
                    ),
                    Err(error) => (
                        field_item_error(
                            &requested,
                            Some(&id),
                            &error.code,
                            &error.message,
                            error.details,
                        ),
                        false,
                    ),
                };
                let item_bytes = serialized_len(&item);
                if !try_push_fields_item(&mut items, &mut used_bytes, remaining_for_item, item) {
                    required_bytes_hint = ITEMS_WRAPPER_BYTES
                        .saturating_add(used_bytes)
                        .saturating_add(comma)
                        .saturating_add(item_bytes)
                        .saturating_add(TRUNCATION_METADATA_RESERVE_BYTES);
                    next_session_index = Some(index);
                    break;
                }
                any_truncated |= truncated;
            }
        }
    }

    let truncated_by_budget = next_session_index.is_some();
    if truncated_by_budget && items.is_empty() {
        return Err(ToolError::new(
            "RESULT_TOO_LARGE",
            "The tool result exceeds the configured Agent Access response limit. Narrow the query or request fewer fields.",
        )
        .with_details(json!({
            "resultBytes": required_bytes_hint.max(max_response_bytes.saturating_add(1)),
            "maxResponseBytes": max_response_bytes,
            "reason": "responseBudget",
        })));
    }
    let mut meta = ToolMeta::new(any_truncated || truncated_by_budget, !raw, None);
    if truncated_by_budget {
        meta = meta.with_truncated_reason("responseBudget");
    } else if any_truncated {
        meta = meta.with_truncated_reason("resultLimit");
    }
    let data = if let Some(next_session_index) = next_session_index {
        json!({
            "items": items,
            "hasMore": true,
            "nextSessionIndex": next_session_index,
        })
    } else {
        json!({ "items": items })
    };
    if serialized_len(&data) > max_response_bytes {
        return Err(ToolError::new(
            "RESULT_TOO_LARGE",
            "The tool result exceeds the configured Agent Access response limit. Narrow the query or request fewer fields.",
        )
        .with_details(json!({
            "resultBytes": serialized_len(&data),
            "maxResponseBytes": max_response_bytes,
            "reason": "responseBudget",
        })));
    }
    Ok((data, meta))
}

#[allow(clippy::too_many_arguments)]
fn read_body_page(
    store: &BodyStore,
    request: GetSessionBodyRequest,
    session_id: &str,
    part: BodyPart,
    reference: &StoredBodyReference,
    sizes: &BodySizes,
    redactor: &Redactor,
    configured_max_bytes: usize,
) -> Result<(Value, ToolMeta), ToolError> {
    let max_bytes = request
        .max_bytes
        .unwrap_or(configured_max_bytes)
        .clamp(1, configured_max_bytes);
    let offset = request.offset.unwrap_or(0);
    let mode = request.redaction_mode;

    if matches!(mode, BodyRedactionMode::RedactedText) {
        let body = read_full_body(store, reference, MAX_BODY_SCAN_BYTES)?;
        if body.scan_truncated {
            return Err(ToolError::new(
                "BODY_TOO_LARGE",
                format!(
                    "Redacted body pagination requires scanning the complete body, but it exceeds {} bytes. Provide target jsonPaths to extract only the needed fields instead of paging the full body.",
                    MAX_BODY_SCAN_BYTES
                ),
            )
            .with_details(json!({
                "decodedSizeBytes": sizes.decoded_size_bytes,
                "scanLimitBytes": MAX_BODY_SCAN_BYTES,
            })));
        }
        let Some(raw_text) = std::str::from_utf8(&body.bytes).ok().map(str::to_owned) else {
            let data = json!({
                "sessionId": session_id,
                "part": part_label(part),
                "contentType": reference.mime_type,
                "contentEncoding": reference.encoding,
                "encoding": "binary",
                "isUtf8": false,
                "text": Value::Null,
                "base64": Value::Null,
                "jsonPaths": [],
                "textMatches": [],
                "wireSizeBytes": sizes.wire_size_bytes,
                "decodedSizeBytes": sizes.decoded_size_bytes,
                "viewSizeBytes": Value::Null,
                "offsetUnit": "none",
                "offset": offset,
                "returnedBytes": 0,
                "nextOffset": Value::Null,
                "hasMore": false,
                "captureTruncated": sizes.capture_truncated,
                "scanTruncated": body.scan_truncated,
                "truncatedReasons": body_truncation_reasons(sizes.capture_truncated, body.scan_truncated, false, false),
                "redactedFields": [],
                "structureParsed": false,
                "hash": Value::Null,
            });
            return Ok((
                data,
                ToolMeta::new(sizes.capture_truncated || body.scan_truncated, false, None),
            ));
        };
        let redacted = redactor.redact_text(&raw_text);
        let view = redacted.value;
        let page = slice_text_page(&view, offset, max_bytes)?;
        let reasons = body_truncation_reasons(
            sizes.capture_truncated,
            body.scan_truncated,
            page.has_more,
            false,
        );
        let truncated = !reasons.is_empty();
        let data = json!({
            "sessionId": session_id,
            "part": part_label(part),
            "contentType": reference.mime_type,
            "contentEncoding": reference.encoding,
            "encoding": "text",
            "isUtf8": true,
            "text": page.text,
            "base64": Value::Null,
            "jsonPaths": [],
            "textMatches": [],
            "wireSizeBytes": sizes.wire_size_bytes,
            "decodedSizeBytes": sizes.decoded_size_bytes,
            "viewSizeBytes": view.len(),
            "offsetUnit": "decodedViewBytes",
            "offset": page.offset,
            "returnedBytes": page.returned_bytes,
            "nextOffset": page.next_offset,
            "hasMore": page.has_more,
            "captureTruncated": sizes.capture_truncated,
            "scanTruncated": body.scan_truncated,
            "truncatedReasons": reasons,
            "redactedFields": redacted.fields,
            "structureParsed": serde_json::from_str::<Value>(&view).is_ok() && page.offset == 0 && !page.has_more,
            "hash": { "algorithm": "sha256", "value": sha256_hex(page.text.as_bytes()), "scope": "returnedViewRange" },
        });
        return Ok((data, ToolMeta::new(truncated, true, None)));
    }

    let body = read_body_bytes(store, reference, offset, max_bytes)?;
    if matches!(mode, BodyRedactionMode::Raw)
        && body.bytes.is_empty()
        && offset >= body.decoded_size_bytes
    {
        return Err(ToolError::invalid(
            "Body offset must be less than the decoded size.",
        ));
    }
    let is_utf8 = std::str::from_utf8(&body.bytes).is_ok();
    let (text, base64, encoding, redacted) = match mode {
        BodyRedactionMode::Raw if is_utf8 => (
            Value::String(String::from_utf8_lossy(&body.bytes).into_owned()),
            Value::Null,
            "text",
            false,
        ),
        BodyRedactionMode::Raw => (
            Value::Null,
            Value::String(STANDARD.encode(&body.bytes)),
            "base64",
            false,
        ),
        BodyRedactionMode::Base64 => (
            Value::Null,
            Value::String(STANDARD.encode(&body.bytes)),
            "base64",
            false,
        ),
        BodyRedactionMode::RedactedText | BodyRedactionMode::Metadata => unreachable!(),
    };
    let reasons = body_truncation_reasons(sizes.capture_truncated, false, body.has_more, false);
    let truncated = !reasons.is_empty();
    let data = json!({
        "sessionId": session_id,
        "part": part_label(part),
        "contentType": reference.mime_type,
        "contentEncoding": reference.encoding,
        "encoding": encoding,
        "isUtf8": is_utf8,
        "text": text,
        "base64": base64,
        "jsonPaths": [],
        "textMatches": [],
        "wireSizeBytes": body.wire_size_bytes,
        "decodedSizeBytes": body.decoded_size_bytes,
        "viewSizeBytes": body.decoded_size_bytes,
        "offsetUnit": "decodedBodyBytes",
        "offset": body.offset,
        "returnedBytes": body.returned_bytes,
        "nextOffset": if body.has_more { json!(body.offset + body.returned_bytes as u64) } else { Value::Null },
        "hasMore": body.has_more,
        "captureTruncated": body.capture_truncated,
        "scanTruncated": false,
        "truncatedReasons": reasons,
        "redactedFields": [],
        "structureParsed": false,
        "hash": { "algorithm": "sha256", "value": sha256_hex(&body.bytes), "scope": "returnedDecodedBytes" },
    });
    Ok((data, ToolMeta::new(truncated, redacted, None)))
}

#[allow(clippy::too_many_arguments)]
fn extract_body(
    store: &BodyStore,
    request: &GetSessionBodyRequest,
    session_id: &str,
    part: BodyPart,
    reference: &StoredBodyReference,
    sizes: &BodySizes,
    json_paths: &[Vec<JsonPathSegment>],
    text_query: Option<&str>,
    redactor: &Redactor,
    max_response_bytes: usize,
) -> Result<(Value, ToolMeta), ToolError> {
    let raw = request.redaction_mode == BodyRedactionMode::Raw;
    if text_query.is_some() && sizes.decoded_size_bytes > MAX_TEXT_QUERY_SCAN_BYTES as u64 {
        return Err(text_query_scan_limit_error(
            sizes.decoded_size_bytes,
            MAX_TEXT_QUERY_SCAN_BYTES,
        ));
    }

    let extraction = if json_paths.is_empty() {
        None
    } else {
        Some(
            extract_json_paths_with_budget(
                store,
                reference,
                sizes.decoded_size_bytes,
                json_paths,
                raw,
                redactor,
                max_response_bytes.saturating_sub(SIDE_WRAPPER_RESERVE_BYTES),
            )
            .map_err(|error| add_body_error_context(error, part))?,
        )
    };
    let mut json_values = extraction
        .as_ref()
        .map(|result| result.values.clone())
        .unwrap_or_default();
    let mut redacted_fields = extraction
        .as_ref()
        .map(|result| result.redacted_fields.clone())
        .unwrap_or_default();
    let mut hash = extraction.as_ref().map(|result| result.hash.clone());
    let view_size_bytes = extraction
        .as_ref()
        .map(|result| json!(result.view_size_bytes))
        .unwrap_or(Value::Null);
    let value_limited = extraction.as_ref().is_some_and(|result| result.truncated);

    let mut text_match_results = Vec::new();
    let mut result_limited = false;
    let mut structure_parsed = extraction.is_some();
    if let Some(query) = text_query {
        let context_bytes = request
            .context_bytes
            .unwrap_or(DEFAULT_CONTEXT_BYTES)
            .min(MAX_CONTEXT_BYTES);
        let search = search_text(
            store,
            reference,
            sizes.decoded_size_bytes,
            query,
            context_bytes,
            raw,
            redactor,
            MAX_TEXT_QUERY_SCAN_BYTES,
        )
        .map_err(|error| add_body_error_context(error, part))?;
        redacted_fields.extend(search.redacted_fields);
        if extraction.is_none() {
            // Only raw mode discloses the original digest (see the nulling
            // below): a redacted view plus the raw hash is a guessing oracle.
            hash = search.hash;
            structure_parsed = search.structure_parsed;
        }
        result_limited = search.limited;
        text_match_results = search.matches;
    }

    if json_values.is_empty() {
        json_values = Vec::new();
    }
    // P3: the digest is computed over the ORIGINAL bytes. Exposing it alongside a
    // redacted view gives a brute-force oracle for short bodies ("did this
    // redacted payload contain token X?"), so only raw mode may disclose it. The
    // redacted text view has its own `returnedViewRange` hash where a digest is
    // useful.
    if !raw {
        hash = None;
    }
    let json_payload_size = if json_values.is_empty() {
        0
    } else {
        serde_json::to_vec(&json_values).map_or(0, |value| value.len())
    };
    let text_payload_size = if text_match_results.is_empty() {
        0
    } else {
        serde_json::to_vec(&text_match_results).map_or(0, |value| value.len())
    };
    let returned_bytes = json_payload_size + text_payload_size;
    let reasons = body_truncation_reasons(
        sizes.capture_truncated,
        false,
        false,
        result_limited || value_limited,
    );
    let truncated = !reasons.is_empty();
    redacted_fields.sort();
    redacted_fields.dedup();
    let data = json!({
        "sessionId": session_id,
        "part": part_label(part),
        "contentType": reference.mime_type,
        "contentEncoding": reference.encoding,
        "encoding": "json",
        "isUtf8": true,
        "text": Value::Null,
        "base64": Value::Null,
        "jsonPaths": json_values,
        "textMatches": text_match_results,
        "wireSizeBytes": sizes.wire_size_bytes,
        "decodedSizeBytes": sizes.decoded_size_bytes,
        "viewSizeBytes": view_size_bytes,
        "offsetUnit": "none",
        "offset": 0,
        "returnedBytes": returned_bytes,
        "nextOffset": Value::Null,
        "hasMore": false,
        "captureTruncated": sizes.capture_truncated,
        "scanTruncated": false,
        "truncatedReasons": reasons,
        "redactedFields": redacted_fields,
        "structureParsed": structure_parsed,
        "hash": hash.map(|value| json!({
            "algorithm": "sha256",
            "value": value,
            "scope": "decodedBody",
        })),
    });
    Ok((data, ToolMeta::new(truncated, !raw, None)))
}

/// Decode `application/x-www-form-urlencoded` or `multipart/form-data` bodies
/// into structured parameters. Values are redacted by parameter name and by
/// detected value formats, exactly like query parameters and JSON fields.
#[allow(clippy::too_many_arguments)]
fn extract_form_body(
    store: &BodyStore,
    request: &GetSessionBodyRequest,
    session_id: &str,
    part: BodyPart,
    reference: &StoredBodyReference,
    sizes: &BodySizes,
    form_param_names: &[String],
    redactor: &Redactor,
) -> Result<(Value, ToolMeta), ToolError> {
    let body = read_full_body(store, reference, MAX_BODY_SCAN_BYTES)?;
    if body.scan_truncated {
        return Err(ToolError::new(
            "BODY_TOO_LARGE",
            format!(
                "Form parameter extraction requires scanning the complete body, but it exceeds {} bytes.",
                MAX_BODY_SCAN_BYTES
            ),
        )
        .with_details(json!({
            "decodedSizeBytes": sizes.decoded_size_bytes,
            "scanLimitBytes": MAX_BODY_SCAN_BYTES,
        })));
    }

    let content_type = reference.mime_type.as_deref().unwrap_or("");
    let lowered = content_type.to_ascii_lowercase();
    let format = if lowered.contains("multipart/form-data") {
        FormFormat::Multipart
    } else if lowered.contains("x-www-form-urlencoded") {
        FormFormat::Urlencoded
    } else {
        return Err(ToolError::new(
            "BODY_NOT_FORM",
            "Form parameter extraction requires application/x-www-form-urlencoded or multipart/form-data.",
        )
        .with_details(json!({
            "reason": "notForm",
            "part": part_label(part),
            "contentType": reference.mime_type,
        })));
    };

    let parts = match format {
        FormFormat::Urlencoded => parse_urlencoded_form(&body.bytes),
        FormFormat::Multipart => {
            let boundary = multipart_boundary(content_type).ok_or_else(|| {
                ToolError::new(
                    "BODY_NOT_FORM",
                    "multipart/form-data is missing a usable boundary parameter.",
                )
                .with_details(json!({ "reason": "invalidBoundary", "part": part_label(part) }))
            })?;
            parse_multipart_form(&body.bytes, &boundary).map_err(|message| {
                ToolError::new(
                    "BODY_NOT_FORM",
                    format!("The multipart body could not be parsed: {message}."),
                )
                .with_details(json!({ "reason": "malformedMultipart", "part": part_label(part) }))
            })?
        }
    };

    let raw = request.redaction_mode == BodyRedactionMode::Raw;
    let mut redacted_fields = Vec::new();
    let mut entries = Vec::new();
    let mut limited = false;
    let mut budget = 0usize;

    if form_param_names.is_empty() {
        for form_part in parts.iter().take(MAX_FORM_PARAMS) {
            let Some(entry) = form_entry(
                form_part,
                raw,
                redactor,
                &mut redacted_fields,
                &mut budget,
                &mut limited,
            ) else {
                break;
            };
            entries.push(entry);
        }
        if parts.len() > MAX_FORM_PARAMS {
            limited = true;
        }
    } else {
        for name in form_param_names {
            let mut matched = false;
            for form_part in parts.iter().filter(|form_part| form_part.name == *name) {
                matched = true;
                let Some(entry) = form_entry(
                    form_part,
                    raw,
                    redactor,
                    &mut redacted_fields,
                    &mut budget,
                    &mut limited,
                ) else {
                    break;
                };
                entries.push(entry);
            }
            if !matched {
                entries.push(json!({
                    "name": name,
                    "found": false,
                    "value": Value::Null,
                    "valueType": "missing",
                    "truncated": false,
                }));
            }
        }
    }

    let returned_bytes = serde_json::to_vec(&entries).map_or(0, |value| value.len());
    let reasons = body_truncation_reasons(sizes.capture_truncated, false, false, limited);
    let truncated = !reasons.is_empty();
    redacted_fields.sort();
    redacted_fields.dedup();
    let data = json!({
        "sessionId": session_id,
        "part": part_label(part),
        "contentType": reference.mime_type,
        "contentEncoding": reference.encoding,
        "encoding": "form",
        "isUtf8": std::str::from_utf8(&body.bytes).is_ok(),
        "text": Value::Null,
        "base64": Value::Null,
        "jsonPaths": [],
        "textMatches": [],
        "formFormat": format.as_str(),
        "formParams": entries,
        "formParamCount": parts.len(),
        "formParamsTruncated": limited,
        "wireSizeBytes": sizes.wire_size_bytes,
        "decodedSizeBytes": sizes.decoded_size_bytes,
        // Form selection returns a filtered view, so there is no single
        // complete view size to report.
        "viewSizeBytes": Value::Null,
        "offsetUnit": "none",
        "offset": 0,
        "returnedBytes": returned_bytes,
        "nextOffset": Value::Null,
        "hasMore": false,
        "captureTruncated": sizes.capture_truncated,
        "scanTruncated": false,
        "truncatedReasons": reasons,
        "redactedFields": redacted_fields,
        "structureParsed": !limited,
        // P3: same rule as the JSON/text view — a redacted form view must not
        // carry the digest of the original bytes (guess oracle for short bodies).
        "hash": body_hash_value(raw, &body.bytes),
    });
    Ok((data, ToolMeta::new(truncated, !raw, None)))
}

/// Raw-byte digest exposed on a body view, or null for a redacted view.
fn body_hash_value(raw: bool, bytes: &[u8]) -> Value {
    if raw {
        json!({ "algorithm": "sha256", "value": sha256_hex(bytes), "scope": "decodedBody" })
    } else {
        Value::Null
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormFormat {
    Urlencoded,
    Multipart,
}

impl FormFormat {
    fn as_str(self) -> &'static str {
        match self {
            Self::Urlencoded => "urlencoded",
            Self::Multipart => "multipart",
        }
    }
}

#[derive(Debug, Clone)]
struct FormPart {
    name: String,
    value: Option<String>,
    filename: Option<String>,
    content_type: Option<String>,
    size_bytes: u64,
}

fn parse_urlencoded_form(body: &[u8]) -> Vec<FormPart> {
    form_urlencoded::parse(body)
        .map(|(name, value)| {
            let value = value.into_owned();
            FormPart {
                name: name.into_owned(),
                size_bytes: value.len() as u64,
                value: Some(value),
                filename: None,
                content_type: None,
            }
        })
        .collect()
}

fn multipart_boundary(content_type: &str) -> Option<String> {
    for parameter in content_type.split(';').skip(1) {
        let Some((key, value)) = parameter.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("boundary") {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(value);
        let value = value.trim();
        if value.is_empty() || value.len() > 200 {
            return None;
        }
        return Some(value.to_string());
    }
    None
}

fn parse_multipart_form(body: &[u8], boundary: &str) -> Result<Vec<FormPart>, &'static str> {
    let delimiter = format!("--{boundary}").into_bytes();
    let mut parts = Vec::new();
    let mut cursor = 0usize;
    let mut closed = false;

    while let Some(relative) = find_subslice(&body[cursor..], &delimiter) {
        let mut position = cursor + relative + delimiter.len();
        if body[position..].starts_with(b"--") {
            closed = true;
            break;
        }
        while position < body.len() && matches!(body[position], b' ' | b'\t') {
            position += 1;
        }
        position = skip_line_break(body, position)
            .ok_or("the boundary is not followed by a line break")?;
        let (headers_end, value_start) =
            find_header_terminator(body, position).ok_or("part headers are not terminated")?;
        let next = find_subslice(&body[value_start..], &delimiter)
            .ok_or("the closing boundary is missing")?;
        let mut value_end = value_start + next;
        // The delimiter is preceded by exactly one line break that belongs to
        // the wire format, not to the part payload.
        if value_end >= 2 && &body[value_end - 2..value_end] == b"\r\n" {
            value_end -= 2;
        } else if value_end >= 1 && body[value_end - 1] == b'\n' {
            value_end -= 1;
        }
        let (name, filename, content_type) = parse_multipart_headers(&body[position..headers_end]);
        if let Some(name) = name {
            parts.push(new_form_part(
                name,
                filename,
                content_type,
                &body[value_start..value_end],
            ));
        }
        cursor = value_start + next;
    }

    if !closed {
        return Err("the closing boundary is missing");
    }
    Ok(parts)
}

fn new_form_part(
    name: String,
    filename: Option<String>,
    content_type: Option<String>,
    value: &[u8],
) -> FormPart {
    let size_bytes = value.len() as u64;
    if filename.is_some() {
        return FormPart {
            name,
            value: None,
            filename,
            content_type,
            size_bytes,
        };
    }
    match std::str::from_utf8(value) {
        Ok(text) => FormPart {
            name,
            value: Some(text.to_string()),
            filename: None,
            content_type,
            size_bytes,
        },
        Err(_) => FormPart {
            name,
            value: None,
            filename: None,
            content_type,
            size_bytes,
        },
    }
}

fn parse_multipart_headers(headers: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    let mut name = None;
    let mut filename = None;
    let mut content_type = None;
    for line in headers.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let Some((header, value)) = line.split_once(':') else {
            continue;
        };
        match header.trim().to_ascii_lowercase().as_str() {
            "content-disposition" => {
                for (key, value) in parse_header_parameters(value.trim()) {
                    match key.as_str() {
                        "name" => name = Some(value),
                        "filename" => filename = Some(value),
                        _ => {}
                    }
                }
            }
            "content-type" if !value.trim().is_empty() => {
                content_type = Some(value.trim().to_string());
            }
            _ => {}
        }
    }
    (name, filename, content_type)
}

fn parse_header_parameters(value: &str) -> Vec<(String, String)> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut escaped = false;
    for character in value.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        match character {
            '\\' if quoted => {
                current.push(character);
                escaped = true;
            }
            '"' => {
                quoted = !quoted;
                current.push(character);
            }
            ';' if !quoted => segments.push(std::mem::take(&mut current)),
            _ => current.push(character),
        }
    }
    segments.push(current);

    let mut parameters = Vec::new();
    for segment in segments.into_iter().skip(1) {
        let Some((key, raw)) = segment.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if key.is_empty() {
            continue;
        }
        parameters.push((key, unquote_header_value(raw.trim())));
    }
    parameters
}

fn unquote_header_value(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"') else {
        return value.to_string();
    };
    let Some(inner) = inner.strip_suffix('"') else {
        return inner.to_string();
    };
    let mut output = String::with_capacity(inner.len());
    let mut escaped = false;
    for character in inner.chars() {
        if escaped {
            output.push(character);
            escaped = false;
            continue;
        }
        if character == '\\' {
            escaped = true;
            continue;
        }
        output.push(character);
    }
    output
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn skip_line_break(body: &[u8], position: usize) -> Option<usize> {
    if body[position..].starts_with(b"\r\n") {
        Some(position + 2)
    } else if body[position..].starts_with(b"\n") {
        Some(position + 1)
    } else {
        None
    }
}

fn find_header_terminator(body: &[u8], from: usize) -> Option<(usize, usize)> {
    let window = &body[from..];
    if let Some(index) = find_subslice(window, b"\r\n\r\n") {
        return Some((from + index, from + index + 4));
    }
    find_subslice(window, b"\n\n").map(|index| (from + index, from + index + 2))
}

fn form_entry(
    form_part: &FormPart,
    raw: bool,
    redactor: &Redactor,
    redacted_fields: &mut Vec<String>,
    budget: &mut usize,
    limited: &mut bool,
) -> Option<Value> {
    let entry = match &form_part.value {
        Some(value) => {
            let (value, fields) = if raw {
                (value.clone(), Vec::new())
            } else {
                let output = redactor.redact_named_value(&form_part.name, value);
                (output.value, output.fields)
            };
            redacted_fields.extend(fields);
            let (value, truncated) = truncate_form_value(&value);
            json!({
                "name": form_part.name,
                "found": true,
                "value": value,
                "valueType": "text",
                "sizeBytes": form_part.size_bytes,
                "truncated": truncated,
            })
        }
        None => {
            let mut entry = json!({
                "name": form_part.name,
                "found": true,
                "value": Value::Null,
                "valueType": if form_part.filename.is_some() { "file" } else { "binary" },
                "sizeBytes": form_part.size_bytes,
                "truncated": false,
            });
            if let Some(filename) = &form_part.filename {
                let (filename, fields) = if raw {
                    (filename.clone(), Vec::new())
                } else {
                    let output = redactor.redact_text(filename);
                    (output.value, output.fields)
                };
                redacted_fields.extend(fields);
                entry["fileName"] = json!(filename);
            }
            if let Some(content_type) = &form_part.content_type {
                entry["contentType"] = json!(content_type);
            }
            entry
        }
    };

    let size = serde_json::to_vec(&entry).map_or(0, |value| value.len());
    if budget.saturating_add(size) > MAX_FORM_TOTAL_BYTES {
        *limited = true;
        return None;
    }
    *budget += size;
    Some(entry)
}

fn truncate_form_value(value: &str) -> (String, bool) {
    if value.len() <= MAX_FORM_VALUE_BYTES {
        return (value.to_string(), false);
    }
    let mut end = MAX_FORM_VALUE_BYTES;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    (format!("{}…[truncated]", &value[..end]), true)
}

#[allow(clippy::too_many_arguments)]
fn extract_fields_from_reference(
    store: &BodyStore,
    session_id: &str,
    reference: &StoredBodyReference,
    decoded_size_bytes: u64,
    json_paths: &[Vec<JsonPathSegment>],
    raw: bool,
    redactor: &Redactor,
    result_budget_bytes: usize,
) -> Result<(Vec<Value>, bool), ToolError> {
    let _ = session_id;
    let extraction = extract_json_paths_with_budget(
        store,
        reference,
        decoded_size_bytes,
        json_paths,
        raw,
        redactor,
        result_budget_bytes,
    )?;
    Ok((extraction.values, extraction.truncated))
}

pub(crate) fn parse_stored_body_reference(raw: &str) -> Option<StoredBodyReference> {
    serde_json::from_str::<StoredBodyReferenceJson>(raw)
        .ok()
        .map(StoredBodyReference::from)
}

pub(crate) fn load_required_body_reference<'a>(
    state: &'a AppContext,
    session_id: &'a str,
    part: BodyPart,
) -> impl std::future::Future<Output = Result<StoredBodyReference, ToolError>> + 'a {
    let session_id = session_id.to_string();
    async move {
        state
            .with_db(move |connection| load_body_reference(connection, &session_id, part))
            .await?
            .ok_or_else(|| {
                body_error(
                    "BODY_NOT_FOUND",
                    "The requested body was not captured for this session.",
                    "notCaptured",
                    part,
                )
            })
    }
}

pub(crate) fn load_body_reference(
    connection: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
    part: BodyPart,
) -> Result<Option<StoredBodyReference>, aiproxy_db::DbError> {
    let sql = match part {
        BodyPart::Request => {
            "SELECT request_body_ref FROM session_details WHERE session_summary_id=?1"
        }
        BodyPart::Response => {
            "SELECT response_body_ref FROM session_details WHERE session_summary_id=?1"
        }
    };
    let mut statement = connection
        .prepare_cached(sql)
        .map_err(|error| aiproxy_db::DbError::query("prepare body reference lookup", error))?;
    let value = statement
        .query_row([session_id], |row| row.get::<_, Option<String>>(0))
        .optional()
        .map_err(|error| aiproxy_db::DbError::query("load body reference", error))?
        .flatten();
    Ok(value.and_then(|value| parse_stored_body_reference(&value)))
}

pub(crate) fn read_body_bytes(
    store: &BodyStore,
    reference: &StoredBodyReference,
    offset: u64,
    max_bytes: usize,
) -> Result<BodyBytes, ToolError> {
    if let Some(file_path) = &reference.file_path {
        let range = store
            .read_body_range(file_path, offset, max_bytes)
            .map_err(|error| {
                ToolError::new(
                    "BODY_NOT_FOUND",
                    format!("The stored body file is unavailable: {error}"),
                )
                .with_details(json!({ "reason": "fileMissing" }))
            })?;
        return Ok(BodyBytes {
            bytes: range.bytes,
            decoded_size_bytes: range.original_size_bytes,
            wire_size_bytes: wire_size(reference, range.original_size_bytes),
            offset: range.offset,
            returned_bytes: range.returned_bytes,
            has_more: range.truncated,
            capture_truncated: reference.truncated,
        });
    }

    let decoded = decode_inline_reference(reference)?;
    let decoded_size_bytes = decoded.len() as u64;
    if offset > decoded_size_bytes {
        return Err(ToolError::invalid(
            "Body offset exceeds the decoded body size.",
        ));
    }
    let start = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(decoded.len());
    let end = start.saturating_add(max_bytes).min(decoded.len());
    Ok(BodyBytes {
        bytes: decoded[start..end].to_vec(),
        decoded_size_bytes,
        wire_size_bytes: wire_size(reference, decoded_size_bytes),
        offset,
        returned_bytes: end - start,
        has_more: end < decoded.len(),
        capture_truncated: reference.truncated,
    })
}

struct FullBody {
    bytes: Vec<u8>,
    scan_truncated: bool,
}

fn read_full_body(
    store: &BodyStore,
    reference: &StoredBodyReference,
    max_bytes: usize,
) -> Result<FullBody, ToolError> {
    let page = read_body_bytes(store, reference, 0, max_bytes)?;
    Ok(FullBody {
        bytes: page.bytes,
        scan_truncated: page.has_more,
    })
}

fn body_sizes(store: &BodyStore, reference: &StoredBodyReference) -> Result<BodySizes, ToolError> {
    let decoded_size_bytes = if let Some(file_path) = &reference.file_path {
        store
            .read_body_range(file_path, 0, 0)
            .map_err(|error| {
                ToolError::new(
                    "BODY_NOT_FOUND",
                    format!("The stored body file is unavailable: {error}"),
                )
                .with_details(json!({ "reason": "fileMissing" }))
            })?
            .original_size_bytes
    } else {
        decode_inline_reference(reference)?.len() as u64
    };
    Ok(BodySizes {
        wire_size_bytes: wire_size(reference, decoded_size_bytes),
        decoded_size_bytes,
        capture_truncated: reference.truncated,
    })
}

fn wire_size(reference: &StoredBodyReference, decoded_size_bytes: u64) -> u64 {
    if reference.size_bytes > 0 {
        reference.size_bytes
    } else {
        decoded_size_bytes
    }
}

pub(crate) fn decode_inline_reference(
    reference: &StoredBodyReference,
) -> Result<Vec<u8>, ToolError> {
    if let Some(base64_text) = &reference.base64_text {
        STANDARD.decode(base64_text).map_err(|error| {
            ToolError::new(
                "BODY_NOT_FOUND",
                format!("The inline body reference is invalid: {error}"),
            )
            .with_details(json!({ "reason": "corruptReference" }))
        })
    } else if let Some(inline_text) = &reference.inline_text {
        Ok(inline_text.as_bytes().to_vec())
    } else {
        Err(ToolError::new(
            "BODY_NOT_FOUND",
            "The body reference contains no readable payload.",
        )
        .with_details(json!({ "reason": "corruptReference" })))
    }
}

struct TextPage {
    text: String,
    offset: u64,
    returned_bytes: usize,
    next_offset: Option<u64>,
    has_more: bool,
}

fn slice_text_page(text: &str, offset: u64, max_bytes: usize) -> Result<TextPage, ToolError> {
    let offset = usize::try_from(offset).unwrap_or(usize::MAX);
    if offset > text.len() {
        return Err(ToolError::invalid(
            "Body offset exceeds the decoded view size.",
        ));
    }
    if !text.is_char_boundary(offset) {
        return Err(ToolError::invalid(
            "Body offset must fall on a UTF-8 character boundary.",
        ));
    }
    let mut end = offset.saturating_add(max_bytes).min(text.len());
    while end > offset && !text.is_char_boundary(end) {
        end -= 1;
    }
    if end == offset && offset < text.len() && max_bytes > 0 {
        end = text[offset..]
            .char_indices()
            .nth(1)
            .map(|(index, _)| offset + index)
            .unwrap_or(text.len());
    }
    let has_more = end < text.len();
    Ok(TextPage {
        text: text[offset..end].to_string(),
        offset: offset as u64,
        returned_bytes: end - offset,
        next_offset: has_more.then_some(end as u64),
        has_more,
    })
}

fn validate_text_query(query: Option<&str>) -> Result<Option<&str>, ToolError> {
    let Some(query) = query else {
        return Ok(None);
    };
    let query = query.trim();
    if query.is_empty() {
        return Err(ToolError::invalid(
            "textQuery must not be empty or whitespace-only.",
        ));
    }
    if query.chars().count() > 256 {
        return Err(ToolError::invalid(
            "textQuery must be at most 256 characters.",
        ));
    }
    Ok(Some(query))
}

fn validate_form_param_names(names: &[String]) -> Result<Vec<String>, ToolError> {
    if names.len() > MAX_FORM_PARAM_NAMES {
        return Err(ToolError::invalid(format!(
            "formParamNames accepts at most {MAX_FORM_PARAM_NAMES} values."
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut output = Vec::with_capacity(names.len());
    for name in names {
        let name = name.trim();
        if name.is_empty() {
            return Err(ToolError::invalid(
                "formParamNames must not contain empty names.",
            ));
        }
        if name.chars().count() > MAX_FORM_PARAM_NAME_CHARS {
            return Err(ToolError::invalid(format!(
                "formParamNames entries must be at most {MAX_FORM_PARAM_NAME_CHARS} characters."
            ))
            .with_details(json!({ "name": name })));
        }
        if seen.insert(name.to_string()) {
            output.push(name.to_string());
        }
    }
    Ok(output)
}

pub(crate) fn parse_json_paths(paths: &[String]) -> Result<Vec<Vec<JsonPathSegment>>, ToolError> {
    if paths.len() > MAX_JSON_PATHS {
        return Err(ToolError::invalid(format!(
            "jsonPaths accepts at most {MAX_JSON_PATHS} values."
        )));
    }
    paths
        .iter()
        .map(|path| {
            parse_json_path(path).map_err(|message| {
                ToolError::new("JSON_PATH_INVALID", message).with_details(json!({ "path": path }))
            })
        })
        .collect()
}

fn parse_json_path(path: &str) -> Result<Vec<JsonPathSegment>, String> {
    let path = path.trim();
    if !path.starts_with('$') {
        return Err("JSON path must start with $.".to_string());
    }
    let mut segments = Vec::new();
    let bytes = path.as_bytes();
    let mut position = 1;
    while position < path.len() {
        match bytes[position] {
            b'.' => {
                position += 1;
                let key_start = position;
                while position < path.len() && bytes[position] != b'.' && bytes[position] != b'[' {
                    position += 1;
                }
                if key_start == position {
                    return Err("JSON path contains an empty property segment.".to_string());
                }
                let key = &path[key_start..position];
                if key.chars().any(char::is_control) {
                    return Err("JSON path property contains a control character.".to_string());
                }
                segments.push(JsonPathSegment::Key(key.to_string()));
            }
            b'[' => {
                let (segment, next_position) = parse_bracket_segment(path, position)?;
                segments.push(segment);
                position = next_position;
            }
            _ => {
                return Err(
                    "JSON path must use dot or bracket notation, for example $.key or $['key']."
                        .to_string(),
                );
            }
        }
    }
    Ok(segments)
}

/// Evaluate the same JSONPath syntax used by session field extraction without
/// the response-size projection. Callers that need a size-bounded tool result
/// must still use the normal extraction path.
pub fn json_path_matches<'a>(value: &'a Value, path: &str) -> Result<Vec<&'a Value>, String> {
    let segments = parse_json_path(path)?;
    Ok(extract_matches(value, &segments))
}

fn parse_bracket_segment(path: &str, open: usize) -> Result<(JsonPathSegment, usize), String> {
    let inner_start = open + 1;
    if inner_start >= path.len() {
        return Err("JSON path is missing a closing ].".to_string());
    }
    if path[inner_start..].starts_with('*') {
        let close = inner_start + 1;
        if path.as_bytes().get(close) != Some(&b']') {
            return Err("Invalid wildcard JSON path segment.".to_string());
        }
        return Ok((JsonPathSegment::Wildcard, close + 1));
    }
    if let Some(quote) = path[inner_start..]
        .chars()
        .next()
        .filter(|value| matches!(value, '\'' | '"'))
    {
        let mut output = String::new();
        let mut escaped = false;
        let content_start = inner_start + quote.len_utf8();
        for (offset, character) in path[content_start..].char_indices() {
            if escaped {
                output.push(character);
                escaped = false;
                continue;
            }
            if character == '\\' {
                escaped = true;
                continue;
            }
            if character == quote {
                let close = content_start + offset + character.len_utf8();
                if path.as_bytes().get(close) != Some(&b']') {
                    return Err("Quoted JSON path property must be followed by ].".to_string());
                }
                return Ok((JsonPathSegment::Key(output), close + 1));
            }
            output.push(character);
        }
        return Err("JSON path contains an unterminated quoted property.".to_string());
    }
    let closing = path[inner_start..]
        .find(']')
        .ok_or_else(|| "JSON path is missing a closing ].".to_string())?;
    let closing = inner_start + closing;
    let item = &path[inner_start..closing];
    if item.is_empty() || !item.chars().all(|character| character.is_ascii_digit()) {
        return Err("Bracket JSON path segment must be an array index or *.".to_string());
    }
    let index = item
        .parse::<usize>()
        .map_err(|_| "JSON path array index is too large.".to_string())?;
    Ok((JsonPathSegment::Index(index), closing + 1))
}

pub(crate) fn extract_json_path(value: &Value, path: &str, segments: &[JsonPathSegment]) -> Value {
    let matches = extract_matches(value, segments);
    if matches.is_empty() {
        return json!({
            "path": path,
            "found": false,
            "value": Value::Null,
            "valueType": "missing",
            "matchCount": 0,
            "truncated": false,
        });
    }

    let contains_wildcard = segments
        .iter()
        .any(|segment| matches!(segment, JsonPathSegment::Wildcard));
    let value_type = matches
        .first()
        .map(|value| json_type_name(value))
        .unwrap_or("missing");
    let mut truncated = false;
    let value = if contains_wildcard || matches.len() > 1 {
        let values = matches
            .into_iter()
            .map(|value| {
                let (value, value_truncated) = bounded_json_value(value);
                truncated |= value_truncated;
                value
            })
            .collect::<Vec<_>>();
        Value::Array(values)
    } else {
        let (value, value_truncated) = bounded_json_value(matches[0]);
        truncated = value_truncated;
        value
    };
    json!({
        "path": path,
        "found": true,
        "value": value,
        "valueType": if contains_wildcard { "array" } else { value_type },
        "matchCount": if contains_wildcard { matches_len(&value) } else { 1 },
        "truncated": truncated,
    })
}

fn matches_len(value: &Value) -> usize {
    value.as_array().map_or(1, Vec::len)
}

fn extract_matches<'a>(value: &'a Value, segments: &[JsonPathSegment]) -> Vec<&'a Value> {
    let Some((segment, rest)) = segments.split_first() else {
        return vec![value];
    };
    match (segment, value) {
        (JsonPathSegment::Key(key), Value::Object(object)) => object
            .get(key)
            .map(|value| extract_matches(value, rest))
            .unwrap_or_default(),
        (JsonPathSegment::Index(index), Value::Array(items)) => items
            .get(*index)
            .map(|value| extract_matches(value, rest))
            .unwrap_or_default(),
        (JsonPathSegment::Wildcard, Value::Array(items)) => items
            .iter()
            .flat_map(|value| extract_matches(value, rest))
            .collect(),
        (JsonPathSegment::Wildcard, Value::Object(object)) => object
            .values()
            .flat_map(|value| extract_matches(value, rest))
            .collect(),
        _ => Vec::new(),
    }
}

fn bounded_json_value(value: &Value) -> (Value, bool) {
    let serialized = serde_json::to_vec(value).unwrap_or_default();
    if serialized.len() <= MAX_JSON_PATH_VALUE_BYTES {
        return (value.clone(), false);
    }
    if let Value::String(text) = value {
        let mut end = MAX_JSON_PATH_VALUE_BYTES.min(text.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return (Value::String(format!("{}…[truncated]", &text[..end])), true);
    }
    let mut end = MAX_JSON_PATH_VALUE_BYTES.min(serialized.len());
    while end > 0 && std::str::from_utf8(&serialized[..end]).is_err() {
        end -= 1;
    }
    (
        Value::String(format!(
            "{}…[truncated JSON value: {} bytes]",
            String::from_utf8_lossy(&serialized[..end]),
            serialized.len()
        )),
        true,
    )
}

pub(crate) fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub(crate) fn render_json_path(segments: &[JsonPathSegment]) -> String {
    let mut path = "$".to_string();
    for segment in segments {
        match segment {
            JsonPathSegment::Key(key)
                if !key.is_empty()
                    && key.chars().all(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
                    }) =>
            {
                path.push('.');
                path.push_str(key);
            }
            JsonPathSegment::Key(key) => {
                path.push_str("['");
                path.push_str(&key.replace('\\', "\\\\").replace('\'', "\\'"));
                path.push_str("']");
            }
            JsonPathSegment::Index(index) => {
                path.push('[');
                path.push_str(&index.to_string());
                path.push(']');
            }
            JsonPathSegment::Wildcard => path.push_str("[*]"),
        }
    }
    path
}

fn body_truncation_reasons(
    capture_truncated: bool,
    scan_truncated: bool,
    page_has_more: bool,
    result_limited: bool,
) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if capture_truncated {
        reasons.push("captureLimit");
    }
    if scan_truncated {
        reasons.push("scanLimit");
    }
    if page_has_more {
        reasons.push("pageLimit");
    }
    if result_limited {
        reasons.push("resultLimit");
    }
    reasons
}

pub(crate) fn require_session_details(state: &AppContext) -> Result<(), ToolError> {
    if state
        .capabilities()
        .is_some_and(|capabilities| capabilities.session_details)
    {
        return Ok(());
    }
    Err(ToolError::new(
        "SCHEMA_INCOMPATIBLE",
        "Body access is unavailable until AIProxy migrates the database. Open AIProxy once, then retry.",
    ))
}

fn body_error(code: &'static str, message: &str, reason: &str, part: BodyPart) -> ToolError {
    ToolError::new(code, message).with_details(json!({
        "reason": reason,
        "part": part_label(part),
    }))
}

fn add_body_error_context(mut error: ToolError, part: BodyPart) -> ToolError {
    match error.details.as_mut().and_then(Value::as_object_mut) {
        Some(details) => {
            details
                .entry("part".to_string())
                .or_insert_with(|| json!(part_label(part)));
        }
        None => {
            error.details = Some(json!({ "part": part_label(part) }));
        }
    }
    error
}

pub(crate) fn field_item_error(
    requested: &str,
    session_id: Option<&str>,
    code: &str,
    message: &str,
    details: Option<Value>,
) -> Value {
    let mut output = json!({
        "requestedSessionId": requested,
        "sessionId": session_id,
        "error": { "code": code, "message": message },
    });
    if let Some(details) = details {
        output["error"]["details"] = details;
    }
    output
}

pub(crate) async fn run_blocking<T, F>(operation: F) -> Result<T, ToolError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ToolError> + Send + 'static,
{
    match tokio::time::timeout(
        crate::context::TOOL_TIMEOUT,
        tokio::task::spawn_blocking(operation),
    )
    .await
    {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(ToolError::new(
            "INTERNAL_ERROR",
            format!("body worker failed: {error}"),
        )),
        Err(_) => Err(ToolError::new(
            "TOOL_TIMEOUT",
            "Body processing timed out. Request fewer fields or use a narrower path.",
        )
        .retryable(true)),
    }
}

fn charge_batch_scan_budget(scanned_bytes: u64, decoded_size_bytes: u64) -> Result<u64, ToolError> {
    if decoded_size_bytes > MAX_JSON_PATH_SCAN_BYTES as u64 {
        return Err(ToolError::new(
            "BODY_TOO_LARGE",
            format!(
                "JSON field extraction requires scanning the complete body, but it exceeds {} bytes.",
                MAX_JSON_PATH_SCAN_BYTES
            ),
        )
        .with_details(json!({
            "reason": "scanLimit",
            "decodedSizeBytes": decoded_size_bytes,
            "scanLimitBytes": MAX_JSON_PATH_SCAN_BYTES,
        })));
    }

    let next_scanned = scanned_bytes.saturating_add(decoded_size_bytes);
    if next_scanned > MAX_BATCH_JSON_SCAN_BYTES {
        return Err(ToolError::new(
            "BODY_TOO_LARGE",
            format!(
                "The batch exceeds the {} byte JSON scan budget. Split sessionIds into smaller batches.",
                MAX_BATCH_JSON_SCAN_BYTES
            ),
        )
        .with_details(json!({
            "reason": "batchScanLimit",
            "batchScanLimitBytes": MAX_BATCH_JSON_SCAN_BYTES,
            "batchScannedBytes": scanned_bytes,
            "decodedSizeBytes": decoded_size_bytes,
        })));
    }
    Ok(next_scanned)
}

pub(crate) fn part_label(part: BodyPart) -> &'static str {
    match part {
        BodyPart::Request => "request",
        BodyPart::Response => "response",
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Debug, Deserialize)]
struct StoredBodyReferenceJson {
    file_path: Option<String>,
    inline_text: Option<String>,
    base64_text: Option<String>,
    mime_type: Option<String>,
    encoding: Option<String>,
    #[serde(default)]
    size_bytes: u64,
    #[serde(default)]
    truncated: bool,
    #[serde(default, alias = "bodyLayerSource")]
    body_layer_source: Option<aiproxy_protobuf::BodyLayerSource>,
}

impl From<StoredBodyReferenceJson> for StoredBodyReference {
    fn from(value: StoredBodyReferenceJson) -> Self {
        Self {
            file_path: value.file_path,
            inline_text: value.inline_text,
            base64_text: value.base64_text,
            mime_type: value.mime_type,
            encoding: value.encoding,
            size_bytes: value.size_bytes,
            truncated: value.truncated,
            body_layer_source: value.body_layer_source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn reference(inline_text: &str) -> StoredBodyReference {
        StoredBodyReference {
            file_path: None,
            inline_text: Some(inline_text.to_string()),
            base64_text: None,
            mime_type: Some("application/json".to_string()),
            encoding: None,
            size_bytes: inline_text.len() as u64,
            truncated: false,
            body_layer_source: None,
        }
    }

    #[test]
    fn parses_supported_json_paths() {
        assert_eq!(parse_json_path("$").unwrap(), Vec::new());
        assert_eq!(
            parse_json_path("$.ab.ab_test").unwrap(),
            vec![
                JsonPathSegment::Key("ab".to_string()),
                JsonPathSegment::Key("ab_test".to_string())
            ]
        );
        assert_eq!(
            parse_json_path("$['ab']['ab_test']").unwrap(),
            vec![
                JsonPathSegment::Key("ab".to_string()),
                JsonPathSegment::Key("ab_test".to_string())
            ]
        );
        assert_eq!(
            parse_json_path("$[0].name").unwrap(),
            vec![
                JsonPathSegment::Index(0),
                JsonPathSegment::Key("name".to_string())
            ]
        );
        assert_eq!(
            parse_json_path("$[*].name").unwrap(),
            vec![
                JsonPathSegment::Wildcard,
                JsonPathSegment::Key("name".to_string())
            ]
        );
    }

    #[test]
    fn rejects_unsupported_json_paths() {
        for path in ["ab.ab_test", "$.", "$[-1]", "$[name]", "$['ab'", "$..ab"] {
            assert!(parse_json_path(path).is_err(), "{path}");
        }
    }

    #[test]
    fn extracts_nested_values_and_wildcards() {
        let value =
            json!({ "ab": { "ab_test": "B" }, "items": [{ "name": "a" }, { "name": "b" }] });
        let segments = parse_json_path("$.ab.ab_test").unwrap();
        let result = extract_json_path(&value, "$.ab.ab_test", &segments);
        assert_eq!(result["value"], "B");
        assert_eq!(result["found"], true);

        let segments = parse_json_path("$.items[*].name").unwrap();
        let result = extract_json_path(&value, "$.items[*].name", &segments);
        assert_eq!(result["value"], json!(["a", "b"]));
    }

    #[test]
    fn parses_urlencoded_form_pairs() {
        let parts = parse_urlencoded_form(b"a=1&b=two+words&c=%E4%B8%AD&flag");
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0].name, "a");
        assert_eq!(parts[0].value.as_deref(), Some("1"));
        assert_eq!(parts[1].name, "b");
        assert_eq!(parts[1].value.as_deref(), Some("two words"));
        assert_eq!(parts[2].value.as_deref(), Some("中"));
        assert_eq!(parts[3].name, "flag");
        assert_eq!(parts[3].value.as_deref(), Some(""));
    }

    #[test]
    fn multipart_boundary_accepts_quoted_and_plain_values() {
        assert_eq!(
            multipart_boundary("multipart/form-data; boundary=AABoundary"),
            Some("AABoundary".to_string())
        );
        assert_eq!(
            multipart_boundary("multipart/form-data; charset=utf-8; boundary=\"a b\""),
            Some("a b".to_string())
        );
        assert_eq!(multipart_boundary("multipart/form-data"), None);
        assert_eq!(multipart_boundary("multipart/form-data; boundary="), None);
    }

    #[test]
    fn parses_multipart_text_and_file_parts() {
        let body = concat!(
            "--B\r\n",
            "Content-Disposition: form-data; name=\"title\"\r\n\r\n",
            "hello\r\n",
            "--B\r\n",
            "Content-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\n",
            "Content-Type: image/png\r\n\r\n",
            "data\r\n",
            "--B--\r\n"
        );
        let parts = parse_multipart_form(body.as_bytes(), "B").unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].name, "title");
        assert_eq!(parts[0].value.as_deref(), Some("hello"));
        assert!(parts[0].filename.is_none());
        assert_eq!(parts[1].name, "file");
        assert_eq!(parts[1].filename.as_deref(), Some("a.png"));
        assert_eq!(parts[1].content_type.as_deref(), Some("image/png"));
        assert!(parts[1].value.is_none());
        assert_eq!(parts[1].size_bytes, 4);
    }

    #[test]
    fn multipart_headers_decode_escaped_quotes() {
        let (name, filename, content_type) = parse_multipart_headers(
            b"Content-Disposition: form-data; name=\"a\\\"b\"\r\nContent-Type: text/plain",
        );
        assert_eq!(name.as_deref(), Some("a\"b"));
        assert!(filename.is_none());
        assert_eq!(content_type.as_deref(), Some("text/plain"));
    }

    #[test]
    fn rejects_incomplete_multipart_bodies() {
        let body = b"--B\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nv";
        assert!(parse_multipart_form(body, "B").is_err());
    }

    #[test]
    fn truncates_oversized_form_values() {
        let value = "x".repeat(MAX_FORM_VALUE_BYTES + 1);
        let (value, truncated) = truncate_form_value(&value);
        assert!(truncated);
        assert!(value.ends_with("…[truncated]"));
    }

    #[test]
    fn reads_inline_body_range() {
        let reference = reference("hello world");
        let store = BodyStore::new(std::env::temp_dir());
        let range = read_body_bytes(&store, &reference, 6, 4).unwrap();
        assert_eq!(range.bytes, b"worl");
        assert!(range.has_more);
    }

    #[test]
    fn reads_file_body_range() {
        let directory = tempfile::tempdir().unwrap();
        let store = BodyStore::new(directory.path().to_path_buf());
        std::fs::create_dir_all(directory.path().join("s1")).unwrap();
        let mut file = std::fs::File::create(directory.path().join("s1/response.body")).unwrap();
        file.write_all(b"0123456789").unwrap();
        let reference = StoredBodyReference {
            file_path: Some("s1/response.body".to_string()),
            inline_text: None,
            base64_text: None,
            mime_type: None,
            encoding: None,
            size_bytes: 5,
            truncated: false,
            body_layer_source: None,
        };
        let range = read_body_bytes(&store, &reference, 3, 4).unwrap();
        assert_eq!(range.bytes, b"3456");
        assert_eq!(range.wire_size_bytes, 5);
        assert_eq!(range.decoded_size_bytes, 10);
        assert!(range.has_more);
    }

    #[test]
    fn batch_scan_budget_reports_single_and_batch_limits() {
        let single = charge_batch_scan_budget(0, MAX_JSON_PATH_SCAN_BYTES as u64 + 1).unwrap_err();
        assert_eq!(single.code, "BODY_TOO_LARGE");
        assert_eq!(single.details.unwrap()["reason"], "scanLimit");

        let used = MAX_BATCH_JSON_SCAN_BYTES - 1024;
        let batch = charge_batch_scan_budget(used, 2048).unwrap_err();
        assert_eq!(batch.code, "BODY_TOO_LARGE");
        let details = batch.details.unwrap();
        assert_eq!(details["reason"], "batchScanLimit");
        assert_eq!(details["batchScanLimitBytes"], MAX_BATCH_JSON_SCAN_BYTES);
    }

    #[test]
    fn blank_text_query_is_rejected_instead_of_returning_a_page() {
        assert!(validate_text_query(Some("")).is_err());
        assert!(validate_text_query(Some("   ")).is_err());
        assert!(validate_text_query(None).unwrap().is_none());
        assert_eq!(validate_text_query(Some(" token ")).unwrap(), Some("token"));
    }

    // P3: hashing the ORIGINAL bytes next to a redacted view is a brute-force
    // oracle ("did this body contain token X?"). Only raw mode may disclose it.
    #[test]
    fn body_hash_is_only_disclosed_in_raw_mode() {
        assert_eq!(body_hash_value(false, b"secret"), Value::Null);

        let disclosed = body_hash_value(true, b"secret");
        assert_eq!(disclosed["algorithm"], "sha256");
        assert_eq!(disclosed["scope"], "decodedBody");
        assert_eq!(disclosed["value"], sha256_hex(b"secret"));
    }
}
