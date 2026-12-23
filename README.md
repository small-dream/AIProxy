<div align="center">

# AIProxy

**抓包、改写、重放、对比——把真实流量变成你和 AI Agent 都能用的证据。**

AIProxy 是面向开发者、测试工程师与平台团队的开源桌面抓包与代理调试工具。基于 Tauri 2 + Rust 构建，在本地完成 HTTP / HTTPS / HTTP/2 / WebSocket 抓包、Protobuf / gRPC 解码、请求重放、规则改写、断点与弱网模拟，并通过 MCP 让 Codex、Claude Code、Cursor、Google Antigravity、DeepSeek Harness 直接分析真实会话。

[![GitHub Stars](https://img.shields.io/github/stars/small-dream/AIProxy?logo=github&label=Stars&color=f5b301)](https://github.com/small-dream/AIProxy/stargazers)
[![Latest release](https://img.shields.io/github/v/release/small-dream/AIProxy?label=release&color=2ea44f)](https://github.com/small-dream/AIProxy/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/small-dream/AIProxy/total?label=downloads&color=2ea44f)](https://github.com/small-dream/AIProxy/releases)
[![CI](https://github.com/small-dream/AIProxy/actions/workflows/ci.yml/badge.svg)](https://github.com/small-dream/AIProxy/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](./LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-blue)](#下载安装)
[![MCP](https://img.shields.io/badge/MCP-Agent%20Ready-6f42c1)](#ai-agent-接入)
[![Tauri](https://img.shields.io/badge/Tauri-2-orange)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-2024-dea584)](https://www.rust-lang.org)

[**下载最新版本**](https://github.com/small-dream/AIProxy/releases/latest) · [快速开始](#快速开始) · [AI Agent 接入](#ai-agent-接入) · [功能特性](#功能特性) · [从源码运行](#从源码运行)

**简体中文（默认）** | [English](./README.en.md)

</div>

<p align="center">
  <a href="https://github.com/small-dream/AIProxy/releases/latest">
    <img src="./docs/screenshots/2.jpg" alt="AIProxy 开源抓包与 MCP 调试工具：三栏会话工作台、HTTP 请求树、结构化 JSON 响应与抓包状态栏" width="920">
  </a>
</p>

<p align="center"><sub>真实请求、响应、时序与 WebSocket 消息，集中在一个本地桌面工作台里。</sub></p>

---

## 为什么是 AIProxy

AIProxy 把一次网络排查需要的**抓取、检查、对照、实验与验证**放在同一个开源工作台里：既能手动抓包改包，也能让编码 Agent 基于同一份本地会话证据工作。

| 常见痛点 | AIProxy 的做法 |
|----------|----------------|
| 抓包、改包、重放、对比散落在多个工具 | 一个桌面工作台串起抓取、检查、改写、重放与对比 |
| HTTPS、WebSocket、移动端和 gRPC 各有一套调试方式 | 系统代理接管、MITM 解密、证书二维码、保护隐私的会话检查，以及 Protobuf / gRPC 帧解码 |
| 让 AI 分析请求前要反复导出 HAR、复制 cURL | Agent 通过本地 MCP 直接检索会话、提取字段、对比、重放或做受控实验，并引用 `sessionId` |
| 担心抓包数据和自动化权限失控 | 数据留在本地；读取默认脱敏；写入/控制默认关闭；审计仅记录元数据 |

如果你正在寻找 **Charles、Proxyman、Whistle 等工具的开源桌面替代**，或者想让 Claude Code、Codex、Cursor 等编码 Agent 直接参与接口排障，可以从下面三步开始。无需注册账号，也不必把抓包上传到云端。

## 快速开始

### 1. 下载安装

前往 [GitHub Releases](https://github.com/small-dream/AIProxy/releases/latest)，按平台选择安装包：Windows 使用 `.msi` 或 `.exe`，macOS 使用 `.dmg`，Linux 使用 `.AppImage`、`.deb` 或 `.rpm`。安装与未签名提示见[下载安装](#下载安装)。

### 2. 捕获第一条 HTTPS 请求

打开 AIProxy，跟随首次启动的**设置向导**：生成并信任本地根证书 → 启动代理并开启 SSL 解密 → 开启系统代理，或手动把 HTTP / HTTPS 代理指向 `127.0.0.1:<端口>`。随后正常操作浏览器或 App，在**会话**页查看请求、响应、时序、Trailers、规则追踪和 Protobuf 解码结果。

> HTTPS 明文捕获依赖证书信任和 SSL 解密；自动系统代理在 Windows、macOS 以及使用 GNOME / KDE 的 Linux 上可用，其他桌面环境请手动配置。详见[证书安装与抓包排障](./apps/desktop/user-guides/zh-CN/certificate-setup.md)和[会话检视指南](./apps/desktop/user-guides/zh-CN/sessions.md)。

### 3. 接入 AI Agent

打开 **设置 → Agent 接入**，启用本地 Agent 接入并保存；在 **连接 Agent 客户端** 中选择 Codex、Claude Code、Cursor、Google Antigravity 或 DeepSeek Harness，按向导写入配置并重载客户端。新配置默认使用「只读分析」，之后可按任务调整权限。完整步骤见[Agent 接入指南](./apps/desktop/user-guides/zh-CN/agent-access.md)。

## AI Agent 接入

把 AI 从「猜接口」变成「看证据」。AIProxy 在本地运行 MCP stdio sidecar，把已抓取的会话安全地交给编码 Agent，再让它在明确授权下验证判断。

- **检索与检查**：按主机、路径、状态码、失败类型或关键词定位 HTTP / WebSocket 会话，等待新请求，或按字段值搜索 JSON。
- **深入字段**：读取请求头、请求体、响应头、响应体、时序与 WebSocket 消息；大型 JSON 可按 `jsonPaths` 提取，Protobuf / gRPC 可在会话类型确认后读取解码字段。
- **对比与总结**：结构化对比两个会话，区分可见字段差异与完整相等；可用 OpenAI 兼容模型生成差异总结，发送前预览载荷并本地脱敏。
- **受控操作**：在明确授权后重放请求、管理临时规则或弱网，或执行带运行时证据、可验证与回滚的 Rewrite / Map Local 自动化实验。
- **诊断 AIProxy**：查看受限、脱敏的应用状态与日志摘要，排查证书、代理、抓包与连接问题。

> 试试这样问 Agent：
>
> “对比失败的 `/api/checkout` 请求和最近一次成功请求，引用 `sessionId`，并指出响应头、JSON 字段与时序上的差异。”

> **本地优先，权限可控。** MCP 以本地 stdio sidecar 运行，不开放网络端口；审计日志只记录元数据。读取权限、控制权限和脱敏策略由你配置，新配置默认不开启原文明文读取、WebSocket 读取、重放与各类控制能力。Agent 读取后的内容会发送到对应模型服务商，敏感数据是否暴露取决于你选择的权限与脱敏策略。

## HTTP/2、SSE 与 Protobuf / gRPC

AIProxy 不只抓得到请求，也看得懂现代协议中的流、帧和尾部字段。

- **HTTP/2 全链路** — 捕获并检查 HTTP/2 会话，在 HTTP/2 流量上执行请求 / 响应正文改写与 JSON 字段修改，查看并透传响应 trailers；需要排障时可回退到 HTTP/1.1。
- **SSE 流式规则** — 响应头改写、JSON 字段改写与响应弱网可以作用在 SSE 响应上，同时保持逐事件转发；每条规则命中、回退和未交付结果都有追踪。
- **读懂 Protobuf / gRPC** — 导入 `.pb` / `.protoset` 描述符集，或直接导入本地根 `.proto` 源码（由内置编译器解析 imports，无需安装 `protoc`）。为已完成的原始 Protobuf、native gRPC 与 gRPC-Web 会话确认消息类型后，按帧查看解码 JSON、有界 Hex 预览、gRPC 终止状态与覆盖范围。
- **进行中的 gRPC 流也能看** — 对允许流式转发的 gRPC / gRPC-Web 会话查看实时帧时间线，按方向筛选、暂停跟随，并对单帧做显式、带「未确认」标记的预览。实时缓冲只保存在桌面进程内存中，会话结束后自动切换为离线解码。
- **在 Compose 直接调 gRPC** — 切换到 gRPC 模式即可发起一元、服务端流、客户端流和双向流调用，编辑 Protobuf JSON 与 metadata，半关闭、取消并逐条查看响应头、消息、trailers 与最终状态。该工作台直连目标服务器，不经过代理规则，也不写入会话、HAR、MCP 或 AI。
- **按字段和 schema 对比** — Compare 会分别呈现描述符、消息类型、RPC 方法差异、被省略字段与未比较帧；正文截断或范围不足时明确标记为部分结果，不把「可见字段无差异」当作完整一致。

> **范围说明：** 实时 gRPC 时间线是只读的本地观察视图。当前不提供 Protobuf 字段改写、脚本注入、gRPC 服务端反射、WebSocket 二进制 Protobuf 解码，也不在无界面抓包模式中提供字段解码。详见[Protobuf / gRPC 解码指南](./apps/desktop/user-guides/zh-CN/protobuf-grpc.md)和[流式响应与工作区作用域](./apps/desktop/user-guides/zh-CN/streaming-and-workspace-scope.md)。

## 界面预览

| JSON 文本视图 | 流量洞察 |
|:---:|:---:|
| <img src="./docs/screenshots/1.jpg" alt="AIProxy 抓包工具 JSON 文本视图：原始 JSON、语法高亮、搜索与请求详情" width="100%"> | <img src="./docs/screenshots/3.jpg" alt="AIProxy 流量洞察仪表盘：请求总数、错误率、耗时、状态码分布、慢请求与最大请求" width="100%"> |
| 原始 JSON 文本、语法高亮与搜索 | 概览卡片、状态码、主机分布与慢请求排行 |

## 功能特性

### 抓包与协议

- **HTTP / HTTPS / HTTP/2 / WebSocket** — 本地 MITM 解密 HTTPS，捕获并检查 HTTP/2 会话与 WebSocket 消息。
- **移动端抓包** — 通过 Wi-Fi 抓取 iOS、Android、HarmonyOS 设备流量，提供分平台证书安装向导与二维码。
- **WebSocket 实时检视** — 搜索、筛选并查看消息，在活跃连接上重放消息或主动发送新消息。
- **系统代理接管** — 在 Windows、macOS 以及 GNOME / KDE 桌面上自动配置系统代理并保存原配置，停止时恢复；其他环境可手动指定代理。
- **完整会话检查** — 主机与路径分组、聚焦与忽略、多选与键盘导航、组内排序、置顶与标记；查看请求 / 响应头与正文、查询参数、表单、时序瀑布、Trailers 和规则追踪。
- **HAR 导入 / 导出** — 与其他抓包工具往返，按全部、当前筛选、当前域名或选中会话导出，保存响应、复制 cURL，也可显式把已确认的 Protobuf 解码结果包含在导出中。

### 规则与故障注入

- **Rewrite 改写** — 在请求或响应阶段修改消息头、查询参数、状态码与正文；支持 HTTP/2 正文与 JSON 字段改写，以及保持流式的 SSE 改写。
- **映射** — Map Local / Map Remote 把请求指向本地文件或另一台服务器；DNS 映射覆盖域名解析，验证域名切换与灰度场景。
- **Script 脚本** — 使用 QuickJS 运行时编写 JavaScript 拦截逻辑。
- **Breakpoint 断点** — 暂停、检查、修改、模拟或丢弃请求。
- **Throttling 弱网模拟** — 用全局预设，或按 URL、方法、阶段定向注入延迟、带宽限制与丢包。

### 调试效率

- **Compose 与 Repeat** — 编辑请求并立即重放；gRPC 模式支持四类流式调用，直连测试。
- **集合与环境变量** — 保存、组织并批量执行常用 HTTP 请求。
- **Compare 会话对比** — 对比概览、查询参数、消息头、正文、时序与 Protobuf / gRPC 字段差异，可生成 Markdown 摘要。
- **Insights 流量洞察** — 按主机、路径、状态码和请求方法聚合流量，查看慢请求与最大请求，快速发现异常热点。
- **证书中心** — 生成根 CA、管理信任状态，并引导 iOS、Android 与 HarmonyOS 设备安装证书。
- **双语离线帮助** — 应用内提供中英双语用户指南，覆盖证书、抓包、规则、协议、排障与 Agent 接入。

### 体验与平台

- **原生桌面体验** — Tauri 2 桌面壳 + React 19 前端 + Rust 2024 核心，三平台保持同一套工作流。
- **三平台支持** — Windows、macOS、Linux；支持应用内检查更新与自动更新。
- **双语界面** — English 与简体中文，默认跟随系统语言，也可在设置中切换。
- **浅色 / 深色 / 跟随系统** — 适配不同工作环境。

## 终端与 CI：无界面抓包

从 Release 下载对应平台的 `aiproxy-headless` 压缩包（桌面安装包也附带同版本 CLI），或运行 `cargo build --locked --release -p aiproxy-capture -p aiproxy-mcp`。将 `aiproxy-capture` 与 `aiproxy-mcp` 放入 PATH，用一个新的、仅本人可访问的绝对路径替换 `DIR`：

```text
aiproxy-capture --data-dir DIR init
aiproxy-capture --data-dir DIR agent-access enable
aiproxy-capture --data-dir DIR run --port 0
```

读取 stdout 中的 `proxyUrl`，将测试客户端显式指向该代理；MCP 客户端配置 `aiproxy-mcp --data-dir DIR`。无需运行桌面应用，也不接管系统代理。HTTPS 默认透传，仅对显式指定的授权主机解密；MCP 提供只读子集，不开放 Protobuf / gRPC 字段解码。Android 还可以在终端用 `adb` 固定动作准备设备，并通过 `run --usb` 将设备流量经 USB 转发到本机代理，无需同一 Wi-Fi。完整步骤、CA 配置与权限边界见[无界面抓包指南](./apps/desktop/user-guides/zh-CN/agent-access.md#终端与-ci无界面抓包)。

## 下载安装

预编译安装包发布在 [GitHub Releases](https://github.com/small-dream/AIProxy/releases/latest)。

| 平台 | 常见安装包 |
|------|------------|
| 🪟 Windows | `.msi` / `.exe` |
| 🍎 macOS | `.dmg` |
| 🐧 Linux | `.AppImage` / `.deb` / `.rpm` |

请按 Release 资产标注的架构选择安装包。安装后可在 **设置 → 软件更新** 中检查更新。

> **注意：** 当前构建未签名。macOS 用浏览器下载后，Gatekeeper 可能提示 **“已损坏，无法打开，应移至废纸篓”**；在新版 macOS 上「右键 → 打开」**无法**绕过此提示。请先将 `AIProxy.app` 拖到「应用程序」，再清除隔离属性：
>
> ```bash
> xattr -cr /Applications/AIProxy.app
> ```
>
> 路径按 App 实际位置调整，例如 `~/Downloads/AIProxy.app`。Windows 的 SmartScreen 可能提示警告，确认文件来自本 Release 页面后，点击「更多信息」→「仍要运行」。使用手机抓包时，请只在自己的测试设备上安装并信任 AIProxy 根证书。

## 从源码运行

### 环境要求

- [Node.js](https://nodejs.org/) 22.13+
- [pnpm](https://pnpm.io/) 10+
- [Rust](https://www.rust-lang.org/tools/install)（stable）

### 初始化

```bash
git clone https://github.com/small-dream/AIProxy.git
cd AIProxy
pnpm install

# 首次运行前安装 Tauri 前置依赖：
#   macOS:   bash scripts/setup/setup-macos.sh
#   Linux:   bash scripts/setup/setup-linux.sh
#   Windows: powershell -ExecutionPolicy Bypass -File .\scripts\setup\setup-windows.ps1
```

### 启动

```bash
# 自动识别当前平台
pnpm desktop:run

# 或显式指定
pnpm desktop:run:macos
pnpm desktop:run:windows
pnpm desktop:run:linux
```

### 构建与打包

```bash
# 构建前端
pnpm build

# 生成分发包（.dmg / .msi / .AppImage 等）
pnpm desktop:bundle:macos
pnpm desktop:bundle:windows
pnpm desktop:bundle:linux
```

### 开发期日志

开发构建会写入结构化日志：

- 优先：`logs/dev/aiproxy-desktop-dev.log`
- 回退：`%TEMP%/aiproxy-dev/logs/dev/aiproxy-desktop-dev.log`

每次启动会清空旧日志，只保留本次运行。证书已信任时，启动按钮会以 HTTPS 解密模式启动代理。

## 项目结构

参与开发时，从[协作规则](./AGENTS.md)选择涉及的目录，按[任务与调用链](./docs/ARCHITECTURE.md#12-ai-友好型目录结构)查找实现。工具没有自动加载项目规则时，可以复制[任务卡](./docs/AI_TASK_CARD.md)中的开工提示。

```text
apps/desktop/      Tauri 2 + React 19 桌面应用
  src/             前端源码（页面、功能、组件、i18n）
  src-tauri/       Rust Tauri 外壳 + 代理集成
  user-guides/     应用内双语帮助
crates/            Rust 核心模块
  proxy-core/      抓包、请求转发、规则匹配与执行
  rule-engine/     脚本规则编译与沙箱执行
  protobuf/        Protobuf 描述符集、编译与 gRPC 帧解码
  tls-manager/     证书颁发与 TLS 管理
  db/              SQLite 持久化层
  capture-store/   桌面与独立抓包共用的存储转换
  capture-cli/     独立抓包进程
  adb/             桌面与 headless 共用的 Android ADB 动作与 USB 反向转发
  mcp-server/      面向 AI Agent 的本地 MCP Server
  agent-control/   Agent 控制共用的本地 IPC 协议
  sys-util/        跨平台子进程辅助
packages/          共享 TypeScript 包
  shared-types/    前后端共享契约
  ui-tokens/       设计令牌
  eslint-config/   共享 ESLint 配置
  tsconfig/        共享 TypeScript 配置
docs/              项目规范、架构决策、实施与发布记录
scripts/           初始化、构建与发布脚本
```

## 文档

- [文档索引](./docs/README.md)
- [产品需求文档 PRD](./docs/PRD.md)
- [系统架构](./docs/ARCHITECTURE.md)
- [API 规范](./docs/API_SPEC.md)
- [MCP 与 Agent 接入架构](./docs/MCP_AGENT_SKILL_ARCHITECTURE.md)
- [UI 规范](./docs/UI_GUIDELINES.md)
- [工程规范](./docs/ENGINEERING_GUIDELINES.md)
- [构建、运行与打包指南](./docs/BUILD_RUN_PACKAGE_GUIDE.md)
- [发布指南](./docs/RELEASE_GUIDE.md)
- [架构决策记录（ADR）](./docs/DECISIONS/)

### 应用内帮助

应用内的「文档」页面（**帮助 → AIProxy 文档**）提供[简体中文](./apps/desktop/user-guides/zh-CN/)与[English](./apps/desktop/user-guides/en/)双语指南，覆盖证书安装与抓包、WebSocket 检查、改写 / 脚本 / 断点、本地与远程映射、DNS 映射、弱网模拟、集合与环境变量、构造请求（含 gRPC）、流量洞察、会话对比、Protobuf / gRPC 解码、流式响应、设置与 Agent 接入。

## 参与贡献

欢迎贡献，也欢迎分享你的使用场景！🎉

- 阅读[贡献指南](./CONTRIBUTING.md)了解开发流程、提交规范与 PR 检查。
- 有使用问题、排障经验或功能想法？到 [GitHub Discussions](https://github.com/small-dream/AIProxy/discussions) 发起讨论。
- 新手可以从 [`good first issue`](https://github.com/small-dream/AIProxy/labels/good%20first%20issue) 开始；提交前请先搜索现有 issue。
- 换人或换模型时，可用[任务卡](./docs/AI_TASK_CARD.md)交接，并对照[独立审查指南](./docs/AI_REVIEW.md)核实改动和证据。分享日志或截图前只保留必要的脱敏内容。
- 参与本项目即表示同意遵守[行为准则](./CODE_OF_CONDUCT.md)。
- 安全漏洞请按[安全策略](./SECURITY.md)私下披露，**不要创建公开 issue**。
- 功能规划见[六个月路线图](./docs/NEXT_6_MONTH_ROADMAP.md)。

<div align="center">

### 如果 AIProxy 帮你省下了一次排查时间

给项目点一个 ⭐ **Star**，或把它分享给正在被抓包、Mock 与 Agent 接入困扰的同事。

你的 Star、真实使用反馈和具体场景的 issue，都会帮助这个开源项目被更多开发者看见。

[⭐ Star AIProxy](https://github.com/small-dream/AIProxy/stargazers) · [报告问题](https://github.com/small-dream/AIProxy/issues/new/choose) · [发起讨论](https://github.com/small-dream/AIProxy/discussions) · [参与贡献](./CONTRIBUTING.md)

</div>

## 技术栈

| 层级 | 技术 |
|------|------|
| 外壳 | Tauri 2 |
| 前端 | React 19、TypeScript、Vite 8 |
| UI | MUI 9（Material UI）、Emotion |
| 状态 | Zustand、TanStack Query |
| 路由 | React Router 7 |
| 核心 | Rust 2024 |
| i18n | 自定义类型安全方案（前端）、rust-i18n（Rust） |

## 许可证

[Apache-2.0](./LICENSE) © 2024-2026 small-dream

## 致谢

基于以下优秀的开源项目构建：[Tauri](https://tauri.app)、[React](https://react.dev)、[Rust](https://www.rust-lang.org)、[MUI](https://mui.com) 等。
