use super::common::*;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;

use crate::bootstrap::session_detail_errors;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetSessionDetailInput {
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetSessionDetailContentInput {
    pub session_id: String,
    pub include_raw_request: Option<bool>,
    pub include_raw_response: Option<bool>,
    pub include_request_body_text: Option<bool>,
    pub include_response_body_text: Option<bool>,
    pub include_request_body_base64: Option<bool>,
    pub include_response_body_base64: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionBodyPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    base64_deferred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    base64_text: Option<String>,
    /// Provenance of any outer HTTP Content-Encoding removal. Omitted for
    /// legacy rows and unchanged bodies, matching the shared optional field.
    #[serde(skip_serializing_if = "Option::is_none")]
    body_layer_source: Option<aiproxy_protobuf::BodyLayerSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    encoding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inline_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mime_type: Option<String>,
    size_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_deferred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    truncated: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetailPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    client_address: Option<String>,
    cookies: Vec<ProxyHeaderEntry>,
    id: String,
    query_params: Vec<ProxyHeaderEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_request_head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_request_deferred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_response_head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_response: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_response_deferred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_body: Option<SessionBodyPayload>,
    request_headers: Vec<ProxyHeaderEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_body: Option<SessionBodyPayload>,
    response_headers: Vec<ProxyHeaderEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    map_traces: Vec<aiproxy_proxy_core::MapTrace>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    rewrite_traces: Vec<aiproxy_proxy_core::RewriteTrace>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    script_traces: Vec<aiproxy_rule_engine::ScriptTrace>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    throttle_traces: Vec<aiproxy_proxy_core::ThrottleTrace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    server_ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tls_cipher_suite: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tls_protocol: Option<String>,
    summary: ProxySessionSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    timing: Option<ProxyTimingBreakdown>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timing_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trailers: Option<Vec<ProxyHeaderEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    h2_stream_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    via_upstream_proxy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<aiproxy_proxy_core::SessionFailure>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionBodyContentPatchPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    base64_deferred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    base64_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inline_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text_deferred: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetailContentPatchPayload {
    session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_request_deferred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_response: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_response_deferred: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_body: Option<SessionBodyContentPatchPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_body: Option<SessionBodyContentPatchPayload>,
}

const SESSION_NOT_FOUND_CODE: &str = "SESSION_NOT_FOUND";

use super::common::app_error_with_details;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionsExceptInput {
    pub keep_session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSessionsInput {
    pub session_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetFocusedHostsInput {
    pub hosts: Vec<String>,
}

// M14: made async so the heavy DB + body-file deletion is offloaded to
// `spawn_blocking` inside `AppState::delete_sessions_except`, instead of
// running on the IPC thread under the global DB mutex. Returns a `Result`
// because Tauri requires async commands with reference inputs to do so.
#[tauri::command]
pub async fn delete_sessions_except(
    input: DeleteSessionsExceptInput,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    state.delete_sessions_except(&input.keep_session_id).await?;
    Ok(())
}

// H4: batch delete by explicit ids (multi-select). Same M14 async shape as
// `delete_sessions_except`: the heavy DB + body-file deletion is offloaded to
// `spawn_blocking` inside `AppState::delete_sessions`.
#[tauri::command]
pub async fn delete_sessions(
    input: DeleteSessionsInput,
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    state.delete_sessions(input.session_ids).await?;
    Ok(())
}

#[tauri::command]
pub fn set_focused_hosts(input: SetFocusedHostsInput, state: State<'_, Arc<AppState>>) {
    // Kept synchronous: pure in-memory `HashSet<String>` swap behind a short
    // mutex; no DB, file, or network work (P1-3 allowlist).
    state.set_focused_hosts(input.hosts);
}

#[tauri::command]
pub fn get_bootstrap_status(state: State<'_, Arc<AppState>>) -> BootstrapStatus {
    // Kept synchronous: clones a small in-memory status snapshot; no I/O.
    state.read_status()
}

#[tauri::command]
pub async fn list_sessions(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ProxySessionSummary>, String> {
    let state = Arc::clone(state.inner());
    list_sessions_offloaded(state).await
}

/// P1-3: reading sessions clones the whole in-memory summary cache (bounded at
/// 15,000 entries) and the IPC layer then serializes that large JSON payload.
/// Run the clone on the blocking pool so a busy capture does not park the IPC
/// path. The cache read itself is lock-only; tests cover the async entry point.
async fn list_sessions_offloaded(state: Arc<AppState>) -> Result<Vec<ProxySessionSummary>, String> {
    run_blocking_command("list_sessions", move || Ok(state.read_sessions())).await
}

#[tauri::command]
pub async fn list_encrypted_tunnels(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<aiproxy_proxy_core::EncryptedTunnelSummary>, String> {
    let state = Arc::clone(state.inner());
    list_encrypted_tunnels_offloaded(state).await
}

/// P1-3: clones up to 5,000 encrypted-tunnel summaries into one large JSON
/// response; offloaded for the same reason as `list_sessions`.
async fn list_encrypted_tunnels_offloaded(
    state: Arc<AppState>,
) -> Result<Vec<aiproxy_proxy_core::EncryptedTunnelSummary>, String> {
    run_blocking_command("list_encrypted_tunnels", move || {
        Ok(state.read_encrypted_tunnels())
    })
    .await
}

#[tauri::command]
pub async fn get_session_detail(
    input: GetSessionDetailInput,
    state: State<'_, Arc<AppState>>,
) -> Result<SessionDetailPayload, String> {
    let state = Arc::clone(state.inner());
    get_session_detail_offloaded(state, input).await
}

/// P1-3: on a cold cache this reads the detail row from SQLite (waiting on the
/// global DB mutex), decodes body references, and builds a JSON payload that
/// can embed large inline bodies. Offload the entire operation to the blocking
/// pool instead of running it inline on the IPC path.
async fn get_session_detail_offloaded(
    state: Arc<AppState>,
    input: GetSessionDetailInput,
) -> Result<SessionDetailPayload, String> {
    run_blocking_command("get_session_detail", move || {
        get_session_detail_impl(state.as_ref(), &input)
    })
    .await
}

fn get_session_detail_impl(
    state: &AppState,
    input: &GetSessionDetailInput,
) -> Result<SessionDetailPayload, String> {
    let detail = read_session_detail_or_not_found(state, "get_session_detail", &input.session_id)?;
    let payload = build_session_detail_payload(&detail);

    log_session_detail_serialization_stats(&detail, &payload);

    Ok(payload)
}

#[tauri::command]
pub async fn get_session_detail_content(
    input: GetSessionDetailContentInput,
    state: State<'_, Arc<AppState>>,
) -> Result<SessionDetailContentPatchPayload, String> {
    // M16: the DB read + body base64-encode (build_session_detail_content_patch
    // calls body.base64_text() on request/response bodies) is CPU/IO-bound and
    // can be large; offload so the IPC worker is not parked.
    let state = Arc::clone(state.inner());
    run_blocking_command("get_session_detail_content", move || {
        get_session_detail_content_impl(state.as_ref(), &input)
    })
    .await
}

fn get_session_detail_content_impl(
    state: &AppState,
    input: &GetSessionDetailContentInput,
) -> Result<SessionDetailContentPatchPayload, String> {
    let detail =
        read_session_detail_or_not_found(state, "get_session_detail_content", &input.session_id)?;
    let payload = build_session_detail_content_patch(&detail, input)?;
    log_session_detail_content_stats(&detail, &payload, input);
    Ok(payload)
}

/// Shared not-found mapping for both detail IPC commands.
///
/// `AppState::read_session_detail` propagates database errors unchanged, so only
/// a genuine `Ok(None)` (the row does not exist) becomes SESSION_NOT_FOUND here;
/// DB/decode/IO failures keep their structured, classified error code.
fn read_session_detail_or_not_found(
    state: &AppState,
    command_name: &'static str,
    session_id: &str,
) -> Result<ProxySessionDetail, String> {
    match state.read_session_detail(session_id)? {
        Some(detail) => Ok(detail),
        None => {
            log_session_not_found(command_name, session_id, state);
            Err(session_not_found_error(session_id))
        }
    }
}

fn session_not_found_error(session_id: &str) -> String {
    app_error_with_details(
        SESSION_NOT_FOUND_CODE,
        &format!("Captured session {session_id} was not found."),
        serde_json::json!({ "sessionId": session_id }),
    )
}

fn log_session_not_found(command_name: &str, session_id: &str, state: &AppState) {
    let sessions = state.read_sessions();
    let summary = sessions.iter().find(|session| session.id == session_id);

    tracing::warn!(
        component = "desktop.sessions",
        event = "session_detail_not_found",
        command_name = %command_name,
        session_id = %session_id,
        session_count = sessions.len(),
        summary_in_memory = summary.is_some(),
        method = summary.as_ref().map_or("", |s| s.method.as_str()),
        host = summary.as_ref().map_or("", |s| s.host.as_str()),
        path = summary.as_ref().map_or("", |s| s.path.as_str()),
        url = summary.as_ref().map_or("", |s| s.url.as_str()),
        status_code = summary.as_ref().map_or(0, |s| s.status_code),
        started_at = summary.as_ref().map_or("", |s| s.started_at.as_str()),
        finished_at = summary.as_ref().map_or("", |s| s.finished_at.as_str()),
        "session_detail_not_found"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use aiproxy_proxy_core::ProxyBodyReference;

    #[test]
    fn session_not_found_error_uses_structured_app_error_payload() {
        let error = session_not_found_error("session-1");
        let payload: serde_json::Value = serde_json::from_str(&error).expect("valid json");

        assert_eq!(payload["code"], "SESSION_NOT_FOUND");
        assert_eq!(payload["details"]["sessionId"], "session-1");
    }

    fn make_session_detail(via_upstream_proxy: Option<bool>) -> ProxySessionDetail {
        make_session_detail_for("session-1", via_upstream_proxy)
    }

    #[test]
    fn a_dropped_request_stays_incomplete_while_an_empty_response_has_no_payload() {
        use aiproxy_proxy_core::BodyCaptureState;
        let mut detail = make_session_detail(None);
        detail.request_body_state = Some(BodyCaptureState::Dropped);
        detail.response_body_state = Some(BodyCaptureState::Empty);

        let payload = build_session_detail_payload(&detail);

        let request = payload
            .request_body
            .expect("dropped request must block repeat");
        assert_eq!(request.truncated, Some(true));
        assert_eq!(request.size_bytes, 0);
        assert_eq!(request.base64_deferred, None);
        assert!(payload.response_body.is_none());
    }

    fn make_session_detail_for(
        session_id: &str,
        via_upstream_proxy: Option<bool>,
    ) -> ProxySessionDetail {
        ProxySessionDetail {
            client_address: None,
            cookies: Vec::new(),
            failure: None,
            id: session_id.to_string(),
            query_params: Vec::new(),
            raw_request_head: None,
            raw_response_head: None,
            request_body: None,
            request_body_state: None,
            request_headers: Vec::new(),
            response_body: None,
            response_body_state: None,
            response_headers: Vec::new(),
            map_traces: Vec::new(),
            rewrite_traces: Vec::new(),
            server_ip: None,
            tls_cipher_suite: None,
            tls_protocol: None,
            summary: ProxySessionSummary {
                id: session_id.to_string(),
                method: "GET".to_string(),
                host: "example.com".to_string(),
                path: "/".to_string(),
                protocol: "HTTP/1.1".to_string(),
                scheme: "http".to_string(),
                http_version: "1.1".to_string(),
                transport_protocol: "tcp".to_string(),
                application_protocol: "http".to_string(),
                started_at: "2026-09-18T00:00:00Z".to_string(),
                finished_at: "2026-09-18T00:00:01Z".to_string(),
                duration_ms: 1000,
                size_bytes: 0,
                status_code: 200,
                url: "http://example.com/".to_string(),
                response_mime_type: None,
                failure: None,
            },
            script_traces: Vec::new(),
            throttle_traces: Vec::new(),
            timing: None,
            timing_source: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy,
        }
    }

    fn make_test_state() -> (AppState, tempfile::TempDir) {
        use aiproxy_db::body_store::BodyStore;
        use std::sync::Mutex;

        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let dir = tempfile::tempdir().expect("tempdir");
        let body_store = Arc::new(BodyStore::new(dir.path().join("bodies")));
        body_store.ensure_dir().unwrap();
        let state = AppState::new(Arc::new(Mutex::new(conn)), body_store);
        (state, dir)
    }

    fn poison_db(db: &Arc<std::sync::Mutex<aiproxy_db::rusqlite::Connection>>) {
        let db_clone = Arc::clone(db);
        let handle = std::thread::spawn(move || {
            let _guard = db_clone.lock().unwrap();
            panic!("intentional poison for test");
        });
        handle.join().ok();
    }

    fn content_input(session_id: &str) -> GetSessionDetailContentInput {
        GetSessionDetailContentInput {
            session_id: session_id.to_string(),
            include_raw_request: Some(true),
            include_raw_response: Some(true),
            include_request_body_text: Some(true),
            include_response_body_text: Some(true),
            include_request_body_base64: Some(true),
            include_response_body_base64: Some(true),
        }
    }

    fn error_payload(error: &str) -> serde_json::Value {
        serde_json::from_str(error).expect("command errors must be structured JSON")
    }

    fn insert_summary_and_detail_rows(
        state: &AppState,
        id: &str,
        summary_status_code: &str,
        detail_via_upstream_proxy: Option<&str>,
    ) {
        let conn = state.lock_db_for_ipc().unwrap();
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, started_at, finished_at, status_code, url)
             VALUES (?1, 'GET', 'example.com', '/', 'HTTP/1.1',
                     '2026-09-18T00:00:00Z', '2026-09-18T00:00:01Z', ?2, 'http://example.com/')",
            aiproxy_db::rusqlite::params![id, summary_status_code],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_details
                (id, session_summary_id, query_params, cookies, request_headers, response_headers,
                 via_upstream_proxy)
             VALUES (?1, ?2, '[]', '[]', '[]', '[]', ?3)",
            aiproxy_db::rusqlite::params![format!("{id}-detail"), id, detail_via_upstream_proxy],
        )
        .unwrap();
    }

    fn reset_detail_json_columns(state: &AppState, id: &str) {
        let conn = state.lock_db_for_ipc().unwrap();
        conn.execute(
            "UPDATE session_details
                SET query_params = '[]', cookies = '[]', request_headers = '[]',
                    response_headers = '[]', request_body_ref = NULL, response_body_ref = NULL,
                    timing = NULL, trailers = NULL
              WHERE session_summary_id = ?1",
            [id],
        )
        .unwrap();
    }

    fn set_detail_column(state: &AppState, id: &str, column: &str, value: &str) {
        let conn = state.lock_db_for_ipc().unwrap();
        conn.execute(
            &format!("UPDATE session_details SET {column} = ?1 WHERE session_summary_id = ?2"),
            aiproxy_db::rusqlite::params![value, id],
        )
        .unwrap();
    }

    // H6: `get_session_detail` must surface the upstream-proxy routing flag
    // recorded by proxy-core; dropping it here leaves `viaUpstreamProxy`
    // permanently undefined on the frontend.
    #[test]
    fn build_session_detail_payload_forwards_via_upstream_proxy() {
        for expected in [Some(true), Some(false)] {
            let detail = make_session_detail(expected);
            let payload = build_session_detail_payload(&detail);

            assert_eq!(payload.via_upstream_proxy, expected);

            let json = serde_json::to_value(&payload).expect("serializable payload");
            assert_eq!(json["viaUpstreamProxy"], serde_json::json!(expected));
        }
    }

    #[test]
    fn build_session_detail_payload_omits_via_upstream_proxy_when_unknown() {
        let detail = make_session_detail(None);
        let payload = build_session_detail_payload(&detail);

        assert_eq!(payload.via_upstream_proxy, None);

        let json = serde_json::to_value(&payload).expect("serializable payload");
        assert!(
            json.get("viaUpstreamProxy").is_none(),
            "viaUpstreamProxy must be omitted when the routing decision is unknown"
        );
    }

    // The shared BodyReference carries optional outer Content-Encoding
    // provenance; the desktop IPC payload must forward it for the Inspector
    // and omit it for legacy/unknown references.
    #[test]
    fn build_session_detail_payload_forwards_body_layer_source() {
        let mut detail = make_session_detail(None);
        let payload = build_session_detail_payload(&detail);
        let json = serde_json::to_value(&payload).expect("serializable payload");
        assert!(json.get("responseBody").is_none());

        detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            vec![0, 0, 0, 0, 0],
            Some("application/grpc".to_string()),
            5,
            false,
            false,
            Some(aiproxy_protobuf::BodyLayerSource::Decoded),
        ));
        let payload = build_session_detail_payload(&detail);
        let json = serde_json::to_value(&payload).expect("serializable payload");
        assert_eq!(json["responseBody"]["bodyLayerSource"], "decoded");

        detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            b"legacy".to_vec(),
            Some("application/grpc".to_string()),
            6,
            false,
            false,
            None,
        ));
        let payload = build_session_detail_payload(&detail);
        let json = serde_json::to_value(&payload).expect("serializable payload");
        assert!(
            json["responseBody"].get("bodyLayerSource").is_none(),
            "legacy references without provenance must omit bodyLayerSource"
        );
    }

    // P1-8: the Rust detail payload must mirror `SessionDetail.failure` so a
    // failing session's origin/kind/message reaches the inspector instead of
    // silently disappearing at the IPC boundary.
    #[test]
    fn build_session_detail_payload_forwards_failure() {
        let mut detail = make_session_detail(None);
        let payload = build_session_detail_payload(&detail);
        let json = serde_json::to_value(&payload).expect("serializable payload");
        assert!(json.get("failure").is_none());

        let failure = aiproxy_proxy_core::SessionFailure::upstream(
            "connect_timeout",
            "The upstream connection timed out.",
        );
        detail.set_failure(Some(failure));
        let payload = build_session_detail_payload(&detail);
        let json = serde_json::to_value(&payload).expect("serializable payload");
        assert_eq!(json["failure"]["origin"], "upstream");
        assert_eq!(json["failure"]["kind"], "connect_timeout");
        assert_eq!(json["summary"]["failure"], json["failure"]);
    }

    // P1-8 / 1-D: the shared fixtures under packages/shared-types are fed to
    // the TypeScript `SessionDetail` parser and compared against this Rust
    // serializer, so a renamed/added/removed field or a lost `failure` on
    // either side breaks a test suite (the original Rust/TS drift).
    #[test]
    fn build_session_detail_payload_matches_shared_contract_fixtures() {
        let expected_no_failure: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/shared-types/src/contract-fixtures/session-detail.json"
        )))
        .expect("session-detail fixture is valid JSON");
        let actual_no_failure =
            serde_json::to_value(build_session_detail_payload(&make_session_detail(None)))
                .expect("serializable detail payload");
        assert_eq!(
            actual_no_failure, expected_no_failure,
            "SessionDetailPayload without failure drifted from the shared TS contract fixture"
        );

        let expected_with_failure: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/shared-types/src/contract-fixtures/session-detail-with-failure.json"
        )))
        .expect("session-detail-with-failure fixture is valid JSON");
        let mut detail = make_session_detail(None);
        detail.set_failure(Some(aiproxy_proxy_core::SessionFailure::upstream(
            "connect_timeout",
            "The upstream connection timed out.",
        )));
        let actual_with_failure = serde_json::to_value(build_session_detail_payload(&detail))
            .expect("serializable detail payload");
        assert_eq!(
            actual_with_failure, expected_with_failure,
            "SessionDetailPayload with failure drifted from the shared TS contract fixture"
        );
    }

    // O-4: only a genuinely missing row may become SESSION_NOT_FOUND. Both
    // detail commands still load a stored session normally.
    #[test]
    fn session_detail_commands_report_session_not_found_only_for_missing_rows() {
        let (state, _dir) = make_test_state();

        let detail_error = get_session_detail_impl(
            &state,
            &GetSessionDetailInput {
                session_id: "missing".to_string(),
            },
        )
        .expect_err("a missing session detail must fail");
        let detail_payload = error_payload(&detail_error);
        assert_eq!(detail_payload["code"], "SESSION_NOT_FOUND");
        assert_eq!(detail_payload["details"]["sessionId"], "missing");

        let content_error = get_session_detail_content_impl(&state, &content_input("missing"))
            .expect_err("missing session content must fail");
        let content_payload = error_payload(&content_error);
        assert_eq!(content_payload["code"], "SESSION_NOT_FOUND");
        assert_eq!(content_payload["details"]["sessionId"], "missing");

        insert_summary_and_detail_rows(&state, "session-1", "200", None);

        let detail = get_session_detail_impl(
            &state,
            &GetSessionDetailInput {
                session_id: "session-1".to_string(),
            },
        )
        .expect("stored session detail must load");
        assert_eq!(detail.id, "session-1");
        assert_eq!(detail.summary.id, "session-1");

        let content = get_session_detail_content_impl(&state, &content_input("session-1"))
            .expect("stored session content must load");
        assert_eq!(content.session_id, "session-1");
    }

    // O-4 / WP-04C: deterministic detail decode errors are distinguished from
    // uncategorised query failures, and neither is downgraded to SESSION_NOT_FOUND.
    #[test]
    fn get_session_detail_surfaces_db_errors_instead_of_session_not_found() {
        let (state, _dir) = make_test_state();

        // Decode failure: rows exist but a column carries a corrupt type.
        insert_summary_and_detail_rows(&state, "decode-error", "200", Some("not-an-integer"));
        let decode_error = get_session_detail_impl(
            &state,
            &GetSessionDetailInput {
                session_id: "decode-error".to_string(),
            },
        )
        .expect_err("a detail decode failure must surface an error");
        let payload = error_payload(&decode_error);
        assert_eq!(payload["code"], "SESSION_DETAIL_DECODE_ERROR");
        assert_ne!(payload["code"], "SESSION_NOT_FOUND");

        // Query failure: the table disappears between capture and read.
        insert_summary_and_detail_rows(&state, "query-error", "200", None);
        {
            let conn = state.lock_db_for_ipc().unwrap();
            conn.execute_batch("DROP TABLE session_details;").unwrap();
        }
        let query_error = get_session_detail_impl(
            &state,
            &GetSessionDetailInput {
                session_id: "query-error".to_string(),
            },
        )
        .expect_err("a detail query failure must surface an error");
        let payload = error_payload(&query_error);
        assert_eq!(payload["code"], "INTERNAL_ERROR");
        assert_ne!(payload["code"], "SESSION_NOT_FOUND");
    }

    #[test]
    fn get_session_detail_content_surfaces_db_errors_instead_of_session_not_found() {
        let (state, _dir) = make_test_state();
        insert_summary_and_detail_rows(&state, "content-query-error", "200", None);
        {
            let conn = state.lock_db_for_ipc().unwrap();
            conn.execute_batch("ALTER TABLE session_details RENAME TO session_details_offline;")
                .unwrap();
        }

        let error = get_session_detail_content_impl(&state, &content_input("content-query-error"))
            .expect_err("a detail query failure must surface an error");
        let payload = error_payload(&error);
        assert_eq!(payload["code"], "INTERNAL_ERROR");
        assert_ne!(payload["code"], "SESSION_NOT_FOUND");
    }

    // The detail row loads, but the summary lookup fails to decode the stored
    // row. That is a deterministic decode failure, never "not found".
    #[test]
    fn get_session_detail_content_surfaces_summary_decode_errors() {
        let (state, _dir) = make_test_state();
        insert_summary_and_detail_rows(&state, "summary-decode-error", "not-an-integer", None);

        let error = get_session_detail_content_impl(&state, &content_input("summary-decode-error"))
            .expect_err("a summary decode failure must surface an error");
        let payload = error_payload(&error);
        assert_eq!(payload["code"], "SESSION_DETAIL_DECODE_ERROR");
        assert_ne!(payload["code"], "SESSION_NOT_FOUND");
        let message = payload["message"].as_str().expect("error message string");
        assert!(
            message.contains("load session summary"),
            "unexpected message: {message}"
        );
    }

    // ADR-005: both detail commands keep DB_POISONED fail-closed.
    #[test]
    fn session_detail_commands_keep_db_poisoned_error() {
        let (state, _dir) = make_test_state();
        let db = Arc::clone(state.read_db_connection());
        poison_db(&db);

        let detail_error = get_session_detail_impl(
            &state,
            &GetSessionDetailInput {
                session_id: "session-1".to_string(),
            },
        )
        .expect_err("poisoned detail read must fail");
        assert_eq!(error_payload(&detail_error)["code"], "DB_POISONED");

        let content_error = get_session_detail_content_impl(&state, &content_input("session-1"))
            .expect_err("poisoned detail content read must fail");
        assert_eq!(error_payload(&content_error)["code"], "DB_POISONED");
    }

    // O-4 / 0-C export semantics: `save_response_files`' `write_response_file`
    // (commands/files.rs) counts `read_session_detail` `Ok(None)` as skipped and
    // `Err` as failed. Lock in that both in-cache sessions take those distinct
    // channels: a deleted detail row is a skip (missing), while a DB read failure
    // is a failure rather than missing/skipped.
    #[test]
    fn export_classification_separates_missing_detail_from_db_read_failure() {
        let (state, _dir) = make_test_state();
        for id in ["missing-detail", "db-read-failure"] {
            tauri::async_runtime::block_on(
                state.upsert_session_async(make_session_detail_for(id, None)),
            );
        }
        assert_eq!(state.read_sessions().len(), 2);

        let mut skipped_count = 0usize;
        let mut failed_count = 0usize;

        // A session whose detail row is truly gone: export skips it as missing.
        {
            let conn = state.lock_db_for_ipc().unwrap();
            conn.execute(
                "DELETE FROM session_details WHERE session_summary_id = 'missing-detail'",
                [],
            )
            .unwrap();
        }
        match state.read_session_detail("missing-detail") {
            Ok(None) => skipped_count += 1,
            Ok(Some(_)) => panic!("deleted detail row must not load"),
            Err(error) => panic!("a missing row must not be reported as a DB failure: {error}"),
        }

        // A DB read error: export must count it as failed, not missing/skipped.
        {
            let conn = state.lock_db_for_ipc().unwrap();
            conn.execute_batch("ALTER TABLE session_details RENAME TO session_details_offline;")
                .unwrap();
        }
        match state.read_session_detail("db-read-failure") {
            Err(error) => {
                assert_eq!(error_payload(&error)["code"], "INTERNAL_ERROR");
                failed_count += 1;
            }
            Ok(Some(_)) => panic!("renamed detail table must not load"),
            Ok(None) => panic!("a DB read failure must not be classified as missing/skipped"),
        }

        assert_eq!(skipped_count, 1);
        assert_eq!(failed_count, 1);
    }

    // O-4 low residual: valid JSON columns written by capture-store must
    // round-trip exactly; the stricter decoding must not drop timing, trailers,
    // pseudo-header flags, or body references for legitimate rows.
    #[test]
    fn session_detail_round_trips_json_columns_without_degrading() {
        use aiproxy_proxy_core::ProxyBodyReference;

        let (state, _dir) = make_test_state();
        let mut detail = make_session_detail_for("json-roundtrip", Some(true));
        let query_params = vec![ProxyHeaderEntry {
            name: "page".into(),
            value: "2".into(),
            is_pseudo: None,
        }];
        let cookies = vec![ProxyHeaderEntry {
            name: "sid".into(),
            value: "abc".into(),
            is_pseudo: None,
        }];
        let request_headers = vec![
            ProxyHeaderEntry {
                name: "Host".into(),
                value: "example.com".into(),
                is_pseudo: None,
            },
            ProxyHeaderEntry {
                name: ":method".into(),
                value: "GET".into(),
                is_pseudo: Some(true),
            },
        ];
        let response_headers = vec![ProxyHeaderEntry {
            name: "X-Response".into(),
            value: "2".into(),
            is_pseudo: None,
        }];
        let trailers = vec![ProxyHeaderEntry {
            name: "x-trailer".into(),
            value: "done".into(),
            is_pseudo: None,
        }];
        let timing = ProxyTimingBreakdown {
            connect_ms: Some(5),
            connection_reused: Some(true),
            connection_wait_ms: Some(1),
            dns_ms: Some(2),
            request_send_ms: Some(3),
            response_read_ms: Some(4),
            tls_ms: Some(6),
            total_ms: Some(21),
            waiting_ms: Some(7),
        };
        detail.query_params = query_params.clone();
        detail.cookies = cookies.clone();
        detail.request_headers = request_headers.clone();
        detail.response_headers = response_headers.clone();
        detail.trailers = Some(trailers.clone());
        detail.timing = Some(timing.clone());
        detail.timing_source = Some("proxy".into());
        detail.request_body = Some(ProxyBodyReference::from_decoded_bytes(
            b"req-body".to_vec(),
            Some("text/plain".into()),
            8,
            false,
            true,
            None,
        ));
        detail.response_body = Some(ProxyBodyReference::from_decoded_bytes(
            vec![0, 1],
            Some("application/octet-stream".into()),
            2,
            true,
            false,
            None,
        ));

        tauri::async_runtime::block_on(state.upsert_session_async(detail));

        let loaded = get_session_detail_impl(
            &state,
            &GetSessionDetailInput {
                session_id: "json-roundtrip".to_string(),
            },
        )
        .expect("valid JSON columns must decode");

        assert_eq!(loaded.query_params, query_params);
        assert_eq!(loaded.cookies, cookies);
        assert_eq!(loaded.request_headers, request_headers);
        assert_eq!(loaded.response_headers, response_headers);
        assert_eq!(loaded.trailers, Some(trailers));
        assert_eq!(loaded.timing, Some(timing));
        assert_eq!(loaded.timing_source.as_deref(), Some("proxy"));

        let request_body = loaded.request_body.as_ref().expect("request body");
        assert_eq!(request_body.inline_text.as_deref(), Some("req-body"));
        assert_eq!(request_body.mime_type.as_deref(), Some("text/plain"));
        assert_eq!(request_body.encoding.as_deref(), Some("utf-8"));
        assert_eq!(request_body.size_bytes, 8);

        let response_body = loaded.response_body.as_ref().expect("response body");
        assert_eq!(response_body.base64_deferred, Some(true));
        assert_eq!(response_body.base64_text, None);
        assert_eq!(response_body.inline_text, None);
        assert_eq!(response_body.size_bytes, 2);
        assert_eq!(response_body.truncated, Some(true));

        // `get_session_detail` defers base64 bodies; fetch the content patch to
        // prove the stored body reference still decodes to the original bytes.
        let content = get_session_detail_content_impl(&state, &content_input("json-roundtrip"))
            .expect("deferred content must load");
        let content_response = content
            .response_body
            .as_ref()
            .expect("response body content");
        assert_eq!(content_response.base64_text.as_deref(), Some("AAE="));
        assert_eq!(content_response.inline_text, None);
        assert_eq!(content_response.base64_deferred, Some(false));
    }

    // O-4 low residual / WP-04C: a row whose inline JSON columns are corrupt
    // must fail with the deterministic decode code (never degrade to empty
    // headers/default timing or SESSION_NOT_FOUND).
    #[test]
    fn session_detail_row_json_decode_failures_return_decode_error() {
        let (state, _dir) = make_test_state();
        insert_summary_and_detail_rows(&state, "json-decode-error", "200", None);

        let cases: [(&str, &str, &str); 10] = [
            ("query_params", "not json", "query_params"),
            ("cookies", "{}", "cookies"),
            (
                "request_headers",
                "[{\"name\":\"Host\"}]",
                "request_headers",
            ),
            ("response_headers", "null", "response_headers"),
            ("request_body_ref", "not json", "request_body_ref"),
            (
                "response_body_ref",
                "{\"truncated\":\"yes\"}",
                "response_body_ref",
            ),
            (
                "request_body_ref",
                "{\"size_bytes\":1,\"truncated\":false,\"base64_text\":\"!!!not-base64!!!\"}",
                "request_body_ref",
            ),
            ("timing", "not json", "timing"),
            ("timing", "{\"total_ms\":\"slow\"}", "timing"),
            ("trailers", "[{\"name\":\"x-trailer\"}]", "trailers"),
        ];

        for (column, malformed, expected_field) in cases {
            reset_detail_json_columns(&state, "json-decode-error");
            set_detail_column(&state, "json-decode-error", column, malformed);

            let error = get_session_detail_impl(
                &state,
                &GetSessionDetailInput {
                    session_id: "json-decode-error".to_string(),
                },
            )
            .expect_err("a corrupt JSON column must fail the detail read");
            let payload = error_payload(&error);
            assert_eq!(
                payload["code"], "SESSION_DETAIL_DECODE_ERROR",
                "column {column}"
            );
            assert_ne!(payload["code"], "SESSION_NOT_FOUND", "column {column}");
            let message = payload["message"].as_str().expect("error message string");
            assert!(
                message.contains(expected_field),
                "column {column} error should name {expected_field}: {message}"
            );
        }

        // The content command shares read_session_detail and must propagate the
        // same decode failure instead of answering from a silently degraded row.
        reset_detail_json_columns(&state, "json-decode-error");
        set_detail_column(&state, "json-decode-error", "trailers", "not json");
        let error = get_session_detail_content_impl(&state, &content_input("json-decode-error"))
            .expect_err("a corrupt JSON column must fail the content read");
        assert_eq!(error_payload(&error)["code"], "SESSION_DETAIL_DECODE_ERROR");
    }

    // WP-04C: deferred body content that points at a missing file is a
    // deterministic missing-fragment failure, not a generic retryable error.
    #[test]
    fn get_session_detail_content_reports_missing_body_fragment() {
        let (state, _dir) = make_test_state();
        insert_summary_and_detail_rows(&state, "missing-fragment", "200", None);
        {
            let conn = state.lock_db_for_ipc().unwrap();
            conn.execute(
                "UPDATE session_details
                    SET response_body_ref = ?1
                  WHERE session_summary_id = 'missing-fragment'",
                [serde_json::json!({
                    "encoding": "utf-8",
                    "file_path": "missing-fragment/response.body",
                    "mime_type": "text/plain",
                    "size_bytes": 5,
                    "truncated": false
                })
                .to_string()],
            )
            .unwrap();
        }

        let input = GetSessionDetailContentInput {
            session_id: "missing-fragment".to_string(),
            include_raw_request: Some(false),
            include_raw_response: Some(false),
            include_request_body_text: Some(false),
            include_response_body_text: Some(true),
            include_request_body_base64: Some(false),
            include_response_body_base64: Some(false),
        };
        let error = get_session_detail_content_impl(&state, &input)
            .expect_err("a missing body fragment must fail the content read");
        let payload = error_payload(&error);
        assert_eq!(payload["code"], "SESSION_DETAIL_FRAGMENT_NOT_FOUND");
        let message = payload["message"].as_str().expect("error message string");
        assert!(
            message.contains("read session body fragment"),
            "unexpected message: {message}"
        );
    }

    // P1-3: the migrated async command bodies keep the exact same outputs and
    // structured error contracts while running through the blocking pool.
    #[test]
    fn async_list_and_detail_command_bodies_keep_outputs_and_error_contracts() {
        let (state, _dir) = make_test_state();
        // `list_sessions` returns the in-memory summary cache, so seed through
        // the regular capture/upsert path (which fills both cache and DB).
        tauri::async_runtime::block_on(
            state.upsert_session_async(make_session_detail_for("session-1", None)),
        );
        let state = Arc::new(state);

        let sessions = tauri::async_runtime::block_on(list_sessions_offloaded(Arc::clone(&state)))
            .expect("list sessions");
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "session-1");

        let tunnels =
            tauri::async_runtime::block_on(list_encrypted_tunnels_offloaded(Arc::clone(&state)))
                .expect("list encrypted tunnels");
        assert!(tunnels.is_empty());

        let detail = tauri::async_runtime::block_on(get_session_detail_offloaded(
            Arc::clone(&state),
            GetSessionDetailInput {
                session_id: "session-1".to_string(),
            },
        ))
        .expect("stored detail loads through the async path");
        assert_eq!(detail.id, "session-1");
        assert_eq!(detail.summary.id, "session-1");

        let missing = tauri::async_runtime::block_on(get_session_detail_offloaded(
            Arc::clone(&state),
            GetSessionDetailInput {
                session_id: "missing".to_string(),
            },
        ))
        .expect_err("missing session must still fail");
        assert_eq!(error_payload(&missing)["code"], "SESSION_NOT_FOUND");
    }

    // P1-3 regression: hold the global SQLite connection lock on another
    // thread while a single-threaded async runtime runs `get_session_detail`.
    // The command must wait on the blocking pool, leaving the async executor
    // free to run other work (the heartbeat). If the DB read ever moves back
    // inline, the heartbeat cannot run until the lock is released and the
    // assertion fails.
    #[test]
    fn get_session_detail_offload_keeps_async_executor_responsive_during_db_lock_contention() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let (state, _dir) = make_test_state();
        insert_summary_and_detail_rows(&state, "session-1", "200", None);
        let state = Arc::new(state);

        let db = Arc::clone(state.read_db_connection());
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _guard = db.lock().expect("hold the DB connection");
            let _ = locked_tx.send(());
            // Released by the async heartbeat only after it observed the
            // command pending. If the command ran inline, the heartbeat could
            // not run and this holder would time out instead.
            let _ = release_rx.recv_timeout(Duration::from_secs(3));
        });
        locked_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("DB lock holder must acquire the connection first");

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("build current-thread runtime");
        let detail_finished = Arc::new(AtomicBool::new(false));

        let (detail_result, heartbeat_saw_pending) = runtime.block_on(async {
            let detail_finished_for_task = Arc::clone(&detail_finished);
            let state_for_task = Arc::clone(&state);
            let detail = async move {
                let result = get_session_detail_offloaded(
                    state_for_task,
                    GetSessionDetailInput {
                        session_id: "session-1".to_string(),
                    },
                )
                .await;
                detail_finished_for_task.store(true, Ordering::SeqCst);
                result
            };
            let heartbeat = async {
                let mut saw_pending = false;
                for _ in 0..100 {
                    tokio::task::yield_now().await;
                    if !detail_finished.load(Ordering::SeqCst) {
                        saw_pending = true;
                        // Let the DB holder finish; the command has already
                        // been observed waiting on the blocking pool.
                        let _ = release_tx.send(());
                        break;
                    }
                }
                saw_pending
            };
            let (detail_result, heartbeat_saw_pending) = tokio::join!(detail, heartbeat);
            (detail_result, heartbeat_saw_pending)
        });

        holder.join().expect("DB lock holder thread joins");
        assert!(
            heartbeat_saw_pending,
            "the async executor must stay responsive while get_session_detail waits on the DB lock"
        );
        let detail = detail_result.expect("cold detail read completes once the lock is released");
        assert_eq!(detail.id, "session-1");
    }
}

