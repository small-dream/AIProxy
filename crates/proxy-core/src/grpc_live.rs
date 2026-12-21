//! Short-lived local Inspector data. Forwarding never waits for IPC, storage
//! or a descriptor lookup. The durable capture still has its own byte budget.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Instant;

use aiproxy_protobuf::{
    detect_framing, Direction, FrameKind, FramingKind, LiveGrpcFrame, LiveGrpcFramer, LiveGrpcIssue,
};
use http::{header, HeaderMap};
use serde::Serialize;

// Bound both ends of each partial frame and the retained complete messages.
// The latter cost at most 32 MiB per enabled listener, even with many H2 streams.
const MAX_ACTIVE_SESSIONS: usize = 32;
const MAX_RECENT_FRAMES: usize = 256;
const MAX_SESSION_BYTES: usize = 1024 * 1024;
const MAX_LIVE_FRAME_BYTES: usize = 256 * 1024;

fn framing(headers: &HeaderMap) -> Option<FramingKind> {
    const PREFIX: &str = "application/grpc";
    let mime = headers
        .get(header::CONTENT_TYPE)?
        .to_str()
        .ok()?
        .trim_start();
    // Keep ordinary HTTP requests off the allocating decoder/error path.
    if !mime.get(..PREFIX.len())?.eq_ignore_ascii_case(PREFIX) {
        return None;
    }
    match detect_framing(Some(mime)).ok()? {
        FramingKind::RawProtobuf => None,
        kind => Some(kind),
    }
}

pub(crate) fn is_grpc(headers: &HeaderMap) -> bool {
    framing(headers).is_some()
}

pub(crate) fn application_protocol(headers: &HeaderMap) -> Option<&'static str> {
    framing(headers).map(|kind| match kind {
        FramingKind::Grpc => "grpc",
        _ => "grpc-web",
    })
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveGrpcFrameInfo {
    pub sequence: u64,
    pub part: Direction,
    pub elapsed_ms: u64,
    pub index: usize,
    pub kind: FrameKind,
    pub offset: u64,
    pub length: usize,
    pub compressed: bool,
    pub available: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LiveGrpcProblem {
    pub part: Direction,
    pub reason: LiveGrpcIssue,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveGrpcSnapshot {
    pub session_id: String,
    pub request_count: u64,
    pub response_count: u64,
    pub dropped_count: u64,
    pub issues: Vec<LiveGrpcProblem>,
    pub frames: Vec<LiveGrpcFrameInfo>,
}

/// Deliberately not serializable. Only a single explicitly selected frame
/// leaves this store for local, bounded projection by the desktop.
pub struct LiveGrpcMessage {
    pub info: LiveGrpcFrameInfo,
    pub rpc_path: Arc<str>,
    pub grpc_encoding: &'static str,
    pub payload: Arc<[u8]>,
}

struct Entry {
    info: LiveGrpcFrameInfo,
    encoding: &'static str,
    payload: Option<Arc<[u8]>>,
}

struct Timeline {
    started: Instant,
    rpc_path: Arc<str>,
    request_count: u64,
    response_count: u64,
    issues: Vec<LiveGrpcProblem>,
    frames: VecDeque<Entry>,
    bytes: usize,
}

impl Timeline {
    fn report(&mut self, part: Direction, reason: LiveGrpcIssue) {
        let problem = LiveGrpcProblem { part, reason };
        if !self.issues.contains(&problem) {
            self.issues.push(problem);
        }
    }

    fn record(
        &mut self,
        part: Direction,
        encoding: &'static str,
        frame: LiveGrpcFrame,
        issue: Option<LiveGrpcIssue>,
    ) {
        if let Some(reason) = issue {
            self.report(part, reason);
        }
        let size = frame.payload.as_ref().map_or(0, Vec::len);
        while self.frames.len() >= MAX_RECENT_FRAMES || self.bytes + size > MAX_SESSION_BYTES {
            let Some(old) = self.frames.pop_front() else {
                break;
            };
            self.bytes -= old.payload.as_ref().map_or(0, |bytes| bytes.len());
        }
        self.bytes += size;
        match part {
            Direction::Request => self.request_count += 1,
            Direction::Response => self.response_count += 1,
        }
        self.frames.push_back(Entry {
            info: LiveGrpcFrameInfo {
                sequence: self.request_count + self.response_count,
                part,
                elapsed_ms: self.started.elapsed().as_millis() as u64,
                index: frame.index,
                kind: frame.kind,
                offset: frame.offset,
                length: frame.length,
                compressed: frame.compressed,
                available: frame.payload.is_some(),
            },
            encoding,
            payload: frame.payload.map(Arc::from),
        });
    }
}

type SharedTimeline = Arc<Mutex<Timeline>>;

struct RegisteredTimeline {
    epoch: u64,
    timeline: SharedTimeline,
}

#[derive(Default)]
struct Registry {
    enabled: bool,
    sessions: HashMap<String, RegisteredTimeline>,
}

#[derive(Clone, Default)]
pub struct GrpcLiveStore(Arc<Mutex<Registry>>);

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| {
        tracing::error!(event = "grpc_live_lock_poisoned", "grpc_live_lock_poisoned");
        error.into_inner()
    })
}

