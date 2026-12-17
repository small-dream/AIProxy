use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lru::LruCache;

use crate::generator::{self, RootCaPair};
use crate::TlsManagerError;

/// H8: upper bound on the inflight single-flight slot table. A stream of
/// unique cold SNI hostnames would otherwise grow this map for the process
/// lifetime (the actual leaf certs live in the bounded `host_cache` LRU, but
/// the inflight slots were never removed). We prune entries whose host is
/// already cached — those are redundant because future resolvers hit the
/// cache fast path — once the table crosses this threshold.
const MAX_INFLIGHT_SLOTS: usize = 1024;

const CERT_DIR_NAME: &str = "aiproxy";
const CERT_SUBDIR: &str = "certs";
const ROOT_CERT_FILE: &str = "aiproxy-root-ca.pem";
const ROOT_CERT_INSTALL_FILE: &str = "aiproxy-root-ca.cer";
const ROOT_KEY_FILE: &str = "aiproxy-root-ca-key.pem";

/// Manages on-disk root CA storage and in-memory host certificate cache.
pub struct CertStorage {
    cert_dir: PathBuf,
    root_cert_install_path: PathBuf,
    root_cert_path: PathBuf,
    root_key_path: PathBuf,
    /// In-memory cache: hostname → CertifiedKey (for dynamic host certs)
    pub(crate) host_cache: Arc<Mutex<LruCache<String, Arc<rustls::sign::CertifiedKey>>>>,
    /// H8: per-host "single-flight" slots that dedupe concurrent leaf signing.
    /// When N concurrent TLS handshakes arrive for the same cold hostname, the
    /// first signer holds the per-host mutex and signs; the rest block on it
    /// and then pick up the freshly-cached cert from `host_cache`. The outer
    /// HashMap mutex is held only long enough to clone/insert the per-host
    /// `Arc<Mutex<()>>` — never across the signing crypto — so unrelated hosts
    /// and the `host_cache` are not serialized behind a signing handshake.
    pub(crate) inflight: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl std::clone::Clone for CertStorage {
    fn clone(&self) -> Self {
        Self {
            cert_dir: self.cert_dir.clone(),
            root_cert_install_path: self.root_cert_install_path.clone(),
            root_cert_path: self.root_cert_path.clone(),
            root_key_path: self.root_key_path.clone(),
            host_cache: Arc::clone(&self.host_cache),
            inflight: Arc::clone(&self.inflight),
        }
    }
}

impl CertStorage {
    /// Resolve the default cert directory from the OS data dir.
    pub fn resolve() -> Result<Self, TlsManagerError> {
        let data_dir = dirs::data_dir()
            .ok_or_else(|| TlsManagerError::StorageError("cannot resolve app data dir".into()))?;
        Ok(Self::in_directory(
            data_dir.join(CERT_DIR_NAME).join(CERT_SUBDIR),
        ))
    }

    pub fn in_directory(cert_dir: PathBuf) -> Self {
        Self {
            root_cert_install_path: cert_dir.join(ROOT_CERT_INSTALL_FILE),
            root_cert_path: cert_dir.join(ROOT_CERT_FILE),
            root_key_path: cert_dir.join(ROOT_KEY_FILE),
            cert_dir,
            host_cache: Arc::new(Mutex::new(LruCache::new(NonZeroUsize::new(512).unwrap()))),
            inflight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Create a CertStorage backed by a unique temporary directory (for testing).
    pub fn new_in_temp_dir() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let temp_dir = std::env::temp_dir()
            .join("aiproxy-test-certs")
            .join(format!("session-{pid}-{nanos}-{id}"));
        Self {
            root_cert_install_path: temp_dir.join(ROOT_CERT_INSTALL_FILE),
            root_cert_path: temp_dir.join(ROOT_CERT_FILE),
            root_key_path: temp_dir.join(ROOT_KEY_FILE),
            cert_dir: temp_dir,
            host_cache: Arc::new(Mutex::new(LruCache::new(NonZeroUsize::new(512).unwrap()))),
            inflight: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Whether a usable root cert + key pair exists on disk.
    ///
    /// M14: this checks not just file existence but that both files contain a
    /// complete, well-formed PEM block (matching BEGIN/END fences with base64
    /// body that decodes). A torn write (pre-M13 atomic writes) or external
    /// corruption can leave a file that "exists" and even contains the BEGIN
    /// fence but is truncated mid-base64; the earlier substring-only check
    /// (`contains("BEGIN CERTIFICATE")`) returned true for such files, causing
    /// `generate_root_certificate_impl` to skip regeneration and then fail
    /// opaquely in `load_from_pem`. Treating an unparseable pair as "absent"
    /// lets the bootstrap cleanly regenerate. A full `load_from_pem` is avoided
    /// here because it re-signs in memory (L7) and is heavier than wanted for a
    /// bootstrap gate.
    pub fn root_cert_exists(&self) -> bool {
        let cert = std::fs::read_to_string(&self.root_cert_path).ok();
        let key = std::fs::read_to_string(&self.root_key_path).ok();
        matches!(cert.as_deref(), Some(s) if pem_block_is_complete(s, "CERTIFICATE"))
            && matches!(
                key.as_deref(),
                Some(s) if pem_block_is_complete(s, "PRIVATE KEY")
                    || pem_block_is_complete(s, "EC PRIVATE KEY")
                    || pem_block_is_complete(s, "RSA PRIVATE KEY")
                    || pem_block_is_complete(s, "ENCRYPTED PRIVATE KEY")
            )
    }

    pub fn root_cert_path(&self) -> &Path {
        &self.root_cert_path
    }

    pub fn root_cert_install_path(&self) -> &Path {
        &self.root_cert_install_path
    }

    pub fn root_key_path(&self) -> &Path {
        &self.root_key_path
    }

    pub fn cert_dir(&self) -> &Path {
        &self.cert_dir
    }

    /// Read the root certificate PEM from disk.
    pub fn load_root_cert_pem(&self) -> Result<String, TlsManagerError> {
        tracing::debug!(
            event = "root_cert_load_started",
            path = %self.root_cert_path.to_string_lossy(),
            "root_cert_load_started"
        );
        std::fs::read_to_string(&self.root_cert_path).map_err(|e| {
            tracing::warn!(
                event = "root_cert_load_failed",
                path = %self.root_cert_path.to_string_lossy(),
                error = %e,
                "root_cert_load_failed"
            );
            TlsManagerError::StorageError(format!("failed to read root cert: {e}"))
        })
    }

    /// Read the root key PEM from disk.
    pub fn load_root_key_pem(&self) -> Result<String, TlsManagerError> {
        tracing::debug!(
            event = "root_key_load_started",
            path = %self.root_key_path.to_string_lossy(),
            "root_key_load_started"
        );
        std::fs::read_to_string(&self.root_key_path).map_err(|e| {
            tracing::warn!(
                event = "root_key_load_failed",
                path = %self.root_key_path.to_string_lossy(),
                error = %e,
                "root_key_load_failed"
            );
            TlsManagerError::StorageError(format!("failed to read root key: {e}"))
        })
    }

    /// Save root certificate and key PEM files to disk.
    pub fn save_root_cert(&self, cert_pem: &str, key_pem: &str) -> Result<(), TlsManagerError> {
        self.save_root_cert_with(cert_pem, key_pem, &PlatformPermissionGuard)
    }

    /// Save with an injectable permission guard. Production uses
    /// [`PlatformPermissionGuard`]; tests inject failures to verify the
    /// fail-closed cleanup paths on every platform.
    fn save_root_cert_with(
        &self,
        cert_pem: &str,
        key_pem: &str,
        guard: &dyn CertPermissionGuard,
    ) -> Result<(), TlsManagerError> {
        tracing::info!(
            event = "root_cert_save_started",
            path = %self.root_cert_path.to_string_lossy(),
            "root_cert_save_started"
        );

        // Create cert dir with 0700 on unix to keep the private key private.
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true).mode(0o700);
            builder.create(&self.cert_dir).map_err(|e| {
                TlsManagerError::StorageError(format!("failed to create cert dir: {e}"))
            })?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(&self.cert_dir).map_err(|e| {
                TlsManagerError::StorageError(format!("failed to create cert dir: {e}"))
            })?;
        }

        // O-3: harden the directory BEFORE any secret is written. On Windows
        // the temp file that becomes the key then only ever inherits
        // owner-only access; on Unix this is a no-op and the existing chmod
        // pass after the writes remains authoritative. If this fails nothing
        // was written yet, so an existing CA/install is left untouched.
        guard.harden_directory(&self.cert_dir)?;

        // M13: write all three files atomically (temp + rename) so a crash or
        // power loss mid-save never leaves a truncated/partial cert or key.
        // Write the key first, then the certs, so "root_cert_exists ⇒ key is
        // valid" holds as closely as possible. The key is written as a secret
        // (0600 on unix, H2); on Windows the hardened directory gives it an
        // owner-only inherited ACL until the explicit key pass below.
        if let Err(error) = write_file_atomic(&self.root_key_path, key_pem, true) {
            tracing::error!(
                event = "root_cert_save_failed",
                path = %self.root_key_path.to_string_lossy(),
                error = %error,
                "root_cert_save_failed"
            );
            return Err(error);
        }

        // Explicit key hardening. Windows: removes inheritance from the temp
        // file's inherited ACL and grants only the owner. Unix: no-op here
        // (harden_all applies 0600/0700 after the writes, as before).
        if let Err(error) = guard.harden_root_key(&self.root_key_path) {
            return Err(self.abort_failed_save(error, guard));
        }

        if let Err(error) = write_file_atomic(&self.root_cert_path, cert_pem, false)
            .and_then(|_| write_file_atomic(&self.root_cert_install_path, cert_pem, false))
        {
            return Err(self.abort_failed_save(error, guard));
        }

        // Final idempotent pass over key + dir. On Unix this is the existing
        // 0600/0700 chmod baseline (including pre-existing loose dirs); on
        // Windows it re-asserts the explicit owner-only ACLs. A failure here
        // removes the freshly written material (fail-closed).
        if let Err(error) = guard.harden_all(&self.root_key_path, &self.cert_dir) {
            return Err(self.abort_failed_save(error, guard));
        }

        tracing::info!(
            event = "root_cert_save_succeeded",
            "root_cert_save_succeeded"
        );
        Ok(())
    }

    /// Fail-closed handling for a save that already wrote new material: on
    /// Windows the key, cert and installable copy written by this attempt are
    /// removed so the private key is never left behind without the required
    /// owner-only ACL (and a new key is never paired with a stale cert).
    /// Unix keeps its historical chmod-error behavior (the error propagates,
    /// files stay) so behavior there is unchanged. Cleanup failures are logged
    /// as structured errors; the original error is returned.
    fn abort_failed_save(
        &self,
        error: TlsManagerError,
        guard: &dyn CertPermissionGuard,
    ) -> TlsManagerError {
        tracing::error!(
            event = "root_cert_save_failed",
            path = %self.root_cert_path.to_string_lossy(),
            error = %error,
            "root_cert_save_failed"
        );
        if !guard.removes_material_on_hardening_failure() {
            return error;
        }
        for (target, path) in [
            ("root_key", &self.root_key_path),
            ("root_cert", &self.root_cert_path),
            ("root_cert_install", &self.root_cert_install_path),
        ] {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(remove_error) if remove_error.kind() == std::io::ErrorKind::NotFound => {}
                Err(remove_error) => tracing::error!(
                    event = "root_cert_save_rollback_failed",
                    target,
                    path = %path.to_string_lossy(),
                    error = %remove_error,
                    "root_cert_save_rollback_failed"
                ),
            }
        }
        error
    }

