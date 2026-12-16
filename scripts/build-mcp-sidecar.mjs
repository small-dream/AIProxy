#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const repoRoot = path.resolve(__dirname, "..");
const tauriDir = path.join(repoRoot, "apps", "desktop", "src-tauri");
const binariesDir = path.join(tauriDir, "binaries");
const sidecars = ["aiproxy-mcp", "aiproxy-capture"];

const cli = parseCommandLine(process.argv.slice(2));
if (cli.help) {
  printUsage();
  process.exit(0);
}

const profile = cli.profile ?? "debug";
if (!["debug", "release"].includes(profile)) {
  console.error(`[aiproxy-sidecars] Unsupported profile "${profile}". Use debug or release.`);
  process.exit(1);
}

const tauriTarget = process.env.TAURI_ENV_TARGET_TRIPLE;
const cargoTarget = process.env.CARGO_BUILD_TARGET;
if (tauriTarget && cargoTarget && tauriTarget !== cargoTarget) {
  console.error(
    `[aiproxy-sidecars] Tauri target ${tauriTarget} differs from Cargo target ${cargoTarget}.`,
  );
  process.exit(1);
}
const target = tauriTarget || cargoTarget;
const triple = target || resolveHostTriple();
const outputDir = path.join(resolveTargetDirectory(), target || "", profile);
const suffix = triple.includes("-windows-") ? ".exe" : "";

console.log(`[aiproxy-sidecars] Building ${sidecars.join(", ")} (${profile}, ${triple})`);
const buildArgs = ["build", "--bins", ...sidecars.flatMap((name) => ["-p", name])];
if (target) {
  buildArgs.push("--target", target);
}
if (profile === "release") {
  buildArgs.push("--release");
}
run("cargo", buildArgs, repoRoot);

const artifacts = sidecars.map((name) => {
  const source = path.join(outputDir, `${name}${suffix}`);
  if (!fs.statSync(source, { throwIfNoEntry: false })?.isFile()) {
    console.error(`[aiproxy-sidecars] Cargo completed but the binary was not found at ${source}`);
    process.exit(1);
  }
  return { source, bundledPath: path.join(binariesDir, `${name}-${triple}${suffix}`) };
});

fs.mkdirSync(binariesDir, { recursive: true });
for (const { source, bundledPath } of artifacts) {
  fs.copyFileSync(source, bundledPath);
  if (process.platform !== "win32") {
    fs.chmodSync(bundledPath, 0o755);
  }
  console.log(`[aiproxy-sidecars] Binary ready: ${bundledPath}`);
}

function resolveHostTriple() {
  const result = spawnSync("rustc", ["-vV"], { cwd: repoRoot, encoding: "utf8" });
  if (result.status !== 0) {
    console.error("[aiproxy-sidecars] Could not resolve the host target triple with `rustc -vV`.");
    process.exit(1);
  }
  const match = result.stdout.match(/^host:\s*(\S+)$/m);
  if (!match) {
    console.error("[aiproxy-sidecars] `rustc -vV` did not report a host triple.");
    process.exit(1);
  }
  return match[1];
}

function resolveTargetDirectory() {
  if (process.env.CARGO_TARGET_DIR) {
    return path.resolve(repoRoot, process.env.CARGO_TARGET_DIR);
  }
  const result = spawnSync("cargo", ["metadata", "--no-deps", "--format-version", "1"], {
    cwd: repoRoot,
    encoding: "utf8",
  });
  if (result.status !== 0) {
    console.error("[aiproxy-sidecars] Could not resolve Cargo's target directory.");
    process.exit(1);
  }
  try {
    return JSON.parse(result.stdout).target_directory;
  } catch (error) {
    console.error(`[aiproxy-sidecars] Invalid cargo metadata: ${error.message}`);
    process.exit(1);
  }
}

function run(command, args, cwd) {
  const result = spawnSync(command, args, {
    cwd,
    shell: process.platform === "win32" && command.toLowerCase().endsWith(".cmd"),
    stdio: "inherit",
  });
  if (result.error) {
    console.error(`[aiproxy-sidecars] Failed to start ${command}: ${result.error.message}`);
    process.exit(1);
  }
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
}

function parseCommandLine(argv) {
  const parsed = { help: false, profile: undefined };
  for (let index = 0; index < argv.length; index += 1) {
    const value = argv[index];
    if (value === "--help" || value === "-h") parsed.help = true;
    if (value === "--profile") {
      parsed.profile = argv[index + 1];
      index += 1;
    }
  }
  return parsed;
}

function printUsage() {
  console.log("Usage: node scripts/build-mcp-sidecar.mjs [--profile debug|release]");
}
