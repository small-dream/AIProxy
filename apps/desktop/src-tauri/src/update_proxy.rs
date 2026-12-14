//! System-proxy discovery for in-app updates.
//!
//! `tauri-plugin-updater` builds its own `reqwest` client, and `reqwest` only
//! honours the `HTTP(S)_PROXY` environment variables. On Windows and macOS it
//! therefore ignores the explicit system proxy that browsers (and WinHTTP /
//! CFNetwork clients) use. Behind a local VPN client that also sets the Windows
//! system proxy — the usual "Clash on 127.0.0.1:7897" setup in mainland China —
//! an in-app update download connects to GitHub directly, crawls at tens of
//! kilobytes per second while the same URL in a browser finishes quickly, and
//! the user sees a "very slow update download".
//!
//! The plugin accepts a proxy URL (`check({ proxy })`), so we detect the
//! explicit system proxy here and hand it to the updater.

use url::Url;

/// Proxy URL (`http://host:port`) to use for update checks and downloads.
///
/// `own_port` is AIProxy's own listener port. It is never returned: the
/// updater's rustls client trusts WebPKI roots only, so when SSL proxying is
/// enabled AIProxy's dynamically issued certificate would fail verification —
/// and even without interception the request would be pointless recursion.
pub fn updater_proxy(own_port: u16) -> Option<String> {
    let proxy = detect_system_proxy()?;

    if is_aiproxy_listener(&proxy, own_port) {
        tracing::info!(
            component = "desktop.update_proxy",
            event = "system_proxy_is_aiproxy",
            port = own_port,
            "system proxy points at AIProxy's own listener; update requests stay direct"
        );
        return None;
    }

    tracing::debug!(
        component = "desktop.update_proxy",
        event = "updater_proxy_selected",
        proxy = %redact_proxy_url(&proxy),
        "updater_proxy_selected"
    );
    Some(proxy)
}

#[cfg(target_os = "windows")]
fn detect_system_proxy() -> Option<String> {
    use winreg::{
        enums::{HKEY_CURRENT_USER, KEY_READ},
        RegKey,
    };

    const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(INTERNET_SETTINGS, KEY_READ)
        .ok()?;
    // A per-connection PAC script (`AutoConfigURL`) cannot be evaluated here;
    // only the explicit proxy server is usable by the updater.
    let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    if enabled == 0 {
        return None;
    }
    let server: String = key.get_value("ProxyServer").ok()?;
    parse_windows_proxy_server(&server)
}

#[cfg(target_os = "macos")]
fn detect_system_proxy() -> Option<String> {
    let output = std::process::Command::new("/usr/sbin/scutil")
        .arg("--proxy")
        .output()
        .ok()?;
    if !output.status.success() {
        tracing::debug!(
            component = "desktop.update_proxy",
            event = "scutil_proxy_query_failed",
            status = %output.status,
            "failed to query the macOS system proxy"
        );
        return None;
    }
    parse_macos_scutil_proxy(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect_system_proxy() -> Option<String> {
    // Desktop Linux has no single proxy registry; the environment variables are
    // the portable contract curl/wget-based tooling already follows.
    for name in [
        "https_proxy",
        "HTTPS_PROXY",
        "http_proxy",
        "HTTP_PROXY",
        "all_proxy",
        "ALL_PROXY",
    ] {
        let Ok(value) = std::env::var(name) else {
            continue;
        };
        if let Some(proxy) = normalize_proxy_url(&value, "http") {
            return Some(proxy);
        }
    }
    None
}

/// Windows stores either a bare endpoint or a per-scheme list, e.g.
/// `127.0.0.1:7897` or `http=127.0.0.1:7897;https=127.0.0.1:7897`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if !raw.contains('=') {
        return normalize_proxy_url(raw, "http");
    }

    let mut https = None;
    let mut http = None;
    for segment in raw
        .split(';')
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        let Some((scheme, value)) = segment.split_once('=') else {
            continue;
        };
        match scheme.trim().to_ascii_lowercase().as_str() {
            // Both entries accept CONNECT for the updater's HTTPS traffic;
            // prefer `https=` because it describes the browser's HTTPS route.
            "https" => https = normalize_proxy_url(value, "http"),
            "http" => http = normalize_proxy_url(value, "http"),
            // `socks=` / `ftp=` cannot be used: the updater's reqwest build has
            // no SOCKS transport, and shipping a URL it would reject is worse
            // than connecting directly.
            _ => {}
        }
    }
    https.or(http)
}

/// Parses `scutil --proxy` output:
///
/// ```text
/// <dictionary> {
///   HTTPEnable : 1
///   HTTPPort : 7890
///   HTTPProxy : 127.0.0.1
///   HTTPSEnable : 1
///   HTTPSPort : 7890
///   HTTPSProxy : 127.0.0.1
/// }
/// ```
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_macos_scutil_proxy(output: &str) -> Option<String> {
    let mut values = std::collections::HashMap::new();
    for line in output.lines() {
        // `scutil` prints `Key : Value`; split on the full separator so IPv6
        // proxy addresses (which contain colons) stay intact.
        let Some((key, value)) = line.split_once(" : ") else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() || value.is_empty() || key.starts_with('<') || value.starts_with('<') {
            continue;
        }
        values.insert(key, value);
    }

    for (enable_key, host_key, port_key) in [
        ("HTTPSEnable", "HTTPSProxy", "HTTPSPort"),
        ("HTTPEnable", "HTTPProxy", "HTTPPort"),
    ] {
        if values.get(enable_key).copied() != Some("1") {
            continue;
        }
        let Some(host) = values.get(host_key) else {
            continue;
        };
        let port = values.get(port_key).copied().unwrap_or("80");
        // `scutil` prints IPv6 literals without brackets; restore them so the
        // resulting URL parses.
        let host_for_url = if host.contains(':') {
            format!("[{host}]")
        } else {
            (*host).to_string()
        };
        let candidate = format!("http://{host_for_url}:{port}");
        if let Some(proxy) = normalize_proxy_url(&candidate, "http") {
            return Some(proxy);
        }
    }
    None
}

