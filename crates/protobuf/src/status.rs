use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::error::{ProtobufError, ProtobufErrorCode};
use crate::framing::{FrameKind, FramingKind, Header, InputMetadata, RawFrame};

/// gRPC binary metadata accepts both padded and unpadded standard Base64.
const GRPC_BINARY_BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Request,
    Response,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatusState {
    Ok,
    Error,
    Absent,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcStatus {
    pub state: StatusState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details_bin: Option<String>,
    #[serde(default)]
    pub details_present: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details_length: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl GrpcStatus {
    pub fn absent() -> Self {
        Self {
            state: StatusState::Absent,
            code: None,
            name: None,
            message: None,
            raw_message: None,
            details_bin: None,
            details_present: false,
            details_length: None,
            source: None,
            reason: None,
        }
    }

    pub fn invalid(code: Option<i32>, source: Option<String>, reason: impl Into<String>) -> Self {
        let mut status = Self::absent();
        status.state = StatusState::Invalid;
        status.code = code;
        status.name = code.map(grpc_code_name).map(str::to_string);
        status.source = source;
        status.reason = Some(reason.into());
        status
    }

    pub fn from_code(code: i32, source: impl Into<String>) -> Self {
        let mut status = Self::absent();
        status.code = Some(code);
        status.name = Some(grpc_code_name(code).to_string());
        status.state = if code == 0 {
            StatusState::Ok
        } else {
            StatusState::Error
        };
        status.source = Some(source.into());
        status
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminationTrust {
    Valid,
    Absent,
    Invalid,
    Conflicting,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "applicability", rename_all = "camelCase")]
pub enum Termination {
    NotApplicable,
    ResponseRpc {
        trust: TerminationTrust,
        #[serde(skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<i32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

impl Termination {
    pub fn response(trust: TerminationTrust, status: &GrpcStatus, reason: Option<String>) -> Self {
        Self::ResponseRpc {
            trust,
            source: status.source.clone(),
            code: status.code,
            reason,
        }
    }

    pub fn trust(&self) -> Option<TerminationTrust> {
        match self {
            Self::NotApplicable => None,
            Self::ResponseRpc { trust, .. } => Some(*trust),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct HeaderStatus {
    code: Option<i32>,
    name: Option<String>,
    message: Option<String>,
    raw_message: Option<String>,
    details_bin: Option<String>,
    details_len: Option<usize>,
    invalid_reason: Option<String>,
    duplicate_conflict: bool,
}

fn grpc_code_name(code: i32) -> &'static str {
    match code {
        0 => "OK",
        1 => "CANCELLED",
        2 => "UNKNOWN",
        3 => "INVALID_ARGUMENT",
        4 => "DEADLINE_EXCEEDED",
        5 => "NOT_FOUND",
        6 => "ALREADY_EXISTS",
        7 => "PERMISSION_DENIED",
        8 => "RESOURCE_EXHAUSTED",
        9 => "FAILED_PRECONDITION",
        10 => "ABORTED",
        11 => "OUT_OF_RANGE",
        12 => "UNIMPLEMENTED",
        13 => "INTERNAL",
        14 => "UNAVAILABLE",
        15 => "DATA_LOSS",
        _ => "UNKNOWN_CODE",
    }
}

pub fn percent_decode_grpc_message(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            output.push((high << 4) | low);
            index += 3;
            continue;
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn header_status(headers: &[Header]) -> HeaderStatus {
    let mut parsed = HeaderStatus::default();
    let mut seen_code: Option<i32> = None;
    let mut details_bytes: Option<Vec<u8>> = None;
    let mut details_invalid = false;
    for header in headers {
        if header.name.eq_ignore_ascii_case("grpc-status") {
            let raw = header.value.trim();
            match raw.parse::<i32>() {
                Ok(code) => {
                    if let Some(previous) = seen_code
                        && previous != code
                    {
                        parsed.duplicate_conflict = true;
                        parsed.invalid_reason = Some("conflictingGrpcStatus".to_string());
                    }
                    seen_code = Some(code);
                    parsed.code = Some(code);
                    parsed.name = Some(grpc_code_name(code).to_string());
                }
                Err(_) => {
                    parsed.invalid_reason = Some("invalidGrpcStatus".to_string());
                    parsed.code = None;
                }
            }
        } else if header.name.eq_ignore_ascii_case("grpc-message") {
            parsed.raw_message = Some(header.value.clone());
            parsed.message = Some(percent_decode_grpc_message(&header.value));
        } else if header.name.eq_ignore_ascii_case("grpc-status-details-bin") {
            if details_invalid {
                continue;
            }
            let mut decoded = Vec::new();
            let mut failed = false;
            // Repeated header lines may be joined with commas by HTTP layers.
            // Split before Base64 decoding, as required for binary metadata;
            // status-details is one payload, so decoded chunks are concatenated.
            for part in header.value.split(',') {
                match GRPC_BINARY_BASE64.decode(part.trim()) {
                    Ok(bytes) => decoded.extend_from_slice(&bytes),
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                details_invalid = true;
                details_bytes = None;
                parsed.details_len = Some(0);
                parsed.details_bin = None;
                parsed.invalid_reason = Some("invalidGrpcStatusDetails".to_string());
            } else {
                details_bytes
                    .get_or_insert_with(Vec::new)
                    .extend_from_slice(&decoded);
            }
        }
    }
    if let Some(bytes) = details_bytes {
        parsed.details_len = Some(bytes.len());
        parsed.details_bin = Some(base64::engine::general_purpose::STANDARD.encode(bytes));
    }
    parsed
}

fn status_from_evidence(evidence: &HeaderStatus, source: &str) -> GrpcStatus {
    let Some(code) = evidence.code else {
        let reason = evidence
            .invalid_reason
            .clone()
            .unwrap_or_else(|| "missingGrpcStatus".to_string());
        return GrpcStatus::invalid(None, Some(source.to_string()), reason);
    };
    let mut status = GrpcStatus::from_code(code, source);
    status.message = evidence.message.clone();
    status.raw_message = evidence.raw_message.clone();
    status.details_present = evidence.details_bin.is_some();
    status.details_length = evidence.details_len;
    status.details_bin = evidence.details_bin.clone();
    if let Some(reason) = &evidence.invalid_reason {
        status.state = StatusState::Invalid;
        status.reason = Some(reason.clone());
    }
    status
}

/// Parse an HTTP/1 style header block from a gRPC-Web trailer frame or a
/// trailers-only text capture. Rejects malformed lines instead of silently
/// dropping them.
pub fn parse_header_block(bytes: &[u8]) -> Result<Vec<Header>, ProtobufError> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        ProtobufError::new(
            ProtobufErrorCode::InvalidFrame,
            "Trailer frame is not valid UTF-8 HTTP header text.",
        )
    })?;
    let mut headers = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(ProtobufError::new(
                ProtobufErrorCode::InvalidFrame,
                format!("Malformed trailer header line '{line}'."),
            ));
        };
        let name = name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(ProtobufError::new(
                ProtobufErrorCode::InvalidFrame,
                "Trailer header name is empty or contains control characters.",
            ));
        }
        headers.push(Header {
            name: name.to_string(),
            value: value.trim().to_string(),
        });
    }
    Ok(headers)
}

pub(crate) struct StatusFrameEvidence {
    pub index: usize,
    pub block: Result<Vec<Header>, ProtobufError>,
    pub compressed_failed: bool,
}

pub(crate) struct StatusEvaluationInput<'a> {
    pub direction: Direction,
    pub framing: FramingKind,
    pub metadata: &'a InputMetadata,
    pub frames: &'a [RawFrame],
    pub trailer_frames: &'a [StatusFrameEvidence],
    pub outer_layer_unresolved: bool,
    pub body_unavailable: bool,
    pub provably_empty: bool,
}

pub(crate) fn evaluate_termination(input: StatusEvaluationInput<'_>) -> (GrpcStatus, Termination) {
    let is_rpc = input.framing != FramingKind::RawProtobuf;
    if input.direction == Direction::Request || !is_rpc {
        return (GrpcStatus::absent(), Termination::NotApplicable);
    }

    let header = header_status(&input.metadata.headers);
    let header_status_value = if header.code.is_some() || header.invalid_reason.is_some() {
        Some(status_from_evidence(&header, "httpHeader"))
    } else {
        None
    };

    if input.outer_layer_unresolved {
        let status = header_status_value.unwrap_or_else(|| {
            GrpcStatus::invalid(None, Some("httpHeader".into()), "httpLayerUnresolved")
        });
        return (
            status.clone(),
            Termination::response(
                TerminationTrust::Invalid,
                &status,
                Some("httpLayerUnresolved".into()),
            ),
        );
    }
    if input.body_unavailable {
        let status = header_status_value.unwrap_or_else(|| {
            GrpcStatus::invalid(None, Some("httpHeader".into()), "bodyUnavailable")
        });
        return (
            status.clone(),
            Termination::response(
                TerminationTrust::Invalid,
                &status,
                Some("bodyUnavailable".into()),
            ),
        );
    }

    let data_frames = input
        .frames
        .iter()
        .filter(|frame| frame.kind == FrameKind::Data)
        .count();

    match input.framing {
        FramingKind::Grpc => {
            let trailer_headers = header_status(&input.metadata.trailers);
            let has_trailer_status =
                trailer_headers.code.is_some() || trailer_headers.invalid_reason.is_some();
            if has_trailer_status {
                if let Some(reason) = &trailer_headers.invalid_reason {
                    let status = status_from_evidence(&trailer_headers, "httpTrailer");
                    let trust = if trailer_headers.duplicate_conflict {
                        TerminationTrust::Conflicting
                    } else {
                        TerminationTrust::Invalid
                    };
                    return (
                        status.clone(),
                        Termination::response(trust, &status, Some(reason.clone())),
                    );
                }
                let trailer_status = status_from_evidence(&trailer_headers, "httpTrailer");
                if let Some(reason) = &header.invalid_reason {
                    return (
                        trailer_status.clone(),
                        Termination::response(
                            TerminationTrust::Invalid,
                            &trailer_status,
                            Some(reason.clone()),
                        ),
                    );
                }
                if let Some(header_code) = header.code {
                    if header_code != trailer_headers.code.unwrap_or(header_code) {
                        let mut status = trailer_status.clone();
                        status.reason = Some("conflictingGrpcStatus".into());
                        return (
                            status,
                            Termination::response(
                                TerminationTrust::Conflicting,
                                &trailer_status,
                                Some("conflictingGrpcStatus".into()),
                            ),
                        );
                    }
                    if data_frames > 0 {
                        let mut status = trailer_status.clone();
                        status.reason = Some("headerStatusWithBody".into());
                        return (
                            status.clone(),
                            Termination::response(
                                TerminationTrust::Invalid,
                                &status,
                                Some("headerStatusWithBody".into()),
                            ),
                        );
                    }
                }
                return (
                    trailer_status.clone(),
                    Termination::response(TerminationTrust::Valid, &trailer_status, None),
                );
            }
            if data_frames > 0 {
                if header_status_value.is_some() {
                    let status = header_status_value.clone().unwrap();
                    return (
                        status.clone(),
                        Termination::response(
                            TerminationTrust::Invalid,
                            &status,
                            Some("headerStatusWithBody".into()),
                        ),
                    );
                }
                return (
                    GrpcStatus::absent(),
                    Termination::response(
                        TerminationTrust::Absent,
                        &GrpcStatus::absent(),
                        Some("missingTrailerStatus".into()),
                    ),
                );
            }
            if input.provably_empty {
                if let Some(status) = header_status_value {
                    let mut status = status;
                    status.source = Some("httpHeaderTrailersOnly".into());
                    let trust = if status.state == StatusState::Invalid {
                        if header.duplicate_conflict {
                            TerminationTrust::Conflicting
                        } else {
                            TerminationTrust::Invalid
                        }
                    } else {
                        TerminationTrust::Valid
                    };
                    return (
                        status.clone(),
                        Termination::response(trust, &status, status.reason.clone()),
                    );
                }
                return (
                    GrpcStatus::absent(),
                    Termination::response(
                        TerminationTrust::Absent,
                        &GrpcStatus::absent(),
                        Some("missingTrailersOnlyStatus".into()),
                    ),
                );
            }
            if let Some(status) = header_status_value {
                return (
                    status.clone(),
                    Termination::response(
                        TerminationTrust::Invalid,
                        &status,
                        Some("trailersOnlyUnverified".into()),
                    ),
                );
            }
            (
                GrpcStatus::absent(),
                Termination::response(
                    TerminationTrust::Absent,
                    &GrpcStatus::absent(),
                    Some("missingTrailerStatus".into()),
                ),
            )
        }
        FramingKind::GrpcWebBinary | FramingKind::GrpcWebText => {
            if input.trailer_frames.len() > 1 {
                let last = input.trailer_frames.last().unwrap();
                let status = trailer_evidence_status(last);
                return (
                    status.clone(),
                    Termination::response(
                        TerminationTrust::Invalid,
                        &status,
                        Some("multipleTrailerFrames".into()),
                    ),
                );
            }
            let Some(trailer) = input.trailer_frames.first() else {
                if data_frames > 0 {
                    if let Some(status) = header_status_value {
                        return (
                            status.clone(),
                            Termination::response(
                                TerminationTrust::Invalid,
                                &status,
                                Some("headerStatusWithBody".into()),
                            ),
                        );
                    }
                    return (
                        GrpcStatus::absent(),
                        Termination::response(
                            TerminationTrust::Absent,
                            &GrpcStatus::absent(),
                            Some("missingGrpcWebTrailerFrame".into()),
                        ),
                    );
                }
                if input.provably_empty {
                    if let Some(status) = header_status_value {
                        let mut status = status;
                        status.source = Some("httpHeaderTrailersOnly".into());
                        let trust = if status.state == StatusState::Invalid {
                            if header.duplicate_conflict {
                                TerminationTrust::Conflicting
                            } else {
                                TerminationTrust::Invalid
                            }
                        } else {
                            TerminationTrust::Valid
                        };
                        return (
                            status.clone(),
                            Termination::response(trust, &status, status.reason.clone()),
                        );
                    }
                    return (
                        GrpcStatus::absent(),
                        Termination::response(
                            TerminationTrust::Absent,
                            &GrpcStatus::absent(),
                            Some("missingTrailersOnlyStatus".into()),
                        ),
                    );
                }
                if let Some(status) = header_status_value {
                    return (
                        status.clone(),
                        Termination::response(
                            TerminationTrust::Invalid,
                            &status,
                            Some("trailersOnlyUnverified".into()),
                        ),
                    );
                }
                return (
                    GrpcStatus::absent(),
                    Termination::response(
                        TerminationTrust::Absent,
                        &GrpcStatus::absent(),
                        Some("missingGrpcWebTrailerFrame".into()),
                    ),
                );
            };

            let trailer_is_last = input.frames.last().map(|f| f.index) == Some(trailer.index);
            if trailer.compressed_failed {
                let status = GrpcStatus::invalid(
                    header_status_value.as_ref().and_then(|s| s.code),
                    Some(
                        if header_status_value.is_some() {
                            "httpHeader"
                        } else {
                            "grpcWebTrailerFrame"
                        }
                        .into(),
                    ),
                    "trailerDecompressionFailed",
                );
                return (
                    status.clone(),
                    Termination::response(
                        TerminationTrust::Invalid,
                        &status,
                        Some("trailerDecompressionFailed".into()),
                    ),
                );
            }
            let status = match &trailer.block {
                Ok(headers) => {
                    let evidence = header_status(headers);
                    if evidence.code.is_none() && evidence.invalid_reason.is_none() {
                        GrpcStatus::invalid(
                            None,
                            Some("grpcWebTrailerFrame".into()),
                            "missingGrpcStatusInTrailerFrame",
                        )
                    } else {
                        status_from_evidence(&evidence, "grpcWebTrailerFrame")
                    }
                }
                Err(_) => GrpcStatus::invalid(
                    header_status_value.as_ref().and_then(|s| s.code),
                    Some(
                        if header_status_value.is_some() {
                            "httpHeader"
                        } else {
                            "grpcWebTrailerFrame"
                        }
                        .into(),
                    ),
                    "invalidTrailerFrame",
                ),
            };

            if !trailer_is_last {
                return (
                    status.clone(),
                    Termination::response(
                        TerminationTrust::Invalid,
                        &status,
                        Some("dataAfterTrailer".into()),
                    ),
                );
            }
            if trailer.block.is_err() {
                return (
                    status.clone(),
                    Termination::response(
                        TerminationTrust::Invalid,
                        &status,
                        Some("invalidTrailerFrame".into()),
                    ),
                );
            }
            if status.state == StatusState::Absent {
                return (
                    status.clone(),
                    Termination::response(
                        TerminationTrust::Invalid,
                        &status,
                        Some("missingGrpcStatusInTrailerFrame".into()),
                    ),
                );
            }
            if status.state == StatusState::Invalid {
                return (
                    status.clone(),
                    Termination::response(
                        TerminationTrust::Invalid,
                        &status,
                        status.reason.clone(),
                    ),
                );
            }
            if let Some(header_code) = header.code {
                if let Some(trailer_code) = status.code
                    && header_code != trailer_code
                {
                    let mut conflict = status.clone();
                    conflict.reason = Some("conflictingGrpcStatus".into());
                    return (
                        conflict,
                        Termination::response(
                            TerminationTrust::Conflicting,
                            &status,
                            Some("conflictingGrpcStatus".into()),
                        ),
                    );
                }
                if header_code == 0 && status.code != Some(0) {
                    let mut conflict = status.clone();
                    conflict.reason = Some("conflictingGrpcStatus".into());
                    return (
                        conflict,
                        Termination::response(
                            TerminationTrust::Conflicting,
                            &status,
                            Some("conflictingGrpcStatus".into()),
                        ),
                    );
                }
            }
            (
                status.clone(),
                Termination::response(TerminationTrust::Valid, &status, None),
            )
        }
        FramingKind::RawProtobuf => (GrpcStatus::absent(), Termination::NotApplicable),
    }
}

fn decode_trailer_frame(
    frame: &RawFrame,
    grpc_encoding: &str,
    limits: &crate::limits::DecodeLimits,
    used: &mut usize,
) -> Result<Vec<Header>, ProtobufError> {
    let bytes = if frame.compressed {
        crate::framing::decompress_frame(&frame.payload, grpc_encoding, limits, used)?
    } else {
        frame.payload.clone()
    };
    parse_header_block(&bytes)
}

pub(crate) fn prepare_trailer_frame(
    frame: &RawFrame,
    grpc_encoding: &str,
    limits: &crate::limits::DecodeLimits,
    used: &mut usize,
) -> StatusFrameEvidence {
    let block = decode_trailer_frame(frame, grpc_encoding, limits, used);
    let compressed_failed = frame.compressed
        && block.as_ref().is_err_and(|error| {
            matches!(
                error.code,
                ProtobufErrorCode::DecodeFailed
                    | ProtobufErrorCode::DecompressLimit
                    | ProtobufErrorCode::UnsupportedEncoding
            )
        });
    StatusFrameEvidence {
        index: frame.index,
        block,
        compressed_failed,
    }
}

fn trailer_evidence_status(evidence: &StatusFrameEvidence) -> GrpcStatus {
    match &evidence.block {
        Ok(headers) => status_from_evidence(&header_status(headers), "grpcWebTrailerFrame"),
        Err(_) => GrpcStatus::invalid(
            None,
            Some("grpcWebTrailerFrame".into()),
            "invalidTrailerFrame",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::framing::{FrameKind, FramingKind, InputMetadata};
    use crate::limits::DecodeLimits;

    fn input(
        direction: Direction,
        framing: FramingKind,
        headers: Vec<Header>,
        trailers: Vec<Header>,
        provably_empty: bool,
        frames: &[RawFrame],
    ) -> (GrpcStatus, Termination) {
        let metadata = InputMetadata {
            headers,
            trailers,
            ..Default::default()
        };
        evaluate_termination(StatusEvaluationInput {
            direction,
            framing,
            metadata: &metadata,
            frames,
            trailer_frames: &[],
            outer_layer_unresolved: false,
            body_unavailable: false,
            provably_empty,
        })
    }

    fn header(name: &str, value: &str) -> Header {
        Header {
            name: name.into(),
            value: value.into(),
        }
    }
    fn data_frame() -> RawFrame {
        RawFrame {
            index: 0,
            kind: FrameKind::Data,
            offset: 0,
            length: 1,
            compressed: false,
            payload: vec![0],
            error: None,
        }
    }

    #[test]
    fn trailers_only_header_nonzero_is_a_trusted_rpc_error() {
        let (status, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![
                header("grpc-status", "5"),
                header("grpc-message", "not%20found"),
            ],
            vec![],
            true,
            &[],
        );
        assert_eq!(status.code, Some(5));
        assert_eq!(status.message.as_deref(), Some("not found"));
        assert_eq!(termination.trust(), Some(TerminationTrust::Valid));
        assert!(matches!(
            termination,
            Termination::ResponseRpc { code: Some(5), .. }
        ));
    }

    #[test]
    fn header_status_with_body_or_conflicting_trailers_is_not_success() {
        let frames = vec![data_frame()];
        let (_, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![header("grpc-status", "0")],
            vec![],
            false,
            &frames,
        );
        assert_eq!(termination.trust(), Some(TerminationTrust::Invalid));
        let (status, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![header("grpc-status", "0")],
            vec![header("grpc-status", "0")],
            false,
            &frames,
        );
        assert_eq!(status.code, Some(0));
        assert_eq!(termination.trust(), Some(TerminationTrust::Invalid));
        assert_eq!(
            termination_reason(&termination).as_deref(),
            Some("headerStatusWithBody")
        );
        let (_, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![header("grpc-status", "0")],
            vec![header("grpc-status", "1")],
            false,
            &frames,
        );
        assert_eq!(termination.trust(), Some(TerminationTrust::Conflicting));
        assert_eq!(
            termination_reason(&termination).as_deref(),
            Some("conflictingGrpcStatus")
        );
    }

    #[test]
    fn grpc_status_details_accepts_padded_unpadded_and_comma_joined_base64() {
        let details = b"serialized status details";
        let padded = base64::engine::general_purpose::STANDARD.encode(details);
        let unpadded = base64::engine::general_purpose::STANDARD_NO_PAD.encode(details);
        let (status, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![],
            vec![
                header("grpc-status", "5"),
                header("grpc-status-details-bin", &unpadded),
            ],
            false,
            &[],
        );
        assert_eq!(status.details_bin.as_deref(), Some(padded.as_str()));
        assert_eq!(status.details_length, Some(details.len()));
        assert_eq!(termination.trust(), Some(TerminationTrust::Valid));

        let split = details.len() / 2;
        let left = base64::engine::general_purpose::STANDARD_NO_PAD.encode(&details[..split]);
        let right = base64::engine::general_purpose::STANDARD.encode(&details[split..]);
        let merged = format!("{left}, {right}");
        let (status, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![],
            vec![
                header("grpc-status", "5"),
                header("grpc-status-details-bin", &merged),
            ],
            false,
            &[],
        );
        assert_eq!(status.details_bin.as_deref(), Some(padded.as_str()));
        assert_eq!(termination.trust(), Some(TerminationTrust::Valid));

        let (status, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![],
            vec![
                header("grpc-status", "5"),
                header("grpc-status-details-bin", &left),
                header("grpc-status-details-bin", &right),
            ],
            false,
            &[],
        );
        assert_eq!(status.details_bin.as_deref(), Some(padded.as_str()));
        assert_eq!(termination.trust(), Some(TerminationTrust::Valid));

        let (status, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![],
            vec![
                header("grpc-status", "5"),
                header("grpc-status-details-bin", "not!base64"),
            ],
            false,
            &[],
        );
        assert_eq!(status.state, StatusState::Invalid);
        assert_eq!(status.reason.as_deref(), Some("invalidGrpcStatusDetails"));
        assert_eq!(status.details_length, Some(0));
        assert_eq!(termination.trust(), Some(TerminationTrust::Invalid));
    }

    #[test]
    fn unverified_empty_body_does_not_trust_trailers_only_header() {
        let (status, termination) = input(
            Direction::Response,
            FramingKind::Grpc,
            vec![header("grpc-status", "0")],
            vec![],
            false,
            &[],
        );
        assert_eq!(status.code, Some(0));
        assert!(matches!(
            termination,
            Termination::ResponseRpc {
                trust: TerminationTrust::Invalid,
                code: Some(0),
                ..
            }
        ));
    }

    #[test]
    fn requests_and_raw_protobuf_are_not_applicable_without_trust() {
        let (_, termination) = input(
            Direction::Request,
            FramingKind::Grpc,
            vec![header("grpc-status", "0")],
            vec![],
            false,
            &[],
        );
        assert_eq!(termination, Termination::NotApplicable);
        let (_, termination) = input(
            Direction::Response,
            FramingKind::RawProtobuf,
            vec![],
            vec![],
            false,
            &[],
        );
        assert_eq!(termination, Termination::NotApplicable);
    }

    #[test]
    fn grpc_web_trailer_after_data_is_valid_but_data_after_trailer_is_invalid() {
        let metadata = InputMetadata::default();
        let frames = vec![
            RawFrame {
                index: 0,
                kind: FrameKind::Data,
                offset: 0,
                length: 1,
                compressed: false,
                payload: vec![0],
                error: None,
            },
            RawFrame {
                index: 1,
                kind: FrameKind::Trailer,
                offset: 6,
                length: 15,
                compressed: false,
                payload: b"grpc-status: 0".to_vec(),
                error: None,
            },
        ];
        let trailer = RawFrame {
            index: 1,
            kind: FrameKind::Trailer,
            offset: 6,
            length: 15,
            compressed: false,
            payload: b"grpc-status: 0".to_vec(),
            error: None,
        };
        let mut used = 0;
        let evidence =
            prepare_trailer_frame(&trailer, "identity", &DecodeLimits::default(), &mut used);
        let (_, termination) = evaluate_termination(StatusEvaluationInput {
            direction: Direction::Response,
            framing: FramingKind::GrpcWebBinary,
            metadata: &metadata,
            frames: &frames,
            trailer_frames: std::slice::from_ref(&evidence),
            outer_layer_unresolved: false,
            body_unavailable: false,
            provably_empty: false,
        });
        assert_eq!(termination.trust(), Some(TerminationTrust::Valid));

        let bad_frames = vec![
            frames[1].clone(),
            RawFrame {
                index: 2,
                kind: FrameKind::Data,
                offset: 26,
                length: 1,
                compressed: false,
                payload: vec![1],
                error: None,
            },
        ];
        let bad_trailer = RawFrame {
            index: 1,
            kind: FrameKind::Trailer,
            offset: 6,
            length: 15,
            compressed: false,
            payload: b"grpc-status: 0".to_vec(),
            error: None,
        };
        let evidence = prepare_trailer_frame(
            &bad_trailer,
            "identity",
            &DecodeLimits::default(),
            &mut used,
        );
        let (_, termination) = evaluate_termination(StatusEvaluationInput {
            direction: Direction::Response,
            framing: FramingKind::GrpcWebBinary,
            metadata: &metadata,
            frames: &bad_frames,
            trailer_frames: std::slice::from_ref(&evidence),
            outer_layer_unresolved: false,
            body_unavailable: false,
            provably_empty: false,
        });
        assert_eq!(termination.trust(), Some(TerminationTrust::Invalid));
        assert_eq!(
            termination_reason(&termination).as_deref(),
            Some("dataAfterTrailer")
        );
    }

    fn termination_reason(termination: &Termination) -> Option<String> {
        match termination {
            Termination::ResponseRpc { reason, .. } => reason.clone(),
            _ => None,
        }
    }
}
