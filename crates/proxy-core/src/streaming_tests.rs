//! Regression tests for P0-4: SSE incremental passthrough, the response-mode
//! gate, and response spool quota / permissions / TTL cleanup.
//!
//! Kept out of the giant `tests.rs` on purpose so the streaming work can land
//! and merge independently. Tests drive the real proxy listener and a raw mock
//! upstream over loopback so they observe actual wire framing and chunk timing.

use super::*;
use crate::streaming::{response_mode_for_request, ResponseMode};
use crate::upstream::{
    read_hyper_response_body_with_limit_for_test, spool_test_support, SpooledResponsePathGuard,
};
use http::header::HeaderMap;
use http::Method;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn no_managers() -> ProxyManagers {
    ProxyManagers {
        tls: None,
        breakpoint: None,
        rewrite: None,
        map: None,
        script: None,
        throttle: None,
        dns: None,
    }
}

fn proxy_config(port: u16) -> ProxyConfig {
    ProxyConfig {
        runtime: ProxyRuntimeConfig {
            port,
            ssl_enabled: false,
            http2_enabled: None,
            verify_upstream_tls: false,
            tls_verify_hosts: Arc::from(Vec::<String>::new()),
            ssl_blind_hosts: Arc::from(Vec::<String>::new()),
            upstream_proxy: None,
            ssl_proxying: None,
        },
        workspace_id: None,
        event_emitter: None,
    }
}

fn test_request(method: &str, url: &str) -> ParsedProxyRequest {
    let url = Url::parse(url).unwrap();
    ParsedProxyRequest {
        body: Vec::new(),
        body_size_bytes: 0,
        body_truncated: false,
        client_address: None,
        headers: HeaderMap::new(),
        host: url.host_str().unwrap().to_string(),
        method: Method::from_bytes(method.as_bytes()).unwrap(),
        path: build_request_path(&url),
        protocol: "http".to_string(),
        query_params: Vec::new(),
        raw_request: String::new(),
        request_headers: Vec::new(),
        request_id: format!("streaming-gate-test-{}", Uuid::new_v4()),
        url,
        tls_cipher_suite: None,
        tls_protocol: None,
    }
}

fn rewrite_rule_for_test(id: &str, stage: &str, url_pattern: &str) -> RewriteRule {
    RewriteRule {
        actions: None,
        id: id.to_string(),
        enabled: true,
        name: id.to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: stage.to_string(),
            url_pattern: url_pattern.to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-rewritten",
            "operation": "set",
            "target": "response",
            "value": "1"
        }),
    }
}

fn response_body_rule_for_test(id: &str, url_pattern: &str, mode: &str) -> RewriteRule {
    let payload = if mode == "fields" {
        json!({
            "contentType": "application/json",
            "fields": [
                { "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json" }
            ],
            "mode": "fields",
            "target": "response",
            "text": ""
        })
    } else {
        json!({
            "contentType": "application/json",
            "mode": mode,
            "target": "response",
            "text": "{\"replaced\":true}"
        })
    };
    RewriteRule {
        actions: None,
        id: id.to_string(),
        enabled: true,
        name: id.to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: url_pattern.to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
        payload,
    }
}

fn script_manager_for_test(stage: &str, url_pattern: &str) -> Arc<ScriptManager> {
    let compiled = compile_script_rule(ScriptRule {
        id: "script-sse".to_string(),
        workspace_id: "default".to_string(),
        name: "SSE script".to_string(),
        note: None,
        enabled: true,
        priority: 10,
        r#match: ScriptRuleMatch {
            url_pattern: url_pattern.to_string(),
            methods: vec!["GET".to_string()],
            stage: stage.to_string(),
            match_type: None,
        },
        language: ScriptRuleLanguage::JavaScript,
        source_type: ScriptRuleSourceType::Inline,
        source_code: "export function onResponse(ctx) {}".to_string(),
        source_path: None,
        entrypoints: ScriptEntrypoints {
            on_request: false,
            on_response: true,
        },
    })
    .expect("script rule compiles");
    let manager = Arc::new(ScriptManager::new());
    manager.set_rules(vec![compiled]);
    manager
}

fn throttle_selection_for_test(stage: &str) -> ThrottleRuntimeSelection {
    ThrottleRuntimeSelection {
        profile: ThrottleProfileData {
            id: "profile-1".to_string(),
            download_kbps: 0,
            enabled: true,
            latency_ms: 0,
            name: "Profile".to_string(),
            note: None,
            packet_loss_ratio: 0.0,
            preset: false,
            upload_kbps: 0,
            workspace_id: "default".to_string(),
        },
        rule: Some(ThrottleRuleData {
            id: "throttle-1".to_string(),
            enabled: true,
            methods: Vec::new(),
            name: "Throttle".to_string(),
            note: None,
            priority: 10,
            profile_id: "profile-1".to_string(),
            stage: stage.to_string(),
            url_pattern: "example.com/events".to_string(),
            match_type: None,
            workspace_id: "default".to_string(),
        }),
    }
}

async fn read_http_request_head(stream: &mut TcpStream) -> String {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await.expect("read request head");
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8_lossy(&buffer).to_string()
}

async fn write_chunked_frame(stream: &mut TcpStream, payload: &[u8]) {
    let mut frame = format!("{:x}\r\n", payload.len()).into_bytes();
    frame.extend_from_slice(payload);
    frame.extend_from_slice(b"\r\n");
    stream.write_all(&frame).await.unwrap();
    stream.flush().await.unwrap();
}

/// Decode an HTTP/1.1 chunked body (size lines + data + final zero chunk).
fn dechunk(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let line_end = body
            .windows(2)
            .position(|window| window == b"\r\n")
            .expect("chunk size line terminator");
        let size_text = std::str::from_utf8(&body[..line_end]).expect("ascii chunk size");
        let size = usize::from_str_radix(size_text.trim(), 16).expect("hex chunk size");
        body = &body[line_end + 2..];
        if size == 0 {
            break;
        }
        out.extend_from_slice(&body[..size]);
        assert_eq!(&body[size..size + 2], b"\r\n");
        body = &body[size + 2..];
    }
    out
}

async fn next_completed_session(
    receiver: &mut crate::capture_budget::CaptureReceiver<ProxySessionDetail>,
) -> ProxySessionDetail {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let session = receiver.recv().await.expect("session channel open");
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for the completed streaming session")
}

const SSE_BODY: &str = "event: tick\ndata: 0\n\nevent: tick\ndata: 1\n\nevent: tick\ndata: 2\n\nevent: tick\ndata: 3\n\n";

/// Spawn an upstream that emits the four SSE events above, with a short pause
/// between events. `on_first_event_seen` (if set) is awaited after event 0 so a
/// test can prove the client received it while the upstream was still open.
/// `done` is set right after the last event, before the terminating chunk.
async fn spawn_raw_sse_upstream(
    listener: TcpListener,
    first_event_seen: Option<Arc<tokio::sync::Notify>>,
    saw_client_early: Option<Arc<AtomicBool>>,
    done: Option<Arc<AtomicBool>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept upstream client");
        let _ = read_http_request_head(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\n\
                  Content-Type: text/event-stream; charset=utf-8\r\n\
                  Cache-Control: no-cache\r\n\
                  Transfer-Encoding: chunked\r\n\
                  Connection: close\r\n\
                  \r\n",
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();

        let events = [
            "event: tick\ndata: 0\n\n",
            "event: tick\ndata: 1\n\n",
            "event: tick\ndata: 2\n\n",
            "event: tick\ndata: 3\n\n",
        ];
        write_chunked_frame(&mut stream, events[0].as_bytes()).await;
        if let Some(notify) = first_event_seen
            && tokio::time::timeout(Duration::from_secs(2), notify.notified())
                .await
                .is_ok()
            && let Some(flag) = &saw_client_early
        {
            flag.store(true, Ordering::SeqCst);
        }
        for event in &events[1..] {
            tokio::time::sleep(Duration::from_millis(120)).await;
            write_chunked_frame(&mut stream, event.as_bytes()).await;
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
        if let Some(flag) = done {
            flag.store(true, Ordering::SeqCst);
        }
        stream.write_all(b"0\r\n\r\n").await.unwrap();
        stream.flush().await.unwrap();
    })
}

async fn send_raw_proxy_get(proxy_port: u16, target: &str, extra_headers: &str) -> TcpStream {
    let mut client = TcpStream::connect(("127.0.0.1", proxy_port))
        .await
        .expect("connect to proxy");
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n{extra_headers}Connection: close\r\n\r\n"
    );
    client.write_all(request.as_bytes()).await.unwrap();
    client
}

async fn spawn_static_raw_upstream(
    listener: TcpListener,
    raw_response: Vec<u8>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept upstream client");
        let _ = read_http_request_head(&mut stream).await;
        stream.write_all(&raw_response).await.unwrap();
        stream.flush().await.unwrap();
    })
}

fn response_fields_rule(
    id: &str,
    url_pattern: &str,
    mode: &str,
    fields: serde_json::Value,
) -> RewriteRule {
    RewriteRule {
        actions: None,
        id: id.to_string(),
        enabled: true,
        name: id.to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: url_pattern.to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "fields": fields,
            "mode": mode,
            "target": "response",
            "text": ""
        }),
    }
}

fn response_header_rule_for_test(
    id: &str,
    url_pattern: &str,
    name: &str,
    value: &str,
) -> RewriteRule {
    let mut rule = rewrite_rule_for_test(id, "response", url_pattern);
    rule.priority = 20;
    rule.payload = json!({
        "headerName": name,
        "operation": "set",
        "target": "response",
        "value": value
    });
    rule
}

// ---------------------------------------------------------------------------
// Response-mode gate
// ---------------------------------------------------------------------------

#[test]
fn gate_passes_only_when_no_response_stage_transformation_applies() {
    let request = test_request("GET", "http://example.com/events");
    let plain_snapshot = capture_rule_snapshot(&None, &None);

    // No rules at all → SSE may stream.
    assert_eq!(
        response_mode_for_request(&request, "default", &plain_snapshot, &None, &None, &None),
        ResponseMode::Passthrough
    );

    // Matching response-stage header rewrite can stream; the header is
    // applied before forwarding and the SSE body passes through unchanged.
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(rewrite_rule_for_test(
        "rewrite-sse",
        "response",
        "example.com/events",
    ));
    let snapshot = capture_rule_snapshot(&Some(Arc::clone(&rewrite)), &None);
    assert_eq!(
        response_mode_for_request(&request, "default", &snapshot, &None, &None, &None),
        ResponseMode::Passthrough
    );

    // Matching response-stage body fields rewrite streams per event.
    let fields_rewrite = Arc::new(RewriteManager::new());
    fields_rewrite.save_rule(response_body_rule_for_test(
        "rewrite-sse-fields",
        "example.com/events",
        "fields",
    ));
    let fields_snapshot = capture_rule_snapshot(&Some(Arc::clone(&fields_rewrite)), &None);
    assert_eq!(
        response_mode_for_request(&request, "default", &fields_snapshot, &None, &None, &None),
        ResponseMode::StreamingBodyRewrite
    );

    // Whole-body replace needs the complete response and must buffer.
    let replace_rewrite = Arc::new(RewriteManager::new());
    replace_rewrite.save_rule(response_body_rule_for_test(
        "rewrite-sse-replace",
        "example.com/events",
        "replace",
    ));
    let replace_snapshot = capture_rule_snapshot(&Some(Arc::clone(&replace_rewrite)), &None);
    assert_eq!(
        response_mode_for_request(&request, "default", &replace_snapshot, &None, &None, &None),
        ResponseMode::BufferForMutation("response_rewrite_rule")
    );

    // Matching response-stage script → must buffer.
    let script = Some(script_manager_for_test("response", "example.com/events"));
    assert_eq!(
        response_mode_for_request(&request, "default", &plain_snapshot, &script, &None, &None),
        ResponseMode::BufferForMutation("response_script_rule")
    );

    // Matching response-stage breakpoint → must buffer.
    let breakpoint = Arc::new(BreakpointManager::new());
    breakpoint.set_rules(vec![BreakpointRule {
        id: "bp-sse".to_string(),
        enabled: true,
        url_pattern: "example.com/events".to_string(),
        methods: vec!["GET".to_string()],
        stage: BreakpointStage::Response,
        match_type: None,
    }]);
    let breakpoint = Some(breakpoint);
    assert_eq!(
        response_mode_for_request(
            &request,
            "default",
            &plain_snapshot,
            &None,
            &breakpoint,
            &None
        ),
        ResponseMode::BufferForMutation("response_breakpoint_rule")
    );

    // Matching response-stage throttle is stream-safe (latency/loss before
    // the head, bandwidth shaping on the live body).
    let throttle = Some(throttle_selection_for_test("response"));
    assert_eq!(
        response_mode_for_request(
            &request,
            "default",
            &plain_snapshot,
            &None,
            &None,
            &throttle
        ),
        ResponseMode::Passthrough
    );
}

#[test]
fn spool_quota_error_is_classified_for_the_explicit_502_message() {
    let quota = ProxyError::upstream(
        crate::error::UpstreamFailureKind::Other,
        "response spool quota exceeded: global limit 1073741824 bytes reached",
    );
    assert!(
        crate::upstream::is_response_spool_quota_error(&quota),
        "quota rejection must be recognized by the proxy error response path"
    );
    let reset = ProxyError::upstream(
        crate::error::UpstreamFailureKind::UpstreamReset,
        "failed to read upstream response body",
    );
    assert!(
        !crate::upstream::is_response_spool_quota_error(&reset),
        "ordinary upstream resets keep the generic 502 message"
    );

    // Regression: the reader wraps reservation failures with a phase prefix.
    // Classification must still preserve the quota message and `other` kind.
    for wrapped in [
        "write spooled response chunk: response spool quota exceeded: global limit 1024 bytes reached",
        "seed spooled response body: response spool quota exceeded: global limit 1024 bytes reached",
    ] {
        let classified = crate::upstream::classify_response_body_read_error(wrapped);
        assert!(
            matches!(
                &classified,
                ProxyError::UpstreamError {
                    kind: crate::error::UpstreamFailureKind::Other,
                    message,
                } if message.contains("response spool quota exceeded")
            ),
            "wrapped quota error must keep the explicit message and Other kind: {classified:?}"
        );
        assert!(crate::upstream::is_response_spool_quota_error(&classified));
    }
    let reset = crate::upstream::classify_response_body_read_error(
        "write spooled response chunk: connection reset by peer",
    );
    assert!(matches!(
        reset,
        ProxyError::UpstreamError {
            kind: crate::error::UpstreamFailureKind::UpstreamReset,
            ..
        }
    ));
}

#[test]
fn gate_ignores_request_only_rules_unrelated_urls_and_head_requests() {
    let request = test_request("GET", "http://example.com/events");
    let plain_snapshot = capture_rule_snapshot(&None, &None);

    // Request-stage rewrite does not need the response body.
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(rewrite_rule_for_test(
        "rewrite-request",
        "request",
        "example.com/events",
    ));
    let snapshot = capture_rule_snapshot(&Some(Arc::clone(&rewrite)), &None);
    assert_eq!(
        response_mode_for_request(&request, "default", &snapshot, &None, &None, &None),
        ResponseMode::Passthrough
    );

    // A response rewrite for a different URL must not disable SSE streaming.
    let unrelated = Arc::new(RewriteManager::new());
    unrelated.save_rule(rewrite_rule_for_test(
        "rewrite-other",
        "response",
        "other.example.com/not-this",
    ));
    let snapshot = capture_rule_snapshot(&Some(unrelated), &None);
    assert_eq!(
        response_mode_for_request(&request, "default", &snapshot, &None, &None, &None),
        ResponseMode::Passthrough
    );

    // A disabled response rewrite must not disable SSE streaming either.
    let disabled = RewriteManager::new();
    let mut rule = rewrite_rule_for_test("rewrite-disabled", "response", "example.com/events");
    rule.enabled = false;
    disabled.save_rule(rule);
    let snapshot = capture_rule_snapshot(&Some(Arc::new(disabled)), &None);
    assert_eq!(
        response_mode_for_request(&request, "default", &snapshot, &None, &None, &None),
        ResponseMode::Passthrough
    );

    // Request-stage script / breakpoint / throttle do not require the body.
    let script = Some(script_manager_for_test("request", "example.com/events"));
    assert_eq!(
        response_mode_for_request(&request, "default", &plain_snapshot, &script, &None, &None),
        ResponseMode::Passthrough
    );
    let breakpoint = Arc::new(BreakpointManager::new());
    breakpoint.set_rules(vec![BreakpointRule {
        id: "bp-request".to_string(),
        enabled: true,
        url_pattern: "example.com/events".to_string(),
        methods: vec!["GET".to_string()],
        stage: BreakpointStage::Request,
        match_type: None,
    }]);
    assert_eq!(
        response_mode_for_request(
            &request,
            "default",
            &plain_snapshot,
            &None,
            &Some(breakpoint),
            &None
        ),
        ResponseMode::Passthrough
    );
    let throttle = Some(throttle_selection_for_test("request"));
    assert_eq!(
        response_mode_for_request(
            &request,
            "default",
            &plain_snapshot,
            &None,
            &None,
            &throttle
        ),
        ResponseMode::Passthrough
    );

    // HEAD requests have no body to stream; keep them on the buffered path.
    let head = test_request("HEAD", "http://example.com/events");
    assert_eq!(
        response_mode_for_request(&head, "default", &plain_snapshot, &None, &None, &None),
        ResponseMode::BufferForMutation("head_request")
    );
}

