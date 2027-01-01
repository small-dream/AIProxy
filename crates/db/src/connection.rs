use rusqlite::{Connection, OpenFlags};

use crate::DbError;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

const DB_DIR_NAME: &str = "aiproxy";
const DB_FILE_NAME: &str = "aiproxy.db";

pub const DATA_DIR_LOCK_FILE: &str = "desktop-instance.lock";
const HEADLESS_MARKER: &str = ".aiproxy-headless";

pub fn is_headless_dir(directory: &Path) -> bool {
    directory.join(HEADLESS_MARKER).is_file()
}

/// Mark a new directory while the caller holds its ownership lock.
pub fn mark_headless_dir(directory: &Path, _owner: &DataDirOwner) -> io::Result<()> {
    if is_headless_dir(directory) {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        if entry?.file_name() != DATA_DIR_LOCK_FILE {
            return Err(io::Error::other(
                "headless capture needs a new data directory",
            ));
        }
    }
    File::options()
        .write(true)
        .create_new(true)
        .open(directory.join(HEADLESS_MARKER))?;
    Ok(())
}

/// Keep the lock file across exits. Removing its name would allow a second inode to be locked.
pub struct DataDirOwner {
    _lock: File,
}

impl DataDirOwner {
    pub fn claim(directory: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(directory)?;
        let mut options = File::options();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(directory.join(DATA_DIR_LOCK_FILE))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _lock: file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

/// Resolve the database directory under the platform app data directory.
pub fn resolve_db_dir() -> Result<PathBuf, DbError> {
    let base = dirs::data_dir().ok_or_else(|| {
        DbError::Connection("failed to resolve platform data directory".to_string())
    })?;
    Ok(base.join(DB_DIR_NAME))
}

/// Resolve the default SQLite database file path.
pub fn resolve_db_path() -> Result<PathBuf, DbError> {
    Ok(resolve_db_dir()?.join(DB_FILE_NAME))
}

/// Open an existing SQLite database without creating files or running
/// migrations. This is the entry point for read-only adapters such as MCP.
pub fn open_read_only_database(db_path: &Path) -> Result<Connection, DbError> {
    if !db_path.is_file() {
        return Err(DbError::Connection(format!(
            "database does not exist at {}",
            db_path.display()
        )));
    }

    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(
        |error| {
            DbError::Connection(format!(
                "failed to open read-only database at {}: {error}",
                db_path.display()
            ))
        },
    )?;

    conn.execute_batch("PRAGMA busy_timeout=5000; PRAGMA query_only=ON;")
        .map_err(|error| DbError::query("configure read-only connection", error))?;

    Ok(conn)
}

/// Tables and columns required by optional read-only features.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaCapabilities {
    pub core_sessions: bool,
    pub session_details: bool,
    pub body_references: bool,
    pub websocket_messages: bool,
    pub rule_traces: bool,
    pub workspaces: bool,
    pub session_failures: bool,
    pub session_completions: bool,
    pub test_timelines: bool,
    /// Standalone capture runs and their immutable session attribution.
    pub capture_runs: bool,
    /// Protobuf descriptor sets and confirmed session bindings. Databases
    /// created before protobuf support report this as false until a writable
    /// launch runs the additive migration.
    pub protobuf_descriptors: bool,
}

/// Version information reported by read-only schema inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaVersionInfo {
    /// `PRAGMA user_version`; 0 means an unversioned legacy database.
    pub database_version: u32,
    /// Highest schema version understood by this build.
    pub supported_version: u32,
    /// True when a newer AIProxy build wrote the database.
    pub is_newer: bool,
}

/// Read the database schema version without mutating the database.
///
/// Read-only adapters keep working against a newer database and report the
/// marker; only writable opens reject a future version.
pub fn inspect_schema_version(conn: &Connection) -> Result<SchemaVersionInfo, DbError> {
    let database_version = crate::schema::read_user_version(conn)?;
    let supported_version = crate::schema::CURRENT_SCHEMA_VERSION;
    Ok(SchemaVersionInfo {
        database_version,
        supported_version,
        is_newer: database_version > supported_version,
    })
}

