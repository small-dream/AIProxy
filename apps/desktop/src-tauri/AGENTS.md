# Tauri 桌面接入层

补充[根规则](../../../AGENTS.md)，适用于 `apps/desktop/src-tauri/`。路径相对于本目录。

## 跟踪一次调用

1. 用命令名查 [main.rs](src/main.rs) 的 `generate_handler!`。多数命令经 [commands/mod.rs](src/commands/mod.rs) 导出，部分直接注册在 [agent_control.rs](src/agent_control.rs) 和 [agent_grants.rs](src/agent_grants.rs)。
2. 命令负责参数校验和调用编排。`commands/` 内通过 [common.rs](src/commands/common.rs) 的 `app_error` 或 `app_error_with_details` 返回结构化错误。直接注册的处理器按其原有错误契约处理。核对[前端客户端](../src/services/commands/)、[共享契约](../../../packages/shared-types/AGENTS.md)与 [API 规范](../../../docs/API_SPEC.md)。
3. [AppState](src/bootstrap/mod.rs) 负责聚合与委托。`bootstrap/` 中的 `repository.rs` 管持久化，`cache.rs` 管会话缓存，`converters.rs` 管转换，`events.rs` 封装会话事件。共享抓包写入先看 [capture-store](../../../crates/capture-store/src/lib.rs)，代理逻辑归 [crates](../../../crates/AGENTS.md)。

## 平台与权限

- 系统代理查 [system_proxy](src/system_proxy/) 和 [恢复逻辑](src/system_proxy_recovery.rs)，同时考虑启动、失败、退出和崩溃后的恢复。保持 [panic 策略](../../../docs/DECISIONS/ADR-004-panic-strategy.md)。启动外部命令复用 `aiproxy_sys_util::CommandExt::no_window()`。
- 原生菜单查 [menu.rs](src/menu.rs) 和 [locales](locales/) 中的 `en.yml`、`zh-CN.yml`，命令 ID 与前端分发保持一致。
- Agent 控制还经过本地 IPC。权限、审计、限时授权或撤回变更需对照 [ADR-011](../../../docs/DECISIONS/ADR-011-agent-access-limited-grants.md) 核对桌面与 sidecar 两端，不能只改设置页。随包分发的 [Agent Skill](resources/agent-skill/aiproxy/SKILL.md) 属于产品资源。
- 桌面测试目标是 `aiproxy-desktop` 的 `AIProxy` 二进制。先核对 [sidecar 构建前置条件](../../../docs/BUILD_RUN_PACKAGE_GUIDE.md)，不要直接编辑生成的 `binaries/`、`gen/`。
