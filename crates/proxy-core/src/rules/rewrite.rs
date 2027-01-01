use super::json_path::{
    coerce_body_field_value, get_json_path_value, json_value_preview, parse_json_field_path,
    remove_json_path_value, set_json_path_value, JsonPathSegment,
};
use super::types::{
    RewriteBodyFieldPayload, RewriteBodyPayload, RewriteHeaderPayload, RewriteQueryPayload,
    RewriteRedirectPayload,
};
use super::*;
use bytes::Bytes;
use serde_json::Value;

pub fn supports_response_body_rewrite(_is_http2: bool) -> bool {
    // HTTP/2 body rewrites are supported on both h1 and h2 connections.
    true
}

/// Known rewrite action types. New action types must be added here and to the
/// exhaustive classifier/executor matches; unknown historical values stay
/// fail-closed on the full-buffer path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewriteActionType {
    Header,
    Query,
    Body,
    Redirect,
}

impl RewriteActionType {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "header" => Some(Self::Header),
            "query" => Some(Self::Query),
            "body" => Some(Self::Body),
            "redirect" => Some(Self::Redirect),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Query => "query",
            Self::Body => "body",
            Self::Redirect => "redirect",
        }
    }
}

/// One expanded rule action. `Unsupported`/`Malformed` are historical or
/// hand-written rows that must never be treated as header-only: the response
/// gate keeps them on the full-buffer path and execution records a trace.
#[derive(Debug, Clone)]
pub(crate) enum ExpandedRewriteAction {
    Known {
        kind: RewriteActionType,
        payload: Value,
    },
    Unsupported {
        raw_type: String,
    },
    Malformed {
        reason: String,
    },
}

pub(crate) fn method_matches(methods: &[String], method: &Method) -> bool {
    methods.is_empty()
        || methods
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(method.as_str()))
}

fn set_header_entry(headers: &mut Vec<ProxyHeaderEntry>, name: &str, value: &str) {
    let mut replaced = false;

    headers.retain(|entry| {
        if entry.name.eq_ignore_ascii_case(name) {
            if !replaced {
                replaced = true;
                return false;
            }
            return false;
        }

        true
    });

    headers.push(ProxyHeaderEntry {
        name: name.to_string(),
        value: value.to_string(),
        is_pseudo: None,
    });
}

fn remove_header_entry(headers: &mut Vec<ProxyHeaderEntry>, name: &str) {
    headers.retain(|entry| !entry.name.eq_ignore_ascii_case(name));
}

/// Strip body-integrity/encoding headers that become invalid once the body is
/// rewritten as plain bytes (the decoded text exposed to a rule, not the
/// original wire bytes). Shared by the rewrite and script paths so that a rule
/// that edits a compressed body never serves plain bytes under the original
/// `content-encoding` (which would corrupt the response).
pub(crate) fn strip_plain_body_edit_header_entries(headers: &mut Vec<ProxyHeaderEntry>) {
    headers.retain(|entry| {
        !entry.name.eq_ignore_ascii_case("content-encoding")
            && !entry.name.eq_ignore_ascii_case("content-md5")
            && !entry.name.eq_ignore_ascii_case("digest")
            && !entry.name.eq_ignore_ascii_case("content-digest")
            && !entry.name.eq_ignore_ascii_case("repr-digest")
            && !entry.name.eq_ignore_ascii_case("etag")
            && !entry.name.eq_ignore_ascii_case("signature")
            && !entry.name.eq_ignore_ascii_case("signature-input")
    });
}

pub(crate) fn strip_plain_body_edit_headers(headers: &mut HeaderMap) {
    headers.remove("content-encoding");
    headers.remove("content-md5");
    headers.remove("digest");
    headers.remove("content-digest");
    headers.remove("repr-digest");
    headers.remove("etag");
    headers.remove("signature");
    headers.remove("signature-input");
    // NOTE (L1): content-length is intentionally NOT removed here.
    // `build_hyper_response_from_upstream` (http_proxy.rs) drops any pre-existing
    // content-length and lets hyper recompute it from the `Full<Bytes>` body, so
    // a stale value is harmless on the wire (display-only mismatch, tracked as
    // L20 / handled in breakpoints.rs:681). No change needed.
}

fn header_entry_value(headers: &[ProxyHeaderEntry], name: &str) -> Option<String> {
    let values: Vec<String> = headers
        .iter()
        .filter(|entry| entry.name.eq_ignore_ascii_case(name))
        .map(|entry| entry.value.clone())
        .collect();

    if values.is_empty() {
        None
    } else {
        Some(values.join(", "))
    }
}

fn header_map_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
    let values: Vec<String> = headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect();

    if values.is_empty() {
        None
    } else {
        Some(values.join(", "))
    }
}

fn query_param_value(url: &Url, name: &str) -> Option<String> {
    let values: Vec<String> = url
        .query_pairs()
        .filter(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.into_owned())
        .collect();

    if values.is_empty() {
        None
    } else {
        Some(values.join(", "))
    }
}

fn body_preview(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }

    const PREVIEW_LIMIT: usize = 2048;
    // Decode the whole slice lossily first, then truncate the resulting string
    // at a char boundary so the preview doesn't end mid-character (L6).
    let full = String::from_utf8_lossy(bytes);
    let text = if full.len() > PREVIEW_LIMIT {
        let mut end = PREVIEW_LIMIT;
        while end > 0 && !full.is_char_boundary(end) {
            end -= 1;
        }
        let mut head = full[..end].to_string();
        head.push_str("...");
        head
    } else {
        full.into_owned()
    };
    Some(text)
}

fn trace_entry(
    sequence: u32,
    kind: &str,
    key: Option<String>,
    before: Option<String>,
    after: Option<String>,
    message: Option<String>,
) -> RewriteTraceEntry {
    RewriteTraceEntry {
        after,
        before,
        kind: kind.to_string(),
        key,
        message,
        sequence,
    }
}

fn build_rewrite_trace(
    rule: &RewriteRule,
    stage: &str,
    started_at: Instant,
    outcome: &str,
    entries: Vec<RewriteTraceEntry>,
) -> RewriteTrace {
    RewriteTrace {
        duration_ms: started_at.elapsed().as_millis(),
        entries,
        outcome: outcome.to_string(),
        rule_id: rule.id.clone(),
        rule_name: rule.name.clone(),
        rewrite_type: rule.rewrite_type.clone(),
        stage: stage.to_string(),
    }
}

pub(crate) fn rebuild_request_runtime_state(
    request: &mut ParsedProxyRequest,
) -> Result<(), String> {
    request.headers = build_upstream_headers_from_entries(&request.request_headers)?;
    request.host = request
        .url
        .host_str()
        .ok_or_else(|| {
            "request URL does not contain a host after runtime transformation".to_string()
        })?
        .to_string();
    request.path = build_request_path(&request.url);
    // Preserve the transport-level HTTP/2 marker across request rewrites;
    // replacing it with the URL scheme would make downstream/proxy status
    // treat an h2 session as HTTP/1.1.
    if request.protocol.eq_ignore_ascii_case("h2") {
        request.protocol = "h2".to_string();
    } else {
        request.protocol = request.url.scheme().to_string();
    }
    request.query_params = build_query_params(&request.url);
    set_header_entry(
        &mut request.request_headers,
        "Host",
        &host_header_value(&request.url),
    );
    request.raw_request = build_raw_http_head(
        &format!("{} {} HTTP/1.1", request.method.as_str(), request.path),
        &request.request_headers,
    );

    Ok(())
}

/// Minimal span-preserving JSON reader used to patch individual field values
/// without re-serializing the whole document. It only records byte spans; the
/// body has already been validated by `serde_json` before this runs, so parse
/// failures simply fall back to the lossy path.
struct JsonSpanNode {
    start: usize,
    end: usize,
    kind: JsonSpanKind,
}

enum JsonSpanKind {
    Object(Vec<JsonSpanMember>),
    Array(Vec<JsonSpanNode>),
    Scalar,
}

struct JsonSpanMember {
    key: String,
    value: JsonSpanNode,
}

struct JsonSpanParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonSpanParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn parse_root(mut self) -> Result<JsonSpanNode, ()> {
        self.skip_ws();
        let node = self.parse_value()?;
        self.skip_ws();
        if self.pos == self.bytes.len() {
            Ok(node)
        } else {
            Err(())
        }
    }

    fn skip_ws(&mut self) {
        while matches!(self.bytes.get(self.pos), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.pos += 1;
        }
    }

    fn parse_value(&mut self) -> Result<JsonSpanNode, ()> {
        self.skip_ws();
        let start = self.pos;
        let kind = match self.bytes.get(self.pos).copied() {
            Some(b'{') => {
                self.pos += 1;
                let mut members = Vec::new();
                self.skip_ws();
                if self.bytes.get(self.pos) == Some(&b'}') {
                    self.pos += 1;
                } else {
                    loop {
                        self.skip_ws();
                        let key = self.parse_string()?;
                        self.skip_ws();
                        self.expect(b':')?;
                        let value = self.parse_value()?;
                        members.push(JsonSpanMember { key, value });
                        self.skip_ws();
                        match self.bytes.get(self.pos).copied() {
                            Some(b',') => self.pos += 1,
                            Some(b'}') => {
                                self.pos += 1;
                                break;
                            }
                            _ => return Err(()),
                        }
                    }
                }
                // serde_json keeps the last duplicate key while `find` would
                // patch the first one; fall back to the full rewrite instead of
                // silently changing a value the client does not read.
                let mut seen = std::collections::HashSet::new();
                for member in &members {
                    if !seen.insert(member.key.as_str()) {
                        return Err(());
                    }
                }
                JsonSpanKind::Object(members)
            }
            Some(b'[') => {
                self.pos += 1;
                let mut items = Vec::new();
                self.skip_ws();
                if self.bytes.get(self.pos) == Some(&b']') {
                    self.pos += 1;
                } else {
                    loop {
                        items.push(self.parse_value()?);
                        self.skip_ws();
                        match self.bytes.get(self.pos).copied() {
                            Some(b',') => self.pos += 1,
                            Some(b']') => {
                                self.pos += 1;
                                break;
                            }
                            _ => return Err(()),
                        }
                    }
                }
                JsonSpanKind::Array(items)
            }
            Some(b'"') => {
                self.parse_string()?;
                JsonSpanKind::Scalar
            }
            Some(b't') => {
                self.expect_literal(b"true")?;
                JsonSpanKind::Scalar
            }
            Some(b'f') => {
                self.expect_literal(b"false")?;
                JsonSpanKind::Scalar
            }
            Some(b'n') => {
                self.expect_literal(b"null")?;
                JsonSpanKind::Scalar
            }
            Some(b'-' | b'0'..=b'9') => {
                while matches!(
                    self.bytes.get(self.pos),
                    Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                ) {
                    self.pos += 1;
                }
                JsonSpanKind::Scalar
            }
            _ => return Err(()),
        };
        Ok(JsonSpanNode {
            start,
            end: self.pos,
            kind,
        })
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        let start = self.pos;
        self.expect(b'"')?;
        loop {
            match self.bytes.get(self.pos).copied() {
                Some(b'\\') => self.pos += 2,
                Some(b'"') => {
                    self.pos += 1;
                    break;
                }
                Some(_) => self.pos += 1,
                None => return Err(()),
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| ())?;
        serde_json::from_str::<String>(raw).map_err(|_| ())
    }

    fn expect(&mut self, byte: u8) -> Result<(), ()> {
        if self.bytes.get(self.pos) == Some(&byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(())
        }
    }

    fn expect_literal(&mut self, literal: &[u8]) -> Result<(), ()> {
        if self.bytes[self.pos..].starts_with(literal) {
            self.pos += literal.len();
            Ok(())
        } else {
            Err(())
        }
    }
}

fn json_span_value<'a>(
    node: &'a JsonSpanNode,
    segments: &[JsonPathSegment],
) -> Option<&'a JsonSpanNode> {
    let mut current = node;
    for segment in segments {
        current = match (&current.kind, segment) {
            (JsonSpanKind::Object(members), JsonPathSegment::Key(key)) => {
                &members
                    .iter()
                    .rev()
                    .find(|member| member.key == *key)?
                    .value
            }
            (JsonSpanKind::Array(items), JsonPathSegment::Index(index)) => items.get(*index)?,
            _ => return None,
        };
    }
    Some(current)
}

/// Replace only the changed value spans. Returns `None` when any edit cannot be
/// applied byte-precisely (missing path, removal, overlapping edits), in which
/// case the caller keeps the existing serde round-trip behavior.
fn patch_json_field_values(
    body_text: &str,
    edits: &[(Vec<JsonPathSegment>, Value)],
) -> Option<String> {
    if edits.is_empty() {
        return None;
    }
    let root = JsonSpanParser::new(body_text).parse_root().ok()?;
    let mut patches = Vec::with_capacity(edits.len());
    for (segments, value) in edits {
        let node = json_span_value(&root, segments)?;
        patches.push((node.start, node.end, serde_json::to_string(value).ok()?));
    }
    patches.sort_by_key(|patch| patch.0);
    for pair in patches.windows(2) {
        if pair[0].0 == pair[1].0 || pair[0].1 > pair[1].0 {
            return None;
        }
    }
    let mut output = String::with_capacity(body_text.len());
    let mut cursor = 0;
    for (start, end, replacement) in patches {
        output.push_str(&body_text[cursor..start]);
        output.push_str(&replacement);
        cursor = end;
    }
    output.push_str(&body_text[cursor..]);
    Some(output)
}

fn response_is_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case("text/event-stream"))
}

