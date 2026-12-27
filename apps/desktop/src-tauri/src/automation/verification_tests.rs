use aiproxy_proxy_core::{
    BodyCaptureState, MapTrace, ProxyBodyReference, ProxyHeaderEntry, ProxySessionDetail,
    RewriteTrace, RewriteTraceEntry, AUTOMATION_VERIFICATION_HEADER,
};
use tauri::async_runtime::block_on;

use super::tests::{
    apply_validated, automation_permissions, managed_map_plan, rewrite_plan, rewrite_resource,
    session_fixture, test_harness, TestHarness, WORKSPACE_ID,
};
use super::*;

fn fixture(id: &str) -> ProxySessionDetail {
    session_fixture(id, &chrono::Utc::now().to_rfc3339(), Some("proxy"))
}

fn assertion(subject: &str, path: Option<&str>, expected: Option<Value>) -> AutomationAssertion {
    AutomationAssertion {
        id: format!("{subject}-{}", path.unwrap_or_default()),
        subject: subject.into(),
        path: path.map(str::to_string),
        operator: if expected.is_some() {
            "equals"
        } else {
            "notExists"
        }
        .into(),
        expected,
    }
}

fn active_rewrite(harness: &TestHarness) -> AutomationApplyResult {
    harness
        .state
        .start_proxy(8888, true, false, WORKSPACE_ID.into());
    let plan = rewrite_plan(
        "verification-evidence-0001",
        "persistent",
        rewrite_resource("Evidence test", "api.example.com", true),
    );
    apply_validated(harness, &plan, &automation_permissions()).unwrap()
}

fn rewritten(id: &str, applied: &AutomationApplyResult, outcome: &str) -> ProxySessionDetail {
    let mut detail = fixture(id);
    detail.rewrite_traces.push(RewriteTrace {
        rule_id: applied.resource_ids_by_ref["rewrite"].clone(),
        rule_name: "Evidence test".into(),
        duration_ms: 1,
        stage: "request".into(),
        rewrite_type: "header".into(),
        outcome: outcome.into(),
        entries: vec![RewriteTraceEntry {
            kind: "header".into(),
            key: Some("X-Agent-Experiment".into()),
            before: None,
            after: Some("active".into()),
            message: None,
            sequence: 0,
        }],
    });
    detail
}

fn verify_external(
    harness: &TestHarness,
    change: &AutomationApplyResult,
    id: &str,
    assertions: Vec<AutomationAssertion>,
) -> AutomationVerificationResult {
    block_on(harness.state.verify_automation_change(
        VerifyAutomationChangeParams {
            change_id: change.change_id.clone(),
            mode: "external".into(),
            baseline_session_ids: Vec::new(),
            requests: Vec::new(),
            external_session_ids: vec![id.into()],
            assertions,
        },
        automation_permissions(),
    ))
    .unwrap()
}

#[test]
fn external_verification_loads_the_same_committed_entries_with_or_without_cached_detail() {
    let harness = test_harness();
    let change = active_rewrite(&harness);
    let state = &harness.state;
    let mut pending = fixture("warm");
    pending.summary.status_code = 0;
    block_on(state.upsert_session_async(pending));
    state.read_session_detail("warm").unwrap().unwrap();
    for id in ["cold", "warm"] {
        block_on(state.upsert_session_async(rewritten(id, &change, "success")));
        let result = verify_external(
            &harness,
            &change,
            id,
            vec![assertion(
                "ruleTrace",
                Some("$.rewrite[0].entries[0].after"),
                Some(json!("active")),
            )],
        );
        assert_eq!(result.status, "passed", "{id}: {result:?}");
        assert_eq!(
            result.requests[0].matched_rule_ids,
            [change.resource_ids_by_ref["rewrite"].clone()]
        );
    }
}

