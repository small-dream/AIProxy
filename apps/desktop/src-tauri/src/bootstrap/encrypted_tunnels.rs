//! Bounded in-memory cache for blind-relayed CONNECT tunnel telemetry.
//!
//! The proxy emits full per-tunnel snapshots. This cache is the authoritative
//! snapshot source for `list_encrypted_tunnels`, and it enforces the retention
//! bound: when the cap is reached, finished tunnels are recycled oldest-first so
//! a long-running app cannot grow this list without end. The frontend mirrors
//! the same removals through `encrypted-tunnels-removed`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use aiproxy_proxy_core::{EncryptedTunnelStatus, EncryptedTunnelSummary};

/// Upper bound on retained tunnels. A tunnel is one CONNECT connection, so this
/// is roughly a few capture hours of a busy app; finished tunnels are recycled
/// first and active ones only when nothing else is left.
pub(crate) const ENCRYPTED_TUNNEL_MAX: usize = 5_000;

/// Generation state shared by the collector and a session clear.
#[derive(Debug, Default)]
pub(crate) struct EncryptedTunnelClearState {
    /// RFC 3339 cutoff of the last optimistic clear.
    pub cutoff: String,
    /// Updates for pre-clear tunnels received while the SQLite delete runs.
    /// A successful clear discards them; a failed clear merges them into the
    /// rollback snapshot so terminal states and bytes seen in the window are
    /// not lost. `None` means no clear is currently in progress.
    pub pending_updates: Option<HashMap<String, EncryptedTunnelSummary>>,
}

/// Merge updates received during a failed clear into the pre-clear snapshot.
/// Pending snapshots are newer per connection id (the collector applies them
/// in channel order), so they replace the stale entry at clear time.
pub(crate) fn merge_clear_rollback_snapshot(
    snapshot: Vec<EncryptedTunnelSummary>,
    pending_updates: HashMap<String, EncryptedTunnelSummary>,
) -> Vec<EncryptedTunnelSummary> {
    let mut by_id = snapshot
        .into_iter()
        .map(|summary| (summary.id.clone(), summary))
        .collect::<HashMap<_, _>>();
    by_id.extend(pending_updates);
    let mut merged = by_id.into_values().collect::<Vec<_>>();
    merged.sort_by(|left, right| {
        left.started_at
            .cmp(&right.started_at)
            .then_with(|| left.id.cmp(&right.id))
    });
    merged
}

#[derive(Debug, Default)]
pub(crate) struct CacheApplyOutcome {
    /// False when the update predates a session clear or its id was evicted.
    pub accepted: bool,
    pub upserted: Option<EncryptedTunnelSummary>,
    pub removed: Vec<String>,
}

pub(crate) struct EncryptedTunnelCache {
    records: Mutex<HashMap<String, EncryptedTunnelSummary>>,
    // Ids removed by the cap are tombstoned so a late progress update cannot
    // resurrect a record the frontend has already dropped.
    evicted_ids: Mutex<EvictedTunnelIds>,
    max: AtomicUsize,
}

#[derive(Default)]
struct EvictedTunnelIds {
    ids: HashSet<String>,
    insertion_order: VecDeque<String>,
}

impl EvictedTunnelIds {
    fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    fn insert(&mut self, id: String) {
        if !self.ids.insert(id.clone()) {
            return;
        }
        self.insertion_order.push_back(id);
        while self.insertion_order.len() > ENCRYPTED_TUNNEL_MAX * 2 {
            if let Some(oldest) = self.insertion_order.pop_front() {
                self.ids.remove(&oldest);
            }
        }
    }
}

