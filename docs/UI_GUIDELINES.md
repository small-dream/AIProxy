# AIProxy UI Guidelines

## 1. 文档信息

- 产品代号：`AIProxy`
- 文档类型：UI / UX 设计规范
- 当前阶段：`P0 功能闭环 / 商业化前产品化`
- 文档状态：`Living Spec v1.1`
- 关联文档：
  - `docs/PRD.md`
  - `docs/ARCHITECTURE.md`
  - `docs/PAGE_BLUEPRINTS.md`

## 2. 设计目标

AIProxy 的界面目标不是“炫”，而是“高效、稳定、可读、专业”。作为开发者工具，其设计优先级如下：

1. 信息密度足够高
2. 高频操作路径足够短
3. 状态反馈足够明确
4. 长时间使用不疲劳
5. 跨平台视觉一致

## 3. 设计原则

- **Material Design 3**：采用现代 Material 体系，但避免移动端化过强
- **桌面优先**：交互以鼠标、键盘、分栏布局和右键菜单为中心
- **效率优先**：保证抓包主流程尽量不跳页
- **一致性优先**：同类对象使用同一种视觉与交互模型
- **渐进暴露**：高级功能不干扰基础功能
- **可预测性**：所有状态变化都应被用户感知
- **多语言一致性**：中英文切换后布局、信息层级与操作路径保持一致

## 3.1 多语言设计约束

- 首批支持 `简体中文` 与 `English`
- 默认跟随系统语言，允许用户在设置页显式覆盖
- 中英文文案长度差异较大时，按钮、标签页、状态栏和对话框需保证不截断关键含义
- 标题、按钮、说明文案和空状态必须成组翻译，避免页面出现混合语言
- 术语保持稳定：
  - `Sessions` / `会话`
  - `Compose` / `构造请求`
  - `Collections` / `集合`
  - `Compare` / `对比`
  - `Environment` / `环境`
  - `Global Variables` / `全局变量`
  - `Certificates` / `证书`
  - `Rules` / `规则`
  - `Settings` / `设置`
- 设置页采用页面内二级目录；目录项中英文译法必须与分区标题一致，搜索结果必须显示所属分区，避免用户误入同名设置
- 中文界面的导航、操作、说明、校验、空状态和动态摘要统一使用中文，不把可翻译的界面术语当作协议标识保留英文；同一规则覆盖构造请求、集合、会话检视、对比、断点、改写、设置和帮助文档。
- 上下文明确时使用「请求头 / 响应头」「请求体 / 响应体」；通用组件同时服务请求与响应时使用「消息头 / 消息体」。统一使用「查询参数」「原始内容」「尾部字段」「时序」「差异」「本地映射 / 远程映射」「模拟响应」。
- 构造请求的标签为「请求头 / 请求体 / 查询参数」，请求体类型为「无 / 多部分表单 / URL 编码表单 / 原始内容」；英文界面沿用英文术语。悬浮说明补充完整协议类型：multipart/form-data、application/x-www-form-urlencoded，不在所有主标签后重复英文括注。
- 空状态保留事实差异：「此请求不发送请求体」表示主动选择无请求体；「未捕获请求体 / 未捕获响应体」表示缺少捕获内容；「服务端未返回响应体（0 字节）」表示已确认响应为空。
- 代码、协议名、HTTP 方法、域名、端口、URL、实际消息头名称和值（如 Content-Type、Authorization）、JSON 字段和路径等技术标识保持原样，不做翻译；不得对原始抓包、导出、API 字段或用户输入做全局字符串替换。
- 对比工作台的分组标题、变化类型、元数据标签和状态说明必须经过国际化层；实际消息头名、参数名、JSON 路径和左右值保持原文。
- 主机分组、筛选和菜单使用「主机」；设置使用「API 密钥 / 服务地址 / 提交标识」，诊断与自动化摘要使用「后台服务 / 数据库结构 / 变更集 / 运行时版本 / 执行记录 / 站点来源」。这些界面标签不改变 HTTP Host 头、origin 值、MCP 字段、资源 ID 或原始数据。

## 3.2 外观主题约束

- 首批支持 `Light`、`Dark` 与 `Follow System`
- 默认跟随系统外观，允许用户在设置页显式覆盖
- 主题切换必须作用于应用壳层、导航、卡片、表格、代码区与状态栏，不允许只切页面背景
- 跟随系统时，应响应桌面外观变化并自动切换，不要求用户重启应用
- 首屏加载应尽量避免亮色/暗色闪烁

## 3.3 原生菜单本地化

macOS 原生菜单（File/Edit/View/Proxy/Tools/Window/Help）已本地化，随界面显示语言切换：

- 字符串来源：Rust 侧 `rust-i18n`（`src-tauri/locales/{en,zh-CN}.yml`），独立于前端 webview 目录。
- 切换流程：Settings 改显示语言 → `AppProviders` effect → `setMenuLocale(preference)` → Rust `apply_locale`（持久化 + `set_locale` + 重建）。
- 术语约束：菜单导航/主题项译法必须与前端一致（Compose=构造请求、Throttling=弱网、主题=暗黑/浅色/跟随系统）。
- `PredefinedMenuItem`（剪切/复制/最小化/退出等）由 macOS 系统本地化，不在本项目翻译范围。
- Windows/Linux 暂无原生菜单；命令前向兼容。

## 4. 品牌与视觉基调

## 4.1 品牌关键词

- Precision
- Observability
- Professional
- Efficient

## 4.2 UI 风格

- 基于 Material Design 3 的专业桌面风格
- 扁平化为主，轻量层级阴影
- 避免拟物和过度玻璃态效果
- 保持代码工具类产品的“克制感”

## 5. 主题系统

## 5.1 主色板

- `Primary`: `#2962FF`
- `Primary Container`: `#D6E4FF`
- `Secondary`: `#00BFA5`
- `Secondary Container`: `#B9F5EE`
- `Error`: `#D32F2F`
- `Warning`: `#ED6C02`
- `Info`: `#0288D1`
- `Success`: `#2E7D32`

## 5.2 中性色

### Light

- `Background`: `#F7F9FC`
- `Surface`: `#FFFFFF`
- `Surface Variant`: `#EEF2F7`
- `Outline`: `#C4CAD4`
- `Text Primary`: `#17202A`
- `Text Secondary`: `#556070`

建议语义分工：

- `Background`：应用壳层与页面大底
- `Surface`：主要工作面板与卡片容器
- `Surface Variant`：次级工具条、代码区、hover 背景
- `Outline`：分隔线、面板边框、拖拽分栏线

### Dark

- `Background`: `#121212`
- `Surface`: `#1B1F24`
- `Surface Variant`: `#232A33`
- `Outline`: `#4A5563`
- `Text Primary`: `#F5F7FA`
- `Text Secondary`: `#AAB4C0`

当前实现约束：

- 亮色与暗黑主题共享同一套 spacing、radius 与组件结构
- 主题选择入口位于 `Settings Page > Appearance`
- `system` 模式下使用系统外观解析结果作为最终主题
- JSON / 代码类视图在亮暗主题下分别使用独立语法高亮配色，保证可读性

## 5.3 状态色映射

- `2xx`: 绿色
- `3xx`: 蓝色
- `4xx`: 橙色
- `5xx`: 红色
- `Pending`: 紫色
- `WebSocket`: 青色

## 6. 字体与排版

## 6.1 字体体系

- 正文字体：`Inter`, `Segoe UI`, `SF Pro`, 系统无衬线回退
- 等宽字体：`JetBrains Mono`, `Consolas`, `Menlo`

## 6.2 字号规范

- 页面主标题：`24 / 32`
- 区块标题：`18 / 26`
- 卡片标题：`16 / 24`
- 正文：`14 / 22`
- 表格内容：`13 / 20`
- 辅助信息：`12 / 18`
- 代码区：`12` 或 `13`
- Markdown 阅读区（`MarkdownRenderer` comfortable density）：H1 `26`、H2 `22`、H3 `18`、正文 `15`、代码 `13`；`compact` density 用于 AI 总结面板（正文 `13`、代码 `12`）

## 6.3 字重规范

- 页面标题：`600`
- 区块标题：`600`
- 常规正文：`400`
- 数据强调：`500`
- 表头：`600`

## 7. 栅格与间距

## 7.1 间距体系

采用 4pt 基线：

- `4`：极小间距
- `8`：紧凑间距
- `12`：组件内常规间距
- `16`：区块内间距
- `24`：模块间距
- `32`：页面级间距

## 7.2 圆角规范

- 输入框、按钮、Chip：`8`
- 卡片：`12`
- 对话框：`16`
- 顶层大型容器：`16`

## 7.3 阴影规范

- 默认卡片：低层级阴影
- 弹出层：中层级阴影
- 禁止大面积重阴影

## 8. 布局规范

## 8.1 应用主框架

```text
App Shell
├─ Top App Bar
├─ Left Navigation Rail
├─ Main Workspace
│  ├─ Toolbar
│  ├─ Primary Pane
│  └─ Secondary Pane
└─ Bottom Status Bar
```

## 8.2 顶部栏规范

顶部栏承载全局状态与高频操作入口：

- 应用标识
- 当前页面上下文
- Start / Stop Proxy
- Enable / Disable System Proxy
- Clear Sessions
- 代理运行状态摘要
- 设置入口
- 发现新版本时，在窗口右侧显示紧凑的蓝色“更新”主按钮（参考 VS Code）；点击后打开更新详情对话框，版本号与更新说明在对话框内展示，继续沿用下载进度、安装与重启流程
- 更新说明从双语发布摘要中按当前语言提取（中文取「更新内容」、英文取「What's new」），以 Markdown 富文本渲染，不展示另一语言与安装说明；无对应小节时显示「暂无更新说明」占位

设计要求：

- 高度建议 `56`；Windows / Linux 自定义菜单栏当前固定 `48`，必须高于 `40` 的 Start / Stop 主按钮，给主按钮保留上下内边距，避免圆角贴住窗口上沿被裁切
- 保持轻量，不承载会话级筛选输入
- 左侧展示上下文，右侧展示全局入口
- 代理运行状态必须持续可见
- Start / Stop Proxy 是全局唯一主操作，尺寸大于其他图标按钮（medium / 40px）；录制中在 Stop 按钮旁显示红色脉冲圆点 + 已录制时长（mm:ss，超 1 小时为 h:mm:ss），动画遵循 `prefers-reduced-motion`
- Start / Stop、录制时长、系统代理开关与会话级操作组成同一排居中控制，只在 **Sessions** 工作区（`/`）渲染；切换到其它页面时隐藏这排按钮，只保留菜单栏与窗口控制，其中 Start / Stop 仍可通过「代理」菜单触发，系统代理状态与开关在底部状态栏常驻

## 8.3 左侧导航规范

- 使用 `Navigation Rail` 或桌面增强版侧边栏
- 一级导航保持 8~10 个以内
- 当前激活项突出显示
- 支持图标 + 文本组合

导航项建议（与 `docs/PRD.md` 8.1、实际路由保持一致）：

- Sessions
- Insights
- Compose
- Collections
- Compare
- Rules（统一承载 Breakpoints / Rewrite Rules / Map Local / Map Remote / DNS Mapping / Script Rules）
- Throttling
- Certificates
- Settings

文档页属于帮助内容，不作为一级导航项；通过 **帮助 → AIProxy 文档** 打开。

## 8.4 主工作台规范

抓包中心采用桌面优先的“页面轻量工具栏 + 左侧树形会话浏览区 + 中间可拖拽分隔条 + 右侧详情工作区”结构。

### 推荐布局比例

- 页面过滤栏高度：`40 - 48`
- 左侧会话浏览区宽度：`28% - 36%`
- 右侧详情工作区宽度：`64% - 72%`
- 底部固定控制栏高度：`44 - 56`

### 主工作台结构树

