use std::collections::{HashSet, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use aiproxy_agent_control::{ControlError, SendRequestParams};
use aiproxy_proxy_core::{
    ProxyHeaderEntry, ProxySessionDetail, SessionFailure, AGENT_REQUEST_MARKER_HEADER,
};
use aiproxy_tls_manager::CertStorage;
use serde::Serialize;
use serde_json::json;
use url::Url;

use crate::bootstrap::AppState;

const SEND_WINDOW: Duration = Duration::from_secs(60);
const MAX_SENDS_PER_WINDOW: usize = 20;
const PROXY_SESSION_WAIT: Duration = Duration::from_secs(5);
const FAILURE_SESSION_WAIT: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_URL_BYTES: usize = 8192;
const MAX_METHOD_BYTES: usize = 32;
const MAX_HEADER_ENTRIES: usize = 100;
const MAX_HEADER_VALUE_BYTES: usize = 8192;
const MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequestResult {
    pub request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_session_id: Option<String>,
    pub captured: bool,
    pub status_code: u16,
    pub duration_ms: u64,
    pub final_url: String,
    pub proxy_port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<SessionFailure>,
    pub limitations: Vec<String>,
}

#[derive(Default)]
struct SendGate {
    in_flight: bool,
    attempts: VecDeque<Instant>,
}

static SEND_GATE: OnceLock<Mutex<SendGate>> = OnceLock::new();

struct SendPermit;

impl SendGate {
    fn begin(&mut self, now: Instant) -> Result<(), ControlError> {
        while self
            .attempts
            .front()
            .is_some_and(|attempt| now.duration_since(*attempt) >= SEND_WINDOW)
        {
            self.attempts.pop_front();
        }
        if self.in_flight {
            return Err(ControlError::new(
                "RATE_LIMITED",
                "Another Agent send_request call is still running. Wait for it to finish.",
            )
            .retryable(true));
        }
        if self.attempts.len() >= MAX_SENDS_PER_WINDOW {
            return Err(ControlError::new(
                "RATE_LIMITED",
                format!(
                    "send_request is limited to {MAX_SENDS_PER_WINDOW} requests per 60 seconds. Wait before retrying."
                ),
            )
            .retryable(true));
        }
        self.in_flight = true;
        self.attempts.push_back(now);
        Ok(())
    }

    fn finish(&mut self) {
        self.in_flight = false;
    }
}

impl Drop for SendPermit {
    fn drop(&mut self) {
        let mut gate = send_gate()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        gate.finish();
    }
}

fn send_gate() -> &'static Mutex<SendGate> {
    SEND_GATE.get_or_init(|| Mutex::new(SendGate::default()))
}

fn acquire_send_permit() -> Result<SendPermit, ControlError> {
    let mut gate = send_gate()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    gate.begin(Instant::now())?;
    Ok(SendPermit)
}

#[derive(Debug)]
struct PreparedSendRequest {
    method: reqwest::Method,
    url: Url,
    headers: Vec<(String, String)>,
    body: Option<String>,
}