/// Inspect the database schema without mutating it.
pub fn inspect_schema(conn: &Connection) -> Result<SchemaCapabilities, DbError> {
    let core_sessions = table_has_columns(
        conn,
        "session_summaries",
        &[
            "id",
            "method",
            "host",
            "path",
            "protocol",
            "started_at",
            "duration_ms",
            "status_code",
            "url",
        ],
    )? && table_has_columns(
        conn,
        "session_details",
        &[
            "session_summary_id",
            "request_headers",
            "response_headers",
            "request_body_ref",
            "response_body_ref",
        ],
    )?;

    let body_references = core_sessions
        && table_has_columns(
            conn,
            "session_details",
            &["request_body_ref", "response_body_ref"],
        )?;
    // Columns read by `load_session_detail`; older databases migrate them on
    // the next desktop launch, so MCP reports them separately from the core
    // session tables instead of failing every tool.
    let session_details = core_sessions
        && table_has_columns(
            conn,
            "session_details",
            &[
                "query_params",
                "cookies",
                "raw_request",
                "raw_response",
                "client_address",
                "server_ip",
                "tls_cipher_suite",
                "tls_protocol",
                "timing",
                "trailers",
                "h2_stream_id",
                "via_upstream_proxy",
            ],
        )?;
    let websocket_messages = table_has_columns(
        conn,
        "ws_messages",
        &[
            "id",
            "session_id",
            "direction",
            "timestamp",
            "opcode",
            "payload_text",
            "payload_size",
            "fin",
            "truncated",
        ],
    )?;
    let rule_traces = table_exists(conn, "rewrite_runs")?
        && table_exists(conn, "map_runs")?
        && table_exists(conn, "script_runs")?
        && table_exists(conn, "throttle_runs")?;
    let workspaces = table_has_columns(
        conn,
        "workspaces",
        &[
            "id",
            "name",
            "proxy_port",
            "ssl_enabled",
            "http2_enabled",
            "system_proxy_enabled",
            "verify_upstream_tls",
            "tls_verify_hosts",
            "ssl_blind_hosts",
            "upstream_proxy",
            "ssl_proxying",
            "storage_path",
            "created_at",
            "updated_at",
        ],
    )?;

    let session_failures = table_has_columns(
        conn,
        "session_summaries",
        &["failure_origin", "failure_kind"],
    )? && table_has_columns(conn, "session_details", &["failure_message"])?;

    let test_timelines = table_has_columns(
        conn,
        "test_timelines",
        &["id", "name", "created_ms", "finished_ms"],
    )? && table_has_columns(
        conn,
        "test_case_markers",
        &[
            "id",
            "timeline_id",
            "case_name",
            "started_ms",
            "case_id",
            "launch",
            "app",
            "note",
        ],
    )?;

    let protobuf_descriptors = table_has_columns(
        conn,
        "protobuf_descriptor_sets",
        &[
            "id",
            "name",
            "file_name",
            "sha256",
            "size_bytes",
            "descriptor_bytes",
            "created_at",
        ],
    )? && table_has_columns(
        conn,
        "protobuf_session_bindings",
        &[
            "session_id",
            "part",
            "descriptor_set_id",
            "descriptor_sha256",
            "message_type",
            "service_name",
            "method_name",
            "confirmed_at",
        ],
    )?;

    let capture_runs =
        table_has_columns(
            conn,
            "capture_runs",
            &[
                "id",
                "status",
                "started_at",
                "ready_at",
                "ended_at",
                "proxy_url",
                "stop_reason",
            ],
        )? && table_has_columns(conn, "capture_run_sessions", &["session_id", "run_id"])?;

    Ok(SchemaCapabilities {
        core_sessions,
        session_details,
        body_references,
        websocket_messages,
        rule_traces,
        workspaces,
        session_failures,
        session_completions: crate::session_completion::completion_schema_available(conn)?,
        test_timelines,
        capture_runs,
        protobuf_descriptors,
    })
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, DbError> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get::<_, i64>(0),
    )
    .map(|value| value != 0)
    .map_err(|error| DbError::query("inspect database table", error))
}

pub(crate) fn table_has_columns(
    conn: &Connection,
    table: &str,
    required_columns: &[&str],
) -> Result<bool, DbError> {
    if !table_exists(conn, table)? {
        return Ok(false);
    }

    let mut statement = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|error| DbError::query("prepare table info", error))?;
    let columns: Result<Vec<String>, DbError> = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|error| DbError::query("query table info", error))?
        .map(|row| row.map_err(|error| DbError::query("decode table info", error)))
        .collect();
    let columns = columns?;

    Ok(required_columns
        .iter()
        .all(|required| columns.iter().any(|column| column == required)))
}

/// Open (or create) the SQLite database, enable WAL mode and foreign keys,
/// and run pending migrations.
pub fn open_database() -> Result<Connection, DbError> {
    open_database_in(&resolve_db_dir()?)
}

/// Open and migrate the writable database in an explicit data directory.
pub fn open_database_in(db_dir: &Path) -> Result<Connection, DbError> {
    std::fs::create_dir_all(db_dir).map_err(DbError::Io)?;
    let db_path = db_dir.join(DB_FILE_NAME);
    let conn = Connection::open(&db_path).map_err(|e| {
        DbError::Connection(format!(
            "failed to open database at {}: {e}",
            db_path.display()
        ))
    })?;

    // Wait up to 5s for a write lock instead of failing immediately with
    // SQLITE_BUSY. Single-process today (one Mutex-guarded connection), but this
    // defends against multi-process access (two app instances) and any future
    // connection pool (L22).
    conn.execute_batch("PRAGMA busy_timeout=5000;")
        .map_err(|e| DbError::query("failed to set busy_timeout", e))?;

    // Refuse a database written by a newer build before setting WAL or running
    // any DDL, so an older build never mutates a future schema.
    crate::schema::ensure_supported_schema_version(&conn, crate::schema::CURRENT_SCHEMA_VERSION)?;

    conn.execute_batch("PRAGMA journal_mode=WAL;")
        .map_err(|e| DbError::query("failed to enable WAL mode", e))?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(|e| DbError::query("failed to enable foreign keys", e))?;

    crate::schema::run_migrations(&conn)?;

    Ok(conn)
}

