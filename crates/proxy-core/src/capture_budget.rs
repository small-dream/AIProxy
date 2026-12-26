//! Byte-bounded capture queues.
//!
//! Capture is a side channel: it must never turn memory pressure in the
//! collector into a stall or OOM in the data path. The pre-existing channels
//! were bounded only by item count (`mpsc::channel(4096)`), while a single
//! `ProxySessionDetail` can carry fully decoded request + response bodies
//! (20 MiB wire / 64 MiB decompressed per side) and a `WsMessageData` can carry
//! a 20 MiB reassembled payload. This module adds a byte budget on top of the
//! item-count bound:
//!
//! - Producers reserve the captured payload's byte cost before sending.
//! - Pending (non-terminal) capture is best-effort `try_send` only; it never
//!   waits for budget or queue capacity on the forwarding path.
//! - Terminal sessions without a pending reservation may wait for budget/queue
//!   space up to [`TimeoutKind::CaptureSend`], then are dropped with a
//!   structured log instead of stalling the client response. A terminal for a
//!   pending record that was already admitted is guaranteed instead — see the
//!   invariant below.
//! - The receiver returns the reserved bytes once it takes a message. The
//!   sender keeps its permit until the enqueue future resolves, then
//!   `forget()`s it. On failure, timeout, or cancellation during the send the
//!   permit's `Drop` returns the bytes (tokio's `mpsc::Sender::send` is
//!   cancel-safe: a cancelled send has not enqueued its value).
//!
//! A budgeted sender with no receiver (not produced by `start_proxy_server`)
//! still eventually releases its bytes on timeout/drop. On server shutdown the
//! whole budget is dropped with the channel.
//!
//! ## Pending/terminal invariant (P0-3 residual)
//!
//! If a pending session capture for session id `S` is enqueued, a terminal
//! capture for `S` is guaranteed to be enqueued as well — unless the capture
//! channel is closed (there is no collector left that could persist either
//! record). Admitting a pending record therefore reserves, out of the shared
//! budget, everything its eventual terminal record needs:
//!
//! - A *terminal byte reserve* (a bounded fraction of the total budget) is
//!   taken from the shared byte pool when the pending record is admitted. WS
//!   frame captures and ordinary terminal records cannot consume it. When the
//!   terminal arrives, full bodies are admitted only if the shared pool can
//!   lend the difference immediately; otherwise the terminal is degraded
//!   deterministically (bodies first, then traces/heads/headers, finally
//!   oversized strings) until it fits the reserve. The terminal marker —
//!   `status_code > 0` or a `failure` — is always preserved, so the collector
//!   can never end up with a pending-only row.
//! - For servers started by [`crate::server`], one *session queue slot* is
//!   reserved for the terminal at pending admission, and every session-channel
//!   send must hold one slot permit before enqueueing (the underlying
//!   `mpsc` capacity equals the slot budget). The terminal for an admitted
//!   pending uses its held permit and is therefore always accepted by the
//!   channel, even when every other slot is occupied. The receiver returns one
//!   slot per message it takes. Non-reserved terminals may wait for a slot up
//!   to [`TimeoutKind::CaptureSend`] and are dropped when it expires, which is
//!   safe because no pending was admitted for them.
//!
//! Both reservations are released on every path (successful send, dropped
//! pending send, timeout/cancellation, closed channel, or duplicate terminal).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};

use crate::{BodyCaptureState, ProxySessionDetail, TimeoutKind};

/// Default total captured payload bytes admitted to the per-server capture
/// queues. Large enough for one maximum-size decoded Detail (request +
/// response; up to 2 × 64 MiB decoded) plus ordinary traffic; small enough
/// that a slow collector cannot let the queue mirror the 4096-item count cap
/// into multi-gigabyte memory growth.
pub(crate) const DEFAULT_CAPTURE_BYTE_BUDGET: usize = 256 * 1024 * 1024;

/// Capacity of the session capture channel created by `start_proxy_server`.
/// The matching [`CaptureBudget`] receives the same number of session queue
/// slot credits so queued messages can never exhaust the channel while a
/// reserved terminal is still owed.
pub(crate) const SESSION_CAPTURE_CHANNEL_CAPACITY: usize = 4096;

// A clear establishes a process-local boundary across old and replacement
// listeners. Each consumer chooses the minimum epoch it has committed. No
// database or wire format depends on this counter or on the wall clock.
static CAPTURE_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Smallest byte reserve that can always hold a fully degraded terminal
/// record (id + terminal marker + minimal summary; bodies/traces/headers
/// stripped). Kept well above the minimal record size, which is asserted by a
/// unit test, so degradation has a deterministic floor.
const MIN_TERMINAL_RESERVE_BYTES: usize = 8 * 1024;
/// Largest per-pending terminal reserve. Keeps many small in-flight requests
/// from locking up the whole shared budget while still covering a typical
/// metadata-only terminal (status, headers, summary, traces).
const MAX_TERMINAL_RESERVE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureSendMode {
    /// Pre-upstream / intermediate capture. Best effort, never waits.
    Pending,
    /// WebSocket frame capture. Byte-budget pressure drops immediately; a
    /// count-full channel retains the existing `WsCaptureSend` bounded wait so
    /// a slow collector never freezes frame forwarding indefinitely.
    Ws,
    /// Final session or error record. May wait for space up to
    /// [`TimeoutKind::CaptureSend`], then drops. A terminal whose pending
    /// record was admitted never drops: it uses the reserved queue slot and
    /// byte allowance taken at pending admission.
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CaptureSendFailure {
    Disconnected,
    QueueFull {
        bytes: usize,
    },
    BudgetExhausted {
        bytes: usize,
        limit: usize,
    },
    /// The pending record itself could fit, but there is not enough budget to
    /// also hold the terminal reserve that guarantees its completion, so the
    /// pending record is dropped up front instead of risking a ghost session.
    TerminalReserveUnavailable {
        bytes: usize,
        reserve: usize,
        limit: usize,
    },
    Oversized {
        bytes: usize,
        limit: usize,
    },
    TimedOut {
        bytes: usize,
    },
}

impl CaptureSendFailure {
    pub(crate) fn reason(&self) -> &'static str {
        match self {
            Self::Disconnected => "receiver_disconnected",
            Self::QueueFull { .. } => "capture_queue_full",
            Self::BudgetExhausted { .. } => "capture_budget_exhausted",
            Self::TerminalReserveUnavailable { .. } => "capture_terminal_reserve_unavailable",
            Self::Oversized { .. } => "capture_message_too_large",
            Self::TimedOut { .. } => "capture_send_timed_out",
        }
    }

    pub(crate) fn is_overflow(&self) -> bool {
        !matches!(self, Self::Disconnected)
    }
}

impl std::fmt::Display for CaptureSendFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disconnected => write!(f, "capture receiver disconnected"),
            Self::QueueFull { bytes } => {
                write!(f, "capture queue full while admitting {bytes} bytes")
            }
            Self::BudgetExhausted { bytes, limit } => {
                write!(
                    f,
                    "capture byte budget exhausted admitting {bytes}/{limit} bytes"
                )
            }
            Self::TerminalReserveUnavailable {
                bytes,
                reserve,
                limit,
            } => {
                write!(
                    f,
                    "capture terminal reserve unavailable for {bytes} pending / {reserve} reserve / {limit} limit bytes"
                )
            }
            Self::Oversized { bytes, limit } => {
                write!(f, "capture message size {bytes} exceeds budget {limit}")
            }
            Self::TimedOut { bytes } => {
                write!(f, "capture send timed out while admitting {bytes} bytes")
            }
        }
    }
}

/// How many bytes a pending admission must hold back for its terminal.
///
/// Proportional to the budget (1/8) so a small test/administrator budget still
/// leaves room for pending records, bounded above to leave most of a large
/// budget available to ordinary traffic, and never above half the budget so a
/// pending record can still be admitted alongside its reserve. Budgets so small
/// that the result falls below [`MIN_TERMINAL_RESERVE_BYTES`] never admit a
/// pending record (see [`send_pending_session`]).
fn terminal_reserve_for_limit(limit_bytes: usize) -> usize {
    let half = limit_bytes / 2;
    if half < MIN_TERMINAL_RESERVE_BYTES {
        return half;
    }
    (limit_bytes / 8).clamp(MIN_TERMINAL_RESERVE_BYTES, MAX_TERMINAL_RESERVE_BYTES)
}

/// Metadata retained independently of the byte-budgeted detail payload.
#[derive(Debug, Default, Clone, Copy)]
pub struct CaptureSessionMetadata {
    pub epoch: u64,
    /// True even when terminal degradation had to discard Rewrite/Map traces.
    pub rule_intervention: bool,
}

/// Queue-slot accounting for the session capture channel. `slots` starts with
/// one permit per channel slot; every queued session message owns one permit
/// (forgotten by the sender, returned by [`CaptureReceiver`] when it takes the
/// message), and an admitted pending record holds one extra permit for its
/// terminal record.
#[derive(Debug)]
struct SessionQueueAccount {
    slots: Arc<Semaphore>,
    // One entry per queued or still-pending session, released at terminal
    // dequeue. A terminal inherits its pending epoch even across a clear.
    sessions: Mutex<HashMap<String, CaptureSessionMetadata>>,
}

impl SessionQueueAccount {
    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, CaptureSessionMetadata>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn receive(&self, detail: &ProxySessionDetail) -> CaptureSessionMetadata {
        let mut sessions = self.sessions();
        let terminal = detail.summary.status_code != 0
            || detail.summary.failure.is_some()
            || detail.failure.is_some();
        let metadata = if terminal {
            sessions.remove(&detail.id)
        } else {
            sessions.get(&detail.id).copied()
        };
        metadata.unwrap_or_else(|| CaptureSessionMetadata {
            epoch: CAPTURE_EPOCH.load(Ordering::Acquire),
            rule_intervention: !detail.rewrite_traces.is_empty() || !detail.map_traces.is_empty(),
        })
    }
}

/// Clean up the epoch on failed admission, including cancellation while
/// waiting for the non-reserved terminal's queue slot.
struct SessionAdmission<'a> {
    queue: &'a SessionQueueAccount,
    id: String,
    sent: bool,
}

