# AIProxy Architecture

## 1. 文档信息

- 产品代号：`AIProxy`
- 文档类型：系统架构文档
- 当前阶段：`P3 持续改进完成 / 实现同步`
- 文档状态：`Living Spec v1.3`
- 配套需求文档：`docs/PRD.md`
- 配套接口文档：`docs/API_SPEC.md`
- 配套设计文档：`docs/UI_GUIDELINES.md`
- 配套工程规范：`docs/ENGINEERING_GUIDELINES.md`
- 配套页面蓝图：`docs/PAGE_BLUEPRINTS.md`

## 2. 架构目标

### 2.1 目标

- 构建跨平台桌面代理工具的稳定基础架构
- 明确 UI 层、桌面壳层、核心代理层、存储层边界
- 保证后续 AI 可以按模块、按文档、按类型安全迭代
- 支持从 MVP 演进到插件化和脚本化规则体系

### 2.2 架构原则

- **双文档驱动**：结构性改动先核对 `docs/PRD.md` 与 `docs/ARCHITECTURE.md`。需求或架构变化时先更新对应章节，其他改动按[文档同步规则](ENGINEERING_GUIDELINES.md#10-文档要求)处理。
- **强类型优先**：前端与桌面命令层使用 TypeScript，核心代理层使用 Rust
- **单一职责**：每个模块只解决单一问题，控制文件复杂度
- **可替换性**：规则引擎、导出器、存储层均可独立演进
- **AI 友好**：目录分层、命名稳定、边界清晰、测试可定位
- **工程规范前置**：代码实现默认遵循 `docs/ENGINEERING_GUIDELINES.md`

## 3. 技术选型

## 3.1 总体选型

- 桌面框架：`Tauri 2`
- 前端框架：`React 19`
- 前端语言：`TypeScript`
- 构建工具：`Vite`
- UI 框架：`Material UI (MUI)`
- 状态管理：`Zustand`
- 服务端状态：`TanStack Query`
- 路由：`React Router`
- 代理核心：`Rust`
- 本地数据库：`SQLite`
- E2E 测试目标为 `Playwright`，当前仓库未配置对应测试入口
- 前端单测：`Vitest + Testing Library`
- Rust 测试：`cargo test` + `proptest`（属性测试）

## 3.2 选型原因

### Tauri 2

- 适合跨平台桌面工具
- 资源占用低于 Electron
- 与 Rust 生态结合紧密，适合底层网络代理能力

### React + TypeScript

- 生态成熟，组件化与状态管理方案稳定
- 强类型约束利于 AI 生成与重构
- Material Design 生态完善，适合快速建立设计系统

### Rust

- 适合实现高性能代理、TLS、中间人证书与并发 IO
- 内存安全与跨平台一致性较强
- 能把网络核心与 UI 彻底解耦

### SQLite

- 本地桌面应用零运维
- 适合代理预设（底层兼容 workspace 模型）、会话元数据、规则与配置存储
- 对 AI 设计 schema 与迁移极其友好

## 4. 系统上下文

```mermaid
flowchart LR
    A[用户] --> B[AIProxy Desktop UI]
    B --> C[Tauri Command Layer]
    C --> D[Proxy Core]
    C --> E[Proxy Preset Service]
    C --> F[Rule Engine]
    Note: 运行时 manager 保留内存快照，启动时从 SQLite 恢复，写入时同步持久化
    C --> G[Certificate Service]
    C --> H[Export Service]
    C --> PB[aiproxy-protobuf 共享解码器]
    D --> I[(SQLite)]
    E --> I
    F --> I
    G --> J[本地证书存储]
    H --> K[HAR / cURL / JSON 文件]
    L[浏览器 / App / 系统流量] --> D
    M[手机 / iOS / Android / HarmonyOS] --> D
    D --> N[目标服务器]
    O[Codex / Claude Code / Cursor / Google Antigravity / DeepSeek Harness] -->|MCP stdio| P[aiproxy-mcp sidecar]
    P -->|read-only SQL / body range| I
    P --> PB
    P --> Q[agent-access.json / agent-audit.jsonl]
    P -->|local IPC| R[desktop Agent control]
    R -->|bounded log allowlist| S[AIProxy app logs / audit metadata]
```

`aiproxy-protobuf` 是桌面命令与 MCP 共用的纯 Rust 解码/投影/覆盖计算库，不直接访问数据库或文件系统。描述符集与 `(session_id, part)` 类型绑定保存在 SQLite，由桌面命令写入、MCP 只读；MCP 与桌面都只对有界读取的已完成会话正文调用同一解码入口。

## 5. 分层架构

### 5.1 表现层（Presentation Layer）

负责：

- 页面布局与导航
- 会话列表与详情展示
- 规则配置交互
- 用户输入校验与反馈
- 国际化文案解析、语言偏好存储与系统语言跟随
- 外观主题解析、主题偏好存储与系统主题跟随

技术：

- React
- MUI
- Zustand
- TanStack Query

国际化约束：

- 前端通过 `I18nProvider` 统一提供文案解析能力
- `Settings` 页面管理应用级语言偏好：`system | zh-CN | en`
- `Settings` 页面管理应用级主题偏好：`system | light | dark`
- 翻译资源由前端静态消息表提供，不依赖远程拉取
- `system` 偏好通过 `navigator.languages / navigator.language` 解析生效语言
- `system` 主题偏好通过 `prefers-color-scheme` 解析最终主题
- 未命中支持语言时统一回退到 `en`

### 5.1.1 前端国际化子层

职责：

- 维护受支持语言列表与回退策略
- 管理翻译资源、插值与 key 类型约束
- 同步 `document.documentElement.lang`
- 为组件树提供 `t()`、当前语言和偏好设置能力
- 为组件树提供当前主题与主题偏好设置能力

设计要求：

- 用户可见文案禁止直接硬编码在页面组件中
- 消息资源按领域分组，避免单一超大字典文件
- 动态文案优先使用插值参数，避免业务组件内自行拼接多语言字符串

### Rust 侧 i18n（菜单）

`src-tauri/locales/{en,zh-CN}.yml` 由 `rust-i18n` 编译期嵌入；目前唯一消费方是原生菜单（`menu.rs`）。`sys-locale` 用于启动期在 Rust 侧解析 `system` 偏好。与前端 TS i18n 目录独立维护（跨语言不共享，业界常态）。

### 5.2 桌面接入层（Desktop Integration Layer）

负责：

- 封装前端到 Rust 的命令调用
- 管理系统代理、文件系统、证书安装入口
- 处理原生权限与平台差异

平台差异处理：

- 系统代理：Windows（注册表）、macOS（networksetup）、Linux（gsettings/kwriteconfig6）
- 证书信任检测：Windows（Powerhell/Cert store）、macOS（security verify-cert）、Linux（系统 CA 目录扫描）
- 证书安装器：Windows（rundll32）、macOS（Keychain Access）、Linux（xdg-open）

技术：

- Tauri commands
- Tauri events

CSP 策略：

- `tauri.conf.json` 配置独立的 `csp`（生产）和 `devCsp`（开发）策略
- 生产 CSP 限制 script/style 仅 `self` 来源，style 额外允许 `unsafe-inline`（MUI 依赖）
- 开发 CSP 额外允许 `localhost:1420`（Vite HMR 热更新）

### 5.3 领域服务层（Domain Services）

负责：

- 代理生命周期管理
- 请求/响应捕获
- 规则匹配与执行
- 会话持久化
- 弱网控制
- 导出能力

技术：

- Rust crates

### 5.4 基础设施层（Infrastructure）

负责：

- SQLite 持久化
- 文件读写
- 本地证书与配置文件管理
- 日志与错误上报

## 6. 核心模块设计

## 6.1 `proxy-core`

职责：

- 实现 HTTP / HTTPS / WebSocket 代理主流程
- 接管请求转发、响应返回与中间事件
- 对接断点、规则引擎、节流与会话记录
- 提供根 CA 证书下载端点 `GET /aiproxy-ca.crt`，供手机端扫码下载
- 默认绑定到 `0.0.0.0`（所有网络接口），支持局域网设备连接
- 内建 `BreakpointManager`，在请求转发前和响应返回前支持断点拦截与暂停 — `已实现`
- 内建 `DnsManager`，在代理管道的 5 个连接路径中提供 DNS 覆盖能力 — `已实现`
- 内建 `RewriteManager`，支持 Header / Query / Body / Redirect 改写，并记录会话级 rewrite trace — `已实现`
- 内建 `ScriptManager` + `aiproxy-rule-engine`，支持 JS/TS 单文件脚本在请求/响应阶段参与运行时处理 — `已实现`
- 内建 `WsConnectionRegistry`（全局 OnceLock），追踪活跃 WebSocket 连接并支持消息注入（重放） — `已实现`
- `http_proxy.rs`：统一 hyper Service 处理器（`HttpProxyService`），纯 HTTP 和 MITM 两条路径共用同一请求管线。根据 `ConnectionMode` enum（`PlainHttp` / `MitmHttps`）区分纯 HTTP 和 MITM HTTPS 场景。`ConnectionContext` 存储连接级状态（TLS 元数据为 `MitmHttps` 变体字段），per-request timing 由 `HttpProxyService::call` 独立生成，避免 keep-alive 污染。
- `ws_upgrade.rs`：WebSocket upgrade 处理模块，负责上游 101/非 101 响应解析、错误 session 构造、WS registry 注册和 relay task 建立。
- `upstream.rs`：上游 HTTP 请求转发模块，负责 hyper upstream request、response body 读取、捕获体限制和大 body spool helper。
- `connect.rs`：CONNECT 处理模块，负责 blind TCP relay、MITM TLS accept、CONNECT/WSS 相关 response head 读取。
- `connection.rs`：`ConnectionContext` 结构体 + `ConnectionMode` enum，定义纯 HTTP / MITM 两条路径的连接级共享状态。
- `upstream_proxy.rs`：上游（链式）代理模块。所有出站连接统一经由 `dial_target()` 拨号，返回一条「能到达目标」的字节流；未配置或命中绕行规则时直连，否则按 HTTP CONNECT / HTTPS（先与代理做 TLS 再 CONNECT）/ SOCKS5（RFC 1928 + 1929 认证）协商隧道。三个出站点（`connect.rs` 盲转发、`timing_connector.rs` HTTP/MITM 转发、`ws_upgrade.rs` WebSocket 上游）共用该抽象，因此 TLS 拦截、h1/h2 选择、timing 采集与连接池均无需感知代理链。
- `ssl_proxying.rs`：逐域名的 SSL 代理（TLS 解密）策略。`server.rs` 在处理 CONNECT 时调用 `should_intercept()` 决定该连接走 MITM 还是盲转发：`exclude` 优先于 `include`，每条规则带独立开关，`includeEnabled` 关闭表示「解密所有未被排除的域名」，开启则为白名单（仅解密 include 中已启用的条目）。这是为证书绑定（SSL Pinning）客户端准备的——它们会拒绝我们的证书，而握手失败会直接断开连接，因此拦截这类域名不只是抓不到明文，而是会让 App 不可用；排除后走盲转发即可保持其正常工作。推荐排除表来自 `packages/shared-types/src/ssl-proxying-defaults.json`，由 Rust 编译期加载，前端回退共用同一文件；缺字段反序列化必须回退到“排除开启 + 推荐表”，不得 fail-open。
- `encrypted_tunnel.rs`：Encrypted 隧道采集与上报。`SslProxyingConfig::decision()` 把 CONNECT 分为 `Intercept / Excluded / IncludeMiss`，只有 `IncludeMiss`（Include 总开关开启、未命中启用规则，且不在 `sslBlindHosts`、未关闭全局 SSL）会创建 per-connection 的 `EncryptedTunnelSummary`。拨号前上报 `active`，拨号成功补 `connectMs`，转发期间按 1 秒节流合并双向字节，结束/空闲/错误/停止时上报终态；通道满时 progress 可丢弃，终态使用 awaited send 保证送达。该采集与既有 CONNECT 失败会话诊断并行，不复用会话 ID，也不进入普通请求计数、Insights、HAR 导出或 MCP 会话检索。
- `host_pattern.rs`：域名模式匹配的共用实现（精确域名 / `*.example.com` 后缀 / CIDR / `*`），由上游代理绕行列表与 SSL 代理 include/exclude 列表共同使用。
- `http_io.rs`：HTTP I/O 工具模块，含 `OwnedPrefixedStream`（首包回注 + WS relay）、`read_header_only()` 返回的 consumed/leftover 字节通过该工具回注给后续 IO。
- `upstream_pool.rs`：协议感知的上游连接池，按 `(scheme, host, port, dns_override_ip)` 键复用连接。HTTP/2 连接通过可克隆 sender 多路复用；HTTP/1.1 在每个 key 下维护有界连接集合，每条连接通过独占 lease 保证请求字节不交错，新建连接先为创建方取得 lease 再发布到池中并唤醒等待者；忙连接会扩容拨号，达到上限后通过 `Notify` 排队并受独立等待超时约束。通过 `watch::Receiver` 通道实现雷鸣群体（thundering herd）防护；扩容拨号使用取消安全的 RAII 配额 guard，避免 future 取消后永久占用容量。池内建空闲连接驱逐定时器、driver 关闭驱逐和失败驱逐；h1 连接在超时/错误/显式关闭时会同步标记关闭并 abort driver。工作区的 HTTP/2 开关决定上游 TLS 是否通告 h2，ALPN 协商结果直接决定 h2 或 h1 连接类型，避免 h1 fallback 后重复拨号。
- `timeouts.rs`：代理生命周期超时矩阵的唯一定义点。所有客户端读取、上游请求、隧道、断点等待、WebSocket 和响应体空闲超时都通过 `TimeoutKind` 集中声明；测试 override 也收敛到同一模块，避免生产常量散落和字符串化配置漂移。
- `forward_request()` 使用 `hyper` 替代 `reqwest`，通过自定义 `TimingConnector` 采集全部 7 个 timing 阶段（dns / connect / tls / request_send / waiting / response_read / total） — `已实现`
- `send_direct_request()` / `send_direct_request_bytes()`（Compose）使用 hyper 直连发送，仅提供部分 timing 阶段（totalMs / waitingMs / responseReadMs）

网络接口枚举实现机制：

- `get_local_ip_addresses()` 提供跨平台的局域网 IP 地址列表，用于手机端代理配置和证书下载 URL
- Unix（macOS/Linux）：通过 `libc::getifaddrs()` 遍历网络接口，过滤 AF_INET + UP + 非 LOOPBACK，按接口名和 IP 子网评分排序（物理接口优先，虚拟/隧道接口降权）
- Windows：通过 PowerShell `Get-NetIPAddress` 枚举 IPv4 地址（`AddressState -eq 'Preferred'`），同样按接口名和 IP 子网评分排序
- 共享的 UDP socket probe 作为补充探测手段，确保首选出口 IP 被包含在结果中
- `libc` 依赖仅限 Unix 目标平台（`[target.'cfg(unix)'.dependencies]`），Windows 编译不引入
- 平台特定代码通过 `#[cfg(unix)]` / `#[cfg(windows)]` 的 `#[path] mod platform` 分别委托给 `types_unix.rs` 和 `types_windows.rs`

DNS 覆盖实现机制：

- `DnsManager` 管理运行时 DNS 映射规则列表，按 workspace 隔离
- `resolve_dns_override()` 在连接上游前查询匹配的已启用规则，按优先级降序取第一个命中规则
- HTTP/HTTPS 转发路径（hyper `TimingConnector`）：连接时使用覆盖 IP，保留原始 Host header 与 TLS SNI hostname
- TCP 直连路径（blind tunnel、WebSocket）：将 `TcpStream::connect` 目标替换为覆盖 IP
- TLS SNI 始终使用原始 hostname，不受 DNS 覆盖影响
- `send_direct_request`（Compose）不应用 DNS 覆盖，保持直接请求语义

Rewrite 规则实现机制：

- `RewriteManager` 管理运行时 Rewrite 规则列表，按 workspace 隔离
- 规则匹配条件包括 URL Pattern、HTTP Method、Stage、Enabled、Priority
- 请求阶段支持 Header、Query、Body、Redirect 改写
- 响应阶段支持 Header、Body 改写；Query 与 Redirect 在 UI 层做无效组合保护
- 命中的 Rewrite 会生成 `RewriteTrace`，包含 rule id/name、rewrite type、stage、outcome、duration、before/after entries
- Rewrite trace 通过 `rewrite_runs / rewrite_run_entries` 落库，并在 Session Inspector 的 `Automation` 标签页懒加载展示
- 响应体超过捕获限制时跳过响应改写，避免大文件热路径带来性能风险

脚本化规则实现机制：

- `aiproxy-rule-engine` 负责脚本规则模型、TS 转译、导出校验、QuickJS 沙箱执行与 trace 结构定义
- 保存规则时完成 `TypeScript -> JavaScript` 转译与 `onRequest / onResponse` 导出检查，运行时不再做热路径转译
- 请求链执行顺序：`Rewrite -> Map -> Script(onRequest) -> Breakpoint -> Throttle -> Upstream`
- 响应链执行顺序：`Upstream/Local Response -> Response Rewrite -> Script(onResponse) -> Breakpoint -> Throttle -> Client`
- `Map Local` 命中后跳过 `onRequest`，但仍执行 `onResponse`
- 脚本运行默认 `fail-open`，异常、超时或结果非法只记录 trace，不中断正常代理链
- 脚本日志与提取结果通过 `script_runs / script_run_entries` 落库，并在 Session Inspector 的 `Automation` 标签页懒加载展示
- `Automation` 标签页同时展示 Rewrite trace 与 Script trace；Rewrite trace 优先展示结构化 diff，Script trace 展示日志、提取结果和错误

QuickJS 沙箱资源限制：

- 每次脚本执行 heap 上限 16MB、GC 阈值 8MB、执行超时 500ms
- `rquickjs` 不启用 `allocator` feature，使用 QuickJS 默认分配器以确保内存追踪可靠
- 超限行为与脚本异常一致：fail-open，仅记录 trace 不中断代理链

断点实现机制：

- `BreakpointManager` 管理运行时断点规则列表和暂停中的请求映射
- 代理管道在每个连接的 tokio task 中，于 `forward_request` 前和构建 hyper Response 前各插入拦截检查
- 匹配规则时创建 `oneshot` 通道，代理 task await 接收端；前端通过 `resolve_breakpoint` 命令发送决策到发送端
- 支持三种决策：Forward（放行，可选修改 headers/body/query params）、Drop（丢弃连接）、Mock（在请求阶段直接返回用户构造的响应）
- 支持 Query 参数修改（`modifiedRequestQueryParams`）和响应状态码修改（`modifiedResponseStatusCode`）
- `cancel_for_rules` 方法支持规则级别的取消：当断点规则被禁用或删除时，对应的 pending 请求自动放行而非硬错误
- 事件推送通过框架无关的 `BreakpointEventEmitter` 回调实现，Tauri 层封装 `app_handle.emit()`

WebSocket 注入（重放）实现机制：

- `WsConnectionRegistry` 使用全局 `OnceLock<Mutex<HashMap<String, WsConnectionEntry>>>` 追踪所有活跃 WebSocket 连接，以 `session_id` 为键
- 每个 WS 升级建立中继时，创建容量 64 的有界 `mpsc::channel`（`WS_INJECT_CHANNEL_CAPACITY`），将发送端注册到 Registry，接收端传入 `relay_websocket_frames()`；队列满时返回明确错误而非无限排队
- 中继循环使用三路 `tokio::select!`：客户端帧、上游帧、注入通道帧
- 前端通过 `inject_ws_message` 命令将帧发送到 Registry，Registry 通过 channel 转交中继任务
- 注入帧遵循 RFC 6455 掩码规则：发往上游使用掩码（proxy as client），发往客户端不使用掩码（proxy as server）
- 中继结束时自动 `mark_closed` → `unregister`，并通过事件通知前端连接已关闭

输入：

- 来自客户端的网络请求（本机或局域网设备）
- 来自当前激活代理预设的代理配置（底层仍沿用 workspace 标识）

输出：

- 实时会话事件
- 请求/响应对象
- 错误与状态事件
- 根证书 PEM 文件（通过内建 HTTP 端点）

## 6.2 `tls-manager`

职责：

- 生成根证书与中间证书
- 维护本地证书目录
- 检测平台信任状态（Windows / macOS / Linux）
- 为 HTTPS 解密提供签发能力
- 提供客户端 TLS 配置（`client` 模块）：统一管理代理上游连接的 no-op 证书验证器和 dangerous TLS connector，支持 ALPN 参数化

平台信任检测实现：

- Windows：通过 PowerShell 查询 `Cert:\CurrentUser\Root` 和 `Cert:\LocalMachine\Root`
- macOS：通过 `/usr/bin/security verify-cert` 检查
- Linux：扫描 `/usr/local/share/ca-certificates/`（Debian/Ubuntu）和 `/etc/pki/ca-trust/source/anchors/`（RHEL/Fedora），通过 SHA-1 fingerprint 比对

动态站点证书携带 Authority Key Identifier（AKI），指向签发根 CA 的密钥标识，供严格 X.509 证书链校验使用。直接签发与 SNI 解析器签发采用相同设置。

TLS 证书缓存机制：

- `CertStorage::host_cache` 使用 LRU 缓存（容量 512）存储已签发的 host 证书，避免每次 TLS 握手重复签发
- Host 证书在首次 TLS 握手时签发并缓存，当缓存达到容量上限时按 LRU 策略淘汰最久未使用的条目
- LRU 容量上限同时起到内存占用的硬边界作用，防止长运行时因大量不同 host 而无限膨胀

## 6.3 会话持久化与运行时缓存

职责：

- `crates/db` 负责 SQLite schema、会话 summary/detail row、查询、批量写入、trace 落库与 Insights 聚合查询
- `crates/db/src/error.rs` 定义 `DbError`，DB 公共 API 返回 `Result<T, DbError>`；Tauri command 边界负责显式转换为 `app_error()` JSON 错误载荷
- `apps/desktop/src-tauri/src/bootstrap/repository.rs` 负责 Tauri 运行时到 DB/body store 的访问边界
- `apps/desktop/src-tauri/src/bootstrap/cache.rs` 负责最近会话 summary/detail 的内存缓存，供 `Inspector` 快速读取
- `apps/desktop/src-tauri/src/bootstrap/encrypted_tunnels.rs` 负责 Encrypted 隧道的运行时快照缓存：按连接 ID 去重、按 `startedAt` 稳定排序、上限 5000 条；到达上限时优先回收最早结束的连接，只有全部仍活跃时才回收最早开始的连接，并通过 `encrypted-tunnels-removed` 通知前端同步移除。清空会话时同时清空隧道并记录 RFC 3339 cutoff，早于 cutoff 的延迟事件被丢弃；清空失败会随 `sessions-restored` 一起恢复。代理停止后仍处于 `active` 的记录标记为 `interrupted`，保留已转发字节
- 大体积请求/响应内容通过 body store 按策略落盘，Session detail payload 保持轻量，body/raw 内容按需补丁加载
- `compute_insights()` 基于 SQLite 对会话数据按 host / status code / method 分组统计，支持平均/P95 耗时、错误率、慢请求排名等指标，是 `get_insights` 命令的聚合实现。桌面 Insights 页面当前直接对当前可见的会话摘要做前端聚合（约 150ms 节流），以保证与列表一致并覆盖仅存在于前端的 HAR 导入、未提交/失败写入的摘要，不再调用 `get_insights`
- **版本化 schema 迁移**：`PRAGMA user_version` 是数据库 schema 版本（`CURRENT_SCHEMA_VERSION = 1`）。版本 0 表示历史未版本化库或新库，执行冻结的 0→1 历史基线（建表与时间线索引、幂等加列、重复数据清理与唯一索引、规则 trace 外键重建、完成记录回填），全部成功后写入 1；基线步骤各自独立提交、不承诺整体回滚，失败保持版本 0 以便重开继续。1→N 迁移由运行器逐版本在单个事务内执行数据变更与版本号更新，任一步失败回滚该版本；新库一次打开会先完成基线再继续应用所有待迁移版本。可写打开在启用 WAL 或执行任何 DDL 前拒绝 `user_version > CURRENT_SCHEMA_VERSION`（`DbError::SchemaTooNew` / MCP `SCHEMA_TOO_NEW`），绝不修改未来版本库；只读 MCP 不因版本较新拒绝打开，继续逐项能力探测并报告版本与 `schemaNewer`，缺失当前工具需要的表/列仍按 `SCHEMA_INCOMPATIBLE` 处理
- 会话失败原因以 `session_summaries.failure_origin`、`session_summaries.failure_kind` 与 `session_details.failure_message` 三个可空列持久化；这些历史列与索引冻结在 0→1 基线中（幂等加列与建索引），历史会话保持 `NULL`，由 `aiproxy-db` 读取时降级为不返回 `failure`；后续 schema 变更只能通过递增 `CURRENT_SCHEMA_VERSION` 与 1→N 迁移加入。`failure.kind` 在 proxy-core 的 `ProxyError` / `UpstreamFailureKind` 中于格式化错误文本前分类，避免只剩不可检索的字符串
- 客户端 TLS 握手失败与盲转发 CONNECT 失败生成状态码 `0` 的连接失败会话，同一 host 10 秒内最多一条；499 区分客户端主动断开（`client_closed`）与内部兜底（`proxy_internal`）
- **权威完成记录**：`session_completions` 以会话 ID 记录单调完成序号（`sequence`）。只有某会话的终态详情 `session_details` 与完成记录在同一 SQLite 事务提交成功后，桌面层才会为该会话发出 `session-completed` 事件；普通 `session-upsert`、摘要缓存更新或单条落库失败不产生该信号。Agent 侧水位搜索、等待与 Protobuf 解码共用这一判定，不把 `finished_at` 非空当作完成。
- **正文可用性元数据**：`session_details` 新增可空 `request_body_state` / `response_body_state`（`empty` / `present` / `dropped`）。终态详情与 `capture_budget::degrade_terminal_detail` 按方向记录；`capture_budget` 因预算清空正文引用时写入 `dropped`。捕获正文引用 `request_body_ref` / `response_body_ref` 内新增可选 `body_layer_source`（`decoded` / `identity` / `undecoded` / `unknown`），只记录可证实的字节层来源，不改变现有正文构建或 `decode_body_bytes` 结果
- **Protobuf 存储**：`protobuf_descriptor_sets` 全局保存描述符原始字节、`sha256`（唯一）、名称、文件名、大小与导入时间；`protobuf_session_bindings` 以 `(session_id, part)` 为主键保存会话级确认，外键随会话清理，并记录描述符 SHA-256、消息类型、可选 service / method 与确认时间。`crates/db/src/protobuf.rs` 提供 CRUD 与 `SchemaCapabilities.protobuf_descriptors` 能力探测（旧库只读打开为 `false`）。删除描述符集时外键级联清除引用它的绑定

批量持久化机制：

- 当前桌面 collector task 每批最多收集 50 个会话快照。桌面复用一次数据库锁，逐条提交会话摘要和详情，各类规则 trace 分别提交。独立抓包已在同一事务写入运行归属、会话与规则证据，见 `capture_runs`。[WP-05B 已冻结的设计](WP-05B_CONSISTENT_COMMIT_DESIGN.md#3-已冻结的设计)由 `aiproxy-db` 编排单个外层事务和逐槽位保存点，`capture-store` 负责转换与结果映射。[生产实现](TECH_DEBT_PLAN.md)尚未批准。
- Tauri async 路径通过 `spawn_blocking` 执行 SQLite 写入，避免阻塞 async runtime
- 新增持久化能力必须落在 `Repository`，`AppState` 只做编排与 API 委托
- 列表查询必须传播 prepare/query/row decode 错误，真实空数据才返回 `Ok(vec![])`

## 6.4 `rule-engine`

职责：

- `aiproxy-rule-engine` 只负责脚本规则模型、TypeScript 转译、导出校验、QuickJS 沙箱执行与 script trace 结构
- 模块结构：`types.rs` 保存脚本规则和 trace 类型；`compile.rs` 处理 TS 转译与导出校验；`execute.rs` 处理 QuickJS 沙箱执行；`js_bridge.rs` 构建 JS host bridge；`lib.rs` 负责 re-export 与测试
- Breakpoint、Rewrite、Map、DNS、Throttle 的运行时匹配与动作执行位于 `proxy-core/src/rules/` 以及对应 manager 中
- 文档中提到“规则引擎”时需区分：
  - crate `aiproxy-rule-engine`：脚本沙箱与脚本类型
  - proxy-core rules pipeline：代理热路径中的规则匹配、执行与 trace

## 6.5 弱网控制

职责：

- 根据带宽、延迟、丢包配置影响请求或响应链路
- 支持全局 Profile 启用、关闭与预设切换
- 支持按 URL / Host / Method / Stage 命中的 Throttling Rule
- 生成 Session 级 Throttling Trace，用于解释延迟、传输耗时与丢包结果
- 维护运行期统计：命中请求数、丢包数、累计 request / response delay
- 运行时实现位于 `proxy-core/src/rules/throttle.rs`，DB 与命令层分别位于 `crates/db` 和 `apps/desktop/src-tauri/src/commands/throttling.rs`
- MCP 全局预设复用桌面命令的持久化和发布路径。MCP 接口规则保存在 `ThrottleManager` 的有界内存集合，按单调时钟过期，在 Rewrite / Map 修改请求前匹配原始接口，并复用相同的延迟、带宽、丢包和 trace 管线
- 桌面端通过同一 `ThrottleManager` 查询当前工作区的有效 Agent 接口规则，并按规则 ID、工作区或全部工作区原子停止。撤权与 MCP 接口规则发布串行，回执读出全部工作区的有效数量，规则继续由本地入口停止或按时到期

## 6.6 导入导出

职责：

- 导出 `HAR`
- 导出 `cURL`
- 导出自定义 JSON 会话包
- 当前导出内容主要由前端纯函数生成，再通过 `save_text_file` / `save_media_file` 写入本地文件
- HAR 导入通过 Tauri 文件读取命令进入前端解析与会话转换流程
- 已删除旧的空壳 `exporter` crate；后续只有当导出逻辑具备跨端复用价值和独立测试面时，才允许重新抽出 Rust crate
- Protobuf / gRPC 的 HAR 解码扩展由前端 `session-export.helpers.ts` 显式开启（默认关闭），经 `decode_session_protobuf` 只对已确认绑定的已完成会话解码，写入 `_aiproxy.protobuf`（默认 `redacted-text` 投影、类型 / 描述符摘要、帧或错误占位、`termination`、`bodyCoverage` 与可见字段 / schema 比较范围）；原始 `postData` / `content` 表示不变。批量解码有界并发、共享预算并支持取消；解码失败只记录错误字段，不使导出失败，部分结果带 `partial` / 覆盖原因。会话快照同理只带已确认的 `protobuf` 扩展，cURL 导出保持现状

## 6.7 `mcp-server` 与 Agent Access

职责：

- 通过 `aiproxy-mcp` stdio sidecar 向 Codex、Claude Code、Cursor、Google Antigravity 与 DeepSeek Harness 提供 [MCP 工具](API_SPEC.md#mcp-stdio-tool-contract)。桌面工具注册与独立模式的 `HEADLESS_TOOLS` 白名单见 [server.rs](../crates/mcp-server/src/server.rs)。
- 复用 `aiproxy-db` 的会话检索、详情、Body、WebSocket、Insights 与规则 trace 查询
- 在 sidecar 内强制执行 Agent Access 权限、统一脱敏、字段提取、返回上限、cursor 分页与审计
- 新增共享 crate `aiproxy-agent-control`，定义本地控制协议 v4、请求/响应信封、操作 DTO、临时授权模型、权限、错误码和描述文件格式
- Patch 的创建、续期、等待验证由桌面进程内的 `SessionPatchService` 执行，共用现有数据库、运行时快照及自动化变更锁。MCP 负责参数解析、按权限定位可见字段与输出脱敏。已发布的 Patch 及其证据以桌面端保存的 `changeId` 为索引，MCP 重连后可以继续验证。尚未应用的计划句柄仅保存在当前 sidecar 内存中。
- 桌面端 `agent_control` 模块启动本地控制服务，复用现有代理、证书、工作区与 Session 内部实现；不复制业务逻辑
- sidecar 与桌面端双重校验 Agent Access 启用状态、权限分组、token、参数、短期授权与审计可写性；写操作串行执行并设置 60 秒超时
- 控制权限分为旧控制组（抓包、系统代理、证书、Session 删除、重放、legacy 临时规则）与默认关闭的自动化组（`manageAutomation`、`manageUserAutomation`、`manageScripts`、`manageCrossHostMappings`、`manageProxiedVerification`、`manageGlobalAutomation`）；旧 `manageRules` 不推导任何新权限
- 每项能力在 UI 中统一映射为 `禁止 / 请求时询问 / 始终允许`。`请求时询问` 由 `grantRequestPolicy=ask` 表示；高风险能力默认 `deny`，从禁止进入询问或始终允许都需要高风险二次确认
- 临时授权由桌面端 `agent_grants` 模块保存到 `<data-dir>/agent-grants.json`，只对当前桌面进程有效。授权绑定 sidecar 的 `agentInstanceId`、MCP 客户端名称与版本、能力、动作指纹，应用重启后清空
- 控制动作指纹来自完整 `ControlOperation` DTO，参数变化必须重新审批；读取能力按能力 + 范围生成指纹。同一 sidecar 被多个对话共享时，它们共享同一份限时授权，本版不宣称对话级隔离
- pending 授权合并、审批等待 30 秒、拒绝冷却 60 秒；一次性授权在 60 秒内允许 1 次，可重复授权在 15 分钟内最多 50 次。非幂等与高风险能力只允许一次
- 授权消费先原子预占额度并置为 `executing`，预占成功后动作才执行；并发调用不能重复使用同一次额度。响应丢失、审计失败或结果无法确定时标记为 `unknown`，不得自动重试
- 写操作在应用未运行时以 `--agent-launched` 拉起并聚焦主窗口；单实例插件聚焦已有实例，前端根据 `launchSource=agent` 跳过自动启抓
- 桌面数据库在会话首次完成的写入事务中记录单调完成序号，迁移时为已有完成会话补录。MCP 历史搜索在同一读快照交付结果和水位，普通等待与改写验证按完成序号交付。跨工具传递不透明 `w2` 水位，旧 `w1` 通过补查保留历史兼容。 JSON 字段搜索复用同一完成表固定分页上界，在 MCP 侧按预算流式扫描可读取的消息体，并以独立游标记录处理进度。
- 桌面端写 `agent-status.json` 心跳（抓包状态、端口、工作区），sidecar 据此在 `meta.captureStatus` / `meta.captureUpdatedAt` 中报告新鲜度，并从数据库读取 `meta.latestSessionAt`
- 由桌面端 Settings > Agent Access 管理读取权限、控制权限、诊断与真实 MCP 握手验证、权限模板、脱敏策略、客户端片段、一键写入/断开与 Skill 安装
- 全局 `AgentGrantApprovalHost` 挂载在 `AppShell`，负责待审批对话框与系统通知；Settings 的“待审批与限时授权”列表负责管理、刷新与单条撤销。审批不要求用户先进入 Settings
- `revoke_agent_control_permissions` 立即关闭全部控制与自动化权限、把控制类策略改为 `deny`、清除全部临时授权，并保留读取能力；同时返回仍在运行的抓包、系统代理、证书、Agent 规则与自动化资源，供 UI 提供独立收尾入口
- `diagnose_ai_proxy_issue` 汇总状态、受限应用日志和元数据审计错误，返回 `findings[]`、`nextActions[]` 与 `evidence.evidenceStatus`；用于 AIProxy 自身故障，不替代会话读取工具
- `replay_session` 通过 `aiproxy-agent-control` 调用桌面端现有的 `send_direct_request_bytes`，从已持久化会话恢复方法、URL、Headers 与二进制请求 Body；严格锁定原始 host，不经过代理监听端口、用户规则或 Agent 规则。为控制外部副作用，桌面端串行执行并限制为每分钟 10 次
- 自动化写入由 `apps/desktop/src-tauri/src/automation.rs` 的 `AutomationService`（以 `AppState` 方法暴露）协调：先 validate，再准备托管资产与目标规则，最后在同一 SQLite 事务写入业务数据、ownership、change items 与 change set，随后发布统一运行时并记录 `active`
- 会话临时 JSON 改写由 MCP sidecar 在 `readBodies` 授权下定位字段并脱敏。桌面端在审批前从来源会话解析目标工作区及匹配范围，使用现有自动化写协调器，并在代理生命周期锁内复核授权、匹配范围及 HTTP/2 预检。临时正文授权按本次读取预留一次额度，字段发现和发布共用该额度。代理核心按来源会话的 origin、路径和选定查询参数匹配，响应阶段检查过期时间并只改写目标已存在的字段。
- 续期在同一个 SQLite 事务写入到期时间和幂等回执，再替换运行时快照中的该条改写。已过期的规则恢复时更新激活时间。等待验证在锁外查询完成会话，且在写入现有外部验证记录之前复核激活时间和资源版本。证据使用持久化的响应字段及目标 Rewrite 追踪。
- `crates/db/src/automation.rs` 维护 `automation_resources`、`automation_change_sets`、`automation_change_items`、`automation_experiments`、`automation_verifications`；数据库是资源所有权、change 状态、实验、验证与清理状态的权威来源
- `AppState::automation_mutation_lock` 串行化所有 workspace 的自动化写入；Rules 页 Rewrite / Map 保存与删除、legacy 临时规则发布、TTL 清理、回滚、提升和 clear 都获取同一把锁。`AgentRuleRegistry::mutation_lock` 保护 legacy 临时规则注册表
- `crates/proxy-core` 的 `RuntimeRuleSnapshot` 将 Rewrite 与 Map 作为同一发布单元；每次成功发布递增共享 `RewriteManager::runtime_generation()`，代理请求固定使用入口 generation。只有 DB 已提交且运行时发布成功后，change set 才进入 `active`
- 自动化计划写入覆盖 Rewrite 与 Map Local。弱网通过独立的 `manageThrottling` 和专用工具控制。常驻自动化资源写入 SQLite，临时自动化资源保留审计元数据并受 60–3600 秒 TTL 约束
- 验证服务区分 `offline`、`proxy`、`external`：离线模式调用共享规则评估门面但不联网；代理模式只向本地 AIProxy 监听端口发送白名单 origin 上的 `GET` / `HEAD` / `OPTIONS`，每批最多 20 个、每分钟最多 20 个、响应读取上限 256 KiB；外部模式只读取 change 激活后的真实客户端会话，并拒绝 `timingSource=agentReplay`
- 桌面验证通过 `automation/verification_evidence.rs` 按工作区读取已完成会话、Rewrite 明细与 Map 记录，绕开检查器的懒加载缓存。代理验证只在发送前水位之后的完成记录中查找本次内部标记。三种模式共用 `automation/verification_assertions.rs`，按需读取正文并区分字段缺失与证据不可用。
- 回滚按 change items 的目标版本和依赖做资源级检查，没有变化才重建删除项或恢复更新前快照；无关资源变化不影响回滚。常驻 change 可提升为用户规则，提升后状态为 `promoted` 且不可回滚；`clear_agent_automation` 只处理当前安装实例中的 Agent 自有资源
- 应用启动执行自动化恢复：丢弃重启前仍有效的 ephemeral change，对未完成常驻 change 比较目标版本处于变更前或变更后；混合状态返回 `RECOVERY_CONFLICT`，staging 资产由恢复与定期清理任务删除
- `create_agent_rule` / `list_agent_rules` / `remove_agent_rules` 继续只使用 `manageRules` 与内存 `AgentRuleRegistry`；发布时在注册表锁内合并 legacy 规则与自动化 Rewrite + Map 快照。它们不得获得持久化、Script、DNS、Throttle 或跨 host 能力
- Rules 页提供 Automation 标签页，读取 change set / experiment / verification 记录，展示证据等级、断言、冲突、generation 与清理状态，并允许回滚、提升和按 scope 清理 Agent 资源

边界：

- 不使用会创建目录或执行 migration 的 `open_database()`；sidecar 使用 `open_read_only_database()` 与 `PRAGMA query_only=ON`
- 不提供任意 SQL、任意文件读取、任意规则写入、跨 host 重放、上游代理配置、移动设备 ADB/HDC、导入导出、AI 模型设置、应用更新控制或 Snapshot 导出；诊断日志仅限 AIProxy 白名单日志与元数据审计文件
- 自动化计划中的 Map Remote、DNS、Script、Throttle、Breakpoint 写入及全局作用域均返回 `FEATURE_NOT_AVAILABLE`。Breakpoint 保持全局资源语义，当前没有 `workspaceId`
- 修改或删除用户资源必须额外具备 `manageUserAutomation`；代理验证必须额外具备 `manageProxiedVerification`；Map Local 只能读取用户在系统文件夹选择器中批准的根目录
- Agent 不能读取或修改自己的 Agent Access 权限、MCP 配置或 Skill，避免自我提权
- SQL 只存在于 `aiproxy-db`，MCP 层不复制聚合查询
- stdout 仅供 MCP 协议使用，日志写 stderr

控制通道：

- Unix：`<data-dir>/agent-control.sock`，权限 `0600`；Windows：仅当前用户 ACL 的 Named Pipe。两种平台均不开放 TCP 端口。桌面端在初始化工作区、权限和抓包状态前取得数据目录的进程锁，并持有至退出。控制监听器定期检查发现文件；描述文件或 Unix 套接字丢失时，原进程恢复对应入口，继续使用原有权限、规则和代理实例。
- 描述文件：`<data-dir>/agent-control.json`，包含协议版本、端点、随机 token、PID、应用版本与启动时间；Unix `0600`，应用退出时删除。
- 只读 `get_app_status` 不自动启动应用；应用未运行时，可按权限由写工具拉起桌面端。应用运行时，写工具等待原进程恢复入口。控制通道不可用时，只读工具仍按原有数据库/心跳路径工作。
- 控制协议 v4 的 `ControlRequest` 包含 `clientName`、`clientVersion`、`agentInstanceId`、`grantIds` 与 `actionFingerprint`，并新增 `RequestAgentGrant` / `ConsumeAgentGrant`。桌面端与 sidecar 必须同步升级；未知操作和版本不一致返回带升级/重启提示的 `CONTROL_UNAVAILABLE`。
- 操作 `readDiagnosticLogs` 复用本地控制协议，不新增权限。桌面端只读取当前日志前缀下最近 15 个日滚动文件与 `agent-audit.jsonl`，单次最多 120 行 / 64 KiB / 40 条审计；sidecar 再执行脱敏与单行截断，不开放任意路径。
- additive 写操作 `replaySession`、`sendRequest`、`createAgentRule`、`listAgentRules`、`removeAgentRules` 同样复用本地控制协议 v4，分别要求 `sendRequests`、`composeRequests` 与 `manageRules`；自动化操作 `listAutomationResources`、`getAutomationResource`、`validateAutomationPlan`、`applyAutomationPlan`、`verifyAutomationChange`、`getAutomationChange`、`rollbackAutomationChange`、`clearAgentAutomation` 复用本地控制协议 v4 并要求 `manageAutomation`，目标资源与代理验证在桌面端继续做细粒度权限检查。
- 审计日志在动作前确认可写，失败返回 `AUDIT_UNAVAILABLE` 且不执行；控制动作由桌面端作为权威写入点，成功与失败都记录工具、动作摘要、真实客户端身份、耗时和错误码，不记录凭据或 Body。sidecar 不重复记录已由桌面端执行的控制动作。
- 撤回权限或授权只停止后续调用，不撤销已经执行的副作用。抓包、系统代理、证书信任、legacy Agent 规则和 Agent 自动化资源必须分别停止、恢复或清理；15 分钟授权到期也不会自动删除已经创建的持久资源。

客户端接入：

- Codex：`~/.codex/config.toml`（或 `$CODEX_HOME/config.toml`），Skill 位于 `$CODEX_HOME/skills/aiproxy/SKILL.md`
- Claude Code：`CLAUDE_CONFIG_DIR/.claude.json`（默认 `~/.claude.json`）顶层 `mcpServers`，Skill 位于 `CLAUDE_CONFIG_DIR/skills/aiproxy/SKILL.md`（默认 `~/.claude/skills`）
- Cursor：`~/.cursor/mcp.json`，Skill 位于 `~/.cursor/skills/aiproxy/SKILL.md`
- Google Antigravity：`~/.gemini/config/mcp_config.json` 用户级共享配置（不写 `type`；App、CLI、IDE 共用），Skill 位于 `~/.gemini/config/skills/aiproxy/SKILL.md`
- DeepSeek Harness：`$DSH_HOME/cordis.patch.yml`（默认 `~/.dsh/cordis.patch.yml`）用户 patch 层，Skill 位于 `$DSH_HOME/skills/aiproxy/SKILL.md`。桌面端先校验根为 YAML 序列，然后只在 AIProxy 标记之间追加或更新 `- insert:` 段（id `mcp-aiproxy`，插件 `@deepseek-ai/dsh-mcp-client`，`serverName: aiproxy`），保留其他 patch、注释与自定义 tag；未带标记的同名 aiproxy 条目视为冲突并拒绝覆盖，断开时只移除受管段

应用在用户确认后合并写入客户端配置、先备份原文件，并在启动时自动升级带管理标记的 Skill；缺失文件不创建、自定义 Skill 不覆盖，安装版本高于内置版本时也不会降级。应用支持从客户端移除 `aiproxy` 条目与受管 Skill，复制片段保留为兜底。Google 已将 Gemini CLI 迁移为 Antigravity；本版接入的是 Antigravity 的当前用户级配置。Sidecar 与 `aiproxy-capture` 均通过 Tauri `externalBin` 与桌面安装包一起分发，部署在桌面可执行文件同目录；桌面端仅在设置诊断中解析 CLI 路径并展示，不启动或检查其版本。

详细契约见 `docs/MCP_AGENT_SKILL_ARCHITECTURE.md`、`docs/DECISIONS/ADR-006-local-mcp-agent-access.md`、`docs/DECISIONS/ADR-007-agent-control-ipc.md`、`docs/DECISIONS/ADR-008-bounded-diagnostic-log-access.md`、`docs/DECISIONS/ADR-009-agent-replay-and-temporary-rules.md`、`docs/DECISIONS/ADR-010-automation-runtime-and-evidence.md`、`docs/DECISIONS/ADR-011-agent-access-limited-grants.md` 与 `docs/API_SPEC.md` 6.14。

### Protobuf / gRPC 的 MCP 边界

- 工具契约 `4.2`（additive）新增只读工具 `list_protobuf_descriptors`、`decode_session_protobuf`，并给 `get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 增加可选 `decode: "protobuf"`；缺省行为不变。
- 权限沿用现有枚举：`list_protobuf_descriptors` 只需 `readSessions`；解码工具与旧工具的 `decode: "protobuf"` 需要 `readSessions` + `readBodies`（临时授权流程），`raw` 模式另需 `readRawBodies`。`context.rs` 的 `SchemaCapabilities` 增加 `protobufDescriptors`，旧库为 `false` 时 Protobuf 能力返回 `SCHEMA_INCOMPATIBLE` 而不崩溃。
- 类型选择、字节层判定、分帧、投影、覆盖与终止状态由共享 `aiproxy-protobuf` 与 MCP 公共辅助模块完成，各工具不自行决定类型或跳过失败帧。字段搜索游标绑定描述符快照与会话绑定版本，变化返回 `CURSOR_STALE`。
- headless（`aiproxy-capture` + `aiproxy-mcp --data-dir` 独立模式）不开放字段解码：新工具不加入 `HEADLESS_TOOLS`；四个既有工具在读取正文、申请临时授权或解析会话之前检查 `is_headless() && decode == "protobuf"` 并返回 `FEATURE_NOT_AVAILABLE`。不带 `decode` 的路径不变。

## 6.8 `aiproxy-protobuf` 与 Protobuf / gRPC 解码链路

职责：

- `crates/protobuf`（Cargo 包名 `aiproxy-protobuf`）是桌面后端与 MCP 共用的纯 Rust 领域库：解析 descriptor set、按消息全名或 RPC 路径解析类型、判定外层字节层、分帧与解压、动态解码、类型感知投影、终止状态与覆盖范围计算；`live.rs` 还提供进行中 gRPC 的有界增量分帧。它不访问数据库、文件系统或 Tauri，不写抓包正文。
- 依赖 `prost` + `prost-reflect` + `prost-types` 解析 FileDescriptorSet 与动态消息；`flate2` 做有界 `gzip` 解压；`base64` 做 gRPC-Web 文本解码；`sha2` 计算描述符摘要。不手写 protobuf 解析器。

模块划分：

| 模块 | 职责 |
| --- | --- |
| `descriptor.rs` | 校验并解析二进制 FileDescriptorSet（≤ 4 MiB），生成 SHA-256 与摘要（文件、包、消息、服务、方法、streaming 标记），按消息全名解析、按 RPC 路径列出候选 |
| `framing.rs` | 输入适配层与分帧：外层 `Content-Encoding` 来源判定、原生 gRPC / gRPC-Web 二进制 / gRPC-Web 文本 / 裸 Protobuf 识别、`offsetBasis`、gRPC-Web 文本有界增量 Base64 解码、逐帧 `grpc-encoding`（`identity` / `gzip`）与 tail 处理 |
| `live.rs` | 进行中 gRPC / gRPC-Web 的增量帧读取（`LiveGrpcFramer`）：按任意 HTTP chunk 边界读取、文本 Base64 尾量子仅在 EOF 冲刷、不分配超过单帧上限的载荷、保留无效/超限帧的位置并列出 `LiveGrpcIssue`；不访问 schema、不解压 |
| `decode.rs` | `DecodeRequest` 与 `decode_protobuf()` 主入口：解析类型 → 选择/确认判定 → 分帧 → wire 预扫描 → 解压 → 动态解码 → 投影 → 覆盖 / 终止计算；返回固定的 `ProtobufDecodeResult` |
| `status.rs` | gRPC `grpc-status` / `grpc-message` / `grpc-status-details-bin` 与 trailers 解析；区分 trailers-only、trailer 位置、损坏 trailer 与头 / 尾部冲突；输出 `termination` 与 `GrpcStatus` |
| `projection.rs` | `ProjectionMode`（`metadata` / `redacted-text` / `raw`）与 `ProjectionRedactor`；在 diff / JSONPath / 搜索匹配 / 脱敏记录之前执行类型感知投影；输出脱敏记录与 `OmittedField` |
| `coverage.rs` | `BodyAvailability`、`BodyCoverage`、`BodyCoverageReasons`、`SchemaComparison`、`ProtobufComparison` 及帧/字段指纹 |
| `limits.rs` | 具名限额常量与 `DecodeLimits`：帧大小、解压、帧数、wire 字段、repeated、消息节点、嵌套深度、输出与并发/批次预算 |
| `error.rs` | `ProtobufErrorCode` 与结构化 `ProtobufError`（含可选 offset），映射到桌面 / MCP 错误码 |

关键数据流（桌面与 MCP 同构）：

```mermaid
sequenceDiagram
    participant UI as Inspector / Compare / HAR / MCP
    participant Cmd as Desktop commands / MCP tools
    participant DB as SQLite + BodyStore
    participant PB as aiproxy-protobuf

    UI->>Cmd: decode_session_protobuf / decode:"protobuf"
    Cmd->>DB: session_completions 完成记录？
    alt 未完成
        Cmd-->>UI: SESSION_NOT_COMPLETED
    else 已完成
        Cmd->>DB: 详情 / body 引用 / request_body_state / bodyLayerSource / 绑定
        Cmd->>DB: 按元数据上限有界读取正文
        Cmd->>PB: DecodeRequest(metadata, body, binding, descriptor, projection)
        PB->>PB: 外层字节层 → 分帧/Base64 → 预扫描 → 解压 → 动态解码 → 投影 → 覆盖/终止
        PB-->>Cmd: ProtobufDecodeResult
        Cmd-->>UI: frames[] / status / bodyAvailability / bodyCoverage / termination
    end
```

职责边界：

- **类型判定集中**：只有 `decode_protobuf()` 决定 `resolution`（`confirmed` / `candidate` / `ambiguous` / `missingDescriptor` / `missingType` / `unsupported` / `unconfirmedType`）。绑定必须精确匹配会话、方向、描述符集与 SHA-256、消息类型；`allowUnconfirmedPreview` 仅用于桌面候选预览，不产生已确认证据，也不被字段搜索、Compare、HAR 扩展或 MCP 消费。裸 Protobuf 不自动猜类型。
- **稳定输出**：`frames[]` 固定按协议顺序，`index` 等于数组下标；trailer 与失败帧占位；`bodyAvailability`、`bodyCoverage`、`termination` 分离。未处理正文（`bodyUnavailable`）不构造“零帧完整”结果；`termination.applicability == "notApplicable"` 没有 `trust`。Compare / AI / HAR / MCP 复用同一结构，不各自枚举截断或终止标记。
- **预算前置**：读取前看引用元数据与大小上限并做有界读取（不使用无界整段复制）；解码前先做有界 wire 预扫描（tag / 字段出现次数 / 嵌套 / 解压后估算的元素与子消息），通过后再调用 `DynamicMessage::decode`；解压前检查单帧与累计上限；输出使用有界序列化预算；批量 Compare / 搜索 / HAR 限制并发并共享批次预算、支持取消。超限产生 `decodeLimit` / `outputTruncated` 等覆盖原因，不会把“解码后节点计数”当作内存保护。
- **不改变现有正文**：捕获层只记录可证实的 `bodyLayerSource` 与按方向的正文状态；`http_io.rs` 的 `build_body_reference` / `decode_body_bytes` 与脚本共用路径的字节结果不变，HAR 原始正文、脚本和普通 Inspector 行为保持兼容。未来若修复通用编码链处理，需作为独立可见的兼容性变更验收。
- **测试与验收**：`crates/protobuf` 以合成 FileDescriptorSet 与合成帧覆盖解码、终止状态、字节层、投影、预算与覆盖模型；`aiproxy-db` 覆盖新表迁移 / CRUD / 级联 / 能力 / 完成判定；`aiproxy-mcp` 覆盖工具清单、权限、脱敏、预算、游标与 headless；`aiproxy-desktop` 覆盖命令、完成信号、有界读取与错误映射；前端覆盖 Inspector / Compare / HAR / i18n / 文档清单。

### 进行中 gRPC 的实时检视链路

- **转发入口保持非阻塞**：`proxy-core` 在请求体门控允许流式时让 gRPC (`application/grpc[+proto]`) 请求使用 `StreamingRequestBody::from_start`，从首字节向上游转发，而不是等客户端 EOF；`RequestTeeBody` 在转发同一 chunk 的同时送给 `GrpcLiveTap`。请求与响应以 `GrpcIdle`（默认 10 分钟）共享双向空闲预算，等待响应头、上传安全网与响应泵都以最近任一方向的数据进展续期；下游完全停止读取导致有界响应通道堵塞时仍使用独立的 30 秒消费停滞上限。
- **响应 tap**：`should_stream_response` 对非 HEAD/1xx/204/304 的 gRPC 响应在流式门控允许时返回真；命中需完整正文的响应规则或 trailers-only（`is_end_stream`）则保持缓冲路径。流式泵 `StreamingBody` / `pump_stream` 在捕获前向 `GrpcLiveTap` 推送数据、排入 trailer frame 前后保持顺序，并在终态完成信号前释放 tap。
- **内存边界**：`proxy-core/src/grpc_live.rs` 的 `GrpcLiveStore` 仅在桌面本地代理启动成功后 `enable()`。每个活动会话保留最近至多 256 帧 / 1 MiB 载荷，单帧载荷至多 256 KiB，最多 32 个活动会话；淘汰只从最旧端发生，`sequence` 两方向合并递增且永不回收。快照只含帧结构，不序列化载荷；`message()` 仅在本地命令显式选帧时返回一个原始帧。超限/无效帧不保留载荷；`LiveGrpcIssue` 去重记录 HTTP 编码、Base64、无效 flag、截断与超限问题。外层非 `identity` 的 `Content-Encoding` 不做实时解压，`x-gzip` 与 `gzip` 归一化后交给共享解码器。
- **会话身份与清理**：在请求规则完成后、pending 摘要发布前以最终 `session_id` 登记；`AppState::live_grpc_for_session` 只允许当前摘要缓存可见（未被清空/删除）的会话查询。清理或删除、缓存容量淘汰、代理 `shutdown()` 都移除对应/全部实时缓冲区；流终态完成时 completion 任务释放 guard，随后才发送终态会话，前端收到已提交的 `session-completed` 后切换到离线 `decode_session_protobuf`。实时数据不写数据库、不进入 HAR / MCP / AI / 导出。
- **桌面命令**：`commands/protobuf/live.rs` 的 `list_live_grpc_frames` 只返回快照；`get_live_grpc_frame` 返回单帧原始载荷前 1 KiB 十六进制。只有 `allowUnconfirmedPreview=true` 且 `kind=data` 时才用所选/自动匹配描述符调用共享 `decode_protobuf`（`redacted-text`、原帧 index/offset、单帧 256 KiB 输出预算，并把错误 offset 从合成单帧平移到原方向字节层）。预览始终是候选，不要求完成记录、不写绑定、不进入脱敏字段证据链；`previewError` 只有错误码，Hex 仍可用。预览并发与原解码共享信号量。
- **桌面 UI**：`SessionInspectorProtobufPane` 仅在**进行中且识别为 gRPC / gRPC-Web** 时显示 `LiveGrpcTimeline`；`useLiveGrpcFrames` 仅在此面板打开且未暂停时约每 350ms 轮询（不是事件推送）。`LiveGrpcTimeline` 合并两方向帧并支持全部/请求/响应筛选、暂停/恢复与自动跟随滚动；点选帧会冻结快照并读取 Hex；`LiveGrpcFrameDetails` 用描述符下拉与显式按钮请求未确认预览。进行中的裸 Protobuf 仍走原“未完成”提示，不轮询实时源。

### Compose 主动 gRPC 客户端链路

- `aiproxy-protobuf/src/message.rs` 提供主动调用专用的严格 JSON 编解码：`encode_grpc_json_message` 用 `prost-reflect` 标准映射与 `deny_unknown_fields=true` 将 JSON 对象编码为未分帧消息（JSON 8 MiB / payload 4 MiB 上限），`decode_grpc_json_message` 先做 wire pre-scan 再动态解码并输出标准 protobuf JSON（8 MiB 输出上限）。它与离线 `decode_protobuf` 的脱敏/覆盖契约分离，因为主动调用需要展示真实 JSON，且不作为抓包字段证据。
- `proxy-core/src/grpc_client.rs` 是纯传输/调用注册层：`GrpcClientManager` 最多登记 16 个准备中或活动调用；每调用 `callId`、有界 mpsc 出站队列 32、AbortHandle、EventSink（单调用递增 sequence，finish 后拒绝后续事件，序列化输出 `GrpcClientEvent`）。基于 tonic 0.14 `Channel` + 自定义 raw-bytes `Codec`，`http://` 走 h2c prior knowledge、`https://` 用原生+内置 webpki 根证书校验 TLS/主机名；不使用代理池、重定向、HTTP/1.1 或 gRPC-Web。自动管理 `content-type`、`te: trailers`、`grpc-accept-encoding: gzip`，仅接受 `application/grpc` / `application/grpc+*` 响应；支持 gzip 响应并按 4 MiB 帧上限传递。自定义 metadata 在入队前校验，拒绝保留协议头；`-bin` 以 Base64 编解码。
- 传输生命周期：`start` 在注册表中预留 callId 后 spawn driver（可安全由桌面 `run_blocking_command` 线程调用），先返回 `requestMessage` 初始事件再发送帧，避免早到事件乱序；非 client-streaming 自动关闭请求半边。`send_message` 在 `spawn_blocking` 编码后取得队列 permit、先发 `requestMessage` 事件再送入帧；`half_close` 丢弃请求 sender 令 h2 END_STREAM，响应仍继续读取；`cancel` 使准备中的预留失效，对已激活的调用移除登记、中止传输并发出唯一 `finished{CANCELLED}`，返回是否取消了准备中或活动调用。driver 的最终 `finished` 以 Tonic Status/infer_grpc_status 为准：成功 `statusCode=0`，非零为 gRPC 状态，空成功但无 grpc-status 不会被当作成功；本地连接/TLS/内容类型/超时错误用 `errorCode` 表达。
- 超时沿用集中表：连接使用 `ConnectTunnelConnect`，等待响应头使用 `UpstreamRequest`（默认 120 秒），逐条响应等待使用 `GrpcIdle`（默认 10 分钟）；暂不提供 per-call deadline。响应单消息解码失败仅发 `responseMessage{decodeError,decodeErrorMessage}` 并继续流；不阻断 RPC。
- **桌面命令与事件**：`commands/grpc_client.rs` 的 `start_grpc_client_call` 先向 manager 预留 `callId`，在阻塞线程读 DB 描述符并做完整性校验和解析，再将有效预留转为活动调用；`send_grpc_client_message` 等待核心编码/发送；`half_close_grpc_client_call` 与 `cancel_grpc_client_call` 为内存控制。事件统一通过 Tauri `grpc-client-event` 发送（共享类型 `GrpcClientEvent`）；命令不写 Sessions/SQLite，不经过代理/规则，不进入 MCP/AI/HAR。前端监听先于 start，用前端生成 callId 匹配并缓冲 start 返回前的事件。
- **前端 Compose**：`pages/compose/index.tsx` 顶部 `HTTP | gRPC` 协议切换，gRPC 分支挂载 `features/compose/components/GrpcComposeWorkspace.tsx`。它选择描述符集与方法（输入/输出类型与 streaming 徽标）、输入 origin/metadata/Protobuf JSON、替换环境变量、发起/发送/半关闭/取消，并显示响应 headers、请求/响应消息、trailers 与终态；支持无描述符时导入 `.pb`/`.protoset` 或编译根 `.proto` 源码。`grpc-client-call.ts` 负责事件 reducer（按 sequence 排序/去重、最多 1024 条事件和 16 MiB 消息历史，超限保留响应头、终态及最新消息并计 droppedEvents、requestOpen/ended），`use-grpc-client-call.ts` 负责全局事件订阅、事件缓冲、命令调用和组件卸载取消；这些结果仅存在于当前页面内存。

### Protobuf 描述符 `.proto` 源码导入

- `commands/protobuf/proto_source.rs`（仅桌面层）通过 `protox = 0.10` 在本地编译 `.proto` 根文件：`Compiler::with_file_resolver` 使用 `BoundedSourceResolver`（仅允许所选根文件规范化父目录下的相对 `.proto` 路径，拒绝 `..`、绝对路径、反斜杠、控制字符与解析后越出根目录的符号链接）后接内置 `GoogleFileResolver` 解析 well-known 类型；`include_imports=true`、`include_source_info=false`。资源上限为单文件 1 MiB、总计 8 MiB、最多 256 个唯一文件；编译结果须 ≤ 4 MiB 并通过共享 `ParsedDescriptorSet::parse`，随后复用 `import_protobuf_descriptor_bytes_impl` 校验/SHA-256 去重/入库。
- 编译失败返回结构化 `PROTOBUF_PROTO_COMPILE_FAILED`（`details.file`；消息截断），非法路径/扩展名返回 `PROTOBUF_PROTO_SOURCE_INVALID`；取消文件选择返回 `null`。不保存源码文本、不写日志；描述符名称取根文件 stem、`fileName` 保留根 `.proto` 文件名，后续修改不会自动刷新。当前没有服务端反射、自定义 include 根或远程依赖拉取。
- 前端客户端 `importProtobufProtoFile()` 与 `useImportProtobufProtoSource()` 在成功后递增 descriptor 版本并刷新查询；入口为描述符管理对话框和 Compose gRPC 模式的 **导入 .proto 源码** 按钮（`getProtobufErrorHintKey` 为两个新错误码提供中英文提示）。导入逻辑不进入 MCP/headless，也不改变会话确认或离线证据规则。

## 7. 前后端交互设计

## 7.1 通讯模式

- **命令调用**：用于显式动作，例如启动代理、切换代理预设、导出会话
- **事件推送**：用于实时流量与状态更新，例如新会话、会话更新、断点暂停、代理状态变化

## 7.2 关键命令示例

- `start_proxy`
- `stop_proxy`
- `get_bootstrap_status`
- `enable_system_proxy`
- `disable_system_proxy`
- `create_workspace` — `已实现`，作为代理预设兼容命令，由 WorkspaceManager 创建内存记录并同步写入 SQLite
- `load_workspace` — `已实现`，按 ID 加载当前激活代理预设
- `list_workspaces` — `已实现`，返回所有代理预设列表（接口名保持兼容）
- `update_workspace` — `已实现`，部分更新代理预设字段
- `list_sessions`
- `list_encrypted_tunnels` — `已实现`，返回本次运行期间采集的盲转发 CONNECT 隧道快照（按开始时间排序）
- `get_session_detail`
- `repeat_session`（暂未实现，前端 Repeat 按钮替代）
- `send_composed_request` — `已实现`，Rust 端 `proxy-core::send_direct_request()` 发送请求，返回完整 `ProxySessionDetail`
- `list_breakpoint_rules` — `已实现`，返回当前断点规则列表
- `set_breakpoint_rules` — `已实现`，整体替换断点规则列表
- `resolve_breakpoint` — `已实现`，发送断点决策（forward/drop/mock）到暂停中的代理 task
- `save_breakpoint_rule`
- `save_rewrite_rule`
- `list_rewrite_session_trace` — `已实现`，返回指定 session 的 Rewrite 命中记录与 diff entries
- `save_map_rule`
- `list_dns_mappings` — `已实现`，返回指定 workspace 的 DNS 映射规则列表
- `save_dns_mapping` — `已实现`，新增或更新单条 DNS 映射规则
- `delete_rule` — `已实现`，支持 `ruleType: "rewrite" | "map" | "dns" | "script"`
- `list_throttle_profiles` / `save_throttle_profile` / `set_active_throttle_profile` — `已实现`，管理全局弱网 Profile
- `list_throttle_rules` / `save_throttle_rule` / `delete_throttle_rule` — `已实现`，管理定向弱网规则
- `list_throttle_session_trace` / `list_throttled_session_ids` / `get_throttle_runtime_stats` — `已实现`，提供弱网可解释性与运行统计
- `save_text_file` / `pick_and_read_har_file` — `已实现`，当前导出由前端生成内容后写入下载目录，HAR 导入由后端拉起文件选择器并读取（前端不接触原始路径）
- `get_certificate_status`
- `open_certificate_install_guide`
- `launch_certificate_installer`
- `list_android_adb_devices` / `install_android_certificate_via_adb` / `set_android_proxy_via_adb` / `clear_android_proxy_via_adb`
- `list_harmony_hdc_devices` / `install_harmony_certificate_via_hdc`
- `list_ios_simulators` / `install_ios_certificate_via_simulator`
- `get_local_ip`
- `list_api_collections` / `upsert_api_collection` / `delete_api_collection` / `move_api_collection`
- `list_api_collection_items` / `get_api_collection_item` / `upsert_api_collection_item` / `delete_api_collection_item` / `move_api_collection_item`
- `save_session_to_collection` / `batch_execute_collection_items`
- `list_api_environments` / `upsert_api_environment` / `delete_api_environment`
- `list_api_environment_variables` / `set_api_environment_variables`
- `list_api_global_variables` / `set_api_global_variables`
- `get_insights` — `已实现`，基于 SQLite 聚合查询返回流量统计分析结果；当前桌面 Insights 页面不调用它（页面以可见会话摘要的前端聚合为准），命令保留供其他调用方使用
- `list_protobuf_descriptor_sets` / `import_protobuf_descriptor_set` / `import_protobuf_proto_file` / `delete_protobuf_descriptor_set` — `已实现`，描述符集摘要、后端文件选择器导入二进制 set 或有界本地编译根 `.proto`（输出 ≤ 4 MiB、校验 FileDescriptorSet、SHA-256 去重）与删除（级联使绑定失效）
- `list_protobuf_message_types` / `list_protobuf_session_bindings` / `confirm_protobuf_session_binding` / `delete_protobuf_session_binding` — `已实现`，消息类型列表与会话级 `(sessionId, part)` 确认的读取、保存与移除；确认时重校验完成记录、描述符、消息类型、方法存在与方向匹配
- `decode_session_protobuf` — `已实现`，已完成会话的离线 Protobuf 解码；只对匹配的已确认绑定返回 `confirmed`，`allowUnconfirmedPreview=true` 仅用于桌面候选预览；有界读取正文并经共享 `aiproxy-protobuf` 返回固定 `frames[]`、状态、可用性 / 覆盖 / 终止信息
- `list_live_grpc_frames` / `get_live_grpc_frame` — `已实现`，仅桌面本地、只读的进行中 gRPC / gRPC-Web 实时帧快照与单帧有界 Hex / 显式未确认候选预览；不读写数据库、不要求完成记录、不进入 MCP / HAR / AI / 导出，详见 API 规范 6.15
- `start_grpc_client_call` / `send_grpc_client_message` / `half_close_grpc_client_call` / `cancel_grpc_client_call` — `已实现`，Compose 的主动直连 gRPC 调用（一元/服务端流/客户端流/双向流）；通过 `grpc-client-event` 推送事件，支持 metadata、严格 Protobuf JSON、半关闭、取消、gzip 响应与 Status 映射；不写 Sessions / 数据库 / MCP / 导出，详见 API 规范 6.16
- `list_session_completion_records` — `已实现`，读取已提交的 `session_completions`（`{ sessionId, sequence }`），供前端初始化权威完成信号；旧库无表时返回空列表或结构化能力错误（以实际能力探测为准）

## 7.3 关键事件示例

- `session-upsert`
- `session-remove`
- `sessions-cleared`
- `sessions-clear-committed`
- `sessions-restored`
- `sessions-removed`
- `encrypted-tunnel-upsert` — `已实现`，推送单条盲转发隧道的完整快照（`active` 及终态），前端按连接 ID 合并
- `encrypted-tunnels-removed` — `已实现`，通知前端同步移除被容量上限回收的隧道 ID
- `breakpoint-hit` — `已实现`，代理管道在断点命中时向前端推送 `BreakpointHit` 载荷，包含 session ID、阶段、请求/响应详情
- `ws-message`
- `ws-connection-status`
- `session-completed` — `已实现`，载荷为 `{ sessionId, sequence }`，表示该会话的终态详情与完成记录已提交。只有事务提交成功后按记录发出；单条落库失败不发，重试提交成功可补发。它不是 `session-upsert` 的替代品，也不能由普通摘要更新推导。前端订阅后与 `list_session_completion_records` 初始化写入同一完成状态仓库，驱动 Protobuf 解码查询的启用与刷新（包括状态码 0 的已落库终态失败和重试后提交）

## 7.4 前端事件批处理

- `session-upsert` 与 `session-remove` 事件在前端经过批处理合并：`useSessionEvents`（由 `AppShell` 挂载）使用 100ms 缓冲区（buffer）合并连续事件，在每个批处理周期内统一执行 React Query 缓存更新与容器状态更新，避免高频事件导致的重复渲染
- `session-completed` 不并入 `session-upsert` 的缓存刷新语义：它更新独立的完成状态仓库（`sequence` 单调、同会话保留最新），Protobuf 查询键包含完成状态版本；没有权威完成记录的会话不发起字段解码请求
- `encrypted-tunnel-upsert` 使用同一个 100ms 缓冲周期按连接 ID 合并；快照与事件交错时以 `lastActivityAt`、终态粘滞和字节计数单调性为准，避免迟到的命令快照覆盖较新状态
- 摘要缓存达到上限后，每条新请求都会触发一次淘汰事件；Tauri 事件没有背压，逐事件做整表拷贝和重渲染会让 WebView 积压事件、内存持续上涨，因此淘汰也必须走批处理

## 8. 数据流

```mermaid
sequenceDiagram
    participant U as User
    participant UI as React UI
    participant T as Tauri Layer
    participant P as Proxy Core
    participant R as Rule Engine
    participant S as Session Store
    participant DB as SQLite
    participant API as Target Server

    U->>UI: 启动代理
    UI->>T: start_proxy
    T->>P: 启动代理服务
    U->>API: 发起请求（经系统代理）
    API-->>P: 返回响应
    P->>R: 检查规则与断点
    R-->>P: 返回动作结果
    P->>S: 写入会话
    S->>DB: 保存元数据/内容引用
    P-->>T: 推送会话事件
    T-->>UI: session-upsert
    U->>UI: 查看详情 / Repeat / Compose
```

### Insights 数据流

```mermaid
sequenceDiagram
    participant U as User
    participant UI as React UI (InsightsPage)
    participant S as Session Store

    U->>UI: 打开 Insights 页面
    UI->>S: 读取 activeSessionSummaries（含 HAR 导入、进行中与失败写入的可见摘要）
    S-->>UI: SessionSummary[]
    UI->>UI: computeInsightsFromSummaries() 前端聚合（约 150ms 节流）
    UI->>UI: 渲染概览卡片、Host 表格、分布图、慢请求列表
```

### 完成信号与 Protobuf 解码数据流

```mermaid
sequenceDiagram
    participant P as Proxy / Repository
    participant DB as SQLite (session_details + session_completions)
    participant E as Tauri events
    participant UI as Inspector / Compare / HAR
    participant Cmd as decode_session_protobuf

    P->>DB: BEGIN：终态 session_details、body 状态与引用 + session_completions 完成序号
    DB-->>P: COMMIT 成功
    P->>E: session-completed { sessionId, sequence }
    E-->>UI: 更新完成状态仓库（历史加载走 list_session_completion_records）
    UI->>Cmd: 仅当有权威完成记录：{ sessionId, part, descriptorSetId?, messageType?, allowUnconfirmedPreview? }
    Cmd->>DB: 读取完成判定、详情、引用元数据、绑定与描述符
    Cmd->>Cmd: 有界读取正文 → aiproxy-protobuf 解码 / 投影
    Cmd-->>UI: ProtobufDecodeResult（已确认或未确认候选、frames、状态、可用性 / 覆盖 / 终止）
```

- 提交失败（例如同批中某条写入失败）不会发出该会话的 `session-completed`，普通 `session-upsert` 或摘要更新也不能让前端的 Protobuf 查询变为启用；重试提交成功后补发信号。前端查询键包含 `sessionId`、`part`、`descriptorSetId`、`messageType`、`allowUnconfirmedPreview`、绑定版本、描述符列表版本与完成状态版本；候选快速切换时不同参数使用不同键并丢弃乱序响应。
- 历史会话不使用缓存推测完成：首次加载通过 `list_session_completion_records` 初始化已提交记录后启用查询。状态码 0 但已提交终态失败的会话同样视为完成。
- 查询启用条件：会话已完成，且存在已确认绑定或用户显式开启候选预览（`allowUnconfirmedPreview=true`）；裸 Protobuf 在用户选择并确认前不自动解码。Compare 与 HAR 只请求已确认绑定；HAR 扩展默认关闭，开启后经同一 `decode_session_protobuf` 批量解码并受预算 / 并发约束。

## 9. 数据模型

## 9.1 实体关系

```mermaid
erDiagram
    WORKSPACE ||--o{ SESSION : contains
    WORKSPACE ||--o{ BREAKPOINT_RULE : owns
    WORKSPACE ||--o{ REWRITE_RULE : owns
    WORKSPACE ||--o{ MAP_RULE : owns
    WORKSPACE ||--o{ THROTTLE_PROFILE : owns
    WORKSPACE ||--o{ CERTIFICATE_STATE : references
    API_COLLECTION ||--o{ API_COLLECTION_ITEM : contains
    API_COLLECTION ||--o{ API_COLLECTION : parent_of
    API_ENVIRONMENT ||--o{ API_ENVIRONMENT_VARIABLE : owns
    SESSION ||--o| SESSION_COMPLETION : completes
    SESSION ||--o{ PROTOBUF_SESSION_BINDING : owns
    PROTOBUF_DESCRIPTOR_SET ||--o{ PROTOBUF_SESSION_BINDING : referenced_by
```

## 9.2 核心实体

### `workspace` — 已实现（当前作为 Proxy Preset 数据模型）

- `id` — 默认预设为 `"default"`，新建预设为 `ws-{timestamp}-{random}`
- `name`
- `proxy_port`
- `ssl_enabled`
- `http2_enabled`（控制 HTTP/2 上游连接是否启用）
- `system_proxy_enabled`（由 `enable_system_proxy` / `disable_system_proxy` 持久化，见 `docs/SYSTEM_PROXY.md`）
- `storage_path`（预留，当前始终为空字符串）
- `created_at`
- `updated_at`

### `session`

- `id`
- `workspace_id`
- `protocol`
- `scheme`
- `http_version`
- `transport_protocol`
- `application_protocol`
- `method`
- `host`
- `path`
- `url`
- `status_code`
- `request_headers`
- `request_body_ref`
- `response_headers`
- `response_body_ref`
- `start_time`
- `end_time`
- `duration_ms`
- `size_bytes`
- `client_ip`
- `server_ip`
- `pinned`
- `tags`
- `h2_stream_id` — 可选 HTTP/2 stream 标识符，仅在 HTTP/2 会话中填充
- Headers 可能包含 pseudo-headers（`:method`、`:path`、`:scheme`、`:authority`、`:status`），以 `is_pseudo: true` 标记
- `trailers` — 可选 HTTP/2 response trailers
- 捕获正文引用 JSON 可选 `bodyLayerSource`（`decoded` / `identity` / `undecoded` / `unknown`），旧数据缺省为 `unknown`；不改变原正文内容
- 详情行新增可空 `request_body_state` / `response_body_state`（`empty` / `present` / `dropped`），记录可按方向证实的正文捕获 / 丢弃状态；旧库缺列按 NULL 兼容

### `protobuf_descriptor_sets` — 已实现（全局，不按 workspace 隔离）

- `id` — UUID / 主键
- `name` — 导入时由文件名生成（去扩展名的 stem；`.proto` 编译导入取根文件 stem）
- `file_name` — 原始 `.pb` / `.protoset` 文件名，或 `.proto` 编译导入的根 `.proto` 文件名
- `sha256` — 内容 SHA-256，唯一，用于去重与绑定校验
- `size_bytes` — 原始字节数（≤ 4 MiB）
- `descriptor_bytes` — 校验/编译后的 FileDescriptorSet BLOB（`.proto` 源码本身不保存）；API 摘要不返回该字段
- `created_at` — RFC 3339 导入时间

### `protobuf_session_bindings` — 已实现（会话级确认）

- 主键 `(session_id, part)`，`part` ∈ `request` / `response`；`session_id` 外键随会话删除级联清除
- `descriptor_set_id` — 引用 `protobuf_descriptor_sets(id)`；删除描述符集时级联清除引用它的绑定
- `descriptor_sha256` — 确认当时描述符内容的 SHA-256；与当前描述符不一致时绑定失效
- `message_type` — 完整消息全名（如 `pkg.CreateOrderResponse`）
- `service_name`、`method_name` — 可选，gRPC 方法信息
- `confirmed_at` — RFC 3339 确认时间

### `session_completions` — 已实现（权威完成记录）

- `session_id` — 主键 / 外键；随会话删除
- `sequence` — 单调完成序号，用于 `w2` 水位、等待与字段搜索固定上界
- 只有终态详情与完成记录在同一事务提交成功后，桌面层才发出 `session-completed`；`finished_at` 非空不作为完成依据。旧会话迁移时按既有完成状态补录序号

### `breakpoint_rule`

- `id`
- `workspace_id`
- `name`
- `enabled`
- `match_expression`
- `break_stage`
- `action_policy`
- `priority`

### `rewrite_rule`

- `id`
- `workspace_id`
- `name`
- `enabled`
- `match_expression`
- `rewrite_type`
- `rewrite_payload`
- `priority`

### `rewrite_runs`

- `id`
- `session_id`
- `rule_id`
- `rule_name`
- `workspace_id`
- `rewrite_type`
- `stage`
- `outcome`
- `duration_ms`
- `created_at`

### `rewrite_run_entries`

- `id`
- `run_id`
- `kind`
- `key`
- `before_value`
- `after_value`
- `message`
- `seq`

### `map_rule`

- `id`
- `workspace_id`
- `mode`
- `source_pattern`
- `target_value`
- `enabled`
- `priority`

### `dns_mapping`

- `id`
- `workspace_id`
- `name`
- `host_pattern`
- `target_ip`
- `enabled`
- `priority`

### `throttle_profile`

- `id`
- `workspace_id`
- `name`
- `note`
- `enabled`
- `preset`
- `latency_ms`
- `upload_kbps`
- `download_kbps`
- `packet_loss_ratio`

### `throttle_rule`

- `id`
- `workspace_id`
- `name`
- `note`
- `enabled`
- `priority`
- `profile_id`
- `url_pattern`
- `methods`
- `stage`

### `throttle_run`

- `id`
- `session_id`
- `workspace_id`
- `profile_id`
- `profile_name`
- `rule_id`
- `rule_name`
- `stage`
- `outcome`
- `delay_ms`
- `latency_ms`
- `transfer_delay_ms`
- `body_bytes`
- `message`
- `sequence`
- `created_at`

### `certificate_state`

- `id`
- `platform`
- `cert_path`
- `trusted`
- `fingerprint`
- `updated_at`

### `api_collection` — 已实现

- `id` — UUID
- `parent_id` — 自引用，支持树形文件夹结构
- `name`
- `description`
- `sort_order`
- `created_at`
- `updated_at`

### `api_collection_item` — 已实现

- `id` — UUID
- `collection_id` — 外键，级联删除
- `name`
- `description`
- `sort_order`
- `method`
- `url`
- `headers` — JSON: `HeaderEntry[]`
- `body`
- `body_type` — `none | formdata | urlencoded | raw`
- `raw_language`
- `form_data` — JSON: `HeaderEntry[]`
- `url_encoded` — JSON: `HeaderEntry[]`
- `created_at`
- `updated_at`

### `api_environment` — 已实现

- `id` — UUID
- `name`
- `sort_order`
- `created_at`
- `updated_at`

### `api_environment_variable` — 已实现

- `id` — UUID
- `environment_id` — 外键，级联删除
- `key`
- `value`
- `enabled`
- `sort_order`

### `api_global_variable` — 已实现

- `id` — UUID
- `key`
- `value`
- `enabled`
- `sort_order`

## 10. 存储策略

### 10.1 SQLite 存储内容

> **当前状态**：会话元数据、代理预设、规则配置、API Collections、环境变量、弱网 Profile、弱网 Rule、Rewrite / Script / Throttling 执行记录已接入 SQLite；代理运行时仍会在内存中保留最近会话和各类 manager 快照，以保证 Inspector 与代理管线读写效率。

- 代理预设
- 会话元数据
- 规则配置
- 弱网 Profile 与作用范围规则
- API Collections、Collection Items、Environments、Environment Variables、Global Variables
- Throttling / Rewrite / Script 执行记录
- 应用设置
- Protobuf 描述符集（原始 FileDescriptorSet 字节与 SHA-256）、会话级类型绑定、会话完成记录（`session_completions`）与正文捕获状态 / 字节层来源元数据；描述符集为全局数据，不按 workspace 隔离

### 10.2 文件系统存储内容

- 根证书与密钥
- 会话大体积 Body
- 导出文件
- 代理预设附属配置（预留）

### 10.3 存储设计原则

- 元数据入库，大体积内容按需落盘
- 数据库仅保存文件引用，避免单库膨胀
- 预留清理策略与归档策略

## 11. UI 架构

## 11.1 页面层级

- `SessionsPage`
- `ComposePage`
- `CollectionsPage`
- `ComparePage`
- `RulesPage`
- `ThrottlingPage`
- `CertificatesPage`
- `SettingsPage`（含 Proxy Presets section）
- `InsightsPage`（流量统计分析）
- `DocsPage`（内置用户指南，路由 `/docs`，蓝图见 `docs/PAGE_BLUEPRINTS.md` 第 15 节）

### 页面蓝图协同规则

- `docs/UI_GUIDELINES.md` 负责定义设计系统、布局规范、组件约束
- `docs/PAGE_BLUEPRINTS.md` 负责定义页面线框、组件树、状态模型、事件流
- `features/*` 下的页面实现必须同时对齐这两份文档
- 若页面结构调整影响前后端契约，需继续同步 `docs/API_SPEC.md`

### 页面结构映射

- `SessionsPage`：`Sessions Header Toolbar`（Search / Clear / Export）+ `Session Explorer Pane` + `Split Resize Handle` + `Session Inspector Workspace` + `SessionContextMenu`；`SessionExportDialog` 处理 `Session Snapshot / HAR / cURL` 三类导出，右键菜单负责复制、重放、Host 聚焦 / 忽略与规则页跳转。Protobuf / gRPC 会话的请求与响应区增加 **Protobuf** 标签页（`SessionInspectorProtobufPane` / `ProtobufFrameCard`），描述符管理与会话级确认在 `ProtobufDescriptorManagerDialog` 中完成；进行中的 gRPC / gRPC-Web 会话在这里显示 `LiveGrpcTimeline` / `LiveGrpcFrameDetails` 的实时帧时间线，候选解码预览始终带未确认警示，完整说明见 `docs/API_SPEC.md` 与 `docs/PAGE_BLUEPRINTS.md` §4.11
- `ComposePage`：顶部 `HTTP | gRPC` 协议切换；HTTP 模式为 `SectionCard "Request Builder"`（Method/URL/Headers/Body/Query 编辑器）+ `SectionCard "Response Preview"`（复用 Inspector 组件渲染 Overview/Headers/Body/Timing），`Send` + `Export cURL` 工具栏按钮。gRPC 模式为 `GrpcComposeWorkspace` 的左右分栏：描述符/方法、origin、metadata、Protobuf JSON、发起/继续发送/半关闭/取消，以及 headers、逐条请求/响应消息、trailers、终态；直连调用不写入 Sessions
- `CollectionsPage`：三栏布局 — `CollectionTreePane`（集合/文件夹树）+ `CollectionItemListPane`（请求列表）+ `CollectionItemEditorPane`（请求编辑器，复用 ComposeRequestSection + ComposeResponseSection）。底部环境选择器支持切换环境，变量替换引擎支持 `{{key}}` 语法
- `ComparePage`：独立 AI 对比工作台；顶部选择 Left / Right sessions，中间展示 summary / query / headers / body / timing diff，右侧 AI Summary 面板通过 `summarize_session_diff` 手动生成解释。Body diff 默认 lazy，展开后才计算 JSON path / 文本行 diff；超大 body 受 size guard 保护，截断和 binary / non-text 状态通过 section 元数据展示。AI payload 默认脱敏，模型配置来自 Settings 的 AI Model section
- `RulesPage`：顶层 `Rule Center` 卡片 + `Tabs` 切换规则域（Breakpoint / Rewrite / Mapping / Script）；`Mapping` 内部用分段控制切换 Map Local / Map Remote / DNS，规则编辑采用 `Rule List Pane` + `Rule Editor Pane`
- `ThrottlingPage`：`Runtime Status Bar` + 左侧 `Profiles / Rules` 切换列表 + 右侧 `Profile Editor / Rule Scope Editor`；支持全局 Profile、临时启用、一键关闭、按 URL / Method / Stage 定向规则
- `CertificatesPage`：`Certificate Status Card` + `Installation Guide Section` + `Risk / FAQ Section`
- `SettingsPage`：当前已实现 `Proxy Presets` + `AI Model` + `Software Updates` + `About` + `Language & Region` + `Appearance` 等设置区块；AI Model 使用本地 SQLite 保存 OpenAI-compatible 配置，API Key 不回传前端明文。About section 展示 Version、Build Number 和 `version+buildNumber` 唯一版本标识

## 11.2 功能模块拆分

以下名称表示功能职责。查找实际目录、路由和命令入口时使用[页面与模块映射](PAGE_BLUEPRINTS.md#12-页面与模块映射)。

- `session-list`
- `session-explorer`
- `session-detail`
- `session-actions` — `已实现首版`：SessionContextMenu + 按需 detail 拉取 + copy / compose / repeat / focus-ignore host / snackbar 反馈
- `compose-request` — `已实现`：ComposePage 页面 + use-compose-request hook + compose-editor.store + curl-export + EditableKeyValueTable
- `breakpoints` — `已实现`：BreakpointManager (Rust) + breakpoint.store + use-breakpoint-events hook + use-breakpoint-rules hook + BreakpointInterceptPanel + Rules 页面断点规则管理
- `rewrite-rules` — `已实现 P0/P1`：Rules 页面 Rewrite 工作台 + 场景模板 + 规则测试器 + Session 右键创建规则 + 会话级 rewrite trace/diff
- `map-rules` — `已实现首版`：Rules 页面 Map Local / Map Remote 工作台 + 命令层本地 fallback 持久化
- `dns-mappings` — `已实现`：Rules 页面 DNS tab + DnsMappingsPanel + DnsManager (Rust) + SQLite 持久化 + 代理管线 5 路径接入
- `throttling` — `已实现 P0/P1`：ThrottlingPage 工作台 + use-throttle-profiles hooks + 预设 / 自定义 Profile + 定向 Throttling Rule + Session 级 Throttling Trace + Runtime Stats + Sessions 过滤 / 右键创建规则
- `session-export` — `已实现首版`：SessionExportDialog + session-export.helpers + Sessions 页头导出入口；前端生成 Session Snapshot / HAR / cURL 内容后通过 `save_text_file` 写入下载目录
- `session-compare` — `已实现发布硬化版`：ComparePage + session-diff.helpers + redaction.helpers + Sessions 右键对比入口；支持 JSON path diff、文本行 diff、Header / Query 结构化 diff、Body lazy diff、截断提示、body size guard、binary body 明确状态与 AI 总结
- `ai` — `已实现首版`：`ai_settings` SQLite 表 + Rust `commands/ai.rs` + 前端 `services/commands/ai.ts`；支持 OpenAI-compatible Chat Completions、连接测试、diff 总结
- `collections` — `已实现`：CollectionsPage + collection-editor.store + use-collections hooks + use-collection-items hooks + CollectionTreePane + CollectionItemListPane + SaveToCollectionDialog
- `environments` — `已实现`：EnvironmentManagerDialog + VariableEditorTable + use-environments hooks（含全局变量支持）+ 变量替换引擎 `substituteVariables`
- `workspace-manager` — 代理预设管理模块，当前保留 workspace 命名以兼容共享类型与 Tauri/Rust 命令层
- `insights` — `已实现首版`：InsightsPage + `use-insights-data`；对当前可见会话摘要做前端聚合（含 HAR 导入与未提交摘要），支持 host breakdown、status code/method 分布、慢请求排名；`get_insights` 的 SQLite 聚合命令仍保留

## 11.3 组件分层

- `components/ui`：基础原子组件封装
- `components/layout`：应用壳、导航、分栏容器
- `components/shared`：跨页面共享的复合组件
- `features/*`：按业务聚合页面逻辑、状态与视图

### 11.3.1 应用壳顶部栏与菜单

- `AppShell` 负责全局代理状态、菜单命令分发、路由跳转、窗口命令与状态栏组合。
- `AppShellTopControls` 负责组合 macOS overlay 标题栏控制区与 Windows / Linux 自绘顶部菜单栏，不直接维护菜单数据。
- `AppShellWindowsMenuBar` 负责 Windows / Linux 自绘菜单栏、下拉菜单与右上角窗口控制按钮。
- `app-shell-windows-menu.definitions.ts` 是 Windows / Linux 自绘菜单项的数据源；菜单项 `id` 必须与 `AppShell.handleMenuCommand` 支持的命令保持一致。
- macOS 继续使用 Tauri 原生菜单，定义位于 `apps/desktop/src-tauri/src/menu.rs`；Windows / Linux 不安装原生菜单，避免与自绘菜单重复。
- 非 macOS 窗口在运行时关闭系统 decorations，由自绘顶部栏提供拖拽区域和窗口控制按钮；相关 Tauri window 权限由 `src-tauri/capabilities/default.json` 声明。

## 12. AI 友好型目录结构

工作区成员以 [Cargo.toml](../Cargo.toml) 和 [pnpm-workspace.yaml](../pnpm-workspace.yaml) 为准。表中列出查找入口，目录内分工见[根规则](../AGENTS.md)链接的各层说明。需要确认当前行为时，沿实际导入、注册与调用关系查找。

| 任务 | 从哪里开始 | 继续追踪 |
| --- | --- | --- |
| 页面布局、主题或文案 | [路由](../apps/desktop/src/app/router/index.tsx) → [页面](../apps/desktop/src/pages/) → [功能](../apps/desktop/src/features/) | [共享组件](../apps/desktop/src/components/) · [主题](../apps/desktop/src/themes/) · [设计令牌](../packages/ui-tokens/src/) · [国际化](../apps/desktop/src/i18n/) |
| 桌面命令或事件 | [客户端](../apps/desktop/src/services/commands/) · [订阅](../apps/desktop/src/services/events/) | [共享类型](../packages/shared-types/src/index.ts) · [注册](../apps/desktop/src-tauri/src/main.rs) · [桌面状态](../apps/desktop/src-tauri/src/bootstrap/) |
| 代理设置或退出恢复 | [代理命令](../apps/desktop/src-tauri/src/commands/proxy.rs) → [平台实现](../apps/desktop/src-tauri/src/system_proxy/) | [恢复逻辑](../apps/desktop/src-tauri/src/system_proxy_recovery.rs) · [系统代理说明](SYSTEM_PROXY.md) |
| 抓包写入或查询 | [桌面持久化](../apps/desktop/src-tauri/src/bootstrap/repository.rs) 或 [独立抓包](../crates/capture-cli/src/capture.rs) | [共用转换](../crates/capture-store/src/lib.rs) · [数据库](../crates/db/src/) · [MCP 读取](../crates/mcp-server/src/tools/) |
| Agent 权限或自动化 | [设置](../apps/desktop/src/pages/settings/sections/AgentAccessSection.tsx) · [MCP 注册](../crates/mcp-server/src/server.rs) | [控制协议](../crates/agent-control/src/) → [桌面执行](../apps/desktop/src-tauri/src/agent_control.rs) · [授权](../apps/desktop/src-tauri/src/agent_grants.rs) · [自动化](../apps/desktop/src-tauri/src/automation.rs) |
| Protobuf / gRPC 解码或描述符确认 | [共享解码器](../crates/protobuf/src/lib.rs) · [桌面命令](../apps/desktop/src-tauri/src/commands/protobuf.rs) · [MCP 工具](../crates/mcp-server/src/tools/protobuf.rs) | [存储](../crates/db/src/protobuf.rs) · [共享类型](../packages/shared-types/src/protobuf.ts) · [共享 hooks / 查询键](../apps/desktop/src/hooks/protobuf/) · [用户指南](../apps/desktop/user-guides/zh-CN/protobuf-grpc.md) |
| 内置帮助 | [双语内容](../apps/desktop/user-guides/) → [清单与加载](../apps/desktop/src/features/docs/) | [文档页面](../apps/desktop/src/pages/docs/) · [双语消息](../apps/desktop/src/i18n/messages/) |

### Encrypted 分组数据的两条路径

以 `EncryptedTunnelSummary` 为搜索词。首次打开和实时更新共享同一结构，但读取路径不同。

- **初始快照**从 [useEncryptedTunnels](../apps/desktop/src/features/sessions/use-encrypted-tunnels.ts) 进入 [listEncryptedTunnels](../apps/desktop/src/services/commands/sessions.ts)。查 `list_encrypted_tunnels` 的[桌面命令](../apps/desktop/src-tauri/src/commands/sessions.rs)，经 `AppState::read_encrypted_tunnels` 读取[内存缓存](../apps/desktop/src-tauri/src/bootstrap/encrypted_tunnels.rs)。浏览器开发模式返回空列表。
- **实时更新**从 [proxy-core 采集](../crates/proxy-core/src/encrypted_tunnel.rs) 追到[桌面事件](../apps/desktop/src-tauri/src/bootstrap/events.rs)，再按 `encrypted-tunnel-upsert`、`encrypted-tunnels-removed` 找到前端订阅和 [useSessionEvents](../apps/desktop/src/features/sessions/use-session-events.ts)。
- **定位差异**时，若仅分组显示错误，先看[聚合逻辑及其输入](../apps/desktop/src/features/sessions/encrypted-tunnels.helpers.ts)。若两条路径字段都异常，再核对 Rust 序列化与[共享解析](../packages/shared-types/src/encrypted-tunnels.ts)。隧道快照保存在内存，不进入普通会话表。

### 独立抓包进程

- `aiproxy-capture` 不依赖 Tauri。显式数据目录的 `.aiproxy-headless` 标记隔离桌面启动时的会话清理，两个入口共用 `DataDirOwner` 文件锁。只有抓包进程执行建库和迁移；MCP 仍以只读方式打开 SQLite。桌面安装包通过 Tauri `externalBin` 附带同版本 CLI 并在设置诊断中显示其路径；`AIPROXY_MCP_PATH` 只覆盖 MCP sidecar，不改变 CLI 路径。CLI 仍只由用户在终端运行，桌面进程不启动它。
- 独立运行与证据归因由 `aiproxy-db::capture_runs` 集中处理：抓包进程取得目录所有权后创建运行，ready 前转为 `running`，收到正常停止信号后先转为 `stopping`，监听关闭、写入任务排空并写完终态才由 CLI 标为 `completed`；失败标为 `failed`。异常退出留下活动状态，下一次取得所有权的进程将其标为 `interrupted`。会话在写入时通过 `capture_run_sessions` 固定归属，不能用开始/结束时间重算；删除会话级联清理归属。`aiproxy-capture verify` 只以只读连接读取 `completed` 运行，复用共享 JSONPath 解析，直接读取正文引用并验证完整、已解码的响应；它不发请求、不启动代理或执行规则。报告默认不复制响应字符串，不等于 MCP 的脱敏投影；它不回写数据库。
- CLI 在同一事务写入会话、运行归属和 Rewrite / Map 记录。队列精简详情前先保留规则干预标记。`capture_run_sessions.rule_intervention` 取 1 表示见过干预，0 表示终态未见干预，NULL 表示未知。旧记录保留 NULL，验证不能由空记录推断未干预。
- MCP 向自己的抓包子进程发布按 `runId` 隔离的规则快照。共享规则 DTO、限制与字段校验位于 `aiproxy-agent-control`，MCP 校验创建请求，CLI 整体校验已发布快照（动作/阶段、活动 ID 唯一、hostLock、大小与类型），任一条非法即拒绝并写失败 ACK，不部分发布。每次尝试使用单调递增的 `generation`，确认写入失败由子进程重试；子进程对内容未变化的快照跳过重复全文解析，但继续处理到期与 ACK 重试。发布超时后以新序号恢复最近一次已确认的快照，恢复未确认时暂停返回规则列表及变更结果，保留停止能力。
- `aiproxy-capture-store` 在桌面和 CLI 间共享会话行、Rewrite / Map 记录、Body 外置与 WebSocket 转换。CLI 使用代理核心的回环监听入口，启用上游证书验证，不注册桌面规则、断点、IPC 或系统代理。写入任务依次保存握手与帧；停止时先关闭监听，再限时排空队列。
- 桌面 ADB 快捷动作和 headless 的固定 ADB 子命令共用 `aiproxy-adb`：它集中解析设备与反向映射列表、调用 adb、识别 Android 权限拒绝，并只生成 AIProxy 需要的命令。`run --usb` 在代理绑定后创建 `adb reverse` 并写入设备代理，就绪事件仅在两步成功后发布；退出时先清除仍等于本次写入值的设备代理，排空代理，再对映射做尽力清理。删除前连续确认两次，观察到映射已变化就保留并告警；但 adb 只能按设备端口删除，没有原子 compare-and-remove，最终确认与删除之间的并发替换仍可能被删除，因此每次实际删除都会报告这一限制，删除后新出现的映射会保留并告警。领域层返回每项清理失败与告警，不把 list-then-remove 当作强所有权保证。
- 独立模式由终端管理权限，MCP 查询本地历史和 `agent-status.json` 心跳；目录配置明确允许 `controlCapture` 时，它还可通过同目录的 `aiproxy-capture` 子进程启动/停止自己拥有的回环运行，控制只走标准输入输出，不开放 MCP 网络端口，也不接管终端的运行。子进程在 stdin 收到 `stop` 或 EOF 后走正常排空。独立心跳以 `runtimeKind: "headless"` 标识来源，`appRunning: false` 仅表示桌面未运行，`capturing` 表示代理是否抓包。读取旧心跳时通过独立目录标记区分桌面进程。工具清单和时效见 `API_SPEC.md`。

## 13. 目录职责说明

### `docs/`

[文档索引](README.md) 区分现行规范、架构决策、计划与历史记录。当前行为按对应实现和测试核实。

### `apps/desktop/`

前端在 `src/`，Tauri 桌面接入层在 `src-tauri/`，应用内双语帮助在 `user-guides/`。桌面包名为 `aiproxy-desktop`，二进制目标为 `AIProxy`。

### `crates/`

承载 Rust 领域模块，保证核心能力按单一职责拆分。

| 目录 | Cargo 包名 | 职责 |
| --- | --- | --- |
| [proxy-core](../crates/proxy-core/) | `aiproxy-proxy-core` | 代理监听、HTTP/HTTPS/WebSocket 管线、规则运行时、断点、上游连接池与 timing |
| [rule-engine](../crates/rule-engine/) | `aiproxy-rule-engine` | 脚本编译、校验和 QuickJS 沙箱执行 |
| [tls-manager](../crates/tls-manager/) | `aiproxy-tls-manager` | 根证书、主机证书签发、证书存储、平台信任检测与客户端 TLS 配置 |
| [sys-util](../crates/sys-util/) | `aiproxy-sys-util` | 跨平台子进程辅助，包括隐藏 Windows 控制台窗口 |
| [db](../crates/db/) | `aiproxy-db` | SQLite schema、迁移、查询、写入与 Body 存储 |
| [capture-store](../crates/capture-store/) | `aiproxy-capture-store` | 桌面与独立抓包共用的会话行转换、Body 外置和 WebSocket 消息转换 |
| [capture-cli](../crates/capture-cli/) | `aiproxy-capture` | 独立抓包入口、数据目录管理与抓包生命周期 |
| [adb](../crates/adb/) | `aiproxy-adb` | 桌面与 headless 共用的 Android ADB 固定动作、设备校验、USB 反向转发与清理状态 |
| [mcp-server](../crates/mcp-server/) | `aiproxy-mcp` | stdio 工具、查询、脱敏、审计与桌面控制客户端 |
| [protobuf](../crates/protobuf/) | `aiproxy-protobuf` | 共享 Protobuf / gRPC 解码、descriptor 解析、分帧与解压、类型感知投影、终止状态与覆盖计算 |
| [agent-control](../crates/agent-control/) | `aiproxy-agent-control` | 本地 IPC 协议、授权与控制操作的数据结构；共享 Headless 规则模型、约束与快照校验辅助 |
| [verification](../crates/verification/) | `aiproxy-verification` | 共享断言求值核心：比较策略、路径基数解析、结构化 verdict/原因码与兼容性夹具；不依赖 DB、MCP 或 Tauri |

已删除的 `session-store`、`throttle-engine`、`exporter` 不再属于当前架构。后续不得仅为“预留”重新加入空壳 crate。

### `packages/shared-types/`

承载前后端共享类型与契约定义。

### 命令处理三层同构原则

按业务域组织命令，用命令名串联三层。新增命令归入对应领域，保持模块入口仅做声明与导出。新增独立业务域时三层按同一领域命名，沿用各语言的文件名约定。

- Rust 先查 `main.rs` 中的 `generate_handler!`，再从 [commands/mod.rs](../apps/desktop/src-tauri/src/commands/mod.rs) 追到实现。直接注册的 `agent_control::`、`agent_grants::` 处理器按其真实模块定位。
- 前端从 [commands/index.ts](../apps/desktop/src/services/commands/index.ts) 找到领域客户端和 `invoke` 调用。[runtime.ts](../apps/desktop/src/services/commands/runtime.ts) 提供运行环境判断、超时和失败报告等基础能力。
- 共享类型从 `packages/shared-types/src/index.ts` 查导出和解析器，跨域基础类型在 `common.ts`。已有领域可共用契约，例如 `port_manager.rs` 对应 `port-manager.ts` 和 `proxy.ts`，`agent-access.ts` 与 `agent-control.ts` 共用 `agent.ts`。

### Bootstrap 边界原则

`AppState` 是桌面运行时聚合根，不是 repository、cache 或 converter：

- `mod.rs`：只保留 `AppState` 字段、初始化、状态读取/更新和公共 API 委托
- `repository.rs`：所有 DB/body store 读写、`spawn_blocking` 持久化和 row 查询 fallback
- `cache.rs`：session summary/detail 内存缓存、增删查改、容量与失效策略
- `encrypted_tunnels.rs`：加密隧道的内存快照、容量管理与清空回滚
- `lock_recovery.rs` 按 [ADR-005](DECISIONS/ADR-005-mutex-poison-policy.md) 处理互斥锁中毒，区分内存状态恢复、IPC 数据库报错和后台写入跳过
- `converters.rs`：DB row、proxy-core domain 类型和 shared-types payload 的转换
- `events.rs`：Tauri event 名称和 emit 载荷封装

新增 bootstrap 能力时必须先判断归属，禁止把 DB SQL、row 转换、事件 emit 或缓存 HashMap 操作直接写回 `mod.rs`。

### Proxy Core 边界原则

`proxy-core` 的拆分边界如下：

- `server.rs` 负责监听、CONNECT 分流、内建 CA 下载端点和代理生命周期
- `connect.rs` 处理 CONNECT 盲转发与 MITM TLS 握手，`encrypted_tunnel.rs` 处理隧道采集
- `http_proxy.rs` 承载纯 HTTP 与 MITM HTTPS 共享的 hyper Service 请求管线
- `ws_upgrade.rs` 处理 WebSocket 升级响应与 relay 建立，`upstream.rs` 处理上游 HTTP 转发与响应读取
- `timeouts.rs` 集中定义代理生命周期超时和测试专用的超时设置
- `connection.rs`：连接级上下文与 `ConnectionMode`
- `context.rs`：跨请求共享的 proxy runtime context
- `http_io.rs`：HTTP header/body I/O、prefixed stream、body limit 工具
- `upstream_pool.rs`：协议感知的 HTTP/1.1 / HTTP/2 上游连接池与空闲连接清理
- `upstream_proxy.rs`：上游（链式）代理的协议握手、绕行匹配、统一拨号入口与连通性探测
- `ssl_proxying.rs`：逐域名 TLS 解密策略与内置推荐排除表
- `host_pattern.rs`：域名模式匹配共用实现（绕行列表与 SSL 代理列表共用）
- `rules/`：规则类型、manager、pattern、rewrite/map/script/throttle/json path 逻辑
- `error.rs`：代理核心结构化错误
- `types.rs`：跨平台共享类型与 IP 探测入口；平台特定实现通过 `#[cfg]` 分别委托给 `types_unix.rs`（libc getifaddrs）和 `types_windows.rs`（PowerShell Get-NetIPAddress）

新增代理功能时必须接入上述边界；不允许把新规则、新协议处理或新错误类型集中追加到 `http_proxy.rs` / `server.rs` 形成新的巨型文件。

### `packages/ui-tokens/`

承载颜色、字号、间距与主题令牌。

### 工程配置与脚本

`packages/tsconfig`、`packages/eslint-config` 存放共享配置，具体启用项查目标包配置。[根脚本](../package.json) 提供 pnpm 入口，[scripts](../scripts/) 存放开发、检查和打包实现。发布约束见[发布指南](RELEASE_GUIDE.md)。

### `fixtures/`

承载测试样本数据、规则样本与模拟会话。

## 14. 测试策略

### 14.1 单元测试

- 前端组件与 hooks 使用 `Vitest`
- Rust crate 按模块编写 `cargo test`
- Rust 属性测试使用 `proptest`，已引入 `proxy-core` 和 `db` crate 的 dev-dependencies；适用于 URL pattern 匹配、网络地址解析、JSON 序列化边界、数据库查询参数构造等需要大范围输入空间覆盖的场景

### 14.2 集成测试

- 验证代理启动、规则命中、会话写入与导出流程
- 验证 Tauri 命令层与 Rust 服务编排

### 14.3 E2E 测试

- Playwright 为规划中的验证方式。当前 `pnpm test` 运行 Vitest，交付时单独说明实际执行过的桌面交互验证。
- 重点覆盖启动代理、查看会话、Compose、规则中心、导出

## 15. 可观测性与日志

- Rust 层使用 `tracing` 生态记录结构化日志（`proxy-core`、`tls-manager` 等核心 crate 使用 `tracing::info!/warn!/error!/debug!` 宏替代原有自定义 `emit_log`）
- 桌面应用通过 `tracing_subscriber::fmt()` + `tracing_appender::non_blocking` 实现缓冲异步文件写入，guard 存储在 `OnceLock` 中保持应用生命周期
- 日志同时输出到 stderr 和日志文件（与之前行为一致，但改为缓冲写入，减少 I/O 阻塞）
- 日志文件路径与命名规则不变
- UI 层记录错误边界和关键行为埋点：每个 lazy-loaded 路由由页面级 `ErrorBoundary` 组件包裹，`AppProviders` 内另有全局 `ErrorBoundary`；fallback 使用 MUI `Alert` 组件提供 "Try again" 与 "Reload app" 操作
- 调试模式下开放详细日志视图
- 预留匿名崩溃采集能力开关

### 15.1 开发期日志落点

- 优先写入仓库内：`logs/dev/aiproxy-desktop-dev.log`
- 若无法识别仓库根目录，则回退到：`%TEMP%\\aiproxy-dev\\logs\\dev\\aiproxy-desktop-dev.log`
- 前端额外保留控制台结构化日志，方便 UI 行为排查

### 15.2 日志覆盖范围

- `desktop.app`：应用启动、日志初始化、panic
- `desktop.commands`：`start_proxy`、`stop_proxy`、`enable_system_proxy`、`disable_system_proxy`
- `desktop.system_proxy.windows`：快照捕获、注册表写入、WinINet 刷新、恢复
- `desktop.system_proxy.linux`：快照捕获、gsettings/kwriteconfig6 写入、恢复、桌面环境检测
- `proxy-core`：监听启动、监听停止、CONNECT 分流、TLS 握手、请求解析失败、上游请求开始 / 成功 / 失败、证书下载请求、断点请求阶段命中、断点响应阶段命中、断点取消
- `ui.commands`：前端命令发起、成功、失败

### 15.3 结构化字段要求

- 必须包含：`timestamp`、`level`、`component`、`event`
- 关键动作必须补充：`workspace_id / port / endpoint / client_addr / request_id / host / url / error`
- 请求体与响应体默认不完整落日志；若后续需要记录，必须脱敏和截断
- 开发日志按“单次运行”生命周期管理：应用启动时清空旧日志，仅保留当前会话

### 15.4 开发期诊断流程

1. 在 Certificates 页面完成根证书生成与信任
2. 确认 `start_proxy_requested`、`start_proxy_succeeded` 和 `listener_started`
3. 确认 `enable_system_proxy_succeeded` 与系统代理写入日志
4. 访问一个 `https://` 站点
5. 检查是否出现 `connect_received`、`connect_mitm_started`、`tls_handshake_succeeded`
6. 检查是否继续出现 `upstream_request_started`、`upstream_request_succeeded`、`https_request_forwarded`
7. 若没有流量记录，优先排查系统代理是否真正接管；若握手失败看 `tls_handshake_failed`；若上游失败看 `upstream_request_send_failed` / `https_upstream_request_failed`

### 15.5 Inspector 详情链路

- `proxy-core` 负责采集请求头、响应头、请求体、响应体和完整 timing
- 代理捕获会话通过 `TimingConnector`（hyper）采集全部 7 个 timing 阶段，`timing_source` 标记为 `"proxy"`
- Compose 发送的请求通过 hyper 直连采集部分 timing（totalMs / waitingMs / responseReadMs），`timing_source` 标记为 `"compose"`
- `desktop.commands` 通过 `get_session_detail` 暴露单条会话详情（含 `timingSource` 字段）
- 前端 `Session Inspector Workspace` 按需查询详情，`WaterfallChart` 组件根据 `timingSource` 展示对应粒度的 timing 瀑布图

## 16. 风险与演进建议

### 16.1 技术风险

- 系统代理切换受平台权限与系统策略影响
- HTTPS 证书信任流程跨平台复杂度高
- Linux 桌面环境碎片化严重，当前仅覆盖 GNOME 和 KDE，其他环境（XFCE、Sway、i3 等）暂不支持系统代理切换
- 不同客户端的证书锁定与协议实现会影响抓包能力
- 代理绑定 `0.0.0.0` 会将代理和证书下载端点暴露给局域网内所有设备，需注意网络安全隔离

### 16.2 演进顺序

1. 先完成 HTTP/HTTPS 抓包与基础规则闭环
2. 再完善 WebSocket、导入导出与统计分析
3. 最后扩展脚本化规则与插件系统

## 17. 后续文档建议

以下文档均已补充完成，作为对应领域的事实源：

- `docs/API_SPEC.md` — Tauri 命令、事件与数据模型契约
- `docs/UI_GUIDELINES.md` — UI 规范与交互规则
- `docs/DECISIONS/` — 架构决策记录（清单见 `docs/DECISIONS/README.md`）

## Runtime Safety Constraints

- Desktop shutdown must restore the previously captured system proxy snapshot before process exit.
- Proxy runtime shutdown and system proxy restoration must run even when the user closes the window directly instead of clicking in-app stop controls.
- Exit cleanup failures must be written to the structured desktop log for diagnosis.

## 18. v0.15.0 P0 加固后的运行时约束

后续版本沿用以下并发约束。

- 监听器退出时，HTTP/1.1 和 HTTP/2 连接进入优雅关闭流程，请求入口再次检查监听器是否有效。HTTP/1.1 上游等待者按路由唤醒，取消时先关闭连接再释放租约，尚未完成上传的提前响应不得归还连接。
- 已获准的会话批次与 WebSocket 写入持有生命周期锁直至写入和通知结束。采集器超时退出时，等待中的批次可以取消，已获准的批次仍与下一次清空、删除串行执行。
- 桌面已迁移库用一次 JOIN 加载详情与摘要。失败详情单独限制为一批、总计 16 MiB 估算驻留量，超限后仍保留写入失败标记，直到记录被替换或移除。只读旧库沿用兼容查询。
- 工作区编辑在数据库更新成功后才对运行时可见。证书变更单独串行化，平台信任命令限时执行，代理切换锁仅覆盖涉及运行时的变更。

以下约束来自对 `docs/CODE_REVIEW_v0.15.0.md` 六项高影响问题及阶段 0 收尾（P1-1/P1-4/P1-5/O-4/O-8/O-9 与 P0-3 残余）的修复，后续改动必须保持：

- **捕获队列字节预算**：`proxy-core` 为每个代理 server 的 session 与 WebSocket 捕获队列共享 `CaptureBudget`（默认 256 MiB，按 payload 驻留字节计；估算必须计入 trailers、`timing_source` 与 trace 结构体的内部字符串字节，不得只按结构体壳统计）。pending 捕获只用 `try_send`，准入时必须同时预留该会话 terminal 的字节额度（8–64 KiB，默认 64 KiB）与两个会话队列槽（pending 一条、terminal 一条）；预留不可用/预算满/队列满则直接丢弃 pending 并记结构化日志。**不变量：已入队 pending 的 terminal（`status_code>0` 或 `failure`）必然入队**——不再等待共享预算/队列，完整详情放不下时按确定性顺序降级为不带正文的终态记录（保留 session id、状态/失败标记，并补 `capture_terminal_unmarked` 兜底）；无 pending 预留的 terminal 仍最多等待 `TimeoutKind::CaptureSend`（100 ms），超时丢弃。`streaming` 的 completion 接收方消失时也必须补发 terminal，不得让 pending 悬空。`CaptureReceiver` 在消息离开队列时释放字节并归还会话槽；`ws_upgrade` 的 relay 必须走带预算的 `relay_websocket_frames_with_budget`，WS 共用字节预算但不占 session 预留。极端情况（进程崩溃/强杀、collector drain 超时 abort）仍可能留下 pending-only 行，未由该内存不变量覆盖。
- **relay 有界写入**：CONNECT 盲转发与 WebSocket relay 的每次写都必须有进度感知的有界等待：一次写入无进展达到对应 idle 窗口即终止 relay 并释放连接 permit；持续有进展的慢写不能按整体墙钟时间误杀。`shutdown()`/Close 应答同样受该窗口约束。**预隧道写**（CONNECT 200 应答与纯文本错误响应）统一走 `write_pre_tunnel_bytes`：以 `TimeoutKind::PreTunnelWrite`（默认 30 s）为总上限，超时按写失败处理并释放连接 permit，不得无界挂起。
- **SSE 流式与规则范围**：`Content-Type: text/event-stream` 且非 HEAD/1xx/204/304 的响应走流式。流式门控（`streaming::response_mode_for_request`）只组合各规则族的能力判定：response 脚本匹配复用 `response_script_rules_match`（与执行管线同一匹配源，不在门控内复制匹配条件），断点用 `BreakpointManager::should_break`，rewrite 动作由 `RewriteActionType` 枚举分类；未知或畸形历史 rewrite 动作 fail-closed，强制完整缓冲并在执行时记录结构化 error trace/日志，不会当作 header-only。response 阶段仅响应头改写与已知非正文动作（query/redirect 跳过）可流式（头在转发前修改）；body 字段改写（`fields`/`existingFields`）可流式并按完整 SSE 事件增量转换（支持 CRLF/LF/CR、多行 data、开头 UTF-8 BOM；末尾单独 CR 立即结束当前行并尽快交付已完成事件，跨分片配对 LF 原样保留以维持未改写事件字节一致；改写事件重建时整段统一换行风格，避免混合 CR/LF 与末尾空行合并吞掉事件边界；单事件 1 MiB 输入上限，超限后原样透出并停止改写；独立 1 MiB 改写产物上限，超限事件回退原样；无待处理事件数据时注释行（`: keepalive`）立即透传，跨分片 CRLF 注释行保持字节与心跳节奏；改写输出按字节/事件逐个在取得下游容量后解析并交付（`transform_partial`），避免整帧放大结果先全部进入内存）；响应弱网可流式（延迟/丢包在响应头前处理，带宽按帧在泵内整形，限速等待不参与下游停滞超时计时）；响应脚本、响应断点与 body `replace` 整段替换仍需完整正文并缓冲。压缩响应命中 body 字段改写时降级缓冲，按统一的 Content-Encoding 链解析（`content_encoding_chain`，兼容多行同名头）解码后按事件逐个累加改写并返回明文 SSE，累计输出超过 20 MiB 时保留原始响应与编码头并在 trace 记录跳过原因；解码失败时原样转发并记录明确的 skip 原因；缓冲 SSE 字段改写与流式路径复用同一事件改写器，保证多动作按事件原子回退、trace 计数与正文一致；trace 按动作是否实际改变字节分别统计采用改写、已是目标值未变化、因单事件超限回退原样的事件数，只有未改变任何字节时才保留原压缩正文/编码头/完整性 trailers；整体累计超限仅回滚正文改写，独立响应头动作（含同一规则内已执行的头动作）及其 trace 仍生效，且不发布未交付的字段 before/after diff；缓冲路径只选择一次匹配规则并延迟到最终头集合确定后执行一次头动作（正文改写时先清理上游遗留元数据，再执行头动作），使显式 ETag 等优先级、before 状态与规则到期判定与流式路径一致且不会重复执行；正文改写为明文输出时（流式字段改写、缓冲字段改写及 replace 整段替换），尝试设置非 identity `Content-Encoding` 的头动作都会在两条路径被跳过并在 trace 记录未重新编码原因；同一规则内只有 replace 动作会在预扫描阶段提前标记必产出明文，fields 动作不阻止前置头动作修正 Content-Encoding 以便正确解码输入；跨规则已设置的非 identity 编码头若被后续头动作覆盖或最终被明文输出清理，会记录对应 trace 位置并在响应结束后将该头动作标为未交付（仅该动作时规则汇总改为 skipped）；覆盖与明文清理使用不同的 trace 原因，同时保留真正无操作替换的原始完整性头；SSE 执行器执行头动作时复用同样的覆盖追踪，使明文与 SSE 两条路径的覆盖原因与汇总状态一致。gzip 解压使用 `MultiGzDecoder` 解码全部串联成员，避免多成员响应只保留首段。流式解析器尾部与 trailers 必须先排入 DATA 再排 trailers。发出响应头前，若可能执行 body 字段改写，先移除上游 `Content-Length`、`Content-Encoding`、`content-md5`、`digest`、`content-digest`、`repr-digest`、`ETag`，再执行响应头改写动作（显式设置保留，framing 头由响应构建重算）。流式路径逐帧转发、捕获改写后正文的前 20 MiB、结束或断开后异步发送终态会话（含响应改写/弱网 traces）；headers 发出后的上游错误只能中止下游 body 并记录失败，不能再改写成 502。流式 body 由独立后台泵任务（`StreamingBody` + 有界 16 帧下游通道）驱动并持有 h1 生命周期，空闲上限同时约束上游静默和下游不读：即使 hyper 因客户端停止读取而不再 poll 客户端 body，通道满/上游静默超过 `ResponseBodyReadIdle` 也会终止流、释放上游连接/池租约并记录终态（下游停滞记 `client_write_stalled`，上游静默记 `upstream_timeout`）；客户端断开记 `client_closed`。
- **gRPC / gRPC-Web 流式与只读实时检视**：请求阶段 gate 允许时，gRPC 请求不受预读门槛影响，从首字节用 `StreamingRequestBody::from_start` 边转发边捕获；`RequestTeeBody` / `pump_stream` 将实际转发字节同步送入 `GrpcLiveTap`。`should_stream_response` 对 gRPC 响应放行 header-only 规则和响应弱网，但对命中 body 字段改写/脚本/断点/整段替换的响应保持缓冲，trailers-only 保持 HEADERS END_STREAM。流式 gRPC 等待响应头、上传安全网与响应泵使用共享 `GrpcActivity`（`TimeoutKind::GrpcIdle`，默认 10 分钟；仅双向都无数据进展才过期），下游完全停止读取的有界通道仍有 30 秒消费停滞上限。上游 HTTP/2 请求补齐 `TE: trailers`。`GrpcLiveStore` 仅桌面本地代理启用，每会话保留至多 256 帧 / 1 MiB、单帧 256 KiB、总共 32 个活动会话；帧结构快照不含载荷，单帧 Hex（前 1 KiB）/ 显式候选预览才按需读原始载荷。缓冲区只存在桌面进程内存，随流完成、清空/删除/淘汰/代理停止释放，不写库、不进 HAR / MCP / AI / 导出；完成后仍由已提交 completion 驱动离线解码。详见 §6.8 与 API 规范 6.15。
- **HTTP/2 正文改写与响应 trailers**：HTTP/2 与 HTTP/1.1 都支持请求/响应正文改写，改写后由 hyper 重算 framing。上游响应 trailers 在缓冲与流式路径都会以原始 `HeaderMap` 捕获进 `UpstreamResponse.trailers`（转发保留原始字节，会话展示单独转换为 `ProxyHeaderEntry`）；转发前对两种协议统一执行合法性过滤（移除伪头、逐跳/连接字段、路由/认证/载荷控制字段与非法头名值，保留 `grpc-status` 等），正文被改写时移除 `content-md5`/`digest`/`content-digest`/`repr-digest`/`etag`/`signature`/`signature-input` 等完整性字段。HTTP/2 直接转发；HTTP/1.1 仅当客户端请求带 `TE: trailers` 时转发，且 `Trailer` 声明必须在 `build_hyper_response_from_upstream` 的 hop-by-hop 过滤之后仅对协商客户端追加（流式路径依据上游 `Trailer` 声明预先生成，缓冲路径按实际转发名生成），未协商或未声明时仅会话捕获并记录原因；会话捕获保留全部合法已捕获字段，不因下游声明名单或 `TE` 协商而缩减。
- **响应临时文件**　`aiproxy-response-spool` 按进程创建带锁目录。Unix 目录权限为 0700，文件为 0600。每个进程默认上限 1 GiB，分块写入前增量预留，释放文件时归还配额。启动时只回收能成功取得所有权锁的遗留实例。创建文件时校验目录所有权，目录失效后换用新目录，旧响应继续持有各自的锁。每隔至少 5 分钟在创建文件时检查本实例目录，清理超过 6 小时且未登记为活动响应的文件。
- **系统代理生命周期锁与失败安全**：`start`/`stop`/`enable` 与退出清理按 `proxy_op_lock → system_proxy_op_lock` 顺序串行化；独立 `disable` 只取 `system_proxy_op_lock`。退出清理对两把锁各等待最多 5 秒，超时记 error 后 best-effort 继续恢复（平台 restore 命令自身无独立超时）；连 `proxy_op_lock` 都未取得时（in-flight enable 可能晚到 apply），恢复成功后必须**保留 pending 快照**并返回 `RestoredPendingRetained`，不得清除唯一恢复路径。KDE 读取原配置必须区分命令失败/非零退出、键缺失（sentinel）与空值：任何读取失败都中止 enable，绝不能在 restore 时删除用户原键；apply 失败且回滚成功才清理 pending，回滚/重试失败则保留 pending 与 warning；disable/退出恢复成功但 pending 清除失败必须携带/记录 `systemProxyRecoveryWarning`。启动恢复前校验 schema/platform/`captured_at`（拒绝非法或超前 >24h 的未来时间）并跳过 `invalidated` 记录，校验失败不得调用平台 restore。数据库打不开（含迁移失败、版本过新）时，在已取得数据目录所有权、返回原数据库错误之前，使用同一个 `app_data_dir` 下的 pending 快照执行独立恢复：不创建 `AppState`、不打开或迁移数据库，仍沿用同一核心的读取、元数据校验、平台 restore、成功后删除或失效标记、失败保留语义与结构化日志；正常启动成功时只由常规入口恢复一次，独立入口不覆盖原数据库错误。
- **摘要缓存与淘汰**　`SessionCache` 用 `HashMap` 按 ID 更新摘要，`VecDeque` 保存首次加入顺序。批量写入直接取回淘汰的摘要，只检查这些 ID 是否在同批重新加入。普通写入无需克隆全部历史。淘汰提交失败时把摘要恢复到队首并重发 `session-upsert`，下次写入重试。
- **定向删除**　`delete_sessions_except` 在会话生命周期锁内核对保留目标的缓存与数据库记录，缺失时返回 `SESSION_NOT_FOUND`。定向删除和淘汰在 SQLite 提交成功后才清理正文、发出移除事件，并记住已删除且仍在等待终态的 ID。迟到的终态被丢弃后释放对应 ID。其他请求继续写入。定向删除提交后正文清理失败返回 `BODY_DELETE_FAILED` 和 `sessionsDeleted=true`。
- **全量清空**　代理在首次捕获时记录进程内单调递增的代数，同一会话的 pending 和终态共用该值，终态出队后释放记录。桌面端在生命周期锁内推进代数并先发 `sessions-cleared`。会话及测试时间线在同一 SQLite 事务内清理，提交后才采用新代数作为最低可接受值并回收正文。提交后发出 `sessions-clear-committed`，前端释放回滚快照。事务失败时通过 `sessions-restored` 恢复缓存、容器归属、标记、排序和已知完成序号，继续接受前一代消息。采集器对跨代批次逐项过滤，避免按等待消息时的代数丢弃整批。
- **WebSocket 消息**　握手与帧通过不同通道传递。若父会话未就绪，桌面采集器先分批处理接收该帧时已经排队的会话。容量为 64 的写入队列按接收顺序消费帧，在生命周期锁内核对父会话、提交帧并发出 `ws-message`。正常停止时排空队列，强制停止时随采集器取消写入循环。 前端合并快照和后续事件时按帧 ID 去重。
- **活动工作区贯穿前端**：Rules/Throttling 的列表、保存、删除、批量更新、新建草稿与缓存键均显式使用 `useActiveWorkspaceId()`（`activeWorkspaceId ?? "default"`）；切换工作区/Agent 修改工作区后必须失效全部 workspace-scoped 查询前缀。共享的 query key 位于 `src/lib/workspace-query-keys.ts`，活动工作区 hook 位于 `src/hooks/use-active-workspace.ts`，避免新增 feature 间依赖。导入预览在打开文件时捕获目标工作区并作为 prop 传入（页面常驻挂载时不得在组件挂载时冻结工作区）；跨工作区导入的 throttle profile 只在目标工作区已存在时保留 id，否则生成新 id 并重映射规则，未导入/保存失败/目标不存在的 profile 所依赖规则不得保存为悬空引用（`planImportedThrottleImport`）。弱网运行统计（Hits/Drops/Delay）是进程级累计、无工作区维度，使用单一全局缓存键 `THROTTLE_STATS_QUERY_KEY`，不放进 workspace-scoped key 集合；Throttling 页明确标注该口径。工作区切换导致的编辑器重置必须通过页面公告（`useWorkspaceSwitchNotice`）告知用户，不得静默丢弃草稿；断点规则与工作区无关，不得纳入 `key={activeWorkspaceId}` 重挂载范围。
- **会话派生缓存一致性（0-D）**：clear/delete/import 必须推进 `["sessions"]` 列表 generation（同步取消在途列表请求，旧响应返回空快照/旧代标记），并在完成后清理 `["insights"]`；`sessions-removed`/`sessions-restored` 同样推进/标记 generation。缓存上限淘汰发出的 `session-remove` 只能清 insights 与移除该行，**不得递增列表 generation 或取消在途列表请求**；已淘汰 id 通过 session tombstone 从延迟列表响应与页面 seed 中过滤。`["sessions"]` 禁用 structural sharing 以保留 generation 标记，并用最新接受快照内容兜底；页面 stale 重试按 generation 记录并允许再次变化/失败后重试。无 active session 时 Insights 强制空结果，不沿用 `keepPreviousData` 旧数据；HAR 导入最多保留 100 条导入会话，超出时淘汰 id 必须同时从 query cache、detail cache、容器 store、选中状态和页面树移除。共享 helper 位于 `src/lib/session-cache.ts`，避免新增 feature 间依赖。
- **键盘与可访问性（0-E）**：会话树使用单一 `Tab` 入口 + `role="tree"`/`treeitem` + `aria-activedescendant`；`↑/↓/Home/End` 遍历全部可见行（host、branch、Encrypted 分组、会话叶与加密隧道），`Enter/Space` 切换展开或选择，`←/→` 折叠/展开或移到父/首子行，并用 `virtualizer.scrollToIndex` 滚动目标行，禁止依赖 rAF 查询 DOM。loading/空态/Alert 不得作为 `role="tree"` 的子节点。WS Messages 的选中项只从 filtered 列表解析；筛选隐藏选中项时清空选择并显示筛选空态/清除筛选；WS 行可键盘激活；虚拟窗口卸载选中行时必须仍有可 Tab 进入的已挂载 option。所有可见复制操作走统一 `copyText` helper，只有剪贴板写入成功才提示成功，缺失 API/拒绝必须提示失败并记录日志。
- **IPC 会话读取错误语义（O-4）**：`load_session_detail_for_ipc` / `load_session_summary_for_ipc` 只在真正无行时返回 `Ok(None)`；DB 查询、IO 或行内 JSON 字段（headers/cookies/query、body ref、timing、trailers）解码失败必须返回 `Err`（`INTERNAL_ERROR`，锁 poison 仍 `DB_POISONED`）。`get_session_detail` / `get_session_detail_content` 只有 `Ok(None)` 才返回 `SESSION_NOT_FOUND`；损坏行与 DB 失败不得伪装成不存在，导出/批量读取按 `Err` 计入 failed 而非 missing/skipped。
- **大上传流式透传（P1-2）**：请求体读取前按规则快照 gate（`request_body_gate_with_throttle_manager`）：任一匹配的请求阶段 rewrite / Map Local / request script / request breakpoint / request throttle、**任意 response 阶段 script**（`onResponse` 可读取请求体）或 WS upgrade 必须走完整缓冲（`Limited(20 MiB)`，超限 413 并带原因）。仅命中纯 Map Remote 时，gate 用同一份规则快照与同一 Map 选择逻辑生成候选映射请求，按映射后的目标评估请求脚本、response 阶段 script、请求断点与基于真实 throttle manager 重选的请求阶段弱网，均不命中才走 `StreamTee`（候选构造失败保守缓冲/413；映射目标上的仅响应弱网保留并须按映射后目标执行）；流式路径在拨号前直接应用门控选出的唯一 Map Remote 规则一次（不再重新匹配；复用同一 trace 构造，单条 success trace，原目标不重发），并携带映射后重选的 throttle selection 进入响应门控。其余走 `StreamTee`，`Content-Length > 20 MiB` 时首字节即流式转发，chunked/未知长度先预取至 20 MiB 后流式交接；允许流式的 gRPC 请求例外，始终从首字节转发，不等待 EOF/20 MiB 预读。捕获只保留前 20 MiB，`truncated=true`；完整流式上传的 `sizeBytes` 为客户端总大小，部分/未完成上传保留实际已读字节，仅“body 完全未 poll 上游即提前响应”时以声明的 `Content-Length` 回退 `sizeBytes`，且 `truncated` 在未完成或声明长度大于已捕获时置真；零字节前缀但 truncated 且 size>0 仍产出空内容的 `requestBody` 供 UI/Repeat 识别。内存上界约 20 MiB 前缀 + 单帧（chunked handoff 瞬时约 2×前缀）。h1/h2 共用入口 send-meta 快照与两阶段超时：body 阶段为 `ClientBodyRead` 停滞（408 + 已转发前缀）＋ `ClientBodyRead+UpstreamRequest` 组合安全网；普通请求 body 干净完成后重新获得完整 `UpstreamRequest` 预算等待响应头（不得与 body 超时叠加放大），流式 gRPC 则继续使用共享 `GrpcIdle` 双向空闲预算；h2 流式 body 不重试。上游早响应按上述元数据口径收尾，不得当作完整/无 body；捕获 pending/terminal 仍走既有预算与终止态规则。
- **命令异步边界（P1-3）**：所有做 DB/文件/子进程/网络/大 JSON/CPU 重活的 Tauri 命令必须是 `async fn` 并经 `run_blocking_command` 下放；仅纯内存/极短 getter 可保留同步并进入 `scripts/sync-command-allowlist.json`。`apps/desktop/src-tauri/src/commands/sync_command_audit_tests.rs` 与 `scripts/check-sync-commands.mjs`（CI verify 步骤）共同执行 allowlist 与阻塞 token 门禁；新增同步命令或 allowlist 陈旧会使门禁失败。命令名、输入/输出/错误 JSON、事件顺序与系统代理锁序不得因迁移改变；`compose` 的 multipart 文件构建/base64 解码同样在 blocking 线程执行。
- **MCP 读取字节预算与权限（P1-6/O-1）**：`get_websocket_messages`、`get_session_fields` 与 `get_session_body(part="both")` 必须在查询/组装阶段按 `maxResponseBytes` 预算早停：WS 先取元数据与 payload 字节长度，仅在剩余预算内按 UTF-8 安全前缀读取/脱敏，截断用 `payloadTruncated/payloadTruncatedReason/payloadReturnedBytes` 与 `meta.truncatedReason="responseBudget"`，并置 `redactionDegraded=true`——截断前缀不得整文档结构化脱敏，可见尾部切在未闭合字符串/裸词元中间时必须以 `[REDACTION_TAIL_MASKED]` 掩码收尾，避免敏感值前半段泄露；`nextCursor` 指向最后返回项之后；fields 预算停止返回 `data.hasMore=true` + `data.nextSessionIndex`（本次 `sessionIds` 续查下标），抽取限额用 `omittedByResultLimit`/`resultLimit`；最小项都放不下才顶层 `RESULT_TOO_LARGE`。所有正文/字段读取模式统一要求 `readSessions` + `readBodies`，raw/base64 另需 `readRawBodies`（保留临时授权流程）；`get_websocket_messages` 仍只要求 `readWebSocket`。
- **WS 大帧与导出预算（P1-6）**：WS 消息面板格式化结果必须单次计算并复用；Hex 视图只对显示预算（当前 32,768 行/512 KiB）生成前缀与计数，不构造完整 hex 字符串常驻，DOM 继续使用虚拟窗口；复制时再按需生成完整 hex（`formatHexDumpAsync` 分块生成、块间让出主线程，进行中禁用复制按钮，输出与同步版逐字节一致），保证复制内容完整并显示截断提示。HAR 导出不得把整批大 Body 预先全部写入 QueryCache：按批惰性加载，每个方向只取 text 或 base64 一种表示（非文本回退 base64，不请求 raw/不写缓存），序列化后释放引用；每 Body 20 MiB 导出预算按 UTF-8/base64 安全截断并在 HAR `comment` 标明截断/捕获截断；输出紧凑 JSON（合法 HAR 1.2）。`getBodyText` 只返回 `inlineText`，不得将 base64 经 Latin-1 转字符串作为文本；二进制保存/复制需要原始字节路径。
- **Repeat 防重入与二进制正文（P1-7）**：Repeat 按源 `session.id` 维护进程内在途锁（并纳入首击生成的 pending session 别名），进行中禁用 Repeat 按钮/菜单；请求结束、失败、取消或 truncated 拒绝时释放锁。捕获正文 `truncated=true` 时拒绝 Repeat。`ComposedRequestInput.bodyBase64` 经 Rust 解码后走原始字节 `send_direct_request_bytes`，不得经 UTF-8/Latin-1 往返；解码前按编码长度预估并拒绝超过 64 MiB 的载荷（`INVALID_INPUT`），HAR 导入单条正文同样受 64 MiB 预算约束（超限以 `bodyTooLarge` + 条目号拒绝）；由捕获的已解码正文重放/载入 Compose 时剥离 `Content-Length`、`Transfer-Encoding` 与过期的 `Content-Encoding`（及失真校验头），保留 `Content-Type`，长度由发送层按真实字节重算。base64-only/非文本请求在 Compose 中只读并原样发送，不显示可编辑文本。
- **运行时契约（P1-8/O-7）**：Agent Access、Automation、Workspace/Proxy Status、WS 消息/连接状态、Agent grant/control 事件与证书状态/诊断的 IPC 边界必须有运行时 parser/guard；禁止裸 `invoke<T>`/`as T` 将未知载荷送入 UI。坏/缺字段/旧枚举按命令返回结构化错误或按事件跳过并记录有界告警（不回显全量敏感载荷）；可选字段按显式缺省/合法/非法处理。共享 fixture 位于 `packages/shared-types/src/contract-fixtures/`，关键 DTO 的 TS parser 测试需与 Rust 序列化形状对齐；`SessionDetailPayload.failure` 等 Rust→TS 漂移需契约测试捕获。
- **TLS 信任三态与 CA 私钥 ACL（O-2/O-3）**：平台信任探测必须返回 `TrustStatus::{Trusted, NotTrusted, Unknown(TrustProbeError)}`（命令/权限/读取失败为 Unknown，不折叠为明确未信任）；只有明确 NotTrusted 才驱动安装/信任流程，Unknown 在证书页/诊断/SetupWizard/状态栏显示“无法验证+原因+重试”，不提示重装。Rust `CertificateStatus`/`SetupDiagnostic`/`CertificateStateSnapshot` 透传 `trustCheckFailed`/`trustError`，代理验证 Unknown 用 `CERTIFICATE_TRUST_CHECK_FAILED`。Windows CA 私钥与目录写入/加固必须显式收紧为当前用户 owner-only（先清旧显式 ACE，再禁继承仅授权 owner），任何 ACL 失败 fail-closed、清理本次产物并结构化报错；Unix 保持 0600/0700。
