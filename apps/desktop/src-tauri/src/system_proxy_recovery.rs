use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::{
    bootstrap::AppState,
    system_proxy::{restore_system_proxy, SystemProxySnapshot},
};

const RECOVERY_FILE_NAME: &str = "pending-system-proxy-snapshot.json";
const RECOVERY_SCHEMA_VERSION: u32 = 1;
/// Tolerated clock skew when validating `captured_at`. The same machine writes
/// and reads the file; a whole day of slack covers clock corrections across a
/// reboot, while a timestamp further in the future is clearly corrupt/tampered
/// and must not overwrite the user's settings.
const MAX_FUTURE_CAPTURED_AT_SKEW_MINUTES: i64 = 24 * 60;
/// Marker platform used when a restored snapshot's file could not be deleted:
/// replacing it with this record makes startup skip the file instead of
/// restoring a snapshot whose OS settings were already restored.
const INVALIDATED_PLATFORM: &str = "invalidated";

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingSystemProxySnapshot {
    active_workspace_id: Option<String>,
    captured_at: String,
    platform: String,
    schema_version: u32,
    snapshot: SystemProxySnapshot,
}

/// First-stage parse: metadata is validated BEFORE the platform-specific
/// snapshot payload is decoded, so a corrupt or future record can never reach
/// `restore_system_proxy` and tests can exercise metadata rejection with any
/// snapshot payload.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingSnapshotEnvelope {
    captured_at: String,
    platform: String,
    schema_version: u32,
    snapshot: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingSnapshotMetadataError {
    /// A previously restored snapshot file that could not be deleted was
    /// replaced with this marker; it must be ignored silently.
    Invalidated,
    UnsupportedSchema {
        found: u32,
    },
    PlatformMismatch {
        found: String,
    },
    InvalidCapturedAt {
        captured_at: String,
    },
    FutureCapturedAt {
        captured_at: String,
    },
}

impl PendingSnapshotMetadataError {
    fn reason(&self) -> &'static str {
        match self {
            Self::Invalidated => "invalidated",
            Self::UnsupportedSchema { .. } => "unsupported_schema_version",
            Self::PlatformMismatch { .. } => "platform_mismatch",
            Self::InvalidCapturedAt { .. } => "invalid_captured_at",
            Self::FutureCapturedAt { .. } => "captured_at_in_future",
        }
    }

    fn message(&self) -> String {
        match self {
            Self::Invalidated => {
                "pending system proxy snapshot was invalidated after a successful restore".to_string()
            }
            Self::UnsupportedSchema { found } => format!(
                "pending system proxy snapshot is incompatible with this app build (schema version {found}, expected {RECOVERY_SCHEMA_VERSION})"
            ),
            Self::PlatformMismatch { found } => format!(
                "pending system proxy snapshot is incompatible with this app build (platform {found}, current {})",
                current_platform()
            ),
            Self::InvalidCapturedAt { captured_at } => format!(
                "pending system proxy snapshot has an invalid captured_at timestamp ({captured_at})"
            ),
            Self::FutureCapturedAt { captured_at } => format!(
                "pending system proxy snapshot has a captured_at timestamp in the future ({captured_at}); refusing to restore it"
            ),
        }
    }
}