/// Normalises a proxy endpoint to `scheme://host:port`, rejecting anything the
/// updater's HTTP client cannot speak (`socks5://`, PAC files, garbage).
fn normalize_proxy_url(raw: &str, default_scheme: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let candidate = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("{default_scheme}://{raw}")
    };
    let parsed = Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some(candidate)
}

fn is_aiproxy_listener(proxy: &str, own_port: u16) -> bool {
    let Ok(url) = Url::parse(proxy) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1";
    loopback && url.port_or_known_default() == Some(own_port)
}

/// Proxy URLs may carry credentials; never write those to the log.
fn redact_proxy_url(raw: &str) -> String {
    let Some((scheme, rest)) = raw.split_once("://") else {
        return raw.to_string();
    };
    let Some((_userinfo, host)) = rest.rsplit_once('@') else {
        return raw.to_string();
    };
    format!("{scheme}://***:***@{host}")
}

#[cfg(test)]
mod tests {
    use super::{
        is_aiproxy_listener, normalize_proxy_url, parse_macos_scutil_proxy,
        parse_windows_proxy_server, redact_proxy_url,
    };

    #[test]
    fn windows_proxy_server_accepts_a_bare_endpoint() {
        assert_eq!(
            parse_windows_proxy_server(" 127.0.0.1:7897 ").as_deref(),
            Some("http://127.0.0.1:7897")
        );
    }

    #[test]
    fn windows_proxy_server_prefers_the_https_entry() {
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7897").as_deref(),
            Some("http://127.0.0.1:7897")
        );
    }

    #[test]
    fn windows_proxy_server_falls_back_to_http() {
        assert_eq!(
            parse_windows_proxy_server("http=10.0.0.2:3128;ftp=10.0.0.2:21").as_deref(),
            Some("http://10.0.0.2:3128")
        );
    }

    #[test]
    fn windows_proxy_server_ignores_socks_and_empty_values() {
        assert_eq!(parse_windows_proxy_server("socks=127.0.0.1:1080"), None);
        assert_eq!(parse_windows_proxy_server("  "), None);
        assert_eq!(parse_windows_proxy_server("http=;https="), None);
    }

    #[test]
    fn normalisation_keeps_an_explicit_scheme() {
        assert_eq!(
            normalize_proxy_url("http://proxy.example.com:8080", "http").as_deref(),
            Some("http://proxy.example.com:8080")
        );
        assert_eq!(
            normalize_proxy_url("https://proxy.example.com:8443", "http").as_deref(),
            Some("https://proxy.example.com:8443")
        );
    }

    #[test]
    fn normalisation_rejects_non_http_proxies() {
        assert_eq!(normalize_proxy_url("socks5://127.0.0.1:1080", "http"), None);
        assert_eq!(normalize_proxy_url("", "http"), None);
    }

    #[test]
    fn macos_scutil_output_prefers_https() {
        let output = r#"<dictionary> {
  ExceptionsList : <array> {
    0 : *.local
  }
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7897
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSPort : 7890
  SOCKSProxy : 127.0.0.1
}"#;
        assert_eq!(
            parse_macos_scutil_proxy(output).as_deref(),
            Some("http://127.0.0.1:7897")
        );
    }

    #[test]
    fn macos_scutil_output_respects_the_enable_flags() {
        let disabled = "HTTPEnable : 0\nHTTPProxy : 127.0.0.1\nHTTPPort : 7890\n";
        assert_eq!(parse_macos_scutil_proxy(disabled), None);

        let http_only = "HTTPEnable : 1\nHTTPProxy : proxy.local\nHTTPPort : 3128\n";
        assert_eq!(
            parse_macos_scutil_proxy(http_only).as_deref(),
            Some("http://proxy.local:3128")
        );
    }

    #[test]
    fn macos_scutil_output_without_a_proxy_returns_none() {
        let output =
            "ProxyAutoConfigEnable : 1\nProxyAutoConfigURLString : http://pac.local/proxy.pac\n";
        assert_eq!(parse_macos_scutil_proxy(output), None);
    }

    #[test]
    fn macos_scutil_output_keeps_ipv6_proxy_addresses_intact() {
        let output = "HTTPSEnable : 1\nHTTPSProxy : ::1\nHTTPSPort : 7890\n";
        assert_eq!(
            parse_macos_scutil_proxy(output).as_deref(),
            Some("http://[::1]:7890")
        );
    }

    #[test]
    fn aiproxy_listener_detection_matches_loopback_and_port() {
        assert!(is_aiproxy_listener("http://127.0.0.1:8888", 8888));
        assert!(is_aiproxy_listener("http://localhost:8888", 8888));
        assert!(is_aiproxy_listener("http://[::1]:8888", 8888));
        assert!(!is_aiproxy_listener("http://127.0.0.1:7897", 8888));
        assert!(!is_aiproxy_listener("http://10.0.0.2:8888", 8888));
    }

    #[test]
    fn proxy_credentials_are_redacted_for_logs() {
        assert_eq!(
            redact_proxy_url("http://user:secret@127.0.0.1:7897"),
            "http://***:***@127.0.0.1:7897"
        );
        assert_eq!(
            redact_proxy_url("http://127.0.0.1:7897"),
            "http://127.0.0.1:7897"
        );
    }
}
