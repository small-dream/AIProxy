use aiproxy_db::sessions::{
    list_ws_message_candidates, read_ws_payload_prefix, WsMessageCandidate,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::context::AppContext;
use crate::control_client::ControlCaller;
use crate::protocol::{ToolError, ToolMeta};
use crate::redaction::Redactor;

use super::sessions::require_session_id;

/// Serialized size of `{"items":[]}`, the empty response payload.
const ITEMS_WRAPPER_BYTES: usize = 12;
/// Reserve for the optional budget fields (`payloadTruncated*`), the
/// `redactionDegraded` marker and the JSON string quoting around a payload so
/// a truncated item always has room.
const TRUNCATION_RESERVE_BYTES: usize = 96;
/// Marker replacing the incomplete tail of a truncated payload view.
const REDACTION_TAIL_MASK_MARKER: &str = "[REDACTION_TAIL_MASKED]";

/// Byte index from which a truncated payload view should be masked, or `None`
/// when the prefix ends on a clean structural boundary.
///
/// The fetch budget cuts the raw prefix at an arbitrary byte boundary. When
/// the cut lands inside a quoted string — the classic case is a secret value
/// such as `"password":"sec…` — the quoted-key text rule never sees the
/// closing quote and the structured pass cannot parse the partial document,
/// so the secret's visible half would leak. Mask from the opening quote of
/// the unterminated string. When the prefix ends inside a bare token (a
/// number or `true`/`false`/`null`) mask from that token's start. Prefixes
/// ending on a delimiter keep their full text.
fn truncated_redaction_cut_index(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut in_string = false;
    let mut escaped = false;
    let mut string_start = 0usize;
    for (index, &byte) in bytes.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
            string_start = index;
        }
    }
    if in_string {
        return Some(string_start);
    }
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if end == 0 || !bytes[end - 1].is_ascii_alphanumeric() {
        return None;
    }
    let mut start = end;
    while start > 0 {
        let byte = bytes[start - 1];
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+' | b'e' | b'E') {
            start -= 1;
        } else {
            break;
        }
    }
    Some(start)
}

