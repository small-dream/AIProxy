use std::sync::Arc;

use aiproxy_agent_control::WaitForSessionPatchParams;

use aiproxy_db::workspaces;
use aiproxy_proxy_core::{start_proxy_server, ProxyConfig, ProxyManagers, ProxyRuntimeConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::super::tests::{
    automation_permissions, completed_session, request_through_proxy, session_fixture,
    test_harness, WORKSPACE_ID,
};
use super::*;

const CLIENT: (&str, &str) = ("test-agent", "1.0");
const PATH: &str = "$.mydeals_bc_v3.mydeals_theme_info.hide_user_name";
const SOURCE: &str = "source-session";
const EXAMPLE_URL: &str =
    "https://api.example.test/api/?_method=site.get_mydeals_drawer&_timestamp=gone";
const BODY: &str =
    r#"{ "mydeals_bc_v3": {"mydeals_theme_info": {"hide_user_name":0}}, "amount":12.00 }"#;

fn one_op(path: &str, value: Value) -> aiproxy_agent_control::SessionPatchOp {
    aiproxy_agent_control::SessionPatchOp {
        json_path: path.to_owned(),
        value,
        existing_type: SessionPatchTargetType::Scalar,
    }
}

fn params(mode: SessionPatchMode) -> CreateSessionPatchParams {
    CreateSessionPatchParams {
        mode,
        session_id: SOURCE.to_owned(),
        ops: vec![one_op(PATH, json!(1))],
        match_query_keys: None,
        ttl_seconds: 600,
        idempotency_key: Some("session-patch-test-0001".to_owned()),
    }
}

async fn capture(state: &AppState, id: &str, url: &str, version: &str, time: &str, source: &str) {
    let mut detail = session_fixture(id, time, Some(source));
    let parsed = Url::parse(url).unwrap();
    detail.summary.url = url.to_owned();
    detail.summary.scheme = parsed.scheme().to_owned();
    detail.summary.host = parsed.host_str().unwrap().to_owned();
    detail.summary.path = parsed.path().to_owned();
    detail.summary.method = "POST".to_owned();
    detail.summary.http_version = version.to_owned();
    state.upsert_session_async(detail).await;
}

#[tokio::test]
async fn current_http2_blocks_publication_and_reports_saved_runtime_drift() {
    let harness = test_harness();
    let state = &harness.state;
    {
        let conn = state.lock_db_for_ipc().unwrap();
        let mut row = workspaces::load_all_workspaces(&conn)
            .unwrap()
            .into_iter()
            .find(|workspace| workspace.id == WORKSPACE_ID)
            .unwrap();
        row.http2_enabled = false;
        workspaces::upsert_workspace(&conn, &row).unwrap();
        state.read_workspace_manager().set_workspaces(
            workspaces::load_all_workspaces(&conn)
                .unwrap()
                .into_iter()
                .map(crate::bootstrap::converters::workspace_row_to_data)
                .collect(),
        );
    }
    state.start_proxy(8888, true, true, WORKSPACE_ID.to_owned());
    capture(
        state,
        SOURCE,
        EXAMPLE_URL,
        "2",
        &Utc::now().to_rfc3339(),
        "proxy",
    )
    .await;

    let result = state
        .session_patches()
        .create(
            params(SessionPatchMode::Create),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap();

    assert_eq!(result["status"], "blocked");
    assert_eq!(
        result["preflight"]["code"],
        "HTTP2_BODY_REWRITE_UNSUPPORTED"
    );
    assert_eq!(result["preflight"]["savedHttp2Enabled"], false);
    assert_eq!(result["preflight"]["runtimeHttp2Enabled"], true);
    assert_eq!(result["preflight"]["evidenceSessionId"], SOURCE);
    assert!(state.read_rewrite_manager().list_rules().is_empty());
    assert_eq!(
        state
            .lock_db_for_ipc()
            .unwrap()
            .query_row("SELECT count(*) FROM automation_change_sets", [], |row| row
                .get::<_, i64>(0),)
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn prior_listener_http2_and_replay_are_excluded_from_current_evidence() {
    let harness = test_harness();
    let state = &harness.state;
    capture(
        state,
        SOURCE,
        EXAMPLE_URL,
        "2",
        "2020-01-01T00:00:00Z",
        "proxy",
    )
    .await;
    state.start_proxy(8888, true, false, WORKSPACE_ID.to_owned());
    capture(
        state,
        "replayed-session",
        EXAMPLE_URL,
        "2",
        &Utc::now().to_rfc3339(),
        "agentReplay",
    )
    .await;
    let result = state
        .session_patches()
        .create(
            params(SessionPatchMode::Preview),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap();

    assert_eq!(result["status"], "ready");
    assert_eq!(result["preflight"]["runtimeHttp2Enabled"], false);
    assert!(result["preflight"]["evidenceSessionId"].is_null());
    assert!(state.read_rewrite_manager().list_rules().is_empty());
}

#[tokio::test]
async fn http2_enabled_without_current_evidence_warns_and_preview_is_read_only() {
    let harness = test_harness();
    let state = &harness.state;
    capture(
        state,
        SOURCE,
        EXAMPLE_URL,
        "2",
        "2020-01-01T00:00:00Z",
        "proxy",
    )
    .await;
    state.start_proxy(8888, true, true, WORKSPACE_ID.to_owned());

    let result = state
        .session_patches()
        .create(
            params(SessionPatchMode::Preview),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap();

    assert_eq!(result["status"], "ready");
    assert_eq!(
        result["preflight"]["warnings"],
        json!(["HTTP2_MAY_SKIP_BODY_REWRITE"])
    );
    assert!(state.read_rewrite_manager().list_rules().is_empty());
}

#[tokio::test]
async fn create_then_repeat_preserves_the_rule_and_deadline() {
    let harness = test_harness();
    let state = &harness.state;
    capture(
        state,
        SOURCE,
        EXAMPLE_URL,
        "2",
        "2020-01-01T00:00:00Z",
        "proxy",
    )
    .await;
    state.start_proxy(8888, true, false, WORKSPACE_ID.to_owned());

    let request = params(SessionPatchMode::Create);
    let first = state
        .session_patches()
        .create(
            request.clone(),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap();
    let repeated = state
        .session_patches()
        .create(
            request.clone(),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(first["status"], "active");
    assert_eq!(first["verification"]["status"], "pending");
    assert_eq!(
        first["match"]["queryParams"],
        json!({"_method": "site.get_mydeals_drawer"})
    );
    assert_eq!(repeated["ruleId"], first["ruleId"]);
    assert_eq!(repeated["expiresAt"], first["expiresAt"]);
    assert_eq!(repeated["idempotent"], true);
    let activated = parse_time(first["activatedAt"].as_str().unwrap()).unwrap();
    let expiry = parse_time(first["expiresAt"].as_str().unwrap()).unwrap();
    assert_eq!(expiry - activated, chrono::Duration::seconds(600));
    assert_eq!(state.read_rewrite_manager().list_rules().len(), 1);

    let changed = CreateSessionPatchParams {
        ops: vec![one_op(PATH, json!("1"))],
        ..request
    };
    let error = state
        .session_patches()
        .create(changed, CLIENT, automation_permissions(), |_| Ok(()))
        .await
        .unwrap_err();
    assert_eq!(error.code, "IDEMPOTENCY_CONFLICT");
}

#[tokio::test]
async fn failed_activation_removes_the_unpublished_resource() {
    let harness = test_harness();
    let state = &harness.state;
    capture(
        state,
        SOURCE,
        EXAMPLE_URL,
        "1.1",
        "2020-01-01T00:00:00Z",
        "proxy",
    )
    .await;
    state.start_proxy(8888, true, false, WORKSPACE_ID.to_owned());
    state
        .lock_db_for_ipc()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_activation BEFORE UPDATE OF status ON automation_change_sets
         WHEN NEW.status = 'active' BEGIN SELECT RAISE(ABORT, 'test activation failure'); END;",
        )
        .unwrap();

    let error = state
        .session_patches()
        .create(
            params(SessionPatchMode::Create),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap_err();

    assert_eq!(error.code, "RUNTIME_PUBLISH_FAILED");
    assert!(state.read_rewrite_manager().list_rules().is_empty());
    let conn = state.lock_db_for_ipc().unwrap();
    assert_eq!(
        conn.query_row("SELECT count(*) FROM automation_resources", [], |row| row
            .get::<_, i64>(
            0
        ))
        .unwrap(),
        0
    );
    assert_eq!(
        conn.query_row("SELECT status FROM automation_change_sets", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap(),
        "aborted"
    );
}

#[tokio::test]
async fn temporary_rewrite_requires_manage_automation_permission() {
    let harness = test_harness();
    let error = harness
        .state
        .session_patches()
        .create(
            params(SessionPatchMode::Create),
            CLIENT,
            AutomationPermissions::default(),
            |_| Ok(()),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "CONTROL_PERMISSION_DENIED");
}

#[test]
fn query_scope_requires_explicit_discriminator_when_default_is_unavailable() {
    let url = Url::parse("https://api.example.test/api/?method=drawer&timestamp=1").unwrap();
    assert_eq!(
        resolve_query_keys(&url, None).unwrap().unwrap_err(),
        ["method", "timestamp"]
    );
    assert!(resolve_query_keys(&url, Some(&[]))
        .unwrap()
        .unwrap()
        .is_empty());
    let keys = ["method".to_owned()];
    assert_eq!(
        resolve_query_keys(&url, Some(&keys)).unwrap().unwrap()["method"],
        "drawer"
    );
    let duplicate =
        Url::parse("https://api.example.test/api/?method=drawer&method=launch").unwrap();
    assert_eq!(
        resolve_query_keys(&duplicate, Some(&keys))
            .unwrap_err()
            .code,
        "QUERY_PARAM_INVALID"
    );
}

#[tokio::test]
async fn live_http1_rewrites_only_the_matching_field_until_expiry() {
    let harness = test_harness();
    let state = &harness.state;
    let upstream = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let origin = format!("http://{}", upstream.local_addr().unwrap());
    let captured_url = format!("{origin}/api/?_method=site.get_mydeals_drawer&_timestamp=before");
    capture(
        state,
        SOURCE,
        &captured_url,
        "2",
        "2020-01-01T00:00:00Z",
        "proxy",
    )
    .await;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let proxy_port = listener.local_addr().unwrap().port();
    drop(listener);
    state.start_proxy(proxy_port, false, false, WORKSPACE_ID.to_owned());
    let changed = state
        .session_patches()
        .create(
            params(SessionPatchMode::Create),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(changed["status"], "active");
    let other_workspace = evaluate_offline(
        OfflineEvaluationInput {
            workspace_id: "other-workspace".to_owned(),
            request: OfflineRequestInput {
                method: "POST".to_owned(),
                url: captured_url,
                headers: Vec::new(),
                body_base64: None,
            },
            baseline_response: Some(OfflineResponseInput {
                status: 200,
                headers: Vec::new(),
                body_base64: Some(BASE64_STANDARD.encode(BODY)),
            }),
        },
        state.read_rewrite_manager(),
        state.read_map_manager(),
    )
    .unwrap();
    assert!(other_workspace.rewrite_traces.is_empty());

    let upstream_task = tokio::spawn(async move {
        for body in [BODY, BODY, BODY, r#"{"other":0}"#, BODY] {
            let (mut client, _) = upstream.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(client.read_u8().await.unwrap());
            }
            client.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).as_bytes()).await.unwrap();
        }
    });
    let mut proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: Some(false),
                verify_upstream_tls: false,
                tls_verify_hosts: Arc::from([]),
                ssl_blind_hosts: Arc::from([]),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: Some(WORKSPACE_ID.to_owned()),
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

    let target =
        format!("{origin}/api/?_timestamp=after&_method=site.get_mydeals_drawer&first_launch=0");
    let wait = state.session_patches().wait(
        WaitForSessionPatchParams {
            change_id: changed["changeId"].as_str().unwrap().to_owned(),
            after_watermark: None,
            timeout_ms: 2000,
        },
        automation_permissions(),
        |_| Ok(()),
    );
    let client = async {
        let body = request_through_proxy(proxy_port, "POST", &target).await;
        let completed = completed_session(&mut proxy).await;
        state.upsert_session_async(completed.clone()).await;
        (body, completed)
    };
    let (verified, (body, completed)) = tokio::join!(wait, client);
    assert_eq!(
        body,
        BODY.replace("hide_user_name\":0", "hide_user_name\":1")
    );
    let verified = verified.unwrap();
    assert_eq!(verified["status"], "verified");
    assert_eq!(verified["sessionId"], completed.id);
    assert_eq!(verified["assertions"][0]["actual"], 1);
    assert_eq!(verified["assertions"][0]["expected"], 1);
    assert_eq!(verified["ruleTrace"]["outcome"], "success");
    assert_eq!(completed.summary.http_version, "1.1");
    assert_eq!(
        completed.rewrite_traces[0].rule_id,
        changed["ruleId"].as_str().unwrap()
    );
    assert_eq!(
        completed.rewrite_traces[0].entries[0].before.as_deref(),
        Some("0")
    );
    assert_eq!(
        completed.rewrite_traces[0].entries[0].after.as_deref(),
        Some("1")
    );

    let other_endpoint = format!("{origin}/api/?_method=app.launch");
    assert_eq!(
        request_through_proxy(proxy_port, "POST", &other_endpoint).await,
        BODY
    );
    assert!(completed_session(&mut proxy)
        .await
        .rewrite_traces
        .is_empty());
    assert_eq!(
        request_through_proxy(proxy_port, "GET", &target).await,
        BODY
    );
    assert!(completed_session(&mut proxy)
        .await
        .rewrite_traces
        .is_empty());

    assert_eq!(
        request_through_proxy(proxy_port, "POST", &target).await,
        r#"{"other":0}"#
    );
    let skipped = completed_session(&mut proxy).await;
    assert_eq!(skipped.rewrite_traces[0].outcome, "skipped");
    assert_eq!(skipped.rewrite_traces[0].entries[0].kind, "skip");

    let deadline = Utc::now() - chrono::Duration::seconds(1);
    state
        .lock_db_for_ipc()
        .unwrap()
        .execute(
            "UPDATE automation_change_sets SET expires_at=?1 WHERE id=?2",
            [
                deadline.to_rfc3339().as_str(),
                changed["changeId"].as_str().unwrap(),
            ],
        )
        .unwrap();
    state.republish_automation_runtime().unwrap();
    assert_eq!(
        request_through_proxy(proxy_port, "POST", &target).await,
        BODY
    );
    assert!(completed_session(&mut proxy)
        .await
        .rewrite_traces
        .is_empty());

    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

const PATCH_URL: &str =
    "https://api.example.test/api/?_method=site.get_mydeals_drawer&_timestamp=gone";
const PATCH_BODY: &str = r#"{ "ab": {"new_checkout":false,"new_receipt":false}, "ui": {"promo_banners":["a"]}, "other":1 }"#;

fn patch_params(mode: SessionPatchMode) -> CreateSessionPatchParams {
    let op = |json_path: &str, value: Value, existing_type: SessionPatchTargetType| {
        aiproxy_agent_control::SessionPatchOp {
            json_path: json_path.to_owned(),
            value,
            existing_type,
        }
    };
    CreateSessionPatchParams {
        mode,
        session_id: SOURCE.to_owned(),
        ops: vec![
            op(
                "$.ab.new_checkout",
                json!(true),
                SessionPatchTargetType::Scalar,
            ),
            op(
                "$.ab.new_receipt",
                json!(true),
                SessionPatchTargetType::Scalar,
            ),
            op(
                "$.ui.promo_banners",
                json!([]),
                SessionPatchTargetType::Array,
            ),
        ],
        match_query_keys: None,
        ttl_seconds: 600,
        idempotency_key: Some("session-patch-test-0001".to_owned()),
    }
}

#[tokio::test]
async fn patch_preview_and_invalid_operations_do_not_publish() {
    let harness = test_harness();
    let state = &harness.state;
    capture(
        state,
        SOURCE,
        PATCH_URL,
        "1.1",
        "2020-01-01T00:00:00Z",
        "proxy",
    )
    .await;
    state.start_proxy(8888, true, false, WORKSPACE_ID.to_owned());

    let preview = state
        .session_patches()
        .create(
            patch_params(SessionPatchMode::Preview),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(preview["status"], "ready");
    assert_eq!(preview["ops"].as_array().unwrap().len(), 3);
    assert!(state.read_rewrite_manager().list_rules().is_empty());

    let mut overlapping = patch_params(SessionPatchMode::Create);
    overlapping.ops[1].json_path = "$.ab.new_checkout.child".to_string();
    assert_eq!(
        state
            .session_patches()
            .create(overlapping, CLIENT, automation_permissions(), |_| Ok(()))
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGUMENT"
    );
    let mut mistyped = patch_params(SessionPatchMode::Create);
    mistyped.ops[2].value = json!(1);
    assert_eq!(
        state
            .session_patches()
            .create(mistyped, CLIENT, automation_permissions(), |_| Ok(()))
            .await
            .unwrap_err()
            .code,
        "INVALID_ARGUMENT"
    );
    assert!(state.read_rewrite_manager().list_rules().is_empty());
}

#[tokio::test]
async fn live_patch_verifies_three_fields_and_skips_atomically() {
    let harness = test_harness();
    let state = &harness.state;
    let upstream = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let origin = format!("http://{}", upstream.local_addr().unwrap());
    let captured_url = PATCH_URL.replace("https://api.example.test", &origin);
    capture(
        state,
        SOURCE,
        &captured_url,
        "1.1",
        "2020-01-01T00:00:00Z",
        "proxy",
    )
    .await;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let proxy_port = listener.local_addr().unwrap().port();
    drop(listener);
    state.start_proxy(proxy_port, false, false, WORKSPACE_ID.to_owned());
    let changed = state
        .session_patches()
        .create(
            patch_params(SessionPatchMode::Create),
            CLIENT,
            automation_permissions(),
            |_| Ok(()),
        )
        .await
        .unwrap();
    assert_eq!(changed["status"], "active");
    assert_eq!(changed["fieldCount"], 3);

    let body_without_banners = r#"{ "ab": {"new_checkout":false,"new_receipt":false}, "other":1 }"#;
    let upstream_task = tokio::spawn(async move {
        for body in [PATCH_BODY, body_without_banners] {
            let (mut client, _) = upstream.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(client.read_u8().await.unwrap());
            }
            client.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).as_bytes()).await.unwrap();
        }
    });
    let mut proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: Some(false),
                verify_upstream_tls: false,
                tls_verify_hosts: Arc::from([]),
                ssl_blind_hosts: Arc::from([]),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: Some(WORKSPACE_ID.to_owned()),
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

    let target = format!("{origin}/api/?_method=site.get_mydeals_drawer&_timestamp=after");
    let wait = state.session_patches().wait(
        WaitForSessionPatchParams {
            change_id: changed["changeId"].as_str().unwrap().to_owned(),
            after_watermark: None,
            timeout_ms: 2000,
        },
        automation_permissions(),
        |_| Ok(()),
    );
    let client = async {
        let body = request_through_proxy(proxy_port, "POST", &target).await;
        let completed = completed_session(&mut proxy).await;
        state.upsert_session_async(completed.clone()).await;
        (body, completed)
    };
    let (verified, (body, _)) = tokio::join!(wait, client);
    let rewritten: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(rewritten["ab"]["new_checkout"], true);
    assert_eq!(rewritten["ab"]["new_receipt"], true);
    assert_eq!(rewritten["ui"]["promo_banners"], json!([]));
    let verified = verified.unwrap();
    assert_eq!(verified["status"], "verified");
    assert_eq!(verified["evidenceLevel"], "external");
    let assertions = verified["assertions"].as_array().unwrap();
    assert_eq!(assertions.len(), 3);
    assert!(assertions
        .iter()
        .all(|assertion| assertion["passed"] == true));
    assert_eq!(assertions[2]["valueAvailable"], true);

    // The next response lacks one target: the whole group must be skipped.
    let skip_wait = state.session_patches().wait(
        WaitForSessionPatchParams {
            change_id: changed["changeId"].as_str().unwrap().to_owned(),
            after_watermark: verified["watermark"].as_str().map(str::to_owned),
            timeout_ms: 2000,
        },
        automation_permissions(),
        |_| Ok(()),
    );
    let skipped_client = async {
        let body = request_through_proxy(proxy_port, "POST", &target).await;
        let completed = completed_session(&mut proxy).await;
        state.upsert_session_async(completed.clone()).await;
        (body, completed)
    };
    let (skipped, (body, completed)) = tokio::join!(skip_wait, skipped_client);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        serde_json::from_str::<Value>(body_without_banners).unwrap()
    );
    assert_eq!(completed.rewrite_traces[0].outcome, "skipped");
    let skipped = skipped.unwrap();
    assert_eq!(skipped["status"], "skipped");
    assert_eq!(skipped["assertions"].as_array().unwrap().len(), 3);
    assert!(skipped["assertions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|assertion| assertion["passed"] == false));

    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}
