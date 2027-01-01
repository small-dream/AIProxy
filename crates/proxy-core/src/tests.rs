use super::rules::{
    active_throttle_profile_for_workspace, active_throttle_selection_for_request, apply_map_rules,
    apply_request_rewrite_rules, apply_response_rewrite_rules, ThrottleRuleData,
    ThrottleRuntimeSelection,
};
use super::server::is_ssl_blind_tunnel;
use super::{
    apply_request_resolution, apply_response_resolution, build_raw_http_head, build_request_path,
    build_upstream_headers_from_entries, find_header_end, infer_protocol_metadata,
    override_timeout_for_test, resolve_target_url, send_direct_request, start_proxy_server,
    BreakpointActionKind, BreakpointManager, BreakpointResolution, BreakpointRule, BreakpointStage,
    MapManager, MapRule, ParsedProxyRequest, ProxyBodyReference, ProxyConfig, ProxyHeaderEntry,
    ProxyManagers, ProxyRuntimeConfig, ProxySessionDetail, ProxySessionSummary,
    ProxyTimingBreakdown, RewriteManager, RewriteRule, RewriteRuleMatch, StartedProxyServer,
    ThrottleManager, ThrottleProfileData, TimeoutKind, UpstreamResponse, MAX_CAPTURED_BODY_BYTES,
};
use http::header::{HeaderMap, HeaderValue};
use http::{Method, StatusCode};
use proptest::prelude::*;
use serde_json::json;
use std::{fs, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};
use url::Url;

#[test]
fn validates_a_non_zero_port() {
    let config = ProxyRuntimeConfig {
        port: 8888,
        ssl_enabled: true,
        http2_enabled: None,
        verify_upstream_tls: false,
        tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
        ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
        upstream_proxy: None,
        ssl_proxying: None,
    };

    let actual = config.validate();

    assert_eq!(actual, Ok(()));
}

#[test]
fn rejects_zero_as_a_port() {
    let config = ProxyRuntimeConfig {
        port: 0,
        ssl_enabled: false,
        http2_enabled: None,
        verify_upstream_tls: false,
        tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
        ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
        upstream_proxy: None,
        ssl_proxying: None,
    };

    let actual = config.validate();

    assert_eq!(
        actual,
        Err("proxy port must be greater than zero".to_string())
    );
}

#[test]
fn ssl_blind_hosts_force_blind_tunnel_case_insensitively() {
    let blind_hosts = vec!["api.example.com".to_string()];

    // Host in the blind list → blind even when TLS interception is available.
    assert!(is_ssl_blind_tunnel(true, "API.Example.com", &blind_hosts));
    assert!(is_ssl_blind_tunnel(true, "api.example.com", &blind_hosts));
    // Host not in the list → MITM when TLS is available.
    assert!(!is_ssl_blind_tunnel(true, "api.other.com", &blind_hosts));
    // No TLS manager → always blind, regardless of the list.
    assert!(is_ssl_blind_tunnel(false, "api.example.com", &[]));
}

#[test]
fn finds_the_end_of_the_http_header_block() {
    let actual = find_header_end(b"GET / HTTP/1.1\r\nHost: example.com\r\n\r\nbody");

    assert_eq!(actual, Some(37));
}

#[test]
fn resolves_origin_form_requests_from_the_host_header() {
    let headers = [httparse::Header {
        name: "Host",
        value: b"example.com",
    }];

    let actual = resolve_target_url("/hello", &headers);

    assert_eq!(actual, Ok("http://example.com/hello".to_string()));
}

#[test]
fn keeps_absolute_form_requests_unchanged() {
    let actual = resolve_target_url("http://example.com/hello", &[]);

    assert_eq!(actual, Ok("http://example.com/hello".to_string()));
}

#[test]
fn builds_a_request_path_with_the_query_string() {
    let actual = build_request_path(&Url::parse("http://example.com/hello?lang=en").unwrap());

    assert_eq!(actual, "/hello?lang=en");
}

#[test]
fn infers_protocol_metadata_from_legacy_protocol_and_url() {
    let https = infer_protocol_metadata("https", "https://api.example.com/users");
    assert_eq!(https.scheme, "https");
    assert_eq!(https.http_version, "1.1");
    assert_eq!(https.transport_protocol, "tcp");
    assert_eq!(https.application_protocol, "http");

    let websocket = infer_protocol_metadata("wss", "wss://api.example.com/socket");
    assert_eq!(websocket.scheme, "https");
    assert_eq!(websocket.http_version, "1.1");
    assert_eq!(websocket.transport_protocol, "tcp");
    assert_eq!(websocket.application_protocol, "websocket");

    let h2 = infer_protocol_metadata("h2", "https://api.example.com/users");
    assert_eq!(h2.scheme, "https");
    assert_eq!(h2.http_version, "2");
    assert_eq!(h2.transport_protocol, "tcp");
    assert_eq!(h2.application_protocol, "http");
}

#[test]
fn applies_breakpoint_request_query_edits_to_runtime_request() {
    let mut request = ParsedProxyRequest {
        body: Vec::new(),
        body_size_bytes: 0,
        body_truncated: false,
        client_address: None,
        headers: HeaderMap::new(),
        host: "example.com".to_string(),
        method: Method::GET,
        path: "/hello?lang=en".to_string(),
        protocol: "http".to_string(),
        query_params: vec![ProxyHeaderEntry {
            name: "lang".to_string(),
            value: "en".to_string(),
            is_pseudo: None,
        }],
        raw_request: build_raw_http_head("GET /hello?lang=en HTTP/1.1", &[]),
        request_headers: Vec::new(),
        request_id: "request-1".to_string(),
        url: Url::parse("http://example.com/hello?lang=en").unwrap(),
        tls_cipher_suite: None,
        tls_protocol: None,
    };
    let resolution = BreakpointResolution {
        action: BreakpointActionKind::Forward,
        mock: None,
        modified_request_body_base64: None,
        modified_request_headers: None,
        modified_request_query_params: Some(vec![
            ProxyHeaderEntry {
                name: "lang".to_string(),
                value: "zh".to_string(),
                is_pseudo: None,
            },
            ProxyHeaderEntry {
                name: "debug".to_string(),
                value: "1".to_string(),
                is_pseudo: None,
            },
        ]),
        modified_response_body_base64: None,
        modified_response_headers: None,
        modified_response_status_code: None,
        session_id: "request-1".to_string(),
    };

    apply_request_resolution(&resolution, &mut request);

    assert_eq!(
        request.url.as_str(),
        "http://example.com/hello?lang=zh&debug=1"
    );
    assert_eq!(request.path, "/hello?lang=zh&debug=1");
    assert_eq!(
        request.query_params,
        vec![
            ProxyHeaderEntry {
                name: "lang".to_string(),
                value: "zh".to_string(),
                is_pseudo: None,
            },
            ProxyHeaderEntry {
                name: "debug".to_string(),
                value: "1".to_string(),
                is_pseudo: None,
            },
        ]
    );
    assert!(request
        .raw_request
        .starts_with("GET /hello?lang=zh&debug=1 HTTP/1.1"));
}

#[test]
fn applies_breakpoint_response_status_edits() {
    let mut response = UpstreamResponse {
        body_truncated: false,
        connect_ms: 0,
        dns_ms: 0,
        connection_reused: None,
        connection_wait_ms: None,
        request_send_ms: None,
        response_body: b"{}".to_vec(),
        response_body_size_bytes: 2,
        response_headers: HeaderMap::new(),
        response_read_ms: 0,
        spooled_response_path: None,
        trailers: None,
        status_code: StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };
    response
        .response_headers
        .insert("content-type", HeaderValue::from_static("application/json"));
    let resolution = BreakpointResolution {
        action: BreakpointActionKind::Forward,
        mock: None,
        modified_request_body_base64: None,
        modified_request_headers: None,
        modified_request_query_params: None,
        modified_response_body_base64: None,
        modified_response_headers: None,
        modified_response_status_code: Some(418),
        session_id: "request-1".to_string(),
    };

    apply_response_resolution(&resolution, &mut response);

    assert_eq!(response.status_code, StatusCode::IM_A_TEAPOT);
}

#[test]
fn applies_breakpoint_response_body_edits_as_plain_body() {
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
        status_code: StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };
    response
        .response_headers
        .insert("content-type", HeaderValue::from_static("application/json"));
    response
        .response_headers
        .insert("content-encoding", HeaderValue::from_static("gzip"));
    response
        .response_headers
        .insert("content-md5", HeaderValue::from_static("stale"));
    response
        .response_headers
        .insert("digest", HeaderValue::from_static("sha-256=stale"));
    response
        .response_headers
        .insert("etag", HeaderValue::from_static("\"stale\""));
    let resolution = BreakpointResolution {
        action: BreakpointActionKind::Forward,
        mock: None,
        modified_request_body_base64: None,
        modified_request_headers: None,
        modified_request_query_params: None,
        modified_response_body_base64: Some("eyJlZGl0ZWQiOnRydWV9".to_string()),
        modified_response_headers: None,
        modified_response_status_code: None,
        session_id: "request-1".to_string(),
    };

    apply_response_resolution(&resolution, &mut response);

    assert_eq!(response.response_body, br#"{"edited":true}"#);
    assert_eq!(response.response_body_size_bytes, 15);
    assert!(response.response_headers.contains_key("content-type"));
    assert!(!response.response_headers.contains_key("content-encoding"));
    assert!(!response.response_headers.contains_key("content-md5"));
    assert!(!response.response_headers.contains_key("digest"));
    assert!(!response.response_headers.contains_key("etag"));
}

#[test]
fn serializes_body_references_on_demand() {
    let body = ProxyBodyReference::from_decoded_bytes(
        br#"{"ok":true}"#.to_vec(),
        Some("application/json".to_string()),
        11,
        false,
        true,
        None,
    );

    let actual = serde_json::to_value(&body).unwrap();

    assert_eq!(actual["inlineText"], json!(r#"{"ok":true}"#));
    assert_eq!(actual["encoding"], json!("utf-8"));
    assert_eq!(actual["mimeType"], json!("application/json"));
    assert_eq!(actual["sizeBytes"], json!(11));
    assert_eq!(actual["base64Text"], json!("eyJvayI6dHJ1ZX0="));
}

#[test]
fn serializes_raw_messages_from_heads_and_body_references() {
    let detail = ProxySessionDetail {
        client_address: Some("127.0.0.1:54321".to_string()),
        cookies: Vec::new(),
        failure: None,
        id: "session-1".to_string(),
        query_params: Vec::new(),
        raw_request_head: Some(build_raw_http_head(
            "POST /hello HTTP/1.1",
            &[ProxyHeaderEntry {
                name: "Content-Type".to_string(),
                value: "application/json".to_string(),
                is_pseudo: None,
            }],
        )),
        raw_response_head: Some(build_raw_http_head(
            "HTTP/1.1 200 OK",
            &[ProxyHeaderEntry {
                name: "Content-Type".to_string(),
                value: "application/json".to_string(),
                is_pseudo: None,
            }],
        )),
        request_body: Some(ProxyBodyReference::from_decoded_bytes(
            br#"{"hello":"world"}"#.to_vec(),
            Some("application/json".to_string()),
            17,
            false,
            true,
            None,
        )),
        request_body_state: None,
        request_headers: vec![ProxyHeaderEntry {
            name: "Content-Type".to_string(),
            value: "application/json".to_string(),
            is_pseudo: None,
        }],
        response_body: Some(ProxyBodyReference::from_decoded_bytes(
            br#"{"ok":true}"#.to_vec(),
            Some("application/json".to_string()),
            11,
            false,
            true,
            None,
        )),
        response_body_state: None,
        response_headers: vec![ProxyHeaderEntry {
            name: "Content-Type".to_string(),
            value: "application/json".to_string(),
            is_pseudo: None,
        }],
        map_traces: Vec::new(),
        rewrite_traces: Vec::new(),
        server_ip: None,
        summary: ProxySessionSummary {
            id: "session-1".to_string(),
            method: "POST".to_string(),
            host: "example.com".to_string(),
            path: "/hello".to_string(),
            protocol: "http".to_string(),
            scheme: "http".to_string(),
            http_version: "1.1".to_string(),
            transport_protocol: "tcp".to_string(),
            application_protocol: "http".to_string(),
            started_at: "2026-04-21T00:00:00Z".to_string(),
            finished_at: "2026-04-21T00:00:01Z".to_string(),
            duration_ms: 1,
            size_bytes: 11,
            status_code: 200,
            url: "http://example.com/hello".to_string(),
            response_mime_type: Some("application/json".to_string()),
            failure: None,
        },
        script_traces: Vec::new(),
        throttle_traces: Vec::new(),
        tls_cipher_suite: Some("TLS_AES_128_GCM_SHA256".to_string()),
        tls_protocol: Some("TLSv1.3".to_string()),
        timing: Some(ProxyTimingBreakdown {
            connect_ms: None,
            connection_reused: None,
            connection_wait_ms: None,
            dns_ms: None,
            request_send_ms: None,
            response_read_ms: Some(1),
            tls_ms: None,
            total_ms: Some(1),
            waiting_ms: Some(1),
        }),
        timing_source: None,
        trailers: None,
        h2_stream_id: None,
        via_upstream_proxy: None,
    };

    let actual = serde_json::to_value(&detail).unwrap();

    assert_eq!(
        actual["rawRequest"],
        json!(
            "POST /hello HTTP/1.1\r\nContent-Type: application/json\r\n\r\n{\"hello\":\"world\"}"
        )
    );
    assert_eq!(actual["clientAddress"], json!("127.0.0.1:54321"));
    assert_eq!(actual["tlsProtocol"], json!("TLSv1.3"));
    assert_eq!(actual["tlsCipherSuite"], json!("TLS_AES_128_GCM_SHA256"));
    assert_eq!(
        actual["rawResponse"],
        json!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}")
    );
    assert_eq!(
        actual["requestBody"]["inlineText"],
        json!(r#"{"hello":"world"}"#)
    );
    assert_eq!(
        actual["responseBody"]["inlineText"],
        json!(r#"{"ok":true}"#)
    );
    assert_eq!(actual["timing"]["responseReadMs"], json!(1));
    assert!(actual["timing"].get("response_read_ms").is_none());
}

#[test]
fn applies_request_rewrite_rules_to_the_runtime_request() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-header".to_string(),
        enabled: true,
        name: "Rewrite request".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-debug-mode",
            "operation": "set",
            "target": "request",
            "value": "true"
        }),
    });
    manager.save_rule(RewriteRule {
        id: "rewrite-query".to_string(),
        enabled: true,
        name: "Set query".to_string(),
        note: None,
        priority: 9,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "query".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "operation": "set",
            "paramName": "env",
            "value": "staging"
        }),
    });
    manager.save_rule(RewriteRule {
        id: "rewrite-redirect".to_string(),
        enabled: true,
        name: "Redirect upstream".to_string(),
        note: None,
        priority: 8,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "redirect".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "preservePath": true,
            "preserveQuery": true,
            "targetUrl": "https://staging.example.com"
        }),
    });

    let mut request = build_test_request("http://example.com/api/users?lang=en");

    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .unwrap();

    assert_eq!(
        request.url.as_str(),
        "https://staging.example.com/api/users?lang=en&env=staging"
    );
    assert_eq!(request.protocol, "https");
    assert_eq!(request.host, "staging.example.com");
    assert!(request
        .request_headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case("x-debug-mode") && header.value == "true"));
    assert_eq!(traces.len(), 3);
    assert!(traces.iter().any(|trace| trace.rewrite_type == "redirect"));
}

// R19: the runtime applies same-priority rewrite rules in sequence; 12 rules
// must run in order 0..11 and the last write wins, without the trace list
// being reordered by unpadded string IDs.
#[test]
fn twelve_same_priority_response_rewrites_apply_in_sequence() {
    let manager = RewriteManager::new();
    for index in 0..12 {
        manager.save_rule(RewriteRule {
            id: format!("rewrite-order-{index}"),
            enabled: true,
            name: format!("Rewrite order {index}"),
            note: None,
            priority: 10,
            r#match: RewriteRuleMatch {
                methods: vec!["GET".to_string()],
                stage: "response".to_string(),
                url_pattern: "example.com".to_string(),
                match_type: None,
            },
            rewrite_type: "header".to_string(),
            actions: None,
            workspace_id: "default".to_string(),
            payload: json!({
                "headerName": "x-order",
                "operation": "set",
                "target": "response",
                "value": index.to_string()
            }),
        });
    }

    let request = build_test_request("http://example.com/api/users");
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
        status_code: StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };

    let traces = apply_response_rewrite_rules(
        &Some(Arc::new(manager)),
        "default",
        &request,
        &mut response,
        false,
    )
    .unwrap();

    assert_eq!(
        response
            .response_headers
            .get("x-order")
            .and_then(|value| value.to_str().ok()),
        Some("11")
    );
    assert_eq!(traces.len(), 12);
    assert_eq!(
        traces
            .iter()
            .map(|trace| trace.rule_id.clone())
            .collect::<Vec<_>>(),
        (0..12)
            .map(|index| format!("rewrite-order-{index}"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn host_locked_agent_rules_cannot_match_another_host() {
    let rewrite_manager = Arc::new(RewriteManager::new());
    rewrite_manager.save_rule_with_host_lock(
        RewriteRule {
            id: "agent-rewrite".to_string(),
            enabled: true,
            name: "Agent rewrite".to_string(),
            note: Some("Temporary Agent rule".to_string()),
            priority: 10,
            r#match: RewriteRuleMatch {
                methods: Vec::new(),
                stage: "request".to_string(),
                url_pattern: "*".to_string(),
                match_type: Some("wildcard".to_string()),
            },
            rewrite_type: "header".to_string(),
            actions: None,
            workspace_id: "default".to_string(),
            payload: json!({
                "headerName": "x-agent",
                "operation": "set",
                "target": "request",
                "value": "matched"
            }),
        },
        "api.example.com",
    );

    let mut matching = build_test_request("https://api.example.com/v1/users");
    let traces = apply_request_rewrite_rules(
        &Some(Arc::clone(&rewrite_manager)),
        "default",
        &mut matching,
        false,
    )
    .unwrap();
    assert_eq!(traces.len(), 1);
    assert_eq!(
        header_entry(&matching.request_headers, "x-agent"),
        Some("matched")
    );

    let mut other_host = build_test_request("https://api.example.com.attacker.net/v1/users");
    let traces =
        apply_request_rewrite_rules(&Some(rewrite_manager), "default", &mut other_host, false)
            .unwrap();
    assert!(traces.is_empty());
    assert!(header_entry(&other_host.request_headers, "x-agent").is_none());

    let map_manager = Arc::new(MapManager::new());
    map_manager.save_rule_with_host_lock(
        MapRule {
            id: "agent-map".to_string(),
            enabled: true,
            mode: "remote".to_string(),
            name: "Agent map".to_string(),
            note: Some("Temporary Agent rule".to_string()),
            preserve_path: true,
            preserve_query: true,
            priority: 10,
            source_pattern: "*".to_string(),
            target_value: "https://api.example.com/mapped".to_string(),
            match_type: Some("wildcard".to_string()),
            workspace_id: "default".to_string(),
        },
        "api.example.com",
    );

    let mut matching = build_test_request("https://api.example.com/v1/users");
    let (_, traces) =
        apply_map_rules(&Some(Arc::clone(&map_manager)), "default", &mut matching).unwrap();
    assert_eq!(traces.len(), 1);
    assert_eq!(
        matching.url.as_str(),
        "https://api.example.com/mapped/v1/users"
    );

    let mut other_host = build_test_request("https://api.example.com.attacker.net/v1/users");
    let (_, traces) = apply_map_rules(&Some(map_manager), "default", &mut other_host).unwrap();
    assert!(traces.is_empty());
    assert_eq!(
        other_host.url.as_str(),
        "https://api.example.com.attacker.net/v1/users"
    );
}

#[test]
fn applies_request_body_rewrite_as_plain_body() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-request-body".to_string(),
        enabled: true,
        name: "Rewrite request body".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "target": "request",
            "text": "{\"edited\":true}"
        }),
    });

    let mut request = build_test_request("http://example.com/api/users");
    request.body = b"original".to_vec();
    request.request_headers.push(ProxyHeaderEntry {
        name: "Content-Encoding".to_string(),
        value: "gzip".to_string(),
        is_pseudo: None,
    });
    request.request_headers.push(ProxyHeaderEntry {
        name: "Content-MD5".to_string(),
        value: "stale".to_string(),
        is_pseudo: None,
    });
    request.request_headers.push(ProxyHeaderEntry {
        name: "Digest".to_string(),
        value: "sha-256=stale".to_string(),
        is_pseudo: None,
    });
    request.request_headers.push(ProxyHeaderEntry {
        name: "ETag".to_string(),
        value: "\"stale\"".to_string(),
        is_pseudo: None,
    });
    request.headers = build_upstream_headers_from_entries(&request.request_headers).unwrap();

    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .unwrap();

    assert_eq!(request.body, br#"{"edited":true}"#);
    assert_eq!(
        header_entry(&request.request_headers, "content-type"),
        Some("application/json")
    );
    assert_eq!(
        header_entry(&request.request_headers, "content-encoding"),
        None
    );
    assert_eq!(header_entry(&request.request_headers, "content-md5"), None);
    assert_eq!(header_entry(&request.request_headers, "digest"), None);
    assert_eq!(header_entry(&request.request_headers, "etag"), None);
    assert!(!request.headers.contains_key("content-encoding"));
    assert_eq!(traces.len(), 1);
}

#[test]
fn multi_action_rewrite_rule_runs_actions_in_order() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-multi".to_string(),
        enabled: true,
        name: "Header + query".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: Some(vec![
            json!({
                "rewriteType": "header",
                "payload": {
                    "headerName": "x-multi",
                    "operation": "set",
                    "target": "request",
                    "value": "1"
                }
            }),
            json!({
                "rewriteType": "query",
                "payload": {
                    "operation": "set",
                    "paramName": "from",
                    "value": "rule"
                }
            }),
        ]),
        workspace_id: "default".to_string(),
        payload: json!({}),
    });

    let mut request = build_test_request("http://example.com/api/users");
    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .unwrap();

    assert!(request
        .request_headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case("x-multi") && header.value == "1"));
    assert_eq!(request.url.query(), Some("from=rule"));
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].rewrite_type, "header");
    assert_eq!(traces[0].outcome, "success");
    let kinds: Vec<&str> = traces[0]
        .entries
        .iter()
        .map(|entry| entry.kind.as_str())
        .collect();
    assert_eq!(kinds, vec!["header", "query"]);
    assert_eq!(traces[0].entries[0].sequence, 0);
    assert_eq!(traces[0].entries[1].sequence, 1);
}

#[test]
fn multi_action_rule_continues_after_a_failing_action() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-partial".to_string(),
        enabled: true,
        name: "Header + broken redirect".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: Some(vec![
            json!({
                "rewriteType": "header",
                "payload": {
                    "headerName": "x-kept",
                    "operation": "set",
                    "target": "request",
                    "value": "yes"
                }
            }),
            json!({
                "rewriteType": "redirect",
                "payload": {
                    "preservePath": true,
                    "preserveQuery": true,
                    "targetUrl": "not a url"
                }
            }),
        ]),
        workspace_id: "default".to_string(),
        payload: json!({}),
    });

    let mut request = build_test_request("http://example.com/api/users");
    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .unwrap();

    // The successful header action is kept and the rule still reports success.
    assert!(request
        .request_headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case("x-kept") && header.value == "yes"));
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].outcome, "success");
    let kinds: Vec<&str> = traces[0]
        .entries
        .iter()
        .map(|entry| entry.kind.as_str())
        .collect();
    assert_eq!(kinds, vec!["header", "error"]);
    assert!(traces[0].entries.iter().any(|entry| entry.kind == "error"
        && entry
            .message
            .as_deref()
            .is_some_and(|message| message.contains("invalid target URL"))));
}

#[test]
fn applies_response_body_rewrite_as_plain_body() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-response-body".to_string(),
        enabled: true,
        name: "Rewrite response body".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "target": "response",
            "text": "{\"edited\":true}"
        }),
    });

    let request = build_test_request("http://example.com/api/users");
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
        status_code: StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };
    response
        .response_headers
        .insert("content-type", HeaderValue::from_static("text/plain"));
    response
        .response_headers
        .insert("content-encoding", HeaderValue::from_static("gzip"));
    response
        .response_headers
        .insert("content-md5", HeaderValue::from_static("stale"));
    response
        .response_headers
        .insert("digest", HeaderValue::from_static("sha-256=stale"));
    response
        .response_headers
        .insert("etag", HeaderValue::from_static("\"stale\""));

    let traces = apply_response_rewrite_rules(
        &Some(Arc::new(manager)),
        "default",
        &request,
        &mut response,
        false,
    )
    .unwrap();

    assert_eq!(response.response_body, br#"{"edited":true}"#);
    assert_eq!(response.response_body_size_bytes, 15);
    assert_eq!(
        response
            .response_headers
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    assert!(!response.response_headers.contains_key("content-encoding"));
    assert!(!response.response_headers.contains_key("content-md5"));
    assert!(!response.response_headers.contains_key("digest"));
    assert!(!response.response_headers.contains_key("etag"));
    assert_eq!(traces.len(), 1);
}

// M3: a body-rewrite rule that matches but does NOT actually change the body
// must preserve content-encoding/etag/content-md5/digest. Previously the rule
// unconditionally stripped these headers even when the body was unchanged,
// corrupting integrity for clients that validate them (the script path was
// hardened against this; the rewrite path was not).
#[test]
fn m3_response_body_rewrite_noop_preserves_integrity_headers() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-response-body-noop".to_string(),
        enabled: true,
        name: "Rewrite response body noop".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        // The replace text equals the existing body → no-op.
        payload: json!({
            "contentType": "application/json",
            "target": "response",
            "text": "{\"unchanged\":true}"
        }),
    });

    let request = build_test_request("http://example.com/api/users");
    let mut response = UpstreamResponse {
        body_truncated: false,
        connect_ms: 0,
        dns_ms: 0,
        connection_reused: None,
        connection_wait_ms: None,
        request_send_ms: None,
        response_body: br#"{"unchanged":true}"#.to_vec(),
        response_body_size_bytes: 18,
        response_headers: HeaderMap::new(),
        response_read_ms: 0,
        spooled_response_path: None,
        trailers: None,
        status_code: StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };
    response
        .response_headers
        .insert("content-type", HeaderValue::from_static("application/json"));
    response
        .response_headers
        .insert("content-encoding", HeaderValue::from_static("gzip"));
    response
        .response_headers
        .insert("etag", HeaderValue::from_static("\"abc\""));

    apply_response_rewrite_rules(
        &Some(Arc::new(manager)),
        "default",
        &request,
        &mut response,
        false,
    )
    .unwrap();

    // Body unchanged.
    assert_eq!(response.response_body, br#"{"unchanged":true}"#);
    // Integrity headers preserved because the body was not mutated.
    assert_eq!(
        response
            .response_headers
            .get("content-encoding")
            .and_then(|v| v.to_str().ok()),
        Some("gzip"),
        "content-encoding must be preserved when body is unchanged (M3)"
    );
    assert!(
        response.response_headers.contains_key("etag"),
        "etag must be preserved when body is unchanged (M3)"
    );
}

#[test]
fn applies_request_body_rewrite_to_json_fields() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-request-body-fields".to_string(),
        enabled: true,
        name: "Rewrite request body fields".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "fields": [
                { "operation": "set", "path": "user.name", "value": "Jane", "valueType": "string" },
                { "operation": "set", "path": "user.enabled", "value": "true", "valueType": "boolean" },
                { "operation": "remove", "path": "debug" }
            ],
            "mode": "fields",
            "target": "request",
            "text": ""
        }),
    });

    let mut request = build_test_request("http://example.com/api/users");
    request.method = Method::POST;
    request.body = br#"{"user":{"name":"Jake"},"debug":true}"#.to_vec();
    request.request_headers.push(ProxyHeaderEntry {
        name: "Content-Encoding".to_string(),
        value: "gzip".to_string(),
        is_pseudo: None,
    });
    request.headers = build_upstream_headers_from_entries(&request.request_headers).unwrap();

    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .unwrap();
    let rewritten: serde_json::Value = serde_json::from_slice(&request.body).unwrap();

    assert_eq!(
        rewritten,
        json!({ "user": { "name": "Jane", "enabled": true } })
    );
    assert_eq!(
        header_entry(&request.request_headers, "content-type"),
        Some("application/json")
    );
    assert_eq!(
        header_entry(&request.request_headers, "content-encoding"),
        None
    );
    assert_eq!(traces[0].entries.len(), 3);
    assert_eq!(traces[0].entries[0].kind, "body-field");
}

// H4 regression: a single failing rewrite rule must be isolated — it records an
// error trace and the cascade continues with the remaining rules instead of
// aborting the request.
#[test]
fn isolates_a_failing_request_rewrite_rule_and_continues_cascade() {
    let manager = RewriteManager::new();
    // Rule 1 (highest priority, runs first): a header rewrite that always works.
    manager.save_rule(RewriteRule {
        id: "rewrite-header-ok".to_string(),
        enabled: true,
        name: "Header OK".to_string(),
        note: None,
        priority: 30,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-first",
            "operation": "set",
            "target": "request",
            "value": "applied"
        }),
    });
    // Rule 2: body fields rewrite against a non-JSON body — must fail isolated.
    manager.save_rule(RewriteRule {
        id: "rewrite-body-bad".to_string(),
        enabled: true,
        name: "Body bad".to_string(),
        note: None,
        priority: 20,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "fields": [
                { "operation": "set", "path": "user.name", "value": "Jane", "valueType": "string" }
            ],
            "mode": "fields",
            "target": "request",
            "text": ""
        }),
    });
    // Rule 3: another header rewrite — must still run after rule 2 fails.
    manager.save_rule(RewriteRule {
        id: "rewrite-header-after".to_string(),
        enabled: true,
        name: "Header after".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-third",
            "operation": "set",
            "target": "request",
            "value": "applied"
        }),
    });

    let mut request = build_test_request("http://example.com/api/users");
    request.method = Method::POST;
    request.body = b"plain-text-not-json".to_vec();
    request.headers = build_upstream_headers_from_entries(&request.request_headers).unwrap();

    // The whole cascade returns Ok — no rule aborts the request.
    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .expect("per-rule failures must not abort the request");

    // All three rules produced a trace.
    assert_eq!(traces.len(), 3);
    // Rule 2 failed in isolation with an error outcome.
    let bad_trace = traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-body-bad")
        .expect("failed rule still emits a trace");
    assert_eq!(bad_trace.outcome, "error");
    // Rule 1 (first) and rule 3 (third) succeeded.
    assert_eq!(
        traces
            .iter()
            .find(|trace| trace.rule_id == "rewrite-header-ok")
            .unwrap()
            .outcome,
        "success"
    );
    assert_eq!(
        traces
            .iter()
            .find(|trace| trace.rule_id == "rewrite-header-after")
            .unwrap()
            .outcome,
        "success"
    );
    // The third rule's mutation is observable — the cascade kept going.
    assert_eq!(
        header_entry(&request.request_headers, "x-first"),
        Some("applied")
    );
    assert_eq!(
        header_entry(&request.request_headers, "x-third"),
        Some("applied")
    );
}