impl GrpcLiveStore {
    /// Opt in only for a local desktop listener. No headless history.
    pub fn enable(&self) {
        lock(&self.0).enabled = true;
    }

    pub(crate) fn disable(&self) {
        *lock(&self.0) = Registry::default();
    }

    pub fn remove_sessions(&self, ids: &HashSet<String>) {
        lock(&self.0).sessions.retain(|id, _| !ids.contains(id));
    }

    /// A successful clear also retires live calls whose pending summaries
    /// are still in the capture queue. Calls admitted during the clear survive.
    pub fn remove_before_epoch(&self, cutoff: u64) {
        lock(&self.0)
            .sessions
            .retain(|_, entry| entry.epoch >= cutoff);
    }

    pub(crate) fn begin(
        &self,
        session_id: &str,
        headers: &HeaderMap,
        rpc_path: &str,
    ) -> Option<GrpcLiveSession> {
        if !is_grpc(headers) {
            return None;
        }
        let mut registry = lock(&self.0);
        if !registry.enabled {
            return None;
        }
        if registry.sessions.len() >= MAX_ACTIVE_SESSIONS {
            tracing::debug!(
                event = "grpc_live_capacity_reached",
                "grpc_live_capacity_reached"
            );
            return None;
        }
        // Read under the registry lock so a clear cannot finish its sweep
        // between choosing an old epoch and publishing this entry.
        let epoch = crate::CaptureReceiver::<crate::ProxySessionDetail>::current_epoch();
        let timeline = Arc::new(Mutex::new(Timeline {
            started: Instant::now(),
            rpc_path: Arc::from(rpc_path),
            request_count: 0,
            response_count: 0,
            issues: Vec::new(),
            frames: VecDeque::new(),
            bytes: 0,
        }));
        let session = GrpcLiveSession {
            store: self.clone(),
            id: session_id.to_string(),
            epoch,
            timeline: Arc::downgrade(&timeline),
        };
        registry
            .sessions
            .insert(session.id.clone(), RegisteredTimeline { epoch, timeline });
        Some(session)
    }

    pub fn snapshot(&self, session_id: &str) -> Option<LiveGrpcSnapshot> {
        let timeline = lock(&self.0).sessions.get(session_id)?.timeline.clone();
        let timeline = lock(&timeline);
        Some(LiveGrpcSnapshot {
            session_id: session_id.to_string(),
            request_count: timeline.request_count,
            response_count: timeline.response_count,
            dropped_count: timeline.request_count + timeline.response_count
                - timeline.frames.len() as u64,
            issues: timeline.issues.clone(),
            frames: timeline.frames.iter().map(|entry| entry.info).collect(),
        })
    }

    pub fn message(&self, session_id: &str, sequence: u64) -> Option<LiveGrpcMessage> {
        let timeline = lock(&self.0).sessions.get(session_id)?.timeline.clone();
        let timeline = lock(&timeline);
        let entry = timeline
            .frames
            .iter()
            .find(|e| e.info.sequence == sequence)?;
        Some(LiveGrpcMessage {
            info: entry.info,
            rpc_path: timeline.rpc_path.clone(),
            grpc_encoding: entry.encoding,
            payload: entry.payload.clone()?,
        })
    }
}

/// Only this guard controls lifetime. Body taps hold weak references so a
/// cancellation, clear or proxy restart cannot repopulate discarded history.
pub(crate) struct GrpcLiveSession {
    store: GrpcLiveStore,
    id: String,
    pub(crate) epoch: u64,
    timeline: Weak<Mutex<Timeline>>,
}

impl Drop for GrpcLiveSession {
    fn drop(&mut self) {
        let mut registry = lock(&self.store.0);
        if registry
            .sessions
            .get(&self.id)
            .is_some_and(|entry| Weak::ptr_eq(&self.timeline, &Arc::downgrade(&entry.timeline)))
        {
            registry.sessions.remove(&self.id);
        }
    }
}