fn action_rule_for_test(
    id: &str,
    stage: &str,
    rewrite_type: &str,
    actions: Option<Vec<serde_json::Value>>,
    payload: serde_json::Value,
) -> RewriteRule {
    RewriteRule {
        actions,
        id: id.to_string(),
        enabled: true,
        name: id.to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: stage.to_string(),
            url_pattern: "example.com/events".to_string(),
            match_type: None,
        },
        rewrite_type: rewrite_type.to_string(),
        workspace_id: "default".to_string(),
        payload,
    }
}

#[test]
fn response_and_request_gates_classify_every_rewrite_action_type() {
    let request = test_request("GET", "http://example.com/events");
    let header_payload = json!({
        "headerName": "x-order",
        "operation": "set",
        "target": "response",
        "value": "1"
    });
    let cases: Vec<(&str, RewriteRule, ResponseMode)> = vec![
        (
            "header",
            action_rule_for_test(
                "a-header",
                "response",
                "header",
                None,
                header_payload.clone(),
            ),
            ResponseMode::Passthrough,
        ),
        (
            "query",
            action_rule_for_test(
                "a-query",
                "response",
                "query",
                None,
                json!({"operation": "set", "paramName": "x", "value": "1"}),
            ),
            ResponseMode::Passthrough,
        ),
        (
            "redirect",
            action_rule_for_test(
                "a-redirect",
                "response",
                "redirect",
                None,
                json!({
                    "preservePath": true,
                    "preserveQuery": true,
                    "targetUrl": "https://example.com/next"
                }),
            ),
            ResponseMode::Passthrough,
        ),
        (
            "body fields",
            response_body_rule_for_test("a-fields", "example.com/events", "fields"),
            ResponseMode::StreamingBodyRewrite,
        ),
        (
            "body replace",
            response_body_rule_for_test("a-replace", "example.com/events", "replace"),
            ResponseMode::BufferForMutation("response_rewrite_rule"),
        ),
        (
            "unknown action type",
            action_rule_for_test("a-unknown", "response", "mystery", None, json!({})),
            ResponseMode::BufferForMutation("response_rewrite_rule"),
        ),
        (
            "unknown action in actions array",
            action_rule_for_test(
                "a-unknown-array",
                "response",
                "header",
                Some(vec![json!({"rewriteType": "mystery", "payload": {}})]),
                json!(null),
            ),
            ResponseMode::BufferForMutation("response_rewrite_rule"),
        ),
        (
            "malformed actions array",
            action_rule_for_test(
                "a-malformed",
                "response",
                "header",
                Some(vec![json!({"rewriteType": "header"})]),
                json!(null),
            ),
            ResponseMode::BufferForMutation("response_rewrite_rule"),
        ),
        (
            "malformed header payload",
            action_rule_for_test("a-bad-header", "response", "header", None, json!({})),
            ResponseMode::BufferForMutation("response_rewrite_rule"),
        ),
    ];

    for (label, rule, expected) in cases {
        let manager = Arc::new(RewriteManager::new());
        manager.save_rule(rule.clone());
        let snapshot = capture_rule_snapshot(&Some(manager), &None);
        assert_eq!(
            response_mode_for_request(&request, "default", &snapshot, &None, &None, &None),
            expected,
            "response gate for {label}"
        );

        // Any matching request-stage rewrite still buffers the request body,
        // including unknown and malformed historical actions.
        let mut request_rule = rule;
        request_rule.r#match.stage = "request".to_string();
        request_rule.id = format!("req-{}", request_rule.id);
        let manager = Arc::new(RewriteManager::new());
        manager.save_rule(request_rule);
        let snapshot = capture_rule_snapshot(&Some(manager), &None);
        assert_eq!(
            crate::request_stream::request_body_mode_for_request(
                &request, false, "default", &snapshot, &None, &None, &None
            ),
            crate::request_stream::RequestBodyMode::BufferForFullBody(
                "a matching request rewrite rule"
            ),
            "request gate for {label}"
        );
    }
}

#[test]
fn historical_unknown_rewrite_action_buffers_and_records_error_trace() {
    let request = test_request("GET", "http://example.com/events");
    let manager = Arc::new(RewriteManager::new());
    manager.save_rule(action_rule_for_test(
        "legacy-unknown",
        "response",
        "mystery",
        None,
        json!({}),
    ));
    let snapshot = capture_rule_snapshot(&Some(manager), &None);

    assert_eq!(
        crate::streaming_response_rewrite_kind(&snapshot, "default", &request),
        crate::StreamingRewriteKind::RequiresFullBody
    );
    let mut response = UpstreamResponse {
        body_truncated: false,
        connect_ms: 0,
        dns_ms: 0,
        connection_reused: None,
        connection_wait_ms: None,
        request_send_ms: None,
        response_body: b"original".to_vec(),
        response_body_size_bytes: 8,
        response_headers: HeaderMap::new(),
        response_read_ms: 0,
        spooled_response_path: None,
        trailers: None,
        status_code: http::StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };
    let traces = apply_response_rewrite_rules_with_snapshot(
        &snapshot,
        "default",
        &request,
        &mut response,
        false,
    )
    .unwrap();
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].outcome, "error");
    assert!(traces[0].entries.iter().any(|entry| {
        entry.kind == "error"
            && entry
                .message
                .as_deref()
                .is_some_and(|message| message.contains("unsupported rewrite action type"))
    }));
}

// ---------------------------------------------------------------------------
// SSE passthrough (real proxy listener + raw mock upstream)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sse_events_reach_the_client_incrementally_while_upstream_is_open() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let first_event_seen = Arc::new(tokio::sync::Notify::new());
    let saw_client_early = Arc::new(AtomicBool::new(false));
    let upstream_task = spawn_raw_sse_upstream(
        upstream_listener,
        Some(Arc::clone(&first_event_seen)),
        Some(Arc::clone(&saw_client_early)),
        None,
    )
    .await;

    let mut proxy = start_loopback_proxy_server(proxy_config(0), no_managers())
        .await
        .expect("start loopback proxy");

    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let mut notified = false;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading the streamed SSE response; got {} bytes",
            raw.len()
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => {
                raw.extend_from_slice(&buffer[..read]);
                if !notified && String::from_utf8_lossy(&raw).contains("data: 0") {
                    notified = true;
                    first_event_seen.notify_one();
                }
            }
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for the next SSE chunk"),
        }
    }
    assert!(notified, "client never saw the first SSE event");
    assert!(
        saw_client_early.load(Ordering::SeqCst),
        "the first SSE event did not reach the client while the upstream was still paused: \
         the proxy buffered the response instead of streaming it"
    );

    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        head.contains("transfer-encoding: chunked"),
        "streamed SSE must preserve chunked framing, head: {head}"
    );
    assert!(
        !head.contains("content-length"),
        "streamed SSE must not fabricate a Content-Length, head: {head}"
    );
    assert!(
        head.contains("content-type: text/event-stream"),
        "upstream content type must be forwarded, head: {head}"
    );
    let decoded = dechunk(&raw[header_end..]);
    assert_eq!(
        String::from_utf8(decoded).unwrap(),
        SSE_BODY,
        "every SSE event must be delivered intact and in order"
    );

    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.status_code, 200);
    assert_eq!(session.summary.size_bytes, SSE_BODY.len());
    let captured = session
        .response_body
        .as_ref()
        .expect("streamed SSE body must still be captured");
    assert_eq!(captured.size_bytes, SSE_BODY.len());
    assert!(!captured.truncated);
    assert_eq!(captured.inline_text().as_deref(), Some(SSE_BODY));
    let timing = session.timing.as_ref().expect("timing present");
    let response_read_ms = timing.response_read_ms.unwrap_or(0);
    assert!(
        response_read_ms >= 250,
        "response_read_ms must cover the whole stream duration, got {response_read_ms}ms"
    );
    assert!(session.trailers.is_none());
    assert!(session.rewrite_traces.is_empty());
    assert_eq!(session.timing_source.as_deref(), Some("proxy"));

    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_with_matching_response_header_rewrite_streams_and_applies_header() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_done = Arc::new(AtomicBool::new(false));
    let upstream_task = spawn_raw_sse_upstream(
        upstream_listener,
        None,
        None,
        Some(Arc::clone(&upstream_done)),
    )
    .await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(rewrite_rule_for_test(
        "rewrite-sse-header",
        "response",
        "127.0.0.1",
    ));
    managers.rewrite = Some(rewrite);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let mut done_at_first_event: Option<bool> = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading streamed SSE response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => {
                raw.extend_from_slice(&buffer[..read]);
                if done_at_first_event.is_none()
                    && String::from_utf8_lossy(&raw).contains("data: 0")
                {
                    done_at_first_event = Some(upstream_done.load(Ordering::SeqCst));
                }
            }
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for the streamed SSE response"),
        }
    }
    assert_eq!(
        done_at_first_event,
        Some(false),
        "a response header rewrite must not buffer the SSE body"
    );

    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        head.contains("x-rewritten: 1"),
        "response header rewrite must be applied, head: {head}"
    );
    assert!(
        head.contains("transfer-encoding: chunked"),
        "streamed SSE must preserve chunked framing, head: {head}"
    );
    let body = &raw[header_end..];
    let decoded = dechunk(body);
    assert_eq!(String::from_utf8(decoded).unwrap(), SSE_BODY);

    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.status_code, 200);
    assert!(
        session
            .rewrite_traces
            .iter()
            .any(|trace| trace.rule_id == "rewrite-sse-header" && trace.outcome == "success"),
        "matching rewrite must keep producing its rewrite trace, got {:?}",
        session.rewrite_traces
    );
    assert_eq!(session.summary.size_bytes, SSE_BODY.len());

    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_json_field_rewrite_transforms_events_incrementally_and_records_trace() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let first_event_seen = Arc::new(tokio::sync::Notify::new());
    let saw_client_early = Arc::new(AtomicBool::new(false));
    let upstream_task = tokio::spawn({
        let first_event_seen = Arc::clone(&first_event_seen);
        let saw_client_early = Arc::clone(&saw_client_early);
        async move {
            let (mut stream, _) = upstream_listener.accept().await.unwrap();
            let _ = read_http_request_head(&mut stream).await;
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\n\
                      Content-Type: text/event-stream; charset=utf-8\r\n\
                      Transfer-Encoding: chunked\r\n\
                      Connection: close\r\n\
                      \r\n",
                )
                .await
                .unwrap();
            stream.flush().await.unwrap();
            write_chunked_frame(&mut stream, b"data: {\"token\":\"original\"}\n\n").await;
            if tokio::time::timeout(Duration::from_secs(2), first_event_seen.notified())
                .await
                .is_ok()
            {
                saw_client_early.store(true, Ordering::SeqCst);
            }
            write_chunked_frame(&mut stream, b"data: {\"token\":\"second\"}\n\n").await;
            stream.write_all(b"0\r\n\r\n").await.unwrap();
            stream.flush().await.unwrap();
        }
    });

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-json",
        "127.0.0.1",
        "fields",
        json!([
            { "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json" }
        ]),
    ));
    managers.rewrite = Some(rewrite);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let mut notified = false;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading streamed SSE response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => {
                raw.extend_from_slice(&buffer[..read]);
                if !notified && String::from_utf8_lossy(&raw).contains("\"rewritten\"") {
                    notified = true;
                    first_event_seen.notify_one();
                }
            }
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for the streamed SSE event"),
        }
    }
    assert!(notified, "client never saw the first rewritten event");
    assert!(
        saw_client_early.load(Ordering::SeqCst),
        "the rewritten first SSE event must reach the client while the upstream is still open"
    );
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        head.contains("content-type: text/event-stream"),
        "head: {head}"
    );
    let decoded = dechunk(&raw[header_end..]);
    assert_eq!(
        String::from_utf8(decoded).unwrap(),
        "data: {\"token\":\"rewritten\"}\n\ndata: {\"token\":\"rewritten\"}\n\n"
    );

    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.status_code, 200);
    let expected_body = "data: {\"token\":\"rewritten\"}\n\ndata: {\"token\":\"rewritten\"}\n\n";
    assert_eq!(session.summary.size_bytes, expected_body.len());
    let captured = session
        .response_body
        .as_ref()
        .expect("rewritten SSE body captured");
    assert_eq!(captured.inline_text().as_deref(), Some(expected_body));
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-sse-json")
        .expect("streaming rewrite trace recorded");
    assert_eq!(trace.outcome, "success");
    assert!(trace.entries.iter().any(|entry| entry.kind == "body-field"));
    assert!(!trace.entries.iter().any(|entry| entry.kind == "error"));

    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_with_matching_body_fields_rewrite_does_not_buffer_full_stream() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_done = Arc::new(AtomicBool::new(false));
    let upstream_task = tokio::spawn({
        let upstream_done = Arc::clone(&upstream_done);
        async move {
            let (mut stream, _) = upstream_listener.accept().await.unwrap();
            let _ = read_http_request_head(&mut stream).await;
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\n\
                      Content-Type: text/event-stream; charset=utf-8\r\n\
                      Transfer-Encoding: chunked\r\n\
                      Connection: close\r\n\
                      \r\n",
                )
                .await
                .unwrap();
            stream.flush().await.unwrap();
            write_chunked_frame(&mut stream, b"data: {\"x\":0}\n\n").await;
            tokio::time::sleep(Duration::from_millis(250)).await;
            write_chunked_frame(&mut stream, b"data: {\"x\":1}\n\n").await;
            upstream_done.store(true, Ordering::SeqCst);
            stream.write_all(b"0\r\n\r\n").await.unwrap();
            stream.flush().await.unwrap();
        }
    });

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-fields",
        "127.0.0.1",
        "fields",
        json!([{ "operation": "set", "path": "$.y", "value": "\"two\"", "valueType": "json" }]),
    ));
    managers.rewrite = Some(rewrite);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let mut done_at_first_event: Option<bool> = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading streamed SSE response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => {
                raw.extend_from_slice(&buffer[..read]);
                if done_at_first_event.is_none()
                    && String::from_utf8_lossy(&raw).contains("\"y\":\"two\"")
                {
                    done_at_first_event = Some(upstream_done.load(Ordering::SeqCst));
                }
            }
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for the streamed SSE response"),
        }
    }
    assert_eq!(
        done_at_first_event,
        Some(false),
        "an SSE body fields rule must not buffer the full stream"
    );
    let header_end = find_header_end(&raw).expect("response headers present");
    let decoded = dechunk(&raw[header_end..]);
    assert_eq!(
        String::from_utf8(decoded).unwrap(),
        "data: {\"x\":0,\"y\":\"two\"}\n\ndata: {\"x\":1,\"y\":\"two\"}\n\n"
    );

    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-sse-fields")
        .expect("rewrite trace present");
    assert_eq!(trace.outcome, "success");
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn gzip_sse_with_body_fields_rule_falls_back_to_buffered_rewrite() {
    use std::io::Write as _;
    let plain = "data: {\"token\":\"original\"}\n\n";
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(plain.as_bytes()).unwrap();
    let compressed = encoder.finish().unwrap();

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        compressed.len()
    )
    .into_bytes();
    response.extend_from_slice(&compressed);
    let upstream_task = spawn_static_raw_upstream(upstream_listener, response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-gzip-sse",
        "127.0.0.1",
        "existingFields",
        json!([
            { "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json", "existingType": "scalar" }
        ]),
    ));
    managers.rewrite = Some(rewrite);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading buffered gzip SSE");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for buffered gzip SSE response"),
        }
    }
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        !head.contains("content-encoding"),
        "gzip header must be stripped: {head}; traces={:?}",
        session.rewrite_traces
    );
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    assert_eq!(
        String::from_utf8(decoded).unwrap(),
        "data: {\"token\":\"rewritten\"}\n\n",
        "gzip SSE body must be decoded, rewritten and returned as plain SSE"
    );
    assert!(
        session
            .rewrite_traces
            .iter()
            .any(|trace| trace.rule_id == "rewrite-gzip-sse" && trace.outcome == "success"),
        "traces: {:?}",
        session.rewrite_traces
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_body_rewrite_strips_stale_metadata_and_applies_explicit_header_rule() {
    use std::io::Write as _;
    let plain_body = "data: {\"token\":\"original\"}\n\n";
    for compressed in [false, true] {
        let wire_body = if compressed {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(plain_body.as_bytes()).unwrap();
            encoder.finish().unwrap()
        } else {
            plain_body.as_bytes().to_vec()
        };
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let encoding_header = if compressed {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        };
        let mut raw_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{encoding_header}Content-Length: {}\r\nETag: \"upstream-etag\"\r\nDigest: sha-256=stale\r\nConnection: close\r\n\r\n",
            wire_body.len()
        )
        .into_bytes();
        raw_response.extend_from_slice(&wire_body);
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut managers = no_managers();
        let rewrite = Arc::new(RewriteManager::new());
        rewrite.save_rule(response_fields_rule(
            "rewrite-sse-headers",
            "127.0.0.1",
            "fields",
            json!([
                { "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json" }
            ]),
        ));
        rewrite.save_rule(response_header_rule_for_test(
            "rewrite-sse-explicit-etag",
            "127.0.0.1",
            "etag",
            "\"rule-etag\"",
        ));
        managers.rewrite = Some(rewrite);

        let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out reading SSE response");
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for SSE response"),
            }
        }
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        let body = &raw[header_end..];
        let decoded = if head.contains("transfer-encoding: chunked") {
            dechunk(body)
        } else {
            body.to_vec()
        };
        let expected_body = "data: {\"token\":\"rewritten\"}\n\n";
        assert_eq!(
            String::from_utf8(decoded.clone()).unwrap(),
            expected_body,
            "compressed={compressed}: rewritten SSE body differs"
        );
        if let Some(length) = head.lines().find_map(|line| {
            line.strip_prefix("content-length:")
                .and_then(|value| value.trim().parse::<usize>().ok())
        }) {
            assert_eq!(
                length,
                decoded.len(),
                "compressed={compressed}: Content-Length must match rewritten body, head: {head}"
            );
        } else if !compressed {
            assert!(
                !head.contains("content-length"),
                "plain streamed SSE must not have a stale Content-Length: {head}"
            );
        }
        assert!(
            head.contains("etag: \"rule-etag\""),
            "compressed={compressed}: explicit header rule must apply: {head}"
        );
        assert!(
            !head.contains("digest:"),
            "compressed={compressed}: stale digest must be stripped: {head}"
        );
        assert!(
            !head.contains("content-encoding:"),
            "compressed={compressed}: stale encoding must be stripped: {head}"
        );
        let session = next_completed_session(&mut proxy.session_receiver).await;
        let header_trace = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "rewrite-sse-explicit-etag")
            .expect("explicit header trace present");
        assert_eq!(
            header_trace.outcome, "success",
            "compressed={compressed}: {:?}",
            header_trace.entries
        );
        let header_entries: Vec<_> = header_trace
            .entries
            .iter()
            .filter(|entry| entry.kind == "header")
            .collect();
        assert_eq!(
            header_entries.len(),
            1,
            "compressed={compressed}: header action must execute exactly once"
        );
        assert_eq!(
            header_entries[0].before, None,
            "compressed={compressed}: trace before must reflect the cleaned header set"
        );
        assert_eq!(
            header_entries[0].after.as_deref(),
            Some("\"rule-etag\""),
            "compressed={compressed}: trace after must reflect the sent value"
        );
        assert!(session
            .rewrite_traces
            .iter()
            .any(|trace| trace.rule_id == "rewrite-sse-headers" && trace.outcome == "success"));
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
}