fn log_session_detail_serialization_stats(
    detail: &ProxySessionDetail,
    payload: &SessionDetailPayload,
) {
    if !session_stats::is_enabled() {
        return;
    }

    let serialization_started_at = Instant::now();
    let result = serde_json::to_vec(payload);
    let serialization_elapsed_us = serialization_started_at.elapsed().as_micros();

    match result {
        Ok(json) => {
            session_stats::record(
                "session_detail_serialize_stats",
                &[
                    ("session_id", detail.id.clone()),
                    ("method", detail.summary.method.clone()),
                    ("status_code", detail.summary.status_code.to_string()),
                    ("json_bytes", json.len().to_string()),
                    ("serialize_elapsed_us", serialization_elapsed_us.to_string()),
                    (
                        "resident_memory_bytes_estimate",
                        detail.resident_memory_bytes_estimate().to_string(),
                    ),
                    (
                        "raw_request_included",
                        payload.raw_request.is_some().to_string(),
                    ),
                    (
                        "raw_response_included",
                        payload.raw_response.is_some().to_string(),
                    ),
                    (
                        "request_body_text_included",
                        payload
                            .request_body
                            .as_ref()
                            .and_then(|body| body.inline_text.as_ref())
                            .is_some()
                            .to_string(),
                    ),
                    (
                        "response_body_text_included",
                        payload
                            .response_body
                            .as_ref()
                            .and_then(|body| body.inline_text.as_ref())
                            .is_some()
                            .to_string(),
                    ),
                    (
                        "request_body_storage",
                        detail
                            .request_body
                            .as_ref()
                            .map_or("none", |body| body.storage_kind())
                            .to_string(),
                    ),
                    (
                        "response_body_storage",
                        detail
                            .response_body
                            .as_ref()
                            .map_or("none", |body| body.storage_kind())
                            .to_string(),
                    ),
                ],
            );
        }
        Err(error) => {
            session_stats::record(
                "session_detail_serialize_failed",
                &[
                    ("session_id", detail.id.clone()),
                    ("serialize_elapsed_us", serialization_elapsed_us.to_string()),
                    ("error", error.to_string()),
                ],
            );
        }
    }
}

