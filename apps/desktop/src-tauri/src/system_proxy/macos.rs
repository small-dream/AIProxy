use super::{SystemProxyApplyFailure, SystemProxySettings};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

const NETWORKSETUP_PATH: &str = "/usr/sbin/networksetup";
const PROXY_BYPASS_DOMAINS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MacosSystemProxySnapshot {
    services: Vec<MacosNetworkServiceSnapshot>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct MacosNetworkServiceSnapshot {
    auto_proxy_discovery_enabled: bool,
    auto_proxy_url: MacosAutoProxyUrlSnapshot,
    bypass_domains: Vec<String>,
    service_name: String,
    web_proxy: MacosProxyProtocolSnapshot,
    secure_web_proxy: MacosProxyProtocolSnapshot,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct MacosProxyProtocolSnapshot {
    enabled: bool,
    port: Option<u16>,
    server: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct MacosAutoProxyUrlSnapshot {
    enabled: bool,
    url: Option<String>,
}

pub fn capture_system_proxy_snapshot() -> Result<MacosSystemProxySnapshot, String> {
    let services = list_network_services()?
        .into_iter()
        .map(|service_name| {
            Ok(MacosNetworkServiceSnapshot {
                auto_proxy_discovery_enabled: get_auto_proxy_discovery_state(&service_name)?,
                auto_proxy_url: get_auto_proxy_url_snapshot(&service_name)?,
                bypass_domains: get_proxy_bypass_domains(&service_name)?,
                web_proxy: get_proxy_snapshot(&service_name, ProxyKind::Web)?,
                secure_web_proxy: get_proxy_snapshot(&service_name, ProxyKind::SecureWeb)?,
                service_name,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    tracing::debug!(
        component = "desktop.system_proxy.macos",
        event = "snapshot_captured",
        service_count = services.len(),
        "snapshot_captured"
    );

    Ok(MacosSystemProxySnapshot { services })
}

pub fn apply_system_proxy_settings(settings: &SystemProxySettings) -> Result<(), String> {
    let snapshot = capture_system_proxy_snapshot()?;
    apply_system_proxy_settings_with_pre_snapshot(settings, snapshot)
        .map_err(|failure| failure.to_string())
}

pub fn apply_system_proxy_settings_with_pre_snapshot(
    settings: &SystemProxySettings,
    snapshot: MacosSystemProxySnapshot,
) -> Result<(), SystemProxyApplyFailure> {
    match apply_system_proxy_settings_with_snapshot(settings, &snapshot) {
        Ok(()) => {
            tracing::info!(
                component = "desktop.system_proxy.macos",
                event = "proxy_settings_applied",
                endpoint = %settings.endpoint(),
                "proxy_settings_applied"
            );
            Ok(())
        }
        // M27: the inner apply already rolled back every service on failure
        // (so a multi-service apply is atomic), so we only surface the
        // aggregated error here. The error message includes any rollback
        // failures that occurred during the inner apply.
        Err(error) => Err(error),
    }
}

pub fn restore_system_proxy(snapshot: &MacosSystemProxySnapshot) -> Result<(), String> {
    let mut failures = Vec::new();

    for service in &snapshot.services {
        if let Err(error) = restore_service_proxy_settings(service) {
            tracing::error!(
                component = "desktop.system_proxy.macos",
                event = "service_restore_failed",
                service_name = %service.service_name,
                error = %error,
                "service_restore_failed"
            );
            failures.push(format!("{}: {error}", service.service_name));
        }
    }

    if !failures.is_empty() {
        return Err(format!(
            "failed to restore macOS system proxy settings for {}",
            failures.join(", ")
        ));
    }

    tracing::info!(
        component = "desktop.system_proxy.macos",
        event = "proxy_settings_restored",
        service_count = snapshot.services.len(),
        "proxy_settings_restored"
    );

    Ok(())
}

fn apply_system_proxy_settings_with_snapshot(
    settings: &SystemProxySettings,
    snapshot: &MacosSystemProxySnapshot,
) -> Result<(), SystemProxyApplyFailure> {
    // M27: previously the first `?` on any service aborted the whole apply,
    // leaving the remaining services unmodified AND the failed service in a
    // half-applied state (PAC disabled, web proxy server set but not enabled,
    // etc.). Now we attempt every service, collecting per-service errors. If
    // any service failed we roll back ALL services to the snapshot (best
    // effort) and return an aggregated error, so the apply is atomic across
    // services: either every service is set, or every service is restored.
    let mut failures: Vec<String> = Vec::new();

    for service in &snapshot.services {
        if let Err(error) = apply_service_proxy_with_snapshot(&service.service_name, settings) {
            tracing::error!(
                component = "desktop.system_proxy.macos",
                event = "service_apply_failed",
                service_name = %service.service_name,
                error = %error,
                "service_apply_failed"
            );
            failures.push(format!("{}: {error}", service.service_name));
        }
    }

    if failures.is_empty() {
        return Ok(());
    }

    // At least one service failed — roll back every service so we do not leave
    // the system in a half-applied (multi-service) state. Rollback failures are
    // collected separately so callers can tell "apply failed but OS restored"
    // from "OS may still be half-applied and the recovery snapshot is needed".
    let mut rollback_failures: Vec<String> = Vec::new();
    for service in &snapshot.services {
        if let Err(restore_error) = restore_service_proxy_settings(service) {
            tracing::error!(
                component = "desktop.system_proxy.macos",
                event = "apply_rollback_service_failed",
                service_name = %service.service_name,
                error = %restore_error,
                "apply_rollback_service_failed"
            );
            rollback_failures.push(format!(
                "rollback {}: {restore_error}",
                service.service_name
            ));
        }
    }

    let apply_error = format!(
        "failed to apply macOS proxy settings to one or more services: {}",
        failures.join(", ")
    );
    if rollback_failures.is_empty() {
        Err(SystemProxyApplyFailure::apply_failed(apply_error))
    } else {
        Err(SystemProxyApplyFailure::apply_and_rollback_failed(
            apply_error,
            format!(
                "failed to restore macOS proxy settings: {}",
                rollback_failures.join(", ")
            ),
        ))
    }
}

/// M27: apply the proxy settings to a single network service. Extracted from
/// `apply_system_proxy_settings_with_snapshot` so a per-service failure can be
/// collected without aborting the remaining services. Each service is set up
/// "server-first then enable" so the proxy is never briefly enabled pointing
/// at a stale server.
fn apply_service_proxy_with_snapshot(
    service_name: &str,
    settings: &SystemProxySettings,
) -> Result<(), String> {
    set_proxy_bypass_domains(service_name, &PROXY_BYPASS_DOMAINS)?;
    set_auto_proxy_discovery_state(service_name, false)?;
    set_auto_proxy_url_state(service_name, false)?;
    set_proxy_server(service_name, ProxyKind::Web, settings)?;
    set_proxy_state(service_name, ProxyKind::Web, true)?;
    set_proxy_server(service_name, ProxyKind::SecureWeb, settings)?;
    set_proxy_state(service_name, ProxyKind::SecureWeb, true)?;
    Ok(())
}

fn restore_service_proxy_settings(service: &MacosNetworkServiceSnapshot) -> Result<(), String> {
    set_proxy_bypass_domains(&service.service_name, &service.bypass_domains)?;
    restore_auto_proxy_url_settings(&service.service_name, &service.auto_proxy_url)?;
    set_auto_proxy_discovery_state(&service.service_name, service.auto_proxy_discovery_enabled)?;
    restore_protocol_proxy_settings(&service.service_name, ProxyKind::Web, &service.web_proxy)?;
    restore_protocol_proxy_settings(
        &service.service_name,
        ProxyKind::SecureWeb,
        &service.secure_web_proxy,
    )?;

    Ok(())
}

fn restore_protocol_proxy_settings(
    service_name: &str,
    kind: ProxyKind,
    snapshot: &MacosProxyProtocolSnapshot,
) -> Result<(), String> {
    if let (Some(server), Some(port)) = (snapshot.server.as_deref(), snapshot.port) {
        run_networksetup(
            kind.set_command(),
            &[service_name, server, &port.to_string()],
        )?;
    } else if snapshot.enabled {
        return Err(format!(
            "captured macOS proxy settings for {service_name} are missing the {} server or port",
            kind.label()
        ));
    }

    set_proxy_state(service_name, kind, snapshot.enabled)
}

fn list_network_services() -> Result<Vec<String>, String> {
    let output = run_networksetup("-listallnetworkservices", &[])?;
    let services = parse_network_services(&output);

    if services.is_empty() {
        return Err("no macOS network services were detected".to_string());
    }

    Ok(services)
}

fn get_proxy_snapshot(
    service_name: &str,
    kind: ProxyKind,
) -> Result<MacosProxyProtocolSnapshot, String> {
    let output = run_networksetup(kind.get_command(), &[service_name])?;

    parse_proxy_snapshot(&output).ok_or_else(|| {
        format!(
            "failed to parse {} proxy settings for macOS network service {service_name}",
            kind.label()
        )
    })
}

fn get_proxy_bypass_domains(service_name: &str) -> Result<Vec<String>, String> {
    let output = run_networksetup("-getproxybypassdomains", &[service_name])?;
    Ok(parse_proxy_bypass_domains(&output))
}

fn get_auto_proxy_discovery_state(service_name: &str) -> Result<bool, String> {
    let output = run_networksetup("-getproxyautodiscovery", &[service_name])?;

    parse_auto_proxy_discovery_state(&output).ok_or_else(|| {
        format!(
            "failed to parse auto proxy discovery state for macOS network service {service_name}"
        )
    })
}

fn get_auto_proxy_url_snapshot(service_name: &str) -> Result<MacosAutoProxyUrlSnapshot, String> {
    let output = run_networksetup("-getautoproxyurl", &[service_name])?;

    parse_auto_proxy_url_snapshot(&output).ok_or_else(|| {
        format!("failed to parse auto proxy URL settings for macOS network service {service_name}")
    })
}

fn set_proxy_server(
    service_name: &str,
    kind: ProxyKind,
    settings: &SystemProxySettings,
) -> Result<(), String> {
    let port = settings.port.to_string();
    run_networksetup(kind.set_command(), &[service_name, &settings.host, &port]).map(|_| ())
}

fn set_proxy_state(service_name: &str, kind: ProxyKind, enabled: bool) -> Result<(), String> {
    let state = if enabled { "on" } else { "off" };
    run_networksetup(kind.state_command(), &[service_name, state]).map(|_| ())
}

fn set_proxy_bypass_domains(service_name: &str, domains: &[impl AsRef<str>]) -> Result<(), String> {
    let args = build_setproxybypassdomains_args(service_name, domains);
    run_networksetup_with_owned_args("-setproxybypassdomains", args).map(|_| ())
}

/// Build the argv tail (excluding the `-setproxybypassdomains` command itself)
/// for `networksetup -setproxybypassdomains <service> <domain1> [domain2 ...]`.
///
/// macOS `networksetup` uses the literal sentinel `Empty` (capital E) as
/// `<domain1>` to CLEAR the bypass list — passing an empty string `""` does
/// NOT clear it. This is the documented convention (see `man networksetup` and
/// Apple/ss64 references) and is also what `networksetup -getproxybypassdomains`
/// round-trips back as "There aren't any bypass domains set on ...". Restoring
/// an empty captured list therefore MUST pass `Empty`, otherwise a stale bypass
/// entry would survive the restore.
fn build_setproxybypassdomains_args(
    service_name: &str,
    domains: &[impl AsRef<str>],
) -> Vec<String> {
    let mut args = vec![service_name.to_string()];
    if domains.is_empty() {
        args.push("Empty".to_string());
    } else {
        args.extend(domains.iter().map(|domain| domain.as_ref().to_string()));
    }
    args
}

fn set_auto_proxy_discovery_state(service_name: &str, enabled: bool) -> Result<(), String> {
    let state = if enabled { "on" } else { "off" };
    run_networksetup("-setproxyautodiscovery", &[service_name, state]).map(|_| ())
}

fn restore_auto_proxy_url_settings(
    service_name: &str,
    snapshot: &MacosAutoProxyUrlSnapshot,
) -> Result<(), String> {
    // Pure decision over the captured snapshot, kept separate so the restore
    // semantics can be unit-tested without spawning `networksetup`.
    let plan = auto_proxy_url_restore_plan(snapshot);

    if let Some(url) = plan.set_url {
        run_networksetup("-setautoproxyurl", &[service_name, &url])?;
    }
    // Always resync the enable state with the snapshot. `apply` disabled the
    // PAC (`set_auto_proxy_url_state(..., false)`), so if the snapshot had the
    // PAC enabled we MUST re-enable it here — previously the enabled+url branch
    // left the URL written but disabled, breaking corporate/PAC networks.
    set_auto_proxy_url_state(service_name, plan.enabled)?;
    Ok(())
}

/// Pure view of what `restore_auto_proxy_url_settings` should do for a given
/// captured PAC snapshot.
struct AutoProxyUrlRestorePlan {
    /// The PAC URL to write back, if the snapshot captured one.
    set_url: Option<String>,
    /// The enable state to apply after (re)writing the URL.
    enabled: bool,
}

fn auto_proxy_url_restore_plan(snapshot: &MacosAutoProxyUrlSnapshot) -> AutoProxyUrlRestorePlan {
    match &snapshot.url {
        Some(url) => AutoProxyUrlRestorePlan {
            set_url: Some(url.clone()),
            enabled: snapshot.enabled,
        },
        None => AutoProxyUrlRestorePlan {
            set_url: None,
            enabled: false,
        },
    }
}

fn set_auto_proxy_url_state(service_name: &str, enabled: bool) -> Result<(), String> {
    let state = if enabled { "on" } else { "off" };
    run_networksetup("-setautoproxystate", &[service_name, state]).map(|_| ())
}

fn run_networksetup(command: &str, args: &[&str]) -> Result<String, String> {
    let executable = resolve_networksetup_path();
    let output = Command::new(executable)
        .arg(command)
        .args(args)
        .output()
        .map_err(|error| format!("failed to start networksetup {command}: {error}"))?;

    if output.status.success() {
        return String::from_utf8(output.stdout)
            .map_err(|error| format!("networksetup {command} produced invalid UTF-8: {error}"));
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let details = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit status {}", output.status)
    };

    Err(format!("networksetup {command} failed: {details}"))
}

fn run_networksetup_with_owned_args(command: &str, args: Vec<String>) -> Result<String, String> {
    let borrowed = args.iter().map(String::as_str).collect::<Vec<_>>();
    run_networksetup(command, &borrowed)
}

fn resolve_networksetup_path() -> &'static str {
    if Path::new(NETWORKSETUP_PATH).exists() {
        NETWORKSETUP_PATH
    } else {
        "networksetup"
    }
}

fn parse_network_services(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.starts_with("An asterisk"))
        .filter(|line| !line.starts_with('*'))
        .map(ToOwned::to_owned)
        .collect()
}

fn parse_proxy_snapshot(output: &str) -> Option<MacosProxyProtocolSnapshot> {
    let mut enabled = None;
    let mut port = None;
    let mut server = None;

    for line in output.lines() {
        let trimmed = line.trim();

        if let Some(value) = trimmed.strip_prefix("Enabled:") {
            enabled = parse_yes_no(value.trim());
            continue;
        }

        if let Some(value) = trimmed.strip_prefix("Server:") {
            server = parse_optional_server(value.trim());
            continue;
        }

        if let Some(value) = trimmed.strip_prefix("Port:") {
            port = parse_optional_port(value.trim());
        }
    }

    Some(MacosProxyProtocolSnapshot {
        enabled: enabled?,
        port,
        server,
    })
}

fn parse_proxy_bypass_domains(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.starts_with("There aren't any bypass domains"))
        .map(ToOwned::to_owned)
        .collect()
}

fn parse_auto_proxy_discovery_state(output: &str) -> Option<bool> {
    for line in output.lines() {
        let trimmed = line.trim();

        if let Some(value) = trimmed.strip_prefix("Auto Proxy Discovery:") {
            return parse_on_off(value.trim());
        }

        if let Some(value) = trimmed.strip_prefix("Proxy Auto Discovery:") {
            return parse_on_off(value.trim());
        }
    }

    None
}

fn parse_auto_proxy_url_snapshot(output: &str) -> Option<MacosAutoProxyUrlSnapshot> {
    let mut enabled = None;
    let mut url = None;

    for line in output.lines() {
        let trimmed = line.trim();

        if let Some(value) = trimmed.strip_prefix("Enabled:") {
            enabled = parse_yes_no(value.trim());
            continue;
        }

        if let Some(value) = trimmed.strip_prefix("URL:") {
            let parsed = value.trim();
            if !parsed.is_empty() {
                url = Some(parsed.to_string());
            }
        }
    }

    Some(MacosAutoProxyUrlSnapshot {
        enabled: enabled?,
        url,
    })
}

fn parse_yes_no(value: &str) -> Option<bool> {
    match value {
        "Yes" => Some(true),
        "No" => Some(false),
        _ => None,
    }
}

fn parse_on_off(value: &str) -> Option<bool> {
    match value {
        "On" | "on" => Some(true),
        "Off" | "off" => Some(false),
        _ => None,
    }
}

fn parse_optional_server(value: &str) -> Option<String> {
    let trimmed = value.trim();

    if trimmed.is_empty() || trimmed == "(null)" {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_optional_port(value: &str) -> Option<u16> {
    let trimmed = value.trim();

    if trimmed.is_empty() {
        return None;
    }

    let Ok(parsed) = trimmed.parse::<u16>() else {
        return None;
    };

    if parsed == 0 {
        None
    } else {
        Some(parsed)
    }
}

#[derive(Copy, Clone)]
enum ProxyKind {
    Web,
    SecureWeb,
}

impl ProxyKind {
    fn get_command(self) -> &'static str {
        match self {
            Self::Web => "-getwebproxy",
            Self::SecureWeb => "-getsecurewebproxy",
        }
    }

    fn set_command(self) -> &'static str {
        match self {
            Self::Web => "-setwebproxy",
            Self::SecureWeb => "-setsecurewebproxy",
        }
    }

    fn state_command(self) -> &'static str {
        match self {
            Self::Web => "-setwebproxystate",
            Self::SecureWeb => "-setsecurewebproxystate",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::SecureWeb => "secure web",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        auto_proxy_url_restore_plan, build_setproxybypassdomains_args,
        parse_auto_proxy_discovery_state, parse_auto_proxy_url_snapshot, parse_network_services,
        parse_proxy_bypass_domains, parse_proxy_snapshot, MacosAutoProxyUrlSnapshot,
    };

    #[test]
    fn parses_enabled_proxy_snapshot() {
        let snapshot = parse_proxy_snapshot(
            "Enabled: Yes\nServer: 127.0.0.1\nPort: 8888\nAuthenticated Proxy Enabled: 0\n",
        )
        .expect("proxy snapshot should parse");

        assert!(snapshot.enabled);
        assert_eq!(snapshot.server.as_deref(), Some("127.0.0.1"));
        assert_eq!(snapshot.port, Some(8888));
    }

    #[test]
    fn parses_disabled_proxy_snapshot() {
        let snapshot = parse_proxy_snapshot(
            "Enabled: No\nServer: \nPort: 0\nAuthenticated Proxy Enabled: 0\n",
        )
        .expect("proxy snapshot should parse");

        assert!(!snapshot.enabled);
        assert_eq!(snapshot.server, None);
        assert_eq!(snapshot.port, None);
    }

    #[test]
    fn filters_disabled_network_services() {
        let services = parse_network_services(
            "An asterisk (*) denotes that a network service is disabled.\nWi-Fi\n*Thunderbolt Bridge\nUSB 10/100/1000 LAN\n",
        );

        assert_eq!(services, vec!["Wi-Fi", "USB 10/100/1000 LAN"]);
    }

    #[test]
    fn parses_auto_proxy_discovery_state() {
        assert_eq!(
            parse_auto_proxy_discovery_state("Auto Proxy Discovery: On\n"),
            Some(true)
        );
        assert_eq!(
            parse_auto_proxy_discovery_state("Proxy Auto Discovery: Off\n"),
            Some(false)
        );
    }

    #[test]
    fn parses_auto_proxy_url_snapshot() {
        let snapshot =
            parse_auto_proxy_url_snapshot("URL: http://proxy.example/pac\nEnabled: Yes\n")
                .expect("auto proxy URL snapshot should parse");

        assert!(snapshot.enabled);
        assert_eq!(snapshot.url.as_deref(), Some("http://proxy.example/pac"));
    }

    #[test]
    fn parses_empty_bypass_domains() {
        let domains = parse_proxy_bypass_domains("There aren't any bypass domains set on Wi-Fi.\n");

        assert!(domains.is_empty());
    }

    #[test]
    fn parses_bypass_domains() {
        let domains = parse_proxy_bypass_domains("localhost\n127.0.0.1\n::1\n");

        assert_eq!(domains, vec!["localhost", "127.0.0.1", "::1"]);
    }

    // `networksetup -setproxybypassdomains <service> Empty` is the documented
    // macOS convention to CLEAR the bypass list. Restoring a captured empty
    // list must therefore emit the `Empty` sentinel — NOT an empty string —
    // otherwise stale bypass entries survive the restore.
    #[test]
    fn bypass_domains_args_use_empty_sentinel_for_empty_list() {
        let args = build_setproxybypassdomains_args("Wi-Fi", &[] as &[&str]);
        assert_eq!(args, vec!["Wi-Fi".to_string(), "Empty".to_string()]);
    }

    #[test]
    fn bypass_domains_args_pass_through_non_empty_list() {
        let domains = vec!["localhost", "127.0.0.1", "::1"];
        let args = build_setproxybypassdomains_args("Wi-Fi", &domains);
        assert_eq!(
            args,
            vec![
                "Wi-Fi".to_string(),
                "localhost".to_string(),
                "127.0.0.1".to_string(),
                "::1".to_string(),
            ]
        );
    }

    // H3: a captured PAC that was ENABLED with a URL must be restored as
    // enabled. Previously the enabled+url branch wrote the URL but left the PAC
    // disabled, breaking corporate/PAC networks after an enable→disable cycle.
    #[test]
    fn auto_proxy_url_restore_re_enables_when_snapshot_was_enabled() {
        let snapshot = MacosAutoProxyUrlSnapshot {
            enabled: true,
            url: Some("http://proxy.example/pac".to_string()),
        };
        let plan = auto_proxy_url_restore_plan(&snapshot);
        assert_eq!(plan.set_url.as_deref(), Some("http://proxy.example/pac"));
        assert!(plan.enabled, "PAC must be re-enabled on restore");
    }

    #[test]
    fn auto_proxy_url_restore_keeps_disabled_when_snapshot_was_disabled() {
        let snapshot = MacosAutoProxyUrlSnapshot {
            enabled: false,
            url: Some("http://proxy.example/pac".to_string()),
        };
        let plan = auto_proxy_url_restore_plan(&snapshot);
        assert_eq!(plan.set_url.as_deref(), Some("http://proxy.example/pac"));
        assert!(!plan.enabled);
    }

    #[test]
    fn auto_proxy_url_restore_disables_when_no_url_captured() {
        let snapshot = MacosAutoProxyUrlSnapshot {
            enabled: true,
            url: None,
        };
        let plan = auto_proxy_url_restore_plan(&snapshot);
        assert!(plan.set_url.is_none());
        assert!(!plan.enabled);
    }
}
