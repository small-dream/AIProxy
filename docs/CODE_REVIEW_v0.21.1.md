# AIProxy v0.21.1 静态代码审查报告

**2026-12-26 · v0.21.1 静态审查与开发分支回归记录**

**R01–R08 已在开发分支修复，新增 45 条回归用例全部通过。** 本轮共通过 1,601 条测试，0 条失败。前端类型检查通过。验证范围限于开发版本，未验收发布安装包及 R09–R19。

原始审查在 v0.21.1 中记录 **19 项**，高优先级 **8** 项，中优先级 **10** 项，低优先级 **1** 项。优先处理了脚本校验失败仍改变请求、模拟响应进入真实基线、自动化错误判定和导出不完整等问题。下文保留[原始审查基线](#审查基线)和[发现一览](#发现一览)，便于对照修复前的行为。

## 高优先级修复与回归结果

**验证版本**　修复基于 `Feature/Jake/dev` 的 `768616988fe1991dae094a67d5fbd5eb0c3f5553`。修复前已获取并核对 `origin/Feature/Jake/dev`，本地领先 0、落后 0。下列结果来自在该基线上加入本轮修复和测试后的工作区。表中的测试链接对应随报告提交的代码，原始发现中的源码行号对应原审查提交 `0dc5610a`。

### 逐项验证

| 编号 | 修复内容 | 回归验证与测试入口 | 新增结果 |
| --- | --- | --- | --- |
| R01 | 脚本先校验候选请求并重建派生字段。响应的状态、头和正文也在全部校验成功后才写入。 | [脚本执行链](../crates/proxy-core/src/rules/script.rs#L609)覆盖非法 URL、缺少主机、无效 Base64 和非法响应头。失败记录为 `invalidResult`，后续脚本仍看到先前成功规则的结果。 | 4 通过 |
| R02 | 独立抓包在同一 SQLite 事务保存会话、完成记录、运行归属和 Rewrite / Map 证据。队列精简详情前保留干预标记。 | [CLI 写入与验证](../crates/capture-cli/src/verify.rs#L1529)确认无干预样本退出 0，改写或映射样本即使返回 200 也以 `RULE_INTERVENTION` 退出 1。旧记录缺证据时以 `RULE_EVIDENCE_UNAVAILABLE` 退出 1。另覆盖[队列降级](../crates/proxy-core/src/capture_budget.rs#L1706)、[写入失败](../crates/capture-cli/src/verify.rs#L1610)与[归属冲突回滚](../crates/db/src/capture_runs.rs)。 | 9 通过 |
| R03 | Headless Map Local 创建时拒绝非空 `methods`，避免用户要求仅 GET 却同时映射 POST。 | [输入校验](../crates/mcp-server/src/tools/headless.rs#L340)确认非空列表在文件解析及发布前返回 `INVALID_ARGUMENT`。省略或空数组仍可创建，响应改写仍保留方法筛选。 | 3 通过 |
| R04 | 发布和确认按 `runId` 与单调递增的 `generation` 配对。写确认失败会重试。发布失败后用新序号恢复上次已确认的规则。 | [MCP 发布端](../crates/mcp-server/src/headless_runtime.rs#L594)与 [CLI 接收端](../crates/capture-cli/src/capture.rs#L708)分别覆盖晚到确认、跨运行确认、删除超时、恢复失败和过期。相同数量替换后核对了新映射返回的正文。未确认恢复时列表返回 `HEADLESS_RULE_SYNC_FAILED`。 | 10 通过 |
| R05 | [桌面验证](../apps/desktop/src-tauri/src/automation/verification_evidence.rs)从已提交的会话和工作区读取规则执行明细，检查执行结果。 | [冷热缓存用例](../apps/desktop/src-tauri/src/automation/verification_tests.rs#L86)确认未打开和进行中打开的会话得到同一命中结果。进行中会话、其他工作区、失败或跳过的改写不能提供成功证据。[Map Local 失败后真实响应为 200](../apps/desktop/src-tauri/src/automation/verification_tests.rs#L159)仍判为 `rule_failed`。 | 4 通过 |
| R06 | 每个代理验证请求生成独立 UUID，只检查发送前水位之后完成的会话，并精确匹配内部请求头。取消按 URL 猜测和反复复制全量摘要。 | [交错完成用例](../apps/desktop/src-tauri/src/automation/verification_tests.rs#L191)排除普通请求、错误标头、旧记录和未完成记录。[本地回环代理](../apps/desktop/src-tauri/src/automation/verification_tests.rs#L347)连续发送两次同 URL 请求，确认标记不同、会话 ID 一一对应，合成上游收到改写头且未收到内部标记。 | 2 通过 |
| R07 | 单条、按域名和对话框导出只复用与终态一致、未失效且未刷新中的详情。保留导入与临时会话的本地来源。 | [切换选择后按域名导出](../apps/desktop/src/features/sessions/use-session-import-export.test.tsx#L251)核对 HAR 状态、响应头和正文。补取失败时不保存残缺文件。另覆盖[迟到的正文补丁](../apps/desktop/src/features/sessions/session-detail-content.test.ts#L63)和[对话框导出](../apps/desktop/src/features/sessions/components/SessionExportDialog.test.tsx#L235)。 | 9 通过 |
| R08 | [三种模式共用断言逻辑](../apps/desktop/src-tauri/src/automation/verification_assertions.rs)，按需读取并解析一次正文。区分字段存在、已确认缺失和证据不可用。仅 Header 名忽略大小写。 | [离线与外部会话](../apps/desktop/src-tauri/src/automation/verification_tests.rs#L246)覆盖字段缺失、JSON null、非法 JSON、不可读、丢失和截断的正文。[参数用例](../apps/desktop/src-tauri/src/automation/verification_tests.rs#L323)区分 `orderId` 与 `orderid`。无效路径被拒绝，只有已确认缺失才通过 `notExists`。 | 4 通过 |

### 最终执行结果

下表按最终成功运行统计，包含新增的 36 条 Rust 和 9 条前端用例。重跑不重复计数。

| 验证范围 | 通过 | 失败 | 说明 |
| --- | ---: | ---: | --- |
| 独立抓包、共享存储、DB、MCP、代理核心 | 983 | 0 | 分别通过 24、4、189、157、609 条。DB 原有的 [SQLite 变量上限大样本测试](../crates/db/src/sessions.rs#L1209)标记为 `#[ignore]`，未执行 |
| 桌面 Rust 自动化 | 65 | 0 | 限定 `automation`，另有 435 条不属于此筛选范围 |
| 前端会话与帮助导航 | 553 | 0 | 47 个测试文件全部通过 |
| **合计** | **1,601** | **0** | 另执行前端 TypeScript 类型检查，退出码为 0 |

实际从仓库根目录执行了以下命令。

```sh
cargo test -p aiproxy-proxy-core -p aiproxy-capture -p aiproxy-capture-store -p aiproxy-db -p aiproxy-mcp --lib --bins
cargo test -p aiproxy-desktop --bin AIProxy automation
pnpm --filter @aiproxy/desktop test src/features/sessions src/features/docs/docs-navigation.test.ts
pnpm --filter @aiproxy/desktop typecheck
```

**重跑记录**　首轮编译发现事务内残留旧连接变量，已改用当前事务。沙箱拒绝本地监听，桌面 2 条、MCP 3 条测试因此失败，获准使用回环端口后原命令通过。新增代理用例最初使用了不接受端口 0 的入口，改用支持动态端口的 `start_loopback_proxy_server` 后通过。未放宽断言或新增忽略项。

**验证边界**　回归使用合成请求、临时数据库、本地测试文件和回环服务。未使用真实业务抓包，未修改系统代理、DNS 或证书信任设置。R04 分别验证了两端的发布、读取及确认逻辑，未启动独立 MCP 与 CLI 双进程做端到端故障注入。R07 通过组件和 Hook 验证导出内容，未启动桌面应用手动操作。未验证发布安装包、跨平台行为或性能提升幅度。

**使用影响**　需要按 HTTP 方法限制的映射不能直接去掉 `methods`，否则同 URL 的其他方法也适用。旧抓包若没有可判定的干预证据，需要在关闭相关规则后重新抓取。规则同步恢复未确认时可重试查询列表或停止本次运行。详见 [API 规范](API_SPEC.md#L3345) 与 [Agent 使用指南](../apps/desktop/user-guides/zh-CN/agent-access.md)。

## 审查基线

| 项目 | 核对结果 |
| --- | --- |
| 仓库 | `small-dream/AIProxy`，无 Git 子模块 |
| 版本 | `master`、`origin/master`、`v0.21.1` 对应 `0dc5610a2c70633d80a757b61899cf6ada41e29b` |
| 同步 | 审查前已执行 `git fetch --no-recurse-submodules`，本地领先 0、落后 0，暂存、未暂存和未跟踪文件均为空 |
| 范围 | 以当前版本为基线做重点抽查，未指定 PR 或比较基线。结论不推断由哪个版本引入，也不代表已核对发布二进制 |
| 方法 | 对照 PRD、架构、API、中文用户指南及相关测试，沿数据生产、落库、读取和消费流程追踪。源码使用仓库相对链接，行号以审查提交为准 |
| 证据限度 | 原始审查阶段仅静态核对，未编译或运行测试。下文各项的“建议验证”保留原计划，修复后的实际覆盖见[逐项验证](#逐项验证)。事务数、数据大小和复杂度来自源码推导，实际耗时、内存和发生频率未知 |

## 发现一览

| 编号 | 优先级 | 关注点 | 发现 |
| --- | --- | --- | --- |
| R01 | 高 | 代理行为 | 非法脚本结果仍可能改变上游的 HTTP 方法 |
| R02 | 高 | 验证可信度 | 独立抓包可把模拟流量判为真实基线 |
| R03 | 高 | 规则范围 | Headless Map Local 忽略 HTTP 方法限制 |
| R04 | 高 | 跨进程一致性 | 规则发布超时后，旧确认可让下一次发布误报成功 |
| R05 | 高 | 证据读取 | 桌面自动化验证会漏掉已执行的规则，也可能把执行失败判为成功 |
| R06 | 高 | 并发与性能 | 代理验证可能把另一条同 URL 请求当作证据 |
| R07 | 高 | 导出完整性 | 请求完成前切走，按域名导出的 HAR 可能缺响应 |
| R08 | 高 | 断言语义 | 读不到 JSON 或查错参数时，缺失断言仍可能通过 |
| R09 | 中 | 上传与流式处理 | 纯 Map Remote 也会拒绝超过 20 MiB 的上传 |
| R10 | 中 | 前端状态 | 会话 ID 不变时，Insights 可能停在进行中统计 |
| R11 | 中 | 错误处理 | 详情查询对持续性错误没有重试上限 |
| R12 | 中 | 数据库写入 | 桌面满批 50 条更新需 250 个事务，完成记录和规则记录分开提交 |
| R13 | 中 | 内存与存储 | 压缩正文按传输大小决定是否落盘，解压后可能远超内联门槛 |
| R14 | 中 | 代理性能 | Map Local 在请求任务里同步读完整文件，再扫描和复制 |
| R15 | 中 | 前端性能 | 加密隧道的批量事件仍逐条重建会话列表 |
| R16 | 中 | 独立抓包性能 | 规则未变化也反复解析全文，已过期 ID 仍被占用 |
| R17 | 中 | 查询性能 | 规则列表在共享数据库锁内逐条重复查询 |
| R18 | 中 | 规则匹配性能 | Map 正则在请求路径重复编译 |
| R19 | 低 | 诊断准确性 | 同一会话的第 11 条规则记录会排到第 3 条之前 |

## 已确认问题

以下各项记录原审查提交中的行为和触发条件。R01–R08 的修复情况见[逐项验证](#逐项验证)。具体用户环境是否已出现这些后果仍需实测。

### R01　高 · 非法脚本结果仍可能改变上游的 HTTP 方法

例如，脚本把 GET 改为 POST，再把 URL 设为相对路径 `/missing-origin`。实现先改真实请求的 `method`，随后解析 URL 失败，调用方只把执行记录标为 `invalidResult`。HTTP/1.1 和 HTTP/2 转发仍读取已修改的方法，原地址可能收到 POST。响应端也先改状态码和头，再校验正文。仅提供非法 Base64 时，正文校验失败也会留下前面的改动。这违背了脚本指南对错误处理的承诺。

**建议修复**　先解析并校验本条规则产生的候选结果，再提交到运行时。请求派生字段也要在提交前重建成功。保留先前已成功规则的修改。

**建议验证**　让本地回显服务接收上述请求，核对方法仍为 GET、地址及头不变。响应脚本改状态码后调用 `setBase64` 写入非法值，后续 hook 和客户端应看到本条执行前的状态、头和正文，执行记录应为 `invalidResult`。

**源码与依据**　[rules/script.rs:207–244](../crates/proxy-core/src/rules/script.rs#L207-L244) · [rules/script.rs:252–266](../crates/proxy-core/src/rules/script.rs#L252-L266) · [rules/script.rs:439–449](../crates/proxy-core/src/rules/script.rs#L439-L449) · [rules/script.rs:500–509](../crates/proxy-core/src/rules/script.rs#L500-L509) · [rule-engine/js_bridge.rs:123–126](../crates/rule-engine/src/js_bridge.rs#L123-L126) · [proxy-core/upstream.rs:462](../crates/proxy-core/src/upstream.rs#L462) · [proxy-core/upstream.rs:940](../crates/proxy-core/src/upstream.rs#L940) · [zh-CN/script-rules.md:337–345](../apps/desktop/user-guides/zh-CN/script-rules.md#L337-L345)

### R02　高 · 独立抓包可把模拟流量判为真实基线

代理已产生 Rewrite 和 Map 执行记录。CLI 的 `persist_session` 只保存正文、摘要、详情和运行关联。`verify` 仅检查 `rewrite_runs` 和 `map_runs`，查不到记录就继续断言。若真实服务返回 500，而 Map Local 返回 200，已正常停止的运行中只有该请求、确认案例只断言 200 时，验证可返回 passed 和退出码 0。CI 由此可能接受本应排除的样本。

**建议修复**　把规则执行记录或明确的干预标记纳入共享写入逻辑，与终态及运行关联一致提交。旧运行缺少必要证据时单独标记为无法判定，避免按空记录推定无干预。

**建议验证**　分别用真实 200、改写正文、Map Local 的合成会话走完整的抓包、停止和 `verify`。即使断言符合模拟结果，后两者也应返回 `RULE_INTERVENTION`、退出码 1。再覆盖记录写入失败。

**源码与依据**　[proxy-core/http_proxy.rs:211–236](../crates/proxy-core/src/http_proxy.rs#L211-L236) · [capture-cli/capture.rs:274–287](../crates/capture-cli/src/capture.rs#L274-L287) · [capture-cli/capture.rs:458–470](../crates/capture-cli/src/capture.rs#L458-L470) · [capture-store/lib.rs:176–206](../crates/capture-store/src/lib.rs#L176-L206) · [capture-cli/verify.rs:532–552](../crates/capture-cli/src/verify.rs#L532-L552) · [capture-cli/verify.rs:850–872](../crates/capture-cli/src/verify.rs#L850-L872) · [capture-cli/verify.rs:1162–1187](../crates/capture-cli/src/verify.rs#L1162-L1187) · [docs/API_SPEC.md:3345](API_SPEC.md#L3345)

### R03　高 · Headless Map Local 忽略 HTTP 方法限制

`headless_create_rule` 接收并校验 `methods`。Map Local 分支不保存该值，直接完成创建。`MapRule` 也没有方法字段，匹配器只看启用状态、工作区、主机约束和 URL。配置仅 GET 的映射后，同 URL 的普通小型 POST 也会命中本地文件，返回模拟响应，上游收不到该 POST。

**建议修复**　最小修复是在 Map Local 尚不支持方法过滤时拒绝非空 `methods`。若要支持，则从输入、发布、匹配到请求体策略统一保留限制。

**建议验证**　同一路径依次发 GET、POST。支持筛选时仅 GET 返回文件，POST 应到达合成上游。不支持时创建操作应直接失败，且无生效规则。

**源码与依据**　[tools/headless.rs:189–198](../crates/mcp-server/src/tools/headless.rs#L189-L198) · [tools/headless.rs:239–265](../crates/mcp-server/src/tools/headless.rs#L239-L265) · [rules/types.rs:67–84](../crates/proxy-core/src/rules/types.rs#L67-L84) · [rules/mod.rs:175–197](../crates/proxy-core/src/rules/mod.rs#L175-L197) · [rules/map.rs:288–297](../crates/proxy-core/src/rules/map.rs#L288-L297) · [proxy-core/http_proxy.rs:1082–1086](../crates/proxy-core/src/http_proxy.rs#L1082-L1086)

### R04　高 · 规则发布超时后，旧确认可让下一次发布误报成功

MCP 先替换规则文件，再等待最多 3 秒。超时后只回退内存规则和 generation。CLI 先启用规则，再尝试写确认，且按 `(generation, count)` 跳过重复处理。若规则 A 已生效但确认晚到，MCP 报超时，接着发布同数量的 B 会复用版本。旧确认能使 B 返回成功，CLI 却可能继续执行 A。删除规则也使用相同回退逻辑。

**建议修复**　发布标识按 runId 隔离，每次尝试分配不可复用的序号。确认应指向同一份快照，确认写失败要重试。超时后先核对实际生效版本，必要时用新版本发布补偿快照。

**建议验证**　人为延后 A 的确认直至超时，再提交同数量、内容不同的 B。B 只能在子进程确认 B 后成功，列表、实际响应和确认版本须一致。另测删除超时。

**源码与依据**　[mcp-server/headless_runtime.rs:195–208](../crates/mcp-server/src/headless_runtime.rs#L195-L208) · [mcp-server/headless_runtime.rs:230–238](../crates/mcp-server/src/headless_runtime.rs#L230-L238) · [mcp-server/headless_runtime.rs:341–370](../crates/mcp-server/src/headless_runtime.rs#L341-L370) · [capture-cli/capture.rs:546–570](../crates/capture-cli/src/capture.rs#L546-L570) · [mcp-server/headless_runtime.rs:316–321](../crates/mcp-server/src/headless_runtime.rs#L316-L321)

### R05　高 · 桌面自动化验证会漏掉已执行的规则，也可能把执行失败判为成功

桌面把规则记录写在独立表里。未打开过的会话完成时不会自动进入详情缓存。首次从 SQLite 重建详情时四种 trace 都被设为空。`verify_automation_change` 的 `external` 与 `proxy` 模式直接读取详情里的数组，已成功执行的目标规则因此可被判为 `not_matched`。如果进行中就打开了详情，终态会用完整对象刷新缓存，此时相同规则又可能通过。另一方面，通用匹配逻辑只要命中目标 ID 就返回 passed，未像 offline 一样排除执行失败。例如已缓存的 Map Local 失败后回退到真实 200，单独断言 200 仍可能通过。

**建议修复**　为验证提供统一的终态证据读取入口，按会话和工作区读取已提交的执行记录并校验 outcome。区分未命中、执行失败、缺失证据。已有 `wait_for_session_patch` 的专用读取逻辑可复用，普通详情仍可延迟加载。

**建议验证**　相同成功改写分别在从未打开、进行中打开、缓存淘汰后三种状态下验证，均应得到相同命中结论。让 Map Local 目标不可用且本地上游返回 200，应记录规则失败。

**源码与依据**　[bootstrap/cache.rs:284–297](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L284-L297) · [bootstrap/mod.rs:577–593](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L577-L593) · [bootstrap/converters.rs:417–422](../apps/desktop/src-tauri/src/bootstrap/converters.rs#L417-L422) · [src/automation.rs:2992–2999](../apps/desktop/src-tauri/src/automation.rs#L2992-L2999) · [src/automation.rs:3043–3062](../apps/desktop/src-tauri/src/automation.rs#L3043-L3062) · [src/automation.rs:3304–3332](../apps/desktop/src-tauri/src/automation.rs#L3304-L3332) · [src/automation.rs:5293–5325](../apps/desktop/src-tauri/src/automation.rs#L5293-L5325) · [src/automation.rs:2899–2909](../apps/desktop/src-tauri/src/automation.rs#L2899-L2909) · [session_json_rewrite/verification.rs:185–209](../apps/desktop/src-tauri/src/automation/session_json_rewrite/verification.rs#L185-L209) · [rules/map.rs:324–345](../crates/proxy-core/src/rules/map.rs#L324-L345)

### R06　高 · 代理验证可能把另一条同 URL 请求当作证据

每个验证请求使用相同的标头值 `1`。关联函数只排除发送前已有的 ID，再取方法和 URL 匹配的第一条详情，既不核对标记也不等待终态。若普通客户端在同一窗口先发起相同请求，结果可能把验证请求的响应与客户端的会话 ID、请求头和规则记录拼在一起。无匹配时还会每隔 100 ms 在锁内克隆全部摘要，等待窗口为 5 秒。

**建议修复**　沿用 `agent_send` 的逐请求唯一标记和终态校验，按完成事件或增量序号定位。保留标记不向真实上游透传的约束。关联超时返回证据不足，读取错误明确报告。

**建议验证**　让同 URL 的两条 GET 在验证窗口内交错完成，设置不同测试头，另让一条保持 pending。证据 ID 必须唯一指向本次验证且已完成，丢失标记时不借用其他请求。

**源码与依据**　[src/automation.rs:3238–3254](../apps/desktop/src-tauri/src/automation.rs#L3238-L3254) · [src/automation.rs:3285–3309](../apps/desktop/src-tauri/src/automation.rs#L3285-L3309) · [src/automation.rs:3371–3385](../apps/desktop/src-tauri/src/automation.rs#L3371-L3385) · [src/automation.rs:3443–3467](../apps/desktop/src-tauri/src/automation.rs#L3443-L3467) · [bootstrap/cache.rs:127–135](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L127-L135) · [src/agent_send.rs:330](../apps/desktop/src-tauri/src/agent_send.rs#L330) · [src/agent_send.rs:571–573](../apps/desktop/src-tauri/src/agent_send.rs#L571-L573) · [src/automation.rs:40](../apps/desktop/src-tauri/src/automation.rs#L40)

### R07　高 · 请求完成前切走，按域名导出的 HAR 可能缺响应

打开慢请求 A，在其完成前切到 B。A 的进行中详情不含响应头和正文。完成事件只替换缓存里的摘要，再使详情查询失效。没有观察者时 TanStack Query 默认不立即重取。此时不重新打开 A 就按域名导出，导出器直接使用缓存详情，缺少 Body 引用又不会触发延迟读取。结果可出现 200、空响应头和空正文，且没有缺失标记。原始抓包仍可能完整保存在数据库中。

**建议修复**　导出时仅复用与终态一致、未失效的捕获详情。对失效或仍在刷新的详情重新读取或等待终态。保留导入会话和没有后端记录的 Compose 临时详情。

**建议验证**　用带特征响应头和非空正文的慢请求执行上述步骤，不重新选择 A，核对 HAR 的状态码、头和正文均与终态一致。现有事件测试只核对失效状态和状态码。

**源码与依据**　[proxy-core/http_io.rs:455–493](../crates/proxy-core/src/http_io.rs#L455-L493) · [sessions/use-session-events.ts:189–201](../apps/desktop/src/features/sessions/use-session-events.ts#L189-L201) · [sessions/use-session-import-export.ts:102–108](../apps/desktop/src/features/sessions/use-session-import-export.ts#L102-L108) · [sessions/use-session-import-export.ts:240–248](../apps/desktop/src/features/sessions/use-session-import-export.ts#L240-L248) · [sessions/session-export.helpers.ts:582–595](../apps/desktop/src/features/sessions/session-export.helpers.ts#L582-L595) · [sessions/session-export.helpers.ts:637–640](../apps/desktop/src/features/sessions/session-export.helpers.ts#L637-L640) · [sessions/session-export.helpers.ts:335–341](../apps/desktop/src/features/sessions/session-export.helpers.ts#L335-L341) · [sessions/use-session-events.test.tsx:292–307](../apps/desktop/src/features/sessions/use-session-events.test.tsx#L292-L307)

### R08　高 · 读不到 JSON 或查错参数时，缺失断言仍可能通过

通用验证把正文读取失败转成空字节，JSON 解析失败和字段不存在又都变成 `Missing`。`notExists` 遇到 Missing 即通过。另有一条独立的误判路径，三个模式均按原名存储 Query 参数，取值却把所有 path 转成小写。比如请求含 `orderId=7`，断言 `orderId` 不存在可能通过，若同时有 `orderid` 还可能读取另一个值。目标规则命中且只有这些断言时，整次验证也可能误报通过。

**建议修复**　区分值存在、已证实缺失、证据不可用。只有成功读取并解析后才能判断字段不存在。仅 Header 名统一小写，Query 参数保留原名。每个响应按需读取和解析一次，避免多条断言反复复制和解析全文。

**建议验证**　用已命中请求规则的离线样本分别传入缺字段的合法 JSON、无效 JSON 和同名大小写不同的 Query 参数。只有能证明缺失的情况允许 `notExists` 通过。另覆盖外部会话的正文读取失败。

**源码与依据**　[src/automation.rs:4056–4063](../apps/desktop/src-tauri/src/automation.rs#L4056-L4063) · [src/automation.rs:5364–5378](../apps/desktop/src-tauri/src/automation.rs#L5364-L5378) · [src/automation.rs:5421–5440](../apps/desktop/src-tauri/src/automation.rs#L5421-L5440) · [src/automation.rs:5456–5506](../apps/desktop/src-tauri/src/automation.rs#L5456-L5506) · [src/automation.rs:3668–3694](../apps/desktop/src-tauri/src/automation.rs#L3668-L3694) · [docs/API_SPEC.md:3812–3816](API_SPEC.md#L3812-L3816) · [src/automation.rs:4274–4315](../apps/desktop/src-tauri/src/automation.rs#L4274-L4315)

### R09　中 · 纯 Map Remote 也会拒绝超过 20 MiB 的上传

请求体策略探测使用任意 Map 命中结果，一律标成 Map Local 并要求完整缓冲。只配置远端 URL 映射、无其他依赖完整正文的规则时，超过上限的上传也会收到 413，提示还会指向本地映射。远端映射本身只变更 URL 和派生信息。

**建议修复**　先确定映射目标，再检查目标上的脚本等是否需要完整正文。流式路径当前跳过整个请求规则阶段，不能只放宽判断，否则会漏执行映射。

**建议验证**　向本地合成目标上传 21 MiB。仅 Map Remote 时应由目标完整收到，原地址无请求，抓包保留 20 MiB 并标记截断。对照需要完整正文的规则仍按约定返回 413。

**源码与依据**　[rules/mod.rs:219–226](../crates/proxy-core/src/rules/mod.rs#L219-L226) · [proxy-core/request_stream.rs:115–123](../crates/proxy-core/src/request_stream.rs#L115-L123) · [rules/map.rs:3–60](../crates/proxy-core/src/rules/map.rs#L3-L60) · [proxy-core/http_proxy.rs:396–414](../crates/proxy-core/src/http_proxy.rs#L396-L414) · [proxy-core/http_proxy.rs:521–549](../crates/proxy-core/src/http_proxy.rs#L521-L549) · [proxy-core/http_proxy.rs:2145–2156](../crates/proxy-core/src/http_proxy.rs#L2145-L2156) · [zh-CN/streaming-and-workspace-scope.md:66–73](../apps/desktop/user-guides/zh-CN/streaming-and-workspace-scope.md#L66-L73)

### R10　中 · 会话 ID 不变时，Insights 可能停在进行中统计

Insights 使用会话 ID 列表和筛选条件作为查询键。后端概览包含进行中的记录。某请求持续超过 5 秒，在返回前后端已返回非空统计，之后同一 ID 以 500 完成，且无其他增删。旧查询仍满足当前条件，优先于按新摘要计算的结果，错误数、耗时和字节数可能一直不更新，直到下一次重查。

**建议修复**　为统计所依赖的摘要字段维护变更版本。版本落后时先显示实时聚合，流量稳定后再合并刷新后端统计，同时丢弃旧版本迟到的结果。

**建议验证**　只保留一条慢请求，等第一次统计显示后返回 500。无需新增请求、切页或改筛选，错误计数应变为 1，耗时与大小应反映终态。再模拟旧查询最后才返回。

**源码与依据**　[insights/use-insights-data.tsx:214–256](../apps/desktop/src/features/insights/use-insights-data.tsx#L214-L256) · [insights/use-insights-data.tsx:276–284](../apps/desktop/src/features/insights/use-insights-data.tsx#L276-L284) · [sessions/use-session-events.ts:157–162](../apps/desktop/src/features/sessions/use-session-events.ts#L157-L162) · [db/insights.rs:340–365](../crates/db/src/insights.rs#L340-L365)

### R11　中 · 详情查询对持续性错误没有重试上限

`useSessionDetail` 覆盖全局的 `retry: 1`，忽略失败次数，除 `SESSION_NOT_FOUND` 外一直允许重试。详情解码错误、数据库错误或 IPC 返回结构异常持续存在时，页面保持活跃且在线就会反复请求，初次加载无法稳定进入最终失败状态。

**建议修复**　仅对短暂故障做有限次重试。无记录、解码不兼容等确定性错误直接返回，界面保留手动重试入口。

**建议验证**　模拟无记录、持续内部错误和一次临时错误。分别检查调用次数、终态错误展示、恢复后的详情。用模拟时钟推进多轮退避，确认不会继续发请求。

**源码与依据**　[sessions/use-session-detail.ts:9–15](../apps/desktop/src/features/sessions/use-session-detail.ts#L9-L15) · [providers/AppProviders.tsx:99–107](../apps/desktop/src/app/providers/AppProviders.tsx#L99-L107) · [commands/sessions.ts:126–150](../apps/desktop/src/services/commands/sessions.ts#L126-L150) · [bootstrap/repository.rs:646–657](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L646-L657)

### R12　中 · 桌面满批 50 条更新需 250 个事务，完成记录和规则记录分开提交

批量写入只复用了数据库锁。每条详情独立提交一次，再分别启动 Script、Rewrite、Map 和 Throttle 四个事务。即使没有命中规则，四个函数也先执行清理。满批全部成功时为 50 × 5 = 250 次事务提交，另有逐条表结构探测。事务次数不等于磁盘刷写次数。完成序号随会话先提交，独立连接可能先看到完成、后看到规则记录，后续记录写入失败只记日志。架构文档描述的单事务批处理与现状有差异。

**建议修复**　由 DB 层提供可在已有事务中执行的写入函数。按批提交，用每条记录的保存点隔离失败，把所需规则记录与完成状态一起提交。仅提交成功后发布事件。迁移后的连接可复用表能力信息，保留旧库兼容分支。

**建议验证**　对 1 条、50 条和 pending 与终态同批的合成数据统计事务数及锁等待。让中间一条 trace 写入失败，核对其他记录可提交，失败记录不会被当成证据完整的终态。

**源码与依据**　[bootstrap/mod.rs:56](../apps/desktop/src-tauri/src/bootstrap/mod.rs#L56) · [bootstrap/repository.rs:1031–1057](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L1031-L1057) · [bootstrap/repository.rs:1091–1126](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L1091-L1126) · [bootstrap/repository.rs:1434–1463](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L1434-L1463) · [db/sessions.rs:96–98](../crates/db/src/sessions.rs#L96-L98) · [db/sessions.rs:177–181](../crates/db/src/sessions.rs#L177-L181) · [db/sessions.rs:289–290](../crates/db/src/sessions.rs#L289-L290) · [db/rules.rs:295–309](../crates/db/src/rules.rs#L295-L309) · [db/rules.rs:699–713](../crates/db/src/rules.rs#L699-L713) · [db/rules.rs:1169–1189](../crates/db/src/rules.rs#L1169-L1189) · [db/rules.rs:1343–1363](../crates/db/src/rules.rs#L1343-L1363) · [db/session_completion.rs:172–187](../crates/db/src/session_completion.rs#L172-L187) · [docs/ARCHITECTURE.md:355–359](ARCHITECTURE.md#L355-L359) · [commands/proxy.rs:511–517](../apps/desktop/src-tauri/src/commands/proxy.rs#L511-L517)

**R12 跟踪（2027-01-02）**　[WP-05B 设计与 69 项测试矩阵](WP-05B_CONSISTENT_COMMIT_DESIGN.md)已冻结。由 `aiproxy-db` 编排批量事务，完成通知只对应已提交且最终保留的终态，桌面仍可展示未提交的失败回退。生产实现尚未批准，R12 仍未修复、未验收。

### R13　中 · 压缩正文按传输大小决定是否落盘，解压后可能远超内联门槛

`ProxyBodyReference` 保存解码后的数据和传输大小。外置文件的 256 KiB 门槛、桌面首次详情 64 KiB 门槛都检查传输大小。假设 4 MiB 可渲染 ASCII 经 gzip 后小于 64 KiB，SQLite 会内联约 4 MiB 文本和 5.33 MiB Base64，合计约 9.33 MiB，尚未计 JSON 转义与元数据。桌面轻量详情还可能直接返回大段文本和 Raw。CLI 与桌面共用该落盘判断。

**建议修复**　保留传输长度供统计使用，按实际驻留字节数决定文件外置和详情延迟加载。保留已有旧数据回读能力，避免可还原的文本在新写入中重复存两份。

**建议验证**　构造解码前后分别跨过 64 KiB 和 256 KiB 的文本、二进制样本，补等于边界的情况。检查存储形式、首次 IPC 大小、延迟回读字节和传输统计。

**源码与依据**　[proxy-core/http_io.rs:641–654](../crates/proxy-core/src/http_io.rs#L641-L654) · [proxy-core/types.rs:382–398](../crates/proxy-core/src/types.rs#L382-L398) · [proxy-core/types.rs:482–492](../crates/proxy-core/src/types.rs#L482-L492) · [capture-store/lib.rs:44–60](../crates/capture-store/src/lib.rs#L44-L60) · [capture-store/lib.rs:223–245](../crates/capture-store/src/lib.rs#L223-L245) · [db/body_store.rs:632](../crates/db/src/body_store.rs#L632) · [commands/common.rs:33](../apps/desktop/src-tauri/src/commands/common.rs#L33) · [commands/sessions.rs:1265–1284](../apps/desktop/src-tauri/src/commands/sessions.rs#L1265-L1284) · [commands/sessions.rs:1410–1421](../apps/desktop/src-tauri/src/commands/sessions.rs#L1410-L1421) · [proxy-core/upstream.rs:1443–1448](../crates/proxy-core/src/upstream.rs#L1443-L1448)

### R14　中 · Map Local 在请求任务里同步读完整文件，再扫描和复制

命中本地文件时，同步解析路径并用 `fs::read` 读取全部内容，直接标记为未截断。缓冲响应路径在改写前后各扫描一次正文来判断有无变化，构造抓包详情时还会复制未编码字节。并发大文件映射时，文件读、扫描和复制发生在抓包队列预算介入之前，小请求也可能受影响。

**建议修复**　隔离阻塞文件操作，限制并发。大文件沿用流式下发与有界前缀捕获，明确依赖完整正文的规则如何处理。无正文变更可能时跳过重复扫描。

**建议验证**　用 64 MiB 合成文件并发映射，核对下行长度和内容完整、抓包截断标记正确，同时测量进程峰值内存和并行小请求的 P95 延迟。

**源码与依据**　[proxy-core/http_proxy.rs:608–615](../crates/proxy-core/src/http_proxy.rs#L608-L615) · [rules/mod.rs:501–502](../crates/proxy-core/src/rules/mod.rs#L501-L502) · [rules/map.rs:191–216](../crates/proxy-core/src/rules/map.rs#L191-L216) · [rules/map.rs:239–259](../crates/proxy-core/src/rules/map.rs#L239-L259) · [proxy-core/http_proxy.rs:1082–1086](../crates/proxy-core/src/http_proxy.rs#L1082-L1086) · [proxy-core/http_proxy.rs:1216](../crates/proxy-core/src/http_proxy.rs#L1216) · [proxy-core/http_proxy.rs:1276–1289](../crates/proxy-core/src/http_proxy.rs#L1276-L1289) · [proxy-core/http_proxy.rs:2734–2741](../crates/proxy-core/src/http_proxy.rs#L2734-L2741) · [proxy-core/http_io.rs:641–654](../crates/proxy-core/src/http_io.rs#L641-L654)

### R15　中 · 加密隧道的批量事件仍逐条重建会话列表

100 ms 窗口只缓存事件，刷新时逐条写 Zustand。每次都重建已移除 ID 集合、复制隧道表，并因隧道引用变化重新生成普通会话摘要数组。设有效事件数为 B、当前普通会话数为 N、隧道数为 T、移除记录数为 D，主要遍历和复制工作量为 O(B × (N + T + D))。即便 React 合并渲染，这些计算仍会执行。

**建议修复**　增加批量更新入口，同一批只复制一次映射，按连接 ID 顺序合并，保留终态与字节数单调规则。让普通会话与隧道的派生缓存分别失效。

**建议验证**　接近 15,000 条普通会话与 5,000 条隧道时，批量输入重复进度、终态和迟到更新。检查一次批量发布、普通摘要数组引用不变、终态不倒退。

**源码与依据**　[sessions/use-session-events.ts:205–214](../apps/desktop/src/features/sessions/use-session-events.ts#L205-L214) · [sessions/use-session-events.ts:422–427](../apps/desktop/src/features/sessions/use-session-events.ts#L422-L427) · [sessions/session-container.store.ts:67–91](../apps/desktop/src/features/sessions/session-container.store.ts#L67-L91) · [sessions/session-container.store.ts:298–305](../apps/desktop/src/features/sessions/session-container.store.ts#L298-L305) · [sessions/session-containers.helpers.ts:428–454](../apps/desktop/src/features/sessions/session-containers.helpers.ts#L428-L454) · [bootstrap/cache.rs:10](../apps/desktop/src-tauri/src/bootstrap/cache.rs#L10) · [bootstrap/encrypted_tunnels.rs:18](../apps/desktop/src-tauri/src/bootstrap/encrypted_tunnels.rs#L18) · [docs/ARCHITECTURE.md:625–630](ARCHITECTURE.md#L625-L630) · [sessions/use-session-events.ts:38](../apps/desktop/src/features/sessions/use-session-events.ts#L38)

### R16　中 · 规则未变化也反复解析全文，已过期 ID 仍被占用

CLI 每轮等待 100 ms，再在 Tokio 任务内同步读取并反序列化完整文件，遍历规则之后才判断是否重复。单条替换正文可达 256 KiB。MCP 列表隐藏过期规则，但创建时仍在原数组中查重，发布也会写出整个数组。长时间运行中，已过期的正文仍被反复处理，同 ID 重新创建会被拒绝。

**建议修复**　只在有新版本或最近的过期时间到达时重算生效集合，把文件读取和解析移出异步工作线程。创建前、计数和发布时统一清理过期条目，同时保留确认重试机制。

**建议验证**　设置 1 秒 TTL，过期后检查列表、同 ID 重建和实际命中行为。长时间保持大规则集不变，统计全文解析次数，确认不会每轮重复解析。

**源码与依据**　[capture-cli/capture.rs:478–509](../crates/capture-cli/src/capture.rs#L478-L509) · [capture-cli/capture.rs:519–548](../crates/capture-cli/src/capture.rs#L519-L548) · [mcp-server/headless_runtime.rs:195–208](../crates/mcp-server/src/headless_runtime.rs#L195-L208) · [mcp-server/headless_runtime.rs:243–258](../crates/mcp-server/src/headless_runtime.rs#L243-L258) · [mcp-server/headless_runtime.rs:316–329](../crates/mcp-server/src/headless_runtime.rs#L316-L329) · [tools/headless.rs:234–237](../crates/mcp-server/src/tools/headless.rs#L234-L237)

### R17　中 · 规则列表在共享数据库锁内逐条重复查询

桌面 Rewrite 和 Map 列表都先读取最多 10,000 条关联元数据，再为每条带 changeId 的记录单独查询变更和实验。即便多个资源来自同一变更，也会重复查询。若有 100 条均关联变更，单次列表的注释加载就会发起 201 条查询，期间一直持有同一数据库连接锁，抓包写入也需要该锁。

**建议修复**　由 DB 层联合查询所需字段，或对 changeId 去重后分块读取。保留每个变更只展示最新实验的语义。尽早释放数据库锁。

**建议验证**　用 100 条资源分别关联同一变更和不同变更，统计 SQL 次数、锁持有时间，并核对有多个实验、无实验和无变更时返回值一致。

**源码与依据**　[commands/rules.rs:13–58](../apps/desktop/src-tauri/src/commands/rules.rs#L13-L58) · [commands/rules.rs:317–324](../apps/desktop/src-tauri/src/commands/rules.rs#L317-L324) · [commands/rules.rs:547–554](../apps/desktop/src-tauri/src/commands/rules.rs#L547-L554) · [db/automation.rs:155–175](../crates/db/src/automation.rs#L155-L175) · [db/automation.rs:295–305](../crates/db/src/automation.rs#L295-L305) · [db/automation.rs:572–595](../crates/db/src/automation.rs#L572-L595)

### R18　中 · Map 正则在请求路径重复编译

规则编辑器支持 regex。Map 的编译过程只包装原始规则，实际匹配仍调用 `Regex::new`。普通缓冲请求在判定正文策略和实际应用 Map 时都可能扫描相同规则并重新编译。Rewrite 已有按规则快照预编译的实现，可直接参照。

**建议修复**　把已编译匹配器放入 Map 的不可变快照，保存或发布时处理非法表达式。选择最高优先级项时保留同优先级的原顺序，避免克隆和排序所有命中项。

**建议验证**　对固定快照和重复请求统计正则编译次数，编译应随规则变更发生。核对 regex、wildcard、同优先级和非法表达式的匹配结果。

**源码与依据**　[components/MapRulesPanel.tsx:704–705](../apps/desktop/src/features/rules/components/MapRulesPanel.tsx#L704-L705) · [components/MatchTypeSelect.tsx:8](../apps/desktop/src/features/rules/components/MatchTypeSelect.tsx#L8) · [rules/managers.rs:103–108](../crates/proxy-core/src/rules/managers.rs#L103-L108) · [rules/managers.rs:140–155](../crates/proxy-core/src/rules/managers.rs#L140-L155) · [rules/mod.rs:175–198](../crates/proxy-core/src/rules/mod.rs#L175-L198) · [rules/mod.rs:219–226](../crates/proxy-core/src/rules/mod.rs#L219-L226) · [rules/patterns.rs:22–29](../crates/proxy-core/src/rules/patterns.rs#L22-L29) · [rules/map.rs:283–290](../crates/proxy-core/src/rules/map.rs#L283-L290)

### R19　低 · 同一会话的第 11 条规则记录会排到第 3 条之前

Script 和 Rewrite 使用相同的会话结束时间，加未补零的十进制序号生成字符串 ID。查询按时间和字符串 ID 排序，出现 11 条记录后，后缀顺序变成 `0, 1, 10, 2, …`。桌面自动化面板和 MCP 都沿用该顺序，排查多个改写的覆盖关系时容易误判。实际执行顺序未因此改变。

**建议修复**　像 Map 和 Throttle 一样持久化数值顺序，兼容读取旧记录。组装结果时可一起按 runId 预分组明细，避免每条规则重新扫描所有明细。

**建议验证**　让 12 条规则依次修改同一合成字段，核对运行时、从库读取、界面和 MCP 的顺序均为 0 至 11，并检查每条明细仍属于正确规则。

**源码与依据**　[bootstrap/repository.rs:747–756](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L747-L756) · [bootstrap/repository.rs:813–827](../apps/desktop/src-tauri/src/bootstrap/repository.rs#L813-L827) · [db/rules.rs:1235–1243](../crates/db/src/rules.rs#L1235-L1243) · [db/rules.rs:1411–1419](../crates/db/src/rules.rs#L1411-L1419) · [commands/rules.rs:110–139](../apps/desktop/src-tauri/src/commands/rules.rs#L110-L139) · [components/SessionInspectorAutomationPane.tsx:623–659](../apps/desktop/src/features/sessions/components/SessionInspectorAutomationPane.tsx#L623-L659) · [tools/sessions.rs:1031–1053](../crates/mcp-server/src/tools/sessions.rs#L1031-L1053)

## 架构与代码质量建议

下列建议对应上面的具体问题，不重复计入发现数。优先在既有模块内收拢职责。

| 建议顺序 | 落点 | 需要守住的约束 |
| --- | --- | --- |
| 1 · 规则生效边界 | `proxy-core` 的 Script 与 Map、MCP 与 CLI 之间的规则发布 | 输入限制从创建到执行都有效。校验失败不改变当前请求，确认必须对应实际生效快照。对应 R01、R03、R04、R09、R16、R18 |
| 2 · 证据写入与读取 | `capture-store` 共享行转换，`db` 负责事务，桌面和 CLI 调用同一套写入语义 | 完成序号、详情和验证所需的执行记录保持一致。验证单独读取完整证据，列表和 Inspector 继续按需加载。对应 R02、R05、R12、R19 |
| 3 · 自动化验证 | 将 `automation.rs` 中会话关联、观察值提取、断言求值与结果持久化分开 | 三个模式共享字段语义和错误分类。让“没有读到”和“确认不存在”可区分。关联逻辑可参考 `agent_send`，执行结果判断可参考 `wait_for_session_patch`。对应 R05、R06、R08 |
| 4 · 桌面数据新鲜度 | 会话事件、TanStack Query 和 Zustand 各自维护明确的更新边界 | 区分进行中摘要、已提交终态和可用详情。导出只消费与终态一致的详情，统计对同 ID 的变化敏感，隧道批次独立发布。对应 R07、R10、R11、R15 |

### 性能修复如何排序

1. **先看抓包写入。** R12 和 R13 在同一路径叠加。批量写入获取全局数据库锁后才转换详情，大型内联 JSON 会延长持锁期间的工作。先记录每批事务数、正文内联字节、持锁时间和收集队列等待，再分别改事务边界和落盘条件。
2. **再看流量转发。** R14 和 R18 会消耗处理实际请求的工作线程。用同一批小请求作对照，分别加入本地大文件和正则映射，比较 P50、P95、峰值内存。同时核对转发正文与执行记录，确保规则仍按预期生效。
3. **最后按使用场景量化。** R15 看高频 CONNECT 期间每批状态发布次数和主线程时间。R16 看空闲时文件读取和解析次数。R17 看规则列表查询次数和同时抓包时的数据库等待时间。没有实测依据给出加速倍数。

## 待核实风险

以下两项尚未计入 19 项发现。

- **自动化标签页可能保留进行中的空结果。** 四种记录使用会话 ID 作查询键，设置了 30 秒新鲜期。事件处理主要刷新详情。仍需确认终态切换时组件是否重挂载、是否另有通用刷新。用慢响应改写在完成前打开“自动化”，保持页面不动，核对完成后能否看到响应阶段的执行记录。见 [components/SessionInspectorAutomationPane.tsx:509–530](../apps/desktop/src/features/sessions/components/SessionInspectorAutomationPane.tsx#L509-L530) 和 [sessions/use-session-events.ts:189–201](../apps/desktop/src/features/sessions/use-session-events.ts#L189-L201)。
- **独立读连接可能看到完成记录早于规则记录。** R12 的事务边界已确定，但实际并发读取是否命中这个时间窗、是否会被后续读取纠正尚未确认。在会话提交和规则写入之间设置可控等待，用独立只读连接按完成序号查询会话与执行记录，比较继续写入后的结果。见 [db/session_completion.rs:172–187](../crates/db/src/session_completion.rs#L172-L187) 和 [tools/sessions.rs:1023–1045](../crates/mcp-server/src/tools/sessions.rs#L1023-L1045)。

## 测试覆盖与建议

**原审查时的测试及覆盖边界**

- CLI 的成功用例用内存库直接插入会话，覆盖了断言和报告，未经过独立进程实际保存规则记录的路径。见 [capture-cli/verify.rs:1342–1366](../crates/capture-cli/src/verify.rs#L1342-L1366) 与 [capture-cli/verify.rs:1439–1459](../crates/capture-cli/src/verify.rs#L1439-L1459)。
- 桌面 external 用例拒绝重放和过早的会话。它无法证明有效会话在冷热缓存中得到同一结果。见 [src/automation.rs:6987–7053](../apps/desktop/src-tauri/src/automation.rs#L6987-L7053)。
- 前端事件用例核对失效和状态码，Insights 用例核对清空后的结果。需要把终态后的 HAR 内容和相同 ID 的统计变化纳入断言。见 [sessions/use-session-events.test.tsx:292–307](../apps/desktop/src/features/sessions/use-session-events.test.tsx#L292-L307) 和 [insights/use-insights-data.test.tsx:100–135](../apps/desktop/src/features/insights/use-insights-data.test.tsx#L100-L135)。
- 对 R07、R11 另核对了仓库锁定且本地已安装的 `@tanstack/query-core 5.108.8` 实现，涉及 `queryClient.ts:499–518` 的默认刷新范围及 `retryer.ts:251–262` 的重试判断。

**原审查建议的扩展范围**　以下保留原始建议，含本轮范围外的规则引擎、Insights 与桌面 bootstrap 测试。实际运行的命令和统计见[最终执行结果](#最终执行结果)。

```sh
cargo test -p aiproxy-proxy-core -p aiproxy-rule-engine
cargo test -p aiproxy-db -p aiproxy-capture-store -p aiproxy-capture
cargo test -p aiproxy-mcp --lib
pnpm --filter @aiproxy/desktop test src/features/sessions src/features/insights
```

桌面 Rust 测试需先准备本机平台的 sidecar。本轮本地已有配套文件，未执行下面的构建脚本。构建脚本会写入桌面二进制目录，参见 [docs/BUILD_RUN_PACKAGE_GUIDE.md:185](BUILD_RUN_PACKAGE_GUIDE.md#L185)。完整双进程发布和确认仍需使用隔离数据目录和合成上游核对。

```sh
node scripts/build-mcp-sidecar.mjs --profile debug
cargo test -p aiproxy-desktop --bin AIProxy automation
cargo test -p aiproxy-desktop --bin AIProxy bootstrap
```

**原审查未覆盖范围**　以代理、规则、存储、MCP、独立抓包、桌面会话与统计为主，未逐文件审查整个仓库。未系统审查证书与系统代理的跨平台恢复、ADB、Protobuf 编解码、升级安装和 CI 发布链路。未使用真实业务流量或用户数据。
