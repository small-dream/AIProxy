# AIProxy PRD

## 1. 文档信息

- 产品代号：`AIProxy`
- 文档类型：产品需求文档（PRD）
- 当前阶段：`P0 功能闭环 / 商业化前产品化`
- 文档状态：`Living Spec v1.1`
- 适用范围：桌面端跨平台代理抓包工具

## 2. 产品概述

### 2.1 产品定位

AIProxy 是一款面向开发者、测试工程师与平台团队的跨平台代理调试工具，核心目标是提供与 Charles 同等级别的 HTTP/HTTPS/WebSocket 抓包、分析、重放、改写与网络模拟能力，并以独立的 Material Design 桌面体验重构交互效率。

下一阶段优先服务移动端开发者与 QA，让开发、QA 和 AI Agent 复用同一次操作的网络证据，完成差异定位、受控验证与跨版本复查。选择依据见[产品分析与发展方向](PRODUCT_STRATEGY.md)，计划能力与当前实现分开记录。

### 2.2 核心价值

- 一站式完成抓包、分析、改写、重放、Mock 与弱网模拟
- 降低 Web、移动端与桌面客户端的网络调试门槛
- 通过代理预设与规则中心提升团队协作与复现效率
- 用跨平台统一产品替代碎片化调试工具链

### 2.3 目标受众

- 前端工程师：定位接口、缓存、Cookie、跨域、静态资源问题
- 后端工程师：复现请求、观察 Header / Body / 状态码 / Timing
- 测试工程师：断点修改、Mock、弱网、回归验证
- 移动端工程师：抓取 App HTTPS 流量并分析会话内容
- 平台/安全工程师：做链路审计、代理诊断与协议层排障

## 3. 目标与边界

### 3.1 项目目标

- 在 `P0` 阶段完成可用的本地代理调试闭环
- 支持 Windows、macOS、Linux 三端一致体验
- 支持 HTTP、HTTPS、WebSocket 的核心抓包与分析能力
- 支持代理预设、规则、证书与会话存储等长期使用能力
- 支持中文、英文双语界面，并默认跟随系统语言

### 3.2 非目标

以下能力不纳入首个可交付版本：

- 云端协作平台
- SaaS 账号体系
- 企业级集中式策略下发
- 深度安全扫描与漏洞检测
- 全量替代 Postman / API 文档平台
- 反向代理（入站服务端 / Listen）模式：聚焦正向代理调试闭环，不做反向映射服务器
- Block / Allow List 域名级黑白名单：暂不纳入，屏蔽类需求由 Focus / Ignore 视图状态与 SSL 逐域名策略部分覆盖
- Repeat Advanced 高级重放（并发 N 次、编辑后批量重发）不单独实现。顺序回放由[路线图](NEXT_6_MONTH_ROADMAP.md)中的 Scenario Replay 承接
- 在代理抓包链路内注入或改写双向流载荷、Protobuf 字段改写 / 脚本注入、gRPC 服务端反射、`.proto` 编辑/同步、自定义 include 根或远程依赖拉取，以及 headless（独立抓包）模式下的字段解码：实时 gRPC 只读检视、Compose 主动直连 gRPC 客户端与本地根 `.proto` 源码编译导入已实现，解码范围见 §9.12

## 4. 使用场景

### 4.1 场景一：接口调试

用户启动本地代理后设置系统代理，访问目标网页或 App，实时查看请求列表并定位失败请求，查看请求与响应体，必要时重发请求验证结果。

### 4.2 场景二：资源替换与 Mock

用户在规则中心配置 `Map Local`、`Map Remote` 或 `Rewrite` 规则，将远程资源映射为本地文件、测试环境地址或伪造响应，用于联调与前端开发。

### 4.3 场景三：边界行为验证

用户开启断点，在请求发送前或响应返回前暂停，修改 Header / Query / Body / 状态码，再决定放行或丢弃。

### 4.4 场景四：弱网与性能回归

用户启用带宽、延迟与丢包配置，模拟不同网络环境验证应用稳定性与加载体验。

## 5. 用户故事

本节 P0、P1 沿用初始 MVP 的需求分层。本周期优先级与验收以[半年路线图](NEXT_6_MONTH_ROADMAP.md)为准。

### 5.1 P0（必须有）

#### US-001 启动代理

作为开发者，我希望一键启动本地代理并查看运行状态，以便立即开始调试网络请求。

#### US-002 系统代理管理

作为开发者，我希望在应用内快速开启或关闭系统代理，以减少手动配置成本。

#### US-003 HTTPS 解密

作为开发者，我希望安装并信任根证书后查看 HTTPS 明文流量，以定位真实业务接口问题。

#### US-004 会话列表抓包

作为开发者，我希望实时看到请求列表，包含方法、域名、路径、状态码、大小、耗时与协议，以便快速筛选问题请求。

#### US-005 会话详情查看

作为开发者，我希望查看请求/响应头、Body、Cookie、Query、Raw 与 Timing，以便完整分析链路细节。

#### US-006 搜索与过滤

作为开发者，我希望根据关键词、域名、方法、状态码等条件过滤请求，以便在高流量场景下快速定位目标。

#### US-007 重发请求

作为开发者，我希望对历史会话执行重复请求，以复现问题并验证修复。

#### US-008 构造请求

作为开发者，我希望手工编辑请求方法、URL、Header、Body 并发送，以便做接口验证与边界测试。

#### US-009 断点拦截

作为开发者，我希望在请求或响应阶段暂停并修改内容，再决定放行，以便调试复杂场景。

#### US-010 规则改写

作为开发者，我希望使用 Rewrite / Map Local / Map Remote 规则替换请求或响应内容，以支持联调、Mock 与资源调试。

#### US-011 DNS 映射

作为开发者，我希望将指定域名映射到自定义 IP 地址，以便在不修改代码或系统 hosts 文件的情况下切换后端环境、联调灰度服务或验证多环境部署。

#### US-012 会话保存与导出

作为开发者，我希望保存、导出和重新加载会话，以便复盘、共享和留档。

#### US-013 弱网模拟

作为测试工程师，我希望模拟不同网络条件，以验证应用在低速、高延迟和丢包环境下的表现。

### 5.2 P1（增强项）