/// Validate the recovery record metadata before touching the OS proxy.
///
/// Rejects:
/// * the invalidation marker,
/// * a schema version other than [`RECOVERY_SCHEMA_VERSION`],
/// * records written on another platform,
/// * malformed `captured_at`, or one more than
///   [`MAX_FUTURE_CAPTURED_AT_SKEW_MINUTES`] ahead of `now`.
fn validate_pending_snapshot_metadata(
    expected_platform: &str,
    expected_schema_version: u32,
    platform: &str,
    schema_version: u32,
    captured_at: &str,
    now: DateTime<Utc>,
) -> Result<(), PendingSnapshotMetadataError> {
    if platform == INVALIDATED_PLATFORM {
        return Err(PendingSnapshotMetadataError::Invalidated);
    }
    if schema_version != expected_schema_version {
        return Err(PendingSnapshotMetadataError::UnsupportedSchema {
            found: schema_version,
        });
    }
    if platform != expected_platform {
        return Err(PendingSnapshotMetadataError::PlatformMismatch {
            found: platform.to_string(),
        });
    }

    let captured = DateTime::parse_from_rfc3339(captured_at)
        .map_err(|_| PendingSnapshotMetadataError::InvalidCapturedAt {
            captured_at: captured_at.to_string(),
        })?
        .with_timezone(&Utc);
    let latest_allowed = now + Duration::minutes(MAX_FUTURE_CAPTURED_AT_SKEW_MINUTES);
    if captured > latest_allowed {
        return Err(PendingSnapshotMetadataError::FutureCapturedAt {
            captured_at: captured_at.to_string(),
        });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingRecoveryOutcome {
    /// No pending file exists.
    NoSnapshot,
    /// The record was unreadable, corrupt, invalidated, or incompatible. The
    /// OS proxy was NOT touched.
    Rejected,
    /// The snapshot was restored. The caller clears the pending file.
    Restored { captured_at: String },
    /// Restore failed; the snapshot is kept in memory and on disk for retry.
    RestoreFailed,
}

pub fn persist_pending_snapshot(
    app: &AppHandle,
    active_workspace_id: Option<String>,
    snapshot: &SystemProxySnapshot,
) -> Result<(), String> {
    let path = recovery_file_path(app)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create recovery directory: {error}"))?;
    }

    let record = PendingSystemProxySnapshot {
        active_workspace_id,
        captured_at: Utc::now().to_rfc3339(),
        platform: current_platform().to_string(),
        schema_version: RECOVERY_SCHEMA_VERSION,
        snapshot: snapshot.clone(),
    };
    let json = serde_json::to_string_pretty(&record)
        .map_err(|error| format!("failed to serialize system proxy recovery snapshot: {error}"))?;

    // L8: write atomically (temp file in the same directory + rename). A plain
    // fs::write truncates-then-writes; if the process is killed mid-write (or
    // the disk fills / power drops) the recovery file is left truncated, so the
    // next launch cannot parse it and the user's system proxy is left pointing
    // at the dead AIProxy port. Atomic write ensures the file is either the
    // previous complete snapshot or the new one — never a torn mix. This is the
    // load-bearing piece of the A8 crash-recovery story (see ADR-004).
    write_atomic(&path, json.as_bytes())
        .map_err(|error| format!("failed to write system proxy recovery snapshot: {error}"))?;

    tracing::info!(
        component = "desktop.system_proxy_recovery",
        event = "pending_snapshot_persisted",
        path = %path.display(),
        "pending_snapshot_persisted"
    );

    Ok(())
}

/// Write `contents` to `path` atomically: write to a temp file in the same
/// directory, then rename over the target. `std::fs::rename` is atomic on POSIX
/// and uses `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING` on Windows, so the
/// destination is never observed in a half-written state. The temp file is
/// cleaned up if the rename fails.
fn write_atomic(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let directory = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
    })?;
    // Use a unique temp name to avoid collisions between concurrent writers.
    let temp_path = directory.join(format!(
        ".{}-{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("recovery"),
        std::process::id(),
    ));
    if let Err(error) = fs::write(&temp_path, contents) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    if let Err(error) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    Ok(())
}

fn invalidated_pending_snapshot_json() -> String {
    serde_json::json!({
        "capturedAt": "1970-01-01T00:00:00Z",
        "platform": INVALIDATED_PLATFORM,
        "schemaVersion": 0,
        "snapshot": serde_json::Value::Null,
    })
    .to_string()
}

/// Overwrite the pending file with an invalidation marker. Used only when
/// deleting a snapshot whose OS settings were already restored fails: startup
/// then ignores the marker instead of restoring the stale snapshot over later
/// user changes.
fn invalidate_pending_snapshot_at(path: &Path) -> Result<(), String> {
    write_atomic(path, invalidated_pending_snapshot_json().as_bytes())
        .map_err(|error| format!("failed to invalidate system proxy recovery snapshot: {error}"))?;
    tracing::warn!(
        component = "desktop.system_proxy_recovery",
        event = "pending_snapshot_invalidated",
        path = %path.display(),
        "pending_snapshot_invalidated"
    );
    Ok(())
}

