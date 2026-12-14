# AIProxy Encrypted 域名分组与 Overview 实施计划

## 1. 目标与评估

| 项目 | 说明 |
| --- | --- |
| 状态 | 已实施并通过交付评审（2026-12-14），本文保留为设计与验收记录 |
| 更新日期 | 2026-12-14 |
| 建议优先级 | P1 |
| 初步估算 | 中等复杂度，约 2～3 人日，含前后端、测试和文档 |
| 适用范围 | Windows、macOS、Linux 桌面端 |

开启 Include 白名单后，用户很难发现 App 还访问了哪些域名。建议在 Sessions 左侧增加 **Encrypted** 分组。用户可以选中域名，在右侧 **Overview** 查看未解密原因、连接状态与流量，再通过右键菜单将需要调试的域名加入 Include。

现有 [CONNECT 分流](../crates/proxy-core/src/server.rs) 和 [SSL 策略](../crates/proxy-core/src/ssl_proxying.rs) 已决定是否解密。[盲转发逻辑](../crates/proxy-core/src/connect.rs) 已按方向累计字节数，但正常结束时仅写调试日志，连接失败会话也有限频。仅靠现有会话列表无法发现全部域名，尤其是尚未结束的长连接。实施时需要补充隧道元数据采集，保持已有解密和转发行为。

## 2. 首版范围与待确认项

**按连接建立时的实际分流原因归类。** 首版只展示经过 AIProxy、因未命中启用中的 Include 白名单而盲转发的 CONNECT。以下范围和保留周期为已实施默认值。

| 场景 | 是否进入 Encrypted |
| --- | --- |
| Include 总开关开启，未命中任何启用条目，包括有效列表为空 | 是 |
| 对应条目已停用，且没有其他启用规则匹配 | 是 |
| 命中启用的 Include，且允许解密 | 否，沿用普通会话 |
| 命中启用的 Exclude，即使同时命中 Include | 否，维持 Exclude 优先 |
| 命中 `sslBlindHosts` 或全局 SSL 解密关闭 | 否 |
| Include 总开关关闭 | 否 |
| 已尝试解密但客户端 TLS 握手失败 | 否，沿用现有失败会话 |

聚合数据仅在本次应用运行期间保留。停止或重启代理后仍可查看，清空会话时同步清除，退出应用后丢弃。修改策略只影响后续新连接，历史记录保留采集时的原因。

## 3. Sessions 交互设计

### 3.1 左侧域名树

```text
▾ api.example.com
    GET  /config
    POST /login
▸ images.example.com
▸ Unfocused
▾ 🔒 Encrypted (4)
    🔒 graph.facebook.com:443
    🔒 www.clarity.ms:443
    🔒 app.adjust.io:443
    🔒 api.example.net:8443
```

- 将 Encrypted 放在普通域名和 Unfocused 之后，默认折叠。无可见记录时隐藏分组。仅有加密连接时仍显示分组并允许清空会话。
- 同一工作区、同一会话容器内按规范化的 `host + port` 聚合。括号内为当前可见的域名与端口组合数。首版不展开单条隧道。
- 支持按域名或端口搜索，遵循现有忽略设置。仅查看限速会话时隐藏该分组。
- 选中域名时取消普通会话选择与多选，右侧切换为 Overview。选回普通会话时恢复原有 Inspector。清空或过滤掉选中项后移除过期详情。

### 3.2 右侧 Overview

沿用现有 Inspector 的键值布局和可折叠分区，使用整个详情区域。以下为示例数据。

| 分区 | 字段 | 示例 |
| --- | --- | --- |
| General | Host | graph.facebook.com:443 |
| | Notes | 建立连接时，该域名未命中启用的 Include 规则。 |
| | Protocol | CONNECT / TCP |
| Connections | Total | 11 |
| | Completed | 8 |
| | Active | 3 |
| | Failed | 0 |
| Timing | Start | 2026-12-14 13:59:38 |
| | Last Activity | 2026-12-14 14:01:45 |
| | Timespan | 2 分 7 秒 |
| | Average Connect | 162 ms |
| Size | Sent | 18.74 KB |
| | Received | 57.54 KB |
| | Combined | 76.28 KB |

一个 CONNECT 隧道可以承载多个 HTTP 请求，因此统计单位为连接。每次连接尝试只计一次。拨号或转发出错计入 Failed，尚未结束的计入 Active，正常结束的计入 Completed。空闲超时或停止采集时单列 Interrupted，保留已转发字节，避免将中断误报为成功或持续活跃。

Timespan 取首次连接到最后活动的时间差。Average Connect 只对成功拨号的连接取平均值，包含实际拨号路径上的上游代理协商耗时。Sent 和 Received 分别统计客户端向上游、上游向客户端成功转发的字节。缺少测量值时显示 `—`。