#[tokio::test]
async fn sse_trailers_are_forwarded_only_when_client_negotiates_te_trailers() {
    for accept_te in [true, false] {
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let raw_response = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTrailer: grpc-status, content-type\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nd\r\ndata: hello\n\n\r\n0\r\ngrpc-status: 0\r\ncontent-type: text/plain\r\n\r\n".to_vec();
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut proxy = start_loopback_proxy_server(proxy_config(0), no_managers())
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let extra = if accept_te { "TE: trailers\r\n" } else { "" };
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, extra).await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out reading SSE response");
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for SSE response"),
            }
        }
        let text = String::from_utf8_lossy(&raw);
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        let session = next_completed_session(&mut proxy.session_receiver).await;
        assert!(
            text.contains("data: hello"),
            "body missing: {text}; session trailers={:?}",
            session.trailers
        );
        if accept_te {
            assert!(
                text.contains("grpc-status: 0"),
                "trailer missing: {text}; session trailers={:?}",
                session.trailers
            );
            assert!(
                head.contains("trailer: grpc-status"),
                "Trailer declaration missing: {head}"
            );
        } else {
            assert!(
                !text.contains("grpc-status: 0"),
                "trailer must not be sent without TE: {text}"
            );
            assert!(
                !head.contains("trailer:"),
                "no Trailer declaration without TE: {head}"
            );
        }
        let trailers = session.trailers.clone().expect("session captures trailers");
        assert!(trailers
            .iter()
            .any(|entry| entry.name.eq_ignore_ascii_case("grpc-status") && entry.value == "0"));
        assert!(!trailers
            .iter()
            .any(|entry| entry.name.eq_ignore_ascii_case("content-type")));
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
}

#[tokio::test]
async fn buffered_response_trailers_are_forwarded_and_integrity_fields_removed_after_rewrite() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let body = "{\"token\":\"original\"}";
    let chunk = format!(
        "{:x}\r\n{}\r\n0\r\ngrpc-status: 0\r\ndigest: sha-256=stale\r\n\r\n",
        body.len(),
        body
    );
    let raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{}",
        chunk
    )
    .into_bytes();
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-json-trailer",
        "127.0.0.1",
        "fields",
        json!([{ "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json" }]),
    ));
    managers.rewrite = Some(rewrite);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/api");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "TE: trailers\r\n").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading buffered response");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for buffered response"),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(head.contains("transfer-encoding: chunked"), "head: {head}");
    assert!(
        head.contains("trailer: grpc-status"),
        "Trailer declaration must list forwarded trailer: {head}"
    );
    assert!(
        text.contains("{\"token\":\"rewritten\"}"),
        "body rewritten: {text}"
    );
    assert!(
        text.contains("grpc-status: 0"),
        "grpc-status trailer forwarded: {text}"
    );
    assert!(
        !text.contains("digest: sha-256=stale"),
        "stale integrity trailer must be removed: {text}"
    );

    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trailers = session.trailers.expect("session trailers captured");
    assert!(trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("grpc-status")));
    assert!(!trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("digest")));
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn buffered_response_trailers_without_te_are_captured_but_not_forwarded() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let body = "{\"ok\":true}";
    let chunk = format!(
        "{:x}\r\n{}\r\n0\r\ngrpc-status: 0\r\n\r\n",
        body.len(),
        body
    );
    let raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{}",
        chunk
    )
    .into_bytes();
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut proxy = start_loopback_proxy_server(proxy_config(0), no_managers())
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/api");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading buffered response");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for buffered response"),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    assert!(
        !text.contains("grpc-status"),
        "unnegotiated trailer must not be forwarded: {text}"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert!(session.trailers.as_deref().is_some_and(|trailers| trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("grpc-status"))));
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_response_throttle_applies_latency_and_bandwidth_trace_while_streaming() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = spawn_raw_sse_upstream(upstream_listener, None, None, None).await;

    let mut managers = no_managers();
    let throttle = Arc::new(ThrottleManager::new());
    let profile = ThrottleProfileData {
        id: "profile-sse".to_string(),
        download_kbps: 8,
        enabled: true,
        latency_ms: 120,
        name: "SSE profile".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 0,
        workspace_id: "default".to_string(),
    };
    throttle.save_profile(profile);
    throttle.save_rule(ThrottleRuleData {
        id: "throttle-sse".to_string(),
        enabled: true,
        methods: Vec::new(),
        name: "Throttle SSE".to_string(),
        note: None,
        priority: 10,
        profile_id: "profile-sse".to_string(),
        stage: "response".to_string(),
        url_pattern: "127.0.0.1".to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });
    managers.throttle = Some(throttle);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let started = tokio::time::Instant::now();
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading throttled SSE");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for throttled SSE response"),
        }
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(120),
        "response latency must delay the streamed response, elapsed: {elapsed:?}"
    );
    let header_end = find_header_end(&raw).expect("response headers present");
    let decoded = dechunk(&raw[header_end..]);
    assert_eq!(String::from_utf8(decoded).unwrap(), SSE_BODY);

    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trace = session
        .throttle_traces
        .iter()
        .find(|trace| trace.stage == "response" && trace.outcome == "applied")
        .expect("response throttle trace present");
    assert_eq!(trace.body_bytes, SSE_BODY.len());
    assert_eq!(trace.latency_ms, 120);
    assert!(
        trace.transfer_delay_ms > 0,
        "bandwidth shaping must be reflected in the final trace: {trace:?}"
    );
    assert_eq!(
        trace.delay_ms,
        trace.latency_ms.saturating_add(trace.transfer_delay_ms)
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_response_throttle_packet_loss_returns_504_session() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = spawn_raw_sse_upstream(upstream_listener, None, None, None).await;

    let mut managers = no_managers();
    let throttle = Arc::new(ThrottleManager::new());
    throttle.save_profile(ThrottleProfileData {
        id: "profile-drop".to_string(),
        download_kbps: 0,
        enabled: true,
        latency_ms: 0,
        name: "Drop SSE".to_string(),
        note: None,
        packet_loss_ratio: 100.0,
        preset: false,
        upload_kbps: 0,
        workspace_id: "default".to_string(),
    });
    throttle.save_rule(ThrottleRuleData {
        id: "throttle-drop".to_string(),
        enabled: true,
        methods: Vec::new(),
        name: "Drop SSE".to_string(),
        note: None,
        priority: 10,
        profile_id: "profile-drop".to_string(),
        stage: "response".to_string(),
        url_pattern: "127.0.0.1".to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });
    managers.throttle = Some(throttle);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading dropped response");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for dropped response"),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.starts_with("HTTP/1.1 504"),
        "expected 504, got: {text}"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.status_code, 504);
    assert!(session
        .throttle_traces
        .iter()
        .any(|trace| trace.stage == "response" && trace.outcome == "dropped"));
    proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

#[tokio::test]
async fn sse_fields_rewrite_flushes_parser_tail_before_trailers() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let complete_event = b"data: {\"token\":\"a\"}\r\r";
    let partial_tail = b"data: {\"token\":\"b\"}";
    let mut raw_response = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTrailer: grpc-status\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    raw_response.extend_from_slice(format!("{:x}\r\n", complete_event.len()).as_bytes());
    raw_response.extend_from_slice(complete_event);
    raw_response.extend_from_slice(b"\r\n");
    raw_response.extend_from_slice(format!("{:x}\r\n", partial_tail.len()).as_bytes());
    raw_response.extend_from_slice(partial_tail);
    raw_response.extend_from_slice(b"\r\n0\r\ngrpc-status: 0\r\n\r\n");
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-tail",
        "127.0.0.1",
        "fields",
        json!([{ "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json" }]),
    ));
    managers.rewrite = Some(rewrite);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "TE: trailers\r\n").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading streamed SSE response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for streamed SSE response"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let decoded = dechunk(&raw[header_end..]);
    let expected = b"data: {\"token\":\"rewritten\"}\r\rdata: {\"token\":\"b\"}";
    assert_eq!(
        decoded, expected,
        "parser tail must be delivered as DATA without corruption"
    );
    let raw_body_and_trailers = &raw[header_end..];
    let tail_pos = raw_body_and_trailers
        .windows(b"data: {\"token\":\"b\"}".len())
        .position(|window| window == b"data: {\"token\":\"b\"}")
        .expect("tail data present");
    let trailer_pos = raw_body_and_trailers
        .windows(b"grpc-status".len())
        .position(|window| window == b"grpc-status")
        .expect("trailer present");
    assert!(
        tail_pos < trailer_pos,
        "DATA tail must precede trailers; raw response: {}",
        String::from_utf8_lossy(raw_body_and_trailers)
    );

    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.size_bytes, expected.len());
    assert!(session
        .trailers
        .as_deref()
        .is_some_and(|trailers| trailers.iter().any(|entry| entry.name == "grpc-status")));
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_event_ending_with_standalone_cr_reaches_client_while_upstream_stays_open() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let first_event_seen = Arc::new(tokio::sync::Notify::new());
    let saw_client_early = Arc::new(AtomicBool::new(false));
    let upstream_task = tokio::spawn({
        let first_event_seen = Arc::clone(&first_event_seen);
        let saw_client_early = Arc::clone(&saw_client_early);
        async move {
            let (mut stream, _) = upstream_listener.accept().await.unwrap();
            let _ = read_http_request_head(&mut stream).await;
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\n\
                      Content-Type: text/event-stream\r\n\
                      Transfer-Encoding: chunked\r\n\
                      Connection: close\r\n\
                      \r\n",
                )
                .await
                .unwrap();
            stream.flush().await.unwrap();
            write_chunked_frame(&mut stream, b"data: {\"token\":\"original\"}\r\r").await;
            if tokio::time::timeout(Duration::from_secs(2), first_event_seen.notified())
                .await
                .is_ok()
            {
                saw_client_early.store(true, Ordering::SeqCst);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            stream.write_all(b"0\r\n\r\n").await.unwrap();
            stream.flush().await.unwrap();
        }
    });

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-cr",
        "127.0.0.1",
        "fields",
        json!([{ "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json" }]),
    ));
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let mut notified = false;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading CR-terminated SSE");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => {
                raw.extend_from_slice(&buffer[..read]);
                if !notified && String::from_utf8_lossy(&raw).contains("\"rewritten\"") {
                    notified = true;
                    first_event_seen.notify_one();
                }
            }
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for CR-terminated SSE event"),
        }
    }
    assert!(notified, "client never received the rewritten event");
    assert!(
        saw_client_early.load(Ordering::SeqCst),
        "a complete event terminated by standalone CR must be forwarded before the next upstream write"
    );
    let _ = next_completed_session(&mut proxy.session_receiver).await;
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn low_bandwidth_stream_pacing_does_not_trigger_client_write_stalled() {
    use http_body_util::BodyExt as _;
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let frame_size = 10 * 1024usize;
    let frame_count = 18usize;
    let server = tokio::spawn(async move {
        let Ok((stream, _)) = upstream_listener.accept().await else {
            return;
        };
        let io = hyper_util::rt::TokioIo::new(stream);
        let service = hyper::service::service_fn(
            move |_req: hyper::Request<hyper::body::Incoming>| async move {
                let frames: Vec<Result<http_body::Frame<bytes::Bytes>, std::convert::Infallible>> =
                    (0..frame_count)
                        .map(|_| {
                            Ok(http_body::Frame::data(bytes::Bytes::from(vec![
                                b'x';
                                frame_size
                            ])))
                        })
                        .collect();
                let body = http_body_util::StreamBody::new(futures_util::stream::iter(frames));
                Ok::<_, std::convert::Infallible>(
                    hyper::Response::builder()
                        .status(200)
                        .header("content-type", "text/event-stream")
                        .body(body)
                        .unwrap(),
                )
            },
        );
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(io, service)
            .await;
    });
    let stream = TcpStream::connect(("127.0.0.1", upstream_port))
        .await
        .unwrap();
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let request = hyper::Request::builder()
        .uri("/stream")
        .header("host", format!("127.0.0.1:{upstream_port}"))
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
    let idle = Duration::from_millis(30);
    let mut body = crate::streaming::StreamingBody::new_with_options_and_idle_ceiling(
        response.into_body(),
        None,
        completion_tx,
        crate::streaming::StreamingBodyOptions {
            download_kbps: 1500,
            forward_trailers: false,
            request_id: "low-bandwidth-pacing-test".to_string(),
            ..Default::default()
        },
        idle,
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut received = 0usize;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out polling throttled stream body"
        );
        match tokio::time::timeout(remaining, body.frame()).await {
            Ok(Some(Ok(frame))) => {
                if let Ok(data) = frame.into_data() {
                    received += data.len();
                }
            }
            Ok(Some(Err(error))) => panic!("throttled stream body errored: {error}"),
            Ok(None) => break,
            Err(_) => panic!("timed out waiting for throttled stream body frame"),
        }
    }
    assert_eq!(received, frame_size * frame_count);
    let outcome = tokio::time::timeout(Duration::from_secs(2), completion_rx)
        .await
        .expect("completion signal")
        .expect("completion channel");
    assert!(
        outcome.completed,
        "slow-but-reading client must finish the stream, error={:?}",
        outcome.error
    );
    assert_eq!(outcome.body_size_bytes, frame_size * frame_count);
    server.abort();
}

