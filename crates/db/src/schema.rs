use rusqlite::Connection;

use crate::DbError;

const CREATE_TABLES: &str = "
CREATE TABLE IF NOT EXISTS workspaces (
    id                   TEXT NOT NULL PRIMARY KEY,
    name                 TEXT NOT NULL,
    proxy_port           INTEGER NOT NULL DEFAULT 8888,
    ssl_enabled          INTEGER NOT NULL DEFAULT 0,
    system_proxy_enabled INTEGER NOT NULL DEFAULT 0,
    storage_path         TEXT NOT NULL DEFAULT '',
    created_at           TEXT NOT NULL,
    updated_at           TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS rewrite_rules (
    id                TEXT NOT NULL PRIMARY KEY,
    workspace_id      TEXT NOT NULL,
    name              TEXT NOT NULL,
    note              TEXT,
    enabled           INTEGER NOT NULL DEFAULT 1,
    priority          INTEGER NOT NULL DEFAULT 0,
    match_methods     TEXT NOT NULL DEFAULT '[]',
    match_stage       TEXT NOT NULL DEFAULT '',
    match_url_pattern TEXT NOT NULL DEFAULT '',
    rewrite_type      TEXT NOT NULL,
    payload           TEXT NOT NULL DEFAULT '{}',
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id)
);
CREATE INDEX IF NOT EXISTS idx_rewrite_rules_workspace ON rewrite_rules(workspace_id);

CREATE TABLE IF NOT EXISTS map_rules (
    id              TEXT NOT NULL PRIMARY KEY,
    workspace_id    TEXT NOT NULL,
    mode            TEXT NOT NULL,
    name            TEXT NOT NULL,
    note            TEXT,
    enabled         INTEGER NOT NULL DEFAULT 1,
    preserve_path   INTEGER NOT NULL DEFAULT 0,
    preserve_query  INTEGER NOT NULL DEFAULT 0,
    priority        INTEGER NOT NULL DEFAULT 0,
    source_pattern  TEXT NOT NULL,
    target_value    TEXT NOT NULL,
    match_type      TEXT NOT NULL DEFAULT 'contains',
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id)
);
CREATE INDEX IF NOT EXISTS idx_map_rules_workspace ON map_rules(workspace_id);

CREATE TABLE IF NOT EXISTS throttle_profiles (
    id                TEXT NOT NULL PRIMARY KEY,
    workspace_id      TEXT NOT NULL,
    name              TEXT NOT NULL,
    note              TEXT,
    enabled           INTEGER NOT NULL DEFAULT 0,
    preset            INTEGER NOT NULL DEFAULT 0,
    latency_ms        INTEGER NOT NULL DEFAULT 0,
    upload_kbps       INTEGER NOT NULL DEFAULT 0,
    download_kbps     INTEGER NOT NULL DEFAULT 0,
    packet_loss_ratio REAL NOT NULL DEFAULT 0.0,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id)
);
CREATE INDEX IF NOT EXISTS idx_throttle_profiles_workspace ON throttle_profiles(workspace_id);

CREATE TABLE IF NOT EXISTS throttle_rules (
    id                TEXT NOT NULL PRIMARY KEY,
    workspace_id      TEXT NOT NULL,
    name              TEXT NOT NULL,
    note              TEXT,
    enabled           INTEGER NOT NULL DEFAULT 1,
    priority          INTEGER NOT NULL DEFAULT 0,
    profile_id        TEXT NOT NULL,
    url_pattern       TEXT NOT NULL DEFAULT '*',
    methods           TEXT NOT NULL DEFAULT '[]',
    stage             TEXT NOT NULL DEFAULT 'both',
    match_type        TEXT NOT NULL DEFAULT 'contains',
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id),
    FOREIGN KEY (profile_id) REFERENCES throttle_profiles(id)
);
CREATE INDEX IF NOT EXISTS idx_throttle_rules_workspace ON throttle_rules(workspace_id);
CREATE INDEX IF NOT EXISTS idx_throttle_rules_profile ON throttle_rules(profile_id);