    /// Idempotently tighten permissions on the root key file and cert dir to
    /// the current security baseline (key 0600, dir 0700 on unix; explicit
    /// owner-only `icacls` ACL on Windows, O-3).
    ///
    /// Called both after `save_root_cert` (new/refreshed certs) and on load
    /// (`try_load_tls_manager`) to migrate pre-existing installs whose key was
    /// written with looser permissions before this baseline existed. Because
    /// it is unconditional, it also fixes a cert dir that already existed with
    /// wider perms (`DirBuilder::create` only sets mode on newly-created dirs).
    ///
    /// On Windows the ACL is explicit and fail-closed: a missing owner
    /// principal or a failed/non-zero `icacls` call returns
    /// [`TlsManagerError::PermissionHardeningFailed`] with the target, path and
    /// reason (and logs `windows_ca_acl_hardening_failed`). Callers must not
    /// ignore the error when handling key material.
    pub fn ensure_secure_permissions(&self) -> Result<(), TlsManagerError> {
        self.ensure_secure_permissions_with(&PlatformPermissionGuard)
    }

    fn ensure_secure_permissions_with(
        &self,
        guard: &dyn CertPermissionGuard,
    ) -> Result<(), TlsManagerError> {
        guard.harden_all(&self.root_key_path, &self.cert_dir)
    }

    pub fn ensure_root_cert_install_copy(&self) -> Result<(), TlsManagerError> {
        if self.root_cert_install_path.exists() {
            return Ok(());
        }

        let cert_pem = self.load_root_cert_pem()?;
        // M13 (review low): write through the atomic helper, not a direct
        // overwrite — a crash mid-write used to leave a truncated .cer that
        // the ADB/HDC push actions then installed onto a phone as a corrupt
        // certificate. Not a secret file (it is the public install copy).
        write_file_atomic(&self.root_cert_install_path, &cert_pem, false).map_err(|e| {
            TlsManagerError::StorageError(format!("failed to backfill installable root cert: {e}"))
        })
    }

    /// Get a cached host CertifiedKey, or generate and cache a new one.
    pub fn get_or_create_host_certified_key(
        &self,
        root_ca: &RootCaPair,
        hostname: &str,
    ) -> Result<Arc<rustls::sign::CertifiedKey>, TlsManagerError> {
        let mut cache = self.host_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = cache.get(hostname) {
            return Ok(Arc::clone(cached));
        }

        let (cert_der, key_der) = generator::sign_host_certificate(root_ca, hostname)?;

        let signing_key = rustls::crypto::ring::sign::any_supported_type(&key_der)
            .map_err(|e| TlsManagerError::GenerationFailed(format!("host signing key: {e}")))?;

        let certified_key = Arc::new(rustls::sign::CertifiedKey::new(vec![cert_der], signing_key));

        cache.put(hostname.to_string(), Arc::clone(&certified_key));

        Ok(certified_key)
    }

    /// Remove the root CA files (key, cert, installable copy) from disk and
    /// flush the in-memory host cert cache. Backs the "remove certificate"
    /// flow: after this, `root_cert_exists()` is false and the app is back to
    /// the pre-generation state. Missing files are tolerated (idempotent) so a
    /// partially-removed install can be re-removed cleanly; other IO errors
    /// propagate. The key is deleted first — if we crash mid-removal, leaving
    /// a cert without its key is preferable to leaving the signing key behind.
    pub fn remove_root_cert(&self) -> Result<(), TlsManagerError> {
        tracing::info!(
            event = "root_cert_removal_started",
            path = %self.root_cert_path.to_string_lossy(),
            "root_cert_removal_started"
        );
        remove_file_if_present(&self.root_key_path)?;
        remove_file_if_present(&self.root_cert_path)?;
        remove_file_if_present(&self.root_cert_install_path)?;
        self.clear_host_cache();
        tracing::info!(
            event = "root_cert_removal_succeeded",
            "root_cert_removal_succeeded"
        );
        Ok(())
    }

