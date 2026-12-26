use rusqlite::{Connection, OptionalExtension};

use crate::DbError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionWatermark {
    database_id: String,
    sequence: i64,
}

impl CompletionWatermark {
    pub fn sequence(&self) -> i64 {
        self.sequence
    }

    pub fn at(&self, sequence: i64) -> Self {
        Self {
            database_id: self.database_id.clone(),
            sequence,
        }
    }

    pub fn encode(&self) -> String {
        format!("w2:{}:{}", self.database_id, self.sequence)
    }

    pub fn validate_against(&self, latest: &Self) -> Result<(), DbError> {
        if self.database_id != latest.database_id {
            return Err(DbError::Validation(
                "Session cursor belongs to another database.".into(),
            ));
        }
        if self.sequence > latest.sequence {
            return Err(DbError::Validation(
                "Session cursor is ahead of this database's completion history.".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionCursor {
    Legacy,
    Current(CompletionWatermark),
}

impl CompletionCursor {
    pub fn parse(token: &str) -> Result<Self, DbError> {
        let token = token.trim();
        let invalid = || {
            DbError::Validation(
            "afterWatermark must be a valid AIProxy watermark (w1:<rowid> or w2:<databaseId>:<completionSeq>).".into(),
        )
        };
        if let Some(value) = token.strip_prefix("w1:") {
            parse_sequence(value).ok_or_else(invalid)?;
            return Ok(Self::Legacy);
        }
        let (database_id, sequence) = token
            .strip_prefix("w2:")
            .and_then(|value| value.split_once(':'))
            .ok_or_else(invalid)?;
        if database_id.len() != 32 || !database_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        Ok(Self::Current(CompletionWatermark {
            database_id: database_id.to_ascii_lowercase(),
            sequence: parse_sequence(sequence).ok_or_else(invalid)?,
        }))
    }

    pub fn resolve(self, latest: &CompletionWatermark) -> Result<CompletionWatermark, DbError> {
        match self {
            // A rowid watermark cannot establish which earlier requests
            // had finished. Replay retained matches using the new ordering.
            Self::Legacy => Ok(latest.at(0)),
            Self::Current(watermark) => {
                watermark.validate_against(latest)?;
                Ok(watermark)
            }
        }
    }
}

fn parse_sequence(value: &str) -> Option<i64> {
    value.parse::<i64>().ok().filter(|sequence| *sequence >= 0)
}

pub(crate) fn completion_schema_available(conn: &Connection) -> Result<bool, DbError> {
    conn.query_row(
        "SELECT count(*) = 2 FROM sqlite_master WHERE type = 'table'
         AND name IN ('session_completions', 'session_completion_identity')",
        [],
        |row| row.get(0),
    )
    .map_err(|error| DbError::query("detect session completion schema", error))
}

/// Whether a session has a committed completion record.
///
/// Only an existing row in `session_completions` counts. A non-empty
/// `finished_at` is not evidence of completion because pending session rows are
/// created with `finished_at` set to their start time, and a legacy database
/// without the completion tables reports `false` rather than guessing.
/// HTTP status 0 sessions that recorded a terminal failure are completed by the
/// same trigger rules as any other terminal row (`status_code != 0` or
/// `failure_kind IS NOT NULL`).
pub fn is_session_completed(conn: &Connection, session_id: &str) -> Result<bool, DbError> {
    if !completion_schema_available(conn)? {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_completions WHERE session_id = ?1)",
        [session_id],
        |row| row.get::<_, i64>(0),
    )
    .map(|value| value != 0)
    .map_err(|error| DbError::query("check session completion", error))
}

/// Read the latest committed sequence, including IDs assigned to deleted
/// sessions. Clearing sessions must not make a valid watermark move backwards.
pub fn read_completion_watermark(
    conn: &Connection,
) -> Result<Option<CompletionWatermark>, DbError> {
    if !completion_schema_available(conn)? {
        return Ok(None);
    }
    conn.query_row(
        "SELECT database_id, COALESCE((SELECT seq FROM sqlite_sequence WHERE name='session_completions'), 0)
         FROM session_completion_identity WHERE singleton=1",
        [],
        |row| Ok(CompletionWatermark { database_id: row.get(0)?, sequence: row.get(1)? }),
    )
    .optional()
    .map_err(|error| DbError::query("read session completion watermark", error))
}

/// Prefilter by a unique marker in the newly completed range. Callers must
/// still verify the exact header name and value on the captured request.
pub fn completed_header_candidates(
    conn: &Connection,
    after: &CompletionWatermark,
    through: &CompletionWatermark,
    marker: &str,
) -> Result<Vec<String>, DbError> {
    after.validate_against(through)?;
    if after.sequence == through.sequence {
        return Ok(Vec::new());
    }
    let query_error = |error| DbError::query("find completed header candidates", error);
    let mut statement = conn
        .prepare_cached(
            "SELECT c.session_id FROM session_completions c
             JOIN session_details d ON d.session_summary_id = c.session_id
             WHERE c.sequence > ?1 AND c.sequence <= ?2 AND instr(d.request_headers, ?3) > 0
             ORDER BY c.sequence",
        )
        .map_err(query_error)?;
    let rows = statement
        .query_map(
            rusqlite::params![after.sequence, through.sequence, marker],
            |row| row.get(0),
        )
        .map_err(query_error)?;
    rows.collect::<Result<_, _>>().map_err(query_error)
}

pub(crate) fn migrate_session_completions(conn: &Connection) -> Result<(), DbError> {
    let migrate_error =
        |error| DbError::MigrationFailed(format!("migrate session completions: {error}"));
    let tx = conn.unchecked_transaction().map_err(migrate_error)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_completion_identity (
            singleton   INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
            database_id TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS session_completions (
            sequence   INTEGER PRIMARY KEY AUTOINCREMENT,
            session_id TEXT NOT NULL UNIQUE REFERENCES session_summaries(id) ON DELETE CASCADE
        );",
    )
    .map_err(migrate_error)?;
    let initialized = tx
        .execute(
            "INSERT OR IGNORE INTO session_completion_identity (singleton, database_id)
         VALUES (1, lower(hex(randomblob(16))))",
            [],
        )
        .map_err(migrate_error)?;
    if initialized == 1 {
        tx.execute(
            "INSERT INTO session_completions (session_id)
             SELECT id FROM session_summaries
             WHERE finished_at <> '' AND (status_code <> 0 OR failure_kind IS NOT NULL)
             ORDER BY julianday(finished_at), finished_at, id",
            [],
        )
        .map_err(migrate_error)?;
    }
    // Triggers are part of the writer transaction, including summary/detail
    // upserts. Retried or enriched snapshots keep their first sequence.
    tx.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS session_completion_after_insert
         AFTER INSERT ON session_summaries
         WHEN NEW.finished_at <> '' AND (NEW.status_code <> 0 OR NEW.failure_kind IS NOT NULL)
         BEGIN
            INSERT INTO session_completions (session_id) VALUES (NEW.id);
         END;
         CREATE TRIGGER IF NOT EXISTS session_completion_after_update
         AFTER UPDATE OF finished_at, status_code, failure_kind ON session_summaries
         WHEN NEW.finished_at <> '' AND (NEW.status_code <> 0 OR NEW.failure_kind IS NOT NULL)
              AND NOT EXISTS (SELECT 1 FROM session_completions WHERE session_id = NEW.id)
         BEGIN
            INSERT INTO session_completions (session_id) VALUES (NEW.id);
         END;",
    )
    .map_err(migrate_error)?;
    tx.commit().map_err(migrate_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn test_conn() -> Connection {
        crate::connection::open_in_memory().expect("open in-memory database")
    }

    fn insert_summary(
        conn: &Connection,
        id: &str,
        finished_at: &str,
        status_code: u16,
        failure_kind: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, scheme, http_version,
                 transport_protocol, application_protocol, started_at, finished_at,
                 duration_ms, size_bytes, status_code, url, response_mime_type,
                 failure_origin, failure_kind)
             VALUES (?1, 'POST', 'grpc.example.com', '/test.Sample/Unary', 'HTTP/2',
                     'https', '2', 'tcp', 'grpc', '2026-12-20T10:00:00Z', ?2,
                     100, 64, ?3, 'https://grpc.example.com/test.Sample/Unary',
                     'application/grpc', ?4, ?5)",
            params![
                id,
                finished_at,
                status_code as i32,
                failure_kind.map(|_| "proxy"),
                failure_kind
            ],
        )
        .unwrap();
    }

    #[test]
    fn pending_row_with_non_empty_finished_at_is_not_completed() {
        let conn = test_conn();
        // Pending records set finished_at to the start time and keep status 0
        // with no failure marker; only the completion row may mark completion.
        insert_summary(&conn, "pending-1", "2026-12-20T10:00:00Z", 0, None);

        assert!(!is_session_completed(&conn, "pending-1").unwrap());
        let completion_rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_completions WHERE session_id = 'pending-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(completion_rows, 0, "pending rows must not be backfilled");
    }

    #[test]
    fn pending_row_completes_once_terminal_fields_are_written() {
        let conn = test_conn();
        insert_summary(&conn, "pending-2", "2026-12-20T10:00:00Z", 0, None);
        assert!(!is_session_completed(&conn, "pending-2").unwrap());

        conn.execute(
            "UPDATE session_summaries
                SET status_code = 200, finished_at = '2026-12-20T10:00:01Z'
              WHERE id = 'pending-2'",
            [],
        )
        .unwrap();
        assert!(is_session_completed(&conn, "pending-2").unwrap());
    }

    #[test]
    fn status_zero_terminal_failure_with_completion_is_completed() {
        let conn = test_conn();
        insert_summary(
            &conn,
            "failed-1",
            "2026-12-20T10:00:02Z",
            0,
            Some("connect_failed"),
        );
        let completion_rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_completions WHERE session_id = 'failed-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(completion_rows, 1);
        assert!(is_session_completed(&conn, "failed-1").unwrap());
    }

    #[test]
    fn missing_session_and_unknown_id_are_not_completed() {
        let conn = test_conn();
        assert!(!is_session_completed(&conn, "does-not-exist").unwrap());

        // A legacy database without completion tables must answer false rather
        // than failing the lookup.
        let legacy = Connection::open_in_memory().unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE session_summaries (
                    id TEXT NOT NULL PRIMARY KEY,
                    method TEXT NOT NULL,
                    host TEXT NOT NULL,
                    path TEXT NOT NULL,
                    protocol TEXT NOT NULL,
                    started_at TEXT NOT NULL,
                    duration_ms INTEGER NOT NULL DEFAULT 0,
                    status_code INTEGER NOT NULL DEFAULT 0,
                    url TEXT NOT NULL
                );",
            )
            .unwrap();
        legacy
            .execute(
                "INSERT INTO session_summaries
                    (id, method, host, path, protocol, started_at, duration_ms, status_code, url)
                 VALUES ('legacy-1', 'GET', 'example.com', '/', 'HTTP/1.1',
                         '2026-12-20T10:00:00Z', 0, 200, 'https://example.com/')",
                [],
            )
            .unwrap();
        assert!(!is_session_completed(&legacy, "legacy-1").unwrap());
    }

    #[test]
    fn deleting_a_session_removes_its_completion() {
        let conn = test_conn();
        insert_summary(&conn, "deleted-1", "2026-12-20T10:00:00Z", 200, None);
        assert!(is_session_completed(&conn, "deleted-1").unwrap());
        conn.execute("DELETE FROM session_summaries WHERE id = 'deleted-1'", [])
            .unwrap();
        assert!(!is_session_completed(&conn, "deleted-1").unwrap());
    }

    #[test]
    fn upsert_session_commits_completion_only_for_terminal_rows() {
        use crate::sessions::{upsert_session, SessionDetailRow, SessionSummaryRow};

        fn summary(id: &str) -> SessionSummaryRow {
            SessionSummaryRow {
                id: id.to_string(),
                method: "POST".to_string(),
                host: "grpc.example.com".to_string(),
                path: "/test.Sample/Unary".to_string(),
                protocol: "HTTP/2".to_string(),
                scheme: "https".to_string(),
                http_version: "2".to_string(),
                transport_protocol: "tcp".to_string(),
                application_protocol: "grpc".to_string(),
                // Pending rows are created with finished_at == started_at.
                started_at: "2026-12-20T10:00:00Z".to_string(),
                finished_at: "2026-12-20T10:00:00Z".to_string(),
                duration_ms: 0,
                size_bytes: 0,
                status_code: 0,
                url: "https://grpc.example.com/test.Sample/Unary".to_string(),
                response_mime_type: None,
                failure_origin: None,
                failure_kind: None,
                failure_message: None,
            }
        }

        fn detail(id: &str, failure_message: Option<&str>) -> SessionDetailRow {
            SessionDetailRow {
                id: format!("{id}-detail"),
                session_summary_id: id.to_string(),
                query_params: "[]".to_string(),
                cookies: "[]".to_string(),
                request_headers: "[]".to_string(),
                response_headers: "[]".to_string(),
                raw_request: None,
                raw_response: None,
                client_address: None,
                server_ip: None,
                tls_cipher_suite: None,
                tls_protocol: None,
                request_body_ref: None,
                response_body_ref: None,
                timing: None,
                trailers: None,
                h2_stream_id: None,
                via_upstream_proxy: None,
                failure_message: failure_message.map(str::to_string),
                request_body_state: None,
                response_body_state: None,
            }
        }

        let conn = test_conn();
        upsert_session(&conn, &summary("flow-1"), &detail("flow-1", None)).unwrap();
        assert!(
            !is_session_completed(&conn, "flow-1").unwrap(),
            "a pending row with finished_at set is not completed"
        );

        // The terminal update (status 0 + failure_kind) fires the completion
        // trigger in the same transaction as the session upsert.
        let mut failed = summary("flow-1");
        failed.failure_origin = Some("proxy".to_string());
        failed.failure_kind = Some("connect_failed".to_string());
        upsert_session(
            &conn,
            &failed,
            &detail("flow-1", Some("upstream refused the connection")),
        )
        .unwrap();
        assert!(is_session_completed(&conn, "flow-1").unwrap());

        // Re-upserting a completed session keeps its original completion row.
        upsert_session(&conn, &failed, &detail("flow-1", Some("retry"))).unwrap();
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_completions WHERE session_id = 'flow-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
    }
}
