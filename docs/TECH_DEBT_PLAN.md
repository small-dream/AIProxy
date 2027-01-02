# 技术债治理计划与详细方案

| 项目 | 内容 |
| --- | --- |
| 状态 | **治理基线 v1.3（第三轮复审收口；WP-06 文档部分、WP-04B、WP-04A、WP-04C、WP-02A、WP-02B、WP-05A、WP-01A、WP-01B、WP-04D、MB-04、MB-05 已完成；WP-05B 设计与测试矩阵已冻结，生产实现未批准，其余按条件推进）** |
| 修订日期 | 2027-01-02 |
| 版本历史 | v1.0 初稿 → v1.1 第一轮修订 → v1.2 第二轮收口 → v1.3 第三轮小范围收口。2027-01-02 在 v1.3 下冻结 WP-05B 设计与测试矩阵。 |
| 代码基线 | v0.21.2，提交 `70f79ee4` |
| 适用范围 | Rust 领域库、桌面壳、桌面前端、独立抓包与 MCP sidecar、SQLite 与工程流程 |
| 配套文档 | [半年路线图](NEXT_6_MONTH_ROADMAP.md)、[工程规范](ENGINEERING_GUIDELINES.md)、[独立审查](AI_REVIEW.md)、[WP-05B 冻结基线](WP-05B_CONSISTENT_COMMIT_DESIGN.md) |
| 前置决定 | 各工作包按第 5 节条件推进。WP-05B 已采纳全部 36 项设计决定。生产实现须另行批准，Schema v2 迁移和生产启用分别评审，第一阶段不批准运行时版本文件 GC。 |

这是 2027-01-01 技术债检查的修订版计划。它先修正事实与数据安全边界，再给出按容量筛选的工作包、排期、验收和跟踪字段。除第 5 节明确记录已实施的分项外，本文件不代表工作已经开始或已经验收。

## 修订记录（v1.2 → v1.3）

依据 2027-01-01 技术总监第三次复审的“Approve with Conditions”，v1.3 只做收口，不新增工作包：

1. **WP-05B 补证据内容版本**：区分首次完成顺序 `completionSequence`、已提交内容版本与最新可见详情状态（已提交/失败写入内存），规定详情与 Protobuf 解码缓存的失效机制和重复终态成功/失败验收；不要求全局事件全序。
2. **WP-05B 明确生产启用门槛**：数据库事务与不可变正文文件可拆 PR 开发测试，但凡扩大现有事务回滚范围的生产写入路径，必须等不可变正文引用安全方案通过后才能启用；正文延期时数据库部分不得提前切换生产路径。
3. **WP-02A 补失败分支**：候选 Map Remote 目标构造失败时按请求大小保守处理（小请求保持原失败语义，21 MiB 回退缓冲/413），合法目标拨号失败不向原地址重发；补 gRPC 双向流回归。
4. **WP-04A 覆盖 HAR 导入**：统计口径包含仅存在于前端的 HAR 导入会话；纯抓包、纯 HAR、混合、HAR 淘汰、失败写入与 HAR 混合场景均等待超过防抖窗口验证，混合来源保持前端聚合权威。
5. **排期与依赖收口**：条件目标是后续必保强依赖时，未完成自动转为下一月优先前置并占用下一月容量；同步 M4 与共享求值并行表述；容量结论改为建议投入区间并需滚动复核。
6. **清理措辞与命令**：修正“v1.1 不做”为“本计划不做”、自然过期行号、请求阶段 Rewrite 范围、补 Pending→Terminal 成功矩阵行、提交前可见版本描述、指标基线与 WP-04A 后端/共享类型验证命令。

## 修订记录（v1.1 → v1.2）

依据 2027-01-01 技术总监第二次复审意见，v1.2 只做收口，不新增工作包：

1. **WP-02A 收窄为纯 Map Remote 修复**。任何请求阶段 Rewrite（含仅改 Header）继续走缓冲，不引入 Header Rewrite 流式能力；使用同一规则快照选出唯一胜出的 Map，先构造候选映射请求，对最终目标上的脚本、断点、弱网等需要完整正文的规则做判定，确认放行后才在流式路径应用一次映射。
2. **WP-05B 第一阶段不做运行时版本文件 GC**。不可变版本路径，旧版本保留到会话淘汰/删除/清空及启动/退出清理；不再依赖“内存 pinned + 宽限期”。补跨进程读者测试并测量版本文件增长。状态矩阵覆盖“已提交终态再次更新失败”；保存点只隔离可隔离的单条记录错误；完成声明改为“数据库与正文引用的一致提交”，捕获覆盖度另记。
3. **纠正 R16 与其他历史判断**。MCP 创建前会 `reconcile`/`refresh` 清理过期，过期 ID 占用不再是当前缺陷；仍存在的是 CLI 每 100 ms 重读解析完整规则文件。补过期后同 ID 重建的回归。R03/R04 是必须保持的回归基线，不是重新打开的债务。
4. **补齐断言语义矩阵**：桌面数字/字符串比较顺序与 `"0100"`/`"100.0"` 反例；路径匹配基数 `Missing / Single / Multiple / Unavailable` 及 `exists`/`equals` 的不同处理；桌面允许省略 `$` 前缀而 CLI 要求 `$` 前缀。
5. **R10 补失败写入场景**：终态写入失败时前端可见 500 摘要、SQLite 仍是 pending，后端统计不得在防抖后覆盖可见统计；统计依赖增加 `startedAt`。
6. **WP-05A 明确恢复路径与所有权**：复用 `system_proxy_recovery` 的 `app_data_dir` 快照路径与既有校验/删除/失效标记；只在取得实例与数据目录所有权后执行恢复，不依赖数据库但不是旁路恢复。
7. **逐月容量重排**：按 25%–30% 单人投入给出每月必保/条件目标；WP-05B 设计改为 3 月条件目标；修正 WP-05C 依赖、WP-06 估算口径，补充反向文档检查豁免。
8. 不新增工作包；Headless 自然过期、已有终态重复通知语义、捕获覆盖度等按“现状/边界”写明，不在本轮改变。

## 修订记录（v1.0 → v1.1，摘要）

v1.1 已按第一轮审查移除 WP-05D“跨启动会话保留策略”、重写 WP-01 兼容性策略、将 R09 拆为 WP-02A/02B、修正 SQLite 与正文文件生命周期的区别、明确 0→1 与 1→N 迁移语义、补充容量与 R14–R19 归属，并降低结构类工作优先级。逐条细节以 v1.1 评审记录与版本历史为准。

## 1. 目标、非目标与约束

### 1.1 目标

1. 先修复可观察的缺陷和证据可信度问题（R09、R10、R11、R12 相关部分），再建设共享能力（断言求值、迁移版本），最后处理抽象统一与文件规模。
2. M4 断言开发前冻结兼容性矩阵及 `StrictTyped` 策略；共享求值核心可与 M4 并行开发，正式交付前必须完成集成与一致性验收。在第一个新增 schema 之前完成版本化迁移底座。
3. 用明确的负责人、目标节点、估算、依赖、验收证据和复核日期管理债务；未完成或未纳入本周期的工作有明确去向。
4. 不牺牲已有数据生命周期与隐私承诺来换取“统一治理”。

### 1.2 非目标

- 不重写 `proxy-core`、前端或数据库层，不把 `automation.rs` 整体迁到新 crate。
- 不改变桌面临时抓包生命周期：单次运行上限 15,000 条、启动和退出清空、超限淘汰删库并回收正文的契约保持。
- 不在本计划内实现跨启动会话保留策略；撤销或改写既有自动清理必须另立产品与架构评审。
- 不扩大 Agent Access 权限，不放开路线图中 P2 的 Script/DNS/Throttle/Breakpoint 自动化写入，不新增协议能力。
- 不把“强制所有入口使用相同历史语义”作为共享代码的前提；新语义只用于新格式（M4）并按版本声明。
- 不承诺在 2027-05-31 前完成本文件列出的全部工作包；未纳入容量承诺的项明确延期。
- 不做全量性能工程，不根据静态估算承诺加速倍数。

### 1.3 约束

- **行为与证据优先**：先写能失败的回归测试，再改结构；任何代理行为、证据结果或持久化变化都单独列出并评审。
- **兼容策略显式**：共享机制按入口传入策略；未知或未验证的历史差异不在本轮强行统一。
- **数据生命周期安全**：不改变既有的临时会话清空/淘汰契约；数据库事务不自动等于文件事务，必须先完成文件生命周期设计。
- **失败显式**：证据不可用不得当作不存在；未知规则动作不得静默跳过；迁移或恢复失败必须留下结构化日志和明确错误。
- **容量闭合**：每月主目标与可用容量挂钩，容量不足时按已批准的优先级停止新增主目标，不默认加班补足。
- **不阻塞路线图**：M1/M2 P0 优先；只把 M4/M5 的前置项和直接证据缺陷排进近期。

## 2. 事实基线、数据生命周期与历史遗留归属

### 2.1 当前判断

技术债以“规模与多入口一致性”为主，不是代码失管。既有护栏包括约 1,800 个 Rust 测试属性、174 个桌面前端测试文件、1 个带说明的 Rust `#[ignore]`、CI 的 `cargo audit`、`pnpm audit --prod`、clippy `-D warnings`、契约与同步命令检查，以及持续使用的 ADR 与独立审查。

两份既有审查仍有未完成项：