impl<'a> SessionAdmission<'a> {
    fn new(
        queue: &'a SessionQueueAccount,
        detail: &ProxySessionDetail,
        live_epoch: Option<u64>,
    ) -> Self {
        let mut sessions = queue.sessions();
        let rule_intervention = !detail.rewrite_traces.is_empty() || !detail.map_traces.is_empty();
        if let Some(metadata) = sessions.get_mut(&detail.id) {
            metadata.rule_intervention |= rule_intervention;
        } else {
            let epoch = live_epoch.unwrap_or_else(|| CAPTURE_EPOCH.load(Ordering::Acquire));
            sessions.insert(
                detail.id.clone(),
                CaptureSessionMetadata {
                    epoch,
                    rule_intervention,
                },
            );
        }
        Self {
            queue,
            id: detail.id.clone(),
            sent: false,
        }
    }
}

impl Drop for SessionAdmission<'_> {
    fn drop(&mut self) {
        if !self.sent {
            self.queue.sessions().remove(&self.id);
        }
    }
}

/// Byte and (when the budget has a session channel) queue-slot reservation
/// held for the terminal record of one admitted pending session.
#[derive(Debug)]
struct TerminalReservation {
    slot: Option<OwnedSemaphorePermit>,
    bytes: OwnedSemaphorePermit,
    reserve_bytes: usize,
}

/// Shared byte budget for one proxy server's capture channels.
#[derive(Debug)]
pub(crate) struct CaptureBudget {
    limit_bytes: usize,
    available: Arc<Semaphore>,
    terminal_reserve_bytes: usize,
    session_queue: Option<SessionQueueAccount>,
    /// Terminal reservations keyed by session id. A terminal send for an id
    /// present here consumes the reservation; all other terminals take the
    /// ordinary bounded path.
    reservations: Mutex<HashMap<String, TerminalReservation>>,
}

impl CaptureBudget {
    /// Budget without session queue-slot accounting. Only appropriate for raw
    /// in-crate test channels and the WS-only channel; production proxy
    /// servers use [`Self::with_session_channel`].
    #[cfg(test)]
    pub(crate) fn new(limit_bytes: usize) -> Self {
        Self::build(limit_bytes, None)
    }

    /// Budget for a server whose session capture channel has
    /// `session_channel_capacity` slots. Must match the `mpsc::channel`
    /// capacity passed to the receiver, and all session sends must go through
    /// [`send_session_capture`] so every enqueue consumes a slot permit.
    pub(crate) fn with_session_channel(
        limit_bytes: usize,
        session_channel_capacity: usize,
    ) -> Self {
        Self::build(limit_bytes, Some(session_channel_capacity.max(1)))
    }

    fn build(limit_bytes: usize, session_channel_capacity: Option<usize>) -> Self {
        // Semaphore permits are u32; make the limit safe for acquire_many.
        let limit_bytes = limit_bytes.min(u32::MAX as usize);
        Self {
            limit_bytes,
            available: Arc::new(Semaphore::new(limit_bytes)),
            terminal_reserve_bytes: terminal_reserve_for_limit(limit_bytes),
            session_queue: session_channel_capacity.map(|capacity| SessionQueueAccount {
                slots: Arc::new(Semaphore::new(capacity)),
                sessions: Mutex::new(HashMap::new()),
            }),
            reservations: Mutex::new(HashMap::new()),
        }
    }

    fn checked_bytes(&self, bytes: usize) -> Result<u32, CaptureSendFailure> {
        let bytes = bytes.max(1);
        if bytes > self.limit_bytes {
            return Err(CaptureSendFailure::Oversized {
                bytes,
                limit: self.limit_bytes,
            });
        }
        Ok(bytes as u32)
    }

    fn try_take(&self, bytes: usize) -> Result<OwnedSemaphorePermit, CaptureSendFailure> {
        let permit_bytes = self.checked_bytes(bytes)?;
        self.available
            .clone()
            .try_acquire_many_owned(permit_bytes)
            .map_err(|_| CaptureSendFailure::BudgetExhausted {
                bytes,
                limit: self.limit_bytes,
            })
    }

    async fn take(&self, bytes: usize) -> Result<OwnedSemaphorePermit, CaptureSendFailure> {
        let permit_bytes = self.checked_bytes(bytes)?;
        self.available
            .clone()
            .acquire_many_owned(permit_bytes)
            .await
            .map_err(|_| CaptureSendFailure::Disconnected)
    }

    fn release(&self, bytes: usize) {
        let bytes = bytes.max(1).min(self.limit_bytes);
        if bytes > 0 {
            self.available.add_permits(bytes);
        }
    }

    fn reservations(&self) -> std::sync::MutexGuard<'_, HashMap<String, TerminalReservation>> {
        self.reservations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn take_reservation(&self, session_id: &str) -> Option<TerminalReservation> {
        self.reservations().remove(session_id)
    }

    fn insert_reservation(
        &self,
        session_id: String,
        reservation: TerminalReservation,
    ) -> Option<TerminalReservation> {
        self.reservations().insert(session_id, reservation)
    }

    fn remove_reservation(&self, session_id: &str) -> Option<TerminalReservation> {
        self.reservations().remove(session_id)
    }

    #[cfg(test)]
    pub(crate) fn available_bytes(&self) -> usize {
        self.available.available_permits()
    }

    #[cfg(test)]
    pub(crate) fn pending_reservation_count(&self) -> usize {
        self.reservations().len()
    }

    #[cfg(test)]
    pub(crate) fn session_slots_available(&self) -> Option<usize> {
        self.session_queue
            .as_ref()
            .map(|queue| queue.slots.available_permits())
    }

    /// Test helper: take every byte currently available in the shared pool and
    /// keep it reserved until the returned permit is dropped. Used to simulate
    /// other capture traffic consuming the non-reserved part of the budget.
    #[cfg(test)]
    pub(crate) fn hold_available_bytes_for_test(&self) -> Option<OwnedSemaphorePermit> {
        let available = self.available.available_permits();
        if available == 0 {
            return None;
        }
        self.try_take(available).ok()
    }
}

/// Adapter around the raw capture receiver that releases the byte budget when
/// a message leaves the queue. The public surface intentionally mirrors the
/// two `mpsc::Receiver` methods used by the Tauri collector and tests.
pub struct CaptureReceiver<T> {
    receiver: mpsc::Receiver<T>,
    budget: Option<Arc<CaptureBudget>>,
    cost: fn(&T) -> usize,
    /// Only the session receiver returns session queue slots; the WS receiver
    /// shares the byte budget but uses a separate, unaccounted channel.
    session_metadata: Option<fn(&SessionQueueAccount, &T) -> CaptureSessionMetadata>,
}

impl<T> std::fmt::Debug for CaptureReceiver<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CaptureReceiver")
            .field("budget_limited", &self.budget.is_some())
            .finish_non_exhaustive()
    }
}

impl<T> CaptureReceiver<T> {
    pub(crate) fn new(
        receiver: mpsc::Receiver<T>,
        budget: Option<Arc<CaptureBudget>>,
        cost: fn(&T) -> usize,
    ) -> Self {
        Self {
            receiver,
            budget,
            cost,
            session_metadata: None,
        }
    }
}

impl CaptureReceiver<ProxySessionDetail> {
    /// Advance the epoch before clearing. Only adopt the returned minimum
    /// epoch after a successful commit, so failed clears lose no captures.
    pub fn begin_clear() -> u64 {
        CAPTURE_EPOCH.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn current_epoch() -> u64 {
        CAPTURE_EPOCH.load(Ordering::Acquire)
    }

    /// Receiver for the proxy server's session capture channel. Each message
    /// taken returns one session queue slot to the budget, matching the slot
    /// `send_session_capture` acquired before enqueueing it. The budget must
    /// have been built with [`CaptureBudget::with_session_channel`] using the
    /// same capacity as the channel.
    pub(crate) fn new_session(
        receiver: mpsc::Receiver<ProxySessionDetail>,
        budget: Option<Arc<CaptureBudget>>,
        cost: fn(&ProxySessionDetail) -> usize,
    ) -> Self {
        Self {
            receiver,
            budget,
            cost,
            session_metadata: Some(SessionQueueAccount::receive),
        }
    }

    pub async fn recv_with_epoch(&mut self) -> Option<(u64, ProxySessionDetail)> {
        let (metadata, message) = self.recv_with_metadata().await?;
        Some((metadata.epoch, message))
    }

    pub fn try_recv_with_epoch(
        &mut self,
    ) -> Result<(u64, ProxySessionDetail), mpsc::error::TryRecvError> {
        let (metadata, message) = self.try_recv_with_metadata()?;
        Ok((metadata.epoch, message))
    }

    pub async fn recv_with_metadata(
        &mut self,
    ) -> Option<(CaptureSessionMetadata, ProxySessionDetail)> {
        let message = self.receiver.recv().await?;
        Some((self.release(&message), message))
    }

    pub fn try_recv_with_metadata(
        &mut self,
    ) -> Result<(CaptureSessionMetadata, ProxySessionDetail), mpsc::error::TryRecvError> {
        let message = self.receiver.try_recv()?;
        Ok((self.release(&message), message))
    }
}

impl<T> CaptureReceiver<T> {
    fn release(&self, message: &T) -> CaptureSessionMetadata {
        if let Some(budget) = &self.budget {
            budget.release((self.cost)(message));
            if let Some(metadata) = self.session_metadata
                && let Some(queue) = &budget.session_queue
            {
                queue.slots.add_permits(1);
                return metadata(queue, message);
            }
        }
        CaptureSessionMetadata::default()
    }

    pub async fn recv(&mut self) -> Option<T> {
        let message = self.receiver.recv().await?;
        self.release(&message);
        Some(message)
    }

    pub fn try_recv(&mut self) -> Result<T, mpsc::error::TryRecvError> {
        let message = self.receiver.try_recv()?;
        self.release(&message);
        Ok(message)
    }

    /// Stop accepting new messages. Already queued messages remain drainable;
    /// drop-time budget release is irrelevant once the channel is closing.
    pub fn close(&mut self) {
        self.receiver.close();
    }

    /// Number of messages currently queued (mirrors `mpsc::Receiver::len`).
    pub fn len(&self) -> usize {
        self.receiver.len()
    }