```text
Capture Workspace
├─ Sessions Header Toolbar
│  ├─ Quick Search
│  ├─ Clear Sessions
│  └─ Export
├─ Content Split Pane
│  ├─ Session Explorer Pane
│  │  ├─ Domain / Host Tree
│  │  ├─ Path Branch Nodes
│  │  ├─ Request Nodes
│  │  └─ Empty / Loading / Error State
│  ├─ Split Resize Handle
│  └─ Session Inspector Workspace
│     ├─ Inspector Summary Bar
│     ├─ Request Pane
│     └─ Response Pane
├─ Session Context Menu
└─ Session Export Dialog / Snackbar Feedback
   ├─ Active Proxy Preset
   └─ Port / SSL Summary
```

### 布局目标

- 用户选中一条请求后无需跳页即可查看详情
- 左侧树必须支持快速定位 `host -> request`
- 搜索和过滤必须贴近会话列表，而不是放到全局壳层中
- 会话浏览区支持高密度树形浏览，详情区支持深入分析
- 详情区宽度不能小到影响 Header / Raw / JSON 阅读
- 全局抓包控制必须固定可见，不随页面内容滚动

### 行为约束

- 分栏拖拽宽度必须可记忆
- 左侧树滚动与详情区滚动互不影响
- 左右分栏支持拖拽调整宽度，并记忆用户上次设置
- 切换选中会话时，详情区只更新内容，不整体闪烁重绘
- 过滤栏必须保持轻量，不能重新膨胀为大卡片工具区
- 分组节点展开 / 收起不应打断当前选中请求

## 8.5 底部状态栏规范

展示：

- 代理状态
- 当前代理预设
- 代理端口
- SSL 状态
- 系统代理状态
- 错误提示或后台任务提示

系统代理恢复失败警告（`proxyStatus.systemProxyRecoveryWarning` 存在时）必须在状态栏渲染一个 warning 色 StatusItem（图标 + 短标签，tooltip 展示原因，点击跳转设置页）——恢复失败意味着整机可能断网，不允许只留在设置页。

录制中且系统代理未开启（`proxyStatus.running && !systemProxyEnabled`）时，系统代理 StatusItem 图标必须显示 warning 色，tooltip 说明「仅抓取手动指向代理端口的流量」并引导点击开启——Recording 状态不能被误解为整机抓包。

## 9. 页面规范

页面规范分两层维护：

- `docs/UI_GUIDELINES.md`：定义视觉、布局、组件和交互规范
- `docs/PAGE_BLUEPRINTS.md`：定义页面级低保真线框、组件树、状态模型与事件流

当核心页面结构发生变化时，必须同步更新这两个文档，避免“视觉规范”和“实现蓝图”脱节。

### 页面蓝图索引

- `Sessions Page`：抓包主工作台、会话列表、详情检查器
- `Compose Page`：请求构造、响应预览（已实现），模板面板（待实现）
- `Collections Page`：集合树、请求列表、请求编辑器三栏工作台（已实现）
- `Throttling Page`：弱网预设与定向规则的运行状态 + 编辑工作台（已实现 P0/P1）
- `Insights Page`：流量统计分析面板（已实现首版）
- `Compare Page`：请求 / 响应 Diff 与 AI 总结（已实现发布硬化版）
- `Rules Page`：规则类型切换（Breakpoint / Rewrite / Mapping / Script）、规则列表、规则编辑器
- `Certificates Page`：证书状态、安装引导、风险说明
- `Settings Page`：代理预设、设置导航与设置内容区
- `Docs Page`：应用内文档查看器，离线浏览 `apps/desktop/user-guides` 用户指南（仅 Help 菜单入口，不占用左侧主导航）

## 9.1 Sessions Page

### 页面定位

Sessions Page 是产品的主工作台，承担“抓包、筛选、定位、查看、重放”的主路径。

### 页面结构树

```text
Sessions Page
├─ Sessions Header Toolbar
│  ├─ Session Search
│  ├─ Clear Sessions Button
│  └─ Export Button
├─ Capture Workspace
│  ├─ Session Explorer Pane
│  │  ├─ Host Group Tree
│  │  ├─ Path Branch Nodes
│  │  ├─ Request Rows
│  │  └─ Empty / Loading / Error State
│  ├─ Split Resize Handle
│  └─ Session Inspector Workspace
│     ├─ Inspector Summary Bar
│     ├─ Request Pane
│     └─ Response Pane
├─ Session Context Menu
├─ Session Export Dialog
└─ Snackbar Feedback
```

### 页面区域定义

#### `Sessions Header Toolbar`

- 位于主内容区最上方
- 只保留会话搜索与页面级辅助动作
- 必须是高密度、低视觉噪音的桌面工具条
- 不承载 Start / Stop Proxy 等全局操作
- 当前实现包含：`Search`、`Clear Sessions`、`Export`

#### `Session Explorer Pane`

- 左主栏
- 默认按 `domain / host` 分组
- 组节点展开后展示请求项
- 列表底部搜索框右侧提供「组内请求排序」，默认「抓包顺序」，可选「最新优先」「耗时最长优先」「体积最大优先」。只改变同一目录下的请求顺序，保持主机、目录、当前选中项和对应详情不变。
- 右键单条请求可「组内置顶」或「标记请求」，可分别取消。置顶图钉使用主色，标记旗帜使用警告色，两者都出现在资源图标前。置顶项在同级请求中优先，标记不改变排序。筛选隐藏的请求仍保留这些选择。
- 无 HTTP 状态码且没有失败信息的请求持续显示等待中。两分钟后悬停图标提示仍在等待最终结果，流可能还在传输。继续显示已有详情，不将等待时间转换为 HTTP 504 或推算结束时间。
- 每条请求项需能直接看到 `method / path / status / duration`
- 支持键盘导航：`↑/↓` 切换会话（按树可见顺序，折叠的 host/分支不可达）、`Home/End` 跳首尾、`Esc` 取消多选
- 支持多选：`⌘/Ctrl+点击` 切换成员、`Shift+点击` 按树可见顺序范围选择；多选行用 secondary 色与单选区分
- 多选后列表顶部出现批量操作条：`Export`（批量导出 HAR）、`Save responses`（按实际写入数计数）、`Delete`（需确认）、`Clear`
- 叶子 tooltip 追加快捷键提示；被断点挂起的会话行显示暂停标记（`PauseCircle` + tooltip）
- 会话叶子节点支持右键打开 `SessionContextMenu`
- Host 分组节点与 host 分支支持右键打开 `DomainContextMenu`
- URL 路径分支节点（树中的「目录」）支持右键打开 `SessionFolderContextMenu`
- Host 被聚焦时，其他 Host 以降透明度形式退场，而不是完全隐藏
- **Encrypted 分组**：位于普通域名与 `Unfocused` 之后、默认折叠；无可见记录时隐藏，仅有加密连接时仍显示并允许清空会话。只展示当前活动工作区的记录（切换工作区不串数据）；组标题为「Encrypted (N)」，N 为当前可见的 `host:port` 组合数（不是连接数）；`Show only throttled` 开启时整组隐藏
- Encrypted 子项在同一工作区、同一会话容器内按规范化的小写 `host:port` 聚合，行首使用 `LockRounded` 警告色图标，label 为 `host:port`，tooltip 显示连接数与“未解密”说明；搜索可匹配 host、port 或 `host:port`，`Ignored` 过滤同样生效
- Encrypted 选中态与普通会话选中态**互斥**：选中加密域名会清空普通会话选择与多选，右侧整个详情区切换为隧道 Overview；选回普通会话时恢复原 Inspector。清空、过滤或缓存回收导致选中项消失时必须移除过期详情
- Encrypted 组展开状态复用容器的 `expandedHosts`（键 `__encrypted__`），不新增独立持久化字段

#### `Session Filter Input`（全字段搜索）

- 列表底部输入框同时是**全字段搜索**入口：匹配 host / path / url / method / statusCode / mimeType / httpVersion / 协议（`matchesKeyword`），例如输入 `404` 或 `json` 即可过滤到对应状态码 / MIME 的请求
- 输入经 150ms 防抖写入容器 `searchValue`；不再与 host 子串过滤串联，避免遮蔽全字段命中

#### `Split Resize Handle`

- 位于会话树与详情区之间 / Inspector 上下分栏之间
- 使用 1px 细线渲染，通过 `::after` 伪元素（`inset: -3px 0` 或 `inset: 0 -3px`）提供不可见但易于抓取的拖拽热区
- 拖拽热区宽度约 9px（水平）或高度约 7px（垂直），保证精确操作
- 悬停时分割线颜色变为 `primary.main`，提供即时视觉反馈
- 仅在桌面宽度下展示
- 支持拖拽调整 Explorer 宽度 / Inspector 分栏比例
- 宽度 / 比例变更应被记忆（`localStorage`），避免用户每次打开都重新布局

#### `Session Inspector Workspace`

- 右详情栏
- 与树形浏览区选中项强绑定
- 顶部显示 `Inspector Summary Bar`，承载 Method / URL / Status / Duration / Repeat
- 中部拆成上下两个面板：`Request Pane` 与 `Response Pane`
- `Request Pane` 支持收起，并单独维护 tabs 与搜索
- `Response Pane` 独立维护 tabs 与搜索
- JSON 树视图（JSON Tab）支持通过拖拽列分隔线调整 Name / Type / Value 三列宽度，列宽在当前会话内维持，切换 tab 或选中项时重置为默认 1/3 均分

#### `Session Context Menu`

- 触发方式：右键会话叶子节点
- 定位方式：以鼠标指针位置为锚点弹出
- 菜单项应按动作组分块，并使用 `Divider` 分隔
- JSON 树视图中右键节点提供 `Copy Key`（复制字段名）和 `Copy Value`（复制字段值，对象/数组以格式化 JSON 输出，字符串不带引号）
- 代码块视图（JSON Text、Raw、Text Body）中选中文字后右键提供 `Copy`（复制选中文字）和 `Search`（用选中文字激活搜索栏）
- JSON Text 视图双击按语义 token 吸附选区：字符串与键名选中引号内的内容，数字、`true` / `false` / `null` 选中整个字面量；三击选中光标所在行（忽略缩进与行尾空白）；按住 Option / Shift / Command 的双击仍交回系统原生选择
- JSON Text 视图右键时按指针位置解析 token，提供 `Copy Key`（键名）或 `Copy Value`（字符串不带引号）与 `Copy Path`（`$.store.book[0].title` 形式的路径，文本不是可解析 JSON 时不显示）；选中内容与该 token 完全相同时合并为一项 `Copy`
- 代码块选区在右键菜单打开期间不能消失，也不允许出现两层叠加的高亮：菜单打开时组件按与 `::selection` 相同的颜色自绘选区（并清掉系统选区），关闭时再恢复系统选区——复制、`Search`、`Esc` 保留选区，点击菜单外则清空；没有选中文字时高亮指针下的 token，让 `Copy Key` / `Copy Value` / `Copy Path` 的作用对象可见
- 媒体预览区（图片）右键提供 `Copy Image`（复制图片到剪贴板）、`Save Image As...`（图片另存为）、`Copy Image URL`（复制图片地址）、`Open in Browser`（在浏览器中打开）
- 媒体预览区（音频/视频）右键提供 `Save As...`（另存为）、`Copy URL`（复制地址）、`Open in Browser`（在浏览器中打开）

#### `Domain Context Menu`

