//! Encrypted (blind-relayed) CONNECT tunnel telemetry.
//!
//! When SSL interception is enabled but the host does not match an enabled
//! Include rule, the tunnel is relayed without decryption. The user still
//! needs to discover those hosts — otherwise an Include allowlist hides every
//! host it does not cover. This module carries the per-tunnel summaries that
//! feed the Sessions "Encrypted" group and its Overview pane.
//!
//! A summary is emitted three times per tunnel: when the dial starts, when the
//! upstream connection is established (with the dial duration), and when the
//! relay finishes. Byte counters are merged and reported at most once per
//! [`PROGRESS_REPORT_INTERVAL`] so a busy tunnel does not flood the UI channel.

use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use tokio::sync::mpsc;
use uuid::Uuid;

/// Minimum time between two in-flight byte updates for the same tunnel.
pub(crate) const PROGRESS_REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// Why a tunnel bypassed TLS interception.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EncryptedTunnelReason {
    /// The Include master switch is on and the host matched no enabled rule.
    IncludeMiss,
}

/// Lifecycle state of one CONNECT tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EncryptedTunnelStatus {
    /// Dialing or relaying; the tunnel has not finished yet.
    Active,
    /// Both relay directions reached EOF (or ended after half-close).
    Completed,
    /// The dial or the relay failed.
    Failed,
    /// The idle timeout fired or capture stopped while the tunnel was active.
    Interrupted,
}

/// One blind-relayed CONNECT tunnel, keyed by a per-connection UUID.
///
/// The frontend aggregates these by normalized `host:port`; the unit here is
/// one connection attempt, matching the Overview counters (a single CONNECT
/// tunnel can carry many HTTP requests).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedTunnelSummary {
    pub id: String,
    pub workspace_id: String,
    pub host: String,
    pub port: u16,
    pub reason: EncryptedTunnelReason,
    pub status: EncryptedTunnelStatus,
    pub started_at: String,
    pub last_activity_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// Upstream dial duration. Only reported for tunnels whose dial succeeded;
    /// it includes an upstream-proxy handshake when one is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connect_ms: Option<u128>,
    pub sent_bytes: u64,
    pub received_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_address: Option<String>,
}

impl EncryptedTunnelSummary {
    /// New tunnel in the `active` state, before the upstream dial starts.
    pub(crate) fn start(
        workspace_id: &str,
        host: &str,
        port: u16,
        reason: EncryptedTunnelReason,
        client_address: Option<String>,
    ) -> Self {
        let now = Utc::now();
        let timestamp = format_timestamp(now);
        Self {
            id: Uuid::new_v4().to_string(),
            workspace_id: workspace_id.to_string(),
            host: host.trim().to_ascii_lowercase(),
            port,
            reason,
            status: EncryptedTunnelStatus::Active,
            started_at: timestamp.clone(),
            last_activity_at: timestamp,
            finished_at: None,
            connect_ms: None,
            sent_bytes: 0,
            received_bytes: 0,
            client_address,
        }
    }
}

/// Fixed-width RFC 3339 timestamps (UTC, millisecond precision) so ordering
/// comparisons between two summaries are plain string comparisons.
pub fn format_timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Emits snapshots for one tunnel while it is being relayed.
pub(crate) struct EncryptedTunnelReporter {
    summary: EncryptedTunnelSummary,
    sender: mpsc::Sender<EncryptedTunnelSummary>,
    started_at: DateTime<Utc>,
    started: Instant,
    last_activity: Instant,
    last_report_at: Instant,
}

impl EncryptedTunnelReporter {
    /// Create the reporter and publish the initial `active` snapshot.
    pub(crate) fn new(
        sender: mpsc::Sender<EncryptedTunnelSummary>,
        workspace_id: &str,
        host: &str,
        port: u16,
        reason: EncryptedTunnelReason,
        client_address: Option<String>,
    ) -> Self {
        let started = Instant::now();
        let started_at = Utc::now();
        let mut summary =
            EncryptedTunnelSummary::start(workspace_id, host, port, reason, client_address);
        // Use one wall-clock anchor for the initial snapshot and every later
        // monotonic sync. Two separate Utc::now() calls can straddle a
        // millisecond boundary and produce a terminal lastActivityAt earlier
        // than the initial active snapshot, which the frontend would reject as
        // stale (leaving a failed dial permanently "active").
        let initial_timestamp = format_timestamp(started_at);
        summary.started_at = initial_timestamp.clone();
        summary.last_activity_at = initial_timestamp;
        let reporter = Self {
            summary,
            sender,
            started_at,
            started,
            last_activity: started,
            last_report_at: started,
        };
        reporter.try_publish();
        reporter
    }