    pub fn is_empty(&self) -> bool {
        self.receiver.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn available_budget_bytes(&self) -> Option<usize> {
        self.budget.as_ref().map(|budget| budget.available_bytes())
    }
}

/// Captured payload bytes for a session detail. `resident_memory_bytes_estimate`
/// already accounts for the in-memory body `Arc` allocations and header/string
/// capacities; counting the detail once is enough because pending and final
/// details own distinct clones of their bodies.
pub(crate) fn capture_cost_session(detail: &ProxySessionDetail) -> usize {
    detail.resident_memory_bytes_estimate()
}

#[allow(dead_code)] // wired when the WS relay capture budget lands
/// Captured payload bytes for a WebSocket message.
pub(crate) fn capture_cost_ws_message(message: &crate::ws::WsMessageData) -> usize {
    std::mem::size_of::<crate::ws::WsMessageData>()
        + message.id.capacity()
        + message.session_id.capacity()
        + message.direction.capacity()
        + message.timestamp.capacity()
        + message.opcode.capacity()
        + message.payload_text.as_ref().map_or(0, String::capacity)
}

pub(crate) fn capture_send_wait() -> Duration {
    crate::timeout_for(TimeoutKind::CaptureSend)
}

/// Send a capture message through a byte-budgeted queue.
///
/// `budget == None` preserves the historical blocking send for in-crate unit
/// tests that build raw channels; every server created by
/// `start_proxy_server*` supplies a budget, so production always takes this
/// module's admission path.
///
/// This generic entry point is used by WebSocket frame capture (and raw unit
/// tests). Session details go through [`send_session_capture`], which adds the
/// pending/terminal reservation invariant.
pub(crate) async fn send_capture<T>(
    sender: &mpsc::Sender<T>,
    budget: Option<&CaptureBudget>,
    value: T,
    cost: usize,
    mode: CaptureSendMode,
) -> Result<(), CaptureSendFailure> {
    let Some(budget) = budget else {
        if mode == CaptureSendMode::Ws {
            let wait = crate::timeout_for(TimeoutKind::WsCaptureSend);
            return match tokio::time::timeout(wait, sender.send(value)).await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(_)) => Err(CaptureSendFailure::Disconnected),
                Err(_) => Err(CaptureSendFailure::TimedOut { bytes: cost.max(1) }),
            };
        }
        return sender
            .send(value)
            .await
            .map_err(|_| CaptureSendFailure::Disconnected);
    };

    let wait = if mode == CaptureSendMode::Ws {
        crate::timeout_for(TimeoutKind::WsCaptureSend)
    } else {
        capture_send_wait()
    };
    let value_bytes = cost.max(1);

    if mode == CaptureSendMode::Pending {
        let permit = budget.try_take(cost)?;
        return match sender.try_send(value) {
            Ok(()) => {
                // The message is enqueued; ownership of the byte quota moves to
                // the receiver (which releases it on `recv`). If the receiver
                // already ran, the semaphore now has the bytes back and
                // forgetting this permit leaves that count unchanged.
                permit.forget();
                Ok(())
            }
            // `permit` drops here, returning the reserved bytes.
            Err(mpsc::error::TrySendError::Full(_)) => {
                Err(CaptureSendFailure::QueueFull { bytes: value_bytes })
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err(CaptureSendFailure::Disconnected),
        };
    }

    if mode == CaptureSendMode::Ws {
        // Capture of WS frames must never wait on byte budget: if the budget
        // is exhausted (or the frame itself is oversized) drop immediately.
        let permit = budget.try_take(cost)?;
        let deadline = tokio::time::Instant::now() + wait;
        return match tokio::time::timeout_at(deadline, sender.send(value)).await {
            Ok(Ok(())) => {
                permit.forget();
                Ok(())
            }
            // The future timed out or was cancelled before enqueueing; the
            // local permit is dropped on return and returns the bytes.
            Ok(Err(_)) => Err(CaptureSendFailure::Disconnected),
            Err(_) => Err(CaptureSendFailure::TimedOut { bytes: value_bytes }),
        };
    }

    let deadline = tokio::time::Instant::now() + wait;
    let permit = match tokio::time::timeout_at(deadline, budget.take(cost)).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(error)) => return Err(error),
        Err(_) => return Err(CaptureSendFailure::TimedOut { bytes: value_bytes }),
    };

    match tokio::time::timeout_at(deadline, sender.send(value)).await {
        Ok(Ok(())) => {
            permit.forget();
            Ok(())
        }
        // Failure/timeout/cancellation: `permit` drops with this future and
        // returns the bytes. `mpsc::Sender::send` is cancel-safe, so no value
        // was enqueued on the timeout/cancel path.
        Ok(Err(_)) => Err(CaptureSendFailure::Disconnected),
        Err(_) => Err(CaptureSendFailure::TimedOut { bytes: value_bytes }),
    }
}

/// Send a session detail through the capture queue while maintaining the
/// pending/terminal invariant:
///
/// - `Pending`: best-effort `try_send`; when admitted, byte budget and a
///   session queue slot are reserved for the eventual terminal.
/// - `Terminal`: consumes the reservation for `detail.id` if one exists, in
///   which case the record is guaranteed to be enqueued (degraded to fit the
///   byte reserve if needed). Otherwise the ordinary bounded terminal path
///   applies.
pub(crate) async fn send_session_capture(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: Option<&CaptureBudget>,
    detail: ProxySessionDetail,
    mode: CaptureSendMode,
) -> Result<(), CaptureSendFailure> {
    send_session_capture_with_epoch(sender, budget, detail, mode, None).await
}

/// A live gRPC timeline is registered just before its pending summary. Both
/// must stay on the same side of a clear even if it starts between those steps.
pub(crate) async fn send_session_capture_with_epoch(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: Option<&CaptureBudget>,
    detail: ProxySessionDetail,
    mode: CaptureSendMode,
    live_epoch: Option<u64>,
) -> Result<(), CaptureSendFailure> {
    let Some(budget) = budget else {
        let cost = capture_cost_session(&detail);
        return send_capture(sender, None, detail, cost, mode).await;
    };
    let mut admission = budget
        .session_queue
        .as_ref()
        .map(|queue| SessionAdmission::new(queue, &detail, live_epoch));
    let result = match mode {
        CaptureSendMode::Pending => send_pending_session(sender, budget, detail),
        CaptureSendMode::Terminal => send_terminal_session(sender, budget, detail).await,
        CaptureSendMode::Ws => {
            let cost = capture_cost_session(&detail);
            send_capture(sender, Some(budget), detail, cost, mode).await
        }
    };
    if let Some(admission) = &mut admission {
        admission.sent = result.is_ok();
    }
    result
}

/// Best-effort admission of a pending session record.
///
/// Never waits: byte permits and session queue slots are acquired with `try_*`
/// only. When the pending record is enqueued, the terminal byte reserve and
/// queue slot stay parked in the budget's reservation map keyed by session id
/// until the terminal send consumes them.
fn send_pending_session(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: &CaptureBudget,
    detail: ProxySessionDetail,
) -> Result<(), CaptureSendFailure> {
    let cost = capture_cost_session(&detail);
    let value_bytes = cost.max(1);
    let reserve_bytes = budget.terminal_reserve_bytes;
    if reserve_bytes < MIN_TERMINAL_RESERVE_BYTES {
        return Err(CaptureSendFailure::TerminalReserveUnavailable {
            bytes: value_bytes,
            reserve: reserve_bytes,
            limit: budget.limit_bytes,
        });
    }

    // Reserve the terminal's byte allowance first. A pending record is only
    // admitted when its eventual terminal can fit in the budget even if every
    // other byte is consumed afterwards.
    let terminal_bytes = match budget.try_take(reserve_bytes) {
        Ok(permit) => permit,
        Err(CaptureSendFailure::BudgetExhausted { limit, .. }) => {
            return Err(CaptureSendFailure::TerminalReserveUnavailable {
                bytes: value_bytes,
                reserve: reserve_bytes,
                limit,
            });
        }
        Err(other) => return Err(other),
    };
    let pending_bytes = budget.try_take(cost)?;

    // Reserve two queue slots: one for the pending record itself and one for
    // its terminal. Both are `try_acquire` so admission never waits.
    let (pending_slot, terminal_slot) = match &budget.session_queue {
        Some(queue) => {
            let pending_slot = queue
                .slots
                .clone()
                .try_acquire_owned()
                .map_err(|_| CaptureSendFailure::QueueFull { bytes: value_bytes })?;
            let terminal_slot = queue
                .slots
                .clone()
                .try_acquire_owned()
                .map_err(|_| CaptureSendFailure::QueueFull { bytes: value_bytes })?;
            (Some(pending_slot), Some(terminal_slot))
        }
        None => (None, None),
    };

    let session_id = detail.id.clone();
    if let Some(stale) = budget.insert_reservation(
        session_id.clone(),
        TerminalReservation {
            slot: terminal_slot,
            bytes: terminal_bytes,
            reserve_bytes,
        },
    ) {
        // A duplicate pending for one session id is a programming error. Drop
        // the stale reservation's permits (releasing them back to the pools);
        // the older pending's terminal will fall back to the ordinary path.
        tracing::warn!(
            event = "capture_duplicate_pending_reservation",
            session_id = %session_id,
            "capture_duplicate_pending_reservation"
        );
        drop(stale);
    }

    match sender.try_send(detail) {
        Ok(()) => {
            // Ownership of the pending record's byte quota and queue slot moves
            // to the receiver, which releases both when it takes the message.
            pending_bytes.forget();
            if let Some(slot) = pending_slot {
                slot.forget();
            }
            Ok(())
        }
        Err(mpsc::error::TrySendError::Full(_)) => {
            // Nothing was enqueued: drop the terminal reservation (releasing
            // its byte and slot permits) and return the pending permits.
            budget.remove_reservation(&session_id);
            Err(CaptureSendFailure::QueueFull { bytes: value_bytes })
        }
        Err(mpsc::error::TrySendError::Closed(_)) => {
            budget.remove_reservation(&session_id);
            Err(CaptureSendFailure::Disconnected)
        }
    }
}

async fn send_terminal_session(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: &CaptureBudget,
    detail: ProxySessionDetail,
) -> Result<(), CaptureSendFailure> {
    if let Some(reservation) = budget.take_reservation(&detail.id) {
        return send_reserved_terminal(sender, budget, detail, reservation).await;
    }
    send_terminal_without_reservation(sender, budget, detail).await
}

