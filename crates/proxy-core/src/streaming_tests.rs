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
        if let Some(notify) = first_event_seen {
            if tokio::time::timeout(Duration::from_secs(2), notify.notified())
                .await
                .is_ok()
            {
                if let Some(flag) = &saw_client_early {
                    flag.store(true, Ordering::SeqCst);
                }
            }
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

    // Matching response-stage rewrite → must buffer.
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(rewrite_rule_for_test(
        "rewrite-sse",
        "response",
        "example.com/events",
    ));
    let snapshot = capture_rule_snapshot(&Some(Arc::clone(&rewrite)), &None);
    assert_eq!(
        response_mode_for_request(&request, "default", &snapshot, &None, &None, &None),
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

    // Matching response-stage throttle → must buffer.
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
        ResponseMode::BufferForMutation("response_throttle")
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
async fn sse_with_matching_response_rewrite_stays_buffered_and_is_rewritten() {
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
            "timed out reading buffered SSE response"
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
            Err(_) => panic!("timed out waiting for the buffered SSE response"),
        }
    }
    assert_eq!(
        done_at_first_event,
        Some(true),
        "a matching response rewrite must buffer the full SSE body before forwarding"
    );

    let header_end = find_header_end(&raw).expect("response headers present");
    let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
    assert!(
        head.contains("x-rewritten: 1"),
        "response rewrite must still be applied, head: {head}"
    );
    let body = &raw[header_end..];
    // The buffered path emits a fixed-length body (Full<Bytes>); accept either a
    // plain body or chunked framing depending on what hyper chose.
    let decoded = if head.contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_vec()
    };
    assert_eq!(String::from_utf8(decoded).unwrap(), SSE_BODY);

    let session = next_completed_session(&mut proxy.session_receiver).await;
    assert_eq!(session.summary.status_code, 200);
    assert!(
        session
            .rewrite_traces
            .iter()
            .any(|trace| trace.rule_id == "rewrite-sse-header"),
        "matching rewrite must keep producing its rewrite trace, got {:?}",
        session.rewrite_traces
    );
    assert_eq!(session.summary.size_bytes, SSE_BODY.len());

    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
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
