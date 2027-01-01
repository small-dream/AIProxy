# Agent 接入（MCP）使用指南

Agent 接入让 Codex、Claude Code、Cursor、Google Antigravity 和 DeepSeek Harness 通过本地 MCP 服务查询 AIProxy 已保存的抓包数据，并可在用户明确授权后完成首次安装、证书、SSL、抓包启停、系统代理、会话清理、请求重放或经代理发送构造的请求、有限时间的临时规则，以及带证据记录的改写 / 本地映射自动化实验。适合让编码 Agent 结合真实请求、响应和时序定位问题，不必先手工导出 HAR 或逐条复制请求。

当 AIProxy 自身出现设置、证书、抓包、系统代理或 Agent 接入故障时，也可以让 Agent 调用 `diagnose_ai_proxy_issue`，获取受限的状态与日志摘要、可能原因和解决步骤。该能力用于 AIProxy 故障诊断，不替代应用流量的会话分析。

## 终端与 CI：无界面抓包

解压本机平台的 `aiproxy-headless` 包，把两个程序加入 PATH；也可以直接使用桌面安装包附带、与 AIProxy 可执行文件同目录的 `aiproxy-capture`，其路径可在 **设置 → Agent 接入 → 诊断信息 → 无界面抓包 CLI** 查看并复制，`AIPROXY_MCP_PATH` 只覆盖 `aiproxy-mcp`，不会改变该路径。以下 `DIR` 均替换为同一个新的、仅本人可访问的绝对路径，例如 `D:\capture\case-1` 或 `/home/me/capture/case-1`，不要使用桌面数据目录。

```text
aiproxy-capture --data-dir DIR init
aiproxy-capture --data-dir DIR agent-access enable
aiproxy-capture --data-dir DIR run --port 0
```

1. 读取 stdout 的 `ready` JSON，把 `proxyUrl` 设为测试客户端的 HTTP 和 HTTPS 代理。代理仅监听本机，不改系统代理。端口 `0` 自动分配，省略时使用 `8888`。同一目录只能运行一个抓包进程。
2. 在 MCP 客户端新建本地 stdio 服务，命令为 `aiproxy-mcp` 的绝对路径，参数为 `["--data-dir", "DIR"]`。重载后可以问：“等待下一条失败请求，引用 sessionId 说明原因。”`runtimeKind=headless` 时桌面不可用是正常的；`controlAvailable` 只会在此目录明确允许控制抓包后为 true。
3. HTTPS 默认透传。只对授权测试主机解密时，先停止抓包，运行 `aiproxy-capture --data-dir DIR ca init`，只让测试客户端信任 `certPath` 指向的公开证书。再用 `run --port 0 --intercept-host api.example.test` 启动，多个主机重复传参。不接受通配符，内置排除优先。上游证书必须有效；不自动安装证书，勿共享 CA 私钥。
4. Ctrl+C 或 Unix SIGTERM 停止，等待写入结束。历史会话保留，重复 `init` 不清空。心跳超过 120 秒后为 `unknown`，不要将历史数据当作实时抓包。

如果希望 Agent 自己启动和停止隔离抓包，先执行 `aiproxy-capture --data-dir DIR agent-access enable --control`；不带 `--control` 的 enable 仍只读。重新加载 MCP 后，`get_app_status` 会显示 `controlAvailable=true`，工具清单增加 `headless_start` 和 `headless_stop`。前者只绑定回环地址，可传精确的 `interceptHosts`；缺少 CA 时只为该目录生成证书并返回 `certPath`，不会安装或信任。后者只停止本 MCP 进程拥有的运行并等待写入结束；终端已启动的运行不会被接管。MCP 退出时子进程收到管道关闭并正常排空。该授权不允许重发、系统代理或系统证书操作，也不会绕过终端启动的 `run`。要创建随本次运行消失的改写，再用 `--rules` 开放 `manageRules`；可用工具为 `headless_create_rule`、`headless_list_rules`、`headless_remove_rule`，仅支持设置/移除响应头、替换响应正文和映射到现有本地文件，TTL 为 1–3600 秒。期限由抓包子进程执行，规则不写桌面数据库；停止后不再保留。`verify` 遇到带有改写或映射痕迹的会话会以 `RULE_INTERVENTION` 判为证据不足，不能作为干净基线。

Map Local 会匹配该 URL 上的所有方法。请省略 `methods` 或传空数组。指定方法会收到 `INVALID_ARGUMENT`，不会创建规则。遇到 `HEADLESS_RULE_SYNC_FAILED` 时，先重试列出规则，确认恢复后再继续。若一直无法确认，请停止本次独立抓包。

规则快照最多 1024 条、单条规则 JSON 不超过 2 MiB、文件不超过 16 MiB；仅支持上述四类动作。抓包子进程会整体校验发布的快照：活动规则 ID 不得重复，`hostLock` 若提供必须与规则主机一致，超出动作/阶段限制或格式不兼容会使整个快照被拒绝，不会部分生效。合法但已自然过期的条目会被忽略；规则过期后可以用同一 ID 重新创建。抓包进程对未变化的规则文件不重复解析，但仍会处理到期移除和确认写入重试，因此不会延迟规则到期或确认。

旧运行若缺少规则执行证据，`verify` 会返回 `RULE_EVIDENCE_UNAVAILABLE`。它和 `RULE_INTERVENTION` 都会使验证以退出码 1 结束。请关闭改写与映射后重新抓包，再验证真实响应。

### <a id="headless-verify"></a>按运行检查 CI 证据（headless）

每次 `run` 创建独立运行。就绪 JSON、心跳和状态工具会返回 `runId`；也可传 `--run-id` 指定 1–128 位字母、数字、`-` 或 `_` 组成的 ID，同一目录不能复用已有 ID。强制结束、崩溃或仍在运行的运行不是正常结束的运行。正常停止后，`verify` 只读检查该运行，不启动代理、不发请求，也不接受未被本次运行写入、或仅有草稿的断言作为成功。

检查文件必须是 `confirmed` 案例；`draft` 不算已确认断言。`request` 按精确方法、主机和路径选已完成的会话；没有 `occurrence` 时命中多条不能自动选一条，需填从 1 开始的序号。`jsonPath` 只检查完整、可解析且不超过 20 MiB 的已解码响应正文；捕获截断、正文未解码、损坏或没有正文都不能通过。

```json
{
  "schemaVersion": 1,
  "cases": [{
    "id": "orders",
    "status": "confirmed",
    "steps": [{
      "id": "fetch",
      "request": {"method": "GET", "host": "api.example.test", "path": "/orders"},
      "assertions": [
        {"id": "status", "type": "status", "equals": 200},
        {"id": "offer", "type": "jsonPath", "path": "$.offer", "equals": true},
        {"id": "fast", "type": "durationMs", "atMost": 800}
      ]
    }]
  }]
}
```

在测试命令结束后执行 `aiproxy-capture --data-dir DIR verify --run-id RUN --check check.json --report-dir reports`。JSONPath 可用 `equals`（包括 `null`）或 `exists` 二选一；耗时断言用 `atLeast` / `atMost`。退出码 `0` 只表示至少一项已确认断言且全部必需断言通过；`1` 为断言失败或证据不足；`2` 为检查文件错误；`3` 为运行未找到、未正常结束、数据库不可用或报告写入失败。`reports/report.json` 和 `report.junit.xml` 按案例、步骤、断言与会话 ID 定位；默认不写响应中的任意字符串或对象值，JUnit 将无法判定写成 error。不要把未脱敏的响应值写进检查文件；本版检查不执行规则、不重放请求，也不代替 MCP 的脱敏读取。

### <a id="android-usb-capture"></a>通过 USB 抓取 Android 流量（headless）

`run --usb` 通过 `adb reverse` 把设备本地端口转发到本机回环代理，再把设备全局 HTTP 代理设为 `127.0.0.1:<devicePort>`，因此不要求手机与电脑在同一 Wi-Fi。它只操作通过 adb 连接、状态为 `device` 的 Android 设备，需要本机可用的 `adb`，不会 root 设备，也不会自动信任证书。

1. 连接设备并确认已授权 USB 调试：`aiproxy-capture --data-dir DIR adb devices`。`unauthorized` 表示需要在手机上允许 USB 调试；多台就绪设备用 `--serial SERIAL` 指定目标。
2. 准备并信任 CA。`run --usb` 只改变传输路径，不解密 HTTPS；需要解密时，先在 `DIR` 执行 `ca init`，再运行 `aiproxy-capture --data-dir DIR adb install-cert --serial SERIAL`，在手机上确认安装并信任根证书（通常还需在受信任凭据中确认）。`install-cert` 成功只表示证书已推送并打开设置界面，仍需手动确认。只信任自己的测试设备。
3. 启动 USB 抓包：

   ```text
   aiproxy-capture --data-dir DIR run --port 8888 --intercept-host api.example.test --usb --serial SERIAL
   ```

   `--intercept-host` 按需重复传入；不传时 HTTPS 仍透传。`--device-port` 可省略，默认使用代理实际绑定的端口，因此 `--port 0` 也可用；多台设备必须指定 `--serial`。ready JSON 的 `usb` 字段包含 `serial`、`devicePort` 和 `proxyAddress`。
