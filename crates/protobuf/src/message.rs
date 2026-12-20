//! JSON <-> dynamic message conversion for the desktop gRPC client.
//!
//! This is intentionally separate from [`crate::decode`]: offline capture
//! decoding has a stable frame/coverage contract and redaction rules, while a
//! request workbench must encode the exact user-supplied JSON and return the
//! literal response fields for the current local call.

use prost::Message;
use prost_reflect::{DeserializeOptions, DynamicMessage};
use serde::de::IntoDeserializer;

use crate::{
    prescan_message, DecodeLimits, ParsedDescriptorSet, ProtobufError, ProtobufErrorCode,
    MAX_FRAME_BYTES,
};

/// Bound both the JSON input and the emitted response JSON. The binary
/// message itself is bounded separately by the shared 4 MiB frame limit.
pub const MAX_GRPC_CLIENT_MESSAGE_JSON_BYTES: usize = 8 * 1024 * 1024;

fn json_error(code: ProtobufErrorCode, message: impl Into<String>) -> ProtobufError {
    ProtobufError::new(code, message)
}

/// Parse a protobuf JSON object using the canonical prost-reflect mapping and
/// encode the exact wire bytes for one gRPC message (without the 5-byte
/// envelope). Unknown fields are rejected so typos do not silently disappear.
pub fn encode_grpc_json_message(
    descriptors: &ParsedDescriptorSet,
    message_type: &str,
    json: &str,
) -> Result<Vec<u8>, ProtobufError> {
    if json.len() > MAX_GRPC_CLIENT_MESSAGE_JSON_BYTES {
        return Err(json_error(
            ProtobufErrorCode::DecodeLimit,
            format!(
                "The gRPC JSON message exceeds the {MAX_GRPC_CLIENT_MESSAGE_JSON_BYTES}-byte input limit."
            ),
        ));
    }
    let descriptor = descriptors.message(message_type)?;
    let value: serde_json::Value = serde_json::from_str(json).map_err(|error| {
        json_error(
            ProtobufErrorCode::InvalidArgument,
            format!("Invalid gRPC JSON message: {error}"),
        )
    })?;
    if !value.is_object() {
        return Err(json_error(
            ProtobufErrorCode::InvalidArgument,
            "A gRPC message must be a JSON object.",
        ));
    }
    let options = DeserializeOptions::new().deny_unknown_fields(true);
    let message =
        DynamicMessage::deserialize_with_options(descriptor, value.into_deserializer(), &options)
            .map_err(|error| {
            json_error(
                ProtobufErrorCode::InvalidArgument,
                format!("The gRPC JSON message does not match its descriptor: {error}"),
            )
        })?;
    let mut bytes = Vec::with_capacity(message.encoded_len());
    message.encode(&mut bytes).map_err(|error| {
        json_error(
            ProtobufErrorCode::DecodeFailed,
            format!("Failed to encode the gRPC message: {error}"),
        )
    })?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(json_error(
            ProtobufErrorCode::DecodeLimit,
            format!("The encoded gRPC message exceeds the {MAX_FRAME_BYTES}-byte frame limit."),
        ));
    }
    Ok(bytes)
}