fn log_session_detail_content_stats(
    detail: &ProxySessionDetail,
    payload: &SessionDetailContentPatchPayload,
    input: &GetSessionDetailContentInput,
) {
    if !session_stats::is_enabled() {
        return;
    }

    session_stats::record(
        "session_detail_content_serialize_stats",
        &[
            ("session_id", detail.id.clone()),
            ("method", detail.summary.method.clone()),
            ("status_code", detail.summary.status_code.to_string()),
            (
                "json_bytes_estimate",
                estimate_session_detail_content_patch_bytes(payload).to_string(),
            ),
            ("measurement_mode", "estimated".to_string()),
            (
                "include_raw_request",
                input.include_raw_request.unwrap_or(false).to_string(),
            ),
            (
                "include_raw_response",
                input.include_raw_response.unwrap_or(false).to_string(),
            ),
            (
                "include_request_body_text",
                input.include_request_body_text.unwrap_or(false).to_string(),
            ),
            (
                "include_response_body_text",
                input
                    .include_response_body_text
                    .unwrap_or(false)
                    .to_string(),
            ),
            (
                "include_request_body_base64",
                input
                    .include_request_body_base64
                    .unwrap_or(false)
                    .to_string(),
            ),
            (
                "include_response_body_base64",
                input
                    .include_response_body_base64
                    .unwrap_or(false)
                    .to_string(),
            ),
        ],
    );
}

