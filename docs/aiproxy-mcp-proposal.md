# AIProxy MCP 工具合约 v4.0 提案

**设计决定。** AIProxy 桌面端与 MCP sidecar 同步升级，目前没有独立脚本调用 MCP。本次直接发布一套 `v4.0` 工具合约，桌面端、sidecar 和随包 Skill 同批交付。`4.0` 指 AIProxy 的工具合约版本，应用发布版本与 MCP 协议协商版本分别管理。

第 1–3 节定义本次交付与验收，第 4–5 节是后续候选。上一轮评审使用 `v3.3` 作为测量基线。当前工作区已有计划句柄、多字段 Patch、字段读取和 Diff 过滤的 `v3.4` 实现草案，可复用其运行时逻辑。下文描述的是目标接口。现有行为记录于 [API 契约](API_SPEC.md)。

## 1. 需求与交付范围

开发者要验证启动配置里的两个 AB 开关时，通常已经知道是哪条接口，也知道字段名，但未必知道完整 JSON 路径。现有 `search_session_fields` 能跨会话按键名查找，`create_agent_rule.setResponseJsonFields` 能一次设置 1–100 个字段。缺口在于把**指定会话的字段定位、精确匹配预览、一次改写和逐项验证**接起来。计划提交也有重复：`v3.3` 要求在 validate 和 apply 两次传完整计划，`v3.4` 草案接受句柄，但 apply 的工具定义仍包含完整计划结构，客户端还要回传两个哈希。

| v4.0 交付 | 用户可观察的结果 |
| --- | --- |
| `planId` | 完整计划只传给 validate；apply 的公开输入只有句柄。 |
| 指定会话查键与双端字段提取 | 在指定会话中定位键名，或在一次调用中读取同一会话的请求字段和响应字段。 |
| 多字段响应 Patch 与外部验证 | 单字段和多字段使用同一组创建、等待、续期工具，在同一条新客户端响应上逐项核对。 |
| 显式选择 Header Diff 降噪 | 调用方指定要忽略的 Header。默认结果继续展示缓存、大小和追踪相关差异。 |

`v4.0` 沿用现有工具发现方式、会话搜索操作符、HTTP/2 配置和代理验证方法限制。新增/删除 JSON 字段、任意对象或数组替换、改状态码、请求侧 Patch、数组谓词及双端批量搜索留待后续评估。这样可以先用现有响应 Rewrite 管线交付从配置改写到抓包验证的完整流程。

## 2. v4.0 调用契约

### 2.1 校验与应用计划

1. **校验。** `validate_automation_plan({plan})` 接收完整计划，`plan.idempotencyKey` 为 16–128 字节。校验通过返回 `canApply=true`、`planId`、`expiresAt` 和冲突/范围摘要。sidecar 缓存原计划、`planHash`、`scopeHash` 和幂等键，绑定当前实例、客户端名称/版本及目标工作区。句柄有效期 10 分钟，每实例最多 32 项、16 MiB，优先清理过期项，再淘汰最早项。句柄只存内存。
2. **应用。** `apply_automation_plan` 的输入 Schema 只有一个必填字符串 `planId`，拒绝额外属性。以下为完整入参。sidecar 取回缓存记录，将完整操作和校验快照交给桌面端。桌面端按实际操作请求授权，在写锁内复核权限、所有权、版本与作用域。首次提交遇到作用域变化返回 `SCOPE_CONFLICT`。只有运行时已发布且 change 为 `active` 才报告生效。

```json
{"planId":"ph_example_validated_plan"}
```

3. **处理重试。** 有效句柄可用于确认响应丢失的同一次 apply。同一工作区、同键、同计划的并发或重试只产生一个 change。同键不同计划返回 `IDEMPOTENCY_CONFLICT`。过期、被淘汰、sidecar 重启或身份不匹配的句柄统一返回 `PLAN_HANDLE_EXPIRED`。
4. **句柄失效后恢复。** 客户端把原计划和原键再次交给 validate。桌面端在同一授权范围内按幂等键与计划摘要查找既有变更。同计划已生效时返回 `alreadyApplied=true` 和原 `changeId`，流程结束；已撤销时返回 `CHANGE_NOT_APPLICABLE`；状态待恢复时返回真实状态并走既有恢复流程。只有尚未提交的计划才重新校验并获得新句柄。这也覆盖校验后桌面端已提交、客户端却在收到响应前退出的情况。

### 2.2 在一个会话中找键、读取双端字段

`get_session_body` 增加两个独立的只读用法。均需 `readSessions` 和 `readBodies`，仅返回脱敏结构化视图，沿用当前配置的响应大小上限及 `meta` 截断信息。

```json
{"sessionId":"a1b2c3d4","part":"response","findKeys":["new_checkout","new_receipt","promo_banners"]}
```

在指定的单侧 JSON 中按大小写精确匹配 1–5 个键，单 Body 的解码扫描上限为 64 MiB。`data.matches[]` 合计最多返回 20 项，每项包含具体 `jsonPath` 和 `valueType`。复用 `search_session_fields` 的敏感字段、敏感子树、值与输出预算规则。重名返回全部可容纳的候选，超出上限标明 `resultLimit`；已截断或超限的数据不能据此判断字段缺失。调用方在单侧的 `jsonPaths` 模式仍使用原有参数。

```json
{"sessionId":"a1b2c3d4","part":"both","requestJsonPaths":["$.cart.id"],"responseJsonPaths":["$.error.code"]}
```

