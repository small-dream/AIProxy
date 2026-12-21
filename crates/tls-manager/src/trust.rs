use std::path::Path;
use std::time::{Duration, Instant};

const CERTIFICATE_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const CERTIFICATE_COMMAND_POLL: Duration = Duration::from_millis(20);
const CERTIFICATE_OUTPUT_LIMIT: usize = 64 * 1024;

pub(crate) fn certificate_command_output(
    command: &mut std::process::Command,
) -> std::io::Result<std::process::Output> {
    command_output_with_timeout(command, CERTIFICATE_COMMAND_TIMEOUT)
}

fn command_output_with_timeout(
    command: &mut std::process::Command,
    timeout: Duration,
) -> std::io::Result<std::process::Output> {
    use aiproxy_sys_util::CommandExt;
    use std::io::{self, Read};
    use std::process::{Output, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread;

    // A descendant can keep a pipe open after the direct child exits. Retain
    // the slot until both readers finish, bounding even those orphaned tasks.
    const MAX_COMMANDS: usize = 16;
    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) {
            ACTIVE.fetch_sub(1, Ordering::Relaxed);
        }
    }

    fn drain(
        mut reader: impl Read + Send + 'static,
        slot: Arc<Slot>,
    ) -> io::Result<mpsc::Receiver<io::Result<Vec<u8>>>> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new().spawn(move || {
            let _slot = slot;
            let mut prefix = Vec::new();
            let result = reader
                .by_ref()
                .take(CERTIFICATE_OUTPUT_LIMIT as u64)
                .read_to_end(&mut prefix)
                .and_then(|_| io::copy(&mut reader, &mut io::sink()))
                .map(|_| prefix);
            let _ = tx.send(result);
        })?;
        Ok(rx)
    }

    ACTIVE
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
            (count < MAX_COMMANDS).then_some(count + 1)
        })
        .map_err(|_| {
            tracing::error!(
                event = "certificate_command_limit_reached",
                limit = MAX_COMMANDS
            );
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "certificate command limit reached",
            )
        })?;
    let slot = Arc::new(Slot);
    let deadline = Instant::now() + timeout;
    let timed_out = || {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!(
                "certificate command timed out after {} ms",
                timeout.as_millis()
            ),
        )
    };
    let mut child = command
        .no_window()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let run = (|| {
        let stdout = drain(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing stdout"))?,
            Arc::clone(&slot),
        )?;
        let stderr = drain(
            child
                .stderr
                .take()
                .ok_or_else(|| io::Error::other("missing stderr"))?,
            Arc::clone(&slot),
        )?;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timed_out());
            }
            thread::sleep(remaining.min(CERTIFICATE_COMMAND_POLL));
        };
        let collect = |rx: mpsc::Receiver<io::Result<Vec<u8>>>| {
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|error| match error {
                    mpsc::RecvTimeoutError::Timeout => timed_out(),
                    mpsc::RecvTimeoutError::Disconnected => {
                        io::Error::other("output reader stopped")
                    }
                })?
        };
        Ok(Output {
            status,
            stdout: collect(stdout)?,
            stderr: collect(stderr)?,
        })
    })();
    if let Err(error) = &run {
        tracing::warn!(event = "certificate_command_failed", %error);
        if !matches!(child.try_wait(), Ok(Some(_))) {
            if let Err(error) = child.kill() {
                tracing::warn!(event = "certificate_command_kill_failed", %error);
            }
            // Reap asynchronously so a stalled OS process cannot extend the timeout.
            if let Err(error) = thread::Builder::new().spawn(move || {
                let _slot = slot;
                if let Err(error) = child.wait() {
                    tracing::warn!(event = "certificate_command_wait_failed", %error);
                }
            }) {
                tracing::warn!(event = "certificate_command_reaper_failed", %error);
            }
        }
    }
    run
}

/// The platform we're running on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

impl std::fmt::Display for Platform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Platform::Windows => write!(f, "windows"),
            Platform::Macos => write!(f, "macos"),
            Platform::Linux => write!(f, "linux"),
        }
    }
}

/// Detect the current platform.
pub fn detect_platform() -> Platform {
    if cfg!(target_os = "windows") {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::Macos
    } else {
        Platform::Linux
    }
}

/// Tri-state outcome of probing whether the root CA is trusted by the
/// platform trust store.
///
/// A failed probe must be distinguishable from a definitive rejection:
/// command spawn failures, non-zero exits, permission errors, unreadable
/// trust directories and unexpected output are [`TrustStatus::Unknown`],
/// never [`TrustStatus::NotTrusted`]. Callers must not render an explicit
/// "not trusted" state or steer the user into re-installing the certificate
/// for `Unknown`; they should surface `trustCheckFailed` with the reason
/// instead (see [`TrustStatus::diagnostic`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustStatus {
    /// The platform trust store contains the certificate.
    Trusted,
    /// The probe completed successfully and the certificate is not trusted.
    NotTrusted,
    /// Trust could not be determined; see the structured error for the reason.
    Unknown(TrustProbeError),
}

impl TrustStatus {
    /// Conservative boolean view: `true` only for a definitive `Trusted` result.
    pub fn is_trusted(&self) -> bool {
        matches!(self, TrustStatus::Trusted)
    }

    /// `true` only for a definitive, successfully completed "not found" probe.
    pub fn is_not_trusted(&self) -> bool {
        matches!(self, TrustStatus::NotTrusted)
    }

    /// `true` when the probe failed and trust is unknown.
    pub fn is_unknown(&self) -> bool {
        matches!(self, TrustStatus::Unknown(_))
    }

    /// Structured reason when the probe could not determine trust.
    pub fn error(&self) -> Option<&TrustProbeError> {
        match self {
            TrustStatus::Unknown(error) => Some(error),
            _ => None,
        }
    }

    /// Whether the certificate needs a (re)install/trust step. Only a
    /// definitive `NotTrusted` result qualifies: an `Unknown` probe must be
    /// retried or diagnosed instead of prompting the user to re-install a
    /// certificate that may already be trusted.
    pub fn requires_trust_flow(&self) -> bool {
        self.is_not_trusted()
    }

    /// Flatten into the diagnostic shape consumed by certificate status and
    /// diagnostic payloads (`trusted`, `trustCheckFailed`, `trustError`).
    pub fn diagnostic(&self) -> TrustDiagnostic {
        match self {
            TrustStatus::Trusted => TrustDiagnostic {
                trusted: true,
                trust_check_failed: false,
                trust_error: None,
            },
            TrustStatus::NotTrusted => TrustDiagnostic {
                trusted: false,
                trust_check_failed: false,
                trust_error: None,
            },
            TrustStatus::Unknown(error) => TrustDiagnostic {
                trusted: false,
                trust_check_failed: true,
                trust_error: Some(error.to_string()),
            },
        }
    }

    fn unknown(error: TrustProbeError) -> Self {
        TrustStatus::Unknown(error)
    }
}

/// Structured reason why a trust probe could not determine the state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustProbeError {
    /// Stable machine-readable category: `certificateReadFailed`,
    /// `certificateInvalid`, `commandSpawnFailed`, `commandFailed`,
    /// `unexpectedOutput`, `trustStoreReadFailed`, `platformUnavailable`.
    pub kind: String,
    /// Human-readable detail (command, exit status, stderr/stdout, path).
    pub message: String,
}

impl TrustProbeError {
    pub fn new(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
        }
    }

    pub fn certificate_read_failed(message: impl Into<String>) -> Self {
        Self::new("certificateReadFailed", message)
    }

    pub fn certificate_invalid(message: impl Into<String>) -> Self {
        Self::new("certificateInvalid", message)
    }

    pub fn command_spawn_failed(command: &str, message: impl Into<String>) -> Self {
        Self::new(
            "commandSpawnFailed",
            format!("{command}: {}", message.into()),
        )
    }

    pub fn command_failed(command: &str, message: impl Into<String>) -> Self {
        Self::new("commandFailed", format!("{command}: {}", message.into()))
    }

    pub fn unexpected_output(command: &str, message: impl Into<String>) -> Self {
        Self::new("unexpectedOutput", format!("{command}: {}", message.into()))
    }

    pub fn trust_store_read_failed(message: impl Into<String>) -> Self {
        Self::new("trustStoreReadFailed", message)
    }

    pub fn platform_unavailable(platform: Platform) -> Self {
        Self::new(
            "platformUnavailable",
            format!("{platform} trust probe is not available in this build"),
        )
    }
}

impl std::fmt::Display for TrustProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Flat, serializable trust diagnostic shape. Fields serialize to `trusted`,
/// `trustCheckFailed` and `trustError` (camelCase) — the contract certificate
/// status and diagnostics should expose so the UI can distinguish a definitive
/// "not trusted" from "could not verify trust".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustDiagnostic {
    pub trusted: bool,
    pub trust_check_failed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_error: Option<String>,
}

/// Probe the platform trust store and return the tri-state result.
///
/// New call sites that render a diagnosis or drive an install prompt must use
/// this (or [`TrustStatus::diagnostic`]) instead of the legacy boolean shim
/// [`is_cert_trusted_on_platform`], which necessarily folds `Unknown` into
/// `false`.
pub fn probe_cert_trust_on_platform(cert_path: &Path, platform: Platform) -> TrustStatus {
    match platform {
        Platform::Windows => probe_cert_trust_windows(cert_path),
        Platform::Macos => probe_cert_trust_macos(cert_path),
        Platform::Linux => probe_cert_trust_linux(cert_path),
    }
}

/// Legacy boolean view of [`probe_cert_trust_on_platform`].
///
/// `false` here conflates [`TrustStatus::NotTrusted`] with
/// [`TrustStatus::Unknown`] (the probe failed). It is kept only so existing
/// callers keep compiling; any caller that shows trust guidance or drives an
/// install prompt should migrate to the tri-state probe so a failed probe is
/// reported as `trustCheckFailed` with a reason instead of "not trusted".
pub fn is_cert_trusted_on_platform(cert_path: &Path, platform: Platform) -> bool {
    probe_cert_trust_on_platform(cert_path, platform).is_trusted()
}

/// Stable identifiers for the trust stores a removal attempt touches. The
/// frontend maps these to per-store manual removal commands when an automated
/// attempt fails (e.g. privilege denied). Keep in sync with API_SPEC.md.
pub mod trust_store {
    pub const WINDOWS_CURRENT_USER_ROOT: &str = "windows.currentUserRoot";
    pub const WINDOWS_LOCAL_MACHINE_ROOT: &str = "windows.localMachineRoot";
    pub const MACOS_USER_DOMAIN: &str = "macos.userDomain";
    pub const MACOS_SYSTEM_DOMAIN: &str = "macos.systemDomain";
    pub const MACOS_LOGIN_KEYCHAIN: &str = "macos.loginKeychain";
    pub const MACOS_SYSTEM_KEYCHAIN: &str = "macos.systemKeychain";
    pub const LINUX_ANCHORS: &str = "linux.anchors";
    pub const LINUX_CA_STORE: &str = "linux.caStore";
}

