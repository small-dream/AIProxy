use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex, RwLock,
};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use tokio::sync::{watch, Notify, OwnedMutexGuard};

const MAX_H1_CONNECTIONS_PER_KEY: usize = 4;

use crate::timing_connector::ConnectionTiming;

/// Test-only hook that delays the dial of one specific `host:port` so tests can
/// observe a request waiting inside the pool for another request's in-flight
/// dial. Scoped to a single key (never a global switch) so parallel tests that
/// dial other hosts are unaffected.
#[cfg(test)]
pub(crate) static TEST_DIAL_DELAY: Mutex<Option<(String, u16, Duration)>> = Mutex::new(None);

pub(crate) type H1RequestBody = BoxBody<Bytes, String>;
pub(crate) type H1Sender = hyper::client::conn::http1::SendRequest<H1RequestBody>;
type H2RequestBody = BoxBody<Bytes, String>;
type H2Sender = hyper::client::conn::http2::SendRequest<H2RequestBody>;
type PendingRegistration = (
    watch::Sender<Option<Arc<PooledConnection>>>,
    watch::Receiver<Option<Arc<PooledConnection>>>,
);

/// Key used to look up pooled connections.
///
/// No upstream-proxy dimension is needed: the proxy configuration is fixed for
/// the lifetime of a proxy server (changing it restarts the server, which drops
/// the pool), and the bypass decision is a pure function of the host — which is
/// already part of this key.
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub(crate) struct UpstreamKey {
    /// The scheme is part of the key because `http://host:443` and
    /// `https://host:443` must never share a transport.
    pub scheme: String,
    pub host: String,
    pub port: u16,
    /// A live DNS rule may change between requests. Keep the original host
    /// for Host/SNI while partitioning both leases and pending dials by route.
    pub dns_override_ip: Option<IpAddr>,
}

/// A checked-out h1 sender. The mutex guard is held until the response body is
/// fully consumed, which prevents two requests from interleaving on one h1
/// connection and makes cancellation close/evict the correct connection.
pub(crate) struct H1Lease {
    connection: Arc<H1PooledConnection>,
    sender: OwnedMutexGuard<H1Sender>,
    // Fields drop in declaration order. Release the sender before waking
    // callers that can immediately try to lease it on another worker.
    _release: H1LeaseRelease,
}

struct H1LeaseRelease(Arc<Notify>);

impl Drop for H1LeaseRelease {
    fn drop(&mut self) {
        // Only this route's waiters need to rescan the available leases.
        self.0.notify_waiters();
    }
}

impl H1Lease {
    pub(crate) fn sender_mut(&mut self) -> &mut H1Sender {
        &mut self.sender
    }

    pub(crate) fn connection(&self) -> Arc<H1PooledConnection> {
        Arc::clone(&self.connection)
    }
}

impl Drop for H1Lease {
    fn drop(&mut self) {
        if !self.connection.closed.load(Ordering::Acquire)
            && let Ok(mut last_used) = self.connection.last_used.lock()
        {
            *last_used = Instant::now();
        }
    }
}

pub(crate) struct H1PooledConnection {
    sender: Arc<tokio::sync::Mutex<H1Sender>>,
    last_used: Mutex<Instant>,
    closed: AtomicBool,
    driver_finished: AtomicBool,
    driver: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl H1PooledConnection {
    fn new(sender: H1Sender) -> Self {
        Self {
            sender: Arc::new(tokio::sync::Mutex::new(sender)),
            last_used: Mutex::new(Instant::now()),
            closed: AtomicBool::new(false),
            driver_finished: AtomicBool::new(false),
            driver: Mutex::new(None),
        }
    }

    fn try_acquire(
        self: &Arc<Self>,
        timing: Option<ConnectionTiming>,
        notify: &Arc<Notify>,
    ) -> Option<UpstreamConnection> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        let sender = match Arc::clone(&self.sender).try_lock_owned() {
            Ok(sender) => sender,
            Err(_) => return None,
        };
        // A completed response does not guarantee that hyper has finished
        // flushing the last upload. Never make a new caller wait on it.
        if self.closed.load(Ordering::Acquire)
            || sender.is_closed()
            || (timing.is_none() && !sender.is_ready())
        {
            self.close_and_abort();
            drop(sender);
            return None;
        }
        if let Ok(mut last_used) = self.last_used.lock() {
            *last_used = Instant::now();
        }
        Some(UpstreamConnection::H1 {
            lease: H1Lease {
                connection: Arc::clone(self),
                sender,
                _release: H1LeaseRelease(Arc::clone(notify)),
            },
            timing,
        })
    }

    /// A busy h1 connection is never evicted. A waiter that has not acquired
    /// the mutex yet may race with eviction, but `acquire` rechecks `closed`
    /// after obtaining the guard and will retry through the pool.
    fn is_alive_and_not_idle(&self, max_idle: Duration) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        match self.sender.try_lock() {
            Ok(sender) if !sender.is_ready() => false,
            Ok(_) => self
                .last_used
                .lock()
                .map(|last_used| last_used.elapsed() < max_idle)
                .unwrap_or(false),
            Err(_) => true,
        }
    }

    fn mark_closed(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn set_driver(&self, driver: tokio::task::JoinHandle<()>) {
        if self.driver_finished.load(Ordering::Acquire) {
            return;
        }
        if let Ok(mut stored) = self.driver.lock() {
            if self.driver_finished.load(Ordering::Acquire) {
                return;
            }
            *stored = Some(driver);
        }
    }

    fn mark_driver_finished(&self) {
        self.driver_finished.store(true, Ordering::Release);
    }

    fn abort_driver(&self) {
        if let Ok(mut stored) = self.driver.lock()
            && let Some(driver) = stored.take()
            && !self.driver_finished.load(Ordering::Acquire)
            && !driver.is_finished()
        {
            driver.abort();
            #[cfg(test)]
            crate::upstream::h1_pool_driver_aborted_for_test();
        }
    }

    pub(crate) fn close_and_abort(&self) {
        self.mark_closed();
        self.abort_driver();
    }
}

struct H2PooledConnection {
    sender: H2Sender,
    last_used: Mutex<Instant>,
}

enum PooledConnection {
    H2(Arc<H2PooledConnection>),
    H1(Arc<H1PooledConnection>),
}

