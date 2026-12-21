# AIProxy v0.18.0 静态代码审查

## 并发、异常与性能复审修复

复核基线为 `master` 的 `3c85a0accfeda5e4763ad3c188830b55335c3e9a`，本次获取的 `origin/master` 与本地 HEAD 一致。检查包括暂存区和工作区。下表对应最近一轮的 16 项发现，编号仅用于本节。后文保留前几轮的检查记录及当时的限制。

| 编号 | 修复与回归验证重点 |
| --- | --- |
| H1 | [采集器](../apps/desktop/src-tauri/src/bootstrap/mod.rs)把互斥锁交给已获准的写入任务。停止超时取消排队工作，正在执行的会话与 WebSocket 写入仍受锁保护。清空或删除会等待已开始的写入完成。 |
| H2 | [旧监听退出](../crates/proxy-core/src/server.rs)后拒绝旧连接上的新 HTTP/1.1 请求、HTTP/2 流和迟到的拨号，解除旧断点等待。 |
| H3 | [工作区](../apps/desktop/src-tauri/src/commands/workspaces.rs)先保存草稿，确认数据库行已更新后才发布。加载失败或策略损坏时阻止带错误配置启动。Agent 与桌面端共用启动互斥逻辑。 |
| H4 | [移除证书](../apps/desktop/src-tauri/src/commands/certificates.rs)即使只删掉部分文件，仍停用原签发器、尝试恢复系统代理并将运行中的代理切换为仅 HTTP。界面刷新实际状态并报告失败阶段。 |
| H5 | [正文转换](../apps/desktop/src-tauri/src/commands/sessions.rs)区分空正文与缺失正文。捕获预算耗尽、引用丢失或 HAR 声明有正文却缺少内容时，保留不完整标记，阻止 Repeat 发送残缺请求。 |
| M1 | [HTTP/1 租约](../crates/proxy-core/src/upstream_pool.rs)在取消等待响应头时先作废连接，再解锁和唤醒等待者。 |
| M2 | 上传未完成就收到响应时丢弃连接，复用旧连接前再次确认发送端就绪。 |
| M3 | [gRPC 驱动](../crates/proxy-core/src/grpc_client.rs)在异常退出时清理自身名额。畸形响应元数据导致传输异常时只发送一次终态，保留复用同一 ID 的新调用。 |
| M4 | [详情缓存](../apps/desktop/src-tauri/src/bootstrap/cache.rs)区分写入成功与失败。失败的最新详情最多暂存 50 条、估算 16 MiB。超限后明确报错，避免回读旧的等待状态。未提交的终态不发送完成事件。 |
| M5 | [设置向导](../apps/desktop/src/features/setup-wizard/SetupWizard.tsx)使用正在监听的端口，交给原生命令先做启动预检，避免预检失败时提前停止旧代理。 |
| M6 | [清空事件](../apps/desktop/src/features/sessions/use-session-events.ts)携带发起时的导入序号，清空成功和回滚均保留之后导入的记录。兼容旧调用方未提供序号的情况。 |
| M7 | [标签恢复](../apps/desktop/src/features/sessions/session-containers.helpers.ts)记录关闭标签的会话 ID，避免回滚或迟到终态让关闭的记录重新出现。尚在批量刷新队列中的新抓包仍能显示。 |
| P1 | 连接池按上游路由唤醒等待者，多轮等待使用同一个截止时间。排队耗时累计统计，排除请求自身拨号时间。 |
| P2 | [桌面详情读取](../crates/db/src/sessions.rs)使用单次缓存的 JOIN 查询取得同一快照的摘要与详情，复用原有字段解析。 |
| P3 | [WebSocket 面板](../apps/desktop/src/features/sessions/components/SessionInspectorMessagesPane.tsx)先订阅再查历史，按帧 ID 去重。历史加载中或页面不刷新时也限制为 10,000 帧、估算 64 MiB。状态订阅失败仍可看历史，迟到查询不能覆盖关闭事件，已打开的草稿禁用发送。 |
| P4 | [证书平台命令](../crates/tls-manager/src/trust.rs)每条限时 10 秒，并发排空两个输出流，各保留前 64 KiB。限制同时占用的名额为 16 个，等待命令期间释放代理启停锁。 |

### 本轮验证

- Rust 工作区所有目标的 `cargo check`、桌面端和共享类型的 TypeScript 类型检查、已跟踪改动的 `git diff --check HEAD` 均通过。
- 共 **1,576 个单元测试通过**。代理核心 604 个、数据库 39 个、证书 9 个、桌面 Rust 150 个、共享类型 29 个、桌面前端 745 个。仅按各组最终结果计数，排除了重复运行。Node 提示未配置 `--localstorage-file`，前端用例均通过。
- 本轮没有启动桌面应用、修改系统代理或信任库，也没有执行集成测试、原生安装、跨平台构建或性能基准。部分单测使用本机回环连接及模拟平台命令。验证覆盖异常与并发路径，吞吐和内存峰值仍需实测。
- 停止时已转发的请求、已升级的 WebSocket 和透传隧道可能继续收尾。失败写入的临时详情在进程退出后不可恢复。WebSocket 预算仅约束面板保留的帧，不包含整份历史响应传输时的瞬时内存。外部命令的后代进程若持续占用管道，可能延迟释放对应名额。

<details>
<summary>本轮文件范围与验证命令</summary>

以下路径按目录合并列出，花括号表示同一目录下的多个文件。

- 桌面 Rust 位于 `apps/desktop/src-tauri/src/`，涉及 `agent_control.rs`、`workspace.rs`、`bootstrap/{cache,converters,events,mod,repository}.rs`、`commands/{certificates,protobuf,proxy,sessions,workspaces}.rs`。
- 代理与存储涉及 `crates/proxy-core/src/{breakpoints,connect,connection,grpc_client,http_proxy,server,tests,upstream,upstream_pool,ws_upgrade}.rs`、`crates/db/src/{sessions,workspaces}.rs`、`crates/tls-manager/src/{storage,trust}.rs`。
- 会话前端位于 `apps/desktop/src/features/sessions/`，涉及 `{imported-sessions.store,session-container.store,session-containers.helpers,session-export.helpers,session-export.helpers.test,session-import.helpers,use-session-events}.ts`、`use-session-events.test.tsx` 和 `components/SessionInspectorMessagesPane{,.stress.test}.tsx`。
- 桌面其他部分位于 `apps/desktop/src/`，涉及 `features/certificate-center/use-certificate-status.ts`、`features/proxy-status/{use-proxy-start-defaults.ts,use-proxy-status.test.tsx}`、`features/setup-wizard/SetupWizard{,.test}.tsx`、`pages/certificates/index{,.test}.tsx`、`services/commands/sessions{,.test}.ts`、`services/events/index{,.test}.ts` 和 `i18n/messages/{en,zh-CN}.ts`。
- 契约和说明涉及 `packages/shared-types/src/{sessions,contract.test}.ts`、`apps/desktop/user-guides/{en,zh-CN}/{certificate-setup,compose,sessions,settings,websocket-inspector}.md`、`docs/{API_SPEC,ARCHITECTURE,PAGE_BLUEPRINTS,SYSTEM_PROXY,UI_GUIDELINES,CODE_REVIEW_v0.18.0}.md`。