fn build_session_detail_payload(detail: &ProxySessionDetail) -> SessionDetailPayload {
    let include_raw_request = should_inline_raw_by_default(detail.request_body.as_ref());
    let include_raw_response = should_inline_raw_by_default(detail.response_body.as_ref());

    SessionDetailPayload {
        client_address: detail.client_address.clone(),
        cookies: detail.cookies.clone(),
        id: detail.id.clone(),
        query_params: detail.query_params.clone(),
        raw_request_head: detail.raw_request_head.clone(),
        raw_request: include_raw_request
            .then(|| detail.raw_request_text())
            .flatten(),
        raw_request_deferred: (!include_raw_request && detail.raw_request_head.is_some())
            .then_some(true),
        raw_response_head: detail.raw_response_head.clone(),
        raw_response: include_raw_response
            .then(|| detail.raw_response_text())
            .flatten(),
        raw_response_deferred: (!include_raw_response && detail.raw_response_head.is_some())
            .then_some(true),
        request_body: captured_body_payload(
            detail.request_body.as_ref(),
            detail.request_body_state,
        ),
        request_headers: detail.request_headers.clone(),
        response_body: captured_body_payload(
            detail.response_body.as_ref(),
            detail.response_body_state,
        ),
        response_headers: detail.response_headers.clone(),
        map_traces: detail.map_traces.clone(),
        rewrite_traces: detail.rewrite_traces.clone(),
        script_traces: detail.script_traces.clone(),
        throttle_traces: detail.throttle_traces.clone(),
        server_ip: detail.server_ip.clone(),
        tls_cipher_suite: detail.tls_cipher_suite.clone(),
        tls_protocol: detail.tls_protocol.clone(),
        summary: detail.summary.clone(),
        timing: detail.timing.clone(),
        timing_source: detail.timing_source.clone(),
        trailers: detail.trailers.clone(),
        h2_stream_id: detail.h2_stream_id,
        via_upstream_proxy: detail.via_upstream_proxy,
        failure: detail.failure.clone(),
    }
}

