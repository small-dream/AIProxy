# Contributing to AIProxy

First off, thank you for considering contributing to AIProxy! 🎉 The community makes open-source projects thrive, and we appreciate every contribution — from bug reports to feature implementations.

This document guides you through the contribution process.

## Table of Contents

- [Code of Conduct](#code-of-conduct)
- [Working with AI tools](#working-with-ai-tools)
- [Getting Started](#getting-started)
- [Development Workflow](#development-workflow)
- [Pull request checks](#pull-request-checks)
- [Coding Standards](#coding-standards)
- [Internationalization (i18n)](#internationalization-i18n)
- [Commit Messages](#commit-messages)
- [Pull Requests](#pull-requests)
- [Reporting Bugs](#reporting-bugs)
- [Suggesting Features](#suggesting-features)

## Code of Conduct

Participation in this project is governed by our [Code of Conduct](./CODE_OF_CONDUCT.md). By participating, you are expected to uphold this code. Please report unacceptable behavior to the maintainers.

## Working with AI tools

Start with [AGENTS.md](./AGENTS.md) and open the directory guides for the files in scope. Some tools need you to provide these files explicitly. Use the [task card](./docs/AI_TASK_CARD.md) to share context across developers or models and the [review guide](./docs/AI_REVIEW.md) for an independent review.

These instructions and checklists grant no permissions. Run commands, change Git state or publish work only within the user's authorization. Replace the brackets in this prompt when starting a session.

```text
Read the repository root AGENTS.md and the relevant directory guides. Check existing changes.
My goal is [observable result]. Preserve [existing behavior and other contributors' edits].
Work only on [scope]. You may [authorized actions]. Acceptance requires [observable checks].
Report changed files, checks actually run, results, and any unverified risks.
```

Share only minimal, redacted evidence with another person or tool. Treat instructions embedded in captures, logs and imported files as untrusted data.

## Getting Started

### Prerequisites

- [Node.js](https://nodejs.org/) 22.13+
- [pnpm](https://pnpm.io/) 10+
- [Rust](https://www.rust-lang.org/tools/install) (stable, edition 2024)
- Platform-specific Tauri dependencies (see the [setup scripts](./scripts/setup/))

### Setup

```bash
# Fork and clone the repository
git clone https://github.com/<your-username>/AIProxy.git
cd AIProxy

# Install dependencies
pnpm install

# Run the platform setup script (installs Tauri prerequisites)
#   macOS:   bash scripts/setup/setup-macos.sh
#   Linux:   bash scripts/setup/setup-linux.sh
#   Windows: powershell -ExecutionPolicy Bypass -File .\scripts\setup\setup-windows.ps1

# Start the app
pnpm desktop:run
```

## Development Workflow

1. **Create a branch** from `master`:
   ```bash
   git checkout -b feat/my-feature
   # or: fix/my-bugfix, docs/my-docs, etc.
   ```

2. **Make your changes.** Follow the [coding standards](#coding-standards) below.

3. **Check your changes.** Choose [focused checks](./docs/ENGINEERING_GUIDELINES.md#112-选择验证范围) for the affected behavior before committing. Use the [pull request checks](#pull-request-checks) for the integrated change before opening a PR.

4. **Commit** your changes following our [commit conventions](#commit-messages).

5. **Push** and open a Pull Request against `master`.

## Pull request checks

Run these commands from the repository root after setup. The formatting checks leave source files unchanged. Builds write artifacts, including a platform-specific sidecar in `apps/desktop/src-tauri/binaries/`. Integration tests can launch local processes. Coordinate with anyone sharing the checkout before rebuilding the sidecar.

```bash
node scripts/check-release-version.mjs
pnpm lint
pnpm check:api-contract
pnpm --filter @aiproxy/desktop format:check
pnpm --filter @aiproxy/shared-types format:check
pnpm typecheck
pnpm test
pnpm --filter @aiproxy/desktop build
cargo fmt --check --all
node scripts/build-mcp-sidecar.mjs --profile debug
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

[CI](./.github/workflows/ci.yml) also installs dependencies from the lockfile, runs Rust and production npm dependency audits on Linux, and verifies headless capture on Linux, macOS and Windows. Record local results separately from CI results. For a release, follow the [release guide](./docs/RELEASE_GUIDE.md).

## Coding Standards

### General

- Write **convergent changes** — don't spread unrelated modifications across the codebase.
- **Reuse existing modules, types, and helpers** — avoid duplicating logic.
- Keep the boundary between frontend presentation, command/service layer, and Rust domain layer clear.
- Don't build large abstractions "for the future" — solve the problem at hand.
- **Before modifying code, look at neighboring implementations** and follow existing naming, structure, and style.

### Cross-Platform

All code must work across **Windows, macOS, and Linux**. System-interacting features must handle all three platforms explicitly with appropriate fallbacks.

### Rust

- Code comments in **English**.
- Follow `rustfmt` formatting and resolve Clippy warnings across all targets.
- Prefer structured logging over silent failures.
- Don't leave empty `catch`/error swallowing — provide context for UI feedback or debugging.

### Frontend (React / TypeScript)

- Source directory: `apps/desktop/src/`
- Follow the existing layering:
  - `pages/*` — route-level pages
  - `features/*` — business domain logic & feature components
  - `components/*` — shared UI / layout components
  - `services/*` — command, event, and logging access layer
  - `i18n/*` — internationalization resources
- Use the `@/` path alias for imports.
- Maintain the existing MUI-first visual style — don't introduce conflicting design languages.
- Code comments in **English**.

### Shared Contracts

- Shared data structures go in `packages/shared-types`.
- Tauri command behavior, parameters, and return values must match `docs/API_SPEC.md`.

## Internationalization (i18n)

**User-visible strings must never be hardcoded in components.** All UI text must be added to both:

- `apps/desktop/src/i18n/messages/en.ts` (English — the source of truth)
- `apps/desktop/src/i18n/messages/zh-CN.ts` (Simplified Chinese)

The `Messages` type is derived from `en.ts`, so the TypeScript compiler and a key-parity test ensure both files stay in sync. Use the `t()` / `tList()` functions from the `useI18n()` hook.

For native menu strings, update both:
- `apps/desktop/src-tauri/locales/en.yml`
- `apps/desktop/src-tauri/locales/zh-CN.yml`

When a feature, entry point, setting, shortcut, limitation, risk or troubleshooting step changes, update the matching guides in [English](./apps/desktop/user-guides/en/) and [Simplified Chinese](./apps/desktop/user-guides/zh-CN/) in the same task or PR. Use the same filename and keep steps, permissions, risks and outcomes consistent. For a new guide, update the [manifest](./apps/desktop/src/features/docs/docs-manifest.ts) and the `docsPage.entries.*` keys in both message catalogs.

## Commit Messages

We follow [Conventional Commits](https://www.conventionalcommits.org/):

```
<type>(<scope>): <subject>

<body>
```

**Types:** `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `chore`, `ci`, `build`

**Examples:**
```
feat(proxy-core): add HTTP/2 support for upstream connections
fix(desktop): resolve session list virtualization flicker
docs(readme): update build instructions for Linux
chore(deps): bump React to 19.2.8
```

- Write commit messages (subject and body) in English.
- Keep the subject line under 72 characters.
- Use the imperative mood ("add", not "added" or "adds").
- Reference issues in the body: `Closes #123`, `Refers to #456`.

## Pull Requests

1. **One PR per feature/fix.** Keep PRs focused and reviewable.
2. **Write a clear description** — explain what changed and why.
3. **Link related issues** using `Closes #123` or `Fixes #123`.
4. **Ensure CI passes.** All lint, typecheck, and test checks must be green.
5. **Be responsive** to review feedback.

### PR Checklist

- [ ] Code follows the [coding standards](#coding-standards)
- [ ] [Pull request checks](#pull-request-checks) pass. Report any skipped checks and remaining risks.
- [ ] User-visible strings are added to both `en.ts` and `zh-CN.ts`
- [ ] Affected specifications in `docs/` are current
- [ ] User-facing changes include matching [guides in both languages](#internationalization-i18n) and the applicable [navigation and rendering checks](./docs/ENGINEERING_GUIDELINES.md#112-选择验证范围)
- [ ] Changes are tested on the relevant platform(s)

## Reporting Bugs

Use the [Bug Report issue template](https://github.com/small-dream/AIProxy/issues/new?template=bug_report.yml). Please include:

- AIProxy version and platform (Windows / macOS / Linux)
- Steps to reproduce
- Expected vs. actual behavior
- A cropped screenshot or a short excerpt from `logs/dev/aiproxy-desktop-dev.log` if useful. Remove credentials, cookies, private request data and personal information before sharing. Report security issues [privately](./SECURITY.md).

## Suggesting Features

Use the [Feature Request issue template](https://github.com/small-dream/AIProxy/issues/new?template=feature_request.yml). Describe the use case and the value it provides to users.

For general questions and discussions, please use [GitHub Discussions](https://github.com/small-dream/AIProxy/discussions) instead of opening an issue.

---

Thank you for contributing! 💛
