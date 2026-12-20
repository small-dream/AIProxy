use super::*;
use crate::{MapTrace, RewriteTrace, ThrottleTrace};
use aiproxy_rule_engine::ScriptTrace;
use serde::ser::SerializeStruct;
use std::mem::size_of;

#[derive(Clone)]
pub struct ProxyRuntimeConfig {
    pub port: u16,
    pub ssl_enabled: bool,
    pub http2_enabled: Option<bool>,
    /// H3: when true the proxy verifies upstream TLS certificates against the
    /// OS root store on new upstream connections. Defaults to false (NoOp
    /// verifier) to preserve the historical debug-proxy behavior.
    pub verify_upstream_tls: bool,
    /// H3: hostnames that are always TLS-verified even when
    /// `verify_upstream_tls` is false (an allowlist of "verify these hosts
    /// regardless"). The effective verify decision per connection is
    /// `verify_upstream_tls || tls_verify_hosts.contains(host)`.
    pub tls_verify_hosts: std::sync::Arc<[String]>,
    /// Hostnames for which SSL interception (MITM) is disabled even while the
    /// workspace-level `ssl_enabled` switch is on. CONNECT tunnels to these
    /// hosts are relayed blindly (no TLS termination, no capture of the
    /// decrypted body) — a privacy control and an escape hatch for hosts whose
    /// clients pin their certificates. Hostnames are stored lowercase.
    pub ssl_blind_hosts: std::sync::Arc<[String]>,
    /// Upstream (chained) proxy. When set, outbound connections are tunneled
    /// through it instead of dialed directly — AIProxy keeps intercepting and
    /// the configured proxy performs the actual egress. `None` = direct.
    ///
    /// Shared behind an `Arc` because this config is cloned onto every
    /// connection and request path.
    pub upstream_proxy: Option<std::sync::Arc<crate::upstream_proxy::UpstreamProxyConfig>>,
    /// Which hosts get their TLS intercepted. `None` intercepts everything,
    /// preserving the behavior from before this setting existed; a host the
    /// policy rejects is relayed blind so a certificate-pinning client keeps
    /// working instead of having its connection torn down.
    ///
    /// Only consulted when `ssl_enabled` is true — with interception off there
    /// is nothing to scope.
    pub ssl_proxying: Option<std::sync::Arc<crate::ssl_proxying::SslProxyingConfig>>,
}

impl ProxyRuntimeConfig {
    pub fn validate(&self) -> Result<(), String> {
        self.validate_for_listener(false)
    }

    pub(crate) fn validate_for_listener(&self, allow_ephemeral_port: bool) -> Result<(), String> {
        if self.port == 0 && !allow_ephemeral_port {
            return Err("proxy port must be greater than zero".to_string());
        }

        // Fail at startup with a clear message rather than on every request.
        if let Some(upstream_proxy) = &self.upstream_proxy {
            upstream_proxy.validate()?;
        }

        Ok(())
    }
}

/// Returns the local network IP addresses of this machine.
/// Used to tell mobile devices what IP to configure as their proxy.
pub fn get_local_ip_addresses() -> Vec<String> {
    let mut ips = platform::ranked_interface_ipv4_addresses();

    // Use a UDP socket trick to find the preferred outbound local IP.
    if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
        // connect() doesn't actually send data, it just selects the route
        if socket.connect(UDP_ROUTE_PROBE_ADDRESS).is_ok()
            && let Ok(local_addr) = socket.local_addr()
        {
            let ip = local_addr.ip().to_string();
            if ip != "0.0.0.0" && !ips.iter().any(|candidate| candidate == &ip) {
                ips.push(ip);
            }
        }
    }

    ips
}

#[cfg(unix)]
#[path = "types_unix.rs"]
mod platform;

#[cfg(windows)]
#[path = "types_windows.rs"]
mod platform;

#[cfg(not(any(unix, windows)))]
mod platform {
    pub(super) fn ranked_interface_ipv4_addresses() -> Vec<String> {
        Vec::new()
    }
}