- 触发方式：右键 Host 分组节点或 host 分支
- 定位方式：与其他上下文菜单一致，以鼠标指针位置为锚点弹出
- 提供 `Copy Host URL`：复制当前 host 的 URL origin（协议 + host + 显式端口，不含路径、查询参数），协议与端口取该 host 最新一条已捕获会话
- 提供 `Save All Files...`（该 host 下所有响应体落盘）、`Export Host`（导出 HAR）
- Host 视图状态：`Focus / Unfocus Host`、`Ignore / Stop Ignoring Host`（与会话叶子菜单一致）
- SSL 解密策略：
  - `Add to Include list`：把 host 加入 `Workspace.sslProxying.include`（启用条目并打开 `includeEnabled`，同时从 `sslBlindHosts` 移除该 host），代理运行时自动重启使白名单生效；若已有同名条目则复用并重新启用，不得追加重复项；若 host 命中已启用的 Exclude 条目，则必须中止本次修改并提示用户先移除排除项，不能出现“已加入但完全不生效”的静默结果；保存失败与保存成功但重启失败必须分阶段提示
  - `Disable / Enable SSL Decryption`：写 `Workspace.sslBlindHosts` 并重启代理生效
- Host 级 SSL 策略只出现在 `DomainContextMenu`，会话叶子菜单不再重复提供

#### `Encrypted Context Menu`

- 触发方式：右键 Encrypted 子项
- 组内动作分块：`Add to Include list`、`Copy Host`、`Ignore Host / Stop Ignoring Host`
- `Add to Include list` 复用 Domain Context Menu 的工作区保存 + 代理重启流程：已有同名禁用条目时必须重新启用而不是重复追加；命中有效 Exclude 时必须中止并提示先移除排除项；保存失败与“保存成功但重启失败”必须使用不同提示，不能把两阶段失败混为一条
- 成功加入 Include 后只影响后续新连接；历史 Encrypted 统计保留，不因加入白名单而消失

#### `Encrypted Tunnel Overview`

- 使用整个右侧详情区，沿用 Inspector 的键值网格；General 固定展示，Connections / Timing / Size 可折叠；不显示 Request / Response / Repeat / Summary / Chart
- General：`Host`（`host:port`）、`Notes`（未解密原因，首版为 Include 未命中）、`Protocol`（`CONNECT / TCP`）
- Connections：`Total / Completed / Active / Failed`，`Interrupted` 仅在大于 0 时单列；每次连接尝试只计一次
- Timing：`Start`、`Last Activity`、`Timespan`、`Average Connect`；平均连接只统计拨号成功且带 `connectMs` 的连接，缺失时显示 `—`
- Size：`Sent / Received / Combined`，小于 1 KB 时以字节显示，否则以 KB / MB / GB 显示并保留两位小数
- 不推断隧道内的请求路径、HTTP 版本、请求次数、DNS 或 TLS 握手耗时，也不展示任何明文头部或正文

#### `Session Folder Context Menu`

- 触发方式：右键会话树中的 URL 路径分支节点（即树里的「目录」）
- 定位方式：与其他上下文菜单一致，以鼠标指针位置为锚点弹出
- 提供 `Save All Files...`：把该目录下（含所有子目录）每个请求的响应体保存为文件
- 落盘层级为**去掉域名后的完整 URL 路径**：右键 `assets` 得到 `所选目录/assets/...`，右键哪一层结果一致，便于多次保存合并到同一目录
- 目录下没有可保存请求时该项置灰，而不是隐藏
- Host 节点的 `DomainContextMenu` 提供同一入口，置于 `Export Host` 之上

#### `Save Response Files Dialog`

- 仅在**疑似存在同名冲突**时出现：若所选目录下每个请求都落到不同文件，策略无意义，直接跳过对话框拉起目录选择器
- 冲突判定以 `host + URL 路径（去 query）` 为键，是**启发式预检**：能抓住「同路径不同 query」这类常见冲突，但后端还会做 dot-segment 归并、百分号解码、按 MIME 补扩展名、目录 URL 落 `index.<ext>` 等归一化，可能撞出预检没预见的冲突。漏报是安全方向的取舍——此时隐式走 `keepAll`（加序号全保留，不丢数据），但用户失去了选 `latestOnly` 的机会。有意不在此复刻后端清洗逻辑，避免两套实现漂移
- 由目录 / host 右键的 `Save All Files...` 打开，确认后才由后端拉起系统目录选择器
- 顶部以 `Alert` 呈现「即将保存 N 个请求」，N 已排除 WebSocket 会话
- 单选组决定同一文件被多次抓到时的取舍：默认「只保留最后一次请求」（重复导出到同一目录时**覆盖**该路径上的旧导出文件），另一项为「保存所有请求」（重名加序号，`create_new` 原子创建，既有符号链接只会计为占用、绝不穿透）
- 底部以 caption 说明目录层级还原规则与跳过策略，避免用户对落盘结果产生误解
- 用户在系统目录选择器中取消时对话框保持打开，不丢失已选策略
- 保存结果通过页面级 Snackbar 汇总，失败与跳过分开表述：「已保存 N 个」（全部成功）、「已保存 N 个，跳过 M 个」（有 WS/空响应）、「已保存 N 个，F 个写入失败」（有失败，绝不把失败说成跳过）、「没有文件成功保存到 …」（全部失败，区别于「没有可保存的文件」）；存在被截断上限裁剪过的导出文件时额外追加不完整提示

- 当前动作组：
  - 复制：`Copy URL`、`Copy Request`、`Copy Response`
  - JSON 树：`Copy Key`、`Copy Value`
  - 代码块：`Copy`、`Search`
  - 媒体预览（图片）：`Copy Image`、`Save Image As...`、`Copy Image URL`、`Open in Browser`
  - 媒体预览（音频/视频）：`Save As...`、`Copy URL`、`Open in Browser`
  - 处理：`Save Response...`、`Compose`、`Repeat`
  - 会话范围：`Export Session...`、`Pin in Group / Unpin`、`Mark Request / Unmark Request`、`Clear Others`。临时行禁用置顶、标记与清除其他会话。目标已被替换或回收时关闭菜单。
  - Host 范围：`Focus / Unfocus Host`、`Ignore / Stop Ignoring Host`
  - 跳转：`Breakpoints...`、`Map Rules...`、`Map Local…`（携带请求的 host/method/path/url 预填 Mapping 规则）
- 菜单动作完成后应自动关闭
- 复制类动作必须给出 `Snackbar` 成功反馈
- `Focus` 与 `Ignore` 属于视图状态，但**持久化到 localStorage**（`aiproxy.sessions.focusedHosts` / `ignoredHosts`）：高频抓包的固定 domain 不应每次重新设置；持久化 + 数据滤除意味着取消入口必须在被过滤数据之外（见下条 chips）
- 生效中的 `Focus` / `Ignore` / `Throttled` 过滤必须在会话列表上方以**单行可移除 chips** 呈现(`SessionFilterChips`)：每个 focused/ignored host 一枚 chip（点 × 移除），throttled 过滤一枚总开关 chip；同一类别超过 3 个 host 时聚合成一枚总 chip（如"已忽略 7 个 host"），点击弹出菜单可逐项移除或"全部清除"；被 ignore 的 host 已从数据中滤除，右键菜单不可达，chips 行是其唯一可靠的取消入口；无过滤时不渲染该行，chips 行绝对不换行增长。
- `Breakpoints...` 与 `Map Rules...` 当前都跳转到 `Rules Page`，后续可升级为深链到具体 tab

### 会话树节点建议

- 分组节点：Host、请求数量、展开状态
- 请求节点：Method、Path、Status、Duration
- 失败或异常请求：高优先级状态色提示。连接阶段失败（`statusCode=0` 且存在 `failure`）使用 `CloudOff` 图标与错误色，文案为「连接失败」；不得显示为 Pending 转圈，也不得显示为普通 Pending。收到 HTTP 响应后的错误继续走状态码 / `warning` 样式。
- 当前选中节点：明显高亮，但不应破坏整行可读性

### 详情面板标签

WebSocket 的 `Messages` 在历史查询期间和窗口不可见时也执行 10,000 条、估算载荷 64 MiB 的窗口上限。达到上限后在筛选栏上方提示有消息被省略，保留原有筛选和复制操作。

连接状态尚未确认或订阅失败时显示「状态未知」。仅活跃连接允许构造、发送或重放消息，连接关闭后已打开的草稿也应禁用发送。

- Request：`Query / Form / Body / Headers / Raw`
- Response：`Overview / Preview / Messages / Headers / Text / JSON / JSON Text / Raw / Automation / Trailers`（按 MIME 类型与协议动态显示；`Messages` 仅 WebSocket 会话，`Trailers` 仅响应携带 HTTP trailer 时显示，`Automation` 展示规则命中记录）
- `Preview` Tab 仅在响应 MIME 类型为图片（`image/*`）、音频（`audio/*`）或视频（`video/*`）时显示
- 图片预览使用 `<img>` 渲染 data URI，支持 `object-fit: contain` 自适应容器，底部展示尺寸、MIME 类型、文件大小
- 音频 / 视频预览使用原生 HTML5 `<audio>` / `<video>` 控件
- SVG 同时拥有 Text Tab（原始 XML）和 Preview Tab（渲染后图形）
- Preview Tab 的 base64 数据通过 `get_session_detail_content` 按需懒加载
- Inspector Request Overview 的 General 分组在 `failure` 存在时追加「失败原因」与「失败详情」：前者格式为 `来源 · 类型`，后者展示后端已截断并按当前视图再次脱敏的消息。无失败时两行都不渲染；不得把失败消息塞进状态码、Content-Type 或 Timing 字段。

### 详情面板内容层级

```text
Inspector Pane
├─ Inspector Summary Bar
│  ├─ Method / URL
│  ├─ Status / Duration / Size
│  └─ Repeat Action
├─ Request Pane
│  ├─ Collapse Toggle
│  ├─ Tabs: Overview / Query / Headers / Body / Form / Raw
│  └─ Optional Search Field
└─ Response Pane
   ├─ Tabs: Overview / Headers / Text / JSON / JSON Text / Raw
   └─ Optional Search Field
```

## 9.2 Compose Page — `已实现`

gRPC 客户端流和双向流的消息框提示可留空启动，显式输入 `{}` 会发送消息。启动后只有非空内容可点“发送消息”。一元和服务端流必须填写首条消息。

gRPC 工作台按调用累计请求与响应条数。历史超过 1024 条事件或 16 MiB 消息预算时，显示已省略的消息数量，保留响应头、最终状态和最新一条消息。元数据超过 256 项时单独提示。离开工作台时取消准备中和活动的调用。

### 页面定位

Compose Page 用于手工构造请求、快速重放请求与查看结果，是”主动发请求”的工作台。

### 实际页面结构

```text
Compose Page
├─ Page Header (标题 + 描述)
├─ Toolbar
│  ├─ Send Button (variant=”contained”, 含 loading spinner)
│  └─ Export cURL Button (variant=”outlined”, 复制到剪贴板 + Snackbar 确认)
├─ 上下分栏（垂直 Stack，请求在上、响应在下，各自内部滚动）
│  ├─ SectionCard “Request Builder”
│  │  ├─ Method Selector (Select: GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS)
│  │  ├─ URL Input (OutlinedInput, Enter 键触发发送)
│  │  └─ Tabs: Headers | Body | Query
│  │     ├─ Headers: EditableKeyValueTable
│  │     ├─ Body: ToggleButtonGroup (none | form-data | x-www-form-urlencoded | raw)
│  │     │  ├─ none: 空态提示文案
│  │     │  ├─ form-data / x-www-form-urlencoded: EditableKeyValueTable
│  │     │  └─ raw: 语言 Select (Text / JSON / XML / HTML / JavaScript) + multiline TextField
│  │     └─ Query: EditableKeyValueTable (自动从 URL 解析 query params)
│  └─ SectionCard “Response Preview”
│     ├─ InspectorSummaryBar (复用 Sessions Inspector 组件)
│     └─ Tabs 复用 Sessions Inspector 的响应标签集合（Overview / Headers / Body / Timing 等，见「详情面板标签」）
└─ Snackbar (cURL 复制确认)
```

