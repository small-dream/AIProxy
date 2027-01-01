use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;
use tokio::time::timeout;

use aiproxy_agent_control::validate_headless_snapshot_limits;
pub use aiproxy_agent_control::{
    write_rules_json, HeadlessRuleAck, HeadlessRuleEntry, HeadlessRuleSnapshot, RULES_APPLIED_FILE,
    RULES_FILE,
};

use crate::protocol::ToolError;

const READY_TIMEOUT: Duration = Duration::from_secs(20);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
const RULE_ACK_TIMEOUT: Duration = Duration::from_secs(3);
const RULE_ACK_POLL: Duration = Duration::from_millis(30);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadlessRunInfo {
    pub run_id: String,
    pub proxy_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cert_path: Option<String>,
    pub intercept_hosts: Vec<String>,
}

struct ManagedRun {
    child: Child,
    stdin: Option<ChildStdin>,
    info: HeadlessRunInfo,
    rules: RulePublisher,
}

struct RulePublisher {
    data_dir: PathBuf,
    run_id: String,
    confirmed: Vec<HeadlessRuleEntry>,
    // This counter tracks attempts, including failed publications and repairs.
    generation: u64,
    sync: RuleSync,
    ack_timeout: Duration,
}

#[derive(Debug, PartialEq, Eq)]
enum RuleSync {
    Confirmed,
    NeedsRestore,
    Restoring,
}

#[derive(Default)]
pub struct HeadlessController {
    run: Mutex<Option<ManagedRun>>,
}

impl HeadlessController {
    pub async fn start(
        &self,
        data_dir: &Path,
        intercept_hosts: Vec<String>,
        port: u16,
    ) -> Result<HeadlessRunInfo, ToolError> {
        let mut guard = self.run.lock().await;
        if let Some(run) = guard.as_mut() {
            match run.child.try_wait() {
                Ok(None) => {
                    return Err(ToolError::new(
                        "HEADLESS_RUNTIME_BUSY",
                        "This MCP process already owns a headless capture.",
                    )
                    .with_details(serde_json::json!({ "runId": run.info.run_id })));
                }
                Ok(Some(_)) | Err(_) => *guard = None,
            }
        }
        match aiproxy_db::connection::DataDirOwner::claim(data_dir) {
            Ok(Some(_owner)) => {}
            Ok(None) => {
                return Err(ToolError::new(
                    "HEADLESS_RUNTIME_BUSY",
                    "Another AIProxy process owns this capture directory. Stop its capture in that process before starting an MCP-owned run.",
                ));
            }
            Err(error) => {
                return Err(ToolError::new(
                    "HEADLESS_START_FAILED",
                    format!("Could not check capture directory ownership: {error}"),
                ));
            }
        }
        let _ = fs::remove_file(data_dir.join(RULES_FILE));
        let _ = fs::remove_file(data_dir.join(RULES_APPLIED_FILE));
        let binary = capture_binary()?;
        let cert_path = if intercept_hosts.is_empty() {
            None
        } else {
            Some(initialize_ca(&binary, data_dir).await?)
        };
        let mut command = Command::new(&binary);
        command
            .arg("--data-dir")
            .arg(data_dir)
            .arg("run")
            .arg("--port")
            .arg(port.to_string())
            .arg("--agent-controlled")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for host in &intercept_hosts {
            command.arg("--intercept-host").arg(host);
        }
        let mut child = command.spawn().map_err(|error| {
            ToolError::new(
                "HEADLESS_START_FAILED",
                format!("Could not start the headless capture process: {error}"),
            )
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            ToolError::new(
                "HEADLESS_START_FAILED",
                "The headless capture process did not expose a readiness stream.",
            )
        })?;
        let mut lines = BufReader::new(stdout);
        let mut line = String::new();
        let ready = timeout(READY_TIMEOUT, lines.read_line(&mut line))
            .await
            .map_err(|_| {
                ToolError::new(
                    "HEADLESS_START_TIMEOUT",
                    "Timed out waiting for headless capture readiness.",
                )
                .with_details(serde_json::json!({ "timeoutMs": READY_TIMEOUT.as_millis() as u64 }))
            })?
            .map_err(|error| {
                ToolError::new(
                    "HEADLESS_START_FAILED",
                    format!("Could not read headless capture readiness: {error}"),
                )
            })?;
        let ready_json = serde_json::from_str::<Value>(line.trim()).ok();
        let ready_event = ready_json.as_ref().and_then(|value| {
            (value.get("event").and_then(Value::as_str) == Some("ready"))
                .then_some(())
                .and_then(|()| {
                    Some((
                        value_string(value, "runId")?,
                        value_string(value, "proxyUrl")?,
                    ))
                })
        });
        let Some((run_id, proxy_url)) = ready_event else {
            let status = child.try_wait().ok().flatten();
            if status.is_none() {
                let _ = child.start_kill();
            }
            let _ = child.wait().await;
            return Err(ToolError::new(
                "HEADLESS_START_FAILED",
                if ready == 0 {
                    "The headless capture process closed before becoming ready."
                } else {
                    "The headless capture process did not return a valid ready event."
                },
            ));
        };
        let info = HeadlessRunInfo {
            run_id,
            proxy_url,
            cert_path,
            intercept_hosts,
        };
        let stdin = child.stdin.take();
        *guard = Some(ManagedRun {
            child,
            stdin,
            info: info.clone(),
            rules: RulePublisher::new(data_dir, &info.run_id),
        });
        Ok(info)
    }