fn apply_body_field_rewrite(
    body: &[u8],
    content_encoding: Option<&str>,
    fields: &[RewriteBodyFieldPayload],
    existing_only: bool,
    require_all_existing: bool,
) -> Result<(Vec<u8>, Vec<RewriteTraceEntry>), String> {
    // Upstream bodies keep their wire encoding, so parse the decoded form: a
    // gzip/br JSON response is otherwise unparseable and a Fields rule would fail
    // permanently on exactly the interfaces that compress (the script path
    // already decodes before handing the body over). The caller strips
    // content-encoding because what it writes back is the decoded bytes.
    let decoded = content_encoding
        .and_then(|encoding| crate::http_io::decode_body_bytes(body, Some(encoding)))
        .unwrap_or_else(|| body.to_vec());
    let body_text = std::str::from_utf8(&decoded)
        .map_err(|error| format!("body field rewrite requires UTF-8 JSON body: {error}"))?;
    let mut json_body: serde_json::Value = serde_json::from_str(body_text)
        .map_err(|error| format!("body field rewrite requires valid JSON body: {error}"))?;
    let original_json = json_body.clone();
    let mut entries = Vec::new();
    let mut patches: Vec<(Vec<JsonPathSegment>, Value)> = Vec::new();
    let mut can_patch = true;

    // Session patches are all-or-nothing: if any target disappeared or changed
    // its value category, leave the response untouched and mark every field as
    // skipped so the caller reports a skipped rule.
    if existing_only && require_all_existing {
        let mut incompatible = None;
        for field in fields {
            let segments = parse_json_field_path(&field.path)?;
            let Some(value) = get_json_path_value(&json_body, &segments) else {
                incompatible = Some("JSON field is absent from the response");
                break;
            };
            if let Some(expected) = field.existing_type.as_deref() {
                let compatible = match expected {
                    "array" => value.is_array(),
                    "scalar" => !value.is_array() && !value.is_object(),
                    _ => true,
                };
                if !compatible {
                    incompatible = Some("JSON field type changed since the patch was created");
                    break;
                }
            }
        }
        if let Some(message) = incompatible {
            let entries = fields
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    trace_entry(
                        index as u32,
                        "skip",
                        Some(field.path.clone()),
                        None,
                        None,
                        Some(message.to_string()),
                    )
                })
                .collect();
            return Ok((decoded, entries));
        }
    }

    for (index, field) in fields.iter().enumerate() {
        let segments = parse_json_field_path(&field.path)?;
        let before = get_json_path_value(&json_body, &segments).and_then(json_value_preview);
        let operation = field.operation.as_deref().unwrap_or("set");
        if existing_only && before.is_none() {
            entries.push(trace_entry(
                index as u32,
                "skip",
                Some(field.path.clone()),
                None,
                None,
                Some("JSON field is absent from the response".to_string()),
            ));
            continue;
        }

        if operation.eq_ignore_ascii_case("remove") {
            can_patch = false;
            remove_json_path_value(&mut json_body, &segments)?;
        } else {
            let value = coerce_body_field_value(field)?;
            if can_patch {
                patches.push((segments.clone(), value.clone()));
            }
            set_json_path_value(&mut json_body, &segments, value)?;
        }

        let after = get_json_path_value(&json_body, &segments).and_then(json_value_preview);
        entries.push(trace_entry(
            index as u32,
            "body-field",
            Some(field.path.clone()),
            before,
            after,
            Some(operation.to_string()),
        ));
    }

    // If every action was a no-op, keep the original bytes instead of
    // re-serializing: JSON normalization would change number literals,
    // escaping and whitespace even though the semantic value is unchanged.
    if json_body == original_json {
        return Ok((decoded, entries));
    }

    if can_patch && let Some(patched) = patch_json_field_values(body_text, &patches) {
        return Ok((patched.into_bytes(), entries));
    }

    let rewritten = serde_json::to_vec(&json_body)
        .map_err(|error| format!("serialize rewritten JSON body: {error}"))?;
    Ok((rewritten, entries))
}

fn parse_payload<T: DeserializeOwned>(
    rule_id: &str,
    rewrite_type: &str,
    payload: &Value,
) -> Result<T, String> {
    serde_json::from_value(payload.clone()).map_err(|error| {
        format!(
            "rewrite rule '{}' has an invalid payload for type '{}': {error}",
            rule_id, rewrite_type,
        )
    })
}

/// Expands a rule into ordered typed actions (D2). New-format rows carry an
/// `actions` array; legacy rows carry `rewrite_type` + `payload`. Malformed
/// array entries are preserved as `Malformed` instead of being silently
/// dropped or falling back to the legacy shape.
pub(crate) fn expand_rewrite_actions(rule: &RewriteRule) -> Vec<ExpandedRewriteAction> {
    if let Some(actions) = rule.actions.as_ref()
        && !actions.is_empty()
    {
        return actions
            .iter()
            .map(|action| {
                let Some(object) = action.as_object() else {
                    return ExpandedRewriteAction::Malformed {
                        reason: "rewrite action must be an object".to_string(),
                    };
                };
                let Some(raw_type) = object.get("rewriteType").and_then(Value::as_str) else {
                    return ExpandedRewriteAction::Malformed {
                        reason: "rewrite action is missing a string rewriteType".to_string(),
                    };
                };
                let Some(payload) = object.get("payload") else {
                    return ExpandedRewriteAction::Malformed {
                        reason: "rewrite action is missing payload".to_string(),
                    };
                };
                match RewriteActionType::parse(raw_type) {
                    Some(kind) => ExpandedRewriteAction::Known {
                        kind,
                        payload: payload.clone(),
                    },
                    None => ExpandedRewriteAction::Unsupported {
                        raw_type: raw_type.to_string(),
                    },
                }
            })
            .collect();
    }
    match RewriteActionType::parse(&rule.rewrite_type) {
        Some(kind) => vec![ExpandedRewriteAction::Known {
            kind,
            payload: rule.payload.clone(),
        }],
        None => vec![ExpandedRewriteAction::Unsupported {
            raw_type: rule.rewrite_type.clone(),
        }],
    }
}

fn validate_rewrite_action_payload(
    rule_id: &str,
    kind: RewriteActionType,
    payload: &Value,
) -> Result<(), String> {
    match kind {
        RewriteActionType::Header => {
            let parsed = parse_payload::<RewriteHeaderPayload>(rule_id, kind.as_str(), payload)?;
            if !matches!(parsed.target.as_str(), "request" | "response") {
                return Err(format!(
                    "rewrite rule '{rule_id}' header action has invalid target '{}'",
                    parsed.target
                ));
            }
            if !parsed.operation.eq_ignore_ascii_case("set")
                && !parsed.operation.eq_ignore_ascii_case("remove")
            {
                return Err(format!(
                    "rewrite rule '{rule_id}' header action has invalid operation '{}'",
                    parsed.operation
                ));
            }
        }
        RewriteActionType::Query => {
            let parsed = parse_payload::<RewriteQueryPayload>(rule_id, kind.as_str(), payload)?;
            if !parsed.operation.eq_ignore_ascii_case("set")
                && !parsed.operation.eq_ignore_ascii_case("remove")
            {
                return Err(format!(
                    "rewrite rule '{rule_id}' query action has invalid operation '{}'",
                    parsed.operation
                ));
            }
        }
        RewriteActionType::Body => {
            let parsed = parse_payload::<RewriteBodyPayload>(rule_id, kind.as_str(), payload)?;
            if !matches!(parsed.target.as_str(), "request" | "response") {
                return Err(format!(
                    "rewrite rule '{rule_id}' body action has invalid target '{}'",
                    parsed.target
                ));
            }
            let mode = parsed.mode.as_deref().unwrap_or("replace");
            if !mode.eq_ignore_ascii_case("replace")
                && !mode.eq_ignore_ascii_case("fields")
                && mode != "existingFields"
            {
                return Err(format!(
                    "rewrite rule '{rule_id}' body action has invalid mode '{mode}'"
                ));
            }
        }
        RewriteActionType::Redirect => {
            let parsed = parse_payload::<RewriteRedirectPayload>(rule_id, kind.as_str(), payload)?;
            if parsed.target_url.trim().is_empty() {
                return Err(format!(
                    "rewrite rule '{rule_id}' redirect action requires a non-empty targetUrl"
                ));
            }
        }
    }
    Ok(())
}

/// Validate rule actions at save/publish boundaries. Unknown/malformed action
/// types and payloads are rejected; runtime loading of historical rows stays
/// permissive but fail-closed via [`streaming_response_rewrite_kind`].
pub fn validate_rewrite_rule_actions(rule: &RewriteRule) -> Result<(), String> {
    for action in expand_rewrite_actions(rule) {
        match action {
            ExpandedRewriteAction::Known { kind, payload } => {
                validate_rewrite_action_payload(&rule.id, kind, &payload)?;
            }
            ExpandedRewriteAction::Unsupported { raw_type, .. } => {
                return Err(format!(
                    "rewrite rule '{}' uses unsupported action type '{}'",
                    rule.id, raw_type
                ));
            }
            ExpandedRewriteAction::Malformed { reason } => {
                return Err(format!(
                    "rewrite rule '{}' has a malformed action: {}",
                    rule.id, reason
                ));
            }
        }
    }
    Ok(())
}

fn invalid_action_trace(
    rule_id: &str,
    sequence: u32,
    action: &ExpandedRewriteAction,
) -> Option<(Option<String>, String)> {
    match action {
        ExpandedRewriteAction::Known { .. } => None,
        ExpandedRewriteAction::Unsupported { raw_type, .. } => {
            let message = format!("unsupported rewrite action type '{raw_type}'");
            tracing::warn!(
                event = "rewrite_action_invalid",
                rule_id = %rule_id,
                sequence,
                rewrite_type = %raw_type,
                %message,
                "rewrite_action_invalid",
            );
            Some((Some(raw_type.clone()), message))
        }
        ExpandedRewriteAction::Malformed { reason } => {
            tracing::warn!(
                event = "rewrite_action_invalid",
                rule_id = %rule_id,
                sequence,
                %reason,
                "rewrite_action_invalid",
            );
            Some((None, reason.clone()))
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn apply_request_rewrite_rules(
    rewrite_manager: &Option<Arc<RewriteManager>>,
    workspace_id: &str,
    request: &mut ParsedProxyRequest,
    _is_http2: bool,
) -> Result<Vec<RewriteTrace>, String> {
    let Some(manager) = rewrite_manager else {
        return Ok(Vec::new());
    };
    apply_request_rewrite_rules_with_snapshot(
        &manager.runtime_snapshot(),
        workspace_id,
        request,
        _is_http2,
    )
}

pub(crate) fn apply_request_rewrite_rules_with_snapshot(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    request: &mut ParsedProxyRequest,
    _is_http2: bool,
) -> Result<Vec<RewriteTrace>, String> {
    let mut traces = Vec::new();

    for rule in active_rewrite_rules_for_snapshot(snapshot, workspace_id, "request", request) {
        let started_at = Instant::now();
        let mut entries = Vec::new();

        let outcome = match apply_one_request_rule(&rule, request, _is_http2, &mut entries) {
            Ok(rule_outcome) => rule_outcome,
            Err(error) => {
                entries.push(trace_entry(0, "error", None, None, None, Some(error)));
                "error"
            }
        };

        // After a successful mutation, rebuild the request's derived runtime
        // state (headers / host / path / raw head) so subsequent rules and the
        // upstream forward see a consistent request. A rebuild failure (e.g. a
        // rewrite producing an illegal header name/value, or a redirect URL
        // losing its host) is downgraded to a per-rule error trace and the
        // cascade continues — it does NOT abort the whole request. Aborting
        // would close the connection with no response and no session (R6-3).
        // The request keeps the last successfully-rebuilt state; if a later
        // rule or the upstream forward still trips on the inconsistent state,
        // the forward stage's existing 502-session fallback handles it.
        let outcome = if outcome == "success" {
            match rebuild_request_runtime_state(request) {
                Ok(()) => "success",
                Err(error) => {
                    entries.push(trace_entry(0, "error", None, None, None, Some(error)));
                    "error"
                }
            }
        } else {
            outcome
        };

        traces.push(build_rewrite_trace(
            &rule, "request", started_at, outcome, entries,
        ));
    }

    Ok(traces)
}

/// Applies a single request-stage rewrite rule by running its ordered actions.
///
/// A single action failing (invalid payload, malformed redirect URL, body
/// shape mismatch, ...) records an error entry and the remaining actions still
/// run (R1); the rule only fails outright when every action failed.
///
/// Mirrors the per-rule isolation already used by `apply_*_script_rules`.
fn apply_one_request_rule(
    rule: &RewriteRule,
    request: &mut ParsedProxyRequest,
    _is_http2: bool,
    entries: &mut Vec<RewriteTraceEntry>,
) -> Result<&'static str, String> {
    let actions = expand_rewrite_actions(rule);
    let mut any_success = false;
    let mut any_skipped = false;
    let mut first_error: Option<String> = None;

    for (index, action) in actions.iter().enumerate() {
        let sequence = index as u32;
        if let Some((key, message)) = invalid_action_trace(&rule.id, sequence, action) {
            if first_error.is_none() {
                first_error = Some(message.clone());
            }
            entries.push(trace_entry(
                sequence,
                "error",
                key,
                None,
                None,
                Some(message),
            ));
            continue;
        }
        let ExpandedRewriteAction::Known { kind, payload } = action else {
            unreachable!("invalid actions were handled above");
        };
        match apply_request_action(
            *kind, payload, &rule.id, request, _is_http2, sequence, entries,
        ) {
            Ok("success") => any_success = true,
            Ok("skipped") => any_skipped = true,
            Ok(_) => {}
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error.clone());
                }
                entries.push(trace_entry(
                    sequence,
                    "error",
                    None,
                    None,
                    None,
                    Some(error),
                ));
            }
        }
    }

    if any_success {
        Ok("success")
    } else if any_skipped {
        Ok("skipped")
    } else {
        Err(first_error.unwrap_or_else(|| "rewrite rule has no applicable actions".to_string()))
    }
}

