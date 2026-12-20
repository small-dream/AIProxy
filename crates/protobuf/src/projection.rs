use std::collections::HashMap;
use std::io::{self, Write};

use base64::Engine;
use prost::Message;
use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, MapKey, Value};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as JsonValue};

use crate::coverage::OmittedField;
use crate::status::{GrpcStatus, StatusState};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectionMode {
    Metadata,
    #[default]
    RedactedText,
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionRecord {
    pub path: String,
    pub rule: String,
    pub action: String,
}

pub trait ProjectionRedactor {
    fn redact_scalar(
        &self,
        path: &str,
        field_name: &str,
        value: &str,
    ) -> (String, Vec<RedactionRecord>);
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoopRedactor;

impl ProjectionRedactor for NoopRedactor {
    fn redact_scalar(
        &self,
        _path: &str,
        _field_name: &str,
        value: &str,
    ) -> (String, Vec<RedactionRecord>) {
        (value.to_string(), Vec::new())
    }
}

/// Lightweight built-in redactor for local Inspector/decoder consumers that
/// do not have the Agent Access redaction policy. MCP passes its configured
/// `Redactor` through the same trait.
#[derive(Debug, Clone, Copy, Default)]
pub struct SensitiveKeyRedactor;

impl ProjectionRedactor for SensitiveKeyRedactor {
    fn redact_scalar(
        &self,
        path: &str,
        field_name: &str,
        value: &str,
    ) -> (String, Vec<RedactionRecord>) {
        let lower = field_name.to_ascii_lowercase();
        if is_sensitive_key(&lower) {
            return (
                "[REDACTED]".to_string(),
                vec![RedactionRecord {
                    path: path.to_string(),
                    rule: format!("sensitiveName:{lower}"),
                    action: "redact".to_string(),
                }],
            );
        }
        if looks_like_jwt(value) {
            return (
                "[REDACTED:jwt]".to_string(),
                vec![RedactionRecord {
                    path: path.to_string(),
                    rule: "jwt".to_string(),
                    action: "redact".to_string(),
                }],
            );
        }
        let trimmed = value.trim_start();
        let lower_value = trimmed.to_ascii_lowercase();
        if lower_value.starts_with("bearer ") || lower_value.starts_with("basic ") {
            return (
                "[REDACTED]".to_string(),
                vec![RedactionRecord {
                    path: path.to_string(),
                    rule: "authorizationValue".to_string(),
                    action: "redact".to_string(),
                }],
            );
        }
        (value.to_string(), Vec::new())
    }
}

fn is_sensitive_key(name: &str) -> bool {
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "authorization",
        "cookie",
        "credential",
        "private_key",
        "access_key",
        "session_key",
    ]
    .iter()
    .any(|needle| name.contains(needle))
}

fn looks_like_jwt(value: &str) -> bool {
    let trimmed = value.trim();
    let mut parts = trimmed.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let Some(second) = parts.next() else {
        return false;
    };
    let Some(third) = parts.next() else {
        return false;
    };
    first.starts_with("eyJ")
        && first.len() >= 10
        && second.len() >= 10
        && third.len() >= 10
        && parts.next().is_none()
}

#[derive(Debug, Default)]
pub struct ProjectionCollector {
    pub omitted: Vec<OmittedField>,
    pub redactions: Vec<RedactionRecord>,
}

impl ProjectionCollector {
    fn omit(&mut self, path: &str, reason: &str) {
        if let Some(existing) = self
            .omitted
            .iter_mut()
            .find(|item| item.path == path && item.reason == reason)
        {
            existing.count += 1;
        } else {
            self.omitted.push(OmittedField {
                path: path.to_string(),
                reason: reason.to_string(),
                count: 1,
            });
        }
    }

    pub(crate) fn merge(&mut self, other: Self) {
        for item in other.omitted {
            if let Some(existing) = self
                .omitted
                .iter_mut()
                .find(|entry| entry.path == item.path && entry.reason == item.reason)
            {
                existing.count = existing.count.saturating_add(item.count);
            } else {
                self.omitted.push(item);
            }
        }
        self.redactions.extend(other.redactions);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProjectionError {
    BudgetExceeded,
    StringLimitExceeded,
    Serialization,
}

/// Writes compact JSON directly into a bounded byte buffer. A projection that
/// would exceed the frame's remaining output budget fails before a JsonValue
/// tree is built or retained.
struct BoundedJsonWriter {
    bytes: Vec<u8>,
    byte_limit: usize,
    string_byte_limit: usize,
    budget_exceeded: bool,
}

impl BoundedJsonWriter {
    fn new(byte_limit: usize, string_byte_limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            byte_limit,
            string_byte_limit,
            budget_exceeded: false,
        }
    }

    fn ensure_bytes(&mut self, additional: usize) -> Result<(), ProjectionError> {
        if self.bytes.len().saturating_add(additional) > self.byte_limit {
            self.budget_exceeded = true;
            return Err(ProjectionError::BudgetExceeded);
        }
        Ok(())
    }

    fn ensure_string_bytes(&self, length: usize) -> Result<(), ProjectionError> {
        if length > self.string_byte_limit {
            return Err(ProjectionError::StringLimitExceeded);
        }
        Ok(())
    }

    fn push_raw(&mut self, bytes: &[u8]) -> Result<(), ProjectionError> {
        self.ensure_bytes(bytes.len())?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn push_byte(&mut self, byte: u8) -> Result<(), ProjectionError> {
        self.ensure_bytes(1)?;
        self.bytes.push(byte);
        Ok(())
    }

    fn write_json<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ProjectionError> {
        match serde_json::to_writer(&mut *self, value) {
            Ok(()) => Ok(()),
            Err(_) if self.budget_exceeded => Err(ProjectionError::BudgetExceeded),
            Err(_) => Err(ProjectionError::Serialization),
        }
    }
}

impl Write for BoundedJsonWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.bytes.len().saturating_add(buf.len()) > self.byte_limit {
            self.budget_exceeded = true;
            return Err(io::Error::other(
                "Protobuf projection output budget exceeded.",
            ));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn project_dynamic_message(
    message: &DynamicMessage,
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    collector: &mut ProjectionCollector,
) -> JsonValue {
    let bytes = project_dynamic_message_bytes_bounded(
        message,
        mode,
        redactor,
        collector,
        usize::MAX,
        usize::MAX,
    )
    .expect("unbounded projection cannot exceed its limits");
    serde_json::from_slice(&bytes).expect("projected Protobuf JSON is valid")
}

pub(crate) fn project_dynamic_message_bytes_bounded(
    message: &DynamicMessage,
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    collector: &mut ProjectionCollector,
    max_output_bytes: usize,
    max_string_bytes: usize,
) -> Result<Vec<u8>, ProjectionError> {
    let mut writer = BoundedJsonWriter::new(max_output_bytes, max_string_bytes);
    write_dynamic_at(&mut writer, message, mode, redactor, "$", collector)?;
    Ok(writer.bytes)
}

/// Walk every descriptor-known message value and record any wire fields that
/// the bound descriptor does not define. Unknown field values remain opaque
/// and are never projected into JSON; their field numbers and counts are kept
/// as omission evidence so callers can mark the decode incomplete.
pub fn collect_unknown_fields(
    message: &DynamicMessage,
    path: &str,
    collector: &mut ProjectionCollector,
) -> bool {
    let mut found = false;
    for field in message.unknown_fields() {
        collector.omit(&format!("{path}.#{}", field.number()), "unknownField");
        found = true;
    }
    for (field, value) in message.fields() {
        let field_path = join_path(path, field.json_name());
        if field.is_map() {
            match value {
                Value::Map(entries) => {
                    let mut sorted: Vec<_> = entries.iter().collect();
                    sorted.sort_by(|left, right| left.0.cmp(right.0));
                    for (index, (_, entry)) in sorted.into_iter().enumerate() {
                        found |= collect_unknown_in_value(
                            entry,
                            &format!("{field_path}.<key#{}>", index + 1),
                            collector,
                        );
                    }
                }
                Value::List(entries) => {
                    for (index, entry) in entries.iter().enumerate() {
                        found |= collect_unknown_in_value(
                            entry,
                            &format!("{field_path}[{index}]"),
                            collector,
                        );
                    }
                }
                other => {
                    found |= collect_unknown_in_value(other, &field_path, collector);
                }
            }
        } else if field.is_list() {
            match value {
                Value::List(entries) => {
                    for (index, entry) in entries.iter().enumerate() {
                        found |= collect_unknown_in_value(
                            entry,
                            &format!("{field_path}[{index}]"),
                            collector,
                        );
                    }
                }
                other => {
                    found |= collect_unknown_in_value(other, &field_path, collector);
                }
            }
        } else {
            found |= collect_unknown_in_value(value, &field_path, collector);
        }
    }
    found
}

fn collect_unknown_in_value(
    value: &Value,
    path: &str,
    collector: &mut ProjectionCollector,
) -> bool {
    match value {
        Value::Message(message) => collect_unknown_fields(message, path, collector),
        Value::List(items) => {
            let mut found = false;
            for (index, item) in items.iter().enumerate() {
                found |= collect_unknown_in_value(item, &format!("{path}[{index}]"), collector);
            }
            found
        }
        Value::Map(entries) => {
            let mut sorted: Vec<_> = entries.iter().collect();
            sorted.sort_by(|left, right| left.0.cmp(right.0));
            let mut found = false;
            for (index, (_, item)) in sorted.into_iter().enumerate() {
                found |= collect_unknown_in_value(
                    item,
                    &format!("{path}.<key#{}>", index + 1),
                    collector,
                );
            }
            found
        }
        _ => false,
    }
}

fn write_dynamic_at(
    writer: &mut BoundedJsonWriter,
    message: &DynamicMessage,
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    path: &str,
    collector: &mut ProjectionCollector,
) -> Result<(), ProjectionError> {
    writer.push_byte(b'{')?;
    let mut fields: Vec<(FieldDescriptor, &Value)> = message.fields().collect();
    fields.sort_by_key(|left| left.0.number());
    for (index, (field, value)) in fields.into_iter().enumerate() {
        if index > 0 {
            writer.push_byte(b',')?;
        }
        writer.write_json(field.json_name())?;
        writer.push_byte(b':')?;
        let field_path = join_path(path, field.json_name());
        if field.is_map() {
            match value {
                Value::Map(entries) => {
                    write_map_entries(
                        writer,
                        entries,
                        mode,
                        redactor,
                        &field_path,
                        collector,
                        &field,
                    )?;
                }
                Value::List(entries) => {
                    // Defensive: some reflection versions represent map
                    // entries as a packed list before decoding the wrapper.
                    if entries.is_empty() {
                        writer.push_raw(b"{}")?;
                    } else {
                        write_map_list(
                            writer,
                            &field,
                            entries,
                            mode,
                            redactor,
                            &field_path,
                            collector,
                        )?;
                    }
                }
                other => {
                    write_scalar(
                        writer,
                        other,
                        mode,
                        redactor,
                        &field_path,
                        field.name(),
                        collector,
                    )?;
                }
            }
        } else if field.is_list() {
            let values = match value {
                Value::List(values) => values.as_slice(),
                other => std::slice::from_ref(other),
            };
            writer.push_byte(b'[')?;
            for (item_index, item) in values.iter().enumerate() {
                if item_index > 0 {
                    writer.push_byte(b',')?;
                }
                write_value_at(
                    writer,
                    item,
                    &field,
                    mode,
                    redactor,
                    &format!("{field_path}[{item_index}]"),
                    collector,
                )?;
            }
            writer.push_byte(b']')?;
        } else {
            write_value_at(
                writer,
                value,
                &field,
                mode,
                redactor,
                &field_path,
                collector,
            )?;
        }
    }
    writer.push_byte(b'}')
}

fn write_map_list(
    writer: &mut BoundedJsonWriter,
    _field: &FieldDescriptor,
    entries: &[Value],
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    field_path: &str,
    collector: &mut ProjectionCollector,
) -> Result<(), ProjectionError> {
    writer.push_byte(b'{')?;
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            writer.push_byte(b',')?;
        }
        let key = format!("<key#{index}>");
        writer.write_json(&key)?;
        writer.push_byte(b':')?;
        write_value_at(
            writer,
            entry,
            _field,
            mode,
            redactor,
            &format!("{field_path}.{key}"),
            collector,
        )?;
    }
    writer.push_byte(b'}')?;
    if mode != ProjectionMode::Raw {
        collector.omit(field_path, "mapKey");
    }
    Ok(())
}

fn write_map_entries(
    writer: &mut BoundedJsonWriter,
    entries: &HashMap<MapKey, Value>,
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    field_path: &str,
    collector: &mut ProjectionCollector,
    field: &FieldDescriptor,
) -> Result<(), ProjectionError> {
    let mut sorted: Vec<(&MapKey, &Value)> = entries.iter().collect();
    sorted.sort_by(|left, right| left.0.cmp(right.0));
    let value_field = match field.kind() {
        Kind::Message(entry_desc) => entry_desc.get_field(2),
        _ => None,
    };
    if mode != ProjectionMode::Raw && !sorted.is_empty() {
        collector.omit(field_path, "mapKey");
    }
    writer.push_byte(b'{')?;
    for (index, (key, value)) in sorted.into_iter().enumerate() {
        if index > 0 {
            writer.push_byte(b',')?;
        }
        let key_text = if mode == ProjectionMode::Raw {
            map_key_to_string(key)
        } else {
            format!("<key#{}>", index + 1)
        };
        writer.write_json(&key_text)?;
        writer.push_byte(b':')?;
        let value_path = format!("{field_path}.{key_text}");
        if let Some(desc) = &value_field {
            write_value_at(writer, value, desc, mode, redactor, &value_path, collector)?;
        } else {
            write_value_without_descriptor(writer, value, mode, redactor, &value_path, collector)?;
        }
    }
    writer.push_byte(b'}')
}

fn map_key_to_string(key: &MapKey) -> String {
    match key {
        MapKey::Bool(value) => value.to_string(),
        MapKey::I32(value) => value.to_string(),
        MapKey::I64(value) => value.to_string(),
        MapKey::U32(value) => value.to_string(),
        MapKey::U64(value) => value.to_string(),
        MapKey::String(value) => value.clone(),
    }
}

fn write_value_at(
    writer: &mut BoundedJsonWriter,
    value: &Value,
    field: &FieldDescriptor,
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    path: &str,
    collector: &mut ProjectionCollector,
) -> Result<(), ProjectionError> {
    match field.kind() {
        Kind::Bytes => write_bytes(writer, value, mode, path, collector),
        Kind::Message(descriptor) => {
            if mode != ProjectionMode::Raw && descriptor.full_name() == "google.protobuf.Any" {
                let length = match value {
                    Value::Message(message) => message.encoded_len(),
                    _ => 0,
                };
                collector.omit(path, "opaqueType");
                return writer.write_json(&json!({
                    "$type": "google.protobuf.Any",
                    "length": length,
                    "omitted": true,
                }));
            }
            match value {
                Value::Message(message) => {
                    write_dynamic_at(writer, message, mode, redactor, path, collector)
                }
                other => write_scalar(writer, other, mode, redactor, path, field.name(), collector),
            }
        }
        Kind::Enum(descriptor) => match value {
            Value::EnumNumber(number) => match descriptor.get_value(*number) {
                Some(entry) => writer.write_json(entry.name()),
                None => writer.write_json(number),
            },
            other => write_scalar(writer, other, mode, redactor, path, field.name(), collector),
        },
        Kind::String => match value {
            Value::String(_) => {
                write_scalar(writer, value, mode, redactor, path, field.name(), collector)
            }
            other => write_scalar(writer, other, mode, redactor, path, field.name(), collector),
        },
        _ => write_scalar(writer, value, mode, redactor, path, field.name(), collector),
    }
}

fn write_value_without_descriptor(
    writer: &mut BoundedJsonWriter,
    value: &Value,
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    path: &str,
    collector: &mut ProjectionCollector,
) -> Result<(), ProjectionError> {
    match value {
        Value::Message(message) => {
            write_dynamic_at(writer, message, mode, redactor, path, collector)
        }
        other => write_scalar(writer, other, mode, redactor, path, "value", collector),
    }
}

fn write_bytes(
    writer: &mut BoundedJsonWriter,
    value: &Value,
    mode: ProjectionMode,
    path: &str,
    collector: &mut ProjectionCollector,
) -> Result<(), ProjectionError> {
    let bytes = match value {
        Value::Bytes(bytes) => bytes.as_ref(),
        _ => &[],
    };
    if mode == ProjectionMode::Raw {
        let encoded_len =
            base64::encoded_len(bytes.len(), true).ok_or(ProjectionError::StringLimitExceeded)?;
        writer.ensure_string_bytes(encoded_len)?;
        writer.ensure_bytes(encoded_len.saturating_add(2))?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        writer.push_byte(b'"')?;
        writer.push_raw(encoded.as_bytes())?;
        return writer.push_byte(b'"');
    }
    collector.omit(path, "bytes");
    writer.write_json(&json!({
        "$type": "bytes",
        "length": bytes.len(),
        "omitted": true,
    }))
}

fn write_scalar(
    writer: &mut BoundedJsonWriter,
    value: &Value,
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    path: &str,
    field_name: &str,
    collector: &mut ProjectionCollector,
) -> Result<(), ProjectionError> {
    match value {
        Value::Bool(value) => writer.write_json(value),
        Value::I32(value) => writer.write_json(value),
        Value::I64(value) => writer.write_json(&value.to_string()),
        Value::U32(value) => writer.write_json(value),
        Value::U64(value) => writer.write_json(&value.to_string()),
        Value::F32(value) => writer.write_json(&project_float(*value as f64)),
        Value::F64(value) => writer.write_json(&project_float(*value)),
        Value::String(text) => {
            writer.ensure_string_bytes(text.len())?;
            if mode == ProjectionMode::RedactedText {
                let (redacted, mut records) = redactor.redact_scalar(path, field_name, text);
                writer.ensure_string_bytes(redacted.len())?;
                writer.write_json(&redacted)?;
                collector.redactions.append(&mut records);
                Ok(())
            } else if mode == ProjectionMode::Metadata {
                writer.write_json("[REDACTED]")
            } else {
                writer.write_json(text)
            }
        }
        Value::Bytes(_) => write_bytes(writer, value, mode, path, collector),
        Value::EnumNumber(number) => writer.write_json(number),
        Value::Message(message) => {
            write_dynamic_at(writer, message, mode, redactor, path, collector)
        }
        Value::List(values) => {
            writer.push_byte(b'[')?;
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    writer.push_byte(b',')?;
                }
                write_scalar(
                    writer,
                    value,
                    mode,
                    redactor,
                    &format!("{path}[{index}]"),
                    field_name,
                    collector,
                )?;
            }
            writer.push_byte(b']')
        }
        Value::Map(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            writer.push_byte(b'{')?;
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index > 0 {
                    writer.push_byte(b',')?;
                }
                let key_text = if mode == ProjectionMode::Raw {
                    map_key_to_string(key)
                } else {
                    format!("<key#{}>", index + 1)
                };
                writer.write_json(&key_text)?;
                writer.push_byte(b':')?;
                write_scalar(
                    writer,
                    value,
                    mode,
                    redactor,
                    &format!("{path}.{key_text}"),
                    field_name,
                    collector,
                )?;
            }
            writer.push_byte(b'}')?;
            if mode != ProjectionMode::Raw {
                collector.omit(path, "mapKey");
            }
            Ok(())
        }
    }
}

