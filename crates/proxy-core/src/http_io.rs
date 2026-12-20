use super::*;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

// ---------------------------------------------------------------------------
// OwnedPrefixedStream — prepends bytes to an owned stream
// ---------------------------------------------------------------------------

/// An owned variant of the prefixed-stream pattern. Wraps an owned
/// `S: AsyncRead + AsyncWrite + Unpin` and prepends `prefix` bytes to
/// reads. Writes pass through directly to the inner stream.
///
/// Unlike the borrowed `PrefixedStream<'a, S>`, this takes `S` by value
/// and can satisfy `'static` bounds (e.g. when passed to TLS acceptors
/// or hyper server connections).
pub(crate) struct OwnedPrefixedStream<S> {
    prefix: Cursor<Vec<u8>>,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for OwnedPrefixedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let position = self.prefix.position() as usize;
        let prefix = self.prefix.get_ref();
        if position < prefix.len() {
            let bytes = std::cmp::min(buf.remaining(), prefix.len() - position);
            buf.put_slice(&prefix[position..position + bytes]);
            self.prefix.set_position((position + bytes) as u64);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for OwnedPrefixedStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl<S> OwnedPrefixedStream<S> {
    pub(crate) fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix: Cursor::new(prefix),
            inner,
        }
    }
}

// ---------------------------------------------------------------------------

/// Parse every `Content-Encoding` header value into one ordered encoding chain
/// (joined with commas, identity removed). Both the streaming gate and the
/// buffered rewrite/decode path must use this so split header lines and a
/// single comma-separated line are treated identically.
pub(crate) fn content_encoding_chain(headers: &HeaderMap) -> Option<String> {
    let mut tokens: Vec<String> = Vec::new();
    for value in headers.get_all(CONTENT_ENCODING).iter() {
        let Ok(text) = value.to_str() else { continue };
        for token in text.split(',') {
            let token = token.trim().to_ascii_lowercase();
            if token.is_empty() || token == "identity" {
                continue;
            }
            tokens.push(token);
        }
    }
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(","))
    }
}

pub(crate) fn has_non_identity_content_encoding(headers: &HeaderMap) -> bool {
    content_encoding_chain(headers).is_some()
}

pub(crate) fn resolve_target_url(
    raw_target: &str,
    headers: &[httparse::Header<'_>],
) -> Result<String, String> {
    if raw_target.starts_with("http://")
        || raw_target.starts_with("https://")
        || raw_target.starts_with("ws://")
        || raw_target.starts_with("wss://")
    {
        return Ok(raw_target.to_string());
    }

    let host = headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case("host"))
        .map(|header| String::from_utf8_lossy(header.value).trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "host header is required for origin-form requests".to_string())?;

    Ok(format!("http://{host}{raw_target}"))
}

