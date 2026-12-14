//! Per-host SSL proxying policy.
//!
//! TLS interception is only useful when the client trusts our certificate.
//! Apps that pin a certificate reject it by design, and because a rejected
//! handshake kills the connection, intercepting them does not merely fail to
//! decrypt — it breaks the app outright.
//!
//! This module decides, per host, whether a CONNECT tunnel is decrypted or
//! relayed blind. It mirrors Charles' "SSL Proxying Settings": an include list
//! that scopes interception and an exclude list that always wins.
//!
//! Beyond the two lists, each entry carries its own enable switch and each
//! list has a master switch, so a user can keep patterns around but toggle
//! them without deleting and re-adding. The include list only takes effect
//! when its master switch is on (allowlist mode); otherwise everything not
//! excluded is decrypted.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::host_pattern::matches_any;
use crate::ssl_proxying_defaults::default_ssl_proxying_exclusions;

/// A resolved SSL proxying policy, consulted once per CONNECT.
#[derive(Debug, Clone)]
pub struct SslProxyingConfig {
    /// Master switch for the include list. When on, only hosts matching an
    /// enabled include pattern are decrypted.
    pub include_enabled: bool,
    /// Master switch for the exclude list. When on, excluded hosts are relayed
    /// blind regardless of anything else.
    pub exclude_enabled: bool,
    /// Enabled include patterns. Empty when `include_enabled` is off or when
    /// no enabled entries exist.
    pub include: Arc<[String]>,
    /// Enabled exclude patterns. Empty when `exclude_enabled` is off or when
    /// no enabled entries exist.
    pub exclude: Arc<[String]>,
}

/// Why a host is (or is not) decrypted. Exposed so the CONNECT path can tell
/// an Include allowlist miss apart from a deliberate exclusion: only the former
/// belongs in the Sessions "Encrypted" group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SslProxyingDecision {
    /// The host is decrypted.
    Intercept,
    /// An enabled Exclude rule matched; Exclude wins over Include.
    Excluded,
    /// The Include master switch is on and no enabled Include rule matched.
    IncludeMiss,
}

impl Default for SslProxyingConfig {
    /// Mirrors [`SslProxyingSettings::default`] so "unconfigured" means the
    /// same thing at every layer — most importantly the built-in exclusions
    /// for known-pinning hosts. A derived empty/empty default would silently
    /// intercept those and break the apps this policy exists to protect.
    fn default() -> Self {
        SslProxyingSettings::default().to_runtime_config()
    }
}

impl SslProxyingConfig {
    /// Classify `host` against the same precedence rules used by
    /// [`Self::should_intercept`].
    pub fn decision(&self, host: &str) -> SslProxyingDecision {
        // Exclude wins: it is the escape hatch users reach for when an app
        // breaks, and it must not be defeated by a broad include pattern.
        if self.exclude_enabled && matches_any(&self.exclude, host) {
            return SslProxyingDecision::Excluded;
        }
        // Include only restricts once its master switch is on; otherwise the
        // default posture (decrypt everything not excluded) applies.
        if self.include_enabled && !matches_any(&self.include, host) {
            return SslProxyingDecision::IncludeMiss;
        }
        SslProxyingDecision::Intercept
    }

    /// Whether `host` should be MITM'd. A `false` verdict sends the connection
    /// down the blind-relay path, which keeps the app working at the cost of
    /// not seeing its plaintext.
    pub fn should_intercept(&self, host: &str) -> bool {
        self.decision(host) == SslProxyingDecision::Intercept
    }
}

/// A single SSL proxying rule: a host pattern plus an enable switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SslProxyEntry {
    pub pattern: String,
    pub enabled: bool,
}