- [v0.21.1 审查](CODE_REVIEW_v0.21.1.md#L5) 的 R01–R08 已修复，R09–R19 未验收；R12 的批量提交问题仍可在当前代码复核。
- [v0.15.0 审查](CODE_REVIEW_v0.15.0.md#L335-L346) 的 1-B/1-C/1-E/1-F 只有部分完成；本计划不再把它们整体当作本周期承诺，只保留与当前缺陷/前置条件直接相关的部分。
- 前端 `ErrorBoundary` 的结构化日志 TODO 已以 MB-05 完成（提交 `5de85a81`，见 3.1 节记录）；Rust 与前端源码均无 TODO/FIXME。v1.0 的“仓库没有此类标记”不准确，现已在 2.3、3.1 节登记并关闭。

### 2.2 桌面临时抓包生命周期（既有契约，保持不变）

以下事实由源码与契约核对，不再作为“缺少自动清理”的债务处理：

| 行为 | 证据 |
| --- | --- |
| 单次运行摘要上限 `15,000`，超限优先淘汰最久且未聚焦主机的会话 | [cache.rs:10](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L10)、[cache.rs:161–185](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L161-L185) |
| 淘汰时删除数据库记录与正文文件；删除提交失败会恢复缓存并在后续重试 | [bootstrap/mod.rs:1030–1055](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L1030-L1055)、[API 规范:1321–1326](API_SPEC.md#L1321-L1326) |
| 启动时清空会话存储 | [bootstrap/mod.rs:322–326](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L322-L326) |
| 退出时再次清空会话存储 | [main.rs:548–551](../apps/desktop/src-tauri/src/main.rs#L548-L551) |
| 用户可见说明与约定 | [会话帮助:131–133](../apps/desktop/user-guides/zh-CN/sessions.md#L131-L133)、[路线图 M3-1](NEXT_6_MONTH_ROADMAP.md#L75) |

因此，本计划**不做**跨启动临时会话保留。不同类型数据按以下方式治理：

| 数据类型 | 治理方式 | 归属 |
| --- | --- | --- |
| 桌面临时抓包 | 保持 15,000 条/运行、启动与退出清空、淘汰即清理正文 | 既有产品契约，不在本计划修改 |
| M4 用户主动保存的案例 | 独立持久化脱敏快照，不依赖临时会话长期存在（[路线图 M4-1](NEXT_6_MONTH_ROADMAP.md#L92)） | M4 案例设计，本计划只要求不把临时会话当长期证据 |
| Headless 运行数据 | 独立数据目录/运行，单独治理；不与桌面会话策略混用 | 独立抓包与 M5，不在本计划 |
| 自动化验证证据 | 明确证据快照、引用与失效语义；不能因为保留文件而改变既有临时会话清理 | 自动化与 M4/M5 设计，与本计划 WP-05B 的原子性区分 |

> 若未来要做“跨启动保留会话”，必须另立产品与架构评审，明确隐私承诺、磁盘生命周期、与 M3-1/M4-1 的关系，再决定是否改动现有自动清理。该议题从本计划移出（见第 11 节）。

### 2.3 R09–R19 与其他遗留项的归属

| 项 | 当前判定 | 归属 | 本周期处置 |
| --- | --- | --- | --- |
| R09 | 实际缺陷：纯 Map Remote 命中仍使 >20 MiB 上传被 413 | WP-02A | **P0 已完成（WP-02A，提交 `dce5dccc`）**（v1.0 误称已有通过用例，已纠正） |
| R10 | 实际缺陷：同一 ID 终态变化可能不更新 Insights；终态写入失败后可见摘要与 SQLite 会分叉；HAR 导入只在前端 | WP-04A | **P0 已完成（WP-04A，提交 `9cb2718f`）** |
| R11 | 实际缺陷：详情查询无限重试；前端错误码不足以区分临时/确定性错误 | WP-04B（限次）+ WP-04C（分类与手动重试） | 限次 **P0 已完成（WP-04B，提交 `21d93da4`）**；分类与手动重试 **已完成（WP-04C，提交 `72424b7a`）** |
| R12 | 桌面满批事务数与完成记录、规则记录分开提交。已提交终态再次更新失败时可见详情与旧证据分叉 | WP-05B | **P0。设计和 69 项测试矩阵已冻结，缺陷仍未修复、未验收** |
| R13 | 实际缺陷：压缩正文按传输大小决定落盘 | WP-05C | P1，低容量版下一周期/可延期 |
| R14 | 仍存在：Map Local 在请求任务里同步读完整文件 | MB-01（持续维护） | 本周期不承诺；触碰 `map.rs` 或大文件性能问题时评估 |
| R15 | 仍存在：加密隧道批量事件逐条重建 | WP-04D | P1 已完成（WP-04D，提交 `7db2eefa`） |
| R16 | CLI 每 100 ms 重读并解析完整规则文件；过期 ID 清理与同 ID 重建回归 | WP-01B | **已完成（WP-01B，提交 `38f7a16e`）**；未变化内容跳过解析，仍处理到期/ACK |
| R17 | 仍存在：规则列表在共享数据库锁内逐条查询 | MB-02（持续维护） | 本周期不承诺；规则页性能或下次触碰时评估 |
| R18 | 仍存在：Map 正则在请求路径重复编译 | MB-03（持续维护） | 本周期不承诺；随流式/规则管线变更评估 |
| R19 | 第 11 条同会话规则记录排序错误 | MB-04（持续维护） | **已完成（MB-04，提交 `66153994`）**；兼容旧/非标准 ID |
| 前端 TODO | [ErrorBoundary.tsx](../apps/desktop/src/components/shared/ErrorBoundary.tsx) 结构化日志 TODO | MB-05 | **已完成（MB-05，提交 `5de85a81`）**；禁止新增无归属 TODO |

以上“仍存在”均基于当前源码静态核对与 v0.21.1 审查记录，不表示已在真实设备复现。

R03/R04 已在 R01–R08 的修复范围内；它们是必须保持的回归基线，不是重新打开的债务。WP-01B 不得再把“Map Local 方法限制”或“发布确认串号”列为待修缺陷。

## 3. 债务登记与容量

优先级口径：**P0** 为实际缺陷、证据可信度或 M4/M5 直接前置；**P1** 为未来 6 个月会放大、可独立交付；**P2** 为持续治理或触发式工作。规模为单人估算（人日，含实现与本包内单测，不含跨团队评审与发布等待）；版本号在发布时确定，目标列先写月份/里程碑节点。

### 3.1 登记表

| 工作包 | 内容摘要 | 优先级 | 估算（人日） | 负责人 | 目标节点（条件） | 阻塞/依赖 | 当前风险 | 状态 | 下次复核 |
| --- | --- | --- | ---: | --- | --- | --- | --- | --- | --- |
| WP-02A | R09：纯 Map Remote 大上传 413 | P0 | 2–4 | 本轮已实施（AI 代理） | 2027-01 启动（已提前完成） | 无 | 已改为纯 Map Remote 流式；Rewrite/映射后规则保持缓冲，候选失败保守 413 | 已完成（`dce5dccc`） | 2027-01-31 |
| WP-04A | R10：Insights 同 ID 终态不更新与失败写入/HAR 混合统计一致性 | P0 | 2–4 | 本轮已实施（AI 代理） | 2027-01 必保 | 无 | 已改为可见摘要前端唯一权威；后端聚合不再覆盖页面 | 已完成（`9cb2718f`） | 2027-01-31 |
| WP-04B | R11：详情查询限次止血 | P0 | 0.5–1 | 本轮已实施（AI 代理） | 2027-01 必保 | 无 | 已限制重试；错误分类仍由 WP-04C 处理 | 已完成（`21d93da4`，R11 限次部分） | 2027-01-31 |
| WP-06（文档部分） | 已知文档漂移与状态头 | P0 | 0.5–1 | 本轮已实施（AI 代理） | 2027-01 必保小步 | 无 | 已修正三处漂移；契约扩展仍待下一周期 | 已完成（`d27a4b34`） | 2027-01-31 |
| WP-05B（设计/测试基线，第 1 阶段） | [数据库与正文引用一致提交设计和测试矩阵](WP-05B_CONSISTENT_COMMIT_DESIGN.md) | P0 | 2–3 | AI 代理（文档） | 原 2027-03 条件目标，已提前完成 | 第六轮评审通过 | 36 项决定已采纳，69 项验收场景待执行 | 已冻结（2027-01-02，仅设计与测试基线） | 2027-03-31 |
| WP-05A | 版本化迁移与数据库打开失败时的代理恢复（复用既有快照路径） | P0 | 4–7 | 本轮已实施（AI 代理） | 2027-02 必保（已提前完成） | 首个新增 schema 前必须完成 | 已实现 user_version 0→1 重入基线/1→N 事务迁移；DB 初始化失败后复用同一 app_data_dir 快照恢复 | 已完成（`0834bc10`） | 2027-02-28 |
| WP-01A | 共享断言求值机制与兼容性矩阵 | P0 | 6–10 | 本轮已实施（AI 代理） | 2027-03 核心求值（已提前完成） | 2027-02 条件目标：冻结 3.2 节矩阵 | 已落地共享求值 crate 与表驱动矩阵；LegacyDesktop/CliV1 旧入口语义保持不变 | 已完成（`a5675d80`、`0b10b408`、`032a5ebd`） | 2027-02-28 |
| WP-05B（实现） | 批量事务、不可变正文、证据版本与可见性、迁移及恢复 | P0 | 原估 6–11，待重估 | 待指定 | 原计划 2027-04 事务、04–05 正文，受容量限制 | 设计已冻结，WP-05A 已完成，需同库测试和实施批准 | 历史写者隔离、磁盘增长、跨进程读者与恢复演练 | 未开始，未批准 | 2027-04-30 |
| WP-04D | R15：批量隧道更新 | P1 | 2–4 | 本轮已实施（AI 代理） | 本周期可延期（已提前完成） | 无 | 已批量更新并保持派生引用 | 已完成（`7db2eefa`） | 2027-01-31 |
| WP-06（契约部分） | 命令调用、MCP 清单、能力与 DTO 夹具 | P1 | 5–7 | 待指定 | 下一周期（低容量版不承诺） | WP-06 文档部分；Rust/TS 同步 | 中：AST/清单边界、反向文档检查豁免 | 未开始 | 2027-03-31 |
| WP-07 | 发布复用 verify、三端桌面编译、桌面冒烟 | P1 | 4–8 | 待指定 | 下一周期；仅 verify 复用小步可作为 2027-05 条件目标 | verify 可否复用的 workflow 试验 | 中：原生 E2E 工具链未验证 | 未开始 | 2027-04-30 |
| WP-05C | R13：按实际驻留字节决定落盘 | P1 | 2–4 | 待指定 | 2027-Q2 或下一周期（WP-05B 之后） | WP-05B 的引用与落盘改动 | 中：边界与二进制样本 | 未开始 | 2027-04-30 |
| WP-01B | Headless 规则规范化、双层校验与 R16（仅 CLI 重复解析） | P1 | 4–6 | 本轮已实施（AI 代理） | 下一周期或容量允许（已提前完成） | 创建/快照两级边界需分别测试 | 已共享规则模型/约束；创建与快照分别校验；未变化快照跳过解析 | 已完成（`38f7a16e`） | 2027-04-30 |
| WP-04C | R11：错误分类与整条详情手动重试 | P1 | 3–5 | 本轮已实施（AI 代理） | 2027-Q2 之后或下一周期（已提前完成） | 后端错误码与前端策略需同改 | 已落地稳定错误码、仅临时类自动重试与整条详情重新加载 | 已完成（`72424b7a`） | 2027-03-31 |
| WP-02B | 规则能力声明、响应/请求门控类型化 | P1 | 5–8 | 本轮已实施（AI 代理） | 下一周期/随流式规则变更（已提前完成） | WP-02A 修复完成 | 已类型化 Rewrite 动作；门控复用共享脚本匹配；未知动作 fail-closed 并留 trace | 已完成（`7948a9ef`） | 2027-04-30 |
| WP-03 | 自动化资源枚举、注册表与模块拆分 | P2 | 9–15 | 待指定 | 下一周期或触发时 | 新增资源类型、需要改发布/回滚路径 | 中：路线图已暂缓新增写权限 | 未开始 | 2027-05-31 |
| WP-08 | 大文件拆分、feature 依赖基线、依赖治理 | P2 | 4–15 | 待指定 | 下一周期或触发时 | 不阻塞本周期 | 低–中：范围易膨胀 | 未开始 | 2027-05-31 |
| MB-01 | R14：Map Local 同步整文件读取/扫描 | P2 | 未估 | 待指定 | 下一周期/触发时 | 触碰 `map.rs` 或大文件性能 | 中：需测内存与并发 | 未开始 | 2027-05-31 |
| MB-02 | R17：规则列表锁内逐条查询 | P2 | 未估 | 待指定 | 下一周期/触发时 | 触碰规则列表查询 | 中：需 SQL 计数与锁持有时间 | 未开始 | 2027-05-31 |
| MB-03 | R18：Map 正则每请求重复编译 | P2 | 未估 | 待指定 | 下一周期/触发时 | 触碰 Map 匹配/规则快照 | 中：需验证同优先级与顺序 | 未开始 | 2027-05-31 |
| MB-04 | R19：同会话规则 trace 排序 | P2 | 0.5–1 | 本轮已实施（AI 代理） | 下一周期/触碰证据顺序时（已完成） | 需兼容旧记录 | 已按生成 ID 的数值序号归一化读取顺序，旧 ID 回落字符串顺序；明细按 runId 预分组 | 已完成（`66153994`） | 2027-05-31 |
| MB-05 | 前端 ErrorBoundary 结构化日志 TODO | P2 | 0.2–0.5 | 本轮已实施（AI 代理） | 下次触碰 ErrorBoundary 时（已完成） | 无 | 已用有界结构化日志替换 TODO 并补测试 | 已完成（`5de85a81`） | 2027-01-31 |

> “待指定”是当前真实状态。进入某个月的必保或条件目标前，必须由技术负责人填上负责人；未填负责人的项不得进入目标。实际投入、验收证据与延期原因在附录 B 的更新记录中登记，并同步本表状态；不预填、不虚报。

**维护项记录（MB-05，2027-01-01，提交 `5de85a81`）**：`ErrorBoundary.componentDidCatch` 不再使用 `console.error` 与 TODO，改为 `logDevError("ui.error_boundary", "render_error", ...)`，记录错误名、最多 2000 字符的消息与最多 4000 字符的组件栈；新增 [ErrorBoundary.test.tsx](../apps/desktop/src/components/shared/ErrorBoundary.test.tsx) 验证回退 UI 与结构化日志。`pnpm --filter @aiproxy/desktop test src/components/shared/ErrorBoundary.test.tsx` → 1 passed；desktop `typecheck` 通过；改动文件 Prettier/ESLint 通过；`git diff --check` 通过；源码检索确认 Rust/前端目标路径无 TODO/FIXME。未单独运行完整 desktop 测试（本项仅影响错误边界与新增测试）。

**维护项记录（MB-04，2027-01-01，提交 `66153994`）**：[crates/db/src/rules.rs](../crates/db/src/rules.rs) 的 `load_script_runs_for_session` / `load_rewrite_runs_for_session` 在按 `created_at` 排序后，对当前写入器生成的 `<sessionId>-{script,rewrite}-run-<n>` ID 解析末段数字序号，避免 11 条以上时按字符串把 `10` 排到 `2` 前；旧记录或非标准 ID 保持原字符串顺序兼容。没有新增 schema 列或迁移，避免在 WP-05B 设计评审前占用版本号。桌面 `list_{script,rewrite}_session_trace` 与 MCP `load_rule_traces` 改为一次按 `run_id` 预分组 entries（替代每条 run 扫描全部明细），输出与 `seq` 顺序保持一致；同步 [API_SPEC.md](API_SPEC.md) 与中英文 [sessions.md](../apps/desktop/user-guides/zh-CN/sessions.md) 的顺序说明。测试新增：`cargo test -p aiproxy-db` 的 12 条 script/rewrite run 顺序及旧 ID 兼容、`cargo test -p aiproxy-mcp --lib` 的 `ruleTraces` 顺序/明细归属、`cargo test -p aiproxy-desktop --bin AIProxy` 的桌面 trace 行顺序/明细归属、`cargo test -p aiproxy-proxy-core` 的 12 条同优先级响应改写运行时顺序（末条生效且 trace 顺序 0..11）。验证（2027-01-01）：db **199 passed, 1 existing ignored**、mcp **239 passed**（lib 156、protobuf 23、session_completion_wait 9、session_field_search 11、tools 40）、capture **26 passed**、proxy-core **620 passed**、desktop **497 passed**；`cargo clippy -p aiproxy-db -p aiproxy-mcp -p aiproxy-capture -p aiproxy-proxy-core -p aiproxy-desktop --all-targets -- -D warnings` 通过；`cargo fmt`、`git diff --check`、文档相对链接与 `docs-navigation` 19 测试通过。边界：排序规则针对当前写入器 ID 格式，其他调用方若自行生成非标准 run ID 或使用不同 `createdAt` 仍按时间/字符串兼容顺序；未做真实跨进程数据库文件与手工界面验证；实际投入未单独计量。

### 3.2 断言兼容性矩阵（冻结前提，详见 WP-01A）

下表是 v1.2 修正后的设计输入，必须先成为测试夹具，才允许抽取共享求值：

| 行为 | 桌面 Automation（LegacyDesktop） | Headless CLI v1（CliV1） | 共享实现要求 |
| --- | --- | --- | --- |
| 数字与数字字符串 | **先比较原始 JSON 值；双方都是字符串时直接比较字符串；其余才尝试转 `f64`**。因此 `"100"` = `100`、`"0100"` = `100` 通过，但 `"0100"` ≠ `"100"`、`"100.0"` ≠ `"100"` 失败（[verification_assertions.rs:263–280](../apps/desktop/src-tauri/src/automation/verification_assertions.rs#L263-L280)） | 严格 JSON 值比较，字符串不等于数字（[verify.rs:778](../crates/capture-cli/src/verify.rs#L778)） | 由 `ComparisonPolicy` 决定；不得把桌面行为概括为“全部先转浮点”；夹具必须包含 `"0100"`/`"100"`/`"100.0"` 组合 |
| 超大整数 | 转 `f64`，超出 2^53 可能丢精度 | 按 JSON 值比较，解析精度受 serde_json 配置约束 | 新 M4 格式要求整数精确比较或在输入校验时拒绝越界；旧入口按各自策略并加边界测试 |
| JSONPath 通配符 / 多结果 | 单字段路径，不支持通配符（[json_path.rs:9](../crates/proxy-core/src/rules/json_path.rs#L9)）；单值 | 支持 `[*]`；`exists` 只看是否存在，`equals` 要求唯一匹配，多结果才返回 `JSON_PATH_AMBIGUOUS`（[body.rs:2470](../crates/mcp-server/src/tools/body.rs#L2470)、[verify.rs:716–768](../crates/capture-cli/src/verify.rs#L716-L768)） | 路径解析先保留匹配基数：`Missing` / `Single(value)` / `Multiple(count, ...)` / `Unavailable(reason)`；由操作符决定多结果是否歧义 |
| 路径前缀语法 | 允许省略 `$` 前缀（如 `count` 等价于 `$.count`，[json_path.rs:9–18](../crates/proxy-core/src/rules/json_path.rs#L9-L18)） | 必须以 `$` 开头（[body.rs:2427–2430](../crates/mcp-server/src/tools/body.rs#L2427-L2430)） | 路径标准化与校验由策略声明；夹具覆盖带/不带 `$`、非法前缀与非法段 |
| `equals: null` | DTO 的 `Option<Value>` 与校验把 null 当缺省，无法表达（[automation.rs:4193–4206](../apps/desktop/src-tauri/src/automation.rs#L4193-L4206)） | 显式 null 受支持（`deserialize_present`，[verify.rs:108–114](../crates/capture-cli/src/verify.rs#L108-L114)） | 内部模型必须区分 `Expected::Absent` 与 `Present(JsonNull)`；适配器保留入口差异 |
| 失败消息与值 | 可带实际值/预期值 | 报告不复制任意字符串和对象，actual/expected 受规范化与脱敏限制 | 求值只返回结构化结果；消息与值是否展示由各边界决定 |
| 证据不足分类 | 有独立 insufficient 结果（桌面自动化协议） | `Indeterminate` + 独立原因码（如 `EVIDENCE_INCOMPLETE`） | 共享 `Verdict` + 稳定原因码；入口映射既有字段，不合并成单一 `failed` |
| 支持的主题/操作符 | 状态、耗时、请求/响应头、Query、响应体、规则 trace 等 | 仅 status、jsonPath、durationMs | 共享模型可为超集；每入口声明能力并校验，不支持项在输入边界拒绝 |

### 3.3 容量测算（闭合说明）

- 2027-01-01 至 2027-05-31 共 107 个工作日；按 **25%–30%** 开发容量计，单人可投入 **约 27–32 人日**（未扣节假日、发布维护和线上缺陷）。
- 本计划 P0 工作集（R09 2–4 + R10 2–4 + R11 限次 0.5–1 + WP-05A 4–7 + WP-01A 6–10 + WP-05B 8–14 + WP-06 文档 0.5–1）约为 **23–41 人日**；再加跨包评审、集成与发布等待约 15%–20%，约 **26–49 人日**。
- 结论：单人 25%–30% 总计约 27–32 人日，无法覆盖全部 P0 工作集；即使按第 4 节低容量版逐月承诺，WP-01A 核心求值与 WP-05B 仍有超出当月容量的风险。建议投入区间为单人 35%–45% 或两名贡献者各 20%–25%；45% 理论容量也未必覆盖 49.2 人日高估值（且未扣节假日），仍需按实际容量滚动复核。否则按必保/条件目标执行并在月末改期。
- 逐月对账（明细见第 4 节）：1 月 21 个工作日→5.25–6.30 人日；2 月 20 天→5.00–6.00；3 月 23 天→5.75–6.90；4 月 22 天→5.50–6.60；5 月 21 天→5.25–6.30。1 月必保（R11 限次、R10、文档漂移）约 3–6 人日；2 月必保（R09 收尾、WP-05A）约 6–11 人日，低容量下可能跨月；3 月 WP-01A 核心约 6–10 人日；WP-05B 原估 8–14 人日含已冻结的设计阶段，剩余实现工作须按冻结范围重估。这些估算不是“单月一定做完”的承诺。
- 若 M4 在 3 月之前必须同时完成 WP-01A 与 WP-05A，管理层须二选一：在 1–2 月增加技术债投入，或把直接支撑 M4 的共享求值与迁移计入 M4 产品交付成本；不能同时宣称它们不占用路线图容量。
- 所有估算都是范围估算，不含 WP-03/WP-08 的大规模重构。路线图 M2–M6 的交付容量另行计算，与本计划不得重复计算同一人力。

## 4. 推荐排期与容量门

以下是**单人 25%–30% 投入下的推荐容量版，不是已批准的交付承诺**。采用“先真实缺陷与证据，再共享能力，最后结构”的顺序；每月必保目标完成后才启动条件目标，条件目标同样受当月容量限制。

| 时间 | 理论工作日 | 技术债容量（25%–30%，人日） | 必保目标（先做，可跨月） | 条件目标（余量允许才启动） |
| --- | ---: | --- | --- | --- |
| 2027-01 | 21 | 5.25–6.30 | R11 限次、R10、文档漂移（约 3–6 人日） | R09 启动；超出容量则顺延到 2 月，不挤占必保 |
| 2027-02 | 20 | 5.00–6.00 | R09 收尾、WP-05A（合计约 6–11 人日，可能跨月；WP-05A 不得晚于首个新 schema） | 断言兼容矩阵冻结（WP-01A 的前置） |
| 2027-03 | 23 | 5.75–6.90 | WP-01A 核心求值（约 6–10 人日） | WP-05B 设计与故障测试矩阵已于 2027-01-02 冻结，执行待实现 |
| 2027-04 | 22 | 5.50–6.60 | WP-05B 数据库事务部分（实施获批后） | 不可变版本正文文件实现（第一阶段，无运行时 GC） |
| 2027-05 | 21 | 5.25–6.30 | WP-05B 收尾、效果度量与独立复审 | 验证门禁小步（verify 复用） |

排期规则：

- 每月第一周核对可投入人日；必保目标超出当月容量时按顺序跨月，不启动条件目标。不得把未完成工作留作“隐性加班”。
- 条件目标若是后续必保目标的强依赖（例如 2 月“矩阵冻结”→3 月 WP-01A 核心求值、3 月 WP-05B 设计→4 月数据库事务），未完成时自动转为下一月的优先前置任务并占用下一月容量；后续必保目标只使用剩余容量，必要时整体顺延。
- M4 的案例表迁移不得先于 WP-05A。M4 的断言实现可以在 3.2 节矩阵冻结后开始，使用已冻结的 `StrictTyped` 策略；不要求等 WP-01A 的全部历史入口适配完成，但不得在矩阵冻结前发布 M4 断言语义。WP-01A 的核心求值可与 M4 按冻结矩阵并行。
- 路线图 P0 优先于本计划的 P1/P2。低容量版原不包含 WP-02B、WP-07 全量、WP-05C、WP-01B、WP-04C/D、WP-06 契约扩展、WP-03、WP-08（其中 WP-01B、WP-02B、WP-04C/D 已提前完成，见各自实施记录）；其余为下一周期或容量有保证时再启动。
- WP-05B 的设计前置条件已于 2027-01-02 满足。进入实现前须按冻结范围重估工作量、确认容量与负责人并另行取得实施批准。原 4–5 月安排仍受容量限制。
- WP-05B 的数据库事务与不可变正文文件可拆 PR 开发、独立测试，但**凡会扩大现有事务回滚范围的生产写入路径，必须在不可变正文引用安全方案与上线门槛通过后才允许启用**；若正文部分延期，不得以“数据库事务已完成”为由提前切换生产路径。

## 5. 工作包详细方案

### WP-01A 共享断言求值机制与兼容性策略（TD-01）

**优先级** P0 ｜ **估算** 6–10 人日 ｜ **负责人** 待指定 ｜ **目标节点** 2027-03 核心求值（矩阵冻结后，按第 4 节容量版） ｜ **依赖** 3.2 节矩阵冻结

#### 现状

- 桌面三种验证模式已共用 [verification_assertions.rs](../apps/desktop/src-tauri/src/automation/verification_assertions.rs)（R08 修复），独立抓包在 [verify.rs](../crates/capture-cli/src/verify.rs#L64-L106) 有独立的 `Assertion` 类型与求值。两者在数字/字符串、通配符多结果、显式 null、失败消息与证据分类上不同（见 3.2 节）。
- 直接统一到桌面语义会把 CLI 的严格类型检查变成宽松通过：例如响应 `{"count":"100"}` 断言 `$.count equals 100`，桌面当前通过、CLI 当前失败。直接改成桌面的 `values_equal` 会造成 CI 假通过。
- CLI 报告有独立的脱敏与不复制任意字符串的边界，不能复用桌面带值消息。

#### 不变量

1. 共享的是**求值机制**，不是强迫所有入口采用同一历史语义；每个入口显式选择 `ComparisonPolicy` 与路径能力。
2. 路径解析先保留匹配基数：`Missing` / `Single(value)` / `Multiple(count, ...)` / `Unavailable(reason)`；多结果是否为歧义由操作符决定（如 `exists` 只看是否存在，`equals` 才要求唯一）。只有成功解析并确认路径不存在才是缺失。
3. CLI 的 JSON/JUnit 报告、桌面自动化结果与 M4 新格式各自保留输出契约；CLI 报告不得因为引入共享 crate 而泄漏任意正文值。
4. M4 新案例格式定义自己的严格策略（见下），不回写成旧入口的隐式行为。
5. 非法路径、非法操作符在输入校验边界拒绝；求值层不把配置错误当作断言失败。

#### 设计

1. **先冻结矩阵与夹具**：把 3.2 节的行为差异写成表驱动夹具；每个夹具标注适用策略、期望 verdict、原因码和可展示字段。先不改调用方。
2. **共享 crate 结构**（落点推荐 `crates/verification`，包名 `aiproxy-verification`；备选为 `aiproxy-agent-control` 的独立模块，须保持不依赖 DB/Tauri）：
   ```text
   aiproxy-verification
   ├── Evidence              // Present / Missing / Unavailable(reason)
   ├── Assertion             // id, subject, path, operator, expected
   ├── EvaluationOutcome     // Verdict + reason code + structured actual/expected
   ├── ComparisonPolicy      // LegacyDesktop / CliV1 / StrictTyped(M4)
   ├── PathResolution        // Missing / Single(value) / Multiple(count, ...) / Unavailable(reason)
   └── Evaluator             // policy + path capability + observation -> outcome
   ```
   - `Assertion` 内部需区分“无预期值”和“预期值为 JSON null”；现有 `Option<Value>` 不够时用自定义反序列化或 `ExpectedValue` 枚举，适配层不能丢信息。
   - `EvaluationOutcome` 不能只有 `passed + message + actual`；至少包含稳定原因码与结构化结果。最终消息由入口生成。
   - `ComparisonPolicy` 与路径能力必须显式传入，不提供“默认桌面语义”作为隐性默认。
3. **策略定义**：
   - `LegacyDesktop`：保持桌面当前 `values_equal` 顺序：原始 JSON 值相等 → 双方都是字符串时直接比较字符串 → 其余情况才尝试转 `f64`；用 `"0100"`/`"100"`/`"100.0"` 等夹具锁定，不能用“全部先转浮点”的概括替代。保留大整数精度风险说明。失败的展示继续可带桌面现有字段。
   - `CliV1`：保持严格 JSON 值比较；`verify.rs` 现有的 `reason_code`、`Outcome`、退出码、报告 schema v1 与消息不变。actual/expected 是否输出继续由 CLI 报告边界决定。
   - `StrictTyped`（供 M4 新案例格式使用）：不做字符串↔数字隐式转换；显式 null 可表达；整数精确比较，超出可精确表示范围时在格式/输入边界拒绝或明确声明限制；路径默认单一明确路径，若支持通配符必须在格式中定义多结果语义（推荐首版不支持通配符）。M4 格式的最终定义由案例设计负责，本工作包只提供可测试的策略与求值。
4. **路径解析单一实现**：把 CLI 现有通配符解析与桌面单字段解析的公共部分放到共享 crate 的 `PathResolution`，返回 `Missing` / `Single` / `Multiple` / `Unavailable`，两模式由策略选择（含 `$` 前缀语法差异）；多匹配是否歧义由操作符决定。MCP `tools/body.rs` 的 JSONPath 在改变前先用同一批夹具做对等测试；迁移后 MCP、CLI 共用一份解析实现，输出结构不变。桌面旧入口继续只支持它原本的单字段路径，不因为共享而接受通配符。
5. **适配层**：
   - 桌面 `verification_assertions.rs` 保留为构造 `Observation` + 映射结果；三模式行为不变，删除其中重复的值比较/路径判断。
   - CLI `verify.rs` 保留 `CheckFile` v1 DTO、报告结构、退出码与脱敏；映射到共享模型时显式选择 `CliV1`。
   - CLI 报告生成不得调用可能包含原文的展示 helper；夹具包含“正文含敏感标记但报告不含该标记”的用例。

#### 测试与验收

- 共享 crate 的基础夹具覆盖：数字字符串（含 `"0100"` vs `100`、`"0100"` vs `"100"`、`"100.0"` vs `"100"`）、超大整数（含 2^53±1 等）、显式 null、缺字段、非法 JSON、截断/未解码/读取失败、通配符/多匹配（`exists` 与 `equals` 分别验证）、空结果、合法与非法路径（含省略/必须 `$` 前缀）、大小写（Header 不敏感、Query 敏感）、耗时上下界、空断言。
- 三种策略分别对同一夹具产出预期结果；`LegacyDesktop` 与 `CliV1` 的既有测试全部不改期望值通过，任何期望变化必须单列为“修复”并附理由。
- CLI 报告敏感标记测试通过；桌面输出形状不变。
- 删除共享 crate 的夹具会使双侧测试失败；源码检索确认桌面/CLI 不再各自实现值比较核心。
- `cargo test -p aiproxy-verification`、`cargo test -p aiproxy-capture`、`cargo test -p aiproxy-mcp`、`cargo test -p aiproxy-desktop --bin AIProxy automation` 通过；全量验证按工程规范选择。
- 验收不是“所有入口结论一致”，而是“每个入口在已声明的策略下结论一致且可解释”。

**实施记录（2027-01-01，提交 `a5675d80`、`0b10b408`、`032a5ebd`）**

- **共享求值 crate**：新增 [crates/verification](../crates/verification/)（包名 `aiproxy-verification`），只依赖 `serde_json`，不依赖 DB/MCP/Tauri。提供 `ComparisonPolicy::{LegacyDesktop, CliV1, StrictTyped}`、显式 `PathCapability`（LegacySingleField / CliJsonPath / StrictSingleField）、保持基数的 `PathResolution::{Missing, Single, Multiple, Unavailable}`、`ExpectedValue::{Absent, Present}`、`EvaluationOutcome`（`Verdict` + 稳定 `ReasonCode` + 结构化 actual/expected）、`aggregate_verdict` 以及 Header/Query 查找辅助；commit `a5675d80` 同时登记工作区与 [ARCHITECTURE.md](ARCHITECTURE.md) §13。
- **冻结矩阵夹具**：[compatibility_matrix.rs](../crates/verification/tests/compatibility_matrix.rs) 9 组表驱动测试锁定 3.2 节差异：数字字符串（`"100"`/`"0100"`/`"100.0"` 与 `100`）、bool/null、2^53±1 与 `u64::MAX` 的 Legacy 精度风险及 StrictTyped 精确整数/混合精度 indeterminate、显式 null 与缺失/不可用三分、通配符基数（`exists` 只判存在、`equals` 多匹配才 `JSON_PATH_AMBIGUOUS`、通配符单匹配直接比较值）、合法/非法路径与 `$` 前缀、Header 不敏感/Query 敏感、duration 包含边界、策略能力校验、空/混合断言聚合。
- **入口适配**：CLI [verify.rs](../crates/capture-cli/src/verify.rs) 显式选择 `CliV1` + `CliJsonPath`，保留 `CheckFile` v1、报告 schema/消息/退出码、`safe_report_value` 脱敏边界与全部既有测试期望，新增严格数字类型、显式 null、缺失路径、多匹配与通配符单匹配测试（`0b10b408`）。桌面 [verification_assertions.rs](../apps/desktop/src-tauri/src/automation/verification_assertions.rs) 显式选择 `LegacyDesktop`，移除 `values_equal`/`value_contains`/`numeric_compare`/`field`，保留原消息、request 状态机、证据错误与可带值结果；[automation.rs](../apps/desktop/src-tauri/src/automation.rs) 的路径校验委托共享实现。MCP [body.rs](../crates/mcp-server/src/tools/body.rs) 删除私有 JSONPath 解析/匹配核心，改由共享 `PathCapability::CliJsonPath` 与 `match_path_segments` 提供解析和借用匹配，保留流式预算、canonical path 与全部输出字段（`032a5ebd`）。
- **实际验证（2027-01-01）**：`cargo test -p aiproxy-verification` → 9 passed；`cargo test -p aiproxy-capture` → 26 passed；`cargo test -p aiproxy-mcp` → 238 passed（lib 155、protobuf 23、session_completion_wait 9、session_field_search 11、tools 40）；`cargo test -p aiproxy-desktop --bin AIProxy` → 491 passed（automation 过滤 65 passed）；`cargo test -p aiproxy-proxy-core` → 619 passed；`cargo clippy -p aiproxy-verification -p aiproxy-capture -p aiproxy-mcp -p aiproxy-desktop --all-targets -- -D warnings` 通过；`cargo fmt` 已运行；源码检索确认桌面/CLI 不再各自实现值比较核心，MCP/CLI 共用共享 JSONPath 解析；`git diff --check` 通过。桌面与 MCP 全量测试在独立 `CARGO_TARGET_DIR` 运行以避开本机旧 `aiproxy-mcp.exe` 进程占用。
- **覆盖边界**：`StrictTyped` 只提供策略、路径能力与求值，未定义/接入 M4 案例格式（M4 最终格式由案例设计另行冻结）；`StrictTyped` 对 i64/u64 范围内整数精确比较，超出 JSON 整数范围的字面量由 `serde_json` 解析为浮点，需在 M4 输入边界声明/拒绝（本次未实现 M4 解析器）。桌面 DTO 的 `expected: Option<Value>` 仍无法表达显式 null（Legacy 旧契约保留；CLI 与共享模型支持 `Present(null)`）。`proxy-core` 的 Rewrite/session JSON 写路径仍使用其既有单字段语法实现（读取/校验的重叠与写入语义未改动），桌面断言、CLI 与 MCP 读取路径已统一到共享 crate；未修改 MCP 输出预算与字段投影逻辑，未做真实三端 UI 手工验证。

#### 风险与边界

- 最大风险是借共享之名改变旧入口语义造成假通过或报告泄漏；策略显式化、夹具分策略、旧测试不改期望值是约束。
- 不共享数据库读取、HTTP 请求、验证编排和 UI 展示；不定义整个 M4 案例格式。
- 新增 crate 需在 [ARCHITECTURE.md](ARCHITECTURE.md) §13 登记；若评审选择放入现有共享 crate，须保持同样的边界与测试。

### WP-01B Headless 规则规范化、双层校验与 R16（TD-01 附带）

**优先级** P1 ｜ **估算** 4–6 人日 ｜ **负责人** 待指定 ｜ **目标节点** 下一周期或容量允许（可延期） ｜ **依赖** 无

#### 现状

- 实际链路不是“两端接收同一个 DTO”：MCP 接收 `CreateHeadlessRuleRequest`，经 [build_rule](../crates/mcp-server/src/tools/headless.rs#L173-L260) 生成 [HeadlessRuleEntry](../crates/mcp-server/src/headless_runtime.rs#L24-L31)（含 `kind`、`expiresAt`、`hostLock`、`rule` JSON），写入快照文件后，CLI 在 [capture.rs:556–598](../crates/capture-cli/src/capture.rs#L556-L598) 反序列化为运行时 `RewriteRule` / `MapRule`。
- 转换是有损/提前的：原始 `ttlSeconds` 已转为 `expiresAt`；Map Local 的非空 `methods` 在创建时被拒绝（R03），发布模型中没有原始方法参数。要求两端对“同一原始输入”调用同一个校验函数并给出一致结论，缺少输入前提。
- R16：CLI 每 100 ms 重新读取并解析完整规则文件，即使规则未变化（仍存在）。审查报告中的“已过期 ID 仍被占用”在当前基线已不成立：MCP `create` 先 `reconcile()`（[headless_runtime.rs:328](../crates/mcp-server/src/headless_runtime.rs#L328)），`refresh()` 先 `prune_expired()`（[headless_runtime.rs:378–423](../crates/mcp-server/src/headless_runtime.rs#L378-L423)）。过期后同 ID 能否完整重建缺少回归验证，作为本包测试补充，不再列为已确认缺陷。

#### 设计

- 在 `aiproxy-agent-control`（已有共享控制协议 DTO，MCP/桌面依赖；CLI 显式声明依赖）中定义**规范化的简单规则模型与约束**，只覆盖当前支持的响应头设置/删除、响应正文替换、Map Local；**不改文件协议、字段名、ack、TTL 与 runId/generation 机制**。
- 保留两个独立校验边界，共用约束定义但不共用同一个“原始输入判定”：
  1. **创建请求校验（MCP）**：校验 id、urlPattern（绝对 http(s)、精确主机、无凭据）、methods（大写且在允许集合）、Map Local 不接受非空 methods、ttlSeconds 1–3600、Header/Body 大小、本地文件存在性；通过后生成规范化 entry（`expiresAt`、规则 JSON）。
  2. **已发布快照校验（CLI）**：校验 runId/generation、entry 与 rule.id 一致、`expiresAt` 格式合法（合法但已过期的条目按下表忽略，不算错误）、kind 与规则类型匹配、hostLock、规则 JSON 可反序列化为运行时规则、大小限制；格式错误、未知 kind 或 ID 不一致使本次发布失败并写入 ack，不部分发布。
- 共享的是“约束常量、规范化模型、字段级校验函数”；不是“两端对同一非法输入必须返回同一错误”。测试分别覆盖创建侧与快照侧，再覆盖从创建到 CLI 应用的端到端结果。
- R16 变更：MCP 保留现有 `reconcile()` / `refresh()` / `prune_expired()` 创建前过期清理流程与 R03/R04 回归，不重复实现；补“过期后同 ID 完整重建”的回归。CLI watcher 在文件未变化且未到下一个过期时间时不重复解析全文（可用文件元数据/上次 generation 内容指纹与下一次过期时间判定），但**不能跳过到期处理与 ACK 重试**。

  | 输入 | 行为 |
  | --- | --- |
  | `expiresAt` 非法/无法解析 | 拒绝快照，写入错误 ACK |
  | 条目已自然过期（`expiresAt <= now`） | 忽略该条目，保留其他有效条目；不是非法快照（[capture.rs:569](../crates/capture-cli/src/capture.rs#L569)） |
  | 未知 kind / entry.id 与 rule.id 不一致 | 拒绝快照 |
  | 旧 generation / 不同 runId | 忽略，不覆盖当前状态 |
  | ACK 写入失败 | 后续继续重试 |
  | 未变化的规则文件 | 可以跳过全文解析，但不能跳过到期处理与 ACK 重试 |
- 现有 `HEADLESS_TOOLS`、`PROTOBUF_EXTENDED_READ_TOOLS`、`HEADLESS_CONTROL_TOOLS` 与运行模式/权限相关可见性不在本包改语义，但其契约覆盖见 WP-06。

#### 测试与验收

- 创建侧：`methods` 非空 + Map Local 被拒绝（R03）、TTL 边界、id 冲突、非法 URL/方法、Header 注入、本地路径不存在、正文超限；与现有 MCP 用例一致。
- 快照侧：id 不匹配、未知 kind、非法 expiresAt、规则 JSON 无法反序列化、hostLock 不一致时拒绝并写入错误 ACK、不污染已生效规则；合法自然过期条目被忽略且保留同快照内的有效条目；旧 generation/不同 runId 不覆盖当前状态；ACK 写入失败后续重试。
- R16：文件未变化持续一段时间不重复解析全文（通过可观测计数或等价测试），但仍处理到期与 ACK 重试；过期后同 ID 完整重建的回归通过；R03/R04 的现有回归基线仍通过。
- `cargo test -p aiproxy-mcp`、`cargo test -p aiproxy-capture` 通过；协议版本和文件格式未变化。
- R03/R04 是必须保持的回归基线，不是未解决债务；若本周期未安排 WP-01B，仅“CLI 重复解析”及“过期后同 ID 重建回归”作为 R16 残余延期，不得写成 R03/R04 未解决。

**实施记录（2027-01-02，提交 `38f7a16e`）**

- **共享模型与约束**：新增 [crates/agent-control/src/headless_rules.rs](../crates/agent-control/src/headless_rules.rs)，集中 Headless 规则/快照/ACK DTO、ACK 原子写入、创建侧字段约束（ID/URL/methods/TTL/Header/正文/Map Local 路径）与快照侧校验（动作/阶段能力、hostLock、重复活动 ID、大小/数量上限）。MCP `headless_runtime` 重导出原类型路径以保持调用方兼容；CLI 显式依赖 `aiproxy-agent-control`；文件格式、字段名、`runId`/`generation`/ACK 协议与工具 schema 未改。快照上限为 1024 条规则、单条规则 JSON 2 MiB、文件 16 MiB；MCP 发布前同样检查，超限返回 `HEADLESS_RULE_FAILED`。
- **创建侧**：`tools/headless.rs::build_rule` 改为调用共享校验，保留原有错误消息与 R03 拒绝顺序；补齐 TTL 边界、非法 ID/URL/method、Header 注入与长度、正文/Content-Type 边界、Map Local 缺失/目录路径测试；MCP 运行时补充活动 ID 重复与过期后同 ID 直接重建回归（`create` 先清理过期再重建）。R03/R04 既有测试保持通过。
- **快照侧**：CLI `apply` 先校验整体数量/大小上限，再逐条校验：自然过期条目忽略且不算错误，活动条目检查 `entry.id == rule.id`、响应阶段响应头设置/移除与正文替换或 Map Local 能力、hostLock 与规则精确主机一致、活动 ID 唯一；任一错误整体拒绝并写失败 ACK，不部分发布；非法 JSON/超 16 MiB 文件按读取失败处理且不伪造 ACK。新增非法 expiresAt、id 不匹配、Map Remote、hostLock 不匹配、规则 JSON 反序列化失败、rewrite 阶段不支持、混合过期/有效、重复 ID、超数量、合法 rewrite+hostLock 发布与过期同 ID 完整重建测试。
- **R16 watcher**：`AgentRuleWatcher` 记录文件内容 SHA-256 指纹与解析计数；内容未变化时跳过 JSON 解析，但仍执行到期移除与 ACK 重试；内容变化（含新 generation）或首次读取时重新解析；未变化坏 JSON 只解析一次并保持失败状态。新增解析计数、到期、ACK 重试、新 generation 与坏 JSON 回归测试。
- **验证（2027-01-02）**：`cargo test -p aiproxy-agent-control -p aiproxy-mcp -p aiproxy-capture` → agent-control **16 passed**、mcp **247 passed**（lib 164、protobuf 23、session_completion_wait 9、session_field_search 11、tools 40）、capture **33 passed**；`cargo test -p aiproxy-desktop --bin AIProxy` → **497 passed**；`cargo clippy -p aiproxy-agent-control -p aiproxy-mcp -p aiproxy-capture --all-targets -- -D warnings` 与最终 capture clippy 通过；`cargo fmt`、`git diff --check`、修改文档相对链接检查与 `docs-navigation` 19 测试通过。
- **覆盖边界**：watcher 仍每 100 ms 读取文件计算内容哈希，只跳过 JSON 全文解析（未采用 mtime/元数据快速跳过，避免同时间戳替换漏判）；快照大小/数量上限为本次新增并已写入 API 与双语指南；`hostLock` 为 `Some` 时要求与规则主机一致（MCP 当前仍写 `None`）；MCP 发布前仅检查大小/数量，完整快照语义校验在 CLI 执行；未在真实 MCP+CLI 双进程手工流程中验证，测试通过直接调用 watcher 与发布器覆盖。实际投入未单独计量。

#### 风险与边界

- 不在 Headless 里引入通用规则引擎，不把 Script/DNS/Throttle 等能力带进 Headless。
- 不改变 `expiresAt` 的语义与已有 ack 格式；不为了“共享 DTO”破坏技能/调用方兼容。

### WP-02A 修复 R09：纯 Map Remote 大上传（TD-02）

**优先级** P0 ｜ **估算** 2–4 人日 ｜ **负责人** 待指定 ｜ **目标节点** 2027-01 启动；容量超出顺延 2027-02 收尾（条件） ｜ **依赖** 无

#### 现状与契约

- [request_map_rule_matches](../crates/proxy-core/src/rules/mod.rs#L219-L225) 只要任意启用的 Map 规则命中就返回真（`active_map_rule_for_snapshot(...).is_some()`），没有区分 Map Local 与 Map Remote。
- 请求门控因此把任意 Map 命中都当作需要完整正文（[request_stream.rs:118–120](../crates/proxy-core/src/request_stream.rs#L118-L120)），超过 20 MiB 在 [http_proxy.rs:521](../crates/proxy-core/src/http_proxy.rs#L521) 走了 413。
- 同时，流式上传路径当前直接跳过整个请求规则阶段（[http_proxy.rs:2130 起](../crates/proxy-core/src/http_proxy.rs#L2130)）。所以**不能只把 Map Remote 从缓冲条件中移除**，否则上传会成功但映射不生效，请求仍发往原地址。
- 现有契约要求**任何启用的请求阶段 Rewrite（即使只改 Header）继续缓冲**：[request_stream.rs:115–117](../crates/proxy-core/src/request_stream.rs#L115-L117)、测试 [tests.rs:4750 起](../crates/proxy-core/src/tests.rs#L4750-L4765) 与 [API 规范:1402](API_SPEC.md#L1402) 均明确该行为。本包不引入请求 Header Rewrite 的流式能力。
- 缓冲管线的执行顺序是 Request Rewrite → Map Local / Map Remote → 重选 Throttle → Request Script → Request Breakpoint → 上游（[rules/mod.rs:488–512](../crates/proxy-core/src/rules/mod.rs#L488-L512)、[http_proxy.rs:597–630](../crates/proxy-core/src/http_proxy.rs#L597-L630)、[http_proxy.rs:2087 起](../crates/proxy-core/src/http_proxy.rs#L2087)）。Map Remote 之后可能命中只按新地址匹配的脚本、断点与弱网，不能只按原地址判定后放行。
- 当前测试覆盖无规则的 21 MiB 上传与截断捕获（[tests.rs:5048](../crates/proxy-core/src/tests.rs#L5048) 等），没有证明“21 MiB + 仅 Map Remote”的组合通过。v1.0 把它列为已有通过用例是错误的。

#### 设计（只修复纯 Map Remote）

- 请求阶段 Rewrite 的门控保持不变：任意命中（含仅 Header）→ `BufferForFullBody`；流式上传路径不得执行请求阶段 Rewrite，响应阶段的 SSE 改写仍按现有流式能力执行。
- 用与缓冲执行器**同一份规则快照、同一套 Map 选择逻辑**（优先级/顺序一致）找出唯一胜出的 Map 规则；只有它是 Map Remote 才继续，Map Local 继续缓冲。多条 Map 同时命中时只取既有优先级的唯一胜出规则，不改变匹配顺序。
- 用该规则生成**候选映射请求**（复用现有 Map Remote 目标 URL 的路径/查询保留与派生字段逻辑），不产生 trace、不修改原请求；用候选请求评估缓冲管线中后续会读取完整请求体的规则族：请求脚本、观察请求体的响应阶段脚本、请求断点、请求阶段的弱网选择（含重选后的同类规则）。命中任意一个就保持缓冲/413。仅响应阶段的弱网不要求完整请求体，但必须用候选请求重选并在后续响应路径执行，不能因为流式而漏掉。
- 只有最终目标上不存在任何需要完整请求体的规则时才允许流式；在流式路径中，于拨号上游之前通过**同一个 Map 执行函数**应用已选中的 Map Remote 一次，产生一次 trace 与正确的目标地址/派生字段。禁止再次匹配、重复拼接路径或重复应用。映射失败时保留现有失败 trace 与转发/错误语义。
- **候选映射失败与大请求**：现有小请求的 Map Remote 失败会恢复原 URL、记录 failed trace 并继续转发原地址（[map.rs:298](../crates/proxy-core/src/rules/map.rs#L298)、[tests.rs:2381](../crates/proxy-core/src/tests.rs#L2381)）。对超过捕获上限的请求，候选构造失败时不得走“恢复原 URL 再放行流式”，否则会把原本 413 的大上传变成发往原地址；必须保守回退到原缓冲门控并保持 413。合法映射目标拨号失败沿用现有上游失败处理，不额外向原地址重发。gRPC 分流（[http_proxy.rs:467](../crates/proxy-core/src/http_proxy.rs#L467)）与 Map Remote 的组合不得重新引入等待客户端 EOF 的行为。
- 20 MiB 捕获上限、截断标记、响应门控与重试逻辑不变，捕获仍只保留前 20 MiB。全规则族能力声明与响应门控类型化属于 WP-02B，不混入本包。

#### 验收矩阵（合成上游与真实本地客户端）

| 场景 | 预期 |
| --- | --- |
| 21 MiB，无规则 | 上游完整收到；抓包仅保留前 20 MiB 并标记截断 |
| 21 MiB，仅 Map Remote | 映射目标完整收到，原目标没有请求；映射 trace 一次；抓包截断标记正确 |
| 21 MiB，仅请求 Header Rewrite | 保持现有 413（等同任意请求阶段 Rewrite 缓冲） |
| 21 MiB，Map Remote + 请求 Header Rewrite | 保持现有 413；不因 Map Remote 放行 |
| 映射后命中请求断点 | 保持缓冲规则，不进入流式 |
| 映射后命中请求弱网 | 保持缓冲规则 |
| 映射后仅命中响应弱网 | 目标端口/响应弱网不被漏执行；该场景不因响应弱网要求请求体缓冲 |
| 多条 Map 同时命中 | 保持原优先级与唯一胜出规则（Local 胜出则缓冲） |
| 小请求（无大小压力）经 Map Remote | 映射只执行一次，无重复路径拼接或重复 trace |
| 固定 `Content-Length` 的 21 MiB + 仅 Map Remote | 映射目标完整收到 |
| chunked 的 21 MiB + 仅 Map Remote | 映射目标完整收到 |
| 21 MiB + 仅 Map Remote 但命中需要完整正文的请求/响应脚本 | 保持 413，脚本不执行 |
| 小请求，Map Remote 目标无效 | 保持现有 failed trace 与原地址转发行为 |
| 21 MiB，候选映射目标构造失败 | 保守回退到原缓冲门控，保持 413；原地址不收到请求 |
| 合法映射目标拨号失败 | 沿用现有上游失败处理，不向原地址重发 |
| gRPC 双向流 + 合法 Map Remote | 仍按流式转发，不等待客户端 EOF；映射执行一次并到达新目标 |
| Map Local 命中 | 保持原有缓冲语义与本地响应行为 |

- 测试同时核对实际目标地址/端口、原目标无请求、trace 次数与内容、捕获正文长度与截断标记；`cargo test -p aiproxy-proxy-core` 通过。既有 [tests.rs:4750](../crates/proxy-core/src/tests.rs#L4750) 的“仅请求 Header Rewrite 仍缓冲”测试与 [tests.rs:2381](../crates/proxy-core/src/tests.rs#L2381) 的失败转发测试必须继续通过。
- 修复完成后在 R09 对应条目记录实际命令与结果，不预先写成已通过。

**实施记录（2027-01-01，提交 `dce5dccc`）**

- 改动：[rules/mod.rs](../crates/proxy-core/src/rules/mod.rs) 新增 `RequestMapPreview` / `preview_request_map_rule`，用与缓冲执行器相同的 `active_map_rule_for_snapshot` 选出唯一胜出 Map，并在克隆请求上用现有 Map Remote 逻辑生成候选（不写 trace、不修改原请求）；[rules/map.rs](../crates/proxy-core/src/rules/map.rs) 提取 `apply_map_rule_with_trace` 并新增 `apply_selected_remote_map_rule`，供流式路径直接执行门控选出的规则一次；[request_stream.rs](../crates/proxy-core/src/request_stream.rs) 新增 `RequestBodyGate`，按映射后目标评估请求脚本、响应脚本、请求断点与基于真实 throttle manager 重选的请求阶段弱网；Rewrite（含仅 Header）、Map Local、候选失败或不支持的模式保持缓冲；[http_proxy.rs](../crates/proxy-core/src/http_proxy.rs) 的流式分支在拨号前应用选中的 Map Remote 一次，并携带其 trace 与映射后重选的 throttle selection 进入响应门控。
- 测试：[tests.rs](../crates/proxy-core/src/tests.rs) 新增 21 MiB 固定长度与 chunked 纯 Map Remote、仅请求 Header Rewrite、Map Remote + Header Rewrite、映射目标上的请求断点/请求弱网/请求脚本/响应脚本、映射目标无效、合法目标拨号失败、映射目标仅响应弱网（21 MiB 保持流式并验证实际延迟与 trace）、gRPC 帧封装 chunked 流在客户端 EOF 前到达映射目标，以及门控重选/多 Map 胜出单测。同步更新 [API_SPEC.md](API_SPEC.md)、[ARCHITECTURE.md](ARCHITECTURE.md) 与中英文大上传、gRPC 用户帮助。
- 实际验证（2027-01-01）：`cargo test -p aiproxy-proxy-core` → **619 passed, 0 failed**；`cargo clippy -p aiproxy-proxy-core --all-targets -- -D warnings` 通过；`cargo fmt -p aiproxy-proxy-core` 已运行；`pnpm --filter @aiproxy/desktop test src/features/docs/docs-navigation.test.ts` → **19 passed**；`git diff --check` 通过。
- 覆盖边界：Header Rewrite 与映射后目标规则命中的 413 用例使用声明 21 MiB 的客户端，在写入超过 20 MiB 捕获上限后读取提前 413（避免 Windows 下并发写满触发 RST 丢弃响应）；缓冲语义由门控单测与既有完整 413 集成测试共同证明。gRPC 回归覆盖 `application/grpc` 的 HTTP/1.1 chunked 帧流在客户端未 EOF 时收到映射上游响应且只有一次 Map trace，未新增 HTTP/2 多帧双向 RPC 的 Map Remote 集成用例（既有 HTTP/2 gRPC 回归继续通过）。小请求的 Map Remote 单次路径/无重复拼接由既有单测覆盖并通过，未新增小请求端到端 Map Remote 用例。未在真实三端手工验证；实际投入未单独计量。

#### 风险与边界

- 最大风险是“放行流式但漏掉映射后目标上的规则”或重复应用 Map；必须用候选请求完整评估，并只走既有 Map 执行函数。
- 不新增请求 Header Rewrite 流式；不扩大其他大上传免缓冲场景；不改变 Map Local、脚本、断点、弱网的缓冲语义。

### WP-02B 规则能力声明与流式门控单一来源（TD-02）

**优先级** P1 ｜ **估算** 5–8 人日 ｜ **负责人** 待指定 ｜ **目标节点** 下一周期/随流式规则变更（依赖 WP-02A） ｜ **依赖** WP-02A

#### 现状

- [streaming.rs:75–121](../crates/proxy-core/src/streaming.rs#L75-L121) 的门控与各 manager 的匹配逻辑手工镜像；[request_stream.rs:100–146](../crates/proxy-core/src/request_stream.rs#L100-L146) 逐条枚举规则族；[rewrite.rs:1541–1561](../crates/proxy-core/src/rules/rewrite.rs#L1541-L1561) 按字符串 `rewrite_type` 分类，非 `body` 直接跳过。

#### 设计

1. **规则能力单一来源**：让每个规则族提供最小的能力判定，统一产出既有的响应/请求模式，不得用 `Option<Reason>` 替代现有三态。必须保留 [ResponseMode](../crates/proxy-core/src/streaming.rs#L44-L55) 的 `Passthrough` / `StreamingBodyRewrite` / `BufferForMutation` 语义与请求侧对应模式，以及各模式的 reason/测试。响应门控只组合各 manager 的结果，删除 `streaming.rs` 中复制的匹配逻辑。
2. **Rewrite 动作类型化**：在规则保存/发布边界将 `rewrite_type` 解析为枚举（以现有实际类型为准，不新增）；分类器与执行器共用分类结果，使用穷举 `match`。未知或无法解析的动作在保存/发布时拒绝；历史数据读到未知动作时按需要完整正文处理并留下结构化 trace/日志，不能默默当作 header-only。
3. **行为边界不变**：不把脚本、响应断点、整段替换改成流式；不新增流式动作；SSE / 普通响应 / h1 / h2 的已有输出保持不变。R09 的修复结果作为回归基线。

#### 测试与验收

- 对每个规则族与每个 Rewrite 动作做门控完整性表测试；新增动作未更新分类时编译或测试失败；未知动作走缓冲路径且不被记为成功执行。
- 三态 `ResponseMode` 的既有测试逐一保留：Header-only SSE 仍逐事件、JSON 字段改写仍流式、整段替换/脚本/断点仍缓冲、trailers 不变。
- `cargo test -p aiproxy-proxy-core` 通过；无新协议、无新动作。
- 验收时用原文/路径核对 `streaming.rs` 不再包含复制的各 manager 匹配条件。

**实施记录（2027-01-02，提交 `7948a9ef`）**

- **Rewrite 动作类型化**：[rules/rewrite.rs](../crates/proxy-core/src/rules/rewrite.rs) 新增 `RewriteActionType`（`Header`/`Query`/`Body`/`Redirect`，解析与 `as_str` 集中）与 `ExpandedRewriteAction`（`Known` / `Unsupported` / `Malformed`）。`expand_rewrite_actions` 不再静默丢弃畸形数组项或回退 legacy；请求/响应执行器与流式 SSE 构建器对 `Known` 做穷举匹配，未知/畸形历史动作记录 `error` trace 并输出 `rewrite_action_invalid` 告警日志，不再当作 header-only 跳过。公开 `validate_rewrite_rule_actions` 校验动作类型、payload 形态、header/query operation、body target/mode 与 redirect targetUrl；桌面 `save_rewrite_rule`、rewrite 批量更新与自动化 `build_rewrite_rule` 在写入/发布前调用，未知/畸形动作返回 `INVALID_ARGUMENT`。
- **门控单一来源**：[streaming.rs](../crates/proxy-core/src/streaming.rs) 删除本地复制的 response script 匹配，改用规则管线共用的 `response_script_rules_match`；断点继续由 `BreakpointManager::should_break` 提供，rewrite 能力由类型化分类器 `streaming_response_rewrite_kind` 提供（已知非正文动作不要求完整正文、body fields 可流式、body replace/未知/畸形历史动作强制完整缓冲），`ResponseMode` 的 `Passthrough` / `StreamingBodyRewrite` / `BufferForMutation` 三态与 reason 保持不变；请求侧保持任一请求 rewrite（含仅 Header）缓冲。同步 [API_SPEC.md](API_SPEC.md) 与 [ARCHITECTURE.md](ARCHITECTURE.md)。
- **测试与验证（2027-01-02）**：新增 `save_validation_rejects_unknown_and_malformed_rewrite_actions`、响应/请求门控动作表测试（header/query/redirect/body fields/body replace/未知 legacy/未知数组成员/畸形数组/畸形 payload）与历史未知动作 full-buffer+error trace 测试；自动化新增未知动作发布前拒绝测试。`cargo test -p aiproxy-proxy-core` → **623 passed**；`cargo test -p aiproxy-desktop --bin AIProxy` → **498 passed**；`cargo clippy -p aiproxy-proxy-core -p aiproxy-desktop --all-targets -- -D warnings` 通过；`cargo fmt`、`git diff --check` 与修改文档相对链接检查通过。既有 R09 矩阵、三态 ResponseMode、SSE/压缩回退与各规则族测试继续通过。
- **边界**：不新增动作或流式能力；保存侧现在会拒绝 payload 结构不合法的已知动作（前端契约原本已限制）；历史未知/畸形动作保持可读取但仅按完整缓冲处理并记录 error trace，不保证能执行；MCP/CLI 不经过桌面 rewrite 保存路径；未做真实 UI/MCP 端到端手工验证，未逐一复测所有规则族的真实 wire 场景（既有测试基线保持通过）。实际投入未单独计量。

#### 风险与边界

- 重构可能让原本流式的请求退回缓冲，必须用现有 SSE 测试与合成样本对比，记录变化原因，不能为了性能放宽安全判定。
- 不把 R09 的 413 场景再次改坏；WP-02A 的矩阵测试必须继续通过。

### WP-03 自动化资源枚举、注册表与模块拆分（TD-03）

**优先级** P2 ｜ **估算** 9–15 人日 ｜ **负责人** 待指定 ｜ **目标节点** 下一周期或触发时 ｜ **不再作为本周期承诺**

#### 现状

- [automation.rs](../apps/desktop/src-tauri/src/automation.rs) 约 6,900 行，校验、资产、发布、回滚、实验、三种验证模式与 HTTP 预检集中；资源类型以字符串分派（[402–414](../apps/desktop/src-tauri/src/automation.rs#L402-L414)、[567–641](../apps/desktop/src-tauri/src/automation.rs#L567-L641) 等）。
- 路线图明确暂缓扩大 Agent 写入权限，Script/DNS/Throttle/Breakpoint 在 [自动化入口](../apps/desktop/src-tauri/src/automation.rs#L4077-L4099) 仍被拒绝。当前更直接的交付阻塞是 R09、R10、R11 与证据一致性，而不是拆分此文件。

#### 处置与设计（条件启动）

- **触发条件**：新增一种自动化资源类型、需要修改发布/回滚/所有权，或 M4/M5 证据流程要求结构化资源处理时。未触发不启动专项重构。
- 启动后的第一步只做：内部 `AutomationResourceKind { Rewrite, Map }` 枚举替换字符串分派、所有权查询共用、加穷举测试；第二步才按职责移动模块（`plan` / `change` / `verification` / `resources`），保持 Tauri 公共 API 与 DB 字符串格式。
- 不新增资源类型、不改变变更集/回滚/升级状态机；模块拆分与行为修复分开提交。

#### 验收（若启动）

- 资源类型字符串只出现在 DB/协议序列化边界；新增类型时至少一处穷举 `match` 编译失败。
- 现有 automation 测试通过；表驱动覆盖每个资源类型的所有权/回滚/验证。
- `automation.rs` 作为模块根逐步收敛，具体行数目标在启动时按范围确定，不预设“必须小于 800 行”。

### WP-04 前端实时状态修复（TD-04）

#### WP-04A R10：Insights 统计新鲜度

**优先级** P0 ｜ **估算** 2–4 人日 ｜ **目标节点** 2027-01 必保 ｜ **负责人** 待指定 ｜ **依赖** 无

- 现状（实施前）：[use-insights-data.tsx:214–256](../apps/desktop/src/features/insights/use-insights-data.tsx#L214-L256) 的查询键和 `isCapturing` 只由会话 ID 签名与筛选条件决定；同一 ID 从进行中变终态时后端旧结果仍可能被使用。
- 实施方式（2027-01-01，提交 `9cb2718f`）：桌面 Insights 以当前可见的 `activeSessionSummaries` 为唯一权威，使用 `computeInsightsFromSummaries` 在约 150ms 节流下前端聚合；页面不再调用 `get_insights`，也不再有 5 秒防抖的 SQLite 后端结果接管。此前该 hook 已始终计算前端 fallback，因此没有新增聚合成本；同时覆盖仅存在于前端的 HAR 导入、未提交/失败写入的摘要，以及同一 ID 的终态与 `startedAt` 变化。`get_insights` 命令及其 SQLite 聚合保留供其他调用方使用，API 契约未改。
- 选择依据：评审要求只有能证明与可见摘要一致的后端结果才可采用；后端无法覆盖不落库的 HAR 导入，且终态写入失败时数据库与界面可见状态不同。以可见摘要为唯一来源避免引入统计版本签名或后端聚合协议，界面与列表始终一致；若以后重新引入后端结果，必须先提供针对可见摘要的一致性证明与回归。
- 验收实际结果：同一 ID pending→500 更新统计；终态写入失败后超过原 5 秒窗口仍按可见 500 摘要统计；`startedAt` 变化更新慢请求并列排序；纯抓包（10 条、1 个 500）、纯 HAR（5 条、2 个 500）、混合（15 条、3 个 500）以及 HAR 淘汰后的总数/错误数与可见集合一致；15,000 条可见上限聚合通过。测试见 [use-insights-data.test.tsx](../apps/desktop/src/features/insights/use-insights-data.test.tsx) 与 [insights.test.tsx](../apps/desktop/src/pages/insights.test.tsx)。
- 文档同步：中英文 [Insights 指南](../apps/desktop/user-guides/zh-CN/insights.md) / [English guide](../apps/desktop/user-guides/en/insights.md)、[ARCHITECTURE.md](ARCHITECTURE.md)、[API_SPEC.md](API_SPEC.md)、[PAGE_BLUEPRINTS.md](PAGE_BLUEPRINTS.md)、[ENGINEERING_GUIDELINES.md](ENGINEERING_GUIDELINES.md) 已反映可见摘要前端聚合的现状。

**实施记录（2027-01-01，提交 `9cb2718f`）**

- 改动：[use-insights-data.tsx](../apps/desktop/src/features/insights/use-insights-data.tsx) 移除 SQLite 查询与防抖/签名逻辑，始终从当前可见摘要前端聚合；[use-insights-data.test.tsx](../apps/desktop/src/features/insights/use-insights-data.test.tsx) 扩展到 11 个用例，[insights.test.tsx](../apps/desktop/src/pages/insights.test.tsx) 移除后端模拟。
- 验证：`pnpm --filter @aiproxy/desktop test src/features/insights src/pages/insights.test.tsx src/features/docs/docs-navigation.test.ts` → 4 个文件、52 个用例通过；`pnpm --filter @aiproxy/desktop typecheck` → 退出码 0；目标文件 Prettier 与 ESLint 通过。
- 边界：`get_insights` 命令及其 SQLite 聚合未改动，仍存在但当前桌面页面不调用；本次未改 Rust/MCP 聚合。页面 `showLoading` 恒为 false（不再异步等待后端统计）。实际投入未单独计量。

#### WP-04B R11：先限制重试次数止血

**优先级** P0 ｜ **估算** 0.5–1 人日 ｜ **目标节点** 2027-01 必保 ｜ **负责人** 待指定 ｜ **依赖** 无

- 现状：[use-session-detail.ts:9–15](../apps/desktop/src/features/sessions/use-session-detail.ts#L9-L15) 除 `SESSION_NOT_FOUND` 外无限重试。
- 设计（第一步）：保留 `SESSION_NOT_FOUND` 不重试，其余错误最多重试 2 次（初次 + 2 次）；改为显式计数比较，不再返回恒真。暂时接受确定性 `INTERNAL_ERROR` 会被重试两次（这是止血代价，第二步解决分类）。
- 测试：使用 `retryDelay: 0`（或假时钟）验证持续错误只发起 3 次请求；不存在时 1 次；一次短暂错误后恢复。不要在此步添加快捷的重试按钮，留到 04C。

**实施记录（2027-01-01，WP-04B 完成）**

- 改动：[use-session-detail.ts:5–17](../apps/desktop/src/features/sessions/use-session-detail.ts#L5-L17) 增加 `SESSION_DETAIL_MAX_RETRIES = 2`，详情查询对 `SESSION_NOT_FOUND` 继续不重试，其余错误最多重试 2 次（初次 + 2 次重试）。新增 [use-session-detail.test.tsx](../apps/desktop/src/features/sessions/use-session-detail.test.tsx)，覆盖持续错误最多 3 次请求后停止、不存在 1 次即失败、短暂错误后成功恢复。
- 帮助同步：[中文会话帮助:129–131](../apps/desktop/user-guides/zh-CN/sessions.md#L129-L131) 与 [English session guide:129–131](../apps/desktop/user-guides/en/sessions.md#L129-L131) 补充详情加载有限重试说明。
- 验证：`pnpm --filter @aiproxy/desktop test src/features/sessions/use-session-detail.test.tsx` → 3 passed；`pnpm --filter @aiproxy/desktop test src/features/sessions` → 47 个文件、538 个用例通过；`pnpm --filter @aiproxy/desktop typecheck` → 退出码 0；两个改动文件的 Prettier 与 ESLint 检查通过；`pnpm --filter @aiproxy/desktop test src/features/docs/docs-navigation.test.ts` → 19 passed。
- 提交引用：`21d93da40b7c69bbb4f30c49d5aa02244ca7a16a`（`fix(desktop): cap session detail query retries`）。
- 边界：只完成 R11 的限次部分；后端错误分类和整条详情手动重试仍在 WP-04C，尚未关闭 R11 的全部范围。没有修改全局 QueryClient 默认重试或后端错误码。实际投入未单独计量。

#### WP-04C R11：后端错误分类与整条详情手动重试

**优先级** P1 ｜ **估算** 3–5 人日 ｜ **目标节点** 2027-Q2 之后或下一周期（已提前完成） ｜ **负责人** 本轮已实施（AI 代理） ｜ **依赖** WP-04B

- 现状：数据库读取/查询错误与行解码错误都被映射为 `INTERNAL_ERROR`（[repository.rs:644–661](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L644-L661)、[converters.rs:225–234](../apps/desktop/src-tauri/src/bootstrap/converters.rs#L225-L234)），`DB_POISONED` 单独存在；前端无法仅凭错误码区分临时繁忙与确定性损坏。详情加载错误目前只有提示，旁边的“重试”按钮只重试延迟正文加载（[SessionInspectorWorkspace.tsx:442–456](../apps/desktop/src/features/sessions/components/SessionInspectorWorkspace.tsx#L442-L456)）。
- 设计：后端为详情读取提供稳定错误分类（建议区分：SQLite busy/locked、IO/临时读取失败、数据库毒化、行解码/结构不兼容、片段不存在；具体码在实现前与 API 规范确定并保持旧码兼容）；前端只对明确临时类重试（最多 2 次），确定性错误立即失败并提供“重新加载详情”的整条查询手动重试入口，而不是只重试正文。
- 同步 [API_SPEC.md](API_SPEC.md)、前端错误解析与测试；旧 `INTERNAL_ERROR`/`DB_POISONED` 的兼容语义明确。测试覆盖忙碌后恢复、持续解码失败无自动重试、POISONED 无重试、按钮触发整条详情重新查询、正文重试按钮仍只作用于正文。

**实施记录（2027-01-01，提交 `72424b7a`）**

- **后端分类**：新增 [bootstrap/session_detail_errors.rs](../apps/desktop/src-tauri/src/bootstrap/session_detail_errors.rs)，将详情读取/延迟内容读取错误映射为稳定错误码：`SESSION_DETAIL_BUSY`（SQLite busy/locked）、`SESSION_DETAIL_IO_ERROR`（临时 I/O）、`SESSION_DETAIL_DECODE_ERROR`（行内 JSON/列类型/结构解码失败）、`SESSION_DETAIL_FRAGMENT_NOT_FOUND`（请求的延迟正文/原始消息文件缺失）；`DB_POISONED`、`SESSION_NOT_FOUND` 保持原语义，未分类错误保留 `INTERNAL_ERROR`。[repository.rs](../apps/desktop/src-tauri/src/bootstrap/repository.rs) 的快照读取与 [converters.rs](../apps/desktop/src-tauri/src/bootstrap/converters.rs) 的行解码改用该分类；[commands/sessions.rs](../apps/desktop/src-tauri/src/commands/sessions.rs) 使延迟内容补丁可返回 I/O/片段缺失错误，并按字节一次读取生成 raw/正文补丁（避免正文文件缺失时静默返回空片段）。
- **前端策略与入口**：[packages/shared-types/src/sessions.ts](../packages/shared-types/src/sessions.ts) 新增错误码常量与 `isRetryableSessionDetailError`；[use-session-detail.ts](../apps/desktop/src/features/sessions/use-session-detail.ts) 只对 `SESSION_DETAIL_BUSY`/`SESSION_DETAIL_IO_ERROR` 自动重试最多 2 次，解码/结构错误、片段缺失、`DB_POISONED`、`SESSION_NOT_FOUND`、旧 `INTERNAL_ERROR` 及其他未知错误均首次失败即结束。详情错误 Alert 新增 **重新加载详情**（英文 **Reload detail**），由 [pages/sessions/index.tsx](../apps/desktop/src/pages/sessions/index.tsx) 的 `useSessionDetail().refetch` 触发整条详情重新查询；按需内容警告的 **重试** 仍只调用延迟内容加载。同步 [API_SPEC.md](API_SPEC.md)、[PAGE_BLUEPRINTS.md](PAGE_BLUEPRINTS.md)、中英文 [sessions.md](../apps/desktop/user-guides/zh-CN/sessions.md) 指南及 i18n 文案。
- **测试与验证（2027-01-01）**：`cargo test -p aiproxy-desktop --bin AIProxy` → **496 passed**（新增 4 个错误分类单元测试、缺失片段测试，并更新解码错误期望与 IPC 查询/毒化回归）；`cargo clippy -p aiproxy-desktop --all-targets -- -D warnings` 通过；`cargo fmt`、`git diff --check` 通过。`pnpm --filter @aiproxy/shared-types test` → **281 passed**（新增 2 个分类测试）；`pnpm --filter @aiproxy/desktop test` → **1562 passed**（详情 hook 7 项覆盖忙碌恢复/持续临时错误限次/解码、毒化、旧码与片段缺失不重试；Inspector 21 项覆盖整条详情重载与正文重试隔离；页面测试覆盖 `refetch` 接线）；shared-types 与 desktop `typecheck` 通过；改动文件 Prettier/ESLint 通过；`node scripts/check-api-contract.mjs` 与文档相对链接检查通过。
- **边界**：分类验证使用构造的 `DbError`/SQLite 错误码与前端命令 mock，未做真实文件锁 `SQLITE_BUSY` 的跨进程集成测试，也未在真实桌面 UI 手工触发各错误态；未修改全局 QueryClient 默认重试或后端其他命令错误码；`SESSION_DETAIL_IO_ERROR` 对非 `NotFound` 的文件 I/O 归类为临时错误，持续失败仍受最多 2 次重试限制。实际投入未单独计量。

#### WP-04D R15：加密隧道批量更新

**优先级** P1 ｜ **估算** 2–4 人日 ｜ **目标节点** 本周期可延期（低容量版不承诺） ｜ **负责人** 待指定 ｜ **依赖** 无

- 现状：[use-session-events.ts:208–217](../apps/desktop/src/features/sessions/use-session-events.ts#L208-L217) 逐条调用 store；会话已有批量入口 [session-container.store.ts:152–156](../apps/desktop/src/features/sessions/session-container.store.ts#L152-L156)，隧道没有。
- 设计：新增 `upsertEncryptedTunnels(batch)`（及必要的批量移除），每批只复制一次映射/索引，保留现有终态与字节数单调规则；更新派生缓存时不得使未变化的 `activeSessionSummaries` 引用失效。测试覆盖重复进度、终态、迟到更新、批内去重与清空竞争。

**实施记录（2027-01-01，提交 `7db2eefa`）**

- 改动：[session-containers.helpers.ts](../apps/desktop/src/features/sessions/session-containers.helpers.ts) 新增 `upsertEncryptedTunnelSummaries` 批量合并（复制一次映射、保留终态与字节单调、跳过已移除条目）；[session-container.store.ts](../apps/desktop/src/features/sessions/session-container.store.ts) 新增批量 action，并将 `deriveActiveData` 的会话缓存与隧道缓存拆开，隧道单独变化不再让 `activeSessionSummaries` 失效；[use-session-events.ts](../apps/desktop/src/features/sessions/use-session-events.ts) 的 flush 改为一次批量 store 更新。
- 测试：[session-container.encrypted.test.ts](../apps/desktop/src/features/sessions/session-container.encrypted.test.ts) 覆盖重复进度/终态/迟到更新、单次 store 更新与会话派生引用稳定；[use-session-events.test.tsx](../apps/desktop/src/features/sessions/use-session-events.test.tsx) 覆盖同一 100ms flush 内多事件合并为一次 store 更新。
- 验证：`pnpm --filter @aiproxy/desktop test src/features/sessions/session-container.encrypted.test.ts src/features/sessions/use-session-events.test.tsx src/features/sessions/session-container.store.test.ts` → 3 个文件、69 个用例通过；`pnpm --filter @aiproxy/desktop typecheck` → 退出码 0；改动文件 Prettier 与 ESLint 通过。实际投入未单独计量。

#### 关于跨视图事件序号（从本工作包移出）

当前 [list_sessions](../apps/desktop/src-tauri/src/commands/sessions.rs#L192-L213) 与 [list_encrypted_tunnels](../apps/desktop/src-tauri/src/commands/sessions.rs#L214) 返回数组，[session-upsert](../apps/desktop/src-tauri/src/bootstrap/events.rs#L12-L14) 与 [encrypted-tunnel-upsert](../apps/desktop/src-tauri/src/bootstrap/events.rs#L107-L112) 直接发送摘要，没有统一 epoch 或事件序号；完成序号只适用于已持久化完成记录。v1.0 的 `useLiveBatches` 无法单靠前端实现严格的全序保证。严格事件序号需要 Rust、共享类型与前端一起改，作为**独立候选工作包（MB-06）**评估，不在本周期实现；本周期只允许不承诺后端全序的前端本地批次整理。

### WP-05 存储治理

#### WP-05A 版本化迁移与不依赖 AppState 的代理恢复

**优先级** P0 ｜ **估算** 4–7 人日 ｜ **负责人** 待指定 ｜ **目标节点** 2027-02 必保（R09 收尾之后） ｜ **依赖** 无（首个新 schema 前完成）

**现状**

- [schema.rs:532–534](../crates/db/src/schema.rs#L532-L534) 的 `run_migrations` 每次可写打开都执行基础建表与二十多个幂等加列探测，没有版本号；只读 MCP 依赖 [connection.rs:100–120](../crates/db/src/connection.rs#L100-L120) 的逐项能力探测。
- 历史迁移不是单事务：包括多次建表/加列/索引创建、规则 trace 外键重建（[schema.rs:820 起](../crates/db/src/schema.rs#L820) 会临时关闭外键并自建事务）、完成记录回填（[session_completion.rs:170–225](../crates/db/src/session_completion.rs#L170-L225) 自建事务）。不能在外面再套一个事务把它们变成原子操作。
- 已有测试如 [schema.rs:1571 起](../crates/db/src/schema.rs#L1571) 是先执行迁移再手工重建旧表并再次迁移；加入版本号后会跳过历史迁移，夹具必须适配，不能简单要求“全部旧测试原样通过”。

**设计**

1. 用 `PRAGMA user_version` 作为数据库 schema 版本（若审计需要可在版本迁移中加记录表）。当前历史 schema 记为版本 1；`CURRENT_SCHEMA_VERSION` 在 `schema.rs` 定义。
2. **0 → 1 是历史基线初始化，不是单事务迁移**：
   - 新库：运行当前建表与历史步骤，成功后写入 1；失败时版本仍为 0，下次启动可重入继续完成。
   - 旧库（版本 0）：执行同样的可重入基线步骤，全部成功后才写入 1。允许多个独立步骤分步完成；失败后可能留下可再入的部分结果，这是该路径的既定语义，**不承诺回滚全部已执行步骤**，但必须保证再次打开能继续且不破坏已有数据。
   - 对每一步明确幂等前提（重复列、重复索引、完成记录回填、外键重建等），以失败注入后重开继续的测试证明可恢复。
3. **1 → N 才是严格版本化迁移**：每个待应用版本由运行器开启一个事务，在同一事务内执行数据变更与版本号更新；版本迁移函数必须接受运行器传入的事务，不得自行另开事务。新库在一次打开中先完成基线初始化，再继续应用所有待应用版本直到 `CURRENT_SCHEMA_VERSION`，不能停在 1。
4. 只读打开（MCP）继续保留能力探测；增加版本与“schema 较新”标记。可写打开发现版本大于 `CURRENT_SCHEMA_VERSION` 时拒绝并返回结构化错误（新增明确错误码，写入 API 契约测试），避免旧程序写新库。
5. 同步迁移测试夹具：历史外键重建/重复行/完成回填等测试要显式选择“运行基线步骤并盖版本 1”或“在指定版本上运行下一迁移”，不能依赖版本 0 的重复执行。
6. **数据库打不开时的系统代理恢复（复用现有快照路径与生命周期）**：
   - 当前启动顺序：先取得数据目录所有权（[main.rs:364](../apps/desktop/src-tauri/src/main.rs#L364)），再调用 `initialize_app_state`（[main.rs:375](../apps/desktop/src-tauri/src/main.rs#L375)，其中 [DB 打开](../apps/desktop/src-tauri/src/main.rs#L88) 失败会返回错误），系统代理恢复位于其后（[main.rs:411](../apps/desktop/src-tauri/src/main.rs#L411)）。若数据库迁移失败或版本过新导致拒绝打开，现有恢复无法执行。
   - **路径必须一致**：项目存在两个目录解析入口——SQLite 使用 `dirs::data_dir()/aiproxy`（[connection.rs:60](../crates/db/src/connection.rs#L60)），系统代理快照使用 `app.path().app_data_dir()`（[system_proxy_recovery.rs:443](../apps/desktop/src-tauri/src/system_proxy_recovery.rs#L443)）。独立恢复必须复用 `system_proxy_recovery` 的路径解析，不得使用 SQLite 目录；将快照路径解析、元数据校验和平台 backend 调用提取为不依赖 `AppState` 的共享函数。
   - **所有权先于恢复**：只有取得实例与数据目录所有权（`DesktopOwner`）后才允许执行恢复，第二实例不得恢复。独立入口不打开或迁移数据库、不依赖工作区加载，但**不得绕过**现有平台/版本/时间/失效标记校验和恢复后的成功清理语义：恢复成功后沿用删除快照及删除失败时写失效标记的机制（[clear_pending_snapshot_at:255](../apps/desktop/src-tauri/src/system_proxy_recovery.rs#L255)），失败保留快照，并记录结构化日志，随后继续向上报告原来的数据库错误。
   - 测试使用模拟平台 backend 与真实路径解析、数据目录快照，注入数据库打开失败/迁移失败/版本过新、未取得所有权与第二实例；断言路径与现有 `recovery_file_path` 相同、恢复被调用（或按所有权被拒绝）且数据库错误仍被报告；覆盖无快照、损坏快照、平台/时间/版本不匹配、失效标记时不修改系统设置；恢复成功后清理/失效标记沿用既有逻辑。真实三端系统代理验证仍按发布清单人工执行。

**验收**

- 新库一次打开到最新版本；重复打开不重放；旧库升级后数据与正文引用不变；0→1 失败后重开可继续，1→N 失败后版本不变且该版本数据回滚。
- 旧规则外键迁移测试等历史测试在新版本机制下仍有等价覆盖（显式运行基线步骤或迁移版本），不是删除或跳过测试。
- 可写打开未来版本库被拒绝；只读打开旧库/新库仍可用并报告能力；模拟数据库失败时，恢复入口使用与现有 `recovery_file_path` 相同的 `app_data_dir` 路径、只在取得所有权后执行，并沿用既有校验/删除/失效标记；无快照、损坏快照、第二实例与所有权缺失均有测试。
- `cargo test -p aiproxy-db -p aiproxy-capture-store` 等按影响范围通过；实际结果记录后再改状态。

**实施记录（2027-01-01，提交 `0834bc10`）**

- **数据库版本化**：[schema.rs](../crates/db/src/schema.rs) 定义 `CURRENT_SCHEMA_VERSION = 1`；`run_migrations` 读取 `PRAGMA user_version`，版本 0 执行冻结的历史基线（建表、时间线索引、幂等加列、去重/唯一索引、规则 trace 外键重建、完成记录回填）且仅在全部成功后写入 1；1→N 运行器逐版本在单个事务内执行迁移函数并写入版本号，缺失/乱序版本失败。`open_database_in` 在启用 WAL 或执行 DDL 前拒绝 `user_version > CURRENT_SCHEMA_VERSION`（新增 `DbError::SchemaTooNew`，不改写未来库）；MCP 只读探测通过 [connection.rs](../crates/db/src/connection.rs) 的 `inspect_schema_version` 报告版本/较新标记，[context.rs](../crates/mcp-server/src/context.rs)/[protocol.rs](../crates/mcp-server/src/protocol.rs) 输出 `databaseSchemaVersion`、`supportedDatabaseSchemaVersion`、`schemaNewer` 与 `SCHEMA_TOO_NEW`；历史外键/加列/完成回填夹具在重放基线前显式重置 `user_version=0`，保留等价覆盖。
- **数据库失败时的代理恢复**：[system_proxy_recovery.rs](../apps/desktop/src-tauri/src/system_proxy_recovery.rs) 抽出不依赖 `AppState` 的共享恢复核心（读取、元数据校验、平台 restore、结构化日志与错误分类），正常启动与独立恢复共用同一套清理/失效标记逻辑；独立入口使用 `recovery_file_path_in(app_data_dir)` 生成的同一快照路径，不打开或迁移数据库。[main.rs](../apps/desktop/src-tauri/src/main.rs) 在 `DesktopOwner` 已取得并管理后调用 `initialize_app_state_or_recover`：初始化失败先执行独立恢复，再原样返回原数据库错误；成功启动不重复恢复，无所有权时不初始化也不恢复。
- **测试与文档**：新增基线失败注入后同连接重试与关闭重开继续、旧库升级保留正文引用、版本号连续性/缺失、新库一次完成基线+合成 v2/v3、1→N 失败回滚/前序版本保留、重复打开跳过历史步骤、未来库只读/可写行为与未切换 WAL、旧版只读探测；桌面恢复模块新增 app_data_dir 与 SQLite 目录隔离、无/损坏/backend 失败/成功清理及所有权与三类数据库错误注入测试。同步 [API_SPEC.md](API_SPEC.md)、[ARCHITECTURE.md](ARCHITECTURE.md)、[SYSTEM_PROXY.md](SYSTEM_PROXY.md)、[MCP_AGENT_SKILL_ARCHITECTURE.md](MCP_AGENT_SKILL_ARCHITECTURE.md)。
- **实际验证（2027-01-01）**：`cargo test -p aiproxy-db -p aiproxy-capture-store` → db **198 passed, 1 existing ignored** + 1 doctest、capture-store **4 passed**；`cargo test -p aiproxy-mcp` → 238 passed（lib 155、protobuf 23、session_completion_wait 9、session_field_search 11、tools 40）；`cargo test -p aiproxy-capture` → 24 passed；`cargo test -p aiproxy-desktop --bin AIProxy` → **491 passed**；`cargo clippy -p aiproxy-db -p aiproxy-capture-store -p aiproxy-mcp -p aiproxy-capture -p aiproxy-desktop --all-targets -- -D warnings` 通过；`cargo fmt` 已运行；修改文档相对链接检查与 `git diff --check` 通过。为避免覆盖本机正在运行的 legacy `aiproxy-mcp.exe` sidecar，桌面/跨包测试在独立 `CARGO_TARGET_DIR` 运行，未停止这些进程。
- **覆盖边界**：0→1 基线按设计为独立步骤、不承诺整体回滚，失败后可能留下已建表/列/索引或已回填完成记录；已验证版本保持 0 且再次打开可继续，不宣称跨步骤原子性；1→N 仅合成 v2/v3 测试，当前生产 `CURRENT_SCHEMA_VERSION=1` 尚无真实 1→N 迁移。数据库不可用时的代理恢复使用模拟平台 backend、真实临时 `app_data_dir` 与注入的数据库错误（另由 db 测试覆盖真实未来版本/迁移/打开错误），未在真实 Windows/macOS/Linux 系统代理上手工触发该失败分支；真实三端验证仍按发布清单执行。未执行完整 workspace 全量测试，仅验证受影响包。

#### WP-05B 数据库与正文引用的一致提交（R12 / 失败可见性 / 不可变正文）

**优先级** P0 ｜ **状态** 设计与测试基线已冻结，生产实现未开始 ｜ **实现负责人** 待指定 ｜ **估算** 原设计 2–3 人日，原实现 6–11 人日待重估 ｜ **依赖** WP-05A 同库测试、第 4 节容量门与另行批准

> **2027-01-02 冻结**。以 [WP-05B 设计文档](WP-05B_CONSISTENT_COMMIT_DESIGN.md) 为实施与验收依据。第六轮评审通过，采纳 [§6 的全部 36 项决定](WP-05B_CONSISTENT_COMMIT_DESIGN.md#6-已采纳的设计决定)。[§4 的 69 项测试矩阵](WP-05B_CONSISTENT_COMMIT_DESIGN.md#4-冻结测试基线)及各分支均待执行。本节保留治理摘要，生产启用须满足[设计 §5](WP-05B_CONSISTENT_COMMIT_DESIGN.md#5-迁移与生产启用门槛)。

**进展记录**

- 2027-01-01 提交初稿 `23e3453c` 与约束修订 `9a301213`。本次冻结以 `dev` 的 `a9c3de89` 和后续第四至第六轮文档修订为准。
- 已明确同批多次写入、失败回退、容量与淘汰、清空代次及连续双回滚的处理，覆盖桌面全部入口、独立抓包、Inspector、跨进程读者及升级回退。
- 本次仅冻结设计与验收条件。生产写入器、数据库 schema、事件与 API 均未切换。R12 仍未修复、未验收。

**范围与命名**

本包目标应称为“**数据库与正文引用的一致提交**”，不是“完整证据原子性”。捕获预算降级可能丢弃正文、规则 trace、trailers 或 Header（[capture_budget.rs:1069](../crates/proxy-core/src/capture_budget.rs#L1069)），因此“提交成功”只表示事务状态一致，**不等于正文完整、规则追踪完整或适用于所有断言**。捕获覆盖度由既有预算状态与验证层判断，本包不改变，也不把这些状态包装为完整性保证。

**现状**

- 桌面批量持久化在 [repository.rs:948–1005](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L948-L1005) 对每个会话调用 `upsert_session`（每次独立提交，见 [sessions.rs:79–91](../crates/db/src/sessions.rs#L79-L91)），规则 trace 由各自事务写入；完成记录不一定与 trace 同提交。
- 正文文件在数据库写入之前外置（[capture-store/lib.rs:284–292](../crates/capture-store/src/lib.rs#L284-L292)、桌面 [repository.rs:962–974](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L962-L974)），文件路径固定为 `<session_id>/<kind>.body` 并原子替换（[body_store.rs:68–70](../crates/db/src/body_store.rs#L68-L70)、[588 起](../crates/db/src/body_store.rs#L588)）。SQLite 回滚不能恢复已被替换的外部文件，同路径也无法靠孤儿清理修复“旧记录引用新内容”。
- 写入失败时的可见性有刻意设计：`committed` 为真才刷新缓存，否则 [remember_failed_write](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L995-L1013)，让数据库仍为 pending 时桌面能读到最新终态详情、但不产生完成记录。对应测试 [failed_terminal_write_serves_the_same_latest_detail_for_cold_and_warm_reads](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L2389-L2423) 必须保留其意图。
- 已完成会话允许再次写入，完成触发器只在不存在时新增序号（[session_completion.rs:202](../crates/db/src/session_completion.rs#L202)）；再次 upsert 保留原完成序号有测试（[session_completion.rs:436](../crates/db/src/session_completion.rs#L436)）。因此“终态写入失败 = 无完成记录”只适用于此前没有成功终态的会话，必须区分 Terminal 再更新失败。
- 同批 Pending → Terminal 的[常规路径](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L2541-L2562)发布两次摘要，[淘汰失败恢复](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L2505-L2535)只发布一次终态摘要。两者均只发布一次完成通知。分别按 ST-10 与 DB-15 保留回归断言。
- 独立抓包通过 [capture_runs::upsert_run_session](../crates/db/src/capture_runs.rs#L140-L151) 在同一事务内写入归属与证据，失败向上传播并影响运行状态；不能套用桌面“单条失败、其余继续”的策略。
- 正文读取是跨进程、两步进行的：MCP/CLI 先从数据库取得引用，再在后续阶段打开文件（[body.rs:2160–2215](../crates/mcp-server/src/tools/body.rs#L2160-L2215)、[verify.rs](../crates/capture-cli/src/verify.rs)）。桌面进程的内存 pinned 集合无法感知另一个进程已经取得但尚未打开的旧路径。

**设计一 · 数据库事务、失败可见性与错误分类**

- `aiproxy-db` 负责批量事务编排、保存点、错误分类、完成记录与版本、Script / Rewrite / Map / Throttle trace 写入。`capture-store` 仅负责领域对象与行的转换和结果映射。桌面每批最多 50 个快照共用一个外层事务，每个槽位独立使用一个 `SAVEPOINT`，同 ID 的 Pending 和 Terminal 分别占用槽位。单条入口按批大小 1 委托同一写入器。独立抓包仍将运行归属与规则干预证据同事务写入。
- **保存点不能隔离所有错误**：
  1. 仅可隔离的单条记录错误（约束/校验/可恢复的编码错误等，且外层事务仍有效）回滚该条 `SAVEPOINT`，其余条目继续；
  2. 磁盘满、数据库 I/O 错误、连接失效、外层事务失效等连接/事务级错误必须终止整批并回滚，不能继续提交其余条目；
  3. `SAVEPOINT` 回滚本身失败必须放弃整批；
   4. 外层提交失败或遇到未分类错误时，整批失败，不得出现半提交完成记录。
- 已接受提交前崩溃可能丢失整批快照的风险，不引入后台重放或补偿。
- 以下摘录 ST-01 至 ST-09。桌面场景默认容量充足且失败回退可留存。完整断言以冻结矩阵为准，含同批多槽位 ST-10 至 ST-14、容量竞争 DB-15 / DB-16 和回退不可用 VER-12。

  | 原状态 | 本次写入 | 本次结果 | 数据库完成记录/旧证据 | 完成事件 | 说明 |
  | --- | --- | --- | --- | --- | --- |
  | 不存在 | Pending | 成功 | 无 | 不发布 | 可见，不是正式完成证据 |
  | 不存在 | Terminal | 成功 | 新增 | 发布 | 可验证终态 |
  | Pending | Terminal | 成功 | 新增 | 发布 | 可验证终态 |
  | Pending | Terminal | 失败 | 无 | 不发布 | 保留数据库旧 pending 与有界失败缓存最新详情；不是正式证据 |
  | Terminal | Terminal 更新 | 成功 | 保持既有序号，旧证据被本次已提交更新替代 | **保持现状**：沿用原序号再次发出完成通知（[bootstrap/mod.rs:1490–1499](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L1490-L1499) 对 `Some(sequence)` 即发出；本包用测试锁定，不擅自改变） | 数据库是新版本 |
  | Terminal | Terminal 更新 | 失败 | **保留旧完成记录与旧证据** | 不发布本次完成事件 | 桌面失败缓存可显示本次新摘要/正文，但自动化读取的仍是旧已提交证据；界面不得把失败更新当正式证据 |
  | 不存在/Pending | Pending + Terminal 同批 | 外层提交失败 | 保持批前状态 | 不发布 | 最终可见详情为未提交回退 |
  | Terminal 已存在 | 通过校验的 Terminal 更新 | 外层提交失败 | 保留旧完成记录与旧证据 | 不发布 | 失败回退。倒序 Pending 按 DB-02 拒绝，不产生回退 |
  | 任意 | CLI 写入失败 | 失败 | 整次写入按现有事务语义失败并影响运行状态 | 否 | 不能套用桌面的单条继续策略 |

  **核心措辞**：失败写入不得新增完成记录，不得修改或删除此前已经提交的有效完成记录与对应证据，也不得把本次失败更新当作新的正式证据。
- 每批每个最终保留的 ID 仅按最后一次成功提交的终态发布一次完成通知。若同批较早终态成功而最后槽位失败，先通知已提交版本，再发布失败明细。外层回滚不得删除批前证据。按 DB-16 优先放弃仅失败且超出容量的新增 ID，未保留项不发摘要、完成或明细事件。
- CLI 失败继续向上传播并影响运行状态；R02 的 `RULE_INTERVENTION` / `RULE_EVIDENCE_UNAVAILABLE` 不退化。

**设计二 · 正文文件：第一阶段采用不可变版本路径，不做运行时 GC**

1. **新路径不复用**：新写入的正文文件使用带唯一版本的文件路径（例如 `<session_id>/<kind>-<unique-version>.body`），不得覆盖仍可能被引用的文件。既有 `<kind>.body` 保持只读兼容；旧数据不迁移重写。
2. **写入顺序**。先发布不覆盖旧版本的新文件，再提交引用该路径的数据库事务。回滚后保留的会话可从有界失败缓存读取新文件。仅失败且因容量未保留的新增 ID 须先确认无行，再按可信归属清理目录。
3. **第一阶段不做运行时版本文件回收**：数据库提交新版本后，旧版本文件仍保留在同一会话目录，直到该会话被成功淘汰、用户删除/清空、或桌面启动/退出清理时随会话目录删除。不在后台按“无数据库引用”删除旧版本，因此不需要跨进程读者保护、宽限期或内存 pinned 集合。Headless 运行目录按其独立生命周期治理，不与桌面混用。
4. **跨进程安全性**：正常版本替换期间，已取得旧引用的 MCP/CLI 读者仍能打开并读到一致的旧版本；显式删除/清空/淘汰仍遵循既有生命周期契约，本包不新增会阻止用户主动删除数据的保护。
5. **磁盘增长与后续**：同一会话的重复更新会增加保留的版本文件。实现前必须用合成长时间运行测量/估算最坏样本的增量，并记录结果；如磁盘占用不可接受，另立“跨进程读者保护或重试协议”的设计评审与实现，仍不在本包引入运行时 GC。

**设计三 · 完成序号、证据内容版本与最新可见详情状态**

现有 `session-completed` 只携带 `sessionId` 与 `sequence`（[events.rs:31–38](../apps/desktop/src-tauri/src/bootstrap/events.rs#L31-L38)）；重复更新已完成会话不生成新序号。前端完成状态只接受更大的序号（[session-completion.store.ts:38](../apps/desktop/src/hooks/protobuf/session-completion.store.ts#L38)），Protobuf 查询把完成序号作为内容版本（[use-protobuf-queries.ts:260](../apps/desktop/src/hooks/protobuf/use-protobuf-queries.ts#L260)），会话事件只在 pending→terminal 时刷新详情（[use-session-events.ts:189](../apps/desktop/src/features/sessions/use-session-events.ts#L189)）。因此 Terminal 再次提交成功或失败时，正文与离线解码可能错配。WP-05B 已冻结以下机制，保留现有 MCP 水位语义。

- `completionSequence` 表示首次完成顺序。重复终态提交沿用原 `sequence`，更高的内容版本仍触发刷新。
- **证据内容版本**。Schema v2 新增 `session_completions.content_version INTEGER NOT NULL DEFAULT 1`。旧记录和首次完成取 1。后续每个外层事务对有成功终态的每个 ID 只递增一次，同批多个成功终态共享版本。完成通知和完成列表携带 `contentVersion` 与 `sessionEpoch`。
- **可见详情**。`visibleRevision` 标识进程内最新可见快照。`evidenceState` 区分已提交与未提交，分别使用 `evidenceContentVersion` 和 `baseContentVersion`。失败回退不可用时发布 `session-detail-updated` 的 `unavailable` 状态。Protobuf 与 Automation 只展示版本匹配的正式证据。
- **清空与事件**。`sessionEvidenceVersioning` 协商新契约。用 `clearId` 区分尝试，仅提交时推进 `sessionEpoch`。同一 `baseEpoch` 下连续清空保留最早未决回滚基准，只由最新窗口核对后恢复，按 VER-15、VER-17、VER-18 验收。

**生产启用门槛（不新增工作包）**

- 数据库事务与不可变正文文件可以拆 PR 开发、独立测试，但**任何会扩大现有事务回滚范围的生产写入路径**（例如把 trace 写入纳入会话 `SAVEPOINT` 后，正文仍使用固定路径覆盖）必须在不可变正文引用安全方案和测试通过后才允许启用。
- Schema v2 迁移与功能启用分别评审。v2 须迁除 `script_runs.rule_id` 规则外键，保留会话外键、entries、索引及历史 trace。验证所有可写路径维护版本、旧写者隔离和成套备份恢复，覆盖 DB-10、DB-14、VER-04、MIG-01 和 MIG-02。
- 在设计 §5 的各项门槛满足前保持默认关闭。正文安全方案延期时不得提前切换数据库事务。启用时一次性切换完整路径。第一阶段不批准运行时版本文件 GC。

**测试与验收**

- **数据库层**：50 条满批 1 次外层提交；可隔离单条错误只回滚该条、其余提交；磁盘满/I/O/事务失效类错误终止整批；保存点回滚失败与外层提交失败整批失败；完成记录与 trace 同事务可见。
- **终态矩阵**。仅成功提交的终态产生完成记录或推进版本。失败槽位不发布完成事件，旧证据保留。按 ST-01 至 ST-14 验证同批顺序和冷、热读回退，按 DB-15 与 DB-16 验证满容量、删除故障及通知次数。
- **文件层**：同 ID 重写 + `SAVEPOINT` 回滚后旧记录仍读到旧文件内容；外层提交失败不破坏旧引用；文件已写未提交后崩溃，已提交旧记录仍可读；提交后旧版本仍保留，不出现“提交后旧路径消失”；显式删除/清空/淘汰仍按既有契约清理会话目录；旧 `<kind>.body` 仍可读。
- **跨进程**：两个独立进程（独立 DB 连接/进程边界）用确定性同步验证：读者先取得旧文件引用并暂停，写入者提交新版本，读者恢复后仍能读到一致的旧版本；不依赖“等待若干毫秒”。同时确认本包代码路径没有在提交后主动删除旧版本的 GC。
- **磁盘**：重复更新同一会话的版本文件增长有测量记录；Headless 运行目录的安全回收时机另行定义，不在桌面逻辑中复用。
- **证据内容版本与可见状态**：打开 Inspector 后，同 ID 终态再次成功提交，正文和 Protobuf 解码更新到新版本、不保留旧解码；同 ID 终态再次提交失败，界面不把未提交正文与旧的正式解码结果混为一致证据，自动化读取仍是旧已提交证据；相同完成序号的重复更新不改变 MCP 完成水位，但已提交内容变化必须使详情与解缓存失效。该验收与 `completionSequence` 语义分开断言。
- **边界声明**：完成时只能宣称“数据库与正文引用的一致提交”（并单独记录捕获覆盖度状态）；不得宣称“完整证据原子性”。同步 [ARCHITECTURE.md](ARCHITECTURE.md#L355-L359)、[API 规范](API_SPEC.md) 与 [R12](CODE_REVIEW_v0.21.1.md#L201-L205) 状态。

**风险与边界**

- 写锁影响须实测。按 1、10、50 个快照记录事务数、同进程锁等待、独立连接等待与 P95 查询延迟，再决定生产批大小或提交节流。
- 规则删除与脚本 trace 写入的竞争纳入 DB-10，在终态提交前、提交后分别删除规则。迁移与回归验收未通过时禁止启用新写入器。
- 捕获覆盖度与事务原子性不是同一件事：预算降级后的已提交会话仍可能正文/追踪不完整，本包不改变捕获预算；验证层继续按覆盖与原因判断。
- 版本文件在会话生命周期内只增不减是第一阶段的有意取舍；磁盘增长必须测量，后续是否引入运行时 GC 另行批准。
- 本包不包含跨启动会话保留、临时抓包自动清理或 M4 案例存储设计。

#### WP-05C 正文落盘口径（R13）

**优先级** P1 ｜ **估算** 2–4 人日 ｜ **目标节点** 2027-Q2 或下一周期（WP-05B 之后） ｜ **负责人** 待指定 ｜ **依赖** WP-05B 的引用/落盘改动

- 保留“传输大小”用于统计与展示；外置文件与详情延迟加载改用解码后实际驻留字节（或经验证的等价估算）。
- 旧数据不重写、不重算存储形式；读取路径继续兼容旧引用与 WP-05B 的新版本路径。
- 测试：压缩前后跨 64 KiB 与 256 KiB 边界（含恰好等于边界）；文本与二进制；核对 `sizeBytes` 统计、首次详情载荷与延迟回读完整性；`cargo test -p aiproxy-db -p aiproxy-capture-store -p aiproxy-proxy-core` 与桌面 bootstrap 测试通过。

### WP-06 契约与文档门禁（TD-06）

**优先级** P0（已知漂移）/ P1（扩展检查） ｜ **估算** 5.5–8 人日（文档 0.5–1 + 契约 5–7，不重复计） ｜ **负责人** 待指定 ｜ **目标节点** 文档 2027-01 必保；契约部分下一周期（低容量版不承诺）

#### 已确认文档漂移（先修）

- [ARCHITECTURE.md 的批量持久化说明](ARCHITECTURE.md#L358) 已在 WP-06 文档修订中纠正。现行桌面写入仍逐条提交，WP-05B 的单外层事务设计已冻结，尚未实施。
- [HEADLESS_ENHANCEMENT_PLAN.md:16](HEADLESS_ENHANCEMENT_PLAN.md#L16) 仍写“控制待做”，同文 [42–48 行](HEADLESS_ENHANCEMENT_PLAN.md#L42-L48) 已记录实现。
- [PROTOBUF_GRPC_DECODE_PLAN.md:5](PROTOBUF_GRPC_DECODE_PLAN.md#L5) 仍写“当前状态为计划”，同文已列多项“已实现”。
- 文档修正不等大改造；先让现行规范可信。计划类文档加状态头（计划/进行中/已交付范围/历史、更新日期、基线），在 [docs/README.md](README.md) 登记；本文件已在索引中。

**实施记录（2027-01-01，文档部分完成）**

- 改动：修正 [ARCHITECTURE.md](ARCHITECTURE.md#L358) 的批量事务描述、[HEADLESS_ENHANCEMENT_PLAN.md](HEADLESS_ENHANCEMENT_PLAN.md#L16) 的控制状态、[PROTOBUF_GRPC_DECODE_PLAN.md](PROTOBUF_GRPC_DECODE_PLAN.md#L5) 的“计划”状态，并同步 [docs/README.md](README.md) 的 Headless 索引说明。
- 验证：四个文档的相对链接检查通过；`git diff --check` 通过；纯文档更正，未运行 Rust/前端构建测试。
- 提交：`d27a4b34`（`docs: correct implementation status drift`）。
- 边界：仅 WP-06 文档漂移部分；契约检查扩展（AST、MCP 清单、能力/DTO 夹具、反向文档豁免）尚未开始，仍按下一周期/容量安排。

#### 契约检查的实际扩展

1. **前端命令调用**：不能只匹配 `invoke("...")`。存在 `invoke<unknown>("...")`（当前静态统计约 104 处）与先定义 `const command` 再调用的写法（[files.ts:12–16](../apps/desktop/src/services/commands/files.ts#L12-L16)）。用 TypeScript AST（仓库已有 TypeScript）提取 `invoke`/命令封装中的命令名，或要求命令名集中在可静态枚举的声明中再由脚本校验；与 `generate_handler![]` 注册集合比对，未注册调用让 CI 失败。禁止以正则只匹配直接字面量而给出虚假的“全部覆盖”。
2. **MCP 工具与模式**：不只两个集合。需要把 `HEADLESS_TOOLS`、`PROTOBUF_EXTENDED_READ_TOOLS`、[HEADLESS_CONTROL_TOOLS](../crates/mcp-server/src/tools/headless.rs#L10-L16) 与工具注册表、文档工具列表一起校验，并在测试中覆盖运行模式（headless/desktop）与所需权限决定的可见性/可调用性；不能只看名称存在。
3. **权限与能力**：`AgentCapability` / `ControlOperation` 的 Rust 定义与前端元数据用共享夹具或后端只读目录保持集合一致；覆盖权限、headless 分类与危险确认元数据，不只数量。
4. **DTO 对等覆盖补齐（不是重做）**：
   - `SessionDetail` 已有基础对等：Rust [commands/sessions.rs:604](../apps/desktop/src-tauri/src/commands/sessions.rs#L604) 序列化测试与 TS [contract.test.ts:194](../packages/shared-types/src/contract.test.ts#L194) 共用 `session-detail.json` 与 `session-detail-with-failure.json`。
   - 这两份共享夹具当前只覆盖 id、cookies、queryParams、requestHeaders、responseHeaders、summary 与 failure。**未出现在夹具中、需要逐项核对或新增对等覆盖的字段**包括：`requestBody`/`responseBody`（含延迟/二进制形状）、内容补丁载荷（`SessionDetailContentPatchPayload` 及其中正文补丁）、`rawRequest`/`rawRequestHead`/`rawResponse`/`rawResponseHead` 与对应 `*Deferred`、四类 trace、`timing`/`timingSource`、`trailers`、`h2StreamId`、`viaUpstreamProxy`、`clientAddress`、`serverIp`、TLS 字段。部分字段已有独立 Rust/TS 测试，实现前应列出“已有独立测试”与“真正缺口”，只为缺口补夹具。
   - `automation-changed` 当前 `serde_json::json!` 组装且无命名 DTO，[contract_parity_tests.rs:12–19](../apps/desktop/src-tauri/src/contract_parity_tests.rs#L12-L19) 已注明是 TS-only；应新增命名 Rust DTO 并对等测试，或在 Rust 侧为构造函数补字段级断言并保留豁免原因，不能笼统称为“缺少 DTO”。
5. 不把大段 MCP 工具说明搬进测试；脚本只做稳定名称、集合与权限元数据的机械检查；字段形状靠共享夹具与对等测试。
6. **反向文档检查的豁免机制**：现有 [check-api-contract.mjs:218–225](../scripts/check-api-contract.mjs#L218-L225) 把“文档存在、代码未注册”的命令作为警告。扩展后必须在 `API_SPEC.md` 用显式、可机械识别的状态标注区分四类：已交付（必须注册）、已移除（必须有移除标记）、仅计划、历史协议记录；只有“已交付或未标注且未注册”才失败，已移除缺少标记也失败；仅计划与历史记录保持非失败并在评审中复核，避免大量误报。

#### 验收

- 三处已知漂移已修正，且不再出现同文互相矛盾的状态描述；新增/更新计划文档带状态头。
- 删除一个已注册命令但未更新文档、前端调用未注册命令、MCP 工具在三个清单/注册表/文档间不一致、可见性测试漏测运行模式、共享夹具字段改名时，CI/测试能失败。
- SessionDetail 对等覆盖清单列出“已有独立测试”与“缺口”；缺口补齐后，字段改名/增删在 Rust 或 TS 至少一侧失败。CLI 报告与共享断言脱敏边界由 WP-01A 的测试保证。
- 反向文档检查按“已交付/已移除/仅计划/历史协议记录”显式状态处理：未注册但仅计划或历史记录的命令不会造成大量误报；已交付或未标注而未注册、已移除却缺少标记时会失败。
- `pnpm check:api-contract`、`pnpm --filter @aiproxy/shared-types test`、相关 Rust 契约测试通过。

### WP-07 三端与发布门禁（TD-07）

**优先级** P1 ｜ **估算** 4–8 人日 ｜ **负责人** 待指定 ｜ **目标节点** 下一周期；仅 verify 复用小步可作为 2027-05 条件目标 ｜ **依赖** 无（verify 复用可提前小步）

- **现状**：Windows/macOS 只跑 headless 测试，完整 workspace 测试只在 Ubuntu（[ci.yml:18–42](../.github/workflows/ci.yml#L18-L42)、[135–136](../.github/workflows/ci.yml#L135-L136)）；[release.yml:210–240](../.github/workflows/release.yml#L210-L240) 的 `publish` 只依赖 `bundle`，不运行 lint/typecheck/测试/clippy/cargo audit/pnpm audit；仓库没有 E2E 入口（[ARCHITECTURE.md:47](ARCHITECTURE.md#L47)）。
- **设计**：
  1. 将当前 `ci.yml` 的 verify 步骤抽成可复用 workflow（`workflow_call`）；PR/push 与 release 调用同一套检查，release 的 `publish` 声明 `needs` verify 或 bundle 先依赖 verify；保留 tag、双语标题、五处版本校验。
  2. 新增 Windows/macOS 桌面作业：`cargo check -p aiproxy-desktop` 与平台相关核心测试；先确认 debug sidecar 是否为 check 前置，需要时按构建指南构建；Linux 继续完整 workspace 测试。平台代理/证书测试用现有假命令/模拟后端，不在 CI 修改真实系统代理、证书或 DNS。
  3. 真实桌面冒烟先做 1–2 天可行性验证（`tauri-driver` 支持 Windows/Linux，macOS 不支持）；可行时至少一条夜间冒烟，不可行则记录原因与未覆盖风险，保留人工发布清单。浏览器模式的 UI 冒烟只能作 UI 回归，不能替代原生/系统集成验证。
  4. **CI 覆盖边界必须写清**：冒烟/模拟后端通过只证明测试路径；真实系统代理恢复、证书信任、安装升级仍由三端人工发布验收完成，不能宣称 CI 已验证真实系统设置。
  5. 在 [RELEASE_GUIDE.md](RELEASE_GUIDE.md) 写明 tag 不得跳过 verify；发布环境审批与分支保护属于仓库设置，作为建议执行。
- **验收**：verify 任一检查失败会阻止 tag 发布；Windows/macOS 桌面编译在 CI 可见并对编译错误红灯；至少一个桌面冒烟有运行记录或记录不可行结论与风险；记录 CI 时间与成本基线；系统集成未覆盖边界在发布清单中明示。

### WP-08 结构收敛与依赖治理（TD-08）

**优先级** P2 ｜ **估算** 4–15 人日 ｜ **负责人** 待指定 ｜ **目标节点** 下一周期或触发时 ｜ **不再强制绑定功能修改**

- **降级说明**：v1.0 要求“第一次改文案或加权限就把 3,600 行组件拆到 800 行以内”会把低风险变更变成高风险结构调整，v1.1 取消该绑定。结构拆分只在团队明确安排容量、且该区域即将有实质改动或已经阻碍测试时进行；不阻塞本周期交付。
- **可选工作**：
  - 前端在功能触碰时按职责提取 hook/组件：`AgentAccessSection` 的权限矩阵、待审批/授权、诊断、客户端配置/Skill 安装；规则面板抽 `useRuleEditor`；`SessionInspectorShared` 统一虚拟列表原语与共享组件；自动化查询失效清单集中。目标行数在启动时确定，不预设强制阈值。
  - 大文件预算与 feature 依赖基线：先建立可复现的统计脚本（明确文件范围、排除测试/生成物、去重规则），再提交基线；不要把 v1.0 中未复核的“约 56 条”当作验收数字。是否设为 CI 失败是待确认决定；可先只告警。
  - 依赖治理：引入 Renovate 或 Dependabot（cargo/pnpm/github-actions），月度分组、major 单独 PR、不自动合入；公共直接依赖迁入 `[workspace.dependencies]`，先统一 `base64` 0.22/0.23（核对编码行为）；根 `package.json` 增加 `engines.node` 或 `.nvmrc`。这些可独立于大文件拆分推进，但不在本周期主目标。
- **验收（若启动）**：拆分后原有行为测试通过且文件职责减少；统计脚本结果可复核、只对新增违规失败（若启用基线）；依赖更新 PR 有构建/测试记录，`base64` 统一后 headless 与桌面测试通过。

## 6. 依赖关系与执行顺序

| 顺序 | 依赖 | 说明 |
| --- | --- | --- |
| WP-05A → 任何新 schema | M4 案例表、设置表、后续迁移 | WP-05A 已完成：后续新 schema 必须递增 `CURRENT_SCHEMA_VERSION` 并加入 1→N 事务迁移，不得继续追加启动探针式变更 |
| 3.2 矩阵冻结 → M4 断言；WP-01A 可与 M4 并行 | M4 新格式必须显式声明策略 | 3.2 矩阵已由 WP-01A 冻结并实现共享策略/夹具；M4 新格式仍需显式声明策略与输入边界；Case 格式严格语义由 M4 定义，不由旧入口倒推 |
| WP-02A → WP-02B | R09 行为修复先通过场景矩阵 | 结构收敛不能先于或掩盖实际缺陷 |
| WP-05B 设计/测试基线 → WP-05B 生产实现 | 2027-01-02 已冻结 36 项决定与 69 项测试矩阵 | 需另行批准实施。迁移与生产启用分别评审，事务、不可变正文、跨进程与迁移恢复等门槛按设计 §5 执行 |
| WP-05A → WP-05B | 迁移版本与批量写入同库测试 | WP-05A 已完成；05B 实现前须基于已完成的版本化迁移做同库测试 |
| WP-05B → WP-05C | R13 依赖正文引用与新版本路径 | 低容量版中 WP-05C 排下一周期 |
| WP-04A ↔ WP-05B（失败可见性） | R10 的可见统计口径必须与终态写入失败行为一致 | WP-04A 已完成：页面以可见摘要为唯一权威并通过失败写入/HAR 测试；WP-05B 证据版本与状态矩阵已冻结，待实现验证 |
| WP-04B → WP-04C | 先限次止血，再分类与手动重试 | 前端不能独自准确分类后端错误 |
| WP-01B / WP-07 | 无强依赖，按容量延期 | 低容量版不占 1–2 月必保目标；仅 verify 可作 5 月条件小步 |
| WP-03 / WP-08 | 触发式/下一周期 | 不打断 M1–M5 关键路径 |

若一段时间只能做一项，按：**R11 限次/R10/文档 → R09 收尾 + WP-05A → 矩阵冻结 → WP-01A 核心求值 → WP-05B 数据库事务 → WP-05B 正文文件（条件）**。WP-05A 成本小且保护后续 schema；R11 限次改动最小但直接消除无限重试；WP-01A 与 WP-05B 需要额外容量承诺。

## 7. 度量与验收

基线日期 2027-01-01；指标只用于判断债务是否减少，不作为开发速度考核。不预先承诺没有测试证明的性能倍数。

| 指标 | 基线 | 目标/判定 | 采集方式 |
| --- | --- | --- | --- |
| 桌面会话清理契约 | 15,000 条/运行上限，淘汰删库与正文，启动/退出清空（API 1321–1326、用户帮助 133） | **保持不变**；有回归测试证明不因本计划退化 | API/用户帮助/现有测试与新增回归 |
| R09 纯 Map Remote 大上传 | 实际缺陷仍存在；候选映射失败分支未定义 | 已完成（WP-02A，提交 `dce5dccc`）：纯 Map Remote 大上传流式并只映射一次；请求 Header Rewrite、映射后目标脚本/断点/请求弱网仍缓冲/413；映射目标仅响应弱网保持流式并按目标执行；多 Map 唯一胜出、候选失败保守 413、合法目标拨号失败不重发原地址、gRPC 不等待 EOF 均有回归 | `cargo test -p aiproxy-proxy-core` 619 通过、clippy 通过、帮助文档 19 测试通过（2027-01-01） |
| R10 Insights 同 ID 终态 | 实际缺陷；失败写入/HAR 混合与可见摘要可能不一致 | 已完成（WP-04A，提交 `9cb2718f`）：可见摘要前端唯一权威；同一 ID 终态、失败写入过 5 秒、startedAt、纯 HAR/混合/HAR 淘汰、15,000 条上限回归通过 | 52 个相关测试通过（2027-01-01） |
| R11 无限重试 | 实际缺陷仍存在 | 已完成：限次（WP-04B，提交 `21d93da4`）持续临时错误最多 3 次请求；分类与整条手动重试（WP-04C，提交 `72424b7a`）仅临时错误自动重试，确定性错误立即失败并提供“重新加载详情” | 桌面 Rust 496、shared-types 281、桌面前端 1562 通过（2027-01-01） |
| R15 加密隧道批量合并 | 每个事件逐条写 store；隧道更新使会话派生引用失效 | 已完成（WP-04D，提交 `7db2eefa`）：同一 flush 只触发一次 store 更新；重复/终态/迟到更新保持单调；`activeSessionSummaries` 引用稳定 | 3 个测试文件、69 个用例通过（2027-01-01） |
| 断言兼容性矩阵 | 桌面与 CLI 语义不同，未冻结 | 已完成（WP-01A，提交 `a5675d80`、`0b10b408`、`032a5ebd`）：共享 crate + 表驱动矩阵锁定三策略、数字字符串与超大整数、显式 null、路径基数/`$` 前缀、Header/Query 大小写、duration 边界与空断言；桌面/CLI 旧测试未改期望通过；CLI 脱敏边界保留 | verification 9、capture 26、mcp 238、desktop 491、proxy-core 619 通过（2027-01-01） |
| R16 / Headless 快照 | CLI 每 100 ms 重读解析；MCP 创建前清理已存在 | 已完成（WP-01B，提交 `38f7a16e`）：内容指纹未变时跳过全文解析但保留到期/ACK 重试；自然过期被忽略且整体校验；过期后同 ID 重建、双层约束与大小上限回归通过 | agent-control 16、mcp 247、capture 33、desktop 497 通过（2027-01-02） |
| M4 严格语义 | 尚未定义 | 规则在 M4 格式中定义后，夹具按 `StrictTyped` 通过 | M4 设计与共享策略测试 |
| 门控结构 | 手工镜像 2 处 + 字符串分类 | 已完成（WP-02B，提交 `7948a9ef`）：streaming 门控复用共享脚本匹配，Rewrite 动作枚举化并在保存/发布拒绝未知动作；历史未知动作 fail-closed 缓冲并留 error trace；三态模式保留 | proxy-core 623、desktop 498 通过（2027-01-02） |
| schema 版本 | 无版本号，启动重放历史 | 已完成（WP-05A，提交 `0834bc10`）：`user_version` 0→1 可重入基线、1→N 单事务；未来版本可写拒绝且不改写；只读报告版本/较新标记；0→1 失败重开、1→N 回滚与重复打开回归通过 | db 198 通过/1 ignored + doctest、capture-store 4、clippy 通过（2027-01-01） |
| 数据库打开失败时代理恢复 | 恢复依赖成功创建 AppState | 已完成（WP-05A，提交 `0834bc10`）：初始化失败且持有所有权时，用同一 `app_data_dir` 快照与共享校验/恢复/清理核心执行独立恢复；原 DB 错误保留；第二实例/无所有权不恢复 | 桌面 491 通过；模拟 backend、路径隔离、所有权与 DB 错误注入测试（2027-01-01） |
| 数据库与正文引用的一致提交 | R12 原问题；正文固定路径被覆盖；跨进程读者 | 数据库事务：1 次外层提交、按错误类别隔离、完成与 trace 同事务；重复终态失败保留旧记录；不可变版本文件保留到既有生命周期清理；跨进程读者一致 | 事务/错误注入/两进程/文件内容测试 |
| 失败可见性 | 首次终态失败保留有界失败缓存且无完成记录；已提交终态更新失败保留旧完成记录与旧证据 | 首次终态失败与 Terminal 再更新失败均不新增、不修改或删除既有完成记录与证据；不发布本次完成事件；失败缓存仍可用 | bootstrap 测试 |
| 证据内容版本与可见状态 | 前端仅以 `completionSequence` 判断完成与 Protobuf 版本，未区分提交与失败回退 | 按 WP-05B 已冻结的 `contentVersion`、`visibleRevision` 与 `evidenceState` 校验。重复终态成功刷新，失败不混用旧解码，同序号不改变 MCP 水位 | 后端事件、共享类型、前端、Protobuf 与 Automation 测试 |
| 正文文件一致性 | 固定路径覆盖，回滚不能复原 | 不可变版本路径；不做运行时 GC，旧版本保留至会话淘汰/删除/清空及启动/退出清理；崩溃、跨进程、磁盘增长记录 | DB+文件+跨进程测试 |
| 捕获覆盖度 | 提交成功不代表正文/trace/trailer 完整（预算降级） | 仍由既有覆盖状态表达；本计划不改变、不宣称完整证据原子性 | 捕获预算与验证层测试 |
| 文档漂移 | 3 处已知矛盾 | 已修正（提交 `d27a4b34`）；新增/更新计划文档带状态头与索引 | 文档链接检查 + 提交记录 |
| 契约检查 | 只查命令/事件名；反向文档只是警告 | 增加 AST/集中定义命令调用、MCP 三清单与模式/权限、能力、SessionDetail 缺口与内容补丁；反向检查按已交付/已移除/仅计划/历史状态显式豁免 | 脚本 + 共享夹具/测试 |
| 发布门禁 | release 只依赖 bundle | verify 复用并由 release 依赖；三端桌面编译；冒烟有记录或明确未覆盖 | workflow 演练与 CI 记录 |
| 容量与进度 | 8 个初版工作包无分配和实际投入 | 每项有负责人/实际投入/证据/延期原因/复核日期；按容量门执行 | 本文件登记 + 附录 B |
| TODO/FIXME 基线 | Rust 0；前端 1（ErrorBoundary.tsx） | 前端现有 TODO 已由 MB-05 清零（提交 `5de85a81`）；不新增无归属标记 | 搜索与登记 |

## 8. 风险与应对

| 风险 | 触发 | 应对 |
| --- | --- | --- |
| 容量不足导致“表面承诺” | 单月必保超出容量（如 2 月 R09 收尾 + WP-05A 约 6–11 人日，而容量 5–6 人日） | 按第 4 节必保/条件目标执行；超出部分跨月，条件目标不启动；M4 提前需求须增加投入或计入 M4 产品预算 |
| 断言共享造成假通过 | 直接采用桌面宽松数字比较到 CLI 或 M4 | 先冻结矩阵；每入口显式策略；原始反例（`"100"` vs `100`）必须保持各自预期；CLI 报告脱敏测试 |
| R09 修复扩大行为或漏规则 | 仅移除 Map Remote 缓冲；或按原地址判定后放行 | 请求 Header Rewrite 保持 413；用候选映射请求评估最终目标上的脚本/断点/弱网；映射只执行一次；按 WP-02A 矩阵验证 |
| 正文版本文件与数据库不一致 | 旧路径覆盖、回滚/提交失败、崩溃、跨进程读取 | 不可变版本路径；第一阶段不做运行时 GC，旧版本保留到既有会话清理；两进程确定性测试；测量版本文件增长；不宣称完整证据原子性 |
| 失败写入可见性回退 | 为“提交后发布”禁止所有缓存/摘要更新 | 使用 WP-05B 可见性矩阵；保留有界失败缓存与测试；只把正式证据/完成事件绑定提交 |
| 已提交终态再次更新失败 | 重复写入同 ID 时套用“没有完成记录”的旧假设 | 保留旧完成记录与旧证据；不新增完成记录、不发布本次完成事件；失败缓存与正式证据区分；矩阵测试 |
| 重复终态成功/失败导致解码错配 | 只靠 completionSequence 做缓存版本，失败详情与新正文混用 | 执行 WP-05B 冻结的 Inspector 版本绑定、终态成功与失败回退场景，覆盖 VER-14 和 VER-16 |
| 数据库事务提前启用扩大回滚范围 | 先上线批量事务，正文仍固定路径覆盖，trace 失败回滚后旧记录配新文件 | 生产写入路径仅在不可变正文方案与测试通过后启用；正文延期时数据库部分保持开发/测试/默认关闭 |
| Map Remote 候选失败放行大上传 | 候选构造失败后恢复原 URL 并按流式放行 | 21 MiB 候选失败保守回退缓冲/413；小请求保持原失败语义；合法目标拨号失败不重发原地址；矩阵与 gRPC 测试 |
| HAR 导入统计被后端口径覆盖 | 后端只聚合数据库/Rust 缓存，混合来源错误 | 可见集合含 HAR 时前端聚合为权威；纯抓包后端结果须与可见摘要一致；混合/淘汰/失败写入测试均过防抖窗口 |
| 保存点错误隔离被夸大 | 把磁盘满或事务失效当单条错误继续 | 按错误类别注入测试；只有外层事务仍有效的单条错误用 `SAVEPOINT` 隔离，其余终止整批 |
| 捕获覆盖度被误称为完整证据 | 把提交成功等同于正文/trace/trailer 完整 | 固定命名为“数据库与正文引用的一致提交”；覆盖度由既有预算状态与验证层单独判断 |
| 0→1 迁移失败破坏数据 | 直接套外层事务或假设可全部回滚 | 明确 0→1 可重入基线、部分结果可再入；1→N 同事务；失败注入重开测试；现有夹具显式适配 |
| 数据库打不开导致系统代理残留 | 迁移失败/版本过新/拒绝打开 | 复用 `app_data_dir` 快照路径与既有校验；仅在取得所有权后恢复；模拟失败与第二实例测试；真实三端仍人工验证 |
| R11 分类改动扩大范围 | 新增错误码与前端策略不同步 | 分两步：先限次；分类单独 PR，同步 API 规范、前端与测试 |
| R10 重新引入后端统计后回退 | 页面以可见摘要前端聚合并关闭后端查询后，后续若重新加回延迟统计 | 保持当前单一权威；重新引入前必须提供与可见摘要（含 HAR 与失败写入）一致的证明与回归 |
| 事务增大锁持有时间 | 50 条单事务 | 测 1/10/50 条事务数、锁等待与 P95 查询延迟；调整批大小/节流 |
| 脚本 trace 与外键冲突 | 请求后删脚本再落终态 | WP-05B 已将规则外键迁除纳入 v2 迁移。DB-10 未通过前不得启用新写入器 |
| R16 优化造成 Headless 回归 | 跳过未变文件解析时漏掉到期/ACK；把自然过期当错误 | 保留到期处理与 ACK 重试；合法过期条目忽略；R03/R04 回归基线 |
| CI/冒烟成本与覆盖误报 | 三端作业过慢、桌面 E2E 不可行 | 路径过滤、夜间重任务；不可行时记录原因并保留人工清单；明确模拟 vs 真实系统代理 |
| 结构治理反弹 | 强制拆分影响功能交付 | WP-03/WP-08 仅触发式/下一周期；取消文案修改与拆分绑定 |
| 文档门禁误报 | 正则解析脚本过粗 | 命令调用用 AST/集中声明；字段靠夹具；豁免项需显式原因并定期清理 |

## 9. 防复发规则（新债务门禁）

1. **新增规则动作**必须声明是否需要完整正文/能否流式，并进入 WP-02B 的动作分类与矩阵测试；三态 `ResponseMode` 不可被简化丢失；未知动作 fail-closed。请求阶段 Rewrite（含仅 Header）继续保持缓冲，除非有独立批准的行为变更。
2. **新增 schema 表或列**必须递增版本号，按 1→N 规范提供同事务迁移和失败重开测试；不得追加到启动探针式 `migrate_add_column` 历史列表。
3. **新增/修改断言语义**必须先说明它属于哪个入口策略（LegacyDesktop / CliV1 / M4 StrictTyped）；同一语义第二处实现需 ADR 或兼容性矩阵说明。
4. **共享求值实现不得承载最终展示与脱敏**；CLI 报告、桌面 UI、M4 报告各自决定展示内容。
5. **数据生命周期变更**（自动清理、保留、删除、清空、导出打包）必须单独立项，更新 API 规范/用户帮助并保留回归测试；不得在技术债重构中顺带修改桌面临时抓包契约。
6. **数据库事务不得被当作文件事务的替代**；涉及正文文件/导出文件的写入必须说明路径是否不可变、提交顺序、回滚、保留与清理时机，并给出联合测试；不得用内存 pinned 或宽限期替代跨进程读者一致性，运行时版本 GC 必须独立设计批准。
7. **新增 Agent 能力、控制操作、MCP 工具或自动化资源类型**必须同步单一清单/注册表、权限、headless 模式、前端元数据与文档，并用测试覆盖可见性与可调用性。
8. **事件顺序/epoch 变更**属于跨 Rust、共享类型、前端的独立工作包；不得只在前端承诺严格全序。
9. **发布门禁不可绕过**：tag 发布必须经过与 PR 同源的 verify；平台改动必须命中对应 OS 编译；模拟/CI 覆盖与真实系统验证分别表述。
10. **无归属 TODO/FIXME 不新增**：如确需保留，必须写明债务 ID 或 issue 并登记；现有前端 TODO 已以 MB-05 清零（提交 `5de85a81`），Rust 保持为零。
11. **新增或更新的计划文档**必须有状态头、更新日期与索引登记；完成项必须附实际验证证据，过期状态在当次任务内更新。
12. **不把结构拆分绑定到低风险功能修改**；拆分需有容量、职责边界与回归测试。
13. **失败写入不得新增、修改或删除已提交的完成记录与证据**；完成事件只随已提交终态写入发出并沿用既有重复通知语义；首次终态失败与已提交终态再更新失败分别测试；“数据库与正文引用一致”不得表述为“证据内容完整”。
14. **Headless 快照的自然过期是正常生命周期，不是非法快照**；未变化文件的解析优化不得跳过到期处理与 ACK 重试。
15. **完成序号不得复用为内容版本**：重复终态保持 `completionSequence` 以保护 MCP 水位；已提交内容变化必须通过独立证据内容版本或等价机制使详情与 Protobuf 解码缓存失效，未提交的可见详情必须可区分。
16. **WP-05B 数据库事务与正文引用安全分别验证、统一决定生产启用**：扩大事务回滚范围的生产写入路径在正文安全方案通过前不得启用；把“开发完成”当作“可以上线”视为违反门槛。

## 10. 跟踪、交付与更新

- 每个工作包开工时按 [AI_TASK_CARD.md](AI_TASK_CARD.md) 建立任务卡：目标/非目标、基线提交、可写范围、跨层契约、验收命令、负责人。
- 每个工作包拆成可单独审查的 PR；纯移动与行为修复分开提交；审查按 [AI_REVIEW.md](AI_REVIEW.md) 与根目录规则执行。
- 登记表新增字段的维护方式：负责人、目标版本/节点、当前风险、阻塞依赖、状态与下次复核在 3.1 节更新；实际投入、验收证据、延期原因在附录 B 记录，并在状态变更时引用。未预填、不虚报。
- 完成项必须附实际验证证据（提交、命令、结果、未覆盖项与日期）；只改状态不算完成。未完成或改期项写明原因、影响、新日期、继续负责人。
- M2 收尾后（2027-02 初）、M4 收尾后（2027-04 初）、M6（2027-05 末）各做一次登记表复核；2027-05 用第 7 节指标复盘，并决定 P1/P2 是否进入下一周期。复核结果写入本文件。
- 本文件只规定工作方式与验收；具体命令与范围以当时版本和任务卡为准，不把建议检查写成已通过。提交时确保本文件与 [docs/README.md](README.md) 索引一起纳入版本控制。

## 11. 本计划不做、移出项与待确认决定

### 11.1 明确不做

- 不把全部验证编排、证据读取与运行时规则引擎搬进新 crate；只共享断言求值机制、策略与路径解析等纯领域逻辑。
- 不在本周期做 Query 与 Zustand 的单真相源全面重写；只修 R10/R11 限次/R15 等已确认问题（R15 可延期）。
- 不放开 Script/DNS/Throttle/Breakpoint 的 Agent 自动化写入，不新增 MCP 工具或协议能力。
- 不做 HTTP/3、WebSocket 二进制 Protobuf 解码、工程级 `.proto` 多根编译或服务端反射。
- 不做全量 `automation.rs` 新 crate 迁移；WP-03 仅触发式枚举/模块整理。
- **不做跨启动桌面临时会话保留，不改变 15,000 条上限、淘汰删库/正文、启动/退出清理。**
- 不在本周期内实现严格跨视图事件全序（MB-06 候选）。
- 不在 WP-02A 中新增请求 Header Rewrite 流式能力；请求阶段 Rewrite 的既有缓冲契约不变。
- 不实现运行时版本文件 GC 或依赖计时宽限期的跨进程保护；第一阶段只把版本文件保留到既有会话生命周期清理。
- 不改变 Headless 快照的自然过期语义，不重新打开已修复的 R03/R04。

### 11.2 移出项（需单独立项）

| 项目 | 为什么移出 | 下一步 |
| --- | --- | --- |
| S-01 跨启动会话保留/会话生命周期改造 | 与既有“退出即清空、15,000 条/运行”契约冲突，涉及隐私承诺、磁盘与 M3-1/M4-1 | 独立产品与架构评审；先明确 M4 案例独立持久化与临时会话的边界，再决定是否需要保留窗口 |
| MB-06 跨 Rust/共享类型/前端的实时新序号/epoch 契约 | 现有载荷没有统一序号，单前端无法保证严格全序 | 独立设计评审，定义事件契约与重放/切换语义后再排期 |

### 11.3 实施决定与推荐默认

| 决定 | 已定方案或推荐默认 | 影响 |
| --- | --- | --- |
| 断言求值 crate 落点 | 新 `aiproxy-verification`；备选 `aiproxy-agent-control` 独立模块 | WP-01A 依赖方向与 ARCHITECTURE |
| 类型/`CliV1`/M4 策略的边界 | 桌面旧策略仅兼容；CLI v1 严格；M4 新策略严格且显式定义 | 防止假通过与语义漂移 |
| M4 通配符与超大整数处理 | 首版单路径；整数精确比较、越界在输入边界拒绝并写明 | M4 格式与共享策略测试 |
| WP-05B 正文版本文件保留与后续 GC | **已冻结**。使用不可变唯一路径，旧版本随会话生命周期清理。第一阶段不批准运行时 GC，后续须另行设计跨进程读者保护并取得批准 | 数据安全、磁盘增长与实现复杂度 |
| WP-05B 证据内容版本与可见状态 | **已冻结**。Schema v2 持久化 `session_completions.content_version`，使用 `visibleRevision` 和 `evidenceState` 标识可见详情。其余决定见 [WP-05B §6](WP-05B_CONSISTENT_COMMIT_DESIGN.md#6-已采纳的设计决定) | 详情与 Protobuf 缓存失效、MCP 水位兼容 |
| WP-05A 版本存储 | PRAGMA user_version；如审计需表则同版本引入 | 测试与只读能力探测 |
| R11 后端错误分类与码表 | 已定（WP-04C，提交 `72424b7a`）：`SESSION_DETAIL_BUSY` / `SESSION_DETAIL_IO_ERROR` / `SESSION_DETAIL_DECODE_ERROR` / `SESSION_DETAIL_FRAGMENT_NOT_FOUND`；旧 `INTERNAL_ERROR`、`DB_POISONED`、`SESSION_NOT_FOUND` 保留兼容语义 | 前端重试与手动重试 |
| 容量与负责人 | 技术负责人按第 4 节容量版指定团队/投入；未指定不得进必保或条件目标 | 是否能在周期内完成 P0 |
| M4 提前需要 WP-01A 与 WP-05A 的容量 | 在 1–2 月增加技术债投入，或将这些工作计入 M4 产品交付成本 | 排期是否真正闭合、由谁出资 |
| E2E 方式 | 先 spike `tauri-driver` + 浏览器 UI 冒烟；macOS 保留人工 | WP-07 时间与覆盖承诺 |
| 文件/依赖基线是否设 CI 失败 | 下一周期先只做可复核统计，再决定是否失败 | WP-08 摩擦 |
| 依赖更新工具 | Renovate 或 Dependabot，分组、major 单独 PR | WP-08 维护方式 |

## 附录 A · 验证命令参考

按 [工程规范 §11.2](ENGINEERING_GUIDELINES.md#112-选择验证范围) 选择范围；以下为按工作包执行时的参考，不是本计划已运行通过的声明。桌面 Rust 测试可能需要先按[构建指南](BUILD_RUN_PACKAGE_GUIDE.md)准备本机 sidecar。

```sh
# WP-01A 断言兼容性与共享求值（新 crate 建立后）
cargo test -p aiproxy-verification
cargo test -p aiproxy-capture
cargo test -p aiproxy-mcp
cargo test -p aiproxy-desktop --bin AIProxy automation

# WP-01B Headless 规则（含 R16）
cargo test -p aiproxy-mcp
cargo test -p aiproxy-capture

# WP-02A / WP-02B 代理规则与门控
cargo test -p aiproxy-proxy-core

# WP-04A/B/D 前端
pnpm --filter @aiproxy/desktop test src/features/insights src/features/sessions
pnpm --filter @aiproxy/desktop test src/features/sessions/use-session-detail.test.tsx
pnpm --filter @aiproxy/desktop typecheck

# WP-04A 若修改后端聚合或 IPC
pnpm --filter @aiproxy/shared-types test
cargo test -p aiproxy-desktop --bin AIProxy commands::sessions

# WP-05A/B/C 存储
cargo test -p aiproxy-db -p aiproxy-capture-store -p aiproxy-capture
cargo test -p aiproxy-desktop --bin AIProxy bootstrap
cargo test -p aiproxy-desktop --bin AIProxy automation
cargo test -p aiproxy-desktop --bin AIProxy system_proxy_recovery
cargo test -p aiproxy-desktop --bin AIProxy commands::sessions

# WP-06 契约与文档
pnpm check:api-contract
pnpm --filter @aiproxy/shared-types test

# 提交前（视改动范围）
pnpm -r lint
cargo fmt --check --all
cargo clippy --workspace --all-targets -- -D warnings

# 发布/CI 门禁复核
node scripts/check-release-version.mjs
node scripts/check-sync-commands.mjs
```

## 附录 B · 状态更新模板

完成、推进或改期某个工作包时，在该工作包末尾追加；同时更新 3.1 节的状态/下次复核，不能只写本段：

```text
进度（YYYY-MM-DD，提交/分支）
负责人：
目标版本/节点：
实际投入：〔人日〕
已完成：〔改动与文件〕
验证证据：〔命令〕→〔实际结果〕
未验证：〔范围与原因〕
当前风险/阻塞：
延期原因（如适用）：
剩余/新日期：
下次复核日期：
```