/// Applies one request-stage action (a single `(rewrite_type, payload)` pair).
/// Mirrors the old per-rule match body; `sequence` drives the trace entry
/// ordering so multi-action rules keep deterministic traces.
fn apply_request_action(
    kind: RewriteActionType,
    payload: &Value,
    rule_id: &str,
    request: &mut ParsedProxyRequest,
    _is_http2: bool,
    sequence: u32,
    entries: &mut Vec<RewriteTraceEntry>,
) -> Result<&'static str, String> {
    let rewrite_type = kind.as_str();
    match kind {
        RewriteActionType::Header => {
            let payload: RewriteHeaderPayload = parse_payload(rule_id, rewrite_type, payload)?;

            if !payload.target.eq_ignore_ascii_case("request") {
                entries.push(trace_entry(
                    sequence,
                    "skip",
                    Some(payload.header_name),
                    None,
                    None,
                    Some("header target does not apply to request stage".to_string()),
                ));
                return Ok("skipped");
            }

            let before = header_entry_value(&request.request_headers, &payload.header_name);
            if payload.operation.eq_ignore_ascii_case("remove") {
                remove_header_entry(&mut request.request_headers, &payload.header_name);
            } else if let Some(value) = payload.value.as_deref() {
                set_header_entry(&mut request.request_headers, &payload.header_name, value);
            }
            let after = header_entry_value(&request.request_headers, &payload.header_name);
            entries.push(trace_entry(
                sequence,
                "header",
                Some(payload.header_name),
                before,
                after,
                Some(payload.operation),
            ));
        }
        RewriteActionType::Query => {
            let payload: RewriteQueryPayload = parse_payload(rule_id, rewrite_type, payload)?;
            let param_name = payload.param_name;
            let before = query_param_value(&request.url, &param_name);
            let mut query_pairs: Vec<(String, String)> = request
                .url
                .query_pairs()
                .map(|(name, value)| (name.into_owned(), value.into_owned()))
                .collect();

            query_pairs.retain(|(name, _)| !name.eq_ignore_ascii_case(&param_name));

            if !payload.operation.eq_ignore_ascii_case("remove") {
                query_pairs.push((param_name.clone(), payload.value.unwrap_or_default()));
            }

            request.url.set_query(None);
            if !query_pairs.is_empty() {
                let mut pairs = request.url.query_pairs_mut();
                for (name, value) in &query_pairs {
                    pairs.append_pair(name, value);
                }
            }
            let after = query_param_value(&request.url, &param_name);
            entries.push(trace_entry(
                sequence,
                "query",
                Some(param_name),
                before,
                after,
                Some(payload.operation),
            ));
        }
        RewriteActionType::Body => {
            let payload: RewriteBodyPayload = parse_payload(rule_id, rewrite_type, payload)?;

            if !payload.target.eq_ignore_ascii_case("request") {
                entries.push(trace_entry(
                    sequence,
                    "skip",
                    Some("body".to_string()),
                    None,
                    None,
                    Some("body target does not apply to request stage".to_string()),
                ));
                return Ok("skipped");
            }

            let mode = payload.mode.as_deref().unwrap_or("replace");
            let before = body_preview(&request.body);
            if mode.eq_ignore_ascii_case("fields") {
                let fields = payload.fields.unwrap_or_default();
                let encoding_chain = crate::content_encoding_chain(&request.headers);
                let (rewritten_body, field_entries) = apply_body_field_rewrite(
                    &request.body,
                    encoding_chain.as_deref(),
                    &fields,
                    false,
                    payload.require_all_existing.unwrap_or(false),
                )?;
                request.body = rewritten_body;
                entries.extend(field_entries);
            } else {
                request.body = payload.text.unwrap_or_default().into_bytes();
                entries.push(trace_entry(
                    sequence,
                    "body",
                    Some(CONTENT_TYPE.as_str().to_string()),
                    before,
                    body_preview(&request.body),
                    Some(payload.content_type.clone()),
                ));
            }
            set_header_entry(
                &mut request.request_headers,
                CONTENT_TYPE.as_str(),
                &payload.content_type,
            );
            strip_plain_body_edit_header_entries(&mut request.request_headers);
            // The body was replaced, so stale framing metadata must not be
            // shown or forwarded. The wire framing is recomputed from the body.
            request.body_size_bytes = request.body.len();
            request.body_truncated = false;
            request
                .request_headers
                .retain(|entry| !entry.name.eq_ignore_ascii_case("content-length"));
        }
        RewriteActionType::Redirect => {
            let payload: RewriteRedirectPayload = parse_payload(rule_id, rewrite_type, payload)?;
            let before = request.url.to_string();
            let original_path = request.url.path().to_string();
            let original_query = request.url.query().map(str::to_string);
            let mut redirected_url = Url::parse(&payload.target_url).map_err(|error| {
                format!(
                    "rewrite rule '{}' points to an invalid target URL '{}': {error}",
                    rule_id, payload.target_url
                )
            })?;

            if payload.preserve_path {
                redirected_url.set_path(&original_path);
            }
            if payload.preserve_query {
                redirected_url.set_query(original_query.as_deref());
            }

            request.url = redirected_url;
            entries.push(trace_entry(
                sequence,
                "redirect",
                Some("url".to_string()),
                Some(before),
                Some(request.url.to_string()),
                None,
            ));
        }
    }

    Ok("success")
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn apply_response_rewrite_rules(
    rewrite_manager: &Option<Arc<RewriteManager>>,
    workspace_id: &str,
    request: &ParsedProxyRequest,
    response: &mut UpstreamResponse,
    _is_http2: bool,
) -> Result<Vec<RewriteTrace>, String> {
    let Some(manager) = rewrite_manager else {
        return Ok(Vec::new());
    };
    apply_response_rewrite_rules_with_snapshot(
        &manager.runtime_snapshot(),
        workspace_id,
        request,
        response,
        _is_http2,
    )
}

pub(crate) fn apply_response_rewrite_rules_with_snapshot(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    request: &ParsedProxyRequest,
    response: &mut UpstreamResponse,
    _is_http2: bool,
) -> Result<Vec<RewriteTrace>, String> {
    // Buffered SSE responses (e.g. gzip fallback) use the same event-level
    // rewriter as the streaming path so multi-action rollback, per-rule trace
    // accounting and body/no-change decisions are identical. Rules that need a
    // full-body replace (or a decode failure) fall through to the generic
    // per-action path below.
    if response_is_event_stream(&response.response_headers)
        && streaming_response_rewrite_kind(snapshot, workspace_id, request)
            == StreamingRewriteKind::BodyFields
    {
        let encoding_chain = crate::content_encoding_chain(&response.response_headers);
        let decoded = match encoding_chain.as_deref() {
            Some(chain) => crate::http_io::decode_body_bytes(&response.response_body, Some(chain)),
            None => Some(response.response_body.clone()),
        };
        if let Some(decoded) = decoded {
            return apply_buffered_sse_rewrite_rules(
                snapshot,
                workspace_id,
                request,
                response,
                decoded,
            );
        }
    }
    let mut traces = Vec::new();
    let mut rewrite_state = ResponseRewriteState::default();

    for rule in active_rewrite_rules_for_snapshot(snapshot, workspace_id, "response", request) {
        let started_at = Instant::now();
        let mut entries = Vec::new();
        rewrite_state.current_trace_index = traces.len();

        let outcome = match apply_one_response_rule_tracking(
            &rule,
            response,
            &mut rewrite_state,
            &mut entries,
        ) {
            Ok(rule_outcome) => rule_outcome,
            Err(error) => {
                entries.push(trace_entry(0, "error", None, None, None, Some(error)));
                "error"
            }
        };

        traces.push(build_rewrite_trace(
            &rule, "response", started_at, outcome, entries,
        ));
    }

    for (trace_idx, entry_idx, reason) in rewrite_state.undelivered_content_encoding {
        if let Some(trace) = traces.get_mut(trace_idx)
            && let Some(entry) = trace.entries.get_mut(entry_idx)
        {
            entry.kind = "skip".to_string();
            entry.after = None;
            entry.message = Some(match reason {
                UndeliveredContentEncoding::Overwritten => {
                    "Content-Encoding header change was not delivered: superseded by a later header action"
                        .to_string()
                }
                UndeliveredContentEncoding::PlainBody => {
                    "Content-Encoding header change was not delivered: final response body is plain text"
                        .to_string()
                }
            });
        }
        if let Some(trace) = traces.get_mut(trace_idx)
            && trace.outcome == "success"
            && trace
                .entries
                .iter()
                .all(|entry| entry.kind == "skip" || entry.kind == "error")
        {
            trace.outcome = "skipped".to_string();
        }
    }

    Ok(traces)
}

fn apply_buffered_sse_rewrite_rules(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    request: &ParsedProxyRequest,
    response: &mut UpstreamResponse,
    decoded_body: Vec<u8>,
) -> Result<Vec<RewriteTrace>, String> {
    // Select rules once without applying header actions yet. The body outcome
    // decides whether upstream metadata is stripped, then header actions run
    // exactly once on the final header map (matching the streaming order and
    // avoiding a second expiry check).
    let mut rewriter = StreamingResponseRewrite::build(snapshot, workspace_id, request);
    let rewritten = rewriter.apply_to_complete_body(&decoded_body, MAX_SSE_BUFFERED_OUTPUT_BYTES);
    let total_output_exceeded = rewriter.total_output_exceeded();
    let body_changed = rewriter.body_changed();
    let will_replace_body = body_changed && !total_output_exceeded && rewritten.is_some();
    let mut final_headers = response.response_headers.clone();
    if will_replace_body {
        strip_streaming_body_rewrite_headers(&mut final_headers);
    }
    rewriter.apply_header_actions(&mut final_headers, will_replace_body);
    let traces = rewriter.into_traces();
    response.response_headers = final_headers;
    if will_replace_body && let Some(body) = rewritten {
        response.replace_response_body(body);
    }
    Ok(traces)
}

/// Applies a single response-stage rewrite rule by running its ordered
/// actions. A single action failing records an error entry and the remaining
/// actions still run; the rule only fails outright when every action failed.
#[derive(Clone, Copy)]
enum UndeliveredContentEncoding {
    Overwritten,
    PlainBody,
}

#[derive(Default)]
struct ResponseRewriteState {
    body_plain_output: bool,
    current_trace_index: usize,
    pending_content_encoding: Vec<(usize, usize)>,
    undelivered_content_encoding: Vec<(usize, usize, UndeliveredContentEncoding)>,
}

impl ResponseRewriteState {
    fn mark_pending_content_encoding_undelivered(&mut self, reason: UndeliveredContentEncoding) {
        for (trace_idx, entry_idx) in std::mem::take(&mut self.pending_content_encoding) {
            self.undelivered_content_encoding
                .push((trace_idx, entry_idx, reason));
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn apply_one_response_rule(
    rule: &RewriteRule,
    response: &mut UpstreamResponse,
    _is_http2: bool,
    entries: &mut Vec<RewriteTraceEntry>,
) -> Result<&'static str, String> {
    let mut state = ResponseRewriteState::default();
    apply_one_response_rule_tracking(rule, response, &mut state, entries)
}

fn apply_one_response_rule_tracking(
    rule: &RewriteRule,
    response: &mut UpstreamResponse,
    state: &mut ResponseRewriteState,
    entries: &mut Vec<RewriteTraceEntry>,
) -> Result<&'static str, String> {
    let actions = expand_rewrite_actions(rule);
    let mut any_success = false;
    let mut any_skipped = false;
    let mut first_error: Option<String> = None;
    // Only a replace body action is guaranteed to emit plain bytes regardless
    // of the input encoding. Fields actions must not pre-empt an earlier header
    // action that fixes Content-Encoding so the body can be decoded at all.
    let rule_will_produce_plain_body = actions.iter().any(|action| {
        let ExpandedRewriteAction::Known {
            kind: RewriteActionType::Body,
            payload,
        } = action
        else {
            return false;
        };
        serde_json::from_value::<RewriteBodyPayload>(payload.clone()).is_ok_and(|parsed| {
            let mode = parsed.mode.as_deref().unwrap_or("replace");
            let fields_mode = mode == "existingFields" || mode.eq_ignore_ascii_case("fields");
            parsed.target.eq_ignore_ascii_case("response") && !fields_mode
        })
    });
    if rule_will_produce_plain_body {
        state.body_plain_output = true;
    }

    for (index, action) in actions.iter().enumerate() {
        let sequence = index as u32;
        if let Some((key, message)) = invalid_action_trace(&rule.id, sequence, action) {
            if first_error.is_none() {
                first_error = Some(message.clone());
            }
            entries.push(trace_entry(
                sequence,
                "error",
                key,
                None,
                None,
                Some(message),
            ));
            continue;
        }
        let ExpandedRewriteAction::Known { kind, payload } = action else {
            unreachable!("invalid actions were handled above");
        };
        match apply_response_action(*kind, payload, &rule.id, response, sequence, state, entries) {
            Ok("success") => any_success = true,
            Ok("skipped") => any_skipped = true,
            Ok(_) => {}
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error.clone());
                }
                entries.push(trace_entry(
                    sequence,
                    "error",
                    None,
                    None,
                    None,
                    Some(error),
                ));
            }
        }
    }

    if any_success {
        Ok("success")
    } else if any_skipped {
        Ok("skipped")
    } else {
        Err(first_error.unwrap_or_else(|| "rewrite rule has no applicable actions".to_string()))
    }
}

/// Applies one response-stage action (a single `(rewrite_type, payload)` pair).
fn apply_response_header_action(
    payload: RewriteHeaderPayload,
    rule_id: &str,
    response_headers: &mut HeaderMap,
    sequence: u32,
    entries: &mut Vec<RewriteTraceEntry>,
) -> Result<&'static str, String> {
    if !payload.target.eq_ignore_ascii_case("response") {
        entries.push(trace_entry(
            sequence,
            "skip",
            Some(payload.header_name),
            None,
            None,
            Some("header target does not apply to response stage".to_string()),
        ));
        return Ok("skipped");
    }

    let before = header_map_value(response_headers, &payload.header_name);
    // Validate the name (and, for a set, the value) BEFORE mutating
    // the headers: previously the existing header was removed first,
    // so an unparsable value silently deleted the header while the
    // trace still recorded a successful "header" entry.
    let name = HeaderName::from_bytes(payload.header_name.as_bytes()).map_err(|error| {
        format!(
            "rewrite rule '{}' has an invalid header name '{}': {error}",
            rule_id, payload.header_name
        )
    })?;
    if payload.operation.eq_ignore_ascii_case("remove") {
        response_headers.remove(&name);
    } else if let Some(value) = payload.value.as_deref() {
        let header_value = HeaderValue::from_str(value).map_err(|error| {
            format!(
                "rewrite rule '{}' has an invalid value for header '{}': {error}",
                rule_id, payload.header_name
            )
        })?;
        response_headers.remove(&name);
        response_headers.insert(name, header_value);
    } else {
        // A "set" without a value behaves as a remove (legacy semantics).
        response_headers.remove(&name);
    }
    let after = header_map_value(response_headers, &payload.header_name);
    entries.push(trace_entry(
        sequence,
        "header",
        Some(payload.header_name),
        before,
        after,
        Some(payload.operation),
    ));

    Ok("success")
}