pub(crate) fn build_upstream_headers(
    headers: &[httparse::Header<'_>],
) -> Result<HeaderMap, String> {
    let is_ws_upgrade = is_websocket_upgrade(headers);
    // H2: RFC 7230 §6.1 — a sender lists connection-specific headers by name in
    // the `Connection` header; the proxy MUST strip those plus the standard
    // hop-by-hop set before forwarding.
    let strip = hop_by_hop_strip_set(headers.iter().map(|h| (h.name, h.value)));

    let mut header_map = HeaderMap::new();

    for header in headers {
        if should_skip_request_header(header.name) && !is_ws_upgrade {
            continue;
        }
        // For WS upgrades, still skip host/content-length/transfer-encoding
        if is_ws_upgrade && is_hop_by_hop_only(header.name) {
            continue;
        }
        if should_strip_hop_by_hop(header.name, &strip, is_ws_upgrade) {
            continue;
        }
        // Pseudo-headers never appear in h1/httparse traffic, but strip them
        // defensively to keep every outgoing-HeaderMap builder consistent.
        if is_pseudo_header_name(header.name) {
            continue;
        }

        let header_name = HeaderName::from_bytes(header.name.as_bytes())
            .map_err(|error| format!("invalid header name: {error}"))?;
        let header_value = HeaderValue::from_bytes(header.value)
            .map_err(|error| format!("invalid header value: {error}"))?;

        header_map.append(header_name, header_value);
    }

    Ok(header_map)
}

pub(crate) fn build_upstream_headers_from_entries(
    headers: &[ProxyHeaderEntry],
) -> Result<HeaderMap, String> {
    let is_ws_upgrade = headers.iter().any(|h| {
        h.name.eq_ignore_ascii_case("upgrade") && h.value.eq_ignore_ascii_case("websocket")
    });
    // H2: build the connection-listed strip set (RFC 7230 §6.1) for entries.
    let strip = hop_by_hop_strip_set(
        headers
            .iter()
            .map(|h| (h.name.as_str(), h.value.as_bytes())),
    );

    let mut header_map = HeaderMap::new();

    for header in headers {
        if should_skip_request_header(&header.name) && !is_ws_upgrade {
            continue;
        }
        if is_ws_upgrade && is_hop_by_hop_only(&header.name) {
            continue;
        }
        if should_strip_hop_by_hop(&header.name, &strip, is_ws_upgrade) {
            continue;
        }
        // Strip h2 pseudo-headers (`:method`, `:path`, …). Replayed/composed h2
        // sessions carry them in `request_headers`; `:` is not a valid h1
        // header name, so `HeaderName::from_bytes` below would reject them.
        if is_pseudo_header_name(&header.name) {
            continue;
        }

        let header_name = HeaderName::from_bytes(header.name.as_bytes())
            .map_err(|error| format!("invalid header name: {error}"))?;
        let header_value = HeaderValue::from_str(&header.value)
            .map_err(|error| format!("invalid header value: {error}"))?;

        header_map.append(header_name, header_value);
    }

    Ok(header_map)
}

pub(crate) fn should_skip_request_header(header_name: &str) -> bool {
    header_name.eq_ignore_ascii_case(HOST.as_str())
        || header_name.eq_ignore_ascii_case(CONNECTION.as_str())
        || header_name.eq_ignore_ascii_case("proxy-connection")
        || header_name.eq_ignore_ascii_case(CONTENT_LENGTH.as_str())
        || header_name.eq_ignore_ascii_case(TRANSFER_ENCODING.as_str())
}

/// Whether `name` is an HTTP/2 pseudo-header (`:method`, `:path`, `:scheme`,
/// `:authority`, …). Pseudo-headers are transport-level metadata, not real
/// headers: `:` is not a valid HTTP/1.1 header-name token (RFC 7230), so
/// `http::HeaderName::from_bytes` rejects them. Every code path that builds an
/// outgoing `HeaderMap` from a captured/replayed header list must strip them
/// first — see `build_upstream_headers_from_hyper` for the live h2 path.
pub(crate) fn is_pseudo_header_name(name: &str) -> bool {
    name.starts_with(':')
}

/// Headers to skip even for WS upgrades (host, content-length, transfer-encoding).
fn is_hop_by_hop_only(header_name: &str) -> bool {
    header_name.eq_ignore_ascii_case(HOST.as_str())
        || header_name.eq_ignore_ascii_case("proxy-connection")
        || header_name.eq_ignore_ascii_case(CONTENT_LENGTH.as_str())
        || header_name.eq_ignore_ascii_case(TRANSFER_ENCODING.as_str())
}

/// The standard hop-by-hop + connection-control header set per RFC 7230 §6.1
/// (Connection options), §6.2 (close/keep-alive), §3.3.1 (TE) and §4.1.2
/// (Trailer), plus the proxy-only `Proxy-Authenticate`/`Proxy-Authorization`
/// (RFC 7230 §6.1 / §6.3). A proxy MUST strip these before forwarding.
pub(crate) fn is_standard_hop_by_hop_header(name: &str) -> bool {
    name.eq_ignore_ascii_case(CONNECTION.as_str())
        || name.eq_ignore_ascii_case("proxy-connection")
        || name.eq_ignore_ascii_case("keep-alive")
        || name.eq_ignore_ascii_case("te")
        || name.eq_ignore_ascii_case("trailer")
        || name.eq_ignore_ascii_case("upgrade")
        || name.eq_ignore_ascii_case("proxy-authenticate")
        || name.eq_ignore_ascii_case("proxy-authorization")
        || name.eq_ignore_ascii_case(crate::AUTOMATION_VERIFICATION_HEADER)
        || name.eq_ignore_ascii_case(crate::AGENT_REQUEST_MARKER_HEADER)
}

/// Parse the comma-separated token list carried by a `Connection` header value
/// (RFC 7230 §6.1). Tokens are returned lower-cased; the value may also be a
/// `close`/`keep-alive` directive, which is harmless to include in the strip
/// set since no header is named `close`.
fn parse_connection_tokens(value: &[u8]) -> Vec<String> {
    // A connection option is a token (RFC 7230 §3.2.6); commas separate them.
    value
        .split(|&b| b == b',')
        .filter_map(|chunk| {
            // Each comma-separated item may carry surrounding whitespace; pick
            // the first non-empty whitespace-delimited token as the option name.
            let token = chunk
                .split(|&b| b.is_ascii_whitespace())
                .find(|t| !t.is_empty())?;
            std::str::from_utf8(token)
                .ok()
                .map(|s| s.to_ascii_lowercase())
        })
        .collect()
}

/// Build the set of header names that must be stripped because either (a) they
/// are named in a `Connection`/`Proxy-Connection` header, or (b) they belong to
/// the standard hop-by-hop set. The caller passes `(name, value)` pairs over
/// which it can iterate; only connection-control values are parsed for tokens.
pub(crate) fn hop_by_hop_strip_set<'a, I, N, V>(pairs: I) -> std::collections::HashSet<String>
where
    I: IntoIterator<Item = (N, V)>,
    N: AsRef<str> + 'a,
    V: AsRef<[u8]> + 'a,
{
    let mut set = std::collections::HashSet::new();
    for (name, value) in pairs {
        let name = name.as_ref();
        if name.eq_ignore_ascii_case(CONNECTION.as_str())
            || name.eq_ignore_ascii_case("proxy-connection")
        {
            for token in parse_connection_tokens(value.as_ref()) {
                set.insert(token);
            }
        }
    }
    // Always include the standard hop-by-hop set so callers can do a single
    // membership check per header.
    for standard in [
        "connection",
        "proxy-connection",
        "keep-alive",
        "te",
        "trailer",
        "upgrade",
        "proxy-authenticate",
        "proxy-authorization",
        crate::AUTOMATION_VERIFICATION_HEADER,
        crate::AGENT_REQUEST_MARKER_HEADER,
    ] {
        set.insert(standard.to_string());
    }
    set
}

/// Decide whether `name` should be stripped as hop-by-hop. For non-WS requests
/// every standard hop-by-hop header plus anything named in `Connection` is
/// stripped. For WS upgrades `Connection`/`Upgrade` are the handshake carriers
/// and must be preserved, so they are excluded here (the standard hop-by-hop
/// remainder — `Keep-Alive`/`TE`/`Trailer`/`Proxy-*` — is still stripped, along
/// with any extra token a peer named in `Connection`).
pub(crate) fn should_strip_hop_by_hop(
    name: &str,
    strip: &std::collections::HashSet<String>,
    is_ws_upgrade: bool,
) -> bool {
    if is_ws_upgrade {
        // Only the WS handshake carriers survive: `Connection` (carries the
        // `Upgrade` connection-option) and `Upgrade` itself. Everything else
        // listed in `Connection` and the rest of the standard hop-by-hop set
        // — including `Proxy-Connection`, `Keep-Alive`, `TE`, `Trailer`,
        // `Proxy-*` — is stripped, even on the upgrade path.
        return !name.eq_ignore_ascii_case(CONNECTION.as_str())
            && !name.eq_ignore_ascii_case("upgrade")
            && strip.contains(&name.to_ascii_lowercase());
    }
    // Non-WS: `connection`/`proxy-connection` are already removed by
    // `should_skip_request_header`; here we strip the rest of the standard set
    // plus anything the peer explicitly listed in `Connection`.
    is_standard_hop_by_hop_header(name) || strip.contains(&name.to_ascii_lowercase())
}

/// Check if headers indicate a WebSocket upgrade request.
pub(crate) fn is_websocket_upgrade(headers: &[httparse::Header<'_>]) -> bool {
    headers.iter().any(|h| {
        h.name.eq_ignore_ascii_case("upgrade") && h.value.eq_ignore_ascii_case(b"websocket")
    })
}

pub(crate) fn build_request_path(url: &Url) -> String {
    match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_session_detail(
    request: &ParsedProxyRequest,
    status_code: u16,
    response_headers: &HeaderMap,
    response_body: &[u8],
    response_body_size_bytes: usize,
    started_at: DateTime<Utc>,
    started_at_instant: Instant,
    timing: ProxyTimingBreakdown,
    response_body_truncated: bool,
    // M2: when true, skip building (and thus decoding) the request/response
    // bodies — `request_body` and `response_body` are set to `None`. Used by
    // the client-cancellation Drop path, where the detail is only a "client
    // disconnected" trace and decoding a large compressed request body
    // synchronously on the dropping worker would stall the runtime.
    skip_bodies: bool,
) -> ProxySessionDetail {
    let id = request.request_id.clone();
    let response_header_entries = build_header_entries_from_map(response_headers);
    let mut summary = build_session_summary(SessionSummaryInput {
        id: id.clone(),
        method: request.method.to_string(),
        host: request.host.clone(),
        path: request.path.clone(),
        protocol: request.protocol.clone(),
        url: request.url.to_string(),
        status_code,
        size_bytes: response_body_size_bytes,
        response_mime_type: response_headers
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
        started_at,
        started_at_instant,
    });
    if let Some(protocol) = crate::grpc_live::application_protocol(&request.headers) {
        summary.application_protocol = protocol.to_string();
    }

    ProxySessionDetail {
        client_address: request.client_address.clone(),
        cookies: build_cookie_entries(&request.request_headers, &response_header_entries),
        id,
        query_params: request.query_params.clone(),
        raw_request_head: Some(request.raw_request.clone()),
        raw_response_head: Some(build_raw_http_head(
            &format!(
                "HTTP/1.1 {} {}",
                status_code,
                StatusCode::from_u16(status_code)
                    .ok()
                    .and_then(|code| code.canonical_reason().map(str::to_string))
                    .unwrap_or_else(|| "Unknown".to_string()),
            ),
            &response_header_entries,
        )),
        request_body: if skip_bodies {
            None
        } else {
            build_body_reference(
                &request.body,
                &request.headers,
                request.body_size_bytes,
                request.body_truncated,
            )
        },
        request_body_state: None,
        request_headers: request.request_headers.clone(),
        response_body: if skip_bodies {
            None
        } else {
            build_body_reference(
                response_body,
                response_headers,
                response_body_size_bytes,
                response_body_truncated,
            )
        },
        response_body_state: None,
        response_headers: response_header_entries,
        map_traces: Vec::new(),
        rewrite_traces: Vec::new(),
        server_ip: None,
        script_traces: Vec::new(),
        summary,
        throttle_traces: Vec::new(),
        tls_cipher_suite: request.tls_cipher_suite.clone(),
        tls_protocol: request.tls_protocol.clone(),
        timing: Some(timing),
        timing_source: None,
        trailers: None,
        h2_stream_id: None,
        // Set by the forwarding path once an upstream connection actually
        // happened; stays None for pending/synthesized sessions.
        via_upstream_proxy: None,
        failure: None,
    }
}

pub(crate) fn build_pending_session_detail(
    request: &ParsedProxyRequest,
    started_at: DateTime<Utc>,
) -> ProxySessionDetail {
    let started_at_text = started_at.to_rfc3339();
    let mut protocol_metadata = infer_protocol_metadata(&request.protocol, request.url.as_str());
    if let Some(protocol) = crate::grpc_live::application_protocol(&request.headers) {
        protocol_metadata.application_protocol = protocol.to_string();
    }

    ProxySessionDetail {
        client_address: request.client_address.clone(),
        cookies: Vec::new(),
        id: request.request_id.clone(),
        query_params: request.query_params.clone(),
        raw_request_head: Some(request.raw_request.clone()),
        raw_response_head: None,
        request_body: build_body_reference(
            &request.body,
            &request.headers,
            request.body_size_bytes,
            request.body_truncated,
        ),
        request_body_state: None,
        request_headers: request.request_headers.clone(),
        response_body: None,
        response_body_state: None,
        response_headers: Vec::new(),
        map_traces: Vec::new(),
        rewrite_traces: Vec::new(),
        server_ip: None,
        script_traces: Vec::new(),
        summary: ProxySessionSummary {
            id: request.request_id.clone(),
            method: request.method.to_string(),
            host: request.host.clone(),
            path: request.path.clone(),
            protocol: request.protocol.clone(),
            scheme: protocol_metadata.scheme,
            http_version: protocol_metadata.http_version,
            transport_protocol: protocol_metadata.transport_protocol,
            application_protocol: protocol_metadata.application_protocol,
            started_at: started_at_text.clone(),
            finished_at: started_at_text,
            duration_ms: 0,
            size_bytes: 0,
            status_code: 0,
            url: request.url.to_string(),
            response_mime_type: None,
            failure: None,
        },
        throttle_traces: Vec::new(),
        tls_cipher_suite: request.tls_cipher_suite.clone(),
        tls_protocol: request.tls_protocol.clone(),
        timing: Some(ProxyTimingBreakdown {
            connect_ms: None,
            connection_reused: None,
            connection_wait_ms: None,
            dns_ms: None,
            request_send_ms: None,
            response_read_ms: None,
            tls_ms: None,
            total_ms: Some(0),
            waiting_ms: None,
        }),
        timing_source: None,
        trailers: None,
        h2_stream_id: None,
        // Set by the forwarding path once an upstream connection actually
        // happened; stays None for pending/synthesized sessions.
        via_upstream_proxy: None,
        failure: None,
    }
}

pub(crate) fn build_header_entries_from_httparse_headers(
    headers: &[httparse::Header<'_>],
) -> Vec<ProxyHeaderEntry> {
    headers
        .iter()
        .map(|header| ProxyHeaderEntry {
            name: header.name.to_string(),
            value: String::from_utf8_lossy(header.value).trim().to_string(),
            is_pseudo: None,
        })
        .collect()
}

pub(crate) fn build_header_entries_from_map(headers: &HeaderMap) -> Vec<ProxyHeaderEntry> {
    headers
        .iter()
        .map(|(name, value)| ProxyHeaderEntry {
            name: name.as_str().to_string(),
            value: value
                .to_str()
                .map(str::to_string)
                .unwrap_or_else(|_| String::from_utf8_lossy(value.as_bytes()).to_string()),
            is_pseudo: None,
        })
        .collect()
}

pub(crate) fn build_query_params(url: &Url) -> Vec<ProxyHeaderEntry> {
    url.query_pairs()
        .map(|(name, value)| ProxyHeaderEntry {
            name: name.into_owned(),
            value: value.into_owned(),
            is_pseudo: None,
        })
        .collect()
}

pub(crate) fn build_cookie_entries(
    request_headers: &[ProxyHeaderEntry],
    response_headers: &[ProxyHeaderEntry],
) -> Vec<ProxyHeaderEntry> {
    request_headers
        .iter()
        .chain(response_headers.iter())
        .filter(|header| {
            header.name.eq_ignore_ascii_case("cookie")
                || header.name.eq_ignore_ascii_case("set-cookie")
        })
        .cloned()
        .collect()
}

/// Decide whether the existing decode attempt proved that the complete outer
/// `Content-Encoding` chain was removed.
///
/// The legacy decoder receives only the first `Content-Encoding` header line
/// (its value may itself be a comma-separated chain, which it splits). That
/// behavior is intentionally preserved so captured body bytes do not change.
/// The provenance is therefore only `decoded` when there is exactly one header
/// line without a comma, its token is non-identity, and the decode attempt
/// succeeded:
/// - no header, an empty value or a single `identity` token -> `identity`;
/// - one comma-free non-identity token, decode succeeded -> `decoded`;
/// - one comma-free non-identity token, decode failed and raw bytes kept ->
///   `undecoded`;
/// - multiple header lines, any comma-merged chain, or an unreadable header
///   value -> `unknown` (the single-layer attempt cannot prove the whole chain
///   was removed, even when the bytes happen to stay unchanged).
fn body_layer_source_for(headers: &HeaderMap, decode_succeeded: bool) -> BodyLayerSource {
    let mut values = headers.get_all(CONTENT_ENCODING).iter();
    let Some(first) = values.next() else {
        return BodyLayerSource::Identity;
    };
    if values.next().is_some() {
        return BodyLayerSource::Unknown;
    }
    let Ok(text) = first.to_str() else {
        return BodyLayerSource::Unknown;
    };
    if text.contains(',') {
        return BodyLayerSource::Unknown;
    }
    let token = text.trim().to_ascii_lowercase();
    if token.is_empty() || token == "identity" {
        return BodyLayerSource::Identity;
    }
    if decode_succeeded {
        BodyLayerSource::Decoded
    } else {
        BodyLayerSource::Undecoded
    }
}

pub(crate) fn build_body_reference(
    body: &[u8],
    headers: &HeaderMap,
    size_bytes: usize,
    truncated: bool,
) -> Option<ProxyBodyReference> {
    // An empty captured payload is normally "no body". The one exception is a
    // truncated capture with a known full size: an upstream may answer an
    // oversized upload before any request-body byte is polled (P1-2), and the
    // session must still expose `requestBody` with the declared `sizeBytes`
    // and `truncated: true` instead of looking like a bodyless request.
    if body.is_empty() && !(truncated && size_bytes > 0) {
        return None;
    }

    let mime_type = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or(value).trim().to_string())
        .filter(|value| !value.is_empty());
    // Preserve the historical single-header decode input exactly: only the
    // first `Content-Encoding` line is passed to `decode_body_bytes`.
    let content_encoding = headers
        .get(CONTENT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty());

    // Decode the full body before generating text so compressed streams are never broken.
    let decoded = decode_body_bytes(body, content_encoding.as_deref());
    let body_layer_source = body_layer_source_for(headers, decoded.is_some());
    let decoded_body = decoded.unwrap_or_else(|| body.to_vec());

    let render_as_text = should_render_body_as_text(&decoded_body);

    Some(ProxyBodyReference::from_decoded_bytes(
        decoded_body,
        mime_type,
        size_bytes,
        truncated,
        render_as_text,
        Some(body_layer_source),
    ))
}

#[allow(dead_code)]
pub(crate) fn build_body_reference_from_decoded(
    decoded_body: Vec<u8>,
    content_type_header: Option<&HeaderValue>,
    size_bytes: usize,
    truncated: bool,
) -> Option<ProxyBodyReference> {
    if decoded_body.is_empty() && size_bytes == 0 {
        return None;
    }

    let mime_type = content_type_header
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or(value).trim().to_string())
        .filter(|value| !value.is_empty());

    let render_as_text = should_render_body_as_text(&decoded_body);

    Some(ProxyBodyReference::from_decoded_bytes(
        decoded_body,
        mime_type,
        size_bytes,
        truncated,
        render_as_text,
        None,
    ))
}

/// Whether the body can be exposed as `inlineText`.
///
/// The MIME type is intentionally not consulted. A `text/html; charset=gbk`
/// (or Latin-1 / Shift-JIS) body is not valid UTF-8, and rendering it with
/// `String::from_utf8_lossy` turns every non-ASCII byte into U+FFFD while the
/// serializer still reports `encoding: "utf-8"` — the Inspector shows mojibake
/// and HAR exports contain text that cannot be restored (P2-1). Such bodies
/// fall back to `base64Text`, as `docs/API_SPEC.md` requires. Valid UTF-8 is
/// still rendered regardless of the declared MIME type, preserving the previous
/// behaviour for e.g. `application/octet-stream` bodies that are plain text.
pub(crate) fn should_render_body_as_text(body: &[u8]) -> bool {
    std::str::from_utf8(body).is_ok()
}

// The decode implementation lives in `http_io/body_decode.rs` and is pulled
// in verbatim via `include!` (NOT a module) so `benches/body_decompress.rs`
// can include the same source and benchmark the crate's own decode path
// without exposing it in the public API. The included file relies on this
// scope's imports (flate2 / brotli / std::io) and on BROTLI_BUFFER_SIZE.
include!("http_io/body_decode.rs");

pub(crate) fn build_raw_http_head(start_line: &str, headers: &[ProxyHeaderEntry]) -> String {
    let mut raw_message = String::new();
    raw_message.push_str(start_line);
    raw_message.push_str("\r\n");

    for header in headers {
        raw_message.push_str(&header.name);
        raw_message.push_str(": ");
        raw_message.push_str(&header.value);
        raw_message.push_str("\r\n");
    }

    raw_message.push_str("\r\n");
    raw_message
}

pub(crate) struct SessionSummaryInput {
    pub(crate) id: String,
    pub(crate) method: String,
    pub(crate) host: String,
    pub(crate) path: String,
    pub(crate) protocol: String,
    pub(crate) url: String,
    pub(crate) status_code: u16,
    pub(crate) size_bytes: usize,
    pub(crate) response_mime_type: Option<String>,
    pub(crate) started_at: DateTime<Utc>,
    pub(crate) started_at_instant: Instant,
}

pub(crate) fn build_session_summary(input: SessionSummaryInput) -> ProxySessionSummary {
    let SessionSummaryInput {
        id,
        method,
        host,
        path,
        protocol,
        url,
        status_code,
        size_bytes,
        response_mime_type,
        started_at,
        started_at_instant,
    } = input;
    let protocol_metadata = infer_protocol_metadata(&protocol, &url);

    ProxySessionSummary {
        id,
        method,
        host,
        path,
        protocol,
        scheme: protocol_metadata.scheme,
        http_version: protocol_metadata.http_version,
        transport_protocol: protocol_metadata.transport_protocol,
        application_protocol: protocol_metadata.application_protocol,
        started_at: started_at.to_rfc3339(),
        finished_at: Utc::now().to_rfc3339(),
        duration_ms: started_at_instant.elapsed().as_millis(),
        size_bytes,
        status_code,
        url,
        response_mime_type,
        failure: None,
    }
}

/// Bounded write for pre-tunnel responses: the CONNECT 200 answer and the
/// plaintext error responses below. These run before the relay loop takes
/// over, so an unbounded write would pin this connection's permit forever on
/// a peer that advertises a zero window (P0-2 residual entry). The payloads
/// are a few hundred bytes, so a total cap is sufficient.
pub(crate) async fn write_pre_tunnel_bytes<S: AsyncWriteExt + Unpin>(
    stream: &mut S,
    bytes: &[u8],
) -> Result<(), String> {
    let deadline =
        tokio::time::Instant::now() + crate::timeout_for(crate::TimeoutKind::PreTunnelWrite);
    match tokio::time::timeout_at(deadline, stream.write_all(bytes)).await {
        Ok(result) => result.map_err(map_io_error)?,
        Err(_) => {
            return Err(format!(
                "pre-tunnel response write timed out after {}ms",
                crate::timeout_for(crate::TimeoutKind::PreTunnelWrite).as_millis()
            ))
        }
    }
    match tokio::time::timeout_at(deadline, stream.flush()).await {
        Ok(result) => result.map_err(map_io_error)?,
        Err(_) => {
            return Err(format!(
                "pre-tunnel response flush timed out after {}ms",
                crate::timeout_for(crate::TimeoutKind::PreTunnelWrite).as_millis()
            ))
        }
    }
    Ok(())
}

pub(crate) async fn write_plain_text_response<S: AsyncReadExt + AsyncWriteExt + Unpin>(
    stream: &mut S,
    status_code: StatusCode,
    message: &str,
) -> Result<(), String> {
    let reason = status_code.canonical_reason().unwrap_or("Unknown");
    let response = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status_code.as_u16(),
        message.len(),
        message
    );

    write_pre_tunnel_bytes(stream, response.as_bytes()).await
}

// ---------------------------------------------------------------------------
// HTTP response trailers
// ---------------------------------------------------------------------------

/// Whether a field name is illegal in an HTTP trailer (RFC 9110 §6.5.1 plus
/// HTTP/2 pseudo-headers). The same filter applies to HTTP/1.1 and HTTP/2 —
/// a pseudo-header or connection-specific field in an h2 trailers frame can
/// make the stream fail at the client.
pub(crate) fn is_forbidden_trailer_field(name: &str) -> bool {
    if name.starts_with(':') {
        return true;
    }
    const FORBIDDEN: &[&str] = &[
        // Framing and connection-specific fields.
        "connection",
        "keep-alive",
        "proxy-connection",
        "transfer-encoding",
        "upgrade",
        "te",
        "trailer",
        "content-length",
        // Routing.
        "host",
        // Request modifiers / conditionals / auth.
        "cache-control",
        "max-forwards",
        "expect",
        "range",
        "if-match",
        "if-none-match",
        "if-modified-since",
        "if-unmodified-since",
        "if-range",
        "authorization",
        "proxy-authenticate",
        "proxy-authorization",
        "www-authenticate",
        // Payload processing / response control.
        "content-encoding",
        "content-type",
        "content-range",
        "location",
        "retry-after",
    ];
    FORBIDDEN
        .iter()
        .any(|forbidden| name.eq_ignore_ascii_case(forbidden))
}

/// Trailer fields that describe the integrity/signature of the original body
/// and become invalid once a rule changes that body.
pub(crate) fn is_integrity_trailer_field(name: &str) -> bool {
    const INTEGRITY: &[&str] = &[
        "content-md5",
        "digest",
        "content-digest",
        "repr-digest",
        "etag",
        "signature",
        "signature-input",
    ];
    INTEGRITY
        .iter()
        .any(|field| name.eq_ignore_ascii_case(field))
}

/// Sanitize a trailer header map for forwarding and session capture.
///
/// Returns the legal trailers plus the names that were dropped. `strip_integrity`
/// removes body-integrity/signature fields after a rule changes the body.
pub(crate) fn sanitize_trailer_headers(
    trailers: &HeaderMap,
    strip_integrity: bool,
) -> (HeaderMap, Vec<ProxyHeaderEntry>, Vec<String>) {
    let mut sanitized = HeaderMap::new();
    let mut removed = Vec::new();
    for (name, value) in trailers {
        let name_str = name.as_str();
        if is_forbidden_trailer_field(name_str)
            || (strip_integrity && is_integrity_trailer_field(name_str))
        {
            removed.push(name_str.to_string());
            continue;
        }
        if let (Ok(header_name), Ok(header_value)) = (
            HeaderName::from_bytes(name_str.as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            sanitized.append(header_name, header_value);
        } else {
            removed.push(name_str.to_string());
        }
    }
    let entries = build_header_entries_from_map(&sanitized);
    (sanitized, entries, removed)
}

/// Sanitize trailer entries for forwarding/session capture. Returns the legal
/// entries and the removed names.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn sanitize_trailer_entries(
    trailers: &[ProxyHeaderEntry],
    strip_integrity: bool,
) -> (Vec<ProxyHeaderEntry>, Vec<String>) {
    let mut sanitized = Vec::new();
    let mut removed = Vec::new();
    for entry in trailers {
        if is_forbidden_trailer_field(&entry.name)
            || (strip_integrity && is_integrity_trailer_field(&entry.name))
            || is_pseudo_header_name(&entry.name)
            || HeaderName::from_bytes(entry.name.as_bytes()).is_err()
            || HeaderValue::from_bytes(entry.value.as_bytes()).is_err()
        {
            removed.push(entry.name.clone());
            continue;
        }
        sanitized.push(entry.clone());
    }
    (sanitized, removed)
}

/// Trailer field names declared by an upstream `Trailer` response header,
/// parsed case-insensitively, deduplicated, and filtered to legal trailer
/// fields. Used to build the HTTP/1.1 `Trailer` declaration when the response
/// head must be sent before the trailers arrive.
pub(crate) fn declared_trailer_names(headers: &HeaderMap) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for value in headers.get_all("trailer").iter() {
        let Ok(text) = value.to_str() else { continue };
        for token in text.split(',') {
            let name = token.trim();
            if name.is_empty()
                || is_forbidden_trailer_field(name)
                || HeaderName::from_bytes(name.as_bytes()).is_err()
            {
                continue;
            }
            if !names
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(name))
            {
                names.push(name.to_string());
            }
        }
    }
    names
}