`part="both"` 只用于指定路径提取，`requestJsonPaths` 和 `responseJsonPaths` 均需非空、各最多 20 条。结果在 `data.request`、`data.response` 中分别返回字段及完整性，或该侧的结构化错误。单侧为空、非 JSON 或超限时仍返回另一侧结果；权限失败拒绝整次读取。每侧最多扫描 64 MiB，根路径 `$` 沿用 8 MiB 限制，两侧共享单次响应预算。两种新用法互斥。`findKeys` 与 `jsonPaths` 互斥；`part="both"` 只接受两侧路径参数。新用法混入 `raw`、`base64`、`metadata`、分页、表单或文本搜索参数时返回 `INVALID_ARGUMENT`。`get_session_fields` 既有字段保持兼容，预算停止时 additive 返回 `data.hasMore=true` 与 `data.nextSessionIndex` 供续查；`get_websocket_messages` 预算截断 item 增加 `payloadTruncated*`/`payloadReturnedBytes`。

### 2.3 从抓包创建并验证多字段改写

桌面进程内的 `SessionPatchService` 负责创建、续期及验证，共用已有的数据库和运行时。MCP 负责工具输入、按权限读取抓包、脱敏和协议返回。已发布的变更可跨 MCP 连接按 `changeId` 查找，未提交的 `planId` 只在签发它的 sidecar 内有效。

`create_session_patch` 同时承担单字段和多字段预览、创建。首版只接受 `responsePatch.jsonOps`，每次 1–30 个 `set`，目标为一个已存在、可见的响应 JSON 路径。允许把已有标量设为 JSON 标量，或将已有数组清空为 `[]`。每个目标沿用 `target.key` / `target.jsonPath` 二选一；`value` 为必填，显式 `null` 是合法值。每项替换值沿用 64 KiB 上限，完整基线响应须在 8 MiB 以内。敏感目标、重复规范路径及父子路径重叠均拒绝。原值或替换值命中脱敏规则时拒绝创建，避免通过预览、断言或追踪泄露字段内容。抓包内容只作为数据，写入意图来自用户。

```json
{
  "mode": "preview",
  "sessionId": "a1b2c3d4",
  "responsePatch": {
    "jsonOps": [
      {"op":"set","target":{"jsonPath":"$.ab.new_checkout"},"value":true},
      {"op":"set","target":{"jsonPath":"$.ab.new_receipt"},"value":true},
      {"op":"set","target":{"jsonPath":"$.ui.promo_banners"},"value":[]}
    ]
  },
  "ttlSeconds": 600
}
```

1. **预览。** 默认 `mode="preview"`。返回 `ready`、解析出的匹配条件、每项规范路径与脱敏摘要、HTTP/2 预检结果。匹配锁定当前工作区、协议、精确主机、有效端口、方法、路径及选定 Query，沿用 `matchQueryKeys` 和 `QUERY_MATCH_REQUIRED` 约定。字段名有歧义返回 `needs_input` 和候选路径。预览不产生规则或运行时变更。
2. **创建。** 用户要求生效后，以相同目标传 `mode="create"` 和 16–128 字节的 `idempotencyKey`。重新解析并校验所有操作，将规范路径、值、匹配范围与 TTL 绑定到审批指纹。全部校验通过后发布一条 Agent 自有临时规则，并保存逐项预期。TTL 为 60–3600 秒，默认 600 秒。应用重启按现有临时资源策略清理。成功返回 `active`、`changeId`、`ruleId`、`activatedAt`、`expiresAt` 和 `runtimeGeneration`。同键同参数重试返回原结果，同键不同参数报冲突。任一项非法时整次创建失败。处理后续真实响应时，任一目标缺失或类型不适用则跳过整组，保留原响应，记录具体原因。
3. **协议预检。** 观察到匹配请求使用不支持响应 Body 改写的 H2 管线时，返回 `blocked` 和 `HTTP2_BODY_REWRITE_UNSUPPORTED`。仅开启工作区 H2 且尚无匹配 H2 证据时返回 `HTTP2_MAY_SKIP_BODY_REWRITE` 警告。两种情况下都沿用当前代理配置。
4. **验证。** `wait_for_session_patch({changeId})` 按该变更保存的操作生成 `assertions[]`，单项改写返回长度为 1 的数组。只使用本次激活后、匹配范围内已完成的真实客户端会话，通过目标工作区的规则 trace 和资源版本关联该次变更，排除直连重放与内部代理验证。对已匹配并完成验证记录的会话，响应包含 `sessionId`、`verificationId`、`ruleTrace`、`evidenceLevel=external` 和 `assertions[]`。每项返回 `path`、脱敏的 `expected` / `actual`、`valueAvailable` 与 `passed`。只有 `valueAvailable=true` 时才将 `actual=null` 作为实测的 JSON null。只有**同一会话**的目标规则 trace 成功，且所有值与 JSON 类型均匹配，才返回 `verified`。有可观测差异返回 `mismatch`，规则跳过返回 `skipped`，缺失完整证据返回 `insufficient_evidence`；没有合格会话或规则到期分别返回 `timed_out`、`expired`。等待超时或过期时返回状态、水位和空的 `assertions[]`。页面是否发生视觉变化需独立观察。
5. **续期。** `extend_session_patch({ruleId, additionalSeconds, idempotencyKey})` 面向同一类 Patch。续期沿用既有 TTL 上限、幂等去重、重新激活时的协议预检和激活时间语义。等待与验证均以当前激活周期为准。

### 2.4 Diff 降噪