```sh
cargo check --workspace --all-targets --locked --offline
pnpm --filter @aiproxy/shared-types typecheck && pnpm --filter @aiproxy/desktop typecheck
cargo test --locked -p aiproxy-proxy-core --lib -- --test-threads=1
cargo test --offline --locked -p aiproxy-db --lib -- sessions::tests:: workspaces::tests:: --include-ignored --test-threads=1
cargo test --offline --locked -p aiproxy-tls-manager --lib -- certificate_command_ trust_removal_report_ macos_classifier_ macos_probe_runner_failure windows_probe_runner_failure --test-threads=1
cargo test --offline --locked -p aiproxy-desktop --bin AIProxy -- bootstrap:: commands::sessions:: commands::protobuf:: commands::proxy:: commands::workspaces:: commands::certificates::tests::partial_certificate_removal workspace::tests:: --test-threads=1
pnpm --filter @aiproxy/shared-types test src/contract.test.ts src/grpc-client.test.ts
pnpm --filter @aiproxy/desktop test src/features/sessions/ src/pages/sessions.test.tsx src/services/commands/ws.test.ts src/services/commands/sessions.test.ts src/services/events/index.test.ts src/features/proxy-status/ src/features/setup-wizard/ src/components/shared/SetupChecklistCard.test.tsx src/components/layout/hooks/use-proxy-lifecycle.autostart.test.tsx src/pages/certificates/index.test.tsx src/features/certificate-center/ src/services/commands/certificates.test.ts src/i18n/index.test.ts src/features/docs/docs-navigation.test.ts src/features/compose/grpc-client-call.test.ts src/features/compose/components/GrpcComposeWorkspace.test.tsx --exclude '**/*.integration.test.*' --maxWorkers=4
git diff --check HEAD
```

</details>

## 上一轮复审修复与编译（历史记录）

本次在 `master` 的 `3c85a0accfeda5e4763ad3c188830b55335c3e9a` 上复核当前工作区，包含此前暂存和未提交的改动。获取远端后，`origin/master` 与本地提交一致。首轮 21 项的实现见下节。本节按复审时的问题分组，覆盖后续 19 项和原报告单列的 R1–R3。编号仅用于本节，原始发现与行号保留在文末。

| 复审项 | 改动与复核重点 |
| --- | --- |
| 1、2 | [代理重启](../apps/desktop/src-tauri/src/commands/proxy.rs)先预留端口，再切换系统代理、结束旧断点和采集器，接好新采集器后才开始接收请求。根证书变更和重启共用生命周期锁。证书更新后若预检失败，停止旧解密监听并尝试恢复系统代理。旧监听退出时取消等待首个请求头或 TLS 握手的连接。 |
| 3、18 | 切换系统代理时，代理、上游与 SSL 设置表单按相关字段刷新，保留未保存的草稿。Agent 应用配置后，无论重启是否成功，都重新读取工作区和代理运行状态。工作区更新与系统代理偏好写入共用操作锁。 |
| 4 | [响应临时文件](../crates/proxy-core/src/upstream.rs)在新建文件时检查目录所有权，目录不再有效则重建。创建时遇到路径消失重试一次。检查在阻塞线程执行，分块写入沿用增量记账。 |
| 5 | [原生 gRPC](../crates/proxy-core/src/grpc_client.rs) 拆分二进制元数据时限制条目数量，响应头和尾部各保留前 256 项。[共享解析](../packages/shared-types/src/grpc-client.ts)兼容旧版超限事件，界面标记省略并保留终态。 |
| 6、15、19 | [时间查询](../crates/db/src/session_search.rs)只读取小数点后的连续数字，短小数不会混入时区。按 UTC 毫秒和剩余六位小数比较，分页再按 ID 区分。迁移时先建修正后的表达式索引再移除旧索引。桌面同毫秒排序保留细分精度。MCP 的 `since` 保留小数秒，绝对时间统一转为 UTC，无法解析时返回参数错误。 |
| 7、8 | [清空流程](../apps/desktop/src/features/sessions/use-session-events.ts)区分预清空、提交和回滚。失败时恢复原标签归属、排序、标记、置顶、导入记录和隧道，先还原已确认的完成序号，再补查数据库。提交后正文清理报错仍按已清空处理。命令兜底按清空前的 ID 过滤缓存和待处理事件，保留并发导入及新标签。 |
| 9、12 | WebSocket 帧在历史快照与实时批次之间按 ID 去重，去重集合随窗口回收。请求完成时取消仍在途的旧详情查询，按需刷新打开的详情，防止延迟的空结果或 404 覆盖终态。 |
| 10、11 | [启动参数](../apps/desktop/src/features/proxy-status/use-proxy-start-defaults.ts)等待目标工作区就绪。关闭 HTTP/2 时，上游池的两种 TLS 校验路径都不再通告 h2。透传隧道和 Compose 直连 gRPC 维持各自原有行为。 |
| 13、14 | [清空提交](../apps/desktop/src-tauri/src/bootstrap/mod.rs)按抓包代数回收旧实时 gRPC 槽位，保留切分点后的新流。详情和摘要在同一数据库锁内读取，删除、更新与清空会使旧查询的缓存写入资格失效。 |
| 16、17 | 采集器区分保留和删除的待完成请求，退出时释放遗留记录。淘汰失败回滚时按已提交的序号补发一次完成事件，覆盖同批进入的请求开始和结束记录。 |
| R1 | [上游连接池](../crates/proxy-core/src/upstream_pool.rs)先取得首个请求的独占租约，再发布连接。归还时先解锁再唤醒等待者，等待期限不随其他主机的活动延长。 |
| R2 | [gRPC 启动命令](../apps/desktop/src-tauri/src/commands/grpc_client.rs)读取描述符前预留调用 ID，准备和活动阶段共享 16 个名额。取消后不能用失效预留启动传输。若页面卸载后才收到启动成功响应，前端按原 ID 补发取消。 |
| R3 | [gRPC 历史](../apps/desktop/src/features/compose/grpc-client-call.ts)按序追加，迟到事件二分定位，复用已格式化内容。启动等待期与活动期共用每次调用 1024 条事件和 16 MiB 消息历史预算。保留响应头、终态和最新消息，按实际省略数量提示。 |

### 最终检查范围

- 已逐项静态复查成功、失败和迟到事件路径，核对 Rust、共享类型、界面消费、相邻测试及中英文帮助。补充的回归用例只做编译检查。
- macOS arm64 上，`node scripts/build-mcp-sidecar.mjs --profile debug`、`cargo build --workspace --locked`、`cargo check --workspace --all-targets --locked`、`pnpm --filter @aiproxy/shared-types typecheck` 和 `pnpm --filter @aiproxy/desktop build` 均通过。Vite 提示帮助文档分块为 597.23 kB，超过默认 500 kB 阈值。
- 未运行应用、测试、基准或系统代理操作，未在 Windows、Linux 编译。切换端口时新请求可能等待旧采集器结束，已建立的转发仍按原策略收尾。清空回滚依赖原生恢复通知送达。若取消先于原生命令首次执行，前端补取消无法撤回已发出的请求。
- 首次升级需要建立时间索引。16 MiB 按消息原始字节数和格式化文本 UTF-8 字节数的较大值累计，最新一条可单独超限，不能据此推算 JS 堆峰值。并发时序、旧库迁移耗时及性能收益仍需运行验证。

后续如授权执行测试，建议优先覆盖断点与证书切换、清空回滚、上游租约及 gRPC 取消和长流。以下命令本轮均未执行。

- `cargo test -p aiproxy-proxy-core -p aiproxy-db -p aiproxy-mcp -p aiproxy-desktop`
- `pnpm --filter @aiproxy/desktop test src/features/sessions/use-session-events.test.tsx src/hooks/protobuf/protobuf-completion.integration.test.tsx src/features/compose/grpc-client-call.test.ts src/features/compose/components/GrpcComposeWorkspace.test.tsx`
- `pnpm --filter @aiproxy/shared-types test src/grpc-client.test.ts src/contract.test.ts`

<details>
<summary>文件清单补充。相对首轮清单多涉及 36 个文件，合计 116 个文件，另有本报告</summary>