fn clear_pending_snapshot_at(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => {
            tracing::info!(
                component = "desktop.system_proxy_recovery",
                event = "pending_snapshot_cleared",
                path = %path.display(),
                "pending_snapshot_cleared"
            );
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(remove_error) => {
            // The snapshot's OS settings were already restored. Never leave a
            // still-restorable snapshot behind if deleting the file failed, or
            // the next launch could overwrite the user's later proxy changes.
            invalidate_pending_snapshot_at(path).map_err(|invalidate_error| {
                format!(
                    "failed to clear system proxy recovery snapshot: {remove_error}; {invalidate_error}"
                )
            })
        }
    }
}

pub fn clear_pending_snapshot(app: &AppHandle) -> Result<(), String> {
    let path = recovery_file_path(app)?;
    clear_pending_snapshot_at(&path)
}

/// Outcome of the shared recovery core plus the state effects the normal
/// startup path still needs to apply. The database-unavailable path ignores
/// the state fields because no `AppState` exists.
#[derive(Debug)]
struct PendingRecoveryReport {
    outcome: PendingRecoveryOutcome,
    warning: Option<String>,
    retained_snapshot: Option<SystemProxySnapshot>,
}

fn pending_recovery_report(
    outcome: PendingRecoveryOutcome,
    warning: Option<String>,
    retained_snapshot: Option<SystemProxySnapshot>,
) -> PendingRecoveryReport {
    PendingRecoveryReport {
        outcome,
        warning,
        retained_snapshot,
    }
}

/// Shared recovery core, independent of `AppState`. Both the normal startup
/// path and the database-open-failure fallback use this exact parsing,
/// metadata validation and platform restore sequence; only the state adapter
/// differs. Logs are emitted here for both callers.
fn run_pending_snapshot_recovery<F>(
    path: &Path,
    platform: &str,
    schema_version: u32,
    now: DateTime<Utc>,
    restore: F,
) -> PendingRecoveryReport
where
    F: FnOnce(&SystemProxySnapshot) -> Result<(), String>,
{
    let json = match fs::read_to_string(path) {
        Ok(json) => json,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return pending_recovery_report(PendingRecoveryOutcome::NoSnapshot, None, None);
        }
        Err(error) => {
            let message = format!("failed to read pending system proxy snapshot: {error}");
            tracing::error!(
                component = "desktop.system_proxy_recovery",
                event = "pending_snapshot_read_failed",
                error = %message,
                "pending_snapshot_read_failed"
            );
            return pending_recovery_report(PendingRecoveryOutcome::Rejected, Some(message), None);
        }
    };

    let envelope: PendingSnapshotEnvelope = match serde_json::from_str(&json) {
        Ok(envelope) => envelope,
        Err(error) => {
            let message = format!("failed to parse pending system proxy snapshot: {error}");
            tracing::error!(
                component = "desktop.system_proxy_recovery",
                event = "pending_snapshot_parse_failed",
                error = %message,
                "pending_snapshot_parse_failed"
            );
            return pending_recovery_report(PendingRecoveryOutcome::Rejected, Some(message), None);
        }
    };

    if let Err(rejection) = validate_pending_snapshot_metadata(
        platform,
        schema_version,
        &envelope.platform,
        envelope.schema_version,
        &envelope.captured_at,
        now,
    ) {
        if rejection == PendingSnapshotMetadataError::Invalidated {
            tracing::info!(
                component = "desktop.system_proxy_recovery",
                event = "pending_snapshot_invalidated_skipped",
                "pending_snapshot_invalidated_skipped"
            );
            return pending_recovery_report(PendingRecoveryOutcome::Rejected, None, None);
        }

        let message = rejection.message();
        tracing::warn!(
            component = "desktop.system_proxy_recovery",
            event = "pending_snapshot_incompatible",
            platform = %envelope.platform,
            schema_version = envelope.schema_version,
            captured_at = %envelope.captured_at,
            reason = rejection.reason(),
            error = %message,
            "pending_snapshot_incompatible"
        );
        return pending_recovery_report(PendingRecoveryOutcome::Rejected, Some(message), None);
    }

    let snapshot: SystemProxySnapshot = match serde_json::from_value(envelope.snapshot) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let message = format!("failed to parse pending system proxy snapshot: {error}");
            tracing::error!(
                component = "desktop.system_proxy_recovery",
                event = "pending_snapshot_parse_failed",
                error = %message,
                "pending_snapshot_parse_failed"
            );
            return pending_recovery_report(PendingRecoveryOutcome::Rejected, Some(message), None);
        }
    };

    match restore(&snapshot) {
        Ok(()) => {
            tracing::info!(
                component = "desktop.system_proxy_recovery",
                event = "pending_snapshot_restored",
                captured_at = %envelope.captured_at,
                "pending_snapshot_restored"
            );
            pending_recovery_report(
                PendingRecoveryOutcome::Restored {
                    captured_at: envelope.captured_at,
                },
                None,
                None,
            )
        }
        Err(error) => {
            tracing::error!(
                component = "desktop.system_proxy_recovery",
                event = "pending_snapshot_restore_failed",
                error = %error,
                "pending_snapshot_restore_failed"
            );
            pending_recovery_report(
                PendingRecoveryOutcome::RestoreFailed,
                Some(error),
                Some(snapshot),
            )
        }
    }
}