`compare_sessions` 仅新增可选 `ignoreHeaders: string[]`，最多 30 项，按大小写不敏感的完整名称匹配。过滤仅作用于请求/响应 Header 差异。未传或传 `[]` 时返回原结果，包括 `ETag`、`Content-Length`、`Date` 及追踪头。Body 比较仍由 `includeBody`、`bodyPart`、`jsonPaths` 和 `diffMode` 控制，沿用原有权限与大小限制。

## 3. 工具切换、权限与验收

### 3.1 同步升级与工具取舍

| 原调用或能力 | v4.0 的处理 |
| --- | --- |
| apply 提交整份 `plan`，或提交 `planId` 并回传两个哈希 | 统一为 `apply_automation_plan({planId})`。完整计划的 Schema 只出现在 validate；带原参数的调用返回 `INVALID_ARGUMENT`，写入次数为零。 |
| `create_session_json_rewrite` | 用 `create_session_patch` 处理单项或多项。原单字段 `target` 和 `value` 放进一个 `jsonOps` 元素。 |
| `wait_for_session_json_rewrite`、`extend_session_json_rewrite` | 分别切换为 `wait_for_session_patch`、`extend_session_patch`。等待结果统一读取 `assertions[]`。上述三个旧工具名从注册表移除，不留隐藏别名。 |
| `create_agent_rule`、`list_agent_rules`、`remove_agent_rules` | 本次保留这组三个工具及独立的 `manageRules` 权限。按 URL 创建的临时规则仍承担无基线抓包的 Header、Query、整包 Mock 和同 host Map Remote。列出与按 ID 删除对应同一组内存资源。Skill 将“从抓包改字段”统一引向 Patch；只有其他入口能承接这些能力后才考虑移除这组工具。 |
| 字段搜索与 Header Diff | `condition.operator` 继续表达 `exists` / `equals`；`ignoreHeaders` 仍由调用方显式指定。缓存验证与追踪排障可以看到 `ETag`、`Content-Length` 等差异。 |

**升级与重连。** 安装包同批交付桌面端、sidecar 和声明 `mcpSchemaMin: 4.0` 的托管 Skill。发布验收检查 MCP 结果 `schemaVersion` 为 `4.0`。已打开的 MCP 客户端在升级后重连并重新发现工具，刷新已加载的 Skill。升级时用控制握手校验调用方与桌面端支持的合约；仍连接旧 sidecar 时，拒绝不匹配的控制写入并提示重连。自定义 Skill 按现有策略保留，由使用者按上表更新。见[桌面端 Agent 接入指南](../apps/desktop/user-guides/zh-CN/agent-access.md)。

**本地数据。** 升级后仍能用 `get_automation_change` 读取已有变更、审计关联和已保存的验证记录。历史单字段断言在需要展示统一视图时映射为一个元素，无需改写历史记录。临时规则按原有重启策略到期或清理，升级不会重新激活历史实验，也不会把 `manageRules` 授权扩大为 `manageAutomation`。

### 3.2 权限边界

| 调用 | 必需能力及执行位置 |
| --- | --- |
| 单会话找键、双端提取 | `readSessions` + `readBodies`，授权覆盖本次会话。敏感字段及其子树不参与发现，输出先脱敏再裁剪。 |
| 比较 Header | `readSessions`。若请求比较 Body 或使用 raw 模式，继续检查对应的 `readBodies` / `readRawBodies`。 |
| 校验计划或按句柄应用 | `manageAutomation`；涉及用户自有资源还须 `manageUserAutomation`。sidecar 展开句柄，桌面端依据完整操作核验权限、指纹、所有权与作用域。 |
| Patch 预览、创建、等待验证 | `readSessions` + `readBodies` + `manageAutomation`。预览只读；发布由桌面端执行并审计，等待仅检查匹配证据并记录验证结果。临时资源可按现有 TTL 或 `clear_agent_automation` 清理。 |
| Patch 续期 | `manageAutomation`。核对 Agent 所有权、所属工作区、规则 ID、延长时长和幂等键；重新激活须再次预检。 |
| 按 URL 创建、列出和删除临时规则 | `manageRules`。移除规则与自动化资源清理分别检查各自的资源归属和权限。 |

`readSessions` 沿用“禁止 / 始终允许”。其他支持临时授权的能力按 `Blocked` 直接拒绝、`Ask` 为具体动作申请授权、`Always allow` 按现有授权执行。多能力分别校验；预览或 validate 的许可不能代替写入许可。授权绑定 sidecar 实例、客户端身份、能力与动作指纹；桌面端执行前复核，撤销、拒绝和超时均终止该动作。写入前审计不可用时返回 `AUDIT_UNAVAILABLE`。日志只记录操作摘要、标识与结果。详见[限时授权 ADR](DECISIONS/ADR-011-agent-access-limited-grants.md)。

`v4.0` 不按静态布尔权限裁剪工具目录。若后续引入动态发现，仅隐藏所有调用模式均被 `Blocked` 的工具，`Ask` 仍可发现。届时服务端声明 `tools.listChanged` 并通知客户端刷新；即使客户端继续使用旧目录或直接按名调用，也必须按当前授权复核。Agent Access 策略的修改入口仍在桌面端。

### 3.3 发布验收用例

以下为实现后需通过的用例。使用可重复的合成会话、两个测试客户端身份和本地计数上游。记录输入、返回码、change/规则数及证据标识，涉及网络的计数区分用户真实请求与验证工具发包。

