use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Machine-readable protobuf/gRPC failure codes shared by desktop and MCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProtobufErrorCode {
    DescriptorInvalid,
    DescriptorTooLarge,
    MissingDescriptor,
    MissingType,
    AmbiguousType,
    UnsupportedMessage,
    BodyTooLarge,
    DecodeLimit,
    HttpLayerUnresolved,
    InvalidFrame,
    TruncatedFrame,
    UnsupportedEncoding,
    DecompressLimit,
    DecodeFailed,
    OutputLimit,
    NotCompleted,
    TypeUnconfirmed,
    NotApplicable,
    InvalidArgument,
    SchemaIncompatible,
}

impl ProtobufErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DescriptorInvalid => "PROTOBUF_DESCRIPTOR_INVALID",
            Self::DescriptorTooLarge => "PROTOBUF_DESCRIPTOR_TOO_LARGE",
            Self::MissingDescriptor => "PROTOBUF_MISSING_DESCRIPTOR",
            Self::MissingType => "PROTOBUF_MISSING_TYPE",
            Self::AmbiguousType => "PROTOBUF_TYPE_AMBIGUOUS",
            Self::UnsupportedMessage => "PROTOBUF_UNSUPPORTED_MESSAGE",
            Self::BodyTooLarge => "BODY_TOO_LARGE",
            Self::DecodeLimit => "PROTOBUF_DECODE_LIMIT",
            Self::HttpLayerUnresolved => "HTTP_LAYER_UNRESOLVED",
            Self::InvalidFrame => "PROTOBUF_INVALID_FRAME",
            Self::TruncatedFrame => "PROTOBUF_TRUNCATED_FRAME",
            Self::UnsupportedEncoding => "PROTOBUF_UNSUPPORTED_ENCODING",
            Self::DecompressLimit => "PROTOBUF_DECOMPRESS_LIMIT",
            Self::DecodeFailed => "PROTOBUF_DECODE_FAILED",
            Self::OutputLimit => "PROTOBUF_OUTPUT_LIMIT",
            Self::NotCompleted => "SESSION_NOT_COMPLETED",
            Self::TypeUnconfirmed => "PROTOBUF_TYPE_UNCONFIRMED",
            Self::NotApplicable => "PROTOBUF_NOT_APPLICABLE",
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::SchemaIncompatible => "SCHEMA_INCOMPATIBLE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[serde(rename_all = "camelCase")]
#[error("{code:?}: {message}")]
pub struct ProtobufError {
    pub code: ProtobufErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
}

impl ProtobufError {
    pub fn new(code: ProtobufErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            offset: None,
        }
    }

    pub fn at(mut self, offset: u64) -> Self {
        self.offset = Some(offset);
        self
    }
}
