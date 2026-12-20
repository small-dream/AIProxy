use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

use aiproxy_agent_control::{
    AgentCapability, AgentGrantRequestPolicy, AutomationPlan, ClearAgentAutomationParams,
    ExtendSessionPatchParams, GetAutomationChangeParams, GetAutomationResourceParams,
    ListAutomationResourcesParams, RollbackAutomationChangeParams, ValidateAutomationPlanParams,
    VerifyAutomationChangeParams,
};
use aiproxy_db::sessions::{
    insert_ws_message, upsert_session, SessionDetailRow, SessionSummaryRow, WsMessageRow,
};
use aiproxy_mcp::config::{
    write_config, AgentAccessConfig, AgentAccessLimits, AgentAccessPermissions,
    AgentAccessRedaction, AppPaths,
};
use aiproxy_mcp::control_client::ControlCaller;
use aiproxy_mcp::protocol::{ToolError, ToolMeta, MCP_TOOL_SCHEMA_VERSION};
use aiproxy_mcp::tools::agent::{
    create_agent_rule, list_agent_rules, remove_agent_rules, replay_session, send_request,
    AgentRuleActionRequest, CreateAgentRuleRequest, RemoveAgentRulesRequest, ReplaySessionRequest,
    SendRequestRequest,
};
use aiproxy_mcp::tools::automation::{
    apply_automation_plan, clear_agent_automation, get_automation_change, get_automation_resource,
    list_automation_resources, rollback_automation_change, validate_automation_plan,
    verify_automation_change, ApplyAutomationPlanRequest,
};
use aiproxy_mcp::tools::body::{
    get_session_body as get_session_body_with_caller,
    get_session_fields as get_session_fields_with_caller, BodyPart, BodyRedactionMode,
    GetSessionBodyRequest, GetSessionFieldsRequest, SessionBodyPart,
};
use aiproxy_mcp::tools::compare::{
    compare_sessions as compare_sessions_with_caller, CompareSessionsRequest, DiffMode,
};
use aiproxy_mcp::tools::diagnostics::{diagnose_issue, DiagnoseIssueRequest};
use aiproxy_mcp::tools::insights::{get_insights, GetInsightsRequest, GroupBy};
use aiproxy_mcp::tools::session_json_rewrite::{
    create_session_patch, extend_session_patch, wait_for_session_patch, CreateSessionPatchRequest,
    WaitForSessionPatchRequest,
};
use aiproxy_mcp::tools::sessions::{
    get_session, search, wait_for_sessions, GetSessionRequest, RedactionMode,
    SearchSessionsRequest, SessionInclude, WaitForSessionsRequest,
};
use aiproxy_mcp::tools::test_timelines::{
    list_markers, list_requests, list_timelines, ListTestMarkersRequest, ListTestRequestsRequest,
};
use aiproxy_mcp::tools::websocket::{
    get_messages as get_messages_with_caller, GetWebSocketMessagesRequest,
};
use aiproxy_mcp::AppContext;
use serde_json::{json, Value};

const TEST_CALLER: ControlCaller<'static> = ControlCaller {
    name: "test-agent",
    version: "1.0",
};

/// Fixture sessions are pinned to 2026-10-17. A literal `30d` therefore stops
/// matching them once the wall clock moves past mid-November and turns these
/// tests red without any code change, so derive a lookback that always covers
/// the fixture while still exercising relative-duration parsing.
fn since_covering_fixture() -> String {
    let fixture_start = chrono::DateTime::parse_from_rfc3339("2026-10-17T00:00:00Z")
        .expect("fixture start timestamp must be valid")
        .with_timezone(&chrono::Utc);
    let days = (chrono::Utc::now() - fixture_start).num_days() + 1;
    format!("{days}d")
}

async fn get_session_body(
    state: &AppContext,
    request: GetSessionBodyRequest,
) -> Result<(Value, ToolMeta), ToolError> {
    get_session_body_with_caller(state, request, TEST_CALLER).await
}

async fn get_session_fields(
    state: &AppContext,
    request: GetSessionFieldsRequest,
) -> Result<(Value, ToolMeta), ToolError> {
    get_session_fields_with_caller(state, request, TEST_CALLER).await
}

async fn compare_sessions(
    state: &AppContext,
    request: CompareSessionsRequest,
) -> Result<(Value, ToolMeta), ToolError> {
    compare_sessions_with_caller(state, request, TEST_CALLER).await
}

async fn get_messages(
    state: &AppContext,
    request: GetWebSocketMessagesRequest,
) -> Result<(Value, ToolMeta), ToolError> {
    get_messages_with_caller(state, request, TEST_CALLER).await
}

fn temp_data_dir(name: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!("aiproxy_mcp_test_{name}_{unique}"));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn create_fixture(name: &str) -> (PathBuf, AppContext) {
    let directory = temp_data_dir(name);
    let db_path = directory.join("aiproxy.db");
    let connection = aiproxy_db::rusqlite::Connection::open(&db_path).unwrap();
    aiproxy_db::schema::run_migrations(&connection).unwrap();
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();

    for (id, message, status) in [("left", "hello", 200), ("right", "world", 500)] {
        let summary = SessionSummaryRow {
            id: id.to_string(),
            method: "POST".to_string(),
            host: "api.example.com".to_string(),
            path: "/v1/chat".to_string(),
            protocol: "HTTP/2".to_string(),
            scheme: "https".to_string(),
            http_version: "2".to_string(),
            transport_protocol: "tcp".to_string(),
            application_protocol: "http".to_string(),
            started_at: format!("2026-10-17T10:00:0{}Z", if id == "left" { 0 } else { 1 }),
            finished_at: format!("2026-10-17T10:00:0{}Z", if id == "left" { 1 } else { 2 }),
            duration_ms: if id == "left" { 120 } else { 480 },
            size_bytes: 20,
            status_code: status,
            url: "https://api.example.com/v1/chat?token=secret".to_string(),
            response_mime_type: Some("application/json".to_string()),
            failure_origin: None,
            failure_kind: None,
            failure_message: None,
        };
        let body = format!(
            "{{\"token\":\"secret-{id}\",\"message\":\"{message}\",\"ab\":{{\"ab_test\":\"{}\"}},\"payload\":\"{} filler\"}}",
            if id == "left" { "A" } else { "B" },
            "x".repeat(400)
        );
        let body_ref = json!({
            "file_path": null,
            "inline_text": body,
            "base64_text": null,
            "mime_type": "application/json",
            "encoding": null,
            "size_bytes": if id == "left" { body.len() / 2 } else { body.len() },
            "truncated": false,
        });
        let detail = SessionDetailRow {
            id: format!("{id}-detail"),
            session_summary_id: id.to_string(),
            query_params: json!([{ "name": "token", "value": "secret-query" }]).to_string(),
            cookies: json!([{ "name": "session", "value": "cookie-secret" }]).to_string(),
            request_headers: json!([
                { "name": "Authorization", "value": "Bearer secret-token" },
                { "name": "Content-Type", "value": "application/json" }
            ])
            .to_string(),
            response_headers: json!([
                { "name": "Set-Cookie", "value": "session=secret" },
                { "name": "Content-Type", "value": "application/json" }
            ])
            .to_string(),
            raw_request: None,
            raw_response: None,
            client_address: None,
            server_ip: None,
            tls_cipher_suite: Some("TLS_AES_128_GCM_SHA256".to_string()),
            tls_protocol: Some("TLSv1.3".to_string()),
            request_body_ref: None,
            response_body_ref: Some(body_ref.to_string()),
            timing: Some(json!({ "dnsMs": 1, "ttfbMs": 80 }).to_string()),
            trailers: None,
            h2_stream_id: Some(1),
            via_upstream_proxy: Some(false),
            request_body_state: None,
            response_body_state: None,
            failure_message: None,
        };
        upsert_session(&connection, &summary, &detail).unwrap();
    }

    for (id, text) in [("wm-1", "hello socket"), ("wm-2", "world socket")] {
        insert_ws_message(
            &connection,
            &WsMessageRow {
                id: id.to_string(),
                session_id: "left".to_string(),
                direction: "clientToServer".to_string(),
                timestamp: format!("2026-10-17T10:00:0{}Z", if id == "wm-1" { 0 } else { 1 }),
                opcode: "text".to_string(),
                payload_text: Some(text.to_string()),
                payload_size: text.len(),
                fin: true,
                truncated: false,
            },
        )
        .unwrap();
    }

    connection
        .execute_batch(
            r#"
            INSERT INTO workspaces (id, name, created_at, updated_at)
            VALUES ('ws-agent', 'Agent', '2026-10-17T10:00:00Z', '2026-10-17T10:00:00Z');
            INSERT INTO rewrite_rules (id, workspace_id, name, rewrite_type)
            VALUES ('rewrite-rule-1', 'ws-agent', 'Rewrite secret', 'header');
            INSERT INTO map_rules (id, workspace_id, mode, name, source_pattern, target_value)
            VALUES ('map-rule-1', 'ws-agent', 'remote', 'Map secret', '*', 'https://target.example.com');
            INSERT INTO script_rules
                (id, workspace_id, name, language, source_type, source_code, compiled_code, updated_at)
            VALUES ('script-rule-1', 'ws-agent', 'Script secret', 'javascript', 'inline', '', '', '2026-10-17T10:00:00Z');
            INSERT INTO rewrite_runs
                (id, session_id, rule_id, rule_name, workspace_id, rewrite_type, stage, outcome, duration_ms, created_at)
            VALUES ('rewrite-run-1', 'left', 'rewrite-rule-1', 'Rewrite secret', 'ws-agent', 'header', 'request', 'applied', 3, '2026-10-17T10:00:00Z');
            INSERT INTO rewrite_run_entries
                (id, run_id, kind, key, before_value, after_value, message, seq)
            VALUES
                ('rewrite-entry-1', 'rewrite-run-1', 'header', 'Authorization', 'Bearer rewrite-trace-secret', 'Bearer rewrite-after-secret', 'token=rewrite-message-secret', 0);
            INSERT INTO script_runs
                (id, session_id, rule_id, workspace_id, stage, outcome, duration_ms, created_at)
            VALUES ('script-run-1', 'left', 'script-rule-1', 'ws-agent', 'request', 'applied', 4, '2026-10-17T10:00:00Z');
            INSERT INTO script_run_entries (id, run_id, kind, level, key, message, payload_json, seq)
            VALUES ('script-entry-1', 'script-run-1', 'log', 'info', 'Authorization', 'Authorization: Bearer script-trace-secret', NULL, 0);
            INSERT INTO map_runs
                (id, session_id, workspace_id, rule_id, rule_name, mode, outcome, source_pattern,
                 target_value, original_url, mapped_url, local_path, duration_ms, sequence, created_at)
            VALUES
                ('map-run-1', 'left', 'ws-agent', 'map-rule-1', 'Map secret', 'remote', 'applied',
                 'https://api.example.com/v1?token=source-trace-secret', 'https://target.example.com',
                 'https://api.example.com/v1', 'https://mapped.example.com/v1?access_token=mapped-trace-secret',
                 NULL, 5, 0, '2026-10-17T10:00:00Z');
            "#,
        )
        .unwrap();
    drop(connection);

    let paths = AppPaths::resolve(Some(directory.clone()), None).unwrap();
    write_config(
        &paths.config_path,
        &AgentAccessConfig {
            enabled: true,
            permissions: AgentAccessPermissions {
                read_sessions: true,
                read_bodies: true,
                read_raw_bodies: false,
                read_web_socket: true,
                export_snapshots: false,
                ..AgentAccessPermissions::default()
            },
            ..AgentAccessConfig::default()
        },
    )
    .unwrap();

    let context = AppContext::new(paths);
    (directory, context)
}