    /// Record the successful upstream dial duration and publish it. This is a
    /// progress snapshot: it may be dropped when the UI channel is saturated,
    /// and the next progress/terminal snapshot carries the same `connect_ms`.
    pub(crate) fn mark_connected(&mut self) {
        self.summary.connect_ms = Some(self.started.elapsed().as_millis());
        self.last_activity = self.last_activity.max(Instant::now());
        self.sync_last_activity();
        self.try_publish();
    }

    /// Merge in-flight byte counters. Publishes at most once per
    /// [`PROGRESS_REPORT_INTERVAL`].
    pub(crate) fn observe(&mut self, sent_bytes: u64, received_bytes: u64, last_activity: Instant) {
        self.summary.sent_bytes = sent_bytes;
        self.summary.received_bytes = received_bytes;
        // Keep only the Instant on the hot path. Allocating and formatting an
        // RFC 3339 string for every relayed chunk showed up as avoidable work
        // even when this update is throttled below.
        self.last_activity = self.last_activity.max(last_activity);

        if self.last_report_at.elapsed() >= PROGRESS_REPORT_INTERVAL {
            self.last_report_at = Instant::now();
            self.sync_last_activity();
            self.try_publish();
        }
    }

    /// Publish the terminal snapshot. Uses an awaited send so the final state
    /// cannot be silently dropped by a full channel.
    pub(crate) async fn finish(
        mut self,
        status: EncryptedTunnelStatus,
        sent_bytes: u64,
        received_bytes: u64,
    ) {
        let finished_at = format_timestamp(Utc::now().max(self.started_at));
        self.summary.status = status;
        self.summary.sent_bytes = sent_bytes;
        self.summary.received_bytes = received_bytes;
        self.sync_last_activity();
        // Ending a capture is not tunnel activity: an idle timeout or a proxy
        // stop must not make a long-quiet tunnel look like it was active just
        // now, and must not stretch the Overview's last-activity timespan.
        self.summary.finished_at = Some(finished_at);
        self.publish().await;
    }

    fn sync_last_activity(&mut self) {
        let elapsed = self.last_activity.saturating_duration_since(self.started);
        self.summary.last_activity_at = format_timestamp(
            self.started_at + chrono::Duration::from_std(elapsed).unwrap_or_default(),
        );
    }

    fn try_publish(&self) {
        if let Err(error) = self.sender.try_send(self.summary.clone()) {
            tracing::debug!(
                event = "encrypted_tunnel_progress_dropped",
                host = %self.summary.host,
                port = self.summary.port,
                error = %error,
                "encrypted_tunnel_progress_dropped"
            );
        }
    }