| 场景 | 可判定的通过条件 |
| --- | --- |
| 整包升级与工具发现 | 从已有数据目录启动新版，托管 Skill 和 MCP 均指向 `4.0`，重连后发现第 3.1 节的新工具；三个退役名既不列出也不能按名执行。apply 的 Schema 只含 `planId`，无完整计划定义。原形态调用失败且零写入。已有 change 与验证记录仍可查询。 |
| MCP 断开重连后继续验证同一变更 | 保持桌面端运行，创建 Patch 后记录 `changeId`、`ruleId` 与 `runtimeGeneration`，断开 MCP。新连接用原 `changeId` 等待，无新会话时返回 `timed_out`、空断言和水位。在断线期间先用桌面 Compose 直发同一路由，再让真实客户端经过代理完成该路由。其间若其他运行时发布推进全局版本，即时结果和历史记录仍应返回这次 Patch 的激活版本。再次重连并带原 `changeId` 和该水位验证。结果为 `verified`、相同变更、规则和运行时版本，并给出该会话的 `sessionId`、`verificationId` 与逐项断言。整个过程只创建一次。 |
| 工具返回结构 | 所有已注册工具声明统一输出结构。业务成功读取 `data`，业务失败读取 `error.code`，两者均携带 schema 4.0 和耗时。退役工具名返回 JSON-RPC 错误；旧 apply 参数返回结构化工具错误 `INVALID_ARGUMENT`。 |
| 单字段与独立临时规则 | 同一套 Patch 接口完成一项创建、等待、续期，返回一项 `assertions[]`。仅授权 `manageRules` 的配置仍可在精确 host 上创建、列出和删除同 host Map Remote 或整包 Mock 规则。将 `manageAutomation` 设为 `Blocked` 后，发布 Patch 被拒绝。 |
| 句柄与重试 | 正常校验后一次 apply 发布一个 change。响应丢失后分别用原句柄重试、在 sidecar 重启后用原计划和原键重新校验，均取得原 changeId。覆盖并发同键、同键异计划、过期、跨客户端和校验后作用域变化；首次写入被拒时新增规则数为零。 |
| 权限撤回与只读预览 | `Ask` 时工具可发现，拒绝或超时后无写入；`Blocked` 直接按名调用也被拒绝。validate/preview 后撤销权限或令写前审计不可用，写入均失败；修改参数后，先前的临时批准失效，须按新指纹重新审批。预览前后的规则数与运行时版本相同。创建审批后切换工作区或改变匹配范围，返回 `SCOPE_CONFLICT`，新增规则为零。等待中撤回读取权限后再到达的会话不产生验证记录。关闭会话或正文读取后，历史查询保留验证标识及结论，显式请求正文实测值须重新获准。以缓存的工具目录直接按名调用也须通过当前权限校验。 |
| 字段读取与预算 | 同名键返回各自路径，敏感子树无匹配；超过 20 条命中标明截断。双端均有效时一次调用取得两侧字段；一侧缺失、非 JSON、超限时标明该侧错误。总响应及各侧扫描不超过第 2.2 节预算。 |
| 三字段改写 | 用第 2.3 节样例先预览再创建，得到一条规则。在一条新客户端响应上匹配两个布尔值及空数组，得到三项通过和成功 trace。截断、任一字段不符、缺少成功 trace、只有重放会话或仅有来自不同会话的分散证据均不能返回 `verified`。 |
| 原子性、TTL 与 H2 | 无效操作混入有效操作时创建零条规则；真实响应缺少一个目标时三个字段均保持原值。到期后停止改写。观察到匹配的 H2 会话时阻止创建，只有全局 H2 开关时给出警告，代理配置和监听状态与调用前一致。 |
| 按需降噪与发包 | 传 `ignoreHeaders=["x-request-id"]` 时仅剔除指定头，其他差异照常返回。`v4.0` 的代理验证继续拒绝 POST 等写方法，验证请求到达计数上游的次数为零。 |

重连回归使用本机 HTTP 上游、Compose 直发和经过代理的真实 HTTP 客户端。需要同时验证独立 stdio 进程重启时，可先运行 `cargo build --locked -p aiproxy-mcp --bin aiproxy-mcp`，再将环境变量 `AIPROXY_TEST_MCP_BINARY` 设为该可执行文件的绝对路径，运行 `cargo test --locked -p aiproxy-desktop --bin AIProxy mcp_reconnect_verifies_the_original_patch_change`。

**效率度量。** 上一轮评审实测的 `v3.3` sidecar 的 `tools/list` 有 37 项，原始 JSON-RPC 响应为 92,797 字节，仅所有 `inputSchema` 的紧凑 JSON 数组为 58,996 字节，`result` 格式化为 165,675 字节。比较两个版本时固定客户端、模型、权限、会话样本和序列化方式，分别记录目录传输字节、apply 入参字节、客户端实际送入模型的 token、MCP 调用次数及人工确认次数。拿不到模型 token 时标注“未测”。验收时检查三项结果。句柄 apply 的入参大小不随 plan 内容增长；双端字段提取从两次调用降为一次；三字段改写以一次 create 和一次 wait 完成发布与验证。发现、预览、用户刷新和权限确认分别计数。

本次用 macOS arm64 的 v4.0 debug sidecar 在空数据目录发起 stdio 握手，以 MCP `2024-11-05` 调用 `tools/list`。目录包含 37 个工具，JSON-RPC 响应为 98,960 字节（不含换行），紧凑 UTF-8 编码的 `inputSchema` 数组为 53,048 字节。与上面的 v3.3 基线相比，输入定义减少 5,948 字节，完整目录增加 6,163 字节。使用实际句柄长度时，`apply_automation_plan` 的紧凑参数为 48 字节。模型 token 未测。