/// Parses JSON output from PowerShell `Get-NetIPAddress | ConvertTo-Json`.
/// Handles three shapes: array `[{...}]`, single object `{...}`, and `null`.
/// Returns (InterfaceAlias, Ipv4Addr) pairs for valid entries.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_interface_json(json: &str) -> Vec<(String, std::net::Ipv4Addr)> {
    use serde_json::Value;
    use std::net::Ipv4Addr;

    let value: Value = match serde_json::from_str(json.trim()) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };

    let objects = match value {
        Value::Array(arr) => arr,
        Value::Object(_) => vec![value],
        _ => return Vec::new(),
    };

    objects
        .into_iter()
        .filter_map(|obj| {
            let ip_str = obj.get("IPAddress")?.as_str()?;
            let ip: Ipv4Addr = ip_str.parse().ok()?;
            let alias = obj
                .get("InterfaceAlias")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some((alias, ip))
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProxyProtocolMetadata {
    pub scheme: String,
    pub http_version: String,
    pub transport_protocol: String,
    pub application_protocol: String,
}

pub fn infer_protocol_metadata(protocol: &str, url: &str) -> ProxyProtocolMetadata {
    let normalized_protocol = protocol.trim().to_ascii_lowercase();
    let url_scheme = Url::parse(url)
        .ok()
        .map(|parsed_url| parsed_url.scheme().to_ascii_lowercase());

    let scheme = match normalized_protocol.as_str() {
        "http" | "https" => normalized_protocol.clone(),
        "ws" => "http".to_string(),
        "wss" => "https".to_string(),
        _ => url_scheme
            .as_deref()
            .and_then(|scheme| match scheme {
                "http" | "https" => Some(scheme.to_string()),
                _ => None,
            })
            .unwrap_or_else(|| "http".to_string()),
    };

    let http_version = if let Some(version) = protocol.trim().strip_prefix("HTTP/") {
        version.to_string()
    } else {
        match normalized_protocol.as_str() {
            "2" | "h2" | "http2" => "2".to_string(),
            "3" | "h3" | "http3" => "3".to_string(),
            candidate
                if candidate.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
                    && !candidate.is_empty() =>
            {
                candidate.to_string()
            }
            _ => "1.1".to_string(),
        }
    };

    let transport_protocol =
        if http_version == "3" || matches!(normalized_protocol.as_str(), "h3" | "http3") {
            "quic".to_string()
        } else {
            "tcp".to_string()
        };

    let application_protocol = match normalized_protocol.as_str() {
        "ws" | "wss" => "websocket".to_string(),
        "grpc" => "grpc".to_string(),
        "grpc-web" => "grpc-web".to_string(),
        _ => "http".to_string(),
    };

    ProxyProtocolMetadata {
        scheme,
        http_version,
        transport_protocol,
        application_protocol,
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProxySessionSummary {
    pub id: String,
    pub method: String,
    pub host: String,
    pub path: String,
    pub protocol: String,
    pub scheme: String,
    pub http_version: String,
    pub transport_protocol: String,
    pub application_protocol: String,
    pub started_at: String,
    pub finished_at: String,
    pub duration_ms: u128,
    pub size_bytes: usize,
    pub status_code: u16,
    pub url: String,
    pub response_mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<SessionFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionFailure {
    pub origin: String,
    pub kind: String,
    pub message: String,
}

pub const FAILURE_ORIGIN_CLIENT: &str = "client";
pub const FAILURE_ORIGIN_PROXY: &str = "proxy";
pub const FAILURE_ORIGIN_UPSTREAM: &str = "upstream";

impl SessionFailure {
    pub fn new(
        origin: impl Into<String>,
        kind: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into();
        let mut end = message.len().min(512);
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        Self {
            origin: origin.into(),
            kind: kind.into(),
            message: message[..end].to_string(),
        }
    }

    pub fn client(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(FAILURE_ORIGIN_CLIENT, kind, message)
    }

    pub fn proxy(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(FAILURE_ORIGIN_PROXY, kind, message)
    }

    pub fn upstream(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(FAILURE_ORIGIN_UPSTREAM, kind, message)
    }

    pub fn from_proxy_error(error: &crate::ProxyError) -> Self {
        match error {
            crate::ProxyError::UpstreamError { kind, message } => {
                Self::upstream(kind.as_str(), message)
            }
            crate::ProxyError::UpstreamTimeout { timeout_secs } => Self::upstream(
                "upstream_timeout",
                format!("The upstream did not respond within {timeout_secs}s."),
            ),
            crate::ProxyError::RequestBodyTimeout { timeout_secs } => Self::client(
                "request_body_timeout",
                format!(
                    "The client did not finish sending the request body within {timeout_secs}s."
                ),
            ),
            crate::ProxyError::TlsError(message) => Self::upstream("upstream_tls", message),
            crate::ProxyError::RuleError(message) => Self::proxy("rewrite_failed", message),
            crate::ProxyError::BreakpointCancelled
            | crate::ProxyError::RequestDropped
            | crate::ProxyError::ScriptTimeout => Self::proxy("proxy_internal", error.to_string()),
            crate::ProxyError::IoError(error) => Self::upstream_from_io(error),
            crate::ProxyError::ResponseBuildError(_) | crate::ProxyError::Other(_) => {
                Self::proxy("proxy_internal", error.to_string())
            }
        }
    }

    fn upstream_from_io(error: &std::io::Error) -> Self {
        let (kind, message) = match error.kind() {
            std::io::ErrorKind::NotFound => ("dns", error.to_string()),
            std::io::ErrorKind::ConnectionRefused => ("connect_refused", error.to_string()),
            std::io::ErrorKind::TimedOut => ("connect_timeout", error.to_string()),
            std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::UnexpectedEof => ("upstream_reset", error.to_string()),
            std::io::ErrorKind::InvalidData => ("upstream_tls", error.to_string()),
            _ => ("other", error.to_string()),
        };
        Self::upstream(kind, message)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProxyHeaderEntry {
    pub name: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_pseudo: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProxyBodyStorage {
    InMemory(Arc<[u8]>),
    FilePath(String),
}

/// Capture-level availability of one request or response body direction.
///
/// This is independent of the outer HTTP `Content-Encoding` provenance carried
/// by [`ProxyBodyReference::body_layer_source`]: a body can be `present` while
/// its encoding layer is `unknown` or `undecoded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyCaptureState {
    /// The capture observed no body bytes for this direction.
    Empty,
    /// A body reference (inline, base64 or spilled file) is attached.
    Present,
    /// A body existed, but the captured terminal detail no longer carries its
    /// reference (for example capture-budget degradation cleared it, or a
    /// cancelled request's terminal skipped copying a known body).
    Dropped,
}

impl BodyCaptureState {
    /// Stable lowercase string used by the database state columns and JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Present => "present",
            Self::Dropped => "dropped",
        }
    }

    /// Parse the lowercase database/JSON representation. Unknown or empty
    /// values return `None` so legacy/corrupt inputs are never guessed at.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "empty" => Some(Self::Empty),
            "present" => Some(Self::Present),
            "dropped" => Some(Self::Dropped),
            _ => None,
        }
    }
}

impl std::fmt::Display for BodyCaptureState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyBodyReference {
    storage: ProxyBodyStorage,
    pub encoding: Option<String>,
    pub mime_type: Option<String>,
    pub size_bytes: usize,
    pub truncated: bool,
    render_as_text: bool,
    /// Provenance of any outer HTTP `Content-Encoding` removal performed while
    /// building this reference. `None` means "not recorded" (legacy rows and
    /// manually built references), which readers must treat as `unknown`.
    pub body_layer_source: Option<BodyLayerSource>,
}

impl ProxyBodyReference {
    pub fn from_decoded_bytes(
        bytes: Vec<u8>,
        mime_type: Option<String>,
        size_bytes: usize,
        truncated: bool,
        render_as_text: bool,
        body_layer_source: Option<BodyLayerSource>,
    ) -> Self {
        Self {
            storage: ProxyBodyStorage::InMemory(Arc::<[u8]>::from(bytes)),
            encoding: render_as_text.then(|| "utf-8".to_string()),
            mime_type,
            size_bytes,
            truncated,
            render_as_text,
            body_layer_source,
        }
    }

    pub fn from_file_path(
        file_path: String,
        mime_type: Option<String>,
        encoding: Option<String>,
        size_bytes: usize,
        truncated: bool,
        render_as_text: bool,
        body_layer_source: Option<BodyLayerSource>,
    ) -> Self {
        Self {
            storage: ProxyBodyStorage::FilePath(file_path),
            encoding,
            mime_type,
            size_bytes,
            truncated,
            render_as_text,
            body_layer_source,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_serialized_fields(
        inline_text: Option<String>,
        base64_text: Option<String>,
        mime_type: Option<String>,
        encoding: Option<String>,
        size_bytes: usize,
        truncated: bool,
        file_path: Option<String>,
        body_layer_source: Option<BodyLayerSource>,
    ) -> Option<Self> {
        if let Some(path) = file_path {
            return Some(Self::from_file_path(
                path,
                mime_type,
                encoding.clone(),
                size_bytes,
                truncated,
                encoding.is_some(),
                body_layer_source,
            ));
        }

        let decoded_bytes = if let Some(base64_text) = base64_text {
            BASE64_STANDARD.decode(base64_text).ok()
        } else {
            inline_text.map(String::into_bytes)
        }?;

        Some(Self::from_decoded_bytes(
            decoded_bytes,
            mime_type,
            size_bytes,
            truncated,
            encoding.is_some(),
            body_layer_source,
        ))
    }

    pub fn in_memory_bytes(&self) -> Option<&[u8]> {
        match &self.storage {
            ProxyBodyStorage::InMemory(bytes) => Some(bytes.as_ref()),
            ProxyBodyStorage::FilePath(_) => None,
        }
    }

    pub fn file_path(&self) -> Option<&str> {
        match &self.storage {
            ProxyBodyStorage::InMemory(_) => None,
            ProxyBodyStorage::FilePath(path) => Some(path.as_str()),
        }
    }

    pub fn replace_with_file_path(&mut self, file_path: String) {
        self.storage = ProxyBodyStorage::FilePath(file_path);
    }

    pub fn can_render_as_text(&self) -> bool {
        self.render_as_text
    }

    pub fn inline_text(&self) -> Option<String> {
        if !self.render_as_text {
            return None;
        }

        Some(String::from_utf8_lossy(&self.load_bytes().ok()?).to_string())
    }

    pub fn base64_text(&self) -> Option<String> {
        Some(BASE64_STANDARD.encode(self.load_bytes().ok()?))
    }

    pub fn lossily_rendered_body(&self) -> Option<String> {
        Some(String::from_utf8_lossy(&self.load_bytes().ok()?).to_string())
    }

    pub fn storage_kind(&self) -> &'static str {
        match &self.storage {
            ProxyBodyStorage::InMemory(_) => "memory",
            ProxyBodyStorage::FilePath(_) => "file",
        }
    }

    pub fn resident_memory_bytes_estimate(&self) -> usize {
        size_of::<Self>()
            + self.encoding.as_ref().map_or(0, String::capacity)
            + self.mime_type.as_ref().map_or(0, String::capacity)
            + match &self.storage {
                ProxyBodyStorage::InMemory(bytes) => bytes.len(),
                ProxyBodyStorage::FilePath(path) => path.capacity(),
            }
    }

    /// Read the body as raw bytes, loading it from disk when the payload was
    /// spilled to the body store. Exposed publicly so exporters can write the
    /// captured payload verbatim instead of round-tripping through base64 or
    /// lossy UTF-8 rendering, which would corrupt binary responses.
    pub fn read_bytes(&self) -> Result<Vec<u8>, String> {
        self.load_bytes()
    }

    fn load_bytes(&self) -> Result<Vec<u8>, String> {
        match &self.storage {
            ProxyBodyStorage::InMemory(bytes) => Ok(bytes.to_vec()),
            ProxyBodyStorage::FilePath(path) => {
                fs::read(path).map_err(|error| format!("read body file {path}: {error}"))
            }
        }
    }
}

impl Serialize for ProxyBodyReference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let loaded_bytes = self.load_bytes().ok();
        let inline_text = if self.render_as_text {
            loaded_bytes
                .as_deref()
                .map(|bytes| String::from_utf8_lossy(bytes).to_string())
        } else {
            None
        };
        let base64_text = loaded_bytes
            .as_deref()
            .map(|bytes| BASE64_STANDARD.encode(bytes));
        let field_count = 1
            + usize::from(self.encoding.is_some())
            + usize::from(self.mime_type.is_some())
            + usize::from(self.truncated)
            + usize::from(inline_text.is_some())
            + usize::from(base64_text.is_some())
            + usize::from(self.body_layer_source.is_some());
        let mut state = serializer.serialize_struct("ProxyBodyReference", field_count)?;

        if let Some(base64_text) = base64_text {
            state.serialize_field("base64Text", &base64_text)?;
        }
        if let Some(body_layer_source) = &self.body_layer_source {
            state.serialize_field("bodyLayerSource", body_layer_source)?;
        }
        if let Some(encoding) = &self.encoding {
            state.serialize_field("encoding", encoding)?;
        }
        if let Some(inline_text) = inline_text {
            state.serialize_field("inlineText", &inline_text)?;
        }
        if let Some(mime_type) = &self.mime_type {
            state.serialize_field("mimeType", mime_type)?;
        }
        state.serialize_field("sizeBytes", &self.size_bytes)?;
        if self.truncated {
            state.serialize_field("truncated", &self.truncated)?;
        }
        state.end()
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProxyTimingBreakdown {
    pub connect_ms: Option<u128>,
    /// Whether the upstream connection behind this request came from the
    /// connection pool instead of being dialed for this request. `None` when no
    /// upstream connection happened at all (mock / Map Local / script / compose
    /// responses) or when the capture path never observes the dial, so the UI
    /// can tell "reused the connection" apart from an unmeasured phase.
    pub connection_reused: Option<bool>,
    /// Time this request spent queued inside the upstream connection pool,
    /// waiting for another request's in-flight dial to finish (or for an h1
    /// lease to be released). `None` when the capture path has no upstream
    /// connection to check out.
    pub connection_wait_ms: Option<u128>,
    pub dns_ms: Option<u128>,
    pub request_send_ms: Option<u128>,
    pub response_read_ms: Option<u128>,
    pub tls_ms: Option<u128>,
    pub total_ms: Option<u128>,
    pub waiting_ms: Option<u128>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxySessionDetail {
    pub client_address: Option<String>,
    pub cookies: Vec<ProxyHeaderEntry>,
    pub id: String,
    pub query_params: Vec<ProxyHeaderEntry>,
    pub raw_request_head: Option<String>,
    pub raw_response_head: Option<String>,
    pub request_body: Option<ProxyBodyReference>,
    pub request_body_state: Option<BodyCaptureState>,
    pub request_headers: Vec<ProxyHeaderEntry>,
    pub response_body: Option<ProxyBodyReference>,
    pub response_body_state: Option<BodyCaptureState>,
    pub response_headers: Vec<ProxyHeaderEntry>,
    pub map_traces: Vec<MapTrace>,
    pub rewrite_traces: Vec<RewriteTrace>,
    pub server_ip: Option<String>,
    pub tls_cipher_suite: Option<String>,
    pub tls_protocol: Option<String>,
    pub summary: ProxySessionSummary,
    pub script_traces: Vec<ScriptTrace>,
    pub throttle_traces: Vec<ThrottleTrace>,
    pub timing: Option<ProxyTimingBreakdown>,
    pub timing_source: Option<String>,
    pub trailers: Option<Vec<ProxyHeaderEntry>>,
    pub h2_stream_id: Option<u32>,
    /// Whether this request's upstream connection was tunneled through the
    /// configured upstream (chained) proxy. `None` when the routing decision is
    /// unknown for this session — a mocked/breakpoint response, a replayed
    /// session, or a blind CONNECT tunnel that produced no forwarded request.
    pub via_upstream_proxy: Option<bool>,
    pub failure: Option<SessionFailure>,
}

impl ProxySessionDetail {
    pub fn set_failure(&mut self, failure: Option<SessionFailure>) {
        self.summary.failure = failure.clone();
        self.failure = failure;
    }

    pub fn raw_request_text(&self) -> Option<String> {
        render_raw_http_message(self.raw_request_head.as_deref(), self.request_body.as_ref())
    }

    pub fn raw_response_text(&self) -> Option<String> {
        render_raw_http_message(
            self.raw_response_head.as_deref(),
            self.response_body.as_ref(),
        )
    }

    pub fn resident_memory_bytes_estimate(&self) -> usize {
        size_of::<Self>()
            + self.client_address.as_ref().map_or(0, String::capacity)
            + self.tls_cipher_suite.as_ref().map_or(0, String::capacity)
            + self.tls_protocol.as_ref().map_or(0, String::capacity)
            + estimate_header_entries_memory(&self.cookies)
            + self.id.capacity()
            + estimate_header_entries_memory(&self.query_params)
            + self.raw_request_head.as_ref().map_or(0, String::capacity)
            + self.raw_response_head.as_ref().map_or(0, String::capacity)
            + self
                .request_body
                .as_ref()
                .map_or(0, ProxyBodyReference::resident_memory_bytes_estimate)
            + estimate_header_entries_memory(&self.request_headers)
            + self
                .response_body
                .as_ref()
                .map_or(0, ProxyBodyReference::resident_memory_bytes_estimate)
            + estimate_header_entries_memory(&self.response_headers)
            + estimate_map_traces_memory(&self.map_traces)
            + estimate_rewrite_traces_memory(&self.rewrite_traces)
            + self.server_ip.as_ref().map_or(0, String::capacity)
            + self.summary.resident_memory_bytes_estimate()
            + self
                .timing
                .as_ref()
                .map_or(0, |_| size_of::<ProxyTimingBreakdown>())
            + estimate_optional_string(&self.timing_source)
            + self
                .trailers
                .as_deref()
                .map_or(0, estimate_header_entries_memory)
            + estimate_script_traces_memory(&self.script_traces)
            + estimate_throttle_traces_memory(&self.throttle_traces)
            + self.failure.as_ref().map_or(0, |failure| {
                size_of::<SessionFailure>()
                    + failure.origin.capacity()
                    + failure.kind.capacity()
                    + failure.message.capacity()
            })
    }
}

impl Serialize for ProxySessionDetail {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let raw_request = self.raw_request_text();
        let raw_response = self.raw_response_text();
        // Field count must match the fields actually emitted below: 10 always
        // serialized (cookies, id, queryParams, requestHeaders, responseHeaders,
        // mapTraces, rewriteTraces, summary, scriptTraces, throttleTraces) plus
        // the Option/derived fields, which are skipped when absent to mirror
        // `skip_serializing_if` semantics (same convention as ProxyBodyReference).
        let field_count = 10
            + usize::from(self.client_address.is_some())
            + usize::from(raw_request.is_some())
            + usize::from(raw_response.is_some())
            + usize::from(self.request_body.is_some())
            + usize::from(self.response_body.is_some())
            + usize::from(self.server_ip.is_some())
            + usize::from(self.tls_cipher_suite.is_some())
            + usize::from(self.tls_protocol.is_some())
            + usize::from(self.timing.is_some())
            + usize::from(self.timing_source.is_some())
            + usize::from(self.trailers.is_some())
            + usize::from(self.h2_stream_id.is_some())
            + usize::from(self.via_upstream_proxy.is_some())
            + usize::from(self.failure.is_some());
        let mut state = serializer.serialize_struct("ProxySessionDetail", field_count)?;
        if let Some(client_address) = &self.client_address {
            state.serialize_field("clientAddress", client_address)?;
        }
        state.serialize_field("cookies", &self.cookies)?;
        state.serialize_field("id", &self.id)?;
        state.serialize_field("queryParams", &self.query_params)?;
        if let Some(raw_request) = raw_request {
            state.serialize_field("rawRequest", &raw_request)?;
        }
        if let Some(raw_response) = raw_response {
            state.serialize_field("rawResponse", &raw_response)?;
        }
        if let Some(request_body) = &self.request_body {
            state.serialize_field("requestBody", request_body)?;
        }
        state.serialize_field("requestHeaders", &self.request_headers)?;
        if let Some(response_body) = &self.response_body {
            state.serialize_field("responseBody", response_body)?;
        }
        state.serialize_field("responseHeaders", &self.response_headers)?;
        state.serialize_field("mapTraces", &self.map_traces)?;
        state.serialize_field("rewriteTraces", &self.rewrite_traces)?;
        if let Some(server_ip) = &self.server_ip {
            state.serialize_field("serverIp", server_ip)?;
        }
        if let Some(tls_cipher_suite) = &self.tls_cipher_suite {
            state.serialize_field("tlsCipherSuite", tls_cipher_suite)?;
        }
        if let Some(tls_protocol) = &self.tls_protocol {
            state.serialize_field("tlsProtocol", tls_protocol)?;
        }
        state.serialize_field("summary", &self.summary)?;
        state.serialize_field("scriptTraces", &self.script_traces)?;
        state.serialize_field("throttleTraces", &self.throttle_traces)?;
        if let Some(timing) = &self.timing {
            state.serialize_field("timing", timing)?;
        }
        if let Some(timing_source) = &self.timing_source {
            state.serialize_field("timingSource", timing_source)?;
        }
        if let Some(trailers) = &self.trailers {
            state.serialize_field("trailers", trailers)?;
        }
        if let Some(h2_stream_id) = &self.h2_stream_id {
            state.serialize_field("h2StreamId", h2_stream_id)?;
        }
        if let Some(via_upstream_proxy) = &self.via_upstream_proxy {
            state.serialize_field("viaUpstreamProxy", via_upstream_proxy)?;
        }
        if let Some(failure) = &self.failure {
            state.serialize_field("failure", failure)?;
        }
        state.end()
    }
}

fn render_raw_http_message(
    head: Option<&str>,
    body: Option<&ProxyBodyReference>,
) -> Option<String> {
    let mut message = head?.to_string();
    if let Some(body) = body.and_then(ProxyBodyReference::lossily_rendered_body) {
        message.push_str(&body);
    }
    Some(message)
}

fn estimate_header_entries_memory(entries: &[ProxyHeaderEntry]) -> usize {
    std::mem::size_of_val(entries)
        + entries
            .iter()
            .map(|entry| entry.name.capacity() + entry.value.capacity())
            .sum::<usize>()
}

/// Heap bytes of one optional string, counted via `String::capacity`.
fn estimate_optional_string(value: &Option<String>) -> usize {
    value.as_ref().map_or(0, String::capacity)
}

/// Trace structs carry rule ids, urls, patterns and messages on the heap;
/// the capture budget must count those bytes, not just the struct shells.
fn estimate_map_traces_memory(traces: &[MapTrace]) -> usize {
    std::mem::size_of_val(traces)
        + traces
            .iter()
            .map(|trace| {
                estimate_optional_string(&trace.failure_reason)
                    + estimate_optional_string(&trace.local_path)
                    + estimate_optional_string(&trace.mapped_url)
                    + trace.mode.capacity()
                    + trace.original_url.capacity()
                    + trace.outcome.capacity()
                    + trace.rule_id.capacity()
                    + trace.rule_name.capacity()
                    + trace.source_pattern.capacity()
                    + trace.target_value.capacity()
            })
            .sum::<usize>()
}

fn estimate_rewrite_traces_memory(traces: &[RewriteTrace]) -> usize {
    std::mem::size_of_val(traces)
        + traces
            .iter()
            .map(|trace| {
                std::mem::size_of_val(&trace.entries)
                    + trace
                        .entries
                        .iter()
                        .map(|entry| {
                            estimate_optional_string(&entry.after)
                                + estimate_optional_string(&entry.before)
                                + entry.kind.capacity()
                                + estimate_optional_string(&entry.key)
                                + estimate_optional_string(&entry.message)
                        })
                        .sum::<usize>()
                    + trace.outcome.capacity()
                    + trace.rule_id.capacity()
                    + trace.rule_name.capacity()
                    + trace.rewrite_type.capacity()
                    + trace.stage.capacity()
            })
            .sum::<usize>()
}

fn estimate_script_traces_memory(traces: &[ScriptTrace]) -> usize {
    std::mem::size_of_val(traces)
        + traces
            .iter()
            .map(|trace| {
                std::mem::size_of_val(&trace.entries)
                    + trace
                        .entries
                        .iter()
                        .map(|entry| {
                            estimate_optional_string(&entry.key)
                                + estimate_optional_string(&entry.message)
                                + estimate_optional_string(&entry.payload_json)
                        })
                        .sum::<usize>()
                    + trace.rule_id.capacity()
                    + trace.rule_name.capacity()
            })
            .sum::<usize>()
}

fn estimate_throttle_traces_memory(traces: &[ThrottleTrace]) -> usize {
    std::mem::size_of_val(traces)
        + traces
            .iter()
            .map(|trace| {
                estimate_optional_string(&trace.message)
                    + trace.outcome.capacity()
                    + trace.profile_id.capacity()
                    + trace.profile_name.capacity()
                    + estimate_optional_string(&trace.rule_id)
                    + estimate_optional_string(&trace.rule_name)
                    + trace.stage.capacity()
            })
            .sum::<usize>()
}

impl ProxySessionSummary {
    pub fn resident_memory_bytes_estimate(&self) -> usize {
        size_of::<Self>()
            + self.id.capacity()
            + self.method.capacity()
            + self.host.capacity()
            + self.path.capacity()
            + self.protocol.capacity()
            + self.scheme.capacity()
            + self.http_version.capacity()
            + self.transport_protocol.capacity()
            + self.application_protocol.capacity()
            + self.started_at.capacity()
            + self.finished_at.capacity()
            + self.url.capacity()
            + self.response_mime_type.as_ref().map_or(0, String::capacity)
    }
}

pub struct ProxyServerHandle {
    pub(crate) grpc_live: crate::GrpcLiveStore,
    pub(crate) shutdown_sender: Option<oneshot::Sender<()>>,
    pub(crate) join_handle: JoinHandle<()>,
    pub(crate) upstream_pool: Option<Arc<crate::upstream_pool::UpstreamConnectionPool>>,
}

impl std::fmt::Debug for ProxyServerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyServerHandle").finish_non_exhaustive()
    }
}

impl ProxyServerHandle {
    pub fn live_grpc(&self) -> &crate::GrpcLiveStore {
        &self.grpc_live
    }

    pub async fn shutdown(mut self) {
        self.grpc_live.disable();
        if let Some(shutdown_sender) = self.shutdown_sender.take() {
            let _ = shutdown_sender.send(());
        }

        let _ = self.join_handle.await;

        if let Some(pool) = self.upstream_pool.take() {
            pool.shutdown().await;
        }
    }
}

#[derive(Debug)]
pub struct StartedProxyServer {
    pub bound_port: u16,
    pub server_handle: ProxyServerHandle,
    pub session_receiver: crate::capture_budget::CaptureReceiver<ProxySessionDetail>,
    pub ws_message_receiver: crate::capture_budget::CaptureReceiver<crate::ws::WsMessageData>,
    pub encrypted_tunnel_receiver: mpsc::Receiver<crate::EncryptedTunnelSummary>,
}

/// TLS manager for HTTPS MITM interception.
pub struct TlsManager {
    pub root_ca: aiproxy_tls_manager::RootCaPair,
    pub storage: Arc<aiproxy_tls_manager::CertStorage>,
    pub server_config: Arc<tokio_rustls::rustls::ServerConfig>,
    pub http2_enabled: bool,
}

impl std::fmt::Debug for TlsManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsManager").finish()
    }
}

