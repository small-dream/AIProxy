use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use brotli::Decompressor;
use chrono::{DateTime, Utc};
use flate2::read::{DeflateDecoder, MultiGzDecoder, ZlibDecoder};
use http::header::{
    CONNECTION, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HOST, TRANSFER_ENCODING,
};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use httparse::{Request, Status, EMPTY_HEADER};
use reqwest::{redirect::Policy, Client};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    env,
    fs::{self},
    io::{self, Cursor, Read},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, Semaphore},
    task::JoinHandle,
    time::{sleep, timeout},
};
use url::Url;
use uuid::Uuid;

/// Re-exported so capture/store consumers can name the recorded outer HTTP
/// encoding provenance without depending on the protobuf crate directly.
pub use aiproxy_protobuf::BodyLayerSource;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const READ_BUFFER_BYTES: usize = 8 * 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 1024;
const DEFAULT_BIND_ADDRESS: &str = "0.0.0.0";
const DEFAULT_HTTPS_PORT: u16 = 443;
const MAX_REQUEST_HEADERS: usize = 64;
const BROTLI_BUFFER_SIZE: usize = 4096;
const MAX_CAPTURED_BODY_BYTES: usize = 20 * 1024 * 1024;
/// Target of the UDP route probe in `get_local_ip_addresses` (types.rs). A UDP
/// `connect()` never sends packets — it only asks the OS routing table which
/// local interface would reach this address, so the "preferred outbound" IP can
/// be ranked first in the list shown to users configuring a phone proxy. The
/// hardcoded address is never contacted; any routable IP would do. On offline
/// or restricted networks (no default route, blocked egress) the probe simply
/// fails and the list falls back to the interface enumeration order — the IPs
/// are still correct, just possibly ordered differently.
const UDP_ROUTE_PROBE_ADDRESS: &str = "8.8.8.8:80";

/// Internal marker for controlled proxy verification requests.
pub const AUTOMATION_VERIFICATION_HEADER: &str = "x-aiproxy-automation-verification";

/// Internal marker carried by Agent `send_request` calls. The desktop uses the
/// value to correlate the captured session with the request it just sent; the
/// proxy strips the header before forwarding so it never reaches upstream.
pub const AGENT_REQUEST_MARKER_HEADER: &str = "x-aiproxy-agent-request";

/// Configure a reqwest client builder with AIProxy's shared rustls provider and
/// bundled Mozilla root certificates.
///
/// reqwest 0.13 verifies HTTPS against the platform trust store by default.
/// Merging the compiled-in Mozilla roots preserves HTTPS requests on Linux
/// hosts without a system CA bundle, matching reqwest 0.12's `rustls-tls`.
pub fn apply_default_reqwest_tls(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    aiproxy_tls_manager::client::ensure_ring_crypto_provider_installed();
    let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| match reqwest::Certificate::from_der(der.as_ref()) {
            Ok(certificate) => Some(certificate),
            Err(error) => {
                tracing::error!(
                    event = "bundled_root_cert_parse_failed",
                    error = %error,
                    "bundled_root_cert_parse_failed"
                );
                None
            }
        });
    builder.tls_certs_merge(roots)
}

mod breakpoints;
mod capture_budget;
mod connect;
mod connection;
mod context;
mod encrypted_tunnel;
mod error;
pub mod grpc_client;
mod grpc_live;
mod host_pattern;
mod http_io;
mod http_proxy;
mod request_stream;
mod rules;
mod server;
mod ssl_proxying;
mod ssl_proxying_defaults;
mod stream;
mod streaming;
mod timeouts;
mod timing_connector;
mod types;
mod upstream;
mod upstream_pool;
mod upstream_proxy;
pub mod ws;
mod ws_upgrade;

#[cfg(test)]
mod streaming_tests;
#[cfg(test)]
mod tests;

