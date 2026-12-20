//! MCP Protobuf / gRPC decoding integration.
//!
//! Every consumer in the MCP server (the dedicated Protobuf tools and the
//! `decode: "protobuf"` extensions of the existing body, field, search and
//! compare tools) goes through this module. It owns the read of the session
//! record and body reference, the completion and binding checks, the bounded
//! body read, `InputMetadata` construction and the call into the shared
//! `aiproxy-protobuf` decoder. Type selection, projection and coverage
//! semantics stay in the shared crate; this module only maps them onto the MCP
//! permission, error and response-budget contracts.

use std::io::Cursor;

use aiproxy_agent_control::{AgentCapability, AgentGrantScope};
use aiproxy_db::body_store::BodyStore;
use aiproxy_db::protobuf::{
    get_descriptor_set, get_session_binding, list_all_session_bindings, list_descriptor_sets,
    DescriptorSetRow, SessionBindingRow,
};
use aiproxy_db::session_completion::is_session_completed;
use aiproxy_db::sessions::{load_session_detail, load_session_summary, SessionSummaryRow};
use aiproxy_db::DbError;
use aiproxy_protobuf::{
    decode_protobuf, detect_framing, BodyAvailability, DecodeLimits, DecodeRequest, Direction,
    FramingKind, Header, InputMetadata, ParsedDescriptorSet, ProjectionMode, ProjectionRedactor,
    ProtobufDecodeResult, ProtobufError, ProtobufFrame, RedactionRecord as ProtobufRedactionRecord,
    ResolvedMethod, TypeBinding, TypeResolution, TypeSelection,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::AgentAccessConfig;
use crate::context::AppContext;
use crate::control_client::ControlCaller;
use crate::protocol::{ToolError, ToolMeta};
use crate::redaction::Redactor;

use super::body::{
    confirm_body_read_config, decode_inline_reference, ensure_session_read_permission,
    extract_json_path, field_item_error, parse_json_paths, parse_stored_body_reference,
    run_blocking, serialized_len, sha256_hex, try_push_fields_item, validate_find_keys, BodyPart,
    BodyRedactionMode, GetSessionBodyRequest, GetSessionFieldsRequest, JsonPathSegment,
    SessionBodyPart, StoredBodyReference,
};
use super::field_search_stream::{scan_projected_json, FieldCondition, FieldTarget};
use super::sessions::{lookup_session_id, require_session_id, SessionIdLookup};

/// Upper bound for a body handed to the Protobuf decoder. The decoder applies
/// its own per-frame/decompression/output limits on top of this read bound.
pub(crate) const MAX_PROTOBUF_BODY_BYTES: usize = 16 * 1024 * 1024;
/// Shared batch decode budget for field search / extraction (plan §3.5).
pub(crate) const PROTOBUF_BATCH_DECODE_BUDGET_BYTES: u64 = 32 * 1024 * 1024;
/// Room kept in the MCP response budget for metadata, redaction records and
/// coverage/termination fields around the decoded frame structure.
const PROTOBUF_RESPONSE_RESERVE_BYTES: usize = 1024;
const MAX_CANDIDATE_SELECTIONS: usize = 10;
const MAX_LISTED_DESCRIPTORS: usize = 100;
const MAX_LISTED_BINDINGS: usize = 200;
const MAX_LISTED_FILE_NAMES: usize = 100;
const MAX_LISTED_PACKAGE_NAMES: usize = 100;
const MAX_LISTED_METHODS: usize = 50;
const MAX_LISTED_SUMMARY_ENTRIES: usize = 1000;
const MAX_BODY_SIDE_PATHS: usize = 20;

/// Optional `decode` parameter shared by the existing read tools. Omitting it
/// keeps the historical JSON/text behaviour unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum DecodeKind {
    /// Decode the completed session with its confirmed session-level Protobuf
    /// type binding. Raw bodies are not changed.
    Protobuf,
}

impl DecodeKind {
    pub(crate) fn is_protobuf(self) -> bool {
        matches!(self, Self::Protobuf)
    }
}

pub(crate) fn is_protobuf_requested(decode: Option<DecodeKind>) -> bool {
    decode.is_some_and(DecodeKind::is_protobuf)
}

/// Headless MCP deliberately does not expose field decoding: there is no
/// descriptor supply path for standalone capture directories. The router and
/// each old tool call this before any permission check, grant or body read.
pub(crate) fn headless_protobuf_blocked(state: &AppContext, decode: Option<DecodeKind>) -> bool {
    state.is_headless() && is_protobuf_requested(decode)
}

pub(crate) fn feature_not_available_error() -> ToolError {
    ToolError::new(
        "FEATURE_NOT_AVAILABLE",
        "Protobuf field decoding is not available in headless MCP because standalone capture directories have no descriptor-set supply path. Run the desktop app for `decode: \"protobuf\"`; the same tool without `decode` keeps working.",
    )
}

pub(crate) fn invalid_combination(message: impl Into<String>) -> ToolError {
    ToolError::new("INVALID_COMBINATION", message)
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ListProtobufDescriptorsRequest {
    /// Maximum descriptor sets to return, 1-100. Defaults to 100.
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<usize>,
    /// Zero-based descriptor offset. Defaults to 0.
    pub offset: Option<usize>,
    /// Maximum confirmed session bindings to return, 1-200. Defaults to 200.
    #[schemars(range(min = 1, max = 200))]
    pub binding_limit: Option<usize>,
    /// Zero-based offset into confirmed session bindings. Defaults to 0.
    pub binding_offset: Option<usize>,
    /// Maximum descriptor file names per descriptor, 1-1000. Defaults to 100.
    #[schemars(range(min = 1, max = 1000))]
    pub file_names_limit: Option<usize>,
    /// Zero-based offset into each descriptor's file names. Defaults to 0.
    pub file_names_offset: Option<usize>,
    /// Maximum descriptor package names per descriptor, 1-1000. Defaults to 100.
    #[schemars(range(min = 1, max = 1000))]
    pub package_names_limit: Option<usize>,
    /// Zero-based offset into each descriptor's package names. Defaults to 0.
    pub package_names_offset: Option<usize>,
    /// Maximum RPC method summaries per descriptor, 1-1000. Defaults to 50.
    #[schemars(range(min = 1, max = 1000))]
    pub methods_limit: Option<usize>,
    /// Zero-based offset into each descriptor's RPC method summaries. Defaults to 0.
    pub methods_offset: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DecodeSessionProtobufRequest {
    /// Exact session id or a unique prefix of at least 8 characters.
    pub session_id: String,
    /// Which body direction to decode: request or response.
    pub part: BodyPart,
    /// Optional descriptor set id. When a confirmed session binding exists this
    /// must match the binding exactly; a mismatch never returns confirmed data.
    pub descriptor_set_id: Option<String>,
    /// Optional message full name. When a confirmed session binding exists this
    /// must match the binding exactly; a mismatch never returns confirmed data.
    pub message_type: Option<String>,
    /// Output representation. Defaults to redactedText; metadata never returns
    /// decoded values or gRPC message/details text; raw requires readRawBodies.
    #[serde(default)]
    pub redaction_mode: BodyRedactionMode,
}

// ---------------------------------------------------------------------------
// Schema capability / error mapping
// ---------------------------------------------------------------------------

pub(crate) fn require_protobuf_schema(state: &AppContext) -> Result<(), ToolError> {
    if let Some(error) = state.startup_error() {
        return Err(error);
    }
    if !state
        .capabilities()
        .is_some_and(|capabilities| capabilities.protobuf_descriptors)
    {
        return Err(ToolError::new(
            "SCHEMA_INCOMPATIBLE",
            "Protobuf descriptor and session-binding tables are unavailable. Open AIProxy once so it can run migrations, then retry.",
        ));
    }
    Ok(())
}

fn session_not_completed(session_id: &str) -> ToolError {
    ToolError::new(
        "SESSION_NOT_COMPLETED",
        "The session has not been committed as completed yet; Protobuf decoding only reads completed sessions.",
    )
    .with_details(json!({ "sessionId": session_id }))
}

fn result_too_large() -> ToolError {
    ToolError::new(
        "RESULT_TOO_LARGE",
        "The tool result exceeds the configured Agent Access response limit. Narrow the query or request fewer fields.",
    )
    .with_details(json!({ "reason": "responseBudget" }))
}

fn body_too_large(size: u64, limit: usize, part: BodyPart) -> ToolError {
    ToolError::new(
        "BODY_TOO_LARGE",
        format!(
            "The captured body is {size} bytes; Protobuf decoding requires the complete body within the {limit}-byte limit."
        ),
    )
    .with_details(json!({
        "reason": "bodyTooLarge",
        "decodedSizeBytes": size,
        "limitBytes": limit,
        "part": part.label(),
    }))
}

fn protobuf_tool_error(error: &ProtobufError, part: BodyPart) -> ToolError {
    let mut details = json!({ "part": part.label() });
    if let Some(offset) = error.offset {
        details["offset"] = json!(offset);
    }
    ToolError::new(error.code.as_str(), error.message.clone()).with_details(details)
}

fn projection_mode_label(mode: ProjectionMode) -> &'static str {
    match mode {
        ProjectionMode::Metadata => "metadata",
        ProjectionMode::RedactedText => "redacted-text",
        ProjectionMode::Raw => "raw",
    }
}

fn body_redaction_to_projection(mode: BodyRedactionMode) -> Result<ProjectionMode, ToolError> {
    match mode {
        BodyRedactionMode::Metadata => Ok(ProjectionMode::Metadata),
        BodyRedactionMode::RedactedText => Ok(ProjectionMode::RedactedText),
        BodyRedactionMode::Raw => Ok(ProjectionMode::Raw),
        BodyRedactionMode::Base64 => Err(invalid_combination(
            "Protobuf decoding does not support redactionMode=base64; use redacted-text, metadata, or raw.",
        )),
    }
}

/// Coverage reasons in the stable order used by MCP responses and `meta`.
pub(crate) fn coverage_reasons_list(
    reasons: &aiproxy_protobuf::BodyCoverageReasons,
) -> Vec<&'static str> {
    let mut output = Vec::new();
    if reasons.capture_truncated {
        output.push("captureTruncated");
    }
    if reasons.decode_limit {
        output.push("decodeLimit");
    }
    if reasons.output_truncated {
        output.push("outputTruncated");
    }
    if reasons.http_layer_unresolved {
        output.push("httpLayerUnresolved");
    }
    if reasons.decode_error_frames {
        output.push("decodeErrorFrames");
    }
    if reasons.unknown_fields {
        output.push("unknownFields");
    }
    if reasons.body_unavailable {
        output.push("bodyUnavailable");
    }
    output
}