fn project_float(value: f64) -> JsonValue {
    if value.is_nan() {
        JsonValue::String("NaN".to_string())
    } else if value == f64::INFINITY {
        JsonValue::String("Infinity".to_string())
    } else if value == f64::NEG_INFINITY {
        JsonValue::String("-Infinity".to_string())
    } else if let Some(number) = serde_json::Number::from_f64(value) {
        JsonValue::Number(number)
    } else {
        JsonValue::Null
    }
}

fn join_path(base: &str, field: &str) -> String {
    format!("{base}.{field}")
}

pub fn project_status(
    status: &GrpcStatus,
    mode: ProjectionMode,
    redactor: &dyn ProjectionRedactor,
    collector: &mut ProjectionCollector,
) -> GrpcStatus {
    let mut projected = status.clone();
    match mode {
        ProjectionMode::Raw => projected,
        ProjectionMode::Metadata => {
            projected.message = None;
            projected.raw_message = None;
            projected.details_bin = None;
            projected
        }
        ProjectionMode::RedactedText => {
            if let Some(message) = projected.message.take() {
                let (redacted, mut records) =
                    redactor.redact_scalar("$.status.message", "grpc-message", &message);
                collector.redactions.append(&mut records);
                projected.message = Some(redacted);
            }
            if let Some(raw) = projected.raw_message.take() {
                let (redacted, mut records) =
                    redactor.redact_scalar("$.status.rawMessage", "grpc-message", &raw);
                collector.redactions.append(&mut records);
                projected.raw_message = Some(redacted);
            }
            if projected.details_bin.take().is_some() {
                collector.omit("$.status.detailsBin", "grpcStatusDetails");
            }
            if projected.state == StatusState::Absent {
                projected.reason = projected.reason.take();
            }
            projected
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_redactor_handles_secret_names_and_jwt() {
        let redactor = SensitiveKeyRedactor;
        let (value, records) = redactor.redact_scalar("$.password", "password", "hunter2");
        assert_eq!(value, "[REDACTED]");
        assert_eq!(records[0].rule, "sensitiveName:password");
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.signaturevalue";
        let (value, records) = redactor.redact_scalar("$.note", "note", jwt);
        assert_eq!(value, "[REDACTED:jwt]");
        assert_eq!(records[0].rule, "jwt");
    }
}
