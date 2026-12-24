mod capture;
mod verify;

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use aiproxy_adb::{validate_proxy_host, Adb};
use aiproxy_db::body_store::BodyStore;
use aiproxy_db::connection::{self, DataDirOwner};
use aiproxy_mcp::config::{write_config, AgentAccessConfig, AgentAccessPermissions};
use aiproxy_mcp::AppPaths;
use aiproxy_tls_manager::{CertStorage, RootCaPair};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

#[derive(Parser)]
#[command(
    version,
    about = "Capture HTTP, HTTPS and WebSocket traffic without a desktop session"
)]
struct Cli {
    #[arg(long, value_name = "ABSOLUTE_PATH")]
    data_dir: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Initialize a dedicated data directory.
    Init,
    /// Configure read-only Agent Access for this data directory.
    AgentAccess {
        #[command(subcommand)]
        action: AgentAccess,
    },
    /// Manage the CA used by opted-in test clients.
    Ca {
        #[command(subcommand)]
        action: Ca,
    },
    /// Run a loopback forward proxy until interrupted.
    Run {
        #[arg(long, default_value_t = 8888)]
        port: u16,
        /// Caller-chosen run identifier. Defaults to a new UUID for every start.
        #[arg(long, value_name = "RUN_ID", value_parser = parse_run_id)]
        run_id: Option<String>,
        /// Stop when the owning process closes stdin. Used by the local MCP controller.
        #[arg(long, hide = true)]
        agent_controlled: bool,
        /// An exact DNS hostname or IP address to decrypt. Repeat for multiple hosts.
        #[arg(long, value_name = "HOST", value_parser = parse_host)]
        intercept_host: Vec<String>,
        /// Forward the loopback proxy over `adb reverse` and set the Android device proxy.
        #[arg(long)]
        usb: bool,
        /// Android device serial; required when more than one ready device is connected.
        #[arg(long, value_name = "SERIAL", requires = "usb")]
        serial: Option<String>,
        /// Device-side loopback port for USB capture. Defaults to the proxy's bound port.
        #[arg(long, value_name = "PORT", value_parser = parse_nonzero_port, requires = "usb")]
        device_port: Option<u16>,
    },
    /// Check completed evidence from one run without sending requests.
    Verify {
        #[arg(long, value_name = "RUN_ID")]
        run_id: String,
        #[arg(long, value_name = "FILE")]
        check: PathBuf,
        #[arg(long, value_name = "DIRECTORY")]
        report_dir: PathBuf,
    },
    /// Prepare an Android device for capture through adb.
    Adb {
        #[command(subcommand)]
        action: AdbAction,
    },
}

#[derive(Subcommand)]
enum AdbAction {
    /// List adb devices, including unauthorized and offline states.
    Devices,
    /// Push this data directory's CA to Downloads and open Android Security settings.
    InstallCert {
        /// Target device serial when more than one ready device is connected.
        #[arg(long, value_name = "SERIAL")]
        serial: Option<String>,
    },
    /// Set the Android global HTTP proxy.
    SetProxy {
        /// Target device serial when more than one ready device is connected.
        #[arg(long, value_name = "SERIAL")]
        serial: Option<String>,
        /// Proxy hostname or IP address reachable by the device.
        #[arg(long, value_name = "HOST")]
        host: String,
        /// Proxy port.
        #[arg(long, value_name = "PORT", value_parser = parse_nonzero_port)]
        port: u16,
    },
    /// Clear the Android global HTTP proxy.
    ClearProxy {
        /// Target device serial when more than one ready device is connected.
        #[arg(long, value_name = "SERIAL")]
        serial: Option<String>,
    },
}

#[derive(Subcommand)]
enum AgentAccess {
    Enable {
        /// Allow this directory's MCP service to own a loopback capture run.
        #[arg(long)]
        control: bool,
        /// Allow temporary in-memory rules in an MCP-owned headless run.
        #[arg(long)]
        rules: bool,
    },
    Disable,
}

