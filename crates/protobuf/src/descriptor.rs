use std::collections::BTreeSet;

use prost_reflect::{DescriptorPool, MessageDescriptor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{ProtobufError, ProtobufErrorCode};
use crate::limits::MAX_DESCRIPTOR_SET_BYTES;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MethodSummary {
    pub service: String,
    pub method: String,
    pub path: String,
    pub input_type: String,
    pub output_type: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DescriptorSummary {
    pub file_count: usize,
    pub file_names: Vec<String>,
    pub package_names: Vec<String>,
    pub message_count: usize,
    pub service_count: usize,
    pub methods: Vec<MethodSummary>,
}

#[derive(Clone)]
pub struct ParsedDescriptorSet {
    pool: DescriptorPool,
    summary: DescriptorSummary,
    sha256: String,
    size_bytes: usize,
}

impl std::fmt::Debug for ParsedDescriptorSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedDescriptorSet")
            .field("summary", &self.summary)
            .field("sha256", &self.sha256)
            .field("size_bytes", &self.size_bytes)
            .finish()
    }
}

impl ParsedDescriptorSet {
    pub fn parse(bytes: &[u8]) -> Result<Self, ProtobufError> {
        if bytes.is_empty() {
            return Err(ProtobufError::new(
                ProtobufErrorCode::DescriptorInvalid,
                "The descriptor set is empty.",
            ));
        }
        if bytes.len() > MAX_DESCRIPTOR_SET_BYTES {
            return Err(ProtobufError::new(
                ProtobufErrorCode::DescriptorTooLarge,
                format!(
                    "The descriptor set is {} bytes; the limit is {} bytes.",
                    bytes.len(),
                    MAX_DESCRIPTOR_SET_BYTES
                ),
            ));
        }

        let pool = DescriptorPool::decode(bytes).map_err(|error| {
            ProtobufError::new(
                ProtobufErrorCode::DescriptorInvalid,
                format!("Invalid descriptor set: {error}"),
            )
        })?;
        let file_count = pool.files().len();
        if file_count == 0 {
            return Err(ProtobufError::new(
                ProtobufErrorCode::DescriptorInvalid,
                "The descriptor set contains no files. Generate it with --include_imports.",
            ));
        }

        let mut file_names = Vec::new();
        let mut packages = BTreeSet::new();
        for file in pool.files() {
            file_names.push(file.name().to_string());
            let package = file.package_name();
            if !package.is_empty() {
                packages.insert(package.to_string());
            }
        }

        let mut message_count = 0usize;
        for message in pool.all_messages() {
            if !message.is_map_entry() {
                message_count += 1;
            }
        }
        let mut methods = Vec::new();
        let mut service_count = 0usize;
        for service in pool.services() {
            service_count += 1;
            for method in service.methods() {
                methods.push(MethodSummary {
                    service: service.full_name().to_string(),
                    method: method.name().to_string(),
                    path: format!("/{}/{}", service.full_name(), method.name()),
                    input_type: method.input().full_name().to_string(),
                    output_type: method.output().full_name().to_string(),
                    client_streaming: method.is_client_streaming(),
                    server_streaming: method.is_server_streaming(),
                });
            }
        }
        file_names.sort();
        file_names.dedup();
        methods.sort_by(|left, right| left.path.cmp(&right.path));

        let sha256 = hex_sha256(bytes);
        Ok(Self {
            pool,
            summary: DescriptorSummary {
                file_count,
                file_names,
                package_names: packages.into_iter().collect(),
                message_count,
                service_count,
                methods,
            },
            sha256,
            size_bytes: bytes.len(),
        })
    }

