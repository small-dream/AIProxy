use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::DbError;

// ---------------------------------------------------------------------------
// Session summary row (list view)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(PartialEq, Eq))]
#[serde(rename_all = "camelCase")]
pub struct SessionSummaryRow {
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
    pub failure_origin: Option<String>,
    pub failure_kind: Option<String>,
    pub failure_message: Option<String>,
}

// ---------------------------------------------------------------------------
// Session detail row (inspector view)
// ---------------------------------------------------------------------------

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub struct SessionDetailRow {
    pub id: String,
    pub session_summary_id: String,
    pub query_params: String,     // JSON array
    pub cookies: String,          // JSON array
    pub request_headers: String,  // JSON array
    pub response_headers: String, // JSON array
    pub raw_request: Option<String>,
    pub raw_response: Option<String>,
    pub client_address: Option<String>,
    pub server_ip: Option<String>,
    pub tls_cipher_suite: Option<String>,
    pub tls_protocol: Option<String>,
    pub request_body_ref: Option<String>,  // nullable JSON
    pub response_body_ref: Option<String>, // nullable JSON
    pub timing: Option<String>,            // nullable JSON
    pub trailers: Option<String>,          // nullable JSON
    pub h2_stream_id: Option<u32>,
    /// Whether the upstream connection for this session was tunneled through
    /// the configured upstream proxy. NULL when unknown/not applicable.
    pub via_upstream_proxy: Option<bool>,
    pub failure_message: Option<String>,
    /// Per-direction body capture state: `empty`, `present` or `dropped`.
    /// NULL means the state was never recorded (legacy rows or a pending
    /// record); callers must not mistake NULL for a confirmed empty body.
    pub request_body_state: Option<String>,
    pub response_body_state: Option<String>,
}

fn u128_to_i64_saturating(value: u128) -> i64 {
    value.min(i64::MAX as u128) as i64
}

// ---------------------------------------------------------------------------
// CRUD operations
// ---------------------------------------------------------------------------

/// Insert or update a session (summary + detail) in a single transaction.
pub fn upsert_session(
    conn: &Connection,
    summary: &SessionSummaryRow,
    detail: &SessionDetailRow,
) -> Result<(), DbError> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| DbError::query("begin upsert session transaction", e))?;
    upsert_session_in_tx(&tx, summary, detail)?;
    tx.commit()
        .map_err(|e| DbError::query("commit upsert session transaction", e))
}

pub(crate) fn upsert_session_in_tx(
    tx: &rusqlite::Transaction<'_>,
    summary: &SessionSummaryRow,
    detail: &SessionDetailRow,
) -> Result<(), DbError> {
    // H6: the detail row's FK (session_summary_id) must point at the summary
    // being upserted in the same call. A mismatch would silently cross-link a
    // detail (body/headers/timing) to the wrong session. The detail's own PK
    // (id) is intentionally independent (callers use "{summary_id}-detail").
    if detail.session_summary_id != summary.id {
        return Err(DbError::Validation(format!(
            "session_summary_id mismatch: detail '{}' != summary '{}'",
            detail.session_summary_id, summary.id
        )));
    }

    // Use UPDATE-or-INSERT instead of INSERT OR REPLACE: a REPLACE on
    // session_summaries triggers ON DELETE CASCADE on ws_messages,
    // script_runs, rewrite_runs, map_runs, throttle_runs and session_details
    // (foreign_keys=ON), silently wiping child rows on every re-insert.
    let affected = tx
        .execute(
            "UPDATE session_summaries
                SET method=?2, host=?3, path=?4, protocol=?5, scheme=?6, http_version=?7,
                    transport_protocol=?8, application_protocol=?9, started_at=?10,
                    finished_at=?11, duration_ms=?12, size_bytes=?13, status_code=?14,
                    url=?15, response_mime_type=?16, failure_origin=?17, failure_kind=?18
             WHERE id=?1",
            params![
                summary.id,
                summary.method,
                summary.host,
                summary.path,
                summary.protocol,
                summary.scheme,
                summary.http_version,
                summary.transport_protocol,
                summary.application_protocol,
                summary.started_at,
                summary.finished_at,
                u128_to_i64_saturating(summary.duration_ms),
                summary.size_bytes as i64,
                summary.status_code as i32,
                summary.url,
                summary.response_mime_type,
                summary.failure_origin,
                summary.failure_kind,
            ],
        )
        .map_err(|e| DbError::query("update session summary", e))?;

    if affected == 0 {
        tx.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, scheme, http_version, transport_protocol,
                 application_protocol, started_at, finished_at, duration_ms, size_bytes,
                 status_code, url, response_mime_type, failure_origin, failure_kind)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                summary.id,
                summary.method,
                summary.host,
                summary.path,
                summary.protocol,
                summary.scheme,
                summary.http_version,
                summary.transport_protocol,
                summary.application_protocol,
                summary.started_at,
                summary.finished_at,
                u128_to_i64_saturating(summary.duration_ms),
                summary.size_bytes as i64,
                summary.status_code as i32,
                summary.url,
                summary.response_mime_type,
                summary.failure_origin,
                summary.failure_kind,
            ],
        )
        .map_err(|e| DbError::query("insert session summary", e))?;
    }

    // D1: session_details is a strict 1:1 child of session_summaries, enforced by
    // `idx_session_details_summary_unique` (see run_migrations). Upsert on that
    // natural key in a single statement: two concurrent upserts of one session now
    // converge on the existing row instead of inserting a duplicate, and the
    // row's own `id` is left untouched so the documented "{summary_id}-detail"
    // convention stays stable. (session_details has no child tables, so a plain
    // upsert cannot cascade-delete anything.)
    // A database opened read-only or migrated by an older build may still lack
    // the optional body-state columns. Writable opens always migrate first, so
    // this fallback only keeps unmigrated/legacy callers working instead of
    // failing their upsert; the state is then simply not recorded.
    let body_states_available = crate::connection::table_has_columns(
        tx,
        "session_details",
        &["request_body_state", "response_body_state"],
    )?;
    if body_states_available {
        tx.execute(
            "INSERT INTO session_details
                (id, session_summary_id, query_params, cookies,
                 request_headers, response_headers, raw_request, raw_response,
                 client_address, server_ip, tls_cipher_suite, tls_protocol,
                 request_body_ref, response_body_ref, timing,
                 trailers, h2_stream_id, via_upstream_proxy, failure_message,
                 request_body_state, response_body_state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
             ON CONFLICT(session_summary_id) DO UPDATE SET
                 query_params=excluded.query_params,
                 cookies=excluded.cookies,
                 request_headers=excluded.request_headers,
                 response_headers=excluded.response_headers,
                 raw_request=excluded.raw_request,
                 raw_response=excluded.raw_response,
                 client_address=excluded.client_address,
                 server_ip=excluded.server_ip,
                 tls_cipher_suite=excluded.tls_cipher_suite,
                 tls_protocol=excluded.tls_protocol,
                 request_body_ref=excluded.request_body_ref,
                 response_body_ref=excluded.response_body_ref,
                 timing=excluded.timing,
                 trailers=excluded.trailers,
                 h2_stream_id=excluded.h2_stream_id,
                 via_upstream_proxy=excluded.via_upstream_proxy,
                 failure_message=excluded.failure_message,
                 request_body_state=excluded.request_body_state,
                 response_body_state=excluded.response_body_state",
            params![
                detail.id,
                detail.session_summary_id,
                detail.query_params,
                detail.cookies,
                detail.request_headers,
                detail.response_headers,
                detail.raw_request,
                detail.raw_response,
                detail.client_address,
                detail.server_ip,
                detail.tls_cipher_suite,
                detail.tls_protocol,
                detail.request_body_ref,
                detail.response_body_ref,
                detail.timing,
                detail.trailers,
                detail.h2_stream_id,
                detail.via_upstream_proxy,
                detail.failure_message,
                detail.request_body_state,
                detail.response_body_state,
            ],
        )
        .map_err(|e| DbError::query("upsert session detail", e))?;
    } else {
        tx.execute(
            "INSERT INTO session_details
                (id, session_summary_id, query_params, cookies,
                 request_headers, response_headers, raw_request, raw_response,
                 client_address, server_ip, tls_cipher_suite, tls_protocol,
                 request_body_ref, response_body_ref, timing,
                 trailers, h2_stream_id, via_upstream_proxy, failure_message)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
             ON CONFLICT(session_summary_id) DO UPDATE SET
                 query_params=excluded.query_params,
                 cookies=excluded.cookies,
                 request_headers=excluded.request_headers,
                 response_headers=excluded.response_headers,
                 raw_request=excluded.raw_request,
                 raw_response=excluded.raw_response,
                 client_address=excluded.client_address,
                 server_ip=excluded.server_ip,
                 tls_cipher_suite=excluded.tls_cipher_suite,
                 tls_protocol=excluded.tls_protocol,
                 request_body_ref=excluded.request_body_ref,
                 response_body_ref=excluded.response_body_ref,
                 timing=excluded.timing,
                 trailers=excluded.trailers,
                 h2_stream_id=excluded.h2_stream_id,
                 via_upstream_proxy=excluded.via_upstream_proxy,
                 failure_message=excluded.failure_message",
            params![
                detail.id,
                detail.session_summary_id,
                detail.query_params,
                detail.cookies,
                detail.request_headers,
                detail.response_headers,
                detail.raw_request,
                detail.raw_response,
                detail.client_address,
                detail.server_ip,
                detail.tls_cipher_suite,
                detail.tls_protocol,
                detail.request_body_ref,
                detail.response_body_ref,
                detail.timing,
                detail.trailers,
                detail.h2_stream_id,
                detail.via_upstream_proxy,
                detail.failure_message,
            ],
        )
        .map_err(|e| DbError::query("upsert session detail", e))?;
    }

    Ok(())
}