/// Validate an Agent-composed request before it is approved or executed.
/// Rejects transport-owned headers so the proxy/HTTP client keeps control of
/// framing and the internal AIProxy marker namespace cannot be spoofed.
fn validate_send_request(params: &SendRequestParams) -> Result<PreparedSendRequest, ControlError> {
    let method_text = params.method.trim();
    if method_text.is_empty() || method_text.len() > MAX_METHOD_BYTES {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            format!("method must be 1-{MAX_METHOD_BYTES} bytes."),
        ));
    }
    let method = reqwest::Method::from_bytes(method_text.as_bytes()).map_err(|error| {
        ControlError::new("INVALID_ARGUMENT", format!("invalid HTTP method: {error}"))
    })?;
    if method == reqwest::Method::CONNECT {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "CONNECT is a tunnel method and cannot be sent with send_request.",
        ));
    }

    if params.url.len() > MAX_URL_BYTES {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            format!("url must be at most {MAX_URL_BYTES} bytes."),
        ));
    }
    let url = Url::parse(params.url.trim())
        .map_err(|error| ControlError::new("INVALID_ARGUMENT", format!("invalid url: {error}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "url must use the http or https scheme.",
        ));
    }
    if url.host_str().is_none() {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "url must contain a host.",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "url must not contain embedded credentials. Send them in headers instead.",
        ));
    }
    if url.fragment().is_some() {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "url must not contain a fragment.",
        ));
    }
    if url
        .host_str()
        .is_some_and(|host| parse_ip_literal(host).is_some_and(is_link_local_ip))
    {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "link-local and cloud metadata addresses cannot be targeted by send_request.",
        ));
    }

    if params.headers.len() > MAX_HEADER_ENTRIES {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            format!("headers accepts at most {MAX_HEADER_ENTRIES} entries."),
        ));
    }
    let mut headers = Vec::with_capacity(params.headers.len());
    for header in &params.headers {
        let name = header.name.trim();
        validate_header_name(name)?;
        let header_name =
            reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
                ControlError::new(
                    "INVALID_ARGUMENT",
                    format!("invalid header name '{name}': {error}"),
                )
            })?;
        if header.value.len() > MAX_HEADER_VALUE_BYTES {
            return Err(ControlError::new(
                "INVALID_ARGUMENT",
                format!("header '{name}' value exceeds {MAX_HEADER_VALUE_BYTES} bytes."),
            ));
        }
        reqwest::header::HeaderValue::from_str(&header.value).map_err(|error| {
            ControlError::new(
                "INVALID_ARGUMENT",
                format!("invalid header value for '{name}': {error}"),
            )
        })?;
        headers.push((header_name.as_str().to_string(), header.value.clone()));
    }

    if params
        .body
        .as_ref()
        .is_some_and(|body| body.len() > MAX_BODY_BYTES)
    {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            format!("body must be at most {MAX_BODY_BYTES} bytes."),
        ));
    }

    Ok(PreparedSendRequest {
        method,
        url,
        headers,
        body: params.body.clone(),
    })
}

fn validate_header_name(name: &str) -> Result<(), ControlError> {
    if name.is_empty() {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "header name must not be empty.",
        ));
    }
    if name.starts_with(':') {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            "HTTP/2 pseudo-headers cannot be set by send_request.",
        ));
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "host"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "proxy-connection"
            | "proxy-authorization"
            | "proxy-authenticate"
            | "keep-alive"
            | "te"
            | "trailer"
            | "upgrade"
    ) || lower.starts_with("x-aiproxy-")
    {
        return Err(ControlError::new(
            "INVALID_ARGUMENT",
            format!("header '{name}' is managed by the proxy and cannot be set."),
        ));
    }
    Ok(())
}