// R6-3 regression: a rewrite rule that applies successfully but whose mutation
// makes `rebuild_request_runtime_state` fail (here: an illegal header NAME that
// `HeaderName::from_bytes` rejects during rebuild) must be downgraded to a
// per-rule error trace, NOT abort the whole request. Before the fix the `?` on
// the rebuild propagated all the way up and closed the connection with no
// response and no session.
#[test]
fn rebuild_failure_on_request_rewrite_does_not_abort_request() {
    let manager = RewriteManager::new();
    // Rule 1 (runs first): a normal header rewrite that succeeds and rebuilds.
    manager.save_rule(RewriteRule {
        id: "rewrite-header-ok".to_string(),
        enabled: true,
        name: "Header OK".to_string(),
        note: None,
        priority: 30,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-first",
            "operation": "set",
            "target": "request",
            "value": "applied"
        }),
    });
    // Rule 2: a header rewrite with an ILLEGAL header name. `set_header_entry`
    // stores it verbatim (no validation), so `apply_one_request_rule` returns
    // Ok("success"); the failure surfaces only when `rebuild_request_runtime_state`
    // calls `HeaderName::from_bytes("bad header")` (space is not a valid token char).
    manager.save_rule(RewriteRule {
        id: "rewrite-header-bad-name".to_string(),
        enabled: true,
        name: "Header bad name".to_string(),
        note: None,
        priority: 20,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "bad header",
            "operation": "set",
            "target": "request",
            "value": "oops"
        }),
    });
    // Rule 3: a normal header rewrite that must still run after rule 2's rebuild
    // failure — proving the cascade was not aborted.
    manager.save_rule(RewriteRule {
        id: "rewrite-header-after".to_string(),
        enabled: true,
        name: "Header after".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-third",
            "operation": "set",
            "target": "request",
            "value": "applied"
        }),
    });

    let mut request = build_test_request("http://example.com/api/users");
    request.method = Method::POST;
    request.headers = build_upstream_headers_from_entries(&request.request_headers).unwrap();

    // The whole cascade returns Ok — the rebuild failure did NOT abort the request.
    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .expect("a rebuild failure must not abort the request");

    // All three rules produced a trace — the cascade ran to completion.
    assert_eq!(traces.len(), 3);
    // Rule 1 (before the bad rule) succeeded and rebuilt cleanly.
    assert_eq!(
        traces
            .iter()
            .find(|trace| trace.rule_id == "rewrite-header-ok")
            .unwrap()
            .outcome,
        "success"
    );
    // Rule 2 was downgraded to an error outcome (rebuild failure), not success,
    // and — critically — did not propagate as Err.
    let bad_trace = traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-header-bad-name")
        .expect("rebuild-failing rule still emits a trace");
    assert_eq!(bad_trace.outcome, "error");
    // Rule 3 still RAN (it has a trace). Its own rebuild also errors because the
    // illegal header name written by rule 2 is still present in request_headers,
    // but the point of R6-3 is that this is a per-rule error, not a request-wide
    // abort: the cascade kept going and the mutation below is still applied.
    let after_trace = traces
        .iter()
        .find(|trace| trace.rule_id == "rewrite-header-after")
        .expect("rule after the failing one still runs");
    assert_eq!(after_trace.outcome, "error");
    // Rule 3's mutation is observable in request_headers — proving the request
    // was not dropped and the cascade continued past the rebuild failure.
    assert_eq!(
        header_entry(&request.request_headers, "x-third"),
        Some("applied")
    );
}

// H4 regression (response stage): same isolation for response rewrite rules.
#[test]
fn isolates_a_failing_response_rewrite_rule_and_continues_cascade() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "response-header-ok".to_string(),
        enabled: true,
        name: "Header OK".to_string(),
        note: None,
        priority: 30,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-first",
            "operation": "set",
            "target": "response",
            "value": "applied"
        }),
    });
    manager.save_rule(RewriteRule {
        id: "response-body-bad".to_string(),
        enabled: true,
        name: "Body bad".to_string(),
        note: None,
        priority: 20,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "fields": [
                { "operation": "set", "path": "user.name", "value": "Jane", "valueType": "string" }
            ],
            "mode": "fields",
            "target": "response",
            "text": ""
        }),
    });
    manager.save_rule(RewriteRule {
        id: "response-header-after".to_string(),
        enabled: true,
        name: "Header after".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-third",
            "operation": "set",
            "target": "response",
            "value": "applied"
        }),
    });

    let request = build_test_request("http://example.com/api/users");
    let mut response = UpstreamResponse {
        body_truncated: false,
        connect_ms: 0,
        dns_ms: 0,
        connection_reused: None,
        connection_wait_ms: None,
        request_send_ms: None,
        response_body: b"plain-text-not-json".to_vec(),
        response_body_size_bytes: 20,
        response_headers: HeaderMap::new(),
        response_read_ms: 0,
        spooled_response_path: None,
        trailers: None,
        status_code: StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };

    let traces = apply_response_rewrite_rules(
        &Some(Arc::new(manager)),
        "default",
        &request,
        &mut response,
        false,
    )
    .expect("per-rule failures must not abort the response");

    assert_eq!(traces.len(), 3);
    assert_eq!(
        traces
            .iter()
            .find(|trace| trace.rule_id == "response-body-bad")
            .unwrap()
            .outcome,
        "error"
    );
    assert_eq!(
        traces
            .iter()
            .find(|trace| trace.rule_id == "response-header-after")
            .unwrap()
            .outcome,
        "success"
    );
    assert_eq!(
        response
            .response_headers
            .get("x-third")
            .and_then(|value| value.to_str().ok()),
        Some("applied")
    );
}

// H4 regression companion: a rule that does not apply to the current stage must
// keep outcome="skipped" (the inspector maps it to an info chip distinct from a
// real mutation's success chip). A target-mismatch rule must NOT collapse to
// "success".
#[test]
fn rewrite_rule_skipped_for_target_mismatch_keeps_skipped_outcome() {
    let manager = RewriteManager::new();
    // A response-targeted body rule applied at the request stage: target
    // mismatch → the rule is skipped, not applied.
    manager.save_rule(RewriteRule {
        id: "rewrite-response-body-at-request".to_string(),
        enabled: true,
        name: "Response body at request".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "target": "response",
            "text": "{\"rewritten\":true}"
        }),
    });

    let mut request = build_test_request("http://example.com/api/users");

    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .unwrap();

    assert_eq!(traces.len(), 1);
    assert_eq!(
        traces[0].outcome, "skipped",
        "target-mismatch rule must be skipped, not success"
    );
    // The body was NOT rewritten.
    assert!(request.body.is_empty());
}

// HTTP/2 body rewrite is supported: request body rules apply and mutate the
// upstream body now that h2 is no longer skipped.
#[test]
fn rewrite_rule_body_rewrite_over_http2_applies_request_and_response_bodies() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-request-body-h2".to_string(),
        enabled: true,
        name: "Request body over h2".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "target": "request",
            "text": "{\"rewritten\":true}"
        }),
    });
    manager.save_rule(RewriteRule {
        id: "rewrite-response-body-h2".to_string(),
        enabled: true,
        name: "Response body fields over h2".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "response".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "fields": [
                { "operation": "set", "path": "$.showOffer", "value": "true", "valueType": "json" }
            ],
            "mode": "fields",
            "target": "response",
            "text": ""
        }),
    });

    let mut request = build_test_request("http://example.com/api/users");
    request.method = Method::POST;
    request.body = br#"{"original":true}"#.to_vec();
    request.body_size_bytes = request.body.len();
    request.request_headers.push(ProxyHeaderEntry {
        name: "content-length".to_string(),
        value: "17".to_string(),
        is_pseudo: None,
    });
    request.headers = build_upstream_headers_from_entries(&request.request_headers).unwrap();

    // is_http2 = true → request body rewrite applies.
    let manager = Some(Arc::new(manager));
    let traces = apply_request_rewrite_rules(&manager, "default", &mut request, true).unwrap();

    assert_eq!(traces.len(), 1);
    assert_eq!(
        traces[0].outcome, "success",
        "HTTP/2 request body rewrite must succeed"
    );
    assert_eq!(request.body, br#"{"rewritten":true}"#);
    assert_eq!(request.body_size_bytes, request.body.len());
    assert!(
        !request
            .request_headers
            .iter()
            .any(|entry| entry.name.eq_ignore_ascii_case("content-length")),
        "stale content-length must be removed after body rewrite"
    );

    let mut response = UpstreamResponse {
        body_truncated: false,
        connect_ms: 0,
        dns_ms: 0,
        connection_reused: None,
        connection_wait_ms: None,
        request_send_ms: None,
        response_body: br#"{"showOffer":false}"#.to_vec(),
        response_body_size_bytes: 20,
        response_headers: HeaderMap::new(),
        response_read_ms: 0,
        spooled_response_path: None,
        trailers: None,
        status_code: StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };
    response
        .response_headers
        .insert("content-type", HeaderValue::from_static("application/json"));
    response
        .response_headers
        .insert("content-length", HeaderValue::from_static("20"));

    let response_traces =
        apply_response_rewrite_rules(&manager, "default", &request, &mut response, true).unwrap();

    assert_eq!(response_traces.len(), 1);
    assert_eq!(
        response_traces[0].outcome, "success",
        "HTTP/2 response body field rewrite must succeed"
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&response.response_body).unwrap()["showOffer"],
        json!(true)
    );
    assert!(
        response.response_headers.get("content-length").is_none(),
        "stale content-length must be removed after response body rewrite"
    );
}

#[test]
fn applies_response_body_rewrite_to_json_array_fields() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-response-body-fields".to_string(),
        enabled: true,
        name: "Rewrite response body fields".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "response".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "fields": [
                { "operation": "set", "path": "$.items[0].name", "value": "\"mocked\"", "valueType": "json" },
                { "operation": "set", "path": "items[1].count", "value": "9", "valueType": "number" }
            ],
            "mode": "fields",
            "target": "response",
            "text": ""
        }),
    });

    let request = build_test_request("http://example.com/api/users");
    let mut response = UpstreamResponse {
        body_truncated: false,
        connect_ms: 0,
        dns_ms: 0,
        connection_reused: None,
        connection_wait_ms: None,
        request_send_ms: None,
        response_body: br#"{"items":[{"name":"original"},{"count":1}]}"#.to_vec(),
        response_body_size_bytes: 41,
        response_headers: HeaderMap::new(),
        response_read_ms: 0,
        spooled_response_path: None,
        trailers: None,
        status_code: StatusCode::OK,
        tls_ms: None,
        waiting_ms: 0,
        via_upstream_proxy: None,
    };

    let traces = apply_response_rewrite_rules(
        &Some(Arc::new(manager)),
        "default",
        &request,
        &mut response,
        false,
    )
    .unwrap();
    let rewritten: serde_json::Value = serde_json::from_slice(&response.response_body).unwrap();

    assert_eq!(
        rewritten,
        json!({ "items": [{ "name": "mocked" }, { "count": 9.0 }] })
    );
    assert_eq!(
        response.response_body_size_bytes,
        response.response_body.len()
    );
    assert_eq!(
        response
            .response_headers
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/json")
    );
    assert_eq!(traces[0].entries.len(), 2);
}

// H5 regression: setting a nested field whose parent is an existing scalar must
// fail instead of silently destroying the scalar. Previously `set $.a.b` on
// `{"a":5}` would replace `5` with `{}` and insert `b`, losing data.
#[test]
fn body_field_rewrite_refuses_to_destroy_existing_scalar() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-nested-under-scalar".to_string(),
        enabled: true,
        name: "Rewrite nested under scalar".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "fields": [
                { "operation": "set", "path": "a.b", "value": "kept", "valueType": "string" }
            ],
            "mode": "fields",
            "target": "request",
            "text": ""
        }),
    });

    let mut request = build_test_request("http://example.com/api/users");
    request.method = Method::POST;
    request.body = br#"{"a":5}"#.to_vec();
    request.headers = build_upstream_headers_from_entries(&request.request_headers).unwrap();

    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .expect("scalar parent must fail the rule, not the request");

    // H4 isolation: the rule is recorded as an error, not a request abort.
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].outcome, "error");
    // The original body is untouched — the scalar was NOT destroyed.
    assert_eq!(request.body, br#"{"a":5}"#);
}

// H5: setting a nested field under an explicit `null` parent auto-creates the
// object (the only case where auto-creation is safe and intended).
#[test]
fn body_field_rewrite_auto_creates_under_null_parent() {
    let manager = RewriteManager::new();
    manager.save_rule(RewriteRule {
        id: "rewrite-nested-under-null".to_string(),
        enabled: true,
        name: "Rewrite nested under null".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "application/json",
            "fields": [
                { "operation": "set", "path": "a.b", "value": "kept", "valueType": "string" }
            ],
            "mode": "fields",
            "target": "request",
            "text": ""
        }),
    });

    let mut request = build_test_request("http://example.com/api/users");
    request.method = Method::POST;
    request.body = br#"{"a":null}"#.to_vec();
    request.headers = build_upstream_headers_from_entries(&request.request_headers).unwrap();

    let traces =
        apply_request_rewrite_rules(&Some(Arc::new(manager)), "default", &mut request, false)
            .unwrap();
    let rewritten: serde_json::Value = serde_json::from_slice(&request.body).unwrap();

    assert_eq!(traces[0].outcome, "success");
    assert_eq!(rewritten, json!({ "a": { "b": "kept" } }));
}

#[test]
fn rewrite_rule_respects_match_type_exact() {
    let manager = Arc::new(RewriteManager::new());
    manager.save_rule(RewriteRule {
        id: "exact-rule".to_string(),
        enabled: true,
        name: "Exact match".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: "https://api.example.com/v1/users".to_string(),
            match_type: Some("exact".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"1"}),
    });

    // exact URL should match
    let mut request = build_test_request("https://api.example.com/v1/users");
    let traces =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request, false)
            .unwrap();
    assert_eq!(traces.len(), 1);

    // different path should NOT match
    let mut request2 = build_test_request("https://api.example.com/v1/other");
    let traces2 =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request2, false)
            .unwrap();
    assert!(traces2.is_empty());
}

#[test]
fn rewrite_rule_respects_match_type_regex() {
    let manager = Arc::new(RewriteManager::new());
    manager.save_rule(RewriteRule {
        id: "regex-rule".to_string(),
        enabled: true,
        name: "Regex match".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: r"https://api\.example\.com/v1/users\?env=staging".to_string(),
            match_type: Some("regex".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"1"}),
    });

    let mut request = build_test_request("https://api.example.com/v1/users?env=staging&lang=en");
    let traces =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request, false)
            .unwrap();
    assert_eq!(traces.len(), 1);

    let mut request2 = build_test_request("https://api.example.com/v1/users?env=prod");
    let traces2 =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request2, false)
            .unwrap();
    assert!(traces2.is_empty());
}

#[test]
fn invalid_regex_rule_is_skipped_gracefully() {
    let manager = Arc::new(RewriteManager::new());
    // Save a rule with an invalid regex pattern — it should not panic,
    // and should simply be skipped during matching.
    manager.save_rule(RewriteRule {
        id: "bad-regex".to_string(),
        enabled: true,
        name: "Bad regex".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: "[invalid(regex".to_string(),
            match_type: Some("regex".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"1"}),
    });

    let mut request = build_test_request("https://example.com/anything");
    let traces =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request, false)
            .unwrap();
    // Invalid regex rule should be skipped, not crash.
    assert!(traces.is_empty());
}

#[test]
fn compiled_regex_refreshes_after_rule_update() {
    let manager = Arc::new(RewriteManager::new());
    // Initially save a rule matching "staging"
    manager.save_rule(RewriteRule {
        id: "refresh-test".to_string(),
        enabled: true,
        name: "Refresh test".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: r"staging".to_string(),
            match_type: Some("regex".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"1"}),
    });

    let mut request1 = build_test_request("https://staging.example.com/api");
    let traces1 =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request1, false)
            .unwrap();
    assert_eq!(traces1.len(), 1, "should match 'staging' pattern");

    // Update the same rule to match "production" instead
    manager.save_rule(RewriteRule {
        id: "refresh-test".to_string(),
        enabled: true,
        name: "Refresh test".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: r"production".to_string(),
            match_type: Some("regex".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"2"}),
    });

    // Old URL should no longer match
    let mut request2 = build_test_request("https://staging.example.com/api");
    let traces2 =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request2, false)
            .unwrap();
    assert!(
        traces2.is_empty(),
        "old pattern should not match after update"
    );

    // New URL should match
    let mut request3 = build_test_request("https://production.example.com/api");
    let traces3 =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request3, false)
            .unwrap();
    assert_eq!(traces3.len(), 1, "new pattern should match after update");
}

#[test]
fn non_regex_match_types_do_not_compile_regex() {
    let manager = Arc::new(RewriteManager::new());
    // Save a rule with match_type "contains" (not "regex")
    manager.save_rule(RewriteRule {
        id: "contains-rule".to_string(),
        enabled: true,
        name: "Contains test".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: "example.com".to_string(),
            match_type: Some("contains".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"1"}),
    });

    // Save another with match_type "exact"
    manager.save_rule(RewriteRule {
        id: "exact-rule".to_string(),
        enabled: true,
        name: "Exact test".to_string(),
        note: None,
        priority: 5,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: "https://exact.example.com/path".to_string(),
            match_type: Some("exact".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"2"}),
    });

    // Verify compiled_rules has None for compiled_match on non-regex rules
    let compiled = manager.compiled_rules();
    assert!(
        compiled.iter().all(|cr| cr.compiled_match.is_none()),
        "non-regex rules should have no compiled regex"
    );

    // But the rules should still match correctly via pattern_matches fallback
    let mut request = build_test_request("https://exact.example.com/path");
    let traces =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request, false)
            .unwrap();
    assert!(
        !traces.is_empty(),
        "contains and exact rules should still match"
    );
}

// M10: `compiled_rules()` must hand out a shared snapshot rather than deep-
// cloning every rule under the lock on each call. Two consecutive reads
// without an intervening mutation return the SAME `Arc` (refcount bump only),
// and a regex rule's compiled regex is shared (same `Arc<Regex>` pointer).
#[test]
fn compiled_rules_snapshot_is_shared_until_mutation() {
    use std::sync::Arc as StdArc;

    let manager = StdArc::new(RewriteManager::new());
    manager.save_rule(RewriteRule {
        id: "regex-rule".to_string(),
        enabled: true,
        name: "Regex test".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: r"example\.com/.*".to_string(),
            match_type: Some("regex".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"1"}),
    });

    let snap_a = manager.compiled_rules();
    let snap_b = manager.compiled_rules();
    // Same Arc pointer — no rebuild between identical reads.
    assert!(
        StdArc::ptr_eq(&snap_a, &snap_b),
        "compiled_rules() should share the snapshot Arc until a mutation"
    );

    // The compiled regex inside the rule is shared too (Arc<Regex>), so the
    // regex is never recompiled or deep-cloned when the snapshot is read.
    let re_a = snap_a
        .iter()
        .find(|cr| cr.rule.id == "regex-rule")
        .and_then(|cr| cr.compiled_match.as_ref())
        .expect("regex rule has a compiled regex");
    let re_b = snap_b
        .iter()
        .find(|cr| cr.rule.id == "regex-rule")
        .and_then(|cr| cr.compiled_match.as_ref())
        .expect("regex rule has a compiled regex");
    assert!(
        StdArc::ptr_eq(re_a, re_b),
        "compiled regex should be shared (Arc<Regex>) across snapshot reads"
    );

    // A mutation rebuilds the snapshot, so the next read yields a new Arc.
    manager.delete_rule("regex-rule");
    let snap_c = manager.compiled_rules();
    assert!(
        !StdArc::ptr_eq(&snap_a, &snap_c),
        "snapshot must be rebuilt after a mutation"
    );
}

// M10 follow-up: editing an existing rule must preserve its position in the
// snapshot (and therefore in `list_rules()`), since UI lists are keyed on
// manager order. The filter+push rebuild regressed this; in-place replace
// restores the original semantics.
#[test]
fn save_rule_preserves_position_of_existing_rule() {
    let manager = Arc::new(RewriteManager::new());
    for i in 0..3 {
        manager.save_rule(RewriteRule {
            id: format!("rule-{i}"),
            enabled: true,
            name: format!("Rule {i}"),
            note: None,
            priority: 10,
            r#match: RewriteRuleMatch {
                methods: vec![],
                stage: "request".to_string(),
                url_pattern: "example.com".to_string(),
                match_type: Some("contains".to_string()),
            },
            rewrite_type: "header".to_string(),
            actions: None,
            workspace_id: "default".to_string(),
            payload: json!({"headerName":"x","operation":"set","target":"request","value":"1"}),
        });
    }
    // Edit rule-1 in place.
    let mut edited = manager
        .list_rules()
        .into_iter()
        .find(|r| r.id == "rule-1")
        .unwrap();
    edited.name = "Rule 1 edited".to_string();
    manager.save_rule(edited);

    let order: Vec<String> = manager.list_rules().into_iter().map(|r| r.id).collect();
    assert_eq!(
        order,
        vec!["rule-0", "rule-1", "rule-2"],
        "editing a rule must preserve its position; got {order:?}"
    );
}

#[test]
fn rewrite_rule_respects_match_type_wildcard() {
    let manager = Arc::new(RewriteManager::new());
    manager.save_rule(RewriteRule {
        id: "wildcard-rule".to_string(),
        enabled: true,
        name: "Wildcard match".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: "https://api.example.com/v1/*".to_string(),
            match_type: Some("wildcard".to_string()),
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"1"}),
    });

    let mut request = build_test_request("https://api.example.com/v1/users");
    let traces =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request, false)
            .unwrap();
    assert_eq!(traces.len(), 1);

    // different path prefix should NOT match wildcard anchored at start
    let mut request2 = build_test_request("https://api.example.com/v2/users");
    let traces2 =
        apply_request_rewrite_rules(&Some(manager.clone()), "default", &mut request2, false)
            .unwrap();
    assert!(traces2.is_empty());
}

#[test]
fn rewrite_rule_uses_contains_by_default() {
    let manager = Arc::new(RewriteManager::new());
    manager.save_rule(RewriteRule {
        id: "default-rule".to_string(),
        enabled: true,
        name: "Default match".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec![],
            stage: "request".to_string(),
            url_pattern: "api.example.com".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({"headerName":"x-test","operation":"set","target":"request","value":"1"}),
    });

    // substring match should work (legacy behavior)
    let mut request = build_test_request("https://api.example.com/v1/users");
    let traces =
        apply_request_rewrite_rules(&Some(manager), "default", &mut request, false).unwrap();
    assert_eq!(traces.len(), 1);
}

#[test]
fn applies_map_local_rules_by_reading_a_local_file() {
    let file_path =
        std::env::temp_dir().join(format!("aiproxy-map-local-{}.txt", std::process::id()));
    fs::write(&file_path, "mapped body").unwrap();

    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-local".to_string(),
        enabled: true,
        mode: "local".to_string(),
        name: "Map local".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "example.com".to_string(),
        target_value: file_path.display().to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });

    let mut request = build_test_request("http://example.com/asset.txt");
    let (response, traces) =
        apply_map_rules(&Some(Arc::new(manager)), "default", &mut request).unwrap();
    let response = response.unwrap();

    assert_eq!(response.status_code, StatusCode::OK);
    assert_eq!(
        String::from_utf8(response.response_body.clone()).unwrap(),
        "mapped body"
    );
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].mode, "local");

    let _ = fs::remove_file(file_path);
}

#[test]
fn map_rule_honors_match_type_when_selecting_the_active_rule() {
    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-exact".to_string(),
        enabled: true,
        mode: "remote".to_string(),
        name: "Exact only".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "https://api.example.com/v1/users".to_string(),
        target_value: "https://staging.example.com/v1/users".to_string(),
        match_type: Some("exact".to_string()),
        workspace_id: "default".to_string(),
    });

    // Exact URL matches.
    let mut request = build_test_request("https://api.example.com/v1/users");
    let manager = Arc::new(manager);
    let (response, traces) =
        apply_map_rules(&Some(manager.clone()), "default", &mut request).unwrap();
    assert_eq!(traces.len(), 1);
    assert_eq!(
        traces[0].mapped_url.as_deref(),
        Some("https://staging.example.com/v1/users")
    );
    assert!(response.is_none());

    // A URL containing the pattern as a substring must NOT match under exact.
    let mut request = build_test_request("https://api.example.com/v1/users/extra");
    let (response, _) = apply_map_rules(&Some(manager), "default", &mut request).unwrap();
    assert!(response.is_none());
}

#[test]
fn applies_map_local_rules_by_resolving_a_directory_path() {
    let dir_path =
        std::env::temp_dir().join(format!("aiproxy-map-local-dir-{}", std::process::id()));
    let asset_dir = dir_path.join("assets");
    fs::create_dir_all(&asset_dir).unwrap();
    fs::write(asset_dir.join("app.json"), r#"{"mapped":true}"#).unwrap();

    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-local-dir".to_string(),
        enabled: true,
        mode: "local".to_string(),
        name: "Map local dir".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "example.com".to_string(),
        target_value: dir_path.display().to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });

    let mut request = build_test_request("http://example.com/assets/app.json?cache=1");
    let (response, traces) =
        apply_map_rules(&Some(Arc::new(manager)), "default", &mut request).unwrap();
    let response = response.unwrap();

    assert_eq!(response.status_code, StatusCode::OK);
    assert_eq!(
        String::from_utf8(response.response_body.clone()).unwrap(),
        r#"{"mapped":true}"#
    );
    assert_eq!(traces.len(), 1);
    let expected_suffix = std::path::Path::new("assets").join("app.json");
    assert!(
        std::path::Path::new(traces[0].local_path.as_deref().unwrap_or_default())
            .ends_with(&expected_suffix)
    );

    let _ = fs::remove_dir_all(dir_path);
}

// M1/M2: a map-local rule pointing at a dangling symlink must fail closed
// (never serve anything through the link). `canonicalize` resolves the link
// and fails when the target is missing. R6-3: the failure is downgraded to a
// per-rule `failed` trace and the original request is forwarded untouched
// instead of aborting the whole request (which closed the connection with no
// response and no session).
#[cfg(unix)]
#[test]
fn m1_map_local_fails_closed_on_dangling_symlink() {
    let dir = std::env::temp_dir().join(format!("aiproxy-map-dangling-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let link = dir.join("link.har");
    let dangling = dir.join("does-not-exist");
    std::os::unix::fs::symlink(&dangling, &link).unwrap();

    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-dangling".to_string(),
        enabled: true,
        mode: "local".to_string(),
        name: "dangling".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "example.com".to_string(),
        target_value: link.display().to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });

    let mut request = build_test_request("http://example.com/asset");
    let (response, traces) = apply_map_rules(&Some(Arc::new(manager)), "default", &mut request)
        .expect("map rule failure must degrade to a trace, not abort the request");
    assert!(
        response.is_none(),
        "map-local on a dangling symlink must fail closed (no local response)"
    );
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].outcome, "failed");
    assert!(
        traces[0].failure_reason.is_some(),
        "failed trace must record the failure reason"
    );
    let _ = fs::remove_dir_all(dir);
}

// H2 (R6-3): a map-local rule whose target file does not exist must not abort
// the request. The request is forwarded unchanged and the trace records the
// failure with its reason.
#[test]
fn map_local_missing_target_file_degrades_to_failed_trace_and_forwards() {
    let dir = std::env::temp_dir().join(format!("aiproxy-map-missing-{}", std::process::id()));
    let missing = dir.join("no-such-file.json");

    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-missing".to_string(),
        enabled: true,
        mode: "local".to_string(),
        name: "missing".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "example.com".to_string(),
        target_value: missing.display().to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });

    let mut request = build_test_request("http://example.com/api/data");
    let original_url = request.url.to_string();
    let (response, traces) = apply_map_rules(&Some(Arc::new(manager)), "default", &mut request)
        .expect("a missing map-local target must not abort the request");

    // No local response was produced: the caller forwards the ORIGINAL request.
    assert!(response.is_none());
    assert_eq!(request.url.to_string(), original_url);
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].outcome, "failed");
    let reason = traces[0].failure_reason.as_deref().unwrap_or_default();
    assert!(
        reason.contains("map-missing"),
        "failure reason names the rule: {reason}"
    );
    assert!(
        reason.contains("no-such-file.json"),
        "failure reason names the missing target: {reason}"
    );
}

// H2 (R6-3): a map-remote rule with an invalid target URL must not abort the
// request either; the request keeps its original URL and the trace records the
// failure.
#[test]
fn map_remote_invalid_target_url_degrades_to_failed_trace_and_forwards() {
    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-bad-target".to_string(),
        enabled: true,
        mode: "remote".to_string(),
        name: "bad target".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "example.com".to_string(),
        target_value: "not a url".to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });

    let mut request = build_test_request("http://example.com/v1/users?debug=true");
    let original_url = request.url.to_string();
    let (response, traces) = apply_map_rules(&Some(Arc::new(manager)), "default", &mut request)
        .expect("an invalid map-remote target must not abort the request");

    assert!(response.is_none());
    // The request was NOT remapped — forwarding proceeds with the original URL.
    assert_eq!(request.url.to_string(), original_url);
    assert_eq!(request.host, "example.com");
    assert_eq!(traces.len(), 1);
    assert_eq!(traces[0].outcome, "failed");
    assert!(traces[0].mapped_url.is_none());
    let reason = traces[0].failure_reason.as_deref().unwrap_or_default();
    assert!(
        reason.contains("map-bad-target"),
        "failure reason names the rule: {reason}"
    );
}

// M1/M2: a map-local rule pointing at a symlink whose target IS a real file
// must serve the resolved target's contents (canonicalize resolves the link).
#[cfg(unix)]
#[test]
fn m1_map_local_canonicalizes_symlink_to_real_file() {
    let dir = std::env::temp_dir().join(format!("aiproxy-map-link-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let real = dir.join("real.txt");
    fs::write(&real, "via-link").unwrap();
    let link = dir.join("link.txt");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-link".to_string(),
        enabled: true,
        mode: "local".to_string(),
        name: "link".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "example.com".to_string(),
        target_value: link.display().to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });

    let mut request = build_test_request("http://example.com/asset");
    let (response, _traces) =
        apply_map_rules(&Some(Arc::new(manager)), "default", &mut request).unwrap();
    let response = response.expect("symlink to real file should resolve");
    assert_eq!(
        String::from_utf8(response.response_body.clone()).unwrap(),
        "via-link"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn applies_map_remote_rules_by_rewriting_the_request_url() {
    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-remote".to_string(),
        enabled: true,
        mode: "remote".to_string(),
        name: "Map remote".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "api.example.com".to_string(),
        target_value: "https://staging.example.com/base?target=1".to_string(),
        workspace_id: "default".to_string(),
        match_type: None,
    });

    let mut request = build_test_request("http://api.example.com/v1/users?debug=true");
    let (response, traces) =
        apply_map_rules(&Some(Arc::new(manager)), "default", &mut request).unwrap();

    assert!(response.is_none());
    assert_eq!(
        request.url.as_str(),
        "https://staging.example.com/base/v1/users?debug=true"
    );
    assert_eq!(request.protocol, "https");
    assert_eq!(request.host, "staging.example.com");
    assert_eq!(traces.len(), 1);
    assert_eq!(
        traces[0].mapped_url.as_deref(),
        Some("https://staging.example.com/base/v1/users?debug=true")
    );
}

#[test]
fn map_remote_preserves_target_base_path_without_duplicate_separators() {
    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-remote-base".to_string(),
        enabled: true,
        mode: "remote".to_string(),
        name: "Map remote base".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: true,
        priority: 100,
        source_pattern: "api.example.com".to_string(),
        target_value: "http://127.0.0.1:8080/gateway/".to_string(),
        workspace_id: "default".to_string(),
        match_type: None,
    });

    let mut request = build_test_request("https://api.example.com/v1/users?x=1");
    let (_, traces) = apply_map_rules(&Some(Arc::new(manager)), "default", &mut request).unwrap();

    assert_eq!(
        request.url.as_str(),
        "http://127.0.0.1:8080/gateway/v1/users?x=1"
    );
    assert_eq!(
        traces[0].original_url,
        "https://api.example.com/v1/users?x=1"
    );
    assert_eq!(
        traces[0].mapped_url.as_deref(),
        Some("http://127.0.0.1:8080/gateway/v1/users?x=1")
    );
    assert_eq!(request.protocol, "http");
    assert_eq!(request.host, "127.0.0.1");
    assert_eq!(request.url.port(), Some(8080));
}