impl GrpcLiveSession {
    pub(crate) fn tap(&self, part: Direction, headers: &HeaderMap) -> Option<GrpcLiveTap> {
        let kind = framing(headers)?;
        let timeline = self.timeline.upgrade()?;
        if headers
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .any(|value| {
                !value.to_str().is_ok_and(|line| {
                    line.split(',')
                        .all(|item| item.trim().eq_ignore_ascii_case("identity"))
                })
            })
        {
            lock(&timeline).report(part, LiveGrpcIssue::HttpEncoding);
            return None;
        }
        // Only the compression method is needed, never retain arbitrary headers.
        let encoding = match headers.get("grpc-encoding") {
            None => "identity",
            Some(value)
                if value.as_bytes().eq_ignore_ascii_case(b"gzip")
                    || value.as_bytes().eq_ignore_ascii_case(b"x-gzip") =>
            {
                "gzip"
            }
            Some(value)
                if value.as_bytes().is_empty()
                    || value.as_bytes().eq_ignore_ascii_case(b"identity") =>
            {
                "identity"
            }
            Some(_) => "unsupported",
        };
        Some(GrpcLiveTap {
            timeline: self.timeline.clone(),
            part,
            encoding,
            framer: LiveGrpcFramer::new(kind, MAX_LIVE_FRAME_BYTES),
        })
    }
}

pub(crate) struct GrpcLiveTap {
    timeline: Weak<Mutex<Timeline>>,
    part: Direction,
    encoding: &'static str,
    framer: LiveGrpcFramer,
}

impl std::fmt::Debug for GrpcLiveTap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrpcLiveTap")
            .field("part", &self.part)
            .finish_non_exhaustive()
    }
}

impl GrpcLiveTap {
    pub(crate) fn push(&mut self, data: &[u8]) {
        let Some(timeline) = self.timeline.upgrade() else {
            return;
        };
        self.framer.push(data, |frame, issue| {
            lock(&timeline).record(self.part, self.encoding, frame, issue);
        });
        if let Some(reason) = self.framer.issue() {
            lock(&timeline).report(self.part, reason);
        }
    }
}

impl Drop for GrpcLiveTap {
    fn drop(&mut self) {
        let Some(timeline) = self.timeline.upgrade() else {
            return;
        };
        let issue = self.framer.finish(|frame, issue| {
            lock(&timeline).record(self.part, self.encoding, frame, issue);
        });
        if let Some(reason) = issue {
            lock(&timeline).report(self.part, reason);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    fn grpc_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("Application/Grpc+Proto; v=1"),
        );
        headers
    }

    fn session() -> (GrpcLiveStore, GrpcLiveSession) {
        let store = GrpcLiveStore::default();
        store.enable();
        let guard = store
            .begin("call", &grpc_headers(), "/test.Service/Chat")
            .unwrap();
        (store, guard)
    }

    #[test]
    fn only_enabled_listeners_keep_messages() {
        let store = GrpcLiveStore::default();
        assert!(store.begin("call", &grpc_headers(), "/").is_none());
    }

    #[test]
    fn active_session_cap_is_released_by_the_lifetime_guard() {
        let store = GrpcLiveStore::default();
        store.enable();
        let headers = grpc_headers();
        let mut guards = (0..MAX_ACTIVE_SESSIONS)
            .map(|index| store.begin(&format!("call-{index}"), &headers, "/test.Service/Chat"))
            .collect::<Vec<_>>();
        assert!(guards.iter().all(Option::is_some));
        assert!(store
            .begin("overflow", &headers, "/test.Service/Chat")
            .is_none());

        drop(guards.pop());
        assert!(store
            .begin("admitted", &headers, "/test.Service/Chat")
            .is_some());
    }

    #[test]
    fn committed_clear_releases_uncollected_calls_and_keeps_new_calls() {
        let store = GrpcLiveStore::default();
        store.enable();
        let headers = grpc_headers();
        let old: Vec<_> = (0..MAX_ACTIVE_SESSIONS - 1)
            .map(|i| store.begin(&format!("queued-{i}"), &headers, "/").unwrap())
            .collect();
        let mut tap = old[0].tap(Direction::Response, &headers).unwrap();
        let cutoff = crate::CaptureReceiver::<crate::ProxySessionDetail>::begin_clear();
        let _new = store.begin("fresh", &headers, "/").unwrap();
        assert!(store.begin("overflow", &headers, "/").is_none());
        assert!(store.snapshot("queued-0").is_some());

        store.remove_before_epoch(cutoff);
        tap.push(&[0; 5]);

        assert!(store.snapshot("queued-0").is_none());
        assert!(store.snapshot("fresh").is_some());
        assert!(store.begin("admitted", &headers, "/").is_some());
    }