/// A single trust-store removal failure: which store rejected the removal and
/// why. Surfaced to the UI so it can show the manual command for that store.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustRemovalFailure {
    pub store: String,
    pub error: String,
}

/// Outcome of removing a certificate's trust across every store the platform
/// checks. Removal is best-effort PER STORE: privilege failures are the common
/// case (Windows LocalMachine Root, macOS system domain / System keychain,
/// Linux system anchor dirs + update-ca-* all need elevation), so they are
/// reported in `failed` instead of aborting the whole removal — the UI pairs
/// each failure with the platform's manual command. A store that never held
/// the certificate counts as `succeeded` (removal is idempotent).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustRemovalReport {
    pub attempted: Vec<String>,
    pub succeeded: Vec<String>,
    pub failed: Vec<TrustRemovalFailure>,
}

impl TrustRemovalReport {
    /// Record the outcome for one store. `Err` lands in `failed`; anything
    /// else (removed or simply absent) counts as `succeeded`.
    fn record(&mut self, store: &str, result: Result<(), String>) {
        self.attempted.push(store.to_string());
        match result {
            Ok(()) => self.succeeded.push(store.to_string()),
            Err(error) => self.failed.push(TrustRemovalFailure {
                store: store.to_string(),
                error,
            }),
        }
    }
}

/// Remove trust for the root CA at `cert_path` from the platform's trust
/// stores. Never fails wholesale — per-store outcomes are in the returned
/// report. The certificate file itself is not deleted here (that is
/// [`crate::CertStorage::remove_root_cert`]'s job); the file must still exist
/// when this is called because several platform commands read it to identify
/// the certificate to remove.
pub fn remove_cert_trust_on_platform(cert_path: &Path, platform: Platform) -> TrustRemovalReport {
    match platform {
        Platform::Windows => remove_cert_trust_windows(cert_path),
        Platform::Macos => remove_cert_trust_macos(cert_path),
        Platform::Linux => remove_cert_trust_linux(cert_path),
    }
}