fn primary_coverage_reason(result: &ProtobufDecodeResult) -> Option<&'static str> {
    coverage_reasons_list(&result.body_coverage.reasons)
        .into_iter()
        .next()
}

fn result_json(result: &ProtobufDecodeResult) -> Value {
    serde_json::to_value(result).unwrap_or(Value::Null)
}

// ---------------------------------------------------------------------------
// Redactor adapter
// ---------------------------------------------------------------------------

struct McpProjectionRedactor<'a>(&'a Redactor);

impl ProjectionRedactor for McpProjectionRedactor<'_> {
    fn redact_scalar(
        &self,
        path: &str,
        field_name: &str,
        value: &str,
    ) -> (String, Vec<ProtobufRedactionRecord>) {
        let mut records = Vec::new();
        let redacted = self
            .0
            .redact_named_scalar(field_name, value, path, &mut records);
        let records = records
            .into_iter()
            .map(|record| ProtobufRedactionRecord {
                path: record.path,
                rule: record.rule,
                action: record.action,
            })
            .collect();
        (redacted, records)
    }
}

// ---------------------------------------------------------------------------
// Descriptor summaries and bindings
// ---------------------------------------------------------------------------

pub(crate) fn binding_version(row: &SessionBindingRow) -> String {
    let material = format!(
        "{}|{}|{}|{}|{}|{}|{}|{}",
        row.session_id,
        row.part,
        row.descriptor_set_id,
        row.descriptor_sha256,
        row.message_type,
        row.service_name.as_deref().unwrap_or(""),
        row.method_name.as_deref().unwrap_or(""),
        row.confirmed_at,
    );
    sha256_hex(material.as_bytes())
}

fn binding_summary(row: &SessionBindingRow) -> Value {
    json!({
        "sessionId": row.session_id,
        "part": row.part,
        "descriptorSetId": row.descriptor_set_id,
        "descriptorSha256": row.descriptor_sha256,
        "messageType": row.message_type,
        "serviceName": row.service_name,
        "methodName": row.method_name,
        "confirmedAt": row.confirmed_at,
        "bindingVersion": binding_version(row),
    })
}

#[derive(Debug, Clone, Copy)]
struct DescriptorSummarySlices {
    file_names_offset: usize,
    file_names_limit: usize,
    package_names_offset: usize,
    package_names_limit: usize,
    methods_offset: usize,
    methods_limit: usize,
}

#[derive(Debug, Clone)]
struct DescriptorLists {
    file_names: Vec<Value>,
    package_names: Vec<Value>,
    methods: Vec<Value>,
}

impl DescriptorLists {
    fn new(
        summary: &aiproxy_protobuf::DescriptorSummary,
        slices: &DescriptorSummarySlices,
    ) -> Self {
        Self {
            file_names: summary
                .file_names
                .iter()
                .skip(slices.file_names_offset)
                .take(slices.file_names_limit)
                .map(|name| Value::String(name.clone()))
                .collect(),
            package_names: summary
                .package_names
                .iter()
                .skip(slices.package_names_offset)
                .take(slices.package_names_limit)
                .map(|name| Value::String(name.clone()))
                .collect(),
            methods: summary
                .methods
                .iter()
                .skip(slices.methods_offset)
                .take(slices.methods_limit)
                .map(|method| serde_json::to_value(method).unwrap_or(Value::Null))
                .collect(),
        }
    }

    /// Drop the largest trailing entry among names and method summaries until
    /// the caller's final serialized response fits its byte budget.
    fn pop_largest_tail(&mut self) -> bool {
        let file_names = self.file_names.last().map(serialized_len).unwrap_or(0);
        let package_names = self.package_names.last().map(serialized_len).unwrap_or(0);
        let methods = self.methods.last().map(serialized_len).unwrap_or(0);
        let largest = file_names.max(package_names).max(methods);
        if largest == 0 {
            return false;
        }
        if file_names == largest {
            self.file_names.pop();
        } else if package_names == largest {
            self.package_names.pop();
        } else {
            self.methods.pop();
        }
        true
    }
}

fn descriptor_page_state(
    offset: usize,
    returned: usize,
    omitted: usize,
    total: usize,
) -> (Option<usize>, bool) {
    let next = offset
        .saturating_add(returned)
        .saturating_add(omitted)
        .min(total);
    let truncated = next < total || omitted > 0;
    ((next < total).then_some(next), truncated)
}

fn descriptor_item(
    row: &DescriptorSetRow,
    summary: &aiproxy_protobuf::DescriptorSummary,
    lists: &DescriptorLists,
    slices: &DescriptorSummarySlices,
) -> Value {
    // If budget trimming had to remove the entire first page of one list, skip
    // one source entry so the next call advances instead of returning the same
    // oversized prefix forever. The returned omission count makes that explicit.
    let file_names_omitted = usize::from(
        lists.file_names.is_empty() && slices.file_names_offset < summary.file_names.len(),
    );
    let package_names_omitted = usize::from(
        lists.package_names.is_empty() && slices.package_names_offset < summary.package_names.len(),
    );
    let methods_omitted =
        usize::from(lists.methods.is_empty() && slices.methods_offset < summary.methods.len());
    let (next_file_names, file_names_truncated) = descriptor_page_state(
        slices.file_names_offset,
        lists.file_names.len(),
        file_names_omitted,
        summary.file_names.len(),
    );
    let (next_package_names, package_names_truncated) = descriptor_page_state(
        slices.package_names_offset,
        lists.package_names.len(),
        package_names_omitted,
        summary.package_names.len(),
    );
    let (next_methods, methods_truncated) = descriptor_page_state(
        slices.methods_offset,
        lists.methods.len(),
        methods_omitted,
        summary.methods.len(),
    );
    json!({
        "id": row.id,
        "name": row.name,
        "fileName": row.file_name,
        "sha256": row.sha256,
        "sizeBytes": row.size_bytes,
        "createdAt": row.created_at,
        "fileCount": summary.file_count,
        "messageCount": summary.message_count,
        "serviceCount": summary.service_count,
        "fileNames": lists.file_names,
        "fileNamesOffset": slices.file_names_offset,
        "fileNamesLimit": slices.file_names_limit,
        "fileNamesTotal": summary.file_names.len(),
        "fileNamesTruncated": file_names_truncated,
        "fileNamesOmitted": file_names_omitted,
        "nextFileNamesOffset": next_file_names,
        "packageNames": lists.package_names,
        "packageNamesOffset": slices.package_names_offset,
        "packageNamesLimit": slices.package_names_limit,
        "packageNamesTotal": summary.package_names.len(),
        "packageNamesTruncated": package_names_truncated,
        "packageNamesOmitted": package_names_omitted,
        "nextPackageNamesOffset": next_package_names,
        "methods": lists.methods,
        "methodsOffset": slices.methods_offset,
        "methodsLimit": slices.methods_limit,
        "methodsTotal": summary.methods.len(),
        "methodsTruncated": methods_truncated,
        "methodsOmitted": methods_omitted,
        "nextMethodsOffset": next_methods,
    })
}

fn descriptor_lists_budget_trimmed(descriptor: &Value) -> bool {
    let prefixes = [
        (
            "fileNames",
            "fileNamesOffset",
            "fileNamesLimit",
            "fileNamesTotal",
        ),
        (
            "packageNames",
            "packageNamesOffset",
            "packageNamesLimit",
            "packageNamesTotal",
        ),
        ("methods", "methodsOffset", "methodsLimit", "methodsTotal"),
    ];
    prefixes
        .iter()
        .any(|(array_key, offset_key, limit_key, total_key)| {
            let total = descriptor[*total_key].as_u64().unwrap_or(0) as usize;
            let offset = descriptor[*offset_key].as_u64().unwrap_or(0) as usize;
            let limit = descriptor[*limit_key].as_u64().unwrap_or(0) as usize;
            let expected = limit.min(total.saturating_sub(offset));
            let returned = descriptor[*array_key].as_array().map_or(0, Vec::len);
            returned < expected
        })
}