    pub fn summary(&self) -> &DescriptorSummary {
        &self.summary
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn size_bytes(&self) -> usize {
        self.size_bytes
    }

    pub fn pool(&self) -> &DescriptorPool {
        &self.pool
    }

    pub fn message(&self, full_name: &str) -> Result<MessageDescriptor, ProtobufError> {
        let name = full_name.trim().trim_start_matches('.');
        if name.is_empty() {
            return Err(ProtobufError::new(
                ProtobufErrorCode::MissingType,
                "A message type must be selected.",
            ));
        }
        self.pool.get_message_by_name(name).ok_or_else(|| {
            ProtobufError::new(
                ProtobufErrorCode::MissingType,
                format!("Message type '{name}' is not defined by this descriptor set."),
            )
        })
    }

    pub fn message_types(&self, limit: usize) -> Vec<String> {
        let mut names: Vec<String> = self
            .pool
            .all_messages()
            .filter(|message| !message.is_map_entry())
            .map(|message| message.full_name().to_string())
            .collect();
        names.sort();
        names.truncate(limit);
        names
    }

    /// Resolve a gRPC request path to a method candidate. The caller still has
    /// to decide whether this is merely a candidate or matches a confirmed
    /// session binding.
    pub fn method_for_path(&self, rpc_path: &str) -> Option<ResolvedMethod> {
        let trimmed = rpc_path.trim().trim_start_matches('/');
        let (service, method) = trimmed.split_once('/')?;
        if service.is_empty() || method.is_empty() || method.contains('/') {
            return None;
        }
        self.summary
            .methods
            .iter()
            .find(|entry| entry.service == service && entry.method == method)
            .map(|entry| ResolvedMethod {
                service: entry.service.clone(),
                method: entry.method.clone(),
                input_type: entry.input_type.clone(),
                output_type: entry.output_type.clone(),
                client_streaming: entry.client_streaming,
                server_streaming: entry.server_streaming,
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedMethod {
    pub service: String,
    pub method: String,
    pub input_type: String,
    pub output_type: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message;
    use prost_types::{
        DescriptorProto, FileDescriptorProto, FileDescriptorSet, MethodDescriptorProto,
        ServiceDescriptorProto,
    };

    pub(crate) fn sample_descriptor_bytes() -> Vec<u8> {
        let message = DescriptorProto {
            name: Some("Echo".into()),
            field: vec![],
            ..Default::default()
        };
        let service = ServiceDescriptorProto {
            name: Some("EchoService".into()),
            method: vec![MethodDescriptorProto {
                name: Some("Unary".into()),
                input_type: Some(".test.Echo".into()),
                output_type: Some(".test.Echo".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        FileDescriptorSet {
            file: vec![FileDescriptorProto {
                name: Some("echo.proto".into()),
                package: Some("test".into()),
                message_type: vec![message],
                service: vec![service],
                syntax: Some("proto3".into()),
                ..Default::default()
            }],
        }
        .encode_to_vec()
    }

    #[test]
    fn parses_summary_and_resolves_rpc_candidate() {
        let parsed = ParsedDescriptorSet::parse(&sample_descriptor_bytes()).unwrap();
        assert_eq!(parsed.summary().file_count, 1);
        assert_eq!(parsed.summary().message_count, 1);
        assert_eq!(parsed.summary().service_count, 1);
        assert_eq!(parsed.sha256().len(), 64);
        let method = parsed.method_for_path("/test.EchoService/Unary").unwrap();
        assert_eq!(method.input_type, "test.Echo");
        assert!(!method.client_streaming);
        assert_eq!(parsed.method_for_path("/test.EchoService/Missing"), None);
        assert!(parsed.message("test.Missing").is_err());
    }

    #[test]
    fn rejects_empty_corrupt_and_oversized_descriptor_sets() {
        assert_eq!(
            ParsedDescriptorSet::parse(&[]).unwrap_err().code,
            ProtobufErrorCode::DescriptorInvalid
        );
        assert_eq!(
            ParsedDescriptorSet::parse(b"not a descriptor")
                .unwrap_err()
                .code,
            ProtobufErrorCode::DescriptorInvalid
        );
        assert_eq!(
            ParsedDescriptorSet::parse(&vec![0; MAX_DESCRIPTOR_SET_BYTES + 1])
                .unwrap_err()
                .code,
            ProtobufErrorCode::DescriptorTooLarge
        );
    }
}
