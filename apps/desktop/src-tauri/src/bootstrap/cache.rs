use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aiproxy_proxy_core::{ProxySessionDetail, ProxySessionSummary};

use super::{lock_recovery::recover_guard, SESSION_BATCH_SIZE};

const SESSION_DETAIL_CACHE_CAPACITY: usize = 1_000;
const SESSION_SUMMARY_MAX: usize = 15_000;
// A failed disk write may leave an unspilled body in memory. Bound both the
// number of fallback details and their estimated resident bytes.
const FAILED_DETAIL_MAX_BYTES: usize = 16 * 1024 * 1024;

/// Bounded LRU for session details.
///
/// The map and the LRU order deque are held behind a single mutex so that
/// insert/evict/touch/remove are each atomic — previously two separate mutexes
/// left windows where a concurrent op could desynchronize the map from the
/// order (M7).
#[derive(Default)]
struct DetailState {
    map: HashMap<String, ProxySessionDetail>,
    order: VecDeque<String>,
    // Only cache misses in progress have a token. Invalidating an id removes
    // its token even when the detail is not in the LRU yet.
    loading: HashMap<String, Arc<()>>,
    // Retain a marker for each affected summary even after its fallback is
    // evicted. Reading its old SQLite row would silently return stale data.
    failed_writes: HashSet<String>,
    fallbacks: VecDeque<(usize, ProxySessionDetail)>,
    fallback_bytes: usize,
}

impl DetailState {
    fn forget_failure(&mut self, id: &str) {
        if self.failed_writes.remove(id)
            && let Some(index) = self
                .fallbacks
                .iter()
                .position(|(_, detail)| detail.id == id)
            && let Some((bytes, _)) = self.fallbacks.remove(index)
        {
            self.fallback_bytes -= bytes;
        }
    }

    fn invalidate_persisted(&mut self) {
        self.loading.clear();
        self.map.clear();
        self.order.clear();
    }

    fn touch(&mut self, id: &str) {
        if let Some(idx) = self.order.iter().position(|entry| entry == id) {
            self.order.remove(idx);
        }
        self.order.push_back(id.to_owned());
    }

    fn insert(&mut self, id: &str, detail: ProxySessionDetail) {
        self.map.insert(id.to_owned(), detail);
        self.touch(id);
        while self.order.len() > SESSION_DETAIL_CACHE_CAPACITY {
            if let Some(evicted) = self.order.pop_front() {
                self.map.remove(&evicted);
            }
        }
    }
}

/// Look up pending updates by id without scanning the entire history. The
/// insertion order is independent of updates and determines eviction order.
#[derive(Default)]
struct SummaryState {
    map: HashMap<String, ProxySessionSummary>,
    order: VecDeque<String>,
}

impl SummaryState {
    fn insert(&mut self, summary: ProxySessionSummary) {
        if let Some(existing) = self.map.get_mut(&summary.id) {
            *existing = summary;
        } else {
            self.order.push_back(summary.id.clone());
            self.map.insert(summary.id.clone(), summary);
        }
    }
}

/// In-memory cache for session summaries and a bounded LRU for session details.
///
/// Separated from `AppState` so that cache policies and eviction are testable
/// in isolation, and so that `AppState` focuses on coordination (persistence,
/// events, status).
pub(crate) struct SessionCache {
    details: Mutex<DetailState>,
    summaries: Mutex<SummaryState>,
    /// Cap on retained summaries. A field (not only the const) so tests can
    /// exercise eviction without materialising 15k sessions (P2-3).
    summary_max: AtomicUsize,
}

impl SessionCache {
    pub fn new() -> Self {
        Self {
            details: Mutex::new(DetailState::default()),
            summaries: Mutex::new(SummaryState::default()),
            summary_max: AtomicUsize::new(SESSION_SUMMARY_MAX),
        }
    }

    /// Test-only: shrink the summary cap so the eviction path is reachable.
    #[cfg(test)]
    pub fn set_summary_max_for_tests(&self, summary_max: usize) {
        self.summary_max.store(summary_max, Ordering::Relaxed);
    }

    // ── summaries ──────────────────────────────────────────────────