    pub async fn create_rule(
        &self,
        entry: HeadlessRuleEntry,
    ) -> Result<(HeadlessRuleEntry, usize), ToolError> {
        let mut guard = self.run.lock().await;
        let Some(run) = guard.as_mut() else {
            return Err(ToolError::new(
                "HEADLESS_RUNTIME_NOT_RUNNING",
                "Start a headless capture with headless_start before adding a rule.",
            ));
        };
        run.rules.create(entry).await
    }

    pub async fn remove_rules(&self, ids: &[String]) -> Result<(Vec<String>, usize), ToolError> {
        let mut guard = self.run.lock().await;
        let Some(run) = guard.as_mut() else {
            return Ok((Vec::new(), 0));
        };
        run.rules.remove(ids).await
    }

    pub async fn list_rules(&self) -> Result<Vec<HeadlessRuleEntry>, ToolError> {
        let mut guard = self.run.lock().await;
        let Some(run) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        run.rules.list()
    }

    pub async fn stop(&self) -> Result<Option<HeadlessRunInfo>, ToolError> {
        let mut guard = self.run.lock().await;
        let Some(mut run) = guard.take() else {
            return Ok(None);
        };
        let mut write_failed = None;
        if let Some(mut stdin) = run.stdin.take()
            && let Err(error) = async {
                stdin.write_all(b"stop\n").await?;
                stdin.shutdown().await
            }
            .await
        {
            write_failed = Some(error.to_string());
        }
        let status = timeout(STOP_TIMEOUT, run.child.wait()).await;
        match status {
            Ok(Ok(status)) => {
                let _ = fs::remove_file(run.rules.data_dir.join(RULES_FILE));
                let _ = fs::remove_file(run.rules.data_dir.join(RULES_APPLIED_FILE));
                if let Some(error) = write_failed {
                    return Err(ToolError::new(
                        "HEADLESS_STOP_FAILED",
                        format!("Could not send the stop request: {error}"),
                    )
                    .with_details(serde_json::json!({ "runId": run.info.run_id })));
                }
                if !status.success() {
                    return Err(ToolError::new(
                        "HEADLESS_STOP_FAILED",
                        format!(
                            "The headless capture process exited with status {} while stopping.",
                            status.code().unwrap_or(-1)
                        ),
                    )
                    .with_details(serde_json::json!({ "runId": run.info.run_id })));
                }
                Ok(Some(run.info))
            }
            _ => {
                let _ = run.child.start_kill();
                let _ = run.child.wait().await;
                Err(ToolError::new(
                    "HEADLESS_STOP_TIMEOUT",
                    "Timed out waiting for headless capture to drain and exit; the process was terminated.",
                )
                .with_details(serde_json::json!({
                    "runId": run.info.run_id,
                    "timeoutMs": STOP_TIMEOUT.as_millis() as u64
                })))
            }
        }
    }
}

