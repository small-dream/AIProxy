use std::fmt;

/// Structured result for a failed `apply_system_proxy_settings_with_pre_snapshot`.
///
/// The platform backends already attempt to restore the captured snapshot when
/// writing the new proxy settings fails. Callers that persisted a crash-recovery
/// snapshot before applying MUST know whether that rollback succeeded:
///
/// * `rollback_error == None`: the OS proxy is back at the captured snapshot.
/// * `rollback_error == Some(..)`: the OS may still be half-applied and the
///   recovery snapshot must be preserved for a later startup/disable retry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemProxyApplyFailure {
    pub apply_error: String,
    pub rollback_error: Option<String>,
}

impl SystemProxyApplyFailure {
    /// Apply failed, and the platform rollback restored the snapshot (or the
    /// backend never modified the OS state in the first place).
    pub fn apply_failed(error: impl Into<String>) -> Self {
        Self {
            apply_error: error.into(),
            rollback_error: None,
        }
    }

    /// Apply failed and restoring the snapshot also failed.
    pub fn apply_and_rollback_failed(
        apply_error: impl Into<String>,
        rollback_error: impl Into<String>,
    ) -> Self {
        Self {
            apply_error: apply_error.into(),
            rollback_error: Some(rollback_error.into()),
        }
    }
}

impl fmt::Display for SystemProxyApplyFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.rollback_error {
            Some(rollback_error) => write!(
                formatter,
                "{}; rollback also failed: {rollback_error}",
                self.apply_error
            ),
            None => formatter.write_str(&self.apply_error),
        }
    }
}

impl std::error::Error for SystemProxyApplyFailure {}

#[derive(Debug, Clone)]
pub struct SystemProxySettings {
    pub host: String,
    pub port: u16,
}

impl SystemProxySettings {
    pub fn localhost(port: u16) -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port,
        }
    }

    pub fn endpoint(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

#[cfg(target_os = "linux")]
mod linux;
// The KDE `kioslaverc` backend is compiled for Linux and for tests on any
// platform so its failure-safety behavior can be exercised with a fake command
// layer even when running the suite on Windows/macOS.
#[cfg(any(target_os = "linux", test))]
mod kde;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
// Fallback for any platform that is not Windows/macOS/Linux (e.g. FreeBSD),
// so the crate still compiles and commands return a clear "not implemented"
// error instead of failing to resolve symbols (L5).
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod unsupported;

#[cfg(target_os = "linux")]
pub use linux::{
    apply_system_proxy_settings, apply_system_proxy_settings_with_pre_snapshot,
    capture_system_proxy_snapshot, restore_system_proxy,
    LinuxSystemProxySnapshot as SystemProxySnapshot,
};
#[cfg(target_os = "macos")]
pub use macos::{
    apply_system_proxy_settings, apply_system_proxy_settings_with_pre_snapshot,
    capture_system_proxy_snapshot, restore_system_proxy,
    MacosSystemProxySnapshot as SystemProxySnapshot,
};
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub use unsupported::{
    apply_system_proxy_settings, apply_system_proxy_settings_with_pre_snapshot,
    capture_system_proxy_snapshot, restore_system_proxy,
    UnsupportedSystemProxySnapshot as SystemProxySnapshot,
};
#[cfg(target_os = "windows")]
pub use windows::{
    apply_system_proxy_settings, apply_system_proxy_settings_with_pre_snapshot,
    capture_system_proxy_snapshot, restore_system_proxy,
    WindowsSystemProxySnapshot as SystemProxySnapshot,
};