/// Persisted / IPC form of the SSL proxying settings.
///
/// Distinct from [`SslProxyingConfig`] for the same reason the upstream proxy
/// splits its two types: this is the serializable shape the DB column and the
/// frontend exchange, while the config is the runtime value the server holds.
///
/// `Deserialize` is implemented by hand to migrate the legacy shape (plain
/// `string[]` lists) into the entry form, so a workspace saved before the
/// per-entry switches existed keeps behaving the same after the upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SslProxyingSettings {
    /// Master switch for the include list; off means "decrypt everything not
    /// excluded", preserving the pre-switch behavior of empty include lists.
    pub include_enabled: bool,
    /// Master switch for the exclude list; defaults on because the list is the
    /// escape hatch for pinning clients.
    pub exclude_enabled: bool,
    /// Rules deciding which hosts get decrypted in allowlist mode.
    pub include: Vec<SslProxyEntry>,
    /// Rules for hosts that are never decrypted.
    pub exclude: Vec<SslProxyEntry>,
}

impl Default for SslProxyingSettings {
    fn default() -> Self {
        Self {
            include_enabled: false,
            exclude_enabled: true,
            include: Vec::new(),
            exclude: default_exclude_entries(),
        }
    }
}

fn default_exclude_enabled() -> bool {
    true
}

fn default_exclude_entries() -> Vec<SslProxyEntry> {
    default_ssl_proxying_exclusions()
        .iter()
        .cloned()
        .map(|pattern| SslProxyEntry {
            pattern,
            enabled: true,
        })
        .collect()
}

impl<'de> Deserialize<'de> for SslProxyingSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct New {
            // Every field defaults so a persisted payload missing some fields
            // (e.g. written by an older/newer build with a different field
            // set) still partially parses instead of failing wholesale. The
            // defaults deliberately preserve the safe posture: the exclude
            // list stays enabled and missing exclusions fall back to the
            // bundled recommendations rather than silently disabling them.
            #[serde(default)]
            include_enabled: bool,
            #[serde(default = "default_exclude_enabled")]
            exclude_enabled: bool,
            #[serde(default)]
            include: Vec<SslProxyEntry>,
            #[serde(default = "default_exclude_entries")]
            exclude: Vec<SslProxyEntry>,
        }

        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Legacy {
            #[serde(default)]
            include: Vec<String>,
            #[serde(default)]
            exclude: Vec<String>,
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            New(New),
            Legacy(Legacy),
        }

        match Repr::deserialize(deserializer)? {
            Repr::New(settings) => Ok(Self {
                include_enabled: settings.include_enabled,
                exclude_enabled: settings.exclude_enabled,
                include: settings.include,
                exclude: settings.exclude,
            }),
            Repr::Legacy(settings) => Ok(Self {
                // A legacy include list that is non-empty was an allowlist.
                include_enabled: !settings.include.is_empty(),
                // The legacy exclude list was always in effect.
                exclude_enabled: true,
                include: settings
                    .include
                    .into_iter()
                    .map(|pattern| SslProxyEntry {
                        pattern,
                        enabled: true,
                    })
                    .collect(),
                exclude: settings
                    .exclude
                    .into_iter()
                    .map(|pattern| SslProxyEntry {
                        pattern,
                        enabled: true,
                    })
                    .collect(),
            }),
        }
    }
}

impl SslProxyingSettings {
    /// Convert to the runtime policy, keeping only enabled, non-blank entries
    /// (a text input may have produced blank lines).
    pub fn to_runtime_config(&self) -> SslProxyingConfig {
        SslProxyingConfig {
            include_enabled: self.include_enabled,
            exclude_enabled: self.exclude_enabled,
            include: enabled_patterns(&self.include),
            exclude: enabled_patterns(&self.exclude),
        }
    }
}