- 代理预设模板与项目级配置（当前通过 Settings 中的 Proxy Presets 管理基础配置，模板共享待后续版本）
- WebSocket 消息查看、过滤与重发（当前已实现消息查看、搜索与活跃连接注入，WebSocket 脚本化仍为后续方向）
- 导入导出 `HAR`、`cURL`、`Postman`
- HTTP/2 会话捕获与展示已实现。TLS ALPN 协商 `h2` 后将 stream 映射为 Session，设置页可回退 HTTP/1.1。HTTP/2 与 HTTP/1.1 均支持正文改写，响应 trailers 会捕获并按下游协商透传，详见 §9.1
- Protobuf / gRPC 解码与调用已实现（2026-12-20）：覆盖 descriptor set 导入与会话级类型确认、Inspector 帧 / Hex / Decoded 视图、`grpc-status` 与终止可信度判读、Compare 可见字段差异与 schema 差异、HAR 显式解码扩展、MCP 只读工具与旧工具 `decode: "protobuf"` 扩展。桌面代理还会对进行中的 gRPC / gRPC-Web 会话流式转发请求与响应，并在 Inspector 显示有界的实时帧时间线、方向筛选、暂停和单帧显式预览；Compose 的 gRPC 模式可用描述符直连发送一元、服务端流、客户端流和双向流 RPC，编辑 Protobuf JSON/metadata、半关闭、取消并逐条查看响应，直连调用不写入会话或 MCP。离线字段证据仍只来自已落库完成会话。不提供 headless 字段解码，详见 §9.12
- Scenario Replay 场景回放规划中，从选中会话生成回放场景，支持环境变量、顺序执行、断言与失败定位
- TypeScript 脚本化规则引擎（HTTP/HTTPS 请求与响应阶段，单文件脚本，严格沙箱，支持日志与数据提取）
- API Collections 与环境变量（当前已实现集合、请求项、从 Session 保存、变量替换与批量执行）
- 请求 / 响应 Diff 对比与 AI 总结（当前已实现发布硬化版：Compare 独立页面、Sessions 右键入口、OpenAI-compatible 模型配置、默认脱敏 AI payload、Body lazy diff、截断可见提示、body size guard 与 binary body 明确状态）
- 规则模板共享
- 轻量插件系统
- 流量统计与聚合分析面板已实现首版。Insights 独立页面支持概览卡片、Host 维度分析、状态码和方法分布、慢请求排名

## 6. MVP 范围

### 6.1 必做模块

- 代理启动 / 停止
- 系统代理开关
- 证书生成与信任指引
- 首次运行设置引导(首启向导 + 常驻设置清单):引导新用户走通"生成根证书 → 安装并信任 → 启动代理 → 开启系统代理/手动配置",完成口径以 `captureReady`(能抓到第一条 HTTPS 流量)为准;移动端/模拟器抓包(Android via adb / iOS via simctl / HarmonyOS NEXT via hdc)作为进阶可选步骤,自带 preflight 前置检查与排障闭环
- 会话捕获列表
- 请求详情与响应详情
- 搜索过滤
- Repeat
- Compose
- Breakpoints
- Rewrite / Map Local / Map Remote
- DNS 映射 / Host Override
- Throttling
- 会话持久化
- Protobuf / gRPC 离线解码（会话级类型确认、Inspector、Compare、HAR 显式扩展与 MCP 只读）

### 6.2 可延后模块

- 插件系统
- 团队共享规则
- 云同步
- 高级脚本运行时（多文件工程、依赖管理、WebSocket 脚本化、外部能力扩展）

> 统计分析已在 Insights 页面提供，当前范围见 §5.2。

## 7. 业务流程

### 7.1 核心业务流

```mermaid
flowchart TD
    A[启动应用] --> B[检查或切换代理预设]
    B --> C[检查证书状态]
    C --> D{证书已信任?}
    D -- 否 --> E[生成根证书并点击 Install Certificate]
    E --> F[完成系统信任]
    D -- 是 --> G[启动本地 HTTPS 代理]
    F --> G
    G --> H[设置系统或设备代理]
    H --> I[开始捕获流量]
    H --> I[会话列表实时展示]
    I --> J{选择操作}
    J --> K[查看详情]
    J --> L[过滤/搜索]
    J --> M[Repeat]
    J --> N[Compose]
    J --> O[Breakpoint]
    J --> P[Rewrite / Map]
    J --> Q[Throttling]
    K --> R[验证并定位问题]
    L --> R
    M --> R
    N --> R
    O --> R
    P --> R
    Q --> R
    R --> S[保存或导出会话]
```

### 7.2 规则调试流程

```mermaid
flowchart LR
    A[创建规则] --> B[设置匹配条件]
    B --> C[配置动作]
    C --> D[启用规则]
    D --> E[请求命中规则]
    E --> F[展示命中结果]
    F --> G[用户调整规则并再次验证]
```

## 8. 信息架构

### 8.1 一级导航

- Sessions
- Insights
- Compose
- Collections
- Compare
- Rules（统一承载 Breakpoints / Rewrite / Map Local / Map Remote / DNS Mapping / Script Rules）
- Throttling
- Certificates
- Settings

内置文档属于帮助内容，通过 **帮助 → AIProxy 文档** 打开，不作为一级导航项。

### 8.2 主工作台结构

- 顶部：代理状态、代理预设切换、全局搜索、系统代理开关
- 左侧：一级功能导航
- 中间：抓包主工作台
- 主工作台左侧：按 `domain / host` 分组的树形会话浏览区，展开后展示请求项
- 主工作台右侧：当前选中请求的详情检查器
- 底部：代理状态栏与系统提示

### 8.3 国际化与语言策略

- 首批支持 `简体中文` 与 `English`
- 应用首次启动默认跟随系统语言
- 用户可在 `Settings` 中切换语言，并可恢复为“跟随系统”
- 所有核心页面、全局壳层、证书说明、会话检查器与规则配置文案均需支持双语
- 语言切换属于应用级偏好，不绑定代理预设

## 9. 功能需求明细

### 9.1 代理与抓包

- 可配置监听端口
- 支持启动、停止、重启
- 支持显示代理状态、证书状态、系统代理状态
- 支持 HTTP / HTTPS / WebSocket 捕获
- 已支持 HTTP/2 捕获。TLS ALPN 协商 `h2` 后将 HTTP/2 stream 映射为 Session，Inspector 可展示伪头及已记录的尾部字段，HAR 导出记录实际 HTTP 版本。设置页可关闭 HTTP/2 回退 HTTP/1.1 排障
- HTTP/2 与 HTTP/1.1 都支持请求/响应正文改写（含 JSON 字段改写）。上游响应 trailers 会捕获到会话；HTTP/2 直接透传，HTTP/1.1 仅在客户端 `TE: trailers` 且上游声明 `Trailer` 时透传，非法字段与正文改写后失效的完整性字段会被过滤
- SSE 响应支持流式化的响应头改写、body 字段改写（按事件增量转换，单事件 1 MiB 上限）与响应弱网；压缩 SSE 命中字段改写时降级缓冲并按事件改写。响应脚本、响应断点与整段替换仍需完整正文并缓冲；逐事件查看 UI 与 gRPC-Web 正文 trailer frame 仍属后续范围
- 支持上游（链式）代理：将抓包流量经由 HTTP CONNECT / HTTPS / SOCKS5 上游代理出网，适配「手机连 AIProxy 抓包、由本机规则代理负责实际出网」的场景；提供绕行列表与连通性测试，会话详情标注每条请求是直连还是经由上游代理
- 支持逐域名的 SSL 代理策略（对标 Charles SSL Proxying Settings）：include / exclude 两级列表决定哪些域名解密，未解密的域名仍正常盲转发。每个列表带总开关、每条规则带独立开关，可随时在「只看某个域名」与「解密全部」之间切换而无需删除/重加规则。默认解密全部并预置一份已知使用证书绑定的域名排除表，使 TikTok、iCloud 等 App 在开启抓包时仍可正常使用
- 支持发现被 Include 白名单挡在解密之外的域名 — `已实现`：开启 Include 总开关后，未命中启用规则的盲转发 CONNECT 会在 Sessions 左侧进入独立的 **Encrypted** 分组（按规范化 `host:port` 聚合），右侧 Overview 展示未解密原因、连接状态与双向流量，并可通过右键菜单将该域名加入 Include。该能力只覆盖 Include 未命中，Exclude、`sslBlindHosts` 与全局关闭 SSL 解密仍刻意排除在外。记录仅保留在本次应用运行期间，随会话清空一起清除