pub use aiproxy_rule_engine::{
    compile_script_rule, execute_request_hook, execute_response_hook, CompiledScriptRule,
    ScriptEntrypoints, ScriptHeader, ScriptHookPayload, ScriptLogLevel, ScriptManager,
    ScriptRequest, ScriptResponse, ScriptResponseOverride, ScriptRule, ScriptRuleLanguage,
    ScriptRuleMatch, ScriptRuleSourceType, ScriptRunEntry, ScriptRunEntryKind, ScriptRunOutcome,
    ScriptSessionInfo, ScriptTrace, ScriptTraceStage,
};
pub use breakpoints::{
    BreakpointActionKind, BreakpointEventEmitter, BreakpointHit, BreakpointManager,
    BreakpointReleaseReason, BreakpointReleased, BreakpointResolution, BreakpointRule,
    BreakpointStage, MockResponse,
};
pub use capture_budget::{CaptureReceiver, CaptureSessionMetadata};
pub use context::{ProxyConfig, ProxyManagers};
pub use encrypted_tunnel::{
    format_timestamp, EncryptedTunnelReason, EncryptedTunnelStatus, EncryptedTunnelSummary,
};
pub use error::ProxyError;
pub use grpc_client::*;
pub use grpc_live::{GrpcLiveStore, LiveGrpcFrameInfo, LiveGrpcMessage, LiveGrpcSnapshot};
pub use rules::{
    evaluate_offline, json_field_paths_overlap, paired_rule_managers, read_json_field,
    session_rewrite_url_matches, set_json_path_from_str, supports_response_body_rewrite,
    validate_json_field_path, validate_rewrite_rule_actions, AgentThrottleEndpoint, DnsManager,
    DnsMappingRule, MapManager, MapRule, MapTrace, OfflineEvaluationInput, OfflineEvaluationResult,
    OfflineHeader, OfflineRequestInput, OfflineResponseInput, RewriteActionType, RewriteManager,
    RewriteRule, RewriteRuleMatch, RewriteTrace, RewriteTraceEntry, ThrottleManager,
    ThrottleProfileData, ThrottleRuleData, ThrottleRuntimeStats, ThrottleTrace,
    SESSION_REWRITE_MATCH_TYPE,
};
pub use server::{
    prepare_proxy_server, send_direct_request, send_direct_request_bytes,
    start_loopback_proxy_server, start_proxy_server,
};
pub use ssl_proxying::{
    SslProxyEntry, SslProxyingConfig, SslProxyingDecision, SslProxyingSettings,
};
pub use ssl_proxying_defaults::default_ssl_proxying_exclusions;
pub use timing_connector::{ConnectionTiming, TimingConnector};
pub use types::{
    get_local_ip_addresses, infer_protocol_metadata, BodyCaptureState, ProxyBodyReference,
    ProxyHeaderEntry, ProxyProtocolMetadata, ProxyRuntimeConfig, ProxyServerHandle,
    ProxySessionDetail, ProxySessionSummary, ProxyTimingBreakdown, SessionFailure,
    StartedProxyServer, TlsManager,
};
pub use upstream_proxy::{
    bypass_matches, default_bypass_patterns, probe_upstream_proxy, UpstreamProxyConfig,
    UpstreamProxyProbeResult, UpstreamProxyProtocol, UpstreamProxySettings, DEFAULT_PROBE_TARGET,
};
pub use ws::{
    global_ws_registry, WsConnectionRegistry, WsConnectionStatus, WsDirection, WsInjectRequest,
    WsMessageData, WsOpcode,
};

#[cfg(test)]
pub(crate) use timeouts::override_timeout_for_test;
pub(crate) use timeouts::{timeout as timeout_for, TimeoutKind};

/// Serializes tests that arm WebSocket timeout override slots.
///
/// The slots are process-global, and each [`TestTimeoutGuard`] zeroes its slot
/// on drop. Slot *independence* only protects tests arming DIFFERENT slots —
/// two concurrent tests arming the SAME slot still corrupt each other: the
/// later writer's value wins for both, and when either test finishes it zeroes
/// the slot while the other relay still depends on it (observed as an
/// inter-frame-idle test silently reverting a sibling's frame-read override
/// back to the 30s default and blowing its outer 2s bound). Affected tests
/// hold this lock across their whole body — declare the guard BEFORE arming
/// overrides so it drops after them.
#[cfg(test)]
pub(crate) static WS_TIMEOUT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Same contract as [`WS_TIMEOUT_TEST_LOCK`], for tests arming the
/// breakpoint-wait override slot (armed anywhere from 50ms to 30s).
#[cfg(test)]
pub(crate) static BREAKPOINT_WAIT_TEST_LOCK: tokio::sync::Mutex<()> =
    tokio::sync::Mutex::const_new(());

#[cfg(test)]
pub(crate) use breakpoints::apply_request_resolution;
pub(crate) use breakpoints::{
    apply_response_resolution, build_mock_upstream_response, intercept_request_stage,
    intercept_response_stage,
};
pub(crate) use connection::{ConnectionContext, ConnectionMode};
pub(crate) use encrypted_tunnel::EncryptedTunnelReporter;
pub(crate) use http_io::{
    build_body_reference, build_cookie_entries, build_header_entries_from_httparse_headers,
    build_header_entries_from_map, build_pending_session_detail, build_query_params,
    build_raw_http_head, build_request_path, build_session_detail, build_session_summary,
    build_upstream_headers, build_upstream_headers_from_entries, client_accepts_trailers,
    content_encoding_chain, declared_trailer_names, find_header_end,
    has_non_identity_content_encoding, hop_by_hop_strip_set, is_pseudo_header_name, map_io_error,
    resolve_target_url, sanitize_trailer_headers, should_skip_request_header,
    should_strip_hop_by_hop, write_plain_text_response, OwnedPrefixedStream, SessionSummaryInput,
};
pub(crate) use http_proxy::HttpProxyService;
pub(crate) use rules::{
    apply_request_runtime_rules_with_snapshot, apply_request_script_rules, apply_request_throttle,
    apply_response_rewrite_rules_with_snapshot, apply_response_script_rules,
    apply_selected_remote_map_rule, capture_rule_snapshot, chunk_delay_ms,
    evaluate_response_throttle, preview_request_map_rule, request_rewrite_rules_match,
    request_script_rules_match, resolve_dns_override, response_script_rules_match,
    streaming_response_rewrite_kind, strip_streaming_body_rewrite_headers, throttle_response_body,
    throttle_selection_for_request, throttle_selection_matches_stage, transfer_delay_ms,
    RequestMapPreview, RequestRuntimeOutcome, RuntimeRuleSnapshot, StreamingResponseRewrite,
    StreamingRewriteKind, ThrottleRuntimeSelection, MAX_SSE_EVENT_BYTES,
    MAX_SSE_REWRITE_OUTPUT_BYTES, THROTTLE_CHUNK_BYTES,
};
pub(crate) use types::{ParsedProxyRequest, UpstreamResponse};