#[tokio::test]
async fn sse_content_encoding_chain_single_and_multi_header_lines_decode_identically() {
    use std::io::Write as _;
    let plain = "data: {\"token\":\"original\"}\n\n";
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(plain.as_bytes()).unwrap();
    let compressed = encoder.finish().unwrap();

    for encoding_headers in [
        "Content-Encoding: identity, gzip\r\n",
        "Content-Encoding: identity\r\nContent-Encoding: gzip\r\n",
    ] {
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let mut raw_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{encoding_headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            compressed.len()
        )
        .into_bytes();
        raw_response.extend_from_slice(&compressed);
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut managers = no_managers();
        let rewrite = Arc::new(RewriteManager::new());
        rewrite.save_rule(response_fields_rule(
            "rewrite-multiline-encoding",
            "127.0.0.1",
            "existingFields",
            json!([{
                "operation": "set",
                "path": "$.token",
                "value": "\"rewritten\"",
                "valueType": "json",
                "existingType": "scalar"
            }]),
        ));
        managers.rewrite = Some(rewrite);
        let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out reading encoded SSE response"
            );
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for encoded SSE response"),
            }
        }
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        assert!(
            !head.contains("content-encoding"),
            "encoding header stripped: {head}"
        );
        let body = &raw[header_end..];
        let decoded = if head.contains("transfer-encoding: chunked") {
            dechunk(body)
        } else {
            body.to_vec()
        };
        assert_eq!(
            String::from_utf8(decoded).unwrap(),
            "data: {\"token\":\"rewritten\"}\n\n",
            "encoding headers: {encoding_headers:?}"
        );
        let session = next_completed_session(&mut proxy.session_receiver).await;
        assert!(session.rewrite_traces.iter().any(|trace| trace.rule_id
            == "rewrite-multiline-encoding"
            && trace.outcome == "success"));
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
}

#[tokio::test]
async fn sse_decode_failure_leaves_response_unchanged_and_records_skip() {
    let plain = "data: {\"token\":\"original\"}\n\n";
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Encoding: x-unknown\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        plain.len(),
        plain
    )
    .into_bytes();
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-unknown-encoding",
        "127.0.0.1",
        "existingFields",
        json!([{
            "operation": "set",
            "path": "$.token",
            "value": "\"rewritten\"",
            "valueType": "json",
            "existingType": "scalar"
        }]),
    ));
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading SSE response");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for SSE response"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        head.contains("content-encoding: x-unknown"),
        "headers must stay unchanged: {head}"
    );
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    assert_eq!(String::from_utf8(decoded).unwrap(), plain);
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-unknown-encoding")
        .expect("trace present");
    assert_eq!(trace.outcome, "skipped");
    assert!(
        trace.entries.iter().any(|entry| entry
            .message
            .as_deref()
            .is_some_and(|message| message.contains("could not decode Content-Encoding"))),
        "entries: {:?}",
        trace.entries
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn buffered_non_utf8_trailer_bytes_are_forwarded_unchanged() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let body = b"{\"ok\":true}";
    let mut raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n",
        body.len()
    )
    .into_bytes();
    raw_response.extend_from_slice(body);
    raw_response.extend_from_slice(b"\r\n0\r\nx-binary: \xff\xfe\r\ngrpc-status: 0\r\n\r\n");
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut proxy = start_loopback_proxy_server(proxy_config(0), no_managers())
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/api");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "TE: trailers\r\n").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading buffered response");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for buffered response"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let trailer_area = &raw[header_end..];
    let binary_pos = trailer_area
        .windows(b"x-binary".len())
        .rposition(|window| window == b"x-binary")
        .expect("x-binary trailer present");
    let trailer_line = &trailer_area[binary_pos..];
    assert!(
        trailer_line.starts_with(b"x-binary: \xff\xfe"),
        "non-UTF-8 trailer bytes must be forwarded unchanged, got: {:?}",
        &trailer_line[..trailer_line.len().min(32)]
    );
    assert!(!raw.windows(3).any(|window| window == [0xEF, 0xBF, 0xBD]));

    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trailers = session.trailers.expect("session trailers captured");
    assert!(trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("x-binary")));
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn http2_upstream_rewrites_request_and_response_bodies_end_to_end() {
    let root_ca = aiproxy_tls_manager::RootCaPair::generate().unwrap();
    let storage = Arc::new(aiproxy_tls_manager::CertStorage::new_in_temp_dir());
    let _warm_cert = storage
        .get_or_create_host_certified_key(&root_ca, "127.0.0.1")
        .expect("warm loopback leaf certificate");
    let server_config = root_ca
        .create_server_config_for_host(&storage, Some(vec![b"h2".to_vec()]), Some("127.0.0.1"))
        .expect("h2 test server config");
    let acceptor = tokio_rustls::TlsAcceptor::from(server_config);
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let tls_port = upstream_listener.local_addr().unwrap().port();
    let observed_request_body = Arc::new(std::sync::Mutex::new(Vec::new()));
    let upstream_task = tokio::spawn({
        let observed_request_body = Arc::clone(&observed_request_body);
        async move {
            let Ok((tcp, _peer)) = upstream_listener.accept().await else {
                return;
            };
            let Ok(tls) = acceptor.accept(tcp).await else {
                return;
            };
            let io = hyper_util::rt::TokioIo::new(tls);
            let service =
                hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    let observed_request_body = Arc::clone(&observed_request_body);
                    async move {
                        use http_body_util::BodyExt;
                        let body = req
                            .into_body()
                            .collect()
                            .await
                            .map(|collected| collected.to_bytes())
                            .unwrap_or_default();
                        *observed_request_body.lock().unwrap() = body.to_vec();
                        Ok::<_, std::convert::Infallible>(
                            hyper::Response::builder()
                                .status(200)
                                .header("content-type", "application/json")
                                .body(http_body_util::Full::new(bytes::Bytes::from_static(
                                    b"{\"showOffer\":false}",
                                )))
                                .unwrap(),
                        )
                    }
                });
            let _ = hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new())
                .serve_connection(io, service)
                .await;
        }
    });

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(RewriteRule {
        actions: None,
        enabled: true,
        id: "h2-request-body".to_string(),
        name: "h2 request body".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "127.0.0.1".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "target": "request",
            "text": "{\"edited\":true}"
        }),
    });
    let mut response_rule = response_fields_rule(
        "h2-response-body",
        "127.0.0.1",
        "fields",
        json!([
            { "operation": "set", "path": "$.showOffer", "value": "true", "valueType": "json" }
        ]),
    );
    response_rule.r#match.methods = vec!["POST".to_string()];
    rewrite.save_rule(response_rule);
    managers.rewrite = Some(rewrite);

    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("https://127.0.0.1:{tls_port}/api");
    let body = "{\"original\":true}";
    let mut client = TcpStream::connect(("127.0.0.1", proxy.bound_port))
        .await
        .unwrap();
    let request = format!(
        "POST {target} HTTP/1.1\r\nHost: 127.0.0.1:{tls_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    client.write_all(request.as_bytes()).await.unwrap();
    client.flush().await.unwrap();
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading h2-upstream response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for h2-upstream response"),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    assert!(text.starts_with("HTTP/1.1 200"), "response: {text}");
    assert!(
        text.contains("{\"showOffer\":true}"),
        "h2 response body rewrite must reach the client: {text}"
    );
    assert_eq!(
        observed_request_body.lock().unwrap().as_slice(),
        br#"{"edited":true}"#,
        "h2 request body rewrite must reach upstream"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert!(
        session
            .rewrite_traces
            .iter()
            .any(|trace| trace.rule_id == "h2-request-body" && trace.outcome == "success"),
        "request trace: {:?}",
        session.rewrite_traces
    );
    assert!(
        session
            .rewrite_traces
            .iter()
            .any(|trace| trace.rule_id == "h2-response-body" && trace.outcome == "success"),
        "response trace: {:?}",
        session.rewrite_traces
    );
    proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

#[tokio::test]
async fn streamed_trailer_session_capture_is_independent_of_te_negotiation() {
    let mut seen_sessions: Vec<Vec<(String, String)>> = Vec::new();
    for accept_te in [true, false] {
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        // Upstream declares only grpc-status but sends two legal trailers.
        let raw_response = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTrailer: grpc-status\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nd\r\ndata: hello\n\n\r\n0\r\ngrpc-status: 0\r\nx-extra: 1\r\n\r\n".to_vec();
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;
        let mut proxy = start_loopback_proxy_server(proxy_config(0), no_managers())
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let extra = if accept_te { "TE: trailers\r\n" } else { "" };
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, extra).await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out reading SSE response");
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for SSE response"),
            }
        }
        let text = String::from_utf8_lossy(&raw);
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        assert!(text.contains("data: hello"), "body missing: {text}");
        if accept_te {
            assert!(
                text.contains("grpc-status: 0"),
                "declared trailer missing: {text}"
            );
            assert!(
                head.contains("trailer: grpc-status"),
                "declaration missing: {head}"
            );
            assert!(
                !text.contains("x-extra"),
                "undeclared trailer must not be forwarded: {text}"
            );
        } else {
            assert!(
                !text.contains("grpc-status"),
                "trailer must not be sent without TE: {text}"
            );
            assert!(
                !text.contains("x-extra"),
                "trailer must not be sent without TE: {text}"
            );
            assert!(
                !head.contains("trailer:"),
                "no Trailer declaration without TE: {head}"
            );
        }
        let session = next_completed_session(&mut proxy.session_receiver).await;
        let mut entries: Vec<(String, String)> = session
            .trailers
            .expect("session captures trailers")
            .into_iter()
            .map(|entry| (entry.name.to_ascii_lowercase(), entry.value))
            .collect();
        entries.sort();
        seen_sessions.push(entries);
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
    assert_eq!(
        seen_sessions[0], seen_sessions[1],
        "session trailer capture must not depend on client TE negotiation"
    );
    assert_eq!(
        seen_sessions[0],
        vec![
            ("grpc-status".to_string(), "0".to_string()),
            ("x-extra".to_string(), "1".to_string()),
        ]
    );
}

#[tokio::test]
async fn sse_comment_heartbeat_reaches_client_while_upstream_stays_open() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let heartbeat_seen = Arc::new(tokio::sync::Notify::new());
    let saw_client_early = Arc::new(AtomicBool::new(false));
    let upstream_task = tokio::spawn({
        let heartbeat_seen = Arc::clone(&heartbeat_seen);
        let saw_client_early = Arc::clone(&saw_client_early);
        async move {
            let (mut stream, _) = upstream_listener.accept().await.unwrap();
            let _ = read_http_request_head(&mut stream).await;
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\n\
                      Content-Type: text/event-stream\r\n\
                      Transfer-Encoding: chunked\r\n\
                      Connection: close\r\n\
                      \r\n",
                )
                .await
                .unwrap();
            stream.flush().await.unwrap();
            write_chunked_frame(&mut stream, b": keepalive\n").await;
            if tokio::time::timeout(Duration::from_secs(2), heartbeat_seen.notified())
                .await
                .is_ok()
            {
                saw_client_early.store(true, Ordering::SeqCst);
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            write_chunked_frame(&mut stream, b"data: {\"token\":\"a\"}\n\n").await;
            stream.write_all(b"0\r\n\r\n").await.unwrap();
            stream.flush().await.unwrap();
        }
    });

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-heartbeat",
        "127.0.0.1",
        "fields",
        json!([{ "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json" }]),
    ));
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let mut notified = false;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading SSE heartbeat");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => {
                raw.extend_from_slice(&buffer[..read]);
                if !notified && String::from_utf8_lossy(&raw).contains(": keepalive") {
                    notified = true;
                    heartbeat_seen.notify_one();
                }
            }
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for SSE heartbeat"),
        }
    }
    assert!(notified, "client never received the heartbeat comment");
    assert!(
        saw_client_early.load(Ordering::SeqCst),
        "heartbeat must reach the client before the next upstream write"
    );
    let _ = next_completed_session(&mut proxy.session_receiver).await;
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_oversized_rewritten_event_falls_back_to_original_and_keeps_event_order() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let original = "data: {\"token\":\"a\"}\n\ndata: {\"other\":1}\n\n";
    let raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTrailer: digest, grpc-status\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\ndigest: sha-256=keep\r\ngrpc-status: 0\r\n\r\n",
        original.len(),
        original
    )
    .into_bytes();
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let huge_value = format!("\"{}\"", "Z".repeat(1_100_000));
    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-oversized",
        "127.0.0.1",
        "existingFields",
        json!([{
            "operation": "set",
            "path": "$.token",
            "value": huge_value,
            "valueType": "json",
            "existingType": "scalar"
        }]),
    ));
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "TE: trailers\r\n").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading oversized SSE response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for oversized SSE response"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    assert_eq!(
        String::from_utf8(decoded).unwrap(),
        original,
        "oversized rewrite must fall back to the original event bytes and preserve order"
    );
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.contains("digest: sha-256=keep"),
        "unchanged body must keep its integrity trailer: {text}"
    );
    assert!(
        text.contains("grpc-status: 0"),
        "status trailer missing: {text}"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.size_bytes, original.len());
    let trailers = session.trailers.expect("session captures trailers");
    assert!(trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("digest")));
    assert!(trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("grpc-status")));
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-sse-oversized")
        .expect("trace present");
    assert_eq!(trace.outcome, "error");
    assert!(
        trace.entries.iter().any(|entry| entry
            .message
            .as_deref()
            .is_some_and(|message| message.contains("exceeded")
                && message.contains("passed through unchanged"))),
        "entries: {:?}",
        trace.entries
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_amplified_events_respect_downstream_backpressure_and_preserve_order() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let event_count = 20usize;
    let mut original = String::new();
    for index in 0..event_count {
        original.push_str(&format!("data: {{\"n\":{index}}}\n\n"));
    }
    let raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        original.len(),
        original
    )
    .into_bytes();
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let filler = "X".repeat(50_000);
    let huge_value = format!("\"{filler}\"");
    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-amplified",
        "127.0.0.1",
        "fields",
        json!([{
            "operation": "set",
            "path": "$.token",
            "value": huge_value,
            "valueType": "json"
        }]),
    ));
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;

    // Read slowly with small reads so the 16-frame downstream channel is
    // exercised while the pump produces amplified events one at a time.
    let mut raw = Vec::new();
    let mut buffer = [0u8; 8192];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading amplified SSE response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => {
                raw.extend_from_slice(&buffer[..read]);
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for amplified SSE response"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    let expected = format!("data: {{\"n\":0,\"token\":\"{filler}\"}}\n\n");
    let decoded = String::from_utf8(decoded).unwrap();
    let events = parse_sse_data_events_test(decoded.as_bytes());
    assert_eq!(
        events.len(),
        event_count,
        "all events must be delivered in order"
    );
    for (index, event) in events.iter().enumerate() {
        let value: serde_json::Value = serde_json::from_str(event).unwrap();
        assert_eq!(value["n"], index);
        assert_eq!(value["token"].as_str().unwrap().len(), 50_000);
    }
    assert!(
        decoded.len() > 16 * 50_000,
        "amplified total should exceed channel frame count"
    );
    assert!(!expected.is_empty());
    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.size_bytes, decoded.len());
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

fn parse_sse_data_events_test(bytes: &[u8]) -> Vec<String> {
    let mut events = Vec::new();
    let mut data_lines: Vec<Vec<u8>> = Vec::new();
    let mut content = Vec::new();
    let mut index = 0usize;
    let push_line =
        |content: &mut Vec<u8>, events: &mut Vec<String>, data_lines: &mut Vec<Vec<u8>>| {
            if content.is_empty() {
                if !data_lines.is_empty() {
                    let mut joined = Vec::new();
                    for (line_index, line) in data_lines.iter().enumerate() {
                        if line_index > 0 {
                            joined.push(b'\n');
                        }
                        joined.extend_from_slice(line);
                    }
                    events.push(String::from_utf8_lossy(&joined).into_owned());
                    data_lines.clear();
                }
                return;
            }
            if let Some(rest) = content.strip_prefix(b"data:") {
                let rest = if rest.first() == Some(&b' ') {
                    &rest[1..]
                } else {
                    rest
                };
                data_lines.push(rest.to_vec());
            }
            content.clear();
        };
    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                if index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                    index += 2;
                } else {
                    index += 1;
                }
                push_line(&mut content, &mut events, &mut data_lines);
            }
            b'\n' => {
                index += 1;
                push_line(&mut content, &mut events, &mut data_lines);
            }
            byte => {
                content.push(byte);
                index += 1;
            }
        }
    }
    events
}