首版不推断隧道内的请求路径、HTTP 版本、请求次数、DNS 或 TLS 握手耗时。隐藏 Request、Response、Repeat、Summary 和 Chart，不展示明文头部或正文。

### 3.3 右键操作

| 操作 | 行为 |
| --- | --- |
| Add to Include list | 复用现有工作区更新与代理重启流程，写入不带端口的 host。已有同名禁用条目时重新启用，避免重复添加。命中有效 Exclude 时中止并提示冲突。 |
| Copy Host | 复制不带端口的 host。 |
| Ignore Host | 沿用现有域名忽略和取消忽略行为。 |

加入 Include 后，后续成功解密的请求进入普通域名树。保留历史 Encrypted 统计，避免让用户误以为已解密此前的流量。配置保存或代理重启失败时明确提示失败阶段。

## 4. 实施步骤与接口

1. **Rust 采集**。在 CONNECT 分流点区分白名单未命中和其他盲转发原因，复用现有匹配逻辑。为符合范围的连接分配唯一 ID，拨号前记录开始，拨号后记录耗时，转发中定期合并字节更新，结束时补齐最终状态。保持 TCP 半关闭、空闲超时和上游代理行为，避免每次读写都发送 UI 事件。
2. **桌面端缓存与契约**。在 `packages/shared-types` 定义独立的 `EncryptedTunnelSummary`，包含连接 ID、工作区、host、端口、分流原因、状态、开始与最近活动时间、拨号耗时和双向累计字节。新增 Tauri 查询 `list_encrypted_tunnels` 与事件 `encrypted-tunnel-upsert`，分别用于初始快照和增量更新。采用有容量上限的内存缓存，优先回收最早结束的连接，前端同步移除。
3. **前端聚合**。沿用会话事件批量刷新的方式，按连接 ID 合并快照和事件，避免迟到的快照覆盖新状态。首次收到记录时绑定活动容器，切换容器后仍更新原容器；当前视图只展示活动工作区的隧道，避免跨工作区汇总或把 Include 写到错误工作区。将加密域名选中态与普通会话 ID 分开并保持互斥，复用现有树形列表和 Overview 样式。
4. **生命周期与隔离**。清空时与会话共用生命周期串行锁，并由后端在临界区内记录 RFC 3339 cutoff、清空缓存并发出 `sessions-cleared`；清空前连接的延迟更新被丢弃，清空窗口内收到的旧隧道更新暂存，SQLite 清空失败时与快照按连接 ID 合并后恢复（保留更新的终态和字节），成功时丢弃暂存。停止代理时等待 collector 退出后结束仍处于采集中的统计。保留已有 CONNECT 失败诊断，聚合仅使用隧道记录，避免重复计数。新增记录不进入普通请求计数、Insights、HAR 导出或 MCP 会话检索。
5. **文档与本地化**。实现时同步中英文消息、Sessions 与 Settings 双语帮助，以及 [PRD](./PRD.md)、[架构](./ARCHITECTURE.md)、[API 契约](./API_SPEC.md)、[UI 规范](./UI_GUIDELINES.md) 和[页面蓝图](./PAGE_BLUEPRINTS.md)。无需新增第三方依赖或数据库迁移。

## 5. 验收与验证

| 验收场景 | 预期结果 |
| --- | --- |
| 白名单空列表、禁用条目、通配符、Exclude 冲突、按域名停用、全局关闭 | 归类符合第 2 节，已有解密策略保持不变 |
| 同域名多连接、不同端口、长连接未结束 | 同端口合并、不同端口分行，首次连接无需等待结束即可看到 |
| 连接失败、半关闭、空闲超时、代理重启 | 终态和流量正确，计数无重复，无永久活跃记录 |
| 快照与事件交错、切换容器或工作区、缓存回收、清空后旧事件到达 | 统计不回退、不跨容器，已清除记录不重新出现 |
| 仅有加密连接、搜索、忽略、切换普通会话 | 空态、清空按钮与右侧详情保持一致 |
| 加入 Include、首次保存失败、保存成功但重启失败 | 成功后新连接按新策略处理，失败提示准确，历史数据保留 |
| 普通会话回归 | 原有导出、检索、计数和失败诊断保持兼容 |

实施后建议在仓库根目录执行以下检查，具体执行范围由用户决定。

```bash
cargo test -p aiproxy-proxy-core
cargo test -p aiproxy-desktop
pnpm --filter @aiproxy/desktop test -- src/features/sessions src/pages/sessions
pnpm --filter @aiproxy/desktop test -- src/features/docs/docs-navigation.test.ts
pnpm --filter @aiproxy/desktop typecheck
pnpm --filter @aiproxy/desktop lint
pnpm check:api-contract
```