pub async fn send_request(
    state: Arc<AppState>,
    params: SendRequestParams,
) -> Result<SendRequestResult, ControlError> {
    let prepared = validate_send_request(&params)?;
    let status = state.read_status();
    if !status.running {
        return Err(ControlError::new(
            "PROXY_NOT_RUNNING",
            "Start AIProxy capture before sending a request through the proxy.",
        )
        .with_details(json!({ "nextAction": "start_capture" })));
    }

    let is_https = prepared.url.scheme() == "https";
    let root_cert_pem = if is_https {
        if !status.ssl_enabled {
            return Err(ControlError::new(
                "SSL_INTERCEPTION_DISABLED",
                "Enable SSL interception before sending an HTTPS request through AIProxy.",
            )
            .with_details(json!({ "nextAction": "configure_workspace" })));
        }
        let storage = CertStorage::resolve().map_err(|error| {
            ControlError::new(
                "CERTIFICATE_UNAVAILABLE",
                format!("Resolve the AIProxy root certificate: {error}"),
            )
        })?;
        if !storage.root_cert_exists() {
            return Err(ControlError::new(
                "CERTIFICATE_UNAVAILABLE",
                "Generate the AIProxy root certificate before sending an HTTPS request through the proxy.",
            )
            .with_details(json!({ "nextAction": "generate_certificate" })));
        }
        Some(storage.load_root_cert_pem().map_err(|error| {
            ControlError::new(
                "CERTIFICATE_UNAVAILABLE",
                format!("Read the AIProxy root certificate: {error}"),
            )
        })?)
    } else {
        None
    };

    ensure_safe_target(&prepared.url, status.port).await?;

    let _permit = acquire_send_permit()?;
    let request_id = uuid::Uuid::new_v4().to_string();
    let before = state
        .read_sessions()
        .into_iter()
        .map(|summary| summary.id)
        .collect::<HashSet<_>>();
    let client = build_proxied_client(status.port, root_cert_pem.as_deref())?;

    let mut builder = client.request(prepared.method.clone(), prepared.url.clone());
    for (name, value) in &prepared.headers {
        builder = builder.header(name, value);
    }
    builder = builder.header(AGENT_REQUEST_MARKER_HEADER, &request_id);
    if let Some(body) = prepared.body.clone() {
        builder = builder.body(body);
    }

    let started = Instant::now();
    let response = match builder.send().await {
        Ok(response) => response,
        Err(error) => {
            let detail = wait_for_capture(&state, &before, &request_id, FAILURE_SESSION_WAIT).await;
            if let Some(detail) = detail {
                return Ok(build_result(
                    &request_id,
                    status.port,
                    started.elapsed().as_millis() as u64,
                    Some(&detail),
                    vec![format!(
                        "The HTTP client reported an error after the proxy captured the attempt: {error}"
                    )],
                ));
            }
            if error.is_timeout() {
                return Err(ControlError::new(
                    "SEND_REQUEST_OUTCOME_UNKNOWN",
                    format!(
                        "The HTTP client stopped waiting after {} seconds. AIProxy may still complete the request. Do not retry a non-idempotent request; inspect the latest sessions instead.",
                        REQUEST_TIMEOUT.as_secs()
                    ),
                )
                .with_details(json!({
                    "requestId": request_id,
                    "url": prepared.url.as_str(),
                    "proxyPort": status.port,
                    "nextAction": "inspect_recent_sessions",
                })));
            }
            return Err(ControlError::new(
                "SEND_REQUEST_FAILED",
                format!("send_request failed before the proxy captured a session: {error}"),
            )
            .with_details(json!({
                "requestId": request_id,
                "url": prepared.url.as_str(),
                "proxyPort": status.port,
            })));
        }
    };

    let status_code = response.status().as_u16();
    let final_url = response.url().to_string();
    let drained = drain_response(response).await;
    let duration_ms = started.elapsed().as_millis() as u64;
    let detail = wait_for_capture(&state, &before, &request_id, PROXY_SESSION_WAIT).await;

    let mut limitations = vec![
        "The request was sent through the live AIProxy listener, so user and Agent rules, DNS, throttling, and breakpoints could change it or the response.".to_string(),
        "The loopback/link-local target check runs before rules; a DNS override or Map Remote rule can still change the effective destination.".to_string(),
        "Use get_session with newSessionId to read the captured headers, body, timing, and rule traces.".to_string(),
    ];
    if !drained {
        limitations.push(
            "The response body could not be fully drained within the timeout; the captured session may be truncated."
                .to_string(),
        );
    }
    if detail.is_none() {
        limitations.push(
            "No captured session was correlated with this request. It may have been excluded from SSL interception, captured after the wait window, or still in flight."
                .to_string(),
        );
    }

    Ok(build_result(
        &request_id,
        status.port,
        duration_ms,
        detail.as_ref(),
        limitations,
    )
    .with_fallback_status(status_code, duration_ms, final_url))
}

