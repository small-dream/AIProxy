# 架构决策记录

本目录用于存放 AIProxy 的架构决策记录（ADR）。

建议约定：

- 一项关键决策对应一个独立文件
- 文件名采用 `ADR-xxx-topic.md`
- 记录背景、备选方案、最终结论、影响范围与回滚成本

新增 ADR 时在此补一条链接。后续决策改变既有约束时，在相关记录中注明衔接关系，保留原决策背景。

## 桌面体验与运行时

- [ADR-001 前端国际化](ADR-001-frontend-i18n.md)
- [ADR-002 平台标题栏与菜单](ADR-002-platform-titlebar-and-menu.md)
- [ADR-003 代理 HTTP 客户端选择](ADR-003-proxy-http-client-strategy.md)
- [ADR-004 Panic 策略与系统代理恢复](ADR-004-panic-strategy.md)
- [ADR-005 Mutex 中毒处理](ADR-005-mutex-poison-policy.md)

## MCP、Agent 控制与权限

- [ADR-006 本地只读 sidecar](ADR-006-local-mcp-agent-access.md) 记录最初的读取边界，后续控制能力见 ADR-007。
- [ADR-007 本地控制 IPC](ADR-007-agent-control-ipc.md) 定义桌面控制通道，授权语义结合 ADR-011 阅读。
- [ADR-008 受限且脱敏的诊断日志](ADR-008-bounded-diagnostic-log-access.md)
- [ADR-009 直连重放与内存临时规则](ADR-009-agent-replay-and-temporary-rules.md)
- [ADR-010 自动化资源、运行时快照与分级证据](ADR-010-automation-runtime-and-evidence.md)
- [ADR-011 进程级限时授权与动作指纹](ADR-011-agent-access-limited-grants.md)