    #[test]
    fn timeline_interleaves_complete_messages_without_serializing_payloads() {
        let (store, session) = session();
        let mut request = session.tap(Direction::Request, &grpc_headers()).unwrap();
        let mut response = session.tap(Direction::Response, &grpc_headers()).unwrap();

        request.push(&[0, 0, 0, 0, 2, 8]);
        response.push(&[0, 0, 0, 0, 0]);
        request.push(&[1, 0, 0, 0, 0, 0]);

        let snapshot = store.snapshot("call").unwrap();
        assert_eq!((snapshot.request_count, snapshot.response_count), (2, 1));
        assert_eq!(snapshot.frames[0].part, Direction::Response);
        assert_eq!(snapshot.frames[1].index, 0);
        assert_eq!(snapshot.frames[2].offset, 7);
        assert_eq!(store.message("call", 2).unwrap().payload.as_ref(), &[8, 1]);
        let json = serde_json::to_value(snapshot).unwrap();
        assert_eq!(json["frames"][1]["sequence"], 2);
        assert_eq!(json["frames"][1]["part"], "request");
        assert!(json["frames"][1].get("payload").is_none());
    }

    #[test]
    fn count_eviction_never_reuses_a_sequence() {
        let (store, session) = session();
        let mut tap = session.tap(Direction::Response, &grpc_headers()).unwrap();
        tap.push(&[0; (MAX_RECENT_FRAMES + 1) * 5]);

        let snapshot = store.snapshot("call").unwrap();
        assert_eq!(snapshot.dropped_count, 1);
        assert_eq!(snapshot.frames[0].sequence, 2);
        assert!(store.message("call", 1).is_none());
    }

    #[test]
    fn byte_budget_evicts_before_count_limit() {
        let (store, session) = session();
        let mut tap = session.tap(Direction::Request, &grpc_headers()).unwrap();
        let mut envelope = vec![0];
        envelope.extend_from_slice(&(MAX_LIVE_FRAME_BYTES as u32).to_be_bytes());
        envelope.resize(5 + MAX_LIVE_FRAME_BYTES, 1);

        for _ in 0..=MAX_SESSION_BYTES / MAX_LIVE_FRAME_BYTES {
            tap.push(&envelope);
        }
        assert_eq!(store.snapshot("call").unwrap().dropped_count, 1);
        assert!(store.message("call", 1).is_none());
        assert!(store.message("call", 2).is_some());
    }

    #[test]
    fn unsupported_outer_encoding_disables_only_its_direction() {
        let (store, session) = session();
        let mut headers = grpc_headers();
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));

        assert!(session.tap(Direction::Request, &headers).is_none());
        assert!(session.tap(Direction::Response, &grpc_headers()).is_some());
        let snapshot = store.snapshot("call").unwrap();
        assert_eq!(snapshot.issues[0].reason, LiveGrpcIssue::HttpEncoding);
    }

    #[test]
    fn live_preview_normalizes_the_shared_decoders_gzip_aliases() {
        let (store, session) = session();
        for (header, expected) in [
            (None, "identity"),
            (Some(""), "identity"),
            (Some("identity"), "identity"),
            (Some("gzip"), "gzip"),
            (Some("X-GZIP"), "gzip"),
            (Some("br"), "unsupported"),
        ] {
            let mut headers = grpc_headers();
            if let Some(value) = header {
                headers.insert("grpc-encoding", HeaderValue::from_str(value).unwrap());
            }
            let mut tap = session.tap(Direction::Request, &headers).unwrap();
            tap.push(&[0, 0, 0, 0, 1, 8]);
            drop(tap);
            let snapshot = store.snapshot("call").unwrap();
            let sequence = snapshot.frames.last().unwrap().sequence;
            assert_eq!(
                store.message("call", sequence).unwrap().grpc_encoding,
                expected,
                "grpc-encoding {header:?}"
            );
        }
    }

    #[test]
    fn removal_invalidates_open_taps() {
        let (store, session) = session();
        let mut tap = session.tap(Direction::Request, &grpc_headers()).unwrap();
        store.remove_sessions(&HashSet::from(["call".into()]));
        tap.push(&[0; 5]);

        assert!(store.snapshot("call").is_none());
    }
}