fn build_result(
    request_id: &str,
    proxy_port: u16,
    duration_ms: u64,
    detail: Option<&ProxySessionDetail>,
    limitations: Vec<String>,
) -> SendRequestResult {
    SendRequestResult {
        request_id: request_id.to_string(),
        new_session_id: detail.map(|detail| detail.summary.id.clone()),
        captured: detail.is_some(),
        status_code: detail
            .map(|detail| detail.summary.status_code)
            .unwrap_or_default(),
        duration_ms: detail
            .map(|detail| detail.summary.duration_ms as u64)
            .unwrap_or(duration_ms),
        final_url: detail
            .map(|detail| detail.summary.url.clone())
            .unwrap_or_default(),
        proxy_port,
        failure: detail.and_then(|detail| detail.failure.clone()),
        limitations,
    }
}

impl SendRequestResult {
    /// A captured detail is authoritative. Before capture (or when the proxy
    /// produced no session) the HTTP client still knows the response status and
    /// final URL, so prefer those over empty defaults.
    fn with_fallback_status(
        mut self,
        status_code: u16,
        duration_ms: u64,
        final_url: String,
    ) -> Self {
        if self.new_session_id.is_none() || (self.status_code == 0 && self.failure.is_none()) {
            self.status_code = status_code;
            self.final_url = final_url;
            if self.duration_ms == 0 {
                self.duration_ms = duration_ms;
            }
        }
        self
    }
}

fn build_proxied_client(
    port: u16,
    root_cert_pem: Option<&str>,
) -> Result<reqwest::Client, ControlError> {
    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).map_err(|error| {
        ControlError::new(
            "PROXY_CLIENT_INVALID",
            format!("Configure the local AIProxy proxy: {error}"),
        )
    })?;
    // `no_proxy()` disables environment/system proxy detection; the explicit
    // local proxy below is the only route. This avoids a double hop or a loop
    // when AIProxy itself is the system proxy.
    aiproxy_tls_manager::client::ensure_ring_crypto_provider_installed();
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT);
    if let Some(pem) = root_cert_pem {
        let certificate = reqwest::Certificate::from_pem(pem.as_bytes()).map_err(|error| {
            ControlError::new(
                "CERTIFICATE_INVALID",
                format!("Parse the AIProxy root certificate: {error}"),
            )
        })?;
        builder = builder.add_root_certificate(certificate);
    }
    builder.build().map_err(|error| {
        ControlError::new(
            "PROXY_CLIENT_INVALID",
            format!("Build the proxied HTTP client: {error}"),
        )
    })
}

/// Read and discard the response body so the proxy can finish writing the
/// captured session. The bytes are never returned; callers use get_session for
/// the redacted, budgeted view.
async fn drain_response(response: reqwest::Response) -> bool {
    let completed = tokio::time::timeout(REQUEST_TIMEOUT, async move {
        let mut response = response;
        while let Some(chunk) = response.chunk().await.transpose() {
            if chunk.is_err() {
                return false;
            }
        }
        true
    })
    .await;
    matches!(completed, Ok(true))
}

fn has_request_marker(headers: &[ProxyHeaderEntry], request_id: &str) -> bool {
    headers.iter().any(|header| {
        header
            .name
            .eq_ignore_ascii_case(AGENT_REQUEST_MARKER_HEADER)
            && header.value == request_id
    })
}

/// Only finalized sessions are valid correlation evidence. The proxy can emit
/// a pending detail with `statusCode=0` before upstream completes; returning it
/// would report a completed request as status 0.
fn is_final_capture(detail: &ProxySessionDetail) -> bool {
    detail.summary.status_code > 0 || detail.failure.is_some()
}