    fn summaries(&self) -> std::sync::MutexGuard<'_, SummaryState> {
        self.summaries
            .lock()
            .unwrap_or_else(|e| recover_guard(e, "session_cache.summaries"))
    }

    /// Snapshot of all currently known session summaries.
    pub fn read_summaries(&self) -> Vec<ProxySessionSummary> {
        let summaries = self.summaries();
        summaries
            .order
            .iter()
            .map(|id| summaries.map[id].clone())
            .collect()
    }

    /// Look up a summary by id. Returns `None` if not in the in-memory cache.
    pub fn find_summary(&self, session_id: &str) -> Option<ProxySessionSummary> {
        self.summaries().map.get(session_id).cloned()
    }

    pub fn contains_summary(&self, session_id: &str) -> bool {
        self.summaries().map.contains_key(session_id)
    }

    pub fn ids_except(&self, keep_id: &str) -> Option<Vec<String>> {
        let summaries = self.summaries();
        if !summaries.map.contains_key(keep_id) {
            return None;
        }
        Some(
            summaries
                .order
                .iter()
                .filter(|id| id.as_str() != keep_id)
                .cloned()
                .collect(),
        )
    }

    /// Insert or update a summary. Return the actual summaries evicted
    /// because the cap was exceeded (oldest non-focused first). The caller is
    /// responsible for removing the evicted sessions from storage too (P2-3).
    pub fn upsert_summary(
        &self,
        summary: ProxySessionSummary,
        focused_hosts: &HashSet<String>,
    ) -> Vec<ProxySessionSummary> {
        let mut summaries = self.summaries();
        summaries.insert(summary);
        let summary_max = self.summary_max.load(Ordering::Relaxed);
        let mut removed = Vec::new();
        while summaries.order.len() > summary_max {
            let idx = select_eviction_index(
                summaries.order.iter().map(|id| &summaries.map[id]),
                focused_hosts,
            );
            let id = summaries
                .order
                .remove(idx)
                .expect("non-empty summary queue");
            removed.push(summaries.map.remove(&id).expect("queued summary exists"));
        }
        removed
    }

    /// Return removed summaries so the caller can remember in-flight ids only.
    pub fn remove_summaries(&self, ids: &HashSet<String>) -> Vec<ProxySessionSummary> {
        let mut summaries = self.summaries();
        summaries.order.retain(|id| !ids.contains(id));
        ids.iter()
            .filter_map(|id| summaries.map.remove(id))
            .collect()
    }

    /// Replace all summaries with a new list. Used by the clear-failure path
    /// to undo the optimistic clear mirror from the pre-clear snapshot.
    pub fn seed_summaries(&self, summaries: Vec<ProxySessionSummary>) {
        let mut next = SummaryState::default();
        for summary in summaries {
            next.insert(summary);
        }
        *self.summaries() = next;
    }

    pub fn clear_summaries(&self) {
        let mut summaries = self.summaries();
        summaries.map.clear();
        summaries.order.clear();
    }

    /// Number of cached summaries.
    pub fn summary_count(&self) -> usize {
        self.summaries().map.len()
    }

    // ── detail LRU ──────────────────────────────────────────────────

    fn details(&self) -> std::sync::MutexGuard<'_, DetailState> {
        self.details
            .lock()
            .unwrap_or_else(|e| recover_guard(e, "session_cache.details"))
    }

    /// Never hold a cache lock during SQLite or body I/O. If a terminal,
    /// deletion or clear invalidates this id during the read, discard that
    /// snapshot and consult the current cache/database again.
    pub fn get_or_load_detail(
        &self,
        id: &str,
        mut load: impl FnMut() -> Result<Option<ProxySessionDetail>, String>,
    ) -> Result<Option<ProxySessionDetail>, String> {
        loop {
            let token = {
                let mut state = self.details();
                if state.failed_writes.contains(id) {
                    return state
                        .fallbacks
                        .iter()
                        .find(|(_, detail)| detail.id == id)
                        .map(|(_, detail)| Some(detail.clone()))
                        .ok_or_else(|| {
                            super::repository::persistence_error(
                                "INTERNAL_ERROR",
                                "The latest session detail could not be saved and is no longer available.",
                            )
                        });
                }
                if let Some(detail) = state.map.get(id).cloned() {
                    state.touch(id);
                    tracing::debug!(
                        component = "desktop.sessions",
                        event = "session_detail_memory_cache_hit",
                        session_id = %id,
                        "session_detail_memory_cache_hit"
                    );
                    return Ok(Some(detail));
                }
                state.loading.entry(id.to_owned()).or_default().clone()
            };

            let result = load();
            let mut state = self.details();
            if !state
                .loading
                .get(id)
                .is_some_and(|current| Arc::ptr_eq(current, &token))
            {
                continue;
            }
            if let Ok(Some(detail)) = &result {
                state.loading.remove(id);
                state.insert(id, detail.clone());
            } else if Arc::strong_count(&token) == 2 {
                // Only the map and this reader hold the token. Other readers
                // need not retry just because a parallel lookup missed.
                state.loading.remove(id);
            }
            drop(token);
            return result;
        }
    }

    /// If a detail for this session is already cached, replace it with the given
    /// (fresh) detail so a viewer does not keep reading a stale snapshot — for
    /// example one captured while the request was still in flight, before the
    /// response body arrived. Does NOT insert a new entry: details still enter
    /// the LRU only when explicitly viewed, so completing a session the user
    /// never opened does not pollute or thrash the cache.
    pub fn refresh_detail_if_cached(&self, session_id: &str, detail: &ProxySessionDetail) {
        let mut state = self.details();
        state.loading.remove(session_id);
        state.forget_failure(session_id);
        if let Some(existing) = state.map.get_mut(session_id) {
            existing.clone_from(detail);
        }
    }

    pub fn remember_failed_write(&self, detail: &ProxySessionDetail) {
        let bytes = detail.resident_memory_bytes_estimate();
        let mut state = self.details();
        state.loading.remove(&detail.id);
        if state.map.remove(&detail.id).is_some() {
            state.order.retain(|id| id != &detail.id);
        }
        state.forget_failure(&detail.id);
        state.failed_writes.insert(detail.id.clone());
        if bytes > FAILED_DETAIL_MAX_BYTES {
            return;
        }
        while state.fallbacks.len() >= SESSION_BATCH_SIZE
            || state.fallback_bytes + bytes > FAILED_DETAIL_MAX_BYTES
        {
            let Some((removed, _)) = state.fallbacks.pop_front() else {
                break;
            };
            state.fallback_bytes -= removed;
        }
        state.fallback_bytes += bytes;
        state.fallbacks.push_back((bytes, detail.clone()));
    }

    /// Remove specific detail entries.
    pub fn remove_details(&self, ids: &HashSet<String>) {
        let mut state = self.details();
        for id in ids {
            state.loading.remove(id);
            state.map.remove(id);
            state.forget_failure(id);
        }
        state.order.retain(|id| !ids.contains(id));
    }

    /// A failed clear must still be able to serve any in-memory-only details.
    pub fn invalidate_persisted_details(&self) {
        self.details().invalidate_persisted();
    }

    pub fn clear_details(&self) {
        *self.details() = DetailState::default();
    }
}