/// Load recent session summaries, ordered by started_at descending, up to `limit`.
pub fn load_recent_summaries(
    conn: &Connection,
    limit: usize,
) -> Result<Vec<SessionSummaryRow>, DbError> {
    let failure_fields =
        crate::connection::table_has_columns(
            conn,
            "session_summaries",
            &["failure_origin", "failure_kind"],
        )? && crate::connection::table_has_columns(conn, "session_details", &["failure_message"])?;
    let failure_columns = if failure_fields {
        "failure_origin, failure_kind,
         (SELECT d.failure_message FROM session_details d
          WHERE d.session_summary_id = session_summaries.id) AS failure_message"
    } else {
        "NULL AS failure_origin, NULL AS failure_kind, NULL AS failure_message"
    };
    let query = format!(
        "SELECT id, method, host, path, protocol, scheme, http_version,
                transport_protocol, application_protocol, started_at, finished_at,
                duration_ms, size_bytes, status_code, url, response_mime_type,
                {failure_columns}
         FROM session_summaries
         ORDER BY started_at DESC, id DESC
         LIMIT ?1"
    );
    let mut stmt = conn
        .prepare(&query)
        .map_err(|e| DbError::query("prepare load summaries", e))?;

    let rows: Result<Vec<SessionSummaryRow>, DbError> = stmt
        .query_map(params![limit as i64], row_to_summary)
        .map_err(|e| DbError::query("query summaries", e))?
        .map(|r| r.map_err(|e| DbError::query("decode session summary row", e)))
        .collect();

    rows
}