### 已实现元素

- Method Selector
- URL Input（支持 Enter 键发送）
- Headers Editor（EditableKeyValueTable）
- Body Editor（TextField multiline）
- Query Editor（自动解析 URL query params）
- Send Button（含 loading 状态）
- Export cURL（前端纯函数生成，复制到剪贴板）
- Response Preview（复用 Inspector 组件：Overview/Headers/Body/Timing）
- Repeat 按钮（Sessions Inspector 摘要栏，预填数据后导航至 Compose）

### 暂未实现

- Request Presets Pane（模板/历史）
- Save Template / Duplicate 按钮

## 9.3 Collections Page — `已实现`

### 页面定位

Collections Page 是 API 集合管理页面，支持保存、分组、编辑和发送 HTTP 请求。核心对标 Postman 的 Collection 功能，亮点是可从抓包流量直接保存到 Collection。

### 页面结构

三栏布局：

- **左栏**：Collection 树（集合/文件夹），支持展开/折叠、新建、删除
- **中栏**：请求列表，显示 Method Badge + 请求名称
- **右栏**：请求编辑器（复用 Compose 的 Request/Response Section）

### 环境选择器

位于左栏底部：

- 下拉选择当前环境（`No Environment` 为默认选项）
- 右侧齿轮按钮打开 `EnvironmentManagerDialog`
- 当前环境 ID 持久化到 `localStorage`

### 变量替换视觉提示

- URL、Headers、Body 中的 `{{variable}}` 保持原样显示
- 未匹配的变量不做高亮报错，保持静默（与 Postman 行为一致）

### Collection 树图标

树节点使用 `ArrowDropDownRoundedIcon`（展开态）/ `ArrowRightRoundedIcon`（折叠态）作为展开指示器，已移除独立的文件夹图标列，合并为单图标指示展开状态。

### Collection 树拖拽交互

支持鼠标拖拽重新组织树结构，文件夹和请求项都可以拖动。

- **触发**：鼠标按下后移动 ≥4 px 才进入拖拽（`PointerSensor.activationConstraint.distance = 4`）；点击 ≤4 px 仍然作为选择/展开使用。
- **拖拽指示**：
  - **Before / After**：在被悬停行的上/下边缘渲染 2 px primary.main 颜色的指示线，仅覆盖缩进区域（不延伸到左侧 gutter）
  - **Into**：被悬停文件夹整行高亮（primary 半透明背景）
  - 被拖拽行 opacity 降到 0.4，提示用户原位置正在被搬移
- **判定区域**（基于光标 Y 在被悬停行内的相对位置）：
  - 文件夹行：上 25% = before / 中 50% = into / 下 25% = after
  - 空且已展开的文件夹：整行 = into（避免用户找不到 into 区）
  - 请求项行：上 50% = before / 下 50% = after，没有 into
- **跨类型规则**：
  - 文件夹拖到请求项行 → 无指示线，禁止（请求项不能与文件夹同级）
  - 请求项拖到文件夹行 → 始终是 into
  - 文件夹拖到自己或其后代 → 无指示线，前后端双重 cycle check
- **Spring-load**：拖动悬停在折叠文件夹的中部 ≥500 ms 自动展开该文件夹；移开或释放则清掉计时器。
- **后端写入**：松开后调用 `move_api_collection` / `move_api_collection_item`，目标 `sortOrder` 触发 dense renumber；失败时通过底部 Snackbar 反馈。乐观更新先写入 React Query 缓存，失败回滚。

## 9.4 Rules Page

### 页面定位

Rules Page 是全产品的规则配置中心，统一管理 Breakpoint、Rewrite、Map Local、Map Remote、DNS 与 Script 规则。

当前实现补充：

- 顶部使用 `Tabs` 固定承载规则类型切换（`Breakpoint / Rewrite / Mapping / Script / Agent 实验` 五个一级 tab；`Mapping` 内部再分段切换 Map Local / Map Remote / DNS）
- 前四个规则 tab 统一使用“左侧创建入口 + 规则列表，右侧身份行 + 匹配/动作区 + 吸底操作栏”的内联工作台流（Breakpoint 于 2026-09 从新增对话框迁入，见下文更新记录）；`Agent 实验` 使用只读的 change set 工作台，不复用规则编辑表单
- Rewrite 的右侧编辑区为 When / Then / Test 三段 + 吸底操作栏
- Map / DNS 的右侧编辑区为身份行 + Source & Target / Host & IP + 吸底操作栏
- Script 的右侧编辑区为身份行 + 匹配条件 + 单文件 TypeScript 脚本编辑器，编辑器需展示运行阶段（请求 / 响应）与匹配条件；保存失败必须在面板内显式提示，不允许静默失败
- 规则创建优先提供快捷模板或快捷动作（如断点的 Break on All Requests / Responses），降低首次配置门槛

### 页面结构树

```text
Rules Page
├─ Page Header
├─ Rule Type Switcher
├─ Main Split Layout
│  ├─ Rule List Pane
│  │  ├─ Create Rule
│  │  ├─ Search Rule
│  │  ├─ Templates / Quick Actions
│  │  └─ Rule Cards
│  └─ Rule Editor Pane
│     ├─ Basic Information
│     ├─ When / Match Conditions
│     ├─ Then / Action Configuration
│     ├─ Priority Settings
│     ├─ Enable Toggle
│     └─ Test / Validation Result
└─ Bottom Status Strip
```

### 布局要求

- 左侧规则列表用于查找与切换
- 右侧编辑区必须能完整容纳复杂表单
- 顶部规则类型切换必须常驻可见
- Rewrite 的 Test 面板必须始终可见或易达，帮助用户保存前确认是否命中；它是与 When / Then 同级的整宽卡片，支持从最近会话一键填充
- Rewrite 无效组合必须在编辑器内直接提示（附跳转到问题控件的链接），并阻止保存明显不会生效的配置

### 2026-08 更新（评审 §4.6 / §4.7）

- Rewrite 支持多动作：Then 区改为动作卡片列表（类型 Select + per-action 表单 +
  删除 / 上下移 / Add action），单条规则可叠加 header / query / body / redirect
- 字段级校验：空表单提交后错误直接显示在对应输入框 helperText；Alert 仅保留
  后端 saveError 与跨字段组合错误
- 批量操作：规则列表行首 Checkbox 多选，选中后顶部出现批量条（启用 / 禁用 /
  删除 / 完成 + 计数），删除结果汇总为 toast
- 拖拽排序：列表行左侧拖拽手柄可重排（PointerSensor distance 4 防误触），
  优先级按 `(N - index) * 10` 重编，仅变化项落库，失败回滚
- 导入导出：Tabs 行右端 Export / Import 按钮；导入走后端对话框 + 预览对话框
  （各类计数 + checkbox），导入规则默认禁用、全新 uuid
- 优先级输入统一为 PriorityField（带"数值越大越优先"提示）；Rewrite 中该字段收纳在编辑器 Advanced 折叠区，列表顺序即优先级
- 断点放行前校验编辑过的 JSON body（Forward / Send Mock），坏 JSON 阻断
- Map / DNS / Script / Throttle 规则编辑器补齐 matchType（contains / wildcard /
  exact / regex）选择器

### 2026-09 更新（Rewrite 标签页重构）

- 创建入口收敛：左侧五个类型按钮（Header / Query / Body / Redirect / From Template）
  合并为 New rule 主按钮 + Templates 次按钮；动作类型在 Then 卡片内的类型 Select
  中选择；列表空态直接内嵌 New rule / Browse templates 按钮
- 编辑器头部分层：身份行（规则名 + Enabled 开关）与操作区分离；Save 是唯一
  主按钮，位于编辑器固定页脚（EditorActionBar，经 ManagedRulesWorkbench 的
  editorFooter 插槽渲染为滚动区下方的兄弟节点，不随内容滚动、永不遮挡表单）；
  未保存脏标记圆点全局只显示一处（固定页脚内）；Duplicate / Remove /
  Keyboard shortcuts 收进 “...” 溢出菜单
- 删除确认对齐：单条删除与批量删除都必须经确认对话框（批量删除此前直接执行）
- 优先级去数字化：新规则自动追加到列表末尾，列表顺序即优先级；拖拽仍是主交互，
  另提供 Alt+↑/↓ 键盘重排选中规则（dnd-kit 仅支持指针，键盘重排补齐无障碍缺口）；
  原始 Priority 数值字段移入 Advanced 折叠区
- Rule tester 提升：从 320px 侧栏改为与 When / Then 同级的整宽卡片；新增
  Pick from sessions 对话框（复用 sessions 查询层，含加载 / 空 / 错误态），选中
  会话即填充 Sample URL / Method / Stage 并立即评估；Stage 下拉增加 Either，
  可按规则原样测试；“规则未启用”“不命中”“命中但永远不会执行”是三种不同的
  图标、颜色与文案——无效组合随 draft 持续评估并折叠进 verdict，命中一个
  不可能生效的规则时显示警告而非绿色 matched；无效组合 Alert（含“转到命中
  阶段”链接）也即时显示，不再等到点击 Save
- 标签纪律：必填是默认态、不加后缀，只有真正可选的字段标注“（可选）”，
  由共享的 formatRuleFieldLabel 统一实现
- 作用域提示：URL Pattern 为 `*` 或 Match Type 为 regex 时，在 Enabled 开关
  附近显示“对所有流量生效 / 正则可能命中更多流量”的双语提示；regex 模式
  在保存前做语法校验
- 页面级快捷键：Cmd/Ctrl+S 保存（输入框内也生效）、Cmd/Ctrl+D 复制当前规则、
  方向键在列表行间移动焦点、Alt+↑/↓ 重排；除 Cmd/Ctrl+S 外，焦点在输入控件
  内时不触发。可发现性：Save 按钮 Tooltip 显示平台对应快捷键（⌘S / Ctrl+S），
  “...” 溢出菜单含 Keyboard shortcuts 对话框（列出全部四个快捷键），
  规则列表底部常驻一行“拖拽或 Alt+↑/↓ 重排”提示（macOS 显示 ⌥↑/↓，由
  `reorderShortcutLabel()` 按平台生成，文案占位符为 `{{alt}}`）
- 分区标题层级：FieldGroup 的区标题（WHEN / THEN / TEST 等）为 13px / 700 /
  大写字距，视觉上压过 13px 常规字重的字段标签，但保持克制的灰度呈现
- 无障碍：所有纯图标 IconButton 带显式 aria-label；When 区的 Select 通过
  labelId 与说明文字关联；共享 `MatchTypeSelect` 用 `useId()` 生成标签 id
  并以 aria-labelledby 关联说明文字；`RuleEditorIdentity` 的 Enabled 标签 id
  同样每实例唯一；列表行启停开关的 aria-label 含“启用/禁用 + 规则名”

### 2026-09 更新（工作台模式推广到 Mapping 与 Scripts）

- Rewrite 的重构模式升格为全部托管规则域（Map Local / Map Remote / DNS /
  Scripts）的统一工作台标准，共享实现收敛在 `RulesSharedUi.tsx`：
  `RuleEditorIdentity`（身份行：规则名 + Enabled 开关 + Advanced 折叠）、
  `EditorActionBar`（固定页脚：脏标记 + Save 主按钮 + “...” 溢出菜单）、
  `AdvancedPriorityField` 与 `isEditableTarget`（输入控件焦点判定）
- 四个规则域的编辑器头部分层一致：身份行在上、固定页脚在下；新建 / 复制 /
  模板草稿都追加到列表末尾，拖拽 / Alt+↑/↓ 重排，原始 Priority 数值收纳进
  Advanced 折叠区。追加值由 `resolveNewRulePriority` 在**保存时**按当时的
  列表重新推导，而不是创建草稿时写死：这样空白新草稿仍与其“空规则”脏检查
  基线一致（新建后不会立刻显示未保存），创建后、保存前发生的重排也不会把
  新规则卡在列表中间；用户在 Advanced 里手改过 Priority 时以用户值为准