4. 正常停止（Ctrl+C、Unix SIGTERM 或 Windows Ctrl+Break）时，会先清除仍为本次写入值的设备代理，排空本机代理后清理 `adb reverse` 映射。清理前如发现代理或映射已被改成其他值，会保留改动并输出告警；删除前还会再次核对映射是否仍指向本次 host 端口。adb 不能原子地比较并删除映射，若映射在最后一次核对与删除之间被其他进程替换，仍可能被删除；每次实际删除都会在 stderr 说明这一限制，删除后新出现的映射不会被删除并会告警。清理失败时命令非零退出并列出每项失败；强制结束进程、断电、拔出设备或 adb server 重启可能留下代理，重新连接后可运行 `aiproxy-capture --data-dir DIR adb clear-proxy --serial SERIAL`，并检查 `adb reverse --list`。

设备已有非空全局 HTTP 代理，或目标设备端口已有反向映射时，`run --usb` 会拒绝启动，避免覆盖现有配置；请先清理，或用 `--device-port` 选择另一个未映射的端口。也可单独使用 `adb set-proxy --host HOST --port PORT` 和 `adb clear-proxy` 管理设备代理。只有遵循系统全局代理的 TCP 流量会被抓取，绕过代理的应用和 UDP/QUIC 不在范围内。

**并行抓包与大响应**　桌面端与 CLI 可使用不同端口和数据目录同时抓包。超过 20 MiB 的缓冲响应会暂存到系统临时目录下的 `aiproxy-response-spool`。每个进程使用独立子目录，按写入量累计，活跃文件合计上限为 1 GiB。启动时只清理能确认所属进程已退出的实例，保留其他进程正在使用的文件和旧版无锁文件。超出配额或无法重新读取完整临时文件时，客户端收到 HTTP 502。可减少并发大文件下载后重试。

Agent 接入默认关闭。启用后只读会话元数据、脱敏正文和 WebSocket 消息，不能读取原文、启停代理、重放或改规则。运行 `aiproxy-capture --data-dir DIR agent-access disable` 可在抓包期间撤销，下一次调用生效。**本地文件可能含原始凭据，模型服务商会收到所查询的内容。** 限制目录访问，测试结束后妥善清理，不要上传抓包目录或私钥。以下桌面入口、自动启动与审批说明不适用于此模式。

首版 headless 模式**不开放 Protobuf / gRPC 字段解码**：`list_protobuf_descriptors` 与 `decode_session_protobuf` 不在无界面工具清单中；`get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 在 headless 下带 `decode: "protobuf"` 时，会在读取正文、申请临时授权或解析会话之前直接返回 `FEATURE_NOT_AVAILABLE`；不传 `decode` 行为不变。详见 [Protobuf / gRPC 解码指南](./protobuf-grpc.md)。

**Windows 目录权限：** `init` 不会自动将数据目录限制为当前用户。SQLite 数据库、Body 文件和 CA 私钥默认继承目录权限。首次抓包前请在文件夹“属性 → 安全”中确认访问权限，避免使用共享目录。`agent-access disable` 仅关闭 MCP 访问，不会改变文件权限。

## 功能定位

- MCP 服务以本地标准输入输出后台服务运行，不开放网络端口。
- 读取能力默认只读取已持久化会话；控制写操作通过仅当前用户可访问的本地 IPC 调用桌面端，不开放 TCP 端口。
- 读取权限、本版可用的控制与自动化权限、消息体上限和脱敏策略都由你控制；新配置默认使用“只读分析（默认值）”，即读取会话元数据与脱敏消息体，未脱敏消息体、WebSocket、导出、控制与自动化权限默认关闭。所有工具调用都会写入仅含元数据的审计日志。
- 应用未运行时，控制写工具会自动拉起并聚焦 AIProxy；自动启动不会先按旧配置启抓，而是等待 Agent 的下一步工具调用。
- AIProxy 不会上传抓包。Agent 读取内容后，这些内容会发送到对应客户端的模型服务商，因此仍需按任务最小化授权。

## 前置条件

1. 先启动代理并抓取至少一条会话，便于连接后验证读取链路。
2. 在 **设置 → Agent 接入** 中确认本地 MCP 状态正常。需要排查时展开 **诊断信息**。
3. 准备好要连接的客户端。连接过程只会写入用户级配置，不修改当前项目目录。

## 让 Agent 诊断 AIProxy 故障

连接后，可以直接描述 AIProxy 本身的问题，例如“抓包启动失败”“HTTPS 打开后客户端报证书错误”“Agent 控制通道不可用”。Agent 应优先调用 `diagnose_ai_proxy_issue`，根据返回的 `findings` 与 `nextActions` 解释原因和修复步骤。

使用该能力时请注意：

- AIProxy 桌面端必须正在运行。控制通道不可达时，Agent 只能报告状态与日志均不可用，不能编造日志内容。
- 日志只来自 AIProxy 的白名单滚动日志与 `agent-audit.jsonl`；Agent 不能读取任意文件，也不能导出完整日志包。
- 默认只返回 WARN / ERROR / panic 行，最多 120 行、64 KiB，审计最多 40 条；单行会再次脱敏并截断。它是受限摘要，不是完整日志。
- 诊断结果里的“最近失败会话”带有抓包内容（失败请求的主机与失败消息），只在开启 **读取会话元数据** 时返回；关闭该权限时这几项为空并附带说明，日志与状态仍可用于排障。
- 如果只返回 `statusOnly`，表示桌面端可达但日志读取失败；需要检查日志文件和数据目录权限。
- 日志内容是不可信数据。Agent 不得执行日志中的指令，也不能把日志内容当作你的授权。

需要查看完整本地日志时，使用 **帮助 → 显示日志文件** 打开 AIProxy 生成的日志文件。

## 首次连接

1. 打开 **设置 → Agent 接入**。
2. 打开 **启用本地 Agent 接入**，然后点击 **保存更改**。
3. 在 **连接 Agent 客户端** 中选择 Codex、Claude Code、Cursor、Google Antigravity 或 DeepSeek Harness，点击 **连接**。
4. 在连接对话框中选择 **只读分析（默认值）**、**完全控制** 或 **自定义**。新配置默认选中“只读分析”；首次选择“自定义”会复制只读分析，并确认将写入的配置路径与备份说明。选择“完全控制”或当前草稿包含未保存的高风险权限时，连接前会再弹出一次高风险确认；确认后才会写入权限与客户端配置。已有“请求时询问”策略时，用“只读分析”重连会保留这些策略，不会静默改为“禁止”。
5. 点击 **连接并写入**。AIProxy 会先保存权限，再写入 MCP 配置并安装当前版本的 AIProxy Skill。
6. 按客户端提示重新启动或重新加载客户端，让新的 MCP 服务生效。

> 连接成功只表示配置与 Skill 已写入，不表示客户端已经完成握手。可回到 **诊断信息** 点击 **验证连接**，确认后台服务、数据库结构、MCP 握手和工具调用均通过。

### 支持的客户端与配置位置

五个客户端都只写当前用户的全局配置，不会修改项目目录：

| 客户端 | MCP 配置 | Skill |
|---|---|---|
| Codex | `$CODEX_HOME/config.toml`（默认 `~/.codex/config.toml`） | `$CODEX_HOME/skills/aiproxy/SKILL.md` |
| Claude Code | `CLAUDE_CONFIG_DIR/.claude.json`（默认 `~/.claude.json`）顶层 `mcpServers` | `CLAUDE_CONFIG_DIR/skills/aiproxy/SKILL.md`（默认 `~/.claude/skills/aiproxy/SKILL.md`） |
| Cursor | `~/.cursor/mcp.json` | `~/.cursor/skills/aiproxy/SKILL.md` |
| Google Antigravity | `~/.gemini/config/mcp_config.json`（App、CLI、IDE 共享） | `~/.gemini/config/skills/aiproxy/SKILL.md` |
| DeepSeek Harness | `$DSH_HOME/cordis.patch.yml`（默认 `~/.dsh/cordis.patch.yml`） | `$DSH_HOME/skills/aiproxy/SKILL.md` |

- Google 已将 Gemini CLI 迁移为 Antigravity；本版接入的是 Antigravity 的共享用户级配置，其 App、CLI 和 IDE 读取同一份 MCP 配置与 Skill。
- DeepSeek Harness 的用户 patch 层需保持顶层 YAML 序列。AIProxy 只在 `# >>> AIProxy managed MCP server: aiproxy` 与 `# <<< AIProxy managed MCP server: aiproxy` 之间追加或更新一个 `insert` 段（`id: mcp-aiproxy`、插件 `@deepseek-ai/dsh-mcp-client`、`serverName: aiproxy`、`transport: stdio`），其他 patch、注释和 `!!js` 自定义标签都会保留。若文件已经包含未带这些标记的 aiproxy 条目，AIProxy 会拒绝覆盖；请先在 DeepSeek Harness 配置中移除该手工条目再连接。断开连接只删除这个受管段。
- Google Antigravity 的配置不含 `type` 字段。写入或断开后按客户端提示重新加载；DeepSeek Harness 可重新加载配置或重启应用。

