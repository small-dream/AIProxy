# Protobuf / gRPC 解码实现计划

2026-12-20 · 基线 v0.16.0 · 复审修订版

本文记录 Protobuf / gRPC 正文解码的实现范围、设计决定、可信字段证据规则、脱敏与预算边界、契约稳定性要求与分阶段验收方式。截至 2026-12-20，已交付离线字段解码、实时 gRPC / gRPC-Web 只读帧时间线、Compose 主动调用与 `.proto` 源码导入（见下方记录）；其余计划项与不支持的边界见下文。后续变更继续同步更新 `PRD.md`、`ARCHITECTURE.md`、`API_SPEC.md`、`PAGE_BLUEPRINTS.md`、路线图进展与双语用户帮助。

**修订说明**：保留三阶段交付。离线字段解码仍只针对已落库的完成会话，不改变现有抓包正文。正文可用性、正文覆盖与 RPC 终止状态分别判断；旧库继续支持可读取的正文，完成信号以事务提交为准，非 RPC 响应不参与终止可信度判定。Compare 和 Agent 按投影与覆盖证据输出，批量工具与 HAR 解码扩展后置。

**2026-12-20 实时扩展（已实现）**：在此基础上新增进行中 gRPC / gRPC-Web 的桌面本地只读帧时间线：允许流式路径时请求从首字节转发，响应逐帧转发；`GrpcLiveStore` 按会话保留有界近期帧（256 帧 / 1 MiB、单帧 256 KiB、共 32 个活动会话），Protobuf 标签页约每 350 ms 轮询并支持方向筛选、暂停、单帧 Hex（前 1 KiB）与显式未确认候选预览。实时数据只存在桌面内存，不写数据库、不进入 MCP / AI / HAR / 导出；离线字段证据仍只来自已提交完成记录 + 已确认绑定。命令与限额见 [API 规范 §6.15](API_SPEC.md#615-protobuf--grpc-commands--已实现)，交互与边界见[双语用户指南](../apps/desktop/user-guides/zh-CN/protobuf-grpc.md)。

**2026-12-20 主动调用扩展（已实现）**：Compose 新增 `HTTP | gRPC` 协议模式，用同一全局描述符库直连发送一元、服务端流、客户端流与双向流 RPC，支持严格 Protobuf JSON、metadata、half-close、取消、gzip 响应以及 headers/trailers/final status 事件；调用直连目标、不经过代理、不写 Sessions / 数据库 / MCP / 导出，见 [API 规范 §6.16](API_SPEC.md#616-interactive-grpc-client-commands--已实现) 与[构造请求指南](../apps/desktop/user-guides/zh-CN/compose.md#grpc-请求)。该能力不改变下文离线字段证据与已确认绑定的边界。

**2026-12-20 `.proto` 源码导入扩展（已实现）**：描述符集除二进制 `.pb` / `.protoset` 外，支持在描述符管理对话框或 Compose gRPC 模式选择本地根 `.proto` 文件，由桌面端 `commands/protobuf/proto_source.rs` + `protox 0.10` 在本地编译。imports 仅允许所选根文件目录内（内置 Google well-known 解析器）；单文件 1 MiB、合计 8 MiB、最多 256 个文件，输出 ≤ 4 MiB，失败不落库。编译结果复用现有校验、SHA-256 去重与全局存储，可供离线解码与主动调用；源码不保存/不上传/不写日志。不支持服务端反射、源码编辑/同步、自定义 include 根或远程依赖；命令见 [API 规范 §6.15](API_SPEC.md#615-protobuf--grpc-commands--已实现)。

## 1. 背景、目标与范围

AIProxy v0.16 已支持 HTTP/2 正文改写、响应 trailers 与流式 SSE，但 Protobuf / gRPC 流量目前只能看到原始字节或 base64：Inspector 没有字段视图，`grpc-status` 需要人工从 trailers 判读，MCP 无法读取解码字段，Compare 与字段搜索对二进制正文失效。

本交付目标：

- 导入 descriptor set 支持二进制（`.pb` / `.protoset`，由 `protoc` / `buf` 生成，含 `--include_imports`）或本地根 `.proto` 源码（内置 `protox` 本地编译，imports 必须在根文件目录内且可使用内置 well-known 类型）；不提供 `.proto` 源码编辑/同步、自定义 include 根或服务端反射。
- 离线解码范围限定为**已完成的抓包会话**的多帧检查：原始 Protobuf、gRPC-Web 与 native gRPC。进行中的 gRPC / gRPC-Web 另有只读[实时帧时间线](../apps/desktop/user-guides/zh-CN/protobuf-grpc.md#进行中的-grpc--grpc-web-会话实时时间线)（见文首修订说明），两者共享帧读取与解码器但生命周期、证据强度和 UI 状态隔离。
- 桌面端 Inspector 展示描述符解析/类型确认、帧、字段与 gRPC 终止状态；Compare 使用已确认解码结果；HAR 导出提供显式开启的解码扩展。
- MCP / Agent 分阶段接入；默认投影与比较覆盖范围通过测试后，才开放 MCP 和 AI 摘要。
- 不做 Protobuf 字段改写 / 脚本注入、gRPC 服务端反射、WebSocket 二进制 Protobuf 解码或新的 CLI 写入命令。

### 已知边界

- 桌面端拒绝打开独立抓包目录（见 `apps/desktop/src-tauri/src/main.rs` 的数据目录检查），首版也没有独立目录的描述符导入方式。因此 **headless MCP 首版不开放字段解码，也不加入 `HEADLESS_TOOLS`**。等定义并验收独立目录的描述符供给方式后，再承诺 headless 字段解码。
- 实时时间线不做双向流注入、消息改写或持久化；命中需要完整正文的规则时仍回退缓冲路径并发不出实时帧。不把缓冲完成后的多帧读取描述为实时能力。
- 首版只做**会话级类型确认**，不做端点级绑定。后续若增加端点绑定，至少必须纳入 scheme、有效端口、HTTP 方法、协议和方向，并规定会话绑定优先；调用参数不能覆盖绑定后仍返回 confirmed。

## 2. 关键决定

1. **新增共享 Rust crate `crates/protobuf`（包名 `aiproxy-protobuf`）**：使用 `prost` + `prost-reflect` + `prost-types` 解析 descriptor set、动态解码消息；桌面后端与 MCP 共用解码器、类型解析器、字节层适配器、字段投影与覆盖范围计算。
2. **描述符集全局存储**（数据目录级，不做 workspace 隔离），保存原始 descriptor 字节与 `sha256`，按 `sha256` 去重。
3. **区分“解析成功”与“类型已确认”**：RPC 路径唯一命中只作为候选建议；首版仅支持会话级确认（`session_id` + 方向/part），确认引用必须精确匹配当前会话绑定才返回 `confirmed`。Inspector 可展示带“未确认”标记的候选预览，但 Compare、字段搜索、HAR 解码扩展和 MCP 只消费 `confirmed` 绑定；裸 Protobuf 永不自动猜类型。请求参数（descriptorSetId / messageType）只影响未确认预览，不能把不一致的输入提升为 confirmed。
4. **按需解码，不改原始抓包**：解码结果是由命令或工具实时生成的派生视图，原始 body、HAR 原始内容、Rewrite / 脚本语义不变。
5. **基于字段类型的默认投影与脱敏**：共享解码器保留完整内部结果；默认输出在生成 diff、JSONPath、搜索匹配与脱敏记录**之前**，基于消息描述符做类型感知投影：`bytes` / `google.protobuf.Any` 等不透明值默认省略内容只留长度/类型标记，map 等动态键默认遮蔽且不进入路径文本；原始值仅在 `raw` 模式（需 `readRawBodies`）或显式开启的导出中出现。MCP、Compare/AI、HAR 各自只暴露经明确投影的字段。默认投影下只能声称“可见字段无差异”，不能暗示被遮蔽的值相等。
6. **字节层来源可核验但不改现有正文**：首版保留现有抓包正文表示与解码行为（含脚本与 HAR 依赖的路径），只记录能够证实的 HTTP `Content-Encoding` 处理来源：`decoded` 仅在能证明已移除完整声明编码链时成立，`identity` 为无外层编码，解码失败为 `undecoded`，无法证实完整解码（多层头、部分处理、旧数据）为 `unknown`。共享输入适配层先判定外层字节层，再进入分帧与逐帧 `grpc-encoding`；旧数据 `unknown` 且无外层非 identity 编码时可读，有非 identity 编码且无法确认时显式降级，不猜测、不二次解压。若未来修复通用抓包路径以处理完整编码链，列为独立、可见的兼容性变更并对照旧版验证 HAR、脚本与 Inspector。
7. **内存预算在分配前生效**：在 `DynamicMessage::decode` 之前做有界 wire 预扫描（tag/字段计数、嵌套深度、按描述符估算 packed repeated / 重复子消息数量）并采用保守单帧上限；禁止把“解码后节点计数”当作内存保护，有界 JSON writer 只限制输出，不限制 prost-reflect 分配。首版测量最坏样本在配置并发下的内存峰值；读取前上限、单帧/累计解压上限、消息手工上限、序列化预算、批量并发与取消统一管理。
8. **稳定的机器契约与分层覆盖范围**：所有输出固定为 `frames[]` 结构（`frames[i].decoded`），单帧/多帧/裸 Protobuf 结构一致；失败帧保留位置并带 error，不丢帧不移动索引。解码结果分别表达**正文覆盖**（`bodyCoverage`）与 **RPC 终止状态可信度**（`termination`）：请求与裸 Protobuf 的终止状态为“不适用”，响应单独报告 `valid` / `absent` / `invalid` / `conflicting`。部分结果可展示或导出，但不能作为完整相等或字段不存在的证据。Compare 分离“覆盖完整”与“可见字段相等”，显式呈现 schema 差异；搜索游标绑定描述符快照与绑定版本，变化后返回 `CURSOR_STALE`。

## 3. 解码 crate：`crates/protobuf`

新增 workspace 成员：

- `crates/protobuf/Cargo.toml`、`src/lib.rs`、`src/descriptor.rs`、`src/framing.rs`、`src/decode.rs`、`src/status.rs`、`src/projection.rs`、`src/coverage.rs`、`src/limits.rs`、`src/error.rs`
- 依赖：`prost`、`prost-reflect`、`prost-types`、`serde`、`serde_json`、`thiserror`、`flate2`、`base64`；版本按当前 Rust 1.96 与已有依赖选择，更新 `Cargo.lock`

### 3.1 Descriptor 与类型确认

- 校验并解析 `FileDescriptorSet`（上限如 4 MiB），损坏、截断或无文件返回结构化错误。
- 摘要包含文件数、包名、消息全名列表、service / method 列表（输入 / 输出消息全名与 streaming 标志）。
- 按消息全名解析消息描述符；按 RPC 路径 `/package.Service/Method` 查 service method。跨多个 descriptor set 查找遇重复时返回全部候选与歧义状态，不任意挑选。
- **候选与已确认绑定分离**：
  - 解码结果包含 `resolution`（`confirmed` / `candidate` / `ambiguous` / `missingDescriptor` / `missingType` / `unsupported`）与 `selection`（`descriptorSetId`、`sha256`、`messageType`、`service`、`method`、来源 `sessionBinding` / 无）。
  - **首版绑定键为 `(session_id, part)`**，记录 `descriptor_set_id`、`descriptor_sha256`、`message_type`、`service_name` / `method_name`、`confirmed_at`。同一会话的确认不会传播到同 host/path 的其他会话（包括不同端口、HTTP 方法或协议）。
  - RPC 路径唯一命中只返回 `candidate`，Inspector 可作为“未确认预览”展示并明确标注；Compare、字段搜索、HAR 导出扩展和 MCP 只消费 `confirmed` 绑定。
  - 请求中传入的 `descriptorSetId` / `messageType` 只有在与会话绑定完全一致时才返回 `confirmed`；不一致时只作为未确认预览，不能返回已确认证据。
  - 裸 Protobuf 不自动产生候选，必须显式选择描述符与消息类型并确认当前会话。
- 共享解析入口供桌面、Compare、搜索、导出和 MCP 复用，各消费端不得自行决定类型选择规则。

### 3.2 字节层、帧解析、终止状态与 gRPC-Web

- **输入适配层**接收正文引用元数据、原始 headers 与正文读取器，先判定外层 HTTP 字节层：
  - 捕获层新增正文来源标记（见 §4.1）：`decoded`（完整 HTTP `Content-Encoding` 编码链已全部成功移除）、`identity`（无外层编码）、`undecoded`（外层解压失败、保留原字节）、`unknown`（旧数据无法确认）。
  - `decoded` / `identity` 进入 gRPC 分帧；旧数据 `unknown` 且 headers 无外层编码或仅为 identity 时按可读处理；`undecoded` 或 `unknown` 且 headers 声明了非 identity 的 `Content-Encoding` 时返回 `httpLayerUnresolved` 降级状态，不二次解压、不猜测；头部已有合法终止状态时仍可返回状态信息。
  - 逐帧 `grpc-encoding` 是独立的内层压缩，只支持 `identity` 与 `gzip`，其他编码返回帧级不支持错误。
- **帧格式识别**：
  - `application/grpc` / `application/grpc+proto`：native gRPC，1 字节 flag + 4 字节大端长度 + payload。
  - `application/grpc-web[+proto]`：gRPC-Web 二进制帧；区分 data（`0x00`）、压缩 data（`0x01`）、未压缩 trailer（`0x80`）与压缩 trailer（`0x81`）。压缩 trailer 按声明的 `grpc-encoding` 有界解压；不支持的压缩或损坏返回 trailer 帧级错误，不能当成 data frame。
  - `application/grpc-web-text[+proto]`：**有界增量 Base64 解码与帧解析分离**。支持编码流中间 padding，编码块边界不与 gRPC 帧边界对齐；逐块去除 padding 后继续解码，不要求整段一次性解码。结果声明 offset 所属字节层（`offsetBasis: "decoded"`）并保留原始 body 大小/编码层信息。
  - `application/x-protobuf` / `application/protobuf` / `application/vnd.google.protobuf`：未分帧原始消息，固定包装为单帧结构（见 §3.4）。
  - 合法帧后接残缺尾段时，保留已解析帧并返回带 offset 的尾段警告/错误，不静默丢弃。
- **终止位置与完整性优先于状态判读**：
  - 先验证终止结构，再判定成功；区分 `ok`、`error`、`absent`、`invalid` / `conflicting`。不允许用低优先级来源的 `0` 掩盖损坏或冲突证据。
  - **gRPC-Web**：trailer frame 必须是最后一帧；若 trailer frame 之后还有 DATA 帧，结果标记 `invalid`（后续帧保留在稳定结构中供检查，但不得判成功）。trailer frame 损坏/截断时为 `invalid`，不再回退到响应头中的 `0`。只有无 DATA 帧的 trailers-only 响应才允许从响应头读取状态。
  - **native gRPC**：正常响应状态来自 HTTP trailers；响应头中的 `grpc-status` 只在 trailers-only（无 DATA/正文）分支有效，不是任意回退。存在正文而只有响应头状态、或 trailers 与头状态冲突时标记 `invalid` / `conflicting`，不判成功。
  - **无正文的 trailers-only 响应**：只有证实未发送正文，才从响应头判定合法的 trailers-only 并返回空帧与终止状态（非零即错误）。如果只是没有正文引用或读取失败，仍可报告已捕获的状态值及来源，但不能仅据此认定 trailers-only；不因正文不可用而丢弃状态证据。
- 每帧保留原始 index、offset、长度、压缩标记；桌面本地视图可生成有界的十六进制预览（默认只保留前 1 KiB 并标注截断），该 Hex 预览不进入 MCP 默认输出。

### 3.3 消息解码、状态与稳定 JSON 契约

- 在 `DynamicMessage::decode` 之前执行有界 wire 预扫描（见 §3.5）；通过后再逐 data frame 动态解码并按固定 proto3 JSON 配置序列化（字段名、枚举名、int64 等规则用测试锁定；默认投影中 bytes 不以 Base64 暴露）。
- 失败帧不丢弃、不移动后续帧：帧对象固定包含 `index`、`kind`（`data` / `trailer`）、`offset`、`compressed`、`decoded`（成功为投影后的值，失败或 trailer 为 `null`）与 `error`（`code` / `message` / 可选 offset）。
- **面向工具和搜索的规范化解码 JSON** 始终是固定结构，不随帧数变化：

  ```json
  {
    "frames": [
      { "index": 0, "kind": "data", "decoded": { "id": "…", "price": "12" } },
      { "index": 1, "kind": "data", "decoded": null, "error": { "code": "…", "message": "…" } },
      { "index": 2, "kind": "trailer", "decoded": null }
    ]
  }
  ```

  - **数组下标与协议帧 `index` 恒等**：`frames[]` 按协议帧顺序为每个帧保留位置，trailer 帧也以 `kind: "trailer"`、`decoded: null` 占位，不把 trailer 从数组中删除。例如 DATA(0)、TRAILER(1)、DATA(2) 对应 `$.frames[2].decoded`，Inspector、Compare 与字段搜索统一使用同一规则。
  - 单帧与多帧结构一致；裸 Protobuf 也使用 `frames[0]`。`index` 始终等于数组下标，失败帧保留占位，避免索引错位。
  - 桌面 Inspector 可直接以帧卡片展示并复用 JSON Tree，但工具、搜索、Compare 的 JSONPath 始终基于上述稳定结构。
- **gRPC 状态**（`status.rs`）：
  - 状态对象包含 `state`（`ok` / `error` / `absent` / `invalid`）、`code`、`name`、`message`、`rawMessage`、`detailsBin`（仅内部/显式 raw）、`source` 与冲突/损坏原因。
  - `grpc-message` 按 gRPC 百分号编码解码并保留原始值；`grpc-status-details-bin` 作为不透明二进制，默认投影只给存在性与长度。

### 3.4 类型感知默认投影、稳定结构与比较覆盖范围

- **默认投影在序列化、diff、JSONPath、搜索匹配与脱敏记录之前执行**（`projection.rs`），并利用已解析的消息描述符区分 schema 字段名与用户数据：
  - 固定字段名（schema 定义）可直接出现在字段路径中；map 键、动态 JSON 键属于用户数据，默认替换为不可回显的占位/稳定伪名，且脱敏记录路径不拼接原始键值。
  - `bytes` 字段与无法可靠解析的不透明类型（如 `google.protobuf.Any`、未知字段）默认省略内容，只保留类型与字节长度标记；不把任意 Base64 字符串交给文本规则去猜。
  - 标量/字符串字段继续经过现有 `Redactor`（含自定义规则、JWT/PII/secret 名称识别）并返回脱敏记录。
  - `raw` 模式（需对应权限/显式开启）恢复字段实际值、bytes Base64 与真实 map 键，仍在预算内。
  - 验收必须同时覆盖敏感值的明文、Base64 形式以及它作为 map key 出现在路径/脱敏记录中的形式。
- **正文可用性、正文覆盖与 RPC 终止状态分开表达**（`coverage.rs`）：
  - `bodyAvailability` 按正文方向判定：
    1. 正文引用存在且可读 → `present`。旧库缺少正文捕获状态标记不影响这一步；外层 HTTP 编码来源另行按 §3.2 判定。
    2. 正文引用存在但不可读，或已知正文因预算被丢弃 → `bodyUnavailable`，保留具体原因。
    3. 正文引用缺失且能证实协议上未发送正文 → `provablyEmpty`；缺少该证据（包括旧库无标记）→ `bodyUnavailable`。只有 `provablyEmpty` 才允许将无正文、零帧的结果视为完整覆盖。
  - 捕获预算降级路径（`crates/proxy-core/src/capture_budget.rs` 的 `degrade_terminal_detail`）清空正文引用时，必须将被丢弃的方向随终态详情持久化；最小终态记录也必须保留该标记。解码侧返回 `bodyUnavailable`（原因 `captureBodyDropped`），不把预算降级当作空正文。
  - `bodyCoverage`：`{ complete: bool, decodedDataFrameIndexes: [..], reasons: { captureTruncated?, decodeLimit?, outputTruncated?, httpLayerUnresolved?, decodeErrorFrames?, unknownFields?, bodyUnavailable? } }`。`complete` 只描述可证实正文的解码与字段结构是否覆盖完整，不要求存在响应终止状态；请求与裸 Protobuf 在没有失败、预算不足或未知字段时可在此为 true。Descriptor 未定义但结构合法的字段要递归记录在 `omittedFields`（`reason="unknownField"`、字段号路径与计数）并置 `unknownFields=true`，不能以“可见字段无差异”冒充完整比较。
  - `termination` 使用由 `applicability` 区分的两种互斥结构：
    - gRPC / gRPC-Web 请求，以及裸 Protobuf 的请求与响应：`{ applicability: "notApplicable" }`，不带 `trust`。
    - gRPC / gRPC-Web 响应：`{ applicability: "responseRpc", trust: "valid" | "absent" | "invalid" | "conflicting", source?, code?, reason? }`。`trust` 衡量终止证据是否可信，不等同于 RPC 成功：可信的非零状态仍表示 RPC 失败。正文不可用时可保留已捕获的状态值及来源；若无法验证其终止位置，不标记为 `valid`。
  - 正文不可用或 `bodyCoverage.complete == false` 时，标记正文结果为 `partial`，可以展示或显式导出，但不能据此断言完整相等或字段不存在。只有 `applicability == "responseRpc"` 才检查 `trust`；`trust != "valid"` 单独标记 RPC 终止证据缺失、无效或冲突，不据此判定 RPC 成功，也不反向降低正文覆盖。`notApplicable` 本身不使正文结果变为 `partial`。
  - 桌面与 MCP 复用同一 `bodyAvailability` / `bodyCoverage` / `termination`，不各自枚举截断标记。

### 3.5 内存预算、限额与取消

所有限制为具名常量并在边界测试中锁定；读取前、分配前、解压前与输出前分别生效：

- **读取前**：依据 `StoredBodyReference` 元数据与大小上限拒绝或分页；桌面与 MCP 新路径使用有界读取（`BodyStore::read_body_range` / `open_body_reader` 或等价流式读取），不再用 `ProxyBodyReference::read_bytes()` 整段复制文件。
- **分配前（关键）**：在调用 `DynamicMessage::decode` 之前，对 wire 字节做有界预扫描：统计 tag/字段出现次数、嵌套深度、length-delimited 片段数，并结合消息描述符估算 packed repeated 元素数与重复子消息数量；超过复杂度预算立即返回 `decodeLimit`，避免 prost-reflect 在解码阶段分配密集列表。
  - 有界 JSON writer / 事后节点计数只限制输出与诊断，**不能**当作内存保护。
  - 首版采用保守的单帧 wire 上限与复杂度上限，并用“单帧字节数合法但节点密集”的 packed repeated / 重复空子消息样本测量配置并发（如 2）下的最坏峰值内存，记录为验收基线；预扫描无法可靠约束时降低单帧上限。
- **解压前**：单帧压缩 payload 上限、单帧解压上限（如 4 MiB）、单次解码累计解压上限（如 16 MiB）；使用 `take` 类有界解压防止压缩炸弹，超限立即停止并标记 `decodeLimit`。
- **序列化与输出**：单帧/单次解码 JSON 序列化字节预算使用有界 writer 计数并早停；MCP `maxResponseBytes` 在逐帧输出时生效并返回 `outputTruncated` / 续查信息；不先构造超大 `Value` 再裁剪。
- **批量**：Compare、字段搜索与 HAR 按会话懒解码，限制并发（如 2–4），共享批次累计解码预算，检查取消信号；超限会话单独标记，不预先把全部会话解码到内存。
- 统一区分并传播 `captureTruncated`、`decodeLimit`、`outputTruncated`、`httpLayerUnresolved`、`invalidTermination`；正文相关标记进入 `bodyCoverage`，终止结构无效只进入 `termination`。

### 3.6 测试

用 `prost_types` 构造合成 `FileDescriptorSet`（嵌套消息、repeated、packed repeated、map、enum、bytes、Any、int64、service unary/streaming）和合成帧样本，覆盖：

- 正常解码、多帧、裸 Protobuf、gzip、gRPC-Web trailer frame（0x80）与压缩 trailer（0x81）、中间 padding 的 Base64 流、编码块跨帧、合法帧后残缺尾段、缺描述符、缺类型、歧义、损坏 / 截断 / 超限；
- **终止状态三组**：合法无正文非零状态（trailers-only）正确判错误；trailer frame `grpc-status: 0` 之后还有 DATA 判 `invalid` 而非成功；trailer frame 损坏且响应头为 `0` 判 `invalid` 而非回退成功；native 响应头状态但存在正文、trailers/头冲突同样判 `invalid`/`conflicting`；
- 两个同 RPC 路径、同 wire type 但业务含义不同的 schema：只导入错误 schema 时不得产生“已确认”字段证据；同 host/path 不同端口/方法/协议的会话不继承会话确认；请求参数与绑定不一致不得返回 confirmed；
- 外层 HTTP gzip、内层 gRPC gzip、两层同时存在、外层解码失败、同一编码链多条头与合并单条头在现有抓包路径下不改正文且来源无法证实时不出现 `decoded`、旧数据 `unknown` 在有/无外层编码下的规则，桌面与 MCP 输入适配结果一致；
- **内存与预算**：高膨胀 gzip、大量小帧、单个未超字节上限但节点密集的 packed repeated / 重复空子消息、多会话批次在分配/解压/输出各阶段按预期停止；测量最坏样本在配置并发下的峰值内存；确认不是最后才裁剪响应；
- **输出投影**：用同一合成敏感值覆盖 `bytes` 字段、map key、状态消息、`grpc-message`、`grpc-status-details-bin`、错误路径与 Hex 预览，断言默认输出、JSONPath/搜索匹配与脱敏记录均不含明文、Base64 或原始 key 形式；
- **覆盖范围与可比性**：完整 gRPC 请求与完整裸 Protobuf 的 `termination` 为 `notApplicable` 且没有 `trust`，正文结果不因终止状态不适用而标记为 `partial`；正文完整但状态缺失的 RPC 响应同时得到 `bodyCoverage.complete == true` 和 `termination.trust == "absent"`，不得判 RPC 成功。前缀相同而预算外尾帧不同只能返回 `partial`；同长度不同内容的 bytes 在默认投影下显示“可见字段无差异”而非“正文相等”；两侧绑定不同 schema，即使投影相同也要标出 schema 差异，不暗示业务相等。

## 4. 存储、捕获元数据与字节层来源

### 4.1 捕获层字节来源标记（首版不改现有正文表示）

- **首版保留现有正文构建与解码语义**：不修改 `http_io.rs` 的 `build_body_reference` / `decode_body_bytes` 产出字节的结果，也不修改 `rules/script.rs` 共用的正文路径；HAR、脚本与普通 Inspector 看到的正文与旧版一致。
- 只在现有路径旁记录可证实的来源标记：
  - 现有解码尝试能证明已移除全部声明的 `Content-Encoding` 编码链时记 `decoded`；仅凭单条头无法证明完整链（例如同一响应存在多条 `Content-Encoding` 合并/分散、或只处理了其中一层）时不得记为 `decoded`，记 `unknown`。
  - 无外层非 identity 编码记 `identity`；解码尝试失败且保留原始字节记 `undecoded`。
  - 旧数据库行缺省为 `unknown`。
- 共享输入适配层规则：`decoded` / `identity` 可进入分帧；`unknown` 且 headers 无外层非 identity 编码可按可读处理；`undecoded` 或 `unknown` 且 headers 声明非 identity 编码时返回 `httpLayerUnresolved` 显式降级，不猜测、不二次解压。
- `ProxyBodyReference` 与 `crates/capture-store` 的 body 引用 JSON 增加该可选字段；桌面 `bootstrap/converters.rs`、`body_ref_from_json` 与 MCP `StoredBodyReference` 解析同步支持；宽高、MIME 与既有字段语义不变。
- **正文可用性与丢弃标记**：正常捕获路径记录可证实的空正文；`capture_budget.rs` 清空正文引用时按方向记录预算丢弃。桌面与独立抓包写入、桌面与 MCP 读取均保留这些可选元数据，并按 §3.4 统一判断可用性。正文捕获状态与 HTTP 编码来源分别判定：正文引用可读但外层编码无法确认时，保留 `present`，报告 `httpLayerUnresolved`，不尝试分帧。
- **后续若修复通用抓包路径**以完整处理所有 `Content-Encoding` 头，列为独立、可见的兼容性变更：对照旧版验证 HAR、脚本正文与普通 Inspector 的字节/文本输出，不与本功能混在一起验收。
- 测试覆盖请求、响应、外层解码失败、落库后重读保持来源、旧库 `unknown` 判定规则；以及多条头/合并单条头在现有路径下正文保持不变、无法证实完整解码时不出现 `decoded`；普通非 Protobuf 会话的 HAR、脚本与 Inspector 基线保持不变；合法 trailers-only 与“原有 DATA、终态保留但正文被预算丢弃”两组样本结果不同，后者返回 `bodyUnavailable` 且不宣称零帧/字段不存在。

### 4.2 数据库

- `crates/db/src/schema.rs` 新增：
  - `protobuf_descriptor_sets`：`id`（uuid）、`name`、`file_name`、`sha256`（唯一）、`size_bytes`、`descriptor_bytes` BLOB、`created_at`。
  - `protobuf_session_bindings`：`session_id`、`part`（`request` / `response`，主键组合）、`descriptor_set_id`、`descriptor_sha256`、`message_type`、`service_name`、`method_name`、`confirmed_at`；随会话清理。首版不建立端点绑定表。
- `crates/db/src/protobuf.rs`：描述符 list / insert（sha256 去重）/ get bytes / delete，会话绑定 list / upsert / delete；沿用 `DbError`。
- `crates/db/src/connection.rs` 的 `SchemaCapabilities` 增加 `protobuf_descriptors`，按表存在探测；旧库只读打开时对应能力为 false。
- 捕获正文可用性/丢弃标记持久化：为 session detail 增加按方向记录的可选元数据，由 `proxy-core` 终态详情与 `capture_budget.rs` 写入、`capture-store` 转换、桌面与 MCP 读取。旧库缺字段只表示没有空正文或预算丢弃的记录，不覆盖可读取的正文引用；只有引用缺失且无法证实为空时才映射为 `bodyUnavailable`。

## 5. 桌面后端命令

新增 `apps/desktop/src-tauri/src/commands/protobuf.rs`，在 `commands/mod.rs` 导出并注册到 `main.rs` 的 `generate_handler![]`：

- `list_protobuf_descriptor_sets`：摘要（id、name、fileName、sha256、size、导入时间、消息/服务数量）。
- `import_protobuf_descriptor_set`：后端拉起 `.pb` / `.protoset` 文件选择器（沿用 `commands/files.rs` 的 `pick_and_read_*` 信任模式），限制大小后校验解析再入库；重复 sha256 返回已有项或明确错误。
- `import_protobuf_proto_file`：后端拉起 `.proto` 根文件选择器；`BoundedSourceResolver` 仅读取根文件规范化目录内的相对 `.proto` 导入（拒绝 `..`/绝对路径/越界符号链接），再接 `GoogleFileResolver`；本地限额单文件 1 MiB、合计 8 MiB、最多 256 个唯一文件；编译结果 ≤ 4 MiB 并通过同一解析校验、SHA-256 去重、入库。错误 `PROTOBUF_PROTO_COMPILE_FAILED` / `PROTOBUF_PROTO_SOURCE_INVALID`，不保存源码与部分结果。
- `delete_protobuf_descriptor_set`：删除描述符集，同时使引用它的会话绑定失效（不悄悄沿用旧确认）。
- `list_protobuf_message_types`：按 descriptor set 返回可选消息全名列表（有上限）。
- `confirm_protobuf_session_binding` / `delete_protobuf_session_binding`：保存或移除当前会话方向的类型确认；确认时重新校验会话已落库完成（同一完成判定）以及描述符存在与消息类型/方法合法，并记录 `descriptor_sha256`。会话级确认不能跨会话复用。
- `decode_session_protobuf`：入参 `{ sessionId, part, descriptorSetId?, messageType?, allowUnconfirmedPreview? }`。
  - **完成判定只认 `session_completions`**：复用 `crates/db/src/session_completion.rs` 的已落库完成记录（摘要行已完成且存在 completion 行），不把 `finished_at` 非空当作完成依据——现有 pending 会话创建时就把 `finished_at` 填成开始时间。未完成/仅 pending 行返回 `SESSION_NOT_COMPLETED`，离线路径不读取进行中的部分正文；进行中 gRPC 只能走 `get_live_grpc_frame(allowUnconfirmedPreview=true)` 的桌面本地未确认预览。HTTP 状态为 0 但已记录终态失败（有 `failure_kind` 且已进入 completion）的会话视为已完成，不得误判为 pending。确认绑定命令走同一检查。
  - 读取详情与正文引用，通过共享输入适配与有界读取读取正文；仅当会话已有匹配的 `confirmed` 绑定且请求参数与绑定一致时返回 `resolution: "confirmed"`；否则仅当 `allowUnconfirmedPreview=true`（桌面 Inspector 专用）时返回 `candidate` 预览并标注未确认，不改变绑定状态，也不被导出、Compare 或 MCP 使用。
  - 返回 `ProtobufDecodeResult`（含 `resolution`、`selection`、`frames`、`status`、`bodyAvailability`、`bodyCoverage`、`termination`、限额标记）。正文可用性按 §3.4 判定：旧库可读取的引用仍为 `present`，编码来源独立判断；`bodyUnavailable` 保留原因，不得构造零帧完整覆盖。
  - 已证实无正文的合法 trailers-only 响应返回空帧与终止状态；若只是正文不可用，保留已捕获的状态值及来源，不宣称已证实 trailers-only。
- 使用 `run_blocking_command` 避免阻塞 IPC；描述符与会话绑定 CRUD 封装在 `bootstrap/repository.rs`，统一走 DB mutex。
- 结构化错误码：`PROTOBUF_DESCRIPTOR_INVALID`、`PROTOBUF_TYPE_AMBIGUOUS`、`PROTOBUF_TYPE_UNCONFIRMED`、`PROTOBUF_NOT_APPLICABLE`、`SESSION_NOT_COMPLETED`、`HTTP_LAYER_UNRESOLVED`、`BODY_TOO_LARGE` 等，使用 `app_error_with_details`。

## 6. 共享契约与前端客户端

- `packages/shared-types/src/protobuf.ts`：
  - 描述符摘要、会话绑定、`ProtobufDecodeResult`、`ProtobufFrame`、`GrpcStatus`、`ProtobufSelection`、`ProtobufBodyAvailability`、`ProtobufBodyCoverage`、`ProtobufTermination`、compare 可见性/schema 比较结果、限额/截断标记等类型；会话摘要/事件补充权威完成信号字段（见 §6 事件说明与 API_SPEC）。
  - 与 Rust camelCase 序列化一致的 guard / parser（正常、缺字段、非法类型、旧数据兼容）；在 `src/index.ts` 重导出。
  - 新增 `contract-fixtures` 样例与 `contract.test.ts` 校验，单测覆盖解析失败策略。
- `apps/desktop/src/services/commands/protobuf.ts`（在 `index.ts` 导出）：沿用 `isTauriRuntime` / `invoke` / `reportCommandFailure` / `coerceAppError` 模式，返回经共享 parser 解析。
- 共享 helper / hook 放在共享层：
  - `isProtobufSession`：基于 headers、MIME、路径识别 gRPC / gRPC-Web / 原始 Protobuf。
  - `useProtobufDecodeQuery`：**query key 必须覆盖全部解码输入**：sessionId、part、descriptorSetId、messageType、`allowUnconfirmedPreview`（预览模式）、绑定版本、描述符列表版本与完成状态版本。快速切换候选时不同参数使用不同键，并通过请求令牌/取消确保乱序响应不会渲染到当前候选。
  - **完成信号只认已提交的记录**：实时完成信号必须在该会话的终态详情与 `session_completions` 记录事务提交成功后，仅根据已提交的 completion 记录生成（或使用由该记录派生的完成序列/版本）。不能用持久化函数返回、缓存更新或普通 `session-upsert` 代替提交成功；批量写入按会话判断，单条落库失败即使仍发摘要事件，也不得发出该次权威完成信号。历史会话首次加载从已提交的记录初始化完成信号，无需等待新事件。
  - **前端消费同一信号**：不沿用 `use-session-events.ts` 的 `statusCode <= 0 → > 0` 推断，也不依赖详情已缓存。已打开的 Inspector 在同 ID 的完成信号抵达时启用并刷新 Protobuf 查询，包括 HTTP 状态仍为 0 的已落库终态失败；未取得权威信号时不发起字段解码请求。
  - 描述符与绑定列表查询 hook。

## 7. 桌面端 UI

### 7.1 Inspector

- `session-inspector.helpers.ts`：`RequestInspectorTab` / `ResponseInspectorTab` 增加 `"protobuf"`；仅 Protobuf/gRPC 会话显示标签页，不打扰其他流量。
- 新组件（`features/sessions/components/` 或共享组件层）：
  - `SessionInspectorProtobufPane`：展示 resolution / selection 信息、会话级类型确认入口、帧列表、gRPC 状态、加载/错误/截断与覆盖范围状态。
  - `ProtobufFrameCard`：decoded JSON 复用 `SessionInspectorJsonTree`；本地 Hex 预览（有界、标注截断且不进入 Agent/AI 输出）；失败帧显示 `index`、offset 与原因，保留占位不重排。
  - `ProtobufDescriptorManagerDialog`：描述符集列表、导入、删除确认、消息类型选择与会话级确认；从 Protobuf 面板入口打开，不新增一级导航。
  - 未确认候选预览必须显著标注“未确认（仅供查看）”；裸 Protobuf 只提供类型选择，不自动猜。
- 响应面板显示 gRPC 状态 Alert：`ok` 使用正常状态；`error` 显示非零 code/name/message/来源；`absent` 显示状态未知；`invalid`/`conflicting` 明确提示终止结构异常/冲突，不显示成功。已有 trailers 标签页保持原始展示。
- 未解析/歧义/缺描述符/未完成会话时展示对应状态或 CTA，不显示空 JSON。

### 7.2 Compare 与 AI 摘要

- `use-session-compare.ts`：仅对存在已确认会话绑定且已完成的 Protobuf 会话请求解码结果，使用有界并发与取消；查询键与 Inspector 一致。
- `session-diff.helpers.ts`：`diffBody` 支持传入已确认的解码结构；两侧 `bodyCoverage.complete == true` 时复用现有 `diffJsonValues`；新增解码元信息条目（已确认类型、描述符摘要、`termination` 状态与来源）。
- **可见字段差异不等于完整相等**：Compare 结果分离 `coverage`（两侧正文覆盖是否完整）、`comparison.visibleFieldsEqual`（默认投影后可见字段是否一致）、`comparison.omittedFields`（被省略/遮蔽的 bytes、不透明字段、动态键）与 `schemaComparison`（两侧绑定的 descriptor sha256 / message type / service method 是否一致）。默认界面与 AI 摘要表述为“可见字段无差异”，不得暗示被遮蔽的值相等；两侧绑定不同 schema 时即使投影 JSON 相同也必须标出 schema 差异，不推断业务含义相等。只有显式 `raw` 模式且覆盖完整时才可表述为按原始字段完整比较。
- **部分结果语义**：任一侧 `bodyCoverage.complete != true`（含 `outputTruncated`、`decodeLimit`、`captureTruncated`、失败帧、`httpLayerUnresolved`）时，Compare 依据 `bodyCoverage` 标记 `partial`、原因与未比较帧；部分结果可以展示，但不得报告完整相等或据此断言字段不存在。响应 `termination.trust` 非 `valid` 时单独显示状态缺失/无效/冲突，不当作成功终止；请求与裸 Protobuf 的 `termination.applicability == "notApplicable"` 不阻止其正文覆盖展示。
- **脱敏投影**：Compare / AI 摘要使用 §3.4 的类型感知默认投影（bytes 省略/仅长度、动态键遮蔽、状态文本脱敏），扩展 `features/session-compare/redaction.helpers.ts` 覆盖新增元信息条目；默认 AI 载荷不包含 Hex、原始 `grpc-message`、`grpc-status-details-bin`、明文/Base64 bytes 或原始 map key。用合成敏感值测试默认 AI 载荷不含该值；同长度不同内容 bytes、不同 schema 相同投影两组样本均不得显示“正文相等”。
- **保留 `includeBodyForAi` 开关约束**：与现有 `diffBody` 行为一致，`includeBodyForAi=false` 时只输出正文元信息；新 Protobuf 分支不得绕过。AI 预览和实际发送载荷均不得包含解码值、字段路径（含 `frames[i]` 路径）或由正文/帧派生的状态文本。过滤在构建 AI 载荷时按当前开关执行，不能因为查询缓存已存有解码结果而带入；验收覆盖“先打开查看过解码结果，再关闭开关”，确认预览与发送载荷都不含上述内容。

### 7.3 导出

- HAR：`session-export.helpers.ts` 新增**显式开启**的“包含解码后的 Protobuf 结果”导出选项，默认关闭；开启时在 HAR 条目写入 `_aiproxy.protobuf`（已确认的类型/描述符摘要、默认投影后的帧结果/错误、`termination` 状态、`bodyCoverage`/限额标记、可见字段与 schema 比较范围信息）。原始 `postData` / `content` 文本或 base64 保持不变；解码失败只写扩展字段中的原因，不使导出失败。导出界面提示开启后文件同样包含敏感数据。
- HAR 导出批量解码使用有界并发、批次预算与取消；超限或部分结果可导出但必须写 `partial` / `bodyCoverage` / `termination` 标记，不得表现为完整结果。
- `buildSessionSnapshot` 同样只带已确认结果与 `bodyCoverage` / `termination`；cURL 导出保持现状。

### 7.4 国际化

全部新文案加入 `apps/desktop/src/i18n/messages/en.ts` 与 `zh-CN.ts`，组件内不硬编码。

## 8. MCP / Agent（分阶段，满足上线门槛后开放）

### 8.1 上线门槛

在开放单会话 MCP 工具与 AI 摘要之前，以下测试必须先通过：默认类型感知投影不泄露 bytes / 动态键（明文、Base64、路径形式）；`bodyCoverage` / `termination` 分离判定通过（含 `outputTruncated` 与请求/裸 Protobuf 的 `notApplicable`）；默认 Compare 使用“可见字段无差异”并显式呈现 schema 差异（同长度不同 bytes、不同 schema 同投影测试）；终止状态与字节来源测试通过；最坏样本内存预算基线记录完成。

### 8.2 输出投影与脱敏（所有工具共用）

- 共享解码器内部结果不能直接返回给 Agent；MCP 出口按模式显式投影：
  - `metadata`：仅帧结构（index/kind/offset/长度/压缩）、状态码/来源/有效性、`bodyAvailability`、resolution/selection 摘要、`bodyCoverage`/`termination` 与限额标记；不含 decoded 值、Hex 预览、`grpc-message` 文本、`grpc-status-details-bin` 或不透明二进制。
  - `redacted-text`（默认）：使用 §3.4 类型感知投影：bytes 等不透明字段只留长度/类型标记，动态键遮蔽，字符串与状态消息按 `Redactor` 脱敏并返回脱敏记录；`grpc-status-details-bin` 只给存在性与长度；不返回 Hex 预览；投影在 JSONPath、搜索匹配与脱敏记录生成前执行。
  - `raw`：需 `readRawBodies`；恢复字段实际值、bytes Base64 与真实 map 键，仍受响应预算与限额约束。
- 权限沿用现有：`readSessions` + `readBodies`（临时授权流程），原文另需 `readRawBodies`；不新增权限枚举。审计仅记录元数据。
- 契约版本：第二阶段实现单会话工具时，将 `MCP_TOOL_SCHEMA_VERSION` 按 additive 升级（4.1 → 4.2）并同步 Skill 与 `API_SPEC.md`。

### 8.3 第二阶段：单会话只读工具

在 `crates/mcp-server/src/tools/protobuf.rs` 实现并在 `server.rs` 注册：

- `list_protobuf_descriptors`：返回描述符摘要与已确认会话绑定摘要，不返回原始 bytes 或未确认自动结果。
- `decode_session_protobuf`：入参 sessionId/part/可选 descriptorSetId/messageType/redactionMode；只对已确认且参数匹配的会话绑定返回解码字段；未确认时返回 `resolution: "unconfirmedType"` 与候选摘要（无 decoded 值）并提示用户在桌面确认；参数与绑定不一致不得返回 confirmed。未完成/仅 pending 会话返回 `SESSION_NOT_COMPLETED`（复用 `session_completions` 判定，不看 `finished_at`）。按 §3.4 区分已证实无正文的 trailers-only 与 `bodyUnavailable`；两者均保留已捕获的状态证据，但后者不得宣称正文覆盖完整。输出受 `maxResponseBytes` 预算与 `outputTruncated` 约束，并返回 `bodyAvailability` / `bodyCoverage` / `termination`。
- 第二阶段不加入 `HEADLESS_TOOLS`。

### 8.4 第三阶段：扩展既有工具、批量搜索与 headless

缺省行为不变，向后兼容：

- `get_session_body`：可选 `decode: "protobuf"`；正文视图为规范化解码 JSON 文本，`jsonPaths` / `findKeys` 基于稳定 `frames[]` 结构运行（数组下标与协议帧 `index` 恒等，trailer 帧占位）；未确认绑定返回 `PROTOBUF_TYPE_UNCONFIRMED`，不返回字段；返回体包含 `bodyAvailability` / `bodyCoverage` / `termination`，`bodyUnavailable` 或部分结果不得被解释为字段不存在。
- `get_session_fields`、`search_session_fields`：可选 `decode: "protobuf"`；只消费已确认结果；失败帧保留 `frames[i].decoded = null` 与 `error`，不丢帧、不移动索引；复用现有 JSONPath 抽取、字段搜索、脱敏、分页与批次预算。
  - 搜索游标签名绑定**描述符快照与绑定版本**（描述符集 id + sha256 摘要 + 会话绑定确认版本）；翻页期间导入、删除描述符或更改绑定会使旧游标返回 `CURSOR_STALE`，要求重新搜索。
  - 默认 `redacted-text` 搜索在类型感知投影之后匹配；`raw` 搜索需 `readRawBodies`。覆盖不完整的会话在结果中标明 `bodyCoverage` 与原因，匹配缺失不能作为字段不存在的证据。
- `compare_sessions`：可选 `decode: "protobuf"`（需 `includeBody`）；两侧 `bodyCoverage.complete == true` 时复用现有 JSON diff / `jsonPaths`；元信息包含已确认类型、描述符摘要与 `termination`。任一原因导致 `bodyCoverage.complete == false`（尤其包含 `outputTruncated`）时返回 `partial: true`、原因与未比较帧。默认投影下结果表述为“可见字段无差异”，并返回 `comparison.omittedFields` 与 `schemaComparison`；两侧 schema 不同不得暗示业务含义相等。
- **兼容矩阵**（写入 `API_SPEC.md` 并由测试锁定）：
  - `decode: "protobuf"` + `diffMode: "text"`：拒绝（`INVALID_ARGUMENT`），结构化解码只走 JSON diff。
  - `decode: "protobuf"` + `redactionMode: "base64"`：拒绝（`INVALID_COMBINATION`），原始字节读取与解码视图分开使用。
  - `decode: "protobuf"` + `redactionMode: "raw"`：允许，需 `readRawBodies`。
  - `part: "both"`：`get_session_body` 支持并按两侧分别应用稳定结构；`get_session_fields` / `search_session_fields` 仅单侧；`compare_sessions` 使用单个 `bodyPart`。
  - 未指定已确认类型 / 参数与绑定不一致：返回 `PROTOBUF_TYPE_UNCONFIRMED` / `resolution: "unconfirmedType"`，不产出字段；裸 Protobuf 永不自动猜类型。
  - 失败帧 / 部分结果：按稳定结构保留索引，Compare / 搜索结果显式 `partial` 或错误码；`bodyAvailability` / `bodyCoverage` / `termination` 分别给出原因（请求/裸 Protobuf 的终结状态为 `notApplicable`；`bodyUnavailable` 不得宣称零帧完整覆盖）。
  - 描述符表缺失：返回 `SCHEMA_INCOMPATIBLE`，`context.rs` 能力输出包含 `protobufDescriptors`。
- **headless 前置拦截**：第三阶段仍不开放字段解码（缺少独立目录描述符供给），但 `get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 已在 `HEADLESS_TOOLS` 中。仅不添加新工具名不足以限制旧工具的新参数，因此这四个工具在**读取正文、申请临时授权或解析会话之前**统一检查 `state.is_headless() && decode == "protobuf"` 并返回 `FEATURE_NOT_AVAILABLE`（或等价明确不支持错误）；不带 `decode` 时行为不变。直接调用四个旧工具做回归验证。
  - 后续可定义 CLI/数据目录描述符导入并通过验收后，再评估把不依赖字段解码的帧/状态检查或完整解码加入 `HEADLESS_TOOLS`；届时需单列验收桌面拒绝打开独立数据目录的约束。

### 8.5 Skill 与文档

- 更新 `apps/desktop/src-tauri/resources/agent-skill/aiproxy/SKILL.md`（工具说明、`version` 与 `mcpSchemaMin`）及 `commands/agent_access.rs` 的 `AGENT_SKILL_VERSION`，同步测试。
- 更新 `API_SPEC.md` 工具清单、权限矩阵、预算/脱敏、兼容矩阵与版本说明。

## 9. 文档与双语帮助

- 同步现行规范：`PRD.md`、`ARCHITECTURE.md`（新增 `aiproxy-protobuf` 职责与数据流）、`API_SPEC.md`、`PAGE_BLUEPRINTS.md`、`NEXT_6_MONTH_ROADMAP.md` 实现进展。
- 双语用户帮助：新增 `protobuf-grpc.md`（生成含 imports 的 descriptor set、导入与会话级类型确认、gRPC 状态判读、帧 / Hex / Decoded 视图、离线已完成会话范围、限制与排障、MCP 用法与默认脱敏）；更新 `sessions.md`、`session-compare.md`、`agent-access.md` 交叉链接。
- 新增指南同时更新 `features/docs/docs-manifest.ts` 与中英文 `docsPage.entries.*`，确保文档清单与文档页测试通过。

## 10. 交付顺序与阶段验收

1. **第一阶段：会话级确认与本地 Inspector**
   - 内容：`aiproxy-protobuf` 有界解码、wire 预扫描与内存预算、终止状态有效性、字节层来源标记与适配、描述符与**会话级**绑定 DB、桌面命令、Inspector；支持原始 Protobuf、gRPC-Web、native gRPC 与进行中 gRPC 的只读实时时间线（限桌面本地）；不接 MCP、AI 摘要、HAR 解码扩展或批量搜索。
   - **协议与回归**：用合成 `.proto` 生成 descriptor set，经真实代理捕获本地 gRPC / gRPC-Web 流量，与参考解码对照字节层、帧边界、字段和终止状态。覆盖 §3.6 的分帧、压缩、格式错误、类型确认、预算与投影用例；旧版 HAR、脚本和普通 Inspector 的正文保持不变。
   - **正文与旧库**：分别读取迁移前的可读无外层编码正文、无正文引用且无法证实为空、可读但外层编码来源不明的会话，预期依次为可解码的 `present`、`bodyUnavailable`、带 `httpLayerUnresolved` 的 `present`。合法 trailers-only 与预算丢弃正文分别返回完整覆盖与 `bodyUnavailable`。完整 gRPC 请求和裸 Protobuf 不因 `notApplicable` 被标记为 `partial`；正文完整但缺状态的 RPC 响应单独标示终止未知。
   - **完成与 Inspector**：已有 `finished_at` 的 pending 行不允许解码；在同一批次注入一条终态写入失败，确认其普通摘要可照常更新，但不会发出权威完成信号或启用字段解码，且不影响同批已提交的会话。同 ID 成功提交后已打开的 Inspector 无需切换即可刷新（包括状态码为 0 的终态失败）；重新启动后首次打开历史会话也可解码。候选快速切换时，乱序响应不得串到当前面板。
2. **第二阶段：本地 Compare、单会话 MCP 与 AI 摘要（设上线门槛）**
   - 内容：先完成本地 Compare 的已确认解码、类型感知默认投影、`coverage` 完整性与部分结果（含 `outputTruncated`）测试；**上述投影与比较覆盖测试全部通过后**，再开放 `list_protobuf_descriptors`、`decode_session_protobuf`、Compare/AI 摘要与契约版本/Skill 更新。
   - 验收：同一会话、同一绑定、同一帧索引在桌面 Inspector、MCP、Compare 得到一致结果；默认 MCP/AI 输出不含合成敏感值的明文、Base64 或 map key 形式；前缀相同而预算外尾帧不同只能返回 partial；同长度不同内容 bytes 与不同 schema 相同投影两组样本均不得显示“正文相等”，并显式呈现 schema 差异；先打开查看解码结果再关闭 `includeBodyForAi`，AI 预览与发送载荷均不含解码值、字段路径或正文派生状态文本；游标/绑定版本变更行为明确；headless 不暴露字段解码。
3. **第三阶段：扩展工具、批量搜索、HAR 与 headless 评估**
   - 内容：`get_session_body` / `get_session_fields` / `search_session_fields` / `compare_sessions` 的 `decode` 扩展、游标快照绑定、HAR 显式开启解码扩展、批量并发/取消/预算；headless 仅保留帧/状态评估或暂缓。
   - 验收：所有消费端复用同一解析、`bodyCoverage` / `termination` 与稳定结构，不各自选类型或跳过失败帧；高膨胀、节点密集和批量样本在超限阶段停止；HAR 原始正文与解码扩展分别可核对；headless 对四个旧工具的 `decode: "protobuf"` 在读取正文/申请授权前返回不支持，不带 `decode` 行为不变，限制在文档/工具清单中保持一致。

## 11. 关键文件

- Rust：`Cargo.toml`、`crates/protobuf/**`、`crates/proxy-core/src/{types.rs,http_io.rs,capture_budget.rs}`、`crates/capture-store/src/lib.rs`、`crates/db/src/{schema,connection,protobuf,session_completion,lib}.rs`、`crates/mcp-server/src/{server,protocol,context}.rs`、`crates/mcp-server/src/tools/{protobuf,body,session_field_search,compare}.rs`、`apps/desktop/src-tauri/src/{main.rs,commands/mod.rs,commands/protobuf.rs,bootstrap/converters.rs,bootstrap/repository.rs}`、`apps/desktop/src-tauri/resources/agent-skill/aiproxy/SKILL.md`
- 共享契约：`packages/shared-types/src/{protobuf.ts,index.ts,sessions.ts,contract-fixtures/*}`（含完成信号字段/事件）
- 前端：`apps/desktop/src/services/commands/{protobuf.ts,index.ts}`、`apps/desktop/src/services/events/*`、`apps/desktop/src/features/sessions/components/{SessionInspectorRequestPane,SessionInspectorResponsePane,SessionInspectorProtobufPane,ProtobufFrameCard,ProtobufDescriptorManagerDialog,session-inspector.helpers}.tsx/ts`、`features/sessions/use-session-events.ts`、`features/session-compare/{use-session-compare.ts,session-diff.helpers.ts,redaction.helpers.ts}`、`features/sessions/session-export.helpers.ts`、i18n 中英文文件、用户指南与 `features/docs/docs-manifest.ts`

## 12. 验证

- Rust：
  - `cargo test -p aiproxy-protobuf`：§3.6 全部；包含终止状态三组、节点密集帧内存峰值测量、类型感知投影（bytes/map key/Path）、`bodyAvailability` / `bodyCoverage` / `termination` 分离与 `outputTruncated`、合法 trailers-only 与预算丢正文两组对照、可见字段差异与 schema 差异、DATA/TRAILER/DATA 数组下标与 `index` 一致。
  - `cargo test -p aiproxy-db`：新表迁移、CRUD、sha256 去重、会话绑定清理、旧库能力探测；`session_completions` 完成判定（pending 即使有 `finished_at` 未完成；状态 0 且终态失败的会话属已完成）；预算丢弃标记持久化与重读。
  - `cargo test -p aiproxy-mcp`：上线门槛后新增工具与扩展的契约、权限/临时授权、默认脱敏投影、部分结果与 `bodyAvailability`/`bodyCoverage`/`termination`、`bodyUnavailable` 不宣称零帧完整、游标快照失效、旧库 `SCHEMA_INCOMPATIBLE`、请求参数与绑定不一致拒给 confirmed、headless 直接调用四个旧工具传 `decode: "protobuf"` 在正文/授权前被拒绝且不带 `decode` 行为不变。
  - `cargo test -p aiproxy-desktop`：命令层导入校验、会话级确认与预览、未完成会话拒绝与终态失败会话放行、预算丢弃正文返回 `bodyUnavailable`、解码、终止状态、字节层来源、有界读取与阻塞执行。覆盖旧库三种正文情形、批次单条落库失败不发权威完成信号、重试提交后发送、历史会话首次加载初始化。普通会话 HAR/脚本/Inspector 正文基线不变；更新 Skill 版本测试。
- 前端：
  - `pnpm --filter @aiproxy/shared-types test`。
  - `pnpm --filter @aiproxy/desktop test`：Protobuf 标签可见性与未确认/已确认状态、描述符与会话绑定管理、失败帧/trailer 占位不重排、候选快速切换与乱序响应、会话完成信号刷新（含 pending 时已打开 Inspector 且转为状态码 0 终态失败）、Compare 部分结果（含 outputTruncated）、默认“可见字段无差异”与 schema 差异、同长度不同 bytes/不同 schema 样本、`includeBodyForAi` 关闭后预览与发送载荷均不含解码结果、脱敏覆盖、HAR 默认关闭与显式开启、原始正文保持、i18n 与文档测试。
  - `pnpm --filter @aiproxy/desktop typecheck`、`pnpm --filter @aiproxy/desktop lint`、`pnpm check:api-contract`。
- 端到端（合成样本）：
  - 参考解码与真实代理抓包对照：外层 HTTP gzip、内层 gRPC gzip、两层同时、多层/合并头（现有正文不变且无法证实时降级）、外层解码失败、gRPC-Web text 中间 padding / 跨帧编码块 / 残尾、0x81 压缩 trailer、无 body 的非零状态、trailer 后 DATA 与损坏 trailer。
  - 会话完成判定：带 `finished_at` 的 pending 行拒绝；同 ID 完成后可解码；HTTP 状态 0 且已记录终态失败的会话正常解码。
  - 同路径 / 同 wire type 不同业务 schema：仅导入错误 schema 不产生已确认字段证据；同 host/path 不同端口或方法不继承确认；删除描述符使会话绑定失效；确认引用记录描述符摘要。
  - 高膨胀 gzip、节点密集 packed repeated / 重复空子消息、大量小帧、多会话批量预算、并发与取消；记录配置并发下的峰值内存基线。
  - 默认 MCP / AI 输出与脱敏记录的明文 / Base64 / map key 形式核对；HAR 解码扩展默认关闭；普通非 Protobuf 会话的 HAR、脚本正文与 Inspector 与旧版一致。
  - 检查中英文用户指南与清单测试。

## 13. 风险与边界

- 新增 `prost` / `prost-reflect` 依赖需要可用的 Cargo 网络/缓存；若环境无法拉取依赖先记录阻塞，不手写替代解析器。
- descriptor set、正文与帧均按不可信输入处理：限制大小/帧数/消息复杂度，任何解析失败返回结构化错误，不 panic、不静默丢弃、不伪造解码值。
- 类型确认是用户责任；首版只有会话级确认；未确认类型不作为字段证据。
- 抓包正文被截断、外层 HTTP 解码失败或旧数据无法确认（含非 identity 外层编码）时显式降级并标记，不猜测、不二次解压。
- 抓包正文与普通 HAR/脚本/Inspector 行为在首版保持兼容；修复通用编码链处理需单独立项验证，不混入本功能。
- Compare、字段搜索与导出只消费已确认绑定；部分结果可以展示或显式导出，但不得报告为完整相等、RPC 成功或字段不存在的证据；默认投影只能表述“可见字段无差异”，schema 不同需显式提示。
- 实时 gRPC 时间线已实现，但仅限桌面本地、内存中、只读且有界；不承诺双向流注入或 headless 字段解码。headless 旧工具的 `decode` 分支在读取正文/申请授权前拒绝；文档、UI 文案与工具清单保持一致。
- 正文可用性必须可证实：可读的旧正文引用仍可用；预算丢弃、文件不可读，或缺少引用且无法证实为空时，返回 `bodyUnavailable`，不得显示为零帧完整覆盖。Compare 的 AI 预览与发送遵守 `includeBodyForAi`；Compare 与导出均保留可见字段语义。