- 搜索过滤生效时重排：先经 `applyOrderedIdsWithinList` 把可见行的新顺序映射
  回全量列表（隐藏行保持原槽位），再用 `computeReorderedPriorities` 对**全量**
  规则重编号，避免只对可见子集重编号导致隐藏规则被越位
- 失败提示不残留：写操作失败后 mutation 的 error 会一直保留到下一条 mutate，
  因此切换到另一条规则时必须清空（共享 `useClearMutationErrorOnRuleChange`），
  否则旧提示会挂在新选中的规则上；清理只发生在“选中项变化”时，刚出现的
  失败提示必须保持可见，未被清空
- 页面级快捷键在各域一致可用：Cmd/Ctrl+S 保存（经 `isEditableTarget` 判定，
  输入框内同样生效）、Alt+↑/↓ 重排、方向键列表导航；Save 按钮 Tooltip 按
  平台显示 ⌘S / Ctrl+S
- 批量删除确认全域统一：Mapping 与 Scripts 的批量删除也经确认对话框，
  与 Rewrite 一致
- 列表不再显示优先级数字 chip：Mapping（Map Local / Map Remote / DNS）与
  Scripts 列表同 Rewrite 一样去掉优先级 chip，列表顺序即优先级
- Scripts 创建入口收敛：原先五个并列按钮（New Script Rule + 三个模板按钮 +
  Import File）合并为 New Script Rule 主按钮 + Templates 次按钮（打开
  模板画廊对话框，含模板说明）+ Import File 低调文本按钮；同一组入口复用为
  列表空态操作，保证空列表时仍可导入
- 工作台模式至此覆盖全部四个一级 tab；Breakpoint 的迁移见下节

### 2026-10 更新（Agent 临时规则可见性与只读约束）

- Rewrite / Map 列表中的 Agent 规则必须同时展示 warning 色「Agent」chip 与「到期 HH:mm:ss」chip，让用户区分临时规则和普通规则，并能判断何时自动失效。
- Agent 规则行不显示批量选择 Checkbox、拖拽手柄或启停 Switch；列表顺序仍按统一优先级排序，但 Agent 规则不参与拖拽/键盘重排。选中 Agent 规则时，编辑器内容整体降低不透明度并禁用编辑，顶部显示 info Alert 说明「临时 Agent 规则只读，将在指定时间自动移除」。
- Agent 规则仍可通过“...”溢出菜单删除或复制。删除走统一确认并清理注册表、辅助规则与 mock Body；复制必须去掉 `source` / `expiresAt`，生成普通持久化规则，不能继续标为 Agent。
- 规则列表上方出现 warning Alert 汇总临时规则数量与「清除全部 Agent 规则」入口。清除必须二次确认，明确“只删除临时 Agent 规则，不影响用户规则”；成功后显示移除数量，失败保留 Alert 并展示 mutation error。
- Agent 规则只读是前后端双重约束：即使绕过 UI 调用保存/批量更新，也必须返回 `RULE_READ_ONLY`；错误文案说明“复制为普通规则后再保存”。
- `agent-control-action` 事件刷新规则查询时不得清空用户当前草稿；仅刷新已保存规则列表与 Agent 通知计数。

### 2026-11 更新（Agent 实验与自动化证据）

- Rules 页新增第五个一级 tab「Agent 实验」。该 tab 使用左侧 change set 列表 + 右侧详情，不复用 Rewrite / Map 编辑器；左侧显示 `changeId`、状态、`persistent` / `ephemeral`、资源数量、`runtimeGeneration` 与创建时间，右侧显示 scope、workspace、实验、清理状态与完整资源变更。
- 常驻 Agent 资源与临时 Agent 资源在 Rewrite / Map 列表中都必须只读，并分别显示「Agent · 常驻」「Agent · 临时」chip、作用域 chip、实验状态与到期时间（如有）。用户不能在规则编辑器中修改、启停、拖拽或批量选择；必须先在「Agent 实验」中回滚，或将其转为用户规则后再编辑。
- change 详情必须显示每个资源的 `operation`、`versionBefore` / `versionAfter`、before / after 快照、依赖和 `rollbackScopeHash`。快照中的 Authorization、Cookie、password、secret、token、apiKey 等敏感键必须在 UI 再次脱敏；长字符串截断后提供明确省略标记，不展示原始凭据。
- 验证记录按 `offline`（离线变换）、`proxy`（受控代理）、`external`（真实客户端）分组。每条记录必须显示证据等级、`runtimeGeneration`、请求引用、命中规则、最终 URL、HTTP 状态、断言实际值 / 期望值与结果、证据会话、冲突诊断和 `limitations`。禁止把低级证据展示成“已完全验证”。
- 冲突解释必须区分 `not_matched`（未命中）、`shadowed`（被更高优先级规则覆盖）、`rule_failed`（规则执行失败）、`upstream_failed`（上游失败）与 `assertion_failed`（规则命中但断言不满足）；有候选规则时展示最终命中的规则与候选优先级。
- 回滚、提升、清理都必须二次确认。回滚只对 `active` 的常驻 change 启用；提升后显示“已转为用户规则”且不再允许回滚；清理临时资源只影响当前 scope 的 Agent 自有临时资源，不得删除用户规则或常驻 Agent 资源。
- `ROLLBACK_CONFLICT` 必须在详情内解释“目标或依赖已被后续修改”，并提供重新读取 change / 资源版本的入口；不得使用全局 toast 代替页面内错误。`RUNTIME_PUBLISH_FAILED` / `ACTIVATION_RECORD_FAILED` 必须提示用户先检查 change 与当前运行时状态，不能宣称完全成功或完全失败。
- `automation-changed` 到达时定向刷新 Rewrite / Map / DNS / Script / Breakpoint / Throttle / Agent 设置 / 审计 / change 查询。刷新不得清空当前编辑器草稿、搜索词、选中的 change 或验证分组展开状态。

### 2026-09 更新（Breakpoint 迁入内联工作台）

- 断点规则管理从“快捷断点卡 + 规则列表 + Add Rule 模态对话框”改为与其他
  三个域一致的内联 master-detail 工作台：创建 / 编辑都在右侧编辑区完成，
  不再有模态对话框；产品决策为内联编辑统一胜出
- 数据模型不变（BreakpointRule 无 name / priority 字段），因此共享的
  RuleEditorIdentity 的 name 与 advanced 均为可选：断点身份行只渲染
  Enabled 开关与作用域提示（`*` 显示“拦截该阶段全部流量”，regex 显示
  “拦截范围可能超出预期”）
- 匹配顺序即列表顺序：后端按数组顺序首个命中规则触发断点（first match
  wins），因此保留拖拽 / Alt+↑/↓ 重排与列表底部重排提示，但没有数值
  Priority 字段，也没有 Advanced 折叠区；搜索过滤时重排只作用于可见行，
  隐藏行保持原位（applyOrderedIdsWithinList）
- 创建入口：New Breakpoint Rule 主按钮 + Break on All Requests /
  Break on All Responses 两个次按钮（快捷全局断点保持即时落盘，已有对应
  阶段 catch-all 时按钮禁用）；空列表时表头隐藏（listControlsHidden），
  空态内嵌同一组按钮
- 持久化仍是整列表 setBreakpointRules：保存 = upsert（已存在则原位替换、
  新规则追加到末尾）；行内启停开关即时保存已保存规则版本
- 删除纪律与其他域一致：单条删除经确认对话框；新增行首 Checkbox 多选 +
  批量条（启用 / 禁用 / 删除 / 完成），批量删除同样经确认对话框；未保存
  的新草稿 Remove 直接丢弃、不弹确认
- regex 语法校验保留，改为与其他域一致的字段级 helperText
  （rulesPage.validation.regexPatternInvalid）；页面级快捷键 Cmd/Ctrl+S
  保存（isEditableTarget 守卫）与 Alt+↑/↓ 重排同样生效
- 注意区分：本节约束的是 Rules 页的断点规则管理 tab；断点命中后的实时
  拦截面板（BreakpointInterceptPanel）不在本次改动范围内，交互保持不变

## 9.4.1 Compose Page 更新 — `2026-08`

- 顶栏新增环境选择器（compact）、cURL 导入、保存到 Collection 按钮
- multipart 编辑器下半区支持附件行（attach / remove + 信任模型 hint）；
  附件只存元数据和后端短生命周期 token，发送时由 Rust 重新校验并读取文件字节编码

### 编辑区结构

- 基本信息
- 匹配条件
- 动作配置
- 优先级
- 启用状态
- 命中预览

### 交互要点

- 切换规则类型时，列表与编辑器必须同步切换，不让用户在旧上下文里误编辑
- 左侧列表项必须始终暴露：名称、启停、核心作用摘要；所有托管规则域（Rewrite / Mapping / DNS / Scripts）的列表均不显示优先级数字（列表顺序即优先级），原始数值仅在编辑器 Advanced 折叠区内可见
- 右侧编辑器应把“规则会命中谁”和“命中后会做什么”明确拆开
- 预览卡应使用自然语言总结最终效果，避免用户只看表单字段猜结果

### 断点拦截面板

- 断点命中属于高压调试时刻，面板应优先保证方法、阶段、Host、Path、状态码和队列位置可一眼识别。
- Header 与 Body 应以工作台区块展示；Header 使用紧凑行编辑，Body 使用固定高度编辑器并在编辑器内部滚动。
- 底部决策按钮必须始终可见，且不得覆盖可编辑内容；Mock 模式控制与 Drop / Forward 等最终决策分区摆放。
- Mock Response 是请求阶段的临时模式，进入后应明确显示 Mock 状态，并复用 Response 区域编辑状态码、Header 和 Body。

## 9.5 Throttling Page

### 页面定位

Throttling Page 负责让用户在“快速套预设”“精确调参数”与“只影响目标接口”之间高效切换。这里的 Throttling 指弱网 / 链路模拟，不等同于 API QPS / Quota 限流。

### 页面结构树

```text
Throttling Page
├─ Runtime Status Bar
│  ├─ Active State
│  ├─ Hits / Drops / Delay Stats
│  ├─ Temporary Enable
│  ├─ Disable Workspace-wide Throttling
│  └─ Agent Endpoint Rules for the Active Workspace
├─ Main Split Layout
│  ├─ Left Pane
│  │  ├─ Segmented Control: Profiles / Rules
│  │  ├─ Preset Profiles
│  │  ├─ Custom Profiles
│  │  └─ Targeted Rules
│  └─ Right Pane
│     ├─ Profile Editor
│     │  ├─ Basic Fields
│     │  ├─ Enable After Save
│     │  └─ Latency / Bandwidth / Packet Loss
│     └─ Rule Scope Editor
│        ├─ URL / Host Pattern
│        ├─ Methods / Stage / Priority
│        └─ Profile / Enabled
```

### 交互要点

- 预设配置必须支持一键启用
- 自定义配置必须支持“保存”和“保存并启用”两条路径
- 运行状态栏始终可见，避免用户误以为编辑即生效
- 全局启用必须提供一键关闭；临时启用需显示剩余时长
- 运行状态栏分别显示全局预设状态和当前工作区生效的 Agent 接口弱网规则。接口规则列表显示方法、URL、网络参数和剩余时间，并提供单条停止和停止本工作区全部 Agent 接口规则的入口。
- Rules 模式必须清楚展示作用范围，避免误伤所有请求
- 从 Session 创建规则时，应自动带入 host / path / method，减少复制粘贴
- Session Automation tab 应展示 Throttling trace，让用户确认 profile / rule 是否命中

## 9.6 Sessions Export

### 页面定位

会话导出是 Sessions Page 的高频辅助动作，不应拆成独立页面。