- `apps/desktop/src-tauri/src/` [agent_control.rs](../apps/desktop/src-tauri/src/agent_control.rs)
- `apps/desktop/src-tauri/src/commands/` [certificates.rs](../apps/desktop/src-tauri/src/commands/certificates.rs)、[common.rs](../apps/desktop/src-tauri/src/commands/common.rs)、[grpc_client.rs](../apps/desktop/src-tauri/src/commands/grpc_client.rs)
- `apps/desktop/src/components/layout/` [AppShell.tsx](../apps/desktop/src/components/layout/AppShell.tsx)
- `apps/desktop/src/components/shared/` [SetupChecklistCard.tsx](../apps/desktop/src/components/shared/SetupChecklistCard.tsx)
- `apps/desktop/src/features/compose/` [grpc-client-call.test.ts](../apps/desktop/src/features/compose/grpc-client-call.test.ts)、[grpc-client-call.ts](../apps/desktop/src/features/compose/grpc-client-call.ts)、[use-grpc-client-call.ts](../apps/desktop/src/features/compose/use-grpc-client-call.ts)
- `apps/desktop/src/features/sessions/components/` [SessionInspectorMessagesPane.stress.test.tsx](../apps/desktop/src/features/sessions/components/SessionInspectorMessagesPane.stress.test.tsx)、[SessionInspectorMessagesPane.tsx](../apps/desktop/src/features/sessions/components/SessionInspectorMessagesPane.tsx)
- `apps/desktop/src/features/sessions/` [session-container.store.ts](../apps/desktop/src/features/sessions/session-container.store.ts)、[use-sessions.test.tsx](../apps/desktop/src/features/sessions/use-sessions.test.tsx)
- `apps/desktop/src/features/setup-wizard/` [SetupWizard.tsx](../apps/desktop/src/features/setup-wizard/SetupWizard.tsx)、[SetupWizardSteps.test.tsx](../apps/desktop/src/features/setup-wizard/SetupWizardSteps.test.tsx)、[SetupWizardSteps.tsx](../apps/desktop/src/features/setup-wizard/SetupWizardSteps.tsx)
- `apps/desktop/src/pages/settings/sections/` [ProxySettingsSection.tsx](../apps/desktop/src/pages/settings/sections/ProxySettingsSection.tsx)、[SslProxyingSection.tsx](../apps/desktop/src/pages/settings/sections/SslProxyingSection.tsx)、[UpstreamProxySection.tsx](../apps/desktop/src/pages/settings/sections/UpstreamProxySection.tsx)、[ssl-proxying-section.test.tsx](../apps/desktop/src/pages/settings/sections/ssl-proxying-section.test.tsx)
- `apps/desktop/src/services/commands/` [sessions.test.ts](../apps/desktop/src/services/commands/sessions.test.ts)、[sessions.ts](../apps/desktop/src/services/commands/sessions.ts)
- `apps/desktop/src/services/events/` [index.test.ts](../apps/desktop/src/services/events/index.test.ts)、[index.ts](../apps/desktop/src/services/events/index.ts)
- `apps/desktop/user-guides/en/` [certificate-setup.md](../apps/desktop/user-guides/en/certificate-setup.md)
- `apps/desktop/user-guides/zh-CN/` [certificate-setup.md](../apps/desktop/user-guides/zh-CN/certificate-setup.md)
- `crates/db/src/` [schema.rs](../crates/db/src/schema.rs)
- `crates/mcp-server/src/tools/` [insights.rs](../crates/mcp-server/src/tools/insights.rs)、[session_field_search.rs](../crates/mcp-server/src/tools/session_field_search.rs)、[sessions.rs](../crates/mcp-server/src/tools/sessions.rs)
- `crates/proxy-core/src/` [connect.rs](../crates/proxy-core/src/connect.rs)、[grpc_live.rs](../crates/proxy-core/src/grpc_live.rs)、[lib.rs](../crates/proxy-core/src/lib.rs)、[server.rs](../crates/proxy-core/src/server.rs)、[timing_connector.rs](../crates/proxy-core/src/timing_connector.rs)
- `packages/shared-types/src/` [grpc-client.ts](../packages/shared-types/src/grpc-client.ts)

</details>

## 首轮修复记录（历史）

已基于 `master` 的 `3c85a0ac` 在本地工作区实现 01–14、F1–F3、P1–P4 共 21 项修复和改进。性能一栏按原报告全部四项处理。**仅做编译验证**。R1–R3 仍为单独的待验证风险。本节之后保留修复前的审查记录，原行号对应基线快照。

| 原编号 | 当前实现 |
| --- | --- |
| 01、02、10 | 屏蔽临时行与失效保留 ID，保留 HAR 时按明确的其他 ID 删除。按消息产生顺序区分清空前后的抓包，定向删除只抑制目标的延迟终态。会话和测试时间线同事务清空。WebSocket 帧按序提交后通知界面。 |
| 03、09、14 | 换端口时先启动新监听，系统代理切换失败保留旧监听，原端口重启失败尝试恢复系统快照。启动入口沿用 HTTP/2 配置，系统代理偏好写入成功后同步工作区视图。 |
| 04、06、P4 | DNS 覆盖地址参与连接复用和待建连接的识别。响应临时文件按进程隔离，持锁保护活动目录，分块写入增量记账。重开校验失败时报告转发失败。 |
| 05、12、F2 | Rust 事件与前端统一使用 camelCase，共用测试样例。二进制元数据按实际字节发送，避免重复编码。客户端流和双向流支持留空启动，显式 `{}` 仍发送消息。 |
| 07、13、F1、P3 | HAR 保留截断标志，兼容旧注释，末组字节重新编码。桌面端经 `write_har_export` 分块写入，提交前可以取消。 |
| 08、F3 | 长时间等待仅提示，保留真实状态和详情。排序和置顶仅作用于同级请求，标记按容器隔离，关闭应用后不保留。 |
| 11 | 搜索、分页和洞察统计统一按 UTC 时刻比较，复用时间线索引表达式并保留毫秒以下的精度。 |
| P1、P2 | 前端按批更新完成序号索引，同步处理删除、淘汰及恢复。后端以按 ID 索引的摘要和顺序队列替代热路径上的两份全量快照。 |

### 编译结果

| 范围 | 命令 | 结果 |
| --- | --- | --- |
| 共享类型 | `pnpm --filter @aiproxy/shared-types typecheck` | 通过 |
| 桌面前端 | `pnpm --filter @aiproxy/desktop build` | 通过。Vite 提示帮助文档分块约 594 kB，超过默认 500 kB 阈值 |
| 原生配套程序 | `node scripts/build-mcp-sidecar.mjs --profile debug` | 已生成 macOS arm64 的 MCP 与独立抓包 CLI |
| Rust 工作区 | `cargo build --workspace --locked` | Debug 构建通过 |
| Rust 全目标 | `cargo check --workspace --all-targets --locked` | 包括测试代码的编译检查通过，未执行测试 |

没有启动应用、执行测试、基准或安装打包。并发顺序、系统代理恢复、界面交互、跨进程清理和性能收益仍需运行验证。Windows 与 Linux 未编译。操作系统拒绝原始快照恢复时会保留警告。旧版无锁响应文件无法确认归属，启动时不主动清除。桌面 HAR 发布优先使用同目录硬链接，不支持时使用独占新建和流式复制。异常退出可能留下 `.part` 文件，复制期间异常退出也可能留下未完成的目标文件。浏览器开发模式仍在内存合并 HAR。前端首次加载完成记录的成本仍随数据库存量线性增长。

<details>
<summary>本轮文件清单（除本报告外共 80 个文件，含测试和双语帮助）</summary>