#[tokio::test]
async fn agent_write_tools_fail_closed_when_permissions_are_disabled() {
    let (directory, context) = create_fixture("agent_permissions");
    let mut config = context.config().unwrap();
    for policy in config.grant_request_policy.values_mut() {
        *policy = AgentGrantRequestPolicy::Deny;
    }
    write_config(&context.paths.config_path, &config).unwrap();
    let caller = ControlCaller {
        name: "test-agent",
        version: "1.0",
    };

    let replay_error = replay_session(
        &context,
        ReplaySessionRequest {
            session_id: "left".to_string(),
            method: None,
            set_headers: Vec::new(),
            remove_headers: Vec::new(),
            set_query_params: Vec::new(),
            body: None,
            json_set: Default::default(),
        },
        caller,
    )
    .await
    .unwrap_err();
    assert_eq!(replay_error.code, "CONTROL_PERMISSION_DENIED");

    let send_error = send_request(
        &context,
        SendRequestRequest {
            method: "GET".to_string(),
            url: "https://api.example.com/v1/items".to_string(),
            headers: Vec::new(),
            body: None,
        },
        caller,
    )
    .await
    .unwrap_err();
    assert_eq!(send_error.code, "CONTROL_PERMISSION_DENIED");

    let create_error = create_agent_rule(
        &context,
        CreateAgentRuleRequest {
            url_pattern: "https://api.example.com/v1/*".to_string(),
            methods: Vec::new(),
            name: None,
            ttl_seconds: Some(60),
            match_type: None,
            action: AgentRuleActionRequest::RemoveRequestHeader {
                name: "x-test".to_string(),
            },
        },
        caller,
    )
    .await
    .unwrap_err();
    assert_eq!(create_error.code, "CONTROL_PERMISSION_DENIED");

    let list_error = list_agent_rules(&context, caller).await.unwrap_err();
    assert_eq!(list_error.code, "CONTROL_PERMISSION_DENIED");

    let remove_error = remove_agent_rules(
        &context,
        RemoveAgentRulesRequest {
            rule_ids: vec!["agent-test".to_string()],
        },
        caller,
    )
    .await
    .unwrap_err();
    assert_eq!(remove_error.code, "CONTROL_PERMISSION_DENIED");

    let plan = AutomationPlan {
        scope: "workspace".to_string(),
        workspace_id: Some("ws-agent".to_string()),
        lifecycle: "persistent".to_string(),
        ttl_seconds: None,
        idempotency_key: "permission-test-key-0001".to_string(),
        upserts: Default::default(),
        deletes: Vec::new(),
        activation: None,
        assets: Vec::new(),
    };
    let automation_errors = vec![
        list_automation_resources(&context, ListAutomationResourcesParams::default(), caller)
            .await
            .unwrap_err(),
        get_automation_resource(
            &context,
            GetAutomationResourceParams {
                kind: "rewrite".to_string(),
                id: "rewrite-rule-1".to_string(),
            },
            caller,
        )
        .await
        .unwrap_err(),
        validate_automation_plan(
            &context,
            ValidateAutomationPlanParams { plan: plan.clone() },
            caller,
        )
        .await
        .unwrap_err(),
        apply_automation_plan(
            &context,
            ApplyAutomationPlanRequest {
                plan_id: "ph_missing".to_string(),
            },
            caller,
        )
        .await
        .unwrap_err(),
        verify_automation_change(
            &context,
            VerifyAutomationChangeParams {
                change_id: "change-1".to_string(),
                mode: "offline".to_string(),
                baseline_session_ids: Vec::new(),
                requests: Vec::new(),
                external_session_ids: Vec::new(),
                assertions: Vec::new(),
            },
            caller,
        )
        .await
        .unwrap_err(),
        get_automation_change(
            &context,
            GetAutomationChangeParams {
                include_body_values: false,
                change_id: "change-1".to_string(),
            },
            caller,
        )
        .await
        .unwrap_err(),
        rollback_automation_change(
            &context,
            RollbackAutomationChangeParams {
                change_id: "change-1".to_string(),
                expected_scope_hash: "scope-hash".to_string(),
            },
            caller,
        )
        .await
        .unwrap_err(),
        clear_agent_automation(
            &context,
            ClearAgentAutomationParams {
                scope: "workspace".to_string(),
                workspace_id: Some("ws-agent".to_string()),
                lifecycle: "all".to_string(),
            },
            caller,
        )
        .await
        .unwrap_err(),
    ];
    assert_eq!(automation_errors.len(), 8);
    for error in automation_errors {
        assert_eq!(error.code, "CONTROL_PERMISSION_DENIED");
    }

    let _ = std::fs::remove_dir_all(directory);
}

fn insert_inline_body_session(directory: &Path, id: &str, body: &str, mime_type: &str) {
    let connection = aiproxy_db::rusqlite::Connection::open(directory.join("aiproxy.db")).unwrap();
    let summary = SessionSummaryRow {
        id: id.to_string(),
        method: "GET".to_string(),
        host: "api.example.com".to_string(),
        path: format!("/{id}"),
        protocol: "HTTP/2".to_string(),
        scheme: "https".to_string(),
        http_version: "2".to_string(),
        transport_protocol: "tcp".to_string(),
        application_protocol: "http".to_string(),
        started_at: "2026-10-17T11:00:00Z".to_string(),
        finished_at: "2026-10-17T11:00:01Z".to_string(),
        duration_ms: 50,
        size_bytes: body.len(),
        status_code: 200,
        url: format!("https://api.example.com/{id}"),
        response_mime_type: Some(mime_type.to_string()),
        failure_origin: None,
        failure_kind: None,
        failure_message: None,
    };
    let detail = SessionDetailRow {
        id: format!("{id}-detail"),
        session_summary_id: id.to_string(),
        query_params: "[]".to_string(),
        cookies: "[]".to_string(),
        request_headers: "[]".to_string(),
        response_headers: "[]".to_string(),
        raw_request: None,
        raw_response: None,
        client_address: None,
        server_ip: None,
        tls_cipher_suite: None,
        tls_protocol: None,
        request_body_ref: None,
        response_body_ref: Some(
            json!({
                "file_path": null,
                "inline_text": body,
                "base64_text": null,
                "mime_type": mime_type,
                "encoding": null,
                "size_bytes": body.len(),
                "truncated": false,
            })
            .to_string(),
        ),
        timing: None,
        trailers: None,
        h2_stream_id: None,
        via_upstream_proxy: None,
        request_body_state: None,
        response_body_state: None,
        failure_message: None,
    };
    upsert_session(&connection, &summary, &detail).unwrap();
}