/// Load a single session summary by ID.
pub fn load_session_summary(
    conn: &Connection,
    id: &str,
) -> Result<Option<SessionSummaryRow>, DbError> {
    let failure_fields =
        crate::connection::table_has_columns(
            conn,
            "session_summaries",
            &["failure_origin", "failure_kind"],
        )? && crate::connection::table_has_columns(conn, "session_details", &["failure_message"])?;
    let failure_columns = if failure_fields {
        "failure_origin, failure_kind,
         (SELECT d.failure_message FROM session_details d
          WHERE d.session_summary_id = session_summaries.id) AS failure_message"
    } else {
        "NULL AS failure_origin, NULL AS failure_kind, NULL AS failure_message"
    };
    let query = format!(
        "SELECT id, method, host, path, protocol, scheme, http_version,
                transport_protocol, application_protocol, started_at, finished_at,
                duration_ms, size_bytes, status_code, url, response_mime_type,
                {failure_columns}
         FROM session_summaries
         WHERE id = ?1"
    );
    let result = conn.query_row(&query, params![id], row_to_summary);

    match result {
        Ok(summary) => Ok(Some(summary)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(DbError::query("load session summary", e)),
    }
}

/// Load a single session detail by ID.
pub fn load_session_detail(
    conn: &Connection,
    id: &str,
) -> Result<Option<SessionDetailRow>, DbError> {
    let failure_available =
        crate::connection::table_has_columns(conn, "session_details", &["failure_message"])?;
    let failure_column = if failure_available {
        "failure_message"
    } else {
        "NULL AS failure_message"
    };
    let body_states_available = crate::connection::table_has_columns(
        conn,
        "session_details",
        &["request_body_state", "response_body_state"],
    )?;
    let (request_state_column, response_state_column) = if body_states_available {
        ("request_body_state", "response_body_state")
    } else {
        ("NULL AS request_body_state", "NULL AS response_body_state")
    };
    let query = format!(
        "SELECT id, session_summary_id, query_params, cookies,
                request_headers, response_headers, raw_request, raw_response,
                client_address, server_ip, tls_cipher_suite, tls_protocol,
                request_body_ref, response_body_ref, timing,
                trailers, h2_stream_id, via_upstream_proxy, {failure_column},
                {request_state_column}, {response_state_column}
         FROM session_details WHERE session_summary_id=?1"
    );
    let result = conn.query_row(&query, params![id], row_to_detail);

    match result {
        Ok(detail) => Ok(Some(detail)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(DbError::query("load session detail", e)),
    }
}

/// Read both rows in one SQLite snapshot on a migrated desktop connection.
/// Read-only clients opening older schemas keep using the compatible loaders
/// above. The detail columns come first; the summary decoder uses names.
pub fn load_migrated_session_snapshot(
    conn: &Connection,
    id: &str,
) -> Result<Option<(SessionDetailRow, SessionSummaryRow)>, DbError> {
    let mut statement = conn
        .prepare_cached(
            "SELECT d.id AS detail_id, d.session_summary_id, d.query_params, d.cookies,
                    d.request_headers, d.response_headers, d.raw_request, d.raw_response,
                    d.client_address, d.server_ip, d.tls_cipher_suite, d.tls_protocol,
                    d.request_body_ref, d.response_body_ref, d.timing, d.trailers,
                    d.h2_stream_id, d.via_upstream_proxy, d.failure_message,
                    d.request_body_state, d.response_body_state,
                    s.id, s.method, s.host, s.path, s.protocol, s.scheme, s.http_version,
                    s.transport_protocol, s.application_protocol, s.started_at, s.finished_at,
                    s.duration_ms, s.size_bytes, s.status_code, s.url, s.response_mime_type,
                    s.failure_origin, s.failure_kind
             FROM session_summaries s JOIN session_details d ON d.session_summary_id = s.id
             WHERE s.id = ?1",
        )
        .map_err(|e| DbError::query("prepare session snapshot", e))?;
    let mut rows = statement
        .query([id])
        .map_err(|e| DbError::query("query session snapshot", e))?;
    let Some(row) = rows
        .next()
        .map_err(|e| DbError::query("read session snapshot", e))?
    else {
        return Ok(None);
    };
    let detail = row_to_detail(row).map_err(|e| DbError::query("load session detail", e))?;
    let summary = row_to_summary(row).map_err(|e| DbError::query("load session summary", e))?;
    Ok(Some((detail, summary)))
}

fn row_to_detail(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionDetailRow> {
    Ok(SessionDetailRow {
        id: row.get(0)?,
        session_summary_id: row.get(1)?,
        query_params: row.get(2)?,
        cookies: row.get(3)?,
        request_headers: row.get(4)?,
        response_headers: row.get(5)?,
        raw_request: row.get(6)?,
        raw_response: row.get(7)?,
        client_address: row.get(8)?,
        server_ip: row.get(9)?,
        tls_cipher_suite: row.get(10)?,
        tls_protocol: row.get(11)?,
        request_body_ref: row.get(12)?,
        response_body_ref: row.get(13)?,
        timing: row.get(14)?,
        trailers: row.get(15)?,
        h2_stream_id: row.get::<_, Option<i64>>(16)?.map(|v| v as u32),
        via_upstream_proxy: row.get::<_, Option<i64>>(17)?.map(|v| v != 0),
        failure_message: row.get(18)?,
        request_body_state: row.get(19)?,
        response_body_state: row.get(20)?,
    })
}

/// Maximum number of bound variables per statement. SQLite caps this at
/// `SQLITE_LIMIT_VARIABLE_NUMBER` (default 999, 32766 on newer builds), so
/// binding the entire id list at once makes `prepare` fail once the list grows
/// past the limit. 500 stays well under both ceilings.
pub(crate) const DELETE_SESSIONS_BATCH_SIZE: usize = 500;

/// Delete sessions by ID list. Returns the number of deleted summary rows.
///
/// IDs are deleted in batches of [`DELETE_SESSIONS_BATCH_SIZE`] so each
/// statement's placeholder count stays under SQLite's
/// `SQLITE_LIMIT_VARIABLE_NUMBER`. The whole operation runs in a single
/// transaction; if any batch fails the transaction is rolled back.
pub fn delete_sessions_by_ids(conn: &Connection, ids: &[String]) -> Result<usize, DbError> {
    if ids.is_empty() {
        return Ok(0);
    }

    let tx = conn
        .unchecked_transaction()
        .map_err(|e| DbError::query("begin delete sessions transaction", e))?;

    let mut total_deleted = 0usize;
    for chunk in ids.chunks(DELETE_SESSIONS_BATCH_SIZE) {
        let placeholders: Vec<String> = (0..chunk.len()).map(|i| format!("?{}", i + 1)).collect();
        let params: Vec<&dyn rusqlite::types::ToSql> = chunk
            .iter()
            .map(|id| id as &dyn rusqlite::types::ToSql)
            .collect();
        let placeholder_list = placeholders.join(",");

        // H5: rely on ON DELETE CASCADE for all child tables (session_details,
        // ws_messages, script_runs/script_run_entries, rewrite_runs/
        // rewrite_run_entries, map_runs, throttle_runs). All child FKs are
        // declared ON DELETE CASCADE and foreign_keys=ON (connection.rs). This
        // matches clear_all_sessions and avoids the maintenance trap where a
        // newly-added child table would be silently orphaned by this path but
        // correctly cascaded by clear_all_sessions. The previous hand-written
        // child->parent DELETE list duplicated the cascade graph.
        let sql = format!(
            "DELETE FROM session_summaries WHERE id IN ({})",
            placeholder_list
        );
        let count = tx
            .execute(&sql, params.as_slice())
            .map_err(|e| DbError::query("delete sessions", e))?;
        total_deleted += count;
    }

    tx.commit()
        .map_err(|e| DbError::query("commit delete sessions transaction", e))?;

    Ok(total_deleted)
}

/// Delete sessions, their dependent records and the associated test timelines
/// atomically. A caller restoring a UI snapshot on failure needs all rows back.
pub fn clear_all_sessions(conn: &Connection) -> Result<(), DbError> {
    // L9: delete only the parent table and let the declared FK ON DELETE CASCADE
    // remove every child row (session_details, ws_messages, *_runs / *_run_entries,
    // map_runs, throttle_runs). The previous hand-written child→parent DELETE
    // list duplicated the cascade graph and would silently orphan any NEW child
    // table added later that forgot to extend this list. `foreign_keys=ON` is set
    // in connection.rs, so CASCADE is active. Wrapped in a transaction so the
    // whole clear is atomic.
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| DbError::query("begin clear sessions transaction", e))?;
    tx.execute("DELETE FROM session_summaries", [])
        .map_err(|e| DbError::query("clear session summaries", e))?;
    crate::test_timelines::clear_in_transaction(&tx)?;
    tx.commit()
        .map_err(|e| DbError::query("commit clear sessions transaction", e))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// WebSocket message row
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WsMessageRow {
    pub id: String,
    pub session_id: String,
    pub direction: String,
    pub timestamp: String,
    pub opcode: String,
    pub payload_text: Option<String>,
    pub payload_size: usize,
    pub fin: bool,
    /// True when reassembly hit the capture cap and this row is only a prefix
    /// of the original message (P2 4.1-7).
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WsMessagePage {
    pub items: Vec<WsMessageRow>,
    pub next_cursor: Option<String>,
    pub truncated: bool,
}

/// Metadata for one WebSocket message row, without loading the payload text.
///
/// The MCP sidecar uses this together with [`read_ws_payload_prefix`] to apply a
/// byte budget before any large `payload_text` value is materialized in memory.
#[derive(Debug, Clone)]
pub struct WsMessageCandidate {
    pub id: String,
    pub session_id: String,
    pub direction: String,
    pub timestamp: String,
    pub opcode: String,
    pub has_payload_text: bool,
    /// Byte length of the stored UTF-8 `payload_text` column (0 when NULL).
    pub payload_bytes: usize,
    pub payload_size: usize,
    pub fin: bool,
    pub truncated: bool,
    /// Cursor pointing immediately after this row (stable `timestamp, id` order).
    pub cursor_after: String,
}

/// One bounded metadata page of WebSocket rows.
#[derive(Debug, Clone)]
pub struct WsMessageCandidatePage {
    pub items: Vec<WsMessageCandidate>,
    /// True when the table has at least one matching row after `items.last()`.
    pub has_more: bool,
}

/// A UTF-8-safe prefix of one stored WebSocket text payload.
#[derive(Debug, Clone)]
pub struct WsPayloadPrefix {
    pub text: String,
    /// Number of raw UTF-8 bytes returned in `text`.
    pub returned_bytes: usize,
    /// True when the stored payload has more bytes than `returned_bytes`.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WsCursorPayload {
    version: u32,
    timestamp: String,
    id: String,
}

const WS_CURSOR_VERSION: u32 = 1;

/// Insert a single WebSocket message.
pub fn insert_ws_message(conn: &Connection, msg: &WsMessageRow) -> Result<(), DbError> {
    conn.execute(
        "INSERT OR IGNORE INTO ws_messages
            (id, session_id, direction, timestamp, opcode, payload_text, payload_size, fin, truncated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            msg.id,
            msg.session_id,
            msg.direction,
            msg.timestamp,
            msg.opcode,
            msg.payload_text,
            msg.payload_size as i64,
            msg.fin as i32,
            msg.truncated as i32,
        ],
    )
    .map_err(|e| DbError::query("insert ws message", e))?;
    Ok(())
}

/// Load WebSocket messages for a session, ordered by timestamp ascending.
pub fn load_ws_messages(
    conn: &Connection,
    session_id: &str,
    limit: usize,
    offset: usize,
) -> Result<Vec<WsMessageRow>, DbError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, direction, timestamp, opcode, payload_text, payload_size, fin, truncated
             FROM ws_messages
             WHERE session_id = ?1
             ORDER BY timestamp ASC, rowid ASC
             LIMIT ?2 OFFSET ?3",
        )
        .map_err(|e| DbError::query("prepare load ws messages", e))?;

    let rows: Result<Vec<WsMessageRow>, DbError> = stmt
        .query_map(
            params![session_id, limit as i64, offset as i64],
            row_to_ws_message,
        )
        .map_err(|e| DbError::query("query ws messages", e))?
        .map(|r| r.map_err(|e| DbError::query("decode session detail row", e)))
        .collect();

    rows
}

/// Count WebSocket messages for a session.
pub fn count_ws_messages(conn: &Connection, session_id: &str) -> Result<usize, DbError> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ws_messages WHERE session_id = ?1",
            params![session_id],
            |row| row.get(0),
        )
        .map_err(|e| DbError::query("count ws messages", e))?;
    Ok(count as usize)
}

