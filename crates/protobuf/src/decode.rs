use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, MessageDescriptor};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::coverage::{BodyAvailability, BodyCoverage, BodyCoverageReasons, OmittedField};
use crate::descriptor::ParsedDescriptorSet;
use crate::error::{ProtobufError, ProtobufErrorCode};
use crate::framing::{
    detect_framing, parse_framing, FrameKind, FramingKind, InputMetadata, RawFrame,
};
use crate::limits::DecodeLimits;
use crate::projection::{
    collect_unknown_fields, project_dynamic_message_bytes_bounded, project_status,
    ProjectionCollector, ProjectionError, ProjectionMode, ProjectionRedactor, RedactionRecord,
};
use crate::status::{
    evaluate_termination, prepare_trailer_frame, Direction, GrpcStatus, StatusEvaluationInput,
    StatusFrameEvidence, Termination,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TypeResolution {
    Confirmed,
    Candidate,
    Ambiguous,
    MissingDescriptor,
    MissingType,
    Unsupported,
    UnconfirmedType,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeSelection {
    pub descriptor_set_id: Option<String>,
    pub sha256: Option<String>,
    pub message_type: Option<String>,
    pub service: Option<String>,
    pub method: Option<String>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeBinding {
    pub descriptor_set_id: String,
    pub descriptor_sha256: String,
    pub message_type: String,
    pub service: Option<String>,
    pub method: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FramingInfo {
    pub kind: FramingKind,
    pub offset_basis: String,
    pub encoding_layer: String,
    pub body_layer_source: String,
    pub original_body_size_bytes: usize,
    pub decoded_transport_size_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtobufFrame {
    pub index: usize,
    pub kind: FrameKind,
    pub offset: u64,
    pub length: usize,
    pub compressed: bool,
    pub decoded: Option<JsonValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ProtobufError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtobufDecodeResult {
    pub resolution: TypeResolution,
    pub selection: Option<TypeSelection>,
    pub frames: Vec<ProtobufFrame>,
    pub status: GrpcStatus,
    pub body_availability: BodyAvailability,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_availability_reason: Option<String>,
    pub body_coverage: BodyCoverage,
    pub termination: Termination,
    pub partial: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub framing: Option<FramingInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redactions: Vec<RedactionRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omitted_fields: Vec<OmittedField>,
}

pub struct DecodeRequest<'a> {
    pub direction: Direction,
    pub rpc_path: Option<&'a str>,
    pub metadata: InputMetadata,
    /// `None` means no readable body bytes. A proven-empty response may still
    /// pass `Some(&[])` through the normal framing path.
    pub body: Option<&'a [u8]>,
    pub body_availability: BodyAvailability,
    pub body_availability_reason: Option<String>,
    pub requested_descriptor_set_id: Option<&'a str>,
    pub requested_message_type: Option<&'a str>,
    pub descriptor: Option<&'a ParsedDescriptorSet>,
    pub binding: Option<&'a TypeBinding>,
    pub allow_unconfirmed_preview: bool,
    pub projection_mode: ProjectionMode,
    pub limits: DecodeLimits,
    pub output_budget_bytes: Option<usize>,
}

impl<'a> DecodeRequest<'a> {
    pub fn new(
        direction: Direction,
        metadata: InputMetadata,
        body: Option<&'a [u8]>,
        descriptor: Option<&'a ParsedDescriptorSet>,
    ) -> Self {
        Self {
            direction,
            rpc_path: None,
            metadata,
            body,
            body_availability: if body.is_some() {
                BodyAvailability::Present
            } else {
                BodyAvailability::BodyUnavailable
            },
            body_availability_reason: None,
            requested_descriptor_set_id: None,
            requested_message_type: None,
            descriptor,
            binding: None,
            allow_unconfirmed_preview: false,
            projection_mode: ProjectionMode::RedactedText,
            limits: DecodeLimits::default(),
            output_budget_bytes: None,
        }
    }
}

fn resolve_type<'a>(
    request: &DecodeRequest<'a>,
) -> Result<(TypeResolution, TypeSelection, Option<MessageDescriptor>), ProtobufError> {
    let requested_id = request
        .requested_descriptor_set_id
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let requested_type = request
        .requested_message_type
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if let Some(binding) = request.binding {
        let id_matches = requested_id.is_none_or(|id| id == binding.descriptor_set_id);
        let type_matches = requested_type.is_none_or(|name| name == binding.message_type);
        if id_matches
            && type_matches
            && let Some(descriptor) = request.descriptor
            && descriptor.sha256() == binding.descriptor_sha256
        {
            let message = descriptor.message(&binding.message_type)?;
            return Ok((
                TypeResolution::Confirmed,
                TypeSelection {
                    descriptor_set_id: Some(binding.descriptor_set_id.clone()),
                    sha256: Some(binding.descriptor_sha256.clone()),
                    message_type: Some(binding.message_type.clone()),
                    service: binding.service.clone(),
                    method: binding.method.clone(),
                    source: Some("sessionBinding".to_string()),
                },
                Some(message),
            ));
        }
    }

    let Some(descriptor) = request.descriptor else {
        return Err(ProtobufError::new(
            ProtobufErrorCode::MissingDescriptor,
            "No descriptor set is available for this session part.",
        ));
    };

    let method = request
        .rpc_path
        .and_then(|path| descriptor.method_for_path(path));
    let candidate_type = if let Some(method) = &method {
        let method_type = match request.direction {
            Direction::Request => &method.input_type,
            Direction::Response => &method.output_type,
        };
        if let Some(requested) = requested_type {
            if descriptor.message(requested).is_err() {
                return Err(ProtobufError::new(
                    ProtobufErrorCode::MissingType,
                    format!("Message type '{requested}' is not defined by this descriptor set."),
                ));
            }
            requested.to_string()
        } else {
            method_type.clone()
        }
    } else if let Some(requested) = requested_type {
        requested.to_string()
    } else {
        return Err(ProtobufError::new(
            ProtobufErrorCode::MissingType,
            "An explicit message type is required for raw Protobuf.",
        ));
    };

    let message = descriptor.message(&candidate_type)?;
    let selection = TypeSelection {
        descriptor_set_id: requested_id.map(str::to_string).or_else(|| {
            request
                .binding
                .map(|binding| binding.descriptor_set_id.clone())
        }),
        sha256: Some(descriptor.sha256().to_string()),
        message_type: Some(candidate_type),
        service: method.as_ref().map(|method| method.service.clone()),
        method: method.as_ref().map(|method| method.method.clone()),
        source: None,
    };
    if !request.allow_unconfirmed_preview {
        return Err(ProtobufError::new(
            ProtobufErrorCode::TypeUnconfirmed,
            "The Protobuf message type for this session part has not been confirmed.",
        ));
    }
    Ok((TypeResolution::Candidate, selection, Some(message)))
}

pub fn decode_protobuf(
    request: &DecodeRequest<'_>,
    redactor: &dyn ProjectionRedactor,
) -> Result<ProtobufDecodeResult, ProtobufError> {
    let (resolution, selection, message_descriptor) = resolve_type(request)?;
    let message_descriptor =
        message_descriptor.expect("resolution with confirmed or candidate type carries a message");

    let mut collector = ProjectionCollector::default();
    let mut reasons = BodyCoverageReasons::default();
    let framing_kind = request
        .metadata
        .content_type()
        .as_deref()
        .and_then(|mime| detect_framing(Some(mime)).ok())
        .unwrap_or_else(|| {
            if request.rpc_path.is_some() {
                FramingKind::Grpc
            } else {
                FramingKind::RawProtobuf
            }
        });

    let body_unavailable = request.body_availability == BodyAvailability::BodyUnavailable
        || (request.body_availability == BodyAvailability::Present && request.body.is_none());
    let provably_empty = request.body_availability == BodyAvailability::ProvablyEmpty;

    if body_unavailable {
        reasons.body_unavailable = true;
        let (status, termination) = evaluate_termination(StatusEvaluationInput {
            direction: request.direction,
            framing: framing_kind,
            metadata: &request.metadata,
            frames: &[],
            trailer_frames: &[],
            outer_layer_unresolved: false,
            body_unavailable: true,
            provably_empty: false,
        });
        let status = project_status(&status, request.projection_mode, redactor, &mut collector);
        return Ok(ProtobufDecodeResult {
            resolution,
            selection: Some(selection),
            frames: Vec::new(),
            status,
            body_availability: BodyAvailability::BodyUnavailable,
            body_availability_reason: request.body_availability_reason.clone(),
            body_coverage: BodyCoverage::empty(reasons, Vec::new()),
            termination,
            partial: true,
            framing: None,
            redactions: collector.redactions,
            omitted_fields: collector.omitted,
        });
    }

    let empty: &[u8] = &[];
    let body = request.body.unwrap_or(empty);
    let parsed = parse_framing(body, &request.metadata, &request.limits)?;
    let outer_unresolved = request.metadata.outer_layer_unresolved();
    reasons.http_layer_unresolved = outer_unresolved;
    reasons.capture_truncated = request.metadata.capture_truncated;
    reasons.decode_limit |= parsed.frame_limit_hit;

    let grpc_encoding = request.metadata.grpc_encoding();
    let effective_budget = request
        .output_budget_bytes
        .unwrap_or(request.limits.max_output_bytes);
    let mut used_output_bytes = 0usize;
    let mut used_decompressed_bytes = 0usize;
    let mut output_truncated = false;
    let mut decoded_indexes = Vec::new();
    let mut result_frames = Vec::new();
    let mut trailer_evidence = Vec::new();

    for raw_frame in &parsed.frames {
        if output_truncated {
            break;
        }
        let mut decoded_successfully = false;
        let frame = if outer_unresolved {
            ProtobufFrame {
                index: raw_frame.index,
                kind: raw_frame.kind,
                offset: raw_frame.offset,
                length: raw_frame.length,
                compressed: raw_frame.compressed,
                decoded: None,
                error: Some(ProtobufError::new(
                    ProtobufErrorCode::HttpLayerUnresolved,
                    "The outer HTTP content-encoding layer could not be verified; no bytes were guessed or decompressed twice.",
                ).at(raw_frame.offset)),
            }
        } else if let Some(error) = raw_frame.error.clone() {
            if raw_frame.kind == FrameKind::Data {
                if matches!(
                    error.code,
                    ProtobufErrorCode::DecodeLimit | ProtobufErrorCode::DecompressLimit
                ) {
                    reasons.decode_limit = true;
                } else {
                    reasons.decode_error_frames = true;
                }
            } else {
                trailer_evidence.push(StatusFrameEvidence {
                    index: raw_frame.index,
                    block: Err(error.clone()),
                    compressed_failed: false,
                });
            }
            ProtobufFrame {
                index: raw_frame.index,
                kind: raw_frame.kind,
                offset: raw_frame.offset,
                length: raw_frame.length,
                compressed: raw_frame.compressed,
                decoded: None,
                error: Some(error),
            }
        } else if raw_frame.kind == FrameKind::Trailer {
            let evidence = prepare_trailer_frame(
                raw_frame,
                &grpc_encoding,
                &request.limits,
                &mut used_decompressed_bytes,
            );
            let error = evidence.block.as_ref().err().cloned();
            trailer_evidence.push(evidence);
            ProtobufFrame {
                index: raw_frame.index,
                kind: raw_frame.kind,
                offset: raw_frame.offset,
                length: raw_frame.length,
                compressed: raw_frame.compressed,
                decoded: None,
                error,
            }
        } else {
            let payload_result = if raw_frame.compressed {
                crate::framing::decompress_frame(
                    &raw_frame.payload,
                    &grpc_encoding,
                    &request.limits,
                    &mut used_decompressed_bytes,
                )
            } else {
                Ok(raw_frame.payload.clone())
            };
            match payload_result {
                Err(error) => {
                    if matches!(
                        error.code,
                        ProtobufErrorCode::DecodeLimit | ProtobufErrorCode::DecompressLimit
                    ) {
                        reasons.decode_limit = true;
                    } else {
                        reasons.decode_error_frames = true;
                    }
                    ProtobufFrame {
                        index: raw_frame.index,
                        kind: raw_frame.kind,
                        offset: raw_frame.offset,
                        length: raw_frame.length,
                        compressed: raw_frame.compressed,
                        decoded: None,
                        error: Some(error),
                    }
                }
                Ok(payload) => {
                    match prescan_message(&payload, &message_descriptor, &request.limits) {
                        Err(error) => {
                            if error.code == ProtobufErrorCode::DecodeLimit {
                                reasons.decode_limit = true;
                            } else {
                                reasons.decode_error_frames = true;
                            }
                            ProtobufFrame {
                                index: raw_frame.index,
                                kind: raw_frame.kind,
                                offset: raw_frame.offset,
                                length: raw_frame.length,
                                compressed: raw_frame.compressed,
                                decoded: None,
                                error: Some(error),
                            }
                        }
                        Ok(()) => match DynamicMessage::decode(
                            message_descriptor.clone(),
                            payload.as_slice(),
                        ) {
                            Ok(message) => {
                                if collect_unknown_fields(&message, "$", &mut collector) {
                                    reasons.unknown_fields = true;
                                }
                                let mut projected_bytes: Option<Vec<u8>> = None;
                                let mut pending_collector: Option<ProjectionCollector> = None;
                                let mut projection_error: Option<ProtobufError> = None;
                                if request.projection_mode != ProjectionMode::Metadata {
                                    let remaining_projection_bytes = effective_budget
                                        .saturating_sub(used_output_bytes)
                                        .saturating_sub(usize::from(!result_frames.is_empty()))
                                        .saturating_sub(64);
                                    let mut frame_collector = ProjectionCollector::default();
                                    match project_dynamic_message_bytes_bounded(
                                        &message,
                                        request.projection_mode,
                                        redactor,
                                        &mut frame_collector,
                                        remaining_projection_bytes,
                                        request.limits.max_decoded_string_bytes,
                                    ) {
                                        Ok(bytes) => {
                                            projected_bytes = Some(bytes);
                                            pending_collector = Some(frame_collector);
                                        }
                                        Err(ProjectionError::BudgetExceeded) => {
                                            output_truncated = true;
                                            continue;
                                        }
                                        Err(ProjectionError::StringLimitExceeded) => {
                                            reasons.decode_limit = true;
                                            projection_error = Some(
                                                ProtobufError::new(
                                                    ProtobufErrorCode::DecodeLimit,
                                                    format!(
                                                        "Decoded string exceeds the {} byte limit.",
                                                        request.limits.max_decoded_string_bytes
                                                    ),
                                                )
                                                .at(raw_frame.offset),
                                            );
                                        }
                                        Err(ProjectionError::Serialization) => {
                                            reasons.decode_error_frames = true;
                                            projection_error = Some(
                                                ProtobufError::new(
                                                    ProtobufErrorCode::DecodeFailed,
                                                    "Projected Protobuf JSON could not be serialized.",
                                                )
                                                .at(raw_frame.offset),
                                            );
                                        }
                                    }
                                }
                                let provisional_frame = ProtobufFrame {
                                    index: raw_frame.index,
                                    kind: raw_frame.kind,
                                    offset: raw_frame.offset,
                                    length: raw_frame.length,
                                    compressed: raw_frame.compressed,
                                    decoded: None,
                                    error: None,
                                };
                                let decoded = if let Some(bytes) = projected_bytes {
                                    let projected_fit = used_output_bytes
                                        .saturating_add(usize::from(!result_frames.is_empty()))
                                        .saturating_add(frame_bytes_with_projected_json(
                                            &provisional_frame,
                                            bytes.len(),
                                        ))
                                        .saturating_add(64)
                                        <= effective_budget;
                                    if !projected_fit {
                                        output_truncated = true;
                                        continue;
                                    }
                                    match serde_json::from_slice::<JsonValue>(&bytes) {
                                        Ok(decoded) => {
                                            if let Some(frame_collector) = pending_collector.take()
                                            {
                                                collector.merge(frame_collector);
                                            }
                                            Some(decoded)
                                        }
                                        Err(_) => {
                                            reasons.decode_error_frames = true;
                                            projection_error = Some(
                                                ProtobufError::new(
                                                    ProtobufErrorCode::DecodeFailed,
                                                    "Projected Protobuf JSON could not be serialized.",
                                                )
                                                .at(raw_frame.offset),
                                            );
                                            None
                                        }
                                    }
                                } else {
                                    None
                                };
                                decoded_successfully = projection_error.is_none();
                                ProtobufFrame {
                                    index: raw_frame.index,
                                    kind: raw_frame.kind,
                                    offset: raw_frame.offset,
                                    length: raw_frame.length,
                                    compressed: raw_frame.compressed,
                                    decoded,
                                    error: projection_error,
                                }
                            }
                            Err(error) => {
                                reasons.decode_error_frames = true;
                                ProtobufFrame {
                                    index: raw_frame.index,
                                    kind: raw_frame.kind,
                                    offset: raw_frame.offset,
                                    length: raw_frame.length,
                                    compressed: raw_frame.compressed,
                                    decoded: None,
                                    error: Some(
                                        ProtobufError::new(
                                            ProtobufErrorCode::DecodeFailed,
                                            format!("Protobuf wire decode failed: {error}"),
                                        )
                                        .at(raw_frame.offset),
                                    ),
                                }
                            }
                        },
                    }
                }
            }
        };

        if push_frame_with_budget(
            &mut result_frames,
            &mut used_output_bytes,
            effective_budget,
            frame,
        ) {
            if decoded_successfully {
                decoded_indexes.push(raw_frame.index);
            }
        } else {
            output_truncated = true;
        }
    }

    reasons.output_truncated = output_truncated;
    let effective_frames: Vec<RawFrame> = parsed
        .frames
        .iter()
        .filter(|raw| result_frames.iter().any(|frame| frame.index == raw.index))
        .cloned()
        .collect();
    let (status, termination) = evaluate_termination(StatusEvaluationInput {
        direction: request.direction,
        framing: parsed.kind,
        metadata: &request.metadata,
        frames: &effective_frames,
        trailer_frames: &trailer_evidence,
        outer_layer_unresolved: outer_unresolved,
        body_unavailable: false,
        provably_empty,
    });
    let status = project_status(&status, request.projection_mode, redactor, &mut collector);
    let coverage = BodyCoverage::empty(reasons, decoded_indexes);
    let partial = !coverage.complete;
    collector.omitted.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then(left.reason.cmp(&right.reason))
    });

    let body_layer_source = parsed.body_layer_source_label_for_info();
    Ok(ProtobufDecodeResult {
        resolution,
        selection: Some(selection),
        frames: result_frames,
        status,
        body_availability: request.body_availability,
        body_availability_reason: request.body_availability_reason.clone(),
        body_coverage: coverage,
        termination,
        partial,
        framing: Some(FramingInfo {
            kind: parsed.kind,
            offset_basis: parsed.offset_basis,
            encoding_layer: parsed.encoding_layer,
            body_layer_source,
            original_body_size_bytes: parsed.original_body_size_bytes,
            decoded_transport_size_bytes: parsed.decoded_transport_size_bytes,
        }),
        redactions: collector.redactions,
        omitted_fields: collector.omitted,
    })
}

impl crate::framing::FramingOutput {
    fn body_layer_source_label_for_info(&self) -> String {
        crate::framing::body_layer_source_label(self.body_layer_source).to_string()
    }
}

fn push_frame_with_budget(
    frames: &mut Vec<ProtobufFrame>,
    used_bytes: &mut usize,
    budget: usize,
    frame: ProtobufFrame,
) -> bool {
    let frame_bytes = serde_json::to_vec(&frame)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    let comma = usize::from(!frames.is_empty());
    if used_bytes
        .saturating_add(comma)
        .saturating_add(frame_bytes)
        .saturating_add(64)
        > budget
    {
        return false;
    }
    *used_bytes = used_bytes.saturating_add(comma).saturating_add(frame_bytes);
    frames.push(frame);
    true
}

fn frame_bytes_with_projected_json(frame: &ProtobufFrame, decoded_json_bytes: usize) -> usize {
    // `decoded: null` occupies four bytes in the compact frame serialization.
    serde_json::to_vec(frame)
        .map(|bytes| {
            bytes
                .len()
                .saturating_sub(4)
                .saturating_add(decoded_json_bytes)
        })
        .unwrap_or(usize::MAX)
}

/// Bounded wire-level pre-scan performed before `DynamicMessage::decode`.
/// It validates wire structure and estimates the field/repeated/message node
/// counts against the schema so dense packed arrays and repeated empty
/// messages are rejected before prost-reflect can allocate them.
pub fn prescan_message(
    payload: &[u8],
    descriptor: &MessageDescriptor,
    limits: &DecodeLimits,
) -> Result<(), ProtobufError> {
    let mut state = PrescanState {
        wire_fields: 0,
        repeated_elements: 0,
        message_nodes: 0,
    };
    prescan_one(payload, descriptor, limits, &mut state, 0)?;
    Ok(())
}

struct PrescanState {
    wire_fields: usize,
    repeated_elements: usize,
    message_nodes: usize,
}

fn read_varint(payload: &[u8], cursor: &mut usize) -> Result<u64, ProtobufError> {
    let start = *cursor;
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        if *cursor >= payload.len() || shift >= 64 {
            return Err(ProtobufError::new(
                ProtobufErrorCode::DecodeFailed,
                "Truncated or oversized varint in Protobuf payload.",
            )
            .at(start as u64));
        }
        let byte = payload[*cursor];
        *cursor += 1;
        if shift == 63 && byte > 1 {
            return Err(ProtobufError::new(
                ProtobufErrorCode::DecodeFailed,
                "Varint overflow in Protobuf payload.",
            )
            .at(start as u64));
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
}

fn prescan_one(
    payload: &[u8],
    descriptor: &MessageDescriptor,
    limits: &DecodeLimits,
    state: &mut PrescanState,
    depth: usize,
) -> Result<(), ProtobufError> {
    if depth > limits.max_nesting_depth {
        return Err(ProtobufError::new(
            ProtobufErrorCode::DecodeLimit,
            format!(
                "Protobuf message nesting depth exceeds the limit of {}.",
                limits.max_nesting_depth
            ),
        ));
    }
    state.message_nodes = state.message_nodes.saturating_add(1);
    if state.message_nodes > limits.max_message_nodes {
        return Err(ProtobufError::new(
            ProtobufErrorCode::DecodeLimit,
            format!(
                "Protobuf message node count exceeds the limit of {}.",
                limits.max_message_nodes
            ),
        ));
    }
    let mut cursor = 0usize;
    while cursor < payload.len() {
        state.wire_fields = state.wire_fields.saturating_add(1);
        if state.wire_fields > limits.max_wire_fields {
            return Err(ProtobufError::new(
                ProtobufErrorCode::DecodeLimit,
                format!(
                    "Protobuf wire field count exceeds the limit of {}.",
                    limits.max_wire_fields
                ),
            ));
        }
        let field_start = cursor;
        let key = read_varint(payload, &mut cursor)?;
        let number = (key >> 3) as u32;
        let wire_type = (key & 0x07) as u8;
        if number == 0 || key >> 3 > u64::from(u32::MAX) {
            return Err(ProtobufError::new(
                ProtobufErrorCode::DecodeFailed,
                "Invalid Protobuf field number zero or overflow.",
            )
            .at(field_start as u64));
        }
        let field: Option<FieldDescriptor> = descriptor.get_field(number);
        match wire_type {
            0 => {
                read_varint(payload, &mut cursor)?;
                count_repeated(field.as_ref(), state, limits)?;
            }
            1 => {
                if payload.len().saturating_sub(cursor) < 8 {
                    return Err(ProtobufError::new(
                        ProtobufErrorCode::DecodeFailed,
                        "Truncated 64-bit Protobuf field.",
                    )
                    .at(field_start as u64));
                }
                cursor += 8;
                count_repeated(field.as_ref(), state, limits)?;
            }
            5 => {
                if payload.len().saturating_sub(cursor) < 4 {
                    return Err(ProtobufError::new(
                        ProtobufErrorCode::DecodeFailed,
                        "Truncated 32-bit Protobuf field.",
                    )
                    .at(field_start as u64));
                }
                cursor += 4;
                count_repeated(field.as_ref(), state, limits)?;
            }
            2 => {
                let length = read_varint(payload, &mut cursor)?;
                let length = usize::try_from(length).map_err(|_| {
                    ProtobufError::new(
                        ProtobufErrorCode::DecodeLimit,
                        "Length-delimited Protobuf field exceeds addressable size.",
                    )
                })?;
                let end = cursor
                    .checked_add(length)
                    .filter(|end| *end <= payload.len())
                    .ok_or_else(|| {
                        ProtobufError::new(
                            ProtobufErrorCode::DecodeFailed,
                            "Length-delimited Protobuf field extends past payload.",
                        )
                        .at(field_start as u64)
                    })?;
                if let Some(field) = field.as_ref() {
                    count_repeated(Some(field), state, limits)?;
                    match field.kind() {
                        Kind::Message(child) => {
                            prescan_one(&payload[cursor..end], &child, limits, state, depth + 1)?;
                        }
                        Kind::String | Kind::Bytes => {}
                        kind if field.is_list() && is_packable_kind(&kind) => {
                            let count = count_packed_elements(&payload[cursor..end], &kind)?;
                            state.repeated_elements = state.repeated_elements.saturating_add(count);
                            if state.repeated_elements > limits.max_repeated_elements {
                                return Err(ProtobufError::new(
                                    ProtobufErrorCode::DecodeLimit,
                                    format!(
                                        "Packed repeated element count exceeds the limit of {}.",
                                        limits.max_repeated_elements
                                    ),
                                ));
                            }
                        }
                        _ => {}
                    }
                }
                cursor = end;
            }
            3 | 4 => {
                return Err(ProtobufError::new(
                    ProtobufErrorCode::UnsupportedMessage,
                    "Protobuf groups are not supported by bounded decoding.",
                )
                .at(field_start as u64));
            }
            other => {
                return Err(ProtobufError::new(
                    ProtobufErrorCode::DecodeFailed,
                    format!("Unknown Protobuf wire type {other}."),
                )
                .at(field_start as u64));
            }
        }
    }
    Ok(())
}

fn count_repeated(
    field: Option<&FieldDescriptor>,
    state: &mut PrescanState,
    limits: &DecodeLimits,
) -> Result<(), ProtobufError> {
    let Some(field) = field else {
        return Ok(());
    };
    if field.is_list() || field.is_map() {
        state.repeated_elements = state.repeated_elements.saturating_add(1);
        if state.repeated_elements > limits.max_repeated_elements {
            return Err(ProtobufError::new(
                ProtobufErrorCode::DecodeLimit,
                format!(
                    "Repeated Protobuf element count exceeds the limit of {}.",
                    limits.max_repeated_elements
                ),
            ));
        }
    }
    Ok(())
}

fn is_packable_kind(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Double
            | Kind::Float
            | Kind::Int32
            | Kind::Int64
            | Kind::Uint32
            | Kind::Uint64
            | Kind::Sint32
            | Kind::Sint64
            | Kind::Fixed32
            | Kind::Fixed64
            | Kind::Sfixed32
            | Kind::Sfixed64
            | Kind::Bool
            | Kind::Enum(_)
    )
}

fn count_packed_elements(payload: &[u8], kind: &Kind) -> Result<usize, ProtobufError> {
    match kind {
        Kind::Double | Kind::Fixed64 | Kind::Sfixed64 => {
            if !payload.len().is_multiple_of(8) {
                return Err(ProtobufError::new(
                    ProtobufErrorCode::DecodeFailed,
                    "Packed fixed64 field length is not a multiple of 8.",
                ));
            }
            Ok(payload.len() / 8)
        }
        Kind::Float | Kind::Fixed32 | Kind::Sfixed32 => {
            if !payload.len().is_multiple_of(4) {
                return Err(ProtobufError::new(
                    ProtobufErrorCode::DecodeFailed,
                    "Packed fixed32 field length is not a multiple of 4.",
                ));
            }
            Ok(payload.len() / 4)
        }
        _ => {
            let mut cursor = 0usize;
            let mut count = 0usize;
            while cursor < payload.len() {
                read_varint(payload, &mut cursor)?;
                count += 1;
            }
            Ok(count)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptor::ParsedDescriptorSet;
    use crate::framing::{BodyLayerSource, Header};
    use crate::projection::SensitiveKeyRedactor;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use prost::Message;
    use prost_types::{
        field_descriptor_proto::{Label, Type},
        DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
    };
    use std::cell::Cell;
    use std::io::Write;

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

    fn descriptor_set_bytes() -> Vec<u8> {
        let nested = DescriptorProto {
            name: Some("Nested".into()),
            field: vec![field("value", 1, Type::String, Label::Optional, None)],
            ..Default::default()
        };
        let message = DescriptorProto {
            name: Some("Sample".into()),
            field: vec![
                field("id", 1, Type::Int64, Label::Optional, None),
                field("secret", 2, Type::String, Label::Optional, None),
                field("payload", 3, Type::Bytes, Label::Optional, None),
                field(
                    "labels",
                    4,
                    Type::Message,
                    Label::Repeated,
                    Some(".test.Sample.LabelsEntry"),
                ),
                field("numbers", 5, Type::Int32, Label::Repeated, None),
                field(
                    "nested",
                    6,
                    Type::Message,
                    Label::Optional,
                    Some(".test.Sample.Nested"),
                ),
                field(
                    "kind",
                    7,
                    Type::Enum,
                    Label::Optional,
                    Some(".test.Sample.Kind"),
                ),
            ],
            nested_type: vec![
                nested,
                DescriptorProto {
                    name: Some("LabelsEntry".into()),
                    field: vec![
                        field("key", 1, Type::String, Label::Optional, None),
                        field("value", 2, Type::String, Label::Optional, None),
                    ],
                    options: Some(prost_types::MessageOptions {
                        map_entry: Some(true),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
            enum_type: vec![prost_types::EnumDescriptorProto {
                name: Some("Kind".into()),
                value: vec![
                    prost_types::EnumValueDescriptorProto {
                        name: Some("KIND_UNSPECIFIED".into()),
                        number: Some(0),
                        ..Default::default()
                    },
                    prost_types::EnumValueDescriptorProto {
                        name: Some("KIND_ALPHA".into()),
                        number: Some(1),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        FileDescriptorSet {
            file: vec![FileDescriptorProto {
                name: Some("sample.proto".into()),
                package: Some("test".into()),
                message_type: vec![message],
                syntax: Some("proto3".into()),
                ..Default::default()
            }],
        }
        .encode_to_vec()
    }

    fn metadata() -> InputMetadata {
        InputMetadata {
            mime_type: Some("application/grpc".into()),
            body_layer_source: Some(BodyLayerSource::Identity),
            ..Default::default()
        }
    }

    fn grpc_frame(payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![0];
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(payload);
        frame
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn compressed_frame(payload: &[u8]) -> Vec<u8> {
        let compressed = gzip(payload);
        let mut frame = vec![1];
        frame.extend_from_slice(&(compressed.len() as u32).to_be_bytes());
        frame.extend_from_slice(&compressed);
        frame
    }

    #[derive(Default)]
    struct CountingRedactor {
        calls: Cell<usize>,
        late_calls: Cell<usize>,
    }

    impl ProjectionRedactor for CountingRedactor {
        fn redact_scalar(
            &self,
            _path: &str,
            field_name: &str,
            value: &str,
        ) -> (String, Vec<RedactionRecord>) {
            self.calls.set(self.calls.get() + 1);
            if field_name == "value" {
                self.late_calls.set(self.late_calls.get() + 1);
            }
            (value.to_string(), Vec::new())
        }
    }

    #[test]
    fn oversized_projection_stops_before_later_fields_and_marks_output_partial() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let mut payload = vec![0x12];
        prost::encoding::encode_varint(4096, &mut payload);
        payload.extend(std::iter::repeat_n(b'x', 4096));
        payload.extend_from_slice(b"\x32\x06\x0a\x04late");
        let body = grpc_frame(&payload);
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        request.output_budget_bytes = Some(256);
        let redactor = CountingRedactor::default();
        let result = decode_protobuf(&request, &redactor).unwrap();
        assert!(result.frames.is_empty());
        assert!(result.body_coverage.reasons.output_truncated);
        assert!(!result.body_coverage.complete);
        assert!(result.partial);
        assert!(result.body_coverage.decoded_data_frame_indexes.is_empty());
        assert_eq!(redactor.calls.get(), 1);
        assert_eq!(redactor.late_calls.get(), 0);

        // The same legal payload fits and decodes fully when the budget allows.
        request.output_budget_bytes = Some(64 * 1024);
        let redactor = CountingRedactor::default();
        let result = decode_protobuf(&request, &redactor).unwrap();
        assert_eq!(result.frames.len(), 1);
        let decoded = result.frames[0].decoded.as_ref().unwrap();
        assert_eq!(decoded["secret"].as_str().unwrap().len(), 4096);
        assert_eq!(decoded["nested"]["value"], "late");
        assert_eq!(redactor.calls.get(), 2);
        assert_eq!(redactor.late_calls.get(), 1);
        assert!(result.body_coverage.complete);
        assert!(!result.partial);
    }

    #[test]
    fn decoded_string_limit_rejects_the_frame_as_a_decode_limit() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let body = grpc_frame(b"\x12\x05hello");
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        request.projection_mode = ProjectionMode::Raw;
        request.limits.max_decoded_string_bytes = 4;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.frames.len(), 1);
        assert!(result.frames[0].decoded.is_none());
        assert_eq!(
            result.frames[0].error.as_ref().unwrap().code,
            ProtobufErrorCode::DecodeLimit
        );
        assert!(result.body_coverage.reasons.decode_limit);
        assert!(!result.body_coverage.complete);
        assert!(result.partial);
    }

    #[test]
    fn older_descriptor_marks_unknown_top_level_and_nested_fields_partial() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        // Known top-level id=150, known field 6 with a nested unknown field 42,
        // and a top-level unknown field 99.
        let payload = b"\x08\x96\x01\x32\x03\xd0\x02\x01\x98\x06\x07";
        let body = grpc_frame(payload);
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        let decoded = result.frames[0].decoded.as_ref().unwrap();
        assert_eq!(decoded["id"], "150");
        assert!(decoded.get("unknown99").is_none());
        assert!(result.body_coverage.reasons.unknown_fields);
        assert!(!result.body_coverage.complete);
        assert!(result.partial);
        let unknown_top = result
            .omitted_fields
            .iter()
            .find(|field| field.path == "$.#99")
            .expect("top-level unknown field evidence");
        assert_eq!(unknown_top.reason, "unknownField");
        assert_eq!(unknown_top.count, 1);
        let unknown_nested = result
            .omitted_fields
            .iter()
            .find(|field| field.path == "$.nested.#42")
            .expect("nested unknown field evidence");
        assert_eq!(unknown_nested.reason, "unknownField");
        assert_eq!(unknown_nested.count, 1);

        // Metadata mode skips value projection but must still retain coverage
        // evidence for schema drift.
        let mut metadata_request = DecodeRequest::new(
            Direction::Response,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        metadata_request.requested_message_type = Some("test.Sample");
        metadata_request.allow_unconfirmed_preview = true;
        metadata_request.projection_mode = ProjectionMode::Metadata;
        let metadata_result = decode_protobuf(&metadata_request, &SensitiveKeyRedactor).unwrap();
        assert!(metadata_result.frames[0].decoded.is_none());
        assert!(metadata_result.body_coverage.reasons.unknown_fields);
        assert!(metadata_result.partial);
        assert!(metadata_result
            .omitted_fields
            .iter()
            .any(|field| field.path == "$.#99" && field.reason == "unknownField"));
    }

    #[test]
    fn decodes_grpc_message_with_default_projection() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let payload =
            b"\x08\x96\x01\x12\x0bhunter2jwt!\x1a\x04abcd\x2a\x02\x01\x02\x32\x00\x38\x01";
        let body = grpc_frame(payload);
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        request.rpc_path = None;
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.resolution, TypeResolution::Candidate);
        assert_eq!(result.frames.len(), 1);
        let decoded = result.frames[0].decoded.as_ref().unwrap();
        assert_eq!(decoded["id"], "150");
        assert_eq!(decoded["secret"], "[REDACTED]");
        assert_eq!(decoded["payload"]["$type"], "bytes");
        assert_eq!(decoded["payload"]["length"], 4);
        assert!(result.body_coverage.complete);
        assert_eq!(
            result.termination.trust(),
            Some(crate::status::TerminationTrust::Absent)
        );
        assert!(!serde_json::to_string(&result).unwrap().contains("hunter2"));
        assert!(!serde_json::to_string(&result).unwrap().contains("YWJjZA=="));
    }

    #[test]
    fn raw_mode_exposes_base64_bytes_and_real_map_keys() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let mut map_entry = Vec::new();
        map_entry.extend_from_slice(b"\x0a\x04beta\x12\x06secret");
        let mut payload = Vec::new();
        payload.extend_from_slice(b"\x1a\x04abcd");
        payload.push(0x22);
        payload.push(map_entry.len() as u8);
        payload.extend_from_slice(&map_entry);
        let body = grpc_frame(&payload);
        let mut request = DecodeRequest::new(
            Direction::Request,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        request.projection_mode = ProjectionMode::Raw;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        let decoded = result.frames[0].decoded.as_ref().unwrap();
        assert_eq!(decoded["payload"], "YWJjZA==");
        assert_eq!(decoded["labels"]["beta"], "secret");
        assert!(matches!(result.termination, Termination::NotApplicable));
    }

    #[test]
    fn prescan_rejects_dense_packed_repeated_before_decode() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let message = descriptor.message("test.Sample").unwrap();
        let packed = vec![1u8; crate::limits::MAX_REPEATED_ELEMENTS + 1];
        let mut payload = vec![0x2a];
        prost::encoding::encode_varint(packed.len() as u64, &mut payload);
        payload.extend_from_slice(&packed);
        let error = prescan_message(&payload, &message, &DecodeLimits::default()).unwrap_err();
        assert_eq!(error.code, ProtobufErrorCode::DecodeLimit);
        let limits = DecodeLimits {
            max_wire_fields: 10,
            ..DecodeLimits::default()
        };
        let empty_msg = descriptor.message("test.Sample").unwrap();
        let mut dense = Vec::new();
        for index in 0..20u8 {
            dense.extend_from_slice(&[0x08, index]);
        }
        assert_eq!(
            prescan_message(&dense, &empty_msg, &limits)
                .unwrap_err()
                .code,
            ProtobufErrorCode::DecodeLimit
        );
    }

    #[test]
    fn body_unavailable_is_not_zero_frame_complete_coverage() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let mut request = DecodeRequest::new(
            Direction::Response,
            InputMetadata {
                mime_type: Some("application/grpc".into()),
                headers: vec![Header {
                    name: "grpc-status".into(),
                    value: "0".into(),
                }],
                ..Default::default()
            },
            None,
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        request.body_availability = BodyAvailability::BodyUnavailable;
        request.body_availability_reason = Some("captureBodyDropped".into());
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.body_availability, BodyAvailability::BodyUnavailable);
        assert!(!result.body_coverage.complete);
        assert!(result.body_coverage.reasons.body_unavailable);
        assert!(result.partial);
        assert_eq!(result.status.code, Some(0));
        assert_eq!(
            result.termination.trust(),
            Some(crate::status::TerminationTrust::Invalid)
        );
    }

    #[test]
    fn complete_request_and_raw_have_not_applicable_without_partial() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let payload = b"\x08\x01";
        let raw_message = InputMetadata {
            mime_type: Some("application/x-protobuf".into()),
            body_layer_source: Some(BodyLayerSource::Identity),
            ..Default::default()
        };
        let mut request = DecodeRequest::new(
            Direction::Response,
            raw_message,
            Some(payload),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.termination, Termination::NotApplicable);
        assert!(result.body_coverage.complete);
        assert!(!result.partial);
        assert_eq!(result.frames.len(), 1);
        assert_eq!(result.frames[0].index, 0);
    }

    #[test]
    fn gzip_frame_uses_bounded_decompression_and_bomb_hits_decode_limit() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let mut metadata = metadata();
        metadata.headers.push(Header {
            name: "grpc-encoding".into(),
            value: "gzip".into(),
        });
        let body = compressed_frame(b"\x08\x2a");
        let mut request = DecodeRequest::new(
            Direction::Request,
            metadata.clone(),
            Some(&body),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.frames[0].decoded.as_ref().unwrap()["id"], "42");
        assert!(result.body_coverage.complete);
        assert!(result.frames[0].compressed);

        // ~5 MiB of zeros compresses to a tiny gzip frame; the decoder must
        // stop at the 4 MiB per-frame budget instead of expanding it.
        let bomb_payload = vec![0u8; 5 * 1024 * 1024];
        let bomb_body = compressed_frame(&bomb_payload);
        assert!(bomb_body.len() < crate::limits::MAX_FRAME_BYTES);
        let mut request = DecodeRequest::new(
            Direction::Request,
            metadata,
            Some(&bomb_body),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(
            result.frames[0].error.as_ref().unwrap().code,
            ProtobufErrorCode::DecompressLimit
        );
        assert!(result.body_coverage.reasons.decode_limit);
        assert!(!result.body_coverage.complete);
        assert!(result.partial);
    }

    #[test]
    fn grpc_web_text_streams_frames_across_padded_base64_chunks() {
        use base64::Engine;
        let frame1 = grpc_frame(b"\x08\x01");
        let frame2 = [grpc_frame(b"\x08\x02"), {
            let mut trailer = vec![0x80];
            let payload = b"grpc-status: 0\r\n";
            trailer.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            trailer.extend_from_slice(payload);
            trailer
        }]
        .concat();
        let encoded = format!(
            "{} \r\n\n{}",
            base64::engine::general_purpose::STANDARD.encode(&frame1),
            base64::engine::general_purpose::STANDARD.encode(&frame2),
        );
        let metadata = InputMetadata {
            mime_type: Some("application/grpc-web-text+proto".into()),
            body_layer_source: Some(BodyLayerSource::Identity),
            ..Default::default()
        };
        let parsed =
            parse_framing(encoded.as_bytes(), &metadata, &DecodeLimits::default()).unwrap();
        assert_eq!(parsed.kind, FramingKind::GrpcWebText);
        assert_eq!(parsed.frames.len(), 3);
        assert_eq!(parsed.frames[0].payload, b"\x08\x01");
        assert_eq!(parsed.frames[1].payload, b"\x08\x02");
        assert_eq!(parsed.frames[2].kind, FrameKind::Trailer);
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata,
            Some(encoded.as_bytes()),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.frames.len(), 3);
        assert_eq!(result.frames[1].index, 1);
        assert!(result.frames[2].decoded.is_none());
        assert_eq!(result.frames[2].index, 2);
        assert_eq!(
            result.termination.trust(),
            Some(crate::status::TerminationTrust::Valid)
        );
        assert_eq!(result.framing.unwrap().offset_basis, "decoded");
    }

    #[test]
    fn grpc_web_trailer_must_be_last_and_corrupt_trailer_is_not_success() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let data = grpc_frame(b"\x08\x01");
        let mut trailer = vec![0x80];
        let trailer_bytes = b"grpc-status: 0\r\n";
        trailer.extend_from_slice(&(trailer_bytes.len() as u32).to_be_bytes());
        trailer.extend_from_slice(trailer_bytes);
        let metadata = InputMetadata {
            mime_type: Some("application/grpc-web+proto".into()),
            body_layer_source: Some(BodyLayerSource::Identity),
            ..Default::default()
        };
        let valid = [data.clone(), trailer.clone()].concat();
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata.clone(),
            Some(&valid),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(
            result.termination.trust(),
            Some(crate::status::TerminationTrust::Valid)
        );

        let bad_order = [trailer.clone(), data.clone()].concat();
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata.clone(),
            Some(&bad_order),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(
            result.termination.trust(),
            Some(crate::status::TerminationTrust::Invalid)
        );
        assert!(matches!(
            result.termination,
            Termination::ResponseRpc { reason: Some(ref reason), .. } if reason == "dataAfterTrailer"
        ));
        // Data coverage is still complete; termination invalidity is separate.
        assert!(result.body_coverage.complete);
        assert!(!result.partial);

        let corrupt_tail = [data.clone(), vec![0x80, 0, 0, 0, 100, b'x']].concat();
        let mut metadata_with_header = metadata;
        metadata_with_header.headers.push(Header {
            name: "grpc-status".into(),
            value: "0".into(),
        });
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata_with_header,
            Some(&corrupt_tail),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.status.state, crate::status::StatusState::Invalid);
        assert_eq!(result.status.code, Some(0));
        assert_eq!(
            result.termination.trust(),
            Some(crate::status::TerminationTrust::Invalid)
        );
        // The broken trailer frame keeps its position and error.
        assert_eq!(result.frames.len(), 2);
        assert_eq!(result.frames[1].index, 1);
        assert!(result.frames[1].error.is_some());
    }

    #[test]
    fn outer_http_layer_unresolved_preserves_status_but_is_not_valid() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let metadata = InputMetadata {
            mime_type: Some("application/grpc".into()),
            headers: vec![
                Header {
                    name: "content-encoding".into(),
                    value: "gzip".into(),
                },
                Header {
                    name: "grpc-status".into(),
                    value: "5".into(),
                },
                Header {
                    name: "grpc-message".into(),
                    value: "not%20found".into(),
                },
            ],
            body_layer_source: Some(BodyLayerSource::Unknown),
            ..Default::default()
        };
        let body = b"opaque bytes that must not be decompressed again";
        let mut request =
            DecodeRequest::new(Direction::Response, metadata, Some(body), Some(&descriptor));
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.body_availability, BodyAvailability::Present);
        assert!(result.frames.is_empty());
        assert_eq!(result.status.code, Some(5));
        assert_eq!(result.status.message.as_deref(), Some("not found"));
        assert_eq!(result.status.source.as_deref(), Some("httpHeader"));
        assert_eq!(
            result.termination.trust(),
            Some(crate::status::TerminationTrust::Invalid)
        );
        assert!(matches!(
            result.termination,
            Termination::ResponseRpc { reason: Some(ref reason), .. } if reason == "httpLayerUnresolved"
        ));
        assert!(result.body_coverage.reasons.http_layer_unresolved);
        assert!(!result.body_coverage.complete);
        assert!(result.partial);
    }

    #[test]
    fn complete_response_without_status_has_full_coverage_but_absent_termination() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let body = grpc_frame(b"\x08\x01");
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert!(result.body_coverage.complete);
        assert!(!result.partial);
        assert_eq!(
            result.termination.trust(),
            Some(crate::status::TerminationTrust::Absent)
        );
        assert_eq!(result.status.state, crate::status::StatusState::Absent);
    }

    #[test]
    fn output_budget_stops_before_oversized_frames_and_marks_partial() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let body = [grpc_frame(b"\x08\x01"), grpc_frame(b"\x08\x02")].concat();
        let mut request = DecodeRequest::new(
            Direction::Request,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        request.requested_message_type = Some("test.Sample");
        request.allow_unconfirmed_preview = true;
        request.output_budget_bytes = Some(80);
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert!(result.frames.is_empty());
        assert!(result.body_coverage.reasons.output_truncated);
        assert!(!result.body_coverage.complete);
        assert!(result.partial);
        assert!(result.body_coverage.decoded_data_frame_indexes.is_empty());
    }

    #[test]
    fn unconfirmed_resolution_is_rejected_unless_preview_is_requested() {
        let descriptor = ParsedDescriptorSet::parse(&descriptor_set_bytes()).unwrap();
        let body = grpc_frame(b"\x08\x01");
        let mut request = DecodeRequest::new(
            Direction::Response,
            metadata(),
            Some(&body),
            Some(&descriptor),
        );
        request.rpc_path = Some("/test.EchoService/Unary");
        request.requested_message_type = Some("test.Sample");
        let error = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap_err();
        assert_eq!(error.code, ProtobufErrorCode::TypeUnconfirmed);
        request.allow_unconfirmed_preview = true;
        let result = decode_protobuf(&request, &SensitiveKeyRedactor).unwrap();
        assert_eq!(result.resolution, TypeResolution::Candidate);
        assert_eq!(result.selection.unwrap().source, None);
    }
}