    /// Clear the in-memory host certificate cache.
    pub fn clear_host_cache(&self) {
        // Lock order: inflight BEFORE host_cache. This MUST match
        // prune_inflight_to_threshold's order (inflight → host_cache) — an
        // inverted order here would deadlock if a CA rotation races a resolver
        // prune. We clear the inflight table first, then the cache, releasing
        // the inflight guard before taking the cache lock.
        {
            let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            inflight.clear();
        }
        let mut cache = self.host_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.clear();
    }

    /// H8: cap the inflight single-flight table. Once it exceeds
    /// [`MAX_INFLIGHT_SLOTS`], drop entries whose host is already present in
    /// the cert cache — those slots are redundant (future resolvers hit the
    /// cache fast path). We never remove a slot for a host that is NOT yet
    /// cached, so any in-progress waiter keeps its slot. Called by the
    /// resolver after it inserts the freshly-signed cert, which is the natural
    /// point at which slots become redundant.
    pub(crate) fn prune_inflight_if_needed(&self) {
        self.prune_inflight_to_threshold(MAX_INFLIGHT_SLOTS);
    }

    /// H8: shared prune implementation taking an explicit threshold so the
    /// bound is testable without inserting MAX_INFLIGHT_SLOTS entries. Removes
    /// only slots whose host is already cached; keeps slots for cold hosts so
    /// in-progress waiters are not orphaned.
    pub(crate) fn prune_inflight_to_threshold(&self, threshold: usize) {
        let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        if inflight.len() <= threshold {
            return;
        }
        // Determine which hosts are already cached without disturbing LRU
        // ordering (peek does not refresh). Hold the cache lock only for this
        // read; the prune below happens under the inflight lock we already hold.
        let cached_hosts: std::collections::HashSet<String> = {
            let cache = self.host_cache.lock().unwrap_or_else(|e| e.into_inner());
            cache.iter().map(|(k, _)| k.clone()).collect()
        };
        inflight.retain(|host, _| !cached_hosts.contains(host));
    }
}

/// Access-control hardening for the CA directory and private key.
///
/// Unix keeps the existing `chmod` baseline (key 0600, dir 0700). Windows
/// applies an explicit owner-only ACL via `icacls` (O-3) because inherited
/// AppData ACLs can include other local users and headless `--data-dir` may
/// point at a shared directory. Injectable so failure handling is testable on
/// every platform.
trait CertPermissionGuard {
    /// Harden the cert directory before the private key is created.
    fn harden_directory(&self, dir: &Path) -> Result<(), TlsManagerError>;
    /// Harden the freshly written private key file.
    fn harden_root_key(&self, key: &Path) -> Result<(), TlsManagerError>;
    /// Idempotent pass over both key and directory (save tail / load migration).
    fn harden_all(&self, key: &Path, dir: &Path) -> Result<(), TlsManagerError>;
    /// Whether a hardening failure after the key was written must remove the
    /// freshly written material (fail-closed). Windows requires this for its
    /// explicit owner-only ACL baseline; Unix keeps the historical chmod-error
    /// behavior (the error still propagates and is logged).
    fn removes_material_on_hardening_failure(&self) -> bool {
        cfg!(windows)
    }
}

struct PlatformPermissionGuard;

impl CertPermissionGuard for PlatformPermissionGuard {
    fn harden_directory(&self, dir: &Path) -> Result<(), TlsManagerError> {
        #[cfg(windows)]
        {
            restrict_windows_ca_acl(dir, WindowsAclTarget::Directory)
        }
        #[cfg(not(windows))]
        {
            let _ = dir;
            Ok(())
        }
    }

    fn harden_root_key(&self, key: &Path) -> Result<(), TlsManagerError> {
        #[cfg(windows)]
        {
            restrict_windows_ca_acl(key, WindowsAclTarget::File)
        }
        #[cfg(not(windows))]
        {
            let _ = key;
            Ok(())
        }
    }

    fn harden_all(&self, key: &Path, dir: &Path) -> Result<(), TlsManagerError> {
        #[cfg(windows)]
        {
            // Directory first: restricting it propagates owner-only inherited
            // ACEs to an existing key, then the key gets its explicit ACE.
            restrict_windows_ca_acl(dir, WindowsAclTarget::Directory)?;
            restrict_windows_ca_acl(key, WindowsAclTarget::File)
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(key, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
                TlsManagerError::StorageError(format!("failed to restrict root key perms: {e}"))
            })?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| {
                TlsManagerError::StorageError(format!("failed to restrict cert dir perms: {e}"))
            })?;
            Ok(())
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = (key, dir);
            Ok(())
        }
    }
}

/// Which CA object an explicit owner-only ACL is applied to.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsAclTarget {
    File,
    Directory,
}

/// Build the `icacls` argument vectors for an explicit owner-only ACL.
///
/// Two invocations are required to make the ACL truly owner-only:
/// 1. `/reset` clears pre-existing explicit ACEs (a stray `Everyone` grant
///    would otherwise survive `/grant:r`, which only replaces the owner's
///    explicit ACE).
/// 2. `/inheritance:r` removes every inherited ACE and `/grant:r` adds the
///    single full-control entry for the current owner. For directories the
///    grant is marked `(OI)(CI)` so children created later inherit owner-only
///    access.
///
/// Arguments are kept as separate `OsString`s (never a shell command line) so
/// paths with spaces or shell metacharacters are passed literally.
#[cfg(any(target_os = "windows", test))]
fn windows_owner_only_acl_commands(
    path: &Path,
    principal: &str,
    target: WindowsAclTarget,
) -> Vec<Vec<std::ffi::OsString>> {
    let path_arg = path.as_os_str().to_os_string();
    let permission = match target {
        WindowsAclTarget::File => "F",
        WindowsAclTarget::Directory => "(OI)(CI)F",
    };
    vec![
        vec![
            path_arg.clone(),
            std::ffi::OsString::from("/reset"),
            std::ffi::OsString::from("/Q"),
        ],
        vec![
            path_arg,
            std::ffi::OsString::from("/inheritance:r"),
            std::ffi::OsString::from("/grant:r"),
            std::ffi::OsString::from(format!("{principal}:{permission}")),
        ],
    ]
}

/// Build the `DOMAIN\user` (or bare `user` without a domain) principal used
/// for the owner-only ACL. Mirrors the Agent token/grant store precedent and
/// is pure so the resolution rules run in tests on every platform.
#[cfg(any(target_os = "windows", test))]
fn windows_owner_principal(user: &str, domain: &str) -> Result<String, String> {
    if user.trim().is_empty() {
        return Err("could not restrict Windows CA ACL: USERNAME is unavailable".to_string());
    }
    if domain.trim().is_empty() {
        Ok(user.to_string())
    } else {
        Ok(format!("{domain}\\{user}"))
    }
}

#[cfg(target_os = "windows")]
fn current_windows_owner_principal() -> Result<String, String> {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    windows_owner_principal(&user, &domain)
}

#[cfg(target_os = "windows")]
fn ca_acl_error(target: &str, path: &Path, reason: String) -> TlsManagerError {
    tracing::error!(
        event = "windows_ca_acl_hardening_failed",
        target,
        path = %path.to_string_lossy(),
        reason = %reason,
        "windows_ca_acl_hardening_failed"
    );
    TlsManagerError::PermissionHardeningFailed {
        target: target.to_string(),
        path: path.to_string_lossy().into_owned(),
        reason,
    }
}