### 结构建议

```text
Sessions Header
└─ Export Button

Export Dialog
├─ Scope Cards (Selected / Filtered / All)
├─ Format Cards (Snapshot / HAR / cURL)
├─ Summary Alert
└─ Feedback / Error
```

### 交互要点

- 范围选择优先使用卡片式单选，让用户一眼看到“导出多少条”
- `cURL` 属于复制动作，应在按钮文案上明确区别于文件导出
- 如果当前没有选中会话，应禁用“Selected Session”并说明原因
- 导出过程中只阻塞当前对话框，不阻塞 Sessions 主工作台
- HAR 导出在准备和分块写入时支持取消，关闭对话框执行同样的中止逻辑。提交最终文件时主按钮显示“正在保存…”，禁用取消和重复提交。

## 9.7 Certificates Page

### 页面定位

Certificates Page 是 HTTPS 解密前的准备中心，承担“状态确认 + 安装引导 + 风险告知”三项职责。

### 页面结构树

```text
Certificates Page
├─ Capture Target Selector（一级选择区：你要抓哪里的流量？）
│  ├─ 本机抓包卡片（ComputerRounded 图标 + 一句说明 + 证书状态 Chip + 选中勾）
│  └─ 手机抓包卡片（PhoneIphoneRounded 图标 + 一句说明 + 选中勾）
├─ 本机抓包面板（默认）
│  ├─ Step 1 Certificate Status Card
│  │  ├─ 进度概览三格（生成证书 / 信任证书 / 就绪）
│  │  ├─ 平台 / 指纹（可复制） / 证书路径（可复制）
│  │  └─ Generate / Install / Refresh / Remove Actions
│  ├─ RemoveFeedbackAlert
│  ├─ MobileCaptureCallout（证书已信任后出现，点击切到手机抓包）
│  ├─ Step 2 Install & Trust Guide
│  │  ├─ Windows Steps
│  │  ├─ macOS Steps
│  │  └─ Linux Steps（其他平台可展开）
│  ├─ DiagnosticsCard（按需运行）
│  └─ Risk / FAQ Section
└─ 手机抓包面板（`?tab=mobile`）
   ├─ Step 1 连接代理（Wi-Fi 代理地址突出展示 + 复制；本机 IP / 端口）
   ├─ Step 2 安装根证书（二维码 + 证书下载地址复制）
   ├─ Step 3 按设备完成配置（单一平台 Tabs）
   │  ├─ iOS / Android / HarmonyOS Quick Actions（嵌入式，不嵌套卡片）
   │  └─ 当前平台手动配置步骤
   └─ Step 4 验证抓包链路（Mobile Traffic Check）
```

### 交互要点

- 手机抓包使用四步主线：连接代理 → 安装根证书 → 按设备完成配置 → 验证抓包链路；桌面端两列按 1/2、3/4 排列，窄屏按编号纵向堆叠。
- 本机抓包使用两步主线：Step 1 证书状态与操作 → Step 2 安装与信任指南；诊断作为按需辅助区放在指南之后，风险说明收尾。
- 本机状态卡用三格进度概览替代纵向表单：下一步操作（生成 / 安装证书）为主按钮，重新生成为次按钮，证书被信任时禁用重新生成；指纹与证书路径提供复制操作。
- 三个平台的快捷操作与手动步骤合并为单一平台工作区，只展示当前选中的平台，避免三张同权重卡片纵向堆叠。
- 手机抓包是一级场景：证书页顶部固定展示两个大号选择卡片，直接选择「本机抓包」或「手机抓包」，不复用低对比度的小号文字标签页。
- 卡片整卡可点，包含图标、标题与一句说明（本机：浏览器与桌面应用；手机：真机与模拟器 · 扫码 / USB）；选中态同时使用 `primary.main` 描边、浅色底与勾选图标，悬停与键盘焦点可见，不以颜色作为唯一区分。
- 本机卡片显示证书状态 Chip：检查中 / 已就绪 / 待信任 / 未生成。
- 选中结果写入 URL：手机抓包为 `?tab=mobile`，本机抓包为默认（省略 `tab`）。刷新、前进后退以及外部深链（设置向导、菜单的 `?tab=mobile&panel=ios|android|harmony`）都能恢复对应面板；用户切换选择时清除 `panel`，并用 `replace` 更新历史记录。
- 本机证书已信任后，本机面板在状态卡下方显示「还要抓手机或模拟器的流量？」提示与「配置手机抓包」按钮，点击切到手机抓包；未完成本机配置时不显示，避免抢主流程。

### 内容结构

- 抓包对象选择（本机抓包 / 手机抓包），默认选中本机抓包
- 当前证书状态
- 生成 / 安装 / 刷新操作
- 安装指引
- 平台差异说明
- 手机端抓包配置（网络信息、二维码、iOS/Android/HarmonyOS 指引）；其中设备/模拟器扫描（iOS Simulator / adb / hdc）为**静默自动探测**：进入面板即自动查询；若未安装对应工具链或当前无该平台抓包需求（如纯网页抓包），探测失败时**静默降级**（仅显示中性「点击刷新」提示，不弹红色错误）；只有用户主动点击「刷新」后仍失败，才在面板内显示错误
- 全局 Tools 菜单的「通过 ADB 设置代理 / 清除代理」快捷操作：单设备时直接执行；多台设备连接时弹出设备选择对话框（`AndroidAdbDevicePickerDialog`），选定设备后直接执行，不再跳转证书页
- 常见问题
- 风险提示

## 9.8 Settings Page

### 页面定位

Settings Page 负责应用级默认配置与代理预设管理，不再提供独立 Workspaces Page。

当前已实现范围：

- 语言偏好：`Follow System / 简体中文 / English`
- 外观偏好：`Follow System / Light / Dark`
- 代理预设：列表选择、创建、编辑、应用
- 上游代理：协议/地址/端口/认证/绕行列表配置与连通性测试
- SSL 代理：逐域名的 include / exclude 解密策略，每个列表带总开关、每条规则带独立开关，含「恢复推荐列表」与证书绑定说明
- Agent Access：MCP sidecar 状态、读取权限、控制权限、Body 上限、Codex / Claude Code / Cursor / Google Antigravity / DeepSeek Harness 配置片段、Skill 安装与审计日志
- 语言与外观偏好均为应用级持久化设置

### 页面结构树

```text
Settings Page
├─ Page Header
├─ Settings Navigation
│  ├─ General
│  ├─ Proxy
│  ├─ Certificates
│  ├─ Session Storage
│  ├─ Agent Access
│  ├─ Appearance
│  ├─ Shortcuts
│  └─ Advanced
└─ Settings Content Pane
   ├─ Section Header
   ├─ Setting Rows
   ├─ Agent Client Cards
   ├─ Inline Validation
   └─ Save / Reset Actions
```

### 分组建议

- General
- Proxy
- Certificates
- Session Storage
- Appearance
- Shortcuts
- Advanced
- Agent Access

当前实现说明：

