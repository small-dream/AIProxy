use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rusqlite::{params_from_iter, types::Value, Connection};
use serde::{Deserialize, Serialize};

use crate::sessions::{escape_like_pattern, SessionSummaryRow};
use crate::DbError;

pub const SESSION_SEARCH_SCHEMA_VERSION: u32 = 2;
pub const DEFAULT_SESSION_SEARCH_LIMIT: usize = 20;
pub const MAX_SESSION_SEARCH_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionSortField {
    #[default]
    StartedAt,
    DurationMs,
    SizeBytes,
    StatusCode,
}

impl SessionSortField {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartedAt => "startedAt",
            Self::DurationMs => "durationMs",
            Self::SizeBytes => "sizeBytes",
            Self::StatusCode => "statusCode",
        }
    }

    fn sql_column(self) -> Option<&'static str> {
        match self {
            Self::StartedAt => None,
            Self::DurationMs => Some("s.duration_ms"),
            Self::SizeBytes => Some("s.size_bytes"),
            Self::StatusCode => Some("s.status_code"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    #[default]
    Desc,
    Asc,
}

impl SortOrder {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desc => "desc",
            Self::Asc => "asc",
        }
    }

    fn sql(self) -> &'static str {
        match self {
            Self::Desc => "DESC",
            Self::Asc => "ASC",
        }
    }

    fn comparison(self) -> &'static str {
        match self {
            Self::Desc => "<",
            Self::Asc => ">",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionSearchField {
    Url,
    Host,
    Path,
    Method,
    Headers,
    Query,
}

#[derive(Debug, Clone, Default)]
pub struct SessionSearchFilter {
    /// Only sessions attributed to this standalone capture run.
    pub run_id: Option<String>,
    pub host: Option<String>,
    pub host_contains: Option<String>,
    pub path_contains: Option<String>,
    pub query_params: Vec<(String, String)>,
    pub method: Option<String>,
    pub status_min: Option<u16>,
    pub status_max: Option<u16>,
    pub protocol: Option<String>,
    pub mime: Option<String>,
    pub started_after: Option<String>,
    pub started_before: Option<String>,
    pub min_duration_ms: Option<u64>,
    pub max_duration_ms: Option<u64>,
    pub keyword: Option<String>,
    pub search_in: Vec<SessionSearchField>,
    pub sort_by: SessionSortField,
    pub sort_order: SortOrder,
    /// Restrict results to sessions with a recorded failure.
    pub failed_only: bool,
    /// Exact failure category, for example connect_refused.
    pub failure_kind: Option<String>,
    /// Exact failure origin: client, proxy, or upstream.
    pub failure_origin: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchPage {
    pub items: Vec<SessionSummaryRow>,
    pub next_cursor: Option<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CursorPayload {
    version: u32,
    sort_by: String,
    sort_order: String,
    started_at: String,
    id: String,
    sort_value: Option<i64>,
}

/// Search persisted session summaries with deterministic cursor pagination.
pub fn search_sessions(
    conn: &Connection,
    filter: &SessionSearchFilter,
    limit: usize,
    cursor: Option<&str>,
) -> Result<SessionSearchPage, DbError> {
    let (rows, truncated) = query_sessions(conn, filter, limit, cursor, None)?;
    let items: Vec<_> = rows.into_iter().map(|(summary, _)| summary).collect();
    let next_cursor = if truncated {
        items
            .last()
            .map(|row| encode_cursor(row, filter.sort_by, filter.sort_order))
            .transpose()?
    } else {
        None
    };
    Ok(SessionSearchPage {
        items,
        next_cursor,
        truncated,
    })
}

#[derive(Debug)]
pub struct CompletedSession {
    pub summary: SessionSummaryRow,
    pub sequence: i64,
}

#[derive(Debug)]
pub struct CompletedSessionPage {
    pub items: Vec<CompletedSession>,
    pub has_more: bool,
}

/// Read matching sessions in commit order, reusing the historical search filters.
pub fn search_completed_sessions(
    conn: &Connection,
    filter: &SessionSearchFilter,
    limit: usize,
    after_sequence: i64,
) -> Result<CompletedSessionPage, DbError> {
    search_completion_range(conn, filter, limit, CompletionRange::After(after_sequence))
}

/// Read a fixed completion snapshot newest first, optionally resuming before
/// the last processed sequence.
pub fn search_completion_snapshot(
    conn: &Connection,
    filter: &SessionSearchFilter,
    limit: usize,
    through_sequence: i64,
    before_sequence: Option<i64>,
) -> Result<CompletedSessionPage, DbError> {
    search_completion_range(
        conn,
        filter,
        limit,
        CompletionRange::Snapshot {
            through_sequence,
            before_sequence,
        },
    )
}

#[derive(Clone, Copy)]
enum CompletionRange {
    After(i64),
    Snapshot {
        through_sequence: i64,
        before_sequence: Option<i64>,
    },
}

fn search_completion_range(
    conn: &Connection,
    filter: &SessionSearchFilter,
    limit: usize,
    range: CompletionRange,
) -> Result<CompletedSessionPage, DbError> {
    let (rows, has_more) = query_sessions(conn, filter, limit, None, Some(range))?;
    let items = rows
        .into_iter()
        .map(|(summary, sequence)| CompletedSession { summary, sequence })
        .collect();
    Ok(CompletedSessionPage { items, has_more })
}

type SessionQueryRows = (Vec<(SessionSummaryRow, i64)>, bool);

fn query_sessions(
    conn: &Connection,
    filter: &SessionSearchFilter,
    limit: usize,
    cursor: Option<&str>,
    completion_range: Option<CompletionRange>,
) -> Result<SessionQueryRows, DbError> {
    if let (Some(min), Some(max)) = (filter.status_min, filter.status_max)
        && min > max
    {
        return Err(DbError::Validation(
            "statusMin must not be greater than statusMax".to_string(),
        ));
    }
    if let (Some(min), Some(max)) = (filter.min_duration_ms, filter.max_duration_ms)
        && min > max
    {
        return Err(DbError::Validation(
            "minDurationMs must not be greater than maxDurationMs".to_string(),
        ));
    }

    let limit = limit.clamp(1, MAX_SESSION_SEARCH_LIMIT);
    let cursor = cursor.map(decode_cursor).transpose()?;
    let mut conditions: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();
    let mut index = 1usize;
    let mut needs_details_join = false;
    let failures_available =
        crate::connection::table_has_columns(
            conn,
            "session_summaries",
            &["failure_origin", "failure_kind"],
        )? && crate::connection::table_has_columns(conn, "session_details", &["failure_message"])?;
    let run_filter_available =
        crate::connection::table_has_columns(conn, "capture_run_sessions", &["run_id"])?;

    if let Some(run_id) = filter
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if run_filter_available {
            conditions.push(format!(
                "EXISTS (SELECT 1 FROM capture_run_sessions association \
                 WHERE association.session_id = s.id AND association.run_id = ?{index})"
            ));
            values.push(Value::Text(run_id.to_string()));
            index += 1;
        } else {
            // Older databases have no run attribution; never match them by
            // guessing from timestamps.
            conditions.push("0".to_string());
        }
    }

    match completion_range {
        Some(CompletionRange::After(sequence)) => {
            conditions.push(format!("c.sequence > ?{index}"));
            values.push(Value::Integer(sequence));
            index += 1;
        }
        Some(CompletionRange::Snapshot {
            through_sequence,
            before_sequence,
        }) => {
            conditions.push(format!("c.sequence <= ?{index}"));
            values.push(Value::Integer(through_sequence));
            index += 1;
            if let Some(sequence) = before_sequence {
                conditions.push(format!("c.sequence < ?{index}"));
                values.push(Value::Integer(sequence));
                index += 1;
            }
        }
        None => {}
    }

    if let Some(host) = filter
        .host
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        conditions.push(format!("LOWER(s.host) = ?{index}"));
        values.push(Value::Text(host.to_lowercase()));
        index += 1;
    }

    if let Some(host_contains) = filter
        .host_contains
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        conditions.push(format!("LOWER(s.host) LIKE ?{index} ESCAPE '\\'"));
        values.push(Value::Text(format!(
            "%{}%",
            escape_like_pattern(&host_contains.to_lowercase())
        )));
        index += 1;
    }

    if let Some(path_contains) = filter
        .path_contains
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        conditions.push(format!("instr(s.path, ?{index}) > 0"));
        values.push(Value::Text(path_contains.to_string()));
        index += 1;
    }

    for (name, value) in &filter.query_params {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        needs_details_join = true;
        conditions.push(format!(
            "(json_valid(d.query_params) AND EXISTS (SELECT 1 FROM json_each(d.query_params) AS qp \
             WHERE json_extract(qp.value, '$.name') = ?{index} \
             AND json_extract(qp.value, '$.value') = ?{next}))",
            next = index + 1
        ));
        values.push(Value::Text(name.to_string()));
        values.push(Value::Text(value.clone()));
        index += 2;
    }

    if let Some(method) = filter
        .method
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        conditions.push(format!("UPPER(s.method) = ?{index}"));
        values.push(Value::Text(method.to_uppercase()));
        index += 1;
    }

    if let Some(status_min) = filter.status_min {
        conditions.push(format!("s.status_code >= ?{index}"));
        values.push(Value::Integer(i64::from(status_min)));
        index += 1;
    }

    if let Some(status_max) = filter.status_max {
        conditions.push(format!("s.status_code <= ?{index}"));
        values.push(Value::Integer(i64::from(status_max)));
        index += 1;
    }

    if let Some(protocol) = filter
        .protocol
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let protocol = protocol.to_lowercase();
        conditions.push(format!(
            "(LOWER(s.scheme) = ?{index} OR LOWER(s.protocol) = ?{index} OR LOWER(s.http_version) = ?{index})"
        ));
        values.push(Value::Text(protocol));
        index += 1;
    }

    if let Some(mime) = filter
        .mime
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        conditions.push(format!(
            "LOWER(COALESCE(s.response_mime_type, '')) LIKE ?{index} ESCAPE '\\'"
        ));
        values.push(Value::Text(format!(
            "%{}%",
            escape_like_pattern(&mime.to_lowercase())
        )));
        index += 1;
    }

    if let Some(started_after) = filter
        .started_after
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        conditions.push(request_time_bound("s.started_at", index, true));
        values.push(Value::Text(started_after.to_string()));
        index += 1;
    }

    if let Some(started_before) = filter
        .started_before
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        conditions.push(request_time_bound("s.started_at", index, false));
        values.push(Value::Text(started_before.to_string()));
        index += 1;
    }

    if let Some(min_duration_ms) = filter.min_duration_ms {
        conditions.push(format!("s.duration_ms >= ?{index}"));
        values.push(Value::Integer(
            i64::try_from(min_duration_ms).unwrap_or(i64::MAX),
        ));
        index += 1;
    }

    if let Some(max_duration_ms) = filter.max_duration_ms {
        conditions.push(format!("s.duration_ms <= ?{index}"));
        values.push(Value::Integer(
            i64::try_from(max_duration_ms).unwrap_or(i64::MAX),
        ));
        index += 1;
    }

    let wants_failure = filter.failed_only
        || filter
            .failure_kind
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
        || filter
            .failure_origin
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty());
    if wants_failure && !failures_available {
        conditions.push("0".to_string());
    } else {
        if filter.failed_only {
            conditions.push("s.failure_kind IS NOT NULL".to_string());
        }

        if let Some(failure_kind) = filter
            .failure_kind
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            conditions.push(format!("s.failure_kind = ?{index}"));
            values.push(Value::Text(failure_kind.to_string()));
            index += 1;
        }

        if let Some(failure_origin) = filter
            .failure_origin
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            conditions.push(format!("s.failure_origin = ?{index}"));
            values.push(Value::Text(failure_origin.to_string()));
            index += 1;
        }
    }

    if let Some(keyword) = filter
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let keyword = format!("%{}%", escape_like_pattern(&keyword.to_lowercase()));
        let fields = if filter.search_in.is_empty() {
            vec![
                SessionSearchField::Url,
                SessionSearchField::Host,
                SessionSearchField::Path,
                SessionSearchField::Method,
            ]
        } else {
            filter.search_in.clone()
        };
        let mut clauses = Vec::new();
        for field in fields {
            let column = match field {
                SessionSearchField::Url => "LOWER(s.url)",
                SessionSearchField::Host => "LOWER(s.host)",
                SessionSearchField::Path => "LOWER(s.path)",
                SessionSearchField::Method => "LOWER(s.method)",
                SessionSearchField::Headers => {
                    needs_details_join = true;
                    "LOWER(d.request_headers || ' ' || d.response_headers)"
                }
                SessionSearchField::Query => {
                    needs_details_join = true;
                    "LOWER(d.query_params)"
                }
            };
            clauses.push(format!("{column} LIKE ?{index} ESCAPE '\\'"));
            values.push(Value::Text(keyword.clone()));
            index += 1;
        }
        conditions.push(format!("({})", clauses.join(" OR ")));
    }

    if let Some(cursor) = cursor {
        if cursor.sort_by != filter.sort_by.as_str()
            || cursor.sort_order != filter.sort_order.as_str()
        {
            return Err(DbError::Validation(
                "cursor does not match the requested sort order".to_string(),
            ));
        }
        let comparison = filter.sort_order.comparison();
        let (ms, ns) = request_time_parts("s.started_at");
        let (column_prefix, param_prefix) = if let Some(column) = filter.sort_by.sql_column() {
            let sort_value = cursor.sort_value.ok_or_else(|| {
                DbError::Validation("cursor is missing its sort value".to_string())
            })?;
            values.push(Value::Integer(sort_value));
            index += 1;
            (format!("{column}, "), format!("?{}, ", index - 1))
        } else {
            (String::new(), String::new())
        };
        let (cursor_ms, cursor_ns) = request_time_parts(&format!("?{index}"));
        if column_prefix.is_empty() {
            // Expose the leading expression to SQLite's range planner. The
            // tuple below resolves ties within the cursor's millisecond.
            conditions.push(format!("{ms} {comparison}= {cursor_ms}"));
        }
        conditions.push(format!(
            "({column_prefix}{ms}, {ns}, s.id) {comparison} \
             ({param_prefix}{cursor_ms}, {cursor_ns}, ?{})",
            index + 1
        ));
        values.push(Value::Text(cursor.started_at));
        values.push(Value::Text(cursor.id));
        index += 2;
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conditions.join(" AND "))
    };
    let join_clause = if needs_details_join {
        " LEFT JOIN session_details d ON d.session_summary_id = s.id"
    } else {
        ""
    };
    let (source, completion_sequence, order_clause) = if let Some(range) = completion_range {
        let order = match range {
            CompletionRange::After(_) => "c.sequence ASC",
            CompletionRange::Snapshot { .. } => "c.sequence DESC",
        };
        (
            "session_completions c JOIN session_summaries s ON s.id = c.session_id",
            "c.sequence",
            order.to_owned(),
        )
    } else {
        let direction = filter.sort_order.sql();
        let (ms, ns) = request_time_parts("s.started_at");
        let primary = filter
            .sort_by
            .sql_column()
            .map(|column| format!("{column} {direction}, "))
            .unwrap_or_default();
        let order_clause = format!("{primary}{ms} {direction}, {ns} {direction}, s.id {direction}");
        ("session_summaries s", "0", order_clause)
    };
    let failure_columns = if failures_available {
        "s.failure_origin, s.failure_kind,
         (SELECT d.failure_message FROM session_details d
          WHERE d.session_summary_id = s.id) AS failure_message"
    } else {
        "NULL AS failure_origin, NULL AS failure_kind, NULL AS failure_message"
    };
    let sql = format!(
        "SELECT s.id, s.method, s.host, s.path, s.protocol, s.scheme, s.http_version,
                s.transport_protocol, s.application_protocol, s.started_at, s.finished_at,
                s.duration_ms, s.size_bytes, s.status_code, s.url, s.response_mime_type,
                {failure_columns}, {completion_sequence} AS completion_sequence
         FROM {source}{join_clause}{where_clause}
         ORDER BY {order_clause}
         LIMIT ?{index}"
    );
    values.push(Value::Integer((limit + 1) as i64));

    let mut statement = conn
        .prepare(&sql)
        .map_err(|error| DbError::query("prepare session search", error))?;
    let rows: Result<Vec<_>, DbError> = statement
        .query_map(params_from_iter(values), |row| {
            Ok((row_to_summary(row)?, row.get("completion_sequence")?))
        })
        .map_err(|error| DbError::query("query session search", error))?
        .map(|row| row.map_err(|error| DbError::query("decode session search row", error)))
        .collect();
    let mut rows = rows?;
    let has_more = rows.len() > limit;
    rows.truncate(limit);
    Ok((rows, has_more))
}