/// Apply an explicit owner-only ACL to one CA path (Windows only). Every step
/// is fail-closed: a missing principal, spawn failure or non-zero `icacls`
/// exit returns a structured [`TlsManagerError::PermissionHardeningFailed`]
/// error and logs the target, path and reason. Nothing silently falls back to
/// inherited ACLs.
#[cfg(target_os = "windows")]
fn restrict_windows_ca_acl(path: &Path, target: WindowsAclTarget) -> Result<(), TlsManagerError> {
    use aiproxy_sys_util::CommandExt;
    use std::process::Command;

    let target_name = match target {
        WindowsAclTarget::File => "root_key",
        WindowsAclTarget::Directory => "cert_dir",
    };
    let principal = current_windows_owner_principal()
        .map_err(|reason| ca_acl_error(target_name, path, reason))?;

    for args in windows_owner_only_acl_commands(path, &principal, target) {
        let step = args
            .get(1)
            .map(|arg| arg.to_string_lossy().into_owned())
            .unwrap_or_default();
        let output = Command::new("icacls")
            .args(&args)
            .no_window()
            .output()
            .map_err(|error| {
                ca_acl_error(
                    target_name,
                    path,
                    format!("failed to spawn icacls ({step}): {error}"),
                )
            })?;
        if output.status.success() {
            continue;
        }
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(ca_acl_error(
            target_name,
            path,
            format!(
                "icacls {step} exited with {:?}: {}",
                output.status.code(),
                if detail.is_empty() {
                    "no output captured"
                } else {
                    &detail
                }
            ),
        ));
    }
    Ok(())
}

/// Delete `path` if it exists; a NotFound entry is treated as success so
/// removal flows are idempotent. Any other IO error is surfaced to the caller.
fn remove_file_if_present(path: &Path) -> Result<(), TlsManagerError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(TlsManagerError::StorageError(format!(
            "failed to remove {}: {e}",
            path.to_string_lossy()
        ))),
    }
}

/// Write a file atomically via temp-file + rename, so a crash mid-write never
/// leaves a truncated/partial file (M13). When `secret` is true the temp file
/// is created with mode 0600 on unix (H2), eliminating the umask exposure
/// window. On Windows the caller (`save_root_cert`) hardens the cert directory
/// before writing the key, so the temp file only inherits owner-only access
/// and `harden_root_key` then replaces that inherited ACL with an explicit
/// owner ACE (O-3). The temp file is created in the same directory as `path`
/// so the rename is atomic on the same filesystem (POSIX `rename`, Windows
/// `MoveFileEx` with `MOVEFILE_REPLACE_EXISTING`).
fn write_file_atomic(path: &Path, contents: &str, secret: bool) -> Result<(), TlsManagerError> {
    let dir = path.parent().ok_or_else(|| {
        TlsManagerError::StorageError("destination path has no parent directory".to_string())
    })?;
    let pid = std::process::id();
    let tmp = dir.join(format!(
        ".{}-{}-{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("aiproxy"),
        pid,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    ));

    // Write the temp file with the appropriate permissions.
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        if secret {
            options.mode(0o600);
        }
        let mut file = options.open(&tmp).map_err(|e| {
            TlsManagerError::StorageError(format!("failed to create temp file: {e}"))
        })?;
        if let Err(e) = file.write_all(contents.as_bytes()) {
            // A failed write can leave a partial secret on disk; remove it,
            // mirroring the rename-failure cleanup below.
            let _ = std::fs::remove_file(&tmp);
            return Err(TlsManagerError::StorageError(format!(
                "failed to write temp file: {e}"
            )));
        }
        if let Err(e) = file.sync_all() {
            let _ = std::fs::remove_file(&tmp);
            return Err(TlsManagerError::StorageError(format!(
                "failed to sync temp file: {e}"
            )));
        }
    }
    #[cfg(not(unix))]
    {
        // Windows: the directory was hardened before this write and the private
        // key gets an explicit owner-only ACL right after creation (O-3).
        let _ = secret;
        if let Err(e) = std::fs::write(&tmp, contents) {
            // A failed write can leave a partial secret on disk; remove it,
            // mirroring the rename-failure cleanup below.
            let _ = std::fs::remove_file(&tmp);
            return Err(TlsManagerError::StorageError(format!(
                "failed to write temp file: {e}"
            )));
        }
    }

    // Rename is atomic on the same filesystem.
    if let Err(e) = std::fs::rename(&tmp, path) {
        // Clean up the temp file on rename failure.
        let _ = std::fs::remove_file(&tmp);
        return Err(TlsManagerError::StorageError(format!(
            "failed to rename temp file into place: {e}"
        )));
    }
    Ok(())
}