#[test]
fn map_remote_can_drop_original_path_while_retaining_target_path() {
    let manager = MapManager::new();
    manager.save_rule(MapRule {
        id: "map-remote-target-only".to_string(),
        enabled: true,
        mode: "remote".to_string(),
        name: "Map remote target only".to_string(),
        note: None,
        preserve_path: false,
        preserve_query: false,
        priority: 100,
        source_pattern: "api.example.com".to_string(),
        target_value: "https://staging.example.com/base/health".to_string(),
        workspace_id: "default".to_string(),
        match_type: None,
    });

    let mut request = build_test_request("http://api.example.com/v1/users?x=1");
    let (_, traces) = apply_map_rules(&Some(Arc::new(manager)), "default", &mut request).unwrap();

    assert_eq!(
        request.url.as_str(),
        "https://staging.example.com/base/health"
    );
    assert_eq!(
        traces[0].mapped_url.as_deref(),
        Some("https://staging.example.com/base/health")
    );
    assert_eq!(request.protocol, "https");
    assert_eq!(request.url.port(), None);
}

#[test]
fn picks_the_active_throttle_profile_for_the_workspace() {
    let manager = ThrottleManager::new();
    manager.save_profile(ThrottleProfileData {
        id: "profile-a".to_string(),
        download_kbps: 1024,
        enabled: false,
        latency_ms: 40,
        name: "Inactive".to_string(),
        note: None,
        packet_loss_ratio: 1.5,
        preset: false,
        upload_kbps: 512,
        workspace_id: "default".to_string(),
    });
    manager.save_profile(ThrottleProfileData {
        id: "profile-b".to_string(),
        download_kbps: 2048,
        enabled: true,
        latency_ms: 120,
        name: "Active".to_string(),
        note: None,
        packet_loss_ratio: 0.2,
        preset: false,
        upload_kbps: 1024,
        workspace_id: "default".to_string(),
    });

    let profile =
        active_throttle_profile_for_workspace(&Some(Arc::new(manager)), "default").unwrap();

    assert_eq!(profile.id, "profile-b");
    assert_eq!(profile.latency_ms, 120);
}

/// Build a throttle rule matching `https://api.example.com/v1/users` for the
/// given profile, used by the R6-6 selection tests.
fn throttle_rule_for(profile_id: &str, enabled: bool) -> ThrottleRuleData {
    ThrottleRuleData {
        id: "rule-1".to_string(),
        enabled,
        methods: vec!["GET".to_string()],
        name: "api rule".to_string(),
        note: None,
        priority: 100,
        profile_id: profile_id.to_string(),
        stage: "both".to_string(),
        url_pattern: "api.example.com".to_string(),
        workspace_id: "default".to_string(),
        match_type: None,
    }
}

// R6-6: an enabled rule whose referenced profile is enabled selects that
// rule+profile combination.
#[test]
fn throttle_rule_selects_when_its_profile_is_enabled() {
    let manager = ThrottleManager::new();
    manager.save_profile(ThrottleProfileData {
        id: "profile-a".to_string(),
        download_kbps: 1024,
        enabled: true,
        latency_ms: 40,
        name: "Active".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 512,
        workspace_id: "default".to_string(),
    });
    manager.save_rule(throttle_rule_for("profile-a", true));

    let request = build_test_request("https://api.example.com/v1/users");
    let selection: Option<ThrottleRuntimeSelection> =
        active_throttle_selection_for_request(&Some(Arc::new(manager)), "default", &request);

    let selection = selection.expect("enabled rule + enabled profile must select");
    assert_eq!(selection.profile.id, "profile-a");
    assert_eq!(selection.rule.map(|r| r.id), Some("rule-1".to_string()));
}

// R6-6: an enabled rule whose referenced profile is DISABLED must NOT select.
// Before the fix the rule branch ignored `profile.enabled`, so "Disable
// Throttling" (which sets every profile `enabled = false`) left targeted rules
// still throttling while the UI status chip read "off".
#[test]
fn throttle_rule_does_not_select_when_its_profile_is_disabled() {
    let manager = ThrottleManager::new();
    manager.save_profile(ThrottleProfileData {
        id: "profile-a".to_string(),
        download_kbps: 1024,
        enabled: false, // "Disable Throttling" clears the active profile.
        latency_ms: 40,
        name: "Inactive".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 512,
        workspace_id: "default".to_string(),
    });
    manager.save_rule(throttle_rule_for("profile-a", true));

    let request = build_test_request("https://api.example.com/v1/users");
    let selection =
        active_throttle_selection_for_request(&Some(Arc::new(manager)), "default", &request);

    // No active profile and the rule's profile is disabled -> no throttling,
    // matching the "off" status chip.
    assert!(
        selection.is_none(),
        "rule referencing a disabled profile must not select, got: {selection:?}"
    );
}

/// Build a ThrottleManager with one enabled profile and one enabled rule whose
/// `url_pattern` is `pattern`. Used by the R6-4 URL-matching tests.
fn throttle_manager_with_url_pattern(pattern: &str) -> Arc<ThrottleManager> {
    let manager = ThrottleManager::new();
    manager.save_profile(ThrottleProfileData {
        id: "profile-a".to_string(),
        download_kbps: 1024,
        enabled: true,
        latency_ms: 40,
        name: "Active".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 512,
        workspace_id: "default".to_string(),
    });
    manager.save_rule(ThrottleRuleData {
        id: "rule-1".to_string(),
        enabled: true,
        methods: vec!["GET".to_string()],
        name: "pattern rule".to_string(),
        note: None,
        priority: 100,
        profile_id: "profile-a".to_string(),
        stage: "both".to_string(),
        url_pattern: pattern.to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });
    Arc::new(manager)
}

// R6-4: throttle URL matching is URL-only and aligned with rewrite/script/map
// rules. A pattern that is a substring of the URL selects the RULE (not just
// the active-profile fallback).
#[test]
fn throttle_rule_matches_when_pattern_is_substring_of_url() {
    let manager = throttle_manager_with_url_pattern("/v1/users");
    let request = build_test_request("https://api.example.com/v1/users");
    let selection = active_throttle_selection_for_request(&Some(manager), "default", &request);
    let matched_rule = selection.and_then(|s| s.rule.map(|r| r.id));
    assert_eq!(
        matched_rule,
        Some("rule-1".to_string()),
        "pattern present in the URL must match the rule"
    );
}

// R6-4: a pattern that is NOT in the URL must not match the rule. Before the
// fix the rule also OR-matched `request.host`. We assert on the matched RULE
// (not the whole selection) because an enabled active profile still surfaces as
// a rule-less fallback selection — that fallback is unrelated to R6-4.
#[test]
fn throttle_rule_does_not_match_when_pattern_absent_from_url() {
    // Pattern "staging" appears in neither the URL nor its host.
    let manager = throttle_manager_with_url_pattern("staging");
    let request = build_test_request("https://api.example.com/v1/users");
    let selection = active_throttle_selection_for_request(&Some(manager), "default", &request);
    let matched_rule = selection.and_then(|s| s.rule.map(|r| r.id));
    assert_eq!(
        matched_rule, None,
        "pattern absent from the URL must not match the rule, got: {matched_rule:?}"
    );
}

fn agent_test_endpoint(method: Option<&str>, ttl_seconds: u64) -> super::AgentThrottleEndpoint {
    super::AgentThrottleEndpoint::new(
        Url::parse("https://api.example.com:8443/v1/users").unwrap(),
        method.map(str::to_owned),
        ThrottleProfileData {
            id: method.unwrap_or("all-methods").into(),
            workspace_id: "default".into(),
            name: "Agent endpoint".into(),
            note: None,
            preset: false,
            enabled: true,
            latency_ms: 120,
            upload_kbps: 512,
            download_kbps: 1024,
            packet_loss_ratio: 1.0,
        },
        ttl_seconds,
    )
}

#[test]
fn agent_throttle_matches_original_route_without_a_workspace_profile() {
    let manager = Arc::new(ThrottleManager::new());
    assert!(manager.set_agent_endpoint(agent_test_endpoint(Some("GET"), 60)));
    let mut request = build_test_request("https://api.example.com:8443/v1/users?limit=1");

    let outcome = super::rules::apply_request_runtime_rules(
        &None,
        &None,
        &Some(manager),
        "default",
        &mut request,
        false,
    )
    .unwrap();

    assert_eq!(outcome.throttle_selection.unwrap().profile.latency_ms, 120);
}

#[test]
fn agent_throttle_stays_on_its_origin_path_and_workspace() {
    let manager = Arc::new(ThrottleManager::new());
    assert!(manager.set_agent_endpoint(agent_test_endpoint(None, 60)));

    for (workspace, url) in [
        ("other", "https://api.example.com:8443/v1/users"),
        ("default", "https://api.example.com/v1/users"),
        ("default", "https://not-api.example.com:8443/v1/users"),
        ("default", "http://api.example.com:8443/v1/users"),
        ("default", "https://api.example.com:8443/v1/users/42"),
    ] {
        let mut request = build_test_request(url);
        let selected = super::rules::apply_request_runtime_rules(
            &None,
            &None,
            &Some(Arc::clone(&manager)),
            workspace,
            &mut request,
            false,
        )
        .unwrap()
        .throttle_selection;
        assert!(
            selected.is_none(),
            "unexpected override for {workspace} {url}"
        );
    }
}

#[test]
fn agent_throttle_falls_back_to_all_methods_when_specific_rule_is_removed() {
    let manager = Arc::new(ThrottleManager::new());
    assert!(manager.set_agent_endpoint(agent_test_endpoint(None, 60)));
    let specific = agent_test_endpoint(Some("GET"), 60);
    assert!(manager.set_agent_endpoint(specific.clone()));
    let select = || {
        let mut request = build_test_request("https://api.example.com:8443/v1/users");
        super::rules::apply_request_runtime_rules(
            &None,
            &None,
            &Some(Arc::clone(&manager)),
            "default",
            &mut request,
            false,
        )
        .unwrap()
        .throttle_selection
        .unwrap()
        .profile
        .id
    };
    assert_eq!(select(), "GET");

    manager.remove_agent_endpoint("default", &specific.url, Some("GET"));

    assert_eq!(select(), "all-methods");
}

#[test]
fn expired_agent_throttle_is_excluded_even_with_no_cleanup_task() {
    let manager = Arc::new(ThrottleManager::new());
    assert!(manager.set_agent_endpoint(agent_test_endpoint(Some("GET"), 0)));
    let mut request = build_test_request("https://api.example.com:8443/v1/users");

    let selected = super::rules::apply_request_runtime_rules(
        &None,
        &None,
        &Some(manager),
        "default",
        &mut request,
        false,
    )
    .unwrap()
    .throttle_selection;

    assert!(selected.is_none());
}

#[test]
fn stopping_one_agent_endpoint_preserves_other_rules_in_its_workspace() {
    let manager = ThrottleManager::new();
    assert!(manager.set_agent_endpoint(agent_test_endpoint(Some("GET"), 60)));
    assert!(manager.set_agent_endpoint(agent_test_endpoint(Some("POST"), 60)));

    assert_eq!(
        manager.stop_agent_endpoints(Some("default"), Some("GET")),
        1
    );

    let endpoints = manager.list_agent_endpoints("default");
    assert_eq!(endpoints.len(), 1);
    assert_eq!(endpoints[0].method.as_deref(), Some("POST"));
}

#[test]
fn stopping_workspace_agent_endpoints_preserves_other_workspaces() {
    let manager = ThrottleManager::new();
    assert!(manager.set_agent_endpoint(agent_test_endpoint(Some("GET"), 60)));
    let mut other_workspace = agent_test_endpoint(Some("POST"), 60);
    other_workspace.profile.workspace_id = "other".into();
    assert!(manager.set_agent_endpoint(other_workspace));

    assert_eq!(manager.stop_agent_endpoints(Some("default"), None), 1);

    assert_eq!(manager.list_agent_endpoints("other").len(), 1);
    assert!(manager.list_agent_endpoints("default").is_empty());
}

#[test]
fn stopping_all_agent_endpoints_counts_only_live_rules_across_workspaces() {
    let manager = ThrottleManager::new();
    assert!(manager.set_agent_endpoint(agent_test_endpoint(Some("GET"), 60)));
    let mut other_workspace = agent_test_endpoint(Some("POST"), 60);
    other_workspace.profile.workspace_id = "other".into();
    assert!(manager.set_agent_endpoint(other_workspace));
    assert!(manager.set_agent_endpoint(agent_test_endpoint(None, 0)));

    assert_eq!(manager.count_agent_endpoints(), 2);
    assert_eq!(manager.stop_agent_endpoints(None, None), 2);
    assert_eq!(manager.count_agent_endpoints(), 0);
}

#[tokio::test]
async fn pooled_h1_reuses_one_upstream_connection_for_sequential_requests() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let (completed_tx, completed_rx) = tokio::sync::oneshot::channel();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        for body in [b"one".as_slice(), b"two".as_slice()] {
            let mut request_bytes = Vec::new();
            loop {
                let mut chunk = [0_u8; 512];
                let read = stream.read(&mut chunk).await.unwrap();
                assert!(read > 0, "proxy opened a second upstream connection");
                request_bytes.extend_from_slice(&chunk[..read]);
                if request_bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            stream.write_all(response.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        }
        let _ = completed_tx.send(());
    });

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    for path in ["/one", "/two"] {
        let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
        let request = format!(
            "GET http://127.0.0.1:{upstream_port}{path} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        timeout(Duration::from_secs(2), client.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(response.contains("HTTP/1.1 200 OK"));
    }

    timeout(Duration::from_secs(2), completed_rx)
        .await
        .unwrap()
        .unwrap();
    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn session_timing_distinguishes_a_fresh_dial_from_a_pooled_reuse() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        for body in [b"one".as_slice(), b"two".as_slice()] {
            let mut request_bytes = Vec::new();
            loop {
                let mut chunk = [0_u8; 512];
                let read = stream.read(&mut chunk).await.unwrap();
                assert!(read > 0, "proxy opened a second upstream connection");
                request_bytes.extend_from_slice(&chunk[..read]);
                if request_bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                String::from_utf8_lossy(body)
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });

    let mut proxy = start_plain_proxy_for_pool_test().await;
    let proxy_port = proxy.bound_port;
    let mut timings = Vec::new();

    for path in ["/one", "/two"] {
        let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
        let request = format!(
            "GET http://127.0.0.1:{upstream_port}{path} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        timeout(Duration::from_secs(2), client.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(response.contains("HTTP/1.1 200 OK"));

        let session = timeout(Duration::from_secs(2), async {
            loop {
                let session = proxy.session_receiver.recv().await.unwrap();
                if session.summary.status_code != 0 {
                    break session;
                }
            }
        })
        .await
        .expect("timed out waiting for the completed session detail");
        timings.push(
            session
                .timing
                .expect("a proxied session always carries a timing breakdown"),
        );
    }

    // The first request dialed, so the client is told DNS/TCP were measured and
    // that the connection was not reused.
    assert_eq!(timings[0].connection_reused, Some(false));
    assert!(timings[0].dns_ms.is_some());
    assert!(timings[0].connect_ms.is_some());

    // The second request rode the pooled socket: reporting 0 ms for DNS/connect
    // would read as "these phases took no time" instead of "nothing was dialed".
    assert_eq!(timings[1].connection_reused, Some(true));

    // hyper resolves `send_request` only once the response head arrives, so the
    // proxy can never report a request-send duration.
    assert!(timings
        .iter()
        .all(|timing| timing.request_send_ms.is_none()));

    // Sequential requests never queue for a connection, so the pool wait must
    // stay at zero rather than absorbing the dial it did not wait for.
    assert!(timings
        .iter()
        .all(|timing| timing.connection_wait_ms == Some(0)));

    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

async fn start_plain_proxy_with_managers(managers: ProxyManagers) -> StartedProxyServer {
    start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: allocate_unused_port(),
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
        },
        managers,
    )
    .await
    .unwrap()
}

async fn start_plain_proxy_for_pool_test() -> StartedProxyServer {
    start_plain_proxy_with_managers(ProxyManagers {
        tls: None,
        breakpoint: None,
        rewrite: None,
        map: None,
        script: None,
        throttle: None,
        dns: None,
    })
    .await
}

