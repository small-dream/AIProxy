# 桌面共享契约

补充[根规则](../../AGENTS.md)，适用于 `packages/shared-types/`。这里定义 TypeScript 类型、运行时解析和跨端共用数据。

## 修改字段时

1. 从 [src/index.ts](src/index.ts) 找领域文件，入口仅重导出。先查 [API 规范](../../docs/API_SPEC.md) 和实际 Rust 序列化结果，包括字段命名、缺省值、可空性、单位及枚举。
2. 同步类型与对应的 guard、parser 或合并逻辑。检查[命令返回值](../../apps/desktop/src/services/commands/)和[事件载荷](../../apps/desktop/src/services/events/)，同一结构可能同时用于初始快照与增量更新。保持大 Body 延迟加载的边界。
3. 用合成载荷验证正常值、缺字段、非法类型及旧数据兼容性。保留现有错误策略，核对消费者如何处理解析失败。仅 TypeScript 类型检查无法证明运行时载荷正确。

例如 [EncryptedTunnelSummary](src/encrypted-tunnels.ts) 与 [Rust 结构](../../crates/proxy-core/src/encrypted_tunnel.rs) 配套。[契约测试](src/encrypted-tunnels.test.ts) 覆盖省略可选字段的情况，修改时同时检查 `list_encrypted_tunnels` 和 `encrypted-tunnel-upsert`。

MCP 工具与本地控制 IPC 另有协议，入口见 [crates 规则](../../crates/AGENTS.md)。仅在桌面确实消费相应数据时维护这里的映射。
