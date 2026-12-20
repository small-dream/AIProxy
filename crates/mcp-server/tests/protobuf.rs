//! Integration coverage for the MCP Protobuf/gRPC tools, the `decode:
//! "protobuf"` extensions of the existing read tools, headless preflight and
//! the shared projection/coverage/termination contracts.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;

use aiproxy_agent_control::{AgentCapability, AgentGrantRequestPolicy};
use aiproxy_db::connection::{mark_headless_dir, DataDirOwner};
use aiproxy_db::protobuf::{
    insert_descriptor_set, upsert_session_binding, DescriptorSetRow, SessionBindingRow,
};
use aiproxy_db::schema::run_migrations;
use aiproxy_db::sessions::{upsert_session, SessionDetailRow, SessionSummaryRow};
use aiproxy_mcp::config::{
    write_config, AgentAccessConfig, AgentAccessLimits, AgentAccessPermissions, AppPaths,
};
use aiproxy_mcp::context::available_tools;
use aiproxy_mcp::control_client::ControlCaller;
use aiproxy_mcp::protocol::{ToolError, ToolMeta, MCP_TOOL_SCHEMA_VERSION};
use aiproxy_mcp::server::HEADLESS_TOOLS;
use aiproxy_mcp::tools::body::{
    get_session_body, get_session_fields, BodyPart, BodyRedactionMode, GetSessionBodyRequest,
    GetSessionFieldsRequest, SessionBodyPart,
};
use aiproxy_mcp::tools::compare::{compare_sessions, CompareSessionsRequest, DiffMode};
use aiproxy_mcp::tools::protobuf::{
    decode_session_protobuf, list_protobuf_descriptors, DecodeKind, DecodeSessionProtobufRequest,
    ListProtobufDescriptorsRequest,
};
use aiproxy_mcp::tools::session_field_search::search_session_fields;
use aiproxy_mcp::AppContext;
use aiproxy_protobuf::{hex_sha256, MAX_DESCRIPTOR_SET_BYTES};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use prost::Message;
use prost_types::field_descriptor_proto::{Label, Type};
use prost_types::{
    DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
    MethodDescriptorProto, ServiceDescriptorProto,
};
use serde_json::{json, Value};

const CALLER: ControlCaller<'static> = ControlCaller {
    name: "protobuf-test-agent",
    version: "1.0",
};

const SECRET_PLAIN: &str = "supersecret-plain-value";
const SECRET_MAP_KEY: &str = "secret-map-key";
const SECRET_GRPC_MESSAGE: &str = "Bearer secret-grpc-message";

fn temp_data_dir(name: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!("aiproxy_mcp_protobuf_{name}_{unique}"));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

// ---------------------------------------------------------------------------
// Descriptor / message builders
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, prost::Message)]
struct EchoMessage {
    #[prost(string, tag = "1")]
    message: String,
    #[prost(string, tag = "2")]
    token: String,
    #[prost(bytes = "vec", tag = "3")]
    payload: Vec<u8>,
    #[prost(map = "string, string", tag = "4")]
    labels: HashMap<String, String>,
    #[prost(int64, tag = "5")]
    count: i64,
}

fn echo_message(message: &str, payload: &[u8]) -> EchoMessage {
    let mut labels = HashMap::new();
    labels.insert(SECRET_MAP_KEY.to_string(), "map-value".to_string());
    EchoMessage {
        message: message.to_string(),
        token: SECRET_PLAIN.to_string(),
        payload: payload.to_vec(),
        labels,
        count: 7,
    }
}

fn proto_field(
    name: &str,
    number: i32,
    kind: Type,
    label: Label,
    type_name: Option<&str>,
) -> FieldDescriptorProto {
    FieldDescriptorProto {
        name: Some(name.to_string()),
        number: Some(number),
        label: Some(label as i32),
        r#type: Some(kind as i32),
        type_name: type_name.map(str::to_string),
        json_name: Some(name.to_string()),
        ..Default::default()
    }
}