impl RulePublisher {
    fn new(data_dir: &Path, run_id: &str) -> Self {
        Self {
            data_dir: data_dir.to_owned(),
            run_id: run_id.to_owned(),
            confirmed: Vec::new(),
            generation: 0,
            sync: RuleSync::Confirmed,
            ack_timeout: RULE_ACK_TIMEOUT,
        }
    }

    async fn create(
        &mut self,
        entry: HeadlessRuleEntry,
    ) -> Result<(HeadlessRuleEntry, usize), ToolError> {
        self.reconcile().await?;
        if self.confirmed.iter().any(|rule| rule.id == entry.id) {
            return Err(ToolError::invalid("A rule with this id already exists."));
        }
        let mut next = self.confirmed.clone();
        next.push(entry.clone());
        self.publish(next).await?;
        if !self.confirmed.iter().any(|rule| rule.id == entry.id) {
            return Err(ToolError::new(
                "HEADLESS_RULE_TIMEOUT",
                "The rule expired before the capture runtime confirmed it.",
            ));
        }
        Ok((entry, self.confirmed.len()))
    }

    async fn remove(&mut self, ids: &[String]) -> Result<(Vec<String>, usize), ToolError> {
        self.reconcile().await?;
        let removed: Vec<_> = self
            .confirmed
            .iter()
            .filter(|rule| ids.contains(&rule.id))
            .map(|rule| rule.id.clone())
            .collect();
        if !removed.is_empty() {
            let next = self
                .confirmed
                .iter()
                .filter(|rule| !ids.contains(&rule.id))
                .cloned()
                .collect();
            self.publish(next).await?;
        }
        Ok((removed, self.confirmed.len()))
    }

    fn list(&mut self) -> Result<Vec<HeadlessRuleEntry>, ToolError> {
        // The list tool is read-only. It may observe a late repair ack, but
        // only a mutation may write another snapshot.
        if self.refresh() {
            Ok(self.confirmed.clone())
        } else {
            Err(self.sync_error("RESTORE_UNCONFIRMED"))
        }
    }

    fn refresh(&mut self) -> bool {
        self.prune_expired();
        if self.sync == RuleSync::Restoring && self.current_ack().is_some_and(|ack| ack.ok) {
            self.sync = RuleSync::Confirmed;
        }
        self.sync == RuleSync::Confirmed
    }

    fn sync_error(&self, cause: &str) -> ToolError {
        ToolError::new(
            "HEADLESS_RULE_SYNC_FAILED",
            "Restoration of the previous rules is unconfirmed. Retry or stop the capture.",
        )
        .retryable(true)
        .with_details(serde_json::json!({
            "runId": self.run_id,
            "generation": self.generation,
            "cause": cause,
        }))
    }

    fn prune_expired(&mut self) {
        let now = chrono::Utc::now();
        self.confirmed.retain(|rule| {
            chrono::DateTime::parse_from_rfc3339(&rule.expires_at)
                .is_ok_and(|expires| expires.with_timezone(&chrono::Utc) > now)
        });
    }

    async fn publish(&mut self, rules: Vec<HeadlessRuleEntry>) -> Result<(), ToolError> {
        let candidate = self.stage(rules)?;
        // From this point even cancellation requires reconciliation on the next call.
        self.sync = RuleSync::NeedsRestore;
        if let Err(error) = self.wait_for_ack().await {
            self.reconcile().await?;
            return Err(error);
        }
        self.confirmed = candidate.rules;
        self.sync = RuleSync::Confirmed;
        self.prune_expired();
        Ok(())
    }