/// Whether `pem` contains a complete, well-formed PEM block of the given type
/// (`-----BEGIN {label}-----` ... `-----END {label}-----` with a base64 body
/// that decodes without error). Used by [`CertStorage::root_cert_exists`] (M14)
/// to reject truncated/corrupt PEM files that still contain a BEGIN fence.
fn pem_block_is_complete(pem: &str, label: &str) -> bool {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let Some(begin_idx) = pem.find(&begin) else {
        return false;
    };
    // Search for the END fence after the BEGIN fence.
    let rest = &pem[begin_idx + begin.len()..];
    let Some(end_idx) = rest.find(&end) else {
        return false; // truncated — no closing fence
    };
    // Extract the base64 body between the fences, stripping any PEM headers
    // (e.g. "Proc-Type") and whitespace/newlines.
    let body = rest[..end_idx]
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.contains(':') // skip header lines like "Proc-Type: 4"
        })
        .collect::<String>();
    // The body must be non-empty base64 that decodes. base64::decode rejects
    // truncated/illegal-length input, which is the torn-write signal.
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_storage_path_under_app_data_dir() {
        let storage = CertStorage::resolve().unwrap();
        let path = storage.cert_dir();
        assert!(path.to_string_lossy().contains("aiproxy"));
        assert!(path.to_string_lossy().contains("certs"));
    }

    #[test]
    fn reports_root_cert_missing_when_no_file_exists() {
        let storage = CertStorage::new_in_temp_dir();
        assert!(!storage.root_cert_exists());
    }

    #[test]
    fn saves_and_loads_root_cert() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        assert!(storage.root_cert_exists());

        let loaded_pem = storage.load_root_cert_pem().unwrap();
        assert!(loaded_pem.contains("BEGIN CERTIFICATE"));
    }

    // M14: root_cert_exists must return false for empty/corrupt files, not just
    // missing files. A torn write (pre-M13) or external corruption could leave a
    // file that "exists" but is unparseable; bootstrap should regenerate.
    #[test]
    fn m14_root_cert_exists_false_for_empty_files() {
        let storage = CertStorage::new_in_temp_dir();
        std::fs::create_dir_all(storage.cert_dir()).unwrap();
        std::fs::write(storage.root_cert_path(), "").unwrap();
        std::fs::write(storage.root_key_path(), "").unwrap();
        assert!(
            !storage.root_cert_exists(),
            "empty files must not count as a valid cert pair"
        );
    }

    // M14: files without valid PEM fences must not count as existing.
    #[test]
    fn m14_root_cert_exists_false_for_missing_pem_fence() {
        let storage = CertStorage::new_in_temp_dir();
        std::fs::create_dir_all(storage.cert_dir()).unwrap();
        std::fs::write(storage.root_cert_path(), "not a cert").unwrap();
        std::fs::write(storage.root_key_path(), "not a key").unwrap();
        assert!(
            !storage.root_cert_exists(),
            "files without PEM fences must not count as a valid cert pair"
        );
    }

    // M14: a truncated PEM that still contains the BEGIN fence but is cut
    // mid-base64 (realistic torn-write shape) must NOT count as existing.
    // The earlier `contains("BEGIN CERTIFICATE")` check returned true for this,
    // causing generate_root_certificate_impl to skip regeneration and then
    // fail in load_from_pem.
    #[test]
    fn m14_root_cert_exists_false_for_truncated_pem() {
        let storage = CertStorage::new_in_temp_dir();
        std::fs::create_dir_all(storage.cert_dir()).unwrap();
        // Truncated cert: has BEGIN fence + partial base64, no END fence.
        std::fs::write(
            storage.root_cert_path(),
            "-----BEGIN CERTIFICATE-----\nMIIBxTCCAWugAwIBAgIUd4\n",
        )
        .unwrap();
        // Truncated key: same shape.
        std::fs::write(
            storage.root_key_path(),
            "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49\n",
        )
        .unwrap();
        assert!(
            !storage.root_cert_exists(),
            "truncated PEM (BEGIN fence but no END / illegal base64) must not count as valid"
        );
    }

    // M14: a PEM with both fences but a body whose base64 length is illegal
    // (truncated mid-block) must be rejected.
    #[test]
    fn m14_pem_block_is_complete_rejects_truncated_body() {
        // Valid base64 in a complete block → true.
        assert!(pem_block_is_complete(
            "-----BEGIN CERTIFICATE-----\nMIIBxTCCAWugAwIBAgIUd4Q=\n-----END CERTIFICATE-----\n",
            "CERTIFICATE",
        ));
        // Truncated: no END fence → false.
        assert!(!pem_block_is_complete(
            "-----BEGIN CERTIFICATE-----\nMIIBxTCCAWugAwIBAgIUd4\n",
            "CERTIFICATE",
        ));
        // END fence but illegal-length base64 → false.
        assert!(!pem_block_is_complete(
            "-----BEGIN CERTIFICATE-----\nMI\n-----END CERTIFICATE-----\n",
            "CERTIFICATE",
        ));
        // No BEGIN fence → false.
        assert!(!pem_block_is_complete("not a pem at all", "CERTIFICATE"));
        // Wrong label → false.
        assert!(!pem_block_is_complete(
            "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBCIUd4Q=\n-----END PRIVATE KEY-----\n",
            "CERTIFICATE",
        ));
    }

    // M14: a valid pair (after save_root_cert) must report true. This overlaps
    // with saves_and_loads_root_cert but explicitly pins the M14 contract.
    #[test]
    fn m14_root_cert_exists_true_for_valid_pair() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        assert!(storage.root_cert_exists());
    }

    // M13: save_root_cert must write atomically — after a successful save, no
    // stray temp files should remain in the cert dir.
    #[test]
    fn m13_save_root_cert_leaves_no_temp_files() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(storage.cert_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "no temp files should remain after atomic save, found {:?}",
            leftovers.iter().map(|e| e.file_name()).collect::<Vec<_>>()
        );
    }

    // remove_root_cert must delete the key, cert, and installable copy, leaving
    // the storage back in the "not generated" state.
    #[test]
    fn remove_root_cert_deletes_all_three_files() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        assert!(storage.root_cert_exists());

        storage.remove_root_cert().unwrap();

        assert!(!storage.root_key_path().exists());
        assert!(!storage.root_cert_path().exists());
        assert!(!storage.root_cert_install_path().exists());
        assert!(
            !storage.root_cert_exists(),
            "after removal the storage must report no usable cert pair"
        );
    }

    // Removal must be idempotent: an empty (or already-removed) cert dir is a
    // success, so a partially-removed install can be re-removed cleanly.
    #[test]
    fn remove_root_cert_is_idempotent_when_files_missing() {
        let storage = CertStorage::new_in_temp_dir();
        std::fs::create_dir_all(storage.cert_dir()).unwrap();
        // No files ever written; removal must still succeed.
        storage.remove_root_cert().unwrap();
        // And a second call after a real removal must also succeed.
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        storage.remove_root_cert().unwrap();
        storage.remove_root_cert().unwrap();
    }

    // Removal must flush the shared host cache (same contract as a CA
    // rotation): cached leaf certs signed by the removed root must never be
    // re-served by any clone holding the old storage.
    #[test]
    fn remove_root_cert_flushes_host_cache() {
        let storage = CertStorage::new_in_temp_dir();
        let cloned = storage.clone();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        let _ = storage
            .get_or_create_host_certified_key(&root_ca, "example.com")
            .unwrap();
        assert_eq!(storage.host_cache.lock().unwrap().len(), 1);

        storage.remove_root_cert().unwrap();

        assert!(
            cloned.host_cache.lock().unwrap().is_empty(),
            "remove_root_cert must flush the shared host cache"
        );
    }

    // H2: the private key must be created with owner-only permissions from the
    // outset, not left world-readable until a later chmod. This test verifies
    // the key file mode immediately after save_root_cert, with no intervening
    // chmod step.
    #[cfg(unix)]
    #[test]
    fn h2_root_key_created_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        let mode = std::fs::metadata(storage.root_key_path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "root key must be 0600 immediately after save (got {mode:#o})"
        );
    }

    // H2: write_file_atomic with secret=true creates 0600 files on unix.
    #[cfg(unix)]
    #[test]
    fn h2_write_secret_file_creates_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("aiproxy-h2-secret-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test-key.pem");
        write_file_atomic(&path, "secret contents", true).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "write_file_atomic(secret=true) must create 0600"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cloned_storage_shares_host_cache() {
        let storage = CertStorage::new_in_temp_dir();
        let cloned = storage.clone();
        let root_ca = RootCaPair::generate().unwrap();

        let original_key = storage
            .get_or_create_host_certified_key(&root_ca, "example.com")
            .unwrap();
        let cloned_key = cloned
            .get_or_create_host_certified_key(&root_ca, "example.com")
            .unwrap();

        assert!(Arc::ptr_eq(&original_key, &cloned_key));
    }

    // M8: clearing the host cache must flush ALL clones sharing the underlying
    // Arc<Mutex<host_cache>>. After a root-CA rotation, an in-flight resolver
    // holding an old CertStorage clone would otherwise keep serving leaf certs
    // signed by the OLD root; flushing before installing the new manager forces
    // re-signing with the new root.
    #[test]
    fn clear_host_cache_flushes_all_clones() {
        let storage = CertStorage::new_in_temp_dir();
        let cloned = storage.clone();
        let root_ca = RootCaPair::generate().unwrap();

        // Populate the shared cache via the clone.
        let _ = cloned
            .get_or_create_host_certified_key(&root_ca, "example.com")
            .unwrap();
        {
            let cache = storage.host_cache.lock().unwrap_or_else(|e| e.into_inner());
            assert_eq!(cache.len(), 1, "cache should hold the populated entry");
        }

        // Clearing via the original must empty the clone's view too.
        storage.clear_host_cache();
        {
            let cache = cloned.host_cache.lock().unwrap_or_else(|e| e.into_inner());
            assert!(
                cache.is_empty(),
                "clear_host_cache must flush shared clones"
            );
        }
    }

    // H8: the per-host single-flight mechanism must (a) hand back the SAME
    // slot Arc for the same hostname across concurrent callers (so they
    // serialize on one sign instead of racing), (b) hand back DIFFERENT slots
    // for different hostnames (so unrelated hosts don't serialize), and
    // (c) be flushed by clear_host_cache so a CA rotation forces fresh signs.
    #[test]
    fn inflight_slot_is_shared_per_host() {
        let storage = CertStorage::new_in_temp_dir();

        // Same host requested twice (concurrently, simulating two handshakes):
        // must return the same slot Arc.
        let slot_a = {
            let mut inflight = storage.inflight.lock().unwrap();
            Arc::clone(
                inflight
                    .entry("a.example.com".to_string())
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        let slot_a2 = {
            let mut inflight = storage.inflight.lock().unwrap();
            Arc::clone(
                inflight
                    .entry("a.example.com".to_string())
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        assert!(
            Arc::ptr_eq(&slot_a, &slot_a2),
            "same-host requests must share one single-flight slot"
        );

        // A different host must get a distinct slot.
        let slot_b = {
            let mut inflight = storage.inflight.lock().unwrap();
            Arc::clone(
                inflight
                    .entry("b.example.com".to_string())
                    .or_insert_with(|| Arc::new(Mutex::new(()))),
            )
        };
        assert!(
            !Arc::ptr_eq(&slot_a, &slot_b),
            "different hosts must NOT share a single-flight slot"
        );
    }

    // H8: clear_host_cache must also flush the inflight table, so a CA rotation
    // doesn't let a pending single-flight waiter reuse a slot started against
    // the old CA.
    #[test]
    fn clear_host_cache_flushes_inflight_table() {
        let storage = CertStorage::new_in_temp_dir();
        {
            let mut inflight = storage.inflight.lock().unwrap();
            inflight.insert("a.example.com".to_string(), Arc::new(Mutex::new(())));
            inflight.insert("b.example.com".to_string(), Arc::new(Mutex::new(())));
        }
        assert_eq!(
            storage.inflight.lock().unwrap().len(),
            2,
            "precondition: two inflight slots"
        );

        storage.clear_host_cache();

        assert!(
            storage.inflight.lock().unwrap().is_empty(),
            "clear_host_cache must flush the inflight single-flight table"
        );
    }

    // H8: prune_inflight_to_threshold must (a) drop slots whose host is already
    // cached (redundant — future resolvers hit the cache), (b) KEEP slots for
    // hosts NOT yet cached (so an in-progress waiter keeps its slot), and
    // (c) be a no-op when under the threshold. This is the bound that prevents
    // a stream of unique cold SNI hostnames from growing the inflight table
    // unboundedly for the process lifetime.
    #[test]
    fn prune_inflight_drops_cached_hosts_keeps_cold_hosts() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();

        // Cache two hosts (so they'd be redundant inflight slots).
        let _ = storage
            .get_or_create_host_certified_key(&root_ca, "cached-a.example.com")
            .unwrap();
        let _ = storage
            .get_or_create_host_certified_key(&root_ca, "cached-b.example.com")
            .unwrap();

        // Seed the inflight table with 3 slots: 2 cached hosts + 1 cold host.
        {
            let mut inflight = storage.inflight.lock().unwrap();
            inflight.insert("cached-a.example.com".into(), Arc::new(Mutex::new(())));
            inflight.insert("cached-b.example.com".into(), Arc::new(Mutex::new(())));
            inflight.insert("cold.example.com".into(), Arc::new(Mutex::new(())));
        }

        // Threshold 1: only triggers because len(3) > 1. Must drop the two
        // cached hosts but keep the cold one.
        storage.prune_inflight_to_threshold(1);
        {
            let inflight = storage.inflight.lock().unwrap();
            assert_eq!(
                inflight.len(),
                1,
                "prune must drop cached-host slots, keep cold-host slots"
            );
            assert!(
                inflight.contains_key("cold.example.com"),
                "cold-host slot must survive prune so its waiter keeps it"
            );
            assert!(
                !inflight.contains_key("cached-a.example.com")
                    && !inflight.contains_key("cached-b.example.com"),
                "cached-host slots must be pruned (redundant vs the cache fast path)"
            );
        }

        // Below the threshold: no-op (does not raise an error or panic).
        storage.prune_inflight_to_threshold(10);
        assert_eq!(
            storage.inflight.lock().unwrap().len(),
            1,
            "prune below threshold must be a no-op"
        );
    }

    // Regression: clear_host_cache (CA rotation) and prune_inflight_to_threshold
    // (resolver post-sign) acquire host_cache + inflight in the SAME order
    // (inflight → host_cache). An inverted order would deadlock under
    // contention. This test hammers both paths concurrently under a deadline;
    // if it deadlocks the test times out rather than completing.
    #[test]
    fn clear_host_cache_and_prune_do_not_deadlock() {
        use std::sync::Arc;
        use std::thread;
        let storage = Arc::new(CertStorage::new_in_temp_dir());
        let root_ca = RootCaPair::generate().unwrap();
        // Pre-populate so prune has something to consider.
        for i in 0..8 {
            let host = format!("host{i}.example.com");
            let _ = storage.get_or_create_host_certified_key(&root_ca, &host);
            storage
                .inflight
                .lock()
                .unwrap()
                .insert(host, Arc::new(Mutex::new(())));
        }

        let s1 = Arc::clone(&storage);
        let s2 = Arc::clone(&storage);
        let h1 = thread::spawn(move || {
            for _ in 0..200 {
                s1.clear_host_cache();
            }
        });
        let h2 = thread::spawn(move || {
            for _ in 0..200 {
                // threshold 0 forces the prune branch every call.
                s2.prune_inflight_to_threshold(0);
            }
        });
        // join would block forever on a real deadlock; the test harness
        // timeout surfaces that as a failure.
        h1.join().expect("clear thread must not deadlock");
        h2.join().expect("prune thread must not deadlock");
    }

    #[test]
    fn lru_cache_evicts_oldest_entries() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();

        // Fill cache beyond capacity (512)
        for i in 0..513 {
            let hostname = format!("host{}.example.com", i);
            let _ = storage.get_or_create_host_certified_key(&root_ca, &hostname);
        }

        let mut cache = storage.host_cache.lock().unwrap_or_else(|e| e.into_inner());
        assert!(cache.len() <= 512);
        // The first entry should have been evicted
        assert!(cache.get(&"host0.example.com".to_string()).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn root_key_file_has_restricted_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        let mode = std::fs::metadata(storage.root_key_path())
            .expect("root key file exists")
            .permissions()
            .mode();
        // Group and other must have no permissions on the private key.
        assert_eq!(
            mode & 0o077,
            0,
            "root key must not be accessible by group/other (mode={mode:o})"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cert_dir_created_with_restricted_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        let dir_mode = std::fs::metadata(storage.cert_dir())
            .expect("cert dir exists")
            .permissions()
            .mode();
        assert_eq!(
            dir_mode & 0o077,
            0,
            "cert dir must not be accessible by group/other (mode={dir_mode:o})"
        );
    }

    #[cfg(unix)]
    #[test]
    fn existing_loose_cert_dir_tightened_on_save() {
        use std::os::unix::fs::PermissionsExt;
        let storage = CertStorage::new_in_temp_dir();
        // Pre-create the cert dir with loose perms, mirroring an install made
        // before the 0700 baseline (DirBuilder::create won't tighten it).
        std::fs::create_dir_all(storage.cert_dir()).unwrap();
        std::fs::set_permissions(storage.cert_dir(), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        let dir_mode = std::fs::metadata(storage.cert_dir())
            .expect("cert dir exists")
            .permissions()
            .mode();
        assert_eq!(
            dir_mode & 0o077,
            0,
            "pre-existing loose cert dir must be tightened to 0o700 on save (mode={dir_mode:o})"
        );
    }

    #[cfg(unix)]
    #[test]
    fn legacy_root_key_permissions_tightened_on_load() {
        use std::os::unix::fs::PermissionsExt;
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        // Simulate a legacy install: write the key with loose 0644 perms.
        std::fs::create_dir_all(storage.cert_dir()).unwrap();
        std::fs::write(storage.root_cert_path(), root_ca.cert_pem()).unwrap();
        std::fs::write(storage.root_key_path(), root_ca.key_pem()).unwrap();
        std::fs::set_permissions(
            storage.root_key_path(),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        // Sanity: the legacy perms are loose before migration.
        let before = std::fs::metadata(storage.root_key_path())
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(before & 0o077, 0, "precondition: legacy key is loose");

        storage.ensure_secure_permissions().unwrap();

        let after = std::fs::metadata(storage.root_key_path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(
            after & 0o077,
            0,
            "legacy root key must be tightened to 0o600 on load (mode={after:o})"
        );
    }

    // ---------------------------------------------------------------------
    // O-3: explicit owner-only ACL for the Windows CA private key / cert dir.
    // ---------------------------------------------------------------------

    /// Test double that records the hardening steps and injects failures at a
    /// chosen step, so fail-closed cleanup is exercised on every platform.
    struct FakePermissionGuard {
        fail_directory: bool,
        fail_key: bool,
        fail_all: bool,
        calls: std::cell::RefCell<Vec<&'static str>>,
    }

    impl FakePermissionGuard {
        fn new() -> Self {
            Self {
                fail_directory: false,
                fail_key: false,
                fail_all: false,
                calls: std::cell::RefCell::new(Vec::new()),
            }
        }

        fn failing_at(mut self, step: &'static str) -> Self {
            match step {
                "directory" => self.fail_directory = true,
                "key" => self.fail_key = true,
                "all" => self.fail_all = true,
                other => panic!("unknown fake guard step: {other}"),
            }
            self
        }

        fn calls(&self) -> Vec<&'static str> {
            self.calls.borrow().clone()
        }

        fn failure(target: &str, path: &Path) -> TlsManagerError {
            TlsManagerError::PermissionHardeningFailed {
                target: target.to_string(),
                path: path.to_string_lossy().into_owned(),
                reason: "injected ACL failure".to_string(),
            }
        }
    }

    impl CertPermissionGuard for FakePermissionGuard {
        fn harden_directory(&self, dir: &Path) -> Result<(), TlsManagerError> {
            self.calls.borrow_mut().push("directory");
            if self.fail_directory {
                Err(Self::failure("cert_dir", dir))
            } else {
                Ok(())
            }
        }

        fn harden_root_key(&self, key: &Path) -> Result<(), TlsManagerError> {
            self.calls.borrow_mut().push("root_key");
            if self.fail_key {
                Err(Self::failure("root_key", key))
            } else {
                Ok(())
            }
        }

        fn harden_all(&self, _key: &Path, dir: &Path) -> Result<(), TlsManagerError> {
            self.calls.borrow_mut().push("all");
            if self.fail_all {
                Err(Self::failure("cert_dir", dir))
            } else {
                Ok(())
            }
        }

        fn removes_material_on_hardening_failure(&self) -> bool {
            // Exercise the fail-closed cleanup path on every platform's tests;
            // production Unix keeps its historical chmod-error behavior.
            true
        }
    }

    fn lossy_args(args: &[std::ffi::OsString]) -> Vec<String> {
        args.iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn windows_acl_commands_grant_only_the_owner_and_keep_args_separate() {
        let path =
            Path::new(r"C:\Users\Jane Doe\AppData\Roaming\aiproxy\certs\aiproxy-root-ca-key.pem");
        let file_commands =
            windows_owner_only_acl_commands(path, r"DOMAIN\Jane Doe", WindowsAclTarget::File);
        assert_eq!(file_commands.len(), 2, "reset + inheritance/grant pass");
        assert_eq!(
            lossy_args(&file_commands[0]),
            vec![
                path.to_string_lossy().into_owned(),
                "/reset".into(),
                "/Q".into()
            ]
        );
        assert_eq!(
            lossy_args(&file_commands[1]),
            vec![
                path.to_string_lossy().into_owned(),
                "/inheritance:r".into(),
                "/grant:r".into(),
                r"DOMAIN\Jane Doe:F".into(),
            ]
        );
        // The path stays one literal argument (spaces are not split and no
        // shell quoting/mangling is introduced).
        assert_eq!(
            file_commands[1][0],
            path.as_os_str().to_os_string(),
            "path must be passed verbatim as a single argv entry"
        );
        assert!(!lossy_args(&file_commands[1])
            .iter()
            .any(|arg| arg.contains(" / ")));

        let dir_path = Path::new(r"C:\Users\Jane Doe\AppData\Roaming\aiproxy\certs");
        let dir_commands = windows_owner_only_acl_commands(
            dir_path,
            r"DOMAIN\Jane Doe",
            WindowsAclTarget::Directory,
        );
        assert_eq!(
            lossy_args(&dir_commands[1]),
            vec![
                dir_path.to_string_lossy().into_owned(),
                "/inheritance:r".into(),
                "/grant:r".into(),
                r"DOMAIN\Jane Doe:(OI)(CI)F".into(),
            ],
            "directory grants must be inheritable so future CA files stay owner-only"
        );
        // No invocation asks for a shell; `/grant:r` must be the only grant.
        for args in file_commands.iter().chain(dir_commands.iter()) {
            let lossy = lossy_args(args);
            assert!(
                !lossy.iter().any(|arg| arg == "/T" || arg == "/grant"),
                "must not broaden the ACL or recurse into unrelated files: {lossy:?}"
            );
        }
        for args in file_commands
            .iter()
            .skip(1)
            .chain(dir_commands.iter().skip(1))
        {
            assert!(lossy_args(args).iter().any(|arg| arg == "/inheritance:r"));
        }
    }

    #[test]
    fn windows_acl_principal_resolution_rules() {
        assert_eq!(
            windows_owner_principal("jane", "DOMAIN").unwrap(),
            r"DOMAIN\jane"
        );
        assert_eq!(
            windows_owner_principal("Jane Doe", "DOMAIN").unwrap(),
            r"DOMAIN\Jane Doe"
        );
        assert_eq!(
            windows_owner_principal("jane", "   ").unwrap(),
            "jane",
            "a missing domain falls back to the bare user name"
        );
        for (user, domain) in [("", "DOMAIN"), ("   ", "DOMAIN"), ("", "")] {
            let error = windows_owner_principal(user, domain).unwrap_err();
            assert!(
                error.contains("USERNAME is unavailable"),
                "missing USERNAME must fail closed with a reason, got: {error}"
            );
        }
    }

    #[test]
    fn acl_save_success_calls_hardening_steps_in_order() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        let guard = FakePermissionGuard::new();
        storage
            .save_root_cert_with(root_ca.cert_pem(), root_ca.key_pem(), &guard)
            .unwrap();
        assert_eq!(guard.calls(), vec!["directory", "root_key", "all"]);
        assert!(storage.root_cert_exists());
        assert!(storage.root_key_path().exists());
        assert!(storage.root_cert_path().exists());
        assert!(storage.root_cert_install_path().exists());
    }

    // The directory must be hardened before the key temp file is created so
    // Windows' inherited ACL on the new key can only ever be owner-only.
    #[test]
    fn acl_save_hardens_directory_before_writing_the_key() {
        struct DirectoryFirstGuard {
            key_path: PathBuf,
            dir_path: PathBuf,
        }
        impl CertPermissionGuard for DirectoryFirstGuard {
            fn harden_directory(&self, dir: &Path) -> Result<(), TlsManagerError> {
                assert_eq!(dir, self.dir_path.as_path());
                assert!(
                    !self.key_path.exists(),
                    "the private key must not exist before the directory is hardened"
                );
                Ok(())
            }
            fn harden_root_key(&self, key: &Path) -> Result<(), TlsManagerError> {
                assert!(
                    key.exists(),
                    "key must exist when the explicit key pass runs"
                );
                Ok(())
            }
            fn harden_all(&self, _key: &Path, _dir: &Path) -> Result<(), TlsManagerError> {
                Ok(())
            }
        }

        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        let guard = DirectoryFirstGuard {
            key_path: storage.root_key_path().to_path_buf(),
            dir_path: storage.cert_dir().to_path_buf(),
        };
        storage
            .save_root_cert_with(root_ca.cert_pem(), root_ca.key_pem(), &guard)
            .unwrap();
    }

    #[test]
    fn acl_directory_failure_leaves_existing_ca_untouched() {
        let storage = CertStorage::new_in_temp_dir();
        std::fs::create_dir_all(storage.cert_dir()).unwrap();
        std::fs::write(storage.root_cert_path(), "old-cert").unwrap();
        std::fs::write(storage.root_key_path(), "old-key").unwrap();
        std::fs::write(storage.root_cert_install_path(), "old-install").unwrap();

        let root_ca = RootCaPair::generate().unwrap();
        let guard = FakePermissionGuard::new().failing_at("directory");
        let error = storage
            .save_root_cert_with(root_ca.cert_pem(), root_ca.key_pem(), &guard)
            .unwrap_err();
        match &error {
            TlsManagerError::PermissionHardeningFailed { target, reason, .. } => {
                assert_eq!(target, "cert_dir");
                assert_eq!(reason, "injected ACL failure");
            }
            other => panic!("expected PermissionHardeningFailed, got {other:?}"),
        }
        // Nothing was written, so the working install is preserved.
        assert_eq!(
            std::fs::read_to_string(storage.root_key_path()).unwrap(),
            "old-key"
        );
        assert_eq!(
            std::fs::read_to_string(storage.root_cert_path()).unwrap(),
            "old-cert"
        );
        assert_eq!(
            std::fs::read_to_string(storage.root_cert_install_path()).unwrap(),
            "old-install"
        );
        assert!(
            !storage.root_cert_exists(),
            "old material was intentionally not a valid pair; still untouched"
        );
        assert_eq!(guard.calls(), vec!["directory"]);
    }

    #[test]
    fn acl_key_failure_removes_freshly_written_material() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        let guard = FakePermissionGuard::new().failing_at("key");
        let error = storage
            .save_root_cert_with(root_ca.cert_pem(), root_ca.key_pem(), &guard)
            .unwrap_err();
        match &error {
            TlsManagerError::PermissionHardeningFailed {
                target,
                path,
                reason,
            } => {
                assert_eq!(target, "root_key");
                assert_eq!(path, &storage.root_key_path().to_string_lossy());
                assert_eq!(reason, "injected ACL failure");
            }
            other => panic!("expected PermissionHardeningFailed, got {other:?}"),
        }
        assert!(
            !storage.root_key_path().exists(),
            "key must be removed fail-closed"
        );
        assert!(!storage.root_cert_path().exists());
        assert!(!storage.root_cert_install_path().exists());
        assert!(!storage.root_cert_exists());
        assert_eq!(guard.calls(), vec!["directory", "root_key"]);
    }

    #[test]
    fn acl_final_pass_failure_removes_freshly_written_material() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        let guard = FakePermissionGuard::new().failing_at("all");
        let error = storage
            .save_root_cert_with(root_ca.cert_pem(), root_ca.key_pem(), &guard)
            .unwrap_err();
        assert!(matches!(
            error,
            TlsManagerError::PermissionHardeningFailed { .. }
        ));
        assert!(!storage.root_key_path().exists());
        assert!(!storage.root_cert_path().exists());
        assert!(!storage.root_cert_install_path().exists());
        assert_eq!(guard.calls(), vec!["directory", "root_key", "all"]);
    }

    #[test]
    fn ensure_secure_permissions_propagates_acl_failure() {
        let storage = CertStorage::new_in_temp_dir();
        let guard = FakePermissionGuard::new().failing_at("all");
        let error = storage.ensure_secure_permissions_with(&guard).unwrap_err();
        assert!(matches!(
            error,
            TlsManagerError::PermissionHardeningFailed { .. }
        ));
        assert_eq!(guard.calls(), vec!["all"]);
    }

    // Real Windows ACL check: after a real save the key and cert dir expose a
    // single explicit owner ACE and no inherited entries. Only runs on
    // Windows, where `icacls` exists.
    #[cfg(windows)]
    #[test]
    fn windows_save_applies_owner_only_acl_to_key_and_cert_dir() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        storage
            .save_root_cert(root_ca.cert_pem(), root_ca.key_pem())
            .unwrap();
        let principal = current_windows_owner_principal().unwrap();

        for (label, path) in [
            ("root_key", storage.root_key_path()),
            ("cert_dir", storage.cert_dir()),
        ] {
            let output = std::process::Command::new("icacls")
                .arg(path)
                .output()
                .expect("icacls must be runnable on Windows");
            assert!(
                output.status.success(),
                "icacls {label} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                stdout.contains(&format!("{principal}:")),
                "{label} ACL must explicitly grant the owner {principal}: {stdout}"
            );
            assert!(
                !stdout.contains("(I)"),
                "{label} ACL must not contain inherited entries: {stdout}"
            );
            assert!(
                !stdout.contains("Everyone"),
                "{label} ACL must not grant Everyone: {stdout}"
            );
        }
    }

    // Migration of a legacy install: a pre-existing loose cert dir / key with
    // an explicit Everyone ACE must be reset to owner-only by
    // ensure_secure_permissions (not just masked by inherited entries).
    #[cfg(windows)]
    #[test]
    fn windows_existing_explicit_grants_are_reset_to_owner_only() {
        let storage = CertStorage::new_in_temp_dir();
        let root_ca = RootCaPair::generate().unwrap();
        std::fs::create_dir_all(storage.cert_dir()).unwrap();
        std::fs::write(storage.root_key_path(), root_ca.key_pem()).unwrap();
        for (path, grant) in [
            (storage.cert_dir(), "*S-1-1-0:(OI)(CI)(R)"),
            (storage.root_key_path(), "*S-1-1-0:(R)"),
        ] {
            let status = std::process::Command::new("icacls")
                .arg(path)
                .arg("/grant")
                .arg(grant)
                .output()
                .expect("icacls must be runnable on Windows");
            assert!(
                status.status.success(),
                "precondition grant failed for {path:?}: {}",
                String::from_utf8_lossy(&status.stderr)
            );
        }
        let before = std::process::Command::new("icacls")
            .arg(storage.root_key_path())
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&before.stdout).contains("(R)"),
            "precondition: legacy key has a loose explicit grant"
        );

        storage.ensure_secure_permissions().unwrap();

        let principal = current_windows_owner_principal().unwrap();
        for (label, path) in [
            ("root_key", storage.root_key_path()),
            ("cert_dir", storage.cert_dir()),
        ] {
            let output = std::process::Command::new("icacls")
                .arg(path)
                .output()
                .unwrap();
            assert!(output.status.success());
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                stdout.contains(&format!("{principal}:")),
                "{label} should grant the owner after migration: {stdout}"
            );
            assert!(
                !stdout.contains("(I)"),
                "{label} must not keep inherited ACEs: {stdout}"
            );
            assert!(
                !stdout.contains("(R)"),
                "{label} must drop the legacy explicit Everyone grant: {stdout}"
            );
        }
    }
}