fn descriptor_lists_page_limited(descriptor: &Value) -> bool {
    let prefixes = [
        (
            "fileNames",
            "fileNamesOffset",
            "fileNamesLimit",
            "fileNamesTotal",
        ),
        (
            "packageNames",
            "packageNamesOffset",
            "packageNamesLimit",
            "packageNamesTotal",
        ),
        ("methods", "methodsOffset", "methodsLimit", "methodsTotal"),
    ];
    prefixes
        .iter()
        .any(|(_, offset_key, limit_key, total_key)| {
            let total = descriptor[*total_key].as_u64().unwrap_or(0) as usize;
            let offset = descriptor[*offset_key].as_u64().unwrap_or(0) as usize;
            let limit = descriptor[*limit_key].as_u64().unwrap_or(0) as usize;
            offset.saturating_add(limit) < total
        })
}

#[allow(clippy::too_many_arguments)]
fn descriptor_list_payload(
    descriptors: &[Value],
    bindings: &[Value],
    total_descriptors: usize,
    total_bindings: usize,
    descriptor_offset: usize,
    descriptor_limit: usize,
    binding_offset: usize,
    binding_limit: usize,
) -> (Value, bool, bool) {
    let next_descriptor_offset = descriptor_offset.saturating_add(descriptors.len());
    let next_binding_offset = binding_offset.saturating_add(bindings.len());
    let descriptor_target =
        descriptor_limit.min(total_descriptors.saturating_sub(descriptor_offset));
    let binding_target = binding_limit.min(total_bindings.saturating_sub(binding_offset));
    let budget_limited = descriptors.len() < descriptor_target
        || bindings.len() < binding_target
        || descriptors.iter().any(descriptor_lists_budget_trimmed);
    let page_limited = descriptor_limit < total_descriptors.saturating_sub(descriptor_offset)
        || binding_limit < total_bindings.saturating_sub(binding_offset)
        || descriptors.iter().any(descriptor_lists_page_limited);
    let mut truncated_reasons = Vec::new();
    if budget_limited {
        truncated_reasons.push("responseBudget");
    }
    if page_limited {
        truncated_reasons.push("resultLimit");
    }
    let data = json!({
        "descriptors": descriptors,
        "bindings": bindings,
        "descriptorOffset": descriptor_offset,
        "descriptorLimit": descriptor_limit,
        "totalDescriptors": total_descriptors,
        "nextDescriptorOffset": next_descriptor_offset,
        "bindingOffset": binding_offset,
        "bindingLimit": binding_limit,
        "totalBindings": total_bindings,
        "nextBindingOffset": next_binding_offset,
        "hasMoreDescriptors": next_descriptor_offset < total_descriptors,
        "hasMoreBindings": next_binding_offset < total_bindings,
        "truncatedReasons": truncated_reasons,
    });
    (data, budget_limited, page_limited)
}

fn parse_listed_descriptor(row: &DescriptorSetRow) -> Result<ParsedDescriptorSet, ToolError> {
    let parsed = ParsedDescriptorSet::parse(&row.descriptor_bytes).map_err(|error| {
        ToolError::new(error.code.as_str(), error.message.clone()).with_details(json!({
            "descriptorSetId": row.id,
            "stage": "list",
        }))
    })?;
    if parsed.sha256() != row.sha256 {
        return Err(ToolError::new(
            "PROTOBUF_DESCRIPTOR_INVALID",
            "The stored descriptor set does not match its recorded sha256.",
        )
        .with_details(json!({ "descriptorSetId": row.id, "stage": "list" })));
    }
    Ok(parsed)
}

pub async fn list_protobuf_descriptors(
    state: &AppContext,
    request: ListProtobufDescriptorsRequest,
) -> Result<(Value, ToolMeta), ToolError> {
    let config = state.config()?;
    ensure_session_read_permission(&config)?;
    require_protobuf_schema(state)?;
    let limit = request
        .limit
        .unwrap_or(MAX_LISTED_DESCRIPTORS)
        .clamp(1, MAX_LISTED_DESCRIPTORS);
    let offset = request.offset.unwrap_or(0);
    let binding_limit = request
        .binding_limit
        .unwrap_or(MAX_LISTED_BINDINGS)
        .clamp(1, MAX_LISTED_BINDINGS);
    let binding_offset = request.binding_offset.unwrap_or(0);
    let slices = DescriptorSummarySlices {
        file_names_offset: request.file_names_offset.unwrap_or(0),
        file_names_limit: request
            .file_names_limit
            .unwrap_or(MAX_LISTED_FILE_NAMES)
            .clamp(1, MAX_LISTED_SUMMARY_ENTRIES),
        package_names_offset: request.package_names_offset.unwrap_or(0),
        package_names_limit: request
            .package_names_limit
            .unwrap_or(MAX_LISTED_PACKAGE_NAMES)
            .clamp(1, MAX_LISTED_SUMMARY_ENTRIES),
        methods_offset: request.methods_offset.unwrap_or(0),
        methods_limit: request
            .methods_limit
            .unwrap_or(MAX_LISTED_METHODS)
            .clamp(1, MAX_LISTED_SUMMARY_ENTRIES),
    };
    let (descriptor_rows, binding_rows) = state
        .with_db(|connection| {
            Ok((
                list_descriptor_sets(connection)?,
                list_all_session_bindings(connection)?,
            ))
        })
        .await?;

    let total_descriptors = descriptor_rows.len();
    let total_bindings = binding_rows.len();
    let max_response_bytes = config.limits.max_response_bytes;
    let (empty_payload, _, _) = descriptor_list_payload(
        &[],
        &[],
        total_descriptors,
        total_bindings,
        offset,
        limit,
        binding_offset,
        binding_limit,
    );
    if serialized_len(&empty_payload) > max_response_bytes {
        return Err(result_too_large().with_details(json!({
            "reason": "responseBudget",
            "maxResponseBytes": max_response_bytes,
            "stage": "descriptorList",
        })));
    }

    let mut descriptors = Vec::new();
    let mut descriptor_was_blocked = false;
    for row in descriptor_rows.iter().skip(offset).take(limit) {
        let parsed = parse_listed_descriptor(row)?;
        let summary = parsed.summary();
        let mut lists = DescriptorLists::new(summary, &slices);
        let mut item = descriptor_item(row, summary, &lists, &slices);
        let mut candidate = descriptors.clone();
        candidate.push(item.clone());
        let (mut payload, _, _) = descriptor_list_payload(
            &candidate,
            &[],
            total_descriptors,
            total_bindings,
            offset,
            limit,
            binding_offset,
            binding_limit,
        );
        while serialized_len(&payload) > max_response_bytes && lists.pop_largest_tail() {
            item = descriptor_item(row, summary, &lists, &slices);
            candidate.pop();
            candidate.push(item.clone());
            let (next_payload, _, _) = descriptor_list_payload(
                &candidate,
                &[],
                total_descriptors,
                total_bindings,
                offset,
                limit,
                binding_offset,
                binding_limit,
            );
            payload = next_payload;
        }
        if serialized_len(&payload) > max_response_bytes {
            descriptor_was_blocked = descriptors.is_empty();
            break;
        }
        descriptors.push(item);
    }
    if descriptor_was_blocked {
        return Err(result_too_large().with_details(json!({
            "reason": "responseBudget",
            "maxResponseBytes": max_response_bytes,
            "stage": "descriptorList",
            "descriptorOffset": offset,
        })));
    }

    let mut bindings = Vec::new();
    for row in binding_rows.iter().skip(binding_offset).take(binding_limit) {
        let mut candidate = bindings.clone();
        candidate.push(binding_summary(row));
        let (payload, _, _) = descriptor_list_payload(
            &descriptors,
            &candidate,
            total_descriptors,
            total_bindings,
            offset,
            limit,
            binding_offset,
            binding_limit,
        );
        if serialized_len(&payload) <= max_response_bytes {
            bindings = candidate;
        } else {
            break;
        }
    }
    if bindings.is_empty() && descriptors.is_empty() && binding_offset < total_bindings {
        return Err(result_too_large().with_details(json!({
            "reason": "responseBudget",
            "maxResponseBytes": max_response_bytes,
            "stage": "bindingList",
            "bindingOffset": binding_offset,
        })));
    }

    let data;
    let budget_limited;
    let page_limited;
    loop {
        let (payload, budget, page) = descriptor_list_payload(
            &descriptors,
            &bindings,
            total_descriptors,
            total_bindings,
            offset,
            limit,
            binding_offset,
            binding_limit,
        );
        if serialized_len(&payload) <= max_response_bytes {
            data = payload;
            budget_limited = budget;
            page_limited = page;
            break;
        }
        if bindings.pop().is_none() && descriptors.pop().is_none() {
            return Err(result_too_large().with_details(json!({
                "reason": "responseBudget",
                "maxResponseBytes": max_response_bytes,
                "stage": "descriptorList",
            })));
        }
    }
    if descriptors.is_empty() && offset < total_descriptors {
        return Err(result_too_large().with_details(json!({
            "reason": "responseBudget",
            "maxResponseBytes": max_response_bytes,
            "stage": "descriptorList",
            "descriptorOffset": offset,
        })));
    }
    let truncated = budget_limited || page_limited;
    let mut meta = ToolMeta::new(truncated, true, None);
    if truncated {
        meta = meta.with_truncated_reason(if budget_limited {
            "responseBudget"
        } else {
            "resultLimit"
        });
    }
    Ok((data, meta))
}