#[tokio::test]
async fn search_get_body_and_compare_are_redacted_by_default() {
    let (directory, context) = create_fixture("redaction");
    let mut config = context.config().unwrap();
    config.grant_request_policy.insert(
        AgentCapability::ReadRawBodies,
        AgentGrantRequestPolicy::Deny,
    );
    write_config(&context.paths.config_path, &config).unwrap();

    let (search_data, search_meta) = search(
        &context,
        SearchSessionsRequest {
            host: Some("api.example.com".to_string()),
            limit: Some(1),
            compact: true,
            ..SearchSessionsRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(search_data["items"].as_array().unwrap().len(), 1);
    assert!(search_data["items"][0].get("url").is_none());
    assert_eq!(search_data["items"][0]["host"], "api.example.com");
    assert!(search_meta.next_cursor.is_some());

    let (filtered, _) = search(
        &context,
        SearchSessionsRequest {
            host: Some("api.example.com".to_string()),
            path_contains: Some("chat".to_string()),
            query_params: [("token".to_string(), "secret-query".to_string())]
                .into_iter()
                .collect(),
            sort_by: aiproxy_mcp::tools::sessions::SessionSortBy::DurationMs,
            limit: Some(20),
            ..SearchSessionsRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(filtered["items"].as_array().unwrap().len(), 2);
    assert_eq!(filtered["items"][0]["sessionId"], "right");

    let (session_data, _) = get_session(
        &context,
        GetSessionRequest {
            session_id: "left".to_string(),
            include: vec![
                SessionInclude::Headers,
                SessionInclude::Cookies,
                SessionInclude::Timing,
                SessionInclude::RuleTraces,
            ],
            redaction_mode: RedactionMode::RedactedText,
        },
    )
    .await
    .unwrap();
    let serialized = session_data.to_string();
    assert!(serialized.contains("[REDACTED]"));
    assert!(!serialized.contains("secret-token"));
    assert!(!serialized.contains("cookie-secret"));
    assert!(!serialized.contains("rewrite-trace-secret"));
    assert!(!serialized.contains("rewrite-after-secret"));
    assert!(!serialized.contains("rewrite-message-secret"));
    assert!(!serialized.contains("script-trace-secret"));
    assert!(!serialized.contains("source-trace-secret"));
    assert!(!serialized.contains("mapped-trace-secret"));
    assert!(session_data["redactedFields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|field| field == "authorization"));

    let (body_data, body_meta) = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "left".to_string(),
            part: SessionBodyPart::Response,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: Some(64),
            json_paths: Vec::new(),
            text_query: None,
            context_bytes: None,
            include_form_params: false,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap();
    let body_text = body_data["text"].as_str().unwrap();
    assert!(!body_text.contains("secret-left"), "{body_text}");
    assert!(body_meta.redacted);
    // P3: the returned-view range hash is safe (it digests what the caller
    // already sees), but the digest of the ORIGINAL bytes must never accompany a
    // redacted view.
    assert_ne!(
        body_data["hash"]["scope"], "decodedBody",
        "redacted body view leaked a raw-body digest: {}",
        body_data["hash"]
    );

    let raw_error = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "left".to_string(),
            part: SessionBodyPart::Response,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::Raw,
            offset: None,
            max_bytes: None,
            json_paths: Vec::new(),
            text_query: None,
            context_bytes: None,
            include_form_params: false,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(raw_error.code, "PERMISSION_DENIED");

    let (field_body, _) = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "left".to_string(),
            part: SessionBodyPart::Response,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: vec!["$.ab.ab_test".to_string()],
            text_query: None,
            context_bytes: None,
            include_form_params: false,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(field_body["jsonPaths"][0]["value"], "A");
    assert_eq!(field_body["jsonPaths"][0]["found"], true);
    assert!(field_body["decodedSizeBytes"].as_u64().unwrap() > 0);
    assert!(
        field_body["decodedSizeBytes"].as_u64().unwrap()
            > field_body["wireSizeBytes"].as_u64().unwrap()
    );
    assert!(field_body["returnedBytes"].as_u64().unwrap() < 500);
    assert!(field_body.get("text").is_some_and(Value::is_null));
    // P3: a redacted field-selection view carries no digest of the raw body —
    // it would be a brute-force oracle for a short secret value.
    assert!(
        field_body["hash"].is_null(),
        "redacted jsonPaths view leaked a raw-body digest: {}",
        field_body["hash"]
    );

    let (searched_body, _) = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "left".to_string(),
            part: SessionBodyPart::Response,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: Vec::new(),
            text_query: Some("hello".to_string()),
            context_bytes: Some(20),
            include_form_params: false,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(searched_body["textMatches"][0]["match"], "hello");

    let (fields, _) = get_session_fields(
        &context,
        GetSessionFieldsRequest {
            session_ids: vec!["left".to_string(), "right".to_string()],
            part: BodyPart::Response,
            json_paths: vec!["$.ab.ab_test".to_string()],
            redaction_mode: BodyRedactionMode::RedactedText,
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(fields["items"][0]["values"][0]["value"], "A");
    assert_eq!(fields["items"][1]["values"][0]["value"], "B");

    let (compare_data, compare_meta) = compare_sessions(
        &context,
        CompareSessionsRequest {
            left_session_id: "left".to_string(),
            right_session_id: "right".to_string(),
            include_body: true,
            body_part: Some(BodyPart::Response),
            redaction_mode: BodyRedactionMode::RedactedText,
            json_paths: vec!["$.ab.ab_test".to_string()],
            diff_mode: DiffMode::Auto,
            ignore_headers: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(compare_data["summaryDiff"]["statusCode"]["changed"], true);
    assert_eq!(compare_data["bodyDiff"]["structureParsed"], true);
    assert_eq!(compare_data["bodyDiff"]["differences"]["scope"], "paths");
    assert_eq!(
        compare_data["bodyDiff"]["differences"]["changes"][0]["right"],
        "B"
    );
    assert!(compare_meta.redacted);
    assert!(!compare_data.to_string().contains("secret-left"));
    assert!(
        compare_data["bodyDiff"]["left"]["hash"].is_null(),
        "redacted compare must not expose a raw-body digest: {}",
        compare_data["bodyDiff"]["left"]["hash"]
    );
    assert!(compare_data["bodyDiff"]["right"]["hash"].is_null());

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn websocket_and_insights_use_permissions_and_scope() {
    let (directory, context) = create_fixture("ws_insights");

    let (ws_data, ws_meta) = get_messages(
        &context,
        GetWebSocketMessagesRequest {
            session_id: "left".to_string(),
            direction: None,
            keyword: None,
            limit: Some(1),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(ws_data["items"].as_array().unwrap().len(), 1);
    assert!(ws_meta.next_cursor.is_some());

    let (insights, _) = get_insights(
        &context,
        GetInsightsRequest {
            host: Some("api.example.com".to_string()),
            group_by: GroupBy::Path,
            ..GetInsightsRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(insights["totalRequests"], 2);
    assert_eq!(insights["totalErrors"], 1);
    assert_eq!(insights["groups"][0]["key"], "/v1/chat");
    assert_eq!(insights["groups"][0]["requestCount"], 2);
    let serialized = insights.to_string();
    assert!(!serialized.contains("secret"));

    let error = get_insights(
        &context,
        GetInsightsRequest {
            ..GetInsightsRequest::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "INVALID_ARGUMENT");

    let (by_since, _) = get_insights(
        &context,
        GetInsightsRequest {
            since: Some(since_covering_fixture()),
            ..GetInsightsRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(by_since["totalRequests"], 2);

    let conflict = get_insights(
        &context,
        GetInsightsRequest {
            since: Some(since_covering_fixture()),
            started_after: Some("2026-10-17T00:00:00Z".to_string()),
            ..GetInsightsRequest::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.code, "INVALID_ARGUMENT");

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn session_prefixes_and_since_are_resolved_safely() {
    let (directory, context) = create_fixture("prefix");
    insert_inline_body_session(
        &directory,
        "prefix-session-alpha",
        r#"{"ok":true}"#,
        "application/json",
    );
    insert_inline_body_session(
        &directory,
        "prefix-session-beta",
        r#"{"ok":false}"#,
        "application/json",
    );
    insert_inline_body_session(
        &directory,
        "unique-session-omega",
        r#"{"ok":true}"#,
        "application/json",
    );

    let (session, _) = get_session(
        &context,
        GetSessionRequest {
            session_id: "unique-session".to_string(),
            include: vec![SessionInclude::Summary],
            redaction_mode: RedactionMode::RedactedText,
        },
    )
    .await
    .unwrap();
    assert_eq!(session["summary"]["sessionId"], "unique-session-omega");

    let ambiguous = get_session(
        &context,
        GetSessionRequest {
            session_id: "prefix-session".to_string(),
            include: vec![SessionInclude::Summary],
            redaction_mode: RedactionMode::RedactedText,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(ambiguous.code, "SESSION_ID_AMBIGUOUS");
    assert_eq!(
        ambiguous.details.as_ref().unwrap()["candidates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let (recent, _) = search(
        &context,
        SearchSessionsRequest {
            host: Some("api.example.com".to_string()),
            since: Some(since_covering_fixture()),
            compact: true,
            limit: Some(20),
            ..SearchSessionsRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(recent["items"].as_array().unwrap().len(), 5);

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn wait_for_sessions_rejects_min_count_above_max_sessions() {
    let (directory, context) = create_fixture("wait_limit");
    write_config(
        &context.paths.config_path,
        &AgentAccessConfig {
            enabled: true,
            permissions: AgentAccessPermissions {
                read_sessions: true,
                ..AgentAccessPermissions::default()
            },
            limits: AgentAccessLimits {
                max_sessions: 2,
                ..AgentAccessLimits::default()
            },
            ..AgentAccessConfig::default()
        },
    )
    .unwrap();

    let error = wait_for_sessions(
        &context,
        WaitForSessionsRequest {
            min_count: Some(3),
            ..WaitForSessionsRequest::default()
        },
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "INVALID_ARGUMENT");
    assert!(error.message.contains("maxSessions limit (2)"));

    let _ = std::fs::remove_dir_all(directory);
}

fn insert_form_request_session(directory: &Path, id: &str, body: &str, mime_type: &str) {
    let connection = aiproxy_db::rusqlite::Connection::open(directory.join("aiproxy.db")).unwrap();
    let summary = SessionSummaryRow {
        id: id.to_string(),
        method: "POST".to_string(),
        host: "api.example.com".to_string(),
        path: format!("/{id}"),
        protocol: "HTTP/2".to_string(),
        scheme: "https".to_string(),
        http_version: "2".to_string(),
        transport_protocol: "tcp".to_string(),
        application_protocol: "http".to_string(),
        started_at: "2026-10-17T12:00:00Z".to_string(),
        finished_at: "2026-10-17T12:00:01Z".to_string(),
        duration_ms: 60,
        size_bytes: body.len(),
        status_code: 200,
        url: format!("https://api.example.com/{id}"),
        response_mime_type: None,
        failure_origin: None,
        failure_kind: None,
        failure_message: None,
    };
    let detail = SessionDetailRow {
        id: format!("{id}-detail"),
        session_summary_id: id.to_string(),
        query_params: "[]".to_string(),
        cookies: "[]".to_string(),
        request_headers: json!([{ "name": "Content-Type", "value": mime_type }]).to_string(),
        response_headers: "[]".to_string(),
        raw_request: None,
        raw_response: None,
        client_address: None,
        server_ip: None,
        tls_cipher_suite: None,
        tls_protocol: None,
        request_body_ref: Some(
            json!({
                "file_path": null,
                "inline_text": body,
                "base64_text": null,
                "mime_type": mime_type,
                "encoding": null,
                "size_bytes": body.len(),
                "truncated": false,
            })
            .to_string(),
        ),
        response_body_ref: None,
        timing: None,
        trailers: None,
        h2_stream_id: None,
        via_upstream_proxy: None,
        request_body_state: None,
        response_body_state: None,
        failure_message: None,
    };
    upsert_session(&connection, &summary, &detail).unwrap();
}

#[tokio::test]
async fn form_request_parameters_are_extracted_and_redacted() {
    let (directory, context) = create_fixture("form_params");
    insert_form_request_session(
        &directory,
        "form-urlencoded",
        "user_id=42&password=hunter2&page=2&tag=a&tag=b&note=hello+world&encoded=%E4%B8%AD%E6%96%87&email=alice%40example.com",
        "application/x-www-form-urlencoded; charset=UTF-8",
    );
    let multipart = concat!(
        "--AABoundary\r\n",
        "Content-Disposition: form-data; name=\"title\"\r\n\r\n",
        "hello form\r\n",
        "--AABoundary\r\n",
        "Content-Disposition: form-data; name=\"avatar\"; filename=\"a.png\"\r\n",
        "Content-Type: image/png\r\n\r\n",
        "fake-png-bytes\r\n",
        "--AABoundary--\r\n"
    );
    insert_form_request_session(
        &directory,
        "form-multipart",
        multipart,
        "multipart/form-data; boundary=AABoundary",
    );

    let (all, meta) = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "form-urlencoded".to_string(),
            part: SessionBodyPart::Request,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: Vec::new(),
            text_query: None,
            context_bytes: None,
            include_form_params: true,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(all["encoding"], "form");
    assert_eq!(all["formFormat"], "urlencoded");
    assert_eq!(all["formParamCount"], 8);
    assert_eq!(all["formParamsTruncated"], false);
    assert_eq!(all["formParams"][0]["name"], "user_id");
    assert_eq!(all["formParams"][0]["found"], true);
    // Identifier names are replaced with a stable pseudonym, never the raw id.
    assert!(all["formParams"][0]["value"]
        .as_str()
        .unwrap()
        .starts_with("[ID:"));
    assert_eq!(all["formParams"][1]["value"], "[REDACTED]");
    assert_eq!(all["formParams"][2]["value"], "2");
    assert_eq!(all["formParams"][4]["value"], "b");
    assert_eq!(all["formParams"][5]["value"], "hello world");
    assert_eq!(all["formParams"][6]["value"], "中文");
    assert!(all["formParams"][7]["value"]
        .as_str()
        .unwrap()
        .starts_with("[EMAIL:"));
    let serialized = all.to_string();
    assert!(!serialized.contains("hunter2"));
    assert!(!serialized.contains("alice@example.com"));
    assert!(meta.redacted);

    let (selected, _) = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "form-urlencoded".to_string(),
            part: SessionBodyPart::Request,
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
            form_param_names: vec!["page".to_string(), "missing".to_string()],
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(selected["formParamCount"], 8);
    assert_eq!(selected["formParams"][0]["name"], "page");
    assert_eq!(selected["formParams"][0]["found"], true);
    assert_eq!(selected["formParams"][0]["value"], "2");
    assert_eq!(selected["formParams"][1]["name"], "missing");
    assert_eq!(selected["formParams"][1]["found"], false);
    assert_eq!(selected["formParams"][1]["valueType"], "missing");

    let (multipart_body, _) = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "form-multipart".to_string(),
            part: SessionBodyPart::Request,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: Vec::new(),
            text_query: None,
            context_bytes: None,
            include_form_params: true,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(multipart_body["formFormat"], "multipart");
    assert_eq!(multipart_body["formParamCount"], 2);
    assert_eq!(multipart_body["formParams"][0]["name"], "title");
    assert_eq!(multipart_body["formParams"][0]["value"], "hello form");
    assert_eq!(multipart_body["formParams"][1]["name"], "avatar");
    assert_eq!(multipart_body["formParams"][1]["valueType"], "file");
    assert!(multipart_body["formParams"][1]["value"].is_null());
    assert_eq!(multipart_body["formParams"][1]["fileName"], "a.png");
    assert_eq!(multipart_body["formParams"][1]["contentType"], "image/png");
    assert_eq!(multipart_body["formParams"][1]["sizeBytes"], 14);

    let not_form = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "left".to_string(),
            part: SessionBodyPart::Response,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: Vec::new(),
            text_query: None,
            context_bytes: None,
            include_form_params: true,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(not_form.code, "BODY_NOT_FORM");

    let conflict = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "form-urlencoded".to_string(),
            part: SessionBodyPart::Request,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: Vec::new(),
            text_query: None,
            context_bytes: None,
            include_form_params: true,
            form_param_names: vec!["page".to_string()],
            decode: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(conflict.code, "INVALID_ARGUMENT");

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn body_extraction_reports_non_json_and_invalid_paths() {
    let (directory, context) = create_fixture("body_errors");
    insert_inline_body_session(&directory, "plain-text-session", "not-json", "text/plain");
    insert_inline_body_session(
        &directory,
        "plain-text-session-2",
        "also-not-json",
        "text/plain",
    );

    let not_json = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "plain-text-session".to_string(),
            part: SessionBodyPart::Response,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: vec!["$.ab.ab_test".to_string()],
            text_query: None,
            context_bytes: None,
            include_form_params: false,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(not_json.code, "BODY_NOT_JSON");

    let invalid_path = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "left".to_string(),
            part: SessionBodyPart::Response,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: vec!["ab.ab_test".to_string()],
            text_query: None,
            context_bytes: None,
            include_form_params: false,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(invalid_path.code, "JSON_PATH_INVALID");

    let (fields, _) = get_session_fields(
        &context,
        GetSessionFieldsRequest {
            session_ids: vec![
                "left".to_string(),
                "plain-text-session".to_string(),
                "missing-session".to_string(),
            ],
            part: BodyPart::Response,
            json_paths: vec!["$.ab.ab_test".to_string()],
            redaction_mode: BodyRedactionMode::RedactedText,
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(fields["items"][0]["values"][0]["value"], "A");
    assert_eq!(fields["items"][1]["error"]["code"], "BODY_NOT_JSON");
    assert_eq!(fields["items"][2]["error"]["code"], "SESSION_NOT_FOUND");

    let compare_error = compare_sessions(
        &context,
        CompareSessionsRequest {
            left_session_id: "plain-text-session".to_string(),
            right_session_id: "plain-text-session-2".to_string(),
            include_body: true,
            body_part: Some(BodyPart::Response),
            redaction_mode: BodyRedactionMode::RedactedText,
            json_paths: Vec::new(),
            diff_mode: DiffMode::Json,
            ignore_headers: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(compare_error.code, "BODY_NOT_JSON");

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn custom_sensitive_keys_and_disabled_hashing_apply_from_config() {
    let (directory, _context) = create_fixture("custom_redaction");
    insert_inline_body_session(
        &directory,
        "custom-redaction",
        r#"{"employee_id":"EMP-123","email":"alice@example.com","device_id":"device-123","message":"ok"}"#,
        "application/json",
    );
    let paths = AppPaths::resolve(Some(directory.clone()), None).unwrap();
    write_config(
        &paths.config_path,
        &AgentAccessConfig {
            enabled: true,
            permissions: AgentAccessPermissions {
                read_sessions: true,
                read_bodies: true,
                read_raw_bodies: false,
                read_web_socket: false,
                export_snapshots: false,
                ..AgentAccessPermissions::default()
            },
            redaction: AgentAccessRedaction {
                detect_sensitive_values: true,
                hash_identifiers: false,
                custom_sensitive_keys: vec!["employee_id".to_string()],
                custom_patterns: Vec::new(),
            },
            ..AgentAccessConfig::default()
        },
    )
    .unwrap();
    let context = AppContext::new(paths);

    let (body, meta) = get_session_body(
        &context,
        GetSessionBodyRequest {
            session_id: "custom-redaction".to_string(),
            part: SessionBodyPart::Response,
            find_keys: Vec::new(),
            request_json_paths: Vec::new(),
            response_json_paths: Vec::new(),
            redaction_mode: BodyRedactionMode::RedactedText,
            offset: None,
            max_bytes: None,
            json_paths: vec![
                "$.employee_id".to_string(),
                "$.email".to_string(),
                "$.device_id".to_string(),
                "$.message".to_string(),
            ],
            text_query: None,
            context_bytes: None,
            include_form_params: false,
            form_param_names: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(body["jsonPaths"][0]["value"], "[REDACTED]");
    assert_eq!(body["jsonPaths"][1]["value"], "[REDACTED]");
    assert_eq!(body["jsonPaths"][2]["value"], "[REDACTED]");
    assert_eq!(body["jsonPaths"][3]["value"], "ok");
    assert!(meta.redacted);

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn raw_session_and_compare_require_and_honor_raw_permission() {
    let (directory, _context) = create_fixture("raw");
    let paths = AppPaths::resolve(Some(directory.clone()), None).unwrap();
    write_config(
        &paths.config_path,
        &AgentAccessConfig {
            enabled: true,
            permissions: AgentAccessPermissions {
                read_sessions: true,
                read_bodies: true,
                read_raw_bodies: true,
                read_web_socket: false,
                export_snapshots: false,
                ..AgentAccessPermissions::default()
            },
            ..AgentAccessConfig::default()
        },
    )
    .unwrap();
    let context = AppContext::new(paths);

    let (session, meta) = get_session(
        &context,
        GetSessionRequest {
            session_id: "left".to_string(),
            include: vec![
                SessionInclude::Summary,
                SessionInclude::Headers,
                SessionInclude::RuleTraces,
            ],
            redaction_mode: RedactionMode::Raw,
        },
    )
    .await
    .unwrap();
    assert!(!meta.redacted);
    assert_eq!(
        session["summary"]["url"],
        "https://api.example.com/v1/chat?token=secret"
    );
    assert!(session.to_string().contains("Bearer secret-token"));
    assert!(session.to_string().contains("rewrite-trace-secret"));

    let (compare, meta) = compare_sessions(
        &context,
        CompareSessionsRequest {
            left_session_id: "left".to_string(),
            right_session_id: "right".to_string(),
            include_body: true,
            body_part: Some(BodyPart::Response),
            redaction_mode: BodyRedactionMode::Raw,
            json_paths: Vec::new(),
            diff_mode: DiffMode::Auto,
            ignore_headers: Vec::new(),
            decode: None,
        },
    )
    .await
    .unwrap();
    assert!(!meta.redacted);
    let serialized = compare.to_string();
    assert!(serialized.contains("secret-left"));
    assert!(serialized.contains("secret-right"));

    let (fields, fields_meta) = get_session_fields(
        &context,
        GetSessionFieldsRequest {
            session_ids: vec!["left".to_string()],
            part: BodyPart::Response,
            json_paths: vec!["$.token".to_string()],
            redaction_mode: BodyRedactionMode::Raw,
            decode: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(fields["items"][0]["values"][0]["value"], "secret-left");
    assert!(!fields_meta.redacted);

    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn fixture_shape_is_serializable() {
    let (directory, context) = create_fixture("shape");
    let _: Value = context.doctor_result();
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn sidecar_doctor_reports_ready_fixture() {
    let (directory, _context) = create_fixture("doctor");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_aiproxy-mcp"))
        .args([
            "--data-dir",
            directory.to_str().unwrap(),
            "--doctor",
            "--log-level",
            "error",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["data"]["schemaCompatible"], true);
    assert_eq!(parsed["data"]["configReadable"], true);
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn tool_meta_reports_freshness_and_capture_status() {
    let (directory, context) = create_fixture("freshness");
    let status_path = directory.join("agent-status.json");
    std::fs::write(
        &status_path,
        json!({
            "appRunning": true,
            "capturing": true,
            "proxyPort": 8888,
            "updatedAt": chrono::Utc::now().to_rfc3339(),
        })
        .to_string(),
    )
    .unwrap();

    let freshness = context.freshness();
    assert_eq!(
        freshness.latest_session_at.as_deref(),
        Some("2026-10-17T10:00:01Z")
    );
    assert_eq!(freshness.capture_status, "running");
    assert!(freshness.capture_updated_at.is_some());

    std::fs::write(
        &status_path,
        json!({
            "appRunning": true,
            "capturing": true,
            "proxyPort": 8888,
            "updatedAt": (chrono::Utc::now() - chrono::Duration::seconds(600)).to_rfc3339(),
        })
        .to_string(),
    )
    .unwrap();
    let stale_freshness = context.freshness();
    assert_eq!(stale_freshness.capture_status, "unknown");

    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn doctor_reports_disabled_agent_access() {
    let (directory, context) = create_fixture("doctor_disabled");
    write_config(
        &context.paths.config_path,
        &AgentAccessConfig {
            enabled: false,
            ..AgentAccessConfig::default()
        },
    )
    .unwrap();

    let result = context.doctor_result();
    assert_eq!(result["ok"], false);
    assert_eq!(result["data"]["agentAccessEnabled"], false);
    assert!(result["issues"]
        .as_array()
        .unwrap()
        .iter()
        .any(|issue| issue["code"] == "AGENT_ACCESS_DISABLED"));

    write_config(
        &context.paths.config_path,
        &AgentAccessConfig {
            enabled: true,
            ..AgentAccessConfig::default()
        },
    )
    .unwrap();
    let result = context.doctor_result();
    assert_eq!(result["ok"], true);
    assert_eq!(result["data"]["agentAccessEnabled"], true);
    assert_eq!(result["data"]["schemaCompatible"], true);
    assert_eq!(result["data"]["capabilities"]["sessionDetails"], true);

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn stale_schema_returns_actionable_migration_error() {
    let (directory, _context) = create_fixture("stale_schema");
    {
        let connection =
            aiproxy_db::rusqlite::Connection::open(directory.join("aiproxy.db")).unwrap();
        connection
            .execute(
                "ALTER TABLE session_details DROP COLUMN via_upstream_proxy",
                [],
            )
            .unwrap();
    }

    let context = AppContext::new(AppPaths::resolve(Some(directory.clone()), None).unwrap());
    let doctor = context.doctor_result();
    assert_eq!(doctor["ok"], false);
    assert_eq!(doctor["data"]["schemaCompatible"], false);
    assert!(doctor["issues"]
        .as_array()
        .unwrap()
        .iter()
        .any(|issue| issue["code"] == "SCHEMA_INCOMPATIBLE"));

    let error = get_session(
        &context,
        GetSessionRequest {
            session_id: "left".to_string(),
            include: vec![SessionInclude::Headers],
            redaction_mode: RedactionMode::RedactedText,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "SCHEMA_INCOMPATIBLE");
    assert!(error.message.contains("Open AIProxy"));

    let (search_data, _) = search(
        &context,
        SearchSessionsRequest {
            limit: Some(1),
            ..SearchSessionsRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(search_data["items"].as_array().unwrap().len(), 1);

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn diagnostic_max_lines_is_validated_instead_of_silently_clamped() {
    let (directory, context) = create_fixture("diagnostic_limits");

    let error = diagnose_issue(
        &context,
        DiagnoseIssueRequest {
            max_lines: Some(0),
            ..DiagnoseIssueRequest::default()
        },
    )
    .await
    .unwrap_err();

    assert_eq!(error.code, "INVALID_ARGUMENT");
    assert!(error.message.contains("between 1 and"));
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn diagnostic_control_unavailable_is_structured_without_fake_logs() {
    let (directory, context) = create_fixture("diagnostic_unavailable");
    std::fs::remove_file(directory.join("agent-control.json")).ok();

    let (data, _) = diagnose_issue(&context, DiagnoseIssueRequest::default())
        .await
        .unwrap();

    assert_eq!(data["available"], true);
    assert_eq!(data["evidence"]["controlAvailable"], false);
    assert_eq!(data["evidence"]["evidenceStatus"], "unavailable");
    assert_eq!(data["evidence"]["logs"]["available"], false);
    assert_eq!(data["findings"][0]["id"], "control_unavailable");
    let _ = std::fs::remove_dir_all(directory);
}

// P2-11: session-failure evidence is captured traffic (hosts plus failure
// messages), so `diagnose_ai_proxy_issue` must withhold it when `readSessions`
// is disabled — like every other capture-reading tool — while keeping the
// diagnostics themselves available.
#[tokio::test]
async fn diagnostic_withholds_session_failure_evidence_without_read_sessions() {
    let (directory, context) = create_fixture("diagnostic_permission");

    {
        let connection =
            aiproxy_db::rusqlite::Connection::open(directory.join("aiproxy.db")).unwrap();
        connection
            .execute_batch(
                r#"
                UPDATE session_summaries
                   SET failure_origin = 'proxy',
                       failure_kind = 'dns'
                 WHERE id = 'left';
                UPDATE session_details
                   SET failure_message = 'captured-failure.example.com could not resolve'
                 WHERE session_summary_id = 'left';
                "#,
            )
            .unwrap();
    }

    let config_path = context.paths.config_path.clone();
    let mut config = AgentAccessConfig {
        enabled: true,
        ..AgentAccessConfig::default()
    };
    config.permissions.read_sessions = false;
    write_config(&config_path, &config).unwrap();

    let (withheld, _) = diagnose_issue(&context, DiagnoseIssueRequest::default())
        .await
        .unwrap();

    assert_eq!(withheld["evidence"]["sessionFailuresAvailable"], false);
    assert_eq!(
        withheld["evidence"]["sessionFailures"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(
        withheld["evidence"]["sessionFailuresNote"]
            .as_str()
            .unwrap_or_default()
            .contains("readSessions"),
        "the caller must be told why the evidence is missing"
    );

    // Control: the same fixture row is returned once the permission is granted,
    // so the assertion above cannot pass vacuously.
    config.permissions.read_sessions = true;
    write_config(&config_path, &config).unwrap();

    let (allowed, _) = diagnose_issue(&context, DiagnoseIssueRequest::default())
        .await
        .unwrap();

    assert_eq!(allowed["evidence"]["sessionFailuresAvailable"], true);
    let failures = allowed["evidence"]["sessionFailures"].as_array().unwrap();
    assert!(
        !failures.is_empty(),
        "seeded failure row must be visible with readSessions enabled"
    );
    assert_eq!(failures[0]["host"], "api.example.com");
    let _ = std::fs::remove_dir_all(directory);
}

#[test]
fn sidecar_handles_mcp_initialize_and_tools_list() {
    let (directory, context) = create_fixture("stdio");
    std::fs::write(
        directory.join("agent-status.json"),
        json!({
            "appRunning": true,
            "capturing": true,
            "proxyPort": 8888,
            "updatedAt": chrono::Utc::now().to_rfc3339(),
        })
        .to_string(),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_aiproxy-mcp"))
        .args([
            "--data-dir",
            directory.to_str().unwrap(),
            "--log-level",
            "error",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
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

    writeln!(
        stdin,
        "{}",
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "aiproxy-test", "version": "1.0" }
            }
        })
    )
    .unwrap();
    let initialize: Value = serde_json::from_str(
        &receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("initialize response timed out"),
    )
    .unwrap();
    assert_eq!(initialize["id"], 1);
    assert!(initialize["result"]["serverInfo"]["name"]
        .as_str()
        .is_some());

    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )
    .unwrap();
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} })
    )
    .unwrap();

    let mut tool_values = Vec::new();
    for _ in 0..4 {
        let line = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("tools/list response timed out");
        let value: Value = serde_json::from_str(&line).unwrap();
        if value["id"] == 2 {
            tool_values = value["result"]["tools"].as_array().unwrap().clone();
            break;
        }
    }
    let tools = tool_values
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_string))
        .collect::<Vec<_>>();
    assert!(tools.contains(&"search_sessions".to_string()));
    assert!(tools.contains(&"get_session_body".to_string()));
    assert!(tools.contains(&"get_session_fields".to_string()));
    let field_search = tool_values
        .iter()
        .find(|tool| tool["name"] == "search_session_fields")
        .expect("field search is advertised");
    assert_eq!(field_search["annotations"]["readOnlyHint"], true);
    assert_eq!(field_search["annotations"]["openWorldHint"], false);
    assert!(tools.contains(&"get_app_status".to_string()));
    assert!(tools.contains(&"diagnose_ai_proxy_issue".to_string()));
    assert!(tools.contains(&"configure_workspace".to_string()));
    for (name, read_only) in [
        ("list_test_timelines", true),
        ("list_test_case_markers", true),
        ("list_test_case_requests", true),
        ("create_test_timeline", false),
        ("mark_test_case", false),
        ("finish_test_timeline", false),
        ("get_throttle_status", true),
        ("set_throttle_profile", false),
        ("set_throttle_endpoint", false),
    ] {
        let tool = tool_values
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], read_only);
    }
    assert!(tools.contains(&"clear_sessions".to_string()));
    assert!(tools.contains(&"replay_session".to_string()));
    assert!(tools.contains(&"send_request".to_string()));
    assert!(tools.contains(&"create_agent_rule".to_string()));
    assert!(tools.contains(&"list_agent_rules".to_string()));
    assert!(tools.contains(&"remove_agent_rules".to_string()));
    for name in [
        "list_automation_resources",
        "get_automation_resource",
        "validate_automation_plan",
        "apply_automation_plan",
        "create_session_patch",
        "extend_session_patch",
        "wait_for_session_patch",
        "verify_automation_change",
        "get_automation_change",
        "rollback_automation_change",
        "clear_agent_automation",
    ] {
        assert!(
            tools.contains(&name.to_string()),
            "missing automation tool {name}"
        );
    }
    for retired in [
        "create_session_json_rewrite",
        "extend_session_json_rewrite",
        "wait_for_session_json_rewrite",
    ] {
        assert!(
            !tools.contains(&retired.to_string()),
            "retired tool {retired} must not be advertised"
        );
    }
    let apply_tool = tool_values
        .iter()
        .find(|tool| tool["name"] == "apply_automation_plan")
        .expect("apply tool is advertised");
    let properties = apply_tool["inputSchema"]["properties"]
        .as_object()
        .expect("apply inputSchema has properties");
    assert_eq!(
        properties.keys().cloned().collect::<Vec<_>>(),
        ["planId"],
        "apply must only accept planId"
    );
    assert_eq!(apply_tool["inputSchema"]["required"], json!(["planId"]));
    assert_eq!(apply_tool["inputSchema"]["additionalProperties"], false);

    // Dispatch must also reject a cached tool name or the old full-plan input.
    for (id, name, arguments) in [
        (20, "create_session_json_rewrite", json!({})),
        (21, "extend_session_json_rewrite", json!({})),
        (22, "wait_for_session_json_rewrite", json!({})),
        (
            23,
            "apply_automation_plan",
            json!({"planId": "p1", "plan": {}}),
        ),
    ] {
        writeln!(
            stdin,
            "{}",
            json!({
                "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
        )
        .unwrap();
        let reply: Value = serde_json::from_str(
            &receiver
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(reply["id"], id);
        if name == "apply_automation_plan" {
            let result = &reply["result"];
            assert_eq!(result["isError"], true);
            let envelope = &result["structuredContent"];
            assert_eq!(envelope["ok"], false);
            assert_eq!(envelope["error"]["code"], "INVALID_ARGUMENT");
            assert_eq!(envelope["meta"]["schemaVersion"], MCP_TOOL_SCHEMA_VERSION);
        } else {
            assert!(
                reply["error"].is_object(),
                "obsolete tool {name} was accepted: {reply}"
            );
        }
    }

    let mut expected_tools = aiproxy_mcp::context::available_tools();
    let mut actual_tools = tools.clone();
    expected_tools.sort_unstable();
    actual_tools.sort_unstable();
    assert_eq!(actual_tools, expected_tools);

    for tool in &tool_values {
        let name = tool["name"].as_str().unwrap();
        let schema = &tool["outputSchema"];
        assert_eq!(schema["required"], json!(["ok", "meta"]), "{name}");
        assert_eq!(schema["oneOf"].as_array().unwrap().len(), 2, "{name}");
        assert_eq!(
            schema["properties"]["meta"]["properties"]["schemaVersion"]["const"],
            MCP_TOOL_SCHEMA_VERSION,
            "{name}"
        );
        assert!(tool["title"]
            .as_str()
            .is_some_and(|title| !title.is_empty()));
        assert!(tool["description"]
            .as_str()
            .is_some_and(|description| !description.is_empty()));
        let annotations = tool["annotations"]
            .as_object()
            .unwrap_or_else(|| panic!("{name} must declare annotations"));
        assert!(annotations["readOnlyHint"].is_boolean());
        assert!(annotations["openWorldHint"].is_boolean());
        if let Some(properties) = tool["inputSchema"]["properties"].as_object() {
            for (property, schema) in properties {
                assert!(
                    schema["description"]
                        .as_str()
                        .is_some_and(|description| !description.is_empty()),
                    "{name}.{property} must have a schema description"
                );
            }
        }
        match name {
            "list_automation_resources"
            | "get_automation_resource"
            | "validate_automation_plan"
            | "get_automation_change" => {
                assert_eq!(
                    annotations["readOnlyHint"], true,
                    "{name} must be read-only"
                );
            }
            "apply_automation_plan"
            | "create_session_patch"
            | "extend_session_patch"
            | "wait_for_session_patch"
            | "verify_automation_change"
            | "rollback_automation_change"
            | "clear_agent_automation" => {
                assert_eq!(
                    annotations["readOnlyHint"], false,
                    "{name} must not be read-only"
                );
            }
            _ => {}
        }
    }

    let replay = tool_values
        .iter()
        .find(|tool| tool["name"] == "replay_session")
        .unwrap();
    assert_eq!(replay["annotations"]["readOnlyHint"], false);
    assert_eq!(replay["annotations"]["destructiveHint"], false);
    assert_eq!(replay["annotations"]["idempotentHint"], false);
    assert_eq!(replay["annotations"]["openWorldHint"], true);
    let send = tool_values
        .iter()
        .find(|tool| tool["name"] == "send_request")
        .unwrap();
    assert_eq!(send["annotations"]["readOnlyHint"], false);
    assert_eq!(send["annotations"]["destructiveHint"], false);
    assert_eq!(send["annotations"]["idempotentHint"], false);
    assert_eq!(send["annotations"]["openWorldHint"], true);
    let create = tool_values
        .iter()
        .find(|tool| tool["name"] == "create_agent_rule")
        .unwrap();
    assert_eq!(create["annotations"]["readOnlyHint"], false);
    assert_eq!(create["annotations"]["destructiveHint"], false);
    assert_eq!(create["annotations"]["idempotentHint"], false);
    assert_eq!(create["annotations"]["openWorldHint"], false);
    let list = tool_values
        .iter()
        .find(|tool| tool["name"] == "list_agent_rules")
        .unwrap();
    assert_eq!(list["annotations"]["readOnlyHint"], true);
    assert_eq!(list["annotations"]["openWorldHint"], false);
    let remove = tool_values
        .iter()
        .find(|tool| tool["name"] == "remove_agent_rules")
        .unwrap();
    assert_eq!(remove["annotations"]["readOnlyHint"], false);
    assert_eq!(remove["annotations"]["destructiveHint"], true);
    assert_eq!(remove["annotations"]["idempotentHint"], true);
    assert_eq!(remove["annotations"]["openWorldHint"], false);

    writeln!(
        stdin,
        "{}",
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "search_sessions", "arguments": { "limit": 1 } }
        })
    )
    .unwrap();
    let mut envelope = Value::Null;
    for _ in 0..4 {
        let line = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("tools/call response timed out");
        let value: Value = serde_json::from_str(&line).unwrap();
        if value["id"] == 3 {
            envelope = serde_json::from_str(
                value["result"]["content"][0]["text"]
                    .as_str()
                    .expect("tool response text"),
            )
            .unwrap();
            break;
        }
    }
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["meta"]["schemaVersion"], MCP_TOOL_SCHEMA_VERSION);
    assert_eq!(envelope["meta"]["latestSessionAt"], "2026-10-17T10:00:01Z");
    assert_eq!(envelope["meta"]["captureStatus"], "running");
    assert!(envelope["meta"]["captureUpdatedAt"].is_string());

    writeln!(
        stdin,
        "{}",
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "search_session_fields",
                "arguments": {
                    "filter": {
                        "host": "api.example.com",
                        "startedAfter": "2026-10-17T10:00:00Z",
                        "startedBefore": "2026-10-17T10:00:02Z"
                    },
                    "part": "response",
                    "target": {"jsonPath": "$.ab.ab_test"},
                    "condition": {"operator": "equals", "value": "A"}
                }
            }
        })
    )
    .unwrap();
    let response: Value = serde_json::from_str(
        &receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("field search response timed out"),
    )
    .unwrap();
    assert_eq!(response["id"], 5);
    let field_envelope: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(field_envelope["ok"], true);
    assert_eq!(field_envelope["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(field_envelope["data"]["items"][0]["sessionId"], "left");

    write_config(
        &context.paths.config_path,
        &AgentAccessConfig {
            enabled: true,
            permissions: AgentAccessPermissions {
                read_sessions: true,
                read_bodies: true,
                read_raw_bodies: false,
                read_web_socket: true,
                export_snapshots: false,
                ..AgentAccessPermissions::default()
            },
            limits: AgentAccessLimits {
                max_response_bytes: 1,
                ..AgentAccessLimits::default()
            },
            ..AgentAccessConfig::default()
        },
    )
    .unwrap();
    writeln!(
        stdin,
        "{}",
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "search_sessions", "arguments": { "limit": 1 } }
        })
    )
    .unwrap();
    let mut limit_error = Value::Null;
    for _ in 0..4 {
        let line = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("limited tools/call response timed out");
        let value: Value = serde_json::from_str(&line).unwrap();
        if value["id"] == 4 {
            limit_error = serde_json::from_str(
                value["result"]["content"][0]["text"]
                    .as_str()
                    .expect("limited tool response text"),
            )
            .unwrap();
            break;
        }
    }
    assert_eq!(limit_error["ok"], false);
    assert_eq!(limit_error["error"]["code"], "RESULT_TOO_LARGE");
    assert_eq!(
        limit_error["meta"]["schemaVersion"],
        MCP_TOOL_SCHEMA_VERSION
    );
    assert!(limit_error["meta"]["tookMs"].is_u64());
    assert!(limit_error.get("data").is_none());

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn session_patch_returns_candidate_paths_without_a_live_desktop() {
    let (directory, context) = create_fixture("session_patch_candidates");
    let mut config = context.config().unwrap();
    config.permissions.manage_automation = true;
    write_config(&context.paths.config_path, &config).unwrap();
    insert_inline_body_session(
        &directory,
        "mock-drawer-response",
        r#"{"first":{"hide_user_name":0},"other":[{"hide_user_name":1}]}"#,
        "application/json",
    );
    let params = serde_json::from_value::<CreateSessionPatchRequest>(json!({
        "mode": "create", "sessionId": "mock-drawer",
        "responsePatch": {"jsonOps": [
            {"op":"set","target":{"key":"hide_user_name"},"value":1}
        ]},
        "idempotencyKey": "mock-drawer-candidates-0001"
    }))
    .unwrap();

    let (data, _) = create_session_patch(&context, params, TEST_CALLER)
        .await
        .unwrap();

    assert_eq!(data["status"], "needs_input");
    assert_eq!(data["code"], "JSON_FIELD_AMBIGUOUS");
    assert_eq!(data["opIndex"], 0);
    assert_eq!(
        data["candidates"],
        json!([
            { "jsonPath": "$.first.hide_user_name", "valueType": "number", "value": 0 },
            { "jsonPath": "$.other[0].hide_user_name", "valueType": "number", "value": 1 }
        ])
    );
}

#[tokio::test]
async fn session_patch_requires_manage_automation_before_resolving_candidates() {
    let (_directory, context) = create_fixture("session_patch_blocked");
    let mut config = context.config().unwrap();
    config.permissions.manage_automation = false;
    config.grant_request_policy.insert(
        AgentCapability::ManageAutomation,
        AgentGrantRequestPolicy::Deny,
    );
    write_config(&context.paths.config_path, &config).unwrap();
    let request = serde_json::from_value(json!({
        "sessionId": "unavailable-session",
        "responsePatch":{"jsonOps":[{"op":"set","target":{"key":"flag"},"value":true}]}
    }))
    .unwrap();
    let error = create_session_patch(&context, request, TEST_CALLER)
        .await
        .unwrap_err();
    assert_eq!(error.code, "CONTROL_PERMISSION_DENIED");
}

#[tokio::test]
async fn session_patch_reports_app_and_control_channel_independently() {
    let (directory, context) = create_fixture("session_patch_unavailable");
    let mut config = context.config().unwrap();
    config.permissions.manage_automation = true;
    write_config(&context.paths.config_path, &config).unwrap();
    std::fs::write(
        directory.join("agent-status.json"),
        json!({"appRunning": true, "capturing": true, "updatedAt": chrono::Utc::now().to_rfc3339()}).to_string(),
    ).unwrap();
    insert_inline_body_session(
        &directory,
        "mock-drawer-response",
        r#"{"mydeals_bc_v3":{"mydeals_theme_info":{"hide_user_name":0}}}"#,
        "application/json",
    );
    let params = serde_json::from_value::<CreateSessionPatchRequest>(json!({
        "sessionId": "mock-drawer",
        "responsePatch": {"jsonOps": [
            {"op":"set","target":{"key":"hide_user_name"},"value":1}
        ]}
    }))
    .unwrap();

    let (data, _) = create_session_patch(&context, params, TEST_CALLER)
        .await
        .unwrap();

    assert_eq!(data["status"], "blocked");
    assert_eq!(data["preflight"]["appRunning"], true);
    assert_eq!(data["preflight"]["controlAvailable"], false);
    assert_eq!(
        data["ops"][0]["jsonPath"],
        "$.mydeals_bc_v3.mydeals_theme_info.hide_user_name"
    );
    assert_eq!(data["ops"][0]["original"], 0);
}

#[tokio::test]
async fn session_patch_rejects_sensitive_query_discriminators() {
    let (_, context) = create_fixture("session_patch_query_redaction");
    let mut config = context.config().unwrap();
    config.permissions.manage_automation = true;
    write_config(&context.paths.config_path, &config).unwrap();
    let params = serde_json::from_value::<CreateSessionPatchRequest>(json!({
        "sessionId": "left",
        "responsePatch": {"jsonOps": [
            {"op":"set","target":{"key":"message"},"value":"test"}
        ]},
        "matchQueryKeys": ["token"]
    }))
    .unwrap();

    let error = create_session_patch(&context, params, TEST_CALLER)
        .await
        .unwrap_err();

    assert_eq!(error.code, "PERMISSION_DENIED");
}

#[tokio::test]
async fn session_patch_explicit_path_selects_only_one_candidate() {
    let (directory, context) = create_fixture("session_patch_explicit");
    let mut config = context.config().unwrap();
    config.permissions.manage_automation = true;
    write_config(&context.paths.config_path, &config).unwrap();
    insert_inline_body_session(
        &directory,
        "mock-drawer-response",
        r#"{"first":{"hide_user_name":0},"other":[{"hide_user_name":1}]}"#,
        "application/json",
    );
    let params = serde_json::from_value::<CreateSessionPatchRequest>(json!({
        "sessionId": "mock-drawer",
        "responsePatch": {"jsonOps": [
            {"op":"set","target":{"jsonPath":"$['other'][0].hide_user_name"},"value":0}
        ]}
    }))
    .unwrap();

    let (data, _) = create_session_patch(&context, params, TEST_CALLER)
        .await
        .unwrap();

    assert_eq!(data["status"], "blocked");
    assert_eq!(data["preflight"]["code"], "CONTROL_UNAVAILABLE");
    assert_eq!(data["ops"][0]["jsonPath"], "$.other[0].hide_user_name");
    assert_eq!(data["ops"][0]["original"], 1);
}

#[tokio::test]
async fn resume_automation_tools_enforce_control_and_body_permissions() {
    let (_, context) = create_fixture("rewrite_lifecycle_permission");
    let mut config = context.config().unwrap();
    for policy in config.grant_request_policy.values_mut() {
        *policy = AgentGrantRequestPolicy::Deny;
    }
    write_config(&context.paths.config_path, &config).unwrap();

    let error = extend_session_patch(
        &context,
        ExtendSessionPatchParams {
            rule_id: "rule-1".into(),
            additional_seconds: 600,
            idempotency_key: "lifecycle-permissions-1".into(),
        },
        TEST_CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "CONTROL_PERMISSION_DENIED");

    config.permissions.manage_automation = true;
    config.permissions.read_bodies = false;
    write_config(&context.paths.config_path, &config).unwrap();
    let error = wait_for_session_patch(
        &context,
        WaitForSessionPatchRequest {
            change_id: "change-1".into(),
            after_watermark: None,
            timeout_ms: None,
        },
        TEST_CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");
}

fn insert_both_body_session(
    directory: &Path,
    id: &str,
    request_body: Option<&str>,
    response_body: Option<&str>,
) {
    let connection = aiproxy_db::rusqlite::Connection::open(directory.join("aiproxy.db")).unwrap();
    let summary = SessionSummaryRow {
        id: id.to_string(),
        method: "POST".to_string(),
        host: "api.example.com".to_string(),
        path: format!("/{id}"),
        protocol: "HTTP/2".to_string(),
        scheme: "https".to_string(),
        http_version: "2".to_string(),
        transport_protocol: "tcp".to_string(),
        application_protocol: "http".to_string(),
        started_at: "2026-10-17T11:00:00Z".to_string(),
        finished_at: "2026-10-17T11:00:01Z".to_string(),
        duration_ms: 50,
        size_bytes: 10,
        status_code: 200,
        url: format!("https://api.example.com/{id}"),
        response_mime_type: Some("application/json".to_string()),
        failure_origin: None,
        failure_kind: None,
        failure_message: None,
    };
    let reference = |body: Option<&str>| {
        body.map(|body| {
            json!({
                "file_path": null, "inline_text": body, "base64_text": null,
                "mime_type": "application/json", "encoding": null,
                "size_bytes": body.len(), "truncated": false,
            })
            .to_string()
        })
    };
    let detail = SessionDetailRow {
        id: format!("{id}-detail"),
        session_summary_id: id.to_string(),
        query_params: "[]".to_string(),
        cookies: "[]".to_string(),
        request_headers: "[]".to_string(),
        response_headers: "[]".to_string(),
        raw_request: None,
        raw_response: None,
        client_address: None,
        server_ip: None,
        tls_cipher_suite: None,
        tls_protocol: None,
        request_body_ref: reference(request_body),
        response_body_ref: reference(response_body),
        timing: None,
        trailers: None,
        h2_stream_id: None,
        via_upstream_proxy: None,
        request_body_state: None,
        response_body_state: None,
        failure_message: None,
    };
    upsert_session(&connection, &summary, &detail).unwrap();
}

#[tokio::test]
async fn get_session_body_find_keys_returns_visible_paths_and_skips_sensitive_subtrees() {
    let (directory, context) = create_fixture("body_find_keys");
    insert_inline_body_session(
        &directory,
        "keys",
        r#"{"a":{"flag":0},"b":[{"flag":true}],"safe":{"flag":"x"},"password":{"flag":"hidden"}}"#,
        "application/json",
    );
    let request = serde_json::from_value::<GetSessionBodyRequest>(json!({
        "sessionId": "keys", "part": "response", "findKeys": ["flag"],
    }))
    .unwrap();
    let (data, meta) = get_session_body(&context, request).await.unwrap();
    let matches = data["matches"].as_array().unwrap();
    assert_eq!(
        matches
            .iter()
            .map(|item| item["jsonPath"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["$.a.flag", "$.b[0].flag", "$.safe.flag"]
    );
    assert_eq!(matches[0]["valueType"], "number");
    assert_eq!(matches[1]["valueType"], "boolean");
    assert_eq!(data["resultLimit"], false);
    assert!(meta.redacted);
    assert!(!data.to_string().contains("hidden"));
}

#[tokio::test]
async fn get_session_body_both_reads_each_side_and_reports_side_errors() {
    let (directory, context) = create_fixture("body_both");
    insert_both_body_session(
        &directory,
        "both",
        Some(r#"{"cart":{"id":"c-1"}}"#),
        Some(r#"{"error":{"code":"E1"}}"#),
    );
    let request = serde_json::from_value::<GetSessionBodyRequest>(json!({
        "sessionId": "both", "part": "both",
        "requestJsonPaths": ["$.cart.id"],
        "responseJsonPaths": ["$.error.code"],
    }))
    .unwrap();
    let (data, _) = get_session_body(&context, request).await.unwrap();
    assert_eq!(data["request"]["fields"][0]["value"], "c-1");
    assert_eq!(data["response"]["fields"][0]["value"], "E1");
    assert_eq!(data["request"]["part"], "request");
    assert_eq!(data["response"]["part"], "response");

    insert_both_body_session(&directory, "response-only", None, Some(r#"{"ok":true}"#));
    let request = serde_json::from_value::<GetSessionBodyRequest>(json!({
        "sessionId": "response-only", "part": "both",
        "requestJsonPaths": ["$.cart.id"],
        "responseJsonPaths": ["$.ok"],
    }))
    .unwrap();
    let (data, _) = get_session_body(&context, request).await.unwrap();
    assert_eq!(data["request"]["error"]["code"], "BODY_NOT_FOUND");
    assert_eq!(data["response"]["fields"][0]["value"], true);
}

#[tokio::test]
async fn get_session_body_rejects_incompatible_new_usage_arguments() {
    let (_, context) = create_fixture("body_new_usage_validation");
    for request in [
        json!({"sessionId":"left","part":"both","requestJsonPaths":["$.a"]}),
        json!({"sessionId":"left","part":"both","requestJsonPaths":["$.a"],"responseJsonPaths":["$.b"],"findKeys":["x"]}),
        json!({"sessionId":"left","part":"response","findKeys":["x"],"jsonPaths":["$.a"]}),
        json!({"sessionId":"left","part":"response","findKeys":["x"],"redactionMode":"raw"}),
        json!({"sessionId":"left","part":"response","requestJsonPaths":["$.a"]}),
        json!({"sessionId":"left","part":"response","findKeys":["x"],"textQuery":"x"}),
    ] {
        let request = serde_json::from_value::<GetSessionBodyRequest>(request).unwrap();
        assert_eq!(
            get_session_body(&context, request).await.unwrap_err().code,
            "INVALID_ARGUMENT"
        );
    }
}

#[tokio::test]
async fn compare_sessions_ignore_headers_filters_only_the_named_headers() {
    let (directory, context) = create_fixture("compare_ignore_headers");
    let connection = aiproxy_db::rusqlite::Connection::open(directory.join("aiproxy.db")).unwrap();
    connection
        .execute(
            "UPDATE session_details SET response_headers=?1 WHERE session_summary_id='right'",
            [json!([
                {"name":"ETag","value":"right-etag"},
                {"name":"X-Request-Id","value":"right-trace"},
                {"name":"Content-Type","value":"application/json"}
            ])
            .to_string()],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE session_details SET response_headers=?1 WHERE session_summary_id='left'",
            [json!([
                {"name":"ETag","value":"left-etag"},
                {"name":"X-Request-Id","value":"left-trace"},
                {"name":"Content-Type","value":"application/json"}
            ])
            .to_string()],
        )
        .unwrap();
    drop(connection);

    let request = |ignore: Vec<String>| CompareSessionsRequest {
        left_session_id: "left".to_string(),
        right_session_id: "right".to_string(),
        include_body: false,
        body_part: None,
        redaction_mode: BodyRedactionMode::RedactedText,
        json_paths: Vec::new(),
        diff_mode: DiffMode::Auto,
        ignore_headers: ignore,
        decode: None,
    };
    let (defaults, _) = compare_sessions(&context, request(Vec::new()))
        .await
        .unwrap();
    let changed = defaults["headerDiff"]["response"]["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(changed.contains(&"etag"));
    assert!(changed.contains(&"x-request-id"));

    let (filtered, _) = compare_sessions(&context, request(vec!["X-Request-Id".to_string()]))
        .await
        .unwrap();
    let changed = filtered["headerDiff"]["response"]["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(changed.contains(&"etag"));
    assert!(!changed.contains(&"x-request-id"));
}

#[tokio::test]
async fn session_patch_preview_resolves_three_fields_without_publishing() {
    let (directory, context) = create_fixture("patch_preview");
    let mut config = context.config().unwrap();
    config.permissions.manage_automation = true;
    write_config(&context.paths.config_path, &config).unwrap();
    insert_inline_body_session(
        &directory,
        "patch-session",
        r#"{"ab":{"new_checkout":false,"new_receipt":false},"ui":{"promo_banners":["a"]}}"#,
        "application/json",
    );
    let request = serde_json::from_value::<CreateSessionPatchRequest>(json!({
        "sessionId": "patch-session",
        "responsePatch": { "jsonOps": [
            {"op":"set","target":{"jsonPath":"$.ab.new_checkout"},"value":true},
            {"op":"set","target":{"jsonPath":"$.ab.new_receipt"},"value":true},
            {"op":"set","target":{"jsonPath":"$.ui.promo_banners"},"value":[]}
        ]}
    }))
    .unwrap();
    let (data, _) = create_session_patch(&context, request, TEST_CALLER)
        .await
        .unwrap();
    assert_eq!(data["status"], "blocked");
    assert_eq!(data["preflight"]["controlAvailable"], false);
    assert_eq!(data["ops"][0]["jsonPath"], "$.ab.new_checkout");
    assert_eq!(data["ops"][0]["existingType"], "scalar");
    assert_eq!(data["ops"][0]["original"], false);
    assert_eq!(data["ops"][2]["existingType"], "array");
}

#[tokio::test]
async fn session_patch_rejects_ambiguous_sensitive_overlapping_and_mistyped_targets() {
    let (directory, context) = create_fixture("patch_rejections");
    let mut config = context.config().unwrap();
    config.permissions.manage_automation = true;
    write_config(&context.paths.config_path, &config).unwrap();
    insert_inline_body_session(
        &directory,
        "patch-session",
        r#"{"first":{"flag":0},"other":{"flag":1},"email":"user@example.com","array":[1],"nested":{"child":1},"sensitive":{"visible":1}}"#,
        "application/json",
    );
    let run = |value: Value| {
        let request = serde_json::from_value::<CreateSessionPatchRequest>(value).unwrap();
        create_session_patch(&context, request, TEST_CALLER)
    };

    let (ambiguous, _) = run(json!({
        "sessionId":"patch-session",
        "responsePatch":{"jsonOps":[{"op":"set","target":{"key":"flag"},"value":1}]}
    }))
    .await
    .unwrap();
    assert_eq!(ambiguous["status"], "needs_input");
    assert_eq!(ambiguous["candidates"].as_array().unwrap().len(), 2);

    for (value, code) in [
        (
            json!({"sessionId":"patch-session","responsePatch":{"jsonOps":[
                {"op":"set","target":{"jsonPath":"$.email"},"value":"x"}]}}),
            "PERMISSION_DENIED",
        ),
        (
            json!({"sessionId":"patch-session","responsePatch":{"jsonOps":[
                {"op":"set","target":{"jsonPath":"$.nested"},"value":1}]}}),
            "UNSUPPORTED_FIELD_TYPE",
        ),
        (
            json!({"sessionId":"patch-session","responsePatch":{"jsonOps":[
                {"op":"set","target":{"jsonPath":"$.array"},"value":1}]}}),
            "INVALID_ARGUMENT",
        ),
        (
            json!({"sessionId":"patch-session","responsePatch":{"jsonOps":[
                {"op":"set","target":{"jsonPath":"$.array"},"value":[]},
                {"op":"set","target":{"jsonPath":"$.array[0]"},"value":1}]}}),
            "INVALID_ARGUMENT",
        ),
        (
            json!({"sessionId":"patch-session","responsePatch":{"jsonOps":[
                {"op":"set","target":{"jsonPath":"$.nested.child"},"value":"user@example.com"}]}}),
            "PERMISSION_DENIED",
        ),
    ] {
        assert_eq!(run(value).await.unwrap_err().code, code);
    }
}

#[tokio::test]
async fn waiting_for_rewrite_evidence_rejects_invalid_session_watermark() {
    let (_, context) = create_fixture("rewrite_lifecycle_bad_cursor");
    let error = wait_for_session_patch(
        &context,
        WaitForSessionPatchRequest {
            change_id: "change-1".into(),
            after_watermark: Some("invalid-watermark".into()),
            timeout_ms: Some(1000),
        },
        TEST_CALLER,
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "INVALID_ARGUMENT");
}

#[tokio::test]
async fn v4_body_queries_require_session_access_even_with_body_access() {
    let (_, context) = create_fixture("v4-body-session-access");
    let mut config = context.config().unwrap();
    config.permissions.read_sessions = false;
    config.permissions.read_bodies = true;
    write_config(&context.paths.config_path, &config).unwrap();
    for arguments in [
        json!({"sessionId":"left","part":"response","findKeys":["message"]}),
        json!({"sessionId":"left","part":"both","requestJsonPaths":["$.a"],"responseJsonPaths":["$.b"]}),
    ] {
        let request = serde_json::from_value(arguments).unwrap();
        assert_eq!(
            get_session_body(&context, request).await.unwrap_err().code,
            "PERMISSION_DENIED"
        );
    }
}

fn write_access_permissions(
    context: &AppContext,
    read_sessions: bool,
    read_bodies: bool,
    read_raw_bodies: bool,
) {
    let mut config = context.config().unwrap();
    config.permissions.read_sessions = read_sessions;
    config.permissions.read_bodies = read_bodies;
    config.permissions.read_raw_bodies = read_raw_bodies;
    // Keep the permission matrix test independent of a live desktop control
    // channel: disabled capabilities must fail closed instead of prompting.
    for policy in config.grant_request_policy.values_mut() {
        *policy = AgentGrantRequestPolicy::Deny;
    }
    write_config(&context.paths.config_path, &config).unwrap();
}

fn write_limits(context: &AppContext, limits: AgentAccessLimits) {
    let mut config = context.config().unwrap();
    config.limits = limits;
    write_config(&context.paths.config_path, &config).unwrap();
}

fn insert_ws_text_messages(directory: &Path, session_id: &str, messages: &[(String, String)]) {
    let connection = aiproxy_db::rusqlite::Connection::open(directory.join("aiproxy.db")).unwrap();
    for (index, (id, payload)) in messages.iter().enumerate() {
        insert_ws_message(
            &connection,
            &WsMessageRow {
                id: id.clone(),
                session_id: session_id.to_string(),
                direction: "serverToClient".to_string(),
                timestamp: format!("2026-10-17T11:00:{:02}Z", index + 1),
                opcode: "text".to_string(),
                payload_text: Some(payload.clone()),
                payload_size: payload.len(),
                fin: true,
                truncated: false,
            },
        )
        .unwrap();
    }
}

#[tokio::test]
async fn body_and_fields_reads_share_readsessions_and_readbodies_matrix() {
    let (directory, context) = create_fixture("body_permission_matrix");
    let denied_bodies = [
        json!({"sessionId": "left", "part": "response"}),
        json!({"sessionId": "left", "part": "response", "redactionMode": "raw"}),
        json!({"sessionId": "left", "part": "response", "redactionMode": "base64"}),
        json!({"sessionId": "left", "part": "response", "redactionMode": "metadata"}),
        json!({"sessionId": "left", "part": "response", "jsonPaths": ["$.ab.ab_test"]}),
        json!({"sessionId": "left", "part": "response", "findKeys": ["ab_test"]}),
        json!({
            "sessionId": "left", "part": "both",
            "requestJsonPaths": ["$.ab"], "responseJsonPaths": ["$.ab"]
        }),
    ];
    let fields_request = |mode: BodyRedactionMode| GetSessionFieldsRequest {
        session_ids: vec!["left".to_string()],
        part: BodyPart::Response,
        json_paths: vec!["$.token".to_string()],
        redaction_mode: mode,
        decode: None,
    };

    // Session access disabled: every body/field mode is denied even though
    // body and raw-body capabilities are still enabled.
    write_access_permissions(&context, false, true, true);
    for value in &denied_bodies {
        let request: GetSessionBodyRequest = serde_json::from_value(value.clone()).unwrap();
        let error = get_session_body(&context, request).await.unwrap_err();
        assert_eq!(
            error.code, "PERMISSION_DENIED",
            "readSessions=false: {value}"
        );
    }
    // WebSocket message reads stay on their own `readWebSocket` capability and
    // are intentionally not coupled to `readSessions`.
    let (ws, _) = get_messages(
        &context,
        GetWebSocketMessagesRequest {
            session_id: "left".to_string(),
            direction: None,
            keyword: None,
            limit: Some(1),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(ws["items"].as_array().unwrap().len(), 1);
    for mode in [BodyRedactionMode::RedactedText, BodyRedactionMode::Raw] {
        let error = get_session_fields(&context, fields_request(mode))
            .await
            .unwrap_err();
        assert_eq!(error.code, "PERMISSION_DENIED", "fields readSessions=false");
    }

    // Body access disabled: session access alone is not enough for any mode,
    // including the default redacted-text response read and fields extraction.
    write_access_permissions(&context, true, false, false);
    for value in &denied_bodies {
        let request: GetSessionBodyRequest = serde_json::from_value(value.clone()).unwrap();
        let error = get_session_body(&context, request).await.unwrap_err();
        assert_eq!(error.code, "PERMISSION_DENIED", "readBodies=false: {value}");
    }
    for mode in [BodyRedactionMode::RedactedText, BodyRedactionMode::Raw] {
        let error = get_session_fields(&context, fields_request(mode))
            .await
            .unwrap_err();
        assert_eq!(error.code, "PERMISSION_DENIED", "fields readBodies=false");
    }

    // Redacted body reads work with readSessions+readBodies; raw/base64 and
    // raw fields still require readRawBodies.
    write_access_permissions(&context, true, true, false);
    let (text, meta) = get_session_body(
        &context,
        serde_json::from_value(json!({"sessionId": "left", "part": "response"})).unwrap(),
    )
    .await
    .unwrap();
    assert!(meta.redacted);
    assert!(!text["text"].as_str().unwrap().contains("secret-left"));
    assert!(text["text"].as_str().unwrap().contains("[REDACTED]"));

    let (metadata, _) = get_session_body(
        &context,
        serde_json::from_value(
            json!({"sessionId": "left", "part": "response", "redactionMode": "metadata"}),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(metadata["encoding"], "metadata");

    let (json_paths, _) = get_session_body(
        &context,
        serde_json::from_value(
            json!({"sessionId": "left", "part": "response", "jsonPaths": ["$.token"]}),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(json_paths["jsonPaths"][0]["value"], "[REDACTED]");

    let (found_keys, _) = get_session_body(
        &context,
        serde_json::from_value(
            json!({"sessionId": "left", "part": "response", "findKeys": ["ab_test"]}),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(found_keys["matches"][0]["value"], "A");

    insert_both_body_session(
        &directory,
        "both-matrix",
        Some(r#"{"token":"secret-request"}"#),
        Some(r#"{"token":"secret-response"}"#),
    );
    let (both, _) = get_session_body(
        &context,
        serde_json::from_value(json!({
            "sessionId": "both-matrix", "part": "both",
            "requestJsonPaths": ["$.token"], "responseJsonPaths": ["$.token"]
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(both["request"]["fields"][0]["value"], "[REDACTED]");
    assert_eq!(both["response"]["fields"][0]["value"], "[REDACTED]");

    let (fields, fields_meta) =
        get_session_fields(&context, fields_request(BodyRedactionMode::RedactedText))
            .await
            .unwrap();
    assert_eq!(fields["items"][0]["values"][0]["value"], "[REDACTED]");
    assert!(fields_meta.redacted);

    for value in [
        json!({"sessionId": "left", "part": "response", "redactionMode": "raw"}),
        json!({"sessionId": "left", "part": "response", "redactionMode": "base64"}),
        json!({"sessionId": "left", "part": "response", "redactionMode": "raw", "jsonPaths": ["$.token"]}),
    ] {
        let request: GetSessionBodyRequest = serde_json::from_value(value.clone()).unwrap();
        let error = get_session_body(&context, request).await.unwrap_err();
        assert_eq!(
            error.code, "PERMISSION_DENIED",
            "readRawBodies=false: {value}"
        );
    }
    let error = get_session_fields(&context, fields_request(BodyRedactionMode::Raw))
        .await
        .unwrap_err();
    assert_eq!(error.code, "PERMISSION_DENIED");

    // readSessions+readBodies+readRawBodies: raw/base64 response reads and raw
    // fields work, including part=response jsonPaths and raw mode.
    write_access_permissions(&context, true, true, true);
    let (raw_text, raw_meta) = get_session_body(
        &context,
        serde_json::from_value(
            json!({"sessionId": "left", "part": "response", "redactionMode": "raw"}),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert!(!raw_meta.redacted);
    assert!(raw_text["text"].as_str().unwrap().contains("secret-left"));

    let (base64, _) = get_session_body(
        &context,
        serde_json::from_value(
            json!({"sessionId": "left", "part": "response", "redactionMode": "base64"}),
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(base64["encoding"], "base64");
    assert!(base64["base64"]
        .as_str()
        .is_some_and(|value| !value.is_empty()));

    let (raw_paths, _) = get_session_body(
        &context,
        serde_json::from_value(json!({
            "sessionId": "left", "part": "response",
            "redactionMode": "raw", "jsonPaths": ["$.token"]
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(raw_paths["jsonPaths"][0]["value"], "secret-left");

    let (raw_fields, raw_fields_meta) =
        get_session_fields(&context, fields_request(BodyRedactionMode::Raw))
            .await
            .unwrap();
    assert_eq!(raw_fields["items"][0]["values"][0]["value"], "secret-left");
    assert!(!raw_fields_meta.redacted);

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn websocket_large_payloads_are_budget_bounded_and_resume_with_cursor() {
    let (directory, context) = create_fixture("ws_budget");
    insert_inline_body_session(&directory, "ws-big", r#"{"ok":true}"#, "application/json");
    let sizes = [
        1024 * 1024,
        2 * 1024 * 1024,
        3 * 1024 * 1024,
        4 * 1024 * 1024,
        1024 * 1024,
        2 * 1024 * 1024,
    ];
    let mut messages = Vec::new();
    for (index, size) in sizes.iter().enumerate() {
        let prefix =
            format!("{{\"token\":\"secret-big-{index}\",\"marker\":\"msg-{index}\",\"pad\":\"");
        let suffix = "\"}";
        let mut payload = String::with_capacity(*size);
        payload.push_str(&prefix);
        while payload.len() + suffix.len() < *size {
            payload.push('x');
        }
        payload.push_str(suffix);
        messages.push((format!("big-{index}"), payload));
    }
    insert_ws_text_messages(&directory, "ws-big", &messages);

    let max_response_bytes = 1024 * 1024;
    let mut cursor = None;
    let mut seen = Vec::new();
    for _ in 0..messages.len() {
        let (data, meta) = get_messages(
            &context,
            GetWebSocketMessagesRequest {
                session_id: "ws-big".to_string(),
                direction: None,
                keyword: None,
                limit: Some(100),
                cursor: cursor.clone(),
            },
        )
        .await
        .unwrap();
        let data_bytes = serde_json::to_vec(&data).unwrap().len();
        assert!(
            data_bytes <= max_response_bytes,
            "page serialized to {data_bytes} bytes, over {max_response_bytes}"
        );
        let items = data["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "one oversized frame fills a budgeted page");
        let item = &items[0];
        assert_eq!(item["payloadTruncated"], true);
        assert_eq!(item["payloadTruncatedReason"], "responseBudget");
        let payload_text = item["payloadText"].as_str().unwrap();
        let returned_bytes = item["payloadReturnedBytes"].as_u64().unwrap() as usize;
        // The truncated tail is conservatively masked, so the visible text is
        // never longer than the raw prefix it covers.
        assert!(payload_text.len() <= returned_bytes);
        assert!(returned_bytes <= max_response_bytes);
        assert!(
            item["payloadSize"].as_u64().unwrap() as usize >= 1024 * 1024,
            "full frame size is still reported"
        );
        assert!(!payload_text.contains("secret-big-"));
        assert!(meta.truncated);
        assert_eq!(meta.truncated_reason.as_deref(), Some("responseBudget"));
        seen.push(item["id"].as_str().unwrap().to_string());
        cursor = meta.next_cursor.clone();
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        seen,
        (0..messages.len())
            .map(|index| format!("big-{index}"))
            .collect::<Vec<_>>()
    );
    assert!(cursor.is_none());

    // Small messages keep their previous shape, payloads, and pagination.
    let (small, small_meta) = get_messages(
        &context,
        GetWebSocketMessagesRequest {
            session_id: "left".to_string(),
            direction: None,
            keyword: None,
            limit: Some(100),
            cursor: None,
        },
    )
    .await
    .unwrap();
    let small_items = small["items"].as_array().unwrap();
    assert_eq!(small_items.len(), 2);
    assert_eq!(small_items[0]["payloadText"], "hello socket");
    assert_eq!(small_items[1]["payloadText"], "world socket");
    for item in small_items {
        assert!(item.get("payloadTruncated").is_none());
        assert!(item.get("payloadReturnedBytes").is_none());
    }
    assert!(!small_meta.truncated);
    assert!(small_meta.truncated_reason.is_none());
    assert!(small_meta.next_cursor.is_none());

    // When redaction expands the bounded prefix, the item is still trimmed to
    // the response budget and marked as budget-truncated.
    insert_inline_body_session(
        &directory,
        "ws-redact",
        r#"{"ok":true}"#,
        "application/json",
    );
    let expanding = "password=x;".repeat(5000);
    insert_ws_text_messages(
        &directory,
        "ws-redact",
        &[("redact-1".to_string(), expanding)],
    );
    write_limits(
        &context,
        AgentAccessLimits {
            max_response_bytes: 4096,
            ..AgentAccessLimits::default()
        },
    );
    let (redacted, redacted_meta) = get_messages(
        &context,
        GetWebSocketMessagesRequest {
            session_id: "ws-redact".to_string(),
            direction: None,
            keyword: None,
            limit: Some(100),
            cursor: None,
        },
    )
    .await
    .unwrap();
    assert!(serde_json::to_vec(&redacted).unwrap().len() <= 4096);
    let redacted_item = &redacted["items"][0];
    assert_eq!(redacted_item["payloadTruncated"], true);
    assert!(!redacted_item["payloadText"]
        .as_str()
        .unwrap()
        .contains("password=x"));
    // Items trimmed by the fit pass are marked as degraded redaction just
    // like fetch-truncated items: neither view went through the structured
    // key-based pass end to end.
    assert_eq!(redacted_item["redactionDegraded"], true);
    assert!(redacted_meta.truncated);
    assert_eq!(
        redacted_meta.truncated_reason.as_deref(),
        Some("responseBudget")
    );

    // A response budget too small for even one metadata item keeps the existing
    // top-level RESULT_TOO_LARGE error semantics.
    write_limits(
        &context,
        AgentAccessLimits {
            max_response_bytes: 64,
            ..AgentAccessLimits::default()
        },
    );
    let too_large = get_messages(
        &context,
        GetWebSocketMessagesRequest {
            session_id: "left".to_string(),
            direction: None,
            keyword: None,
            limit: Some(10),
            cursor: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(too_large.code, "RESULT_TOO_LARGE");
    let details = too_large.details.unwrap();
    assert_eq!(details["reason"], "responseBudget");
    assert_eq!(details["maxResponseBytes"], 64);

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn websocket_truncated_prefix_masks_secret_cut_mid_value_and_marks_degraded_redaction() {
    let (directory, context) = create_fixture("ws_trunc_secret");
    insert_inline_body_session(&directory, "ws-cut", r#"{"ok":true}"#, "application/json");

    // The response budget cuts the raw prefix inside a quoted secret value.
    // The quoted-key text rule needs the value's closing quote and the
    // structured pass cannot parse the truncated document, so without a
    // conservative tail mask the first half of the secret would leak into
    // the redacted view.
    let mut payload = String::from("{\"pad\":\"");
    while payload.len() < 3000 {
        payload.push('x');
    }
    payload.push_str("\",\"password\":\"BOUNDARYSECRET");
    while payload.len() < 8000 {
        payload.push('0');
    }
    payload.push_str("\"}");
    insert_ws_text_messages(&directory, "ws-cut", &[("cut-1".to_string(), payload)]);

    write_limits(
        &context,
        AgentAccessLimits {
            max_response_bytes: 4096,
            ..AgentAccessLimits::default()
        },
    );
    let (data, meta) = get_messages(
        &context,
        GetWebSocketMessagesRequest {
            session_id: "ws-cut".to_string(),
            direction: None,
            keyword: None,
            limit: Some(100),
            cursor: None,
        },
    )
    .await
    .unwrap();

    let item = &data["items"][0];
    let text = item["payloadText"].as_str().unwrap();
    assert!(
        !text.contains("BOUNDARYSECRET"),
        "a secret cut mid-value must not leak into the redacted prefix"
    );
    assert_eq!(
        item["payloadTruncated"], true,
        "the fetch budget still marks the item as truncated"
    );
    assert_eq!(
        item["redactionDegraded"], true,
        "truncated items must flag that key-based redaction could not cover the cut tail"
    );
    assert!(meta.truncated);

    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn corrupt_body_references_return_structured_errors_without_dropping_batch_items() {
    let (directory, context) = create_fixture("corrupt_body_refs");
    insert_inline_body_session(
        &directory,
        "corrupt-body",
        r#"{"ok":true}"#,
        "application/json",
    );
    let connection = aiproxy_db::rusqlite::Connection::open(directory.join("aiproxy.db")).unwrap();
    connection
        .execute(
            "UPDATE session_details SET response_body_ref=?1 WHERE session_summary_id='corrupt-body'",
            [json!({
                "file_path": null,
                "inline_text": null,
                "base64_text": "%%%not-valid-base64%%%",
                "mime_type": "application/json",
                "encoding": null,
                "size_bytes": 10,
                "truncated": false,
            })
            .to_string()],
        )
        .unwrap();
    drop(connection);

    let error = get_session_body(
        &context,
        serde_json::from_value(json!({"sessionId": "corrupt-body", "part": "response"})).unwrap(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "BODY_NOT_FOUND");
    assert_eq!(error.details.unwrap()["reason"], "corruptReference");

    let error = get_session_body(
        &context,
        serde_json::from_value(json!({
            "sessionId": "corrupt-body", "part": "response", "jsonPaths": ["$.ok"]
        }))
        .unwrap(),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "BODY_NOT_FOUND");
    assert_eq!(error.details.unwrap()["reason"], "corruptReference");

    let (fields, _) = get_session_fields(
        &context,
        GetSessionFieldsRequest {
            session_ids: vec!["corrupt-body".to_string(), "left".to_string()],
            part: BodyPart::Response,
            json_paths: vec!["$.ab.ab_test".to_string()],
            redaction_mode: BodyRedactionMode::RedactedText,
            decode: None,
        },
    )
    .await
    .unwrap();
    let items = fields["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["error"]["code"], "BODY_NOT_FOUND");
    assert_eq!(items[0]["error"]["details"]["reason"], "corruptReference");
    assert_eq!(items[1]["values"][0]["value"], "A");
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn get_session_fields_stops_at_response_budget_and_reports_continuation() {
    let (directory, context) = create_fixture("fields_budget");
    let mut session_ids = Vec::new();
    for index in 0..20 {
        let id = format!("field-session-{index:02}");
        let body = format!("{{\"payload\":\"{}\"}}", "a".repeat(60_000));
        insert_inline_body_session(&directory, &id, &body, "application/json");
        session_ids.push(id);
    }
    let max_response_bytes = 1024 * 1024;
    let (first, meta) = get_session_fields(
        &context,
        GetSessionFieldsRequest {
            session_ids: session_ids.clone(),
            part: BodyPart::Response,
            json_paths: vec!["$.payload".to_string()],
            redaction_mode: BodyRedactionMode::RedactedText,
            decode: None,
        },
    )
    .await
    .unwrap();
    let first_bytes = serde_json::to_vec(&first).unwrap().len();
    assert!(first_bytes <= max_response_bytes);
    let first_items = first["items"].as_array().unwrap();
    assert!(!first_items.is_empty());
    assert!(first_items.len() < session_ids.len());
    assert_eq!(first["hasMore"], true);
    let next = first["nextSessionIndex"].as_u64().unwrap() as usize;
    assert_eq!(next, first_items.len());
    assert_eq!(
        first_items[0]["values"][0]["value"].as_str().unwrap().len(),
        60_000
    );
    assert!(meta.truncated);
    assert_eq!(meta.truncated_reason.as_deref(), Some("responseBudget"));

    let mut collected = first_items.len();
    let mut remaining = session_ids[next..].to_vec();
    while !remaining.is_empty() {
        let (data, _) = get_session_fields(
            &context,
            GetSessionFieldsRequest {
                session_ids: remaining.clone(),
                part: BodyPart::Response,
                json_paths: vec!["$.payload".to_string()],
                redaction_mode: BodyRedactionMode::RedactedText,
                decode: None,
            },
        )
        .await
        .unwrap();
        let items = data["items"].as_array().unwrap();
        assert!(!items.is_empty());
        collected += items.len();
        if data
            .get("hasMore")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let skip = data["nextSessionIndex"].as_u64().unwrap() as usize;
            assert_eq!(skip, items.len());
            remaining = remaining[skip..].to_vec();
        } else {
            remaining.clear();
        }
    }
    assert_eq!(collected, session_ids.len());
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn get_session_fields_bounds_large_multi_path_items_and_keeps_result_limits() {
    let (directory, context) = create_fixture("fields_large_items");
    let json_paths = (0..20)
        .map(|index| format!("$.f{index:02}"))
        .collect::<Vec<_>>();
    for session in 0..2 {
        let mut body = String::from("{");
        for field in 0..20 {
            if field > 0 {
                body.push(',');
            }
            body.push_str(&format!("\"f{field:02}\":\"{}\"", "b".repeat(64_000)));
        }
        body.push('}');
        insert_inline_body_session(
            &directory,
            &format!("large-fields-{session}"),
            &body,
            "application/json",
        );
    }
    let (data, meta) = get_session_fields(
        &context,
        GetSessionFieldsRequest {
            session_ids: vec!["large-fields-0".to_string(), "large-fields-1".to_string()],
            part: BodyPart::Response,
            json_paths,
            redaction_mode: BodyRedactionMode::RedactedText,
            decode: None,
        },
    )
    .await
    .unwrap();
    let data_bytes = serde_json::to_vec(&data).unwrap().len();
    assert!(data_bytes <= 1024 * 1024, "data was {data_bytes} bytes");
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let first_values = items[0]["values"].as_array().unwrap();
    assert_eq!(first_values.len(), 20);
    assert_eq!(first_values[0]["found"], true);
    assert_eq!(first_values[0]["value"].as_str().unwrap().len(), 64_000);
    assert!(
        first_values
            .iter()
            .any(|value| value["omittedByResultLimit"] == true || value["truncated"] == true),
        "large extraction must omit/limit later paths instead of growing the item"
    );
    assert_eq!(items[1]["values"].as_array().unwrap().len(), 20);
    assert!(meta.truncated);
    assert!(meta.truncated_reason.is_some());

    write_limits(
        &context,
        AgentAccessLimits {
            max_response_bytes: 64,
            ..AgentAccessLimits::default()
        },
    );
    let error = get_session_fields(
        &context,
        GetSessionFieldsRequest {
            session_ids: vec!["left".to_string()],
            part: BodyPart::Response,
            json_paths: vec!["$.ab.ab_test".to_string()],
            redaction_mode: BodyRedactionMode::RedactedText,
            decode: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "RESULT_TOO_LARGE");
    let details = error.details.unwrap();
    assert_eq!(details["reason"], "responseBudget");
    assert_eq!(details["maxResponseBytes"], 64);
    let _ = std::fs::remove_dir_all(directory);
}

#[tokio::test]
async fn get_session_body_both_sides_share_one_response_budget() {
    let (directory, context) = create_fixture("body_both_budget");
    let build_body = || {
        let mut body = String::from("{");
        for field in 0..12 {
            if field > 0 {
                body.push(',');
            }
            body.push_str(&format!("\"f{field:02}\":\"{}\"", "c".repeat(64_000)));
        }
        body.push('}');
        body
    };
    let request_body = build_body();
    let response_body = build_body();
    insert_both_body_session(
        &directory,
        "both-budget",
        Some(&request_body),
        Some(&response_body),
    );
    let paths = (0..12)
        .map(|index| format!("$.f{index:02}"))
        .collect::<Vec<_>>();
    let (data, meta) = get_session_body(
        &context,
        serde_json::from_value(json!({
            "sessionId": "both-budget",
            "part": "both",
            "requestJsonPaths": paths,
            "responseJsonPaths": paths,
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let data_bytes = serde_json::to_vec(&data).unwrap().len();
    assert!(
        data_bytes <= 1024 * 1024,
        "both data was {data_bytes} bytes"
    );
    assert_eq!(
        data["request"]["fields"][0]["value"]
            .as_str()
            .unwrap()
            .len(),
        64_000
    );
    assert_eq!(
        data["response"]["fields"][0]["value"]
            .as_str()
            .unwrap()
            .len(),
        64_000
    );
    assert_eq!(data["response"]["truncated"], true);
    assert!(data["response"]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value["omittedByResultLimit"] == true || value["truncated"] == true));
    assert!(meta.truncated);
    let _ = std::fs::remove_dir_all(directory);
}

fn epoch_ms(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value)
        .unwrap()
        .timestamp_millis()
}

#[tokio::test]
async fn test_timeline_reads_require_permission_and_pair_markers_with_requests() {
    let (_, context) = create_fixture("timeline-reads");
    {
        let mut connection =
            aiproxy_db::rusqlite::Connection::open(&context.paths.db_path).unwrap();
        aiproxy_db::test_timelines::create(&connection, "run", "E2E timeline", 0).unwrap();
        aiproxy_db::test_timelines::mark(
            &mut connection,
            "cold",
            "run",
            "cold start",
            aiproxy_db::test_timelines::MarkerMetadata {
                case_id: Some("TP-1".into()),
                launch: Some("cold".into()),
                app: Some("com.example.app".into()),
                note: None,
            },
            epoch_ms("2026-10-17T10:00:00Z"),
        )
        .unwrap();
        aiproxy_db::test_timelines::mark(
            &mut connection,
            "warm",
            "run",
            "warm start",
            aiproxy_db::test_timelines::MarkerMetadata {
                case_id: Some("TP-1".into()),
                launch: Some("warm".into()),
                app: None,
                note: None,
            },
            epoch_ms("2026-10-17T10:00:01Z"),
        )
        .unwrap();
        aiproxy_db::test_timelines::finish(&connection, "run", epoch_ms("2026-10-17T10:00:02Z"))
            .unwrap();
    }

    let mut config = context.config().unwrap();
    config.permissions.read_sessions = false;
    write_config(&context.paths.config_path, &config).unwrap();
    assert_eq!(
        list_timelines(&context).await.unwrap_err().code,
        "PERMISSION_DENIED"
    );

    config.permissions.read_sessions = true;
    write_config(&context.paths.config_path, &config).unwrap();
    let (timelines, _) = list_timelines(&context).await.unwrap();
    assert_eq!(timelines["items"][0]["id"], "run");

    let (markers, _) = list_markers(
        &context,
        ListTestMarkersRequest {
            timeline_id: "run".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(markers["items"][0]["requestCount"], 1);
    assert_eq!(markers["items"][0]["caseId"], "TP-1");
    assert_eq!(markers["items"][0]["launch"], "cold");
    assert_eq!(markers["items"][1]["requestCount"], 1);

    let (requests, _) = list_requests(
        &context,
        ListTestRequestsRequest {
            marker_id: "cold".into(),
            after: None,
            limit: Some(1),
        },
    )
    .await
    .unwrap();
    assert_eq!(requests["items"][0]["id"], "left");
    assert_eq!(requests["hasMore"], false);
    assert!(requests["nextAfter"].is_null());
}