#[derive(Subcommand)]
enum Ca {
    Init,
}

fn main() -> std::process::ExitCode {
    match execute(Cli::parse()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("aiproxy-capture: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(io::stderr)
        .with_ansi(false)
        .try_init()?;

    let initialize = matches!(cli.command, Command::Init);
    let directory = resolve_data_dir(&cli.data_dir, initialize)?;
    let paths = AppPaths::resolve(Some(directory), None)?;
    if !initialize && !connection::is_headless_dir(&paths.data_dir) {
        return Err("initialize this directory with aiproxy-capture init first".into());
    }

    match cli.command {
        Command::Init => {
            let owner = claim(&paths.data_dir)?;
            connection::mark_headless_dir(&paths.data_dir, &owner)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&paths.data_dir, fs::Permissions::from_mode(0o700))?;
            }
            connection::open_database_in(&paths.data_dir)?;
            BodyStore::new(paths.body_dir).ensure_dir()?;
            print_json(json!({"dataDir": paths.data_dir}))
        }
        Command::AgentAccess { action } => {
            let (enabled, control, rules) = match action {
                AgentAccess::Enable { control, rules } => (true, control, rules),
                AgentAccess::Disable => (false, false, false),
            };
            write_config(
                &paths.config_path,
                &AgentAccessConfig {
                    enabled,
                    permissions: AgentAccessPermissions {
                        read_web_socket: enabled,
                        control_capture: control,
                        manage_rules: rules,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )?;
            print_json(json!({"enabled": enabled, "controlCapture": control, "manageRules": rules}))
        }
        Command::Ca { action: Ca::Init } => {
            let _owner = claim(&paths.data_dir)?;
            let storage = cert_storage(&paths.data_dir);
            if !storage.root_cert_exists() {
                if storage.root_cert_path().exists() || storage.root_key_path().exists() {
                    return Err("CA files are incomplete or invalid. Restore the existing certificate and key, or initialize a fresh data directory.".into());
                }
                let pair = RootCaPair::generate()?;
                storage.save_root_cert(pair.cert_pem(), pair.key_pem())?;
            }
            load_ca(&storage)?;
            print_json(json!({"certPath": storage.root_cert_path()}))
        }
        Command::Run {
            port,
            run_id,
            agent_controlled,
            intercept_host,
            usb,
            serial,
            device_port,
        } => {
            let _owner = claim(&paths.data_dir)?;
            let runtime = tokio::runtime::Runtime::new()?;
            let usb = usb.then_some(capture::UsbCaptureOptions {
                serial,
                device_port,
            });
            let run_id = run_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let result = runtime.block_on(capture::run(
                paths,
                port,
                intercept_host,
                usb,
                &run_id,
                agent_controlled,
            ));
            runtime.shutdown_timeout(std::time::Duration::from_secs(1));
            result
        }
        Command::Verify {
            run_id,
            check,
            report_dir,
        } => {
            let code = verify::run(&paths, &run_id, &check, &report_dir);
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Command::Adb { action } => run_adb_command(&paths, action),
    }
}

fn run_adb_command(paths: &AppPaths, action: AdbAction) -> Result<()> {
    match action {
        AdbAction::Devices => {
            let adb = Adb::discover()?;
            let devices = adb.list_devices()?;
            print_json(json!({ "devices": devices }))
        }
        AdbAction::InstallCert { serial } => {
            let storage = cert_storage(&paths.data_dir);
            if !storage.root_cert_exists() {
                return Err("No certificate found. Run `aiproxy-capture ca init` first.".into());
            }
            storage.ensure_root_cert_install_copy()?;
            let local_cert = storage.root_cert_install_path();
            let adb = Adb::discover()?;
            let device_serial = adb.resolve_device(serial.as_deref())?;
            let report = adb.install_certificate(&device_serial, local_cert)?;
            print_json(json!({
                "success": true,
                "deviceSerial": report.device_serial,
                "remotePath": report.remote_path,
            }))
        }
        AdbAction::SetProxy { serial, host, port } => {
            let host = validate_proxy_host(&host)?;
            let adb = Adb::discover()?;
            let device_serial = adb.resolve_device(serial.as_deref())?;
            let proxy_address = adb.set_proxy(&device_serial, host, port)?;
            print_json(json!({
                "success": true,
                "deviceSerial": device_serial,
                "proxyAddress": proxy_address,
            }))
        }
        AdbAction::ClearProxy { serial } => {
            let adb = Adb::discover()?;
            let device_serial = adb.resolve_device(serial.as_deref())?;
            adb.clear_proxy(&device_serial)?;
            print_json(json!({
                "success": true,
                "deviceSerial": device_serial,
                "proxyAddress": null,
            }))
        }
    }
}

fn resolve_data_dir(path: &Path, initialize: bool) -> Result<PathBuf> {
    if !path.is_absolute() {
        return Err("--data-dir must be an absolute path".into());
    }
    let desktop = connection::resolve_db_dir()?;
    if path == desktop {
        return Err("choose a dedicated directory outside the desktop data directory".into());
    }
    if initialize && !path.exists() {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(path)?;
    }
    let directory = path
        .canonicalize()
        .map_err(|error| format!("open data directory {}: {error}", path.display()))?;
    if desktop
        .canonicalize()
        .is_ok_and(|desktop| directory.starts_with(desktop))
    {
        return Err("choose a dedicated directory outside the desktop data directory".into());
    }
    // Compare canonical paths before simplifying: a long child may require a
    // verbatim prefix even when its desktop parent does not.
    Ok(dunce::simplified(&directory).to_path_buf())
}

fn claim(path: &Path) -> Result<DataDirOwner> {
    DataDirOwner::claim(path)?
        .ok_or_else(|| "data directory is already in use by another AIProxy process".into())
}

fn cert_storage(path: &Path) -> CertStorage {
    CertStorage::in_directory(path.join("certs"))
}

fn load_ca(storage: &CertStorage) -> Result<RootCaPair> {
    Ok(RootCaPair::load_from_pem(
        &storage.load_root_cert_pem()?,
        &storage.load_root_key_pem()?,
    )?)
}

fn print_json(value: Value) -> Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

fn parse_host(value: &str) -> std::result::Result<String, String> {
    let literal = value
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(value);
    if let Ok(ip) = literal.parse::<std::net::IpAddr>() {
        return Ok(ip.to_string());
    }
    let host = value.strip_suffix('.').unwrap_or(value);
    let valid = host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        });
    valid
        .then(|| host.to_ascii_lowercase())
        .ok_or_else(|| "expected an exact hostname or IP address without a port".to_owned())
}

fn parse_nonzero_port(value: &str) -> std::result::Result<u16, String> {
    let port = value
        .parse::<u16>()
        .map_err(|_| "expected a port between 1 and 65535".to_string())?;
    if port == 0 {
        Err("port must be between 1 and 65535".to_string())
    } else {
        Ok(port)
    }
}

fn parse_run_id(value: &str) -> std::result::Result<String, String> {
    let valid = !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    valid
        .then(|| value.to_owned())
        .ok_or_else(|| "run id must use 1-128 ASCII letters, digits, '-' or '_'".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_accepts_an_ephemeral_port_and_repeated_hosts() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        let cli = Cli::try_parse_from([
            "aiproxy-capture",
            "--data-dir",
            "dir",
            "run",
            "--port",
            "0",
            "--intercept-host",
            "first.test",
            "--intercept-host",
            "second.test",
        ])
        .unwrap();
        let Command::Run {
            port,
            run_id,
            intercept_host,
            usb,
            serial,
            device_port,
            agent_controlled: _,
        } = cli.command
        else {
            panic!("expected run")
        };
        assert_eq!(port, 0);
        assert!(run_id.is_none());
        assert_eq!(intercept_host, ["first.test", "second.test"]);
        assert!(!usb);
        assert!(serial.is_none());
        assert!(device_port.is_none());
    }

    #[test]
    fn cli_accepts_a_bounded_run_id_and_read_only_verify() {
        let cli = Cli::try_parse_from([
            "aiproxy-capture",
            "--data-dir",
            "dir",
            "run",
            "--run-id",
            "ci-2026_12",
        ])
        .unwrap();
        let Command::Run { run_id, .. } = cli.command else {
            panic!("expected run")
        };
        assert_eq!(run_id.as_deref(), Some("ci-2026_12"));
        assert!(Cli::try_parse_from([
            "aiproxy-capture",
            "--data-dir",
            "dir",
            "run",
            "--run-id",
            "contains/slash",
        ])
        .is_err());

        let cli = Cli::try_parse_from([
            "aiproxy-capture",
            "--data-dir",
            "dir",
            "verify",
            "--run-id",
            "ci-2026_12",
            "--check",
            "check.json",
            "--report-dir",
            "reports",
        ])
        .unwrap();
        let Command::Verify {
            run_id,
            check,
            report_dir,
        } = cli.command
        else {
            panic!("expected verify")
        };
        assert_eq!(run_id, "ci-2026_12");
        assert_eq!(check, PathBuf::from("check.json"));
        assert_eq!(report_dir, PathBuf::from("reports"));
    }

    #[test]
    fn cli_accepts_usb_capture_options_and_fixed_adb_actions() {
        let cli = Cli::try_parse_from([
            "aiproxy-capture",
            "--data-dir",
            "dir",
            "run",
            "--usb",
            "--serial",
            "SERIAL",
            "--device-port",
            "9001",
        ])
        .unwrap();
        let Command::Run {
            usb,
            serial,
            device_port,
            ..
        } = cli.command
        else {
            panic!("expected run")
        };
        assert!(usb);
        assert_eq!(serial.as_deref(), Some("SERIAL"));
        assert_eq!(device_port, Some(9001));

        let cli = Cli::try_parse_from([
            "aiproxy-capture",
            "--data-dir",
            "dir",
            "adb",
            "set-proxy",
            "--serial",
            "SERIAL",
            "--host",
            "desktop.lan",
            "--port",
            "8888",
        ])
        .unwrap();
        let Command::Adb {
            action: AdbAction::SetProxy { serial, host, port },
        } = cli.command
        else {
            panic!("expected adb set-proxy")
        };
        assert_eq!(serial.as_deref(), Some("SERIAL"));
        assert_eq!(host, "desktop.lan");
        assert_eq!(port, 8888);
    }

    #[test]
    fn cli_rejects_usb_options_without_usb_and_zero_ports() {
        for args in [
            vec![
                "aiproxy-capture",
                "--data-dir",
                "dir",
                "run",
                "--serial",
                "S",
            ],
            vec![
                "aiproxy-capture",
                "--data-dir",
                "dir",
                "run",
                "--device-port",
                "9001",
            ],
            vec![
                "aiproxy-capture",
                "--data-dir",
                "dir",
                "run",
                "--usb",
                "--device-port",
                "0",
            ],
            vec![
                "aiproxy-capture",
                "--data-dir",
                "dir",
                "adb",
                "set-proxy",
                "--host",
                "desktop.lan",
                "--port",
                "0",
            ],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn intercept_host_does_not_accept_patterns_or_authorities() {
        assert_eq!(parse_host("EXAMPLE.test.").unwrap(), "example.test");
        assert_eq!(parse_host("[::1]").unwrap(), "::1");
        for input in [
            "*",
            "*.example.test",
            ".example.test",
            "example.test:443",
            "https://example.test",
            "127.0.0.0/8",
            "",
            "a..b",
            "[::1",
        ] {
            assert!(parse_host(input).is_err(), "{input}");
        }
    }
}