复核工具契约、桌面端授权、重连和代理运行时：先执行 `node scripts/build-mcp-sidecar.mjs --profile debug` 同步当前平台的 sidecar，再执行 `cargo test -p aiproxy-mcp`、`cargo test -p aiproxy-desktop --bin AIProxy`、`cargo test -p aiproxy-proxy-core` 和 `pnpm --filter @aiproxy/desktop test -- src/features/docs/docs-navigation.test.ts`。

## 4. v4.0 之后的候选需求

候选为场景打点、静态资源过滤、移动端连接信息，以及可保证**上游零请求**的本地 Map Local 验证。只有实际执行点能保证本地响应或就地失败，才可开放写方法。TLS 诊断须区分设备信任、协议协商及证书固定的证据。

<details>
<summary>展开后续候选流程与接口草案</summary>


### 4.1 场景打点（Capture Marker）与噪声过滤

#### 工具 1：`mark_capture_window`

在用户准备复现某个 Bug 或点击某个按钮前打一个轻量时间标记，避免在海量埋点和图片请求里猜时间窗口。建议首版标记仅在发起调用的 sidecar 实例内存中保留，跟随 `readSessions` 读取范围；列出和结束操作仅能访问本实例创建的标记。定义条数与保留时间上限，并验收实例退出、过期和权限撤回时的清理。若要跨重启共享，另行设计持久化、所有权及删除权限。

```json
{
  "tool": "mark_capture_window",
  "description": "Create or close a named capture marker to isolate traffic generated by a specific user action (e.g. 'checkout_submit_retry'). Markers can be referenced directly in search_sessions, get_insights, and compare_traffic_baseline. Requires readSessions.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "properties": {
      "action": {
        "type": "string",
        "enum": ["start", "end", "point"],
        "default": "start",
        "description": "start opens a capture window; end closes an active markerId; point drops an instantaneous marker."
      },
      "label": {
        "type": ["string", "null"],
        "minLength": 1,
        "maxLength": 128,
        "description": "Human-readable marker label. Required for start and point."
      },
      "markerId": {
        "type": ["string", "null"],
        "description": "Required when action=end."
      },
      "note": {
        "type": ["string", "null"],
        "maxLength": 512
      }
    },
    "required": ["action"],
    "additionalProperties": false
  }
}
```

#### 工具 2：`list_capture_markers`

```json
{
  "tool": "list_capture_markers",
  "description": "List recent capture markers with their time range and matched session counts. Requires readSessions.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "properties": {
      "since": { "type": ["string", "null"], "description": "Relative duration such as 1h or 7d." },
      "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
    },
    "additionalProperties": false
  }
}
```

#### `search_sessions` 增量过滤参数

```json
{
  "additionalPropertiesPatch": {
    "markerId": {
      "type": ["string", "null"],
      "description": "Restrict results to sessions started within the specified capture marker window."
    },
    "excludeStaticAssets": {
      "type": "boolean",
      "default": false,
      "description": "Exclude common static assets (images, fonts, css, js, media, .map) by MIME type and extension."
    },
    "excludeTelemetryHosts": {
      "type": "boolean",
      "default": false,
      "description": "Exclude workspace-configured analytics/telemetry noise hosts."
    }
  }
}
```

---

### 4.2 仅在本地执行的 Map Local 验证

复用 `verify_automation_change` 的 `proxy` 模式，候选参数为 `routePolicy="local_map_only"`。权限为 `manageAutomation` + `manageProxiedVerification`，保留精确 origin 白名单、运行时版本和请求预算。默认代理验证继续只接受 `GET / HEAD / OPTIONS`。只有实现下列执行保证后，才考虑在显式本地模式接受 `POST / PUT / PATCH / DELETE`。

普通代理在本地文件缺失时会记录失败并转发原请求。验证专用请求必须在**实际运行时执行点**命中指定 change 的有效 Map Local 规则、取得本地响应，才可完成。预检通过只代表当时的规则状态。规则未命中、过期、本地文件不可读、版本变化或运行时无法保证本地处理，均就地失败并记录原因。该模式的所有分支禁止建立上游连接。该限制仅适用于显式本地验证，普通客户端流量保留自己的回退行为。

验收使用有请求计数的本地测试上游，覆盖命中、缺文件、未命中、预检后规则撤销及运行时切换。每种写方法在每个场景中到达上游的请求数都必须为 **0**；成功时还须取得当前 change 的 Map Local trace 和本地响应断言，证据等级为 `proxy`。已有回归行为见 [Map Local 测试](../crates/proxy-core/src/tests.rs)。

真实上游写请求与 `replay_session` 的代理路由另行设计；现有 `replay_session` 默认直连原上游，产生的会话不作为规则生效证据。

### 4.3 移动端真机/模拟器抓包辅助与 TLS Pinning 归因

#### 新增工具：`get_proxy_connection_info`

```json
{
  "tool": "get_proxy_connection_info",
  "description": "Return local network endpoints, active proxy port, root certificate install URL/path, and ready-to-run setup commands for Android (ADB), Android Emulator, and iOS devices. Read-only; never launches AIProxy or modifies device settings.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "properties": {
      "platform": {
        "type": "string",
        "enum": ["all", "android_adb", "android_emulator", "ios", "desktop"],
        "default": "all"
      }
    },
    "additionalProperties": false
  }
}
```