#[tokio::test]
async fn pooled_h1_opens_a_second_connection_for_concurrent_requests() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let (accepted_tx, mut accepted_rx) = tokio::sync::mpsc::channel(2);
    let upstream_task = tokio::spawn({
        let barrier = Arc::clone(&barrier);
        async move {
            for index in 0..2 {
                let (mut stream, _) = upstream_listener.accept().await.unwrap();
                let barrier = Arc::clone(&barrier);
                let accepted_tx = accepted_tx.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    loop {
                        let mut chunk = [0_u8; 512];
                        let read = stream.read(&mut chunk).await.unwrap();
                        assert!(read > 0);
                        request.extend_from_slice(&chunk[..read]);
                        if request.windows(4).any(|window| window == b"\r\n\r\n") {
                            break;
                        }
                    }
                    accepted_tx.send(index).await.unwrap();
                    barrier.wait().await;
                    let body = if index == 0 { "one" } else { "two" };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                });
            }
        }
    });

    let proxy = start_plain_proxy_for_pool_test().await;
    let first_url = format!("http://127.0.0.1:{upstream_port}/one");
    let second_url = format!("http://127.0.0.1:{upstream_port}/two");
    let proxy_port = proxy.bound_port;
    let first = tokio::spawn(async move {
        let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
        client
            .write_all(
                format!(
                    "GET {first_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        response
    });
    accepted_rx.recv().await.unwrap();

    let second = tokio::spawn(async move {
        let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
        client
            .write_all(
                format!(
                    "GET {second_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        response
    });
    let second_connection = timeout(Duration::from_secs(2), accepted_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_ne!(
        second_connection, 0,
        "the concurrent request reused the busy h1 connection"
    );
    assert!(timeout(Duration::from_secs(2), first)
        .await
        .unwrap()
        .unwrap()
        .contains("one"));
    assert!(timeout(Duration::from_secs(2), second)
        .await
        .unwrap()
        .unwrap()
        .contains("two"));
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn pooled_h1_connection_close_forces_a_redial() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let (accepted_tx, mut accepted_rx) = tokio::sync::mpsc::channel(2);
    let upstream_task = tokio::spawn(async move {
        for index in 0..2 {
            let (mut stream, _) = upstream_listener.accept().await.unwrap();
            let accepted_tx = accepted_tx.clone();
            tokio::spawn(async move {
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await.unwrap();
                accepted_tx.send(index).await.unwrap();
                let (body, connection) = if index == 0 {
                    ("closed", "Connection: close\r\n")
                } else {
                    ("fresh", "")
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{}\r\n{}",
                    body.len(),
                    connection,
                    body
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            });
        }
    });

    let proxy = start_plain_proxy_for_pool_test().await;
    for path in ["/closed", "/fresh"] {
        let mut client = TcpStream::connect(("127.0.0.1", proxy.bound_port))
            .await
            .unwrap();
        client
            .write_all(
                format!(
                    "GET http://127.0.0.1:{upstream_port}{path} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        timeout(Duration::from_secs(2), client.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(response.contains("200 OK"));
        assert!(response.contains(if path == "/closed" { "closed" } else { "fresh" }));
    }
    let first = accepted_rx.recv().await.unwrap();
    let second = accepted_rx.recv().await.unwrap();
    assert_eq!((first, second), (0, 1));
    proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn forwards_plain_http_requests_and_emits_a_session_detail() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nHello")
            .await
            .unwrap();
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/hello");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();
    client_stream.read_to_string(&mut response).await.unwrap();
    let session: ProxySessionDetail = timeout(Duration::from_secs(1), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for the completed session detail");

    assert!(response.contains("HTTP/1.1 200 OK"));
    assert!(response.contains("Hello"));
    assert_eq!(session.summary.method, "GET");
    assert_eq!(session.summary.host, "127.0.0.1");
    assert_eq!(session.summary.path, "/hello");
    assert_eq!(session.summary.status_code, 200);
    assert_eq!(
        session.request_headers[0].name.to_ascii_lowercase(),
        "host".to_string()
    );
    assert_eq!(
        session
            .response_body
            .as_ref()
            .and_then(|body| body.inline_text()),
        Some("Hello".to_string())
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn plain_http_upstream_timeout_emits_a_completed_gateway_timeout_session() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _timeout_guard =
        override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_millis(100));
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/slow");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();
    client_stream.read_to_string(&mut response).await.unwrap();
    let session: ProxySessionDetail = timeout(Duration::from_secs(1), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for the completed timeout session detail");

    assert!(response.contains("504 Gateway Timeout"));
    assert_eq!(session.summary.status_code, 504);
    assert_eq!(session.summary.method, "GET");
    assert_eq!(session.summary.path, "/slow");

    started_proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

/// P1-5 regression: the upstream request timeout now bounds only the HEAD
/// phases (dial / handshake / head arrival). An upstream that delivers the
/// response head promptly and then drips a slow-but-alive body must complete,
/// even when the total transfer exceeds the request timeout. Before this
/// change a single outer `timeout(upstream_request_timeout, forward_request)`
/// wrapper aborted such transfers with a 504 partway through the body.
#[tokio::test]
async fn slow_dripping_response_body_survives_a_short_upstream_request_timeout() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _timeout_guard =
        override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_millis(200));
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 4096];
        let _ = stream.read(&mut buffer).await.unwrap();
        // Head arrives immediately; the body then drips for 300ms — well past
        // the 200ms request-timeout budget.
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 30\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        for _ in 0..3 {
            sleep(Duration::from_millis(100)).await;
            stream.write_all(&[b'A'; 10]).await.unwrap();
        }
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/drip");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();
    timeout(
        Duration::from_secs(5),
        client_stream.read_to_string(&mut response),
    )
    .await
    .expect("response should complete even though it exceeds the request timeout")
    .unwrap();

    let body = response.split("\r\n\r\n").nth(1).unwrap_or("");
    assert!(response.contains("200 OK"), "got: {response}");
    assert_eq!(body.len(), 30, "body must arrive in full: {response:?}");
    assert!(body.bytes().all(|b| b == b'A'), "got: {body:?}");

    let session: ProxySessionDetail = timeout(Duration::from_secs(1), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for the completed session detail");
    assert_eq!(session.summary.status_code, 200);

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

/// P1-5 regression: a response body that goes silent mid-stream is abandoned
/// by the per-chunk idle ceiling (client sees 502 quickly), NOT held until
/// the much longer upstream request timeout. Only the body-idle slot is
/// armed here — the request timeout stays at its 120s default — so a fast
/// failure can only come from the idle ceiling.
#[tokio::test]
async fn silent_response_body_fails_within_the_body_idle_ceiling() {
    let _idle_guard = override_timeout_for_test(
        TimeoutKind::ResponseBodyReadIdle,
        Duration::from_millis(200),
    );
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 4096];
        let _ = stream.read(&mut buffer).await.unwrap();
        // The head promises 1000 bytes, then the upstream falls completely
        // silent without delivering any of them.
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n")
            .await
            .unwrap();
        sleep(Duration::from_secs(5)).await;
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/silent-body");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();
    timeout(
        Duration::from_secs(5),
        client_stream.read_to_string(&mut response),
    )
    .await
    .expect("silent body should fail within the idle ceiling, not the request timeout")
    .unwrap();
    assert!(
        response.contains("502 Bad Gateway"),
        "expected Bad Gateway, got: {response}"
    );

    let session: ProxySessionDetail = timeout(Duration::from_secs(1), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for the completed session detail");
    assert_eq!(session.summary.status_code, 502);

    started_proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

/// Regression test for H5: when an h1 upstream request times out, the per-
/// request h1 conn-driver task must be aborted (it must not linger as an
/// orphaned task holding the socket until the peer FINs). Under
/// high-frequency timeouts each leaked driver costs a task + file descriptor,
/// so we assert the active-driver count returns to zero after a timeout.
///
/// We observe task lifetime directly via `h1_active_conn_drivers_for_test()`
/// (the leak is invisible from the upstream side because dropping the h1
/// `SendRequest` already sends a write-side FIN; what lingers is the spawned
/// driver task itself). Before the fix the spawned driver was detached and the
/// count stayed at 1 indefinitely; after the fix the abort-on-drop guard
/// decrements it back to 0.
#[tokio::test]
async fn h1_conn_driver_is_aborted_after_request_timeout() {
    use crate::upstream::h1_active_conn_drivers_for_test;

    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let baseline = h1_active_conn_drivers_for_test();
    let _timeout_guard =
        override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_millis(100));

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();

    // Upstream: accept the proxied connection, read the request line, then hang
    // without responding. Signal once the request line is read so the test can
    // be sure the proxy has an established upstream connection before relying
    // on the timeout firing.
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _peer) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        let _ = accepted_tx.send(());
        // Hold the connection open; the proxy timeout drops forward_request.
        // The driver is aborted, which drops the proxy-side socket, so the
        // upstream observes EOF here (secondary behavioral check).
        let mut sink = [0_u8; 64];
        let _ = stream.read(&mut sink).await;
    });

    let proxy_port = allocate_unused_port();
    let started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/slow");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    // Wait for the proxy to have an established upstream connection.
    accepted_rx.await.unwrap();

    // Drain the 504 response so the proxy finishes its timeout-handling path
    // (the future drop that triggers the guard happens on timeout elapse).
    let mut response = String::new();
    let _ = client_stream.read_to_string(&mut response).await.unwrap();
    assert!(
        response.contains("504 Gateway Timeout"),
        "expected a 504 response, got: {response}"
    );

    // The driver task must be gone by now. Give the runtime a short moment to
    // run the drop bookkeeping, then assert the active-driver count is back to
    // baseline. This guards against any future change (e.g. a hyper upgrade)
    // that stops the conn future from completing on SendRequest drop — in that
    // case a detached driver would linger and this assertion would go RED.
    let settled = timeout(Duration::from_secs(2), async {
        loop {
            if h1_active_conn_drivers_for_test() == baseline {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(
        settled.is_ok(),
        "h1 conn driver lingered after a timed-out request: active driver count = {} \
         (baseline {}), expected {}. Orphaned driver task leak (H5 regression).",
        h1_active_conn_drivers_for_test(),
        baseline,
        baseline,
    );

    // Confirm the abort-on-drop path actually fired (proves the guard is wired
    // in and providing its defense-in-depth guarantee).
    let (_natural, aborts) = crate::upstream::h1_conn_driver_completion_breakdown_for_test();
    assert!(
        aborts >= 1,
        "expected the h1 conn driver abort path to fire on timeout, but aborts={aborts}"
    );

    upstream_task.abort();
    started_proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn forwards_large_http_responses_without_truncating_the_client_body() {
    let large_body = vec![b'a'; MAX_CAPTURED_BODY_BYTES + 1024];
    let expected_len = large_body.len();

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {expected_len}\r\nConnection: close\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        stream.write_all(&large_body).await.unwrap();
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/large");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let mut response_bytes = Vec::new();
    client_stream
        .read_to_end(&mut response_bytes)
        .await
        .unwrap();
    let session: ProxySessionDetail = timeout(Duration::from_secs(2), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for the completed session detail");

    let header_end = find_header_end(&response_bytes).expect("missing HTTP response headers");
    let body = &response_bytes[header_end..];

    assert_eq!(body.len(), expected_len);
    assert!(body.iter().all(|byte| *byte == b'a'));
    assert_eq!(session.summary.size_bytes, expected_len);
    assert_eq!(
        session.response_body.as_ref().map(|body| body.size_bytes),
        Some(expected_len)
    );
    assert_eq!(
        session
            .response_body
            .as_ref()
            .and_then(|body| body.truncated.then_some(true)),
        Some(true)
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn direct_request_marks_large_response_previews_as_truncated() {
    let large_body = vec![b'b'; MAX_CAPTURED_BODY_BYTES + 2048];
    let expected_len = large_body.len();

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {expected_len}\r\nConnection: close\r\n\r\n"
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        stream.write_all(&large_body).await.unwrap();
    });

    let detail = send_direct_request(
        "GET".to_string(),
        format!("http://127.0.0.1:{upstream_port}/compose"),
        Vec::new(),
        None,
    )
    .await
    .unwrap();

    assert_eq!(detail.summary.status_code, 200);
    assert_eq!(detail.summary.size_bytes, expected_len);
    assert_eq!(
        detail.response_body.as_ref().map(|body| body.size_bytes),
        Some(expected_len)
    );
    assert_eq!(
        detail
            .response_body
            .as_ref()
            .and_then(|body| body.truncated.then_some(true)),
        Some(true)
    );

    upstream_task.await.unwrap();
}

#[tokio::test]
async fn send_direct_request_strips_h2_pseudo_headers() {
    // Composing/replaying an h2 session carries `:method`/`:path`/`:scheme`/
    // `:authority` as header entries. They must be stripped before building the
    // outgoing request: `:` is not a valid HTTP/1.1 header name, so
    // `HeaderName::from_bytes` would reject them (regression: the Compose/Replay
    // "invalid header name ':method'" error), and they are redundant with the
    // method/URL already set on the request.
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = vec![0_u8; 4096];
        let read = stream.read(&mut buffer).await.unwrap();
        let received = String::from_utf8_lossy(&buffer[..read]).to_string();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
        received
    });

    let detail = send_direct_request(
        "GET".to_string(),
        format!("http://127.0.0.1:{upstream_port}/compose"),
        vec![
            ProxyHeaderEntry {
                name: ":method".to_string(),
                value: "GET".to_string(),
                is_pseudo: Some(true),
            },
            ProxyHeaderEntry {
                name: ":path".to_string(),
                value: "/compose".to_string(),
                is_pseudo: Some(true),
            },
            ProxyHeaderEntry {
                name: ":scheme".to_string(),
                value: "https".to_string(),
                is_pseudo: Some(true),
            },
            ProxyHeaderEntry {
                name: ":authority".to_string(),
                value: "example.com".to_string(),
                is_pseudo: Some(true),
            },
            ProxyHeaderEntry {
                name: "x-real".to_string(),
                value: "1".to_string(),
                is_pseudo: None,
            },
        ],
        None,
    )
    .await
    .expect("pseudo-headers must not fail the request");

    assert_eq!(detail.summary.status_code, 200);

    let received = upstream_task.await.unwrap();
    assert!(
        !received.contains(":method")
            && !received.contains(":path")
            && !received.contains(":scheme")
            && !received.contains(":authority"),
        "pseudo-headers leaked onto the wire:\n{received}"
    );
    assert!(
        received.contains("x-real: 1"),
        "real header was dropped:\n{received}"
    );
}

fn build_test_session_detail() -> ProxySessionDetail {
    ProxySessionDetail {
        client_address: Some("127.0.0.1:54321".to_string()),
        cookies: Vec::new(),
        failure: None,
        id: "session-1".to_string(),
        query_params: Vec::new(),
        raw_request_head: Some(build_raw_http_head(
            "GET /hello HTTP/1.1",
            &[ProxyHeaderEntry {
                name: "Host".to_string(),
                value: "example.com".to_string(),
                is_pseudo: None,
            }],
        )),
        raw_response_head: Some(build_raw_http_head(
            "HTTP/1.1 200 OK",
            &[ProxyHeaderEntry {
                name: "Content-Type".to_string(),
                value: "text/plain".to_string(),
                is_pseudo: None,
            }],
        )),
        request_body: None,
        request_body_state: None,
        request_headers: vec![ProxyHeaderEntry {
            name: "Host".to_string(),
            value: "example.com".to_string(),
            is_pseudo: None,
        }],
        response_body: None,
        response_body_state: None,
        response_headers: vec![ProxyHeaderEntry {
            name: "Content-Type".to_string(),
            value: "text/plain".to_string(),
            is_pseudo: None,
        }],
        map_traces: Vec::new(),
        rewrite_traces: Vec::new(),
        server_ip: None,
        summary: ProxySessionSummary {
            id: "session-1".to_string(),
            method: "GET".to_string(),
            host: "example.com".to_string(),
            path: "/hello".to_string(),
            protocol: "http".to_string(),
            scheme: "http".to_string(),
            http_version: "1.1".to_string(),
            transport_protocol: "tcp".to_string(),
            application_protocol: "http".to_string(),
            started_at: "2026-04-21T00:00:00Z".to_string(),
            finished_at: "2026-04-21T00:00:01Z".to_string(),
            duration_ms: 1,
            size_bytes: 0,
            status_code: 200,
            url: "http://example.com/hello".to_string(),
            response_mime_type: None,
            failure: None,
        },
        script_traces: Vec::new(),
        throttle_traces: Vec::new(),
        tls_cipher_suite: None,
        tls_protocol: None,
        timing: None,
        timing_source: None,
        trailers: None,
        h2_stream_id: None,
        via_upstream_proxy: None,
    }
}

#[test]
fn test_proxy_header_entry_is_pseudo_serialization() {
    let entry = ProxyHeaderEntry {
        name: ":method".to_string(),
        value: "GET".to_string(),
        is_pseudo: Some(true),
    };
    let json = serde_json::to_string(&entry).unwrap();
    assert!(json.contains("\"isPseudo\":true"));
    assert!(json.contains("\"name\":\":method\""));

    // Regular header without is_pseudo
    let regular = ProxyHeaderEntry {
        name: "content-type".to_string(),
        value: "text/html".to_string(),
        is_pseudo: None,
    };
    let json2 = serde_json::to_string(&regular).unwrap();
    assert!(!json2.contains("is_pseudo"));
}

#[test]
fn test_proxy_session_detail_h2_fields_serialization() {
    let mut detail = build_test_session_detail();
    detail.trailers = Some(vec![ProxyHeaderEntry {
        name: "grpc-status".to_string(),
        value: "0".to_string(),
        is_pseudo: None,
    }]);
    detail.h2_stream_id = Some(42);

    let json = serde_json::to_string(&detail).unwrap();
    assert!(json.contains("\"trailers\""));
    assert!(json.contains("\"grpc-status\""));
    assert!(json.contains("\"h2StreamId\":42"));
}

#[test]
fn test_proxy_header_entry_roundtrip() {
    let entry = ProxyHeaderEntry {
        name: ":authority".to_string(),
        value: "example.com".to_string(),
        is_pseudo: Some(true),
    };
    let json = serde_json::to_string(&entry).unwrap();
    let deserialized: ProxyHeaderEntry = serde_json::from_str(&json).unwrap();
    assert_eq!(entry.name, deserialized.name);
    assert_eq!(entry.value, deserialized.value);
    assert_eq!(entry.is_pseudo, deserialized.is_pseudo);
}

// ---------------------------------------------------------------------------
// WebSocket regression tests — lock in the WS error/session fixes
// ---------------------------------------------------------------------------

/// Helper: send a raw WS upgrade request through the proxy and return
/// (response_text, completed_session).
async fn send_ws_upgrade_via_proxy(
    proxy_port: u16,
    upstream_port: u16,
    started_proxy: &mut StartedProxyServer,
) -> (String, ProxySessionDetail) {
    let target_url = format!("ws://127.0.0.1:{upstream_port}/chat");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    // Read the proxy response.
    let mut response_buf = [0u8; 4096];
    let n = timeout(
        Duration::from_secs(3),
        client_stream.read(&mut response_buf),
    )
    .await
    .expect("timed out reading proxy response")
    .unwrap();
    let response_text = String::from_utf8_lossy(&response_buf[..n]).to_string();

    // Collect the first completed session (skip pending status=0).
    let completed_session = timeout(Duration::from_secs(2), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for completed session");

    (response_text, completed_session)
}

/// After collecting the primary completed session, drain the channel briefly
/// and assert that no additional completed sessions (status != 0) appear.
async fn assert_no_duplicate_completed_sessions(
    started_proxy: &mut StartedProxyServer,
    context: &str,
) {
    let mut extra_completed = Vec::new();
    let drain_deadline = tokio::time::Instant::now() + Duration::from_millis(200);
    loop {
        let remaining = drain_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match timeout(remaining, started_proxy.session_receiver.recv()).await {
            Ok(Some(s)) if s.summary.status_code != 0 => extra_completed.push(s),
            _ => break,
        }
    }
    assert!(
        extra_completed.is_empty(),
        "{context}: expected no duplicate completed sessions, got statuses: {:?}",
        extra_completed
            .iter()
            .map(|s| s.summary.status_code)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn ws_upgrade_upstream_connect_failure_emits_502_not_499() {
    // Use a port that is not listening (allocate_unused_port opens and
    // immediately closes, so the port is free but nobody is accepting).
    let dead_port = allocate_unused_port();

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let (response_text, completed_session) =
        send_ws_upgrade_via_proxy(proxy_port, dead_port, &mut started_proxy).await;

    // The proxy response should be 502 Bad Gateway.
    assert!(
        response_text.contains("502"),
        "expected 502 response, got: {response_text}"
    );

    // The completed session must be 502 — NOT 499 (client cancelled).
    assert_eq!(
        completed_session.summary.status_code, 502,
        "expected 502 session, got {}",
        completed_session.summary.status_code
    );

    // No duplicate completed sessions (e.g. no 499 from guard).
    assert_no_duplicate_completed_sessions(&mut started_proxy, "ws_connect_failure").await;

    started_proxy.server_handle.shutdown().await;
}

// P1-2: dial → TLS → write upgrade request → read response head must be
// bounded as a whole. An upstream that accepts the TCP connection but never
// responds previously left the upgrade future Pending forever (pinning a
// connection permit); it must now fail within the upstream request timeout
// and surface as a 502 session, like the CONNECT blind-tunnel path.
#[tokio::test]
async fn ws_upgrade_hanging_upstream_times_out_and_emits_502() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _timeout_guard =
        override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_millis(400));

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    // Half-open/stalled peer: accept the connection, then neither read nor
    // respond for the lifetime of the test.
    let upstream_task = tokio::spawn(async move {
        let (_stream, _) = upstream_listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let started_at = tokio::time::Instant::now();
    let (response_text, completed_session) =
        send_ws_upgrade_via_proxy(proxy_port, upstream_port, &mut started_proxy).await;
    let elapsed = started_at.elapsed();

    assert!(
        response_text.contains("502"),
        "expected 502 response, got: {response_text}"
    );
    assert_eq!(
        completed_session.summary.status_code, 502,
        "expected 502 session, got {}",
        completed_session.summary.status_code
    );
    // The upgrade must fail within the overridden timeout, not hang until the
    // helper's 3s client read deadline.
    assert!(
        elapsed < Duration::from_secs(2),
        "upgrade must time out within the upstream deadline, took {elapsed:?}"
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

// ---------------------------------------------------------------------------
// P1-2: streaming request bodies over the 20 MiB capture limit
// ---------------------------------------------------------------------------

/// 21 MiB upload: one MiB past the 20 MiB capture cap.
const UPLOAD_TOTAL_OVER_LIMIT: usize = MAX_CAPTURED_BODY_BYTES + 1024 * 1024;
const UPLOAD_WRITE_CHUNK_BYTES: usize = 64 * 1024;

/// Deterministic, valid-UTF-8 payload pattern so the capture can be inspected
/// as text and verified byte-for-byte without random data.
fn upload_pattern_byte(index: usize) -> u8 {
    b'a' + (index % 26) as u8
}

fn upload_chunk(offset: usize, len: usize) -> Vec<u8> {
    (0..len).map(|i| upload_pattern_byte(offset + i)).collect()
}

fn upload_fnv1a(data: &[u8], mut hash: u64) -> u64 {
    for &byte in data {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn expected_upload_hash(total: usize) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    let mut offset = 0usize;
    while offset < total {
        let len = (total - offset).min(UPLOAD_WRITE_CHUNK_BYTES);
        hash = upload_fnv1a(&upload_chunk(offset, len), hash);
        offset += len;
    }
    hash
}

/// Verify a buffered upload byte-for-byte against the deterministic pattern
/// while streaming it through, returning only the summary.
fn verify_upload_chunk_into(
    data: &[u8],
    received: &mut usize,
    mismatches: &mut usize,
    fnv: &mut u64,
) {
    for &byte in data {
        if byte != upload_pattern_byte(*received) {
            *mismatches += 1;
        }
        *fnv ^= byte as u64;
        *fnv = fnv.wrapping_mul(0x100000001b3);
        *received += 1;
    }
}

#[derive(Debug)]
struct MockUploadOutcome {
    content_length: Option<usize>,
    chunked: bool,
    received: usize,
    mismatches: usize,
    fnv: u64,
}

/// Minimal mock upstream: reads one request (Content-Length or chunked),
/// verifies its body against the upload pattern, and answers 200 with a fixed
/// body. Returns framing + byte-verification evidence to the test.
async fn read_and_verify_upload(stream: &mut TcpStream, response_body: &str) -> MockUploadOutcome {
    use tokio::io::{AsyncBufReadExt, BufReader};

    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await.unwrap();
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.unwrap();
        assert!(n > 0, "mock upstream saw EOF while reading request headers");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    let chunked = header("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let content_length = header("content-length").and_then(|value| value.parse::<usize>().ok());

    let mut received = 0usize;
    let mut mismatches = 0usize;
    let mut fnv = 0xcbf29ce484222325u64;
    if chunked {
        loop {
            let mut size_line = String::new();
            reader.read_line(&mut size_line).await.unwrap();
            let size_text = size_line.trim().split(';').next().unwrap_or("0").trim();
            let size = usize::from_str_radix(size_text, 16)
                .unwrap_or_else(|error| panic!("bad chunk size {size_text:?}: {error}"));
            if size == 0 {
                loop {
                    let mut trailer = String::new();
                    let n = reader.read_line(&mut trailer).await.unwrap();
                    if n == 0 || trailer.trim_end_matches(['\r', '\n']).is_empty() {
                        break;
                    }
                }
                break;
            }
            let mut remaining = size;
            let mut buf = [0u8; 16 * 1024];
            while remaining > 0 {
                let n = remaining.min(buf.len());
                reader.read_exact(&mut buf[..n]).await.unwrap();
                verify_upload_chunk_into(&buf[..n], &mut received, &mut mismatches, &mut fnv);
                remaining -= n;
            }
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf).await.unwrap();
            assert_eq!(&crlf, b"\r\n");
        }
    } else if let Some(length) = content_length {
        let mut remaining = length;
        let mut buf = [0u8; 16 * 1024];
        while remaining > 0 {
            let n = remaining.min(buf.len());
            reader.read_exact(&mut buf[..n]).await.unwrap();
            verify_upload_chunk_into(&buf[..n], &mut received, &mut mismatches, &mut fnv);
            remaining -= n;
        }
    }

    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        response_body.len(),
        response_body
    );
    reader
        .get_mut()
        .write_all(response.as_bytes())
        .await
        .unwrap();
    reader.get_mut().flush().await.unwrap();
    MockUploadOutcome {
        content_length,
        chunked,
        received,
        mismatches,
        fnv,
    }
}

/// Send an upload through the proxy. Writes are tolerated to fail after an
/// early rejection (a 413/408 may close the connection while the client is
/// still writing); the response bytes received before EOF/reset are returned.
async fn send_upload_request(
    proxy_port: u16,
    upstream_port: u16,
    total: usize,
    chunked: bool,
    // `(every_n_chunks, delay)`: sleep after every Nth written chunk.
    chunk_delay: Option<(usize, Duration)>,
) -> String {
    let target_url = format!("http://127.0.0.1:{upstream_port}/upload");
    let host_header = format!("127.0.0.1:{upstream_port}");
    send_upload_request_to(
        proxy_port,
        &target_url,
        &host_header,
        total,
        chunked,
        chunk_delay,
    )
    .await
}

/// Same as [`send_upload_request`] but with an explicit absolute-form target
/// URL / Host header (used for the h2-over-TLS upstream test).
async fn send_upload_request_to(
    proxy_port: u16,
    target_url: &str,
    host_header: &str,
    total: usize,
    chunked: bool,
    chunk_delay: Option<(usize, Duration)>,
) -> String {
    let client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let (mut reader, mut writer) = client.into_split();
    let target_url = target_url.to_string();
    let host_header = host_header.to_string();
    let head = if chunked {
        format!(
            "POST {target_url} HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Content-Type: text/plain\r\n\
             Transfer-Encoding: chunked\r\n\
             Connection: close\r\n\
             \r\n"
        )
    } else {
        format!(
            "POST {target_url} HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Content-Type: text/plain\r\n\
             Content-Length: {total}\r\n\
             Connection: close\r\n\
             \r\n"
        )
    };
    // Write and read concurrently: an early 413/408 can close the connection
    // while the client is still sending, and a full-duplex client must read the
    // response that was already sent instead of losing it to a reset.
    let write_task = tokio::spawn(async move {
        if writer.write_all(head.as_bytes()).await.is_err() {
            return writer;
        }
        let mut offset = 0usize;
        while offset < total {
            let len = (total - offset).min(UPLOAD_WRITE_CHUNK_BYTES);
            let chunk = upload_chunk(offset, len);
            let write_result = if chunked {
                let size_header = format!("{len:x}\r\n");
                async {
                    writer.write_all(size_header.as_bytes()).await?;
                    writer.write_all(&chunk).await?;
                    writer.write_all(b"\r\n").await
                }
                .await
            } else {
                writer.write_all(&chunk).await
            };
            if write_result.is_err() {
                // An early 413/408 can close the connection before the client
                // finishes writing; the response is still readable.
                break;
            }
            offset += len;
            if let Some((every_n_chunks, delay)) = chunk_delay {
                // Windows timer granularity is ~15.6 ms, so sleeping on every
                // 64 KiB chunk would overshoot a seconds-scale test budget;
                // throttle only every Nth chunk instead.
                if (offset / UPLOAD_WRITE_CHUNK_BYTES).is_multiple_of(every_n_chunks) {
                    sleep(delay).await;
                }
            }
        }
        if chunked && offset >= total {
            let _ = writer.write_all(b"0\r\n\r\n").await;
        }
        let _ = writer.flush().await;
        // Keep the write half alive until the response has been read: dropping
        // it half-closes the TCP socket, which can make the server tear down
        // the still-active request. The caller holds the returned half.
        writer
    });

    let mut response_bytes = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => response_bytes.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    let _write_half_guard = match write_task.await {
        Ok(writer) => Some(writer),
        Err(error) => {
            eprintln!("upload test client write task failed: {error}");
            None
        }
    };
    String::from_utf8_lossy(&response_bytes).to_string()
}

/// Send a request whose body is only slightly over the capture cap and write
/// the whole body before reading the response. This mirrors the legacy 413
/// client shape: because the proxy rejects as soon as the cap is crossed,
/// keeping the unread remainder tiny lets the client observe the 413 instead
/// of a reset triggered by closing a socket with unread request bytes.
async fn send_legacy_over_limit_upload(
    proxy_port: u16,
    upstream_port: u16,
    total: usize,
) -> String {
    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let head = format!(
        "POST http://127.0.0.1:{upstream_port}/upload HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Content-Type: text/plain\r\n\
         Content-Length: {total}\r\n\
         Connection: close\r\n\
         \r\n"
    );
    client.write_all(head.as_bytes()).await.unwrap();
    let chunk = vec![b'a'; 1024 * 1024];
    let mut sent = 0usize;
    while sent < total {
        let n = (total - sent).min(chunk.len());
        client.write_all(&chunk[..n]).await.unwrap();
        sent += n;
    }
    client.flush().await.unwrap();
    let mut response_bytes = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match client.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => response_bytes.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&response_bytes).to_string()
}

/// Send a request that declares a 21 MiB body but writes only `send_body`
/// bytes before reading the response. Used by tests that expect the proxy to
/// answer before the upload completes (an early 413 or a mapped dial failure):
/// writing the full body concurrently would let the server's reset discard the
/// response on Windows.
async fn send_oversized_upload_prefix(
    proxy_port: u16,
    upstream_port: u16,
    total: usize,
    send_body: usize,
) -> String {
    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let head = format!(
        "POST http://127.0.0.1:{upstream_port}/upload HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Content-Type: text/plain\r\n\
         Content-Length: {total}\r\n\
         Connection: close\r\n\
         \r\n"
    );
    client.write_all(head.as_bytes()).await.unwrap();
    let mut offset = 0usize;
    while offset < send_body {
        let len = (send_body - offset).min(UPLOAD_WRITE_CHUNK_BYTES);
        client.write_all(&upload_chunk(offset, len)).await.unwrap();
        offset += len;
    }
    client.flush().await.unwrap();
    let mut response_bytes = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match client.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => response_bytes.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&response_bytes).to_string()
}

/// Start a TLS + HTTP/2 (ALPN `h2`) mock upstream that accepts one connection,
/// never reads the request body and never answers. The 65 KiB h2 flow-control
/// window is never replenished, so hyper's h2 client stops polling the request
/// body — exactly the case where only the send-phase `ClientBodyRead` safety
/// net can detect a stalled upload.
///
/// Returns the TLS port and the accept/serve task (abort it at test end).
async fn spawn_h2_tls_unresponsive_upstream() -> (u16, tokio::task::JoinHandle<()>) {
    let root_ca = aiproxy_tls_manager::RootCaPair::generate().unwrap();
    let storage = Arc::new(aiproxy_tls_manager::CertStorage::new_in_temp_dir());
    // Pre-generate and cache the "localhost" leaf certificate outside the
    // proxy's tight timeout budget, so the test measures upload/timeout
    // behaviour rather than cold cert signing.
    let _warm_cert = storage
        .get_or_create_host_certified_key(&root_ca, "127.0.0.1")
        .expect("warm loopback leaf certificate");
    let server_config = root_ca
        .create_server_config_for_host(&storage, Some(vec![b"h2".to_vec()]), Some("127.0.0.1"))
        .expect("h2 test server config");
    let acceptor = tokio_rustls::TlsAcceptor::from(server_config);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let Ok((tcp, _peer)) = listener.accept().await else {
            return;
        };
        let Ok(tls) = acceptor.accept(tcp).await else {
            return;
        };
        let io = hyper_util::rt::TokioIo::new(tls);
        let service =
            hyper::service::service_fn(|req: hyper::Request<hyper::body::Incoming>| async move {
                // Keep the request (and its unpolled body) alive: never read the
                // body frames and never send a response, so the h2 flow-control
                // window is never replenished.
                let _req = req;
                std::future::pending::<
                    Result<
                        hyper::Response<http_body_util::Full<bytes::Bytes>>,
                        std::convert::Infallible,
                    >,
                >()
                .await
            });
        let _ = hyper::server::conn::http2::Builder::new(hyper_util::rt::TokioExecutor::new())
            .serve_connection(io, service)
            .await;
    });
    (port, task)
}

/// Collect session details until a terminal record (status != 0) arrives,
/// skipping the pending record emitted before forwarding.
async fn wait_for_terminal_session(
    proxy: &mut StartedProxyServer,
    context: &str,
) -> ProxySessionDetail {
    timeout(Duration::from_secs(15), async {
        loop {
            let session = proxy.session_receiver.recv().await.unwrap_or_else(|| {
                panic!("{context}: session channel closed before a terminal record")
            });
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{context}: timed out waiting for a terminal session"))
}

fn upload_gate_request(method: &str, url: &str) -> ParsedProxyRequest {
    ParsedProxyRequest {
        body: Vec::new(),
        body_size_bytes: 0,
        body_truncated: false,
        client_address: None,
        headers: HeaderMap::new(),
        host: "example.test".to_string(),
        method: Method::from_bytes(method.as_bytes()).unwrap(),
        path: "/".to_string(),
        protocol: "http".to_string(),
        query_params: Vec::new(),
        raw_request: String::new(),
        request_headers: Vec::new(),
        request_id: "upload-gate".to_string(),
        url: Url::parse(url).unwrap(),
        tls_cipher_suite: None,
        tls_protocol: None,
    }
}

fn upload_gate_rewrite_rule(id: &str, stage: &str, url_pattern: &str) -> RewriteRule {
    RewriteRule {
        actions: None,
        id: id.to_string(),
        enabled: true,
        name: id.to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: stage.to_string(),
            url_pattern: url_pattern.to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        payload: json!({
            "headerName": "x-upload-gate",
            "operation": "set",
            "target": "request",
            "value": "1",
        }),
        workspace_id: "default".to_string(),
    }
}

fn upload_gate_map_rule(
    id: &str,
    mode: &str,
    source_pattern: &str,
    target_value: &str,
    priority: u32,
) -> MapRule {
    MapRule {
        id: id.to_string(),
        enabled: true,
        mode: mode.to_string(),
        name: id.to_string(),
        note: None,
        preserve_path: true,
        preserve_query: false,
        priority,
        source_pattern: source_pattern.to_string(),
        target_value: target_value.to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    }
}

/// Build a compiled script rule for the upload-gate tests: request-stage,
/// response-stage, or both entrypoints, matching `POST .../upload`.
fn upload_gate_script_rule(
    id: &str,
    stage: &str,
    on_request: bool,
    on_response: bool,
) -> crate::CompiledScriptRule {
    upload_gate_script_rule_for_url(id, stage, "upload", on_request, on_response)
}

fn upload_gate_script_rule_for_url(
    id: &str,
    stage: &str,
    url_pattern: &str,
    on_request: bool,
    on_response: bool,
) -> crate::CompiledScriptRule {
    let mut source = String::new();
    if on_request {
        source.push_str(
            "export function onRequest(ctx: { request: { setHeader: (name: string, value: string) => void } }) { ctx.request.setHeader(\"x-script-request\", \"1\"); }\n",
        );
    }
    if on_response {
        source.push_str(
            "export function onResponse(ctx: { response: { setHeader: (name: string, value: string) => void } }) { ctx.response.setHeader(\"x-script-response\", \"1\"); }\n",
        );
    }
    crate::compile_script_rule(crate::ScriptRule {
        id: id.to_string(),
        workspace_id: "default".to_string(),
        name: id.to_string(),
        note: None,
        enabled: true,
        priority: 10,
        r#match: crate::ScriptRuleMatch {
            url_pattern: url_pattern.to_string(),
            methods: vec!["POST".to_string()],
            stage: stage.to_string(),
            match_type: None,
        },
        language: crate::ScriptRuleLanguage::TypeScript,
        source_type: crate::ScriptRuleSourceType::Inline,
        source_code: source,
        source_path: None,
        entrypoints: crate::ScriptEntrypoints {
            on_request,
            on_response,
        },
    })
    .expect("upload gate test script must compile")
}

#[test]
fn request_body_mode_gate_blocks_matching_request_stage_rules() {
    // Any enabled request-stage rewrite rule keeps the buffered path, even
    // when the rule only touches headers (conservative, mirrors the response
    // gate). A response-stage-only rule does not.
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(upload_gate_rewrite_rule(
        "upload-request-rewrite",
        "request",
        "upload",
    ));
    let snapshot = super::capture_rule_snapshot(&Some(Arc::clone(&rewrite)), &None);
    let request = upload_gate_request("POST", "http://example.test/upload");
    let mode = crate::request_stream::request_body_mode_for_request(
        &request, false, "default", &snapshot, &None, &None, &None,
    );
    assert!(!mode.allows_streaming());
    assert!(
        mode.reason().contains("rewrite"),
        "reason: {}",
        mode.reason()
    );

    let response_only = Arc::new(RewriteManager::new());
    response_only.save_rule(upload_gate_rewrite_rule(
        "upload-response-rewrite",
        "response",
        "upload",
    ));
    let response_snapshot = super::capture_rule_snapshot(&Some(response_only), &None);
    let other_request = upload_gate_request("POST", "http://example.test/upload");
    let mode = crate::request_stream::request_body_mode_for_request(
        &other_request,
        false,
        "default",
        &response_snapshot,
        &None,
        &None,
        &None,
    );
    assert!(
        mode.allows_streaming(),
        "a response-stage rewrite must not force request-body buffering"
    );
}

#[test]
fn request_body_mode_gate_blocks_response_stage_script_to_protect_request_body() {
    // A response-stage script's onResponse hook also receives the captured
    // request body (e.g. for HMAC/signature checks). Streaming would hand it
    // only a 20 MiB prefix, so any matching response-stage script rule must
    // keep the full-body buffered path.
    let script = Arc::new(crate::ScriptManager::new());
    script.save_rule(upload_gate_script_rule(
        "upload-response-script",
        "response",
        false,
        true,
    ));
    let snapshot = super::capture_rule_snapshot(&None, &None);
    let request = upload_gate_request("POST", "http://example.test/upload");
    let mode = crate::request_stream::request_body_mode_for_request(
        &request,
        false,
        "default",
        &snapshot,
        &Some(Arc::clone(&script)),
        &None,
        &None,
    );
    assert!(!mode.allows_streaming());
    assert!(
        mode.reason().contains("response script"),
        "reason: {}",
        mode.reason()
    );

    // A response-stage script rule matching a different URL must not block an
    // otherwise eligible upload.
    let other_request = upload_gate_request("POST", "http://example.test/other");
    let mode = crate::request_stream::request_body_mode_for_request(
        &other_request,
        false,
        "default",
        &snapshot,
        &Some(script),
        &None,
        &None,
    );
    assert!(
        mode.allows_streaming(),
        "a response script for another URL must not force request-body buffering"
    );
}

#[test]
fn request_body_mode_gate_blocks_map_script_breakpoint_and_request_throttle() {
    // Map Local rule.
    let map = Arc::new(MapManager::new());
    map.save_rule(MapRule {
        id: "upload-map".to_string(),
        enabled: true,
        mode: "local".to_string(),
        name: "Map upload".to_string(),
        note: None,
        preserve_path: false,
        preserve_query: false,
        priority: 10,
        source_pattern: "upload".to_string(),
        target_value: "/tmp/aiproxy-upload-gate".to_string(),
        match_type: None,
        workspace_id: "default".to_string(),
    });
    let snapshot = super::capture_rule_snapshot(&None, &Some(Arc::clone(&map)));
    let request = upload_gate_request("POST", "http://example.test/upload");
    let mode = crate::request_stream::request_body_mode_for_request(
        &request, false, "default", &snapshot, &None, &None, &None,
    );
    assert!(!mode.allows_streaming());
    assert!(
        mode.reason().contains("Map Local"),
        "reason: {}",
        mode.reason()
    );

    // Request-stage script rule.
    let script = Arc::new(crate::ScriptManager::new());
    let compiled = crate::compile_script_rule(crate::ScriptRule {
        id: "upload-script".to_string(),
        workspace_id: "default".to_string(),
        name: "Upload script".to_string(),
        note: None,
        enabled: true,
        priority: 10,
        r#match: crate::ScriptRuleMatch {
            url_pattern: "upload".to_string(),
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            match_type: None,
        },
        language: crate::ScriptRuleLanguage::TypeScript,
        source_type: crate::ScriptRuleSourceType::Inline,
        source_code: "export function onRequest(ctx: { request: { setHeader: (name: string, value: string) => void } }) { ctx.request.setHeader(\"x-script\", \"1\"); }".to_string(),
        source_path: None,
        entrypoints: crate::ScriptEntrypoints {
            on_request: true,
            on_response: false,
        },
    })
    .expect("gate test script must compile");
    script.save_rule(compiled);
    let snapshot = super::capture_rule_snapshot(&None, &None);
    let request = upload_gate_request("POST", "http://example.test/upload");
    let mode = crate::request_stream::request_body_mode_for_request(
        &request,
        false,
        "default",
        &snapshot,
        &Some(Arc::clone(&script)),
        &None,
        &None,
    );
    assert!(!mode.allows_streaming());
    assert!(
        mode.reason().contains("script"),
        "reason: {}",
        mode.reason()
    );

    // Request-stage breakpoint rule.
    let breakpoints = Arc::new(BreakpointManager::new());
    breakpoints.set_rules(vec![BreakpointRule {
        id: "upload-breakpoint".to_string(),
        enabled: true,
        url_pattern: "upload".to_string(),
        methods: vec!["POST".to_string()],
        stage: BreakpointStage::Request,
        match_type: None,
    }]);
    let request = upload_gate_request("POST", "http://example.test/upload");
    let mode = crate::request_stream::request_body_mode_for_request(
        &request,
        false,
        "default",
        &snapshot,
        &None,
        &Some(Arc::clone(&breakpoints)),
        &None,
    );
    assert!(!mode.allows_streaming());
    assert!(
        mode.reason().contains("breakpoint"),
        "reason: {}",
        mode.reason()
    );

    // Request-stage throttle selection, vs a response-only selection.
    let throttle = Arc::new(ThrottleManager::new());
    throttle.save_profile(ThrottleProfileData {
        id: "upload-profile".to_string(),
        download_kbps: 1024,
        enabled: true,
        latency_ms: 0,
        name: "Upload profile".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 1024,
        workspace_id: "default".to_string(),
    });
    let request = upload_gate_request("POST", "http://example.test/upload");
    throttle.save_rule(ThrottleRuleData {
        id: "upload-throttle-response".to_string(),
        enabled: true,
        methods: vec!["POST".to_string()],
        name: "Response-only throttle".to_string(),
        note: None,
        priority: 10,
        profile_id: "upload-profile".to_string(),
        stage: "response".to_string(),
        url_pattern: "upload".to_string(),
        workspace_id: "default".to_string(),
        match_type: None,
    });
    let selection =
        super::throttle_selection_for_request(&Some(Arc::clone(&throttle)), "default", &request);
    let mode = crate::request_stream::request_body_mode_for_request(
        &request, false, "default", &snapshot, &None, &None, &selection,
    );
    assert!(
        mode.allows_streaming(),
        "a response-only throttle must not force request-body buffering"
    );

    throttle.save_rule(ThrottleRuleData {
        id: "upload-throttle-request".to_string(),
        enabled: true,
        methods: vec!["POST".to_string()],
        name: "Request throttle".to_string(),
        note: None,
        priority: 20,
        profile_id: "upload-profile".to_string(),
        stage: "request".to_string(),
        url_pattern: "upload".to_string(),
        workspace_id: "default".to_string(),
        match_type: None,
    });
    let selection =
        super::throttle_selection_for_request(&Some(Arc::clone(&throttle)), "default", &request);
    let request = upload_gate_request("POST", "http://example.test/upload");
    let mode = crate::request_stream::request_body_mode_for_request(
        &request, false, "default", &snapshot, &None, &None, &selection,
    );
    assert!(!mode.allows_streaming());
    assert!(
        mode.reason().contains("throttle"),
        "reason: {}",
        mode.reason()
    );
}

#[test]
fn request_body_mode_allows_pure_remote_map_but_guards_mapped_target_rules() {
    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-remote",
        "remote",
        "example.test/upload",
        "http://target.test/mapped",
        10,
    ));
    let map_snapshot = super::capture_rule_snapshot(&None, &Some(Arc::clone(&map)));
    let request = upload_gate_request("POST", "http://example.test/upload");
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &map_snapshot,
        &None,
        &None,
        &None,
        &None,
    );
    assert!(
        mode.allows_streaming(),
        "a valid pure Map Remote must keep streaming: {}",
        mode.reason()
    );

    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(upload_gate_rewrite_rule(
        "upload-request-rewrite",
        "request",
        "upload",
    ));
    let rewrite_snapshot = super::capture_rule_snapshot(&Some(rewrite), &Some(Arc::clone(&map)));
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &rewrite_snapshot,
        &None,
        &None,
        &None,
        &None,
    );
    assert!(
        !mode.allows_streaming(),
        "request-stage rewrite must stay buffered even with Map Remote"
    );
    assert!(
        mode.reason().contains("rewrite"),
        "reason: {}",
        mode.reason()
    );

    let request_script = Arc::new(crate::ScriptManager::new());
    request_script.save_rule(upload_gate_script_rule_for_url(
        "mapped-request-script",
        "request",
        "target.test/mapped",
        true,
        false,
    ));
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &map_snapshot,
        &Some(request_script),
        &None,
        &None,
        &None,
    );
    assert!(
        !mode.allows_streaming(),
        "a request script matching the mapped target must keep the buffered path"
    );
    assert!(
        mode.reason().contains("script"),
        "reason: {}",
        mode.reason()
    );

    let response_script = Arc::new(crate::ScriptManager::new());
    response_script.save_rule(upload_gate_script_rule_for_url(
        "mapped-response-script",
        "response",
        "target.test/mapped",
        false,
        true,
    ));
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &map_snapshot,
        &Some(response_script),
        &None,
        &None,
        &None,
    );
    assert!(
        !mode.allows_streaming(),
        "a response script matching the mapped target observes the request body and must keep buffering"
    );
    assert!(
        mode.reason().contains("response script"),
        "reason: {}",
        mode.reason()
    );

    let breakpoints = Arc::new(BreakpointManager::new());
    breakpoints.set_rules(vec![BreakpointRule {
        id: "mapped-breakpoint".to_string(),
        enabled: true,
        url_pattern: "target.test/mapped".to_string(),
        methods: vec!["POST".to_string()],
        stage: BreakpointStage::Request,
        match_type: None,
    }]);
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &map_snapshot,
        &None,
        &Some(breakpoints),
        &None,
        &None,
    );
    assert!(
        !mode.allows_streaming(),
        "a request breakpoint matching the mapped target must keep the buffered path"
    );
    assert!(
        mode.reason().contains("breakpoint"),
        "reason: {}",
        mode.reason()
    );

    let invalid_map = Arc::new(MapManager::new());
    invalid_map.save_rule(upload_gate_map_rule(
        "upload-map-invalid",
        "remote",
        "example.test/upload",
        "not a valid url",
        10,
    ));
    let invalid_snapshot = super::capture_rule_snapshot(&None, &Some(invalid_map));
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &invalid_snapshot,
        &None,
        &None,
        &None,
        &None,
    );
    assert!(
        !mode.allows_streaming(),
        "a Map Remote whose candidate cannot be built must fall back to the buffered gate"
    );
    assert!(
        mode.reason().contains("Map Remote"),
        "reason: {}",
        mode.reason()
    );

    let mixed = Arc::new(MapManager::new());
    mixed.save_rule(upload_gate_map_rule(
        "mixed-remote",
        "remote",
        "example.test/upload",
        "http://target.test/mapped",
        30,
    ));
    mixed.save_rule(upload_gate_map_rule(
        "mixed-local",
        "local",
        "example.test/upload",
        "/tmp/mixed-local",
        20,
    ));
    let mixed_snapshot = super::capture_rule_snapshot(&None, &Some(Arc::clone(&mixed)));
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &mixed_snapshot,
        &None,
        &None,
        &None,
        &None,
    );
    assert!(
        mode.allows_streaming(),
        "the highest-priority Map Remote winner must be used"
    );

    mixed.save_rule(upload_gate_map_rule(
        "mixed-local-wins",
        "local",
        "example.test/upload",
        "/tmp/mixed-local-wins",
        40,
    ));
    let mixed_snapshot = super::capture_rule_snapshot(&None, &Some(mixed));
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &mixed_snapshot,
        &None,
        &None,
        &None,
        &None,
    );
    assert!(
        !mode.allows_streaming(),
        "a higher-priority Map Local winner must keep the buffered path"
    );
    assert!(
        mode.reason().contains("Map Local"),
        "reason: {}",
        mode.reason()
    );
}

#[test]
fn request_body_mode_recomputes_throttle_selection_on_mapped_target() {
    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-remote-throttle",
        "remote",
        "example.test/upload",
        "http://target.test/mapped",
        10,
    ));
    let snapshot = super::capture_rule_snapshot(&None, &Some(map));
    let request = upload_gate_request("POST", "http://example.test/upload");

    let response_only = Arc::new(ThrottleManager::new());
    response_only.save_profile(ThrottleProfileData {
        id: "mapped-response-profile".to_string(),
        download_kbps: 1024,
        enabled: true,
        latency_ms: 0,
        name: "Mapped response profile".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 1024,
        workspace_id: "default".to_string(),
    });
    response_only.save_rule(ThrottleRuleData {
        id: "mapped-response-throttle".to_string(),
        enabled: true,
        methods: vec!["POST".to_string()],
        name: "Mapped response throttle".to_string(),
        note: None,
        priority: 10,
        profile_id: "mapped-response-profile".to_string(),
        stage: "response".to_string(),
        url_pattern: "target.test/mapped".to_string(),
        workspace_id: "default".to_string(),
        match_type: None,
    });
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &snapshot,
        &None,
        &None,
        &None,
        &Some(response_only),
    );
    assert!(
        mode.allows_streaming(),
        "a response-only throttle on the mapped target must not force request buffering"
    );

    let request_throttle = Arc::new(ThrottleManager::new());
    request_throttle.save_profile(ThrottleProfileData {
        id: "mapped-request-profile".to_string(),
        download_kbps: 1024,
        enabled: true,
        latency_ms: 0,
        name: "Mapped request profile".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 1024,
        workspace_id: "default".to_string(),
    });
    request_throttle.save_rule(ThrottleRuleData {
        id: "mapped-request-throttle".to_string(),
        enabled: true,
        methods: vec!["POST".to_string()],
        name: "Mapped request throttle".to_string(),
        note: None,
        priority: 10,
        profile_id: "mapped-request-profile".to_string(),
        stage: "request".to_string(),
        url_pattern: "target.test/mapped".to_string(),
        workspace_id: "default".to_string(),
        match_type: None,
    });
    let mode = crate::request_stream::request_body_mode_for_request_with_throttle_manager(
        &request,
        false,
        "default",
        &snapshot,
        &None,
        &None,
        &None,
        &Some(request_throttle),
    );
    assert!(
        !mode.allows_streaming(),
        "a request throttle matching the mapped target must keep the buffered path"
    );
    assert!(
        mode.reason().contains("throttle"),
        "reason: {}",
        mode.reason()
    );
}

