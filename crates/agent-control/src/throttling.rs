use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThrottleStatusParams {
    /// Workspace ID. Omit to inspect the active workspace.
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetThrottleProfileParams {
    /// Workspace ID returned by get_throttle_status.
    pub workspace_id: String,
    /// Enable or switch the workspace-wide profile when true. Disable it when false.
    pub enabled: bool,
    /// Built-in preset or saved profile ID from get_throttle_status. Required when enabled is true.
    pub profile_id: Option<String>,
}

impl SetThrottleProfileParams {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.enabled != self.profile_id.is_some() {
            return Err(
                "profileId is required when enabled is true and must be omitted when false.",
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetThrottleEndpointParams {
    /// Workspace ID returned by get_throttle_status.
    pub workspace_id: String,
    /// Absolute HTTP(S) URL with exact scheme, host, port and path. Omit query and fragment.
    #[schemars(length(max = 1024))]
    pub url: String,
    /// Optional HTTP method. Omit to match all methods. Use the same value to disable the rule.
    #[schemars(length(min = 1, max = 32))]
    pub method: Option<String>,
    /// Enable or update this endpoint rule when true. Disable it when false.
    pub enabled: bool,
    /// Required when enabled is true. Matching requests use these values instead of the workspace profile.
    pub settings: Option<ThrottleEndpointSettings>,
}

impl SetThrottleEndpointParams {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.url.len() > 1024
            || !(self.url.starts_with("http://") || self.url.starts_with("https://"))
            || self.url.contains(['?', '#', '*', '\\', '@'])
            || self
                .url
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("url must be an absolute HTTP(S) URL without credentials, wildcards, or a query or fragment.");
        }
        if self.method.as_deref().is_some_and(|method| {
            method.is_empty()
                || method.len() > 32
                || !method
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        }) {
            return Err("method must be a valid HTTP method of 1-32 characters.");
        }
        if self.enabled != self.settings.is_some() {
            return Err(
                "settings is required when enabled is true and must be omitted when false.",
            );
        }
        if let Some(settings) = &self.settings {
            if settings.latency_ms > 2000 {
                return Err("latencyMs must be between 0 and 2000.");
            }
            if !settings.packet_loss_percent.is_finite()
                || !(0.0..=100.0).contains(&settings.packet_loss_percent)
            {
                return Err("packetLossPercent must be between 0 and 100.");
            }
            if !(1..=3600).contains(&settings.ttl_seconds) {
                return Err("ttlSeconds must be between 1 and 3600.");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThrottleEndpointSettings {
    /// Fixed latency in milliseconds per request/response stage (0-2000).
    #[schemars(range(min = 0, max = 2000))]
    pub latency_ms: u32,
    /// Upload bandwidth in kbps. Zero leaves upload bandwidth unlimited.
    pub upload_kbps: u32,
    /// Download bandwidth in kbps. Zero leaves download bandwidth unlimited.
    pub download_kbps: u32,
    /// Chance of dropping a request/response at each stage, in percent (0-100).
    #[schemars(range(min = 0, max = 100))]
    pub packet_loss_percent: f32,
    /// Lifetime in seconds (1-3600). Defaults to 900.
    #[serde(default = "default_ttl_seconds")]
    #[schemars(range(min = 1, max = 3600))]
    pub ttl_seconds: u64,
}

fn default_ttl_seconds() -> u64 {
    900
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn enable_endpoint() -> SetThrottleEndpointParams {
        serde_json::from_value(json!({
            "workspaceId": "default",
            "enabled": true,
            "url": "https://api.example.com/v1/items",
            "method": "GET",
            "settings": { "latencyMs": 300, "uploadKbps": 320, "downloadKbps": 768, "packetLossPercent": 100 }
        })).unwrap()
    }

    #[test]
    fn enabling_endpoint_defaults_to_fifteen_minutes() {
        let params = enable_endpoint();

        assert_eq!(params.validate(), Ok(()));
        assert_eq!(params.settings.unwrap().ttl_seconds, 900);
    }

    #[test]
    fn endpoint_rejects_wildcards_and_query_values() {
        for url in [
            "https://*.example.com/v1/items",
            "https://api.example.com/v1/items?page=1",
        ] {
            let params = SetThrottleEndpointParams {
                url: url.into(),
                ..enable_endpoint()
            };

            assert!(params.validate().is_err());
        }
    }

    #[test]
    fn endpoint_rejects_out_of_range_packet_loss() {
        let mut params = enable_endpoint();
        params.settings.as_mut().unwrap().packet_loss_percent = 100.01;

        assert!(params.validate().is_err());
    }
}