- `apps/desktop/src-tauri/src/bootstrap/` [cache.rs](../apps/desktop/src-tauri/src/bootstrap/cache.rs)、[events.rs](../apps/desktop/src-tauri/src/bootstrap/events.rs)、[mod.rs](../apps/desktop/src-tauri/src/bootstrap/mod.rs)、[repository.rs](../apps/desktop/src-tauri/src/bootstrap/repository.rs)
- `apps/desktop/src-tauri/src/commands/` [files.rs](../apps/desktop/src-tauri/src/commands/files.rs)、[protobuf.rs](../apps/desktop/src-tauri/src/commands/protobuf.rs)、[proxy.rs](../apps/desktop/src-tauri/src/commands/proxy.rs)、[workspaces.rs](../apps/desktop/src-tauri/src/commands/workspaces.rs)
- `apps/desktop/src-tauri/src/` [contract_parity_tests.rs](../apps/desktop/src-tauri/src/contract_parity_tests.rs)、[main.rs](../apps/desktop/src-tauri/src/main.rs)、[workspace.rs](../apps/desktop/src-tauri/src/workspace.rs)
- `apps/desktop/src/components/layout/hooks/` [use-proxy-lifecycle.autostart.test.tsx](../apps/desktop/src/components/layout/hooks/use-proxy-lifecycle.autostart.test.tsx)、[use-proxy-lifecycle.ts](../apps/desktop/src/components/layout/hooks/use-proxy-lifecycle.ts)
- `apps/desktop/src/features/compose/components/` [GrpcComposeWorkspace.test.tsx](../apps/desktop/src/features/compose/components/GrpcComposeWorkspace.test.tsx)、[GrpcComposeWorkspace.tsx](../apps/desktop/src/features/compose/components/GrpcComposeWorkspace.tsx)
- `apps/desktop/src/features/proxy-status/` [use-proxy-start-defaults.ts](../apps/desktop/src/features/proxy-status/use-proxy-start-defaults.ts)、[use-proxy-status.test.tsx](../apps/desktop/src/features/proxy-status/use-proxy-status.test.tsx)、[use-proxy-status.ts](../apps/desktop/src/features/proxy-status/use-proxy-status.ts)
- `apps/desktop/src/features/sessions/components/` [SessionContextMenu.test.tsx](../apps/desktop/src/features/sessions/components/SessionContextMenu.test.tsx)、[SessionContextMenu.tsx](../apps/desktop/src/features/sessions/components/SessionContextMenu.tsx)、[SessionExplorerPane.test.tsx](../apps/desktop/src/features/sessions/components/SessionExplorerPane.test.tsx)、[SessionExplorerPane.tsx](../apps/desktop/src/features/sessions/components/SessionExplorerPane.tsx)、[SessionExportDialog.test.tsx](../apps/desktop/src/features/sessions/components/SessionExportDialog.test.tsx)、[SessionExportDialog.tsx](../apps/desktop/src/features/sessions/components/SessionExportDialog.tsx)、[SessionsWorkspacePanel.tsx](../apps/desktop/src/features/sessions/components/SessionsWorkspacePanel.tsx)
- `apps/desktop/src/features/sessions/` [session-cache.helpers.test.ts](../apps/desktop/src/features/sessions/session-cache.helpers.test.ts)、[session-cache.helpers.ts](../apps/desktop/src/features/sessions/session-cache.helpers.ts)、[session-containers.helpers.test.ts](../apps/desktop/src/features/sessions/session-containers.helpers.test.ts)、[session-containers.helpers.ts](../apps/desktop/src/features/sessions/session-containers.helpers.ts)、[session-explorer.helpers.test.ts](../apps/desktop/src/features/sessions/session-explorer.helpers.test.ts)、[session-explorer.helpers.ts](../apps/desktop/src/features/sessions/session-explorer.helpers.ts)、[session-export.helpers.test.ts](../apps/desktop/src/features/sessions/session-export.helpers.test.ts)、[session-export.helpers.ts](../apps/desktop/src/features/sessions/session-export.helpers.ts)、[session-import.helpers.ts](../apps/desktop/src/features/sessions/session-import.helpers.ts)、[use-pending-session-timeout.ts](../apps/desktop/src/features/sessions/use-pending-session-timeout.ts)、[use-session-events.test.tsx](../apps/desktop/src/features/sessions/use-session-events.test.tsx)、[use-session-events.ts](../apps/desktop/src/features/sessions/use-session-events.ts)、[use-session-filters.ts](../apps/desktop/src/features/sessions/use-session-filters.ts)、[use-session-selection.ts](../apps/desktop/src/features/sessions/use-session-selection.ts)
- `apps/desktop/src/hooks/protobuf/` [protobuf-completion.integration.test.tsx](../apps/desktop/src/hooks/protobuf/protobuf-completion.integration.test.tsx)、[session-completion.store.test.ts](../apps/desktop/src/hooks/protobuf/session-completion.store.test.ts)、[session-completion.store.ts](../apps/desktop/src/hooks/protobuf/session-completion.store.ts)、[use-session-completion.ts](../apps/desktop/src/hooks/protobuf/use-session-completion.ts)
- `apps/desktop/src/i18n/messages/` [en.ts](../apps/desktop/src/i18n/messages/en.ts)、[zh-CN.ts](../apps/desktop/src/i18n/messages/zh-CN.ts)
- `apps/desktop/src/pages/` [sessions.test.tsx](../apps/desktop/src/pages/sessions.test.tsx)
- `apps/desktop/src/pages/sessions/` [index.tsx](../apps/desktop/src/pages/sessions/index.tsx)
- `apps/desktop/src/services/commands/` [files.ts](../apps/desktop/src/services/commands/files.ts)
- `apps/desktop/user-guides/en/` [agent-access.md](../apps/desktop/user-guides/en/agent-access.md)、[compose.md](../apps/desktop/user-guides/en/compose.md)、[dns-mapping.md](../apps/desktop/user-guides/en/dns-mapping.md)、[sessions.md](../apps/desktop/user-guides/en/sessions.md)、[settings.md](../apps/desktop/user-guides/en/settings.md)
- `apps/desktop/user-guides/zh-CN/` [agent-access.md](../apps/desktop/user-guides/zh-CN/agent-access.md)、[compose.md](../apps/desktop/user-guides/zh-CN/compose.md)、[dns-mapping.md](../apps/desktop/user-guides/zh-CN/dns-mapping.md)、[sessions.md](../apps/desktop/user-guides/zh-CN/sessions.md)、[settings.md](../apps/desktop/user-guides/zh-CN/settings.md)
- `crates/db/src/` [insights.rs](../crates/db/src/insights.rs)、[session_search.rs](../crates/db/src/session_search.rs)、[sessions.rs](../crates/db/src/sessions.rs)、[test_timelines.rs](../crates/db/src/test_timelines.rs)、[workspaces.rs](../crates/db/src/workspaces.rs)
- `crates/proxy-core/src/` [capture_budget.rs](../crates/proxy-core/src/capture_budget.rs)、[grpc_client.rs](../crates/proxy-core/src/grpc_client.rs)、[http_proxy.rs](../crates/proxy-core/src/http_proxy.rs)、[streaming_tests.rs](../crates/proxy-core/src/streaming_tests.rs)、[types.rs](../crates/proxy-core/src/types.rs)、[upstream.rs](../crates/proxy-core/src/upstream.rs)、[upstream_pool.rs](../crates/proxy-core/src/upstream_pool.rs)
- `docs/` [API_SPEC.md](../docs/API_SPEC.md)、[ARCHITECTURE.md](../docs/ARCHITECTURE.md)、[PAGE_BLUEPRINTS.md](../docs/PAGE_BLUEPRINTS.md)、[PRD.md](../docs/PRD.md)、[SYSTEM_PROXY.md](../docs/SYSTEM_PROXY.md)、[UI_GUIDELINES.md](../docs/UI_GUIDELINES.md)
- `packages/shared-types/src/contract-fixtures/` [grpc-client-events.json](../packages/shared-types/src/contract-fixtures/grpc-client-events.json)
- `packages/shared-types/src/` [contract.test.ts](../packages/shared-types/src/contract.test.ts)、[grpc-client.test.ts](../packages/shared-types/src/grpc-client.test.ts)、[sessions.ts](../packages/shared-types/src/sessions.ts)

</details>

## 原始审查快照

**最先处理会话误删、抓包遗漏和代理切换失败。** 这三条路径会影响用户保留的调试数据或其他应用的联网。另一个可以独立修复的问题是 gRPC 工作台的消息与结束事件无法通过前端校验，服务端可能已经处理了请求，界面却一直显示进行中。