#[tokio::test]
async fn request_body_over_capture_limit_streams_to_upstream_and_truncates_capture() {
    // Serialize with every test that arms process-global timeout overrides
    // (ClientBodyRead / UpstreamRequest): this upload relies on the defaults.
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        read_and_verify_upload(&mut stream, "upload-ok").await
    });

    let mut proxy = start_plain_proxy_for_pool_test().await;
    let proxy_port = proxy.bound_port;
    let total = UPLOAD_TOTAL_OVER_LIMIT;

    let response = timeout(
        Duration::from_secs(30),
        send_upload_request(proxy_port, upstream_port, total, false, None),
    )
    .await
    .expect("oversized upload through proxy timed out");
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "expected the upstream 200 through the proxy, got: {response:?}"
    );
    assert!(
        response.ends_with("upload-ok"),
        "unexpected response: {response:?}"
    );

    let outcome = timeout(Duration::from_secs(10), upstream_task)
        .await
        .expect("mock upstream did not finish")
        .unwrap();
    assert_eq!(
        outcome.received, total,
        "upstream must receive the complete 21 MiB request body"
    );
    assert_eq!(
        outcome.mismatches, 0,
        "upstream bytes must match the original upload byte-for-byte"
    );
    assert_eq!(outcome.fnv, expected_upload_hash(total));
    assert_eq!(
        outcome.content_length,
        Some(total),
        "the declared Content-Length must be preserved on the upstream request"
    );
    assert!(!outcome.chunked);

    let session = wait_for_terminal_session(&mut proxy, "oversized Content-Length upload").await;
    assert_eq!(session.summary.status_code, 200);
    let request_body = session
        .request_body
        .as_ref()
        .expect("terminal session must carry the captured request prefix");
    assert!(
        request_body.truncated,
        "a request body over the capture cap must be marked truncated"
    );
    assert_eq!(
        request_body.size_bytes, total,
        "the request body's sizeBytes must be the full wire size, not the prefix length"
    );
    let captured = request_body
        .read_bytes()
        .expect("captured request prefix must be readable");
    assert_eq!(captured.len(), MAX_CAPTURED_BODY_BYTES);
    assert_eq!(
        captured,
        upload_chunk(0, MAX_CAPTURED_BODY_BYTES),
        "captured request body must be exactly the first 20 MiB"
    );
    assert_eq!(
        request_body.inline_text().map(|text| text.len()),
        Some(MAX_CAPTURED_BODY_BYTES)
    );

    assert_no_duplicate_completed_sessions(&mut proxy, "oversized Content-Length upload").await;
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn chunked_request_body_over_capture_limit_streams_and_truncates_capture() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        read_and_verify_upload(&mut stream, "chunked-upload-ok").await
    });

    let mut proxy = start_plain_proxy_for_pool_test().await;
    let proxy_port = proxy.bound_port;
    let total = UPLOAD_TOTAL_OVER_LIMIT;

    let response = timeout(
        Duration::from_secs(30),
        send_upload_request(proxy_port, upstream_port, total, true, None),
    )
    .await
    .expect("oversized chunked upload through proxy timed out");
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "expected the upstream 200 through the proxy, got: {response:?}"
    );
    assert!(response.ends_with("chunked-upload-ok"));

    let outcome = timeout(Duration::from_secs(10), upstream_task)
        .await
        .expect("mock upstream did not finish")
        .unwrap();
    assert_eq!(
        outcome.received, total,
        "upstream must receive the complete 21 MiB chunked request body"
    );
    assert_eq!(outcome.mismatches, 0, "chunked upload bytes must be intact");
    assert_eq!(outcome.fnv, expected_upload_hash(total));
    assert!(
        outcome.chunked,
        "an unknown-length upload must stay chunked upstream (no invented Content-Length)"
    );
    assert_eq!(outcome.content_length, None);

    let session = wait_for_terminal_session(&mut proxy, "oversized chunked upload").await;
    assert_eq!(session.summary.status_code, 200);
    let request_body = session
        .request_body
        .as_ref()
        .expect("terminal session must carry the captured request prefix");
    assert!(request_body.truncated);
    assert_eq!(request_body.size_bytes, total);
    let captured = request_body.read_bytes().unwrap();
    assert_eq!(captured.len(), MAX_CAPTURED_BODY_BYTES);
    assert_eq!(captured, upload_chunk(0, MAX_CAPTURED_BODY_BYTES));

    assert_no_duplicate_completed_sessions(&mut proxy, "oversized chunked upload").await;
    proxy.server_handle.shutdown().await;
}

/// Send a 21 MiB upload that the request-body gate must keep on the buffered
/// path, and prove the 413 plus the absence of any upstream connection.
async fn assert_oversized_upload_rejected_without_upstream_contact(
    managers: ProxyManagers,
    target_port: u16,
    original_listener: TcpListener,
    mapped_listener: Option<TcpListener>,
    expected_reason: &str,
    context: &str,
) -> ProxySessionDetail {
    let original_task = tokio::spawn(async move {
        timeout(Duration::from_millis(800), original_listener.accept())
            .await
            .is_ok()
    });
    let mapped_task = mapped_listener.map(|listener| {
        tokio::spawn(async move {
            timeout(Duration::from_millis(800), listener.accept())
                .await
                .is_ok()
        })
    });

    let mut proxy = start_plain_proxy_with_managers(managers).await;
    let response = timeout(
        Duration::from_secs(30),
        send_oversized_upload_prefix(
            proxy.bound_port,
            target_port,
            UPLOAD_TOTAL_OVER_LIMIT,
            MAX_CAPTURED_BODY_BYTES + 1024,
        ),
    )
    .await
    .unwrap_or_else(|_| panic!("{context}: timed out"));
    assert!(
        response.starts_with("HTTP/1.1 413"),
        "{context}: expected 413, got: {response:?}"
    );
    assert!(
        response.contains(expected_reason),
        "{context}: expected the 413 reason to contain {expected_reason:?}, got: {response:?}"
    );

    let original_touched = timeout(Duration::from_secs(3), original_task)
        .await
        .unwrap_or_else(|_| panic!("{context}: original-target watcher timed out"))
        .unwrap();
    assert!(
        !original_touched,
        "{context}: the original target must not receive the rejected upload"
    );
    if let Some(task) = mapped_task {
        let mapped_touched = timeout(Duration::from_secs(3), task)
            .await
            .unwrap_or_else(|_| panic!("{context}: mapped-target watcher timed out"))
            .unwrap();
        assert!(
            !mapped_touched,
            "{context}: the mapped target must not receive the rejected upload"
        );
    }

    let session = wait_for_terminal_session(&mut proxy, context).await;
    assert_eq!(session.summary.status_code, 413);
    assert!(
        session.request_body.is_none(),
        "{context}: the rejected body must not be recorded as a captured request"
    );
    assert!(
        session.map_traces.is_empty(),
        "{context}: a rejected upload must not record Map traces"
    );
    assert!(
        session.script_traces.is_empty(),
        "{context}: a rejected upload must not execute scripts"
    );

    assert_no_duplicate_completed_sessions(&mut proxy, context).await;
    proxy.server_handle.shutdown().await;
    session
}

async fn run_oversized_upload_with_pure_map_remote(chunked: bool) {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    let mapped_task = tokio::spawn(async move {
        let (mut stream, _) = mapped_listener.accept().await.unwrap();
        read_and_verify_upload(&mut stream, "mapped-upload-ok").await
    });
    let original_task = tokio::spawn(async move {
        timeout(Duration::from_millis(1200), original_listener.accept())
            .await
            .is_ok()
    });

    let map = Arc::new(MapManager::new());
    map.save_rule(MapRule {
        id: "upload-map-remote".to_string(),
        enabled: true,
        mode: "remote".to_string(),
        name: "Map upload to another upstream".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: false,
        priority: 10,
        source_pattern: format!("127.0.0.1:{original_port}/upload"),
        target_value: format!("http://127.0.0.1:{mapped_port}"),
        match_type: None,
        workspace_id: "default".to_string(),
    });
    let mut proxy = start_plain_proxy_with_managers(ProxyManagers {
        tls: None,
        breakpoint: None,
        rewrite: None,
        map: Some(map),
        script: None,
        throttle: None,
        dns: None,
    })
    .await;
    let proxy_port = proxy.bound_port;
    let total = UPLOAD_TOTAL_OVER_LIMIT;
    let target_url = format!("http://127.0.0.1:{original_port}/upload");
    let host_header = format!("127.0.0.1:{original_port}");

    let response = timeout(
        Duration::from_secs(30),
        send_upload_request_to(proxy_port, &target_url, &host_header, total, chunked, None),
    )
    .await
    .expect("mapped oversized upload through proxy timed out");
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "expected the mapped upstream 200 through the proxy, got: {response:?}"
    );
    assert!(
        response.ends_with("mapped-upload-ok"),
        "unexpected response: {response:?}"
    );

    let outcome = timeout(Duration::from_secs(10), mapped_task)
        .await
        .expect("mapped upstream did not finish")
        .unwrap();
    assert_eq!(
        outcome.received, total,
        "the mapped target must receive the complete upload"
    );
    assert_eq!(outcome.mismatches, 0, "mapped upload bytes must be intact");
    assert_eq!(outcome.fnv, expected_upload_hash(total));
    assert_eq!(
        outcome.content_length,
        if chunked { None } else { Some(total) },
        "framing must be preserved after Map Remote"
    );
    assert_eq!(outcome.chunked, chunked);

    let original_touched = timeout(Duration::from_secs(3), original_task)
        .await
        .expect("original-target watcher timed out")
        .unwrap();
    assert!(
        !original_touched,
        "the original target must not receive the mapped upload"
    );

    let session = wait_for_terminal_session(&mut proxy, "oversized mapped upload").await;
    assert_eq!(session.summary.status_code, 200);
    let request_body = session
        .request_body
        .as_ref()
        .expect("terminal session must carry the captured request prefix");
    assert!(request_body.truncated);
    assert_eq!(request_body.size_bytes, total);
    assert_eq!(
        request_body.read_bytes().unwrap(),
        upload_chunk(0, MAX_CAPTURED_BODY_BYTES)
    );
    assert_eq!(
        session.map_traces.len(),
        1,
        "Map Remote must be executed exactly once on the streaming path"
    );
    assert_eq!(session.map_traces[0].outcome, "success");
    assert_eq!(session.map_traces[0].mode, "remote");
    let expected_mapped_url = format!("http://127.0.0.1:{mapped_port}/upload");
    assert_eq!(
        session.map_traces[0].mapped_url.as_deref(),
        Some(expected_mapped_url.as_str())
    );

    assert_no_duplicate_completed_sessions(&mut proxy, "oversized mapped upload").await;
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn oversized_upload_with_pure_map_remote_streams_to_mapped_target_once() {
    run_oversized_upload_with_pure_map_remote(false).await;
}

#[tokio::test]
async fn chunked_oversized_upload_with_pure_map_remote_streams_to_mapped_target_once() {
    run_oversized_upload_with_pure_map_remote(true).await;
}

#[tokio::test]
async fn oversized_request_with_request_header_rewrite_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(upload_gate_rewrite_rule(
        "upload-header-rewrite",
        "request",
        "upload",
    ));
    let _ = assert_oversized_upload_rejected_without_upstream_contact(
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: Some(rewrite),
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
        upstream_port,
        upstream_listener,
        None,
        "matching request rewrite rule",
        "oversized header-rewrite upload",
    )
    .await;
}

#[tokio::test]
async fn oversized_map_remote_with_request_header_rewrite_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();

    let rewrite = Arc::new(RewriteManager::new());
    rewrite.save_rule(upload_gate_rewrite_rule(
        "upload-map-header-rewrite",
        "request",
        "upload",
    ));
    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-with-header-rewrite",
        "remote",
        &format!("127.0.0.1:{original_port}/upload"),
        &format!("http://127.0.0.1:{mapped_port}"),
        10,
    ));

    let _ = assert_oversized_upload_rejected_without_upstream_contact(
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: Some(rewrite),
            map: Some(map),
            script: None,
            throttle: None,
            dns: None,
        },
        original_port,
        original_listener,
        Some(mapped_listener),
        "matching request rewrite rule",
        "oversized mapped header-rewrite upload",
    )
    .await;
}

#[tokio::test]
async fn oversized_map_remote_with_mapped_request_breakpoint_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();

    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-with-breakpoint",
        "remote",
        &format!("127.0.0.1:{original_port}/upload"),
        &format!("http://127.0.0.1:{mapped_port}"),
        10,
    ));
    let breakpoints = Arc::new(BreakpointManager::new());
    breakpoints.set_rules(vec![BreakpointRule {
        id: "mapped-upload-request-breakpoint".to_string(),
        enabled: true,
        url_pattern: format!("127.0.0.1:{mapped_port}"),
        methods: vec!["POST".to_string()],
        stage: BreakpointStage::Request,
        match_type: None,
    }]);

    let _ = assert_oversized_upload_rejected_without_upstream_contact(
        ProxyManagers {
            tls: None,
            breakpoint: Some(breakpoints),
            rewrite: None,
            map: Some(map),
            script: None,
            throttle: None,
            dns: None,
        },
        original_port,
        original_listener,
        Some(mapped_listener),
        "breakpoint",
        "oversized mapped request-breakpoint upload",
    )
    .await;
}

#[tokio::test]
async fn oversized_map_remote_with_mapped_request_throttle_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();

    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-with-request-throttle",
        "remote",
        &format!("127.0.0.1:{original_port}/upload"),
        &format!("http://127.0.0.1:{mapped_port}"),
        10,
    ));
    let throttle = Arc::new(ThrottleManager::new());
    throttle.save_profile(ThrottleProfileData {
        id: "mapped-upload-request-profile".to_string(),
        download_kbps: 1024,
        enabled: true,
        latency_ms: 0,
        name: "Mapped upload request profile".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 1024,
        workspace_id: "default".to_string(),
    });
    throttle.save_rule(ThrottleRuleData {
        id: "mapped-upload-request-throttle".to_string(),
        enabled: true,
        methods: vec!["POST".to_string()],
        name: "Mapped upload request throttle".to_string(),
        note: None,
        priority: 10,
        profile_id: "mapped-upload-request-profile".to_string(),
        stage: "request".to_string(),
        url_pattern: format!("127.0.0.1:{mapped_port}"),
        workspace_id: "default".to_string(),
        match_type: None,
    });

    let _ = assert_oversized_upload_rejected_without_upstream_contact(
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: Some(map),
            script: None,
            throttle: Some(throttle),
            dns: None,
        },
        original_port,
        original_listener,
        Some(mapped_listener),
        "throttle",
        "oversized mapped request-throttle upload",
    )
    .await;
}

#[tokio::test]
async fn oversized_map_remote_with_mapped_request_script_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();

    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-with-request-script",
        "remote",
        &format!("127.0.0.1:{original_port}/upload"),
        &format!("http://127.0.0.1:{mapped_port}"),
        10,
    ));
    let script = Arc::new(crate::ScriptManager::new());
    script.save_rule(upload_gate_script_rule_for_url(
        "mapped-upload-request-script",
        "request",
        &format!("127.0.0.1:{mapped_port}/upload"),
        true,
        false,
    ));

    let _ = assert_oversized_upload_rejected_without_upstream_contact(
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: Some(map),
            script: Some(script),
            throttle: None,
            dns: None,
        },
        original_port,
        original_listener,
        Some(mapped_listener),
        "matching request script rule",
        "oversized mapped request-script upload",
    )
    .await;
}

#[tokio::test]
async fn oversized_map_remote_with_mapped_response_script_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();

    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-with-response-script",
        "remote",
        &format!("127.0.0.1:{original_port}/upload"),
        &format!("http://127.0.0.1:{mapped_port}"),
        10,
    ));
    let script = Arc::new(crate::ScriptManager::new());
    script.save_rule(upload_gate_script_rule_for_url(
        "mapped-upload-response-script",
        "response",
        &format!("127.0.0.1:{mapped_port}/upload"),
        false,
        true,
    ));

    let _ = assert_oversized_upload_rejected_without_upstream_contact(
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: Some(map),
            script: Some(script),
            throttle: None,
            dns: None,
        },
        original_port,
        original_listener,
        Some(mapped_listener),
        "matching response script rule",
        "oversized mapped response-script upload",
    )
    .await;
}

#[tokio::test]
async fn oversized_map_remote_with_invalid_target_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();

    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-invalid-target",
        "remote",
        &format!("127.0.0.1:{original_port}/upload"),
        "not a valid url",
        10,
    ));

    let _ = assert_oversized_upload_rejected_without_upstream_contact(
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: Some(map),
            script: None,
            throttle: None,
            dns: None,
        },
        original_port,
        original_listener,
        None,
        "Map Remote rule could not build its target",
        "oversized mapped invalid-target upload",
    )
    .await;
}

