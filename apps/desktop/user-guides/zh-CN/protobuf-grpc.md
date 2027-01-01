# Protobuf / gRPC 解码使用指南

AIProxy 可以把已捕获的 Protobuf、gRPC 与 gRPC-Web 正文从二进制还原成可读字段：在会话 Inspector 中按帧查看字段与 gRPC 终止状态，也可以让 Agent 通过 MCP 读取已确认类型的解码结果。解码是按需生成的派生视图，不会改写原始抓包正文、HAR 原始内容，也不会改变 Rewrite、脚本或普通 Inspector 看到的字节。

## 适用范围与边界

- **已完成的会话使用离线字段解码**。请求或响应还在进行、终态尚未提交时不会发起离线字段解码；已打开的 Inspector 会在该会话的完成记录提交后自动启用并刷新。完成判定只认数据库中的完成记录，不看摘要时间；HTTP 状态码仍是 `0` 但已提交终态失败的会话同样可以解码。进行中的 gRPC / gRPC-Web 会话改为显示[实时帧时间线](#进行中的-grpc--grpc-web-会话实时时间线)。
- 支持原始 Protobuf（`application/x-protobuf`、`application/protobuf`、`application/vnd.google.protobuf`）、native gRPC（`application/grpc`、`application/grpc+proto`）和 gRPC-Web（二进制的 `application/grpc-web[+proto]` 与文本的 `application/grpc-web-text[+proto]`）；native gRPC 与 gRPC-Web 的流式会话可以在进行中查看实时时间线，完成后继续离线解码。
- **实时时间线只读、短暂且有界**。它观察已到达的帧，不做双向流注入、Protobuf 字段改写或会话历史持久化；具体范围见下方的实时时间线说明。
- **主动 gRPC 请求**：在 [构造请求的 gRPC 模式](./compose.md#grpc-请求) 中可用同一全局描述符库直接发起 HTTP/2 gRPC 一元、服务端流、客户端流和双向流调用，编辑 Protobuf JSON 与 metadata，半关闭、取消并逐条查看响应。它是本地直连测试调用，不经过抓包/规则，不写入会话，也不进入 MCP / AI / HAR。
- 描述符集来源支持 `protoc` / `buf` 生成的二进制 **FileDescriptorSet**（`.pb` / `.protoset`），也支持桌面端直接导入本地 **`.proto` 根文件**并由内置 `protox` 编译。`.proto` 的 imports 必须位于所选根文件所在目录内（可含子目录）；`google/protobuf/*.proto` 等内置 well-known 类型可直接引用。
- 首版只做**会话级类型确认**，不做端点级、全局或跨会话的类型映射。
- 不支持 Protobuf 字段改写、脚本注入、gRPC 服务端反射或 WebSocket 二进制 Protobuf 解码；也不支持编辑/同步 `.proto` 源文件、自定义 include 路径或远程拉取依赖；没有新增独立的命令行写入工具。
- 独立抓包（headless）模式不开放字段解码，详见[通过 MCP 使用](#7-通过-mcp-使用)。

## 1. 准备并导入描述符集

描述符集必须包含消息用到的全部依赖类型（例如 `google/protobuf/timestamp.proto` 等导入文件）。用 `protoc` 时加 `--include_imports`：

```bash
protoc --include_imports \
  --descriptor_set_out=service.pb \
  -I proto proto/service.proto
```

用 `buf` 时，在模块根目录执行；`buf build` 默认包含依赖，`--as-file-descriptor-set` 输出 AIProxy 读取的 FileDescriptorSet：

```bash
buf build --as-file-descriptor-set -o service.protoset
```

> 若你的 `buf` 版本不认识 `--as-file-descriptor-set`，请升级 `buf` 或改用上面的 `protoc` 命令。文本格式的描述符和未包含依赖的 descriptor set 不能直接导入；`.proto` 源码请使用下面的专门入口。

**直接导入 `.proto` 源文件**：无需预先安装 `protoc`，在描述符集对话框点击 **导入 .proto 源码**（Compose 的 gRPC 模式也提供同样入口），选择一个本地根 `.proto` 文件即可。AIProxy 使用内置 `protox` 在本地编译并解析 imports：

- 所有被导入文件必须位于所选根文件所在目录内（允许子目录，例如 `import "common/types.proto"`）；不支持 `..` 越出根目录、绝对路径或符号链接指向目录外。若项目有多个 include 根，请先把入口文件放到共同根目录下，或改用 `protoc` / `buf` 生成 `.pb` / `.protoset`。
- `google/protobuf/timestamp.proto` 等 well-known 类型由内置版本提供，无需在根目录重复放置。
- 本地限额：单个 `.proto` 文件 **1 MiB**、全部源文件合计 **8 MiB**、最多 **256** 个文件；编译后的 FileDescriptorSet 仍受 **4 MiB** 上限约束。超过限额、语法错误、缺少/越界导入都会以 `PROTOBUF_PROTO_COMPILE_FAILED` 或 `PROTOBUF_PROTO_SOURCE_INVALID` 拒绝，不保存任何部分结果。
- 编译结果与二进制导入使用同一套校验、SHA-256 去重与全局存储；名称取根文件名去掉 `.proto` 后缀，`fileName` 保留根文件名。AIProxy 只保存编译后的描述符集，不保存或上传源码文本；后续修改 `.proto` 后需重新导入生成新的快照。

在会话 Inspector 的 **Protobuf** 面板点击 **管理描述符集**（未确认时也显示为 **管理描述符集并确认类型**），打开 **Protobuf 描述符集** 对话框；导入入口位于该对话框和 Compose 的 gRPC 模式，不新增一级导航。

- 在对话框的 **已导入的描述符集** 中点击 **导入描述符集** 选择 `.pb` / `.protoset`，或点击 **导入 .proto 源码** 选择根 `.proto` 文件；均由系统文件选择器选择，取消不会导入任何内容。
- 单个描述符集上限 **4 MiB**。空文件、截断或损坏的字节、不是 FileDescriptorSet 的内容、缺少依赖导致无法解析的集合都会在导入时被拒绝并给出结构化错误，不会入库。
- 导入前会做完整校验并统计文件数、包名、消息数、服务数与 RPC 方法（含输入/输出类型和 streaming 标记）。描述符集按内容 SHA-256 去重：再次导入完全相同的文件不会新建记录，而是返回已有集合，并提示“该描述符集已导入，无需重复导入。”
- 描述符集保存在应用数据目录中，是**全局**资源，不按工作区隔离；列表展示名称、原文件名、SHA-256 摘要、大小、导入时间、消息/服务数量。名称取自文件名（去掉扩展名），`fileName` 保留原文件名。
- 删除描述符集前会确认“删除“名称”？”并说明：删除该描述符集会使其引用的所有会话绑定失效，已确认的类型需要重新确认。确认删除后，不会悄悄沿用旧确认；这些会话需要重新导入描述符集并重新确认类型。

## 2. 会话级类型确认

打开一条已完成会话的请求或响应 **Protobuf** 标签页，面板标题为 **Protobuf 解码**，顶部会显示当前的解析状态（resolution）、描述符集与 SHA-256 摘要、消息类型，以及适用时的 service / method；已确认时显示 **已确认类型** 标签。

1. 点击面板里的 **管理描述符集并确认类型** 打开 **Protobuf 描述符集** 对话框。
2. 在 **已导入的描述符集** 中选择一个集合，加载它包含的消息类型（列表有数量上限；若未找到目标类型，请精简描述符集）。
3. 选择**当前方向**对应的消息类型；gRPC 会话可由 RPC 路径推导 service / method 时一并显示，需要时手动填写。
4. 在 **当前会话方向绑定** 区对当前会话的**这一侧（request 或 response）**点击 **确认用于此会话**；保存前，后端会重新校验会话已完成、描述符集存在、消息类型合法、方法存在且方向匹配（请求使用输入类型、响应使用输出类型）。已确认的绑定可点击 **移除绑定** 移除。

确认规则：

- 绑定键是 **`(sessionId, part)`**。请求和响应各有一份独立确认：例如请求选 `CreateOrderRequest`、响应选 `CreateOrderResponse`，确认一侧不会影响另一侧。
- 确认只对当前会话有效，不会传播到同 host / 同路径的其他会话（包括不同端口、HTTP 方法或协议）。同一接口的另一条请求需要重新确认。
- 确认记录引用**确认当时**的描述符集 ID 与 SHA-256、消息类型、service / method、确认时间和绑定版本。描述符集被删除或内容变化后旧绑定失效，不能继续沿用。
- 重新确认会替换当前方向的绑定；也可以移除绑定，回到未确认状态。

候选与已确认的区别：

- **gRPC / gRPC-Web** 的 RPC 路径形如 `/package.Service/Method`。如果恰好有一个描述符集的方法与当前路径、方向匹配，Inspector 可以把唯一命中作为**候选建议**展示；多个集合或方法同时命中时是歧义，不会任意挑选；没有命中则提示缺少描述符、缺少方法或类型。候选只用于未确认预览，不会自动变成已确认。
- 唯一命中后，Inspector 可以点击 **预览未确认候选**（请求里带上 `allowUnconfirmedPreview=true`）展示候选预览，并显示显著的 **未确认（仅供查看）** 警示与说明：“此解码使用未确认候选类型，仅供查看，不能作为字段依据。”（桌面专用）。候选预览**不改变绑定状态**，也不能被字段搜索、Compare、AI 摘要、HAR 解码扩展或 MCP 当作字段证据。
- 调用参数里的 `descriptorSetId` / `messageType` 与会话绑定不一致时，不会返回 `confirmed`；它们最多只能请求未确认预览。
- **裸 Protobuf 永不自动猜类型**。它没有 RPC 路径可推导，必须先显式选择描述符集和消息类型并确认当前会话；未确认前只显示类型选择入口并提示“裸 Protobuf 不会自动猜测类型，请选择并确认该会话的消息类型。”，不显示伪造的解码字段。

## 3. 在 Inspector 中查看

选中 Protobuf / gRPC 会话后，请求区和响应区都会出现 **Protobuf** 标签页；其他普通流量不会出现该标签页。原有的 Raw、Trailers、Overview 等标签页保持不变，响应区已有的 **Trailers** 标签仍展示原始尾部字段。

- **解析摘要**：显示 resolution（已确认、候选、歧义、缺少描述符/类型、不适用等）、描述符摘要、消息类型与 service / method。候选或未确认时显示警示，不显示为已确认。
- **帧卡片**：按协议帧顺序展示，每帧带 `index`、`kind`（`data` / `trailer`）、`offset`、`length` 与是否压缩（如 `compressed`）。`frames[]` 的数组下标与协议帧 `index` 恒等；trailer 帧也占一个位置（`kind: "trailer"`、`decoded: null`）。失败帧保留原位置并显示错误码、消息与 offset，不丢帧、不移动后续帧的索引。
- **Decoded JSON**：已确认的帧以可折叠、可搜索的 JSON 树展示，字段名使用 proto 的 JSON 名称（默认 lowerCamelCase），枚举显示名称，`int64` / `uint64` / `sint64` 等 64 位整数以字符串显示；`proto3` 中未出现在 wire 上的默认值字段不会凭空补出。未确认的候选预览会明确标注“未确认（仅供查看）”。
- **本地 Hex 预览**：可切换 **显示十六进制预览**，面板注明“仅本地显示原始字节前 1 KiB。”，按需加载已捕获正文并显示其前 **1 KiB** 前缀，超出时显示 **已在 1 KiB 处截断**；没有可用正文字节时给出说明而不是伪造内容。对于偏移以捕获正文为基准的帧（`offsetBasis: "body"`），帧卡片还显示该帧原始字节（同样最多前 1 KiB，注明“原始帧字节（前 1 KiB）。”与截断）；偏移位于解码后字节层的帧（例如 gRPC-Web 文本）不伪造帧字节，只显示“该帧偏移不是基于已捕获正文，无法生成十六进制预览。”。Hex 预览只在桌面本地显示，不进入 MCP / AI 输出，也不进入导出。
- **gRPC 状态**：响应区的 Protobuf 面板显示终止状态提示条，规则见下一节。请求与裸 Protobuf 的终止状态不适用，不显示成错误，也不会因此把正文结果标成不完整。
- **加载、空与不完整状态**：正文不可用（`bodyUnavailable`）时不会显示空的 JSON 或“零字段”，而是提示 **正文内容不可用** 并说明原因；只有证实未发送正文（`provablyEmpty`，例如合法的 trailers-only 响应）才显示 **未发送正文内容。**。不完整结果带 **部分结果** 标记与“部分结果：正文覆盖不完整，不能据此断言字段不存在。”提示；已解出的帧仍可查看，但不能当作完整证据。

> 会话尚未完成时不会发起离线解码；进行中的 gRPC / gRPC-Web 会话显示实时时间线，进行中的裸 Protobuf 仍提示“该会话尚未完成，终态数据落库后才能解码。”。会话完成并提交后已打开的面板会自动刷新。历史会话重新打开时根据已提交的完成记录初始化，不需要重新等待事件。

### 进行中的 gRPC / gRPC-Web 会话（实时时间线）

桌面端代理运行时，打开尚未完成的 gRPC / gRPC-Web 会话的 **Protobuf** 标签页，会看到 **实时 gRPC** 时间线。它不需要等待会话落库，也不需要先确认消息类型。

- **实时转发与观察**：没有命中需要完整请求体的请求阶段规则时，原生 gRPC 请求从首字节开始向上游边转边捕获，响应也逐帧转发。因此可以在 RPC 结束前看到客户端流、服务端流和双向流中已经完整到达的消息。请求阶段改写、Map Local、脚本、断点、弱网，或响应阶段脚本、断点、body 字段改写和整段替换等需要完整正文的规则仍留在缓冲路径；响应头改写与响应弱网仍可随流执行。纯 Map Remote 不要求完整请求体：请求按映射后的目标流式转发，映射目标仍按上述脚本、断点与弱网规则评估。被缓冲的一侧不会实时出现新帧，会话完成后再走离线解码。
- **时间线与操作**：每行显示 `#sequence`、方向、相对本次代理处理开始的耗时、载荷字节数，以及 `data` / `trailer` / 压缩 / 载荷不可用状态。可按 **全部 / 请求 / 响应** 筛选。**暂停视图**冻结当前快照；点选一帧会自动暂停，并在本地读取该帧原始载荷前 1 KiB 的十六进制（标注截断）；**恢复跟随**清除选择并继续刷新。时间线通过约 350 ms 的轮询刷新，只在 Protobuf 标签页打开且未暂停时进行。
- **显式解码预览**：在帧详情中可选择描述符集或按 RPC 路径自动匹配，并点击 **预览未确认候选**。预览只针对已经完整到达的一帧，使用 `redacted-text` 本地投影；它始终显示 **未确认（仅供查看）**，不写入会话类型绑定，也不作为 Compare、字段搜索、AI 摘要、HAR 或 MCP 的依据。解码失败时仍可查看 Hex，并显示错误提示。收到 trailer 的帧只查看原始载荷，不在时间线内推断 RPC 成功。
- **有界且仅本地**：每个活动会话最多保留最近 **256 帧**、合计 **1 MiB** 载荷的原始字节；单帧载荷上限 **256 KiB**，单帧的 Hex 预览最多 **1 KiB**。超过单帧上限或标志无效的帧仍保留位置和计数，但载荷不可用；为新增帧腾空间会从最旧帧开始淘汰，被淘汰的旧帧计入 `droppedCount`。代理进程最多同时保留 **32 个活动 gRPC 会话** 的实时缓冲区。实时数据只在桌面进程内存中，不写入 SQLite、HAR、导出、MCP 或 Agent 载荷；会话流结束、清空或删除会话、代理停止时释放。
- **字节层与问题标记**：按 gRPC 帧边界增量读取原生 gRPC、gRPC-Web 二进制和 gRPC-Web 文本（Base64）；`data` 帧保留压缩标记，预览按声明的 `grpc-encoding` 走共享解码器（`identity` / `gzip` 有界解压）。外层 HTTP `Content-Encoding` 不是 `identity` 时不在实时路径解压，该方向标记 `httpEncoding`。时间线还可能出现 `invalidBase64`、`invalidFrame`、`truncatedFrame`、`frameTooLarge`；这些提示只说明实时检视的限制或数据问题，不代表代理改变了正常转发的字节。
- **结束与超时**：等待响应头与等待上游帧时，流式 gRPC 的请求和响应共用一个默认 **10 分钟** 的双向空闲预算（`GrpcIdle`）：只有两个方向在窗口内都没有数据进展才终止，不再套用 SSE 的 30 秒上游静默上限。客户端完全不读取导致下游通道堵塞时，仍由独立的 30 秒消费停滞上限终止；其他连接和配置超时仍然适用。RPC 终态落库并提交完成记录后，面板自动切到已完成的离线解码，实时缓冲区随即释放，因此不要把它当作长会话历史。若终态捕获因预算被丢弃，或会话来自历史数据库/重启前，就没有可查看的实时时间线。

## 4. 判读 gRPC 状态

响应区 Protobuf 面板的 gRPC 状态提示条区分“终止证据是否可信”和“RPC 是否成功”，也独立于正文覆盖范围：

| 状态 | 含义 | 界面与判读 |
|---|---|---|
| `ok` | 终止证据可信且状态码为 `0` | 正常 RPC 成功：“RPC 成功（grpc-status 0）。” |
| `error` | 终止证据可信但状态码非零 | RPC 失败：“RPC 失败（grpc-status 代码）。”并显示 code、name、message 与来源。HTTP `200` 不代表 RPC 成功 |
| `absent` | 没有可用的终止状态证据 | 状态未知：“响应状态未知：未捕获到可信的 gRPC 状态。”不能当成功。正文仍可能完整，正文覆盖单独报告 |
| `invalid` | 终止结构无效 | 明确提示“gRPC 终止结构无效，不能视为成功。”；**不得**显示成功 |
| `conflicting` | 头部与尾部等来源的状态互相冲突 | 明确提示“gRPC 状态来源存在冲突，不能视为成功。”；**不得**显示成功 |

具体判读规则：

- **native gRPC**：正常的响应状态来自 HTTP trailers。响应头里的 `grpc-status` 只有在 trailers-only（没有 DATA / 正文）分支才有效，不是任意回退。存在正文却只有响应头状态，或 trailers 与头里的状态冲突时，分别标记 `invalid` / `conflicting`，不判成功。
- **gRPC-Web**：trailer frame 必须是**最后一帧**。若 trailer frame 之后还有 DATA 帧，结果标记 `invalid`；后续帧仍保留在稳定结构中供检查，但不得判成功。trailer frame 损坏或被截断时同样是 `invalid`，此时不会回退使用响应头里的 `0`。未压缩 trailer（`0x80`）直接解析；压缩 trailer（`0x81`）按声明的 `grpc-encoding` 有界解压，只支持 `identity` / `gzip`；不支持的压缩或损坏的 trailer 返回帧级错误，不会被当成 DATA 帧。
- **trailers-only 响应**：只有在证实没有发送正文（没有 DATA，且正文为空有证据）时，才允许从响应头读取状态并按合法 trailers-only 判定；非零状态即错误。`bodyUnavailable`（正文被预算丢弃、文件不可读、旧库缺引用且无法证实为空等）**不能**仅凭“没有可读正文”认定为 trailers-only；此时仍可展示已捕获的状态值及来源，但正文覆盖不能声称完整。
- **请求与裸 Protobuf**：终止状态为“不适用”（`termination.applicability = "notApplicable"`，没有 `trust`），不要因缺少状态而误判失败或 `partial`。
- **正文与状态分开**：`bodyCoverage.complete == false` 只说明正文解码覆盖不完整；`termination.trust != "valid"` 只说明终止证据缺失、无效或冲突，不会反过来把完整正文降级，也不能据此判 RPC 成功。
- `grpc-message` 会按 gRPC 百分号编码解码并保留原始值；`grpc-status-details-bin` 在默认视图中只体现存在性与长度，不展示二进制内容。

## 5. 字节层、压缩与 gRPC-Web 文本

Protobuf / gRPC 正文可能同时经过两层压缩，AIProxy 分开处理：

- **外层 HTTP `Content-Encoding`**：由抓包正文路径在分帧之前处理。解码输入适配层根据捕获时记录的正文层来源 `bodyLayerSource` 判断能否安全进入分帧：
  - `decoded`：捕获路径能证明已移除全部声明的 HTTP `Content-Encoding` 编码链。
  - `identity`：没有外层非 identity 编码。
  - `undecoded`：外层解码尝试失败并保留了原始字节。
  - `unknown`：旧数据，或无法证明完整编码链（例如同一响应有多条 `Content-Encoding` 行、单条头里用逗号合并多个编码，或只处理了其中一层）。
- `decoded` 与 `identity` 进入 gRPC 分帧；`unknown` 且 headers 没有声明非 identity 外层编码的旧数据按可读处理。
- `undecoded`，或 `unknown` 且 headers 声明了非 identity 的 `Content-Encoding` 时，返回 `httpLayerUnresolved` 显式降级：不猜测、不二次解压。此时如果正文引用本身可读，`bodyAvailability` 仍是 `present`；只是不做分帧和字段解码。可切换 Raw 标签查看原始字节。这是现有抓包路径的已知边界，不代表文件损坏。
- **内层逐帧 `grpc-encoding`**：是独立于外层 HTTP 编码的压缩层，只支持 `identity` 与 `gzip`。其他编码返回帧级不支持错误。单帧压缩载荷、单帧解压上限（4 MiB）与单次解码累计解压上限（16 MiB）都有硬限制，超限会停止并标记 `decodeLimit`，不会无界解压。
- **gRPC-Web 文本**（`application/grpc-web-text`）：使用有界增量 Base64 解码，再单独做 gRPC 帧解析。支持编码流中间的 padding，编码块边界不必与帧边界对齐；结果声明的 `offsetBasis: "decoded"` 表示 offset 位于 Base64 解码后的字节层，同时保留原始正文大小与编码层信息。
- 合法帧之后若还有残缺尾段，已解析的帧会保留，并给出带 offset 的尾段错误/警告，不会静默丢弃。原始正文、Trailers 与 HAR 原始内容都保持捕获时的字节语义不变。

## 6. Compare、AI 摘要与 HAR 导出

### 会话 / 请求对比

- Compare 只消费**已确认**且已完成的会话绑定：未确认、候选预览、参数与绑定不一致或未完成会话都不会被当作字段证据。任一原因导致正文覆盖不完整时，Compare 结果标记 `partial: true`、给出原因和未比较的帧索引，可以展示但不能报告为完整相等或据此断言字段不存在。
- 默认使用类型感知投影：`bytes` 与 `google.protobuf.Any` 等不透明字段只保留类型与长度标记；map 等动态键被遮蔽；字符串与状态文本按脱敏规则处理；`grpc-message`、`grpc-status-details-bin` 与 Hex 预览不会进入默认 AI 载荷。
- 默认结果区分两件事：**`comparison.visibleFieldsEqual`（可见字段无差异）**与**完整相等**。可见字段一致不代表被省略或遮蔽的字段相等；`comparison.omittedFields` 会列出省略/遮蔽的字段与原因。只有显式 `raw` 模式且两侧覆盖完整时，才可按原始字段表述为完整比较。
- `schemaComparison` 单独报告两侧绑定的描述符 SHA-256、消息类型、描述符集与 RPC 方法是否一致；两侧 schema 不同时，即使投影后的 JSON 恰好相同，也会明确标出 schema 差异，不暗示业务含义相等。
- `bodyCoverage.complete == false` 的常见原因包括 `captureTruncated`、`decodeLimit`、`outputTruncated`、`httpLayerUnresolved`、`decodeErrorFrames`、`unknownFields` 与 `bodyUnavailable`。响应 `termination.trust` 非 `valid` 时单独显示状态缺失、无效或冲突，不当作成功终止；请求与裸 Protobuf 的 `notApplicable` 不阻止其正文覆盖展示。
- AI 摘要沿用同一套投影与覆盖标记。关闭 **在 AI 载荷中包含正文**（`includeBodyForAi`）后，无论之前是否在界面里查看过解码结果，AI 预览和实际发送的载荷都不包含解码值、`frames[i]` 路径或由正文派生的状态文本。

### HAR 导出

- 导出对话框提供**显式开启**的“包含解码后的 Protobuf 结果”选项，**默认关闭**。关闭时 HAR 与旧版一致，不加入解码内容。
- 开启后，仅对已确认绑定的已完成会话批量解码，在对应 HAR 条目写入 `_aiproxy.protobuf` 扩展：已确认的类型与描述符摘要、按默认投影生成的帧结果或错误占位、`termination` 状态、`bodyCoverage` / 限额标记，以及可见字段与 schema 比较范围信息。原始 `postData` / `content` 的文本或 base64 表示保持原样；某条解码失败只把原因写进扩展字段，不会导致整个导出失败。
- 批量解码使用有界并发、批次预算与取消；超限或部分结果仍可导出，但扩展字段会写明 `partial`、`bodyCoverage` 原因与 `termination`，不会表现为完整结果。
- **敏感数据提示**：开启该选项会在 HAR 中额外写入解码后的字段值、状态文本与类型信息；原始 HAR 本身已包含请求和响应的原始正文。导出文件可能包含凭据、个人数据或业务密钥，分享前请自行复核并按需脱敏。MCP 的 `raw` 模式（读取未脱敏正文，需 `readRawBodies`）同理，只在确有必要且已获授权时使用。

## 7. 通过 MCP 使用

Protobuf 能力沿用现有 Agent Access 权限，不新增权限枚举：

- `list_protobuf_descriptors` 只需 **读取会话**（`readSessions`）；`decode_session_protobuf` 与带 `decode: "protobuf"` 的既有工具需要 **读取会话** + **读取正文**（`readBodies`），读取正文时继续遵守现有的临时授权询问流程。
- 需要未脱敏原文（`raw` 模式）时另需 **读取原始正文**（`readRawBodies`）。未开启时只能得到默认脱敏视图或明确错误，不会返回原始字段值。
- 所有 **MCP 字段解码**都只处理**已落库完成**的会话；未完成或仅 pending 返回 `SESSION_NOT_COMPLETED`，不会读取进行中的部分正文。实时时间线和它的未确认预览只存在于桌面端，不通过 MCP 暴露。`list_protobuf_descriptors` 只列描述符摘要与已确认绑定摘要，不返回解码字段。
- 数据库缺少描述符 / 绑定表（旧版数据库）时返回 `SCHEMA_INCOMPATIBLE`，请先打开新版桌面应用完成迁移；`--doctor` 的 `capabilities.protobufDescriptors` 会报告该能力。
- MCP 输出与桌面 Inspector 使用同一套字段类型解析、字节层判定、帧索引与覆盖/终止模型，不各自决定类型。

### 新工具（仅桌面模式）

- `list_protobuf_descriptors`：入参可选 `{ limit?: 1–100, offset?, bindingLimit?: 1–200, bindingOffset?, fileNamesLimit? / fileNamesOffset?, packageNamesLimit? / packageNamesOffset?, methodsLimit? / methodsOffset? }`；默认每页最多 100 个描述符、200 条绑定、每个描述符 100 个文件名、100 个包名与 50 条 RPC 方法摘要，摘要列表均可独立续查。列出描述符摘要（名称、文件名、SHA-256、大小、导入时间、文件/消息/服务数与分页的名称/方法摘要）和已确认的会话绑定摘要（sessionId、part、descriptorSetId、descriptorSha256、messageType、service/method、confirmedAt、bindingVersion），并返回 `*Offset`、`*Limit`、`*Total`、`hasMore*`、`next*Offset`、`*Truncated` 与 `*Omitted`。**最终序列化响应受 `maxResponseBytes` 约束**：预算不足时从尾部裁剪名称/方法或减少本页描述符/绑定，`truncatedReasons` 含 `responseBudget` 且 `truncatedReason="responseBudget"`；仅由调用方分页上限留下剩余时为 `resultLimit`。单个名称过大而完全放不下时 `*Omitted > 0` 表示已跳过一个源项且 offset 已前进；若连最小页骨架都放不下才返回 `RESULT_TOO_LARGE`。**不返回描述符原始字节，也不返回未确认的自动解码结果**。
- `decode_session_protobuf`：入参 `{ sessionId, part, descriptorSetId?, messageType?, redactionMode? }`。
  - 只返回与当前会话、方向精确匹配且描述符 SHA-256 对得上的已确认绑定结果；未确认、参数与绑定不一致或裸 Protobuf 未绑定都不会返回字段，而是返回 `resolution: "unconfirmedType"` 和候选摘要（可能为空：裸 Protobuf 不会从请求路径自动产生候选，未显式传参时 `candidates: []`；显式传入描述符集 / 消息类型只得到不含解码值的候选摘要），提示用户在桌面端确认。
  - 只对已完成会话可用；结果包含 `bodyAvailability`、`bodyCoverage`、`termination` 与限额标记。正文不可用（如被捕获预算丢弃）返回 `bodyUnavailable` 及原因，不返回伪装的空帧完整结果。
  - 输出受 `maxResponseBytes` 约束，超出时按帧早停并返回 `outputTruncated` / `partial`，不会先构造超大结果再裁剪。

### 既有工具的 `decode: "protobuf"` 扩展

`get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 增加可选的 `decode: "protobuf"`；不传时行为与旧版完全一致：

- `get_session_body`：返回规范化的稳定解码 JSON 结构（`frames[]`，数组下标与协议帧 `index` 恒等，trailer 与失败帧占位）。`jsonPaths`、`findKeys` 与字段搜索基于该结构运行；同时返回 `bodyAvailability` / `bodyCoverage` / `termination`。`part="both"` 支持两侧分别返回结构；`bodyUnavailable` 或部分结果不能被解释为字段不存在。
- `get_session_fields`、`search_session_fields`：只消费已确认结果，失败帧保留 `frames[i].decoded = null` 与 `error`，不丢帧、不移动索引；复用现有 JSONPath、字段搜索、脱敏、分页与批次预算。字段搜索游标绑定描述符快照与会话绑定版本，翻页期间导入/删除描述符或修改绑定时返回 `CURSOR_STALE`，需要重新搜索。默认 `redacted-text` 在类型感知投影之后匹配；`raw` 搜索需 `readRawBodies`。只支持单侧 `part`（`both` 返回 `INVALID_ARGUMENT`）。
- `compare_sessions`：使用单个 `bodyPart`（默认 `response`），且要求 `includeBody=true`（否则 `INVALID_ARGUMENT`）。结果沿用上文 Compare 的可见字段、schema 差异、`partial`、`omittedFields` 与未比较帧语义；默认投影下只表述为“可见字段无差异”。

兼容矩阵：

| 组合 | 结果 |
|---|---|
| `decode: "protobuf"` + `diffMode: "text"` | 拒绝：`INVALID_ARGUMENT`。解码视图只参与 JSON 语义 diff |
| `decode: "protobuf"` + `redactionMode: "base64"` | 拒绝：`INVALID_COMBINATION`。原始字节读取与解码视图分开使用 |
| `decode: "protobuf"` + `redactionMode: "raw"` | 允许，但需要 `readRawBodies` |
| 未确认类型、参数与绑定不一致、裸 Protobuf 未绑定 | 旧工具返回 `PROTOBUF_TYPE_UNCONFIRMED`，不返回字段；`decode_session_protobuf` 返回 `resolution: "unconfirmedType"` 与候选摘要 |
| `get_session_fields` / `search_session_fields` 的 `part: "both"` | `INVALID_ARGUMENT`；只有 `get_session_body` 支持 `part: "both"` |
| 数据库缺少描述符/绑定表（旧版数据库） | `SCHEMA_INCOMPATIBLE`，提示先打开新版桌面应用完成迁移（空库有表但无数据时才返回空列表） |

补充：`decode_session_protobuf` 与 `get_session_body(decode=protobuf)` 支持 `metadata` / `redacted-text`（默认）/ `raw`。`get_session_fields`、`search_session_fields`、`compare_sessions` 的 `decode=protobuf` 只支持 `redacted-text`（默认）或 `raw`：`metadata` 返回 `INVALID_ARGUMENT`；`compare_sessions` 还要求 `includeBody=true`，否则 `INVALID_ARGUMENT`；带 `decode=protobuf` 时，`get_session_fields`、`search_session_fields`、`compare_sessions` 的 `base64` 均返回 `INVALID_COMBINATION`（`get_session_fields` 不带 `decode` 的非 Protobuf 调用保持原有 `INVALID_ARGUMENT`）。

### 输出投影与脱敏

所有解码输出先做类型感知投影，再生成 diff、JSONPath、搜索匹配与脱敏记录：

- `metadata`：只含帧结构（index / kind / offset / length / compressed）、状态码/来源/可信度、`bodyAvailability`、resolution / selection 摘要、`bodyCoverage` / `termination`、未知字段省略证据与限额标记；不含解码字段值、Hex 预览、`grpc-message` 文本、`grpc-status-details-bin` 或不透明二进制。
- `redacted-text`（默认）：`bytes` 等不透明字段只保留类型与长度标记（如 `{"$type":"bytes","length":32,"omitted":true}`）；map 等动态键替换为不可回显的稳定占位（如 `<key#1>`）；字符串与状态消息按 `Redactor` 规则脱敏，并返回 `redactions[]`；`grpc-status-details-bin` 只保留存在性与长度。默认输出不包含敏感值的明文、Base64 形式，也不包含它们作为 map key 出现在路径或脱敏记录中的形式。**当前描述符未定义的字段**不会进入 JSON；解码器会递归检查已知消息、列表与 map 值里的未知字段，在 `omittedFields` 记录字段号路径（如 `$.#99`、`$.nested.#42`、`reason="unknownField"`）与次数，并置 `unknownFields` 覆盖原因。
- `raw`：需要 `readRawBodies`，恢复真实字段值、`bytes` 的标准 Base64 字符串与真实 map 键；仍受响应预算与解码限额约束。

### 限额与预算

- 描述符集 ≤ 4 MiB；单帧 ≤ 4 MiB；单帧解压后 ≤ 4 MiB；单次解码累计解压 ≤ 16 MiB；最多 4096 帧、100,000 个 wire 字段、50,000 个 repeated 元素、20,000 个消息节点、嵌套深度 64；单个解码字符串 ≤ 8 MiB；单次解码 JSON 输出预算 1 MiB。逐帧投影在构造完整 JSON 树之前按剩余输出预算有界序列化，超预算帧不会被完整构造或保留，并明确返回 `outputTruncated` / `partial`；单字符串超限返回 `decodeLimit`。MCP 批量字段读取（`get_session_fields` / `search_session_fields`）逐会话懒解码并共享默认 32 MiB 的批次解码预算，桌面 Compare / HAR 只按当前比较或导出所需会话逐个请求，不预先把全部会话解码到内存（仓库同时定义 `MAX_CONCURRENT_DECODES = 2` 作为解码并发上限常量）。
- 解码前先对 wire 字节做有界预扫描（字段/数量/嵌套/重复计数），在分配与调用动态解码之前拒绝超限样本，返回 `decodeLimit`；解压前检查压缩与解压上限。失败时返回结构化错误或帧级错误与原因，不崩溃、不伪造数据、不静默截断。
- 标准化的覆盖原因：`captureTruncated`（抓包正文已被 20 MB 上限截断）、`decodeLimit`（复杂度/解压/帧限制）、`outputTruncated`（输出预算）、`httpLayerUnresolved`（外层编码无法证实）、`decodeErrorFrames`（存在失败帧）、`unknownFields`（descriptor 未定义的字段，可能来自 schema 漂移）、`bodyUnavailable`（正文不可用）。任一原因使 `bodyCoverage.complete = false`。

### 独立抓包（headless）不支持字段解码

首版不开放无界面模式的字段解码：`list_protobuf_descriptors` 与 `decode_session_protobuf` 不在 headless 工具清单中；`get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 在 **headless** 模式下带 `decode: "protobuf"` 时，会在读取正文、申请临时授权或解析会话**之前**直接返回 `FEATURE_NOT_AVAILABLE`。不传 `decode` 时这些工具保持原有行为。后续只有在定义独立目录的描述符供给方式并验收后，才会评估 headless 的帧/状态检查。

## 8. 常见问题与排障

### Q: 为什么会话没有 Protobuf 标签页？

只有被识别为 Protobuf / gRPC 的会话才显示该标签页：协议为 gRPC / gRPC-Web，或请求/响应的 Content-Type 是上列 MIME 类型。普通 JSON、文本、二进制附件和 WebSocket 会话不会显示。查看原始字节可继续用 **Raw** 标签。

### Q: 面板提示会话未完成 / 没有字段，怎么办？

**离线字段解码**只对已提交完成记录的会话开放。pending 会话即使摘要里已有 `finishedAt` 也不会进行离线解码；等请求真正结束、完成记录提交后，已打开的面板会自动刷新。状态码为 `0` 的终态失败会话，只要完成记录已提交就可以解码。进行中的 gRPC / gRPC-Web 先看实时时间线：若显示没有可用实时帧，可能是规则正在缓冲、实时缓冲已满，或代理已停止/重启；这不代表会话已经完成。未确认候选预览只用于查看，不能当作字段证据。

### Q: 导入 `.proto` 失败，或提示缺少依赖？

请先确认选的是根 `.proto` 文件，且所有 `import` 都在该根文件所在目录内并使用 `/` 相对路径；`google/protobuf/*.proto` 内置可用，其他导入需实际存在。`PROTOBUF_PROTO_COMPILE_FAILED` 表示语法、依赖或大小限制未通过（单文件 1 MiB、合计 8 MiB、最多 256 个文件、编译结果 4 MiB），`PROTOBUF_PROTO_SOURCE_INVALID` 表示选择路径或扩展名无效。若项目使用多个 include 根、需要在根目录之外解析依赖，请改用 `protoc --include_imports --descriptor_set_out=...` 或 `buf build --as-file-descriptor-set` 生成二进制 FileDescriptorSet 后通过 **导入描述符集** 导入。编译成功后会显示与二进制导入相同的描述符摘要；删除描述符集会按原规则使相关会话绑定失效。

### Q: 为什么显示“未确认（仅供查看）”或一直无法解码？

RPC 路径唯一命中只给出候选，不会自动成为已确认类型；裸 Protobuf 永远需要手动选择描述符集与消息类型。请打开描述符管理，对当前会话的当前方向执行确认（请求和响应分别确认）。确认不会跨会话或跨方向传播；删除或更换描述符集后需要重新确认。调用参数与绑定不一致时也不会返回已确认结果。

### Q: gRPC 响应是 HTTP 200，为什么面板显示 error 或状态未知？

gRPC 的业务状态在 `grpc-status` 中，HTTP 200 只表示传输层成功。非零 `grpc-status` 会显示为 `error`；`absent` 表示没有可用的终止状态证据，不等于成功；`invalid` / `conflicting` 表示终止结构无效或来源冲突，也不能判成功。可切换到 **Trailers** 查看原始尾部字段。若怀疑 HTTP 状态被错误判成功，注意 trailers-only 非零状态、trailer 后仍有 DATA、损坏 trailer、头与 trailers 冲突，以及常规响应（有 DATA 帧）的初始 headers 出现 `grpc-status`（即使与 trailers 值相同）等情形都会按失败、无效或冲突处理。`grpc-status-details-bin` 的 binary metadata 同时接受有/无 padding 的 Base64，并按规范在解码前拆分逗号合并或重复的 header 值；真正损坏的编码仍标为无效。

### Q: 提示 `httpLayerUnresolved` 是什么意思？

抓包记录的正文层来源无法证明外层 HTTP `Content-Encoding` 已完整移除：例如存在多条 `Content-Encoding` 头或单条头里用逗号合并了多个编码，或者这是旧数据且 headers 声明了非 identity 编码。为避免二次解压和猜测，AIProxy 不会解码字段，但原始正文仍可在 Raw 标签查看。这通常不是数据损坏；可尝试让客户端/服务端只声明单层编码后重新抓包。

### Q: 显示 `bodyUnavailable` 或 `partial`，是不是表示没有字段？

不是。`bodyUnavailable` 表示正文引用不可读、被捕获预算丢弃，或缺少引用且无法证实为空，例如抓包正文超过 20 MB 被截断或终态详情因内存预算丢弃了正文；它不等于“字段不存在”。`partial` 表示覆盖不完整，可能由 `captureTruncated`、`decodeLimit`、`outputTruncated`、`httpLayerUnresolved`、`decodeErrorFrames`、`unknownFields` 或 `bodyUnavailable` 造成。只有 `provablyEmpty`（协议上证实没有正文，例如合法 trailers-only）才能当作零帧完整结果。

### Q: 解出的字段比预期少，或默认值没有出现？

解码按 proto3 的常规语义只呈现实际出现在 wire 上的字段，未出现的默认值不会补出；`int64` 等 64 位整数按 JSON 字符串展示，枚举按名称展示。若值与预期完全对不上，先核对绑定的是否是当前方向的正确消息类型与正确版本的描述符集（看 SHA-256 摘要）。默认视图下 `bytes` 与 `Any` 只显示长度/类型标记、map 键被遮蔽，这是有意的脱敏投影；需要原始值时可切换 MCP 的 `raw` 模式（需 `readRawBodies`）或查看桌面 Hex / Raw 视图。如果捕获消息比导入的 descriptor 新，结果会以 `bodyCoverage.reasons.unknownFields=true`、`partial=true` 和 `omittedFields` 中的字段号标记不完整，不能据此认定“可见字段无差异”就是完整比较；请重新生成含新字段的 descriptor 并确认绑定。

### Q: 退出或重开后确认和描述符还在吗？

描述符集与已确认绑定持久化在应用数据库中，重启后仍在；删除描述符集会同时使引用它的绑定失效。会话本身不跨启动保留（重新打开应用会清空上次抓到的会话），解码以数据库中存在已提交完成记录且正文可读为前提；仅存在于前端内存、没有落库完成记录的 HAR 导入会话不在解码范围内。
