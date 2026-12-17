use super::common::*;
use std::fs::OpenOptions;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildInfo {
    pub version: String,
    pub build_number: String,
    pub version_identifier: String,
    pub commit_hash: String,
}

pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn app_build_number() -> &'static str {
    option_env!("AIPROXY_BUILD_NUMBER").unwrap_or("0")
}

pub fn app_version_identifier() -> String {
    format!("{}+{}", app_version(), app_build_number())
}

pub fn app_commit_hash() -> &'static str {
    option_env!("AIPROXY_GIT_HASH").unwrap_or("unknown")
}

#[tauri::command]
pub fn get_app_build_info() -> AppBuildInfo {
    // Kept synchronous (P1-3 allowlist): compile-time version constants only.
    AppBuildInfo {
        version: app_version().to_string(),
        build_number: app_build_number().to_string(),
        version_identifier: app_version_identifier(),
        commit_hash: app_commit_hash().to_string(),
    }
}

/// Proxy the in-app updater should use for its next check/download.
///
/// `None` means "connect directly": either no explicit system proxy is
/// configured (or it is a PAC script we cannot evaluate), or the detected proxy
/// is AIProxy's own listener. See `crate::update_proxy` for why the updater has
/// to be told explicitly instead of inheriting the browser's route to GitHub.
#[tauri::command]
pub async fn get_update_proxy(state: State<'_, Arc<AppState>>) -> Result<Option<String>, String> {
    // Tauri requires async commands that borrow `State<'_>` to return a
    // `Result`; the `Ok` payload (`Option<String>`) is the exact same JSON
    // (`string | null`) the previous synchronous command returned.
    let own_port = state.read_status().port;
    Ok(resolve_update_proxy(own_port).await)
}

/// Detect the proxy the updater should use on the blocking pool.
///
/// The detection reads the Windows registry or spawns `scutil --proxy` on
/// macOS (P1-3), so it must not run inline on the IPC/async path. Keep the
/// command's historical infallible `Option<String>` contract: a blocking-task
/// failure logs and falls back to "connect directly" (`None`), which matches
/// the previous behaviour for any detection failure.
async fn resolve_update_proxy(own_port: u16) -> Option<String> {
    match run_blocking_command("get_update_proxy", move || {
        Ok(crate::update_proxy::updater_proxy(own_port))
    })
    .await
    {
        Ok(proxy) => proxy,
        Err(error) => {
            tracing::warn!(
                component = "desktop.app",
                event = "get_update_proxy_failed",
                error = %error,
                "get_update_proxy_failed"
            );
            None
        }
    }
}

#[tauri::command]
pub async fn show_log_file(app: tauri::AppHandle) -> Result<String, String> {
    // P1-3: directory/file preparation and the OS "reveal in folder" call are
    // both blocking (on Linux `reveal_item_in_dir` talks to zbus); offload the
    // entire operation so the IPC path never waits on disk or the shell.
    run_blocking_command("show_log_file", move || {
        let log_file_path = crate::dev_logger::current_log_file_path();

        tracing::info!(
            component = "desktop.app",
            event = "show_log_file_requested",
            log_file = %log_file_path.display(),
            "show_log_file_requested"
        );

        ensure_log_file_ready(&log_file_path)?;

        app.opener()
            .reveal_item_in_dir(&log_file_path)
            .map_err(|error| {
                app_error(
                    ERR_INTERNAL,
                    format!("show log file {}: {error}", log_file_path.display()),
                )
            })?;

        tracing::info!(
            component = "desktop.app",
            event = "show_log_file_succeeded",
            log_file = %log_file_path.display(),
            "show_log_file_succeeded"
        );

        Ok(log_file_path.display().to_string())
    })
    .await
}

/// Create the log directory and ensure the log file exists before revealing
/// it in the OS file manager. Extracted from the command so the filesystem
/// half can be tested without a Tauri `AppHandle`.
fn ensure_log_file_ready(log_file_path: &Path) -> Result<(), String> {
    if let Some(parent) = log_file_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("create log directory {}: {error}", parent.display()),
            )
        })?;
    }

    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file_path)
        .map_err(|error| {
            app_error(
                ERR_INTERNAL,
                format!("prepare log file {}: {error}", log_file_path.display()),
            )
        })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_log_file_ready_creates_parent_directory_and_is_idempotent() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log_path = dir.path().join("nested").join("logs").join("app.log");

        ensure_log_file_ready(&log_path).expect("creates the missing directory and file");
        assert!(log_path.is_file(), "log file must exist after preparation");

        // A second call (the log file already exists) must stay a no-op and
        // never truncate existing log content.
        std::fs::write(&log_path, b"existing log line\n").expect("seed log");
        ensure_log_file_ready(&log_path).expect("existing log file stays usable");
        assert_eq!(
            std::fs::read(&log_path).expect("read log"),
            b"existing log line\n"
        );
    }

    #[test]
    fn ensure_log_file_ready_returns_structured_internal_error_on_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Passing a directory where the file is expected makes the open fail
        // on every supported platform.
        let err = ensure_log_file_ready(dir.path()).expect_err("directory is not a log file");
        let payload: serde_json::Value =
            serde_json::from_str(&err).expect("structured error payload");
        assert_eq!(payload["code"], ERR_INTERNAL);
        assert!(
            payload["message"]
                .as_str()
                .expect("message string")
                .contains("prepare log file"),
            "unexpected message: {err}"
        );
    }

    #[test]
    fn update_proxy_offload_matches_direct_detection() {
        // The async command path must return exactly what the previous inline
        // detection returned for the same port (including the "connect
        // directly" None when the system proxy points at AIProxy itself).
        let direct = crate::update_proxy::updater_proxy(1);
        let offloaded = tauri::async_runtime::block_on(resolve_update_proxy(1));
        assert_eq!(offloaded, direct);
    }
}