#[test]
fn stale_workspace_and_pending_sessions_cannot_supply_verification_evidence() {
    let harness = test_harness();
    let change = active_rewrite(&harness);
    let state = &harness.state;
    let mut detail = rewritten("other", &change, "success");
    detail.summary.status_code = 0;
    block_on(state.upsert_session_async(detail.clone()));
    assert_eq!(
        state
            .verification_detail("other", Some(WORKSPACE_ID))
            .unwrap_err()
            .code,
        "INSUFFICIENT_EVIDENCE"
    );
    detail.summary.status_code = 200;
    block_on(state.upsert_session_async(detail));
    assert!(state
        .verification_detail("other", Some("another-workspace"))
        .unwrap()
        .rewrite_traces
        .is_empty());
}

#[test]
fn external_verification_rejects_failed_or_skipped_target_rewrites_despite_http_success() {
    let harness = test_harness();
    let change = active_rewrite(&harness);
    for outcome in ["error", "skipped"] {
        block_on(
            harness
                .state
                .upsert_session_async(rewritten(outcome, &change, outcome)),
        );
        let result = verify_external(
            &harness,
            &change,
            outcome,
            vec![assertion("status", None, Some(json!(200)))],
        );
        assert_eq!(result.status, "rule_failed");
    }
}

#[test]
fn external_verification_does_not_accept_real_200_after_map_local_failure() {
    let harness = test_harness();
    harness
        .state
        .start_proxy(8888, true, false, WORKSPACE_ID.into());
    let change = apply_validated(&harness, &managed_map_plan(), &automation_permissions()).unwrap();
    let mut detail = fixture("fallback");
    detail.map_traces.push(MapTrace {
        rule_id: change.resource_ids_by_ref["map"].clone(),
        rule_name: "Managed mock".into(),
        mode: "local".into(),
        outcome: "failed".into(),
        failure_reason: Some("Local file unavailable".into()),
        source_pattern: detail.summary.url.clone(),
        original_url: detail.summary.url.clone(),
        target_value: "mock.json".into(),
        mapped_url: None,
        local_path: None,
        duration_ms: 1,
    });
    block_on(harness.state.upsert_session_async(detail));
    let result = verify_external(
        &harness,
        &change,
        "fallback",
        vec![assertion("status", None, Some(json!(200)))],
    );
    assert!(result.requests[0].assertions[0].passed);
    assert_eq!(result.status, "rule_failed");
}

#[test]
fn proxy_uses_only_the_exact_marker_after_the_watermark_and_waits_for_completion() {
    let harness = test_harness();
    let state = &harness.state;
    let marker = uuid::Uuid::new_v4().to_string();
    let marked = |id: &str, name: &str, value: &str| {
        let mut detail = fixture(id);
        detail.request_headers.push(ProxyHeaderEntry {
            name: name.to_ascii_uppercase(),
            value: value.into(),
            is_pseudo: None,
        });
        detail
    };
    block_on(state.upsert_session_async(marked("old", AUTOMATION_VERIFICATION_HEADER, &marker)));
    let mut after = state.verification_watermark().unwrap();
    for other in [
        fixture("ordinary"),
        marked("wrong-header", "x-other", &marker),
        marked(
            "other-request",
            AUTOMATION_VERIFICATION_HEADER,
            &format!("{marker}-other"),
        ),
    ] {
        block_on(state.upsert_session_async(other));
    }
    let mut target = marked("target", AUTOMATION_VERIFICATION_HEADER, &marker);
    target.summary.status_code = 0;
    block_on(state.upsert_session_async(target.clone()));
    assert!(state
        .completed_verification(&mut after, &marker, None)
        .unwrap()
        .is_none());
    assert_eq!(after, state.verification_watermark().unwrap());
    target.summary.status_code = 200;
    block_on(state.upsert_session_async(target));
    let matched = block_on(state.find_verification_session(after, &marker, None))
        .unwrap()
        .unwrap();
    assert_eq!(matched.id, "target");
    assert_eq!(matched.summary.status_code, 200);
}