/// Decode one unframed protobuf message and render canonical protobuf JSON.
/// Wire pre-scan limits run before dynamic decoding, matching the offline
/// decoder's allocation protections.
pub fn decode_grpc_json_message(
    descriptors: &ParsedDescriptorSet,
    message_type: &str,
    bytes: &[u8],
    limits: &DecodeLimits,
) -> Result<serde_json::Value, ProtobufError> {
    if bytes.len() > limits.max_frame_bytes || bytes.len() > MAX_FRAME_BYTES {
        return Err(json_error(
            ProtobufErrorCode::DecodeLimit,
            "The gRPC response payload exceeds the frame limit.",
        ));
    }
    let descriptor = descriptors.message(message_type)?;
    prescan_message(bytes, &descriptor, limits)?;
    let message = DynamicMessage::decode(descriptor, bytes).map_err(|error| {
        json_error(
            ProtobufErrorCode::DecodeFailed,
            format!("Failed to decode the gRPC response message: {error}"),
        )
    })?;
    let json = serde_json::to_vec(&message).map_err(|error| {
        json_error(
            ProtobufErrorCode::DecodeFailed,
            format!("Failed to project the gRPC response JSON: {error}"),
        )
    })?;
    if json.len() > MAX_GRPC_CLIENT_MESSAGE_JSON_BYTES {
        return Err(json_error(
            ProtobufErrorCode::OutputLimit,
            format!(
                "The decoded gRPC JSON exceeds the {MAX_GRPC_CLIENT_MESSAGE_JSON_BYTES}-byte output limit."
            ),
        ));
    }
    serde_json::from_slice(&json).map_err(|error| {
        json_error(
            ProtobufErrorCode::DecodeFailed,
            format!("Failed to read the projected gRPC JSON: {error}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use prost::Message;
    use prost_types::{
        field_descriptor_proto::{Label, Type},
        DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
        MethodDescriptorProto, ServiceDescriptorProto,
    };

    use super::*;

    fn descriptors() -> ParsedDescriptorSet {
        let field = |name: &str, number: i32, field_type: Type| FieldDescriptorProto {
            name: Some(name.into()),
            number: Some(number),
            label: Some(Label::Optional as i32),
            r#type: Some(field_type as i32),
            json_name: Some(
                name.split('_')
                    .enumerate()
                    .map(|(index, part)| {
                        if index == 0 {
                            part.to_string()
                        } else {
                            let mut chars = part.chars();
                            chars
                                .next()
                                .map(|first| {
                                    first.to_ascii_uppercase().to_string() + chars.as_str()
                                })
                                .unwrap_or_default()
                        }
                    })
                    .collect::<String>(),
            ),
            ..Default::default()
        };
        let request = DescriptorProto {
            name: Some("EchoRequest".into()),
            field: vec![
                field("message", 1, Type::String),
                field("count", 2, Type::Int32),
                field("payload", 3, Type::Bytes),
            ],
            ..Default::default()
        };
        let response = DescriptorProto {
            name: Some("EchoResponse".into()),
            field: vec![
                field("reply", 1, Type::String),
                field("sequence", 2, Type::Int64),
            ],
            ..Default::default()
        };
        let service = ServiceDescriptorProto {
            name: Some("EchoService".into()),
            method: vec![MethodDescriptorProto {
                name: Some("Stream".into()),
                input_type: Some(".test.EchoRequest".into()),
                output_type: Some(".test.EchoResponse".into()),
                client_streaming: Some(true),
                server_streaming: Some(true),
                ..Default::default()
            }],
            ..Default::default()
        };
        ParsedDescriptorSet::parse(
            &FileDescriptorSet {
                file: vec![FileDescriptorProto {
                    name: Some("echo.proto".into()),
                    package: Some("test".into()),
                    message_type: vec![request, response],
                    service: vec![service],
                    syntax: Some("proto3".into()),
                    ..Default::default()
                }],
            }
            .encode_to_vec(),
        )
        .unwrap()
    }

    #[test]
    fn round_trips_canonical_json_including_64_bit_integers_and_bytes() {
        let descriptors = descriptors();
        let encoded = encode_grpc_json_message(
            &descriptors,
            "test.EchoRequest",
            r#"{"message":"hello","count":7,"payload":"AQI="}"#,
        )
        .unwrap();
        let message =
            DynamicMessage::decode(descriptors.message("test.EchoRequest").unwrap(), &*encoded)
                .unwrap();
        assert_eq!(
            serde_json::to_value(message).unwrap(),
            serde_json::json!({"message":"hello","count":7,"payload":"AQI="})
        );

        let response = encode_grpc_json_message(
            &descriptors,
            "test.EchoResponse",
            r#"{"reply":"ok","sequence":"9223372036854775807"}"#,
        )
        .unwrap();
        assert_eq!(
            decode_grpc_json_message(
                &descriptors,
                "test.EchoResponse",
                &response,
                &DecodeLimits::default()
            )
            .unwrap(),
            serde_json::json!({"reply":"ok","sequence":"9223372036854775807"})
        );
    }

    #[test]
    fn rejects_unknown_fields_bad_types_and_non_object_messages() {
        let descriptors = descriptors();
        for json in [
            r#"{"unknown":1}"#,
            r#"{"count":"not-a-number"}"#,
            r#"[1,2,3]"#,
            r#"{"message":"#,
        ] {
            assert_eq!(
                encode_grpc_json_message(&descriptors, "test.EchoRequest", json)
                    .unwrap_err()
                    .code,
                ProtobufErrorCode::InvalidArgument,
                "{json}"
            );
        }
    }

    #[test]
    fn bounds_input_payload_and_invalid_wire_bytes() {
        let descriptors = descriptors();
        assert_eq!(
            encode_grpc_json_message(
                &descriptors,
                "test.EchoRequest",
                &" ".repeat(MAX_GRPC_CLIENT_MESSAGE_JSON_BYTES + 1)
            )
            .unwrap_err()
            .code,
            ProtobufErrorCode::DecodeLimit
        );
        assert_eq!(
            decode_grpc_json_message(
                &descriptors,
                "test.EchoResponse",
                &[0xff],
                &DecodeLimits::default()
            )
            .unwrap_err()
            .code,
            ProtobufErrorCode::DecodeFailed
        );
        assert_eq!(
            decode_grpc_json_message(
                &descriptors,
                "test.EchoResponse",
                &vec![0; MAX_FRAME_BYTES + 1],
                &DecodeLimits::default()
            )
            .unwrap_err()
            .code,
            ProtobufErrorCode::DecodeLimit
        );
    }
}