fn apply_pending_recovery_report(
    state: &Arc<AppState>,
    report: PendingRecoveryReport,
) -> PendingRecoveryOutcome {
    let PendingRecoveryReport {
        outcome,
        warning,
        retained_snapshot,
    } = report;
    match &outcome {
        PendingRecoveryOutcome::Restored { .. } => {
            state.set_system_proxy_enabled(false);
            state.set_system_proxy_recovery_warning(None);
        }
        PendingRecoveryOutcome::RestoreFailed => {
            if let Some(snapshot) = retained_snapshot {
                state.store_system_proxy_snapshot(snapshot);
            }
            state.set_system_proxy_enabled(true);
            state.set_system_proxy_recovery_warning(warning);
        }
        _ => {
            if let Some(warning) = warning {
                state.set_system_proxy_recovery_warning(Some(warning));
            }
        }
    }
    outcome
}

/// Startup recovery core used by tests: split from the Tauri entry point so
/// tests can use a temp file, a fixed clock and a fake restore callback
/// without an `AppHandle` or real OS proxy writes.
#[cfg(test)]
fn restore_pending_snapshot_from_path<F>(
    path: &Path,
    platform: &str,
    schema_version: u32,
    now: DateTime<Utc>,
    state: &Arc<AppState>,
    restore: F,
) -> PendingRecoveryOutcome
where
    F: FnOnce(&SystemProxySnapshot) -> Result<(), String>,
{
    let report = run_pending_snapshot_recovery(path, platform, schema_version, now, restore);
    apply_pending_recovery_report(state, report)
}

/// Clear the pending snapshot after a successful restore, using the existing
/// delete-or-invalidate semantics and logging failures without changing a
/// successful restore outcome.
fn clear_restored_snapshot_at(path: &Path) {
    if let Err(error) = clear_pending_snapshot_at(path) {
        tracing::warn!(
            component = "desktop.system_proxy_recovery",
            event = "pending_snapshot_clear_failed",
            error = %error,
            "pending_snapshot_clear_failed"
        );
    }
}

pub fn restore_pending_snapshot_on_startup(app: &AppHandle, state: &Arc<AppState>) {
    let path = match recovery_file_path(app) {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(
                component = "desktop.system_proxy_recovery",
                event = "recovery_path_unavailable",
                error = %error,
                "recovery_path_unavailable"
            );
            return;
        }
    };

    let report = run_pending_snapshot_recovery(
        &path,
        current_platform(),
        RECOVERY_SCHEMA_VERSION,
        Utc::now(),
        restore_system_proxy,
    );
    let outcome = apply_pending_recovery_report(state, report);

    if matches!(outcome, PendingRecoveryOutcome::Restored { .. }) {
        clear_restored_snapshot_at(&path);
    }
}