#[tokio::test]
async fn sse_oversized_event_rewrite_keeps_other_events_for_plain_and_gzip_responses() {
    use std::io::Write as _;
    let plain = "data: {\"big\":\"orig\"}\n\ndata: {\"tag\":\"orig\"}\n\n";
    let expected = "data: {\"big\":\"orig\"}\n\ndata: {\"tag\":\"rewritten\"}\n\n";
    let huge_value = format!("\"{}\"", "Z".repeat(1_100_000));
    let mut delivered_bodies = Vec::new();
    let mut trace_outcomes = Vec::new();
    for compressed in [false, true] {
        let wire_body = if compressed {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(plain.as_bytes()).unwrap();
            encoder.finish().unwrap()
        } else {
            plain.as_bytes().to_vec()
        };
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let encoding_header = if compressed {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        };
        let mut raw_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{encoding_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
            wire_body.len()
        )
        .into_bytes();
        raw_response.extend_from_slice(&wire_body);
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut managers = no_managers();
        let rewrite = Arc::new(RewriteManager::new());
        rewrite.save_rule(response_fields_rule(
            "rewrite-sse-mixed-result",
            "127.0.0.1",
            "existingFields",
            json!([
                {
                    "operation": "set",
                    "path": "$.big",
                    "value": huge_value,
                    "valueType": "json",
                    "existingType": "scalar"
                },
                {
                    "operation": "set",
                    "path": "$.tag",
                    "value": "\"rewritten\"",
                    "valueType": "json",
                    "existingType": "scalar"
                }
            ]),
        ));
        managers.rewrite = Some(rewrite);
        let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out reading mixed-result SSE");
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for mixed-result SSE"),
            }
        }
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        if compressed {
            assert!(
                !head.contains("content-encoding"),
                "gzip header must be stripped: {head}"
            );
        }
        let body = &raw[header_end..];
        let decoded = if head.contains("transfer-encoding: chunked") {
            dechunk(body)
        } else {
            body.to_vec()
        };
        let decoded = String::from_utf8(decoded).unwrap();
        assert_eq!(
            decoded, expected,
            "compressed={compressed} must keep the successful rewrite while falling back only the oversized event"
        );
        let session = next_completed_session(&mut proxy.session_receiver).await;
        let trace = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "rewrite-sse-mixed-result")
            .expect("trace present");
        assert!(trace.entries.iter().any(|entry| entry
            .message
            .as_deref()
            .is_some_and(|message| message.contains("exceeded"))));
        assert_eq!(
            trace.outcome, "success",
            "one adopted rewrite plus one fallback must still be a success summary"
        );
        trace_outcomes.push(trace.outcome.clone());
        delivered_bodies.push(decoded);
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
    assert_eq!(delivered_bodies[0], delivered_bodies[1]);
    assert_eq!(
        trace_outcomes[0], trace_outcomes[1],
        "plain streaming and gzip buffered paths must report the same summary outcome"
    );
}

#[tokio::test]
async fn buffered_gzip_sse_rewrite_enforces_total_output_limit() {
    use std::io::Write as _;
    let event_count = 24usize;
    let mut plain = String::new();
    for index in 0..event_count {
        plain.push_str(&format!("data: {{\"n\":{index}}}\n\n"));
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(plain.as_bytes()).unwrap();
    let compressed = encoder.finish().unwrap();

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let mut raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        compressed.len()
    )
    .into_bytes();
    raw_response.extend_from_slice(&compressed);
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    // Each rewritten event is ~900 KiB (below the 1 MiB per-event cap), but
    // 24 of them total over 20 MiB and must trip the buffered total cap.
    let huge_value = format!("\"{}\"", "Q".repeat(900_000));
    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-buffered-limit",
        "127.0.0.1",
        "fields",
        json!([{
            "operation": "set",
            "path": "$.token",
            "value": huge_value,
            "valueType": "json"
        }]),
    ));
    rewrite.save_rule(response_header_rule_for_test(
        "rewrite-sse-buffered-limit-header",
        "127.0.0.1",
        "x-debug",
        "yes",
    ));
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 1024];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading buffered gzip SSE");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for buffered gzip SSE"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        head.contains("content-encoding: gzip"),
        "original response headers must be kept unchanged: {head}"
    );
    assert!(
        head.contains("x-debug: yes"),
        "independent header rule must survive the body rollback: {head}"
    );
    assert_eq!(
        &raw[header_end..],
        compressed.as_slice(),
        "over-limit buffered rewrite must keep the original response body"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-sse-buffered-limit")
        .expect("trace present");
    assert_eq!(trace.outcome, "skipped");
    assert!(
        trace.entries.iter().any(
            |entry| entry.message.as_deref().is_some_and(|message| message
                .contains("buffered SSE rewrite output exceeded")
                && message.contains("pending field changes were not applied"))
        ),
        "entries: {:?}",
        trace.entries
    );
    assert!(
        trace.entries.iter().all(|entry| entry.before.is_none()
            && entry.after.is_none()
            && entry.kind != "body-field"),
        "rolled-back rewrite must not publish field diffs: {:?}",
        trace.entries
    );
    let header_trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-sse-buffered-limit-header")
        .expect("header trace present");
    assert_eq!(
        header_trace.outcome, "success",
        "independent header rule must still report success: {:?}",
        header_trace.entries
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_unchanged_event_does_not_mask_oversized_fallback_in_trace_summary() {
    use std::io::Read as _;
    use std::io::Write as _;
    let plain = "data: {\"tag\":\"rewritten\"}\n\ndata: {\"big\":\"orig\"}\n\n";
    let huge_value = format!("\"{}\"", "Z".repeat(1_100_000));
    let mut delivered_bodies = Vec::new();
    let mut outcomes = Vec::new();
    let mut messages = Vec::new();
    for compressed in [false, true] {
        let wire_body = if compressed {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(plain.as_bytes()).unwrap();
            encoder.finish().unwrap()
        } else {
            plain.as_bytes().to_vec()
        };
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let encoding_header = if compressed {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        };
        let mut raw_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{encoding_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
            wire_body.len()
        )
        .into_bytes();
        raw_response.extend_from_slice(&wire_body);
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut managers = no_managers();
        let rewrite = Arc::new(RewriteManager::new());
        rewrite.save_rule(response_fields_rule(
            "rewrite-sse-unchanged-and-fallback",
            "127.0.0.1",
            "existingFields",
            json!([
                {
                    "operation": "set",
                    "path": "$.tag",
                    "value": "\"rewritten\"",
                    "valueType": "json",
                    "existingType": "scalar"
                },
                {
                    "operation": "set",
                    "path": "$.big",
                    "value": huge_value,
                    "valueType": "json",
                    "existingType": "scalar"
                }
            ]),
        ));
        managers.rewrite = Some(rewrite);
        let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out reading unchanged/fallback SSE"
            );
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for unchanged/fallback SSE"),
            }
        }
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        let body = &raw[header_end..];
        let mut decoded = if head.contains("transfer-encoding: chunked") {
            dechunk(body)
        } else {
            body.to_vec()
        };
        if head.contains("content-encoding: gzip") {
            let mut decoder = flate2::read::GzDecoder::new(decoded.as_slice());
            let mut inflated = String::new();
            decoder.read_to_string(&mut inflated).unwrap();
            decoded = inflated.into_bytes();
        }
        assert_eq!(
            String::from_utf8(decoded.clone()).unwrap(),
            plain,
            "compressed={compressed} unchanged + fallback must deliver original body"
        );
        let session = next_completed_session(&mut proxy.session_receiver).await;
        let trace = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "rewrite-sse-unchanged-and-fallback")
            .expect("trace present");
        assert_eq!(
            trace.outcome, "error",
            "compressed={compressed} 0 adopted + 1 fallback must be error, entries: {:?}",
            trace.entries
        );
        let message = trace
            .entries
            .iter()
            .find(|entry| entry.kind == "error")
            .and_then(|entry| entry.message.clone())
            .unwrap_or_default();
        assert!(
            message.contains("0 event(s) rewritten") && message.contains("1 event(s) unchanged"),
            "compressed={compressed} message: {message:?}, entries: {:?}",
            trace.entries
        );
        delivered_bodies.push(decoded);
        outcomes.push(trace.outcome.clone());
        messages.push(message);
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
    assert_eq!(delivered_bodies[0], delivered_bodies[1]);
    assert_eq!(outcomes[0], outcomes[1]);
    assert_eq!(messages[0], messages[1]);
}

#[tokio::test]
async fn sse_multi_action_event_rolls_back_atomically_for_plain_and_gzip() {
    use std::io::Read as _;
    use std::io::Write as _;
    let plain = "data: {\"small\":\"old\",\"big\":\"orig\"}\n\n";
    let huge_value = format!("\"{}\"", "Z".repeat(1_100_000));
    let mut bodies = Vec::new();
    let mut outcomes = Vec::new();
    let mut messages = Vec::new();
    let mut entry_kinds = Vec::new();
    for compressed in [false, true] {
        let wire_body = if compressed {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(plain.as_bytes()).unwrap();
            encoder.finish().unwrap()
        } else {
            plain.as_bytes().to_vec()
        };
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let encoding_header = if compressed {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        };
        let mut raw_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{encoding_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
            wire_body.len()
        )
        .into_bytes();
        raw_response.extend_from_slice(&wire_body);
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut managers = no_managers();
        let rewrite = Arc::new(RewriteManager::new());
        rewrite.save_rule(RewriteRule {
            actions: Some(vec![
                json!({
                    "rewriteType": "body",
                    "payload": {
                        "contentType": "application/json",
                        "fields": [{
                            "operation": "set",
                            "path": "$.small",
                            "value": "\"new\"",
                            "valueType": "json"
                        }],
                        "mode": "fields",
                        "target": "response",
                        "text": ""
                    }
                }),
                json!({
                    "rewriteType": "body",
                    "payload": {
                        "contentType": "application/json",
                        "fields": [{
                            "operation": "set",
                            "path": "$.big",
                            "value": huge_value,
                            "valueType": "json"
                        }],
                        "mode": "fields",
                        "target": "response",
                        "text": ""
                    }
                }),
            ]),
            enabled: true,
            id: "rewrite-sse-multi-action".to_string(),
            name: "multi action".to_string(),
            note: None,
            payload: json!({}),
            priority: 10,
            r#match: RewriteRuleMatch {
                methods: vec!["GET".to_string()],
                stage: "response".to_string(),
                url_pattern: "127.0.0.1".to_string(),
                match_type: None,
            },
            rewrite_type: "body".to_string(),
            workspace_id: "default".to_string(),
        });
        managers.rewrite = Some(rewrite);
        let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out reading multi-action SSE");
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for multi-action SSE"),
            }
        }
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        let body = &raw[header_end..];
        let mut decoded = if head.contains("transfer-encoding: chunked") {
            dechunk(body)
        } else {
            body.to_vec()
        };
        if head.contains("content-encoding: gzip") {
            let mut decoder = flate2::read::GzDecoder::new(decoded.as_slice());
            let mut inflated = String::new();
            decoder.read_to_string(&mut inflated).unwrap();
            decoded = inflated.into_bytes();
        }
        assert_eq!(
            String::from_utf8(decoded.clone()).unwrap(),
            plain,
            "compressed={compressed}: an oversized multi-action event must roll back every action"
        );
        let session = next_completed_session(&mut proxy.session_receiver).await;
        let trace = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "rewrite-sse-multi-action")
            .expect("trace present");
        assert_eq!(trace.outcome, "error");
        assert!(
            trace
                .entries
                .iter()
                .all(|entry| entry.kind != "body-field" && entry.kind != "body"
                    || entry.before.is_none()),
            "rolled-back event must not publish partial field diffs: {:?}",
            trace.entries
        );
        let message = trace
            .entries
            .iter()
            .find(|entry| entry.kind == "error")
            .and_then(|entry| entry.message.clone())
            .unwrap_or_default();
        assert!(
            message.contains("0 event(s) rewritten")
                && message.contains("1 event(s) passed through unchanged"),
            "message: {message:?}, entries: {:?}",
            trace.entries
        );
        bodies.push(decoded);
        outcomes.push(trace.outcome.clone());
        messages.push(message);
        entry_kinds.push(
            trace
                .entries
                .iter()
                .map(|entry| entry.kind.clone())
                .collect::<Vec<_>>(),
        );
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
    assert_eq!(bodies[0], bodies[1]);
    assert_eq!(outcomes[0], outcomes[1]);
    assert_eq!(messages[0], messages[1]);
    assert_eq!(entry_kinds[0], entry_kinds[1]);
}