/// Open an in-memory database for testing, with migrations applied.
pub fn open_in_memory() -> Result<Connection, DbError> {
    let conn = Connection::open_in_memory()
        .map_err(|e| DbError::query("failed to open in-memory database", e))?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(|e| DbError::query("failed to enable foreign keys", e))?;
    crate::schema::run_migrations(&conn)?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("aiproxy_connection_{name}_{unique}.db"))
    }

    #[test]
    fn read_only_open_does_not_create_missing_database() {
        let path = temp_path("missing");
        let error = open_read_only_database(&path).unwrap_err();
        assert!(matches!(error, DbError::Connection(_)));
        assert!(!path.exists());
    }

    #[test]
    fn read_only_open_detects_schema_and_rejects_writes() {
        let path = temp_path("readonly");
        let connection = Connection::open(&path).unwrap();
        crate::schema::run_migrations(&connection).unwrap();
        drop(connection);

        let readonly = open_read_only_database(&path).unwrap();
        let capabilities = inspect_schema(&readonly).unwrap();
        let version = inspect_schema_version(&readonly).unwrap();
        assert!(capabilities.core_sessions);
        assert_eq!(
            version.database_version,
            crate::schema::CURRENT_SCHEMA_VERSION
        );
        assert_eq!(
            version.supported_version,
            crate::schema::CURRENT_SCHEMA_VERSION
        );
        assert!(!version.is_newer);
        assert!(capabilities.session_details);
        assert!(capabilities.websocket_messages);
        assert!(capabilities.workspaces);
        assert!(inspect_schema(&readonly).unwrap().body_references);
        assert!(readonly
            .execute("DELETE FROM session_summaries", [])
            .is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn future_schema_is_rejected_for_writes_but_reported_by_read_only_inspection() {
        let directory = std::env::temp_dir().join(format!(
            "aiproxy_connection_future_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let db_path = directory.join(DB_FILE_NAME);
        let future = crate::schema::CURRENT_SCHEMA_VERSION + 1;
        {
            let connection = Connection::open(&db_path).unwrap();
            crate::schema::run_migrations(&connection).unwrap();
            connection
                .pragma_update(None, "user_version", i64::from(future))
                .unwrap();
        }

        let error = open_database_in(&directory).unwrap_err();
        assert!(
            matches!(
                error,
                DbError::SchemaTooNew { found, supported }
                    if found == future && supported == crate::schema::CURRENT_SCHEMA_VERSION
            ),
            "expected SchemaTooNew, got: {error}"
        );
        let raw = Connection::open(&db_path).unwrap();
        let journal_mode: String = raw
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            journal_mode.to_ascii_lowercase(),
            "delete",
            "a rejected writable open must not switch the future database to WAL"
        );
        drop(raw);

        let readonly = open_read_only_database(&db_path).unwrap();
        let capabilities = inspect_schema(&readonly).unwrap();
        let version = inspect_schema_version(&readonly).unwrap();
        assert_eq!(version.database_version, future);
        assert_eq!(
            version.supported_version,
            crate::schema::CURRENT_SCHEMA_VERSION
        );
        assert!(version.is_newer);
        assert!(capabilities.core_sessions);
        assert_eq!(
            crate::schema::read_user_version(&readonly).unwrap(),
            future,
            "rejecting a writable open must not lower or rewrite user_version"
        );
        drop(readonly);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn read_only_inspection_reports_an_unversioned_legacy_schema() {
        let path = temp_path("legacy_readonly");
        {
            let connection = Connection::open(&path).unwrap();
            crate::schema::run_migrations(&connection).unwrap();
            connection.pragma_update(None, "user_version", 0).unwrap();
        }

        let readonly = open_read_only_database(&path).unwrap();
        let version = inspect_schema_version(&readonly).unwrap();
        assert_eq!(version.database_version, 0);
        assert_eq!(
            version.supported_version,
            crate::schema::CURRENT_SCHEMA_VERSION
        );
        assert!(!version.is_newer);
        assert!(
            inspect_schema(&readonly).unwrap().core_sessions,
            "read-only capability probing must keep working on a version-0 database"
        );
        drop(readonly);
        let _ = std::fs::remove_file(path);
    }
}