    // The child may have applied an unacknowledged change. Reassert the last
    // confirmed rules with a fresh generation before attempting a new mutation.
    async fn reconcile(&mut self) -> Result<(), ToolError> {
        if self.refresh() {
            return Ok(());
        }
        self.sync = RuleSync::NeedsRestore;
        let result = match self.stage(self.confirmed.clone()) {
            Ok(_) => {
                self.sync = RuleSync::Restoring;
                self.wait_for_ack().await
            }
            Err(error) => Err(error),
        };
        result.map_err(|error| self.sync_error(&error.code))?;
        self.sync = RuleSync::Confirmed;
        self.prune_expired();
        Ok(())
    }

    fn stage(&mut self, rules: Vec<HeadlessRuleEntry>) -> Result<HeadlessRuleSnapshot, ToolError> {
        self.generation = self.generation.checked_add(1).ok_or_else(|| {
            ToolError::new("HEADLESS_RULE_FAILED", "Rule generation limit reached.")
        })?;
        let snapshot = HeadlessRuleSnapshot {
            run_id: self.run_id.clone(),
            generation: self.generation,
            rules,
        };
        validate_headless_snapshot_limits(&snapshot).map_err(|error| {
            ToolError::new(
                "HEADLESS_RULE_FAILED",
                format!("Could not publish headless rules: {error}"),
            )
        })?;
        write_rules_json(&self.data_dir, RULES_FILE, &snapshot).map_err(|error| {
            ToolError::new(
                "HEADLESS_RULE_FAILED",
                format!("Could not publish headless rules: {error}"),
            )
        })?;
        Ok(snapshot)
    }

    fn current_ack(&self) -> Option<HeadlessRuleAck> {
        let bytes = fs::read(self.data_dir.join(RULES_APPLIED_FILE)).ok()?;
        let ack = serde_json::from_slice::<HeadlessRuleAck>(&bytes).ok()?;
        (ack.run_id == self.run_id && ack.generation == self.generation).then_some(ack)
    }

    async fn wait_for_ack(&self) -> Result<(), ToolError> {
        let deadline = tokio::time::Instant::now() + self.ack_timeout;
        loop {
            if let Some(ack) = self.current_ack() {
                return if ack.ok {
                    Ok(())
                } else {
                    Err(ToolError::new(
                        "HEADLESS_RULE_REJECTED",
                        ack.error
                            .unwrap_or_else(|| "The capture runtime rejected the rule set.".into()),
                    ))
                };
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ToolError::new(
                    "HEADLESS_RULE_TIMEOUT",
                    "Timed out waiting for the capture runtime to apply the rules.",
                ));
            }
            tokio::time::sleep(RULE_ACK_POLL).await;
        }
    }
}

fn value_string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn capture_binary() -> Result<PathBuf, ToolError> {
    let executable = std::env::current_exe().map_err(|error| {
        ToolError::new(
            "HEADLESS_START_FAILED",
            format!("Could not locate the MCP executable: {error}"),
        )
    })?;
    let directory = executable.parent().ok_or_else(|| {
        ToolError::new(
            "HEADLESS_START_FAILED",
            "The MCP executable has no directory for its capture companion.",
        )
    })?;
    let name = format!("aiproxy-capture{}", std::env::consts::EXE_SUFFIX);
    let path = directory.join(name);
    if !path.is_file() {
        return Err(ToolError::new(
            "HEADLESS_CAPTURE_MISSING",
            "aiproxy-capture is not installed next to the MCP service. Install the matching desktop or headless package.",
        ));
    }
    Ok(path)
}

