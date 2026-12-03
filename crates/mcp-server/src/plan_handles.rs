//! Short-lived, in-memory plan handles returned by `validate_automation_plan`.
//!
//! A validated automation plan can be large (assets included). The caller
//! applies it by the opaque handle returned during validation.
//! Handles never touch the database or audit log, and the whole cache is
//! released when the sidecar exits.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use aiproxy_agent_control::AutomationPlan;
use chrono::{DateTime, SecondsFormat, Utc};

use crate::protocol::ToolError;

pub const PLAN_HANDLE_TTL: Duration = Duration::from_secs(10 * 60);
pub const MAX_PLAN_HANDLES: usize = 32;
pub const MAX_PLAN_CACHE_BYTES: usize = 16 * 1024 * 1024;

struct CachedPlan {
    id: String,
    plan: AutomationPlan,
    plan_hash: String,
    scope_hash: String,
    client_name: String,
    client_version: String,
    expires_at: Instant,
    bytes: usize,
}

#[derive(Default)]
struct Inner {
    entries: VecDeque<CachedPlan>,
    total_bytes: usize,
}

/// One plan recovered from a handle, already checked against the caller identity.
#[derive(Debug)]
pub struct ResolvedPlan {
    pub plan: AutomationPlan,
    pub plan_hash: String,
    pub scope_hash: String,
}

#[derive(Default)]
pub struct PlanHandleCache {
    inner: Mutex<Inner>,
}

impl PlanHandleCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Cache a validated plan and return its opaque handle and expiry.
    pub fn insert(
        &self,
        plan: AutomationPlan,
        plan_hash: String,
        scope_hash: String,
        client_name: &str,
        client_version: &str,
    ) -> (String, String) {
        let now = Instant::now();
        let expires = now + PLAN_HANDLE_TTL;
        let id = format!("ph_{}", uuid::Uuid::new_v4().simple());
        let bytes = serde_json::to_vec(&plan)
            .map(|value| value.len())
            .unwrap_or(0);
        // A plan larger than the whole cache budget is still retained alone:
        // shrinking it is impossible here, and dropping it silently would break
        // the documented validate/apply round trip.
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.prune(now);
        inner.entries.push_back(CachedPlan {
            id: id.clone(),
            plan,
            plan_hash,
            scope_hash,
            client_name: client_name.to_string(),
            client_version: client_version.to_string(),
            expires_at: expires,
            bytes,
        });
        inner.total_bytes = inner.total_bytes.saturating_add(bytes);
        inner.enforce_limits();
        (id, render_time(expires))
    }

    /// Look up a handle for this exact client. The cached hashes are the
    /// validation snapshot; the caller never re-supplies them.
    pub fn resolve(
        &self,
        id: &str,
        client_name: &str,
        client_version: &str,
    ) -> Result<ResolvedPlan, ToolError> {
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.prune(now);
        let Some(index) = inner.entries.iter().position(|entry| entry.id == id) else {
            return Err(handle_expired());
        };
        let entry = &inner.entries[index];
        if entry.client_name != client_name || entry.client_version != client_version {
            // A handle is bound to the client that validated it. Do not reveal
            // whether it exists for a different client.
            return Err(handle_expired());
        }
        Ok(ResolvedPlan {
            plan: entry.plan.clone(),
            plan_hash: entry.plan_hash.clone(),
            scope_hash: entry.scope_hash.clone(),
        })
    }
}