/// Guaranteed terminal send for a session whose pending record was admitted.
///
/// Never waits for byte budget: if the full detail does not fit in the parked
/// reserve and the shared pool cannot lend the difference with `try_take`, the
/// detail is degraded to fit the reserve. The queue slot was parked at pending
/// admission, so `try_send` cannot observe a full channel under slot
/// accounting. The only failure mode left is a closed receiver (no collector).
async fn send_reserved_terminal(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: &CaptureBudget,
    mut detail: ProxySessionDetail,
    reservation: TerminalReservation,
) -> Result<(), CaptureSendFailure> {
    let TerminalReservation {
        slot,
        bytes: reserved_bytes,
        reserve_bytes,
    } = reservation;

    // The whole point of the reservation is to leave a terminal state; a
    // defective caller must not turn it into another pending-looking record.
    ensure_terminal_marker(&mut detail);

    let full_cost = capture_cost_session(&detail);
    let (detail, cost, extra_bytes) = if full_cost <= reserve_bytes {
        (detail, full_cost, None)
    } else {
        match budget.try_take(full_cost - reserve_bytes) {
            Ok(extra) => (detail, full_cost, Some(extra)),
            Err(_) => {
                let degraded = degrade_terminal_detail(detail, reserve_bytes);
                let cost = capture_cost_session(&degraded);
                tracing::debug!(
                    event = "capture_terminal_degraded",
                    reason = "terminal_reserve_bytes_insufficient_for_full_detail",
                    reserve_bytes,
                    original_bytes = full_cost,
                    degraded_bytes = cost,
                    "capture_terminal_degraded"
                );
                (degraded, cost, None)
            }
        }
    };
    debug_assert!(cost <= reserve_bytes || extra_bytes.is_some());
    if extra_bytes.is_none() && cost > reserve_bytes {
        // `degrade_terminal_detail` ends with `minimal_terminal_detail`, whose
        // resident size is asserted well below MIN_TERMINAL_RESERVE_BYTES by a
        // unit test. This branch only guards against a future struct-field
        // growth outpacing that constant: fail loudly instead of sending a
        // record larger than the reserve (which would corrupt byte accounting).
        tracing::error!(
            event = "capture_terminal_degrade_exceeded_reserve",
            cost,
            reserve_bytes,
            "degraded terminal still exceeds its byte reserve"
        );
        return Err(CaptureSendFailure::Oversized {
            bytes: cost,
            limit: reserve_bytes,
        });
    }

    match sender.try_send(detail) {
        Ok(()) => {
            if let Some(extra) = extra_bytes {
                extra.forget();
            }
            reserved_bytes.forget();
            // Return the unused part of the reserve immediately; the receiver
            // returns `cost` when it takes the message.
            let unused = reserve_bytes.saturating_sub(cost);
            if unused > 0 {
                budget.available.add_permits(unused);
            }
            if let Some(slot) = slot {
                slot.forget();
            }
            Ok(())
        }
        Err(mpsc::error::TrySendError::Full(detail)) => {
            // Unreachable with session slot accounting (the parked slot keeps
            // the channel below capacity). Retain a bounded fallback so an
            // accounting bug cannot silently lose the only terminal record.
            tracing::warn!(
                event = "capture_reserved_terminal_queue_full",
                reserve_bytes,
                "reserved terminal found a full capture queue despite slot accounting"
            );
            let wait = capture_send_wait();
            let deadline = tokio::time::Instant::now() + wait;
            match tokio::time::timeout_at(deadline, sender.send(detail)).await {
                Ok(Ok(())) => {
                    if let Some(extra) = extra_bytes {
                        extra.forget();
                    }
                    reserved_bytes.forget();
                    let unused = reserve_bytes.saturating_sub(cost);
                    if unused > 0 {
                        budget.available.add_permits(unused);
                    }
                    if let Some(slot) = slot {
                        slot.forget();
                    }
                    Ok(())
                }
                Ok(Err(_)) => Err(CaptureSendFailure::Disconnected),
                Err(_) => Err(CaptureSendFailure::TimedOut { bytes: cost.max(1) }),
            }
        }
        Err(mpsc::error::TrySendError::Closed(_)) => Err(CaptureSendFailure::Disconnected),
    }
}

/// Bounded terminal send for a session that never had an admitted pending
/// record (CONNECT failures, stage-1 rejections, WS errors, dropped pending
/// admissions, ...). It may wait up to [`TimeoutKind::CaptureSend`] for byte
/// budget and a session queue slot; timing out is safe here because no pending
/// record exists to be left behind.
async fn send_terminal_without_reservation(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: &CaptureBudget,
    detail: ProxySessionDetail,
) -> Result<(), CaptureSendFailure> {
    let cost = capture_cost_session(&detail);
    let value_bytes = cost.max(1);
    let deadline = tokio::time::Instant::now() + capture_send_wait();

    let permit = match tokio::time::timeout_at(deadline, budget.take(cost)).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(error)) => return Err(error),
        Err(_) => return Err(CaptureSendFailure::TimedOut { bytes: value_bytes }),
    };

    let slot = match &budget.session_queue {
        Some(queue) => {
            match tokio::time::timeout_at(deadline, queue.slots.clone().acquire_owned()).await {
                Ok(Ok(slot)) => Some(slot),
                Ok(Err(_)) => return Err(CaptureSendFailure::Disconnected),
                Err(_) => return Err(CaptureSendFailure::TimedOut { bytes: value_bytes }),
            }
        }
        None => None,
    };

    let result = match sender.try_send(detail) {
        Ok(()) => Ok(()),
        Err(mpsc::error::TrySendError::Full(detail)) => {
            // With slot accounting the channel cannot be full; raw test
            // channels without slot accounting still get the historical
            // bounded wait.
            match tokio::time::timeout_at(deadline, sender.send(detail)).await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(_)) => Err(CaptureSendFailure::Disconnected),
                Err(_) => Err(CaptureSendFailure::TimedOut { bytes: value_bytes }),
            }
        }
        Err(mpsc::error::TrySendError::Closed(_)) => Err(CaptureSendFailure::Disconnected),
    };
    if result.is_ok() {
        permit.forget();
        if let Some(slot) = slot {
            slot.forget();
        }
    }
    result
}

/// A reserved terminal must always close the exact pending row it belongs to
/// and be distinguishable from it: the collector keys the summary row on
/// `summary.id`, and treats a record with status 0 and no failure as still
/// pending. Normalize the id/failure mirrors and, if a future call site forgets
/// to set a status or failure, add an explicit terminal failure marker.
fn ensure_terminal_marker(detail: &mut ProxySessionDetail) {
    detail.summary.id = detail.id.clone();
    if detail.failure.is_none() {
        detail.failure = detail.summary.failure.clone();
    }
    if detail.summary.failure.is_none() {
        detail.summary.failure = detail.failure.clone();
    }
    let marked = detail.summary.status_code > 0
        || detail.failure.is_some()
        || detail.summary.failure.is_some();
    if !marked {
        detail.set_failure(Some(crate::SessionFailure::proxy(
            "capture_terminal_unmarked",
            "The terminal capture carried neither a status code nor a failure; it was marked as a terminal proxy internal error.",
        )));
    }
}

fn truncate_utf8(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    *value = value[..end].to_string();
}

fn short_string(value: &str, max_bytes: usize) -> String {
    let mut owned = value.to_string();
    truncate_utf8(&mut owned, max_bytes);
    owned
}

/// Deterministically shrink a terminal detail until it fits `reserve_bytes`.
///
/// The session id is never touched so the collector upserts the same row as the
/// pending record. The terminal marker (`status_code` / `failure`) is kept
/// throughout; only payload and auxiliary metadata are discarded.
fn degrade_terminal_detail(
    mut detail: ProxySessionDetail,
    reserve_bytes: usize,
) -> ProxySessionDetail {
    if capture_cost_session(&detail) <= reserve_bytes {
        return detail;
    }

    // 1. Bodies are the largest and least essential part: a terminal summary
    //    with status/failure is what closes the pending record. Record that a
    //    body existed but was discarded so decoders can tell a budget drop
    //    apart from a confirmed empty body. Directions without a body are left
    //    untouched; the persistence layer fills those from the terminal state.
    if detail.request_body.is_some() {
        detail.request_body_state = Some(BodyCaptureState::Dropped);
    }
    if detail.response_body.is_some() {
        detail.response_body_state = Some(BodyCaptureState::Dropped);
    }
    detail.request_body = None;
    detail.response_body = None;
    if capture_cost_session(&detail) <= reserve_bytes {
        return detail;
    }

    // 2. Rule traces and trailers.
    detail.map_traces = Vec::new();
    detail.rewrite_traces = Vec::new();
    detail.script_traces = Vec::new();
    detail.throttle_traces = Vec::new();
    detail.trailers = None;
    if capture_cost_session(&detail) <= reserve_bytes {
        return detail;
    }

    // 3. Raw heads, cookies, query parameters, TLS metadata, headers. Headers
    //    can be arbitrarily large (up to the header-size ceiling), so they go
    //    before the final string truncation pass.
    detail.raw_request_head = None;
    detail.raw_response_head = None;
    detail.cookies = Vec::new();
    detail.query_params = Vec::new();
    detail.server_ip = None;
    detail.tls_cipher_suite = None;
    detail.tls_protocol = None;
    if capture_cost_session(&detail) <= reserve_bytes {
        return detail;
    }
    detail.request_headers = Vec::new();
    detail.response_headers = Vec::new();
    if capture_cost_session(&detail) <= reserve_bytes {
        return detail;
    }

    // 4. Oversized strings (long URLs, failure messages, ...).
    truncate_detail_strings(&mut detail, 256);
    if capture_cost_session(&detail) <= reserve_bytes {
        return detail;
    }

    // 5. Last resort: rebuild the smallest record that still carries the
    //    session id and terminal marker.
    minimal_terminal_detail(&detail)
}