impl EncryptedTunnelCache {
    pub fn new() -> Self {
        Self {
            records: Mutex::new(HashMap::new()),
            evicted_ids: Mutex::new(EvictedTunnelIds::default()),
            max: AtomicUsize::new(ENCRYPTED_TUNNEL_MAX),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_max_for_tests(&self, max: usize) {
        self.max.store(max, Ordering::Relaxed);
    }

    /// Apply one snapshot. Updates that started before `cutoff` are ignored:
    /// they belong to a capture generation the user already cleared, and a
    /// late event must not resurrect it.
    pub fn apply(&self, update: EncryptedTunnelSummary, cutoff: &str) -> CacheApplyOutcome {
        if !cutoff.is_empty() && update.started_at.as_str() < cutoff {
            return CacheApplyOutcome::default();
        }

        let mut tombstones = self
            .evicted_ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if tombstones.contains(&update.id) {
            return CacheApplyOutcome::default();
        }
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        records.insert(update.id.clone(), update.clone());

        let mut removed = Vec::new();
        while records.len() > self.max.load(Ordering::Relaxed) {
            let Some(evicted_id) = select_eviction_id(&records) else {
                break;
            };
            records.remove(&evicted_id);
            tombstones.insert(evicted_id.clone());
            removed.push(evicted_id);
        }

        CacheApplyOutcome {
            accepted: true,
            upserted: Some(update),
            removed,
        }
    }

    /// Snapshot sorted by start time so the UI's first-seen ordering is stable
    /// across a remount and independent of HashMap iteration order.
    pub fn read_all(&self) -> Vec<EncryptedTunnelSummary> {
        let records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut values = records.values().cloned().collect::<Vec<_>>();
        values.sort_by(|left, right| {
            left.started_at
                .cmp(&right.started_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        values
    }

    /// Drop every record and return the previous snapshot (clear-failure undo).
    pub fn clear(&self) -> Vec<EncryptedTunnelSummary> {
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut values = records.values().cloned().collect::<Vec<_>>();
        records.clear();
        values.sort_by(|left, right| {
            left.started_at
                .cmp(&right.started_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        values
    }

    /// Reinsert a snapshot after a failed clear. New tunnels may have arrived
    /// while the database delete was failing, so re-enforce the cap and return
    /// the records that survived plus any ids the frontend must remove.
    pub fn restore(
        &self,
        summaries: Vec<EncryptedTunnelSummary>,
    ) -> (Vec<EncryptedTunnelSummary>, Vec<String>) {
        let mut tombstones = self
            .evicted_ids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for summary in &summaries {
            if tombstones.contains(&summary.id) {
                continue;
            }
            records.insert(summary.id.clone(), summary.clone());
        }
        let mut removed = Vec::new();
        while records.len() > self.max.load(Ordering::Relaxed) {
            let Some(evicted_id) = select_eviction_id(&records) else {
                break;
            };
            records.remove(&evicted_id);
            tombstones.insert(evicted_id.clone());
            removed.push(evicted_id);
        }
        let restored = summaries
            .into_iter()
            .filter(|summary| records.contains_key(&summary.id))
            .collect();
        (restored, removed)
    }

    /// Stop the capture statistic: an active tunnel can never finish once the
    /// proxy is gone, so it is reported as `interrupted` with its forwarded byte
    /// counters preserved instead of staying "active" forever.
    pub fn mark_active_interrupted(&self, finished_at: &str) -> Vec<EncryptedTunnelSummary> {
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut changed = Vec::new();
        for record in records.values_mut() {
            if record.status != EncryptedTunnelStatus::Active {
                continue;
            }
            record.status = EncryptedTunnelStatus::Interrupted;
            // Keep the genuine last-activity timestamp. Stopping capture is
            // not traffic, so it must not extend the Overview timing.
            record.finished_at = Some(finished_at.to_string());
            changed.push(record.clone());
        }
        changed.sort_by(|left, right| {
            left.started_at
                .cmp(&right.started_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        changed
    }
}

impl Default for EncryptedTunnelCache {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for EncryptedTunnelCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self
            .records
            .lock()
            .map(|records| records.len())
            .unwrap_or_default();
        formatter
            .debug_struct("EncryptedTunnelCache")
            .field("count", &count)
            .finish_non_exhaustive()
    }
}

/// Pick the next record to evict: the earliest finished tunnel first, and only
/// when every retained tunnel is still active the earliest started one.
fn select_eviction_id(records: &HashMap<String, EncryptedTunnelSummary>) -> Option<String> {
    let finished = records
        .values()
        .filter(|record| record.status != EncryptedTunnelStatus::Active)
        .min_by(|left, right| {
            left.finished_at
                .as_deref()
                .unwrap_or(&left.last_activity_at)
                .cmp(
                    right
                        .finished_at
                        .as_deref()
                        .unwrap_or(&right.last_activity_at),
                )
                .then_with(|| left.id.cmp(&right.id))
        });
    let selected = finished.or_else(|| {
        records.values().min_by(|left, right| {
            left.started_at
                .cmp(&right.started_at)
                .then_with(|| left.id.cmp(&right.id))
        })
    })?;
    Some(selected.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aiproxy_proxy_core::EncryptedTunnelReason;

    fn build_tunnel(
        id: &str,
        started_at: &str,
        status: EncryptedTunnelStatus,
    ) -> EncryptedTunnelSummary {
        EncryptedTunnelSummary {
            id: id.to_string(),
            workspace_id: "default".to_string(),
            host: "example.com".to_string(),
            port: 443,
            reason: EncryptedTunnelReason::IncludeMiss,
            status,
            started_at: started_at.to_string(),
            last_activity_at: started_at.to_string(),
            finished_at: (status != EncryptedTunnelStatus::Active).then(|| started_at.to_string()),
            connect_ms: Some(10),
            sent_bytes: 1,
            received_bytes: 2,
            client_address: None,
        }
    }

    #[test]
    fn updates_started_before_the_clear_cutoff_are_dropped() {
        let cache = EncryptedTunnelCache::new();
        let old = build_tunnel(
            "old",
            "2026-12-14T00:00:00.000Z",
            EncryptedTunnelStatus::Active,
        );
        let outcome = cache.apply(old, "2026-12-14T01:00:00.000Z");

        assert!(!outcome.accepted);
        assert!(outcome.upserted.is_none());
        assert!(cache.read_all().is_empty());
    }

    #[test]
    fn upsert_replaces_the_same_connection_id() {
        let cache = EncryptedTunnelCache::new();
        let mut tunnel = build_tunnel(
            "one",
            "2026-12-14T00:00:00.000Z",
            EncryptedTunnelStatus::Active,
        );
        cache.apply(tunnel.clone(), "");

        tunnel.status = EncryptedTunnelStatus::Completed;
        tunnel.sent_bytes = 100;
        cache.apply(tunnel, "");

        let records = cache.read_all();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status, EncryptedTunnelStatus::Completed);
        assert_eq!(records[0].sent_bytes, 100);
    }

    #[test]
    fn evicts_the_earliest_finished_tunnel_before_active_ones() {
        let cache = EncryptedTunnelCache::new();
        cache.set_max_for_tests(2);
        cache.apply(
            build_tunnel(
                "active",
                "2026-12-14T00:00:00.000Z",
                EncryptedTunnelStatus::Active,
            ),
            "",
        );
        cache.apply(
            build_tunnel(
                "late",
                "2026-12-14T00:00:02.000Z",
                EncryptedTunnelStatus::Completed,
            ),
            "",
        );
        let outcome = cache.apply(
            build_tunnel(
                "early",
                "2026-12-14T00:00:01.000Z",
                EncryptedTunnelStatus::Completed,
            ),
            "",
        );

        assert_eq!(outcome.removed, vec!["early".to_string()]);
        let ids = cache
            .read_all()
            .into_iter()
            .map(|record| record.id)
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["active".to_string(), "late".to_string()]);
    }

    #[test]
    fn evicted_ids_are_not_resurrected_by_late_progress_updates() {
        let cache = EncryptedTunnelCache::new();
        cache.set_max_for_tests(2);
        cache.apply(
            build_tunnel(
                "old-active",
                "2026-12-14T00:00:00.000Z",
                EncryptedTunnelStatus::Active,
            ),
            "",
        );
        cache.apply(
            build_tunnel(
                "new-active",
                "2026-12-14T00:00:01.000Z",
                EncryptedTunnelStatus::Active,
            ),
            "",
        );
        let outcome = cache.apply(
            build_tunnel(
                "newest-active",
                "2026-12-14T00:00:02.000Z",
                EncryptedTunnelStatus::Active,
            ),
            "",
        );
        assert_eq!(outcome.removed, vec!["old-active".to_string()]);

        let mut late = build_tunnel(
            "old-active",
            "2026-12-14T00:00:00.000Z",
            EncryptedTunnelStatus::Active,
        );
        late.last_activity_at = "2026-12-14T00:00:05.000Z".to_string();
        late.sent_bytes = 4096;
        let late_outcome = cache.apply(late, "");

        assert!(!late_outcome.accepted);
        assert!(cache
            .read_all()
            .iter()
            .all(|record| record.id != "old-active"));
    }

    #[test]
    fn restore_enforces_the_cap_when_new_tunnels_arrived_during_a_failed_clear() {
        let cache = EncryptedTunnelCache::new();
        cache.set_max_for_tests(2);
        cache.apply(
            build_tunnel(
                "new-finished",
                "2026-12-14T00:00:03.000Z",
                EncryptedTunnelStatus::Completed,
            ),
            "",
        );
        cache.apply(
            build_tunnel(
                "new-active",
                "2026-12-14T00:00:04.000Z",
                EncryptedTunnelStatus::Active,
            ),
            "",
        );

        let (restored, removed) = cache.restore(vec![
            build_tunnel(
                "old-finished",
                "2026-12-14T00:00:00.000Z",
                EncryptedTunnelStatus::Completed,
            ),
            build_tunnel(
                "old-active",
                "2026-12-14T00:00:01.000Z",
                EncryptedTunnelStatus::Active,
            ),
        ]);

        let restored_ids = restored
            .into_iter()
            .map(|record| record.id)
            .collect::<Vec<_>>();
        assert_eq!(restored_ids, vec!["old-active".to_string()]);
        assert_eq!(
            removed,
            vec!["old-finished".to_string(), "new-finished".to_string()]
        );
        assert_eq!(
            cache
                .read_all()
                .into_iter()
                .map(|record| record.id)
                .collect::<Vec<_>>(),
            vec!["old-active".to_string(), "new-active".to_string()]
        );
    }

    #[test]
    fn marks_only_active_tunnels_interrupted() {
        let cache = EncryptedTunnelCache::new();
        cache.apply(
            build_tunnel(
                "active",
                "2026-12-14T00:00:00.000Z",
                EncryptedTunnelStatus::Active,
            ),
            "",
        );
        let mut active = cache.read_all().remove(0);
        active.last_activity_at = "2026-12-14T00:00:05.000Z".to_string();
        cache.apply(active, "");
        cache.apply(
            build_tunnel(
                "done",
                "2026-12-14T00:00:01.000Z",
                EncryptedTunnelStatus::Completed,
            ),
            "",
        );

        let changed = cache.mark_active_interrupted("2026-12-14T01:00:00.000Z");
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].id, "active");
        assert_eq!(changed[0].status, EncryptedTunnelStatus::Interrupted);
        assert_eq!(
            changed[0].last_activity_at, "2026-12-14T00:00:05.000Z",
            "stopping capture must preserve the real last activity"
        );
        assert_eq!(
            changed[0].finished_at.as_deref(),
            Some("2026-12-14T01:00:00.000Z")
        );

        let records = cache.read_all();
        assert_eq!(records[1].status, EncryptedTunnelStatus::Completed);
    }

    #[test]
    fn rollback_merge_keeps_terminal_updates_received_during_a_failed_clear() {
        let snapshot = vec![build_tunnel(
            "was-active",
            "2026-12-14T00:00:00.000Z",
            EncryptedTunnelStatus::Active,
        )];
        let mut completed = build_tunnel(
            "was-active",
            "2026-12-14T00:00:00.000Z",
            EncryptedTunnelStatus::Completed,
        );
        completed.finished_at = Some("2026-12-14T00:00:09.000Z".to_string());
        completed.sent_bytes = 4096;
        // A connection whose initial snapshot was still queued at clear time
        // must also be restored when the clear fails.
        let queued = build_tunnel(
            "started-before-cutoff",
            "2026-12-14T00:00:01.000Z",
            EncryptedTunnelStatus::Failed,
        );
        let pending = HashMap::from([
            (completed.id.clone(), completed.clone()),
            (queued.id.clone(), queued.clone()),
        ]);

        let merged = merge_clear_rollback_snapshot(snapshot, pending);

        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0], completed);
        assert_eq!(merged[1], queued);
    }
}
