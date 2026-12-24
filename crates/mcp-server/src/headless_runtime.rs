use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::protocol::ToolError;

const READY_TIMEOUT: Duration = Duration::from_secs(20);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
const RULES_FILE: &str = "headless-agent-rules.json";
const RULES_APPLIED_FILE: &str = "headless-agent-rules-applied.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadlessRuleEntry {
    pub id: String,
    pub kind: String,
    pub host_lock: Option<String>,
    pub expires_at: String,
    pub rule: Value,
}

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
    data_dir: PathBuf,
    rules: Vec<HeadlessRuleEntry>,
    generation: u64,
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
            data_dir: data_dir.to_path_buf(),
            rules: Vec::new(),
            generation: 0,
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
        if run.rules.iter().any(|rule| rule.id == entry.id) {
            return Err(ToolError::invalid("A rule with this id already exists."));
        }
        let mut next = run.rules.clone();
        next.push(entry.clone());
        let previous_rules = std::mem::replace(&mut run.rules, next);
        let previous_generation = run.generation;
        run.generation = run.generation.wrapping_add(1).max(1);
        if let Err(error) = publish_rules(run).await {
            run.rules = previous_rules;
            run.generation = previous_generation;
            return Err(error);
        }
        Ok((entry, run.rules.len()))
    }

    pub async fn remove_rules(&self, ids: &[String]) -> Result<(Vec<String>, usize), ToolError> {
        let mut guard = self.run.lock().await;
        let Some(run) = guard.as_mut() else {
            return Ok((Vec::new(), 0));
        };
        let mut removed = Vec::new();
        let next: Vec<_> = run
            .rules
            .iter()
            .filter(|rule| {
                if ids.contains(&rule.id) {
                    removed.push(rule.id.clone());
                    false
                } else {
                    true
                }
            })
            .cloned()
            .collect();
        if !removed.is_empty() {
            let previous_rules = std::mem::replace(&mut run.rules, next);
            let previous_generation = run.generation;
            run.generation = run.generation.wrapping_add(1).max(1);
            if let Err(error) = publish_rules(run).await {
                run.rules = previous_rules;
                run.generation = previous_generation;
                return Err(error);
            }
        }
        Ok((removed, run.rules.len()))
    }

    pub async fn list_rules(&self) -> Vec<HeadlessRuleEntry> {
        let guard = self.run.lock().await;
        let now = chrono::Utc::now();
        guard
            .as_ref()
            .map(|run| {
                run.rules
                    .iter()
                    .filter(|rule| {
                        chrono::DateTime::parse_from_rfc3339(&rule.expires_at)
                            .is_ok_and(|expires| expires.with_timezone(&chrono::Utc) > now)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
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
                let _ = fs::remove_file(run.data_dir.join(RULES_FILE));
                let _ = fs::remove_file(run.data_dir.join(RULES_APPLIED_FILE));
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

async fn publish_rules(run: &ManagedRun) -> Result<(), ToolError> {
    let payload = serde_json::json!({
        "generation": run.generation,
        "rules": run.rules,
    });
    let target = run.data_dir.join(RULES_FILE);
    let mut temporary = tempfile::NamedTempFile::new_in(&run.data_dir).map_err(|error| {
        ToolError::new(
            "HEADLESS_RULE_FAILED",
            format!("Could not stage headless rules: {error}"),
        )
    })?;
    serde_json::to_writer(&mut temporary, &payload).map_err(|error| {
        ToolError::new(
            "HEADLESS_RULE_FAILED",
            format!("Could not serialize headless rules: {error}"),
        )
    })?;
    use std::io::Write;
    temporary.write_all(b"\n").map_err(|error| {
        ToolError::new(
            "HEADLESS_RULE_FAILED",
            format!("Could not stage headless rules: {error}"),
        )
    })?;
    temporary.persist(&target).map_err(|error| {
        ToolError::new(
            "HEADLESS_RULE_FAILED",
            format!("Could not publish headless rules: {}", error.error),
        )
    })?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(contents) = fs::read_to_string(run.data_dir.join(RULES_APPLIED_FILE))
            && let Ok(value) = serde_json::from_str::<Value>(&contents)
            && value.get("generation").and_then(Value::as_u64) == Some(run.generation)
        {
            if value.get("ok").and_then(Value::as_bool) == Some(true) {
                return Ok(());
            }
            return Err(ToolError::new(
                "HEADLESS_RULE_REJECTED",
                value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("The capture runtime rejected the rule set."),
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ToolError::new(
                "HEADLESS_RULE_TIMEOUT",
                "Timed out waiting for the capture runtime to apply the rules.",
            ));
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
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
