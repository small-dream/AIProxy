# Rust 领域库与独立进程

补充[根规则](../AGENTS.md)，适用于 `crates/`。通过 [workspace](../Cargo.toml) 和目标目录的 `Cargo.toml` 核对包名、依赖方向与测试目标。完整职责见[架构 §13](../docs/ARCHITECTURE.md#13-目录职责说明)。

## 按行为定位

- **代理链路**从 [server.rs](proxy-core/src/server.rs) 看分流，按协议进入 `connect.rs`、`http_proxy.rs`、`ws_upgrade.rs`，上游转发查 `upstream.rs`。超时统一在 [TimeoutKind](proxy-core/src/timeouts.rs) 管理，错误沿用 `ProxyError`。
- **规则执行**先区分 [proxy-core 的匹配和动作](proxy-core/src/rules/) 与 [rule-engine 的脚本编译和沙箱](rule-engine/src/)。保持热路径预编译、异常处理和 trace 语义。网络客户端选择见 [ADR-003](../docs/DECISIONS/ADR-003-proxy-http-client-strategy.md)。
- **抓包落库**从 [capture-store](capture-store/src/lib.rs) 追到 [db](db/src/)，同时核对桌面与 [capture-cli](capture-cli/src/capture.rs)。迁移检查旧库，保持 `DbError`，区分无记录、解码失败和查询失败。独立进程保持数据目录隔离和单写入方约束。
- **MCP**先查 [server.rs](mcp-server/src/server.rs) 的工具注册和 `HEADLESS_TOOLS`，再查 [tools](mcp-server/src/tools/)。sidecar 只读查询与桌面写操作分开，控制协议在 [agent-control](agent-control/src/lib.rs)，桌面执行见 [Tauri 规则](../apps/desktop/src-tauri/AGENTS.md)。保留权限、脱敏、审计与响应上限。
- **平台能力**证书与 TLS 查 [tls-manager](tls-manager/src/)，子进程复用 [sys-util](sys-util/src/lib.rs) 的 `CommandExt::no_window()`。平台差异按 [工程规范 §4](../docs/ENGINEERING_GUIDELINES.md#4-跨平台适配要求) 隔离。

就近查 `#[cfg(test)]` 和对应的集成测试。按 [工程规范 §11](../docs/ENGINEERING_GUIDELINES.md#11-ai-协作要求) 选择检查，注意 `capture-cli` 和 `mcp-server` 的包名分别是 `aiproxy-capture` 和 `aiproxy-mcp`。