#### 9.1.1 独立抓包与 Agent 只读分析

开发者可在 Windows、macOS、Linux 终端或 CI 前台运行 `aiproxy-capture`，无需桌面环境。测试客户端显式使用本机代理。支持 HTTP、WebSocket 和按主机选择的 HTTPS 解密；不接管系统代理，不自动安装证书。每次启动生成独立运行标识，只有正常停止并排空写入的运行可被 `verify` 只读检查；检查用版本化草稿/已确认案例评估状态码、JSON 路径和耗时，证据缺失、截断或无法解析不能通过，并输出脱敏 JSON 与 JUnit。每次测试可使用独立目录，停止和重启均保留会话。终端还可执行固定的 Android ADB 动作（列设备、推送证书、设置/清除代理），并通过 `run --usb` 用 `adb reverse` 将设备流量经 USB 转发到本机回环代理，从而不依赖同网段 Wi-Fi；该流程只在代理和转发成功后报告就绪，退出时清除仍等于本次写入值的设备代理，并对反向映射做带告警的尽力清理（adb 只能按设备端口删除，无法原子比较并删除），不开放任意 adb 命令透传，也不自动信任证书或 root 设备。用户通过终端授权后，现有 MCP 客户端可以等待新请求、按运行筛选、查看脱敏字段并引用会话 ID。仅当该目录明确允许 `controlCapture` 时，MCP 可以启动和停止自己拥有的独立回环抓包，不能接管终端运行；明确允许 `manageRules` 时可创建和删除随该运行消失的临时响应头、响应正文和本地文件映射规则。重发仍不在本期。桌面安装包同时附带同版本 CLI，并在设置诊断中展示其路径供终端使用。

### 9.2 会话列表

- 支持实时流式追加
- 支持搜索、过滤、清空。各会话容器可按抓包顺序（默认）、最新优先、耗时最长优先或体积最大优先排列同一主机、同一路径目录下的请求，保留分组与选中项。
- 单条请求可独立置顶与标记。置顶的请求排在同级请求之前，标记只显示旗帜。两项按会话 ID 在当前容器内生效，随删除、回收、清空或关闭容器而移除，不影响导出、自动回收或 MCP 测试时间线。
- 连接失败保留失败信息。等待两分钟仍未收到终态的请求继续显示等待提示，保留详情与真实状态码，避免将长流误判为 HTTP 504。
- 「清除其他会话」只允许保留仍有效的目标。临时请求行不可执行此操作，保留 HAR 导入项时按明确列出的其他会话 ID 删除。
- 默认以 `domain / host` 为一级分组展示
- 分组节点支持展开 / 收起，并显示该分组下的请求数量
- 组内请求项至少展示：方法、路径、状态码、耗时、协议、时间
- 在分组展开视图之外，预留切换到表格 / 平铺列表视图的扩展位
- Encrypted 分组位于普通域名与 Unfocused 之后，默认折叠；无可见记录时隐藏，仅有加密连接时仍可清空会话。加密域名选中态与普通会话选择互斥，右侧切换为隧道 Overview

- 测试者可给一轮回归命名，由 MCP 在每条用例开始前打标记。测试者可按标记回看当时发起的请求及请求详情；时间线与本机会话一起清理，不单独持久化。

### 9.3 会话详情

- Overview
- Contents
- Request Headers / Body / Raw
- Response Headers / Body / Raw
- Query / Form / JSON 友好展示
- Cookies
- Timing（含 WaterfallChart 水平堆叠条形图，展示全部 7 个 timing 阶段）
- Timing 来源标识（`timingSource`）：区分代理捕获、Compose 发送和 HAR 导入的 timing 数据精度
- WebSocket 消息页签（P1 可先做只读）
- Protobuf 页签：仅 Protobuf / gRPC 会话显示；进行中的 gRPC / gRPC-Web 会话显示实时帧时间线，已完成后提供会话级类型确认、帧列表、解码 JSON 与 gRPC 终止状态；详见 §9.12
- 详情区默认与当前树形列表选中请求联动，不允许出现“选中态丢失”

### 9.4 Compose / Repeat — `已实现`

客户端流和双向 gRPC 调用允许先建立流再发送消息。空白输入省略首条消息，显式 `{}` 会发送一条空消息。

- 从空白构建请求 — `已实现`：Compose 页面提供 Method、URL、Headers、Body 编辑器
- 从历史会话复制请求 — `已实现`：Sessions Inspector 摘要栏提供 "Repeat" 按钮，点击后预填数据并导航至 Compose 页面
- 编辑 URL、Method、Headers、Body — `已实现`：Method 下拉选择、URL 输入框、Headers/Query 可编辑键值表、Body 文本编辑器
- 查看发送结果与 Timing — `已实现`：响应预览复用 Inspector 组件（Overview/Headers/Body/Timing 标签页）
- 导出为 `cURL` — `已实现`：前端纯函数 `generateCurlCommand()` 生成 cURL 命令并复制到剪贴板
- 从 `cURL` 导入 — `已实现`（2026-08）：解析 POSIX / Windows 风格命令，识别 method、headers、-d / --data-raw / --data-binary（多 -d 以 & 拼接）、-F（文本值 / @path 文件），bodyType 按 content-type 推断，-F 文件进入 multipart 附件列表
- 环境变量接入 Compose — `已实现`（2026-08）：Compose 顶栏共享环境选择器（与 Collections 同一活动环境），发送与 cURL 导出时替换 `{{var}}`，编辑器保留模板原文
- 保存到 Collection — `已实现`（2026-08）：Compose 顶栏 "保存到 Collection" 复用保存对话框，body 以模板原文存储，multipart 附件一并保存
- gRPC 主动调用 — `已实现`（2026-12-20）：Compose 顶部切换 `HTTP | gRPC`。gRPC 模式复用全局描述符库选择方法与 `.pb` / `.protoset` 或本地根 `.proto` 编译得到的输入输出类型，支持服务器 origin（http h2c / https TLS+h2）、自定义 metadata、标准 Protobuf JSON、一元/服务端流/客户端流/双向流、半关闭、取消与逐条响应/headers/trailers/终态；使用 `grpc-client-event` 增量推送，准备中和活动调用合计 16 个、32 条队列、单消息 4 MiB、前端最多保留 1024 条事件，消息历史预算 16 MiB，优先保留响应头、终态和最新消息。调用直连目标、不经过代理规则，不写 Sessions / Collections / HAR / MCP / AI；当前不提供服务端反射、TLS 跳过校验、保存 gRPC 请求到 Collections 或 gRPC-Web 目标

### 9.5 Breakpoints — `已实现`

- 支持请求阶段断点
- 支持响应阶段断点
- 支持查看与修改内容后放行
- 支持跳过、丢弃、Mock

实现说明：