/// Recover the pending system proxy snapshot when the database could not be
/// opened and no `AppState` exists. The caller must already hold the desktop
/// data-directory ownership; this path never opens or migrates the database and
/// uses the same `app_data_dir` snapshot location as normal startup.
pub(crate) fn recover_pending_snapshot_without_state(app: &AppHandle) {
    let app_data_dir = match app.path().app_data_dir() {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(
                component = "desktop.system_proxy_recovery",
                event = "recovery_path_unavailable",
                error = %format!("failed to resolve app data directory: {error}"),
                "recovery_path_unavailable"
            );
            return;
        }
    };
    recover_pending_snapshot_without_state_at(
        &app_data_dir,
        current_platform(),
        RECOVERY_SCHEMA_VERSION,
        Utc::now(),
        restore_system_proxy,
    );
}

/// Path-explicit independent recovery entry used by tests with a fake platform
/// backend and a real temporary app-data directory.
pub(crate) fn recover_pending_snapshot_without_state_at<F>(
    app_data_dir: &Path,
    platform: &str,
    schema_version: u32,
    now: DateTime<Utc>,
    restore: F,
) -> PendingRecoveryOutcome
where
    F: FnOnce(&SystemProxySnapshot) -> Result<(), String>,
{
    let path = recovery_file_path_in(app_data_dir);
    let report = run_pending_snapshot_recovery(&path, platform, schema_version, now, restore);
    let outcome = report.outcome;
    match &outcome {
        PendingRecoveryOutcome::NoSnapshot => {
            tracing::info!(
                component = "desktop.system_proxy_recovery",
                event = "database_failure_recovery_no_snapshot",
                path = %path.display(),
                "database_failure_recovery_no_snapshot"
            );
        }
        PendingRecoveryOutcome::Rejected => {
            tracing::warn!(
                component = "desktop.system_proxy_recovery",
                event = "database_failure_recovery_rejected",
                path = %path.display(),
                "database_failure_recovery_rejected"
            );
        }
        PendingRecoveryOutcome::Restored { captured_at } => {
            tracing::info!(
                component = "desktop.system_proxy_recovery",
                event = "database_failure_recovery_restored",
                captured_at = %captured_at,
                "database_failure_recovery_restored"
            );
            clear_restored_snapshot_at(&path);
        }
        PendingRecoveryOutcome::RestoreFailed => {
            tracing::error!(
                component = "desktop.system_proxy_recovery",
                event = "database_failure_recovery_failed",
                path = %path.display(),
                "database_failure_recovery_failed"
            );
        }
    }
    outcome
}

fn recovery_file_path_in(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(RECOVERY_FILE_NAME)
}

fn recovery_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|path| recovery_file_path_in(&path))
        .map_err(|error| format!("failed to resolve app data directory: {error}"))
}

