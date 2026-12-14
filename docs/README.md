# Documentation

This directory contains the design and architecture documentation for AIProxy. These documents serve as the source of truth for the project's structure and decisions.

> **Note:** These documents are primarily written in Chinese (简体中文) as they are internal design references. The [Chinese README](../README.md) is the default project entry point, the [English README](../README.en.md) mirrors it, and the [user guides](../apps/desktop/user-guides/) provide bilingual end-user documentation.

## Table of Contents

### Product & Architecture

| Document | Description |
|----------|-------------|
| [PRD.md](./PRD.md) | Product requirements — goals, scope, and feature definitions |
| [ARCHITECTURE.md](./ARCHITECTURE.md) | System architecture — layers, module boundaries, responsibilities |
| [API_SPEC.md](./API_SPEC.md) | Tauri commands, events, and data model contracts |
| [NEXT_6_MONTH_ROADMAP.md](./NEXT_6_MONTH_ROADMAP.md) | Planned features and project direction |
| [MCP_AGENT_LOOP_PLAN.md](./MCP_AGENT_LOOP_PLAN.md) | MCP v3.2 Agent loop implementation plan and acceptance criteria |
| [MCP_AGENT_SKILL_PLAN.md](./MCP_AGENT_SKILL_PLAN.md) | MCP + Agent Skill product plan and implementation status |
| [MCP_AGENT_SKILL_ARCHITECTURE.md](./MCP_AGENT_SKILL_ARCHITECTURE.md) | MCP transport, tools, permissions, and client integration architecture |
| [MCP_AGENT_AUTOMATION_CONTROL_PLAN.md](./MCP_AGENT_AUTOMATION_CONTROL_PLAN.md) | Implemented first-release Agent automation record (Rewrite + Map Local) with experiment evidence, runtime snapshots, and resource-level rollback |
| [MCP_LARGE_JSON_FIELD_EXTRACTION_PLAN.md](./MCP_LARGE_JSON_FIELD_EXTRACTION_PLAN.md) | Streaming JSON field extraction plan for large MCP responses and token-efficient Agent access |
| [AGENT_ACCESS_PERMISSION_UX_PLAN.md](./AGENT_ACCESS_PERMISSION_UX_PLAN.md) | Agent Access permission information architecture, limited grants, and phased UX rollout plan |
| [CODE_REVIEW_v0.4.5.md](./CODE_REVIEW_v0.4.5.md) | Latest full-repository code review — verification and fix status for the v0.4.6 release |

### UI & Design

| Document | Description |
|----------|-------------|
| [UI_GUIDELINES.md](./UI_GUIDELINES.md) | UI specifications and interaction rules |
| [PAGE_BLUEPRINTS.md](./PAGE_BLUEPRINTS.md) | Page structures, state models, and event flows |
| [ENCRYPTED_HOST_OVERVIEW_PLAN.md](./ENCRYPTED_HOST_OVERVIEW_PLAN.md) | Encrypted 域名分组与 Overview 实施计划（已实施） |

### Engineering

| Document | Description |
|----------|-------------|
| [ENGINEERING_GUIDELINES.md](./ENGINEERING_GUIDELINES.md) | Engineering quality baselines and conventions |
| [SYSTEM_PROXY.md](./SYSTEM_PROXY.md) | System proxy behavior and platform differences |
| [BUILD_RUN_PACKAGE_GUIDE.md](./BUILD_RUN_PACKAGE_GUIDE.md) | How to build, run, and package the app |
| [RELEASE_GUIDE.md](./RELEASE_GUIDE.md) | Release process and publishing guide |
| [DECISIONS/ADR-006-local-mcp-agent-access.md](./DECISIONS/ADR-006-local-mcp-agent-access.md) | Local MCP sidecar and read-only Agent Access decision |
| [DECISIONS/ADR-007-agent-control-ipc.md](./DECISIONS/ADR-007-agent-control-ipc.md) | Permission-gated Agent control over owner-only local IPC |
| [DECISIONS/ADR-008-bounded-diagnostic-log-access.md](./DECISIONS/ADR-008-bounded-diagnostic-log-access.md) | Bounded, redacted diagnostic log access |
| [DECISIONS/ADR-009-agent-replay-and-temporary-rules.md](./DECISIONS/ADR-009-agent-replay-and-temporary-rules.md) | Direct request replay and in-memory temporary Agent rules |
| [DECISIONS/ADR-010-automation-runtime-and-evidence.md](./DECISIONS/ADR-010-automation-runtime-and-evidence.md) | Database-authoritative automation, shared runtime snapshots, and tiered evidence |
| [releases/](./releases/) | Versioned bilingual release summaries used by GitHub Releases and in-app updates |

### Architecture Decision Records (ADRs)

ADRs capture important architectural decisions and their rationale.

| ADR | Title |
|-----|-------|
| [ADR-001](./DECISIONS/ADR-001-frontend-i18n.md) | Frontend Internationalization Strategy |
| [ADR-002](./DECISIONS/ADR-002-platform-titlebar-and-menu.md) | Platform-specific Titlebar and Menu |
| [ADR-003](./DECISIONS/ADR-003-proxy-http-client-strategy.md) | Proxy HTTP Client Strategy |
| [ADR-004](./DECISIONS/ADR-004-panic-strategy.md) | Panic Strategy (unwinding vs abort) |
| [ADR-005](./DECISIONS/ADR-005-mutex-poison-policy.md) | Mutex Poison Recovery Policy |
| [ADR-006](./DECISIONS/ADR-006-local-mcp-agent-access.md) | Local MCP sidecar and read-only Agent Access decision |
| [ADR-007](./DECISIONS/ADR-007-agent-control-ipc.md) | Permission-gated Agent control over owner-only local IPC |
| [ADR-008](./DECISIONS/ADR-008-bounded-diagnostic-log-access.md) | Bounded, redacted diagnostic log access |
| [ADR-009](./DECISIONS/ADR-009-agent-replay-and-temporary-rules.md) | Direct request replay and in-memory temporary Agent rules |
| [ADR-010](./DECISIONS/ADR-010-automation-runtime-and-evidence.md) | Agent automation runtime, permission migration, rollback, and tiered evidence |

### Screenshots

Real UI screenshots are in [screenshots/](./screenshots/).