#[tokio::test]
async fn sse_rule_without_byte_changes_is_not_credited_for_other_rules_output() {
    use std::io::Read as _;
    use std::io::Write as _;
    let plain = "data: {\"tag\":\"done\",\"marker\":\"orig\"}\n\ndata: {\"tag\":\"other\",\"big\":\"orig\"}\n\n";
    let expected = "data: {\"tag\":\"done\",\"marker\":\"B\"}\n\ndata: {\"tag\":\"other\",\"big\":\"orig\"}\n\n";
    let huge_value = format!("\"{}\"", "Z".repeat(1_100_000));
    let mut bodies = Vec::new();
    let mut rule_a_outcomes = Vec::new();
    let mut rule_b_outcomes = Vec::new();
    for compressed in [false, true] {
        let wire_body = if compressed {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(plain.as_bytes()).unwrap();
            encoder.finish().unwrap()
        } else {
            plain.as_bytes().to_vec()
        };
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let encoding_header = if compressed {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        };
        let mut raw_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{encoding_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
            wire_body.len()
        )
        .into_bytes();
        raw_response.extend_from_slice(&wire_body);
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut managers = no_managers();
        let rewrite = Arc::new(RewriteManager::new());
        rewrite.save_rule(response_fields_rule(
            "rule-a",
            "127.0.0.1",
            "existingFields",
            json!([
                {
                    "operation": "set",
                    "path": "$.tag",
                    "value": "\"done\"",
                    "valueType": "json",
                    "existingType": "scalar"
                },
                {
                    "operation": "set",
                    "path": "$.big",
                    "value": huge_value,
                    "valueType": "json",
                    "existingType": "scalar"
                }
            ]),
        ));
        let mut rule_b = response_fields_rule(
            "rule-b",
            "127.0.0.1",
            "existingFields",
            json!([{
                "operation": "set",
                "path": "$.marker",
                "value": "\"B\"",
                "valueType": "json",
                "existingType": "scalar"
            }]),
        );
        rule_b.priority = 20;
        rewrite.save_rule(rule_b);
        managers.rewrite = Some(rewrite);
        let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out reading multi-rule SSE");
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for multi-rule SSE"),
            }
        }
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        let body = &raw[header_end..];
        let mut decoded = if head.contains("transfer-encoding: chunked") {
            dechunk(body)
        } else {
            body.to_vec()
        };
        if head.contains("content-encoding: gzip") {
            let mut decoder = flate2::read::GzDecoder::new(decoded.as_slice());
            let mut inflated = String::new();
            decoder.read_to_string(&mut inflated).unwrap();
            decoded = inflated.into_bytes();
        }
        assert_eq!(
            String::from_utf8(decoded.clone()).unwrap(),
            expected,
            "compressed={compressed}: rule B result must be kept while rule A falls back"
        );
        let session = next_completed_session(&mut proxy.session_receiver).await;
        let trace_a = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "rule-a")
            .expect("rule A trace");
        let trace_b = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "rule-b")
            .expect("rule B trace");
        assert_eq!(
            trace_a.outcome, "error",
            "rule A delivered zero rewrites and must not be credited for rule B's output: {:?}",
            trace_a.entries
        );
        assert_eq!(trace_b.outcome, "success");
        assert!(
            trace_a
                .entries
                .iter()
                .all(|entry| entry.before == entry.after || entry.kind == "error"),
            "rule A must not publish a delivered field diff: {:?}",
            trace_a.entries
        );
        let message_a = trace_a
            .entries
            .iter()
            .find(|entry| entry.kind == "error")
            .and_then(|entry| entry.message.clone())
            .unwrap_or_default();
        assert!(
            message_a.contains("0 event(s) rewritten")
                && message_a.contains("1 event(s) unchanged")
                && message_a.contains("1 event(s) passed through unchanged"),
            "rule A message: {message_a:?}, entries: {:?}",
            trace_a.entries
        );
        bodies.push(decoded);
        rule_a_outcomes.push(trace_a.outcome.clone());
        rule_b_outcomes.push(trace_b.outcome.clone());
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
    assert_eq!(bodies[0], bodies[1]);
    assert_eq!(rule_a_outcomes[0], rule_a_outcomes[1]);
    assert_eq!(rule_b_outcomes[0], rule_b_outcomes[1]);
}

#[tokio::test]
async fn gzip_sse_unchanged_rewrite_preserves_compressed_body_and_trailers() {
    use std::io::Write as _;
    let plain = "data: {\"tag\":\"done\"}\n\n";
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(plain.as_bytes()).unwrap();
    let compressed = encoder.finish().unwrap();
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let mut raw_response = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Encoding: gzip\r\nTrailer: digest, grpc-status\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    raw_response.extend_from_slice(format!("{:x}\r\n", compressed.len()).as_bytes());
    raw_response.extend_from_slice(&compressed);
    raw_response.extend_from_slice(b"\r\n0\r\ndigest: sha-256=keep\r\ngrpc-status: 0\r\n\r\n");
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-unchanged-gzip",
        "127.0.0.1",
        "existingFields",
        json!([{
            "operation": "set",
            "path": "$.tag",
            "value": "\"done\"",
            "valueType": "json",
            "existingType": "scalar"
        }]),
    ));
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "TE: trailers\r\n").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 1024];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading unchanged gzip SSE");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for unchanged gzip SSE"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        head.contains("content-encoding: gzip"),
        "no-change rewrite must preserve Content-Encoding: {head}"
    );
    let decoded = dechunk(&raw[header_end..]);
    assert_eq!(
        decoded, compressed,
        "no-change rewrite must preserve the original compressed bytes"
    );
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.contains("digest: sha-256=keep"),
        "integrity trailer lost: {text}"
    );
    assert!(
        text.contains("grpc-status: 0"),
        "status trailer lost: {text}"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trailers = session.trailers.expect("session trailers");
    assert!(trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("digest")));
    assert!(trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("grpc-status")));
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-sse-unchanged-gzip")
        .expect("trace present");
    assert_eq!(trace.outcome, "skipped");
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn buffered_sse_same_rule_header_action_survives_body_total_rollback() {
    use std::io::Write as _;
    let event_count = 24usize;
    let mut plain = String::new();
    for index in 0..event_count {
        plain.push_str(&format!("data: {{\"n\":{index}}}\n\n"));
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(plain.as_bytes()).unwrap();
    let compressed = encoder.finish().unwrap();

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let mut raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        compressed.len()
    )
    .into_bytes();
    raw_response.extend_from_slice(&compressed);
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let huge_value = format!("\"{}\"", "Q".repeat(900_000));
    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(RewriteRule {
        actions: Some(vec![
            json!({
                "rewriteType": "header",
                "payload": {
                    "headerName": "x-debug",
                    "operation": "set",
                    "target": "response",
                    "value": "yes"
                }
            }),
            json!({
                "rewriteType": "body",
                "payload": {
                    "contentType": "application/json",
                    "fields": [{
                        "operation": "set",
                        "path": "$.token",
                        "value": huge_value,
                        "valueType": "json"
                    }],
                    "mode": "fields",
                    "target": "response",
                    "text": ""
                }
            }),
        ]),
        enabled: true,
        id: "rewrite-same-rule-header-body".to_string(),
        name: "same rule header + body".to_string(),
        note: None,
        payload: json!({}),
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "127.0.0.1".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
    });
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 1024];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out reading same-rule gzip SSE");
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for same-rule gzip SSE"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        head.contains("x-debug: yes"),
        "header action from the same rule must reach the client: {head}"
    );
    assert!(
        head.contains("content-encoding: gzip"),
        "body rollback must preserve original encoded response: {head}"
    );
    assert_eq!(
        &raw[header_end..],
        compressed.as_slice(),
        "body must stay the original compressed response"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-same-rule-header-body")
        .expect("trace present");
    assert_eq!(
        trace.outcome, "success",
        "delivered header action must keep the rule summary as success: {:?}",
        trace.entries
    );
    assert!(
        trace.entries.iter().any(|entry| entry.kind == "header"
            && entry.key.as_deref() == Some("x-debug")
            && entry.after.as_deref() == Some("yes")),
        "delivered header entry must be preserved: {:?}",
        trace.entries
    );
    assert!(
        trace.entries.iter().any(|entry| entry.kind == "skip"
            && entry
                .message
                .as_deref()
                .is_some_and(|message| message.contains("pending field changes were not applied"))),
        "body rollback reason must remain visible: {:?}",
        trace.entries
    );
    assert!(
        trace
            .entries
            .iter()
            .all(|entry| entry.kind != "body-field" && entry.kind != "body"),
        "rolled-back body diffs must not be published: {:?}",
        trace.entries
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn multi_member_gzip_sse_rewrites_first_member_and_keeps_second() {
    use std::io::Write as _;
    let first_plain = "data: {\"token\":\"a\"}\n\n";
    let second_plain = "data: {\"other\":1}\n\n";
    let mut first_member =
        flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    first_member.write_all(first_plain.as_bytes()).unwrap();
    let first_member = first_member.finish().unwrap();
    let mut second_member =
        flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    second_member.write_all(second_plain.as_bytes()).unwrap();
    let second_member = second_member.finish().unwrap();
    let mut wire_body = first_member;
    wire_body.extend_from_slice(&second_member);

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let mut raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        wire_body.len()
    )
    .into_bytes();
    raw_response.extend_from_slice(&wire_body);
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(response_fields_rule(
        "rewrite-sse-multi-member",
        "127.0.0.1",
        "existingFields",
        json!([{
            "operation": "set",
            "path": "$.token",
            "value": "\"rewritten\"",
            "valueType": "json",
            "existingType": "scalar"
        }]),
    ));
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading multi-member gzip SSE"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for multi-member gzip SSE"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        !head.contains("content-encoding:"),
        "decoded SSE must be plain: {head}"
    );
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    assert_eq!(
        String::from_utf8(decoded).unwrap(),
        "data: {\"token\":\"rewritten\"}\n\ndata: {\"other\":1}\n\n",
        "rewriting the first gzip member must not drop the second member"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert!(session
        .rewrite_traces
        .iter()
        .any(|trace| trace.rule_id == "rewrite-sse-multi-member" && trace.outcome == "success"));
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_content_encoding_header_rule_is_rejected_for_plain_output() {
    use std::io::Write as _;
    let plain = "data: {\"token\":\"original\"}\n\n";
    for compressed in [false, true] {
        let wire_body = if compressed {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(plain.as_bytes()).unwrap();
            encoder.finish().unwrap()
        } else {
            plain.as_bytes().to_vec()
        };
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let encoding_header = if compressed {
            "Content-Encoding: gzip\r\n"
        } else {
            ""
        };
        let mut raw_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{encoding_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
            wire_body.len()
        )
        .into_bytes();
        raw_response.extend_from_slice(&wire_body);
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut managers = no_managers();
        let rewrite = Arc::new(RewriteManager::new());
        rewrite.save_rule(response_fields_rule(
            "rewrite-sse-plain-body",
            "127.0.0.1",
            "fields",
            json!([{
                "operation": "set",
                "path": "$.token",
                "value": "\"rewritten\"",
                "valueType": "json"
            }]),
        ));
        rewrite.save_rule(response_header_rule_for_test(
            "rewrite-sse-reinject-gzip",
            "127.0.0.1",
            "content-encoding",
            "gzip",
        ));
        managers.rewrite = Some(rewrite);
        let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/events");
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out reading encoding-conflict SSE"
            );
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!("timed out waiting for encoding-conflict SSE"),
            }
        }
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        assert!(
            !head.contains("content-encoding:"),
            "compressed={compressed}: plain rewritten bytes must not advertise an encoding: {head}"
        );
        let body = &raw[header_end..];
        let decoded = if head.contains("transfer-encoding: chunked") {
            dechunk(body)
        } else {
            body.to_vec()
        };
        assert_eq!(
            String::from_utf8(decoded).unwrap(),
            "data: {\"token\":\"rewritten\"}\n\n",
            "compressed={compressed}: client must receive readable plain SSE"
        );
        let session = next_completed_session(&mut proxy.session_receiver).await;
        let header_trace = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "rewrite-sse-reinject-gzip")
            .expect("header trace present");
        assert_eq!(
            header_trace.outcome, "skipped",
            "compressed={compressed}: conflicting Content-Encoding rewrite must be skipped: {:?}",
            header_trace.entries
        );
        assert!(
            header_trace.entries.iter().any(|entry| entry
                .message
                .as_deref()
                .is_some_and(|message| message.contains("plain bytes")
                    && message.contains("without re-encoding"))),
            "compressed={compressed}: skip reason missing: {:?}",
            header_trace.entries
        );
        assert!(session
            .rewrite_traces
            .iter()
            .any(|trace| trace.rule_id == "rewrite-sse-plain-body" && trace.outcome == "success"));
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
}

