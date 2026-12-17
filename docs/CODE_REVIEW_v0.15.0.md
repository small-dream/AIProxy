# AIProxy 全面代码 Review 报告（v0.15.0）

> 审查日期：2026-12-17
> 审查基线：`HEAD cb40cb9`（v0.15.0，工作区干净）
> 审查方式：只读静态审查。按代理核心、数据与 MCP、前端状态、前端交互、Tauri 壳与工程治理五个域并行取证，关键结论再逐条核对源码；未修改源码，未运行构建、测试或桌面程序。
> 审查范围：当前项目整体架构、代码质量、状态与并发安全、跨层契约、测试与交付治理
> 发现总数：**6 项高影响 / 14 项中影响 / 5 项低影响**（共 25 项已确认问题），另列 7 项待核实风险

---

## 目录

- [一、执行摘要](#一执行摘要)
- [二、审查范围与项目画像](#二审查范围与项目画像)
- [三、架构与代码质量总评](#三架构与代码质量总评)
- [四、问题总览](#四问题总览)
- [五、已确认问题](#五已确认问题)
  - [5.1 高影响问题](#51-高影响问题)
  - [5.2 中影响问题](#52-中影响问题)
  - [5.3 其他已确认问题](#53-其他已确认问题)
- [六、待核实风险](#六待核实风险)
- [七、改进详细方案](#七改进详细方案)
- [八、覆盖与限制](#八覆盖与限制)

---

## 一、执行摘要

AIProxy 当前不是一个需要推倒重写的项目。它的模块拆分、ADR、防御性检查、测试数量和近期修复记录，明显高于一般桌面工具项目；多数关键路径能看到“为什么这样写”的注释和对应测试。整体判断是：**架构意图与局部工艺较强，风险集中在系统级不变量、资源预算、上下文传播和交付门禁**。

下一阶段不建议立即启动 `proxy-core` 大重构或前端全量重写。应先止血，再收敛结构。最优先的五件事是：

1. **修系统代理状态机**：启用、停止、退出恢复之间仍有竞态和失败路径泄漏，可能让整机代理指向死端口，或删除/覆盖用户原有代理配置。
2. **给 relay 与捕获链路补资源边界**：CONNECT/WS 的写入不能被空闲超时打断；捕获队列只按条数限额，却装的是完整解码 Body，队列满还会反压正常转发。
3. **把捕获上限和转发上限拆开**：所有 HTTP 响应先完整缓冲再回传，SSE/流式响应不可用；大于 20 MiB 的上传则直接得到 413，行为不对称。
4. **修删除与错误语义**：“删除其它会话/缓存淘汰”在 DB 删除失败时仍删正文、仍向 UI 报告成功；DB 查询错误还会被当成 `SESSION_NOT_FOUND`。
5. **让工作区上下文贯穿前端**：Rules/Throttling 大量写死 `default`，而 Agent 可以让非 `default` 工作区成为活动抓包工作区。

同时需要把工程质量门禁补上：桌面壳目前只在 Ubuntu 上编译测试，release tag 不跑质量门禁，没有 E2E，运行时契约校验只覆盖一部分命令，文档也出现了可机械核对的漂移。

**建议路线**：

| 阶段 | 时间 | 目标 | 关键产出 |
|---|---|---|---|
| 阶段 0 | 0–2 周 | 止血 | 系统代理状态机、relay/捕获背压、删除一致性、工作区上下文、关键前端缓存与可用性修复 |
| 阶段 1 | 2–6 周 | 结构收敛 | 流式响应与端到端字节预算、Tauri 壳瘦身、前端边界、运行时契约、平台 CI 与 E2E |
| 阶段 2 | 1 个季度 | 平台化与持续治理 | 三端系统集成测试、存储/迁移治理、可观测性与性能基线、文档与死代码清理 |

---

## 二、审查范围与项目画像

### 2.1 已执行的只读检查

| 检查 | 结果 |
|---|---|
| 工作区状态 | `git status --short` 为空；基线 `cb40cb9` |
| `node scripts/check-api-contract.mjs` | 通过：123 个已注册命令 / 145 个文档命令；17 个后端事件 / 17 个前端监听 |
| `node scripts/check-release-version.mjs` | 通过：五处版本均为 `0.15.0` |
| dependency-cruiser（`apps/desktop/.dependency-cruiser.cjs`） | 580 个模块、2307 条依赖；**0 error、50 warning**，全部为 `no-feature-to-feature` |

**未执行**：`cargo build/test/clippy`、`pnpm lint/typecheck/test/build`、桌面启动、真实系统代理与安装包验证。因此本报告属于源码级审查；文中“验证方法”均为建议，不代表已运行通过。

### 2.2 规模与测试画像

| 项目 | 静态统计 |
|---|---|
| Rust | 169 个 `.rs`，约 123,800 行（含测试） |
| 桌面前端 | 412 个 `.ts/.tsx`，约 97,200 行；其中 129 个测试文件约 21,600 行，非测试代码约 75,600 行 |
| 共享包 | 24 个文件，约 6,300 行 |
| 测试数量 | 1,216 个 Rust `#[test]`；桌面 129 个测试文件；shared-types 4 个测试文件 |
| IPC 面 | 123 个注册命令，其中 34 个同步命令、89 个异步命令；前端有 68 处 `invoke<unknown>` |
| 用户指南 | 中英文各 16 篇，slug 一一对应 |
| 最大文件 | `crates/proxy-core/src/tests.rs` 7,373 行、`apps/desktop/src-tauri/src/automation.rs` 7,211 行、`AgentAccessSection.tsx` 3,092 行、`RewriteRulesPanel.tsx` 2,293 行、`http_proxy.rs` 2,689 行 |

测试数量本身是优点，但分布并不均衡：`proxy-core` 有 417 个测试，其中 127 个集中在单体 `tests.rs`；真实监听 rig 缺少脚本、断点、响应弱网、MITM h1/h2 与 WS 注入的端到端组合。`capture-store` 0 个测试，`capture-cli` 仅 2 个解析单测，`system_proxy_recovery.rs` 无测试。

---

## 三、架构与代码质量总评

### 3.1 值得保留的设计

- **代理主链路拆分方向正确**：`server.rs` 负责监听与 CONNECT 分流，`http_proxy.rs` 按 Stage 拆函数；`connect.rs`、`upstream.rs`、`ws_upgrade.rs`、`upstream_pool.rs`、`timeouts.rs` 边界清楚。连接池有取消安全的配额 guard，超时集中声明。
- **数据面与 MCP 的权限边界基本成立**：MCP sidecar 默认只读 SQLite，写操作经 `agent-control` 强类型 IPC 交给桌面执行/审计；红色脱敏、审计、响应上限和授权校验已成体系。
- **桌面与独立抓包共享存储编排**：`capture-store` 抽出会话转换、Body 外置与 WebSocket 消息转换，方向正确。
- **崩溃恢复有明确设计**：系统代理 pending snapshot、启动恢复、panic 策略、互斥锁中毒处理均有 ADR 或专门模块，不是表面功能。
- **共享类型并非只靠 TypeScript 断言**：sessions、workspaces、rules、certificates、encrypted tunnels 已有运行时 parser/guard 和对应测试。
- **文档与帮助体系完整**：PRD、架构、页面蓝图、UI 规范、API 规范、ADR 与双语帮助齐全，i18n key 集和 slug 已有 parity 测试。

### 3.2 五个主要矛盾

1. **数据面和捕获旁路共享背压**：捕获通道满会阻塞转发，响应必须读完才能回给客户端。抓包是旁路能力，却可能改变业务结果或拖垮代理可用性。
2. **生命周期靠多把锁和标志位拼接**：系统代理、会话清空/upsert、工作区切换各自有多个协调点。局部修复不断追加条件，缺少统一状态机与并发不变量测试。
3. **共享上下文没有贯穿**：workspace 是产品核心概念，但 Rules/Throttling 直接写死 `default`；会话摘要在 Query 缓存与 Zustand 双写；query key 与常量多处复制。
4. **壳层变成第二个领域层，前端边界持续腐化**：`automation.rs` 7,211 行、`agent_control.rs` 2,656 行、`commands/agent_access.rs` 3,096 行；前端有 50 条跨 feature 边、24 对依赖、4 组双向环（sessions↔compose、sessions↔proxy-status、sessions↔breakpoints、rules↔throttling）。
5. **测试强在 helper 与单元层，弱在系统级与平台**：单测数量多，但真正的平台编译/测试门禁只有 Linux，也没有真实桌面 E2E、性能基线或覆盖率趋势。

### 3.3 质量判断

| 维度 | 判断 | 依据 |
|---|---|---|
| 分层意图 | 较好 | Rust 领域 crate 职责清楚；桌面/独立抓包共享存储；MCP 只读与控制 IPC 分离 |
| 状态机与生命周期 | **偏弱** | 系统代理并发、会话缓存、workspace 作用域均靠多个锁/标志位/补丁条件维持 |
| 可维护性 | 中偏低 | 50 条跨 feature 警告；7k/3k/2k 行文件；大量 `P1-15`、`H4`、`review low` 等无索引的修复编号注释 |
| 契约与运行时校验 | 中 | 已有 parser 质量不错，但 Agent Access/Automation 整组命令和多数事件缺少完整 guard；契约检查只核对名称 |
| 测试与交付 | 单测较强、系统/平台弱 | 大量 helper 测试；脚本/断点/MITM/SSE 缺真实链路；无 E2E；桌面壳只在 Ubuntu 测 |
| 文档一致性 | 中 | ADR/帮助齐全，但已出现超时、channel、HTTP 客户端与页面术语漂移 |

---

## 四、问题总览

> 级别定义：**高**＝可能导致整机/核心代理不可用、明显数据丢失或错误作用域；**中**＝特定条件下功能、一致性、性能或无障碍回归；**低**＝局部体验或维护性问题。`O-*` 为其他已确认问题（含 5 项中影响、5 项低影响）。

| 编号 | 级别 | 问题摘要 | 建议窗口 |
|---|---|---|---|
| P0-1 | 高 | 系统代理启用与停止没有共用同一串行化路径，可能把系统代理留在已停止端口 | 0–2 周 |
| P0-2 | 高 | CONNECT/WS relay 写路径不可被空闲超时打断，连接配额可能被永久占用 | 0–2 周 |
| P0-3 | 高 | 捕获通道只按条数限额；队列满会反压正常转发，大 Body 可导致 OOM | 0–2 周 |
| P0-4 | 高 | HTTP 响应先完整缓冲再回传，SSE 不可用；大响应 spool 无配额 | 2–6 周（先止血再做透传） |
| P0-5 | 高 | “删除其它/淘汰”在 DB 失败时仍删正文并返回成功，造成假成功与正文丢失 | 0–2 周 |
| P0-6 | 高 | 活动工作区未贯穿 Rules/Throttling，非 `default` 工作区读写错对象 | 0–2 周 |
| P1-1 | 中 | 系统代理回滚失败路径会删 KDE 用户配置或遗留 pending 快照覆盖后续设置 | 0–2 周 |
| P1-2 | 中 | 大于 20 MiB 的上传直接 413，响应侧却透传，行为不一致且未告知 | 2–4 周 |
| P1-3 | 中 | 34 个同步 Tauri 命令在 IPC 路径做 DB 读取/大文件写入 | 2–6 周 |
| P1-4 | 中 | 清空/删除/导入后派生缓存不一致：Insights 旧统计、在途列表复活、HAR 淘汰残留 | 0–2 周 |
| P1-5 | 中 | 会话树键盘导航不滚动、listbox ARIA 不成立、WS 筛选详情不一致、WS 行不可键盘选择 | 0–2 周 |
| P1-6 | 中 | WS 十六进制视图重复计算且全量渲染；MCP 读取与导出缺少统一的字节预算 | 2–6 周 |
| P1-7 | 中 | Repeat 无在途保护，且二进制正文会被丢弃或转坏 | 2–6 周 |
| P1-8 | 中 | 命令/事件契约运行时校验不完整，类型断言掩盖字段漂移 | 2–6 周 |
| P1-9 | 中 | 桌面壳只在 Ubuntu 编译测试；release tag 不跑质量门禁；无 E2E | 2–6 周 |

其余 `O-1` 至 `O-10` 见 [5.3 其他已确认问题](#53-其他已确认问题)。

---

## 五、已确认问题

### 5.1 高影响问题

#### P0-1 系统代理启用与停止没有共用同一串行化路径，可能把系统代理留在已停止端口

- **位置**：`apps/desktop/src-tauri/src/commands/proxy.rs:659-676`（`stop_proxy_impl`）、`:782-888`（`enable_system_proxy_impl`）、`apps/desktop/src-tauri/src/bootstrap/mod.rs:128-140`（锁与锁序说明）、`apps/desktop/src/components/layout/hooks/use-proxy-lifecycle.ts:269-275`
- **触发与证据**：`stop_proxy_impl` 只持有 `proxy_op_lock`，在 L676 读取 `system_proxy_enabled` 决定是否恢复系统代理；`enable_system_proxy_impl` 只持有 `system_proxy_op_lock`，直到系统代理已经写入操作系统、函数末尾 L888 才把标志置为 `true`。两处没有遵循 L139 声称的 `proxy_op_lock → system_proxy_op_lock` 锁序。菜单 Stop 在启用系统代理期间仍可触发，前端没有 `isSystemProxyBusy` 守卫。
- **实际行为**：启用系统代理的 `networksetup`/PowerShell/`gsettings` 操作尚在阻塞执行时，用户触发停止。停止读到 `system_proxy_enabled=false`，跳过恢复，关闭代理 listener；启用操作随后完成，把系统代理指向已关闭的端口并置 `system_proxy_enabled=true`。最终可能是 `running=false`、系统代理仍启用且没有恢复警告。
- **影响**：Windows/macOS 整机 HTTP(S) 断网，直到用户手动关闭系统代理、重试或退出应用。
- **最小修复**：让启用/停止/重启/退出恢复都走同一协调器，并严格按 `proxy_op_lock → system_proxy_op_lock` 取锁；或停止在持有 `system_proxy_op_lock` 后重新判定状态。为平台操作抽象可注入的 backend，用 barrier 延迟 `apply`，并发调用 enable/stop 断言“不存在 `running=false` 且系统代理仍启用”。
- **验证方法**：在 capture/apply 前注入延迟，并发调用 `enable_system_proxy` 与 `stop_proxy`；修复后断言停止会等待或关闭系统代理，且最终满足 `!running ⇒ 系统代理未启用`。

#### P0-2 CONNECT/WS relay 的写路径不可被空闲超时打断，连接配额可能被永久占用

- **位置**：`crates/proxy-core/src/connect.rs:498-559`、`:569-607`；`crates/proxy-core/src/ws.rs:365-428`
- **触发与证据**：两个 relay 都在 `tokio::select!` 分支的处理体里直接 `await` 写操作：

  ```rust
  // connect.rs:542
  write_chunk_counted(&mut upstream_write, &buf_client[..n]).await;
  ```

  `write_chunk_counted` 与 `write_ws_frame` 中的 `write`/`write_all` 都没有超时；relay 的空闲截止只在循环顶部或读事件完成后检查。写等待期间不会再 poll 其他方向的读 branch，也不会触发超时。
- **影响**：对端停止读取（手机切后台、慢客户端、卡死上游、TCP 窗口打满）时，写可以永久挂起；另一个方向的转发也停住，连接 permit 不释放。默认监听允许 1024 个并发连接，足够形成拒绝服务。WebSocket 大帧还可能双向互相阻塞。
- **最小修复**：最低限度用 `timeout_at` 包住写操作并让超时走 `TimeoutKind`；更稳妥的是每个方向独立 writer task 与有界队列，由 read loop 向队列 `reserve` 施加背压，再用能感知读写进度的空闲计时器统一终止连接。
- **验证方法**：合成 CONNECT/WS 对端发出大块数据后停止读，断言 relay 在空闲上限加缓冲时间内退出、连接槽归还；另测慢但持续读取的对端不会被误杀。

#### P0-3 捕获通道只按条数限额，入队内容是完整解码 Body；队列满会反压正常转发

- **位置**：`crates/proxy-core/src/server.rs:110-111`、`crates/proxy-core/src/http_proxy.rs:787`、`:1257`、`crates/proxy-core/src/http_io.rs:429`、`crates/proxy-core/src/http_io/body_decode.rs:34`
- **触发与证据**：`session_sender` 是 `mpsc::channel(4096)`，只限制条数；`ProxySessionDetail` 在入队前调用 `build_body_reference`，会把 Body 解压成完整字节，单侧上限 20 MiB 原始体 / 64 MiB 解压体。pending detail 就包含请求体；最终 detail 包含请求体与响应体。`stage_send_pending_and_throttle` 在真正转发上游前 `send(...).await`；响应完成后先 `send_session(...).await` 再构建响应。收集器侧批量写库是异步且可能因 DB 变慢。
- **影响**：慢 DB、大 Body 或高压缩比响应下，队列可积压数 GB 到数十 GB，触发 OOM；或者 1024 个连接全部卡在捕获发送上，代理整体停止转发。捕获旁路本来不应改变数据面可用性，但当前不是这样。
- **最小修复**：为捕获队列引入**全局字节预算**（每条消息按实际 payload 大小 acquire），pending/WS 捕获使用 `try_send` 或短超时，超限丢弃并写结构化日志/计数；终态会话也要有等待上限。优先把解压/编码移出数据面，入队只保留轻量引用或截断后的必要数据。
- **验证方法**：阻塞收集器，注入 20 MiB 高压缩比响应，压 200 并发请求，记录 RSS、队列字节、正常请求延迟；修复后 RSS 有界，且 pending 捕获丢弃不影响转发成功。

#### P0-4 所有 HTTP 响应先完整读完再回传，SSE/流式响应不可用；大响应 spool 无总配额

- **位置**：`crates/proxy-core/src/upstream.rs:836-839`、`:943-1004`、`:1020-1152`、`:1135-1152`
- **触发与证据**：`build_upstream_response_from_hyper` 在返回前调用 `read_hyper_response_body_with_limit(..., true)`。超过 20 MiB 后把剩余全部字节写入 `%TEMP%/aiproxy-response-spool`，之后才由 `http_proxy.rs` 用 `ReaderStream` 回给客户端。spool 文件没有总大小/数量配额，也没有启动清理；只有进程正常结束时的 Drop/清理。路线图 `M2-2` 已明确把 SSE 实时转发列为 P0，因此这是**已知但尚未解决的架构限制**，不是新发现的偶然 bug。
- **影响**：SSE、长轮询、LLM 流式响应要等整个响应结束才能收到第一个事件，首字节延迟等于完整响应时长；gRPC trailers 被丢弃。恶意/无限上游可把系统盘写满。大于 20 MiB 的响应还会跳过响应 Body 改写/脚本，只有一条日志，没有 per-rule skip trace。
- **最小修复**：在读取响应头后选择 `ResponseMode`：`BufferForMutation`（确有响应 Body 改写/脚本/断点需要时）或 `PassThroughTee`（边转发边捕获前 N 字节，转发 trailers）；SSE 默认走透传。spool 增加全局字节配额、0600 权限、启动清理与 TTL；超限时给会话写 `skipped` trace。
- **验证方法**：合成 SSE 每 200 ms 发一个事件共 5 个，断言客户端逐事件到达而非最后一次性到达；gRPC 响应检查 trailers 转发；测试 2 GiB 响应被配额拒绝而非写满临时目录。

#### P0-5 “删除其它/淘汰会话”的后备路径忽略 DB 失败并先删正文；UI 会误报成功

- **位置**：`apps/desktop/src-tauri/src/bootstrap/mod.rs:648-665`、`:902-916`；`apps/desktop/src-tauri/src/bootstrap/repository.rs:410-435`、`:1179-1209`；`apps/desktop/src/pages/sessions/index.tsx:684-700`
- **触发与证据**：`delete_sessions_except`（Sessions 页“清除其它会话”调用）先清 cache、发 `sessions-removed`，再调用 best-effort 的 `delete_sessions_and_bodies_async`，最后无条件 `Ok(())`。`delete_sessions_impl` 对 DB 删除失败只打日志，随后仍无条件 `remove_bodies`。15,000 条缓存淘汰路径同样使用该 best-effort 删除；同文件的显式 ID 删除 `delete_sessions_and_bodies_result` 则是严格模式，说明正确做法已经在仓库里。
- **影响**：SQLite 锁等待/IO 错误或锁中毒时，DB 行仍在、正文文件已删除、缓存和 UI 已隐藏；用户看到“成功”，MCP/数据库仍能看到幽灵会话，重新打开会话会得到正文缺失。对“移除其他会话”还可能出现完全不提示失败的情况。
- **最小修复**：统一“DB 成功 → 更新缓存/发事件 → 删除正文”的顺序；DB 失败时不得动正文并应回滚/不更新 UI。`delete_sessions_except` 改为调用严格结果接口，正文清理失败沿用现有 `BODY_DELETE_FAILED` + `sessionsDeleted` 语义。缓存淘汰在 DB 失败时记录可重试任务，而不是假装已持久删除。
- **验证方法**：用第二连接持有写锁或注入 DB 失败，执行移除/淘汰，断言 DB 行、正文与缓存都保持可恢复的一致状态；DB 成功后断言三者都删除，UI 只显示真实结果。

#### P0-6 活动工作区没有贯穿 Rules/Throttling；非 default 工作区会读写错对象

- **位置**：`apps/desktop/src/features/rules/use-rule-center.ts:29-35`、`:76-81`、`:96-102`；`apps/desktop/src/features/rules/components/DnsMappingsPanel.tsx:73`；`apps/desktop/src/features/throttling/use-throttle-profiles.ts:33-38`、`:79-84`；`apps/desktop/src/features/throttling/use-throttle-editor.ts:34`、`:65`；`apps/desktop/src/features/workspace-manager/use-workspaces.ts:36-45`
- **触发与证据**：`start_capture(workspace_id)` / `configure_workspace` 可以让非 `default` 工作区成为 active（`apps/desktop/src-tauri/src/agent_control.rs:1626-1650`），`proxyStatus.activeWorkspaceId` 也会更新。但 `useRewriteRules`、`useMapRules`、`useScriptRules()`、DNS 面板、`useThrottleProfiles`、`useThrottleRules`、`setActiveThrottleProfile` 及新建 Profile/Rule 工厂全部默认/写死 `default`。`useCreateWorkspace`、`useLoadWorkspace` 在前端没有调用方，虽然 PRD 要求顶栏支持预设切换（`docs/PRD.md:240`）。
- **影响**：Agent 在 `ws-2` 上启动抓包后，用户在 Rules/Throttling 页面修改的是 `default` 的规则与弱网配置，新建规则也落到 `default`；而 session 过滤按 active workspace 查 throttled ids，表现为“规则配置了但不生效”。当前没有 UI 切换入口，所以不影响纯桌面默认路径，但一旦走 Agent 控制或多预设 UI 就立即错位。
- **最小修复**：把 `activeWorkspaceId` 作为显式上下文贯穿 query key、命令入参、草稿工厂和切换后的缓存失效；优先修 Rules/Throttling/DNS/Script。如果本期不做多预设切换，应临时禁用/标注非 default 工作区支持，避免留下半实现的 API 和行为。
- **验证方法**：通过 Agent 切换/启动 `ws-2` 抓包，在 UI 新建规则、Profile、启用弱网，查询数据库与运行时 tracing，断言 `workspace_id=ws-2` 且生效；切回 default 后列表和运行时均刷新。

### 5.2 中影响问题

#### P1-1 系统代理回滚还有两个会丢配置/覆盖设置的漏口

- **位置**：`apps/desktop/src-tauri/src/system_proxy/linux.rs:466-473`、`:497-539`、`:589-612`；`apps/desktop/src-tauri/src/commands/proxy.rs:782-845`；`apps/desktop/src-tauri/src/system_proxy_recovery.rs:127-183`
- **触发与证据**：
  1. KDE `kread_config` 把“键不存在”“命令启动失败”“非零退出”全部折叠为 `None`，`capture_kde_snapshot` 仍成功；恢复时 `None` 会执行 `kdelete_config`，把用户原有的 `ProxyType/httpProxy/httpsProxy/NoProxyFor` 键删除。GNOME 路径则会因读失败中止捕获。
  2. `enable_system_proxy_impl` 在 apply 失败时用 `?` 返回，之前持久化的 pending snapshot 文件没有清理；用户之后改了系统代理，下次启动 `restore_pending_snapshot_on_startup` 会用旧快照覆盖。
- **影响**：KDE 用户原有代理配置永久丢失；普通用户后续手动配置被旧恢复文件静默覆盖，问题很难定位。
- **最小修复**：`kread_config` 返回 `Result<Option<String>, String>`，命令失败即中止捕获；apply 失败且回滚成功后删除 pending 文件，或记录明确状态；启动恢复前校验 `captured_at`/平台/是否必须恢复；补充失败注入测试。
- **验证方法**：假 `kreadconfig6` 返回非零时断言捕获失败且不产生删除；注入 apply 失败后断言 pending 文件被清掉，用户随后修改的设置不被下次启动覆盖。

#### P1-2 大于 20 MiB 的上传直接 413，而响应侧却透传；行为不一致且未告知用户

- **位置**：`crates/proxy-core/src/http_proxy.rs:329-355`、`:1376-1398`；`crates/proxy-core/src/tests.rs:4170`
- **触发与证据**：请求体被 `http_body_util::Limited::new(body, MAX_CAPTURED_BODY_BYTES)` 限制在 20 MiB；超限走 `PayloadTooLarge` 并直接返回 413，不转发上游（测试固化了该行为）。响应侧超过 20 MiB 则 spool 后完整透传。
- **影响**：通过代理上传文件或大 JSON 时业务请求被代理改变为 413，用户帮助和 API 文档未明确说明；响应侧又能正常通过，排障时更困惑。
- **最小修复**：拆分“捕获上限”与“转发上限”：请求体边读边转发，同时只捕获前 20 MiB 并标 `truncated`；如果决定保留拒绝策略，至少应在 UI/帮助/API 规范中显式列出并在设置中可配置。
- **验证方法**：向 mock 上游 POST 21 MiB，断言上游收到完整字节，会话 Body 标 truncated 且状态正常；当前实现返回 413。

#### P1-3 34 个同步 Tauri 命令仍在 IPC 处理路径做 DB 读取/大文件写入，DB 锁争用时可冻结交互

- **位置**：`apps/desktop/src-tauri/src/commands/files.rs:220`、`:585`；`apps/desktop/src-tauri/src/commands/sessions.rs:195`、`:218`；`apps/desktop/src-tauri/src/commands/rules.rs:292`
- **触发与证据**：Tauri 2 默认同步命令以 Blocking 方式内联执行；项目只有 89 个异步命令，仍有 34 个同步命令。`save_text_file`/`save_media_file` 同步写磁盘，`get_session_detail` 冷缓存时会 DB 回源并读取详情，`list_rewrite_rules` 等 DB 列表命令也同步执行。同文件的 `get_session_detail_content` 已经用 `run_blocking_command` 下放，并说明“DB 读取 + base64 很重”，说明问题是层内不一致，而不是不知道风险。
- **影响**：批量写库/清空会话持有全局 SQLite `Mutex<Connection>` 时，同步命令会等锁；如果 IPC 由主线程处理会直接冻 UI，即使不在主线程也会占用 IPC 响应路径、拖慢所有命令。`save_text_file` 的 HAR/导出内容可以很大。
- **最小修复**：建立命令层约定：任何 DB/文件/子进程/CPU 重活一律 `async` + `run_blocking_command`；逐项迁移上述 34 个命令，只有纯内存 getter 保留同步。可在 CI 加静态检查，禁止新增同步 `#[tauri::command]` 内出现阻塞调用。
- **验证方法**：让另一连接持有写锁 5 秒，同时从 UI 触发 `get_session_detail` 与 `save_text_file`，断言心跳/其他 IPC 仍可响应；修复后应有阻塞池线程指标或可测的延迟上限。

#### P1-4 清空/删除/导入后的派生缓存不一致：Insights 旧统计、在途列表复活、HAR 淘汰残留

- **位置**：`apps/desktop/src/features/insights/use-insights-data.tsx:219-273`；`apps/desktop/src/features/proxy-status/use-proxy-status.ts:132-147`；`apps/desktop/src/features/sessions/use-session-events.ts:223`；`apps/desktop/src/features/sessions/use-session-import-export.ts:114-142`；`apps/desktop/src/pages/sessions/index.tsx:663-671`
- **触发与证据**：
  1. Insights：清空后 `activeSessionIds=[]`，`fallbackData.totalRequests=0`；查询 `enabled=false` 但 `placeholderData: keepPreviousData` 仍保留旧 `backendData`，最终 `(backendData ?? fallbackData)` 继续返回旧统计；清空/删除事件也没有失效 `["insights"]`。
  2. 列表：`useClearSessions` 与 `sessions-cleared` 只 `setQueryData([])`，没有 `cancelQueries(["sessions"])` 或 generation 过滤；清理前发出的 `list_sessions` 若晚返回，会重新写入旧列表，随后被页面 seed 回 Zustand。tombstone 只保护事件，不保护列表响应。
  3. HAR 导入：超过 100 条时 `upsertImportedSessions` 返回被淘汰 IDs，`use-session-import-export.ts:114-142` 只从 Query 缓存移除并 surface retained，未调用 `useSessionContainerStore.getState().removeSummaries(evictedIds)`；这些已无详情的会话会继续显示在树中。
- **影响**：用户清空后仍在 Insights 看到已删除流量；清空后列表可能“复活”已删会话，点击得到 `SESSION_NOT_FOUND`；导入超过 100 条后出现无法打开/导出的幽灵行。
- **最小修复**：清空/删除前 `cancelQueries(["sessions"])` 并引入 clear epoch，列表响应与 seed 只接受当前 epoch；无 active ids 时 Insights 强制空结果并 `removeQueries(["insights"])`；HAR 淘汰 IDs 同步移出容器 store 与选中状态。长期把“服务端快照”和“实时事件投影”收敛到一个真相源。
- **验证方法**：延迟 mock `list_sessions`，清空后再返回旧列表，断言列表保持空；清空后停留在 Insights，断言 `totalRequests===0`；分两次导入共 120 条，断言最早 20 条不在 store 与 DOM。

#### P1-5 会话浏览界面的键盘与筛选状态存在可用性缺口

- **位置**：`apps/desktop/src/features/sessions/components/SessionExplorerPane.tsx:248-297`、`:400-404`、`:882-1248`；`apps/desktop/src/features/sessions/components/SessionInspectorMessagesPane.tsx:286-303`、`:395-424`、`:531-544`、`:672-727`
- **触发与证据**：
  1. 虚拟化会话树 `navigateWithKeyboard` 用 rAF 后 `querySelector` + `scrollIntoView` 找目标行；当选中的下一行在虚拟窗口外、不在 DOM 时 element 为 null，又没有调用 `virtualizer.scrollToIndex`。超过视口+overscan 后按 ↑/↓/Home/End，选中在移动、列表不滚动。
  2. 容器声明 `role="listbox"`，但普通会话叶/分支并非 `role="option"`、无 `aria-selected`，也不支持 Enter/Space 激活；只有 Encrypted 行有 option 语义。
  3. WS Messages 的 `selected` 从 `messages` 而不是 `filtered` 查找；筛选无结果时只在 `messages.length===0` 显示空态，右侧仍展示被筛掉的消息。WS 行是普通 `Stack` + `onClick`，没有键盘选择或选中态。
- **影响**：键盘/读屏用户无法完整操作主会话列表和 WS 检视；筛选后详情与实际列表不一致，可能对不可见消息执行复制/重放。
- **最小修复**：用 `visibleRows` 索引驱动 `scrollToIndex`，统一与键盘导航项的顺序；把 tree/listbox 语义补完整（推荐 tree/treeitem，单一 tab stop、roving/active descendant）；`selected` 改从 `filtered` 取并在被过滤时清空，补筛选空态和“清除筛选”；WS 行使用可键盘激活的 `ButtonBase`/option 语义。
- **验证方法**：40+ 会话展开后连续 ArrowDown 到第 30 条，断言 `scrollToIndex` 被调用且目标行在视口；axe/RTL 断言 option/treeitem 和 `aria-selected`；选中 WS 消息后切换方向，断言详情清空并出现筛选空态。

#### P1-6 WS 大帧十六进制视图重复计算、全量渲染；导出/读取端也缺少统一字节预算

- **位置**：`apps/desktop/src/features/sessions/components/SessionInspectorMessagesPane.tsx:815-829`、`:1073-1108`；`crates/mcp-server/src/tools/websocket.rs:30-120`；`crates/mcp-server/src/tools/mod.rs:62-81`；`apps/desktop/src/features/sessions/session-export.helpers.ts:163-191`
- **触发与证据**：`formattedPayload` 与 `copyTarget` 分别执行一次 `formatJson`/`toHexString`；`HexCodeBlock` 对 `hex.split("\n")` 全量渲染，无窗口化。WS 帧上限 16 MiB、消息重组 20 MiB，大帧切 Hex 会产生数万行/十几万 span。MCP `get_messages` 一次可读取 100 条内联 `payload_text` 并逐条脱敏，`max_response_bytes` 只在完整构建 `data` 后检查；`get_session_fields` 也先加载后判预算。导出同时请求 raw/text/base64 并写回 QueryClient。
- **影响**：大 WS 消息、批量导出或多条大 Body 时可冻结 UI/占用数 GB 内存；MCP 读取可能在返回 `RESULT_TOO_LARGE` 前已经 OOM。
- **最小修复**：`copyTarget` 复用 `formattedPayload`，Hex 仅在需要时计算并采用窗口化/上限 + 导出；MCP WS/fields 在查询阶段设置单页字节预算与早停，超限返回截断/继续游标；大 WS payload 外置到 `BodyStore`；HAR 导出改为分批/流式写文件，每批释放 Query 缓存。
- **验证方法**：1 MiB WS 文本切 Hex 记录渲染行数/耗时与 `toHexString` 调用次数；构造 100 条 1–4 MiB 消息调用 MCP，断言内存/返回字节受限且有截断标记；导出 10 条 20 MiB 会话测峰值内存。

#### P1-7 Repeat/发送缺少在途保护，二进制正文会被丢弃或转坏

- **位置**：`apps/desktop/src/features/sessions/use-session-context-actions.ts:325-407`；`apps/desktop/src/features/sessions/session-export.helpers.ts:143-161`；`apps/desktop/src/features/sessions/use-session-repeat.ts:29-67`
- **触发与证据**：`handleRepeatDirect` 每次调用生成新 pending id，直接 `sendComposedRequest`；`useSessionRepeat` 未暴露 pending，Repeat 入口没有禁用状态，快速双击可产生两次真实非幂等请求。Repeat 只取 `requestBody.inlineText` 作为 body，却复制原 `requestHeaders`；base64-only 的二进制/文件上传会丢失 body（可能保留原 `Content-Length`/`Content-Type`）。`getBodyText` 对 base64 使用 `atob` 得到 Latin-1 字符串，Compose 回写时按 UTF-8 重新编码会损坏字节。
- **影响**：重复支付/提交等非幂等副作用被意外触发；二进制请求的 Repeat/Compose 结果与原始请求不一致。
- **最小修复**：按 session 维度维护 in-flight 锁并暴露 pending 给按钮；发送通道支持 `bodyBase64`/字节形式，二进制请求在 UI 明确标记并走原始字节；Compose 对非文本 Body 显示不可编辑状态而不是 `atob` 转字符串。
- **验证方法**：双击 Repeat 断言 `sendComposedRequest` 只调用一次；用合成 multipart/二进制响应执行 Repeat，对比上游收到的字节；加载 base64-only 请求到 Compose，断言字节未损坏。

#### P1-8 命令/事件契约运行时校验不完整，类型断言掩盖了真实边界

- **位置**：`apps/desktop/src/services/commands/agent-access.ts:233`、`:263`、`:332`、`:436-447`；`apps/desktop/src/services/commands/automation.ts:17-29`；`apps/desktop/src/services/events/index.ts:300-326`；`packages/shared-types/src/workspaces.ts:218-233`；`packages/shared-types/src/proxy.ts:37-132`；`apps/desktop/src-tauri/src/commands/sessions.rs:43-92`；`packages/shared-types/src/sessions.ts:107`
- **触发与证据**：`services/commands` 中仍有 68 处 `invoke<unknown>`，但有相当一部分直接 `return invoke<AgentAccessSettings>`、`invoke<AutomationChangeView>`，没有 parser；`onAgentGrantRequested/Changed` 仅检查 `payload.id` 是字符串就回调。`isWorkspace` 不校验 `http2Enabled`、`verifyUpstreamTls`、`tlsVerifyHosts`、`upstreamProxy` 等可选字段；`isProxyStatus` 不校验 `http2Enabled`，`parseProxyStatus` 直接透传。Rust 的 `SessionDetailPayload` 没有 `failure`，TS 的 `SessionDetail` 有该字段，UI 兜底读取 `detail?.failure ?? session.failure` 掩盖了漂移。`check-api-contract.mjs` 只验证名称存在，不验证字段、类型、缺省值或 parser。
- **影响**：字段改名、旧版本缺字段或非法载荷会以“已通过类型”的假象进入渲染，可能让 Settings 进 ErrorBoundary、规则保存出现静默错误，或让契约漂移长期不被发现。
- **最小修复**：至少为 Agent Access、Automation、Workspace/Proxy Status、WS 事件等边界补齐运行时 parser/guard；统一 `parse*` 入口并记录解析失败与跳过；为关键 DTO 建“Rust 序列化 fixture → TS parser”契约测试；把 `check-api-contract` 升级为 name + payload shape 的两级检查。可选引入 schema/codegen，但不要为了生成器重写全部类型。
- **验证方法**：每个 parser 覆盖正常/缺字段/非法类型/旧字段；向事件注入坏 payload，断言已就绪状态不被破坏且有告警；用 Rust 侧序列化输出构造 TS 契约回归，`SessionDetailPayload.failure` 这类漂移应自动失败。

#### P1-9 桌面壳只在 Ubuntu 上编译/测试，release tag 不跑质量门禁，E2E 缺失

- **位置**：`.github/workflows/ci.yml:40-133`、`:130`、`:133`、`:36`；`.github/workflows/release.yml:3-6`、`:45`；`docs/ARCHITECTURE.md:47`、`:1041`
- **触发与证据**：`verify` 只在 `ubuntu-latest` 跑 `cargo clippy --workspace` 与 `cargo test --workspace`；`headless` 矩阵在 Windows/macOS 只构建并测试 `aiproxy-capture`、`aiproxy-mcp`。`system_proxy/{windows,macos}.rs`、`tls-manager` 的平台分支、桌面壳 Windows 专属代码在 PR 阶段不会被编译；`release.yml` 由 `v*` tag 触发，只 bundle + headless 冒烟，不跑 lint/typecheck/单测/clippy。CI 的 push 分支也不含 tag。Playwright/E2E 仍只是规划（架构文档明示未配置）。
- **影响**：平台编译错误或回归往往到发版才暴露；Core 代理的脚本/断点/MITM/SSE 和 Tauri 壳、系统代理、更新器缺少端到端回归；一个坏 tag 可以直接进入发布流程。
- **最小修复**：增加 Windows/macOS 的 `desktop-check` 作业（至少 `cargo check --workspace --all-targets`，并跑 `aiproxy-desktop` / `tls-manager` 的平台测试；若需要 sidecar，先构建依赖）；让 tag 走完整 verify 或让 release 的 publish 依赖质量作业；补最小 E2E smoke（Sessions 打开、Compose 发送、Rules 保存、退出恢复提示）。
- **验证方法**：PR 引入仅 Windows 编译错误，CI 必须红；打测试 tag 验证必须先通过质量门禁；检查 release 产物前有 lint/test 结果。

### 5.3 其他已确认问题

| 编号 | 级别 | 问题与证据 | 建议 |
|---|---|---|---|
| O-1 | 中 | **MCP `readSessions`/`readBodies` 权限矩阵不一致**：`crates/mcp-server/src/tools/body.rs:189-196` 只对 `Both/FindKeys` 要求 `read_sessions`，`:244-265` 只在已解析分支复查；`get_session_fields`（`:816-859`）不检查 `read_sessions`；现有 v4 测试只覆盖两个 fields 模式。文档的工具体系把 `get_session_body/get_session_fields` 标成 `readBodies` 工具，行为与测试/文档之间存在歧义。 | 明确权限矩阵：若正文读取应依赖会话访问，则所有 body 读模式统一校验 `readSessions`；若能力独立，则去掉 fields 分支的额外限制并改文档/测试。补全 `part=response` 普通/raw/jsonPaths 与 `get_session_fields` 用例。 |
| O-2 | 中 | **TLS 信任探测将“命令失败”报成“未信任”**：`crates/tls-manager/src/trust.rs:225-274`、`:362-400`、`:504-614` 对 PowerShell/security/目录读失败返回 `false`，UI/诊断无法区分 `NotTrusted` 与 `Unknown`。 | 改为三态或 `Result<bool, TrustProbeError>`，诊断输出 `trustCheckFailed` 与原因；平台脚本禁止空 `catch {}`。 |
| O-3 | 中 | **Windows CA 私钥没有显式 owner-only ACL**：`crates/tls-manager/src/storage.rs:203-216`、`:237-256`、`:421-427` 非 Unix 分支显式 no-op，私钥依赖目录继承 ACL；headless `--data-dir` 可指向共享目录。Agent 令牌已有 `icacls` 收紧先例。 | Windows 写私钥后检查/收紧 ACL，失败 fail-closed；文档要求 headless 数据目录独占 ACL。 |
| O-4 | 中 | **DB 查询错误被当成“会话不存在”**：`apps/desktop/src-tauri/src/bootstrap/repository.rs:537-577`、`:579-617` 在 load 失败时记录日志并返回 `Ok(None)`，上层回 `SESSION_NOT_FOUND`；导出计入 skipped 而非 failed。与工程规范“列表/查询失败不得静默降级”不符。 | 仅无行返回 `None`，DB/解码/IO 错误映射为 `INTERNAL_ERROR`（保留 `DB_POISONED`）；导出统计区分 missing 与 failed。 |
| O-5 | 中 | **测试结构偏单测**：`crates/proxy-core/src/tests.rs` 7,373 行、127 个测试；真实监听 rig 的脚本为 `None`，脚本/断点/响应弱网/MITM h1/h2/WS 注入缺端到端；`capture-store` 0 测试、`capture-cli` 2 个解析测试、`system_proxy_recovery.rs` 无测试。 | 建通用 loopback 代理 + 真实 TCP/TLS mock 上游 harness；优先补脚本命中/超时/大 body、断点放行与超时、响应限速、MITM+h2、WS 非读对端和注入、headless 落库失败路径；`tests.rs` 按 stage 拆文件。 |
| O-6 | 低 | **发布包 Build Number 在浅克隆下恒为 1**：`apps/desktop/src-tauri/build.rs:25-45` 用 `git rev-list --count HEAD`，`.github/workflows/release.yml:45` checkout 未设置 `fetch-depth: 0`，也未传 `AIPROXY_BUILD_NUMBER`。 | bundle 作业 `fetch-depth: 0` 或由 tag/run number 注入，并在发布检查中核对产物。 |
| O-7 | 低 | **shared-types 可选字段 guard 不完整**：`packages/shared-types/src/workspaces.ts:218-233` 的 `isWorkspace` 漏校验多个可选字段；`isProxyStatus` 漏 `http2Enabled`；`parseUpstreamProxyProbeResult` 不校验可选 `error`。 | 复用已有 settings guard 补齐；对可选字段做“缺省/合法/非法”反例测试。 |
| O-8 | 低 | **剪贴板失败会假报成功**：`apps/desktop/src/features/sessions/components/SessionInspectorMessagesPane.tsx:320-328`、`SessionInspectorResponsePane.tsx:252-256`、`SessionInspectorShared.tsx:1217-1224` 等处 `await navigator.clipboard?.writeText` 无 try/catch，clipboard 缺失时可选链直接成功并弹“已复制”；同仓已有正确 helper 模式。 | 抽 `copyText` helper 统一处理存在性/拒绝/日志/成功失败提示，替换全部调用点。 |
| O-9 | 低 | **体验/文案小问题**：Compare 的 Configure AI Model 只跳 `/settings`（`apps/desktop/src/pages/compare/index.tsx:225-231`）；中文帮助目录叫“限速模拟”而页面叫“弱网”（`apps/desktop/src/i18n/messages/zh-CN.ts:2842`），`apps/desktop/user-guides/zh-CN/throttling.md:1` 标题重复为“弱网模拟弱网模拟使用指南”。 | Compare 跳 `/settings?section=ai`；统一术语并修 H1；docs 测试增加 TOC/页面标题一致性校验。 |
| O-10 | 低 | **文档与代码漂移**：架构写脚本超时 50ms、WS 注入 `unbounded_channel`、HTTP/HTTPS 走 reqwest，但实际为 500ms（`crates/rule-engine/src/types.rs:16-17`）、`channel(64)`（`crates/proxy-core/src/ws.rs:724`）、hyper TimingConnector（对照 `docs/ARCHITECTURE.md:247-248`、`:275`、`:292`）。 | 作为“Living Spec”维护：每次实现改动同步更新架构/API/帮助；对可机械核对的常量建文档测试。 |

---

## 六、待核实风险

以下问题有源码迹象，但需要实机、压测或产品定界，**不冒充已确认缺陷**。

1. **QuickJS 中断对原生调用的覆盖**：`crates/rule-engine/src/execute.rs:359` 设置 16 MB heap、500 ms 超时；若灾难性正则回溯、`JSON.parse/stringify` 或大对象操作不响应 interrupt，超时返回后 OS 线程可能继续持有 `SCRIPT_GATE` permit，64 次后使所有脚本 fail-open。需用恶意正则、5 MiB JSON 与线程/permit 观测验证。
2. **脚本 payload 阈值**：`crates/proxy-core/src/rules/script.rs:23-36` 的 `body_text_and_base64` 同时生成 text+base64，JS 侧 `__aiproxyClone`（`crates/rule-engine/src/js_bridge.rs:158-171`）再深拷贝，16 MB QuickJS 堆与 20 MiB 捕获上限严重不匹配；具体多大 Body 开始失败尚未实测。应优先改为“单表示 + 显式 payload 上限 + skipped trace”。
3. **Windows CSP 与 IPC origin**：当前 CSP 的 `connect-src` 没有 `http://ipc.localhost`（`apps/desktop/src-tauri/tauri.conf.json:26-27`）。需在 Windows release 产物 DevTools 确认是否每次 invoke 先被 CSP 拦截再由 postMessage 回退；若是，应补 `http://ipc.localhost` / `ipc:`。
4. **卸载/升级残留系统代理**：目前只看到 `RunEvent::Exit` 恢复与启动恢复；NSIS 卸载钩子、升级强杀、`deleteAppDataOnUninstall` 未确认。pending 文件位于 `app_data_dir`，DB/授权位于另一数据根，两处不受同一 DataDirOwner/清理策略保护；`write_atomic` 只有写+rename，没有 fsync/目录 fsync。
5. **WAL 只读与迁移中断**：MCP 只读连接在桌面崩溃残留 WAL/SHM、或 SHM 不可写时能否打开未验证；`run_migrations` 含多步 DDL，不是单事务，旧 schema 快照上中断后能否续完未验证。
6. **默认 `0.0.0.0` 开放正向代理的威胁模型**：这被文档承认为手机抓包所需，但任意同网段主机可使用，并能 CONNECT 到 `127.0.0.1`/内网元数据地址；目前没有 trusted network 提示、配对 token 或 loopback 默认模式。需要产品/安全明确“LAN 模式=信任局域网”的边界并写进帮助，或提供额外 token/绑定选项。
7. **性能结论均未实测**：15k 会话 × 10Hz 事件下 `SESSIONS_QUERY_KEY` 每批写新数组仍驱动 Sessions/SetupWizard/Compare 重渲染；20 MiB Body 的导出峰值、Hex/Diff 大 body 渲染耗时、DB 单连接锁竞争只有源码迹象，需用 Profiler/RSS/延迟指标确认。

---

## 七、改进详细方案

### 7.1 目标与原则

1. **先保证“代理不改变业务结果、不切断网络、不丢用户配置”**，再谈抽象和组件拆分。
2. **每个状态域只有一个真相源**：活动 workspace、会话实时投影、查询键、系统代理状态、运行时 payload 契约。
3. **资源上限必须按字节而不是只按条数**：捕获队列、WS 存储、MCP 页、导出、脚本 payload 使用同一套预算口径。
4. **失败路径必须显式**：DB 写失败不得删除正文；信任探测区分 Unknown；清理失败要有可重试记录与 UI 反馈。
5. **只做收敛式重构**：先把现有 50 条依赖和 6 个超大文件加白名单冻结，禁止新增，再按工作包逐块迁移；不能一边改行为一边全量重写。

### 7.2 阶段 0：0–2 周“止血”

建议 2 人，约 2–3 人周。每个工作包单独 PR，只做可回归的正确性修复。

| 工作包 | 具体动作 | 验收 |
|---|---|---|
| 0-A 系统代理状态机 | 统一 enable/disable/start/stop/exit 的锁与状态转换，禁止旁路锁；KDE 读失败返回 Err；apply 失败清理 pending；加可注入延时的平台 backend 测试 | 并发 enable/stop 后不存在“未运行但系统代理启用”；KDE 读失败不删键；失败 apply 后不覆盖用户后续设置 |
| 0-B Relay 与捕获背压 | relay 写入加超时/写任务；`session_sender` 增加按 payload 字节的 semaphore；pending/WS 捕获用 `try_send`；转发关键路径不再 await 捕获 | 非读对端在 idle+缓冲内退出并归还 permit；慢 DB + 200 并发大 Body 时 RSS 有界、转发延迟不线性恶化 |
| 0-C 删除与错误语义 | `delete_sessions_except`/淘汰改严格 DB 结果；DB 失败不动 body，显式删除不先隐藏缓存；淘汰路径按回滚+重发 upsert 处理（边界见 §9.2）；DB 查询错误不再映射 `SESSION_NOT_FOUND` | DB 失败注入测试保持行/body/缓存一致；UI 只显示真实成败；导出计数区分 missing/failed |
| 0-D 工作区与前端缓存 | 先修 Rules/Throttling/DNS/Script 的 active workspace 传参和新建草稿；清空/删除前 cancelQueries + clear epoch；Insights 空集强制 0；HAR 淘汰同步移出容器 store | Agent 在工作区 ws-2 抓包时 UI 写/读 ws-2；清空后 Insights=0、列表不被旧响应复活、导入淘汰无幽灵行 |
| 0-E 快速可用性修复 | `scrollToIndex`、WS 过滤 selected 从 `filtered` 取、WS 行键盘语义、统一 `copyText`、Compare AI 深链 | 对应 RTL/键盘用例通过；40+ 会话键盘滚动到目标行；剪贴板拒绝有失败提示 |

> 如果时间只允许做一半：优先 **0-A → 0-B → 0-C → 0-D**。这四项直接关系“断网/数据丢失/代理不可用/配置写错工作区”。

### 7.3 阶段 1：2–6 周“结构与契约”

建议 2–3 人，约 8–12 人周。目标是把阶段 0 的补丁变成结构，把最危险路径纳入回归网。

| 工作包 | 具体动作 | 验收 |
|---|---|---|
| 1-A 流式与字节预算 | 在 `proxy-core` 引入响应策略（`BufferForMutation` / `PassThroughTee`）；SSE/大响应先转发、只捕获前 N 字节；请求超 20 MiB 边转发边截断捕获；spool 配额/0600/启动清理；WS/导出/MCP 页级字节预算 | SSE 逐事件到达；21 MiB 上传上游完整收到；2 GiB 响应被配额阻止；WS 100 条大消息读取内存有界；预算有统一指标 |
| 1-B 壳层瘦身与领域提取 | 先把 `automation.rs` 中的计划校验/资产/证据状态机/资源投影拆到独立 `aiproxy-automation` crate（或独立模块，仅保留 `AppState` 编排）；把系统代理锁/恢复收敛到 `SystemProxyCoordinator` + 平台 trait；34 个同步命令改 `async` + `run_blocking_command` | `automation.rs` 只做 Tauri/AppState 适配；并发/失败/恢复无需启动 Tauri 即可测试；命令层不再出现新的阻塞 DB/文件操作 |
| 1-C 前端边界收敛 | 把 session inspector 通用件下沉到 `src/widgets/session-inspector`，规则编辑器通用件下沉到 `src/widgets/rule-editor`；集中 `query-keys.ts`、`copyText`、workspace context；拆 `AgentAccessSection`（目标 <500 行入口）、`RewriteRulesPanel`、`SessionInspectorShared`、`SessionExplorerPane`、`pages/sessions` | dependency-cruiser 当前 50 条降到 0 或明确 allowlist 且新依赖为 error；新增文件 <800 行；功能与快照测试保持通过 |
| 1-D 运行时契约 | 为 Agent Access/Automation/Workspace/Proxy Status/WS 等补 parser；补 `SessionDetailPayload.failure` 漂移；Rust 序列化 fixture→TS parser 契约测试；扩展 `check-api-contract` 检查 payload 形状；补事件坏 payload 跳过与告警 | 68 处 `invoke<unknown>` 中每个高风险命令都有 parse 或明确豁免；坏载荷测试在 Settings/规则页不崩溃；字段增删能让契约测试失败 |
| 1-E 交付门禁 | Windows/macOS `desktop-check` 作业（check + 平台单测）；tag 复用 verify 或 publish 依赖 verify；Playwright/WebDriver 最小 E2E smoke；Vitest coverage 与 Rust `cargo-llvm-cov` 基线，按变更行设门槛；nightly/手动性能基线 | PR 上平台编译错误必红；坏 tag 不能直接进入发布；E2E 覆盖 Sessions/Compose/Rules/退出恢复；覆盖率趋势可见且不倒退 |
| 1-F 会话状态收敛 | 明确 Query 只做快照、Zustand 只做实时投影，或反过来；去掉每 100 ms 写 `SESSIONS_QUERY_KEY` 的双写；Compare 派生按 scope id memo；导出改流式/分批 | 20 批 upsert 只有目标选择器重渲染；Compare 预览不再每渲染 `buildAiPayload`；导出后 QueryCache 不驻留整批大 Body |

### 7.4 阶段 2：一个季度“平台化与持续治理”

建议约 4–6 人周加持续维护：

1. **系统平台可靠性**：系统代理/证书/更新器的端到端矩阵——三端真实代理恢复、崩溃/强杀后启动恢复、升级重启、卸载清理、多网卡与 KDE/GNOME 变化；证书信任改三态，Windows CA 私钥 owner-only ACL；审计日志跨进程轮转加锁。
2. **数据与存储治理**：`capture-store` 统一桌面/headless 持久化编排（spill→rows→upsert→失败补偿）；孤儿 Body 对账；WS 大 payload 外置；旧 schema 迁移矩阵、WAL 崩溃恢复、headless 写入失败端到端；明确保留/VACUUM 策略。
3. **可观测性与性能**：增加内部诊断计数（捕获丢弃条数/字节、队列深度、spool 字节、脚本 fail-open、DB 等待时间、SQLITE_BUSY）；把 10k/15k 会话、10Hz 事件、20 MiB Body/上传、SSE、非读对端纳入固定基准；设置“初始预算”再按实测校准。
4. **文档与死代码清理**：修架构漂移（50ms→500ms、unbounded→64、reqwest→hyper、PRD 预设切换）；把 `P1-15/H4/L6/review low` 类注释改成行为解释或 ADR 链接；删除未使用 hook/export，或完成 Proxy Preset UI；统一 shared-types 与 desktop 的 ESLint/版本治理。

### 7.5 建议的目标结构

| 现状 | 目标 |
|---|---|
| `apps/desktop/src-tauri/src/automation.rs` 7.2k 行，直接依赖 `AppState`、DB、proxy-core、Tauri Emitter | `crates/automation`：计划校验、资源构建、状态机、证据评估（纯/异步可测）；Tauri 侧只保留 `State` 适配、事件发送、权限接入 |
| `system_proxy/{linux,macos,windows}.rs` + `commands/proxy.rs` 零散持锁 | `SystemProxyCoordinator` 持有生命周期锁并定义状态转换；平台 backend 接口负责 capture/apply/restore；用 fake backend 做并发/失败注入测试 |
| `features/sessions` 被 Compose/Breakpoint/Compare 反向依赖 | `widgets/session-inspector` 与 `shared/query-keys`、`shared/clipboard`、`shared/workspace-context`；features 通过公共入口依赖，不 import 对方内部文件 |
| Query 缓存与 Zustand 双写会话摘要 | 一个实时真相源 + 一个只读快照源；事件批处理只更新选定的 store/selector |
| 手工 TS 类型 + Rust 序列化 + 文档 | 运行时 parser 覆盖关键 DTO；Rust fixture 驱动的契约测试；可选 schema/codegen，不强制全量重写 |

### 7.6 防复发门禁

- `dependency-cruiser`：基线冻结当前 50 条，新增跨 feature 边直接失败；每次重构只减不增。
- 文件/组件预算：新文件建议 ≤800 行；现有超限文件进 allowlist，只减不增。
- 新增同步 Tauri 命令只允许纯内存/极短操作；CI 静态扫描 `#[tauri::command]` + `pub fn` + 文件/DB/子进程调用。
- 任何新增捕获/导出/读取路径必须同时定义字节上限、截断语义、指标和失败模式。
- 每个 P0 修复必须新增一个能在故意回退对应改动时失败的回归测试；每个跨层修复至少覆盖生产方 → 消费方一条契约用例。
- 发布 tag 不得绕过质量作业；平台相关 PR 必须命中对应 OS 编译/测试。

### 7.7 建议的执行顺序

1. **第 1–2 周**：0-A（系统代理）、0-B（relay/捕获背压）、0-C（删除一致性）并行；0-D/0-E 由前端侧并行。结束时冻结 P0 修复，确认无新依赖。
2. **第 3–4 周**：1-A 的响应透传先落地（先支持“无 Body 修改器的纯捕获透传”），同时补 CI 平台编译门禁；1-D 开始补关键 parser。
3. **第 5–8 周**：1-B 抽自动化与系统代理协调器；1-C 第一轮前端拆分（先拆共享层、再拆巨组件）；1-E 接入 E2E 与覆盖率；1-F 去掉 Query/Zustand 双写。
4. **第 9–12 周**：收尾性能预算、平台真实集成测试、文档漂移与死代码清理，进入持续治理。

---

## 八、覆盖与限制

- **覆盖范围**：当前 `HEAD cb40cb9` 的整体架构、`crates/*`、Tauri 壳、React 前端状态与关键交互、数据/MCP/Agent 协议、CI 与工程规范。分五个域做了逐文件抽样与交叉核对，并对纳入本报告的关键结论重新读源码确认。
- **实际执行**：三组只读脚本（API 契约、版本一致性、dependency-cruiser）以及静态计数；另外核对本地安装的 Tauri 2.11.3 宏源码中同步命令默认 Blocking 的执行语义。
- **未执行**：没有运行 `cargo test`、Vitest、lint、typecheck、构建、打包或桌面程序，也没有做任何运行时复现。因此“高/中”判断是源码级已确认的行为路径，具体触发概率、性能数字和 UI 观感仍需按各条的验证方法在真实桌面环境确认。
- **未覆盖**：未逐行通读全部约 20 万行源码；代理核心的完整规则/上游代理握手细节、MCP 全部工具、自动化深层状态机、全部前端页面组件，以及 Windows/macOS/Linux 真实系统代理、证书、更新器行为均有未读部分。没有接入真实网络、真实系统代理、真实安装包或外部 MCP 客户端。
- **结论边界**：本报告不包含对未公开依赖的供应链审计、真实安全渗透测试或性能压测；`cargo audit` / `pnpm audit` 的实际执行结果也未在本次只读审查中得知。

**总评**：这套代码的“设计意图”和“局部工艺”值得保留，下一阶段真正决定质量的是把系统级不变量、字节预算、上下文传播和平台门禁补齐。如果只能做一个决定：**先修 P0-1 到 P0-5，并把每一个修复都变成可重复的并发/失败注入测试**；这会比再增加一批功能或再做一次大范围“整理”更有价值。

---

## 九、修复状态（2026-12-17 更新）

本文六项高影响问题已按阶段 0/1 的最小闭环修复；`docs/API_SPEC.md`、`docs/SYSTEM_PROXY.md` 与 `docs/ARCHITECTURE.md` §18 约束已同步。以下为代码与测试状态，**不改变** §5 的原始根因记录。

| 问题 | 状态 | 代码落点 | 回归测试 |
|---|---|---|---|
| P0-1 系统代理锁竞态 | 已修复（主路径） | `apps/desktop/src-tauri/src/commands/proxy.rs`：`enable_system_proxy_impl` 按 `proxy_op_lock → system_proxy_op_lock` 取锁并覆盖到置位；`stop_proxy_impl` 等待后重读标志 | `commands::proxy::tests::{enable_system_proxy_waits_for_proxy_op_lock, stop_proxy_waits_for_inflight_enable}` 及原有 stop/drain 测试通过 |
| P0-2 relay 写路径无界 | 已修复 | `crates/proxy-core/src/connect.rs`（`write_chunk_counted_bounded`、有界 `shutdown`）、`ws.rs`（progress-aware `write_ws_frame`、Close/关闭应答/半关闭/注入写） | connect 5 项、ws 40 项通过；新增非读对端、半关闭卡死、慢进展写入存活与 permit 释放用例 |
| P0-3 捕获队列无字节预算 | 已修复（session + WS） | 新增 `crates/proxy-core/src/capture_budget.rs`；`connection.rs` / `context` 传递预算；`server.rs` 共享 256 MiB 预算并包装 `CaptureReceiver`；`http_proxy.rs` / `ws_upgrade.rs` / `connect.rs` 改走预算化发送；`ws.rs` 接入 `CaptureSendMode::Ws` | 新增 5 项预算单测 + `server::tests::capture_budget_drops_overflow_without_stalling_forwarding` + 3 项 WS 预算测试通过；预算/队列满不阻塞转发、接收释放字节 |
| P0-4 响应全量缓冲 / spool 无配额 | 已修复（SSE 范围 + spool） | 新增 `crates/proxy-core/src/streaming.rs` / `streaming_tests.rs`；`upstream.rs` 增加 `ForwardedResponse`/`H1StreamLifetime`/spool 全局 1 GiB 配额、0600/0700、TTL 清理；`http_proxy.rs` 增加 SSE 分派与流式终态会话；`server.rs` 启动清理；`types.rs` 立即释放配额；独立后台泵在第二轮补充（见 §9.3） | `cargo test -p aiproxy-proxy-core` 450 passed；新增 13 项 streaming 测试（真实 loopback 逐事件到达、改写存在时缓冲、客户端断开/上游 idle、下游不 poll 时的独立超时与通道停滞、>20 MiB 前缀捕获、spool 配额/释放/TTL/分类、Unix 权限） |
| P0-5 删除失败仍删正文/假成功 | 已修复 | `bootstrap/repository.rs` strict 删除顺序；`bootstrap/mod.rs` 的 `delete_sessions_except`、淘汰回滚与事件顺序；`services/commands/sessions.ts`、`pages/sessions/index.tsx` 的部分成功 imports/store/query 清理 | `cargo test -p aiproxy-desktop bootstrap::` 41 passed；`cargo test -p aiproxy-desktop` 313 passed；`sessions.test.ts` 新增部分成功用例，桌面全量 134 文件/1073 用例通过 |
| P0-6 活动工作区未贯穿 | 已修复（Rules/Throttling 前端） | 新增 `src/hooks/use-active-workspace.ts`、`src/lib/workspace-query-keys.ts`；`use-rule-center.ts`、`use-throttle-profiles.ts`、`use-throttle-editor.ts` 及规则/弱网面板、导入导出、页面编辑器按 active workspace 查询/保存/新建/失效；`use-workspaces.ts` 与 Agent 事件失效全部 workspace-scoped 前缀 | `use-rule-center.test.tsx`、`use-throttle-profiles.test.tsx`、`use-throttle-editor.test.tsx`、`use-active-workspace.test.tsx` 等新增/扩展用例通过；前后端 typecheck 通过；dependency-cruiser 仍为 **50 warnings / 0 errors**（修复未新增跨 feature 边） |

### 9.1 第三轮验证记录

| 检查 | 结果 |
|---|---|
| `cargo test --workspace` | **exit 0**；desktop **363** passed、proxy-core **460** passed、其余 crate 全部通过（1 个既有 ignored） |
| `cargo clippy --workspace --all-targets -- -D warnings` | **exit 0**，无 warning |
| `cargo fmt --all -- --check` | **exit 0** |
| `pnpm --filter @aiproxy/desktop typecheck` | **exit 0** |
| `pnpm --filter @aiproxy/desktop lint` | **exit 0**；dependency-cruiser 保持 **50 warnings / 0 errors**（597 modules/2439 deps），另有 3 条既有 react-hooks warning |
| `pnpm --filter @aiproxy/desktop format:check` | **exit 0** |
| `pnpm --filter @aiproxy/desktop test` | 第三轮收尾后完整重跑：**142 test files / 1171 tests passed**；最后仅再改用户指南文本后，docs/i18n 定向 3 文件 36 tests 重跑通过 |
| `git diff --check` | 通过（无空白错误；仅提示两文件 CRLF 未来转 LF） |

### 9.2 本次修复的明确边界与后续项

- **P0-1/P1-1 残余**：退出清理已接入 `proxy_op_lock → system_proxy_op_lock`（两把锁各等 5 秒，超时记 error 后 best-effort），KDE 读取失败、apply 失败回滚后的 pending 清理、启动快照元数据校验均已落地（见 §9.4）。仍保留：退出时的平台 restore 命令本身是同步调用、无独立超时；pending 删除与 `invalidated` 标记写入同时失败的极端磁盘/权限故障仍可能留下旧快照（只告警/日志）；启动恢复不探测当前 OS 代理是否仍指向 AIProxy；时钟回拨超过 24 小时会拒绝快照并保留 warning。
- **P0-4 范围**：只对流式 `text/event-stream` 且无响应级改写/脚本/断点/弱网的响应启用透传；NDJSON、长轮询、gRPC、大文件下载等仍完整缓冲 + spool（>20 MiB 且命中响应改写仍跳过改写，既有语义）。gRPC trailers 仅在 SSE 流式路径转发；**>20 MiB 上传流式透传已在 §9.5 修复**（仅命中需完整请求体的 request 规则/response 脚本或 WS 升级时仍 413）。h2 上游 SSE 未做真实 MITM/h2 端到端（P1-2 新增了 TLS+h2 流式上传 loopback 测试）。SSE 独立泵超时与下游停滞已在 §9.3 修复，不再依赖 hyper poll；spool TTL 清理仍会把超过 6h 且慢客户端仍在读的旧文件 unlink（Unix 上已打开句柄可读完，但配额提前释放）。
- **P0-3 阈值与语义**：256 MiB 为单 server 默认字节预算；Tauri collector 每次可批量取出的已接收消息在消费前不再计入队列预算（上限受批次大小约束），需要在慢 DB + 大 Body 压测中校准；spool 配额为单进程常量（1 GiB），未暴露 UI/配置。预算/队列满时的 pending 悬空已在 §9.4 用“pending 准入预留下一次 terminal 字节+队列槽、terminal 无正文降级”修复；剩余边界为进程崩溃/强杀或 collector drain 超时 abort 留下的 pending-only DB 行、以及绕过 `send_session_capture` 直接写 raw session 通道会破坏槽位会计（当前无此路径）。
- **P0-5 边界**：正文清理失败不即时重试，孤儿 Body 由下一次 clear 或启动清理回收；淘汰路径在 DB 删除期间可能短暂从缓存移出仍持久化摘要，失败时恢复并重发 `session-upsert`，此后无新 upsert 时不会主动重试删除（缓存可能暂时超过 15k 上限）；旧同步 `delete_sessions_by_ids` 保留为无调用者的兼容 API。
- **P0-6 边界**：前端仍没有实际工作区切换 UI（`useLoadWorkspace` 仅保留 hook 与失效测试），非 default 工作区路径由 Agent 控制/后端 API 触发；Rust 的 rules delete/bulk/delete-throttle 仍按全局唯一 id 操作、不校验 workspace 归属（前端不向 IPC 传额外字段，workspace 仅用于本地 fallback）。跨工作区导入的 throttle profile 不再沿用源 id，规则依赖与预览打开时的工作区锁定见 §9.3。弱网 Hits/Drops/Delay 是进程级全局累计，不是工作区统计；使用单一全局缓存键并在页面标注，未实现按工作区拆分。Map/DNS/Script 批量删除已补 workspace-scoped 缓存失效；`deleteSessionsExcept` 部分成功会同步清理导入详情、容器 store 与 sessions 查询缓存。工作区切换会通过 key 重挂载编辑器并丢弃未保存草稿（缺少切换前确认，属已知交互风险）；`useActiveWorkspaceId` 在 proxyStatus 尚未就绪时回落 `default` 的冷启动窗口仍存在。
- **未改变（第四轮后）**：阶段 0 收尾（§9.4）与阶段 1 第一批（§9.5：P1-2/P1-3/P1-6/P1-7/P1-8/O-1/O-2/O-3/O-7）已交付；仍未处理平台 CI/E2E（P1-9）、统一 E2E harness/测试拆分（O-5）、浅克隆 Build Number（O-6）、剩余文档/死代码漂移（O-10）等；完整桌面/平台实机验证仍需按 §7 执行。

### 9.3 第二轮复核（2026-12-17）

复核提出的 4 项问题均先核实再修复；其中两项为上一轮修复引入的高影响遗漏：

| 复核项 | 核实与修复 | 回归覆盖 |
|---|---|---|
| 只导入限速规则时可能写入不存在的 profile 引用（高） | 属实。旧逻辑在勾选规则但未勾选档案时仍为档案生成新 id，规则却引用未保存的 id。新增 `planImportedThrottleImport`：目标已存在的档案保留 id；勾选导入档案时为缺失档案生成新 id 并同步重映射；未勾选档案时只有档案已存在于目标工作区的规则可导入，其余规则跳过并计失败；设档案保存失败时依赖它的规则同样跳过。 | `rules-import-export.helpers.test.ts` 新增 4 个 plan 用例；`RulesImportPreviewDialog.test.tsx` 新增只导入规则、缺失档案跳过、跨工作区重映射、档案保存失败跳过规则 4 个用例。 |
| 导入目标工作区取组件挂载时间（高） | 属实。父组件始终渲染对话框，`useState(activeWorkspaceId)` 冻结在页面挂载时。现父组件在预览打开时把 `{file, workspaceId}` 写入状态并条件渲染对话框，把目标工作区作为 `workspaceId` prop 传入；预览打开后 Agent 再切换工作区不会改变本次导入目标。 | 新增 `RulesImportExportButtons.test.tsx`：页面先挂载，切换 ws-2 后打开预览，再切 ws-3，断言规则保存到 ws-2。 |
| 限速运行统计按工作区缓存但数据是全局（中） | 属实。`ThrottleManager::runtime_stats()` 及 Tauri 命令无工作区维度。前端改为单一全局缓存键 `THROTTLE_STATS_QUERY_KEY`（不再拼 `workspaceId`、移出 workspace-scoped 失效集合）；弱网页新增中英文标注：命中/丢包/延迟为启动以来所有工作区的进程级累计值。 | `use-throttle-profiles.test.tsx` 断言切换工作区后只有一个全局统计查询缓存项；i18n 键完整性与页面/类型检查通过。 |
| SSE 空闲超时依赖下游 poll（中） | 属实（上一轮已知限制）。`StreamingBody` 改为由独立后台泵任务读取上游，经 16 帧有界通道供下游读取；泵任务同时持有 `H1StreamLifetime`、捕获与完成通知。空闲上限既覆盖上游静默，也覆盖下游通道已满导致的无进展；超时/断开立即释放上游连接或池租约并发送终态。下游停滞记录 `client_write_stalled`，上游静默记 `upstream_timeout`，客户端断开记 `client_closed`。 | 新增 `idle_timeout_fires_even_when_client_body_is_never_polled` 与 `stalled_downstream_channel_times_out_without_body_polling` 两项真实 loopback 测试；原有 SSE 逐事件、客户端断开、空闲超时、改写缓冲用例继续通过。 |

**用户指南同步**：新增中英文 [流式响应与工作区作用域](D:/AI/AIProxy/apps/desktop/user-guides/en/streaming-and-workspace-scope.md) / [zh-CN](D:/AI/AIProxy/apps/desktop/user-guides/zh-CN/streaming-and-workspace-scope.md)，说明适用 SSE 条件、响应级规则触发缓冲、20 MiB 捕获上限、流中断/空闲/下游停滞行为、活动工作区规则作用域、草稿丢弃、导入 profile 依赖规则与进程级统计口径；更新 `docs-manifest.ts`、中英文 `docsPage.entries`、以及中英文 `rewrite-rules.md`（修正“落到默认工作区”的过时说明并补充导入依赖）与 `throttling.md`（统计全局口径和导入限制）。架构与 API 规范同步到 [ARCHITECTURE.md §18](D:/AI/AIProxy/docs/ARCHITECTURE.md) 与 [API_SPEC.md §5.8](D:/AI/AIProxy/docs/API_SPEC.md)。

### 9.4 第三轮：阶段 0 收尾（2026-12-17）

按 §7.2 阶段 0 与 §9.2 后续项完成 6 组修复，并经过独立只读复核（task-21）：复核中提出的 3 项中影响（SessionExplorer 父行键盘不可达、列表 generation 与 TanStack 结构共享/淘汰冲突、WS 列表选中行卸载后失去 Tab 入口）及若干低项（O-4 行内 JSON 解码、`session-remove` 淘汰处理、clear pending 失败告警、退出锁无界等待、role=tree 非法子节点、用户指南两处失实说明）均在交付前修复；复核最终结论为 **无未解决高/中影响缺陷**。

| 工作项 | 修复结果 | 回归覆盖/验证 |
|---|---|---|
| P1-1 / 0-A 系统代理失败安全与退出协调 | 新增 `system_proxy/kde.rs`：`kreadconfig6 --default <sentinel>` 区分命令失败/非零退出（`Err`）、sentinel 键缺失（`None`）与空值（`Some("")`）；捕获任一键失败即中止，不 apply、不产生会删键的快照；恢复时仅缺失键执行 delete，四键全部尝试。`enable_system_proxy_impl` 以可注入 backend 编排：capture/persist 失败不 apply；apply 失败且回滚成功才清 pending；回滚失败重试 restore，仍失败保留 pending/内存快照/已启用标志并写 warning；disable/stop/exit 在 restore 成功但 pending 清除失败时携带/记录 `systemProxyRecoveryWarning`。退出清理按 `proxy_op_lock → system_proxy_op_lock`，两把锁各等 5 秒，超时记 error 后 best-effort。启动恢复先校验 schema/platform/`captured_at`（超前 >24h 拒绝）与 `invalidated` 标记，再解码/恢复，拒绝路径绝不调用平台 restore。 | `cargo test -p aiproxy-desktop` **363 passed**（系统代理 fake backend、Linux-only fake `kreadconfig6/kwriteconfig6` 脚本用例、apply/rollback/pending 清理失败注入、锁等待/超时、启动恢复校验与 invalidated 标记）；`cargo clippy --workspace --all-targets -- -D warnings` exit 0 |
| P1-4 / 0-C / 0-D 派生缓存一致性 | Insights 无 active session 时强制 `EMPTY_INSIGHTS_RESULT`，不沿用 `keepPreviousData`/旧 backendData；clear/delete/import 取消/移除 `["insights"]` 并推进 `["sessions"]` generation。clear/delete/import 同步 cancel 在途列表，响应带 generation 标记；`useSessions` 禁用 structuralSharing，并以当前 generation 最新接受快照内容兜底弱标记丢失；`session-remove`（仅 15k 缓存淘汰使用）不再推进 generation 或取消列表，改为注册 tombstone 过滤延迟列表/seed 中的淘汰行；stale 重试按 generation 记录，generation 再变或失败后可重试。HAR 导入超过全局 100 条时，淘汰 id 同步移出 query cache、detail cache、容器 store、选中状态与页面 seed；页面 import 前后清理派生缓存。 | 新增/更新 `use-insights-data.test.tsx`、`use-proxy-status.test.tsx`、`use-sessions.test.tsx`、`use-session-import-export.test.tsx`、`use-session-events.test.tsx`、`session-cache.helpers.test.ts`、`pages/sessions.test.tsx` 等：清空后 Insights=0、延迟旧列表不复活、淘汰不取消合法刷新、多次 generation 后 stale 重试成功、分批导入 120 条后最早 20 条不在 store/DOM/query；前端全量 **142 files / 1171 tests passed** |
| P1-5 / 0-E 键盘与可访问性 + O-8/O-9 | SessionExplorer 使用单一 Tab stop 的 `role="tree"` + `treeitem` + `aria-activedescendant`：`↑/↓/Home/End` 遍历全部可见行（host、branch、Encrypted 分组、会话叶、加密隧道），`Enter/Space` 切换展开或选择，`←/→` 折叠/展开或父/首子移动；全部由 `visibleRows` 驱动 `virtualizer.scrollToIndex`，移除 rAF querySelector/scrollIntoView；loading/空态/Alert 移出 tree role。WS Messages 的 selected 只从 filtered 解析，隐藏选中项时清空并展示筛选空态 + 清除筛选；WS 行可键盘激活，选中行卸载后由首个挂载 option 承担 Tab stop。新增共享 `lib/clipboard.ts`，所有文本复制（会话/Inspector/编辑菜单/Compose/设置/证书/Breakpoint/Insights/Encrypted 等）统一处理剪贴板缺失/拒绝/日志/反馈，图片 ClipboardItem 补失败反馈；Compare 配置 AI 深链到 `/settings?section=ai`；修正中文弱网 H1/目录术语。 | `SessionExplorerPane.test.tsx` 18 项（真实容器键盘路径、40+ 会话滚动、过滤顺序、ARIA/非 tree 节点）；`SessionInspectorMessagesPane.test.tsx`（筛选清空、空态/清除、键盘、虚拟窗口 unmount Tab 入口）；`lib/clipboard.test.ts` 及 10 余个页面/组件失败反馈测试；`docs-navigation.test.ts`、docs/i18n 测试；dependency-cruiser 保持 **50 warnings / 0 errors** |
| O-4 DB 查询/解码错误语义 | `load_session_detail_for_ipc` / `load_session_summary_for_ipc` 仅在真正无行时 `Ok(None)`；DB 查询/IO 返回 `INTERNAL_ERROR`，poison 保留 `DB_POISONED`。`AppState::read_session_detail` 传播错误且不写缓存；`detail_row_to_proxy` 改为 `Result`，对 headers/cookies/query、body refs、timing、trailers 的行内 JSON 做严格类型解码并指出字段；只有真正缺失时 `get_session_detail` / `get_session_detail_content` 返回 `SESSION_NOT_FOUND`。导出批量路径的 missing（`Ok(None)`）与 failed（`Err`）分类保持。 | `bootstrap::repository` IPC loader 的缺失/查询失败/解码失败/poison 测试；`commands::sessions` 的 command 错误码、真实 SQL 损坏行注入 10 类解码失败与合法行 round-trip 测试；`aiproxy-desktop` 363 passed |
| P0-3 残余：终态捕获悬空 | `CaptureBudget` 在 pending 准入时用 `try_take` 预留下一次 terminal 的字节额度（limit/8，8–64 KiB，默认 64 KiB）并预占两个 session 队列槽，按 session id 保存 reservation。已入队 pending 的 terminal 消费该预留：永不等待共享预算/队列，完整详情超预留时按固定顺序降级（先去正文，再去 trace/trailer/raw/headers，最后最小终态记录），始终保留 id、状态/失败标记，并补 `capture_terminal_unmarked` 兜底；无 pending 的 terminal 仍走最多 100 ms 的普通路径。streaming `completion_rx` 发送端消失时补发带 `stream_pump_ended` failure 的 terminal；取消 guard、WS/HTTP 各分支均审计。 | `capture_budget` 18 项：队列满/预算满/WS 压力/取消/超时/降级/预留回收/槽位守恒；`server` 端到端“饱和后 drain 无 pending-only”、取消客户端得到终态；`http_proxy` guard 取消测试；`cargo test -p aiproxy-proxy-core` **460 passed** |
| 测试稳定性 | `cleanup_response_spool_on_startup` 对 readdir 后文件被 TTL sweep/并发启动清理删除（metadata 或 remove 返回 NotFound）视为已清理，不再让并发启动的 SSE/spool 测试偶发失败。 | `cargo test --workspace` 最终 **exit 0**（desktop 363、proxy-core 460，其余 crate 通过，1 个既有 ignored） |

**文档同步**：更新 `docs/SYSTEM_PROXY.md`（kde.rs、KDE 三态/失败中止、apply 回滚与 pending 清理、退出锁 5s 有界、启动快照校验/invalidated、残余限制）、`docs/ARCHITECTURE.md §18`（pending terminal 预留不变量、系统代理失败安全、派生缓存 generation/tombstone、键盘语义、O-4 错误语义）、`docs/API_SPEC.md`（`get_session_detail(_content)` 错误码与 IPC loader 约定）；中英文用户指南同步 `sessions.md`（树键盘导航、清空后 Insights/迟到响应、HAR 100 条进程级上限与淘汰范围、复制失败反馈）、`websocket-inspector.md`（筛选空态/清除、键盘与虚拟窗口、复制反馈）、`session-compare.md`（AI 深链）、`insights.md`（空集强制零值）、`certificate-setup.md`（系统代理开启/恢复告警与 KDE 工具排障）。

**三轮后仍保留的边界（不冒充已修复）**：
- 本机为 Windows：未在真实 Linux/KDE/GNOME、macOS、Windows 系统代理环境执行平台命令；Linux-only fake 测试未在本机编译运行；未做真实 MITM/h2 SSE、桌面 E2E、打包或 256 MiB/15k 会话压力基准。
- P1-1：退出时平台 restore 命令本身无独立超时；pending 删除与 `invalidated` 标记双失败只告警/日志（退出时 warning 也只在即将销毁的内存状态）；启动恢复不探测当前 OS 代理是否仍指向 AIProxy；时钟回拨 >24h 拒绝恢复；退出锁超时后 best-effort 可能与超过 5s 的慢操作并发（有 error 日志）。
- P0-3：进程崩溃/强杀或 collector drain 超时 abort 仍可能留下 pending-only DB 行；重复 pending 同一 id 会丢弃旧 reservation（已 warn，正常路径不会出现）；Tauri collector 每批 50 条取出即释放预算、DB 写入前不计入；未做慢 DB/大 Body 压测校准。
- 缓存/可访问性：tombstone 过滤依赖 `useSessionEvents` 常驻挂载且沿用 5000 上限；关闭 structural sharing 使相等刷新产生新引用（多一次渲染）；`latestAcceptedSessionsSnapshot` 会强引用最近一次接受的整份会话数组直到下次成功快照/清理（低内存滞留）；`SessionExplorer` 的 ↑/↓ 现在按标准树遍历分组行（有意变化）；未做真实浏览器/读屏 E2E、未安装 axe；中文其他“限速”文案未全部统一为“弱网”；原生编辑菜单复制/剪切现在也会显示成功/失败 snackbar。
- O-4：严格 JSON 解码会使极老/外部写坏的会话行更早返回 `INTERNAL_ERROR`（有意）；`automation.rs` 轮询与 `agent_send.rs` 对详情读错误仍有吞错重试/超时路径（不会伪装 not found，但错误未立刻上抛）；`save_response_files` 的 failed/skipped 分类仅底层契约测试，未做文件对话框端到端失败注入。
- 仍未处理的报告条目：P1-2（>20 MiB 上传仍 413）、P1-3（同步 Tauri 命令）、P1-6（WS 大帧/MCP/导出字节预算）、P1-7（Repeat 防重入与二进制）、P1-8（运行时 parser 缺口）、P1-9（平台 CI/E2E）、O-1/O-2/O-3 等；见 §9.2 与 §5。

### 9.5 第四轮：阶段 1 第一批（2026-12-17）

按 §7.3 阶段 1 与上一轮建议完成 7 组修复，并经过独立只读复核（task-29）。复核确认了 10 余项中低风险边界；其中 h2 流式上传安全网、h1 body 完成后 head 超时放大、上游提前响应元数据、response-stage script 请求体 gate、gzip 正文重放的过期头、WS Hex 全量格式化/内存、timeout override 测试并行污染以及“契约 fixture 未与 Rust 序列化接线”均在交付前修复并复验。

| 工作项 | 修复结果 | 回归覆盖/验证 |
|---|---|---|
| **P1-2 大上传透传与截断捕获** | 新增 `request_stream.rs`：读取 body 前按规则快照 gate——请求阶段 rewrite/Map Local/request script/breakpoint/request throttle、任意 response 阶段 script 或 WS upgrade 走完整缓冲（超限仍 413 带原因）；其余走 `StreamTee`。CL>20 MiB 首字节即流式转发；chunked/未知长度预取至 20 MiB 后交接。只捕获前 20 MiB，`truncated` 在未完成/声明长度>已捕获时置真；完整上传 `sizeBytes` 为总大小，stalled/部分上传保留实际已读字节，仅“零字节且上游提前响应”回退 declared Content-Length（空捕获仍产出 truncated 空 body ref）。body 阶段 `ClientBodyRead`（停滞 408+前缀），body 完成后重新获得完整 `UpstreamRequest` 等待响应头；h1/h2 共用入口 send-meta 快照与两阶段超时，h2 不重试流式 body。 | `proxy-core` **484 passed**；新增 13+ 项测试：21 MiB CL/chunked 真实 loopback 完整到上游+20 MiB 捕获、慢客户端、408 停滞、上游提前响应 401、命中 request rewrite/response-stage script 的 413、h2 run 超时安全网（TLS ALPN h2 mock、408、保留前缀）、head timeout/早响应/body error 纯逻辑测试；所有 timeout override 测试统一 `WS_TIMEOUT_TEST_LOCK` |
| **P1-6a WS 大帧与导出预算** | WS 面板单次计算/复用，Hex 视图改为显示预算内按需格式化（前缀 512 KiB/32,768 行，不再生成/常驻完整 hex 字符串，行数由字节长度 O(1) 计算），DOM 继续虚拟窗口；Copy 点击时才生成完整 hex。HAR 导出改为按批惰性加载（每方向只取一种表示、不请求 raw、不写 QueryCache、序列化后释放引用），每 Body 20 MiB 输出预算在安全边界裁剪并写 HAR `comment`，输出紧凑 JSON。`getBodyText` 只读 inlineText；新增 `getBodyBase64` 不再 atob 损坏二进制。 | `session-ws-payload.helpers.test.ts`、`SessionInspectorMessagesPane.large-frame.test.tsx`（1 MiB→只格式化≤512 KiB，16 MiB→O(1) 行数/前缀编码，Copy 完整且 Hex 格式化 0 次进入）、导出 pipeline 批量/失败/截断/QueryCache 测试；前端全量 **158 files / 1331 tests passed** |
| **P1-6b / O-1 MCP 字节预算与权限矩阵** | `crates/db` 新增只读候选分页与 SQL 前缀读取辅助。`get_websocket_messages` 先取元数据/payload 字节长度，剩余预算内按 UTF-8 安全前缀读取脱敏，截断 item 带 `payloadTruncated*`/`payloadReturnedBytes`，`meta.truncatedReason="responseBudget"`、`nextCursor` 续页；`get_session_fields` 逐 session 懒加载、预算早停返回 `hasMore/nextSessionIndex`，字段限额 `omittedByResultLimit`；`get_session_body(part="both")` 两侧共享响应预算、单侧 jsonPaths 预算受 `maxResponseBytes-512` 且≤960 KiB。权限矩阵统一：所有 body/fields 读取要求 `readSessions`+`readBodies`，raw/base64 另需 `readRawBodies`；`get_websocket_messages` 仍只 `readWebSocket`。 | `aiproxy-mcp` **159 passed（1 ignored）**、`aiproxy-db` **138 passed**；新增 WS 6×1–4 MiB 预算分页/cursor/redaction/64B 极小预算、fields 20×60 KiB 早停续查、大 multi-path item、part=both 共享预算、坏 body 结构化错误、全权限矩阵用例（含 part=response 普通/raw/jsonPaths/findKeys 与 fields；get_messages 不受 readSessions 影响） |
| **P1-3 同步 Tauri 命令异步化** | 核实 123 个命令：14 个阻塞同步命令改为 `async fn` + `run_blocking_command`（文件写入/媒体、日志/updater proxy、菜单 locale、session detail/list/tunnels、规则列表 DB annotation、clear agent rules、3 个 grant 持久化+icacls）；20 个纯内存/极短 getter 保留（allowlist 逐项理由）。`compose.rs` 的 multipart 构建与 base64 解码也下放 blocking 池。新增行级静态门禁 `sync_command_audit_tests.rs` 与 `scripts/check-sync-commands.mjs`，共用 allowlist；CI verify 增加运行步骤。 | desktop **406 passed**；单线程 executor 下放/并发 blocking/panic 映射、真实 SQLite 全局锁争用（async 命令不阻塞心跳）、规则 DB 错误、文件写入/updater/menu/grant 行为测试；`node scripts/check-sync-commands.mjs` OK（123 命令=103 async+20 allowlist）；clippy `-D warnings` exit 0 |
| **P1-7 Repeat 防重入与二进制正文** | Repeat 按源 session 维护模块级 in-flight 锁并把 optimistic pending session 别名纳入锁；Inspector Repeat 按钮与右键菜单进行中禁用；成功/失败/取消/truncated 拒绝后 `finally` 释放。`ComposedRequestInput.bodyBase64` + Rust `body_base64`（仅非 multipart 生效）经 `send_direct_request_bytes` 原始字节发送，非法 base64 返回 `INVALID_INPUT`；Repeat 过滤 stale `Content-Length`/`Transfer-Encoding` 与过期 `Content-Encoding`/校验头，保留 Content-Type；base64-only Compose 只读显示并原样发送，不编辑/不 Latin-1。 | 前端 15+ 文件 149 tests：双击只发一次/失败重试/pending alias/不同 session 并行；gzip/br 文本与合成 multipart Repeat header 清洗；base64-only Compose 只读发送；Rust loopback 214 字节 multipart 逐字节一致且 Content-Length 重算、非法 base64 错误、multipart 失败经 blocking 池保持 `INVALID_INPUT`（`commands::compose::tests` 5 passed） |
| **P1-8 / O-7 运行时契约 + O-2/O-3 TLS 安全** | O-7：补齐 `isWorkspace`（http2Enabled、verifyUpstreamTls、tlsVerifyHosts、sslBlindHosts、upstreamProxy、sslProxying、端口范围）、`isProxyStatus` http2Enabled、`parseUpstreamProxyProbeResult.error`。P1-8：AgentAccess/Automation/Workspace/ProxyStatus/WS 消息与连接状态/证书状态与诊断/Agent grant 事件的运行时 guard 与 parser；坏/缺字段命令返回结构化错误，事件跳过+有界告警；18 个 Rust 真实 DTO parity fixtures + 2 个 TS-only fixture；`contract_parity_tests.rs` 对真实 Rust 序列化输出做深比较，SessionDetailPayload `failure` 漂移已修并纳入无/有 failure 两个 fixture。O-2：trust 探测改为三态（错误/非零/spawn 失败→Unknown），`TrustDiagnostic`、`CertificateStatus`/`SetupDiagnostic`/snapshot 透传 `trustCheckFailed/trustError`，Unknown 在证书页/SetupWizard/状态栏/诊断显示原因+重试而非“未信任/安装”，代理验证 Unknown reason=`CERTIFICATE_TRUST_CHECK_FAILED`，`agent_control` 提示不误导重装。O-3：Windows CA 私钥/目录生成、保存、加载显式 owner-only ACL（清旧显式 ACE+禁继承仅 owner），ACL 失败 fail-closed 清理本次产物并结构化报错；Unix 保持 0600/0700。 | `shared-types` **11 files / 253 tests passed**；desktop 全量 406；tls-manager **86 passed**；证书命令测试（含跑真实 Windows PowerShell 探测与真实 icacls 后 ACL 校验、旧 Everyone 清理、失败注入，Linux 假 FS/macOS 分类器测试）、前端证书页/SetupWizard/状态栏/Unknown 重试测试；`contract_parity` 13 passed、`build_session_detail_payload` 4 passed |
| **稳定性与门禁** | timeout override 并行测试统一加锁并修复 `timeouts` 单测竞态；h2 测试使用 127.0.0.1 与预热证书；新增 sync 命令 CI 步骤；修复本轮新增的 dependency-cruiser 跨 feature 边（certificate trust/request headers 移入 `src/lib/`），保持 50 warnings。 | proxy-core 全量连续两次 484 passed；desktop 406、mcp 159（1 ignored）、db 138、tls 86、shared-types 253；前端 158/1331；`pnpm typecheck/lint/format:check` 均 exit 0（50 dependency warnings/0 errors）；`cargo fmt --all`、`cargo clippy --workspace --all-targets -- -D warnings` exit 0；`check-api-contract`/`check-release-version`/`check-sync-commands`/`git diff --check` 通过 |

**文档同步（第四轮）**：`docs/API_SPEC.md` 更新大上传截断/早响应/stalled 语义、response-stage script 缓冲、Compose `bodyBase64`/Repeat 语义、MCP 权限矩阵与 WS/fields 预算字段/续页、证书 `trustCheckFailed/trustError` 与代理验证 `CERTIFICATE_TRUST_CHECK_FAILED`、响应/请求 `sizeBytes` 口径；`docs/ARCHITECTURE.md §18` 增加 P1-2/P1-3/P1-6/P1-7/P1-8/O-1/O-2/O-3 约束，并修正 O-10 的脚本超时 500ms、WS 注入容量 64、Compose hyper 直连等漂移；`docs/SYSTEM_PROXY.md` 前轮已同步。双语用户指南更新 `streaming-and-workspace-scope.md`（大上传 20 MiB 透传/gate/早响应/stalled）、`sessions.md`（上传与正文上限、HAR 导出预算/紧凑 JSON/comment、Repeat 在途与二进制/截断拒绝）、`compose.md`（二进制只读、Repeat 进行中/截断）、`websocket-inspector.md`（Hex 512 KiB 显示预算与 Copy 按需完整）、`certificate-setup.md`（信任 Unknown 处置、Windows 私钥 ACL 与数据目录）、`agent-access.md`（MCP 权限矩阵与响应预算/续页）。同步 `docs/MCP_AGENT_SKILL_ARCHITECTURE.md`、`docs/aiproxy-mcp-proposal.md`、`apps/desktop/src-tauri/resources/agent-skill/aiproxy/SKILL.md`、`docs/ENGINEERING_GUIDELINES.md`；CI 增加同步命令审计步骤。

**第四轮后仍保留的边界（不冒充已修复）**：
- **平台/实测**：本机仅 Windows；未在真实 Linux/macOS/Windows 系统代理/信任工具/CA ACL、真实云端 h2 上游、真实 HAR 工具/多平台打包或完整桌面 E2E 中执行；未做 16 MiB 帧/HAR/20 MiB 上传 RSS 或压力基准。
- **P1-2**：gate 保守——任何匹配的 response-stage script 或 header/query-only request rewrite/Map Local 也走完整缓冲并可能 413；chunked/未知长度 >20 MiB 不是首字节流式（预取 20 MiB）；chunked 交接瞬时约 2×前缀、每请求有界但无全局并发预算；早响应若客户端仍在大量写入，旧 RST 可能让客户端读不到响应（既有）；读过部分字节后早响应 `sizeBytes` 保留已读字节而非 declared；h2 的“body 完成后 head 超时”只有共用纯逻辑测试，无独立 h2 e2e；其他 timeout slot 的测试未统一加锁；未做 TLS MITM+h2 大上传端到端。
- **P1-6**：Hex 进入视图只格式化 512 KiB，但点击 Copy 仍同步生成完整 hex（16 MiB 约 2–3 s/约 80 MB 瞬态字符串），虚拟化后原生 Ctrl+A 只覆盖挂载行（Copy 完整）；HAR 最终仍把 chunks 聚合成一个字符串走单个 `save_text_file`（无后端 append/chunk 写 API），`EXPORT_BATCH_SIZE=5` 最坏批内大 Body 内存约 200–280 MiB 未做 RSS 实测；20 MiB 是输出裁剪预算而非 hydration 上限（导入 HAR 正文可达 64 MiB）；base64-only 请求的 Copy as cURL 省略 body、Save response 返回 false（批量保存不计 failedCount）；MCP WS 截断跳到下一条消息（同消息尾部只能取回脱敏前缀，无 BodyStore 分段读取）；fields 页最坏仍有单 Body 8 MiB 解析边界；`match_storage_bytes` 固定 64B margin 比实际单 match 固定开销小约 60B，紧预算可能多一次续页或假 `RESULT_TOO_LARGE`；DB 候选查询计算 `payload_bytes` 仍需对每行 payload 求长度（未用于 MCP 输出，性能待基准）；MCP 小预算/大字段极限只有合成单测。
- **P1-3**：静态门禁为行级启发式，`#[tauri::command]` 与其它属性同行或宏生成可能漏检；保留同步的 20 个命令靠 allowlist+人工复核；真实 `AppHandle` 的 reveal/menu/emit 与真实 Tauri IPC 心跳/UI 冻结未做端到端；macOS/Linux 平台路径未实机。
- **P1-7**：正文“已解码”是前提；若 `decode_body_bytes` 对未知编码回退保留原始 wire bytes，详情没有字段区分，Repeat/Compose 剥离 `Content-Encoding` 会与实际字节不一致（已列残余）；Compose 载入 `truncated=true` 的 base64-only 正文仍以只读前缀发送（Repeat 已拒绝）；只读二进制禁用 Copy cURL/Save to Collection；`bodyBase64` 经 JSON IPC 约 +33% 体积/内存，未做流式字节通道。
- **P1-8 / O-7 / O-2 / O-3**：18 个 parity 覆盖具名 typed DTO，Automation 嵌套 `experiment/verifications` 仍是 `Value`、部分事件由 `json!` 拼装（由 TS parser 侧校验）；`check-api-contract.mjs` 仍只校验名称（未升级为 shape 检查）；未点名的其它命令客户端仍有类型化 `invoke<T>`；严格 parser 会把未来新增枚举/缺字段视为契约错误（事件侧跳过并告警）；`agent_access` 的 `certificate_trusted` 残留布尔（仅影响管理按钮提示，无安装误导）；`SetupChecklistCard` 未内联 Unknown 原因/重试（按钮进入证书页可见）；Windows 旧安装加载时 ACL 收紧失败仅 warn 并继续使用旧 key（生成/保存路径已 fail-closed，加载未严格 fail-closed）；Linux 假 FS/macOS 分类器与 Windows 实机测试通过，但真实 macOS/Linux 信任工具未运行；`is_cert_trusted_on_platform` 兼容 shim 仍把 Unknown 折 false（生产调用已迁移）。
- **仍未处理的报告条目**：P1-9（Windows/macOS desktop-check、release tag 门禁、E2E/覆盖率）、O-5（统一 E2E harness/巨测试拆分）、O-6（浅克隆 Build Number）、O-10 剩余文档/死代码漂移；O-1 按“正文读取依赖会话访问”的矩阵落地并同步文档，`get_websocket_messages` 仍按原设计仅 `readWebSocket`。

### 9.6 第五轮：复核发现修复（2026-12-17）

对本仓库三个未推送提交的独立只读复核（六个风险域并行取证 + 全量测试复跑）确认 §9 全部修复真实生效、无高影响新问题；复核另确认 7 项中影响与若干低影响边界，本节记录其修复，不改变 §5 的原始根因记录。

| 问题 | 修复结果 | 回归覆盖 |
| --- | --- | --- |
| 〔中〕WS 预算截断使 JSON 结构化脱敏降级（截断点切在敏感值中间时无闭合引号、两条文本规则均失配） | `websocket.rs` 截断项统一置 `redactionDegraded=true`；新增 `truncated_redaction_cut_index` 词法扫描——前缀以未闭合字符串收尾时从该串开引号掩码，以裸词元（数字/true/false/null）收尾时从词元起点掩码，其余保持原文；掩码以 `[REDACTION_TAIL_MASKED]` 收尾并在 `build_ws_item` 内完成（fit 二分预算把标记与掩码一并计入，`TRUNCATION_RESERVE_BYTES` 提至 96）。`payloadReturnedBytes` 语义不变（视图覆盖的原始前缀字节）。 | `websocket_truncated_prefix_masks_secret_cut_mid_value_and_marks_degraded_redaction`（截断在敏感值中间不泄露 + 标记）；既有 large-payload 用例改断言可见文本 ≤ 返回字节并覆盖 fit 裁剪路径的降级标记 |
| 〔中〕跨进程 spool 启动清理在 Windows 可阻断代理启动 | `cleanup_response_spool_on_startup` 重构为可注入 remove 的 `cleanup_response_spool_with`：单文件删除失败（同机独立抓包进程持有句柄的 sharing violation 等）降级为跳过 + `response_spool_orphan_remove_skipped` warn，不再让 `start_proxy_server` 失败；目录枚举失败仍返回错误；Unix 上同因。 | `startup_cleanup_skips_undeletable_orphans_instead_of_failing`（注入拒绝删除）、`startup_cleanup_removes_orphans_when_removal_succeeds`（正常孤儿仍清理） |
| 〔中〕退出锁超时窗口可留下不可恢复的死端口系统代理 | 连 `proxy_op_lock` 都超时未取得时（in-flight enable 可能晚到 apply），恢复成功后保留 pending 快照并返回新增 `RestoredPendingRetained`；拿到 proxy 锁（enable 不可能在跑）时维持原“恢复后清 pending”语义。 | `shutdown_cleanup_retains_pending_snapshot_when_proxy_lock_times_out`（断言 clear_pending 未调用 + 新 outcome）；既有双锁超时用例期望更新为 Retained、单 system 锁超时用例保持 Restored |
| 〔中〕Agent 切工作区静默丢弃全部草稿（含与工作区无关的断点草稿） | 断点规则确认无工作区维度，`BreakpointRulesPanel` 移出 `key={activeWorkspaceId}` 重挂载范围；Rules/Throttling 页新增 `useWorkspaceSwitchNotice` 页面公告（i18n 双语 `common.notices.workspaceSwitched`），工作区切换不再静默。 | `pages/rules/index.test.tsx`：断点面板跨切换 mount 计数不变、公告出现且文案明确、workspace-scoped 面板仍按切换重挂载 |
| 〔中〕Copy 完整 hex 同步冻结主线程 2–3s 无反馈 | 新增 `formatHexDumpAsync`（4096 行/块、块间 `setTimeout(0)` 让出、输出与同步版逐字节一致、`formatHexBytes` 支持 offsetBase 保持绝对偏移）；Copy 按钮改为 async + `copyingPayload` 状态禁用，重入被守卫。 | helpers 等值/多字节边界/让出次数 3 用例；large-frame 双击守卫用例（进行中二次点击只格式化/写剪贴板一次） |
| 〔中〕`bodyBase64` 无上限、HAR 导入绕过捕获上限 | Compose：`decode_body_base64` 解码前按编码长度（扣除 `=` padding）预估，超 64 MiB 返回 `INVALID_INPUT`（对齐解压天花板，导入可达上限内全部可 Repeat）；HAR 导入：单条正文超 64 MiB 抛 `bodyTooLarge`（含条目号），双语 snackbar 提示。 | `decode_body_base64_rejects_payloads_over_the_budget_before_decoding`（边界/超限/INVALID_INPUT）；`session-import.helpers.test.ts` 超限拒绝 + 恰好预算两条 |
| 〔中〕base64-only Save/cURL 静默降级且双语指南缺口 | `handleSaveResponse` 返回 `SaveResponseOutcome`（saved/binaryBody/missingBody）：单条菜单按结果提示（二进制指向“保存响应文件”/HAR，空正文明确提示）；批量保存 skipped 单独计数（新 i18n `batchSaveResponsesDoneWithSkips`）；cURL 对 base64-only 请求体前置 `# binary request body omitted` 注释（命令仍合法）。 | hook 级 3 用例（分类正确、二进制/空正文不写文件、文本保存参数）；cURL base64 用例补注释断言 |
| 〔低〕捕获预算字节估算低估 | `resident_memory_bytes_estimate` 计入 `trailers`（经 `estimate_header_entries_memory`）、`timing_source` 与 map/rewrite/script/throttle trace 结构体的全部内部字符串容量。 | `resident_memory_bytes_estimate_counts_trailers_timing_and_trace_strings`（修复前 2511 vs 实际堆 8960，修复后覆盖） |
| 〔低〕预隧道小写入无界（P0-2 残余入口） | 新增 `TimeoutKind::PreTunnelWrite`（默认 30 s 总上限）；`write_plain_text_response` 与两处 CONNECT 200/MITM 200 应答统一走 `write_pre_tunnel_bytes`（写+flush 共享截止），超时按写失败处理并释放 permit。 | `pre_tunnel_response_writes_are_bounded_when_the_peer_stops_reading`（64 字节 duplex 阻塞写返回超时错误而非挂起） |
| 〔低〕`run_blocking_command` panic 映射丢失结构化错误码 | JoinError/panic 映射改为 `app_error(ERR_INTERNAL, ...)`，前端 `coerceAppError` 不再降级 UNKNOWN_ERROR_CODE。 | 既有 panic 用例改断言 JSON `code=INTERNAL_ERROR` 且消息保留命令名 |
| 〔低〕Windows/Unix 原子写失败遗留含密钥的 `.tmp` | `write_file_atomic` 的写失败/同步失败路径与 rename 失败分支同样清理 tmp（容忍 NotFound）；该路径无 FS mock 注入点，靠与相邻分支对称性保证。 | 无独立注入用例（属测试性限制，非行为不可证） |
| 〔低〕`CaptureSend` override 测试未持锁 + 新增 flaky 用例 | 4 个 `CaptureSend` override/依赖用例统一持 `WS_TIMEOUT_TEST_LOCK` 并显式 pin 30 ms，消除跨测试全局覆盖槽泄漏窗口（复核首跑曾在极端负载下观察到 1 次失败）。 | 复跑 proxy-core 全量 488 通过 |

**文档同步**：`docs/API_SPEC.md`（WS 截断项 `redactionDegraded` 与尾部掩码语义）、`docs/SYSTEM_PROXY.md`（退出锁超时按持锁区分的 pending 保留语义）、`docs/ARCHITECTURE.md §18`（8 条约束更新：spool 跳过语义、PreTunnelWrite、估算计字符串、退出 pending 保留、WS 截断脱敏、异步 Copy、64 MiB 双预算、工作区切换公告与断点豁免）、`SKILL.md` 与双语 `agent-access.md`（`redactionDegraded`）、双语 `streaming-and-workspace-scope.md`（公告 + 断点草稿保留）、双语 `sessions.md`（64 MB 导入预算、二进制保存/跳过提示、cURL 注释）、双语 `websocket-inspector.md`（Copy 分块不冻结）、双语 `compose.md`（`bodyBase64` 64 MB 预算）。

**测试环境备注（Windows）**：复核中发现本机以小写盘符 cwd（`d:\AI\AIProxy`）启动 vitest 时，**相对路径 `vi.mock` 注册与导入解析的模块 id 因盘符大小写不一致而失配**，导致注册了相对 mock 的测试文件整批“spy 0 次”失败；以大写 `D:\` cwd 或经 `@/` 别名注册 mock 则正常。这解释了此前全量并行运行中 16 个文件的偶发失败（其中包含基线未改文件），属测试基建对 Windows 路径大小写的脆弱性，非产品回归。本节将新触碰的两个测试文件的相对 mock 改为别名注册（`SessionInspectorMessagesPane.large-frame`、`use-session-context-actions`）；其余存量文件的同类转换建议作为后续工作项统一处理。

**第五轮后仍保留的边界**：未实机验证 Linux/macOS 平台行为与真实同机双进程并发（中-2 用注入测试锁定）；Windows 原子写失败清理无 FS mock 注入点；前端全量在 8 核满载下对计时敏感用例仍可能偶发（见上）；存量测试文件的相对 mock 转换、`use-proxy-lifecycle` 等未在本轮触碰。