**典型响应结构**：
```json
{
  "proxyRunning": true,
  "port": 9090,
  "lanAddresses": ["192.168.1.42"],
  "certDownloadUrl": "http://192.168.1.42:9090/aiproxy-ca.crt",
  "certFingerprintSha256": "AB:CD:...",
  "commands": {
    "androidAdbEnable": "adb shell settings put global http_proxy 192.168.1.42:9090",
    "androidAdbReverseEnable": "adb reverse tcp:9090 tcp:9090 && adb shell settings put global http_proxy 127.0.0.1:9090",
    "androidAdbClear": "adb shell settings put global http_proxy :0",
    "androidEmulator": "10.0.2.2:9090"
  },
  "warnings": []
}
```

验收时从选定设备访问返回的下载地址，主机与端口取自当前可达的监听端点，路径复用 `/aiproxy-ca.crt`。工具只展示命令，由用户选择执行；遇到多个网卡或只监听回环时说明适用的连接方式。

#### `diagnose_ai_proxy_issue` 增强：TLS / SSL Pinning 诊断线索

以下均为待验证的诊断线索。签发成功只说明代理端可签发证书；真机 CA 信任、设备时间、客户端策略及连接证据决定归因可信度。
* `suspected_ssl_pinning`：当同一 Host 在短时间内出现多次客户端侧 TLS Alert（如 `certificate_unknown` / `bad_certificate` / 握手后立即 RST），且 AIProxy 自身根证书已正常签发时触发；返回具体 Host、失败次数，以及“将该 Host 加入 `sslBlindHosts`”或“检查 Android `network_security_config.xml` 调试信任配置”的建议。
* `http2_rewrite_mismatch`：结合实际协商协议、激活时间和规则 trace 报告 H2 相关的改写跳过，给出对应会话 ID。只有可关联连接身份时才归因于旧连接复用。

---

### 4.4 候选交互流程：Android 真机复现与接口定位闭环

```mermaid
sequenceDiagram
    participant U as Developer
    participant A as AI Agent
    participant M as AIProxy MCP
    participant D as Android Device

    U->>A: 帮我连上 Android 真机抓包，我要复现结账页报错
    A->>M: get_app_status() & get_proxy_connection_info(platform="android_adb")
    M-->>A: proxyRunning=true, port=9090, adb reverse 命令
    A->>U: 提供 adb reverse 代理配置命令，并自动开启场景打点
    A->>M: mark_capture_window(action="start", label="checkout_error_repro")
    M-->>A: markerId="mk_9f2a"
    U->>D: 操作 App 复现结账报错
    U->>A: 复现完了
    A->>M: mark_capture_window(action="end", markerId="mk_9f2a")
    A->>M: search_sessions(markerId="mk_9f2a", excludeStaticAssets=true, compact=true)
    M-->>A: 仅返回 6 条业务接口（而非 180 条混合流量）
    A->>M: get_session_body(sessionId="...", part="both", requestJsonPaths=["$.cartId"], responseJsonPaths=["$.error"])
    M-->>A: 请求与响应上下文一次拿全，直接定位根因
```

---

</details>

## 5. 需独立设计的后续能力

保留 SSE、GraphQL、Protobuf/gRPC、故障注入、跨 Host 映射、流量基线及证据导出需求。另有两项代理变更需要单独决策。

- **按 Host 降级 HTTP/2。** 只针对需要响应 Body 改写的规则评估。须覆盖同域其他接口及原生 gRPC、无 SNI 时的 CONNECT 目标、既有长连接、规则到期/撤销后的恢复。协议调整应可观察，再由用户决定是否启用。
- **真实上游写方法验证及代理重放。** 在独立设计中确定精确 origin、`manageAutomation`（验证时）、`manageProxiedVerification`、`sendRequests`、按最终请求的单次审批以及不确定结果的处理。`proxy` 证据只能证明受控请求走过代理；`external` 证据要求真实客户端产生的会话。

<details>
<summary>展开后续协议、联调与回归场景草案</summary>


### 5.1 SSE（`text/event-stream`）流式接口分析：`get_sse_events`

用于 LLM 流式接口与实时事件推送。历史会话可从已保留的 Body 解析事件内容。首事件到达时间、事件间隔和断开原因需要采集端记录时间与终止原因；缺少相应记录时返回不可用及原因。首事件与首个有内容的 token 分别定义。

```json
{
  "tool": "get_sse_events",
  "description": "Read parsed Server-Sent Events (text/event-stream) for a session with streaming metrics (TTFT, inter-event latency percentiles, disconnect reason) and optional aggregated text view. Text payloads are redacted by default. Requires readBodies.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "properties": {
      "sessionId": { "type": "string", "minLength": 8 },
      "view": {
        "type": "string",
        "enum": ["summary", "events", "aggregated_text"],
        "default": "summary",
        "description": "summary returns stream metrics and event-type histogram; events returns paginated frames; aggregated_text concatenates text deltas using aggregateJsonPath."
      },
      "eventType": {
        "type": ["string", "null"],
        "description": "Filter frames by SSE event: field."
      },
      "aggregateJsonPath": {
        "type": ["string", "null"],
        "description": "Optional JSONPath extracted from each data frame when view=aggregated_text (e.g. $.choices[0].delta.content)."
      },
      "cursor": { "type": ["string", "null"] },
      "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 50 }
    },
    "required": ["sessionId"],
    "additionalProperties": false
  }
}
```