// ---------------------------------------------------------------------------
// Session record and decoding core
// ---------------------------------------------------------------------------

/// The subset of a persisted session needed by the shared decoder. It is
/// cloned out of the read-only connection so the CPU-bound decode can run on a
/// blocking worker (or inside an existing read transaction for batch search).
pub(crate) struct ProtobufSessionRecord {
    pub summary: SessionSummaryRow,
    request_headers: String,
    response_headers: String,
    trailers: Option<String>,
    request_body_ref: Option<String>,
    response_body_ref: Option<String>,
    request_body_state: Option<String>,
    response_body_state: Option<String>,
    pub completed: bool,
    pub binding: Option<SessionBindingRow>,
    pub descriptor_rows: Vec<DescriptorSetRow>,
}

#[derive(Debug, Clone)]
pub(crate) struct ProtobufDecodeOptions {
    pub projection_mode: ProjectionMode,
    pub requested_descriptor_set_id: Option<String>,
    pub requested_message_type: Option<String>,
    pub output_budget_bytes: usize,
    /// `true` returns an `unconfirmedType` side without decoded values; `false`
    /// (the default for the extended existing tools) returns
    /// `PROTOBUF_TYPE_UNCONFIRMED` with candidate metadata.
    pub allow_unconfirmed: bool,
}

pub(crate) struct DecodedProtobufSide {
    /// `None` when `resolution == unconfirmedType`; never populated without a
    /// confirmed binding whose descriptor sha256 matches the stored bytes.
    pub result: Option<ProtobufDecodeResult>,
    pub resolution: TypeResolution,
    pub selection: Option<TypeSelection>,
    pub candidates: Vec<TypeSelection>,
    pub binding_version: Option<String>,
    pub content_type: Option<String>,
    pub content_encoding: Option<String>,
    pub decoded_body_bytes: u64,
}

impl DecodedProtobufSide {
    pub(crate) fn canonical(&self) -> Value {
        let frames: &[ProtobufFrame] = self
            .result
            .as_ref()
            .map(|result| result.frames.as_slice())
            .unwrap_or(&[]);
        json!({ "frames": frames })
    }

    pub(crate) fn is_partial(&self) -> bool {
        self.result.as_ref().is_some_and(|result| result.partial)
    }
}

fn normalize_option(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn part_label(part: BodyPart) -> &'static str {
    part.label()
}

fn body_state(record: &ProtobufSessionRecord, part: BodyPart) -> Option<String> {
    match part {
        BodyPart::Request => record.request_body_state.clone(),
        BodyPart::Response => record.response_body_state.clone(),
    }
}

fn stored_reference(record: &ProtobufSessionRecord, part: BodyPart) -> Option<StoredBodyReference> {
    let raw = match part {
        BodyPart::Request => record.request_body_ref.as_deref(),
        BodyPart::Response => record.response_body_ref.as_deref(),
    }?;
    parse_stored_body_reference(raw)
}

/// Load the session summary/detail, completion state, binding and the minimal
/// descriptor rows needed for confirmation or candidate resolution. Runs on the
/// caller's read-only connection.
pub(crate) fn load_record_sync(
    connection: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
    part: BodyPart,
    requested_descriptor_set_id: Option<&str>,
    _requested_message_type: Option<&str>,
) -> Result<ProtobufSessionRecord, DbError> {
    let summary = load_session_summary(connection, session_id)?
        .ok_or_else(|| DbError::not_found("session", session_id))?;
    let detail = load_session_detail(connection, session_id)?;
    let completed = is_session_completed(connection, session_id)?;
    let binding = get_session_binding(connection, session_id, part_label(part))?;

    let requested_id = requested_descriptor_set_id
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let mut descriptor_rows: Vec<DescriptorSetRow> = Vec::new();
    if let Some(binding) = &binding
        && let Some(row) = get_descriptor_set(connection, &binding.descriptor_set_id)?
    {
        descriptor_rows.push(row);
    }
    if let Some(requested_id) = requested_id
        && !descriptor_rows.iter().any(|row| row.id == requested_id)
        && let Some(row) = get_descriptor_set(connection, requested_id)?
    {
        descriptor_rows.push(row);
    } else if binding.is_none() {
        descriptor_rows = list_descriptor_sets(connection)?;
    }

    let (
        request_headers,
        response_headers,
        trailers,
        request_body_ref,
        response_body_ref,
        request_body_state,
        response_body_state,
    ) = match detail {
        Some(detail) => (
            detail.request_headers,
            detail.response_headers,
            detail.trailers,
            detail.request_body_ref,
            detail.response_body_ref,
            detail.request_body_state,
            detail.response_body_state,
        ),
        None => (String::new(), String::new(), None, None, None, None, None),
    };

    Ok(ProtobufSessionRecord {
        summary,
        request_headers,
        response_headers,
        trailers,
        request_body_ref,
        response_body_ref,
        request_body_state,
        response_body_state,
        completed,
        binding,
        descriptor_rows,
    })
}

#[derive(Deserialize)]
struct HeaderJson {
    name: String,
    #[serde(default)]
    value: Value,
}

fn parse_headers_json(raw: &str) -> Vec<Header> {
    serde_json::from_str::<Vec<HeaderJson>>(raw)
        .unwrap_or_default()
        .into_iter()
        .map(|header| Header {
            name: header.name,
            value: match header.value {
                Value::String(value) => value,
                Value::Null => String::new(),
                other => other.to_string(),
            },
        })
        .collect()
}

fn header_value(headers: &[Header], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
        .map(|header| header.value.clone())
}

fn looks_like_rpc_path(path: &str) -> bool {
    if !path.starts_with('/') {
        return false;
    }
    let trimmed = path.trim_start_matches('/');
    matches!(
        trimmed.split_once('/'),
        Some((service, method)) if !service.is_empty() && !method.is_empty() && !method.contains('/')
    )
}

enum ReadReferenceError {
    TooLarge { size: u64 },
    Unavailable,
}

fn read_reference_bounded(
    store: &BodyStore,
    reference: &StoredBodyReference,
    limit: usize,
) -> Result<Vec<u8>, ReadReferenceError> {
    if let Some(file_path) = &reference.file_path {
        let metadata = store
            .read_body_range(file_path, 0, 0)
            .map_err(|_| ReadReferenceError::Unavailable)?;
        if metadata.original_size_bytes > limit as u64 {
            return Err(ReadReferenceError::TooLarge {
                size: metadata.original_size_bytes,
            });
        }
        let range = store
            .read_body_range(file_path, 0, limit)
            .map_err(|_| ReadReferenceError::Unavailable)?;
        if range.truncated || range.bytes.len() > limit {
            return Err(ReadReferenceError::TooLarge {
                size: range.original_size_bytes.max(range.bytes.len() as u64),
            });
        }
        return Ok(range.bytes);
    }

    // Inline references are already resident in the SQLite row. Check the
    // declared size before materializing the decoded bytes.
    let declared = if let Some(text) = &reference.base64_text {
        (text.len() / 4 * 3) as u64
    } else {
        reference.inline_text.as_ref().map_or(0, String::len) as u64
    };
    if declared > limit as u64 {
        return Err(ReadReferenceError::TooLarge { size: declared });
    }
    let bytes = decode_inline_reference(reference).map_err(|_| ReadReferenceError::Unavailable)?;
    if bytes.len() > limit {
        return Err(ReadReferenceError::TooLarge {
            size: bytes.len() as u64,
        });
    }
    Ok(bytes)
}

fn candidate_selections(
    parsed_rows: &[(DescriptorSetRow, ParsedDescriptorSet)],
    part: BodyPart,
    requested_id: Option<&str>,
    requested_type: Option<&str>,
    rpc_path: Option<&str>,
) -> Vec<TypeSelection> {
    let mut output = Vec::new();
    for (row, parsed) in parsed_rows {
        if requested_id.is_some_and(|id| id != row.id) {
            continue;
        }
        let method: Option<ResolvedMethod> = rpc_path.and_then(|path| parsed.method_for_path(path));
        let method_type = method.as_ref().map(|method| match part {
            BodyPart::Request => method.input_type.clone(),
            BodyPart::Response => method.output_type.clone(),
        });
        let chosen_type = match requested_type {
            Some(requested) => {
                if parsed.message(requested).is_err() {
                    continue;
                }
                Some(requested.to_string())
            }
            None => method_type,
        };
        let Some(message_type) = chosen_type else {
            continue;
        };
        output.push(TypeSelection {
            descriptor_set_id: Some(row.id.clone()),
            sha256: Some(parsed.sha256().to_string()),
            message_type: Some(message_type),
            service: method.as_ref().map(|method| method.service.clone()),
            method: method.as_ref().map(|method| method.method.clone()),
            source: None,
        });
    }
    output.sort_by(|left, right| {
        left.descriptor_set_id
            .cmp(&right.descriptor_set_id)
            .then(left.message_type.cmp(&right.message_type))
    });
    output.dedup_by(|left, right| left == right);
    output.truncate(MAX_CANDIDATE_SELECTIONS);
    output
}

