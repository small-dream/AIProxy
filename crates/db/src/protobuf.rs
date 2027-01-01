//! Persistence for imported Protobuf descriptor sets and per-session type
//! confirmations.
//!
//! Descriptor sets are global to the data directory (not workspace scoped) and
//! are deduplicated by the SHA-256 of their raw bytes. Session bindings are
//! keyed by `(session_id, part)`; they are removed automatically when either
//! the referenced session or the descriptor set is deleted (foreign keys are
//! enabled on the writable connection).

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::DbError;

/// One imported descriptor set, including the raw `FileDescriptorSet` bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DescriptorSetRow {
    pub id: String,
    pub name: String,
    pub file_name: String,
    pub sha256: String,
    pub size_bytes: usize,
    /// Raw descriptor set bytes. Deliberately never serialized: IPC summaries
    /// carry only metadata, and accidental serialization of a multi-megabyte
    /// protobuf as a JSON number array would be both huge and unusable.
    #[serde(skip_serializing)]
    pub descriptor_bytes: Vec<u8>,
    pub created_at: String,
}

/// A confirmed type binding for one session direction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionBindingRow {
    pub session_id: String,
    /// `request` or `response`.
    pub part: String,
    pub descriptor_set_id: String,
    pub descriptor_sha256: String,
    pub message_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method_name: Option<String>,
    pub confirmed_at: String,
}

const DESCRIPTOR_COLUMNS: &str =
    "id, name, file_name, sha256, size_bytes, descriptor_bytes, created_at";

const BINDING_COLUMNS: &str = "session_id, part, descriptor_set_id, descriptor_sha256, \
     message_type, service_name, method_name, confirmed_at";

fn descriptor_set_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DescriptorSetRow> {
    Ok(DescriptorSetRow {
        id: row.get(0)?,
        name: row.get(1)?,
        file_name: row.get(2)?,
        sha256: row.get(3)?,
        size_bytes: row.get::<_, i64>(4)?.max(0) as usize,
        descriptor_bytes: row.get(5)?,
        created_at: row.get(6)?,
    })
}

fn binding_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionBindingRow> {
    Ok(SessionBindingRow {
        session_id: row.get(0)?,
        part: row.get(1)?,
        descriptor_set_id: row.get(2)?,
        descriptor_sha256: row.get(3)?,
        message_type: row.get(4)?,
        service_name: row.get(5)?,
        method_name: row.get(6)?,
        confirmed_at: row.get(7)?,
    })
}

fn validate_descriptor_set(row: &DescriptorSetRow) -> Result<(), DbError> {
    if row.id.trim().is_empty() {
        return Err(DbError::Validation(
            "descriptor set id must not be empty".to_string(),
        ));
    }
    if row.name.trim().is_empty() {
        return Err(DbError::Validation(
            "descriptor set name must not be empty".to_string(),
        ));
    }
    if row.file_name.trim().is_empty() {
        return Err(DbError::Validation(
            "descriptor set file_name must not be empty".to_string(),
        ));
    }
    if row.sha256.trim().is_empty() {
        return Err(DbError::Validation(
            "descriptor set sha256 must not be empty".to_string(),
        ));
    }
    if row.created_at.trim().is_empty() {
        return Err(DbError::Validation(
            "descriptor set created_at must not be empty".to_string(),
        ));
    }
    Ok(())
}

/// List every imported descriptor set, newest first.
pub fn list_descriptor_sets(conn: &Connection) -> Result<Vec<DescriptorSetRow>, DbError> {
    let mut statement = conn
        .prepare(&format!(
            "SELECT {DESCRIPTOR_COLUMNS} FROM protobuf_descriptor_sets \
             ORDER BY created_at DESC, id DESC"
        ))
        .map_err(|error| DbError::query("prepare descriptor set list", error))?;
    let rows = statement
        .query_map([], descriptor_set_from_row)
        .map_err(|error| DbError::query("query descriptor set list", error))?;
    rows.map(|row| row.map_err(|error| DbError::query("decode descriptor set row", error)))
        .collect()
}