#[tokio::test]
async fn oversized_map_remote_dial_failure_does_not_fall_back_to_original_target() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();
    drop(mapped_listener);
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    let original_task = tokio::spawn(async move {
        timeout(Duration::from_millis(1200), original_listener.accept())
            .await
            .is_ok()
    });

    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-dead-target",
        "remote",
        &format!("127.0.0.1:{original_port}/upload"),
        &format!("http://127.0.0.1:{mapped_port}"),
        10,
    ));
    let mut proxy = start_plain_proxy_with_managers(ProxyManagers {
        tls: None,
        breakpoint: None,
        rewrite: None,
        map: Some(map),
        script: None,
        throttle: None,
        dns: None,
    })
    .await;
    let response = timeout(
        Duration::from_secs(30),
        send_oversized_upload_prefix(proxy.bound_port, original_port, UPLOAD_TOTAL_OVER_LIMIT, 0),
    )
    .await
    .expect("mapped dead-target upload timed out");
    assert!(
        response.starts_with("HTTP/1.1 502"),
        "a failed mapped dial must keep the upstream-failure response, got: {response:?}"
    );

    let original_touched = timeout(Duration::from_secs(3), original_task)
        .await
        .expect("original-target watcher timed out")
        .unwrap();
    assert!(
        !original_touched,
        "a failed mapped dial must not re-send the upload to the original target"
    );

    let session = wait_for_terminal_session(&mut proxy, "mapped dead-target upload").await;
    assert_eq!(session.summary.status_code, 502);
    // The existing upstream-error terminal path records the failure without
    // rule traces; WP-02A preserves that failure semantics. The untouched
    // original listener above proves the mapped (dead) target was the only
    // upstream attempt rather than a fallback to the original URL.
    assert_no_duplicate_completed_sessions(&mut proxy, "mapped dead-target upload").await;
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn oversized_map_remote_with_response_throttle_streams_and_applies_throttle() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    let mapped_task = tokio::spawn(async move {
        let (mut stream, _) = mapped_listener.accept().await.unwrap();
        read_and_verify_upload(&mut stream, "mapped-throttled-ok").await
    });
    let original_task = tokio::spawn(async move {
        timeout(Duration::from_millis(1200), original_listener.accept())
            .await
            .is_ok()
    });

    let map = Arc::new(MapManager::new());
    map.save_rule(upload_gate_map_rule(
        "upload-map-response-throttle",
        "remote",
        &format!("127.0.0.1:{original_port}/upload"),
        &format!("http://127.0.0.1:{mapped_port}"),
        10,
    ));
    let throttle = Arc::new(ThrottleManager::new());
    throttle.save_profile(ThrottleProfileData {
        id: "mapped-upload-response-profile".to_string(),
        download_kbps: 0,
        enabled: true,
        latency_ms: 120,
        name: "Mapped upload response profile".to_string(),
        note: None,
        packet_loss_ratio: 0.0,
        preset: false,
        upload_kbps: 0,
        workspace_id: "default".to_string(),
    });
    throttle.save_rule(ThrottleRuleData {
        id: "mapped-upload-response-throttle".to_string(),
        enabled: true,
        methods: vec!["POST".to_string()],
        name: "Mapped upload response throttle".to_string(),
        note: None,
        priority: 10,
        profile_id: "mapped-upload-response-profile".to_string(),
        stage: "response".to_string(),
        url_pattern: format!("127.0.0.1:{mapped_port}"),
        workspace_id: "default".to_string(),
        match_type: None,
    });

    let mut proxy = start_plain_proxy_with_managers(ProxyManagers {
        tls: None,
        breakpoint: None,
        rewrite: None,
        map: Some(map),
        script: None,
        throttle: Some(throttle),
        dns: None,
    })
    .await;
    let total = UPLOAD_TOTAL_OVER_LIMIT;
    let target_url = format!("http://127.0.0.1:{original_port}/upload");
    let host_header = format!("127.0.0.1:{original_port}");
    let started = tokio::time::Instant::now();
    let response = timeout(
        Duration::from_secs(30),
        send_upload_request_to(
            proxy.bound_port,
            &target_url,
            &host_header,
            total,
            false,
            None,
        ),
    )
    .await
    .expect("mapped response-throttle upload timed out");
    let elapsed = started.elapsed();
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "a response-only throttle must not force the upload into the 413 path, got: {response:?}"
    );
    assert!(
        response.ends_with("mapped-throttled-ok"),
        "unexpected response: {response:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(100),
        "the mapped target's response latency must be applied, took only {elapsed:?}"
    );

    let outcome = timeout(Duration::from_secs(10), mapped_task)
        .await
        .expect("mapped upstream did not finish")
        .unwrap();
    assert_eq!(
        outcome.received, total,
        "the mapped target must receive the complete upload"
    );
    assert_eq!(outcome.mismatches, 0, "mapped upload bytes must be intact");

    let original_touched = timeout(Duration::from_secs(3), original_task)
        .await
        .expect("original-target watcher timed out")
        .unwrap();
    assert!(
        !original_touched,
        "the original target must not receive the mapped upload"
    );

    let session = wait_for_terminal_session(&mut proxy, "mapped response-throttle upload").await;
    assert_eq!(session.summary.status_code, 200);
    let request_body = session
        .request_body
        .as_ref()
        .expect("terminal session must carry the captured request prefix");
    assert!(request_body.truncated);
    assert_eq!(request_body.size_bytes, total);
    assert_eq!(
        session.map_traces.len(),
        1,
        "Map Remote must be executed exactly once on the streaming path"
    );
    assert_eq!(session.map_traces[0].outcome, "success");
    assert_eq!(
        session.map_traces[0].mapped_url.as_deref(),
        Some(format!("http://127.0.0.1:{mapped_port}/upload").as_str())
    );
    let throttle_trace = session
        .throttle_traces
        .iter()
        .find(|trace| trace.stage == "response" && trace.outcome == "applied")
        .expect("response throttle trace on the mapped target must be recorded");
    assert_eq!(throttle_trace.latency_ms, 120);

    assert_no_duplicate_completed_sessions(&mut proxy, "mapped response-throttle upload").await;
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn grpc_map_remote_request_streams_before_client_eof() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let mapped_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let mapped_port = mapped_listener.local_addr().unwrap().port();
    let original_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let original_port = original_listener.local_addr().unwrap().port();
    drop(original_listener);

    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = mapped_listener.accept().await.unwrap();
        let mut received = Vec::new();
        let mut chunk = [0u8; 4096];
        while !received.windows(5).any(|window| window == b"HELLO") {
            let read = timeout(Duration::from_secs(5), stream.read(&mut chunk))
                .await
                .expect("mapped upstream did not receive the gRPC body before client EOF")
                .unwrap();
            assert!(
                read > 0,
                "mapped upstream reached EOF before the gRPC body arrived"
            );
            received.extend_from_slice(&chunk[..read]);
        }
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/grpc\r\nContent-Length: 10\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        stream
            .write_all(&[0, 0, 0, 0, 5, b'D', b'O', b'N', b'E', b'!'])
            .await
            .unwrap();
        stream.flush().await.unwrap();
    });

    let map = Arc::new(MapManager::new());
    map.save_rule(MapRule {
        id: "grpc-map-remote".to_string(),
        enabled: true,
        mode: "remote".to_string(),
        name: "Map gRPC stream".to_string(),
        note: None,
        preserve_path: true,
        preserve_query: false,
        priority: 10,
        source_pattern: format!("127.0.0.1:{original_port}/grpc"),
        target_value: format!("http://127.0.0.1:{mapped_port}"),
        match_type: None,
        workspace_id: "default".to_string(),
    });
    let mut proxy = start_plain_proxy_with_managers(ProxyManagers {
        tls: None,
        breakpoint: None,
        rewrite: None,
        map: Some(map),
        script: None,
        throttle: None,
        dns: None,
    })
    .await;
    let mut client = TcpStream::connect(("127.0.0.1", proxy.bound_port))
        .await
        .unwrap();
    let head = format!(
        "POST http://127.0.0.1:{original_port}/grpc HTTP/1.1\r\n\
         Host: 127.0.0.1:{original_port}\r\n\
         Content-Type: application/grpc\r\n\
         Transfer-Encoding: chunked\r\n\
         Connection: close\r\n\
         \r\n"
    );
    client.write_all(head.as_bytes()).await.unwrap();
    client.write_all(b"a\r\n").await.unwrap();
    client
        .write_all(&[0, 0, 0, 0, 5, b'H', b'E', b'L', b'L', b'O'])
        .await
        .unwrap();
    client.write_all(b"\r\n").await.unwrap();
    client.flush().await.unwrap();

    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    while !response.windows(5).any(|window| window == b"DONE!") {
        let read = timeout(Duration::from_secs(5), client.read(&mut chunk))
            .await
            .expect("gRPC response timed out; the proxy likely waited for client EOF")
            .unwrap();
        assert!(
            read > 0,
            "client reached EOF before the gRPC response arrived"
        );
        response.extend_from_slice(&chunk[..read]);
    }
    let response_text = String::from_utf8_lossy(&response);
    assert!(
        response_text.starts_with("HTTP/1.1 200"),
        "expected the mapped upstream response, got: {response_text:?}"
    );
    drop(client);

    timeout(Duration::from_secs(5), upstream_task)
        .await
        .expect("gRPC upstream did not finish")
        .unwrap();
    let session = wait_for_terminal_session(&mut proxy, "mapped gRPC stream").await;
    assert_eq!(session.summary.status_code, 200);
    assert_eq!(
        session.map_traces.len(),
        1,
        "Map Remote must be executed exactly once for a streaming gRPC request"
    );
    assert_eq!(session.map_traces[0].outcome, "success");
    let expected_mapped_url = format!("http://127.0.0.1:{mapped_port}/grpc");
    assert_eq!(
        session.map_traces[0].mapped_url.as_deref(),
        Some(expected_mapped_url.as_str())
    );
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn slow_client_upload_over_capture_limit_completes_within_body_budget() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    // The lazy ClientBodyRead deadline must cover a slow-but-alive upload
    // without tripping early, even though forwarding overlaps the slow read.
    let _guard = override_timeout_for_test(TimeoutKind::ClientBodyRead, Duration::from_secs(4));

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        read_and_verify_upload(&mut stream, "slow-upload-ok").await
    });

    let mut proxy = start_plain_proxy_for_pool_test().await;
    let proxy_port = proxy.bound_port;
    let total = UPLOAD_TOTAL_OVER_LIMIT;

    let started = tokio::time::Instant::now();
    let response = timeout(
        Duration::from_secs(30),
        send_upload_request(
            proxy_port,
            upstream_port,
            total,
            false,
            Some((4, Duration::from_millis(15))),
        ),
    )
    .await
    .expect("slow oversized upload through proxy timed out");
    let elapsed = started.elapsed();
    assert!(
        response.starts_with("HTTP/1.1 200"),
        "slow-but-alive upload must succeed, got: {response:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(800),
        "expected the test client to drip the upload slowly, took only {elapsed:?}"
    );

    let outcome = timeout(Duration::from_secs(10), upstream_task)
        .await
        .expect("mock upstream did not finish")
        .unwrap();
    assert_eq!(outcome.received, total);
    assert_eq!(outcome.mismatches, 0);

    let session = wait_for_terminal_session(&mut proxy, "slow oversized upload").await;
    assert_eq!(session.summary.status_code, 200);
    let request_body = session
        .request_body
        .as_ref()
        .expect("captured prefix present");
    assert!(request_body.truncated);
    assert_eq!(request_body.size_bytes, total);
    assert_eq!(
        request_body.read_bytes().unwrap(),
        upload_chunk(0, MAX_CAPTURED_BODY_BYTES)
    );

    assert_no_duplicate_completed_sessions(&mut proxy, "slow oversized upload").await;
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn oversized_request_matching_full_body_rule_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();

    // A request-stage body rewrite requires the complete body before forwarding;
    // the legacy capped read (and its 413) must be preserved for this path.
    let rewrite_manager = Arc::new(RewriteManager::new());
    rewrite_manager.save_rule(RewriteRule {
        id: "upload-body-rewrite".to_string(),
        enabled: true,
        name: "Rewrite upload body".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["POST".to_string()],
            stage: "request".to_string(),
            url_pattern: "upload".to_string(),
            match_type: None,
        },
        rewrite_type: "body".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "contentType": "text/plain",
            "target": "request",
            "text": "rewritten",
        }),
    });
    let mut proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: allocate_unused_port(),
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: Some(rewrite_manager),
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();
    let proxy_port = proxy.bound_port;
    let total = MAX_CAPTURED_BODY_BYTES + 1024;

    let response = timeout(
        Duration::from_secs(20),
        send_legacy_over_limit_upload(proxy_port, upstream_port, total),
    )
    .await
    .expect("oversized rule-matched upload timed out");
    assert!(
        response.starts_with("HTTP/1.1 413"),
        "a request-stage rule that needs the complete body must keep the 413, got: {response:?}"
    );
    assert!(
        response.contains("matching request rewrite rule"),
        "the 413 should explain that a request-stage rule required the full body, got: {response:?}"
    );

    // The full body was never accepted, so the upstream must not be contacted.
    let accepted = timeout(Duration::from_millis(500), upstream_listener.accept()).await;
    assert!(
        accepted.is_err(),
        "a 413 rejection for a full-body rule must not forward anything upstream"
    );

    let session = wait_for_terminal_session(&mut proxy, "413 rule-matched upload").await;
    assert_eq!(session.summary.status_code, 413);
    assert!(
        session.request_body.is_none(),
        "the rejected body must not be recorded as a captured request"
    );
    assert_no_duplicate_completed_sessions(&mut proxy, "413 rule-matched upload").await;
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn oversized_request_matching_response_stage_script_is_still_rejected_with_413() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();

    // Only a response-stage script matches this upload. Its onResponse hook
    // also receives the captured request body (e.g. for HMAC/signature
    // checks), so the request must stay on the full-body buffered path: an
    // oversized body still gets 413 and is never streamed as a truncated prefix.
    let script_manager = Arc::new(crate::ScriptManager::new());
    script_manager.save_rule(upload_gate_script_rule(
        "upload-response-script",
        "response",
        false,
        true,
    ));
    let mut proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: allocate_unused_port(),
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: Some(script_manager),
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();
    let proxy_port = proxy.bound_port;
    let total = MAX_CAPTURED_BODY_BYTES + 1024;

    let response = timeout(
        Duration::from_secs(20),
        send_legacy_over_limit_upload(proxy_port, upstream_port, total),
    )
    .await
    .expect("oversized response-script upload timed out");
    assert!(
        response.starts_with("HTTP/1.1 413"),
        "a response-stage script that can see the request body must keep the 413 for oversized uploads, got: {response:?}"
    );
    assert!(
        response.contains("matching response script rule"),
        "the 413 should explain that the response-stage script required the full request body, got: {response:?}"
    );

    let accepted = timeout(Duration::from_millis(500), upstream_listener.accept()).await;
    assert!(
        accepted.is_err(),
        "a 413 rejection for a response-stage script must not forward the upload upstream"
    );
    let session = wait_for_terminal_session(&mut proxy, "413 response-script upload").await;
    assert_eq!(session.summary.status_code, 413);
    assert!(
        session.request_body.is_none(),
        "the rejected body must not be recorded as a captured request"
    );
    assert_no_duplicate_completed_sessions(&mut proxy, "413 response-script upload").await;
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn pooled_h1_discards_unfinished_upload_on_early_keepalive_response() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let proxy = start_plain_proxy_for_pool_test().await;
    let mut client = TcpStream::connect(("127.0.0.1", proxy.bound_port))
        .await
        .unwrap();
    timeout(Duration::from_secs(5), async {
        let head = format!(
            "POST http://{address}/upload HTTP/1.1\r\nHost: {address}\r\n\
             Content-Type: text/plain\r\nContent-Length: {UPLOAD_TOTAL_OVER_LIMIT}\r\n\r\n"
        );
        client.write_all(head.as_bytes()).await.unwrap();
        let (mut upstream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(upstream.read_u8().await.unwrap());
        }
        assert!(request.starts_with(b"POST /upload "));
        // No Connection: close. The client has not sent any upload bytes yet.
        upstream
            .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        let mut status = [0; 12];
        client.read_exact(&mut status).await.unwrap();
        assert_eq!(&status, b"HTTP/1.1 401");
        assert_eq!(upstream.read(&mut [0]).await.unwrap(), 0);
    })
    .await
    .expect("unfinished upload must not hold a pooled socket after a final response");
    proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn early_upstream_response_keeps_declared_request_size_and_truncation() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut request_line = String::new();
        reader.read_line(&mut request_line).await.unwrap();
        assert!(
            request_line.starts_with("POST /upload "),
            "unexpected upstream request line: {request_line:?}"
        );
        loop {
            let mut header = String::new();
            let n = reader.read_line(&mut header).await.unwrap();
            if n == 0 || header.trim_end_matches(['\r', '\n']).is_empty() {
                break;
            }
        }
        // Answer immediately without reading the declared 21 MiB request body.
        reader
            .get_mut()
            .write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Type: text/plain\r\nContent-Length: 12\r\nConnection: close\r\n\r\nunauthorized",
            )
            .await
            .unwrap();
        reader.get_mut().flush().await.unwrap();
        // Keep the socket around briefly so the proxy can read the response head
        // before a close/reset can race it.
        tokio::time::sleep(Duration::from_millis(200)).await;
    });

    let mut proxy = start_plain_proxy_for_pool_test().await;
    let proxy_port = proxy.bound_port;
    let total = UPLOAD_TOTAL_OVER_LIMIT;
    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let head = format!(
        "POST http://127.0.0.1:{upstream_port}/upload HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Content-Type: text/plain\r\n\
         Content-Length: {total}\r\n\
         Connection: close\r\n\
         \r\n"
    );
    client.write_all(head.as_bytes()).await.unwrap();
    client.flush().await.unwrap();
    // Deliberately send no body bytes: the upstream rejects the declared 21 MiB
    // upload from the headers alone, before the body is ever polled.

    let mut response_bytes = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match timeout(Duration::from_secs(5), client.read(&mut buf))
            .await
            .expect("early upstream response was not relayed within the bound")
        {
            Ok(0) => break,
            Ok(n) => response_bytes.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    let response = String::from_utf8_lossy(&response_bytes);
    assert!(
        response.starts_with("HTTP/1.1 401"),
        "the early upstream 401 must reach the client, got: {response:?}"
    );

    let session = wait_for_terminal_session(&mut proxy, "early upstream response").await;
    assert_eq!(session.summary.status_code, 401);
    let request_body = session.request_body.as_ref().expect(
        "an oversized declared request body that was never captured must still be represented as a truncated body, not as a bodyless request",
    );
    assert!(
        request_body.truncated,
        "an early response before body completion must mark the request body truncated"
    );
    assert_eq!(
        request_body.size_bytes, total,
        "the declared request size must be preserved even when no body byte was forwarded"
    );
    assert_eq!(
        request_body.read_bytes().unwrap().len(),
        0,
        "no request-body bytes were forwarded before the early 401"
    );
    assert_no_duplicate_completed_sessions(&mut proxy, "early upstream response").await;

    // Keep the write half alive until after the response was read: dropping it
    // earlier would half-close the client connection.
    drop(client);
    proxy.server_handle.shutdown().await;
    let _ = upstream_task.await;
}

#[tokio::test]
async fn h2_streaming_upload_uses_client_body_timeout_safety_net() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _body_guard =
        override_timeout_for_test(TimeoutKind::ClientBodyRead, Duration::from_millis(600));
    let _upstream_guard =
        override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_millis(1100));

    // h2 upstream that accepts the request head, never reads the request body
    // (so the h2 flow-control window fills and hyper stops polling the tee
    // body) and never answers.
    let (tls_port, upstream_task) = spawn_h2_tls_unresponsive_upstream().await;
    let mut proxy = start_plain_proxy_for_pool_test().await;
    let proxy_port = proxy.bound_port;
    let total = UPLOAD_TOTAL_OVER_LIMIT;

    let started = tokio::time::Instant::now();
    let response = timeout(
        Duration::from_secs(20),
        send_upload_request_to(
            proxy_port,
            &format!("https://127.0.0.1:{tls_port}/upload"),
            &format!("127.0.0.1:{tls_port}"),
            total,
            false,
            None,
        ),
    )
    .await
    .expect("h2 streaming upload timed out");
    let elapsed = started.elapsed();
    assert!(
        response.starts_with("HTTP/1.1 408"),
        "a stalled h2 streaming upload must use the ClientBodyRead safety net and answer 408, got: {response:?}"
    );
    // Fixed: outer safety net = ClientBodyRead (600ms) + UpstreamRequest
    // (1100ms) from send start. The pre-fix h2 path lost its send meta after
    // the body was taken, so bound_send_phase fell back to bound_head_phase
    // and reported a 504 UpstreamTimeout after only ~1100ms.
    assert!(
        elapsed >= Duration::from_millis(1500),
        "h2 body safety net fired too early (missing send meta?): {elapsed:?}"
    );

    let session = wait_for_terminal_session(&mut proxy, "h2 stalled upload").await;
    assert_eq!(session.summary.status_code, 408);
    let request_body = session
        .request_body
        .as_ref()
        .expect("a partially read h2 upload must keep its captured prefix in the 408 session");
    assert!(
        request_body.truncated,
        "an incomplete h2 streaming capture must be marked truncated"
    );
    assert_no_duplicate_completed_sessions(&mut proxy, "h2 stalled upload").await;

    proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

#[tokio::test]
async fn stalled_streaming_upload_returns_408_and_closes_pending() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _guard = override_timeout_for_test(TimeoutKind::ClientBodyRead, Duration::from_millis(400));

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let (first_chunk_tx, first_chunk_rx) = tokio::sync::oneshot::channel::<Vec<u8>>();
    let upstream_task = tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, BufReader};
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        loop {
            let mut header = String::new();
            let n = reader.read_line(&mut header).await.unwrap();
            if n == 0 || header.trim_end_matches(['\r', '\n']).is_empty() {
                break;
            }
        }
        let mut first = [0u8; 100];
        reader.read_exact(&mut first).await.unwrap();
        let _ = first_chunk_tx.send(first.to_vec());
        // Keep reading until the proxy aborts the stalled upload.
        let mut rest = [0u8; 256];
        loop {
            match reader.read(&mut rest).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    });

    let mut proxy = start_plain_proxy_for_pool_test().await;
    let proxy_port = proxy.bound_port;
    let total = UPLOAD_TOTAL_OVER_LIMIT;
    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let head = format!(
        "POST http://127.0.0.1:{upstream_port}/upload HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Content-Type: text/plain\r\n\
         Content-Length: {total}\r\n\
         Connection: close\r\n\
         \r\n"
    );
    client.write_all(head.as_bytes()).await.unwrap();
    let first_bytes = vec![b'z'; 100];
    client.write_all(&first_bytes).await.unwrap();
    client.flush().await.unwrap();

    let received_first = timeout(Duration::from_secs(5), first_chunk_rx)
        .await
        .expect("proxy never forwarded the initial body bytes")
        .expect("mock upstream dropped before receiving the first chunk");
    assert_eq!(received_first, first_bytes);

    // The client now stalls without finishing its declared 21 MiB body.
    let mut response_bytes = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match timeout(Duration::from_secs(5), client.read(&mut buf))
            .await
            .expect("stalled streamed upload was not reaped within the bound")
        {
            Ok(0) => break,
            Ok(n) => response_bytes.extend_from_slice(&buf[..n]),
            Err(_) => break,
        }
    }
    let response = String::from_utf8_lossy(&response_bytes);
    assert!(
        response.starts_with("HTTP/1.1 408"),
        "stalled streamed upload must be answered with 408, got: {response:?}"
    );

    let session = wait_for_terminal_session(&mut proxy, "stalled streamed upload").await;
    assert_eq!(session.summary.status_code, 408);
    let request_body = session
        .request_body
        .as_ref()
        .expect("the prefix forwarded before the stall must be kept in the 408 session");
    assert!(
        request_body.truncated,
        "an incomplete streamed capture must be marked truncated"
    );
    assert_eq!(
        request_body.size_bytes,
        first_bytes.len(),
        "an incomplete stream keeps the existing sizeBytes = bytes actually read semantics"
    );
    assert_eq!(request_body.read_bytes().unwrap(), first_bytes);
    assert_no_duplicate_completed_sessions(&mut proxy, "stalled streamed upload").await;

    proxy.server_handle.shutdown().await;
    let _ = upstream_task.await;
}

#[tokio::test]
async fn ws_upgrade_non_101_response_no_registry_no_duplicate_session() {
    // Mock upstream that returns 403 Forbidden (refuses upgrade).
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden")
            .await
            .unwrap();
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let (response_text, completed_session) =
        send_ws_upgrade_via_proxy(proxy_port, upstream_port, &mut started_proxy).await;

    // The proxy response should forward the upstream's 403.
    assert!(
        response_text.contains("403"),
        "expected 403 response, got: {response_text}"
    );

    // Status should be 403, NOT 499 or 502.
    assert_eq!(completed_session.summary.status_code, 403);

    // WS registry must NOT have this session (only 101 gets registered).
    let registry = crate::ws::global_ws_registry();
    assert_eq!(
        registry.get_status(&completed_session.id),
        crate::ws::WsConnectionStatus::Closed,
        "non-101 session should not be in WS registry"
    );

    // No duplicate completed sessions.
    assert_no_duplicate_completed_sessions(&mut started_proxy, "ws_non_101").await;

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn ws_upgrade_non_101_forwards_full_body_beyond_leftover() {
    // Upstream returns 403 with a body LARGER than the head-read leftover
    // buffer (READ_BUFFER_BYTES = 8 KiB). The proxy must forward the FULL
    // body to the client, not just the leftover bytes captured while reading
    // the response head.
    let body_size: usize = 12 * 1024; // 12 KiB > 8 KiB leftover cap
    let body_bytes: Vec<u8> = (0..body_size).map(|i| (i % 251) as u8).collect();

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let body_for_upstream = body_bytes.clone();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer).await.unwrap();
        // Write head and body in separate write_all calls so the head-reader's
        // first 8 KiB read cannot capture the entire body — mirroring a real
        // upstream that streams the body after the head.
        let head = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\n\r\n",
            body_size
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(&body_for_upstream).await.unwrap();
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    // Send the WS upgrade request directly (the shared helper only reads a
    // 4 KiB response buffer, but this test asserts a > 8 KiB body is fully
    // forwarded, so we read the full response ourselves).
    let target_url = format!("ws://127.0.0.1:{upstream_port}/chat");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    // Read the full proxy response (head + body) in a loop until we have at
    // least the declared body, then drain any trailing bytes.
    let mut response_buf: Vec<u8> = Vec::with_capacity(body_size + 256);
    let mut chunk = [0u8; 4096];
    loop {
        let n = match timeout(Duration::from_secs(3), client_stream.read(&mut chunk)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => n,
            Ok(Err(e)) => panic!("client read error: {e}"),
            Err(_) => break, // timeout — upstream done sending
        };
        response_buf.extend_from_slice(&chunk[..n]);
        // Once the head + full body is captured we can stop; the proxy closes
        // the connection after a non-101 response.
        if let Some(body_start) = find_header_end(&response_buf)
            && response_buf.len() >= body_start + body_size
        {
            break;
        }
    }
    // The body is binary, so operate on the raw bytes — NOT a UTF-8 lossy
    // string (which would mangle non-UTF-8 bytes and corrupt the comparison).
    let response_bytes = &response_buf[..];

    // Collect the first completed session (skip pending status=0).
    let completed_session = timeout(Duration::from_secs(2), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for completed session");

    // The proxy response should forward the upstream's 403 status.
    let head_end =
        find_header_end(response_bytes).expect("response must contain a complete HTTP head");
    let response_head = std::str::from_utf8(&response_bytes[..head_end]).unwrap();
    assert!(
        response_head.contains("403"),
        "expected 403 response, got: {response_head}"
    );

    // Status should be 403, NOT 499 or 502.
    assert_eq!(completed_session.summary.status_code, 403);

    // M-13 regression: the refusal body the client received must also be
    // attached to the captured session — it used to be sent with an empty
    // body while the bytes were forwarded on the wire, so the Inspector never
    // showed what the upstream answered.
    let captured_body = completed_session
        .response_body
        .as_ref()
        .expect("refusal body must be attached to the session (M-13)");
    assert_eq!(
        captured_body.size_bytes, body_size,
        "captured refusal body must cover the full forwarded body"
    );
    assert_eq!(
        completed_session.summary.size_bytes, body_size,
        "summary size must reflect the forwarded refusal body"
    );
    // The upstream sent no Content-Type; a genuine refusal must NOT keep the
    // premature "websocket" label.
    assert!(
        completed_session.summary.response_mime_type.is_none(),
        "non-101 refusal without an upstream Content-Type must not be labeled websocket (M-13)"
    );

    // The client must receive the FULL body — not just the leftover bytes
    // captured while reading the response head. Extract the body region and
    // compare it byte-for-byte against the expected body.
    let received_body = &response_bytes[head_end..];
    assert_eq!(
        received_body.len(),
        body_size,
        "expected full {} byte body, got {} bytes (body truncated to leftover)",
        body_size,
        received_body.len()
    );
    assert_eq!(
        received_body,
        &body_bytes[..],
        "body content mismatch — full body must be forwarded, not just leftover"
    );

    // WS registry must NOT have this session (only 101 gets registered).
    let registry = crate::ws::global_ws_registry();
    assert_eq!(
        registry.get_status(&completed_session.id),
        crate::ws::WsConnectionStatus::Closed,
        "non-101 session should not be in WS registry"
    );

    // No duplicate completed sessions.
    assert_no_duplicate_completed_sessions(&mut started_proxy, "ws_non_101_full_body").await;

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn ws_upgrade_non_101_no_content_length_does_not_hang() {
    // Regression: a non-101 refusal on an HTTP/1.1 keep-alive connection with
    // NO Content-Length must not block forever. The old read-until-EOF loop
    // waited for EOF that a keep-alive peer never sends, so the client never
    // received the refusal and the session was never emitted. The proxy now
    // bounds each body read with an idle timeout and returns the refusal body.
    // Shrink the idle ceiling so a regression fails fast instead of waiting
    // the full default 10s.
    let _guard = override_timeout_for_test(
        TimeoutKind::WsUpstreamBodyReadIdle,
        Duration::from_millis(300),
    );

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer).await.unwrap();
        // No Content-Length, no Connection: close. Crucially, keep the socket
        // OPEN (keep-alive) so the proxy never sees EOF — this is exactly what
        // hung the old loop.
        stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\n\r\nForbidden")
            .await
            .unwrap();
        // Hold the connection open past the test window.
        tokio::time::sleep(Duration::from_secs(30)).await;
        drop(stream);
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("ws://127.0.0.1:{upstream_port}/chat");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    // Outer guard: a hung proxy must fail the test instead of hanging CI.
    let response_buf = timeout(Duration::from_secs(10), async {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match timeout(Duration::from_secs(2), client_stream.read(&mut chunk)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
                Ok(Err(e)) => panic!("client read error: {e}"),
                Err(_) => break, // idle — proxy done sending
            }
        }
        buf
    })
    .await
    .expect("proxy hung: client never received the non-101 refusal in time");

    let head_end =
        find_header_end(&response_buf).expect("response must contain a complete HTTP head");
    let response_head = std::str::from_utf8(&response_buf[..head_end]).unwrap();
    assert!(
        response_head.contains("403"),
        "expected 403 response, got: {response_head}"
    );
    // The refusal body must be forwarded even though EOF never arrived.
    assert_eq!(
        &response_buf[head_end..],
        b"Forbidden",
        "expected 'Forbidden' body forwarded without EOF"
    );

    // The session must complete (a hung proxy would leave it pending forever).
    let completed_session = timeout(Duration::from_secs(3), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for completed session");
    assert_eq!(completed_session.summary.status_code, 403);

    assert_no_duplicate_completed_sessions(&mut started_proxy, "ws_no_cl").await;

    started_proxy.server_handle.shutdown().await;
    // Don't wait for the 30s keep-alive hold to finish.
    upstream_task.abort();
}

#[tokio::test]
async fn ws_upgrade_non_101_chunked_body_decoded() {
    // Regression: a non-101 refusal using Transfer-Encoding: chunked must be
    // DECODED before forwarding — the client should receive the plain body,
    // not the raw chunk framing ("e\r\n" size prefix, "0\r\n\r\n" terminator).
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let expected_body = "Forbidden page"; // 14 bytes = 0xe
    let expected_body_len = expected_body.len();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer).await.unwrap();
        let resp = format!(
            "HTTP/1.1 403 Forbidden\r\nTransfer-Encoding: chunked\r\n\r\n\
             e\r\n{expected_body}\r\n\
             0\r\n\r\n"
        );
        stream.write_all(resp.as_bytes()).await.unwrap();
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("ws://127.0.0.1:{upstream_port}/chat");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let response_buf = timeout(Duration::from_secs(10), async {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match timeout(Duration::from_secs(2), client_stream.read(&mut chunk)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
                Ok(Err(e)) => panic!("client read error: {e}"),
                Err(_) => break, // idle — proxy done sending
            }
            if let Some(body_start) = find_header_end(&buf)
                && buf.len() >= body_start + expected_body_len
            {
                break;
            }
        }
        buf
    })
    .await
    .expect("proxy did not forward the chunked refusal in time");

    let head_end =
        find_header_end(&response_buf).expect("response must contain a complete HTTP head");
    let response_head = std::str::from_utf8(&response_buf[..head_end]).unwrap();
    assert!(
        response_head.contains("403"),
        "expected 403 response, got: {response_head}"
    );
    // The proxy rewrites framing to Content-Length (strips Transfer-Encoding).
    assert!(
        response_head
            .to_ascii_lowercase()
            .contains("content-length"),
        "expected Content-Length in proxied head, got: {response_head}"
    );
    assert_eq!(
        &response_buf[head_end..],
        expected_body.as_bytes(),
        "chunked body must be DECODED — raw chunk framing leaked: {:?}",
        String::from_utf8_lossy(&response_buf[head_end..])
    );

    let completed_session = timeout(Duration::from_secs(3), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for completed session");
    assert_eq!(completed_session.summary.status_code, 403);

    assert_no_duplicate_completed_sessions(&mut started_proxy, "ws_chunked").await;

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn ws_upgrade_non_101_chunked_body_idle_timeout_returns_partial_body() {
    // M1 regression: a non-101 refusal framed as Transfer-Encoding: chunked
    // where the upstream STOPS sending before the terminating 0-length chunk
    // (and holds the keep-alive socket open so EOF never arrives) must return
    // the partial body collected so far — preserving the upstream status (403)
    // — instead of surfacing the idle timeout as a hard error that drops the
    // refusal body and synthesizes a 502. Mirrors the read-until-close path
    // (`ws_upgrade_non_101_no_content_length_does_not_hang`).
    let _guard = override_timeout_for_test(
        TimeoutKind::WsUpstreamBodyReadIdle,
        Duration::from_millis(300),
    );

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer).await.unwrap();
        // Send ONE chunk ("Part") but never the terminating 0\r\n\r\n, then keep
        // the socket open — the proxy's chunked reader must time out and return
        // the partial body it has collected.
        stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nPart\r\n")
            .await
            .unwrap();
        // Hold the connection open so EOF never arrives; the idle timeout is
        // what ends the body.
        tokio::time::sleep(Duration::from_secs(30)).await;
        drop(stream);
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("ws://127.0.0.1:{upstream_port}/chat");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let response_buf = timeout(Duration::from_secs(10), async {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match timeout(Duration::from_secs(2), client_stream.read(&mut chunk)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => buf.extend_from_slice(&chunk[..n]),
                Ok(Err(e)) => panic!("client read error: {e}"),
                Err(_) => break, // idle — proxy done sending
            }
            if let Some(body_start) = find_header_end(&buf)
                && buf.len() >= body_start + "Part".len()
            {
                break;
            }
        }
        buf
    })
    .await
    .expect("proxy did not forward the partial chunked refusal in time");

    let head_end =
        find_header_end(&response_buf).expect("response must contain a complete HTTP head");
    let response_head = std::str::from_utf8(&response_buf[..head_end]).unwrap();
    assert!(
        response_head.contains("403"),
        "expected 403 status preserved (not 502), got: {response_head}"
    );
    // The partial chunk data must be forwarded decoded, not the raw framing.
    assert_eq!(
        &response_buf[head_end..],
        b"Part",
        "expected partial body 'Part' forwarded, got: {:?}",
        String::from_utf8_lossy(&response_buf[head_end..])
    );

    let completed_session = timeout(Duration::from_secs(3), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for completed session");
    assert_eq!(
        completed_session.summary.status_code, 403,
        "session status must be the upstream 403, not a synthesized 502"
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

#[tokio::test]
async fn ws_upgrade_malformed_101_returns_502_and_does_not_register_relay() {
    // M5 follow-up: when the upstream returns 101 Switching Protocols with an
    // INVALID WebSocket handshake (here: a Sec-WebSocket-Accept value that
    // does not match SHA1(client Sec-WebSocket-Key + magic GUID)), the proxy
    // must NOT forward the 101 to the client. A forwarded 101 would make the
    // client believe the upgrade succeeded and start framing WS, while the
    // proxy never registered a relay — the connection would hang waiting for
    // frames that never arrive. The proxy must instead respond 502 Bad
    // Gateway and must NOT register the session in the WS relay registry.
    //
    // The client sends Sec-WebSocket-Key "dGhlIHNhbXBsZSBub25jZQ==" (the RFC
    // 6455 §1.3 example key); the upstream echoes a WRONG accept value
    // ("bogus-accept-value=") instead of the correct
    // "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=".
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\n\
                  Upgrade: websocket\r\n\
                  Connection: Upgrade\r\n\
                  Sec-WebSocket-Accept: bogus-accept-value=\r\n\
                  \r\n",
            )
            .await
            .unwrap();
        // Hold the socket open, as a peer that switched protocols would: after a
        // 101 it keeps sending WebSocket frames and never closes. The proxy must
        // answer 502 from the already-buffered head instead of reading a body
        // until close (which used to stall for the 10s body-idle ceiling and then
        // splice frames into the error page).
        tokio::time::sleep(Duration::from_secs(30)).await;
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let upgrade_started = std::time::Instant::now();
    let (response_text, completed_session) =
        send_ws_upgrade_via_proxy(proxy_port, upstream_port, &mut started_proxy).await;
    let upgrade_elapsed = upgrade_started.elapsed();

    // P2-14: the 502 must not wait for the upstream to close (or for the 10s
    // body-idle ceiling). The upstream holds its socket for 30s here, so anything
    // near that means the body was read with read-until-close framing.
    assert!(
        upgrade_elapsed < Duration::from_secs(5),
        "malformed 101 must be answered immediately, took {upgrade_elapsed:?}"
    );

    // The proxy response must be 502 Bad Gateway, NOT the upstream's 101.
    assert!(
        response_text.contains("502"),
        "expected 502 (not forwarded 101) for malformed 101 handshake, got: {response_text}"
    );
    assert!(
        !response_text.contains("101"),
        "the malformed 101 must NOT be forwarded to the client, got: {response_text}"
    );

    // The captured session detail must also reflect the synthesized 502, not a
    // misleading 101.
    assert_eq!(
        completed_session.summary.status_code, 502,
        "session status must be the synthesized 502, not the upstream's 101"
    );
    // P3: the Inspector's Raw view and header list come from the same detail, so
    // they must describe the synthesized 502 rather than the upstream's 101 head.
    let raw_head = completed_session
        .raw_response_head
        .as_deref()
        .expect("session must capture a raw response head");
    assert!(
        raw_head.starts_with("HTTP/1.1 502"),
        "raw response head must start with the synthesized 502, got: {raw_head}"
    );
    assert!(
        !raw_head.to_ascii_lowercase().contains("upgrade:"),
        "the 101 handshake headers must not survive on the 502 record, got: {raw_head}"
    );
    assert!(
        raw_head.to_ascii_lowercase().contains("content-length:"),
        "the captured 502 head must describe the body length the client receives, got: {raw_head}"
    );
    assert!(
        completed_session
            .response_headers
            .iter()
            .all(|header| !header.name.eq_ignore_ascii_case("upgrade")
                && !header.name.eq_ignore_ascii_case("sec-websocket-accept")),
        "the captured header list must match the 502 the client received"
    );

    // WS registry must NOT have this session (only a VALID 101 gets registered;
    // a malformed 101 must never enter the relay).
    let registry = crate::ws::global_ws_registry();
    assert_eq!(
        registry.get_status(&completed_session.id),
        crate::ws::WsConnectionStatus::Closed,
        "malformed-101 session must not be in WS registry"
    );

    assert_no_duplicate_completed_sessions(&mut started_proxy, "ws_malformed_101").await;

    started_proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

#[tokio::test]
async fn ws_upgrade_101_success_carries_rewrite_traces() {
    // Mock upstream that returns 101 Switching Protocols.
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\n\
                  Upgrade: websocket\r\n\
                  Connection: Upgrade\r\n\
                  Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\
                  \r\n",
            )
            .await
            .unwrap();
        // Keep the connection alive briefly for the relay to start.
        tokio::time::sleep(Duration::from_millis(500)).await;
    });

    // Set up a request-stage rewrite rule that matches the WS URL.
    let rewrite_manager = Arc::new(RewriteManager::new());
    rewrite_manager.save_rule(RewriteRule {
        id: "ws-test-rewrite".to_string(),
        enabled: true,
        name: "WS test rewrite".to_string(),
        note: None,
        priority: 10,
        r#match: RewriteRuleMatch {
            methods: vec!["GET".to_string()],
            stage: "request".to_string(),
            url_pattern: "127.0.0.1".to_string(),
            match_type: None,
        },
        rewrite_type: "header".to_string(),
        actions: None,
        workspace_id: "default".to_string(),
        payload: json!({
            "headerName": "x-ws-test",
            "operation": "set",
            "target": "request",
            "value": "true"
        }),
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: Some("default".to_string()),
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: Some(rewrite_manager),
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let (response_text, completed_session) =
        send_ws_upgrade_via_proxy(proxy_port, upstream_port, &mut started_proxy).await;

    // The proxy response should be 101 Switching Protocols.
    assert!(
        response_text.starts_with("HTTP/1.1 101"),
        "expected 101 response, got: {response_text}"
    );

    // Session status should be 101.
    assert_eq!(completed_session.summary.status_code, 101);

    // The session should carry the rewrite trace from the request-stage rule.
    assert!(
        !completed_session.rewrite_traces.is_empty(),
        "expected rewrite_traces to be populated on 101 session, but got {:?}",
        completed_session.rewrite_traces
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

// ---------------------------------------------------------------------------
// Property-based tests for infer_protocol_metadata
// ---------------------------------------------------------------------------

// P2-1: scheme is always "http" or "https"
proptest! {
    #[test]
    fn scheme_is_always_http_or_https(protocol in ".*", url in "http[s]?://.*") {
        let meta = infer_protocol_metadata(&protocol, &url);
        prop_assert!(meta.scheme == "http" || meta.scheme == "https");
    }
}

// P2-2: ws → http, wss → https
proptest! {
    #[test]
    fn ws_maps_to_http(url in "ws://[a-zA-Z0-9].*") {
        let meta = infer_protocol_metadata("ws", &url);
        prop_assert_eq!(meta.scheme, "http");
    }

    #[test]
    fn wss_maps_to_https(url in "wss://[a-zA-Z0-9].*") {
        let meta = infer_protocol_metadata("wss", &url);
        prop_assert_eq!(meta.scheme, "https");
    }
}

// P2-3: h2 → TCP, h3 → QUIC
proptest! {
    #[test]
    fn h2_transport_is_tcp(url in "https://[a-zA-Z0-9].*") {
        let meta = infer_protocol_metadata("h2", &url);
        prop_assert_eq!(meta.transport_protocol, "tcp");
    }

    #[test]
    fn h3_transport_is_quic(url in "https://[a-zA-Z0-9].*") {
        let meta = infer_protocol_metadata("h3", &url);
        prop_assert_eq!(meta.transport_protocol, "quic");
    }
}

// P2-4: ws/wss → application_protocol = "websocket"
proptest! {
    #[test]
    fn ws_application_protocol_is_websocket(url in "ws://[a-zA-Z0-9].*") {
        let meta = infer_protocol_metadata("ws", &url);
        prop_assert_eq!(meta.application_protocol, "websocket");
    }

    #[test]
    fn wss_application_protocol_is_websocket(url in "wss://[a-zA-Z0-9].*") {
        let meta = infer_protocol_metadata("wss", &url);
        prop_assert_eq!(meta.application_protocol, "websocket");
    }
}

// P2-5: Unknown protocol fallback — scheme from URL, http_version defaults "1.1"
proptest! {
    #[test]
    fn unknown_protocol_falls_back_to_url_scheme_and_default_http_version(
        protocol in "[a-zA-Z][a-zA-Z0-9]*",
        host in "[a-zA-Z0-9][a-zA-Z0-9-]*[a-zA-Z0-9]",
        path in "[a-zA-Z0-9/._-]*"
    ) {
        let url = format!("https://{host}/{path}");
        // Filter out known protocol names and digit-only/pattern patterns
        prop_assume!(!matches!(
            protocol.to_ascii_lowercase().as_str(),
            "http" | "https" | "ws" | "wss" | "h2" | "h3" | "http2" | "http3" | "grpc" | "grpc-web"
        ));
        prop_assume!(!protocol.starts_with("HTTP/"));
        prop_assume!(!protocol.chars().all(|c| c.is_ascii_digit() || c == '.'));

        // Some generated hosts (e.g. "08", "00") are rejected by the `url`
        // crate as invalid IPv4 hosts. infer_protocol_metadata falls back to
        // "http" when the URL fails to parse, which is expected behavior —
        // exclude those hosts so the assertion only covers parseable URLs.
        prop_assume!(Url::parse(&url).is_ok());

        let meta = infer_protocol_metadata(&protocol, &url);
        prop_assert_eq!(meta.scheme, "https");
        prop_assert_eq!(meta.http_version, "1.1");
    }
}

fn allocate_unused_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn header_entry<'a>(headers: &'a [ProxyHeaderEntry], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(name))
        .map(|entry| entry.value.as_str())
}