/// Decode one session side with the shared decoder. The binding is the only
/// source of confirmed type evidence; caller-supplied descriptor/message
/// parameters can narrow a candidate but never upgrade an unconfirmed input.
pub(crate) fn decode_record(
    record: ProtobufSessionRecord,
    part: BodyPart,
    options: ProtobufDecodeOptions,
    store: &BodyStore,
    redactor: &Redactor,
) -> Result<DecodedProtobufSide, ToolError> {
    let reference = stored_reference(&record, part);
    let request_headers = parse_headers_json(&record.request_headers);
    let response_headers = parse_headers_json(&record.response_headers);
    let trailers = record
        .trailers
        .as_deref()
        .map(parse_headers_json)
        .unwrap_or_default();
    let headers = match part {
        BodyPart::Request => request_headers,
        BodyPart::Response => response_headers,
    };
    let content_type = reference
        .as_ref()
        .and_then(|reference| reference.mime_type.clone())
        .or_else(|| header_value(&headers, "content-type"))
        .or_else(|| match part {
            BodyPart::Response => record.summary.response_mime_type.clone(),
            BodyPart::Request => None,
        });
    let content_encoding = reference
        .as_ref()
        .and_then(|reference| reference.encoding.clone());

    let requested_id = normalize_option(options.requested_descriptor_set_id.clone());
    let requested_type = normalize_option(options.requested_message_type.clone());
    let is_grpc_mime = content_type
        .as_deref()
        .and_then(|mime| detect_framing(Some(mime)).ok())
        .is_some_and(|kind| kind != FramingKind::RawProtobuf);
    // Bare Protobuf never auto-guesses a type from the request path: only
    // gRPC/gRPC-Web transports (or legacy rows with no MIME that still look
    // like `/Service/Method`) may produce path-based candidates.
    let rpc_candidate_path =
        if is_grpc_mime || (content_type.is_none() && looks_like_rpc_path(&record.summary.path)) {
            Some(record.summary.path.as_str())
        } else {
            None
        };

    let mut parsed_rows: Vec<(DescriptorSetRow, ParsedDescriptorSet)> = Vec::new();
    for row in &record.descriptor_rows {
        let strict = record
            .binding
            .as_ref()
            .is_some_and(|binding| binding.descriptor_set_id == row.id)
            || requested_id.as_deref() == Some(row.id.as_str());
        match ParsedDescriptorSet::parse(&row.descriptor_bytes) {
            Ok(parsed) => parsed_rows.push((row.clone(), parsed)),
            Err(error) if strict => return Err(protobuf_tool_error(&error, part)),
            Err(_) => {}
        }
    }

    let binding_match: Option<(&SessionBindingRow, &ParsedDescriptorSet)> =
        record.binding.as_ref().and_then(|binding| {
            let id_matches = requested_id
                .as_deref()
                .is_none_or(|id| id == binding.descriptor_set_id);
            let type_matches = requested_type
                .as_deref()
                .is_none_or(|name| name == binding.message_type);
            if !id_matches || !type_matches {
                return None;
            }
            parsed_rows
                .iter()
                .find(|(row, parsed)| {
                    row.id == binding.descriptor_set_id
                        && row.sha256 == binding.descriptor_sha256
                        && parsed.sha256() == binding.descriptor_sha256
                })
                .map(|(_, parsed)| (binding, parsed))
        });

    let Some((binding, descriptor)) = binding_match else {
        let candidates = candidate_selections(
            &parsed_rows,
            part,
            requested_id.as_deref(),
            requested_type.as_deref(),
            rpc_candidate_path,
        );
        let selection = candidates.first().cloned();
        if !options.allow_unconfirmed {
            return Err(ToolError::new(
                "PROTOBUF_TYPE_UNCONFIRMED",
                "The Protobuf message type for this session part has not been confirmed. Confirm a session-level type binding in the AIProxy desktop app before decoding; a request parameter that disagrees with the binding is never treated as confirmed.",
            )
            .with_details(json!({
                "part": part.label(),
                "candidates": candidates,
                "requestedDescriptorSetId": requested_id.clone(),
                "requestedMessageType": requested_type.clone(),
            })));
        }
        return Ok(DecodedProtobufSide {
            result: None,
            resolution: TypeResolution::UnconfirmedType,
            selection,
            candidates,
            binding_version: record.binding.as_ref().map(binding_version),
            content_type,
            content_encoding,
            decoded_body_bytes: 0,
        });
    };

    let binding_version_value = binding_version(binding);
    let type_binding = TypeBinding {
        descriptor_set_id: binding.descriptor_set_id.clone(),
        descriptor_sha256: binding.descriptor_sha256.clone(),
        message_type: binding.message_type.clone(),
        service: binding.service_name.clone(),
        method: binding.method_name.clone(),
    };

    let state = body_state(&record, part);
    let mut capture_truncated = false;
    let mut original_body_size_bytes = 0usize;
    let mut decoded_body_bytes = 0u64;
    let (body_availability, availability_reason, body_bytes): (
        BodyAvailability,
        Option<String>,
        Option<Vec<u8>>,
    ) = match &reference {
        Some(reference) => {
            capture_truncated = reference.truncated;
            original_body_size_bytes = usize::try_from(reference.size_bytes).unwrap_or(usize::MAX);
            match read_reference_bounded(store, reference, MAX_PROTOBUF_BODY_BYTES) {
                Ok(bytes) => {
                    decoded_body_bytes = bytes.len() as u64;
                    if original_body_size_bytes == 0 {
                        original_body_size_bytes = bytes.len();
                    }
                    (BodyAvailability::Present, None, Some(bytes))
                }
                Err(ReadReferenceError::TooLarge { size }) => {
                    return Err(body_too_large(size, MAX_PROTOBUF_BODY_BYTES, part));
                }
                Err(ReadReferenceError::Unavailable) => (
                    BodyAvailability::BodyUnavailable,
                    Some("bodyReadFailed".to_string()),
                    None,
                ),
            }
        }
        None => match state.as_deref() {
            Some("empty") => (BodyAvailability::ProvablyEmpty, None, Some(Vec::new())),
            Some("dropped") => (
                BodyAvailability::BodyUnavailable,
                Some("captureBodyDropped".to_string()),
                None,
            ),
            Some("present") => (
                BodyAvailability::BodyUnavailable,
                Some("bodyRefMissing".to_string()),
                None,
            ),
            _ => (
                BodyAvailability::BodyUnavailable,
                Some("captureStateUnknown".to_string()),
                None,
            ),
        },
    };

    let rpc_path = rpc_candidate_path;

    let metadata = InputMetadata {
        mime_type: content_type.clone(),
        headers,
        trailers,
        body_layer_source: reference
            .as_ref()
            .and_then(|reference| reference.body_layer_source),
        capture_truncated,
        original_body_size_bytes,
    };
    let direction = match part {
        BodyPart::Request => Direction::Request,
        BodyPart::Response => Direction::Response,
    };
    let mut decode_request =
        DecodeRequest::new(direction, metadata, body_bytes.as_deref(), Some(descriptor));
    decode_request.rpc_path = rpc_path;
    decode_request.body_availability = body_availability;
    decode_request.body_availability_reason = availability_reason;
    decode_request.requested_descriptor_set_id = requested_id.as_deref();
    decode_request.requested_message_type = requested_type.as_deref();
    decode_request.binding = Some(&type_binding);
    decode_request.allow_unconfirmed_preview = false;
    decode_request.projection_mode = options.projection_mode;
    decode_request.limits = DecodeLimits::default();
    decode_request.output_budget_bytes = Some(options.output_budget_bytes);

    let adapter = McpProjectionRedactor(redactor);
    let result = decode_protobuf(&decode_request, &adapter)
        .map_err(|error| protobuf_tool_error(&error, part))?;
    Ok(DecodedProtobufSide {
        selection: result.selection.clone(),
        result: Some(result),
        resolution: TypeResolution::Confirmed,
        candidates: Vec::new(),
        binding_version: Some(binding_version_value),
        content_type,
        content_encoding,
        decoded_body_bytes,
    })
}

#[allow(clippy::too_many_arguments)]
async fn load_and_decode_protobuf(
    state: &AppContext,
    session_id: &str,
    part: BodyPart,
    requested_descriptor_set_id: Option<&str>,
    requested_message_type: Option<&str>,
    projection_mode: ProjectionMode,
    output_budget_bytes: usize,
    redactor: &Redactor,
) -> Result<DecodedProtobufSide, ToolError> {
    let id = session_id.to_string();
    let requested_id = requested_descriptor_set_id.map(str::to_string);
    let requested_type = requested_message_type.map(str::to_string);
    let query_id = requested_id.clone();
    let query_type = requested_type.clone();
    let record = state
        .with_db(move |connection| {
            load_record_sync(
                connection,
                &id,
                part,
                query_id.as_deref(),
                query_type.as_deref(),
            )
        })
        .await?;
    if !record.completed {
        return Err(session_not_completed(session_id));
    }
    let store = state.body_store.clone();
    let redactor = redactor.clone();
    let options = ProtobufDecodeOptions {
        projection_mode,
        requested_descriptor_set_id: requested_id,
        requested_message_type: requested_type,
        output_budget_bytes,
        allow_unconfirmed: false,
    };
    run_blocking(move || decode_record(record, part, options, &store, &redactor)).await
}