/// Escape LIKE wildcards AND the escape char itself so a user-supplied keyword
/// is matched literally under `... LIKE ? ESCAPE '\'`. Backslash must be
/// escaped first, otherwise the backslashes added for %/_ would themselves
/// get escaped on the next pass (L1).
pub(crate) fn escape_like_pattern(query: &str) -> String {
    query
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Search WebSocket messages by payload text using LIKE.
pub fn search_ws_messages(
    conn: &Connection,
    session_id: &str,
    query: &str,
    limit: usize,
    offset: usize,
) -> Result<Vec<WsMessageRow>, DbError> {
    let like_pattern = format!("%{}%", escape_like_pattern(query));
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, direction, timestamp, opcode, payload_text, payload_size, fin, truncated
             FROM ws_messages
             WHERE session_id = ?1 AND payload_text LIKE ?2 ESCAPE '\\'
             ORDER BY timestamp ASC
             LIMIT ?3 OFFSET ?4",
        )
        .map_err(|e| DbError::query("prepare search ws messages", e))?;

    let rows: Result<Vec<WsMessageRow>, DbError> = stmt
        .query_map(
            params![session_id, like_pattern, limit as i64, offset as i64],
            row_to_ws_message,
        )
        .map_err(|e| DbError::query("search ws messages", e))?
        .map(|r| r.map_err(|e| DbError::query("decode session detail row", e)))
        .collect();

    rows
}

/// Search WebSocket messages with deterministic cursor pagination.
pub fn search_ws_messages_page(
    conn: &Connection,
    session_id: &str,
    direction: Option<&str>,
    query: Option<&str>,
    limit: usize,
    cursor: Option<&str>,
) -> Result<WsMessagePage, DbError> {
    let limit = limit.clamp(1, 100);
    let cursor = cursor.map(decode_ws_cursor).transpose()?;
    let mut conditions = vec!["session_id = ?1".to_string()];
    let mut values = vec![rusqlite::types::Value::Text(session_id.to_string())];
    let mut index = 2usize;

    if let Some(direction) = direction.map(str::trim).filter(|value| !value.is_empty()) {
        conditions.push(format!("direction = ?{index}"));
        values.push(rusqlite::types::Value::Text(direction.to_string()));
        index += 1;
    }

    if let Some(query) = query.map(str::trim).filter(|value| !value.is_empty()) {
        conditions.push(format!("LOWER(payload_text) LIKE ?{index} ESCAPE '\\'"));
        values.push(rusqlite::types::Value::Text(format!(
            "%{}%",
            escape_like_pattern(&query.to_lowercase())
        )));
        index += 1;
    }

    if let Some(cursor) = cursor {
        conditions.push(format!(
            "(timestamp > ?{index} OR (timestamp = ?{index} AND id > ?{next}))",
            next = index + 1
        ));
        values.push(rusqlite::types::Value::Text(cursor.timestamp));
        values.push(rusqlite::types::Value::Text(cursor.id));
        index += 2;
    }

    let sql = format!(
        "SELECT id, session_id, direction, timestamp, opcode, payload_text, payload_size, fin, truncated
         FROM ws_messages
         WHERE {}
         ORDER BY timestamp ASC, id ASC
         LIMIT ?{index}",
        conditions.join(" AND ")
    );
    values.push(rusqlite::types::Value::Integer((limit + 1) as i64));

    let mut statement = conn
        .prepare(&sql)
        .map_err(|error| DbError::query("prepare ws message page", error))?;
    let rows: Result<Vec<WsMessageRow>, DbError> = statement
        .query_map(rusqlite::params_from_iter(values), row_to_ws_message)
        .map_err(|error| DbError::query("query ws message page", error))?
        .map(|row| row.map_err(|error| DbError::query("decode ws message row", error)))
        .collect();
    let mut rows = rows?;
    let truncated = rows.len() > limit;
    if truncated {
        rows.truncate(limit);
    }
    let next_cursor = if truncated {
        rows.last()
            .map(|row| encode_ws_cursor(&row.timestamp, &row.id))
            .transpose()?
    } else {
        None
    };

    Ok(WsMessagePage {
        items: rows,
        next_cursor,
        truncated,
    })
}

/// List WebSocket message metadata in the same deterministic cursor order as
/// [`search_ws_messages_page`], without reading `payload_text` bodies.
///
/// `limit` is clamped to 1..=100. At most `limit` rows are returned; `has_more`
/// reports whether another matching row exists after the last returned row.
/// If no rows match, the page is empty and `has_more` is false.
pub fn list_ws_message_candidates(
    conn: &Connection,
    session_id: &str,
    direction: Option<&str>,
    query: Option<&str>,
    limit: usize,
    cursor: Option<&str>,
) -> Result<WsMessageCandidatePage, DbError> {
    let limit = limit.clamp(1, 100);
    let cursor = cursor.map(decode_ws_cursor).transpose()?;
    let mut conditions = vec!["session_id = ?1".to_string()];
    let mut values = vec![rusqlite::types::Value::Text(session_id.to_string())];
    let mut index = 2usize;

    if let Some(direction) = direction.map(str::trim).filter(|value| !value.is_empty()) {
        conditions.push(format!("direction = ?{index}"));
        values.push(rusqlite::types::Value::Text(direction.to_string()));
        index += 1;
    }

    if let Some(query) = query.map(str::trim).filter(|value| !value.is_empty()) {
        conditions.push(format!("LOWER(payload_text) LIKE ?{index} ESCAPE '\\'"));
        values.push(rusqlite::types::Value::Text(format!(
            "%{}%",
            escape_like_pattern(&query.to_lowercase())
        )));
        index += 1;
    }

    if let Some(cursor) = cursor {
        conditions.push(format!(
            "(timestamp > ?{index} OR (timestamp = ?{index} AND id > ?{next}))",
            next = index + 1
        ));
        values.push(rusqlite::types::Value::Text(cursor.timestamp));
        values.push(rusqlite::types::Value::Text(cursor.id));
        index += 2;
    }

    let sql = format!(
        "SELECT id, session_id, direction, timestamp, opcode,
                payload_text IS NOT NULL AS has_payload,
                COALESCE(LENGTH(CAST(payload_text AS BLOB)), 0) AS payload_bytes,
                payload_size, fin, truncated
         FROM ws_messages
         WHERE {}
         ORDER BY timestamp ASC, id ASC
         LIMIT ?{index}",
        conditions.join(" AND ")
    );
    values.push(rusqlite::types::Value::Integer((limit + 1) as i64));

    let mut statement = conn
        .prepare(&sql)
        .map_err(|error| DbError::query("prepare ws message candidates", error))?;
    let rows: Result<Vec<WsMessageCandidate>, DbError> = statement
        .query_map(rusqlite::params_from_iter(values), |row| {
            let id: String = row.get("id")?;
            let timestamp: String = row.get("timestamp")?;
            let raw_payload_bytes: i64 = row.get("payload_bytes")?;
            Ok(WsMessageCandidate {
                cursor_after: String::new(),
                id,
                session_id: row.get("session_id")?,
                direction: row.get("direction")?,
                timestamp,
                opcode: row.get("opcode")?,
                has_payload_text: row.get::<_, i32>("has_payload")? != 0,
                payload_bytes: usize::try_from(raw_payload_bytes.max(0)).unwrap_or(usize::MAX),
                payload_size: usize::try_from(row.get::<_, i64>("payload_size")?.max(0))
                    .unwrap_or(usize::MAX),
                fin: row.get::<_, i32>("fin")? != 0,
                truncated: row.get::<_, i32>("truncated")? != 0,
            })
        })
        .map_err(|error| DbError::query("query ws message candidates", error))?
        .map(|row| row.map_err(|error| DbError::query("decode ws message candidate", error)))
        .collect();
    let mut rows = rows?;
    let has_more = rows.len() > limit;
    if has_more {
        rows.truncate(limit);
    }
    for row in &mut rows {
        row.cursor_after = encode_ws_cursor(&row.timestamp, &row.id)?;
    }
    Ok(WsMessageCandidatePage {
        items: rows,
        has_more,
    })
}