/// Load one descriptor set (with its raw bytes) by id.
pub fn get_descriptor_set(
    conn: &Connection,
    id: &str,
) -> Result<Option<DescriptorSetRow>, DbError> {
    conn.query_row(
        &format!("SELECT {DESCRIPTOR_COLUMNS} FROM protobuf_descriptor_sets WHERE id = ?1"),
        params![id],
        descriptor_set_from_row,
    )
    .optional()
    .map_err(|error| DbError::query("load protobuf descriptor set", error))
}

/// Load one descriptor set by the SHA-256 of its raw bytes.
pub fn get_descriptor_set_by_sha256(
    conn: &Connection,
    sha256: &str,
) -> Result<Option<DescriptorSetRow>, DbError> {
    conn.query_row(
        &format!("SELECT {DESCRIPTOR_COLUMNS} FROM protobuf_descriptor_sets WHERE sha256 = ?1"),
        params![sha256],
        descriptor_set_from_row,
    )
    .optional()
    .map_err(|error| DbError::query("load protobuf descriptor set by sha256", error))
}

/// Insert a descriptor set, deduplicating on `sha256`.
///
/// If a set with the same `sha256` already exists (regardless of the supplied
/// id/name/file name), the existing stored row is returned unchanged and
/// nothing is written. Newly inserted rows are returned as supplied.
pub fn insert_descriptor_set(
    conn: &Connection,
    row: &DescriptorSetRow,
) -> Result<DescriptorSetRow, DbError> {
    validate_descriptor_set(row)?;

    if let Some(existing) = get_descriptor_set_by_sha256(conn, &row.sha256)? {
        return Ok(existing);
    }

    let insert = conn.execute(
        "INSERT INTO protobuf_descriptor_sets
            (id, name, file_name, sha256, size_bytes, descriptor_bytes, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            row.id,
            row.name,
            row.file_name,
            row.sha256,
            row.size_bytes as i64,
            row.descriptor_bytes,
            row.created_at,
        ],
    );
    match insert {
        Ok(_) => Ok(row.clone()),
        Err(error) => {
            // A concurrent writer may have inserted the same sha256 between the
            // lookup and the INSERT. Resolve that race by returning the winner;
            // any other constraint/IO error is propagated unchanged.
            if let Some(existing) = get_descriptor_set_by_sha256(conn, &row.sha256)? {
                return Ok(existing);
            }
            Err(DbError::query("insert protobuf descriptor set", error))
        }
    }
}

/// Delete one descriptor set. Session bindings referencing it are removed by
/// the `ON DELETE CASCADE` foreign key. Returns whether a row was deleted.
pub fn delete_descriptor_set(conn: &Connection, id: &str) -> Result<bool, DbError> {
    let deleted = conn
        .execute(
            "DELETE FROM protobuf_descriptor_sets WHERE id = ?1",
            params![id],
        )
        .map_err(|error| DbError::query("delete protobuf descriptor set", error))?;
    Ok(deleted > 0)
}