// ---------------------------------------------------------------------------
// decode_session_protobuf
// ---------------------------------------------------------------------------

fn unconfirmed_payload(
    session_id: &str,
    part: BodyPart,
    mode: ProjectionMode,
    side: &DecodedProtobufSide,
) -> Value {
    json!({
        "sessionId": session_id,
        "part": part.label(),
        "redactionMode": projection_mode_label(mode),
        "resolution": side.resolution,
        "selection": side.selection,
        "candidates": side.candidates,
        "frames": [],
        "truncated": false,
        "message": "The Protobuf message type for this session part is not confirmed. Confirm a session-level type binding in the AIProxy desktop app, then retry. Parameters that disagree with a confirmed binding are never treated as confirmed; no field values are decoded or returned.",
    })
}

pub async fn decode_session_protobuf(
    state: &AppContext,
    request: DecodeSessionProtobufRequest,
    caller: ControlCaller<'_>,
) -> Result<(Value, ToolMeta), ToolError> {
    if state.is_headless() {
        return Err(feature_not_available_error());
    }
    let mode = body_redaction_to_projection(request.redaction_mode)?;
    let initial = state.config()?;
    ensure_session_read_permission(&initial)?;
    require_protobuf_schema(state)?;
    let raw = mode == ProjectionMode::Raw;
    let session_id = require_session_id(state, &request.session_id).await?;
    let scope = AgentGrantScope {
        session_ids: vec![session_id.clone()],
        ..AgentGrantScope::default()
    };
    state
        .ensure_capability(
            AgentCapability::ReadBodies,
            format!(
                "Decode Protobuf fields in the {} body for session {}",
                request.part.label(),
                request.session_id
            ),
            scope.clone(),
            "Decoding Protobuf fields requires temporary body access.".to_string(),
            caller,
        )
        .await?;
    if raw {
        state
            .ensure_capability(
                AgentCapability::ReadRawBodies,
                format!(
                    "Decode unredacted Protobuf fields in the {} body for session {}",
                    request.part.label(),
                    request.session_id
                ),
                scope,
                "Raw Protobuf decoding can expose credentials and personal data.".to_string(),
                caller,
            )
            .await?;
    }
    let config = confirm_body_read_config(state, &initial, raw)?;
    let max_response_bytes = config.limits.max_response_bytes;
    let redactor = Redactor::from_config(&config, &state.paths.data_dir)
        .map_err(|message| ToolError::new("INVALID_REDACTION_CONFIG", message))?;

    let mut budget = max_response_bytes.saturating_sub(PROTOBUF_RESPONSE_RESERVE_BYTES);
    for attempt in 0..4 {
        let record = {
            let id = session_id.clone();
            let requested_id = request.descriptor_set_id.clone();
            let requested_type = request.message_type.clone();
            state
                .with_db(move |connection| {
                    load_record_sync(
                        connection,
                        &id,
                        request.part,
                        requested_id.as_deref(),
                        requested_type.as_deref(),
                    )
                })
                .await?
        };
        if !record.completed {
            return Err(session_not_completed(&session_id));
        }
        let store = state.body_store.clone();
        let redactor_clone = redactor.clone();
        let options = ProtobufDecodeOptions {
            projection_mode: mode,
            requested_descriptor_set_id: request.descriptor_set_id.clone(),
            requested_message_type: request.message_type.clone(),
            output_budget_bytes: budget,
            allow_unconfirmed: true,
        };
        let side = run_blocking(move || {
            decode_record(record, request.part, options, &store, &redactor_clone)
        })
        .await?;

        let data = match &side.result {
            None => unconfirmed_payload(&session_id, request.part, mode, &side),
            Some(result) => {
                let mut value = result_json(result);
                if let Some(object) = value.as_object_mut() {
                    object.insert("sessionId".to_string(), json!(session_id));
                    object.insert("part".to_string(), json!(request.part.label()));
                    object.insert(
                        "redactionMode".to_string(),
                        json!(projection_mode_label(mode)),
                    );
                    object.insert("bindingVersion".to_string(), json!(side.binding_version));
                    object.insert(
                        "truncatedReasons".to_string(),
                        json!(coverage_reasons_list(&result.body_coverage.reasons)),
                    );
                    object.insert("truncated".to_string(), json!(result.partial));
                }
                value
            }
        };

        let truncated = side.is_partial();
        let response_len = serialized_len(&data);
        if side.result.is_none() || response_len <= max_response_bytes {
            let mut meta = ToolMeta::new(truncated, mode == ProjectionMode::RedactedText, None);
            if let Some(reason) = side.result.as_ref().and_then(primary_coverage_reason) {
                meta = meta.with_truncated_reason(reason);
            }
            return Ok((data, meta));
        }

        let overflow = response_len - max_response_bytes;
        let next_budget = budget.saturating_sub(overflow + 256);
        if next_budget == budget || attempt == 3 {
            break;
        }
        budget = next_budget;
    }
    Err(result_too_large())
}

// ---------------------------------------------------------------------------
// get_session_body(decode = "protobuf")
// ---------------------------------------------------------------------------

fn validate_protobuf_find_keys(keys: &[String]) -> Result<(), ToolError> {
    validate_find_keys(keys)?;
    Ok(())
}

pub(crate) fn validate_protobuf_body_request(
    request: &GetSessionBodyRequest,
) -> Result<ProjectionMode, ToolError> {
    let mode = body_redaction_to_projection(request.redaction_mode)?;
    if request.text_query.is_some() {
        return Err(ToolError::invalid(
            "textQuery is not supported with decode=protobuf; use jsonPaths or findKeys on the decoded frames[] structure.",
        ));
    }
    if request.include_form_params || !request.form_param_names.is_empty() {
        return Err(ToolError::invalid(
            "Form parameter extraction is not supported with decode=protobuf.",
        ));
    }
    if request.offset.is_some() || request.max_bytes.is_some() {
        return Err(ToolError::invalid(
            "offset and maxBytes pagination are not supported with decode=protobuf; narrow the view with jsonPaths or findKeys.",
        ));
    }
    if request.context_bytes.is_some() {
        return Err(ToolError::invalid(
            "contextBytes is only supported with textQuery on raw bodies.",
        ));
    }
    let both_paths =
        !request.request_json_paths.is_empty() || !request.response_json_paths.is_empty();
    match request.part {
        SessionBodyPart::Both => {
            if !request.json_paths.is_empty() || !request.find_keys.is_empty() {
                return Err(ToolError::invalid(
                    "part=both cannot be combined with jsonPaths or findKeys; use requestJsonPaths and responseJsonPaths.",
                ));
            }
            if both_paths
                && (request.request_json_paths.is_empty() || request.response_json_paths.is_empty())
            {
                return Err(ToolError::invalid(
                    "part=both requires both requestJsonPaths and responseJsonPaths when either is provided.",
                ));
            }
            if request.request_json_paths.len() > MAX_BODY_SIDE_PATHS
                || request.response_json_paths.len() > MAX_BODY_SIDE_PATHS
            {
                return Err(ToolError::invalid(
                    "requestJsonPaths and responseJsonPaths accept at most 20 paths each.",
                ));
            }
            if mode == ProjectionMode::Metadata && both_paths {
                return Err(ToolError::invalid(
                    "metadata mode cannot be combined with jsonPaths.",
                ));
            }
        }
        SessionBodyPart::Request | SessionBodyPart::Response => {
            if both_paths {
                return Err(ToolError::invalid(
                    "requestJsonPaths and responseJsonPaths require part=both.",
                ));
            }
            if !request.find_keys.is_empty() {
                if !request.json_paths.is_empty() {
                    return Err(ToolError::invalid(
                        "findKeys cannot be combined with jsonPaths.",
                    ));
                }
                if mode != ProjectionMode::RedactedText {
                    return Err(ToolError::invalid(
                        "findKeys supports only redacted-text output.",
                    ));
                }
                validate_protobuf_find_keys(&request.find_keys)?;
            }
            if mode == ProjectionMode::Metadata && !request.json_paths.is_empty() {
                return Err(ToolError::invalid(
                    "metadata mode cannot be combined with jsonPaths.",
                ));
            }
        }
    }
    Ok(mode)
}