| 核对项 | 结果 |
| --- | --- |
| 审查快照 | [工作区版本](../Cargo.toml#L20) 为 `0.18.0`，`master` 指向 `3c85a0accfeda5e4763ad3c188830b55335c3e9a` |
| 同步情况 | 已获取 `small-dream/AIProxy` 的 `origin/master`，`HEAD`、`FETCH_HEAD` 和远端跟踪引用一致，领先与落后均为 0。无 Git 子模块，审查开始时工作区和暂存区干净 |
| 范围 | 审查当前源码快照，覆盖代理生命周期、上游连接池、大响应、桌面抓包与存储、会话操作、HAR、Protobuf / gRPC 和 MCP 时间查询。对照产品需求、API、帮助、相邻测试及锁定版本的本地依赖源码 |
| 证据边界 | 未运行应用、测试、基准或项目脚本，未编译验证。没有核验已发布安装包。下文的验证均为建议，性能数字只表示代码推导的操作量或数据量 |

## 结论与优先级

| 影响 | 发现 | 优先处理的结果 |
| --- | --- | --- |
| 高 | 01–07 共 7 项 | 保住目标会话与完成记录，避免系统流量指向失效端口或旧环境，恢复 gRPC 终态，保证转发和重放内容完整 |
| 中 | 08–14 共 7 项 | 修正状态与配置偏差、清空事务、时间边界和二进制转换 |
| 功能缺口 | F1–F3 共 3 项 | 接通导出取消、无首条消息启动和会话列表操作 |
| 性能 | P1–P4 共 4 项 | 先解决随累计抓包数增长的复制，再处理批量导出与并发落盘 |
| 待验证 | R1–R3 共 3 项 | 用可控调度验证连接租用和取消竞态，在事件契约修复后测长流渲染 |

严重度按潜在后果排列。下文明确写出每项成立的前提。涉及删除、系统设置和请求重放的建议验证均使用隔离数据、模拟系统代理或本地合成服务。

## 高影响问题

### 01　“清除其他会话”可能连刚重放成功的请求一起删除

1. 在一条慢请求上执行 Repeat。界面先插入 `pending-repeat-*` 临时行。此时右键打开这行的菜单，菜单保存了当时的摘要对象。
2. 保持菜单打开，等待请求完成。桌面端保存真实会话，前端移除临时行、选中新的真实 ID。菜单仍引用临时 ID。
3. 点击“清除其他会话”。后端仅筛选 `id != keep_session_id`。临时 ID 不在缓存中，**缓存内每一条会话都会进入删除列表**，包括刚生成的真实记录及其正文。

证据见 [临时行创建](../apps/desktop/src/features/sessions/use-session-context-actions.ts#L424)、[右键目标](../apps/desktop/src/features/sessions/use-session-context-actions.ts#L152)、[重放替换](../apps/desktop/src/features/sessions/use-session-repeat.ts#L137)、[先保存再返回](../apps/desktop/src-tauri/src/commands/compose.rs#L148)、[菜单操作](../apps/desktop/src/features/sessions/components/SessionContextMenu.tsx#L211)、[传递保留 ID](../apps/desktop/src/pages/sessions/index.tsx#L773)、[删除集合](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L695)和[正文清理](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L1355)。

**修复与验证**　临时行禁用该操作，目标被替换或淘汰时关闭菜单。后端在持有生命周期锁时确认保留对象仍存在，失效则原样返回错误。仅在前端存在的 HAR 导入项应显式指定删除范围。用两条测试记录和一个过期 ID 验证零删除，再用有效 ID 验证仅保留目标及其正文。

### 02　删除 A 可能吞掉 B 的完成事件，清空后首批新抓包也可能丢失

[采集循环](../apps/desktop/src-tauri/src/commands/proxy.rs#L451)在等待通道消息**之前**读取全局 `session_generation`。假设 B 已有 Pending 记录，采集器正等待下一条消息。此时[删除 A](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L752)令代数加一，随后 B 的终态先到。采集器仍携带旧值，[写入入口](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L808)直接丢弃整批，不落库也不通知界面。单批最多 [50 条](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L56)。

同一问题也影响[清空](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L574)及[保留一条](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L695)。即使删除失败，代数已变化。若清空后首条是只有终态的 [CONNECT 失败](../crates/proxy-core/src/connect.rs#L114)，没有后续更新可补回。WebSocket 还有[直接发至界面](../apps/desktop/src-tauri/src/commands/proxy.rs#L498)但[跳过落库](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L832)的分支。

**修复与验证**　让全量清空边界与消息产生顺序一致，定向删除只拦截已成功删除的 ID。仅把读取代数移到接收之后，仍会让排队中的旧消息获得新代数。用可控通道固定上述顺序，覆盖删除成功、删除失败、清空后新终态和清空前延迟终态，逐一核对事件、摘要和数据库。

### 03　更换端口失败后，系统代理仍指向已停止的监听器

已接管系统代理时，在[代理设置](../apps/desktop/src/pages/settings/sections/ProxySettingsSection.tsx#L84)保存一个被占用的新端口。后端[先关闭原监听器](../apps/desktop/src-tauri/src/commands/proxy.rs#L233)，之后才[绑定新端口](../crates/proxy-core/src/server.rs#L113)。绑定失败触发 [Drop 回滚](../apps/desktop/src-tauri/src/commands/proxy.rs#L644)，[回滚实现](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L1275)仅更新运行状态并设置警告。仍使用原系统代理的应用会失去该网络路径，直到监听恢复或系统代理配置得到修正。

现有[回滚测试](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L2147)明确要求保留开启标志和警告。这是现有恢复策略的缺口。即使后续重试成功，[启动状态更新](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L1240)和[重新应用成功分支](../apps/desktop/src-tauri/src/commands/proxy.rs#L556)也没有清掉这次失败生成的旧警告。

**修复与验证**　跨端口时先准备新监听器，成功后再切换。必须先停旧监听器的路径在失败时尝试恢复原快照，恢复失败才保留重试信息。用模拟系统代理和绑定失败注入验证旧端口仍可用或系统配置已恢复，成功重试后只清除对应警告。

### 04　DNS 映射保存成功后，新请求仍可能发往旧环境

[帮助说明](../apps/desktop/user-guides/zh-CN/dns-mapping.md#L35)承诺保存即生效。[保存命令](../apps/desktop/src-tauri/src/commands/rules.rs#L1421)更新数据库和内存规则。对于走代理的普通 HTTP/HTTPS 请求，[转发逻辑](../crates/proxy-core/src/upstream.rs#L370)已解析出新 IP，但[池键](../crates/proxy-core/src/upstream_pool.rs#L40)只有协议、主机和端口。[命中可用连接](../crates/proxy-core/src/upstream_pool.rs#L419)会直接返回，只有[建立新连接](../crates/proxy-core/src/upstream_pool.rs#L528)才使用该 IP。

由 A 切到 B 或禁用映射后，只要旧连接仍可复用，后续请求就可能继续到 A。日志中的 `dns_override_applied` 发生在取连接之前，无法证明目标已经切换。

**修复与验证**　将有效覆盖地址及无覆盖状态纳入连接池和进行中建连的共同键，保留原域名 Host 与 SNI。用同域同端口、返回不同标识的两个本地服务预热 A，切换 B 后立即发下一条请求，再禁用规则。分别核对 HTTP/1.1 keep-alive 和 HTTP/2。Compose 直连不经过这条路径。

### 05　gRPC 工作台会丢弃消息和结束事件

[Rust 事件枚举](../crates/proxy-core/src/grpc_client.rs#L72)只设置了 `rename_all = "camelCase"`，外层通过 `flatten` 合入枚举。[锁定的 serde_derive 1.0.230](../Cargo.lock#L5147) 在 `src/internals/ast.rs:85–102` 分别处理变体名和变体字段。字段需要变体自己的重命名规则或枚举的 `rename_all_fields`。[桌面端直接发送事件](../apps/desktop/src-tauri/src/commands/grpc_client.rs#L105)，中间没有再转换键名。

| 事件 | 由序列化规则推导的键 | [前端校验](../packages/shared-types/src/grpc-client.ts#L137)要求 | 结果 |
| --- | --- | --- | --- |
| `responseHeaders` | `headers` | `headers` | 元数据合法时可显示 |
| `requestMessage` / `responseMessage` | `size_bytes` | `sizeBytes` | 消息被拒绝 |
| `finished` | `duration_ms`、`status_code` 等 | `durationMs`、`statusCode` 等 | 成功、失败、取消的终态均被拒绝 |

[事件订阅](../apps/desktop/src/services/events/index.ts#L317)捕获异常后仅记警告。[视图状态](../apps/desktop/src/features/compose/grpc-client-call.ts#L32)依赖 `finished` 设置 `ended`，[发起按钮](../apps/desktop/src/features/compose/components/GrpcComposeWorkspace.tsx#L207)因此持续禁用。这里指 Compose 的主动调用，不涉及代理 Inspector 的帧时间线。

**修复与验证**　补齐枚举字段命名规则。现有 [Rust 测试](../crates/proxy-core/src/grpc_client.rs#L1042)直接匹配枚举，[前端测试](../apps/desktop/src/services/events/index.test.ts#L296)手写 camelCase。建议用真实 Rust DTO 序列化结果做共享样例，在 TypeScript 端逐项解析，再确认成功、解码失败、连接失败及取消后均可发起下一次调用。

### 06　并行启动另一个抓包进程可能中断大响应

[桌面](../apps/desktop/src-tauri/src/commands/proxy.rs#L399)和[独立 CLI](../crates/capture-cli/src/capture.rs#L82)都进入[启动清理](../crates/proxy-core/src/server.rs#L103)。两进程若共用系统临时根目录，就共用 [`aiproxy-response-spool`](../crates/proxy-core/src/upstream.rs#L1690)，但各自只有进程内账本。[清理循环](../crates/proxy-core/src/upstream.rs#L1895)删除所有未在本进程登记的普通文件，不检查其他实例持有情况。

在允许删除已打开文件的系统上，A 正在[写入超过 20 MiB 的缓冲响应](../crates/proxy-core/src/upstream.rs#L1544)，B 用另一端口和数据目录启动，可能删除 A 仍在写的文件路径。A 可继续写入已打开的文件，却在[按路径重新打开](../crates/proxy-core/src/http_proxy.rs#L1542)时失败。此时[会话终态已发出](../crates/proxy-core/src/http_proxy.rs#L1500)，列表可能记录上游成功而客户端未收到完整正文。

**修复与验证**　按实例隔离临时目录，通过持有锁确认原进程已经退出后再回收，成功重开文件后再提交相应状态。用同一临时根目录下的两个进程，在 A 写入与重开之间启动 B，核对 A 收到的正文长度和内容，同时确认已退出实例的残留仍可清理。

### 07　截断请求经 HAR 往返后可以被当作完整请求重发

[导出器](../apps/desktop/src/features/sessions/session-export.helpers.ts#L334)把捕获截断或导出裁剪写入 `comment`。[导入器](../apps/desktop/src/features/sessions/session-import.helpers.ts#L70)只恢复文本或 Base64 和大小，[请求体还以 0 作为备用大小](../apps/desktop/src/features/sessions/session-import.helpers.ts#L236)，未恢复 `truncated`。[Repeat](../apps/desktop/src/features/sessions/use-session-context-actions.ts#L475)只检查这个标志，因此可以实际发出原请求的非空前缀。与[帮助中的重放限制](../apps/desktop/user-guides/zh-CN/sessions.md#L140)冲突。

**修复与验证**　为自家 HAR 增加结构化截断信息，兼容既有导出标记。重用[现有 10 字节裁成 4 字节的样例](../apps/desktop/src/features/sessions/session-export.helpers.test.ts#L581)，补断言导入后仍标记截断、再次导出保留标记、Repeat 未调用发送命令。完整正文应仍能重发。

## 中等影响问题

### 08　已失败的连接和仍在工作的长流会被界面改成 504

真实的 [CONNECT 失败](../crates/proxy-core/src/connect.rs#L76)以状态码 `0` 和 [failure 字段](../crates/proxy-core/src/types.rs#L639)发送终态。[数据库完成判定](../crates/db/src/session_completion.rs#L100)承认这种终态。另一类记录是[流式转发的初始摘要](../crates/proxy-core/src/http_proxy.rs#L982)，它要等到[流结束](../crates/proxy-core/src/http_proxy.rs#L1871)才得到最终更新。

[桌面定时器](../apps/desktop/src/features/sessions/use-pending-session-timeout.ts#L60)和[缓存更新](../apps/desktop/src/features/sessions/session-cache.helpers.ts#L99)只根据非正状态码和 [120 秒阈值](../apps/desktop/src/features/sessions/session-cache.helpers.ts#L12)写入 504、结束时间和耗时。结果是失败连接放久后也会被改写，活跃长流则可能在结束前暂时显示超时。[列表展示](../apps/desktop/src/features/sessions/session-explorer.helpers.ts#L384)和[详情加载条件](../apps/desktop/src/features/sessions/use-session-selection.ts#L77)受影响，数据库原始记录未因此改变。

**修复与验证**　对齐前后端完成判定，为仍活跃的流保留进行中状态。对缺乏终态的请求单独显示等待提示，避免生成并未收到的 HTTP 状态码。[现有测试](../apps/desktop/src/features/sessions/session-cache.helpers.test.ts#L21)区分新旧记录，建议用模拟时钟再覆盖 121 秒前已失败的 CONNECT、持续收数的 SSE 和失去后续更新的请求。

### 09　关闭 HTTP/2 后，从桌面工具栏重启代理会重新启用它

[设置页保存](../apps/desktop/src/pages/settings/sections/ProxySettingsSection.tsx#L84)会把 `http2Enabled` 作为 `enableHttp2` 传入当次启动。[自动启动](../apps/desktop/src/components/layout/hooks/use-proxy-lifecycle.ts#L92)、[手动启停](../apps/desktop/src/components/layout/hooks/use-proxy-lifecycle.ts#L252)、[端口切换](../apps/desktop/src/components/layout/hooks/use-proxy-lifecycle.ts#L294)和[引导页启动参数](../apps/desktop/src/features/proxy-status/use-proxy-start-defaults.ts#L28)没有带上已保存的开关。[命令客户端](../apps/desktop/src/services/commands/proxy.ts#L43)经过[参数规范化](../packages/shared-types/src/proxy.ts#L133)后把缺省值补为 `true`，影响[代理配置](../apps/desktop/src-tauri/src/commands/proxy.rs#L259)和 [ALPN 协商](../apps/desktop/src-tauri/src/commands/certificates.rs#L2285)。用户看到的[设置](../apps/desktop/user-guides/zh-CN/settings.md#L170)仍为关闭，实际连接却可再次协商 HTTP/2。[原生层沿用运行状态的重启路径](../apps/desktop/src-tauri/src/commands/proxy.rs#L178)显式传入该值，不受这个缺省值问题影响。

**修复与验证**　所有入口共用一处启动参数构造逻辑，明确保留 `false`。分别保存开启和关闭，核对立即应用、停后再启、重开应用及换端口后的启动参数与协议协商结果。

### 10　清空的第二步失败时，列表能恢复，数据库里的会话已经被删

[清空入口](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L395)顺序调用[会话删除事务](../crates/db/src/sessions.rs#L487)和[测试时间线删除事务](../crates/db/src/test_timelines.rs#L282)。前者提交时，摘要、关联详情和 WebSocket 数据已删除。若后者失败，函数提前返回，正文文件清理也被跳过。[上层错误分支](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L593)恢复内存中的摘要并发出恢复事件，无法补回数据库里已经提交的删除。用户当下可见的记录在重启后会消失。

**修复与验证**　在同一数据库事务内删除会话及时间线，提交成功后再处理正文文件并记录清理失败。[现有失败测试](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L1736)让连接从一开始就不可用。建议在内存数据库中专门令第二步失败，核对摘要、详情、标记、正文和界面均保持原状。

### 11　MCP 按时间查询时，边界所在秒的记录会漏掉或多出

[抓包时间](../crates/proxy-core/src/http_io.rs#L763)经[存储转换](../crates/capture-store/src/lib.rs#L106)以 [TEXT](../crates/db/src/schema.rs#L123) 保存。[普通会话查询](../crates/mcp-server/src/tools/sessions.rs#L409)和[统计查询](../crates/mcp-server/src/tools/insights.rs#L174)接受时间范围，快捷时间还会生成[以 Z 结尾的整秒值](../crates/mcp-server/src/tools/sessions.rs#L919)。[普通搜索条件](../crates/db/src/session_search.rs#L382)和[统计条件](../crates/db/src/insights.rs#L241)直接比较文本。快照完成时间另有转换逻辑。

例如 `2026-12-21T10:00:00.500+00:00` 在时间上比 `2026-12-21T10:00:00Z` 晚 500 毫秒，文本比较却因 `.` 排在 `Z` 前而判为更早。把整秒值作为下限会漏掉这条记录，作为上限又会把它算进去。

**修复与验证**　写入和查询统一为可索引、精度一致的 UTC 时间值，并兼容旧数据。用同一时刻的 `Z`、`+00:00` 两种写法和晚 500 毫秒的记录，检查 `search_sessions` 与 `get_insights` 在上下边界的结果是否一致。

### 12　gRPC 二进制元数据在发送和接收时都可能失真

[工作台约定](../apps/desktop/user-guides/zh-CN/compose.md#L74)用 Base64 表示 `-bin` 元数据。[发送端](../crates/proxy-core/src/grpc_client.rs#L806)先解码，再把原始字节写入普通 HTTP 头，随后[直接包装为 MetadataMap](../crates/proxy-core/src/grpc_client.rs#L605)。[接收端](../crates/proxy-core/src/grpc_client.rs#L829)又对已经按线协议编码的头值做一遍 Base64。核对了[锁定的 tonic 0.14.11](../Cargo.lock#L6759) 本地源码，`metadata/map.rs:268–293` 的包装不做编码，`metadata/encoding.rs:154–157` 的二进制类型才会编码。

- 输入 `AA==` 解码为零字节，无法构造普通 HTTP 头值。
- 输入 `YWJj` 会将 `abc` 直接交给传输层。若服务端返回头值 `YWJj`，界面收到的是再次编码的 `WVdKag==`。

**修复与验证**　发送时通过 tonic 的二进制元数据类型写入解码后的字节，读取时先取实际字节，再按界面约定编码一次。用含 `00 FF` 的合成样本和普通 ASCII 元数据对照，分别检查请求头、响应头及尾部元数据。该问题独立于 05 的事件字段命名。

### 13　HAR 裁剪二进制正文后，生成的 Base64 可能被严格解码器拒绝

[裁剪实现](../apps/desktop/src/features/sessions/session-export.helpers.ts#L469)截取编码字符再补 `=`，没有清零末尾字符中已经超出预算的比特。以三个 `FF` 字节编码成的 `////` 为例。

| 保留字节数 | 当前算法 | 规范编码 |
| --- | --- | --- |
| 1 | `//==` | `/w==` |
| 2 | `///=` | `//8=` |

默认 20 MiB 预算除以 3 余 2。[导入上限](../apps/desktop/src/features/sessions/session-import.helpers.ts#L28)允许读取超过导出预算的样本，因此导入较大的二进制正文再导出就可能触发。未超过预算的正文不走该裁剪分支。[现有测试](../apps/desktop/src/features/sessions/session-export.helpers.test.ts#L544)使用宽松的 `Buffer.from` 解码检查长度，[Compose 使用的标准解码器](../apps/desktop/src-tauri/src/commands/compose.rs#L54)会拒绝非零尾位，见[锁定的 base64 版本](../Cargo.lock#L97)中 `engine/general_purpose/decode_suffix.rs:141–143`。

**修复与验证**　只需对不完整的最后一组按实际保留字节重新编码。预算除以 3 的余数取 0、1、2，逐项检查编码规范性和解码后的前缀内容。编码正确后仍须保留 07 的截断保护。

### 14　切换系统代理后，工作区列表与 Agent 可能仍返回旧开关

[启用](../apps/desktop/src-tauri/src/commands/proxy.rs#L1107)和[禁用](../apps/desktop/src-tauri/src/commands/proxy.rs#L1246)成功后更新了 SQLite 和 `BootstrapStatus`，没有同步 [WorkspaceManager 的内存副本](../apps/desktop/src-tauri/src/workspace.rs#L83)。前端随即[刷新工作区](../apps/desktop/src/features/proxy-status/use-proxy-status.ts#L107)，但[列表命令](../apps/desktop/src-tauri/src/commands/workspaces.rs#L123)返回的正是该副本。[Agent 状态](../apps/desktop/src-tauri/src/agent_control.rs#L1465)也读取其中的[系统代理字段](../apps/desktop/src-tauri/src/agent_control.rs#L2065)。因此切换已生效、偏好已保存，工作区级别的回读值却可能要等到[重新加载](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L283)才更新。

**修复与验证**　持久化成功后同步目标工作区的对应字段，区分系统操作失败和偏好保存失败。用模拟系统代理连续开启、关闭，不重启应用，比较运行状态、列表、Agent 与数据库中的值，并确认未改变其他工作区。

## 功能缺口

### F1　导出 HAR 时可以关闭对话框，却不能取消正在进行的导出

[PRD 对 HAR 批量解码的要求](PRD.md#L512)包括取消能力。[导出逻辑](../apps/desktop/src/features/sessions/session-export.helpers.ts#L691)已经支持 `AbortSignal`，但[弹窗启动导出](../apps/desktop/src/features/sessions/components/SessionExportDialog.tsx#L116)未传入信号。[取消按钮](../apps/desktop/src/features/sessions/components/SessionExportDialog.tsx#L248)只触发[关闭界面](../apps/desktop/src/pages/sessions/index.tsx#L1536)，加载和转换仍可继续，最终仍可能[进入文件保存](../apps/desktop/src/features/sessions/session-export.helpers.ts#L815)。用户若因选错数据而取消，尤其容易误判操作结果。

**建议**　每次导出创建独立的取消控制器，关闭时中止任务，保存前再次检查。若文件写入阶段已不可中止，明确展示当前状态。用延迟返回的详情请求模拟导出中途取消，确认取消后不再保存，下一次导出不受影响。

### F2　gRPC 客户端流和双向流不能先建立调用、稍后再发消息

[API](API_SPEC.md#L3987)允许省略首条消息，[Rust 入口](../crates/proxy-core/src/grpc_client.rs#L346)和[测试](../crates/proxy-core/src/grpc_client.rs#L1101)已覆盖该能力。[工作台](../apps/desktop/src/features/compose/components/GrpcComposeWorkspace.tsx#L176)默认填写 `{}`，[启动条件](../apps/desktop/src/features/compose/components/GrpcComposeWorkspace.tsx#L220)又要求非空，并在[调用时](../apps/desktop/src/features/compose/components/GrpcComposeWorkspace.tsx#L244)传入首条消息。发送空对象会实际产生一条消息，影响需要等待服务端先发数据的双向流。

**建议**　仅对 `clientStreaming` 方法允许省略首条消息，保留显式发送 `{}` 的能力。检查两种操作分别产生零条和一条请求消息，普通一元调用和服务端流仍要求请求体。

### F3　会话列表尚未覆盖 PRD 中的排序、单条置顶和标记操作

[PRD §9.2](PRD.md#L279)列出排序、置顶和标记。沿[列表容器](../apps/desktop/src/features/sessions/session-containers.helpers.ts#L10)、[筛选状态](../apps/desktop/src/features/sessions/use-session-filters.ts#L81)、[分组逻辑](../apps/desktop/src/features/sessions/session-explorer.helpers.ts#L650)、[会话菜单](../apps/desktop/src/features/sessions/components/SessionContextMenu.tsx#L124)、原生菜单和文案检查，未找到用户切换排序或独立置顶、标记某一条会话的完整入口。已有 Host 聚焦、对比基准和测试时间线各有单独用途。

**建议**　先确认这些操作是否仍属当前版本范围。若保留，用同一个 Host 下的两条请求验收，确保只置顶或标记目标记录，切换排序后选中项和详情保持对应。此项属于需求覆盖差异，未据此判定已发布功能发生回退。

## 性能问题

### P1　完成事件每次都复制全部历史键，清空会话后仍保留

[桌面外壳](../apps/desktop/src/components/layout/AppShell.tsx#L60)通过[会话事件](../apps/desktop/src/features/sessions/use-session-events.ts#L61)订阅[完成通知](../apps/desktop/src/hooks/protobuf/use-session-completion.ts#L30)。[后端提交成功后](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L1418)也会为普通 HTTP 发送通知。[完成状态表](../apps/desktop/src/hooks/protobuf/session-completion.store.ts#L26)收到新键时通过对象展开复制整张表。[删除、清空](../apps/desktop/src/features/sessions/use-session-events.ts#L181)和[淘汰处理](../apps/desktop/src/features/sessions/use-session-events.ts#L305)都没有同步移除这些键。

若连续收到 N 个不同 ID，累计复制旧键约 `N × (N − 1) / 2` 次，常驻键数为 O(N)。即使桌面缓存只保留最近 15,000 条，完成状态表仍随应用本次运行期间的累计记录数增长。

**建议**　按批更新、按需订阅，随会话删除和淘汰清理索引。恢复列表时仅重建仍需要的状态，兼顾晚到事件。建议用 20,000 个不同 ID 后清空列表，对比状态表大小、更新次数和主线程耗时。

### P2　每批入库都在锁内克隆两次会话缓存，即使没有淘汰记录

[批处理持有生命周期锁](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L813)期间先获取[完整缓存快照](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L920)，随后为[当前 ID 集合](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L972)再取一次完整摘要。底层[缓存](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L10)在互斥锁内[克隆整个 Vec](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L57)，[按 ID 更新](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L77)还会线性查找。若缓存前后均为 15,000 条，一批只更新一条记录也要克隆约 30,000 份摘要。

**建议**　由缓存更新直接返回被淘汰的摘要，只对实际淘汰项检查同批重新插入，保留失败回滚所需的信息。对比 1,000 和 15,000 条存量、每批 1 和 50 条时的分配量与锁持有时间，分别覆盖有无淘汰。

### P3　HAR 分批读取后仍在内存拼出完整文件，再整份跨进程传输

[导出循环](../apps/desktop/src/features/sessions/session-export.helpers.ts#L691)把序列化片段逐一放进 `chunks`，结束时[拼接为一个字符串](../apps/desktop/src/features/sessions/session-export.helpers.ts#L815)，经[下载函数](../apps/desktop/src/lib/download.ts#L15)一次传给[文件命令](../apps/desktop/src-tauri/src/commands/files.rs#L220)。分批能限制同时加载的详情数，但无法限制已序列化内容的总量。10 条各含 20 MiB 无需转义的 ASCII 正文，仅正文就约 200 MiB，尚未计入 HAR 结构、拼接和 IPC 的开销。这是样本体积推算，实际峰值取决于运行时分配和释放时机。

**建议**　分块写入临时文件，成功后再生成目标文件，失败和取消时释放临时资源。与 F1 一起验证 1 条和 10 条大正文的进程内存峰值、取消延迟、文件完整性及残留文件。

### P4　大响应每写一块都要持有全局锁检查全部临时文件

[响应写入](../crates/proxy-core/src/upstream.rs#L1544)按块申请磁盘配额。[申请路径](../crates/proxy-core/src/upstream.rs#L1823)持有[进程级互斥锁](../crates/proxy-core/src/upstream.rs#L1768)，在锁内[逐个调用路径存在性检查](../crates/proxy-core/src/upstream.rs#L1723)。若账本稳定保留 N 个路径，M 次追加会产生约 `M × N` 次同步文件系统检查。磁盘慢时，多个响应会互相等待。

**建议**　正常路径增量记账，在文件释放时扣减。将残留检查移到锁外，按间隔或接近配额上限时触发，提交结果前复核账本。对比并发响应数增加时的文件检查次数、写入等待时间和配额准确性。与 06 的跨进程清理问题分别验证。

## 待验证风险

以下三项单列，不计入前面的缺陷和性能问题。R1、R2 需要特定的并发顺序，R3 取决于 05 修复后的实际负载。

### R1　HTTP/1.1 新建连接可能被其他请求先拿到，随后被创建者关闭

[建连成功分支](../crates/proxy-core/src/upstream_pool.rs#L538)先把连接加入池中并通知等待者，之后才为创建请求 A 申请使用权。在多线程调度下，若 B 在此期间[先从池中拿到连接](../crates/proxy-core/src/upstream_pool.rs#L419)，A 的 [try_acquire](../crates/proxy-core/src/upstream_pool.rs#L99)可能因为 HTTP/1.1 连接正忙返回空。A 随即[移除连接并终止驱动](../crates/proxy-core/src/upstream_pool.rs#L812)，既可能导致 A 报错，也可能中断 B。

**验证方法**　在发布连接与 A 获取使用权之间设置同步点，让 B 先持有连接再恢复 A。观察两次请求结果和驱动状态。若成立，先为 A 保留使用权再对外发布，区分正忙与失效。

### R2　gRPC 调用启动期间切换界面，取消可能早于后端注册

[离开工作台](../apps/desktop/src/pages/compose/index.tsx#L354)时，[清理逻辑](../apps/desktop/src/features/compose/use-grpc-client-call.ts#L58)按当前 ID 发送一次取消。后端先[读取和解析描述符](../apps/desktop/src-tauri/src/commands/grpc_client.rs#L79)，再[注册调用](../crates/proxy-core/src/grpc_client.rs#L371)。如果取消先执行，[找不到 ID 会返回 false](../crates/proxy-core/src/grpc_client.rs#L492)，而启动完成后前端没有再次检查组件是否已经卸载。此时可能出现工作台已关闭、直连 RPC 仍启动的情况。

**验证方法**　在本地合成服务前延迟注册，切换协议后再放行，检查是否发出请求、注册表是否留下条目。若成立，让启动阶段也可被取消，并在异步启动返回时核对调用是否仍属于当前页面。

### R3　恢复 gRPC 消息显示后，长流可能频繁重绘和格式化历史消息

[事件合并](../apps/desktop/src/features/compose/grpc-client-call.ts#L32)逐条去重、排序并保留最多 1,024 条事件。[工作台](../apps/desktop/src/features/compose/components/GrpcComposeWorkspace.tsx#L688)遍历历史卡片，[消息展示](../apps/desktop/src/features/compose/components/GrpcComposeWorkspace.tsx#L53)会格式化 JSON。事件条数上限不能约束累计字节数。因 05 目前会拦截消息事件，无法据此断言现版本已出现相应卡顿。

**验证方法**　修复 05 后，在固定内存预算内逐步增加合成流的消息条数和单条大小，记录滚动、输入和渲染耗时及保留字节数。按结果决定是否增加总字节预算、虚拟列表和已格式化内容缓存。

## 建议修复顺序与验证范围

1. **先防止数据丢失和联网中断**。将 01、02、10 放在同一组验证删除顺序和失败恢复。03、04 用隔离的代理配置和本地目标验证切换，06 需要两个独立进程。07 与 13 共用 HAR 往返样本。
2. **恢复 gRPC 调用闭环**。先用跨语言样例固定 05 的事件格式，再检查 12、F2、R2。最后测 R3，避免消息被拒收时得到误导性的低负载结果。
3. **按增长方式测量性能**。P1 比较累计会话数，P2 比较当前缓存大小，P3 比较导出总字节数，P4 比较同时落盘的文件数。每轮只改变一个变量。

以下为日后补齐相应断言后可选的验证命令，**本次均未执行**。现有单测不能单独证明跨进程、跨语言或并发场景已通过。桌面 Rust 目标需按[构建指南](BUILD_RUN_PACKAGE_GUIDE.md)准备环境。

| 范围 | 建议命令 |
| --- | --- |
| 会话缓存、HAR 和事件消费 | `pnpm --filter @aiproxy/desktop test src/features/sessions/session-cache.helpers.test.ts src/features/sessions/session-export.helpers.test.ts src/services/events/index.test.ts` |
| gRPC 共享类型 | `pnpm --filter @aiproxy/shared-types test src/grpc-client.test.ts` |
| 桌面会话生命周期 | `cargo test -p aiproxy-desktop --bin AIProxy bootstrap` |
| 代理、连接池和 gRPC | `cargo test -p aiproxy-proxy-core` |
| 事务与时间查询 | `cargo test -p aiproxy-db` |