/// Mask the incomplete tail of a truncated payload view and set the
/// `redactionDegraded` marker. Only budget-truncated items with a payload are
/// affected; `payloadReturnedBytes` keeps reporting the raw prefix size the
/// view covers.
fn degrade_truncated_payload_tail(item: &mut Value) {
    let Some(text) = item.get("payloadText").and_then(Value::as_str) else {
        return;
    };
    if text.is_empty() {
        return;
    }
    let cut = truncated_redaction_cut_index(text);
    let masked = cut.map(|cut| {
        let mut masked = String::with_capacity(cut + REDACTION_TAIL_MASK_MARKER.len());
        masked.push_str(&text[..cut]);
        masked.push_str(REDACTION_TAIL_MASK_MARKER);
        masked
    });
    // The truncated view could not go through the structured key-based pass,
    // so mark it degraded even when the tail happens to end cleanly.
    item["redactionDegraded"] = Value::Bool(true);
    if let Some(masked) = masked {
        item["payloadText"] = Value::String(masked);
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GetWebSocketMessagesRequest {
    /// Exact session id or a unique prefix of at least 8 characters.
    pub session_id: String,
    /// Direction filter: `clientToServer` or `serverToClient` (case-insensitive).
    /// The aliases `client` and `server` are accepted and normalized.
    pub direction: Option<String>,
    /// Case-insensitive substring matched against text payloads.
    pub keyword: Option<String>,
    /// Page size, 1-100; default 50.
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<usize>,
    /// Opaque nextCursor returned by a previous WebSocket message call.
    pub cursor: Option<String>,
}

enum WsPageBuild {
    Page(Value, ToolMeta),
    TooSmall {
        required_bytes: usize,
        max_response_bytes: usize,
    },
}

pub async fn get_messages(
    state: &AppContext,
    request: GetWebSocketMessagesRequest,
    caller: ControlCaller<'_>,
) -> Result<(Value, ToolMeta), ToolError> {
    let config = state
        .ensure_capability(
            aiproxy_agent_control::AgentCapability::ReadWebSocket,
            format!("Read WebSocket messages for session {}", request.session_id),
            aiproxy_agent_control::AgentGrantScope {
                session_ids: vec![request.session_id.clone()],
                ..aiproxy_agent_control::AgentGrantScope::default()
            },
            "Reading WebSocket payloads requires temporary message access.".to_string(),
            caller,
        )
        .await?;
    if !state
        .capabilities()
        .is_some_and(|capabilities| capabilities.websocket_messages)
    {
        return Err(ToolError::new(
            "SCHEMA_INCOMPATIBLE",
            "WebSocket messages are unavailable until AIProxy migrates the database. Open AIProxy once, then retry.",
        ));
    }
    // P3: the JSON schema told the model to pass `client` / `server`, while the
    // implementation only accepted the storage values. Accept both (and any
    // casing) and normalize, so a schema-following call no longer fails.
    if let Some(direction) = &request.direction {
        normalize_direction(direction)?;
    }

    let redactor = Redactor::from_config(&config, &state.paths.data_dir)
        .map_err(|message| ToolError::new("INVALID_REDACTION_CONFIG", message))?;
    let session_id = require_session_id(state, &request.session_id).await?;
    let direction = match request.direction.as_deref() {
        Some(value) => Some(normalize_direction(value)?),
        None => None,
    };
    let keyword = request.keyword;
    let limit = request.limit.unwrap_or(50).clamp(1, 100);
    let cursor = request.cursor;
    let max_response_bytes = config.limits.max_response_bytes;

    // The database worker only materializes a bounded prefix of each payload,
    // redacts it, and stops as soon as the serialized page would exceed the
    // configured response budget. No full WS payload is loaded for a large row.
    let outcome = state
        .with_db(move |connection| {
            let candidates = list_ws_message_candidates(
                connection,
                &session_id,
                direction.as_deref(),
                keyword.as_deref(),
                limit,
                cursor.as_deref(),
            )?;
            let mut items: Vec<Value> = Vec::new();
            let mut used_bytes = 0usize;
            let mut fetched_payload_bytes = 0usize;
            let mut last_included_cursor: Option<String> = None;
            let mut included_all = true;
            let mut stopped_for_budget = false;
            let mut payload_budget_limited = false;

            for (index, candidate) in candidates.items.iter().enumerate() {
                let comma = usize::from(!items.is_empty());
                let Some(remaining_for_item) = max_response_bytes
                    .checked_sub(ITEMS_WRAPPER_BYTES)
                    .and_then(|budget| budget.checked_sub(used_bytes))
                    .and_then(|budget| budget.checked_sub(comma))
                else {
                    included_all = false;
                    stopped_for_budget = true;
                    break;
                };
                let is_binary = candidate.opcode.eq_ignore_ascii_case("binary");
                let needs_payload = candidate.has_payload_text && !is_binary;
                let probe = build_ws_item(candidate, Value::Null, Vec::new(), false, 0);
                let probe_bytes = serialized_len(&probe);
                let minimum_item_bytes = if needs_payload {
                    probe_bytes.saturating_add(TRUNCATION_RESERVE_BYTES)
                } else {
                    probe_bytes
                };
                if remaining_for_item < minimum_item_bytes {
                    if items.is_empty() {
                        let required = ITEMS_WRAPPER_BYTES
                            .saturating_add(probe_bytes)
                            .saturating_add(if needs_payload {
                                TRUNCATION_RESERVE_BYTES
                            } else {
                                0
                            });
                        return Ok(WsPageBuild::TooSmall {
                            required_bytes: required,
                            max_response_bytes,
                        });
                    }
                    included_all = false;
                    stopped_for_budget = true;
                    break;
                }

                let (item, budget_truncated) = if !needs_payload {
                    (probe, false)
                } else {
                    // Reserve room for the truncation markers and JSON quotes,
                    // then fetch no more than that many raw UTF-8 bytes. The
                    // page-wide fetch budget also bounds the total bytes read
                    // from SQLite even when redaction shrinks each payload.
                    let raw_cap = remaining_for_item
                        .saturating_sub(probe_bytes)
                        .saturating_sub(TRUNCATION_RESERVE_BYTES)
                        .min(max_response_bytes.saturating_sub(fetched_payload_bytes));
                    if raw_cap == 0 {
                        if items.is_empty() {
                            let required = ITEMS_WRAPPER_BYTES
                                .saturating_add(probe_bytes)
                                .saturating_add(TRUNCATION_RESERVE_BYTES);
                            return Ok(WsPageBuild::TooSmall {
                                required_bytes: required,
                                max_response_bytes,
                            });
                        }
                        included_all = false;
                        stopped_for_budget = true;
                        break;
                    }
                    let prefix = read_ws_payload_prefix(connection, &candidate.id, raw_cap)?;
                    let fetched_truncated = prefix.as_ref().is_some_and(|prefix| prefix.truncated);
                    let fetched_bytes = prefix.as_ref().map_or(0, |prefix| prefix.returned_bytes);
                    let raw_text = prefix.map(|prefix| prefix.text).unwrap_or_default();
                    fetched_payload_bytes = fetched_payload_bytes.saturating_add(fetched_bytes);
                    let redacted = redactor.redact_text(&raw_text);
                    match fit_ws_payload_item(
                        candidate,
                        &redacted.value,
                        redacted.fields,
                        remaining_for_item,
                        fetched_truncated,
                    ) {
                        Some(fitted) => fitted,
                        None => {
                            if items.is_empty() {
                                return Ok(WsPageBuild::TooSmall {
                                    required_bytes: ITEMS_WRAPPER_BYTES
                                        .saturating_add(probe_bytes)
                                        .saturating_add(TRUNCATION_RESERVE_BYTES),
                                    max_response_bytes,
                                });
                            }
                            included_all = false;
                            stopped_for_budget = true;
                            break;
                        }
                    }
                };
                let item_bytes = serialized_len(&item);
                if item_bytes > remaining_for_item {
                    // Defensive: fit_ws_payload_item and the no-payload probe
                    // are exact, so this should be unreachable.
                    if items.is_empty() {
                        let required = ITEMS_WRAPPER_BYTES.saturating_add(item_bytes);
                        return Ok(WsPageBuild::TooSmall {
                            required_bytes: required,
                            max_response_bytes,
                        });
                    }
                    included_all = false;
                    stopped_for_budget = true;
                    break;
                }
                used_bytes = used_bytes.saturating_add(comma).saturating_add(item_bytes);
                last_included_cursor = Some(candidate.cursor_after.clone());
                items.push(item);
                if budget_truncated {
                    payload_budget_limited = true;
                    included_all = index + 1 == candidates.items.len();
                    stopped_for_budget = true;
                    break;
                }
            }

            let has_more = !included_all || candidates.has_more;
            let next_cursor = if has_more { last_included_cursor } else { None };
            let budget_limited = payload_budget_limited || (stopped_for_budget && !included_all);
            let truncated = has_more || payload_budget_limited;
            let mut meta = ToolMeta::new(truncated, true, next_cursor);
            if budget_limited {
                meta = meta.with_truncated_reason("responseBudget");
            }
            Ok(WsPageBuild::Page(json!({ "items": items }), meta))
        })
        .await?;

    match outcome {
        WsPageBuild::Page(data, meta) => Ok((data, meta)),
        WsPageBuild::TooSmall {
            required_bytes,
            max_response_bytes,
        } => Err(ToolError::new(
            "RESULT_TOO_LARGE",
            "The tool result exceeds the configured Agent Access response limit. Narrow the query or request fewer fields.",
        )
        .with_details(json!({
            "resultBytes": required_bytes,
            "maxResponseBytes": max_response_bytes,
            "reason": "responseBudget",
        }))),
    }
}

fn serialized_len(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

fn build_ws_item(
    candidate: &WsMessageCandidate,
    payload_text: Value,
    redacted_fields: Vec<String>,
    budget_truncated: bool,
    returned_bytes: usize,
) -> Value {
    let is_binary = candidate.opcode.eq_ignore_ascii_case("binary");
    let mut item = json!({
        "id": candidate.id,
        "direction": candidate.direction,
        "timestamp": candidate.timestamp,
        "opcode": candidate.opcode,
        "payloadText": payload_text,
        "payloadSize": candidate.payload_size,
        "fin": candidate.fin,
        "truncated": candidate.truncated,
        "binaryPayloadOmitted": is_binary,
        "redactedFields": redacted_fields,
    });
    if budget_truncated {
        item["payloadTruncated"] = json!(true);
        item["payloadTruncatedReason"] = json!("responseBudget");
        item["payloadReturnedBytes"] = json!(returned_bytes);
        // Applied inside the item builder so the fit search's serialized-size
        // budget accounts for the marker and the tail mask.
        degrade_truncated_payload_tail(&mut item);
    }
    item
}

/// Build one redacted item whose serialized form fits `remaining_for_item`.
///
/// Returns `(item, budget_truncated)`. When the fetch was already capped or the
/// redacted view does not fit, the payload is trimmed at a UTF-8 code point
/// boundary, marked with `payloadTruncated=true`, and the caller stops the page
/// so the next cursor continues after this row. `None` means even an empty
/// truncated payload cannot fit in the remaining response budget.
fn fit_ws_payload_item(
    candidate: &WsMessageCandidate,
    redacted: &str,
    redacted_fields: Vec<String>,
    remaining_for_item: usize,
    fetch_truncated: bool,
) -> Option<(Value, bool)> {
    let full = build_ws_item(
        candidate,
        Value::String(redacted.to_string()),
        redacted_fields.clone(),
        fetch_truncated,
        redacted.len(),
    );
    if serialized_len(&full) <= remaining_for_item {
        return Some((full, fetch_truncated));
    }

    let empty = build_ws_item(
        candidate,
        Value::String(String::new()),
        redacted_fields.clone(),
        true,
        0,
    );
    if serialized_len(&empty) > remaining_for_item {
        return None;
    }
    let mut low = 0usize;
    let mut high = redacted.len();
    while low < high {
        let mut mid = low + (high - low).div_ceil(2);
        while mid > low && !redacted.is_char_boundary(mid) {
            mid -= 1;
        }
        if mid <= low {
            break;
        }
        let candidate_item = build_ws_item(
            candidate,
            Value::String(redacted[..mid].to_string()),
            redacted_fields.clone(),
            true,
            mid,
        );
        if serialized_len(&candidate_item) <= remaining_for_item {
            low = mid;
        } else {
            high = mid - 1;
            while high > low && !redacted.is_char_boundary(high) {
                high -= 1;
            }
        }
    }
    let item = build_ws_item(
        candidate,
        Value::String(redacted[..low].to_string()),
        redacted_fields,
        true,
        low,
    );
    (serialized_len(&item) <= remaining_for_item).then_some((item, true))
}

/// Map a caller-supplied direction onto the stored value, accepting the schema's
/// `client` / `server` aliases in any casing.
fn normalize_direction(value: &str) -> Result<String, ToolError> {
    let normalized = value.trim();
    if normalized.eq_ignore_ascii_case("clientToServer")
        || normalized.eq_ignore_ascii_case("client")
        || normalized.eq_ignore_ascii_case("c2s")
    {
        return Ok("clientToServer".to_string());
    }
    if normalized.eq_ignore_ascii_case("serverToClient")
        || normalized.eq_ignore_ascii_case("server")
        || normalized.eq_ignore_ascii_case("s2c")
    {
        return Ok("serverToClient".to_string());
    }

    Err(ToolError::invalid(
        "direction must be clientToServer or serverToClient (client/server are accepted aliases)",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // P3: the JSON schema advertised `client` / `server`, but the tool only
    // accepted the storage values, so a schema-following call failed.
    #[test]
    fn normalizes_direction_aliases_and_rejects_unknown_values() {
        assert_eq!(normalize_direction("client").unwrap(), "clientToServer");
        assert_eq!(
            normalize_direction("CLIENTTOSERVER").unwrap(),
            "clientToServer"
        );
        assert_eq!(normalize_direction("c2s").unwrap(), "clientToServer");
        assert_eq!(normalize_direction("server").unwrap(), "serverToClient");
        assert_eq!(normalize_direction(" Server ").unwrap(), "serverToClient");
        assert_eq!(normalize_direction("s2c").unwrap(), "serverToClient");

        for invalid in ["", "both", "upstream"] {
            assert!(normalize_direction(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn items_wrapper_constant_matches_serialized_empty_page() {
        assert_eq!(
            ITEMS_WRAPPER_BYTES,
            serde_json::to_vec(&json!({ "items": [] })).unwrap().len()
        );
    }
}