pub(crate) fn build_test_request(url: &str) -> ParsedProxyRequest {
    let parsed_url = Url::parse(url).unwrap();
    let request_headers = vec![ProxyHeaderEntry {
        name: "Host".to_string(),
        value: match parsed_url.port() {
            Some(port) => format!("{}:{port}", parsed_url.host_str().unwrap_or_default()),
            None => parsed_url.host_str().unwrap_or_default().to_string(),
        },
        is_pseudo: None,
    }];

    ParsedProxyRequest {
        body: Vec::new(),
        body_size_bytes: 0,
        body_truncated: false,
        client_address: Some("127.0.0.1:54321".to_string()),
        headers: build_upstream_headers_from_entries(&request_headers)
            .unwrap_or_else(|_| HeaderMap::new()),
        host: parsed_url.host_str().unwrap().to_string(),
        method: Method::GET,
        path: super::build_request_path(&parsed_url),
        protocol: parsed_url.scheme().to_string(),
        query_params: super::build_query_params(&parsed_url),
        raw_request: format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\n\r\n",
            super::build_request_path(&parsed_url),
            request_headers[0].value
        ),
        request_headers,
        request_id: "test-request".to_string(),
        url: parsed_url,
        tls_cipher_suite: None,
        tls_protocol: None,
    }
}

// ---------------------------------------------------------------------------
// CONNECT blind-tunnel regression tests (SSL interception OFF)
//
// When `tls_manager` is `None`, a CONNECT request is served by the blind TCP
// relay (`tunnel_blind_relay`) — no MITM, no decryption. These tests lock in
// M4: the proxy must connect the upstream FIRST and reply 502 on failure,
// rather than unconditionally sending a fake 200 before connecting.
// ---------------------------------------------------------------------------

/// Helper: send a raw CONNECT request through the proxy and return the first
/// HTTP response head line the client receives (e.g. "HTTP/1.1 502 Bad Gateway").
async fn send_connect_request_read_status_line(proxy_port: u16, target_port: u16) -> String {
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "CONNECT 127.0.0.1:{target_port} HTTP/1.1\r\n\
         Host: 127.0.0.1:{target_port}\r\n\
         \r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    // Read the proxy's response head.
    let mut response_buf = [0u8; 4096];
    let n = timeout(
        Duration::from_secs(3),
        client_stream.read(&mut response_buf),
    )
    .await
    .expect("timed out reading proxy response to CONNECT")
    .unwrap();
    let text = String::from_utf8_lossy(&response_buf[..n]).to_string();
    text.lines().next().unwrap_or("").to_string()
}

#[tokio::test]
async fn blind_tunnel_returns_502_when_upstream_unreachable() {
    // A port nobody is listening on (allocate_unused_port opens then closes,
    // so the port is free but nobody accepts — connect will be refused).
    let dead_port = allocate_unused_port();

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        // tls: None -> CONNECT goes through the blind relay (no MITM).
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let status_line = send_connect_request_read_status_line(proxy_port, dead_port).await;

    // The proxy must connect the upstream FIRST and reply 502 Bad Gateway on
    // failure, NOT a fake 200 Connection Established.
    assert!(
        status_line.starts_with("HTTP/1.1 502"),
        "expected 502 on upstream connect failure, got: {status_line}"
    );

    started_proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn blind_tunnel_returns_200_when_upstream_accepts() {
    // Positive control: with a live upstream, the blind relay must still
    // send 200 Connection Established before relaying.
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        // Accept the proxied connection so TcpStream::connect succeeds.
        let _ = upstream_listener.accept().await;
    });

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let status_line = send_connect_request_read_status_line(proxy_port, upstream_port).await;

    assert!(
        status_line.starts_with("HTTP/1.1 200"),
        "expected 200 Connection Established for live upstream, got: {status_line}"
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

// ---------------------------------------------------------------------------
// H3: send_direct_request must be bounded by an upstream timeout.
// A hanging upstream (accepts + reads request, then never responds) must NOT
// block send_direct_request forever — it must resolve within the timeout
// window and return an error (gateway-timeout semantics).
// ---------------------------------------------------------------------------

#[tokio::test]
async fn direct_request_times_out_on_hanging_upstream() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _timeout_guard =
        override_timeout_for_test(TimeoutKind::UpstreamRequest, Duration::from_millis(200));

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let upstream = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        // Read the request, then hang — TCP stays open, no response.
        let mut buf = [0_u8; 1024];
        let _ = stream.read(&mut buf).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });

    // Outer timeout (3s) is larger than the inner override (200ms): if
    // send_direct_request hangs, the outer timeout elapses and result.is_err().
    let result = timeout(
        Duration::from_secs(3),
        send_direct_request(
            "GET".to_string(),
            format!("http://127.0.0.1:{port}/"),
            Vec::new(),
            None,
        ),
    )
    .await;

    upstream.abort();

    assert!(result.is_ok(), "send_direct_request must not hang");
    let inner = result.unwrap();
    assert!(
        inner.is_err(),
        "send_direct_request must return an error on a hanging upstream"
    );
}

// ---------------------------------------------------------------------------
// H4: blind-tunnel relay must be bounded by an idle timeout.
//
// `tunnel_blind_relay` holds a semaphore permit (max 1024 concurrent conns).
// If an upstream accepts the TCP connection but then never speaks (idle), an
// unbounded `copy_bidirectional` would hold the permit forever, eventually
// exhausting the pool and rejecting all new connections. The relay must end
// within the idle-timeout window even when the upstream is silent.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn blind_tunnel_idle_upstream_times_out_and_releases_permit() {
    let _idle_guard =
        override_timeout_for_test(TimeoutKind::TunnelIdle, Duration::from_millis(200));

    // Upstream accepts the proxied TCP connection but then sleeps forever —
    // i.e. it never sends or receives any application bytes (idle tunnel).
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream = tokio::spawn(async move {
        let (_stream, _addr) = upstream_listener.accept().await.unwrap();
        // Accept but never speak. Aborted at end of test.
        tokio::time::sleep(Duration::from_secs(30)).await;
    });

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        // tls: None -> CONNECT goes through the blind relay (no MITM).
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    client
        .write_all(format!("CONNECT 127.0.0.1:{upstream_port} HTTP/1.1\r\n\r\n").as_bytes())
        .await
        .unwrap();

    // Read the 200 Connection Established head. The proxy writes this once the
    // upstream TCP connect succeeds, BEFORE entering copy_bidirectional.
    let mut head_buf = [0u8; 64];
    let head_n = timeout(Duration::from_secs(3), client.read(&mut head_buf))
        .await
        .expect("timed out waiting for 200 Connection Established")
        .unwrap();
    assert!(
        head_buf[..head_n].windows(6).any(|w| w == b"200 Co"),
        "expected 200 Connection Established, got: {}",
        String::from_utf8_lossy(&head_buf[..head_n])
    );

    // Now the relay is in copy_bidirectional with a silent upstream. The relay
    // MUST end within the (overridden) idle window — not hang for the upstream's
    // 30s sleep. We detect "relay ended" by a second read: with both sides idle
    // the client read would block forever until the proxy closes the tunnel
    // (idle timeout) and read returns Ok(0)/Err. The outer bound (3s) is much
    // larger than the 200ms override so a hanging relay fails clearly & fast.
    let relay_ended = timeout(Duration::from_secs(3), async {
        let mut buf = [0u8; 64];
        // Second read: no more data is coming (idle relay). Returns only
        // when the proxy closes the tunnel after the idle timeout.
        let _ = client.read(&mut buf).await;
    })
    .await;

    upstream.abort();
    started_proxy.server_handle.shutdown().await;

    assert!(
        relay_ended.is_ok(),
        "blind tunnel must end within the idle-timeout window, not hang for the upstream's sleep"
    );
}

// ---------------------------------------------------------------------------
// H4 (idle-reset): an ACTIVE long-lived tunnel must NOT be killed by the idle
// timeout. This is the regression the Phase 2 Task 6 review flagged: an overall
// cap (the old `timeout(idle, copy_bidirectional)`) kills legitimately quiet
// long-lived sessions (SSH-over-CONNECT, database tunnels, websocket-over-
// CONNECT). Only an IDLE-RESET — timer reset whenever bytes flow in EITHER
// direction — correctly distinguishes "hung/half-open" from "legitimately
// quiet long-lived".
//
// Here the idle override is 200ms but client + upstream exchange a byte every
// 100ms for 600ms (three times the idle window). The tunnel must SURVIVE the
// whole 600ms and only end once activity truly stops. If the relay used an
// overall cap it would end at ~200ms and the exchanges after that would fail.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn blind_tunnel_active_long_lived_survives_idle_timeout() {
    let _idle_guard =
        override_timeout_for_test(TimeoutKind::TunnelIdle, Duration::from_millis(200));

    // Upstream: accepts the proxied connection, then echoes back every byte it
    // receives at 100ms intervals for ~600ms. This keeps the tunnel alive well
    // past the 200ms idle window on BOTH directions (client->upstream writes
    // AND upstream->client echoes each reset the idle timer).
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream = tokio::spawn(async move {
        let (mut stream, _addr) = upstream_listener.accept().await.unwrap();
        // Echo loop: read a byte, write it back, repeat every 100ms.
        // We do ~7 rounds (700ms) so the test clearly outlasts the 200ms idle.
        for _ in 0..7 {
            let mut byte = [0u8; 1];
            match stream.read(&mut byte).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let _ = stream.write_all(&byte).await;
                }
            }
        }
        // After the exchange loop ends the upstream side closes; the client
        // side will then observe EOF.
    });

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    client
        .write_all(format!("CONNECT 127.0.0.1:{upstream_port} HTTP/1.1\r\n\r\n").as_bytes())
        .await
        .unwrap();

    // Read the 200 Connection Established head.
    let mut head_buf = [0u8; 64];
    let head_n = timeout(Duration::from_secs(3), client.read(&mut head_buf))
        .await
        .expect("timed out waiting for 200 Connection Established")
        .unwrap();
    assert!(
        head_buf[..head_n].windows(6).any(|w| w == b"200 Co"),
        "expected 200 Connection Established, got: {}",
        String::from_utf8_lossy(&head_buf[..head_n])
    );

    // Exchange a byte every 100ms for ~600ms — well past the 200ms idle window.
    // Each exchange MUST keep the tunnel alive (idle timer reset on BOTH the
    // client->upstream write and the upstream->client echo). With an overall
    // cap the tunnel would die at ~200ms and the 4th-6th exchanges would fail.
    let mut exchanged = 0usize;
    for i in 0..6 {
        sleep(Duration::from_millis(100)).await;
        // Write a byte to the upstream (through the tunnel).
        if client.write_all(b"A").await.is_err() {
            break;
        }
        // Read the echoed byte back. Use a generous outer bound: if the tunnel
        // was killed by an overall cap, this read would return early (EOF/error)
        // and we'd exchange fewer bytes than expected.
        let mut echo = [0u8; 1];
        let res = timeout(Duration::from_secs(2), client.read(&mut echo)).await;
        match res {
            Ok(Ok(n)) if n > 0 => exchanged += 1,
            _ => break,
        }
        let _ = i; // suppress unused var
    }

    upstream.abort();
    started_proxy.server_handle.shutdown().await;

    // The tunnel must have survived long enough to complete MULTIPLE exchanges
    // that span well beyond the 200ms idle window. If the relay used an overall
    // cap it would have ended at ~200ms (1-2 exchanges at most). Require at
    // least 3 to prove the idle-reset is actually resetting on activity.
    assert!(
        exchanged >= 3,
        "active long-lived tunnel was killed by the idle timeout: only {exchanged} bytes exchanged across the 200ms idle window (need >= 3 to prove idle-reset)"
    );
}

#[tokio::test]
async fn ssl_proxying_policy_routes_excluded_connect_to_blind_relay() {
    // Server-wiring coverage for the per-host policy: with a TLS manager
    // present (interception available), a host the exclude list rejects must
    // be blind-relayed — plaintext written after CONNECT comes back echoed —
    // while a host the policy allows is handed to the TLS acceptor instead,
    // where plaintext is NOT echoed. If the wiring regressed (policy ignored),
    // the excluded half would fail the TLS handshake and the echo never
    // arrives; if everything were blind-relayed, the allowed half would echo.
    fn test_tls_manager() -> Arc<crate::types::TlsManager> {
        let root_ca = aiproxy_tls_manager::RootCaPair::generate().unwrap();
        let storage = Arc::new(aiproxy_tls_manager::CertStorage::new_in_temp_dir());
        let server_config = root_ca.create_server_config(&storage, None).unwrap();
        Arc::new(crate::types::TlsManager {
            root_ca,
            storage,
            server_config,
            http2_enabled: false,
        })
    }

    let echo_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let echo_port = echo_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        // Accept every incoming connection and echo whatever arrives.
        loop {
            let Ok((mut stream, _)) = echo_listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 64];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let _ = stream.write_all(&buf[..n]).await;
                        }
                    }
                }
            });
        }
    });

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: true,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: Some(Arc::new(
                    crate::ssl_proxying::SslProxyingSettings {
                        include_enabled: false,
                        exclude_enabled: true,
                        include: Vec::new(),
                        exclude: vec![crate::ssl_proxying::SslProxyEntry {
                            pattern: "127.0.0.1".to_string(),
                            enabled: true,
                        }],
                    }
                    .to_runtime_config(),
                )),
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: Some(test_tls_manager()),
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    // Excluded host: blind relay. Piggyback plaintext right after the CONNECT
    // head so the leftover-replay path carries it, then expect it echoed.
    let mut excluded_client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    excluded_client
        .write_all(format!("CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\n\r\nPING").as_bytes())
        .await
        .unwrap();
    let mut head = vec![0u8; 4096];
    let head_len = excluded_client.read(&mut head).await.unwrap();
    let head_text = String::from_utf8_lossy(&head[..head_len]).to_string();
    assert!(
        head_text.starts_with("HTTP/1.1 200"),
        "excluded CONNECT must still be answered with 200, got: {head_text}"
    );
    let mut echo = Vec::new();
    let mut buf = [0u8; 16];
    loop {
        let n = timeout(Duration::from_millis(2_000), excluded_client.read(&mut buf))
            .await
            .expect("blind relay must echo the plaintext leftover")
            .unwrap();
        echo.extend_from_slice(&buf[..n]);
        if echo.len() >= 4 {
            break;
        }
    }
    assert_eq!(
        &echo[..4],
        b"PING",
        "leftover plaintext must survive the blind relay"
    );
    drop(excluded_client);

    // Allowed host: MITM. The same plaintext now reaches the TLS acceptor, so
    // it must NOT come back as an echo.
    let mut allowed_client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    allowed_client
        .write_all(format!("CONNECT localhost:{echo_port} HTTP/1.1\r\n\r\nPING").as_bytes())
        .await
        .unwrap();
    let mut mitm_buf = [0u8; 16];
    match timeout(
        Duration::from_millis(500),
        allowed_client.read(&mut mitm_buf),
    )
    .await
    {
        Ok(Ok(n)) => {
            assert_ne!(
                &mitm_buf[..n],
                &b"PING"[..],
                "policy-allowed host must be intercepted, not blind-relayed"
            );
        }
        Ok(Err(_)) | Err(_) => {
            // Connection closed or no data within the window — both are the
            // MITM outcome: the TLS acceptor swallowed the plaintext.
        }
    }

    started_proxy.server_handle.shutdown().await;
}

#[tokio::test]
async fn include_miss_tunnel_reports_complete_lifecycle_and_forwarded_bytes() {
    fn test_tls_manager() -> Arc<crate::types::TlsManager> {
        let root_ca = aiproxy_tls_manager::RootCaPair::generate().unwrap();
        let storage = Arc::new(aiproxy_tls_manager::CertStorage::new_in_temp_dir());
        let server_config = root_ca.create_server_config(&storage, None).unwrap();
        Arc::new(crate::types::TlsManager {
            root_ca,
            storage,
            server_config,
            http2_enabled: false,
        })
    }

    let echo_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let echo_port = echo_listener.local_addr().unwrap().port();
    let echo_task = tokio::spawn(async move {
        let (mut stream, _) = echo_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 64];
        while let Ok(read) = stream.read(&mut buffer).await {
            if read == 0 {
                break;
            }
            stream.write_all(&buffer[..read]).await.unwrap();
        }
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: true,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: Some(Arc::new(
                    crate::ssl_proxying::SslProxyingSettings {
                        include_enabled: true,
                        exclude_enabled: true,
                        // The localhost test target intentionally misses this
                        // allowlist, which is the Encrypted-group trigger.
                        include: vec![crate::ssl_proxying::SslProxyEntry {
                            pattern: "allowed.example".to_string(),
                            enabled: true,
                        }],
                        exclude: Vec::new(),
                    }
                    .to_runtime_config(),
                )),
            },
            workspace_id: Some("ws-encrypted".to_string()),
            event_emitter: None,
        },
        ProxyManagers {
            tls: Some(test_tls_manager()),
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    client
        .write_all(format!("CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut head = [0_u8; 128];
    let head_len = timeout(Duration::from_secs(2), client.read(&mut head))
        .await
        .expect("CONNECT response timed out")
        .unwrap();
    assert!(
        String::from_utf8_lossy(&head[..head_len]).starts_with("HTTP/1.1 200"),
        "Include miss must stay a working blind tunnel"
    );

    client.write_all(b"PING").await.unwrap();
    let mut echoed = vec![0_u8; 4];
    timeout(Duration::from_secs(2), client.read_exact(&mut echoed))
        .await
        .expect("blind relay did not return the echoed bytes")
        .unwrap();
    assert_eq!(&echoed, b"PING");
    client.shutdown().await.unwrap();
    drop(client);

    let terminal = loop {
        let update = timeout(
            Duration::from_secs(2),
            started_proxy.encrypted_tunnel_receiver.recv(),
        )
        .await
        .expect("encrypted tunnel update timed out")
        .expect("encrypted tunnel channel closed before a terminal update");
        assert_eq!(update.workspace_id, "ws-encrypted");
        assert_eq!(update.host, "127.0.0.1");
        assert_eq!(update.port, echo_port);
        assert_eq!(update.reason, crate::EncryptedTunnelReason::IncludeMiss);
        if update.status != crate::EncryptedTunnelStatus::Active {
            break update;
        }
    };
    assert_eq!(terminal.status, crate::EncryptedTunnelStatus::Completed);
    assert!(terminal.connect_ms.is_some());
    assert!(terminal.finished_at.is_some());
    assert!(terminal.sent_bytes >= 4);
    assert!(terminal.received_bytes >= 4);
    assert!(terminal.last_activity_at <= terminal.finished_at.clone().unwrap());

    started_proxy.server_handle.shutdown().await;
    echo_task.await.unwrap();
}

// ---------------------------------------------------------------------------
// H9: WebSocket relay must terminate after Close even without peer closeback
// ---------------------------------------------------------------------------

/// Poll the global WS registry until the session reaches a terminal state
/// (Closed, which also covers unregistered entries). Returns true once
/// terminal, false if the deadline elapses first.
async fn wait_for_ws_registry_closed(session_id: &str, deadline: Duration) -> bool {
    let registry = crate::ws::global_ws_registry();
    let result = timeout(deadline, async {
        loop {
            if registry.get_status(session_id) == crate::ws::WsConnectionStatus::Closed {
                return;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    result.is_ok()
}

#[tokio::test]
async fn ws_relay_terminates_after_close_without_peer_closeback() {
    // Upstream upgrades, sends one Close frame to the client, then NEVER
    // closebacks: it keeps the TCP socket fully open (no FIN) and sends
    // nothing further. The client also stays connected and never sends a
    // Close. Without a close-grace timeout the relay would wait forever on
    // the client read. With H9 it must terminate within the grace window and
    // the registry must reach a terminal state.
    let _ws_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _guard = override_timeout_for_test(TimeoutKind::WsCloseGrace, Duration::from_millis(300));

    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        // Read the upgrade request.
        let mut buffer = [0u8; 2048];
        let _ = stream.read(&mut buffer).await.unwrap();
        // Answer 101 Switching Protocols.
        stream
            .write_all(
                b"HTTP/1.1 101 Switching Protocols\r\n\
                  Upgrade: websocket\r\n\
                  Connection: Upgrade\r\n\
                  Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\
                  \r\n",
            )
            .await
            .unwrap();
        // Send one Close frame (server→client, unmasked, code 1000). The
        // relay forwards this to the client and marks upstream_done. Then we
        // HANG: keep the socket open, send nothing, never FIN. This simulates
        // a non-compliant / half-closed / packet-losing peer.
        let close_frame = [0x88u8, 0x02, 0x03, 0xE8]; // FIN+Close, len 2, code 1000
        stream.write_all(&close_frame).await.unwrap();
        // Hold the connection open until the test aborts us. We must NOT
        // shutdown()/close() — that would let the relay see clean EOF and
        // terminate regardless of the grace fix.
        sleep(Duration::from_secs(10)).await;
        let _ = stream;
    });

    let proxy_port = allocate_unused_port();
    let mut started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    // Drive the upgrade through the proxy ourselves so we can KEEP the client
    // side alive (send_ws_upgrade_via_proxy drops the client stream on return,
    // which would half-close the client and let the relay exit on clean EOF —
    // not the scenario under test).
    let target_url = format!("ws://127.0.0.1:{upstream_port}/chat");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\n\
         Host: 127.0.0.1:{upstream_port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    // Read the 101 response from the proxy.
    let mut response_buf = [0u8; 4096];
    let _n = timeout(
        Duration::from_secs(3),
        client_stream.read(&mut response_buf),
    )
    .await
    .expect("timed out reading proxy 101 response")
    .unwrap();

    // Capture the WS session id from the first completed (status!=0) session.
    let completed_session = timeout(Duration::from_secs(2), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for completed WS session");
    assert_eq!(completed_session.summary.status_code, 101);

    // Keep the client socket alive (do NOT shutdown) and DO NOT send a Close.
    // The relay must terminate within the grace window (300ms) purely from
    // the close-grace timeout firing after the upstream Close.
    let closed = wait_for_ws_registry_closed(
        &completed_session.id,
        // Generous outer bound: well beyond the 300ms grace, but far short of
        // the 30s+ a hung relay would take to trip the frame-read timeout.
        Duration::from_secs(2),
    )
    .await;

    upstream_task.abort();
    started_proxy.server_handle.shutdown().await;

    assert!(
        closed,
        "ws relay must terminate after Close even without peer closeback (within grace window)"
    );
}

// ---------------------------------------------------------------------------
// Upstream (chained) proxy — end-to-end through a real proxy server
// ---------------------------------------------------------------------------

/// Spawn a minimal HTTP CONNECT proxy on an ephemeral port.
///
/// Accepts one connection, reads the CONNECT head, records the requested
/// authority, then splices the tunnel to the real target. Returns the bound
/// port plus a handle to the recorded authority so a test can assert what the
/// chain actually asked for.
async fn spawn_mock_connect_proxy() -> (u16, Arc<std::sync::Mutex<Option<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let observed: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
    let observed_for_task = Arc::clone(&observed);

    tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();

        // Read the CONNECT head one byte at a time so no tunnel payload is
        // swallowed, mirroring what a real proxy must do.
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if client.read_exact(&mut byte).await.is_err() {
                return;
            }
            head.push(byte[0]);
        }
        let head_text = String::from_utf8_lossy(&head).into_owned();
        let authority = head_text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .map(str::to_string);
        *observed_for_task.lock().unwrap() = authority.clone();

        let Some(authority) = authority else { return };
        let Ok(mut upstream) = TcpStream::connect(&*authority).await else {
            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
            return;
        };

        if client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .is_err()
        {
            return;
        }

        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    });

    (port, observed)
}

fn upstream_proxy_runtime_config(
    proxy_port: u16,
    upstream_proxy: Option<std::sync::Arc<crate::upstream_proxy::UpstreamProxyConfig>>,
) -> ProxyRuntimeConfig {
    ProxyRuntimeConfig {
        port: proxy_port,
        ssl_enabled: false,
        http2_enabled: None,
        verify_upstream_tls: false,
        tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
        ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
        upstream_proxy,
        ssl_proxying: None,
    }
}

fn http_upstream_proxy(host: &str, port: u16, bypass: Vec<String>) -> crate::UpstreamProxyConfig {
    crate::UpstreamProxyConfig {
        protocol: crate::UpstreamProxyProtocol::Http,
        host: host.to_string(),
        port,
        username: None,
        password: None,
        bypass: std::sync::Arc::from(bypass),
    }
}

/// The core acceptance case: a plain HTTP request through AIProxy must reach
/// the origin *via* the configured upstream proxy, and the session detail must
/// say so.
#[tokio::test]
async fn plain_http_request_is_tunneled_through_the_upstream_proxy() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nCHAINED")
            .await
            .unwrap();
    });

    let (mock_proxy_port, observed_authority) = spawn_mock_connect_proxy().await;
    let proxy_port = allocate_unused_port();
    let mut started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            runtime: upstream_proxy_runtime_config(
                proxy_port,
                Some(std::sync::Arc::new(http_upstream_proxy(
                    "127.0.0.1",
                    mock_proxy_port,
                    Vec::new(),
                ))),
            ),
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/hello");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();
    client_stream.read_to_string(&mut response).await.unwrap();

    let session: ProxySessionDetail = timeout(Duration::from_secs(2), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for the completed session detail");

    assert!(response.contains("HTTP/1.1 200 OK"), "got: {response}");
    assert!(
        response.contains("CHAINED"),
        "the origin body must arrive through the chain, got: {response}"
    );
    assert_eq!(session.summary.status_code, 200);
    assert_eq!(
        session.via_upstream_proxy,
        Some(true),
        "the session must record that it went through the upstream proxy"
    );

    let authority = observed_authority.lock().unwrap().clone();
    assert_eq!(
        authority,
        Some(format!("127.0.0.1:{upstream_port}")),
        "the upstream proxy must receive a CONNECT for the real target"
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

/// A host on the bypass list must be dialed directly, and the session must be
/// labelled as direct rather than proxied.
#[tokio::test]
async fn bypassed_host_skips_the_upstream_proxy_and_is_labelled_direct() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nDIRECT")
            .await
            .unwrap();
    });

    // Point the chain at a closed port: if the bypass fails to apply, the
    // request errors instead of succeeding.
    let proxy_port = allocate_unused_port();
    let mut started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            runtime: upstream_proxy_runtime_config(
                proxy_port,
                Some(std::sync::Arc::new(http_upstream_proxy(
                    "127.0.0.1",
                    1,
                    vec!["127.0.0.1".to_string()],
                ))),
            ),
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/hello");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();
    client_stream.read_to_string(&mut response).await.unwrap();

    let session: ProxySessionDetail = timeout(Duration::from_secs(2), async {
        loop {
            let session = started_proxy.session_receiver.recv().await.unwrap();
            if session.summary.status_code != 0 {
                break session;
            }
        }
    })
    .await
    .expect("timed out waiting for the completed session detail");

    assert!(response.contains("DIRECT"), "got: {response}");
    assert_eq!(
        session.via_upstream_proxy,
        Some(false),
        "a bypassed host must be labelled as a direct connection"
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

/// A CONNECT blind tunnel (SSL interception off) must also traverse the chain.
#[tokio::test]
async fn connect_blind_tunnel_is_relayed_through_the_upstream_proxy() {
    // The "origin" just greets whoever connects, so the test can prove bytes
    // flowed end-to-end through both hops.
    let origin_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let origin_port = origin_listener.local_addr().unwrap().port();
    let origin_task = tokio::spawn(async move {
        let (mut stream, _) = origin_listener.accept().await.unwrap();
        stream.write_all(b"ORIGIN-HELLO").await.unwrap();
    });

    let (mock_proxy_port, observed_authority) = spawn_mock_connect_proxy().await;
    let proxy_port = allocate_unused_port();
    let started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            // ssl_enabled = false and no TLS manager -> blind relay path.
            runtime: upstream_proxy_runtime_config(
                proxy_port,
                Some(std::sync::Arc::new(http_upstream_proxy(
                    "127.0.0.1",
                    mock_proxy_port,
                    Vec::new(),
                ))),
            ),
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let connect_request = format!(
        "CONNECT 127.0.0.1:{origin_port} HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\n\r\n"
    );
    client.write_all(connect_request.as_bytes()).await.unwrap();

    // Bound the read at the CONNECT head terminator: the origin greeting can
    // arrive in the same TCP read as the 200 response, and discarding those
    // bytes would race with the relay on fast loopback connections.
    let mut raw = Vec::new();
    let header_end = timeout(Duration::from_secs(2), async {
        let mut chunk = [0u8; 256];
        loop {
            let read = client.read(&mut chunk).await?;
            if read == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "connection closed before the CONNECT response head completed",
                ));
            }
            raw.extend_from_slice(&chunk[..read]);
            if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                return Ok(position + 4);
            }
        }
    })
    .await
    .expect("timed out reading the CONNECT response")
    .unwrap();
    let response = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    assert!(
        response.contains("200 Connection Established"),
        "the tunnel must be established through the chain, got: {response}"
    );

    // Read the origin greeting that flowed back through both hops, reusing any
    // bytes that were coalesced with the CONNECT response.
    let mut greeting = raw[header_end..].to_vec();
    if greeting.len() < 12 {
        let missing = 12 - greeting.len();
        let mut rest = vec![0u8; missing];
        timeout(Duration::from_secs(2), client.read_exact(&mut rest))
            .await
            .expect("timed out reading the origin greeting")
            .unwrap();
        greeting.extend_from_slice(&rest);
    }
    assert_eq!(&greeting[..12], b"ORIGIN-HELLO");

    let authority = observed_authority.lock().unwrap().clone();
    assert_eq!(
        authority,
        Some(format!("127.0.0.1:{origin_port}")),
        "the blind tunnel must be opened via the upstream proxy"
    );

    started_proxy.server_handle.shutdown().await;
    origin_task.await.unwrap();
}