fn apply_response_action(
    kind: RewriteActionType,
    payload: &Value,
    rule_id: &str,
    response: &mut UpstreamResponse,
    sequence: u32,
    state: &mut ResponseRewriteState,
    entries: &mut Vec<RewriteTraceEntry>,
) -> Result<&'static str, String> {
    let rewrite_type = kind.as_str();
    match kind {
        RewriteActionType::Header => {
            let payload: RewriteHeaderPayload = parse_payload(rule_id, rewrite_type, payload)?;
            let touches_content_encoding = payload.target.eq_ignore_ascii_case("response")
                && payload.header_name.eq_ignore_ascii_case("content-encoding");
            if state.body_plain_output
                && touches_content_encoding
                && !payload.operation.eq_ignore_ascii_case("remove")
                && payload
                    .value
                    .as_deref()
                    .is_some_and(|value| !value.trim().eq_ignore_ascii_case("identity"))
            {
                entries.push(trace_entry(
                    sequence,
                    "skip",
                    Some(payload.header_name.clone()),
                    None,
                    None,
                    Some(
                        "body was rewritten as plain bytes; Content-Encoding rewrite skipped without re-encoding"
                            .to_string(),
                    ),
                ));
                return Ok("skipped");
            }
            let sets_non_identity = !payload.operation.eq_ignore_ascii_case("remove")
                && payload
                    .value
                    .as_deref()
                    .is_some_and(|value| !value.trim().eq_ignore_ascii_case("identity"));
            let result = apply_response_header_action(
                payload,
                rule_id,
                &mut response.response_headers,
                sequence,
                entries,
            )?;
            if touches_content_encoding && result == "success" {
                // Any earlier pending encoding setting was overwritten or removed.
                state.mark_pending_content_encoding_undelivered(
                    UndeliveredContentEncoding::Overwritten,
                );
                if sets_non_identity {
                    let entry_index = entries.len().saturating_sub(1);
                    state
                        .pending_content_encoding
                        .push((state.current_trace_index, entry_index));
                }
            }
            return Ok(result);
        }
        RewriteActionType::Body => {
            let payload: RewriteBodyPayload = parse_payload(rule_id, rewrite_type, payload)?;

            if !payload.target.eq_ignore_ascii_case("response") {
                entries.push(trace_entry(
                    sequence,
                    "skip",
                    Some("body".to_string()),
                    None,
                    None,
                    Some("body target does not apply to response stage".to_string()),
                ));
                return Ok("skipped");
            }

            let mode = payload.mode.as_deref().unwrap_or("replace");
            let existing_only = mode == "existingFields";
            let before = body_preview(&response.response_body);
            // M3: snapshot the raw body bytes so we can detect whether this rule
            // actually mutated it. content-encoding/etag/content-md5 must only be
            // stripped when the body genuinely changed — a matching-but-no-op
            // rule must not corrupt integrity headers for clients that validate
            // them (the script path was hardened this way; rewrite was not).
            let body_before = response.response_body.clone();
            let mut preserve_event_stream_content_type = false;
            let mut body_replaced_with_plain = false;
            if existing_only || mode.eq_ignore_ascii_case("fields") {
                let fields = payload.fields.unwrap_or_default();
                if response_is_event_stream(&response.response_headers) {
                    preserve_event_stream_content_type = true;
                    // A buffered SSE response (e.g. a compressed stream that
                    // could not use the live path) still rewrites per event
                    // after decoding, rather than parsing the whole SSE body
                    // as one JSON document.
                    let encoding_chain = crate::content_encoding_chain(&response.response_headers);
                    let decoded = match encoding_chain.as_deref() {
                        Some(chain) => {
                            match crate::http_io::decode_body_bytes(
                                &response.response_body,
                                Some(chain),
                            ) {
                                Some(decoded) => decoded,
                                None => {
                                    entries.push(trace_entry(
                                        sequence,
                                        "skip",
                                        Some("body".to_string()),
                                        None,
                                        None,
                                        Some(format!(
                                            "SSE response body rewrite skipped: could not decode Content-Encoding '{chain}'"
                                        )),
                                    ));
                                    return Ok("skipped");
                                }
                            }
                        }
                        None => response.response_body.clone(),
                    };
                    let sse_payload = RewriteBodyPayload {
                        content_type: payload.content_type.clone(),
                        fields: Some(fields.clone()),
                        mode: Some(mode.to_string()),
                        target: payload.target.clone(),
                        text: None,
                        require_all_existing: payload.require_all_existing,
                    };
                    let mut sse_rewriter = StreamingResponseRewrite::from_single_field_action(
                        rule_id,
                        sequence,
                        sse_payload,
                    );
                    let rewritten_body = sse_rewriter
                        .apply_to_complete_body(&decoded, MAX_SSE_BUFFERED_OUTPUT_BYTES);
                    let total_output_exceeded = sse_rewriter.total_output_exceeded();
                    let had_successful_rewrite = sse_rewriter.had_successful_rewrite();
                    let traces = sse_rewriter.into_traces();
                    let (outcome, trace_entries) = match traces.into_iter().next() {
                        Some(trace) => (trace.outcome, trace.entries),
                        None => ("error".to_string(), Vec::new()),
                    };
                    if total_output_exceeded {
                        entries.extend(trace_entries);
                        return Ok("skipped");
                    }
                    let Some(rewritten_body) = rewritten_body else {
                        entries.extend(trace_entries);
                        return Ok("skipped");
                    };
                    match outcome.as_str() {
                        "success" => {
                            response.replace_response_body(rewritten_body);
                            body_replaced_with_plain = true;
                            state.body_plain_output = true;
                            entries.extend(trace_entries);
                        }
                        "skipped" => {
                            entries.extend(trace_entries);
                            if existing_only {
                                return Ok("skipped");
                            }
                            response.replace_response_body(rewritten_body);
                            body_replaced_with_plain = true;
                            state.body_plain_output = true;
                        }
                        _ if had_successful_rewrite => {
                            // Event-level errors (e.g. one oversized event that
                            // fell back to raw) must not discard the rewritten
                            // result for the other events in the buffered body.
                            response.replace_response_body(rewritten_body);
                            body_replaced_with_plain = true;
                            state.body_plain_output = true;
                            entries.extend(trace_entries);
                        }
                        _ => {
                            let message = trace_entries
                                .iter()
                                .find(|entry| entry.kind == "error")
                                .and_then(|entry| entry.message.clone())
                                .or_else(|| {
                                    trace_entries.iter().find_map(|entry| entry.message.clone())
                                })
                                .unwrap_or_else(|| {
                                    "SSE body field rewrite failed for buffered response"
                                        .to_string()
                                });
                            return Err(message);
                        }
                    }
                } else {
                    let encoding_chain = crate::content_encoding_chain(&response.response_headers);
                    let (rewritten_body, field_entries) = apply_body_field_rewrite(
                        &response.response_body,
                        encoding_chain.as_deref(),
                        &fields,
                        existing_only,
                        payload.require_all_existing.unwrap_or(false),
                    )?;
                    if existing_only && field_entries.iter().all(|entry| entry.kind == "skip") {
                        entries.extend(field_entries);
                        return Ok("skipped");
                    }
                    if !existing_only
                        || field_entries
                            .iter()
                            .any(|entry| entry.before != entry.after)
                    {
                        response.replace_response_body(rewritten_body);
                        body_replaced_with_plain = true;
                        state.body_plain_output = true;
                    }
                    entries.extend(field_entries);
                }
            } else {
                response.replace_response_body(payload.text.unwrap_or_default().into_bytes());
                body_replaced_with_plain = true;
                state.body_plain_output = true;
                entries.push(trace_entry(
                    sequence,
                    "body",
                    Some(CONTENT_TYPE.as_str().to_string()),
                    before,
                    body_preview(&response.response_body),
                    Some(payload.content_type.clone()),
                ));
            }

            // Strip integrity/encoding headers whenever the body action wrote
            // plain output bytes, even if the replacement bytes happen to equal
            // the upstream bytes (a prior header action may have added an
            // encoding label).
            if response.response_body != body_before {
                if !existing_only
                    && !preserve_event_stream_content_type
                    && let Ok(content_type) = HeaderValue::from_str(&payload.content_type)
                {
                    response.response_headers.insert(CONTENT_TYPE, content_type);
                }
                strip_plain_body_edit_headers(&mut response.response_headers);
                response.response_headers.remove(CONTENT_LENGTH);
                state.mark_pending_content_encoding_undelivered(
                    UndeliveredContentEncoding::PlainBody,
                );
            } else if body_replaced_with_plain && !state.pending_content_encoding.is_empty() {
                // The replacement bytes matched the original bytes, but an
                // earlier rule action had (re)labelled the body encoding.
                // Plain output must not keep a rule-added Content-Encoding.
                response.response_headers.remove(CONTENT_ENCODING);
                state.mark_pending_content_encoding_undelivered(
                    UndeliveredContentEncoding::PlainBody,
                );
            }
        }
        RewriteActionType::Query | RewriteActionType::Redirect => {
            entries.push(trace_entry(
                sequence,
                "skip",
                Some(rewrite_type.to_string()),
                None,
                None,
                Some("rewrite type does not apply to response stage".to_string()),
            ));
            return Ok("skipped");
        }
    }

    Ok("success")
}

// ---------------------------------------------------------------------------
// Streaming (SSE) response rewrites
// ---------------------------------------------------------------------------

/// Maximum bytes buffered for one SSE event while rewriting. If an upstream
/// sends an unterminated event larger than this, the buffered prefix is
/// flushed unchanged, parsing stops, and the rest of the stream is passed
/// through so memory stays bounded.
pub(crate) const MAX_SSE_EVENT_BYTES: usize = 1024 * 1024;

/// Upper bound for a rewritten SSE event. If a rule expands an event past
/// this size, the event is forwarded unchanged instead of buffering an
/// unbounded rewritten payload.
pub(crate) const MAX_SSE_REWRITE_OUTPUT_BYTES: usize = 1024 * 1024;

/// Total output cap for a buffered (e.g. gzip fallback) SSE rewrite. The
/// whole rewritten response is kept in memory before it can be returned, so
/// per-event caps alone are not enough: many small amplified events can sum to
/// tens of MiB.
pub(crate) const MAX_SSE_BUFFERED_OUTPUT_BYTES: usize = 20 * 1024 * 1024;

/// Classification of the response-stage rewrite rules matching a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamingRewriteKind {
    /// No matching response-stage rewrite rule.
    None,
    /// Matching rules only affect response headers (or are no-ops at this stage);
    /// the response body can pass through unchanged.
    HeaderOnly,
    /// Matching rules modify JSON body fields and can transform each SSE event.
    BodyFields,
    /// Matching rules need the complete response body (e.g. replace mode or a
    /// malformed payload); the response must stay on the buffered path.
    RequiresFullBody,
}

/// Classify matching response-stage rewrite rules for the streaming gate.
pub(crate) fn streaming_response_rewrite_kind(
    snapshot: &RuntimeRuleSnapshot,
    workspace_id: &str,
    request: &ParsedProxyRequest,
) -> StreamingRewriteKind {
    let rules = active_rewrite_rules_for_snapshot(snapshot, workspace_id, "response", request);
    if rules.is_empty() {
        return StreamingRewriteKind::None;
    }
    let mut kind = StreamingRewriteKind::HeaderOnly;
    for rule in &rules {
        for action in expand_rewrite_actions(rule) {
            match action {
                ExpandedRewriteAction::Known {
                    kind: RewriteActionType::Body,
                    payload,
                } => {
                    let Ok(payload) = serde_json::from_value::<RewriteBodyPayload>(payload) else {
                        return StreamingRewriteKind::RequiresFullBody;
                    };
                    if !payload.target.eq_ignore_ascii_case("response") {
                        continue;
                    }
                    let mode = payload.mode.as_deref().unwrap_or("replace");
                    let existing_only = mode == "existingFields";
                    if existing_only || mode.eq_ignore_ascii_case("fields") {
                        kind = StreamingRewriteKind::BodyFields;
                    } else {
                        return StreamingRewriteKind::RequiresFullBody;
                    }
                }
                ExpandedRewriteAction::Known {
                    kind:
                        kind @ (RewriteActionType::Header
                        | RewriteActionType::Query
                        | RewriteActionType::Redirect),
                    payload,
                } => {
                    // Known non-body actions can stay on the streaming path,
                    // but malformed historical payloads fail closed.
                    if validate_rewrite_action_payload(&rule.id, kind, &payload).is_err() {
                        return StreamingRewriteKind::RequiresFullBody;
                    }
                }
                ExpandedRewriteAction::Unsupported { .. }
                | ExpandedRewriteAction::Malformed { .. } => {
                    return StreamingRewriteKind::RequiresFullBody;
                }
            }
        }
    }
    kind
}

/// Remove upstream metadata headers that describe the original response body
/// before we decide whether individual SSE events actually change it. The
/// response head is already on the wire by then, so conservative removal is
/// required; explicit response-header rewrite actions run after this and can
/// still set a header intentionally.
pub(crate) fn strip_streaming_body_rewrite_headers(headers: &mut HeaderMap) {
    for name in [
        "content-length",
        "content-encoding",
        "content-md5",
        "digest",
        "content-digest",
        "repr-digest",
        "etag",
    ] {
        headers.remove(name);
    }
}

struct StreamingBodyActionState {
    sequence: u32,
    payload: RewriteBodyPayload,
    any_success: bool,
    any_skipped: bool,
    first_error: Option<String>,
    sample_entries: Option<Vec<RewriteTraceEntry>>,
    sample_is_success: bool,
    error_entry: Option<RewriteTraceEntry>,
    applied_events: usize,
}

struct StreamingRuleState {
    rule: RewriteRule,
    started_at: Instant,
    entries: Vec<RewriteTraceEntry>,
    any_success: bool,
    any_skipped: bool,
    first_error: Option<String>,
    body_actions: Vec<StreamingBodyActionState>,
    pending_header_actions: Vec<(u32, RewriteHeaderPayload)>,
    /// Events whose rewritten bytes were actually adopted into the output.
    adopted_events: usize,
    /// Events where the rule ran successfully but the event was already at
    /// the target value (no change was actually needed).
    unchanged_events: usize,
    /// Events whose rewrite was discarded because the output exceeded the
    /// per-event limit and fell back to the original bytes.
    fallback_events: usize,
}

enum SsePiece {
    Event(Vec<u8>),
    Raw(Bytes),
}

struct SseEventStreamState {
    bom_done: bool,
    bom_buffer: Vec<u8>,
    bom_stripped: bool,
    /// The previous chunk ended with a standalone CR terminator; if this chunk
    /// starts with LF, that LF belongs to the same CRLF line ending.
    pending_lf: bool,
    /// Whether the paired LF should be appended to the still-open raw event
    /// (false when that CR already closed and emitted a complete event).
    pending_lf_appends: bool,
    /// Byte offset in `event_raw` where the current line starts.
    line_start: usize,
    event_raw: Vec<u8>,
    line_has_content: bool,
    disabled: bool,
    size_exceeded: bool,
}

impl SseEventStreamState {
    fn new() -> Self {
        Self {
            bom_done: false,
            bom_buffer: Vec::new(),
            bom_stripped: false,
            pending_lf: false,
            pending_lf_appends: false,
            line_start: 0,
            event_raw: Vec::new(),
            line_has_content: false,
            disabled: false,
            size_exceeded: false,
        }
    }

    /// Consume bytes until at least one piece is produced (or the input is
    /// exhausted / the stream is disabled or overflowed). Returns the pieces
    /// and how many input bytes were consumed so the caller can apply
    /// downstream backpressure between events.
    fn push_limited(&mut self, input: &[u8]) -> (Vec<SsePiece>, usize) {
        if input.is_empty() {
            return (Vec::new(), 0);
        }
        if self.disabled {
            return (
                vec![SsePiece::Raw(Bytes::copy_from_slice(input))],
                input.len(),
            );
        }
        let mut consumed = 0usize;
        if !self.bom_done {
            const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
            while consumed < input.len() && self.bom_buffer.len() < 3 {
                self.bom_buffer.push(input[consumed]);
                consumed += 1;
                if !BOM.starts_with(&self.bom_buffer) {
                    self.bom_done = true;
                    break;
                }
            }
            if !self.bom_done {
                if self.bom_buffer.len() == 3 {
                    self.bom_buffer.clear();
                    self.bom_stripped = true;
                    self.bom_done = true;
                } else {
                    return (Vec::new(), consumed);
                }
            }
            if !self.bom_buffer.is_empty() {
                let buffered = std::mem::take(&mut self.bom_buffer);
                let (pieces, buffered_consumed) = self.process_bytes_limited(&buffered);
                debug_assert_eq!(
                    buffered_consumed,
                    buffered.len(),
                    "a non-BOM prefix of at most three bytes cannot emit a piece"
                );
                if !pieces.is_empty() {
                    return (pieces, consumed);
                }
            }
        }
        let (pieces, consumed_more) = self.process_bytes_limited(&input[consumed..]);
        consumed += consumed_more;
        (pieces, consumed)
    }