/// Wrap a PowerShell script body in an inline script block and append the
/// arguments as single-quoted literals. `powershell -Command <text> <args>`
/// does NOT bind trailing process arguments to a top-level `param()` — they
/// are appended to the command text, so the previous `.arg()` calls left
/// `$Thumbprint`/`$Location` empty (P0-5): trust checks always printed 'False'
/// and removals always threw. Embedding the values INSIDE the command text as
/// script-block arguments binds them positionally to `param()`.
#[cfg(any(target_os = "windows", test))]
fn windows_ps_script_block_command(script_body: &str, args: &[&str]) -> String {
    let quoted = args
        .iter()
        .map(|value| format!("'{}'", value.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(" ");
    format!("& {{\n{script_body}\n}} {quoted}")
}

/// The full `-Command` text for the Windows trust check, with `thumbprint`
/// bound to the script block's `param()`.
#[cfg(any(target_os = "windows", test))]
fn windows_trust_check_command(thumbprint: &str) -> String {
    let script = r#"
param([string]$Thumbprint)
if ([string]::IsNullOrWhiteSpace($Thumbprint)) { throw 'Thumbprint is required' }
$ErrorActionPreference = 'Stop'
$normalized = ($Thumbprint -replace '[^0-9A-Fa-f]', '').ToUpperInvariant()
if ($normalized.Length -ne 40) { throw 'Thumbprint must be 40 hex characters' }
$failures = @()

$locations = @(
  [System.Security.Cryptography.X509Certificates.StoreLocation]::CurrentUser,
  [System.Security.Cryptography.X509Certificates.StoreLocation]::LocalMachine
)
foreach ($storeLocation in $locations) {
  $locationName = $storeLocation.ToString()
  $store = $null
  try {
    $store = [System.Security.Cryptography.X509Certificates.X509Store]::new(
      [System.Security.Cryptography.X509Certificates.StoreName]::Root,
      $storeLocation
    )
    $store.Open([System.Security.Cryptography.X509Certificates.OpenFlags]::ReadOnly)
    $found = $store.Certificates.Find(
      [System.Security.Cryptography.X509Certificates.X509FindType]::FindByThumbprint,
      $normalized,
      $false
    )
    if ($found.Count -gt 0) {
      'Trusted'
      exit 0
    }
  } catch {
    $failures += ('{0}: {1}' -f $locationName, $_.Exception.Message)
  } finally {
    if ($null -ne $store) {
      try {
        $store.Close()
      } catch {
        $failures += ('{0} close: {1}' -f $locationName, $_.Exception.Message)
      }
    }
  }
}

if ($failures.Count -gt 0) {
  [Console]::Error.WriteLine(($failures -join '; '))
  'Unknown'
  exit 2
}
'NotTrusted'
exit 0
"#;
    windows_ps_script_block_command(script, &[thumbprint])
}

/// The full `-Command` text for removing the certificate from one Root store,
/// with `thumbprint` and `location` bound to the script block's `param()`.
#[cfg(any(target_os = "windows", test))]
fn windows_removal_command(thumbprint: &str, location: &str) -> String {
    let script = r#"
param([string]$Thumbprint, [string]$Location)
if ([string]::IsNullOrWhiteSpace($Thumbprint)) { throw 'Thumbprint is required' }
if ([string]::IsNullOrWhiteSpace($Location)) { throw 'Location is required' }
$ErrorActionPreference = 'Stop'
$normalized = ($Thumbprint -replace '[^0-9A-Fa-f]', '').ToUpperInvariant()

$storeLocation = [System.Enum]::Parse(
  [System.Security.Cryptography.X509Certificates.StoreLocation],
  $Location
)
$store = [System.Security.Cryptography.X509Certificates.X509Store]::new(
  [System.Security.Cryptography.X509Certificates.StoreName]::Root,
  $storeLocation
)
try {
  $store.Open([System.Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
  $matches = $store.Certificates.Find(
    [System.Security.Cryptography.X509Certificates.X509FindType]::FindByThumbprint,
    $normalized,
    $false
  )
  if ($matches.Count -eq 0) {
    'absent'
  } else {
    foreach ($cert in $matches) {
      $store.Remove($cert)
    }
    'removed'
  }
} finally {
  if ($null -ne $store) {
    $store.Close()
  }
}
"#;
    windows_ps_script_block_command(script, &[thumbprint, location])
}

/// Output of a trust-probe subprocess normalized for classification. Kept
/// free of OS process types so the classifiers and failure-injection tests can
/// run on every platform (`#[cfg(test)]` included).
#[cfg(any(target_os = "windows", target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct TrustCommandOutput {
    status_code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Injectable command runner used by the trust probes. It returns an error
/// only when spawning the command itself failed; a spawned command that exited
/// non-zero is a successful call with `status_code != Some(0)`.
#[cfg(any(target_os = "windows", target_os = "macos", test))]
type TrustCommandRunner<'a> =
    dyn FnMut(&str, &[std::ffi::OsString]) -> Result<TrustCommandOutput, String> + 'a;

/// Render a concise, user/log-friendly description of a failed subprocess:
/// exit code plus the most relevant captured stream (stderr preferred, stdout
/// as a fallback), bounded so diagnostics stay readable.
#[cfg(any(target_os = "windows", target_os = "macos", test))]
fn describe_command_failure(status_code: Option<i32>, stdout: &str, stderr: &str) -> String {
    let stderr = stderr.trim();
    let stdout = stdout.trim();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        "no output captured"
    };
    let bounded: String = detail.chars().take(512).collect();
    format!("exit code {status_code:?}: {bounded}")
}

/// The Windows trust-check invocation: the PowerShell block and its bound
/// thumbprint argument.
#[cfg(any(target_os = "windows", test))]
fn windows_trust_check_invocation(thumbprint: &str) -> (&'static str, Vec<std::ffi::OsString>) {
    (
        "powershell",
        vec![
            std::ffi::OsString::from("-NoProfile"),
            std::ffi::OsString::from("-NonInteractive"),
            std::ffi::OsString::from("-Command"),
            std::ffi::OsString::from(windows_trust_check_command(thumbprint)),
        ],
    )
}

/// Classify the result of the Windows trust-check script. The script prints
/// exactly one token: `Trusted` (found in either Root store), `NotTrusted`
/// (both stores were read successfully and the thumbprint is absent), or
/// `Unknown` with exit code 2 when a store could not be read. Any spawn/exit/
/// output anomaly is `Unknown`, never `NotTrusted` (O-2).
#[cfg(any(target_os = "windows", test))]
fn classify_windows_trust_check(
    status_code: Option<i32>,
    stdout: &str,
    stderr: &str,
) -> TrustStatus {
    let tokens: Vec<&str> = stdout
        .lines()
        // Tolerate CRLF and a UTF-8 BOM that Windows PowerShell may prepend
        // when stdout is redirected.
        .map(|line| line.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}'))
        .filter(|line| !line.is_empty())
        .collect();
    if status_code == Some(0) {
        if tokens
            .iter()
            .any(|line| line.eq_ignore_ascii_case("Trusted"))
        {
            return TrustStatus::Trusted;
        }
        if tokens
            .iter()
            .any(|line| line.eq_ignore_ascii_case("NotTrusted"))
        {
            return TrustStatus::NotTrusted;
        }
        return TrustStatus::unknown(TrustProbeError::unexpected_output(
            "powershell trust check",
            format!(
                "expected 'Trusted' or 'NotTrusted' but got {:?} (stderr: {:?})",
                stdout.trim(),
                stderr.trim()
            ),
        ));
    }
    TrustStatus::unknown(TrustProbeError::command_failed(
        "powershell trust check",
        describe_command_failure(status_code, stdout, stderr),
    ))
}

#[cfg(any(target_os = "windows", test))]
fn log_windows_trust_probe_result(
    status: &TrustStatus,
    thumbprint: &str,
    output: &TrustCommandOutput,
) {
    match status {
        TrustStatus::Trusted => tracing::debug!(
            event = "windows_cert_trust_check_result",
            outcome = "trusted",
            thumbprint,
            "windows_cert_trust_check_result"
        ),
        TrustStatus::NotTrusted => tracing::debug!(
            event = "windows_cert_trust_check_result",
            outcome = "not_trusted",
            thumbprint,
            "windows_cert_trust_check_result"
        ),
        TrustStatus::Unknown(error) => tracing::warn!(
            event = "windows_cert_trust_check_failed",
            thumbprint,
            kind = %error.kind,
            error = %error.message,
            status = ?output.status_code,
            stderr = %output.stderr.trim(),
            "windows_cert_trust_check_failed"
        ),
    }
}

/// Probe via an injectable command runner. Tests use this on every platform to
/// inject spawn failures, non-zero exits and unexpected output without
/// touching the real certificate store.
#[cfg(any(target_os = "windows", test))]
fn probe_windows_trust_with_runner(
    cert_path: &Path,
    runner: &mut TrustCommandRunner<'_>,
) -> TrustStatus {
    let thumbprint = match certificate_sha1_thumbprint(cert_path) {
        Ok(thumbprint) => thumbprint,
        Err(error) => {
            tracing::warn!(
                event = "windows_cert_trust_thumbprint_failed",
                path = %cert_path.to_string_lossy(),
                error = %error,
                "windows_cert_trust_thumbprint_failed"
            );
            return TrustStatus::unknown(TrustProbeError::certificate_read_failed(error));
        }
    };

    let (program, args) = windows_trust_check_invocation(&thumbprint);
    match runner(program, &args) {
        Ok(output) => {
            let status =
                classify_windows_trust_check(output.status_code, &output.stdout, &output.stderr);
            log_windows_trust_probe_result(&status, &thumbprint, &output);
            status
        }
        Err(error) => {
            tracing::warn!(
                event = "windows_cert_trust_check_spawn_failed",
                error = %error,
                "windows_cert_trust_check_spawn_failed"
            );
            TrustStatus::unknown(TrustProbeError::command_spawn_failed("powershell", error))
        }
    }
}

#[cfg(target_os = "windows")]
fn probe_cert_trust_windows(cert_path: &Path) -> TrustStatus {
    use std::process::Command;

    let mut runner = |program: &str, args: &[std::ffi::OsString]| {
        let output = certificate_command_output(Command::new(program).args(args))
            .map_err(|error| format!("failed to run {program}: {error}"))?;
        Ok(TrustCommandOutput {
            status_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    };
    probe_windows_trust_with_runner(cert_path, &mut runner)
}

#[cfg(not(target_os = "windows"))]
fn probe_cert_trust_windows(_cert_path: &Path) -> TrustStatus {
    TrustStatus::unknown(TrustProbeError::platform_unavailable(Platform::Windows))
}

/// Remove the certificate from the two Windows Root stores via PowerShell.
/// CurrentUser\Root needs no elevation; LocalMachine\Root requires an admin
/// token and typically fails for a normal launch — that outcome is reported,
/// not fatal. A store that does not contain the certificate succeeds
/// (idempotent).
#[cfg(target_os = "windows")]
fn remove_cert_trust_windows(cert_path: &Path) -> TrustRemovalReport {
    use std::process::Command;

    let mut report = TrustRemovalReport::default();

    let thumbprint = match certificate_sha1_thumbprint(cert_path) {
        Ok(thumbprint) => thumbprint,
        Err(error) => {
            tracing::warn!(
                event = "windows_cert_removal_thumbprint_failed",
                path = %cert_path.to_string_lossy(),
                error = %error,
                "windows_cert_removal_thumbprint_failed"
            );
            report.record(
                trust_store::WINDOWS_CURRENT_USER_ROOT,
                Err(format!("failed to read certificate thumbprint: {error}")),
            );
            return report;
        }
    };

    // Per-location removal. Exit code 0 with stdout "absent" (cert not in the
    // store) or "removed" both count as success; a non-zero exit surfaces the
    // stderr (e.g. access denied opening LocalMachine\Root without admin).
    for (location, store_id) in [
        ("CurrentUser", trust_store::WINDOWS_CURRENT_USER_ROOT),
        ("LocalMachine", trust_store::WINDOWS_LOCAL_MACHINE_ROOT),
    ] {
        let command = windows_removal_command(&thumbprint, location);
        let result = match certificate_command_output(Command::new("powershell").args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &command,
        ])) {
            Ok(output) if output.status.success() => {
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                tracing::info!(
                    event = "windows_cert_removal_store_result",
                    store = store_id,
                    outcome = %stdout,
                    "windows_cert_removal_store_result"
                );
                Ok(())
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                tracing::warn!(
                    event = "windows_cert_removal_store_failed",
                    store = store_id,
                    status = ?output.status.code(),
                    stderr = %stderr,
                    "windows_cert_removal_store_failed"
                );
                Err(if stderr.is_empty() {
                    format!("powershell exited with {:?}", output.status.code())
                } else {
                    stderr
                })
            }
            Err(error) => Err(format!("failed to run powershell: {error}")),
        };
        report.record(store_id, result);
    }

    report
}

#[cfg(not(target_os = "windows"))]
fn remove_cert_trust_windows(_cert_path: &Path) -> TrustRemovalReport {
    TrustRemovalReport::default()
}

/// Classify a `/usr/bin/security verify-cert` result.
///
/// `verify-cert` exits zero for a trusted certificate. A trust-evaluation
/// rejection (for example `Cert Verify Result: CSSMERR_TP_NOT_TRUSTED`,
/// expired or revoked chain errors) is a definitive `NotTrusted`. Any other
/// non-zero exit (usage error, unreadable keychain, malformed arguments,
/// unknown failure) is `Unknown` — it must not be reported as an explicit
/// "not trusted" (O-2). Spawn failures are handled by the caller.
#[cfg(any(target_os = "macos", test))]
fn classify_macos_verify_cert(status_code: Option<i32>, stdout: &str, stderr: &str) -> TrustStatus {
    let combined = format!("{stdout}\n{stderr}");
    let lower = combined.to_ascii_lowercase();
    let rejected = is_macos_trust_rejection(&lower);
    if status_code == Some(0) {
        if rejected {
            // `security` signalled success but the output names a rejection:
            // trust the explicit rejection text over the exit code.
            tracing::warn!(
                event = "macos_cert_trust_check_unexpected_rejection",
                stdout = %stdout.trim(),
                stderr = %stderr.trim(),
                "macos_cert_trust_check_unexpected_rejection"
            );
            return TrustStatus::NotTrusted;
        }
        return TrustStatus::Trusted;
    }
    if rejected {
        tracing::debug!(
            event = "macos_cert_trust_check_result",
            outcome = "not_trusted",
            status = ?status_code,
            stderr = %stderr.trim(),
            "macos_cert_trust_check_result"
        );
        return TrustStatus::NotTrusted;
    }
    tracing::warn!(
        event = "macos_cert_trust_check_failed",
        status = ?status_code,
        stdout = %stdout.trim(),
        stderr = %stderr.trim(),
        "macos_cert_trust_check_failed"
    );
    TrustStatus::unknown(TrustProbeError::command_failed(
        "security verify-cert",
        describe_command_failure(status_code, stdout, stderr),
    ))
}

/// Whether the combined output of `security verify-cert` names an explicit
/// certificate trust rejection rather than a tool/permission failure.
#[cfg(any(target_os = "macos", test))]
fn is_macos_trust_rejection(lower_combined: &str) -> bool {
    lower_combined.contains("cssmerr_tp_")
        || lower_combined.contains("certificate verification failed")
        || lower_combined.contains("certificate verification unsuccessful")
        || lower_combined.contains("not trusted")
}

/// Probe via an injectable command runner; see the Windows equivalent.
#[cfg(any(target_os = "macos", test))]
fn probe_macos_trust_with_runner(
    cert_path: &Path,
    runner: &mut TrustCommandRunner<'_>,
) -> TrustStatus {
    let args = vec![
        std::ffi::OsString::from("verify-cert"),
        std::ffi::OsString::from("-c"),
        cert_path.as_os_str().to_os_string(),
    ];
    match runner("/usr/bin/security", &args) {
        Ok(output) => {
            classify_macos_verify_cert(output.status_code, &output.stdout, &output.stderr)
        }
        Err(error) => {
            // Mirror the Windows check: a failed spawn (Gatekeeper/EDR
            // blocking /usr/bin/security, missing binary) must leave a log
            // trail and surface as Unknown instead of "not trusted" (M-4/O-2).
            tracing::warn!(
                event = "macos_cert_trust_check_spawn_failed",
                error = %error,
                "macos_cert_trust_check_spawn_failed"
            );
            TrustStatus::unknown(TrustProbeError::command_spawn_failed(
                "/usr/bin/security",
                error,
            ))
        }
    }
}

#[cfg(target_os = "macos")]
fn probe_cert_trust_macos(cert_path: &Path) -> TrustStatus {
    let mut runner = |program: &str, args: &[std::ffi::OsString]| {
        let output = certificate_command_output(std::process::Command::new(program).args(args))
            .map_err(|error| format!("failed to run {program}: {error}"))?;
        Ok(TrustCommandOutput {
            status_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    };
    probe_macos_trust_with_runner(cert_path, &mut runner)
}

#[cfg(not(target_os = "macos"))]
fn probe_cert_trust_macos(_cert_path: &Path) -> TrustStatus {
    TrustStatus::unknown(TrustProbeError::platform_unavailable(Platform::Macos))
}

/// Run `security <args>` and classify the outcome for the removal report.
/// `Ok(())` means the command succeeded OR reported the target as absent
/// (idempotent removal); a real failure becomes `Err(stderr)`.
#[cfg(target_os = "macos")]
fn run_security_removal(args: &[&str]) -> Result<(), String> {
    use std::process::Command;

    let output = certificate_command_output(Command::new("/usr/bin/security").args(args))
        .map_err(|error| format!("failed to run security: {error}"))?;

    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let lower = stderr.to_ascii_lowercase();
    // "Absent" outcomes: the trust setting / certificate was not there to
    // begin with. Removal is idempotent, so this is a success.
    if lower.contains("no such file")
        || lower.contains("not found")
        || lower.contains("could not be found")
        || lower.contains("could not find")
    {
        return Ok(());
    }
    Err(if stderr.is_empty() {
        format!("security exited with {:?}", output.status.code())
    } else {
        stderr
    })
}

/// Remove trust for the certificate on macOS:
/// - trust settings in the user domain (`remove-trusted-cert`)
/// - trust settings in the admin/system domain (`remove-trusted-cert -d`)
/// - the certificate object from the login and System keychains
///   (`delete-certificate -Z <sha1>`), which is where it lands when installed
///   through Keychain Access per our platform guide.
///
/// The system-domain/System-keychain steps need elevation and commonly fail
/// for a normal launch; those failures are reported per store.
#[cfg(target_os = "macos")]
fn remove_cert_trust_macos(cert_path: &Path) -> TrustRemovalReport {
    let mut report = TrustRemovalReport::default();

    let cert_arg = cert_path.to_string_lossy().to_string();

    report.record(
        trust_store::MACOS_USER_DOMAIN,
        run_security_removal(&["remove-trusted-cert", &cert_arg]),
    );
    report.record(
        trust_store::MACOS_SYSTEM_DOMAIN,
        run_security_removal(&["remove-trusted-cert", "-d", &cert_arg]),
    );

    // delete-certificate identifies the cert by its SHA-1 hash (-Z), which is
    // our thumbprint format (uppercase hex, no separators). The keychain
    // argument is a FILE PATH, not a display name — a bare "login"/"System"
    // would be resolved relative to cwd and fail. For the login keychain,
    // omit the argument so `security` uses the default keychain search list
    // (robust against a renamed login keychain); the System keychain needs
    // its explicit path.
    match certificate_sha1_thumbprint(cert_path) {
        Ok(thumbprint) => {
            report.record(
                trust_store::MACOS_LOGIN_KEYCHAIN,
                run_security_removal(&["delete-certificate", "-Z", &thumbprint]),
            );
            report.record(
                trust_store::MACOS_SYSTEM_KEYCHAIN,
                run_security_removal(&[
                    "delete-certificate",
                    "-Z",
                    &thumbprint,
                    "/Library/Keychains/System.keychain",
                ]),
            );
        }
        Err(error) => {
            let message = format!("failed to read certificate thumbprint: {error}");
            report.record(trust_store::MACOS_LOGIN_KEYCHAIN, Err(message.clone()));
            report.record(trust_store::MACOS_SYSTEM_KEYCHAIN, Err(message));
        }
    }

    report
}

#[cfg(not(target_os = "macos"))]
fn remove_cert_trust_macos(_cert_path: &Path) -> TrustRemovalReport {
    TrustRemovalReport::default()
}

/// Source anchor directories: certificates pending `update-ca-certificates` /
/// `update-ca-trust` (Debian/Ubuntu and RHEL/Fedora respectively).
#[cfg(any(target_os = "linux", test))]
const LINUX_TRUST_ANCHOR_DIRS: &[&str] = &[
    "/usr/local/share/ca-certificates/",
    "/etc/pki/ca-trust/source/anchors/",
];

/// The live trust store directory: after `update-ca-certificates`, certs are
/// installed here as subject-hash-named files (e.g. `a1b2c3d4.0`) with no
/// friendly extension. Checking only the source dirs missed certs that were
/// already installed (source .crt may be removed/renamed post-update), so the
/// UI reported "not trusted" even after a successful install (M5).
#[cfg(any(target_os = "linux", test))]
const LINUX_TRUST_LIVE_DIR: &str = "/etc/ssl/certs/";

/// Filesystem seam for the Linux trust-store scan. The production
/// implementation reads the real system directories; tests inject synthetic
/// certs and permission/I/O failures so the decision logic is exercised on
/// platforms without those directories too.
#[cfg(any(target_os = "linux", test))]
trait LinuxTrustFs {
    fn read_cert_file(&self, path: &Path) -> std::io::Result<String>;
    fn read_dir_entries(&self, dir: &Path) -> std::io::Result<Vec<std::path::PathBuf>>;
    fn is_dir(&self, path: &Path) -> bool;
    fn read_store_file(&self, path: &Path) -> std::io::Result<String>;
}

/// Errors that mean "this entry is simply not a readable PEM anchor" rather
/// than "the trust store could not be inspected": vanished/dangling entries
/// (`NotFound`) and non-UTF-8 or binary files (`InvalidData`) are skipped, as
/// the previous implementation effectively did. Permission and other I/O
/// errors are reported as probe failures instead of being folded into
/// "not trusted".
#[cfg(any(target_os = "linux", test))]
fn is_skippable_linux_store_read_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
    )
}

/// Scan one trust-store directory. Returns `true` on a fingerprint match;
/// otherwise records any read failure in `read_errors` (which the caller turns
/// into `Unknown` when no directory matched) and returns `false`. A missing
/// directory is normal (distros ship only a subset of anchors) and is not an
/// error.
#[cfg(any(target_os = "linux", test))]
fn linux_trust_dir_contains_target(
    fs: &dyn LinuxTrustFs,
    dir: &str,
    require_cert_ext: bool,
    target_fingerprints: &[String],
    read_errors: &mut Vec<String>,
) -> bool {
    let entries = match fs.read_dir_entries(Path::new(dir)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tracing::debug!(
                event = "linux_cert_trust_dir_missing",
                dir,
                "linux_cert_trust_dir_missing"
            );
            return false;
        }
        Err(error) => {
            // A readable-in-principle trust directory that cannot be listed
            // (permissions, I/O error) must not silently report "not trusted"
            // (review M-4/O-2).
            tracing::warn!(
                event = "linux_cert_trust_dir_read_failed",
                dir,
                error = %error,
                "linux_cert_trust_dir_read_failed"
            );
            read_errors.push(format!("read directory {dir}: {error}"));
            return false;
        }
    };

    for path in entries {
        if require_cert_ext && let Some(ext) = path.extension() {
            let ext_lower = ext.to_string_lossy().to_ascii_lowercase();
            if ext_lower != "crt" && ext_lower != "pem" && ext_lower != "cer" {
                continue;
            }
        }
        // `/etc/ssl/certs` may contain directory symlinks (e.g. `java`); they
        // are not certificate anchors and reading them would fail with EISDIR.
        if fs.is_dir(&path) {
            continue;
        }
        match fs.read_store_file(&path) {
            Ok(other_pem) => {
                // Other files may also be bundles; compare every cert in the
                // store file against every target fingerprint.
                let other_fingerprints = pem_sha1_fingerprints(&other_pem);
                if other_fingerprints
                    .iter()
                    .any(|fingerprint| target_fingerprints.contains(fingerprint))
                {
                    return true;
                }
            }
            Err(error) if is_skippable_linux_store_read_error(&error) => {}
            Err(error) => {
                tracing::warn!(
                    event = "linux_cert_trust_store_entry_read_failed",
                    path = %path.to_string_lossy(),
                    error = %error,
                    "linux_cert_trust_store_entry_read_failed"
                );
                read_errors.push(format!(
                    "read trust store entry {}: {error}",
                    path.to_string_lossy()
                ));
            }
        }
    }
    false
}

/// Probe the Linux system CA directories via the injectable filesystem seam.
#[cfg(any(target_os = "linux", test))]
fn probe_linux_trust_with(cert_path: &Path, fs: &dyn LinuxTrustFs) -> TrustStatus {
    let cert_pem = match fs.read_cert_file(cert_path) {
        Ok(pem) => pem,
        Err(error) => {
            // A missing cert file is the normal pre-generation state; other
            // failures (permissions, a file locked by AV) deserve a trail so
            // "not trusted" is diagnosable (review M-4). Either way the probe
            // cannot compare fingerprints, so the state is Unknown.
            if error.kind() == std::io::ErrorKind::NotFound {
                tracing::debug!(
                    event = "linux_cert_trust_read_missing",
                    path = %cert_path.to_string_lossy(),
                    "linux_cert_trust_read_missing"
                );
            } else {
                tracing::warn!(
                    event = "linux_cert_trust_read_failed",
                    path = %cert_path.to_string_lossy(),
                    error = %error,
                    "linux_cert_trust_read_failed"
                );
            }
            return TrustStatus::unknown(TrustProbeError::certificate_read_failed(format!(
                "failed to read certificate {}: {error}",
                cert_path.to_string_lossy()
            )));
        }
    };

    // M9: a PEM file may contain MULTIPLE concatenated certificates (e.g. the
    // Debian/Ubuntu `/etc/ssl/certs/ca-certificates.crt` bundle has hundreds).
    // Computing one fingerprint over the whole concatenated DER blob never
    // matches a single certificate, so the trust check permanently mis-reported
    // "not trusted" on those distros. Split into individual PEM blocks and
    // fingerprint each; the cert is trusted if any of its fingerprints matches
    // any certificate in any trust-store directory.
    let target_fingerprints = pem_sha1_fingerprints(&cert_pem);
    if target_fingerprints.is_empty() {
        tracing::warn!(
            event = "linux_cert_trust_certificate_invalid",
            path = %cert_path.to_string_lossy(),
            "linux_cert_trust_certificate_invalid"
        );
        return TrustStatus::unknown(TrustProbeError::certificate_invalid(
            "failed to decode certificate PEM: no CERTIFICATE block found",
        ));
    }

    let mut read_errors: Vec<String> = Vec::new();
    let mut dirs: Vec<(&str, bool)> = LINUX_TRUST_ANCHOR_DIRS
        .iter()
        .map(|dir| (*dir, true))
        .collect();
    dirs.push((LINUX_TRUST_LIVE_DIR, false));
    for (dir, require_cert_ext) in dirs {
        if linux_trust_dir_contains_target(
            fs,
            dir,
            require_cert_ext,
            &target_fingerprints,
            &mut read_errors,
        ) {
            tracing::debug!(
                event = "linux_cert_trust_check_result",
                outcome = "trusted",
                dir,
                "linux_cert_trust_check_result"
            );
            return TrustStatus::Trusted;
        }
    }

    if read_errors.is_empty() {
        tracing::debug!(
            event = "linux_cert_trust_check_result",
            outcome = "not_trusted",
            "linux_cert_trust_check_result"
        );
        TrustStatus::NotTrusted
    } else {
        tracing::warn!(
            event = "linux_cert_trust_check_failed",
            errors = %read_errors.join("; "),
            "linux_cert_trust_check_failed"
        );
        TrustStatus::unknown(TrustProbeError::trust_store_read_failed(
            read_errors.join("; "),
        ))
    }
}

#[cfg(target_os = "linux")]
struct SystemLinuxTrustFs;

#[cfg(target_os = "linux")]
impl LinuxTrustFs for SystemLinuxTrustFs {
    fn read_cert_file(&self, path: &Path) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn read_dir_entries(&self, dir: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            entries.push(entry?.path());
        }
        Ok(entries)
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn read_store_file(&self, path: &Path) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }
}

#[cfg(target_os = "linux")]
fn probe_cert_trust_linux(cert_path: &Path) -> TrustStatus {
    probe_linux_trust_with(cert_path, &SystemLinuxTrustFs)
}

/// Split a PEM blob into individual `BEGIN/END CERTIFICATE` blocks and return
/// the SHA-1 fingerprint of each DER-encoded certificate. A PEM file may contain
/// several concatenated certificates (a CA bundle); fingerprinting each
/// separately is required to match against single-certificate inputs (M9).
/// Not linux-gated: `certificate_sha1_thumbprint` reuses this parsing on every
/// platform.
fn pem_sha1_fingerprints(pem: &str) -> Vec<String> {
    use base64::Engine;
    use sha1::{Digest, Sha1};

    // Collect base64 lines per block delimited by BEGIN/END CERTIFICATE fences.
    // This is more robust than stripping all fence lines at once (which would
    // concatenate every cert's base64 into one blob).
    let mut fingerprints = Vec::new();
    let mut in_block = false;
    let mut b64 = String::new();

    for line in pem.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("-----BEGIN CERTIFICATE-----") {
            in_block = true;
            b64.clear();
        } else if trimmed.starts_with("-----END CERTIFICATE-----") {
            if in_block
                && let Ok(der) =
                    base64::engine::general_purpose::STANDARD.decode(b64.replace(['\n', '\r'], ""))
            {
                let mut hasher = Sha1::new();
                hasher.update(&der);
                let fingerprint: String = hasher
                    .finalize()
                    .iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(":");
                fingerprints.push(fingerprint);
            }
            in_block = false;
            b64.clear();
        } else if in_block {
            b64.push_str(trimmed);
        }
    }

    // Fallback: if the file had no recognized BEGIN/END fences (some distros
    // store a bare base64 DER), treat the whole content as one certificate.
    if fingerprints.is_empty() {
        let raw_b64: String = pem
            .lines()
            .map(str::trim)
            .filter(|line| !line.starts_with("-----") && !line.is_empty())
            .collect();
        if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(raw_b64) {
            let mut hasher = Sha1::new();
            hasher.update(&der);
            let fingerprint: String = hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<Vec<_>>()
                .join(":");
            fingerprints.push(fingerprint);
        }
    }

    fingerprints
}