fn captured_body_payload(
    body: Option<&aiproxy_proxy_core::ProxyBodyReference>,
    state: Option<aiproxy_proxy_core::BodyCaptureState>,
) -> Option<SessionBodyPayload> {
    use aiproxy_proxy_core::BodyCaptureState;
    if let Some(body) = body {
        return Some(build_lightweight_body_payload(body));
    }
    // A capture budget drop can remove every byte. Preserve the incomplete
    // marker through IPC and HAR without requesting nonexistent deferred data.
    matches!(
        state,
        Some(BodyCaptureState::Dropped | BodyCaptureState::Present)
    )
    .then(|| SessionBodyPayload {
        base64_deferred: None,
        base64_text: None,
        body_layer_source: None,
        encoding: None,
        inline_text: Some(String::new()),
        mime_type: None,
        size_bytes: 0,
        text_deferred: None,
        truncated: Some(true),
    })
}

fn build_lightweight_body_payload(
    body: &aiproxy_proxy_core::ProxyBodyReference,
) -> SessionBodyPayload {
    let include_inline_text = should_inline_body_text_by_default(body);

    SessionBodyPayload {
        base64_deferred: Some(true),
        base64_text: None,
        body_layer_source: body.body_layer_source,
        encoding: body.encoding.clone(),
        inline_text: include_inline_text.then(|| body.inline_text()).flatten(),
        mime_type: body.mime_type.clone(),
        size_bytes: body.size_bytes,
        text_deferred: (!include_inline_text && body.can_render_as_text()).then_some(true),
        truncated: body.truncated.then_some(true),
    }
}