    fn process_bytes_limited(&mut self, input: &[u8]) -> (Vec<SsePiece>, usize) {
        let mut out = Vec::new();
        if input.is_empty() {
            return (out, 0);
        }
        let mut i = 0usize;
        if self.pending_lf {
            self.pending_lf = false;
            let append = self.pending_lf_appends;
            self.pending_lf_appends = false;
            if input[0] == b'\n' {
                if append {
                    self.event_raw.push(b'\n');
                    self.line_start = self.event_raw.len();
                    if self.event_raw.len() > MAX_SSE_EVENT_BYTES {
                        self.trigger_overflow(&input[1..], &mut out);
                        return (out, input.len());
                    }
                } else {
                    // The CR already closed and emitted the event/comment. Keep
                    // the paired LF as raw output so chunk boundaries never
                    // change the byte stream.
                    out.push(SsePiece::Raw(Bytes::from_static(b"\n")));
                }
                i = 1;
                if !out.is_empty() {
                    return (out, i);
                }
            }
        }
        while i < input.len() {
            let byte = input[i];
            if byte == b'\r' {
                if i + 1 < input.len() {
                    if input[i + 1] == b'\n' {
                        self.event_raw.extend_from_slice(b"\r\n");
                        i += 2;
                    } else {
                        self.event_raw.push(b'\r');
                        i += 1;
                    }
                    let _ = self.finish_line(&mut out);
                    if self.check_overflow(&input[i..], &mut out) {
                        return (out, input.len());
                    }
                    if !out.is_empty() {
                        return (out, i);
                    }
                } else {
                    // Terminate the line immediately: a standalone CR at the
                    // end of a chunk must not delay an already-complete SSE
                    // event or heartbeat until the next upstream write.
                    self.event_raw.push(b'\r');
                    let keep_open = self.finish_line(&mut out);
                    self.pending_lf = true;
                    self.pending_lf_appends = keep_open;
                    i += 1;
                    if self.event_raw.len() > MAX_SSE_EVENT_BYTES {
                        self.trigger_overflow(&input[i..], &mut out);
                        self.pending_lf = false;
                        self.pending_lf_appends = false;
                        return (out, input.len());
                    }
                    if !out.is_empty() {
                        return (out, i);
                    }
                }
            } else if byte == b'\n' {
                self.event_raw.push(b'\n');
                i += 1;
                let _ = self.finish_line(&mut out);
                if self.check_overflow(&input[i..], &mut out) {
                    return (out, input.len());
                }
                if !out.is_empty() {
                    return (out, i);
                }
            } else {
                self.event_raw.push(byte);
                self.line_has_content = true;
                i += 1;
                if self.event_raw.len() > MAX_SSE_EVENT_BYTES {
                    self.trigger_overflow(&input[i..], &mut out);
                    return (out, input.len());
                }
            }
        }
        (out, input.len())
    }

    /// Finish the current line. Returns `true` when the event buffer stays
    /// open (normal content line) and `false` when the line was emitted
    /// (comment heartbeat or blank line closing an event).
    fn finish_line(&mut self, out: &mut Vec<SsePiece>) -> bool {
        if self.line_has_content {
            self.line_has_content = false;
            // A comment-only line with no event data pending is a heartbeat:
            // forward it immediately instead of holding it until a blank line.
            if self.line_start == 0 && self.event_raw.first() == Some(&b':') {
                let line = std::mem::take(&mut self.event_raw);
                self.line_start = 0;
                out.push(SsePiece::Raw(Bytes::from(line)));
                false
            } else {
                self.line_start = self.event_raw.len();
                true
            }
        } else {
            let event = std::mem::take(&mut self.event_raw);
            self.line_start = 0;
            out.push(SsePiece::Event(event));
            false
        }
    }

    fn check_overflow(&mut self, remaining: &[u8], out: &mut Vec<SsePiece>) -> bool {
        if self.event_raw.len() <= MAX_SSE_EVENT_BYTES {
            return false;
        }
        self.trigger_overflow(remaining, out);
        true
    }

    fn trigger_overflow(&mut self, remaining: &[u8], out: &mut Vec<SsePiece>) {
        let mut flushed = std::mem::take(&mut self.event_raw);
        flushed.extend_from_slice(remaining);
        self.pending_lf = false;
        self.pending_lf_appends = false;
        self.line_start = 0;
        self.disabled = true;
        self.size_exceeded = true;
        self.line_has_content = false;
        if !flushed.is_empty() {
            out.push(SsePiece::Raw(Bytes::from(flushed)));
        }
    }

    fn finish(&mut self) -> Vec<SsePiece> {
        let mut out = Vec::new();
        if self.disabled {
            return out;
        }
        if !self.bom_done {
            self.bom_done = true;
            let buffered = std::mem::take(&mut self.bom_buffer);
            if !buffered.is_empty() {
                out.push(SsePiece::Raw(Bytes::from(buffered)));
            }
            return out;
        }
        self.pending_lf = false;
        self.pending_lf_appends = false;
        if !self.event_raw.is_empty() {
            out.push(SsePiece::Raw(Bytes::from(std::mem::take(
                &mut self.event_raw,
            ))));
            self.line_has_content = false;
            self.line_start = 0;
        }
        out
    }
}

fn split_sse_lines(raw: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut lines = Vec::new();
    let mut content = Vec::new();
    let mut index = 0usize;
    while index < raw.len() {
        match raw[index] {
            b'\r' => {
                if index + 1 < raw.len() && raw[index + 1] == b'\n' {
                    lines.push((std::mem::take(&mut content), b"\r\n".to_vec()));
                    index += 2;
                } else {
                    lines.push((std::mem::take(&mut content), b"\r".to_vec()));
                    index += 1;
                }
            }
            b'\n' => {
                lines.push((std::mem::take(&mut content), b"\n".to_vec()));
                index += 1;
            }
            byte => {
                content.push(byte);
                index += 1;
            }
        }
    }
    if !content.is_empty() {
        lines.push((content, Vec::new()));
    }
    lines
}

fn sse_data_value(content: &[u8]) -> Option<Vec<u8>> {
    if content == b"data" {
        Some(Vec::new())
    } else if content.starts_with(b"data:") {
        let rest = &content[5..];
        let rest = if rest.first() == Some(&b' ') {
            &rest[1..]
        } else {
            rest
        };
        Some(rest.to_vec())
    } else {
        None
    }
}

/// Stateful response-stage rewriter for an SSE streaming response.
pub(crate) struct StreamingResponseRewrite {
    rules: Vec<StreamingRuleState>,
    has_body_actions: bool,
    parser: SseEventStreamState,
    body_changed: bool,
    size_exceeded: bool,
    output_size_exceeded: bool,
    total_output_exceeded: bool,
}

impl StreamingResponseRewrite {
    /// Build the streaming rewriter and apply response-header rewrite actions
    /// immediately to `response_headers`.
    pub(crate) fn new(
        snapshot: &RuntimeRuleSnapshot,
        workspace_id: &str,
        request: &ParsedProxyRequest,
        response_headers: &mut HeaderMap,
    ) -> Self {
        let mut rewriter = Self::build(snapshot, workspace_id, request);
        let plain_body_output = rewriter.has_body_actions;
        rewriter.apply_header_actions(response_headers, plain_body_output);
        rewriter
    }

    /// Select the matching rules once without applying header actions yet.
    /// The buffered path uses this so header actions can be executed once on
    /// the final header map after the body outcome is known.
    fn build(
        snapshot: &RuntimeRuleSnapshot,
        workspace_id: &str,
        request: &ParsedProxyRequest,
    ) -> Self {
        let mut rules = Vec::new();
        let mut has_body_actions = false;
        for rule in active_rewrite_rules_for_snapshot(snapshot, workspace_id, "response", request) {
            let mut state = StreamingRuleState {
                rule: rule.clone(),
                started_at: Instant::now(),
                entries: Vec::new(),
                any_success: false,
                any_skipped: false,
                first_error: None,
                body_actions: Vec::new(),
                pending_header_actions: Vec::new(),
                adopted_events: 0,
                unchanged_events: 0,
                fallback_events: 0,
            };
            let actions = expand_rewrite_actions(&rule);
            for (index, action) in actions.iter().enumerate() {
                let sequence = index as u32;
                match action {
                    ExpandedRewriteAction::Known {
                        kind: RewriteActionType::Header,
                        payload,
                    } => match parse_payload::<RewriteHeaderPayload>(&rule.id, "header", payload) {
                        Ok(parsed) => {
                            state.pending_header_actions.push((sequence, parsed));
                        }
                        Err(error) => {
                            state.first_error.get_or_insert(error.clone());
                            state.entries.push(trace_entry(
                                sequence,
                                "error",
                                None,
                                None,
                                None,
                                Some(error),
                            ));
                        }
                    },
                    ExpandedRewriteAction::Known {
                        kind: RewriteActionType::Body,
                        payload,
                    } => match parse_payload::<RewriteBodyPayload>(&rule.id, "body", payload) {
                        Ok(parsed) => {
                            if !parsed.target.eq_ignore_ascii_case("response") {
                                state.entries.push(trace_entry(
                                    sequence,
                                    "skip",
                                    Some("body".to_string()),
                                    None,
                                    None,
                                    Some(
                                        "body target does not apply to response stage".to_string(),
                                    ),
                                ));
                                state.any_skipped = true;
                            } else {
                                let mode = parsed.mode.as_deref().unwrap_or("replace");
                                let existing_only = mode == "existingFields";
                                if existing_only || mode.eq_ignore_ascii_case("fields") {
                                    has_body_actions = true;
                                    state.body_actions.push(StreamingBodyActionState {
                                        sequence,
                                        payload: parsed,
                                        any_success: false,
                                        any_skipped: false,
                                        first_error: None,
                                        sample_entries: None,
                                        sample_is_success: false,
                                        error_entry: None,
                                        applied_events: 0,
                                    });
                                } else {
                                    let message =
                                        "streaming SSE body rewrite only supports fields mode"
                                            .to_string();
                                    state.first_error.get_or_insert(message.clone());
                                    state.entries.push(trace_entry(
                                        sequence,
                                        "error",
                                        Some("body".to_string()),
                                        None,
                                        None,
                                        Some(message),
                                    ));
                                }
                            }
                        }
                        Err(error) => {
                            state.first_error.get_or_insert(error.clone());
                            state.entries.push(trace_entry(
                                sequence,
                                "error",
                                None,
                                None,
                                None,
                                Some(error),
                            ));
                        }
                    },
                    ExpandedRewriteAction::Known {
                        kind: kind @ (RewriteActionType::Query | RewriteActionType::Redirect),
                        ..
                    } => {
                        state.entries.push(trace_entry(
                            sequence,
                            "skip",
                            Some(kind.as_str().to_string()),
                            None,
                            None,
                            Some("rewrite type does not apply to response stage".to_string()),
                        ));
                        state.any_skipped = true;
                    }
                    ExpandedRewriteAction::Unsupported { .. }
                    | ExpandedRewriteAction::Malformed { .. } => {
                        if let Some((key, message)) =
                            invalid_action_trace(&rule.id, sequence, action)
                        {
                            state.first_error.get_or_insert(message.clone());
                            state.entries.push(trace_entry(
                                sequence,
                                "error",
                                key,
                                None,
                                None,
                                Some(message),
                            ));
                        }
                    }
                }
            }
            rules.push(state);
        }
        Self {
            rules,
            has_body_actions,
            parser: SseEventStreamState::new(),
            body_changed: false,
            size_exceeded: false,
            output_size_exceeded: false,
            total_output_exceeded: false,
        }
    }

    fn apply_header_actions(&mut self, response_headers: &mut HeaderMap, plain_body_output: bool) {
        let mut pending_content_encoding: Vec<(usize, usize)> = Vec::new();
        let mut undelivered_content_encoding: Vec<(usize, usize)> = Vec::new();
        for (rule_idx, rule) in self.rules.iter_mut().enumerate() {
            for (sequence, payload) in std::mem::take(&mut rule.pending_header_actions) {
                let touches_content_encoding = payload.target.eq_ignore_ascii_case("response")
                    && payload.header_name.eq_ignore_ascii_case("content-encoding");
                let sets_non_identity = !payload.operation.eq_ignore_ascii_case("remove")
                    && payload
                        .value
                        .as_deref()
                        .is_some_and(|value| !value.trim().eq_ignore_ascii_case("identity"));
                if plain_body_output
                    && touches_content_encoding
                    && !payload.operation.eq_ignore_ascii_case("remove")
                    && sets_non_identity
                {
                    rule.any_skipped = true;
                    rule.entries.push(trace_entry(
                        sequence,
                        "skip",
                        Some(payload.header_name.clone()),
                        None,
                        None,
                        Some(
                            "body was rewritten as plain bytes; Content-Encoding rewrite skipped without re-encoding"
                                .to_string(),
                        ),
                    ));
                    continue;
                }
                match apply_response_header_action(
                    payload,
                    &rule.rule.id,
                    response_headers,
                    sequence,
                    &mut rule.entries,
                ) {
                    Ok("success") => {
                        rule.any_success = true;
                        if touches_content_encoding {
                            undelivered_content_encoding.append(&mut pending_content_encoding);
                            if sets_non_identity {
                                let entry_idx = rule.entries.len().saturating_sub(1);
                                pending_content_encoding.push((rule_idx, entry_idx));
                            }
                        }
                    }
                    Ok("skipped") => rule.any_skipped = true,
                    Ok(_) => {}
                    Err(error) => {
                        rule.first_error.get_or_insert(error.clone());
                        rule.entries.push(trace_entry(
                            sequence,
                            "error",
                            None,
                            None,
                            None,
                            Some(error),
                        ));
                    }
                }
            }
        }
        for (rule_idx, entry_idx) in undelivered_content_encoding {
            if let Some(entry) = self
                .rules
                .get_mut(rule_idx)
                .and_then(|rule| rule.entries.get_mut(entry_idx))
            {
                entry.kind = "skip".to_string();
                entry.after = None;
                entry.message = Some(
                    "Content-Encoding header change was not delivered: superseded by a later header action"
                        .to_string(),
                );
            }
            if let Some(rule) = self.rules.get_mut(rule_idx) {
                rule.any_success = rule.adopted_events > 0
                    || rule.entries.iter().any(|entry| entry.kind == "header");
                rule.any_skipped =
                    rule.any_skipped || rule.entries.iter().any(|entry| entry.kind == "skip");
            }
        }
    }

