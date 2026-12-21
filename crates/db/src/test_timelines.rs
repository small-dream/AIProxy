use crate::DbError;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestTimeline {
    pub id: String,
    pub name: String,
    pub created_ms: i64,
    pub finished_ms: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaseMarker {
    pub id: String,
    pub timeline_id: String,
    pub case_name: String,
    pub started_ms: i64,
    /// Stable case key shared by every launch of the same case.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case_id: Option<String>,
    /// Launch label, for example cold or warm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<String>,
    /// App or build identifier for this launch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Free-form note written back to the caller's checklist.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Number of captured requests in this marker's window. Only populated by
    /// `markers`; `mark` returns the new marker before any later request lands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_count: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineRequest {
    pub id: String,
    pub started_at: String,
    pub method: String,
    pub host: String,
    pub path: String,
    pub status_code: i64,
    pub duration_ms: i64,
}

/// Optional metadata attached to a case marker. Empty strings normalize to
/// `None` so retries with omitted fields stay idempotent.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MarkerMetadata {
    pub case_id: Option<String>,
    pub launch: Option<String>,
    pub app: Option<String>,
    pub note: Option<String>,
}

const MARKER_SELECT: &str = "id, timeline_id, case_name, started_ms, case_id, launch, app, note";

fn db_error(error: rusqlite::Error) -> DbError {
    DbError::query("access test timeline", error)
}

fn timeline(row: &Row<'_>) -> rusqlite::Result<TestTimeline> {
    Ok(TestTimeline {
        id: row.get(0)?,
        name: row.get(1)?,
        created_ms: row.get(2)?,
        finished_ms: row.get(3)?,
    })
}

fn marker(row: &Row<'_>) -> rusqlite::Result<CaseMarker> {
    Ok(CaseMarker {
        id: row.get(0)?,
        timeline_id: row.get(1)?,
        case_name: row.get(2)?,
        started_ms: row.get(3)?,
        case_id: row.get(4)?,
        launch: row.get(5)?,
        app: row.get(6)?,
        note: row.get(7)?,
        request_count: None,
    })
}

fn marker_with_count(row: &Row<'_>) -> rusqlite::Result<CaseMarker> {
    let mut marker = marker(row)?;
    marker.request_count = Some(row.get(8)?);
    Ok(marker)
}

fn get(conn: &Connection, id: &str) -> Result<TestTimeline, DbError> {
    conn.query_row(
        "SELECT id,name,created_ms,finished_ms FROM test_timelines WHERE id=?1",
        [id],
        timeline,
    )
    .optional()
    .map_err(db_error)?
    .ok_or_else(|| DbError::not_found("timeline", id))
}

pub fn list(conn: &Connection) -> Result<Vec<TestTimeline>, DbError> {
    let mut stmt = conn
        .prepare(
            "SELECT id,name,created_ms,finished_ms FROM test_timelines ORDER BY created_ms DESC,id",
        )
        .map_err(db_error)?;
    let rows = stmt.query_map([], timeline).map_err(db_error)?;
    rows.collect::<Result<_, _>>().map_err(db_error)
}

pub fn markers(conn: &Connection, id: &str) -> Result<Vec<CaseMarker>, DbError> {
    let request_time = REQUEST_TIME_SQL;
    let sql = format!(
        "SELECT m.id, m.timeline_id, m.case_name, m.started_ms,
                m.case_id, m.launch, m.app, m.note,
                (SELECT count(*) FROM session_summaries
                 WHERE {request_time} >= julianday(m.started_ms/1000.0,'unixepoch')
                   AND {request_time} < coalesce(julianday((
                       SELECT n.started_ms FROM test_case_markers n
                       WHERE n.timeline_id = m.timeline_id AND n.sequence > m.sequence
                       ORDER BY n.sequence LIMIT 1
                   )/1000.0,'unixepoch'), julianday(t.finished_ms/1000.0,'unixepoch'), 1e20)
                ) AS request_count
         FROM test_case_markers m
         JOIN test_timelines t ON t.id = m.timeline_id
         WHERE m.timeline_id = ?1
         ORDER BY m.sequence"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_error)?;
    let rows = stmt.query_map([id], marker_with_count).map_err(db_error)?;
    rows.collect::<Result<_, _>>().map_err(db_error)
}

fn label(value: &str) -> Result<&str, DbError> {
    let value = value.trim();
    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(DbError::Validation(
            "Expected a name of 1–256 bytes without control characters".into(),
        ));
    }
    Ok(value)
}