/// Whether the client request advertised support for trailers on an HTTP/1.1
/// response (`TE: trailers`). HTTP/2 clients do not need this negotiation.
pub(crate) fn client_accepts_trailers(request: &ParsedProxyRequest) -> bool {
    let token_matches = |value: &str| {
        value
            .split(',')
            .any(|token| token.trim().eq_ignore_ascii_case("trailers"))
    };
    request
        .request_headers
        .iter()
        .filter(|entry| entry.name.eq_ignore_ascii_case("te"))
        .any(|entry| token_matches(&entry.value))
        || request
            .headers
            .get_all("te")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .any(token_matches)
}

pub(crate) fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|index| index + 4)
}

pub(crate) fn map_io_error(error: io::Error) -> String {
    format!("stream IO failure: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// P0-2 residual: pre-tunnel writes (the CONNECT 200 answer and plaintext
    /// error responses) must not hang forever on a peer that stops reading.
    /// A duplex buffer smaller than the response makes the write block
    /// deterministically; the write must return a timeout error instead of
    /// pinning the connection permit.
    #[tokio::test]
    async fn pre_tunnel_response_writes_are_bounded_when_the_peer_stops_reading() {
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard = crate::override_timeout_for_test(
            crate::TimeoutKind::PreTunnelWrite,
            std::time::Duration::from_millis(50),
        );
        let (mut client, _peer) = tokio::io::duplex(64);

        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            write_plain_text_response(&mut client, StatusCode::BAD_GATEWAY, &"x".repeat(256)),
        )
        .await;

        let error = result
            .expect(
                "the bounded write must return an error instead of hanging on a \
             non-reading peer",
            )
            .expect_err("a blocked pre-tunnel write must fail with a timeout error");
        assert!(
            error.to_lowercase().contains("timed out"),
            "expected a timeout error, got: {error}"
        );
    }

    // -----------------------------------------------------------------------
    // should_render_body_as_text (P2-1)
    // -----------------------------------------------------------------------

    // Valid UTF-8 is rendered regardless of the declared MIME type.
    proptest! {
        #[test]
        fn valid_utf8_body_is_rendered(body in ".*") {
            prop_assert!(should_render_body_as_text(body.as_bytes()));
        }
    }

    // A text/* body that is not valid UTF-8 must not be rendered: doing so would
    // replace every non-ASCII byte with U+FFFD and still label it utf-8.
    #[test]
    fn non_utf8_text_body_falls_back_to_base64() {
        let mut gbk = b"<title>".to_vec();
        gbk.extend_from_slice(&[0xD6, 0xD0, 0xCE, 0xC4]); // GBK "中文"
        gbk.extend_from_slice(b"</title>");
        assert!(!should_render_body_as_text(&gbk));
    }

    proptest! {
        #[test]
        fn invalid_utf8_body_is_never_rendered(extra in prop::collection::vec(any::<u8>(), 0..50)) {
            let mut body = vec![0xff, 0xfe];
            body.extend_from_slice(&extra);
            prop_assert!(!should_render_body_as_text(&body));
        }
    }

    // -----------------------------------------------------------------------
    // P4: find_header_end
    // -----------------------------------------------------------------------

    // P4-1: Buffer containing \r\n\r\n -> Some(n) where buffer[n-4..n] == b"\r\n\r\n"
    proptest! {
        #[test]
        fn finds_header_end_marker(prefix in "[^\r]{0,50}", suffix in ".*") {
            let mut buffer = prefix.into_bytes();
            buffer.extend_from_slice(b"\r\n\r\n");
            buffer.extend_from_slice(suffix.as_bytes());
            let result = find_header_end(&buffer);
            prop_assert!(result.is_some());
            let n = result.unwrap();
            prop_assert_eq!(&buffer[n - 4..n], b"\r\n\r\n");
        }
    }

    // P4-2: Buffer without \r\n\r\n -> None (no CR means no CRLF CRLF)
    proptest! {
        #[test]
        fn no_header_end_returns_none(content in "[^\r]{0,50}") {
            let buffer = content.into_bytes();
            prop_assert!(find_header_end(&buffer).is_none());
        }
    }

    // -----------------------------------------------------------------------
    // P5: should_skip_request_header
    // -----------------------------------------------------------------------

    // P5-1: Known skip headers in ANY case variation -> true
    proptest! {
        #[test]
        fn host_skip_in_any_case(bits: u8) {
            for name in &["host", "connection", "proxy-connection", "content-length", "transfer-encoding"] {
                let mixed: String = name.chars().enumerate().map(|(i, c): (usize, char)| {
                    if (bits >> (i % 8)) & 1 == 0 { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }
                }).collect();
                prop_assert!(should_skip_request_header(&mixed), "header {:?} should be skipped", mixed);
            }
        }
    }

    // P5-2: Random header names (filtered) -> false
    proptest! {
        #[test]
        fn unknown_headers_are_not_skipped(name in "x-[a-zA-Z0-9-]+") {
            let lower = name.to_ascii_lowercase();
            prop_assume!(!matches!(
                lower.as_str(),
                "host" | "connection" | "proxy-connection" | "content-length" | "transfer-encoding"
            ));
            prop_assert!(!should_skip_request_header(&name));
        }
    }

    // -----------------------------------------------------------------------
    // P7: resolve_target_url
    // -----------------------------------------------------------------------

    // P7-1: Absolute URLs -> Ok(original_value)
    proptest! {
        #[test]
        fn absolute_url_returns_ok(path in "[a-zA-Z0-9/._-]+") {
            for prefix in &["http://", "https://", "ws://", "wss://"] {
                let url = format!("{prefix}example.com/{path}");
                let result = resolve_target_url(&url, &[]);
                prop_assert_eq!(result, Ok(url.clone()));
            }
        }
    }

    // P7-2: Origin-form path + Host header -> Ok("http://{host}{path}")
    proptest! {
        #[test]
        fn origin_form_with_host_returns_full_url(
            path in "/[a-zA-Z0-9/._-]+",
            host in "[a-zA-Z0-9.-]+"
        ) {
            let headers = [httparse::Header {
                name: "Host",
                value: host.as_bytes(),
            }];
            let result = resolve_target_url(&path, &headers);
            prop_assert_eq!(result, Ok(format!("http://{host}{path}")));
        }
    }

    // P7-3: Origin-form without Host header -> Err
    proptest! {
        #[test]
        fn origin_form_without_host_returns_err(path in "/[a-zA-Z0-9/._-]+") {
            let result = resolve_target_url(&path, &[]);
            prop_assert!(result.is_err());
        }
    }

    // -----------------------------------------------------------------------
    // H2: hop-by-hop / Connection-listed header stripping (RFC 7230 §6.1)
    // -----------------------------------------------------------------------

    #[test]
    fn parse_connection_tokens_handles_commas_and_whitespace() {
        let tokens = parse_connection_tokens(b"keep-alive, X-Foo,bar");
        assert_eq!(tokens, vec!["keep-alive", "x-foo", "bar"]);

        // Extra whitespace and tabs are tolerated; empty items are dropped.
        let tokens = parse_connection_tokens(b"  close  ,  ,\tUpgrade ");
        assert_eq!(tokens, vec!["close", "upgrade"]);
    }

    #[test]
    fn controlled_verification_marker_is_local_to_the_proxy() {
        let header = ProxyHeaderEntry {
            name: crate::AUTOMATION_VERIFICATION_HEADER.to_owned(),
            value: "1".to_owned(),
            is_pseudo: None,
        };
        let outgoing = build_upstream_headers_from_entries(&[header]).unwrap();
        assert!(!outgoing.contains_key(crate::AUTOMATION_VERIFICATION_HEADER));
    }

    #[test]
    fn agent_request_marker_is_local_to_the_proxy() {
        let header = ProxyHeaderEntry {
            name: crate::AGENT_REQUEST_MARKER_HEADER.to_owned(),
            value: "request-1".to_owned(),
            is_pseudo: None,
        };
        let outgoing = build_upstream_headers_from_entries(&[header]).unwrap();
        assert!(!outgoing.contains_key(crate::AGENT_REQUEST_MARKER_HEADER));
    }

    #[test]
    fn hop_by_hop_strip_set_collects_connection_listed_and_standard() {
        let pairs = vec![
            ("connection", "keep-alive, X-Foo".as_bytes()),
            ("x-bar", b"ignored"),
        ];
        let set = hop_by_hop_strip_set(pairs);
        // Connection-listed token captured.
        assert!(set.contains("x-foo"));
        // Standard set always present.
        for standard in [
            "connection",
            "proxy-connection",
            "keep-alive",
            "te",
            "trailer",
            "upgrade",
            "proxy-authenticate",
            "proxy-authorization",
        ] {
            assert!(set.contains(standard), "expected {standard} in strip set");
        }
    }

    #[test]
    fn is_standard_hop_by_hop_header_recognises_canonical_set() {
        for name in &[
            "connection",
            "Connection",
            "PROXY-CONNECTION",
            "keep-alive",
            "te",
            "Trailer",
            "upgrade",
            "proxy-authenticate",
            "proxy-authorization",
        ] {
            assert!(
                is_standard_hop_by_hop_header(name),
                "{name} should be standard hop-by-hop"
            );
        }
        // Random headers are not standard hop-by-hop.
        assert!(!is_standard_hop_by_hop_header("x-custom"));
        assert!(!is_standard_hop_by_hop_header("content-type"));
    }

    #[test]
    fn build_upstream_headers_strips_connection_listed_token() {
        // `Connection: keep-alive, x-foo` plus an `x-foo` header: after H2 the
        // proxy must NOT forward `x-foo` (RFC 7230 §6.1). `x-keep` (not listed)
        // must survive.
        let raw = b"GET / HTTP/1.1\r\n\
                    Host: example.com\r\n\
                    Connection: keep-alive, x-foo\r\n\
                    x-foo: bar\r\n\
                    x-keep: 1\r\n\
                    \r\n";
        let mut headers = [httparse::EMPTY_HEADER; 16];
        let mut req = httparse::Request::new(&mut headers);
        req.parse(raw).unwrap();
        let map = build_upstream_headers(req.headers).unwrap();
        assert!(
            map.get("x-foo").is_none(),
            "x-foo listed in Connection must be stripped"
        );
        assert_eq!(map.get("x-keep").unwrap().to_str().unwrap(), "1");
    }

    #[test]
    fn build_upstream_headers_strips_standard_hop_by_hop() {
        let raw = b"GET / HTTP/1.1\r\n\
                    Host: example.com\r\n\
                    Keep-Alive: timeout=5\r\n\
                    Proxy-Authenticate: Basic\r\n\
                    x-survive: 1\r\n\
                    \r\n";
        let mut headers = [httparse::EMPTY_HEADER; 16];
        let mut req = httparse::Request::new(&mut headers);
        req.parse(raw).unwrap();
        let map = build_upstream_headers(req.headers).unwrap();
        assert!(map.get("keep-alive").is_none());
        assert!(map.get("proxy-authenticate").is_none());
        assert_eq!(map.get("x-survive").unwrap().to_str().unwrap(), "1");
    }

    #[test]
    fn build_upstream_headers_from_entries_strips_pseudo_headers() {
        // Replayed/composed h2 sessions carry `:method`/`:path`/`:scheme`/
        // `:authority` as header entries. They must be stripped when building an
        // outgoing HeaderMap — `:` is not a valid HTTP/1.1 header-name token
        // (RFC 7230), so `HeaderName::from_bytes` would reject them and the
        // build would hard-fail (the Compose/Replay "invalid header name
        // ':method'" bug).
        let entries = vec![
            ProxyHeaderEntry {
                name: ":method".to_string(),
                value: "GET".to_string(),
                is_pseudo: Some(true),
            },
            ProxyHeaderEntry {
                name: ":path".to_string(),
                value: "/x".to_string(),
                is_pseudo: Some(true),
            },
            ProxyHeaderEntry {
                name: ":scheme".to_string(),
                value: "https".to_string(),
                is_pseudo: Some(true),
            },
            ProxyHeaderEntry {
                name: ":authority".to_string(),
                value: "ex.com".to_string(),
                is_pseudo: Some(true),
            },
            // A `:`-prefixed name even without the `is_pseudo` flag must be
            // stripped (defensive: the leading colon is what makes it illegal).
            ProxyHeaderEntry {
                name: ":custom".to_string(),
                value: "v".to_string(),
                is_pseudo: None,
            },
            ProxyHeaderEntry {
                name: "x-real".to_string(),
                value: "1".to_string(),
                is_pseudo: None,
            },
        ];
        let map = build_upstream_headers_from_entries(&entries).unwrap();
        let leaked: Vec<_> = map.keys().filter(|k| k.as_str().starts_with(':')).collect();
        assert!(
            leaked.is_empty(),
            "pseudo-headers leaked into outgoing map: {leaked:?}"
        );
        assert_eq!(map.keys().count(), 1, "only x-real should survive");
        assert_eq!(map.get("x-real").unwrap().to_str().unwrap(), "1");
    }

    #[test]
    fn build_upstream_headers_preserves_ws_handshake() {
        // A WS upgrade must keep `Connection: Upgrade` and `Upgrade: websocket`
        // but still strip a peer-listed custom token AND `Proxy-Connection`
        // (only the two handshake carriers survive the upgrade path).
        let raw = b"GET / HTTP/1.1\r\n\
                    Host: example.com\r\n\
                    Connection: Upgrade, x-foo\r\n\
                    Proxy-Connection: keep-alive\r\n\
                    Upgrade: websocket\r\n\
                    x-foo: bar\r\n\
                    Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                    \r\n";
        let mut headers = [httparse::EMPTY_HEADER; 16];
        let mut req = httparse::Request::new(&mut headers);
        req.parse(raw).unwrap();
        let map = build_upstream_headers(req.headers).unwrap();
        // Handshake headers preserved.
        let conn = map.get("connection").unwrap().to_str().unwrap();
        assert!(
            conn.eq_ignore_ascii_case("upgrade, x-foo") || conn.eq_ignore_ascii_case("upgrade")
        );
        assert_eq!(map.get("upgrade").unwrap().to_str().unwrap(), "websocket");
        // Custom listed token still stripped even on the WS path.
        assert!(map.get("x-foo").is_none());
        // Proxy-Connection is NOT a handshake carrier and must be stripped on
        // the upgrade path too (regression guard for the WS-branch fix).
        assert!(
            map.get("proxy-connection").is_none(),
            "Proxy-Connection must be stripped on the WS upgrade path"
        );
    }

    // -----------------------------------------------------------------------
    // L2: decode_body_bytes — deflate
    // -----------------------------------------------------------------------

    fn encode_zlib(plain: &[u8]) -> Vec<u8> {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(plain).unwrap();
        encoder.finish().unwrap()
    }

    fn encode_raw_deflate(plain: &[u8]) -> Vec<u8> {
        use flate2::write::DeflateEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(plain).unwrap();
        encoder.finish().unwrap()
    }

    fn encode_gzip(plain: &[u8]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write;
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(plain).unwrap();
        encoder.finish().unwrap()
    }

    // L2-1: zlib-wrapped deflate (standard servers) still decodes
    #[test]
    fn decode_body_bytes_deflate_zlib_wrapped() {
        let plain = b"{\"hello\":\"deflate\"}";
        let encoded = encode_zlib(plain);
        let decoded = decode_body_bytes(&encoded, Some("deflate"));
        assert_eq!(decoded.as_deref(), Some(plain.as_slice()));
    }

    // L2-2: raw deflate (no zlib header) decodes via fallback (L2)
    #[test]
    fn decode_body_bytes_deflate_raw_fallback() {
        let plain = b"raw-deflate-body-from-some-servers";
        let encoded = encode_raw_deflate(plain);
        // Sanity: raw deflate must NOT begin with a zlib header (0x78).
        assert_ne!(encoded.first().copied(), Some(0x78));
        let decoded = decode_body_bytes(&encoded, Some("deflate"));
        assert_eq!(decoded.as_deref(), Some(plain.as_slice()));
    }

    // L2-2b: raw deflate large payload (>4x compression) round-trips exactly.
    // The old manual-loop raw_deflate_decode re-fed the full input slice on
    // every iteration, corrupting output once the initial 4x spare capacity
    // was exceeded. This fixture compresses well beyond 4x, so the old code
    // produced ~2.1x the plaintext with duplicated bytes (first divergence
    // around byte 33k). RED on the old code, GREEN on the DeflateDecoder fix.
    #[test]
    fn decode_body_bytes_raw_deflate_large_payload_roundtrips() {
        // Repetitive plaintext that compresses >>4x — exercises the
        // multi-iteration path the old manual-loop corrupted.
        let plain: Vec<u8> = (0..200_000).map(|i| (i % 7) as u8).collect();
        let encoded = encode_raw_deflate(&plain);
        assert!(
            encoded.len() * 4 < plain.len(),
            "fixture must exceed old spare capacity (encoded={}, plain={})",
            encoded.len(),
            plain.len()
        );

        let decoded = decode_body_bytes(&encoded, Some("deflate")).expect("raw deflate decodes");
        assert_eq!(
            decoded, plain,
            "raw deflate large payload must round-trip exactly"
        );
    }

    // L2-3: mixed-case / whitespace encoding string still routes to deflate arm
    #[test]
    fn decode_body_bytes_deflate_case_insensitive() {
        let plain = b"case-insensitive";
        let encoded = encode_raw_deflate(plain);
        let decoded = decode_body_bytes(&encoded, Some("  DeFLATE "));
        assert_eq!(decoded.as_deref(), Some(plain.as_slice()));
    }

    // -----------------------------------------------------------------------
    // Body-decompression output cap (zip-bomb guard)
    // -----------------------------------------------------------------------

    // Boundary: an output of exactly `limit` bytes is a successful decode; only
    // output that would exceed the limit is rejected.
    #[test]
    fn read_decoded_bounded_accepts_output_at_the_limit() {
        let payload = [b'a'; 8];
        let decoded = read_decoded_bounded(Cursor::new(&payload[..]), 8);
        assert_eq!(decoded.as_deref(), Some(payload.as_slice()));
    }

    // One byte over the limit fails the decode instead of returning a truncated
    // prefix, so a partial expansion can never be surfaced — or written back by
    // a rewrite/script rule — as if it were the whole body.
    #[test]
    fn read_decoded_bounded_rejects_output_over_the_limit() {
        let payload = [b'a'; 9];
        assert_eq!(read_decoded_bounded(Cursor::new(&payload[..]), 8), None);
    }

    // End-to-end zip bomb: a tiny gzip wire body that expands past the cap must
    // be reported as undecodable (callers fall back to the raw bytes) rather
    // than allocating the expansion.
    #[test]
    fn decode_body_bytes_rejects_expansion_over_the_cap() {
        let expansion = vec![0u8; MAX_DECOMPRESSED_BODY_BYTES + 1];
        let encoded = encode_gzip(&expansion);
        assert!(
            encoded.len() < 1024 * 1024,
            "fixture must stay a small wire body (encoded={})",
            encoded.len()
        );

        assert_eq!(decode_body_bytes(&encoded, Some("gzip")), None);
    }

    #[test]
    fn content_encoding_chain_collects_all_header_lines() {
        let mut single = HeaderMap::new();
        single.insert(CONTENT_ENCODING, HeaderValue::from_static("identity, gzip"));
        assert_eq!(content_encoding_chain(&single).as_deref(), Some("gzip"));
        let mut multi = HeaderMap::new();
        multi.append(CONTENT_ENCODING, HeaderValue::from_static("identity"));
        multi.append(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        assert_eq!(
            content_encoding_chain(&multi),
            content_encoding_chain(&single)
        );
        let mut identity_only = HeaderMap::new();
        identity_only.insert(CONTENT_ENCODING, HeaderValue::from_static("identity"));
        assert!(content_encoding_chain(&identity_only).is_none());
    }

    #[test]
    fn trailer_sanitization_removes_pseudo_and_forbidden_fields_for_all_protocols() {
        let mut headers = HeaderMap::new();
        headers.insert("grpc-status", HeaderValue::from_static("0"));
        headers.insert("grpc-message", HeaderValue::from_static("ok"));
        headers.insert("connection", HeaderValue::from_static("close"));
        headers.insert("content-length", HeaderValue::from_static("12"));
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        headers.insert("host", HeaderValue::from_static("example.com"));
        headers.insert("digest", HeaderValue::from_static("sha-256=stale"));
        let (sanitized, entries, removed) = sanitize_trailer_headers(&headers, false);
        assert_eq!(sanitized.get("grpc-status").unwrap(), "0");
        assert_eq!(sanitized.get("grpc-message").unwrap(), "ok");
        for forbidden in ["connection", "content-length", "content-type", "host"] {
            assert!(
                !sanitized.contains_key(forbidden),
                "{forbidden} must be removed"
            );
            assert!(removed.iter().any(|name| name == forbidden));
        }
        assert!(
            sanitized.contains_key("digest"),
            "integrity kept when body unchanged"
        );
        assert!(entries.iter().any(|entry| entry.name == "grpc-status"));

        let entries = vec![
            ProxyHeaderEntry {
                name: ":path".to_string(),
                value: "/x".to_string(),
                is_pseudo: Some(true),
            },
            ProxyHeaderEntry {
                name: "grpc-status".to_string(),
                value: "0".to_string(),
                is_pseudo: None,
            },
            ProxyHeaderEntry {
                name: "digest".to_string(),
                value: "sha-256=stale".to_string(),
                is_pseudo: None,
            },
        ];
        let (sanitized_entries, removed) = sanitize_trailer_entries(&entries, true);
        assert_eq!(sanitized_entries.len(), 1);
        assert_eq!(sanitized_entries[0].name, "grpc-status");
        assert!(removed.contains(&":path".to_string()));
        assert!(removed.contains(&"digest".to_string()));
    }

    #[test]
    fn client_accepts_trailers_parses_te_tokens() {
        let request = &mut test_parsed_request_with_te("gzip, TRAILERS");
        assert!(client_accepts_trailers(request));
        let request = &mut test_parsed_request_with_te("deflate");
        assert!(!client_accepts_trailers(request));
    }

    fn test_parsed_request_with_te(value: &str) -> ParsedProxyRequest {
        let mut request = ParsedProxyRequest {
            body: Vec::new(),
            body_size_bytes: 0,
            body_truncated: false,
            client_address: None,
            headers: HeaderMap::new(),
            host: "example.com".to_string(),
            method: Method::GET,
            path: "/".to_string(),
            protocol: "http".to_string(),
            query_params: Vec::new(),
            raw_request: String::new(),
            request_headers: vec![ProxyHeaderEntry {
                name: "te".to_string(),
                value: value.to_string(),
                is_pseudo: None,
            }],
            request_id: "te-test".to_string(),
            url: Url::parse("http://example.com/").unwrap(),
            tls_cipher_suite: None,
            tls_protocol: None,
        };
        request.headers = build_upstream_headers_from_entries(&request.request_headers).unwrap();
        request
    }

    // The cap must not disturb the normal path: a compressed body that decodes
    // well below it still round-trips exactly.
    #[test]
    fn decode_body_bytes_decodes_concatenated_gzip_members() {
        let mut encoded = encode_gzip(b"first-member|");
        encoded.extend_from_slice(&encode_gzip(b"second-member"));
        let decoded = decode_body_bytes(&encoded, Some("gzip")).expect("multi-member gzip decodes");
        assert_eq!(decoded, b"first-member|second-member");
    }

    #[test]
    fn decode_body_bytes_gzip_roundtrips_under_the_cap() {
        let plain: Vec<u8> = (0..100_000u32).flat_map(|i| i.to_le_bytes()).collect();
        let encoded = encode_gzip(&plain);

        let decoded = decode_body_bytes(&encoded, Some("gzip")).expect("gzip decodes");
        assert_eq!(decoded, plain);
    }

    // -----------------------------------------------------------------------
    // Body layer provenance (HTTP Content-Encoding removal)
    // -----------------------------------------------------------------------

    fn body_headers(encodings: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        for encoding in encodings {
            headers.append(
                CONTENT_ENCODING,
                HeaderValue::from_str(encoding).expect("valid test header"),
            );
        }
        headers
    }

    #[test]
    fn build_body_reference_marks_missing_or_identity_encoding_as_identity() {
        let plain = b"plain body";

        let reference = build_body_reference(plain, &body_headers(&[]), plain.len(), false)
            .expect("non-empty body yields a reference");
        assert_eq!(reference.body_layer_source, Some(BodyLayerSource::Identity));
        assert_eq!(reference.inline_text().as_deref(), Some("plain body"));
        assert_eq!(reference.read_bytes().unwrap(), plain);

        let reference =
            build_body_reference(plain, &body_headers(&["  IDENTITY "]), plain.len(), false)
                .expect("non-empty body yields a reference");
        assert_eq!(reference.body_layer_source, Some(BodyLayerSource::Identity));
        assert_eq!(reference.inline_text().as_deref(), Some("plain body"));
        assert_eq!(reference.read_bytes().unwrap(), plain);

        // An empty body still means "no body reference" even with a declared
        // encoding; the state column, not the reference, records emptiness.
        assert!(build_body_reference(b"", &body_headers(&["gzip"]), 0, false).is_none());
    }

    #[test]
    fn build_body_reference_marks_successful_single_encoding_decode_as_decoded() {
        let plain = b"{\"grpc\":true}";
        let encoded = encode_gzip(plain);
        let reference =
            build_body_reference(&encoded, &body_headers(&["gzip"]), encoded.len(), false)
                .expect("non-empty body yields a reference");

        assert_eq!(reference.body_layer_source, Some(BodyLayerSource::Decoded));
        assert_eq!(reference.read_bytes().unwrap(), plain);
        assert_eq!(reference.inline_text().as_deref(), Some("{\"grpc\":true}"));
        // Byte output still matches the legacy decoder exactly.
        assert_eq!(
            reference.read_bytes().unwrap(),
            decode_body_bytes(&encoded, Some("gzip")).unwrap()
        );
    }

    #[test]
    fn build_body_reference_marks_failed_decode_undecoded_and_keeps_raw_bytes() {
        // A single non-identity encoding whose decode attempt fails keeps the
        // raw bytes, and the source says so instead of claiming decoded.
        let corrupt_gzip = b"\x1f\x8bnot-a-gzip-stream";
        let reference = build_body_reference(
            corrupt_gzip,
            &body_headers(&["gzip"]),
            corrupt_gzip.len(),
            false,
        )
        .expect("non-empty body yields a reference");
        assert_eq!(
            reference.body_layer_source,
            Some(BodyLayerSource::Undecoded)
        );
        assert_eq!(reference.read_bytes().unwrap(), corrupt_gzip);
        assert!(reference.inline_text().is_none());

        let unsupported_plain = b"not actually zstd";
        let reference = build_body_reference(
            unsupported_plain,
            &body_headers(&["zstd"]),
            unsupported_plain.len(),
            false,
        )
        .expect("non-empty body yields a reference");
        assert_eq!(
            reference.body_layer_source,
            Some(BodyLayerSource::Undecoded)
        );
        assert_eq!(reference.read_bytes().unwrap(), unsupported_plain);
        // Text rendering of the preserved raw UTF-8 bytes is unchanged.
        assert_eq!(
            reference.inline_text().as_deref(),
            Some("not actually zstd")
        );
    }

    #[test]
    fn build_body_reference_marks_merged_or_multi_line_encoding_unknown() {
        let plain = b"{\"token\":\"synthetic\"}";
        let encoded = encode_gzip(plain);

        // One comma-merged header: the legacy decoder splits and decodes it,
        // so the bytes must stay decoded, but the source is not proven.
        let merged = body_headers(&["identity, gzip"]);
        let reference = build_body_reference(&encoded, &merged, encoded.len(), false).unwrap();
        assert_eq!(reference.body_layer_source, Some(BodyLayerSource::Unknown));
        assert_eq!(reference.read_bytes().unwrap(), plain);
        assert_eq!(
            reference.read_bytes().unwrap(),
            decode_body_bytes(&encoded, Some("identity, gzip")).unwrap()
        );

        // Two header lines where the first is gzip: the legacy path only passes
        // the first line down, so the bytes stay decoded, but the full declared
        // chain (gzip + br) was not proven to be removed -> unknown.
        let multi = body_headers(&["gzip", "br"]);
        let reference = build_body_reference(&encoded, &multi, encoded.len(), false).unwrap();
        assert_eq!(reference.body_layer_source, Some(BodyLayerSource::Unknown));
        assert_eq!(reference.read_bytes().unwrap(), plain);

        // Two header lines where the first is identity: the legacy path leaves
        // the compressed bytes untouched. Unknown marks that the declared gzip
        // layer was not removed; the body bytes themselves must be unchanged.
        let identity_first = body_headers(&["identity", "gzip"]);
        let reference =
            build_body_reference(&encoded, &identity_first, encoded.len(), false).unwrap();
        assert_eq!(reference.body_layer_source, Some(BodyLayerSource::Unknown));
        assert_eq!(reference.read_bytes().unwrap(), encoded);
        assert!(reference.inline_text().is_none());

        // A comma chain that is entirely identity is still unproven.
        let identity_chain = body_headers(&["identity, identity"]);
        let reference = build_body_reference(plain, &identity_chain, plain.len(), false).unwrap();
        assert_eq!(reference.body_layer_source, Some(BodyLayerSource::Unknown));
        assert_eq!(reference.read_bytes().unwrap(), plain);
    }

    #[test]
    fn body_layer_source_serialization_and_legacy_serialized_fields() {
        let encoded = encode_gzip(b"payload");
        let decoded =
            build_body_reference(&encoded, &body_headers(&["gzip"]), encoded.len(), false)
                .expect("reference");
        let value = serde_json::to_value(&decoded).unwrap();
        assert_eq!(value["bodyLayerSource"], "decoded");
        assert_eq!(value["inlineText"], "payload");

        // Constructors used by legacy callers keep accepting `None`; the
        // serialized field is then omitted entirely.
        let legacy = ProxyBodyReference::from_decoded_bytes(
            b"legacy".to_vec(),
            Some("text/plain".to_string()),
            6,
            false,
            true,
            None,
        );
        let value = serde_json::to_value(&legacy).unwrap();
        assert!(value.get("bodyLayerSource").is_none());

        // `from_serialized_fields` stays compatible with old field sets and
        // can carry the provenance when it is present.
        let restored = ProxyBodyReference::from_serialized_fields(
            Some("legacy".to_string()),
            None,
            Some("text/plain".to_string()),
            Some("utf-8".to_string()),
            6,
            false,
            None,
            Some(BodyLayerSource::Identity),
        )
        .expect("legacy inline text decodes");
        assert_eq!(restored.body_layer_source, Some(BodyLayerSource::Identity));
        assert_eq!(restored.inline_text().as_deref(), Some("legacy"));

        let old_row = ProxyBodyReference::from_serialized_fields(
            Some("old row".to_string()),
            None,
            None,
            Some("utf-8".to_string()),
            7,
            false,
            None,
            None,
        )
        .expect("old rows without body_layer_source still decode");
        assert_eq!(old_row.body_layer_source, None);
        assert_eq!(old_row.inline_text().as_deref(), Some("old row"));
        let value = serde_json::to_value(&old_row).unwrap();
        assert!(value.get("bodyLayerSource").is_none());

        // A legacy row whose fields include file metadata still round-trips.
        let file_row = ProxyBodyReference::from_serialized_fields(
            None,
            Some("aGVsbG8=".to_string()),
            Some("application/octet-stream".to_string()),
            Some("utf-8".to_string()),
            5,
            false,
            Some("/tmp/not-used-in-unit-test.bin".to_string()),
            Some(BodyLayerSource::Undecoded),
        )
        .expect("file path row");
        assert_eq!(file_row.body_layer_source, Some(BodyLayerSource::Undecoded));
        assert_eq!(file_row.file_path(), Some("/tmp/not-used-in-unit-test.bin"));
        assert_eq!(file_row.encoding.as_deref(), Some("utf-8"));
    }
}