- Rust 侧 `proxy-core` 提供 `BreakpointManager`，管理断点规则和暂停中的请求
- 代理管道在请求转发前和响应返回前各插入一个拦截点，使用 `tokio::sync::oneshot` 通道暂停 tokio 任务等待前端决策
- 前端通过 Tauri 事件 `breakpoint-hit` 接收拦截通知，通过 `resolve_breakpoint` 命令发送决策（forward/drop/mock）
- `BreakpointInterceptPanel` 组件以底部抽屉形式展示被拦截的请求/响应详情，支持编辑 headers 和 body
- Rules 页面提供断点规则管理：URL 子串匹配、方法过滤、阶段选择、启用/禁用
- 提供 "Break on All Requests" / "Break on All Responses" 快捷按钮一键开启全局断点
- HTTP 和 HTTPS (MITM) 路径均支持断点拦截
- 状态栏显示待处理断点计数指示器

### 9.6 Rewrite / Map

- Header 改写：支持 request / response 的 set / remove
- Query 改写：支持 request 阶段 set / remove
- Body 改写：支持 request / response 整段替换并设置 Content-Type，也支持字段模式按 JSON Path 修改/删除指定字段的值
- Redirect：支持 request 阶段目标 URL 改写，并可保留 path / query
- 多动作（R1，2026-08）：单条规则可挂 1..n 个按序执行的动作，动作卡片支持类型切换、添加、删除、上下移；`rewriteType` 由 `actions[0]` 派生，旧格式读写兼容
- 本地文件映射
- 远程地址映射
- Map 匹配方式（R6，2026-08）：contains / wildcard / exact / regex
- 优先级与启停控制
- Rewrite 命中日志与 before / after diff
- 从 Session 右键创建 Rewrite 规则草稿
- Rewrite 规则测试器：保存前验证 URL / Method / Stage 是否命中
- 无效组合保护：例如 response 阶段禁止 Query / Redirect

### 9.7 DNS 映射 — `已实现`

- 主机名模式匹配（子串匹配，非通配符展开；详见用户指南 DNS Mapping）
- 匹配方式（R6，2026-08）：contains / wildcard / exact / regex
- 映射到自定义 IPv4 / IPv6 地址
- 规则按 workspace 隔离
- 优先级与启停控制
- 持久化到 SQLite，重启不丢失

### 9.8 规则管理增强 — `已实现`（2026-08，评审 §4.6/§4.7）

- 字段级校验：空表单提交时错误定位到具体输入框（helperText），Alert 仅保留后端 saveError 与跨字段项
- 批量操作：多选后顶部批量条支持启用 / 禁用 / 删除（删除循环 + 汇总 toast）
- 拖拽排序：列表行可拖拽重排，优先级按 `(N - index) * 10` 重编，仅变更项落库
- 规则导入导出：单文件 JSON（rewrite / map / dns / script / breakpoint / throttle + profiles），导入预览后追加合并、默认禁用、全新 uuid
- 断点放行校验：Forward / Send Mock 前校验用户编辑过的 JSON body，坏 JSON 阻断并提示
- Throttle 规则匹配方式（R6）：contains / wildcard / exact / regex

实现说明：

- Rust 侧 `proxy-core` 提供 `DnsManager`，在代理管道的 5 个连接路径（HTTP forward、HTTPS blind tunnel、HTTP WebSocket、HTTPS WebSocket、HTTPS MITM）中解析 DNS 覆盖
- HTTP/HTTPS 转发通过 URL 重写实现（将 host 替换为覆盖 IP，保留原始 Host header）
- TCP 直连路径（blind tunnel、WebSocket）通过 `TcpStream::connect` 目标替换实现
- TLS SNI 保持原始 hostname，不受 DNS 覆盖影响
- Rules 页面 DNS tab 提供规则 CRUD，编辑器包含主机名模式和目标 IP 两个字段
- Compose 发送的直接请求不应用 DNS 覆盖，保持原始语义

当前交互落地：

- 统一收敛到 `Rules` 页面中的 `Rule Center`
- 通过 `Tabs` 切换 `Breakpoint / Rewrite / Map Local / Map Remote`
- `Rewrite` 采用“左侧规则列表 + 模板区 + 右侧 When / Then / Test 编辑器”的桌面工作台结构
- 新建 `Rewrite` 时优先提供面向场景的快捷模板，例如 Debug Header、Disable Cache、Env Query、Staging Redirect、Mock JSON
- Session Inspector 的 `Automation` 标签页统一展示 Rewrite trace / Script trace，Rewrite trace 优先展示结构化 diff
- `Map Local / Map Remote` 在同一编辑模型中强调来源模式、目标地址、保留路径、保留 Query
- 保存前使用自然语言预览最终效果，降低误配置风险

### 9.8 Throttling

- 预设网络配置
- 自定义上行、下行、延迟、丢包
- 全局启用与停用
- 按 URL / Host / Method / Stage 创建定向弱网规则
- 在 Session Automation 中展示弱网 Trace，解释是否命中、增加多少延迟、是否丢包
- Sessions 列表支持过滤被弱网影响的请求

当前交互落地：

- 作为独立一级页面 `Throttling`
- 顶部固定运行状态区，展示当前开关、命中数、丢包数、累计延迟，并提供临时启用 / 一键关闭
- 左侧通过 `Profiles / Rules` 切换预设、自定义配置和定向规则
- 右侧根据模式展示 Profile Editor 或 Rule Scope Editor
- Session 右键可以带入当前请求信息创建 Throttling Rule

### 9.9 会话导出

- 桌面端按块写入临时文件。最终保存前关闭导出框或选择取消会丢弃本次导出。捕获或导出截断的正文保留机器可读标记，重新导入后禁止 Repeat 发送不完整的请求。

- 当前会话页的[导出对话框](../apps/desktop/src/features/sessions/components/SessionExportDialog.tsx)按选中会话、筛选结果、主机或全部会话导出 HAR。单条请求可通过[会话菜单](../apps/desktop/src/features/sessions/use-session-context-actions.ts)复制为 cURL
- [HAR 导出](../apps/desktop/src/features/sessions/session-export.helpers.ts)会包含 URL、消息头、参数和正文。Agent 的读取脱敏不能保证导出文件已脱敏
- 导出对话框提供默认关闭的“包含解码后的 Protobuf 结果”选项：显式开启后，已确认绑定的已完成会话会在 HAR 条目（以及会话快照的对应会话）写入 `_aiproxy.protobuf` / `protobuf` 解码扩展，使用默认类型感知投影；原始正文保持不变，解码失败或超限只标记原因与 `partial` / `bodyCoverage` / `termination`，不使导出失败。开启会增加敏感内容，详见 §9.12
- 分享前脱敏预览和调试案例中的选定会话快照属于[计划范围](NEXT_6_MONTH_ROADMAP.md)

### 9.10 Collections — `已实现`

- 集合 / 文件夹树形管理，集合内保存请求项（复用 Compose 的请求/响应编辑组件）
- 从 Sessions 右键保存请求到集合
- 环境选择器与环境变量 / 全局变量管理，支持 `{{key}}` 变量替换
- 批量执行集合内请求并展示逐条结果
- 页面级结构见 `docs/PAGE_BLUEPRINTS.md` 第 10 节

### 9.11 Agent Access / MCP — `已实现（读取 + 受控操作 + 受控诊断 + 代理内发送 + 自动化实验闭环）`

目标：