fn body(bytes: &[u8], truncated: bool) -> ProxyBodyReference {
    ProxyBodyReference::from_decoded_bytes(
        bytes.to_vec(),
        Some("application/json".into()),
        bytes.len(),
        truncated,
        true,
        None,
    )
}

#[test]
fn offline_negative_assertions_require_valid_json_and_distinguish_null_from_missing() {
    let harness = test_harness();
    let change = active_rewrite(&harness);
    for (id, bytes, expected) in [
        ("missing", "{}", "passed"),
        ("null", r#"{"offer":null}"#, "assertion_failed"),
        ("malformed", "{", "insufficient_evidence"),
    ] {
        let mut detail = fixture(id);
        detail.response_body = Some(body(bytes.as_bytes(), false));
        block_on(harness.state.upsert_session_async(detail));
        let result = block_on(harness.state.verify_automation_change(
            VerifyAutomationChangeParams {
                change_id: change.change_id.clone(),
                mode: "offline".into(),
                baseline_session_ids: vec![id.into()],
                requests: vec![VerificationRequest {
                    r#ref: id.into(),
                    baseline_session_id: Some(id.into()),
                    method: Some("GET".into()),
                    url: Some("https://api.example.com/v1/items?orderId=7&orderid=9".into()),
                    headers: Vec::new(),
                    body: None,
                    json_set: BTreeMap::new(),
                }],
                external_session_ids: Vec::new(),
                assertions: vec![
                    assertion("responseBody", Some("$.offer"), None),
                    assertion("queryParam", Some("orderId"), Some(json!("7"))),
                    assertion("queryParam", Some("orderid"), Some(json!("9"))),
                    assertion(
                        "requestHeader",
                        Some("X-AGENT-Experiment"),
                        Some(json!("active")),
                    ),
                ],
            },
            automation_permissions(),
        ))
        .unwrap();
        assert_eq!(result.status, expected, "{id}: {result:?}");
        assert!(result.requests[0].assertions[1..].iter().all(|a| a.passed));
    }
}

#[test]
fn external_negative_assertions_reject_unreadable_dropped_and_truncated_bodies() {
    let mut detail = fixture("unavailable");
    detail.response_body = Some(ProxyBodyReference::from_file_path(
        "nonexistent-body-file".into(),
        None,
        None,
        10,
        false,
        true,
        None,
    ));
    let assertions = [assertion("responseBody", Some("$.offer"), None)];
    for case in ["unreadable", "truncated", "dropped"] {
        if case == "truncated" {
            detail.response_body = Some(body(b"{}", true));
        } else if case == "dropped" {
            detail.response_body_state = Some(BodyCaptureState::Dropped);
            detail.response_body = None;
        }
        let mut status = "passed".to_string();
        let results = VerificationObservations::session(&detail, &[]).evaluate(
            &assertions,
            &mut status,
            || captured_body(&detail),
        );
        assert!(!results[0].passed, "{case}");
        assert_eq!(status, "insufficient_evidence");
    }
}

#[test]
fn query_param_names_are_exact_in_live_modes_and_do_not_need_a_body_read() {
    let mut detail = fixture("query");
    detail.summary.url.push_str("?orderId=7&orderid=9");
    for observations in [
        VerificationObservations::session(&detail, &[]),
        VerificationObservations::proxy(200, &detail.summary.url, &[], 1, Some(&detail), &[]),
    ] {
        let mut status = "passed".to_string();
        let results = observations.evaluate(
            &[
                assertion("queryParam", Some("orderId"), None),
                assertion("queryParam", Some("ORDERID"), None),
            ],
            &mut status,
            || panic!("unexpected body read"),
        );
        assert_eq!(results[0].actual, Some(json!("7")));
        assert!(!results[0].passed);
        assert!(results[1].passed);
        assert_eq!(status, "assertion_failed");
    }
}

#[test]
fn live_proxy_correlates_repeated_urls_without_forwarding_the_marker() {
    use std::sync::Arc;

    use aiproxy_proxy_core::{
        start_loopback_proxy_server, ProxyConfig, ProxyManagers, ProxyRuntimeConfig,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let harness = test_harness();
    let state = &harness.state;
    let upstream = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    upstream.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", upstream.local_addr().unwrap());
    let target = format!("{origin}/v1/items");
    let mut rule = rewrite_resource("Live verification", "127.0.0.1", true);
    rule.r#match.url_pattern = target.clone();
    rule.r#match.match_type = Some("exact".into());
    let plan = rewrite_plan("live-verification-0001", "persistent", rule);
    let mut permissions = automation_permissions();
    permissions.proxied_verification_origins = vec![origin];
    let change = apply_validated(&harness, &plan, &permissions).unwrap();
    let params = VerifyAutomationChangeParams {
        change_id: change.change_id,
        mode: "proxy".into(),
        baseline_session_ids: vec![],
        external_session_ids: vec![],
        requests: ["first", "second"]
            .into_iter()
            .map(|name| VerificationRequest {
                r#ref: name.into(),
                baseline_session_id: None,
                method: Some("GET".into()),
                url: Some(target.clone()),
                headers: vec![],
                body: None,
                json_set: BTreeMap::new(),
            })
            .collect(),
        assertions: vec![assertion("status", None, Some(json!(200)))],
    };

    block_on(async {
        let upstream = tokio::net::TcpListener::from_std(upstream).unwrap();
        let mut proxy = start_loopback_proxy_server(
            ProxyConfig {
                runtime: ProxyRuntimeConfig {
                    port: 0,
                    ssl_enabled: false,
                    http2_enabled: Some(false),
                    verify_upstream_tls: false,
                    tls_verify_hosts: Arc::from([]),
                    ssl_blind_hosts: Arc::from([]),
                    upstream_proxy: None,
                    ssl_proxying: None,
                },
                workspace_id: Some(WORKSPACE_ID.into()),
                event_emitter: None,
            },
            ProxyManagers {
                tls: None,
                breakpoint: None,
                script: None,
                throttle: None,
                dns: None,
                rewrite: Some(state.read_rewrite_manager()),
                map: Some(state.read_map_manager()),
            },
        )
        .await
        .unwrap();
        state.start_proxy(proxy.bound_port, false, false, WORKSPACE_ID.into());
        let respond = async {
            for _ in 0..2 {
                let (mut connection, _) = upstream.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(connection.read_u8().await.unwrap());
                }
                let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
                assert!(head.contains("x-agent-experiment: active"));
                assert!(!head.contains(AUTOMATION_VERIFICATION_HEADER));
                connection
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .await
                    .unwrap();
            }
        };
        let collect = async {
            let mut ids = Vec::new();
            let mut markers = HashSet::new();
            for _ in 0..2 {
                let detail = tests::completed_session(&mut proxy).await;
                let marker = detail
                    .request_headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case(AUTOMATION_VERIFICATION_HEADER))
                    .unwrap();
                assert!(markers.insert(uuid::Uuid::parse_str(&marker.value).unwrap()));
                ids.push(detail.id.clone());
                state.upsert_session_async(detail).await;
            }
            ids
        };
        let (result, (), ids) = tokio::time::timeout(Duration::from_secs(12), async {
            tokio::join!(
                state.verify_automation_change(params, permissions),
                respond,
                collect
            )
        })
        .await
        .unwrap();
        proxy.server_handle.shutdown().await;
        let result = result.unwrap();
        assert_eq!(result.status, "passed", "{result:?}");
        assert_eq!(result.evidence_session_ids, ids);
    });
}

#[test]
fn malformed_json_paths_are_not_evidence_of_absence() {
    let input = assertion("responseBody", Some("$.items[bad]"), None);
    assert_eq!(
        validate_assertion(&input).unwrap_err().code,
        "INVALID_ARGUMENT"
    );
}
