//! Android Debug Bridge actions shared by the desktop app and headless CLI.
//!
//! The module deliberately exposes only the actions AIProxy needs. It never
//! forwards arbitrary arguments to adb or to the device shell, and all host
//! inputs are validated before they reach `adb shell`.

mod usb;

pub use usb::{
    prepare_usb_capture, ReverseCleanupReport, UsbCapturePlan, UsbCleanupReport, UsbProxySession,
};

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use aiproxy_sys_util::CommandExt;
use serde::Serialize;
use thiserror::Error;

pub const CERTIFICATE_REMOTE_PATH: &str = "/sdcard/Download/aiproxy-ca.crt";

type Result<T> = std::result::Result<T, AdbError>;

#[derive(Debug, Error)]
pub enum AdbError {
    #[error(
        "adb was not found. Install Android Platform Tools (https://developer.android.com/tools/releases/platform-tools) and ensure `adb` is on PATH or ANDROID_HOME is set."
    )]
    AdbNotFound,
    #[error("failed to run adb: {0}")]
    Spawn(#[source] io::Error),
    #[error("adb {operation} failed: {output}")]
    CommandFailed {
        operation: &'static str,
        output: String,
    },
    #[error("adb {operation} returned malformed output: {output}")]
    MalformedOutput {
        operation: &'static str,
        output: String,
    },
    #[error("{0}")]
    InvalidInput(String),
    #[error(
        "Android device `{serial}` denied `adb shell {shell_command}`: the adb shell lacks android.permission.WRITE_SECURE_SETTINGS. Enable the device's USB-debugging security option that allows modifying system settings, or configure the HTTP proxy manually in the phone's Wi-Fi settings."
    )]
    ProxyPermissionDenied {
        serial: String,
        shell_command: String,
        output: String,
    },
    #[error(
        "Android device already has an active global HTTP proxy. Clear it before starting USB capture so AIProxy does not overwrite it."
    )]
    ActiveProxy,
    #[error(
        "Android device `{serial}` already has a reverse mapping for tcp:{device_port}. Remove that mapping before starting USB capture."
    )]
    ReverseMappingExists { serial: String, device_port: u16 },
    #[error("{cause}; rollback also failed: {cleanup}")]
    RollbackFailed {
        cause: Box<AdbError>,
        cleanup: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdbDevice {
    pub serial: String,
    pub state: String,
    pub model: Option<String>,
    pub product: Option<String>,
    pub device: Option<String>,
    pub transport_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificateInstallReport {
    pub device_serial: String,
    pub remote_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseMapping {
    pub serial: String,
    pub device_endpoint: String,
    pub host_endpoint: String,
}

struct CapturedOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

trait CommandRunner: Send + Sync {
    fn run(&self, program: &OsStr, args: &[OsString]) -> io::Result<CapturedOutput>;
}

struct ProcessRunner;

impl CommandRunner for ProcessRunner {
    fn run(&self, program: &OsStr, args: &[OsString]) -> io::Result<CapturedOutput> {
        let output = Command::new(program).args(args).no_window().output()?;
        Ok(CapturedOutput {
            success: output.status.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

#[derive(Clone)]
pub struct Adb {
    program: PathBuf,
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for Adb {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Adb")
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl Adb {
    /// Locate adb using the same discovery order as the desktop quick actions.
    pub fn discover() -> Result<Self> {
        if probe_program(OsStr::new("adb")) {
            return Ok(Self {
                program: PathBuf::from("adb"),
                runner: Arc::new(ProcessRunner),
            });
        }

        let mut candidates = Vec::new();
        let binary = adb_binary_name();
        for variable in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
            if let Some(root) = std::env::var_os(variable) {
                candidates.push(PathBuf::from(root).join("platform-tools").join(binary));
            }
        }
        if let Some(home) = dirs::home_dir() {
            if cfg!(target_os = "macos") {
                candidates.push(home.join("Library/Android/sdk/platform-tools").join(binary));
            } else if cfg!(target_os = "linux") {
                candidates.push(home.join("Android/Sdk/platform-tools").join(binary));
                candidates.push(home.join(".android/sdk/platform-tools").join(binary));
            }
        }
        #[cfg(target_os = "windows")]
        if let Some(local) = dirs::data_local_dir() {
            candidates.push(local.join("Android/Sdk/platform-tools").join(binary));
        }

        candidates
            .into_iter()
            .find(|candidate| candidate.is_file())
            .map(|program| Self {
                program,
                runner: Arc::new(ProcessRunner),
            })
            .ok_or(AdbError::AdbNotFound)
    }

    #[cfg(test)]
    fn with_runner(program: &str, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            program: PathBuf::from(program),
            runner,
        }
    }

    pub fn list_devices(&self) -> Result<Vec<AdbDevice>> {
        let args = string_args(&["devices", "-l"]);
        let output = self.run(&args)?;
        if !output.success {
            return Err(AdbError::CommandFailed {
                operation: "query devices",
                output: output_text(&output),
            });
        }
        Ok(parse_devices(&String::from_utf8_lossy(&output.stdout)))
    }

    /// Choose a single ready device, matching the desktop quick-action rules.
    pub fn resolve_device(&self, requested_serial: Option<&str>) -> Result<String> {
        let devices = self.list_devices()?;
        let ready = devices
            .iter()
            .filter(|device| device.state == "device" && serial_is_usable(&device.serial))
            .collect::<Vec<_>>();

        if let Some(requested) = requested_serial {
            let Some(device) = devices.iter().find(|device| device.serial == requested) else {
                return Err(AdbError::InvalidInput(format!(
                    "Android device `{requested}` was not found in adb devices. Refresh the device list and try again."
                )));
            };
            if device.state != "device" {
                return Err(AdbError::InvalidInput(format!(
                    "Android device `{requested}` is in `{}` state. Unlock the phone, accept the USB debugging prompt if shown, then try again.",
                    device.state
                )));
            }
            if !serial_is_usable(&device.serial) {
                return Err(AdbError::InvalidInput(format!(
                    "Android device serial `{requested}` cannot be passed safely to adb."
                )));
            }
            return Ok(device.serial.clone());
        }

        if ready.is_empty() {
            let states = devices
                .iter()
                .map(|device| format!("{} ({})", device.serial, device.state))
                .collect::<Vec<_>>();
            if states.is_empty() {
                return Err(AdbError::InvalidInput(
                    "No Android device found via adb. Connect one device and enable USB debugging, then try again."
                        .to_string(),
                ));
            }
            return Err(AdbError::InvalidInput(format!(
                "No ready Android device found via adb. Current device states: {}. Unlock the phone, accept the USB debugging prompt if shown, then try again.",
                states.join(", ")
            )));
        }
        if ready.len() > 1 {
            return Err(AdbError::InvalidInput(format!(
                "Multiple ready Android devices are connected via adb ({}). Choose one with --serial or the device selector, then try again.",
                ready
                    .iter()
                    .map(|device| device.serial.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        Ok(ready[0].serial.clone())
    }

    /// Read the device's global HTTP proxy. `null`, an empty value, and `:0`
    /// all mean that no proxy is active.
    pub fn read_proxy(&self, serial: &str) -> Result<Option<String>> {
        let output = self.shell_output(
            serial,
            &["settings", "get", "global", "http_proxy"],
            "read proxy",
            false,
        )?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let value = stdout.trim();
        if value.is_empty() || value == "null" || value == ":0" {
            Ok(None)
        } else {
            Ok(Some(value.to_string()))
        }
    }

    pub fn set_proxy(&self, serial: &str, host: &str, port: u16) -> Result<String> {
        let host = validate_proxy_host(host)?.to_string();
        let proxy_address = format!("{host}:{port}");
        self.shell_output(
            serial,
            &["settings", "put", "global", "http_proxy", &proxy_address],
            "set proxy",
            true,
        )?;
        Ok(proxy_address)
    }

    pub fn clear_proxy(&self, serial: &str) -> Result<()> {
        self.shell_output(
            serial,
            &["settings", "put", "global", "http_proxy", ":0"],
            "clear proxy",
            true,
        )?;
        Ok(())
    }

    pub fn list_reverse(&self, serial: &str) -> Result<Vec<ReverseMapping>> {
        ensure_serial(serial)?;
        let args = string_args(&["-s", serial, "reverse", "--list"]);
        let output = self.run(&args)?;
        if !output.success {
            return Err(AdbError::CommandFailed {
                operation: "list reverse mappings",
                output: output_text(&output),
            });
        }
        parse_reverse_list(&String::from_utf8_lossy(&output.stdout), serial)
    }

    pub fn add_reverse(&self, serial: &str, device_port: u16, host_port: u16) -> Result<()> {
        ensure_serial(serial)?;
        ensure_port(device_port, "device")?;
        ensure_port(host_port, "host")?;
        let device = format!("tcp:{device_port}");
        let host = format!("tcp:{host_port}");
        let args = string_args(&["-s", serial, "reverse", &device, &host]);
        let output = self.run(&args)?;
        if !output.success {
            return Err(AdbError::CommandFailed {
                operation: "add reverse mapping",
                output: output_text(&output),
            });
        }
        Ok(())
    }

    pub fn remove_reverse(&self, serial: &str, device_port: u16) -> Result<()> {
        ensure_serial(serial)?;
        ensure_port(device_port, "device")?;
        let device = format!("tcp:{device_port}");
        let args = string_args(&["-s", serial, "reverse", "--remove", &device]);
        let output = self.run(&args)?;
        if !output.success {
            return Err(AdbError::CommandFailed {
                operation: "remove reverse mapping",
                output: output_text(&output),
            });
        }
        Ok(())
    }

    /// Push the root certificate and open Android's Security settings. The
    /// caller prepares the installable certificate file; the user still has to
    /// confirm the install on the device.
    pub fn install_certificate(
        &self,
        serial: &str,
        local_cert: &Path,
    ) -> Result<CertificateInstallReport> {
        ensure_serial(serial)?;
        let mut push_args = string_args(&["-s", serial, "push"]);
        push_args.push(local_cert.as_os_str().to_os_string());
        push_args.push(OsString::from(CERTIFICATE_REMOTE_PATH));
        let pushed = self.run(&push_args)?;
        if !pushed.success {
            return Err(AdbError::CommandFailed {
                operation: "push certificate",
                output: output_text(&pushed),
            });
        }

        let scan_uri = format!("file://{CERTIFICATE_REMOTE_PATH}");
        if let Err(error) = self.shell_output(
            serial,
            &[
                "am",
                "broadcast",
                "-a",
                "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
                "-d",
                &scan_uri,
            ],
            "scan certificate",
            false,
        ) {
            tracing::warn!(
                component = "android_adb",
                event = "android_media_scan_failed",
                device_serial = %serial,
                error = %error,
                "media scan broadcast failed; the pushed certificate may need to be selected manually"
            );
        }

        self.shell_output(
            serial,
            &["am", "start", "-a", "android.settings.SECURITY_SETTINGS"],
            "open Android Security settings",
            false,
        )?;

        Ok(CertificateInstallReport {
            device_serial: serial.to_string(),
            remote_path: CERTIFICATE_REMOTE_PATH.to_string(),
        })
    }

    fn shell_output(
        &self,
        serial: &str,
        shell_args: &[&str],
        operation: &'static str,
        classify_proxy_permission: bool,
    ) -> Result<CapturedOutput> {
        ensure_serial(serial)?;
        let mut args = string_args(&["-s", serial, "shell"]);
        args.extend(shell_args.iter().map(OsString::from));
        let output = self.run(&args)?;
        let text = output_text(&output);
        let android_error = text.lines().any(|line| {
            let line = line.trim();
            line.starts_with("Error:") || line.contains("Exception occurred while executing")
        });
        if !output.success || android_error {
            if classify_proxy_permission && is_adb_settings_permission_denied(&text) {
                return Err(AdbError::ProxyPermissionDenied {
                    serial: serial.to_string(),
                    shell_command: shell_args.join(" "),
                    output: text,
                });
            }
            return Err(AdbError::CommandFailed {
                operation,
                output: text,
            });
        }
        Ok(output)
    }

    fn run(&self, args: &[OsString]) -> Result<CapturedOutput> {
        self.runner
            .run(self.program.as_os_str(), args)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    AdbError::AdbNotFound
                } else {
                    AdbError::Spawn(error)
                }
            })
    }
}

/// Validate a host before it is spliced into `adb shell settings put`.
///
/// `adb shell` joins its arguments into one device-side command string, so
/// allow only hostnames, IPv4, and bracketed or bare IPv6 literals.
pub fn validate_proxy_host(host: &str) -> Result<&str> {
    let host = host.trim();
    if is_safe_proxy_host(host) {
        Ok(host)
    } else {
        Err(AdbError::InvalidInput(format!(
            "Invalid Android proxy host `{host}`: expected a hostname or IP address."
        )))
    }
}

fn is_safe_proxy_host(host: &str) -> bool {
    let inner = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);

    let mut bytes = inner.bytes();
    match bytes.next() {
        Some(first) if first.is_ascii_alphanumeric() || first == b':' => {}
        _ => return false,
    }

    !inner.is_empty()
        && inner.len() <= 253
        && inner.bytes().all(|byte| {
            matches!(
                byte,
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b':'
            )
        })
}

fn is_adb_settings_permission_denied(output_text: &str) -> bool {
    output_text.contains("WRITE_SECURE_SETTINGS")
        || (output_text.contains("SecurityException") && output_text.contains("Permission denial"))
}

fn parse_devices(stdout: &str) -> Vec<AdbDevice> {
    let mut devices = Vec::new();
    let mut in_list = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !in_list {
            if trimmed == "List of devices attached" {
                in_list = true;
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }

        let mut parts = trimmed.split_whitespace();
        let serial = parts.next().unwrap_or_default();
        let state = parts.next().unwrap_or_default();
        if serial.is_empty() || state.is_empty() {
            continue;
        }

        let mut model = None;
        let mut product = None;
        let mut device = None;
        let mut transport_id = None;
        for segment in parts {
            if let Some(value) = segment.strip_prefix("model:") {
                model = Some(value.replace('_', " "));
            } else if let Some(value) = segment.strip_prefix("product:") {
                product = Some(value.to_string());
            } else if let Some(value) = segment.strip_prefix("device:") {
                device = Some(value.to_string());
            } else if let Some(value) = segment.strip_prefix("transport_id:") {
                transport_id = Some(value.to_string());
            }
        }
        devices.push(AdbDevice {
            serial: serial.to_string(),
            state: state.to_string(),
            model,
            product,
            device,
            transport_id,
        });
    }
    devices
}

fn parse_reverse_list(stdout: &str, serial: &str) -> Result<Vec<ReverseMapping>> {
    let mut mappings = Vec::new();
    for line in stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let parts = line.split_whitespace().collect::<Vec<_>>();
        if parts.len() < 3 {
            return Err(AdbError::MalformedOutput {
                operation: "parse reverse mappings",
                output: line.to_string(),
            });
        }
        let host_endpoint = parts[parts.len() - 1];
        let device_endpoint = parts[parts.len() - 2];
        if !device_endpoint.contains(':') || !host_endpoint.contains(':') {
            return Err(AdbError::MalformedOutput {
                operation: "parse reverse mappings",
                output: line.to_string(),
            });
        }
        // `adb reverse --list` prints an opaque transport label first, not
        // always the device serial: USB devices commonly show `UsbFfs`, and
        // emulators can show `host-19`. The list command is already scoped by
        // `-s <serial>`, so every row belongs to the selected device.
        mappings.push(ReverseMapping {
            serial: serial.to_string(),
            device_endpoint: device_endpoint.to_string(),
            host_endpoint: host_endpoint.to_string(),
        });
    }
    Ok(mappings)
}

fn output_text(output: &CapturedOutput) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    match (stdout.is_empty(), stderr.is_empty()) {
        (false, false) => format!("{stdout}; {stderr}"),
        (false, true) => stdout,
        (true, false) => stderr,
        (true, true) => "no output".to_string(),
    }
}

fn string_args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

fn ensure_serial(serial: &str) -> Result<()> {
    if serial_is_usable(serial) {
        Ok(())
    } else {
        Err(AdbError::InvalidInput(
            "Android device serial must not be empty or start with `-`.".to_string(),
        ))
    }
}

fn serial_is_usable(serial: &str) -> bool {
    !serial.is_empty()
        && !serial.starts_with('-')
        && !serial.chars().any(|character| character.is_whitespace())
}

fn ensure_port(port: u16, side: &str) -> Result<()> {
    if port == 0 {
        Err(AdbError::InvalidInput(format!(
            "{side} port must be between 1 and 65535."
        )))
    } else {
        Ok(())
    }
}

fn adb_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "adb.exe"
    } else {
        "adb"
    }
}

fn probe_program(program: &OsStr) -> bool {
    Command::new(program)
        .arg("--version")
        .no_window()
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex;

    type Handler = dyn Fn(&[OsString]) -> io::Result<CapturedOutput> + Send + Sync;

    pub(crate) struct FakeRunner {
        calls: Mutex<Vec<Vec<String>>>,
        handler: Box<Handler>,
    }

    impl FakeRunner {
        pub(crate) fn new(
            handler: impl Fn(&[OsString]) -> io::Result<CapturedOutput> + Send + Sync + 'static,
        ) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                handler: Box::new(handler),
            }
        }

        pub(crate) fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, _program: &OsStr, args: &[OsString]) -> io::Result<CapturedOutput> {
            self.calls.lock().unwrap().push(
                args.iter()
                    .map(|arg| arg.to_string_lossy().to_string())
                    .collect(),
            );
            (self.handler)(args)
        }
    }

    pub(crate) fn adb_with(
        handler: impl Fn(&[OsString]) -> io::Result<CapturedOutput> + Send + Sync + 'static,
    ) -> (Adb, Arc<FakeRunner>) {
        let runner = Arc::new(FakeRunner::new(handler));
        (
            Adb::with_runner("adb", runner.clone() as Arc<dyn CommandRunner>),
            runner,
        )
    }

    pub(crate) fn output(success: bool, stdout: &str, stderr: &str) -> CapturedOutput {
        CapturedOutput {
            success,
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    pub(crate) fn ok(stdout: &str) -> io::Result<CapturedOutput> {
        Ok(output(true, stdout, ""))
    }

    pub(crate) fn fail(stderr: &str) -> io::Result<CapturedOutput> {
        Ok(output(false, "", stderr))
    }

    pub(crate) fn args(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{adb_with, args, fail, ok, output};
    use super::*;

    fn with_devices(listing: &'static str) -> Adb {
        adb_with(move |_| ok(listing)).0
    }

    #[test]
    fn devices_parser_ignores_daemon_messages_and_keeps_all_states() {
        let stdout = "* daemon not running; starting now at tcp:5037\n\
                      * daemon started successfully\n\
                      List of devices attached\n\
                      BASG7 device product:shiba model:Pixel_8 device:shiba transport_id:4\n\
                      R58M unauthorized usb:1-2\n\
                      emulator-5554 offline\n\
                      10.0.0.2:5555 device product:a model:My_Phone device:a transport_id:9\n";
        let devices = parse_devices(stdout);
        assert_eq!(devices.len(), 4);
        assert_eq!(devices[0].serial, "BASG7");
        assert_eq!(devices[0].model.as_deref(), Some("Pixel 8"));
        assert_eq!(devices[0].transport_id.as_deref(), Some("4"));
        assert_eq!(devices[1].state, "unauthorized");
        assert_eq!(devices[2].state, "offline");
        assert_eq!(devices[3].serial, "10.0.0.2:5555");
    }

    #[test]
    fn resolve_device_uses_the_only_ready_device_and_refuses_ambiguity() {
        let adb = with_devices(
            "List of devices attached\nWIN unauthorized\nREADY device model:A\nOTHER offline\n",
        );
        assert_eq!(adb.resolve_device(None).unwrap(), "READY");
        assert_eq!(adb.resolve_device(Some("READY")).unwrap(), "READY");
    }

    #[test]
    fn resolve_device_explains_unavailable_and_multiple_devices() {
        let none = with_devices("List of devices attached\n");
        assert!(matches!(
            none.resolve_device(None),
            Err(AdbError::InvalidInput(message)) if message.contains("No Android device found")
        ));

        let unauthorized = with_devices("List of devices attached\nWIN unauthorized\n");
        assert!(matches!(
            unauthorized.resolve_device(None),
            Err(AdbError::InvalidInput(message)) if message.contains("WIN (unauthorized)")
        ));
        assert!(matches!(
            unauthorized.resolve_device(Some("WIN")),
            Err(AdbError::InvalidInput(message)) if message.contains("`unauthorized` state")
        ));
        assert!(matches!(
            unauthorized.resolve_device(Some("MISSING")),
            Err(AdbError::InvalidInput(message)) if message.contains("was not found")
        ));

        let multiple = with_devices("List of devices attached\nFIRST device\nSECOND device\n");
        assert!(matches!(
            multiple.resolve_device(None),
            Err(AdbError::InvalidInput(message)) if message.contains("FIRST, SECOND")
        ));
    }

    #[test]
    fn proxy_host_validation_accepts_hostnames_and_ips_only() {
        for host in ["192.168.1.10", "desktop.lan", "My-PC", "[::1]", "fe80::1"] {
            assert!(is_safe_proxy_host(host), "{host}");
        }
        for host in [
            "",
            "127.0.0.1; reboot",
            "$(reboot)",
            "`id`",
            "host name",
            "a\tb",
            "[::1",
            "-x",
            &"a".repeat(254),
        ] {
            assert!(!is_safe_proxy_host(host), "{host}");
        }
        assert!(matches!(
            validate_proxy_host("$(reboot)"),
            Err(AdbError::InvalidInput(_))
        ));
        assert_eq!(validate_proxy_host(" desktop.lan ").unwrap(), "desktop.lan");
    }

    #[test]
    fn settings_permission_denial_is_recognized_conservatively() {
        assert!(is_adb_settings_permission_denied(
            "Exception occurred while executing 'put': java.lang.SecurityException: Permission denial, must have one of: [android.permission.WRITE_SECURE_SETTINGS]"
        ));
        assert!(is_adb_settings_permission_denied(
            "Security exception: Permission denial: writing to settings requires:android.permission.WRITE_SECURE_SETTINGS"
        ));
        assert!(is_adb_settings_permission_denied(
            "java.lang.SecurityException: Permission denial"
        ));
        assert!(!is_adb_settings_permission_denied("error: device offline"));
        assert!(!is_adb_settings_permission_denied(
            "Exception occurred while executing 'put': java.lang.IllegalArgumentException: bad value"
        ));
        assert!(!is_adb_settings_permission_denied("no output"));
    }

    #[test]
    fn read_proxy_treats_defaults_as_inactive() {
        for value in ["null\n", ":0\n", "\r\n", ""] {
            let adb = adb_with(move |_| ok(value)).0;
            assert_eq!(adb.read_proxy("SERIAL").unwrap(), None, "{value:?}");
        }
        let adb = adb_with(|_| ok(" 10.0.0.2:8888 \n")).0;
        assert_eq!(
            adb.read_proxy("SERIAL").unwrap().as_deref(),
            Some("10.0.0.2:8888")
        );
    }

    #[test]
    fn set_and_clear_proxy_use_fixed_shell_commands() {
        let (adb, runner) = adb_with(|_| ok(""));
        let address = adb.set_proxy("SERIAL", "desktop.lan", 8888).unwrap();
        assert_eq!(address, "desktop.lan:8888");
        adb.clear_proxy("SERIAL").unwrap();
        let calls = runner.calls();
        assert_eq!(
            calls[0],
            [
                "-s",
                "SERIAL",
                "shell",
                "settings",
                "put",
                "global",
                "http_proxy",
                "desktop.lan:8888"
            ]
        );
        assert_eq!(
            calls[1],
            [
                "-s",
                "SERIAL",
                "shell",
                "settings",
                "put",
                "global",
                "http_proxy",
                ":0"
            ]
        );
    }

    #[test]
    fn proxy_write_permission_denial_has_a_dedicated_error() {
        let (adb, _) = adb_with(|_| {
            fail("java.lang.SecurityException: Permission denial ... WRITE_SECURE_SETTINGS")
        });
        let error = adb.set_proxy("SERIAL", "192.168.0.107", 8888).unwrap_err();
        match error {
            AdbError::ProxyPermissionDenied {
                serial,
                shell_command,
                ..
            } => {
                assert_eq!(serial, "SERIAL");
                assert_eq!(
                    shell_command,
                    "settings put global http_proxy 192.168.0.107:8888"
                );
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn android_shell_errors_are_rejected_even_with_a_zero_exit() {
        let (adb, _) = adb_with(|_| ok("Error: injection denied\n"));
        let error = adb.set_proxy("SERIAL", "desktop.lan", 8888).unwrap_err();
        assert!(matches!(
            error,
            AdbError::CommandFailed {
                operation: "set proxy",
                ..
            }
        ));
        let error = adb.read_proxy("SERIAL").unwrap_err();
        assert!(matches!(
            error,
            AdbError::CommandFailed {
                operation: "read proxy",
                ..
            }
        ));
    }

    #[test]
    fn reverse_list_accepts_transport_labels_instead_of_serials() {
        let stdout = "\
            UsbFfs tcp:8888 tcp:8888\n\
            host-19 localabstract:name tcp:7000\n";
        let mappings = parse_reverse_list(stdout, "SERIAL").unwrap();
        assert_eq!(mappings.len(), 2);
        assert_eq!(
            mappings[0],
            ReverseMapping {
                serial: "SERIAL".to_string(),
                device_endpoint: "tcp:8888".to_string(),
                host_endpoint: "tcp:8888".to_string(),
            }
        );
        assert_eq!(mappings[1].serial, "SERIAL");
        assert_eq!(mappings[1].device_endpoint, "localabstract:name");
    }

    #[test]
    fn malformed_reverse_list_is_an_error() {
        assert!(matches!(
            parse_reverse_list("SERIAL tcp:8888\n", "SERIAL"),
            Err(AdbError::MalformedOutput {
                operation: "parse reverse mappings",
                ..
            })
        ));
        assert!(matches!(
            parse_reverse_list("SERIAL nonsense tcp:8888\n", "SERIAL"),
            Err(AdbError::MalformedOutput { .. })
        ));
    }

    #[test]
    fn reverse_commands_pass_ports_as_arguments() {
        let (adb, runner) = adb_with(|_| ok(""));
        adb.add_reverse("SERIAL", 9001, 8888).unwrap();
        adb.remove_reverse("SERIAL", 9001).unwrap();
        let calls = runner.calls();
        assert_eq!(
            calls[0],
            ["-s", "SERIAL", "reverse", "tcp:9001", "tcp:8888"]
        );
        assert_eq!(
            calls[1],
            ["-s", "SERIAL", "reverse", "--remove", "tcp:9001"]
        );
    }

    #[test]
    fn install_certificate_pushes_scans_then_opens_security_settings() {
        let (adb, runner) = adb_with(|_| ok("Success\n"));
        let report = adb
            .install_certificate("SERIAL", Path::new("/tmp/aiproxy ca.crt"))
            .unwrap();
        assert_eq!(report.device_serial, "SERIAL");
        assert_eq!(report.remote_path, CERTIFICATE_REMOTE_PATH);
        let calls = runner.calls();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[0][..4],
            ["-s", "SERIAL", "push", "/tmp/aiproxy ca.crt"]
        );
        assert_eq!(calls[0][4], CERTIFICATE_REMOTE_PATH);
        assert_eq!(calls[1][..4], ["-s", "SERIAL", "shell", "am"]);
        assert!(calls[1].contains(&"android.intent.action.MEDIA_SCANNER_SCAN_FILE".to_string()));
        assert_eq!(
            calls[2],
            [
                "-s",
                "SERIAL",
                "shell",
                "am",
                "start",
                "-a",
                "android.settings.SECURITY_SETTINGS"
            ]
        );
    }

    #[test]
    fn install_certificate_continues_when_media_scan_fails() {
        let (adb, runner) = adb_with(|raw_args| {
            if args(raw_args).iter().any(|arg| arg == "broadcast") {
                fail("broadcast unavailable")
            } else {
                ok("done")
            }
        });
        adb.install_certificate("SERIAL", Path::new("/tmp/aiproxy-ca.crt"))
            .unwrap();
        assert_eq!(runner.calls().len(), 3);
    }

    #[test]
    fn install_certificate_aborts_when_push_fails() {
        let (adb, runner) = adb_with(|_| fail("read-only file system"));
        let error = adb
            .install_certificate("SERIAL", Path::new("/tmp/aiproxy-ca.crt"))
            .unwrap_err();
        assert!(matches!(
            error,
            AdbError::CommandFailed {
                operation: "push certificate",
                ..
            }
        ));
        assert_eq!(runner.calls().len(), 1);
    }

    #[test]
    fn install_certificate_reports_launch_failure() {
        let (adb, _) = adb_with(|raw_args| {
            if args(raw_args).iter().any(|arg| arg == "start") {
                ok("Error: Activity not started\n")
            } else {
                ok("done")
            }
        });
        let error = adb
            .install_certificate("SERIAL", Path::new("/tmp/aiproxy-ca.crt"))
            .unwrap_err();
        assert!(matches!(
            error,
            AdbError::CommandFailed {
                operation: "open Android Security settings",
                ..
            }
        ));
    }

    #[test]
    fn unsafe_serials_are_rejected_before_spawning_adb() {
        let (adb, runner) = adb_with(|_| ok(""));
        let error = adb.set_proxy("-s", "desktop.lan", 8888).unwrap_err();
        assert!(matches!(error, AdbError::InvalidInput(_)));
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn client_command_failures_keep_their_diagnostics() {
        let (adb, _) = adb_with(|raw_args| {
            if args(raw_args).contains(&"devices".to_string()) {
                Ok(output(false, "", "cannot connect to daemon"))
            } else {
                ok("")
            }
        });
        let error = adb.list_devices().unwrap_err();
        assert!(matches!(
            error,
            AdbError::CommandFailed {
                operation: "query devices",
                output,
            } if output.contains("cannot connect to daemon")
        ));
    }
}