/// List the confirmed type bindings of one session (request before response).
pub fn list_session_bindings(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionBindingRow>, DbError> {
    let mut statement = conn
        .prepare(&format!(
            "SELECT {BINDING_COLUMNS} FROM protobuf_session_bindings \
             WHERE session_id = ?1 ORDER BY part ASC"
        ))
        .map_err(|error| DbError::query("prepare session binding list", error))?;
    let rows = statement
        .query_map(params![session_id], binding_from_row)
        .map_err(|error| DbError::query("query session binding list", error))?;
    rows.map(|row| row.map_err(|error| DbError::query("decode session binding row", error)))
        .collect()
}

/// List every confirmed binding in the database, ordered by session and part.
pub fn list_all_session_bindings(conn: &Connection) -> Result<Vec<SessionBindingRow>, DbError> {
    let mut statement = conn
        .prepare(&format!(
            "SELECT {BINDING_COLUMNS} FROM protobuf_session_bindings \
             ORDER BY session_id ASC, part ASC"
        ))
        .map_err(|error| DbError::query("prepare all session bindings", error))?;
    let rows = statement
        .query_map([], binding_from_row)
        .map_err(|error| DbError::query("query all session bindings", error))?;
    rows.map(|row| row.map_err(|error| DbError::query("decode session binding row", error)))
        .collect()
}

/// Load the binding for one `(session_id, part)` pair.
pub fn get_session_binding(
    conn: &Connection,
    session_id: &str,
    part: &str,
) -> Result<Option<SessionBindingRow>, DbError> {
    conn.query_row(
        &format!(
            "SELECT {BINDING_COLUMNS} FROM protobuf_session_bindings \
             WHERE session_id = ?1 AND part = ?2"
        ),
        params![session_id, part],
        binding_from_row,
    )
    .optional()
    .map_err(|error| DbError::query("load protobuf session binding", error))
}

fn validate_part(part: &str) -> Result<(), DbError> {
    match part {
        "request" | "response" => Ok(()),
        other => Err(DbError::Validation(format!(
            "invalid protobuf session binding part '{other}': expected 'request' or 'response'"
        ))),
    }
}

/// Insert or replace the confirmation for one `(session_id, part)` pair.
///
/// The session and descriptor set must both exist; a missing parent surfaces
/// as a foreign-key `DbError::QueryFailed` rather than an orphaned binding.
pub fn upsert_session_binding(
    conn: &Connection,
    binding: &SessionBindingRow,
) -> Result<SessionBindingRow, DbError> {
    validate_part(&binding.part)?;
    if binding.session_id.trim().is_empty() {
        return Err(DbError::Validation(
            "protobuf session binding session_id must not be empty".to_string(),
        ));
    }
    if binding.descriptor_set_id.trim().is_empty() {
        return Err(DbError::Validation(
            "protobuf session binding descriptor_set_id must not be empty".to_string(),
        ));
    }
    if binding.descriptor_sha256.trim().is_empty() {
        return Err(DbError::Validation(
            "protobuf session binding descriptor_sha256 must not be empty".to_string(),
        ));
    }
    if binding.message_type.trim().is_empty() {
        return Err(DbError::Validation(
            "protobuf session binding message_type must not be empty".to_string(),
        ));
    }
    if binding.confirmed_at.trim().is_empty() {
        return Err(DbError::Validation(
            "protobuf session binding confirmed_at must not be empty".to_string(),
        ));
    }

    conn.execute(
        "INSERT INTO protobuf_session_bindings
            (session_id, part, descriptor_set_id, descriptor_sha256,
             message_type, service_name, method_name, confirmed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(session_id, part) DO UPDATE SET
             descriptor_set_id=excluded.descriptor_set_id,
             descriptor_sha256=excluded.descriptor_sha256,
             message_type=excluded.message_type,
             service_name=excluded.service_name,
             method_name=excluded.method_name,
             confirmed_at=excluded.confirmed_at",
        params![
            binding.session_id,
            binding.part,
            binding.descriptor_set_id,
            binding.descriptor_sha256,
            binding.message_type,
            binding.service_name,
            binding.method_name,
            binding.confirmed_at,
        ],
    )
    .map_err(|error| DbError::query("upsert protobuf session binding", error))?;

    get_session_binding(conn, &binding.session_id, &binding.part)?
        .ok_or_else(|| DbError::not_found("protobuf session binding", &binding.session_id))
}

/// Remove one session direction's confirmation. Returns whether a row existed.
pub fn delete_session_binding(
    conn: &Connection,
    session_id: &str,
    part: &str,
) -> Result<bool, DbError> {
    validate_part(part)?;
    let deleted = conn
        .execute(
            "DELETE FROM protobuf_session_bindings WHERE session_id = ?1 AND part = ?2",
            params![session_id, part],
        )
        .map_err(|error| DbError::query("delete protobuf session binding", error))?;
    Ok(deleted > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{
        delete_sessions_by_ids, load_session_detail, upsert_session, SessionDetailRow,
        SessionSummaryRow,
    };

    fn test_conn() -> Connection {
        crate::connection::open_in_memory().expect("open in-memory database")
    }

    fn descriptor(id: &str, sha: &str, bytes: &[u8]) -> DescriptorSetRow {
        DescriptorSetRow {
            id: id.to_string(),
            name: "sample descriptors".to_string(),
            file_name: "sample.pb".to_string(),
            sha256: sha.to_string(),
            size_bytes: bytes.len(),
            descriptor_bytes: bytes.to_vec(),
            created_at: "2026-12-20T10:00:00Z".to_string(),
        }
    }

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
            started_at: "2026-12-20T10:00:00Z".to_string(),
            finished_at: "2026-12-20T10:00:01Z".to_string(),
            duration_ms: 100,
            size_bytes: 128,
            status_code: 200,
            url: "https://grpc.example.com/test.Sample/Unary".to_string(),
            response_mime_type: Some("application/grpc".to_string()),
            failure_origin: None,
            failure_kind: None,
            failure_message: None,
        }
    }

    fn detail(summary_id: &str) -> SessionDetailRow {
        SessionDetailRow {
            id: format!("{summary_id}-detail"),
            session_summary_id: summary_id.to_string(),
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
            failure_message: None,
            request_body_state: Some("empty".to_string()),
            response_body_state: Some("present".to_string()),
        }
    }

    fn binding(
        session_id: &str,
        part: &str,
        descriptor_set_id: &str,
        message_type: &str,
    ) -> SessionBindingRow {
        SessionBindingRow {
            session_id: session_id.to_string(),
            part: part.to_string(),
            descriptor_set_id: descriptor_set_id.to_string(),
            descriptor_sha256: "sha-a".to_string(),
            message_type: message_type.to_string(),
            service_name: Some("test.Sample".to_string()),
            method_name: Some("Unary".to_string()),
            confirmed_at: "2026-12-20T10:00:02Z".to_string(),
        }
    }

    #[test]
    fn fresh_database_has_protobuf_schema() {
        let conn = test_conn();
        let capabilities = crate::connection::inspect_schema(&conn).unwrap();
        assert!(capabilities.protobuf_descriptors);
    }

    #[test]
    fn descriptor_set_crud_round_trips_raw_bytes() {
        let conn = test_conn();
        let bytes = vec![0x0a, 0x02, 0x08, 0x01, 0xff];
        let row = descriptor("descriptor-a", "sha-a", &bytes);

        let inserted = insert_descriptor_set(&conn, &row).unwrap();
        assert_eq!(inserted, row);

        let loaded = get_descriptor_set(&conn, "descriptor-a").unwrap().unwrap();
        assert_eq!(loaded, row);
        assert_eq!(loaded.descriptor_bytes, bytes);
        assert_eq!(loaded.size_bytes, bytes.len());

        let listed = list_descriptor_sets(&conn).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], row);
    }

    #[test]
    fn insert_descriptor_set_deduplicates_by_sha256() {
        let conn = test_conn();
        let first = descriptor("descriptor-a", "sha-shared", b"first bytes");
        let stored_first = insert_descriptor_set(&conn, &first).unwrap();
        assert_eq!(stored_first.id, "descriptor-a");

        let duplicate = DescriptorSetRow {
            id: "descriptor-b".to_string(),
            name: "another name".to_string(),
            file_name: "another.pb".to_string(),
            sha256: "sha-shared".to_string(),
            size_bytes: 11,
            descriptor_bytes: b"other bytes".to_vec(),
            created_at: "2026-12-20T11:00:00Z".to_string(),
        };
        let stored_duplicate = insert_descriptor_set(&conn, &duplicate).unwrap();
        assert_eq!(
            stored_duplicate, first,
            "a duplicate sha256 must return the already stored record"
        );
        assert_eq!(list_descriptor_sets(&conn).unwrap().len(), 1);
        assert!(get_descriptor_set(&conn, "descriptor-b").unwrap().is_none());

        let by_sha = get_descriptor_set_by_sha256(&conn, "sha-shared")
            .unwrap()
            .unwrap();
        assert_eq!(by_sha.id, "descriptor-a");
    }

    #[test]
    fn descriptor_set_validation_rejects_empty_identity_fields() {
        let conn = test_conn();
        let mut row = descriptor("descriptor-a", "sha-a", b"bytes");
        row.sha256 = "  ".to_string();
        assert!(matches!(
            insert_descriptor_set(&conn, &row),
            Err(DbError::Validation(_))
        ));
        assert!(list_descriptor_sets(&conn).unwrap().is_empty());
    }

    #[test]
    fn deleting_descriptor_set_cascades_session_bindings() {
        let conn = test_conn();
        let set = insert_descriptor_set(&conn, &descriptor("set-1", "sha-a", b"bytes")).unwrap();
        upsert_session(&conn, &summary("session-1"), &detail("session-1")).unwrap();

        let request = binding("session-1", "request", &set.id, "test.Request");
        let response = binding("session-1", "response", &set.id, "test.Response");
        upsert_session_binding(&conn, &request).unwrap();
        upsert_session_binding(&conn, &response).unwrap();
        assert_eq!(list_session_bindings(&conn, "session-1").unwrap().len(), 2);

        assert!(delete_descriptor_set(&conn, &set.id).unwrap());
        assert!(
            list_session_bindings(&conn, "session-1")
                .unwrap()
                .is_empty(),
            "bindings must cascade when their descriptor set is deleted"
        );
        assert!(get_descriptor_set(&conn, &set.id).unwrap().is_none());
        assert!(!delete_descriptor_set(&conn, &set.id).unwrap());
    }

    #[test]
    fn deleting_session_cascades_session_bindings() {
        let conn = test_conn();
        let set = insert_descriptor_set(&conn, &descriptor("set-1", "sha-a", b"bytes")).unwrap();
        upsert_session(&conn, &summary("session-1"), &detail("session-1")).unwrap();
        upsert_session(&conn, &summary("session-2"), &detail("session-2")).unwrap();
        upsert_session_binding(
            &conn,
            &binding("session-1", "request", &set.id, "test.Request"),
        )
        .unwrap();
        upsert_session_binding(
            &conn,
            &binding("session-2", "response", &set.id, "test.Response"),
        )
        .unwrap();

        let deleted = delete_sessions_by_ids(&conn, &["session-1".to_string()]).unwrap();
        assert_eq!(deleted, 1);
        assert!(list_session_bindings(&conn, "session-1")
            .unwrap()
            .is_empty());
        assert_eq!(list_session_bindings(&conn, "session-2").unwrap().len(), 1);
        assert_eq!(list_all_session_bindings(&conn).unwrap().len(), 1);

        crate::sessions::clear_all_sessions(&conn).unwrap();
        assert!(list_all_session_bindings(&conn).unwrap().is_empty());
        assert!(
            get_descriptor_set(&conn, &set.id).unwrap().is_some(),
            "clearing sessions must not delete descriptor sets"
        );
    }

    #[test]
    fn session_binding_upsert_get_list_delete_round_trip() {
        let conn = test_conn();
        let set = insert_descriptor_set(&conn, &descriptor("set-1", "sha-a", b"bytes")).unwrap();
        upsert_session(&conn, &summary("session-1"), &detail("session-1")).unwrap();

        let mut request = binding("session-1", "request", &set.id, "test.Request");
        let stored = upsert_session_binding(&conn, &request).unwrap();
        assert_eq!(stored, request);

        let response = binding("session-1", "response", &set.id, "test.Response");
        upsert_session_binding(&conn, &response).unwrap();

        let listed = list_session_bindings(&conn, "session-1").unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|row| row.part.as_str())
                .collect::<Vec<_>>(),
            vec!["request", "response"]
        );
        assert_eq!(
            get_session_binding(&conn, "session-1", "response")
                .unwrap()
                .unwrap(),
            response
        );
        assert!(get_session_binding(&conn, "session-1", "missing")
            .unwrap()
            .is_none());
        assert!(list_session_bindings(&conn, "session-missing")
            .unwrap()
            .is_empty());

        // Re-confirming the same direction replaces the row instead of adding one.
        request.message_type = "test.RequestV2".to_string();
        request.descriptor_sha256 = "sha-updated".to_string();
        request.service_name = None;
        request.method_name = None;
        request.confirmed_at = "2026-12-20T12:00:00Z".to_string();
        let updated = upsert_session_binding(&conn, &request).unwrap();
        assert_eq!(updated, request);
        let after_update = list_session_bindings(&conn, "session-1").unwrap();
        assert_eq!(after_update.len(), 2);
        assert_eq!(after_update[0], request);

        assert!(delete_session_binding(&conn, "session-1", "request").unwrap());
        assert!(!delete_session_binding(&conn, "session-1", "request").unwrap());
        assert_eq!(list_session_bindings(&conn, "session-1").unwrap().len(), 1);
    }

    #[test]
    fn session_binding_rejects_invalid_part_and_missing_parents() {
        let conn = test_conn();
        let set = insert_descriptor_set(&conn, &descriptor("set-1", "sha-a", b"bytes")).unwrap();
        upsert_session(&conn, &summary("session-1"), &detail("session-1")).unwrap();

        let invalid = binding("session-1", "both", &set.id, "test.Request");
        assert!(matches!(
            upsert_session_binding(&conn, &invalid),
            Err(DbError::Validation(_))
        ));

        let missing_session = binding("session-missing", "request", &set.id, "test.Request");
        assert!(upsert_session_binding(&conn, &missing_session).is_err());
        let missing_descriptor = binding("session-1", "request", "set-missing", "test.Request");
        assert!(upsert_session_binding(&conn, &missing_descriptor).is_err());
        assert!(list_session_bindings(&conn, "session-1")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn legacy_read_only_database_reports_protobuf_capability_false() {
        use crate::connection::{inspect_schema, open_read_only_database};

        let path = std::env::temp_dir().join(format!(
            "aiproxy_protobuf_legacy_{}.db",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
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
                );
                CREATE TABLE session_details (
                    id TEXT NOT NULL PRIMARY KEY,
                    session_summary_id TEXT NOT NULL,
                    request_headers TEXT NOT NULL DEFAULT '[]',
                    response_headers TEXT NOT NULL DEFAULT '[]',
                    request_body_ref TEXT,
                    response_body_ref TEXT
                );",
            )
            .unwrap();
        }

        let readonly = open_read_only_database(&path).unwrap();
        let capabilities = inspect_schema(&readonly).unwrap();
        assert!(capabilities.core_sessions);
        assert!(
            !capabilities.protobuf_descriptors,
            "a database without the protobuf tables must report the capability as unavailable"
        );
        drop(readonly);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn legacy_database_gains_protobuf_schema_when_migrated() {
        // Simulate the schema just before protobuf support: session tables
        // exist without the body-state columns or the protobuf tables.
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::schema::run_migrations(&conn).unwrap();
        conn.execute_batch(
            "DROP TABLE protobuf_session_bindings;
             DROP TABLE protobuf_descriptor_sets;
             ALTER TABLE session_details DROP COLUMN request_body_state;
             ALTER TABLE session_details DROP COLUMN response_body_state;",
        )
        .unwrap();
        assert!(
            !crate::connection::inspect_schema(&conn)
                .unwrap()
                .protobuf_descriptors
        );

        // The legacy schema is unversioned, so reset the marker to make the
        // writable migration path replay the baseline steps.
        conn.pragma_update(None, "user_version", 0).unwrap();
        crate::schema::run_migrations(&conn).unwrap();
        assert_eq!(
            crate::schema::read_user_version(&conn).unwrap(),
            crate::schema::CURRENT_SCHEMA_VERSION
        );
        assert!(
            crate::connection::inspect_schema(&conn)
                .unwrap()
                .protobuf_descriptors
        );

        // Existing rows remain readable and the new tables are usable.
        upsert_session(&conn, &summary("session-legacy"), &detail("session-legacy")).unwrap();
        let loaded = load_session_detail(&conn, "session-legacy")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.request_body_state.as_deref(), Some("empty"));
        assert_eq!(loaded.response_body_state.as_deref(), Some("present"));
        let set = insert_descriptor_set(&conn, &descriptor("set-1", "sha-a", b"bytes")).unwrap();
        upsert_session_binding(
            &conn,
            &binding("session-legacy", "request", &set.id, "test.Request"),
        )
        .unwrap();
    }
}
