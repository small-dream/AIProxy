use super::*;
use crate::automation::tests::{
    completed_session, request_through_proxy, test_harness_with_connection,
};
use aiproxy_mcp::{config::write_config, AiProxyMcpServer, AppContext, AppPaths};
use aiproxy_proxy_core::{
    send_direct_request, start_proxy_server, ProxyConfig, ProxyManagers, ProxyRuntimeConfig,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Open a fresh MCP server and client, make one call, then close the transport.
/// Set AIPROXY_TEST_MCP_BINARY to exercise a freshly built stdio sidecar per connection.
async fn call_after_connect(paths: &AppPaths, tool: &str, args: Value) -> Value {
    if let Some(binary) = std::env::var_os("AIPROXY_TEST_MCP_BINARY") {
        let mut child = tokio::process::Command::new(binary)
            .arg("--data-dir")
            .arg(&paths.data_dir)
            .args(["--log-level", "error"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let data = call_tool(
            child.stdout.take().unwrap(),
            child.stdin.take().unwrap(),
            tool,
            args,
        )
        .await;
        assert!(tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
        return data;
    }
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (reader, writer) = tokio::io::split(server);
    let mcp = AiProxyMcpServer::new(AppContext::new(paths.clone()));
    let serving = tokio::spawn(mcp.serve_io(reader, writer));
    let (reader, writer) = tokio::io::split(client);
    let data = call_tool(reader, writer, tool, args).await;
    serving.await.unwrap().unwrap();
    data
}

async fn call_tool(
    reader: impl tokio::io::AsyncRead + Unpin,
    mut writer: impl tokio::io::AsyncWrite + Unpin,
    tool: &str,
    args: Value,
) -> Value {
    let mut lines = tokio::io::BufReader::new(reader).lines();
    let messages = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2024-11-05","capabilities":{},
            "clientInfo":{"name":"reconnect-test","version":"1.0"}
        }}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool,"arguments":args}}),
    ];
    let mut result = None;
    for message in messages {
        writer
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        if let Some(id) = message.get("id") {
            loop {
                let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
                    .await
                    .expect("MCP response timed out")
                    .unwrap()
                    .expect("MCP connection closed");
                let reply: Value = serde_json::from_str(&line).unwrap();
                if reply.get("id") == Some(id) {
                    assert!(reply.get("error").is_none(), "{reply}");
                    result = Some(reply["result"].clone());
                    break;
                }
            }
        }
    }
    writer.shutdown().await.unwrap();
    let result = result.unwrap();
    let envelope = &result["structuredContent"];
    assert_eq!(envelope["ok"], true, "{result}");
    assert_eq!(
        envelope["meta"]["schemaVersion"],
        aiproxy_mcp::protocol::MCP_TOOL_SCHEMA_VERSION
    );
    envelope["data"].clone()
}

/// Use the desktop IPC preflight and dispatch functions without starting a GUI.
fn serve_control_requests(
    paths: &AppPaths,
    state: Arc<AppState>,
) -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let directory = paths.data_dir.clone();
    let channel = ControlListener::open(&directory).unwrap();
    let token = channel.descriptor().token.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(channel.serve(stopped, move |mut connection| {
        let (state, directory, token) = (state.clone(), directory.clone(), token.clone());
        tokio::spawn(async move {
            let bytes = read_request_frame(&mut connection).await.unwrap();
            let request: ControlRequest = serde_json::from_slice(&bytes).unwrap();
            let auth = preflight_request(&token, &directory, &request).unwrap();
            let permissions = automation_permissions(&auth.config, &auth.grants.capabilities);
            let caller = (
                request.client_name.as_deref().unwrap(),
                request.client_version.as_deref().unwrap(),
            );
            let result = dispatch(
                state.clone(),
                directory.clone(),
                request.operation,
                caller,
                permissions,
                &GrantRequester {
                    client_name: caller.0.into(),
                    client_version: caller.1.into(),
                    agent_instance_id: request.agent_instance_id.clone().unwrap_or_default(),
                },
                &auth.grants.grant_ids,
            )
            .await
            .unwrap();
            send_response(
                &mut connection,
                &ControlResponse::success(request.request_id, result),
            )
            .await
            .unwrap();
        });
    }));
    (stop, task)
}

