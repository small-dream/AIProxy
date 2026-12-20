use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BodyAvailability {
    Present,
    ProvablyEmpty,
    BodyUnavailable,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BodyCoverageReasons {
    #[serde(default, skip_serializing_if = "is_false")]
    pub capture_truncated: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub decode_limit: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub output_truncated: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub http_layer_unresolved: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub decode_error_frames: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unknown_fields: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub body_unavailable: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl BodyCoverageReasons {
    pub fn is_empty(&self) -> bool {
        !self.capture_truncated
            && !self.decode_limit
            && !self.output_truncated
            && !self.http_layer_unresolved
            && !self.decode_error_frames
            && !self.unknown_fields
            && !self.body_unavailable
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BodyCoverage {
    pub complete: bool,
    pub decoded_data_frame_indexes: Vec<usize>,
    pub reasons: BodyCoverageReasons,
}

impl BodyCoverage {
    pub fn empty(reasons: BodyCoverageReasons, decoded_data_frame_indexes: Vec<usize>) -> Self {
        Self {
            complete: reasons.is_empty(),
            decoded_data_frame_indexes,
            reasons,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaComparison {
    pub same_schema: bool,
    pub same_message_type: bool,
    pub same_descriptor_set: bool,
    pub same_descriptor_sha256: bool,
    pub same_rpc_method: bool,
    pub differences: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionFingerprint {
    pub descriptor_set_id: Option<String>,
    pub descriptor_sha256: Option<String>,
    pub message_type: Option<String>,
    pub service: Option<String>,
    pub method: Option<String>,
}

impl SelectionFingerprint {
    pub fn same_schema(&self, other: &Self) -> SchemaComparison {
        let same_message_type = self.message_type == other.message_type;
        let same_descriptor_set = self.descriptor_set_id == other.descriptor_set_id;
        let same_descriptor_sha256 = self.descriptor_sha256 == other.descriptor_sha256;
        let same_rpc_method = self.service == other.service && self.method == other.method;
        let mut differences = Vec::new();
        if !same_message_type {
            differences.push("messageType".to_string());
        }
        if !same_descriptor_set {
            differences.push("descriptorSetId".to_string());
        }
        if !same_descriptor_sha256 {
            differences.push("descriptorSha256".to_string());
        }
        if !same_rpc_method {
            differences.push("rpcMethod".to_string());
        }
        SchemaComparison {
            same_schema: differences.is_empty(),
            same_message_type,
            same_descriptor_set,
            same_descriptor_sha256,
            same_rpc_method,
            differences,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OmittedField {
    pub path: String,
    pub reason: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtobufComparison {
    pub visible_fields_equal: bool,
    pub coverage_complete: bool,
    pub partial: bool,
    pub omitted_fields: Vec<OmittedField>,
    pub schema_comparison: SchemaComparison,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncompared_frame_indexes: Vec<usize>,
}