fn build_session_detail_content_patch(
    detail: &ProxySessionDetail,
    input: &GetSessionDetailContentInput,
) -> Result<SessionDetailContentPatchPayload, String> {
    let include_raw_request = input.include_raw_request.unwrap_or(false);
    let include_raw_response = input.include_raw_response.unwrap_or(false);
    let request_body = build_body_content_patch(
        detail.request_body.as_ref(),
        input.include_request_body_text.unwrap_or(false),
        input.include_request_body_base64.unwrap_or(false),
    )?;
    let response_body = build_body_content_patch(
        detail.response_body.as_ref(),
        input.include_response_body_text.unwrap_or(false),
        input.include_response_body_base64.unwrap_or(false),
    )?;

    Ok(SessionDetailContentPatchPayload {
        session_id: detail.id.clone(),
        raw_request: include_raw_request
            .then(|| {
                raw_http_message_text(
                    detail.raw_request_head.as_deref(),
                    detail.request_body.as_ref(),
                    "read request body fragment",
                )
            })
            .transpose()?
            .flatten(),
        raw_request_deferred: include_raw_request.then_some(false),
        raw_response: include_raw_response
            .then(|| {
                raw_http_message_text(
                    detail.raw_response_head.as_deref(),
                    detail.response_body.as_ref(),
                    "read response body fragment",
                )
            })
            .transpose()?
            .flatten(),
        raw_response_deferred: include_raw_response.then_some(false),
        request_body,
        response_body,
    })
}

