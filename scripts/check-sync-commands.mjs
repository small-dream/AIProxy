#!/usr/bin/env node
// P1-3 / CODE_REVIEW 7.6 static gate for Tauri commands.
//
// Fails CI when:
//   1. a synchronous `#[tauri::command]` is added without being justified in
//      scripts/sync-command-allowlist.json (synchronous commands run inline on
//      the IPC path; DB/file/subprocess/network/large-JSON/CPU work must be
//      `pub async fn` + `run_blocking_command`);
//   2. an allowlisted synchronous command is no longer synchronous/present
//      (stale allowlist), or contains a known blocking API;
//   3. the scanner finds no commands at all (broken parser guard).
//
// Run with: node scripts/check-sync-commands.mjs

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "..");
const allowlistPath = path.join(scriptDir, "sync-command-allowlist.json");
const srcRoot = path.join(repoRoot, "apps", "desktop", "src-tauri", "src");

function fail(message) {
  console.error(`check-sync-commands: ${message}`);
  process.exitCode = 1;
}

function collectRustFiles(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      collectRustFiles(full, out);
    } else if (entry.isFile() && entry.name.endsWith(".rs")) {
      out.push(full);
    }
  }
  return out;
}

/**
 * Parse `#[tauri::command]` definitions using the same line-oriented rules as
 * the Rust regression test in commands/sync_command_audit_tests.rs.
 * Returns { file, line, name, isAsync, body }.
 */
function parseCommands(file, source) {
  const lines = source.split(/\r?\n/);
  const commands = [];
  for (let i = 0; i < lines.length; i += 1) {
    const trimmed = lines[i].trim();
    if (!trimmed.startsWith("#[tauri::command")) {
      continue;
    }
    let j = i + 1;
    while (j < lines.length) {
      const next = lines[j].trim();
      if (next === "" || next.startsWith("//") || next.startsWith("#[")) {
        j += 1;
        continue;
      }
      break;
    }
    if (j >= lines.length) {
      fail(`${path.relative(repoRoot, file)}:${i + 1}: #[tauri::command] is not followed by a function`);
      continue;
    }
    let signature = "";
    let signatureEnd = j;
    while (signatureEnd < lines.length) {
      signature += `${lines[signatureEnd]}\n`;
      if (lines[signatureEnd].includes("{") || lines[signatureEnd].includes(";")) {
        break;
      }
      signatureEnd += 1;
    }
    const nameMatch = signature.match(/\bfn\s+([A-Za-z_][A-Za-z0-9_]*)/);
    if (!nameMatch) {
      fail(`${path.relative(repoRoot, file)}:${j + 1}: could not parse command function signature`);
      continue;
    }
    const isAsync = /\basync\s+fn\b/.test(signature);
    // `cargo fmt` puts the closing brace of a top-level function in column 0.
    let end = signatureEnd;
    while (end < lines.length && !lines[end].startsWith("}")) {
      end += 1;
    }
    if (end >= lines.length) {
      fail(`${path.relative(repoRoot, file)}:${j + 1}: could not find the end of command ${nameMatch[1]}`);
      continue;
    }
    commands.push({
      file,
      line: j + 1,
      name: nameMatch[1],
      isAsync,
      body: lines.slice(j, end + 1).join("\n"),
    });
  }
  return commands;
}

const allowlist = JSON.parse(fs.readFileSync(allowlistPath, "utf8"));
const allowed = allowlist.allowedSynchronousCommands;
const blockingPatterns = allowlist.blockingPatterns;
if (!allowed || typeof allowed !== "object" || !Array.isArray(blockingPatterns)) {
  fail("sync-command-allowlist.json is malformed");
  process.exit(1);
}

const files = collectRustFiles(srcRoot);
const commands = files.flatMap((file) => parseCommands(file, fs.readFileSync(file, "utf8")));
if (commands.length < 100) {
  fail(`scanner found only ${commands.length} #[tauri::command] definitions under ${path.relative(repoRoot, srcRoot)}; refusing to pass a vacuous check`);
}

const syncCommands = commands.filter((command) => !command.isAsync);
const asyncCount = commands.length - syncCommands.length;

const seen = new Map();
for (const command of syncCommands) {
  const rel = `${path.relative(repoRoot, command.file)}:${command.line}`;
  if (seen.has(command.name)) {
    fail(`duplicate synchronous command ${command.name} at ${rel} and ${seen.get(command.name)}`);
  }
  seen.set(command.name, rel);

  if (!Object.prototype.hasOwnProperty.call(allowed, command.name)) {
    fail(
      `${rel}: synchronous #[tauri::command] \`${command.name}\` is not allowlisted. ` +
        "Make it `pub async fn` and offload DB/file/subprocess/network/large-JSON/CPU work via `run_blocking_command`, " +
        "or add a pure-memory justification to scripts/sync-command-allowlist.json.",
    );
  }

  for (const pattern of blockingPatterns) {
    if (command.body.includes(pattern)) {
      fail(
        `${rel}: allowlisted synchronous command \`${command.name}\` calls blocking API token \`${pattern}\`. ` +
          "Only pure in-memory handlers may stay synchronous; migrate it to `pub async fn` + `run_blocking_command`.",
      );
    }
  }
}

for (const [name, reason] of Object.entries(allowed)) {
  if (!seen.has(name)) {
    fail(
      `scripts/sync-command-allowlist.json lists \`${name}\` (${reason}) but no synchronous #[tauri::command] with that name exists. ` +
        "Remove the stale entry (or restore the command).",
    );
  }
}

if (process.exitCode) {
  console.error(
    `check-sync-commands: FAILED (${commands.length} commands checked: ${asyncCount} async, ${syncCommands.length} sync).`,
  );
} else {
  console.log(
    `check-sync-commands: OK (${commands.length} #[tauri::command] definitions: ${asyncCount} async, ${syncCommands.length} allowlisted synchronous).`,
  );
}
