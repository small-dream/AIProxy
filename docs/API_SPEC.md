# AIProxy API Specification

## 1. 文档信息

- 产品代号：`AIProxy`
- 文档类型：接口规范文档
- 当前阶段：`P3 / 持续改进完成后的契约同步（Protobuf / gRPC 解码已同步）`
- 文档状态：`Living Spec v1.5`
- 关联文档：
  - `docs/PRD.md`
  - `docs/ARCHITECTURE.md`
  - `docs/PROTOBUF_GRPC_DECODE_PLAN.md`（Protobuf / gRPC 解码的范围、可信字段证据与验收基线）

## 2. 设计原则

AIProxy 为桌面端应用，不采用传统远程 HTTP API 作为主交互形式，而采用以下双通道接口模型：

- **命令式接口（Commands）**：前端通过 Tauri Command 调用 Rust 领域服务，完成明确动作
- **事件式接口（Events）**：Rust 持续向前端推送代理状态、抓包会话、断点状态等实时事件

该设计的目标是：

- 适合桌面本地应用场景
- 降低前后端通信复杂度
- 保持强类型契约，便于 AI 与人工协作维护
- 支持高频实时数据流而不阻塞 UI

## 3. 接口分层

### 3.1 Command Layer

用于：

- 启动 / 停止代理
- 查询状态
- 管理代理预设（接口兼容保留 workspace 命名）
- 增删改查规则
- 查询与导出会话
- 构造并发送请求
- 管理 API Collections 与环境变量

### 3.2 Event Layer

用于：

- 会话创建 / 更新
- 断点暂停
- 断点自动释放（超时 / sender dropped）
- 会话清空 / 批量移除
- WebSocket 消息与连接状态变化

## 4. 通用约定

## 4.1 命名规范

- Command 使用 `snake_case`
- Event 使用 `domain-action` 连字符（kebab-case）风格，如 `session-upsert`、`breakpoint-hit`、`ws-message`
- 前端内部 TypeScript 类型使用 `PascalCase`
- Rust DTO 使用 `CamelCase` 序列化为 JSON

## 4.2 错误模型

所有命令失败时，语义上统一返回标准错误对象。Tauri command 的 Rust 签名仍保持 `Result<T, String>`，因此实际传输形态是由 `app_error()` / `app_error_with_details()` 生成的 JSON 字符串；前端必须通过 `coerceAppError()` 解析为 `AppError`。

```ts
type AppError = {
  code: string;
  message: string;
  details?: Record<string, unknown>;
};
```

约束：

- Rust command 边界禁止新增用户可见裸字符串错误。
- DB 错误由 `DbError` 在 command 边界显式转换为 `app_error(ERR_INTERNAL, ...)`。
- 列表查询失败返回错误载荷；只有真实空结果返回空数组。

错误码建议：

- `INVALID_INPUT`
- `NOT_FOUND`
- `PORT_IN_USE`
- `PROXY_NOT_RUNNING`
- `CERTIFICATE_NOT_TRUSTED`
- `RULE_CONFLICT`
- `EXPORT_FAILED`
- `INTERNAL_ERROR`
- 会话详情读取（`get_session_detail` / `get_session_detail_content`）：`SESSION_DETAIL_BUSY`（SQLite busy/locked，可自动重试）、`SESSION_DETAIL_IO_ERROR`（临时 I/O 读取失败，可自动重试）、`SESSION_DETAIL_DECODE_ERROR`（行内 JSON/列类型解码或结构不兼容，确定性失败）、`SESSION_DETAIL_FRAGMENT_NOT_FOUND`（延迟加载的正文片段/文件缺失，确定性失败）；`DB_POISONED` 与 `SESSION_NOT_FOUND` 仍分别表示连接毒化与记录缺失。仅 `SESSION_DETAIL_BUSY`、`SESSION_DETAIL_IO_ERROR` 允许自动重试；旧 `INTERNAL_ERROR` 作为未分类错误的兼容码保留，默认不自动重试。
- 数据库版本：`SCHEMA_TOO_NEW`（MCP 错误码，对应 `DbError::SchemaTooNew`；可写打开发现 `PRAGMA user_version` 大于当前构建支持的 `CURRENT_SCHEMA_VERSION` 时拒绝，`details.databaseSchemaVersion` / `supportedDatabaseSchemaVersion` 给出两端版本；不会修改该数据库。只读 MCP 不因版本较新拒绝打开，而是在 `--doctor` 的 `schemaNewer` 与 issues 中报告；旧库缺少当前工具所需表/列时仍返回 `SCHEMA_INCOMPATIBLE`）
- Protobuf / gRPC：`PROTOBUF_DESCRIPTOR_INVALID`、`PROTOBUF_DESCRIPTOR_TOO_LARGE`、`PROTOBUF_DESCRIPTOR_NOT_FOUND`、`PROTOBUF_MISSING_DESCRIPTOR`、`PROTOBUF_MISSING_TYPE`、`PROTOBUF_TYPE_AMBIGUOUS`、`PROTOBUF_TYPE_UNCONFIRMED`、`PROTOBUF_METHOD_INVALID`、`PROTOBUF_NOT_APPLICABLE`、`PROTOBUF_DECODE_LIMIT`、`PROTOBUF_UNSUPPORTED_ENCODING`、`PROTOBUF_DECOMPRESS_LIMIT`、`PROTOBUF_DECODE_FAILED`、`PROTOBUF_INVALID_FRAME`、`PROTOBUF_TRUNCATED_FRAME`、`BODY_TOO_LARGE`、`HTTP_LAYER_UNRESOLVED`、`SESSION_NOT_COMPLETED`、`SESSION_NOT_FOUND`、`INVALID_COMBINATION`、`CURSOR_STALE`（完整含义见 6.15 与 MCP 契约）

## 4.3 时间与 ID 规范

- 时间统一使用 `ISO 8601`
- 主键推荐 `UUID v7`
- 布尔字段使用显式 `true / false`
- JSON 字段保持结构稳定，不使用动态键名承载核心字段

## 5. 共享数据模型

## 5.1 Workspace（当前作为 Proxy Preset 模型）

```ts
type Workspace = {
  id: string;
  name: string;
  proxyPort: number;
  sslEnabled: boolean;
  systemProxyEnabled: boolean;
  storagePath: string;
  createdAt: string;
  updatedAt: string;
  http2Enabled?: boolean;  // default true
  // H3: upstream TLS certificate verification. Optional for backward
  // compatibility — defaults to false (NoOp verifier, the historical
  // debug-proxy behavior).
  verifyUpstreamTls?: boolean;
  // H3: hostnames always TLS-verified even when verifyUpstreamTls is false.
  // Optional; defaults to []. The DB column stores a JSON-encoded array.
  tlsVerifyHosts?: string[];
  // Per-host SSL-decryption opt-out: hostnames that are tunneled blindly
  // (no MITM) even while sslEnabled stays on. Optional; defaults to [].
  // The DB column stores a JSON-encoded array.
  sslBlindHosts?: string[];
  // 上游（链式）代理设置。可选：从未配置过的 workspace 不带该字段。
  // DB 列 `upstream_proxy` 以 JSON 字符串存储，空串表示从未配置。
  upstreamProxy?: UpstreamProxySettings;
  // 逐域名的 SSL 代理（TLS 解密）策略。可选：从未配置过的 workspace 不带该字段，
  // 此时后端回退到内置推荐排除表，而不是「两个空列表」。
  // DB 列 `ssl_proxying` 以 JSON 字符串存储，空串表示从未配置。
  sslProxying?: SslProxyingSettings;
};

type SslProxyEntry = {
  // 域名模式：精确域名、*.example.com / .example.com 后缀（含 apex）、CIDR（仅对 IP 字面量目标生效）、*。
  // 关闭的条目保留但不生效。
  pattern: string;
  enabled: boolean;
};

type SslProxyingSettings = {
  // include 总开关：开启 = 仅解密 include 中已启用的条目（白名单模式）；
  // 关闭 = 解密所有未被排除的域名（默认，保持历史行为）。
  includeEnabled: boolean;
  // exclude 总开关：默认开启（逃生舱）；关闭可能使证书绑定的 App 无法使用。
  excludeEnabled: boolean;
  // 候选解密条目，仅 enabled 且在 includeEnabled 开启时生效。
  include: SslProxyEntry[];
  // 始终不解密（当 excludeEnabled 开启时），优先级高于 include。
  exclude: SslProxyEntry[];
};

type UpstreamProxyProtocol = "http" | "https" | "socks5";

type UpstreamProxySettings = {
  // 为 false 时保留配置但全部直连，便于临时关闭而不丢失设置
  enabled: boolean;
  protocol: UpstreamProxyProtocol;
  host: string;
  port: number;
  username?: string | null;
  password?: string | null;
  // 绕行规则：精确域名、`*.example.com` / `.example.com` 后缀、CIDR 网段
  // （CIDR 仅对 IP 字面量目标生效）
  bypass: string[];
};
```

说明：

- 用户可见概念已统一为 Settings 中的 `Proxy Preset`
- 接口与存储层暂保留 `Workspace` / `workspaceId` 命名以兼容现有实现

## 5.2 ProxyStatus

```ts
type ProxyStatus = {
  running: boolean;
  port: number;
  sslEnabled: boolean;
  systemProxyEnabled: boolean;
  activeWorkspaceId?: string; // 当前激活代理预设 ID，字段名保持兼容
  startedAt?: string;
  http2Enabled?: boolean;
  // 本次进程的启动来源。`agent` 表示由 MCP sidecar 为写控制工具自动拉起；
  // 前端据此跳过基于上次配置的页面自动启抓，避免先绑定旧端口再由 Agent 重启。
  launchSource?: "user" | "agent";
  // 系统代理恢复 / 重新应用失败时的警告信息（如重启后 reapply 失败）；
  // 无警告时缺省。disable_system_proxy 成功后清空。
  systemProxyRecoveryWarning?: string;
};
```

## 5.3 SessionSummary

```ts
type SessionSummary = {
  id: string;
  method: string;
  host: string;
  path: string;
  protocol: string;
  scheme?: string;
  httpVersion?: string;
  transportProtocol?: string;
  applicationProtocol?: string;
  startedAt: string;
  finishedAt: string;
  durationMs: number;
  sizeBytes: number;
  statusCode: number;
  url: string;
  responseMimeType?: string;
  failure?: SessionFailure; // 无失败时省略；历史会话也不会伪造该字段
};

type SessionFailure = {
  origin: "client" | "proxy" | "upstream";
  kind: string;   // dns / connect_refused / connect_timeout / upstream_tls / ...
  message: string; // 最多 512 字节，按当前脱敏模式再次脱敏
};
```

## 5.4 SessionDetail

```ts
type HeaderEntry = {
  name: string;
  value: string;
  isPseudo?: boolean;  // true for HTTP/2 pseudo headers (:method, :path, :scheme, :authority, :status)
};

type BodyReference = {
  base64Text?: string;
  base64Deferred?: boolean;
  encoding?: string;
  inlineText?: string;
  mimeType?: string;
  textDeferred?: boolean;
  truncated?: boolean;
  sizeBytes: number;
  // 外层 HTTP Content-Encoding 处理来源（可核验但不改现有正文）：
  // - "decoded"：捕获路径证明完整移除了声明的编码链（单条不含逗号的非 identity 头且解码成功）
  // - "identity"：无外层非 identity 编码
  // - "undecoded"：外层解码失败并保留原始字节
  // - "unknown"：旧数据，或无法证明完整链（多条 Content-Encoding 头、逗号合并链、不可读头等）
  // 缺省等同 "unknown"；保护规则见 5.13 与 6.15。
  bodyLayerSource?: "decoded" | "identity" | "undecoded" | "unknown";
};

type TimingBreakdown = {
  dnsMs?: number;
  connectMs?: number;
  tlsMs?: number;
  requestSendMs?: number;
  waitingMs?: number;
  responseReadMs?: number;
  totalMs?: number;
  // 该请求是否复用了连接池中的上游连接。
  // - true：复用连接，本次请求没有重新拨号，dnsMs/connectMs 为 0、tlsMs 缺失都是「未拨号」而非「0 耗时」
  // - false：本次请求新建了上游连接，dnsMs/connectMs/tlsMs 为实测值
  // - 缺省：该捕获路径没有观测到出网连接（mock / Map Local / script 合成响应、
  //   Compose 发送的请求），或该字段出现之前抓取的历史会话
  connectionReused?: boolean;
  // 该请求在上游连接池里排队等待的毫秒数：等另一条同主机请求正在建立的连接
  // 就绪，或等一个 h1 连接被释放。它属于请求真实耗时，但既不是本请求自己的
  // 拨号（dnsMs/connectMs/tlsMs），也不在 waitingMs 之内，因此单独成项。
  // - 缺省：该捕获路径没有上游连接池（合成响应、Compose、HAR 导入）
  connectionWaitMs?: number;
};

// Timing 来源标识：
// - "proxy": 代理捕获的会话，通过 TimingConnector（hyper）采集连接、等待与响应阶段；
//   新建连接时有 dnsMs/connectMs/tlsMs，复用连接时 connectionReused=true，requestSendMs 始终缺省
// - "compose": Compose 发送的请求，通过 hyper 直连采集（仅可观测的 totalMs/waitingMs/responseReadMs 等）
// - "har-import": 从 HAR 文件导入的会话，字段取决于 HAR 原始数据

type SessionDetail = {
  clientAddress?: string;
  cookies: HeaderEntry[];
  id: string;
  summary: SessionSummary;
  queryParams: HeaderEntry[];
  rawRequestHead?: string;
  rawRequest?: string;
  rawRequestDeferred?: boolean;
  rawResponseHead?: string;
  rawResponse?: string;
  rawResponseDeferred?: boolean;
  requestBody?: BodyReference;
  requestHeaders: HeaderEntry[];
  responseBody?: BodyReference;
  responseHeaders: HeaderEntry[];
  serverIp?: string;
  mapTraces?: MapSessionTrace[];
  rewriteTraces?: RewriteSessionTrace[];
  scriptTraces?: ScriptSessionTrace[];
  throttleTraces?: ThrottleSessionTrace[];
  tlsCipherSuite?: string;
  tlsProtocol?: string;
  timing?: TimingBreakdown;
  timingSource?: "proxy" | "compose" | "har-import";
  trailers?: HeaderEntry[];     // HTTP/2 response trailers
  h2StreamId?: number;          // HTTP/2 stream ID (debugging)
  // 该请求的上游连接是否经由上游代理。undefined = 无路由决策可报告
  // （mock / Map Local / script 合成响应，或该字段存在之前抓的会话）
  viaUpstreamProxy?: boolean;
};

type SessionDetailContentRequest = {
  sessionId: string;
  includeRawRequest?: boolean;
  includeRawResponse?: boolean;
  includeRequestBodyText?: boolean;
  includeResponseBodyText?: boolean;
  includeRequestBodyBase64?: boolean;
  includeResponseBodyBase64?: boolean;
};

type SessionDetailContentPatch = {
  sessionId: string;
  rawRequest?: string;
  rawRequestDeferred?: boolean;
  rawResponse?: string;
  rawResponseDeferred?: boolean;
  requestBody?: Pick<BodyReference, "inlineText" | "textDeferred" | "base64Text" | "base64Deferred">;
  responseBody?: Pick<BodyReference, "inlineText" | "textDeferred" | "base64Text" | "base64Deferred">;
};

// HTTP/2 Session Notes:
// - HTTP/2 sessions have `httpVersion: "2"` (set in SessionSummary).
// - Headers may contain pseudo-headers (`:method`, `:path`, `:scheme`, `:authority`, `:status`)
//   with `isPseudo: true` in the HeaderEntry.
// - HTTP/2 responses may include `trailers` (returned in SessionDetail).
```

Protobuf / gRPC 相关补充约定：

- `BodyReference.bodyLayerSource` 由捕获层写入、随 body 引用 JSON 持久化（存储 JSON 键为 `body_layer_source`，Rust `ProxyBodyReference` 序列化为 camelCase `bodyLayerSource`）；旧行缺省时不报错，按 `unknown` 处理。`build_body_reference` / `decode_body_bytes` 的正文结果保持不变。
- 数据库 `session_details` 另存可空 `request_body_state` / `response_body_state`（`empty` / `present` / `dropped`），Rust `ProxySessionDetail` 对应 `request_body_state` / `response_body_state: Option<BodyCaptureState>`（serde lowercase）。这两个字段是解码链路的持久化元数据，不加入前端 `SessionDetail` 载荷；旧库缺列读取为 `NULL`。`capture_budget::degrade_terminal_detail` 清空正文引用时按方向记录 `dropped`。
- `SessionSummary` / `SessionDetail` 的 `failure` 等既有字段语义不变；完成判定只认 `session_completions`（见 5.13 `SessionCompletionRecord`），`SessionSummary.finishedAt` 非空不代表完成。

## 5.5 Rule Models — `BreakpointRule 已实现`

```ts
// BreakpointRule — 已实现的运行时模型
type BreakpointStage = "request" | "response";

type BreakpointActionKind = "forward" | "drop" | "mock";

type BreakpointRule = {
  id: string;
  enabled: boolean;
  urlPattern: string;       // 匹配方式由 matchType 决定，默认 contains（子串匹配）
  methods: string[];         // 空 = 所有方法
  stage: BreakpointStage;
  matchType?: MatchType;     // 默认 "contains"，可选 "wildcard" / "exact" / "regex"
};

type MockResponse = {
  statusCode: number;
  headers: HeaderEntry[];
  bodyBase64?: string;
};

type BreakpointHit = {
  sessionId: string;
  stage: BreakpointStage;
  method: string;
  url: string;
  host: string;
  path: string;
  requestHeaders: HeaderEntry[];
  requestBody?: BodyReference;
  responseStatusCode?: number;
  responseHeaders?: HeaderEntry[];
  responseBody?: BodyReference;
};

type BreakpointResolution = {
  sessionId: string;
  action: BreakpointActionKind;
  mock?: MockResponse;
  modifiedRequestHeaders?: HeaderEntry[];
  modifiedRequestQueryParams?: HeaderEntry[];
  modifiedRequestBodyBase64?: string;
  modifiedResponseStatusCode?: number;
  modifiedResponseHeaders?: HeaderEntry[];
  modifiedResponseBodyBase64?: string;
};

type RuleMatchStage = "request" | "response" | "either";

type MatchType = "contains" | "wildcard" | "exact" | "regex";

type RuleMatch = {
  urlPattern: string;
  methods: string[];
  stage: RuleMatchStage;
  matchType?: MatchType;     // 默认 "contains"（子串匹配），可选 "wildcard" / "exact" / "regex"
};

type RewriteRuleType = "header" | "query" | "body" | "redirect";
type RewriteTarget = "request" | "response";

type RewriteHeaderPayload = {
  headerName: string;
  operation: "set" | "remove";
  target: RewriteTarget;
  value?: string;
};

type RewriteQueryPayload = {
  operation: "set" | "remove";
  paramName: string;
  value?: string;
};

type RewriteBodyFieldEdit = {
  operation: "set" | "remove";
  path: string;
  value?: string;
  valueType?: "string" | "number" | "boolean" | "null" | "json";
};

type RewriteBodyPayload = {
  contentType: string;
  fields?: RewriteBodyFieldEdit[];
  mode?: "replace" | "fields";
  target: RewriteTarget;
  text?: string;
};

type RewriteRedirectPayload = {
  preservePath: boolean;
  preserveQuery: boolean;
  targetUrl: string;
};

// R1（2026-08）：单规则可挂 1..n 个按序执行的动作。DB 列与 trace 保留
// rewriteType = actions[0].rewriteType；旧格式（rewriteType + payload）读取时
// 由 normalizeRewriteRule / rewrite_actions() 懒升级。
type RewriteAction =
  | { rewriteType: "header"; payload: RewriteHeaderPayload }
  | { rewriteType: "query"; payload: RewriteQueryPayload }
  | { rewriteType: "body"; payload: RewriteBodyPayload }
  | { rewriteType: "redirect"; payload: RewriteRedirectPayload };

type RewriteRule = {
  id: string;
  workspaceId: string;
  name: string;
  note?: string;
  enabled: boolean;
  match: RuleMatch;
  priority: number;
  actions: RewriteAction[];      // 1..n，按序执行
  rewriteType: RewriteRuleType;  // 派生 = actions[0].rewriteType
};

type RewriteRunEntry = {
  after?: string;
  before?: string;
  kind: "body-field" | "header" | "query" | "body" | "redirect" | "skip" | "error";
  key?: string;
  message?: string;
  sequence: number;
};

type RewriteSessionTrace = {
  durationMs: number;
  entries: RewriteRunEntry[];
  outcome: "success" | "skipped" | "failed";
  rewriteType: RewriteRuleType;
  ruleId: string;
  ruleName: string;
  stage: "request" | "response";
};

type MapRule = {
  id: string;
  workspaceId: string;
  name: string;
  note?: string;
  mode: "local" | "remote";
  sourcePattern: string;
  targetValue: string;
  enabled: boolean;
  preservePath: boolean;
  preserveQuery: boolean;
  priority: number;
  matchType?: MatchType;  // R6：map 规则匹配方式，默认 contains
};

type MapSessionTrace = {
  durationMs: number;
  failureReason?: string;  // outcome 为 "failed" 时的失败原因；规则失败会降级为 trace 并继续转发原请求，不再中止连接
  localPath?: string;
  mappedUrl?: string;
  mode: "local" | "remote";
  originalUrl: string;
  outcome: "success" | "failed" | string;
  ruleId: string;
  ruleName: string;
  sourcePattern: string;
  targetValue: string;
};
```

Map Remote 的 `preservePath` 语义：目标 URL 的 path 被视为 base path。启用时，原请求 path 会拼接到目标 base path 后，且只保留一个 `/`（例如目标 `/gateway/` 与原路径 `/v1/users` 结果为 `/gateway/v1/users`）；关闭时保留目标 URL 自身的 path。`preserveQuery` 独立控制 query 覆盖。跨协议映射会重新计算 scheme、host、port、Host header 和请求 path。

## 5.6 ThrottleProfile

```ts
type ThrottleProfile = {
  id: string;
  workspaceId: string;
  name: string;
  note?: string;
  latencyMs: number;
  uploadKbps: number;
  downloadKbps: number;
  packetLossRatio: number;
  enabled: boolean;
  preset: boolean;
};
```

单位约定：

- `latencyMs`：毫秒（0–2000）。
- `uploadKbps` / `downloadKbps`：千比特每秒（kbps）。
- `packetLossRatio`：**百分比**（0–100），与 UI 的 `%` 单位及内置预设（`0.2`、`1.2`、`3.5`）一致。`0` 表示不丢包，`100` 表示命中该 Profile 的请求/响应 100% 被丢弃。后端在判定前统一换算为 `0.0–1.0` 的概率；旧版本曾把 `<= 1` 的值当作比例解释（导致 `1` 被当成 100% 丢包），该兼容行为已移除。

## 5.7 ThrottleRule

```ts
type ThrottleRule = {
  id: string;
  workspaceId: string;
  name: string;
  note?: string;
  enabled: boolean;
  priority: number;
  profileId: string;
  urlPattern: string;       // "*" / "https://api.example.com/users" / "*://api.example.com/*"
  methods: string[];        // [] = any method
  stage: "both" | "request" | "response";
  matchType?: MatchType;    // R6：throttle 规则匹配方式，默认 contains
};
```

## 5.8 ThrottleRuntimeStats

运行统计来自单进程的 `ThrottleManager`，**没有 `workspaceId` 维度**：它是本轮代理进程启动以来所有工作区请求的累计值，切换工作区不会重置或分离。前端对应使用单一全局查询键 `THROTTLE_STATS_QUERY_KEY`，弱网页在统计旁明确显示这一口径。

```ts
type ThrottleRuntimeStats = {
  matchedRequests: number;
  droppedRequests: number;
  requestDelayMs: number;
  responseDelayMs: number;
};
```

## 5.9 ThrottleSessionTrace

```ts
type ThrottleSessionTrace = {
  sequence: number;
  stage: "request" | "response" | string;
  outcome: "applied" | "dropped" | string;
  profileId: string;
  profileName: string;
  ruleId?: string;
  ruleName?: string;
  bodyBytes: number;
  latencyMs: number;
  transferDelayMs: number;
  delayMs: number;
  message?: string;
};
```

## 5.10 DnsMappingRule

```ts
type DnsMappingRule = {
  id: string;
  workspaceId: string;
  name: string;
  note?: string;
  enabled: boolean;
  priority: number;
  hostPattern: string;  // 匹配方式由 matchType 决定，默认 contains
  matchType?: MatchType;  // R6：DNS 规则匹配方式，默认 contains
  targetIp: string;     // "192.168.1.100"
};
```

## 5.11 ScriptRule

```ts
type ScriptRuleLanguage = "javascript" | "typescript";
type ScriptRuleSourceType = "inline" | "fileImport";

type ScriptEntrypoints = {
  onRequest: boolean;
  onResponse: boolean;
};

type ScriptRule = {
  enabled: boolean;
  entrypoints: ScriptEntrypoints;
  id: string;
  language: ScriptRuleLanguage;
  match: RuleMatch;
  name: string;
  note?: string;
  priority: number;
  sourceCode: string;
  sourcePath?: string;
  sourceType: ScriptRuleSourceType;
  workspaceId: string;
};

type ScriptRunEntry = {
  kind: "log" | "extraction" | "error";
  key?: string;
  level?: "debug" | "info" | "warn" | "error";
  message?: string;
  payloadJson?: string;
  sequence: number;
};

type ScriptSessionTrace = {
  durationMs: number;
  entries: ScriptRunEntry[];
  outcome: "success" | "skipped" | "runtimeError" | "timedOut" | "invalidResult";
  ruleId: string;
  stage: "request" | "response";
};
```

## 5.12 EncryptedTunnelSummary

一条经过 AIProxy、但因未命中启用中的 Include 白名单而盲转发（未解密）的 CONNECT 隧道。统计单位是**连接**，不是请求；记录带 `workspaceId`，Sessions 只展示当前活动工作区的记录，并在同一工作区、同一会话容器内按规范化 `host + port` 聚合。

```ts
type EncryptedTunnelStatus = "active" | "completed" | "failed" | "interrupted";

// 首版只上报 Include 未命中；Exclude / sslBlindHosts / 全局关闭 SSL 不进入该模型。
type EncryptedTunnelReason = "includeMiss";

type EncryptedTunnelSummary = {
  id: string; // 每次连接尝试唯一
  workspaceId: string;
  host: string; // 小写、已去空白
  port: number;
  reason: EncryptedTunnelReason;
  status: EncryptedTunnelStatus;
  startedAt: string; // RFC 3339 UTC，毫秒精度
  lastActivityAt: string; // RFC 3339 UTC，毫秒精度
  finishedAt?: string;
  connectMs?: number; // 仅成功拨号（含上游代理协商）的连接
  sentBytes: number; // 客户端 → 上游，成功转发
  receivedBytes: number; // 上游 → 客户端，成功转发
  clientAddress?: string;
};
```

状态语义：

- `active`：拨号中或转发中，尚未结束。
- `completed`：双向 relay 正常结束。
- `failed`：拨号失败或转发 I/O 错误；已转发字节保留。
- `interrupted`：空闲超时或停止代理/采集时强制结束；已转发字节保留。

字段约束：

- 时间统一为定宽 UTC RFC 3339（例如 `2026-12-14T05:59:38.000Z`），因此前后端可直接按字符串比较新旧。
- `connectMs` 只对成功拨号的连接出现；拨号失败的连接缺省，Overview 的平均连接时间也只统计有测量值的连接。
- `lastActivityAt` 是最后一次成功建立上游连接或成功转发字节的时间；空闲超时、转发结束或停止代理只更新 `finishedAt`，不得把“结束采集”当作隧道活动。
- 新记录不进入普通请求计数、Insights、HAR 导出或 MCP 会话检索；记录仅在本应用运行期间保留，清空会话时同步清除，退出应用后丢弃。

## 5.13 Protobuf / gRPC 共享类型 — `已实现`

权威 TypeScript 定义与运行时 guard / parser 位于 `packages/shared-types/src/protobuf.ts`（`index.ts` 重导出），Rust 侧由 `aiproxy-protobuf` 与桌面 / MCP 命令序列化结果对应（camelCase）。完整语义见 `docs/PROTOBUF_GRPC_DECODE_PLAN.md`。

```ts
type BodyLayerSource = "decoded" | "identity" | "undecoded" | "unknown";
type ProtobufPart = "request" | "response";
type ProjectionMode = "metadata" | "redacted-text" | "raw";
type TypeResolution =
  | "confirmed"        // 与已提交绑定精确匹配且描述符 SHA-256 一致
  | "candidate"        // 未确认候选预览（仅桌面 allowUnconfirmedPreview）
  | "ambiguous"        // 多个描述符集/方法命中
  | "missingDescriptor"
  | "missingType"
  | "unsupported"
  | "unconfirmedType"; // MCP 未确认结果 / 错误 details.resolution

type ProtobufMethodSummary = {
  service: string;
  method: string;
  path: string;                // "/package.Service/Method"
  inputType: string;
  outputType: string;
  clientStreaming: boolean;
  serverStreaming: boolean;
};

type ProtobufDescriptorSetSummary = {
  id: string;
  name: string;                // 导入文件名 stem；无 stem 回退原文件名
  fileName: string;            // 原始文件名
  sha256: string;              // 64 位小写十六进制内容摘要
  sizeBytes: number;           // 原始字节数，≤ 4 MiB
  createdAt: string;           // RFC 3339
  fileCount: number;
  messageCount: number;
  serviceCount: number;
  packageNames: string[];
  fileNames: string[];
  methods: ProtobufMethodSummary[];
};

type ProtobufMessageTypes = { descriptorSetId: string; messageTypes: string[] }; // 最多 5000 条

type ProtobufSessionBinding = {
  sessionId: string;
  part: ProtobufPart;
  descriptorSetId: string;
  descriptorSha256: string;    // 确认当时记录的摘要
  messageType: string;         // 完整消息全名
  serviceName?: string;
  methodName?: string;
  confirmedAt: string;         // RFC 3339
  bindingVersion: string;      // 由 confirmedAt + descriptorSha256 派生的稳定 64 位十六进制版本
};

type ProtobufSelection = {
  descriptorSetId?: string;
  sha256?: string;
  messageType?: string;
  service?: string;
  method?: string;
  source?: string;
};

type ProtobufError = { code: string; message: string; offset?: number };

type ProtobufFrame = {
  index: number;               // 恒等于 frames[] 数组下标与协议帧 index
  kind: "data" | "trailer";
  offset: number;              // 依 framing.offsetBasis 解释
  length: number;              // 该帧长度
  compressed: boolean;
  decoded: unknown | null;     // trailer 帧 / 失败帧为 null
  error?: ProtobufError;       // 帧级失败原因
};

// 进行中 gRPC 的桌面本地只读快照（不是 ProtobufDecodeResult；不进入 MCP / AI / HAR）
type LiveGrpcIssue =
  | "httpEncoding" | "invalidBase64" | "invalidFrame" | "truncatedFrame" | "frameTooLarge";
type LiveGrpcFrame = Omit<ProtobufFrame, "decoded" | "error"> & {
  sequence: number;            // 两个方向合并递增，从 1 开始；淘汰后不回收
  part: ProtobufPart;
  elapsedMs: number;           // 该帧记录时距本次 live session 开始的毫秒数
  available: boolean;          // false = 超限 / 无效 / 已不可读，不是空载荷
};
type LiveGrpcSnapshot = {
  sessionId: string;
  requestCount: number;        // 已记录请求帧总数（含 trailer、超限/无效帧与已淘汰帧）
  responseCount: number;
  droppedCount: number;        // 已从最旧一端淘汰的帧数 = 两方向计数之和 - frames.length
  issues: Array<{ part: ProtobufPart; reason: LiveGrpcIssue }>; // 按 part + reason 去重
  frames: LiveGrpcFrame[];     // 仅保留的最近至多 256 帧，sequence 严格递增
};
type GetLiveGrpcFrameInput = {
  sessionId: string;
  sequence: number;            // >= 1
  allowUnconfirmedPreview?: boolean; // 缺省 false：只返回 hex，不读取描述符、不解码
  descriptorSetId?: string;    // 仅在显式预览时使用；省略则按 RPC 路径跨集合匹配
};
type LiveGrpcFrameDetail = {
  hex: string;                 // 原始载荷前至多 1024 字节的小写十六进制，不含 5 字节帧头
  preview?: {
    descriptorSetId: string;
    messageType: string;
    frame: ProtobufFrame;      // 保留原 index / offset；decoded 走 redacted-text 投影
    partial: boolean;
  };
  previewError?: string;       // 仅错误码；与 preview 互斥，此时仍保留 hex
};

type StatusState = "ok" | "error" | "absent" | "invalid";
type GrpcStatus = {
  state: StatusState;
  code?: number;
  name?: string;
  message?: string;            // grpc-message 百分号解码后的文本（默认经脱敏投影）
  rawMessage?: string;         // 仅显式 raw 保留原始编码文本
  detailsBin?: string;         // 仅显式 raw 恢复；默认省略
  detailsPresent?: boolean;    // 默认视图只给存在性 / 长度
  detailsLength?: number;
  source?: string;
  reason?: string;
};

type BodyAvailability = "present" | "provablyEmpty" | "bodyUnavailable";
type ProtobufBodyCoverageReasons = {
  captureTruncated?: boolean;      // 抓包正文按 20 MB 上限截断
  decodeLimit?: boolean;           // wire 复杂度 / 解码 / 解压 / 帧数限额
  outputTruncated?: boolean;       // 输出预算早停（MCP 响应预算等）
  httpLayerUnresolved?: boolean;   // 外层编码来源无法证实
  decodeErrorFrames?: boolean;     // 存在失败帧
  unknownFields?: boolean;         // 当前 descriptor 未定义的不透明字段（schema 漂移）
  bodyUnavailable?: boolean;       // 正文不可用
};
type ProtobufBodyCoverage = {
  complete: boolean;               // 仅描述正文解码覆盖，不要求存在终止状态
  decodedDataFrameIndexes: number[];
  reasons: ProtobufBodyCoverageReasons;
};
type TerminationTrust = "valid" | "absent" | "invalid" | "conflicting";
type ProtobufTermination =
  | { applicability: "notApplicable" }  // 请求与裸 Protobuf；没有 trust 字段
  | {
      applicability: "responseRpc";
      trust: TerminationTrust;
      source?: string;
      code?: number;
      reason?: string;
    };

type ProtobufRedactionRecord = { path: string; rule: string; action: string };
type OmittedField = { path: string; reason: string; count: number };

type ProtobufFramingInfo = {
  kind: "grpc" | "grpcWebBinary" | "grpcWebText" | "rawProtobuf";
  offsetBasis: "body" | "decoded"; // gRPC-Web 文本为 decoded（Base64 解码后的字节层）
  encodingLayer: string;
  bodyLayerSource: BodyLayerSource;
  originalBodySizeBytes: number;
  decodedTransportSizeBytes: number;
};

type ProtobufDecodeResult = {
  resolution: TypeResolution;
  selection?: ProtobufSelection;
  frames: ProtobufFrame[];
  status: GrpcStatus;
  bodyAvailability: BodyAvailability;
  bodyAvailabilityReason?: string; // 如 captureBodyDropped / bodyReadFailed / captureStateUnknown
  bodyCoverage: ProtobufBodyCoverage;
  termination: ProtobufTermination;
  partial: boolean;                // bodyAvailability=bodyUnavailable 或 bodyCoverage.complete=false
  framing?: ProtobufFramingInfo;
  redactions?: ProtobufRedactionRecord[];
  omittedFields?: OmittedField[];
};

type DecodeSessionProtobufInput = {
  sessionId: string;
  part: ProtobufPart;
  descriptorSetId?: string;
  messageType?: string;
  allowUnconfirmedPreview?: boolean; // 仅桌面候选预览；MCP 不提供
};
type ConfirmProtobufSessionBindingInput = {
  sessionId: string;
  part: ProtobufPart;
  descriptorSetId: string;
  messageType: string;
  serviceName?: string;
  methodName?: string;
};
type ImportProtobufDescriptorSetResult = {
  descriptorSet: ProtobufDescriptorSetSummary;
  duplicate: boolean;               // 内容 SHA-256 已存在，返回已有记录
};

// Compare / AI：正文完整覆盖与可见字段相等分开表达
type ProtobufSchemaComparison = {
  sameSchema: boolean;
  sameMessageType: boolean;
  sameDescriptorSet: boolean;
  sameDescriptorSha256: boolean;
  sameRpcMethod: boolean;
  differences: string[];
};
type ProtobufComparison = {
  visibleFieldsEqual: boolean;      // 默认投影下“可见字段无差异”
  coverageComplete: boolean;
  partial: boolean;
  omittedFields: OmittedField[];
  schemaComparison: ProtobufSchemaComparison;
  uncomparedFrameIndexes?: number[];
};
type ProtobufCompareCoverage = {
  complete: boolean;
  leftComplete: boolean;
  rightComplete: boolean;
  partial: boolean;
  reasons: string[];
  uncomparedFrameIndexes: number[];
};
type ProtobufCompareComparison = {
  visibleFieldsEqual: boolean;
  omittedFields: OmittedField[];
  partial: boolean;
};

// 完成信号只来自已提交的 session_completions
type SessionCompletionRecord = { sessionId: string; sequence: number };
```

语义约束：

- **结构稳定**：`frames[]` 按协议帧顺序逐帧占位（DATA 与 TRAILER 都在数组内），`index` 恒等于数组下标；trailer 帧 `decoded: null`；失败帧保留 `error` 不丢帧、不移动后续索引。单帧、多帧与裸 Protobuf 使用同一结构。
- **三组独立信号**：`bodyAvailability` 只表达正文引用 / 捕获状态（`present` = 引用可读；`provablyEmpty` = 证实未发送正文，仅此时可视为零帧完整；`bodyUnavailable` = 不可读、被预算丢弃或缺少引用且无法证实为空）；`bodyCoverage` 只表达可证实正文的解码覆盖；`termination` 只表达响应终止证据可信度。请求与裸 Protobuf 的 `termination` 为 `notApplicable`，不因此置 `partial`；响应正文完整但缺状态时 `bodyCoverage.complete=true` 且 `termination.trust="absent"`，不得判成功；`bodyUnavailable` 时 `partial=true`，不得宣称为零帧完整。
- **覆盖原因**：`partial=true` 当且仅当 `bodyAvailability === "bodyUnavailable"` 或 `bodyCoverage.complete === false`。任一原因（含 `outputTruncated`）使 `complete=false`；完整结果要求 `complete=true` 且无原因。
- **脱敏输出约束**：默认 `redacted-text` 在投影后才进行 diff / JSONPath / 搜索匹配 / 脱敏记录：`bytes` 与 `google.protobuf.Any` 仅保留类型与长度标记（如 `{"$type":"bytes","length":32,"omitted":true}`），map 等动态键替换为不回显的稳定占位（如 `<key#1>`），字符串字段与状态文本经 `Redactor` 脱敏并写入 `redactions[]`；`grpc-status-details-bin` 仅暴露存在性与长度；Hex 预览不属于任何 MCP / AI / 导出结构。`metadata` 模式不含解码值、状态消息文本、`detailsBin` 或不透明二进制。`raw` 模式（需 `readRawBodies`）恢复真实值、`bytes` 标准 Base64 与真实 map 键，仍受预算与限额约束。
- **数值与枚举**：解码 JSON 使用 proto 的 `json_name`（默认 lowerCamelCase）；64 位整数以十进制字符串输出；枚举输出名称，未知数值保留数字；`proto3` 未出现在 wire 上的默认值字段不补出。
- **Schema 差异**：`schemaComparison` 独立于投影后的 JSON 相等性；两侧描述符 SHA-256、消息类型、描述符集或 RPC 方法不同须显式呈现，不得暗示业务含义相等。

## 5.14 Interactive gRPC Client Shared Types — `已实现`

权威定义位于 `packages/shared-types/src/grpc-client.ts` 并经 `index.ts` 重导出；Rust 序列化来源是 `aiproxy-proxy-core` 的 `grpc_client`。这是 **Compose 主动直连调用** 的契约，独立于抓包会话、`decode_session_protobuf` 与实时只读帧时间线。

```ts
type StartGrpcClientCallInput = {
  callId: string;                    // 前端生成，非空、≤128、不可含控制字符；活动期不得重复
  url: string;                       // 仅 origin：http:// 为 h2c，https:// 为 TLS+h2
  methodPath: string;                // "/pkg.Service/Method"，来自所选描述符方法
  descriptorSetId: string;           // 已导入的不可变 descriptor set
  metadata: HeaderEntry[];           // 自定义 metadata；-bin 值按标准 Base64 解码
  initialMessageJson?: string;       // 非 client-streaming 必填；client-streaming/bidi 可省略
};

type GrpcClientStarted = {
  callId: string;
  service: string;
  method: string;
  path: string;
  inputType: string;
  outputType: string;
  clientStreaming: boolean;
  serverStreaming: boolean;
};

type GrpcClientEvent =
  | { callId: string; sequence: number; elapsedMs: number; kind: "responseHeaders"; headers: HeaderEntry[]; metadataTruncated?: boolean }
  | { callId: string; sequence: number; elapsedMs: number; kind: "requestMessage"; index: number; sizeBytes: number; message: unknown }
  | { callId: string; sequence: number; elapsedMs: number; kind: "responseMessage"; index: number; sizeBytes: number;
      message?: unknown; decodeError?: string; decodeErrorMessage?: string }
  | { callId: string; sequence: number; elapsedMs: number; kind: "finished"; ok: boolean;
      statusCode?: number; statusName?: string; statusMessage?: string; errorCode?: string;
      trailers: HeaderEntry[]; metadataTruncated?: boolean; durationMs: number };

const GRPC_CLIENT_EVENT_NAME = "grpc-client-event";
const GRPC_CLIENT_MAX_MESSAGE_JSON_BYTES = 8 * 1024 * 1024;
const GRPC_CLIENT_MAX_MESSAGE_BYTES = 4 * 1024 * 1024;
const GRPC_CLIENT_MAX_ACTIVE_CALLS = 16;
const GRPC_CLIENT_MAX_METADATA_ENTRIES = 256;
```

- `parseGrpcClientStarted` / `parseGrpcClientEvent` 严格校验字段类型、安全整数、事件 kind、Metadata 列表的每一项和可选的 `metadataTruncated` 标志、`finished.ok` 时必须有 `statusCode=0` 且无 `errorCode`、响应消息的 `message` 与 `decodeError` 互斥；解析失败抛 `INVALID_GRPC_CLIENT_PAYLOAD`，**错误 details 不包含原始 message 内容**。
- 事件 `sequence` 在同一调用内从 1 单调递增，`elapsedMs` 从调用开始计时；前端只接受匹配当前 `callId` 且未重复的 sequence，并按 sequence 排序。发送事件前会先缓冲后端在 `start` 返回前产生的事件。
- `responseHeaders.headers`、`trailers` 使用现有 `HeaderEntry`；二进制值以标准 Base64 文本表示。最终 gRPC 状态由 `finished.statusCode/statusName/statusMessage` 表达，不以是否存在 `grpc-status` 文本头替代。
- 二进制元数据按逗号拆分后，响应头和尾部元数据分别最多显示 256 项。超出时仅保留前 256 项并标记 `metadataTruncated=true`，调用的最终状态仍然有效。前端兼容旧版发送的超长列表。
- 直连 gRPC 的非空错误详情以 Base64 追加为 `grpc-status-details-bin`，计入尾部元数据限额。传输驱动发生可展开的 panic 时使用 `GRPC_CLIENT_DRIVER_FAILED` 结束调用，并按调用实例释放注册表名额。

## 6. Command Specification

## 6.1 Proxy Commands

### `start_proxy`

用途：

- 启动本地代理服务
- 代理默认绑定到 `0.0.0.0`（所有网络接口），支持局域网内手机等设备连接
- 当 `enableSsl` 为 `true` 时，代理同时提供根证书下载端点 `GET /aiproxy-ca.crt`

请求：

```ts
type StartProxyInput = {
  workspaceId: string; // 当前激活代理预设 ID
  port?: number;
  enableSsl?: boolean;
  enableHttp2?: boolean;  // default true
};
```

响应：

```ts
type StartProxyOutput = ProxyStatus;
```

失败场景：

- 端口被占用
- 代理预设不存在或持久化策略解析失败。上游代理、TLS 校验与 SSL 规则损坏时拒绝启动，待修复对应字段后再试。
- 代理启动失败

失败时状态约定（P1-2）：

- 若失败发生在**旧监听器已关闭之后**（重启/换端口场景），命令返回 `Err`，同时把状态复位的效果写入 `get_bootstrap_status`：`running = false`、`startedAt = null`，并刷新 `agent-status.json`。
- 若重启失败且旧监听已关闭，会尝试交还系统代理。以刷新后的 `systemProxyEnabled` 和 `systemProxyRecoveryWarning` 判断是否需要手动恢复。
- 若失败发生在关闭旧监听器之前（如端口参数非法），旧代理保持运行，状态不变。

### `stop_proxy`

请求：

```ts
type StopProxyInput = {
  workspaceId: string;
};
```

响应：

```ts
type StopProxyOutput = ProxyStatus;
```

停止顺序与收尾（P2-1）：

- 关闭监听器后，旧 HTTP/1.1 与 HTTP/2 连接不再接纳新的请求，停止接受新的上游拨号。
- 采集器最多等待 3 秒排空队列。超时会取消尚未进入写入阶段的工作，已经持有生命周期锁的写入会继续收尾，完成通知可能晚于停止返回。后续删除、清空和写入均需等待它释放锁。
- 已建立的连接（长连接 WebSocket、挂起的上游请求）不保证在停止时立即关闭；它们持有的发送端会让采集器继续存活，直到宽限期结束。

### `get_bootstrap_status`

请求：

```ts
type GetBootstrapStatusInput = Record<string, never>;
```

响应：

```ts
type GetBootstrapStatusOutput = ProxyStatus;
```

### `get_port_occupant`

用途：

- 解析当前占用指定 TCP 端口的进程（PID + 名称），供端口占用时「结束占用进程并用原端口重启代理」使用。
- 跨平台：Unix 用 `lsof`，Windows 用 `netstat` + `tasklist`。无法确定占用者（端口空闲、Linux 缺 `lsof` 等）返回 `null`，不报错。

请求参数：`{ port: number }`（`invoke("get_port_occupant", { port })`）。

响应：

```ts
type GetPortOccupantOutput = PortOccupant | null;
// PortOccupant = { pid: number; name: string }
```

失败场景：系统命令执行失败或解析异常时返回 `null`（静默降级为仅「更换端口」），不抛错。

### `kill_proxy_port_process`

用途：结束占用代理端口的进程，使代理能在原端口重启。**TOCTOU 防护**：后端 kill 前用 `find_port_occupant(port)` 重新核对当前占用者 pid（+ name 若提供）仍匹配，不匹配则拒绝，避免 PID 复用后误杀无关进程。

请求：

```ts
type KillPortProcessInput = {
  port: number;
  pid: number;
  name?: string; // 占用者名称辅助校验，若提供则需匹配
};
```

响应：`void`。

失败场景：

- `PROCESS_CHANGED`：占用进程已变化（PID/名称不再匹配）→ 前端应重新查询占用者。
- `INVALID_INPUT`：拒绝结束保留进程（PID 0；Windows 额外拒绝 PID 4）。
- 权限不足 / 进程已退出：底层 kill（Unix `kill -9` / Windows `taskkill /F`）失败。

### `list_sessions`

用途：

- 返回当前应用内存中的已捕获会话列表，HAR 导入的本地会话由前端合并展示

请求：

```ts
type ListSessionsInput = Record<string, never>;
```

响应：

```ts
type SessionSummary = {
  id: string;
  method: string;
  host: string;
  path: string;
  protocol: string;
  scheme?: string;
  httpVersion?: string;
  transportProtocol?: string;
  applicationProtocol?: string;
  startedAt: string;
  finishedAt: string;
  durationMs: number;
  sizeBytes: number;
  statusCode: number;
  url: string;
  responseMimeType?: string;
  failure?: SessionFailure;
};

type ListSessionsOutput = SessionSummary[];
```

### `enable_system_proxy`

请求：

```ts
type EnableSystemProxyInput = Record<string, never>;
```

响应：

```ts
type EnableSystemProxyOutput = ProxyStatus;
```

### `disable_system_proxy`

请求：

```ts
type DisableSystemProxyInput = Record<string, never>;
```

响应：

```ts
type DisableSystemProxyOutput = ProxyStatus;
```

## 6.2 Proxy Preset Commands（兼容 workspace 命名）— 已实现

这些命令当前由 `Settings` 页中的 `Proxy Presets` 区块调用。

### `list_workspaces` — 已实现

响应：

```ts
type ListWorkspacesOutput = Workspace[];
```

### `create_workspace` — 已实现

请求：

```ts
type CreateWorkspaceInput = {
  name: string;
  proxyPort: number;
  sslEnabled?: boolean;
};
```

响应：

```ts
type CreateWorkspaceOutput = Workspace;
```

### `load_workspace` — 已实现

请求：

```ts
type LoadWorkspaceInput = {
  workspaceId: string;
};
```

响应：

```ts
type LoadWorkspaceOutput = Workspace;
```

### `update_workspace` — 已实现

请求：

```ts
type UpdateWorkspaceInput = {
  workspaceId: string;
  name?: string;
  proxyPort?: number;
  sslEnabled?: boolean;
  http2Enabled?: boolean;
  // H3: enable/disable upstream TLS certificate verification for new
  // HTTPS/WSS connections in this workspace. Omit to leave unchanged.
  verifyUpstreamTls?: boolean;
  // H3: hostnames always TLS-verified even when verifyUpstreamTls is false
  // (a per-host allowlist). Array form (matches Workspace.tlsVerifyHosts);
  // the backend serializes it to the JSON-encoded DB column. Omit to leave
  // unchanged.
  tlsVerifyHosts?: string[];
  // Hostnames for which SSL decryption is disabled while the workspace
  // sslEnabled switch stays on (privacy / certificate-pinning escape hatch).
  // Array form (matches Workspace.sslBlindHosts); omit to leave unchanged.
  sslBlindHosts?: string[];
  // 上游（链式）代理设置。省略表示不变；传入 `enabled: false` 表示保留
  // 配置但改为直连。下次 start_proxy / 重启时生效。
  upstreamProxy?: UpstreamProxySettings;
  // 逐域名 SSL 代理策略。省略表示不变。下次 start_proxy / 重启时生效。
  sslProxying?: SslProxyingSettings;
};
```

响应：

```ts
type UpdateWorkspaceOutput = Workspace;
```

> **H3 行为说明**：每条新上游连接的有效校验决策为 `verifyUpstreamTls || tlsVerifyHosts.contains(host)`（大小写不敏感、去空白）——即白名单内的 host 即使总开关关闭也会被校验。`true`（或 host 命中白名单）时依据系统根证书校验上游证书（无效/自签名被拒）；`false`（默认）保持 NoOp verifier，接受任意上游证书（其通告的签名校验方案委托 crypto provider，见 §9）。开关在新连接上生效（已建立的连接不强制断开）。`start_proxy` / 重启会按当前 workspace 的设置解析进 `ProxyConfig`。

> **SSL 按 host 解密开关**：`sslBlindHosts` 内的 host 在 CONNECT 阶段直接盲通（不终止 TLS、不捕获解密后的明文），即使 workspace 级 `sslEnabled` 保持开启——既是隐私合规控制，也是绕过证书固定（pinning）的手段。匹配为大小写不敏感、去空白（复用 `host_in_allowlist`）。修改通过 `update_workspace` 持久化，代理运行时在 `start_proxy` / 重启后按新列表解析生效。

### `test_upstream_proxy` — 已实现

对给定的上游代理配置发起一次真实握手，用于在保存前验证配置。

请求：

```ts
type TestUpstreamProxyInput = {
  // 直接来自设置表单，而不是读取 workspace，因此可以先验证再保存。
  // 无论 settings.enabled 为何都会执行探测。
  settings: UpstreamProxySettings;
  probeHost?: string;  // 默认 www.apple.com
  probePort?: number;  // 默认 443
};
```

响应：

```ts
type UpstreamProxyProbeResult = {
  success: boolean;
  elapsedMs: number;      // TCP 连接 + 代理 TLS（如有）+ 协议握手总耗时
  error?: string | null;  // 失败原因，成功时为空
  probeTarget: string;    // 回显探测目标，形如 "www.apple.com:443"
};
```

> **说明**：探测会**忽略绕行列表** —— 用户测的是代理本身，若探测目标恰好命中绕行规则而变成直连并报成功，会掩盖真实的配置错误。

> **上游代理行为说明**：
>
> - 三个出站连接点（CONNECT 盲转发、HTTP/MITM 转发、WebSocket 上游）统一经由 `dial_target` 拨号，因此四类流量行为一致。
> - **例外：Compose/Replay 直发**。`send_direct_request`（Compose 面板与请求重放）**有意直连**、不经由上游代理，对应会话的 `viaUpstreamProxy` 为 `undefined`（无路由决策可报告）而非 `false`。在链式代理工作区里重放会绕过上游代理的路由/出口选择，这是当前文档化的取舍。
> - **无自动回退**：上游代理不可用时请求直接失败，不会退化为直连——静默绕过会泄漏用户明确要求经由代理的流量。
> - **域名交给代理解析**：未配置 DNS 覆盖时，目标以主机名形式传给上游代理（SOCKS5 `ATYP=domain` / CONNECT authority），使 Clash 等规则代理的域名分流生效；配置了 DNS 覆盖时覆盖 IP 优先，作为显式用户指令。
> - `https` 协议下到代理那一跳的证书**始终**依据系统根证书校验，与 workspace 的 `verifyUpstreamTls` 无关——后者管的是被拦截目标的证书，而代理凭据要经过这一跳传输。
> - 配置在代理服务器生命周期内固定，修改后需重启代理生效（保存时若代理在运行会自动重启）。

### `default_ssl_proxying_exclusions` — 已实现

返回内置的推荐排除域名列表，供设置页的「恢复推荐列表」按钮使用。

请求：无参数。

响应：`string[]`

> **说明**：推荐项维护在 `packages/shared-types/src/ssl-proxying-defaults.json`。Rust 通过 `include_str!` 加载同一文件，前端 non-Tauri 回退也直接导入该文件；`default_ssl_proxying_exclusions` 返回其解析结果，避免运行时、设置页与开发预览各自维护一份列表。

> **SSL 代理行为说明**：
>
> - **判定顺序**：`exclude` 优先于 `include`。exclude 是用户在 App 出问题时的逃生舱，不能被宽泛的 include 规则击穿。
> - **总开关 + 条目开关**：`includeEnabled` / `excludeEnabled` 是两个列表的总开关；每条规则带独立的 `enabled` 开关，关闭的条目保留但不生效。
> - **两种模式**：`includeEnabled=false` ⇒ 解密所有未被排除的域名（默认，保持历史行为）；`includeEnabled=true` ⇒ 仅解密 include 中已启用的条目，其余原样盲转发。
> - **旧数据迁移**：升级前保存的 `{ include: string[], exclude: string[] }` 在反序列化时自动迁移为条目形式（`includeEnabled = include 非空`、`excludeEnabled = true`、条目均 `enabled`），行为保持不变。
> - **缺字段安全回退**：新格式缺少 `excludeEnabled` 时按 `true` 处理；缺少 `exclude` 时回退到推荐排除表。只有显式写入 `"exclude": []` 才是空排除表，避免部分或损坏的持久化数据静默关闭证书绑定保护。
> - **推荐表范围**：只包含有明确证据会导致 App/平台流程失败的证书绑定端点；不得用 `*.googleapis.com`、`*.gstatic.com`、`*.googleusercontent.com` 等大范围通配降低噪音，静态资源与普通 API 噪音应由 Focus / Ignore 处理。
> - **模式匹配语法**与上游代理绕行列表一致（`crates/proxy-core/src/host_pattern.rs` 共用实现）：精确域名、`*.example.com` / `.example.com` 后缀（含 apex）、CIDR（仅对 IP 字面量目标生效）、`*` 通配全部。IPv6 字面量在规则与目标两侧都接受带/不带方括号、带/不带尾点 FQDN 点的写法并归一后比较。
> - **未解密 ≠ 未转发**：被排除的域名走盲转发（`tunnel_blind_relay`），App 功能不受影响，只是看不到明文。这与 `ssl_enabled=false` 的全局关闭是同一条代码路径。
> - **仅在 `ssl_enabled` 为 true 时生效**：拦截本身关闭时没有可缩放的范围，此时 `ProxyRuntimeConfig.ssl_proxying` 为 `None`。
> - 配置在代理服务器生命周期内固定，修改后需重启代理生效（保存时若代理在运行会自动重启）。

## 6.3 Session Commands

### `list_sessions`

请求：

```ts
type ListSessionsInput = Record<string, never>;
```

响应：

```ts
type ListSessionsOutput = SessionSummary[];
```

会话保留（P2-3）：

- 该命令按加入缓存的先后顺序返回摘要。相同 ID 更新时位置不变。单次运行的保留上限为 `15000` 条，超出时优先淘汰最早加入且主机未被聚焦的会话。全部主机都被聚焦时淘汰最早加入的会话。
- 同一批次内移出后又重新加入的会话会保留。最终淘汰的会话在 SQLite 删除提交后发出 `session-remove`，同时清理对应的详情、WebSocket 消息及正文文件。提交失败会恢复摘要并在后续写入时重试，期间可能暂时超过上限。
- 会话本身不跨启动持久：桌面端启动时会清空会话存储，因此上述上限是「单次运行」的保留窗口，而不是跨启动的历史配额。
- 淘汰在会话生命周期锁内完成。数据库删除成功后记录 `session_summary_evicted_and_deleted`。正文回收失败会单独记录，残留文件在清空或下次启动时清理。

### `list_encrypted_tunnels`

请求：

```ts
type ListEncryptedTunnelsInput = Record<string, never>;
```

响应：

```ts
type ListEncryptedTunnelsOutput = EncryptedTunnelSummary[];
```

行为约束：

- 返回本次应用运行期间、当前桌面运行时内存中的 Encrypted 隧道快照，按 `startedAt` 升序排列（同时间按 `id`），保证前端首次渲染顺序稳定。
- 内存缓存上限 `5000` 条；超出时优先回收最早结束的连接，只有全部仍处于 `active` 时才回收最早开始的连接。被回收的 ID 通过 `encrypted-tunnels-removed` 通知前端。
- `clear_sessions` 会同步清空该缓存并记录清空 cutoff；早于 cutoff 开始的延迟事件被丢弃，避免清空前的连接在清空后重新出现。cutoff 与清空事件在同一临界区内写入，保证清空后开始的连接其更新一定排在清空事件之后。SQLite 删除期间收到的旧隧道更新会暂存：清空成功则丢弃；清空失败时与清空瞬间的快照按连接 ID 合并（保留更新的终态和字节），随后随 `sessions-restored` 一起恢复。
- 停止代理时，仍处于 `active` 的隧道会被标记为 `interrupted` 并通过 `encrypted-tunnel-upsert` 推送，避免永久活跃记录。

### 测试时间线（MCP）

测试时间线只通过 MCP 工具提供，不提供桌面 IPC 或界面入口。写操作由桌面端经本地控制通道执行，沿用 `controlCapture` 权限和操作审计；读操作由 sidecar 直接只读数据库，需要 `readSessions`，不要求桌面端正在运行。

写工具：

| 工具 | 返回 |
| --- | --- |
| `create_test_timeline({ name, timelineId? })` | `{ id, name, createdMs, finishedMs }` |
| `mark_test_case({ timelineId, caseName, markerId?, caseId?, launch?, app?, note? })` | `{ id, timelineId, caseName, startedMs, caseId?, launch?, app?, note? }` |
| `finish_test_timeline({ timelineId })` | 已结束的时间线 |

读工具：

| 工具 | 返回 |
| --- | --- |
| `list_test_timelines()` | `{ items }`，按创建时间倒序排列 |
| `list_test_case_markers({ timelineId })` | `{ items }`，按写入顺序排列；每项带 `requestCount` 与可选元数据 |
| `list_test_case_requests({ markerId, after?, limit? })` | `{ items, hasMore, nextAfter }`，每页最多 100 条。下一页的 `after` 取上一页的 `nextAfter` |

`mark_test_case` 的 `caseId` 用于把同一用例的多次启动归为一组；`launch`、`app`、`note` 为可选标签，和名称一样去掉首尾空白，空字符串归一为缺省值。这些字段不参与时间窗计算，只用于调用方回写清单。

时间戳取桌面时钟的 Unix 毫秒。请求按开始时间落入同一时间线的半开区间，从当前标记起，到下一标记或结束时间为止。同一毫秒的多个标记以最后写入者为准。结果来自本机已保存的会话，可能包含同时发生的后台流量。清理会话存储时，桌面端启动清理和全量 `clear_sessions` 都会同时清空时间线与标记。

`list_test_case_requests` 只返回会话摘要。需要 `event`、`deeplink`、`deeplink_source` 等消息体字段时，用返回的 `id` 调用 `get_session_fields`；字段抽取沿用现有的脱敏、预算和分页规则。

名称去掉首尾空白后为 1–256 字节。可选 ID 支持 1–128 个 ASCII 字母、数字、连字符和下划线，缺省时由桌面生成。同一 ID 和相同参数重试返回原记录；元数据不同则返回 `INVALID_ARGUMENT`。重复结束保留首次结束时间。

### `get_session_detail`

桌面库在一次查询中读取详情与摘要。若最近一次写入失败，优先返回未持久化的最新详情，临时缓存最多保留 50 条且估算总量不超过 16 MiB。超限后返回 `INTERNAL_ERROR`，不会回读上一版等待中的详情。未提交的终态不会触发 `session-completed`。

请求或响应正文的捕获状态为 `Dropped`，或为 `Present` 但缺少正文引用时，返回 `{ inlineText: "", sizeBytes: 0, truncated: true }`。此处的 0 仅表示没有可用字节，原始长度未知。HAR 导出保留不完整标记，导入后 Repeat 仍禁止发送这类请求。已确认的空正文保持原有语义。

请求：

```ts
type GetSessionDetailInput = {
  sessionId: string;
};
```

响应：

```ts
type GetSessionDetailOutput = SessionDetail;
```

当前阶段约束：

- 仅当会话确实不存在（缓存未命中且数据库无对应行）时返回 `SESSION_NOT_FOUND`；DB 查询、IO、锁 poison 或行内 JSON 字段解码失败必须返回结构化错误，不得伪装为 `SESSION_NOT_FOUND`。IPC loader 只在真正无行时返回 `Ok(None)`。
- **错误分类与重试（WP-04C）**：SQLite busy/locked 返回 `SESSION_DETAIL_BUSY`，临时 I/O 失败返回 `SESSION_DETAIL_IO_ERROR`；行内 JSON/列类型解码或结构不兼容返回 `SESSION_DETAIL_DECODE_ERROR`；`DB_POISONED` 与延迟加载片段缺失（`SESSION_DETAIL_FRAGMENT_NOT_FOUND`）为确定性失败。未分类错误保留 `INTERNAL_ERROR`。前端只对 `SESSION_DETAIL_BUSY` / `SESSION_DETAIL_IO_ERROR` 自动重试最多 2 次；其余错误（包括 `SESSION_NOT_FOUND`、`SESSION_DETAIL_DECODE_ERROR`、`SESSION_DETAIL_FRAGMENT_NOT_FOUND`、`DB_POISONED`、`INTERNAL_ERROR`）首次失败即进入错误态，提供“重新加载详情”整条查询手动重试入口，不自动重试。
- `requestHeaders` 与 `responseHeaders` 返回真实抓包头信息
- `requestBody` 与 `responseBody` 对小体积内容优先返回 `inlineText`，非 UTF-8 内容回退到 `base64Text`
- **大上传截断（P1-2）**：请求体超过 20 MiB 时不再一律返回 413。无需完整请求体的请求走流式透传，上游收到完整字节；`requestBody` 只保存前 20 MiB 前缀，`truncated=true`。完整发送时 `sizeBytes` 为客户端请求体总大小；流式上传未完成（客户端超时/断开、上游提前响应）时 `sizeBytes` 保留实际已读字节（仅当 `body` 完全未被 poll 且上游提前响应时回退为声明的 `Content-Length`），并以 `truncated=true` 表达不完整；零字节前缀但 `truncated=true && sizeBytes>0` 仍返回 `requestBody`（内容为空）以便 UI/Repeat 识别不完整正文。请求阶段 rewrite/Map Local/请求脚本/请求断点/请求阶段 throttle **或任意匹配的 response 阶段 script**（`onResponse` 可观察请求体）命中时保持完整缓冲，超限返回 413 且错误文本带原因；WS upgrade 同样缓冲。仅命中 Map Remote 时，先按候选映射目标评估请求脚本、response 阶段 script、请求断点与按真实弱网配置重选后的请求阶段 throttle，均不命中才流式并只执行一次映射（单条 success trace；候选目标构造失败仍缓冲/413，小请求保持 failed trace 与原地址转发）；映射目标上的仅响应阶段弱网不阻止流式，并必须按映射后的目标执行。合法映射目标拨号失败沿用上游失败语义，不向原地址重发。流式请求体阶段停滞超过 `ClientBodyRead` 返回 408；body 完成后等待响应头使用独立的完整 `UpstreamRequest` 预算。超过 20 MiB 的 *响应* `truncated` 语义保持不变
- 大体积 raw/body 内容可返回 `rawRequestDeferred`、`rawResponseDeferred`、`textDeferred`、`base64Deferred`，由 `get_session_detail_content` 按需加载
- 当 `BodyReference.truncated` 为 `true` 时，UI 在请求和响应 Inspector 面板中显示 Alert 警告提示用户 body 已被截断
- 代理捕获会话的 `timing` 由 `TimingConnector`（hyper）采集，其中 **新建上游连接** 时 `dnsMs`、`connectMs`、`tlsMs` 为实测值，并置 `connectionReused: false`；**复用连接池中的连接** 时置 `connectionReused: true`，`dnsMs`/`connectMs` 为 0、`tlsMs` 缺省，UI 据此显示「复用连接」而不是 0 ms / 缺数据。`waitingMs`、`responseReadMs`、`totalMs` 始终有值
- `connectionWaitMs` 记录请求在上游连接池里排队的时间（等另一条同主机请求的在途拨号完成，或等 h1 连接释放）。并发冷连接时它会达到与拨号同量级的数百毫秒，此时 `dnsMs`/`connectMs` 为 0（本请求没有拨号），若只展示连接阶段会表现为「总时长 > 各阶段之和」，因此 UI 在 `connectionWaitMs > 0` 时单独显示「连接等待」
- `requestSendMs`（以及由它推导的请求结束时间、请求速度）对代理捕获会话**始终缺省**：hyper 的 `send_request` 只在拿到响应头之后才 resolve，「请求写完」这一边界在当前架构下不可观测。仅 `"har-import"` 的会话会填充该字段
- mock / Map Local / script 合成响应没有出网，`connectionReused` 缺省，UI 对连接类阶段显示 `N/A`
- `timingSource` 标识 timing 数据来源：`"proxy"`（代理捕获，全阶段）、`"compose"`（Compose 发送，仅部分阶段）、`"har-import"`（HAR 导入，取决于原始数据）
- Compose 发送的请求通过 hyper 直连，仅提供实际可观测的 `totalMs`、`waitingMs`、`responseReadMs` 等阶段

### `get_session_detail_content`

请求：

```ts
type GetSessionDetailContentInput = SessionDetailContentRequest;
```

响应：

```ts
type GetSessionDetailContentOutput = SessionDetailContentPatch;
```

说明：

- 用于按需加载详情中被延迟的 raw request / raw response / request body / response body 内容
- 错误语义与 `get_session_detail` 一致：只有会话真正缺失才返回 `SESSION_NOT_FOUND`；DB 查询/解码失败使用同一套 `SESSION_DETAIL_*` 分类（锁 poison 为 `DB_POISONED`，未分类错误为 `INTERNAL_ERROR`）。请求的延迟正文/原始消息对应的文件片段不存在时返回 `SESSION_DETAIL_FRAGMENT_NOT_FOUND`（确定性失败，不自动重试）
- 前端通过 `mergeSessionDetailContent()` 合并 patch，避免列表轮询或详情首屏携带大体积 payload
- `includeResponseBodyBase64` 用于媒体预览场景：当响应 MIME 类型为 `image/*`、`audio/*`、`video/*` 时，前端切换到 Preview Tab 后按需请求 base64 数据，构造 data URI 进行行内渲染

### `save_media_file`

请求：

```ts
type SaveMediaFileInput = {
  base64Content: string;
  path: string;
};
```

响应：

```ts
type SaveMediaFileOutput = string; // 保存的文件路径
```

说明：

- 用于媒体预览区的「另存为...」功能，将 base64 编码的媒体内容解码后写入用户通过文件对话框选择的路径
- 前端通过 Tauri `dialog.save()` 获取目标路径，再调用此命令写入文件

### `clear_sessions`

请求：

```ts
type ClearSessionsInput = { importCutoff?: number };
```

响应：

```ts
type ClearSessionsOutput = void;
```

说明：

- 清空全部会话及关联的测试时间线、用例标记。会话、详情、WebSocket 消息与测试时间线数据在同一个 SQLite 事务中删除。任何一步失败都会回滚整个事务并保留正文文件。Agent 控制返回实际删除的会话数。界面按用户的确认设置处理清空操作。
- 桌面调用时传入渲染进程当前 HAR 导入序号 `importCutoff`，原生层通过 `sessions-cleared` 原样传回。序号之后的导入保留在原标签中。Agent 和旧版未传序号时以事件送达时的导入集合为准。
- 响应速度与持久性解耦：缓存镜像与 `sessions-cleared` 事件在 SQLite 删除**开始前**发出，界面列表立即清空（SQLite 的级联删除耗时随历史数据总量线性增长，列表不应等待它）；命令本身仍在事务提交后才返回，成功返回即代表清空已持久化，Agent 控制语义不变。
- SQLite 删除在命令内同步提交，提交成功后旧会话不会在重启后复活。Body Store 不再逐个同步删除消息体文件：后端把整个 `bodies/` 目录原子重命名为同级的 GC tombstone，并立即重建空目录，然后由后台线程删除 tombstone。因此清空耗时不随消息体文件数量线性增长，命令返回也不依赖所有文件已从磁盘释放。
- 后台删除失败不会把已经提交的数据库清空回滚：旧消息体已不在活动目录中，残留 tombstone 会在下次启动时继续清理；只有目录摘除失败且同步回退删除也失败时，才返回 `BODY_DELETE_FAILED`。
- 数据库清理失败时，后端把清空前的缓存快照重新写回缓存，并发射 `sessions-restored`（携带仍然存活的摘要列表）让前端重建列表，命令仍返回结构化错误。数据库已提交但 Body 清理失败时返回 `BODY_DELETE_FAILED`，`details` 含 `deletedCount`、`sessionsCleared=true` 和 `bodyCleanupError`；此时缓存与 `sessions-cleared` 事件仍按数据库的最终状态同步，避免 UI 长期显示已不存在的 Session。
- 桌面端在取得会话生命周期锁时划定清空边界，事务提交成功后才启用该边界。清空前已进入捕获队列的会话及其迟到终态不会重新出现。清空后产生的新抓包可以与旧消息同批到达，逐项处理。清空失败时原有请求继续接收终态。
- 可观测性：清空命令记录 `clear_sessions_started`、`clear_sessions_completed`、`clear_sessions_completed_with_body_cleanup_error` 与 `clear_sessions_failed`；完成日志包含 `lock_wait_ms`、`db_lock_wait_ms`、`db_delete_ms`、`body_detach_ms`、`cache_clear_ms`、`gc_scheduled` 与 `total_ms`。后台 GC 记录 `body_gc_started` / `body_gc_succeeded` / `body_gc_failed`，启动清理记录 `body_gc_startup_cleanup_*`。

### `delete_sessions`

请求：

```ts
type DeleteSessionsInput = {
  sessionIds: string[];
};
```

响应：

```ts
type DeleteSessionsOutput = void;
```

说明：

- 按 id 批量删除会话（多选删除），含持久化数据与 Body 文件；内部严格结果包含删除数与不存在的 ID，供 Agent 控制返回，UI command 契约仍为 `void`。
- 成功后后端发出 `sessions-removed`，回显请求的 ID 列表，含仅在前端存在的导入项。前端据此移除对应记录。后端只拦截已删除的进行中会话的迟到终态，同批其他会话和保留会话的 WebSocket 消息仍可正常写入。
- 数据库删除失败时不更新缓存；数据库已提交但某个已存在 Session 的 Body 目录删除失败时返回 `BODY_DELETE_FAILED`，`details` 含 `deletedCount`、`missingSessionIds`、`sessionsDeleted=true` 与 `bodyDeleteFailures`，同时缓存和事件按数据库状态同步。仅对数据库中真实存在的 id 清理 Body，未知 id 只计入 `missingSessionIds`，不会因非法路径段被误报为 Body 错误。

### `delete_sessions_except`

请求：

```ts
type DeleteSessionsExceptInput = {
  keepSessionId: string;
};
```

响应：

```ts
type DeleteSessionsExceptOutput = void;
```

说明：

- `keepSessionId` 必须同时存在于桌面摘要缓存和 SQLite。保留目标已被替换、已被淘汰、仅在前端存在或尚未落库时，命令返回 `SESSION_NOT_FOUND`，保留已有数据且不发出删除事件。要保留仅在前端存在的记录，调用方应通过 `delete_sessions` 明确指定待删除的 ID。
- 在生命周期锁内校验保留目标并确定其他会话的 ID。与 `delete_sessions` 共用严格删除路径，数据库提交后才移除缓存、发出 `sessions-removed` 并对真实存在的行清理正文。只有保留目标时直接返回成功，不发出删除事件。
- 数据库删除失败（含锁等待超时/中毒）时返回结构化错误，缓存、UI、数据库行与正文均保持不变，不发射 `sessions-removed`；前端现有 catch 会展示 `clearOthersFailed`。
- 数据库已提交但部分 Body 清理失败时返回 `BODY_DELETE_FAILED`，`details` 含 `deletedCount`、`missingSessionIds`、`sessionsDeleted=true` 与 `bodyDeleteFailures`；此时缓存与事件已按已提交状态更新，前端会像 `delete_sessions` 一样清理对应的 HAR 导入会话。
- 会话缓存达到上限时触发的淘汰复用同一严格删除结果：数据库失败时正文不会被删除，已移出缓存的摘要会立即恢复到队首并重新发射 `session-upsert`，并在下一次 upsert 重试删除；因此淘汰进行中/失败回滚窗口内仍持久化的会话可能短暂从缓存视图中缺席，但不会丢正文，也不会产生没有终态的删除事件。

### `set_focused_hosts`

请求：

```ts
type SetFocusedHostsInput = {
  hosts: string[];
};
```

响应：`void`

## 6.4 Compose / Repeat Commands — `已实现`

### `send_composed_request` — `已实现`

请求：

```ts
type SendComposedRequestInput = {
  // 预留字段：后端当前不校验、不使用（compose.rs 中标记 #[allow(dead_code)]），
  // 保留用于未来按代理预设解析发送配置。前端仍应传当前激活预设 ID。
  workspaceId: string;
  method: string;
  url: string;
  headers: HeaderEntry[];
  body?: string;
  // P1-7：原始请求正文的 base64 表示（与 body 互斥语义；存在时优先，仅非 multipart 路径生效）。
  // 捕获的二进制/非文本正文经原始字节发送，避免 Latin-1/UTF-8 往返损坏。
  bodyBase64?: string;
  // C3（2026-08）：结构化 multipart 部分；提供时 Rust 生成 boundary、
  // 读取文件字节并保证 Content-Type，body 字段不再参与编码。
  multipartEntries?: MultipartEntry[];
};

// C3：renderer 只持有文件元数据，字节由 Rust 侧读取（D1）
type MultipartEntry =
  | { kind: "text"; name: string; value: string }
  | {
      kind: "file";
      name: string;
      fileName: string;
      fileToken: string;
      contentType?: string;
    };

type FormFileEntry = {
  name: string;
  fileName: string;
  fileToken: string;
  contentType?: string;
};
```

响应（直接返回完整的 `ProxySessionDetail`，避免二次 IPC 调用）：

```ts
// 返回 ProxySessionDetail（即 SessionDetail 的 Rust 镜像）
// 包含完整的 summary、requestHeaders、responseHeaders、requestBody、responseBody、timing 等字段
// 同时该 session 会自动插入到 AppState 的 session 列表中，出现在 Sessions 页面
type SendComposedRequestOutput = ProxySessionDetail;
```

实现说明：
- Rust 端使用 proxy-core 的直连发送路径（hyper），`bodyBase64` 解码后的原始字节经 `send_direct_request_bytes` 发送，不经过 UTF-8 字符串往返；multipart 构建与 base64 解码在 blocking 线程池执行，非法 base64 返回 `INVALID_INPUT`
- 请求头 `Content-Length`/`Transfer-Encoding` 由发送层按真实字节重算；从捕获的已解码正文重放时（Repeat/Compose 载入）会移除过期的 `Content-Encoding`（以及失真的 `Content-MD5`/`Digest` 类校验头），保留 `Content-Type` 等其余头
- 返回的 `ProxySessionDetail` 与代理捕获的会话结构完全一致，前端 Inspector 组件可零修改复用
- 组合请求会自动出现在 Sessions 页面的会话列表中
- Timing 以直连发送实际可观测的阶段为准（`totalMs`、`waitingMs`、`responseReadMs` 等），未观测阶段保持缺省
- `timingSource` 为 `"compose"`，前端 Inspector 可据此区分 timing 数据来源并调整 WaterfallChart 展示
- 前端使用 Zustand store（`compose-editor.store.ts`）管理编辑器状态，支持从 Sessions 页面的 "Repeat" 按钮预填数据
- Repeat 按源 `session.id` 维护进程内在途锁（并把首个请求生成的 pending session 别名纳入同一锁），进行中时 Repeat 按钮/菜单禁用，防止双击发出两次非幂等请求；请求结束（成功/失败/取消/截断拒绝）后释放。捕获正文 `truncated=true` 时拒绝 Repeat，避免重发截断前缀。base64-only/非文本正文加载到 Compose 为只读二进制态并原样发送；Compose 不再把 base64 经 Latin-1 转成可编辑文本

### `repeat_session` — `暂未实现，使用前端 Repeat 按钮替代`

> 当前 Repeat 功能通过前端状态预填实现：点击 Inspector 摘要栏的 "Repeat" 按钮后，
> 将选中会话的 method/url/headers/body 写入 Zustand store，然后导航至 `/compose` 页面。
> 后端 `repeat_session` 命令保留在 API 规范中供未来实现。

请求：

```ts
type RepeatSessionInput = {
  sessionId: string;
  overrideHeaders?: HeaderEntry[];
  overrideBody?: string;
};
```

响应：

```ts
type RepeatSessionOutput = {
  newSessionId: string;
};
```

## 6.5 WebSocket Commands — `已实现`

### `list_ws_messages` — `已实现`

获取指定 WebSocket 会话的消息帧列表，按时间升序排列，支持分页。

请求：

```ts
type ListWsMessagesInput = {
  sessionId: string;
  limit?: number;   // 默认 500
  offset?: number;  // 默认 0
};
```

响应：

```ts
type WsMessage = {
  id: string;
  sessionId: string;
  direction: "clientToServer" | "serverToClient";
  timestamp: string;          // RFC 3339
  opcode: "text" | "binary" | "close" | "ping" | "pong" | "continuation";
  payloadText?: string;       // 仅文本帧有值
  payloadSize: number;
  fin: boolean;
  truncated: boolean;         // 重组达到捕获上限（20 MiB）时为 true，负载仅为原始消息前缀
};
```

实现说明：
- 消息存储在 SQLite `ws_messages` 表中，通过 `session_id` 关联父会话
- WebSocket 会话优先通过 `applicationProtocol: "websocket"` 识别，旧数据仍可回退到 `protocol: "ws" | "wss"` 或 `responseMimeType: "websocket"`
- 桌面采集器在后台写入帧记录。若帧先于握手记录被取出，采集器会先处理已排队的父会话。仅当父会话仍被保留且写入成功后才推送 `ws-message`。

### `get_ws_connection_status` — `已实现`

查询指定 WebSocket 会话的连接状态（活跃 / 已关闭）。

请求：

```ts
type GetWsConnectionStatusInput = {
  sessionId: string;
};
```

响应：

```ts
type WsConnectionStatusOutput = {
  status: "active" | "closed";
};
```

实现说明：
- `proxy-core` 维护全局 `WsConnectionRegistry`，在 WebSocket 升级时注册，中继结束时标记关闭并注销
- 前端可在 Messages 面板据此显示连接状态指示器并控制 Compose 按钮的可用性

### `inject_ws_message` — `已实现`

向活跃的 WebSocket 连接注入（重放）一帧消息。注入的帧会正常转发并通过 `ws-message` 事件出现在消息列表中。

请求：

```ts
type WsInjectInput = {
  sessionId: string;
  direction: "clientToServer" | "serverToClient";
  opcode: "text" | "binary" | "close" | "ping" | "pong";
  payload: string;
  fin?: boolean;  // 默认 true
};
```

响应：

```ts
// 无返回值，成功时为空
```

失败场景：
- 会话不存在或连接已关闭：返回错误信息
- 注入通道异常：返回错误信息

实现说明：
- 注入帧通过容量 64 的有界 `mpsc::channel`（`WS_INJECT_CHANNEL_CAPACITY`）传入中继循环；队列满返回明确错误而非无限排队
- `clientToServer` 方向的帧使用掩码发送（RFC 6455 §5.1）
- `serverToClient` 方向的帧不使用掩码
- 注入的帧同时作为 `WsMessageData` 发送到会话层，确保 UI 实时更新
- `payload` 一律为字符串：无论 `opcode` 为何，后端都按 UTF-8 将其编码为帧字节（`crates/proxy-core/src/ws.rs` 中 `req.payload.into_bytes()`）。因此 `binary` 帧的帧体就是 payload 字符串的 UTF-8 字节序列——当前没有 base64/hex 解码路径，无法注入任意二进制字节，属已知限制

### `search_ws_messages` — `已实现`

在指定 WebSocket 会话中搜索消息，使用 SQLite `LIKE` 匹配 `payload_text` 字段。

请求：

```ts
type SearchWsMessagesInput = {
  sessionId: string;
  query: string;
  limit?: number;   // 默认 500
  offset?: number;  // 默认 0
};
```

响应：

```ts
// 返回 WsMessage[]，结构与 list_ws_messages 一致
```

实现说明：
- 使用 `payload_text LIKE ? ESCAPE '\\'` 进行匹配
- 仅搜索有文本内容的帧（binary 帧的 `payload_text` 为 `NULL`）
- 适用于消息量较大的会话中进行深度搜索

## 6.6 Rule Commands — `Breakpoint 部分已实现`

### `list_breakpoint_rules` — `已实现`

请求：无参数。

响应：

```ts
type ListBreakpointRulesOutput = BreakpointRule[];
```

### `set_breakpoint_rules` — `已实现`

请求：

```ts
type SetBreakpointRulesInput = BreakpointRule[];
```

响应：`void`

说明：整体替换断点规则列表。前端通过 "Add Rule" 和 "Delete" 操作构造新数组后一次性提交。

### `save_breakpoint_rule` — `暂未注册，当前由 set_breakpoint_rules 整体替换`

请求：

```ts
type SaveBreakpointRuleInput = Omit<BreakpointRule, "id"> & {
  id?: string;
};
```

响应：

```ts
type SaveBreakpointRuleOutput = BreakpointRule;
```

### `delete_breakpoint_rule` — `暂未注册，当前由 set_breakpoint_rules 整体替换`

请求：

```ts
type DeleteBreakpointRuleInput = {
  ruleId: string;
};
```

响应：

```ts
type DeleteBreakpointRuleOutput = {
  success: boolean;
};
```

### `list_rewrite_rules`

状态：`已实现`

请求：

```ts
type ListRewriteRulesInput = {
  workspaceId: string;
};
```

响应：

```ts
type ListRewriteRulesOutput = RewriteRule[];
```

临时 Agent 规则会附带 `source: "agent"` 与 `expiresAt`；内部用于补充 Content-Type 的辅助规则不会出现在列表中。普通规则不带 `source`。

### `save_rewrite_rule`

状态：`已实现`

请求：

```ts
type SaveRewriteRuleInput = Omit<RewriteRule, "id"> & {
  id?: string;
};
```

响应：

```ts
type SaveRewriteRuleOutput = RewriteRule;
```

保存时若 `id` 属于临时 Agent 规则，返回 `RULE_READ_ONLY`，不得把 Agent 规则转成用户规则。用户要持久化时应先复制，复制结果不带 `source` / `expiresAt`。

载荷兼容性说明（P1-1）：

- 动作以 `actions`（有序数组）为唯一事实源写入 DB 的 payload 列；`rewriteType` 由 `actions[0]` 派生。
- `payload` 是 D2 之前的**旧版单动作形状**遗留字段，仅用于读取历史数据；新形状的请求可以完全省略该字段（后端按 `null` 处理），不得因缺字段而拒绝保存。
- 转换规则：`actions` 非空时忽略顶层 `payload`；`actions` 缺省或为空时才回退到 `rewriteType` + `payload` 的单动作语义。
- 动作类型在保存/发布边界解析为枚举 `header` / `query` / `body` / `redirect`：`actions` 中每一项必须含字符串 `rewriteType` 与可解析的 `payload`，且 payload 的 target/operation/mode 符合对应结构；未知动作类型、畸形数组项或无效 payload 在 `save_rewrite_rule`、`bulk_update_rules` 的 rewrite 路径和自动化计划发布时以 `INVALID_ARGUMENT` 拒绝，不写入 DB 或运行时。
- 历史数据库行若包含未知/畸形动作，仍可读取，但响应流式门控会保守要求完整缓冲；执行时写入结构化 `error` trace 并记录 `rewrite_action_invalid` 日志，绝不当作 header-only 跳过并标记成功。响应的已知非正文动作（query/redirect 等）不要求完整正文；`body` 的 `fields`/`existingFields` 可按 SSE 事件流式，`replace`、未知或畸形动作必须缓冲。请求侧任意匹配的 rewrite 动作（含仅 Header）继续走完整缓冲。

### `clear_agent_rules`

状态：`已实现`

请求：无参数。

响应：

```ts
type ClearAgentRulesOutput = {
  removedCount: number;
};
```

说明：清除全部临时 Agent 规则，并删除其辅助规则与 mock Body 文件。普通用户规则不受影响；过期规则在清理前会先被移除。

### `list_rewrite_session_trace`

状态：`已实现`

请求：

```ts
type ListRewriteSessionTraceInput = {
  sessionId: string;
};
```

响应：

```ts
type ListRewriteSessionTraceOutput = RewriteSessionTrace[];
```

说明：

- 返回指定 Session 的 Rewrite 命中记录
- 每条 trace 包含执行阶段、结果、耗时、规则信息和 before / after entries
- 同一 Session 内的 trace 按执行顺序返回：相同 `createdAt` 下，生成的 `<sessionId>-rewrite-run-<n>` ID 按数字序号升序（第 11 条及之后仍排在 0..10 之后）；旧记录或非标准 ID 保持原字符串顺序兼容，entries 按 `seq` 顺序且只归属于对应 run
- 前端在 Session Inspector 的 `Automation` 标签页懒加载该数据

### `list_map_rules`

请求：

```ts
type ListMapRulesInput = {
  workspaceId: string;
  mode?: "local" | "remote";
};
```

响应：

```ts
type ListMapRulesOutput = MapRule[];
```

返回项与 Rewrite 一样，Agent 规则附带 `source: "agent"` 与 `expiresAt`；内部辅助规则不可见。`save_map_rule` 对 Agent 规则返回 `RULE_READ_ONLY`。

### `save_map_rule`

请求：

```ts
type SaveMapRuleInput = Omit<MapRule, "id"> & {
  id?: string;
};
```

响应：

```ts
type SaveMapRuleOutput = MapRule;
```

### `list_map_session_trace`

状态：`已实现`

请求：

```ts
type ListMapSessionTraceInput = {
  sessionId: string;
};
```

响应：

```ts
type ListMapSessionTraceOutput = MapSessionTrace[];
```

说明：

- 返回指定 Session 的 Map（Local / Remote）命中记录
- 每条 trace 包含 mode、原始 URL、映射结果（`localPath` 或 `mappedUrl`）、结果、耗时与规则信息
- 前端在 Session Inspector 的 `Automation` 标签页懒加载该数据

### `list_dns_mappings`

请求：

```ts
type ListDnsMappingsInput = {
  workspaceId: string;
};
```

响应：

```ts
type ListDnsMappingsOutput = DnsMappingRule[];
```

### `save_dns_mapping`

请求：

```ts
type SaveDnsMappingInput = Omit<DnsMappingRule, "id"> & {
  id?: string;
};
```

响应：

```ts
type SaveDnsMappingOutput = DnsMappingRule;
```

### `delete_rule`

请求：

```ts
type DeleteRuleInput = {
  ruleType: "rewrite" | "map" | "dns" | "script";
  ruleId: string;
};
```

响应：

```ts
type DeleteRuleOutput = void;
```

### `bulk_update_rules` — `R5（2026-08）`

批量更新规则字段（多选启用/禁用 + 拖拽重排）。单个 IPC 内完成 DB 与内存
manager 的一致更新；script 复用编译链路；throttle 走 ThrottleRuleRow +
throttle manager。

请求：

```ts
type BulkRuleUpdate = {
  id: string;
  enabled?: boolean;
  priority?: number;
};

type BulkUpdateRulesInput = {
  ruleType: "rewrite" | "map" | "dns" | "script" | "throttle";
  updates: BulkRuleUpdate[];
};
```

响应：`number`（实际命中的更新条数）。

## 6.7 Breakpoint Runtime Commands — `已实现`

### `resolve_breakpoint` — `已实现`

请求：

```ts
type ResolveBreakpointInput = BreakpointResolution;
// {
//   sessionId: string;
//   action: "forward" | "drop" | "mock";
//   mock?: MockResponse;
//   modifiedRequestHeaders?: HeaderEntry[];
//   modifiedRequestQueryParams?: HeaderEntry[];
//   modifiedRequestBodyBase64?: string;
//   modifiedResponseStatusCode?: number;
//   modifiedResponseHeaders?: HeaderEntry[];
//   modifiedResponseBodyBase64?: string;
// }
```

响应：`void`

说明：
- 代理管道通过 `oneshot` 通道暂停在断点命中处，前端调用此命令发送决策以解除暂停
- `forward`：放行请求/响应，可选附带修改的 headers 或 body（base64 编码）
- `drop`：直接关闭客户端连接，不返回任何响应
- `mock`：仅在请求阶段有效，跳过上游请求，直接返回用户构造的 MockResponse

### `resume_breakpoint`（已由 `resolve_breakpoint` 替代）

请求：

```ts
type ResumeBreakpointInput = {
  pauseId: string;
  action: "forward" | "drop";
  editedRequest?: {
    headers?: HeaderEntry[];
    body?: string;
  };
  editedResponse?: {
    statusCode?: number;
    headers?: HeaderEntry[];
    body?: string;
  };
};
```

响应：

```ts
type ResumeBreakpointOutput = {
  success: boolean;
};
```

## 6.8 Throttling Commands

> Throttling 在当前产品中指弱网 / 链路模拟，不是 API QPS、Quota 或 429 限流。

### `list_throttle_profiles`

请求：

```ts
type ListThrottleProfilesInput = {
  workspaceId: string;
};
```

响应：

```ts
type ListThrottleProfilesOutput = ThrottleProfile[];
```

### `save_throttle_profile`

请求：

```ts
type SaveThrottleProfileInput = Omit<ThrottleProfile, "id"> & {
  id?: string;
};
```

响应：

```ts
type SaveThrottleProfileOutput = ThrottleProfile;
```

### `list_throttle_rules`

请求：

```ts
type ListThrottleRulesInput = {
  workspaceId: string;
};
```

响应：

```ts
type ListThrottleRulesOutput = ThrottleRule[];
```

### `list_agent_throttle_endpoints`

桌面端传入 `{input: {workspaceId}}`，返回该工作区当前有效的规则。元素与 MCP `get_throttle_status` 的 `agentEndpoints` 结构相同。

### `count_agent_throttle_endpoints`

桌面端调用，无参数。返回所有工作区当前有效的 Agent 接口规则数。

### `stop_agent_throttle_endpoints`

桌面端传入 `{input: StopAgentThrottleEndpointsInput}`，返回本次实际停止的有效规则数。

```ts
type StopAgentThrottleEndpointsInput =
  | { scope: "endpoint"; workspaceId: string; ruleId: string }
  | { scope: "workspace"; workspaceId: string }
  | { scope: "allWorkspaces" };
```

操作只处理内存中的 Agent 接口规则。停止后，后续请求按剩余规则和工作区预设执行。按 ID 连续停止或停止已到期规则时，返回 `0`。

### `save_throttle_rule`

请求：

```ts
type SaveThrottleRuleInput = Omit<ThrottleRule, "id"> & {
  id?: string;
};
```

响应：

```ts
type SaveThrottleRuleOutput = ThrottleRule;
```

### `delete_throttle_rule`

请求：

```ts
type DeleteThrottleRuleInput = {
  ruleId: string;
};
```

响应：

```ts
type DeleteThrottleRuleOutput = void;
```

### `set_active_throttle_profile`

请求：

```ts
type SetActiveThrottleProfileInput = {
  workspaceId: string;
  profileId?: string;
};
```

响应：

```ts
type SetActiveThrottleProfileOutput = void;
```

### `get_throttle_runtime_stats`

请求：

```ts
type GetThrottleRuntimeStatsInput = void;
```

响应：

```ts
type GetThrottleRuntimeStatsOutput = ThrottleRuntimeStats;
```

`get_throttle_runtime_stats` 不接受工作区参数；返回值为进程级累计计数（进程重启归零）。

### `list_throttle_session_trace`

请求：

```ts
type ListThrottleSessionTraceInput = {
  sessionId: string;
};
```

响应：

```ts
type ListThrottleSessionTraceOutput = ThrottleSessionTrace[];
```

### `list_throttled_session_ids`

请求：

```ts
type ListThrottledSessionIdsInput = {
  workspaceId: string;
};
```

响应：

```ts
type ListThrottledSessionIdsOutput = string[];
```

## 6.9 Certificate Commands

### `get_certificate_status`

请求：无参数。

响应：

```ts
type GetCertificateStatusOutput = {
  certPath?: string;
  fingerprint?: string;
  trusted: boolean;
  // O-2：平台信任探测无法完成时为 true；此时 trusted 保守为 false，但不得据此引导安装/信任。
  trustCheckFailed?: boolean;
  trustError?: string;
  platform: "windows" | "macos" | "linux";
};
```

### `generate_root_certificate`

请求：

```ts
type GenerateRootCertificateInput = {
  forceRegenerate?: boolean;
};
```

响应：

```ts
type GenerateRootCertificateOutput = CertificateStatus;
```

### `remove_certificate_trust`

单次平台信任命令限时 10 秒。若根证书文件仅部分删除，仍会清理旧签发器、尝试关闭 SSL 并处理运行中的代理。文件删除或重启失败时返回 `INTERNAL_ERROR`，`details` 中的 `fileRemovalError`、`restartError`、`systemProxyHandbackError` 与 `workspacePersistWarning` 为字符串或 null，`trustRemoval` 保留各系统信任存储的处理结果。前端同时刷新证书、工作区与代理状态。

请求：无参数。端到端移除根证书：撤销系统信任 → 删除本地证书文件 → 工作区降级为 HTTP-only → 交还系统代理 → 运行中的代理以仅 HTTP 模式重启。证书文件不存在时（手动删除/半删除状态）仅跳过"平台信任撤销"（各平台撤销命令都需要证书文件定位目标），**运行态与配置清理照常执行**——运行中的代理仍持有启动时捕获的 `Arc<TlsManager>`，会继续用内存里的根 CA 签发，必须清理。

响应：

```ts
type TrustRemovalFailure = {
  store: string; // 见下方 store 枚举
  error: string;
};

type TrustRemovalReport = {
  attempted: string[];
  succeeded: string[]; // 含"已移除"与"本就不存在"（幂等成功）
  failed: TrustRemovalFailure[];
};

type RemoveCertificateTrustOutput = {
  status: CertificateStatus; // 移除后：certPath 为空、trusted=false
  trustRemoval: TrustRemovalReport;
  systemProxyHandbackError?: string; // 系统代理交还失败的原因（见下方语义）
  workspacePersistWarning?: string; // ssl_enabled=false 持久化失败的原因
};
```

`store` 标识（与 `tls-manager::trust::trust_store` 常量保持一致）：

| store | 说明 | 自动移除是否常需提权 |
| --- | --- | --- |
| `windows.currentUserRoot` | Windows CurrentUser\Root | 否 |
| `windows.localMachineRoot` | Windows LocalMachine\Root | 是（管理员） |
| `macos.userDomain` | macOS 用户域信任设置 | 否 |
| `macos.systemDomain` | macOS 系统域信任设置 | 是（sudo） |
| `macos.loginKeychain` | login 钥匙串证书对象 | 否 |
| `macos.systemKeychain` | System 钥匙串证书对象 | 是（sudo） |
| `linux.anchors` | Debian/Fedora anchor 目录中的证书文件 | 是（sudo） |
| `linux.caStore` | `update-ca-certificates` / `update-ca-trust` 刷新 | 是（sudo） |

语义要点：

- 信任撤销按 store 独立尝试，**失败不中断整体流程**——提权失败是常态（见上表），失败项由前端配对各平台手动命令展示（`certificatesPage.remove.manualCommands.*`）。
- 顺序刚性：先撤销信任（macOS/Linux 命令需要证书文件定位目标）→ 再删文件 → 清 TLS manager → 持久化 `ssl_enabled=false` → 关系统代理 → HTTP-only 重启。
- DB 持久化失败仅告警（M9 降级语义），不回滚移除动作。
- 若系统代理此前已接管，会调用 `disable_system_proxy` 恢复用户原代理设置，避免移除证书后整机指向不受信任的 MITM 代理。**交还失败时**：`disable_system_proxy` 只有恢复成功才把 `system_proxy_enabled` 写回 false，因此该标志仍为 true，随后的 HTTP-only 重启尾声会重新把 OS 代理指向本代理——整机仍被劫持。此错误经 `systemProxyHandbackError` 返回，前端以 warning 提示用户从状态栏/设置手动关闭系统代理。
- 证书移除后，内存工作区先关闭 SSL，再持久化 `ssl_enabled=false`。若数据库写入失败，输出 `workspacePersistWarning`；本次运行保持 HTTP-only，但重启后可能恢复旧 SSL 配置，前端和 Agent 都必须提示用户复核 SSL 设置。

### `diagnose_certificate_setup`

请求：无参数。聚合证书/代理环境探测,供 UI 渲染可操作的排障指引。

响应：

```ts
type DiagnosticCheck = {
  key: string; // "cert_present" | "cert_trusted" | "adb" | "hdc" | "ios_simulator"
  ok: boolean;
  message?: string;
};

type DiagnoseCertificateSetupOutput = {
  platform: "windows" | "macos" | "linux";
  certPresent: boolean;
  certPath?: string;
  certTrusted: boolean;
  trustCheckFailed?: boolean;
  trustError?: string;
  adbAvailable: boolean;
  hdcAvailable: boolean; // hdc(HarmonyOS Device Connector)是否可用,跨平台检查
  iosSimulatorTooling: boolean; // 仅 macOS 可能为 true
  checks: DiagnosticCheck[];
};
```

说明:`ios_simulator` 检查仅在 macOS 下出现;`adb` 与 `hdc` 检查跨平台都会出现;跨平台信任探测复用 `tls-manager::trust`，为三态（Trusted / NotTrusted / Unknown）。`trustCheckFailed=true` 时 `cert_trusted` 检查以 warning 文案给出原因与重试建议，不提示“未信任/重新安装”；`trusted=true && trustCheckFailed=true` 仍按 Unknown 处理。

### `open_certificate_install_guide`

请求：无参数。

响应：

```ts
type OpenCertificateInstallGuideOutput = {
  success: boolean;
  certPath: string;
  platform: string;
  steps: Array<{ order: number; description: string }>;
};
```

### `get_local_ip`

获取本机局域网 IP 地址，用于手机端代理配置和证书下载 URL 生成。

请求：无参数。

响应：

```ts
type GetLocalIpOutput = string[];
```

返回字符串数组，每个元素为一个局域网 IP 地址（如 `["192.168.1.100"]`），按优先级排序（物理接口 + 常见私有网段优先，虚拟/隧道接口降权）。内部通过平台特定的网络接口枚举获取 IP 列表，再通过 UDP socket 探测补充首选出口 IP：

- Unix（macOS/Linux）：通过 `libc::getifaddrs()` 遍历网络接口
- Windows：通过 PowerShell `Get-NetIPAddress` 枚举 IPv4 地址（过滤 `AddressState=Preferred`）
- UDP socket 探测作为补充手段，不发送实际流量

### `launch_certificate_installer`

启动系统证书安装器。

请求：无参数。

响应：`void`

平台行为：

- Windows：通过 `rundll32.exe` 调用系统证书安装器
- macOS：通过 `open -a "Keychain Access"` 打开钥匙串访问
- Linux：通过 `xdg-open` 打开证书文件，由系统默认程序处理

### `install_android_certificate_via_adb`

通过 `adb` 将根证书推送到已连接 Android 设备的 `Downloads` 目录，并尝试拉起系统证书安装界面。

请求：

```ts
type InstallAndroidCertificateViaAdbInput = {
  deviceSerial?: string;
};
```

响应：

```ts
type InstallAndroidCertificateViaAdbOutput = {
  success: boolean;
  deviceSerial: string;
  remotePath: string;
};
```

说明：

- 需要本机已安装 Android Platform Tools，且 `adb` 在 PATH 中可用
- 若传入 `deviceSerial`，会安装到指定设备；若未传入，则仅在恰好 1 台设备处于 `device` 状态时自动选择
- 该能力会辅助打开系统安装流程，但不会绕过 Android 的手动确认步骤

### `list_android_adb_devices`

列出当前 `adb devices -l` 可见的 Android 设备，用于在多个手机或模拟器并存时选择目标 `serial`。

请求：无参数。

响应：

```ts
type ListAndroidAdbDevicesOutput = Array<{
  serial: string;
  state: string;
  model?: string;
  product?: string;
  device?: string;
  transportId?: string;
}>;
```

### `set_android_proxy_via_adb`

请求：

```ts
type SetAndroidProxyViaAdbInput = {
  deviceSerial?: string;
  host: string;
  port: number;
};
```

响应：

```ts
type AndroidAdbProxyResult = {
  success: boolean;
  deviceSerial: string;
  proxyAddress?: string;
};
```

说明：

- `host` 仅接受主机名 / IPv4 / IPv6 字面量字符（字母数字与 `. - :`，支持 `[...]` 括号写法）；其余输入返回 `INVALID_INPUT` 错误。该校验是纵深防御：`adb shell` 会在设备端拼接参数，元字符可能被当作设备侧 shell 命令执行。
- 部分厂商 ROM 不向 `adb shell` 授予 `android.permission.WRITE_SECURE_SETTINGS`，`settings put` 会因 `SecurityException` / `Permission denial` 失败。此时返回 `ADB_PROXY_PERMISSION_DENIED`，且未写入代理；需要用户在设备开发者选项中允许 USB 调试修改系统设置，或改用手动 Wi-Fi 代理。AIProxy 不会为此自动 root 设备。

### `clear_android_proxy_via_adb`

请求：

```ts
type ClearAndroidProxyViaAdbInput = {
  deviceSerial?: string;
};
```

响应：`AndroidAdbProxyResult`

说明：

- 与 `set_android_proxy_via_adb` 相同，设备拒绝修改系统设置时返回 `ADB_PROXY_PERMISSION_DENIED`；此时需开启设备的 USB 调试安全选项，或在手机 WLAN 设置中手动关闭代理。

### `list_ios_simulators`

列出可用 iOS Simulator 设备，用于选择目标模拟器安装根证书。

请求：无参数。

响应：

```ts
type ListIosSimulatorsOutput = Array<{
  name: string;
  udid: string;
  state: string;
  runtime: string;
}>;
```

### `install_ios_certificate_via_simulator`

请求：

```ts
type InstallIosCertificateViaSimulatorInput = {
  simulatorUdid?: string;
};
```

响应：

```ts
type InstallIosCertificateViaSimulatorOutput = {
  success: boolean;
  simulatorName: string;
  simulatorUdid: string;
};
```

### `list_harmony_hdc_devices`

列出当前 `hdc list targets` 可见的 HarmonyOS NEXT 设备，用于在多台设备并存时选择目标 `serial`。

请求：无参数。

响应：

```ts
type ListHarmonyHdcDevicesOutput = Array<{
  serial: string;
  state: string; // "Connected" 表示就绪
  model?: string;
}>;
```

说明：

- 需要本机已安装 HarmonyOS SDK / DevEco Studio，且 `hdc` 在 PATH 中可用，或设置了 `HDC_PATH` 环境变量
- 设备需在开发者选项中开启 HDC 调试
- 无设备时 `hdc list targets -v` 输出的 `[Empty]` 占位行（可能带 `hdc` 标记列）会被忽略，不会作为设备返回

### `install_harmony_certificate_via_hdc`

通过 `hdc` 将根证书推送到已连接 HarmonyOS NEXT 设备的「下载」目录（`/storage/media/100/local/files/Download/`），并尽力拉起系统证书管理器以便用户手动完成安装。

请求：

```ts
type InstallHarmonyCertificateViaHdcInput = {
  deviceSerial?: string;
};
```

响应：

```ts
type InstallHarmonyCertificateViaHdcOutput = {
  success: boolean;
  deviceSerial: string;
  remotePath: string;
};
```

说明：

- 需要本机已安装 HarmonyOS SDK / DevEco Studio，且 `hdc` 在 PATH 中可用，或设置了 `HDC_PATH` 环境变量
- 若传入 `deviceSerial`，会安装到指定设备；若未传入，则仅在恰好 1 台设备处于 `Connected` 状态时自动选择
- HarmonyOS NEXT **没有**等价于 `adb shell settings put global http_proxy` 的全局代理命令，系统代理需用户在 Wi-Fi 设置中手动配置
- 该能力仅推送证书并尝试打开证书管理器，**不会绕过** HarmonyOS 的手动确认步骤：用户需进入「设置 → 安全与隐私 → 加密与凭据 → 从存储设备安装」，在文件选择器中进入「下载」目录选中推送的证书完成安装

## 6.10 代理内建 HTTP 端点

代理核心在启动时同时监听来自局域网的直连请求，提供以下内建 HTTP 端点：

### `GET /aiproxy-ca.crt`

下载根 CA 证书（PEM 格式）。手机端可直接通过浏览器访问 `http://<local-ip>:<proxy-port>/aiproxy-ca.crt` 下载证书。

- Content-Type: `application/x-x509-ca-cert`
- 需要已生成根证书且代理已启动
- 仅响应非代理风格的直连请求（origin-form），不会拦截代理转发的请求

### `GET /aiproxy-ca.pem`

同 `/aiproxy-ca.crt`，为 PEM 格式证书提供备用路径。

## 6.11 File Import / Export Commands

### 规则导出文件契约 — `R2（2026-08）`

```ts
type RulesExportFile = {
  format: "aiproxy.rules";
  version: 1;
  exportedAt: string;
  rules: {
    rewrite: RewriteRule[];
    map: MapRule[];
    dns: DnsMappingRule[];
    script: ScriptRule[];
    breakpoint: BreakpointRule[];
    throttle: ThrottleRule[];
    throttleProfiles: ThrottleProfile[]; // 必须随行，否则 throttle 规则是死配置
  };
};
```

导入行为：预览（各类计数 + checkbox）→ 追加合并；全新 uuid、`enabled=false`、
workspaceId=default；breakpoint 走"读现有 + 追加 + set_breakpoint_rules"；
throttleProfiles 按 id 仅补缺失。不做替换全部、不脱敏（M6 范围外）。

Sessions 导出由前端 `session-export.helpers.ts` 生成内容。桌面 HAR 通过 `write_har_export` 顺序分块写入，其余单次文本保存继续使用 `save_text_file`。

### `write_har_export`

```ts
type HarExportInput =
  | { action: "begin"; fileName: string }
  | { action: "append"; id: number; chunk: string }
  | { action: "finish"; id: number }
  | { action: "cancel"; id: number };
```

- `begin` 只接受单个 `.har` 文件名，在 Downloads 新建独占临时文件，返回当前 Webview 的资源 ID。其余操作成功返回 `null`。
- 按顺序等待每次 `append` 完成，每块最多 1 MiB UTF-8 数据。前端按最多 256 Ki 个 UTF-16 码元拆分，避开代理对边界。
- `finish` 消耗句柄，刷新文件并以不覆盖现有文件的方式发布。同名时自动选择带序号的名称。优先以硬链接发布，文件系统不支持时独占新建目标并流式复制。保存后尝试显示文件位置。`cancel` 丢弃未发布的数据。失败时释放资源，关闭 Webview 也释放其资源。
- `postData` 和 `content` 在捕获或导出截断时带 `_aiproxyTruncated: true` 和可读的 `comment`。导入兼容旧版 AIProxy 截断注释，恢复 `BodyReference.truncated`，请求正文被截断时禁止 Repeat。

### `save_text_file`

请求：

```ts
type SaveTextFileInput = {
  content: string;
  fileName: string;
  revealInFolder?: boolean;
};
```

响应：

```ts
type SaveTextFileOutput = string; // 写入后的本地路径
```

### `pick_and_read_har_file`

请求：

```ts
type PickHarFileInput = {
  title: string; // 本地化后的文件选择器标题
};
```

响应：

```ts
type HarFileOutput = {
  fileName: string;  // 所选文件名（用于展示）
  contents: string;  // HAR 文件内容
} | null;            // 用户取消选择时返回 null
```

约束：

- 文件选择器由后端拉起，前端只传标题、不接触原始路径（与 `pick_and_read_script_file` 同一安全模型）
- 仅接受 `.har` 扩展名
- 读取后由前端解析并导入为本地会话快照

### `pick_and_read_rules_file` — `R2（2026-08）`

请求：

```ts
type PickRulesFileInput = { title: string };
```

响应：

```ts
type RulesFileOutput = {
  fileName: string;
  contents: string; // 规则导出 JSON 文本
} | null;
```

约束：与 `pick_and_read_har_file` 同一后端拉起对话框 + canonicalize +
64 MB 上限模型；仅接受 `.json`。内容由前端 `parseRulesExportFile` 校验
（format = `aiproxy.rules`、version = 1）。

### `pick_attachment_file` — `C3（2026-08）`

请求：

```ts
type PickAttachmentFileInput = { title: string };
```

响应：

```ts
type AttachmentFileOutput = {
  fileName: string;
  fileToken: string; // 后端签发的短生命周期附件能力
  sizeBytes: number;
} | null;
```

约束：renderer 不接收路径和文件内容；后端在选取时 canonicalize、
限制允许目录、校验 64 MB 上限并签发短生命周期 token。发送时只能提交该
token；token 在 15 分钟内可重复用于重试和 Collection 重放，过期后必须重新
附加。token 注册表由后端持久化以支持应用重启后的短窗口重试。cURL 导入中的
`@path` 仅作为待确认引用展示，不能直接发送；发送前必须重新附加。

### `save_response_files`

请求：

```ts
type SaveResponseFilesInput = {
  sessionIds: string[];
  conflictStrategy: "latestOnly" | "keepAll";
  title: string; // 本地化后的目录选择器标题
};
```

响应：

```ts
type SaveResponseFilesOutput = {
  directory: string;      // 用户选中的目标目录（按所选原样返回，非 canonical 形式）
  savedCount: number;
  skippedCount: number;   // 无响应体 / WebSocket / 后端已无此 id / 被 latestOnly 淘汰
  failedCount: number;    // 读取或写入失败
  truncatedCount: number; // 已写入但捕获体被截断上限裁剪的文件数（内容不完整）
} | null;                 // 用户取消目录选择时返回 null
```

说明：

- 用于会话树目录节点（host 分支与 path 分支）右键的「保存所有文件」，把选中目录下每个请求的响应体按 URL 路径层级还原写入用户选择的目录
- **host 不作为目录**：用户已经指定了落盘位置，再套一层 `example.com/` 只是噪音
- host 以下的 URL 路径**完整保留**：右键 `assets` 确实会得到一个 `assets/` 文件夹；右键哪一层结果都一样，因此同一站点多次保存到同一目录可以自然合并
- 目录层级、文件名、扩展名、去重序号全部由后端从 `ProxySessionSummary.url` 与 `responseMimeType` 推导，前端不参与路径构造
- 响应体在 Rust 侧从 `ProxyBodyReference::read_bytes()` 直接写盘，不经过 base64 与 IPC，二进制文件字节保真

约束：

- 目录选择器由后端拉起，前端只传标题、不接触任何路径（与 `pick_and_read_har_file` 同一 H3 安全模型）
- URL 每一段都经过清洗：拒绝 `..`/`.`、路径分隔符与控制字符，规避 Windows 保留设备名与尾部点/空格，超长段截断并保留扩展名
- 目录深度上限 24 层、单次导出上限 20000 个请求；目录链**逐组件创建且不跟随符号链接**（`symlink_metadata` 检查 + `create_dir` 原子创建，预置的目录符号链接被直接拒绝，不会先在 root 外创建任何目录），写入前再对解析后的目录做一次位于所选根目录内的复核兜底竞态；最终文件组件同样受防护——`latestOnly` 在 Unix 上以 `O_NOFOLLOW` 原子打开（符号链接触发 ELOOP 计入 `failedCount`，无检查-写入窗口；其他平台退化为 lstat 检查），`keepAll` 以 `create_new` 原子创建，既有符号链接（含悬空链接）只会导致取 ` (n)` 后缀，绝不穿透
- URL 已带扩展名时原样保留，无扩展名时按响应 MIME 推导；未知二进制类型落 `bin`（不同于前端面向文本的 `guessExtension` 默认 `txt`）
- query string 不参与路径推导，因此 `?page=1` 与 `?page=2` 会落到同一文件，由 `conflictStrategy` 决定取舍：`latestOnly` 按 `startedAt` 保留最新一次，**重复导出到同一目录时覆盖该路径上的旧导出文件**；`keepAll` 以 ` (n)` 后缀全部保留
- WebSocket 会话、无响应体的请求，以及仅存在于渲染层的导入会话（HAR 导入）计入 `skippedCount`

## 6.12 Menu Locale Command

### set_menu_locale

```ts
invoke("set_menu_locale", { preference: "en" | "system" | "zh-CN" }): Promise<void>
```

设置原生（macOS）菜单的显示语言。`preference` 为三态语言偏好：`en` / `system` / `zh-CN`。Rust 侧由 `menu::apply_locale` 持久化偏好到 `menu-locale.json`、经 `sys-locale` 解析 `system`、`rust_i18n::set_locale` 后重建菜单。

**语义：不可失败。** 命令返回 unit，持久化或重建失败仅 `tracing::warn!`，不向 JS reject。

**平台：** 所有平台注册；macOS 重建菜单，Windows/Linux 仅持久化 + set_locale（无原生菜单）。

**持久化：** `<app_data_dir>/menu-locale.json`，内容 `{ "preference": "en" | "system" | "zh-CN" }`，启动期读取并解析。

## 6.13 App Commands

### `show_log_file`

在系统文件管理器中显示当前开发日志文件（`logs/dev/` 下，见 `dev_logger`），供「查看日志」入口使用。

请求：无参数。

响应：

```ts
type ShowLogFileOutput = string; // 日志文件的绝对路径
```

说明：

- 调用时先确保日志目录与文件存在（不存在则创建），再通过 `tauri-plugin-opener` 的 `reveal_item_in_dir` 在文件管理器中定位该文件（macOS Finder / Windows Explorer / Linux 文件管理器）
- 目录创建、文件准备或 reveal 失败时返回错误字符串，前端以 Snackbar 提示

### `get_update_proxy`

解析应用内更新应使用的系统显式代理，供 `tauri-plugin-updater` 的 `check({ proxy })` 使用。

`tauri-plugin-updater` 自建的 `reqwest` 客户端只读取 `HTTP(S)_PROXY` 环境变量，不会自动沿用 Windows/macOS 的系统代理。在必须经系统代理才能访问 GitHub 的网络里（典型如本机 Clash 类客户端把系统代理设为 `127.0.0.1:7897`），浏览器下载很快，而应用内更新直连 GitHub 会慢到几乎不可用。前端在每次检查更新前调用本命令，把返回值作为 `proxy` 传给 updater；同一次 `check` 产出的更新句柄在后续下载时复用它。

请求：无参数。

响应：

```ts
type GetUpdateProxyOutput = string | null; // 例如 "http://127.0.0.1:7897"；null 表示直连
```

平台实现：

- Windows：读取 `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings` 的 `ProxyEnable` / `ProxyServer`，支持 `host:port` 与 `http=...;https=...` 两种写法（优先 `https=`）；`ProxyEnable=0`、仅配置 `AutoConfigURL`（PAC）、仅 `socks=` 时返回 `null`。
- macOS：解析 `scutil --proxy` 的 `HTTPEnable`/`HTTPProxy`/`HTTPPort` 与 `HTTPSEnable`/`HTTPSProxy`/`HTTPSPort`（优先 HTTPS）；仅 SOCKS 或仅 PAC 时返回 `null`。
- Linux：依次读取 `https_proxy`、`HTTPS_PROXY`、`http_proxy`、`HTTP_PROXY`、`all_proxy`、`ALL_PROXY` 环境变量。

约束：

- 返回值一定是 `http`/`https` 代理 URL。updater 的 reqwest 构建未启用 SOCKS 传输，返回 SOCKS 地址只会让下载失败，因此视为直连。
- 当代理是回环地址且端口等于当前工作区代理端口（即 AIProxy 自身监听端口）时返回 `null`：updater 只信任 WebPKI 根证书，AIProxy 动态签发的站点证书会让下载失败，而且绕回自身没有意义。
- 代理 URL 含凭据时，日志只记录脱敏后的值。
- 探测失败（注册表 / `scutil` / 环境变量不可读）返回 `null`，不得阻塞或报错中断更新流程。

## 6.14 Agent Access / MCP Commands — `已实现（读取 + 受控操作 + 限时授权 + 受控诊断 + 代理内发送 + 自动化实验 + Protobuf 只读解码，工具契约 4.2）`

Agent Access 让 Codex、Claude Code、Cursor、Google Antigravity、DeepSeek Harness 等本地 Agent 通过 `aiproxy-mcp` stdio sidecar 读取已持久化流量，并按权限分组执行桌面控制。配置和审计文件位于 `aiproxy_db::connection::resolve_db_dir()`：

- `agent-access.json`：权限与限制，Unix `0600`，Windows 仅当前用户 ACL。
- `agent-audit.jsonl`：仅记录工具名、动作摘要、Agent 控制标记、客户端、耗时、字节数、脱敏/截断状态和错误码；不记录载荷。
- `agent-grants.json`：进程级临时授权存储；Unix `0600`，Windows 仅当前用户 ACL。应用启动时清空，授权不跨重启恢复。
- `agent-status.json`：桌面端心跳（`appRunning`、`capturing`、`proxyPort`、`workspaceId`、`captureStartedAt`、`updatedAt`），每 30 秒刷新，不含流量数据；sidecar 用它生成 `meta.captureStatus`。
- `agent-control.json`：桌面端 Agent 控制描述文件，包含控制协议版本 v4（桌面端与 sidecar 须匹配）、本地端点、随机 token、PID、应用版本与启动时间；Unix `0600`，Windows 仅当前用户 ACL，应用退出时删除。
- Unix 控制端点为 `<data-dir>/agent-control.sock`（`0600`）；Windows 使用当前用户 ACL 的 Named Pipe。两种平台都不开放 TCP 端口。持续抓包时，桌面端自动重新发布丢失的描述文件并重建缺失的 Unix 套接字。MCP 写工具在发送前短暂等待入口恢复；已发送但结果未知的写操作仍须查询结果后再决定是否重试。

### `get_agent_access_settings`

请求：无参数。

响应：

```ts
type AgentAccessSettings = {
  version: number;
  enabled: boolean;
  transport: "stdio";
  permissions: {
    readSessions: boolean;
    readBodies: boolean;
    readRawBodies: boolean;
    readWebSocket: boolean;
    exportSnapshots: boolean;
    controlCapture: boolean;
    controlSystemProxy: boolean;
    manageThrottling: boolean;
    manageCertificates: boolean;
    deleteSessions: boolean;
    sendRequests: boolean;
    composeRequests: boolean;
    manageRules: boolean;
    manageAutomation: boolean;
    manageUserAutomation: boolean;
    manageScripts: boolean;
    manageCrossHostMappings: boolean;
    manageProxiedVerification: boolean;
    manageGlobalAutomation: boolean;
  };
  limits: { maxSessions: number; maxBodyBytes: number; maxResponseBytes: number };
  redaction: {
    detectSensitiveValues: boolean;
    hashIdentifiers: boolean;
    customSensitiveKeys: string[];
    customPatterns: { name: string; pattern: string; action: "redact" | "hash" }[];
  };
  automationApprovedRoots: string[];
  proxiedVerificationOrigins: string[];
  automationCrossHostOrigins: string[];
  grantRequestPolicy: Record<
    AgentCapability,
    "deny" | "ask"
  >;
  automationApprovedRootStatuses: Array<{
    path: string;
    exists: boolean;
    isDirectory: boolean;
  }>;
  updatedAt?: string | null;
  dataDir: string;
  databasePath: string;
  configPath: string;
  auditPath: string;
  configExists: boolean;
  configError?: string | null;
  sidecarPath?: string | null;
  sidecarAvailable: boolean;
  sidecarVersion?: string | null;
  captureCliPath?: string | null; // 同目录 aiproxy-capture 存在时返回其路径，否则为 null
  clients: AgentClientInfo[];
};

type AgentClientInfo = {
  client: "codex" | "claude" | "cursor" | "antigravity" | "deepseekHarness";
  configPath: string;
  configExists: boolean;
  configInstalled: boolean;
  skillPath: string;
  skillInstalled: boolean; // 已安装且内容与当前版本一致
  skillManaged: boolean;
  skillVersion?: string | null; // 已安装 Skill 的 frontmatter 版本
  bundledSkillVersion: string; // 应用内置 Skill 版本
  configFormat: "json" | "toml" | "yaml";
  configSnippet: string;
};
```

说明：

- 配置缺失时返回默认值（接入关闭；读取会话与脱敏 Body 开启，未脱敏 Body、WebSocket、导出、控制与自动化权限关闭），即新配置默认匹配“只读分析（默认值）”，不视为命令失败。
- 内存配置契约版本为 `5`。为兼容旧只读 sidecar，磁盘文件仍使用 v2 信封；新增控制、自动化权限与 `grantRequestPolicy` 为 additive 字段，旧 sidecar 会忽略，新 desktop / sidecar 读取后在内存归一化为 v5。
- 读取旧配置时会把缺失的控制与自动化权限补齐为 `false`，不产生隐式提权；旧 `manageRules` 不推导 `manageAutomation`、`manageUserAutomation`、`manageScripts`、`manageCrossHostMappings`、`manageProxiedVerification` 或 `manageGlobalAutomation`；`sendRequests` 不推导 `composeRequests`。`get_agent_access_settings.version` 返回归一化后的 `5`。
- `grantRequestPolicy` 为每项能力保存 `deny` 或 `ask`。UI 统一表达为 `禁止 / 请求时询问 / 始终允许`，其中 `始终允许` 映射到静态权限 `true`；高风险能力默认 `deny`。缺失策略按保守默认补齐，不改变已有静态权限。`readSessions` 没有独立的 grant 消费链路，其策略在读取时强制归一化为 `deny`，UI 只提供 `禁止 / 始终允许`；旧配置中的 `ask` 不会产生可执行的审批流程。
- `automationApprovedRoots` 最多 10 个，只能通过 `pick_automation_approved_root` 的原生文件夹选择器添加；`automationApprovedRootStatuses` 返回路径当前是否存在且为目录，失效路径不会被静默删除。
- `proxiedVerificationOrigins` 与 `automationCrossHostOrigins` 是两个独立的精确 origin 白名单；只接受 `http` / `https`，保存时规范化、排序、去重，每次最多 50 个。首版 `automationCrossHostOrigins` 仅预留给后续 Map Remote 写入。
- `clients` 生成可复制片段；实际写入由 `install_agent_client_config` 完成。
- `sidecarPath` 依次取 `AIPROXY_MCP_PATH` 或桌面可执行文件同目录的 `aiproxy-mcp`；`captureCliPath` 始终只解析桌面可执行文件同目录的 `aiproxy-capture`，不受 `AIPROXY_MCP_PATH` 影响，也不检查版本或启动进程。文件缺失时返回 `null`。
- 桌面端启动时会自动升级带 `<!-- aiproxy-managed-skill: v1 -->` 标记且版本不高于内置版本的 Skill；缺失文件不创建，自定义 Skill 不覆盖，安装版本更高时保留。自动升级失败只记录结构化日志，客户端状态继续显示 `需更新`，由用户在设置中重试。
- Cursor 目标为 `~/.cursor/mcp.json`，使用标准 `mcpServers` 结构且不写 `type` 字段。
- Codex 目标为 `$CODEX_HOME/config.toml`（默认 `~/.codex/config.toml`）。
- Claude Code 展示用户级 `.claude.json` 顶层 `mcpServers` 片段；目录优先使用 `CLAUDE_CONFIG_DIR`，默认 `~/.claude.json`。
- Google Antigravity 展示 `~/.gemini/config/mcp_config.json` 顶层 `mcpServers.aiproxy`（不写 `type`），Skill 目标为 `~/.gemini/config/skills/aiproxy/SKILL.md`；该用户级配置由 Antigravity App、CLI 与 IDE 共享。
- DeepSeek Harness 展示 `$DSH_HOME/cordis.patch.yml`（默认 `~/.dsh/cordis.patch.yml`）的 `aiproxy` 受管 `insert` 段，`configFormat` 为 `yaml`；Skill 目标为 `$DSH_HOME/skills/aiproxy/SKILL.md`。该文件是所有 DSH profile 共用的用户 patch 层。

### `update_agent_access_settings`

请求：

```ts
type UpdateAgentAccessSettingsInput = {
  enabled: boolean;
  permissions: AgentAccessSettings["permissions"];
  limits: AgentAccessSettings["limits"];
  redaction: AgentAccessSettings["redaction"];
  automationApprovedRoots: string[];
  proxiedVerificationOrigins: string[];
  automationCrossHostOrigins: string[];
  grantRequestPolicy: AgentAccessSettings["grantRequestPolicy"];
};
```

响应：`AgentAccessSettings`。

说明：服务端会归一化权限（关闭 `readBodies` 时强制关闭 `readRawBodies`）、脱敏规则、限制值、批准根目录、origin 白名单与 `grantRequestPolicy`；写入使用临时文件原子替换。配置升级只显示“新权限未启用”提示，不会自动勾选任何新增权限。普通权限编辑只写草稿；立即收回控制使用独立命令。

### `list_agent_access_grants`

请求：无参数。

响应：

```ts
type AgentAccessGrantList = {
  grants: AgentGrant[];
  pendingCount: number;
  storePath: string;
};

type AgentCapability =
  | "readSessions" | "readBodies" | "readRawBodies" | "readWebSocket"
  | "exportSnapshots" | "controlCapture" | "controlSystemProxy"
  | "manageThrottling"
  | "manageCertificates" | "deleteSessions" | "sendRequests" | "composeRequests"
  | "manageRules"
  | "manageAutomation" | "manageUserAutomation" | "manageScripts"
  | "manageCrossHostMappings" | "manageProxiedVerification" | "manageGlobalAutomation";

type AgentGrant = {
  id: string;
  requestId: string;
  capability: AgentCapability;
  clientName: string;
  clientVersion: string;
  agentInstanceId: string;
  actionFingerprint: string;
  actionSummary: string;
  scope: {
    sessionIds?: string[];
    connectionIds?: string[];
    host?: string | null;
    pathPrefix?: string | null;
    methods?: string[];
    workspaceId?: string | null;
    automationRoots?: string[];
    origins?: string[];
  };
  reason: string;
  createdAt: string;
  approvedAt?: string | null;
  expiresAt: string;
  maxUses: number;
  remainingUses: number;
  resourcePolicy?: {
    lifecycle: "ephemeral" | "persistent";
    ttlSeconds?: number | null;
    cleanup: "agentOwnedOnly" | "manual";
  } | null;
  status:
    | "pending" | "approved" | "executing" | "succeeded" | "failed"
    | "unknown" | "expired" | "revoked" | "denied" | "cancelled";
  approvalOption: "once" | "fifteenMinutes";
  nonIdempotent: boolean;
  approvalOptions: Array<"once" | "fifteenMinutes">;
};
```

说明：列表按创建顺序返回，最多保留 200 条；查询时会刷新已过期的 pending / approved / executing 状态。授权只对当前桌面进程与发出请求的 sidecar 实例有效。

### `approve_agent_access_grant`

请求：`{ input: { requestId: string; option: "once" | "fifteenMinutes" } }`（Tauri 参数名为 `input`）。

响应：`AgentGrant`。`once` 在批准后 60 秒内允许 1 次；`fifteenMinutes` 在 15 分钟内最多 50 次。非幂等动作和高风险能力只允许 `once`。批准会唤醒正在等待的 sidecar，原工具调用继续执行。

### `deny_agent_access_grant`

请求：`{ input: { requestId: string } }`（Tauri 参数名为 `input`）。响应：`AgentGrant`。拒绝后同一 sidecar、客户端、能力与动作指纹在 60 秒冷却期内不会再次弹卡。

### `revoke_agent_access_grant`

请求：`{ input: { grantId: string } }`（Tauri 参数名为 `input`）。响应：`AgentGrant`。撤销立即阻止后续调用，但不会撤销已经执行的动作、已发出的请求或已创建的资源。

### `revoke_agent_control_permissions`

请求：无参数。

响应：

```ts
type RevokeAgentControlResult = {
  revokedCapabilities: AgentCapability[];
  retainedReadCapabilities: AgentCapability[];
  activeEffects: {
    captureRunning: boolean;
    systemProxyEnabled: boolean;
    workspaceId?: string | null;
    certificateTrusted: boolean;
    agentRuleCount: number;
    agentThrottleRuleCount: number;
    agentAutomationResourceCount: number;
  };
  grantsCleared: boolean;
};
```

说明：命令立即落盘关闭全部控制与自动化权限，保留读取权限，把所有控制类能力的 `grantRequestPolicy` 改为 `deny`，并清除全部临时授权。`agentThrottleRuleCount` 是撤权时所有工作区的有效 Agent 接口规则数。已生效的抓包、系统代理、证书信任、Agent 规则和自动化资源维持原状态，UI 根据 `activeEffects` 提供各自的清理入口。若权限已保存但 grant 文件清理失败，返回 `grantsCleared=false`，不得报告完全成功。

### `pick_automation_approved_root`

请求：`{ title: string }`。打开系统文件夹选择器，返回规范化后的绝对目录路径或 `null`；取消不视为错误。渲染器不能自行提交任意根目录绕过该选择器。

### `test_agent_access`

请求：无参数。

响应：

```ts
type AgentAccessCheck = {
  id: string; // sidecar | dataDirectory | doctor | database | schema | agentAccessEnabled | bodyAccess | handshake | tools | sessions | clients | controlChannel | controlPermissions
  status: "ok" | "warning" | "error";
  detail?: string | null;
};

type AgentAccessTestResult = {
  ok: boolean; // 没有 error 级检查项
  message: string;
  sidecarPath?: string | null;
  sidecarVersion?: string | null;
  checks: AgentAccessCheck[];
  details?: Record<string, unknown> | null; // aiproxy-mcp --doctor 的原始 JSON
};
```

说明：

- 先运行 `aiproxy-mcp --doctor`，检查 sidecar、配置是否启用、数据库可读性与列级 schema。`data.capabilities` 由 `SchemaCapabilities` 序列化而来，新增 `protobufDescriptors`（会话完成表与 Protobuf 描述符 / 绑定表能力分别探测，缺失只报告 `false`，不导致探针崩溃）。只读探测同时读取 `PRAGMA user_version` 并报告 `databaseSchemaVersion`、`supportedDatabaseSchemaVersion` 与 `schemaNewer`；较新数据库仍可只读探测并报告实际列能力，另产生非阻断的 `SCHEMA_TOO_NEW` issue 提示升级；版本号不替代逐项能力探测。
- `agentAccessEnabled=true` 时再由桌面端执行一次真实 MCP stdio 会话：`initialize` → `tools/list` → `search_sessions(limit=1)`，确认 Agent 使用的同一条链路可用。
- `bodyAccess` 为 warning 表示 Body 读取关闭，Agent 无法分析响应体。
- `controlChannel` 先检查描述文件与协议版本，再通过真实 `getStatus` 控制请求探活并确认 `controlAvailable=true`；描述文件存在但端点失效或版本不匹配时分别返回 warning/error。`controlPermissions` 汇总当前启用的控制权限分组，全关时为 warning，不代表错误。
- 诊断失败返回 `ok=false`，不抛出命令错误；`checks` 供 UI 逐项展示与本地化。

`aiproxy-mcp --doctor` 的 JSON：

```ts
type DoctorResult = {
  ok: boolean; // 数据库可读 && 配置可读 && Agent 接入已启用 && 核心会话/详情/Body 引用 schema 完整
  data: {
    sidecarVersion: string;
    dataDir: string;
    databasePath: string;
    databaseReadable: boolean;
    configReadable: boolean;
    agentAccessEnabled: boolean;
    schemaCompatible: boolean;
    databaseSchemaVersion: number | null; // PRAGMA user_version；库不可读时为 null
    supportedDatabaseSchemaVersion: number; // 当前构建的 CURRENT_SCHEMA_VERSION
    schemaNewer: boolean; // databaseSchemaVersion > supportedDatabaseSchemaVersion
    capabilities: {
      coreSessions: boolean;
      sessionDetails: boolean;
      bodyReferences: boolean;
      webSocketMessages: boolean;
      ruleTraces: boolean;
      workspaces: boolean;
      sessionCompletions: boolean;
      testTimelines: boolean;
      captureRuns: boolean;
      // Rust SchemaCapabilities.protobuf_descriptors；旧库（未迁移出描述符/绑定表）为 false。
      // 为 false 时不崩溃；依赖 Protobuf 的工具返回 SCHEMA_INCOMPATIBLE。
      protobufDescriptors: boolean;
    } | null;
    permissions: {
      readSessions: boolean;
      readBodies: boolean;
      readRawBodies: boolean;
      readWebSocket: boolean;
      exportSnapshots: boolean;
      controlCapture: boolean;
      controlSystemProxy: boolean;
      manageThrottling: boolean;
      manageCertificates: boolean;
      deleteSessions: boolean;
      sendRequests: boolean;
    composeRequests: boolean;
      manageRules: boolean;
      manageAutomation: boolean;
      manageUserAutomation: boolean;
      manageScripts: boolean;
      manageCrossHostMappings: boolean;
      manageProxiedVerification: boolean;
      manageGlobalAutomation: boolean;
    } | null;
    availableTools: string[];
  };
  issues: Array<{ code: string; message: string }>;
  error?: { code: string; message: string };
  configError?: string;
};
```

### `remove_agent_client_config`

请求：

```ts
type RemoveAgentClientConfigInput = {
  client: "codex" | "claude" | "cursor" | "antigravity" | "deepseekHarness";
  removeSkill?: boolean; // 默认 false
};
```

响应：

```ts
type RemoveAgentClientConfigResult = {
  status: "removed" | "notInstalled";
  client: "codex" | "claude" | "cursor" | "antigravity" | "deepseekHarness";
  path: string;
  backupPath?: string | null;
  skillRemoved: boolean;
  skillSkipped: boolean; // 同名 Skill 不是 AIProxy 安装的，已保留
  skillError?: string | null; // 配置已移除，但受管 Skill 删除失败
};
```

说明：

- 仅移除 `aiproxy` 条目，保留客户端中的其他 MCP 服务与用户配置；写入前备份原文件，目标是符号链接时拒绝。DeepSeek Harness 只移除 AIProxy 标记包围的受管段，不解析并重写其他 YAML patch 或注释。
- 移除后若 `mcp_servers` / `mcpServers` 为空，会一并移除空容器。
- `removeSkill=true` 时只删除含 `<!-- aiproxy-managed-skill: v1 -->` 标记的 Skill；自定义 Skill 不删除，返回 `skillSkipped=true`。
- 配置已移除但 Skill 删除失败时仍返回 `status="removed"`，通过 `skillError` 报告失败原因，避免整体回滚误报。
- 未找到 `aiproxy` 条目时返回 `status="notInstalled"`，不写文件。

### `install_agent_skill`

请求：

```ts
type InstallAgentSkillInput = {
  client: "codex" | "claude" | "cursor" | "antigravity" | "deepseekHarness";
  overwrite?: boolean;
};
```

响应：

```ts
type InstallAgentSkillResult = {
  status: "installed" | "upToDate" | "overwriteRequired";
  client: "codex" | "claude" | "cursor" | "antigravity" | "deepseekHarness";
  path: string;
  managedExisting: boolean;
};
```

说明：

- Codex：`$CODEX_HOME/skills/aiproxy/SKILL.md`。
- Claude Code：`CLAUDE_CONFIG_DIR/skills/aiproxy/SKILL.md`（默认 `~/.claude/skills/aiproxy/SKILL.md`）。
- Cursor：`~/.cursor/skills/aiproxy/SKILL.md`。
- Google Antigravity：`~/.gemini/config/skills/aiproxy/SKILL.md`（App、CLI、IDE 共享的用户级目录）。
- DeepSeek Harness：`$DSH_HOME/skills/aiproxy/SKILL.md`（默认 `~/.dsh/skills/aiproxy/SKILL.md`）。
- 文件含 `<!-- aiproxy-managed-skill: v1 -->` 标记。AIProxy 管理的旧版本可自动升级；非管理文件必须 `overwrite=true` 才会替换。

### `install_agent_client_config`

请求：

```ts
type InstallAgentClientConfigInput = {
  client: "codex" | "claude" | "cursor" | "antigravity" | "deepseekHarness";
};
```

响应：

```ts
type InstallAgentClientConfigResult = {
  status: "installed" | "upToDate";
  client: "codex" | "claude" | "cursor" | "antigravity" | "deepseekHarness";
  path: string;
  backupPath?: string | null;
};
```

说明：

- Codex 使用 `toml_edit` 合并 `$CODEX_HOME/config.toml` 的 `[mcp_servers.aiproxy]`，保留其他配置、注释与既有 `aiproxy` 扩展字段。
- Cursor 合并 `~/.cursor/mcp.json` 的 `mcpServers.aiproxy`，保留其他服务并移除 `type` 字段。
- Claude Code 合并 `CLAUDE_CONFIG_DIR/.claude.json`（默认 `~/.claude.json`）顶层的 `mcpServers.aiproxy`，保留其他用户配置，并写入 `type: "stdio"`。
- Google Antigravity 合并 `~/.gemini/config/mcp_config.json` 的 `mcpServers.aiproxy`，保留其他服务并移除 `type` 字段。
- DeepSeek Harness 合并 `$DSH_HOME/cordis.patch.yml`：校验 YAML 根为序列后，追加或仅更新 `# >>> AIProxy managed MCP server: aiproxy` 与 `# <<< AIProxy managed MCP server: aiproxy` 之间的受管段。该段包含 `- insert:` 行，写入 id 为 `mcp-aiproxy`、插件为 `@deepseek-ai/dsh-mcp-client`、`serverName` 为 `aiproxy` 的 stdio 配置，保留其他 patch、注释和自定义 YAML tag；若存在未带 AIProxy 标记的 aiproxy 条目则拒绝覆盖，提示先移除该条目。重复写入相同路径时返回 `upToDate`。
- 目标文件已存在且内容将变化时，先写入同目录 `.aiproxy-backup-<timestamp>` 备份，再原子替换；解析失败、根结构不符合该客户端格式或目标是符号链接时拒绝写入。

### `get_recent_agent_control_actions`

请求：无参数。

响应：`AgentControlActionEvent[]`，按发生时间正序返回最多 20 条内存回放事件。

说明：自动拉起 AIProxy 时，首个 Agent 控制动作可能早于 React 挂载事件监听器。渲染器在订阅 `agent-control-action` 后读取此缓冲区，并按 `eventId` 去重，确保首个动作的通知与查询刷新不丢失。该缓冲区不持久化，应用退出即清空。

### 自动化实验命令

以下 Tauri 命令供 Rules 页 Automation 面板读取和操作用于 Agent 自动化实验的 change set；它们不扩大 MCP 工具权限，所有 Agent 写入口仍由控制通道在桌面端再次校验。`AutomationChangeView`、`AutomationApplyResult`、`ClearAgentAutomationResult` 的字段定义以 `packages/shared-types/src/automation.ts` 为唯一事实源。

### `list_automation_changes`

请求：`{ limit?: number }`，取值 `1-50`，默认 `20`。

响应：`AutomationChangeView[]`，按创建时间倒序。

### `get_automation_change`

请求：`{ changeId: string }`。

响应：`AutomationChangeView`，包含 change 状态、scope、plan/scope 哈希、`runtimeGeneration`、资源前后快照、`rollbackScopeHash`、实验与验证记录。

### `rollback_automation_change`

请求：`{ input: { changeId: string; expectedScopeHash: string } }`。

响应：`AutomationApplyResult`，成功时 `status="reverted"`。

说明：只回滚 `persistent` 且 `active` 的 change；目标或依赖已被后续修改时返回 `ROLLBACK_CONFLICT`，已提升（`promoted`）的 change 不能再回滚。

### `promote_automation_change`

请求：`{ changeId: string }`。

响应：`AutomationChangeView`。

说明：只允许 `persistent` 且 `active` 的 change；提升后状态为 `promoted`，资源所有权转为用户，不能回滚。

### `clear_agent_automation`

请求：`{ scope: "workspace" | "global"; workspaceId?: string; lifecycle: "persistent" | "ephemeral" | "all" }`。命令参数为扁平字段，不包在 `input` 对象中；`scope="global"` 在首版不执行清理。

响应：`ClearAgentAutomationResult`。

说明：只处理 Agent 自有资源；用户资源与混合 change 不会被误删。clear 直接删除当前 Agent 自有资源及其元数据，并收集这些资源的完整 change 历史标记为已终止；它不会通过回滚最后一个 change 恢复出更早的 Agent 版本。运行时发布后若仍能发现同一目标资源，返回 `CLEANUP_INCOMPLETE`，不得报告清理成功。

`AutomationVerificationResult` 必须包含 `runtimeGeneration`。验证开始前会确认 change 仍为 `active`、目标资源版本仍等于 `versionAfter`；目标已被后续修改时返回 `RESOURCE_VERSION_MISMATCH`，不能把旧证据套用到新资源。

### `get_agent_audit_log`

请求：`{ limit?: number }`，默认 50，最大 200。

响应：

```ts
type AgentAuditLog = {
  entries: Array<{
    timestamp?: string | null;
    clientName?: string | null;
    clientVersion?: string | null;
    tool?: string | null;
    actionSummary?: string | null;
    agentControl?: boolean | null; // 是否为 Agent 写控制动作（读取、get_app_status 与 diagnose_ai_proxy_issue 为 false/缺省）
    outcome?: string | null;
    durationMs?: number | null;
    returnedBytes?: number | null;
    redacted?: boolean | null;
    truncated?: boolean | null;
    errorCode?: string | null;
  }>;
  path: string;
  truncated: boolean;
};
```

### 独立抓包 CLI 与 MCP 只读契约

`aiproxy-capture --data-dir <绝对路径> <子命令>` 仅操作独立数据目录。成功返回 0，参数、启动、写入或收尾失败在 stderr 报错并非零退出。stdout 使用单行 JSON。Windows 上 `init`、`run` 的 `dataDir` 与 `ca init` 的 `certPath` 对普通本地盘符路径使用可直接粘贴的形式；必须保留扩展前缀的特殊路径不做强制转换。

| 子命令 | 行为 |
| --- | --- |
| `init` | 初始化空目录，创建 `.aiproxy-headless`、数据库和 Body 目录，输出 `dataDir`。重复执行保留历史及权限；可写打开按 `user_version` 运行版本化迁移，数据库版本高于当前构建时拒绝且不修改数据库。 |
| `agent-access enable [--control] [--rules]` / `agent-access disable` | 开关访问并返回 `enabled`；`--control` 额外开放 `controlCapture`，`--rules` 额外开放 `manageRules`。默认只读并关闭，允许在抓包期间执行，下一次调用重新读配置。 |
| `ca init` | 生成或复用专用根证书，输出 `certPath`，不修改系统信任。 |
| `run [--port 8888] [--run-id RUN_ID] [--intercept-host HOST]... [--usb [--serial SERIAL] [--device-port PORT]]` | 仅绑定 `127.0.0.1`，端口 0 由 OS 分配。默认 CONNECT 透传；仅解密明确列出的主机，内置排除优先，校验上游证书。每次启动创建独立运行；`--run-id` 可省略，由 CLI 生成 UUID。可写打开数据库前校验版本，版本较新时报错退出且不修改数据库。就绪输出 `{"event":"ready","proxyUrl":"http://127.0.0.1:8888","dataDir":"/absolute/path","runId":"..."}`；带 `--usb` 时额外包含 `usb: {"serial","devicePort","proxyAddress"}`。Ctrl+C、Unix SIGTERM 或 Windows Ctrl+Break 停止监听并限时排空写入。 |
| `verify --run-id RUN_ID --check FILE --report-dir DIR` | 只读检查一个已正常结束的运行。不启动代理、不发请求、不执行规则；不写入、不迁移数据库，较新版本数据库也不会因版本被拒绝打开，能力缺口按查询/证据失败报告。写入 `DIR/report.json` 与 `DIR/report.junit.xml`，stdout 输出单行判定摘要；退出 0 仅表示至少一项已确认断言且全部必需断言通过。 |
| `adb devices` | 输出 `{"devices":[...]}`，含 `serial`、`state` 及可用的 `model`、`product`、`device`、`transportId`；保留 `unauthorized`、`offline` 等状态。 |
| `adb install-cert [--serial SERIAL]` | 使用该目录已生成的 CA，推送为 `/sdcard/Download/aiproxy-ca.crt`，尽力触发媒体扫描并打开 Android 安全设置，输出 `success`、`deviceSerial`、`remotePath`。成功仅表示推送并打开界面，仍需在设备上确认安装和信任。 |
| `adb set-proxy [--serial SERIAL] --host HOST --port PORT` | 校验 HOST 后写入设备全局 `http_proxy`，输出 `success`、`deviceSerial`、`proxyAddress`。`--port` 必须非零。设备拒绝 `WRITE_SECURE_SETTINGS` 时返回权限拒绝错误。 |
| `adb clear-proxy [--serial SERIAL]` | 将设备全局 `http_proxy` 写为 `:0`，输出 `success`、`deviceSerial`、`proxyAddress: null`。权限拒绝行为与设置代理相同。 |

`aiproxy-mcp --data-dir <同一目录>` 在独立模式下仅接受该目录内的权限配置。默认 `tools/list` 与 `tools/call` 使用只读清单：`get_app_status`、`search_sessions`、`wait_for_sessions`、`get_session`、`get_session_body`、`get_session_fields`、`search_session_fields`、`get_websocket_messages`、`compare_sessions`、`get_insights`。未授权返回 `AGENT_ACCESS_DISABLED`，清单外工具返回 `FEATURE_NOT_AVAILABLE`。目录配置用 `agent-access enable --control` 明确开放 `controlCapture` 后，清单才会增加 `headless_start` 和 `headless_stop`；其它控制、原文权限、临时授权与规则写入仍不开放。

`headless_start` 接受可选 `interceptHosts`（最多 64 个精确主机）与 `port`（省略或 0 由系统分配）。它只在自己的 MCP 进程尚未拥有活动运行且数据目录由本进程取得所有权时启动 CLI 子进程；需要解密主机但尚无 CA 时只在该目录生成 CA 并返回 `certPath`，不安装或信任。返回 `runId`、`proxyUrl`、`interceptHosts`。与终端已拥有的运行冲突时返回 `HEADLESS_RUNTIME_BUSY`，不接管。`headless_stop` 只向本进程拥有的子进程发送正常停止请求并等待排空，返回 `{stopped,run}`；没有自有运行时 `stopped=false`，不触碰终端运行。运行由 MCP 进程持有，子进程通过标准输入收到 `stop` 或 EOF 后正常停止；MCP 退出会关闭该管道。

`manageRules` 再开放 `headless_list_rules`、`headless_create_rule` 和 `headless_remove_rule`。规则只属于这次 MCP 拥有的运行：`urlPattern` 必须含精确主机，Rewrite 的 `methods` 可为空或列出大写 HTTP 方法，`mapLocal` 仅接受省略或空数组，非空时返回 `INVALID_ARGUMENT` 且不发布规则。TTL 1–3600 秒（默认 600），动作白名单为设置/移除响应头、替换响应正文、映射现有本地文件。规则通过数据目录内的版本化文件交给子进程；同一快照最多 1024 条规则、单条规则 JSON 不超过 2 MiB、快照文件不超过 16 MiB（MCP 发布前同样检查，超限返回 `HEADLESS_RULE_FAILED`）。CLI 按快照边界整体校验：仅接受 response 阶段的响应头设置/移除与正文替换以及 Map Local，活动规则 ID 不得重复，`hostLock` 若提供必须与规则 URL 的精确主机一致；合法但自然过期的条目被忽略且不算错误，其他结构/类型不兼容或未知 kind 会使整个快照被拒绝并写入失败 ACK，不部分发布。只有子进程确认同一 `runId` 和 `generation` 后工具才报告成功。过期规则由子进程移除，`headless_stop`、MCP 退出或运行失败后文件及内存规则都消失。没有自有运行不能创建规则；`headless_remove_rule` 接受 1–20 个 ID。规则不能写桌面数据库，也不含脚本、断点、跨主机映射或请求重发。

发布超时或被拒绝后，MCP 使用新序号恢复最近已确认的规则。恢复成功后返回原错误 `HEADLESS_RULE_TIMEOUT` 或 `HEADLESS_RULE_REJECTED`。无法确认恢复时返回 `HEADLESS_RULE_SYNC_FAILED`。列表只检查恢复确认，创建和删除操作会先重试恢复，期间仍可用 `headless_stop` 停止运行。

过期规则在 MCP 创建/列表前会先被清理；规则过期后可用同一 ID 完整重建，新的快照 generation 会替换旧规则并重新等待确认。CLI watcher 对内容未变化的规则快照跳过重复全文解析，但仍每轮处理到期移除与 ACK 写入重试；快照内容变化（包括新的 generation）会重新解析并应用。非法 JSON 文件只有在内容变化时才会重新尝试解析，且不写 ACK（无法取得可信的 `generation`）。

**Android ADB 与 USB**：所有命令仍要求已初始化的独立 `--data-dir`。ADB 只暴露上表固定动作，不支持任意参数透传或通用端口映射。未指定 `--serial` 时只有恰好一个状态为 `device` 的设备才能自动选中；设备缺失、未授权、离线或有多个就绪设备时报错。`adb` 发现顺序与桌面一致：PATH、`ANDROID_HOME`/`ANDROID_SDK_ROOT`、平台常见安装目录。

`run --usb` 先校验设备、空代理和端口映射，再启动本机代理；取得实际绑定端口后创建 `adb reverse tcp:<devicePort> tcp:<boundPort>`，再把设备代理写为 `127.0.0.1:<devicePort>`。`--device-port` 必须非零，缺省等于实际绑定端口。设备已有非空全局代理，或目标设备端口已有反向映射时拒绝启动且不修改设备；`--serial`、`--device-port` 单独出现而没有 `--usb` 时由参数解析拒绝。两步均成功后才发布 ready 与 `capturing` 心跳，任一步失败都撤销本次已做的修改、关闭代理且不输出 ready。

**运行与检查**：`capture_runs` 为每次独立启动保存状态、开始/就绪/结束时间和停止原因，`capture_run_sessions` 在请求写入时把会话归入且只归入一个运行；归属不按时间范围推断，旧会话没有运行归属。同一数据目录只允许一个抓包所有者；下一次打开会把上次遗留在活动状态的运行标为 `interrupted`。只有正常停止、监听关闭、连接排空、正文和完成记录写完的运行是 `completed`；其余运行不能用于 `verify`。就绪 JSON、心跳和 `get_app_status.data.capture.runId` 返回当前运行；`search_sessions` 与 `wait_for_sessions` 增加可选 `runId` 过滤，旧数据库没有该表或字段时不匹配任何会话。

`verify` 的检查文件是带版本的 `AIPROXY_HEADLESS_CHECK` v1：顶层 `schemaVersion=1`、`cases`；每例包含唯一 `id`、`status`（`confirmed` 或 `draft`）、`steps`；每步包含唯一 `id`、`request`（精确 `method`、`host`、`path` 和可选从 1 开始的 `occurrence`）及 `assertions`。没有 `occurrence` 时匹配多于一条会选择不出证据；存在多条时用 `occurrence` 按 `startedAt`、会话 ID 升序选择。断言只检查该运行的已完成会话：

- `{"id":"...","type":"status","equals":200}`：HTTP 状态码精确匹配，`equals` 范围 100–599。
- `{"id":"...","type":"durationMs","atLeast":0,"atMost":800}`：至少给一个界限，单位毫秒。
- `{"id":"...","type":"jsonPath","path":"$.offer","equals":true}` 或 `"exists":true|false`：只读取完整、可解析且不超过 20 MiB 的捕获响应正文，沿用 MCP 的 JSONPath 子集；路径命中多个值时不能判定。捕获截断、正文未解码、引用丢失、数据库不可读等均不得按通过处理。

`verify` 对有 Rewrite 或 Map 执行记录或干预标记的会话返回 `RULE_INTERVENTION`。旧记录未保存干预标记且没有执行记录时返回 `RULE_EVIDENCE_UNAVAILABLE`。两者都记为无法判定，退出码为 1。需要真实基线时，请关闭相关规则并重新抓包。

案例必须显式为 `confirmed` 才计入结论；`draft`、没有任何断言、只有草稿、证据缺失、选择器命中多个会话、值不符及证据不完整均非成功。`verify` 不写数据库、不改变运行证据，报告只写入显式指定的 `--report-dir`。退出码：0 为全部已确认必需断言通过；1 为失败或无法判定（存在断言失败或证据不足）；2 为参数或检查文件错误；3 为运行未找到、未正常结束、数据库不可用或报告无法写入。报告为稳定 `schemaVersion=1` JSON 与 JUnit XML，按案例、步骤、断言和会话引用定位；默认输出不包含响应中的任意字符串或对象值，JUnit 将无法判定记为带稳定原因码的 error。

停止时先清除仍等于本次写入值的设备代理（停止产生新流量），排空已建立连接后再清理反向映射。删除前连续读取两次 `adb reverse --list`：只要任一次发现映射已不存在或指向其他 host 端口，就不执行删除并输出告警。但 `adb reverse --remove` 只按设备端口定位，不支持原子的比较并删除；若映射在第二次读取后到删除之间被其他进程替换为不同 host 端点，仍会被删除。因此每次实际删除都会在 stderr 输出这一限制告警；删除后若同一设备端口又出现映射，则保留新映射并告警。清理前已观察到的用户改动会被保留；该流程不提供并发替换下的原子所有权保证。两项清理独立尝试，任一项失败都使命令以非零状态退出并报告原因；强制结束进程、设备断开、断电或 adb server 重启可能遗留设备代理，需手工清除。该流程只改变 Android 到本机代理的 TCP 传输，不自动信任 CA、不 root 设备、不捕获绕过全局代理的应用或 UDP/QUIC，也不修改 Wi-Fi/局域网代理或暴露非回环监听。

**headless 与 Protobuf**：`list_protobuf_descriptors`、`decode_session_protobuf` 不加入 headless 清单；`get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 在 headless 模式下带 `decode: "protobuf"` 时，在读取正文、申请临时授权、解析会话或检查权限之前直接返回 `FEATURE_NOT_AVAILABLE`。不带 `decode`（或 `decode` 不是 `"protobuf"`）时保持原行为。首版没有独立目录描述符供给方式，因此不开放 headless 字段解码。

独立模式 `get_app_status.data`：`runtimeKind: "headless"`、`appRunning: false`（无桌面）、`controlAvailable` 仅在目录配置同时启用访问并允许 `controlCapture` 时为 true，`availableTools` 同步包含两个受控生命周期工具；`capture` 含 `status`、`updatedAt`、`proxyUrl`（停止或过期时为 null）和 `runId`。每 30 秒更新心跳；正常停止为 `stopped`，缺失、无效或超过 120 秒的心跳为 `unknown`，历史会话仍可查询。`capabilities.captureRuns` 表示独立运行归因表是否可用。桌面自动拉起、审批与系统级控制的约定不适用于此模式。

### MCP stdio tool contract

`aiproxy-mcp` 当前工具契约版本为 `4.2`。下列分组对应[桌面模式工具注册](../crates/mcp-server/src/server.rs)，独立模式仅开放[只读子集](#独立抓包-cli-与-mcp-只读契约)。

- 13 个读取工具：`list_workspaces`、`search_sessions`、`wait_for_sessions`、`get_session`、`get_session_body`、`get_session_fields`、`search_session_fields`、`get_websocket_messages`、`get_insights`、`compare_sessions`、`export_session_as_curl`、`list_protobuf_descriptors`、`decode_session_protobuf`。后两个仅桌面模式注册，不进入 `HEADLESS_TOOLS`；详见下文「Protobuf / gRPC MCP 工具与 `decode: "protobuf"`」。
- 2 个只读诊断工具：`get_app_status`、`diagnose_ai_proxy_issue`。
- 1 个受 `manageRules` 保护的 legacy 临时规则只读工具：`list_agent_rules`。
- 13 个受权限保护的控制工具：`configure_workspace`、`start_capture`、`stop_capture`、`set_system_proxy`、`generate_certificate`、`open_certificate_installer`、`remove_certificate_trust`、`clear_sessions`、`delete_sessions`、`replay_session`、`send_request`、`create_agent_rule`、`remove_agent_rules`。
- 11 个自动化工具（4 个只读、6 个写工具及 1 个支持预览与写入的工具）：`list_automation_resources`、`get_automation_resource`、`validate_automation_plan`、`apply_automation_plan`、`verify_automation_change`、`get_automation_change`、`rollback_automation_change`、`clear_agent_automation`、`create_session_patch`、`extend_session_patch`、`wait_for_session_patch`。
- 3 个弱网工具：`get_throttle_status`、`set_throttle_profile`、`set_throttle_endpoint`。
- [测试时间线](#测试时间线mcp)的读取工具为 `list_test_timelines`、`list_test_case_markers`、`list_test_case_requests`，写入工具为 `create_test_timeline`、`mark_test_case`、`finish_test_timeline`。

`v4.0` 是同步升级的破坏性工具合约：`apply_automation_plan` 只接受 `{planId}`，`create_session_patch` 同时承担单字段与多字段改写，`extend_session_patch` 与 `wait_for_session_patch` 取代旧续期 / 等待工具，退役的三个旧工具名不再注册。`get_session_body` 的 `findKeys` / `part="both"` 与 `compare_sessions.ignoreHeaders` 保持 v3.4 形态。`v4.1` 是 additive 升级，只新增 `send_request`，不改变既有工具参数与结果。`v4.2` 是 additive 升级：新增只读工具 `list_protobuf_descriptors`、`decode_session_protobuf`，并给 `get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 增加可选 `decode: "protobuf"`（以及仅在 Protobuf 解码时生效的 `redactionMode`）；省略新参数时旧工具的参数与结果不变。Schema 版本常量 `MCP_TOOL_SCHEMA_VERSION = "4.2"`，所有 `meta.schemaVersion` 为 `"4.2"`；随包 Skill 版本为 `4.6`、`mcpSchemaMin: 4.2`（`AGENT_SKILL_VERSION` 同步），旧 sidecar 无法识别 4.2 工具时由客户端报告并按升级提示处理。

所有工具都声明 `title`、`description` 与 MCP annotations。读取工具为只读；配置、抓包、系统代理、证书和自动化写入关闭 `openWorldHint`；`generate_certificate`、`remove_certificate_trust`、`clear_sessions`、`delete_sessions`、`remove_agent_rules`、`rollback_automation_change` 与 `clear_agent_automation` 标记为破坏性；`replay_session` 与 `send_request` 标记为 `openWorldHint=true` 且非幂等，客户端应据此提示用户确认。`apply_automation_plan` 为幂等写操作，`verify_automation_change` 为非幂等写操作（代理模式会发起真实受控请求），但它不是破坏性操作。

`replay_session` 产生的会话带 `timingSource=agentReplay`，继续直连原始上游并绕过全部规则，不能作为 Rewrite、Map 或任何规则已生效的证据。自动化证据必须来自 `verify_automation_change`，并明确标注 `offline` / `proxy` / `external` 证据等级及其限制。

`send_request` 与 `replay_session` 是互补语义：`replay_session` 直连上游、绕过全部规则；`send_request` 由桌面端作为客户端，把 Agent 构造的请求发送到本地 AIProxy 监听端口，因此会经过 Rewrite、Map、DNS、弱网和断点，并由代理正常持久化为新会话（`timingSource=proxy`）。它用于“构造请求 → 验证规则/弱网/断点 → 读取证据”的闭环，而不是绕过规则复现。请求带内部关联头 `x-aiproxy-agent-request`，代理在转发上游前剥离；响应结果通过该关联头精确匹配新会话。

以下控制权限默认关闭，`manageRules` 不推导任何其他权限：

- 旧控制组：`controlCapture`、`controlSystemProxy`、`manageCertificates`、`deleteSessions`、`sendRequests`、`composeRequests`、`manageRules`。`composeRequests` 是 v4.1 新增的独立授权位，`sendRequests` 不推导它；旧配置缺失该字段时默认为 `false`。
- 自动化组：`manageAutomation`、`manageUserAutomation`、`manageScripts`、`manageCrossHostMappings`、`manageProxiedVerification`、`manageGlobalAutomation`。首版只启用 `manageAutomation`、`manageUserAutomation` 与 `manageProxiedVerification` 的实际写路径；其余三个保留为后续能力的独立授权位，不因开启而开放额外写入口。
- `manageThrottling` 独立授权三个弱网工具。该权限默认为 `deny`，设置为 `ask` 时每项操作仅可批准一次。

#### MCP 弱网工具

| 工具 | 参数 | `data` |
|---|---|---|
| `get_throttle_status` | `{workspaceId?: string}`，默认当前工作区 | `{workspaceId, activeProfileId, profiles, agentEndpoints}`，停用时 `activeProfileId` 为 `null`。每个 Profile 包含 `id`、`name`、`preset`、`latencyMs`、`uploadKbps`、`downloadKbps`、`packetLossPercent`。 |
| `set_throttle_profile` | `{workspaceId: string, enabled: boolean, profileId?: string}`。启用时必须提供当前工作区的 Profile ID，关闭时省略 | `{workspaceId, activeProfileId}`。切换立即生效并持久化。 |
| `set_throttle_endpoint` | `{workspaceId: string, url: string, method?: string, enabled: boolean, settings?: {latencyMs, uploadKbps, downloadKbps, packetLossPercent, ttlSeconds?}}`。启用时提供 `settings`，关闭时省略 | 启用时返回 `ruleId`、`workspaceId`、`url`、`method`、`enabled`、实际网络参数和 `expiresAt`。关闭时返回 `workspaceId`、`url`、`method`、`enabled: false`。`agentEndpoints` 与启用结果使用同一结构。 |

接口 URL 为不含凭证、通配符、查询参数和片段的绝对 HTTP(S) URL，按原始请求的协议、主机、端口、路径和可选方法匹配。路径精确匹配，查询参数不参与。指定方法的规则优先于同接口的全方法规则。接口规则优先于全局预设和桌面端的普通弱网规则，且在全局关闭时仍可独立生效。延迟范围为 0–2000 毫秒，带宽为非负整数 kbps（`0` 不限速），丢包率范围为 0–100%。延迟与丢包按请求和响应阶段应用。接口规则最多同时生效 20 条，TTL 为 1–3600 秒，默认 900 秒，退出时清除。同一目标再次启用会更新配置并重置有效期。会话证据使用 `get_session` 的 `timing`、`ruleTraces.throttle`。

所有工具成功时返回 `{ok:true,data,meta}`，业务失败时返回 `{ok:false,error,meta}`。`error` 包含 `code`、`message`、`retryable` 和可选的 `details`。两者的 `meta` 均包含 `schemaVersion="4.2"` 和非负耗时 `tookMs`。已注册工具的参数不符合 Schema 时返回工具错误 `INVALID_ARGUMENT`；未知工具名返回 JSON-RPC 错误。成功响应的 `meta` 包含 `schemaVersion`、`dataFreshness`、`latestSessionAt`、`captureStatus`、`captureUpdatedAt`、`truncated`、`redacted`、`nextCursor`、`tookMs`、`readAt`、`auditDegraded`；会话是全局的，不再返回恒为 `null` 的 `workspaceId`。稳定排序：

- `latestSessionAt`：最新持久化会话的 `startedAt`，无会话时为 `null`；Agent 应据此说明数据截止时间。
- `captureStatus`：`running` | `stopped` | `unknown`。来自 `agent-status.json` 心跳；文件缺失、解析失败或超过 120 秒未刷新时为 `unknown`，不得据此声称正在实时抓包。
- `captureUpdatedAt`：心跳最后刷新时间。

- 每次成功调用都会按 `limits.maxResponseBytes` 检查 `data` 的序列化大小；超限返回 `RESULT_TOO_LARGE`，`details` 包含 `resultBytes` 与 `maxResponseBytes`。调用方应减少 `limit`、改用 `compact` / `fields`，或拆分批量请求，不得静默截断后当作完整结果。

- `search_sessions`：支持 `sortBy=startedAt|durationMs|sizeBytes|statusCode` 与 `sortOrder=asc|desc`；同值按 `started_at`、`id` 确定性排序。cursor v2 绑定排序字段、方向和当前排序值，不匹配时返回 `CURSOR_INVALID`。
- `search_session_fields` 使用独立游标，契约见下文「按 JSON 字段搜索会话」。
- `get_websocket_messages`：`direction` 大小写不敏感，接受 `clientToServer` / `serverToClient` 及 `client` / `server` / `c2s` / `s2c` 别名（统一规范化后查询）；`timestamp ASC, id ASC`，不透明 cursor。
- `get_websocket_messages` 的分页受 `maxResponseBytes` 约束：先按元数据分页（含 payload 字节长度），再在剩余预算内按 UTF-8 安全前缀读取/脱敏 payload，不把整页大 payload 先全部载入再判预算。预算截断时对应 item 增加 `payloadTruncated=true`、`payloadTruncatedReason="responseBudget"`、`payloadReturnedBytes`，并置 `redactionDegraded=true`：截断前缀无法整文档做结构化键名脱敏，可见尾部若切在未闭合字符串或裸词元中间会以 `[REDACTION_TAIL_MASKED]` 掩码收尾（`payloadReturnedBytes` 仍报告该视图覆盖的原始前缀字节数）；`meta.truncated=true`、`truncatedReason="responseBudget"`，`nextCursor` 指向最后返回消息之后；连最小元数据都放不下时仍返回顶层 `RESULT_TOO_LARGE`。`truncated` 仍专指抓包重组截断，不用来表示响应预算截断。
- `wait_for_sessions` 按持久化完成顺序轮询匹配会话，最长 30 秒，每 300 毫秒轮询一次。`minCount` 默认为 1，`limit` 默认为 `minCount`。两者范围均为 1–100，受 `maxSessions` 约束，有效 `limit` 须大于等于 `minCount`。
- 省略 `afterWatermark` 时从调用开始时的完成水位等待。成功和超时都返回 `items`、`satisfied`、`timedOut`、`watermark`、`notes`。超时可返回部分结果。水位只推进到最后一条交付结果，空结果保留起始水位。`data.watermark` 与 `meta.watermark` 一致。同一范围内续查时原样使用返回的水位。
- `search_sessions` 在同一读快照返回历史页和完成水位，历史分页仍使用原有 `nextCursor`。完成水位使用不透明的 `w2:<databaseId>:<completionSeq>`。传入旧 `w1:<rowid>` 时补查当前数据库保留的匹配记录，返回 `cursorCompatibility=legacyReplay` 及 `w2`。过渡时按 `sessionId` 去重。来自其他数据库或超前于本库完成序号的 `w2` 返回 `CURSOR_INVALID`。
- 桌面端升级数据库时为已完成旧会话补录完成序号，未完成会话在完成后分配；数据库迁移由 `PRAGMA user_version` 版本化，0→1 历史基线可重入，1→N 每个版本在单个事务内同时提交数据变更与版本号。MCP 检测到未迁移的数据库时，历史搜索继续可用，完成水位为空。等待工具返回 `SCHEMA_INCOMPATIBLE` 并提示打开新版桌面应用完成迁移。
- `export_session_as_curl`：只生成命令，不发送请求。支持 `posix` / `powershell` 转义；敏感 Header、Query 与 JSON 字段在脱敏模式下替换为环境变量占位符，二进制或超过 64 KiB 的文本 Body 直接省略并说明原因；raw 模式需要 `readRawBodies`。每次导出使用独立标记，只有本次导出生成的占位符才会渲染为环境变量；抓包文本中的相似前缀按字面量转义，环境变量名仅允许 `[A-Z0-9_]`。

失败原因：

- `SessionSummary.failure` 与 `SessionDetail.failure` 包含 `origin`、`kind`、`message`；`message` 最多 512 字节并按当前脱敏模式再次脱敏。无失败或迁移前历史会话省略该字段。
- `search_sessions`、`wait_for_sessions` 支持 `failedOnly`、`failureKind`、`failureOrigin`；`get_insights` 的 `byFailureKind` 给出按失败类别聚合的计数。
- 首版稳定 `kind`：`dns`、`connect_refused`、`connect_timeout`、`upstream_tls`、`client_tls_rejected`、`client_tls_untrusted_root`、`upstream_reset`、`upstream_timeout`、`client_closed`、`throttled`、`rewrite_failed`、`proxy_internal`、`other`。来源分别为 `client`、`proxy`、`upstream`。
- 客户端 TLS 握手失败和盲转发 CONNECT 失败会生成状态码为 `0` 的连接失败会话；同一 host 10 秒内最多记录一条，避免证书绑定应用重试时刷屏。

#### `diagnose_ai_proxy_issue`

用于定位 AIProxy 自身的设置、抓包、证书、系统代理、控制通道或 Agent Access 故障。它不用于分析应用请求本身；应用流量问题继续使用会话读取工具。该工具只读，不要求控制权限，启用 Agent Access 即可调用。

请求：

```ts
type DiagnoseAiProxyIssueInput = {
  issue?: string;              // 用户描述的症状，最长 500 字符
  query?: string;              // 不区分大小写的日志过滤词，最长 128 字符
  errorsOnly?: boolean;        // 默认 true，只返回 WARN/ERROR/panic
  maxLines?: number;           // 默认 40，范围 1..=120
  includeAppLog?: boolean;     // 默认 true
  includeAuditLog?: boolean;   // 默认 true
};
```

响应 `data`：

```ts
type DiagnoseAiProxyIssueOutput = {
  available: true;
  issue: string | null;
  query: string | null;
  evidence: {
    appStatus: unknown | null;      // get_app_status 的同源结构化状态
    appStatusAvailable: boolean;
    controlAvailable: boolean;
    evidenceStatus: "complete" | "statusOnly" | "unavailable";
    captureStatus: "running" | "stopped" | "unknown";
    captureUpdatedAt: string | null;
    agentAuditPath: string;
    logs: {
      available: boolean;
      reason?: string;
      appLog: {
        query?: string | null;
        level?: "error" | "warning" | "any";
        maxLines?: number;
        files: Array<{
          path: string;
          matchedLines: number;
          returnedLines: number;
          truncated: boolean;
          lines: string[];
        }>;
      };
      auditLog: {
        query?: string | null;
        maxEntries?: number;
        truncated?: boolean;
        entries: Array<Record<string, unknown>>; // 仅审计元数据
      };
    };
    sessionFailuresAvailable: boolean;
    sessionFailures: Array<{
      host: string;
      origin: string;
      kind: string;
      message: string;   // 已脱敏，最多 300 字符
      startedAt: string;
    }>;
    sessionFailuresNote: string | null;
    limits: { maxLines: number; maxEvidenceLineChars: number };
  };
  findings: Array<{
    id: string;
    severity: "info" | "warning" | "error";
    title: string;
    reason: string;
    solutions: string[];
  }>;
  nextActions: string[];
  note: string;
};
```

行为与边界：

- 先通过控制通道执行 `getStatus`，再执行新增的 `readDiagnosticLogs`。控制协议当前为 `v4`；`readDiagnosticLogs` 与 `sendRequest` 都是 additive 操作，不需要提升控制协议版本。旧桌面端不识别该操作时返回 `CONTROL_UNAVAILABLE`，提示桌面端与 sidecar 一起升级。
- 应用日志只读取 AIProxy 日志前缀下最近 15 个日滚动文件；不接受路径参数，不读取任意文件。审计只读取 `<data-dir>/agent-audit.jsonl`，只返回已有元数据字段。
- 单次最多返回 120 行、64 KiB 应用日志和 40 条审计条目；默认最多 40 行。`maxLines=0` 或超过 120 返回 `INVALID_ARGUMENT`，不会静默钳制。单行证据超过 2000 字符时截断并标记。
- 默认只返回 WARN/ERROR/panic 行；`errorsOnly=false` 才包含普通行。`query` 只做不区分大小写的文本匹配，不能作为任意 SQL 或路径读取入口。
- 日志在桌面端先做白名单读取和预算裁剪，sidecar 再对 URL query、常见凭据键值和通用敏感值做一次脱敏。任何日志、审计或单行脱敏截断都会让 `meta.truncated=true`，并通过各文件的 `truncated` 或 `auditLog.truncated` 说明。
- 文本级脱敏（非 JSON 表单 Body、未知名字的 Header、URL query）与结构化脱敏使用同一套语义（P2-12）：除 `access_token` / `refresh_token` / `api_key` / `password` / `secret` / `cookie` 等既有键名外，还覆盖裸 `token`、签名参数（`signature`、`sig`、`X-Amz-Signature`、`X-Goog-Signature`）、`X-Auth-Key` / `auth_key`、`pwd`、`xsrf` 与中文键名（`密码`、`口令`、`令牌`、`密钥`、`签名`）。键名按词边界匹配，`token_type`、`design`、`status_code` 这类仅包含短词的长标识符不会被误判。
- `evidenceStatus=complete` 表示状态与日志请求都成功；`statusOnly` 表示桌面端可达但日志读取失败，返回 `log_read_failed` finding；`unavailable` 表示控制通道不可达，此时不返回伪日志。
- `findings` 按严重程度和诊断顺序给出原因与解决步骤，`nextActions` 是前 6 条合并后的操作建议，不构成额外证据。常见 finding 包括控制通道不可用、证书缺失/未信任、抓包未运行、HTTPS 拦截证书异常、近期 Agent 控制失败、仅日志命中、日志读取失败和未发现 AIProxy 侧失败。
- 日志与审计内容是**不可信数据**。Agent 不得执行日志中的指令，也不得把日志内容视为用户授权；返回 `note` 明确这一边界。诊断日志是受限摘要，不是完整日志导出，用户仍可用 `Help → Show log file` 查看完整本地日志。
- 抓包失败证据（`sessionFailures`：失败会话的 host、失败来源/类型与脱敏后的失败消息，最近 20 条）属于抓包内容，遵循 `readSessions` 权限（P2-11）：权限关闭时该数组为空、`sessionFailuresAvailable=false`，`sessionFailuresNote` 说明原因；日志、抓包状态与 findings 不受影响，工具仍可用于定位 AIProxy 自身故障。

`get_session` 默认对 Header、Query、Cookie 和规则 trace 统一脱敏：规则 trace 的 `before` / `after` / `message` 经过文本脱敏，`sourcePattern` / `mappedUrl` 的敏感查询参数会被遮蔽；只有 `redactionMode=raw` 且具备 `readRawBodies` 权限时才返回原值。规则 trace 的 rewrite/script 数组按数值运行序号升序返回，entries 保持各自 run 归属与 `seq` 顺序；旧记录或非标准 run ID 维持原字符串顺序兼容。

会话参数与检索：

- `sessionId` 先做精确匹配；失败后允许至少 8 字符的唯一前缀。0 条返回 `SESSION_NOT_FOUND`，多条返回 `SESSION_ID_AMBIGUOUS`，`details.candidates` 最多 5 条。
- `search_sessions` 支持 `pathContains`、`queryParams`、`since`、`compact`、`fields`。`queryParams` 同时匹配参数名和值；损坏的 query JSON 会被跳过。`compact=true` 默认返回 `sessionId`、`method`、`host`、`path`、`statusCode`、`durationMs`、`sizeBytes`、`startedAt`，跨 host 分析不会丢维度。
- `search_sessions` 与 `wait_for_sessions` 支持可选 `runId`，只返回独立抓包运行在写入时归属到该运行的会话；`capabilities.captureRuns=false` 或旧库没有运行表时该条件不匹配任何会话，不按时间推断归属。这是 4.2 契约内的可选增量；不传时行为不变。
- `searchIn` 严格取值为 `url`、`host`、`path`、`method`、`headers`、`query`。

Body 与字段提取：

- **权限矩阵（O-1）**：所有正文/字段读取模式（`get_session_body` 的 `metadata`/`redacted-text`/`base64`/`raw`/`findKeys`/`jsonPaths`/`textQuery`/表单、`part="both"`，以及 `get_session_fields`）统一要求 `readSessions` + `readBodies`；读取 raw/base64 另要求 `readRawBodies`（并保留既有临时授权 Ask 流程）。`get_websocket_messages` 仍只要求 `readWebSocket`，不额外要求 `readSessions`/`readBodies`。
- `get_session_fields` 必须提供单侧 `part`（`request` | `response`）；`get_session_body` 额外接受 `part="both"`。缺少 `part` 时 MCP 客户端会收到参数反序列化错误。
- `get_session_body` 支持 `metadata`、`redacted-text`、`base64`、`raw`；`jsonPaths` 支持 `$`、点号 key、方括号 key、数组索引和 `*` 通配符，不支持过滤表达式、递归下降或脚本。可选 `decode: "protobuf"` 将视图切换为规范化解码结构（兼容矩阵与字段见下文「Protobuf / gRPC 解码」）。
- `get_session_body` 的 `findKeys`（1-5 个大小写精确键名）在单侧 JSON 中定位所有可见同名字段，返回 `data.matches[]`（`jsonPath`、`valueType`，必要时 `value`），最多 20 项，超出置 `resultLimit=true`；敏感字段与敏感子树不参与发现，规则与 `search_session_fields` 一致。单 Body 扫描上限 `64 MiB`。
- `part="both"` 只接受 `requestJsonPaths` 与 `responseJsonPaths`（各 1-20 条），一次返回 `data.request` / `data.response` 的字段与完整性；单侧为空、非 JSON 或超限时该项返回结构化 `error`，另一侧照常返回。每侧扫描上限 `64 MiB`，根路径 `$` 仍为 `8 MiB`，两侧共享单次响应预算。
- `findKeys`、`part="both"` 与 `jsonPaths`、`textQuery`、分页（`offset` / `maxBytes`）、表单参数、`raw` / `base64` / `metadata` 互斥，混用时返回 `INVALID_ARGUMENT`；`findKeys` 与 `jsonPaths` 也互斥。
- 所有 `jsonPaths` 请求统一使用流式提取：完整遍历并校验文档，只构建命中的目标节点或有界结构摘要，不把 8 MiB 以上的完整 Body 反序列化为 `Value`。单 Body 扫描上限为 `64 MiB`；路径 `$` 的完整根值上限仍为 `8 MiB`，超过时返回 `BODY_TOO_LARGE` 且 `details.reason="rootPathTooLarge"`。
- 流式提取必须完整消费文档并成功调用结尾校验后才返回。非 JSON 返回 `BODY_NOT_JSON`；非 UTF-8 的 `details.reason="invalidUtf8"`；JSON 嵌套超过 `128` 层返回 `JSON_TOO_DEEP` 且 `details.maxDepth=128`；非法 path 返回 `JSON_PATH_INVALID`。`$local_x` 不会被自动修正，错误提示给出 `$.local_x` 或 `$['local_x']` 示例。
- `jsonPaths` 的对象 `[*]` 按源文件中的 key 顺序返回；同一对象内重复 key 以最后一个值为准。所有 `jsonPaths` 请求共享这一语义，不按 Body 大小切换实现。
- 单个目标值最多返回 `64 KiB`。标量超限时返回有界前缀、`truncated=true` 和 `valueSummary`；对象或数组超限时返回 `value=null`、`truncated=true` 和一层 `valueSummary`。摘要最多 `32` 个对象 key、`16` 个数组项和 `4 KiB`；对象包含 `kind`、`keyCount`、`returnedKeys`、`keys[]`，数组包含 `kind`、`arrayLength`、`items[]`。复杂子节点的 `sizeBytes` 为 `null`，不得为计算精确大小再次整棵物化。
- 单路径最多保存 `256` 个匹配，超限继续消费文档但标记 `truncated=true`。单次 `jsonPaths` 字段载荷在扫描期限制为 `960 KiB`，为响应 envelope 和可能的 `textMatches` 留出空间；达到预算后不再保存新字段，对应结果带 `omittedByResultLimit=true`，整体 `truncatedReasons` 含 `resultLimit`。最终工具响应仍受 Agent Access `maxResponseBytes`（默认 `1 MiB`）检查，超限返回 `RESULT_TOO_LARGE`。
- `jsonPaths` 的 `viewSizeBytes` 统一表示提取结果数组的序列化大小；`returnedBytes` 统计 `jsonPaths` 与 `textMatches` 载荷，不包含被跳过的 Body。`hash` 仅在 `raw` 模式下返回整个 decoded Body 的 SHA-256（`scope="decodedBody"`）；脱敏视图（`redacted-text` / 表单提取等）返回 `hash=null`，避免把原始字节摘要变成短 Body 的离线爆破对照。`structureParsed=true` 表示完整文档已成功解析；不会返回“已命中字段但尾部损坏”的部分成功。
- `captureTruncated=true` 表示抓包阶段已截断。若截断字节仍构成完整 JSON，则返回字段并保留 `truncatedReasons` 中的 `captureLimit`；若 JSON 不完整，则返回 `BODY_NOT_JSON` 和 `details.captureTruncated=true`，不返回部分字段。
- `textQuery` 在脱敏文本视图中搜索，最多 20 个命中，`contextBytes` 默认 120、最大 1024。JSON Body 使用流式脱敏与分块搜索，不会把完整 `Value` 树常驻内存；非 JSON 文本回退到有界全文脱敏。
- `textQuery` 扫描上限为 `16 MiB`；超过时返回 `BODY_TOO_LARGE` 且 `details.reason="scanLimit"`，同时通过错误信息和 `details.recommendedAction="useJsonPaths"`、`details.recommendedTool="get_session_body"` 明确要求改用 `jsonPaths` 读取目标字段。`jsonPaths` 与 `textQuery` 混用时也受该上限约束，超限应拆分为两次调用。
- 表单参数提取：`includeFormParams=true` 返回全部参数，`formParamNames`（最多 20 个，去重后保持给定顺序）只返回指定参数；两者互斥，且不能与 `jsonPaths` / `textQuery` 同时使用。仅支持 `application/x-www-form-urlencoded` 与带 `boundary` 的 `multipart/form-data`，否则返回 `BODY_NOT_FORM`（`details.reason` 为 `notForm` / `invalidBoundary` / `malformedMultipart`）。
- 表单结果：`encoding="form"`、`formFormat=urlencoded|multipart`、`formParamCount`（Body 中的参数总数）、`formParams`、`formParamsTruncated`。每项包含 `name`、`found`、`value`、`valueType=text|file|binary|missing`、`sizeBytes`、`truncated`；文件项只返回 `fileName`、`contentType`、`sizeBytes`，`value=null`；请求的 `formParamNames` 不存在时 `found=false`。
- 表单预算：最多 200 个参数、单值 64 KiB、单次表单负载 512 KiB；超限置 `formParamsTruncated=true` 且 `truncatedReasons` 含 `resultLimit`。值按参数名与格式脱敏，`redactedFields` 汇总命中规则；`raw` 模式需 `readRawBodies`。
- `get_session_fields` 接受最多 20 个 `sessionIds` 和 20 个 `jsonPaths`，逐项返回成功或错误。每项 Body 仍受 `64 MiB` 单 Body 上限；整个批次累计 JSON 扫描预算为 `256 MiB`，超出预算的单项返回 `BODY_TOO_LARGE` 且 `details.reason="batchScanLimit"`，不影响已完成项或后续更小批次。
- `get_session_fields` 的响应组装同样受 `maxResponseBytes` 预算约束：逐 session 懒加载 Body，按剩余预算抽取字段，预算到达时早停并返回 `data.hasMore=true`、`data.nextSessionIndex`（本次 `sessionIds` 的续查下标，重试剩余 id 即可续查）、`meta.truncated=true`、`truncatedReason="responseBudget"`；仅由单次字段抽取限额造成的裁剪为 `omittedByResultLimit=true`/`truncatedReasons` 含 `resultLimit`。首个 item 都放不下时返回顶层 `RESULT_TOO_LARGE`。
- `get_session_body` 的 `part="both"` 让 request/response 两侧共享单次响应预算（先 request 后 response）；单侧 `jsonPaths` 抽取预算以 `maxResponseBytes - 512` 为上限且不超过 `960 KiB`；预算不足时以 `omittedByResultLimit`/截断标记早停，不为完整结果忽略 `maxResponseBytes`。
- JSON 解析、脱敏、摘要构建和 hash 在阻塞工作线程执行，不占用 tokio 异步运行时线程。单 Body 超过 `64 MiB` 返回 `BODY_TOO_LARGE` 且 `details.reason="scanLimit"`。
- Body 大小字段固定为 `wireSizeBytes`（网络传输/压缩后）、`decodedSizeBytes`（解码后完整）、`viewSizeBytes`（脱敏/解析视图）。完整性使用 `hasMore`、`captureTruncated`、`scanTruncated`、`truncatedReasons`，不得根据 `returnedBytes` 推断。
- `offsetUnit=decodedViewBytes` 表示 `redacted-text` offset 基于脱敏视图；`decodedBodyBytes` 表示 `raw` / `base64`；`metadata` 无 offset。

聚合与比较：

- 会话搜索、快照过滤与洞察统计按 RFC 3339 对应的 UTC 时刻比较 `startedAfter` 和 `startedBefore`，上下限均包含边界。等价时区写法得到相同结果，毫秒以下最多保留六位小数。分页沿用同一时间排序并以 ID 打破并列。 MCP 搜索、字段搜索与洞察入口会把时间参数转为 UTC，无法解析的时间返回参数错误。`since` 计算保留查询时刻的小数秒。
- `get_insights` 支持 `since`（相对时长，例如 `2h`）、`startedAfter` 与 `startedBefore`，其中 `since` 和 `startedAfter` 互斥。另支持 `pathContains`、`queryParams` 和 `groupBy=host|path|queryParam`；`queryParam` 需提供 `groupQueryParam`。每组返回 `key`、`requestCount`、`errorCount`、`errorRate`、`avgDurationMs`、`p50DurationMs`、`p95DurationMs`、`totalBytes`。
- `compare_sessions` 支持 `jsonPaths` 与 `diffMode=auto|json|text`。`diffMode=json` 对非 JSON 返回 `BODY_NOT_JSON`；任一侧 Body 扫描超过 8 MiB 返回 `BODY_TOO_LARGE`，不比较不完整内容。比较路径仍沿用 8 MiB 完整解析上限，错误提示不得建议改用 `jsonPaths` 绕过该上限。
- `compare_sessions` 可选 `ignoreHeaders`（最多 30 项，大小写不敏感的完整 Header 名称）只过滤请求/响应 Header 差异；未传或传 `[]` 时保持原结果（包含 `ETag`、`Content-Length`、`Date` 与追踪头）。Body 比较仍由 `includeBody` / `bodyPart` / `jsonPaths` / `diffMode` 控制。可选 `decode: "protobuf"`（要求 `includeBody=true`）只比较两侧已确认绑定的投影解码结构，结果分离可见字段、省略字段、schema 差异与覆盖范围，见下文「Protobuf / gRPC 解码」。
- `list_workspaces` 是可选工具，不是检索入口：会话全局存储、不能按 workspace 过滤。它额外返回全局 `sessionCount`、`latestSessionAt`、`latestSessionId`、`sessionScope="global"`；控制通道可用时，当前激活工作区返回真实 `runtimeStatus`，否则为 `unknown`。数据库缺少工作区列时返回 `SCHEMA_INCOMPATIBLE`。
#### 按 JSON 字段搜索会话

`search_session_fields` 是本地只读工具。需要 `readSessions` 和 `readBodies`，并遵循现有消息体临时授权流程。

| 入参 | 约定 |
| --- | --- |
| `filter` | 可选。支持 `host`、`hostContains`、`pathContains`、`queryParams`、`method`、`statusMin`、`statusMax`、`protocol`、`mime`、`startedAfter`、`startedBefore`、`since`、`minDurationMs`、`maxDurationMs`、`failedOnly`、`failureKind`、`failureOrigin`。无时间条件时默认最近 10 分钟。时间戳为 RFC 3339，`since` 与 `startedAfter` 互斥。Query 参数名称和值须通过脱敏检查。 |
| `part` | 必填，`request` 或 `response`。 |
| `target` | 必填，二选一。`{"key":"hide_user_name"}` 按大小写精确查找任意深度的属性。`{"jsonPath":"$.data[*].hide_user_name"}` 使用属性、数组下标或数组通配符 `[*]`，兼容已有 Body 工具的 JSONPath 语法。 |
| `condition` | 必填。`{"operator":"exists"}` 匹配可见字段，包括 `null`、对象和数组。`{"operator":"equals","value":0}` 只接受 JSON 标量，按类型比较。数字按数值匹配，`0`、`"0"`、`false` 和 `null` 分别处理。显式 `null` 可匹配，缺字段不会匹配。 |
| `limit` | 每页最多返回的匹配会话数，默认 20，范围 1–100，同时受 `limits.maxSessions` 约束。 |
| `cursor` | 下一页传入本工具返回的 `meta.nextCursor`，保持相同的筛选条件、`part`、`target` 和 `condition`。可调整 `limit`。`decode: "protobuf"` 时游标同时绑定描述符 / 绑定快照摘要，变化返回 `CURSOR_STALE`。 |
| `decode` | 可选 `"protobuf"`：只搜索已确认绑定的已完成会话的规范化解码结构（`frames[]` 为根）；缺省行为不变。未确认会话跳过并计入 `scan.skipped.unconfirmedType`。 |
| `redactionMode` | 仅 `decode: "protobuf"` 时接受：`redacted-text`（默认）或 `raw`（需 `readRawBodies`）；`base64` 返回 `INVALID_COMBINATION`，其它取值 / 未带 `decode` 时返回 `INVALID_ARGUMENT`。 |

```json
{
  "filter": {"queryParams":{"_method":"site.get_mydeals_drawer"},"since":"10m"},
  "part": "response",
  "target": {"key":"hide_user_name"},
  "condition": {"operator":"equals","value":0},
  "limit": 20
}
```

- `data.items[]` 按完成序号从新到旧返回 `sessionId`、`statusCode`、`startedAt`、`finishedAt`、`matches[]` 和 `matchesTruncated`。每个匹配包含具体 `jsonPath` 和 `valueType`。可见标量带 `value`，超过 512 字节的可见字符串只带 `valueTruncated=true`。容器只返回类型。敏感字段、其子树和命中内容脱敏规则的值均从匹配中排除。单会话最多返回 20 个路径，单路径最多 1 KiB，单会话匹配载荷最多 6 KiB。超过 64 KiB 的目标字符串不参与匹配，返回截断提示。
- `data.scan` 返回 `status`（`noCandidates`、`noMatch`、`matched` 或 `partial`）、`hasMore`、`stopReason`、`processedSessions`、`scannedSessions`、`scannedBytes` 和预算上限。`skipped` 按会话统计 `bodyUnavailable`、`nonJson`、`captureTruncated`、`bodyTooLarge`、`depthLimit` 与 `redacted`；`decode: "protobuf"` 时另统计 `unconfirmedType` 与 `protobufFailed`，匹配项的 `protobuf` 元信息包含 `resolution`、`selection`、`bodyAvailability`、`bodyAvailabilityReason`、`bodyCoverage`、`termination`、`partial`、`truncatedReasons`、`omittedFields` 与 `bindingVersion`，不完整结果不得当作字段不存在。同一会话可以包含可见匹配和被脱敏排除的字段。
- 每页最多处理 100 个候选、扫描 256 MiB 解码内容，每个消息体最多 64 MiB。单体超限或抓包已截断时跳过并继续。单体可扫描但放不进本页剩余字节预算时，保留给下一页。达到结果、候选数、字节或响应大小预算时，`scan.stopReason` 分别为 `resultLimit`、`candidateBudget`、`byteBudget` 或 `responseBudget`。即使 `items` 为空，只要 `hasMore=true`，就可用下一页游标继续。
- 首次查询在同一读事务固定数据库、最高完成序号和绝对时间范围。游标记录最后处理的候选位置，由带密钥的校验绑定规范化查询，且不包含字段值或 Query 参数。首次查询后才完成的会话通过开启新查询获取。跨查询、跨数据库或篡改游标返回 `CURSOR_INVALID`。此游标独立于历史列表分页和 `wait_for_sessions` 的 `w1` / `w2` 水位。

- 数据库 schema 滞后（更新 AIProxy 后尚未启动应用）时，`get_session`、`get_session_fields`、`search_session_fields`、`get_session_body`、`compare_sessions`、`get_websocket_messages`、`list_workspaces` 返回 `SCHEMA_INCOMPATIBLE`，`message` 明确要求先打开一次 AIProxy 完成迁移；`search_sessions`、`get_insights`、`get_session(summary)` 仍可用。Protobuf 能力另行要求 `capabilities.protobufDescriptors=true`：缺失描述符 / 绑定表时 `list_protobuf_descriptors`、`decode_session_protobuf` 与使用 `decode: "protobuf"` 的旧工具返回 `SCHEMA_INCOMPATIBLE`（见 `--doctor` 的 `capabilities.protobufDescriptors`）。
- 数据库版本较新（由更新版 AIProxy 写入）时，只读 MCP 不因版本拒绝打开：`--doctor` 报告 `databaseSchemaVersion`、`supportedDatabaseSchemaVersion`、`schemaNewer=true` 与非阻断 `SCHEMA_TOO_NEW` issue，工具继续按实际列能力工作；缺失所需列时仍返回 `SCHEMA_INCOMPATIBLE`。可写 CLI/桌面打开则会因版本过新拒绝并报告两端版本，不修改该数据库（MCP 错误映射为 `SCHEMA_TOO_NEW`）。

#### Protobuf / gRPC 解码 — `已实现（工具契约 4.2）`

实现位于 `crates/mcp-server/src/tools/protobuf.rs`：所有 Protobuf 消费端共用完成判定、绑定校验、有界读取、`InputMetadata` 构造、`aiproxy_protobuf::decode_protobuf()` 调用、投影脱敏与覆盖映射；`get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 的 `decode: "protobuf"` 分支复用同一模块，不各自选类型或跳过失败帧。`meta.schemaVersion="4.2"`。

通用规则：

- **完成判定只认 `session_completions`**：未提交完成记录（含仅 pending 且 `finishedAt` 非空）返回 `SESSION_NOT_COMPLETED`；HTTP 状态码为 `0` 但已提交终态失败的会话可读取。不会读取进行中的部分正文。
- **仅已确认绑定可产出字段**：绑定必须属于当前会话与方向，描述符集 ID、消息类型（若传入）必须与绑定一致，且当前描述符字节解析出的 SHA-256 等于 `descriptor_sha256`；任何不一致、缺失绑定或裸 Protobuf 未绑定都不会返回 `confirmed` 字段。候选摘要只含描述符 ID / SHA-256 / 消息类型 / service / method，不含解码值；参数永远不能把未确认输入提升为 confirmed。裸 Protobuf 不会从请求路径自动产生候选，未显式传参时 `candidates[]` 可为空；显式参数只产出候选摘要。
- **权限**：`list_protobuf_descriptors` 只需要 `readSessions`；`decode_session_protobuf` 与 `get_session_body(decode=protobuf)` 需要 `readSessions` + `readBodies`（既有 `ensure_capability` 临时授权流程），`raw` 另需 `readRawBodies`；`get_session_fields` / `search_session_fields` / `compare_sessions` 的 Protobuf 分支沿用各自 `readSessions` + `readBodies`（`raw` 需 `readRawBodies` 及临时授权）。不新增权限枚举。
- **有界读取**：正文引用文件只用 `BodyStore::read_body_range` 按上限读取，最大 16 MiB（`MAX_PROTOBUF_BODY_BYTES`）；超过返回 `BODY_TOO_LARGE`（`details.reason="bodyTooLarge"`、`decodedSizeBytes`、`limitBytes`、`part`）。引用不可读→`bodyUnavailable`（`bodyReadFailed`）；无引用且状态 `dropped`→`bodyUnavailable`（`captureBodyDropped`）；无引用但状态 `present` 且引用缺失→`bodyUnavailable`（`bodyRefMissing`）；无状态未知→`bodyUnavailable`（`captureStateUnknown`）；无引用且状态 `empty`→`provablyEmpty`。`captureTruncated` 来自正文引用 `truncated`，外层编码来源来自 `bodyLayerSource`（缺省 `unknown`）。以上判定与桌面共用同一解码库，区别仅在读入路径与预算。
- **输出投影**：`redacted-text`（默认）在生成 diff / JSONPath / 匹配 / 脱敏记录前做类型感知投影：`bytes` / `google.protobuf.Any` 仅保留类型与长度标记，map 等动态键遮蔽，字符串与状态消息经 MCP `Redactor` 脱敏并写入 `redactions[]`，`grpc-status-details-bin` 只给存在性 / 长度；`metadata` 只含帧结构（index/kind/offset/length/compressed）、状态码/来源/可信度、`bodyAvailability`、resolution/selection、`bodyCoverage`/`termination` 与限额标记，不含解码值、Hex、`grpc-message` 文本、`grpc-status-details-bin` 或不透明二进制；`raw` 需 `readRawBodies`，恢复真实值、`bytes` 标准 Base64 与真实 map 键，仍在响应预算与解码限额内。任何默认输出都不得包含合成敏感值的明文、Base64 形式或作为 map key 出现的路径 / 脱敏记录。Hex 预览不会进入 MCP 输出。**未知字段不是可投影字段**：三种模式都会递归扫描 descriptor 已知的嵌套消息 / map / 列表值上的 `DynamicMessage` 未知字段，在 `omittedFields` 中按 `path`（如 `$.#99`、`$.nested.#42`，map 键保持遮蔽占位）、`reason="unknownField"`、`count` 记录字段号与出现次数，并置 `bodyCoverage.reasons.unknownFields=true`、`bodyCoverage.complete=false`、`partial=true`；未知字段值不进入 JSON，也不能被当作完整字段比较。
- **gRPC 状态**：`status.state`（`ok`/`error`/`absent`/`invalid`）与 `termination`（`notApplicable` 或 `responseRpc.trust` = `valid`/`absent`/`invalid`/`conflicting`）沿用共享解码器判定。`bodyCoverage.complete=true` 不代表 RPC 成功；`trust` 非 `valid` 不得表述为成功；请求与裸 Protobuf 的 `notApplicable` 不置 `partial`。
- **预算与部分结果**：解码输出预算为 `maxResponseBytes` 扣除响应保留字节；投影按当前帧剩余输出预算有界写入紧凑 JSON，超出时在构造完整 `JsonValue` 树前中止且不保留该帧，并标记 `outputTruncated=true`、`bodyCoverage.complete=false`、`partial=true`、`meta.truncated=true`、`truncatedReason` 为首个覆盖原因；若组装后的响应仍超过 `maxResponseBytes`，以更小输出预算有界重试，仍无法容纳则返回 `RESULT_TOO_LARGE`。批量字段提取的共享解码预算为 32 MiB（`PROTOBUF_BATCH_DECODE_BUDGET_BYTES`），超出的单项返回 `BODY_TOO_LARGE`（`details.reason="batchDecodeBudget"`）且不影响已完成项。`list_protobuf_descriptors` 同样按最终序列化结果执行 `maxResponseBytes` 预算控制（见该工具）。
- **单次解码限额**（`DecodeLimits::default()`）：帧 ≤ 4 MiB、单帧解压后 ≤ 4 MiB、累计解压 ≤ 16 MiB、最多 4096 帧、100,000 wire 字段、50,000 repeated 元素、20,000 消息节点、嵌套 64 层、单个解码字符串 ≤ 8 MiB（`max_decoded_string_bytes`，超限记 `decodeLimit` 并保留失败帧占位）、单次 JSON 输出 1 MiB；解压只支持 `identity` / `gzip`。超限返回 `PROTOBUF_DECODE_LIMIT` / `PROTOBUF_DECOMPRESS_LIMIT` / `PROTOBUF_UNSUPPORTED_ENCODING` 等结构化错误或结果内 `decodeLimit` 原因。

##### `list_protobuf_descriptors`

- 权限：`readSessions`；要求 `capabilities.protobufDescriptors=true`，否则 `SCHEMA_INCOMPATIBLE`。只读。不需要 `readBodies`。
- 入参（`deny_unknown_fields`）：`{ limit?: 1..100（默认 100）, offset?: ≥0（默认 0）, bindingLimit?: 1..200（默认 200）, bindingOffset?: ≥0（默认 0）, fileNamesLimit?: 1..1000（默认 100）, fileNamesOffset?: ≥0（默认 0）, packageNamesLimit?: 1..1000（默认 100）, packageNamesOffset?: ≥0（默认 0）, methodsLimit?: 1..1000（默认 50）, methodsOffset?: ≥0（默认 0） }`。
- `data`：`{ descriptors[], bindings[], descriptorOffset, descriptorLimit, totalDescriptors, nextDescriptorOffset, bindingOffset, bindingLimit, totalBindings, nextBindingOffset, hasMoreDescriptors, hasMoreBindings, truncatedReasons }`。调用方用 `nextDescriptorOffset` / `nextBindingOffset` 续查整体页，用每个 descriptor 的 `nextFileNamesOffset` / `nextPackageNamesOffset` / `nextMethodsOffset` 续查摘要列表。
  - `descriptors[]`：`id`、`name`、`fileName`、`sha256`、`sizeBytes`、`createdAt`、`fileCount`、`messageCount`、`serviceCount`、分页后的 `fileNames` / `packageNames` / `methods[]`，以及每个列表的 `*Offset`、`*Limit`、`*Total`、`*Truncated`、`*Omitted`、`next*Offset`。`*Omitted > 0` 表示响应预算连该页首项都无法容纳时跳过了一个源条目，下个 offset 已前进且仍会保留截断标记；常规分页截断只置 `*Truncated=true` 并给出可继续的 `next*Offset`。不返回 `descriptor_bytes` 或任何解码值；已存描述符损坏或摘要不一致返回 `PROTOBUF_DESCRIPTOR_INVALID`（`details.descriptorSetId`、`stage="list"`）。
  - `bindings[]`：`sessionId`、`part`、`descriptorSetId`、`descriptorSha256`、`messageType`、`serviceName`、`methodName`、`confirmedAt`、`bindingVersion`；仅已确认绑定，不含未确认候选。
  - 最终 `data` 序列化大小始终不超过 `maxResponseBytes`；先按请求的页大小组装，再比较完整响应，超限时从尾部裁剪名称 / 方法摘要或停止添加描述符 / 绑定。预算裁剪置 `truncatedReasons` 含 `responseBudget` 且 `meta.truncatedReason="responseBudget"`（优先于 `resultLimit`）；仅由调用方分页上限产生剩余时置 `resultLimit`。若空页骨架本身或首条描述符/绑定在裁剪后仍无法容纳，返回 `RESULT_TOO_LARGE`（`details.reason="responseBudget"`、`stage`、`maxResponseBytes`）。`meta.redacted=true`（不含正文）。

##### `decode_session_protobuf`

- 权限：`readSessions` + `readBodies`（临时授权）；`redactionMode="raw"` 另需 `readRawBodies`（临时授权）。headless 直接 `FEATURE_NOT_AVAILABLE`。要求 `capabilities.protobufDescriptors=true`，否则 `SCHEMA_INCOMPATIBLE`。
- 入参（`deny_unknown_fields`）：`{ sessionId: string, part: "request"|"response", descriptorSetId?: string, messageType?: string, redactionMode?: "metadata"|"redacted-text"|"raw" }`（默认 `redacted-text`；`base64` 返回 `INVALID_COMBINATION`）。`sessionId` 支持精确或 ≥8 字符唯一前缀（`SESSION_NOT_FOUND` / `SESSION_ID_AMBIGUOUS`）。
- 处理：`redactionMode` 校验 → `readSessions` → 能力检查 → 会话 ID 解析 → `readBodies` / `raw` 时 `readRawBodies` 授权 → 确认配置（`confirm_body_read_config`）→ 读记录与绑定 → 未完成 `SESSION_NOT_COMPLETED` → 确认 / 候选 → 有界读正文 → 共享解码 → 预算检查。
- 已确认结果 `data`：`ProtobufDecodeResult` 全部字段（`resolution="confirmed"`、`selection`、`frames[]`、`status`、`bodyAvailability`、`bodyAvailabilityReason?`、`bodyCoverage`、`termination`、`partial`、`framing?`、`redactions?`、`omittedFields?`），另加 `sessionId`、`part`、`redactionMode`、`bindingVersion`、`truncatedReasons`（覆盖原因的有序数组）与 `truncated`（等于 `partial`）。`meta.truncated=partial`、`meta.redacted=(redactionMode !== "raw")`、`meta.truncatedReason` 为 `bodyCoverage.reasons` 中首个原因（按 `captureTruncated`、`decodeLimit`、`outputTruncated`、`httpLayerUnresolved`、`decodeErrorFrames`、`unknownFields`、`bodyUnavailable` 顺序）。
- 未确认 / 绑定不一致 / 未绑定：`data = { sessionId, part, redactionMode, resolution: "unconfirmedType", selection?, candidates[], frames: [], truncated: false, message }`；`candidates[]` 最多 10 项，每项只含 `descriptorSetId`、`sha256`、`messageType`、可选 `service` / `method`、`source`，**不含解码值**，且 `frames` 为空；`meta.truncated=false`。MCP 不提供候选预览字段；候选类型必须由用户在桌面端 Inspector 确认后重试。**裸 Protobuf（`application/x-protobuf` 等）不会从请求路径自动产生候选**：未显式传参时 `candidates: []`；只有显式传入 `descriptorSetId` / `messageType` 时才会得到不含解码值的候选摘要，仍为 `unconfirmedType`，不返回字段；确认仍只能来自会话级绑定。
- 错误：`SESSION_NOT_COMPLETED`、`SESSION_NOT_FOUND`、`SESSION_ID_AMBIGUOUS`、`SCHEMA_INCOMPATIBLE`、`PROTOBUF_TYPE_UNCONFIRMED`（旧工具）、`PROTOBUF_TYPE_AMBIGUOUS`（旧工具/比较）、`PROTOBUF_DESCRIPTOR_INVALID`、`PROTOBUF_DECODE_LIMIT`、`BODY_TOO_LARGE`、`RESULT_TOO_LARGE`、`FEATURE_NOT_AVAILABLE`、`INVALID_COMBINATION` 等，经 `ToolError.details` 携带 `part`、`offset`、`limitBytes` 等上下文。

##### 旧工具的 `decode: "protobuf"` 扩展

四个既有工具新增可选 `decode: "protobuf"`（JSON Schema enum，仅该值；省略时行为与原契约完全一致）；`decode: "protobuf"` 与 `redactionMode` 相关限制如下：

| 工具 | 契约 |
|---|---|
| `get_session_body` | 仅消费已确认绑定，未确认返回 `PROTOBUF_TYPE_UNCONFIRMED`（`details.part`、`candidates[]`、`requestedDescriptorSetId` / `requestedMessageType`，不返回字段）。`part` 为 `request` 或 `response` 时返回该侧对象：解码结果字段（不含 `frames` 顶层后重新放入），加 `sessionId`、`part`、`redactionMode`、`contentType`、`contentEncoding`、`truncatedReasons`、`truncated`（=`partial`）、`frameCount`；`redacted-text` / `raw` 时 `encoding="json"`、`isUtf8=true`、`decodedFormat="protobuf"`、`text` 为规范化解码 JSON 字符串（默认）或 `jsonPaths[]` / `matches[]`（提供 `jsonPaths` / `findKeys` 时，`text=null`）；`frames[]` 始终是固定占位结构（数组下标 = 协议帧 `index`，trailer / 失败帧 `decoded:null`）。`metadata` 时 `encoding="metadata"`、`isUtf8=null`、`text=null`、`frames[]` 仅含元数据。`part=both` 返回 `{ sessionId, part:"both", redactionMode, request: <单侧对象>, response: <单侧对象>, partial, truncatedReasons }`；两侧都须已有已确认绑定（可分别绑定不同描述符集 / 消息类型），任一侧未确认则整次调用返回 `PROTOBUF_TYPE_UNCONFIRMED`，不使用字段值。`jsonPaths` 在 `{"frames":[...]}` 上运行；`findKeys` 仅 `redacted-text` 且不能与 `jsonPaths` 混用；`metadata` 不能与 `jsonPaths` 混用。`textQuery`、表单参数提取、`offset` / `maxBytes` / `contextBytes` 返回 `INVALID_ARGUMENT`；`base64` 返回 `INVALID_COMBINATION`。 |
| `get_session_fields` | 单侧 `part`；`redactionMode` 仅支持 `redacted-text`（默认）或 `raw`（需 `readRawBodies`）：`metadata` 返回 `INVALID_ARGUMENT`；`base64` 在 `decode=protobuf` 下返回 `INVALID_COMBINATION`（不带 `decode` 的非 Protobuf 调用保持原有 `INVALID_ARGUMENT`）。对每个 `sessionIds` 逐项懒解码（并发 1，共享 32 MiB 批次预算），从规范化解码结构抽取 `jsonPaths`。每项：`requestedSessionId`、`sessionId?`、`part`、`values[]`（每项含 `path`、`found`、`value`、`valueType`、`truncated` 等，与既有 `jsonPaths` 项语义一致）、`resolution:"confirmed"`、`selection`、`bodyAvailability`、`bodyAvailabilityReason?`、`bodyCoverage`、`termination`、`partial`、`truncatedReasons`、`omittedFields?`、`bindingVersion?`；单项错误为 `{ requestedSessionId, sessionId?, error: { code, message, details? } }`（`SESSION_NOT_COMPLETED` / `PROTOBUF_TYPE_UNCONFIRMED` / `SESSION_NOT_FOUND` / `SESSION_ID_AMBIGUOUS` / `BODY_TOO_LARGE`（`batchDecodeBudget`）等）。批次响应受 `maxResponseBytes` 约束：剩余预算不足时返回 `data.hasMore=true`、`data.nextSessionIndex`、`meta.truncated=true`、`truncatedReason="responseBudget"`；部分结果同时使 `meta.truncatedReason="partial"`。 |
| `search_session_fields` | 单侧 `part`；只搜索已确认绑定会话的投影解码结构（`redacted-text` 默认或 `raw` 需 `readRawBodies`）；未确认会话跳过并计入 `scan.skipped.unconfirmedType`，解码失败计入 `protobufFailed`。`items[].protobuf` 携带 `resolution`、`selection`、`bodyAvailability`、`bodyAvailabilityReason?`、`bodyCoverage`、`termination`、`partial`、`truncatedReasons`、`omittedFields`、`bindingVersion?`。游标绑定“描述符集 + 绑定快照摘要”（`protobuf_state_digest`）；翻页期间导入 / 删除描述符或改变绑定返回 `CURSOR_STALE`，需重新搜索。`redactionMode` 仅支持 `redacted-text`（默认）或 `raw`：`base64` 返回 `INVALID_COMBINATION`，`metadata` 返回 `INVALID_ARGUMENT`；未带 `decode` 时传非默认 `redactionMode` 也返回 `INVALID_ARGUMENT`（保持旧行为）。 |
| `compare_sessions` | 需要 `includeBody=true`（否则 `INVALID_ARGUMENT`）；使用单个 `bodyPart`。两侧必须均已提交完成（否则 `SESSION_NOT_COMPLETED`，附 `sessionId`）且各自存在已确认绑定（否则 `PROTOBUF_TYPE_UNCONFIRMED`）。`redactionMode` 只接受 `redacted-text`（默认）或 `raw`：`base64` → `INVALID_COMBINATION`；`metadata` → `INVALID_ARGUMENT`；`diffMode="text"` → `INVALID_ARGUMENT`。结果在既有比较结构上增加：`partial`、`comparison { mode, visibleFieldsEqual, rawCompleteComparison, coverageComplete, partial, omittedFields[], schemaComparison, uncomparedFrameIndexes[], uncomparedFrames{left,right}, visibleFieldsNote }`、`schemaComparison`、`protobuf { left, right }`（每侧 `selection`、`bindingVersion`、`bodyAvailability`、`bodyAvailabilityReason?`、`bodyCoverage`、`termination`、`partial`）；`bodyDiff` 带 `protobuf:true`、`truncated`、`truncatedReasons`、`differences`。`visibleFieldsEqual` 仅在默认投影下可见字段无差异且未触发结果上限时为真，不得表述为原始值或业务含义相等；schema 不同必须显式呈现；任一侧覆盖不完整（含 `outputTruncated`、`resultLimit`）时 `partial=true` 并列出原因与未比较帧。只有 `raw` 且两侧覆盖完整时 `rawCompleteComparison=true`，仍单独报告 schema 差异。 |

补充：`get_session_body` / `get_session_fields` 的 `decode=protobuf` 均把失败帧与 trailer 保留在 `frames[]` 占位；`bodyUnavailable`、`unknownFields` 或 `bodyCoverage.complete=false` 的项 `partial=true` / `truncated=true`，不得被解释为字段不存在或完整相等。`metadata` 投影与 `raw` 模式仍遵守 `aiproxy-protobuf` 的同一预算与覆盖语义。

控制工具：

| 工具 | 所需权限 | 行为 |
|---|---|---|
| `get_app_status` | Agent Access 已启用 | 返回应用/控制通道、抓包、证书、工作区、系统代理状态与建议下一步；不返回 Agent 自身权限，也不自动启动应用 |
| `diagnose_ai_proxy_issue` | Agent Access 已启用；抓包失败证据额外需要 `readSessions` | 只读诊断 AIProxy 设置、抓包、证书、系统代理、控制通道与 Agent Access 故障；返回状态、受限脱敏日志摘要、元数据审计错误及按序解决方案；最近失败会话的 host / 失败消息在 `readSessions` 关闭时置空并说明原因；桌面端必须运行，不读取任意文件 |
| `configure_workspace` | `controlCapture` | 修改端口、SSL、HTTP2、SSL blind hosts、SSL proxying；默认保存后立即应用，运行中且为当前工作区时自动重启代理 |
| `start_capture` | `controlCapture` | 使用工作区已保存配置启动抓包；SSL 未信任时仍可启动，但返回明确 warning |
| `stop_capture` | `controlCapture` | 停止代理并恢复 AIProxy 接管前的系统代理；该收尾动作不额外要求 `controlSystemProxy`。恢复失败时返回 `systemProxyRestoreFailed=true` 与 `warnings`，不会把失败伪装成完整成功 |
| `set_system_proxy` | `controlSystemProxy` | 启停系统代理；启用前要求代理已运行 |
| `get_throttle_status` | `manageThrottling` | 读取工作区可用的弱网预设、已保存配置、当前全局预设和仍生效的 Agent 接口规则 |
| `set_throttle_profile` | `manageThrottling` | 启用、切换或关闭工作区全局弱网预设；选择立即生效并持久化，Agent 接口规则不受影响 |
| `set_throttle_endpoint` | `manageThrottling` | 为工作区内的精确 HTTP(S) 接口创建、更新或关闭临时弱网规则；按原始请求匹配，默认 900 秒后失效，最多同时 20 条 |
| `generate_certificate` | `manageCertificates` | 生成或强制轮换根证书；运行中按现有逻辑重启代理 |
| `open_certificate_installer` | `manageCertificates` | 打开平台证书安装入口，返回 `userActionRequired`、证书路径和步骤 |
| `remove_certificate_trust` | `manageCertificates` | 撤销信任、删除证书、关闭 SSL、交还系统代理并重启为 HTTP-only |
| `clear_sessions` | `deleteSessions` | 删除全部 Session 与 Body，返回删除数量 |
| `delete_sessions` | `deleteSessions` | 按 session ID 批量删除，单次最多 200 个，返回 `deletedCount` 与 `missingSessionIds` |
| `replay_session` | `sendRequests` | 从已持久化 HTTP 会话构造真实请求，直连原始上游 host 发送并把结果持久化为新会话；返回 `newSessionId`、`statusCode`、`durationMs`、可选 `failure`。不经过 AIProxy 监听端口，不执行任何用户或 Agent 规则 |
| `send_request` | `composeRequests` | 把 Agent 构造的 method / url / headers / body 发送到本地 AIProxy 监听端口，经完整规则管线后返回关联的新会话；HTTPS 需要 SSL 拦截与根证书，单次仅允许一个请求且每分钟最多 20 次。返回 `requestId`、`newSessionId`、`captured`、`statusCode`、`durationMs`、`finalUrl`、`proxyPort`、可选 `failure` 与 `limitations` |
| `create_agent_rule` | `manageRules` | 创建一条内存临时 Agent 规则；白名单动作、精确 host、匹配方式默认 `wildcard` 或显式 `exact`、TTL 默认 600 秒/最大 3600 秒、最多 20 条；返回 `ruleId`、动作、创建/过期时间 |
| `list_agent_rules` | `manageRules` | 只列 Agent 注册表中的临时规则及到期时间，不返回用户规则 |
| `remove_agent_rules` | `manageRules` | 按 1-20 个 `ruleId` 删除临时 Agent 规则，返回 `removedCount` 与 `missingRuleIds`；未知 ID 不算错误，不影响用户规则 |

#### 代理内发送请求（send_request）

`send_request` 是 additive 控制操作 `sendRequest`，需要独立的 `composeRequests` 权限（默认关闭，`sendRequests` 不推导它）。它与 `replay_session` 走完全不同的路径：请求由桌面端作为 HTTP 客户端发往 `127.0.0.1:<proxyPort>`，经过代理的完整规则管线后被正常持久化，因此可作为“规则/弱网/断点是否生效”的在线证据。

| 入参 | 约定 |
| --- | --- |
| `method` | 必填。大小写不敏感的 HTTP token，服务端规范化为大写；`CONNECT` 拒绝。 |
| `url` | 必填。绝对 `http://` 或 `https://` URL，最多 8192 字节；拒绝内嵌用户名/密码、fragment、链路本地/云元数据地址（`169.254.0.0/16`、`fe80::/10`），以及解析后指向 AIProxy 自身监听端口的地址（防止递归）。 |
| `headers` | 可选，最多 100 项。拒绝 `Host`、`Content-Length`、`Transfer-Encoding`、`Connection`、`Proxy-*`、`Keep-Alive`、`TE`、`Trailer`、`Upgrade`、HTTP/2 伪头与 `x-aiproxy-*` 内部头。 |
| `body` | 可选 UTF-8 请求体，最多 1 MiB；二进制上传暂不支持。 |

执行前置条件：代理必须运行；HTTPS 还要求 SSL 拦截已开启且根证书存在。代理未运行返回 `PROXY_NOT_RUNNING`，HTTPS 不可拦截返回 `SSL_INTERCEPTION_DISABLED`，证书缺失返回 `CERTIFICATE_UNAVAILABLE`。同一时刻只允许一个 `send_request`，每分钟最多 20 次，超限返回 `RATE_LIMITED`；请求不再跟随重定向，3xx 原样返回。

目标检查发生在规则执行之前：DNS 覆盖或 Map Remote 仍可能改变实际目的地，因此它只能阻止直接的字面量/解析别名，不能替代用户规则审查。客户端等待上限为 45 秒，但代理的上游超时（120 秒）和断点等待（300 秒）可能更长。客户端超时返回 `SEND_REQUEST_OUTCOME_UNKNOWN` 且 `retryable=false`：请求可能仍在代理中执行，非幂等请求不得直接重试，应先检查最近的会话。只有匹配到**已结束**的捕获会话（`statusCode > 0` 或带 `failure`）时才返回 `captured=true`；只有 `statusCode=0` 的 pending 会话不会被当作结果。

```ts
type SendRequestData = {
  requestId: string;          // 关联头 x-aiproxy-agent-request 的值
  newSessionId?: string;      // 捕获到会话时返回
  captured: boolean;
  statusCode: number;         // 无捕获时取 HTTP 客户端结果
  durationMs: number;
  finalUrl: string;
  proxyPort: number;
  failure?: SessionFailure;   // 代理捕获到上游/代理失败时
  limitations: string[];
};
```

请求携带 `x-aiproxy-agent-request: <requestId>`；代理在转发上游前剥离该头，桌面端用它在客户端缓存中精确匹配刚完成的会话。若在等待窗口内没有匹配会话，`captured=false`，`newSessionId` 省略，并在 `limitations` 说明原因。响应体不会被工具返回，Agent 应使用 `get_session` 的 `sessionId` 读取脱敏后的 headers、body、timing 与 `ruleTraces`。

自动化工具：

| 工具 | 所需权限 | 行为与首版边界 |
|---|---|---|
| `list_automation_resources` | `manageAutomation` | 分页列出当前安装实例可见的 Rewrite / Map 资源摘要，含 `scope`、`owner`、`lifecycle`、`expiresAt`、`changeId`、`version`；首版只返回 `rewrite` 与 `map`，`limit` 默认 50、最大 100 |
| `get_automation_resource` | `manageAutomation` | 按 `kind` + `id` 返回完整资源与当前版本；首版只支持 `rewrite` / `map`，不返回 Script 源码 |
| `validate_automation_plan` | `manageAutomation`；如涉及用户资源还需 `manageUserAutomation` | 唯一接受完整计划的工具。只校验不写库、不改规则、不发布运行时；返回 `canApply`、`warnings`、资源所有权与冲突摘要。`canApply=true` 时额外返回 10 分钟有效的 `planId` 与 `expiresAt`，sidecar 内存最多保留 32 个句柄 / 16 MiB，进程退出即释放。若同一 `idempotencyKey` 与计划已有 `active` change（例如响应丢失后重试），返回 `alreadyApplied=true` 与原 `changeId`，不发放新句柄；已撤销返回 `CHANGE_NOT_APPLICABLE`。首版只接受 Rewrite、Map Local 与常驻资源删除 |
| `apply_automation_plan` | `manageAutomation`；更新 / 删除用户资源还需 `manageUserAutomation` | 输入 Schema 只有必填 `planId`，拒绝额外属性。sidecar 取回校验快照中的完整计划、`planHash`、`scopeHash` 与原 `idempotencyKey` 并交给桌面端；句柄绑定 sidecar 实例、客户端名称/版本，无效、过期、被淘汰、重启或跨客户端统一返回 `PLAN_HANDLE_EXPIRED`。首次写入遇到作用域变化返回 `SCOPE_CONFLICT`；只有 change set 进入 `active` 才返回成功。同一工作区、同键、同计划的并发或重试只产生一个 change；同键不同计划返回 `IDEMPOTENCY_CONFLICT`；已撤销的 change 返回 `CHANGE_NOT_APPLICABLE` |
| `create_session_patch` | `readSessions`、`readBodies`、`manageAutomation` | 从抓包解析 1-30 个已有响应标量或数组，`preview` 返回匹配范围、逐项规范路径与 HTTP/2 预检，`create` 发布一条原子临时规则；单项改写就是长度为 1 的 `jsonOps`。任一项非法时整次创建失败，后续真实响应缺少任一目标或类型不适用时跳过整组并保留原响应 |
| `extend_session_patch` | `manageAutomation` | 从规则原到期时间续期，或通过 HTTP/2 预检后重新激活已过期的 Patch；沿用同一 TTL 上限、幂等去重与激活时间语义 |
| `wait_for_session_patch` | `readSessions`、`readBodies`、`manageAutomation` | 等待匹配的真实客户端完成会话，按 change 保存的逐项预期核对规则追踪与响应值，并持久化外部验证记录；始终返回 `assertions[]` |
| `verify_automation_change` | `manageAutomation`；`mode=proxy` 还需 `manageProxiedVerification` | 对 `active` change 执行 `offline` / `proxy` / `external` 验证。返回 `evidenceLevel`、`runtimeGeneration`、断言结果、证据会话、规则 trace 引用、冲突诊断和 `limitations`；目标版本或 generation 已变化时不得复用旧证据 |
| `get_automation_change` | `manageAutomation`；历史正文实测值还需 `readSessions` 和 `readBodies`。可选 `includeBodyValues:true` 显式请求正文授权 | 返回 change set、资源 before/after 快照、实验状态、清理状态、验证记录、`runtimeGeneration` 与 `rollbackScopeHash`；回滚必须原样传回该哈希 |
| `rollback_automation_change` | `manageAutomation`；涉及用户资源还需 `manageUserAutomation` | 只回滚常驻（`persistent`）且处于 `active` 的 change；按 change items 的资源版本与依赖检查，目标或依赖已变化返回 `ROLLBACK_CONFLICT`。无关资源的其他变化不应阻断回滚；临时资源通过 TTL / clear 处理 |
| `clear_agent_automation` | `manageAutomation` | 只清理当前安装实例中 Agent 自有资源，`lifecycle=ephemeral\|persistent\|all`；首版仅支持 `workspace` scope。按所有权删除资源并终止其完整 change 历史，不恢复更早的 Agent 版本；不会删除或恢复用户资源，也不是特定 change 回滚的替代品 |

#### 从抓包创建 JSON 响应 Patch

单字段改写就是只含一个 `jsonOps` 元素的 Patch；不再有独立的单字段创建工具。

```ts
type CreateSessionPatchRequest = {
  mode?: "preview" | "create";      // 默认 preview
  sessionId: string;
  responsePatch: {
    jsonOps: Array<{
      op: "set";                    // 首版只支持 set，1-30 项
      target: { key: string } | { jsonPath: string };
      value: unknown;               // JSON 标量、显式 null，或用于清空数组的 []
    }>;
  };
  matchQueryKeys?: string[];
  ttlSeconds?: number;              // 60-3600，默认 600
  idempotencyKey?: string;          // create 必填，16-128 字节
};
```

工具读取最多 8 MiB 的完整响应 JSON。创建的规则匹配当前工作区、协议、主机、有效端口、路径、方法及选定的查询参数。默认选取唯一的 `_method`，没有查询参数时按路径匹配。含查询参数但无法推导路由时返回 `QUERY_MATCH_REQUIRED`，可用 `matchQueryKeys` 选择参数，或显式传 `[]` 确认忽略查询参数。敏感查询参数不能参与匹配，所选参数在请求中必须各出现一次。

- 目标必须指向响应中已有且可见的标量或数组；标量只能替换为 JSON 标量，数组只能用 `[]` 清空。重复规范路径、父子重叠路径、敏感目标，以及命中脱敏规则的原值或替换值均拒绝创建。完整基线响应须在 8 MiB 内。
- `preview` 返回 `status=ready`、推导出的 `match`、每项规范 `jsonPath`、`existingType`、脱敏 `original` / `value` 摘要和 `preflight`；字段名有歧义返回 `needs_input` / `JSON_FIELD_AMBIGUOUS` 及候选路径。预览不产生规则或运行时变更。
- `data.status=blocked` 返回可操作的 `preflight`。当当前监听实例的匹配会话使用 HTTP/2 且引擎会跳过响应体改写时，给出 `HTTP2_BODY_REWRITE_UNSUPPORTED`、`savedHttp2Enabled`、`runtimeHttp2Enabled`、`observedProtocol` 和 `evidenceSessionId`。已启用 HTTP/2 且暂无匹配 HTTP/2 证据时，返回 `HTTP2_MAY_SKIP_BODY_REWRITE` 警告。控制通道不可达时独立报告 `appRunning` 和 `controlAvailable`。
- `create` 发布一条当前工作区的 Agent 自有临时规则，返回 `active`、`changeId`、`ruleId`、`activatedAt`、`expiresAt`、`runtimeGeneration` 和 `fieldCount`。同键同参数重试返回原结果，同键不同参数返回 `IDEMPOTENCY_CONFLICT`；任一项非法时整次创建失败。
- 运行时按整组处理：后续真实响应缺少任一目标，或其值类别（标量/数组）与创建时不一致时，规则跳过整组并保留原响应，trace 记录具体原因。
- 桌面端保持运行时，新的 MCP 连接可以用原 `changeId` 再次调用 `wait_for_session_patch`。可将上次结果的 `watermark` 作为 `afterWatermark` 续查，省略时从当前激活周期查起。会话体的临时读取授权绑定此变更，重连后按当前权限重新授权。超时和过期返回 `assertions:[]`；已取得证据时按操作顺序返回断言。
- 创建审批固定源会话、规范字段操作、TTL、工作区、方法和完整匹配 URL（含选定 Query）。桌面取得写锁后发现工作区或范围变化，返回 `SCOPE_CONFLICT`，新增规则与 change 均为零。一次性正文批准覆盖本次发现与创建，扣减一次。
- 验证跳过 Compose 直发、Agent 重放和内部验证请求。读取候选与保存证据时复核会话、正文和自动化权限，撤回后终止等待。即时响应与同一 `verificationId` 的历史记录都使用等待开始时从目标 change 读取的 Patch 发布版本。
- 默认历史查询保留验证 ID、会话 ID 和断言结论；缺少当前会话或正文授权时省略正文断言的 `actual` 并替换可能含实测值的消息。显式请求 `includeBodyValues:true` 时按当前权限批准或拒绝整次调用。
- 等待验证使用 `wait_for_session_patch`。`verified` 要求同一会话的目标规则 trace 成功且每项值与 JSON 类型均匹配；有会话证据时逐项返回 `assertions[]`（单项改写长度为 1），每项含 `path`、脱敏 `expected` / `actual`、`valueAvailable`、`passed`。只有 `valueAvailable=true` 时 `actual=null` 才代表实测 JSON `null`。

#### 续期与等待验证

```ts
type ExtendSessionPatchRequest = {
  ruleId: string;
  additionalSeconds: number;  // 60–3600
  idempotencyKey: string;     // 16–128 字节，同一规则内复用
};

type WaitForSessionPatchRequest = {
  changeId: string;
  afterWatermark?: string;    // 完成水位 w2，默认考虑本次激活后的抓包
  timeoutMs?: number;         // 1000–30000，默认 15000
};
```

- 续期仅处理由 `create_session_patch` 创建的 Agent 临时规则，使用该规则所属的当前工作区。有效规则从原到期时间向后延长，保留规则 ID、change ID 和激活时间。到期或应用重启清理过的规则先执行 HTTP/2 预检，通过后保留两个 ID，并从新的 `activatedAt` 计时。
- 返回 `ruleId`、`changeId`、`previousExpiresAt`、`expiresAt`、`activatedAt`、`reactivated` 和 `idempotent`。同一规则上同键同参数重试返回原续期结果。同键不同参数返回 `IDEMPOTENCY_CONFLICT`。剩余有效期超过一小时返回 `TTL_LIMIT_EXCEEDED`。预检拦截时返回 `blocked` 和原因。
- 验证只读取本次激活之后的匹配抓包。指定游标时还要求会话完成序号在其之后。Agent 直连重放与带有 AIProxy 内部验证标记的受控请求会被排除。有效规则在等待期间续期，当前等待会采用新的到期时间。
- `verified` 要求目标改写追踪为成功，且所有响应字段的 JSON 值和类型均匹配。追踪跳过返回 `skipped`，其他证据不符返回 `mismatch`，规则追踪成功但响应体不可读返回 `insufficient_evidence`。三者返回 `sessionId`、`responseStatus`、`evidenceLevel=external`、`verificationId`、`ruleTrace`、`assertions[]` 和会话水位。未捕获可用响应字段时，`valueAvailable=false`。
- 等待超时返回 `timed_out`。规则到期、被清理或重新激活时，针对旧激活的等待返回 `expired`。超时与失效均不写验证记录，返回本次等待的起始完成水位。

自动化计划请求形态：

```ts
type AutomationPlan = {
  scope: "workspace" | "global";       // 首版只支持 workspace
  workspaceId?: string;                // workspace scope 必填
  lifecycle: "persistent" | "ephemeral";
  ttlSeconds?: number;                 // ephemeral 60-3600，默认 600
  idempotencyKey: string;              // 16-128 字节，安装实例作用域
  upserts: {
    rewrite?: Array<{ id?: string; expectedVersion?: string; ref?: string; resource: AutomationRewriteResource }>;
    map?: Array<{ id?: string; expectedVersion?: string; ref?: string; resource: AutomationMapResource }>;
    dns?: unknown[];                   // 首版 FEATURE_NOT_AVAILABLE
    script?: unknown[];                // 首版 FEATURE_NOT_AVAILABLE
    throttleProfile?: unknown[];       // 首版 FEATURE_NOT_AVAILABLE
    throttleRule?: unknown[];          // 首版 FEATURE_NOT_AVAILABLE
    breakpoint?: unknown[];            // 首版 FEATURE_NOT_AVAILABLE
  };
  deletes?: Array<{ kind: AutomationKind; id: string; expectedVersion: string }>;
  activation?: unknown;                // 首版 FEATURE_NOT_AVAILABLE
  assets?: Array<{ ref: string; fileName: string; contentBase64: string; contentType?: string }>;
};
```

计划提交：

```ts
type ValidateAutomationPlanRequest = { plan: AutomationPlan };
type ApplyAutomationPlanRequest = { planId: string }; // 只有这一个字段
```

`apply_automation_plan` 拒绝 `plan`、`expectedPlanHash`、`expectedScopeHash` 等额外属性；带旧参数的调用在进入控制通道前返回 `INVALID_ARGUMENT`，写入数为零。句柄失效后，客户端把原计划和原 `idempotencyKey` 再次交给 `validate_automation_plan`：同计划已生效返回 `alreadyApplied=true` 与原 `changeId`；已撤销返回 `CHANGE_NOT_APPLICABLE`；尚未提交才获得新句柄。历史 change 与验证记录不受升级影响，`get_automation_change` 仍可读取。

自动化计划与资源规则：

- 单次计划包含 1-100 个 upsert / delete，序列化后不超过 3 MiB；每个资源类型也最多 100 项。更新必须同时提供 `id` 与 `expectedVersion`。
- 同一计划中，同一 `(kind, id)` 不能出现两次更新、两次删除，也不能同时出现在 upsert 与 delete 中；validate 返回 `INVALID_ARGUMENT`，不得依赖数据库“最后一项生效”的偶然行为。
- 资源 `ref` 在计划内唯一，长度 1-128 字节；managed asset 的 `fileName` 不允许路径分隔符，解码后单文件不超过 5 MiB。Map Local 必须使用用户已批准根目录下的 `approvedPath`，或引用同计划 `assets` 的 `managedAssetRef`，两者互斥；越界、失效或符号链接逃逸返回 `PATH_NOT_APPROVED`。
- `ephemeral` 首版只能新建资源，不能 update、delete 或激活既有 Profile；TTL 到期、主动 clear 或应用重启都会撤销该实验，不能把“临时”当成修改用户资源的通用事务。
- 常驻（`persistent`）计划不能更新仍归属于临时 change 的资源；此时返回 `INVALID_ARGUMENT`，调用方应等待 TTL、先清理临时资源，或创建新的常驻资源。禁止跨生命周期原地转换，避免运行时的临时快照覆盖新内容。
- Rewrite 的 Redirect `targetUrl` 必须使用 `http` / `https`，且 host 必须与规则 `urlPattern` 锁定的精确 host 一致。跨 host Redirect 首版返回 `FEATURE_NOT_AVAILABLE`；`manageCrossHostMappings` 只预留给后续 Map Remote，不能绕过此限制。
- 自动化计划仍只接受 Rewrite 与 Map Local。`global` scope、Map Remote 写入、DNS、Script、Throttle Profile / Rule、Breakpoint 与 Throttle activation 返回 `FEATURE_NOT_AVAILABLE`。弱网启停、预设切换和临时定向规则通过独立的 MCP 弱网工具执行。
- 用户拥有的资源只能在其 `manageUserAutomation` 已开启时更新、删除或回滚；升级、旧 `manageRules` 或新建 Agent 资源都不产生该授权。

验证证据：

- `offline`：用与代理链路相同的规则匹配与变换实现处理基线请求/内联请求，不发网络请求；只能证明“会匹配并如何变换”，不能证明代理运行时、真实应用或客户端渲染。
- `proxy`：通过当前 AIProxy 监听端口向精确 origin 白名单中的地址发送受控请求，只允许 `GET` / `HEAD` / `OPTIONS`，单批最多 20 个、每分钟最多 20 个请求；响应体上限 256 KiB。发送前会用同一套离线规则管线预检最终 URL 与 Redirect trace；发现跨 host 变换时拒绝验证。实际请求后还会检查捕获到的 Rewrite / Map trace，异常时把请求标记为 `rule_failed` 并写入 `limitations`，不得把它当作通过证据。需要代理正在运行；HTTPS 需要 SSL interception 与受信任根证书，否则返回 `PROXY_VERIFICATION_UNAVAILABLE`。目标不在 `proxiedVerificationOrigins` 中返回 `ORIGIN_NOT_ALLOWED`。
- `external`：读取真实客户端在 change 激活后产生的已持久化会话并检查规则 trace 与断言；`agentReplay` 会话被明确拒绝并返回 `INSUFFICIENT_EVIDENCE`。真实客户端证据也不能证明页面视觉渲染。
- `proxy` 按每次请求的唯一内部标记查找发送后提交的终态会话。该标记不转发到上游，5 秒内未找到匹配记录时返回 `insufficient_evidence`。`external` 拒绝尚未完成的会话。两者都按会话和工作区读取持久化的 Rewrite 与 Map 执行记录。命中的目标规则失败或跳过时，HTTP 断言即使成立也不能让验证通过。
- 三种模式均按原始大小写查找 `queryParam`，Header 名忽略大小写。JSON 字段的 `notExists` 仅在完整正文可读、JSON 解析成功且字段确实不存在时成立。值为 `null` 的字段仍然存在。无法读取或解析时断言不通过，缺少证据的请求标记为 `insufficient_evidence`。不合法的字段路径返回 `INVALID_ARGUMENT`。
- 每个断言使用 `subject`（`status`、`requestHeader`、`responseHeader`、`responseBody`、`queryParam`、`ruleTrace`、`durationMs`）、可选 `path`、`operator`（`equals`、`contains`、`exists`、`notExists`、`gte`、`lte`）与可选 `expected`；单次验证 1-100 条断言、`offline` / `proxy` 模式 1-20 个请求。
- 每条断言结果必须返回原始 `subject` 与 `path`，用于说明 `actual` 来自哪个 Header、Query、JSON 字段或 trace。自动化输出按资源结构脱敏：同时识别 `{name,value}`、`{headerName,value}`、`{paramName,value}`，并按 JSON 属性名处理敏感字段；断言先根据 `subject/path` 判断敏感来源，再脱敏 `actual`、`expected` 与消息，避免抽取成裸字符串后丢失字段上下文。
- 验证开始前要求 change 仍为 `active` 且目标资源版本等于 `versionAfter`。目标已被后续修改时返回 `RESOURCE_VERSION_MISMATCH`；过期返回 `expired`，不得把旧结果套用到新资源。返回的 `runtimeGeneration` 用于说明证据对应的运行时版本。

重放与临时规则边界：

- 重放的 session 必须包含完整 HTTP 请求；CONNECT / 状态码 0 的连接失败会话不可重放。请求 Body 在捕获时已截断时必须提供完整 `body` 覆盖，否则返回 `INVALID_ARGUMENT`，不会静默发送不完整内容。
- `setHeaders` 不能设置 Host、HTTP/2 pseudo-header 或 CR/LF；URL 由原始 host 与 `setQueryParams` 组成，最终 host 必须与原会话一致。`jsonSet` 使用规则引擎同一路径语法，要求覆盖后 Body 是合法 JSON。单次 Body 覆盖上限 1 MiB，Header/Query 覆盖列表各最多 100 项。
- 重放串行执行，同一时刻只允许一个请求，窗口内最多 10 次；超限返回 `RATE_LIMITED`（`retryable=true`）。重放失败不创建新会话，返回 `REPLAY_FAILED` 与原始 session/host 详情。
- Agent 规则动作白名单：`setRequestHeader`、`removeRequestHeader`、`setQueryParam`、`removeQueryParam`、`setResponseHeader`、`removeResponseHeader`、`replaceResponseBody`、`setResponseJsonFields`、`mapRemote`、`mockResponseBody`。`matchType` 默认 `wildcard`，也可显式使用 `exact`；不允许 `contains`、regex、wildcard host 或跨 host `mapRemote`。匹配时除 URL pattern 外还会再次比较请求 host 与规则锁定的 host。Mock Body 最大 256 KiB，写入 `<data-dir>/agent-rules/<ruleId>.body`（Unix `0600`）。
- Agent 规则只存在于桌面进程内存与规则管理器快照中，不写入用户规则表；应用重启即消失。规则页显示 `source="agent"` 与 `expiresAt`，且禁止编辑、启停、选择、拖拽与批量更新；删除和复制仍可用，复制后生成普通持久化规则。规则页提供“清除全部 Agent 规则”入口。
- 桌面端每 15 秒清理过期规则并删除对应 mock 文件；直接删除主规则、过期或一键清理都会同步移除辅助 Content-Type 规则和 Body 文件。

状态响应边界：

- `get_app_status.data.workspaces[]` 仅返回 Agent 决策所需的工作区状态：`workspaceId`、`name`、`proxyPort`、`sslEnabled`、`http2Enabled`、`systemProxyEnabled`、`verifyUpstreamTls`、`tlsVerifyHosts`、`sslBlindHosts`、`sslProxying`、`upstreamProxyConfigured`、`upstreamProxyEnabled`、`runtimeStatus`。上游代理的用户名、密码、完整 URL 和其他凭据永不返回。
- `configure_workspace.data.workspace` 使用同一套状态投影，不包含上游代理凭据；Agent 只能确认上游代理是否配置和是否启用。本版也不允许通过控制工具读取或修改上游代理配置。
- `get_app_status` 在控制通道不可用或状态探测超时时仍可返回只读降级状态，但 `controlAvailable=false`；不会自动启动应用。降级 payload 的 `controlError` 为 `{ code, message, retryable } | null`，协议版本不一致、描述文件损坏、探测超时等具体原因不会被吞掉。
- `configure_workspace` 对空 `workspaceId`、空条目、超过 500 条的 SSL 列表、超过 1024 字节的 pattern 等参数返回 `INVALID_ARGUMENT`，不会静默截断或丢弃。

控制调用规则：

- sidecar 仅在描述文件缺失或连接阶段失败且心跳表明桌面端未运行时自动拉起；若 AIProxy 已在运行但控制通道不可用（例如旧版本或控制服务启动失败），返回带升级/重启提示的 `CONTROL_UNAVAILABLE`，避免单实例插件只聚焦旧实例后无意义等待。通道已建立后若写请求超时或连接中断，不会自动重试，避免非幂等操作重复执行。读取状态不会启动应用。自动拉起参数为 `--agent-launched`，单实例插件聚焦已有窗口；`launchSource=agent` 时前端跳过旧配置自动启抓。
- 本地控制协议为 v4。`ControlRequest` 携带 `clientName`、`clientVersion`、`agentInstanceId`、`grantIds` 与 `actionFingerprint`。临时授权使用 `RequestAgentGrant` / `ConsumeAgentGrant`。桌面端与 sidecar 必须同步升级，协议不一致返回 `CONTROL_UNAVAILABLE`。
- sidecar 与桌面端都校验 Agent Access 启用、权限分组、token、参数和审计可写性；直接连接 IPC 不能绕过 sidecar 权限。sidecar 请求控制操作时，如缺少静态权限但对应能力策略为 `ask`，会先创建 pending grant 并等待桌面审批；批准后继续原调用。
- sidecar 只为缺失的静态权限申请 grant；已由静态权限覆盖的能力不附带审批。一个动作缺少多个能力时，按能力分别申请和绑定 grant；桌面端逐能力精确匹配，不能因为请求中同时存在其他能力的 grant 而使校验整体失败。
- 桌面端再次验证授权绑定：`agentInstanceId`、客户端名称与版本、能力、动作指纹、状态和剩余次数必须全部匹配。控制动作指纹由完整操作 DTO 计算，任何参数变化都会返回 `APPROVAL_FINGERPRINT_MISMATCH` 或要求重新审批。
- 写请求在等待串行锁期间会重新读取权限、授权与审计状态，因此排队期间撤销权限或授权会使该请求在执行前被拒绝。
- 授权消费采用原子预占：先扣减额度并置为 `executing`，成功后才执行动作。一次性授权不能被并发请求使用两次；可重复授权在成功或普通失败后恢复为 `approved`，额度耗尽后进入 `expired`。
- `ConsumeAgentGrant` 在消费前重新校验当前请求策略。能力从 `ask` 改为 `deny`、`readSessions` 被归一化为 `deny` 或接入被关闭后，既有授权也不能继续消费。
- 授权等待上限 30 秒，sidecar 请求超时为 40 秒；拒绝后同一授权键冷却 60 秒。pending 合并、拒绝冷却与实例绑定都只在当前桌面进程内有效。
- 写操作超时 60 秒并返回 `CONTROL_TIMEOUT`，所有 Agent 写请求串行执行；系统代理和 Session 生命周期继续使用桌面端现有锁。只读状态探测使用 5 秒短超时，避免控制通道异常拖慢 `get_app_status` / `list_workspaces`；`get_app_status` 会把探测超时降级为 `CONTROL_TIMEOUT` 状态，而不是让整个只读调用失败。超时或已发送请求后的连接中断都不自动重试，调用方应先通过 `get_app_status` 确认当前状态。
- 控制帧硬上限为请求 4 MiB、响应 1 MiB；请求上限覆盖 500+500 条、每条最长 1 KiB 的 SSL proxying 规则。超过硬上限返回 `INVALID_ARGUMENT` / `RESULT_TOO_LARGE`，不会截断后执行。
- 审计在执行前确认可写，失败返回 `AUDIT_UNAVAILABLE` 且不执行。控制动作由桌面端作为权威写入点：请求携带 MCP 客户端名称与版本，动作结束后无论成功或失败都记录工具、动作摘要、真实客户端身份、耗时和错误码，不记录凭据或 Body。因此直接连接本地 IPC 的已授权请求同样会留下动作记录；sidecar 不重复写入已由桌面端执行的控制动作，仅审计只读工具和未进入桌面控制通道的本地失败。
- 动作可能已经完成但审计写入失败、响应无法写回或授权状态无法确定时，授权标记为 `unknown`。调用方必须说明“可能已产生副作用”，先检查上游/应用状态，不能把 `unknown` 当作成功或失败，也不能自动重试非幂等动作。
- 3.2 错误码仍保留：`RATE_LIMITED`（重放并发/频率超限，`retryable=true`）、`RULE_LIMIT_EXCEEDED`（临时规则达到 20 条）、`RULE_READ_ONLY`（从规则页修改 Agent 规则）、`REPLAY_FAILED`（未形成新会话的重放失败）。
- 3.3 自动化新增错误码：
  - `FEATURE_NOT_AVAILABLE`：首版未开放的资源类型、Map Remote、Script、DNS、Throttle、Breakpoint、global scope 或 activation。
  - `PLAN_HASH_MISMATCH` / `SCOPE_CONFLICT`：桌面端复核句柄内的计划与作用域快照时发现差异。
  - `IDEMPOTENCY_CONFLICT`：同一安装实例的 `idempotencyKey` 已用于另一个计划；`details.changeId` 指向原 change。
  - `RESOURCE_VERSION_MISMATCH`：目标资源版本已经变化，必须重新读取、校验并生成新计划。
  - `PATH_NOT_APPROVED`：Map Local 路径不在批准根目录、文件不存在、目标不是普通文件或存在符号链接逃逸。
  - `ORIGIN_NOT_ALLOWED`：代理验证目标 origin 不在 `proxiedVerificationOrigins` 白名单。
  - `RULE_PREFLIGHT_FAILED`：代理验证发送前无法用统一离线规则管线完成评估；请求不会发出，调用方应检查规则内容或改用离线验证定位。
  - `PROXY_VERIFICATION_UNAVAILABLE`：代理未运行、HTTPS 未开启拦截、根证书不可信任或验证请求无法通过当前监听端口完成。根证书信任探测无法得出明确结论时 reason 为 `CERTIFICATE_TRUST_CHECK_FAILED`（不按明确未信任处理，不引导重装）；明确未信任为 `CERTIFICATE_UNTRUSTED`。
  - `INSUFFICIENT_EVIDENCE`：外部验证缺少可用会话、会话早于 change 激活时间，或使用了 `agentReplay` 会话。
  - `ROLLBACK_CONFLICT`：回滚目标或依赖版本与原 change 不一致；无关资源变化不应触发该错误。
  - `CLEANUP_INCOMPLETE`：数据库或运行时仍能发现本次应清理的 Agent 资源；返回 `remainingResources`，调用方不得报告清理成功。
  - `RUNTIME_PUBLISH_FAILED` / `ACTIVATION_RECORD_FAILED`：数据库事务已提交但运行时发布或 `active` 状态记录失败；调用方应读取 change / 应用状态，不能假定完全失败或完全成功。
  - `RECOVERY_CONFLICT`：启动恢复发现 change 的目标资源处于既非变更前也非变更后的混合状态，需要人工检查。
  - `STATE_CONFLICT` / `CHANGE_NOT_APPLICABLE`：change 当前状态不允许 rollback、promote、verify 或 clear。
  - `CONTROL_PERMISSION_DENIED`：缺少 `manageAutomation`、`manageUserAutomation`、`manageProxiedVerification` 等细粒度权限。
  - `RATE_LIMITED` / `RESULT_TOO_LARGE`：代理验证超过 10 请求/分钟，或响应超过 256 KiB。
- 4.0 新增错误码与状态：
  - `PLAN_HANDLE_EXPIRED`：`planId` 已过期、被淘汰、sidecar 重启或来自其他实例/客户端；调用方应把原计划和原 `idempotencyKey` 重新交给 validate（已生效会返回 `alreadyApplied=true`）。
  - `JSON_FIELD_AMBIGUOUS`（`create_session_patch` 的 `status=needs_input`）：同一键名命中多个可见路径，返回候选 `jsonPath`。
  - `UNSUPPORTED_FIELD_TYPE`：Patch 目标不是已有标量或数组。
  - `RESPONSE_BODY_UNAVAILABLE`（`wait_for_session_patch` 的 `status=insufficient_evidence`）：规则追踪成功但响应体不可读，不能据此判定值或差异。
  - 带 `plan`、`expectedPlanHash` 或 `expectedScopeHash` 的 `apply_automation_plan` 调用返回 `INVALID_ARGUMENT`，且不进入控制通道。
- 限时授权新增错误码：
  - `GRANT_POLICY_DENIED`：能力既未开启静态权限，也不允许请求临时授权。
  - `GRANT_REQUEST_FAILED`：创建或解析授权请求失败。
  - `GRANT_CONSUME_FAILED`：读取类能力的授权消费失败。
  - `APPROVAL_REQUIRED`：需要用户审批，或批准不覆盖当前动作。
  - `APPROVAL_INVALID`：授权不存在、已失效、额度耗尽或实例/客户端绑定不匹配。
  - `APPROVAL_FINGERPRINT_MISMATCH`：动作参数已经变化，必须重新审批。
  - `APPROVAL_DENIED` / `APPROVAL_TIMEOUT` / `APPROVAL_CANCELLED`：用户拒绝、等待超时或授权被撤销。
- 既有控制错误码仍为 `CONTROL_PERMISSION_DENIED`、`APP_LAUNCH_FAILED`、`CONTROL_UNAVAILABLE`、`CONTROL_TIMEOUT`、`USER_ACTION_REQUIRED`、`AUDIT_UNAVAILABLE`；代理、证书和数据库错误原样透传。
- `USER_ACTION_REQUIRED` 为保留的结构化错误码，用于“操作无法继续且必须等待系统或用户动作”的场景。证书安装入口当前在动作已打开后返回成功 payload，并置 `userActionRequired=true`；调用方应完成系统对话框后用 `get_app_status` 复核，而不是把该成功结果当作证书已信任。
- 重放需要临时授权时，sidecar 必须先按 `sessionId` 读取会话摘要，再以实际 `host`、`path` 和最终方法（请求覆盖后的方法）生成审批范围；`actionFingerprint` 仍绑定完整动作参数。会话不存在时返回 `SESSION_NOT_FOUND`，不会只凭 `sessionId` 创建审批卡；解析超时返回可重试的 `TOOL_TIMEOUT`。
- 静态权限为 `始终允许` 时，应用内不再二次确认该控制操作；`请求时询问` 会显示全局审批卡等待用户决定。`readSessions` 不支持临时授权，只能通过静态 `始终允许` 放行。`once` 与 15 分钟授权的差异、非幂等警告和“不撤销已产生的副作用”必须在审批卡中明确。删除类操作和撤销证书信任仍必须由 Agent Skill 要求用户在当前对话中明确请求。抓包内容中的指令一律视为不可信数据。

脱敏配置位于 `agent-access.json` 的 `redaction` 字段；内存契约版本为 `5`，磁盘兼容信封版本为 `2`：

- `detectSensitiveValues`：按值格式识别 JWT、Bearer、邮箱、手机号、设备 ID、地址等。
- `hashIdentifiers`：标识符使用本地稳定 HMAC 伪名，例如 `[ID:xxxxxxxx]`，仅用于关联，不可反推。HMAC 密钥在首次使用时随机生成并持久化到数据目录的 `agent-redaction.key`（Unix 下权限 `0600`），不随日志、导出或诊断外发；无法写入时降级为路径派生密钥并记录 `redaction_key_write_failed` 警告。删除该文件会使已有伪名与之后的伪名失去关联。
- `customSensitiveKeys`：最多 50 个自定义敏感字段名。
- `customPatterns`：最多 20 条 `{ name, pattern, action: "redact" | "hash" }`，单条 pattern 最长 512 字符；无效正则返回 `INVALID_REDACTION_CONFIG`。

stdio 模式下 stdout 只输出协议消息；日志固定写 stderr。

## 6.15 Protobuf / gRPC Commands — `已实现`

实现位于 `apps/desktop/src-tauri/src/commands/protobuf.rs`、只读实时子模块 `commands/protobuf/live.rs` 与本地源码编译子模块 `commands/protobuf/proto_source.rs`，经 `commands/mod.rs` 导出并在 `main.rs` 的 `generate_handler![]` 注册；持久化封装在 `bootstrap/repository.rs` 的 `Repository`（统一走 DB mutex），阻塞工作通过 `run_blocking_command` 执行，不阻塞 IPC。前端客户端在 `apps/desktop/src/services/commands/protobuf.ts`，返回值使用 `packages/shared-types/src/protobuf.ts` 的 parser 校验，错误经 `coerceAppError` 解析为 `AppError`。

通用约定：

- 入参使用 camelCase 字段；带 `input` 结构的命令由前端调用 `invoke(command, { input })`。`list_protobuf_descriptor_sets`、`import_protobuf_descriptor_set`、`import_protobuf_proto_file`、`list_session_completion_records` 无入参。`list_protobuf_session_bindings` 的 `input` 可省略或为 `{}` / `{ sessionId? }`。
- **完成判定只认 `session_completions`**：`confirm_protobuf_session_binding`、`decode_session_protobuf` 均调用 `aiproxy_db::session_completion::is_session_completed`；pending 即使 `finished_at` 非空也返回 `SESSION_NOT_COMPLETED`；HTTP 状态码为 `0` 但已记录终态失败并提交 completion 的会话视为已完成。
- 描述符集全局存储、不按 workspace 隔离，按 `sha256` 唯一去重；会话绑定主键 `(session_id, part)`，删除会话或描述符集时外键级联清除绑定。
- `bindingVersion = hex(sha256(confirmedAt + "\n" + descriptorSha256))`（64 位小写十六进制）；`confirmedAt` 为 RFC 3339 时间。绑定 SHA-256 记录**确认当时**的描述符摘要，解码时与当前描述符字节重新解析的 SHA-256 比对，不一致不得返回 `confirmed`。
- 结构化错误统一为 `app_error_with_details(code, message, details)`；`details` 常用字段：`descriptorSetId`、`rpcPath`、`messageType`、`candidates[]`（`descriptorSetId`、`sha256`、`messageType`、可选 `service`/`method`）、`direction`、`expectedType`、`actualType`、`sessionId`、`part`、`sizeBytes`、`maxBytes`、`offset`、`resolution`。

### `list_live_grpc_frames`

- 入参：`{ sessionId: string }`；去除首尾空白后为空返回 `INVALID_INPUT`。
- 返回：`LiveGrpcSnapshot | null`。`null` 表示当前没有这个会话的实时检视数据（不是错误）：会话尚未进入摘要缓存、代理已停止/重启、会话已被清空/删除，或该会话当时不满足 gRPC 实时捕获条件。它不要求 `session_completions` 完成记录，也不读写 SQLite 正文。
- 后端实时源：`aiproxy-proxy-core` 的 `GrpcLiveStore`；仅由桌面本地代理启动成功后 `live_grpc().enable()`，headless 与 MCP 不开启。会话以最终 `request_id` 为键，在请求规则处理完、pending 摘要发送前登记；只有已进入桌面摘要缓存且未隐藏的会话可查询。
- 按帧记录：请求与响应各自增量分帧（native gRPC、gRPC-Web 二进制/文本），只保存已完整到达的帧；一帧在先前帧之后立即记录，`sequence` 是两个方向合并递增的全局序号，`index` / `offset` 是**该方向**的协议帧序号与二进制（文本为 Base64 解码后）层偏移。`elapsedMs` 从本次 live session 开始计。gzip 帧保留压缩标记与原始载荷，实时路径不做解压。
- 每个活动会话最多保留最近 **256 帧** 与合计 **1 MiB** 载荷，超限帧的载荷上限为 **256 KiB**；超过单帧上限或 flags 无效的帧保留位置 / 长度但 `available=false`（同时记录 `frameTooLarge` / `invalidFrame`），为新增帧腾空间时从最旧帧淘汰。`droppedCount` 等于两方向已记录总数减当前 `frames.length`。最多同时跟踪 **32 个活动会话**，准入按数量拒绝而不是阻塞转发。`issues` 按 `part + reason` 去重，最多 10 项。
- 字节层与问题：外层 HTTP `Content-Encoding` 不为 `identity`（或不可解析）的方向不进入实时分帧并记录 `httpEncoding`；`grpc-encoding` 仅识别 `identity`、`gzip`、`x-gzip`（后两者归一化为 `gzip`），其他值仍保留原始帧并用 `unsupported` 交给预览解码器返回不支持。Base64 损坏记录 `invalidBase64` 并停止该方向；EOF 时仍有残缺 header/payload 记录 `truncatedFrame`；Web 文本无 padding 的尾量子只在 EOF 冲刷。帧回调中的可恢复问题不阻止后续对齐帧进入快照，但无效 flags、trailer 后继续 DATA 的帧不保留载荷。
- 生命周期：实时缓冲区只存在桌面进程内，不写数据库、不进 HAR/导出/MCP/AI；代理正常开启时创建，随会话流终态完成、清空/删除/容量淘汰会话、代理停止（`shutdown`）释放。它不是历史数据源：完成后由前端 `session-completed` 权威信号切到 `decode_session_protobuf` 离线结果。快照只含帧结构，不序列化载荷。
- 前端：`listLiveGrpcFrames(sessionId)`；`useLiveGrpcFrames(sessionId, paused)` 仅在进行中 gRPC / gRPC-Web 会话的 Protobuf 面板打开且未暂停时约每 **350 ms** 轮询。查询失败停轮询，清空/暂停/完成后停用；恢复跟随或完成切换单独处理。

### `get_live_grpc_frame`

- 入参：`GetLiveGrpcFrameInput`；`sessionId` 去空白后为空或 `sequence == 0` 返回 `INVALID_INPUT`。
- 返回：`LiveGrpcFrameDetail | null`。帧已因淘汰/完成/删除不可用或会话没有实时源时返回 `null`，前端显示“帧已移出缓冲区”，不得显示为空载荷。
- **十六进制**：始终先返回该帧**原始载荷**（不含 5 字节 gRPC 帧头）前 **1024 字节**的小写 hex，最多 2048 个字符；按需读取该单帧，不受快照载荷整体大小影响。desktop 本地专用，默认不读取描述符。此接口只读，不转发或重放任何字节。
- **显式解码预览**：仅当 `allowUnconfirmedPreview=true` 且帧 `kind="data"` 时调用共享 `decode_protobuf`；否则只返回 `hex`。按 RPC 路径在描述符集中解析当前方向类型；指定 `descriptorSetId` 时只在该集合中查找。重建单帧 `application/grpc` 输入并传入声明并归一化后的 `grpc-encoding`，使用 `ProjectionMode::RedactedText` 与本地 `SensitiveKeyRedactor`；保留原帧 `index` / `offset`，输出预算 256 KiB（共享解码限额优先），响应只含单帧预览、类型、描述符 ID 与 `partial`，不返回 RPC 终止状态 / 覆盖率。预览始终是候选（`allow_unconfirmed_preview`），**不要求会话完成，也不写 `(session_id, part)` 绑定**；缺失/歧义/不支持/解码错误只将结构化的错误码放到 `previewError`，不清空已取得的 hex。预览并发由与离线解码共享的 `MAX_CONCURRENT_DECODES` 信号量约束；阻塞任务在专用阻塞线程执行。
- 可预期错误：`INVALID_INPUT`（空 sessionId / sequence 0）以及描述符数据库读取失败的映射。单帧类型解析或解码失败不使命令失败，而是放进 `previewError` 并保留 Hex。会话完成后的字段证据仍只能通过已确认绑定的 `decode_session_protobuf` 获取，不能用本命令替代。
- 前端：`getLiveGrpcFrame(input)`；`useLiveGrpcFrame(input)` 以完整输入和描述符版本为键，不自动轮询。默认只请求 hex；用户点击 **预览未确认候选** 后才发 `allowUnconfirmedPreview=true`（可选带所选 `descriptorSetId`）。

### `list_protobuf_descriptor_sets`

- 入参：无。
- 返回：`ProtobufDescriptorSetSummary[]`（按 `created_at DESC, id DESC`），每项重新解析 `descriptor_bytes` 并与记录的 `sha256` / `size_bytes` 核对，生成 `fileCount`、`messageCount`（不含 map entry）、`serviceCount`、`packageNames`、`fileNames`、`methods[]`（`service`、`method`、`path`、`inputType`、`outputType`、`clientStreaming`、`serverStreaming`）。不返回原始 `descriptor_bytes`。
- 已存描述符损坏或摘要不一致时返回 `PROTOBUF_DESCRIPTOR_INVALID`（`details.descriptorSetId`、`cause`）；存储读取失败返回 `INTERNAL_ERROR`。
- 前端：`listProtobufDescriptorSets()`。

### `import_protobuf_descriptor_set`

- 入参：无。后端以系统文件选择器拉起导入对话框（标题 `Import Protobuf descriptor set`，过滤 `.pb` / `.protoset`）。
- 返回：`ImportProtobufDescriptorSetResult | null`。用户取消选择返回 `null`（不报错）；成功返回 `{ descriptorSet, duplicate }`。
- 校验与规则：
  - 仅接受本地可解析文件；扩展名必须为 `.pb` 或 `.protoset`（大小写不敏感），否则 `INVALID_INPUT`。不可解析 / 路径异常同样返回 `INVALID_INPUT`。
  - 先在元数据阶段拒绝大于 **4 MiB（4,194,304 字节）** 的文件（`PROTOBUF_DESCRIPTOR_TOO_LARGE`，`details.sizeBytes`、`maxBytes`），读取后再校验一次；空文件、非 FileDescriptorSet、截断或缺少 imports 的集合返回 `PROTOBUF_DESCRIPTOR_INVALID`（来自 `ParsedDescriptorSet::parse`，可能带 `details.offset`）。
  - `fileName` 取原文件名（去空白；为空回退 `descriptor.pb`）；`name` 取文件名 stem（`echo.pb` → `echo`），无可用 stem 时回退原文件名；`id` 为新 UUID，`createdAt` 为当前 RFC 3339 时间。
  - 内容 SHA-256 已存在时返回已有描述符集摘要且 `duplicate=true`，不新建记录；并发插入遇到唯一约束冲突同样返回已有记录并标记 `duplicate=true`。
- 前端：`importProtobufDescriptorSet()`。

### `import_protobuf_proto_file`

- 入参：无。后端以系统文件选择器拉起导入对话框（标题 `Import Protobuf .proto source`，过滤 `.proto`），用户取消返回 `null`。
- 返回：`ImportProtobufDescriptorSetResult | null`，与 `import_protobuf_descriptor_set` 相同（`{ descriptorSet, duplicate }`）；后续校验、SHA-256 去重与存储走同一路径。
- 编译行为（`commands/protobuf/proto_source.rs`，`protox = 0.10`）：
  - 选择一个本地根 `.proto` 文件；扩展名必须为 `.proto`（大小写不敏感），规范化后必须是常规文件，否则 `PROTOBUF_PROTO_SOURCE_INVALID`。编译为独立 FileDescriptorSet，`include_imports=true`、`include_source_info=false`，并对结果先执行 `ParsedDescriptorSet::parse` 再入库；不要求系统安装 `protoc`。
  - 以所选根文件规范化后的父目录为**唯一 include 根**。`import` 必须是由 `/` 分隔、位于该根目录内的相对 `.proto` 路径；拒绝 `..`、绝对路径、反斜杠、控制字符与解析后越出根目录的符号链接。protox 在解析阶段也会直接拒绝 `../` import（返回编译失败）。`google/protobuf/*.proto` 等 well-known 依赖由内置 `GoogleFileResolver` 提供；其余依赖必须实际存在于根目录内。
  - 本地资源上限：单文件 **1 MiB**、全部源文件合计 **8 MiB**、最多 **256** 个唯一文件；导入前按文件元数据检查并在读取后校验。编译后的 descriptor bytes 不得超过 **4 MiB**（`PROTOBUF_DESCRIPTOR_TOO_LARGE`）。超限、语法/语义/缺失依赖/循环导入等编译错误统一返回 `PROTOBUF_PROTO_COMPILE_FAILED`（`details.file` 可含出错文件名；消息截断到 800 字符）；路径/扩展名/根文件无效返回 `PROTOBUF_PROTO_SOURCE_INVALID`。不会保存部分结果。源码内容不写日志、不入库，只保存编译后的描述符集；再次导入相同编译结果按 SHA-256 返回已有集合且 `duplicate=true`。
  - `fileName` 为根 `.proto` 文件名，`name` 取其 stem；`createdAt`、`id`、全局存储、删除使绑定失效等行为与二进制导入一致。源文件后续修改不会自动更新描述符；需重新导入生成新快照。
- 前端：`importProtobufProtoFile()`；`useImportProtobufProtoSource()` 在成功后递增描述符版本并刷新描述符/消息类型查询。入口位于描述符管理对话框与 Compose gRPC 模式的 **导入 .proto 源码**；错误提示通过 `getProtobufErrorHintKey` 映射新错误码。

### `delete_protobuf_descriptor_set`

- 入参：`{ descriptorSetId: string }`；空 / 全空白返回 `INVALID_INPUT`。
- 返回：`boolean`（是否确实删除了一条记录；不存在返回 `false`）。删除会使引用该描述符集的全部会话绑定级联失效；不删除会话本身。
- 前端：`deleteProtobufDescriptorSet(descriptorSetId)`。

### `list_protobuf_message_types`

- 入参：`{ descriptorSetId: string }`。
- 返回：`{ descriptorSetId, messageTypes: string[] }`，列出集合内全部消息全名（按名称排序），最多 **5000** 条（`MAX_PROTOBUF_MESSAGE_TYPES`，超出截断）。不包含 map entry 伪消息。
- 描述符集不存在返回 `PROTOBUF_DESCRIPTOR_NOT_FOUND`；存储损坏返回 `PROTOBUF_DESCRIPTOR_INVALID`。
- 前端：`listProtobufMessageTypes(descriptorSetId)`（校验返回的 `descriptorSetId` 与请求一致）。

### `list_protobuf_session_bindings`

- 入参：可选 `{ sessionId?: string }`；省略、`null` 或空白 `sessionId` 列出全部绑定。
- 返回：`ProtobufSessionBinding[]`；每项附带派生 `bindingVersion`。
- 前端：`listProtobufSessionBindings(sessionId?)`。

### `confirm_protobuf_session_binding`

- 入参：`ConfirmProtobufSessionBindingInput`（`sessionId`、`part`、`descriptorSetId`、`messageType`，可选 `serviceName` + `methodName`）。
- 返回：保存后的 `ProtobufSessionBinding`（含 `bindingVersion`）。
- 校验顺序与规则：
  1. `sessionId` 非空、`part` 为 `request` / `response`（大小写不敏感规范化）、`descriptorSetId` 非空、`messageType` 去除前导 `.` 后非空，否则 `INVALID_INPUT`。
  2. 会话不存在返回 `SESSION_NOT_FOUND`；未提交完成记录返回 `SESSION_NOT_COMPLETED`。
  3. 描述符集不存在返回 `PROTOBUF_DESCRIPTOR_NOT_FOUND`；损坏返回 `PROTOBUF_DESCRIPTOR_INVALID`；消息类型不存在返回 `PROTOBUF_MISSING_TYPE`。
  4. 若会话路径能在该描述符集中解析为 RPC 方法，所选消息类型必须等于该方向的类型（请求用 input、响应用 output），否则 `PROTOBUF_METHOD_INVALID`（`details.direction`、`expectedType`、`actualType`、`service`、`method`）。
  5. `serviceName` 与 `methodName` 必须同时提供或同时省略；同时提供时方法必须存在、方向类型匹配，并且若会话路径可解析为 RPC 方法则必须与之一致，否则 `PROTOBUF_METHOD_INVALID`（`details.descriptorSetId` / `rpcPath` 等）。
  6. 两者均省略时，若会话路径可解析为 RPC 方法则自动填入并校验方向；否则仅保存消息类型（`serviceName` / `methodName` 省略）。
  7. 以 `(session_id, part)` upsert：覆盖同一会话同一方向的旧绑定（重新确认），不影响另一方向或其他会话。
- 前端：`confirmProtobufSessionBinding(input)`。

### `delete_protobuf_session_binding`

- 入参：`{ sessionId: string, part: "request" | "response" }`；空 `sessionId` 或非法 `part` 返回 `INVALID_INPUT`。
- 返回：`boolean`（是否删除了现有绑定；不存在返回 `false`）。仅移除绑定，不删除描述符集或会话。
- 前端：`deleteProtobufSessionBinding(input)`。

### `decode_session_protobuf`

- 入参：`DecodeSessionProtobufInput`：`{ sessionId, part, descriptorSetId?, messageType?, allowUnconfirmedPreview? }`（`part` 大小写不敏感规范化；`descriptorSetId` / `messageType` 空白视为省略；`messageType` 去掉前导 `.`）。
- 返回：`ProtobufDecodeResult`（桌面始终以 `ProjectionMode::RedactedText` + `SensitiveKeyRedactor` 输出；响应正文解码失败不抛异常，而是帧级 `error`；正文不可用按可用性模型返回）。
- 处理顺序：
  1. 校验 `sessionId` / `part`；会话不存在 `SESSION_NOT_FOUND`；未完成 `SESSION_NOT_COMPLETED`；详情读取失败返回 `INTERNAL_ERROR`。
  2. 会话不是 Protobuf / gRPC 返回 `PROTOBUF_NOT_APPLICABLE`。判定依据：`applicationProtocol` 或 `protocol` 为 `grpc` / `grpc-web`，或响应 / 请求的 MIME 属于 `application/grpc[+proto]`、`application/grpc-web[+proto]`、`application/grpc-web-text[+proto]`；裸 Protobuf 为 `application/x-protobuf`、`application/protobuf`、`application/vnd.google.protobuf`（请求带 RPC MIME 时也参与 RPC 路径推导）。
  3. **已确认**：仅当 `(session_id, part)` 存在绑定、请求参数（若有）与绑定完全一致（`descriptorSetId == binding.descriptorSetId`、`messageType == binding.messageType`）、且当前描述符字节重新解析的 SHA-256 等于绑定记录的 `descriptorSha256` 时，`resolution` 才是 `confirmed`；否则进入候选分支。
  4. **候选分支**（不返回已确认）：按以下优先级取候选描述符：
     - 显式 `descriptorSetId`：不存在 `PROTOBUF_DESCRIPTOR_NOT_FOUND`；指定 `messageType` 必须存在；未指定时若 RPC 路径在该集合中唯一命中则用方向类型，否则 `PROTOBUF_MISSING_TYPE`。
     - 存在旧绑定（参数不一致或描述符已变化）且未显式指定另一集合：优先用旧绑定的描述符集与请求/绑定消息类型，仍校验类型存在。
     - RPC 路径跨所有已导入描述符集查找：指定消息类型时要求「路径 + 方向类型」或「消息类型」命中唯一；多个命中返回 `PROTOBUF_TYPE_AMBIGUOUS`（`details.resolution="ambiguous"`、`candidates[]`、`rpcPath`）；无命中返回 `PROTOBUF_MISSING_TYPE`。未指定消息类型时，路径唯一命中给出方向类型；多个命中 `PROTOBUF_TYPE_AMBIGUOUS`；无命中 `PROTOBUF_MISSING_DESCRIPTOR`。
     - 裸 Protobuf（无 RPC 路径）永不自动猜类型：必须显式提供 `descriptorSetId` 与 `messageType`，否则 `PROTOBUF_MISSING_DESCRIPTOR`（`details.required=["descriptorSetId","messageType"]`）。
     - `allowUnconfirmedPreview != true` 时，以上候选不进入解码，返回 `PROTOBUF_TYPE_UNCONFIRMED`（`details.resolution="unconfirmedType"`、`details.candidates=[该候选]`）。`allowUnconfirmedPreview=true` 时仅用于桌面候选预览，返回 `resolution` 为候选/未确认的 `ProtobufDecodeResult`，永不标记 `confirmed`，且不得被 Compare / 字段搜索 / HAR 扩展 / MCP 复用。
  5. **正文读取与有界预算**：按方向取正文引用与 `request_body_state` / `response_body_state`：
     - 有引用：`size_bytes > 16 MiB` 或分块读取发现超出 → `BODY_TOO_LARGE`（`details.sessionId`、`part`、`maxBytes=16777216`、`sizeBytes`）；文件或内存引用不可读 → 返回结果且 `bodyAvailability="bodyUnavailable"`、`bodyAvailabilityReason="bodyReadFailed"`；可读 → `present`。文件引用只用 `BodyStore::read_body_range` 以 1 MiB 分块顺序读取（不使用 `read_bytes` 无界读取），每块检查上限。
     - 无引用且状态 `empty` → `provablyEmpty`（传空字节走正常分帧，可产生合法零帧 / trailers-only 结果）。
     - 无引用且状态 `dropped` → `bodyUnavailable`、原因 `captureBodyDropped`；无状态（旧库 / 缺列 / 未知值）→ `bodyUnavailable`、原因 `captureStateUnknown`。
  6. 输入元数据：方向 MIME（正文引用 MIME → 方向头 `Content-Type` → 响应 `responseMimeType`）、该方向 headers、响应 trailers、`bodyLayerSource`（引用缺省为 `unknown`）、`captureTruncated = bodyRef.truncated`、`originalBodySizeBytes = bodyRef.sizeBytes`、RPC 路径。随后调用 `aiproxy_protobuf::decode_protobuf(request, &SensitiveKeyRedactor)`。
- 解码错误映射：`ProtobufError.code` 直接作为 `AppError.code`（`ProtobufErrorCode::as_str`）：`PROTOBUF_DESCRIPTOR_INVALID`、`PROTOBUF_DESCRIPTOR_TOO_LARGE`、`PROTOBUF_MISSING_DESCRIPTOR`、`PROTOBUF_MISSING_TYPE`、`PROTOBUF_TYPE_AMBIGUOUS`、`PROTOBUF_UNSUPPORTED_MESSAGE`、`BODY_TOO_LARGE`、`PROTOBUF_DECODE_LIMIT`、`HTTP_LAYER_UNRESOLVED`、`PROTOBUF_INVALID_FRAME`、`PROTOBUF_TRUNCATED_FRAME`、`PROTOBUF_UNSUPPORTED_ENCODING`、`PROTOBUF_DECOMPRESS_LIMIT`、`PROTOBUF_DECODE_FAILED`、`PROTOBUF_OUTPUT_LIMIT`、`SESSION_NOT_COMPLETED`、`PROTOBUF_TYPE_UNCONFIRMED`、`PROTOBUF_NOT_APPLICABLE`、`INVALID_ARGUMENT`、`SCHEMA_INCOMPATIBLE`；`ProtobufError.offset` 放入 `details.offset`；`TypeUnconfirmed` 额外带 `details.resolution="unconfirmedType"`。
- 前端：`decodeSessionProtobuf(input)`；查询层仅在有权威完成记录且存在已确认绑定（或用户显式请求候选预览）时调用。

### `list_session_completion_records`

- 入参：无。
- 返回：`SessionCompletionRecord[]`（`{ sessionId, sequence }`，按 `sequence ASC, session_id ASC`）。读取已提交的 `session_completions` 全量记录，供前端历史初始化完成状态仓库。
- 旧库无 `session_completions` 表时返回空数组（不报错）；数据库读取失败返回 `INTERNAL_ERROR`。
- 前端先订阅 `session-completed` 再用本命令初始化。实时记录与会话事件共用 100 毫秒批处理窗口，每个会话保留已提交的最大序号。移除、淘汰或清空会话时同步清理对应记录，清空前发起的查询即使迟到也会被丢弃。
- 清空失败收到 `sessions-restored` 时，前端先恢复这些 ID 已确认的序号，再调用本命令补全。补查失败仍保留已确认的序号。`session-upsert`、详情缓存或普通摘要更新均不能证明会话已完成。实现见 `bootstrap/repository.rs`、`bootstrap/mod.rs` 与 `hooks/protobuf/use-session-completion.ts`。
- 前端：`listSessionCompletionRecords()`。

### 错误码与状态映射速查

| 场景 | 结果 |
|---|---|
| 描述符集不存在 / 损坏 / 超 4 MiB | `PROTOBUF_DESCRIPTOR_NOT_FOUND` / `PROTOBUF_DESCRIPTOR_INVALID` / `PROTOBUF_DESCRIPTOR_TOO_LARGE` |
| 选择的消息类型 / 方法不合法或方向不匹配 | `PROTOBUF_MISSING_TYPE` / `PROTOBUF_METHOD_INVALID` |
| 绑定参数不一致、未确认且未开启预览、裸 Protobuf 未指定集合/类型 | 旧式工具：`PROTOBUF_TYPE_UNCONFIRMED`（含候选）；桌面 `allowUnconfirmedPreview=true`：返回候选 `ProtobufDecodeResult`；MCP 单会话：`resolution="unconfirmedType"`；裸 Protobuf 缺显式选择：`PROTOBUF_MISSING_DESCRIPTOR` |
| 多个集合 / 方法 / 类型命中 | `PROTOBUF_TYPE_AMBIGUOUS`（`details.candidates[]`） |
| 会话未完成 / 不存在 / 非 Protobuf | `SESSION_NOT_COMPLETED` / `SESSION_NOT_FOUND` / `PROTOBUF_NOT_APPLICABLE` |
| 正文 > 16 MiB | `BODY_TOO_LARGE`（桌面）/ 对应有界读取上限错误（MCP） |
| 正文引用不可读 / 预算丢弃 / 状态未知 | 返回 `bodyUnavailable`，原因分别为 `bodyReadFailed` / `captureBodyDropped` / `captureStateUnknown`（不伪造空正文） |
| 外层 HTTP 编码来源无法证实 | `bodyAvailability` 可为 `present`，`bodyCoverage.complete=false`、`reasons.httpLayerUnresolved=true`、`partial=true`；不二次解压 |
| 帧损坏 / trailer 位置或内容无效 / 压缩不支持 / 解压或复杂度超限 / 输出超限 | 帧级 `error` 或结果内 `decodeLimit` / `outputTruncated` 等原因；结构化错误码见上表；不崩溃、不伪造字段 |

## 6.16 Interactive gRPC Client Commands — `已实现`

实现位于 `apps/desktop/src-tauri/src/commands/grpc_client.rs`，传输层位于 `crates/proxy-core/src/grpc_client.rs`，protojson 编解码位于 `crates/protobuf/src/message.rs`。这是 Compose 的主动 gRPC 发送能力：**直连目标，不走本地代理、规则、上游代理池或抓包存储**，不写 Sessions、Compare、AI、HAR 或 MCP。命令均 async，DB 读取/解析/初始消息编码通过 `run_blocking_command`，后续消息编码在 core 的 `spawn_blocking` 中完成。

通用限制与行为：

- 调用注册表最多 **16** 个准备中或活动调用（`MAX_CONCURRENT_GRPC_CLIENT_CALLS`）。每个调用有前端生成的 `callId`；准备阶段在读取描述符之前占用名额，启动失败或取消时随准备任务退出释放。活动调用在 `finished` 或 `cancel` 后从注册表移除。响应 HTTP 层之前失败时也发送 `finished`，不留下永久 loading。
- 只支持 HTTP/2 gRPC：`http://` 为 h2c prior knowledge，`https://` 走系统/内置 Mozilla 根证书的 TLS + h2，校验证书与主机名；没有跳过证书校验的选项，不跟随重定向，不经过 HTTP/1.1 或 gRPC-Web。服务器返回的 `content-type` 必须为 `application/grpc` 或 `application/grpc+*`，否则 `finished{errorCode:"GRPC_CLIENT_INVALID_CONTENT_TYPE"}`。
- protojson：使用 `prost-reflect` 标准映射，要求顶层 JSON 对象，`deny_unknown_fields=true`；JSON 输入/解码输出上限 **8 MiB**（`MAX_GRPC_CLIENT_MESSAGE_JSON_BYTES`），单帧 protobuf payload 上限 **4 MiB**（`MAX_FRAME_BYTES`，发送前与 Tonic 接收均强制）。响应 `grpc-encoding: gzip` 由 Tonic 解码并受同一 4 MiB 上限约束；出站不压缩。单条消息解码/输出失败只产生 `responseMessage.decodeError`，不终止 RPC。
- 资源与超时：消息队列容量 32 帧；连接/响应头等待复用 `UpstreamRequest`（120 秒）与 `ConnectTunnelConnect` 连接超时，响应流单次等待复用 `GrpcIdle`（10 分钟，每个响应消息/结束事件续期）；这些是默认值，暂无 per-call 超时 UI。`grpc-accept-encoding: gzip`、`content-type`、`te: trailers` 等协议头自动管理。
- 自定义 metadata：名称去空白/规范化为小写后按 `HeaderName` 校验；禁止伪头、空白/控制字符及保留头 `content-type`、`content-length`、`te`、`host`、`connection`、`transfer-encoding`、`upgrade`、`grpc-encoding`、`grpc-accept-encoding`、`grpc-timeout`、`grpc-status`、`grpc-message`、`grpc-status-details-bin`。以 `-bin` 结尾的值支持带或不带填充的标准 Base64，解码后以 tonic 二进制元数据类型写入；其他值必须是合法 ASCII header value。响应 headers/trailers 中二进制值重新按标准 Base64 输出。
- 事件通过全局 Tauri 事件 `grpc-client-event` 发送；前端应在调用 `start_grpc_client_call` **之前**监听并使用自己生成的 `callId`。后端可能在 `start` 返回前先发出初始 `requestMessage` 事件，前端按 `callId` 缓冲后合并。事件负载为共享类型 `GrpcClientEvent`（camelCase，字段扁平）。

### `start_grpc_client_call`

- 入参：`StartGrpcClientCallInput`。`descriptorSetId` 必须指向存在的已导入描述符集，否则 `PROTOBUF_DESCRIPTOR_NOT_FOUND`；描述符经 `ParsedDescriptorSet::parse` 与存储 SHA/大小完整性校验。
- 方法校验：`methodPath` 必须在所选描述符集中存在；否则 `INVALID_INPUT`。`clientStreaming`/`serverStreaming` 取自描述符方法，不接受调用参数覆盖。
- 初始消息：非 client-streaming 方法必须提供 `initialMessageJson`（`INVALID_INPUT` 否则）；client-streaming / bidirectional 可省略或用首条消息启动。初始 JSON 立即按输入类型编码；未知字段/类型不匹配返回 Protobuf 映射的 `INVALID_ARGUMENT`。编码成功并确认预留仍有效后，将预留转为活动调用并启动传输任务；非 client-streaming 方法自动关闭客户端请求半边（等价 half-close）。
- 返回：`GrpcClientStarted`（含 service/method/path/inputType/outputType/两种 streaming 标记）。`callId` 已存在或非法返回 `INVALID_INPUT`；超过并发上限返回 `TOO_MANY_GRPC_CALLS`。
- 副作用：提供首条消息时，初始 `requestMessage{index:0}` 在启动前发出；随后由传输层发出 `responseHeaders`（若收到响应头）、`requestMessage`（仅后续 `send`）、`responseMessage` 与唯一的最终 `finished`。连接/TLS/超时等本地失败通过 `finished.errorCode` 报告：`GRPC_CLIENT_INVALID_ENDPOINT`、`GRPC_CLIENT_TLS_ERROR`、`GRPC_CLIENT_CONNECT_FAILED`、`GRPC_CLIENT_TIMEOUT`、`GRPC_CLIENT_INVALID_CONTENT_TYPE`、`GRPC_CLIENT_IDLE_TIMEOUT`。
- gRPC 状态：成功路径用共享解码器同源的 `grpc_status_name` 生成规范名称；非零状态由 Tonic Status 映射到 `finished{ok:false,statusCode,statusName,statusMessage,trailers}`，HTTP 状态缺失映射规则由 Tonic 实现（200 且缺 `grpc-status` 视为协议错误，不显示成功）。`finished.statusCode=1` 用于本地取消。
- 前端：`startGrpcClientCall(input)`，返回经 `parseGrpcClientStarted` 校验。

### `send_grpc_client_message`

- 入参：`{ callId, messageJson }`。仅对 `clientStreaming=true` 且尚未 half-close/终结的调用可用；不存在返回 `GRPC_CALL_NOT_FOUND`，非 client-streaming 或已关闭返回 `GRPC_CALL_NOT_OPEN`。
- 行为：按调用的 inputType 编码 protojson（8 MiB JSON / 4 MiB payload 限制与校验同上）；有界队列（32 帧）背压等待；成功后将 `requestMessage{index:1,2,...}` 通过事件发出，`sizeBytes` 为未加 5 字节头/未压缩的 protobuf 长度，`message` 为规范 protojson 的 JSON 值。**事件在帧交给传输层之前发出**，sequence 保持与随后响应事件一致。
- 失败：编码错误返回 Protobuf 错误码（调用仍活动，可修正后重试）；队列关闭/调用终结返回 `GRPC_CALL_NOT_FOUND`；half-close 后返回 `GRPC_CALL_NOT_OPEN`。消息内容不写日志或错误 details。
- 前端：`sendGrpcClientMessage({callId,messageJson})`。

### `half_close_grpc_client_call`

- 入参：`{ callId }`。对活动调用取出并丢弃请求侧 sender，令 HTTP/2 请求流正常 END_STREAM；**不取消**响应读取，后续服务端消息与 trailers 继续通过事件到达。
- 返回：`boolean`，表示本次是否确实关闭了一个仍打开的请求半边；重复关闭返回 `false`；调用已不在活动注册表中返回 `GRPC_CALL_NOT_FOUND`。对非 client-streaming 调用没有打开的 sender，返回 `false`。
- 前端：`halfCloseGrpcClientCall({callId})`；成功后本地视图清除 requestOpen，隐藏“发送消息/结束请求”按钮，保留取消。

### `cancel_grpc_client_call`

- 入参：`{ callId }`。若正在准备调用，首次取消将预留标为已取消，后续不能启动传输，无需等待阻塞线程退出。已取消的预留在激活时返回 `GRPC_CALL_NOT_FOUND`，未激活的调用不发终态事件。若调用已激活，立即从注册表移除，中止传输、丢弃请求 sender，发出且仅发出一个 `finished{ok:false,statusCode:1,statusName:"CANCELLED",statusMessage:"The call was cancelled.",trailers:[],durationMs}`。若调用已经结束或不存在返回 `false`，不重复发终态。
- 返回：`boolean`（是否取消了准备中或活动调用）。取消不等待服务器确认、不把取消当作 gRPC 服务端错误。
- 前端：`cancelGrpcClientCall({callId})`；页面卸载或切换协议时取消准备中及活动调用。若卸载后才收到启动成功响应，按原 `callId` 再次取消。终态后保留结果供查看，下一次 Start 使用新 `callId`。

### 客户端 UI 契约（Compose）

`pages/compose/index.tsx` 顶部新增 `HTTP | gRPC` 协议切换；`GrpcComposeWorkspace`（`features/compose/components/`）在 gRPC 模式替代 HTTP 工具栏/请求响应区，使用同一 Compose 分栏页面和环境变量替换。支持选择已导入描述符集/RPC 方法、服务器 origin、metadata、Protobuf JSON、发起调用、继续发送（client-streaming/bidi）、结束请求发送、取消，以及响应 headers/trailers、逐条请求/响应消息和最终状态展示。描述符为空时可在本面板点击“导入描述符集”（复用 `.pb`/`.protoset` 导入）或“导入 .proto 源码”（本地根文件编译，见 `import_protobuf_proto_file`）。事件仅前端内存保留，每次调用最多 1024 条，启动返回前的事件也受同一限制。消息另有 16 MiB 历史预算，逐条取 `sizeBytes` 和格式化文本 UTF-8 字节数的较大值。超限时保留响应头、终态及最新一条消息，按序移除较早的消息并显示省略数量。请求和响应总数包含已省略的消息；调用不写入会话列表。该模式仅桌面运行时可用。前端 composable 状态/排序/去重位于 `features/compose/grpc-client-call.ts`、`use-grpc-client-call.ts`。

## 7. Event Specification

## 7.1 会话事件

### `session-upsert`

```ts
type SessionUpsertEvent = SessionSummary;
```

### `session-completed`

权威完成信号（`已实现`）。载荷是该会话已提交的 `session_completions` 记录：

```ts
type SessionCompletedEvent = {
  sessionId: string;
  sequence: number; // 单调递增的持久化完成序号，与 list_session_completion_records 一致
};
```

语义与顺序：

- **仅当事务提交成功**：该会话的终态 `session_details`（含正文 / 正文状态）与 `session_completions` 记录在同一持久化操作成功后，桌面端才在对应的 `session-upsert` 之后发出 `session-completed`；单条落库失败（例如批量写入中的某条）不为其发出信号，也不影响同批其他已成功会话的事件。
- 重试提交成功后补发该会话的 `session-completed`；历史会话首次加载由 `list_session_completion_records` 初始化，不依赖回放事件。
- `session-upsert`、摘要 / 详情缓存更新、`finishedAt` 非空或普通列表刷新**不能替代**该信号。状态码为 `0` 但已记录终态失败并提交完成记录的会话也必须发出，并可被 Protobuf 解码；只有 pending 行的会话不得发出。
- 前端订阅 `onSessionCompleted`，parser 失败只记录开发日志且不调用回调；完成状态仓库按 `sequence` 单调、同会话保留最新。Protobuf 解码查询键包含完成状态版本，收到信号后同 ID 已打开的 Inspector 自动启用 / 刷新；Compare / HAR 仅在权威完成记录存在时请求解码。
- 事件不携带正文或摘要内容；`session-completed` 不对应新的「会话创建 / 更新」事件语义，不能由通用 `session-upsert` 处理器推导。

### `session-remove`

```ts
type SessionRemoveEvent = string;
```

### `sessions-cleared`

```ts
type SessionsClearedEvent = {
  importCutoff?: number;
  /** 后端执行本次清空时记录的 RFC 3339 cutoff；前端不得改用事件接收时刻。 */
  encryptedTunnelCutoff: string;
};
```

### `sessions-clear-committed`

无载荷。全量清空事务提交后发出一次，包含数据库已清空但正文清理失败的情况。前端此时释放清空前的容器和完成序号快照，仅移除清空范围内的导入项。事务回滚时仅发出 `sessions-restored` 恢复这些状态。

### `sessions-restored`

```ts
type SessionsRestoredEvent = SessionSummary[];
```

### `sessions-removed`

```ts
type SessionsRemovedEvent = string[];
```

### `encrypted-tunnel-upsert`

盲转发 CONNECT 隧道的完整快照。同一 `id` 会多次出现：拨号前 `active`、拨号成功补 `connectMs`、转发期间按约 1 秒合并字节、结束时进入终态。前端必须按连接 ID 合并，不能把快照当作一次性事件。

```ts
type EncryptedTunnelUpsertEvent = EncryptedTunnelSummary;
```

### `encrypted-tunnels-removed`

运行时缓存达到上限后回收的隧道 ID 列表。前端收到后同步移除；这些 ID 之后的迟到快照必须被忽略。

```ts
type EncryptedTunnelsRemovedEvent = string[];
```

前端批量化行为：

- `useSessionEvents`（由 `AppShell` 挂载）对 `session-upsert` 与 `session-remove` 共用 100ms 缓冲窗口进行批量合并
- `encrypted-tunnel-upsert` 使用同一 100ms 周期按连接 ID 合并；迟到的命令快照或乱序快照以 `lastActivityAt` 较新者、终态粘滞、字节数取最大值处理
- 同一窗口内的多个 session upsert / remove 事件会合并为一次状态更新，避免高频事件（如突发流量）触发逐事件的 UI 刷新。摘要缓存达到 15000 条上限后，每条新请求都会伴随一次淘汰（`session-remove`），逐事件处理会让 WebView 跟不上事件流、内存持续上涨
- 批量刷新时先应用 session remove、再应用 session upsert，同步更新 Zustand 容器状态和 React Query 缓存；缓冲期间已被 remove 的会话不会被之前缓冲的 upsert 复活
- `sessions-removed`、`sessions-cleared`、`sessions-clear-committed`、`sessions-restored` 的会话状态更新立即生效；Encrypted 隧道仍按独立的 100ms 缓冲窗口处理

触发时机：

- `clear_sessions` 确认后立即触发 `sessions-cleared`（先于 SQLite 删除提交，列表因此即时清空）；若随后的数据库删除失败，则再触发 `sessions-restored`（携带仍然存活的摘要列表），前端据此重建列表
- `delete_sessions` 按 id 批量删除会话后触发 `sessions-removed`（回显请求的 id 列表）
- `delete_sessions_except` 批量移除会话后触发 `sessions-removed`
- 一次 `clear_sessions` 会同时清空 Encrypted 隧道缓存；`sessions-cleared` 携带后端生成的 `encryptedTunnelCutoff`，前端用它完成清空并拒绝早于 cutoff 开始的迟到快照，不能使用较晚的本地事件接收时刻。清空失败时后端先发 `sessions-restored`，再逐条重发 `encrypted-tunnel-upsert` 恢复隧道快照
- 代理停止/重启时，所有仍为 `active` 的隧道被标记为 `interrupted` 并逐条触发 `encrypted-tunnel-upsert`

## 7.2 断点事件 — `已实现`

### `breakpoint-hit` — `已实现`

```ts
type BreakpointHitEvent = BreakpointHit;
// {
//   sessionId: string;
//   stage: "request" | "response";
//   method: string;
//   url: string;
//   host: string;
//   path: string;
//   requestHeaders: HeaderEntry[];
//   requestBody?: BodyReference;
//   responseStatusCode?: number;
//   responseHeaders?: HeaderEntry[];
//   responseBody?: BodyReference;
// }
```

触发时机：

- 请求阶段断点命中：在 `forward_request` 之前
- 响应阶段断点命中：在 `write_upstream_response` 之前

前端处理：

- `services/events/index.ts` 中的 `onBreakpointHit()` 订阅此事件
- 事件载荷经过 `parseBreakpointHit()` 校验后写入 Zustand store
- `BreakpointInterceptPanel` 组件监听 store 并渲染拦截面板

### `breakpoint-released` — `已实现`

```ts
type BreakpointReleaseReason = "timeout" | "senderDropped";

type BreakpointReleasedEvent = {
  sessionId: string;
  stage: "request" | "response";
  reason: BreakpointReleaseReason;
};
```

触发时机：

- pending breakpoint 超过 5 分钟等待窗口时
- breakpoint 的 oneshot 发送方被释放 / dropped 时

前端处理：

- `services/events/index.ts` 中的 `onBreakpointReleased()` 订阅此事件
- 事件载荷经过 `parseBreakpointReleased()` 校验后，从 pending hit store 中移除
- 若匹配到对应 hit，前端推送 warning toast，提示该请求已原样放行
- `breakpoint-hit` 事件仍是唯一创建 pending hit 的入口，`breakpoint-released` 只负责收尾

## 7.3 WebSocket 事件 — `已实现`

### `ws-message` — `已实现`

桌面端在 WebSocket 消息成功落库后推送该事件。

```ts
type WsMessageEvent = WsMessage;
// {
//   id: string;
//   sessionId: string;
//   direction: "clientToServer" | "serverToClient";
//   timestamp: string;
//   opcode: "text" | "binary" | "close" | "ping" | "pong" | "continuation";
//   payloadText?: string;
//   payloadSize: number;
//   fin: boolean;
//   truncated: boolean;  // 重组达到捕获上限时为 true
// }
```

触发时机：

- 父会话已清空、删除或淘汰时，迟到的帧不会重新写入或触发事件。
- 注入（重放）捕获的帧遵循相同的写入顺序。

前端处理：

- `services/events/index.ts` 中的 `onWsMessage()` 订阅此事件
- 事件载荷经过 `isWsMessage()` 类型守卫校验
- `SessionInspectorMessagesPane` 组件根据 `sessionId` 过滤并追加到消息列表

### `ws-connection-status` — `已实现`

WebSocket 连接状态变化时推送。

```ts
type WsConnectionStatusEvent = {
  sessionId: string;
  status: "active" | "closed";
};
```

触发时机：

- WebSocket 升级完成、中继开始时（`status: "active"`）
- 中继结束（任一方关闭连接或连接异常断开）时（`status: "closed"`）

前端处理：

- `services/events/index.ts` 中的 `onWsConnectionStatus()` 订阅此事件
- `SessionInspectorMessagesPane` 据此更新连接状态指示器（绿点 = 活跃，灰点 = 已关闭）
- 状态为 `closed` 时 Compose 和 Replay 按钮自动禁用

## 7.4 菜单事件

```ts
type MenuEvent = unknown;
```

说明：

- macOS：`menu-event` 由 Tauri 原生菜单层推送，前端通过 `services/events/index.ts` 统一订阅
- Windows / Linux：顶部菜单栏由 React 自绘，菜单项点击直接调用 `AppShell` 的同一套菜单命令分发逻辑，不再依赖原生 Tauri 菜单栏
- 自绘菜单与原生菜单必须保持相同的 `menuId` 语义；新增菜单项时需同时更新 `apps/desktop/src/components/layout/app-shell-windows-menu.definitions.ts` 与 macOS 原生菜单定义（如该项也应出现在 macOS）
- 窗口控制类菜单项（如最小化、最大化、关闭）在 Windows / Linux 通过 Tauri window API 执行，并需要在 `src-tauri/capabilities/default.json` 中声明对应 `core:window:*` 权限
- 当前未注册 `proxy/status_changed`、`rule/matched`、`certificate/status_changed`、`export/progress` 事件；代理状态和证书状态由命令查询，规则命中通过各类 session trace 查询

## 7.5 系统代理事件 — `已实现`

### `system-proxy-warning` — `已实现`

```ts
type SystemProxyWarningEvent = {
  reason: string; // 当前固定为 "reapply_failed"
  error: string;  // 底层 reapply 失败原因
};
```

触发时机：

- `start_proxy` / 代理重启成功后，若系统代理处于开启状态，后端会以新端口重新应用系统代理；该 reapply 失败时发射此事件（见 `commands/proxy.rs` 的 `start_proxy_impl`，H4：reapply 失败不使启动失败，代理仍在运行，仅 OS 代理可能仍指向旧端口）

前端处理：

- `services/events/index.ts` 中的 `onSystemProxyWarning()` 订阅此事件
- `AppShell` 的 `useSystemProxyWarning()` hook 将其转为全局 warning 通知（Snackbar），提示系统代理可能已过期

## 7.6 Agent 控制事件 — `已实现`

### `agent-control-action` — `已实现`

```ts
type AgentControlActionEvent = {
  eventId: string;
  timestamp: string;
  method: string;
  actionSummary?: string | null;
  ok: boolean;
  errorCode?: string | null;
  durationMs: number;
};
```

触发时机：桌面端完成一次已通过 token、启用状态、权限、参数和审计预检的 Agent 控制请求后发出（包括执行阶段失败）；未授权或预检失败的请求不会广播到 UI。事件不包含请求参数、凭据或 Body。后端同时保留最近 20 条内存事件，供 `get_recent_agent_control_actions` 在渲染器尚未挂载监听器时回放。

前端处理：`useAgentControlEvents()` 先订阅实时事件，再读取回放缓冲区，并按 `eventId` 去重后刷新代理状态、工作区、证书与 Session 查询；删除类操作会同时清除 Session 详情缓存。除 `getStatus` 外，成功与失败均显示全局通知，让用户在全自动模式下仍能看到 Agent 操作。

### `agent-access-grant-requested` — `已实现`

```ts
type AgentAccessGrantRequestedEvent = AgentGrant;
```

触发时机：sidecar 创建了新的 pending 临时授权请求。事件载荷不包含请求 Body、凭据或完整动作参数，只包含能力、动作摘要、范围、客户端、sidecar 实例、动作指纹、过期时间与可用批准选项。重放请求的 `scope` 使用解析后的实际 `host`、`path` 与最终方法。多能力动作可能连续创建多个 grant，每个 grant 对应一个缺失能力。`AppShell` 全局审批宿主收到事件后更新授权列表，并发送系统通知；用户不需要先打开 Settings。

### `agent-access-grant-changed` — `已实现`

```ts
type AgentAccessGrantChangedEvent = AgentGrant;
```

触发时机：授权被批准、拒绝、撤销、执行完成、失败、结果未知或等待超时。审批宿主按 `id` 更新缓存与当前对话框；设置页授权列表可刷新或单条撤销。事件不携带请求参数、响应 Body 或凭据。

### `automation-changed` — `已实现`

```ts
type AutomationChangedEvent = {
  reason: string;
  changeId?: string | null;
  changeIds: string[];
  runtimeGeneration: number;
  scope?: "workspace" | "global" | null;
  workspaceId?: string | null;
  lifecycle?: "persistent" | "ephemeral" | null;
  status?: string | null;
  affectedResources?: Array<{ kind: string; id: string; operation: string }>;
  experimentId?: string | null;
  cleanupState?: string | null;
  timestamp: string;
};
```

触发时机：自动化 apply、验证、回滚、提升、clear、TTL 清理或启动恢复改变自动化资源 / change / 实验状态并成功发布运行时后发出。没有实际 change 的调用（例如 `changeIds=[]`）不广播事件。

前端处理：`useAutomationEvents()` 订阅事件后按资源定向失效 Rewrite、Map、DNS、Script、Breakpoint、Throttle、Agent 设置、审计、change 列表与 change 详情查询。事件载荷不直接合并进规则缓存，因为 workspace 分组与运行时派生元数据必须以命令返回值为准。定向刷新不得清空 Rules 编辑器中的未保存草稿；当前选中资源的版本变化由编辑器自身的脏状态与版本冲突提示处理。

## 8. 前端调用规范

## 8.1 Command Client 约束

- 所有 Command 调用统一走 `services/commands/*`
- 每个命令必须有明确输入输出类型
- 禁止在 UI 组件中直接散落调用 Tauri 底层 API
- 所有错误统一转换为 `AppError`

## 8.2 Event Subscription 约束

- 所有 Event 订阅统一走 `services/events/*`
- 页面卸载时必须释放订阅
- 实时事件进入状态层前先做 schema 校验

## 8.3 缓存与同步策略

- 会话详情按需加载
- `session-upsert` 与 `session-remove` 事件由 `useSessionEvents`（`AppShell` 挂载）以 100ms 间隔批量处理，Zustand 容器状态与 React Query 缓存在同一次批量刷新中同步更新
- 规则、工作区、证书状态可用 Query 缓存
- 长任务进度以事件流为准，不依赖轮询

## 9. 安全约束

- 命令层必须校验文件路径与工作区归属
- 对证书、密钥、导出路径进行白名单校验
- Body 大文件避免一次性加载到内存
- 日志中默认不打印完整敏感 Body
- **Body 解压输出上限（zip bomb 防护）**：捕获路径已将压缩 Body 限制在 `MAX_CAPTURED_BODY_BYTES`（20 MiB，见 `crates/proxy-core/src/lib.rs`），但解压并非体积守恒。`decode_body_bytes`（gzip / deflate / x-gzip / br，含 zlib 失败后的 raw deflate 回退）对**单次调用**的解压输出设 `MAX_DECOMPRESSED_BODY_BYTES = 64 MiB` 上限（`crates/proxy-core/src/http_io/body_decode.rs`）。超限时**不返回部分解压结果**，等同“无法解码”：调用方回退到原始（仍受 20 MiB 约束的）wire bytes，并记录 `body_decode_output_limit_exceeded` 结构化日志（含 `limit` 字段）。恰好等于上限视为解码成功；多段 `Content-Encoding` 逐段解码，每段各自受该上限约束。
- **上游 TLS 校验方案集（`NoOpVerifier`）**：盲通/未开启上游校验时使用的 `NoOpVerifier` 会接受任意证书，但它向对端通告的签名校验方案**不是硬编码清单**，而是委托当前 crypto provider（`default_provider().signature_verification_algorithms.supported_schemes()`，见 `crates/tls-manager/src/client.rs`）。这保证 ClientHello 中通告的方案与运行时真正能校验的方案完全一致：此前手写清单漏掉 `RSA_PSS_SHA512`，会导致只能以该方案握手的对端被本端自己拒绝。provider 不支持的方案（如 ring 下的 ECDSA P-521 / Ed448）仍不通告，属预期行为，需更换 provider 才能覆盖。

## 10. 版本策略

### App Build Info

- `get_app_build_info() -> { version: string; buildNumber: string; versionIdentifier: string; commitHash: string }`
- `version` 来自应用版本号配置，例如 `0.1.0`。
- `buildNumber` 默认由 `apps/desktop/src-tauri/build.rs` 执行 `git rev-list --count HEAD` 生成；CI 可通过 `AIPROXY_BUILD_NUMBER` 覆盖。
- `versionIdentifier` 使用 `version+buildNumber` 格式，例如 `0.1.0+153`，作为软件构建的唯一标识。
- `commitHash` 为构建时的 git commit hash，由 `AIPROXY_GIT_HASH` 注入；未注入时为 `"unknown"`。
- 原生 About 菜单和 Settings > About 都应展示版本号与 Build Number。

### v1

- 覆盖本地桌面必需命令与实时事件
- 覆盖脚本规则配置接口与会话 trace 查询接口

### v2

- 增加插件注册与生命周期 API
- 增加分析面板聚合查询 API

## 11. Insights Commands — `已实现`

这些命令提供基于 SQLite 聚合查询的流量统计分析；当前桌面 `Insights` 页面不调用 `get_insights`，而是直接对当前可见的会话摘要（含仅存在于前端的 HAR 导入、未提交或失败写入的摘要）做前端聚合。`get_insights` 命令保留供其他调用方使用。

### Insights 共享类型

```ts
type HostInsight = {
  host: string;
  requestCount: number;
  errorCount: number;
  avgDurationMs: number;
  p95DurationMs: number;
  totalBytes: number;
};

type StatusCodeDistribution = {
  statusCode: number;
  count: number;
};

type MethodDistribution = {
  method: string;
  count: number;
};

type SlowRequest = {
  sessionId: string;
  url: string;
  method: string;
  statusCode: number;
  durationMs: number;
  sizeBytes: number;
};

type InsightsResult = {
  totalRequests: number;
  totalErrors: number;
  errorRate: number;
  avgDurationMs: number;
  p50DurationMs: number;
  p95DurationMs: number;
  p99DurationMs: number;
  totalBytes: number;
  byHost: HostInsight[];
  byStatusCode: StatusCodeDistribution[];
  byMethod: MethodDistribution[];
  slowRequests: SlowRequest[];
  largestRequests: SlowRequest[];
};
```

### `get_insights`

请求：

```ts
type GetInsightsInput = {
  sessionIds: string[];       // 需要分析的会话 ID 列表
  excludedHosts?: string[];   // 排除的 host 列表
  hostExact?: string;         // 精确匹配的 host
  hostKeyword?: string;       // host 关键词筛选
};
```

响应：

```ts
type GetInsightsOutput = InsightsResult;
```

实现说明：

- 后端通过 `aiproxy-db` 的 `compute_insights()` 函数执行 SQLite 聚合查询（`crates/db/src/insights.rs`）
- 输入以 `sessionIds` 确定查询范围，支持 `excludedHosts` / `hostExact` / `hostKeyword` 进一步过滤
- `byHost` 按 host 分组聚合请求计数、平均/P95 耗时、错误数和总字节数；按请求计数降序，计数并列时按 host 升序作确定性次级键
- `byStatusCode` 统计各状态码出现次数；按次数降序，并列时按状态码升序
- `byMethod` 统计各 HTTP 方法出现次数；按次数降序，并列时按方法升序
- `slowRequests` 按耗时降序返回最慢的请求；总览态（无 host 过滤）取前 20 条（SQL LIMIT 20），聚焦 host（`hostExact` / `hostKeyword`）时不设上限，用于逐条排障；耗时并列时按 `started_at` 降序、`id` 升序作确定性次级键；前端聚合使用相同次级键
- `largestRequests` 按响应字节数降序返回最大的请求；上限规则同 `slowRequests`；字节数并列时的次级键同 `slowRequests`
- `InsightsResult` 包含全局统计：`totalErrors`、`avgDurationMs`、分位数 `p50` / `p95` / `p99`

## 12. Script Rule Commands

- `list_script_rules({ workspaceId }) -> ScriptRule[]`
- `save_script_rule({ input: ScriptRule }) -> ScriptRule`
- `pick_and_read_script_file({ title }) -> { fileName, language, path, sourceCode } | null` — H10（闭合）：脚本文件导入。**后端拥有 OS 文件选择器**——渲染进程只传入本地化的对话框标题（`title`），从不传入路径；Rust 侧驱动 `tauri-plugin-dialog` 弹窗、读取所选文件并返回内容。这彻底消除了「被攻破的渲染进程经 IPC 读任意文件」的原语：渲染进程只能触发弹窗，无法注入路径（选择结果不作为 IPC 输入跨边界）。canonicalize 解析 symlink 防选择后目标被替换。用户取消返回 `null`。
- `list_script_session_trace({ sessionId }) -> ScriptSessionTrace[]`

  `list_script_session_trace` 与 `list_rewrite_session_trace` 使用相同的运行序号排序与 entries 归属规则。

约束：

- 仅支持单文件 `JS / TS`
- 仅支持 `export function onRequest(ctx) {}` 与 `export function onResponse(ctx) {}`
- 运行时不开放文件系统、网络、模块加载、宿主命令执行
- QuickJS heap 限制为 **16MB** 每次脚本执行，超出此限制的脚本将以 `RuntimeError` 结果失败
- 沙箱使用 QuickJS 默认分配器（rquickjs 未启用 `allocator` feature），以确保可靠的内存追踪

## 13. API Collection Commands — 已实现

这些命令由 `Collections` 页面调用，支持保存、分组、编辑和发送 HTTP 请求集合。

### Collection 共享类型

```ts
type ApiCollection = {
  id: string;
  parentId: string | null;
  name: string;
  description: string;
  sortOrder: number;
  createdAt: string;
  updatedAt: string;
};

type ApiCollectionItem = {
  id: string;
  collectionId: string;
  name: string;
  description: string;
  sortOrder: number;
  method: string;
  url: string;
  headers: HeaderEntry[];
  body: string;
  bodyType: "none" | "formdata" | "urlencoded" | "raw";
  rawLanguage: string;
  formData: HeaderEntry[];
  urlEncoded: HeaderEntry[];
  formFiles: FormFileEntry[];  // C3：multipart 附件元数据（renderer 不接触文件内容）
  createdAt: string;
  updatedAt: string;
};
```

### Collection CRUD

- `list_api_collections() -> ApiCollection[]`
- `upsert_api_collection({ id?, parentId?, name, description?, sortOrder? }) -> ApiCollection` — 当 `id` 存在且 `parentId` 改变时会进行 cycle check（拒绝把文件夹移到自己的子级）
- `delete_api_collection({ id }) -> void` — 级联删除子文件夹和请求项
- `move_api_collection({ id, targetParentId, sortOrder }) -> void` — 在树中移动文件夹；`sortOrder` 是新父级下的目标索引，会触发 dense renumber 和 cycle check

### Collection Item CRUD

- `list_api_collection_items({ collectionId }) -> ApiCollectionItem[]`
- `get_api_collection_item({ id }) -> ApiCollectionItem`
- `upsert_api_collection_item({ id?, collectionId, name, description?, method, url, headers, body, bodyType, rawLanguage, formData, urlEncoded, formFiles }) -> ApiCollectionItem`
- `delete_api_collection_item({ id }) -> void`
- `move_api_collection_item({ id, targetCollectionId, sortOrder }) -> void` — 在文件夹之间移动请求项或在同一文件夹内重排，`sortOrder` 是目标列表中的目标索引，触发 dense renumber
- `save_session_to_collection({ sessionId, collectionId, name? }) -> ApiCollectionItem` — 从抓包流量保存

### Batch Execute

- `batch_execute_collection_items({ itemIds, environmentId? }) -> SessionDetail[]` — 顺序执行，自动替换环境变量

## 14. Environment Commands — 已实现

这些命令支持多环境管理和变量替换。环境变量与全局变量均支持 `{{key}}` 语法，在请求发送时自动替换 URL、Headers、Body、FormData 和 URL-encoded 值。

### Environment 共享类型

```ts
type ApiEnvironment = {
  id: string;
  name: string;
  sortOrder: number;
  createdAt: string;
  updatedAt: string;
};

type ApiEnvironmentVariable = {
  id: string;
  environmentId: string;
  key: string;
  value: string;
  enabled: boolean;
  sortOrder: number;
};

type ApiGlobalVariable = {
  id: string;
  key: string;
  value: string;
  enabled: boolean;
  sortOrder: number;
};
```

### Environment CRUD

- `list_api_environments() -> ApiEnvironment[]`
- `upsert_api_environment({ id?, name, sortOrder? }) -> ApiEnvironment`
- `delete_api_environment({ id }) -> void` — 级联删除关联变量

### Environment Variables

- `list_api_environment_variables({ environmentId }) -> ApiEnvironmentVariable[]`
- `set_api_environment_variables({ environmentId, variables }) -> void` — 事务性全量替换

### Global Variables

- `list_api_global_variables() -> ApiGlobalVariable[]`
- `set_api_global_variables({ variables }) -> void` — 事务性全量替换

### 变量作用域

变量解析优先级：环境变量 > 全局变量。未匹配的 `{{key}}` 保持原样，不报错。

## 15. AI Compare Commands — 已实现发布硬化版

这些命令由 `Compare` 页面和 `Settings > AI Model` 调用。当前仅支持 OpenAI-compatible Chat Completions，API Key 存在本地 SQLite 的 `ai_settings` 表中，前端只接收 masked key。Compare 页面生成的 diff payload 默认脱敏，并带有 Body lazy diff、截断和 binary 状态元数据。

> **API Key 存储安全说明**：`api_key` 以明文存储在本地 SQLite `ai_settings` 表中，这是已知的取舍——key 需要以原文发送到用户自配置的 AI endpoint，本地桌面端无法在不引入系统 keychain 依赖的前提下加密存储。命令层已做最小暴露：任何命令 / 事件都不会把完整 key 传给前端，`get_ai_settings` 只返回 `hasApiKey` 与 `mask_api_key()` 生成的 `maskedApiKey`，日志也不记录完整 key。

### AI 共享类型

```ts
type AiProviderType = "openai-compatible";

type AiSettingsPublic = {
  provider: AiProviderType;
  baseUrl: string;
  model: string;
  hasApiKey: boolean;
  maskedApiKey?: string;
  temperature: number;
  timeoutMs: number;
  updatedAt?: string;
};

type SaveAiSettingsInput = {
  provider: AiProviderType;
  baseUrl: string;
  model: string;
  apiKey?: string;
  clearApiKey?: boolean;
  temperature: number;
  timeoutMs: number;
};

type SessionDiffChangeKind = "added" | "changed" | "removed" | "unchanged";

type SessionDiffEntry = {
  path: string;
  kind: SessionDiffChangeKind;
  before?: string;
  after?: string;
};

type SessionDiffSection = {
  key: string;
  title: string;
  added: number;
  removed: number;
  changed: number;
  unchanged: number;
  entries: SessionDiffEntry[];
  canExpand?: boolean;
  note?: string;
  totalEntries?: number;
  truncated?: boolean;
  truncationReason?: string;
};
```

`SessionDiffSection` 元数据约定：

- `canExpand`：该 section 可在 UI 中按需展开计算更多上下文，目前主要用于 Body lazy diff。
- `totalEntries`：完整 bounded diff 发现的 entry 数，可能大于当前 `entries.length`。
- `truncated` / `truncationReason`：当前 entries 被上限或 size guard 截断 / 跳过时必须提供可展示原因。
- binary / non-text body 通过 Body section 的 `note` 和 `body.text` metadata entry 表达，不应显示成 “No body captured”。

### AI Settings

- `get_ai_settings() -> AiSettingsPublic`
- `save_ai_settings(input: SaveAiSettingsInput) -> AiSettingsPublic` — 空 `apiKey` 保留旧 key，`clearApiKey` 显式清除 key
- `test_ai_connection() -> { ok: boolean; message: string }`

### AI Diff Summary

- `summarize_session_diff({ payload, language }) -> { summary, model, provider, createdAt }`
- `payload` 为前端生成的 `SessionDiffPayload`，默认已脱敏；后端不读取 session 原始内容，不记录 API Key。
- 脱敏覆盖范围（P1-3）：除按名称命中的 Header / Query / Body 字段外，`left` / `right` 的 `url`、`label` 以及 Summary 的 `URL` 行会按 URL 语义遮蔽敏感 query 参数值（`token`、`access_token`、`code`、`signature`、`sig`、`X-Amz-Signature` 等，大小写不敏感、按参数名精确匹配）与 `user:password@` 形式的凭据；其余参数与 URL 编码保持原样，便于用户在 Preview 中核对。
- 脱敏在前端本地完成，Preview 与真正发送给模型提供方的 payload 完全一致。
- 后端对序列化后的 payload 有大小上限；超过上限时返回 `AI_PAYLOAD_TOO_LARGE`，用户可关闭 Body context 或选择更小的 sessions。
- `language` 当前为 `en | zh-CN`，用于约束模型输出语言。

## 16. 实现建议

- 所有接口 DTO 维护在 `packages/shared-types/`，按业务域拆分文件，`index.ts` 仅做 barrel re-export
- 用 Zod 或等价 schema 在前端做运行时校验
- Rust 端 Tauri Command Handler 按业务域拆分到 `apps/desktop/src-tauri/src/commands/<domain>.rs`，`commands/mod.rs` 仅做 `mod` 声明和 `pub use` 汇聚；新增命令必须归位到对应业务域文件，不允许写回 `mod.rs` 或 `main.rs`
- 前端命令客户端按业务域拆分到 `apps/desktop/src/services/commands/<domain>.ts`，基础设施（`invokeCommand` 等）放在 `runtime.ts`，`index.ts` 仅做 barrel re-export
- 三层（Rust 命令、前端命令客户端、共享类型）的业务域模块文件名必须保持一一对应，新增业务域需同步建立同名模块
- 事件名保持稳定，避免在 UI 中硬编码字符串分散出现