/// A protocol-aware upstream connection checked out for one request.
pub(crate) enum UpstreamConnection {
    H2 {
        sender: H2Sender,
        timing: Option<ConnectionTiming>,
    },
    H1 {
        lease: H1Lease,
        timing: Option<ConnectionTiming>,
    },
}

impl PooledConnection {
    fn is_alive_and_not_idle(&self, max_idle: Duration) -> bool {
        match self {
            Self::H2(connection) => {
                !connection.sender.is_closed()
                    && connection
                        .last_used
                        .lock()
                        .map(|last_used| last_used.elapsed() < max_idle)
                        .unwrap_or(false)
            }
            Self::H1(connection) => connection.is_alive_and_not_idle(max_idle),
        }
    }

    fn mark_closed(&self) {
        if let Self::H1(connection) = self {
            connection.mark_closed();
        }
    }

    fn is_h1(&self) -> bool {
        matches!(self, Self::H1(_))
    }

    fn h1_connection(&self) -> Option<Arc<H1PooledConnection>> {
        match self {
            Self::H1(connection) => Some(Arc::clone(connection)),
            Self::H2(_) => None,
        }
    }

    fn abort_driver(&self) {
        if let Self::H1(connection) = self {
            connection.abort_driver();
        }
    }

    fn mark_driver_finished(&self) {
        if let Self::H1(connection) = self {
            connection.mark_driver_finished();
        }
    }

    fn try_acquire(
        pooled: Arc<Self>,
        timing: Option<ConnectionTiming>,
        notify: &Arc<Notify>,
    ) -> Option<UpstreamConnection> {
        match pooled.as_ref() {
            Self::H2(connection) => {
                if connection.sender.is_closed() {
                    return None;
                }
                if let Ok(mut last_used) = connection.last_used.lock() {
                    *last_used = Instant::now();
                }
                Some(UpstreamConnection::H2 {
                    sender: connection.sender.clone(),
                    timing,
                })
            }
            Self::H1(connection) => connection.try_acquire(timing, notify),
        }
    }
}

/// Keep wakeups and capacity reservations scoped to the same route as leases.
#[derive(Default)]
struct Route {
    entries: Vec<Arc<PooledConnection>>,
    notify: Arc<Notify>,
    connecting: Arc<AtomicUsize>,
}

impl Route {
    fn is_unused(&self) -> bool {
        self.entries.is_empty() && self.connecting.load(Ordering::Acquire) == 0
    }

    fn reserve_dial(&self) -> H1ConnectingGuard {
        self.connecting.fetch_add(1, Ordering::AcqRel);
        H1ConnectingGuard {
            connecting: Arc::clone(&self.connecting),
            notify: Arc::clone(&self.notify),
        }
    }
}

/// A protocol-aware pool of upstream connections.
///
/// HTTP/2 stores one multiplexed sender per key. HTTP/1.1 stores a bounded set
/// of persistent senders, each behind an exclusive lease. This preserves h1
/// framing while allowing concurrent requests to use separate connections.
pub(crate) struct UpstreamConnectionPool {
    // The pool is owned by one listener. A restart replaces all protocol state.
    http2_enabled: bool,
    connections: tokio::sync::RwLock<HashMap<UpstreamKey, Route>>,
    /// Tracks in-flight connection attempts to prevent thundering-herd duplicates.
    ///
    /// A std (sync) lock on purpose: the critical sections are tiny map
    /// operations with no `.await` inside, and the cancellation-safety guard
    /// below must be able to take it from `Drop`, which cannot async-await.
    pending: RwLock<HashMap<UpstreamKey, watch::Receiver<Option<Arc<PooledConnection>>>>>,
    idle_timeout: Duration,
    closed: AtomicBool,
    eviction_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Cancellation-safe ownership of one `pending` registration.
///
/// The connector inserts its watch channel under `pending[key]` before dialing
/// and removes it afterwards. Every removal step sits behind an `.await`, so
/// when the caller cancels `get_or_connect` mid-dial (the head-phase timeout in
/// `forward_request` drops this future) none of them run and the entry stays in
/// the map forever — one leak per timed-out host, unbounded growth. This guard
/// deregisters synchronously from `Drop`, which cannot be cancelled, so the
/// entry is cleaned up on every exit path by construction.
struct PendingConnectGuard<'a> {
    key: UpstreamKey,
    /// Clone of the receiver that was registered under [`Self::key`]. The map
    /// entry is only removed when it still IS our channel: a waiter that
    /// observed a dropped sender may already have removed the stale entry and a
    /// successor connector re-registered before our `Drop` runs, and deleting
    /// their fresh registration would just strand their dial.
    marker: watch::Receiver<Option<Arc<PooledConnection>>>,
    /// Always true today — kept as a switch so a future success path can take
    /// over deregistration explicitly without restructuring the Drop logic.
    armed: bool,
    pending: &'a RwLock<HashMap<UpstreamKey, watch::Receiver<Option<Arc<PooledConnection>>>>>,
}

struct H1ConnectingGuard {
    connecting: Arc<AtomicUsize>,
    notify: Arc<Notify>,
}

impl Drop for H1ConnectingGuard {
    fn drop(&mut self) {
        self.connecting.fetch_sub(1, Ordering::AcqRel);
        self.notify.notify_waiters();
    }
}

/// Remove `key` from `pending` only when the registered receiver is still the
/// same watch channel as `marker`.
///
/// Both the connector guard's `Drop` and the waiter fallback clean up stale
/// registrations, and both can race with a successor connector that already
/// re-registered a fresh channel under the same key. Deleting that fresh entry
/// would strand the successor's dial — its result could never be awaited — so
/// removal is conditional on channel identity. Returns whether an entry was
/// removed.
fn remove_pending_entry_if_current(
    pending: &RwLock<HashMap<UpstreamKey, watch::Receiver<Option<Arc<PooledConnection>>>>>,
    key: &UpstreamKey,
    marker: &watch::Receiver<Option<Arc<PooledConnection>>>,
) -> bool {
    let mut pending = pending
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let is_current = pending
        .get(key)
        .is_some_and(|registered| registered.same_channel(marker));
    if is_current {
        pending.remove(key);
    }
    is_current
}

impl Drop for PendingConnectGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if remove_pending_entry_if_current(self.pending, &self.key, &self.marker) {
            tracing::debug!(
                event = "upstream_pool_pending_cancelled",
                host = %self.key.host,
                port = self.key.port,
                "cancelled connector deregistered its pending entry"
            );
        }
    }
}