#[cfg(not(target_os = "linux"))]
fn probe_cert_trust_linux(_cert_path: &Path) -> TrustStatus {
    TrustStatus::unknown(TrustProbeError::platform_unavailable(Platform::Linux))
}

/// Arguments for the CA store refresh tool on the REMOVAL path. Debian/Ubuntu's
/// `update-ca-certificates` must run with `--fresh` here: without it the tool
/// only ADDS new anchors — it neither rebuilds `/etc/ssl/certs/ca-certificates.crt`
/// without the deleted anchor nor removes the orphaned symlinks under
/// `/etc/ssl/certs`, so the certificate would stay trusted while the removal
/// reports success. RHEL/Fedora's `update-ca-trust` always rebuilds the store
/// from the source dirs, so it needs no flag.
#[cfg(any(target_os = "linux", test))]
fn linux_ca_store_refresh_args(tool: &str) -> Vec<&'static str> {
    if tool.ends_with("update-ca-certificates") {
        vec!["--fresh"]
    } else {
        Vec::new()
    }
}

/// Remove the certificate's anchor files from the system CA source dirs and
/// refresh the live CA store:
/// - `linux.anchors`: delete any file in the Debian/Ubuntu or Fedora/RHEL
///   anchor dir whose fingerprints match the target cert. Absent anchors
///   count as success (idempotent). Deleting files in these dirs requires
///   root, so this commonly fails and falls back to a manual command.
/// - `linux.caStore`: re-run the CA update tool so the already-materialized
///   `/etc/ssl/certs` entries disappear. Debian/Ubuntu's
///   `update-ca-certificates` runs with `--fresh` (see
///   [`linux_ca_store_refresh_args`]); RHEL/Fedora's `update-ca-trust` needs
///   no flag. Also needs root; failure is reported per store.
#[cfg(target_os = "linux")]
fn remove_cert_trust_linux(cert_path: &Path) -> TrustRemovalReport {
    use std::process::Command;

    let mut report = TrustRemovalReport::default();

    let target_fingerprints = match std::fs::read_to_string(cert_path) {
        Ok(pem) => pem_sha1_fingerprints(&pem),
        Err(error) => {
            let message = format!("failed to read certificate: {error}");
            report.record(trust_store::LINUX_ANCHORS, Err(message.clone()));
            report.record(trust_store::LINUX_CA_STORE, Err(message));
            return report;
        }
    };

    // Anchor removal: scan both source dirs, delete matching files.
    let anchor_result = (|| -> Result<(), String> {
        for dir in [
            "/usr/local/share/ca-certificates/",
            "/etc/pki/ca-trust/source/anchors/",
        ] {
            let entries = match std::fs::read_dir(dir) {
                Ok(entries) => entries,
                // A missing dir simply holds no anchors.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("failed to read {dir}: {error}")),
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(ext) = path.extension() {
                    let ext_lower = ext.to_string_lossy().to_ascii_lowercase();
                    if ext_lower != "crt" && ext_lower != "pem" && ext_lower != "cer" {
                        continue;
                    }
                }
                if let Ok(other_pem) = std::fs::read_to_string(&path) {
                    let other_fingerprints = pem_sha1_fingerprints(&other_pem);
                    if other_fingerprints
                        .iter()
                        .any(|fp| target_fingerprints.contains(fp))
                    {
                        std::fs::remove_file(&path).map_err(|error| {
                            format!("failed to remove {}: {error}", path.to_string_lossy())
                        })?;
                        tracing::info!(
                            event = "linux_anchor_removed",
                            path = %path.to_string_lossy(),
                            "linux_anchor_removed"
                        );
                    }
                }
            }
        }
        Ok(())
    })();
    report.record(trust_store::LINUX_ANCHORS, anchor_result);

    // Live store refresh: pick whichever CA update tool this distro ships.
    let ca_store_result = (|| -> Result<(), String> {
        let candidates = [
            "/usr/sbin/update-ca-certificates",
            "/usr/bin/update-ca-certificates",
            "/usr/bin/update-ca-trust",
            "/usr/sbin/update-ca-trust",
        ];
        let Some(tool) = candidates
            .iter()
            .find(|path| std::path::Path::new(path).exists())
        else {
            return Err(
                "no CA store update tool found (update-ca-certificates / update-ca-trust)"
                    .to_string(),
            );
        };
        let output =
            certificate_command_output(Command::new(tool).args(linux_ca_store_refresh_args(tool)))
                .map_err(|error| format!("failed to run {tool}: {error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(if stderr.is_empty() {
                format!("{tool} exited with {:?}", output.status.code())
            } else {
                stderr
            })
        }
    })();
    report.record(trust_store::LINUX_CA_STORE, ca_store_result);

    report
}