impl Inner {
    fn prune(&mut self, now: Instant) {
        let mut removed_bytes = 0;
        self.entries.retain(|entry| {
            if entry.expires_at > now {
                true
            } else {
                removed_bytes += entry.bytes;
                false
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
    }

    fn enforce_limits(&mut self) {
        // Expired entries were already pruned. Evict in insertion order, which
        // is the documented oldest-cached-first policy.
        while self.entries.len() > MAX_PLAN_HANDLES {
            if let Some(entry) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
            }
        }
        while self.total_bytes > MAX_PLAN_CACHE_BYTES && self.entries.len() > 1 {
            if let Some(entry) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(entry.bytes);
            }
        }
    }
}

fn handle_expired() -> ToolError {
    ToolError::new(
        "PLAN_HANDLE_EXPIRED",
        "This planId is no longer available. Run validate_automation_plan with the original plan and idempotencyKey.",
    )
}

fn render_time(instant: Instant) -> String {
    let now = Instant::now();
    let remaining = instant.saturating_duration_since(now);
    let deadline: DateTime<Utc> =
        Utc::now() + chrono::Duration::from_std(remaining).unwrap_or_default();
    deadline.to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aiproxy_agent_control::AutomationPlan;

    fn plan(idempotency_key: &str) -> AutomationPlan {
        AutomationPlan {
            scope: "workspace".to_string(),
            workspace_id: Some("ws-1".to_string()),
            lifecycle: "persistent".to_string(),
            ttl_seconds: None,
            idempotency_key: idempotency_key.to_string(),
            ..AutomationPlan::default()
        }
    }

    #[test]
    fn a_validated_plan_is_recovered_for_the_same_client() {
        let cache = PlanHandleCache::new();
        let (id, expires_at) = cache.insert(
            plan("key-000000000001"),
            "ph".to_string(),
            "sh".to_string(),
            "client",
            "1.0",
        );
        assert!(expires_at.ends_with('Z'));
        let resolved = cache
            .resolve(&id, "client", "1.0")
            .expect("handle resolves");
        assert_eq!(resolved.plan.idempotency_key, "key-000000000001");
    }

    #[test]
    fn handles_are_bound_to_the_client_and_return_the_cached_hashes() {
        let cache = PlanHandleCache::new();
        let (id, _) = cache.insert(
            plan("key-000000000002"),
            "ph".to_string(),
            "sh".to_string(),
            "client",
            "1.0",
        );
        assert_eq!(
            cache.resolve(&id, "other", "1.0").unwrap_err().code,
            "PLAN_HANDLE_EXPIRED"
        );
        let resolved = cache.resolve(&id, "client", "1.0").unwrap();
        assert_eq!(resolved.plan_hash, "ph");
        assert_eq!(resolved.scope_hash, "sh");
    }

    #[test]
    fn unknown_handles_report_the_same_expired_error() {
        let cache = PlanHandleCache::new();
        assert_eq!(
            cache
                .resolve("ph_missing", "client", "1.0")
                .unwrap_err()
                .code,
            "PLAN_HANDLE_EXPIRED"
        );
    }

    #[test]
    fn the_cache_keeps_at_most_32_handles_and_evicts_the_oldest() {
        let cache = PlanHandleCache::new();
        let mut ids = Vec::new();
        for index in 0..(MAX_PLAN_HANDLES + 2) {
            let (id, _) = cache.insert(
                plan(&format!("key-{index:015}")),
                "ph".to_string(),
                "sh".to_string(),
                "client",
                "1.0",
            );
            ids.push(id);
        }
        assert_eq!(
            cache.resolve(&ids[0], "client", "1.0").unwrap_err().code,
            "PLAN_HANDLE_EXPIRED"
        );
        assert!(cache.resolve(ids.last().unwrap(), "client", "1.0").is_ok());
    }

    #[test]
    fn the_cache_evicts_old_entries_to_stay_within_the_byte_budget() {
        let cache = PlanHandleCache::new();
        let mut ids = Vec::new();
        // Each plan carries a ~1 MiB asset, so more than 16 fit only if the
        // cache fails to track bytes.
        for index in 0..20 {
            let mut plan = plan(&format!("key-{index:015}"));
            plan.assets.push(aiproxy_agent_control::AutomationAsset {
                r#ref: format!("asset-{index}"),
                file_name: "a.bin".to_string(),
                content_base64: base64::Engine::encode(
                    &base64::engine::general_purpose::STANDARD,
                    vec![0u8; 1024 * 1024],
                ),
                content_type: None,
            });
            let (id, _) = cache.insert(plan, "ph".to_string(), "sh".to_string(), "client", "1.0");
            ids.push(id);
        }
        let live = ids
            .iter()
            .filter(|id| cache.resolve(id, "client", "1.0").is_ok())
            .count();
        assert!(live < 20, "the byte budget evicted nothing");
    }
}