fn optional_label(value: Option<&str>) -> Result<Option<String>, DbError> {
    match value {
        None => Ok(None),
        Some(value) => {
            let value = value.trim();
            if value.is_empty() {
                return Ok(None);
            }
            if value.len() > 256 || value.chars().any(char::is_control) {
                return Err(DbError::Validation(
                    "Expected metadata of 1–256 bytes without control characters".into(),
                ));
            }
            Ok(Some(value.to_string()))
        }
    }
}

impl MarkerMetadata {
    fn normalized(
        case_id: Option<&str>,
        launch: Option<&str>,
        app: Option<&str>,
        note: Option<&str>,
    ) -> Result<Self, DbError> {
        Ok(Self {
            case_id: optional_label(case_id)?,
            launch: optional_label(launch)?,
            app: optional_label(app)?,
            note: optional_label(note)?,
        })
    }
}

pub fn create(conn: &Connection, id: &str, name: &str, now: i64) -> Result<TestTimeline, DbError> {
    let name = label(name)?;
    conn.execute(
        "INSERT INTO test_timelines(id, name, created_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT(id) DO NOTHING",
        params![id, name, now],
    )
    .map_err(db_error)?;
    let saved = get(conn, id)?;
    if saved.name != name {
        return Err(DbError::Validation(
            "Timeline ID already used for a different name".into(),
        ));
    }
    Ok(saved)
}

pub fn mark(
    conn: &mut Connection,
    id: &str,
    timeline_id: &str,
    name: &str,
    metadata: MarkerMetadata,
    now: i64,
) -> Result<CaseMarker, DbError> {
    let name = label(name)?;
    let metadata = MarkerMetadata::normalized(
        metadata.case_id.as_deref(),
        metadata.launch.as_deref(),
        metadata.app.as_deref(),
        metadata.note.as_deref(),
    )?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let existing_sql = format!("SELECT {MARKER_SELECT} FROM test_case_markers WHERE id=?1");
    if let Some(saved) = tx
        .query_row(&existing_sql, [id], marker)
        .optional()
        .map_err(db_error)?
    {
        if saved.timeline_id == timeline_id
            && saved.case_name == name
            && saved.case_id == metadata.case_id
            && saved.launch == metadata.launch
            && saved.app == metadata.app
            && saved.note == metadata.note
        {
            return Ok(saved);
        }
        return Err(DbError::Validation(
            "Marker ID already used for a different case".into(),
        ));
    }
    let parent = get(&tx, timeline_id)?;
    if parent.finished_ms.is_some() {
        return Err(DbError::Validation("This timeline has finished".into()));
    }
    let insert_sql = format!(
        "INSERT INTO test_case_markers(id,timeline_id,case_name,started_ms,case_id,launch,app,note)
         SELECT ?1, ?2, ?3, max(?4, coalesce((
             SELECT started_ms FROM test_case_markers WHERE timeline_id = ?2 ORDER BY sequence DESC LIMIT 1
         ), ?5)), ?6, ?7, ?8, ?9
         RETURNING {MARKER_SELECT}"
    );
    let saved = tx
        .query_row(
            &insert_sql,
            params![
                id,
                timeline_id,
                name,
                now,
                parent.created_ms,
                metadata.case_id,
                metadata.launch,
                metadata.app,
                metadata.note
            ],
            marker,
        )
        .map_err(db_error)?;
    tx.commit().map_err(db_error)?;
    Ok(saved)
}

pub fn finish(conn: &Connection, id: &str, now: i64) -> Result<TestTimeline, DbError> {
    conn.execute(
        "UPDATE test_timelines SET finished_ms = max(?2, created_ms, coalesce((
             SELECT started_ms FROM test_case_markers WHERE timeline_id = ?1 ORDER BY sequence DESC LIMIT 1
         ), created_ms)) WHERE id = ?1 AND finished_ms IS NULL",
        params![id, now],
    ).map_err(db_error)?;
    get(conn, id)
}

/// Remove every test timeline and marker. Timelines describe capture windows,
/// so they are cleared alongside session storage.
pub fn clear_all(conn: &Connection) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(db_error)?;
    clear_in_transaction(&tx)?;
    tx.commit().map_err(db_error)
}

pub(crate) fn clear_in_transaction(tx: &rusqlite::Transaction<'_>) -> Result<(), DbError> {
    tx.execute("DELETE FROM test_case_markers", [])
        .map_err(db_error)?;
    tx.execute("DELETE FROM test_timelines", [])
        .map_err(db_error)?;
    Ok(())
}

