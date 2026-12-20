# HTTP/2 改写、Trailers 与 SSE 流式规则实现计划

2026-12-20 · 基线 v0.15.4

> 后续更新：本计划完成后又实现了 gRPC / gRPC-Web 的流式请求转发、逐帧响应与只读实时帧时间线；当前范围以 [Protobuf / gRPC 用户指南](../apps/desktop/user-guides/zh-CN/protobuf-grpc.md) 和 [API 规范 §6.15](API_SPEC.md#615-protobuf--grpc-commands--已实现) 为准。下文保留本计划制定时的 SSE/trailers 范围。

## 背景

当前代理在协议正确性上存在三个缺口，会直接影响移动端与 AI 流式场景：

1. **HTTP/2 正文改写被禁用**：`supports_response_body_rewrite` 返回 `!is_http2`。命中请求体或响应体改写时只记录 `skipped` 轨迹（`HTTP/2 body rewrite not supported`）。现代 App 与浏览器默认协商 HTTP/2，用户只能全局关闭 HTTP/2 才能使用改写 / Mock。
2. **缓冲路径丢弃 trailers**：`read_hyper_response_body_with_limit` 收到 trailers 仅记录 `upstream_response_trailers_dropped`。原生 gRPC（HTTP/2）以及使用 HTTP trailers 的服务会把关键状态放在响应 trailers 中（如 `grpc-status`），目前客户端和检视器都拿不到；缓冲路径的 `UpstreamResponse` 也没有 trailers 字段。注：gRPC-Web 通常把尾部状态编码在响应正文末尾的专用 trailer frame 中，而非 HTTP trailers，不在本轮范围内。
3. **SSE 流式透传与响应规则互斥**：`response_mode_for_request` 在命中任何响应阶段改写、脚本、断点或弱网时都选择整包缓冲。响应头改写、响应体 JSON 字段改写和响应弱网本可流式生效，整包缓冲会破坏 AI/LLM 逐 token 调试。

参考竞品（Proxyman、Reqable、Fiddler、Charles）：HTTP/2 上可正常做改写/映射/断点；流式响应可检查；trailers 可透传并展示。响应脚本与响应断点基于完整正文，主流产品通常仍等待整包，本计划保持该契约。

## 目标与边界

目标：

- HTTP/2 与 HTTP/1.1 一样支持请求/响应正文改写。
- 缓冲路径完整捕获并向下游透传响应 trailers，会话检视器可见。
- SSE 响应在命中可流式化的响应规则时仍逐事件到达客户端：
  - 响应头改写：转发前生效。
  - 响应体 JSON 字段改写（`fields` / `existingFields`）：按每个 SSE 事件实时转换。
  - 响应弱网：延迟、丢包、带宽整形按流执行。
- 建立流式响应规则管线，后续可扩展更多流式安全的规则类型。

不做（保留完整正文语义，继续缓冲）：

- 响应脚本（`onResponse`）。
- 响应断点。
- 响应体整段替换（`replace` 模式）。
- WebSocket / NDJSON / gRPC 的专门流式转换（本轮只覆盖 `text/event-stream`）。
- gRPC-Web 正文末尾 trailer frame 的识别与展示（属于后续 gRPC-Web 解码能力，不在本轮 HTTP trailers 透传验收内）。

## 实现方案

### 1. HTTP/2 正文改写生效

- `crates/proxy-core/src/rules/rewrite.rs`
  - 移除 request / response body action 中的 `is_http2` 跳过分支；`supports_response_body_rewrite` 恒为可改写（保留导出签名，减少无关调用方改动）。
  - 请求体改写后同步 `request.body_size_bytes`，并清理或刷新请求头展示中的过期 `content-length`（对齐 `breakpoints.rs` 现有处理）；响应体改写后移除过期 `content-length`。wire 层仍由 hyper 根据 body 重新计算 framing。
  - 确认 `upstream.rs::build_h2_req` 与 `build_hyper_response_from_upstream` 不携带过期的 body framing 头；HTTP/2 伪头与禁用头处理不变。
- 桌面自动化预检同步：
  - 核对全部调用链（`session_json_rewrite.rs`、`verification.rs`、`renewal.rs` 及对应测试）后，移除对新 HTTP/2 改写的 `HTTP2_BODY_REWRITE_UNSUPPORTED` / `HTTP2_MAY_SKIP_BODY_REWRITE` 拒绝与告警；若仍需兼容读取历史记录，只保留只读判断，不得再阻止创建、续期或验证。同步更新 `session_json_rewrite_tests.rs` 与 `session_json_rewrite_lifecycle_tests.rs`。
- 测试：
  - 将 `tests.rs::rewrite_rule_body_rewrite_over_http2_is_skipped_not_success` 替换为 HTTP/2 请求体、响应体改写成功并实际变更正文、trace 为 `success` 的用例。
  - 增加端到端测试：HTTP/2 客户端经 MITM 代理访问 h2 上游，确认请求体改写到达上游、响应 JSON 字段改写到达真实客户端，复用或扩展现有 TLS + h2 测试辅助。

### 2. 缓冲路径 trailers 捕获与透传

- `crates/proxy-core/src/types.rs`
  - `UpstreamResponse` 增加 `trailers: Option<Vec<ProxyHeaderEntry>>`；更新所有构造点（mock / map / script / rewrite / 测试），保留需要透传的来源值。
- `crates/proxy-core/src/upstream.rs`
  - `read_hyper_response_body_with_limit` 收集 trailers frame 为 `ProxyHeaderEntry` 列表并返回；同步调整 `read_hyper_response_body_with_limit_for_test` 与 `streaming_tests.rs` 调用。
  - `build_upstream_response_from_hyper` 写入 `trailers`，将丢弃日志改为 `upstream_response_trailers_captured` 调试日志。
- `crates/proxy-core/src/http_proxy.rs`
  - `build_upstream_session_detail` 将 `upstream_response.trailers` 写入 `detail.trailers`（与流式路径统一）。
  - 缓冲响应回写客户端时，用 body 包装器在 inner EOF 后 yield `Frame::trailers`；存在 trailers 时不设置 `Content-Length`（HTTP/1.1 自动 chunked，HTTP/2 发送 DATA + 尾部 HEADERS），无 trailers 时保持现有 `Full` / spool 行为不变。
  - **协议无关的 trailer 合法性过滤（HTTP/1.1 与 HTTP/2 转发前都执行）**：在构建下游 trailers 帧和写入会话前，统一移除 HTTP/2 伪头（以 `:` 开头）、逐跳/连接专用字段（`connection`、`keep-alive`、`proxy-connection`、`transfer-encoding`、`upgrade`、`te`、`trailer`、`content-length`）、路由与载荷处理控制字段（`host`、`cache-control`、`content-encoding`、`content-type`、`content-range`、`authorization` 等）以及非法头名/头值；保留 `grpc-status`、`grpc-message`、`grpc-status-details-bin` 等合法状态字段。移除时记录 `response_trailers_invalid_removed` 日志，确保下游 HTTP/2 流不会因伪头或非法字段被拒绝。
  - **下游转发条件**：
    - HTTP/2：经上述公共过滤后转发 trailers（DATA 后发送尾部 HEADERS）。
    - HTTP/1.1：在公共过滤基础上，仅当客户端请求头 `TE` 包含 `trailers`（大小写不敏感、按逗号分词）时向 wire 转发；未声明时仍在会话中捕获 trailers 以便排查，但不发送给客户端，并记录 `trailers_dropped_client_unsupported`。
    - **`Trailer` 响应头声明**：公共响应构建函数 `build_hyper_response_from_upstream` 会通过 `hop_by_hop_strip_set` / `should_strip_hop_by_hop` 剥除 `Trailer` 头，因此不能只把生成的声明放进上游响应头再交给该函数，也不透传上游原有 `Trailer` 头。生成的 `Trailer` 声明必须在公共 hop-by-hop 过滤完成之后、且仅对协商支持 trailers 的 HTTP/1.1 下游追加，内容只列实际转发的 trailer 名称（仍受禁止字段过滤约束）。
  - **正文改写时的完整性 trailers**：当正文被响应改写、脚本或断点实际修改后，移除与原始正文绑定的完整性/签名 trailer（`content-md5`、`digest`、`content-digest`、`repr-digest`、`etag`、`signature`、`signature-input` 等），保留 `grpc-status`、`grpc-message` 等状态语义；移除时记录 `response_trailers_integrity_removed` 日志与跳过条目。正文未改动时原样透传所有合法 trailers。
- 测试：
  - raw 上游发送 chunked trailers（及 h2 上游 trailers）→ 客户端收到 trailers、`session.trailers` 完整；前端检视器已有 Trailers 页签渲染，无需新增字段。
  - HTTP/1.1 分别覆盖客户端带与不带 `TE: trailers`：带时客户端实际响应头中可见列出实际转发名称的 `Trailer` 声明且收到 trailers 值，不带时 wire 丢弃但会话仍可见；上游伪造或已失效的 `Trailer` 声明不会被原样透传；HTTP/2 单独验证。
  - HTTP/1.1 与 HTTP/2 都覆盖非法 trailer 字段、HTTP/2 伪头、逐跳字段与合法 `grpc-status` 混合的上游响应：非法字段不会进入下游 trailers 或导致流失败，合法状态字段保留并被捕获。
  - 正文改写 + `grpc-status`/摘要类 trailer：状态保留、完整性字段移除；正文未改写时完整性 trailer 保留。
  - 覆盖内存正文与 spool 大响应两条缓冲路径。

### 3. 流式响应规则管线（SSE）

- `crates/proxy-core/src/streaming.rs`
  - 扩展 `ResponseMode`：区分无变换流式、仅响应头改写流式、含响应体字段改写流式等能力，供门控和响应头到达后的降级判断使用。
  - `response_mode_for_request` 判定：
    - HEAD、响应脚本、响应断点 → 继续 `BufferForMutation`（保持整包语义）。
    - 响应改写：响应头动作、body 字段模式（`fields` / `existingFields`）可流式；整段替换 body（`replace`）或无法解析的动作 → 继续缓冲。
    - 响应弱网 → 可流式（延迟/丢包在响应头前处理，带宽按帧整形）。
  - **压缩 SSE 降级**：在响应头到达、决定是否返回流式响应时检查 `Content-Encoding`。若模式包含响应体字段改写且响应带非 identity 编码（如 gzip/br），放弃流式并走缓冲路径（原因 `compressed_sse_body_rewrite`），复用现有解码、改写、清理编码头的完整语义；仅响应头改写仍可流式处理压缩响应。不得按原始压缩帧解析 `data:`，也不得解析失败后静默透传。
  - **响应头预清理（正文可能被改写时）**：响应头发出前尚不知道事件是否实际变化，因此当模式包含 SSE 响应体字段改写时，先对上游响应头自动移除与原始正文绑定的元数据：`Content-Length`、`Content-Encoding`、`content-md5`、`digest`、`content-digest`、`repr-digest`、`ETag`（流式响应原本就不发送 `Content-Length` / `Transfer-Encoding`，由 hyper 按帧重算或 chunked 输出）。保守清理即使最终正文未变化也接受。
  - **与响应头改写规则的顺序**：先执行上游元数据自动清理，再按优先级执行命中的响应头改写动作，因此用户显式设置 `ETag` / 摘要头的规则会覆盖自动清理并保留在 trace 中；`Content-Length`、`Transfer-Encoding` 等 framing 头即使被规则设置也会在响应构建时丢弃并重算，避免长度与流式正文不符。仅响应头改写（无 body 动作）仍保留上游原有验证头。
- `crates/proxy-core/src/rules/rewrite.rs`
  - 暴露/复用 `active_rewrite_rules_for_snapshot`、`rewrite_actions` 与字段改写逻辑，新增流式安全分类函数与流式改写执行器：
    - 响应头动作在转发前作用于响应头并记录 trace。
    - 响应体字段改写使用符合 WHATWG SSE 规则的增量解析器：行结束符同时支持 CRLF、LF 与单独 CR（分片边界恰好落在 CR 与 LF 之间时不得误判为两个换行）；解析前按规范移除流开头可选的 UTF-8 BOM（EF BB BF，可跨分片）；按事件边界（空行，含多行 `data:`、注释、`event:`/`id:`/`retry:`）缓冲到完整事件即转换并立即刷出；只对 JSON 事件数据应用现有字段改写语义；非 JSON 或字段缺失时保留原事件并沿用既有 error/skip 语义；流结束时刷出未终止尾部，并保留原始使用的换行风格。
    - **单事件内存上限**：定义 `MAX_SSE_EVENT_BYTES`（建议 1 MiB）。事件累积超过上限时立即把已缓冲前缀原样刷给客户端，记录一次 `sse_event_size_exceeded`（trace skip/error + 日志），并对该流剩余字节停止解析改写、直接透传，确保无事件分隔符的持续输出不会无限占用内存，也不破坏流顺序与字节完整性。
    - 每条规则仍产出一条 `RewriteTrace`，聚合事件级结果，避免长流产生无界 trace 条目；捕获正文与 size 为客户端实际收到的改写后内容。
- `crates/proxy-core/src/http_proxy.rs`
  - `stage_process_streaming_response` 接收 `rule_snapshot` 与 `throttle_selection`；应用流式改写器与响应弱网（延迟 sleep、丢包生成既有 504 会话、带宽使用 `throttle_response_body` 包装 `StreamingBody`），把 response rewrite / throttle traces 合并进终态 session。
  - 保持现有独立 pump、idle timeout、`client_closed`、`client_write_stalled`、20 MiB 捕获与 trailers 转发行为。
- 测试（`streaming_tests.rs`）：
  - 更新门控断言与 `sse_with_matching_response_rewrite_stays_buffered_and_is_rewritten`：响应头改写改为流式生效并记录 trace。
  - 新增：JSON 字段改写按事件增量生效（上游暂停时客户端已收到已完成事件）、跨 TCP 分片/多行 data/非 JSON 事件透传、捕获正文与 size 为改写后值。
  - 新增：SSE 解析格式边界——CRLF / LF / 单独 CR 及混合使用、分片边界落在 CR 与 LF 之间、开头 UTF-8 BOM（含跨分片）后首个 JSON 事件仍被正确改写。
  - 新增：超过 `MAX_SSE_EVENT_BYTES` 与持续无分隔符流——内存有界、已缓冲字节原样透传、后续流停止改写并记录原因。
  - 新增：gzip 压缩 SSE 命中响应体字段改写时实际走缓冲路径并得到解码后的正确改写结果与头部清理；仅响应头改写仍流式。
  - 新增：带 `Content-Length`、`ETag`、`Digest` 的 SSE 命中字段改写：客户端仍完整读取正文，响应不再带过期校验头；显式设置 `ETag` 的响应头改写规则在自动清理后生效；仅响应头改写时上游验证头保持。
  - 新增：响应弱网延迟/带宽/丢包在 SSE 上按流生效，取消与空闲超时语义不变。
  - 新增：SSE 带 trailers 透传与捕获；确认响应脚本与响应断点仍走缓冲。

### 4. 文档与帮助同步

- 双语用户指南同步（中英文同名文件）：
  - `rewrite-rules.md`：移除 HTTP/2 跳过说明；说明 SSE 字段改写按事件生效，整段替换仍需缓冲。
  - `streaming-and-workspace-scope.md`：更新流式规则边界、弱网行为与缓冲原因。
  - `sessions.md` / `script-rules.md` / `breakpoints.md`：说明 trailers 展示及脚本/断点缓冲语义。
  - `agent-access.md`：移除 HTTP/2 临时规则限制提示。
- 同步 `docs/PRD.md` 与 `docs/NEXT_6_MONTH_ROADMAP.md` 中相关能力状态表述（只按实际实现更新）。
- 同步 `docs/ARCHITECTURE.md`：更新 §6.1 / SSE 透传范围中已过时的门控描述（响应头改写、SSE 字段改写、响应弱网可流式；脚本/断点/整段替换仍缓冲），并核对 HTTP/2 正文改写、上游响应 trailers 捕获/透传/过滤、响应处理顺序与预清理等章节，保持“已实现状态”与计划能力区分清楚。
- 代码注释、日志保持英文；新增原因码保持可定位。

## 验收标准

- HTTP/2 请求体与响应体改写成功，真实客户端和上游观察到改写结果，trace 为 success。
- HTTP/1.1 与 HTTP/2 响应 trailers 均被捕获并出现在会话详情；HTTP/2 与声明 `TE: trailers` 的 HTTP/1.1 客户端收到 trailers，未声明的 HTTP/1.1 客户端不收到未请求的 trailers；原生 gRPC/HTTP trailers 中的非零 `grpc-status` 不再丢失，正文改写后不匹配的完整性 trailer 被移除。
- SSE 命中响应头改写、JSON 字段改写或响应弱网时，事件仍在上游刷新时到达客户端，不等待整包结束；取消、空闲超时、截断与终态会话行为不变。
- SSE 命中响应体字段改写时，响应头在发出前已移除过期的长度与完整性元数据，客户端完整读取改写后的正文；用户显式设置的响应头按约定保留。
- 响应脚本、响应断点与整段替换仍按原缓冲语义执行并保留明确原因日志。

## 验证

- `cargo fmt --all -- --check`
- `cargo test -p aiproxy-proxy-core`（重点 `streaming_tests`、`rules::rewrite::tests`、`tests`）
- `cargo test -p aiproxy-desktop`（自动化 `session_json_rewrite` 相关测试；按环境确认 Tauri 测试目标）
- `cargo clippy -p aiproxy-proxy-core --all-targets -- -D warnings`（按仓库检查口径）
- 如改动涉及前端或共享类型，执行对应 `pnpm` 类型检查与单测；本次预计前端仅帮助文档与文案检查。
- 手工冒烟（具备本地环境时）：h2 抓包 + Rewrite body；原生 gRPC/HTTP trailers 查看；SSE 命中字段改写与弱网时逐事件到达。

## 风险与注意事项

- 流式字段改写需严格保持事件边界与到达节奏，避免为等待完整 JSON 事件之外的缓冲引入停顿；单事件缓冲必须有上限并验证持续无分隔符输入。
- 压缩 SSE 的流式字段改写明确降级到缓冲路径，不能把压缩字节当明文解析；需回归解码与响应头清理。
- 流式正文改写必须在响应头发出前完成元数据预清理，否则客户端可能按过期 `Content-Length` / `ETag` / 摘要校验失败；需验证显式响应头改写与 framing 头的优先级。
- HTTP/1.1 trailers 必须遵守 `TE: trailers` 协商与字段过滤；正文改写后要处理摘要/签名类 trailer，避免转发失效元数据。
- 缓冲路径新增 trailers 帧后，HTTP/1.1 必须走 chunked；需避免同时发送 `Content-Length` 导致 framing 冲突。
- HTTP/2 正文改写启用后需回归 header-only 规则、超大正文 413/流式上传、响应 spool 与自动化预检全部消费者。