impl Default for SessionCache {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for SessionCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionCache")
            .field("summary_count", &self.summary_count())
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn select_eviction_index<'a>(
    mut summaries: impl Iterator<Item = &'a ProxySessionSummary>,
    focused_hosts: &HashSet<String>,
) -> usize {
    if focused_hosts.is_empty() {
        return 0;
    }
    summaries
        .position(|s| !focused_hosts.contains(s.host.as_str()))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aiproxy_proxy_core::{ProxyBodyReference, ProxySessionDetail, ProxySessionSummary};
    use std::collections::HashSet;

    fn build_summary(id: &str, host: &str) -> ProxySessionSummary {
        ProxySessionSummary {
            id: id.to_string(),
            method: "GET".to_string(),
            host: host.to_string(),
            path: "/".to_string(),
            protocol: "HTTP/1.1".to_string(),
            scheme: "https".to_string(),
            http_version: "1.1".to_string(),
            transport_protocol: "tcp".to_string(),
            application_protocol: "http".to_string(),
            started_at: "2026-04-15T00:00:00Z".to_string(),
            finished_at: "2026-04-15T00:00:01Z".to_string(),
            duration_ms: 1,
            size_bytes: 1,
            status_code: 200,
            url: format!("https://{host}/"),
            response_mime_type: Some("application/json".to_string()),
            failure: None,
        }
    }

    fn build_focused_hosts(hosts: &[&str]) -> HashSet<String> {
        hosts.iter().map(|h| h.to_string()).collect()
    }

    fn build_detail(
        summary: &ProxySessionSummary,
        response_body: Option<ProxyBodyReference>,
    ) -> ProxySessionDetail {
        ProxySessionDetail {
            client_address: Some("127.0.0.1:54321".to_string()),
            failure: None,
            id: summary.id.clone(),
            query_params: Vec::new(),
            cookies: Vec::new(),
            raw_request_head: Some("GET / HTTP/1.1".to_string()),
            raw_response_head: Some("HTTP/1.1 200 OK".to_string()),
            request_body: None,
            request_body_state: None,
            request_headers: Vec::new(),
            response_body,
            response_body_state: None,
            response_headers: Vec::new(),
            map_traces: Vec::new(),
            rewrite_traces: Vec::new(),
            server_ip: Some("1.2.3.4".to_string()),
            script_traces: Vec::new(),
            summary: summary.clone(),
            throttle_traces: Vec::new(),
            tls_cipher_suite: Some("TLS_AES_128_GCM_SHA256".to_string()),
            tls_protocol: Some("TLSv1.3".to_string()),
            timing: None,
            timing_source: None,
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
        }
    }

    #[test]
    fn failed_write_invalidates_in_flight_pending_snapshot_until_retry() {
        let cache = SessionCache::new();
        let terminal = build_detail(&build_summary("id", "example.com"), None);
        let mut pending = terminal.clone();
        pending.summary.status_code = 0;

        let loaded = cache.get_or_load_detail("id", || {
            cache.remember_failed_write(&terminal);
            Ok(Some(pending.clone()))
        });

        assert_eq!(loaded.unwrap().unwrap().summary.status_code, 200);
        assert!(cache.details().loading.is_empty());
        cache.refresh_detail_if_cached("id", &terminal);
        let state = cache.details();
        assert!(state.failed_writes.is_empty());
        assert!(state.fallbacks.is_empty());
        assert_eq!(state.fallback_bytes, 0);
    }

    #[test]
    fn evicted_failed_details_never_fall_back_to_stale_rows() {
        let cache = SessionCache::new();
        for index in 0..=SESSION_BATCH_SIZE {
            let summary = build_summary(&index.to_string(), "example.com");
            cache.remember_failed_write(&build_detail(&summary, None));
        }

        let error = cache
            .get_or_load_detail("0", || panic!("stale pending row must not be read"))
            .unwrap_err();

        assert!(error.contains("INTERNAL_ERROR"));
        cache.remove_details(&HashSet::from(["0".into(), "1".into()]));
        for id in ["0", "1"] {
            assert!(cache.get_or_load_detail(id, || Ok(None)).unwrap().is_none());
        }
    }

    #[test]
    fn oversized_failed_detail_does_not_displace_a_retained_fallback() {
        let cache = SessionCache::new();
        let small = build_detail(&build_summary("small", "example.com"), None);
        let mut large = build_detail(&build_summary("large", "example.com"), None);
        large.raw_response_head = Some("x".repeat(FAILED_DETAIL_MAX_BYTES));

        cache.remember_failed_write(&small);
        cache.remember_failed_write(&large);

        assert!(cache
            .get_or_load_detail("large", || panic!("stale row"))
            .is_err());
        assert!(cache
            .get_or_load_detail("small", || panic!("stale row"))
            .unwrap()
            .is_some());
        assert!(cache.details().fallback_bytes <= FAILED_DETAIL_MAX_BYTES);
    }

    #[test]
    fn refresh_detail_if_cached_replaces_stale_snapshot() {
        // Reproduces the in-flight selection bug: a detail captured before the
        // response arrived (no response_body) is cached, then the session
        // completes and the cached snapshot must be refreshed in place.
        let cache = SessionCache::new();
        let summary = build_summary("1", "api.example.com");
        let pending = cache
            .get_or_load_detail(&summary.id, || Ok(Some(build_detail(&summary, None))))
            .unwrap()
            .unwrap();
        assert!(pending.response_body.is_none());

        let fresh = build_detail(
            &summary,
            Some(ProxyBodyReference::from_decoded_bytes(
                b"{\"ok\":true}".to_vec(),
                Some("application/json".to_string()),
                11,
                false,
                true,
                None,
            )),
        );
        cache.refresh_detail_if_cached(&summary.id, &fresh);

        let cached = cache
            .get_or_load_detail(&summary.id, || panic!("expected a refreshed cache hit"))
            .unwrap()
            .unwrap();
        assert!(cached.response_body.is_some());
    }

    #[test]
    fn refresh_detail_if_cached_does_not_cache_unviewed_session() {
        // Completing a session the user never opened must not pollute the LRU.
        let cache = SessionCache::new();
        let summary = build_summary("1", "api.example.com");
        let fresh = build_detail(
            &summary,
            Some(ProxyBodyReference::from_decoded_bytes(
                b"{}".to_vec(),
                Some("application/json".to_string()),
                2,
                false,
                true,
                None,
            )),
        );

        cache.refresh_detail_if_cached(&summary.id, &fresh);

        assert!(!cache.details().map.contains_key(&summary.id));
    }

    #[test]
    fn deleting_during_a_detail_miss_invalidates_only_that_read() {
        let cache = SessionCache::new();
        let snapshot = build_detail(&build_summary("old", "old.example"), None);
        let mut first = true;

        let loaded = cache.get_or_load_detail("old", || {
            if !std::mem::take(&mut first) {
                return Ok(None);
            }
            cache.remove_details(&HashSet::from(["old".to_owned()]));
            Ok(Some(snapshot.clone()))
        });

        assert!(loaded.unwrap().is_none());
        let state = cache.details();
        assert!(state.map.is_empty() && state.loading.is_empty());
    }

    #[test]
    fn committed_clear_invalidates_reads_started_after_the_optimistic_clear() {
        let cache = SessionCache::new();
        cache.clear_details();
        let mut snapshot = Some(build_detail(&build_summary("old", "old.example"), None));

        let loaded = cache.get_or_load_detail("old", || {
            let result = snapshot.take();
            if result.is_some() {
                cache.clear_details();
            }
            Ok(result)
        });

        assert!(loaded.unwrap().is_none());
        assert!(cache.details().map.is_empty());
    }

    #[test]
    fn a_terminal_during_the_first_detail_read_cannot_be_overwritten_by_pending() {
        let cache = SessionCache::new();
        let terminal = build_detail(&build_summary("id", "api.example"), None);
        let mut pending = terminal.clone();
        pending.summary.status_code = 0;
        let mut reads = 0;

        let loaded = cache.get_or_load_detail("id", || {
            reads += 1;
            if reads == 1 {
                cache.refresh_detail_if_cached("id", &terminal);
                return Ok(Some(pending.clone()));
            }
            cache.remove_details(&HashSet::from(["other".to_owned()]));
            Ok(Some(terminal.clone()))
        });

        assert_eq!(loaded.unwrap().unwrap().summary.status_code, 200);
        assert_eq!(reads, 2);
        assert_eq!(cache.details().map["id"].summary.status_code, 200);
    }

    #[test]
    fn failed_detail_reads_release_their_in_flight_token() {
        let cache = SessionCache::new();

        let result = cache.get_or_load_detail("id", || Err("read failed".to_owned()));

        assert!(matches!(result, Err(error) if error == "read failed"));
        assert!(cache.details().loading.is_empty());
    }

    #[test]
    fn updating_an_indexed_summary_preserves_order_and_evicts_its_latest_value() {
        let cache = SessionCache::new();
        cache.set_summary_max_for_tests(2);
        let focused = HashSet::new();
        cache.seed_summaries(vec![
            build_summary("a", "old.example"),
            build_summary("b", "b.example"),
        ]);
        let updated = build_summary("a", "new.example");

        assert!(cache.upsert_summary(updated.clone(), &focused).is_empty());
        let removed = cache.upsert_summary(build_summary("c", "c.example"), &focused);

        assert_eq!(removed, [updated]);
        assert!(!cache.contains_summary("a"));
        assert_eq!(cache.ids_except("c").unwrap(), ["b"]);
        assert_eq!(cache.summary_count(), 2);
    }

    #[test]
    fn evicts_oldest_unfocused_session_before_focused_one() {
        let sessions = vec![
            build_summary("1", "api.example.com"),
            build_summary("2", "static.example.com"),
            build_summary("3", "api.example.com"),
        ];
        let focused = build_focused_hosts(&["api.example.com"]);
        assert_eq!(select_eviction_index(sessions.iter(), &focused), 1);
    }

    #[test]
    fn falls_back_to_oldest_when_all_focused() {
        let sessions = vec![
            build_summary("1", "api.example.com"),
            build_summary("2", "api.example.com"),
        ];
        let focused = build_focused_hosts(&["api.example.com"]);
        assert_eq!(select_eviction_index(sessions.iter(), &focused), 0);
    }

    #[test]
    fn falls_back_to_oldest_when_no_focus() {
        let sessions = vec![
            build_summary("1", "api.example.com"),
            build_summary("2", "static.example.com"),
        ];
        let focused = HashSet::new();
        assert_eq!(select_eviction_index(sessions.iter(), &focused), 0);
    }
}