**关键输出指标**：
* `metrics` 包含首事件延迟、`ttftMs`（可识别的首个有内容 token 延迟）、`totalDurationMs`、`eventCount` 和事件间隔 P50/P95。分别记录协议结束标记、EOF、捕获截断与断开原因；需要业务结束标记的场景仅遇到 EOF 时报告完成状态未知。
* `eventHistogram`: 各 `event` 类型计数。

---

### 5.2 GraphQL 感知与 Protobuf 解码视图

1. **GraphQL 零配置索引**：
   * 抓包持久化阶段，对 `Content-Type: application/json` 且顶层包含 `query` / `operationName` 的请求自动提取 `graphqlOperation` 与 `graphqlHasErrors`（检测响应 `$.errors` 非空）。
   * 将 `graphqlOperation` 筛选与 `get_insights` 按操作名聚合放在同次索引设计中。暴露从 Body 派生的操作名或错误情况须检查 `readBodies`；对旧会话、未捕获 Body 的会话及数据迁移给出明确覆盖率。
2. **Protobuf / gRPC 结构化解码（`get_session_body` 扩展）**：
   * 新增可选参数 `protobufDecode: "auto" | "wire_only" | "off"`（默认 `"auto"`）。
   * 若桌面端为对应 `host + path` 注册了 `.proto` / Descriptor Set，则按 Schema 解码为脱敏 JSON 视图，且支持 `jsonPaths`；若未注册 Descriptor，在 `wire_only` 模式仅展示字段号、wire type 与长度等有界元数据；没有字段语义时不推断业务值或其敏感性。

---

### 5.3 受控故障与弱网注入：`create_fault_injection`

让 Agent 可以配合 UI 测试或手动验证，精准演练超时、弱网、503、TCP 断连、限流等异常态，且严格隔离影响面（精确 Host + 自动过期）。

```json
{
  "tool": "create_fault_injection",
  "description": "Create a temporary, exact-host fault or latency injection rule for resilience and error-state testing. Expires automatically after ttlSeconds. Requires manageAutomation (and explicit user request in the current conversation).",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "properties": {
      "name": { "type": ["string", "null"], "maxLength": 128 },
      "urlPattern": {
        "type": "string",
        "description": "URL pattern with an exact host (e.g. https://api.example.com/v1/checkout*). Wildcard hosts are rejected."
      },
      "methods": {
        "type": "array",
        "items": { "type": "string" },
        "default": []
      },
      "fault": {
        "oneOf": [
          {
            "type": "object",
            "properties": {
              "kind": { "const": "fixed_delay" },
              "stage": { "enum": ["request", "response"], "default": "response" },
              "delayMs": { "type": "integer", "minimum": 50, "maximum": 60000 }
            },
            "required": ["kind", "delayMs"],
            "additionalProperties": false
          },
          {
            "type": "object",
            "properties": {
              "kind": { "const": "throttle" },
              "downloadKbps": { "type": "integer", "minimum": 8, "maximum": 100000 },
              "uploadKbps": { "type": "integer", "minimum": 8, "maximum": 100000 },
              "latencyMs": { "type": "integer", "minimum": 0, "maximum": 10000, "default": 0 }
            },
            "required": ["kind", "downloadKbps"],
            "additionalProperties": false
          },
          {
            "type": "object",
            "properties": {
              "kind": { "const": "http_error" },
              "statusCode": { "type": "integer", "minimum": 400, "maximum": 599 },
              "body": { "type": ["string", "null"], "maxLength": 65536 },
              "contentType": { "type": "string", "default": "application/json" }
            },
            "required": ["kind", "statusCode"],
            "additionalProperties": false
          },
          {
            "type": "object",
            "properties": {
              "kind": { "const": "abort_connection" },
              "stage": { "enum": ["before_upstream", "after_headers", "mid_body"], "default": "before_upstream" }
            },
            "required": ["kind"],
            "additionalProperties": false
          }
        ]
      },
      "probability": {
        "type": "number",
        "minimum": 0.01,
        "maximum": 1.0,
        "default": 1.0,
        "description": "Fraction of matching requests affected (1.0 = deterministic)."
      },
      "maxHits": {
        "type": ["integer", "null"],
        "minimum": 1,
        "maximum": 100,
        "description": "Optional hit cap so retry-recovery flows can fail N times and then succeed automatically."
      },
      "ttlSeconds": {
        "type": "integer",
        "minimum": 60,
        "maximum": 1800,
        "default": 300
      },
      "idempotencyKey": {
        "type": "string",
        "minLength": 16,
        "maxLength": 128
      }
    },
    "required": ["urlPattern", "fault", "idempotencyKey"],
    "additionalProperties": false
  }
}
```

> **亮点设计**：`maxHits` 参数（例如设 `maxHits=2, kind="http_error", statusCode=503`）非常适合测试客户端“前 2 次失败、第 3 次自动重试成功”的真实容错逻辑。

---

### 5.4 白名单跨 Host 本地联调

联调场景是把精确来源接口临时映射至本机开发服务或测试环境。`manageRules` 临时规则支持同 host `mapRemote`，现行 automation plan 对 Map Remote 写入返回 `FEATURE_NOT_AVAILABLE`。后续若开放，复用预留的 `manageCrossHostMappings` 与 `automationCrossHostOrigins`，由桌面用户显式配置目标 origin；升级须保留现有拒绝策略。