fn encode_cursor(
    row: &SessionSummaryRow,
    sort_by: SessionSortField,
    sort_order: SortOrder,
) -> Result<String, DbError> {
    let payload = CursorPayload {
        version: SESSION_SEARCH_SCHEMA_VERSION,
        sort_by: sort_by.as_str().to_string(),
        sort_order: sort_order.as_str().to_string(),
        started_at: row.started_at.clone(),
        id: row.id.clone(),
        sort_value: match sort_by {
            SessionSortField::StartedAt => None,
            SessionSortField::DurationMs => {
                Some(i64::try_from(row.duration_ms).unwrap_or(i64::MAX))
            }
            SessionSortField::SizeBytes => Some(i64::try_from(row.size_bytes).unwrap_or(i64::MAX)),
            SessionSortField::StatusCode => Some(i64::from(row.status_code)),
        },
    };
    let json = serde_json::to_vec(&payload)
        .map_err(|error| DbError::Validation(format!("encode cursor: {error}")))?;
    Ok(URL_SAFE_NO_PAD.encode(json))
}

fn decode_cursor(cursor: &str) -> Result<CursorPayload, DbError> {
    if cursor.len() > 1024 {
        return Err(DbError::Validation("invalid cursor".to_string()));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(cursor)
        .map_err(|_| DbError::Validation("invalid cursor".to_string()))?;
    let payload: CursorPayload = serde_json::from_slice(&bytes)
        .map_err(|_| DbError::Validation("invalid cursor".to_string()))?;
    if payload.version != SESSION_SEARCH_SCHEMA_VERSION
        || payload.started_at.trim().is_empty()
        || payload.id.trim().is_empty()
        || payload.id.len() > 256
        || !matches!(
            payload.sort_by.as_str(),
            "startedAt" | "durationMs" | "sizeBytes" | "statusCode"
        )
        || !matches!(payload.sort_order.as_str(), "asc" | "desc")
        || (payload.sort_by == "startedAt" && payload.sort_value.is_some())
        || (payload.sort_by != "startedAt" && payload.sort_value.is_none())
    {
        return Err(DbError::Validation("invalid cursor".to_string()));
    }
    Ok(payload)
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

// Match the existing timeline expression index for the UTC millisecond,
// then compare the remaining six fractional digits without floating-point
// rounding. Expressions are column names or numbered placeholders, never data.
pub(crate) fn request_time_parts(expr: &str) -> (String, String) {
    let millis = crate::test_timelines::REQUEST_TIME_SQL.replace("started_at", expr);
    let nanos = format!(
        "CASE WHEN substr({expr}, 20, 5) GLOB '.[0-9][0-9][0-9][0-9]'
         THEN substr(substr({expr}, 24, length({expr}) - 23 - CASE
            WHEN substr({expr}, -6, 1) IN ('+', '-') THEN 6
            WHEN substr({expr}, -1) IN ('Z', 'z') THEN 1 ELSE 0 END) || '000000', 1, 6)
         ELSE '000000' END"
    );
    (millis, nanos)
}

pub(crate) fn request_time_bound(column: &str, index: usize, lower: bool) -> String {
    let (ms, ns) = request_time_parts(column);
    let (bound_ms, bound_ns) = request_time_parts(&format!("?{index}"));
    let op = if lower { ">=" } else { "<=" };
    // Keep an indexable range even when SQLite cannot seek on the tuple.
    format!("({ms} {op} {bound_ms} AND ({ms}, {ns}) {op} ({bound_ms}, {bound_ns}))")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::open_in_memory;

    fn insert_session(conn: &Connection, id: &str, host: &str, started_at: &str, status: u16) {
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, scheme, http_version,
                 transport_protocol, application_protocol, started_at, finished_at,
                 duration_ms, size_bytes, status_code, url)
             VALUES (?1, 'GET', ?2, '/login', 'HTTP/2', 'https', '2', 'tcp', 'http',
                     ?3, ?3, 120, 10, ?4, ?5)",
            rusqlite::params![
                id,
                host,
                started_at,
                status,
                format!("https://{host}/login")
            ],
        )
        .unwrap();
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_session_full(
        conn: &Connection,
        id: &str,
        path: &str,
        started_at: &str,
        status: u16,
        duration_ms: i64,
        size_bytes: i64,
        query_params: &str,
    ) {
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, scheme, http_version,
                 transport_protocol, application_protocol, started_at, finished_at,
                 duration_ms, size_bytes, status_code, url)
             VALUES (?1, 'POST', 'api.example.com', ?2, 'HTTP/2', 'https', '2', 'tcp', 'http',
                     ?3, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                id,
                path,
                started_at,
                duration_ms,
                size_bytes,
                status,
                format!("https://api.example.com{path}")
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_details (id, session_summary_id, query_params)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![format!("{id}-detail"), id, query_params],
        )
        .unwrap();
    }

    #[test]
    fn short_fractions_with_offsets_match_utc_bounds_and_cursor() {
        let conn = open_in_memory().unwrap();
        insert_session(&conn, "a", "test", "2026-12-21T11:00:00.1+01:00", 200);
        insert_session(&conn, "b", "test", "2026-12-21T09:00:00.12-01:00", 200);
        let filter = SessionSearchFilter {
            started_after: Some("2026-12-21T10:00:00.100Z".into()),
            started_before: Some("2026-12-21T10:00:00.12+00:00".into()),
            ..Default::default()
        };

        let first = search_sessions(&conn, &filter, 1, None).unwrap();
        let next = search_sessions(&conn, &filter, 1, first.next_cursor.as_deref()).unwrap();

        assert_eq!(first.items[0].id, "b");
        assert_eq!(next.items[0].id, "a");
        assert!(!next.truncated);
    }

    #[test]
    fn utc_bounds_and_pagination_preserve_subsecond_order() {
        let conn = open_in_memory().unwrap();
        insert_session(&conn, "a", "test", "2026-12-21T10:00:00Z", 200);
        insert_session(&conn, "b", "test", "2026-12-21T10:00:00.500+00:00", 200);
        insert_session(
            &conn,
            "c",
            "test",
            "2026-12-21T11:00:00.500000001+01:00",
            200,
        );
        let filter = SessionSearchFilter {
            started_after: Some("2026-12-21T10:00:00Z".into()),
            started_before: Some("2026-12-21T10:00:00.500Z".into()),
            ..Default::default()
        };

        let page = search_sessions(&conn, &filter, 1, None).unwrap();
        let next = search_sessions(&conn, &filter, 1, page.next_cursor.as_deref()).unwrap();

        assert_eq!(page.items[0].id, "b");
        assert_eq!(next.items[0].id, "a");
        assert!(!next.truncated);
    }

    #[test]
    fn cursor_pagination_is_stable_for_equal_timestamps() {
        let conn = open_in_memory().unwrap();
        insert_session(&conn, "b", "api.example.com", "2026-10-17T10:00:00Z", 200);
        insert_session(&conn, "a", "api.example.com", "2026-10-17T10:00:00Z", 200);
        insert_session(&conn, "c", "api.example.com", "2026-10-17T09:00:00Z", 500);

        let first = search_sessions(&conn, &SessionSearchFilter::default(), 2, None).unwrap();
        assert_eq!(first.items.len(), 2);
        assert_eq!(first.items[0].id, "b");
        assert_eq!(first.items[1].id, "a");
        let cursor = first.next_cursor.unwrap();

        let second =
            search_sessions(&conn, &SessionSearchFilter::default(), 2, Some(&cursor)).unwrap();
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].id, "c");
        assert!(!second.truncated);
    }

    #[test]
    fn filters_status_and_host_contains() {
        let conn = open_in_memory().unwrap();
        insert_session(&conn, "s1", "api.example.com", "2026-10-17T10:00:00Z", 200);
        insert_session(&conn, "s2", "cdn.example.com", "2026-10-17T11:00:00Z", 500);
        let page = search_sessions(
            &conn,
            &SessionSearchFilter {
                host_contains: Some("api".into()),
                status_min: Some(400),
                ..SessionSearchFilter::default()
            },
            20,
            None,
        )
        .unwrap();
        assert!(page.items.is_empty());
    }

    #[test]
    fn invalid_cursor_is_rejected() {
        let conn = open_in_memory().unwrap();
        let err =
            search_sessions(&conn, &SessionSearchFilter::default(), 20, Some("bad")).unwrap_err();
        assert!(matches!(err, DbError::Validation(_)));
    }

    #[test]
    fn filters_by_path_and_query_params() {
        let conn = open_in_memory().unwrap();
        insert_session_full(
            &conn,
            "s1",
            "/v1/app.launch",
            "2026-10-17T10:00:00Z",
            200,
            100,
            10,
            r#"[{"name":"_method","value":"app.launch"}]"#,
        );
        insert_session_full(
            &conn,
            "s2",
            "/v1/other",
            "2026-10-17T10:01:00Z",
            200,
            100,
            10,
            r#"[{"name":"_method","value":"app.launch"}]"#,
        );

        let page = search_sessions(
            &conn,
            &SessionSearchFilter {
                path_contains: Some("app.launch".into()),
                query_params: vec![("_method".into(), "app.launch".into())],
                ..SessionSearchFilter::default()
            },
            20,
            None,
        )
        .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "s1");
    }

    #[test]
    fn malformed_query_details_are_skipped_without_failing_the_search() {
        let conn = open_in_memory().unwrap();
        insert_session_full(
            &conn,
            "broken",
            "/v1/broken",
            "2026-10-17T10:00:00Z",
            200,
            100,
            10,
            "not-json",
        );
        insert_session_full(
            &conn,
            "valid",
            "/v1/valid",
            "2026-10-17T10:01:00Z",
            200,
            100,
            10,
            r#"[{"name":"token","value":"yes"}]"#,
        );

        let page = search_sessions(
            &conn,
            &SessionSearchFilter {
                query_params: vec![("token".into(), "yes".into())],
                ..SessionSearchFilter::default()
            },
            20,
            None,
        )
        .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "valid");
    }

    #[test]
    fn sorts_by_supported_fields() {
        let conn = open_in_memory().unwrap();
        insert_session_full(
            &conn,
            "s1",
            "/a",
            "2026-10-17T10:00:00Z",
            500,
            100,
            300,
            "[]",
        );
        insert_session_full(
            &conn,
            "s2",
            "/b",
            "2026-10-17T10:01:00Z",
            200,
            300,
            100,
            "[]",
        );
        insert_session_full(
            &conn,
            "s3",
            "/c",
            "2026-10-17T10:02:00Z",
            400,
            200,
            200,
            "[]",
        );

        let ids = |sort_by, sort_order| {
            search_sessions(
                &conn,
                &SessionSearchFilter {
                    sort_by,
                    sort_order,
                    ..SessionSearchFilter::default()
                },
                20,
                None,
            )
            .unwrap()
            .items
            .into_iter()
            .map(|item| item.id)
            .collect::<Vec<_>>()
        };

        assert_eq!(
            ids(SessionSortField::DurationMs, SortOrder::Desc),
            ["s2", "s3", "s1"]
        );
        assert_eq!(
            ids(SessionSortField::SizeBytes, SortOrder::Desc),
            ["s1", "s3", "s2"]
        );
        assert_eq!(
            ids(SessionSortField::StatusCode, SortOrder::Asc),
            ["s2", "s3", "s1"]
        );
    }

    #[test]
    fn sorted_cursor_pagination_is_stable_for_equal_values() {
        let conn = open_in_memory().unwrap();
        insert_session_full(
            &conn,
            "old",
            "/a",
            "2026-10-17T10:00:00Z",
            200,
            200,
            10,
            "[]",
        );
        insert_session_full(
            &conn,
            "new",
            "/b",
            "2026-10-17T10:02:00Z",
            200,
            200,
            10,
            "[]",
        );
        insert_session_full(
            &conn,
            "last",
            "/c",
            "2026-10-17T10:01:00Z",
            200,
            100,
            10,
            "[]",
        );
        let filter = SessionSearchFilter {
            sort_by: SessionSortField::DurationMs,
            sort_order: SortOrder::Desc,
            ..SessionSearchFilter::default()
        };

        let first = search_sessions(&conn, &filter, 2, None).unwrap();
        assert_eq!(
            first
                .items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["new", "old"]
        );
        let cursor = first.next_cursor.unwrap();
        let second = search_sessions(&conn, &filter, 2, Some(&cursor)).unwrap();
        assert_eq!(second.items.len(), 1);
        assert_eq!(second.items[0].id, "last");
        assert!(!second.truncated);
    }

    #[test]
    fn cursor_rejects_a_different_sort_request() {
        let conn = open_in_memory().unwrap();
        insert_session(&conn, "a", "api.example.com", "2026-10-17T10:00:00Z", 200);
        insert_session(&conn, "b", "api.example.com", "2026-10-17T09:00:00Z", 200);

        let first = search_sessions(&conn, &SessionSearchFilter::default(), 1, None).unwrap();
        let cursor = first.next_cursor.unwrap();
        let error = search_sessions(
            &conn,
            &SessionSearchFilter {
                sort_by: SessionSortField::DurationMs,
                ..SessionSearchFilter::default()
            },
            1,
            Some(&cursor),
        )
        .unwrap_err();
        assert!(matches!(error, DbError::Validation(_)));
    }

    #[test]
    fn run_filter_uses_immutable_attribution_and_fails_closed_without_the_table() {
        let conn = open_in_memory().unwrap();
        insert_session(
            &conn,
            "inside",
            "api.example.com",
            "2026-10-17T10:00:00Z",
            200,
        );
        insert_session(
            &conn,
            "outside",
            "api.example.com",
            "2026-10-17T10:00:01Z",
            200,
        );
        crate::capture_runs::start_run(&conn, "run-1", "2026-10-17T09:59:59Z").unwrap();
        crate::capture_runs::associate_session(&conn, "run-1", "inside").unwrap();
        let filter = SessionSearchFilter {
            run_id: Some("run-1".into()),
            ..SessionSearchFilter::default()
        };
        let page = search_sessions(&conn, &filter, 20, None).unwrap();
        assert_eq!(
            page.items
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["inside"]
        );
        let missing = search_sessions(
            &conn,
            &SessionSearchFilter {
                run_id: Some("missing".into()),
                ..SessionSearchFilter::default()
            },
            20,
            None,
        )
        .unwrap();
        assert!(missing.items.is_empty());

        conn.execute_batch("DROP TABLE capture_run_sessions;")
            .unwrap();
        let legacy = search_sessions(&conn, &filter, 20, None).unwrap();
        assert!(legacy.items.is_empty());
    }
}