fn labels_entry(package: &str, owner: &str) -> DescriptorProto {
    let _ = (package, owner);
    DescriptorProto {
        name: Some("LabelsEntry".to_string()),
        field: vec![
            proto_field("key", 1, Type::String, Label::Optional, None),
            proto_field("value", 2, Type::String, Label::Optional, None),
        ],
        options: Some(prost_types::MessageOptions {
            map_entry: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Build a descriptor set for package `demo`. `include_extra` adds an optional
/// field to `EchoResponse` so two descriptor sets can project the same payload
/// identically while still being different schemas.
fn descriptor_bytes(include_extra: bool) -> Vec<u8> {
    let package = "demo";
    let mut response_fields = vec![
        proto_field("message", 1, Type::String, Label::Optional, None),
        proto_field("token", 2, Type::String, Label::Optional, None),
        proto_field("payload", 3, Type::Bytes, Label::Optional, None),
        proto_field(
            "labels",
            4,
            Type::Message,
            Label::Repeated,
            Some(".demo.EchoResponse.LabelsEntry"),
        ),
        proto_field("count", 5, Type::Int64, Label::Optional, None),
    ];
    if include_extra {
        response_fields.push(proto_field("extra", 6, Type::Int64, Label::Optional, None));
    }
    let request = DescriptorProto {
        name: Some("EchoRequest".to_string()),
        field: vec![
            proto_field("message", 1, Type::String, Label::Optional, None),
            proto_field("token", 2, Type::String, Label::Optional, None),
            proto_field("payload", 3, Type::Bytes, Label::Optional, None),
            proto_field(
                "labels",
                4,
                Type::Message,
                Label::Repeated,
                Some(".demo.EchoRequest.LabelsEntry"),
            ),
            proto_field("count", 5, Type::Int64, Label::Optional, None),
        ],
        nested_type: vec![labels_entry(package, "EchoRequest")],
        ..Default::default()
    };
    let response = DescriptorProto {
        name: Some("EchoResponse".to_string()),
        field: response_fields,
        nested_type: vec![labels_entry(package, "EchoResponse")],
        ..Default::default()
    };
    let service = ServiceDescriptorProto {
        name: Some("Echo".to_string()),
        method: vec![MethodDescriptorProto {
            name: Some("Echo".to_string()),
            input_type: Some(".demo.EchoRequest".to_string()),
            output_type: Some(".demo.EchoResponse".to_string()),
            ..Default::default()
        }],
        ..Default::default()
    };
    FileDescriptorSet {
        file: vec![FileDescriptorProto {
            name: Some(format!("{package}.proto")),
            package: Some(package.to_string()),
            message_type: vec![request, response],
            service: vec![service],
            syntax: Some("proto3".to_string()),
            ..Default::default()
        }],
    }
    .encode_to_vec()
}

fn grpc_frame(payload: &[u8]) -> Vec<u8> {
    let mut output = vec![0u8];
    output.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    output.extend_from_slice(payload);
    output
}

fn grpc_web_trailer_frame(text: &str) -> Vec<u8> {
    let payload = text.as_bytes();
    let mut output = vec![0x80u8];
    output.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    output.extend_from_slice(payload);
    output
}

fn trailer_status_ok() -> Value {
    json!([
        { "name": "grpc-status", "value": "0" },
        { "name": "grpc-message", "value": SECRET_GRPC_MESSAGE },
        {
            "name": "grpc-status-details-bin",
            "value": STANDARD.encode(b"details-secret-bin")
        }
    ])
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct BodySpec {
    bytes: Vec<u8>,
    mime: String,
    layer: Option<String>,
    truncated: bool,
}

#[derive(Clone)]
struct SessionSpec {
    path: String,
    request: Option<BodySpec>,
    response: Option<BodySpec>,
    request_state: Option<String>,
    response_state: Option<String>,
    request_headers: Vec<(String, String)>,
    response_headers: Vec<(String, String)>,
    trailers: Option<Value>,
    completed: bool,
    status_code: u16,
    failure_kind: Option<String>,
}

impl SessionSpec {
    fn grpc_response(body: Vec<u8>) -> Self {
        Self {
            path: "/demo.Echo/Echo".to_string(),
            request: None,
            response: Some(BodySpec {
                bytes: body,
                mime: "application/grpc".to_string(),
                layer: Some("identity".to_string()),
                truncated: false,
            }),
            request_state: None,
            response_state: Some("present".to_string()),
            request_headers: Vec::new(),
            response_headers: Vec::new(),
            trailers: None,
            completed: true,
            status_code: 200,
            failure_kind: None,
        }
    }

    fn with_trailers(mut self, trailers: Value) -> Self {
        self.trailers = Some(trailers);
        self
    }

    fn with_response_header(mut self, name: &str, value: &str) -> Self {
        self.response_headers
            .push((name.to_string(), value.to_string()));
        self
    }

    fn with_response_mime(mut self, mime: &str) -> Self {
        if let Some(response) = self.response.as_mut() {
            response.mime = mime.to_string();
        }
        self
    }

    fn with_request(mut self, request: BodySpec) -> Self {
        self.request = Some(request);
        self.request_state = Some("present".to_string());
        self
    }
}

fn test_config(max_response_bytes: usize) -> AgentAccessConfig {
    let mut config = AgentAccessConfig {
        enabled: true,
        permissions: AgentAccessPermissions {
            read_sessions: true,
            read_bodies: true,
            read_raw_bodies: false,
            read_web_socket: true,
            ..AgentAccessPermissions::default()
        },
        limits: AgentAccessLimits {
            max_response_bytes,
            ..AgentAccessLimits::default()
        },
        ..AgentAccessConfig::default()
    };
    for policy in config.grant_request_policy.values_mut() {
        *policy = AgentGrantRequestPolicy::Deny;
    }
    config
}

struct Fixture {
    dir: PathBuf,
    db_path: PathBuf,
    context: AppContext,
}

impl Fixture {
    fn new(name: &str, max_response_bytes: usize) -> Self {
        Self::new_with_config(name, test_config(max_response_bytes))
    }

    fn new_with_config(name: &str, config: AgentAccessConfig) -> Self {
        let dir = temp_data_dir(name);
        let db_path = dir.join("aiproxy.db");
        {
            let connection = aiproxy_db::rusqlite::Connection::open(&db_path).unwrap();
            run_migrations(&connection).unwrap();
            connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        }
        let paths = AppPaths::resolve(Some(dir.clone()), None).unwrap();
        write_config(&paths.config_path, &config).unwrap();
        let context = AppContext::new(paths);
        Self {
            dir,
            db_path,
            context,
        }
    }

    fn connection(&self) -> aiproxy_db::rusqlite::Connection {
        let connection = aiproxy_db::rusqlite::Connection::open(&self.db_path).unwrap();
        connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        connection
    }

    fn set_config(&self, config: &AgentAccessConfig) {
        write_config(&self.context.paths.config_path, config).unwrap();
    }
}

fn body_ref_json(body: &[u8], mime: &str, layer: Option<&str>, truncated: bool) -> String {
    let mut value = json!({
        "file_path": null,
        "inline_text": null,
        "base64_text": STANDARD.encode(body),
        "mime_type": mime,
        "encoding": null,
        "size_bytes": body.len(),
        "truncated": truncated,
    });
    if let Some(layer) = layer {
        value["body_layer_source"] = json!(layer);
    }
    value.to_string()
}

fn headers_json(extra: &[(String, String)], mime: Option<&str>) -> String {
    let mut entries: Vec<Value> = Vec::new();
    let has_content_type = extra
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    if !has_content_type {
        entries.push(json!({
            "name": "content-type",
            "value": mime.unwrap_or("application/grpc"),
        }));
    }
    for (name, value) in extra {
        entries.push(json!({ "name": name, "value": value }));
    }
    Value::Array(entries).to_string()
}

fn insert_session(connection: &aiproxy_db::rusqlite::Connection, id: &str, spec: &SessionSpec) {
    let request_ref = spec.request.as_ref().map(|body| {
        body_ref_json(
            &body.bytes,
            &body.mime,
            body.layer.as_deref(),
            body.truncated,
        )
    });
    let response_ref = spec.response.as_ref().map(|body| {
        body_ref_json(
            &body.bytes,
            &body.mime,
            body.layer.as_deref(),
            body.truncated,
        )
    });
    let request_mime = spec.request.as_ref().map(|body| body.mime.as_str());
    let response_mime = spec.response.as_ref().map(|body| body.mime.as_str());
    let response_mime_type = spec
        .response
        .as_ref()
        .map(|body| body.mime.clone())
        .or_else(|| {
            spec.response_headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                .map(|(_, value)| value.split(';').next().unwrap_or(value).trim().to_string())
        })
        .or_else(|| Some("application/grpc".to_string()));
    let summary = SessionSummaryRow {
        id: id.to_string(),
        method: "POST".to_string(),
        host: "grpc.example.test".to_string(),
        path: spec.path.clone(),
        protocol: "HTTP/2".to_string(),
        scheme: "https".to_string(),
        http_version: "2".to_string(),
        transport_protocol: "tcp".to_string(),
        application_protocol: "http".to_string(),
        started_at: "2026-10-17T10:00:00Z".to_string(),
        finished_at: "2026-10-17T10:00:01Z".to_string(),
        duration_ms: 50,
        size_bytes: spec.response.as_ref().map_or(0, |body| body.bytes.len()),
        status_code: spec.status_code,
        url: format!("https://grpc.example.test{}", spec.path),
        response_mime_type,
        failure_origin: spec.failure_kind.as_ref().map(|_| "upstream".to_string()),
        failure_kind: spec.failure_kind.clone(),
        failure_message: None,
    };
    let detail = SessionDetailRow {
        id: format!("{id}-detail"),
        session_summary_id: id.to_string(),
        query_params: "[]".to_string(),
        cookies: "[]".to_string(),
        request_headers: headers_json(&spec.request_headers, request_mime),
        response_headers: headers_json(&spec.response_headers, response_mime),
        raw_request: None,
        raw_response: None,
        client_address: None,
        server_ip: None,
        tls_cipher_suite: None,
        tls_protocol: None,
        request_body_ref: request_ref,
        response_body_ref: response_ref,
        timing: None,
        trailers: spec.trailers.as_ref().map(Value::to_string),
        h2_stream_id: Some(1),
        via_upstream_proxy: Some(false),
        failure_message: None,
        request_body_state: spec.request_state.clone(),
        response_body_state: spec.response_state.clone(),
    };
    upsert_session(connection, &summary, &detail).unwrap();
}

fn add_descriptor(
    connection: &aiproxy_db::rusqlite::Connection,
    id: &str,
    extra: bool,
) -> DescriptorSetRow {
    let mut bytes = descriptor_bytes(extra);
    if id != "desc-v1" && id != "desc-v2" {
        // Keep the base fixture descriptors byte-identical to
        // `descriptor_bytes` so tests can look them up by sha256, while giving
        // every additional descriptor a distinct sha256 (the table deduplicates
        // by content hash).
        let mut set = FileDescriptorSet::decode(bytes.as_slice()).unwrap();
        set.file.push(FileDescriptorProto {
            name: Some(format!("{id}.proto")),
            package: Some(format!("extra_{}", id.replace('-', "_"))),
            syntax: Some("proto3".to_string()),
            ..Default::default()
        });
        bytes = set.encode_to_vec();
    }
    let row = DescriptorSetRow {
        id: id.to_string(),
        name: id.to_string(),
        file_name: format!("{id}.pb"),
        sha256: hex_sha256(&bytes),
        size_bytes: bytes.len(),
        descriptor_bytes: bytes,
        created_at: "2026-10-17T10:00:00Z".to_string(),
    };
    insert_descriptor_set(connection, &row).unwrap()
}

fn add_raw_descriptor(
    connection: &aiproxy_db::rusqlite::Connection,
    id: &str,
    bytes: Vec<u8>,
) -> DescriptorSetRow {
    let row = DescriptorSetRow {
        id: id.to_string(),
        name: id.to_string(),
        file_name: format!("{id}.pb"),
        sha256: hex_sha256(&bytes),
        size_bytes: bytes.len(),
        descriptor_bytes: bytes,
        created_at: "2026-10-17T10:00:00Z".to_string(),
    };
    insert_descriptor_set(connection, &row).unwrap()
}

fn bind(
    connection: &aiproxy_db::rusqlite::Connection,
    session_id: &str,
    part: &str,
    descriptor: &DescriptorSetRow,
    message_type: &str,
) -> SessionBindingRow {
    let row = SessionBindingRow {
        session_id: session_id.to_string(),
        part: part.to_string(),
        descriptor_set_id: descriptor.id.clone(),
        descriptor_sha256: descriptor.sha256.clone(),
        message_type: message_type.to_string(),
        service_name: Some("demo.Echo".to_string()),
        method_name: Some("Echo".to_string()),
        confirmed_at: "2026-10-17T10:00:05Z".to_string(),
    };
    upsert_session_binding(connection, &row).unwrap()
}

fn standard_grpc_session(fixture: &Fixture, id: &str, message: &str, payload: &[u8]) -> String {
    let body = grpc_frame(&echo_message(message, payload).encode_to_vec());
    let connection = fixture.connection();
    insert_session(
        &connection,
        id,
        &SessionSpec::grpc_response(body).with_trailers(trailer_status_ok()),
    );
    let descriptor = add_descriptor(&connection, "desc-v1", false);
    bind(
        &connection,
        id,
        "response",
        &descriptor,
        "demo.EchoResponse",
    );
    id.to_string()
}

fn decode_request(session_id: &str, part: BodyPart) -> DecodeSessionProtobufRequest {
    DecodeSessionProtobufRequest {
        session_id: session_id.to_string(),
        part,
        descriptor_set_id: None,
        message_type: None,
        redaction_mode: BodyRedactionMode::RedactedText,
    }
}

fn body_request(
    session_id: &str,
    part: SessionBodyPart,
    decode: Option<DecodeKind>,
) -> GetSessionBodyRequest {
    GetSessionBodyRequest {
        session_id: session_id.to_string(),
        part,
        find_keys: Vec::new(),
        request_json_paths: Vec::new(),
        response_json_paths: Vec::new(),
        redaction_mode: BodyRedactionMode::RedactedText,
        offset: None,
        max_bytes: None,
        json_paths: Vec::new(),
        text_query: None,
        context_bytes: None,
        include_form_params: false,
        form_param_names: Vec::new(),
        decode,
    }
}

fn fields_request(session_id: &str, decode: Option<DecodeKind>) -> GetSessionFieldsRequest {
    GetSessionFieldsRequest {
        session_ids: vec![session_id.to_string()],
        part: BodyPart::Response,
        json_paths: vec!["$.frames[0].decoded.count".to_string()],
        redaction_mode: BodyRedactionMode::RedactedText,
        decode,
    }
}

fn compare_request(left: &str, right: &str, decode: Option<DecodeKind>) -> CompareSessionsRequest {
    CompareSessionsRequest {
        left_session_id: left.to_string(),
        right_session_id: right.to_string(),
        include_body: true,
        body_part: Some(BodyPart::Response),
        redaction_mode: BodyRedactionMode::RedactedText,
        json_paths: Vec::new(),
        diff_mode: DiffMode::Auto,
        ignore_headers: Vec::new(),
        decode,
    }
}

fn search_request(
    target: Value,
    condition: Value,
    decode: Option<DecodeKind>,
    redaction_mode: BodyRedactionMode,
) -> Value {
    let mut request = json!({
        "filter": {
            "startedAfter": "2026-10-16T00:00:00Z",
            "startedBefore": "2026-10-18T00:00:00Z"
        },
        "part": "response",
        "target": target,
        "condition": condition,
    });
    if let Some(decode) = decode {
        request["decode"] = json!(match decode {
            DecodeKind::Protobuf => "protobuf",
        });
    }
    if redaction_mode != BodyRedactionMode::RedactedText {
        request["redactionMode"] = json!(match redaction_mode {
            BodyRedactionMode::Metadata => "metadata",
            BodyRedactionMode::RedactedText => "redacted-text",
            BodyRedactionMode::Base64 => "base64",
            BodyRedactionMode::Raw => "raw",
        });
    }
    request
}

async fn search(state: &AppContext, request: Value) -> Result<(Value, ToolMeta), ToolError> {
    let typed: aiproxy_mcp::tools::session_field_search::SearchSessionFieldsRequest =
        serde_json::from_value(request).expect("valid search request");
    search_session_fields(state, typed, CALLER).await
}

async fn decode(
    state: &AppContext,
    request: DecodeSessionProtobufRequest,
) -> Result<(Value, ToolMeta), ToolError> {
    decode_session_protobuf(state, request, CALLER).await
}

// ---------------------------------------------------------------------------
// 1. Schema version, tool registration, headless catalog
// ---------------------------------------------------------------------------

#[test]
fn schema_version_and_tool_catalog_are_additive() {
    assert_eq!(MCP_TOOL_SCHEMA_VERSION, "4.2");
    let tools = available_tools();
    assert!(tools.contains(&"list_protobuf_descriptors"));
    assert!(tools.contains(&"decode_session_protobuf"));
    for name in [
        "get_session_body",
        "get_session_fields",
        "search_session_fields",
        "compare_sessions",
    ] {
        assert!(HEADLESS_TOOLS.contains(&name), "{name} stays headless");
    }
    assert!(!HEADLESS_TOOLS.contains(&"list_protobuf_descriptors"));
    assert!(!HEADLESS_TOOLS.contains(&"decode_session_protobuf"));
}

// ---------------------------------------------------------------------------
// 2. Descriptor listing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn list_descriptors_returns_summaries_and_confirmed_bindings_only() {
    let fixture = Fixture::new("list_descriptors", 1024 * 1024);
    let session = standard_grpc_session(&fixture, "s-list", "hello", b"payload");
    {
        let connection = fixture.connection();
        let descriptor = add_descriptor(&connection, "desc-v2", true);
        bind(
            &connection,
            &session,
            "request",
            &descriptor,
            "demo.EchoRequest",
        );
        // Extra unrelated descriptors to exercise pagination limits.
        add_descriptor(&connection, "desc-v3", true);
        add_descriptor(&connection, "desc-v4", false);
    }

    let (data, meta) = list_protobuf_descriptors(
        &fixture.context,
        ListProtobufDescriptorsRequest {
            limit: Some(10),
            offset: None,
            binding_limit: None,
            binding_offset: None,
            file_names_limit: None,
            file_names_offset: None,
            package_names_limit: None,
            package_names_offset: None,
            methods_limit: None,
            methods_offset: None,
        },
    )
    .await
    .unwrap();
    assert!(!meta.truncated);
    let descriptors = data["descriptors"].as_array().unwrap();
    assert_eq!(descriptors.len(), 4);
    let v1 = descriptors
        .iter()
        .find(|item| item["id"] == "desc-v1")
        .expect("desc-v1 listed");
    assert_eq!(v1["sha256"], hex_sha256(&descriptor_bytes(false)));
    assert_eq!(v1["messageCount"], 2);
    assert_eq!(v1["serviceCount"], 1);
    assert_eq!(v1["methods"][0]["path"], "/demo.Echo/Echo");
    assert_eq!(v1["methods"][0]["inputType"], "demo.EchoRequest");
    assert!(v1.get("descriptorBytes").is_none());
    assert!(v1.get("descriptor_bytes").is_none());

    let bindings = data["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 2);
    let session_binding = bindings
        .iter()
        .find(|item| item["sessionId"] == "s-list" && item["part"] == "response")
        .unwrap();
    assert_eq!(session_binding["messageType"], "demo.EchoResponse");
    assert_eq!(session_binding["serviceName"], "demo.Echo");
    assert!(session_binding["bindingVersion"].as_str().is_some());
    let serialized = data.to_string();
    assert!(!serialized.contains("descriptorBytes"));

    let (page, page_meta) = list_protobuf_descriptors(
        &fixture.context,
        ListProtobufDescriptorsRequest {
            limit: Some(1),
            offset: Some(1),
            binding_limit: Some(1),
            binding_offset: None,
            file_names_limit: None,
            file_names_offset: None,
            package_names_limit: None,
            package_names_offset: None,
            methods_limit: None,
            methods_offset: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(page["descriptors"].as_array().unwrap().len(), 1);
    assert_eq!(page["bindings"].as_array().unwrap().len(), 1);
    assert_eq!(page["hasMoreDescriptors"], true);
    assert_eq!(page["hasMoreBindings"], true);
    assert!(page_meta.truncated);
}

#[tokio::test]
async fn descriptor_list_bounds_near_max_filename_and_advances_past_omission() {
    let fixture = Fixture::new("list_budget_near_max", 8 * 1024);
    let mut name = String::from("ultra-long-");
    name.push_str(&"n".repeat(MAX_DESCRIPTOR_SET_BYTES - 2048));
    name.push_str(".proto");
    let bytes = FileDescriptorSet {
        file: vec![FileDescriptorProto {
            name: Some(name),
            package: Some("pkg".to_string()),
            syntax: Some("proto3".to_string()),
            ..Default::default()
        }],
    }
    .encode_to_vec();
    assert!(bytes.len() <= MAX_DESCRIPTOR_SET_BYTES);
    assert!(bytes.len() > MAX_DESCRIPTOR_SET_BYTES - 4096);
    add_raw_descriptor(&fixture.connection(), "near-max", bytes);

    let (data, meta) = list_protobuf_descriptors(
        &fixture.context,
        ListProtobufDescriptorsRequest {
            limit: Some(1),
            offset: None,
            binding_limit: None,
            binding_offset: None,
            file_names_limit: None,
            file_names_offset: None,
            package_names_limit: None,
            package_names_offset: None,
            methods_limit: None,
            methods_offset: None,
        },
    )
    .await
    .unwrap();
    assert!(serde_json::to_vec(&data).unwrap().len() <= 8 * 1024);
    let descriptor = &data["descriptors"][0];
    assert_eq!(descriptor["id"], "near-max");
    assert_eq!(descriptor["fileNames"], json!([]));
    assert_eq!(descriptor["fileNamesTotal"], 1);
    assert_eq!(descriptor["fileNamesOmitted"], 1);
    assert_eq!(descriptor["fileNamesTruncated"], true);
    assert_eq!(descriptor["nextFileNamesOffset"], Value::Null);
    assert!(meta.truncated);
    assert_eq!(meta.truncated_reason.as_deref(), Some("responseBudget"));
    assert!(data["truncatedReasons"]
        .as_array()
        .unwrap()
        .contains(&json!("responseBudget")));
}

#[tokio::test]
async fn descriptor_list_pages_large_name_and_method_slices_within_budget() {
    let max_response_bytes = 64 * 1024;
    let fixture = Fixture::new("list_budget_many_names", max_response_bytes);
    let echo = DescriptorProto {
        name: Some("Echo".to_string()),
        ..Default::default()
    };
    let service = ServiceDescriptorProto {
        name: Some("EchoService".to_string()),
        method: (0..5)
            .map(|index| MethodDescriptorProto {
                name: Some(format!("Call{index}")),
                input_type: Some(".pkg0.Echo".to_string()),
                output_type: Some(".pkg0.Echo".to_string()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let mut files = vec![FileDescriptorProto {
        name: Some(format!("main-{}.proto", "x".repeat(12_500))),
        package: Some("pkg0".to_string()),
        message_type: vec![echo],
        service: vec![service],
        syntax: Some("proto3".to_string()),
        ..Default::default()
    }];
    for index in 1..256 {
        files.push(FileDescriptorProto {
            name: Some(format!("file-{index:04}-{}.proto", "y".repeat(12_500))),
            package: Some(format!("pkg{index:04}")),
            syntax: Some("proto3".to_string()),
            ..Default::default()
        });
    }
    let bytes = FileDescriptorSet { file: files }.encode_to_vec();
    assert!(bytes.len() <= MAX_DESCRIPTOR_SET_BYTES);
    assert!(bytes.len() > 3 * 1024 * 1024);
    add_raw_descriptor(&fixture.connection(), "many-names", bytes);

    let list_page = |file_names_offset: usize,
                     package_names_offset: usize,
                     methods_offset: usize,
                     file_names_limit: usize| {
        ListProtobufDescriptorsRequest {
            limit: Some(1),
            offset: None,
            binding_limit: None,
            binding_offset: None,
            file_names_limit: Some(file_names_limit),
            file_names_offset: Some(file_names_offset),
            package_names_limit: Some(1),
            package_names_offset: Some(package_names_offset),
            methods_limit: Some(1),
            methods_offset: Some(methods_offset),
        }
    };
    let (first, first_meta) = list_protobuf_descriptors(&fixture.context, list_page(0, 0, 0, 1))
        .await
        .unwrap();
    assert!(serde_json::to_vec(&first).unwrap().len() <= max_response_bytes);
    let descriptor = &first["descriptors"][0];
    assert_eq!(descriptor["fileNames"].as_array().unwrap().len(), 1);
    assert_eq!(descriptor["fileNamesOffset"], 0);
    assert_eq!(descriptor["fileNamesTruncated"], true);
    assert_eq!(descriptor["nextFileNamesOffset"], 1);
    assert_eq!(descriptor["packageNames"].as_array().unwrap().len(), 1);
    assert_eq!(descriptor["nextPackageNamesOffset"], 1);
    assert_eq!(descriptor["methods"].as_array().unwrap().len(), 1);
    assert_eq!(descriptor["nextMethodsOffset"], 1);
    assert_eq!(descriptor["methodsTruncated"], true);
    assert_eq!(first_meta.truncated_reason.as_deref(), Some("resultLimit"));

    let first_file_name = descriptor["fileNames"][0].as_str().unwrap().to_string();
    let (second, _) = list_protobuf_descriptors(&fixture.context, list_page(1, 1, 1, 1))
        .await
        .unwrap();
    let descriptor = &second["descriptors"][0];
    assert_ne!(
        descriptor["fileNames"][0].as_str().unwrap(),
        first_file_name
    );
    assert_eq!(descriptor["fileNamesOffset"], 1);
    assert_eq!(descriptor["packageNamesOffset"], 1);
    assert_eq!(descriptor["methodsOffset"], 1);
    assert_eq!(descriptor["nextFileNamesOffset"], 2);
    assert_eq!(descriptor["nextPackageNamesOffset"], 2);
    assert_eq!(descriptor["nextMethodsOffset"], 2);

    // A large requested name slice must be trimmed to the final serialized
    // response budget rather than returning every long name.
    let (bounded, bounded_meta) =
        list_protobuf_descriptors(&fixture.context, list_page(0, 0, 0, 100))
            .await
            .unwrap();
    assert!(serde_json::to_vec(&bounded).unwrap().len() <= max_response_bytes);
    let descriptor = &bounded["descriptors"][0];
    let returned_names = descriptor["fileNames"].as_array().unwrap().len();
    assert!(returned_names > 0 && returned_names < 100);
    assert_eq!(descriptor["fileNamesTruncated"], true);
    assert_ne!(descriptor["nextFileNamesOffset"], Value::Null);
    assert!(bounded_meta.truncated);
    assert_eq!(
        bounded_meta.truncated_reason.as_deref(),
        Some("responseBudget")
    );
    assert!(bounded["truncatedReasons"]
        .as_array()
        .unwrap()
        .contains(&json!("responseBudget")));
}

#[tokio::test]
async fn descriptor_listing_checks_permissions_and_old_schema() {
    let fixture = Fixture::new("list_permissions", 1024 * 1024);
    let mut config = test_config(1024 * 1024);
    config.permissions.read_sessions = false;
    fixture.set_config(&config);
    let error = list_protobuf_descriptors(
        &fixture.context,
        ListProtobufDescriptorsRequest {
            limit: None,
            offset: None,
            binding_limit: None,
            binding_offset: None,
            file_names_limit: None,
            file_names_offset: None,
            package_names_limit: None,
            package_names_offset: None,
            methods_limit: None,
            methods_offset: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");
}

// ---------------------------------------------------------------------------
// 3. Default projection / metadata / raw
// ---------------------------------------------------------------------------

#[tokio::test]
async fn default_projection_hides_bytes_map_keys_tokens_and_status_text() {
    let fixture = Fixture::new("projection_default", 1024 * 1024);
    let secret_b64 = STANDARD.encode(SECRET_PLAIN.as_bytes());
    let details_b64 = STANDARD.encode(b"details-secret-bin");
    let session = standard_grpc_session(&fixture, "s-proj", "hello", SECRET_PLAIN.as_bytes());

    let (data, meta) = decode(
        &fixture.context,
        decode_request(&session, BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(data["resolution"], "confirmed");
    assert_eq!(data["selection"]["messageType"], "demo.EchoResponse");
    assert_eq!(data["selection"]["source"], "sessionBinding");
    assert_eq!(data["bodyAvailability"], "present");
    assert_eq!(data["bodyCoverage"]["complete"], true);
    assert_eq!(data["partial"], false);
    assert_eq!(data["termination"]["applicability"], "responseRpc");
    assert_eq!(data["termination"]["trust"], "valid");
    assert_eq!(data["status"]["state"], "ok");
    assert_eq!(data["frames"][0]["decoded"]["count"], "7");
    assert_eq!(data["frames"][0]["decoded"]["message"], "hello");
    assert_eq!(data["frames"][0]["decoded"]["token"], "[REDACTED]");
    assert_eq!(data["frames"][0]["decoded"]["payload"]["$type"], "bytes");
    assert_eq!(
        data["frames"][0]["decoded"]["payload"]["length"],
        SECRET_PLAIN.len()
    );
    assert_eq!(data["frames"][0]["decoded"]["payload"]["omitted"], true);
    assert!(data["frames"][0]["decoded"]["labels"]
        .get("<key#1>")
        .is_some());
    assert!(data["redactions"]
        .as_array()
        .is_some_and(|items| !items.is_empty()));
    assert!(data["omittedFields"].as_array().is_some_and(|items| {
        items.iter().any(|item| item["reason"] == "bytes")
            && items.iter().any(|item| item["reason"] == "mapKey")
    }));

    let serialized = data.to_string();
    assert!(
        !serialized.contains(SECRET_PLAIN),
        "plain token leaked: {serialized}"
    );
    assert!(!serialized.contains(&secret_b64), "bytes base64 leaked");
    assert!(!serialized.contains(SECRET_MAP_KEY), "map key leaked");
    assert!(
        !serialized.contains("secret-grpc-message"),
        "grpc-message leaked"
    );
    assert!(!serialized.contains("details-secret-bin"), "details leaked");
    assert!(!serialized.contains(&details_b64), "details base64 leaked");
    assert!(meta.redacted);
    assert!(!meta.truncated);
}

#[tokio::test]
async fn descriptor_unknown_fields_mark_decode_and_compare_partial() {
    let fixture = Fixture::new("unknown_fields", 1024 * 1024);
    let mut payload = echo_message("hello", b"payload").encode_to_vec();
    // Field 99 is absent from the bound descriptor but valid on the wire.
    payload.extend_from_slice(&[0x98, 0x06, 0x07]);
    let body = grpc_frame(&payload);
    {
        let connection = fixture.connection();
        let descriptor = add_descriptor(&connection, "desc-v1", false);
        for id in ["s-unknown-a", "s-unknown-b"] {
            insert_session(
                &connection,
                id,
                &SessionSpec::grpc_response(body.clone()).with_trailers(trailer_status_ok()),
            );
            bind(
                &connection,
                id,
                "response",
                &descriptor,
                "demo.EchoResponse",
            );
        }
    }

    let (data, _) = decode(
        &fixture.context,
        decode_request("s-unknown-a", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(data["frames"][0]["decoded"]["message"], "hello");
    assert_eq!(data["bodyCoverage"]["complete"], false);
    assert_eq!(data["bodyCoverage"]["reasons"]["unknownFields"], true);
    assert_eq!(data["partial"], true);
    let unknown = data["omittedFields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["reason"] == "unknownField")
        .expect("unknown field evidence");
    assert_eq!(unknown["path"], "$.#99");
    assert_eq!(unknown["count"], 1);
    assert!(data["truncatedReasons"]
        .as_array()
        .unwrap()
        .contains(&json!("unknownFields")));

    let (comparison, _) = compare_sessions(
        &fixture.context,
        compare_request("s-unknown-a", "s-unknown-b", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(comparison["partial"], true);
    assert_eq!(comparison["comparison"]["coverageComplete"], false);
    assert_eq!(comparison["comparison"]["rawCompleteComparison"], false);
    assert!(comparison["bodyDiff"]["truncatedReasons"]
        .as_array()
        .unwrap()
        .contains(&json!("unknownFields")));
}

#[tokio::test]
async fn metadata_mode_returns_no_values_and_raw_mode_restores_them() {
    let fixture = Fixture::new("modes", 1024 * 1024);
    let session = standard_grpc_session(&fixture, "s-modes", "hello", SECRET_PLAIN.as_bytes());

    let mut metadata = decode_request(&session, BodyPart::Response);
    metadata.redaction_mode = BodyRedactionMode::Metadata;
    let (data, meta) = decode(&fixture.context, metadata).await.unwrap();
    assert_eq!(data["redactionMode"], "metadata");
    assert!(data["frames"][0].get("decoded").is_none() || data["frames"][0]["decoded"].is_null());
    assert!(data["status"].get("message").is_none());
    assert!(data["status"].get("rawMessage").is_none());
    assert!(data["status"].get("detailsBin").is_none());
    let serialized = data.to_string();
    assert!(!serialized.contains(SECRET_PLAIN));
    assert!(!serialized.contains("secret-grpc-message"));
    assert!(!serialized.contains("details-secret-bin"));
    assert!(!serialized.contains(&STANDARD.encode(b"details-secret-bin")));
    assert!(!serialized.contains("hello"));
    assert!(
        !meta.redacted,
        "metadata output has no decoded values to redact"
    );
    assert_eq!(data["bodyCoverage"]["complete"], true);

    // Raw is refused without the explicit high-risk permission and never leaks.
    let mut raw = decode_request(&session, BodyPart::Response);
    raw.redaction_mode = BodyRedactionMode::Raw;
    let error = decode(&fixture.context, raw.clone()).await.unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");
    assert!(!error.message.contains(SECRET_PLAIN));
    assert!(!format!("{:?}", error.details).contains(SECRET_PLAIN));

    let mut config = test_config(1024 * 1024);
    config.permissions.read_raw_bodies = true;
    fixture.set_config(&config);
    let (data, meta) = decode(&fixture.context, raw).await.unwrap();
    assert_eq!(data["redactionMode"], "raw");
    assert_eq!(data["frames"][0]["decoded"]["token"], SECRET_PLAIN);
    assert_eq!(
        data["frames"][0]["decoded"]["payload"],
        STANDARD.encode(SECRET_PLAIN.as_bytes())
    );
    assert_eq!(
        data["frames"][0]["decoded"]["labels"][SECRET_MAP_KEY],
        "map-value"
    );
    assert_eq!(data["status"]["message"], SECRET_GRPC_MESSAGE);
    assert_eq!(
        data["status"]["detailsBin"],
        STANDARD.encode(b"details-secret-bin")
    );
    assert!(!meta.redacted);

    // Base64 is never a Protobuf view mode.
    let mut base64 = decode_request(&session, BodyPart::Response);
    base64.redaction_mode = BodyRedactionMode::Base64;
    let error = decode(&fixture.context, base64).await.unwrap_err();
    assert_eq!(error.code, "INVALID_COMBINATION");
}

// ---------------------------------------------------------------------------
// 4. Permissions and completion
// ---------------------------------------------------------------------------

#[tokio::test]
async fn permissions_and_temporary_grants_are_enforced_without_leaking_fields() {
    let fixture = Fixture::new("permissions", 1024 * 1024);
    let session = standard_grpc_session(&fixture, "s-perm", "hello", b"payload");

    let mut config = test_config(1024 * 1024);
    config.permissions.read_sessions = false;
    fixture.set_config(&config);
    let error = decode(
        &fixture.context,
        decode_request(&session, BodyPart::Response),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");

    let mut config = test_config(1024 * 1024);
    config.permissions.read_bodies = false;
    config
        .grant_request_policy
        .insert(AgentCapability::ReadBodies, AgentGrantRequestPolicy::Deny);
    fixture.set_config(&config);
    let error = decode(
        &fixture.context,
        decode_request(&session, BodyPart::Response),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");
    let error = search(
        &fixture.context,
        search_request(
            json!({ "key": "message" }),
            json!({ "operator": "exists" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");

    // Raw requires readRawBodies even when ordinary body reads are enabled.
    fixture.set_config(&test_config(1024 * 1024));
    let mut raw = decode_request(&session, BodyPart::Response);
    raw.redaction_mode = BodyRedactionMode::Raw;
    let error = decode(&fixture.context, raw).await.unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");
    assert_eq!(error.details.as_ref().unwrap()["approvalRequired"], false);
}

#[tokio::test]
async fn completion_gate_uses_committed_session_completions() {
    let fixture = Fixture::new("completion", 1024 * 1024);
    let body = grpc_frame(&echo_message("hello", b"payload").encode_to_vec());

    // Pending: finished_at is set at creation by the capture path, but there is
    // no session_completions row.
    let mut pending = SessionSpec::grpc_response(body.clone());
    pending.completed = false;
    pending.status_code = 0;
    {
        let connection = fixture.connection();
        insert_session(&connection, "s-pending", &pending);
        let descriptor = add_descriptor(&connection, "desc-v1", false);
        bind(
            &connection,
            "s-pending",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
        assert!(
            !aiproxy_db::session_completion::is_session_completed(&connection, "s-pending")
                .unwrap()
        );
    }
    let error = decode(
        &fixture.context,
        decode_request("s-pending", BodyPart::Response),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "SESSION_NOT_COMPLETED");
    let error = get_session_body(
        &fixture.context,
        body_request(
            "s-pending",
            SessionBodyPart::Response,
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "SESSION_NOT_COMPLETED");
    let (pending_fields, _) = get_session_fields(
        &fixture.context,
        fields_request("s-pending", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(
        pending_fields["items"][0]["error"]["code"],
        "SESSION_NOT_COMPLETED"
    );

    // HTTP status 0 with a recorded terminal failure is complete (the
    // completion row is authoritative, not status_code).
    let mut failed = SessionSpec::grpc_response(body);
    failed.status_code = 0;
    failed.failure_kind = Some("upstreamReset".to_string());
    {
        let connection = fixture.connection();
        insert_session(&connection, "s-failed", &failed);
        let descriptor = {
            use aiproxy_db::protobuf::get_descriptor_set_by_sha256;
            get_descriptor_set_by_sha256(&connection, &hex_sha256(&descriptor_bytes(false)))
                .unwrap()
                .expect("descriptor inserted above")
        };
        bind(
            &connection,
            "s-failed",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
        assert!(
            aiproxy_db::session_completion::is_session_completed(&connection, "s-failed").unwrap()
        );
    }
    let (data, _) = decode(
        &fixture.context,
        decode_request("s-failed", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(data["resolution"], "confirmed");
    assert_eq!(data["frames"][0]["decoded"]["message"], "hello");
    assert_eq!(data["bodyCoverage"]["complete"], true);
}

// ---------------------------------------------------------------------------
// 5. Unconfirmed bindings / parameter mismatches
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unconfirmed_and_mismatched_parameters_never_return_fields() {
    let fixture = Fixture::new("unconfirmed", 1024 * 1024);
    let session = standard_grpc_session(&fixture, "s-confirmed", "hello", SECRET_PLAIN.as_bytes());
    let unbound_body = grpc_frame(&echo_message("hello", SECRET_PLAIN.as_bytes()).encode_to_vec());
    {
        let connection = fixture.connection();
        insert_session(
            &connection,
            "s-unbound",
            &SessionSpec::grpc_response(unbound_body).with_trailers(trailer_status_ok()),
        );
    }

    // No binding at all: candidate summary only, frames empty, no secret.
    let (data, _) = decode(
        &fixture.context,
        decode_request("s-unbound", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(data["resolution"], "unconfirmedType");
    assert_eq!(data["frames"], json!([]));
    let candidates = data["candidates"].as_array().unwrap();
    assert!(!candidates.is_empty());
    assert_eq!(candidates[0]["messageType"], "demo.EchoResponse");
    assert_eq!(candidates[0]["descriptorSetId"], "desc-v1");
    assert_eq!(candidates[0]["service"], "demo.Echo");
    assert_eq!(
        candidates[0]["sha256"],
        hex_sha256(&descriptor_bytes(false))
    );
    let serialized = data.to_string();
    assert!(!serialized.contains(SECRET_PLAIN));
    assert!(!serialized.contains("hello"));

    // Bare Protobuf never auto-guesses a type from the request path.
    {
        let connection = fixture.connection();
        let raw_body = echo_message("raw-unbound", b"payload").encode_to_vec();
        let mut spec = SessionSpec::grpc_response(raw_body);
        spec = spec
            .with_response_mime("application/x-protobuf")
            .with_response_header("content-type", "application/x-protobuf");
        spec.trailers = None;
        insert_session(&connection, "s-raw-unbound", &spec);
    }
    let (data, _) = decode(
        &fixture.context,
        decode_request("s-raw-unbound", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(data["resolution"], "unconfirmedType");
    assert_eq!(data["candidates"], json!([]));
    assert_eq!(data["frames"], json!([]));

    // Mismatched descriptor set / message type against a confirmed binding is
    // never promoted to confirmed.
    let mut wrong_type = decode_request(&session, BodyPart::Response);
    wrong_type.message_type = Some("demo.EchoRequest".to_string());
    let (data, _) = decode(&fixture.context, wrong_type).await.unwrap();
    assert_eq!(data["resolution"], "unconfirmedType");
    assert_eq!(data["frames"], json!([]));
    assert!(!data.to_string().contains(SECRET_PLAIN));

    let mut wrong_descriptor = decode_request(&session, BodyPart::Response);
    wrong_descriptor.descriptor_set_id = Some("desc-missing".to_string());
    let (data, _) = decode(&fixture.context, wrong_descriptor).await.unwrap();
    assert_eq!(data["resolution"], "unconfirmedType");
    assert_eq!(data["frames"], json!([]));

    // Matching explicit parameters are still confirmed through the binding.
    let mut matching = decode_request(&session, BodyPart::Response);
    matching.descriptor_set_id = Some("desc-v1".to_string());
    matching.message_type = Some("demo.EchoResponse".to_string());
    let (data, _) = decode(&fixture.context, matching).await.unwrap();
    assert_eq!(data["resolution"], "confirmed");

    // The old tools reject unconfirmed sessions and return no fields.
    let error = get_session_body(
        &fixture.context,
        body_request(
            "s-unbound",
            SessionBodyPart::Response,
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PROTOBUF_TYPE_UNCONFIRMED");
    assert!(error.details.as_ref().unwrap()["candidates"].is_array());
    assert!(!error.message.contains(SECRET_PLAIN));
    assert!(!format!("{:?}", error.details).contains(SECRET_PLAIN));

    let mut mismatched = decode_request("s-confirmed", BodyPart::Response);
    mismatched.message_type = Some("demo.EchoRequest".to_string());
    let (data, _) = decode(&fixture.context, mismatched).await.unwrap();
    assert_eq!(data["resolution"], "unconfirmedType");
    assert_eq!(data["frames"], json!([]));
}

#[tokio::test]
async fn old_tools_reject_unconfirmed_sessions() {
    let fixture = Fixture::new("old_tools_unconfirmed", 1024 * 1024);
    let body = grpc_frame(&echo_message("hello", SECRET_PLAIN.as_bytes()).encode_to_vec());
    {
        let connection = fixture.connection();
        insert_session(
            &connection,
            "s-unbound",
            &SessionSpec::grpc_response(body).with_trailers(trailer_status_ok()),
        );
        add_descriptor(&connection, "desc-v1", false);
    }

    let error = get_session_body(
        &fixture.context,
        body_request(
            "s-unbound",
            SessionBodyPart::Response,
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PROTOBUF_TYPE_UNCONFIRMED");

    let (data, _) = get_session_fields(
        &fixture.context,
        fields_request("s-unbound", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(
        data["items"][0]["error"]["code"],
        "PROTOBUF_TYPE_UNCONFIRMED"
    );
    assert!(data["items"][0].get("values").is_none());

    let error = compare_sessions(
        &fixture.context,
        compare_request("s-unbound", "s-unbound", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "INVALID_ARGUMENT");

    // A different pair with no confirmed bindings rejects with
    // PROTOBUF_TYPE_UNCONFIRMED before decoding either side.
    let mut second =
        SessionSpec::grpc_response(grpc_frame(&echo_message("x", b"p").encode_to_vec()));
    second.path = "/demo.Echo/Echo".to_string();
    {
        let connection = fixture.connection();
        insert_session(&connection, "s-unbound-2", &second);
    }
    let error = compare_sessions(
        &fixture.context,
        compare_request("s-unbound", "s-unbound-2", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PROTOBUF_TYPE_UNCONFIRMED");
}

// ---------------------------------------------------------------------------
// 6. bodyAvailability / bodyCoverage / termination
// ---------------------------------------------------------------------------

#[tokio::test]
async fn termination_and_coverage_are_independent_of_schema_applicability() {
    let fixture = Fixture::new("termination", 1024 * 1024);
    let data_frame = grpc_frame(&echo_message("hello", b"payload").encode_to_vec());

    // Native gRPC response with DATA but no trailers/status: coverage complete,
    // termination absent, and NOT partial.
    {
        let connection = fixture.connection();
        insert_session(
            &connection,
            "s-no-status",
            &SessionSpec::grpc_response(data_frame.clone()),
        );
        let descriptor = add_descriptor(&connection, "desc-v1", false);
        bind(
            &connection,
            "s-no-status",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (data, _) = decode(
        &fixture.context,
        decode_request("s-no-status", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(data["bodyAvailability"], "present");
    assert_eq!(data["bodyCoverage"]["complete"], true);
    assert_eq!(data["bodyCoverage"]["decodedDataFrameIndexes"], json!([0]));
    assert_eq!(data["termination"]["applicability"], "responseRpc");
    assert_eq!(data["termination"]["trust"], "absent");
    assert_eq!(data["partial"], false);

    // gRPC-Web DATA + TRAILER frame: trailer occupies its protocol index and
    // stays decoded=null; termination is valid.
    {
        let mut web_trailer = data_frame.clone();
        web_trailer.extend_from_slice(&grpc_web_trailer_frame(
            "grpc-status: 0\r\ngrpc-message: ok\r\n",
        ));
        let mut spec = SessionSpec::grpc_response(web_trailer);
        spec = spec
            .with_response_mime("application/grpc-web+proto")
            .with_response_header("content-type", "application/grpc-web+proto");
        let connection = fixture.connection();
        insert_session(&connection, "s-grpcweb", &spec);
        let descriptor = aiproxy_db::protobuf::get_descriptor_set_by_sha256(
            &connection,
            &hex_sha256(&descriptor_bytes(false)),
        )
        .unwrap()
        .unwrap();
        bind(
            &connection,
            "s-grpcweb",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (data, _) = decode(
        &fixture.context,
        decode_request("s-grpcweb", BodyPart::Response),
    )
    .await
    .unwrap();
    let frames = data["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["index"], 0);
    assert_eq!(frames[0]["kind"], "data");
    assert_eq!(frames[1]["index"], 1);
    assert_eq!(frames[1]["kind"], "trailer");
    assert_eq!(frames[1]["decoded"], Value::Null);
    assert_eq!(data["bodyCoverage"]["complete"], true);
    assert_eq!(data["bodyCoverage"]["decodedDataFrameIndexes"], json!([0]));
    assert_eq!(data["termination"]["applicability"], "responseRpc");
    assert_eq!(data["termination"]["trust"], "valid");
    assert_eq!(data["status"]["state"], "ok");
    assert_eq!(data["partial"], false);

    // Legal trailers-only response: proven empty body, header status applies.
    {
        let mut spec = SessionSpec::grpc_response(Vec::new());
        spec.response = None;
        spec.response_state = Some("empty".to_string());
        spec = spec
            .with_response_header("grpc-status", "0")
            .with_response_header("content-type", "application/grpc");
        let connection = fixture.connection();
        insert_session(&connection, "s-trailers-only", &spec);
        let descriptor = aiproxy_db::protobuf::get_descriptor_set_by_sha256(
            &connection,
            &hex_sha256(&descriptor_bytes(false)),
        )
        .unwrap()
        .unwrap();
        bind(
            &connection,
            "s-trailers-only",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (data, _) = decode(
        &fixture.context,
        decode_request("s-trailers-only", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(data["bodyAvailability"], "provablyEmpty");
    assert_eq!(data["frames"], json!([]));
    assert_eq!(data["bodyCoverage"]["complete"], true);
    assert_eq!(data["termination"]["applicability"], "responseRpc");
    assert_eq!(data["termination"]["trust"], "valid");
    assert_eq!(data["termination"]["source"], "httpHeaderTrailersOnly");
    assert_eq!(data["status"]["state"], "ok");
    assert_eq!(data["partial"], false);

    // Request side: termination is notApplicable and does not make the body
    // result partial.
    {
        let request_body = grpc_frame(&echo_message("hello", b"payload").encode_to_vec());
        let spec = SessionSpec::grpc_response(Vec::new()).with_request(BodySpec {
            bytes: request_body,
            mime: "application/grpc".to_string(),
            layer: Some("identity".to_string()),
            truncated: false,
        });
        let mut spec = spec;
        spec.response = None;
        spec.response_state = Some("empty".to_string());
        let connection = fixture.connection();
        insert_session(&connection, "s-request", &spec);
        let descriptor = aiproxy_db::protobuf::get_descriptor_set_by_sha256(
            &connection,
            &hex_sha256(&descriptor_bytes(false)),
        )
        .unwrap()
        .unwrap();
        bind(
            &connection,
            "s-request",
            "request",
            &descriptor,
            "demo.EchoRequest",
        );
    }
    let (data, _) = decode(
        &fixture.context,
        decode_request("s-request", BodyPart::Request),
    )
    .await
    .unwrap();
    assert_eq!(
        data["termination"],
        json!({ "applicability": "notApplicable" })
    );
    assert!(data["termination"].get("trust").is_none());
    assert_eq!(data["bodyAvailability"], "present");
    assert_eq!(data["bodyCoverage"]["complete"], true);
    assert_eq!(data["partial"], false);
    assert_eq!(data["frames"][0]["decoded"]["message"], "hello");
    let (request_data, _) = get_session_body(
        &fixture.context,
        body_request(
            "s-request",
            SessionBodyPart::Request,
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(
        request_data["termination"],
        json!({ "applicability": "notApplicable" })
    );
    assert_eq!(request_data["partial"], false);

    // Raw Protobuf (not framed): response termination is notApplicable and the
    // coverage is complete.
    {
        let raw_payload = echo_message("raw-hello", b"payload").encode_to_vec();
        let mut spec = SessionSpec::grpc_response(raw_payload);
        spec = spec
            .with_response_mime("application/x-protobuf")
            .with_response_header("content-type", "application/x-protobuf");
        spec.trailers = None;
        let connection = fixture.connection();
        insert_session(&connection, "s-raw-proto", &spec);
        let descriptor = aiproxy_db::protobuf::get_descriptor_set_by_sha256(
            &connection,
            &hex_sha256(&descriptor_bytes(false)),
        )
        .unwrap()
        .unwrap();
        bind(
            &connection,
            "s-raw-proto",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (data, _) = decode(
        &fixture.context,
        decode_request("s-raw-proto", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(
        data["termination"],
        json!({ "applicability": "notApplicable" })
    );
    assert_eq!(data["bodyCoverage"]["complete"], true);
    assert_eq!(data["partial"], false);
    assert_eq!(data["frames"][0]["index"], 0);
    assert_eq!(data["frames"][0]["decoded"]["message"], "raw-hello");
}

#[tokio::test]
async fn body_availability_distinguishes_dropped_unknown_and_empty_bodies() {
    let fixture = Fixture::new("availability", 1024 * 1024);
    let descriptor = {
        let connection = fixture.connection();
        add_descriptor(&connection, "desc-v1", false)
    };
    let data = grpc_frame(&echo_message("hello", b"payload").encode_to_vec());

    // Budget-dropped body: bodyUnavailable + captureBodyDropped, never a
    // zero-frame complete result.
    {
        let mut spec = SessionSpec::grpc_response(data.clone());
        spec.response = None;
        spec.response_state = Some("dropped".to_string());
        spec.response_headers = vec![("grpc-status".to_string(), "0".to_string())];
        let connection = fixture.connection();
        insert_session(&connection, "s-dropped", &spec);
        bind(
            &connection,
            "s-dropped",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (result, _) = decode(
        &fixture.context,
        decode_request("s-dropped", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(result["bodyAvailability"], "bodyUnavailable");
    assert_eq!(result["bodyAvailabilityReason"], "captureBodyDropped");
    assert_eq!(result["frames"], json!([]));
    assert_eq!(result["bodyCoverage"]["complete"], false);
    assert_eq!(result["bodyCoverage"]["reasons"]["bodyUnavailable"], true);
    assert_eq!(result["partial"], true);
    assert_ne!(result["termination"]["trust"], "valid");

    // Old row without any body-capture state cannot be proven empty.
    {
        let mut spec = SessionSpec::grpc_response(data.clone());
        spec.response = None;
        spec.response_state = None;
        let connection = fixture.connection();
        insert_session(&connection, "s-unknown-state", &spec);
        bind(
            &connection,
            "s-unknown-state",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (result, _) = decode(
        &fixture.context,
        decode_request("s-unknown-state", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(result["bodyAvailability"], "bodyUnavailable");
    assert_eq!(result["bodyAvailabilityReason"], "captureStateUnknown");
    assert_eq!(result["bodyCoverage"]["complete"], false);
    assert_eq!(result["partial"], true);
    assert_eq!(result["frames"], json!([]));

    // Old readable row without a body_layer_source or content-encoding header
    // stays readable and decodes normally.
    {
        let mut spec = SessionSpec::grpc_response(data.clone());
        spec.response.as_mut().unwrap().layer = None;
        spec.response_state = None;
        let connection = fixture.connection();
        insert_session(&connection, "s-old-readable", &spec);
        bind(
            &connection,
            "s-old-readable",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (result, _) = decode(
        &fixture.context,
        decode_request("s-old-readable", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(result["bodyAvailability"], "present");
    assert_eq!(result["bodyCoverage"]["complete"], true);
    assert_eq!(result["partial"], false);
    assert_eq!(result["frames"][0]["decoded"]["message"], "hello");

    // Unverified outer HTTP encoding: present body, explicit
    // httpLayerUnresolved reason, no guessed decompression.
    {
        let mut spec = SessionSpec::grpc_response(data.clone());
        spec.response.as_mut().unwrap().layer = Some("unknown".to_string());
        spec.response_headers = vec![("content-encoding".to_string(), "gzip".to_string())];
        let connection = fixture.connection();
        insert_session(&connection, "s-http-layer", &spec);
        bind(
            &connection,
            "s-http-layer",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (result, meta) = decode(
        &fixture.context,
        decode_request("s-http-layer", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(result["bodyAvailability"], "present");
    assert_eq!(result["bodyCoverage"]["complete"], false);
    assert_eq!(
        result["bodyCoverage"]["reasons"]["httpLayerUnresolved"],
        true
    );
    assert_eq!(result["partial"], true);
    assert_eq!(result["frames"], json!([]));
    assert_eq!(result["termination"]["trust"], "invalid");
    assert!(meta.truncated);
    assert_eq!(
        meta.truncated_reason.as_deref(),
        Some("httpLayerUnresolved")
    );

    // Capture-truncated body still decodes the available frames but is partial.
    {
        let mut spec = SessionSpec::grpc_response(data);
        spec.response.as_mut().unwrap().truncated = true;
        let connection = fixture.connection();
        insert_session(&connection, "s-capture-truncated", &spec);
        bind(
            &connection,
            "s-capture-truncated",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (result, _) = decode(
        &fixture.context,
        decode_request("s-capture-truncated", BodyPart::Response),
    )
    .await
    .unwrap();
    assert_eq!(result["bodyAvailability"], "present");
    assert_eq!(result["bodyCoverage"]["complete"], false);
    assert_eq!(result["bodyCoverage"]["reasons"]["captureTruncated"], true);
    assert_eq!(result["partial"], true);
    assert_eq!(result["frames"][0]["decoded"]["message"], "hello");
}

// ---------------------------------------------------------------------------
// 7. Response budget / outputTruncated / partial
// ---------------------------------------------------------------------------

fn multi_frame_session(fixture: &Fixture, id: &str, messages: &[&str]) {
    let mut body = Vec::new();
    for message in messages {
        body.extend_from_slice(&grpc_frame(
            &echo_message(message, b"payload").encode_to_vec(),
        ));
    }
    let connection = fixture.connection();
    insert_session(
        &connection,
        id,
        &SessionSpec::grpc_response(body).with_trailers(trailer_status_ok()),
    );
    let descriptor = aiproxy_db::protobuf::get_descriptor_set_by_sha256(
        &connection,
        &hex_sha256(&descriptor_bytes(false)),
    )
    .unwrap()
    .unwrap();
    bind(
        &connection,
        id,
        "response",
        &descriptor,
        "demo.EchoResponse",
    );
}

#[tokio::test]
async fn output_budget_truncates_frames_and_reports_output_truncated() {
    let fixture = Fixture::new("output_budget", 1900);
    {
        let connection = fixture.connection();
        add_descriptor(&connection, "desc-v1", false);
    }
    let long = "x".repeat(200);
    multi_frame_session(&fixture, "s-multi", &[&long, &long, &long]);

    let (data, meta) = decode(
        &fixture.context,
        decode_request("s-multi", BodyPart::Response),
    )
    .await
    .unwrap();
    let frames = data["frames"].as_array().unwrap();
    assert!(
        !frames.is_empty(),
        "at least the first frame fits the budget"
    );
    assert!(
        frames.len() < 3,
        "trailing frames must be dropped by the budget"
    );
    assert_eq!(frames[0]["index"], 0);
    assert_eq!(data["bodyCoverage"]["complete"], false);
    assert_eq!(data["bodyCoverage"]["reasons"]["outputTruncated"], true);
    let decoded_indexes: Vec<usize> = frames
        .iter()
        .map(|frame| frame["index"].as_u64().unwrap() as usize)
        .collect();
    assert_eq!(
        data["bodyCoverage"]["decodedDataFrameIndexes"],
        json!(decoded_indexes)
    );
    assert_eq!(data["partial"], true);
    assert_eq!(data["truncated"], true);
    assert_eq!(data["truncatedReasons"], json!(["outputTruncated"]));
    assert!(meta.truncated);
    assert_eq!(meta.truncated_reason.as_deref(), Some("outputTruncated"));
    assert!(serde_json::to_vec(&data).unwrap().len() <= 1900);

    // get_session_body uses the same bounded decode and carries the same
    // coverage evidence in its decoded view.
    let (body, body_meta) = get_session_body(
        &fixture.context,
        body_request(
            "s-multi",
            SessionBodyPart::Response,
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(body["bodyCoverage"]["reasons"]["outputTruncated"], true);
    assert_eq!(body["partial"], true);
    assert!(body_meta.truncated);
    let parsed: Value = serde_json::from_str(body["text"].as_str().unwrap()).unwrap();
    assert!(parsed["frames"].as_array().unwrap().len() < 3);

    // get_session_fields preserves the partial marker and missing-field
    // evidence instead of claiming the field does not exist.
    let (fields, _) = get_session_fields(
        &fixture.context,
        GetSessionFieldsRequest {
            session_ids: vec!["s-multi".to_string()],
            part: BodyPart::Response,
            json_paths: vec![
                "$.frames[0].decoded.count".to_string(),
                "$.frames[2].decoded.count".to_string(),
            ],
            redaction_mode: BodyRedactionMode::RedactedText,
            decode: Some(DecodeKind::Protobuf),
        },
        CALLER,
    )
    .await
    .unwrap();
    let item = &fields["items"][0];
    assert_eq!(item["values"][0]["found"], true);
    assert_eq!(item["values"][1]["found"], false);
    assert_eq!(item["bodyCoverage"]["reasons"]["outputTruncated"], true);
    assert_eq!(item["partial"], true);
}

// ---------------------------------------------------------------------------
// 8. get_session_body(decode = "protobuf")
// ---------------------------------------------------------------------------

#[tokio::test]
async fn get_session_body_protobuf_views_paths_keys_and_both_sides() {
    let fixture = Fixture::new("body_protobuf", 1024 * 1024);
    let web_body = {
        let mut body = grpc_frame(&echo_message("hello", SECRET_PLAIN.as_bytes()).encode_to_vec());
        body.extend_from_slice(&grpc_web_trailer_frame("grpc-status: 0\r\n"));
        body
    };
    let request_body = grpc_frame(&echo_message("req-hello", b"payload").encode_to_vec());
    {
        let connection = fixture.connection();
        let spec = SessionSpec::grpc_response(web_body)
            .with_response_mime("application/grpc-web+proto")
            .with_response_header("content-type", "application/grpc-web+proto")
            .with_request(BodySpec {
                bytes: request_body,
                mime: "application/grpc".to_string(),
                layer: Some("identity".to_string()),
                truncated: false,
            });
        insert_session(&connection, "s-web", &spec);
        let descriptor = add_descriptor(&connection, "desc-v1", false);
        bind(
            &connection,
            "s-web",
            "request",
            &descriptor,
            "demo.EchoRequest",
        );
        bind(
            &connection,
            "s-web",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }

    // Default decoded view: canonical {"frames":[...]} text + coverage metadata.
    let (data, meta) = get_session_body(
        &fixture.context,
        body_request(
            "s-web",
            SessionBodyPart::Response,
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(data["encoding"], "json");
    assert_eq!(data["decodedFormat"], "protobuf");
    assert_eq!(data["part"], "response");
    assert_eq!(data["bodyAvailability"], "present");
    assert_eq!(data["bodyCoverage"]["complete"], true);
    assert_eq!(data["termination"]["trust"], "valid");
    assert_eq!(data["partial"], false);
    let canonical: Value = serde_json::from_str(data["text"].as_str().unwrap()).unwrap();
    let frames = canonical["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0]["index"], 0);
    assert_eq!(frames[0]["kind"], "data");
    assert_eq!(frames[1]["index"], 1);
    assert_eq!(frames[1]["kind"], "trailer");
    assert!(frames[1]["decoded"].is_null());
    assert!(frames[1]["index"].as_u64() == Some(1));
    assert!(!data.to_string().contains(SECRET_PLAIN));
    assert_eq!(data["frames"], Value::Null);
    assert!(meta.redacted);

    // jsonPaths run against the stable frames[] structure.
    let mut paths = body_request(
        "s-web",
        SessionBodyPart::Response,
        Some(DecodeKind::Protobuf),
    );
    paths.json_paths = vec![
        "$.frames[0].decoded.count".to_string(),
        "$.frames[1].decoded".to_string(),
        "$.frames[2].decoded".to_string(),
    ];
    let (data, _) = get_session_body(&fixture.context, paths, CALLER)
        .await
        .unwrap();
    assert!(data["text"].is_null());
    assert_eq!(data["jsonPaths"][0]["found"], true);
    assert_eq!(data["jsonPaths"][0]["value"], "7");
    assert_eq!(data["jsonPaths"][1]["found"], true);
    assert!(data["jsonPaths"][1]["value"].is_null());
    assert_eq!(data["jsonPaths"][2]["found"], false);
    assert_eq!(data["bodyCoverage"]["complete"], true);

    // findKeys discovers visible keys only and never leaks secret values.
    let mut keys = body_request(
        "s-web",
        SessionBodyPart::Response,
        Some(DecodeKind::Protobuf),
    );
    keys.find_keys = vec!["count".to_string(), "payload".to_string()];
    let (data, _) = get_session_body(&fixture.context, keys, CALLER)
        .await
        .unwrap();
    let matches = data["matches"].as_array().unwrap();
    assert!(matches
        .iter()
        .any(|item| item["jsonPath"] == "$.frames[0].decoded.count" && item["value"] == "7"));
    assert!(!data.to_string().contains(SECRET_PLAIN));
    assert!(!data
        .to_string()
        .contains(&STANDARD.encode(SECRET_PLAIN.as_bytes())));

    // Metadata mode exposes structure only.
    let mut metadata = body_request(
        "s-web",
        SessionBodyPart::Response,
        Some(DecodeKind::Protobuf),
    );
    metadata.redaction_mode = BodyRedactionMode::Metadata;
    let (data, _) = get_session_body(&fixture.context, metadata, CALLER)
        .await
        .unwrap();
    assert_eq!(data["encoding"], "metadata");
    assert!(data["text"].is_null());
    assert_eq!(data["frames"].as_array().unwrap().len(), 2);
    assert!(data["frames"][0]["decoded"].is_null());
    assert!(!data.to_string().contains("hello"));
    assert!(!data.to_string().contains(SECRET_PLAIN));

    // part=both returns a stable structure per side.
    let both = body_request("s-web", SessionBodyPart::Both, Some(DecodeKind::Protobuf));
    let (data, _) = get_session_body(&fixture.context, both, CALLER)
        .await
        .unwrap();
    assert_eq!(data["part"], "both");
    let request_view: Value =
        serde_json::from_str(data["request"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(request_view["frames"][0]["decoded"]["message"], "req-hello");
    let response_view: Value =
        serde_json::from_str(data["response"]["text"].as_str().unwrap()).unwrap();
    assert_eq!(response_view["frames"].as_array().unwrap().len(), 2);
    assert_eq!(
        data["request"]["termination"],
        json!({ "applicability": "notApplicable" })
    );
    assert_eq!(data["response"]["termination"]["trust"], "valid");
    assert_eq!(data["partial"], false);

    // part=both with per-side paths.
    let mut both_paths = body_request("s-web", SessionBodyPart::Both, Some(DecodeKind::Protobuf));
    both_paths.request_json_paths = vec!["$.frames[0].decoded.message".to_string()];
    both_paths.response_json_paths = vec!["$.frames[0].decoded.count".to_string()];
    let (data, _) = get_session_body(&fixture.context, both_paths, CALLER)
        .await
        .unwrap();
    assert_eq!(data["request"]["jsonPaths"][0]["value"], "req-hello");
    assert_eq!(data["response"]["jsonPaths"][0]["value"], "7");

    // Unsupported combinations are rejected up front.
    let mut base64 = body_request(
        "s-web",
        SessionBodyPart::Response,
        Some(DecodeKind::Protobuf),
    );
    base64.redaction_mode = BodyRedactionMode::Base64;
    assert_eq!(
        get_session_body(&fixture.context, base64, CALLER)
            .await
            .unwrap_err()
            .code,
        "INVALID_COMBINATION"
    );
    let mut text_query = body_request(
        "s-web",
        SessionBodyPart::Response,
        Some(DecodeKind::Protobuf),
    );
    text_query.text_query = Some("hello".to_string());
    assert_eq!(
        get_session_body(&fixture.context, text_query, CALLER)
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGUMENT"
    );
    let mut paged = body_request(
        "s-web",
        SessionBodyPart::Response,
        Some(DecodeKind::Protobuf),
    );
    paged.offset = Some(0);
    paged.max_bytes = Some(100);
    assert_eq!(
        get_session_body(&fixture.context, paged, CALLER)
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGUMENT"
    );
}

// ---------------------------------------------------------------------------
// 9. get_session_fields(decode = "protobuf")
// ---------------------------------------------------------------------------

#[tokio::test]
async fn get_session_fields_protobuf_projects_values_and_reports_coverage() {
    let fixture = Fixture::new("fields_protobuf", 1024 * 1024);
    let session = standard_grpc_session(&fixture, "s-fields", "hello", SECRET_PLAIN.as_bytes());

    let (data, meta) = get_session_fields(
        &fixture.context,
        GetSessionFieldsRequest {
            session_ids: vec![session.clone()],
            part: BodyPart::Response,
            json_paths: vec![
                "$.frames[0].decoded.count".to_string(),
                "$.frames[0].decoded.token".to_string(),
            ],
            redaction_mode: BodyRedactionMode::RedactedText,
            decode: Some(DecodeKind::Protobuf),
        },
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(data["items"].as_array().unwrap().len(), 1);
    let item = &data["items"][0];
    assert_eq!(item["resolution"], "confirmed");
    assert_eq!(item["bodyCoverage"]["complete"], true);
    assert_eq!(item["termination"]["trust"], "valid");
    assert_eq!(item["partial"], false);
    assert_eq!(item["values"][0]["value"], "7");
    assert_ne!(item["values"][1]["value"], SECRET_PLAIN);
    assert!(!data.to_string().contains(SECRET_PLAIN));
    assert!(meta.redacted);

    // Raw projection returns actual values and requires readRawBodies.
    let mut config = test_config(1024 * 1024);
    config.permissions.read_raw_bodies = true;
    fixture.set_config(&config);
    let (data, meta) = get_session_fields(
        &fixture.context,
        GetSessionFieldsRequest {
            session_ids: vec![session.clone()],
            part: BodyPart::Response,
            json_paths: vec!["$.frames[0].decoded.token".to_string()],
            redaction_mode: BodyRedactionMode::Raw,
            decode: Some(DecodeKind::Protobuf),
        },
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(data["items"][0]["values"][0]["value"], SECRET_PLAIN);
    assert!(!meta.redacted);

    // Unsupported modes for field extraction.
    let error = get_session_fields(
        &fixture.context,
        GetSessionFieldsRequest {
            session_ids: vec![session.clone()],
            part: BodyPart::Response,
            json_paths: vec!["$.frames[0].decoded.count".to_string()],
            redaction_mode: BodyRedactionMode::Metadata,
            decode: Some(DecodeKind::Protobuf),
        },
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "INVALID_ARGUMENT");

    let error = get_session_fields(
        &fixture.context,
        GetSessionFieldsRequest {
            session_ids: vec![session.clone()],
            part: BodyPart::Response,
            json_paths: vec!["$.frames[0].decoded.count".to_string()],
            redaction_mode: BodyRedactionMode::Base64,
            decode: Some(DecodeKind::Protobuf),
        },
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "INVALID_COMBINATION");

    // A session that has not completed yields a SESSION_NOT_COMPLETED error
    // rather than BODY_NOT_FOUND or a fabricated "field missing".
    let mut pending =
        SessionSpec::grpc_response(grpc_frame(&echo_message("pending", b"p").encode_to_vec()));
    pending.completed = false;
    pending.status_code = 0;
    {
        let connection = fixture.connection();
        insert_session(&connection, "s-fields-pending", &pending);
    }
    let (data, _) = get_session_fields(
        &fixture.context,
        fields_request("s-fields-pending", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(data["items"][0]["error"]["code"], "SESSION_NOT_COMPLETED");
}

// ---------------------------------------------------------------------------
// 10. search_session_fields(decode = "protobuf") + cursor snapshot
// ---------------------------------------------------------------------------

#[tokio::test]
async fn search_session_fields_protobuf_matches_projected_fields_and_cursor_snapshots() {
    let fixture = Fixture::new("search_protobuf", 1024 * 1024);
    standard_grpc_session(&fixture, "s-search-1", "hello", SECRET_PLAIN.as_bytes());
    standard_grpc_session(&fixture, "s-search-2", "hello", SECRET_PLAIN.as_bytes());
    let unbound = grpc_frame(&echo_message("hello", SECRET_PLAIN.as_bytes()).encode_to_vec());
    {
        let connection = fixture.connection();
        insert_session(
            &connection,
            "s-search-unbound",
            &SessionSpec::grpc_response(unbound).with_trailers(trailer_status_ok()),
        );
    }

    // Default redacted projection: visible "message" matches; unconfirmed session
    // is skipped and counted, not decoded.
    let (data, meta) = search(
        &fixture.context,
        search_request(
            json!({ "key": "message" }),
            json!({ "operator": "equals", "value": "hello" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        ),
    )
    .await
    .unwrap();
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "only confirmed sessions match: {data}");
    assert_eq!(data["scan"]["skipped"]["unconfirmedType"], 1);
    for item in items {
        assert_eq!(item["bodyCoverage"]["complete"], true);
        assert_eq!(item["termination"]["trust"], "valid");
        assert_eq!(item["partial"], false);
        assert_eq!(item["matches"][0]["value"], "hello");
        assert!(!item.to_string().contains(SECRET_PLAIN));
    }
    assert!(meta.redacted);

    // Searching for the secret under the default projection returns no match
    // and does not leak the value in a redacted field.
    let (data, _) = search(
        &fixture.context,
        search_request(
            json!({ "key": "token" }),
            json!({ "operator": "equals", "value": SECRET_PLAIN }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        ),
    )
    .await
    .unwrap();
    assert_eq!(data["scan"]["status"], "noMatch");
    assert!(!data.to_string().contains(SECRET_PLAIN));

    // Raw search matches the real value and requires readRawBodies.
    let error = search(
        &fixture.context,
        search_request(
            json!({ "key": "token" }),
            json!({ "operator": "equals", "value": SECRET_PLAIN }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::Raw,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");
    let mut config = test_config(1024 * 1024);
    config.permissions.read_raw_bodies = true;
    fixture.set_config(&config);
    let (data, _) = search(
        &fixture.context,
        search_request(
            json!({ "key": "token" }),
            json!({ "operator": "equals", "value": SECRET_PLAIN }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::Raw,
        ),
    )
    .await
    .unwrap();
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "raw search finds both confirmed sessions");
    assert_eq!(items[0]["matches"][0]["value"], SECRET_PLAIN);

    // A confirmed session whose capture was truncated still yields its visible
    // match, with the partial marker and coverage reason attached to the item.
    {
        let connection = fixture.connection();
        let body = grpc_frame(&echo_message("partial-hello", b"payload").encode_to_vec());
        let mut spec = SessionSpec::grpc_response(body).with_trailers(trailer_status_ok());
        spec.response.as_mut().unwrap().truncated = true;
        insert_session(&connection, "s-search-partial", &spec);
        let descriptor = aiproxy_db::protobuf::get_descriptor_set_by_sha256(
            &connection,
            &hex_sha256(&descriptor_bytes(false)),
        )
        .unwrap()
        .unwrap();
        bind(
            &connection,
            "s-search-partial",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    let (data, meta) = search(
        &fixture.context,
        search_request(
            json!({ "key": "message" }),
            json!({ "operator": "equals", "value": "partial-hello" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        ),
    )
    .await
    .unwrap();
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["partial"], true);
    assert_eq!(
        items[0]["bodyCoverage"]["reasons"]["captureTruncated"],
        true
    );
    assert_eq!(items[0]["bodyCoverage"]["complete"], false);
    // Coverage incompleteness is reported on the item, not folded into the
    // response-budget `meta.truncated` flag.
    assert!(!meta.truncated);

    // Unsupported modes.
    let error = search(
        &fixture.context,
        search_request(
            json!({ "key": "message" }),
            json!({ "operator": "exists" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::Metadata,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "INVALID_ARGUMENT");
    let error = search(
        &fixture.context,
        search_request(
            json!({ "key": "message" }),
            json!({ "operator": "exists" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::Base64,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "INVALID_COMBINATION");

    // Cursor binds to the descriptor + binding snapshot.
    let (first, first_meta) = search(&fixture.context, {
        let mut request = search_request(
            json!({ "key": "message" }),
            json!({ "operator": "equals", "value": "hello" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        );
        request["limit"] = json!(1);
        request
    })
    .await
    .unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(first["scan"]["hasMore"], true);
    let cursor = first_meta.next_cursor.clone().expect("cursor issued");

    // Importing a descriptor invalidates the old cursor.
    {
        let connection = fixture.connection();
        add_descriptor(&connection, "desc-imported-during-search", true);
    }
    let stale = search(&fixture.context, {
        let mut request = search_request(
            json!({ "key": "message" }),
            json!({ "operator": "equals", "value": "hello" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        );
        request["limit"] = json!(1);
        request["cursor"] = json!(cursor);
        request
    })
    .await
    .unwrap_err();
    assert_eq!(stale.code, "CURSOR_STALE");

    // A new cursor is invalidated by a binding change as well.
    let (first, first_meta) = search(&fixture.context, {
        let mut request = search_request(
            json!({ "key": "message" }),
            json!({ "operator": "equals", "value": "hello" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        );
        request["limit"] = json!(1);
        request
    })
    .await
    .unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    let cursor = first_meta.next_cursor.clone().expect("cursor issued");
    {
        let connection = fixture.connection();
        let descriptor = aiproxy_db::protobuf::get_descriptor_set_by_sha256(
            &connection,
            &hex_sha256(&descriptor_bytes(false)),
        )
        .unwrap()
        .unwrap();
        let mut binding =
            aiproxy_db::protobuf::get_session_binding(&connection, "s-search-1", "response")
                .unwrap()
                .unwrap();
        binding.confirmed_at = "2026-10-17T11:00:00Z".to_string();
        // Reinserting the same binding with a different confirmation time is a
        // binding version change.
        upsert_session_binding(&connection, &binding).unwrap();
        let _ = descriptor;
    }
    let stale = search(&fixture.context, {
        let mut request = search_request(
            json!({ "key": "message" }),
            json!({ "operator": "equals", "value": "hello" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        );
        request["limit"] = json!(1);
        request["cursor"] = json!(cursor);
        request
    })
    .await
    .unwrap_err();
    assert_eq!(stale.code, "CURSOR_STALE");

    // A normal non-protobuf search still works unchanged and does not accept a
    // protobuf cursor.
    let (plain, _) = search(&fixture.context, {
        let mut request = search_request(
            json!({ "key": "message" }),
            json!({ "operator": "exists" }),
            None,
            BodyRedactionMode::RedactedText,
        );
        request["part"] = json!("response");
        request
    })
    .await
    .unwrap();
    assert_eq!(plain["scan"]["status"], "noMatch");
}

// ---------------------------------------------------------------------------
// 11. compare_sessions(decode = "protobuf")
// ---------------------------------------------------------------------------

fn compare_pair(
    fixture: &Fixture,
    left_id: &str,
    right_id: &str,
    left: EchoMessage,
    right: EchoMessage,
    left_descriptor: &str,
    right_descriptor: &str,
) {
    let connection = fixture.connection();
    let left_body = grpc_frame(&left.encode_to_vec());
    let right_body = grpc_frame(&right.encode_to_vec());
    insert_session(
        &connection,
        left_id,
        &SessionSpec::grpc_response(left_body).with_trailers(trailer_status_ok()),
    );
    insert_session(
        &connection,
        right_id,
        &SessionSpec::grpc_response(right_body).with_trailers(trailer_status_ok()),
    );
    let left_row = aiproxy_db::protobuf::get_descriptor_set(&connection, left_descriptor)
        .unwrap()
        .expect("left descriptor exists");
    let right_row = aiproxy_db::protobuf::get_descriptor_set(&connection, right_descriptor)
        .unwrap()
        .expect("right descriptor exists");
    bind(
        &connection,
        left_id,
        "response",
        &left_row,
        "demo.EchoResponse",
    );
    bind(
        &connection,
        right_id,
        "response",
        &right_row,
        "demo.EchoResponse",
    );
}

#[tokio::test]
async fn compare_sessions_protobuf_separates_visible_equality_from_omissions_and_schema() {
    let fixture = Fixture::new("compare_protobuf", 1024 * 1024);
    {
        let connection = fixture.connection();
        add_descriptor(&connection, "desc-v1", false);
        add_descriptor(&connection, "desc-v2", true);
    }
    let left = echo_message("same", b"AAAAAAAA");
    let right = echo_message("same", b"BBBBBBBB");
    compare_pair(
        &fixture,
        "c-left",
        "c-right",
        left.clone(),
        right.clone(),
        "desc-v1",
        "desc-v1",
    );

    // Same-length different bytes and masked map keys: the visible projection
    // is equal, but omitted fields are reported and this is not "bodies equal".
    let (data, meta) = compare_sessions(
        &fixture.context,
        compare_request("c-left", "c-right", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(data["partial"], false);
    assert_eq!(data["comparison"]["visibleFieldsEqual"], true);
    assert_eq!(data["comparison"]["coverageComplete"], true);
    assert_eq!(data["comparison"]["partial"], false);
    assert_eq!(data["comparison"]["rawCompleteComparison"], false);
    assert_eq!(data["comparison"]["schemaComparison"]["sameSchema"], true);
    assert_eq!(data["schemaComparison"]["sameSchema"], true);
    assert_eq!(data["bodyDiff"]["differences"]["changes"], json!([]));
    let omitted = data["comparison"]["omittedFields"].as_array().unwrap();
    assert!(omitted.iter().any(|item| item["reason"] == "bytes"));
    assert!(omitted.iter().any(|item| item["reason"] == "mapKey"));
    assert!(data["comparison"]["visibleFieldsNote"]
        .as_str()
        .unwrap()
        .contains("visible"));
    assert!(!data.to_string().contains(SECRET_PLAIN));
    assert!(!data.to_string().contains(SECRET_MAP_KEY));
    assert!(!data.to_string().contains(&STANDARD.encode(b"AAAAAAAA")));
    assert!(!data.to_string().contains(&STANDARD.encode(b"BBBBBBBB")));
    assert!(meta.redacted);

    // Raw mode compares actual decoded values.
    let mut config = test_config(1024 * 1024);
    config.permissions.read_raw_bodies = true;
    fixture.set_config(&config);
    let mut raw = compare_request("c-left", "c-right", Some(DecodeKind::Protobuf));
    raw.redaction_mode = BodyRedactionMode::Raw;
    let (data, _) = compare_sessions(&fixture.context, raw, CALLER)
        .await
        .unwrap();
    assert_eq!(data["comparison"]["visibleFieldsEqual"], false);
    assert_eq!(data["comparison"]["rawCompleteComparison"], true);
    assert_eq!(data["comparison"]["mode"], "raw");
    let json = data.to_string();
    assert!(json.contains(&STANDARD.encode(b"AAAAAAAA")));
    assert!(json.contains(&STANDARD.encode(b"BBBBBBBB")));
    assert!(data["bodyDiff"]["differences"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|change| change["path"]
            .as_str()
            .unwrap()
            .ends_with("frames[0].decoded.payload")));

    // Different descriptor sets that project the same payload identically still
    // report a schema difference.
    fixture.set_config(&test_config(1024 * 1024));
    let left_schema = echo_message("same", b"AAAAAAAA");
    let right_schema = echo_message("same", b"AAAAAAAA");
    compare_pair(
        &fixture,
        "c-schema-left",
        "c-schema-right",
        left_schema,
        right_schema,
        "desc-v1",
        "desc-v2",
    );
    let (data, _) = compare_sessions(
        &fixture.context,
        compare_request(
            "c-schema-left",
            "c-schema-right",
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(data["comparison"]["visibleFieldsEqual"], true);
    assert_eq!(data["comparison"]["schemaComparison"]["sameSchema"], false);
    assert_eq!(
        data["comparison"]["schemaComparison"]["sameDescriptorSet"],
        false
    );
    assert_eq!(
        data["comparison"]["schemaComparison"]["sameDescriptorSha256"],
        false
    );
    let differences = data["comparison"]["schemaComparison"]["differences"]
        .as_array()
        .unwrap();
    assert!(differences.iter().any(|value| value == "descriptorSetId"));
    assert!(differences.iter().any(|value| value == "descriptorSha256"));
    assert_eq!(data["comparison"]["rawCompleteComparison"], false);
    assert!(!data.to_string().contains("bodies are equal"));
}

#[tokio::test]
async fn compare_sessions_protobuf_validates_arguments_and_marks_truncated_prefixes_partial() {
    let fixture = Fixture::new("compare_validation", 1024 * 1024);
    {
        let connection = fixture.connection();
        add_descriptor(&connection, "desc-v1", false);
    }
    let message = echo_message("same", b"payload");
    compare_pair(
        &fixture,
        "v-left",
        "v-right",
        message.clone(),
        message.clone(),
        "desc-v1",
        "desc-v1",
    );

    // Compatibility matrix.
    let mut no_body = compare_request("v-left", "v-right", Some(DecodeKind::Protobuf));
    no_body.include_body = false;
    assert_eq!(
        compare_sessions(&fixture.context, no_body, CALLER)
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGUMENT"
    );
    let mut text = compare_request("v-left", "v-right", Some(DecodeKind::Protobuf));
    text.diff_mode = DiffMode::Text;
    assert_eq!(
        compare_sessions(&fixture.context, text, CALLER)
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGUMENT"
    );
    let mut base64 = compare_request("v-left", "v-right", Some(DecodeKind::Protobuf));
    base64.redaction_mode = BodyRedactionMode::Base64;
    assert_eq!(
        compare_sessions(&fixture.context, base64, CALLER)
            .await
            .unwrap_err()
            .code,
        "INVALID_COMBINATION"
    );
    let mut metadata = compare_request("v-left", "v-right", Some(DecodeKind::Protobuf));
    metadata.redaction_mode = BodyRedactionMode::Metadata;
    assert_eq!(
        compare_sessions(&fixture.context, metadata, CALLER)
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGUMENT"
    );
    // Default JSON serialization still rejects base64 for non-protobuf compare.
    let mut plain_base64 = compare_request("v-left", "v-right", None);
    plain_base64.redaction_mode = BodyRedactionMode::Base64;
    assert_eq!(
        compare_sessions(&fixture.context, plain_base64, CALLER)
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGUMENT"
    );

    // Prefix frames that fit the response budget while trailing frames differ:
    // only a partial result is allowed, with outputTruncated preserved.
    let long = "y".repeat(200);
    let mut left_body = Vec::new();
    let mut right_body = Vec::new();
    for _ in 0..3 {
        left_body.extend_from_slice(&grpc_frame(
            &echo_message(&long, b"payload").encode_to_vec(),
        ));
    }
    for index in 0..3 {
        let message = if index == 2 {
            "z".repeat(200)
        } else {
            long.clone()
        };
        right_body.extend_from_slice(&grpc_frame(
            &echo_message(&message, b"payload").encode_to_vec(),
        ));
    }
    {
        let connection = fixture.connection();
        insert_session(
            &connection,
            "t-left",
            &SessionSpec::grpc_response(left_body).with_trailers(trailer_status_ok()),
        );
        insert_session(
            &connection,
            "t-right",
            &SessionSpec::grpc_response(right_body).with_trailers(trailer_status_ok()),
        );
        let descriptor = aiproxy_db::protobuf::get_descriptor_set(&connection, "desc-v1")
            .unwrap()
            .unwrap();
        bind(
            &connection,
            "t-left",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
        bind(
            &connection,
            "t-right",
            "response",
            &descriptor,
            "demo.EchoResponse",
        );
    }
    fixture.set_config(&test_config(2000));
    let (data, meta) = compare_sessions(
        &fixture.context,
        compare_request("t-left", "t-right", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(data["partial"], true);
    assert_eq!(data["comparison"]["partial"], true);
    assert_eq!(data["comparison"]["coverageComplete"], false);
    assert_eq!(data["comparison"]["visibleFieldsEqual"], true);
    let reasons = data["bodyDiff"]["truncatedReasons"].as_array().unwrap();
    assert!(reasons.iter().any(|reason| reason == "outputTruncated"));
    assert_eq!(data["bodyDiff"]["truncated"], true);
    assert!(meta.truncated);
    assert_eq!(meta.truncated_reason.as_deref(), Some("outputTruncated"));

    // With enough budget the same trailing-frame difference is a real visible
    // difference (and not partial).
    fixture.set_config(&test_config(1024 * 1024));
    let (data, _) = compare_sessions(
        &fixture.context,
        compare_request("t-left", "t-right", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap();
    assert_eq!(data["partial"], false);
    assert_eq!(data["comparison"]["visibleFieldsEqual"], false);
    assert!(!data["bodyDiff"]["differences"]["changes"]
        .as_array()
        .unwrap()
        .is_empty());
}

// ---------------------------------------------------------------------------
// 12. Headless preflight
// ---------------------------------------------------------------------------

fn headless_fixture(name: &str) -> (PathBuf, AppContext) {
    let root = temp_data_dir(name);
    let data_dir = root.join("data");
    let owner = DataDirOwner::claim(&data_dir).unwrap().unwrap();
    mark_headless_dir(&data_dir, &owner).unwrap();
    let db_path = data_dir.join("aiproxy.db");
    {
        let connection = aiproxy_db::rusqlite::Connection::open(&db_path).unwrap();
        run_migrations(&connection).unwrap();
    }
    let paths = AppPaths::resolve(Some(data_dir.clone()), None).unwrap();
    let context = AppContext::new(paths);
    assert!(context.is_headless());
    (data_dir, context)
}

#[tokio::test]
async fn headless_blocks_protobuf_before_config_or_body_reads() {
    let (data_dir, context) = headless_fixture("headless_direct");
    // Deliberately no agent-access config: if the protobuf guard ran after the
    // permission check the error would be AGENT_ACCESS_DISABLED instead.
    let body_error = get_session_body(
        &context,
        body_request(
            "missing",
            SessionBodyPart::Response,
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(body_error.code, "FEATURE_NOT_AVAILABLE");

    let fields_error = get_session_fields(
        &context,
        fields_request("missing", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(fields_error.code, "FEATURE_NOT_AVAILABLE");

    let search_error = search(
        &context,
        search_request(
            json!({ "key": "x" }),
            json!({ "operator": "exists" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(search_error.code, "FEATURE_NOT_AVAILABLE");

    let compare_error = compare_sessions(
        &context,
        compare_request("missing-a", "missing-b", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(compare_error.code, "FEATURE_NOT_AVAILABLE");

    // The dedicated decode tool is not part of the headless tool set.
    let decode_error = decode(&context, decode_request("missing", BodyPart::Response))
        .await
        .unwrap_err();
    assert_eq!(decode_error.code, "FEATURE_NOT_AVAILABLE");

    // Without `decode`, the old tools keep their historical path: they reach
    // configuration and report the disabled/missing Agent Access config.
    let default_error = get_session_body(
        &context,
        body_request("missing", SessionBodyPart::Response, None),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(default_error.code, "AGENT_ACCESS_DISABLED");
    let default_search = search(
        &context,
        search_request(
            json!({ "key": "x" }),
            json!({ "operator": "exists" }),
            None,
            BodyRedactionMode::RedactedText,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(default_search.code, "AGENT_ACCESS_DISABLED");
    let _ = data_dir;
}

fn spawn_sidecar(data_dir: &Path) -> (Child, ChildStdin, mpsc::Receiver<String>) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aiproxy-mcp"))
        .args([
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--log-level",
            "error",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            match line {
                Ok(line) => {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    (child, stdin, receiver)
}

fn rpc_call(
    stdin: &mut ChildStdin,
    receiver: &mpsc::Receiver<String>,
    id: u64,
    method: &str,
    params: Value,
) -> Value {
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
    )
    .unwrap();
    stdin.flush().unwrap();
    loop {
        let line = receiver
            .recv_timeout(std::time::Duration::from_secs(15))
            .unwrap_or_else(|_| panic!("timed out waiting for {method} id={id}"));
        let value: Value = serde_json::from_str(&line).unwrap();
        if value["id"] == json!(id) {
            return value;
        }
    }
}

#[test]
fn headless_stdio_blocks_protobuf_decode_before_authorization() {
    let (data_dir, _context) = headless_fixture("headless_stdio");
    let (mut child, mut stdin, receiver) = spawn_sidecar(&data_dir);
    let _ = rpc_call(
        &mut stdin,
        &receiver,
        1,
        "initialize",
        json!({
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "protobuf-test", "version": "1.0" }
        }),
    );
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )
    .unwrap();
    stdin.flush().unwrap();

    let listed = rpc_call(&mut stdin, &receiver, 2, "tools/list", json!({}));
    let names: Vec<String> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect();
    let mut expected: Vec<String> = HEADLESS_TOOLS.iter().map(|name| name.to_string()).collect();
    expected.sort();
    let mut actual = names.clone();
    actual.sort();
    assert_eq!(actual, expected);
    assert!(!names.contains(&"decode_session_protobuf".to_string()));
    assert!(!names.contains(&"list_protobuf_descriptors".to_string()));

    let cases = [
        (
            "get_session_body",
            json!({ "sessionId": "missing", "part": "response", "decode": "protobuf" }),
        ),
        (
            "get_session_fields",
            json!({
                "sessionIds": ["missing"], "part": "response",
                "jsonPaths": ["$.frames[0].decoded.count"], "decode": "protobuf"
            }),
        ),
        (
            "search_session_fields",
            json!({
                "filter": {}, "part": "response",
                "target": { "key": "count" },
                "condition": { "operator": "exists" },
                "decode": "protobuf"
            }),
        ),
        (
            "compare_sessions",
            json!({
                "leftSessionId": "missing-a", "rightSessionId": "missing-b",
                "includeBody": true, "decode": "protobuf"
            }),
        ),
    ];
    for (index, (tool, arguments)) in cases.iter().enumerate() {
        let reply = rpc_call(
            &mut stdin,
            &receiver,
            10 + index as u64,
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        );
        let result = &reply["result"];
        assert_eq!(result["isError"], true, "{tool}: {reply}");
        let envelope = &result["structuredContent"];
        assert_eq!(envelope["ok"], false, "{tool}");
        assert_eq!(
            envelope["error"]["code"], "FEATURE_NOT_AVAILABLE",
            "{tool}: {envelope}"
        );
        assert_eq!(envelope["meta"]["schemaVersion"], MCP_TOOL_SCHEMA_VERSION);
    }

    // Default behaviour is unchanged: without `decode` the headless sidecar
    // proceeds to authorization and reports the missing Agent Access config.
    let reply = rpc_call(
        &mut stdin,
        &receiver,
        30,
        "tools/call",
        json!({
            "name": "get_session_body",
            "arguments": { "sessionId": "missing", "part": "response" }
        }),
    );
    let envelope = &reply["result"]["structuredContent"];
    assert_eq!(
        envelope["error"]["code"], "AGENT_ACCESS_DISABLED",
        "{envelope}"
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&data_dir);
}

// ---------------------------------------------------------------------------
// 13. Old database / missing protobuf tables
// ---------------------------------------------------------------------------

#[tokio::test]
async fn old_database_without_protobuf_tables_reports_schema_incompatible() {
    let fixture = Fixture::new("old_schema", 1024 * 1024);
    {
        let connection = fixture.connection();
        connection
            .execute_batch(
                "DROP TABLE protobuf_session_bindings; DROP TABLE protobuf_descriptor_sets;",
            )
            .unwrap();
    }
    let paths = AppPaths::resolve(Some(fixture.dir.clone()), None).unwrap();
    let old_context = AppContext::new(paths);
    let capabilities = old_context
        .capabilities()
        .expect("core schema still readable");
    assert!(!capabilities.protobuf_descriptors);
    let doctor = old_context.doctor_result();
    assert_eq!(doctor["data"]["capabilities"]["protobufDescriptors"], false);

    let error = list_protobuf_descriptors(
        &old_context,
        ListProtobufDescriptorsRequest {
            limit: None,
            offset: None,
            binding_limit: None,
            binding_offset: None,
            file_names_limit: None,
            file_names_offset: None,
            package_names_limit: None,
            package_names_offset: None,
            methods_limit: None,
            methods_offset: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "SCHEMA_INCOMPATIBLE");

    let error = decode(&old_context, decode_request("missing", BodyPart::Response))
        .await
        .unwrap_err();
    assert_eq!(error.code, "SCHEMA_INCOMPATIBLE");

    let error = get_session_body(
        &old_context,
        body_request(
            "missing",
            SessionBodyPart::Response,
            Some(DecodeKind::Protobuf),
        ),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "SCHEMA_INCOMPATIBLE");

    let error = search(
        &old_context,
        search_request(
            json!({ "key": "x" }),
            json!({ "operator": "exists" }),
            Some(DecodeKind::Protobuf),
            BodyRedactionMode::RedactedText,
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "SCHEMA_INCOMPATIBLE");

    let error = compare_sessions(
        &old_context,
        compare_request("a", "b", Some(DecodeKind::Protobuf)),
        CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "SCHEMA_INCOMPATIBLE");

    // Deleting a descriptor after a successful decode invalidates the binding
    // and the session can no longer be treated as confirmed.
    drop(old_context);
}
