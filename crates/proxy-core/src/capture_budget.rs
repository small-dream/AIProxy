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
//! - Terminal sessions may wait for budget/queue space up to
//!   [`TimeoutKind::CaptureSend`], then are dropped with a structured log
//!   instead of stalling the client response.
//! - The receiver returns the reserved bytes once it takes a message. The
//!   sender keeps its permit until the enqueue future resolves, then
//!   `forget()`s it. On failure, timeout, or cancellation during the send the
//!   permit's `Drop` returns the bytes (tokio's `mpsc::Sender::send` is
//!   cancel-safe: a cancelled send has not enqueued its value).
//!
//! A budgeted sender with no receiver (not produced by `start_proxy_server`)
//! still eventually releases its bytes on timeout/drop. On server shutdown the
//! whole budget is dropped with the channel.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};

use crate::{ProxySessionDetail, TimeoutKind};

/// Default total captured payload bytes admitted to the per-server capture
/// queues. Large enough for one maximum-size decoded Detail (request +
/// response; up to 2 × 64 MiB decoded) plus ordinary traffic; small enough
/// that a slow collector cannot let the queue mirror the 4096-item count cap
/// into multi-gigabyte memory growth.
pub(crate) const DEFAULT_CAPTURE_BYTE_BUDGET: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureSendMode {
    /// Pre-upstream / intermediate capture. Best effort, never waits.
    Pending,
    /// WebSocket frame capture. Byte-budget pressure drops immediately; a
    /// count-full channel retains the existing `WsCaptureSend` bounded wait so
    /// a slow collector never freezes frame forwarding indefinitely.
    Ws,
    /// Final session or error record. May wait for space up to
    /// [`TimeoutKind::CaptureSend`], then drops.
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CaptureSendFailure {
    Disconnected,
    QueueFull { bytes: usize },
    BudgetExhausted { bytes: usize, limit: usize },
    Oversized { bytes: usize, limit: usize },
    TimedOut { bytes: usize },
}

impl CaptureSendFailure {
    pub(crate) fn reason(&self) -> &'static str {
        match self {
            Self::Disconnected => "receiver_disconnected",
            Self::QueueFull { .. } => "capture_queue_full",
            Self::BudgetExhausted { .. } => "capture_budget_exhausted",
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
            Self::Oversized { bytes, limit } => {
                write!(f, "capture message size {bytes} exceeds budget {limit}")
            }
            Self::TimedOut { bytes } => {
                write!(f, "capture send timed out while admitting {bytes} bytes")
            }
        }
    }
}

/// Shared byte budget for one proxy server's capture channels.
#[derive(Debug)]
pub(crate) struct CaptureBudget {
    limit_bytes: usize,
    available: Arc<Semaphore>,
}

impl CaptureBudget {
    pub(crate) fn new(limit_bytes: usize) -> Self {
        // Semaphore permits are u32; make the limit safe for acquire_many.
        let limit_bytes = limit_bytes.min(u32::MAX as usize);
        Self {
            limit_bytes,
            available: Arc::new(Semaphore::new(limit_bytes)),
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

    #[cfg(test)]
    pub(crate) fn available_bytes(&self) -> usize {
        self.available.available_permits()
    }
}

/// Adapter around the raw capture receiver that releases the byte budget when
/// a message leaves the queue. The public surface intentionally mirrors the
/// two `mpsc::Receiver` methods used by the Tauri collector and tests.
pub struct CaptureReceiver<T> {
    receiver: mpsc::Receiver<T>,
    budget: Option<Arc<CaptureBudget>>,
    cost: fn(&T) -> usize,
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
        }
    }

    fn release(&self, message: &T) {
        if let Some(budget) = &self.budget {
            budget.release((self.cost)(message));
        }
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

pub(crate) async fn send_session_capture(
    sender: &mpsc::Sender<ProxySessionDetail>,
    budget: Option<&CaptureBudget>,
    detail: ProxySessionDetail,
    mode: CaptureSendMode,
) -> Result<(), CaptureSendFailure> {
    let cost = capture_cost_session(&detail);
    send_capture(sender, budget, detail, cost, mode).await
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
}
