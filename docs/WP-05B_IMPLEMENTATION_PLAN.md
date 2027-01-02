# WP-05B 分阶段实施计划与 PR 拆分建议

| 项目 | 内容 |
| --- | --- |
| 状态 | 2027-01-02 编制，已按首轮实施评审修订，供实施决策使用。生产实现未批准，69 项验收场景均待执行，R12 仍未修复。 |
| 基线 | `dev` 的 [`272980f1`](https://github.com/small-dream/AIProxy/commit/272980f14b259e55957d9483ba9bd21af61d72ae)。本计划中的 PR 编号仅表示建议拆分顺序。 |
| 依据 | [冻结设计 §3](WP-05B_CONSISTENT_COMMIT_DESIGN.md#3-已冻结的设计) · [测试矩阵 §4](WP-05B_CONSISTENT_COMMIT_DESIGN.md#4-冻结测试基线) · [迁移与启用门槛 §5](WP-05B_CONSISTENT_COMMIT_DESIGN.md#5-迁移与生产启用门槛) · [已采纳的 36 项决定 §6](WP-05B_CONSISTENT_COMMIT_DESIGN.md#6-已采纳的设计决定) · [技术债计划](TECH_DEBT_PLAN.md#L551) |

建议分 **6 个阶段、17 个 PR** 交付。先预研旧写者隔离方案，再用临时文件库证明数据库回滚不会破坏旧正文，随后接入桌面、独立抓包和读取端，最后用同一候选版本演练迁移和恢复。**开发可以拆开，生产写入只切换一次。** 冻结文档决定行为和验收条件，本计划安排工作顺序与证据归属。

## 1. 实施顺序与容量

| 阶段 | 建议 PR | 开始条件 | 完成标志 | 估算人日 |
| --- | --- | --- | --- | ---: |
| 1 基线、故障注入与隔离预研 | 01 | 明确负责人、容量与实施授权 | WP-05A 基线可重现，故障夹具就绪，记录预算责任和 MIG-02 三类入口的预研结论 | 1–2 |
| 2 数据库与不可变正文 | 02–05 | 阶段 1 完成 | 文件库上证明一次提交、失败隔离、旧引用可读和跨进程一致性，给出磁盘增长结论 | 6–9 |
| 3 桌面写入与生命周期 | 06–08 | 阶段 2 完成 | 提交、保留、可见性分别可验证，清理不越过在途写任务 | 4–7 |
| 4 正式证据、入口与 IPC | 09–11 | 阶段 3 完成 | 所有单条入口共用写入器，正式读取隔离失败回退，契约兼容性通过 | 4–6 |
| 5 会话同步与 Inspector | 12–15 | 阶段 4 完成 | 旧快照不覆盖新状态，两次清空回滚可恢复，解码与 trace 绑定证据版本 | 5–8 |
| 6 迁移演练与生产切换 | 16–17 | 前五阶段完成，隔离候选构建和历史二进制可追溯 | 在完整候选上核齐 69 项，确定生产批大小或节流方案，迁移和启用分别获批后一次切换 | 3–5 |

**容量建议。** 按一名熟悉仓库的开发者、复用现有测试设施估算，共 23–37 人日。包含各层实现、故障测试、跨进程演练和文档，未计独立评审等待、额外平台环境准备和发布审批。主要不确定性是 v0 旧写者隔离、退出竞态及前端乱序测试。原实现估算 6–11 人日未覆盖全部工作。按[原容量表](TECH_DEBT_PLAN.md#L192-L198)，4–5 月合计只有 10.75–12.90 人日，建议增加投入或顺延完整切换。旧写者隔离预研移至 PR-01，正式演练仍在 PR-16。PR-01 和 PR-05 结束后结合预研结果、平台准备和实测成本重估，不削减故障分支。

**合并顺序。** 阶段按表中顺序验收。各 PR 另列同阶段的直接依赖，前阶段通过是共同前提。PR-02 与 PR-03 可并行，PR-04 可在 PR-02 后开始。PR-09 合入后，PR-10 与 PR-11 可并行，二者均通过后才能进入 PR-12。共享类型、parser 和旧载荷夹具可提前准备，PR-11 的联调与验收必须使用 PR-09 的真实读取路径。PR-14、PR-15 可在 PR-13 后并行。涉及同一文件时由后合入的一方复核完整差异和交叉用例。

**开发期隔离。** 当前[迁移运行器](../crates/db/src/schema.rs#L537-L562)按 `CURRENT_SCHEMA_VERSION=1` 打开库。PR-01 至 PR-16 的常规构建保持现有打开版本、写入路径和能力声明。用测试专用入口在临时目录执行真实 v2 迁移和新读写路径，桌面联调用隔离的候选构建。PR-16 的候选构建须从实际启动入口走完迁移与读写流程。仅在隔离测试中模拟能力开关的两种状态。禁止在用户数据目录试迁移、双写同一批或在生产环境提前声明 `sessionEvidenceVersioning=true`。能力位只用于协商契约，不能阻止迁移或撤销已提交的 v2。

## 2. 各阶段的 PR 与验收

下文的短编号均省略 `WP05B-` 前缀。每个 PR 随实现提交相应测试。跨层用例先验证已接入部分，直到[第 3 节](#3-测试矩阵归属)指定的 PR 验齐所有分支才记录通过。前置 PR 不得用模拟下游的结果代替最终验收。

### 阶段 1　建立对照基线并验证旧写者隔离的可行性

**PR-01　测试夹具、测量与旧写者隔离预研。** 依赖实施范围和验证环境获准。用合成会话和临时文件库复用 [WP-05A 迁移入口](../crates/db/src/schema.rs)、[桌面仓储](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L885-L950)与 [BodyStore](../crates/db/src/body_store.rs)。先以 v1 同一文件库验证迁移、写入、重开与读取，再把同一夹具交给 PR-02 和 PR-05。

- **数据库与时序。** 按[冻结设计的锁测量要求](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L186-L191)固定文件库、平台、机器配置、并发读写负载和采样次数。分别测 1、10、50 个快照，记录正文大小、trace 数、同 ID 槽位分布，区分正文发布与持锁时间。按下文 PR-05 的同一组指标测现行路径，标明不适用项及原因。PR-05 和 PR-17 用同一负载复测。指定性能与磁盘预算的确认人，记录对照值、判断依据和待决项，不自行设定阈值。
- **故障注入。** 准备仅测试构建可用的保存点、trace、版本回读、提交、正文发布与删除故障夹具。现有路径记录实际命中位置，新增注入点随对应 PR 接入并验证。进程内用 barrier，进程间用 pipe / stdio，前端用可控 Promise，不以固定 sleep 判定先后。
- **事件与容量。** [现有事件记录器](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L131-L137)只记录摘要 ID。测试中在后端发布处记录摘要状态、序号、版本、代次、明细和移除顺序，区分发布次数与前端合并次数。保留现有冷读、热读、失败恢复和 CLI 运行状态断言。
- **磁盘预估。** 在开始正文实现前按 DISK-01 估算版本增长。以两向各 8 MiB、每次都需外置且无路径复用为例，Pending → Terminal 最多写 3 份，再更新终态 100 次最多另写 200 份，原始正文合计 1,624 MiB。该估算不含额外失败尝试和文件系统开销，PR-05 应以实测值复核。
- **MIG-02 可行性预研。** 用可追溯的 `v0.21.2`（`ce2aa7cc`）桌面与可写 CLI，在隔离环境按拟采用的目录布局放置合成数据库和外置正文。释放目录锁后，分别从桌面默认目录、CLI 显式指定目录、卸载后重装旧版三个入口尝试写入。每次使用一次性副本，记录平台、二进制来源、实际访问路径、阻断机制及库和正文前后差异。仅改名、标记文件或锁占用期间拒开均不能证明隔离有效。

**阶段门槛。** 重现现行逐条提交和固定路径覆盖风险，记录命令、环境、负载、故障位置和预算确认人。三类旧入口逐项给出隔离可行、不可行或缺少证据的结论。若旧版仍可触及目标库或正文，或缺少历史二进制等必要条件，立即标记迁移阻塞，重评隔离方案和排期。预研不依赖 v2 实现，不计入 69 项通过数，不能替代 PR-16 的真实升级与隔离验收。

### 阶段 2　先验证存储，再交给桌面

| PR 与直接依赖 | 改动范围 | 测试与合入条件 |
| --- | --- | --- |
| PR-02　v2 迁移与共享写者，接 PR-01 | [schema](../crates/db/src/schema.rs)、[会话写入](../crates/db/src/sessions.rs)、[完成记录](../crates/db/src/session_completion.rs)、[独立抓包](../crates/db/src/capture_runs.rs)。增加 `content_version INTEGER NOT NULL DEFAULT 1`，迁除 `script_runs.rule_id` 的规则外键 | 同库执行 v0 → v1 → v2 与 v1 → v2。失败回到 v1，可重开重试。旧完成记录和首次完成取 1，单条重复终态递增。DB-10 验证提交前后删规则、会话级联、索引、entries 和 `foreign_key_check`。CLI 失败上抛并影响运行状态。为 VER-04、DB-14 留存数据库侧证据 |
| PR-03　不可变正文，接 PR-01 | [BodyStore](../crates/db/src/body_store.rs) 与 [capture-store](../crates/capture-store/src/lib.rs) 先完成不可覆盖的文件发布，再交付新引用。用隔离夹具接入[桌面 Repository](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L885-L972) 和 [capture CLI](../crates/capture-cli/src/capture.rs#L448-L457) 的真实调用方 | FILE-06 验证旧 `<kind>.body` 只读兼容。FILE-07 按下方两端断言验收。FILE-08 预占目标路径，验证换名或明确失败，既有字节不变，无半文件、坏引用或提交后 GC |
| PR-04　批量事务，依赖 PR-02 | `aiproxy-db` 实现 `BEGIN IMMEDIATE`、逐槽位保存点、错误分类、四类 trace 与事务内序号和版本回读。`capture-store` 仅转换与映射 | 50 个快照一次外层提交。同 ID 两个槽位各有保存点，多个成功终态每批每 ID 至多 +1。仅明确可隔离且事务仍有效的错误可继续。覆盖 DB-01 至 DB-06、DB-08、DB-09、DB-12 至 DB-14 与 ST-01 至 ST-14 的存储断言。WAL 文件库双连接在提交前只见旧证据 |
| PR-05　数据库与文件联合验证，依赖 PR-03、PR-04 | 在真实写入器串起不可变文件与事务，用独立进程复现写入中断、旧文件延迟读取和版本增长 | DB-11 在释放部分保存点后、提交前终止独立写进程，直接重开无批内前缀。FILE-01 至 FILE-04 核对旧路径与字节。XPROC-01 / 02 让独立读进程取旧引用、等待写者提交再打开旧文件。DISK-01 实测 256 KiB 边界、1 和 8 MiB 双向不可压缩样本及 0/1/10/100 次更新，包含失败注入 |

**FILE-07 双端集成。** PR-03 分别注入仅请求体写盘失败、仅响应体写盘失败和双向写盘失败，检查旧证据仍可读。桌面失败方向保持内联，记录方向和原因，成功方向只引用已存在的完整文件，其他会话仍可提交。Headless 遇到首个错误立即上抛并终止该次写入，不交付半套引用。两端分别附真实调用结果，共享函数单测不足以验收。PR-06 换用新批量写入器后复验桌面分支。

**PR-05 测量与阶段门槛。** 对照 PR-01 的 三组负载（1、10、50 个快照），分别记录外层事务数、`BEGIN IMMEDIATE` 等待与失败、写事务和持锁时长、同进程 IPC 锁等待、跨进程写锁等待、独立只读连接的详情与列表 P95 及 busy 次数、`journal_mode`、WAL 增长与 checkpoint 情况。用 PR-01 的桌面夹具测量进程内竞争，标明此时接入的路径，PR-17 用最终桌面路径复测。

按 DISK-01 分方向列出版本文件数、实际字节、已引用与未引用文件数和单会话目录大小。由预算确认人记录磁盘增长是否可接受及依据。磁盘预算未定时，DISK-01 保持待验收，增长不可接受时暂停切换并另行评审。DB-06 双连接不能代替 XPROC-01。正文不安全或跨进程读取失败时不得放行。禁止提前上线批量事务、临时加入运行时 GC 或自动重放崩溃前未提交的整批。

### 阶段 3　让桌面写入、读取和清理遵守同一生命周期

| PR 与直接依赖 | 改动范围 | 测试与合入条件 |
| --- | --- | --- |
| PR-06　写入结果与发布，接 PR-05 | [Repository](../apps/desktop/src-tauri/src/bootstrap/repository.rs)、[AppState](../apps/desktop/src-tauri/src/bootstrap/mod.rs) 与 [缓存](../apps/desktop/src-tauri/src/bootstrap/cache.rs)。分开 `admitted`、`committed`、`retained`。准入后先登记每个 ID 的 `publishing` 状态，事务完成并确定最终保留集后再确定 `visibleRevision`、回退与事件 | 复用 PR-04 故障，补齐完成通知和最终可见结果。倒序 Pending 不得生成回退。ST-13 先发一次已提交终态完成通知，再发最终失败明细。ST-14 整批回滚只用批前版本，完成通知为零。保留同批样本交 PR-09 验证自动化读取。复验 FILE-07 的桌面批量分支。`COMMIT` 为数据库任务最后一步，结果未知须权威核对。先验证 VER-08、09、12、13 的后端部分 |
| PR-07　容量、删除与文件归属，依赖 PR-06 | [容量缓存](../apps/desktop/src-tauri/src/bootstrap/cache.rs) 与严格删除路径。按 ID 先汇总提交结果，再选淘汰目标。登记实际创建的正文目录，删除与保留一条共用归属核对 | FILE-05 / 09 覆盖有行、无行和回退淘汰，数据库删除失败保留文件，正文清理失败报告部分成功，未知 ID、HAR 和根目录外文件不受影响。DB-15 验证持续清理失败与恢复。DB-16 覆盖整批回滚、新增失败、存量失败、无行核查失败和同 ID 先成功后失败。提示与 Replay 交后续入口复验 |
| PR-08　单条准入、取消与退出，依赖 PR-07 | [单条与批量任务](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L830-L849)、[代理停止](../apps/desktop/src-tauri/src/commands/proxy.rs) 和 [退出处理](../apps/desktop/src-tauri/src/main.rs)。让已准入任务持生命周期锁直至可见状态定稿。WS 消息保持独立事务 | ENTRY-02 / 04 / 06 用 barrier 在正文发布后暂停，取消调用方并分别交错删除、清空和退出。只在真正 Exit 时关闭准入，先恢复系统代理，再有界等锁。超时跳过清库与目录摘除，清库失败不删正文，下次正常启动兜底 |

**阶段门槛。** 正常容量 C = 15,000，批上限 B = 50，故障时最多 C+B 个不同 ID。整批回滚不删除批前证据，持续清理失败禁止新 ID 进入，存量更新和主动清理仍可用。失败回退保持 50 条 / 16 MiB 上限。对同一 Pending → Terminal 样本，在发布处检查以下差异。

| 路径 | 摘要 | 完成 | 明细与移除 |
| --- | --- | --- | --- |
| ST-10 容量充足 | Pending、Terminal 各一次 | 1 次 | 最终明细 1 次，无移除 |
| DB-15 淘汰 X 的独立删除失败 | 仅 Terminal 1 次 | 1 次 | 最终明细 1 次，无移除 |
| 后续只重试清理，不再写 X | 0 次 | 0 次 | 不再发明细，失败无移除，成功仅移除 1 次 |

### 阶段 4　隔离正式证据并接入所有入口

| PR 与直接依赖 | 改动范围 | 测试与合入条件 |
| --- | --- | --- |
| PR-09　证据读取，接 PR-08 | 拆分 `read_visible_session_detail`、`read_committed_session_detail` 和 `read_committed_session_evidence`。[可见冷读](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L615-L633)在同一快照取得摘要、详情与完成版本，遵守 PR-06 的发布门。[自动化验证](../apps/desktop/src-tauri/src/automation/verification_evidence.rs)、JSON Rewrite 预检、[Agent Send](../apps/desktop/src-tauri/src/agent_send.rs)、[MCP](../crates/mcp-server/src/tools/) 与 [CLI](../crates/capture-cli/src/verify.rs) 按用途接入 | 按下表验收 ST-13 / 14。VER-05 / 10、ENTRY-03 用已提交 A 和失败回退 B，分别注入 trace 与正文错误。正式证据只见同一快照的 A 与对应 trace。候选跨快照时校验序号和版本后重试。仅回退的 baseline 在发送前失败，已提交 Pending 仅作输入。未提交或未保留不得报告 captured，预算降级仍可辨识 |
| PR-10　执行入口与 Replay，依赖 PR-09 | [Compose](../apps/desktop/src-tauri/src/commands/compose.rs)、Repeat、[集合](../apps/desktop/src-tauri/src/commands/collections.rs) 与 [Agent Replay](../apps/desktop/src-tauri/src/agent_replay.rs) 统一按批大小 1 写入。集合逐项提交。Agent Send 只由代理抓包路径写一次 | ENTRY-01 / 05。Replay 源只用已持久化行，生命周期锁内确认本次淘汰后已提交、仍保留且可查。上游已响应而保存失败时返回 `REPLAY_NOT_PERSISTED`、`requestSent=true`、`retryable=false`，无成功 ID。锁外删除可先于审计或 IPC 完成，不改判、不重发。核对每个已发送场景上游仅 1 次 |
| PR-11　快照与共享契约，依赖 PR-09 | 同步 [Rust 命令](../apps/desktop/src-tauri/src/commands/sessions.rs)、[事件](../apps/desktop/src-tauri/src/bootstrap/events.rs)、[共享类型](../packages/shared-types/src/sessions.ts)、parser 与[桌面客户端](../apps/desktop/src/services/)。实现握手、`session-detail-updated`、摘要与完成代次及 `get_session_clear_state`。在读快照或定稿时固定 `sessionEpoch`，清空回滚先恢复两类缓存再标记 `rolledBack` | VER-04 / 08 / 13。用 PR-02 的真实迁移库和旧载荷验证严格与 legacy 两条路径。详情与补丁共用 PR-09 的真实可见读取。暂停在提交与定稿之间，热读只见自洽旧快照，冷读及补丁等待或重读。LRU 重建不推进 revision，Pending 无完成版本，ST-13 的中间成功详情不得穿透。旧客户端仍可读扁平摘要，能力开启时缺字段或混合代次拒绝并核对 |

**PR-09 同批终态验收。** 复用 PR-06 的同一 ID、同一批两个终态槽位，用可区分的正文和 trace 同时核对可见读取、独立数据库读取与真实自动化验证。VER-10 的跨批更新另测。

| 用例 | 可见详情与通知 | 数据库与自动化正式证据 |
| --- | --- | --- |
| ST-13 第一槽位成功、第二槽位隔离失败，外层提交 | 显示第二槽位的 `uncommitted` 回退，基础版本取第一槽位提交值。只发第一槽位的一次完成通知 | 均读到第一槽位的正文、trace 与完成记录。已有序号不变，版本只加 1，首次完成为 1 |
| ST-14 两槽位写入后外层回滚 | 显示最后槽位的 `uncommitted` 回退，所有失败基础版本取批前值，不发完成通知 | 均保持批前正文、trace、序号和版本，批前无完成记录时不得产生新完成证据 |

**阶段门槛。** 证明同 ID 的可见详情、已提交详情、正式证据有独立读取边界。提交事实、保留状态及请求是否发送均可区分。隔离环境中核对实际 Rust 序列化、共享类型解析与客户端响应，不能只凭类型检查或命令名扫描通过。命令和事件随对应 PR 更新 [API 规范](API_SPEC.md)，明确标记尚未启用的行为。

### 阶段 5　验证前端乱序、清空与证据展示

| PR 与直接依赖 | 改动范围 | 测试与合入条件 |
| --- | --- | --- |
| PR-12　可见详情与执行结果，依赖 PR-10、PR-11 | [详情查询](../apps/desktop/src/features/sessions/use-session-detail.ts)、延迟补丁、明细事件和[完成 store](../apps/desktop/src/hooks/protobuf/session-completion.store.ts) 的版本比较。接入[Compose](../apps/desktop/src/features/compose/use-compose-request.ts)、Repeat、集合和未保存提示。临时 ID 可乐观更新，真实 ID 只读权威详情 | 验证基础版本数字、`null`、缺失三态，回退超限和更高 revision 恢复。检查两类详情均返回 `SESSION_DETAIL_UNAVAILABLE`，对照直接重开 SQLite、桌面启动清理与 Headless 重开。先测 VER-11 的连续失败与迟到补丁、ENTRY-07 的命令返回与真实详情缓存，完整乱序验收交 PR-13。接通 PR-07 的容量提示与 PR-10 的 Replay，对照 DB-15 全部分支和 DB-16 五组故障 |
| PR-13　事件与清空，依赖 PR-12 | [事件缓冲](../apps/desktop/src/features/sessions/use-session-events.ts)、[完成同步](../apps/desktop/src/hooks/protobuf/use-session-completion.ts)、[标签归属](../apps/desktop/src/features/sessions/session-containers.helpers.ts)与隧道恢复。用 `clearId` 区分尝试，按 `baseEpoch` 和 `sessionEpoch` 核对 `get_session_clear_state` | 按下方时序验收 VER-11、ENTRY-07。VER-07 / 15 / 17 / 18 使用可控 Promise。清空超过 5,000 条会话且目标墓碑已失效时，接收和 100 ms flush 都拒绝旧代次。覆盖重载、漏收、列表失败、跨代次乱序、缓冲超限和连续双回滚。旧事件不推进水位、不创建详情查询 |
| PR-14　Protobuf，依赖 PR-13 | [后端解码](../apps/desktop/src-tauri/src/commands/protobuf.rs)、[查询与展示](../apps/desktop/src/hooks/protobuf/use-protobuf-queries.ts) | 同序号更高版本刷新，重复版本无操作，MCP 水位不变。读前版本已变时返回 `PROTOBUF_EVIDENCE_STALE` 且不解码。读后迟到的旧结果不进入新键。核对 `expectedContentVersion`，详情已提交且详情、完成记录、请求与响应版本一致才展示。补齐 VER-12 的迟到错误分支，旧错误不得关闭新版本解码 |
| PR-15　Automation，依赖 PR-13 | 复用 PR-09 的证据原语，接入 `get_session_automation_traces`、共享 parser 及 [Inspector Automation](../apps/desktop/src/features/sessions/components/SessionInspectorAutomationPane.tsx) | VER-16 在 30 秒内更新同 ID。四类 trace 与 entries 来自同一快照，版本不符返回 `SESSION_EVIDENCE_STALE` 且无数据。单类失败不显示半套，旧响应不得覆盖新版本。分别验证 Pending、回退、不可用、HAR 和旧后端 |

**PR-13 事件与命令乱序验收。** 在实际事件缓冲与清空处理接入后，用可控 Promise 和可控计时器复用 PR-12 的查询与命令样本。

- **VER-11** 分别从已有完成版本和无完成记录开始，连续失败两次。确认第二次失败的 `visibleRevision` 更高。让第一次的详情和补丁迟到，再投递无版本的旧摘要并触发缓冲刷新。缓存、返回值和调用方均保留新快照。旧摘要不得改写详情，补丁较新时也不得拼接不同 revision。
- **ENTRY-07** 对 Compose、Repeat 分别验证明细先到且无查询、命令先到、已有更高 revision、返回前删除或清空。覆盖保存成功、失败回退、不可用和容量拒绝，检查列表与提示。在默认 60 秒缓存窗口内打开真实 ID 时只读取权威详情，不可用时显示对应提示，临时查询清除，已删除或未保留的 ID 不复活，执行结果可查看，上游只收到一次请求。集合结果也不得写入正式详情键。

**阶段门槛。** 按[VER-18 六个分支](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L456-L465)逐项记录。用 T 表示原隧道、S 表示已完成会话，U 和导入项 H 在两轮之间新增，V 在第二次清空后新增。N 的异步核对未返回、N+1 同代次再次回滚时，只由 N+1 双重核对后恢复一次。T 和 S 回原标签，截止值恢复到首次清空前的 t0，U、H、V 和用户新选择保留。独立删除和关闭标签优先。若 N+1 提交，样本中只保留第二次截止值 t2 后的 V，旧核对结果失效。另用真实桌面 IPC 复查会话、错误提示、Protobuf 和 Automation，不以浏览器模拟代替。

用户可见变化随各自 PR 同步中英文资源、[中文帮助](../apps/desktop/user-guides/zh-CN/)和[英文帮助](../apps/desktop/user-guides/en/)，核对 [UI 规范](UI_GUIDELINES.md)、[页面蓝图](PAGE_BLUEPRINTS.md)、[ADR-009](DECISIONS/ADR-009-agent-replay-and-temporary-rules.md) 与 [Agent Skill](../apps/desktop/src-tauri/resources/agent-skill/aiproxy/SKILL.md)。发布前保持说明与实际可用能力一致。

### 阶段 6　分别评审迁移与生产启用

**PR-16　完整候选构建、迁移与恢复演练。** 依赖 PR-14、PR-15 及其前置项。交付旧写者隔离措施、演练记录与回退步骤。用同一提交的桌面、capture CLI 和 MCP 构建隔离候选版本，接通真实启动与迁移入口、桌面批量和单条写入、独立抓包、不可变正文、正式读取及前端能力协商。使用隔离目录和真实文件库，核对实际数据路径和所有可写组合。仅调用测试迁移函数或模拟能力位不足以验收。常规构建和用户数据保持不变。

| 检查 | 必须提供的证据 | 不通过时 |
| --- | --- | --- |
| v1 升级与受保护旧写者 · MIG-01 | 用 `a9c3de89` 等具备 WP-05A 的 v1 写者建库。保留升级前成套备份。v1 桌面和可写 CLI 在 WAL / DDL 前以 `SchemaTooNew` 拒开 v2，数据和正文不变。恢复到独立目录后用匹配版本读回 | 保留 v1，修复版本检查或备份范围 |
| 无保护旧写者 · MIG-02 | 复核 PR-01 的隔离方案。用真实 `v0.21.2`（`ce2aa7cc`）生成 v0 库。验证新写者一次打开完成 v0 → v1 → v2。另注入 v2 步骤失败，只退到可重开的 v1，重试后核对序号、trace、索引、外键与外置正文。仅在一次性副本观察旧写者行为。释放目录锁后逐项实测默认桌面目录、CLI 显式目录与卸载重装，旧版均无法触及活动 v2 库及正文，文件和记录不变 | 无法隔离即暂停迁移。禁止只靠目录改名、并发锁或旧版自觉拒开 |
| 所有写者 · DB-14 | 在 v2 上核对共享单条原语、独立抓包、桌面批量与功能关闭期仍可写的路径。首次取 1，后续按每批每 ID 递增，不能绕过。不可达的旧写入组合需提供阻断证据。检查只读 MCP 能力报告和旧库兼容 | 任何可写路径漏维护版本即暂停迁移。只读诊断不能证明写者安全 |
| 真实恢复与外置正文 | 停写并取得目录所有权。按[冻结设计 §5](WP-05B_CONSISTENT_COMMIT_DESIGN.md#5-迁移与生产启用门槛)取得 SQLite 与正文一致快照。保留证据的恢复至少逐字节读回一份外置正文，按隐私策略排除的桌面临时会话须同时排除行与正文 | 单独验证恢复，不能用迁移事务回滚或仅检查 `user_version` 代替 |

**迁移门槛。** DB-10、DB-14、VER-04、MIG-01、MIG-02 及相关写者、隔离和恢复证据齐备，才可提交 v2 迁移评审。建议将实际迁移延至完整候选版本获准切换时执行，避免在两个评审之间产生额外的 v2 写入窗口。迁移评审通过不授权开启新写入器。

**PR-17　最终复验、生产切换与验收记录。** 依赖 PR-16。沿用已演练的完整候选版本，在隔离环境按最终配置复验。若迁移入口、目录布局、隔离措施或可写路径组合发生变化，原迁移结论不能直接沿用。须在新候选上重跑受影响的 DB-14、MIG-01、MIG-02 及相关迁移与恢复用例，更新证据并重新提交迁移评审，获批后才能切换。

1. 对照第 3 节核齐全部 69 项和子分支。每项结果关联候选提交，发生变更的路径重跑受影响用例。复核主动清理、真实退出、跨进程、故障容量上限，核对既有 WP-04A 可见摘要及 R02 独立抓包失败语义。
2. **性能与空间决策。** 通过最终桌面和独立读写路径复测 PR-05 的全部指标，按 PR-01 同一负载对照，复核磁盘增长。由预算确认人记录接受依据、最终生产批大小或提交节流方案。50 是上限，若持锁或查询延迟不可接受，调整后复测。性能或磁盘预算未决、缺少测量结果或复测不通过，均不得启用。
3. 按[PR 检查](../CONTRIBUTING.md#pull-request-checks)核对集成结果。对 Windows、macOS、Linux 分别记录文件发布、子进程、升级与恢复的原生结果。桌面与随包 CLI、MCP 版本一致。独立复审记录剩余风险和未覆盖项，未取得证据的场景不得标记通过。
4. **生产启用门槛。** 满足冻结设计 §5 的全部条件并取得启用批准后，一次性切换完整安全路径，再对支持的前后端声明能力。撤掉临时测试切换路径，保留旧数据读取与 legacy 解析。任一必需项失败时保持现行生产路径，禁止单独上线扩大回滚范围的事务。第一阶段不做运行时版本文件 GC。
5. 同步[架构](ARCHITECTURE.md)、[API](API_SPEC.md)、[发布指南](RELEASE_GUIDE.md)、双语帮助和实际回退说明。上线与回归证据齐全后再更新[技术债状态](TECH_DEBT_PLAN.md#L551)和 [R12](CODE_REVIEW_v0.21.1.md#L201)。完成声明限于数据库与正文引用的一致提交，单独报告捕获覆盖度。

**切换失败时的处理。** 尚未迁移时停止切换并保持原版本。已经迁移时先停止所有写者、隔离 v2 数据，优先评估前向修复。需要回退时在独立目录恢复升级前整套备份，核实版本、正文与证据一致后再用匹配旧版打开。披露恢复点后的数据损失。禁止原地降低 `user_version`、混用两套正文或把关闭功能开关当作回退。

## 3. 测试矩阵归属

下表链接到冻结文档中的原始断言。每个编号只计入一个负责汇总完整证据的 PR，前置工作与最终复验不重复计数。按阶段 1 至 6 分别归属 **0、19、21、10、16、3** 项。PR-01 提供夹具并预研 MIG-02，PR-16 正式验收 MIG-02，PR-17 复核全部 69 项。所有状态初始为「待执行」。

| 阶段 | 验收 PR | 编号与原始断言 | 项数 |
| --- | --- | --- | ---: |
| 2 | PR-02 | [DB-07](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L363)、[DB-10](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L366)、[ST-09](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L403) | 3 |
| 2 | PR-03 | [FILE-06](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L421)、[FILE-07](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L422)、[FILE-08](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L423) | 3 |
| 2 | PR-04 | [DB-01](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L357)、[DB-04](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L360)、[DB-06](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L362)、[DB-08](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L364)、[DB-09](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L365) | 5 |
| 2 | PR-05 | [DB-11](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L367)、[FILE-01](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L416)、[FILE-02](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L417)、[FILE-03](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L418)、[FILE-04](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L419)、[XPROC-01](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L425)、[XPROC-02](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L426)、[DISK-01](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L427) | 8 |
| 3 | PR-06 | [DB-02](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L358)、[DB-03](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L359)、[DB-05](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L361)、[DB-12](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L368)、[DB-13](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L369)、[ST-01](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L395)、[ST-02](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L396)、[ST-03](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L397)、[ST-04](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L398)、[ST-05](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L399)、[ST-06](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L400)、[ST-07](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L401)、[ST-08](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L402)、[ST-10](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L404)、[ST-11](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L405)、[ST-12](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L406) | 16 |
| 3 | PR-07 | [FILE-05](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L420)、[FILE-09](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L424) | 2 |
| 3 | PR-08 | [ENTRY-02](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L472)、[ENTRY-04](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L474)、[ENTRY-06](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L476) | 3 |
| 4 | PR-09 | [ST-13](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L407)、[ST-14](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L408)、[VER-05](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L441)、[VER-10](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L446)、[ENTRY-03](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L473) | 5 |
| 4 | PR-10 | [ENTRY-01](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L471)、[ENTRY-05](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L475) | 2 |
| 4 | PR-11 | [VER-04](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L440)、[VER-08](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L444)、[VER-13](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L449) | 3 |
| 5 | PR-12 | [DB-15](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L371)、[DB-16](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L372)、[VER-06](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L442)、[VER-09](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L445) | 4 |
| 5 | PR-13 | [VER-07](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L443)、[VER-11](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L447)、[VER-15](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L451)、[VER-17](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L453)、[VER-18](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L454)、[ENTRY-07](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L477) | 6 |
| 5 | PR-14 | [VER-01](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L437)、[VER-02](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L438)、[VER-03](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L439)、[VER-12](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L448)、[VER-14](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L450) | 5 |
| 5 | PR-15 | [VER-16](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L452) | 1 |
| 6 | PR-16 | [DB-14](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L370)、[MIG-01](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L483)、[MIG-02](WP-05B_CONSISTENT_COMMIT_DESIGN.md#L484) | 3 |
| **合计** | **15 个分项验收 PR** | **DB 16、ST 14、FILE 9、XPROC 2、DISK 1、VER 18、ENTRY 7、MIG 2** | **69** |

## 4. 建议验证命令与交付记录

以下命令从仓库根目录执行，供获准实施后按影响选择。桌面 Rust 验证前按[构建指南](BUILD_RUN_PACKAGE_GUIDE.md)准备同平台 sidecar，构建会写入共享产物目录。PR-03 的 FILE-07 须分别运行桌面和 CLI 测试，PR-05 用桌面夹具复测，PR-06 在新批量路径复跑桌面分支。PR-14、PR-15 涉及后端和共享契约时也要运行对应 Rust、共享类型与 API 检查。开 PR 前另按[贡献指南](../CONTRIBUTING.md#pull-request-checks)执行集成检查，发布按[发布指南](RELEASE_GUIDE.md#1-发布前统一检查)执行。计划本身不授权构建、测试、迁移、提交或发布。

```bash
# Stages 1–2, including the CLI caller for FILE-07
cargo test -p aiproxy-db -p aiproxy-capture-store -p aiproxy-capture

# Desktop baseline (PR-01), FILE-07 (PR-03, PR-06), measurement (PR-05), stages 3–5
node scripts/build-mcp-sidecar.mjs --profile debug
cargo test -p aiproxy-desktop --bin AIProxy

# Evidence readers and shared contracts (stages 4–5)
cargo test -p aiproxy-mcp
pnpm check:api-contract
pnpm --filter @aiproxy/shared-types test

# Stages 4–5
pnpm typecheck
pnpm --filter @aiproxy/desktop test src/features/sessions src/features/compose src/hooks/protobuf src/services
pnpm --filter @aiproxy/desktop test src/i18n/index.test.ts src/features/docs/docs-navigation.test.ts

# Stage 6
cargo fmt --check --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm lint
pnpm test
```

**结果记录。** 每个 PR 按[任务卡](AI_TASK_CARD.md)记录提交、平台、构建模式、数据库版本、实际命令、命中的测试名及编号。对每个故障分支另记注入位置、时序控制、预期、实测、脱敏证据路径和未覆盖原因。只跑包级测试不能证明子进程崩溃、跨进程旧引用、历史二进制隔离、原生桌面 IPC 或升级回退成功，须附相应运行记录。仅使用合成样本和隔离目录。
