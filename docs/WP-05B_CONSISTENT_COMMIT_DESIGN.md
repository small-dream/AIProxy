# WP-05B 数据库与正文引用的一致提交（设计与测试基线已冻结）

| 项目 | 内容 |
| --- | --- |
| 状态 | **第六轮评审通过，设计与 69 项测试矩阵已正式冻结。§6 的 36 项决定全部采纳。** |
| 冻结日期 | 2027-01-02 |
| 评审基线 | `dev` 的 `a9c3de89` 及第四至第六轮文档修订。生产代码与 `5185335d` 相同。旧版对照为 `v0.21.2`（`ce2aa7cc`）。 |
| 实施状态 | 生产实现尚未批准，R12 未修复、未验收。Schema v2 迁移和生产启用须分别评审，第一阶段不批准运行时版本文件 GC。 |
| 依据 | [技术债治理计划](TECH_DEBT_PLAN.md) WP-05B、[v0.21.1 审查 R12](CODE_REVIEW_v0.21.1.md#L201) |
| 适用范围 | 桌面全部会话写入入口（抓包批、Compose、Repeat、集合执行、Agent 回放）、独立抓包写入、数据库与 BodyStore、容量和退出清理、详情与完成事件、Inspector 的 Protobuf 与 Automation、升级和回退 |

> [§3 设计](#3-已冻结的设计)和[§6 决定](#6-已采纳的设计决定)作为后续实现依据。[§4 测试矩阵](#4-冻结测试基线)保留第六轮的编号、分支和断言，全部待实现验证。生产启用须满足[§5 门槛](#5-迁移与生产启用门槛)。现行运行时契约仍见 [API 规范](API_SPEC.md)。

### 评审与验收对应关系

**第四轮修订**

| 评审项 | 设计位置 | 主要验收 ID |
| --- | --- | --- |
| 1. 旧写者与 v2 库隔离 | §2、§5 | WP05B-MIG-01、WP05B-MIG-02、WP05B-DB-14 |
| 2. 首次写入失败后的正文清理 | §3.2 生命周期与清理 | WP05B-FILE-05、WP05B-FILE-09 |
| 3. 退出清理与已准入写任务互斥 | §3.2 退出与启动 | WP05B-ENTRY-04、WP05B-ENTRY-06 |
| 4. 清空窗口与本轮基准代次 | §3.3 清空协议 | WP05B-VER-07、WP05B-VER-15 |
| 5. Compose / Repeat 结果与正式详情缓存隔离 | §3.3 桌面缓存与前端失效 | WP05B-ENTRY-07 |
| 6. Automation 四类 trace 版本绑定 | §3.3 Automation | WP05B-VER-16 |
| 7. 淘汰删除持续失败时的容量上限 | §3.1 容量与准入 | WP05B-DB-15 |
| 验收修正 A. 重开 SQLite 与桌面重启 | §3.2 退出与启动 | WP05B-VER-12 |
| 验收修正 B. Protobuf 版本不符时拒绝解码 | §3.3 Protobuf | WP05B-VER-14 |

**第五轮修订**

| 评审项 | 设计位置 | 主要验收 ID |
| --- | --- | --- |
| P1-1. 满容量时保护写入失败前的旧证据 | §3.1 容量与准入 | WP05B-DB-16、WP05B-DB-15、WP05B-ST-08 |
| P1-2. 清空后拒绝迟到的摘要与完成事件 | §3.3 会话事件的代次、清空协议 | WP05B-VER-17、WP05B-VER-07 |
| P1-3. 异步核对清空结果期间恢复加密隧道 | §3.3 清空协议与隧道恢复 | WP05B-VER-18、WP05B-VER-15 |
| 契约修正 A. 倒序 Pending 不产生失败回退 | §3.1 同批同 ID 的版本、事件与失败基础版本 | WP05B-ST-08、WP05B-DB-02 |
| 契约修正 B. Replay 成功保证的截止点 | §3.1 写入结果与可见性 | WP05B-ENTRY-05 |

**第六轮修订**

| 评审项 | 设计位置 | 主要验收 ID |
| --- | --- | --- |
| 同一代次下连续两次清空回滚，前一次核对尚未结束 | §3.3 清空协议与隧道恢复 | WP05B-VER-18、WP05B-VER-15 |
| 同批 Pending → Terminal 淘汰失败后的通知次数 | §3.1 容量与准入 | WP05B-DB-15、WP05B-ST-10 |

## 1. 目标与命名

本工作包的目标是 **“数据库与正文引用的一致提交”**，不是“完整证据原子性”。

- **提交成功**只表示：一次写入的摘要、详情、正文引用、完成记录、规则 trace 与版本号在同一个数据库事务中可见，且数据库引用的正文文件在提交时已经存在于不可变路径；其持久性边界见 §3.2，不包含操作系统崩溃/断电保证。
- 捕获预算降级可能丢弃正文、规则 trace、trailers 或 Header；这些覆盖度仍由既有预算状态、验证层与报告表达，本包不改变、不把它们包装成“完整证据”。
- 本包区分三个身份：`completionSequence`（首次完成顺序与 MCP 水位）、`contentVersion`（已提交证据版本）、`visibleRevision`（最新可见详情快照，进程内不持久化）；不改变完成水印语义，不引入跨视图全局事件序号，也不定义整个 M4 案例存储格式。
- **正式证据只来自已提交读取**；桌面可见详情缓存（含失败回退）只服务于 UI，不得作为验证、捕获成功或规则证据的输入。
- WS 消息不属于本包的会话事务单元：它由独立 collector 事务写入，不随摘要/详情/规则 trace/完成记录原子提交，也不纳入“一致提交”承诺。

## 2. 已核实的现状与约束

1. **桌面批量写入不是外层事务，trace 错误目前还会被吞掉**：`bootstrap/repository.rs::persist_session_batch_full` 在一个 DB 锁内逐条调用 `persist_session_rows`，后者调用 `sessions::upsert_session`（自建事务）并按 trace 类型分别写入；会话 upsert 失败只回退该条可见结果，不会回滚整批。四类 trace 各自提交，单项失败仅记日志且不会把会话标为未提交，因此现状可能出现“摘要/详情/完成记录已提交、trace 缺失或只提交了部分类别”的会话。
2. **已有 `_in_tx` 原语可作为起点，但目前不足以直接保存点编排**：`sessions::upsert_session_in_tx`、`rules::replace_{rewrite,map}_runs_in_tx` 已存在；`replace_script_runs_for_session`/`replace_throttle_runs_for_session` 还没有 `_in_tx` 版本。现有 `_in_tx` 只接受 `&rusqlite::Transaction`，而 `Savepoint` 只解引用为 `Connection`，不能直接当作 `Transaction` 传入；公开写入函数又会自行 `BEGIN`，不能在外层事务内调用；这些 `_in_tx` 目前均为 `pub(crate)`，`capture-store` 无法跨 crate 直接调用。`capture_runs::upsert_run_session` 已在一个事务内写入运行归属与证据，并保持失败向上传播、影响运行状态的语义，不能套用桌面的“单条失败、其余继续”。
3. **正文文件先于数据库写入且路径固定**：桌面写库前调用 `spill_session_bodies_to_disk`，`BodyStore` 默认使用 `<session_id>/<kind>.body` 并原子替换；SQLite 回滚无法恢复已替换的文件。旧 `<kind>.body` 必须保持只读兼容，不重写旧数据。
4. **失败可见性是有意设计**：`update_session_cache_and_emit` 只在 `committed` 时刷新已缓存详情并清除失败回退，否则 `remember_failed_write` 保留有界的内存回退详情；摘要缓存与 `session-upsert` 在成功和失败时都仍更新（见 §2.9）。`get_session_detail` 在失败缓存存在时优先返回最新详情。必须保留“失败也可看最新详情”的意图，同时让前端知道它不是正式已提交证据。
5. **`completionSequence` 不能充当内容版本**：`session_completions` 的重复终态写入保留首次序号；现有 `session-completed` 只携带 `sessionId` 与 `sequence`，前端完成状态只接受更大序号，Protobuf 查询键也以完成序号作为内容版本。重复终态成功或失败都可能让正文/详情与旧解码结果错配。
6. **存在两套读者边界**：桌面 `AppState` 的缓存/失败回退详情与 MCP/CLI 的只读数据库查询是不同路径；MCP/CLI 先取数据库引用、再打开正文文件，因此内存 pinned 集合不能保护跨进程读者。
7. **既有测试基线**：`bootstrap/mod.rs` 的失败终态详情冷/热读取测试、同批 Pending → Terminal 的两次摘要与一次完成通知测试、淘汰失败恢复时的一次终态摘要与一次完成通知测试，以及 `session_completion.rs` 的重复终态保留序号测试必须保持意图；独立 catch 的 trace 写入失败影响运行状态的测试必须保留。
8. **脚本 trace 外键在提交前后都会破坏证据**：`script_runs.rule_id` 仍带 `REFERENCES script_rules(id) ON DELETE CASCADE`（Rewrite/Map 的规则外键已在 WP-05A 基线移除）。脚本执行后、终态落库前删除脚本规则可能触发外键失败；改为保存点后可能升级为“整条终态会话回滚”。终态提交后再删除规则则会级联删除历史 `script_runs`/`script_run_entries`，而 `session_completions` 与内容版本不变。此外，现有外键重建只在 `user_version=0` 的基线执行，既有 v1 库不会自动修复；v2 迁移在单事务内运行，`PRAGMA foreign_keys=OFF` 不能直接放在迁移体中。
9. **下游详情/内容补丁与摘要事件**：`get_session_detail_content` 与桌面失败回退详情共用 `read_session_detail`，因此证据状态/版本不能只加到首个详情响应而漏掉延迟内容补丁；另外现有失败写入仍会更新摘要并发出 `session-upsert`，但它不携带“未提交”状态，无法单独驱动已打开 Inspector 更新可见状态。
10. **Pending 与 Terminal 各自生成快照，正文可能重复落盘**：pending 快照只带请求正文，终态由另一套详情构造重新生成请求与响应引用；`spill_session_bodies_to_disk` 只改写桌面持久化层的详情副本，代理栈不持有落盘后的 `file_path`。因此达到 256 KiB 门槛的请求正文在常规 `pending→terminal` 中会落盘两次；固定路径下是覆盖，版本路径下会留下两个 request 版本文件。
11. **桌面单连接与 WAL 前提**：桌面进程只打开一个可写连接并由所有 IPC、采集写入与删除共用同一个 `Arc<Mutex<Connection>>`；可写打开设置 WAL、`busy_timeout=5000` 与 `foreign_keys=ON`，MCP/CLI 使用独立只读连接（`busy_timeout=5000`、`query_only=ON`）。同进程读取等待首先来自内存互斥锁；WAL 下跨进程只读连接不被未提交写事务阻塞，只能看到提交前或提交后的快照；另一写连接才会争用写锁。
12. **单条写入是生产入口，当前与批路径分叉**：`AppState::upsert_session_async` 经 `Repository::persist_session_full` 调用与批路径相同的 `persist_session_rows`；生产调用方只有 Compose 发送（含 Sessions 的 Repeat，`commands/compose.rs`）、集合批量执行（`commands/collections.rs`）和 Agent Control replay（`agent_replay.rs`）。这些入口各生成新 ID 会话并一次性写入终态（集合逐项提交，不把整个集合聚成一个事务），没有恢复/导入等额外单条用途。若只迁移批路径，它们会继续沿用吞 trace 错误、标 `committed` 且单独决定正文路径的实现，形成入口分叉。注意三条直接入口当前不携带规则 trace（数组为空），现有真实 trace 缺失风险主要在代理批路径；但通用单条 API 及未来带 trace 或正文更新的调用仍受旧实现影响。Agent Send 经代理抓包队列进入批路径，不是额外单条入口。
13. **Agent Send 只从缓存判断“已捕获”**：Agent Send 虽走批路径，但 `wait_for_capture` 读取摘要/详情缓存，不检查写入是否已提交；失败回退也会呈现终态摘要，因此可能把仅存在于内存回退的会话报告为 captured。设计需让依赖捕获结果的调用方检查已提交完成记录或 `evidenceState=committed`。
14. **自动化验证的读取边界仍不完整**：`verification_detail` 虽绕开桌面详情缓存，但摘要/详情、完成记录、Rewrite/Map trace 分多条 SELECT（只在同一把桌面连接锁内，不是同一 SQLite 读事务），且不覆盖 Script/Throttle；`completed_verification` 还在 watermark、候选、详情之间多次加解锁。Offline/Proxy baseline 与 session rewrite wait 使用 `read_session_detail`，可能读到失败回退：offline baseline 的 ID 会无条件进入 `evidenceSessionIds`；proxy baseline 只作请求输入、不进入正式捕获证据，但失败回退仍会改变请求模板；session rewrite wait 则可能把失败回退正文与另一次 DB 读取的旧 trace 拼接。Agent Send 的 `wait_for_capture` 也读取同一可见详情缓存。
15. **失败回退有界且可能完全不可用**：失败回退最多 50 条、估算驻留 16 MiB；单项超过 16 MiB 时不入队，但失败标记保留；标记存在而回退缺失时，详情读取返回 `INTERNAL_ERROR` 且不调用 DB loader，不会在同进程内静默回退旧行。进程结束时内存标记与回退丢失。直接重开未清理的 SQLite 可读到旧提交，正常启动桌面会先清空会话。当前没有“最新详情不可用”的稳定错误码与 UI 状态。
16. **可见详情缺少独立快照标识**：现有详情载荷没有 `visibleRevision`，内容补丁只按对象身份与查询失效状态守卫；连续失败写入时 `evidenceState`、`evidenceContentVersion` 与基础版本可能完全相同，旧补丁仍无法与更新的可见快照区分。
17. **批写入允许同一 ID 多个槽位，且没有批前/事务内版本区分**：采集批可由任意快照组成，现有测试已覆盖同 ID 的 pending+terminal；持久化 API 不按 ID 去重。改成单外层事务后，后续槽位读到的是事务内尚未提交的版本；外层回滚时不能把它当批前已提交基础版本，外层成功时也必须明确同 ID 多终态的完成事件规则。
18. **Agent Replay 的返回契约与持久化结果脱节**：Replay 先构造 `ReplaySessionResult { newSessionId, ... }`，再调用返回 `()` 的 `upsert_session_async`；持久化失败时仍返回成功 `newSessionId`。`API_SPEC.md` 明确承诺 Replay 结果持久化为新会话。Compose 返回 `ProxySessionDetail`，集合执行返回 `Vec<ProxySessionDetail>`，均与 Replay 的返回结构不同。
19. **旧写者有两代行为**：[v0.21.2 的可写打开](https://github.com/small-dream/AIProxy/blob/ce2aa7cc22296fbcc42caf3b6d123fe02bba5937/crates/db/src/connection.rs#L337-L362) 未检查 `user_version`，直接设置 WAL 并运行[历史迁移](https://github.com/small-dream/AIProxy/blob/ce2aa7cc22296fbcc42caf3b6d123fe02bba5937/crates/db/src/schema.rs#L532-L544)。该版本新建的库为 v0，旧桌面和可写 CLI 可能改写未来库，旧 MCP 也不能保证报告版本过新。`0834bc10`（WP-05A）才引入[写前版本检查](../crates/db/src/connection.rs#L380-L389)。只有具备该保护且最高支持 v1 的写者才保证对 v2 返回 `SchemaTooNew`。
20. **前端清空墓碑有界，不能单独保证清空后的迟到信号安全**：会话墓碑上限为 5,000，而摘要上限为 15,000；当前清空收集的 ID 也未完整覆盖 `closedSessionIds` 与仅存在于详情查询缓存中的 ID。新增明细事件必须另有“只刷新已存在查询”及清空代次/存活守卫，不能只依赖墓碑。
21. **提交与可见性定稿之间没有读取同步**：写入任务持有会话生命周期锁并完成提交/缓存更新，但 `read_session_detail` 不取该锁；详情缓存未命中时 `get_or_load_detail` 先释放缓存锁再读数据库。因此在 COMMIT 之后、cache/revision 定稿之前，冷读可取得新数据库正文却仍使用旧 revision/无 revision 绑定；热读则可能返回旧缓存。必须用 per-ID 发布门/token 或等价协议覆盖该窗口。
22. **Protobuf 解码没有预期证据版本**：当前 `decode_session_protobuf` 输入不含 `expectedContentVersion`，后端只检查完成记录存在后读取当前详情；查询键中的“完成版本”实际是 `completionSequence`（仅使用完成序号）。后端可能读到 v2 而前端仍将其填入 v1 查询键，缺少“请求预期/实际读取/响应回传/展示”四处一致的绑定。
23. **Replay 成功返回前可能被本次写入触发的淘汰删除**：摘要缓存淘汰优先选择非关注主机；当历史摘要已满且旧会话都在关注主机时，新 Replay 会话作为非关注主机可能在同一 `update_session_cache_and_emit` 中被淘汰并触发数据库删除。当前 Replay 拿不到写入结果。即使知道事务曾提交，仍须在生命周期锁内核对本次淘汰后的保留状态。[Agent Control](../apps/desktop/src-tauri/src/agent_control.rs#L183-L224) 在命令执行后还会写审计并发送 IPC 响应。
24. **首次写入失败可能只有文件、没有数据库行**：[严格删除](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L1208-L1299)只对删除前查到的 ID 清理目录。这保护了未知 ID 和仅前端导入项，却漏掉了正文已落盘、首个事务回滚的可见会话。
25. **退出清理没有取得会话生命周期锁**：[退出时停止 collector](../apps/desktop/src-tauri/src/commands/proxy.rs#L1529-L1532) 不等待其已准入的独立写任务。[退出清理](../apps/desktop/src-tauri/src/main.rs#L566-L574)直接调用 `clear_session_storage()`，可能在 spill 和数据库提交之间摘除正文目录。
26. **清空开始事件没有给出本轮基准**：[现有载荷](../apps/desktop/src-tauri/src/bootstrap/events.rs#L5-L10)只有隧道与导入边界。页面重载或漏收事件后，前端最后见到的代次可能落后于后端。
27. **请求结果能写进详情查询**：[Compose](../apps/desktop/src/features/compose/use-compose-request.ts#L54-L68) 与 [Repeat](../apps/desktop/src/features/sessions/use-session-context-actions.ts#L494-L503) 都将命令响应写入真实 ID 的详情键。[全局查询默认值](../apps/desktop/src/app/providers/AppProviders.tsx#L99-L104)为 60 秒，先到的明细事件可能因尚无查询而被忽略。
28. **Automation 独立缓存四类 trace**：[面板](../apps/desktop/src/features/sessions/components/SessionInspectorAutomationPane.tsx#L509-L530)仅按类型和 ID 查询，缓存 30 秒。[四个命令](../apps/desktop/src-tauri/src/commands/rules.rs#L62-L205)分别读取，缺少共同的证据版本。
29. **摘要上限并非故障下的硬上限**：[淘汰删除失败](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L1090-L1114)会把摘要放回队首。[已有测试](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L3029-L3087)覆盖一次超限及下次恢复。若每批都恢复旧条目又继续接收新 ID，摘要与关联索引会持续增长。
30. **失败摘要也参与容量淘汰**。[更新旧摘要不改变入队顺序](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L625-L643)。[现有更新流程](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L991-L1007)先按摘要淘汰再处理持久化结果，故旧 ID 更新失败后，同批新增的失败摘要仍可能挤掉它。
31. **摘要与完成信号各有独立入口**。[摘要订阅](../apps/desktop/src/features/sessions/use-session-events.ts#L219-L224)按有界墓碑过滤。[完成订阅](../apps/desktop/src/hooks/protobuf/use-session-completion.ts#L69-L76)以[本地已见最大序号](../apps/desktop/src/hooks/protobuf/use-session-completion.ts#L124-L133)为清空边界，无法识别清空前已提交却尚未送达的更大序号。
32. **隧道恢复依赖同步解除墓碑**。[后端](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L651-L661)先发 `sessions-restored`，再[逐条重发隧道](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L510-L526)。[前端](../apps/desktop/src/features/sessions/use-session-events.ts#L360-L378)目前同步恢复截止值并解除本轮墓碑。若改为异步确认，重发可能先被[隧道订阅](../apps/desktop/src/features/sessions/use-session-events.ts#L424-L430)丢弃。[两个列表命令](../apps/desktop/src-tauri/src/commands/sessions.rs#L196-L227)分别返回普通会话与加密隧道。

## 3. 已冻结的设计

### 3.1 数据库事务与保存点

**写入单元与范围**

- 桌面一批最多 50 个快照共享 **1 个外层事务**（`BEGIN IMMEDIATE`，避免升级写锁时的竞态）；每个批内槽位是一个 `SAVEPOINT wp05b_session_<n>`。`n` 是批内槽位序号而非 session id；同一会话的 pending 和 terminal 可占用两个槽位，必须各用独立保存点，不得合并。
- **全部桌面入口统一**。不保留单条写入的独立事务实现；`upsert_session_async`/`persist_session_full` 改为以“批=1”调用上述批量事务写入器，并继续经 `update_session_cache_and_emit` 更新缓存与事件。Compose（含 Repeat）、集合执行与 Agent 回放因此和抓包批共用保存点、错误分类、不可变正文路径、内容版本与未提交语义。集合批量执行仍是逐项独立提交，不跨条目聚合事务；Agent Send 已随代理抓包批落库，不额外重复写入。单条迁移还要消除现有取消窗口：调用方 future 不能仅在自身作用域持有生命周期锁、让已 `spawn_blocking` 的写任务在锁释放后继续；应像批路径一样把锁 guard 移入已准入写任务，并保证返回前完成提交、缓存更新与事件发布。退出须另行等待这些写任务，见 §3.2。
- **单条入口必须返回持久化结果**。`upsert_session_async` 返回结构化结果，或新增等价的 `upsert_session_with_outcome` 供所有单条入口使用。`admitted` 表示是否准入，`committed` 表示该次写入是否提交，`retained` 表示该会话是否在最终保留集内。准入拒绝时三者均为 `false`，只附结构化原因。已准入但被淘汰时保留实际提交结果，`retained=false`。仅最终可见的会话分配 `visibleRevision`。Compose / Repeat / 集合在内部检查结果，未保存时提示用户，公开响应形状不变。Replay 仅在 `committed && retained` 且在生命周期锁内完成本次淘汰后可查询时返回成功 `ReplaySessionResult`。
- 一个会话单元只包含：摘要/详情 upsert、正文引用（不可变版本路径）、四类规则 trace（Rewrite/Map/Script/Throttle）、完成记录插入或证据内容版本递增。trace 不拆成独立事务，也不在会话单元之外提交。
- WS 消息不在会话单元内：由独立 `ws_collector`/`insert_ws_message_at_generation` 以自动提交语句写入；生命周期锁只串行化会话写与 WS 写，不构成原子可见。WS 不随摘要/详情/trace/完成记录回滚或提交，仅会话删除/清空通过外键级联在同一删除事务中删除 WS 行。同类独立写入还包括 test timeline、Protobuf binding/descriptor、Headless capture run 与前端 HAR 导入；本包不改变其语义，也不把它们纳入“一致提交”承诺。
- 会话单元成功：`RELEASE SAVEPOINT`。可隔离的单条会话错误：`ROLLBACK TO SAVEPOINT` 并 `RELEASE`，记录该条失败结果，继续其余会话。只有全部会话处理完、外层事务 `COMMIT` 成功，才把成功结果标记为 `committed`；外层提交失败则整批按失败处理。
- **保存点粒度**。每个批内槽位对应一个会话快照，包含该快照的全部 trace 和完成记录。可隔离的 trace 错误回滚整个槽位，不单独提交其余部分。WP05B-DB-12 验收批中间的 trace 失败。
- **已接受的批级持久性窗口**。现状逐条提交，批中途崩溃会保留此前已提交的会话（但 trace 可能不完整）；改为单个外层事务后，`COMMIT` 前的进程崩溃、连接中断或未捕获错误会回滚整批（≤50 个快照，同一会话的 pending+terminal 可占两个槽位），此前已 `RELEASE` 的保存点不会留下部分行。这是用更大的崩溃丢失窗口换取批内一致，不得宣称与现状具有相同持久性；由 WP05B-DB-11 验收。
- **重试语义**：本包不引入后台重试、持久重排队或补偿。只有同一会话之后再次收到快照并成功提交（典型为 pending→terminal，或调用方显式再次投递同一 ID），才按该次提交结果刷新可见详情并替换回退；若该快照是已提交终态，才补发完成事件。终态失败后若不再有该会话快照，数据库停留在更早状态（可能仍是 pending，或从未有该会话），失败回退只保留在有界内存中，重启/淘汰后丢失。不要用“保持现有重试语义”暗示存在自动恢复。
- **批量事务编排**。`aiproxy-db` 提供统一写入器，负责外层事务、每个槽位的保存点、错误分类、四类 trace 写入和完成序号及版本读取。由 db 层封装 `Transaction` 与 `Savepoint` 的句柄差异。`capture-store` 仅负责领域对象与行的转换及结果映射。桌面单条入口也委托该写入器。

**错误分类（fail-closed）**

| 类别 | 示例 | 处理 |
| --- | --- | --- |
| 可隔离单条错误 | 明确约束/校验错误、可恢复的行编码错误、可控的触发器 `RAISE(ABORT)` | 回滚该会话 `SAVEPOINT`；其余条目继续；返回结构化失败原因 |
| 连接/事务级错误 | `SQLITE_FULL`、`SQLITE_IOERR*`、`SQLITE_BUSY`/`LOCKED`（提交或保存点阶段）、`SQLITE_CORRUPT`/`NOTADB`、`SQLITE_READONLY`、`SQLITE_NOMEM`、连接失效、外层事务失效 | 终止整批，回滚外层事务；不得提交其余条目 |
| 保存点本身失败 | `ROLLBACK TO`/`RELEASE` 失败 | 放弃整批并回滚外层事务 |
| 外层提交失败 | `COMMIT` 失败 | 整批失败；不得出现半提交完成记录或完成事件 |
| 未知错误 | 未分类 SQLite/领域错误 | 默认按连接/事务级错误处理（不能乐观继续） |

- 分类应基于结构化 `DbError`，优先检查 `DbError::QueryFailed.source` 中的 `rusqlite` 错误码/扩展码；不要把错误文本当分类依据。分类器由 `aiproxy-db` 提供；桌面与独立抓包（capture CLI）共用分类逻辑但采用不同继续策略（桌面逐条保存点隔离，CLI 快速失败），`capture-store` 只做转换/映射，不承担分类或事务编排；测试按类别注入。
- `RAISE(ROLLBACK)` 可能以约束类错误码暴露，但不能仅按错误码判为可隔离：回滚后必须检查外层事务状态（例如 `Connection::is_autocommit`）并确认保存点/外层事务仍有效；外层事务已消失时整批失败。
- 独立抓包继续使用现有 `capture_runs::upsert_run_session` 的单事务快速失败语义：新增 trace 类型必须纳入同一事务；失败向上传播并影响运行状态，不引入桌面式继续策略。

**同批同 ID 的版本、事件与失败基础版本**

- 每个 ID 首次进入外层事务时记录 `batchBaseVersion`（批前已提交的 `contentVersion`；尚无完成记录为空）；事务内 `workingVersion` 记录本次事务内已成功写入但尚未提交的版本。两者不得混用。
- **版本递增口径（冻结）**：一个外层事务对每个 ID 的最终已提交终态证据最多递增一次 `contentVersion`。批内第一个成功终态槽位把 `workingVersion` 从 `batchBaseVersion` 推进一档（无历史记录时由触发器得到 1）；同批后续成功终态槽位复用该版本，不再递增。若该槽位失败并回滚，不计为成功；后续成功槽位仍可作为本批第一个成功终态递增。纯 pending 或在提交前全部失败时不递增。`RELEASE SAVEPOINT` 不等于已提交，外层回滚会撤销事务内递增。
- 同 ID 的槽位必须保持生命周期顺序（pending 只能在 terminal 之前）。倒序判定以该 ID 的**生效状态**为准：批前已提交的完成记录/终态 summary，或本批此前成功写入的 terminal 槽位；本批中失败并回滚的 terminal 不使后续 pending 变成非法。terminal 后出现的 pending 槽位被校验拒绝：不写库、不产生回退/明细事件、不进入最终可见选择（内部结果可记录校验错误），也不改变 `batchBaseVersion`/`workingVersion`。**最终可见槽位**定义为该 ID 最后一个通过校验且产生持久化结果的成功或失败槽位。
- **外层 `COMMIT` 失败**：所有通过校验的槽位为未提交；每个 ID 的失败 `baseContentVersion` 一律为 `batchBaseVersion`，不得使用事务内 `workingVersion`；不发 `session-completed`。仅对最终保留的 ID 发布其最后可见槽位的失败回退或不可用状态。
- **外层 `COMMIT` 成功**：
  - 该 ID 的已提交终态证据取**最后一个成功终态槽位**；失败槽位的基础版本 = 它之前最后一个成功终态槽位的版本（若存在且随本次提交），否则为 `batchBaseVersion`。该版本必须是本次实际提交的版本或批前已提交版本。
  - 每个最终保留的 ID 的 `session-completed` 只在该 ID **最后一个成功终态槽位**之后发布一次，使用该槽位的 `sequence` 与最终 `contentVersion`；若最终可见槽位是失败回退，则先完成该成功终态的完成通知，再发布失败明细，使前端先更新已提交版本。被后续槽位覆盖的中间成功终态只存在于事务内部，不单独发布完成事件。
  - 常规路径按槽位顺序发布 `session-upsert`，淘汰删除失败恢复的 ID 按下文 DB-15 规则只发一次最终摘要。事件随附 `sessionEpoch`，摘要不携带证据版本或提交状态。`session-detail-updated` 每个 ID 只按**最终可见槽位**发布一次；最终缓存与详情取该 ID 最后通过校验的可见槽位（成功或失败回退），校验拒绝的槽位不参与。因此数据库外部读者只会看到每个 ID 的最终详情状态与最终版本；UI 摘要 upsert 可能短暂反映中间摘要，但最终收敛到最后可见槽位且不携带提交/版本语义。
- ST-12/ST-13/ST-14 分别覆盖：两次终态成功后外层成功、先成功后隔离失败、两次终态后外层失败。

**写入结果与可见性**

- 已准入且最终可见的会话结果除上述标志外还包含 `session_id`、失败原因（结构化）、`completion_sequence`、`evidence_content_version`、`base_content_version`（失败时）、`visible_revision`、失败回退可用性及原因。完成序号与内容版本必须在 `COMMIT` 前于事务内回读并随数据库事实带出；任一项回读失败都使该写入失败，不得返回 `committed=true` 后才发现序号/版本未知。`COMMIT` 是阻塞写入任务的最后一步，之后不再做可能失败或 panic 的数据库工作；外层提交成功前不能对外发出完成事件或把缓存当作已提交。
- **两阶段定稿与任务崩溃边界**：数据库阻塞任务在 `COMMIT` 前只构造数据库事实（槽位结果、失败原因、`completion_sequence`、`content_version`、批前基础版本与最终版本），`COMMIT` 为任务内最后一个数据库动作；提交成功后只允许无失败、无 panic 的返回，不得再有回读、落盘、日志格式化等操作。存活运行期的数据库任务 `spawn_blocking` JoinError 或锁中毒因此只能发生在提交前：事务回滚、按未提交处理，基础版本可为未知。若实现无法保证这一结构（提交后仍有可失败/panic 操作），必须单独建模“提交结果未知”，先通过不受原毒锁影响的新连接权威读取核对，再决定发布失败还是完成事件；禁止把可能已提交的任务直接当未提交并抑制完成事件。
- **先确认事务结果，再确定可见状态**。`visibleRevision`、失败回退可用性、最终 `evidenceState` 与对外结果/事件在确认提交或回滚后，由 `AppState` 在仍持会话生命周期锁的可见性定稿阶段分配/判定并合成，不能提前在数据库任务里构造。定稿本身不再改写会话证据。需要删除已有行的容量淘汰使用独立的严格删除事务，在同一生命周期锁内确定最终保留集后再发布，不能并入证据写入的提交结果；若提交成功后缓存/定稿阶段失败，不得改写已提交事实或发送 `uncommitted`/普通失败信号，应记录结构化错误并通过权威已提交读取恢复缓存与完成通知；只有无法确认 `COMMIT` 是否完成时才走上述“提交结果未知”核对路径。已准入的单条入口须等待本阶段结束，按最终保留状态返回结果。运行时关闭期间的 JoinError 不用于发布 UI 事件。
- 对已准入且最终保留的会话，桌面按提交结果更新缓存。
  - `committed=true`：刷新摘要/详情缓存，按提交后的序号/内容版本发事件；
  - `committed=false`：保留有界失败回退详情（最新摘要与正文引用可用于 UI 展示），该失败槽位不发完成事件。同 ID 存在成功终态槽位时仍按 ST-13 通知已提交版本；详情载荷必须带“未提交”可见状态（见 §3.3）。
- 若外层事务回滚，所有通过准入和校验的槽位都返回未提交结果。本批不得删除批前已提交的记录及其正文、完成记录或 trace。按下文容量规则先确定最终保留集，再为保留的 ID 分配回退或报告 `unavailable`。未留存的新 ID 不发布可见状态。同一会话后续成功写入时刷新详情，终态成功时补发完成事件。
- Compose（含 Repeat）与集合执行目前分别返回 `ProxySessionDetail` 与 `Vec<ProxySessionDetail>`，表达的是请求执行结果，不返回持久化结果；调用方与 UI 不得把这个返回值当作已提交保证。统一写入后，持久化失败通过内部 outcome、失败回退、明细事件与可用性错误表达；正式详情缓存的写入规则见 §3.3。若要求它们直接返回 `committed`，属额外 API 变更，不在本包默认范围。
- **Agent Replay 的成功判定点**。写任务持有 `session_lifecycle_lock`，本次写入、容量处理、缓存和事件定稿完成后，在释放锁前封存结果。只有新会话已提交、仍在最终保留集且能从已提交存储查询，才允许返回成功 `ReplaySessionResult` 和 `newSessionId`。本次淘汰若只能移除该新会话，返回容量错误。提交事实以写入器结果为准，核对须结合严格删除结果，不能只看可见缓存。
- 保证截止于上述锁内判定点。解锁后独立发生的用户删除、清空或下一批淘汰按正常生命周期生效，允许先于审计结束、IPC 发送或客户端接收。它们不追溯改变本次持久化结果。不得为等待响应持锁或延迟用户清理。审计和传输失败仍按 Agent Control 既有契约处理。
- **上游已响应但持久化或留存失败**。返回结构化 `REPLAY_NOT_PERSISTED`（`retryable=false`），不得自动重发。详情含 `requestSent: true`、响应状态、耗时、failure、尝试 ID（`attemptedSessionId`）和具体原因，区分准入拒绝、事务失败与曾提交但本次未保留，不复用成功字段 `newSessionId`。ENTRY-05 分别验证锁内判定和锁外独立删除。

**容量与准入**

- 桌面沿用摘要目标容量 `C = SESSION_SUMMARY_MAX`（15,000）和批次上限 `B = SESSION_BATCH_SIZE`（50）。在会话生命周期锁内统一准入，单条视为一批。先检查退出状态、代次与删除边界，再做容量判定，之后才允许登记新 ID、建立发布门、spill 或写库。
- **批前恢复**。若摘要数已超过 C，先按上一批未完成的清理计划重试一次，仅处理当前超额数量，排除已由用户删除的目标，成功后重新核对迟到终态，避免复活刚删除的 ID。以本次恢复结束、当前批写入准入之前的保留集作为“批前”基线。重试仍失败时仅允许存量 ID 更新，批末不再重试。不得将当前批的失败作为删除批前证据的理由。
- **先定稿事务结果，再选淘汰项**。容量判定时按 ID 汇总有效槽位，保留原有插入次序，保存点仍按槽位隔离，摘要通知按下文区分常规与淘汰失败恢复路径。暂时移出又在同批保留的 ID 不执行先前的删除计划。按实际提交事实区分仅失败与至少一个槽位提交成功的 ID。已提交 pending、ST-11 的 pending 和 ST-13 的第一次终态均算成功。外层回滚时，已释放的保存点也算失败。校验拒绝不参与选择，提交结果未知时先核对，禁止猜测并删除。
- 正常批从最多 C 个摘要开始。新增摘要先暂存，不提前写进 `list_sessions` 可见的缓存或挤占失败回退。若超出 C，按以下顺序仅移除超额数量。容量不足导致未保留与回退详情超限导致 `unavailable` 分开处理。

| 顺序 | 候选与保护 | 结果 |
| --- | --- | --- |
| 1 | 先放弃本批新增且没有任何已提交槽位的 ID，按首次准入顺序从后向前选。整批回滚时仅允许这一步，所有批前 ID 保留。 | 仅清理已确认无行且归属可信的新增目录，遵循 §3.2。成功放弃时 `admitted=true, committed=false, retained=false`，保留原失败原因及容量原因。不分配 revision 或回退，不发该 ID 的摘要、完成、明细或删除事件。 |
| 2 | 仅有新增已提交 ID 造成的剩余超额才进入常规淘汰。本批更新全部失败的存量 ID 受保护。其余候选沿用最旧非关注主机优先的顺序，必要时可选新增已提交 ID。 | 独立严格删除成功后清理详情、回退、版本和目录归属，发布删除通知，抑制该 ID 的新增、完成和明细事件。保留真实提交结果，`retained=false`。Replay 按锁内判定处理。 |

- **清理失败**。无行检查失败或意外发现已有行时不得删除该行或正文。严格删除事务失败时保留行与文件。未完成清理的候选恢复摘要、原顺序和关联状态，按 `retained=true` 定稿，不发删除通知，不改选受保护旧会话。下一批优先重试原清理范围。对已经发布的恢复项，重试成功后只通知一次移除。删除或清空已恢复容量时取消剩余计划。若候选在超限期间已成功提交，取消其无行清理资格并按实际提交状态重新判定。已经成功清理的项不重复处理。数据库步骤成功后仅正文清理失败按 §3.2 部分成功处理。
- **淘汰失败恢复的通知**。本批定稿时，若独立 `DELETE` 失败，则每个恢复的 ID 只发一次最终可见摘要 `session-upsert`，跳过该 ID 的逐槽位摘要。仅当该 ID 在本批有成功提交的终态时，才随后发一次 `session-completed`，使用最后成功终态的序号与版本。明细仍按本批最终可见状态发布。仅重试清理不重发上述通知，删除成功才发一次移除。其他最终保留的 ID 仍按原槽位顺序发布摘要。
- **持续失败时暂停新 ID 准入**。对新 ID 的全部槽位返回容量拒绝（建议 `SESSION_CAPACITY_EXCEEDED`），不分配摘要、版本、失败标记、目录或长期 pending 状态，不发布会话事件，不排队重试。混合批的存量更新、用户删除、清空和读取仍可用。恢复到 C 以内后重新开放准入。
- **用户可见结果**。准入拒绝与已准入但未保留分别计数，记录写入和淘汰失败原因。代理继续转发，桌面提示抓包记录不完整。Compose / Repeat / 集合保留执行结果并提示未保存。已发送的 Replay 按 `REPLAY_NOT_PERSISTED` 返回原因，Agent Send 不得把未提交或未保留的记录报告为捕获成功。
- **上限按不同 ID 计算**。摘要、待清理候选、批内预留、发布门、revision、基础版本、失败标记和正文目录归属共用同一批存活 ID，合计最多 C+B 个不同 ID（默认 15,050）。删除失败时不得提前释放配额，清空回滚快照与原 ID 共用配额。详情 LRU 与失败回退另受各自容量限制。DB-15 验证连续失败与恢复，DB-16 验证失败写入与容量同时发生的情况，不扩大 50 条 / 16 MiB 的回退预算。

**故障结果冻结**

| 结果 | 数据库新证据 | `session-completed` | `session-upsert` | `session-detail-updated` |
| --- | --- | --- | --- | --- |
| 成功提交终态 | 提交 | 每个 ID 最后成功终态槽位一次 | 常规按槽位发布，淘汰失败恢复时只发一次最终摘要 | 每个 ID 最终可见状态一次：`committed` |
| 可隔离失败（外层最终成功） | 失败槽位无；其他槽位提交 | 仅含成功终态的 ID 按最后成功槽位发一次 | 失败摘要仍可见，按上行区分常规与淘汰失败恢复路径 | 每个 ID 最终可见状态一次：最终可见槽位为失败的 ID 发 `uncommitted` 或 `unavailable` 并带已提交基础版本；最终可见槽位为成功的 ID 发 `committed`（按成功行） |
| 连接/事务级失败或外层 `COMMIT` 失败 | 整批回滚 | 不发 | 按既有失败摘要可见性（同上） | 每个 ID 最终可见状态一次：`uncommitted` 或 `unavailable`，无 `committed` |

`session-upsert` 只表示摘要可见性，不携带提交状态，不能单独作为已提交证据；`session-completed` 才是完成通知。MCP/CLI 的列表与完成记录查询只读取已提交数据库行；桌面 `list_sessions` 读取内存摘要缓存（可能包含失败摘要），不能作为提交成功证据。上表的事件和可见状态只覆盖已准入、通过校验且最终保留的 ID。容量处理中未保留的 ID 按上节发布规则处理。容量统计和事务计数分开记录，淘汰删除的独立事务单列。

**提交到可见性定稿的同步协议**

- 写任务在准入时（仍持会话生命周期锁、早于任何外层数据库写入或 `COMMIT`）为每个获准写入的 ID 登记 `publishing`，并推进该 ID 的发布代次 token；同批同 ID 只登记一个门。写入失败或回滚也必须按最终保留集定稿，未保留的 ID 只清理预留与相关状态，不能遗留 `publishing` 门。若同 ID 所有槽位均被校验拒绝，释放临时预留和发布门，不推进 revision。
- 可见读取分两种：
  - **命中当前缓存**：允许返回缓存中的旧详情及其 `visibleRevision`/`sessionEpoch`；这是旧但自洽的可见快照，不读取数据库，不把新库数据贴到旧 revision。
  - **需要冷读数据库**：若该 ID 处于 `publishing`，等待该次发布完成或重试，不能把新数据库快照绑定到旧 revision；不得持有应用缓存锁做数据库 I/O。若读取已开始，先在缓存锁内捕获当前 token，读取数据库后在重新进入缓存锁时核对：只有 `publishing` 已清除且 token 未变化，才允许安装快照并绑定/返回其 revision；否则丢弃读取结果、等待并重新获取。
- 内容补丁/延迟内容读取必须使用同一可见读取路径与 token 规则；不能绕过 `publishing` 门。`COMMIT` 成功后，写入任务仍在门内完成 `visibleRevision`、快照 epoch、详情/回退缓存与可用性定稿，再清除门并唤醒等待读；提交前失败/崩溃则进入失败/不可用定稿后清门。**任何定稿路径（含提交后缓存/事件失败）都必须释放门**，不能让后续读取永久等待；提交后定稿失败按两阶段规则转权威恢复/不可用，不能回写未提交状态或旧 revision。
- 不要求每个可见读取获取全局生命周期锁，也不得跨数据库 I/O 长期持有缓存锁；可用每-ID token/条件通知或等价协议。现有 `loading` token 可泛化。必须由并发测试证明 `COMMIT` 后至发布完成之间没有“新正文 + 旧 revision”或 ST-13 中间成功状态穿透。

**批量与锁测量**

- **测量前提：桌面单连接。** 桌面所有 IPC、采集写入和删除共用同一个 `Arc<Mutex<Connection>>`；批写入全程持有该进程内互斥锁，同进程详情/列表读取等待首先来自它，而不是 SQLite 写锁。`busy_timeout` 不约束这个 Rust 互斥锁。现状也在一次锁内完成整批逐条提交（满批约 250 次事务），因此不能先验地把单事务描述为“显著延长同进程持锁”；是否缩短同样以测量为准。正文 spill 当前在取锁前完成，不应计入 DB 锁持有时间；若实现移动该边界需重测。
- **日志模式与读者。** 桌面可写打开使用 WAL 与 `busy_timeout=5000`。WAL 下 MCP/CLI 独立只读连接读取批前或批后快照，不被未提交写事务阻塞，也不阻塞提交；只有另一写连接才会争用写锁。长读事务不阻塞提交，但会延迟 checkpoint 并增大 WAL，测量应记录 WAL 体积与 checkpoint 情况。rollback journal 下读者可能阻塞提交、提交阶段写者也可能阻塞新读者并触发 `busy_timeout`；若作对照必须单独注明。测量须使用文件库并记录实测 `PRAGMA journal_mode`，不能用内存库或单连接代替。
- **测量项与门槛。** 50 是容量上限，不是无条件的生产批大小。按 1/10/50 个快照的批次分别记录：外层事务数、`BEGIN IMMEDIATE` 等待/失败、写事务与持锁时长、同进程 IPC 锁等待、独立只读连接详情/列表 P95 与 busy 数；同进程锁等待与跨进程写锁等待分开报告，并记录批内构成（同会话 pending+terminal、trace 数、正文大小）。若 50 条持锁不可接受，再调整批大小或提交节流并记录结果。
- **R12 观察项（非验收门槛）。** 新批量写入器可在已迁移写连接上缓存所需 schema capability，避免每批 50 次逐条表结构探测；旧库只读兼容分支仍逐项探测。未缓存不阻塞本设计正确性验收，但实现 PR 应记录每批探测次数与优化结果。

### 3.2 正文文件：不可变版本路径（第一阶段不做运行时 GC）

**路径与写入顺序**

- 新写入正文使用唯一版本文件名：`<session_id>/<kind>-<unique-version>.body`（`unique-version` 推荐 UUID v4；不直接复用证据内容版本，避免失败重试复用旧路径）。既有 `<kind>.body` 保持只读兼容，不迁移、不重写。
- 顺序固定：**分配唯一候选路径 → 写完并按不覆盖方式发布不可变新文件 → 数据库事务引用新路径 → 提交**。版本路径必须不可覆盖：不得直接使用会替换既有目标的 `rename` 写入最终版本名；应以独占创建/平台 no-replace 发布，目标已存在时换新 token 重试（有界）或明确失败，绝不覆盖旧版本。发布成功前不得把路径写入数据库。
- 数据库回滚后，新文件不被本次提交引用。保留的会话仍可能通过失败回退读取它们，交由会话生命周期清理。仅本批新增、全部失败且因容量未保留的 ID 按 §3.1 核实无行后清理可信目录，禁止按单个失败槽位删除同 ID 的其他版本。
- **崩溃与持久性边界**：本阶段保证进程崩溃、SQLite 事务回滚与正常版本替换不破坏旧引用——旧版本路径不被覆盖，读者不会在已引用路径看到半文件；不承诺操作系统崩溃/突然断电后的数据库与外部文件联合持久性。现有正文写入只有临时文件加发布、不执行 `fsync`，`COMMIT` 成功不代表正文文件与目录项在断电后仍持久；本包不默认增加每次抓包的 `fsync`。若产品要求断电级联合持久性，须另行设计 `sync_all`/目录同步、失败语义与性能测量。
- 桌面 spill 失败策略冻结：失败方向保持内联并记录结构化错误（方向与原因），已成功方向可引用新文件；不得产生缺失路径引用，不把整批升级为失败，不重试旧固定路径。Headless capture 保持现有快速失败：spill 错误向上传播并终止该次写入。两种情况都必须有测试覆盖，不能吞错后留下不可解释状态。
- 数据库 `request_body_ref`/`response_body_ref` 已保存文件路径；新版本通过路径区分，不需要为文件定位新增数据库列。证据内容版本是数据库侧的独立概念（§3.3），不依赖路径格式推导。

**生命周期与清理**

- 第一阶段不做运行时版本文件回收。新旧版本及未引用文件保留到所属会话被删除、淘汰、清空或桌面启动 / 退出统一清理。容量控制见 §3.1。
- 不按“数据库当前无引用”在后台删除旧版本；因此不需要跨进程读者保护、宽限期、内存 pinned 集合或读者重试协议。
- **可信目录归属**。在已准入会话的生命周期记录中保存后端创建正文目录或文件的事实。由 BodyStore 在可信根目录下验证会话路径并在创建时登记，覆盖首次 spill、部分成功、提交前任务异常和已落盘后回滚。归属由写任务外仍存活的状态持有，不能只依赖成功返回值、数据库行、详情 LRU 或 50 条失败回退。回退被淘汰或超限时仍保留归属。不得从客户端传入的 ID、文件路径或目录是否存在推断归属。
- **按 ID 删除**。显式删除、保留一条删除其余和容量淘汰共用严格删除路径。在生命周期锁内确定本次目标，分别核对数据库行与后端登记的目录归属。数据库查询或删除失败时保留文件、归属、摘要与回退。成功后仅对「删除前确有数据库行的目标 ∪ 已确认有本进程正文归属的目标」清理整个会话目录，包含所有版本和孤立文件。无数据库行但有归属的目标也须完成数据库检查后再清理。复用安全路径校验，不跟随链接，不触碰未知 ID、纯 HAR 导入项或保留目标。“保留一条”指定的目标仍须同时存在于摘要缓存和数据库。对本批新增且因容量放弃的仅失败 ID，严格路径只允许核实无行和清理可信目录，禁止把意外查到的旧行作为删除目标。
- **结果与错误**。`deletedCount` / `missingSessionIds` 仍按真实数据库行计算，不能因清理了无行目录而虚增删除数。删除提交后移除会话状态，目录清理失败沿用显式删除的 `BODY_DELETE_FAILED` 或淘汰的结构化日志，记录清理失败数；残留交给下次全量清理，不为失败目录新增无界索引。全量清空在数据库提交后摘除整个正文根目录并清除归属，回滚时恢复原状态。
- Headless 运行目录按自身目录生命周期治理，不复用桌面清理逻辑；其版本文件的安全回收时机另行定义，本包不定义 Headless GC 方案。

**退出与启动**

1. 只有真正的 `RunEvent::Exit` 进入退出流程。先原子关闭会话写入准入，再停止生产者。写者获得 `session_lifecycle_lock` 后必须复查关闭状态，排队中的批量、单条和 WS 写入不得越过关闭边界。已准入任务继续持锁，直到正文发布、事务、容量处理和缓存定稿结束。取消 collector 或调用方 future 不代表这些任务已经结束。
2. 保留现有代理停止与系统代理恢复流程。退出清理在释放代理操作锁后，有界等待同一会话生命周期锁，等待时不持有 DB 锁或缓存锁。取得锁并确认已无在途写入后，持锁执行数据库清空，再摘除正文目录。禁止退出时直接绕过锁调用存储清理。清理失败沿用现有规则，数据库未清空时不得删除正文。
3. 等待超时则保持关闭准入，跳过本次数据库清空和正文摘除两步，记录结构化告警，交给下次启动清理。不能为了退出清理无限阻塞或推迟系统代理恢复。退出等待预算由既有退出超时策略统一管理，测试允许注入短预算。
4. 直接重开未经过清理的 SQLite 文件时，只能读到最后提交的数据库行和引用，进程内回退与标记消失。正常桌面启动依旧在接收写入前执行 [`init_from_db`](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L325-L327) 的会话和正文清理，成功后不展示旧会话。清理失败要报告，不能把残留当作跨启动保留能力。Headless 重开保持自身数据生命周期。

**磁盘增长**

- 版本文件按“快照中仍无 `file_path` 且达到门槛的正文”生成，不按内容是否变化或“第几次重写”计。单次终态快照最多新增 request/response 两个文件；但正常一次 `pending→terminal` 已含两次写入：pending 只带请求正文，终态重新构造且不带回落盘路径，所以 ≥256 KiB 的请求体会各写一个版本（request×2），响应只在终态写入（response×1，若达标）。在 pending 已落盘且两向正文均达标的正常路径上，一次成功完成最多新增 3 个版本文件；固定路径下重复的 request 写入互相覆盖，版本路径下两个 request 版本都会保留。即使内容完全相同，未做内容去重/复用时也会写入新版本。
- 失败写入也可能留下同目录未引用文件；阈值按既有 `size_bytes >= 256 KiB`（不是解码后字节数）判断，文件写入先于数据库事务，失败/重试产生的未引用文件计入增长。桌面摘要目标容量和故障准入上限均不限制单会话更新次数。按两次成功全量清理之间的写入量评估增长，另计清理失败残留；Headless 没有桌面式启动/退出自动清理，必须单独说明其生命周期。
- 实现前必须用合成运行测量/估算最坏样本：先走完整 `pending→terminal` 基线（0 次终态重写），覆盖 256 KiB 边界、1 MiB、8 MiB 的不可压缩请求体与响应体，再做 1/10/100 次终态更新（含 pending/terminal 失败注入）。分别记录 request/response 版本数量、实际文件字节、已提交引用与未引用文件、单会话目录大小；测量结果写入实现 PR。若基线或增长不可接受，另立“跨进程读者保护/重试协议或运行时 GC”设计评审，不在本包引入运行时 GC。

### 3.3 证据内容版本与最新可见详情状态

**保留的字段语义**

- `completionSequence`：首次完成顺序与 MCP 水位语义保持不变；重复终态不递增。
- **证据内容版本**。在 `session_completions` 增加 `content_version INTEGER NOT NULL DEFAULT 1`。首次完成取 1，后续每次外层提交对有成功终态的每个 ID **只递增一次**，即使内容相同也递增。同批同 ID 的多个成功终态共用该次递增，写入器在事务内读取批前版本并按 §3.1 定稿。正式 `contentVersion` 必须为正安全整数。0 只可作为内存内部的未完成状态，不得经 IPC 或共享类型传播。
- 该字段通过 schema 版本 2 的 1→N 迁移加入（WP-05A 运行器首个真实迁移）；旧完成记录默认 1，无需回填历史内容比较。`completionSequence` 与 `contentVersion` 分开断言，不能互相替代。
- **可见快照 `visibleRevision`**：桌面后端进程内单调递增的全局正整数（从 1 开始、不复用），只标识最新可见详情快照，不是完成序号、不是内容版本、不是跨视图事件全序；不需要持久化。后端为每个会话保存“最后对外发布的可见 revision”与“最后已提交详情 revision”：
  - 首次观测某会话（无记录）时，在缓存锁内分配初始 revision 作为其当前已提交详情的身份；这属于首次物化，不计作推进。
  - 同一已提交详情（pending 或终态，不要求有 `contentVersion`）的缓存命中、重复冷读、详情 LRU 淘汰后的重建读取与内容补丁都复用该会话的最后已提交 revision，不再分配。快照身份不能用 `contentVersion` 判定，因为 pending 没有内容版本。
  - 只有新的对外可见结果（成功/失败，含已提交 pending）、回退替换、变为 `unavailable` 或因淘汰/超限变化，才在缓存锁内分配新 revision 并推进。同批同 ID 只有最终可见槽位对外发布，因此只推进一次。
  - 以上以桌面单写者为前提；不支持外部进程绕过桌面写入而冷读仍要求识别同一快照。删除/清空成功清理该会话记录，清空失败保留；详情 LRU 淘汰不得删除 revision 记录。进程重启会重置；前端状态随重启清空，桌面启动清理边界见 §3.2。

**版本递增的写入者覆盖**

- `contentVersion` 的递增政策不能只由桌面新批量写入器实现。共享单条写入原语（含 `sessions::upsert_session_in_tx`、`capture_runs::upsert_run_session` 与功能关闭期仍可能处理 v2 库的旧桌面单条路径）必须统一维护终态版本；新批量写入器使用共享低层行写入，并在事务定稿层应用“每批每 ID 最多 +1”的批级规则，不能直接调用会自动递增的单条包装导致批内多次递增。
- 独立抓包若对同一 ID 再次写入终态，`contentVersion` 必须递增；桌面新写入器在同一外层事务内对同一 ID 的多个终态槽位仍只 +1。任何生产写者都不得通过绕过共享原语的直接 SQL 把终态证据写入 v2 库。 该约束覆盖项目可控写入路径。对缺少版本检查的历史二进制，还须按 §5 在部署或存储层隔离，不能依赖旧代码执行新校验。

**正式证据读取与可见详情读取**

- 必须把两类读取做成不同原语，不能靠调用者自觉：`read_visible_session_detail` 保留失败回退优先与桌面缓存语义，仅用于 Inspector、用户主动导出/复制等可见展示；`read_committed_session_evidence` 直接读 SQLite、完全不访问桌面详情缓存或失败回退，用于正式验证与捕获成功判定。另设 `read_committed_session_detail`：只读已提交数据库行、不要求完成记录、绝不读缓存/回退，供 baseline/预检作为输入使用，不产生正式完成证据。
- `read_committed_session_evidence` 必须在同一个 SQLite 读事务/快照内读取摘要、详情、完成记录（`sequence` 与 `contentVersion`）以及本次判定相关的 trace（当前自动化验证至少 Rewrite/Map 与 entries；若消费者使用 Script/Throttle，也必须在同一快照中读取），并返回版本固定的正文引用。不得先 `read_session_detail` 再单独查 trace，也不得跨多次加锁拼接；候选搜索与证据读取要么同事务，要么用 `(sequence, contentVersion)` 严格校验一致后重试。`verification_evidence.rs` 目前只持连接锁、分多次 SELECT，且只读 Rewrite/Map；`completed_verification` 还在 watermark、候选、详情间多次加锁，必须改用该统一读原语。
- 调用矩阵：`verify_external`、`verify_proxy` 的正式捕获证据、`wait_for_session_patch` 的候选/详情/trace、`session_json_rewrite` 预检的捕获样本、Agent Send 的 `wait_for_capture` 以及 Inspector Automation 的正式 trace 均使用已提交读取；`get_session_detail`、`get_session_detail_content`、导出、集合保存等 UI/用户可见用途保留可见读取。Agent Replay 的源读取使用 `read_committed_session_detail`（已持久化行），失败回退不得作为回放源；它不是规则证据，其产物的持久化返回契约见 §3.1。
- **Offline/Proxy baseline**：只能读取已提交数据库行（`read_committed_session_detail`，可为 pending 或终态），不得读取失败回退。已提交 pending baseline 只作请求/响应输入元数据；仅已提交终态的 baseline 才可进入正式 `evidenceSessionIds`。若请求的 baseline 仅存在于失败回退中、数据库无对应行，正式验证应在发出请求前返回 `INSUFFICIENT_EVIDENCE`（或等价结构化 baseline 不可用错误），不得回退为无 baseline 继续。Proxy baseline 本就不进入正式捕获证据；两种 baseline 都不得把回退内容当请求模板。
- MCP/CLI 的列表与完成记录查询已提交数据库；若单次响应组合摘要/详情/完成/trace，应使用同一只读事务。桌面 `list_sessions` 读取内存摘要缓存（可含失败摘要），不是已提交证据；桌面详情以 `evidenceState` 区分。

**读路径的版本与元数据**

- `evidenceContentVersion` 不能只在写入结果或首个响应中提供。桌面冷读 `read_visible_session_detail` 经 `load_session_snapshot_for_ipc` / `load_migrated_session_snapshot` 只读 `session_summaries`/`session_details`，不含 `session_completions`；`get_session_detail_content` 与普通详情共用该可见读取，缓存未命中才冷读。schema v2 必须让同一读取同时取得 `session_completions.content_version`：推荐合并到同一条 SQL（`LEFT JOIN`），或在同锁内补读并保证与详情属于同一已提交快照。有完成记录才有版本；无完成记录时版本为空。
- 版本、`evidenceState`、基础版本与 `visibleRevision` 必须作为读侧元数据随缓存项与失败回退项保存；`sessionEpoch` 与快照在同一读取边界捕获并随缓存项保存，响应沿用快照代次。缓存命中、冷读、失败回退与内容补丁必须返回同源结果，不能在缓存命中时默认回退为 1。失败回退项保留 `uncommitted` 与基础版本三态（数字/确认无完成/未知）；未知不得伪造成“无完成记录”或版本 1。
- 旧 schema 只读兼容：桌面可写连接迁移到 v2 后读取列；MCP/CLI 只读旧库若检测到完成记录但缺 `content_version` 列，按迁移前语义视为 1；缺 completion 表或无完成记录时版本为空，不得因缺列失败。MCP/CLI 若对外暴露版本，须在同一读快照取得；本包不改变其完成门槛与水位。

**已冻结的契约与字段名**

1. `SessionCompletionRecord`（`session-completed` 与 `list_session_completion_records` 共用）在原有字段上增加 `contentVersion: number` 和 `sessionEpoch: number`。事件使用事务内回读的完成序号及内容版本，列表从同一已提交读快照取得所有记录。代次按下文的快照边界捕获，不持久化。空列表不提供代次证明。
   - `parseSessionCompletionRecord` 与 `parseSessionCompletionRecords` 保留两个字段。能力为 `true` 时两者必填，列表各项的代次须一致。legacy 缺 `contentVersion` 时归一为 1，缺 `sessionEpoch` 时保留缺失，不伪造代次。只要提供，内容版本必须为正安全整数，代次必须为非负安全整数。非法值或新契约缺字段时拒绝该事件或整份列表并报告。旧读取方忽略新增字段，不获得新语义。
2. `SessionDetailPayload` 增量携带：
   - `evidenceState: "committed" | "uncommitted"`：当前详情来自已提交数据库行还是失败写入的未提交回退；`committed` 只表示当前详情已持久化，不表示会话已完成；
   - `visibleRevision: number`：当前可见详情快照的进程内标识（正安全整数，新后端必填）。旧后端载荷缺失时前端只保留旧的对象/失效守卫并标明兼容路径，不得默认填 0 或声称获得强一致。
   - `sessionEpoch: number`：该详情/补丁**快照所属**的清空代次（新后端必填；详见契约 4）。必须与快照数据在同一读取边界捕获并随缓存项保存，不能在序列化时用当前全局 epoch 重新贴标；详情/补丁/错误响应也用于前端重载或漏收 `sessions-clear-committed` 后同步代次。旧后端缺字段按 legacy 处理。
   - `evidenceContentVersion?: number`：该已提交详情对应的证据版本；无完成记录时省略，`0` 不作哨兵。
   - `baseContentVersion?: number | null`：仅未提交回退携带；数字为已知的已提交基础版本，`null` 为确认此前无完成记录，省略为未知。
   - 未提交详情仍可带最新摘要与正文引用供用户查看，但 UI 必须明确标记“未提交/不可验证”，不得把它当作正式证据。
   - `SessionDetailContentPatchPayload` 同样携带 `visibleRevision`、`sessionEpoch`、`evidenceState`、`evidenceContentVersion?` 与未提交时的 `baseContentVersion?`，并与生成它的详情快照一致；共享类型 parser（`parseSessionDetail` / `parseSessionDetailContentPatch`）必须显式转发这些字段，不能在重建对象时丢弃。
3. `session-completed` 事件载荷在 `sessionId`、`sequence` 基础上增加 `contentVersion` 和 `sessionEpoch`。事件仍只在**本次提交成功**后发布；失败不发布、不改序号、不改内容版本。每个 ID 每次外层提交最多发布一次；仅当本次外层事务存在成功终态槽位且该 ID 最终保留时才发布，取最后一个成功终态槽位的序号与最终版本（见 §3.1）；不得因数据库已有完成记录而对普通 pending 更新重发完成事件。
4. 独立明细更新信号 `session-detail-updated`，携带 `sessionId`、`committed`、`evidenceState: "committed" | "uncommitted" | "unavailable"`、`visibleRevision`、`sessionEpoch`、`sequence?`、`contentVersion?` 与 `baseContentVersion?`。每批仅对最终保留的 ID 发布一次**最终可见状态**；被后续槽位覆盖的中间状态不单独发布。它只用于驱动已打开 Inspector 的详情刷新、未提交/不可用标记，不得直接更新前端完成 store；成功但尚未完成（pending）时省略 `contentVersion`，不得触发完成语义。`SessionSummary` 领域形状不变，摘要事件的代次见下文。正式完成语义仅由 `session-completed` 承载；`session-upsert` 仍只表达摘要可见性。该信号必须遵守以下前端竞态纪律：
   - 与 `session-upsert` 共用墓碑、100 ms 批缓冲、清空回滚/提交与命令兜底；**明细事件不得创建摘要、列表项、完成记录或详情查询**，不得为已删除/淘汰/清空的 ID 创建或重建详情查询。信号处理前必须确认目标详情查询当前存在；不存在时只更新全局 epoch/必要的临时通知状态，不为该 ID 建立 per-session revision 索引，也不发起新查询；后续该会话被打开时通过详情读取取得当前 revision。
   - 接收与延迟 flush 两处都按墓碑过滤；`session-remove`/`sessions-removed` 同步从待处理缓冲移除同 ID；`sessions-cleared` 将当前已知 ID（含 `closedSessionIds`、待处理缓冲与已缓存详情查询）纳入墓碑、清空明细更新缓冲并取消待执行 flush，同时由 `registerSessionClearBuffers` 收集并丢弃它们；`sessions-clear-committed` 后再清理一次详情查询。墓碑有 5,000 上限，不能作为清空场景的唯一防线。
   - 清空窗口内暂停合并旧代次明细，窗口以本轮 `clearId` 和 `baseEpoch` 确定。提交与回滚的判定见下文清空协议。
   - **epoch 归属与捕获**：`sessionEpoch` 是进程级清空代次（初值 0），只在清空数据库提交成功时推进。推进必须在与详情数据库读取互斥的临界区（数据库锁/生命周期锁）内完成，并先于释放锁；详情冷读在同一临界区取得快照与该快照的 epoch，缓存项/回退项保存其创建时的 epoch，内容补丁复用所基于快照的 epoch。**响应序列化时不得重新读取当前全局 epoch 给旧数据贴标**；清空后开始的读取才使用新 epoch。后端通过 `sessions-clear-committed` 载荷（由 `null` 改为 `{ clearId, sessionEpoch }`）下发新 epoch；后续明细事件、详情/补丁成功响应及相关错误响应（新后端至少 `SESSION_DETAIL_UNAVAILABLE`、`SESSION_NOT_FOUND`、`SESSION_DETAIL_CONTENT_STALE` 的 details 携带其快照 epoch）都带快照/结果所属 epoch。
   - **前端重同步**：清空期间以本轮基准代次判断迟到响应，窗口外以已见的 `currentSessionEpoch` 判断。摘要事件、完成事件与完成列表、详情、内容补丁、明细信号和带快照代次的结构化错误共用同一判断；先判代次与窗口，再判查询是否存活、revision 和证据版本。
   - **快照新旧由 `visibleRevision` 决定**：事件、首屏详情与延迟补丁都携带同一标识；低于当前已知 revision 的事件忽略，较高的 revision 使旧详情/旧补丁失效；详情响应若比已接收事件更旧，应丢弃并重读。`visibleRevision` 标识可见快照，不替代完成序号或内容版本。
   - 成功终态使用 `contentVersion`（正安全整数，仅成功终态携带）；失败信号使用独立的 `baseContentVersion`，按三态表达：数字=已知的已提交基础版本，`null`=确认此前无完成记录，字段省略=版本未知。基础版本取 §3.1 的定稿值：外层成功后取该槽位前实际提交的版本（否则批前版本）；外层失败时一律取 `batchBaseVersion`。写入器在写事务内写前预读得到该值；只有锁中毒、`spawn_blocking`/JoinError、连接失效或预读失败等无法读取的路径才省略为未知。当前缓存没有版本字段，`remember_failed_write` 会移除旧已提交详情；若实现缓存兜底，必须维护独立的“每会话最后已提交版本”记录并随成功、删除、清空、淘汰清理，不能仅依赖现有详情缓存。该兜底不是本基线正确性前提。
   - 前端判断先看 `visibleRevision`，再看基础版本：已知基础版本 `v` 仅在 `v` 不早于当前已提交版本时允许把该快照标为未提交；确认无完成记录仅在当前无已提交版本时允许；基础版本未知但 revision 较新时仍可标记未提交，同时触发详情重读。若 revision 更新但已知基础版本落后于当前已提交版本，视为冲突：不降级已提交状态，触发权威重读并记录结构化告警。最终以重新读取的详情 `evidenceState` 为准，迟到旧失败不得覆盖更新快照。
   - **回退不可用**：失败回退因单项超限、总量/条数淘汰而无法保留时，事件为 `evidenceState="unavailable"`，仍推进 `visibleRevision` 并携带基础版本三态；`get_session_detail` 与 `get_session_detail_content` 返回同一结构的稳定错误 `SESSION_DETAIL_UNAVAILABLE`，details 冻结为 `{ sessionId, sessionEpoch, visibleRevision, reason: "fallback_oversize" | "fallback_evicted" | "fallback_unavailable", baseContentVersion?: number | null }`，加入共享错误码集合且标记为不可重试。**错误也是带版本的可见结果**：前端只有在 `error.visibleRevision` 等于或新于当前已知 revision（且 epoch 等于当前值）时才标记 `unavailable`；低于当前值的旧错误必须丢弃，不得清空已恢复的新详情或关闭其正式解码。前端不得显示旧数据库详情或旧缓存并声称最新，也不得自动重试，直到同 ID 成功提交恢复。失败回退被后续淘汰时，后端必须为被淘汰 ID 递增 revision 并发布一次 `unavailable` 信号，不能只静默移除。同进程内绝不回读旧 DB 行；进程结束后标记和回退消失，原始 SQLite 重开与正常桌面启动的预期分开验收（§3.2、VER-12）。
5. **MCP 水位只使用 `sequence`**。即使重复终态更新携带同序号、递增的内容版本，MCP 的 `w1/w2` 完成水位不前进；MCP 可读取 `contentVersion` 作为证据展示/缓存信息，但不得用它替代完成顺序。

**会话事件的代次**

- 版本化模式下，`session-upsert` 在原有摘要字段旁增加顶层 `sessionEpoch`，保留旧监听器可读的扁平结构。事件解析器单独取出代次，再解析摘要。业务层 `SessionSummary`、`list_sessions` 的行结构及 HAR 保持不变。摘要不能证明提交或完成。`session-completed` 与 `session-detail-updated` 使用同一批定稿的代次。
- 后端在生命周期锁内为本批保留的快照及事件固定代次，包括失败回退、淘汰失败恢复的摘要和完成通知。完成列表在与清空提交互斥的数据库读锁内固定代次。排队、重发、序列化时沿用原值。代次只划分成功清空的边界，不改变完成顺序、内容版本或 MCP 水位。
- 前端在**接收时和 100 ms 批处理落地前**都校验代次、清空窗口和删除墓碑。明细更新另查目标查询是否仍存活，摘要与完成事件不以已有详情查询为前提。摘要和完成缓冲须保存原始代次，先按代次过滤再按 ID 合并。旧事件不得进入标签、列表、完成 store 或详情缓存，也不得推进已见最大序号、触发失效或创建查询。新代次先按清空协议同步，再处理这条事件，后到的同代次提交通知不得再次清掉它。
- 清空开始时废弃旧的在途列表读取和缓冲，保留回滚所需的已确认记录。完成列表在 hydrate 前核对请求所属窗口与代次，普通列表沿用本地列表代次和删除过滤。首次握手、页面重载及监听恢复时先核对 `get_session_clear_state`，未确认基准前不落地迟到事件，确认后用权威列表补齐。不能用 5,000 条墓碑或前端见过的最大完成序号替代代次校验。

**清空协议与隧道恢复**

- 后端在生命周期锁内、乐观清空之前记录 `baseEpoch = 当前已提交的 sessionEpoch`，为本次尝试分配进程内单调递增的 `clearId`。即使上一轮失败也不能复用 ID。`sessions-cleared` 保留 `encryptedTunnelCutoff`、`importCutoff` 并加入 `{ clearId, baseEpoch }`。捕获队列的截止值可用于标识尝试，不能直接作为已提交代次。只有数据库清空提交才把 `sessionEpoch` 推进到 `baseEpoch + 1`，正文清理部分失败仍算已提交。
- **开始清空**。前端只保留一个活动窗口，由最新的 `clearId` 和 `baseEpoch` 标识。忽略已结算、重复或更旧的 ID，以及低于本地已提交代次的开始事件。若本地代次落后，先按提交规则同步到 `baseEpoch`。没有同代次未决窗口时，在隐藏数据前保存回滚基准。不得用本地初始值或事件送达时间推断基准代次。
- **同代次连续清空**。若 N 的回滚尚未核对完，收到相同 `baseEpoch` 的 N+1，说明两次尝试之间没有清空提交。只允许 N+1 结算。立即作废 N 的在途核对、暂存列表和重试计时器，先合并两轮之间的变更，再按 N+1 的隧道和导入 cutoff 隐藏相应记录，重新核对最新尝试。不得提前恢复 N，也不能用已隐藏的界面覆盖回滚基准。
  - 保留最早未决清空前的隧道 cutoff、历史墓碑、普通会话和隧道的原标签归属、选择、导入 ID 与已确认的完成序号、版本及代次。按 ID 合并期间新增的记录及其归属、各次清空新增的临时墓碑和隧道更新。独立删除、淘汰和关闭标签的限制始终优先，用户的新选择覆盖旧选择。
  - 同代次继续清空时复用这一份基准和有界缓冲，禁止按尝试堆叠快照。已结算回滚后再发起清空，即使代次相同也重新取基准。[标签归属在隐藏时会被清除](../apps/desktop/src/features/sessions/session-containers.helpers.ts#L274-L306)，仅靠后端列表无法重建。
- **窗口内**。常规事件和读取结果的 `sessionEpoch <= baseEpoch` 时一律丢弃，不写缓存、不发起重读、不释放回滚基准。下文专用于核对回滚的列表暂存到本轮核对结束，不能据此判定提交。仅匹配本轮 ID 且代次正确的提交结果，或快照代次严格大于本轮 `baseEpoch` 的后端事件或权威读结果，才能证明本轮已提交。即使漏收 `sessions-clear-committed` 也按此规则恢复。旧操作的提交、回滚和命令结果不得结算新窗口。
- **提交或代次推进**。按已提交尝试的隧道和导入 cutoff 处理清空，释放旧代次的整份回滚基准、临时缓冲与计时器，清理旧代次详情、完成状态和派生查询。保留新代次数据及相应 cutoff 后的导入和隧道。采纳已确认的新代次。对仍存活且活跃的详情查询，每 ID 每个新代次最多发起一次权威重读。无查询时只同步代次，不创建查询。
- **回滚与漏收**。保留 `sessions-restored` 原数组供旧前端使用。新前端只把它当作核对提示。只读命令 `get_session_clear_state` 返回 `sessionEpoch` 与最近一次尝试的 `{ clearId, baseEpoch, phase }`（尚无尝试时省略）。阶段为 `pending`、`committed` 或 `rolledBack`。后端在发开始事件前记录 `pending`，数据库提交后在同一临界区推进代次并记录 `committed`。失败时先恢复普通会话缓存和隧道缓存、合并清空期间暂存的更新并恢复原 cutoff，再标记 `rolledBack`。保留旧事件顺序，先发 `sessions-restored` 再逐条重发隧道快照。
- **核对范围**。恢复提示、命令兜底、重载未同步或连续窗口归属不明时，先查清空状态。仅在最新活动窗口的 `clearId` 和 `baseEpoch` 均匹配、阶段为 `rolledBack` 且 `sessionEpoch == baseEpoch` 时，才并行读取 `list_sessions`、`list_encrypted_tunnels` 与 `list_session_completion_records`，应用前再次核对尝试 ID、阶段、基准及当前代次，前端窗口亦须仍匹配。普通会话和隧道列表都成功且核对一致才一起恢复。专用完成列表仅在匹配的回滚确认后按原代次应用。检查期间若有同代次摘要或完成事件到达，仅标记列表可能过期，结算后合并为一次权威补读，不重放事件。完成列表失败时仍保留存活 ID 已确认的序号与版本并提示补读，禁止从摘要推断完成。
- **核对期间的隧道**。用最早未决清空前的 cutoff 和历史墓碑排除过期或已独立移除的连接。前一次未决清空的临时墓碑不能当作历史墓碑。先按连接 ID 暂存可能恢复的更新，再应用临时墓碑。同代次交接时将已合并的隧道状态与待补读标记转入最新 `clearId` 的窗口，旧请求返回的列表不得并入。所有未决尝试共用 `ENCRYPTED_TUNNEL_MAX`（5,000）个不同 ID 的暂存上限。超限时废弃可能过期的读取并重新核对。最新 cutoff 后新建的隧道继续正常接收。收到 `encrypted-tunnels-removed` 时立即剔除相应缓冲并使在途旧快照对该 ID 无效。
- **回滚落地**。最新尝试通过两次核对后，一次性恢复最早未决清空前的隧道 cutoff。按最新权威列表确定存活 ID，只解除这些 ID 在各次未决清空中新增的临时墓碑。保留历史墓碑及独立删除、淘汰和关闭标签的限制。恢复仍开启的原标签归属及完成版本，禁止把已关闭标签的记录移到当前标签。导入项按本地导入存储核对，不能因普通会话列表不含 HAR 而删除。对仍存活的隧道用 [`mergeEncryptedTunnel`](../apps/desktop/src/features/sessions/encrypted-tunnels.helpers.ts#L49-L85) 合并列表、暂存及当前快照，保留较新活动时间、终态和较大字节计数。保留两轮之间及最新 cutoff 后仍存活的新增记录和用户选择。同步更新容器与查询缓存，释放回滚基准及缓冲，按恢复的活跃查询重读详情，不重放旧会话事件。
- **中断与重复**。核对未结束或任一必要读取失败时禁止应用部分状态。有界重读后仍失败则保留未决基准、报告原因并提供重读。遇到新尝试按上述代次规则交接，旧尝试的响应无论在最新窗口结算前后到达，都不能恢复数据、释放当前基准或触发重复重读。窗口外丢弃低于当前代次的结果，较高代次按提交语义同步并有界重读。同代次提交幂等处理，普通会话或隧道列表本身不能证明提交。

**旧载荷与混合版本兼容**

- **能力协商**：复用启动/状态握手，在后端能力信息（如 `BootstrapStatus` 对应共享 `ProxyStatus`）增加 `sessionEvidenceVersioning: boolean`。新后端返回 `true`，旧后端缺字段等价 `false`。前端在启用 WP-05B 的严格详情/补丁/清空/事件/Protobuf/Automation 路径前先解析该能力；能力未知或握手失败期间不得宣称强一致，按 legacy/暂不可用处理直到解析成功。`true` 时缺少必填证据字段是契约错误并拒绝；`false`/缺字段时允许 legacy 解析，不把缺字段同时解释为“新后端漏发”。Compose（含 Repeat）、集合执行、Agent Replay 的结果与 HAR/本地乐观详情不是 `SessionDetailPayload`，按其独立契约解析，不参与该严格校验、不得推导为正式证据。
- 新后端始终发送必填的 `visibleRevision`、`sessionEpoch`、`evidenceState`；`evidenceContentVersion` 仅在已提交且有完成记录时发送，`baseContentVersion` 仅未提交回退按三态发送（成功/未知不误发 `null`）。旧后端载荷缺失这些字段时进入 **legacy 兼容模式**。前端不得伪造 `visibleRevision`（尤其不得填 0）、不得把缺失的 `evidenceState` 当作 `committed`，不得声称获得 WP-05B 的强一致/补丁防乱序保证；UI 只沿用旧的对象身份/查询失效守卫，无法识别未提交回退时不显示伪保证的未提交标记。
- 内容补丁缺新字段时：若当前详情也是 legacy（无 revision），按旧合并守卫处理；若当前详情已有 `visibleRevision`，必须拒绝该补丁并重新读取完整详情，不能把补丁里的缺失元数据写入或清空当前详情元数据。任何补丁都不能删除当前 `visibleRevision`/`evidenceState`/基础版本。
- **清空兼容**。能力为 `true` 时，`session-upsert`、`session-completed`、完成列表项及明细事件须携带合法 `sessionEpoch`。要求 `sessions-cleared` 具有 `clearId`、`baseEpoch`，`sessions-clear-committed` 具有 `clearId`、`sessionEpoch`。尝试 ID 为正安全整数，代次为非负安全整数。缺失或非法时记录契约错误并核对权威清空状态，不以本地值补齐。通过相应权威列表恢复，禁止将非法事件当作 legacy 接收。旧后端无上述字段或仅发送 `null` 提交载荷时，按 legacy 处理，继续依赖原清空窗口、墓碑和命令兜底。`sessions-restored` 数组形状不变。
- `visibleRevision` 缺失的 legacy 详情与补丁仅保证与旧前端相同的可见行为，不纳入新 revision 比较；不宣称解决连续失败或乱序补丁问题。完整一致性只在前后端都具备 WP-05B 字段时成立。
- 反向组合（旧前端 + 新后端）仍受旧 parser/旧界面限制：未知字段被忽略，旧前端不会获得未提交/不可用标记、revision 守卫或同序号新版本刷新；这不是可宣称 WP-05B 语义的发布组合。

**桌面缓存与前端失效**

- 后端：仅对最终保留的 ID 更新可见缓存。摘要按 §3.1 发布，常规路径保留槽位顺序，淘汰失败恢复的 ID 只发一次最终摘要。详情缓存、失败回退与明细事件按每个 ID 的最终可见槽位更新。外层提交成功后记录最终完成序号/内容版本并分配新的 `visibleRevision`；被同批后续槽位覆盖的中间详情状态不发布。失败写入不更新正式完成记录/旧证据，但继续更新摘要、写入有界失败回退并分配新的 `visibleRevision`；回退不可用或被淘汰时转 `unavailable` 并通知受影响 ID。后端维护的 `visibleRevision`、基础版本与可用性元数据随会话删除/清空清理；`sessionEpoch` 是进程级清空代次，随清空提交推进、进程重启重置；详情 LRU 淘汰不等同于删除，不得回退 revision 或清除“最后已提交版本”状态。
- **索引生命周期与上限**：后端 per-session revision/基础版本元数据跟随摘要/会话生命周期（淘汰、用户删除、清空的数据库操作成功才清理，失败保留）。详情 LRU 淘汰不清理。按 §3.1 的准入规则限制不同 ID 总数，禁止冷读未知或已删除的 ID 时额外创建常驻记录；`sessionEpoch` 是单个进程级值，不是按会话表。前端只为当前存在详情查询/活跃 Inspector 的会话维护 revision 索引，查询移除、会话删除/淘汰/清空时同步删除；不为墓碑/未知/已删除 ID 建条目。失败清空恢复时清空旧索引后按恢复后的活查询重建，不保留清空前映射；长时间滚动淘汰与清空测试必须证明索引随会话回收、不会随历史 ID 数无限增长。
- `session-completion.store.ts` 与 `startSessionCompletionSync`：状态、待处理记录和清空回滚缓冲从 `sequence` 扩展为 `{ sequence, contentVersion, sessionEpoch }`；接收、pending 合并与 hydrate 的规则均为通过代次校验后比较“序号更大，或序号相同且内容版本更大”，同序号同版本为空操作；`takeSessionCompletions`/水位逻辑仍按序号。重复通知同序号但更高内容版本必须进入 pending、触发 revision 并刷新；失败清空恢复必须同时保留序号、版本和所属代次，不能只恢复序号或重置版本。
- Protobuf 查询键：保留 `completionSequence` 作为权威完成门槛，同时把 `contentVersion` 纳入解码查询键/失效版本；收到同序号更高内容版本的完成事件时使详情与 Protobuf 解码缓存失效并刷新。`completionSequence` 不再单独作为内容版本。查询键与解码请求的版本绑定见下节；**第一阶段未提交/不可用详情不进行正式 Protobuf 解码**，只显示“未提交/不可验证”或“不可用”提示；旧已提交证据可作为独立视图查看，但不能与当前失败正文混为同一版本。
- `use-session-events.ts`：当前对已缓存详情只在 `pending→terminal` 时失效（未缓存但查询在途/失败时另有失效分支），且没有明细更新订阅。设计需增加 `session-detail-updated` 的批处理（与现有 100 ms 缓冲合并/对齐）：按每会话维护已见最高 `visibleRevision`，另维护全局 `currentSessionEpoch`（与后端清空代次对应，不能按会话各存一份）；高 revision 使已缓存详情失效（仅对当前存在查询的 Inspector 生效，不创建查询），低 revision 忽略，`unavailable` 时标记详情不可用而不是保留旧内容。详情/补丁成功或错误响应、clear-committed 都用于同步 epoch；窗口内仅高于本轮 `baseEpoch` 才能据此结束窗口，窗口外按 `currentSessionEpoch` 判断，重读遵守清空协议。清空窗口内旧 epoch 更新丢弃；epoch 用于拒绝 `>5,000` 墓碑溢出后的迟到事件；清空回滚不重放旧缓冲。仍不能用每次 `session-upsert` 无界刷新。
- 在版本化模式下，通过代次校验的 `session-upsert` 仅更新摘要列表，不能用它改写已绑定 revision 的详情、取消失效或替换详情中的摘要。详情由同一快照读取，HAR 导出等复用缓存的路径也须确认它仍是当前 revision。legacy 保留旧摘要合并守卫。
- 后端已提交证据读取（`verification_detail`、自动化 baseline、session patch wait、Agent Send、MCP/CLI）不得经过上述可见缓存；失败更新后这些路径仍读旧证据。桌面 Inspector 的可见失败回退与正式证据必须通过 `evidenceState` 明确区分，不得在未提交正文上展示正式解码结果。
- 依赖“新会话已捕获”的调用方（如 Agent Send 的 `wait_for_capture`）不得只读摘要缓存或失败回退就报告 captured；必须经 `read_committed_session_evidence` 等待已提交终态。失败回退只用于提示未提交详情，不能作为正式捕获成功的判定。
- `get_session_detail_content`/延迟内容补丁与 `SessionDetailContentPatchPayload` 必须携带同一份 `visibleRevision`、`sessionEpoch`、`evidenceState`、`evidenceContentVersion?` 与未提交时的 `baseContentVersion?`，从生成补丁的同一可见快照读取。合并前必须同时校验 `sessionId`、`visibleRevision` 相等且不早于该会话当前已见最高值、`sessionEpoch` 与当前值相等、`evidenceState` 与基础版本一致；任一不符即丢弃补丁并重新读取详情。`ensureSessionDetailContent` 与 `getSessionDetailWithContent` 等所有延迟路径都必须在 await 后重新读取当前缓存/权威详情，只能把当前权威详情返回给调用方，禁止返回旧 `nextDetail`；详情查询与普通 `getSessionDetail` 结果也要校验 revision 不得倒退。旧 revision 补丁不得覆盖新详情，建议用结构化错误 `SESSION_DETAIL_CONTENT_STALE` 标识。

**Compose / Repeat 的缓存边界**

- `send_composed_request` 返回请求执行结果，Compose、集合执行及 Sessions 的 Repeat 可展示该结果。乐观详情只使用临时 ID，结束时移除临时查询。版本化模式下禁止将命令结果写入真实 ID 的 `["session-detail", id]`，也不得通过 `initialData`、占位结果、摘要合并或完成 store 推断其已提交。执行结果展示与 Inspector 的正式详情分别管理。
- 真实 ID 只由后端确认仍保留的摘要或权威列表进入 Sessions。命令成功不自行复活已删除、已淘汰或未准入的 ID。若明细事件先到且没有查询，仍遵守“不建查询”规则；用户打开或 Repeat 自动选中已保留的真实 ID 时，通过 `get_session_detail` 取得可见快照。已有版本化详情时保留更高 revision；旧的无版本执行结果不能命中为有效详情。失败回退按 `uncommitted` 展示，已保留摘要但失败回退超限或被淘汰时按 `SESSION_DETAIL_UNAVAILABLE` 展示。禁止为了补读详情重发上游请求。
- 容量拒绝时通过独立桌面提示报告记录未保存，执行响应形状保持不变。仅浏览器模拟、导入和临时乐观数据继续使用各自的本地契约。

**Automation 四类 trace 的版本绑定**

- 版本化模式下，使用聚合命令 `get_session_automation_traces({ sessionId, expectedContentVersion })`。复用已提交证据读取，在一个 SQLite 读快照内读取完成记录、Rewrite / Script 及各自 entries、Map 和 Throttle。保留各类原有顺序及字段。成功响应包含 `sessionId`、`sequence`、`contentVersion` 与四组数组。仅当前版本等于预期版本时返回数据；版本不同返回 `SESSION_EVIDENCE_STALE` 并带预期与实际版本、序号，不返回任何 trace。无会话、未完成或任一读取失败要明确报错，不能用空数组伪装读取成功。
- Inspector 仅在详情为 `committed`、有完成记录且详情版本与完成 store 一致时请求。查询键包含 ID、完成序号及预期内容版本。响应安装与展示前再次核对当前 epoch、可见 revision、提交状态、会话 ID、完成序号和版本。任一不符则丢弃，必要时有界重读。新版本到达立即隐藏旧结果并刷新，不等待旧的 30 秒缓存过期。失败更新即使没有完成事件也须隐藏旧 trace。
- pending、未提交、不可用或尚未对齐时暂停正式查询，面板说明原因。删除、淘汰、清空时取消和移除对应查询，迟到结果不得重建缓存。旧后端继续走四个单独命令，HAR 导入保留原有本地 trace，不纳入正式证据。

**Protobuf 解码的证据版本绑定**

- 仅把 `contentVersion` 放进查询键不足以证明解码读取的是该版本：现有解码输入没有预期版本，后端只检查完成记录存在并读取当前数据库行。正式解码请求必须增加 `expectedContentVersion`，后端在**同一读事务/快照**内读取完成记录（`sequence`、`contentVersion`）、详情与版本固定的正文引用，并仅在 `content_version == expectedContentVersion` 时解码该快照；不一致返回结构化 `PROTOBUF_EVIDENCE_STALE`（含 `expectedContentVersion`、实际版本/序号），不返回解码结果。响应必须携带实际读取的 `contentVersion`。
- 前端查询键保留 `completionSequence` 作为完成门槛，同时用预期 `contentVersion`（不是 `completionSequence`）作为内容版本部分；仅当 `detail.evidenceState=committed`、`detail.evidenceContentVersion` 与完成 store 的 `contentVersion` 一致时启用正式解码并传入 `expectedContentVersion`。结果返回后先校验实际 `contentVersion == expectedContentVersion` 且当前详情/完成状态仍一致，才可写入该查询键或在 Inspector 展示；不一致即丢弃并触发有界刷新。旧查询结果晚于新版本返回时只能留在旧版本键下，不能进入新版本键或与当前正文混合。
- **展示不变量**：正式解码结果只有在 `detail.evidenceContentVersion == completionStore.contentVersion == expectedContentVersion == decodeResult.contentVersion` 时才可展示；未提交、不可用、版本尚未对齐或旧结果迟到时，宁可不展示正式解码，也不得把不同版本拼成“一致证据”。`allowUnconfirmedPreview` 仍受同一完成与版本绑定约束（只放宽 binding 确认，不放宽证据版本）。
- legacy 能力下旧后端不解码 `expectedContentVersion`/不返回实际版本：按 legacy 行为运行，不声称具备版本绑定保证；只有能力协商为支持时才启用上述强约束。

## 4. 冻结测试基线

冻结范围共 **69 项**，包括 DB 16 项、ST 14 项、FILE 9 项、XPROC 2 项、DISK 1 项、VER 18 项、ENTRY 7 项、MIG 2 项。DB-15、DB-16 和 VER-18 的分支均属于对应编号的验收条件。所有用例均待执行。

实现 PR 须逐项给出命令、使用的版本、结果及未覆盖项。并发用例用 barrier、进程握手或可控的 Promise 确定先后顺序，禁止用固定 sleep 猜测时序。涉及数据库和正文的故障注入只使用隔离目录和合成数据。

**DB-15 测试实现提示**。现有 [`SessionEventRecord`](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L131-L137) 的摘要事件只记录 ID。实现测试时需在发布处捕获摘要状态、完成版本与明细事件，才能核对终态载荷与通知次数。

### 4.1 数据库层（建议放 `aiproxy-db` + `capture-store` 测试）

| ID | 场景 | 关键断言 |
| --- | --- | --- |
| WP05B-DB-01 | 50 个快照满批一次提交 | 1 次外层提交；批内各会话摘要/详情/trace/完成记录均在提交后可见 |
| WP05B-DB-02 | 可隔离单条约束/校验错误（含倒序 pending 拒绝） | 仅该会话 `SAVEPOINT` 回滚；其余会话提交，最终可见为成功的 ID 正常 `committed`/完成通知；失败会话无新完成记录/旧证据不变；倒序 pending 校验拒绝时不写库、不产生回退/明细事件、不进入最终可见选择。另令其他合法槽位触发外层回滚，已拒绝的 pending 仍不产生摘要、回退或 revision，原终态保持不变 |
| WP05B-DB-03 | 磁盘满/IO/连接失效/外层事务失效注入 | 终止整批并回滚；任何条目不得提交，无新完成记录或半套 trace；**不发布 `session-completed`**；仅为最终保留的 ID 发 `session-upsert` 与失败的 `session-detail-updated`（`uncommitted` 或 `unavailable`，基础版本为 `batchBaseVersion`，无法读取时为未知）；MCP/独立连接看不到新证据，满容量下的留存与释放见 DB-16 |
| WP05B-DB-04 | `SAVEPOINT` 回滚或释放失败 | 放弃整批并回滚外层事务 |
| WP05B-DB-05 | 外层 `COMMIT` 失败与提交前任务崩溃 | 整批失败；无半提交完成记录；旧证据保持；`COMMIT` 后不存在可失败/panic 的数据库工作；提交前 panic/JoinError 回滚且不发完成事件；若注入提交后崩溃，须走“结果未知”权威核对，不能直接当未提交 |
| WP05B-DB-06 | 提交前独立连接读取 | 用文件库和两个独立连接：WAL 下提交前只能读到批前已提交版本，提交后同时读到完成记录与本次 trace；记录 `journal_mode` 与 busy 行为，不能用内存库或单连接代替 |
| WP05B-DB-07 | 独立抓包失败路径 | `capture_runs::upsert_run_session` 失败向上传播并影响运行状态，不采用单条继续策略 |
| WP05B-DB-08 | 未知错误分类 | 按 fail-closed 终止整批并记录结构化原因 |
| WP05B-DB-09 | 保存点/事务句柄与提交计数 | 通过测试 seam 验证外层仅 1 次 `COMMIT`、每个批槽位一个 `SAVEPOINT`；`RAISE(ROLLBACK)`/事务失效不被误判为可隔离错误 |
| WP05B-DB-10 | 脚本 trace 与规则删除竞态（迁移） | 按 §6 冻结策略迁除 `script_runs.rule_id` 规则外键：提交前删规则时终态仍成功并保留 trace；提交后删规则不删除历史 `script_runs`/entries，`sequence`/`contentVersion` 不变；v1→v2 迁移后旧 FK 不再存在、会话外键与索引保留、既有 run/entry 内容完整、`foreign_key_check` 无违例、重复迁移/重开幂等、删会话仍级联 |
| WP05B-DB-11 | 批中途进程终止/连接关闭 | 部分会话已执行并 `RELEASE` 保存点、外层尚未 `COMMIT` 时终止独立写入进程；重开后批前已提交状态完整，批内无任何摘要/详情/trace/完成记录半提交（同会话 pending+terminal 均不落库）；新写正文可为未引用孤儿；不自动重放该批 |
| WP05B-DB-12 | 批中间一条 trace 写入失败 | 可隔离的约束/FK/编码错误只回滚该会话的摘要/详情/完成记录与全部 trace，不发完成事件、不被当作终态证据；其余会话提交，最终可见为成功的 ID 按成功规则发完成/`committed` 明细；失败原因结构化返回，不沿用吞错后仍标 `committed` |
| WP05B-DB-13 | 提交前序号/版本回读失败 | 在事务内回读阶段注入失败：该条不得标 `committed`、不发布完成事件，按单条或连接级分类回滚；不得出现“DB 已提交但序号/版本未知” |
| WP05B-DB-14 | 非桌面/旧写者的版本递增覆盖 | `capture_runs::upsert_run_session` 与共享单条原语在 v2 库写终态：首次 `contentVersion=1`，同一 ID 再次提交终态递增；新批量写器同批多终态仍只 +1；功能关闭期旧写者与独立抓包无法绕过版本政策；受支持的 v2 写入路径不存在绕过版本递增的组合；历史无保护二进制的隔离由 MIG-02 验收 |
| WP05B-DB-15 | 桌面容量淘汰连续失败、恢复与通知次数 | 将 C 缩小至 2，填满后成功提交新 ID，持续注入最旧行 DELETE 失败。先证明原有回滚语义仍保留全部 3 个摘要，再连续投递超过 B 个新 ID 和存量更新。每批最多一次恢复重试，超限时仅存量可更新，新 ID 无文件、数据库行、发布门、索引、会话事件或积压队列，拒绝计数和提示可见。另从 C 个摘要开始，一次投递 B 个不同新 ID，触及 C+B 上限并统计关联状态。解除故障后下一批重试成功，摘要回到 C 以内，旧条目及归属清理、删除事件仅一次，新 ID 可再次准入。覆盖主动清空恢复、Replay 容量错误与代理仍转发。另按下方 DB-15 分支核对恢复事件。 |
| WP05B-DB-16 | 满容量时写入回滚与淘汰竞争 | 按下表分支独立验证。每次均核对存储、文件、可见状态、通知顺序和容量。 |

**DB-15 事件次数分支**。复用[淘汰失败恢复终态](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L2505-L2535)的设置。令 C = 1，保留一条关注主机记录。同批提交非关注主机 X 的 Pending → Terminal，令针对 X 的独立 `DELETE` 失败。在后端发布处按 X 计数，避免前端合并掩盖重复通知。

- X 仍可查。只发 1 次终态 `session-upsert`，随后发 1 次 `session-completed`，序号和版本与提交记录一致。Pending 摘要与移除通知均为 0 次。另核对 1 次最终 `session-detail-updated`。
- 后续批次不再写 X。清理重试失败不重发上述事件，重试成功仅发 1 次 `session-remove`。另以[容量充足的同批提交](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L2541-L2562)作对照，ST-10 仍依次发 Pending 和 Terminal 两次摘要、一次完成通知。

**DB-16 分支**。将 C 设为 2，无关注主机，按顺序写入已完成的 A、B。记录两者的序号、版本、trace、外置正文路径与字节。新 ID X 已 spill。用可控故障分别命中写入、无行检查和独立删除，避免一次故障同时屏蔽后续阶段。

| 输入与故障 | 定稿后必须观察到的结果 |
| --- | --- |
| 同批更新 A、新增 X，仅令外层 `COMMIT` 失败，允许独立删除成功 | A、B 旧证据逐项不变，未尝试删除它们。A 显示未提交回退，基础版本仍是旧值。X 已准入、未提交、未保留，无行、回退、revision、门或会话事件，可信目录已清理。拒绝准入计数不增加，未保留计数和提示可见。 |
| X 的保存点单独失败，A 更新成功 | A 只递增一次并发布一次完成，B 不变。优先放弃 X，不能为 X 删除 A 或 B。另留一个空位重测，X 可保留回退，证明仅放弃超额项。 |
| A 更新单独失败，X 提交成功 | A 旧证据与失败回退均保留，B 按常规淘汰，X 可查。注入 B 的 DELETE 失败时恢复 B，三个摘要均保留，无删除事件。解除故障后下一批只重试原淘汰目标，B 只删除并通知一次。 |
| 外层回滚后无法核实 X 无行 | 保留 A、B 旧证据与 X 的可信归属，X 按已保留的失败状态定稿，不另选旧行。持续失败按 DB-15 限制准入。解除故障后先核对无行，再清理 X 并仅通知一次移除。若期间 X 已提交，不得沿用无行清理资格。 |
| X 同批先成功后失败，外层成功 | 分别覆盖 ST-11、ST-13。按已提交槽位参与常规容量处理，不能按仅失败的新 ID 放弃。按本例顺序淘汰 A，保留 B 和 X。X 对外显示最后失败状态，已提交证据、基础版本与完成事件符合对应终态用例。 |

### 4.2 终态矩阵（与计划表对应，不依赖实现细节）

下表默认容量充足且回退可留存，容量竞争按 DB-15、DB-16，回退超限按 VER-12。只有通过准入与生命周期校验的槽位参与状态转换。

| ID | 原状态 → 本次写入 | 成功/失败 | 完成记录与旧证据 | 完成事件 | 可见详情 |
| --- | --- | --- | --- | --- | --- |
| WP05B-ST-01 | 不存在 → Pending | 成功 | 不产生完成记录 | 不发布 | 可见，未标记正式完成 |
| WP05B-ST-02 | 不存在 → Terminal | 成功 | 新增完成记录与 `contentVersion=1` | 发布一次 | 已提交 |
| WP05B-ST-03 | Pending → Terminal | 成功 | 新增完成记录与版本 | 发布一次 | 已提交 |
| WP05B-ST-04 | Pending → Terminal | 失败 | 无新完成记录；数据库仍 pending | 不发布 | 有界失败回退详情，`evidenceState=uncommitted` |
| WP05B-ST-05 | Terminal → Terminal 更新 | 成功 | 保持 `sequence`，`contentVersion` 递增 | 同序号再次发布（保持既有语义） | 已提交新版本 |
| WP05B-ST-06 | Terminal → Terminal 更新 | 失败 | 保留旧完成记录、旧证据、旧版本 | 不发布本次 | 可读最新失败回退详情；标记未提交；旧证据仍可读 |
| WP05B-ST-07 | 不存在/Pending → Pending+Terminal 同批 | 外层提交失败 | 保持批前状态 | 不发布 | 失败回退，未提交 |
| WP05B-ST-08 | Terminal 已存在 → 通过生命周期校验的 Terminal 更新 | 外层提交失败 | 保留旧完成记录、旧版本与旧证据 | 不发布 | 失败回退，未提交，旧证据可验证。倒序 Pending 按 DB-02 拒绝，不产生回退 |
| WP05B-ST-09 | 任意 → CLI 写入失败 | 失败 | 事务语义失败并影响运行状态 | 否 | 不套用桌面继续策略 |
| WP05B-ST-10 | 同批同会话 Pending→Terminal（新写入器） | 成功 | 1 次外层 `COMMIT`；两个独立保存点；触发器只在 terminal 保存点插入 1 条完成记录与版本 | pending upsert → terminal upsert → 仅 1 次 `session-completed` | 最终为已提交终态；提交前独立连接看不到任一步 |
| WP05B-ST-11 | 同批同会话 Pending→Terminal，terminal 可隔离失败 | 失败（terminal 保存点回滚） | pending 保存点保留并随外层提交为 pending；terminal 无完成记录/旧完成记录不变 | 不发布本次完成事件 | terminal 失败回退标记未提交；批内其他会话可提交 |
| WP05B-ST-12 | 同批同 ID 两次 Terminal 成功（新写入器） | 成功（外层提交） | 最终证据为第二槽位；`sequence` 保持；`contentVersion=batchBase+1`（无历史则 1；只递增一次） | 仅 1 次 `session-completed`，带最终版本；不发布中间版本 | 最终为第二槽位，已提交；提交前独立连接看不到任一步 |
| WP05B-ST-13 | 同批同 ID 第一次 Terminal 成功、第二次隔离失败 | 部分成功（外层提交） | 最终证据为第一槽位；`sequence` 保持；`contentVersion=batchBase+1`（无历史则 1） | 第一槽位发布 1 次 `session-completed`；失败槽位不发 | 最终可见为第二槽位失败回退，`uncommitted`，基础版本为第一槽位已提交版本（不是 `batchBaseVersion`）；DB/自动化仍读第一槽位 |
| WP05B-ST-14 | 同批同 ID 两次 Terminal 后外层 `COMMIT` 失败 | 失败（整批回滚） | 保持批前完成记录/版本；所有槽位的失败基础版本均为 `batchBaseVersion`，不出现事务内版本 | 0 次 | 最终可见为最后槽位失败回退，`uncommitted`；DB/自动化保持批前证据 |

现有回归测试须保持原断言意图。`bootstrap/mod.rs` 保留失败终态详情的冷读和热读测试。同批 Pending → Terminal 的常规路径（`pending_and_terminal_in_one_batch_emit_completion_only_after_terminal`）发布两次摘要，淘汰失败恢复路径（`failed_eviction_announces_the_restored_terminal_once`）只发布一次终态摘要，两者均只发布一次完成通知。保留 `session_completion.rs` 的重复终态保留序号测试，以及 `capture-cli` 的规则干预和证据不可用测试。既有事件断言不能验证外层提交或保存点。新写入器须执行 DB-15 与 ST-10～ST-14，其中 ST-12/13/14 验证同 ID 多终态的最终版本、事件与基础版本规则。

### 4.3 文件层与跨进程（建议放 `aiproxy-capture-store` / `aiproxy-db` 文件测试）

| ID | 场景 | 关键断言 |
| --- | --- | --- |
| WP05B-FILE-01 | 同 ID 重写 + 会话 `SAVEPOINT` 回滚 | 旧数据库引用仍指向旧文件并读到旧内容；新文件可留作孤立版本 |
| WP05B-FILE-02 | 外层提交失败后重开 | 旧引用/旧证据可读；已写新文件不成为已提交引用 |
| WP05B-FILE-03 | 写文件后提交前进程崩溃 | 重开后旧已提交记录仍可读；不出现“旧路径消失” |
| WP05B-FILE-04 | 成功提交新版本 | 新旧版本文件均保留；旧路径仍可读，不在提交后后台删除 |
| WP05B-FILE-05 | 有数据库行的显式删除、保留一条、清空和淘汰 | 成功后旧版、新版和无引用文件均离开活动目录，保留目标仍可读。数据库删除失败保留行、文件和归属。清理失败按现有部分成功契约报告。无行目标另见 FILE-09。 |
| WP05B-FILE-06 | 旧 `<kind>.body` | 只读兼容可读；新写入不复用旧固定路径 |
| WP05B-FILE-07 | 正文写盘失败 | 桌面失败项保持内联并记录结构化错误，已成功项只引用实际存在文件；Headless 快速失败且不向上层交付半套引用；旧已提交证据不受影响，两侧分别断言 |
| WP05B-FILE-08 | 版本路径冲突与不覆盖 | 预先占用/注入待发布版本路径后写入：重试新 token 成功或明确失败，既有目标与旧版本内容保持不变；无覆盖发布、失败时无数据库坏引用 |
| WP05B-FILE-09 | 首次 spill 成功但无行的目录归属与删除 | 新 ID 写入 ≥256 KiB 正文，分别注入首条保存点失败、整批回滚和写文件后提交前任务异常。确认 SQLite 无行。分别在回退可读、被淘汰和超限时执行显式删除、保留一条删除其余及容量淘汰，验证仅清理目标目录，未知 ID / HAR / 非法路径 / 非目标目录不受影响。另测全量清空，提交后整个活动正文根目录摘除，归属清空，根目录外文件不受影响。注入数据库删除阶段失败时文件与归属保留，重试成功才清理。注入文件清理失败时核对错误、数据库计数及全量清理兜底。 |
| WP05B-XPROC-01 | 两独立 OS 进程确定性同步 | 文件数据库 + 两个独立操作系统进程（至少读取方为独立子进程），用 pipe/stdio 或本地握手同步；读者先取得旧引用并暂停，写入者提交新版本，读者恢复后读到一致旧内容；不得用进程内 barrier/channel 或 sleep 代替 |
| WP05B-XPROC-02 | 提交后旧版本保留 | 代码路径没有提交后主动删除旧版本的 GC；旧引用读取仍成功 |
| WP05B-DISK-01 | 基线及重复更新磁盘增长 | 单会话先走完整 `pending→terminal` 基线（0 次终态重写），再分别做 1/10/100 次终态更新（含 pending/terminal 失败注入）；覆盖 256 KiB 边界、1 MiB、8 MiB 不可压缩请求体与响应体。基线核对 request×2（pending+terminal）+ response×1（达标时）；记录版本文件数、实际字节、已提交引用与未引用文件、单会话目录大小及结论 |

本表与 DB-06 的独立连接/重开必须使用文件库和独立连接或进程，不能用每连接独立的内存库。本节的 `重开` 指直接重新打开 SQLite 文件核对持久化状态，不经由 `AppState` 启动/退出流程；桌面正常启动初始化与优雅退出（`RunEvent::Exit`）都会尝试清空会话，会掩盖崩溃持久性断言。退出清理按 §3.2 与会话写入互斥，超时跳过两步，崩溃/强杀不执行，`ExitRequested` 也不清理；DB-11 必须按独立进程终止后直接重开文件核对。

测试环境分工冻结：**DB-06** 用同一进程内两个独立 SQLite 连接验证事务可见性；**XPROC-01** 必须有独立操作系统读取进程验证无进程内 pinned/LRU 保护；**DB-11** 用独立可写进程在 `COMMIT` 前被终止后由父进程直接重开文件。两者不可互相替代：同进程双连接或同进程线程测试只能作快速回归，不能作为跨进程生产启用证据。

### 4.4 证据内容版本与可见状态

| ID | 场景 | 关键断言 |
| --- | --- | --- |
| WP05B-VER-01 | 同 ID 终态再次成功提交 | `sequence` 不变、`contentVersion` 递增；详情与 Protobuf 解码刷新到新版本，旧解码不残留 |
| WP05B-VER-02 | 同 ID 终态再次提交失败 | 不新增/不修改完成记录与旧证据；不发布本次完成事件；失败回退详情标记未提交、基础版本/`visibleRevision` 正确前进；自动化/MCP 仍读旧证据 |
| WP05B-VER-03 | 相同完成序号的重复通知 | 同序号更高版本进入 `startSessionCompletionSync` 的 pending 与 store，触发 revision 并失效详情/解码缓存；同序号同版本为空操作；MCP 完成水位不前进 |
| WP05B-VER-04 | 旧完成记录迁移、能力协商与旧载荷解析 | 真实 schema v2 迁移及其失败注入/重开测试后旧记录 `contentVersion=1`；同一仅缺 `contentVersion` 的载荷在 `sessionEvidenceVersioning=false`/旧后端环境按旧载荷归一为 1 且不丢事件/整份列表，在能力为 `true` 的新后端环境明确拒绝；`parseSessionCompletionRecord(s)` 两条路径一致，`0`/负数/非整数/类型错误拒绝；旧客户端可解析新载荷但不得声称获得刷新语义。代次字段独立验证见 VER-17 |
| WP05B-VER-05 | 捕获预算降级后的已提交会话 | 仍可提交并标记覆盖度；不得把预算降级误报为“完整证据原子性” |
| WP05B-VER-06 | 延迟内容补丁、未提交回退与能力协商 | `get_session_detail_content` 返回的正文/元数据与详情同源，携带 `visibleRevision`/`sessionEpoch`/`evidenceState`/基础版本；未提交回退不绕过标记；revision 或 evidence 不一致时不得 merge，返回权威详情或结构化 stale 错误；旧补丁缺字段时，当前详情若为新契约则拒绝并重读，旧详情则走 legacy 守卫，且不得清空当前 revision/evidence 元数据；同一缺字段详情/补丁在 `sessionEvidenceVersioning=false` 允许 legacy、在 `true` 时明确作为契约错误拒绝 |
| WP05B-VER-07 | 明细更新信号、清空重同步与索引生命周期 | 缓冲或迟到的 `session-detail-updated` 在 `remove`/`sessions-removed`/`sessions-cleared` 后不创建查询、不 refetch、不写缓存；清空窗口内旧 epoch 事件不处理，提交后不重建详情查询，回滚恢复不重放旧信号；**清空前开始、清空提交后才返回的慢详情/内容补丁因快照 epoch 低于当前值被丢弃，不写入缓存**；**清空 >5,000 个已知 ID 后，对最早失去墓碑保护的 ID 先验证无现存查询时事件无效果，再预置一个现存查询投递旧 epoch 失败事件，断言因 epoch 不匹配不写缓存/不 refetch**；**收到 `sessions-cleared` 却漏收 `sessions-clear-committed` 时，由严格高于本轮 `baseEpoch` 的明细事件/详情成功/`SESSION_DETAIL_UNAVAILABLE` 错误 details 结束旧窗口、清理旧缓冲/回滚状态并采纳 epoch，对活跃查询至多触发一次有界重读，后续新会话更新无需重新加载页面即可继续**；重载时由详情成功/错误响应恢复同步；旧版 `null` 清空载荷按 legacy 处理，新版缺失 `clearId` 或基准 / 提交代次时拒绝并核对；滚动淘汰/删除/清空后前后端 revision 与事件索引随会话清理、不为已删除 ID 建立无限增长条目；旧失败不覆盖新版本 |
| WP05B-VER-08 | 冷读与缓存命中的版本一致性 | 清空详情缓存后冷读及 `get_session_detail_content` 返回的 `evidenceState`/`evidenceContentVersion` 与完成记录一致；pending 详情也获得 revision 但内容版本为空；首次物化后重复冷读不推进 revision，详情 LRU 淘汰后重建仍返回同一已提交 revision；旧 schema 只读兼容不因缺列失败；缓存命中不默认回退为 1 |
| WP05B-VER-09 | 失败信号基础版本三态与批前值 | 已知版本、确认无完成记录、版本未知三态可区分；进入事务时由写前预读得到数字或 `null`；提交前锁中毒/spawn/JoinError 且无缓存兜底时输出未知；不得把可能已提交的任务仅按未知基失败处理而不核对；缓存兜底若实现，其版本不得被失败回退污染；外层回滚时所有槽位基础版本为 `batchBaseVersion`，不出现事务内版本；未知基础但 revision 较新可标记未提交，revision 新而已知基础落后时不得降级已提交状态 |
| WP05B-VER-10 | 已提交证据读边界与跨版本隔离 | 构造 v1 已提交（trace 与正文 A）后 v2 写入失败并覆盖正文/形成回退（正文 B）：`read_visible_session_detail` 返回 B 且 `uncommitted`；`read_committed_session_evidence`、external/proxy 正式证据、`wait_for_session_patch`、Agent Send captured 判定只看到完整 v1（正文 A + v1 trace + 版本 1），不得拼出 v1 trace + v2 正文或 v2 详情 + v1 trace；trace 写失败被吞与固定路径 spill 覆盖场景必须分别验证；v2 成功提交后整体切到 v2；offline/proxy baseline 不读失败回退，已提交 pending baseline 只作输入、不进正式 `evidenceSessionIds`；搜索与证据读取要么同快照要么经 `(sequence, contentVersion)` 校验后重试 |
| WP05B-VER-11 | 连续失败与可见快照身份 | 已有 v1 时 T2 失败正文 B、T3 失败正文 C，或无完成记录时两次失败：`visibleRevision` 按可见写入递增且 T3 更大；确定性让 T2 的延迟详情/内容补丁晚于 T3 详情到达，断言缓存、返回值与调用方本地状态均不出现 B 覆盖 C；同 revision 才可合并，旧 revision 补丁被拒绝或丢弃并重读；迟到的无版本摘要不得改写版本化详情中的摘要或 revision；“补丁比详情新”时不得生成混合快照 |
| WP05B-VER-12 | 失败回退不可用、淘汰、恢复与迟到错误 | 同进程回退保留时读取返回 `uncommitted` 回退；覆盖 50 条与 16 MiB 边界：单项估算 >16 MiB（不驱逐已有回退）、第 51 条、累计超限或旧回退被淘汰后，`get_session_detail` 与 `get_session_detail_content` 均返回同一结构的稳定 `SESSION_DETAIL_UNAVAILABLE`（details 含 `sessionId`/`sessionEpoch`/`visibleRevision`/`reason`/可选 `baseContentVersion`），不返回 `SESSION_NOT_FOUND`/旧 DB 行、不调用 DB loader；被淘汰 ID 收到 `unavailable` 事件且 revision 前进，前端不把旧缓存当最新；**旧 `unavailable` 错误（revision 较低）晚于更高 revision 的新成功详情到达时，不得清空新详情、不得重新标记不可用或关闭其正式解码**；同 ID 后续成功提交恢复 `committed` 并清标记，删除/清空清理标记；在独立目录中使用同源合成样本分别验证以下场景。① 未经退出清理直接重开 SQLite，旧提交及对应正文仍可读，内存回退消失；② 正常重建桌面 `AppState` 并成功执行启动清理后，列表为空、原会话查无记录、旧正文不在活动目录；③ Headless 正常重开保留已提交记录 |
| WP05B-VER-13 | 提交与可见性定稿之间的并发读取 | 用 barrier 在外层 `COMMIT` 成功、缓存与 revision 定稿之前暂停写任务；分别执行热读、冷读（含 LRU 已淘汰/新会话无缓存）与延迟内容读取：热读只能返回旧 revision 对应的旧快照，冷读必须等待发布完成或丢弃旧 token 结果重试，不能返回新数据库正文配旧 revision；ST-13 中第一次成功槽位的中间内容不得作为最终详情穿透；放行后所有路径得到最终可见状态及新 revision；读取期间不跨数据库 I/O 持缓存锁、不要求全局生命周期锁 |
| WP05B-VER-14 | Protobuf 解码与终态更新的版本绑定 | v1 正文 A 发起 `expectedContentVersion=1` 的解码，暂停在获取读快照前，提交 v2 正文 B 并延迟完成事件。恢复后**必须返回 `PROTOBUF_EVIDENCE_STALE`**，包含预期 1、实际 2 和序号，不执行解码、不返回任何解码结果。另测读取 v1 并释放锁后延迟响应，待 v2 提交并被前端采纳再交付 v1 结果。迟到的 v1 结果不得写入 v2 键或显示在 v2 正文上。对齐后以预期 2 重读成功，仅当详情已提交且详情、完成 store、预期与响应四个版本相同时展示。未提交、不可用、版本未对齐时隐藏正式解码。legacy 单独验证。 |
| WP05B-VER-15 | 页面重载、错过上轮提交与连续清空 | 后端已提交代次 5，页面重载后本地尚未同步。收到本轮 `sessions-cleared(clearId=N, baseEpoch=5)`，再送达代次 5 的旧详情、补丁、错误和明细信号。均不得结算窗口或写回缓存。注入数据库清空失败，核对标签、导入、隧道、完成版本及回退恢复。本轮结算后改变标签选择，下一轮以新 ID、相同代次开始，重新取回滚基准。迟到的上轮回滚或命令结果无效。漏掉本轮提交事件后仅代次 6 或更高的权威结果可证明提交，活跃查询最多重读一次。另测正文清理部分失败、缺失字段、状态查询失败。前一轮核对未结束时的连续清空见 VER-18。 |
| WP05B-VER-16 | Inspector Automation 四类 trace 同版本 | v1 为四类 trace 和 entries 准备可区分数据，在 30 秒内同 ID 提交 v2。分两次独立验证。第一次在取得读快照前暂停请求，待 v2 提交后恢复，预期 v1 的请求返回 `SESSION_EVIDENCE_STALE` 且无数据。第二次读取 v1 并释放锁后延迟响应，前端采纳 v2 后再交付，四类与正文均保持 v2。任一类别读取失败不得展示半套数据。再令 v3 写失败、回退淘汰，确认未提交或不可用时隐藏 v2，恢复提交后显示新版本。覆盖 pending、删除 / 清空后迟到结果、HAR 与旧后端。 |
| WP05B-VER-17 | 清空前迟到的摘要、完成与在途列表 | 以代次 5 清空 5,001 条以上已知会话，确认 A 已失去墓碑保护。前端仅见序号 40，A 的旧终态摘要与完成序号 41 已在后端产生，延迟至代次 6 提交后交付。另起一轮让旧事件先入缓冲，再在 100 ms flush 前完成清空。交错交付旧完成列表与普通列表。A 不回到容器、列表、完成 store 或详情，不改水位、不触发重读。代次 6 的 B 在提交通知前后均可正常进入，迟到的同代次提交不清掉 B。同代次同序号更高版本仍刷新，旧代次更高版本仍丢弃。重载、漏收提交分别验证。能力开启时缺失或非法代次、列表代次混杂均拒绝并核对，legacy 缺代次仍兼容。 |
| WP05B-VER-18 | 加密隧道异步恢复与连续双回滚 | 按下表使用可控 Promise 分别延迟状态查询与列表响应。在核对结束前送达恢复事件和隧道重发，核对结果、标签归属、截止值与更新顺序。连续清空分别覆盖第二轮回滚和提交。 |

**VER-18 分支**。以[原标签恢复](../apps/desktop/src/features/sessions/use-session-events.test.tsx#L639-L654)和[清空失败立即重发](../apps/desktop/src/features/sessions/use-session-events.test.tsx#L919-L933)为回归锚点。标签一有隧道 T，标签二为当前标签。预置上一次成功清空的隧道截止值 t0 和独立淘汰的隧道 D。从已提交代次 5 开始。第一次清空 N 期间使 T 结束且字节增加，在截止值 t1 后建立隧道 U。连续清空时，第二次尝试 N+1 的截止值为 t2。让 T、U、V 分属不同主机，时间满足 `t0 < T.startedAt < t1 < U.startedAt < t2 < V.startedAt`。

| 受控时序 | 预期 |
| --- | --- |
| 数据库回滚，暂停清空状态核对，先交付 `sessions-restored` 和 T 的终态重发，再放行核对。期间不再发送 T。 | 核对前不提前解除墓碑。核对后普通列表与隧道同时恢复，T 仅出现一次并归属标签一，保持终态、最新双向字节和活动时间。U 及当前选择保留，D 不复活，恢复上一次 cutoff。 |
| 隧道列表读取后延迟返回，期间交付较新终态、重复快照、独立淘汰或关闭原标签 | 旧快照不回退终态与字节。独立移除优先，不复活已删除项或关闭的标签，不把旧隧道移到当前标签。 |
| 仅隧道列表失败、必要状态读取失败或暂存达到上限后再溢出 | 不应用半套回滚。缓冲有界，按最新权威快照重新核对，持续失败可见且可重读。另测仅完成列表失败，保留已确认序号和版本。核对期间同代次新会话与完成记录通过结算后补读出现一次。 |
| **连续双回滚**。标签一另有已完成会话 S，记录序号和版本。N 回滚后暂停核对，交付 T 的终态重发。两轮导入截止值之间在标签二新增导入 H，选中 U 所在组。以同一 `baseEpoch=5` 开始 N+1，令其也回滚。核对结束前新增隧道 V，不改变选择。分别将 N 的状态响应或列表响应延迟至 N+1 核对期间、结算后交付。 | N+1 的必要列表都成功且前后两次状态核对一致后才恢复一次，代次仍为 5，cutoff 回到 t0。T 和 S 各出现一次且仍属标签一，T 保持终态及最新字节和活动时间，S 的序号与版本不变。U、H 回到标签二，U 所在组仍选中，V 保留。两轮临时墓碑对恢复项均已解除，D 不复活。N 的迟到响应不改变结果、不触发重复重读，结算后基准和缓冲均释放。 |
| 复用双回滚时序，分别在两轮之间独立移除 T、在 N+1 核对期间关闭标签一，随后交付含 T 的旧快照 | 独立移除后 T 不复活。关闭标签一后不恢复该标签，不把 T 或 S 移入标签二。两种情况下 U、H 和 V 均保留。 |
| 复用双回滚的初始数据和两轮之间的新增项。N 核对未返回时让 N+1 提交，t2 后新增 V，随后交付 N 的响应 | 代次推进到 6，cutoff 保持 t2。T、S、U 和 H 均不恢复，V 保留。丢弃共享回滚基准和缓冲，旧响应不解除墓碑。正文清理部分失败仍按已提交处理。 |

### 4.5 桌面单条入口与独立写入边界

| ID | 场景 | 关键断言 |
| --- | --- | --- |
| WP05B-ENTRY-01 | 单条入口统一为批=1 | Compose 发送（含 Repeat）、集合批量执行、Agent 回放均经同一事务写入器：成功时完成记录、trace 和正文引用同事务提交，正文文件已先行发布。通过测试 seam 注入 trace 阶段失败时数据库无半证据、不发布完成事件、缓存进入未提交回退、不产生旧固定路径新文件；集合仍逐项独立提交；检查单条结果的 `admitted`、`committed` 与 `retained`，仅最终可见时有 `visibleRevision`，准入拒绝不进入事务。Agent Send 只经代理抓包路径写入一次 |
| WP05B-ENTRY-02 | WS 消息独立事务边界 | WS 消息由独立 collector 写入，不随会话单元回滚；会话写入失败不删除已提交 WS 消息，WS 写入失败也不使会话回滚；与文档边界声明一致 |
| WP05B-ENTRY-03 | Agent Send 捕获判定 | 批写入失败、仅有失败回退时不得报告 captured；须经 `read_committed_session_evidence` 等待已提交终态；成功路径只报告已提交会话，失败回退只可出现在未提交提示中 |
| WP05B-ENTRY-04 | 单条取消与生命周期锁 | 单条写任务已准入并进入阻塞写入后 drop 调用方 future，再由 clear/delete 入场：已准入写任务继续持生命周期锁直至提交、缓存与事件完成；不出现锁提前释放或“已写库但无缓存/事件”。真实退出清理另由 ENTRY-06 验证 |
| WP05B-ENTRY-05 | Agent Replay 持久化失败与成功判定点 | 仅存在于失败回退的源不得发起回放。上游已响应后分别注入准入拒绝、事务失败和本次新会话未保留，返回 `REPLAY_NOT_PERSISTED`、`retryable=false`、`requestSent=true`、`attemptedSessionId`、响应信息及具体原因，无成功 `newSessionId`，不自动重发。准入拒绝和事务回滚后无新行或完成记录，源会话保持不变。只有手动再次调用才可发起新请求。覆盖满容量且旧会话均为关注主机。成功分支用 barrier 暂停在本次淘汰完成、生命周期锁释放前，独立只读连接确认新行和完成记录可查，结果为 `committed && retained`。再暂停审计或 IPC 发送，允许解锁后的独立删除、清空或下一批淘汰先完成，验证不会改写原持久化判定、阻塞清理或触发重发。每次已发送场景上游计数为 1。 |
| WP05B-ENTRY-06 | 退出与正文发布、已准入任务竞争 | 批量和单条分别在正文发布后、取 DB 锁前暂停，取消等待方，再触发真实退出清理路径。确认关闭新准入，排队任务不得落盘，已准入任务未完成前不得清库或摘除目录。放行后验证提交时引用可读，随后清库并摘除。另注入等待超时、数据库清理失败，分别断言两步跳过或保留正文，代理恢复仍执行。直接重开文件检查无悬空引用，再正常启动验证清理。仅 `ExitRequested` 不执行退出清理。 |
| WP05B-ENTRY-07 | Compose / Repeat 命令返回与详情事件乱序 | 两个入口分别覆盖明细事件早于命令且无查询、命令先返回、已有更高 revision、返回前已删除或已清空。沿用默认 60 秒缓存，在窗口内打开真实 ID 必须取得权威详情，执行结果不得写入或覆盖正式键。持久化成功、失败回退、不可用、容量拒绝分别验证状态、提示及列表；临时查询移除，未保留 ID 不复活，执行结果仍可查看，上游请求仅一次。集合结果也不得写入正式详情。 |

### 4.6 迁移、备份与恢复演练

| ID | 场景 | 关键断言 |
| --- | --- | --- |
| WP05B-MIG-01 | 带 WP-05A 保护的 v1 → v2 升级和备份恢复 | 使用可追溯的 v1 写者（如 `a9c3de89` 的桌面和 CLI）生成文件库，确认 `user_version=1`。停写并备份后升级，在隔离目录中按 v1 预期路径放置 v2 副本，验证 v1 写者在 WAL / DDL 前返回 `SchemaTooNew`、库与正文未改写。将升级前备份恢复到隔离目录，用对应 v1 写者打开；承诺保留的 Headless 证据须逐字节读回至少一份达到落盘门槛的外置正文。桌面临时会话按隐私策略同时排除行与正文。记录回退点后数据损失边界。独立于 VER-04 的事务回滚测试。 |
| WP05B-MIG-02 | 真实 `v0.21.2` → v0 → v1 → v2 与无保护旧写者隔离 | 用 `v0.21.2`（`ce2aa7cc`）生成真实旧库，确认 `user_version=0`。验证新写者一次打开顺序执行历史基线和 v2 迁移；注入第二步失败后保留可重开的 v1，再次打开完成 v2，核对完成序号、trace、索引、外键和保留正文。仅在一次性副本上观察旧桌面 / 可写 CLI 直开 v2 的实际行为，不要求 `SchemaTooNew`。另在拟发布的隔离方案下验证两种旧入口无法触及活动 v2 库或正文，检查文件和记录不变；旧版仅打开独立恢复的升级前备份。记录各二进制来源、路径及只读 MCP 能力差异。 |

## 5. 迁移与生产启用门槛

1. **Schema 版本 2**：无版本号的 v0 库先跑完 WP-05A 的可重入历史基线并写入 v1，再在 WP-05A 的 `CURRENT_SCHEMA_VERSION`/1→N 运行器上新增首个真实迁移（v2 步骤失败时仅回滚到 v1），包含两项：为 `session_completions` 增加 `content_version INTEGER NOT NULL DEFAULT 1`（及必要索引）；重建 `script_runs` 以迁除 `rule_id → script_rules(id)` 外键，同时保留 `session_id → session_summaries(id)` 会话外键、`script_run_entries → script_runs(id)` 级联、现有索引与全部数据。WP-05A 只验证了运行器语义（合成 v2/v3），且外键重建只在 `user_version=0` 的 baseline 执行；v1 库不会自动修复，v2 迁移也不能只追加到 baseline。外键重建须在迁移器允许的事务边界执行（不能在 `foreign_keys=ON` 的事务内直接 drop 旧表导致 entries 被级联清空），并新增真实 v1→v2 失败注入、回滚、重开与 `foreign_key_check` 测试（并入 VER-04/DB-10）。
2. **开发与测试先行**：数据库事务、保存点错误分类、不可变正文文件与内容版本可以拆 PR 开发并在测试中独立验证；但任何扩大现有事务回滚范围的生产写入路径必须等**不可变正文引用安全方案与文件层/跨进程测试**通过后才允许启用。
3. **默认关闭/一次性切换完整路径**：若正文引用安全方案延期，数据库事务部分只能保持开发/测试/默认关闭，不得以“数据库部分已完成”为由提前切换生产写入路径。生产发布一次性切换到完整安全路径；不得长期维护两套可运行的生产写入器，也不得把“数据库已切换、正文仍旧路径”作为可发布中间态。开发期开关仅用于测试/默认关闭，不作为永久双实现。只要 v2 库在功能关闭期仍可能被旧写者写入，旧写者必须通过共享版本原语维护 `contentVersion` 并通过 DB-14 验证；无法控制的历史写者必须与 v2 隔离。任一条件不满足均不得启用 v2 迁移。
4. **不批准运行时版本文件 GC**；第一阶段只做生命周期清理。若磁盘测量不可接受，另立 GC/跨进程读者保护设计评审。
5. **Schema v2 启用与回退边界**。迁移启用与功能启用分别评审。桌面、随包 capture CLI 和 MCP 同版本交付，记录实际版本与数据目录。关闭功能开关不能撤销 schema 迁移。生产启用前按下列版本分组验证。
   - **无版本保护的旧版**（以 `v0.21.2` 为真实样本）。无论用户是否曾安装 v1，都不能假设旧程序会拒开 v2。迁移前停写并取得目录所有权。推荐将 v2 数据库与正文作为成套数据隔离在旧版无法写入的位置，或采用可验证的部署限制阻止旧版访问。覆盖桌面默认目录、可写 CLI 显式目录和卸载后重装旧版的入口。仅改目录名、写新标记、要求同版本发布或依靠 `DataDirOwner` 并发锁，均不能阻止锁释放后旧版再次写入。若无法验证隔离，暂停 v2 迁移。禁止在用户真实目录试开旧版。
   - **有版本保护的 v1 写者**（含 WP-05A 且最高支持 v1）。验证桌面与可写 CLI 在 WAL / DDL 之前拒开 v2，错误为 `SchemaTooNew`。具备版本探测的只读 MCP 可报告较新库，仅作诊断；不得把旧 MCP 未告警视为安全。
   - **恢复步骤**。升级前停写，使用 SQLite backup / `VACUUM INTO` 或 checkpoint 后完整复制数据库及对应 WAL / SHM。回退时停止全部写者，隔离 v2 数据，在独立目标恢复升级前整套备份并核实版本，再用与备份匹配的旧版打开。不得在 v2 原目录直接安装旧版、降低 `user_version` 或混用两套正文。发布说明应写明恢复点之后的新增数据会丢失，并给出前向修复选项。
   - **备份/恢复必须覆盖外部正文的范围**：数据库不包含 `BodyStore` 中的大正文，只备份 SQLite 却承诺恢复会话证据会产生悬空引用。备份范围必须与恢复承诺一致：保留证据的桌面/Headless 恢复必须在停写后同时备份数据库及其引用的正文目录（或取得等价的 DB+正文一致性快照）；只备份 DB 的恢复不得宣称会话正文可恢复。若桌面临时会话按既有隐私/启动清理策略明确排除在恢复承诺之外，恢复流程必须同时清理/排除对应会话表与正文目录，不能留下指向缺失文件的旧行；不得为备份而改变既有启动/退出/用户主动清理策略。恢复验收除 `user_version`/打开成功外，必须在承诺保留证据的场景实际读取至少一份外置正文并核对内容；桌面临时会话范围需在发布说明中写明。
   - 迁移事务回滚、真实备份恢复、无保护旧写者隔离分别验收。WP05B-MIG-01 和 WP05B-MIG-02 均通过后才允许启用 v2 迁移。
6. **Script trace 外键作为生产前置**：`script_runs.rule_id` 的规则外键迁除并入 v2 迁移并先于新写入器生产启用；未完成迁移/DB-10 验收前不启用。会话外键与历史 trace 的保留语义不可退化。
7. **生命周期与前端生产门槛**。除已有事务、文件、跨进程和版本测试外，必须交付持续淘汰失败、恢复及通知次数（DB-15）、满容量下写入失败保护旧证据（DB-16）、无行正文删除（FILE-09）、退出互斥（ENTRY-06）、清空基准代次（VER-15）、摘要与完成事件跨代次乱序（VER-17）、隧道异步恢复与连续双回滚（VER-18）、Compose / Repeat 乱序（ENTRY-07）和 Automation 版本绑定（VER-16）的结果。DB-02 与 ST-08 区分拒绝和回滚，ENTRY-05 记录锁内判定与锁外删除。VER-12 分开记录文件重开、桌面启动与 Headless 重开。VER-14 必须验证拒绝解码。未通过的路径不得宣称支持 `sessionEvidenceVersioning`。
8. **实现启用时同步文档**。
   - [ARCHITECTURE.md](ARCHITECTURE.md) 补充外层事务与保存点、schema、容量准入、正文归属及退出顺序。[发布指南](RELEASE_GUIDE.md) 记录历史写者隔离、备份与恢复步骤。
   - [API_SPEC.md](API_SPEC.md) 更新详情及补丁的 `visibleRevision`、`sessionEpoch`、`evidenceState`、`evidenceContentVersion` / `baseContentVersion`，摘要、明细与完成事件及完成列表的代次和校验时点、清空的 `clearId` / `baseEpoch` / 提交代次、清空状态核对、同代次连续回滚及隧道恢复、无行正文清理及删除计数。列明 `sessionEvidenceVersioning` 协商、Protobuf 与 Automation 的预期和实际版本、混合版本兼容及只读边界。
   - 对齐错误码及重试语义，包括 `REPLAY_NOT_PERSISTED`、`SESSION_DETAIL_UNAVAILABLE`、`SESSION_DETAIL_CONTENT_STALE`、`PROTOBUF_EVIDENCE_STALE`、`SESSION_EVIDENCE_STALE` 与容量拒绝。区分准入拒绝、失败未保留与回退不可用。标明 Replay 成功保证截止于生命周期锁内的最终保留判定。
   - 根据实际验证结果更新 [TECH_DEBT_PLAN.md](TECH_DEBT_PLAN.md) 和 [R12 审查记录](CODE_REVIEW_v0.21.1.md#L201) 的实现与验收状态。届时同步 [ADR-009](DECISIONS/ADR-009-agent-replay-and-temporary-rules.md) 的 Replay 失败语义、双语帮助与 Agent Skill，说明未保存的执行结果、抓包容量提示、Inspector 的未提交 / 不可用状态、Automation 和 Protobuf 限制以及回放失败禁止自动重试。
9. **估算复核**：新增正式证据读取、可见修订号、清空代次、Protobuf 与 Automation 版本绑定、历史写者隔离和退出互斥、真实外键迁移、跨进程/并发测试与备份恢复演练后，原技术债计划中生产实现 6–11 人日的估算已偏乐观；冻结后应按实现范围重新评估，不得为贴合旧估算压缩故障与并发测试。

## 6. 已采纳的设计决定

2027-01-02 正式采纳第六轮评审的全部 36 项推荐默认决定。下表确定设计、验收和启用条件。仍须按 §3 和 §5 的要求实测批大小、锁等待、查询延迟和磁盘增长。

| 决定 | 已采纳方案 | 影响 |
| --- | --- | --- |
| 正式证据读取边界 | 分离 `read_visible_session_detail`、`read_committed_session_detail`、`read_committed_session_evidence`；正式验证与捕获成功判定只用后者；baseline 只用已提交 DB 行，offline pending 仅作输入 | 自动化、MCP、Agent Send、baseline 与 UI 分层 |
| 证据版本字段名与合法值 | `session_completions.content_version`；成功终态 `contentVersion`，失败基础版本 `baseContentVersion`；正式值必须为正安全整数 | 共享类型/parser/查询键/迁移 |
| 旧记录默认值与递增口径 | 旧记录与首次完成默认 1；每个外层事务对每个 ID 的最终已提交终态证据最多 +1；同批多终态共享一次递增 | 旧库刷新、同批版本与事件 |
| 版本递增的写者覆盖 | 共享单条原语与 `capture_runs::upsert_run_session` 负责终态递增；新批量写入器用共享低层并在批级定稿；功能关闭期若可写 v2 也必须遵守；禁止绕过 | 独立抓包、旧写者与迁移窗口 |
| 未提交详情状态字段 | `evidenceState: "committed" \| "uncommitted"` + `visibleRevision` + `evidenceContentVersion?` + `baseContentVersion?`；事件另有 `"unavailable"` | Inspector、Protobuf 遮罩/标注与失败回退缓存 |
| 可见快照身份 | `visibleRevision` 为桌面进程内全局单调正整数、不持久化；作为可见详情/补丁/事件的新旧依据；不替代完成序号或内容版本 | 连续失败、延迟补丁、乱序事件 |
| 清空代次与重同步 | `sessions-cleared` 携带 `clearId` 与 `baseEpoch`。成功提交才推进代次，提交结果携带 `clearId` 和 `sessionEpoch`。窗口内仅严格高于本轮基准的权威代次可证明提交。无 ID 的恢复事件须核对清空状态。窗口外按已见代次同步 | 页面重载、连续清空、失败恢复、漏收与迟到事件 |
| 摘要、完成与隧道恢复 | 摘要事件携带独立代次元数据，完成事件和列表项同时携带代次与内容版本。接收和落地都检查代次。同代次连续清空保留最早未决基准，仅最新窗口双重核对后恢复普通会话和隧道，完成记录单独补齐。结算或代次推进后释放基准 | 防止旧事件复活和异步等待丢失隧道终态 |
| 提交—可见性同步协议 | 写入准入登记 per-ID `publishing` 门与发布代次 token；冷读不得在门内绑定新库快照到旧 revision；提交后仍在门内完成 revision/缓存/回退定稿再清门；内容补丁同样受门保护 | 提交与缓存定稿竞态、ST-13 中间态 |
| 契约能力协商 | 启动/状态握手增加 `sessionEvidenceVersioning`；`true` 严格校验必填字段，`false`/缺失按 legacy；Compose/集合/Replay/HAR 等非正式详情不参与该契约 | 旧后端兼容与契约错误判别 |
| 旧后端/混合版本兼容 | 启动能力 `sessionEvidenceVersioning` 区分 legacy 与新契约；缺新字段仅在 legacy/能力 false 时允许，能力 true 缺字段为契约错误；不伪造 `visibleRevision`/`evidenceState`、不声称 WP-05B 强一致；新详情遇到旧补丁拒绝并重读；旧版 `sessions-clear-committed=null` 按旧逻辑处理 | 升级窗口、parser 与合并测试 |
| 未提交/不可用详情与 Protobuf | 第一阶段对未提交与不可用详情隐藏正式解码，只显示未提交/不可用提示；旧已提交证据可独立查看，禁止混合为同一版本 | UI 交互与用户帮助 |
| Protobuf 版本绑定 | 解码请求带 `expectedContentVersion`；后端同一读快照校验并返回实际版本，不一致 `PROTOBUF_EVIDENCE_STALE`；查询键/展示同时核对详情、完成 store、实际解码版本 | 离线解码与终态更新并发 |
| Automation 四类 trace | 一次读取已提交快照，按会话、序号及内容版本缓存。版本不符返回 `SESSION_EVIDENCE_STALE`，未提交或不可用时隐藏正式 trace | Inspector、共享契约、旧后端与导入 |
| Compose / Repeat 详情归属 | 请求结果只用于执行结果展示，乐观数据限临时 ID。真实 ID 使用权威详情，命令响应不得覆盖 | 事件乱序、失败回退和容量拒绝 |
| 批编排归属 | `aiproxy-db` 负责批量事务写入器、保存点、错误分类、trace 与版本处理。`capture-store` 仅负责转换和结果映射 | 桌面批量和单条入口共用同一写入器，独立抓包保留同事务快速失败语义 |
| 单条入口迁移与返回契约 | 单条以批=1委托统一写入器并返回持久化 outcome（新增 outcome 入口或改 `upsert_session_async`）；Compose / Repeat / 集合内部处理未保存提示，公开响应仍表达请求执行结果。Replay 检查 `committed`、`retained` 与可查询性，失败时返回结构化 `REPLAY_NOT_PERSISTED`（非重试、说明已发送、不自动重发），不得返回成功 `newSessionId`；成功保证截止于本次淘汰完成、生命周期锁释放前。锁外独立删除不追溯改判 | 入口一致性、失败可见性、Agent 控制 API |
| 同批同 ID 的版本与事件 | 每 ID 保存 `batchBaseVersion`；失败结果在外层失败时用批前版本、外层成功时用前序已提交版本；`contentVersion` 每批最多 +1；仅最终保留的 ID 发事件，`session-completed` 仅最后成功终态一次；明细只发最终可见状态；常规 `session-upsert` 保留槽位顺序，淘汰失败恢复的 ID 只发一次最终摘要 | 事务定稿、DB-15、ST-10/12/13/14 |
| 明细更新信号 | `session-detail-updated` 带 `visibleRevision`、`sessionEpoch`、`evidenceState`（含 `unavailable`）、`baseContentVersion` 三态；不扩展 `SessionSummary`；不创建查询，清空用 epoch + 缓冲 + 墓碑组合防护 | 事件契约、前端缓存、清空竞态 |
| 失败回退不可用 | 不扩大 50 条/16 MiB 缓存；回退不可用返回同一结构的 `SESSION_DETAIL_UNAVAILABLE`（含 epoch/`visibleRevision`/原因）并发 `unavailable` 事件；旧错误不得覆盖更高 revision 的恢复状态；回退淘汰必须通知；直接重开保留旧提交，正常桌面启动按隐私策略清理 | UI 错误状态、可用性与恢复 |
| revision/epoch 索引生命周期 | 后端按会话的 revision/基础版本元数据跟随摘要生命周期清理，详情 LRU 淘汰不清；前端按会话的已见 revision 只服务存活查询/会话，删除、淘汰、清空及失败恢复时清理，不为墓碑/已删 ID 建条目；`sessionEpoch` 为全局单值 | 长时间运行内存上限与迟到事件 |
| 淘汰失败与容量 | 正常目标 C，故障上限 C+B。整批回滚保护批前证据，优先放弃仅失败的新 ID。隔离失败的存量 ID 受保护。超限后下一批先按原目标恢复，持续失败暂停新 ID 准入，允许存量更新、用户清理和恢复 | 防止摘要、版本和目录归属无界增长 |
| 无行正文归属 | 由后端记录实际创建事实，覆盖失败回退淘汰。严格删除成功才按 DB 行或可信归属清理，未知 ID 不触盘 | 显式删除、保留一条、淘汰、隐私与磁盘 |
| 退出清理 | 关闭准入、完成代理恢复，再有界获取会话生命周期锁。超时跳过清库与目录摘除，留待启动清理 | 取消、退出等待、文件与数据库一致性 |
| 备份/恢复范围 | 保留证据的恢复同时备份 DB 与所引用正文目录或取得一致性快照；DB-only 恢复不宣称正文可恢复；桌面临时会话可明确排除但恢复时须同时清理会话行与正文目录；保留证据场景恢复后实际读取外置正文验收 | 升级回退与证据可读性 |
| 保存点粒度 | 按批内槽位，每个快照一个保存点（含其全部 trace 与完成记录）；同 ID 的 pending/terminal 各自保存点；trace 失败回滚整条会话记录 | 事务实现、同批同 ID 与失败隔离语义 |
| 脚本 trace FK | 生产启用前置：在 v2 迁除 `script_runs.rule_id` 外键，保留会话外键/entries/索引与历史 trace；DB-10 覆盖提交前、提交后两个时序与迁移 | 终态写入可靠性、历史证据完整性 |
| 故障注入 seam | 允许测试构建启用 rusqlite hooks/trace 或写入器 `#[cfg(test)]` 注入点，用于确定性地注入 COMMIT/保存点/IO 错误 | 磁盘满/COMMIT 失败等测试可重复性 |
| 错误分类器归属 | 由 `aiproxy-db` 提供，优先解析 `DbError::QueryFailed.source` 的 SQLite 错误码；未知默认 fatal；桌面/capture CLI 采用不同继续策略，`capture-store` 不承担分类 | 错误映射与测试注入 |
| 正文 spill 失败策略 | 桌面失败项保持内联并记录结构化错误，不产生坏引用、不升级为整批失败；Headless capture 保持快速失败 | 文件引用完整性与磁盘满行为 |
| 批大小/提交节流 | 先保持 50 上限，按锁等待/P95 测量后决定生产批大小或节流 | 写吞吐与查询延迟 |
| 批中途崩溃的持久性窗口 | 接受 `COMMIT` 前崩溃丢失整批（≤50 个快照），不新增后台重试、持久重排队或补偿；只有后续快照再次触发 | 持久性预期、风险说明与 DB-11 |
| 跨进程验收环境 | XPROC-01 至少含独立 OS 读取进程并用 pipe/stdio 等跨进程 IPC 确定性同步；DB-06 用同进程双连接；DB-11 用独立写进程终止后直接重开文件；同进程测试不作跨进程生产证据 | 测试基础设施与证据强度 |
| Schema v2 迁移与回退 | 真实 v0 → v1 → v2 和 v1 → v2 分别演练。无版本保护的旧写者须隔离，有保护的 v1 写者须拒开 v2。回退使用升级前的独立备份 | 旧写者、数据恢复、发布门槛 |
| 生产启用方式 | 默认关闭直至事务/文件/跨进程测试与迁移回退演练通过；一次性切换完整安全路径，不长期保留两套可运行生产写入器 | 发布风险与回滚 |
| 运行时版本文件 GC | 不批准；若基线/磁盘测量不可接受另立设计；Headless 安全回收时机亦另行定义 | 磁盘增长/跨进程读者/Headless 生命周期 |

## 7. 非目标与明确不做

- 不做“完整证据原子性”承诺，不改变捕获预算/覆盖度模型。
- 不做运行时版本文件 GC、跨进程读者 pinned 集合或宽限期协议；不定义 Headless 版本文件的安全回收时机。
- 不重写旧 `<kind>.body`，不迁移历史正文，不改变 Headless 运行目录的独立生命周期。
- 不承诺操作系统崩溃/断电下数据库与正文文件的联合持久性，不默认引入每文件 `fsync`；只承诺进程崩溃、事务回滚与正常版本替换不破坏旧引用与不覆盖旧版本。
- 不承诺批中途崩溃时保留已提交前缀，不引入批级重放日志、后台重试或补偿；崩溃丢失窗口与重试语义见 §3.1。
- 不将 WS 消息纳入会话原子单元，也不改变其独立 collector 写入语义。
- 单条入口与批路径共用写入器、错误分类和正文路径规则，禁止单独吞错。
- 不把桌面可见详情/失败回退或 offline off-committed baseline 当作正式证据，不做静默降级；正式证据只经已提交读取原语。
- 不把同批同 ID 的中间事务内版本或中间终态作为可读证据或完成通知发布；外部只观察最终状态与最终版本。
- 未提交、不可用或版本未对齐时，不展示正式 Protobuf 解码和 Automation trace。禁止把执行结果写入正式详情键。
- 不把未校验证据版本或未携带预期版本的解码结果当作正式 Protobuf 证据展示；能力未协商时不宣称版本绑定保证。
- 不扩大失败回退容量；不可用时必须返回明确错误/事件，不悄悄展示旧数据库详情。
- 不为 revision、正文归属、清空代次或回滚中的隧道建立无界索引或缓冲。不能用有界墓碑或前端最后见到的代次推断本轮清空已提交。
- 不以仅备份 SQLite 的方式承诺恢复外置正文证据，也不为升级备份改变既有会话清理/隐私策略。
- Agent Replay 持久化失败不得返回成功 `newSessionId`，不得自动重发已发出的上游请求；Compose/集合返回的请求结果不得被声称为已持久化保证。
- 不假设历史二进制会拒开 v2。没有完成旧写者隔离、备份及恢复演练前不启用迁移，不长期维护两套可运行的生产写入器。
- 不改变 `completionSequence` 首次完成水印与 MCP `w1/w2` 语义，不引入跨视图全局事件序号。
- 最终保留的失败写入按回退容量明确未提交或不可用状态。准入拒绝及本批新增、仅失败且因容量未保留的 ID 不产生可见记录。整批回滚不得为失败摘要删除批前证据。
- 不把本设计扩展为 M4 案例存储或跨启动会话保留设计。