fn enabled_patterns(entries: &[SslProxyEntry]) -> Arc<[String]> {
    Arc::from(
        entries
            .iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.pattern.trim().to_string())
            .filter(|pattern| !pattern.is_empty())
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // The legacy shape (plain string lists) must still deserialize and migrate
    // to the entry form, unaffected by the new field defaults.
    #[test]
    fn legacy_string_list_shape_still_deserializes() {
        let settings: SslProxyingSettings =
            serde_json::from_str(r#"{"include":["*.example.com"],"exclude":["pinned.example"]}"#)
                .expect("legacy shape must parse");

        assert!(settings.include_enabled);
        assert!(settings.exclude_enabled);
        assert_eq!(settings.include.len(), 1);
        assert_eq!(settings.include[0].pattern, "*.example.com");
        assert!(settings.include[0].enabled);
        assert_eq!(settings.exclude.len(), 1);
        assert_eq!(settings.exclude[0].pattern, "pinned.example");
        assert!(settings.exclude[0].enabled);
    }

    // Partial new-shape payloads must still parse, but missing fields must not
    // fail open and disarm the exclude list.
    #[test]
    fn new_shape_with_missing_fields_uses_safe_defaults() {
        let settings: SslProxyingSettings = serde_json::from_str(r#"{"includeEnabled":true}"#)
            .expect("partial new shape must parse");

        assert!(settings.include_enabled);
        assert!(settings.exclude_enabled);
        assert!(settings.include.is_empty());
        assert_eq!(
            settings.exclude.len(),
            default_ssl_proxying_exclusions().len()
        );

        let policy = settings.to_runtime_config();
        assert!(!policy.should_intercept("api22-normal-c-alisg.tiktokv.com"));
    }

    #[test]
    fn new_shape_missing_lists_keeps_flags_and_safe_exclude_entries() {
        let settings: SslProxyingSettings =
            serde_json::from_str(r#"{"includeEnabled":true,"excludeEnabled":false}"#)
                .expect("partial new shape must parse");

        assert!(settings.include_enabled);
        assert!(!settings.exclude_enabled);
        assert!(settings.include.is_empty());
        assert_eq!(
            settings.exclude.len(),
            default_ssl_proxying_exclusions().len()
        );
    }

    #[test]
    fn new_shape_with_explicit_empty_exclude_stays_empty() {
        let settings: SslProxyingSettings =
            serde_json::from_str(r#"{"excludeEnabled":true,"exclude":[]}"#)
                .expect("explicit empty exclude must parse");

        assert!(settings.exclude_enabled);
        assert!(settings.exclude.is_empty());
    }

    // The full new shape still round-trips unchanged.
    #[test]
    fn full_new_shape_round_trips() {
        let settings = SslProxyingSettings::default();
        let text = serde_json::to_string(&settings).expect("serialize");
        let parsed: SslProxyingSettings = serde_json::from_str(&text).expect("parse");
        assert_eq!(parsed, settings);
    }

    #[test]
    fn decision_distinguishes_include_miss_from_exclusion() {
        let settings = SslProxyingSettings {
            include_enabled: true,
            include: vec![SslProxyEntry {
                pattern: "*.example.com".to_string(),
                enabled: true,
            }],
            exclude: vec![SslProxyEntry {
                pattern: "pinned.example.com".to_string(),
                enabled: true,
            }],
            ..SslProxyingSettings::default()
        };
        let config = settings.to_runtime_config();

        assert_eq!(
            config.decision("api.example.com"),
            SslProxyingDecision::Intercept
        );
        assert_eq!(
            config.decision("pinned.example.com"),
            SslProxyingDecision::Excluded,
            "exclude must win over include"
        );
        assert_eq!(
            config.decision("graph.facebook.com"),
            SslProxyingDecision::IncludeMiss
        );
    }

    #[test]
    fn empty_enabled_include_list_is_a_miss_but_disabled_include_is_not() {
        let disabled_entry = || SslProxyEntry {
            pattern: "*.example.com".to_string(),
            enabled: false,
        };
        let active = SslProxyingSettings {
            include_enabled: true,
            include: vec![disabled_entry()],
            ..SslProxyingSettings::default()
        };
        assert_eq!(
            active.to_runtime_config().decision("api.example.com"),
            SslProxyingDecision::IncludeMiss,
            "disabled entries must not count as a match"
        );

        let inactive = SslProxyingSettings {
            include_enabled: false,
            include: vec![disabled_entry()],
            ..SslProxyingSettings::default()
        };
        assert_eq!(
            inactive.to_runtime_config().decision("api.example.com"),
            SslProxyingDecision::Intercept
        );
    }
}