- 让 Codex、Claude Code、Cursor、Google Antigravity、DeepSeek Harness 等本地 Agent 直接查询已持久化抓包，减少 HAR、cURL、Body 的人工搬运
- 让 Agent 在用户授权后完成首次安装、证书、SSL、抓包启停、系统代理与 Session 清理，并复用桌面端业务逻辑
- 让 Agent 在不经过代理与规则的前提下重放单条已捕获 HTTP 请求，也能构造新请求并通过本地代理发送，让 Rewrite / Map / DNS / 弱网 / 断点参与后再读取证据；通过受控自动化计划创建、验证、回滚与清理 Rewrite / Map Local 资源
- 让自动化结果具备可核验的证据等级：离线变换、经过真实代理管线的受控请求、真实客户端会话，并明确每级证据能证明与不能证明的边界
- 让 Agent 在 AIProxy 自身设置、证书、抓包、系统代理或控制通道出问题时，基于受限、脱敏的状态与日志摘要给出原因和解决步骤，而不是要求用户手工复制日志
- 通过 Agent Skill 约束查询范围、证据引用、脱敏与提示注入防护
- 让用户能明确控制会话、Body、WebSocket 与未脱敏 Body 的访问权限

范围：

- 桌面模式的完整分组见 [MCP 工具契约](API_SPEC.md#mcp-stdio-tool-contract)，其中 3 个弱网工具使用独立的 `manageThrottling` 权限，该权限默认禁止。独立抓包只开放[只读子集](API_SPEC.md#独立抓包-cli-与-mcp-只读契约)。
- [测试时间线](API_SPEC.md#测试时间线mcp)支持标记用例开始时间、结束时间线和查询用例区间内的请求。写入使用 `controlCapture`，查询使用 `readSessions`。
- 13 个读取工具：`list_workspaces`、`search_sessions`、`wait_for_sessions`、`get_session`、`get_session_body`、`get_session_fields`、`search_session_fields`、`get_websocket_messages`、`get_insights`、`compare_sessions`、`export_session_as_curl`、`list_protobuf_descriptors`、`decode_session_protobuf`（后两个仅桌面模式；独立抓包不开放）
- 2 个只读诊断工具：`get_app_status` 返回应用/控制通道、抓包、证书、工作区与系统代理状态；`diagnose_ai_proxy_issue` 返回状态、受限应用日志摘要、元数据审计错误、`findings[]` 与 `nextActions[]`
- 1 个 legacy 只读工具：`list_agent_rules` 只列内存临时 Agent 规则，不返回用户规则；与 `create_agent_rule`、`remove_agent_rules` 继续只使用旧 `manageRules` 权限
- 13 个控制工具：`configure_workspace`、`start_capture`、`stop_capture`、`set_system_proxy`、`generate_certificate`、`open_certificate_installer`、`remove_certificate_trust`、`clear_sessions`、`delete_sessions`、`replay_session`、`send_request`、`create_agent_rule`、`remove_agent_rules`
- 11 个自动化工具：`list_automation_resources`、`get_automation_resource`、`validate_automation_plan`、`apply_automation_plan`、`verify_automation_change`、`get_automation_change`、`rollback_automation_change`、`clear_agent_automation`、`create_session_patch`、`extend_session_patch`、`wait_for_session_patch`
- 会话 JSON 字段搜索支持按字段名发现路径、按 JSONPath 精确筛选及按类型比较标量；返回可见字段和扫描统计，并支持在固定完成水位内分页续查。
- 会话等待按完成顺序交付，支持限量续查和超时后继续等待。历史搜索与改写验证共享完成水位，旧水位可通过补查保留会话过渡。
- 支持从已有会话预览或创建临时 JSON 响应改写。字段查找、匹配范围推导和 HTTP/2 预检在写入前完成，结果包含规则到期时间及运行时证据。
- 桌面端集中管理 Patch 的创建、续期与验证。MCP 断开后，保持桌面端运行，重连即可凭原 `changeId` 检查断线期间的会话或从上次水位继续。会话临时改写支持按规则 ID 幂等续期，或在到期后通过预检恢复。可等待真实客户端会话，并结合改写追踪和响应 JSON 字段自动保存外部证据。
- 权限分为旧控制权限 `controlCapture`、`controlSystemProxy`、`manageCertificates`、`deleteSessions`、`sendRequests`、`composeRequests`、`manageRules`，新增自动化权限 `manageAutomation`、`manageUserAutomation`、`manageScripts`、`manageCrossHostMappings`、`manageProxiedVerification`、`manageGlobalAutomation`，以及独立弱网权限 `manageThrottling`；全部默认关闭
- 新权限与旧授权隔离：升级不会把 `manageRules` 推导为任何新权限；配置内存契约版本为 `5`，磁盘兼容信封仍为 `2`，缺失字段按 `false` 归一化
- 可请求临时授权的能力使用 `禁止 / 请求时询问 / 始终允许` 三态；`readSessions` 没有独立 grant 消费链路，只提供 `禁止 / 始终允许`，旧配置中的 `ask` 会归一化为 `deny`。高风险能力默认禁止；`请求时询问` 只在具体动作上申请限时授权，不能绕过静态权限、根目录、origin、TTL 或频率限制
- 限时授权绑定 sidecar 实例、客户端名称/版本、能力与动作指纹；一次性授权 60 秒内允许 1 次，可重复授权 15 分钟内最多 50 次，非幂等与高风险动作只允许一次。应用重启后临时授权全部失效
- 支持全局审批对话框与系统通知、待审批/有效授权列表、单条撤销；多能力动作按缺失能力分别绑定授权，重放审批展示解析后的实际 host、path 和最终方法；立即收回控制会关闭全部控制与自动化权限、清除临时授权并返回仍在生效的抓包、系统代理、证书和 Agent 资源
- `replay_session` 直连原始上游 host，严格锁定 host，串行发送且每分钟最多 10 次；它不经过抓包端口，也不执行用户或 Agent 规则。重放结果作为 `timingSource=agentReplay` 的新会话持久化，失败时返回结构化原因
- `send_request` 由 Agent 构造 method / URL / headers / body，桌面端把它发往本地 AIProxy 监听端口，经 Rewrite / Map / DNS / 弱网 / 断点后持久化为新会话；串行执行且每分钟最多 20 次，HTTPS 需要 SSL 拦截与根证书。它使用独立的 `composeRequests` 权限，不复用重放的主机锁定授权；用于构造请求并验证规则，不替代 `replay_session` 的直连语义
- 自动化计划先 `validate` 再 `apply`。客户端仅提交 `planId`，sidecar 展开计划与校验快照并保留原幂等键；计划最多 100 项、序列化不超过 3 MiB、scope 首版仅支持 workspace
- 自动化计划支持 Rewrite 与 Map Local 常驻资源的创建、更新和删除，以及临时资源的创建。独立弱网工具支持开关和切换工作区全局预设，也可针对具体接口临时设置延迟、上下行带宽和丢包率并验证会话追踪。
- 常驻 Agent 资源写入 SQLite，临时资源进入运行时并由 TTL 自动清理；临时 TTL 范围 60-3600 秒、默认 600 秒，且首版只能新建，不能修改或删除既有资源
- 所有 Agent 自动化写入口、Rules 页 Rewrite / Map 保存、过期清理、回滚、提升与清理共享同一把 `automation_mutation_lock`；`AgentRuleRegistry` 另有内部锁，legacy 临时规则在发布时与自动化 Rewrite + Map 快照合并
- Rewrite + Map 使用统一 `RuntimeRuleSnapshot` 发布，`runtimeGeneration` 单调递增；数据库是自动化资源、change set、实验与验证记录的权威状态，运行时发布失败返回 `RUNTIME_PUBLISH_FAILED` 而不是伪造成功
- 验证分为 `offline`、`proxy`、`external` 三级：离线验证规则匹配与变换；受控代理验证经过本地 AIProxy 规则管线；外部验证只消费真实客户端在 change 激活后产生的会话。每次结果都返回 `runtimeGeneration`、证据会话、规则 trace、断言与 `limitations`
- 代理验证只允许 `GET` / `HEAD` / `OPTIONS`，每批最多 20 个请求、每分钟最多 10 个，响应只读取前 256 KiB；目标 origin 必须位于独立白名单，HTTPS 还要求代理运行、SSL interception 开启且根证书已信任
- external 验证拒绝 `timingSource=agentReplay` 会话，因为 `replay_session` 绕过全部规则；任何重放会话都不能作为 Rewrite / Map / Script / Throttle 生效证据
- 回滚按 change set 涉及资源版本与依赖检查，不使用整个 workspace 哈希；目标或依赖变化返回 `ROLLBACK_CONFLICT`。常驻 change 可转为用户规则（`promoted`），提升后不可回滚
- `clear_agent_automation` 只清理当前安装实例中 Agent 自有资源，不删除或恢复用户资源；没有实际资源被清理时不发送空刷新事件
- legacy 临时 Agent 规则继续只存在于内存，TTL 最长 3600 秒、最多 20 条；只开放 Header、Query、响应 Body、同 host Map Remote 与 Mock Response 白名单动作。应用重启即失效，规则页只读并支持一键清除
- `automation-changed` 事件携带 `reason`、`changeIds`、`runtimeGeneration`、scope/workspace/lifecycle/status、受影响资源、实验与清理状态；前端按资源定向刷新，不清空用户正在编辑的草稿
- 会话新增结构化 `failure`（来源、类别、截断脱敏后的消息）；`search_sessions` / `wait_for_sessions` 可按失败筛选，`get_insights` 返回 `byFailureKind`，Inspector 展示失败原因。客户端证书握手失败和 CONNECT 失败会生成限频的连接失败会话
- `export_session_as_curl` 生成可复现命令但不发送请求；脱敏模式以环境变量占位符替代敏感值，文本 Body 限 64 KiB，二进制 Body 只说明省略原因
- Protobuf / gRPC MCP（工具契约 `4.2`，additive）：新增只读工具 `list_protobuf_descriptors` 与 `decode_session_protobuf`；`get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 增加可选 `decode: "protobuf"`，缺省行为不变。`list_protobuf_descriptors` 只需 `readSessions`；解码工具与旧工具 `decode: "protobuf"` 需要 `readSessions` + `readBodies`（临时授权流程），只处理已落库完成且类型已确认的会话，默认类型感知脱敏（`bytes` / `Any` 仅类型与长度、动态键遮蔽、状态消息脱敏并返回脱敏记录），`raw` 模式另需 `readRawBodies`，不新增权限枚举；`metadata` 模式不含解码值、Hex、`grpc-message` 或 `grpc-status-details-bin`。未确认或参数与绑定不一致时不返回字段（旧工具 `PROTOBUF_TYPE_UNCONFIRMED`，单会话工具返回 `resolution: "unconfirmedType"` 与不含值的候选摘要）；裸 Protobuf 不自动猜类型。输出分别给出 `bodyAvailability`、`bodyCoverage` 与 `termination`，受 `maxResponseBytes` / 解码限额约束并返回 `outputTruncated` / `partial`。字段搜索游标绑定描述符快照与绑定版本，失效返回 `CURSOR_STALE`。headless 不开放字段解码：新工具不在清单中，旧工具带 `decode: "protobuf"` 在读取正文 / 授权 / 解析会话前返回 `FEATURE_NOT_AVAILABLE`
- 支持按 JSON path 提取目标字段、批量跨会话取同一字段、查询参数过滤、路径过滤、排序和结构化 JSON Diff
- stdio sidecar 不开放本地端口；控制写操作通过仅当前用户可访问的 Unix socket / Windows Named Pipe 调用桌面端
- 写操作在应用关闭时自动拉起并聚焦 AIProxy；自动启动通过 `launchSource=agent` 跳过旧配置的自动启抓
- `stop_capture` 始终恢复 AIProxy 接管前的系统代理，恢复失败时返回结构化 warning；`remove_certificate_trust` 撤销信任、删除证书、关闭 SSL、交还系统代理并以 HTTP-only 重启，同时返回系统代理或 SSL 持久化失败
- Settings > Agent Access：状态诊断、权限、限制、脱敏策略、客户端片段、Skill 安装与断开、审计日志
- Settings > Agent Access 同时维护 Map Local 批准根目录（最多 10 个，仅通过系统文件夹选择器添加）与两个独立的精确 origin 白名单：代理验证与跨 host 映射
- Rules 页提供 Automation 标签页，展示最近 change set、实验、资源前后版本、运行时 generation、证据等级、断言结果、冲突解释与清理状态，并支持回滚、提升和清理
- 故障诊断：Agent 可调用 `diagnose_ai_proxy_issue` 定位控制通道、证书信任、抓包状态、Agent 控制失败与日志读取权限问题；桌面端必须运行，日志只来自白名单滚动文件与元数据审计，默认 WARN/ERROR、限行限字节并二次脱敏，不能视为完整日志导出
- 连接后提供「验证连接」：真实 MCP 握手 + `tools/list` + 一次 `search_sessions`，分项展示 sidecar、数据库、schema、启用状态、Body 权限与客户端连接
- 验证连接同时检查控制通道协议版本、启用中的控制权限分组和工具数量
- 支持从客户端移除 `aiproxy` 条目并删除 AIProxy 安装的 Skill；原配置先备份，自定义 Skill 不删除
- Codex / Claude Code / Cursor / Google Antigravity / DeepSeek Harness 五客户端配置指引；均使用用户级全局配置，Claude Code 写入 `.claude.json`（遵循 `CLAUDE_CONFIG_DIR`），Antigravity 写入 `~/.gemini/config/mcp_config.json`，DeepSeek Harness 写入 `$DSH_HOME/cordis.patch.yml` 的受管 insert 段（默认 `~/.dsh/cordis.patch.yml`，遵循 `DSH_HOME`）
- 连接前选择权限预设（只读分析（默认值）/ 完全控制 / 自定义），新配置默认“只读分析”；首次选择“自定义”复制只读分析，预设只填写权限草稿且必须精确匹配，Body 关闭时提示 Agent 无法分析响应体
- MCP 结果 `meta` 返回 `latestSessionAt`、`captureStatus` 与 `captureUpdatedAt`，让 Agent 能说明“数据截止 12:03”而不是假装实时
- Agent Skill 使用英文 canonical 正文 + 中英双语触发词，并在 frontmatter 中版本化；当前 Skill 版本为 `4.6`（`mcpSchemaMin: 4.2`，与工具契约 `4.2` 同步）
- AIProxy 管理的旧 Skill 在应用启动时自动升级；缺失文件不创建、自定义 Skill 不覆盖，旧版应用不会降级更新版 Skill
- 默认脱敏，支持 JWT/PII/设备 ID 格式识别与稳定哈希关联；`readRawBodies` 为独立高风险开关
- 明确数据流向：AIProxy 不上传抓包，但 Agent 读取后会把内容发送给对应模型服务商；`始终允许` 的控制操作不弹应用内确认，`请求时询问` 的控制必须先通过全局审批卡；删除类和撤销证书信任仍要求当前对话明确请求

非目标（本版本）：

- 自动化计划中的 Map Remote、DNS Mapping、Script、Throttle Profile / Rule 和 Breakpoint 写入，以及计划内 Throttle 激活与条件恢复
- 跨 host 重放、跨 host Map Remote 写入、全局 scope 自动化、Breakpoint 远程 resolve/drop/forward
- 上游代理配置、移动设备 ADB/HDC、导入导出、AI 模型设置、应用更新控制、Snapshot 导出
- 任意文件读取、任意路径日志导出或把诊断日志当作完整日志包
- 实时流量订阅
- Agent 读取或修改自己的 Agent Access 权限、MCP 客户端配置或 Skill
- 未经确认或备份地覆盖用户已有客户端配置
- 在应用内提供通用聊天框

### 9.12 Protobuf / gRPC 解码 — `已实现`

目标：让开发者与 Agent 在不改写原始抓包的前提下，读懂已捕获的 Protobuf、gRPC 与 gRPC-Web 二进制消息、帧结构、gRPC 终止状态与 diff 证据。完整机制、限额与契约见 [Protobuf / gRPC 解码实现计划](PROTOBUF_GRPC_DECODE_PLAN.md)、[API 规范](API_SPEC.md) 与 [架构](ARCHITECTURE.md)。

范围与关键行为：

- **离线字段证据只来自已完成会话**：离线解码只对已落库且在 `session_completions` 有提交记录的会话执行，不把 `finished_at` 非空当作完成，也不把进行中会话的落库正文当作字段证据。已打开的 Inspector 在该会话终态详情与完成记录事务提交后刷新；历史会话首次加载由 `list_session_completion_records` 初始化完成信号。实时完成事件 `session-completed` 仅基于已提交的完成记录生成；普通 `session-upsert`、缓存更新或单条落库失败的会话不发出该信号。状态码 `0` 但已提交终态失败的会话可以解码。进行中的 gRPC 帧只能通过下一条所述的内存实时缓冲区做明确标注的未确认预览。
- **进行中 gRPC 的实时帧时间线**：桌面本地代理对允许流式路径的 gRPC / gRPC-Web 请求从首字节开始边转发边捕获，响应逐帧转发；客户端流、服务端流与双向流可在 RPC 结束前看到已完整到达的帧。Protobuf 标签页合并显示两方向帧、相对耗时、长度与方向/问题提示，可按方向筛选、暂停跟随、点选并查看单帧前 1 KiB 十六进制；可显式选择描述符集或按 RPC 路径自动匹配后预览单帧脱敏 JSON。预览始终标记未确认、不写会话绑定，且不要求会话完成；它不是 Compare / 字段搜索 / AI / HAR / MCP 的证据。实时缓冲区只存在桌面内存，每会话最多保留最近 256 帧 / 1 MiB，单帧载荷最多 256 KiB，最多 32 个活动会话；不持久化、不进入导出 / MCP / AI，随流结束、删除/清空、代理停止释放。详见 [Protobuf / gRPC 解码实现计划](PROTOBUF_GRPC_DECODE_PLAN.md) 与 API 规范。
- **描述符集**：可导入 `protoc` / `buf` 生成的二进制 FileDescriptorSet（`.pb` / `.protoset`，需包含 imports，单文件上限 4 MiB），或在桌面端选择一个本地根 `.proto` 文件由内置 `protox` 在本地编译（imports 须位于根文件目录内，可用内置 `google/protobuf/*`；单源文件 1 MiB、合计 8 MiB、最多 256 个文件，编译结果 4 MiB 上限）。`.proto` 编译不保存源码文本、不支持自定义 include 根/远程依赖/服务端反射；失败不落库。描述符集与应用数据同目录全局存储，按 SHA-256 去重；删除描述符集会使引用它的会话绑定失效。
- **本地 `.proto` 编译**（2026-12-20，桌面端）：描述符管理对话框与 Compose gRPC 模式提供 **导入 .proto 源码**；选择根文件后由 `protox` 解析 imports（仅根文件目录内，内置 well-known 类型）并生成含 imports 的 FileDescriptorSet，经同一校验/SHA-256 去重/全局存储后可供离线解码与主动调用使用。错误以 `PROTOBUF_PROTO_COMPILE_FAILED` / `PROTOBUF_PROTO_SOURCE_INVALID` 呈现；源码不保存、不上传、不写日志，也不参与 MCP/headless。该能力不执行服务端反射、不编辑/同步源码、不拉取远程依赖。
- **会话级类型确认**：绑定键 `(session_id, part)`，记录 `descriptor_set_id`、确认时的 `descriptor_sha256`、`message_type`、可选 `service_name` / `method_name`、`confirmed_at` 与绑定版本；请求与响应独立，不跨会话、端口、方法或协议传播。RPC 路径唯一命中只作为候选；歧义、缺失或无匹配不自动解码；裸 Protobuf 必须显式选择描述符集与消息类型。确认时重新校验会话已完成、描述符存在、类型合法、方法存在且输入/输出方向匹配。
- **桌面 Inspector**：请求与响应区仅在 Protobuf / gRPC 会话显示 **Protobuf** 标签页，原有 Raw、Trailers 等标签保留。面板展示解析状态、描述符摘要、类型、帧卡片（`index` / `kind` / `offset` / `length` / `compressed`；trailer 与失败帧保留位置）、可搜索的解码 JSON、gRPC 状态、覆盖与部分结果状态。候选预览必须显著标注“未确认（仅供查看）”，不改变绑定，也不作为字段证据。Hex 预览仅桌面本地、读取帧原始载荷前 1 KiB 并标注截断，不进入 MCP / AI / 导出。
- **稳定输出与覆盖模型**：共享 `aiproxy-protobuf` 输出固定 `frames[]` 结构，数组下标恒等于协议帧 `index`，trailer 帧占位 `decoded: null`，失败帧保留 `error` 不重排。分别报告 `bodyAvailability`（`present` / `provablyEmpty` / `bodyUnavailable`）、`bodyCoverage`（`complete`、`decodedDataFrameIndexes`、`reasons`）与 `termination`。抓包正文因 20 MB 上限截断、预算丢弃、解码 / 输出限额、外层编码无法证实或存在失败帧时标记 `partial`；`bodyUnavailable` 不得被当作零帧完整或字段不存在。请求与裸 Protobuf 的终止状态为 `notApplicable`，不据此判失败或 `partial`。
- **gRPC / gRPC-Web 判读**：响应区分 `ok` / `error` / `absent` / `invalid` / `conflicting` 与终止可信度 `valid` / `absent` / `invalid` / `conflicting`。trailers-only 仅在证实无 DATA 且正文为空时从响应头读取状态；非零状态显示为错误。gRPC-Web trailer 必须是最后一帧；trailer 后有 DATA、损坏或截断的 trailer 判 `invalid`，不回退到响应头 `0`。native gRPC 以 HTTP trailers 为准，响应头状态只用于 trailers-only；头与 trailers 冲突判 `conflicting`。`grpc-message` 百分号解码并保留原始值，`grpc-status-details-bin` 默认只给存在性与长度。
- **字节层来源**：不改现有正文构建、解码和改写语义，仅在 `ProxyBodyReference` / `BodyReference` 与 body 引用 JSON 增加可选 `bodyLayerSource`：`decoded`（证明完整移除了声明的 HTTP `Content-Encoding` 链）、`identity`（无外层编码）、`undecoded`（外层解码失败保留原字节）、`unknown`（旧数据或无法证明完整链，含多条 / 合并 `Content-Encoding` 头）。`undecoded` 或带非 identity 声明的 `unknown` 返回 `httpLayerUnresolved` 降级，不猜测、不二次解压；`unknown` 且无非 identity 外层编码的旧数据仍可读。逐帧 `grpc-encoding` 独立处理，仅支持 `identity` / `gzip`；gRPC-Web 文本使用有界增量 Base64 解码与帧解析分离，支持中间 padding 与编码块跨帧。
- **捕获正文状态**：终态详情与捕获预算降级路径按方向记录 `request_body_state` / `response_body_state`（`empty` / `present` / `dropped`）；预算清空正文引用时保留 `dropped`，读取时映射为 `bodyUnavailable`，不伪装成空正文。旧库缺列或缺失该标记时兼容读取，不覆盖仍可用的正文引用。
- **内存与预算**：在动态解码前做有界 wire 预扫描；解压前检查压缩 / 解压上限；读取前按引用元数据与大小上限做有界读取；输出预算早停。具名限额见 API 规范，超限产生结构化错误或帧级错误，不崩溃、不伪造、不静默截断。
- **Compare 与 AI 摘要**：Compare 只消费已确认绑定的已完成会话；默认类型感知投影后生成差异。`comparison.visibleFieldsEqual` 表述为“可见字段无差异”，不等同完整相等；`omittedFields` 列出被省略 / 遮蔽字段，`schemaComparison` 单独报告描述符 SHA-256、消息类型、描述符集与 RPC 方法差异（schema 不同即使投影相同也显式呈现）。任一侧内容不完整（含 `outputTruncated`）标记 `partial`、原因与未比较帧；默认界面与 AI 摘要不得表述为完整相等或业务含义相等；`includeBodyForAi` 关闭时 AI 预览与发送载荷不含解码值、`frames[i]` 路径或正文派生状态。响应终止状态非 `valid` 单独显示。
- **HAR 导出**：导出对话框提供默认关闭的“包含解码后的 Protobuf 结果”选项。显式开启后为已确认会话写入 `_aiproxy.protobuf` 解码扩展（默认 `redacted-text` 投影、类型 / 描述符摘要、帧与错误占位、`termination`、`bodyCoverage` / 限额与比较范围信息）；原始 `postData` / `content` 保持不变，解码失败只记录原因；批量解码有界并发、预算与取消，部分结果标记 `partial`。会话快照同理只带已确认的 `protobuf` 扩展；cURL 导出保持现状。界面提示开启后文件包含敏感数据。
- **MCP / Agent**：工具契约 additive 升级 `4.1 → 4.2`，`SchemaCapabilities.protobufDescriptors` 报告描述符表能力。新增只读工具 `list_protobuf_descriptors`、`decode_session_protobuf`；`get_session_body`、`get_session_fields`、`search_session_fields`、`compare_sessions` 增加可选 `decode: "protobuf"`。权限沿用现有枚举：`list_protobuf_descriptors` 只需 `readSessions`，解码工具与旧工具的 `decode: "protobuf"` 需要 `readSessions` + `readBodies`（临时授权流程），`raw` 另需 `readRawBodies`，不新增权限。输出分 `metadata` / `redacted-text`（默认）/ `raw` 三种投影，默认输出不泄露明文、Base64 或 map key 形式的合成敏感值；字段搜索游标绑定描述符快照与绑定版本，变化返回 `CURSOR_STALE`。旧数据库返回 `SCHEMA_INCOMPATIBLE`。headless 不开放字段解码：新工具不加入清单，四个旧工具带 `decode: "protobuf"` 在读取正文 / 申请授权 / 解析会话前返回 `FEATURE_NOT_AVAILABLE`。完整兼容矩阵见 API 规范。
- **非目标（本版）**：在代理抓包链路内注入或改写双向流载荷、Protobuf 字段改写 / 脚本注入、gRPC 服务端反射、WebSocket 二进制 Protobuf 解码、`.proto` 源码编辑/同步与自定义 include 根、端点级或全局类型绑定、headless 字段解码。实时时间线是只读的桌面本地观察窗口，不持久化历史，也不改变离线字段证据边界；Compose 主动 gRPC 客户端是独立的本地直连测试工具，不替代抓包证据或代理内注入。

## 10. 非功能需求

### 10.1 性能

- 首屏冷启动控制在合理桌面应用范围内
- 高并发抓包场景下 UI 不应明显卡顿
- 会话列表分页 / 虚拟滚动，避免大数据量阻塞界面

### 10.2 可用性

- 高频操作必须有快捷键
- 核心流程不超过 3 次主要操作即可启动抓包
- 亮/暗色主题统一可读

### 10.3 安全性

- 证书与私钥本地安全存储
- 对 MITM 能力进行明确风险提示
- 敏感信息展示与导出需预留脱敏能力

### 10.4 可维护性

- 所有需求变更先更新 `docs/PRD.md` 与 `docs/ARCHITECTURE.md`
- 功能模块边界清晰，便于 AI 与人工协同开发
- 前后端共享类型定义，降低契约漂移

## 11. 设计原则

- 功能对标 Charles，但不复制品牌与视觉资产
- UI 遵循 Material Design 3
- 优先保证调试效率，其次考虑装饰性视觉效果
- 让大多数任务在同一主工作台完成，减少页面切换
- 复杂规则可视化，避免过度脚本化导致学习成本升高

## 12. 风险与约束

- HTTPS 解密在不同平台上的证书信任链行为存在差异
- 系统代理修改权限因平台不同而存在限制
- WebSocket、HTTP/2、HTTP/3 支持难度不同：HTTP/2 捕获已实现（含回退开关），HTTP/3 / QUIC 明确延后（见 `docs/NEXT_6_MONTH_ROADMAP.md` P2），WebSocket 脚本化等深度能力仍分阶段推进
- 若涉及受保护 App 或证书锁定场景，抓包能力受客户端策略影响
- “1:1 功能对标”应理解为能力对标，而非品牌/UI 复制

## 13. 版本规划建议

[半年路线图](NEXT_6_MONTH_ROADMAP.md)统一维护月度里程碑、优先级与验收口径。下节 Phase 1 指最初的本地代理 MVP。既有能力包括基础规则、证书管理、弱网、会话分析、Insights、Timing、Waterfall 和 HTTP/2 捕获。

本周期计划先提高设备识别、协议转发和脱敏分享的可靠性，再串联操作级对比、实验验证、调试案例及 CLI 回归。AI 应用流量检查先做小范围试点。各项实现后再更新对应功能规范。

## 14. 验收标准（Phase 1）

- 用户可在桌面端一键启动代理并设置系统代理
- 用户可完成 HTTPS 解密并查看明文请求/响应
- 用户可搜索、过滤、查看和保存会话
- 用户可执行 Repeat、Compose、Breakpoint 与基础 Rewrite
- 用户可启用弱网配置并观察效果
- Windows、macOS、Linux 均具备一致核心体验