fn build_body_content_patch(
    body: Option<&aiproxy_proxy_core::ProxyBodyReference>,
    include_text: bool,
    include_base64: bool,
) -> Result<Option<SessionBodyContentPatchPayload>, String> {
    let Some(body) = body else {
        return Ok(None);
    };

    if !include_text && !include_base64 {
        return Ok(None);
    }

    let needs_bytes = include_base64 || (include_text && body.can_render_as_text());
    let bytes = if needs_bytes {
        Some(read_body_bytes(body, "read session body fragment")?)
    } else {
        None
    };

    Ok(Some(SessionBodyContentPatchPayload {
        base64_deferred: include_base64.then_some(false),
        base64_text: if include_base64 {
            bytes.as_ref().map(|bytes| STANDARD.encode(bytes))
        } else {
            None
        },
        inline_text: if include_text && body.can_render_as_text() {
            bytes
                .as_ref()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        } else {
            None
        },
        text_deferred: include_text.then_some(false),
    }))
}

fn raw_http_message_text(
    head: Option<&str>,
    body: Option<&aiproxy_proxy_core::ProxyBodyReference>,
    context: &str,
) -> Result<Option<String>, String> {
    let Some(head) = head else {
        return Ok(None);
    };
    let mut message = head.to_string();
    if let Some(body) = body {
        let bytes = read_body_bytes(body, context)?;
        message.push_str(&String::from_utf8_lossy(&bytes));
    }
    Ok(Some(message))
}

