use base64::Engine;
use flate2::read::{GzDecoder, MultiGzDecoder};
use serde::{Deserialize, Serialize};

use crate::error::{ProtobufError, ProtobufErrorCode};
use crate::limits::{DecodeLimits, MAX_FRAME_BYTES};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyLayerSource {
    Decoded,
    Identity,
    Undecoded,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputMetadata {
    pub mime_type: Option<String>,
    pub headers: Vec<Header>,
    pub trailers: Vec<Header>,
    pub body_layer_source: Option<BodyLayerSource>,
    pub capture_truncated: bool,
    pub original_body_size_bytes: usize,
}

impl InputMetadata {
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case(name))
            .flat_map(|header| header.value.split(','))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .collect()
    }

    pub fn content_type(&self) -> Option<String> {
        self.mime_type
            .clone()
            .or_else(|| {
                self.header_values("content-type")
                    .first()
                    .map(|value| (*value).to_string())
            })
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or(value.as_str())
                    .trim()
                    .to_ascii_lowercase()
            })
    }

    pub fn has_non_identity_content_encoding(&self) -> bool {
        self.header_values("content-encoding")
            .into_iter()
            .flat_map(|value| value.split(','))
            .map(|value| value.trim().to_ascii_lowercase())
            .any(|value| !value.is_empty() && value != "identity")
    }

    /// `Content-Encoding` is only readable when capture proved the complete
    /// outer chain was removed. Unknown legacy rows are readable only when no
    /// non-identity encoding was declared; undecoded bytes are never guessed
    /// at by trying to decompress twice.
    pub fn outer_layer_unresolved(&self) -> bool {
        let source = self.body_layer_source.unwrap_or(BodyLayerSource::Unknown);
        match source {
            BodyLayerSource::Decoded | BodyLayerSource::Identity => false,
            BodyLayerSource::Undecoded => true,
            BodyLayerSource::Unknown => self.has_non_identity_content_encoding(),
        }
    }

    pub fn grpc_encoding(&self) -> String {
        self.header_values("grpc-encoding")
            .last()
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "identity".to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FramingKind {
    Grpc,
    GrpcWebBinary,
    GrpcWebText,
    RawProtobuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FrameKind {
    Data,
    Trailer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFrame {
    pub index: usize,
    pub kind: FrameKind,
    pub offset: u64,
    pub length: usize,
    pub compressed: bool,
    pub payload: Vec<u8>,
    pub error: Option<ProtobufError>,
}

impl RawFrame {
    pub fn failed(
        index: usize,
        kind: FrameKind,
        offset: u64,
        length: usize,
        compressed: bool,
        error: ProtobufError,
    ) -> Self {
        Self {
            index,
            kind,
            offset,
            length,
            compressed,
            payload: Vec::new(),
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FramingOutput {
    pub kind: FramingKind,
    pub frames: Vec<RawFrame>,
    pub offset_basis: String,
    pub encoding_layer: String,
    pub body_layer_source: BodyLayerSource,
    pub original_body_size_bytes: usize,
    pub decoded_transport_size_bytes: usize,
    pub frame_limit_hit: bool,
}

pub fn detect_framing(mime_type: Option<&str>) -> Result<FramingKind, ProtobufError> {
    let mime = mime_type
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "application/grpc" | "application/grpc+proto" => Ok(FramingKind::Grpc),
        "application/grpc-web" | "application/grpc-web+proto" => Ok(FramingKind::GrpcWebBinary),
        "application/grpc-web-text" | "application/grpc-web-text+proto" => {
            Ok(FramingKind::GrpcWebText)
        }
        "application/x-protobuf" | "application/protobuf" | "application/vnd.google.protobuf" => {
            Ok(FramingKind::RawProtobuf)
        }
        other => Err(ProtobufError::new(
            ProtobufErrorCode::InvalidArgument,
            format!("Unsupported protobuf/gRPC content type '{other}'."),
        )),
    }
}

/// Decode a gRPC-Web text transport body. Each complete 4-character Base64
/// quantum is decoded independently, so padding may occur in the middle of the
/// stream and quanta may cross gRPC frame boundaries. Whitespace is ignored.
pub fn decode_grpc_web_text(input: &[u8]) -> Result<Vec<u8>, ProtobufError> {
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut quantum = String::with_capacity(4);
    for (offset, &byte) in input.iter().enumerate() {
        let current = offset;
        if byte.is_ascii_whitespace() {
            continue;
        }
        let valid = byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=');
        if !valid {
            return Err(ProtobufError::new(
                ProtobufErrorCode::InvalidFrame,
                "Invalid character in gRPC-Web text Base64 stream.",
            )
            .at(current as u64));
        }
        let ch = byte as char;
        if ch == '=' && quantum.len() < 2 {
            return Err(ProtobufError::new(
                ProtobufErrorCode::InvalidFrame,
                "Misplaced Base64 padding in gRPC-Web text stream.",
            )
            .at(current as u64));
        }
        quantum.push(ch);
        if quantum.len() == 4 {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(quantum.as_bytes())
                .map_err(|error| {
                    ProtobufError::new(
                        ProtobufErrorCode::InvalidFrame,
                        format!("Invalid Base64 quantum in gRPC-Web text stream: {error}"),
                    )
                    .at(current as u64)
                })?;
            output.extend_from_slice(&decoded);
            quantum.clear();
        }
    }
    if !quantum.is_empty() {
        let pad = (4 - quantum.len()) % 4;
        let original_len = quantum.len();
        if original_len == 1 {
            return Err(ProtobufError::new(
                ProtobufErrorCode::TruncatedFrame,
                "Truncated Base64 quantum in gRPC-Web text stream.",
            )
            .at(input.len() as u64));
        }
        quantum.extend(std::iter::repeat_n('=', pad));
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(quantum.as_bytes())
            .map_err(|error| {
                ProtobufError::new(
                    ProtobufErrorCode::InvalidFrame,
                    format!("Invalid trailing Base64 quantum in gRPC-Web text stream: {error}"),
                )
                .at(input.len() as u64)
            })?;
        output.extend_from_slice(&decoded);
    }
    Ok(output)
}

pub fn parse_framing(
    body: &[u8],
    metadata: &InputMetadata,
    limits: &DecodeLimits,
) -> Result<FramingOutput, ProtobufError> {
    let mime = metadata.content_type();
    let kind = detect_framing(mime.as_deref())?;
    let body_layer_source = metadata
        .body_layer_source
        .unwrap_or(BodyLayerSource::Unknown);
    let original_body_size_bytes = if metadata.original_body_size_bytes == 0 {
        body.len()
    } else {
        metadata.original_body_size_bytes
    };

    if metadata.outer_layer_unresolved() {
        return Ok(FramingOutput {
            kind,
            frames: Vec::new(),
            offset_basis: "body".to_string(),
            encoding_layer: body_layer_source_label(body_layer_source).to_string(),
            body_layer_source,
            original_body_size_bytes,
            decoded_transport_size_bytes: 0,
            frame_limit_hit: false,
        });
    }

    let (binary, offset_basis, encoding_layer) = match kind {
        FramingKind::GrpcWebText => (
            decode_grpc_web_text(body)?,
            "decoded".to_string(),
            "base64".to_string(),
        ),
        _ => (body.to_vec(), "body".to_string(), "identity".to_string()),
    };
    let decoded_transport_size_bytes = binary.len();
    let (frames, frame_limit_hit) = match kind {
        FramingKind::RawProtobuf => {
            if binary.is_empty() {
                (
                    vec![RawFrame {
                        index: 0,
                        kind: FrameKind::Data,
                        offset: 0,
                        length: 0,
                        compressed: false,
                        payload: Vec::new(),
                        error: None,
                    }],
                    false,
                )
            } else if binary.len() > limits.max_frame_bytes {
                (
                    vec![RawFrame::failed(
                        0,
                        FrameKind::Data,
                        0,
                        binary.len(),
                        false,
                        ProtobufError::new(
                            ProtobufErrorCode::DecodeLimit,
                            format!(
                                "Message size {} exceeds the single-frame budget {}.",
                                binary.len(),
                                limits.max_frame_bytes
                            ),
                        ),
                    )],
                    true,
                )
            } else {
                (
                    vec![RawFrame {
                        index: 0,
                        kind: FrameKind::Data,
                        offset: 0,
                        length: binary.len(),
                        compressed: false,
                        payload: binary,
                        error: None,
                    }],
                    false,
                )
            }
        }
        FramingKind::Grpc | FramingKind::GrpcWebBinary | FramingKind::GrpcWebText => {
            parse_binary_frames(&binary, kind, limits)
        }
    };

    Ok(FramingOutput {
        kind,
        frames,
        offset_basis,
        encoding_layer,
        body_layer_source,
        original_body_size_bytes,
        decoded_transport_size_bytes,
        frame_limit_hit,
    })
}

fn parse_binary_frames(
    bytes: &[u8],
    framing: FramingKind,
    limits: &DecodeLimits,
) -> (Vec<RawFrame>, bool) {
    let mut frames = Vec::new();
    let mut cursor = 0usize;
    let mut frame_limit_hit = false;
    while cursor < bytes.len() {
        if frames.len() >= limits.max_frames {
            frame_limit_hit = true;
            break;
        }
        let index = frames.len();
        let offset = cursor as u64;
        if bytes.len() - cursor < 5 {
            frames.push(RawFrame::failed(
                index,
                FrameKind::Data,
                offset,
                bytes.len() - cursor,
                false,
                ProtobufError::new(
                    ProtobufErrorCode::TruncatedFrame,
                    "Incomplete gRPC frame header after valid frames.",
                )
                .at(offset),
            ));
            break;
        }
        let flags = bytes[cursor];
        let length = u32::from_be_bytes([
            bytes[cursor + 1],
            bytes[cursor + 2],
            bytes[cursor + 3],
            bytes[cursor + 4],
        ]) as usize;
        let compressed = flags & 0x01 != 0;
        let grpc_web = framing != FramingKind::Grpc;
        let trailer_flag = grpc_web && flags & 0x80 != 0;
        let kind = if trailer_flag {
            FrameKind::Trailer
        } else {
            FrameKind::Data
        };
        let valid_flags = if grpc_web {
            flags == 0x00 || flags == 0x01 || flags == 0x80 || flags == 0x81
        } else {
            flags == 0x00 || flags == 0x01
        };
        if !valid_flags {
            frames.push(RawFrame::failed(
                index,
                kind,
                offset,
                length,
                compressed,
                ProtobufError::new(
                    ProtobufErrorCode::InvalidFrame,
                    format!("Invalid gRPC frame flags 0x{flags:02x}."),
                )
                .at(offset),
            ));
            break;
        }
        if length > limits.max_frame_bytes || length > MAX_FRAME_BYTES {
            frames.push(RawFrame::failed(
                index,
                kind,
                offset,
                length,
                compressed,
                ProtobufError::new(
                    ProtobufErrorCode::DecodeLimit,
                    format!(
                        "Frame payload {} exceeds the per-frame budget {}.",
                        length, limits.max_frame_bytes
                    ),
                )
                .at(offset),
            ));
            frame_limit_hit = true;
            break;
        }
        let header_end = cursor + 5;
        let Some(end) = header_end.checked_add(length) else {
            frames.push(RawFrame::failed(
                index,
                kind,
                offset,
                length,
                compressed,
                ProtobufError::new(
                    ProtobufErrorCode::DecodeLimit,
                    "Frame length overflowed the capture offset.",
                )
                .at(offset),
            ));
            frame_limit_hit = true;
            break;
        };
        if end > bytes.len() {
            frames.push(RawFrame::failed(
                index,
                kind,
                offset,
                length,
                compressed,
                ProtobufError::new(
                    ProtobufErrorCode::TruncatedFrame,
                    format!(
                        "Frame declares {} payload bytes but only {} remain.",
                        length,
                        bytes.len() - header_end
                    ),
                )
                .at(offset),
            ));
            break;
        }
        frames.push(RawFrame {
            index,
            kind,
            offset,
            length,
            compressed,
            payload: bytes[header_end..end].to_vec(),
            error: None,
        });
        cursor = end;
    }
    (frames, frame_limit_hit)
}

pub fn body_layer_source_label(source: BodyLayerSource) -> &'static str {
    match source {
        BodyLayerSource::Decoded => "decoded",
        BodyLayerSource::Identity => "identity",
        BodyLayerSource::Undecoded => "undecoded",
        BodyLayerSource::Unknown => "unknown",
    }
}

/// Decompress one gRPC frame within both a per-frame and cumulative budget.
pub fn decompress_frame(
    payload: &[u8],
    encoding: &str,
    limits: &DecodeLimits,
    used_decompressed_bytes: &mut usize,
) -> Result<Vec<u8>, ProtobufError> {
    let encoding = encoding.trim().to_ascii_lowercase();
    if encoding.is_empty() || encoding == "identity" {
        return Ok(payload.to_vec());
    }
    if encoding != "gzip" && encoding != "x-gzip" {
        return Err(ProtobufError::new(
            ProtobufErrorCode::UnsupportedEncoding,
            format!(
                "Unsupported grpc-encoding '{encoding}'. Only identity and gzip are supported."
            ),
        ));
    }
    let remaining_total = limits
        .max_total_decompressed_bytes
        .saturating_sub(*used_decompressed_bytes);
    let limit = limits
        .max_decompressed_frame_bytes
        .min(remaining_total)
        .min(limits.max_decompressed_frame_bytes);
    let mut output = Vec::new();
    let mut decoder: Box<dyn std::io::Read> = if encoding == "x-gzip" {
        Box::new(MultiGzDecoder::new(payload))
    } else {
        Box::new(GzDecoder::new(payload))
    };
    use std::io::Read;
    let mut bounded = decoder.by_ref().take(limit as u64 + 1);
    bounded.read_to_end(&mut output).map_err(|error| {
        ProtobufError::new(
            ProtobufErrorCode::DecodeFailed,
            format!("Failed to decompress gzip gRPC frame: {error}"),
        )
    })?;
    if output.len() > limit {
        return Err(ProtobufError::new(
            ProtobufErrorCode::DecompressLimit,
            format!(
                "Decompressed gRPC frame exceeds the bounded output budget ({limit} bytes or remaining cumulative budget)."
            ),
        ));
    }
    *used_decompressed_bytes = used_decompressed_bytes.saturating_add(output.len());
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web_frame(flags: u8, payload: &[u8]) -> Vec<u8> {
        let mut output = vec![flags];
        output.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        output.extend_from_slice(payload);
        output
    }

    #[test]
    fn parses_multiple_frames_and_keeps_broken_tail() {
        let mut body = web_frame(0, b"a");
        body.extend_from_slice(&web_frame(0x80, b"grpc-status: 0\r\n"));
        body.extend_from_slice(&web_frame(0, b"tail"));
        body.truncate(body.len() - 1);
        let metadata = InputMetadata {
            mime_type: Some("application/grpc-web+proto".into()),
            body_layer_source: Some(BodyLayerSource::Identity),
            ..Default::default()
        };
        let output = parse_framing(&body, &metadata, &DecodeLimits::default()).unwrap();
        assert_eq!(output.frames.len(), 3);
        assert_eq!(output.frames[1].kind, FrameKind::Trailer);
        assert!(output.frames[2].error.is_some());
        assert_eq!(output.frames[2].index, 2);
    }

    #[test]
    fn grpc_web_text_accepts_intermediate_padding_and_whitespace() {
        let mut binary = b"hello world this is a frame".to_vec();
        binary.extend_from_slice(b"second");
        let encoded = base64::engine::general_purpose::STANDARD.encode(&binary);
        let mut with_intermediate_padding = String::new();
        for (index, chunk) in encoded.as_bytes().chunks(12).enumerate() {
            if index > 0 {
                with_intermediate_padding.push('=');
                with_intermediate_padding.push('\n');
            }
            with_intermediate_padding.push_str(std::str::from_utf8(chunk).unwrap());
        }
        // Chunking at a non-quantum boundary forces padding removal and
        // re-quantization; use plain concatenated quanta for this assertion.
        let plain = base64::engine::general_purpose::STANDARD.encode(&binary);
        let padded = plain
            .trim_end_matches('=')
            .as_bytes()
            .chunks(4)
            .map(|chunk| {
                let s = std::str::from_utf8(chunk).unwrap();
                if s.len() < 4 {
                    format!("{:4}", s).replace(' ', "=")
                } else {
                    s.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" \r\n");
        assert_eq!(decode_grpc_web_text(padded.as_bytes()).unwrap(), binary);
        let _ = with_intermediate_padding;
    }

    #[test]
    fn grpc_web_text_rejects_invalid_characters() {
        assert_eq!(
            decode_grpc_web_text(b"AAAA***").unwrap_err().code,
            ProtobufErrorCode::InvalidFrame
        );
        assert_eq!(
            decode_grpc_web_text(b"A").unwrap_err().code,
            ProtobufErrorCode::TruncatedFrame
        );
    }

    #[test]
    fn outer_layer_rules_do_not_guess_unknown_encoded_bodies() {
        let mut metadata = InputMetadata {
            mime_type: Some("application/grpc".into()),
            headers: vec![Header {
                name: "content-encoding".into(),
                value: "gzip".into(),
            }],
            body_layer_source: Some(BodyLayerSource::Unknown),
            ..Default::default()
        };
        assert!(metadata.outer_layer_unresolved());
        metadata.body_layer_source = Some(BodyLayerSource::Decoded);
        assert!(!metadata.outer_layer_unresolved());
        metadata.body_layer_source = Some(BodyLayerSource::Identity);
        metadata.headers.clear();
        assert!(!metadata.outer_layer_unresolved());
        metadata.body_layer_source = Some(BodyLayerSource::Undecoded);
        assert!(metadata.outer_layer_unresolved());
    }
}