fn truncate_detail_strings(detail: &mut ProxySessionDetail, max_bytes: usize) {
    // Never truncate `id` / `summary.id`: the terminal must keep the exact
    // session id of the pending record it closes.
    for value in [
        &mut detail.client_address,
        &mut detail.server_ip,
        &mut detail.tls_cipher_suite,
        &mut detail.tls_protocol,
        &mut detail.timing_source,
    ] {
        if let Some(value) = value.as_mut() {
            truncate_utf8(value, max_bytes);
        }
    }
    for value in [
        &mut detail.summary.method,
        &mut detail.summary.host,
        &mut detail.summary.path,
        &mut detail.summary.protocol,
        &mut detail.summary.scheme,
        &mut detail.summary.http_version,
        &mut detail.summary.transport_protocol,
        &mut detail.summary.application_protocol,
        &mut detail.summary.url,
    ] {
        truncate_utf8(value, max_bytes);
    }
    if let Some(mime) = detail.summary.response_mime_type.as_mut() {
        truncate_utf8(mime, max_bytes);
    }
    if let Some(failure) = detail.failure.as_mut() {
        truncate_utf8(&mut failure.origin, 32);
        truncate_utf8(&mut failure.kind, 64);
        truncate_utf8(&mut failure.message, max_bytes);
    }
    if let Some(failure) = detail.summary.failure.as_mut() {
        truncate_utf8(&mut failure.origin, 32);
        truncate_utf8(&mut failure.kind, 64);
        truncate_utf8(&mut failure.message, max_bytes);
    }
    if detail.failure.is_some() {
        detail.summary.failure = detail.failure.clone();
    }
}

/// Rebuild a terminal record with only the identity, terminal marker and a few
/// short display fields. The returned record's estimated resident size is well
/// below [`MIN_TERMINAL_RESERVE_BYTES`] (asserted by unit tests), so a reserved
/// terminal can always be made to fit its reserve.
fn minimal_terminal_detail(source: &ProxySessionDetail) -> ProxySessionDetail {
    const SHORT: usize = 64;
    const URL: usize = 128;
    let failure = source
        .failure
        .clone()
        .or_else(|| source.summary.failure.clone())
        .map(|mut failure| {
            truncate_utf8(&mut failure.origin, 32);
            truncate_utf8(&mut failure.kind, 64);
            truncate_utf8(&mut failure.message, 128);
            failure
        });
    let summary_failure = failure.clone().or_else(|| source.summary.failure.clone());
    ProxySessionDetail {
        client_address: None,
        cookies: Vec::new(),
        id: source.id.clone(),
        query_params: Vec::new(),
        raw_request_head: None,
        raw_response_head: None,
        request_body: None,
        request_body_state: source.request_body_state,
        request_headers: Vec::new(),
        response_body: None,
        response_body_state: source.response_body_state,
        response_headers: Vec::new(),
        map_traces: Vec::new(),
        rewrite_traces: Vec::new(),
        server_ip: None,
        tls_cipher_suite: None,
        tls_protocol: None,
        summary: crate::ProxySessionSummary {
            // Always key the summary row on the same id as the detail row and
            // the pending reservation, even if a malformed source disagrees.
            id: source.id.clone(),
            method: short_string(&source.summary.method, SHORT),
            host: short_string(&source.summary.host, SHORT),
            path: short_string(&source.summary.path, SHORT),
            protocol: short_string(&source.summary.protocol, SHORT),
            scheme: short_string(&source.summary.scheme, SHORT),
            http_version: short_string(&source.summary.http_version, SHORT),
            transport_protocol: short_string(&source.summary.transport_protocol, SHORT),
            application_protocol: short_string(&source.summary.application_protocol, SHORT),
            started_at: source.summary.started_at.clone(),
            finished_at: source.summary.finished_at.clone(),
            duration_ms: source.summary.duration_ms,
            size_bytes: source.summary.size_bytes,
            status_code: source.summary.status_code,
            url: short_string(&source.summary.url, URL),
            response_mime_type: source
                .summary
                .response_mime_type
                .as_deref()
                .map(|mime| short_string(mime, SHORT)),
            failure: summary_failure,
        },
        script_traces: Vec::new(),
        throttle_traces: Vec::new(),
        timing: source.timing.clone(),
        timing_source: None,
        trailers: None,
        h2_stream_id: None,
        via_upstream_proxy: None,
        failure,
    }
}