// SQLite rounds sub-millisecond fractions. Truncate RFC 3339 timestamps before
// conversion so a request immediately before a marker stays in the earlier case.
// Check all four digits: position 24 alone may be part of an offset in .12+01:00.
pub(crate) const REQUEST_TIME_SQL: &str = "julianday(CASE
    WHEN substr(started_at, 5, 1) != '-' OR substr(started_at, 8, 1) != '-' THEN NULL
    WHEN substr(started_at, 20, 5) GLOB '.[0-9][0-9][0-9][0-9]'
    THEN substr(started_at, 1, 23) || CASE
        WHEN substr(started_at, -1) IN ('Z', 'z') THEN 'Z'
        WHEN substr(started_at, -6, 1) IN ('+', '-') THEN substr(started_at, -6)
        ELSE '' END
    ELSE started_at END)";

pub const PAGE_SIZE: usize = 100;

pub fn requests(
    conn: &Connection,
    marker_id: &str,
    after: Option<(&str, &str)>,
    limit: usize,
) -> Result<Vec<TimelineRequest>, DbError> {
    let (start, end): (i64, Option<i64>) = conn.query_row(
        "SELECT m.started_ms, coalesce((
             SELECT n.started_ms FROM test_case_markers n
             WHERE n.timeline_id = m.timeline_id AND n.sequence > m.sequence ORDER BY n.sequence LIMIT 1
         ), t.finished_ms)
         FROM test_case_markers m JOIN test_timelines t ON t.id = m.timeline_id WHERE m.id = ?1",
        [marker_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional().map_err(db_error)?.ok_or_else(|| DbError::not_found("marker", marker_id))?;
    let limit = limit.clamp(1, PAGE_SIZE);
    let cursor_time = REQUEST_TIME_SQL.replace("started_at", "?3");
    let sql = format!(
        "WITH timed AS (
            SELECT id,started_at,method,host,path,status_code,duration_ms,{REQUEST_TIME_SQL} AS start_day FROM session_summaries
         )
         SELECT id,started_at,method,host,path,status_code,duration_ms FROM timed
         WHERE start_day>=julianday(?1/1000.0,'unixepoch')
           AND start_day<coalesce(julianday(?2/1000.0,'unixepoch'),1e20)
           AND (start_day,id)>(coalesce({cursor_time},0),?4)
         ORDER BY start_day,id LIMIT ?5"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_error)?;
    let (date, id) = after.unzip();
    let rows = stmt
        .query_map(
            params![start, end, date, id.unwrap_or(""), (limit + 1) as i64],
            |r| {
                Ok(TimelineRequest {
                    id: r.get(0)?,
                    started_at: r.get(1)?,
                    method: r.get(2)?,
                    host: r.get(3)?,
                    path: r.get(4)?,
                    status_code: r.get(5)?,
                    duration_ms: r.get(6)?,
                })
            },
        )
        .map_err(db_error)?;
    rows.collect::<Result<_, _>>().map_err(db_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::run_migrations(&conn).unwrap();
        create(&conn, "run", "Android US", 1000).unwrap();
        conn
    }

    fn metadata(launch: &str) -> MarkerMetadata {
        MarkerMetadata {
            case_id: Some("TP-001".into()),
            launch: Some(launch.into()),
            app: Some("com.example.app".into()),
            note: Some("first launch".into()),
        }
    }

    fn capture(conn: &Connection, id: &str, started_at: &str) {
        conn.execute(
            "INSERT INTO session_summaries(id,method,host,path,protocol,started_at,finished_at,url)
             VALUES (?1,'POST','example.test','/tracking','http',?2,'1970-01-01T00:08:00Z','https://example.test/tracking')",
            params![id, started_at],
        ).unwrap();
    }

    #[test]
    fn request_start_time_selects_a_half_open_case_window() {
        let mut conn = database();
        mark(
            &mut conn,
            "cold",
            "run",
            "Cold start",
            MarkerMetadata::default(),
            1000,
        )
        .unwrap();
        mark(
            &mut conn,
            "warm",
            "run",
            "Warm start",
            MarkerMetadata::default(),
            2000,
        )
        .unwrap();
        finish(&conn, "run", 3000).unwrap();

        capture(&conn, "before", "1970-01-01T00:00:00.999999Z");
        capture(&conn, "slow", "1970-01-01T08:00:01.999999+08:00");
        capture(&conn, "at-marker", "1970-01-01T00:00:02Z");
        capture(&conn, "at-finish", "1970-01-01T00:00:03.000+00:00");

        let ids = |marker| {
            requests(&conn, marker, None, PAGE_SIZE)
                .unwrap()
                .into_iter()
                .map(|r| r.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (ids("cold"), ids("warm")),
            (vec!["slow".to_string()], vec!["at-marker".to_string()])
        );
    }

    #[test]
    fn latest_marker_owns_requests_in_the_same_millisecond() {
        let mut conn = database();
        mark(
            &mut conn,
            "first",
            "run",
            "A",
            MarkerMetadata::default(),
            2000,
        )
        .unwrap();
        mark(
            &mut conn,
            "second",
            "run",
            "B",
            MarkerMetadata::default(),
            2000,
        )
        .unwrap();
        capture(&conn, "request", "1970-01-01T00:00:02Z");

        assert!(requests(&conn, "first", None, PAGE_SIZE)
            .unwrap()
            .is_empty());
        assert_eq!(
            requests(&conn, "second", None, PAGE_SIZE).unwrap()[0].id,
            "request"
        );
    }

    #[test]
    fn cursor_separates_equal_timestamps_across_pages() {
        let mut conn = database();
        mark(
            &mut conn,
            "m",
            "run",
            "Cold start",
            MarkerMetadata::default(),
            1000,
        )
        .unwrap();
        for i in 0..=PAGE_SIZE {
            capture(&conn, &format!("r{i:03}"), "1970-01-01T00:00:01.999999Z");
        }
        let first = requests(&conn, "m", None, PAGE_SIZE).unwrap();
        let last_visible = &first[PAGE_SIZE - 1];
        let remaining = requests(
            &conn,
            "m",
            Some((&last_visible.started_at, &last_visible.id)),
            PAGE_SIZE,
        )
        .unwrap();
        assert_eq!(
            remaining.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["r100"]
        );
    }

    #[test]
    fn retrying_after_finish_preserves_the_original_marker() {
        let mut conn = database();
        mark(&mut conn, "m", "run", "TMT", metadata("cold"), 2000).unwrap();
        finish(&conn, "run", 3000).unwrap();

        let retried = mark(&mut conn, "m", "run", "TMT", metadata("cold"), 4000).unwrap();
        assert_eq!(retried.started_ms, 2000);
        assert_eq!(retried.case_id.as_deref(), Some("TP-001"));
        assert_eq!(markers(&conn, "run").unwrap().len(), 1);
    }

    #[test]
    fn closed_timeline_rejects_new_markers() {
        let mut conn = database();
        finish(&conn, "run", 2000).unwrap();
        assert!(matches!(
            mark(
                &mut conn,
                "new",
                "run",
                "TMT",
                MarkerMetadata::default(),
                3000
            ),
            Err(DbError::Validation(_))
        ));
    }

    #[test]
    fn reusing_a_marker_id_for_another_case_fails() {
        let mut conn = database();
        mark(&mut conn, "m", "run", "A", MarkerMetadata::default(), 2000).unwrap();
        assert!(matches!(
            mark(&mut conn, "m", "run", "B", MarkerMetadata::default(), 2000),
            Err(DbError::Validation(_))
        ));
    }

    #[test]
    fn metadata_is_normalized_and_listed_with_request_counts() {
        let mut conn = database();
        let marker = mark(
            &mut conn,
            "m",
            "run",
            "TMT",
            MarkerMetadata {
                case_id: Some("  TP-001  ".into()),
                launch: Some(" cold ".into()),
                app: None,
                note: Some("".into()),
            },
            1000,
        )
        .unwrap();
        assert_eq!(marker.case_id.as_deref(), Some("TP-001"));
        assert_eq!(marker.launch.as_deref(), Some("cold"));
        assert_eq!(marker.app, None);
        assert_eq!(marker.note, None);

        capture(&conn, "before", "1970-01-01T00:00:00.500Z");
        capture(&conn, "inside", "1970-01-01T00:00:01.000Z");
        let markers = markers(&conn, "run").unwrap();
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].request_count, Some(1));
    }

    #[test]
    fn retrying_with_different_metadata_fails() {
        let mut conn = database();
        mark(&mut conn, "m", "run", "TMT", metadata("cold"), 2000).unwrap();
        assert!(matches!(
            mark(&mut conn, "m", "run", "TMT", metadata("warm"), 2000),
            Err(DbError::Validation(_))
        ));
    }

    #[test]
    fn clear_all_removes_timelines_and_markers() {
        let mut conn = database();
        mark(
            &mut conn,
            "m",
            "run",
            "TMT",
            MarkerMetadata::default(),
            2000,
        )
        .unwrap();
        clear_all(&conn).unwrap();
        assert!(list(&conn).unwrap().is_empty());
        assert!(markers(&conn, "run").unwrap().is_empty());
    }
}