/// Read at most `max_bytes` bytes from the start of one stored `payload_text`.
///
/// Only the requested prefix is selected from SQLite; large payloads are never
/// fully materialized. A prefix that ends inside a multi-byte UTF-8 sequence is
/// trimmed to the last complete code point, so `text` is always valid UTF-8.
/// Returns `Ok(None)` when the message row does not exist or `payload_text` is
/// NULL.
pub fn read_ws_payload_prefix(
    conn: &Connection,
    message_id: &str,
    max_bytes: usize,
) -> Result<Option<WsPayloadPrefix>, DbError> {
    let max_bytes = i64::try_from(max_bytes).unwrap_or(i64::MAX);
    let row = conn
        .query_row(
            "SELECT payload_text IS NOT NULL AS has_payload,
                    COALESCE(LENGTH(CAST(payload_text AS BLOB)), 0) AS payload_bytes,
                    substr(CAST(payload_text AS BLOB), 1, ?2) AS payload_prefix
             FROM ws_messages WHERE id = ?1",
            params![message_id, max_bytes],
            |row| {
                Ok((
                    row.get::<_, i32>("has_payload")? != 0,
                    row.get::<_, i64>("payload_bytes")?.max(0) as u64,
                    row.get::<_, Option<Vec<u8>>>("payload_prefix")?,
                ))
            },
        )
        .optional()
        .map_err(|error| DbError::query("read ws payload prefix", error))?;
    let Some((has_payload, total_bytes, prefix)) = row else {
        return Ok(None);
    };
    if !has_payload {
        return Ok(None);
    }
    let prefix = prefix.unwrap_or_default();
    let total_bytes = usize::try_from(total_bytes).unwrap_or(usize::MAX);
    if prefix.len() >= total_bytes {
        let text = String::from_utf8(prefix).map_err(|_| {
            DbError::Validation("stored WebSocket payload is not valid UTF-8".to_string())
        })?;
        let returned_bytes = text.len();
        return Ok(Some(WsPayloadPrefix {
            text,
            returned_bytes,
            truncated: false,
        }));
    }
    let valid_len = match std::str::from_utf8(&prefix) {
        Ok(_) => prefix.len(),
        Err(error) => error.valid_up_to(),
    };
    let text = std::str::from_utf8(&prefix[..valid_len])
        .map(str::to_string)
        .unwrap_or_default();
    let returned_bytes = text.len();
    Ok(Some(WsPayloadPrefix {
        text,
        returned_bytes,
        truncated: true,
    }))
}

fn encode_ws_cursor(timestamp: &str, id: &str) -> Result<String, DbError> {
    let payload = WsCursorPayload {
        version: WS_CURSOR_VERSION,
        timestamp: timestamp.to_string(),
        id: id.to_string(),
    };
    let json = serde_json::to_vec(&payload)
        .map_err(|error| DbError::Validation(format!("encode ws cursor: {error}")))?;
    Ok(URL_SAFE_NO_PAD.encode(json))
}

fn decode_ws_cursor(cursor: &str) -> Result<WsCursorPayload, DbError> {
    if cursor.len() > 1024 {
        return Err(DbError::Validation("invalid ws cursor".to_string()));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| DbError::Validation("invalid ws cursor".to_string()))?;
    let payload: WsCursorPayload = serde_json::from_slice(&bytes)
        .map_err(|_| DbError::Validation("invalid ws cursor".to_string()))?;
    if payload.version != WS_CURSOR_VERSION
        || payload.timestamp.is_empty()
        || payload.id.is_empty()
        || payload.id.len() > 256
    {
        return Err(DbError::Validation("invalid ws cursor".to_string()));
    }
    Ok(payload)
}

fn row_to_ws_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<WsMessageRow> {
    Ok(WsMessageRow {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        direction: row.get("direction")?,
        timestamp: row.get("timestamp")?,
        opcode: row.get("opcode")?,
        payload_text: row.get("payload_text")?,
        payload_size: row.get::<_, i64>("payload_size")? as usize,
        fin: row.get::<_, i32>("fin")? != 0,
        truncated: row.get::<_, i32>("truncated")? != 0,
    })
}