/// A dead upstream proxy must surface as an error, never as a silent direct
/// connection — that would leak traffic the user routed through the chain.
#[tokio::test]
async fn dead_upstream_proxy_fails_the_request_instead_of_bypassing_it() {
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    // The origin is alive and would answer a direct connection — so if the
    // request somehow succeeds, the chain was bypassed.
    let origin_task = tokio::spawn(async move {
        if let Ok((mut stream, _)) = upstream_listener.accept().await {
            let mut buffer = [0_u8; 1024];
            let _ = stream.read(&mut buffer).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nLEAKED",
                )
                .await;
        }
    });

    let proxy_port = allocate_unused_port();
    let started_proxy: StartedProxyServer = start_proxy_server(
        ProxyConfig {
            runtime: upstream_proxy_runtime_config(
                proxy_port,
                // Port 1 on loopback is reliably closed.
                Some(std::sync::Arc::new(http_upstream_proxy(
                    "127.0.0.1",
                    1,
                    Vec::new(),
                ))),
            ),
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let target_url = format!("http://127.0.0.1:{upstream_port}/hello");
    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let request = format!(
        "GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n"
    );
    client_stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();
    client_stream.read_to_string(&mut response).await.unwrap();

    assert!(
        !response.contains("LEAKED"),
        "traffic must never reach the origin directly when the chain is down, got: {response}"
    );
    assert!(
        response.contains("502") || response.contains("504"),
        "a dead upstream proxy should surface as a gateway error, got: {response}"
    );

    started_proxy.server_handle.shutdown().await;
    origin_task.abort();
}

// ---------------------------------------------------------------------------
// H2 forbidden request headers (RFC 9113 §8.2.2 / §8.3.1)
// ---------------------------------------------------------------------------

#[test]
fn h2_forbidden_headers_cover_host_and_connection_specific_names() {
    use crate::upstream::is_h2_forbidden_request_header;

    // `Host` is superseded by `:authority`; forwarding it makes strict servers
    // (Google's endpoints) reject the stream with PROTOCOL_ERROR.
    assert!(is_h2_forbidden_request_header("host"));
    assert!(is_h2_forbidden_request_header("Host"));
    assert!(is_h2_forbidden_request_header("HOST"));

    // Connection-specific headers are banned outright on h2.
    for name in [
        "connection",
        "Connection",
        "keep-alive",
        "Keep-Alive",
        "proxy-connection",
        "Proxy-Connection",
        "transfer-encoding",
        "Transfer-Encoding",
        "upgrade",
        "Upgrade",
        "te",
        "TE",
    ] {
        assert!(
            is_h2_forbidden_request_header(name),
            "{name} must not be forwarded on an h2 request"
        );
    }
}

#[test]
fn h2_forbidden_headers_do_not_over_match_ordinary_headers() {
    use crate::upstream::is_h2_forbidden_request_header;

    // Ordinary headers must survive — especially ones whose names merely
    // contain or resemble a forbidden token.
    for name in [
        "content-type",
        "content-length",
        "authorization",
        "user-agent",
        "accept",
        "cookie",
        "host-override",
        "x-host",
        "x-forwarded-host",
        "content-encoding",
        "tea",
        "",
    ] {
        assert!(
            !is_h2_forbidden_request_header(name),
            "{name} is a legitimate h2 header and must be forwarded"
        );
    }
}

/// HEAD and 304 carry metadata without a body. The response builder strips the
/// upstream framing headers, so it must re-emit the declared Content-Length
/// when the caller marks the response bodyless — otherwise hyper describes the
/// empty body as `content-length: 0`, breaking HEAD metadata and cache
/// revalidation (RFC 9110 §9.3.2 / §15.4.5).
#[test]
fn head_and_304_responses_keep_declared_content_length() {
    use crate::http_proxy::build_hyper_response_from_upstream;

    fn empty_body() -> http_body_util::combinators::BoxBody<bytes::Bytes, String> {
        use http_body_util::BodyExt;
        http_body_util::Full::new(bytes::Bytes::new())
            .map_err(|error: std::convert::Infallible| error.to_string())
            .boxed()
    }

    fn upstream_headers_with_length(len: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CONTENT_LENGTH,
            HeaderValue::from_str(len).expect("valid header value"),
        );
        headers
    }

    let head = build_hyper_response_from_upstream(
        StatusCode::OK,
        &upstream_headers_with_length("1234"),
        empty_body(),
        None,
        true,
    )
    .expect("HEAD response builds");
    assert_eq!(
        head.headers().get(http::header::CONTENT_LENGTH).unwrap(),
        "1234"
    );

    let not_modified = build_hyper_response_from_upstream(
        StatusCode::NOT_MODIFIED,
        &upstream_headers_with_length("5678"),
        empty_body(),
        None,
        true,
    )
    .expect("304 response builds");
    assert_eq!(
        not_modified
            .headers()
            .get(http::header::CONTENT_LENGTH)
            .unwrap(),
        "5678"
    );

    // A regular GET must NOT pin the upstream length: rewrite rules may have
    // changed the in-memory body, and hyper derives framing from Full<Bytes>.
    let regular_get = build_hyper_response_from_upstream(
        StatusCode::OK,
        &upstream_headers_with_length("1234"),
        empty_body(),
        None,
        false,
    )
    .expect("GET response builds");
    assert!(regular_get
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .is_none());

    // The spooled-stream path keeps its exact-length hint.
    let streamed = build_hyper_response_from_upstream(
        StatusCode::OK,
        &HeaderMap::new(),
        empty_body(),
        Some(7),
        false,
    )
    .expect("streamed response builds");
    assert_eq!(
        streamed
            .headers()
            .get(http::header::CONTENT_LENGTH)
            .unwrap(),
        "7"
    );
}

#[test]
fn h2_request_uri_is_absolute_without_userinfo_or_fragment() {
    use crate::upstream::h2_request_uri;

    // Absolute form with the authority intact — `:authority` is derived from
    // this URI, so origin-form here would leave the request without one.
    let url = url::Url::parse("https://example.com/api/v1?x=1").unwrap();
    assert_eq!(h2_request_uri(&url), "https://example.com/api/v1?x=1");

    // Non-default ports must survive into the authority.
    let url = url::Url::parse("https://example.com:8443/a").unwrap();
    assert_eq!(h2_request_uri(&url), "https://example.com:8443/a");

    // Credentials (deprecated userinfo, forbidden in `:authority` per RFC
    // 9113 §8.3.1) and the fragment must not leak into the URI.
    let url = url::Url::parse("https://user:pass@example.com/a?x=1#frag").unwrap();
    assert_eq!(h2_request_uri(&url), "https://example.com/a?x=1");

    // IPv6 authorities keep their brackets; `Url` drops the default port,
    // which is semantically equivalent.
    let url = url::Url::parse("https://[2001:db8::5]:8443/a").unwrap();
    assert_eq!(h2_request_uri(&url), "https://[2001:db8::5]:8443/a");
    let url = url::Url::parse("https://[2001:db8::5]/a").unwrap();
    assert_eq!(h2_request_uri(&url), "https://[2001:db8::5]/a");

    // The result must remain a URI http accepts (a regression here would
    // otherwise surface as a send-time builder failure per request).
    let uri: http::Uri = h2_request_uri(&url).parse().unwrap();
    assert_eq!(uri.host(), Some("[2001:db8::5]"));
    assert_eq!(uri.port(), None);
    assert_eq!(uri.path(), "/a");
}

// ---------------------------------------------------------------------------
// SSL proxying policy
// ---------------------------------------------------------------------------

fn ssl_entry(pattern: &str, enabled: bool) -> crate::ssl_proxying::SslProxyEntry {
    crate::ssl_proxying::SslProxyEntry {
        pattern: pattern.to_string(),
        enabled,
    }
}

#[test]
fn ssl_proxying_intercepts_everything_when_unconfigured() {
    use crate::ssl_proxying::SslProxyingSettings;

    // Two empty lists must behave exactly like the pre-feature proxy, or
    // enabling the setting would silently stop capturing traffic.
    let policy = SslProxyingSettings {
        include_enabled: false,
        exclude_enabled: false,
        include: Vec::new(),
        exclude: Vec::new(),
    }
    .to_runtime_config();

    for host in ["example.com", "api.example.com", "127.0.0.1", "[::1]"] {
        assert!(
            policy.should_intercept(host),
            "{host} should be intercepted"
        );
    }
}

#[test]
fn ssl_proxying_exclude_wins_over_include() {
    use crate::ssl_proxying::SslProxyingSettings;

    // The exclude list is the escape hatch a user reaches for when an app
    // breaks; a broad include pattern must not be able to defeat it.
    let policy = SslProxyingSettings {
        include_enabled: true,
        exclude_enabled: true,
        include: vec![ssl_entry("*", true)],
        exclude: vec![ssl_entry("*.pinned.com", true)],
    }
    .to_runtime_config();

    assert!(policy.should_intercept("example.com"));
    assert!(!policy.should_intercept("api.pinned.com"));
    assert!(
        !policy.should_intercept("pinned.com"),
        "suffix covers the apex"
    );
}

#[test]
fn ssl_proxying_include_list_switches_to_allowlist_mode() {
    use crate::ssl_proxying::SslProxyingSettings;

    let policy = SslProxyingSettings {
        include_enabled: true,
        exclude_enabled: false,
        include: vec![
            ssl_entry("*.example.com", true),
            ssl_entry("single.test", true),
        ],
        exclude: Vec::new(),
    }
    .to_runtime_config();

    assert!(policy.should_intercept("api.example.com"));
    assert!(policy.should_intercept("example.com"));
    assert!(policy.should_intercept("single.test"));
    // Anything not listed is relayed blind once an include list exists.
    assert!(!policy.should_intercept("other.com"));
    assert!(!policy.should_intercept("sub.single.test"));
}

#[test]
fn ssl_proxying_include_master_switch_off_ignores_retained_entries() {
    use crate::ssl_proxying::SslProxyingSettings;

    // The whole point of the master switch: patterns stay in the list, but
    // flipping it off restores "decrypt everything not excluded" without the
    // user deleting or re-adding anything.
    let policy = SslProxyingSettings {
        include_enabled: false,
        exclude_enabled: false,
        include: vec![ssl_entry("*.example.com", true)],
        exclude: Vec::new(),
    }
    .to_runtime_config();

    assert!(policy.should_intercept("api.example.com"));
    assert!(policy.should_intercept("other.com"));
}

#[test]
fn ssl_proxying_disabled_entries_are_ignored() {
    use crate::ssl_proxying::SslProxyingSettings;

    // A retained-but-disabled entry must not capture anything.
    let policy = SslProxyingSettings {
        include_enabled: true,
        exclude_enabled: false,
        include: vec![
            ssl_entry("*.example.com", true),
            ssl_entry("*.disabled.com", false),
        ],
        exclude: Vec::new(),
    }
    .to_runtime_config();

    assert!(policy.should_intercept("api.example.com"));
    assert!(!policy.should_intercept("api.disabled.com"));
    assert!(!policy.should_intercept("other.com"));
}

#[test]
fn ssl_proxying_exclude_master_switch_off_disarms_escape_hatch() {
    use crate::ssl_proxying::SslProxyingSettings;

    // Turning the exclude master switch off means even a matching pinned host
    // is intercepted. Deliberately dangerous, so the default stays on; the
    // test just pins down the semantics.
    let policy = SslProxyingSettings {
        include_enabled: true,
        exclude_enabled: false,
        include: vec![ssl_entry("*", true)],
        exclude: vec![ssl_entry("*.pinned.com", true)],
    }
    .to_runtime_config();

    assert!(policy.should_intercept("api.pinned.com"));
}

#[test]
fn ssl_proxying_legacy_json_migrates_to_entry_switches() {
    // Workspaces saved before the per-entry switches existed stored plain
    // string arrays. A non-empty include was an allowlist and the exclude list
    // was always in effect; deserialization must preserve both.
    let settings: crate::ssl_proxying::SslProxyingSettings =
        serde_json::from_str(r#"{"include":["*.example.com"],"exclude":["*.tiktokv.com"]}"#)
            .unwrap();

    assert!(settings.include_enabled);
    assert!(settings.exclude_enabled);
    assert_eq!(settings.include, vec![ssl_entry("*.example.com", true)]);
    assert_eq!(settings.exclude, vec![ssl_entry("*.tiktokv.com", true)]);
}

#[test]
fn ssl_proxying_legacy_empty_include_json_stays_decrypt_all() {
    use crate::ssl_proxying::SslProxyingSettings;

    // An empty legacy include meant "decrypt everything not excluded"; it must
    // not come back as an allowlist with no entries.
    let settings: SslProxyingSettings =
        serde_json::from_str(r#"{"include":[],"exclude":["*.pinned.com"]}"#).unwrap();
    let policy = settings.to_runtime_config();

    assert!(!settings.include_enabled);
    assert!(settings.exclude_enabled);
    assert!(policy.should_intercept("example.com"));
    assert!(!policy.should_intercept("api.pinned.com"));
}

#[test]
fn ssl_proxying_new_json_round_trips_master_switches() {
    // The current shape (entry arrays plus master switches) must survive a
    // save/load round trip unchanged.
    let settings: crate::ssl_proxying::SslProxyingSettings = serde_json::from_str(
        r#"{
                "includeEnabled": true,
                "excludeEnabled": true,
                "include": [{"pattern": "*.example.com", "enabled": true}],
                "exclude": [{"pattern": "*.pinned.com", "enabled": false}]
            }"#,
    )
    .unwrap();

    let encoded = serde_json::to_string(&settings).unwrap();
    let decoded: crate::ssl_proxying::SslProxyingSettings = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, settings);
}

#[test]
fn ssl_proxying_runtime_default_keeps_recommended_exclusions() {
    // The runtime config's Default must mirror SslProxyingSettings::default(),
    // not derive empty/empty — otherwise a caller resolving "unconfigured"
    // through the config type silently intercepts the known-pinning hosts.
    let policy = crate::ssl_proxying::SslProxyingConfig::default();
    assert!(!policy.include_enabled, "default is not an allowlist");
    assert!(
        policy.exclude_enabled,
        "default keeps the exclude escape hatch on"
    );
    assert!(
        policy.include.is_empty(),
        "default must not be an allowlist"
    );
    assert!(
        !policy.should_intercept("api22-normal-c-alisg.tiktokv.com"),
        "runtime default must keep the recommended exclusions"
    );
    assert!(policy.should_intercept("example.com"));
}

#[test]
fn ssl_proxying_exact_ipv6_patterns_match_bracketed_connect_hosts() {
    use crate::ssl_proxying::SslProxyingSettings;

    // `server.rs` derives the policy host from `Url::host_str()`, which keeps
    // the `[...]` brackets of an IPv6 authority. An exact pattern spelled the
    // way a user (or the defaults) would type it must still take effect.
    let policy = SslProxyingSettings {
        include_enabled: false,
        exclude_enabled: true,
        include: Vec::new(),
        exclude: vec![ssl_entry("2001:db8::5", true)],
    }
    .to_runtime_config();

    assert!(
        !policy.should_intercept("[2001:db8::5]"),
        "bracketed CONNECT host must match the bare exclude pattern"
    );
    assert!(policy.should_intercept("[2001:db8::6]"));

    let allowlist = SslProxyingSettings {
        include_enabled: true,
        exclude_enabled: false,
        include: vec![ssl_entry("2001:db8::5", true)],
        exclude: Vec::new(),
    }
    .to_runtime_config();

    assert!(allowlist.should_intercept("[2001:db8::5]"));
    assert!(!allowlist.should_intercept("[2001:db8::6]"));
}

#[test]
fn ssl_proxying_defaults_exclude_known_pinning_hosts() {
    use crate::ssl_proxying::SslProxyingSettings;

    let policy = SslProxyingSettings::default().to_runtime_config();

    assert!(
        policy.include.is_empty(),
        "default must not be an allowlist"
    );
    for host in [
        "api22-normal-c-alisg.tiktokv.com",
        "mssdk22-normal-alisg.tiktokv.com",
        "gateway.icloud.com.cn",
        "apps.apple.com",
        "amp-api-edge.apps.apple.com",
        "play.googleapis.com",
        "android.clients.google.com",
        "accounts.google.com",
    ] {
        assert!(
            !policy.should_intercept(host),
            "{host} is a known pinning-sensitive default exclusion"
        );
    }
    for host in [
        "firebaseremoteconfig.googleapis.com",
        "ssl.gstatic.com",
        "lh3.googleusercontent.com",
        "www.googleapis.com",
    ] {
        assert!(
            policy.should_intercept(host),
            "{host} is ordinary API/CDN traffic and must stay inspectable"
        );
    }
    // Ordinary hosts still get captured out of the box.
    assert!(policy.should_intercept("example.com"));
    assert!(policy.should_intercept("www.apple.com"));
}

#[test]
fn ssl_proxying_normalizes_blank_pattern_entries() {
    use crate::ssl_proxying::SslProxyingSettings;

    // A textarea round-trip leaves blank lines and stray whitespace behind; a
    // blank pattern must not become a match-everything rule.
    let policy = SslProxyingSettings {
        include_enabled: false,
        exclude_enabled: true,
        include: Vec::new(),
        exclude: vec![
            ssl_entry("  ", true),
            ssl_entry("", true),
            ssl_entry("  *.example.com  ", true),
        ],
    }
    .to_runtime_config();

    assert_eq!(policy.exclude.len(), 1);
    assert!(!policy.should_intercept("api.example.com"));
    assert!(policy.should_intercept("unrelated.com"));
}

// ---------------------------------------------------------------------------
// Client handshake rejection classification
// ---------------------------------------------------------------------------

#[test]
fn client_handshake_rejection_separates_pinning_from_untrusted_root() {
    use crate::connect::{classify_client_handshake_error, ClientHandshakeRejection};

    fn as_io(error: rustls::Error) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidData, error)
    }

    // An untrusted root is a setup problem the user can fix, so it must stay
    // distinguishable from a client that simply pins.
    assert_eq!(
        classify_client_handshake_error(&as_io(rustls::Error::AlertReceived(
            rustls::AlertDescription::UnknownCA
        ))),
        ClientHandshakeRejection::UntrustedRoot
    );

    for alert in [
        rustls::AlertDescription::CertificateUnknown,
        rustls::AlertDescription::BadCertificate,
        rustls::AlertDescription::AccessDenied,
    ] {
        assert_eq!(
            classify_client_handshake_error(&as_io(rustls::Error::AlertReceived(alert))),
            ClientHandshakeRejection::CertificateRejected,
            "{alert:?} means the cert was refused after the handshake reached it"
        );
    }

    // A protocol failure is neither, and a plain I/O error carries no rustls
    // error to downcast to.
    assert_eq!(
        classify_client_handshake_error(&as_io(rustls::Error::AlertReceived(
            rustls::AlertDescription::HandshakeFailure
        ))),
        ClientHandshakeRejection::Other
    );
    assert_eq!(
        classify_client_handshake_error(&std::io::Error::from(std::io::ErrorKind::UnexpectedEof)),
        ClientHandshakeRejection::Other
    );
}

// ---------------------------------------------------------------------------
// P1-3: every phase that waits on a client must be bounded by
// CLIENT_HEADER_READ_TIMEOUT.
//
// A client that connects and then never speaks would otherwise pin one of the
// 1024 connection-semaphore permits indefinitely (slow-loris exhaustion).
// The pre-hyper header probe always had a ceiling, but hyper applied NONE on
// kept-alive connections because no Timer was installed — so a client that
// completed request #1 and then stalled forever held its permit. Both layers
// now share the same overridable ceiling.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn silent_client_connections_are_reaped_within_the_header_read_ceiling() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _header_guard =
        override_timeout_for_test(TimeoutKind::ClientHeaderRead, Duration::from_millis(300));

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    // Open several concurrent connections that never send a request line.
    let mut clients = Vec::new();
    for _ in 0..16 {
        clients.push(TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap());
    }

    // Each must be answered (400) and closed within a few ceiling periods —
    // concurrently, not serialized behind each other or behind 30s defaults.
    for client in clients.iter_mut() {
        let mut response = String::new();
        timeout(Duration::from_secs(2), client.read_to_string(&mut response))
            .await
            .expect("silent connection must be reaped by the server")
            .unwrap();
        assert!(
            response.starts_with("HTTP/1.1 400"),
            "server should answer a silent client with 400, got {response:?}"
        );
    }

    // The reaped connections released their permits: a normal request still
    // goes through end-to-end afterwards.
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
    });

    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let target_url = format!("http://127.0.0.1:{upstream_port}/after-reap");
    client_stream
        .write_all(
            format!("GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut response = String::new();
    timeout(
        Duration::from_secs(2),
        client_stream.read_to_string(&mut response),
    )
    .await
    .expect("post-reap request must complete")
    .unwrap();
    assert!(response.contains("HTTP/1.1 200 OK"));

    started_proxy.server_handle.shutdown().await;
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn stalled_keepalive_client_is_reaped_within_the_header_read_ceiling() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _header_guard =
        override_timeout_for_test(TimeoutKind::ClientHeaderRead, Duration::from_millis(300));

    // Upstream answers with a keep-alive response (no `Connection: close`),
    // so hyper keeps the client connection open for a follow-up request.
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    let upstream_response = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nHello".to_vec();
    let expected_body: &[u8] = b"Hello";
    let upstream_task = tokio::spawn(async move {
        let (mut stream, _) = upstream_listener.accept().await.unwrap();
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await.unwrap();
        stream.write_all(&upstream_response).await.unwrap();
        // Keep the upstream socket open; only the CLIENT stall is under test.
        tokio::time::sleep(Duration::from_secs(10)).await;
    });

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let mut client_stream = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let target_url = format!("http://127.0.0.1:{upstream_port}/first");
    client_stream
        .write_all(
            format!("GET {target_url} HTTP/1.1\r\nHost: 127.0.0.1:{upstream_port}\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();

    // Read through the end of the first response's fixed 5-byte body, then go
    // silent — never sending the second request's headers. Match on the body
    // rather than exact wire bytes: hyper rebuilds response heads (adds
    // `date`, lowercases header names), so they are not byte-identical to the
    // upstream's.
    let mut first_response = Vec::new();
    loop {
        let mut chunk = [0_u8; 512];
        let bytes_read = client_stream.read(&mut chunk).await.unwrap();
        assert!(
            bytes_read > 0,
            "connection closed before the first response completed"
        );
        first_response.extend_from_slice(&chunk[..bytes_read]);
        if first_response.ends_with(expected_body) {
            break;
        }
    }

    // Without an installed Timer + header_read_timeout this read hangs
    // forever and pins the connection permit; it must now hit EOF within a
    // few ceiling periods once hyper's header-read deadline elapses.
    // Any bytes beyond the first response would be unsolicited; only EOF (or
    // a connection error) is expected.
    let mut tail = Vec::new();
    timeout(Duration::from_secs(2), async {
        loop {
            let mut chunk = [0_u8; 512];
            match client_stream.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => tail.extend_from_slice(&chunk[..n]),
            }
        }
    })
    .await
    .expect("stalled keep-alive connection must be closed by the server");
    assert!(
        !String::from_utf8_lossy(&tail).contains("HTTP/1.1"),
        "no further responses were requested, got {tail:?}"
    );

    started_proxy.server_handle.shutdown().await;
    upstream_task.abort();
}

// P2-6: the header probe used to rearm its timeout on every read, so a client
// that drips one byte at a time could hold a connection permit forever. The
// probe now enforces one total budget (like hyper's header_read_timeout), so a
// slow-loris connection must be answered with 400 and closed.
#[tokio::test]
async fn byte_by_byte_slow_loris_is_reaped_by_the_total_header_budget() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _header_guard =
        override_timeout_for_test(TimeoutKind::ClientHeaderRead, Duration::from_millis(300));

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    let (mut reader, mut writer) = client.into_split();

    // One byte every 100ms: each gap is well under the 300ms ceiling, which is
    // exactly what defeated the old per-read timer. The full request would take
    // over 4s; the total budget must cut it off.
    let drip = tokio::spawn(async move {
        for byte in b"GET / HTTP/1.1\r\nHost: example.com\r\n\r\n" {
            if writer.write_all(&[*byte]).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });

    let mut response = Vec::new();
    timeout(Duration::from_secs(3), async {
        let mut chunk = [0_u8; 512];
        loop {
            match reader.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(bytes_read) => response.extend_from_slice(&chunk[..bytes_read]),
            }
        }
    })
    .await
    .expect("a byte-by-byte slow-loris must be reaped by the total header budget");

    let text = String::from_utf8_lossy(&response);
    // N-5: when the reaping close lands while the drip writer is mid-write,
    // the OS surfaces it as a TCP RST and the 400 answer is discarded — the
    // client then sees a reset with zero bytes. That IS the budget reaping
    // the connection; only fail when bytes arrived and they were NOT the 400
    // answer (which would mean the slow-loris survived the budget).
    assert!(
        text.is_empty() || text.starts_with("HTTP/1.1 400"),
        "slow-loris should be answered with 400 or reaped mid-write (reset, no bytes), got {text:?}"
    );

    drip.abort();
    started_proxy.server_handle.shutdown().await;
}

// P2-2: a client that sends headers and then stalls before delivering the body
// used to pin a connection permit forever (no response, no session, no log).
// The body read is now bounded and answered with 408.
#[tokio::test]
async fn stalled_request_body_is_answered_with_408() {
    let _timeout_lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
    let _body_guard =
        override_timeout_for_test(TimeoutKind::ClientBodyRead, Duration::from_millis(300));

    let proxy_port = allocate_unused_port();
    let started_proxy = start_proxy_server(
        ProxyConfig {
            runtime: ProxyRuntimeConfig {
                port: proxy_port,
                ssl_enabled: false,
                http2_enabled: None,
                verify_upstream_tls: false,
                tls_verify_hosts: std::sync::Arc::from(Vec::<String>::new()),
                ssl_blind_hosts: std::sync::Arc::from(Vec::<String>::new()),
                upstream_proxy: None,
                ssl_proxying: None,
            },
            workspace_id: None,
            event_emitter: None,
        },
        ProxyManagers {
            tls: None,
            breakpoint: None,
            rewrite: None,
            map: None,
            script: None,
            throttle: None,
            dns: None,
        },
    )
    .await
    .unwrap();

    let mut client = TcpStream::connect(("127.0.0.1", proxy_port)).await.unwrap();
    client
        .write_all(
            b"POST http://example.com/upload HTTP/1.1\r\nHost: example.com\r\nContent-Length: 1000\r\n\r\n",
        )
        .await
        .unwrap();

    let mut response = String::new();
    timeout(Duration::from_secs(2), client.read_to_string(&mut response))
        .await
        .expect("a stalled request body must be reaped by the body-read budget")
        .unwrap();
    assert!(
        response.starts_with("HTTP/1.1 408"),
        "stalled body should be answered with 408, got {response:?}"
    );

    started_proxy.server_handle.shutdown().await;
}
