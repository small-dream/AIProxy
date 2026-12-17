//! P1-3 / CODE_REVIEW 7.6 static gate for Tauri commands.
//!
//! Synchronous `#[tauri::command]` handlers run inline on the IPC path. They
//! are only allowed to stay synchronous when they are pure in-memory / very
//! short getters; anything doing DB, file, subprocess, network, large-JSON or
//! CPU-heavy work must be `pub async fn` and offload through
//! `run_blocking_command`.
//!
//! The allowlist, blocking-API tokens and this scanner are shared with
//! `scripts/check-sync-commands.mjs` via `scripts/sync-command-allowlist.json`.
//! Keep both implementations in sync when the list changes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const ALLOWLIST_JSON: &str = include_str!("../../../../../scripts/sync-command-allowlist.json");

#[derive(Debug)]
struct CommandDef {
    file: PathBuf,
    line: usize,
    name: String,
    is_async: bool,
    body: String,
}

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("read source directory {}: {error}", dir.display()));
    for entry in entries {
        let entry = entry.expect("read directory entry");
        let path = entry.path();
        if path.is_dir() {
            collect_rust_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

fn extract_fn_name(signature: &str) -> Option<String> {
    let after_fn = signature.split_once("fn ")?.1;
    let name: String = after_fn
        .chars()
        .take_while(|character| character.is_ascii_alphanumeric() || *character == '_')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Line-oriented parser matching `scripts/check-sync-commands.mjs`.
///
/// `cargo fmt` puts `#[tauri::command]` on its own line, the signature either
/// on the same line or after attributes/doc comments, and the closing brace of
/// a top-level command in column 0. Those invariants keep this scanner simple
/// and deterministic; parse failures fail the test instead of silently
/// skipping a command.
fn parse_commands(file: &Path, source: &str) -> Result<Vec<CommandDef>, String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut commands = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        if !lines[index].trim_start().starts_with("#[tauri::command") {
            index += 1;
            continue;
        }
        let attribute_line = index + 1;
        let mut signature_start = index + 1;
        while signature_start < lines.len() {
            let trimmed = lines[signature_start].trim();
            if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with("#[") {
                signature_start += 1;
                continue;
            }
            break;
        }
        if signature_start >= lines.len() {
            return Err(format!(
                "{}:{attribute_line}: #[tauri::command] is not followed by a function",
                file.display()
            ));
        }

        let mut signature = String::new();
        let mut signature_end = signature_start;
        loop {
            if signature_end >= lines.len() {
                return Err(format!(
                    "{}:{}: could not find the end of the command signature",
                    file.display(),
                    signature_start + 1
                ));
            }
            signature.push_str(lines[signature_end]);
            signature.push('\n');
            if lines[signature_end].contains('{') || lines[signature_end].contains(';') {
                break;
            }
            signature_end += 1;
        }

        let name = extract_fn_name(&signature).ok_or_else(|| {
            format!(
                "{}:{}: could not parse the command function name",
                file.display(),
                signature_start + 1
            )
        })?;
        let is_async = signature.contains("async fn");

        let mut end = signature_end;
        while end < lines.len() && !lines[end].starts_with('}') {
            end += 1;
        }
        if end >= lines.len() {
            return Err(format!(
                "{}:{}: could not find the end of command `{name}`",
                file.display(),
                signature_start + 1
            ));
        }

        commands.push(CommandDef {
            file: file.to_path_buf(),
            line: signature_start + 1,
            name,
            is_async,
            body: lines[signature_start..=end].join("\n"),
        });
        index = end + 1;
    }
    Ok(commands)
}

#[test]
fn synchronous_tauri_commands_stay_pure_memory_and_within_the_allowlist() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let src_root = manifest_dir.join("src");
    let mut files = Vec::new();
    collect_rust_files(&src_root, &mut files);
    files.sort();

    let allowlist: serde_json::Value = serde_json::from_str(ALLOWLIST_JSON)
        .expect("scripts/sync-command-allowlist.json is valid JSON");
    let allowed = allowlist["allowedSynchronousCommands"]
        .as_object()
        .expect("allowedSynchronousCommands must be an object");
    let blocking_patterns: Vec<&str> = allowlist["blockingPatterns"]
        .as_array()
        .expect("blockingPatterns must be an array")
        .iter()
        .map(|value| value.as_str().expect("blocking pattern must be a string"))
        .collect();

    let mut commands = Vec::new();
    let mut parse_errors = Vec::new();
    for file in &files {
        let source = std::fs::read_to_string(file)
            .unwrap_or_else(|error| panic!("read {}: {error}", file.display()));
        match parse_commands(file, &source) {
            Ok(mut parsed) => commands.append(&mut parsed),
            Err(error) => parse_errors.push(error),
        }
    }
    assert!(
        parse_errors.is_empty(),
        "could not parse #[tauri::command] definitions:\n- {}",
        parse_errors.join("\n- ")
    );

    // Guard against a parser change silently making the gate vacuous: the
    // baseline is 123 commands, and any new command only raises this count.
    assert!(
        commands.len() >= 100,
        "scanner found only {} #[tauri::command] definitions under {}; refusing to pass a vacuous gate",
        commands.len(),
        src_root.display()
    );

    let mut failures = Vec::new();
    let mut seen_sync: BTreeMap<String, String> = BTreeMap::new();
    for command in commands.iter().filter(|command| !command.is_async) {
        let relative = command
            .file
            .strip_prefix(manifest_dir)
            .unwrap_or(&command.file)
            .display()
            .to_string();
        let location = format!("{relative}:{}", command.line);

        if let Some(previous) = seen_sync.insert(command.name.clone(), location.clone()) {
            failures.push(format!(
                "{location}: duplicate synchronous command `{}` (also at {previous})",
                command.name
            ));
        }
        if !allowed.contains_key(command.name.as_str()) {
            failures.push(format!(
                "{location}: synchronous #[tauri::command] `{}` is not allowlisted. \
                 Make it `pub async fn` and offload DB/file/subprocess/network/large-JSON/CPU work \
                 through `run_blocking_command`, or add a pure-memory justification to \
                 scripts/sync-command-allowlist.json.",
                command.name
            ));
        }
        for pattern in &blocking_patterns {
            if command.body.contains(pattern) {
                failures.push(format!(
                    "{location}: allowlisted synchronous command `{}` calls blocking API token `{pattern}`. \
                     Only pure in-memory handlers may stay synchronous; migrate it to \
                     `pub async fn` + `run_blocking_command`.",
                    command.name
                ));
            }
        }
    }

    for name in allowed.keys() {
        if !seen_sync.contains_key(name) {
            failures.push(format!(
                "scripts/sync-command-allowlist.json lists `{name}` but no synchronous #[tauri::command] \
                 with that name exists. Remove the stale entry (or restore the command)."
            ));
        }
    }

    let sync_count = commands.iter().filter(|command| !command.is_async).count();
    let async_count = commands.len() - sync_count;
    assert!(
        failures.is_empty(),
        "Tauri command boundary gate failed ({commands_count} commands checked: {async_count} async, {sync_count} sync):\n- {}",
        failures.join("\n- "),
        commands_count = commands.len()
    );
    assert_eq!(
        sync_count,
        allowed.len(),
        "every allowlisted command must remain synchronous and every synchronous command must be allowlisted"
    );
}

#[test]
fn command_scanner_recognizes_sync_and_async_definitions() {
    // Build the attribute text at runtime so this sample is not itself picked
    // up as a command definition by the scanners (which read every src/**/*.rs).
    let source = r#"
{attr}
pub fn pure_sync_getter(state: State<'_, Arc<AppState>>) -> Option<String> {
    state.read_status().port.map(|port| port.to_string())
}

/// Doc comment.
{attr}
#[allow(clippy::too_many_arguments)]
pub async fn offloaded_command(
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    run_blocking_command("offloaded_command", || Ok(())).await
}
"#
    .replace("{attr}", concat!("#[tauri::", "command]"));
    let parsed = parse_commands(Path::new("sample.rs"), &source).expect("parse sample commands");
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].name, "pure_sync_getter");
    assert!(!parsed[0].is_async);
    assert!(parsed[0].body.contains("read_status"));
    assert_eq!(parsed[1].name, "offloaded_command");
    assert!(parsed[1].is_async);
    assert!(parsed[1].body.contains("run_blocking_command"));
}