设计评审须覆盖来源与目标的 scheme/host/port、实际连接目的地、重定向、凭据剥离及审计。验收应证明未获授权的目标收不到请求，跨 origin 的敏感头和 Cookie 不随默认请求转发，权限撤回后新流量立即遵守新策略。

### 5.5 流量基线回归对比：`save_traffic_baseline` & `compare_traffic_baseline`

对比版本迭代与重构前后的接口观测。先定义选择范围、样本量、环境、字段可选性与截断标志；分别报告“本次未观测到”“可能变化”和满足重复采样门槛的回归。保存基线会写入持久数据，其授权、所有权、配额、保留期与删除入口需单独设计；示意 Schema 中的读取权限仅覆盖读取来源。

#### 工具 1：`save_traffic_baseline`

```json
{
  "tool": "save_traffic_baseline",
  "description": "Snapshot a set of captured sessions (by markerId, sessionIds, or filter) as a redacted traffic baseline storing normalized endpoint keys, status distributions, latency/size stats, and inferred JSON response schemas. Requires readSessions and readBodies.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "properties": {
      "name": { "type": "string", "minLength": 1, "maxLength": 128 },
      "markerId": { "type": ["string", "null"] },
      "sessionIds": {
        "type": ["array", "null"],
        "items": { "type": "string" },
        "maxItems": 200
      },
      "host": { "type": ["string", "null"] },
      "excludeStaticAssets": { "type": "boolean", "default": true },
      "includeJsonSchema": {
        "type": "boolean",
        "default": true,
        "description": "Infer redacted structural JSON schemas (field names and types only, no secret values)."
      }
    },
    "required": ["name"],
    "additionalProperties": false
  }
}
```

#### 工具 2：`compare_traffic_baseline`

```json
{
  "tool": "compare_traffic_baseline",
  "description": "Compare a newly captured traffic slice (by markerId, sessionIds, or another baselineId) against a saved baseline. Reports missing/added endpoints, status regressions, JSON schema breaking changes (removed fields, type changes), and latency/payload size regressions. Requires readSessions and readBodies.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "properties": {
      "baselineId": { "type": "string" },
      "targetMarkerId": { "type": ["string", "null"] },
      "targetBaselineId": { "type": ["string", "null"] },
      "targetSessionIds": {
        "type": ["array", "null"],
        "items": { "type": "string" },
        "maxItems": 200
      },
      "latencyRegressionThresholdPct": {
        "type": "number",
        "minimum": 5,
        "maximum": 500,
        "default": 30
      },
      "sizeRegressionThresholdPct": {
        "type": "number",
        "minimum": 5,
        "maximum": 500,
        "default": 25
      }
    },
    "required": ["baselineId"],
    "additionalProperties": false
  }
}
```

**返回结构亮点**：
* `endpointDiff`: `added[]`、`missing[]`、`statusRegressions[]`
* `schemaBreakingChanges`: `[{ endpoint, jsonPath, baselineType, currentType, sampleSessionId }]`
* `performanceRegressions`: `[{ endpoint, baselineP95Ms, currentP95Ms, deltaPct, baselineBytes, currentBytes }]`

---

### 5.6 研发友好证据导出：`export_session_evidence`

在现有 `export_session_as_curl` 之外，提供面向测试/联调/写单测的结构化脱敏导出。

```json
{
  "tool": "export_session_evidence",
  "description": "Export redacted, shareable engineering artifacts from one or more sessions without leaking secrets: bug-report Markdown summary, JSON Schema, or anonymized mock fixture payload. Requires readSessions and readBodies.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "properties": {
      "sessionIds": {
        "type": "array",
        "items": { "type": "string", "minLength": 8 },
        "minItems": 1,
        "maxItems": 10
      },
      "format": {
        "type": "string",
        "enum": ["bug_report_markdown", "json_schema", "mock_fixture"],
        "default": "bug_report_markdown"
      },
      "part": {
        "type": "string",
        "enum": ["request", "response"],
        "default": "response"
      },
      "includeRedactedCurl": {
        "type": "boolean",
        "default": true
      }
    },
    "required": ["sessionIds", "format"],
    "additionalProperties": false
  }
}
```

---

### 5.7 后续候选交互流程：版本重构前后的一键接口回归验收

```mermaid
sequenceDiagram
    participant U as Engineer / QA
    participant A as AI Agent
    participant M as AIProxy MCP

    U->>A: 我准备开始录老版本主流程基线
    A->>M: mark_capture_window(action="start", label="v5.1_checkout_flow")
    U->>A: 走完了
    A->>M: mark_capture_window(action="end", markerId="mk_old")
    A->>M: save_traffic_baseline(name="v5.1_checkout", markerId="mk_old")
    M-->>A: baselineId="bl_510" (18 endpoints, schemas captured)

    Note over U: 安装新版本 APK / 切换重构分支

    U->>A: 现在录新版本主流程，帮我对比有没有接口回归
    A->>M: mark_capture_window(action="start", label="v5.2_checkout_flow")
    U->>A: 走完了
    A->>M: mark_capture_window(action="end", markerId="mk_new")
    A->>M: compare_traffic_baseline(baselineId="bl_510", targetMarkerId="mk_new")
    M-->>A: 列出本次未观测到的埋点、字段类型样本及耗时差异，并标注样本数与可比性
    A->>M: compare_sessions(leftSessionId="...", rightSessionId="...", includeBody=true, bodyPart="response")
    A->>U: 输出带 sessionId 的差异报告，标明证据充分的回归及需要复测的项目
```

</details>