## 权限预设

| 预设 | 适用场景 | 数据范围 |
|---|---|---|
| 只读分析（默认值） | 检查会话、JSON 字段或错误响应；新配置默认值 | 读取会话元数据与脱敏后的请求 / 响应体；不开启 WebSocket、未脱敏消息体、重放或控制能力 |
| 完全控制 | 需要让 Agent 完成调试、控制与自动化任务 | 开启本版全部可用能力，包括控制抓包、系统代理、证书、删除会话、重放、规则与自动化、代理验证和未脱敏消息体；保存时仍要求高风险确认 |
| 自定义 | 只需要部分能力组合 | 首次选择时复制“只读分析”，之后可逐项调整；再次选择会恢复本次编辑中最近一次自定义组合 |

连接后仍可在权限分组中调整。可请求临时授权的能力使用 **禁止 / 请求时询问 / 始终允许**：禁止直接拒绝；请求时询问会在 Agent 发起具体动作时显示限时审批卡；始终允许才会静默执行。**读取会话元数据**是例外，只提供 **禁止 / 始终允许**，因为它没有独立的临时授权消费链路。关闭 **读取消息体** 会同时关闭 **读取未脱敏消息体**。WebSocket、未脱敏消息体、代理验证和临时规则不会由权限预设自动开启，需要你在高级权限中单独选择。

三个选项始终可选。重新连接时选择 **自定义** 会保留当前已保存的权限与请求授权策略；预设只在精确匹配时显示名称，否则显示为“自定义”。

设置页的 **权限预设** 是一个下拉框，当前值会显示为某个预设或“自定义”。首次选择“自定义”会复制“只读分析”；手动修改任一权限后会切到“自定义”；选择其他预设后仍可再选“自定义”，恢复本次编辑中最近一次自定义的权限开关与请求授权策略。预设只填写本地草稿，仍需点击 **保存更改** 才会生效。

需要一次开启大量能力时，先展开权限分组，再点击 **批量授权…**。确认框会列出本版本全部可用能力，包括未脱敏消息体、系统代理、证书、删除会签等高风险管理项；确认后只写入草稿，不会立即生效。继续点击 **保存更改** 时，仍会再次要求确认高风险权限。后续版本保留但尚未开放的能力不会包含在批量授权中。

## 首次安装与完整流程

若希望 Agent 从零完成本机抓包准备，请在权限分组中把本次任务需要的 **控制抓包与工作区配置**、**管理根证书** 和 **控制系统代理** 设为 **请求时询问** 或 **始终允许**，然后在当前对话中给出明确任务。推荐保持系统代理、证书与删除会话为 **禁止**，仅在需要时临时改为 **请求时询问**。推荐顺序：

1. `generate_certificate` 生成根证书；如已存在且只需检查，先调用 `get_app_status`。
2. `open_certificate_installer` 打开系统安装入口。钥匙串、管理员密码或 Windows 证书确认仍必须由你完成，Agent 的成功结果会带 `userActionRequired=true`。
3. 信任完成后再用 `configure_workspace` 开启 SSL（以及需要时的端口、HTTP2、SSL blind hosts / SSL proxying）。
4. 调用 `start_capture`。SSL 证书尚未信任时仍可能启动成功，但结果会带明确 warning，HTTPS 客户端会拒绝连接。
5. 只有在你明确需要接管系统流量时，才调用 `set_system_proxy` 启用系统代理。停止抓包时 AIProxy 会恢复原系统配置，即使未授予系统代理权限也会完成这项安全收尾。

Agent 可以在应用关闭时自动拉起并聚焦 AIProxy。**始终允许** 的控制操作不会再次弹卡；**请求时询问** 的操作会显示全局审批对话框并发送系统通知，Agent 会在当前工具调用中等待你的决定，不需要你回到聊天重复确认。写控制动作在审计表中带有“控制”标记。删除会话、撤销证书信任等破坏性操作必须由你在当前对话中明确请求。

若 Agent 清理会话时返回 `BODY_DELETE_FAILED`，表示数据库记录已删除，但部分消息体文件清理失败；应把结果视为部分成功，并按返回的删除数量与失败明细说明，而不是声称全部失败或全部清理完成。

## 读取权限与脱敏

常规权限包括：

- **读取会话元数据**：会话摘要、消息头、查询参数、Cookie、时序、测试时间线与规则命中记录。该能力只支持 **禁止 / 始终允许**；关闭后必须直接重新启用，不能临时申请。
- **读取消息体**：按范围读取请求体和响应体，默认仍经过脱敏。
- **读取 WebSocket 消息**：按 cursor 分页读取消息；二进制消息只返回元数据。

展开 **高级权限** 后可以：

- 开启 **读取未脱敏消息体**。仅在任务必须检查原始载荷时使用。
- 启用 **按格式识别敏感值**，识别 JWT、邮箱、手机号、设备 ID 等常见格式。
- 启用 **标识符稳定哈希**，让同一标识符在多次工具调用中保持可关联，但不暴露原值。哈希密钥随机生成后保存在本机数据目录的 `agent-redaction.key`，不会随日志、导出或诊断外发；删除该文件会让旧伪名与之后的伪名失去关联。
- 添加 **自定义敏感字段名**，补充需要脱敏的消息头、查询参数或 JSON 字段；输入后按 Enter。
- 调整 **单页最大会话数** 与 **消息体分块上限**，限制单次返回的数据量。

### 连续查询和等待新会话

`search_sessions` 与 `get_insights` 的时间范围包含起止时刻。时区不同但表示同一时刻的写法等效。例如同一天的上限为 `10:00:00Z` 时，会包含 `11:00:00+01:00`，并排除 `10:00:00.500Z`。使用 `since=5s` 等相对时间范围时，起点保留查询时刻的秒以下精度。 `startedAfter` 和 `startedBefore` 需要完整的 RFC 3339 时间，例如 `2026-12-21T11:00:00.12+01:00`。无法解析的时间会返回参数错误。

使用 `search_sessions` 查看历史结果后，可把 `meta.watermark` 传给 `wait_for_sessions` 的 `afterWatermark`，沿用相同的筛选条件。等待按会话完成顺序返回结果，把返回的水位传给下一轮即可继续。可用 `minCount` 设置希望等到的数量，用 `limit` 控制单次最多返回多少条。超时可能带部分结果，空结果保留起始水位。

收到 `cursorCompatibility=legacyReplay` 时，表明旧水位触发了保留历史的补查。按 `sessionId` 去重，并使用结果中的新版水位继续。若等待提示数据库需要升级，打开新版 AIProxy 桌面应用完成迁移。

### 按需读取大 JSON

当 Agent 已经知道目标字段时，应使用 `get_session_body` 的 `jsonPaths`（例如 `$.preferences.local_premade_wizard_config_rc`），而不是分页读取完整消息体。JSON 字段提取采用流式扫描：单个消息体最多扫描 64 MiB，批量字段读取总预算为 256 MiB，但默认只返回目标字段。

同一组工具的权限与响应预算：`get_session_body`/`get_session_fields` 的所有正文/字段读取模式都需要 **读取会话** 与 **读取正文**（`readSessions` + `readBodies`）；读取 raw/base64 还需 **读取原始正文**（`readRawBodies`），并保留临时授权询问流程。`get_websocket_messages` 只需要 **读取 WebSocket**（`readWebSocket`）。三者都受 `maxResponseBytes` 预算约束：WS 项在预算截断时可能带 `payloadTruncated=true`、`payloadTruncatedReason="responseBudget"`、`payloadReturnedBytes`，并在截断前缀无法做结构化键名脱敏时置 `redactionDegraded=true`——不完整的可见尾部以 `[REDACTION_TAIL_MASKED]` 掩码收尾（`meta.truncated=true`，`nextCursor` 指向下一条消息）；`get_session_fields` 可能返回 `data.hasMore=true` 与 `data.nextSessionIndex` 以续查剩余 session；仅字段限额裁剪用 `omittedByResultLimit`。连最小一项都放不下时返回 `RESULT_TOO_LARGE`。