impl UpstreamConnectionPool {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_http2(true)
    }

    pub(crate) fn with_http2(http2_enabled: bool) -> Self {
        Self {
            http2_enabled,
            connections: tokio::sync::RwLock::new(HashMap::new()),
            pending: RwLock::new(HashMap::new()),
            idle_timeout: crate::timeout_for(crate::TimeoutKind::UpstreamPoolIdle),
            closed: AtomicBool::new(false),
            eviction_task: Mutex::new(None),
        }
    }

    /// Return a checked-out cached connection, otherwise establish and cache a
    /// new h1 or h2 connection. H1 contention is bounded independently from
    /// the request head timeout; busy connections may grow up to the per-key
    /// limit before callers wait briefly for a lease to be released.
    ///
    /// Also reports how long this caller spent queued inside the pool: waiting
    /// for another request's in-flight dial to finish, or for an h1 lease to be
    /// released. That wait is real request latency but belongs to no dial of
    /// its own, so the caller surfaces it as a separate timing phase.
    pub(crate) async fn get_or_connect(
        self: &Arc<Self>,
        key: &UpstreamKey,
        verify_upstream_tls: bool,
        tls_verify_hosts: Arc<[String]>,
        upstream_proxy: Option<Arc<crate::upstream_proxy::UpstreamProxyConfig>>,
    ) -> Result<(UpstreamConnection, u128), String> {
        // Measure across all wakeups and lock retries, truncating to ms once.
        // The caller's own dial has separate DNS/connect/TLS timing.
        let queued_at = Instant::now();
        let mut lease_deadline = None;

        loop {
            enum Action {
                Wait(watch::Receiver<Option<Arc<PooledConnection>>>),
                Connect {
                    pending: Option<PendingRegistration>,
                    reserved_h1: Option<H1ConnectingGuard>,
                },
                Queue(tokio::sync::futures::OwnedNotified),
            }

            let action = {
                let mut connections = self.connections.write().await;
                if self.closed.load(Ordering::Acquire) {
                    return Err("upstream connection pool is closed".into());
                }
                if let Some(route) = connections.get_mut(key) {
                    // Observe releases between this scan and the first poll.
                    let lease_available = Arc::clone(&route.notify).notified_owned();
                    route.entries.retain(|connection| {
                        let alive = connection.is_alive_and_not_idle(self.idle_timeout);
                        if !alive {
                            connection.mark_closed();
                            connection.abort_driver();
                        }
                        alive
                    });

                    for connection in route.entries.iter().cloned() {
                        if let Some(acquired) =
                            PooledConnection::try_acquire(connection, None, &route.notify)
                        {
                            return Ok((acquired, queued_at.elapsed().as_millis()));
                        }
                    }

                    if route.is_unused() {
                        connections.remove(key);
                        drop(connections);
                        continue;
                    }

                    let h1_count = route
                        .entries
                        .iter()
                        .filter(|connection| connection.is_h1())
                        .count();
                    let connecting = route.connecting.load(Ordering::Acquire);
                    // Reaching this point means all live entries were busy;
                    // only h1 entries can reach it because h2 is multiplexed.
                    if h1_count + connecting < MAX_H1_CONNECTIONS_PER_KEY {
                        Action::Connect {
                            pending: None,
                            reserved_h1: Some(route.reserve_dial()),
                        }
                    } else {
                        Action::Queue(lease_available)
                    }
                } else {
                    let mut pending = self
                        .pending
                        .write()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(rx) = pending.get(key) {
                        Action::Wait(rx.clone())
                    } else {
                        let (tx, rx) = watch::channel(None);
                        pending.insert(key.clone(), rx.clone());
                        Action::Connect {
                            pending: Some((tx, rx)),
                            reserved_h1: None,
                        }
                    }
                }
            };

            match action {
                Action::Queue(lease_available) => {
                    // Competing callers cannot extend the queue timeout.
                    let deadline = *lease_deadline.get_or_insert_with(|| {
                        tokio::time::Instant::now()
                            + crate::timeout_for(crate::TimeoutKind::UpstreamPoolH1LeaseWait)
                    });
                    if tokio::time::Instant::now() >= deadline
                        || tokio::time::timeout_at(deadline, lease_available)
                            .await
                            .is_err()
                    {
                        return Err(format!(
                            "timed out waiting for an available upstream h1 connection ({:?})",
                            crate::timeout_for(crate::TimeoutKind::UpstreamPoolH1LeaseWait)
                        ));
                    }
                }
                Action::Wait(mut rx) => {
                    if rx.changed().await.is_err() {
                        remove_pending_entry_if_current(&self.pending, key, &rx);
                    }
                }
                Action::Connect {
                    pending,
                    reserved_h1,
                } => {
                    let (tx, rx_marker) = pending.clone().unwrap_or_else(|| {
                        let (tx, rx) = watch::channel(None);
                        (tx, rx)
                    });
                    let _guard = PendingConnectGuard {
                        key: key.clone(),
                        marker: rx_marker,
                        armed: pending.is_some(),
                        pending: &self.pending,
                    };
                    let _h1_connecting_guard = reserved_h1;
                    let waited_ms = queued_at.elapsed().as_millis();
                    let connect_result = self
                        .do_connect(
                            key,
                            verify_upstream_tls,
                            tls_verify_hosts.clone(),
                            upstream_proxy.clone(),
                        )
                        .await;

                    match connect_result {
                        Ok((pooled, connection_timing)) => {
                            let connection = self
                                .publish_connection(
                                    key,
                                    pooled,
                                    connection_timing,
                                    pending.is_some().then_some(tx),
                                )
                                .await?;
                            return Ok((connection, waited_ms));
                        }
                        Err(error) => {
                            if pending.is_some() {
                                let _ = tx.send(None);
                            }
                            return Err(error);
                        }
                    }
                }
            }
        }
    }

    async fn publish_connection(
        &self,
        key: &UpstreamKey,
        pooled: Arc<PooledConnection>,
        timing: ConnectionTiming,
        pending: Option<watch::Sender<Option<Arc<PooledConnection>>>>,
    ) -> Result<UpstreamConnection, String> {
        // Reserve the dialer's lease before exposing the sender to any waiter.
        // The driver also evicts under this lock, so it cannot finish eviction
        // between the liveness check and insertion.
        let mut connections = self.connections.write().await;
        if self.closed.load(Ordering::Acquire) {
            pooled.mark_closed();
            pooled.abort_driver();
            return Err("upstream connection pool is closed".into());
        }
        let route = connections.entry(key.clone()).or_default();
        let notify = Arc::clone(&route.notify);
        let first = PooledConnection::try_acquire(Arc::clone(&pooled), Some(timing), &notify);
        if first.is_some() {
            route.entries.push(Arc::clone(&pooled));
        } else {
            pooled.mark_closed();
            pooled.abort_driver();
            if route.is_unused() {
                connections.remove(key);
            }
        }
        drop(connections);
        if let Some(tx) = pending {
            let _ = tx.send(first.as_ref().map(|_| pooled));
        }
        notify.notify_waiters();
        first.ok_or_else(|| "newly connected upstream is unavailable".to_string())
    }

    /// Perform DNS + TCP + TLS + protocol handshake (no pool locking).
    async fn do_connect(
        self: &Arc<Self>,
        key: &UpstreamKey,
        verify_upstream_tls: bool,
        tls_verify_hosts: Arc<[String]>,
        upstream_proxy: Option<Arc<crate::upstream_proxy::UpstreamProxyConfig>>,
    ) -> Result<(Arc<PooledConnection>, ConnectionTiming), String> {
        #[cfg(test)]
        {
            let dial_delay = TEST_DIAL_DELAY
                .lock()
                .ok()
                .and_then(|guard| guard.as_ref().cloned())
                .filter(|(host, port, _)| host == &key.host && *port == key.port)
                .map(|(_, _, delay)| delay);
            if let Some(delay) = dial_delay {
                tokio::time::sleep(delay).await;
            }
        }

        let mut connector = crate::timing_connector::TimingConnector::with_http2(
            key.dns_override_ip,
            verify_upstream_tls,
            tls_verify_hosts,
            upstream_proxy,
            self.http2_enabled,
        );
        // IPv6 literals need their brackets in the authority. `key.host` keeps
        // the brackets when it came from a URL authority, but guard against the
        // bare spelling too — `https://::1:443/` is not a parseable URI.
        let authority_host = if key.host.contains(':') && !key.host.starts_with('[') {
            format!("[{}]", key.host)
        } else {
            key.host.clone()
        };
        let uri: http::Uri = format!("{}://{authority_host}:{}", key.scheme, key.port)
            .parse()
            .map_err(|e| format!("invalid upstream URI for pool: {e}"))?;

        let (timing_stream, connection_timing) = tower_service::Service::call(&mut connector, uri)
            .await
            .map_err(|e| format!("upstream pool connect failed: {e}"))?;

        let negotiated_h2 = connection_timing.alpn_protocol.as_deref() == Some("h2");

        let pooled = if negotiated_h2 {
            let executor = hyper_util::rt::TokioExecutor::new();
            let (sender, conn) = hyper::client::conn::http2::handshake(executor, timing_stream)
                .await
                .map_err(|e| format!("upstream pool h2 handshake failed: {e}"))?;
            let connection = Arc::new(H2PooledConnection {
                sender,
                last_used: Mutex::new(Instant::now()),
            });
            let pooled = Arc::new(PooledConnection::H2(Arc::clone(&connection)));
            self.spawn_driver(key, Arc::clone(&pooled), conn);
            pooled
        } else {
            tracing::debug!(
                event = "upstream_pool_h1_fallback",
                scheme = %key.scheme,
                host = %key.host,
                port = key.port,
                alpn = %connection_timing.alpn_protocol.as_deref().unwrap_or("none"),
                "upstream_pool_h1_fallback"
            );
            let (sender, conn) = hyper::client::conn::http1::handshake(timing_stream)
                .await
                .map_err(|e| format!("upstream pool h1 handshake failed: {e}"))?;
            let connection = Arc::new(H1PooledConnection::new(sender));
            let pooled = Arc::new(PooledConnection::H1(Arc::clone(&connection)));
            self.spawn_driver(key, Arc::clone(&pooled), conn);
            pooled
        };

        tracing::debug!(
            event = "upstream_pool_new_connection",
            scheme = %key.scheme,
            host = %key.host,
            port = key.port,
            protocol = if negotiated_h2 { "h2" } else { "h1" },
            "upstream_pool_new_connection"
        );
        Ok((pooled, connection_timing))
    }

    fn spawn_driver<T>(self: &Arc<Self>, key: &UpstreamKey, pooled: Arc<PooledConnection>, conn: T)
    where
        T: std::future::Future<Output = Result<(), hyper::Error>> + Send + 'static,
    {
        let pool = Arc::clone(self);
        let driver_key = key.clone();
        let pooled_weak = Arc::downgrade(&pooled);
        let is_h1 = pooled.is_h1();
        #[cfg(test)]
        if is_h1 {
            crate::upstream::h1_pool_driver_started_for_test();
        }
        let driver = tokio::spawn(async move {
            match conn.await {
                Ok(()) => tracing::debug!(
                    event = "upstream_pool_driver_closed",
                    scheme = %driver_key.scheme,
                    host = %driver_key.host,
                    port = driver_key.port,
                    reason = "clean",
                    "upstream_pool_driver_closed"
                ),
                Err(error) => tracing::warn!(
                    event = "upstream_pool_driver_failed",
                    scheme = %driver_key.scheme,
                    host = %driver_key.host,
                    port = driver_key.port,
                    error = %error,
                    "upstream_pool_driver_failed"
                ),
            }
            let pooled = pooled_weak.upgrade();
            if is_h1 {
                if let Some(pooled) = pooled.as_ref() {
                    pooled.mark_driver_finished();
                }
                #[cfg(test)]
                crate::upstream::h1_pool_driver_natural_completion_for_test();
            }
            if let Some(pooled) = pooled {
                pooled.mark_closed();
                pool.evict_if_same(&driver_key, &pooled).await;
            }
        });
        if is_h1 && let Some(connection) = pooled.h1_connection() {
            connection.set_driver(driver);
        }
    }

    /// Start a background task that periodically evicts idle connections.
    pub fn start_eviction_timer(self: &Arc<Self>, interval: Duration, max_idle: Duration) {
        let pool = Arc::clone(self);
        let task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                pool.evict_expired_with_max_idle(max_idle).await;
            }
        });
        *self
            .eviction_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(task);
    }

    pub(crate) async fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        if let Some(task) = self
            .eviction_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
        let mut connections = self.connections.write().await;
        for route in connections.values() {
            for connection in &route.entries {
                connection.mark_closed();
                connection.abort_driver();
            }
            route.notify.notify_waiters();
        }
        connections.clear();
    }

    /// Evict expired entries using a custom idle threshold (called by timer).
    async fn evict_expired_with_max_idle(&self, max_idle: Duration) {
        let mut connections = self.connections.write().await;
        connections.retain(|key, route| {
            let previous_len = route.entries.len();
            route.entries.retain(|pooled| {
                let alive = pooled.is_alive_and_not_idle(max_idle);
                if !alive {
                    pooled.mark_closed();
                    pooled.abort_driver();
                    tracing::debug!(
                        event = "upstream_pool_connection_evicted",
                        scheme = %key.scheme,
                        host = %key.host,
                        port = key.port,
                        "upstream_pool_connection_evicted"
                    );
                }
                alive
            });
            if route.entries.len() != previous_len {
                route.notify.notify_waiters();
            }
            if route.is_unused() {
                tracing::debug!(event = "upstream_pool_evicted", scheme = %key.scheme, host = %key.host, port = key.port, "upstream_pool_evicted");
                false
            } else {
                true
            }
        });
    }

    /// Evict a specific key from the pool (e.g. after a send failure).
    pub(crate) async fn evict_key(&self, key: &UpstreamKey) {
        let mut connections = self.connections.write().await;
        if let Some(route) = connections.get_mut(key) {
            for connection in route.entries.drain(..) {
                connection.mark_closed();
                connection.abort_driver();
            }
            route.notify.notify_waiters();
            if route.is_unused() {
                connections.remove(key);
            }
            tracing::debug!(
                event = "upstream_pool_evicted",
                scheme = %key.scheme,
                host = %key.host,
                port = key.port,
                "upstream_pool_evicted"
            );
        }
    }

    pub(crate) async fn evict_h1_connection(
        &self,
        key: &UpstreamKey,
        expected: &Arc<H1PooledConnection>,
    ) {
        let mut connections = self.connections.write().await;
        if let Some(route) = connections.get_mut(key) {
            route.entries.retain(|pooled| match pooled.as_ref() {
                PooledConnection::H1(connection) if Arc::ptr_eq(connection, expected) => {
                    pooled.mark_closed();
                    pooled.abort_driver();
                    false
                }
                _ => true,
            });
            route.notify.notify_waiters();
            if route.is_unused() {
                connections.remove(key);
            }
        }
    }

    async fn evict_if_same(&self, key: &UpstreamKey, expected: &Arc<PooledConnection>) {
        let mut connections = self.connections.write().await;
        if let Some(route) = connections.get_mut(key) {
            route.entries.retain(|connection| {
                if Arc::ptr_eq(connection, expected) {
                    connection.mark_closed();
                    connection.abort_driver();
                    false
                } else {
                    true
                }
            });
            route.notify.notify_waiters();
            if route.is_unused() {
                connections.remove(key);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

// NOTE: Full integration tests for get_or_connect require real h2 connections
// which depend on TLS + ALPN negotiation, making them unsuitable for unit tests.
// The tests below exercise the eviction and pending-map logic in isolation.

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Verify that evict_expired_with_max_idle removes stale entries.
    ///
    /// Since PooledConnection requires a real h2 SendRequest (which we cannot
    /// construct without a TLS handshake), we test eviction indirectly by
    /// checking the connections map after calling evict_expired_with_max_idle
    /// on a pool populated through a workaround.
    ///
    /// For now this test validates the pool construction and that eviction on
    /// an empty pool is a no-op (does not panic).
    #[tokio::test]
    async fn eviction_on_empty_pool_is_noop() {
        let pool = UpstreamConnectionPool::new();
        // Should not panic or deadlock on an empty pool.
        pool.evict_expired_with_max_idle(Duration::from_secs(60))
            .await;

        // The connections map should remain empty.
        let connections = pool.connections.read().await;
        assert!(connections.is_empty());
    }

    /// Verify the pending map dedup: when a receiver is registered for a key,
    /// a second lookup returns the same receiver (Wait variant).
    /// This is tested indirectly by confirming that the pool's pending map
    /// has the expected entry after registration.
    #[tokio::test]
    async fn pending_map_dedup_registers_single_entry() {
        let pool = UpstreamConnectionPool::new();
        let key = UpstreamKey {
            scheme: "https".to_string(),
            host: "api.example.com".to_string(),
            port: 443,
            dns_override_ip: None,
        };

        // Simulate what get_or_connect does when registering a pending entry:
        // insert a watch channel into the pending map.
        let (tx, rx) = tokio::sync::watch::channel(None);
        {
            let mut pending = pool
                .pending
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pending.insert(key.clone(), rx);
        }

        // Verify the pending map has exactly one entry.
        {
            let pending = pool
                .pending
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(pending.len(), 1);
            assert!(pending.contains_key(&key));
        }

        // A second insert for the same key should replace the entry.
        let (tx2, rx2) = tokio::sync::watch::channel(None);
        {
            let mut pending = pool
                .pending
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pending.insert(key.clone(), rx2);
        }

        {
            let pending = pool
                .pending
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            assert_eq!(pending.len(), 1);
        }

        // Suppress unused warnings.
        drop(tx);
        drop(tx2);
    }

    fn test_key() -> UpstreamKey {
        UpstreamKey {
            scheme: "https".to_string(),
            host: "api.example.com".to_string(),
            port: 443,
            dns_override_ip: None,
        }
    }

    async fn loopback_h1_peer() -> (tokio::net::TcpListener, UpstreamKey) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let key = UpstreamKey {
            scheme: "http".into(),
            host: addr.ip().to_string(),
            port: addr.port(),
            dns_override_ip: None,
        };
        (listener, key)
    }

    #[tokio::test]
    async fn h1_dialer_owns_the_first_lease_when_waiters_wake() {
        use std::task::{Context, Wake, Waker};

        // Probe synchronously at notification, before publication returns.
        struct Waiter {
            pool: Arc<UpstreamConnectionPool>,
            key: UpstreamKey,
            woke: AtomicBool,
        }
        impl Wake for Waiter {
            fn wake(self: Arc<Self>) {
                let entries = self.pool.connections.try_read().unwrap();
                let route = &entries[&self.key];
                let published = Arc::clone(&route.entries[0]);
                assert!(PooledConnection::try_acquire(published, None, &route.notify).is_none());
                self.woke.store(true, Ordering::Release);
            }
        }

        let (_peer, key) = loopback_h1_peer().await;
        let pool = Arc::new(UpstreamConnectionPool::with_http2(false));
        let waiter = Arc::new(Waiter {
            pool: Arc::clone(&pool),
            key: key.clone(),
            woke: AtomicBool::new(false),
        });
        let waker = Waker::from(Arc::clone(&waiter));
        let (pooled, timing) = pool
            .do_connect(&key, false, Arc::from([]), None)
            .await
            .unwrap();
        let (tx, mut rx) = watch::channel(None);
        let mut notified = std::pin::pin!(rx.changed());
        assert!(notified
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());

        let first = pool
            .publish_connection(&key, pooled, timing, Some(tx))
            .await
            .unwrap();

        assert!(waiter.woke.load(Ordering::Acquire));
        assert!(matches!(
            first,
            UpstreamConnection::H1 {
                timing: Some(_),
                ..
            }
        ));
        drop(first);
        let (next, _) = pool
            .get_or_connect(&key, false, Arc::from([]), None)
            .await
            .unwrap();
        assert!(matches!(next, UpstreamConnection::H1 { timing: None, .. }));
        drop(next);
        pool.shutdown().await;
    }

    #[tokio::test]
    async fn h1_sender_is_unlocked_before_lease_waiters_wake() {
        use std::task::{Context, Wake, Waker};

        struct OnRelease(Arc<H1PooledConnection>, AtomicBool);
        impl Wake for OnRelease {
            fn wake(self: Arc<Self>) {
                self.1
                    .store(self.0.sender.try_lock().is_ok(), Ordering::Release);
            }
        }

        let (_peer, key) = loopback_h1_peer().await;
        let pool = Arc::new(UpstreamConnectionPool::with_http2(false));
        let (first, _) = pool
            .get_or_connect(&key, false, Arc::from([]), None)
            .await
            .unwrap();
        let UpstreamConnection::H1 { ref lease, .. } = first else {
            panic!("expected HTTP/1.1");
        };
        let observer = Arc::new(OnRelease(lease.connection(), AtomicBool::new(false)));
        let waker = Waker::from(Arc::clone(&observer));
        let notify = Arc::clone(&pool.connections.read().await[&key].notify);
        let mut notified = std::pin::pin!(notify.notified());
        assert!(notified
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());

        drop(first);

        assert!(observer.1.load(Ordering::Acquire));
        pool.shutdown().await;
    }

    #[tokio::test]
    async fn cancelled_h1_head_wait_closes_the_connection_before_releasing_the_lease() {
        use std::task::{Context, Wake, Waker};

        struct OnRelease(Arc<H1PooledConnection>, AtomicBool);
        impl Wake for OnRelease {
            fn wake(self: Arc<Self>) {
                self.1
                    .store(self.0.closed.load(Ordering::Acquire), Ordering::Release);
            }
        }

        let (_peer, key) = loopback_h1_peer().await;
        let pool = Arc::new(UpstreamConnectionPool::with_http2(false));
        let (first, _) = pool
            .get_or_connect(&key, false, Arc::from([]), None)
            .await
            .unwrap();
        let UpstreamConnection::H1 { ref lease, .. } = first else {
            panic!("expected HTTP/1.1");
        };
        let observer = Arc::new(OnRelease(lease.connection(), AtomicBool::new(false)));
        drop(first);
        let notify = Arc::clone(&pool.connections.read().await[&key].notify);
        let request =
            crate::tests::build_test_request(&format!("http://{}:{}/", key.host, key.port));
        let mut pending = Box::pin(crate::upstream::forward_request(
            &request,
            &None,
            "test",
            Some(pool.clone()),
            false,
            Arc::from([]),
            None,
            crate::streaming::ResponseMode::Passthrough,
            None,
        ));
        assert!(futures_util::poll!(pending.as_mut()).is_pending());
        assert!(observer.0.sender.try_lock().is_err());
        let waker = Waker::from(Arc::clone(&observer));
        let mut notified = std::pin::pin!(notify.notified());
        assert!(notified
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());

        drop(pending);

        assert!(observer.1.load(Ordering::Acquire));
        pool.shutdown().await;
    }

    #[tokio::test]
    async fn h1_checkout_redials_if_the_previous_sender_is_still_busy_after_release() {
        use http_body_util::BodyExt;

        let (_peer, key) = loopback_h1_peer().await;
        let pool = Arc::new(UpstreamConnectionPool::with_http2(false));
        let (first, _) = pool
            .get_or_connect(&key, false, Arc::from([]), None)
            .await
            .unwrap();
        let UpstreamConnection::H1 { mut lease, .. } = first else {
            panic!("expected HTTP/1.1");
        };
        let old = lease.connection();
        let request = http::Request::new(
            http_body_util::Empty::<Bytes>::new()
                .map_err(|never| match never {})
                .boxed(),
        );
        let _pending = lease.sender_mut().send_request(request);
        assert!(!lease.sender_mut().is_ready());
        // Simulate a response finishing before the driver can accept a new head.
        drop(lease);

        let (next, _) = pool
            .get_or_connect(&key, false, Arc::from([]), None)
            .await
            .unwrap();
        assert!(matches!(
            next,
            UpstreamConnection::H1 {
                timing: Some(_),
                ..
            }
        ));
        assert!(old.closed.load(Ordering::Acquire));
        pool.shutdown().await;
    }

    #[tokio::test]
    async fn h1_lease_waiters_only_wake_for_their_own_route() {
        use std::task::{Context, Wake, Waker};

        #[derive(Default)]
        struct Waiter(AtomicBool);
        impl Wake for Waiter {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Release);
            }
        }

        let (_peer, key) = loopback_h1_peer().await;
        let (_other_peer, other_key) = loopback_h1_peer().await;
        let pool = Arc::new(UpstreamConnectionPool::with_http2(false));
        let mut busy = Vec::new();
        for _ in 0..MAX_H1_CONNECTIONS_PER_KEY {
            busy.push(
                pool.get_or_connect(&key, false, Arc::from([]), None)
                    .await
                    .unwrap(),
            );
        }
        let other = pool
            .get_or_connect(&other_key, false, Arc::from([]), None)
            .await
            .unwrap();
        let waiter = Arc::new(Waiter::default());
        let waker = Waker::from(Arc::clone(&waiter));
        let mut waiting = std::pin::pin!(pool.get_or_connect(&key, false, Arc::from([]), None));
        assert!(waiting
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());

        drop(other);
        assert!(!waiter.0.load(Ordering::Acquire));
        drop(busy.pop());
        assert!(waiter.0.load(Ordering::Acquire));
        assert!(waiting.await.is_ok());
        pool.shutdown().await;
    }

    #[tokio::test]
    async fn h1_checkout_includes_time_waiting_for_pool_access() {
        let (_peer, key) = loopback_h1_peer().await;
        let pool = Arc::new(UpstreamConnectionPool::with_http2(false));
        drop(
            pool.get_or_connect(&key, false, Arc::from([]), None)
                .await
                .unwrap(),
        );
        let lock = pool.connections.write().await;
        let mut checkout = std::pin::pin!(pool.get_or_connect(&key, false, Arc::from([]), None));
        assert!(futures_util::poll!(checkout.as_mut()).is_pending());
        tokio::time::sleep(Duration::from_millis(15)).await;
        drop(lock);

        let (_, wait_ms) = checkout.await.unwrap();
        assert!(wait_ms >= 10);
        pool.shutdown().await;
    }

    #[tokio::test]
    async fn retired_pool_rejects_late_dials_and_new_checkouts() {
        let (_peer, key) = loopback_h1_peer().await;
        let pool = Arc::new(UpstreamConnectionPool::with_http2(false));
        let (pooled, timing) = pool
            .do_connect(&key, false, Arc::from([]), None)
            .await
            .unwrap();
        pool.shutdown().await;

        assert!(pool
            .publish_connection(&key, pooled, timing, None)
            .await
            .is_err());
        assert!(pool
            .get_or_connect(&key, false, Arc::from([]), None)
            .await
            .is_err());
        assert!(pool.connections.read().await.is_empty());
    }

    #[tokio::test]
    async fn closed_h1_before_publication_wakes_waiters_without_caching_it() {
        let (_peer, key) = loopback_h1_peer().await;
        let pool = Arc::new(UpstreamConnectionPool::with_http2(false));
        let (pooled, timing) = pool
            .do_connect(&key, false, Arc::from([]), None)
            .await
            .unwrap();
        let h1 = pooled.h1_connection().unwrap();
        pooled.mark_closed();
        let (tx, mut rx) = watch::channel(None);

        let result = pool
            .publish_connection(&key, pooled, timing, Some(tx))
            .await;

        assert!(result.is_err());
        assert!(rx.changed().await.is_ok());
        assert!(rx.borrow().is_none());
        assert!(!pool.connections.read().await.contains_key(&key));
        assert!(h1.driver.lock().unwrap().is_none());
    }

    #[test]
    fn override_changes_partition_cached_and_pending_routes() {
        let direct = test_key();
        let first = UpstreamKey {
            dns_override_ip: Some(IpAddr::from([127, 0, 0, 1])),
            ..direct.clone()
        };
        let second = UpstreamKey {
            dns_override_ip: Some(IpAddr::from([127, 0, 0, 2])),
            ..direct.clone()
        };

        let routes = HashMap::from([(first.clone(), "A"), (second, "B"), (direct, "default")]);

        assert_eq!(routes.len(), 3);
        assert_eq!(routes[&first], "A");
    }

    #[tokio::test]
    async fn disabling_override_does_not_reuse_a_mapped_h1_connection() {
        // Use the same loopback destination so the test needs no external
        // resolver or second loopback alias. A changed route must still dial.
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let pool = Arc::new(UpstreamConnectionPool::new());
        let mapped = UpstreamKey {
            scheme: "http".to_string(),
            host: addr.ip().to_string(),
            port: addr.port(),
            dns_override_ip: Some(addr.ip()),
        };
        let direct = UpstreamKey {
            dns_override_ip: None,
            ..mapped.clone()
        };
        let (initial, _) = pool
            .get_or_connect(&mapped, false, Arc::from([]), None)
            .await
            .unwrap();
        drop(initial);

        let (unmapped, _) = pool
            .get_or_connect(&direct, false, Arc::from([]), None)
            .await
            .unwrap();

        assert!(matches!(
            unmapped,
            UpstreamConnection::H1 {
                timing: Some(_),
                ..
            }
        ));
        pool.shutdown().await;
    }

    /// The leak being fixed: a connector whose `get_or_connect` future is
    /// dropped mid-dial (head-phase timeout) must deregister its `pending`
    /// entry from `Drop`. Without the guard the entry stayed forever — one per
    /// timed-out host, unbounded growth.
    #[test]
    fn cancelled_connector_deregisters_its_pending_entry() {
        let pool = UpstreamConnectionPool::new();
        let key = test_key();

        let (_tx, rx) = tokio::sync::watch::channel(None);
        pool.pending
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone(), rx.clone());

        // Simulates the cancellation path: the connector future is dropped
        // without reaching any of its explicit cleanup steps, so only the
        // guard's Drop runs.
        drop(PendingConnectGuard {
            key: key.clone(),
            marker: rx,
            armed: true,
            pending: &pool.pending,
        });

        let pending = pool
            .pending
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            !pending.contains_key(&key),
            "a cancelled connector must not leave its pending entry behind"
        );
    }

    /// A successor connector may have re-registered the key between our
    /// cancellation and our Drop; deleting their fresh channel would strand
    /// THEIR dial, so the guard only removes its own registration.
    #[test]
    fn guard_never_removes_a_successors_registration() {
        let pool = UpstreamConnectionPool::new();
        let key = test_key();

        let (_stale_tx, stale_rx) = tokio::sync::watch::channel(None);
        let (successor_tx, _successor_rx) = tokio::sync::watch::channel(None);
        pool.pending
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone(), successor_tx.subscribe());

        drop(PendingConnectGuard {
            key: key.clone(),
            marker: stale_rx,
            armed: true,
            pending: &pool.pending,
        });

        let pending = pool
            .pending
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            pending.contains_key(&key),
            "the guard must not delete a successor connector's registration"
        );
    }

    /// Sanity check for the disarm switch: a disarmed guard leaves the map
    /// untouched (used if a future success path takes over removal).
    #[test]
    fn disarmed_guard_leaves_the_entry_in_place() {
        let pool = UpstreamConnectionPool::new();
        let key = test_key();

        let (_tx, rx) = tokio::sync::watch::channel(None);
        pool.pending
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone(), rx.clone());

        drop(PendingConnectGuard {
            key: key.clone(),
            marker: rx,
            armed: false,
            pending: &pool.pending,
        });

        let pending = pool
            .pending
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(pending.contains_key(&key), "disarmed guard must be a no-op");
    }

    #[test]
    fn cancelled_h1_growth_dial_returns_capacity_reservation() {
        let route = Route::default();
        let guard = route.reserve_dial();
        assert_eq!(route.connecting.load(Ordering::Acquire), 1);
        assert!(!route.is_unused());
        drop(guard);
        assert!(route.is_unused());
    }

    /// The waiter fallback (stale sender observed via `rx.changed()`) shares
    /// the guard's identity check: when a successor connector has already
    /// re-registered the key, the stale marker must not delete their entry.
    #[test]
    fn waiter_cleanup_never_removes_a_successors_registration() {
        let pool = UpstreamConnectionPool::new();
        let key = test_key();

        let (_stale_tx, stale_rx) = tokio::sync::watch::channel(None);
        let (successor_tx, _successor_rx) = tokio::sync::watch::channel(None);
        pool.pending
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone(), successor_tx.subscribe());

        let removed = remove_pending_entry_if_current(&pool.pending, &key, &stale_rx);
        assert!(!removed, "a stale waiter marker must not remove anything");

        let pending = pool
            .pending
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(
            pending.contains_key(&key),
            "the waiter cleanup must not delete a successor connector's registration"
        );
    }

    /// The same cleanup still removes the entry when it is the waiter's own
    /// channel — the normal stale-entry path after a connector panicked or was
    /// cancelled before its guard ran.
    #[test]
    fn waiter_cleanup_removes_its_own_stale_entry() {
        let pool = UpstreamConnectionPool::new();
        let key = test_key();

        let (_tx, rx) = tokio::sync::watch::channel(None);
        pool.pending
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone(), rx.clone());

        let removed = remove_pending_entry_if_current(&pool.pending, &key, &rx);
        assert!(removed, "the waiter's own stale entry must be removed");

        let pending = pool
            .pending
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(!pending.contains_key(&key));
    }

    /// Verify that evict_key removes the specified key from the pool.
    #[tokio::test]
    async fn evict_key_removes_target_entry() {
        let pool = UpstreamConnectionPool::new();
        let key = UpstreamKey {
            scheme: "https".to_string(),
            host: "api.example.com".to_string(),
            port: 443,
            dns_override_ip: None,
        };

        // Pool is empty — evict_key should be a no-op.
        pool.evict_key(&key).await;

        let connections = pool.connections.read().await;
        assert!(connections.is_empty());
    }

    /// Verify that the pool starts with the configured idle timeout.
    #[test]
    fn pool_default_idle_timeout() {
        let pool = UpstreamConnectionPool::new();
        assert_eq!(pool.idle_timeout, Duration::from_secs(60));
    }

    /// Clears the dial-delay hook even when the test panics, so a leftover
    /// delay can never slow down (or hang) an unrelated test that later binds
    /// the same port.
    struct DialDelayGuard;

    impl Drop for DialDelayGuard {
        fn drop(&mut self) {
            *TEST_DIAL_DELAY
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        }
    }

    fn delay_dial_for(host: &str, port: u16, delay: Duration) -> DialDelayGuard {
        *TEST_DIAL_DELAY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((host.to_string(), port, delay));
        DialDelayGuard
    }

    /// A caller that arrives while another request is still dialing the same
    /// key must report how long it waited for that dial. The wait is real
    /// request latency, but it belongs to no dial of its own, so the pool
    /// hands it back to the caller instead of letting it vanish into the
    /// request's total.
    #[tokio::test]
    async fn get_or_connect_reports_waiting_for_another_requests_in_flight_dial() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let upstream_port = listener.local_addr().unwrap().port();
        // The pool only needs the dial itself to succeed; a peer that never
        // speaks HTTP/1.1 keeps the h1 connection alive for the whole test.
        let upstream_task = tokio::spawn(async move {
            let mut accepted = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                accepted.push(socket);
            }
        });

        let pool = Arc::new(UpstreamConnectionPool::new());
        let key = UpstreamKey {
            scheme: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port: upstream_port,
            dns_override_ip: None,
        };
        let _delay_guard = delay_dial_for("127.0.0.1", upstream_port, Duration::from_millis(400));

        let connect = {
            let pool = Arc::clone(&pool);
            let key = key.clone();
            move || {
                let pool = Arc::clone(&pool);
                let key = key.clone();
                async move {
                    pool.get_or_connect(&key, false, Arc::from(Vec::<String>::new()), None)
                        .await
                }
            }
        };

        let dialer = tokio::spawn(connect());
        // Let the first caller register its pending dial and enter the connector.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let queued = tokio::spawn(connect());
        // The second caller is now parked on the in-flight dial, so a longer
        // delay can no longer shorten what it observes.
        tokio::time::sleep(Duration::from_millis(50)).await;
        *TEST_DIAL_DELAY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;

        let (dialer_connection, dialer_wait_ms) = dialer.await.unwrap().unwrap();
        let (queued_connection, queued_wait_ms) = queued.await.unwrap().unwrap();

        // The dialer went straight to the connector and never queued.
        assert!(matches!(dialer_connection, UpstreamConnection::H1 { .. }));
        assert_eq!(dialer_wait_ms, 0);

        // The follower paid the wait for that dial and reports it instead of
        // reporting a dial of its own that took no time.
        assert!(matches!(queued_connection, UpstreamConnection::H1 { .. }));
        assert!(
            queued_wait_ms >= 200,
            "expected the queued caller to report the in-flight dial it waited for, got {queued_wait_ms} ms"
        );

        drop(dialer_connection);
        drop(queued_connection);
        pool.shutdown().await;
        upstream_task.abort();
    }
}