fn row_to_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionSummaryRow> {
    Ok(SessionSummaryRow {
        id: row.get("id")?,
        method: row.get("method")?,
        host: row.get("host")?,
        path: row.get("path")?,
        protocol: row.get("protocol")?,
        scheme: row.get("scheme")?,
        http_version: row.get("http_version")?,
        transport_protocol: row.get("transport_protocol")?,
        application_protocol: row.get("application_protocol")?,
        started_at: row.get("started_at")?,
        finished_at: row.get("finished_at")?,
        // Clamp to non-negative ranges before the unsigned conversion (same
        // defence as i32_to_port in workspaces.rs): a corrupt/negative value
        // read back from the DB must not wrap to a huge unsigned number.
        duration_ms: row.get::<_, i64>("duration_ms")?.max(0) as u128,
        size_bytes: row.get::<_, i64>("size_bytes")?.max(0) as usize,
        status_code: row.get::<_, i32>("status_code")?.clamp(0, 65535) as u16,
        url: row.get("url")?,
        response_mime_type: row.get("response_mime_type")?,
        failure_origin: row.get("failure_origin")?,
        failure_kind: row.get("failure_kind")?,
        failure_message: row.get("failure_message")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::run_migrations(&conn).unwrap();
        conn
    }

    fn test_summary(id: &str, host: &str) -> SessionSummaryRow {
        SessionSummaryRow {
            id: id.into(),
            method: "GET".into(),
            host: host.into(),
            path: "/".into(),
            protocol: "HTTP/1.1".into(),
            scheme: "https".into(),
            http_version: "1.1".into(),
            transport_protocol: "tcp".into(),
            application_protocol: "http".into(),
            started_at: "2026-04-19T00:00:00Z".into(),
            finished_at: "2026-04-19T00:00:01Z".into(),
            duration_ms: 100,
            size_bytes: 500,
            status_code: 200,
            url: format!("https://{host}/"),
            response_mime_type: Some("application/json".into()),
            failure_origin: None,
            failure_kind: None,
            failure_message: None,
        }
    }

    fn test_detail(summary_id: &str) -> SessionDetailRow {
        SessionDetailRow {
            id: format!("{summary_id}-detail"),
            session_summary_id: summary_id.into(),
            query_params: "[]".into(),
            cookies: "[]".into(),
            request_headers: "[{\"name\":\"Host\",\"value\":\"example.com\"}]".into(),
            response_headers: "[]".into(),
            raw_request: None,
            raw_response: None,
            client_address: Some("127.0.0.1:54321".into()),
            server_ip: Some("1.2.3.4".into()),
            tls_cipher_suite: Some("TLS_AES_128_GCM_SHA256".into()),
            tls_protocol: Some("TLSv1.3".into()),
            request_body_ref: None,
            response_body_ref: None,
            timing: Some("{\"totalMs\":100}".into()),
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
            failure_message: None,
            request_body_state: None,
            response_body_state: None,
        }
    }

    #[test]
    fn session_round_trip() {
        let conn = test_conn();
        let summary = test_summary("s1", "example.com");
        let detail = test_detail("s1");

        upsert_session(&conn, &summary, &detail).unwrap();

        let loaded = load_recent_summaries(&conn, 100).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "s1");
        assert_eq!(loaded[0].scheme, "https");
        assert_eq!(loaded[0].http_version, "1.1");
        assert_eq!(loaded[0].transport_protocol, "tcp");
        assert_eq!(loaded[0].application_protocol, "http");

        let loaded_detail = load_session_detail(&conn, "s1").unwrap().unwrap();
        assert_eq!(loaded_detail.server_ip, Some("1.2.3.4".into()));
    }

    #[test]
    fn migrated_snapshot_matches_the_compatible_loaders_after_a_terminal_update() {
        let conn = test_conn();
        let mut summary = test_summary("s1", "example.com");
        let mut detail = test_detail("s1");
        summary.status_code = 0;
        upsert_session(&conn, &summary, &detail).unwrap();
        let pending = load_migrated_session_snapshot(&conn, "s1")
            .unwrap()
            .unwrap();
        assert_eq!(pending.1.status_code, 0);

        summary.status_code = 502;
        summary.failure_origin = Some("upstream".into());
        summary.failure_kind = Some("connection_failed".into());
        detail.failure_message = Some("Connection failed".into());
        detail.request_body_state = Some("present".into());
        detail.response_body_state = Some("dropped".into());
        detail.h2_stream_id = Some(3);
        detail.via_upstream_proxy = Some(true);
        upsert_session(&conn, &summary, &detail).unwrap();

        let (snapshot_detail, snapshot_summary) = load_migrated_session_snapshot(&conn, "s1")
            .unwrap()
            .unwrap();
        let expected_detail = load_session_detail(&conn, "s1").unwrap().unwrap();
        let expected_summary = load_session_summary(&conn, "s1").unwrap().unwrap();
        assert_eq!(snapshot_detail, expected_detail);
        assert_eq!(snapshot_summary, expected_summary);
    }

    #[test]
    fn load_session_summary_returns_exact_match() {
        let conn = test_conn();
        upsert_session(&conn, &test_summary("s1", "a.com"), &test_detail("s1")).unwrap();
        upsert_session(&conn, &test_summary("s2", "b.com"), &test_detail("s2")).unwrap();

        let loaded = load_session_summary(&conn, "s2").unwrap().unwrap();

        assert_eq!(loaded.id, "s2");
        assert_eq!(loaded.host, "b.com");
    }

    #[test]
    fn clear_all_removes_everything() {
        let conn = test_conn();
        upsert_session(&conn, &test_summary("s1", "a.com"), &test_detail("s1")).unwrap();
        upsert_session(&conn, &test_summary("s2", "b.com"), &test_detail("s2")).unwrap();

        clear_all_sessions(&conn).unwrap();
        assert!(load_recent_summaries(&conn, 100).unwrap().is_empty());
    }

    #[test]
    fn delete_by_ids() {
        let conn = test_conn();
        upsert_session(&conn, &test_summary("s1", "a.com"), &test_detail("s1")).unwrap();
        upsert_session(&conn, &test_summary("s2", "b.com"), &test_detail("s2")).unwrap();
        upsert_session(&conn, &test_summary("s3", "c.com"), &test_detail("s3")).unwrap();

        let deleted = delete_sessions_by_ids(&conn, &["s1".into(), "s3".into()]).unwrap();
        assert_eq!(deleted, 2);

        let remaining = load_recent_summaries(&conn, 100).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "s2");
    }

    // Regression for H7: building ?1..?N placeholders for the entire id list
    // exceeds SQLITE_LIMIT_VARIABLE_NUMBER when N is large, causing prepare to
    // fail and the whole delete to abort. Every bulk caller — the UI/Agent
    // batch delete and the desktop summary-cap eviction — depends on the delete
    // succeeding, so a failed prepare would leave the requested sessions behind
    // forever. Batching the deletes (batch size well under the limit) keeps each
    // statement within the SQLite variable limit.
    //
    // The bundled SQLite ships with MAX_VARIABLE_NUMBER=32766, and system
    // SQLite on older platforms defaults to 999. The chunked delete path is
    // covered cheaply by `delete_sessions_by_ids_spans_multiple_batches` (501
    // ids → 2 batches). This ignored test reproduces the original prepare
    // failure at the real limit; run it manually:
    //   cargo test -p aiproxy-db delete_sessions_by_ids_handles_more_than_variable_limit -- --ignored
    #[ignore]
    #[test]
    fn delete_sessions_by_ids_handles_more_than_variable_limit() {
        // Bundled SQLite MAX_VARIABLE_NUMBER=32766; 32767 ids reproduces the
        // pre-fix prepare failure. Ignored because inserting/deleting 32k+
        // rows is slow (~1min). Run manually:
        //   cargo test -p aiproxy-db delete_sessions_by_ids_handles_more_than_variable_limit -- --ignored
        let conn = test_conn();
        let ids: Vec<String> = (0..32767).map(|i| format!("bulk-{i}")).collect();
        for id in &ids {
            upsert_session(&conn, &test_summary(id, "example.com"), &test_detail(id)).unwrap();
        }
        let deleted = delete_sessions_by_ids(&conn, &ids).expect("batched delete succeeds");
        assert_eq!(deleted, ids.len());
        // Confirm they are actually gone.
        for id in &ids {
            assert!(
                load_session_summary(&conn, id).unwrap().is_none(),
                "session {id} should be deleted"
            );
        }
    }

    // Fast coverage of the multi-batch (chunking) path. 501 ids exceeds
    // DELETE_SESSIONS_BATCH_SIZE (500), spanning 2 batches, so it proves the
    // batched delete is correct without the cost of the 32k-row ignored test.
    #[test]
    fn delete_sessions_by_ids_spans_multiple_batches() {
        let conn = test_conn();
        let ids: Vec<String> = (0..501).map(|i| format!("multi-{i}")).collect();
        for id in &ids {
            upsert_session(&conn, &test_summary(id, "example.com"), &test_detail(id)).unwrap();
        }
        let deleted = delete_sessions_by_ids(&conn, &ids).expect("batched delete succeeds");
        assert_eq!(deleted, ids.len());
        for id in &ids {
            assert!(
                load_session_summary(&conn, id).unwrap().is_none(),
                "session {id} should be deleted"
            );
        }
    }

    #[test]
    fn ws_message_round_trip() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("ws1", "ws.example.com"),
            &test_detail("ws1"),
        )
        .unwrap();

        let msg = WsMessageRow {
            id: "m1".into(),
            session_id: "ws1".into(),
            direction: "clientToServer".into(),
            timestamp: "2026-04-19T00:00:01Z".into(),
            opcode: "text".into(),
            payload_text: Some("hello".into()),
            payload_size: 5,
            fin: true,
            truncated: false,
        };
        insert_ws_message(&conn, &msg).unwrap();

        // P2 4.1-7: a capture that hit the reassembly cap must persist and
        // reload its truncated flag intact.
        let oversized = WsMessageRow {
            id: "m2".into(),
            session_id: "ws1".into(),
            direction: "serverToClient".into(),
            timestamp: "2026-04-19T00:00:02Z".into(),
            opcode: "binary".into(),
            payload_text: None,
            payload_size: 20 * 1024 * 1024,
            fin: true,
            truncated: true,
        };
        insert_ws_message(&conn, &oversized).unwrap();

        let loaded = load_ws_messages(&conn, "ws1", 100, 0).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].payload_text, Some("hello".into()));
        assert_eq!(loaded[0].direction, "clientToServer");
        assert!(!loaded[0].truncated);
        assert!(loaded[1].truncated);
    }

    #[test]
    fn ws_messages_cascade_on_session_delete() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("ws2", "ws.example.com"),
            &test_detail("ws2"),
        )
        .unwrap();

        insert_ws_message(
            &conn,
            &WsMessageRow {
                id: "m1".into(),
                session_id: "ws2".into(),
                direction: "serverToClient".into(),
                timestamp: "2026-04-19T00:00:01Z".into(),
                opcode: "text".into(),
                payload_text: None,
                payload_size: 0,
                fin: true,
                truncated: false,
            },
        )
        .unwrap();

        delete_sessions_by_ids(&conn, &["ws2".into()]).unwrap();
        let loaded = load_ws_messages(&conn, "ws2", 100, 0).unwrap();
        assert!(loaded.is_empty());
    }

    // Regression for H1: re-upserting an existing session must NOT wipe its
    // child rows. The old INSERT OR REPLACE implementation triggered
    // ON DELETE CASCADE on ws_messages/runs via the REPLACE's implicit delete.
    #[test]
    fn upsert_session_preserves_ws_messages_on_reinsert() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("re1", "re.example.com"),
            &test_detail("re1"),
        )
        .unwrap();

        insert_ws_message(
            &conn,
            &WsMessageRow {
                id: "rm1".into(),
                session_id: "re1".into(),
                direction: "clientToServer".into(),
                timestamp: "2026-04-19T00:00:01Z".into(),
                opcode: "text".into(),
                payload_text: Some("preserved".into()),
                payload_size: 9,
                fin: true,
                truncated: false,
            },
        )
        .unwrap();

        // Second upsert with the same id (e.g. response arrives, finished_at
        // updated) must keep the ws message that was already stored.
        let mut updated_summary = test_summary("re1", "re.example.com");
        updated_summary.finished_at = "2026-04-19T00:00:05Z".into();
        updated_summary.duration_ms = 5_000;
        upsert_session(&conn, &updated_summary, &test_detail("re1")).unwrap();

        let messages = load_ws_messages(&conn, "re1", 100, 0).unwrap();
        assert_eq!(
            messages.len(),
            1,
            "ws messages must survive session re-upsert"
        );
        assert_eq!(messages[0].payload_text.as_deref(), Some("preserved"));
    }

    // Regression for H1: re-upserting a session must also preserve the detail
    // row and update summary fields (status_code/finished_at) in place.
    #[test]
    fn upsert_session_updates_summary_in_place_on_reinsert() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("re2", "re2.example.com"),
            &test_detail("re2"),
        )
        .unwrap();

        let mut updated = test_summary("re2", "re2.example.com");
        updated.status_code = 404;
        updated.finished_at = "2026-04-19T00:00:09Z".into();
        upsert_session(&conn, &updated, &test_detail("re2")).unwrap();

        let summaries = load_recent_summaries(&conn, 100).unwrap();
        assert_eq!(
            summaries.len(),
            1,
            "re-upsert must not duplicate the summary"
        );
        assert_eq!(summaries[0].status_code, 404);
        assert_eq!(summaries[0].finished_at, "2026-04-19T00:00:09Z");
    }

    // D1: a second upsert carrying a different detail id must update the existing
    // row instead of inserting a duplicate. Two detail rows for one summary made
    // `load_session_detail` return an arbitrary row and fanned the search
    // LEFT JOIN out into rows that consumed the page LIMIT.
    #[test]
    fn d1_upsert_session_keeps_one_detail_row_per_session() {
        let conn = test_conn();
        let summary = test_summary("d1-dup", "d1.example.com");
        upsert_session(&conn, &summary, &test_detail("d1-dup")).unwrap();

        let mut rewritten = test_detail("d1-dup");
        rewritten.id = "d1-dup-detail-again".to_string();
        rewritten.query_params = "{\"k\":\"v\"}".to_string();
        upsert_session(&conn, &summary, &rewritten).unwrap();

        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_details WHERE session_summary_id='d1-dup'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "exactly one detail row per session");

        let loaded = load_session_detail(&conn, "d1-dup").unwrap().unwrap();
        assert_eq!(
            loaded.query_params, "{\"k\":\"v\"}",
            "the latest detail content must win"
        );
        assert_eq!(
            loaded.id, "d1-dup-detail",
            "the existing row keeps its own id (upsert on session_summary_id)"
        );
    }

    // H5: delete_sessions_by_ids must cascade to all child tables via
    // ON DELETE CASCADE, matching clear_all_sessions. The pre-fix path
    // hand-deleted each child; a future child table would be orphaned. This
    // test inserts a session with a script_run (whose entries are a
    // grandchild) and verifies all descendants are removed.
    #[test]
    fn h5_delete_sessions_by_ids_cascades_child_tables() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("h5", "h5.example.com"),
            &test_detail("h5"),
        )
        .unwrap();
        // Insert a session detail row (child) and a ws message (child).
        insert_ws_message(
            &conn,
            &WsMessageRow {
                id: "h5m".into(),
                session_id: "h5".into(),
                direction: "clientToServer".into(),
                timestamp: "2026-04-19T00:00:01Z".into(),
                opcode: "text".into(),
                payload_text: None,
                payload_size: 0,
                fin: true,
                truncated: false,
            },
        )
        .unwrap();

        delete_sessions_by_ids(&conn, &["h5".into()]).unwrap();

        // Summary gone.
        assert!(load_session_summary(&conn, "h5").unwrap().is_none());
        // Child table (ws_messages) cascaded.
        assert!(load_ws_messages(&conn, "h5", 100, 0).unwrap().is_empty());
        // Child table (session_details) cascaded — verify via load_session_detail.
        assert!(load_session_detail(&conn, "h5").unwrap().is_none());
    }

    // H6: upsert_session must reject a detail whose session_summary_id does not
    // match the summary id, preventing a silent cross-link of body/headers to
    // the wrong session.
    #[test]
    fn h6_upsert_session_rejects_mismatched_session_summary_id() {
        let conn = test_conn();
        let summary = test_summary("h6-summary", "h6.example.com");
        // Detail points at a DIFFERENT summary id.
        let mut detail = test_detail("h6-summary");
        detail.session_summary_id = "wrong-id".into();
        let result = upsert_session(&conn, &summary, &detail);
        assert!(
            matches!(result, Err(DbError::Validation(_))),
            "expected Validation error for mismatched session_summary_id, got {result:?}"
        );
        // Nothing was written.
        assert!(
            load_session_summary(&conn, "h6-summary").unwrap().is_none(),
            "no summary should be written on a rejected upsert"
        );
    }

    // H6: a detail with its own independent PK id but a matching FK is accepted
    // (the detail.id convention is "{summary_id}-detail", not equal to summary.id).
    #[test]
    fn h6_upsert_session_accepts_detail_with_independent_id() {
        let conn = test_conn();
        let summary = test_summary("h6b", "h6b.example.com");
        let detail = test_detail("h6b"); // id = "h6b-detail", session_summary_id = "h6b"
        upsert_session(&conn, &summary, &detail).unwrap();
        let loaded = load_session_detail(&conn, "h6b").unwrap();
        assert!(loaded.is_some(), "detail should load with matching FK");
    }

    #[test]
    fn escape_like_pattern_escapes_wildcards_and_backslash() {
        assert_eq!(escape_like_pattern("50%"), "50\\%");
        assert_eq!(escape_like_pattern("a_b"), "a\\_b");
        assert_eq!(escape_like_pattern("a\\b"), "a\\\\b");
        // Backslash is escaped first, so the \ added for % is not re-escaped.
        assert_eq!(escape_like_pattern("\\%"), "\\\\\\%");
    }

    // started_at ties (e.g. two requests started in the same second) must fall
    // back to id DESC so paginated loads neither repeat nor skip rows.
    #[test]
    fn load_recent_summaries_tiebreaks_on_id_desc() {
        let conn = test_conn();
        for id in ["tie-a", "tie-c", "tie-b"] {
            upsert_session(
                &conn,
                &test_summary(id, "tie.example.com"),
                &test_detail(id),
            )
            .unwrap();
        }

        let loaded = load_recent_summaries(&conn, 100).unwrap();
        let ids: Vec<&str> = loaded.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["tie-c", "tie-b", "tie-a"]);
    }

    // Timestamp ties must fall back to rowid ASC (insertion order) so paged
    // message loads are stable.
    #[test]
    fn load_ws_messages_tiebreaks_on_rowid() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("ws-tie", "ws.example.com"),
            &test_detail("ws-tie"),
        )
        .unwrap();

        for id in ["wm-2", "wm-1"] {
            insert_ws_message(
                &conn,
                &WsMessageRow {
                    id: id.into(),
                    session_id: "ws-tie".into(),
                    direction: "clientToServer".into(),
                    timestamp: "2026-04-19T00:00:01Z".into(),
                    opcode: "text".into(),
                    payload_text: None,
                    payload_size: 0,
                    fin: true,
                    truncated: false,
                },
            )
            .unwrap();
        }

        let loaded = load_ws_messages(&conn, "ws-tie", 100, 0).unwrap();
        let ids: Vec<&str> = loaded.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["wm-2", "wm-1"], "insertion order on tie");
    }

    #[test]
    fn ws_message_cursor_pagination_is_stable_for_equal_timestamps() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("ws-page", "ws.example.com"),
            &test_detail("ws-page"),
        )
        .unwrap();
        for id in ["wm-b", "wm-a", "wm-c"] {
            insert_ws_message(
                &conn,
                &WsMessageRow {
                    id: id.into(),
                    session_id: "ws-page".into(),
                    direction: "clientToServer".into(),
                    timestamp: "2026-04-19T00:00:01Z".into(),
                    opcode: "text".into(),
                    payload_text: Some(format!("payload-{id}")),
                    payload_size: 10,
                    fin: true,
                    truncated: false,
                },
            )
            .unwrap();
        }

        let first = search_ws_messages_page(&conn, "ws-page", None, None, 2, None).unwrap();
        assert_eq!(first.items.len(), 2);
        assert!(first.truncated);
        let cursor = first.next_cursor.unwrap();
        let second =
            search_ws_messages_page(&conn, "ws-page", None, None, 2, Some(&cursor)).unwrap();
        assert_eq!(second.items.len(), 1);
        assert!(!second.truncated);
        let all_ids = first
            .items
            .iter()
            .chain(second.items.iter())
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(all_ids, vec!["wm-a", "wm-b", "wm-c"]);
    }

    #[test]
    fn ws_candidates_paginate_with_cursors_and_prefix_reads_stay_bounded() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("ws-budget", "ws.example.com"),
            &test_detail("ws-budget"),
        )
        .unwrap();
        let large = "x".repeat(2 * 1024 * 1024);
        for (id, payload) in [
            ("wm-1", large.clone()),
            ("wm-2", "small".to_string()),
            ("wm-3", large.clone()),
        ] {
            insert_ws_message(
                &conn,
                &WsMessageRow {
                    id: id.into(),
                    session_id: "ws-budget".into(),
                    direction: "clientToServer".into(),
                    timestamp: "2026-04-19T00:00:01Z".into(),
                    opcode: "text".into(),
                    payload_size: payload.len(),
                    payload_text: Some(payload),
                    fin: true,
                    truncated: false,
                },
            )
            .unwrap();
        }

        let first = list_ws_message_candidates(&conn, "ws-budget", None, None, 2, None).unwrap();
        assert_eq!(first.items.len(), 2);
        assert!(first.has_more);
        assert_eq!(first.items[0].id, "wm-1");
        assert!(first.items[0].has_payload_text);
        assert_eq!(first.items[0].payload_bytes, large.len());
        assert_eq!(first.items[1].payload_bytes, 5);
        let cursor = first.items.last().unwrap().cursor_after.clone();

        let second =
            list_ws_message_candidates(&conn, "ws-budget", None, None, 2, Some(&cursor)).unwrap();
        assert_eq!(second.items.len(), 1);
        assert!(!second.has_more);
        assert_eq!(second.items[0].id, "wm-3");

        let prefix = read_ws_payload_prefix(&conn, "wm-1", 4096)
            .unwrap()
            .unwrap();
        assert_eq!(prefix.text.len(), 4096);
        assert_eq!(prefix.returned_bytes, 4096);
        assert!(prefix.truncated);

        let full = read_ws_payload_prefix(&conn, "wm-2", 4096)
            .unwrap()
            .unwrap();
        assert_eq!(full.text, "small");
        assert_eq!(full.returned_bytes, 5);
        assert!(!full.truncated);

        // The legacy full-payload page API is unchanged.
        let legacy = search_ws_messages_page(&conn, "ws-budget", None, None, 100, None).unwrap();
        assert_eq!(legacy.items.len(), 3);
        assert_eq!(
            legacy.items[0].payload_text.as_deref().unwrap().len(),
            large.len()
        );
        assert!(!legacy.truncated);
    }

    #[test]
    fn ws_payload_prefix_trims_partial_utf8_and_handles_null_payloads() {
        let conn = test_conn();
        upsert_session(
            &conn,
            &test_summary("ws-utf8", "ws.example.com"),
            &test_detail("ws-utf8"),
        )
        .unwrap();
        let text = "a\u{4f60}b"; // 1 + 3 + 1 bytes
        for (id, payload) in [("wm-text", Some(text.to_string())), ("wm-binary", None)] {
            insert_ws_message(
                &conn,
                &WsMessageRow {
                    id: id.into(),
                    session_id: "ws-utf8".into(),
                    direction: "serverToClient".into(),
                    timestamp: "2026-04-19T00:00:01Z".into(),
                    opcode: if payload.is_some() { "text" } else { "binary" }.into(),
                    payload_size: payload.as_ref().map_or(0, String::len),
                    payload_text: payload,
                    fin: true,
                    truncated: false,
                },
            )
            .unwrap();
        }

        // Cutting inside the multi-byte character must back off to "a".
        let cut = read_ws_payload_prefix(&conn, "wm-text", 2)
            .unwrap()
            .unwrap();
        assert_eq!(cut.text, "a");
        assert_eq!(cut.returned_bytes, 1);
        assert!(cut.truncated);

        let exact_codepoint = read_ws_payload_prefix(&conn, "wm-text", 4)
            .unwrap()
            .unwrap();
        assert_eq!(exact_codepoint.text, "a\u{4f60}");
        assert_eq!(exact_codepoint.returned_bytes, 4);
        assert!(exact_codepoint.truncated);

        let complete = read_ws_payload_prefix(&conn, "wm-text", 5)
            .unwrap()
            .unwrap();
        assert_eq!(complete.text, text);
        assert!(!complete.truncated);

        assert!(read_ws_payload_prefix(&conn, "wm-binary", 4096)
            .unwrap()
            .is_none());
        assert!(read_ws_payload_prefix(&conn, "missing", 4096)
            .unwrap()
            .is_none());
    }

    // A corrupt/out-of-range value in the DB must be clamped to a non-negative
    // value instead of wrapping to a huge unsigned number (mirrors
    // i32_to_port in workspaces.rs).
    #[test]
    fn summary_row_clamps_negative_values() {
        let conn = test_conn();
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, started_at, finished_at,
                 duration_ms, size_bytes, status_code, url)
             VALUES ('neg-1', 'GET', 'neg.example.com', '/', 'HTTP/1.1',
                     '2026-04-19T00:00:00Z', '2026-04-19T00:00:01Z', -5, -10, 70000,
                     'https://neg.example.com/')",
            [],
        )
        .unwrap();

        let loaded = load_session_summary(&conn, "neg-1").unwrap().unwrap();
        assert_eq!(loaded.duration_ms, 0);
        assert_eq!(loaded.size_bytes, 0);
        assert_eq!(loaded.status_code, 65535);
    }

    #[test]
    fn body_capture_state_columns_round_trip() {
        let conn = test_conn();
        let mut detail = test_detail("s-state");
        detail.request_body_state = Some("dropped".into());
        detail.response_body_state = Some("present".into());
        upsert_session(&conn, &test_summary("s-state", "a.com"), &detail).unwrap();

        let loaded = load_session_detail(&conn, "s-state").unwrap().unwrap();
        assert_eq!(loaded.request_body_state.as_deref(), Some("dropped"));
        assert_eq!(loaded.response_body_state.as_deref(), Some("present"));

        // A re-upsert replaces the recorded states (NULL clears them).
        detail.request_body_state = Some("empty".into());
        detail.response_body_state = None;
        upsert_session(&conn, &test_summary("s-state", "a.com"), &detail).unwrap();
        let loaded = load_session_detail(&conn, "s-state").unwrap().unwrap();
        assert_eq!(loaded.request_body_state.as_deref(), Some("empty"));
        assert_eq!(loaded.response_body_state, None);
    }

    #[test]
    fn legacy_session_detail_without_state_columns_reads_null_and_upserts() {
        let conn = test_conn();
        // Simulate a database written before the body-state columns existed.
        conn.execute_batch(
            "ALTER TABLE session_details DROP COLUMN request_body_state;
             ALTER TABLE session_details DROP COLUMN response_body_state;",
        )
        .unwrap();

        let mut detail = test_detail("s-legacy");
        detail.request_body_state = Some("dropped".into());
        detail.response_body_state = Some("present".into());
        upsert_session(&conn, &test_summary("s-legacy", "a.com"), &detail)
            .expect("upsert must tolerate a legacy session_details schema");

        let loaded = load_session_detail(&conn, "s-legacy")
            .expect("load must tolerate a legacy session_details schema")
            .unwrap();
        assert_eq!(loaded.request_body_state, None);
        assert_eq!(loaded.response_body_state, None);
        // The remaining columns are still read normally.
        assert_eq!(loaded.server_ip.as_deref(), Some("1.2.3.4"));

        // The summary path keeps working against the same legacy schema.
        let summaries = load_recent_summaries(&conn, 10).unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, "s-legacy");
    }
}