- 当前桌面端已落地 `Proxy Presets`、`Upstream Proxy`、`SSL Proxying`、`Agent Access`、`AI Model`、`Software Updates`、`About`、`Language & Region` 与 `Appearance` 等设置区块（单一滚动页面，已启用左侧二级目录与设置搜索；字体等外观偏好并入 `Appearance` 区块）
- Agent Access 按三步主线组织：Step 1 启用接入与当前权限摘要、Step 2 连接 Agent 客户端、Step 3 权限设置；状态卡顶部只展示启用状态、单行服务状态与版本 chip，sidecar / 无界面抓包 CLI / 数据目录 / 配置 / 审计路径全部收进默认折叠的“诊断信息”。无界面抓包 CLI 路径附带终端 `--help` 与独立 `--data-dir` 提示；同目录缺失时显示不可用且不提供复制。关闭状态只保留一条短 warning，不再用大块 info Alert 解释正常状态。
- 首屏的当前权限摘要使用三张卡片分别展示可读取、可控制和临时授权，并在标题旁显示当前预设 chip；无控制权限且无控制类临时授权时隐藏“立即收回控制”入口。客户端连接排在权限之前，并使用纵向紧凑列表而非三列大卡片。存在处于 `需更新` 状态的客户端时，客户端卡片头部提供“一键更新 (N)”主按钮；存在已配置或已安装 Skill 的客户端时提供“一键断开 (N)”危险次级按钮。两者都经一次批量确认，保留原权限；一键更新先备份已有配置、不覆盖自定义 Skill；一键断开移除 aiproxy 配置并删除受管 Skill、先备份配置且保留自定义 Skill；完成后逐项展示结果。每行只保留一个主操作（连接 / 更新连接 / 重新连接），次级操作收进更多菜单：仅写配置、仅安装 Skill、手动配置、断开连接。配置片段、Skill 路径与版本仅在手动配置展开后出现。Cursor 目标固定展示为 `~/.cursor/mcp.json`；Google Antigravity 展示 `~/.gemini/config/mcp_config.json`；DeepSeek Harness 展示 `$DSH_HOME/cordis.patch.yml`（默认 `~/.dsh/cordis.patch.yml`）并标明追加 AIProxy 管理的 insert 段。
- 连接主操作始终先打开权限预设对话框，始终提供三项：只读分析（默认值）、完全控制、自定义；新配置默认选中“只读分析”。首次选择“自定义”复制只读分析；重新连接选择“自定义”保留当前保存的权限与请求授权策略。对话框展示目标路径、备份说明、将授予的权限摘要与数据流向提示。预设只填写完整权限草稿，保存后才生效；只有与预设精确匹配时才显示预设名，否则显示“自定义”。确认后先保存权限，再写配置与 Skill。连接后若 Body 仍关闭，客户端列表顶部常驻 warning，明确“Agent 无法分析响应体”。
- 连接主流程同时完成写 MCP 配置与安装 Skill，并明确处理部分成功：配置已写入但 Skill 失败 / 被跳过时必须提示“配置已生效、Skill 未完成”，不能吞掉结果。覆盖已有配置仍必须显示目标路径、二次确认并先备份。连接成功文案只声明“配置已写入，重启或重新加载客户端后生效”，不得声称已连接。
- 状态词统一为 `已配置` / `需更新` / `未配置`，检测依据是 aiproxy 条目与受管 Skill 是否就绪，而不是客户端配置文件是否存在。Codex、Claude Code、Cursor、Google Antigravity、DeepSeek Harness 均使用用户级全局配置，使用同一套连接状态检测。DeepSeek Harness 的 MCP 配置是由注释标记包围的 YAML `insert` 段，检测、更新和断开都只操作该受管段，不破坏其他 patch；未带标记的同名 aiproxy 条目视为冲突并拒绝覆盖。桌面端启动时自动升级带管理标记的 Skill，正常应用升级不应要求用户先打开设置；自定义 Skill、缺失文件和高于内置版本的安装不自动改写。
- 「验证连接」按检查项展示结果：每项有 ok / warning / error 三态、图标与 detail；成功项保持低噪音，失败项内联展开原因，不使用全局 toast。
- 客户端列表顶部固定展示数据流向提示：AIProxy 不上传抓包，但 Agent 读取后内容会发送给模型服务商；读取默认保守，控制权限默认关闭。断开连接必须二次确认，说明配置路径、受管 Skill 路径与备份行为。
- 「诊断信息」必须保留一条低噪音说明：Agent 可调用 `diagnose_ai_proxy_issue` 定位 AIProxy 自身故障；桌面端必须运行，日志仅来自白名单滚动文件与元数据审计，默认只返回 WARN/ERROR 且限行、限字节、脱敏。该说明不得暗示支持任意日志访问或完整日志导出。
- 权限信息必须渐进披露：首屏只展示“当前生效能力摘要”和“查看权限分组”；完整权限矩阵默认折叠。摘要只读取已保存权限，存在草稿时必须明确标注“未保存更改尚未生效”；接入开关关闭时不得列出可读取或可控制能力，必须直接说明 Agent 当前不能读取或控制流量。未脱敏 Body、脱敏策略与查询上限嵌套在默认折叠的“高级权限”中；高风险权限（`readRawBodies`）使用 warning 色选择器与风险说明，`readBodies` 关闭时 raw 只能为禁止。
- 设置页的权限预设使用下拉框，不使用一排互斥按钮：始终提供只读分析（默认值）、完全控制、自定义三个选项，避免长文案挤压和选中态不清。预设行采用标准双栏设置布局，说明在左、下拉框在右，窄屏纵向堆叠；禁止把下拉框嵌入说明文字行内。首次选择“自定义”复制只读分析；手动修改权限后自动显示“自定义”；三个选项始终可选，不得以灰色禁用项呈现；选择其他预设后可再选“自定义”恢复本次编辑中最近一次自定义的权限开关与请求授权策略。预设只填写本地草稿，必须点击保存才生效。
- 可请求临时授权的能力统一使用 `禁止 / 请求时询问 / 始终允许` 三态选择器。例外是 `readSessions`：它没有独立 grant 消费链路，只提供 `禁止 / 始终允许`，不得展示无法执行的 `请求时询问`。`请求时询问` 表示静态权限关闭时可在具体动作上请求限时授权；`始终允许` 才能静默执行。不得同时暴露“永久开关”和“可请求开关”两套独立矩阵，也不得出现“关闭但仍可弹卡”的矛盾状态。高风险能力默认 `禁止`；从 `禁止` 改为 `请求时询问` 或 `始终允许` 都必须经过高风险二次确认。
- 展开权限矩阵后按读取数据、控制桌面、危险操作、修改请求、Agent 自动化分组；每组标题展示风险标签和“已启用/可用总数”。“完全控制”预设只选择本版可用能力，确认后仅写入草稿；需要快速授权大量能力时，在展开后的权限矩阵内提供“批量授权…”入口，确认框展示完整能力清单，保存时两种入口都必须经过高风险二次确认。`manageUserAutomation` 使用 error 色；`manageProxiedVerification` 使用 warning 色并说明会通过本地代理发出真实请求。
- 预留能力 `exportSnapshots`、`manageScripts`、`manageCrossHostMappings`、`manageGlobalAutomation` 不渲染开关，也不进入设置搜索。不要用不可操作的开关或“最接近模式”暗示这些能力已生效。
- 自动化边界按依赖展示：Map Local 批准根目录（最多 10 个、失效路径 warning、系统文件夹选择器、移除操作）只在 `manageAutomation` 开启时出现；代理验证精确 origin 白名单只在 `manageProxiedVerification` 开启时出现。代理验证未同时开启 `manageAutomation` 时必须显示依赖 warning。白名单不允许通配 host。
- 自动化分区说明明确计划支持 Rewrite / Map Local，以及验证、删除和生命周期边界。控制桌面分区单独显示 `manageThrottling`，说明它影响真实代理流量，提供弱网预设切换和临时接口模拟，默认禁止并遵循高风险授权确认。
- 撤权回执显示所有工作区仍生效的 Agent 接口弱网规则数，有存量时提供独立的停止全部入口。撤权只收回权限，规则由用户单独停止或到期失效。
- `始终允许` 的控制执行后不弹应用内确认框；`请求时询问` 必须先显示全局审批对话框。审批卡展示客户端、能力、动作摘要、范围、原因、动作指纹、批准选项和资源生命周期提示；重放范围必须包含实际 host、path 与最终方法，不能只显示 sessionId。可重复动作提供“允许一次 / 允许 15 分钟”，非幂等与高风险动作只提供“允许一次”，并明确“结果未知时先检查上游状态，不能直接重复提交”。
- 待审批入口必须全局可达：`AppShell` 挂载审批宿主，并通过系统通知提醒；Settings 的授权列表只负责管理与撤销，不是唯一入口。用户批准后原工具调用继续执行，不要求 Agent 回聊天重述“用户已批准”。拒绝、超时、撤销和 `unknown` 都要有明确状态。
- 限时授权只约束后续调用，不能自动回滚副作用。撤销确认必须说明已经发出的请求、已启动的抓包、已接管的系统代理、已信任的证书、已创建的 Agent 规则与自动化资源不会因此消失。15 分钟授权与自动化资源 TTL 是两件事，持久资源不会随授权到期自动删除。
- 已授权控制执行后，前端必须通过 `agent-control-action` 事件刷新代理、工作区、证书和 Session 查询，并显示包含动作摘要的成功/失败通知；只读 `getStatus` 不产生 toast。自动拉起时前端尚未挂载事件监听器，因此必须读取最近动作回放并按 `eventId` 去重，不能丢失首个动作提示。
- 顶部开关和权限选择器都写入草稿。出现任何差异时，状态头显示 `未保存`、待保存项数量与高风险项数量，并同时提供审阅更改、`保存更改` / `放弃`。保存栏在权限区吸底；审阅对话框逐项展示 `已保存值 → 草稿值`。把高风险能力从禁止改为询问或始终允许前必须二次确认并列出权限名称；存在未保存更改时离开设置路由必须提示放弃确认。
- 设置搜索命中权限或高级设置时必须自动展开对应权限矩阵/高级区并滚动到目标项；不得要求用户搜索后再手动寻找折叠入口。
- 审计表新增“动作”列展示 `actionSummary`；`agentControl=true` 的写控制动作追加 warning 色“控制”Chip，用于区分读取与 Agent 控制；不展示凭据、请求参数或 Body。
- 所有绝对路径必须单行省略，通过 Tooltip 展示完整值，并提供复制按钮；禁止使用 `word-break: break-all` 在多行中间截断路径。

- `ProxyPresetsSection`：代理预设管理，`SectionCard` 内含预设列表（`List` + `ListItemButton`，活跃预设有 `CheckCircleRoundedIcon` 标记，hover 阴影提升）、操作栏（New Preset / Apply / Save 按钮）、展开式编辑表单（name, port, SSL Switch）。数据由 `useWorkspaces` 等 hooks 驱动，底层继续复用 workspace 命名接口
- `UpstreamProxySection`：上游（链式）代理配置，独立 `SectionCard`，沿用 `compactFieldSx` / `compactAlertSx` 紧凑样式。结构为启用开关 + `Test Connection` / `Save` 操作栏、协议 `Select` 与地址/端口字段、可选凭据字段（密码框在用户名为空时禁用）、换行分隔的绕行列表 `TextField`。交互约束：
  - 任何字段变更都会清空上一次的探测结果，避免旧结论与新配置并存造成误判
  - 探测结果以 `Alert` 呈现（成功为 success + 耗时，失败为 error + 具体原因）
  - 启用时常驻一条 info `Alert` 说明「代理不可用时请求直接失败、不回退直连」
  - 填写密码时追加 warning `Alert` 说明凭据以明文存储于本地数据库
  - 切换协议时仅在当前端口仍是某个协议的默认值时才改写端口，手填端口不被静默覆盖
- `SslProxyingSection`：逐域名 SSL 解密策略配置，独立 `SectionCard`。include / exclude 各为一块列表（每条 pattern + 独立开关 + 删除 + 新增输入框），**总开关（`includeEnabled` / `excludeEnabled`）内联在各自列表标题行右侧**，与所控制的列表紧贴呈现；另有恢复推荐排除表按钮、pinning 风险提示与 SSL 关闭状态提示。`exclude` 优先于 `include`；`includeEnabled` 关闭表示解密全部未排除域名。顶部必须显示当前草稿的有效模式摘要（Include 白名单 / 除排除外全部 / 排除关闭后全部），避免两个总开关的组合语义只能靠阅读说明推断。**总开关关闭时，该列表整体处于不生效状态**：条目开关置灰禁用、列表整体降低不透明度，并在列表上方显示 `sslProxying.listInactiveHint` 说明「条目保留但不生效」，避免出现「总开关关闭、条目开关却仍是开启态」的误导。**恢复推荐列表采用合并语义**：补充缺失的推荐项、重新启用已存在的推荐项，但保留用户自定义项及其启用状态，禁止整表覆盖。

## 9.9 Compare Page — `已实现发布硬化版`

Compare Page 是面向 AI 的高密度分析页面，不使用营销式介绍区。首屏直接展示两个 Session 选择器、Diff 工作台和 AI Summary 面板。

- 顶部操作只保留 `Preview AI Payload` 与 `Generate Summary`，AI 调用必须由用户手动触发。
- Diff Workbench 按 section 展示 added / removed / changed / unchanged 计数，并只展开有变化的条目。
- Body section 默认展示元数据摘要；使用 `Compute body diff` 按需计算详细 diff，避免页面初始渲染时解析大 body。
- 当 body diff 被 entry 上限或 size guard 截断 / 跳过时，必须显示 warning 和可读原因；当前已装载的变化可用 `Show all changes` 展开。
- 非文本 / binary body 必须明确显示不可文本 diff 状态，不显示成未捕获 body。
- AI Summary 面板在未配置模型时显示 `Configure AI Model` 入口，配置完成后显示模型名和生成结果。
- AI 返回的总结内容使用 Markdown 渲染（标题、粗体、表格、列表、代码块等），不再以纯文本预格式化形式展示。
- “包含 Body 上下文”使用 Switch；默认发送的是脱敏 payload，不提供默认完整原文发送入口。
- 窄屏下 AI Summary 移到 Diff 下方，避免右侧窄栏挤压代码文本。

## 9.10 Insights Page — `已实现首版`

Insights Page 是流量统计分析面板，基于已捕获会话的聚合数据提供概览指标、Host 维度分析、分布图和慢请求排名。

### 页面定位

- 面向开发者的流量概览页面，回答"整体流量健康吗？哪些 Host 最慢？有多少错误？"
- 数据完全来自本地 SQLite 聚合查询，不依赖外部服务

### 页面结构

```text
Insights Page
├─ Page Header (title)
├─ Overview Cards Row
│  ├─ Total Requests Card
│  ├─ Avg Duration Card
│  ├─ Error Rate Card
│  └─ Total Size Card
├─ Host Breakdown Table (sortable columns)
│  ├─ Host
│  ├─ Requests
│  ├─ Avg Duration / P95 Duration
│  ├─ Total Size
│  └─ Error Count
├─ Bottom Split
│  ├─ Distribution Section
│  │  ├─ Status Code Distribution (chips/bars)
│  │  └─ Method Distribution (chips/bars)
│  └─ Slow Requests List (ranked, clickable to navigate to session)
```

### 设计要求

- 概览卡片使用 MUI `Card`，数值使用 `Typography h4`，标签使用 `caption`
- Host 表格使用 MUI `Table`，支持点击表头排序；无过滤时 flex 撑满剩余空间并在表格内滚动（表头 sticky），有过滤时自然高度让位给慢请求列表
- 分布图使用 Chip 或小型水平条形展示，不引入重量级图表库
- 慢请求列表使用虚拟列表布局，显示方法徽章、URL 和耗时；仅在应用了过滤（关键词 / 聚焦 Host / 排除 Host）时渲染，全局视角下隐藏，避免单条偶发请求干扰概览
- 空状态：未捕获会话时显示提示引导用户返回 Sessions 开始抓包

## 10. 组件规范

## 10.1 原子组件

- `Button`
- `IconButton`
- `TextField`
- `SearchField`
- `Select`
- `Switch`
- `Checkbox`
- `Radio`
- `Tabs`
- `Chip`
- `Tooltip`
- `Badge`
- `Dialog`
- `Snackbar`
- `Menu`
- `Divider`
- `Progress`
- `StatusDot`

## 10.2 复合组件