    async fn publish(&self) {
        if self.sender.send(self.summary.clone()).await.is_err() {
            tracing::debug!(
                event = "encrypted_tunnel_send_dropped",
                host = %self.summary.host,
                port = self.summary.port,
                "encrypted_tunnel_send_dropped"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_normalizes_host_and_starts_active() {
        let summary = EncryptedTunnelSummary::start(
            "default",
            "  API.Example.COM ",
            443,
            EncryptedTunnelReason::IncludeMiss,
            Some("127.0.0.1:5000".to_string()),
        );

        assert_eq!(summary.host, "api.example.com");
        assert_eq!(summary.status, EncryptedTunnelStatus::Active);
        assert_eq!(summary.sent_bytes, 0);
        assert_eq!(summary.received_bytes, 0);
        assert!(summary.connect_ms.is_none());
        assert!(summary.finished_at.is_none());
    }

    #[test]
    fn serialized_reason_and_status_use_camel_case() {
        let mut summary = EncryptedTunnelSummary::start(
            "default",
            "example.com",
            443,
            EncryptedTunnelReason::IncludeMiss,
            None,
        );
        summary.status = EncryptedTunnelStatus::Completed;
        let value = serde_json::to_value(&summary).expect("serializes");

        assert_eq!(value["reason"], "includeMiss");
        assert_eq!(value["status"], "completed");
        // Absent optional fields stay out of the wire shape.
        assert!(value.get("connectMs").is_none());
        assert!(value.get("finishedAt").is_none());
        assert!(value.get("clientAddress").is_none());
    }

    #[tokio::test]
    async fn reporter_publishes_lifecycle_snapshots() {
        let (sender, mut receiver) = mpsc::channel(8);
        let mut reporter = EncryptedTunnelReporter::new(
            sender,
            "default",
            "example.com",
            443,
            EncryptedTunnelReason::IncludeMiss,
            None,
        );

        let started = receiver.recv().await.expect("initial snapshot");
        assert_eq!(started.status, EncryptedTunnelStatus::Active);

        reporter.mark_connected();
        let connected = receiver.recv().await.expect("connected snapshot");
        assert!(connected.connect_ms.is_some());
        let last_activity_at_connect = connected.last_activity_at.clone();
        tokio::time::sleep(Duration::from_millis(5)).await;

        reporter.observe(10, 20, Instant::now());
        reporter
            .finish(EncryptedTunnelStatus::Completed, 10, 20)
            .await;
        // `observe` may or may not emit depending on the clock; the terminal
        // snapshot is always the last message.
        let mut terminal = receiver.recv().await.expect("terminal snapshot");
        while terminal.status == EncryptedTunnelStatus::Active {
            terminal = receiver.recv().await.expect("terminal snapshot");
        }
        assert_eq!(terminal.status, EncryptedTunnelStatus::Completed);
        assert_eq!(terminal.sent_bytes, 10);
        assert_eq!(terminal.received_bytes, 20);
        assert!(terminal.last_activity_at > last_activity_at_connect);
        assert!(terminal.last_activity_at <= terminal.finished_at.clone().unwrap());
    }

    #[tokio::test]
    async fn finishing_without_new_activity_preserves_last_activity() {
        let (sender, mut receiver) = mpsc::channel(8);
        let mut reporter = EncryptedTunnelReporter::new(
            sender,
            "default",
            "example.com",
            443,
            EncryptedTunnelReason::IncludeMiss,
            None,
        );
        let _ = receiver.recv().await.expect("initial snapshot");

        reporter.mark_connected();
        let connected = receiver.recv().await.expect("connected snapshot");
        tokio::time::sleep(Duration::from_millis(5)).await;
        reporter
            .finish(EncryptedTunnelStatus::Interrupted, 10, 20)
            .await;

        let mut terminal = receiver.recv().await.expect("terminal snapshot");
        while terminal.status == EncryptedTunnelStatus::Active {
            terminal = receiver.recv().await.expect("terminal snapshot");
        }
        assert_eq!(terminal.status, EncryptedTunnelStatus::Interrupted);
        assert_eq!(terminal.sent_bytes, 10);
        assert_eq!(terminal.received_bytes, 20);
        assert_eq!(terminal.last_activity_at, connected.last_activity_at);
        assert!(terminal.finished_at.as_deref() > Some(connected.last_activity_at.as_str()));
    }

    #[tokio::test]
    async fn failed_dial_terminal_snapshot_keeps_the_initial_activity_timestamp() {
        let (sender, mut receiver) = mpsc::channel(8);
        let reporter = EncryptedTunnelReporter::new(
            sender,
            "default",
            "example.com",
            443,
            EncryptedTunnelReason::IncludeMiss,
            None,
        );
        let started = receiver.recv().await.expect("initial snapshot");
        assert_eq!(started.last_activity_at, started.started_at);

        reporter.finish(EncryptedTunnelStatus::Failed, 0, 0).await;
        let mut terminal = receiver.recv().await.expect("terminal snapshot");
        while terminal.status == EncryptedTunnelStatus::Active {
            terminal = receiver.recv().await.expect("terminal snapshot");
        }

        assert_eq!(terminal.status, EncryptedTunnelStatus::Failed);
        assert_eq!(terminal.last_activity_at, started.last_activity_at);
        assert!(terminal.finished_at.as_deref() >= Some(started.started_at.as_str()));
    }
}
