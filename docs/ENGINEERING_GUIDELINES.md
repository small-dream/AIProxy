# AIProxy Engineering Guidelines

## 1. 文档信息

- 产品代号：`AIProxy`
- 文档类型：工程开发规范
- 当前阶段：`P3 / 持续改进完成后的治理基线`
- 文档状态：`Living Spec v1.5`（含内置帮助同步与 AI 协作约束）
- 关联文档：
  - `docs/PRD.md`
  - `docs/ARCHITECTURE.md`
  - `docs/API_SPEC.md`
  - `docs/UI_GUIDELINES.md`

## 2. 目的

本规范用于统一 AIProxy 项目的代码质量标准、设计约束、测试要求与文档同步要求，作为团队成员与 AI 协作开发时的默认执行标准。

所有后续实现、重构、修复与扩展，均应优先遵循本规范；若与业务需求冲突，应先更新相关文档并明确决策原因。

## 3. 全局原则

- 优先采用官方最佳实践与惯用写法
- 优先复用既有模块，而非重写
- 优先做收敛式改动，避免不必要的连锁影响
- 优先通过类型、约束、测试和日志保证可靠性
- 优先通过抽象隔离变化点，而非在多个位置散落条件分支
- **所有代码必须考虑跨平台适配**：任何涉及系统交互的功能都必须同时处理 Windows、macOS、Linux 三个平台

## 4. 跨平台适配要求

AIProxy 是跨平台桌面工具（Windows / macOS / Linux），所有代码必须遵循以下约束：

### 4.1 平台特定代码隔离

- 平台特定实现必须通过 Rust 的 `#[cfg(target_os)]` 条件编译隔离，禁止在业务逻辑中混入平台判断
- 每个平台相关能力必须提供三个平台的实现或显式的 unsupported fallback
- 平台模块必须遵循统一接口契约（函数签名、返回类型、错误处理方式一致）
- 禁止在非平台模块中直接使用平台专有 API
- 参考 `proxy-core` 的 `types.rs` / `types_unix.rs` / `types_windows.rs` 拆分模式：共享代码在 `types.rs`，通过 `#[cfg(unix)]` / `#[cfg(windows)]` 的 `#[path = ...] mod platform` 委托平台实现

### 4.2 系统交互领域

以下领域涉及平台差异，任何新增或修改必须同时处理三个平台：

| 领域 | Windows | macOS | Linux |
| --- | --- | --- | --- |
| 系统代理 | 注册表 + WinINet | networksetup | gsettings / kwriteconfig6 |
| 证书信任检测 | PowerShell + Cert store（三态：Trusted/NotTrusted/Unknown） | security verify-cert（三态） | 系统 CA 目录扫描（三态） |
| 证书安装器 | rundll32 | Keychain Access | xdg-open |
| 网络接口枚举 | PowerShell Get-NetIPAddress | libc getifaddrs | libc getifaddrs |

### 4.3 文件路径与系统命令

- 文件路径必须使用 `std::path::Path` / `PathBuf` 或 `path.join()`，禁止硬编码路径分隔符
- 调用外部命令前必须检查命令是否存在或提供 fallback
- 通过 `std::process::Command` spawn 任何外部命令时，必须链式调用 `aiproxy_sys_util::CommandExt::no_window()`：Windows 上默认会为子进程分配控制台窗口，会在启动或用户操作时闪现黑色 cmd 窗口；该 helper 在 macOS / Linux 为 no-op，调用点无需 `#[cfg]` 守卫
- 配置文件目录使用 `dirs` crate 获取平台标准路径
- 日志文件路径通过 `discover_workspace_root_from_current_exe()` 或 `env::temp_dir()` 解析

### 4.4 前端跨平台约束

- 前端不得假设当前运行平台，必须通过 Tauri API 或后端返回的 `platform` 字段判断
- 非 Tauri 运行时的 fallback 代码必须动态检测平台，禁止硬编码为任一特定平台
- 用户可见的平台相关文案（如证书安装步骤）必须通过 i18n 系统，按平台提供正确的引导内容
- UI 交互不能仅针对某一平台设计（如 macOS overlay titlebar），需为其他平台提供合理的 fallback
- 标题栏、菜单栏和窗口控制属于平台集成边界：macOS 使用原生系统菜单；Windows / Linux 使用自绘菜单栏时，菜单项 ID 必须复用同一套 `AppShell` 命令分发语义，并在 Tauri capabilities 中显式声明窗口 API 权限