async fn wait_for_capture(
    state: &Arc<AppState>,
    before: &HashSet<String>,
    request_id: &str,
    wait: Duration,
) -> Option<ProxySessionDetail> {
    let started = Instant::now();
    loop {
        for summary in state.read_sessions() {
            if before.contains(&summary.id) {
                continue;
            }
            let state_for_read = Arc::clone(state);
            let session_id = summary.id.clone();
            let session_id_for_read = session_id.clone();
            let detail = tauri::async_runtime::spawn_blocking(move || {
                state_for_read.read_session_detail(&session_id_for_read)
            })
            .await;
            let detail = match detail {
                Ok(Ok(Some(detail))) => detail,
                Ok(Ok(None)) => continue,
                Ok(Err(error)) => {
                    tracing::warn!(
                        component = "desktop.agent_send",
                        event = "send_request_capture_read_failed",
                        session_id = %session_id,
                        error = %error,
                        "send_request_capture_read_failed"
                    );
                    continue;
                }
                Err(error) => {
                    tracing::warn!(
                        component = "desktop.agent_send",
                        event = "send_request_capture_task_failed",
                        session_id = %session_id,
                        error = %error,
                        "send_request_capture_task_failed"
                    );
                    continue;
                }
            };
            if is_final_capture(&detail) && has_request_marker(&detail.request_headers, request_id)
            {
                return Some(detail);
            }
        }
        if started.elapsed() >= wait {
            tracing::warn!(
                component = "desktop.agent_send",
                event = "send_request_capture_not_found",
                request_id = %request_id,
                wait_ms = wait.as_millis() as u64,
                "send_request_capture_not_found"
            );
            return None;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn parse_ip_literal(host: &str) -> Option<IpAddr> {
    host.trim_matches(['[', ']']).parse::<IpAddr>().ok()
}

fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(ipv6) => ipv6
            .to_ipv4_mapped()
            .map(IpAddr::V4)
            .unwrap_or(IpAddr::V6(ipv6)),
        ip => ip,
    }
}

fn is_link_local_ip(ip: IpAddr) -> bool {
    match canonical_ip(ip) {
        IpAddr::V4(ip) => ip.octets()[0] == 169 && ip.octets()[1] == 254,
        IpAddr::V6(ip) => (ip.segments()[0] & 0xffc0) == 0xfe80,
    }
}

fn is_local_host_name(host: &str) -> bool {
    let normalized = host.trim_end_matches('.').to_ascii_lowercase();
    normalized == "localhost"
}

/// Guard against AIProxy dialing its own listener. The proxy binds `0.0.0.0`,
/// so loopback aliases, the unspecified address, and every local interface IP
/// are all reachable spellings of the same listener when the port matches.
fn is_local_proxy_target(url: &Url, proxy_port: u16) -> bool {
    if url.port_or_known_default() != Some(proxy_port) {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if is_local_host_name(host) {
        return true;
    }
    let Some(ip) = parse_ip_literal(host).map(canonical_ip) else {
        return false;
    };
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    aiproxy_proxy_core::get_local_ip_addresses()
        .iter()
        .any(|local| local == &ip.to_string())
}

/// Reject link-local metadata targets and, before sending, resolve hostnames
/// so an alias of the local proxy listener cannot recurse. Resolution failure
/// is fatal only when the target port is the proxy's own port, where the
/// listener identity must be known.
async fn ensure_safe_target(url: &Url, proxy_port: u16) -> Result<(), ControlError> {
    let Some(host) = url.host_str() else {
        return Ok(());
    };
    let port = url
        .port_or_known_default()
        .ok_or_else(|| ControlError::new("INVALID_ARGUMENT", "url does not have a port."))?;

    if is_local_proxy_target(url, proxy_port) {
        return Err(recursive_target_error());
    }
    if let Some(ip) = parse_ip_literal(host) {
        if is_link_local_ip(ip) {
            return Err(link_local_error());
        }
        return Ok(());
    }
    if is_local_host_name(host) && port == proxy_port {
        return Err(recursive_target_error());
    }

    let lookup = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host((host, port)),
    )
    .await;
    let addresses = match lookup {
        Ok(Ok(addresses)) => addresses.collect::<Vec<_>>(),
        Ok(Err(error)) => {
            if port == proxy_port {
                return Err(ControlError::new(
                    "INVALID_ARGUMENT",
                    format!("Could not resolve the proxy-port target '{host}': {error}"),
                ));
            }
            return Ok(());
        }
        Err(_) => {
            if port == proxy_port {
                return Err(ControlError::new(
                    "INVALID_ARGUMENT",
                    format!("Resolving the proxy-port target '{host}' timed out."),
                ));
            }
            return Ok(());
        }
    };
    // Only needed to recognize other local-interface aliases of the listener.
    let local_ips = if port == proxy_port {
        aiproxy_proxy_core::get_local_ip_addresses()
    } else {
        Vec::new()
    };
    for address in addresses {
        let ip = canonical_ip(address.ip());
        if is_link_local_ip(ip) {
            return Err(link_local_error());
        }
        if port == proxy_port
            && (ip.is_loopback()
                || ip.is_unspecified()
                || local_ips.iter().any(|local| local == &ip.to_string()))
        {
            return Err(recursive_target_error());
        }
    }
    Ok(())
}

fn recursive_target_error() -> ControlError {
    ControlError::new(
        "INVALID_ARGUMENT",
        "The request targets AIProxy's own proxy listener and would recurse.",
    )
}

fn link_local_error() -> ControlError {
    ControlError::new(
        "INVALID_ARGUMENT",
        "link-local and cloud metadata addresses cannot be targeted by send_request.",
    )
}

/// Used by the control-channel validation step so an invalid request is
/// rejected before the user is asked to approve it.
pub(crate) fn validate_params(params: &SendRequestParams) -> Result<(), ControlError> {
    validate_send_request(params).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aiproxy_agent_control::HeaderOverride;

    fn params(method: &str, url: &str) -> SendRequestParams {
        SendRequestParams {
            method: method.to_string(),
            url: url.to_string(),
            headers: Vec::new(),
            body: None,
        }
    }

    #[test]
    fn accepts_http_and_https_targets() {
        for url in ["http://example.com/a?b=1", "https://example.com:8443/a"] {
            validate_send_request(&params("GET", url)).expect("valid target");
        }
    }

    #[test]
    fn rejects_non_http_schemes_and_credentials() {
        for url in [
            "ftp://example.com/file",
            "https://user:pass@example.com/",
            "https://example.com/path#fragment",
        ] {
            let error = validate_send_request(&params("GET", url)).unwrap_err();
            assert_eq!(error.code.as_str(), "INVALID_ARGUMENT", "{url}");
        }
    }

    #[test]
    fn rejects_transport_owned_and_internal_headers() {
        for name in [
            "Host",
            "Content-Length",
            "Transfer-Encoding",
            "Connection",
            "Proxy-Authorization",
            "x-aiproxy-agent-request",
            ":authority",
        ] {
            let mut request = params("GET", "https://example.com/");
            request.headers.push(HeaderOverride {
                name: name.to_string(),
                value: "1".to_string(),
            });
            let error = validate_send_request(&request).unwrap_err();
            assert_eq!(error.code.as_str(), "INVALID_ARGUMENT", "{name}");
        }
    }

    #[test]
    fn rejects_connect_and_oversized_bodies() {
        let error = validate_send_request(&params("CONNECT", "https://example.com/")).unwrap_err();
        assert_eq!(error.code.as_str(), "INVALID_ARGUMENT");

        let mut request = params("POST", "https://example.com/");
        request.body = Some("x".repeat(MAX_BODY_BYTES + 1));
        let error = validate_send_request(&request).unwrap_err();
        assert_eq!(error.code.as_str(), "INVALID_ARGUMENT");
    }

    #[test]
    fn correlates_only_the_exact_request_marker() {
        let headers = vec![ProxyHeaderEntry {
            name: AGENT_REQUEST_MARKER_HEADER.to_ascii_uppercase(),
            value: "request-1".to_string(),
            is_pseudo: None,
        }];
        assert!(has_request_marker(&headers, "request-1"));
        assert!(!has_request_marker(&headers, "request-2"));
        assert!(!has_request_marker(&[], "request-1"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sends_through_the_proxy_and_keeps_the_correlation_marker() {
        use aiproxy_proxy_core::{
            start_proxy_server, ProxyConfig, ProxyManagers, ProxyRuntimeConfig,
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let upstream = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_port = upstream.local_addr().unwrap().port();
        let upstream_task = tokio::spawn(async move {
            let (mut stream, _) = upstream.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(stream.read_u8().await.unwrap());
            }
            let head_text = String::from_utf8_lossy(&head).to_string();
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                )
                .await
                .unwrap();
            head_text
        });

        let probe = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let proxy_port = probe.local_addr().unwrap().port();
        drop(probe);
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
                workspace_id: Some("agent-send-test".to_string()),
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

        let client = build_proxied_client(proxy_port, None).unwrap();
        let response = client
            .get(format!("http://127.0.0.1:{upstream_port}/probe?x=1"))
            .header(AGENT_REQUEST_MARKER_HEADER, "request-1")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let _ = response.bytes().await.unwrap();

        let session = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let session = proxy.session_receiver.recv().await.unwrap();
                if session.summary.status_code > 0 {
                    return session;
                }
            }
        })
        .await
        .unwrap();
        assert!(
            has_request_marker(&session.request_headers, "request-1"),
            "the proxy must persist the marker for correlation"
        );
        let upstream_head = upstream_task.await.unwrap();
        assert!(
            !upstream_head
                .to_ascii_lowercase()
                .contains(AGENT_REQUEST_MARKER_HEADER),
            "the internal marker must be stripped before the request reaches upstream"
        );
    }

    #[test]
    fn detects_requests_to_the_local_proxy_listener() {
        for target in [
            "http://127.0.0.1:8888/",
            "http://127.0.0.2:8888/",
            "http://0.0.0.0:8888/",
            "http://localhost:8888/",
            "http://localhost.:8888/",
            "http://[::1]:8888/",
            "http://[::ffff:127.0.0.1]:8888/",
        ] {
            assert!(
                is_local_proxy_target(&Url::parse(target).unwrap(), 8888),
                "{target}"
            );
        }
        assert!(!is_local_proxy_target(
            &Url::parse("http://127.0.0.1:8889/").unwrap(),
            8888
        ));
        assert!(!is_local_proxy_target(
            &Url::parse("http://example.com:8888/").unwrap(),
            8888
        ));
    }

    #[test]
    fn rejects_link_local_and_metadata_literals() {
        for target in [
            "http://169.254.169.254/latest/meta-data/",
            "http://[::ffff:169.254.169.254]/",
            "http://[fe80::1]/",
        ] {
            let error = validate_send_request(&params("GET", target)).unwrap_err();
            assert_eq!(error.code.as_str(), "INVALID_ARGUMENT", "{target}");
        }
    }

    #[tokio::test]
    async fn safe_target_check_rejects_proxy_aliases_and_metadata() {
        for target in [
            "http://127.0.0.2:8888/",
            "http://0.0.0.0:8888/",
            "http://localhost.:8888/",
        ] {
            let url = Url::parse(target).unwrap();
            assert!(ensure_safe_target(&url, 8888).await.is_err(), "{target}");
        }
        let metadata = Url::parse("http://169.254.169.254/latest/meta-data/").unwrap();
        assert!(ensure_safe_target(&metadata, 8888).await.is_err());
        let local_service = Url::parse("http://127.0.0.1:3000/").unwrap();
        assert!(ensure_safe_target(&local_service, 8888).await.is_ok());
    }
}