fn build_protobuf_body_side(
    session_id: &str,
    part: BodyPart,
    mode: ProjectionMode,
    side: &DecodedProtobufSide,
    raw_paths: &[String],
    paths: &[Vec<JsonPathSegment>],
    find_keys: &[String],
) -> Result<Value, ToolError> {
    let result = side
        .result
        .as_ref()
        .expect("a confirmed side carries a decode result");
    let canonical = side.canonical();
    let mut body = result_json(result);
    let object = body.as_object_mut().expect("decode result is an object");
    object.remove("frames");
    object.insert("sessionId".to_string(), json!(session_id));
    object.insert("part".to_string(), json!(part.label()));
    object.insert(
        "redactionMode".to_string(),
        json!(projection_mode_label(mode)),
    );
    object.insert("contentType".to_string(), json!(side.content_type));
    object.insert("contentEncoding".to_string(), json!(side.content_encoding));
    object.insert(
        "truncatedReasons".to_string(),
        json!(coverage_reasons_list(&result.body_coverage.reasons)),
    );
    object.insert("truncated".to_string(), json!(result.partial));
    object.insert("frameCount".to_string(), json!(result.frames.len()));
    match mode {
        ProjectionMode::Metadata => {
            object.insert("encoding".to_string(), json!("metadata"));
            object.insert("isUtf8".to_string(), Value::Null);
            object.insert("text".to_string(), Value::Null);
            object.insert("jsonPaths".to_string(), json!([]));
            object.insert("matches".to_string(), json!([]));
            object.insert(
                "frames".to_string(),
                serde_json::to_value(&result.frames).unwrap_or_else(|_| json!([])),
            );
        }
        _ => {
            object.insert("encoding".to_string(), json!("json"));
            object.insert("isUtf8".to_string(), json!(true));
            object.insert("decodedFormat".to_string(), json!("protobuf"));
            if !paths.is_empty() {
                object.insert("text".to_string(), Value::Null);
                let values: Vec<Value> = raw_paths
                    .iter()
                    .zip(paths.iter())
                    .map(|(raw, segments)| extract_json_path(&canonical, raw, segments))
                    .collect();
                object.insert("jsonPaths".to_string(), json!(values));
            } else if !find_keys.is_empty() {
                object.insert("text".to_string(), Value::Null);
                let bytes = serde_json::to_vec(&canonical).map_err(|error| {
                    ToolError::new(
                        "INTERNAL_ERROR",
                        format!("The decoded Protobuf structure could not be serialized: {error}"),
                    )
                })?;
                let matches = scan_projected_json(
                    Cursor::new(bytes),
                    &FieldTarget::Keys(find_keys.to_vec()),
                    &FieldCondition::Exists,
                )
                .map_err(|error| {
                    ToolError::new(
                        "INTERNAL_ERROR",
                        format!("The decoded Protobuf structure could not be scanned: {error}"),
                    )
                })?;
                object.insert("jsonPaths".to_string(), json!([]));
                object.insert("matches".to_string(), json!(matches.items));
                object.insert("resultLimit".to_string(), json!(matches.limited));
            } else {
                let text = serde_json::to_string(&canonical).map_err(|error| {
                    ToolError::new(
                        "INTERNAL_ERROR",
                        format!("The decoded Protobuf structure could not be serialized: {error}"),
                    )
                })?;
                object.insert("text".to_string(), json!(text));
            }
        }
    }
    Ok(body)
}

async fn get_protobuf_body_authorized(
    state: &AppContext,
    request: &GetSessionBodyRequest,
    session_id: &str,
    mode: ProjectionMode,
    config: &AgentAccessConfig,
    redactor: &Redactor,
) -> Result<(Value, ToolMeta), ToolError> {
    let max_response_bytes = config.limits.max_response_bytes;

    match request.part {
        SessionBodyPart::Request | SessionBodyPart::Response => {
            let part = request.part.single().expect("single side");
            let raw_paths = request.json_paths.clone();
            let paths = parse_json_paths(&raw_paths)?;
            let find_keys = request.find_keys.clone();
            let mut budget = max_response_bytes.saturating_sub(PROTOBUF_RESPONSE_RESERVE_BYTES);
            for attempt in 0..4 {
                let side = load_and_decode_protobuf(
                    state, session_id, part, None, None, mode, budget, redactor,
                )
                .await?;
                let data = build_protobuf_body_side(
                    session_id, part, mode, &side, &raw_paths, &paths, &find_keys,
                )?;
                let response_len = serialized_len(&data);
                if response_len <= max_response_bytes {
                    let truncated = side.is_partial();
                    let mut meta =
                        ToolMeta::new(truncated, mode == ProjectionMode::RedactedText, None);
                    if let Some(reason) = side.result.as_ref().and_then(primary_coverage_reason) {
                        meta = meta.with_truncated_reason(reason);
                    }
                    return Ok((data, meta));
                }
                let overflow = response_len - max_response_bytes;
                let next_budget = budget.saturating_sub(overflow + 256);
                if next_budget == budget || attempt == 3 {
                    break;
                }
                budget = next_budget;
            }
            Err(result_too_large())
        }
        SessionBodyPart::Both => {
            let request_paths_raw = request.request_json_paths.clone();
            let response_paths_raw = request.response_json_paths.clone();
            let request_paths = parse_json_paths(&request_paths_raw)?;
            let response_paths = parse_json_paths(&response_paths_raw)?;
            let mut budget = (max_response_bytes.saturating_sub(512) / 2)
                .saturating_sub(PROTOBUF_RESPONSE_RESERVE_BYTES / 2);
            for attempt in 0..4 {
                let left = load_and_decode_protobuf(
                    state,
                    session_id,
                    BodyPart::Request,
                    None,
                    None,
                    mode,
                    budget,
                    redactor,
                )
                .await?;
                let right = load_and_decode_protobuf(
                    state,
                    session_id,
                    BodyPart::Response,
                    None,
                    None,
                    mode,
                    budget,
                    redactor,
                )
                .await?;
                let left_payload = build_protobuf_body_side(
                    session_id,
                    BodyPart::Request,
                    mode,
                    &left,
                    &request_paths_raw,
                    &request_paths,
                    &[],
                )?;
                let right_payload = build_protobuf_body_side(
                    session_id,
                    BodyPart::Response,
                    mode,
                    &right,
                    &response_paths_raw,
                    &response_paths,
                    &[],
                )?;
                let truncated = left.is_partial() || right.is_partial();
                let mut reasons = Vec::new();
                if let Some(result) = &left.result {
                    reasons.extend(coverage_reasons_list(&result.body_coverage.reasons));
                }
                if let Some(result) = &right.result {
                    for reason in coverage_reasons_list(&result.body_coverage.reasons) {
                        if !reasons.contains(&reason) {
                            reasons.push(reason);
                        }
                    }
                }
                let data = json!({
                    "sessionId": session_id,
                    "part": "both",
                    "redactionMode": projection_mode_label(mode),
                    "request": left_payload,
                    "response": right_payload,
                    "partial": truncated,
                    "truncatedReasons": reasons,
                });
                let response_len = serialized_len(&data);
                if response_len <= max_response_bytes {
                    let mut meta =
                        ToolMeta::new(truncated, mode == ProjectionMode::RedactedText, None);
                    if let Some(reason) = left
                        .result
                        .as_ref()
                        .and_then(primary_coverage_reason)
                        .or_else(|| right.result.as_ref().and_then(primary_coverage_reason))
                    {
                        meta = meta.with_truncated_reason(reason);
                    }
                    return Ok((data, meta));
                }
                let overflow = response_len - max_response_bytes;
                let next_budget = budget.saturating_sub(overflow / 2 + 128);
                if next_budget == budget || attempt == 3 {
                    break;
                }
                budget = next_budget;
            }
            Err(result_too_large())
        }
    }
}

pub(crate) async fn get_session_body_protobuf(
    state: &AppContext,
    request: GetSessionBodyRequest,
    caller: ControlCaller<'_>,
) -> Result<(Value, ToolMeta), ToolError> {
    if headless_protobuf_blocked(state, request.decode) {
        return Err(feature_not_available_error());
    }
    let mode = validate_protobuf_body_request(&request)?;
    let raw = mode == ProjectionMode::Raw;
    let initial = state.config()?;
    ensure_session_read_permission(&initial)?;
    require_protobuf_schema(state)?;
    let session_id = require_session_id(state, &request.session_id).await?;
    let scope = AgentGrantScope {
        session_ids: vec![session_id.clone()],
        ..AgentGrantScope::default()
    };
    state
        .ensure_capability(
            AgentCapability::ReadBodies,
            format!(
                "Read the decoded Protobuf body for session {}",
                request.session_id
            ),
            scope.clone(),
            "Reading Protobuf fields requires temporary body access.".to_string(),
            caller,
        )
        .await?;
    if raw {
        state
            .ensure_capability(
                AgentCapability::ReadRawBodies,
                format!(
                    "Read unredacted decoded Protobuf fields for session {}",
                    request.session_id
                ),
                scope,
                "Raw Protobuf decoding can expose credentials and personal data.".to_string(),
                caller,
            )
            .await?;
    }
    let config = confirm_body_read_config(state, &initial, raw)?;
    let redactor = Redactor::from_config(&config, &state.paths.data_dir)
        .map_err(|message| ToolError::new("INVALID_REDACTION_CONFIG", message))?;
    get_protobuf_body_authorized(state, &request, &session_id, mode, &config, &redactor).await
}

// ---------------------------------------------------------------------------
// get_session_fields(decode = "protobuf")
// ---------------------------------------------------------------------------