/// Log a dropped or failed capture send at the level appropriate to the
/// failure. Normal disconnects stay at debug; overflow conditions are warning
/// so a slow collector is diagnosable instead of silently losing sessions.
pub(crate) fn log_capture_send_result(event: &'static str, result: Result<(), CaptureSendFailure>) {
    if let Err(error) = result {
        let details = format!("{error}");
        if error.is_overflow() {
            tracing::warn!(
                event,
                reason = error.reason(),
                error = %details,
                "capture_send_dropped"
            );
        } else {
            tracing::debug!(
                event,
                reason = error.reason(),
                error = %details,
                "capture_send_dropped"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{sleep, timeout, Instant};

    #[tokio::test]
    async fn receiver_releases_budget_on_recv_and_try_recv() {
        let budget = Arc::new(CaptureBudget::new(100));
        let (sender, receiver) = mpsc::channel::<u32>(4);
        let mut rx =
            CaptureReceiver::new(receiver, Some(Arc::clone(&budget)), |v: &u32| *v as usize);

        send_capture(&sender, Some(&budget), 90, 90, CaptureSendMode::Terminal)
            .await
            .unwrap();
        assert_eq!(budget.available_bytes(), 10);
        assert_eq!(
            timeout(Duration::from_millis(50), rx.recv()).await.unwrap(),
            Some(90)
        );
        assert_eq!(budget.available_bytes(), 100);

        send_capture(&sender, Some(&budget), 20, 20, CaptureSendMode::Terminal)
            .await
            .unwrap();
        assert_eq!(rx.try_recv().unwrap(), 20);
        assert_eq!(budget.available_bytes(), 100);
    }

    #[tokio::test]
    async fn pending_send_never_waits_for_budget_or_queue() {
        let budget = Arc::new(CaptureBudget::new(100));
        let (sender, receiver) = mpsc::channel::<u32>(1);
        let _keep_alive = receiver;

        send_capture(&sender, Some(&budget), 1, 80, CaptureSendMode::Pending)
            .await
            .unwrap();
        // Queue is full: pending admission returns immediately.
        let started = Instant::now();
        let error = send_capture(&sender, Some(&budget), 2, 1, CaptureSendMode::Pending)
            .await
            .unwrap_err();
        assert!(matches!(error, CaptureSendFailure::QueueFull { .. }));
        assert!(started.elapsed() < Duration::from_millis(50));

        // Drain the only item, refill budget with a cheap item, then exhaust
        // the byte budget while the queue still has room.
        let (sender2, receiver2) = mpsc::channel::<u32>(4);
        let budget2 = Arc::new(CaptureBudget::new(100));
        let mut rx2 =
            CaptureReceiver::new(receiver2, Some(Arc::clone(&budget2)), |v: &u32| *v as usize);
        send_capture(&sender2, Some(&budget2), 80, 80, CaptureSendMode::Pending)
            .await
            .unwrap();
        let started = Instant::now();
        let error = send_capture(&sender2, Some(&budget2), 11, 30, CaptureSendMode::Pending)
            .await
            .unwrap_err();
        assert!(matches!(error, CaptureSendFailure::BudgetExhausted { .. }));
        assert!(started.elapsed() < Duration::from_millis(50));
        assert_eq!(rx2.recv().await, Some(80));
        assert_eq!(budget2.available_bytes(), 100);
    }

    #[tokio::test]
    async fn terminal_send_is_bounded_when_budget_is_exhausted() {
        // All CaptureSend override tests share the process-wide override
        // slot; serialize them so a leaked value from one test cannot change
        // another test's timing window.
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard =
            crate::override_timeout_for_test(TimeoutKind::CaptureSend, Duration::from_millis(30));
        let budget = Arc::new(CaptureBudget::new(100));
        let (sender, receiver) = mpsc::channel::<u32>(4);
        let _keep_alive = receiver;

        send_capture(&sender, Some(&budget), 1, 100, CaptureSendMode::Terminal)
            .await
            .unwrap();
        let started = Instant::now();
        let error = send_capture(&sender, Some(&budget), 2, 10, CaptureSendMode::Terminal)
            .await
            .unwrap_err();
        assert!(matches!(error, CaptureSendFailure::TimedOut { .. }));
        assert!(started.elapsed() >= Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(budget.available_bytes(), 0);
    }

    #[tokio::test]
    async fn cancelled_terminal_send_returns_reserved_bytes() {
        // The outer cancellation window (10ms) must stay shorter than the
        // terminal wait no matter what parallel tests do to the process-wide
        // CaptureSend override slot: pin the wait explicitly and serialize
        // with the other CaptureSend override tests.
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard =
            crate::override_timeout_for_test(TimeoutKind::CaptureSend, Duration::from_millis(30));
        let budget = Arc::new(CaptureBudget::new(100));
        let (sender, mut receiver) = mpsc::channel::<u32>(1);
        // Fill the queue without using the budget so the next terminal send
        // reserves bytes and then waits for queue capacity.
        sender.try_send(1).unwrap();
        let send_result = tokio::time::timeout(
            Duration::from_millis(10),
            send_capture(&sender, Some(&budget), 2u32, 60, CaptureSendMode::Terminal),
        )
        .await;
        assert!(
            send_result.is_err(),
            "send must be cancelled while queue is full"
        );
        assert_eq!(
            budget.available_bytes(),
            100,
            "cancelling a waiting terminal send must return its reserved bytes"
        );
        assert_eq!(receiver.recv().await, Some(1));
        assert!(
            receiver.try_recv().is_err(),
            "cancelled value must not be enqueued"
        );
    }

    #[tokio::test]
    async fn oversized_message_is_rejected_without_touching_queue() {
        let budget = Arc::new(CaptureBudget::new(64));
        let (sender, receiver) = mpsc::channel::<u32>(1);
        let _keep_alive = receiver;
        let error = send_capture(&sender, Some(&budget), 1, 65, CaptureSendMode::Pending)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            CaptureSendFailure::Oversized {
                bytes: 65,
                limit: 64
            }
        ));
        assert_eq!(budget.available_bytes(), 64);
    }

    #[tokio::test]
    async fn unbudgeted_channel_preserves_legacy_blocking_behavior() {
        let (sender, mut receiver) = mpsc::channel(1);
        sender.try_send(99).unwrap();
        let handle = tokio::spawn(async move {
            send_capture(&sender, None, 1u32, 1, CaptureSendMode::Pending).await
        });
        sleep(Duration::from_millis(20)).await;
        assert!(!handle.is_finished());
        assert_eq!(receiver.recv().await, Some(99));
        assert_eq!(
            timeout(Duration::from_millis(100), receiver.recv())
                .await
                .unwrap(),
            Some(1)
        );
        assert!(timeout(Duration::from_millis(100), handle)
            .await
            .unwrap()
            .unwrap()
            .is_ok());
    }

    // -----------------------------------------------------------------------
    // P0-3 residual: pending admission reserves its terminal
    // -----------------------------------------------------------------------

    fn test_summary(id: &str, status_code: u16) -> crate::ProxySessionSummary {
        crate::ProxySessionSummary {
            id: id.to_string(),
            method: "POST".to_string(),
            host: "example.com".to_string(),
            path: "/upload".to_string(),
            protocol: "http".to_string(),
            scheme: "http".to_string(),
            http_version: "1.1".to_string(),
            transport_protocol: "tcp".to_string(),
            application_protocol: "http".to_string(),
            started_at: "2026-01-01T00:00:00Z".to_string(),
            finished_at: "2026-01-01T00:00:00Z".to_string(),
            duration_ms: 10,
            size_bytes: 0,
            status_code,
            url: "http://example.com/upload".to_string(),
            response_mime_type: None,
            failure: None,
        }
    }

    fn test_header(name: &str, value: &str) -> crate::ProxyHeaderEntry {
        crate::ProxyHeaderEntry {
            name: name.to_string(),
            value: value.to_string(),
            is_pseudo: None,
        }
    }

    fn test_body(bytes: usize, fill: u8) -> crate::ProxyBodyReference {
        crate::ProxyBodyReference::from_decoded_bytes(
            vec![fill; bytes],
            Some("text/plain".to_string()),
            bytes,
            false,
            false,
            None,
        )
    }

    fn test_detail(
        id: &str,
        status_code: u16,
        request_body_bytes: usize,
        response_body_bytes: usize,
    ) -> ProxySessionDetail {
        let mut summary = test_summary(id, status_code);
        summary.size_bytes = response_body_bytes;
        ProxySessionDetail {
            client_address: Some("127.0.0.1:54321".to_string()),
            cookies: Vec::new(),
            id: id.to_string(),
            query_params: Vec::new(),
            raw_request_head: Some(format!(
                "POST /upload HTTP/1.1\r\nHost: example.com\r\nContent-Length: {request_body_bytes}\r\n\r\n"
            )),
            raw_response_head: (status_code > 0).then(|| {
                format!("HTTP/1.1 {status_code} OK\r\nContent-Length: {response_body_bytes}\r\n\r\n")
            }),
            request_body: (request_body_bytes > 0).then(|| test_body(request_body_bytes, b'x')),
            request_body_state: None,
            request_headers: vec![test_header("host", "example.com")],
            response_body: (response_body_bytes > 0).then(|| test_body(response_body_bytes, b'y')),
            response_body_state: None,
            response_headers: if status_code > 0 {
                vec![test_header("content-type", "text/plain")]
            } else {
                Vec::new()
            },
            map_traces: Vec::new(),
            rewrite_traces: Vec::new(),
            server_ip: Some("127.0.0.1".to_string()),
            tls_cipher_suite: None,
            tls_protocol: None,
            summary,
            script_traces: Vec::new(),
            throttle_traces: Vec::new(),
            timing: Some(crate::ProxyTimingBreakdown {
                connect_ms: Some(1),
                connection_reused: Some(false),
                connection_wait_ms: None,
                dns_ms: Some(1),
                request_send_ms: Some(1),
                response_read_ms: Some(1),
                tls_ms: None,
                total_ms: Some(2),
                waiting_ms: Some(1),
            }),
            timing_source: Some("proxy".to_string()),
            trailers: None,
            h2_stream_id: None,
            via_upstream_proxy: None,
            failure: None,
        }
    }

    fn test_ws_message(id: &str, payload_len: usize) -> crate::ws::WsMessageData {
        crate::ws::WsMessageData {
            id: id.to_string(),
            session_id: "sess-ws".to_string(),
            direction: "clientToServer".to_string(),
            timestamp: "2026-01-01T00:00:00Z".to_string(),
            opcode: "text".to_string(),
            payload_text: Some("w".repeat(payload_len)),
            payload_size: payload_len,
            fin: true,
            truncated: false,
        }
    }

    #[tokio::test]
    async fn clear_separates_queued_and_new_captures_without_splitting_a_session() {
        let budget = Arc::new(CaptureBudget::with_session_channel(128 * 1024, 4));
        let (sender, receiver) = mpsc::channel(4);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);
        send_session_capture(
            &sender,
            Some(&budget),
            test_detail("old", 0, 0, 0),
            CaptureSendMode::Pending,
        )
        .await
        .unwrap();

        let cutoff = CaptureReceiver::<ProxySessionDetail>::begin_clear();
        for id in ["new", "old"] {
            send_session_capture(
                &sender,
                Some(&budget),
                test_detail(id, 200, 0, 0),
                CaptureSendMode::Terminal,
            )
            .await
            .unwrap();
        }

        let (pending, _) = rx.recv_with_epoch().await.unwrap();
        let (fresh, _) = rx.try_recv_with_epoch().unwrap();
        let (late, _) = rx.try_recv_with_epoch().unwrap();
        assert!(pending < cutoff);
        assert!(fresh >= cutoff);
        assert_eq!(pending, late);
        assert!(budget.session_queue.as_ref().unwrap().sessions().is_empty());
        assert_eq!(budget.session_slots_available(), Some(4));
    }

    #[tokio::test]
    async fn clear_between_live_registration_and_enqueue_preserves_the_earlier_epoch() {
        let budget = Arc::new(CaptureBudget::with_session_channel(128 * 1024, 4));
        let (sender, receiver) = mpsc::channel(4);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);
        let registered = CaptureReceiver::<ProxySessionDetail>::current_epoch();
        let cutoff = CaptureReceiver::<ProxySessionDetail>::begin_clear();

        send_session_capture_with_epoch(
            &sender,
            Some(&budget),
            test_detail("rpc", 0, 0, 0),
            CaptureSendMode::Pending,
            Some(registered),
        )
        .await
        .unwrap();
        send_session_capture(
            &sender,
            Some(&budget),
            test_detail("rpc", 200, 0, 0),
            CaptureSendMode::Terminal,
        )
        .await
        .unwrap();

        assert!(registered < cutoff);
        assert_eq!(rx.recv_with_epoch().await.unwrap().0, registered);
        assert_eq!(rx.recv_with_epoch().await.unwrap().0, registered);
    }

    #[tokio::test]
    async fn rejected_admission_releases_its_epoch() {
        let budget = CaptureBudget::with_session_channel(128 * 1024, 1);
        let (sender, _receiver) = mpsc::channel(1);

        let error = send_session_capture(
            &sender,
            Some(&budget),
            test_detail("rejected", 0, 0, 0),
            CaptureSendMode::Pending,
        )
        .await
        .unwrap_err();

        assert!(matches!(error, CaptureSendFailure::QueueFull { .. }));
        assert!(budget.session_queue.as_ref().unwrap().sessions().is_empty());
    }

    /// Normal path: with room in the budget, the terminal keeps its full
    /// bodies, the pending is delivered first (FIFO), and draining restores the
    /// byte budget, queue slots, and reservation map.
    #[tokio::test]
    async fn pending_and_terminal_keep_full_bodies_when_budget_allows() {
        let limit = 128 * 1024;
        let budget = Arc::new(CaptureBudget::with_session_channel(limit, 4));
        let (sender, receiver) = mpsc::channel::<ProxySessionDetail>(4);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);

        let pending = test_detail("sess-normal", 0, 2048, 0);
        let pending_cost = capture_cost_session(&pending);
        send_session_capture(&sender, Some(&budget), pending, CaptureSendMode::Pending)
            .await
            .unwrap();
        assert_eq!(budget.pending_reservation_count(), 1);
        assert_eq!(budget.session_slots_available(), Some(2));
        assert_eq!(
            budget.available_bytes(),
            limit - pending_cost - budget.terminal_reserve_bytes
        );

        let terminal = test_detail("sess-normal", 200, 2048, 4096);
        let terminal_cost = capture_cost_session(&terminal);
        assert!(
            terminal_cost <= budget.terminal_reserve_bytes,
            "test setup: full terminal should fit in the reserve"
        );
        send_session_capture(&sender, Some(&budget), terminal, CaptureSendMode::Terminal)
            .await
            .unwrap();
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.session_slots_available(), Some(2));
        assert_eq!(
            budget.available_bytes(),
            limit - pending_cost - terminal_cost
        );

        let first = rx.recv().await.unwrap();
        assert_eq!(first.id, "sess-normal");
        assert_eq!(first.summary.status_code, 0);
        let second = rx.recv().await.unwrap();
        assert!(budget.session_queue.as_ref().unwrap().sessions().is_empty());
        assert_eq!(second.id, "sess-normal");
        assert_eq!(second.summary.status_code, 200);
        assert_eq!(
            second.request_body.as_ref().map(|body| body.size_bytes),
            Some(2048),
            "full terminal keeps its request body when the budget allows"
        );
        assert_eq!(
            second.response_body.as_ref().map(|body| body.size_bytes),
            Some(4096),
            "full terminal keeps its response body when the budget allows"
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.session_slots_available(), Some(4));
        assert_eq!(budget.available_bytes(), limit);
    }

    #[tokio::test]
    async fn degraded_terminal_keeps_intervention_when_the_trace_is_dropped() {
        let budget = Arc::new(CaptureBudget::with_session_channel(64 * 1024, 2));
        let (sender, receiver) = mpsc::channel(2);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);
        let pending = test_detail("rewrite", 0, 0, 0);
        send_session_capture(&sender, Some(&budget), pending, CaptureSendMode::Pending)
            .await
            .unwrap();
        let (initial, _) = rx.recv_with_metadata().await.unwrap();
        assert!(!initial.rule_intervention);
        let mut terminal = test_detail("rewrite", 200, 0, 0);
        terminal.rewrite_traces.push(crate::RewriteTrace {
            duration_ms: 1,
            entries: Vec::new(),
            outcome: "success".into(),
            rule_id: "rewrite-1".into(),
            rule_name: "x".repeat(budget.terminal_reserve_bytes),
            rewrite_type: "body".into(),
            stage: "response".into(),
        });
        let _pressure = budget.hold_available_bytes_for_test().unwrap();

        send_session_capture(&sender, Some(&budget), terminal, CaptureSendMode::Terminal)
            .await
            .unwrap();
        let (metadata, captured) = rx.try_recv_with_metadata().unwrap();

        assert!(captured.rewrite_traces.is_empty());
        assert!(metadata.rule_intervention);
        assert_eq!(metadata.epoch, initial.epoch);
    }

    /// Budget pressure: after the pending is admitted, other traffic (WS frames
    /// and another holder) consumes every free byte. The reserve taken at
    /// pending admission is untouchable; WS captures drop immediately; the
    /// terminal is degraded to a bodyless summary and still closes the pending.
    #[tokio::test]
    async fn ws_budget_pressure_degrades_reserved_terminal_instead_of_dropping_it() {
        let limit = 64 * 1024;
        let budget = Arc::new(CaptureBudget::with_session_channel(limit, 4));
        let (sender, receiver) = mpsc::channel::<ProxySessionDetail>(4);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);
        let (ws_sender, ws_receiver) = mpsc::channel::<crate::ws::WsMessageData>(4);
        let mut ws_rx = CaptureReceiver::new(
            ws_receiver,
            Some(Arc::clone(&budget)),
            capture_cost_ws_message,
        );

        let pending = test_detail("sess-ws-pressure", 0, 48 * 1024, 0);
        let pending_cost = capture_cost_session(&pending);
        send_session_capture(&sender, Some(&budget), pending, CaptureSendMode::Pending)
            .await
            .unwrap();
        assert_eq!(
            budget.available_bytes(),
            limit - pending_cost - budget.terminal_reserve_bytes
        );

        // A WS frame fits in the remaining shared pool and is captured normally.
        let ws_msg = test_ws_message("ws-1", 1024);
        let ws_cost = capture_cost_ws_message(&ws_msg);
        send_capture(
            &ws_sender,
            Some(&budget),
            ws_msg,
            ws_cost,
            CaptureSendMode::Ws,
        )
        .await
        .unwrap();

        // Consume whatever is left outside the pending's terminal reserve.
        let leftover = budget.available_bytes();
        let _other_holder = budget.try_take(leftover).unwrap();
        assert_eq!(budget.available_bytes(), 0);

        // WS capture never waits for budget and cannot eat into the reserve.
        let started = Instant::now();
        let error = send_capture(
            &ws_sender,
            Some(&budget),
            test_ws_message("ws-dropped", 16),
            capture_cost_ws_message(&test_ws_message("ws-dropped", 16)),
            CaptureSendMode::Ws,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, CaptureSendFailure::BudgetExhausted { .. }));
        assert!(started.elapsed() < Duration::from_millis(50));

        // The full terminal cannot fit: it must degrade (no bodies) rather than
        // wait for budget or be dropped.
        let full_terminal = test_detail("sess-ws-pressure", 200, 48 * 1024, 1024);
        let full_cost = capture_cost_session(&full_terminal);
        assert!(full_cost > budget.terminal_reserve_bytes);
        let started = Instant::now();
        send_session_capture(
            &sender,
            Some(&budget),
            full_terminal,
            CaptureSendMode::Terminal,
        )
        .await
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "the reserved terminal must not wait for budget"
        );
        assert_eq!(budget.pending_reservation_count(), 0);

        let first = rx.recv().await.unwrap();
        assert_eq!(first.id, "sess-ws-pressure");
        assert_eq!(first.summary.status_code, 0);
        let terminal = rx.recv().await.unwrap();
        assert_eq!(terminal.id, "sess-ws-pressure");
        assert_eq!(terminal.summary.status_code, 200);
        assert_eq!(terminal.summary.size_bytes, 1024);
        assert!(
            terminal.request_body.is_none() && terminal.response_body.is_none(),
            "terminal must be degraded to a bodyless summary under budget exhaustion"
        );
        assert!(terminal.failure.is_none());
        assert!(rx.try_recv().is_err());

        // The WS frame survived budget pressure and released its bytes.
        let captured_ws = ws_rx.recv().await.unwrap();
        assert_eq!(captured_ws.id, "ws-1");
        assert!(ws_rx.try_recv().is_err());

        drop(_other_holder);
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.session_slots_available(), Some(4));
        assert_eq!(budget.available_bytes(), limit);
    }

    /// Queue saturation: the session channel has three slots. An admitted
    /// pending parks one for its terminal; an unrelated terminal takes the last
    /// free slot; another pending is rejected immediately and another
    /// non-reserved terminal times out — yet the admitted pending's terminal is
    /// still accepted via its parked slot and delivered after its pending.
    #[tokio::test]
    async fn full_session_queue_still_admits_reserved_terminal_and_drops_unreserved_terminals() {
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard =
            crate::override_timeout_for_test(TimeoutKind::CaptureSend, Duration::from_millis(30));
        let limit = 256 * 1024;
        let budget = Arc::new(CaptureBudget::with_session_channel(limit, 3));
        let (sender, receiver) = mpsc::channel::<ProxySessionDetail>(3);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);

        let pending = test_detail("sess-queue", 0, 1024, 0);
        send_session_capture(&sender, Some(&budget), pending, CaptureSendMode::Pending)
            .await
            .unwrap();
        assert_eq!(budget.pending_reservation_count(), 1);
        assert_eq!(
            budget.session_slots_available(),
            Some(1),
            "one slot holds the queued pending, one is parked for its terminal"
        );

        // Occupy the last free slot with an unrelated terminal-only record.
        let other = test_detail("sess-other", 200, 0, 128);
        send_session_capture(&sender, Some(&budget), other, CaptureSendMode::Terminal)
            .await
            .unwrap();
        assert_eq!(budget.session_slots_available(), Some(0));
        assert_eq!(budget.pending_reservation_count(), 1);

        // A second pending cannot be admitted while the queue is saturated; it
        // fails promptly and leaves no reservation behind.
        let rejected = test_detail("sess-rejected", 0, 1024, 0);
        let started = Instant::now();
        let error =
            send_session_capture(&sender, Some(&budget), rejected, CaptureSendMode::Pending)
                .await
                .unwrap_err();
        assert!(matches!(error, CaptureSendFailure::QueueFull { .. }));
        assert!(started.elapsed() < Duration::from_millis(50));
        assert_eq!(budget.pending_reservation_count(), 1);

        // A terminal without a pending reservation waits for a slot, times out
        // and is dropped; no pending record is left behind by that drop.
        let unreserved = test_detail("sess-no-slot", 200, 0, 128);
        let started = Instant::now();
        let error = send_session_capture(
            &sender,
            Some(&budget),
            unreserved,
            CaptureSendMode::Terminal,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, CaptureSendFailure::TimedOut { .. }));
        assert!(started.elapsed() >= Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(budget.session_slots_available(), Some(0));
        assert_eq!(budget.pending_reservation_count(), 1);

        // The admitted pending's terminal uses its parked slot even though the
        // queue is otherwise full.
        let terminal = test_detail("sess-queue", 200, 1024, 128);
        send_session_capture(&sender, Some(&budget), terminal, CaptureSendMode::Terminal)
            .await
            .unwrap();
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.session_slots_available(), Some(0));

        // FIFO drain: the pending record arrives before its terminal.
        let first = rx.recv().await.unwrap();
        assert_eq!(first.id, "sess-queue");
        assert_eq!(first.summary.status_code, 0);
        let second = rx.recv().await.unwrap();
        assert_eq!(second.id, "sess-other");
        assert_eq!(second.summary.status_code, 200);
        let third = rx.recv().await.unwrap();
        assert_eq!(third.id, "sess-queue");
        assert_eq!(third.summary.status_code, 200);
        assert!(
            third.response_body.is_some(),
            "the small terminal fits its reserve and keeps its body"
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.session_slots_available(), Some(3));
        assert_eq!(budget.available_bytes(), limit);
    }

    /// A pending record is dropped up front — never queued — when the budget is
    /// too small to also reserve a terminal, or when the pending itself no
    /// longer fits next to the reserve.
    #[tokio::test]
    async fn pending_is_rejected_when_terminal_reserve_cannot_be_afforded() {
        // Budget below twice the minimum reserve: no pending is ever admitted.
        let budget = Arc::new(CaptureBudget::with_session_channel(64, 2));
        let (sender, mut receiver) = mpsc::channel::<ProxySessionDetail>(2);
        let error = send_session_capture(
            &sender,
            Some(&budget),
            test_detail("sess-tiny", 0, 0, 0),
            CaptureSendMode::Pending,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            CaptureSendFailure::TerminalReserveUnavailable { .. }
        ));
        assert_eq!(budget.available_bytes(), 64);
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.session_slots_available(), Some(2));
        assert!(receiver.try_recv().is_err());

        // Pending alone would fit, but leaves no room for its terminal reserve.
        let limit = 16 * 1024;
        let budget = Arc::new(CaptureBudget::with_session_channel(limit, 4));
        let (sender, mut receiver) = mpsc::channel::<ProxySessionDetail>(4);
        let pending = test_detail("sess-no-reserve", 0, 9 * 1024, 0);
        let error = send_session_capture(&sender, Some(&budget), pending, CaptureSendMode::Pending)
            .await
            .unwrap_err();
        assert!(
            matches!(error, CaptureSendFailure::BudgetExhausted { .. }),
            "expected BudgetExhausted, got {error:?}"
        );
        assert_eq!(budget.available_bytes(), limit);
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.session_slots_available(), Some(4));
        assert!(receiver.try_recv().is_err());
    }

    /// A reserved terminal that somehow lacks a status code and a failure is
    /// still marked as terminal (proxy internal error) so it can never be
    /// mistaken for another pending-only record.
    #[tokio::test]
    async fn reserved_terminal_without_marker_gets_terminal_failure() {
        let limit = 64 * 1024;
        let budget = Arc::new(CaptureBudget::with_session_channel(limit, 4));
        let (sender, receiver) = mpsc::channel::<ProxySessionDetail>(4);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);

        send_session_capture(
            &sender,
            Some(&budget),
            test_detail("sess-unmarked", 0, 0, 0),
            CaptureSendMode::Pending,
        )
        .await
        .unwrap();
        // Deliberately malformed terminal: status 0 and no failure.
        let malformed_terminal = test_detail("sess-unmarked", 0, 0, 0);
        send_session_capture(
            &sender,
            Some(&budget),
            malformed_terminal,
            CaptureSendMode::Terminal,
        )
        .await
        .unwrap();

        let _pending = rx.recv().await.unwrap();
        let terminal = rx.recv().await.unwrap();
        assert_eq!(terminal.id, "sess-unmarked");
        let failure = terminal
            .failure
            .as_ref()
            .expect("reserved terminal must carry a terminal marker");
        assert_eq!(failure.kind, "capture_terminal_unmarked");
        assert_eq!(
            terminal.summary.failure.as_ref().map(|f| f.kind.as_str()),
            Some("capture_terminal_unmarked")
        );
        assert_eq!(budget.available_bytes(), limit);
        assert_eq!(budget.session_slots_available(), Some(4));
    }

    /// Terminal timeout contrast: with the free budget consumed after a pending
    /// admission, an unrelated terminal without a reservation waits up to
    /// `CaptureSend` and is then dropped (safe: it never had a pending), while
    /// the admitted pending's terminal still goes out through its reservation.
    #[tokio::test]
    async fn non_reserved_terminal_times_out_while_reserved_terminal_survives() {
        let _lock = crate::WS_TIMEOUT_TEST_LOCK.lock().await;
        let _guard =
            crate::override_timeout_for_test(TimeoutKind::CaptureSend, Duration::from_millis(30));
        let limit = 64 * 1024;
        let budget = Arc::new(CaptureBudget::with_session_channel(limit, 4));
        let (sender, receiver) = mpsc::channel::<ProxySessionDetail>(4);
        let mut rx =
            CaptureReceiver::new_session(receiver, Some(Arc::clone(&budget)), capture_cost_session);

        let pending = test_detail("sess-timeout-reserved", 0, 48 * 1024, 0);
        let pending_cost = capture_cost_session(&pending);
        send_session_capture(&sender, Some(&budget), pending, CaptureSendMode::Pending)
            .await
            .unwrap();
        let held_outside_reserve = budget
            .hold_available_bytes_for_test()
            .expect("the 48 KiB pending leaves non-reserved budget");
        assert_eq!(budget.available_bytes(), 0);

        // An unrelated terminal (no pending admitted for its id) is bounded by
        // CaptureSend and dropped when the shared pool stays exhausted.
        let started = Instant::now();
        let error = send_session_capture(
            &sender,
            Some(&budget),
            test_detail("sess-timeout-unrelated", 200, 0, 0),
            CaptureSendMode::Terminal,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, CaptureSendFailure::TimedOut { .. }));
        assert!(started.elapsed() >= Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(budget.pending_reservation_count(), 1);

        // The admitted pending's terminal still succeeds (degraded) without
        // waiting for the exhausted pool.
        let started = Instant::now();
        send_session_capture(
            &sender,
            Some(&budget),
            test_detail("sess-timeout-reserved", 200, 48 * 1024, 512),
            CaptureSendMode::Terminal,
        )
        .await
        .unwrap();
        assert!(started.elapsed() < Duration::from_millis(50));

        let first = rx.recv().await.unwrap();
        assert_eq!(first.id, "sess-timeout-reserved");
        assert_eq!(first.summary.status_code, 0);
        let terminal = rx.recv().await.unwrap();
        assert_eq!(terminal.id, "sess-timeout-reserved");
        assert_eq!(terminal.summary.status_code, 200);
        assert!(terminal.request_body.is_none() && terminal.response_body.is_none());
        assert!(rx.try_recv().is_err());

        drop(held_outside_reserve);
        assert_eq!(budget.pending_reservation_count(), 0);
        assert_eq!(budget.available_bytes(), limit);
        assert_eq!(budget.session_slots_available(), Some(4));
        assert!(pending_cost + budget.terminal_reserve_bytes <= limit);
    }

    /// The fully stripped terminal record must always fit the minimum reserve,
    /// and degradation must keep the session id and terminal marker while
    /// dropping bodies/auxiliary metadata.
    #[test]
    fn degraded_terminal_fits_minimum_reserve_and_keeps_identity() {
        let mut detail = test_detail("sess-min", 200, 1024 * 1024, 1024 * 1024);
        detail.summary.url = format!("http://example.com/{}", "a".repeat(64 * 1024));
        detail.summary.path = format!("/{}", "b".repeat(64 * 1024));
        detail.raw_request_head = Some("r".repeat(64 * 1024));
        detail.raw_response_head = Some("s".repeat(64 * 1024));
        detail.request_headers = (0..64)
            .map(|index| test_header(&format!("x-request-{index}"), &"v".repeat(1024)))
            .collect();
        detail.response_headers = (0..64)
            .map(|index| test_header(&format!("x-response-{index}"), &"v".repeat(1024)))
            .collect();

        let degraded = degrade_terminal_detail(detail.clone(), MIN_TERMINAL_RESERVE_BYTES);
        assert!(
            capture_cost_session(&degraded) <= MIN_TERMINAL_RESERVE_BYTES,
            "degraded terminal ({} bytes) must fit the minimum reserve ({MIN_TERMINAL_RESERVE_BYTES})",
            capture_cost_session(&degraded)
        );
        assert_eq!(degraded.id, "sess-min");
        assert_eq!(degraded.summary.id, "sess-min");
        assert_eq!(degraded.summary.status_code, 200);
        assert_eq!(degraded.summary.size_bytes, 1024 * 1024);
        assert!(degraded.request_body.is_none());
        assert!(degraded.response_body.is_none());
        assert_eq!(
            degraded.request_body_state,
            Some(BodyCaptureState::Dropped),
            "a discarded request body must be recorded as dropped"
        );
        assert_eq!(
            degraded.response_body_state,
            Some(BodyCaptureState::Dropped),
            "a discarded response body must be recorded as dropped"
        );
        assert!(degraded.request_headers.is_empty());
        assert!(degraded.response_headers.is_empty());

        let minimal = minimal_terminal_detail(&detail);
        let minimal_cost = capture_cost_session(&minimal);
        assert!(
            minimal_cost < MIN_TERMINAL_RESERVE_BYTES / 2,
            "minimal terminal ({minimal_cost} bytes) must leave headroom below the minimum reserve ({MIN_TERMINAL_RESERVE_BYTES})"
        );
        assert_eq!(minimal.id, "sess-min");
        assert_eq!(minimal.summary.status_code, 200);
        // The source detail never recorded states, so the minimal clone keeps
        // them unset rather than inventing a marker.
        assert_eq!(minimal.request_body_state, None);
        assert_eq!(minimal.response_body_state, None);

        // When minimal_terminal_detail is reached through degradation, the
        // dropped markers recorded by degrade_terminal_detail survive.
        let minimal_of_degraded = minimal_terminal_detail(&degraded);
        assert_eq!(
            minimal_of_degraded.request_body_state,
            Some(BodyCaptureState::Dropped),
            "the minimal terminal record must keep the dropped marker"
        );
        assert_eq!(
            minimal_of_degraded.response_body_state,
            Some(BodyCaptureState::Dropped),
            "the minimal terminal record must keep the dropped marker"
        );
    }

    #[test]
    fn degraded_terminal_only_marks_directions_that_had_bodies() {
        // Request body present, response confirmed empty: only the request
        // direction may be marked dropped. The response state stays as it was
        // so persistence can record it as empty.
        let detail = test_detail("sess-request-only", 200, 512 * 1024, 0);
        let degraded = degrade_terminal_detail(detail, MIN_TERMINAL_RESERVE_BYTES);
        assert!(degraded.request_body.is_none());
        assert!(degraded.response_body.is_none());
        assert_eq!(degraded.request_body_state, Some(BodyCaptureState::Dropped));
        assert_eq!(degraded.response_body_state, None);

        let minimal = minimal_terminal_detail(&degraded);
        assert_eq!(minimal.request_body_state, Some(BodyCaptureState::Dropped));
        assert_eq!(minimal.response_body_state, None);
    }

    #[test]
    fn terminal_fitting_the_reserve_keeps_body_states_untouched() {
        let detail = test_detail("sess-full", 200, 16, 16);
        let cost = capture_cost_session(&detail);
        assert!(cost <= MIN_TERMINAL_RESERVE_BYTES);
        let unchanged = degrade_terminal_detail(detail.clone(), MIN_TERMINAL_RESERVE_BYTES);
        assert!(unchanged.request_body.is_some());
        assert!(unchanged.response_body.is_some());
        assert_eq!(unchanged.request_body_state, None);
        assert_eq!(unchanged.response_body_state, None);

        // Existing explicit markers survive the minimal fallback as well.
        let mut explicit = detail;
        explicit.request_body = None;
        explicit.request_body_state = Some(BodyCaptureState::Dropped);
        explicit.response_body = None;
        explicit.response_body_state = Some(BodyCaptureState::Empty);
        let minimal = minimal_terminal_detail(&explicit);
        assert_eq!(minimal.request_body_state, Some(BodyCaptureState::Dropped));
        assert_eq!(minimal.response_body_state, Some(BodyCaptureState::Empty));
    }

    /// A status-0 terminal (e.g. breakpoint drop / CONNECT failure) is only a
    /// terminal if its failure marker survives degradation.
    #[test]
    fn degraded_terminal_preserves_failure_marker() {
        let mut detail = test_detail("sess-fail", 0, 512 * 1024, 0);
        detail.set_failure(Some(crate::SessionFailure::proxy(
            "breakpoint_dropped",
            "m".repeat(4096),
        )));
        let degraded = degrade_terminal_detail(detail, MIN_TERMINAL_RESERVE_BYTES);
        assert!(capture_cost_session(&degraded) <= MIN_TERMINAL_RESERVE_BYTES);
        assert_eq!(degraded.id, "sess-fail");
        assert_eq!(degraded.summary.status_code, 0);
        let failure = degraded.failure.as_ref().expect("failure kept");
        assert_eq!(failure.origin, "proxy");
        assert_eq!(failure.kind, "breakpoint_dropped");
        assert_eq!(
            degraded.summary.failure.as_ref().map(|f| f.kind.as_str()),
            Some("breakpoint_dropped")
        );

        let minimal = minimal_terminal_detail(&degraded);
        assert!(capture_cost_session(&minimal) < MIN_TERMINAL_RESERVE_BYTES);
        assert_eq!(
            minimal.failure.as_ref().map(|f| f.kind.as_str()),
            Some("breakpoint_dropped")
        );
        assert_eq!(minimal.summary.status_code, 0);
    }
}