async fn start_loopback_proxy(
    state: &AppState,
    target: &str,
    origin_body: &'static str,
    origin_requests: usize,
) -> (
    String,
    u16,
    aiproxy_proxy_core::StartedProxyServer,
    tokio::task::JoinHandle<()>,
) {
    let mut target = url::Url::parse(target).unwrap();
    assert_eq!(target.scheme(), "http");
    assert_eq!(target.host_str(), Some("127.0.0.1"));
    let upstream = TcpListener::bind(("127.0.0.1", target.port().unwrap()))
        .await
        .unwrap();
    target
        .set_port(Some(upstream.local_addr().unwrap().port()))
        .unwrap();
    let upstream_task = tokio::spawn(async move {
        for _ in 0..origin_requests {
            let (mut stream, _) = upstream.accept().await.unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                headers.push(stream.read_u8().await.unwrap());
            }
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{origin_body}", origin_body.len());
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port,
                ssl_enabled: false,
                http2_enabled: Some(false),
                verify_upstream_tls: false,
                tls_verify_hosts: Arc::from([]),
                ssl_blind_hosts: Arc::from([]),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: Some("workspace-test".into()),
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: Some(state.read_rewrite_manager()),
            map: Some(state.read_map_manager()),
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();
    state.start_proxy(port, false, false, "workspace-test".into());
    (target.to_string(), port, proxy, upstream_task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_repairs_control_and_mocks_the_same_request_during_capture() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::resolve(Some(directory.path().into()), None).unwrap();
    let connection = aiproxy_db::rusqlite::Connection::open(&paths.db_path).unwrap();
    let _owner = crate::agent_control_listener::DesktopOwner::claim(directory.path())
        .unwrap()
        .unwrap();
    let harness = test_harness_with_connection(directory, connection);
    let state = Arc::new(harness.state);
    let mut config = AgentAccessConfig {
        enabled: true,
        ..Default::default()
    };
    config.permissions.manage_rules = true;
    write_config(&paths.config_path, &config).unwrap();
    // An explicit loopback URL can replay a previously captured request verbatim.
    let test_url = std::env::var("AIPROXY_TEST_MOCK_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:0/v1/items".into());
    let origin_body = r#"{"mockSource":"origin"}"#;
    let (url, port, mut proxy, origin) =
        start_loopback_proxy(&state, &test_url, origin_body, 2).await;
    let initial = state.read_status();
    std::fs::write(
        paths.data_dir.join(crate::agent_status::STATUS_FILE_NAME),
        serde_json::to_vec(&crate::agent_status::snapshot(&initial)).unwrap(),
    )
    .unwrap();
    let (stop, task) = serve_control_requests(&paths, state.clone());

    let baseline = request_through_proxy(port, "GET", &url).await;
    assert_eq!(baseline, origin_body);
    assert!(completed_session(&mut proxy).await.map_traces.is_empty());
    assert!(
        crate::agent_control_listener::DesktopOwner::claim(&paths.data_dir)
            .unwrap()
            .is_none()
    );
    // Simulate the disappearing discovery entries while the original proxy keeps listening.
    #[cfg(windows)]
    aiproxy_agent_control::remove_descriptor(&paths.data_dir);
    #[cfg(unix)]
    std::fs::remove_file(crate::agent_control_listener::control_endpoint(
        &paths.data_dir,
    ))
    .unwrap();
    let created = call_after_connect(&paths, "create_agent_rule", json!({
        "urlPattern":url, "matchType":"exact","name":"loopback mock","ttlSeconds":120,
        "action":{"type":"mockResponseBody","body":r#"{"mockSource":"mocked"}"#,"contentType":"application/json"}
    })).await;
    let rule = created["ruleId"].as_str().unwrap();
    let mocked = request_through_proxy(port, "GET", &url).await;
    assert_eq!(mocked, r#"{"mockSource":"mocked"}"#);
    let hit = completed_session(&mut proxy).await;
    assert!(hit
        .map_traces
        .iter()
        .any(|trace| trace.rule_id == rule && trace.outcome == "success"));
    // Exercise descriptor-only recovery on the removal path as well.
    aiproxy_agent_control::remove_descriptor(&paths.data_dir);
    let removed = call_after_connect(&paths, "remove_agent_rules", json!({"ruleIds":[rule]})).await;
    assert_eq!(removed["removedCount"], 1);
    let restored = request_through_proxy(port, "GET", &url).await;
    assert_eq!(baseline, restored);
    assert!(completed_session(&mut proxy).await.map_traces.is_empty());
    assert!(state.read_status().running);
    assert_eq!(state.read_status().started_at, initial.started_at);
    eprintln!(
        "GET {url} | original={baseline} | mocked={mocked} | restored={restored} | sessionId={}",
        hit.id
    );
    stop.send(()).unwrap();
    task.await.unwrap();
    proxy.server_handle.shutdown().await;
    origin.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_reconnect_verifies_the_original_patch_change() {
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::resolve(Some(directory.path().into()), None).unwrap();
    let connection = aiproxy_db::rusqlite::Connection::open(&paths.db_path).unwrap();
    let harness = test_harness_with_connection(directory, connection);
    let state = Arc::new(harness.state);
    let mut config = AgentAccessConfig {
        enabled: true,
        ..Default::default()
    };
    config.permissions.read_sessions = true;
    config.permissions.read_bodies = true;
    config.permissions.manage_automation = true;
    write_config(&paths.config_path, &config).unwrap();

    let (target, port, mut proxy, upstream_task) = start_loopback_proxy(
        &state,
        "http://127.0.0.1:0/v1/items",
        r#"{"flag":false}"#,
        3,
    )
    .await;
    let baseline = request_through_proxy(port, "GET", &target).await;
    assert_eq!(
        serde_json::from_str::<Value>(&baseline).unwrap()["flag"],
        false
    );
    let source = completed_session(&mut proxy).await;
    let source_id = source.id.clone();
    state.upsert_session_async(source).await;
    let (stop, desktop) = serve_control_requests(&paths, state.clone());

    let created = call_after_connect(
        &paths,
        "create_session_patch",
        json!({
            "mode":"create","sessionId":source_id,"idempotencyKey":"patch-reconnect-test",
            "responsePatch":{"jsonOps":[{"op":"set","target":{"jsonPath":"$.flag"},"value":true}]}
        }),
    )
    .await;
    assert_eq!(created["status"], "active");
    let change_id = created["changeId"].as_str().unwrap();
    let rule_id = created["ruleId"].as_str().unwrap();
    let pending = call_after_connect(
        &paths,
        "wait_for_session_patch",
        json!({
            "changeId":change_id,"timeoutMs":1000
        }),
    )
    .await;
    assert_eq!(pending["status"], "timed_out");
    assert_eq!(pending["changeId"], change_id);
    assert_eq!(pending["assertions"], json!([]));
    assert!(pending.get("verificationId").is_none());

    // Both requests finish while the MCP transport is closed, on the exact same route.
    let compose = send_direct_request("GET".into(), target.clone(), vec![], None)
        .await
        .unwrap();
    assert_eq!(compose.timing_source.as_deref(), Some("compose"));
    assert!(compose.rewrite_traces.is_empty());
    let compose_id = compose.id.clone();
    state.upsert_session_async(compose).await;
    let body = request_through_proxy(port, "GET", &target).await;
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["flag"], true);
    let captured = completed_session(&mut proxy).await;
    assert!(captured
        .rewrite_traces
        .iter()
        .any(|trace| trace.rule_id == rule_id && trace.outcome == "success"));
    let captured_id = captured.id.clone();
    state.upsert_session_async(captured).await;
    state.republish_automation_runtime().unwrap();
    assert!(
        state.read_rewrite_manager().runtime_generation()
            > created["runtimeGeneration"].as_u64().unwrap()
    );
    let verified = call_after_connect(
        &paths,
        "wait_for_session_patch",
        json!({
            "changeId":change_id,"afterWatermark":pending["watermark"],"timeoutMs":1000
        }),
    )
    .await;
    assert_eq!(verified["status"], "verified");
    assert_eq!(verified["changeId"], change_id);
    assert_eq!(verified["ruleId"], rule_id);
    assert_eq!(verified["runtimeGeneration"], created["runtimeGeneration"]);
    assert_eq!(verified["evidenceLevel"], "external");
    assert_eq!(verified["sessionId"], captured_id);
    assert_ne!(verified["sessionId"], compose_id);
    assert_eq!(verified["assertions"][0]["actual"], true);
    assert_eq!(verified["assertions"][0]["passed"], true);
    assert!(verified["verificationId"].is_string());
    let history = call_after_connect(
        &paths,
        "get_automation_change",
        json!({"changeId":change_id, "includeBodyValues":true}),
    )
    .await;
    let records = history["verifications"].as_array().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["id"], verified["verificationId"]);
    assert_eq!(records[0]["evidenceSessionIds"], json!([captured_id]));
    assert_eq!(
        records[0]["result"]["runtimeGeneration"],
        verified["runtimeGeneration"]
    );
    assert_eq!(
        records[0]["result"]["requests"][0]["assertions"][0]["actual"],
        true
    );
    for (sessions, bodies) in [(true, false), (false, true)] {
        config.permissions.read_sessions = sessions;
        config.permissions.read_bodies = bodies;
        write_config(&paths.config_path, &config).unwrap();
        let limited = call_after_connect(
            &paths,
            "get_automation_change",
            json!({"changeId":change_id}),
        )
        .await;
        let record = &limited["verifications"][0];
        assert_eq!(record["id"], verified["verificationId"]);
        let assertion = &record["result"]["requests"][0]["assertions"][0];
        assert_eq!(assertion["passed"], true);
        assert!(assertion.get("actual").is_none());
    }
    config.permissions.read_sessions = true;
    write_config(&paths.config_path, &config).unwrap();
    stop.send(()).unwrap();
    desktop.await.unwrap();
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();

    let session = call_after_connect(
        &paths,
        "get_session",
        json!({"sessionId": verified["sessionId"]}),
    )
    .await;
    assert_eq!(session["sessionId"], captured_id);
    let connection = state.lock_db_for_ipc().unwrap();
    let changes: i64 = connection
        .query_row("SELECT COUNT(*) FROM automation_change_sets", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(changes, 1);
}

#[tokio::test]
async fn patch_create_rechecks_scope_and_permissions_under_the_mutation_lock() {
    use aiproxy_agent_control::{PatchSource, ScopedSessionPatch};
    let directory = tempfile::tempdir().unwrap();
    let paths = AppPaths::resolve(Some(directory.path().into()), None).unwrap();
    let conn = aiproxy_db::rusqlite::Connection::open(&paths.db_path).unwrap();
    let harness = test_harness_with_connection(directory, conn);
    let state = Arc::new(harness.state);
    let mut config = AgentAccessConfig {
        enabled: true,
        ..Default::default()
    };
    config.permissions.manage_automation = true;
    config.permissions.read_bodies = true;
    config.permissions.read_sessions = true;
    write_config(&paths.config_path, &config).unwrap();
    let requester = GrantRequester {
        agent_instance_id: "instance".into(),
        client_name: "client".into(),
        client_version: "1".into(),
    };
    let permissions = automation_permissions(&config, &BTreeSet::new());
    let mut source =
        crate::automation::tests::session_fixture("source", "2020-01-01T00:00:00Z", None);
    source.summary.http_version = "1.1".into();
    state.upsert_session_async(source.clone()).await;
    state.start_proxy(8888, false, false, "workspace-test".into());
    let scope = state
        .session_patches()
        .resolve_scope(&PatchSource {
            session_id: "source".into(),
            match_query_keys: None,
        })
        .unwrap();
    let operation = ControlOperation::CreateSessionPatch(ScopedSessionPatch {
        patch: serde_json::from_value(json!({"sessionId":"source","mode":"create","ops":[{"jsonPath":"$.flag","value":true,"existingType":"scalar"}],"ttlSeconds":60,"idempotencyKey":"patch-scope-and-access"})).unwrap(),
        match_scope:scope["match"].clone(), read_use_id:None,
    });
    let run = || {
        dispatch(
            state.clone(),
            paths.data_dir.clone(),
            operation.clone(),
            ("client", "1"),
            permissions.clone(),
            &requester,
            &[],
        )
    };

    state.start_proxy(8888, false, false, "other-workspace".into());
    assert_eq!(run().await.unwrap_err().code, "SCOPE_CONFLICT");
    state.start_proxy(8888, false, false, "workspace-test".into());
    source.summary.url = "https://api.example.com/changed".into();
    state.upsert_session_async(source.clone()).await;
    assert_eq!(run().await.unwrap_err().code, "SCOPE_CONFLICT");
    source.summary.url = "https://api.example.com/v1/items".into();
    state.upsert_session_async(source).await;
    config.permissions.read_bodies = false;
    write_config(&paths.config_path, &config).unwrap();
    assert_eq!(run().await.unwrap_err().code, "PERMISSION_DENIED");
    assert!(state.read_rewrite_manager().list_rules().is_empty());
    let conn = state.lock_db_for_ipc().unwrap();
    assert_eq!(
        conn.query_row("SELECT count(*) FROM automation_change_sets", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