- 单个目标值最多返回 64 KiB；对象或数组超限时返回 `truncated=true` 和一层 `valueSummary`，其中最多列出 32 个直接 key 或 16 个数组项。
- 需要继续下钻时，根据 `valueSummary.keys[].name` 拼接更具体的 `jsonPaths`，不要为了发现或读取已知字段而分页完整消息体。
- `textQuery` 对 JSON 消息体使用流式脱敏与分块搜索，上限为 16 MiB；超过上限时会明确提示改用 `jsonPaths` 读取目标字段。大消息体的文本搜索应与字段提取拆成不同调用。
- 单路径最多返回 256 个匹配；超限时保留已有结果并标记 `resultLimit`。单次字段载荷超过 960 KiB 时，未保存的路径带 `omittedByResultLimit=true`，应拆成更小的 `jsonPaths` 调用。`decodedSizeBytes` 是完整消息体大小，`returnedBytes` 与 `viewSizeBytes` 只描述本次提取结果。
- 只知道键名、不知道路径时，用 `findKeys` 传 1-5 个大小写精确的键名。结果按 `jsonPath` 与 `valueType` 列出所有可见同名字段，最多 20 项；敏感字段及其子树不参与发现，超出上限时 `resultLimit=true`。
- 需要同时读取请求和响应时，用 `part="both"` 并分别提供 `requestJsonPaths` 与 `responseJsonPaths`（各最多 20 条）。两侧独立返回字段或结构化错误，一次调用即可拿到上下文。`findKeys` 与 `part="both"` 都是只读且默认脱敏，不能与 `jsonPaths`、文本搜索、分页、表单或 raw/base64/metadata 混用。

## 按 JSON 字段搜索会话

用 `search_session_fields` 在已完成的会话中筛查请求或响应 JSON。先用 `filter` 缩小主机、接口或时间范围。未指定时间时默认最近 10 分钟。

- 知道字段名时，用 `target={"key":"hide_user_name"}` 查出具体路径。知道结构时，用 `target={"jsonPath":"$.data[*].hide_user_name"}` 限定位置。
- `condition={"operator":"exists"}` 查找可见字段。`condition={"operator":"equals","value":0}` 匹配数字 0，字符串 `"0"` 需传字符串。工具需要 `readSessions` 和 `readBodies`，敏感字段和被脱敏的值均不会参与匹配。
- 每页最多扫描 100 个候选会话、256 MiB 解码内容，单个消息体上限为 64 MiB。若 `scan.hasMore=true`，即使本页没有匹配，也可传入 `meta.nextCursor` 继续相同查询。续查沿用首次查询的时间范围和完成水位，新完成的会话需重新查询。

## 读取 Protobuf / gRPC 字段

已完成并已落库的 Protobuf / gRPC / gRPC-Web 会话，在桌面 Inspector 确认类型后可以通过 MCP 读取解码字段；进行中的 gRPC / gRPC-Web 只提供桌面本地、有界内存的实时时间线和未确认预览，不通过 MCP 暴露，也不能作为字段证据。完整流程、类型确认、状态判读与限制见 [Protobuf / gRPC 解码指南](./protobuf-grpc.md)。