/// Per-session lazy decode for field extraction. Sessions are decoded one at a
/// time (concurrency 1, within the plan's 2-4 bound), charge the shared batch
/// decode budget, and retain their coverage/termination evidence per item.
pub(crate) async fn get_session_fields_protobuf(
    state: &AppContext,
    request: GetSessionFieldsRequest,
    config: &AgentAccessConfig,
    redactor: &Redactor,
) -> Result<(Value, ToolMeta), ToolError> {
    if headless_protobuf_blocked(state, request.decode) {
        return Err(feature_not_available_error());
    }
    let raw = request.redaction_mode == BodyRedactionMode::Raw;
    let projection = if raw {
        ProjectionMode::Raw
    } else {
        ProjectionMode::RedactedText
    };
    let json_paths_raw = request.json_paths.clone();
    let json_paths = parse_json_paths(&json_paths_raw)?;
    let max_response_bytes = config.limits.max_response_bytes;
    let part = request.part;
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

    let deadline = std::time::Instant::now() + crate::context::TOOL_TIMEOUT;
    let items_budget = max_response_bytes.saturating_sub(12).saturating_sub(128);
    let mut items: Vec<Value> = Vec::with_capacity(lookups.len());
    let mut any_truncated = false;
    let mut used_bytes = 0usize;
    let mut next_session_index: Option<usize> = None;
    let mut batch_decoded_bytes = 0u64;
    let mut required_bytes_hint = 0usize;

    for (index, (requested, lookup)) in lookups.into_iter().enumerate() {
        if std::time::Instant::now() >= deadline {
            return Err(ToolError::new(
                "TOOL_TIMEOUT",
                "Protobuf field extraction timed out. Request fewer sessions or narrower paths.",
            )
            .retryable(true));
        }
        let comma = usize::from(!items.is_empty());
        let Some(remaining_for_item) = items_budget
            .checked_sub(used_bytes)
            .and_then(|remaining| remaining.checked_sub(comma))
        else {
            next_session_index = Some(index);
            required_bytes_hint = used_bytes.saturating_add(comma).saturating_add(1);
            break;
        };
        let item = match lookup {
            SessionIdLookup::NotFound => field_item_error(
                &requested,
                None,
                "SESSION_NOT_FOUND",
                "Session not found.",
                None,
            ),
            SessionIdLookup::Ambiguous(candidates) => json!({
                "requestedSessionId": requested,
                "error": {
                    "code": "SESSION_ID_AMBIGUOUS",
                    "message": "The sessionId prefix matches more than one session.",
                    "details": { "candidates": candidates },
                }
            }),
            SessionIdLookup::Found(id) => {
                let id_for_query = id.clone();
                let record = state
                    .with_db(move |connection| {
                        load_record_sync(connection, &id_for_query, part, None, None)
                    })
                    .await;
                match record {
                    Err(error) => field_item_error(
                        &requested,
                        Some(&id),
                        &error.code,
                        &error.message,
                        error.details,
                    ),
                    Ok(record) if !record.completed => field_item_error(
                        &requested,
                        Some(&id),
                        "SESSION_NOT_COMPLETED",
                        "The session has not been committed as completed yet; Protobuf decoding only reads completed sessions.",
                        Some(json!({ "sessionId": id })),
                    ),
                    Ok(record) => {
                        let store = state.body_store.clone();
                        let task_redactor = redactor.clone();
                        let options = ProtobufDecodeOptions {
                            projection_mode: projection,
                            requested_descriptor_set_id: None,
                            requested_message_type: None,
                            output_budget_bytes: max_response_bytes
                                .saturating_sub(PROTOBUF_RESPONSE_RESERVE_BYTES),
                            allow_unconfirmed: false,
                        };
                        let decoded = run_blocking(move || {
                            decode_record(record, part, options, &store, &task_redactor)
                        })
                        .await;
                        match decoded {
                            Err(error) => field_item_error(
                                &requested,
                                Some(&id),
                                &error.code,
                                &error.message,
                                error.details,
                            ),
                            Ok(side) if side.decoded_body_bytes > 0
                                && batch_decoded_bytes.saturating_add(side.decoded_body_bytes)
                                    > PROTOBUF_BATCH_DECODE_BUDGET_BYTES =>
                            {
                                any_truncated = true;
                                field_item_error(
                                    &requested,
                                    Some(&id),
                                    "BODY_TOO_LARGE",
                                    "The batch exceeds the Protobuf batch decode budget. Split sessionIds into smaller batches.",
                                    Some(json!({
                                        "reason": "batchDecodeBudget",
                                        "batchDecodeBudgetBytes": PROTOBUF_BATCH_DECODE_BUDGET_BYTES,
                                        "batchDecodedBytes": batch_decoded_bytes,
                                        "decodedBytes": side.decoded_body_bytes,
                                    })),
                                )
                            }
                            Ok(side) => {
                                batch_decoded_bytes =
                                    batch_decoded_bytes.saturating_add(side.decoded_body_bytes);
                                let result = side
                                    .result
                                    .as_ref()
                                    .expect("confirmed decode carries a result");
                                let canonical = side.canonical();
                                let values: Vec<Value> = json_paths_raw
                                    .iter()
                                    .zip(json_paths.iter())
                                    .map(|(raw_path, segments)| {
                                        extract_json_path(&canonical, raw_path, segments)
                                    })
                                    .collect();
                                let values_truncated = values
                                    .iter()
                                    .any(|value| value["truncated"].as_bool() == Some(true));
                                let partial = result.partial || values_truncated;
                                any_truncated |= partial;
                                let mut item = json!({
                                    "requestedSessionId": requested,
                                    "sessionId": id,
                                    "part": part.label(),
                                    "values": values,
                                    "resolution": "confirmed",
                                    "selection": result.selection,
                                    "bodyAvailability": result.body_availability,
                                    "bodyAvailabilityReason": result.body_availability_reason,
                                    "bodyCoverage": result.body_coverage,
                                    "termination": result.termination,
                                    "partial": partial,
                                    "truncatedReasons": coverage_reasons_list(&result.body_coverage.reasons),
                                });
                                if !result.omitted_fields.is_empty() {
                                    item["omittedFields"] =
                                        serde_json::to_value(&result.omitted_fields)
                                            .unwrap_or_else(|_| json!([]));
                                }
                                if let Some(binding_version) = &side.binding_version {
                                    item["bindingVersion"] = json!(binding_version);
                                }
                                item
                            }
                        }
                    }
                }
            }
        };
        if !try_push_fields_item(&mut items, &mut used_bytes, remaining_for_item, item) {
            next_session_index = Some(index);
            required_bytes_hint = used_bytes.saturating_add(comma).saturating_add(1);
            break;
        }
    }

    let truncated_by_budget = next_session_index.is_some();
    if truncated_by_budget && items.is_empty() {
        return Err(result_too_large().with_details(json!({
            "resultBytes": required_bytes_hint.max(max_response_bytes.saturating_add(1)),
            "maxResponseBytes": max_response_bytes,
            "reason": "responseBudget",
        })));
    }
    let mut meta = ToolMeta::new(any_truncated || truncated_by_budget, !raw, None);
    if truncated_by_budget {
        meta = meta.with_truncated_reason("responseBudget");
    } else if any_truncated {
        meta = meta.with_truncated_reason("partial");
    }
    let data = match next_session_index {
        Some(next_session_index) => json!({
            "items": items,
            "hasMore": true,
            "nextSessionIndex": next_session_index,
        }),
        None => json!({ "items": items }),
    };
    Ok((data, meta))
}

// ---------------------------------------------------------------------------
// Cursor snapshot for Protobuf field search
// ---------------------------------------------------------------------------

/// Digest of the descriptor sets and session bindings visible to the database.
/// Field-search cursors bind to this snapshot; importing/deleting a descriptor
/// or changing a binding makes the old cursor return `CURSOR_STALE`.
pub(crate) fn protobuf_state_digest(
    connection: &aiproxy_db::rusqlite::Connection,
) -> Result<String, DbError> {
    let descriptors = list_descriptor_sets(connection)?;
    let bindings = list_all_session_bindings(connection)?;
    let mut material = String::new();
    material.push_str("descriptors\n");
    for row in &descriptors {
        material.push_str(&format!("{}:{}:{}\n", row.id, row.sha256, row.size_bytes));
    }
    material.push_str("bindings\n");
    for row in &bindings {
        material.push_str(&format!(
            "{}:{}:{}:{}:{}:{}:{}:{}\n",
            row.session_id,
            row.part,
            row.descriptor_set_id,
            row.descriptor_sha256,
            row.message_type,
            row.service_name.as_deref().unwrap_or(""),
            row.method_name.as_deref().unwrap_or(""),
            row.confirmed_at,
        ));
    }
    Ok(sha256_hex(material.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_reasons_keep_stable_order() {
        let reasons = aiproxy_protobuf::BodyCoverageReasons {
            capture_truncated: true,
            decode_limit: true,
            output_truncated: true,
            http_layer_unresolved: true,
            decode_error_frames: true,
            unknown_fields: true,
            body_unavailable: true,
        };
        assert_eq!(
            coverage_reasons_list(&reasons),
            vec![
                "captureTruncated",
                "decodeLimit",
                "outputTruncated",
                "httpLayerUnresolved",
                "decodeErrorFrames",
                "unknownFields",
                "bodyUnavailable",
            ]
        );
    }

    #[test]
    fn rpc_path_detection_requires_service_and_method() {
        assert!(looks_like_rpc_path("/demo.Echo/Echo"));
        assert!(!looks_like_rpc_path("/upload"));
        assert!(!looks_like_rpc_path("/v1/chat/completions"));
        assert!(!looks_like_rpc_path("demo.Echo/Echo"));
    }
}
