//! KDE Plasma (`kioslaverc`) system proxy backend.
//!
//! This module is platform-neutral so the failure-safety rules can be tested
//! on any host with a fake command backend. `linux.rs` wires it to the real
//! `kreadconfig6` / `kwriteconfig6` binaries; tests inject `KdeConfigBackend`
//! implementations that simulate command failures without touching the host's
//! KDE configuration.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::process::Command;

use serde::{Deserialize, Serialize};

use super::SystemProxySettings;

const KDE_CONFIG_FILE: &str = "kioslaverc";
const KDE_PROXY_GROUP: &str = "Proxy Settings";
const PROXY_BYPASS_DOMAINS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// Passed to `kreadconfig6 --default` so a missing key is distinguishable from
/// a key whose stored value is the empty string. Both print an empty line with
/// exit code 0 without `--default` (see KDE's `kreadconfig.cpp`: string mode
/// prints `readEntry(key, dflt)` and always exits 0).
///
/// A user value that happens to equal this sentinel would be treated as
/// "missing" on restore (deleted); the string is deliberately unlikely to be a
/// proxy setting.
pub(crate) const KDE_MISSING_KEY_SENTINEL: &str = "__aiproxy_kde_key_is_missing_6f1c0d2b__";

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct KdeProxySnapshot {
    pub(crate) proxy_type: Option<String>,
    pub(crate) http_proxy: Option<String>,
    pub(crate) https_proxy: Option<String>,
    pub(crate) no_proxy_for: Option<String>,
}

/// The subset of the `kreadconfig6` / `kwriteconfig6` command surface needed to
/// capture, apply and restore KDE proxy settings.
pub(crate) trait KdeConfigBackend {
    /// `Ok(None)` means the key does not exist; `Ok(Some(""))` means it exists
    /// with an empty value. Any command launch/exit/decoding failure is `Err`.
    fn read_key(&self, key: &str) -> Result<Option<String>, String>;
    fn write_key(&self, key: &str, value: &str) -> Result<(), String>;
    fn delete_key(&self, key: &str) -> Result<(), String>;
}

/// Production backend that invokes the KDE command-line tools.
pub(crate) struct SystemKdeConfig;

impl KdeConfigBackend for SystemKdeConfig {
    fn read_key(&self, key: &str) -> Result<Option<String>, String> {
        let output = Command::new("kreadconfig6")
            .args([
                "--file",
                KDE_CONFIG_FILE,
                "--group",
                KDE_PROXY_GROUP,
                "--key",
                key,
                "--default",
                KDE_MISSING_KEY_SENTINEL,
            ])
            .output()
            .map_err(|error| format!("kreadconfig6 {key}: {error}"))?;

        interpret_kread_output(
            key,
            output.status.success(),
            output.status.code(),
            &output.stdout,
            &output.stderr,
        )
    }