- `ProxyStatusCard`
- `SessionFilterBar`
- `SessionTable`
- `SessionInspector`
- `SessionContextMenu`
- `SessionFolderContextMenu`
- `SessionExportDialog`
- `SaveResponseFilesDialog`
- `HeaderEditor`
- `KeyValueEditor`
- `BodyEditor`
- `TimingPanel`
- `WaterfallChart` — 时序细条堆叠图（10px 高、无图例），展示请求 timing 各阶段（连接等待 / dns / connect / tls / request_send / waiting / response_read）耗时占比；总耗时放在「时序」分组标题的数值列，未采集阶段与 0 ms 阶段都不绘制色块（0 ms 若绘制会因 2px 最小宽度被误读成占了时间），根据 `timingSource` 调整展示粒度。阶段配色为低饱和主题色（明暗主题各一套），阶段与下方字段行通过行首色点一一对应；悬停字段行时高亮对应阶段、其余阶段降透明度，Tooltip 显示「阶段 · 耗时 · 占比」，阶段文案复用 `inspector.request.overview.fields.*`
- 时序阶段取值遵循「有多少说多少」：连接类阶段（DNS / Connect / TLS Handshake）**新建连接**给实测毫秒，**复用连接**（`connectionReused: true`）统一显示「复用连接」，**未观测到出网**或缺字段时显示 `N/A`，不使用 `Unavailable`；只有真正被采集过的阶段（当前仅 HAR 导入的 `requestSendMs`）才渲染对应字段行，缺数据的行直接不出现，而不是占一行 `Unavailable`
- 「连接等待」（`connectionWaitMs`）与其它阶段一样只在有值时出现：它是请求在连接池里排队等连接就绪的时间，并发冷连接时会明显到数百毫秒，必须单独成行/成段，否则各阶段加起来会小于总时长，用户无法解释差在哪
- `CookiePanel`
- `RawPanel`
- `RuleList`
- `RuleEditor`
- `CertificateWizard`
- `MobileSetupCard`
- `ThrottlePresetPanel`
- `ProxyPresetSwitcher` — 内嵌于 AppShell 状态栏，点击打开代理预设切换对话框（列表选择）
- `VariableEditorTable` — 环境变量编辑表格，4 列：启用开关（Switch）、Key（OutlinedInput）、Value（OutlinedInput）、删除（IconButton）。禁用行以 `opacity: 0.5` 降显。底部有"添加变量"按钮
- `EnvironmentManagerDialog` — 环境管理弹窗，Tabs 切换"环境变量"和"全局变量"。环境变量标签页左侧为环境列表（增删改），右侧为 VariableEditorTable。全局变量标签页直接使用 VariableEditorTable。变量修改后 debounced 自动保存（500ms）

## 10.3 业务组件

- `CaptureWorkbench`
- `ComposeWorkbench`
- `BreakpointWorkbench`
- `RewriteWorkbench`
- `MapWorkbench`
- `DnsMappingsPanel`
- `CertificateCenter`

## 11. 交互规范

## 11.1 按钮优先级

- 主按钮：单页唯一主任务
- 次按钮：辅助任务
- 文本按钮：低风险轻操作
- 危险按钮：删除、清空、覆盖

## 11.2 表格交互

- 单击：选中会话
- 双击：展开或进入专注视图
- 右键：上下文菜单，会话叶子节点、host 节点与路径目录节点各有一套，同一时刻只允许一个打开
- 支持列排序
- 支持键盘上下移动

## 11.3 编辑器交互

- Header / Query / Cookie 统一使用键值对编辑器
- Body 支持纯文本、JSON、美化视图切换
- 对 JSON 错误提供即时提示
- 规则 / 集合 / 弱网 / 设置等可编辑页面必须挂载统一的脏检查守卫；切 tab、切选中项、跳路由、关窗口前要先确认是否丢弃未保存修改
- 列表行启用开关若代表已保存规则，应即时生效并直接反馈保存失败；编辑器顶部开关若代表 draft，则仍按保存流程提交

## 11.4 反馈机制

- 成功：`Snackbar`
- 错误：`Snackbar + 详细错误入口`
- 长任务：状态栏 + 进度提示
- 危险操作：`Dialog Confirm` — 统一使用 `components/shared/ConfirmDialog.tsx`(受控 props;确认键 `color="error" variant="contained"`;`isConfirming` 接 mutation pending)。所有删除规则/断点/限速规则/集合/请求条目与 Clear All Sessions 入口(菜单 + Sessions 页按钮)必须先经确认;清空成功后给 `Snackbar` 反馈。
- 「不再确认」opt-out 例外：仅允许用于可再生数据的清空操作。当前唯一入口是 Clear All Sessions(会话可重新捕获)：确认框内提供 checkbox「不再确认清空会话」，勾选并确认后持久化到 `aiproxy.app-preferences` 的 `skipClearSessionsConfirm`(默认 false)，对菜单与 Sessions 页两个入口同时生效；Settings 页「危险操作确认」区提供可见开关恢复确认。不可恢复的删除(集合子树、规则、环境组等)一律禁止提供该选项——能被永久关闭的防线不是防线。
- 证书移除入口：证书页 toolbar 的「移除证书」按钮走 `ConfirmDialog`(不可逆操作,禁止提供「不再确认」)。移除结果按 store 报告分级反馈：全部成功给 success Alert;存在提权失败的 store 给 warning Alert 并逐条展示该平台的手动撤销命令;命令失败给 error Alert。
- 断点超时反馈：断点面板必须显示剩余等待时间，并在接近超时前以 warning 语义提示；超时释放后给 warning toast，避免用户以为请求仍在挂起。

## 12. 状态设计

## 12.1 空状态

适用场景：

- 尚未启动代理
- 暂无会话
- 当前筛选无结果
- 未创建规则

原则：

- 说明当前状态
- 提供下一步动作
- 避免仅展示空白

## 12.2 加载状态

- 表格区域使用 skeleton 或行级占位
- 详情区使用局部加载
- 禁止全屏阻塞式加载，除首次启动外

## 12.3 错误状态

- 明确说明错误原因
- 显示可执行操作：重试、查看帮助、打开证书页、修改端口

## 13. 快捷键建议

- `Ctrl/Cmd + K`：全局搜索
- `Ctrl/Cmd + R`：Repeat 当前请求
- `Ctrl/Cmd + Enter`：发送 Compose 请求
- `Ctrl/Cmd + E`：导出
- `Ctrl/Cmd + L`：清空会话列表
- `Ctrl/Cmd + ,`：打开设置
- `Space`：快速预览当前会话详情

## 14. 可访问性规范

- 文本对比度满足可读性要求
- 所有图标按钮必须提供 Tooltip 与可访问名称
- 焦点态必须明确可见
- 支持键盘完整操作主流程
- 状态颜色不能作为唯一信息表达方式

## 15. 响应式策略

虽然是桌面优先，但仍需支持窗口缩放：

- `>= 1440`：三栏最佳体验
- `1024 - 1439`：双栏布局
- `< 1024`：详情区切换为抽屉或标签式展示

## 16. 图标与插画规范

- 图标建议使用 Material Symbols 或一致风格线性图标
- 状态图标应语义明确
- 空状态插画轻量即可，不应喧宾夺主

## 17. 内容文案规范

- 优先使用工程语义明确的词汇
- 避免营销化语言
- 错误提示要求包含原因与建议动作
- 同一概念命名在全应用保持一致

示例：

- 用 `Start Proxy`，不要用 `Launch Magic`
- 用 `Certificate Not Trusted`，不要用 `Security Issue`

## 18. 暗色模式规范

- 默认跟随系统
- 深色模式下优先保证表格、代码区、状态色可读
- 亮色与暗色主题应共享同一套间距与组件结构
- 暗色主题下壳层、面板与浮层应去除不必要的亮色背景图和强反光效果
- 主题切换后状态色、语法高亮与 hover/selected 态仍应保持层级区分

## 19. 实现建议

- 在 `packages/ui-tokens/` 管理颜色、字号、圆角、阴影令牌
- 统一封装 `components/ui`，不要直接在业务层散用 MUI 原生样式
- 会话表格采用虚拟滚动，保证大数据量流畅性
- 详情区编辑器支持只读/可编辑两种模式复用

## 20. 验收标准

- 主工作台支持高密度会话浏览且不混乱
- 亮/暗色主题下状态色与文本均清晰可读
- 核心操作均能在 3 步内完成
- 页面之间的布局、间距、标题和按钮层级一致
- 基础组件可复用，不出现业务页面各自造样式的情况

## 21. 首启引导(Setup Wizard / Setup Checklist)

### 21.1 交互规则

- 首启向导为**模态 Dialog**,首次满足门控条件时自动弹出;`captureReady` 达成前保持可走通,用户可随时跳过。
- 向导永远**可跳过、可后补**;不阻断使用,跳过后由常驻清单承接未完成项。
- 常驻清单卡(`SetupChecklistCard`)挂在 Sessions 页顶部,`!captureReady` 时显示,`captureReady` 达成即消失;回退时自动重现,不重弹模态。
- 向导顶部用 `LinearProgress` + "Step N/8" 表达进度,避免 8 步全列 Stepper 造成拥挤。
- 常驻清单卡的主按钮随 `nextAction` 动态化:卡在"启动代理"步骤时为"启动代理"(而非固定"打开证书"),调用 `useStartProxy`;该步启动失败且为端口占用时,清单内 inline 显示端口占用 Alert 并提供"更改端口"(复用 AppShell 端口对话框,经 `proxy-start.store` 桥接)。其余步骤仍为"打开证书"。
- **首启不自动接管系统代理**:启动 auto-start 仅拉起代理监听;系统代理只在 workspace 持久化字段 `systemProxyEnabled` 为 true(用户此前显式开启过)时恢复。新用户在信任证书之前系统流量不被劫持,由向导 routing 步引导主动开启。

### 21.2 跳过 / 完成 / 回退语义

- **跳过**:只写 `setupWizardDismissedAt`,不写 `completed`;模态不再自动弹出。
- **完成**:`captureReady` 为真时写 `setupWizardCompleted`。
- **回退**:`captureReady` 退回 false(证书被删/代理停)**不**重弹模态,仅常驻清单重现并指引补齐。
- **手动代理**:带 port+workspace 上下文持久化;端口或 workspace 变化即失效,清单提示重新确认。

### 21.3 错误闭环层级

- 引导链路内(向导 / 清单 / 证书页安装区)以**页面级 `CertificateErrorGuidance`** 为权威可操作 UI。
- 命令层 `reportCommandFailure` **仅记日志**,不承载用户提示。
- 全局 snackbar 仅用于引导链路之外的动作;同一动作不在两处重复表达。
- 应用启动自动拉起代理(auto-start)属引导链路之外:端口占用时直接弹端口修改对话框,其他启动错误走全局 snackbar;端口占用事实由 `useStartProxy` 统一写入 `proxy-start.store`,清单卡据此 inline 表达,二者不重复(模态对话框在前,关闭后清单卡承接持续提醒)。
- 端口占用对话框标题切为「解决端口冲突」,用 `Divider` 分两路径:① 结束占用进程(展示 `进程名 · PID` + 危险色「结束并重启」按钮,经 MUI 二次确认;后端 kill 前重新核对 PID 仍属该端口防 TOCTOU,不匹配返回 `PROCESS_CHANGED` 并重查);② 在其他端口启动(端口输入)。查不到占用者(Linux 缺 `lsof` 等)或非占用场景(主动改端口)时回到单一路径的端口输入。占用场景不再用红框/重复错误文案,`portDialogError` 仅用于换端口的校验失败。

### 21.4 状态栏证书 chip 语义

- chip 文案随 `nextAction` 表达 `captureReady` 进度:未安装 / 未信任 / 已信任·待启动代理 / 已信任·待开路由 / HTTPS 就绪。
- chip 始终可点跳转证书页;`!captureReady` 时作为主动提醒入口(隐蔽入口→主动提醒)。