fn read_body_bytes(
    body: &aiproxy_proxy_core::ProxyBodyReference,
    context: &str,
) -> Result<Vec<u8>, String> {
    match body.file_path() {
        Some(path) => std::fs::read(path)
            .map_err(|error| session_detail_errors::body_io_error(context, &error)),
        None => body
            .in_memory_bytes()
            .map(ToOwned::to_owned)
            .ok_or_else(|| {
                session_detail_errors::structured_error(
                    session_detail_errors::INTERNAL_ERROR,
                    "session body reference has no readable storage",
                )
            }),
    }
}

fn should_inline_raw_by_default(body: Option<&aiproxy_proxy_core::ProxyBodyReference>) -> bool {
    match body {
        Some(body) => should_inline_body_text_by_default(body),
        None => true,
    }
}

fn should_inline_body_text_by_default(body: &aiproxy_proxy_core::ProxyBodyReference) -> bool {
    body.can_render_as_text()
        && body.storage_kind() == "memory"
        && body.size_bytes <= EAGER_SESSION_DETAIL_BODY_LIMIT_BYTES
}

fn estimate_session_detail_content_patch_bytes(
    payload: &SessionDetailContentPatchPayload,
) -> usize {
    payload.session_id.len()
        + payload.raw_request.as_ref().map_or(0, String::len)
        + payload.raw_response.as_ref().map_or(0, String::len)
        + estimate_session_body_content_patch_bytes(payload.request_body.as_ref())
        + estimate_session_body_content_patch_bytes(payload.response_body.as_ref())
}

fn estimate_session_body_content_patch_bytes(
    payload: Option<&SessionBodyContentPatchPayload>,
) -> usize {
    payload.map_or(0, |payload| {
        payload.inline_text.as_ref().map_or(0, String::len)
            + payload.base64_text.as_ref().map_or(0, String::len)
    })
}

#[tauri::command]
pub async fn clear_sessions(
    state: State<'_, Arc<AppState>>,
    import_cutoff: Option<u64>,
) -> Result<(), String> {
    let state = Arc::clone(state.inner());
    state
        .clear_sessions_with_import_cutoff(import_cutoff)
        .await?;
    Ok(())
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetInsightsInput {
    pub excluded_hosts: Option<Vec<String>>,
    pub host_exact: Option<String>,
    pub session_ids: Vec<String>,
    pub host_keyword: Option<String>,
}

#[tauri::command]
pub async fn get_insights(
    state: State<'_, Arc<AppState>>,
    input: GetInsightsInput,
) -> Result<aiproxy_db::insights::InsightsResult, String> {
    let state = Arc::clone(state.inner());
    let filter = aiproxy_db::insights::InsightsFilter {
        excluded_hosts: input.excluded_hosts.unwrap_or_default(),
        host_exact: input.host_exact,
        session_ids: input.session_ids,
        host_keyword: input.host_keyword,
        ..aiproxy_db::insights::InsightsFilter::default()
    };
    run_blocking_command("get_insights", move || {
        let conn_guard = state.lock_db_for_ipc()?;
        aiproxy_db::insights::compute_insights(&conn_guard, &filter)
            .map_err(|e| app_error(ERR_INTERNAL, format!("compute insights: {e}")))
    })
    .await
}