async fn initialize_ca(binary: &Path, data_dir: &Path) -> Result<String, ToolError> {
    let output = Command::new(binary)
        .arg("--data-dir")
        .arg(data_dir)
        .arg("ca")
        .arg("init")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|error| {
            ToolError::new(
                "HEADLESS_START_FAILED",
                format!("Could not prepare the headless CA: {error}"),
            )
        })?;
    if !output.status.success() {
        return Err(ToolError::new(
            "HEADLESS_START_FAILED",
            "Could not prepare the headless CA. Check the dedicated data directory and CA files.",
        )
        .with_details(serde_json::json!({
            "stage": "caInit",
            "exitCode": output.status.code()
        })));
    }
    let value: Value = serde_json::from_slice(&output.stdout).map_err(|_| {
        ToolError::new(
            "HEADLESS_START_FAILED",
            "The headless CA initializer returned an invalid result.",
        )
    })?;
    value
        .get("certPath")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            ToolError::new(
                "HEADLESS_START_FAILED",
                "The headless CA initializer did not return a certificate path.",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> HeadlessRuleEntry {
        HeadlessRuleEntry {
            id: id.into(),
            kind: "map".into(),
            host_lock: None,
            expires_at: (chrono::Utc::now() + chrono::Duration::minutes(10)).to_rfc3339(),
            rule: serde_json::json!({ "id": id }),
        }
    }

    fn snapshot(dir: &Path) -> HeadlessRuleSnapshot {
        serde_json::from_slice(&fs::read(dir.join(RULES_FILE)).unwrap()).unwrap()
    }

    fn acknowledge(dir: &Path, run_id: &str, generation: u64) {
        HeadlessRuleAck {
            run_id: run_id.into(),
            generation,
            ok: true,
            error: None,
        }
        .write_to(dir)
        .unwrap();
    }

    #[tokio::test]
    async fn late_create_ack_cannot_confirm_a_same_size_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = RulePublisher::new(dir.path(), "run");
        rules.ack_timeout = Duration::ZERO;
        let failed = rules.create(entry("A")).await.unwrap_err();
        assert_eq!(failed.code, "HEADLESS_RULE_SYNC_FAILED");
        let repair = snapshot(dir.path());
        assert_eq!(repair.generation, 2);
        assert!(repair.rules.is_empty());
        acknowledge(dir.path(), "run", repair.generation);
        assert!(rules.list().unwrap().is_empty());

        acknowledge(dir.path(), "run", 1);
        rules.ack_timeout = RULE_ACK_TIMEOUT;
        {
            let mut pending = std::pin::pin!(rules.create(entry("B")));
            tokio::select! {
                biased;
                result = &mut pending => panic!("stale acknowledgement completed B: {result:?}"),
                _ = std::future::ready(()) => {}
            }
            let next = snapshot(dir.path());
            assert_eq!(next.generation, 3);
            assert_eq!(next.rules[0].id, "B");
            acknowledge(dir.path(), "run", next.generation);
            pending.await.unwrap();
        }

        let listed = rules.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "B");
    }

    #[tokio::test]
    async fn unconfirmed_removal_restores_the_last_confirmed_rules_and_blocks_stale_reads() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = RulePublisher::new(dir.path(), "run");
        rules.confirmed.push(entry("A"));
        rules.ack_timeout = Duration::ZERO;

        let failed = rules.remove(&["A".into()]).await.unwrap_err();

        assert_eq!(failed.code, "HEADLESS_RULE_SYNC_FAILED");
        let repair = snapshot(dir.path());
        assert_eq!(repair.generation, 2);
        assert_eq!(repair.rules[0].id, "A");
        acknowledge(dir.path(), "run", 1);
        assert_eq!(rules.list().unwrap_err().code, "HEADLESS_RULE_SYNC_FAILED");
        assert_eq!(snapshot(dir.path()).generation, 2);
        let blocked = rules.create(entry("B")).await.unwrap_err();
        assert_eq!(blocked.code, "HEADLESS_RULE_SYNC_FAILED");
        let retry = snapshot(dir.path());
        assert_eq!(retry.generation, 3);
        assert_eq!(retry.rules[0].id, "A");
        acknowledge(dir.path(), "run", retry.generation);
        assert_eq!(rules.list().unwrap()[0].id, "A");
    }

    #[tokio::test]
    async fn another_run_cannot_acknowledge_the_same_generation() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = RulePublisher::new(dir.path(), "run");
        rules.ack_timeout = Duration::ZERO;
        acknowledge(dir.path(), "old-run", 1);

        let failed = rules.create(entry("A")).await.unwrap_err();

        assert_eq!(failed.code, "HEADLESS_RULE_SYNC_FAILED");
        assert!(snapshot(dir.path()).rules.is_empty());
    }

    #[tokio::test]
    async fn rejected_candidate_returns_its_error_after_confirmed_repair() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = RulePublisher::new(dir.path(), "run");
        HeadlessRuleAck {
            run_id: "run".into(),
            generation: 1,
            ok: false,
            error: Some("invalid map rule".into()),
        }
        .write_to(dir.path())
        .unwrap();

        let (result, ()) = tokio::join!(
            biased;
            rules.create(entry("A")),
            async {
                let repair = snapshot(dir.path());
                assert_eq!(repair.generation, 2);
                assert!(repair.rules.is_empty());
                acknowledge(dir.path(), "run", repair.generation);
            }
        );

        assert_eq!(result.unwrap_err().code, "HEADLESS_RULE_REJECTED");
        assert!(rules.list().unwrap().is_empty());
    }

    #[tokio::test]
    async fn expired_rule_cannot_be_reported_as_created() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = RulePublisher::new(dir.path(), "run");
        let mut expired = entry("A");
        expired.expires_at = "2000-01-01T00:00:00Z".into();
        acknowledge(dir.path(), "run", 1);

        let failed = rules.create(expired).await.unwrap_err();

        assert_eq!(failed.code, "HEADLESS_RULE_TIMEOUT");
        assert!(rules.list().unwrap().is_empty());
    }

    #[tokio::test]
    async fn exhausted_generation_never_wraps() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = RulePublisher::new(dir.path(), "run");
        rules.generation = u64::MAX;

        let failed = rules.create(entry("A")).await.unwrap_err();

        assert_eq!(failed.code, "HEADLESS_RULE_FAILED");
        assert!(!dir.path().join(RULES_FILE).exists());
    }

    #[tokio::test]
    async fn expired_rule_id_can_be_recreated_after_pruning() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = RulePublisher::new(dir.path(), "run");
        let mut expired = entry("A");
        expired.expires_at = "2000-01-01T00:00:00Z".into();
        expired.rule = serde_json::json!({ "id": "A", "marker": "expired" });
        let old_expires_at = expired.expires_at.clone();
        rules.confirmed.push(expired);

        let replacement = entry("A");
        {
            let mut pending = std::pin::pin!(rules.create(replacement.clone()));
            tokio::select! {
                biased;
                result = &mut pending => panic!("create completed before acknowledgement: {result:?}"),
                _ = std::future::ready(()) => {}
            }
            let staged = snapshot(dir.path());
            assert_eq!(staged.generation, 1);
            assert_eq!(staged.rules.len(), 1);
            assert_eq!(staged.rules[0].id, "A");
            assert_ne!(staged.rules[0].expires_at, old_expires_at);
            acknowledge(dir.path(), "run", staged.generation);
            pending.await.unwrap();
        }

        let listed = rules.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "A");
        assert_eq!(listed[0].expires_at, replacement.expires_at);
    }

    #[tokio::test]
    async fn active_rule_id_cannot_be_duplicated() {
        let dir = tempfile::tempdir().unwrap();
        let mut rules = RulePublisher::new(dir.path(), "run");
        rules.confirmed.push(entry("A"));

        let error = rules.create(entry("A")).await.unwrap_err();

        assert_eq!(error.code, "INVALID_ARGUMENT");
        assert!(error.message.contains("already exists"));
        assert_eq!(rules.confirmed.len(), 1);
    }
}