#[tokio::test]
async fn sse_replace_body_then_content_encoding_header_is_skipped() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let original = "data: {\"token\":\"original\"}\n\n";
    let raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        original.len(),
        original
    )
    .into_bytes();
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let replaced = "data: {\"token\":\"replaced\"}\n\n";
    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(RewriteRule {
        actions: Some(vec![
            json!({
                "rewriteType": "body",
                "payload": {
                    "contentType": "text/event-stream",
                    "target": "response",
                    "text": replaced
                }
            }),
            json!({
                "rewriteType": "header",
                "payload": {
                    "headerName": "content-encoding",
                    "operation": "set",
                    "target": "response",
                    "value": "gzip"
                }
            }),
        ]),
        enabled: true,
        id: "rewrite-sse-replace-gzip".to_string(),
        name: "replace then set gzip".to_string(),
        note: None,
        payload: json!({}),
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "127.0.0.1".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
    });
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading replaced SSE response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for replaced SSE response"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        !head.contains("content-encoding:"),
        "plain replacement body must not be marked gzip: {head}"
    );
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    assert_eq!(
        String::from_utf8(decoded).unwrap(),
        replaced,
        "client must receive the plain replaced SSE body"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-sse-replace-gzip")
        .expect("trace present");
    assert_eq!(trace.outcome, "success", "entries: {:?}", trace.entries);
    assert!(
        trace.entries.iter().any(|entry| entry.kind == "skip"
            && entry.key.as_deref() == Some("content-encoding")
            && entry
                .message
                .as_deref()
                .is_some_and(|message| message.contains("plain bytes")
                    && message.contains("without re-encoding"))),
        "conflicting header action skip reason missing: {:?}",
        trace.entries
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_header_gzip_before_same_text_replace_is_skipped() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let original = "data: {\"token\":\"same\"}\n\n";
    let raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        original.len(),
        original
    )
    .into_bytes();
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(RewriteRule {
        actions: Some(vec![
            json!({
                "rewriteType": "header",
                "payload": {
                    "headerName": "content-encoding",
                    "operation": "set",
                    "target": "response",
                    "value": "gzip"
                }
            }),
            json!({
                "rewriteType": "body",
                "payload": {
                    "contentType": "text/event-stream",
                    "target": "response",
                    "text": original
                }
            }),
        ]),
        enabled: true,
        id: "rewrite-sse-gzip-replace-same".to_string(),
        name: "set gzip then same-text replace".to_string(),
        note: None,
        payload: json!({}),
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "127.0.0.1".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
    });
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading same-text replace SSE"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for same-text replace SSE"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        !head.contains("content-encoding:"),
        "same-byte plain replacement must not keep gzip header: {head}"
    );
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    assert_eq!(String::from_utf8(decoded).unwrap(), original);
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-sse-gzip-replace-same")
        .expect("trace present");
    assert_eq!(trace.outcome, "success", "entries: {:?}", trace.entries);
    assert!(
        trace.entries.iter().any(|entry| entry.kind == "skip"
            && entry.key.as_deref() == Some("content-encoding")
            && entry
                .message
                .as_deref()
                .is_some_and(|message| message.contains("plain bytes")
                    && message.contains("without re-encoding"))),
        "conflicting header action must be skipped with a reason: {:?}",
        trace.entries
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn buffered_fields_rewrite_allows_encoding_fix_before_decode() {
    use std::io::Write as _;
    let original = br#"{"user":{"name":"grace"},"keep":1}"#;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(original).unwrap();
    let compressed = encoder.finish().unwrap();

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let mut raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: br\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        compressed.len()
    )
    .into_bytes();
    raw_response.extend_from_slice(&compressed);
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(RewriteRule {
        actions: Some(vec![
            json!({
                "rewriteType": "header",
                "payload": {
                    "headerName": "content-encoding",
                    "operation": "set",
                    "target": "response",
                    "value": "gzip"
                }
            }),
            json!({
                "rewriteType": "body",
                "payload": {
                    "contentType": "application/json",
                    "fields": [{
                        "operation": "set",
                        "path": "$.user.name",
                        "value": "ada",
                        "valueType": "string"
                    }],
                    "mode": "fields",
                    "target": "response",
                    "text": ""
                }
            }),
        ]),
        enabled: true,
        id: "rewrite-fix-encoding".to_string(),
        name: "fix encoding then decode".to_string(),
        note: None,
        payload: json!({}),
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "127.0.0.1".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
    });
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/api");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading fixed-encoding response"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for fixed-encoding response"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        !head.contains("content-encoding:"),
        "plain rewritten JSON: {head}"
    );
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    let json: serde_json::Value = serde_json::from_slice(&decoded).unwrap();
    assert_eq!(json["user"]["name"], "ada");
    assert_eq!(
        json["keep"], 1,
        "fields rewrite must decode the corrected gzip input"
    );
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-fix-encoding")
        .expect("trace present");
    assert_eq!(trace.outcome, "success", "entries: {:?}", trace.entries);
    assert!(
        trace
            .entries
            .iter()
            .any(|entry| entry.kind == "body-field" && entry.key.as_deref() == Some("$.user.name")),
        "body field rewrite must succeed: {:?}",
        trace.entries
    );
    assert!(
        trace.entries.iter().any(|entry| entry.kind == "skip"
            && entry.key.as_deref() == Some("content-encoding")
            && entry
                .message
                .as_deref()
                .is_some_and(|message| message.contains("not delivered"))),
        "encoding fix used for decoding must be marked not delivered: {:?}",
        trace.entries
    );
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn sse_cross_rule_gzip_header_before_same_text_replace_marks_undelivered() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let original = "data: {\"token\":\"same\"}\n\n";
    let raw_response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        original.len(),
        original
    )
    .into_bytes();
    let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

    let mut managers = no_managers();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(RewriteRule {
        actions: Some(vec![json!({
            "rewriteType": "header",
            "payload": {
                "headerName": "content-encoding",
                "operation": "set",
                "target": "response",
                "value": "gzip"
            }
        })]),
        enabled: true,
        id: "cross-header".to_string(),
        name: "set gzip".to_string(),
        note: None,
        payload: json!({}),
        priority: 20,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "127.0.0.1".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        workspace_id: "default".to_string(),
    });
    rewrite.save_rule(RewriteRule {
        actions: Some(vec![json!({
            "rewriteType": "body",
            "payload": {
                "contentType": "text/event-stream",
                "target": "response",
                "text": original
            }
        })]),
        enabled: true,
        id: "cross-replace".to_string(),
        name: "same-text replace".to_string(),
        note: None,
        payload: json!({}),
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "127.0.0.1".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
    });
    managers.rewrite = Some(rewrite);
    let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
    let mut raw = Vec::new();
    let mut buffer = [0u8; 512];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out reading cross-rule replace SSE"
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for cross-rule replace SSE"),
        }
    }
    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        !head.contains("content-encoding:"),
        "cross-rule gzip header must be removed for plain replacement: {head}"
    );
    let body = &raw[header_end..];
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    assert_eq!(String::from_utf8(decoded).unwrap(), original);
    let session = next_completed_session(&mut proxy.session_receiver).await;
    let header_trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "cross-header")
        .expect("header trace present");
    assert_eq!(
        header_trace.outcome, "skipped",
        "undelivered header-only rule must not stay success: {:?}",
        header_trace.entries
    );
    assert!(
        header_trace.entries.iter().any(|entry| entry.kind == "skip"
            && entry.key.as_deref() == Some("content-encoding")
            && entry.message.as_deref().is_some_and(
                |message| message.contains("not delivered") && message.contains("plain text")
            )),
        "undelivered header entry must be marked: {:?}",
        header_trace.entries
    );
    let replace_trace = session
        .rewrite_traces
        .iter()
        .find(|trace| trace.rule_id == "cross-replace")
        .expect("replace trace present");
    assert_eq!(replace_trace.outcome, "success");
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn header_only_encoding_override_trace_reports_superseded_not_plain_body() {
    for content_type in ["application/json", "text/event-stream"] {
        let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream_listener.local_addr().unwrap().port();
        let body = "{\"ok\":true}";
        let raw_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Encoding: br\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .into_bytes();
        let upstream_task = spawn_static_raw_upstream(upstream_listener, raw_response).await;

        let mut managers = no_managers();
        let rewrite = Arc::new(RewriteManager::new());
        let mut first = response_header_rule_for_test(
            "override-first",
            "127.0.0.1",
            "content-encoding",
            "gzip",
        );
        first.priority = 20;
        rewrite.save_rule(first);
        let mut second =
            response_header_rule_for_test("override-second", "127.0.0.1", "content-encoding", "br");
        second.priority = 10;
        rewrite.save_rule(second);
        managers.rewrite = Some(rewrite);
        let mut proxy = start_loopback_proxy_server(proxy_config(0), managers)
            .await
            .expect("start loopback proxy");
        let target = format!("http://127.0.0.1:{upstream_port}/api");
        let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 512];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "content_type={content_type}: timed out reading header-override response"
            );
            match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
                Ok(Err(error)) => panic!("client read failed: {error}"),
                Err(_) => panic!(
                    "content_type={content_type}: timed out waiting for header-override response"
                ),
            }
        }
        let header_end = find_header_end(&raw).expect("response headers present");
        let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
        assert!(
            head.contains("content-encoding: br"),
            "content_type={content_type}: final header must be br: {head}"
        );
        let decoded = if head.contains("transfer-encoding: chunked") {
            dechunk(&raw[header_end..])
        } else {
            raw[header_end..].to_vec()
        };
        assert_eq!(
            decoded,
            body.as_bytes(),
            "content_type={content_type}: body must stay unchanged"
        );
        let session = next_completed_session(&mut proxy.session_receiver).await;
        let first_trace = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "override-first")
            .expect("first trace");
        assert_eq!(
            first_trace.outcome, "skipped",
            "content_type={content_type}: {:?}",
            first_trace.entries
        );
        let first_entry = first_trace
            .entries
            .iter()
            .find(|entry| entry.key.as_deref() == Some("content-encoding"))
            .expect("first encoding entry");
        assert_eq!(first_entry.kind, "skip");
        let first_message = first_entry.message.as_deref().unwrap_or_default();
        assert!(
            first_message.contains("superseded by a later header action"),
            "content_type={content_type}: override must not claim plain body: {first_message:?}"
        );
        assert!(
            !first_message.contains("plain text"),
            "content_type={content_type}: header-only override must not mention plain text: {first_message:?}"
        );
        let second_trace = session
            .rewrite_traces
            .iter()
            .find(|trace| trace.rule_id == "override-second")
            .expect("second trace");
        assert_eq!(
            second_trace.outcome, "success",
            "content_type={content_type}: {:?}",
            second_trace.entries
        );
        assert!(second_trace
            .entries
            .iter()
            .any(|entry| entry.kind == "header"
                && entry.key.as_deref() == Some("content-encoding")
                && entry.after.as_deref() == Some("br")));
        proxy.server_handle.shutdown().await;
        upstream_task.await.unwrap();
    }
}

#[tokio::test]
async fn h2_client_connect_alpn_rewrites_and_receives_nonzero_grpc_status_trailer() {
    use http_body_util::BodyExt as _;
    // Upstream HTTP/2 (TLS) server that answers with a JSON body followed by a
    // non-zero grpc-status trailer.
    let upstream_ca = aiproxy_tls_manager::RootCaPair::generate().unwrap();
    let upstream_storage = Arc::new(aiproxy_tls_manager::CertStorage::new_in_temp_dir());
    let _warm_upstream = upstream_storage
        .get_or_create_host_certified_key(&upstream_ca, "localhost")
        .expect("warm upstream cert");
    let upstream_server_config = upstream_ca
        .create_server_config_for_host(
            &upstream_storage,
            Some(vec![b"h2".to_vec()]),
            Some("localhost"),
        )
        .expect("upstream h2 server config");
    let upstream_acceptor = tokio_rustls::TlsAcceptor::from(upstream_server_config);
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let observed_request_body = Arc::new(std::sync::Mutex::new(Vec::new()));
    let upstream_task = tokio::spawn({
        let observed_request_body = Arc::clone(&observed_request_body);
        async move {
            let Ok((tcp, _peer)) = upstream_listener.accept().await else {
                return;
            };
            let Ok(tls) = upstream_acceptor.accept(tcp).await else {
                return;
            };
            let io = hyper_util::rt::TokioIo::new(tls);
            let service =
                hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    let observed_request_body = Arc::clone(&observed_request_body);
                    async move {
                        let body = req
                            .into_body()
                            .collect()
                            .await
                            .map(|collected| collected.to_bytes())
                            .unwrap_or_default();
                        *observed_request_body.lock().unwrap() = body.to_vec();
                        let mut trailer_map = http::HeaderMap::new();
                        trailer_map.insert("grpc-status", http::HeaderValue::from_static("2"));
                        trailer_map
                            .insert("grpc-message", http::HeaderValue::from_static("denied"));
                        let frames: Vec<
                            Result<http_body::Frame<bytes::Bytes>, std::convert::Infallible>,
                        > = vec![
                            Ok(http_body::Frame::data(bytes::Bytes::from_static(
                                b"{\"showOffer\":false}",
                            ))),
                            Ok(http_body::Frame::trailers(trailer_map)),
                        ];
                        let response_body =
                            http_body_util::StreamBody::new(futures_util::stream::iter(frames));
                        Ok::<_, std::convert::Infallible>(
                            hyper::Response::builder()
                                .status(200)
                                .header("content-type", "application/json")
                                .body(response_body)
                                .unwrap(),
                        )
                    }
                });
            let _ = hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new())
                .serve_connection(io, service)
                .await;
        }
    });

    // Proxy MITM TLS manager (trusted by the test client below).
    let proxy_root_ca = aiproxy_tls_manager::RootCaPair::generate().unwrap();
    let proxy_root_der = proxy_root_ca.cert_der().to_vec();
    let proxy_storage = Arc::new(aiproxy_tls_manager::CertStorage::new_in_temp_dir());
    let _warm_proxy = proxy_storage
        .get_or_create_host_certified_key(&proxy_root_ca, "localhost")
        .expect("warm proxy cert");
    let proxy_server_config = proxy_root_ca
        .create_server_config(
            &proxy_storage,
            Some(vec![b"h2".to_vec(), b"http/1.1".to_vec()]),
        )
        .unwrap();
    let tls_manager = Arc::new(crate::types::TlsManager {
        root_ca: proxy_root_ca,
        storage: proxy_storage,
        server_config: proxy_server_config,
        http2_enabled: true,
    });

    let mut managers = no_managers();
    managers.tls = Some(tls_manager);
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(RewriteRule {
        actions: None,
        enabled: true,
        id: "h2-client-request-body".to_string(),
        name: "h2 client request body".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "localhost".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "target": "request",
            "text": "{\"edited\":true}"
        }),
    });
    let mut response_rule = response_fields_rule(
        "h2-client-response-body",
        "localhost",
        "fields",
        json!([{ "operation": "set", "path": "$.showOffer", "value": "true", "valueType": "json" }]),
    );
    response_rule.r#match.methods = vec!["POST".to_string()];
    rewrite.save_rule(response_rule);
    managers.rewrite = Some(rewrite);

    let probe = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let proxy_port = probe.local_addr().unwrap().port();
    drop(probe);
    let mut proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: true,
                http2_enabled: Some(true),
                verify_upstream_tls: false,
                tls_verify_hosts: Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        managers,
    )
    .await
    .expect("start MITM proxy");

    // Client: CONNECT to the upstream through the proxy, then negotiate h2 via
    // TLS ALPN with the MITM certificate.
    let mut client_tcp = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let connect_request = format!(
        "CONNECT localhost:{upstream_port} HTTP/1.1\r\nHost: localhost:{upstream_port}\r\n\r\n"
    );
    client_tcp
        .write_all(connect_request.as_bytes())
        .await
        .unwrap();
    client_tcp.flush().await.unwrap();
    let mut connect_head = Vec::new();
    let mut buffer = [0u8; 256];
    loop {
        let read = tokio::time::timeout(Duration::from_secs(5), client_tcp.read(&mut buffer))
            .await
            .expect("CONNECT response timeout")
            .unwrap();
        assert!(read > 0, "proxy closed before CONNECT response");
        connect_head.extend_from_slice(&buffer[..read]);
        if find_header_end(&connect_head).is_some() {
            break;
        }
    }
    assert!(
        String::from_utf8_lossy(&connect_head).starts_with("HTTP/1.1 200"),
        "CONNECT failed: {}",
        String::from_utf8_lossy(&connect_head)
    );

    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls::pki_types::CertificateDer::from(proxy_root_der))
        .expect("add test root CA");
    let mut client_config = rustls::ClientConfig::builder_with_provider(Arc::new(
        aiproxy_tls_manager::client::ring_crypto_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    client_config.alpn_protocols = vec![b"h2".to_vec()];
    let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
    let server_name = rustls::pki_types::ServerName::try_from("localhost".to_string()).unwrap();
    let tls_stream = connector
        .connect(server_name, client_tcp)
        .await
        .expect("client TLS handshake with MITM proxy");
    assert_eq!(
        tls_stream.get_ref().1.alpn_protocol(),
        Some(b"h2".as_slice()),
        "client must negotiate h2 through the proxy"
    );

    let io = hyper_util::rt::TokioIo::new(tls_stream);
    let (mut sender, conn) =
        hyper::client::conn::http2::handshake(hyper_util::rt::TokioExecutor::new(), io)
            .await
            .expect("h2 client handshake");
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let request = hyper::Request::builder()
        .method("POST")
        .uri(format!("https://localhost:{upstream_port}/api"))
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(bytes::Bytes::from_static(
            b"{\"original\":true}",
        )))
        .unwrap();
    let response = sender.send_request(request).await.expect("h2 request");
    assert_eq!(response.status(), 200);
    let mut response_body = response.into_body();
    let mut body_bytes = Vec::new();
    let mut client_trailers = None;
    while let Some(frame) = response_body.frame().await {
        let frame = frame.expect("h2 response frame");
        match frame.into_data() {
            Ok(data) => body_bytes.extend_from_slice(&data),
            Err(frame) => {
                if let Ok(trailers) = frame.into_trailers() {
                    client_trailers = Some(trailers);
                }
            }
        }
    }
    assert_eq!(
        body_bytes, b"{\"showOffer\":true}",
        "h2 client must receive the rewritten response body"
    );
    let trailers = client_trailers.expect("h2 client must receive response trailers");
    assert_eq!(
        trailers
            .get("grpc-status")
            .and_then(|value| value.to_str().ok()),
        Some("2"),
        "non-zero grpc-status trailer must reach the h2 client"
    );
    assert_eq!(
        observed_request_body.lock().unwrap().as_slice(),
        b"{\"edited\":true}",
        "upstream must receive the rewritten request body"
    );

    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.status_code, 200);
    assert_eq!(
        session.summary.http_version, "2",
        "session summary: {:?}",
        session.summary
    );
    assert!(session.trailers.as_deref().is_some_and(|trailers| trailers
        .iter()
        .any(|entry| entry.name.eq_ignore_ascii_case("grpc-status") && entry.value == "2")));
    assert!(session
        .rewrite_traces
        .iter()
        .any(|trace| trace.rule_id == "h2-client-request-body" && trace.outcome == "success"));
    assert!(session
        .rewrite_traces
        .iter()
        .any(|trace| trace.rule_id == "h2-client-response-body" && trace.outcome == "success"));
    proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

// ---------------------------------------------------------------------------
// Spool quota / permissions / TTL cleanup
// ---------------------------------------------------------------------------

#[tokio::test]
async fn spool_quota_rejects_before_writing_and_releases_on_guard_drop() {
    let request_id = format!("spool-quota-unit-{}", Uuid::new_v4());
    let (mut file, path) = spool_test_support::create_file(&request_id).await;
    let guard = SpooledResponsePathGuard::new(path.clone());

    // 600 bytes fit under a 1000-byte per-request quota.
    spool_test_support::write_chunk(&mut file, &request_id, &path, &[b'a'; 600], Some(1000))
        .await
        .expect("first chunk within quota");
    assert_eq!(
        spool_test_support::usage_bytes_for_request(&request_id),
        600
    );

    // A 500-byte chunk would exceed the quota: it must fail BEFORE writing.
    let error =
        spool_test_support::write_chunk(&mut file, &request_id, &path, &[b'b'; 500], Some(1000))
            .await
            .expect_err("second chunk must exceed the 1000-byte quota");
    assert!(
        error.contains("response spool quota exceeded"),
        "quota error must be explicit, got: {error}"
    );
    let on_disk = tokio::fs::metadata(&path).await.unwrap().len();
    assert_eq!(
        on_disk, 600,
        "the over-quota chunk must not have been written to disk"
    );
    assert_eq!(
        spool_test_support::usage_bytes_for_request(&request_id),
        600
    );

    // Exactly filling the remaining quota is allowed.
    spool_test_support::write_chunk(&mut file, &request_id, &path, &[b'c'; 400], Some(1000))
        .await
        .expect("exactly filling the quota is allowed");
    assert_eq!(
        spool_test_support::usage_bytes_for_request(&request_id),
        1000
    );

    // Dropping the owning guard releases the reservation and removes the file.
    drop(file);
    drop(guard);
    assert_eq!(
        spool_test_support::usage_bytes_for_request(&request_id),
        0,
        "guard drop must release the spool quota immediately"
    );
    for _ in 0..100 {
        if !path.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !path.exists(),
        "guard drop must remove the partial spool file"
    );

    // The released quota is reusable by a later response with the same id.
    let (mut file2, path2) = spool_test_support::create_file(&request_id).await;
    let guard2 = SpooledResponsePathGuard::new(path2.clone());
    spool_test_support::write_chunk(&mut file2, &request_id, &path2, &[b'd'; 1000], Some(1000))
        .await
        .expect("released quota must be reusable");
    drop(file2);
    drop(guard2);
    assert_eq!(spool_test_support::usage_bytes_for_request(&request_id), 0);
}