    fn write_key(&self, key: &str, value: &str) -> Result<(), String> {
        let output = Command::new("kwriteconfig6")
            .args([
                "--file",
                KDE_CONFIG_FILE,
                "--group",
                KDE_PROXY_GROUP,
                "--key",
                key,
                value,
            ])
            .output()
            .map_err(|error| format!("kwriteconfig6 {key}: {error}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!("kwriteconfig6 {key} failed: {stderr}"));
        }

        Ok(())
    }

    fn delete_key(&self, key: &str) -> Result<(), String> {
        let output = Command::new("kwriteconfig6")
            .args([
                "--file",
                KDE_CONFIG_FILE,
                "--group",
                KDE_PROXY_GROUP,
                "--key",
                key,
                "--delete",
            ])
            .output()
            .map_err(|error| format!("kwriteconfig6 --delete {key}: {error}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!("kwriteconfig6 --delete {key} failed: {stderr}"));
        }

        Ok(())
    }
}

/// Interpret a `kreadconfig6` invocation.
///
/// * Non-zero exit / launch error: `Err` — callers MUST abort capture instead of
///   treating the key as absent, otherwise a later restore would delete the
///   user's existing `ProxyType`/`httpProxy`/`httpsProxy`/`NoProxyFor` keys.
/// * Exit 0 + sentinel output: key is missing -> `Ok(None)`.
/// * Exit 0 + empty output: key exists with an empty value -> `Ok(Some(""))`.
/// * Exit 0 + any other output: key value (trimmed).
pub(crate) fn interpret_kread_output(
    key: &str,
    succeeded: bool,
    exit_code: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<Option<String>, String> {
    if !succeeded {
        let stderr = String::from_utf8_lossy(stderr).trim().to_string();
        let status = match exit_code {
            Some(code) => format!("exit code {code}"),
            None => "terminated by signal".to_string(),
        };
        let detail = if stderr.is_empty() {
            status
        } else {
            format!("{status}: {stderr}")
        };
        return Err(format!("kreadconfig6 {key} failed ({detail})"));
    }

    let value = String::from_utf8_lossy(stdout).trim().to_string();
    if value == KDE_MISSING_KEY_SENTINEL {
        Ok(None)
    } else {
        Ok(Some(value))
    }
}

pub(crate) fn capture_kde_snapshot_with(
    backend: &dyn KdeConfigBackend,
) -> Result<KdeProxySnapshot, String> {
    Ok(KdeProxySnapshot {
        proxy_type: backend.read_key("ProxyType")?,
        http_proxy: backend.read_key("httpProxy")?,
        https_proxy: backend.read_key("httpsProxy")?,
        no_proxy_for: backend.read_key("NoProxyFor")?,
    })
}

pub(crate) fn apply_kde_proxy_with(
    settings: &SystemProxySettings,
    backend: &dyn KdeConfigBackend,
) -> Result<(), String> {
    let endpoint = settings.endpoint();

    backend.write_key("ProxyType", "1")?; // 1 = manual
    backend.write_key("httpProxy", &endpoint)?;
    backend.write_key("httpsProxy", &endpoint)?;
    backend.write_key("NoProxyFor", &PROXY_BYPASS_DOMAINS.join(","))?;

    tracing::info!(
        component = "desktop.system_proxy.linux",
        event = "proxy_settings_applied",
        desktop = "kde",
        endpoint = %endpoint,
        "proxy_settings_applied"
    );

    Ok(())
}

pub(crate) fn restore_kde_with(
    snapshot: Option<&KdeProxySnapshot>,
    backend: &dyn KdeConfigBackend,
) -> Result<(), String> {
    let snapshot = snapshot.ok_or_else(|| "missing KDE snapshot".to_string())?;

    let mut errors = Vec::new();

    // For each key: if the snapshot captured a value (including an explicit
    // empty string), write it back; if the key was missing (`None`), DELETE it
    // so the value apply wrote does not leak into the user's config. A read
    // failure never reaches this point: capture aborts before an apply.
    let keys: [(&str, &Option<String>); 4] = [
        ("ProxyType", &snapshot.proxy_type),
        ("httpProxy", &snapshot.http_proxy),
        ("httpsProxy", &snapshot.https_proxy),
        ("NoProxyFor", &snapshot.no_proxy_for),
    ];
    for (key, value) in keys {
        let result = match value {
            Some(val) => backend.write_key(key, val),
            None => backend.delete_key(key),
        };
        if let Err(error) = result {
            errors.push(format!("restore {key}: {error}"));
        }
    }

    if !errors.is_empty() {
        return Err(format!(
            "failed to restore KDE proxy: {}",
            errors.join(", ")
        ));
    }

    tracing::info!(
        component = "desktop.system_proxy.linux",
        event = "proxy_settings_restored",
        desktop = "kde",
        "proxy_settings_restored"
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct FakeKdeBackend {
        reads: HashMap<String, Result<Option<String>, String>>,
        write_failures: HashMap<String, String>,
        delete_failures: HashMap<String, String>,
        calls: RefCell<Vec<String>>,
    }

    impl FakeKdeBackend {
        fn with_reads(reads: &[(&str, Result<Option<String>, String>)]) -> Self {
            Self {
                reads: reads
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), value.clone()))
                    .collect(),
                ..Self::default()
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl KdeConfigBackend for FakeKdeBackend {
        fn read_key(&self, key: &str) -> Result<Option<String>, String> {
            self.calls.borrow_mut().push(format!("read:{key}"));
            match self.reads.get(key) {
                Some(result) => result.clone(),
                None => Ok(None),
            }
        }

        fn write_key(&self, key: &str, value: &str) -> Result<(), String> {
            self.calls.borrow_mut().push(format!("write:{key}={value}"));
            if let Some(error) = self.write_failures.get(key) {
                return Err(error.clone());
            }
            Ok(())
        }

        fn delete_key(&self, key: &str) -> Result<(), String> {
            self.calls.borrow_mut().push(format!("delete:{key}"));
            if let Some(error) = self.delete_failures.get(key) {
                return Err(error.clone());
            }
            Ok(())
        }
    }

    fn snapshot(
        proxy_type: Option<&str>,
        http_proxy: Option<&str>,
        https_proxy: Option<&str>,
        no_proxy_for: Option<&str>,
    ) -> KdeProxySnapshot {
        KdeProxySnapshot {
            proxy_type: proxy_type.map(str::to_string),
            http_proxy: http_proxy.map(str::to_string),
            https_proxy: https_proxy.map(str::to_string),
            no_proxy_for: no_proxy_for.map(str::to_string),
        }
    }

    #[test]
    fn kread_nonzero_exit_is_an_error_not_a_missing_key() {
        let error = interpret_kread_output(
            "httpProxy",
            false,
            Some(2),
            b"",
            b"kreadconfig6: unknown option",
        )
        .expect_err("non-zero exit must fail capture");
        assert!(error.contains("kreadconfig6 httpProxy failed"), "{error}");
        assert!(error.contains("exit code 2"), "{error}");
        assert!(error.contains("unknown option"), "{error}");

        let error = interpret_kread_output("httpProxy", false, Some(1), b"", b"")
            .expect_err("non-zero exit without stderr must still fail");
        assert!(error.contains("exit code 1"), "{error}");
    }

    #[test]
    fn kread_success_distinguishes_empty_value_from_missing_key() {
        assert_eq!(
            interpret_kread_output("httpProxy", true, Some(0), b"", b""),
            Ok(Some(String::new())),
            "empty stdout on exit 0 means the key exists with an empty value"
        );
        assert_eq!(
            interpret_kread_output(
                "httpProxy",
                true,
                Some(0),
                format!("{KDE_MISSING_KEY_SENTINEL}\n").as_bytes(),
                b""
            ),
            Ok(None),
            "the --default sentinel means the key does not exist"
        );
        assert_eq!(
            interpret_kread_output("httpProxy", true, Some(0), b"127.0.0.1:8080\n", b""),
            Ok(Some("127.0.0.1:8080".to_string()))
        );
    }

    #[test]
    fn capture_aborts_on_read_failure_and_never_returns_a_partial_snapshot() {
        let backend = FakeKdeBackend::with_reads(&[
            ("ProxyType", Ok(Some("1".to_string()))),
            (
                "httpProxy",
                Err("kreadconfig6 httpProxy failed (exit code 1)".to_string()),
            ),
            (
                "httpsProxy",
                Ok(Some("https://user-proxy.example:8443".to_string())),
            ),
            ("NoProxyFor", Ok(Some("localhost".to_string()))),
        ]);

        let error =
            capture_kde_snapshot_with(&backend).expect_err("a failed read must abort capture");
        assert!(error.contains("kreadconfig6 httpProxy failed"), "{error}");
        assert_eq!(backend.calls(), vec!["read:ProxyType", "read:httpProxy"]);
        assert!(
            backend
                .calls()
                .iter()
                .all(|call| !call.starts_with("delete:")),
            "capture must not delete user keys after a read failure"
        );
    }

    #[test]
    fn capture_keeps_empty_values_separate_from_missing_keys() {
        let backend = FakeKdeBackend::with_reads(&[
            ("ProxyType", Ok(None)),
            ("httpProxy", Ok(Some(String::new()))),
            ("httpsProxy", Ok(Some("http://127.0.0.1:8080".to_string()))),
            ("NoProxyFor", Ok(None)),
        ]);

        let captured = capture_kde_snapshot_with(&backend).expect("capture succeeds");
        assert_eq!(captured.proxy_type, None);
        assert_eq!(captured.http_proxy.as_deref(), Some(""));
        assert_eq!(
            captured.https_proxy.as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(captured.no_proxy_for, None);

        restore_kde_with(Some(&captured), &backend).expect("restore succeeds");
        assert_eq!(
            backend.calls(),
            vec![
                "read:ProxyType",
                "read:httpProxy",
                "read:httpsProxy",
                "read:NoProxyFor",
                "delete:ProxyType",
                "write:httpProxy=",
                "write:httpsProxy=http://127.0.0.1:8080",
                "delete:NoProxyFor",
            ]
        );
    }

    #[test]
    fn restore_attempts_every_key_and_reports_all_failures() {
        let mut backend = FakeKdeBackend::default();
        backend
            .delete_failures
            .insert("ProxyType".to_string(), "permission denied".to_string());
        backend
            .write_failures
            .insert("httpProxy".to_string(), "disk full".to_string());
        let snapshot = snapshot(
            None,
            Some("http://old-proxy:3128"),
            Some("http://old-https-proxy:3128"),
            None,
        );

        let error = restore_kde_with(Some(&snapshot), &backend)
            .expect_err("restore must report failed keys");
        assert!(error.contains("restore ProxyType"), "{error}");
        assert!(error.contains("permission denied"), "{error}");
        assert!(error.contains("restore httpProxy"), "{error}");
        assert!(error.contains("disk full"), "{error}");
        assert_eq!(
            backend.calls(),
            vec![
                "delete:ProxyType",
                "write:httpProxy=http://old-proxy:3128",
                "write:httpsProxy=http://old-https-proxy:3128",
                "delete:NoProxyFor",
            ],
            "a failure on one key must not skip restoring the remaining keys"
        );
    }

    #[test]
    fn apply_failure_stops_at_the_failed_key_and_surfaces_error() {
        let mut backend = FakeKdeBackend::default();
        backend
            .write_failures
            .insert("httpsProxy".to_string(), "kwriteconfig6 failed".to_string());

        let error = apply_kde_proxy_with(&SystemProxySettings::localhost(8888), &backend)
            .expect_err("write failure must fail apply");
        assert!(error.contains("kwriteconfig6 failed"), "{error}");
        assert_eq!(
            backend.calls(),
            vec![
                "write:ProxyType=1",
                "write:httpProxy=127.0.0.1:8888",
                "write:httpsProxy=127.0.0.1:8888",
            ]
        );
    }

    #[test]
    fn restore_without_snapshot_is_an_error() {
        let backend = FakeKdeBackend::default();
        let error = restore_kde_with(None, &backend).expect_err("missing snapshot must fail");
        assert!(error.contains("missing KDE snapshot"), "{error}");
        assert!(backend.calls().is_empty());
    }
}

/// End-to-end failure injection through the real `SystemKdeConfig` command
/// path, using fake `kreadconfig6` / `kwriteconfig6` executables on PATH.
///
/// `PATH` is process-global, so these tests serialize on a mutex and restore
/// the previous value on drop. Linux-only: the fake tools are shell scripts.
#[cfg(all(test, target_os = "linux"))]
mod linux_command_tests {
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard};

    use super::*;

    static FAKE_KDE_PATH_LOCK: Mutex<()> = Mutex::new(());

    struct FakeKdePath {
        original_path: Option<OsString>,
        _lock: MutexGuard<'static, ()>,
    }

    impl Drop for FakeKdePath {
        fn drop(&mut self) {
            // SAFETY: `FAKE_KDE_PATH_LOCK` is held by `_lock` until after this
            // drop glue runs, so the PATH mutation is serialized among the
            // tests in this module and restored before the lock is released.
            unsafe {
                match &self.original_path {
                    Some(path) => std::env::set_var("PATH", path),
                    None => std::env::remove_var("PATH"),
                }
            }
        }
    }

    fn install_fake_tools(tools: &[(&str, &str)]) -> (tempfile::TempDir, FakeKdePath) {
        let lock = FAKE_KDE_PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let original_path = std::env::var_os("PATH");
        let dir = tempfile::tempdir().expect("temp dir");
        for (name, script) in tools {
            let path = dir.path().join(name);
            fs::write(&path, script).expect("write fake tool");
            let mut permissions = fs::metadata(&path).expect("metadata").permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&path, permissions).expect("chmod fake tool");
        }
        let mut paths = vec![dir.path().to_path_buf()];
        if let Some(existing) = &original_path {
            paths.extend(std::env::split_paths(existing));
        }
        let joined = std::env::join_paths(paths).expect("join PATH");
        // SAFETY: `FAKE_KDE_PATH_LOCK` is held for the lifetime of the
        // returned guard, and the previous PATH value is restored on drop.
        unsafe {
            std::env::set_var("PATH", joined);
        }
        (
            dir,
            FakeKdePath {
                original_path,
                _lock: lock,
            },
        )
    }

    fn marker_script(marker: &Path) -> String {
        format!("#!/bin/sh\necho invoked > '{}'\nexit 0\n", marker.display())
    }

    #[test]
    fn fake_kreadconfig6_nonzero_exit_aborts_capture_without_any_write() {
        let marker_dir = tempfile::tempdir().unwrap();
        let marker = marker_dir.path().join("kwrite-invoked");
        let kwrite = marker_script(&marker);
        let (_dir, _path) = install_fake_tools(&[
            (
                "kreadconfig6",
                "#!/bin/sh\necho 'simulated kread failure' >&2\nexit 3\n",
            ),
            ("kwriteconfig6", kwrite.as_str()),
        ]);

        let error = capture_kde_snapshot_with(&SystemKdeConfig)
            .expect_err("non-zero kreadconfig6 exit must abort capture");
        assert!(error.contains("kreadconfig6 ProxyType failed"), "{error}");
        assert!(error.contains("simulated kread failure"), "{error}");
        assert!(
            !marker.exists(),
            "a failed capture must not write or delete any KDE key"
        );
    }

    #[test]
    fn fake_kreadconfig6_distinguishes_empty_and_missing_and_kwrite_failure_fails_restore() {
        let missing = KDE_MISSING_KEY_SENTINEL;
        let read_script = format!(
            "#!/bin/sh\nkey=''\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = '--key' ]; then shift; key=\"$1\"; fi\n  shift\ndone\ncase \"$key\" in\n  ProxyType) printf '1\\n' ;;\n  httpProxy) printf 'http://user-proxy.example:3128\\n' ;;\n  httpsProxy) printf '\\n' ;;\n  NoProxyFor) printf '%s\\n' '{missing}' ;;\nesac\nexit 0\n"
        );
        let (_dir, _path) = install_fake_tools(&[
            ("kreadconfig6", read_script.as_str()),
            (
                "kwriteconfig6",
                "#!/bin/sh\necho 'simulated kwrite failure' >&2\nexit 4\n",
            ),
        ]);

        let snapshot = capture_kde_snapshot_with(&SystemKdeConfig)
            .expect("successful fake reads must capture");
        assert_eq!(snapshot.proxy_type.as_deref(), Some("1"));
        assert_eq!(
            snapshot.http_proxy.as_deref(),
            Some("http://user-proxy.example:3128")
        );
        assert_eq!(
            snapshot.https_proxy.as_deref(),
            Some(""),
            "an existing empty value must not collapse into a missing key"
        );
        assert_eq!(
            snapshot.no_proxy_for, None,
            "the --default sentinel must be captured as a missing key"
        );

        let error = restore_kde_with(Some(&snapshot), &SystemKdeConfig)
            .expect_err("failing kwriteconfig6 must fail restore");
        assert!(error.contains("failed to restore KDE proxy"), "{error}");
        assert!(error.contains("simulated kwrite failure"), "{error}");

        let error = apply_kde_proxy_with(&SystemProxySettings::localhost(8888), &SystemKdeConfig)
            .expect_err("failing kwriteconfig6 must fail apply");
        assert!(error.contains("simulated kwrite failure"), "{error}");
    }
}