### 4.5 新增平台能力的检查清单

新增任何涉及系统交互的功能时，必须确认：

1. Rust 端是否需要 `#[cfg(target_os)]` 条件编译？
2. 是否为三个平台都提供了实现或合理的 fallback？
3. 前端是否有平台相关的展示逻辑？是否覆盖了所有平台？
4. i18n 是否为新平台的引导文案提供了翻译？
5. 是否已更新 `docs/SYSTEM_PROXY.md`（系统代理）、`docs/API_SPEC.md`（命令行为）等相关文档？

## 5. 设计与架构要求

### 5.1 官方最佳实践

- 遵循所选技术栈的官方最佳实践与 idiomatic style
- 不重复造轮子；引入第三方库前先评估是否已有稳定官方或社区事实标准
- 若需偏离官方推荐方案，必须在相关文档中记录原因与影响

### 5.2 设计模式使用原则

- 设计模式只在解决真实复杂度时引入
- 优先考虑策略模式、工厂模式、观察者模式等简单直接的模式
- 禁止为”未来可能会用到”而过度抽象

### 5.3 SOLID 原则

- 单一职责：模块、类、函数只解决一个问题
- 开闭原则：新增功能优先通过扩展实现
- 里氏替换：抽象与实现保持行为一致
- 接口隔离：接口只暴露必要能力
- 依赖倒置：高层模块依赖抽象，不依赖细节实现

### 5.4 改动收敛原则

- 优先修改现有模块，而不是新增重复模块
- 优先局部调整，而不是跨层重写
- 禁止顺手修复与当前任务无关的问题，除非该问题会阻塞目标实现

### 5.5 重构后模块边界硬约束

以下边界是 `c675a5026bf1824e652ccaf06d91944df289992a` 之后的治理结果，后续开发必须维持：

- `proxy-core` 不允许恢复单文件巨型实现：
  - HTTP 代理主链路归入 `http_proxy.rs`
  - WebSocket upgrade、101/非 101 响应处理与 WS relay 建立归入 `ws_upgrade.rs`
  - CONNECT blind relay、MITM TLS 与 CONNECT 相关 response head 读取归入 `connect.rs`
  - 上游请求转发、响应读取与 body spool helper 归入 `upstream.rs`
  - 连接上下文归入 `connection.rs`
  - 请求/响应 I/O 工具归入 `http_io.rs`
  - 共享运行时上下文归入 `context.rs`
  - 结构化代理错误归入 `error.rs`
  - 跨平台共享类型与 IP 探测归入 `types.rs`，平台特定实现分别归入 `types_unix.rs` 和 `types_windows.rs`
  - 规则能力归入 `rules/` 目录，不允许重新创建顶层 `rules.rs`
- `bootstrap/mod.rs` 只保留 `AppState` 聚合、初始化、运行时状态和公共 API 编排：
  - DB 读写与 body store 访问归入 `bootstrap/repository.rs`
  - session 内存缓存归入 `bootstrap/cache.rs`
  - DB row 与 domain/shared 类型转换归入 `bootstrap/converters.rs`
  - Tauri event emit 归入 `bootstrap/events.rs`
- `aiproxy-rule-engine` 不允许恢复 monolithic `lib.rs`：
  - 脚本规则与 trace 类型归入 `types.rs`
  - TypeScript 转译、导出校验和 entrypoint 检测归入 `compile.rs`
  - QuickJS 沙箱执行和 request/response hook 归入 `execute.rs`
  - JS host bridge 与 runtime module 构造归入 `js_bridge.rs`
  - `lib.rs` 只保留模块声明、public re-export 和测试