/// Serve a single response with the given body over a real h1 connection and
/// return the client-side `Response<Incoming>` so the production body reader /
/// streaming body can be exercised directly.
async fn hyper_response_from_body(
    body: Vec<u8>,
) -> (
    hyper::Response<hyper::body::Incoming>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let io = hyper_util::rt::TokioIo::new(stream);
        let body = http_body_util::Full::new(bytes::Bytes::from(body));
        let service =
            hyper::service::service_fn(move |_req: hyper::Request<hyper::body::Incoming>| {
                let body = body.clone();
                async move {
                    Ok::<_, std::convert::Infallible>(
                        hyper::Response::builder()
                            .status(200)
                            .header("content-type", "text/event-stream")
                            .body(body)
                            .unwrap(),
                    )
                }
            });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(io, service)
            .await;
    });
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let request = hyper::Request::builder()
        .uri("/stream")
        .header("host", format!("127.0.0.1:{port}"))
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    (response, server)
}

#[tokio::test]
async fn hyper_reader_enforces_spool_quota_and_removes_the_partial_file() {
    // > 20 MiB response body, so the production reader spills to the spool.
    let total = MAX_CAPTURED_BODY_BYTES + 4096;
    let (response, server) = hyper_response_from_body(vec![b'x'; total]).await;
    let request_id = format!("spool-quota-reader-{}", Uuid::new_v4());
    let quota_limit = (MAX_CAPTURED_BODY_BYTES as u64) + 1024;

    let error =
        read_hyper_response_body_with_limit_for_test(response, &request_id, true, quota_limit)
            .await
            .expect_err("a response over the spool quota must be rejected with an error");
    assert!(
        error.contains("response spool quota exceeded"),
        "reader must surface an explicit quota error, got: {error}"
    );

    assert_eq!(
        spool_test_support::usage_bytes_for_request(&request_id),
        0,
        "a quota failure must not leak reserved bytes"
    );
    // The guard deletes the partial file on the error path (async blocking
    // removal); wait briefly for it to land.
    let prefix = request_id.clone();
    let mut leftover = Vec::new();
    for _ in 0..200 {
        leftover = std::fs::read_dir(spool_test_support::dir())
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().to_string())
                    .filter(|name| name.starts_with(&prefix))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if leftover.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        leftover.is_empty(),
        "quota failure must leave no partial spool file, found: {leftover:?}"
    );
    server.abort();
}

#[tokio::test]
async fn spool_ttl_cleanup_removes_expired_files_and_keeps_fresh_ones() {
    let stale_id = format!("spool-ttl-stale-{}", Uuid::new_v4());
    let fresh_id = format!("spool-ttl-fresh-{}", Uuid::new_v4());

    // Create the fresh file first so the creation-triggered sweep cannot remove
    // the stale one before its mtime is aged.
    let (mut fresh_file, fresh_path) = spool_test_support::create_file(&fresh_id).await;
    spool_test_support::write_chunk(&mut fresh_file, &fresh_id, &fresh_path, &[b'f'; 64], None)
        .await
        .unwrap();
    fresh_file.flush().await.unwrap();
    drop(fresh_file);

    let (mut stale_file, stale_path) = spool_test_support::create_file(&stale_id).await;
    spool_test_support::write_chunk(&mut stale_file, &stale_id, &stale_path, &[b's'; 64], None)
        .await
        .unwrap();
    stale_file.flush().await.unwrap();
    drop(stale_file);

    // Age the stale file past the TTL.
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(48 * 60 * 60);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&stale_path)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();

    // Slow clients can still own files whose mtime predates the TTL.
    spool_test_support::cleanup_expired().await;
    assert!(stale_path.exists());
    assert_eq!(spool_test_support::usage_bytes_for_request(&stale_id), 64);

    // Simulate a stream dropping its reservation but failing to unlink.
    crate::upstream::release_response_spool_bytes(&stale_path);
    spool_test_support::cleanup_expired().await;

    assert!(
        !stale_path.exists(),
        "expired spool file must be removed by the TTL sweep"
    );
    assert_eq!(
        spool_test_support::usage_bytes_for_request(&stale_id),
        0,
        "expired spool file must release its quota"
    );
    assert!(
        fresh_path.exists(),
        "a fresh spool file (possibly still being streamed) must not be removed"
    );
    assert_eq!(spool_test_support::usage_bytes_for_request(&fresh_id), 64);

    // Clean up the fresh file through the normal guard path.
    let guard = SpooledResponsePathGuard::new(fresh_path.clone());
    drop(guard);
    for _ in 0..100 {
        if !fresh_path.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(!fresh_path.exists());
    assert_eq!(spool_test_support::usage_bytes_for_request(&fresh_id), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn spool_files_and_directory_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let request_id = format!("spool-perms-{}", Uuid::new_v4());
    let (file, path) = spool_test_support::create_file(&request_id).await;
    let file_mode = tokio::fs::metadata(&path)
        .await
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(file_mode, 0o600, "spool files must be created 0600");
    let dir_mode = tokio::fs::metadata(spool_test_support::dir())
        .await
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700, "spool directory must be 0700");

    drop(file);
    let guard = SpooledResponsePathGuard::new(path.clone());
    drop(guard);
    for _ in 0..100 {
        if !path.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------------------------------------------------------------------------
// StreamingBody capture/truncation unit test
// ---------------------------------------------------------------------------

#[tokio::test]
async fn streaming_body_forwards_everything_and_captures_only_the_prefix() {
    use http_body_util::BodyExt;

    let total = MAX_CAPTURED_BODY_BYTES + 4096;
    let (response, server) = hyper_response_from_body(vec![b'e'; total]).await;
    let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
    let body = crate::streaming::StreamingBody::new(response.into_body(), None, completion_tx);
    let mut body = std::pin::pin!(body);
    let mut forwarded = 0usize;
    while let Some(frame) = body.frame().await {
        let frame = frame.expect("stream frame");
        forwarded += frame.data_ref().map(|data| data.len()).unwrap_or(0);
    }
    let outcome = completion_rx.await.expect("stream completion outcome");
    assert_eq!(forwarded, total, "client must receive the complete body");
    assert!(outcome.completed, "clean EOF must be reported as completed");
    assert!(outcome.error.is_none());
    assert_eq!(
        outcome.body.len(),
        MAX_CAPTURED_BODY_BYTES,
        "capture keeps only the first 20 MiB"
    );
    assert_eq!(outcome.body_size_bytes, total);
    assert!(
        outcome.body_truncated,
        "capture beyond 20 MiB must be marked truncated"
    );
    server.abort();
}

/// Raw chunked SSE upstream whose response head is returned through a hyper
/// client connection, then emits one event and stalls (never terminates the
/// chunked body during the test).
async fn hyper_client_response_to_stalling_sse(
    listener: TcpListener,
) -> (
    hyper::Response<hyper::body::Incoming>,
    tokio::task::JoinHandle<()>,
) {
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let _ = read_http_request_head(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\n\
                  Content-Type: text/event-stream\r\n\
                  Transfer-Encoding: chunked\r\n\
                  Connection: close\r\n\
                  \r\n",
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        write_chunked_frame(&mut stream, b"event: tick\ndata: 0\n\n").await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let request = hyper::Request::builder()
        .uri("/events")
        .header("host", format!("127.0.0.1:{port}"))
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    (response, server)
}

#[tokio::test]
async fn streaming_body_idle_ceiling_errors_mid_stream_with_partial_capture() {
    use http_body_util::BodyExt;

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let (response, server) = hyper_client_response_to_stalling_sse(listener).await;
    let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
    let body = crate::streaming::StreamingBody::new_with_idle_ceiling(
        response.into_body(),
        None,
        completion_tx,
        Duration::from_millis(120),
    );
    let mut body = std::pin::pin!(body);

    let first = body
        .frame()
        .await
        .expect("first frame must arrive")
        .expect("first frame must be data");
    let first_data = first.into_data().expect("event data frame");
    assert_eq!(first_data.as_ref(), b"event: tick\ndata: 0\n\n");

    let started = tokio::time::Instant::now();
    let error = body
        .frame()
        .await
        .expect("silence beyond the idle ceiling must yield an error")
        .expect_err("silence beyond the idle ceiling must error");
    let elapsed = started.elapsed();
    assert!(
        error.contains("response body idle timed out"),
        "unexpected idle error: {error}"
    );
    assert!(
        elapsed >= Duration::from_millis(80) && elapsed < Duration::from_secs(2),
        "idle timeout must fire near the 120ms ceiling, took {elapsed:?}"
    );

    let outcome = completion_rx.await.expect("completion outcome");
    assert!(
        !outcome.completed,
        "an idle timeout is not a clean completion"
    );
    assert_eq!(outcome.error.as_deref(), Some(error.as_str()));
    assert_eq!(outcome.body, b"event: tick\ndata: 0\n\n");
    assert_eq!(outcome.body_size_bytes, b"event: tick\ndata: 0\n\n".len());
    assert!(!outcome.body_truncated);
    server.abort();
}

// The old idle timer lived in `StreamingBody::poll_frame`; a client that kept
// its socket open but stopped reading made hyper stop polling the body, so the
// timer never ran. The independent pump must finish the session, drop the
// upstream connection and report the partial capture even when nobody ever
// polls the downstream body.
#[tokio::test]
async fn idle_timeout_fires_even_when_client_body_is_never_polled() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let (response, server) = hyper_client_response_to_stalling_sse(listener).await;
    let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
    let _body = crate::streaming::StreamingBody::new_with_idle_ceiling(
        response.into_body(),
        None,
        completion_tx,
        Duration::from_millis(150),
    );

    let started = tokio::time::Instant::now();
    let outcome = tokio::time::timeout(Duration::from_secs(2), completion_rx)
        .await
        .expect("idle timeout must not depend on downstream polling")
        .expect("completion outcome");
    assert!(!outcome.completed);
    assert!(
        outcome
            .error
            .as_deref()
            .unwrap_or("")
            .contains("response body idle timed out"),
        "unexpected outcome error: {:?}",
        outcome.error
    );
    assert_eq!(outcome.body, b"event: tick\ndata: 0\n\n");
    assert!(
        started.elapsed() >= Duration::from_millis(100),
        "timeout fired too early: {:?}",
        started.elapsed()
    );
    server.abort();
}

// A client that stops reading while upstream keeps emitting fills the bounded
// pump channel. The pump must terminate on the idle ceiling even though hyper
// is no longer polling the downstream body; otherwise the upstream h1 lease
// and connection permit would stay pinned.
#[tokio::test]
async fn stalled_downstream_channel_times_out_without_body_polling() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        let _ = read_http_request_head(&mut stream).await;
        if stream
            .write_all(
                b"HTTP/1.1 200 OK\r\n\
                  Content-Type: text/event-stream\r\n\
                  Transfer-Encoding: chunked\r\n\
                  Connection: close\r\n\
                  \r\n",
            )
            .await
            .is_err()
        {
            return;
        }
        let payload = [b'x'; 16 * 1024];
        let mut frame = format!("{:x}\r\n", payload.len()).into_bytes();
        frame.extend_from_slice(&payload);
        frame.extend_from_slice(b"\r\n");
        for _ in 0..128 {
            if stream.write_all(&frame).await.is_err() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let request = hyper::Request::builder()
        .uri("/events")
        .header("host", format!("127.0.0.1:{port}"))
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
    let _body = crate::streaming::StreamingBody::new_with_idle_ceiling(
        response.into_body(),
        None,
        completion_tx,
        Duration::from_millis(150),
    );

    let outcome = tokio::time::timeout(Duration::from_secs(3), completion_rx)
        .await
        .expect("stalled downstream must not pin the stream indefinitely")
        .expect("completion outcome");
    assert!(!outcome.completed);
    assert!(
        outcome
            .error
            .as_deref()
            .unwrap_or("")
            .contains("response stream consumer stalled"),
        "unexpected outcome error: {:?}",
        outcome.error
    );
    assert!(outcome.body_size_bytes > 0);
    assert!(outcome.body.len() <= MAX_CAPTURED_BODY_BYTES);
    // Keep the hyper sender alive until the outcome to model a client socket
    // that remains open but never reads the response body.
    drop(sender);
    server.abort();
}

#[tokio::test]
async fn client_disconnect_mid_stream_closes_upstream_and_records_partial_session() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_closed = Arc::new(AtomicBool::new(false));
    let closed_flag = Arc::clone(&upstream_closed);
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let _ = read_http_request_head(&mut stream).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\n\
                  Content-Type: text/event-stream\r\n\
                  Transfer-Encoding: chunked\r\n\
                  Connection: close\r\n\
                  \r\n",
            )
            .await
            .unwrap();
        stream.flush().await.unwrap();
        write_chunked_frame(&mut stream, b"event: tick\ndata: 0\n\n").await;
        // No terminating chunk: wait for the proxy to close/reset the upstream
        // connection after the downstream client disconnects.
        let mut buffer = [0u8; 64];
        loop {
            match tokio::time::timeout(Duration::from_secs(4), stream.read(&mut buffer)).await {
                Ok(Ok(0)) | Ok(Err(_)) => {
                    closed_flag.store(true, Ordering::SeqCst);
                    break;
                }
                Ok(Ok(_)) => continue,
                Err(_) => break,
            }
        }
    });

    let mut proxy = start_loopback_proxy_server(proxy_config(0), no_managers())
        .await
        .expect("start loopback proxy");
    let target = format!("http://127.0.0.1:{upstream_port}/events");
    let mut client = send_raw_proxy_get(proxy.bound_port, &target, "").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    let mut raw = Vec::new();
    let mut buffer = [0u8; 256];
    while !String::from_utf8_lossy(&raw).contains("data: 0") {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "first SSE event did not arrive before deadline; raw: {}",
            String::from_utf8_lossy(&raw)
        );
        match tokio::time::timeout(remaining, client.read(&mut buffer)).await {
            Ok(Ok(0)) => panic!(
                "proxy closed before streaming the first event; raw: {}",
                String::from_utf8_lossy(&raw)
            ),
            Ok(Ok(read)) => raw.extend_from_slice(&buffer[..read]),
            Ok(Err(error)) => panic!("client read failed: {error}"),
            Err(_) => panic!("timed out waiting for the first SSE event"),
        }
    }
    // Simulate the client disconnecting mid-stream (no clean end-of-body).
    drop(client);

    let closed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if upstream_closed.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        closed.is_ok(),
        "client disconnect must close the upstream SSE connection (no leaked h1 lease/driver)"
    );

    let session = next_completed_session(&mut proxy.session_receiver).await;
    let partial = b"event: tick\ndata: 0\n\n";
    assert_eq!(session.summary.status_code, 200);
    assert_eq!(
        session.summary.size_bytes,
        partial.len(),
        "partial capture must reflect the bytes received before disconnect"
    );
    let captured = session
        .response_body
        .as_ref()
        .expect("bytes streamed before disconnect must be captured");
    assert_eq!(
        captured.inline_text().as_deref(),
        Some("event: tick\ndata: 0\n\n")
    );
    let failure = session
        .failure
        .as_ref()
        .expect("a mid-stream client disconnect must be recorded as a failure");
    assert_eq!(failure.origin, "client");
    assert_eq!(failure.kind, "client_closed");

    proxy.server_handle.shutdown().await;
    upstream_task.abort();
}