#[cfg(not(target_os = "linux"))]
fn remove_cert_trust_linux(_cert_path: &Path) -> TrustRemovalReport {
    TrustRemovalReport::default()
}

#[cfg(any(target_os = "windows", target_os = "macos", test))]
fn certificate_sha1_thumbprint(cert_path: &Path) -> Result<String, String> {
    // Carry the underlying failure and the path into the error string: it
    // flows into TrustRemovalFailure messages shown to the user and into the
    // warn logs, and the old static "read certificate" could not tell a
    // missing file from a permission or lock failure (review M-5).
    let cert_pem = std::fs::read_to_string(cert_path)
        .map_err(|error| format!("read {}: {error}", cert_path.to_string_lossy()))?;
    // Reuse the bundle-aware parser: concatenating every non-fence line of a
    // multi-certificate PEM into one blob would hash ALL certs together and
    // yield a thumbprint matching none of them. Take the first certificate in
    // the file, which is our generated root CA.
    let fingerprint = pem_sha1_fingerprints(&cert_pem)
        .into_iter()
        .next()
        .ok_or_else(|| "decode certificate: no PEM CERTIFICATE block found".to_string())?;
    // pem_sha1_fingerprints emits colon-separated uppercase hex; the
    // thumbprint consumers (Windows PowerShell, macOS `security -Z`) expect
    // bare uppercase hex.
    let thumbprint = fingerprint.replace(':', "");

    if !thumbprint.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid thumbprint".to_string());
    }

    Ok(thumbprint)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command_fixture(mode: &str) -> std::process::Command {
        // Use the Rust test harness itself, never a platform trust command.
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "trust::tests::certificate_command_fixture",
                "--nocapture",
            ])
            .env("AIPROXY_CERTIFICATE_TEST_CHILD", mode);
        command
    }

    #[test]
    fn certificate_command_fixture() {
        match std::env::var("AIPROXY_CERTIFICATE_TEST_CHILD").as_deref() {
            Ok("stall") => std::thread::sleep(Duration::from_secs(30)),
            Ok("verbose") => {
                let payload = "x".repeat(2 * CERTIFICATE_OUTPUT_LIMIT);
                print!("{payload}");
                eprint!("{payload}");
            }
            _ => {}
        }
    }

    #[test]
    fn certificate_command_timeout_stops_a_stalled_child() {
        let mut command = command_fixture("stall");
        let started = Instant::now();

        let result = command_output_with_timeout(&mut command, Duration::from_millis(100));

        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn certificate_command_drains_both_pipes_with_bounded_capture() {
        let mut command = command_fixture("verbose");

        let output = certificate_command_output(&mut command).unwrap();

        assert!(output.status.success());
        assert_eq!(output.stdout.len(), CERTIFICATE_OUTPUT_LIMIT);
        assert_eq!(output.stderr.len(), CERTIFICATE_OUTPUT_LIMIT);
    }

    #[test]
    fn detect_platform_returns_something() {
        let platform = detect_platform();
        assert!(matches!(
            platform,
            Platform::Windows | Platform::Macos | Platform::Linux
        ));
    }

    #[test]
    fn platform_display_format() {
        assert_eq!(Platform::Windows.to_string(), "windows");
        assert_eq!(Platform::Macos.to_string(), "macos");
        assert_eq!(Platform::Linux.to_string(), "linux");
    }

    // P0-5 regression: the Windows trust commands must pass their arguments as
    // literals inside an inline script block. `powershell -Command <text>`
    // appends trailing process arguments to the command TEXT instead of binding
    // them to `param()`, so the previous `.arg(thumbprint)` calls left
    // `$Thumbprint` empty — checks always printed 'False' and removals always
    // threw on an unbound `$Location`.
    #[test]
    fn windows_check_command_binds_thumbprint_via_script_block() {
        let command = windows_trust_check_command("ABCDEF0123456789");

        assert!(command.starts_with("& {"), "got: {command}");
        assert!(
            command.contains("param([string]$Thumbprint)"),
            "got: {command}"
        );
        // The literal argument must come AFTER the script block's closing
        // brace, i.e. it is a script-block argument, not stray command text.
        assert!(
            command.trim_end().ends_with("} 'ABCDEF0123456789'"),
            "got: {command}"
        );
        // An empty-parameter guard must be present so a future binding
        // regression fails loudly instead of silently checking an empty
        // thumbprint.
        assert!(
            command.contains("IsNullOrWhiteSpace($Thumbprint)"),
            "got: {command}"
        );
    }

    #[test]
    fn windows_removal_command_binds_thumbprint_and_location() {
        let command = windows_removal_command("ABCDEF0123456789", "CurrentUser");

        assert!(command.starts_with("& {"), "got: {command}");
        assert!(
            command.contains("param([string]$Thumbprint, [string]$Location)"),
            "got: {command}"
        );
        assert!(
            command
                .trim_end()
                .ends_with("} 'ABCDEF0123456789' 'CurrentUser'"),
            "got: {command}"
        );
        assert!(command.contains("IsNullOrWhiteSpace($Thumbprint)"));
        assert!(command.contains("IsNullOrWhiteSpace($Location)"));
    }

    #[test]
    fn windows_ps_script_block_command_escapes_single_quotes() {
        let command = windows_ps_script_block_command("$V", &["o'brien"]);
        // PowerShell doubles single quotes inside single-quoted literals.
        assert!(command.contains("'o''brien'"), "got: {command}");
    }

    #[test]
    fn computes_uppercase_sha1_thumbprint_from_pem() {
        let cert = crate::RootCaPair::generate().unwrap();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cert_path = std::env::temp_dir().join(format!(
            "aiproxy-thumbprint-test-{}-{nanos}.pem",
            std::process::id()
        ));
        std::fs::write(&cert_path, cert.cert_pem()).unwrap();

        let thumbprint = certificate_sha1_thumbprint(&cert_path).unwrap();
        let _ = std::fs::remove_file(&cert_path);

        assert_eq!(thumbprint.len(), 40);
        assert!(thumbprint.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(thumbprint, thumbprint.to_ascii_uppercase());
    }

    // A multi-certificate PEM bundle must yield the FIRST certificate's
    // thumbprint. The previous implementation concatenated every non-fence
    // base64 line into one blob, hashing all certs together and producing a
    // thumbprint that matched none of them.
    #[test]
    fn thumbprint_of_bundle_matches_first_certificate() {
        let cert_a = crate::RootCaPair::generate().unwrap();
        let cert_b = crate::RootCaPair::generate().unwrap();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let single_path = std::env::temp_dir().join(format!(
            "aiproxy-thumbprint-single-{}-{nanos}.pem",
            std::process::id()
        ));
        let bundle_path = std::env::temp_dir().join(format!(
            "aiproxy-thumbprint-bundle-{}-{nanos}.pem",
            std::process::id()
        ));
        std::fs::write(&single_path, cert_a.cert_pem()).unwrap();
        std::fs::write(
            &bundle_path,
            format!("{}{}", cert_a.cert_pem(), cert_b.cert_pem()),
        )
        .unwrap();

        let single = certificate_sha1_thumbprint(&single_path).unwrap();
        let bundle = certificate_sha1_thumbprint(&bundle_path).unwrap();
        let _ = std::fs::remove_file(&single_path);
        let _ = std::fs::remove_file(&bundle_path);

        assert_eq!(bundle, single);
        // Sanity: the second certificate has a different thumbprint, so an
        // accidental "hash everything" implementation could not pass.
        let other = pem_sha1_fingerprints(cert_b.cert_pem());
        assert_eq!(other.len(), 1);
        assert_ne!(single, other[0].replace(':', ""));
    }

    // The removal report's contract: every attempted store appears exactly
    // once in `attempted`, Ok outcomes (removed OR simply absent) land in
    // `succeeded`, and Err outcomes carry the store id + error into `failed`.
    // Partial failure must never abort the report — privilege failures are
    // the expected case on several stores.
    #[test]
    fn trust_removal_report_records_success_and_failure_per_store() {
        let mut report = TrustRemovalReport::default();
        report.record(trust_store::WINDOWS_CURRENT_USER_ROOT, Ok(()));
        report.record(
            trust_store::WINDOWS_LOCAL_MACHINE_ROOT,
            Err("access denied".to_string()),
        );

        assert_eq!(report.attempted.len(), 2);
        assert_eq!(
            report.succeeded,
            vec![trust_store::WINDOWS_CURRENT_USER_ROOT.to_string()]
        );
        assert_eq!(report.failed.len(), 1);
        assert_eq!(
            report.failed[0].store,
            trust_store::WINDOWS_LOCAL_MACHINE_ROOT
        );
        assert_eq!(report.failed[0].error, "access denied");
    }

    // A removal attempt where every store was absent (or already removed)
    // yields an all-success report with no failures — idempotence.
    #[test]
    fn trust_removal_report_all_success_when_stores_empty() {
        let mut report = TrustRemovalReport::default();
        report.record(trust_store::LINUX_ANCHORS, Ok(()));
        report.record(trust_store::LINUX_CA_STORE, Ok(()));
        assert!(report.failed.is_empty());
        assert_eq!(report.succeeded.len(), 2);
    }

    // The report serializes camelCase for the IPC boundary (the frontend
    // parses these exact field names).
    // Removal-path regression: Debian/Ubuntu's `update-ca-certificates` must
    // run with `--fresh` after anchor files are deleted — without it the tool
    // only adds new anchors, leaving the removed cert inside the rebuilt
    // `ca-certificates.crt` bundle and its orphaned symlinks in
    // `/etc/ssl/certs`, so removal reports success while the cert stays
    // trusted. `update-ca-trust` always rebuilds from source, so it takes no
    // flag.
    #[test]
    fn linux_ca_store_refresh_args_fresh_only_for_update_ca_certificates() {
        assert_eq!(
            linux_ca_store_refresh_args("/usr/sbin/update-ca-certificates"),
            vec!["--fresh"]
        );
        assert_eq!(
            linux_ca_store_refresh_args("/usr/bin/update-ca-certificates"),
            vec!["--fresh"]
        );
        assert!(linux_ca_store_refresh_args("/usr/bin/update-ca-trust").is_empty());
        assert!(linux_ca_store_refresh_args("/usr/sbin/update-ca-trust").is_empty());
    }

    #[test]
    fn trust_removal_report_serializes_camel_case() {
        let report = TrustRemovalReport {
            attempted: vec![trust_store::MACOS_USER_DOMAIN.to_string()],
            succeeded: vec![],
            failed: vec![TrustRemovalFailure {
                store: trust_store::MACOS_USER_DOMAIN.to_string(),
                error: "boom".to_string(),
            }],
        };
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("\"attempted\""));
        assert!(json.contains("\"succeeded\""));
        assert!(json.contains("\"failed\""));
        assert!(json.contains("\"store\""));
        assert!(json.contains("\"error\""));
    }

    // M9: a multi-certificate PEM bundle (e.g. Debian/Ubuntu
    // `/etc/ssl/certs/ca-certificates.crt`) must fingerprint EACH cert
    // separately so a single target cert is matched even when concatenated with
    // hundreds of others. Previously the whole bundle's base64 was concatenated
    // and hashed as one blob, which never matched any single certificate.
    #[cfg(target_os = "linux")]
    #[test]
    fn pem_bundle_fingerprints_each_certificate() {
        let cert_a = crate::RootCaPair::generate().unwrap();
        let cert_b = crate::RootCaPair::generate().unwrap();

        // Build a bundle with two unrelated certs, A then B.
        let bundle = format!("{}{}", cert_a.cert_pem(), cert_b.cert_pem());
        let bundle_fps = pem_sha1_fingerprints(&bundle);
        assert_eq!(
            bundle_fps.len(),
            2,
            "a 2-cert bundle must yield exactly 2 fingerprints"
        );

        // Each cert's standalone fingerprint must appear in the bundle's set.
        let single_a = pem_sha1_fingerprints(cert_a.cert_pem());
        let single_b = pem_sha1_fingerprints(cert_b.cert_pem());
        assert_eq!(single_a.len(), 1);
        assert_eq!(single_b.len(), 1);
        assert!(bundle_fps.contains(&single_a[0]));
        assert!(bundle_fps.contains(&single_b[0]));
    }

    // ---------------------------------------------------------------------
    // O-2: tri-state trust probe. A failed / non-zero / permission-denied /
    // unexpected-output probe is Unknown with a structured reason and is
    // never folded into a definitive NotTrusted.
    // ---------------------------------------------------------------------

    fn temp_cert_path(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "aiproxy-trust-{label}-{}-{nanos}.pem",
            std::process::id()
        ))
    }

    #[test]
    fn trust_status_requires_trust_flow_only_for_definitive_not_trusted() {
        assert!(!TrustStatus::Trusted.requires_trust_flow());
        assert!(TrustStatus::NotTrusted.requires_trust_flow());
        let unknown = TrustStatus::Unknown(TrustProbeError::command_failed(
            "powershell trust check",
            "exit code Some(5): access denied",
        ));
        assert!(
            !unknown.requires_trust_flow(),
            "an Unknown probe must not steer the user into re-installing the certificate"
        );
        assert!(unknown.is_unknown());
        assert!(!unknown.is_not_trusted());
        assert!(!unknown.is_trusted());
    }

    #[test]
    fn trust_diagnostic_serializes_trust_check_failed_and_reason() {
        let unknown = TrustStatus::Unknown(TrustProbeError::command_spawn_failed(
            "powershell",
            "spawn blocked by EDR",
        ));
        let json = serde_json::to_value(unknown.diagnostic()).unwrap();
        assert_eq!(json["trusted"], false);
        assert_eq!(json["trustCheckFailed"], true);
        assert_eq!(
            json["trustError"],
            "powershell: spawn blocked by EDR".to_string()
        );

        let not_trusted = TrustStatus::NotTrusted.diagnostic();
        assert!(!not_trusted.trusted);
        assert!(!not_trusted.trust_check_failed);
        assert!(not_trusted.trust_error.is_none());
        assert!(TrustStatus::NotTrusted.requires_trust_flow());

        let trusted = TrustStatus::Trusted.diagnostic();
        assert!(trusted.trusted);
        assert!(!trusted.trust_check_failed);
        assert!(trusted.trust_error.is_none());
    }

    #[test]
    fn windows_trust_script_has_no_empty_catch_and_emits_tri_state_tokens() {
        let command = windows_trust_check_command("ABCDEF0123456789");
        assert!(command.contains("'Trusted'"), "got: {command}");
        assert!(command.contains("'NotTrusted'"), "got: {command}");
        assert!(command.contains("'Unknown'"), "got: {command}");
        assert!(
            command.contains("[Console]::Error.WriteLine"),
            "got: {command}"
        );
        // PowerShell strips embedded double quotes from `-Command` text on
        // Windows, so the script must stick to single-quoted literals.
        assert!(
            !command.contains('"'),
            "trust-check script must not rely on double-quoted literals: {command}"
        );
        assert!(
            !command.contains("catch {}") && !command.contains("catch {\n}"),
            "platform script must not swallow errors with an empty catch: {command}"
        );
        // Every `catch` block must record the failure; the closest catch is
        // followed by an append to `$failures`.
        let mut rest = command.as_str();
        while let Some(index) = rest.find("catch {") {
            let after = &rest[index + "catch {".len()..];
            let block: String = after.chars().take(160).collect();
            assert!(
                block.contains("$failures +="),
                "catch block must record the failure: {block}"
            );
            rest = after;
        }
    }

    #[test]
    fn windows_classifier_maps_success_tokens_and_failures() {
        assert!(classify_windows_trust_check(Some(0), "Trusted\n", "").is_trusted());
        assert!(classify_windows_trust_check(Some(0), "\u{feff}Trusted\r\n", "").is_trusted());
        assert!(classify_windows_trust_check(Some(0), "NotTrusted\n", "").is_not_trusted());

        let non_zero =
            classify_windows_trust_check(Some(2), "Unknown\n", "LocalMachine: Access is denied");
        assert!(non_zero.is_unknown(), "got {non_zero:?}");
        let error = non_zero.error().unwrap();
        assert_eq!(error.kind, "commandFailed");
        assert!(error.message.contains("Access is denied"), "got {error}");
        assert!(error.message.contains("Some(2)"), "got {error}");

        let killed = classify_windows_trust_check(None, "", "terminated");
        assert!(killed.is_unknown());
        assert_eq!(killed.error().unwrap().kind, "commandFailed");

        let garbage = classify_windows_trust_check(Some(0), "yes\n", "");
        assert!(garbage.is_unknown(), "got {garbage:?}");
        assert_eq!(garbage.error().unwrap().kind, "unexpectedOutput");
        assert!(
            garbage.error().unwrap().message.contains("yes"),
            "unexpected-output reason should include captured stdout: {:?}",
            garbage.error().unwrap()
        );

        // The old script printed True/False; that legacy output must not be
        // mistaken for either definitive state after the switch.
        let legacy = classify_windows_trust_check(Some(0), "False\n", "");
        assert!(legacy.is_unknown(), "got {legacy:?}");
        assert_eq!(legacy.error().unwrap().kind, "unexpectedOutput");
    }

    #[test]
    fn windows_probe_runner_failure_injection_is_unknown() {
        let cert = crate::RootCaPair::generate().unwrap();
        let path = temp_cert_path("windows-spawn-fail");
        std::fs::write(&path, cert.cert_pem()).unwrap();

        // Spawn failure (PowerShell blocked / missing) is Unknown.
        let mut spawn_fail =
            |_program: &str, _args: &[std::ffi::OsString]| Err("spawn blocked by EDR".to_string());
        let status = probe_windows_trust_with_runner(&path, &mut spawn_fail);
        assert!(status.is_unknown(), "got {status:?}");
        assert_eq!(status.error().unwrap().kind, "commandSpawnFailed");
        assert!(status
            .error()
            .unwrap()
            .message
            .contains("spawn blocked by EDR"));

        // Non-zero exit (store open failure, execution policy, ...) is Unknown.
        let mut exit_fail = |_program: &str, _args: &[std::ffi::OsString]| {
            Ok(TrustCommandOutput {
                status_code: Some(1),
                stdout: String::new(),
                stderr: "Access is denied".to_string(),
            })
        };
        let status = probe_windows_trust_with_runner(&path, &mut exit_fail);
        assert!(status.is_unknown(), "got {status:?}");
        assert_eq!(status.error().unwrap().kind, "commandFailed");
        assert!(status.error().unwrap().message.contains("Access is denied"));

        // Unexpected stdout on a zero exit is Unknown.
        let mut unexpected = |_program: &str, _args: &[std::ffi::OsString]| {
            Ok(TrustCommandOutput {
                status_code: Some(0),
                stdout: "False\n".to_string(),
                stderr: String::new(),
            })
        };
        let status = probe_windows_trust_with_runner(&path, &mut unexpected);
        assert!(status.is_unknown(), "got {status:?}");
        assert_eq!(status.error().unwrap().kind, "unexpectedOutput");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn windows_probe_passes_script_block_and_maps_definitive_results() {
        let cert = crate::RootCaPair::generate().unwrap();
        let path = temp_cert_path("windows-result");
        std::fs::write(&path, cert.cert_pem()).unwrap();
        let thumbprint = certificate_sha1_thumbprint(&path).unwrap();

        let mut seen: Option<(String, Vec<String>)> = None;
        let mut trusted = |program: &str, args: &[std::ffi::OsString]| {
            seen = Some((
                program.to_string(),
                args.iter()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect(),
            ));
            Ok(TrustCommandOutput {
                status_code: Some(0),
                stdout: "Trusted\n".to_string(),
                stderr: String::new(),
            })
        };
        let status = probe_windows_trust_with_runner(&path, &mut trusted);
        assert!(status.is_trusted(), "got {status:?}");
        let (program, args) = seen.expect("runner must be called");
        assert_eq!(program, "powershell");
        assert_eq!(&args[..3], &["-NoProfile", "-NonInteractive", "-Command"]);
        assert!(args[3].starts_with("& {"), "got: {}", args[3]);
        assert!(
            args[3].trim_end().ends_with(&format!("}} '{thumbprint}'")),
            "thumbprint must be bound as a script-block argument: {}",
            args[3]
        );

        let mut not_trusted = |_program: &str, _args: &[std::ffi::OsString]| {
            Ok(TrustCommandOutput {
                status_code: Some(0),
                stdout: "NotTrusted\n".to_string(),
                stderr: String::new(),
            })
        };
        let status = probe_windows_trust_with_runner(&path, &mut not_trusted);
        assert!(status.is_not_trusted(), "got {status:?}");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn windows_probe_unreadable_cert_is_unknown_and_skips_command() {
        let missing = temp_cert_path("windows-missing");
        let mut runner =
            |_program: &str, _args: &[std::ffi::OsString]| -> Result<TrustCommandOutput, String> {
                panic!("the command must not run when the certificate cannot be read")
            };
        let status = probe_windows_trust_with_runner(&missing, &mut runner);
        assert!(status.is_unknown(), "got {status:?}");
        let error = status.error().unwrap();
        assert_eq!(error.kind, "certificateReadFailed");
        assert!(
            error.message.contains("aiproxy-trust-windows-missing"),
            "reason should carry the unreadable path: {error}"
        );
    }

    // End-to-end check of the rewritten PowerShell probe on Windows: a
    // freshly generated random root cannot be present in either Root store, so
    // a working probe must return a definitive NotTrusted (not Unknown). This
    // catches script syntax/runtime regressions that the pure classifier tests
    // cannot see.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_probe_of_fresh_generated_cert_is_definitively_not_trusted() {
        let cert = crate::RootCaPair::generate().unwrap();
        let path = temp_cert_path("windows-real");
        std::fs::write(&path, cert.cert_pem()).unwrap();
        let status = probe_cert_trust_on_platform(&path, Platform::Windows);
        let _ = std::fs::remove_file(&path);
        assert!(
            status.is_not_trusted(),
            "fresh random CA must probe as NotTrusted; got {status:?}"
        );
    }

    #[test]
    fn macos_classifier_distinguishes_trust_rejection_from_tool_failure() {
        assert!(
            classify_macos_verify_cert(Some(0), "certificate verification successful\n", "")
                .is_trusted()
        );
        assert!(classify_macos_verify_cert(
            Some(1),
            "Cert Verify Result: CSSMERR_TP_NOT_TRUSTED\n",
            ""
        )
        .is_not_trusted());
        assert!(
            classify_macos_verify_cert(Some(1), "", "CSSMERR_TP_CERT_EXPIRED").is_not_trusted()
        );
        assert!(
            classify_macos_verify_cert(Some(1), "certificate verification failed", "")
                .is_not_trusted()
        );
        // A success exit whose output still names a rejection must not be
        // reported as trusted.
        assert!(classify_macos_verify_cert(Some(0), "", "CSSMERR_TP_NOT_TRUSTED").is_not_trusted());

        let tool_failure = classify_macos_verify_cert(
            Some(1),
            "",
            "security: SecKeychainSearchCopyNext: The specified item could not be found in the keychain.",
        );
        assert!(tool_failure.is_unknown(), "got {tool_failure:?}");
        let error = tool_failure.error().unwrap();
        assert_eq!(error.kind, "commandFailed");
        assert!(error.message.contains("SecKeychainSearchCopyNext"));

        let empty_failure = classify_macos_verify_cert(Some(1), "", "");
        assert!(empty_failure.is_unknown(), "got {empty_failure:?}");

        let terminated = classify_macos_verify_cert(None, "", "");
        assert!(terminated.is_unknown(), "got {terminated:?}");
    }

    #[test]
    fn macos_probe_runner_failure_injection_is_unknown() {
        let mut spawn_fail = |_program: &str, _args: &[std::ffi::OsString]| {
            Err("No such file or directory".to_string())
        };
        let status = probe_macos_trust_with_runner(Path::new("/tmp/root.pem"), &mut spawn_fail);
        assert!(status.is_unknown(), "got {status:?}");
        assert_eq!(status.error().unwrap().kind, "commandSpawnFailed");

        let mut args_seen: Option<(String, Vec<String>)> = None;
        let mut rejected = |program: &str, args: &[std::ffi::OsString]| {
            args_seen = Some((
                program.to_string(),
                args.iter()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect(),
            ));
            Ok(TrustCommandOutput {
                status_code: Some(1),
                stdout: "Cert Verify Result: CSSMERR_TP_NOT_TRUSTED\n".to_string(),
                stderr: String::new(),
            })
        };
        let status = probe_macos_trust_with_runner(Path::new("/tmp/root.pem"), &mut rejected);
        assert!(status.is_not_trusted(), "got {status:?}");
        let (program, args) = args_seen.expect("runner must be called");
        assert_eq!(program, "/usr/bin/security");
        assert_eq!(&args, &["verify-cert", "-c", "/tmp/root.pem"]);

        let mut generic_failure = |_program: &str, _args: &[std::ffi::OsString]| {
            Ok(TrustCommandOutput {
                status_code: Some(1),
                stdout: String::new(),
                stderr: "security: The user name or passphrase you entered is not correct."
                    .to_string(),
            })
        };
        let status =
            probe_macos_trust_with_runner(Path::new("/tmp/root.pem"), &mut generic_failure);
        assert!(status.is_unknown(), "got {status:?}");
        assert_eq!(status.error().unwrap().kind, "commandFailed");
    }

    #[derive(Default)]
    struct FakeLinuxTrustFs {
        cert: Option<Result<String, std::io::ErrorKind>>,
        dirs:
            std::collections::HashMap<String, Result<Vec<std::path::PathBuf>, std::io::ErrorKind>>,
        store_files:
            std::collections::HashMap<std::path::PathBuf, Result<String, std::io::ErrorKind>>,
        dir_paths: std::collections::HashSet<std::path::PathBuf>,
    }

    fn injected_io_error(kind: std::io::ErrorKind) -> std::io::Error {
        std::io::Error::new(kind, "injected test failure")
    }

    impl FakeLinuxTrustFs {
        fn with_cert(pem: &str) -> Self {
            Self {
                cert: Some(Ok(pem.to_string())),
                ..Default::default()
            }
        }

        fn dir_entries(mut self, dir: &str, entries: Vec<String>) -> Self {
            self.dirs.insert(
                dir.to_string(),
                Ok(entries.into_iter().map(std::path::PathBuf::from).collect()),
            );
            self
        }

        fn dir_error(mut self, dir: &str, kind: std::io::ErrorKind) -> Self {
            self.dirs.insert(dir.to_string(), Err(kind));
            self
        }

        fn file(mut self, path: &str, content: &str) -> Self {
            self.store_files
                .insert(std::path::PathBuf::from(path), Ok(content.to_string()));
            self
        }

        fn file_error(mut self, path: &str, kind: std::io::ErrorKind) -> Self {
            self.store_files
                .insert(std::path::PathBuf::from(path), Err(kind));
            self
        }

        fn directory_path(mut self, path: &str) -> Self {
            self.dir_paths.insert(std::path::PathBuf::from(path));
            self
        }
    }

    impl LinuxTrustFs for FakeLinuxTrustFs {
        fn read_cert_file(&self, _path: &Path) -> std::io::Result<String> {
            match &self.cert {
                Some(Ok(pem)) => Ok(pem.clone()),
                Some(Err(kind)) => Err(injected_io_error(*kind)),
                None => Err(injected_io_error(std::io::ErrorKind::NotFound)),
            }
        }

        fn read_dir_entries(&self, dir: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
            match self.dirs.get(&dir.to_string_lossy().into_owned()) {
                Some(Ok(entries)) => Ok(entries.clone()),
                Some(Err(kind)) => Err(injected_io_error(*kind)),
                None => Err(injected_io_error(std::io::ErrorKind::NotFound)),
            }
        }

        fn is_dir(&self, path: &Path) -> bool {
            self.dir_paths.contains(path)
        }

        fn read_store_file(&self, path: &Path) -> std::io::Result<String> {
            match self.store_files.get(path) {
                Some(Ok(content)) => Ok(content.clone()),
                Some(Err(kind)) => Err(injected_io_error(*kind)),
                None => Err(injected_io_error(std::io::ErrorKind::NotFound)),
            }
        }
    }

    #[test]
    fn linux_probe_matches_source_anchor_and_live_bundle() {
        let cert = crate::RootCaPair::generate().unwrap();
        let other = crate::RootCaPair::generate().unwrap();
        let source_dir = LINUX_TRUST_ANCHOR_DIRS[0];
        let anchor = format!("{source_dir}aiproxy.crt");
        let other_anchor = format!("{source_dir}other.crt");
        let fs = FakeLinuxTrustFs::with_cert(cert.cert_pem())
            .dir_entries(source_dir, vec![other_anchor.clone(), anchor.clone()])
            .file(&other_anchor, other.cert_pem())
            .file(&anchor, cert.cert_pem())
            .dir_entries(LINUX_TRUST_LIVE_DIR, vec![]);
        assert!(probe_linux_trust_with(Path::new("/tmp/root.pem"), &fs).is_trusted());

        let live_bundle = format!("{}ca-certificates.crt", LINUX_TRUST_LIVE_DIR);
        let bundle = format!("{}{}", other.cert_pem(), cert.cert_pem());
        let fs = FakeLinuxTrustFs::with_cert(cert.cert_pem())
            .dir_entries(source_dir, vec![])
            .dir_entries(LINUX_TRUST_LIVE_DIR, vec![live_bundle.clone()])
            .file(&live_bundle, &bundle);
        assert!(probe_linux_trust_with(Path::new("/tmp/root.pem"), &fs).is_trusted());
    }

    #[test]
    fn linux_probe_not_trusted_only_when_all_dirs_readable_and_no_match() {
        let cert = crate::RootCaPair::generate().unwrap();
        let other = crate::RootCaPair::generate().unwrap();
        let live_entry = format!("{}other.pem", LINUX_TRUST_LIVE_DIR);
        let fs = FakeLinuxTrustFs::with_cert(cert.cert_pem())
            .dir_entries(LINUX_TRUST_ANCHOR_DIRS[0], vec![])
            .dir_entries(LINUX_TRUST_ANCHOR_DIRS[1], vec![])
            .dir_entries(LINUX_TRUST_LIVE_DIR, vec![live_entry.clone()])
            .file(&live_entry, other.cert_pem());
        let status = probe_linux_trust_with(Path::new("/tmp/root.pem"), &fs);
        assert!(status.is_not_trusted(), "got {status:?}");
        assert!(status.requires_trust_flow());
    }

    #[test]
    fn linux_probe_unknown_when_certificate_missing_unreadable_or_invalid() {
        // Missing cert file: cannot compare fingerprints -> Unknown, not a
        // definitive "not trusted".
        let missing = FakeLinuxTrustFs::default();
        let status = probe_linux_trust_with(Path::new("/tmp/root.pem"), &missing);
        assert!(status.is_unknown(), "got {status:?}");
        assert_eq!(status.error().unwrap().kind, "certificateReadFailed");

        let unreadable = FakeLinuxTrustFs {
            cert: Some(Err(std::io::ErrorKind::PermissionDenied)),
            ..Default::default()
        };
        let status = probe_linux_trust_with(Path::new("/tmp/root.pem"), &unreadable);
        assert!(status.is_unknown(), "got {status:?}");
        let error = status.error().unwrap();
        assert_eq!(error.kind, "certificateReadFailed");
        assert!(error.message.contains("injected test failure"));

        let invalid = FakeLinuxTrustFs::with_cert("not a pem certificate");
        let status = probe_linux_trust_with(Path::new("/tmp/root.pem"), &invalid);
        assert!(status.is_unknown(), "got {status:?}");
        assert_eq!(status.error().unwrap().kind, "certificateInvalid");
    }

    #[test]
    fn linux_probe_unknown_when_trust_directory_is_unreadable() {
        let cert = crate::RootCaPair::generate().unwrap();
        let fs = FakeLinuxTrustFs::with_cert(cert.cert_pem())
            .dir_entries(LINUX_TRUST_ANCHOR_DIRS[0], vec![])
            .dir_entries(LINUX_TRUST_ANCHOR_DIRS[1], vec![])
            .dir_error(LINUX_TRUST_LIVE_DIR, std::io::ErrorKind::PermissionDenied);
        let status = probe_linux_trust_with(Path::new("/tmp/root.pem"), &fs);
        assert!(status.is_unknown(), "got {status:?}");
        let error = status.error().unwrap();
        assert_eq!(error.kind, "trustStoreReadFailed");
        assert!(error.message.contains(LINUX_TRUST_LIVE_DIR), "got {error}");
        assert!(error.message.contains("injected test failure"));
    }

    #[test]
    fn linux_probe_trusted_wins_even_if_another_directory_is_unreadable() {
        let cert = crate::RootCaPair::generate().unwrap();
        let source_dir = LINUX_TRUST_ANCHOR_DIRS[0];
        let anchor = format!("{source_dir}aiproxy.crt");
        let fs = FakeLinuxTrustFs::with_cert(cert.cert_pem())
            .dir_entries(source_dir, vec![anchor.clone()])
            .file(&anchor, cert.cert_pem())
            .dir_error(LINUX_TRUST_LIVE_DIR, std::io::ErrorKind::PermissionDenied);
        let status = probe_linux_trust_with(Path::new("/tmp/root.pem"), &fs);
        assert!(status.is_trusted(), "got {status:?}");
    }

    #[test]
    fn linux_probe_unknown_when_store_entry_is_unreadable() {
        let cert = crate::RootCaPair::generate().unwrap();
        let entry = format!("{}secret.pem", LINUX_TRUST_LIVE_DIR);
        let fs = FakeLinuxTrustFs::with_cert(cert.cert_pem())
            .dir_entries(LINUX_TRUST_ANCHOR_DIRS[0], vec![])
            .dir_entries(LINUX_TRUST_LIVE_DIR, vec![entry.clone()])
            .file_error(&entry, std::io::ErrorKind::PermissionDenied);
        let status = probe_linux_trust_with(Path::new("/tmp/root.pem"), &fs);
        assert!(status.is_unknown(), "got {status:?}");
        let error = status.error().unwrap();
        assert_eq!(error.kind, "trustStoreReadFailed");
        assert!(error.message.contains(&entry), "got {error}");
    }

    #[test]
    fn linux_probe_skips_vanished_non_pem_and_directory_entries() {
        let cert = crate::RootCaPair::generate().unwrap();
        let vanished = format!("{}vanished.pem", LINUX_TRUST_LIVE_DIR);
        let binary = format!("{}binary.der", LINUX_TRUST_LIVE_DIR);
        let directory = format!("{}java", LINUX_TRUST_LIVE_DIR);
        let fs = FakeLinuxTrustFs::with_cert(cert.cert_pem())
            .dir_entries(LINUX_TRUST_ANCHOR_DIRS[0], vec![])
            .dir_entries(
                LINUX_TRUST_LIVE_DIR,
                vec![vanished.clone(), binary.clone(), directory.clone()],
            )
            .file_error(&binary, std::io::ErrorKind::InvalidData)
            .directory_path(&directory);
        let status = probe_linux_trust_with(Path::new("/tmp/root.pem"), &fs);
        assert!(
            status.is_not_trusted(),
            "vanished/non-PEM/directory entries are normal trust-store contents: {status:?}"
        );
    }
}