fn current_platform() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        "unsupported"
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    };

    use aiproxy_db::body_store::BodyStore;

    use super::*;

    // Minimal platform-valid snapshot payloads. Tests only feed them to a fake
    // restore callback, so no real OS state is touched.
    #[cfg(target_os = "windows")]
    const SAMPLE_SNAPSHOT_JSON: &str = r#"{"auto_config_url":null,"auto_detect":null,"proxy_enable":0,"proxy_override":null,"proxy_server":null}"#;
    #[cfg(target_os = "linux")]
    const SAMPLE_SNAPSHOT_JSON: &str = r#"{"desktop":"Kde","gnome":null,"kde":null}"#;
    #[cfg(target_os = "macos")]
    const SAMPLE_SNAPSHOT_JSON: &str = r#"{"services":[]}"#;

    fn empty_state() -> (Arc<AppState>, PathBuf) {
        let conn = aiproxy_db::rusqlite::Connection::open_in_memory().unwrap();
        aiproxy_db::schema::run_migrations(&conn).unwrap();
        let body_store_dir =
            std::env::temp_dir().join(format!("aiproxy-recovery-body-{}", uuid::Uuid::new_v4()));
        let body_store = Arc::new(BodyStore::new(body_store_dir.clone()));
        body_store.ensure_dir().unwrap();
        (
            Arc::new(AppState::new(Arc::new(Mutex::new(conn)), body_store)),
            body_store_dir,
        )
    }

    fn pending_record_json(
        captured_at: &str,
        platform: &str,
        schema_version: u32,
        snapshot: serde_json::Value,
    ) -> String {
        serde_json::json!({
            "activeWorkspaceId": null,
            "capturedAt": captured_at,
            "platform": platform,
            "schemaVersion": schema_version,
            "snapshot": snapshot,
        })
        .to_string()
    }

    fn sample_snapshot_value() -> serde_json::Value {
        serde_json::from_str(SAMPLE_SNAPSHOT_JSON).expect("sample snapshot is valid JSON")
    }

    fn valid_record_json(captured_at: &str) -> String {
        pending_record_json(
            captured_at,
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            sample_snapshot_value(),
        )
    }

    #[test]
    fn metadata_validation_accepts_current_schema_and_recent_timestamp() {
        let now = Utc::now();
        assert!(validate_pending_snapshot_metadata(
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            &now.to_rfc3339(),
            now,
        )
        .is_ok());
        // Small clock skew into the future is tolerated.
        assert!(validate_pending_snapshot_metadata(
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            &(now + Duration::minutes(5)).to_rfc3339(),
            now,
        )
        .is_ok());
    }

    #[test]
    fn metadata_validation_rejects_platform_schema_and_timestamps() {
        let now = Utc::now();
        let current = now.to_rfc3339();

        assert_eq!(
            validate_pending_snapshot_metadata(
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                "not-current-platform",
                1,
                &current,
                now
            ),
            Err(PendingSnapshotMetadataError::PlatformMismatch {
                found: "not-current-platform".to_string()
            })
        );
        assert_eq!(
            validate_pending_snapshot_metadata(
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                current_platform(),
                999,
                &current,
                now
            ),
            Err(PendingSnapshotMetadataError::UnsupportedSchema { found: 999 })
        );
        assert!(matches!(
            validate_pending_snapshot_metadata(
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                "not-a-timestamp",
                now
            ),
            Err(PendingSnapshotMetadataError::InvalidCapturedAt { .. })
        ));
        assert!(matches!(
            validate_pending_snapshot_metadata(
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                "",
                now
            ),
            Err(PendingSnapshotMetadataError::InvalidCapturedAt { .. })
        ));

        let far_future = now + Duration::minutes(MAX_FUTURE_CAPTURED_AT_SKEW_MINUTES + 1);
        assert!(matches!(
            validate_pending_snapshot_metadata(
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                &far_future.to_rfc3339(),
                now
            ),
            Err(PendingSnapshotMetadataError::FutureCapturedAt { .. })
        ));
    }

    #[test]
    fn future_snapshot_is_rejected_without_restore_or_state_change() {
        let (state, body_dir) = empty_state();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RECOVERY_FILE_NAME);
        let now = Utc::now();
        let far_future = now + Duration::minutes(MAX_FUTURE_CAPTURED_AT_SKEW_MINUTES + 5);
        fs::write(&path, valid_record_json(&far_future.to_rfc3339())).unwrap();

        let restore_called = AtomicBool::new(false);
        let outcome = restore_pending_snapshot_from_path(
            &path,
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            now,
            &state,
            |_| {
                restore_called.store(true, Ordering::SeqCst);
                Ok(())
            },
        );

        assert_eq!(outcome, PendingRecoveryOutcome::Rejected);
        assert!(
            !restore_called.load(Ordering::SeqCst),
            "a future captured_at must never reach restore_system_proxy"
        );
        assert!(!state.has_system_proxy_snapshot());
        assert!(!state.read_status().system_proxy_enabled);
        assert!(state
            .read_status()
            .system_proxy_recovery_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("captured_at")));
        assert!(
            path.exists(),
            "rejected snapshots stay on disk for inspection"
        );

        let _ = fs::remove_dir_all(body_dir);
    }

    #[test]
    fn incompatible_platform_and_schema_are_rejected_without_restore() {
        let now = Utc::now();
        for content in [
            pending_record_json(
                &now.to_rfc3339(),
                "definitely-not-this-platform",
                RECOVERY_SCHEMA_VERSION,
                sample_snapshot_value(),
            ),
            pending_record_json(
                &now.to_rfc3339(),
                current_platform(),
                RECOVERY_SCHEMA_VERSION + 1,
                sample_snapshot_value(),
            ),
        ] {
            let (state, body_dir) = empty_state();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(RECOVERY_FILE_NAME);
            fs::write(&path, content).unwrap();

            let restore_called = AtomicBool::new(false);
            let outcome = restore_pending_snapshot_from_path(
                &path,
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                now,
                &state,
                |_| {
                    restore_called.store(true, Ordering::SeqCst);
                    Ok(())
                },
            );

            assert_eq!(outcome, PendingRecoveryOutcome::Rejected);
            assert!(
                !restore_called.load(Ordering::SeqCst),
                "incompatible metadata must never reach restore_system_proxy"
            );
            assert!(!state.has_system_proxy_snapshot());
            assert!(state
                .read_status()
                .system_proxy_recovery_warning
                .as_deref()
                .is_some_and(|warning| warning.contains("incompatible")));

            let _ = fs::remove_dir_all(body_dir);
        }
    }

    #[test]
    fn corrupt_or_invalid_timestamp_snapshot_is_rejected_without_restore() {
        let now = Utc::now();
        for content in [
            "{not valid json".to_string(),
            pending_record_json(
                "not-a-timestamp",
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                sample_snapshot_value(),
            ),
            pending_record_json(
                &now.to_rfc3339(),
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                serde_json::json!({"wrong": "shape"}),
            ),
        ] {
            let (state, body_dir) = empty_state();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(RECOVERY_FILE_NAME);
            fs::write(&path, content).unwrap();

            let restore_called = AtomicBool::new(false);
            let outcome = restore_pending_snapshot_from_path(
                &path,
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                now,
                &state,
                |_| {
                    restore_called.store(true, Ordering::SeqCst);
                    Ok(())
                },
            );

            assert_eq!(outcome, PendingRecoveryOutcome::Rejected);
            assert!(!restore_called.load(Ordering::SeqCst));
            assert!(!state.has_system_proxy_snapshot());
            assert!(state.read_status().system_proxy_recovery_warning.is_some());

            let _ = fs::remove_dir_all(body_dir);
        }
    }

    #[test]
    fn valid_snapshot_restores_and_clears_recovery_warning() {
        let (state, body_dir) = empty_state();
        state.set_system_proxy_recovery_warning(Some("old warning".to_string()));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RECOVERY_FILE_NAME);
        let now = Utc::now();
        fs::write(&path, valid_record_json(&now.to_rfc3339())).unwrap();

        let restore_called = AtomicBool::new(false);
        let outcome = restore_pending_snapshot_from_path(
            &path,
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            now,
            &state,
            |_| {
                restore_called.store(true, Ordering::SeqCst);
                Ok(())
            },
        );

        assert_eq!(
            outcome,
            PendingRecoveryOutcome::Restored {
                captured_at: now.to_rfc3339()
            }
        );
        assert!(restore_called.load(Ordering::SeqCst));
        assert!(!state.read_status().system_proxy_enabled);
        assert!(state.read_status().system_proxy_recovery_warning.is_none());
        assert!(!state.has_system_proxy_snapshot());

        clear_pending_snapshot_at(&path).expect("clear succeeds");
        assert!(!path.exists());
        assert_eq!(
            restore_pending_snapshot_from_path(
                &path,
                current_platform(),
                RECOVERY_SCHEMA_VERSION,
                now,
                &state,
                |_| panic!("missing file must not restore"),
            ),
            PendingRecoveryOutcome::NoSnapshot
        );

        let _ = fs::remove_dir_all(body_dir);
    }

    #[test]
    fn restore_failure_keeps_snapshot_in_memory_and_on_disk() {
        let (state, body_dir) = empty_state();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RECOVERY_FILE_NAME);
        let now = Utc::now();
        fs::write(&path, valid_record_json(&now.to_rfc3339())).unwrap();

        let outcome = restore_pending_snapshot_from_path(
            &path,
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            now,
            &state,
            |_| Err("restore exploded".to_string()),
        );

        assert_eq!(outcome, PendingRecoveryOutcome::RestoreFailed);
        assert!(state.has_system_proxy_snapshot());
        assert!(state.read_status().system_proxy_enabled);
        assert!(state
            .read_status()
            .system_proxy_recovery_warning
            .as_deref()
            .is_some_and(|warning| warning.contains("restore exploded")));
        assert!(path.exists(), "pending snapshot must stay for a retry");

        let _ = fs::remove_dir_all(body_dir);
    }

    #[test]
    fn invalidated_marker_is_ignored_without_restore_or_warning() {
        let (state, body_dir) = empty_state();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RECOVERY_FILE_NAME);
        invalidate_pending_snapshot_at(&path).expect("invalidation writes the marker");
        assert!(path.exists());

        let restore_called = AtomicBool::new(false);
        let outcome = restore_pending_snapshot_from_path(
            &path,
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            Utc::now(),
            &state,
            |_| {
                restore_called.store(true, Ordering::SeqCst);
                Ok(())
            },
        );

        assert_eq!(outcome, PendingRecoveryOutcome::Rejected);
        assert!(!restore_called.load(Ordering::SeqCst));
        assert!(state.read_status().system_proxy_recovery_warning.is_none());

        let _ = fs::remove_dir_all(body_dir);
    }

    #[test]
    fn recovery_file_path_in_is_the_single_snapshot_path_helper() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            recovery_file_path_in(dir.path()),
            dir.path().join(RECOVERY_FILE_NAME)
        );
    }

    #[test]
    fn database_failure_recovery_uses_app_data_dir_and_clears_only_the_restored_snapshot() {
        let app_data_dir = tempfile::tempdir().unwrap();
        let database_dir = tempfile::tempdir().unwrap();
        let app_snapshot_path = recovery_file_path_in(app_data_dir.path());
        let database_snapshot_path = recovery_file_path_in(database_dir.path());
        let now = Utc::now();
        fs::write(&app_snapshot_path, valid_record_json(&now.to_rfc3339())).unwrap();
        // A decoy in the SQLite directory must not be read or removed.
        fs::write(
            &database_snapshot_path,
            valid_record_json(&now.to_rfc3339()),
        )
        .unwrap();

        let restore_called = AtomicBool::new(false);
        let outcome = recover_pending_snapshot_without_state_at(
            app_data_dir.path(),
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            now,
            |_| {
                restore_called.store(true, Ordering::SeqCst);
                Ok(())
            },
        );

        assert!(matches!(outcome, PendingRecoveryOutcome::Restored { .. }));
        assert!(restore_called.load(Ordering::SeqCst));
        assert!(
            !app_snapshot_path.exists(),
            "the restored app_data_dir snapshot must be cleared"
        );
        assert!(
            database_snapshot_path.exists(),
            "the SQLite directory is not the snapshot location and must be untouched"
        );
    }

    #[test]
    fn database_failure_recovery_without_a_snapshot_or_with_corrupt_json_never_calls_restore() {
        let app_data_dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let restore_called = AtomicBool::new(false);
        let outcome = recover_pending_snapshot_without_state_at(
            app_data_dir.path(),
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            now,
            |_| {
                restore_called.store(true, Ordering::SeqCst);
                Ok(())
            },
        );
        assert_eq!(outcome, PendingRecoveryOutcome::NoSnapshot);
        assert!(!restore_called.load(Ordering::SeqCst));

        let path = recovery_file_path_in(app_data_dir.path());
        fs::write(&path, "{not valid json").unwrap();
        let outcome = recover_pending_snapshot_without_state_at(
            app_data_dir.path(),
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            now,
            |_| {
                restore_called.store(true, Ordering::SeqCst);
                Ok(())
            },
        );
        assert_eq!(outcome, PendingRecoveryOutcome::Rejected);
        assert!(!restore_called.load(Ordering::SeqCst));
        assert!(path.exists(), "rejected snapshots stay for inspection");
    }

    #[test]
    fn database_failure_recovery_keeps_the_snapshot_when_the_platform_restore_fails() {
        let app_data_dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let path = recovery_file_path_in(app_data_dir.path());
        fs::write(&path, valid_record_json(&now.to_rfc3339())).unwrap();
        let restore_called = AtomicBool::new(false);

        let outcome = recover_pending_snapshot_without_state_at(
            app_data_dir.path(),
            current_platform(),
            RECOVERY_SCHEMA_VERSION,
            now,
            |_| {
                restore_called.store(true, Ordering::SeqCst);
                Err("platform restore failed".to_string())
            },
        );

        assert_eq!(outcome, PendingRecoveryOutcome::RestoreFailed);
        assert!(restore_called.load(Ordering::SeqCst));
        assert!(
            path.exists(),
            "a failed platform restore must keep the snapshot for the next launch"
        );
    }
}