CREATE TABLE IF NOT EXISTS throttle_runs (
    id                TEXT NOT NULL PRIMARY KEY,
    session_id        TEXT NOT NULL,
    workspace_id      TEXT NOT NULL,
    profile_id        TEXT NOT NULL,
    profile_name      TEXT NOT NULL,
    rule_id           TEXT,
    rule_name         TEXT,
    stage             TEXT NOT NULL,
    outcome           TEXT NOT NULL,
    delay_ms          INTEGER NOT NULL DEFAULT 0,
    latency_ms        INTEGER NOT NULL DEFAULT 0,
    transfer_delay_ms INTEGER NOT NULL DEFAULT 0,
    body_bytes        INTEGER NOT NULL DEFAULT 0,
    message           TEXT,
    sequence          INTEGER NOT NULL DEFAULT 0,
    created_at        TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_throttle_runs_session ON throttle_runs(session_id);
CREATE INDEX IF NOT EXISTS idx_throttle_runs_workspace ON throttle_runs(workspace_id);

CREATE TABLE IF NOT EXISTS breakpoint_rules (
    id          TEXT NOT NULL PRIMARY KEY,
    enabled     INTEGER NOT NULL DEFAULT 1,
    url_pattern TEXT NOT NULL DEFAULT '',
    methods     TEXT NOT NULL DEFAULT '[]',
    stage       TEXT NOT NULL DEFAULT 'Request'
);

CREATE TABLE IF NOT EXISTS session_summaries (
    id                TEXT NOT NULL PRIMARY KEY,
    method            TEXT NOT NULL,
    host              TEXT NOT NULL,
    path              TEXT NOT NULL,
    protocol          TEXT NOT NULL,
    scheme            TEXT NOT NULL DEFAULT 'http',
    http_version      TEXT NOT NULL DEFAULT '1.1',
    transport_protocol TEXT NOT NULL DEFAULT 'tcp',
    application_protocol TEXT NOT NULL DEFAULT 'http',
    started_at        TEXT NOT NULL,
    finished_at       TEXT NOT NULL,
    duration_ms       INTEGER NOT NULL DEFAULT 0,
    size_bytes        INTEGER NOT NULL DEFAULT 0,
    status_code       INTEGER NOT NULL DEFAULT 0,
    url               TEXT NOT NULL,
    response_mime_type TEXT,
    failure_origin    TEXT,
    failure_kind      TEXT
);
CREATE INDEX IF NOT EXISTS idx_session_summaries_started_at ON session_summaries(started_at);
CREATE INDEX IF NOT EXISTS idx_session_summaries_host ON session_summaries(host);
-- M11: composite (host, duration_ms) index backs the host-scoped percentile
-- scan and the per-host slow-request ranking in `compute_insights`. Both paths
-- filter by host then order by duration_ms; without this index SQLite full-
-- scans and in-memory-sorts every host's rows on each insights refresh.
CREATE INDEX IF NOT EXISTS idx_session_summaries_host_duration ON session_summaries(host, duration_ms);

CREATE TABLE IF NOT EXISTS test_timelines (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    finished_ms INTEGER
);
CREATE TABLE IF NOT EXISTS test_case_markers (
    sequence INTEGER PRIMARY KEY,
    id TEXT UNIQUE NOT NULL,
    timeline_id TEXT NOT NULL REFERENCES test_timelines(id) ON DELETE CASCADE,
    case_name TEXT NOT NULL,
    started_ms INTEGER NOT NULL,
    case_id TEXT,
    launch TEXT,
    app TEXT,
    note TEXT
);
CREATE INDEX IF NOT EXISTS idx_test_markers_timeline ON test_case_markers(timeline_id, sequence);

CREATE TABLE IF NOT EXISTS session_details (
    id                 TEXT NOT NULL PRIMARY KEY,
    session_summary_id TEXT NOT NULL,
    query_params       TEXT NOT NULL DEFAULT '[]',
    cookies            TEXT NOT NULL DEFAULT '[]',
    request_headers    TEXT NOT NULL DEFAULT '[]',
    response_headers   TEXT NOT NULL DEFAULT '[]',
    raw_request        TEXT,
    raw_response       TEXT,
    client_address     TEXT,
    server_ip          TEXT,
    tls_cipher_suite   TEXT,
    tls_protocol       TEXT,
    request_body_ref   TEXT,
    response_body_ref  TEXT,
    timing             TEXT,
    trailers           TEXT DEFAULT NULL,
    h2_stream_id       INTEGER DEFAULT NULL,
    via_upstream_proxy INTEGER DEFAULT NULL,
    failure_message    TEXT DEFAULT NULL,
    request_body_state TEXT DEFAULT NULL,
    response_body_state TEXT DEFAULT NULL,
    FOREIGN KEY (session_summary_id) REFERENCES session_summaries(id) ON DELETE CASCADE
);
-- M7: every sibling child table of session_summaries has an index on its FK
-- (idx_ws_messages_session, idx_script_runs_session, ...). session_details was
-- the lone omission, so the hot detail-lookup (load_session_detail) and the
-- cascade-delete path (DELETE ... WHERE session_summary_id IN (...)) both
-- full-scanned it on large DBs.
CREATE INDEX IF NOT EXISTS idx_session_details_session ON session_details(session_summary_id);

-- Protobuf descriptor sets are global to the data directory and deduplicated
-- by the SHA-256 of their raw FileDescriptorSet bytes. Session bindings store
-- the confirmed type for one session direction and are cleaned up together
-- with either parent (session or descriptor set).
CREATE TABLE IF NOT EXISTS protobuf_descriptor_sets (
    id               TEXT NOT NULL PRIMARY KEY,
    name             TEXT NOT NULL,
    file_name        TEXT NOT NULL,
    sha256           TEXT NOT NULL UNIQUE,
    size_bytes       INTEGER NOT NULL DEFAULT 0,
    descriptor_bytes BLOB NOT NULL,
    created_at       TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS protobuf_session_bindings (
    session_id        TEXT NOT NULL,
    part              TEXT NOT NULL CHECK (part IN ('request', 'response')),
    descriptor_set_id TEXT NOT NULL,
    descriptor_sha256 TEXT NOT NULL,
    message_type      TEXT NOT NULL,
    service_name      TEXT,
    method_name       TEXT,
    confirmed_at      TEXT NOT NULL,
    PRIMARY KEY (session_id, part),
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE,
    FOREIGN KEY (descriptor_set_id) REFERENCES protobuf_descriptor_sets(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_protobuf_session_bindings_descriptor
    ON protobuf_session_bindings(descriptor_set_id);

CREATE TABLE IF NOT EXISTS ws_messages (
    id              TEXT NOT NULL PRIMARY KEY,
    session_id      TEXT NOT NULL,
    direction       TEXT NOT NULL,
    timestamp       TEXT NOT NULL,
    opcode          TEXT NOT NULL,
    payload_text    TEXT,
    payload_size    INTEGER NOT NULL DEFAULT 0,
    fin             INTEGER NOT NULL DEFAULT 1,
    truncated       INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_ws_messages_session ON ws_messages(session_id);
CREATE INDEX IF NOT EXISTS idx_ws_messages_timestamp ON ws_messages(timestamp);

CREATE TABLE IF NOT EXISTS dns_mappings (
    id              TEXT NOT NULL PRIMARY KEY,
    workspace_id    TEXT NOT NULL,
    name            TEXT NOT NULL,
    note            TEXT,
    enabled         INTEGER NOT NULL DEFAULT 1,
    priority        INTEGER NOT NULL DEFAULT 0,
    host_pattern    TEXT NOT NULL,
    target_ip       TEXT NOT NULL,
    match_type      TEXT NOT NULL DEFAULT 'contains',
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id)
);
CREATE INDEX IF NOT EXISTS idx_dns_mappings_workspace ON dns_mappings(workspace_id);

CREATE TABLE IF NOT EXISTS script_rules (
    id              TEXT NOT NULL PRIMARY KEY,
    workspace_id    TEXT NOT NULL,
    name            TEXT NOT NULL,
    note            TEXT,
    enabled         INTEGER NOT NULL DEFAULT 1,
    priority        INTEGER NOT NULL DEFAULT 0,
    match_methods   TEXT NOT NULL DEFAULT '[]',
    match_stage     TEXT NOT NULL DEFAULT '',
    match_url_pattern TEXT NOT NULL DEFAULT '',
    match_type      TEXT NOT NULL DEFAULT 'contains',
    language        TEXT NOT NULL,
    source_type     TEXT NOT NULL,
    source_code     TEXT NOT NULL,
    source_path     TEXT,
    entrypoints     TEXT NOT NULL DEFAULT '{}',
    compiled_code   TEXT NOT NULL,
    source_map      TEXT,
    updated_at      TEXT NOT NULL,
    FOREIGN KEY (workspace_id) REFERENCES workspaces(id)
);
CREATE INDEX IF NOT EXISTS idx_script_rules_workspace ON script_rules(workspace_id);

CREATE TABLE IF NOT EXISTS script_runs (
    id              TEXT NOT NULL PRIMARY KEY,
    session_id      TEXT NOT NULL,
    rule_id         TEXT NOT NULL,
    workspace_id    TEXT NOT NULL,
    stage           TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE,
    FOREIGN KEY (rule_id) REFERENCES script_rules(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_script_runs_session ON script_runs(session_id);
CREATE INDEX IF NOT EXISTS idx_script_runs_rule ON script_runs(rule_id);

CREATE TABLE IF NOT EXISTS script_run_entries (
    id              TEXT NOT NULL PRIMARY KEY,
    run_id          TEXT NOT NULL,
    kind            TEXT NOT NULL,
    level           TEXT,
    key             TEXT,
    message         TEXT,
    payload_json    TEXT,
    seq             INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (run_id) REFERENCES script_runs(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_script_run_entries_run ON script_run_entries(run_id);

CREATE TABLE IF NOT EXISTS rewrite_runs (
    id              TEXT NOT NULL PRIMARY KEY,
    session_id      TEXT NOT NULL,
    rule_id         TEXT NOT NULL,
    rule_name       TEXT NOT NULL DEFAULT '',
    workspace_id    TEXT NOT NULL,
    rewrite_type    TEXT NOT NULL,
    stage           TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_rewrite_runs_session ON rewrite_runs(session_id);
CREATE INDEX IF NOT EXISTS idx_rewrite_runs_rule ON rewrite_runs(rule_id);

CREATE TABLE IF NOT EXISTS rewrite_run_entries (
    id              TEXT NOT NULL PRIMARY KEY,
    run_id          TEXT NOT NULL,
    kind            TEXT NOT NULL,
    key             TEXT,
    before_value    TEXT,
    after_value     TEXT,
    message         TEXT,
    seq             INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (run_id) REFERENCES rewrite_runs(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_rewrite_run_entries_run ON rewrite_run_entries(run_id);

CREATE TABLE IF NOT EXISTS map_runs (
    id              TEXT NOT NULL PRIMARY KEY,
    session_id      TEXT NOT NULL,
    workspace_id    TEXT NOT NULL,
    rule_id         TEXT NOT NULL,
    rule_name       TEXT NOT NULL DEFAULT '',
    mode            TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    source_pattern  TEXT NOT NULL,
    target_value    TEXT NOT NULL,
    original_url    TEXT NOT NULL,
    mapped_url      TEXT,
    local_path      TEXT,
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    sequence        INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_map_runs_session ON map_runs(session_id);
CREATE INDEX IF NOT EXISTS idx_map_runs_rule ON map_runs(rule_id);

CREATE TABLE IF NOT EXISTS api_collections (
    id          TEXT NOT NULL PRIMARY KEY,
    parent_id   TEXT,
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    sort_order  INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_api_collections_parent ON api_collections(parent_id);

CREATE TABLE IF NOT EXISTS api_collection_items (
    id            TEXT NOT NULL PRIMARY KEY,
    collection_id TEXT NOT NULL,
    name          TEXT NOT NULL DEFAULT '',
    description   TEXT NOT NULL DEFAULT '',
    sort_order    INTEGER NOT NULL DEFAULT 0,
    method        TEXT NOT NULL DEFAULT 'GET',
    url           TEXT NOT NULL DEFAULT '',
    headers       TEXT NOT NULL DEFAULT '[]',
    body          TEXT NOT NULL DEFAULT '',
    body_type     TEXT NOT NULL DEFAULT 'none',
    raw_language  TEXT NOT NULL DEFAULT 'json',
    form_data     TEXT NOT NULL DEFAULT '[]',
    url_encoded   TEXT NOT NULL DEFAULT '[]',
    form_files    TEXT NOT NULL DEFAULT '[]',
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    FOREIGN KEY (collection_id) REFERENCES api_collections(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_api_collection_items_coll ON api_collection_items(collection_id);

CREATE TABLE IF NOT EXISTS api_environments (
    id          TEXT NOT NULL PRIMARY KEY,
    name        TEXT NOT NULL,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS api_environment_variables (
    id             TEXT NOT NULL PRIMARY KEY,
    environment_id TEXT NOT NULL,
    key            TEXT NOT NULL,
    value          TEXT NOT NULL DEFAULT '',
    enabled        INTEGER NOT NULL DEFAULT 1,
    sort_order     INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (environment_id) REFERENCES api_environments(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_api_env_vars_env ON api_environment_variables(environment_id);

CREATE TABLE IF NOT EXISTS api_global_variables (
    id          TEXT NOT NULL PRIMARY KEY,
    key         TEXT NOT NULL,
    value       TEXT NOT NULL DEFAULT '',
    enabled     INTEGER NOT NULL DEFAULT 1,
    sort_order  INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_api_global_vars_key ON api_global_variables(key);

CREATE TABLE IF NOT EXISTS ai_settings (
    id          TEXT NOT NULL PRIMARY KEY,
    provider    TEXT NOT NULL DEFAULT 'openai-compatible',
    base_url    TEXT NOT NULL,
    model       TEXT NOT NULL,
    api_key     TEXT NOT NULL DEFAULT '',
    temperature REAL NOT NULL DEFAULT 0.2,
    timeout_ms  INTEGER NOT NULL DEFAULT 30000,
    updated_at  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS automation_resources (
    resource_kind        TEXT NOT NULL,
    resource_id          TEXT NOT NULL,
    scope                TEXT NOT NULL,
    scope_key            TEXT NOT NULL,
    workspace_id         TEXT,
    owner_kind           TEXT NOT NULL,
    created_by_client    TEXT,
    created_by_version   TEXT,
    change_id            TEXT,
    expires_at           TEXT,
    created_at           TEXT NOT NULL,
    updated_at           TEXT NOT NULL,
    PRIMARY KEY (resource_kind, resource_id)
);
CREATE INDEX IF NOT EXISTS idx_automation_resources_scope
    ON automation_resources(scope_key, resource_kind);

CREATE TABLE IF NOT EXISTS automation_change_sets (
    id                    TEXT NOT NULL PRIMARY KEY,
    scope                 TEXT NOT NULL,
    scope_key             TEXT NOT NULL,
    workspace_id          TEXT,
    idempotency_key       TEXT NOT NULL,
    plan_hash             TEXT NOT NULL,
    expected_plan_hash    TEXT NOT NULL,
    scope_hash_before     TEXT NOT NULL,
    scope_hash_after      TEXT NOT NULL,
    lifecycle             TEXT NOT NULL,
    status                TEXT NOT NULL,
    runtime_generation    INTEGER,
    client_name           TEXT,
    client_version        TEXT,
    summary_json          TEXT NOT NULL,
    created_at            TEXT NOT NULL,
    committed_at          TEXT,
    activated_at          TEXT,
    reverted_at           TEXT,
    expires_at            TEXT,
    UNIQUE (scope_key, idempotency_key)
);
CREATE INDEX IF NOT EXISTS idx_automation_change_sets_status
    ON automation_change_sets(status, created_at);

CREATE TABLE IF NOT EXISTS automation_change_items (
    change_id            TEXT NOT NULL,
    sequence             INTEGER NOT NULL,
    resource_kind        TEXT NOT NULL,
    resource_id          TEXT NOT NULL,
    operation            TEXT NOT NULL,
    version_before       TEXT,
    version_after        TEXT,
    before_json          TEXT,
    after_json           TEXT,
    dependencies_json    TEXT,
    PRIMARY KEY (change_id, sequence),
    FOREIGN KEY (change_id) REFERENCES automation_change_sets(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS automation_experiments (
    id                    TEXT NOT NULL PRIMARY KEY,
    change_id             TEXT NOT NULL,
    objective             TEXT NOT NULL,
    baseline_session_ids  TEXT NOT NULL,
    status                TEXT NOT NULL,
    cleanup_state         TEXT NOT NULL,
    created_at            TEXT NOT NULL,
    updated_at            TEXT NOT NULL,
    FOREIGN KEY (change_id) REFERENCES automation_change_sets(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_automation_experiments_change
    ON automation_experiments(change_id);

CREATE TABLE IF NOT EXISTS automation_verifications (
    id                    TEXT NOT NULL PRIMARY KEY,
    experiment_id         TEXT NOT NULL,
    mode                  TEXT NOT NULL,
    request_json          TEXT NOT NULL,
    assertions_json       TEXT NOT NULL,
    result_json           TEXT NOT NULL,
    evidence_session_ids  TEXT NOT NULL,
    limitations_json      TEXT NOT NULL,
    created_at            TEXT NOT NULL,
    FOREIGN KEY (experiment_id) REFERENCES automation_experiments(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_automation_verifications_experiment
    ON automation_verifications(experiment_id, created_at);

CREATE TABLE IF NOT EXISTS capture_runs (
    id          TEXT NOT NULL PRIMARY KEY,
    status      TEXT NOT NULL,
    started_at  TEXT NOT NULL,
    ready_at    TEXT,
    ended_at    TEXT,
    proxy_url   TEXT,
    stop_reason TEXT
);
CREATE INDEX IF NOT EXISTS idx_capture_runs_status
    ON capture_runs(status, started_at);

CREATE TABLE IF NOT EXISTS capture_run_sessions (
    session_id TEXT NOT NULL PRIMARY KEY,
    run_id     TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE,
    FOREIGN KEY (run_id) REFERENCES capture_runs(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_capture_run_sessions_run
    ON capture_run_sessions(run_id);
";

/// Version written by the historical, unversioned schema initialization.
///
/// Version 0 is the only schema without an explicit version: every unversioned
/// database (including pre-versioning releases and brand-new files) starts at
/// 0 and becomes 1 after the re-entrant baseline steps below succeed.
pub const CURRENT_SCHEMA_VERSION: u32 = 1;
const BASELINE_SCHEMA_VERSION: u32 = 1;

type SchemaMigrationFn = fn(&rusqlite::Transaction<'_>) -> Result<(), DbError>;

struct SchemaMigration {
    version: u32,
    apply: SchemaMigrationFn,
}

/// Strictly transactional 1 -> N migrations. Each entry runs in its own
/// transaction together with the `user_version` update; add future schema
/// changes here with the next version number.
const VERSION_MIGRATIONS: &[SchemaMigration] = &[];

/// Run the baseline initialization and every pending versioned migration.
///
/// Version 0 -> 1 is a re-entrant baseline of independently committed steps; a
/// failure leaves the version at 0 so the next open can continue. Version
/// 1 -> N migrations each own a single transaction that also updates
/// `user_version`.
pub fn run_migrations(conn: &Connection) -> Result<(), DbError> {
    run_migrations_to(conn, CURRENT_SCHEMA_VERSION, VERSION_MIGRATIONS)
}

fn run_migrations_to(
    conn: &Connection,
    target_version: u32,
    migrations: &[SchemaMigration],
) -> Result<(), DbError> {
    debug_assert!(target_version >= BASELINE_SCHEMA_VERSION);
    let mut version = ensure_supported_schema_version(conn, target_version)?;

    if version == 0 {
        run_baseline_migrations(conn)?;
        set_user_version(conn, BASELINE_SCHEMA_VERSION)?;
        version = BASELINE_SCHEMA_VERSION;
    }

    while version < target_version {
        let next = version + 1;
        let migration = migrations
            .iter()
            .find(|migration| migration.version == next)
            .ok_or_else(|| {
                DbError::MigrationFailed(format!("missing schema migration for version {next}"))
            })?;
        apply_version_migration(conn, migration)?;
        version = next;
    }
    Ok(())
}

pub(crate) fn ensure_supported_schema_version(
    conn: &Connection,
    supported_version: u32,
) -> Result<u32, DbError> {
    let version = read_user_version(conn)?;
    if version > supported_version {
        return Err(DbError::SchemaTooNew {
            found: version,
            supported: supported_version,
        });
    }
    Ok(version)
}

fn apply_version_migration(conn: &Connection, migration: &SchemaMigration) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(|error| {
        DbError::MigrationFailed(format!(
            "begin schema migration {}: {error}",
            migration.version
        ))
    })?;
    (migration.apply)(&tx).map_err(|error| {
        DbError::MigrationFailed(format!("schema migration {}: {error}", migration.version))
    })?;
    tx.pragma_update(None, "user_version", i64::from(migration.version))
        .map_err(|error| {
            DbError::MigrationFailed(format!("set schema version {}: {error}", migration.version))
        })?;
    tx.commit().map_err(|error| {
        DbError::MigrationFailed(format!(
            "commit schema migration {}: {error}",
            migration.version
        ))
    })
}

pub(crate) fn read_user_version(conn: &Connection) -> Result<u32, DbError> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| DbError::query("read schema version", error))?;
    u32::try_from(version).map_err(|_| {
        DbError::MigrationFailed(format!(
            "database reports an invalid schema version {version}"
        ))
    })
}

fn set_user_version(conn: &Connection, version: u32) -> Result<(), DbError> {
    conn.pragma_update(None, "user_version", i64::from(version))
        .map_err(|error| DbError::MigrationFailed(format!("set schema version {version}: {error}")))
}

fn run_baseline_migrations(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch(CREATE_TABLES)
        .map_err(|e| DbError::query("create tables", e))?;

    // SQLite matches expression indexes by syntax. Replace the legacy index
    // only after the corrected fractional-second expression is indexed.
    let request_time = crate::test_timelines::REQUEST_TIME_SQL;
    conn.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS idx_session_summaries_timeline_v2
             ON session_summaries({request_time}, id);
         DROP INDEX IF EXISTS idx_session_summaries_timeline;"
    ))
    .map_err(|e| DbError::query("index request start times for test timelines", e))?;

    // Historical column migrations. All use the strict helper that ignores
    // only the idempotent "duplicate column name" error and propagates
    // everything else (disk full, missing table, permission denied). The
    // previous `.ok()` calls silently swallowed real failures and left the
    // schema half-applied (L3/L4).
    // NULL preserves the distinction between legacy captures and a writer
    // that observed a complete session with no Rewrite/Map intervention.
    migrate_add_column(
        conn,
        "capture_run_sessions",
        "rule_intervention",
        "INTEGER CHECK (rule_intervention IN (0, 1))",
    )?;
    migrate_add_column(
        conn,
        "rewrite_rules",
        "match_type",
        "TEXT NOT NULL DEFAULT 'contains'",
    )?;
    migrate_add_column(
        conn,
        "breakpoint_rules",
        "match_type",
        "TEXT NOT NULL DEFAULT 'contains'",
    )?;
    migrate_add_column(
        conn,
        "script_rules",
        "match_type",
        "TEXT NOT NULL DEFAULT 'contains'",
    )?;
    migrate_add_column(
        conn,
        "map_rules",
        "match_type",
        "TEXT NOT NULL DEFAULT 'contains'",
    )?;
    migrate_add_column(
        conn,
        "dns_mappings",
        "match_type",
        "TEXT NOT NULL DEFAULT 'contains'",
    )?;
    migrate_add_column(
        conn,
        "throttle_rules",
        "match_type",
        "TEXT NOT NULL DEFAULT 'contains'",
    )?;
    migrate_add_column(
        conn,
        "api_collection_items",
        "form_files",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    migrate_add_column(conn, "session_details", "trailers", "TEXT DEFAULT NULL")?;
    migrate_add_column(
        conn,
        "session_details",
        "h2_stream_id",
        "INTEGER DEFAULT NULL",
    )?;
    migrate_add_column(
        conn,
        "session_details",
        "via_upstream_proxy",
        "INTEGER DEFAULT NULL",
    )?;
    migrate_add_column(
        conn,
        "session_summaries",
        "failure_origin",
        "TEXT DEFAULT NULL",
    )?;
    migrate_add_column(
        conn,
        "session_summaries",
        "failure_kind",
        "TEXT DEFAULT NULL",
    )?;
    migrate_add_column(
        conn,
        "session_details",
        "failure_message",
        "TEXT DEFAULT NULL",
    )?;
    // Per-direction body capture state: empty / present / dropped. NULL means
    // "not recorded" (pending records and rows written before this column
    // existed), which callers must not confuse with a confirmed empty body.
    migrate_add_column(
        conn,
        "session_details",
        "request_body_state",
        "TEXT DEFAULT NULL",
    )?;
    migrate_add_column(
        conn,
        "session_details",
        "response_body_state",
        "TEXT DEFAULT NULL",
    )?;
    // Case markers gained optional metadata for batch regression pairing.
    // Existing rows keep NULL and remain readable.
    for column in ["case_id", "launch", "app", "note"] {
        migrate_add_column(conn, "test_case_markers", column, "TEXT DEFAULT NULL")?;
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_session_summaries_failure_kind \
         ON session_summaries(failure_kind)",
        [],
    )
    .map_err(|e| DbError::MigrationFailed(format!("create session failure index: {e}")))?;
    migrate_add_column(
        conn,
        "workspaces",
        "http2_enabled",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    // H3: per-workspace upstream TLS certificate verification opt-out.
    // `verify_upstream_tls` defaults to 0 (off → keep the NoOp verifier the
    // debug proxy has always used, for compatibility). `tls_verify_hosts`
    // stores a JSON array of hostnames that are always verified even when the
    // global switch is off (an allowlist of "trust but verify" hosts).
    migrate_add_column(
        conn,
        "workspaces",
        "verify_upstream_tls",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    migrate_add_column(
        conn,
        "workspaces",
        "tls_verify_hosts",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    // Per-host SSL-decryption opt-out list (JSON array of hostnames stored as
    // TEXT). Hosts in this list are tunneled blindly even when the workspace
    // keeps `ssl_enabled` on — a privacy control and a workaround for
    // certificate-pinning clients. Defaults to the empty list.
    migrate_add_column(
        conn,
        "workspaces",
        "ssl_blind_hosts",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    // Upstream (chained) proxy settings, stored as a single JSON object rather
    // than one column per field: the settings are an internally-consistent unit
    // that is always read and written together, and a JSON column lets the
    // shape evolve without another ALTER TABLE. An empty string means "never
    // configured", which is distinct from a configured-but-disabled object.
    migrate_add_column(
        conn,
        "workspaces",
        "upstream_proxy",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    // Per-host SSL proxying policy (include / exclude pattern lists), stored as
    // JSON for the same reasons as `upstream_proxy` above. An empty string
    // means "never configured", which resolves to the built-in defaults rather
    // than to two empty lists — an existing workspace should pick up the
    // recommended exclusions instead of silently intercepting hosts that can
    // only break.
    migrate_add_column(
        conn,
        "workspaces",
        "ssl_proxying",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    // P2 4.1-7: flag WS message captures whose reassembly hit the size cap so
    // the UI can present them as partial instead of silently showing a prefix
    // as if it were the whole message.
    migrate_add_column(
        conn,
        "ws_messages",
        "truncated",
        "INTEGER NOT NULL DEFAULT 0",
    )?;

    // M30: enforce the "at most one enabled throttle profile per workspace"
    // invariant at the storage layer with a partial UNIQUE index. First
    // collapse any pre-existing duplicates in older databases (keep the
    // smallest-id row enabled per workspace, disable the rest) so the index
    // build does not fail with a UNIQUE violation; then create the index
    // idempotently. The application paths
    // (save_throttle_profile, set_active_throttle_profile) deactivate other
    // profiles first — this index is the last line of defence against an app
    // bug or two racing commands leaving two enabled profiles in one workspace.
    collapse_duplicate_enabled_throttle_profiles(conn)?;
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_throttle_profiles_enabled_per_workspace \
         ON throttle_profiles(workspace_id) WHERE enabled = 1",
        [],
    )
    .map_err(|e| DbError::MigrationFailed(format!("create throttle unique index: {e}")))?;

    // M11: enforce uniqueness of (environment_id, key) for env vars and key for
    // global vars. The old upserts used INSERT OR REPLACE keyed on the row id
    // (a UUID), so two rows with the same natural key but different ids could
    // coexist and variable resolution picked one arbitrarily. First collapse
    // any pre-existing duplicates (keep the smallest-id row per natural key) so
    // the index build does not fail with a UNIQUE violation; then create the
    // indexes idempotently. The upserts have been switched to natural-key
    // ON CONFLICT upserts so they update the existing row instead of colliding.
    collapse_duplicate_env_variables(conn)?;
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_api_env_vars_env_key \
         ON api_environment_variables(environment_id, key)",
        [],
    )
    .map_err(|e| DbError::MigrationFailed(format!("create env vars unique index: {e}")))?;
    collapse_duplicate_global_variables(conn)?;
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_api_global_vars_unique_key \
         ON api_global_variables(key)",
        [],
    )
    .map_err(|e| DbError::MigrationFailed(format!("create global vars unique index: {e}")))?;

    // D1: `session_details` is a strict 1:1 child of `session_summaries`, but the
    // lookup column only carried a non-unique index. A second detail row for one
    // summary (a caller using a different detail id, an import path, a race
    // between two upserts) made `load_session_detail` return an arbitrary row and
    // turned the `session_search` LEFT JOIN into an N-row fan-out that consumed
    // the page LIMIT and silently hid sessions. Collapse any pre-existing
    // duplicates (keep the earliest row — it is the one the session was first
    // recorded with) before building the unique index. The old non-unique index
    // is intentionally left in place: this migration stays purely additive on
    // user databases, and an extra index on a one-row-per-session table costs
    // little compared with a DROP that could leave the table unindexed.
    //
    // Both steps are gated on the unique index being absent, so the collapse (a
    // full scan of every session detail) runs at most once per database instead
    // of on every launch.
    let session_detail_index_present: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master \
             WHERE type='index' AND name='idx_session_details_summary_unique')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| DbError::MigrationFailed(format!("check session detail unique index: {e}")))?;
    if !session_detail_index_present {
        collapse_duplicate_session_details(conn)?;
        conn.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_session_details_summary_unique \
             ON session_details(session_summary_id)",
            [],
        )
        .map_err(|e| {
            DbError::MigrationFailed(format!("create session detail unique index: {e}"))
        })?;
    }

    // P1-4: rule traces must accept rule ids that never existed in the rule
    // tables (Agent-injected temporary rules live only in memory, and a rule
    // may be deleted while its history stays). The original `rule_id` foreign
    // keys turned any such trace into a failed INSERT, which rolled back the
    // whole per-session trace transaction and silently dropped the user rules'
    // traces too. Existing databases still carry the constraint, so rebuild the
    // two tables without it.
    migrate_rule_trace_rule_id_foreign_keys(conn)?;
    crate::session_completion::migrate_session_completions(conn)?;

    Ok(())
}

/// P1-4: drop the `rule_id` foreign keys from `rewrite_runs` / `map_runs`.
///
/// SQLite cannot drop a constraint in place, so each affected table is rebuilt
/// with the documented procedure (foreign keys off, copy, drop, rename,
/// recreate indexes, integrity-check, commit). The `session_id` foreign key is
/// preserved. Gated on `PRAGMA foreign_key_list`, so fresh databases (whose
/// `CREATE TABLE` no longer declares the constraint) and already-migrated
/// databases skip the rebuild entirely.
fn migrate_rule_trace_rule_id_foreign_keys(conn: &Connection) -> Result<(), DbError> {
    let rewrite_needs_rebuild = foreign_key_references(conn, "rewrite_runs", "rewrite_rules")?;
    let map_needs_rebuild = foreign_key_references(conn, "map_runs", "map_rules")?;
    if !rewrite_needs_rebuild && !map_needs_rebuild {
        return Ok(());
    }

    // `PRAGMA foreign_keys` is a no-op inside a transaction, so toggle it
    // before starting one (and always restore it, even on failure).
    conn.execute_batch("PRAGMA foreign_keys=OFF;")
        .map_err(|e| {
            DbError::MigrationFailed(format!("disable foreign keys for rule trace rebuild: {e}"))
        })?;

    let result = (|| -> Result<(), DbError> {
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| DbError::MigrationFailed(format!("begin rule trace rebuild: {e}")))?;

        if rewrite_needs_rebuild {
            tx.execute_batch(REWRITE_RUNS_REBUILD_WITHOUT_RULE_FK)
                .map_err(|e| {
                    DbError::MigrationFailed(format!("rebuild rewrite_runs without rule FK: {e}"))
                })?;
        }
        if map_needs_rebuild {
            tx.execute_batch(MAP_RUNS_REBUILD_WITHOUT_RULE_FK)
                .map_err(|e| {
                    DbError::MigrationFailed(format!("rebuild map_runs without rule FK: {e}"))
                })?;
        }

        // The rebuild copies rows while enforcement is off; make sure the
        // surviving constraints (session_id, run entries) still hold before
        // committing.
        let mut check = tx
            .prepare("PRAGMA foreign_key_check")
            .map_err(|e| DbError::MigrationFailed(format!("check rule trace FKs: {e}")))?;
        let violations = check
            .query_map([], |_| Ok(()))
            .map_err(|e| DbError::MigrationFailed(format!("run rule trace FK check: {e}")))?
            .count();
        drop(check);
        if violations > 0 {
            return Err(DbError::MigrationFailed(format!(
                "rule trace rebuild left {violations} foreign key violations"
            )));
        }

        tx.commit()
            .map_err(|e| DbError::MigrationFailed(format!("commit rule trace rebuild: {e}")))
    })();

    let restored = conn.execute_batch("PRAGMA foreign_keys=ON;").map_err(|e| {
        DbError::MigrationFailed(format!(
            "re-enable foreign keys after rule trace rebuild: {e}"
        ))
    });

    result?;
    restored
}

/// True when `table` declares a foreign key that references `referenced`.
fn foreign_key_references(
    conn: &Connection,
    table: &str,
    referenced: &str,
) -> Result<bool, DbError> {
    // Table names are internal constants (never user input), so the format is
    // not an injection surface.
    let mut stmt = conn
        .prepare(&format!("PRAGMA foreign_key_list({table})"))
        .map_err(|e| DbError::MigrationFailed(format!("inspect {table} foreign keys: {e}")))?;
    let referenced_tables: Result<Vec<String>, DbError> = stmt
        .query_map([], |row| row.get::<_, String>(2))
        .map_err(|e| DbError::MigrationFailed(format!("query {table} foreign keys: {e}")))?
        .map(|row| row.map_err(|e| DbError::query("decode foreign key row", e)))
        .collect();
    let referenced_tables = referenced_tables?;
    drop(stmt);
    Ok(referenced_tables.iter().any(|name| name == referenced))
}

const REWRITE_RUNS_REBUILD_WITHOUT_RULE_FK: &str = "
CREATE TABLE rewrite_runs_new (
    id              TEXT NOT NULL PRIMARY KEY,
    session_id      TEXT NOT NULL,
    rule_id         TEXT NOT NULL,
    rule_name       TEXT NOT NULL DEFAULT '',
    workspace_id    TEXT NOT NULL,
    rewrite_type    TEXT NOT NULL,
    stage           TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE
);
INSERT INTO rewrite_runs_new
    (id, session_id, rule_id, rule_name, workspace_id, rewrite_type, stage, outcome, duration_ms, created_at)
SELECT id, session_id, rule_id, rule_name, workspace_id, rewrite_type, stage, outcome, duration_ms, created_at
FROM rewrite_runs;
DROP TABLE rewrite_runs;
ALTER TABLE rewrite_runs_new RENAME TO rewrite_runs;
CREATE INDEX IF NOT EXISTS idx_rewrite_runs_session ON rewrite_runs(session_id);
CREATE INDEX IF NOT EXISTS idx_rewrite_runs_rule ON rewrite_runs(rule_id);
";

const MAP_RUNS_REBUILD_WITHOUT_RULE_FK: &str = "
CREATE TABLE map_runs_new (
    id              TEXT NOT NULL PRIMARY KEY,
    session_id      TEXT NOT NULL,
    workspace_id    TEXT NOT NULL,
    rule_id         TEXT NOT NULL,
    rule_name       TEXT NOT NULL DEFAULT '',
    mode            TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    source_pattern  TEXT NOT NULL,
    target_value    TEXT NOT NULL,
    original_url    TEXT NOT NULL,
    mapped_url      TEXT,
    local_path      TEXT,
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    sequence        INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE
);
INSERT INTO map_runs_new
    (id, session_id, workspace_id, rule_id, rule_name, mode, outcome, source_pattern, target_value, original_url, mapped_url, local_path, duration_ms, sequence, created_at)
SELECT id, session_id, workspace_id, rule_id, rule_name, mode, outcome, source_pattern, target_value, original_url, mapped_url, local_path, duration_ms, sequence, created_at
FROM map_runs;
DROP TABLE map_runs;
ALTER TABLE map_runs_new RENAME TO map_runs;
CREATE INDEX IF NOT EXISTS idx_map_runs_session ON map_runs(session_id);
CREATE INDEX IF NOT EXISTS idx_map_runs_rule ON map_runs(rule_id);
";

/// D1: collapse pre-existing duplicate `session_details.session_summary_id`
/// rows, keeping the earliest-inserted row per summary. Idempotent: a no-op once
/// the 1:1 invariant holds.
fn collapse_duplicate_session_details(conn: &Connection) -> Result<(), DbError> {
    conn.execute(
        "DELETE FROM session_details \
         WHERE rowid NOT IN ( \
             SELECT MIN(rowid) FROM session_details GROUP BY session_summary_id \
         )",
        [],
    )
    .map_err(|e| DbError::MigrationFailed(format!("collapse duplicate session details: {e}")))?;
    Ok(())
}

/// Add a column to a table idempotently. Pre-checks `pragma_table_info` so the
/// migration is a no-op when the column already exists, and any ALTER error is
/// propagated verbatim (no string matching on SQLite messages, which would
/// break under localization/version changes — L3).
fn migrate_add_column(
    conn: &Connection,
    table: &str,
    column: &str,
    column_def: &str,
) -> Result<(), DbError> {
    if column_exists(conn, table, column)? {
        return Ok(());
    }
    let sql = format!("ALTER TABLE {table} ADD COLUMN {column} {column_def}");
    conn.execute(&sql, [])
        .map_err(|e| DbError::MigrationFailed(format!("migration add {table}.{column}: {e}")))?;
    Ok(())
}

/// Return true if `table` already has a column named `column`.
fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, DbError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| DbError::query("check column existence", e))?;
    let names: Result<Vec<String>, DbError> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| DbError::query("read column names", e))?
        .map(|r| r.map_err(|e| DbError::query("decode column name row", e)))
        .collect();
    // Row decode errors are propagated, not silently dropped (filter_map):
    // skipping an unreadable row could make a migration re-add an existing
    // column or, worse, consider the check successful on a corrupt schema.
    let names = names?;
    Ok(names.iter().any(|name| name.eq_ignore_ascii_case(column)))
}

/// M30: collapse any pre-existing duplicates where more than one
/// `throttle_profiles` row in the same workspace has `enabled = 1`. For each
/// affected workspace, keep the row with the smallest `id` enabled and disable
/// the rest. This makes older databases safe to add the partial UNIQUE index
/// `idx_throttle_profiles_enabled_per_workspace`. Idempotent: a no-op once only
/// one enabled profile per workspace remains.
fn collapse_duplicate_enabled_throttle_profiles(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch(
        "UPDATE throttle_profiles SET enabled = 0 \
         WHERE enabled = 1 AND id NOT IN ( \
             SELECT MIN(id) FROM throttle_profiles \
             WHERE enabled = 1 \
             GROUP BY workspace_id \
         )",
    )
    .map_err(|e| DbError::MigrationFailed(format!("collapse throttle profile duplicates: {e}")))?;
    Ok(())
}

/// M11: collapse pre-existing duplicate `(environment_id, key)` rows in
/// `api_environment_variables` by keeping only the smallest-id row per natural
/// key and deleting the rest. Makes older databases safe to add the
/// `idx_api_env_vars_env_key` UNIQUE index. Idempotent.
fn collapse_duplicate_env_variables(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch(
        "DELETE FROM api_environment_variables \
         WHERE id NOT IN ( \
             SELECT MIN(id) FROM api_environment_variables \
             GROUP BY environment_id, key \
         )",
    )
    .map_err(|e| DbError::MigrationFailed(format!("collapse env var duplicates: {e}")))?;
    Ok(())
}

/// M11: collapse pre-existing duplicate `key` rows in `api_global_variables`
/// by keeping only the smallest-id row per key and deleting the rest. Makes
/// older databases safe to add the `idx_api_global_vars_unique_key` UNIQUE
/// index. Idempotent.
fn collapse_duplicate_global_variables(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch(
        "DELETE FROM api_global_variables \
         WHERE id NOT IN ( \
             SELECT MIN(id) FROM api_global_variables \
             GROUP BY key \
         )",
    )
    .map_err(|e| DbError::MigrationFailed(format!("collapse global var duplicates: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn completion_migration_backfills_old_finished_sessions_and_keeps_pending_sessions() {
        use crate::session_completion::read_completion_watermark;
        use crate::session_search::{search_completed_sessions, SessionSearchFilter};

        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(CREATE_TABLES).unwrap();
        for (id, finished_at, status) in [
            ("pending", "", 0),
            ("last", "2026-01-01T00:00:03Z", 200),
            ("first", "2026-01-01T00:00:02Z", 200),
        ] {
            conn.execute(
                "INSERT INTO session_summaries
                   (id, method, host, path, protocol, started_at, finished_at, status_code, url)
                 VALUES (?1, 'GET', 'api.example.test', '/', 'HTTP/1.1',
                         '2026-01-01T00:00:00Z', ?2, ?3, 'http://api.example.test/')",
                rusqlite::params![id, finished_at, status],
            )
            .unwrap();
        }
        assert!(read_completion_watermark(&conn).unwrap().is_none());

        run_migrations(&conn).unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        let watermark = read_completion_watermark(&conn).unwrap().unwrap();
        let page =
            search_completed_sessions(&conn, &SessionSearchFilter::default(), 10, 0).unwrap();
        assert_eq!(
            page.items
                .into_iter()
                .map(|item| item.summary.id)
                .collect::<Vec<_>>(),
            ["first", "last"],
        );
        // Replay the version-0 baseline explicitly to prove its backfill stays
        // idempotent after the completion migration already committed.
        conn.pragma_update(None, "user_version", 0).unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        assert_eq!(
            read_completion_watermark(&conn).unwrap().unwrap(),
            watermark
        );

        conn.execute(
            "UPDATE session_summaries SET finished_at='2026-01-01T00:00:04Z',
                failure_kind='connect_refused' WHERE id='pending'",
            [],
        )
        .unwrap();
        let page = search_completed_sessions(
            &conn,
            &SessionSearchFilter::default(),
            10,
            watermark.sequence(),
        )
        .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].summary.id, "pending");
        assert_eq!(
            page.items[0].summary.failure_kind.as_deref(),
            Some("connect_refused")
        );
    }

    use super::*;

    #[test]
    fn all_tables_exist_after_init() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);

        let tables: Result<Vec<String>, DbError> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|r| r.map_err(|e| DbError::query("decode schema row", e)))
            .collect();
        let tables = tables.unwrap();

        let expected = [
            "api_collection_items",
            "api_collections",
            "api_environment_variables",
            "api_environments",
            "api_global_variables",
            "ai_settings",
            "breakpoint_rules",
            "dns_mappings",
            "map_rules",
            "map_runs",
            "protobuf_descriptor_sets",
            "protobuf_session_bindings",
            "script_run_entries",
            "script_runs",
            "script_rules",
            "rewrite_rules",
            "rewrite_run_entries",
            "rewrite_runs",
            "session_details",
            "session_summaries",
            "throttle_profiles",
            "throttle_rules",
            "throttle_runs",
            "ws_messages",
            "workspaces",
        ];
        for table in &expected {
            assert!(tables.iter().any(|t| t == *table), "missing table: {table}");
        }
    }

    // M7: session_details must carry an index on session_summary_id (its FK to
    // session_summaries) like every sibling child table. Without it the hot
    // detail lookup and the cascade-delete path full-scanned the table.
    #[test]
    fn session_details_has_index_on_session_summary_id() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        let indexes: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='session_details'",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();

        assert!(
            indexes
                .iter()
                .any(|name| name == "idx_session_details_session"),
            "expected idx_session_details_session, got: {indexes:?}"
        );
    }

    // M11: session_summaries must carry a composite (host, duration_ms) index so
    // the host-scoped percentile scan and slow-request ranking in
    // `compute_insights` avoid a full scan + in-memory sort per refresh.
    #[test]
    fn session_summaries_has_host_duration_index() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        let indexes: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='session_summaries'",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();

        assert!(
            indexes
                .iter()
                .any(|name| name == "idx_session_summaries_host_duration"),
            "expected idx_session_summaries_host_duration, got: {indexes:?}"
        );
    }

    // M30: a partial UNIQUE index on throttle_profiles(workspace_id) WHERE
    // enabled=1 must exist after migration, and a second enabled profile in the
    // same workspace must be rejected at the storage layer.
    #[test]
    fn m30_enabled_throttle_profile_unique_per_workspace_index_exists() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        let indexes: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='throttle_profiles'",
            )
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(
            indexes
                .iter()
                .any(|name| name == "idx_throttle_profiles_enabled_per_workspace"),
            "expected M30 partial unique index, got: {indexes:?}"
        );
    }

    #[test]
    fn m30_two_enabled_profiles_same_workspace_rejected_by_index() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        // throttle_profiles.workspace_id is a FK to workspaces(id); insert the
        // parent workspaces so the FK is satisfied.
        conn.execute(
            "INSERT INTO workspaces (id, name, proxy_port, ssl_enabled, system_proxy_enabled, \
             storage_path, created_at, updated_at) \
             VALUES ('ws1', 'WS1', 8888, 0, 0, '', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();

        // Insert the first enabled profile directly (bypassing the app-layer
        // deactivation in save_throttle_profile, to exercise the index).
        conn.execute(
            "INSERT INTO throttle_profiles (id, workspace_id, name, note, enabled, preset, \
             latency_ms, upload_kbps, download_kbps, packet_loss_ratio) \
             VALUES ('t1', 'ws1', 'Slow', NULL, 1, 0, 100, 300, 500, 0.0)",
            [],
        )
        .unwrap();
        // A second enabled profile in the same workspace must violate the index.
        let err = conn
            .execute(
                "INSERT INTO throttle_profiles (id, workspace_id, name, note, enabled, preset, \
                 latency_ms, upload_kbps, download_kbps, packet_loss_ratio) \
                 VALUES ('t2', 'ws1', 'Fast', NULL, 1, 0, 10, 3000, 5000, 0.0)",
                [],
            )
            .expect_err("second enabled profile must be rejected");
        let msg = format!("{err}");
        assert!(
            msg.to_lowercase().contains("unique"),
            "expected a UNIQUE constraint failure, got: {msg}"
        );

        // A second profile in a DIFFERENT workspace, and a disabled profile in
        // the same workspace, must both still be allowed.
        conn.execute(
            "INSERT INTO workspaces (id, name, proxy_port, ssl_enabled, system_proxy_enabled, \
             storage_path, created_at, updated_at) \
             VALUES ('ws2', 'WS2', 8889, 0, 0, '', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO throttle_profiles (id, workspace_id, name, note, enabled, preset, \
             latency_ms, upload_kbps, download_kbps, packet_loss_ratio) \
             VALUES ('t3', 'ws2', 'Other', NULL, 1, 0, 100, 300, 500, 0.0)",
            [],
        )
        .expect("enabled profile in a different workspace is allowed");
        conn.execute(
            "INSERT INTO throttle_profiles (id, workspace_id, name, note, enabled, preset, \
             latency_ms, upload_kbps, download_kbps, packet_loss_ratio) \
             VALUES ('t4', 'ws1', 'Disabled', NULL, 0, 0, 100, 300, 500, 0.0)",
            [],
        )
        .expect("disabled profile in the same workspace is allowed");
    }

    // M30: an older database with two enabled profiles in one workspace must
    // have the duplicates collapsed (smallest-id kept enabled) so the unique
    // index can be (re)created without a constraint failure.
    #[test]
    fn m30_collapse_duplicate_enabled_throttle_profiles() {
        let conn = Connection::open_in_memory().unwrap();
        // Run CREATE_TABLES to make the table exist, then insert duplicates
        // BEFORE the M30 index/cleanup migration would normally run, to
        // simulate an upgrade from an older schema.
        conn.execute_batch(CREATE_TABLES).unwrap();
        conn.execute(
            "INSERT INTO workspaces (id, name, proxy_port, ssl_enabled, system_proxy_enabled, \
             storage_path, created_at, updated_at) \
             VALUES ('ws1', 'WS1', 8888, 0, 0, '', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'), \
                    ('ws2', 'WS2', 8889, 0, 0, '', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO throttle_profiles (id, workspace_id, name, note, enabled, preset, \
             latency_ms, upload_kbps, download_kbps, packet_loss_ratio) \
             VALUES ('a', 'ws1', 'A', NULL, 1, 0, 0, 0, 0, 0.0), \
                    ('b', 'ws1', 'B', NULL, 1, 0, 0, 0, 0, 0.0), \
                    ('c', 'ws1', 'C', NULL, 0, 0, 0, 0, 0, 0.0), \
                    ('d', 'ws2', 'D', NULL, 1, 0, 0, 0, 0, 0.0)",
            [],
        )
        .unwrap();

        // Run the collapse + index creation (the steps run_migrations performs
        // after CREATE_TABLES).
        collapse_duplicate_enabled_throttle_profiles(&conn).unwrap();
        conn.execute(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_throttle_profiles_enabled_per_workspace \
             ON throttle_profiles(workspace_id) WHERE enabled = 1",
            [],
        )
        .expect("index creation must succeed after collapse");

        // ws1: 'a' (smallest id among enabled) kept enabled, 'b' disabled.
        let enabled_ws1: Vec<String> = conn
            .prepare("SELECT id FROM throttle_profiles WHERE workspace_id='ws1' AND enabled=1")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(enabled_ws1, vec!["a".to_string()]);
        // ws2: 'd' untouched.
        let enabled_ws2: Vec<String> = conn
            .prepare("SELECT id FROM throttle_profiles WHERE workspace_id='ws2' AND enabled=1")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(enabled_ws2, vec!["d".to_string()]);
    }

    // D1: `session_details` is 1:1 with `session_summaries`; the unique index
    // must reject a second detail row for the same summary. Duplicates made
    // `load_session_detail` return an arbitrary row and fanned the search
    // LEFT JOIN out into rows that consumed the page LIMIT.
    #[test]
    fn d1_session_details_rejects_second_row_for_one_summary() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO session_summaries (id, method, host, path, protocol, started_at, \
             finished_at, url) \
             VALUES ('s1', 'GET', 'a.com', '/', 'HTTP/1.1', '2026-01-01T00:00:00Z', \
                     '2026-01-01T00:00:00Z', 'https://a.com/')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_details (id, session_summary_id) VALUES ('s1-detail', 's1')",
            [],
        )
        .unwrap();

        let error = conn
            .execute(
                "INSERT INTO session_details (id, session_summary_id) \
                 VALUES ('s1-detail-dup', 's1')",
                [],
            )
            .expect_err("a second detail row for one summary must be rejected");
        let message = format!("{error}").to_lowercase();
        assert!(
            message.contains("unique"),
            "expected a UNIQUE constraint failure, got: {message}"
        );
    }

    // D1: an older database may already hold duplicate detail rows (a caller
    // using a different detail id, an import path, a race between two upserts).
    // The migration must collapse them — keeping the earliest row, which is the
    // one the session was first recorded with — before the unique index is built,
    // otherwise the index creation would fail and the database would not open.
    #[test]
    fn d1_migration_collapses_duplicate_session_details() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(CREATE_TABLES).unwrap();
        conn.execute(
            "INSERT INTO session_summaries (id, method, host, path, protocol, started_at, \
             finished_at, url) \
             VALUES ('s1', 'GET', 'a.com', '/', 'HTTP/1.1', '2026-01-01T00:00:00Z', \
                     '2026-01-01T00:00:00Z', 'https://a.com/'), \
                    ('s2', 'GET', 'b.com', '/', 'HTTP/1.1', '2026-01-01T00:00:00Z', \
                     '2026-01-01T00:00:00Z', 'https://b.com/')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_details (id, session_summary_id) \
             VALUES ('first', 's1'), ('second', 's1'), ('other', 's2')",
            [],
        )
        .unwrap();

        // Must succeed: the collapse runs before the UNIQUE index is created.
        run_migrations(&conn).expect("migration must tolerate pre-existing duplicates");

        let survivors: Vec<(String, String)> = conn
            .prepare("SELECT id, session_summary_id FROM session_details ORDER BY rowid")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(
            survivors,
            vec![
                ("first".to_string(), "s1".to_string()),
                ("other".to_string(), "s2".to_string()),
            ],
            "the earliest detail row per summary must survive"
        );

        let index_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' \
                 AND name='idx_session_details_summary_unique'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            index_count, 1,
            "the unique index must exist after migration"
        );

        // Idempotent: replaying the version-0 baseline must skip the gated
        // collapse (index present) and must neither fail nor change survivors.
        conn.pragma_update(None, "user_version", 0).unwrap();
        run_migrations(&conn).expect("baseline replay must be idempotent");
        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        let survivors_again: i64 = conn
            .query_row("SELECT COUNT(*) FROM session_details", [], |row| row.get(0))
            .unwrap();
        assert_eq!(survivors_again, 2, "a second pass must not delete rows");
    }

    // P1-4: rule traces must not enforce `rule_id` against the rule tables.
    // Agent-injected temporary rules never reach those tables, so the FK used to
    // abort the whole per-session trace transaction (losing user-rule traces).
    #[test]
    fn rule_trace_tables_have_no_rule_foreign_keys() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        assert!(
            !foreign_key_references(&conn, "rewrite_runs", "rewrite_rules").unwrap(),
            "rewrite_runs must not reference rewrite_rules"
        );
        assert!(
            !foreign_key_references(&conn, "map_runs", "map_rules").unwrap(),
            "map_runs must not reference map_rules"
        );
        assert!(
            foreign_key_references(&conn, "rewrite_runs", "session_summaries").unwrap(),
            "the session_id foreign key must be preserved"
        );
    }

    fn seed_session_summary(conn: &Connection, id: &str) {
        conn.execute(
            "INSERT INTO session_summaries
                (id, method, host, path, protocol, scheme, http_version, transport_protocol,
                 application_protocol, started_at, finished_at, duration_ms, size_bytes,
                 status_code, url, response_mime_type)
             VALUES (?1, 'GET', 'example.com', '/', 'HTTP/1.1', 'https', '1.1', 'tcp',
                     'http', '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z', 0, 0, 200,
                     'https://example.com/', NULL)",
            [id],
        )
        .unwrap();
    }

    fn test_rewrite_rule(id: &str) -> crate::rules::RewriteRuleRow {
        crate::rules::RewriteRuleRow {
            id: id.into(),
            workspace_id: "default".into(),
            name: "Test".into(),
            note: None,
            enabled: true,
            priority: 10,
            match_methods: "[]".into(),
            match_stage: "request".into(),
            match_url_pattern: "example.com".into(),
            match_type: "contains".into(),
            rewrite_type: "header".into(),
            payload: "{}".into(),
        }
    }

    const LEGACY_REWRITE_RUNS_WITH_RULE_FK: &str = "
CREATE TABLE rewrite_runs (
    id              TEXT NOT NULL PRIMARY KEY,
    session_id      TEXT NOT NULL,
    rule_id         TEXT NOT NULL,
    rule_name       TEXT NOT NULL DEFAULT '',
    workspace_id    TEXT NOT NULL,
    rewrite_type    TEXT NOT NULL,
    stage           TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE,
    FOREIGN KEY (rule_id) REFERENCES rewrite_rules(id) ON DELETE CASCADE
);
CREATE INDEX idx_rewrite_runs_session ON rewrite_runs(session_id);
CREATE INDEX idx_rewrite_runs_rule ON rewrite_runs(rule_id);
";

    const LEGACY_MAP_RUNS_WITH_RULE_FK: &str = "
CREATE TABLE map_runs (
    id              TEXT NOT NULL PRIMARY KEY,
    session_id      TEXT NOT NULL,
    workspace_id    TEXT NOT NULL,
    rule_id         TEXT NOT NULL,
    rule_name       TEXT NOT NULL DEFAULT '',
    mode            TEXT NOT NULL,
    outcome         TEXT NOT NULL,
    source_pattern  TEXT NOT NULL,
    target_value    TEXT NOT NULL,
    original_url    TEXT NOT NULL,
    mapped_url      TEXT,
    local_path      TEXT,
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    sequence        INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    FOREIGN KEY (session_id) REFERENCES session_summaries(id) ON DELETE CASCADE,
    FOREIGN KEY (rule_id) REFERENCES map_rules(id) ON DELETE CASCADE
);
CREATE INDEX idx_map_runs_session ON map_runs(session_id);
CREATE INDEX idx_map_runs_rule ON map_runs(rule_id);
";

    #[test]
    fn legacy_rule_trace_foreign_keys_are_rebuilt_without_losing_rows() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();

        // Recreate the pre-fix tables (with both FKs) to exercise the migration.
        conn.execute_batch("DROP TABLE rewrite_runs; DROP TABLE map_runs;")
            .unwrap();
        conn.execute_batch(LEGACY_REWRITE_RUNS_WITH_RULE_FK)
            .unwrap();
        conn.execute_batch(LEGACY_MAP_RUNS_WITH_RULE_FK).unwrap();
        assert!(foreign_key_references(&conn, "rewrite_runs", "rewrite_rules").unwrap());
        // Model a pre-versioning database whose legacy tables still need the
        // baseline rebuild. Version 0 is the only state that replays baseline.
        conn.pragma_update(None, "user_version", 0).unwrap();

        seed_session_summary(&conn, "sess-1");
        crate::workspaces::upsert_workspace(
            &conn,
            &crate::workspaces::WorkspaceRow {
                id: "default".into(),
                name: "Default".into(),
                proxy_port: 8888,
                ssl_enabled: false,
                http2_enabled: true,
                system_proxy_enabled: false,
                verify_upstream_tls: false,
                tls_verify_hosts: "[]".into(),
                ssl_blind_hosts: "[]".into(),
                upstream_proxy: String::new(),
                ssl_proxying: String::new(),
                storage_path: String::new(),
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
        )
        .unwrap();
        crate::rules::save_rewrite_rule(&conn, &test_rewrite_rule("r1")).unwrap();
        conn.execute(
            "INSERT INTO rewrite_runs
                (id, session_id, rule_id, rule_name, workspace_id, rewrite_type, stage, outcome, duration_ms, created_at)
             VALUES ('run-1', 'sess-1', 'r1', 'Test', 'default', 'header', 'request', 'success', 5, '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();

        run_migrations(&conn).unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);

        assert!(!foreign_key_references(&conn, "rewrite_runs", "rewrite_rules").unwrap());
        assert!(!foreign_key_references(&conn, "map_runs", "map_rules").unwrap());
        assert!(foreign_key_references(&conn, "rewrite_runs", "session_summaries").unwrap());

        // Existing traces survived the table rebuild.
        let existing_runs: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM rewrite_runs WHERE id = 'run-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(existing_runs, 1, "existing traces must survive the rebuild");

        // An in-memory-only Agent rule id can now be persisted.
        conn.execute(
            "INSERT INTO rewrite_runs
                (id, session_id, rule_id, rule_name, workspace_id, rewrite_type, stage, outcome, duration_ms, created_at)
             VALUES ('run-agent', 'sess-1', 'agent-abc', 'Agent rule', 'default', 'header', 'request', 'success', 1, '2026-01-01T00:00:01Z')",
            [],
        )
        .expect("agent rule traces must not violate a foreign key");
        conn.execute(
            "INSERT INTO map_runs
                (id, session_id, workspace_id, rule_id, rule_name, mode, outcome, source_pattern, target_value, original_url, mapped_url, local_path, duration_ms, sequence, created_at)
             VALUES ('map-run-1', 'sess-1', 'default', 'agent-map', 'Agent map', 'map_local', 'success', 'example.com', '/tmp/file', 'https://example.com/', 'https://example.com/', '/tmp/file', 1, 0, '2026-01-01T00:00:01Z')",
            [],
        )
        .expect("agent map rule traces must not violate a foreign key");

        // Deleting a rule no longer cascades its historical traces away.
        crate::rules::delete_rewrite_rule(&conn, "r1").unwrap();
        let after_delete: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM rewrite_runs WHERE rule_id = 'r1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(after_delete, 1, "trace history must outlive the rule");

        // Indexes are recreated on the rebuilt tables.
        let index_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND tbl_name='rewrite_runs' \
                 AND name IN ('idx_rewrite_runs_session', 'idx_rewrite_runs_rule')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index_count, 2, "both indexes must be recreated");

        // Idempotent: a second pass must not rebuild again or lose rows.
        run_migrations(&conn).unwrap();
        let total_runs: i64 = conn
            .query_row("SELECT COUNT(*) FROM rewrite_runs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(total_runs, 2, "a second migration pass must be a no-op");
        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
    }

    fn migration_v2(tx: &rusqlite::Transaction<'_>) -> Result<(), DbError> {
        tx.execute_batch(
            "CREATE TABLE v2_probe (id INTEGER PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO v2_probe (id, value) VALUES (1, 'two');",
        )
        .map_err(|error| DbError::MigrationFailed(format!("v2 test migration: {error}")))
    }

    fn table_exists(conn: &Connection, table: &str) -> Result<bool, DbError> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |row| row.get::<_, i64>(0),
        )
        .map(|value| value != 0)
        .map_err(|error| DbError::query("inspect test table", error))
    }

    fn migration_v3(tx: &rusqlite::Transaction<'_>) -> Result<(), DbError> {
        tx.execute_batch(
            "ALTER TABLE v2_probe ADD COLUMN extra TEXT;
             CREATE TABLE v3_probe (id INTEGER PRIMARY KEY);
             INSERT INTO v3_probe (id) VALUES (7);",
        )
        .map_err(|error| DbError::MigrationFailed(format!("v3 test migration: {error}")))
    }

    fn migration_v2_blocked(tx: &rusqlite::Transaction<'_>) -> Result<(), DbError> {
        tx.execute_batch(
            "CREATE TABLE v2_created (id INTEGER NOT NULL);
             INSERT INTO v2_created (id) VALUES (1);
             CREATE TABLE v2_blocker (id INTEGER NOT NULL);",
        )
        .map_err(|error| DbError::MigrationFailed(format!("blocked v2 migration: {error}")))
    }

    fn migration_v3_blocked(tx: &rusqlite::Transaction<'_>) -> Result<(), DbError> {
        tx.execute_batch(
            "CREATE TABLE v3_created (id INTEGER NOT NULL);
             INSERT INTO v3_created (id) VALUES (1);
             CREATE TABLE v3_blocker (id INTEGER NOT NULL);",
        )
        .map_err(|error| DbError::MigrationFailed(format!("blocked v3 migration: {error}")))
    }

    #[test]
    fn fresh_database_applies_baseline_and_all_pending_migrations_in_one_open() {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), 0);
        let migrations = [
            SchemaMigration {
                version: 2,
                apply: migration_v2,
            },
            SchemaMigration {
                version: 3,
                apply: migration_v3,
            },
        ];

        run_migrations_to(&conn, 3, &migrations).unwrap();

        assert_eq!(read_user_version(&conn).unwrap(), 3);
        assert!(table_exists(&conn, "session_summaries").unwrap());
        let value: String = conn
            .query_row("SELECT value FROM v2_probe WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(value, "two");
        let v3_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM v3_probe", [], |row| row.get(0))
            .unwrap();
        assert_eq!(v3_count, 1);
    }

    #[test]
    fn versioned_migration_failure_rolls_back_data_and_keeps_previous_version() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), 1);
        conn.execute_batch("CREATE TABLE v2_blocker (legacy TEXT);")
            .unwrap();
        let migrations = [SchemaMigration {
            version: 2,
            apply: migration_v2_blocked,
        }];

        let error = run_migrations_to(&conn, 2, &migrations).unwrap_err();
        assert!(
            matches!(&error, DbError::MigrationFailed(message) if message.contains("schema migration 2")),
            "unexpected error: {error}"
        );
        assert_eq!(
            read_user_version(&conn).unwrap(),
            1,
            "a failed version migration must not advance user_version"
        );
        assert!(
            !table_exists(&conn, "v2_created").unwrap(),
            "DDL executed inside the failed version migration must roll back"
        );

        conn.execute_batch("DROP TABLE v2_blocker;").unwrap();
        run_migrations_to(&conn, 2, &migrations).unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), 2);
        let created: i64 = conn
            .query_row("SELECT COUNT(*) FROM v2_created", [], |row| row.get(0))
            .unwrap();
        assert_eq!(created, 1);
    }

    #[test]
    fn versioned_migrations_stop_at_a_failing_version_and_keep_earlier_version() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute_batch("CREATE TABLE v3_blocker (legacy TEXT);")
            .unwrap();
        let migrations = [
            SchemaMigration {
                version: 2,
                apply: migration_v2,
            },
            SchemaMigration {
                version: 3,
                apply: migration_v3_blocked,
            },
        ];

        let error = run_migrations_to(&conn, 3, &migrations).unwrap_err();
        assert!(
            matches!(&error, DbError::MigrationFailed(message) if message.contains("schema migration 3")),
            "unexpected error: {error}"
        );
        assert_eq!(read_user_version(&conn).unwrap(), 2);
        assert!(table_exists(&conn, "v2_probe").unwrap());
        assert!(!table_exists(&conn, "v3_created").unwrap());

        conn.execute_batch("DROP TABLE v3_blocker;").unwrap();
        run_migrations_to(&conn, 3, &migrations).unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), 3);
        assert!(table_exists(&conn, "v3_created").unwrap());
    }

    #[test]
    fn versioned_migrations_require_every_version_in_order() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        let migrations = [SchemaMigration {
            version: 2,
            apply: migration_v2,
        }];

        let error = run_migrations_to(&conn, 3, &migrations).unwrap_err();
        assert!(
            matches!(&error, DbError::MigrationFailed(message) if message.contains("version 3")),
            "unexpected error: {error}"
        );
        assert_eq!(
            read_user_version(&conn).unwrap(),
            2,
            "versions before the missing step stay committed"
        );
    }

    #[test]
    fn versioned_migrations_cover_every_version_after_the_baseline() {
        let provided: Vec<u32> = VERSION_MIGRATIONS
            .iter()
            .map(|migration| migration.version)
            .collect();
        let mut expected = Vec::new();
        let mut version = BASELINE_SCHEMA_VERSION + 1;
        while version <= CURRENT_SCHEMA_VERSION {
            expected.push(version);
            version += 1;
        }
        assert_eq!(
            provided, expected,
            "VERSION_MIGRATIONS must list each version after the baseline exactly once, in order"
        );
    }

    #[test]
    fn baseline_failure_keeps_version_zero_and_retry_resumes_without_losing_data() {
        let conn = Connection::open_in_memory().unwrap();
        // Force the baseline to fail midway through the independently committed
        // steps: the earlier creates/alters have already succeeded here.
        conn.execute_batch("CREATE TABLE idx_session_summaries_failure_kind (blocker TEXT);")
            .unwrap();

        let error = run_migrations(&conn).unwrap_err();
        assert!(
            matches!(error, DbError::MigrationFailed(_)),
            "expected MigrationFailed, got: {error}"
        );
        assert_eq!(read_user_version(&conn).unwrap(), 0);
        conn.execute(
            "INSERT INTO workspaces (id, name, created_at, updated_at)
             VALUES ('survivor', 'Survivor', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();

        conn.execute_batch("DROP TABLE idx_session_summaries_failure_kind;")
            .unwrap();
        run_migrations(&conn).unwrap();

        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        let name: String = conn
            .query_row(
                "SELECT name FROM workspaces WHERE id = 'survivor'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            name, "Survivor",
            "data created after the partial baseline must survive retry"
        );
        assert!(column_exists(&conn, "workspaces", "ssl_proxying").unwrap());
    }

    #[test]
    fn baseline_failure_survives_a_connection_reopen_and_the_next_open_completes() {
        let directory = std::env::temp_dir().join(format!(
            "aiproxy_schema_reopen_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let db_path = directory.join("aiproxy.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch("CREATE TABLE idx_session_summaries_failure_kind (blocker TEXT);")
                .unwrap();
        }

        let error = crate::connection::open_database_in(&directory).unwrap_err();
        assert!(
            matches!(error, DbError::MigrationFailed(_)),
            "expected MigrationFailed from the first open, got: {error}"
        );

        {
            let conn = Connection::open(&db_path).unwrap();
            assert_eq!(read_user_version(&conn).unwrap(), 0);
            conn.execute(
                "INSERT INTO workspaces (id, name, created_at, updated_at)
                 VALUES ('reopened', 'Reopened', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
            conn.execute_batch("DROP TABLE idx_session_summaries_failure_kind;")
                .unwrap();
        }

        let conn = crate::connection::open_database_in(&directory).unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        let name: String = conn
            .query_row(
                "SELECT name FROM workspaces WHERE id = 'reopened'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(name, "Reopened");
        drop(conn);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn legacy_unversioned_database_upgrades_to_current_and_preserves_body_references() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(CREATE_TABLES).unwrap();
        seed_session_summary(&conn, "legacy");
        conn.execute(
            "INSERT INTO session_details
                (id, session_summary_id, request_body_ref, response_body_ref)
             VALUES ('detail-legacy', 'legacy', 'bodies/legacy/request.body', 'bodies/legacy/response.body')",
            [],
        )
        .unwrap();
        assert_eq!(read_user_version(&conn).unwrap(), 0);

        run_migrations(&conn).unwrap();

        assert_eq!(read_user_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        let refs: (String, String) = conn
            .query_row(
                "SELECT request_body_ref, response_body_ref FROM session_details
                 WHERE session_summary_id = 'legacy'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            refs,
            (
                "bodies/legacy/request.body".to_string(),
                "bodies/legacy/response.body".to_string()
            )
        );
        assert!(crate::session_completion::is_session_completed(&conn, "legacy").unwrap());
    }

    #[test]
    fn versioned_database_skips_baseline_replay() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
            .unwrap();

        run_migrations(&conn).unwrap();

        assert!(
            !table_exists(&conn, "session_summaries").unwrap(),
            "a database already stamped with the current version must not replay the baseline"
        );
    }
}
