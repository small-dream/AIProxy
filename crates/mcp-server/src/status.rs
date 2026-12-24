use std::io::{self, Write};
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::Deserialize;

pub const STATUS_FILE_NAME: &str = "agent-status.json";
const STALE_AFTER_SECONDS: i64 = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureStatus {
    pub status: &'static str,
    pub updated_at: Option<String>,
    /// Desktop process only, independent of standalone capture.
    pub app_running: bool,
    pub proxy_url: Option<String>,
    /// Present only for a run started by the standalone capture process.
    pub run_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusFile {
    runtime_kind: Option<String>,
    #[serde(default)]
    app_running: bool,
    #[serde(default)]
    capturing: bool,
    updated_at: Option<String>,
    proxy_url: Option<String>,
    run_id: Option<String>,
}

/// Read the capture heartbeat. A missing, unreadable or stale file is `unknown`.
/// Desktop capture requires a running app; standalone capture has no desktop.
pub fn read_capture_status(data_dir: &Path) -> CaptureStatus {
    let path = data_dir.join(STATUS_FILE_NAME);
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return CaptureStatus {
            status: "unknown",
            updated_at: None,
            app_running: false,
            proxy_url: None,
            run_id: None,
        };
    };
    let Ok(file) = serde_json::from_str::<StatusFile>(&contents) else {
        return CaptureStatus {
            status: "unknown",
            updated_at: None,
            app_running: false,
            proxy_url: None,
            run_id: None,
        };
    };
    let updated_at = file.updated_at.clone();
    if !is_fresh(file.updated_at.as_deref()) {
        return CaptureStatus {
            status: "unknown",
            updated_at,
            app_running: false,
            proxy_url: None,
            run_id: file.run_id,
        };
    }
    // Older standalone writers set appRunning=true and omitted runtimeKind.
    let headless = file.runtime_kind.as_deref() == Some("headless")
        || aiproxy_db::connection::is_headless_dir(data_dir);
    let status = if (headless || file.app_running) && file.capturing {
        "running"
    } else {
        "stopped"
    };
    CaptureStatus {
        status,
        updated_at,
        app_running: !headless && file.app_running,
        proxy_url: file.proxy_url,
        run_id: file.run_id,
    }
}

/// Publish an atomic heartbeat for the dedicated capture process.
pub fn write_headless_status(data_dir: &Path, proxy_url: Option<&str>) -> io::Result<()> {
    write_headless_status_for_run(data_dir, proxy_url, None)
}

/// Publish a heartbeat that remains associated with one capture run.
pub fn write_headless_status_for_run(
    data_dir: &Path,
    proxy_url: Option<&str>,
    run_id: Option<&str>,
) -> io::Result<()> {
    let mut temporary = tempfile::NamedTempFile::new_in(data_dir)?;
    serde_json::to_writer(
        &mut temporary,
        &serde_json::json!({
            "runtimeKind": "headless",
            "appRunning": false,
            "capturing": proxy_url.is_some(),
            "proxyUrl": proxy_url,
            "runId": run_id,
            "updatedAt": Utc::now().to_rfc3339(),
        }),
    )?;
    temporary.write_all(b"\n")?;
    temporary.persist(data_dir.join(STATUS_FILE_NAME))?;
    Ok(())
}

fn is_fresh(updated_at: Option<&str>) -> bool {
    let Some(updated_at) = updated_at else {
        return false;
    };
    let Ok(timestamp) = DateTime::parse_from_rfc3339(updated_at) else {
        return false;
    };
    let age = Utc::now().signed_duration_since(timestamp.with_timezone(&Utc));
    (0..=STALE_AFTER_SECONDS).contains(&age.num_seconds())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn write_status(dir: &Path, app_running: bool, capturing: bool, updated_at: String) {
        let payload = serde_json::json!({
            "appRunning": app_running,
            "capturing": capturing,
            "proxyPort": 8888,
            "updatedAt": updated_at,
        });
        std::fs::write(dir.join(STATUS_FILE_NAME), payload.to_string()).unwrap();
    }

    #[test]
    fn headless_status_round_trips_and_clears_the_proxy_url_on_stop() {
        let dir = tempfile::tempdir().unwrap();
        let proxy = "http://127.0.0.1:32123";
        write_headless_status(dir.path(), Some(proxy)).unwrap();
        let live = read_capture_status(dir.path());
        let heartbeat: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join(STATUS_FILE_NAME)).unwrap())
                .unwrap();
        assert_eq!(heartbeat["runtimeKind"], "headless");
        assert_eq!(heartbeat["appRunning"], false);
        assert!(!live.app_running);
        assert_eq!(live.status, "running");
        assert_eq!(live.proxy_url.as_deref(), Some(proxy));
        write_headless_status(dir.path(), None).unwrap();
        let stopped = read_capture_status(dir.path());
        assert_eq!(stopped.status, "stopped");
        assert_eq!(stopped.proxy_url, None);
    }

    #[test]
    fn legacy_headless_heartbeat_does_not_imply_a_desktop_process() {
        use aiproxy_db::connection::{mark_headless_dir, DataDirOwner};
        let dir = tempfile::tempdir().unwrap();
        let owner = DataDirOwner::claim(dir.path()).unwrap().unwrap();
        mark_headless_dir(dir.path(), &owner).unwrap();
        write_status(dir.path(), true, true, Utc::now().to_rfc3339());
        let live = read_capture_status(dir.path());
        assert_eq!(live.status, "running");
        assert!(!live.app_running);
    }

    #[test]
    fn missing_status_file_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_capture_status(dir.path()).status, "unknown");
    }

    #[test]
    fn fresh_running_and_stopped_files_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        write_status(dir.path(), true, true, Utc::now().to_rfc3339());
        let status = read_capture_status(dir.path());
        assert_eq!(status.status, "running");
        assert!(status.updated_at.is_some());

        write_status(dir.path(), true, false, Utc::now().to_rfc3339());
        assert_eq!(read_capture_status(dir.path()).status, "stopped");

        write_status(dir.path(), false, true, Utc::now().to_rfc3339());
        assert_eq!(read_capture_status(dir.path()).status, "stopped");
    }

    #[test]
    fn stale_status_file_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let old = (Utc::now() - Duration::seconds(600)).to_rfc3339();
        write_status(dir.path(), true, true, old);
        assert_eq!(read_capture_status(dir.path()).status, "unknown");
    }
}