    fn from_single_field_action(rule_id: &str, sequence: u32, payload: RewriteBodyPayload) -> Self {
        let rule = RewriteRule {
            actions: None,
            enabled: true,
            id: rule_id.to_string(),
            r#match: RewriteRuleMatch {
                match_type: None,
                methods: Vec::new(),
                stage: "response".to_string(),
                url_pattern: String::new(),
            },
            name: rule_id.to_string(),
            note: None,
            payload: Value::Null,
            priority: 0,
            rewrite_type: "body".to_string(),
            workspace_id: String::new(),
        };
        Self {
            rules: vec![StreamingRuleState {
                rule,
                started_at: Instant::now(),
                entries: Vec::new(),
                any_success: false,
                any_skipped: false,
                first_error: None,
                pending_header_actions: Vec::new(),
                adopted_events: 0,
                unchanged_events: 0,
                fallback_events: 0,
                body_actions: vec![StreamingBodyActionState {
                    sequence,
                    payload,
                    any_success: false,
                    any_skipped: false,
                    first_error: None,
                    sample_entries: None,
                    sample_is_success: false,
                    error_entry: None,
                    applied_events: 0,
                }],
            }],
            has_body_actions: true,
            parser: SseEventStreamState::new(),
            body_changed: false,
            size_exceeded: false,
            output_size_exceeded: false,
            total_output_exceeded: false,
        }
    }

    fn append_outputs_bounded(
        &mut self,
        out: &mut Vec<u8>,
        outputs: Vec<Bytes>,
        max_output_bytes: usize,
    ) -> Option<()> {
        for chunk in outputs {
            if out.len().saturating_add(chunk.len()) > max_output_bytes {
                self.total_output_exceeded = true;
                return None;
            }
            out.extend_from_slice(&chunk);
        }
        Some(())
    }

    /// Apply the rewrite to a complete buffered SSE body, accumulating output
    /// incrementally and enforcing a total byte cap. Returns `None` when the
    /// cap is exceeded (the caller keeps the original response).
    fn apply_to_complete_body(&mut self, body: &[u8], max_output_bytes: usize) -> Option<Vec<u8>> {
        let mut remaining = Bytes::copy_from_slice(body);
        let mut out = Vec::new();
        while !remaining.is_empty() {
            let before = remaining.len();
            let outputs = self.transform_partial(&mut remaining);
            self.append_outputs_bounded(&mut out, outputs, max_output_bytes)?;
            if remaining.len() == before {
                break;
            }
        }
        let tail = self.finish();
        self.append_outputs_bounded(&mut out, tail, max_output_bytes)?;
        Some(out)
    }

    /// Process as much of `input` as needed to produce the next piece of
    /// output, advancing `input` past consumed bytes. The caller can apply
    /// downstream backpressure between calls, so transformed events are
    /// never accumulated ahead of the downstream channel.
    pub(crate) fn transform_partial(&mut self, input: &mut Bytes) -> Vec<Bytes> {
        if !self.has_body_actions {
            if input.is_empty() {
                return Vec::new();
            }
            return vec![std::mem::take(input)];
        }
        let (pieces, consumed) = self.parser.push_limited(&input[..]);
        if consumed > 0 {
            let _ = input.split_to(consumed);
        }
        let out = self.process_pieces(pieces);
        if self.parser.size_exceeded {
            self.size_exceeded = true;
        }
        if self.parser.bom_stripped {
            self.body_changed = true;
        }
        out
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn transform_chunk(&mut self, chunk: Bytes) -> Vec<Bytes> {
        let mut remaining = chunk;
        let mut out = Vec::new();
        while !remaining.is_empty() {
            let before = remaining.len();
            out.extend(self.transform_partial(&mut remaining));
            if remaining.len() == before {
                break;
            }
        }
        out
    }

    pub(crate) fn finish(&mut self) -> Vec<Bytes> {
        if !self.has_body_actions {
            return Vec::new();
        }
        let pieces = self.parser.finish();
        let out = self.process_pieces(pieces);
        if self.parser.size_exceeded {
            self.size_exceeded = true;
        }
        out
    }

    pub(crate) fn body_changed(&self) -> bool {
        self.body_changed
    }

    pub(crate) fn had_successful_rewrite(&self) -> bool {
        self.rules.iter().any(|rule| rule.adopted_events > 0)
    }

    pub(crate) fn total_output_exceeded(&self) -> bool {
        self.total_output_exceeded
    }

    pub(crate) fn size_exceeded(&self) -> bool {
        self.size_exceeded
    }

    pub(crate) fn output_size_exceeded(&self) -> bool {
        self.output_size_exceeded
    }

    fn process_pieces(&mut self, pieces: Vec<SsePiece>) -> Vec<Bytes> {
        let mut out = Vec::new();
        for piece in pieces {
            match piece {
                SsePiece::Raw(bytes) => {
                    if !bytes.is_empty() {
                        out.push(bytes);
                    }
                }
                SsePiece::Event(event) => {
                    let bytes = self.transform_event(&event);
                    if !bytes.is_empty() {
                        out.push(bytes);
                    }
                }
            }
        }
        out
    }

    fn transform_event(&mut self, raw: &[u8]) -> Bytes {
        let lines = split_sse_lines(raw);
        let mut data_lines: Vec<(usize, Vec<u8>)> = Vec::new();
        for (index, (content, _)) in lines.iter().enumerate() {
            if let Some(value) = sse_data_value(content) {
                data_lines.push((index, value));
            }
        }
        if data_lines.is_empty() {
            return Bytes::copy_from_slice(raw);
        }
        let mut data: Vec<u8> = Vec::new();
        for (position, (_, value)) in data_lines.iter().enumerate() {
            if position > 0 {
                data.push(b'\n');
            }
            data.extend_from_slice(value);
        }
        let original_data = data.clone();
        // (rule_idx, action_idx, field_entries, changed_bytes)
        let mut event_records: Vec<(usize, usize, Vec<RewriteTraceEntry>, bool)> = Vec::new();
        for (rule_idx, rule) in self.rules.iter_mut().enumerate() {
            for (action_idx, action) in rule.body_actions.iter_mut().enumerate() {
                action.applied_events += 1;
                let mode = action.payload.mode.as_deref().unwrap_or("replace");
                let existing_only = mode == "existingFields";
                let fields = action.payload.fields.as_deref().unwrap_or(&[]);
                match apply_body_field_rewrite(
                    &data,
                    None,
                    fields,
                    existing_only,
                    action.payload.require_all_existing.unwrap_or(false),
                ) {
                    Ok((rewritten, field_entries)) => {
                        let all_skip = field_entries.iter().all(|entry| entry.kind == "skip");
                        if existing_only && all_skip {
                            action.any_skipped = true;
                            rule.any_skipped = true;
                            if action.sample_entries.is_none() {
                                action.sample_entries = Some(field_entries);
                                action.sample_is_success = false;
                            }
                        } else {
                            let changed = rewritten != data;
                            if changed {
                                data = rewritten;
                            }
                            // Success is only recorded after the event's
                            // rebuilt output is actually adopted. The `changed`
                            // flag keeps actions that only observed an already
                            // target value from being credited for another
                            // rule's changes.
                            event_records.push((rule_idx, action_idx, field_entries, changed));
                        }
                    }
                    Err(error) => {
                        action.first_error.get_or_insert_with(|| error.clone());
                        rule.first_error.get_or_insert_with(|| error.clone());
                        if action.error_entry.is_none() {
                            action.error_entry = Some(trace_entry(
                                action.sequence,
                                "error",
                                Some("body".to_string()),
                                None,
                                None,
                                Some(error),
                            ));
                        }
                    }
                }
            }
        }
        let data_indices: Vec<usize> = data_lines.iter().map(|(index, _)| *index).collect();
        let first_data_index = data_indices[0];
        // Use ONE newline style for the whole rebuilt event. Reusing the first
        // data line's ending while keeping a different ending on the trailing
        // blank line can merge a CR + LF into a single CRLF and swallow the
        // event boundary (e.g. last data line ends CR, blank line ends LF).
        let newline = lines
            .get(first_data_index)
            .map(|(_, ending)| ending.clone())
            .filter(|ending| !ending.is_empty())
            .unwrap_or_else(|| b"\n".to_vec());

        if data == original_data {
            // No bytes changed for this event: record which rules observed an
            // already-target value, but none of them adopted a rewrite.
            let mut unchanged_rules: Vec<usize> = Vec::new();
            for (rule_idx, action_idx, entries, _changed) in event_records {
                let rule = &mut self.rules[rule_idx];
                let action = &mut rule.body_actions[action_idx];
                action.any_success = true;
                if !action.sample_is_success {
                    action.sample_entries = Some(entries);
                    action.sample_is_success = true;
                }
                if !unchanged_rules.contains(&rule_idx) {
                    rule.unchanged_events += 1;
                    unchanged_rules.push(rule_idx);
                }
            }
            return Bytes::copy_from_slice(raw);
        }

        let parts: Vec<&[u8]> = data.split(|&byte| byte == b'\n').collect();
        let rebuilt_data_len = parts.iter().fold(0usize, |total, part| {
            total
                .saturating_add(b"data: ".len())
                .saturating_add(part.len())
                .saturating_add(newline.len())
        });
        let mut rebuilt_non_data_len = 0usize;
        let mut data_cursor_for_estimate = 0usize;
        for (index, (content, _)) in lines.iter().enumerate() {
            let is_data = data_cursor_for_estimate < data_indices.len()
                && data_indices[data_cursor_for_estimate] == index;
            if is_data {
                data_cursor_for_estimate += 1;
            } else {
                rebuilt_non_data_len = rebuilt_non_data_len
                    .saturating_add(content.len())
                    .saturating_add(newline.len());
            }
        }
        let estimated_output_len = rebuilt_data_len.saturating_add(rebuilt_non_data_len);
        if estimated_output_len > MAX_SSE_REWRITE_OUTPUT_BYTES {
            // Event-level atomic rollback: every action for this event is
            // discarded together. Rules whose action actually changed bytes
            // count as fallback; rules that only observed unchanged data are
            // counted as unchanged.
            self.output_size_exceeded = true;
            let mut rule_any_changed: Vec<(usize, bool)> = Vec::new();
            for (rule_idx, _action_idx, _entries, changed) in &event_records {
                if let Some((_, flag)) = rule_any_changed
                    .iter_mut()
                    .find(|(index, _)| *index == *rule_idx)
                {
                    *flag |= *changed;
                } else {
                    rule_any_changed.push((*rule_idx, *changed));
                }
            }
            for (rule_idx, any_changed) in &rule_any_changed {
                if *any_changed {
                    self.rules[*rule_idx].fallback_events += 1;
                } else {
                    self.rules[*rule_idx].unchanged_events += 1;
                }
                // Drop field diffs for rolled-back actions; preserve only
                // before==after entries for untouched rules.
                for (record_rule, action_idx, entries, changed) in &event_records {
                    if record_rule == rule_idx && !changed {
                        let action = &mut self.rules[*rule_idx].body_actions[*action_idx];
                        action.any_success = true;
                        if !action.sample_is_success {
                            action.sample_entries = Some(entries.clone());
                            action.sample_is_success = true;
                        }
                    }
                }
            }
            return Bytes::copy_from_slice(raw);
        }

        // Event accepted: aggregate per rule. Only actions that actually
        // changed bytes count as adopted rewrites.
        let mut rule_any_changed: Vec<(usize, bool)> = Vec::new();
        for (rule_idx, _action_idx, _entries, changed) in &event_records {
            if let Some((_, flag)) = rule_any_changed
                .iter_mut()
                .find(|(index, _)| *index == *rule_idx)
            {
                *flag |= *changed;
            } else {
                rule_any_changed.push((*rule_idx, *changed));
            }
        }
        for (rule_idx, any_changed) in &rule_any_changed {
            let rule = &mut self.rules[*rule_idx];
            if *any_changed {
                rule.adopted_events += 1;
                rule.any_success = true;
            } else {
                rule.unchanged_events += 1;
            }
        }
        for (rule_idx, action_idx, entries, _changed) in event_records {
            let rule = &mut self.rules[rule_idx];
            let action = &mut rule.body_actions[action_idx];
            action.any_success = true;
            if !action.sample_is_success {
                action.sample_entries = Some(entries);
                action.sample_is_success = true;
            }
        }
        self.body_changed = true;
        let mut out = Vec::with_capacity(estimated_output_len);
        let mut emitted_data = false;
        let mut data_cursor = 0usize;
        for (index, (content, _line_ending)) in lines.iter().enumerate() {
            let is_data_line =
                data_cursor < data_indices.len() && data_indices[data_cursor] == index;
            if is_data_line {
                data_cursor += 1;
                if !emitted_data {
                    for part in &parts {
                        out.extend_from_slice(b"data: ");
                        out.extend_from_slice(part);
                        out.extend_from_slice(&newline);
                    }
                    emitted_data = true;
                }
                continue;
            }
            out.extend_from_slice(content);
            out.extend_from_slice(&newline);
        }
        Bytes::from(out)
    }

    pub(crate) fn into_traces(mut self) -> Vec<RewriteTrace> {
        let mut traces = Vec::new();
        let size_exceeded = self.size_exceeded;
        let output_size_exceeded = self.output_size_exceeded;
        let total_output_exceeded = self.total_output_exceeded;
        for rule in &mut self.rules {
            let has_body_actions = !rule.body_actions.is_empty();
            if total_output_exceeded && has_body_actions {
                // The buffered body rewrite rolled back as a whole: drop field
                // diffs that were never delivered, but keep header actions
                // that were actually applied to the response.
                for action in &mut rule.body_actions {
                    action.sample_entries = None;
                    action.error_entry = None;
                }
                let header_entries: Vec<RewriteTraceEntry> = rule
                    .entries
                    .drain(..)
                    .filter(|entry| entry.kind == "header")
                    .collect();
                rule.entries = header_entries;
                rule.entries.push(trace_entry(
                    0,
                    "skip",
                    Some("body".to_string()),
                    None,
                    None,
                    Some(format!(
                        "buffered SSE rewrite output exceeded {MAX_SSE_BUFFERED_OUTPUT_BYTES} bytes; original response kept unchanged; pending field changes were not applied"
                    )),
                ));
                let delivered_header = rule.entries.iter().any(|entry| entry.kind == "header");
                traces.push(build_rewrite_trace(
                    &rule.rule,
                    "response",
                    rule.started_at,
                    if delivered_header {
                        "success"
                    } else {
                        "skipped"
                    },
                    std::mem::take(&mut rule.entries),
                ));
                continue;
            }
            for action in &mut rule.body_actions {
                if let Some(entries) = action.sample_entries.take() {
                    rule.entries.extend(entries);
                }
                if let Some(error_entry) = action.error_entry.take() {
                    rule.entries.push(error_entry);
                }
                if action.applied_events == 0
                    && !action.any_success
                    && !action.any_skipped
                    && action.first_error.is_none()
                {
                    rule.entries.push(trace_entry(
                        action.sequence,
                        "skip",
                        Some("body".to_string()),
                        None,
                        None,
                        Some("no SSE data events observed; rule skipped".to_string()),
                    ));
                    rule.any_skipped = true;
                }
            }
            if size_exceeded && has_body_actions {
                rule.entries.push(trace_entry(
                    0,
                    "error",
                    Some("body".to_string()),
                    None,
                    None,
                    Some(format!(
                        "SSE event exceeded {MAX_SSE_EVENT_BYTES} bytes; streaming rewrite stopped and remaining bytes were passed through"
                    )),
                ));
            }
            if output_size_exceeded && rule.fallback_events > 0 {
                rule.entries.push(trace_entry(
                    0,
                    "error",
                    Some("body".to_string()),
                    None,
                    None,
                    Some(format!(
                        "{} event(s) rewritten, {} event(s) unchanged, {} event(s) passed through unchanged because the rewritten size exceeded {MAX_SSE_REWRITE_OUTPUT_BYTES} bytes",
                        rule.adopted_events, rule.unchanged_events, rule.fallback_events
                    )),
                ));
            }
            let delivered_header = rule.entries.iter().any(|entry| entry.kind == "header");
            let outcome = if size_exceeded && has_body_actions {
                "error"
            } else if rule.adopted_events > 0 || (rule.fallback_events > 0 && delivered_header) {
                "success"
            } else if rule.fallback_events > 0
                || rule.first_error.is_some()
                || rule.entries.iter().any(|entry| entry.kind == "error")
            {
                "error"
            } else if rule.any_success {
                "success"
            } else {
                "skipped"
            };
            if outcome == "error" && rule.entries.iter().all(|entry| entry.kind != "error") {
                rule.entries.push(trace_entry(
                    0,
                    "error",
                    None,
                    None,
                    None,
                    rule.first_error
                        .clone()
                        .or_else(|| Some("streaming rewrite failed".to_string())),
                ));
            }
            if outcome == "skipped" && rule.entries.is_empty() {
                rule.entries.push(trace_entry(
                    0,
                    "skip",
                    None,
                    None,
                    None,
                    Some("rule did not apply to the streaming response".to_string()),
                ));
            }
            traces.push(build_rewrite_trace(
                &rule.rule,
                "response",
                rule.started_at,
                outcome,
                std::mem::take(&mut rule.entries),
            ));
        }
        traces
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch_field(path: &str, value: &str, existing_type: &str) -> RewriteBodyFieldPayload {
        RewriteBodyFieldPayload {
            operation: Some("set".to_string()),
            path: path.to_string(),
            value: Some(value.to_string()),
            value_type: Some("json".to_string()),
            existing_type: Some(existing_type.to_string()),
        }
    }

    #[test]
    fn atomic_existing_fields_skip_everything_when_one_target_is_missing() {
        let fields = vec![
            patch_field("$.ab.new_checkout", "true", "scalar"),
            patch_field("$.ab.new_receipt", "true", "scalar"),
        ];
        let source = br#"{"ab":{"new_checkout":false}}"#;
        let (body, entries) = apply_body_field_rewrite(source, None, &fields, true, true).unwrap();
        assert_eq!(body, source, "an incomplete group must not be rewritten");
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry.kind == "skip"));
    }

    #[test]
    fn atomic_existing_fields_skip_when_a_value_category_changed() {
        let fields = vec![
            patch_field("$.ab.flag", "true", "scalar"),
            patch_field("$.ui.banners", "[]", "array"),
        ];
        let source = br#"{"ab":{"flag":false},"ui":{"banners":{}}}"#;
        let (body, entries) = apply_body_field_rewrite(source, None, &fields, true, true).unwrap();
        assert_eq!(body, source);
        assert!(entries.iter().all(|entry| entry.kind == "skip"));
    }

    #[test]
    fn atomic_existing_fields_apply_all_targets_together() {
        let fields = vec![
            patch_field("$.ab.flag", "true", "scalar"),
            patch_field("$.ui.banners", "[]", "array"),
        ];
        let (body, entries) = apply_body_field_rewrite(
            br#"{"ab":{"flag":false},"ui":{"banners":["x"]}}"#,
            None,
            &fields,
            true,
            true,
        )
        .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["ab"]["flag"], true);
        assert_eq!(body["ui"]["banners"], serde_json::json!([]));
        assert!(entries.iter().all(|entry| entry.kind != "skip"));
    }

    fn response_header_rule(value: Option<&str>) -> RewriteRule {
        RewriteRule {
            actions: None,
            enabled: true,
            id: "rewrite-response-header".to_string(),
            r#match: RewriteRuleMatch {
                match_type: None,
                methods: Vec::new(),
                stage: "response".to_string(),
                url_pattern: "example.com".to_string(),
            },
            name: "Rewrite response header".to_string(),
            note: None,
            payload: serde_json::json!({
                "headerName": "x-debug",
                "operation": "set",
                "target": "response",
                "value": value,
            }),
            priority: 10,
            rewrite_type: "header".to_string(),
            workspace_id: "default".to_string(),
        }
    }

    #[test]
    fn save_validation_rejects_unknown_and_malformed_rewrite_actions() {
        let valid = response_header_rule(Some("1"));
        assert!(validate_rewrite_rule_actions(&valid).is_ok());

        let mut unknown = valid.clone();
        unknown.rewrite_type = "mystery".into();
        assert!(validate_rewrite_rule_actions(&unknown)
            .unwrap_err()
            .contains("unsupported action type"));

        let mut unknown_in_array = valid.clone();
        unknown_in_array.actions = Some(vec![serde_json::json!({
            "rewriteType": "mystery",
            "payload": {}
        })]);
        assert!(validate_rewrite_rule_actions(&unknown_in_array)
            .unwrap_err()
            .contains("unsupported action type"));

        let mut malformed_array = valid.clone();
        malformed_array.actions = Some(vec![serde_json::json!({"rewriteType": "header"})]);
        assert!(validate_rewrite_rule_actions(&malformed_array)
            .unwrap_err()
            .contains("malformed action"));

        let mut invalid_payload = valid.clone();
        invalid_payload.payload = serde_json::json!({});
        assert!(validate_rewrite_rule_actions(&invalid_payload).is_err());

        let mut redirect = response_header_rule(None);
        redirect.rewrite_type = "redirect".into();
        redirect.payload = serde_json::json!({
            "preservePath": true,
            "preserveQuery": false,
            "targetUrl": "https://example.com/next"
        });
        assert!(validate_rewrite_rule_actions(&redirect).is_ok());
        redirect.actions = Some(vec![serde_json::json!({
            "rewriteType": "query",
            "payload": {"operation": "set", "paramName": "q", "value": "1"}
        })]);
        assert!(validate_rewrite_rule_actions(&redirect).is_ok());
    }

    fn response_with_debug_header() -> UpstreamResponse {
        let mut response = UpstreamResponse {
            body_truncated: false,
            connect_ms: 0,
            dns_ms: 0,
            connection_reused: None,
            connection_wait_ms: None,
            request_send_ms: None,
            response_body: b"body".to_vec(),
            response_body_size_bytes: 4,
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
            .insert("x-debug", HeaderValue::from_static("original"));
        response
    }

    // Regression: an invalid header value must fail the action with an error
    // trace entry instead of silently deleting the existing header while the
    // trace still recorded success.
    #[test]
    fn response_header_set_with_invalid_value_fails_and_preserves_header() {
        let rule = response_header_rule(Some("bad\nvalue"));
        let mut response = response_with_debug_header();
        let mut entries = Vec::new();

        let outcome = apply_one_response_rule(&rule, &mut response, false, &mut entries);

        assert!(outcome.is_err(), "invalid value must fail the rule");
        assert!(
            entries.iter().any(|entry| entry.kind == "error"),
            "an error trace entry must be recorded"
        );
        assert_eq!(
            response
                .response_headers
                .get("x-debug")
                .and_then(|value| value.to_str().ok()),
            Some("original"),
            "the existing header must not be removed on validation failure"
        );
    }

    // Regression: an invalid header name must also fail instead of being
    // silently ignored.
    #[test]
    fn response_header_set_with_invalid_name_fails() {
        let mut rule = response_header_rule(Some("value"));
        rule.payload = serde_json::json!({
            "headerName": "bad header name",
            "operation": "set",
            "target": "response",
            "value": "value",
        });
        let mut response = response_with_debug_header();
        let mut entries = Vec::new();

        let outcome = apply_one_response_rule(&rule, &mut response, false, &mut entries);

        assert!(outcome.is_err(), "invalid name must fail the rule");
        assert!(entries.iter().any(|entry| entry.kind == "error"));
    }

    // The valid path still replaces the header and succeeds.
    #[test]
    fn response_header_set_with_valid_value_replaces_header() {
        let rule = response_header_rule(Some("rewritten"));
        let mut response = response_with_debug_header();
        let mut entries = Vec::new();

        let outcome = apply_one_response_rule(&rule, &mut response, false, &mut entries);

        assert_eq!(outcome.ok(), Some("success"));
        assert_eq!(
            response
                .response_headers
                .get("x-debug")
                .and_then(|value| value.to_str().ok()),
            Some("rewritten")
        );
    }

    fn response_body_field_rule() -> RewriteRule {
        RewriteRule {
            actions: None,
            enabled: true,
            id: "rewrite-body-field".to_string(),
            r#match: RewriteRuleMatch {
                match_type: None,
                methods: Vec::new(),
                stage: "response".to_string(),
                url_pattern: "example.com".to_string(),
            },
            name: "Rewrite response body field".to_string(),
            note: None,
            payload: serde_json::json!({
                "contentType": "application/json",
                "fields": [{
                    "operation": "set",
                    "path": "$.user.name",
                    "value": "ada",
                    "valueType": "string",
                }],
                "mode": "fields",
                "target": "response",
            }),
            priority: 10,
            rewrite_type: "body".to_string(),
            workspace_id: "default".to_string(),
        }
    }

    fn gzip_json(plain: &[u8]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        use std::io::Write as _;

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(plain).unwrap();
        encoder.finish().unwrap()
    }

    // P1-7: upstream bodies keep their wire encoding. A Fields rewrite used to
    // parse the gzip bytes as JSON and fail forever on every compressing interface
    // (the script path already decodes). Decode first, then strip
    // content-encoding because plain bytes are written back.
    #[test]
    fn response_body_field_rewrite_handles_gzip_json() {
        let rule = response_body_field_rule();
        let mut response = response_with_debug_header();
        response.replace_response_body(gzip_json(br#"{"user":{"name":"grace"},"keep":1}"#));
        response
            .response_headers
            .insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        response
            .response_headers
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let mut entries = Vec::new();

        let outcome = apply_one_response_rule(&rule, &mut response, false, &mut entries);

        assert_eq!(outcome.ok(), Some("success"), "entries: {entries:?}");
        let body: serde_json::Value = serde_json::from_slice(&response.response_body)
            .expect("rewritten body must be plain JSON");
        assert_eq!(body["user"]["name"], "ada");
        assert_eq!(body["keep"], 1, "untouched fields must survive");
        assert!(
            response.response_headers.get(CONTENT_ENCODING).is_none(),
            "content-encoding must be stripped once plain bytes are written back"
        );
    }

    // P1-8: object key order must survive a Fields rewrite. serde_json's default
    // BTreeMap reordered every key, which breaks APIs that sign the raw JSON
    // string (the user edits one field, the whole body changes order).
    #[test]
    fn body_field_rewrite_patches_only_the_changed_value() {
        let mut rule = response_body_field_rule();
        rule.payload = serde_json::json!({
            "contentType": "application/json",
            "fields": [{
                "operation": "set",
                "path": "$.user.name",
                "value": "ada",
                "valueType": "string",
            }],
            "mode": "fields",
            "target": "response",
        });
        let mut response = response_with_debug_header();
        response.replace_response_body(
            br#"{"user":{"name":"grace"},"amount":1.50,"note":"a\tb","flags":[1, 2.50]}"#.to_vec(),
        );
        response
            .response_headers
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let mut entries = Vec::new();

        let outcome = apply_one_response_rule(&rule, &mut response, false, &mut entries);

        assert_eq!(outcome.ok(), Some("success"), "entries: {entries:?}");
        assert_eq!(
            String::from_utf8(response.response_body.clone()).unwrap(),
            r#"{"user":{"name":"ada"},"amount":1.50,"note":"a\tb","flags":[1, 2.50]}"#,
            "unrelated number literals, escapes and whitespace must be preserved"
        );
    }

    #[test]
    fn body_field_rewrite_falls_back_for_duplicate_keys() {
        let mut rule = response_body_field_rule();
        rule.payload = serde_json::json!({
            "contentType": "application/json",
            "fields": [{
                "operation": "set",
                "path": "$.token",
                "value": "patched",
                "valueType": "string",
            }],
            "mode": "fields",
            "target": "response",
        });
        let mut response = response_with_debug_header();
        response.replace_response_body(br#"{"token":"old","token":"newer"}"#.to_vec());
        response
            .response_headers
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let mut entries = Vec::new();

        let outcome = apply_one_response_rule(&rule, &mut response, false, &mut entries);

        assert_eq!(outcome.ok(), Some("success"), "entries: {entries:?}");
        let body: serde_json::Value = serde_json::from_slice(&response.response_body).unwrap();
        assert_eq!(body["token"], "patched");
    }

    // P2: a no-op Fields rule must not rewrite the whole body just to normalize
    // numbers/whitespace/escapes; signature-sensitive payloads depend on it.
    #[test]
    fn body_field_rewrite_preserves_bytes_when_nothing_changes() {
        let mut rule = response_body_field_rule();
        rule.payload = serde_json::json!({
            "contentType": "application/json",
            "fields": [{
                "operation": "set",
                "path": "$.user.name",
                "value": "grace",
                "valueType": "string",
            }],
            "mode": "fields",
            "target": "response",
        });
        let mut response = response_with_debug_header();
        let original = br#"{"user":{"name":"grace"},"amount":1.50,"note":"a\tb"}"#;
        response.replace_response_body(original.to_vec());
        response
            .response_headers
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let mut entries = Vec::new();

        let outcome = apply_one_response_rule(&rule, &mut response, false, &mut entries);

        assert_eq!(outcome.ok(), Some("success"), "entries: {entries:?}");
        assert_eq!(
            response.response_body.as_slice(),
            original,
            "a no-op field rewrite must keep the original bytes"
        );
    }

    #[test]
    fn response_body_field_rewrite_preserves_key_order() {
        let rule = response_body_field_rule();
        let mut response = response_with_debug_header();
        response.replace_response_body(br#"{"z":1,"a":2,"user":{"name":"grace"}}"#.to_vec());
        response
            .response_headers
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let mut entries = Vec::new();

        let outcome = apply_one_response_rule(&rule, &mut response, false, &mut entries);

        assert_eq!(outcome.ok(), Some("success"), "entries: {entries:?}");
        assert_eq!(
            String::from_utf8(response.response_body.clone()).unwrap(),
            r#"{"z":1,"a":2,"user":{"name":"ada"}}"#,
            "key order must be preserved across a field rewrite"
        );
    }
    fn streaming_request() -> ParsedProxyRequest {
        let url = Url::parse("http://example.com/events").unwrap();
        ParsedProxyRequest {
            body: Vec::new(),
            body_size_bytes: 0,
            body_truncated: false,
            client_address: None,
            headers: HeaderMap::new(),
            host: "example.com".to_string(),
            method: Method::GET,
            path: "/events".to_string(),
            protocol: "http".to_string(),
            query_params: Vec::new(),
            raw_request: String::new(),
            request_headers: Vec::new(),
            request_id: "streaming-rewrite-test".to_string(),
            url,
            tls_cipher_suite: None,
            tls_protocol: None,
        }
    }

    fn streaming_sse_rule(id: &str) -> RewriteRule {
        RewriteRule {
            actions: None,
            enabled: true,
            id: id.to_string(),
            r#match: RewriteRuleMatch {
                match_type: None,
                methods: Vec::new(),
                stage: "response".to_string(),
                url_pattern: "example.com".to_string(),
            },
            name: id.to_string(),
            note: None,
            payload: serde_json::json!({
                "contentType": "application/json",
                "fields": [
                    { "operation": "set", "path": "$.token", "value": "\"rewritten\"", "valueType": "json" }
                ],
                "mode": "fields",
                "target": "response",
                "text": ""
            }),
            priority: 10,
            rewrite_type: "body".to_string(),
            workspace_id: "default".to_string(),
        }
    }

    #[test]
    fn streaming_sse_rewrite_forwards_split_crlf_comment_heartbeats_without_stalling() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-crlf-heartbeat"));
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        let mut rewriter =
            StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);

        let input = b": ping\r\n: pong\r\n: pong2\r\n";
        let chunks: &[&[u8]] = &[b": ping\r", b"\n: pong\r", b"\n: pong2\r\n"];
        let mut output = Vec::new();
        for chunk in chunks {
            let produced = rewriter.transform_chunk(Bytes::copy_from_slice(chunk));
            assert!(
                !produced.is_empty(),
                "heartbeat chunk {chunk:?} was buffered instead of forwarded immediately"
            );
            for piece in produced {
                output.extend_from_slice(&piece);
            }
        }
        for piece in rewriter.finish() {
            output.extend_from_slice(&piece);
        }
        assert_eq!(
            output, input,
            "CRLF heartbeats split across chunks must stay intact"
        );
    }

    #[test]
    fn streaming_sse_transform_partial_yields_one_event_at_a_time() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-partial"));
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        let mut rewriter =
            StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);

        let input =
            b"data: {\"token\":\"a\"}\n\ndata: {\"token\":\"b\"}\n\ndata: {\"token\":\"c\"}\n\n";
        let mut remaining = Bytes::from_static(input);
        let mut produced_events = Vec::new();
        while !remaining.is_empty() {
            let before = remaining.len();
            let outputs = rewriter.transform_partial(&mut remaining);
            assert!(
                outputs.len() <= 1,
                "transform_partial must not materialize multiple events at once: {} outputs",
                outputs.len()
            );
            for output in outputs {
                produced_events.extend_from_slice(&output);
            }
            if remaining.len() == before {
                break;
            }
        }
        assert!(
            remaining.is_empty(),
            "input should be consumed one event at a time"
        );
        let events = parse_sse_data_events_for_test(&produced_events);
        let values: Vec<serde_json::Value> = events
            .iter()
            .map(|event| serde_json::from_str(event).unwrap())
            .collect();
        assert_eq!(values.len(), 3);
        for (index, value) in values.iter().enumerate() {
            assert_eq!(value["token"], "rewritten", "event {index}");
        }
    }

    #[test]
    fn streaming_sse_rewrite_handles_bom_cr_lf_and_multiline_data_across_chunks() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-fields"));
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        assert_eq!(
            streaming_response_rewrite_kind(&snapshot, "default", &request),
            StreamingRewriteKind::BodyFields
        );
        let mut rewriter =
            StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);

        let input = b"\xEF\xBB\xBF\
event: tick\r\ndata: {\"token\":\"a\"}\r\n\r\n\
data: {\"token\":\n\
data: \"b\"}\n\n\
event: ping\rdata: not-json\r\r\
data: {\"token\":\"c\"}\n\n";
        // Split across the BOM, inside a CRLF terminator, and inside the
        // multi-line JSON event.
        let split_points = [1usize, 4, 17, 21, 43, 60, 74, 92];
        let mut output = Vec::new();
        let mut start = 0usize;
        for point in split_points {
            if point <= start || point >= input.len() {
                continue;
            }
            for chunk in rewriter.transform_chunk(Bytes::copy_from_slice(&input[start..point])) {
                output.extend_from_slice(&chunk);
            }
            start = point;
        }
        for chunk in rewriter.transform_chunk(Bytes::copy_from_slice(&input[start..])) {
            output.extend_from_slice(&chunk);
        }
        for chunk in rewriter.finish() {
            output.extend_from_slice(&chunk);
        }
        let text = String::from_utf8(output).unwrap();
        assert!(!text.starts_with('\u{feff}'), "BOM must be stripped");
        assert!(
            text.contains("data: {\"token\":\"rewritten\"}\r\n"),
            "CRLF event rewritten: {text:?}"
        );
        assert!(
            text.contains("\"rewritten\""),
            "multi-line data rewritten: {text:?}"
        );
        assert!(
            text.contains("event: ping\rdata: not-json\r\r"),
            "non-JSON event preserved: {text:?}"
        );
        assert!(
            text.contains("data: {\"token\":\"rewritten\"}\n\n"),
            "LF event rewritten: {text:?}"
        );
        assert!(rewriter.body_changed());
        let traces = rewriter.into_traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].outcome, "success");
        assert!(traces[0]
            .entries
            .iter()
            .any(|entry| entry.kind == "body-field"));
    }

    #[test]
    fn streaming_sse_rewrite_forwards_comment_only_heartbeat_immediately() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-heartbeat"));
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        let mut rewriter =
            StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);

        let heartbeat = b": keepalive\n";
        let mut output = Vec::new();
        for chunk in rewriter.transform_chunk(Bytes::from_static(heartbeat)) {
            output.extend_from_slice(&chunk);
        }
        assert_eq!(
            output, heartbeat,
            "comment-only heartbeat must be forwarded without waiting for a blank line or data event"
        );
        assert!(rewriter.finish().is_empty());
    }

    #[test]
    fn streaming_sse_emits_cr_terminated_event_without_waiting_for_next_chunk() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-cr"));
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        let mut rewriter =
            StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);

        let first = rewriter.transform_chunk(Bytes::from_static(
            b"event: tick\rdata: {\"token\":\"a\"}\r\r",
        ));
        let output: Vec<u8> = first.iter().flat_map(|chunk| chunk.to_vec()).collect();
        let text = String::from_utf8(output).unwrap();
        assert!(
            text.contains("\"token\":\"rewritten\""),
            "CR-terminated event must be emitted immediately: {text:?}"
        );
        assert!(
            rewriter.finish().is_empty(),
            "no tail should remain after a complete event"
        );
    }

    fn parse_sse_data_events_for_test(bytes: &[u8]) -> Vec<String> {
        let mut events = Vec::new();
        let mut data_lines: Vec<Vec<u8>> = Vec::new();
        for (content, ending) in split_sse_lines(bytes) {
            if ending.is_empty() {
                break;
            }
            if content.is_empty() {
                if !data_lines.is_empty() {
                    let mut joined = Vec::new();
                    for (index, line) in data_lines.iter().enumerate() {
                        if index > 0 {
                            joined.push(b'\n');
                        }
                        joined.extend_from_slice(line);
                    }
                    events.push(String::from_utf8_lossy(&joined).into_owned());
                    data_lines.clear();
                }
                continue;
            }
            if content == b"data" {
                data_lines.push(Vec::new());
            } else if let Some(rest) = content.strip_prefix(b"data:") {
                let rest = if rest.first() == Some(&b' ') {
                    &rest[1..]
                } else {
                    rest
                };
                data_lines.push(rest.to_vec());
            }
        }
        events
    }

    #[test]
    fn streaming_sse_rewrite_preserves_event_boundaries_with_mixed_newlines() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-mixed-newlines"));
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        let mut rewriter =
            StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);

        // First event mixes CR, LF and CRLF across data lines and the blank
        // line; the second event uses a plain LF boundary. If a rebuilt data
        // line ends in CR and the trailing blank line ends in LF they must not
        // merge into one CRLF and swallow the event boundary.
        let input = b"data: {\"token\":\rdata: \"original\"}\n\n\
data: {\"token\":\"second\"}\n\n\
event: ping\rdata: plain\r\r";
        let mut output = Vec::new();
        for chunk in rewriter.transform_chunk(Bytes::from_static(input)) {
            output.extend_from_slice(&chunk);
        }
        for chunk in rewriter.finish() {
            output.extend_from_slice(&chunk);
        }
        let events = parse_sse_data_events_for_test(&output);
        assert_eq!(
            events.len(),
            3,
            "client must parse three separate events, got {events:?} from {:?}",
            String::from_utf8_lossy(&output)
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&events[0]).unwrap()["token"],
            "rewritten"
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&events[1]).unwrap()["token"],
            "rewritten"
        );
        assert_eq!(events[2], "plain");
    }

    #[test]
    fn streaming_sse_rewrite_keeps_unmodified_events_byte_identical_for_every_chunk_split() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-split-bytes"));
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let inputs: &[&[u8]] = &[
            b"event: ping\r\ndata: not-json\r\n\r\n",
            b"event: tick\rdata: not-json\r\r",
            b"data: not-json\n\n",
        ];
        for input in inputs {
            for split in 0..=input.len() {
                let mut headers = HeaderMap::new();
                let mut rewriter =
                    StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);
                let mut output = Vec::new();
                for chunk in rewriter.transform_chunk(Bytes::copy_from_slice(&input[..split])) {
                    output.extend_from_slice(&chunk);
                }
                for chunk in rewriter.transform_chunk(Bytes::copy_from_slice(&input[split..])) {
                    output.extend_from_slice(&chunk);
                }
                for chunk in rewriter.finish() {
                    output.extend_from_slice(&chunk);
                }
                assert_eq!(
                    output,
                    *input,
                    "split {split} changed unmodified event bytes for {:?}",
                    String::from_utf8_lossy(input)
                );
            }
            // Also feed byte-by-byte.
            let mut headers = HeaderMap::new();
            let mut rewriter =
                StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);
            let mut output = Vec::new();
            for byte in input.iter() {
                for chunk in rewriter.transform_chunk(Bytes::copy_from_slice(&[*byte])) {
                    output.extend_from_slice(&chunk);
                }
            }
            for chunk in rewriter.finish() {
                output.extend_from_slice(&chunk);
            }
            assert_eq!(
                output, *input,
                "byte-by-byte feeding changed unmodified event bytes"
            );
        }
    }

    #[test]
    fn streaming_sse_rewrite_large_multiline_event_is_processed_and_rewritten() {
        let manager = RewriteManager::new();
        let mut rule = streaming_sse_rule("sse-large-multiline");
        rule.payload["fields"] = serde_json::json!([
            { "operation": "set", "path": "$.k17000", "value": "999999", "valueType": "number" }
        ]);
        manager.save_rule(rule);
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        let mut rewriter =
            StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);

        let mut json = String::from("{");
        for index in 0..20000usize {
            if index > 0 {
                json.push_str(",\n");
            }
            json.push_str(&format!("\"k{index}\":{index}"));
        }
        json.push('}');
        let mut event = String::new();
        for line in json.split('\n') {
            event.push_str("data: ");
            event.push_str(line);
            event.push('\n');
        }
        event.push('\n');
        assert!(event.len() < MAX_SSE_EVENT_BYTES);

        let started = Instant::now();
        let mut output = Vec::new();
        for chunk in rewriter.transform_chunk(Bytes::from(event.clone())) {
            output.extend_from_slice(&chunk);
        }
        for chunk in rewriter.finish() {
            output.extend_from_slice(&chunk);
        }
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(3),
            "20k-line event rewrite took {elapsed:?}"
        );
        let events = parse_sse_data_events_for_test(&output);
        assert_eq!(events.len(), 1);
        let rewritten: serde_json::Value = serde_json::from_str(&events[0]).unwrap();
        assert_eq!(rewritten["k17000"], 999999.0);
        assert_eq!(rewritten["k19999"], 19999);
    }

    #[test]
    fn streaming_sse_rewrite_is_bounded_and_passes_through_after_limit() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-fields"));
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        let mut rewriter =
            StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);

        let mut input = b"data: ".to_vec();
        input.extend(std::iter::repeat_n(b'a', MAX_SSE_EVENT_BYTES + 10));
        let mut output = Vec::new();
        for chunk in rewriter.transform_chunk(Bytes::from(input.clone())) {
            output.extend_from_slice(&chunk);
        }
        assert_eq!(
            output, input,
            "overflowed event prefix and remainder must be passed through byte-for-byte"
        );
        assert!(rewriter.size_exceeded());

        let tail = Bytes::from_static(b"data: {\"token\":\"after\"}\n\n");
        let mut after = Vec::new();
        for chunk in rewriter.transform_chunk(tail.clone()) {
            after.extend_from_slice(&chunk);
        }
        assert_eq!(
            after,
            tail.as_ref(),
            "parsing stays disabled after overflow"
        );
        for chunk in rewriter.finish() {
            after.extend_from_slice(&chunk);
        }
        let traces = rewriter.into_traces();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].outcome, "error");
        assert!(traces[0].entries.iter().any(|entry| entry.kind == "error"));
    }

    #[test]
    fn streaming_header_preclean_allows_explicit_header_rules_after_stripping() {
        let manager = RewriteManager::new();
        manager.save_rule(streaming_sse_rule("sse-fields"));
        let mut header_rule = response_header_rule(Some("user-set-etag"));
        header_rule.priority = 20;
        header_rule.payload["headerName"] = serde_json::json!("etag");
        manager.save_rule(header_rule);
        let snapshot = manager.runtime_snapshot();
        let request = streaming_request();
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_LENGTH, HeaderValue::from_static("123"));
        headers.insert("etag", HeaderValue::from_static("upstream-etag"));
        headers.insert("digest", HeaderValue::from_static("sha-256=abc"));
        headers.insert("content-encoding", HeaderValue::from_static("identity"));

        strip_streaming_body_rewrite_headers(&mut headers);
        assert!(headers.get(CONTENT_LENGTH).is_none());
        assert!(headers.get("etag").is_none());
        assert!(headers.get("digest").is_none());
        assert!(headers.get("content-encoding").is_none());

        let rewriter = StreamingResponseRewrite::new(&snapshot, "default", &request, &mut headers);
        assert_eq!(
            headers.get("etag").and_then(|value| value.to_str().ok()),
            Some("user-set-etag"),
            "an explicit header rule after pre-cleaning must be preserved"
        );
        let traces = rewriter.into_traces();
        assert!(traces.iter().any(|trace| {
            trace.rule_id == "rewrite-response-header" && trace.outcome == "success"
        }));
    }
}