- 前端大型页面必须按“页面负责布局、hook 负责状态流程、helper 负责纯计算、service 负责命令调用”的方式拆分。新增复杂交互时优先扩展 `features/<domain>/` 下的 hook/helper/component，不把业务流程堆回 `pages/<domain>/index.tsx`。
- 前端 feature 边界由 desktop 的 [dependency-cruiser 规则](../apps/desktop/.dependency-cruiser.cjs) 检查。`no-feature-to-feature` 当前只告警，既有跨域引用不能作为新增依赖的依据。需要复用时优先使用共享原语或 service，禁止继续扩散。
- 新增或调整任何超时语义时，必须在 `crates/proxy-core/src/timeouts.rs` 的 `TimeoutKind` 矩阵中声明；禁止在其他模块新增生产超时常量或独立 test-only override。
- 命令按业务域组织，Rust 实现、前端命令客户端、共享类型同步演进。先查注册和实际引用，已有的文件名差异与直接注册入口见[架构 §13](ARCHITECTURE.md#13-目录职责说明)。
- 已删除的空壳 crate（`session-store`、`throttle-engine`、`exporter`）不得仅为占位重新加入；只有当存在可独立测试、可复用的真实领域逻辑时，才允许新增 crate，并需同步架构文档或 ADR。

## 6. 可读性与可维护性要求

### 6.1 命名规范

- 命名必须清晰、自解释
- 避免不必要缩写
- 常量必须提取并命名，禁止散落魔法值
- 类型、接口、组件、服务命名必须反映职责边界

### 6.2 函数与模块约束

- 函数/方法保持短小，聚焦单一职责
- 控制圈复杂度，避免深层嵌套
- 模块接口应稳定、易理解、易测试
- 文件大小应保持精简，避免单文件承载多个独立责任

### 6.3 注释原则

- 注释只解释“为什么”，不解释“做了什么”
- 对复杂边界、协议差异、平台限制、性能权衡等场景必须解释原因
- 如果代码本身不清晰，应先重构代码，再考虑补充注释

## 7. 健壮性要求

### 7.1 输入校验

- 所有外部输入必须做防御性校验
- 明确处理空值、非法值、越界值、格式错误和平台差异
- 对文件路径、端口、规则配置、导出目标等高风险输入进行额外约束

### 7.2 异常处理

- 异常处理必须具体，不允许空 `catch`
- 禁止直接吞掉异常
- 需要降级时，应明确降级策略与用户可感知反馈
- 错误信息必须包含足够上下文，便于定位
- Tauri command 边界保持 `Result<T, String>`。`commands/` 内使用 `commands/common.rs` 的 `app_error()` 或 `app_error_with_details()` 生成 JSON 错误载荷。直接注册的处理器核对既有契约，新增失败路径使用可访问的 `app_error()`，禁止新增裸字符串作为用户可见错误。
- `proxy-core` 核心代理路径优先使用 `ProxyError` 表达错误语义。仅限解析/转换/纯 helper 等局部边界可返回 `String`，向代理主流程或 Tauri 边界传播前必须补足上下文并映射为结构化错误。
- `crates/db` 公共 API 必须返回 `Result<T, DbError>`，禁止新增公共 `Result<T, String>`。新增 `DbError` variant 前需确认现有 `Connection` / `QueryFailed` / `NotFound` / `ConstraintViolation` / `MigrationFailed` / `Validation` / `Io` 是否足够表达语义。
- DB 列表查询失败不得静默返回空数组。真实空状态返回 `Ok(vec![])`，prepare/query/row decode/IO 失败返回 `DbError`，并由 Tauri command 边界转换为结构化 `app_error()`。
- 处理 `rusqlite::MappedRows` 时禁止使用 `.filter_map(|row| row.ok())` 或等价写法吞掉坏行；必须 `collect::<Result<Vec<_>, _>>()` 并把 row decode 错误映射为 `DbError::query("decode ...", err)`。
- React ErrorBoundary：所有页面级组件必须被 ErrorBoundary 包裹。全局 ErrorBoundary 位于 `AppProviders` 内（`CssBaseline` 之后），页面级 ErrorBoundary 包裹每个 lazy route。Fallback 必须使用 MUI 组件（禁止纯文本），并提供「重试」与「重载应用」两个操作按钮

### 7.3 结构化日志

- 关键逻辑和异常路径必须记录结构化日志
- 日志应包含上下文信息：`who / what / when / why`
- 日志框架使用 `tracing` 生态，通过 `tracing` 宏输出：
  - `tracing::debug!`：调试细节、流程节点
  - `tracing::info!`：关键状态变化、正常业务事件
  - `tracing::warn!`：可恢复异常、降级处理、非致命风险
  - `tracing::error!`：失败、异常终止、数据不一致、关键流程中断
- 结构化日志字段格式保持不变：timestamp、level、component、event、key=value pairs
- Rust 核心 crate 必须直接使用 `tracing::debug!/info!/warn!/error!` 宏；禁止重新引入 `emit_log` 这类会提前分配字段的自定义日志函数。

### 7.4 日志约束

- 默认不记录敏感信息明文
- 请求/响应 Body 如需打印，必须脱敏或截断
- 错误日志应可定位到模块、动作、对象和原因

### 7.5 开发期日志落地要求

- 开发阶段必须保证日志可直接落盘，不能只停留在控制台输出
- 文件写入通过 `tracing_appender::non_blocking` 缓冲，避免阻塞业务线程
- 日志文件位置必须写入文档，并保持稳定可查
- 核心链路至少覆盖：
  - 应用启动
  - Tauri Command 调用
  - 系统代理切换
  - 代理监听启动与停止
  - 请求进入、转发成功、转发失败
  - panic 与未处理错误
- 当 UI 上出现泛化错误提示时，必须同步确保日志里存在可定位的真实错误信息

### 7.6 Tauri 安全约束（CSP）

- `tauri.conf.json` 必须配置 `security.csp` 和 `security.devCsp` 两个字段，分别覆盖生产与开发环境
- 生产环境 CSP 不得设为 `null` 或留空，必须显式声明允许的资源来源
- 开发环境 CSP（`devCsp`）可适当放宽以支持 HMR / devtools，但仍需明确配置，不得省略

## 8. 可扩展性要求

### 8.1 变化点隔离

- 对规则引擎、导出格式、协议处理、存储策略等变化点，应通过抽象隔离
- 新增能力应尽量通过扩展新实现接入，而不是修改多个历史模块

### 8.2 配置与逻辑分离

- 配置不得硬编码在业务逻辑中
- 默认值应集中管理并命名
- 环境相关配置、主题配置、端口配置、功能开关应独立定义

### 8.3 前端静态质量基线

- 桌面前端的检查基线如下。按 [§11.2](#112-选择验证范围) 选择本次范围，执行前核对授权。
  - `pnpm --filter @aiproxy/desktop lint`
  - `pnpm --filter @aiproxy/desktop typecheck`
  - `pnpm --filter @aiproxy/desktop test`
- ESLint 使用 flat config，配置文件位于 `apps/desktop/eslint.config.mjs`
- 当前桌面端 lint 基线基于：
  - `eslint@10.17.0`
  - `@eslint/js@10.0.1`
  - `typescript-eslint`
  - `eslint-plugin-react-hooks`
- 当前仓库接受 `eslint-plugin-react-hooks` 对 ESLint 10 的 peer warning，前提是：
  - 安装成功
  - `pnpm --filter @aiproxy/desktop lint` 可稳定通过
  - 不因规避 warning 而回退已启用的 lint 基线
- 若后续插件发布明确支持 ESLint 10 的正式版本，应优先升级并移除该说明
- 提交前自动格式化约束（husky + lint-staged）：
  - 本地 pre-commit 钩子（`.husky/pre-commit`）对 `apps/desktop/src/**/*.{ts,tsx}` 自动执行 `prettier --write` 与 `eslint --fix`
  - `packages/shared-types/src/**/*.ts` 同样受该约束保护
  - CI 中的 `format:check` 是最终兜底，本地钩子与 CI 检查都必须保持通过
  - 安装依赖后首次提交前需确认钩子已生效；若使用 `--no-verify` 跳过钩子，必须自行运行对应包的 `format` 脚本

### 8.4 共享类型与查询 Key

- `BodyType`、`RawLanguage`、会话查询 key 等跨组件契约必须集中定义，禁止在页面、store 或 hook 中重复声明同名常量/类型。
- 前端与 Rust 命令载荷发生字段增删时，必须同步更新 `packages/shared-types`、命令客户端 parser、Rust command payload 以及 `docs/API_SPEC.md`。
- Session detail 字段采用 deferred body/raw 策略时，轻量 payload 与补丁 payload 的字段边界必须在 API 文档中说明；禁止为省事直接返回大 body 导致 UI 卡顿或内存风险。

### 8.5 规则热路径约束

- Rewrite、Script、Breakpoint 等支持 regex 的规则必须在 manager 加载/保存阶段预编译并缓存，热路径禁止每次请求 `Regex::new()`。
- 无效 regex 规则必须 fail-open：记录 `warn`，该规则不参与匹配，不得导致代理主链路 panic 或中断。
- 规则执行顺序、fail-open/fail-closed 策略、trace 落库字段属于用户可解释性契约，修改前必须更新架构文档与相关测试。

## 9. 测试要求

### 9.1 单元测试

- 所有新增和修改的代码必须补充单元测试
- 至少覆盖：
  - 正常路径
  - 边界条件
  - 异常场景

### 9.2 测试编写原则

- 测试遵循 `AAA` 模式：
  - `Arrange`
  - `Act`
  - `Assert`
- 每个测试用例只验证一个行为
- 测试必须可独立运行、可重复执行、无外部依赖
- 测试名称应准确表达预期行为

### 9.3 测试边界

- 对纯函数、转换器、校验器、规则匹配器必须优先做单测
- 对关键集成流程补充集成测试
- 对异常路径和错误映射必须有覆盖

### 9.4 性能基线

#### 压力测试夹具

使用 `scripts/generate-stress-fixtures.ts` 生成大规模测试数据，输出到 `fixtures/stress/`：

- 10k sessions：验证虚拟滚动在大数据量下的渲染性能
- 1k WS messages：验证 WebSocket 消息列表的滚动流畅度
- 50MB body：验证大 Body 场景下代理和 UI 的稳定性

#### 验收阈值

| 场景 | 阈值 |
| ------ | ------ |
| 10k sessions 渲染 | 必须使用虚拟滚动，无明显卡顿 |
| 1k WS messages 滚动 | 滚动流畅，无掉帧 |
| 50MB body 处理 | 代理和 UI 均不崩溃 |

#### 发布检查清单

每个里程碑发布前必须运行 `scripts/release-checklist.sh`，该脚本依次执行：

1. 版本一致性校验（`package.json`、`Cargo.toml`、`Cargo.lock`、`apps/desktop/package.json`、`apps/desktop/src-tauri/tauri.conf.json` 五处版本号必须一致，任一不一致即非零退出；`scripts/check-release-version.mjs` 与 CI/release workflow 共用）
2. `typecheck`
3. `lint`
4. API 契约检查（`pnpm check:api-contract`）
5. 生产依赖安全审计（`pnpm audit --prod --audit-level high`，仅 high 及以上漏洞导致失败）
6. 前端测试
7. 构建 debug MCP sidecar
8. Rust 测试
9. `clippy`

此外，CI（`.github/workflows/ci.yml`）在 Linux 上额外运行 `cargo audit`：真实漏洞（vulnerabilities）使构建失败，`unmaintained` / `unsound` / yanked 等告警仅输出不阻塞；同一 workflow 也运行 `pnpm audit --prod --audit-level high`。依赖告警的处置结论需记入当次 review 报告。

### 9.5 属性测试（Property-Based Testing）

- 项目已引入 `proptest` 作为属性测试框架（`proxy-core` 和 `db` crate 的 dev-dependencies）
- 属性测试适用于需要大范围输入空间覆盖的场景，如：
  - URL pattern 匹配与 rewrite 逻辑
  - 网络地址解析与格式化
  - HTTP header 清洗与 CRLF 注入防护
  - 数据库查询参数构造与 SQL 注入防护
  - JSON 序列化/反序列化边界
  - 路径安全校验（path traversal）
- 属性测试不替代单元测试，而是补充覆盖难以手动枚举的边界组合
- 新增属性测试时应在测试文件头部 `use proptest::prelude::*;` 并通过 `proptest!` 宏定义策略

## 10. 文档要求

### 10.1 文档同步原则

- 修改代码前，先确认是否需要更新文档
- 如需求、架构、接口、目录结构、主题规范发生变化，必须先更新对应文档
- 功能、入口、设置项、快捷键、能力边界、风险说明或排障流程发生变化时，必须在同一次任务 / PR 内更新对应的内置帮助文档，禁止留到后续任务补写
- 仅更新代码、PRD、UI 规范、页面蓝图或 README 不算完成；内置帮助文档是用户可见功能的一部分
- `apps/desktop/user-guides/zh-CN` 与 `apps/desktop/user-guides/en` 必须保持同名 slug 的 1:1 覆盖；两种语言的入口路径、能力边界、权限要求、风险说明和操作结果必须一致

### 10.2 按变更内容同步

| 发生变化的内容 | 同一任务内更新的文档 |
| --- | --- |
| 产品范围与需求 | [PRD](PRD.md)，公开介绍或上手步骤变化时同步[中文 README](../README.md) 与 [英文 README](../README.en.md) |
| 目录职责、依赖或数据流 | [架构](ARCHITECTURE.md)及受影响的目录规则，重要决策记录到 [ADR](DECISIONS/README.md) |
| 命令、事件、共享载荷、MCP 或 CLI 契约 | [API 规范](API_SPEC.md)，涉及 Agent 权限边界时同步 [MCP 架构](MCP_AGENT_SKILL_ARCHITECTURE.md) |
| 布局、交互、状态或事件流 | [UI 规范](UI_GUIDELINES.md)与[页面蓝图](PAGE_BLUEPRINTS.md)中相关章节 |
| §10.1 所列用户可见变化 | `apps/desktop/user-guides/{zh-CN,en}/*.md` 受影响的全部指南，新增指南同步 `features/docs/docs-manifest.ts` 与 `docsPage.entries.*` 双语文案 |
| 工程约束、开发或构建流程 | 本规范、[协作入口](../AGENTS.md)或[构建指南](BUILD_RUN_PACKAGE_GUIDE.md)中对应的说明 |
| 发布 | 每次发布提供与 tag 同名的 `docs/releases/v<版本号>.md`，按[摘要格式](releases/README.md)写明中英文用户可见变化 |

### 10.3 接口变更要求

- 如有接口变更，必须同步更新接口说明与示例
- 如有数据模型变更，必须同步更新 schema、事件和调用约束

## 11. AI 协作要求

### 11.1 接手与分工

1. 从[根规则](../AGENTS.md)定位受影响的目录。确认当前版本、已有改动、期望行为、需保留的行为和验收条件。缺少关键决定时先确认，继续不依赖该决定的工作。
2. 按[架构 §12](ARCHITECTURE.md#12-ai-友好型目录结构)找实现和相邻测试。上下文有限时，按命令名、事件名或类型查对应规范段落，保留路径、关键符号与验收条件。规范与实现有差异时写明依据和影响。
3. 跨层任务先约定输入输出、单位、缺省和失败语义，附一组[正反例](AI_TASK_CARD.md#契约示例)。约定变化时在原任务更新，列出受影响的消费者和需要重验的结论。
4. 并行写入优先使用各自已有或获准建立的独立工作区。明确每人可写的文件，指定共享类型、注册表、消息表等重叠文件的整合人。发现同处新改动时先协调，保留他人工作。只读审查可并行。

同一工作区还要协调两类共享资源。由整合人安排有冲突的操作依次进行，分工本身不授予操作权限。

| 共享资源 | 冲突与处理 |
| --- | --- |
| Git 暂存区与格式化 | [提交钩子](../.husky/pre-commit)会触发 §8.3 的自动修复。暂存、批量格式化或提交前先核对文件归属，操作后复查实际差异。只检查 Rust 格式用 `cargo fmt --check --all` |
| 桌面 MCP sidecar | [构建脚本](../scripts/build-mcp-sidecar.mjs)将同一目标平台的 debug 和 release 产物复制到同一个 `binaries/` 路径。构建与使用该产物的验证或打包应一起协调，记录实际版本、平台与构建模式 |

### 11.2 选择验证范围

下表用于任务级验证，命令从仓库根目录执行。跨层变更组合对应检查。PR 对照[贡献指南](../CONTRIBUTING.md#pull-request-checks)，发布另按[发布检查清单](#发布检查清单)和[发布指南](RELEASE_GUIDE.md)执行。所有阶段均按用户授权操作，未执行的检查说明原因和剩余风险。

| 影响范围 | 建议检查 | 如何判断覆盖范围 |
| --- | --- | --- |
| 纯协作规则、内部文档 | `git diff --check`、`git diff --cached --check`，逐项核对链接、导入、目标路径和示例命令 | 对照 `git status --short -uall` 单独检查未跟踪文件，两条 diff 都不包含它们 |
| React 页面、状态或组件 | `pnpm --filter @aiproxy/desktop lint`、`pnpm --filter @aiproxy/desktop typecheck`、`pnpm --filter @aiproxy/desktop test src/features/sessions/encrypted-tunnels.helpers.test.ts` | 示例只测分组 helper，换成实际受影响的包内测试路径。只查依赖边界可用 `pnpm --filter @aiproxy/desktop lint:architecture` |
| 界面文案或内置帮助 | 文案用 `pnpm --filter @aiproxy/desktop test src/i18n/index.test.ts`。帮助至少用 `pnpm --filter @aiproxy/desktop test src/features/docs/docs-navigation.test.ts` | 文档页行为或新指南渲染另查 `pnpm --filter @aiproxy/desktop test src/pages/docs/index.test.tsx`。双语内容含义仍需对读 |
| Tauri 命令、事件与共享类型 | `pnpm check:api-contract`、`pnpm --filter @aiproxy/shared-types test`、`pnpm typecheck`，再选对应的消费者与 Rust 测试 | [契约脚本](../scripts/check-api-contract.mjs) 用文本匹配核对已注册命令是否记录、前端监听的事件是否有后端发送。它不校验字段、运行时解析或 MCP 协议 |
| 桌面 Rust 或核心库 | 例 `cargo test -p aiproxy-desktop --bin AIProxy encrypted_tunnels`、`cargo test -p aiproxy-proxy-core encrypted_tunnel` | 按 [Cargo 包名](ARCHITECTURE.md#13-目录职责说明)与测试名筛选，确认实际命中用例。桌面构建需准备对应平台的 sidecar |
| MCP 工具或独立模式 | `cargo test -p aiproxy-mcp --test tools sidecar_handles_mcp_initialize_and_tools_list` | 该用例启动本地 sidecar，检查初始化和工具声明。权限、工具行为和[独立抓包冒烟](RELEASE_GUIDE.md#1-发布前统一检查)需另选对应验证 |

`pnpm test` 运行工作区 JS/TS 测试。Rust 全仓测试为 `cargo test --workspace`，涉及桌面或整套集成验证时按[构建指南](BUILD_RUN_PACKAGE_GUIDE.md)先用 `node scripts/build-mcp-sidecar.mjs --profile debug` 准备 sidecar。浏览器开发模式的 fallback 结果不能证明桌面 IPC、系统代理或证书操作成功。

### 11.3 交接

跨会话、换人或换模型时，在双方可见的现有任务或对话内使用[任务卡](AI_TASK_CARD.md)。小改动用一句话即可。交接前移除凭证、个人信息、私有地址及无关请求内容，截图同样处理。

接手方先核对当前差异和授权范围。整合后按最终版本复核受影响的契约和用户路径，分开记录已验证与待验证项。交由其他开发者或模型复核时按[独立审查指南](AI_REVIEW.md)报告证据与限制。

### 11.4 维护协作入口

- 全仓共用的约束放在根 `AGENTS.md`，只影响某一层的做法放在对应目录。工具专用入口链接到共用规则，避免按模型维护多份副本。
- 新增或调整页面、crate、命令时，分别核对[页面映射](PAGE_BLUEPRINTS.md#12-页面与模块映射)、[目录职责](ARCHITECTURE.md#13-目录职责说明)和 [API 规范](API_SPEC.md)。检查示例里的路径及脚本仍然可用。
- 计划与阶段性记录放在[文档索引](README.md)对应分组，标明适用范围与状态。已采纳的约束同步到现行规范，临时进度留在任务交接中。

## 12. 落地执行清单

后续每次开发任务默认检查以下事项：

- 是否遵循现有架构边界
- 是否复用已有模块与类型
- 是否做输入校验与异常处理
- 是否补充结构化日志
- 是否补充单元测试
- 是否同步更新相关文档
- 是否同步更新受影响的 `apps/desktop/user-guides/{zh-CN,en}` 帮助文档，并通过文档清单 / 双语 parity 相关测试
- **是否为三个平台（Windows / macOS / Linux）都提供了实现或合理的 fallback**

## 13. 优先级说明

若出现规范冲突，按以下优先级执行：

1. 用户明确要求
2. `docs/PRD.md`
3. `docs/ARCHITECTURE.md`
4. `docs/API_SPEC.md`
5. `docs/UI_GUIDELINES.md`
6. `docs/ENGINEERING_GUIDELINES.md`

如需偏离本规范，必须先在文档中记录原因。

## 14. M2 实现约束

### 14.1 hyper 与 reqwest 使用边界

`proxy-core` 中 `forward_request()` 使用 `hyper` 替代 `reqwest`，通过自定义 `TimingConnector` 采集全部 7 个 timing 阶段。以下是使用边界：

- `forward_request()`（代理捕获路径）：使用 `hyper` + `TimingConnector`，可采集 dns / connect / tls / request_send / waiting / response_read / total
- `send_direct_request()`（Compose 路径）：继续使用 `reqwest`，仅提供 totalMs / waitingMs / responseReadMs
- `TimingConnector` 实现 `hyper::service::Service` trait，通过 `Instant` 时间戳计算各阶段耗时
- `timing_source` 字段（`"proxy" | "compose" | "har-import"`）标识 timing 数据来源，前端 `WaterfallChart` 据此调整展示粒度
- 新增 HTTP 客户端能力时，应优先评估是否需要完整 timing 采集；如果需要，应复用 `TimingConnector` 模式而非重新实现
- 客户端 TLS 配置统一由 `tls-manager::client` 提供（`build_dangerous_client_config` / `build_dangerous_tls_connector_with_alpn`），`proxy-core` 不再自行构建 `ClientConfig`；详见 `docs/DECISIONS/ADR-003-proxy-http-client-strategy.md`

### 14.2 Insights 聚合与 SQL 查询性能

桌面 Insights 页面以当前可见会话摘要为唯一数据来源，由前端聚合（含 HAR 导入与未提交/失败写入的摘要，约 150ms 节流）；不得用 SQLite 持久化结果在延迟后覆盖页面统计，除非有与可见摘要一致的证明。`get_insights` 命令仍通过 `compute_insights()` 提供 SQLite 聚合，其性能约束如下：

- `compute_insights()` 应优先使用 SQLite 聚合查询，避免把完整会话列表加载到 Rust 内存中再统计
- Host 分组统计、状态码分布、方法分布使用 `GROUP BY` 聚合，不加载完整会话列表到内存
- 慢请求排名使用 `ORDER BY duration_ms DESC LIMIT N`，避免无限制排序
- P50/P95/P99 使用有界查询结果计算；host 级 P95 子查询必须传播 prepare/query/row decode 错误，禁止失败时静默返回 `0.0`
- 查询范围由 `InsightsFilter` 控制，支持 `session_ids`、`host_exact`、`host_keyword` 和 `excluded_hosts`
- 当会话量超过一定阈值时，应考虑增加时间范围过滤（`startTime` / `endTime`）避免查询超时
- 导出（Markdown / JSON）由前端纯函数生成，不涉及额外数据库查询