impl TlsManager {
    /// The server config to use for a MITM handshake to `host`.
    ///
    /// IP-literal targets never send SNI (RFC 6066) and some clients omit it
    /// even for DNS names, so the shared config's resolver — which only knows
    /// the SNI value — cannot answer those ClientHellos and rustls aborts the
    /// handshake with "no certificate available" (P1-7). This per-connection
    /// config carries the CONNECT target as the resolver fallback and shares
    /// the same certificate cache/storage, so leaf certs are still signed once.
    pub fn server_config_for_connect(&self, host: &str) -> Arc<tokio_rustls::rustls::ServerConfig> {
        match self.root_ca.create_server_config_for_host(
            &self.storage,
            Some(self.server_config.alpn_protocols.clone()),
            Some(host),
        ) {
            Ok(config) => config,
            Err(error) => {
                tracing::warn!(
                    event = "tls_server_config_for_host_failed",
                    host = %host,
                    error = %error,
                    "tls_server_config_for_host_failed"
                );
                Arc::clone(&self.server_config)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ParsedProxyRequest {
    /// Captured request body bytes (the first `body_size_bytes` bytes, or the
    /// first `MAX_CAPTURED_BODY_BYTES` bytes when `body_truncated` is set).
    pub(crate) body: Vec<u8>,
    /// True total size of the request body in bytes. For a buffered request
    /// this equals `body.len()`; for a streamed request whose body exceeded the
    /// capture cap it is the full number of bytes read from the client, while
    /// `body` only holds the captured prefix (P1-2).
    pub(crate) body_size_bytes: usize,
    /// Whether `body` is only a prefix of the request body (request body
    /// exceeded the capture limit, or streaming ended before the client body
    /// completed). Surfaces as `requestBody.truncated` in the session detail.
    pub(crate) body_truncated: bool,
    pub(crate) client_address: Option<String>,
    pub(crate) headers: HeaderMap,
    pub(crate) host: String,
    pub(crate) method: Method,
    pub(crate) path: String,
    pub(crate) protocol: String,
    pub(crate) query_params: Vec<ProxyHeaderEntry>,
    pub(crate) raw_request: String,
    pub(crate) request_headers: Vec<ProxyHeaderEntry>,
    pub(crate) request_id: String,
    pub(crate) url: Url,
    pub(crate) tls_cipher_suite: Option<String>,
    pub(crate) tls_protocol: Option<String>,
}

#[derive(Debug)]
pub(crate) struct UpstreamResponse {
    pub(crate) body_truncated: bool,
    pub(crate) connect_ms: u128,
    /// Whether the upstream connection used for this request was taken from the
    /// connection pool. `None` for synthesized responses (mock, Map Local,
    /// script override) that never dialed.
    pub(crate) connection_reused: Option<bool>,
    /// Time spent waiting inside the connection pool before this request could
    /// use (or dial) its upstream connection. `None` for synthesized responses.
    pub(crate) connection_wait_ms: Option<u128>,
    pub(crate) dns_ms: u128,
    /// Time spent writing the request to the socket. Always `None` for
    /// proxy-captured traffic: hyper resolves `send_request` only once the
    /// response head arrives, so the write boundary is not observable.
    pub(crate) request_send_ms: Option<u128>,
    pub(crate) response_body: Vec<u8>,
    pub(crate) response_body_size_bytes: usize,
    pub(crate) response_headers: HeaderMap,
    /// Upstream HTTP response trailers (e.g. `grpc-status`) captured from the
    /// wire as raw HeaderMap values so non-UTF-8 trailer bytes are forwarded
    /// unchanged; the session converts them to display entries separately.
    pub(crate) trailers: Option<HeaderMap>,
    pub(crate) response_read_ms: u128,
    pub(crate) spooled_response_path: Option<PathBuf>,
    pub(crate) status_code: StatusCode,
    pub(crate) tls_ms: Option<u128>,
    pub(crate) waiting_ms: u128,
    /// Whether the connection used to send this request was tunneled through
    /// the configured upstream proxy. `None` for synthesized responses (mock,
    /// Map Local, script override) that never touched the network — reporting
    /// those as "direct" would read as "the proxy chain was skipped" when in
    /// fact no connection happened at all.
    pub(crate) via_upstream_proxy: Option<bool>,
}

impl UpstreamResponse {
    pub(crate) fn clear_spooled_response(&mut self) {
        if let Some(path) = self.spooled_response_path.take() {
            // Release the spool quota immediately on this drop path; the
            // ledger also self-heals missing files on the next reservation,
            // but an explicit release avoids holding quota until then.
            crate::upstream::release_response_spool_bytes(&path);
            // L1: this is invoked from the Drop impl, which runs on the Tokio
            // worker thread that owned the UpstreamResponse. A blocking
            // `fs::remove_file` (slow temp dir, AV scan, networked profile)
            // would stall that worker. Offload to the blocking pool so the
            // worker stays free. If no Tokio runtime is available (e.g. during
            // process teardown after the runtime is dropped), fall back to an
            // inline remove rather than leaking the temp file.
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let _ = fs::remove_file(path);
                });
            } else {
                let _ = fs::remove_file(path);
            }
        }
    }

    pub(crate) fn replace_response_body(&mut self, body: Vec<u8>) {
        self.clear_spooled_response();
        self.response_body_size_bytes = body.len();
        self.response_body = body;
        self.body_truncated = false;
    }
}

impl Drop for UpstreamResponse {
    fn drop(&mut self) {
        self.clear_spooled_response();
    }
}

#[cfg(test)]
mod types_tests {
    use super::*;