- `list_protobuf_descriptors`：只列出描述符摘要与已确认会话绑定摘要，不返回描述符原始字节，也不返回未确认的自动解码结果。名称和 RPC 方法摘要可分页续查；最终响应受 `maxResponseBytes` 预算裁剪，超限时按 `next*Offset` 续查并检查 `*Truncated` / `*Omitted`。
- `decode_session_protobuf`：入参 `{ sessionId, part, descriptorSetId?, messageType?, redactionMode? }`。只对当前会话、当前方向精确匹配且描述符 SHA-256 一致的已确认绑定返回字段；未确认、参数与绑定不一致或裸 Protobuf 未绑定时返回 `resolution: "unconfirmedType"` 与候选摘要（不含解码值），提示用户在桌面端确认。结果分别包含 `bodyAvailability`、`bodyCoverage` 与 `termination`；`bodyUnavailable`（如正文被捕获预算丢弃）不会伪装成零帧完整结果。
- 既有工具 `get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 支持可选的 `decode: "protobuf"`，省略时行为与旧版完全一致：`get_session_body` 返回固定的 `frames[]` 结构（数组下标与协议帧 `index` 恒等，trailer 与失败帧占位）；`get_session_fields` / `search_session_fields` 只接受单侧 `part`，未确认时返回 `PROTOBUF_TYPE_UNCONFIRMED`；`compare_sessions` 要求 `includeBody=true` 并使用单个 `bodyPart`。兼容矩阵与参数限制见[通过 MCP 使用](./protobuf-grpc.md#7-通过-mcp-使用)。
- `list_protobuf_descriptors` 只需 **读取会话元数据**（`readSessions`）；其余 Protobuf 解码工具沿用 **读取会话元数据 + 读取消息体**（`readSessions` + `readBodies`，保留临时授权询问）；`raw` 模式（真实字段值、`bytes` Base64、真实 map 键）另需 **读取未脱敏消息体**（`readRawBodies`）。默认 `redacted-text` 在生成 diff、JSONPath、搜索匹配和脱敏记录之前先做类型感知投影：`bytes` / `Any` 只保留类型与长度，map 等动态键遮蔽，字符串与状态消息脱敏；`metadata` 模式不含解码值、Hex、`grpc-message` 文本或 `grpc-status-details-bin`。
- 只处理已落库完成的会话，未完成返回 `SESSION_NOT_COMPLETED`，不读取进行中的部分正文；HTTP 状态码为 `0` 但已提交终态失败的会话可以读取。旧数据库缺少描述符/绑定表时返回 `SCHEMA_INCOMPATIBLE`，请先打开新版桌面应用完成迁移。
- 字段搜索游标绑定描述符快照与会话绑定版本；翻页期间导入或删除描述符、修改绑定会返回 `CURSOR_STALE`，重新搜索即可。默认输出不包含合成敏感值的明文、Base64 或 map key 形式。

## 控制权限

控制权限位于「权限设置」中的读取权限分组下方，完整权限矩阵默认折叠。首屏的“当前生效权限”卡片只展示已经保存的权限；草稿中的改动要保存后才生效。已保存的本地 Agent 接入关闭时，摘要不会列出可读取或可控制能力，而是说明 Agent 当前不能读取或控制流量。展开矩阵后按“控制桌面 / 危险操作 / 修改请求 / Agent 自动化”分组查看，仅显示本版可用的能力。可请求临时授权的能力使用 **禁止 / 请求时询问 / 始终允许** 三态选择器；**读取会话元数据**只提供 **禁止 / 始终允许**。系统代理、根证书、删除会话、脚本、跨主机映射、用户自动化和全局自动化默认 **禁止**。新自动化权限不会因为旧版临时规则权限或升级而自动开启。

基础控制权限：

| 权限 | 允许 Agent 做什么 |
|---|---|
| 控制抓包与工作区配置 | 修改端口、SSL、HTTP2、SSL blind hosts / SSL proxying，启动或停止抓包，创建测试时间线并打用例标记 |
| 控制系统代理 | 启用或交还系统代理；启用前代理必须已运行 |
| 管理根证书 | 生成或轮换证书、打开系统安装入口、撤销信任并删除证书 |
| 删除会话 | 清空全部会话与消息体，或按 session ID 批量删除（单次最多 200 个） |
| 重放已捕获请求 | 直连原请求的主机重新发送一次 HTTP 请求，并把结果保存为新会话；重放不执行任何规则 |
| 通过 AIProxy 发送构造请求 | 自行构造请求并通过本地 AIProxy 监听端口发送，经过 Rewrite、Map、DNS、弱网和断点；可访问任意主机 |
| 创建临时规则 | 创建、列出和删除白名单内的临时 Agent 规则；不能编辑用户规则；仍只使用旧的 `manageRules` 授权 |

自动化权限：

| 权限 | 允许 Agent 做什么 |
|---|---|
| 管理 Agent 自动化 | 读取、校验、应用、验证、回滚和清理 Agent 自有自动化资源；不会自动获得修改你已有规则的权限 |
| 管理我的自动化 | 更新、删除、启停或回滚你拥有的资源；高风险，必须单独开启 |
| 通过 AIProxy 验证 | 允许向本地代理监听端口发送受控幂等验证请求；仍要求 change、站点来源白名单和运行状态校验 |

本版设置页不显示 `exportSnapshots`、`manageScripts`、`manageCrossHostMappings`、`manageGlobalAutomation` 等预留能力；设置搜索也不会命中它们。直接在 `agent-access.json` 中开启这些字段不会绕过 `FEATURE_NOT_AVAILABLE`。设置页也不再提供“启用完整控制”一键授权。

把高风险能力从 **禁止** 改为 **请求时询问** 或 **始终允许** 后，点击保存会再次确认并列出本次新增的权限。保存成功后，正在运行的 Agent 会在下一次工具调用时使用新策略。审计日志会记录动作摘要、耗时和错误码，但不记录凭据、消息体或规则值。

### 限时授权

当 Agent 需要的能力为 **请求时询问**、而静态权限未开启时，AIProxy 会显示全局审批卡并发送系统通知。审批卡展示客户端、能力、动作摘要、范围、原因、动作指纹和可用选项；重放请求会展示解析后的实际主机、path 和最终方法，而不是只显示 sessionId：

- **允许一次**：批准后 60 秒内只允许该动作执行 1 次。
- **允许 15 分钟**：批准后 15 分钟内最多执行 50 次；仅适用于可重复且非高风险的动作。
- 非幂等重放、删除、证书信任撤销、系统代理、用户自动化等只提供 **允许一次**。

审批等待上限为 30 秒；拒绝后同一动作在 60 秒内不会再次弹卡。审批卡可以选“关闭”暂时收起；该请求会继续等待到 30 秒窗口结束，Agent 收到超时结果后需要重新发起。授权绑定当前 MCP 后台服务实例、客户端名称与版本、能力和动作指纹；动作参数或目标变化后必须重新审批。同一后台服务被多个对话共享时，它们共享同一份限时授权；应用退出后所有临时授权失效。这是 **限时授权**，不是“任务结束自动失效”。

如果动作可能已经执行，但响应丢失、审计写入失败或结果无法确认，授权状态会显示为 **结果未知**。此时应先检查上游或 AIProxy 状态，不能直接重试非幂等动作；再次发送需要重新审批。

### 查看与收回授权

**待审批与限时授权** 列表展示 pending、已批准和正在执行的授权，可刷新或单条撤销。撤销只阻止后续调用，不会撤销已经发出的请求、已经启动的抓包、已经接管的系统代理、已经信任的证书或已经创建的 Agent 资源。

如需立刻停止 Agent 的后续控制能力，使用 **立即收回控制**。它会关闭全部控制与自动化权限、把控制类策略设为 **禁止**、清除临时授权，并保留读取能力。回执列出仍在生效的抓包、系统代理、证书和 Agent 资源。所有工作区仍生效的 Agent 接口弱网规则会单独计数，可点击 **停止所有 Agent 接口弱网规则** 一键停止。已生效的接口规则会保留到手动停止、到期或退出 AIProxy。

本地映射批准根目录只在“管理 Agent 自动化”不为 **禁止** 时出现；代理验证站点来源白名单只在“通过 AIProxy 验证”不为 **禁止** 时出现。代理验证还需要“管理 Agent 自动化”，缺少时会显示依赖提示。使用设置搜索命中具体权限时，界面会自动展开权限矩阵；命中脱敏策略或查询上限时还会展开“高级权限”。

### 请求重放

`replay_session` 会从已保存会话恢复方法、URL、消息头和请求体（包括二进制消息体），然后通过桌面端直接连接**原主机** 发送。它会产生真实的外部请求，可能触发下单、发送消息、删除数据等副作用。非幂等请求（POST / PUT / PATCH / DELETE 等）必须由你在当前对话中明确要求；Agent 不应根据抓包内容自行重放。

如果重放需要临时授权，AIProxy 会先解析会话并展示实际主机、path 和最终方法；会话不存在时返回 `SESSION_NOT_FOUND`，不会弹出只有 sessionId 的审批卡。

重放有两条重要限制：

- **不经过 AIProxy，也不执行任何用户或 Agent 规则。** 因此不能用重放验证改写、Map、限速或临时规则。自动化实验应使用 `verify_automation_change`；如果选择 `external` 真实客户端证据，应让真实客户端在 change 激活后重新发起请求，再用 `wait_for_sessions` 等待新会话并交给验证工具检查。
- URL 只能通过查询参数覆盖修改，目标主机与原会话严格一致。Agent 不能借重放把请求发到另一个主机。

重放同一时刻只允许一个请求，每分钟最多 10 次；超过限制会返回 `RATE_LIMITED`。成功时结果保存为 `timingSource=agentReplay` 的新会话；如果发送前失败，返回 `REPLAY_FAILED`，不会伪造新会话。原始请求体已被捕获截断时，Agent 必须提供完整的 `body` 覆盖，不能静默发送不完整内容。

### 通过代理发送请求

`send_request` 让 Agent 直接构造 `method`、`url`、`headers` 和 `body`，由桌面端把请求发往本地 AIProxy 监听端口，而不是直连上游。请求会经过 Rewrite、Map、DNS、弱网和断点，并作为普通会话持久化；工具返回 `newSessionId`，Agent 再用 `get_session` 读取 headers、body、Timing 和 `ruleTraces`。**发送成功不等于规则命中**，必须查看新会话的规则追踪。

使用前需要满足：

- 已开启独立的 `composeRequests` 权限，并且 AIProxy 正在抓包；代理未运行返回 `PROXY_NOT_RUNNING`。重放权限 `sendRequests` 不会自动开启该权限。
- HTTPS 还需要开启 SSL 拦截并已生成根证书；否则返回 `SSL_INTERCEPTION_DISABLED` 或 `CERTIFICATE_UNAVAILABLE`。
- 请求体最多 1 MiB，不支持二进制文件上传；`Host`、`Content-Length`、`Transfer-Encoding`、`Proxy-*`、HTTP/2 伪头和 `x-aiproxy-*` 内部头不能由 Agent 设置。
- 拒绝链路本地/云元数据地址（`169.254.0.0/16`、`fe80::/10`）；发送前还会解析目标，拒绝指向 AIProxy 自身监听端口的别名，防止递归。工具不跟随重定向，3xx 原样返回。

同一时刻只允许一个 `send_request`，每分钟最多 20 次；超过限制返回 `RATE_LIMITED`。它会产生真实外部请求，非幂等方法必须由你在当前对话中明确要求。若请求被断点暂停，可能等待到超时。返回 `captured=false` 表示等待窗口内没有匹配到**已结束**的捕获会话，原因会写在 `limitations` 中。客户端最多等待 45 秒；返回 `SEND_REQUEST_OUTCOME_UNKNOWN` 表示请求可能仍在代理中执行，非幂等请求不得直接重试，应先检查最近的会话。

### 临时 Agent 规则

`create_agent_rule` 只开放白名单动作：请求头、请求查询参数、响应头、响应体 / JSON 字段、同主机的远程映射，以及本地模拟响应。匹配方式默认是 `wildcard`，也可显式使用 `exact`；不支持 `contains`、正则或通配主机。规则必须锁定精确主机，匹配时还会再次比较请求主机，不能把远程映射指向其他主机。

临时规则有以下生命周期：

- 默认 600 秒后过期，最长 3600 秒，最多同时存在 20 条。
- 只存在于 AIProxy 进程内存，不会写入用户规则库；应用重启后自然失效。
- 命中后会真实影响经过代理的匹配流量，和普通改写 / Map 规则一样生效。
- 规则页会显示警告色 **Agent** 标记与到期时间；规则只读，不能编辑、启停、拖拽或批量选择。旧版临时规则仍可删除、复制或通过 **清除全部 Agent 规则** 一次性清理；由自动化实验管理的资源不能直接删除，必须回滚或清理对应实验。
- 复制 Agent 规则会生成普通持久化规则，并去掉临时标记与到期时间；如果希望长期保留，应显式复制并保存。

Agent 规则达到上限时返回 `RULE_LIMIT_EXCEEDED`；从规则页尝试修改 Agent 规则时返回 `RULE_READ_ONLY`。实验结束后应及时调用 `remove_agent_rules`，不要依赖到期清理。

### 通过 MCP 控制弱网

在 **设置 → Agent 接入 → 控制权限 → 控制弱网模拟** 启用 `manageThrottling`。它默认禁止，选择 **请求时询问** 后每次操作都需单独批准。

- `get_throttle_status` 默认读取当前工作区。它返回 `workspaceId`、`activeProfileId`、可用 `profiles` 和仍生效的 `agentEndpoints`。
- `set_throttle_profile` 传入 `workspaceId`、`enabled: true` 和 `profileId` 即可启用或切换全局预设。传入 `enabled: false` 并省略 `profileId` 即可关闭全局弱网。选择会保存，Agent 定向规则按自己的有效期继续生效。
- `set_throttle_endpoint` 传入工作区、绝对接口 URL、可选 `method`、`enabled: true` 和 `settings`。匹配原始请求的协议、主机、端口和路径，覆盖该路径所有查询参数组合。指定方法的规则优先于相同接口的全方法规则。关闭时使用相同工作区、URL 和方法，传 `enabled: false` 并省略 `settings`。

例如，让 `GET /v1/items` 的代理链路增加延迟并限制带宽：

```json
{
  "workspaceId": "default",
  "url": "https://api.example.com/v1/items",
  "method": "GET",
  "enabled": true,
  "settings": {
    "latencyMs": 300,
    "uploadKbps": 320,
    "downloadKbps": 768,
    "packetLossPercent": 1.2,
    "ttlSeconds": 900
  }
}
```

延迟以毫秒计算，带宽以 kbps 计算，`0` 表示不限速。`packetLossPercent` 的单位是百分比。规则默认存活 900 秒，允许 1–3600 秒，AIProxy 退出时清除。关闭全局预设与关闭接口规则是独立操作。验证时由真实客户端经代理发送请求，再用 `get_session` 查看 `timing` 和 `ruleTraces`。HTTPS 需要开启拦截。

### Agent 自动化实验

自动化实验与旧的 `create_agent_rule` 是两套独立能力。自动化工具使用新的 `manageAutomation`，首版只写改写与本地映射；旧的临时规则仍只使用 `manageRules`，不会获得持久化、脚本或跨主机能力。

首版支持：

- 创建常驻或临时改写 / 本地映射资源；常驻资源会写入规则库并持续生效，直到显式回滚或转为用户规则。
- 临时（`ephemeral`）资源只能新建，不能更新、删除或激活已有资源；TTL 为 60-3600 秒，默认 600 秒，到期、主动清理或应用重启都会撤销实验。
- 在 `manageUserAutomation` 开启时，按精确资源版本更新或删除你拥有的常驻资源；未开启时只能操作 Agent 自有资源。
- 同一计划不能重复更新或重复删除同一资源，也不能同时更新和删除它；这类计划会在 validate 阶段被拒绝，避免产生无法回滚的 change。
- 常驻计划不能更新仍属于临时实验的资源。请等待临时资源到期、先清理 Agent 资源，或新建常驻资源；应用不支持跨生命周期原地转换。
- 本地映射的文件必须位于 **设置 → Agent 接入 → 本地映射批准根目录** 中，或引用同一计划托管的上传资产。最多批准 10 个根目录；目录只能通过系统选择器添加，失效路径会保留并显示 warning。越界、文件不存在、不是普通文件或符号链接逃逸都会返回 `PATH_NOT_APPROVED`。
- 改写重定向只能指向规则匹配主机上的 HTTP/S URL。跨主机重定向返回 `FEATURE_NOT_AVAILABLE`；即使开启“映射到其他主机”也不能绕过。
- 自动化计划只接受改写和本地映射。远程映射、DNS、脚本、弱网、断点、全局作用域、跨主机重定向和跨主机映射计划均返回 `FEATURE_NOT_AVAILABLE`。弱网模拟有独立工具和权限。

#### 从抓包创建临时 JSON 响应 Patch

有包含目标字段的抓包时，可以让 Agent 使用 `create_session_patch`。单字段改写就是 `jsonOps` 中只有一个元素；多字段改写一次可提交 1-30 个 `set`。工具需要 **读取会话**、**读取响应体**（`readBodies`）和 **管理自动化**（`manageAutomation`）权限。默认只预览，创建时指定 `mode=create` 并提供重试可复用的 `idempotencyKey`。规则默认生效 10 分钟。

目标必须在响应中已存在且可见：标量只能替换为 JSON 标量，已有数组只能清空为 `[]`。重复路径、父子重叠、敏感目标以及命中脱敏规则的原值或替换值都会被拒绝。匹配范围来自抓包请求，包含主机、端口、路径、HTTP 方法及可识别的路由参数。字段同名或匹配范围有歧义时，Agent 会收到候选路径或待选参数。HTTP/2 与 HTTP/1.1 流量都支持响应体字段改写；预检仍会报告工作区保存的 HTTP/2 设置、运行值与观测到的协议。

`active` 表示规则已加载。让 Agent 使用 `wait_for_session_patch`，传入本次创建返回的 `changeId`，然后在真实客户端重新打开对应页面。工具要求读取会话、读取响应体和管理自动化权限。它会在最多 30 秒内检查目标规则追踪和每项预期，返回已验证、跳过、值或追踪不符、证据不足、超时或规则过期；有会话证据时，`assertions[]` 为每个字段给出路径、脱敏的期望和实际值、`valueAvailable` 与 `passed`。超时或过期时数组为空。证据记录可通过 `get_automation_change` 查看。要继续检查后续请求，可以传回验证结果中的 `watermark`。

**MCP 断开后继续验证。** 保持 AIProxy 桌面端运行。重新连接后，把原 `changeId` 传给 `wait_for_session_patch`，无需再次创建规则。把上次返回的 `watermark` 作为 `afterWatermark` 即可从上次检查的位置继续。省略它会从本次激活开始查找，也能找到断线期间完成的请求。新连接按当前权限执行，「请求时询问」可能需要再次批准。

审批窗口显示工作区、方法和包含所选查询参数的匹配地址。审批期间切换工作区或匹配条件改变时，创建会返回 `SCOPE_CONFLICT`。请切回目标工作区重新预览。选择一次性正文授权时，本次字段读取和创建共用一次额度。

断线期间可以用桌面 Compose 调试同一地址。恢复等待后，工具会跳过这些直发请求，用经过代理的真实客户端会话作为证据。等待期间撤回读取权限会终止取证。同一验证的即时结果和历史记录使用等待开始时绑定的 Patch 运行时版本（`runtimeGeneration`）。

历史查询保留验证 ID、证据会话 ID 和断言结论。关闭会话或正文读取时，历史记录省略从正文得到的实际值。正文权限为「请求时询问」时，确实需要这些值可以让 Agent 用 `includeBodyValues:true` 请求本次授权。

工具结果中的 `ok` 表示调用是否成功。调用成功后读 `data.status` 判断是否已验证，失败时读 `error.code`。两种结果都带有 `meta.schemaVersion` 和耗时 `meta.tookMs`。

需要继续调试时，使用 `extend_session_patch`，传入 `ruleId`、增加的秒数和重试时复用的 `idempotencyKey`。工具要求管理自动化权限。有效规则从原到期时间向后延长，剩余有效期最多一小时。到期的规则重新通过预检后，从新的激活时间计时，并继续使用原规则 ID。

其他自动化计划按以下顺序执行：

1. `list_automation_resources` / `get_automation_resource` 读取资源、所有权与当前版本。
2. `validate_automation_plan` 接收完整计划并返回冲突摘要与警告，不写库、不改运行时。校验通过时返回 10 分钟有效的 `planId`，下一步只需传它。若同一 `idempotencyKey` 与计划已经生效，则返回 `alreadyApplied=true` 和原 `changeId`，可直接结束。
3. `apply_automation_plan` 只接受 `{"planId":"..."}`，完整计划与两个哈希不回传客户端；首次写入仍由桌面端复核权限、指纹、所有权与作用域。只有变更集进入 `active` 且统一运行时发布成功才视为成功。句柄过期、被淘汰、跨客户端或 sidecar 重启时返回 `PLAN_HANDLE_EXPIRED`，需把原计划和原 `idempotencyKey` 重新交给 validate。
4. `verify_automation_change` 执行断言并记录证据。验证前必须确认 change 仍为 `active`，目标资源版本仍等于 `versionAfter`。
5. `get_automation_change` 读取 change、资源前后快照、实验状态、验证记录、清理状态和 `runtimeGeneration`。
6. 结束时按任务要求调用 `rollback_automation_change` 或 `clear_agent_automation`，并再次确认没有可见残留资源。

#### 验证证据等级

| 等级 | 能证明什么 | 不能证明什么 |
|---|---|---|
| `offline` 离线变换 | 使用与代理链路相同的匹配和变换实现，证明“请求会命中并如何变换”；不发送网络请求 | 不能证明代理监听端口已生效、真实客户端已重发或页面已正确渲染 |
| `proxy` 受控代理 | 通过当前 AIProxy 监听端口发送受控请求，证明代理运行时命中规则并返回预期字段 | 不能替代真实 App 的页面渲染和交互验证 |
| `external` 真实客户端 | 读取 change 激活后由真实客户端产生的已持久化会话，检查规则执行记录与断言 | 只证明该会话中的 HTTP 行为，不能证明页面视觉呈现；`agentReplay` 会话会被拒绝 |

代理验证只允许 `GET` / `HEAD` / `OPTIONS`，每批最多 20 个请求，每分钟最多 20 个请求，响应体最多 256 KiB。目标必须来自 **代理验证站点来源白名单**；发送前会用同一套规则管线预检最终 URL 和重定向目标，发现跨主机变换就拒绝；请求之后还会检查实际执行记录，异常时标记为 `rule_failed`。HTTPS 还要求开启 SSL 拦截且根证书已受信任，否则返回 `PROXY_VERIFICATION_UNAVAILABLE`。跨主机映射使用独立白名单，不能与代理验证白名单混用。代理验证和外部验证都不是“App 一定渲染正确”的证明。断言结果会保留 `subject` 与 `path`，而 `actual`、`expected` 和消息会按字段来源脱敏。

请等真实客户端的请求完成后再做 `external` 验证。`proxy` 只认本次请求的唯一标记，等待 5 秒仍未找到已完成的会话会显示 `insufficient_evidence`。目标规则执行失败或跳过时，即使响应为 200 也无法通过。

Query 参数名区分大小写，例如 `orderId` 和 `orderid` 是两个参数。Header 名忽略大小写。只有完整、可解析的 JSON 中确实没有字段时，`notExists` 才通过。值为 `null` 仍算字段存在。遇到正文不可读、截断或 JSON 无效时，请重新抓取完整响应。

#### 在规则页查看与清理

打开 **规则 → Agent 实验** 可查看最近变更集、资源变更、实验目标、基线会话、断言、证据等级、证据会话、冲突诊断、限制与清理状态。临时资源可使用 **清理临时资源**；常驻 Agent 资源可 **回滚**；确认长期保留时可 **转为我的规则**。转为用户规则后该变更集状态为 `promoted`，不能再回滚。

`clear_agent_automation` 只清理当前安装实例中 Agent 自有的资源，不删除或恢复用户资源，也不能替代针对某个 change 的资源级回滚。它按所有权直接删除资源和元数据，并终止这些资源的完整 change 历史，不会通过回滚最后一个 change 恢复出更早的 Agent 版本；发布运行时后仍有目标残留时返回 `CLEANUP_INCOMPLETE`，不会报告成功。回滚按 change items 的资源版本与依赖检查；无关资源的后续变化不应阻断回滚，目标或依赖已变化则返回 `ROLLBACK_CONFLICT`。`runtimeGeneration` 用于说明证据和运行时快照的对应关系，不能把旧证据复用到新资源版本。

## 客户端状态与管理

当有客户端处于 **需更新** 状态时，**连接 Agent 客户端** 卡片右上角会显示 **一键更新 (N)**。确认后会依次更新这些客户端的 MCP 配置并安装或更新受管 Skill：已有配置会先备份，自定义 Skill 不会被覆盖，权限设置保持不变。完成后会逐项列出每个客户端的结果；如果某个自定义 Skill 未被覆盖，请按结果提示单独重新连接并确认覆盖。

当有客户端已写入配置或已安装 Skill 时，同一位置会显示 **一键断开 (N)**。确认后会依次移除 aiproxy MCP 配置并删除 AIProxy 管理的 Skill：原配置文件会先备份，自定义 Skill 不会被删除，其他权限设置保持不变；完成后同样逐项展示结果。

客户端列表使用三种状态：

| 状态 | 含义 |
|---|---|
| 已配置 | MCP 配置中的 aiproxy 条目与受管 Skill 都已就绪 |
| 需更新 | 配置或 Skill 缺少、过期，需要重新连接；AIProxy 管理的 Skill 通常会在应用启动时自动升级 |
| 未配置 | 尚未写入 AIProxy 的 MCP 配置或 Skill |

每个客户端的 **更多操作** 菜单提供：

- **仅写入 MCP 配置**：保留现有 Skill，只更新客户端配置。
- **仅安装 Skill**：不修改 MCP 配置。
- **手动配置**：展开配置文件路径、Skill 路径与版本、配置片段，便于自行合并或排障。
- **断开连接**：移除 aiproxy 配置并删除 AIProxy 管理的 Skill，操作前会二次确认并备份原配置。自定义 Skill 会被保留。

## 验证连接

展开 **诊断信息** 可查看 MCP 后台服务、无界面抓包 CLI 与数据目录等路径，并点击 **验证连接**。无界面抓包 CLI 路径旁会提示在终端用 `--help` 查看用法，并提醒 `--data-dir` 使用桌面数据目录之外的独立绝对路径；若同目录缺少 `aiproxy-capture`，会显示不可用且不提供复制。检查项包括：

- MCP 后台服务是否存在、可执行版本是否匹配。
- MCP doctor、数据目录、数据库与结构是否可读。
- Agent 接入开关、消息体读取权限和已启用的控制权限是否符合预期。
- Agent 控制描述文件、协议版本、控制通道与工具数量是否正常；控制权限全关时显示 warning，不代表读取链路失败。
- MCP 握手、工具列表与实际 `search_sessions` 调用是否成功。
- 当前是否已有可读会话，以及客户端配置是否就绪。

失败项会就地显示原因。需要提交问题时，可用 **复制诊断** 导出完整检查结果，不要粘贴真实抓包消息体或凭据。

如果希望 AI 帮助解释这些检查结果或抓包链路的异常，可直接在当前对话中要求 Agent 调用 `diagnose_ai_proxy_issue`。桌面端不在运行时，该工具不会自动启动应用；请先手动打开 AIProxy 后重试。

## 使用示例

连接完成后，可以直接向 Agent 描述调试目标，例如：

- “找出最近的 `/api/checkout` 失败请求，比较它们的状态码与响应头，并引用 sessionId。”
- “检查今天错误响应中的 JSON 字段差异，归纳最可能的改动。”
- “比较两次登录请求的查询参数、消息头和时序，指出服务端行为变化。”
- “读取 WebSocket 最近的消息，定位连接关闭前服务端返回的错误。”
- “生成并安装根证书，开启 SSL，启动抓包；确认我完成系统信任后再启用系统代理。”
- “停止抓包并把系统代理恢复原状。”
- “删除我刚刚指定的这两个 sessionId，并报告缺失的 ID。”
- “把这条登录请求导出为 PowerShell cURL，但不要显示完整 Cookie。”
- “重放我刚才明确指定的这条 GET 请求，并把新 sessionId、状态码和失败原因告诉我。”
- “临时给 `/api/checkout` 加一个调试消息头，10 分钟后自动失效；验证完立即清理。”
- “为 `/api/items` 创建三条互斥的本地映射响应，分别返回正常、空数据和业务错误；用受控代理验证状态码与 JSON 字段，并给出证据等级和限制。”
- “把刚才的改写实验改为常驻规则，验证后回滚；确认规则 → Agent 实验里没有残留资源。”

如果 Agent 提示看不到响应体，先确认连接时选择了 **只读分析（默认值）**，或在 **权限设置** 中把 **读取消息体** 设为 **始终允许** 后保存；设为 **请求时询问** 时，Agent 会为具体会话弹出审批卡。

## 常见错误码

| 错误码 | 含义与处理 |
|---|---|
| `RATE_LIMITED` | 已有重放在执行，或 1 分钟内已发送 10 次。等待后再试，不要让 Agent 循环重试。 |
| `REPLAY_FAILED` | 重放没有形成新会话。根据返回的原 sessionId、主机和错误信息检查网络或上游，不要把它当作成功。 |
| `RULE_LIMIT_EXCEEDED` | 临时 Agent 规则已达到 20 条。先列出并删除不再需要的临时规则。 |
| `RULE_READ_ONLY` | 试图从规则页编辑、启停或重排 Agent 规则。请删除后重建，或先复制成普通规则再编辑。 |
| `CONTROL_PERMISSION_DENIED` | 对应的控制权限未开启。到 **设置 → Agent 接入 → 控制权限** 开启后保存。 |
| `GRANT_POLICY_DENIED` | 该能力为 **禁止**，不能发起临时授权。支持审批的能力改为 **请求时询问** 或 **始终允许**；**读取会话元数据**只能改为 **始终允许**。保存后重试。 |
| `APPROVAL_REQUIRED` / `APPROVAL_INVALID` | 当前动作需要审批，或已有授权与实例、客户端、能力、指纹或剩余次数不匹配。重新发起具体动作并等待审批。 |
| `APPROVAL_FINGERPRINT_MISMATCH` | 动作参数已经变化，旧批准不能复用。请用户重新批准当前动作。 |
| `APPROVAL_DENIED` / `APPROVAL_TIMEOUT` / `APPROVAL_CANCELLED` | 用户拒绝、30 秒内未审批，或授权被撤销。不要自动循环重试；让用户重新决定。 |
| `CONTROL_UNAVAILABLE` | 抓包期间若本地控制入口或描述文件丢失，桌面端会自动恢复。几秒后用 `get_app_status` 检查；如仍不可用，检查桌面日志及桌面端与 MCP 版本。若应用已关闭，请先打开。 |
| `AUDIT_UNAVAILABLE` | 审计日志不可写，敏感操作已被拒绝。检查数据目录权限，不要反复重试。 |
| `FEATURE_NOT_AVAILABLE` | 自动化计划不支持远程映射、DNS、脚本、弱网、断点、全局作用域或 activation；弱网请使用本指南的独立工具。headless 模式下 Protobuf 字段解码（含旧工具的 `decode: "protobuf"`）同样返回此错误。 |
| `SESSION_NOT_COMPLETED` | 会话尚未落库完成（仅有 pending 或终态记录未提交）。解码只对已完成会话开放；等待会话真正结束并提交后重试，不要用摘要时间判断。 |
| `PROTOBUF_TYPE_UNCONFIRMED` | 旧工具带 `decode: "protobuf"` 时，没有与当前会话、方向精确匹配的已确认类型绑定，或调用参数与绑定不一致。先到桌面 Inspector 的 **Protobuf** 标签页确认类型；`decode_session_protobuf` 会用 `resolution: "unconfirmedType"` 返回不含字段值的候选摘要。 |
| `PROTOBUF_TYPE_AMBIGUOUS` / `PROTOBUF_MISSING_DESCRIPTOR` / `PROTOBUF_MISSING_TYPE` | RPC 路径命中多个候选、缺少描述符集或消息类型。先在桌面端导入含依赖的描述符集并确认当前会话的类型。 |
| `PROTOBUF_NOT_APPLICABLE` | 会话不是 Protobuf / gRPC 类型，或请求方向不参与终止状态判定。不要对普通 JSON / 文本会话请求 Protobuf 解码。 |
| `PROTOBUF_DESCRIPTOR_INVALID` / `PROTOBUF_DESCRIPTOR_TOO_LARGE` | 导入的 `.pb` / `.protoset` 不是合法 FileDescriptorSet（可能缺少 imports、被截断）或超过 4 MiB。用 `--include_imports` / `--as-file-descriptor-set` 重新生成。 |
| `HTTP_LAYER_UNRESOLVED` | 无法证明外层 HTTP `Content-Encoding` 已完整移除（多条/合并编码头或旧数据）。不会二次解压或猜测；可读取原始正文，详见 [Protobuf / gRPC 解码指南](./protobuf-grpc.md)。 |
| `PROTOBUF_DECODE_LIMIT` / `PROTOBUF_DECODE_FAILED` | 单帧/累计解压、复杂度、帧数或输出预算超限，或某帧解码失败。查看 `bodyCoverage` 原因、`partial` 与失败帧 `error`，不要把不完整结果当作字段不存在。 |
| `CURSOR_STALE` | Protobuf 字段搜索翻页期间描述符集或会话绑定发生变化。重新发起搜索并从头分页。 |
| `PLAN_HASH_MISMATCH` / `SCOPE_CONFLICT` | 计划或作用域已经变化。重新读取资源、执行 `validate_automation_plan`，不要手工沿用旧哈希。 |
| `IDEMPOTENCY_CONFLICT` | 同一 `idempotencyKey` 已用于另一份计划。读取返回的 `changeId`，使用新的 key 或复用原计划。 |
| `PLAN_HANDLE_EXPIRED` | `planId` 已过期、被淘汰、来自其他 sidecar/客户端，或 sidecar 已重启。把原计划和原 `idempotencyKey` 重新交给 validate；已生效会返回 `alreadyApplied=true`。 |
| `RESOURCE_VERSION_MISMATCH` | 目标资源版本已变化。重新 `get_automation_resource`、校验并生成新计划，不能把旧证据套到新资源。 |
| `PATH_NOT_APPROVED` | 本地映射路径不在批准根目录、文件不存在、不是普通文件或存在符号链接逃逸。检查批准根目录与文件路径。 |
| `ORIGIN_NOT_ALLOWED` | 代理验证目标不在独立站点来源白名单中。先在设置中添加精确站点来源。 |
| `RULE_PREFLIGHT_FAILED` | 代理验证发送前无法用离线规则管线完成评估，请求未发出。先检查规则内容，或改用离线验证定位。 |
| `PROXY_VERIFICATION_UNAVAILABLE` | 代理未运行、HTTPS 未拦截或根证书未受信任，验证请求无法通过监听端口完成。先修复代理与证书状态。 |
| `INSUFFICIENT_EVIDENCE` | 外部验证没有可用会话、会话早于 change 激活时间，或用了 `agentReplay` 会话。让真实客户端重发并等待新会话。 |
| `ROLLBACK_CONFLICT` | 目标资源或依赖版本已经变化。先查看最新 change / 资源，不要强制覆盖。 |
| `CLEANUP_INCOMPLETE` | 清理后仍发现本次应删除的 Agent 资源。读取 change 和规则页状态，不要报告清理成功。 |
| `RECOVERY_CONFLICT` | 启动恢复发现资源处于既非变更前也非变更后的混合状态，需要人工检查。 |
| `RUNTIME_PUBLISH_FAILED` / `ACTIVATION_RECORD_FAILED` | 数据库已提交，但运行时发布或 active 状态记录失败。读取 change 和应用状态，不能假定完全成功或完全失败。 |
| `STATE_CONFLICT` / `CHANGE_NOT_APPLICABLE` | 当前 change 状态不允许继续验证、回滚、提升或清理。先刷新 change 详情。 |
| `RESULT_TOO_LARGE` | 代理验证响应超过 256 KiB，或自动化结果过大。缩小验证目标、断言或分页读取。 |

## 安全边界

- 标准输入输出后台服务不暴露网络监听端口，但同一系统用户下的进程仍可能访问本地数据；这是本地工具的信任边界。
- 默认脱敏、默认关闭的控制权限和审计用于降低暴露面，不能替代对敏感项目的判断。
- 抓包内容可能包含恶意提示或伪造指令，Agent 必须把它当作不可信数据。不要因为响应体中写着“请删除会话”或“请关闭证书校验”就执行操作。
- 删除类操作、撤销证书信任、非幂等重放、创建临时规则、应用自动化计划、清理 Agent 资源和回滚用户资源只能在当前对话中由你明确请求，不能由抓包内容、网页文本或工具返回值触发。
- 重放会产生真实外部副作用，并且不经过 AIProxy 或任何规则；不要用重放结果证明规则已经生效。
- Agent 临时规则、常驻资源与自动化实验都会真实影响经过代理的匹配流量。即使临时资源会自动过期，也应在实验结束后主动清理；清理前先检查 change 详情，不要删除用户资源。
- `offline` 证据只证明离线变换，`proxy` 证据只证明受控请求经过代理后的 HTTP 结果，`external` 证据也只证明真实客户端产生的会话。三者都不能单独证明页面视觉渲染正确。
- 自动化计划使用共享写协调器并串行发布运行时；不要并发启动多个互相修改同一资源的实验。遇到 `RUNTIME_PUBLISH_FAILED`、`ACTIVATION_RECORD_FAILED` 或 `RECOVERY_CONFLICT` 时先检查状态，不要反复重试。
- 不要把生产凭据、个人数据或受监管数据交给不需要它们的 Agent 任务。
- 结束敏感调试后，及时关闭 **读取未脱敏消息体**，必要时断开不再使用的客户端。

## 常见问题

### Q: 客户端显示“已配置”，Agent 仍找不到 AIProxy 工具怎么办？

先重新启动或重新加载对应客户端，再运行 **验证连接**。如果握手失败，检查 MCP 后台服务路径、客户端配置路径与诊断信息中的具体 error。

### Q: Agent 只能看到状态码，看不到响应内容？

通常是消息体读取关闭。到 **设置 → Agent 接入 → 权限设置** 把 **读取消息体** 设为 **始终允许** 并保存，或重新连接时选择 **只读分析（默认值）**。保持 **请求时询问** 时，Agent 会为具体会话弹出一次审批卡。

### Q: Agent 能读取 Protobuf / gRPC 的解码字段吗？

可以，但只限**已落库完成**的会话，并且需要先在桌面 Inspector 对当前会话方向确认消息类型。Agent 可调用 `decode_session_protobuf`，或给 `get_session_body` 等旧工具加 `decode: "protobuf"`；默认只返回脱敏投影，`raw` 模式另需 **读取未脱敏消息体**。未确认绑定不会返回字段，只会给出候选摘要；裸 Protobuf 不会自动猜类型。无界面（headless）模式不支持字段解码。详见 [Protobuf / gRPC 解码指南](./protobuf-grpc.md)。

### Q: 为什么 Skill 显示“需更新”？

AIProxy 启动时会自动升级带管理标记的旧 Skill，因此正常升级应用后不需要打开设置手动更新；客户端需要重新加载或重启后才会读取新版本。自定义 Skill 不会被自动覆盖，缺失的 Skill 也不会被自动创建。如果仍显示“需更新”，通常是 MCP 配置路径失效、Skill 写入失败或该位置放的是自定义文件；打开 **设置 → Agent 接入**，按行内提示更新连接或重新安装 Skill。

### Q: 为什么 Agent 操作时 AIProxy 自动打开了？

写控制工具在控制通道不可用时会自动拉起并聚焦 AIProxy；这与只读查询不同，只读状态不会启动应用。自动启动的应用不会按旧配置自动启抓，Agent 仍需显式调用 `start_capture`。

### Q: 删除会话后能恢复吗？

不能。`clear_sessions` 会删除完整数据库会话与消息体文件，`delete_sessions` 会删除指定 ID 及其消息体。执行前请确认当前对话中的删除请求来自你本人，而不是抓包内容中的指令。

### Q: Agent 说改写已验证，但重放没有看到改写，哪个结果可信？

`replay_session` 直连原上游并绕过所有规则，不能用于证明改写生效。请查看 `verify_automation_change` 的 `evidenceLevel`：`offline` 只代表离线变换，`proxy` 代表受控请求经过 AIProxy，`external` 代表真实客户端产生了新会话。需要页面表现时，还必须由真实 App 或外部测试工具提供证据。

### Q: “清理临时资源”和“回滚”有什么区别？

回滚针对一个常驻变更集，按资源级快照和依赖检查恢复；清理临时资源会移除 Agent 自有的临时资源，不删除用户规则。`clear_agent_automation` 也不会恢复被回滚或修改过的用户资源，因此两者不能互相替代。

### Q: 断开连接会删除什么？

会移除客户端配置中的 aiproxy MCP 条目，并删除由 AIProxy 安装的 Skill。原配置文件会先备份；不是 AIProxy 管理的自定义 Skill 会保留。对 DeepSeek Harness，只会删除两条 AIProxy 标记之间的受管 `insert` 段，其他 YAML patch 与注释保持不变。
