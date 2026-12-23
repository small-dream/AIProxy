<div align="center">

# AIProxy

**Capture, rewrite, replay, compare — turn real traffic into evidence you and your AI agent can use.**

AIProxy is an open-source desktop proxy debugging tool for developers, QA engineers, and platform teams. Built with Tauri 2 + Rust, it captures and inspects HTTP / HTTPS / HTTP/2 and WebSocket traffic locally, decodes Protobuf / gRPC, replays and modifies requests, injects latency or failures, and lets Codex, Claude Code, Cursor, Google Antigravity, or DeepSeek Harness investigate real sessions through MCP.

[![GitHub Stars](https://img.shields.io/github/stars/small-dream/AIProxy?logo=github&label=Stars&color=f5b301)](https://github.com/small-dream/AIProxy/stargazers)
[![Latest release](https://img.shields.io/github/v/release/small-dream/AIProxy?label=release&color=2ea44f)](https://github.com/small-dream/AIProxy/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/small-dream/AIProxy/total?label=downloads&color=2ea44f)](https://github.com/small-dream/AIProxy/releases)
[![CI](https://github.com/small-dream/AIProxy/actions/workflows/ci.yml/badge.svg)](https://github.com/small-dream/AIProxy/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](./LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-blue)](#download)
[![MCP](https://img.shields.io/badge/MCP-Agent%20Ready-6f42c1)](#ai-agent-access)
[![Tauri](https://img.shields.io/badge/Tauri-2-orange)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-2024-dea584)](https://www.rust-lang.org)

[**Download latest release**](https://github.com/small-dream/AIProxy/releases/latest) · [Quick Start](#quick-start) · [AI Agent Access](#ai-agent-access) · [Features](#features) · [Build from Source](#build-from-source)

[简体中文（默认）](./README.md) | **English**

</div>

<p align="center">
  <a href="https://github.com/small-dream/AIProxy/releases/latest">
    <img src="./docs/screenshots/2.jpg" alt="AIProxy open-source packet capture and MCP debugging tool: three-pane session workspace with an HTTP request tree, structured JSON response, and capture status bar" width="920">
  </a>
</p>

<p align="center"><sub>Requests, responses, timing, and WebSocket messages in one local desktop workspace.</sub></p>

---

## Why AIProxy

AIProxy brings the whole network-debugging loop — **capture, inspect, compare, experiment, and verify** — into one open-source workspace. Debug by hand, or let a coding agent work from the same local session evidence.

| Common friction | How AIProxy helps |
|-----------------|-------------------|
| Capture, edit, replay, and compare live in different tools | One desktop workspace for the full capture → inspect → modify → replay → compare loop |
| HTTPS, WebSocket, mobile apps, and gRPC each need a different toolkit | System proxy takeover, MITM decryption, certificate QR setup, privacy-aware inspection, and Protobuf / gRPC frame decoding |
| AI needs exported HAR files and copied cURL commands to understand a request | Agents query real sessions over local MCP, extract fields, compare results, replay, or run controlled experiments — and cite `sessionId` values |
| Capture data and automation permissions are hard to trust | Data stays local; reads are redacted by default; write controls are off by default; audit logs contain metadata only |

Looking for an **open-source desktop alternative to Charles, Proxyman, or Whistle**, or a way to bring Claude Code, Codex, Cursor, and other coding agents into real API debugging? Start with the three steps below. No account is required, and captured traffic stays local.

## Quick Start

### 1. Install

Download the package for your platform from [GitHub Releases](https://github.com/small-dream/AIProxy/releases/latest): `.msi` or `.exe` on Windows, `.dmg` on macOS, and `.AppImage`, `.deb`, or `.rpm` on Linux. See [Download](#download) for package details and the unsigned-build notice.

### 2. Capture your first HTTPS request

Open AIProxy and follow the first-run **Setup Wizard**: generate and trust the local root certificate → start the proxy with SSL decryption → enable the system proxy, or point your HTTP / HTTPS proxy at `127.0.0.1:<port>` manually. Then use your browser or app normally and inspect requests, responses, timing, trailers, rule traces, and decoded Protobuf fields on the **Sessions** page.

> HTTPS inspection requires a trusted certificate and enabled SSL decryption. Automatic system proxy configuration works on Windows, macOS, and Linux desktops running GNOME or KDE; configure the proxy manually on other desktops. See [Certificate Setup and Troubleshooting](./apps/desktop/user-guides/en/certificate-setup.md) and [Session Inspection](./apps/desktop/user-guides/en/sessions.md).

### 3. Connect an AI agent

Open **Settings → Agent Access**, enable local Agent Access, and save. Under **Connect Agent Clients**, choose Codex, Claude Code, Cursor, Google Antigravity, or DeepSeek Harness, then follow the dialog to write the configuration and reload the client. New configurations default to **Read-only analysis**; adjust permissions for the task when needed. Full steps: [Agent Access Guide](./apps/desktop/user-guides/en/agent-access.md).

## AI Agent Access

Turn guessing into evidence. AIProxy runs a local MCP stdio sidecar that gives coding agents access to captured sessions — and lets them verify a hypothesis under explicit permissions.

- **Search and inspect**: find HTTP / WebSocket sessions by host, path, status code, failure kind, or keyword; wait for new traffic; or search JSON by field value.
- **Go deeper into fields**: read request / response headers and bodies, timing, and WebSocket messages; extract large JSON with `jsonPaths`; read decoded Protobuf / gRPC fields after a session type is confirmed.
- **Compare and summarize**: diff two sessions structurally, distinguishing visible-field differences from complete equality; optionally generate a Markdown summary with an OpenAI-compatible model after previewing the payload and local redaction.
- **Take controlled actions**: after explicit approval, replay requests, manage temporary rules or throttling, or run Rewrite / Map Local experiments with runtime evidence, verification, and rollback.
- **Diagnose AIProxy**: inspect bounded, redacted app status and log excerpts for certificate, proxy, capture, and connection failures.

> Try asking your agent:
>
> “Compare the failed `/api/checkout` request with the last successful run, cite the `sessionId`, and point out the header, JSON field, and timing differences.”

> **Local-first, permission-controlled.** The MCP server runs as a local stdio sidecar with no open network port, and audit logs record metadata only. You control read permissions, control permissions, and redaction; new configurations do not enable raw unredacted body reads, WebSocket reads, replay, or control capabilities. Once an agent reads captured content, it is sent to the model provider you choose; what gets exposed depends on the permissions and redaction policy you configure.

## HTTP/2, SSE, and Protobuf / gRPC

AIProxy does more than show requests — it understands streams, frames, and trailers in modern protocols.

- **HTTP/2 end to end** — capture and inspect HTTP/2 sessions, rewrite request and response bodies and JSON fields over HTTP/2, and inspect and forward response trailers. Switch back to HTTP/1.1 when troubleshooting.
- **SSE that stays streaming under rules** — response header rewrites, JSON field rewrites, and response throttling work on SSE responses while events continue to arrive as they are produced. Every rule hit, fallback, and undelivered result is traced.
- **Read Protobuf / gRPC** — import `.pb` / `.protoset` descriptor sets or a local root `.proto` source (compiled locally, imports included, with no `protoc` installation). After confirming a message type for a completed raw Protobuf, native gRPC, or gRPC-Web session, inspect per-frame decoded JSON, bounded hex previews, gRPC terminal status, and coverage.
- **Inspect gRPC streams in flight** — an eligible gRPC / gRPC-Web stream gets a live frame timeline with direction filters, pause-follow, and explicit unconfirmed single-frame previews. Live buffers stay in desktop process memory only; when the session completes, the view switches automatically to offline decoding.
- **Call gRPC from Compose** — switch to gRPC mode to make unary, server-streaming, client-streaming, and bidirectional calls. Edit Protobuf JSON and metadata, half-close or cancel, and inspect response headers, messages, trailers, and final status as they arrive. This workbench connects directly to the target, bypasses proxy rules, and does not write to sessions, HAR, MCP, or AI.
- **Compare fields and schemas** — Compare reports descriptor, message-type, and RPC-method differences, omitted fields, and uncompared frames separately. Truncated bodies or insufficient coverage are marked partial, so “no visible field differences” is never presented as complete equality.

> **Scope:** the live gRPC timeline is a read-only local observation view. Current scope does not include Protobuf field rewrites, script injection, gRPC server reflection, WebSocket binary Protobuf decoding, or field decoding in headless capture. See the [Protobuf / gRPC Guide](./apps/desktop/user-guides/en/protobuf-grpc.md) and [Streaming Responses and Workspace Scope](./apps/desktop/user-guides/en/streaming-and-workspace-scope.md).

## Screenshots

| JSON text view | Traffic insights |
|:---:|:---:|
| <img src="./docs/screenshots/1.jpg" alt="AIProxy packet capture JSON text view: raw JSON, syntax highlighting, search, and request details" width="100%"> | <img src="./docs/screenshots/3.jpg" alt="AIProxy Insights dashboard: request totals, error rate, timing, status codes, slow requests, and largest requests" width="100%"> |
| Raw JSON text, syntax highlighting, and search | Summary cards, status codes, host breakdown, and slow-request ranking |

## Features

### Capture & Protocols

- **HTTP / HTTPS / HTTP/2 / WebSocket** — decrypt HTTPS locally with MITM, and capture and inspect HTTP/2 sessions and WebSocket messages.
- **Mobile debugging** — capture iOS, Android, and HarmonyOS traffic over Wi-Fi with per-platform certificate setup and QR codes.
- **Live WebSocket inspection** — search, filter, and inspect messages; replay messages on an active connection or inject new ones.
- **System proxy takeover** — automatically configure the system proxy on Windows, macOS, and GNOME / KDE desktops while preserving the original settings, then restore them on stop; use manual configuration elsewhere.
- **Rich session inspection** — host / path grouping, focus and ignore, multi-select and keyboard navigation, group sorting, pinning, and marking; request / response headers and bodies, query parameters, forms, timing waterfall, trailers, and rule traces.
- **HAR import / export** — round-trip with other capture tools; export all sessions, the current filter, the current host, or selected sessions; save responses; copy cURL; optionally include decoded Protobuf results for confirmed sessions.

### Rules & Fault Injection

- **Rewrite rules** — modify headers, query parameters, status codes, and bodies at the request or response stage; supports HTTP/2 bodies and JSON fields, plus SSE rewrites that preserve streaming.
- **Mapping** — Map Local / Map Remote points requests at local files or another server; DNS mapping overrides domain resolution for domain switching and rollout tests.
- **Script rules** — write interception logic in JavaScript on the QuickJS runtime.
- **Breakpoints** — pause, inspect, modify, mock, or drop requests.
- **Throttling** — use global presets or target latency, bandwidth, and packet loss by URL, method, and stage.

### Debugging Workflow

- **Compose & Repeat** — edit and resend requests; gRPC mode supports four streaming call types against the origin directly.
- **Collections & environments** — save, organize, and batch-run reusable HTTP requests.
- **Session Compare** — diff overview, query parameters, headers, bodies, timing, and Protobuf / gRPC fields, with optional Markdown summaries.
- **Insights** — aggregate traffic by host, path, status code, and method; inspect slow and largest requests to find hotspots quickly.
- **Certificate Center** — generate a root CA, manage trust, and guide iOS, Android, and HarmonyOS devices through installation.
- **Bilingual offline help** — built-in Chinese and English guides cover certificates, capture, rules, protocols, troubleshooting, and Agent Access.

### Experience & Platforms

- **Desktop-first experience** — a Tauri 2 shell, React 19 frontend, and Rust 2024 core, with the same workflow across all three platforms.
- **Three platforms** — Windows, macOS, and Linux, with in-app update checks and automatic updates.
- **Bilingual UI** — English and 简体中文, following the system language by default and switchable in Settings.
- **Light / dark / system themes** — match your working environment.

## Headless Capture for Terminals & CI

Download the `aiproxy-headless` archive for your platform from Releases (desktop installers also bundle the matching CLI), or run `cargo build --locked --release -p aiproxy-capture -p aiproxy-mcp`. Add `aiproxy-capture` and `aiproxy-mcp` to PATH, and replace `DIR` with a new absolute path accessible only by you:

```text
aiproxy-capture --data-dir DIR init
aiproxy-capture --data-dir DIR agent-access enable
aiproxy-capture --data-dir DIR run --port 0
```

Read `proxyUrl` from stdout and point the test client explicitly at that proxy; configure the MCP client with `aiproxy-mcp --data-dir DIR`. No desktop app or system proxy takeover is required. HTTPS passes through by default, and only explicitly authorized hosts are decrypted. MCP exposes a read-only subset and does not include Protobuf / gRPC field decoding. For Android, the CLI can also run fixed `adb` actions and use `run --usb` to forward device traffic to the local proxy over USB without requiring the same Wi-Fi. See the [Headless capture guide](./apps/desktop/user-guides/en/agent-access.md#headless-capture-in-a-terminal-or-ci) for full steps, CA setup, and permission boundaries.

## Download

Pre-built installers are available on [GitHub Releases](https://github.com/small-dream/AIProxy/releases/latest).

| Platform | Typical installers |
|----------|--------------------|
| 🪟 Windows | `.msi` / `.exe` |
| 🍎 macOS | `.dmg` |
| 🐧 Linux | `.AppImage` / `.deb` / `.rpm` |

Choose the architecture shown on the release asset. After installation, check for updates in **Settings → Software Updates**.

> **Note:** Builds are currently unsigned. On macOS, a browser-downloaded app may be flagged by Gatekeeper as **“damaged and can’t be opened.”** On recent macOS versions, the usual right-click → Open shortcut does **not** bypass this. After dragging `AIProxy.app` to `/Applications`, clear the quarantine attribute:
>
> ```bash
> xattr -cr /Applications/AIProxy.app
> ```
>
> Adjust the path if the app lives elsewhere, for example `~/Downloads/AIProxy.app`. On Windows, SmartScreen may show a warning — confirm that the file came from this Release page, then click **More info** → **Run anyway**. For mobile capture, install and trust the AIProxy root certificate only on your own test devices.

## Build from Source

### Prerequisites

- [Node.js](https://nodejs.org/) 22.13+
- [pnpm](https://pnpm.io/) 10+
- [Rust](https://www.rust-lang.org/tools/install) (stable)

### Setup

```bash
git clone https://github.com/small-dream/AIProxy.git
cd AIProxy
pnpm install

# Install Tauri prerequisites once:
#   macOS:   bash scripts/setup/setup-macos.sh
#   Linux:   bash scripts/setup/setup-linux.sh
#   Windows: powershell -ExecutionPolicy Bypass -File .\scripts\setup\setup-windows.ps1
```

### Run

```bash
# Auto-detect the current platform
pnpm desktop:run

# Or select a platform explicitly
pnpm desktop:run:macos
pnpm desktop:run:windows
pnpm desktop:run:linux
```

### Build & Bundle

```bash
# Build the frontend
pnpm build

# Create distributable bundles (.dmg / .msi / .AppImage, etc.)
pnpm desktop:bundle:macos
pnpm desktop:bundle:windows
pnpm desktop:bundle:linux
```

### Development Logs

Development builds write structured logs to:

- Preferred: `logs/dev/aiproxy-desktop-dev.log`
- Fallback: `%TEMP%/aiproxy-dev/logs/dev/aiproxy-desktop-dev.log`

The previous log is cleared on every launch. When the certificate is trusted, the start button launches the proxy with HTTPS decryption enabled.

## Project Structure

Start with the [collaboration guide](./AGENTS.md) and follow the [task map](./docs/ARCHITECTURE.md#12-ai-友好型目录结构) to the relevant code. Both are in Simplified Chinese. If your tool needs explicit instructions, use the [English starter prompt](./CONTRIBUTING.md#working-with-ai-tools).

```text
apps/desktop/      Tauri 2 + React 19 desktop application
  src/             Frontend source (pages, features, components, i18n)
  src-tauri/       Rust Tauri shell + proxy integration
  user-guides/     Bilingual in-app guides
crates/            Rust core modules
  proxy-core/      Traffic capture, request forwarding, rule matching and execution
  rule-engine/     Script compilation and sandboxed execution
  protobuf/        Protobuf descriptor sets, compilation, and gRPC frame decoding
  tls-manager/     Certificate authority & TLS management
  db/              SQLite persistence layer
  capture-store/   Shared storage conversions for desktop and headless capture
  capture-cli/     Headless capture process
  adb/             Shared Android ADB actions and USB reverse forwarding
  mcp-server/      Local MCP server for AI agents
  agent-control/   Shared local IPC protocol for Agent control
  sys-util/        Cross-platform child process helpers
packages/          Shared TypeScript packages
  shared-types/    Frontend ↔ backend contracts
  ui-tokens/       Design tokens
  eslint-config/   Shared ESLint configuration
  tsconfig/        Shared TypeScript configuration
docs/              Specifications, architecture decisions, project and release records
scripts/           Setup, build, and release scripts
```

## Documentation

- [Documentation index](./docs/README.md)
- [Product requirements (PRD)](./docs/PRD.md)
- [Architecture](./docs/ARCHITECTURE.md)
- [API specification](./docs/API_SPEC.md)
- [MCP & Agent Access architecture](./docs/MCP_AGENT_SKILL_ARCHITECTURE.md)
- [UI guidelines](./docs/UI_GUIDELINES.md)
- [Engineering guidelines](./docs/ENGINEERING_GUIDELINES.md)
- [Build, run & package guide](./docs/BUILD_RUN_PACKAGE_GUIDE.md)
- [Release guide](./docs/RELEASE_GUIDE.md)
- [Architecture Decision Records (ADRs)](./docs/DECISIONS/)

### In-App Guides

The in-app Docs page (**Help → AIProxy Documentation**) provides [简体中文](./apps/desktop/user-guides/zh-CN/) and [English](./apps/desktop/user-guides/en/) guides covering certificate setup and capture, WebSocket inspection, rewrite / script / breakpoint rules, Map Local and Map Remote, DNS mapping, throttling, collections and environments, Compose (including gRPC), Insights, Session Compare, Protobuf / gRPC decoding, streaming responses, settings, and Agent Access.

## Contributing

Contributions and real-world use cases are welcome! 🎉

- Read the [Contributing Guide](./CONTRIBUTING.md) for the development workflow, commit conventions, and PR checks.
- Have a usage question, troubleshooting tip, or feature idea? Start a thread in [GitHub Discussions](https://github.com/small-dream/AIProxy/discussions).
- New contributors can start with [`good first issue`](https://github.com/small-dream/AIProxy/labels/good%20first%20issue); please search existing issues first.
- Use the [task card](./docs/AI_TASK_CARD.md) for handoffs between developers or models, and the [independent review guide](./docs/AI_REVIEW.md) to check changes against evidence. Share only the relevant, redacted parts of logs and screenshots.
- By participating, you agree to uphold the [Code of Conduct](./CODE_OF_CONDUCT.md).
- Report security vulnerabilities privately through the [Security Policy](./SECURITY.md). **Do not open a public issue.**
- See the [6-month roadmap](./docs/NEXT_6_MONTH_ROADMAP.md) for planned work.

<div align="center">

### If AIProxy saved you a debugging session

Give the project a ⭐ **Star**, or share it with a teammate who is wrestling with capture, mocking, and agent setup.

Your stars, real-world feedback, and specific use-case issues help more developers discover this open-source project.

[⭐ Star AIProxy](https://github.com/small-dream/AIProxy/stargazers) · [Report an issue](https://github.com/small-dream/AIProxy/issues/new/choose) · [Start a discussion](https://github.com/small-dream/AIProxy/discussions) · [Contribute](./CONTRIBUTING.md)

</div>

## Tech Stack

| Layer | Technology |
|-------|-----------|
| Shell | Tauri 2 |
| Frontend | React 19, TypeScript, Vite 8 |
| UI | MUI 9 (Material UI), Emotion |
| State | Zustand, TanStack Query |
| Routing | React Router 7 |
| Core | Rust 2024 |
| i18n | Custom type-safe frontend, rust-i18n for Rust |

## License

[Apache-2.0](./LICENSE) © 2024-2026 small-dream

## Acknowledgments

Built with these outstanding open-source projects: [Tauri](https://tauri.app), [React](https://react.dev), [Rust](https://www.rust-lang.org), [MUI](https://mui.com), and many more.