    #[test]
    fn parse_interface_json_array() {
        let json = r#"[{"IPAddress":"192.168.1.100","InterfaceAlias":"Ethernet"},{"IPAddress":"10.0.0.5","InterfaceAlias":"Wi-Fi"}]"#;
        let entries = parse_interface_json(json);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "Ethernet");
        assert_eq!(entries[0].1, std::net::Ipv4Addr::new(192, 168, 1, 100));
        assert_eq!(entries[1].0, "Wi-Fi");
    }

    #[test]
    fn parse_interface_json_single_object() {
        let json = r#"{"IPAddress":"192.168.1.100","InterfaceAlias":"Ethernet"}"#;
        let entries = parse_interface_json(json);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "Ethernet");
    }

    #[test]
    fn parse_interface_json_null() {
        let entries = parse_interface_json("null");
        assert!(entries.is_empty());
    }

    #[test]
    fn parse_interface_json_empty_string() {
        let entries = parse_interface_json("");
        assert!(entries.is_empty());
    }

    #[test]
    fn parse_interface_json_invalid_ip_skipped() {
        let json = r#"[{"IPAddress":"not-an-ip","InterfaceAlias":"Bad"},{"IPAddress":"10.0.0.1","InterfaceAlias":"Good"}]"#;
        let entries = parse_interface_json(json);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "Good");
    }

    fn minimal_session_summary() -> ProxySessionSummary {
        ProxySessionSummary {
            id: "sess-1".to_string(),
            method: "GET".to_string(),
            host: "example.com".to_string(),
            path: "/".to_string(),
            protocol: "http".to_string(),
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
        }
    }

    /// The hand-written Serialize impl must emit the rewrite_traces and
    /// script_traces fields (previously declared on the struct but dropped
    /// from the wire payload).
    #[test]
    fn session_detail_serializes_rewrite_and_script_traces() {
        let detail = ProxySessionDetail {
            client_address: None,
            cookies: Vec::new(),
            failure: None,
            id: "sess-1".to_string(),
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
            rewrite_traces: vec![RewriteTrace {
                duration_ms: 1,
                entries: Vec::new(),
                outcome: "applied".to_string(),
                rule_id: "rule-1".to_string(),
                rule_name: "rule".to_string(),
                rewrite_type: "body".to_string(),
                stage: "request".to_string(),
            }],
            server_ip: None,
            tls_cipher_suite: None,
            tls_protocol: None,
            summary: minimal_session_summary(),
            script_traces: vec![ScriptTrace {
                duration_ms: 2,
                entries: Vec::new(),
                outcome: aiproxy_rule_engine::ScriptRunOutcome::Success,
                rule_id: "script-1".to_string(),
                rule_name: "script".to_string(),
                stage: aiproxy_rule_engine::ScriptTraceStage::Request,
            }],
            throttle_traces: Vec::new(),
            timing: None,
            timing_source: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
        };

        let value = serde_json::to_value(&detail).expect("serializes");
        assert_eq!(
            value["rewriteTraces"][0]["ruleId"], "rule-1",
            "rewriteTraces must be serialized, got: {value}"
        );
        assert_eq!(
            value["scriptTraces"][0]["ruleId"], "script-1",
            "scriptTraces must be serialized, got: {value}"
        );
        // Optional fields that are None must be skipped, not serialized as null.
        assert!(value.get("clientAddress").is_none());
        assert!(value.get("timing").is_none());
        assert!(value.get("viaUpstreamProxy").is_none());
    }

    /// Regression (capture budget undercount): the resident-memory estimate
    /// feeds the shared capture byte budget, so it must count the heap bytes
    /// of trailers, `timing_source` and the trace structs' string fields —
    /// not just the struct shells. Shell-only counting let details with large
    /// trailers or many rules enqueue far more memory than the budget
    /// admitted.
    #[test]
    fn resident_memory_bytes_estimate_counts_trailers_timing_and_trace_strings() {
        let trailer_value = "t".repeat(4096);
        let timing_source = "s".repeat(2048);
        let map_original_url = "o".repeat(1024);
        let map_target_value = "v".repeat(1024);
        let rewrite_before = "b".repeat(512);
        let throttle_message = "m".repeat(256);
        let detail = ProxySessionDetail {
            client_address: None,
            cookies: Vec::new(),
            failure: None,
            id: "sess-estimate".to_string(),
            query_params: Vec::new(),
            raw_request_head: None,
            raw_response_head: None,
            request_body: None,
            request_body_state: None,
            request_headers: Vec::new(),
            response_body: None,
            response_body_state: None,
            response_headers: Vec::new(),
            map_traces: vec![MapTrace {
                duration_ms: 0,
                failure_reason: None,
                local_path: None,
                mapped_url: None,
                mode: "map-local".to_string(),
                original_url: map_original_url.clone(),
                outcome: "applied".to_string(),
                rule_id: "rule-1".to_string(),
                rule_name: "rule".to_string(),
                source_pattern: "*".to_string(),
                target_value: map_target_value.clone(),
            }],
            rewrite_traces: vec![RewriteTrace {
                duration_ms: 0,
                entries: vec![RewriteTraceEntry {
                    after: None,
                    before: Some(rewrite_before.clone()),
                    kind: "header".to_string(),
                    key: None,
                    message: None,
                    sequence: 0,
                }],
                outcome: "applied".to_string(),
                rule_id: "rule-2".to_string(),
                rule_name: "rewrite".to_string(),
                rewrite_type: "header".to_string(),
                stage: "request".to_string(),
            }],
            server_ip: None,
            tls_cipher_suite: None,
            tls_protocol: None,
            summary: minimal_session_summary(),
            script_traces: Vec::new(),
            throttle_traces: vec![ThrottleTrace {
                body_bytes: 0,
                delay_ms: 0,
                latency_ms: 0,
                message: Some(throttle_message.clone()),
                outcome: "applied".to_string(),
                profile_id: "profile-1".to_string(),
                profile_name: "profile".to_string(),
                rule_id: None,
                rule_name: None,
                sequence: 0,
                stage: "response".to_string(),
                transfer_delay_ms: 0,
            }],
            timing: None,
            timing_source: Some(timing_source.clone()),
            trailers: Some(vec![ProxyHeaderEntry {
                name: "x-big-trailer".to_string(),
                value: trailer_value.clone(),
                is_pseudo: None,
            }]),
            h2_stream_id: None,
            via_upstream_proxy: None,
        };

        let counted_heap_bytes = trailer_value.len()
            + timing_source.len()
            + map_original_url.len()
            + map_target_value.len()
            + rewrite_before.len()
            + throttle_message.len();
        let estimate = detail.resident_memory_bytes_estimate();
        assert!(
            estimate >= counted_heap_bytes,
            "estimate must count trailer, timing_source and trace string bytes; \
             counted heap bytes alone are {counted_heap_bytes}, estimate was {estimate}"
        );
    }

    #[test]
    fn body_capture_state_uses_lowercase_wire_and_database_values() {
        assert_eq!(
            serde_json::to_value(BodyCaptureState::Empty).unwrap(),
            "empty"
        );
        assert_eq!(
            serde_json::to_value(BodyCaptureState::Present).unwrap(),
            "present"
        );
        assert_eq!(
            serde_json::to_value(BodyCaptureState::Dropped).unwrap(),
            "dropped"
        );
        assert_eq!(BodyCaptureState::Empty.as_str(), "empty");
        assert_eq!(BodyCaptureState::Present.as_str(), "present");
        assert_eq!(BodyCaptureState::Dropped.as_str(), "dropped");
        assert_eq!(BodyCaptureState::Dropped.to_string(), "dropped");
        assert_eq!(
            BodyCaptureState::parse(" dropped "),
            Some(BodyCaptureState::Dropped)
        );
        assert_eq!(
            BodyCaptureState::parse("PRESENT"),
            Some(BodyCaptureState::Present)
        );
        assert_eq!(
            BodyCaptureState::parse("empty"),
            Some(BodyCaptureState::Empty)
        );
        // Legacy/unknown values are never guessed at.
        assert_eq!(BodyCaptureState::parse(""), None);
        assert_eq!(BodyCaptureState::parse("unknown"), None);

        let body = ProxyBodyReference::from_decoded_bytes(
            b"hello".to_vec(),
            Some("text/plain".to_string()),
            5,
            false,
            true,
            Some(BodyLayerSource::Decoded),
        );
        let value = serde_json::to_value(&body).unwrap();
        assert_eq!(value["bodyLayerSource"], "decoded");
    }
}
