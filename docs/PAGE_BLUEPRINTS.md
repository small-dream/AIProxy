# AIProxy Page Blueprints

## 1. 文档信息

- 产品代号：`AIProxy`
- 文档类型：页面蓝图与实现映射
- 当前阶段：`P0 功能闭环 / 商业化前产品化`
- 文档状态：`Living Spec v1.1`
- 关联文档：
  - `docs/UI_GUIDELINES.md`
  - `docs/ARCHITECTURE.md`
  - `docs/API_SPEC.md`

## 2. 文档目的

本文件用于把“页面布局规范”进一步落成可执行蓝图，覆盖：

- 低保真线框结构
- React 组件树
- 页面状态模型
- 页面事件与数据流

目标是让产品、设计、前端、Rust/Tauri 接口层对同一页面结构有一致理解。

## 3. 全局约定

### 3.1 命名约定

- 页面容器：`*Page`
- 页面工作台：`*Workbench`
- 列表区：`*ListPane`
- 详情区：`*InspectorPane`
- 工具条：`*Toolbar`
- 状态卡：`*StatusCard`

### 3.2 页面状态类型

每个核心页面默认有以下状态分层：

- `bootstrap state`
- `query state`
- `selection state`
- `editor state`
- `mutation state`
- `ui state`

### 3.3 线框图说明

- `[]` 表示容器或区块
- `()` 表示动作按钮
- `<>` 表示切换器 / tabs / filters
- `...` 表示可滚动内容区域

### 3.4 全局语言与术语

- 中文显示语言下，构造请求与集合编辑器统一显示「请求头 / 请求体 / 查询参数」和「无 / 多部分表单 / URL 编码表单 / 原始内容」，请求体类型悬浮说明保留完整 MIME 类型；会话检视器对应显示请求头、响应头、请求体、查询参数、原始内容和尾部字段。
- 断点、改写、权限与动态摘要采用同一术语；上下文同时涉及请求与响应时使用「消息头 / 消息体」。规则目标插值显示「请求头 / 响应头」和「请求体 / 响应体」，不拼出中英混合短语。
- 对比页面将分组、变化类型、元数据标签、空状态和截断原因作为界面文案本地化；抓包原值、JSON 路径及 AI 载荷字段名保留原样。切换显示语言即时刷新显示内容。
- 帮助页跟随界面语言，并使用相同的入口名、标签和操作名；英文指南说明协议原文与中文标签的对应关系。
- 不发送请求体、未捕获内容、已确认零字节响应是三种独立状态，不合并成同一个空状态。

### 3.5 全局更新入口

- `AppShell` 启动时静默检查更新；发现可用版本后写入 shell 级 `availableUpdate` 状态。
- macOS 将紧凑的蓝色更新主按钮（参考 VS Code）放在窗口控制区左侧，Windows/Linux 放在右上角窗口控制按钮左侧；无更新时不占位，版本号仅在 `UpdateDialog` 中展示。
- 点击入口打开 `UpdateDialog`，复用已有更新说明、下载进度、安装和重启流程；安装中隐藏入口，避免重复触发。下载或安装失败时在对话框内渲染 error Alert（`installError`，含失败原因，随下一次安装尝试或重新打开对话框清除），设置页路径则以 error Snackbar 反馈同一失败，用户可直接重试。
- `UpdateDialog` 用 `pickLocalizedChangelog` 从双语 `body` 中按当前语言提取小节（`## 更新内容` / `## What's new`），经 `MarkdownRenderer` 渲染；缺失时显示「暂无更新说明」。

### 3.5 全局系统代理警告

- `AppShell` 通过 `useSystemProxyWarning()` 订阅后端 `system-proxy-warning` 事件（代理启动/重启成功但系统代理按新端口 reapply 失败时发射）。
- 收到事件后经全局通知队列（`useNotificationStore`）以 warning 级 Snackbar 提示「系统代理可能仍指向旧端口」，代理本身保持运行。

### 3.6 全局录制状态反馈

- 顶部控制的 Start/Stop Proxy 是全局唯一主操作，使用 medium 尺寸（40px）以区别于其他图标按钮；录制中在 Stop 按钮旁渲染 `RecordingDurationIndicator`（`components/layout/RecordingDurationIndicator.tsx`）：红色脉冲圆点 + 等宽字体已录制时长（`formatRecordingDuration`，mm:ss / h:mm:ss），数据来自 `proxyStatus.startedAt`，1s 本地计时，遵循 `prefers-reduced-motion`。
- 这排居中控制（Start/Stop、录制时长、系统代理、会话级操作）只属于 Sessions 工作区（`/`）：`AppShell` 以 `showControls={isSessionsWorkspace}` 传给 `AppShellTopControls`，其它路由不渲染；Start/Stop 仍可从「代理」菜单触发，系统代理开关在底部状态栏常驻。Windows / Linux 菜单栏高度为 `48`，为 40px 主按钮留出上下内边距，避免贴顶裁切。
- 底部状态栏的系统代理项：当 `proxyStatus.running && !systemProxyEnabled` 时图标显示 warning 色，tooltip 说明「仅抓取手动指向代理端口的流量」并引导点击开启——避免 Recording 被误解为整机抓包。

## 4. Sessions Page

### 4.1 页面目标 — `已实现首版`

完成抓包主路径：

- 搜索与浏览会话树
- 查看请求 / 响应详情
- 从会话快速导出、复制、重放
- 针对单个 Host 做临时聚焦 / 忽略
- 从会话直接跳转到 Compose / Rules 工作台

### 4.2 低保真线框

```text
[Sessions Page]
┌──────────────────────────────────────────────────────────────────────────────┐
│ [Search sessions by host, path, or query.............] (Clear) (Export)    │
├──────────────────────────────────────────────────────────────────────────────┤
│ [Session Explorer]      [Drag Handle] [Inspector Workspace]                 │
│ ┌─────────────────────┐  ││  ┌───────────────────────────────────────────┐ │
│ │ ▾ example.com       │      │ GET /online/ → 200                        │ │
│ │   ▸ /index          │      │ Host: example.com  Duration: 23 ms        │ │
│ │   ▸ /api/list?a=1   │      ├───────────────────────────────────────────┤ │
│ │ ▸ assets.example.com│      │ Request: <Overview> <Query> <Headers>     │ │
│ │ ...                 │      │          <Body> <Form> <Raw>              │ │
│ │ ▸ 🔒 Encrypted (2)  │      │ Response: <Overview> <Preview> <Headers> <Text>     │ │
│ │   🔒 graph...:443   │      │           <JSON> <JSON Text> <Raw>      │ │
│ └─────────────────────┘      │                                           │ │
│                               │ [Inspector content / search / repeat]     │ │
│                               └───────────────────────────────────────────┘ │
├──────────────────────────────────────────────────────────────────────────────┤
│ Right click on a session row                                                 │
│ ┌──────────────────────────────┐                                            │
│ │ Copy URL                     │                                            │
│ │ Copy Request / Response      │                                            │
│ │ Save Response...             │                                            │
│ │ Compose / Repeat             │                                            │
│ │ Export Session...            │                                            │
│ │ Clear Others                 │                                            │
│ │ Focus / Ignore Host          │                                            │
│ │ Breakpoints... / Map Rules...│                                            │
│ └──────────────────────────────┘                                            │
└──────────────────────────────────────────────────────────────────────────────┘
```

### 4.3 实际 React 组件树

```text
SessionsPage
├─ Header Toolbar
│  ├─ Search Input
│  ├─ Clear Sessions Button
│  └─ Export Button
├─ Main Split Workspace
│  ├─ SessionExplorerPane
│  │  ├─ SessionFilterChips（生效中的 focus / ignore / throttled 过滤 chips，点 × 移除；无过滤不渲染）
│  │  ├─ MultiSelectBatchBar（多选后出现：Export / Save responses / Delete / Clear）
│  │  ├─ HostRow
│  │  ├─ EncryptedGroupRow（普通域名与 Unfocused 之后，默认折叠）
│  │  ├─ EncryptedTunnelRow（host:port，Lock 图标）
│  │  ├─ SessionTreeNode
│  │  └─ SessionLeafNode
│  ├─ Split Resize Handle
│  ├─ SessionInspectorWorkspace
│     ├─ InspectorSummaryBar
│     ├─ SessionInspectorRequestPane
│     └─ SessionInspectorResponsePane
│        ├─ WaterfallChart（Overview Tab 时序分组内嵌，展示 timing 细条堆叠图）
│        └─ SessionInspectorMediaPreview（图片/音视频预览）
│        └─ SessionInspectorMessagesPane（WebSocket 专用）
│           ├─ Connection Status Indicator
│           ├─ Message List + Detail Split
│           ├─ MessageRow（含 Replay 按钮）
│           └─ Compose Panel（方向/操作码/内容/发送）
│  └─ EncryptedTunnelOverview（选中 Encrypted 时替换整个 Inspector）
│     ├─ Host 摘要条
│     ├─ General / Connections / Timing / Size 可折叠分区
├─ SessionExportDialog
├─ SessionContextMenu
├─ DomainContextMenu
├─ EncryptedTunnelContextMenu
├─ SessionFolderContextMenu
├─ SaveResponseFilesDialog
└─ Snackbar
```

### 4.4 实现文件映射

| 文件 | 职责 |
|------|------|
| `pages/sessions/index.tsx` | SessionsPage 主页面，组合搜索、导出、上下文菜单、详情与跳转动作 |
| `features/sessions/components/SessionExplorerPane.tsx` | Host 树（路径分支节点统一使用 Folder Icon，不再区分展开/折叠态）、请求节点、右键入口 |
| `features/sessions/components/SessionFilterChips.tsx` | 列表上方的单行可移除过滤 chips：每个 focused/ignored host 一枚（点 × 取消），同一类别超过 3 个 host 时聚合为"Focus/Ignored (N)"总 chip（菜单内可逐项移除/全部清除），throttled 过滤一枚总开关；被 ignore 的 host 从数据滤除后右键菜单不可达，此行是唯一取消入口 |
| `features/sessions/components/SessionInspectorWorkspace.tsx` | 请求 / 响应详情工作区，支持搜索与 Repeat 摘要动作 |
| `features/sessions/components/SessionInspectorMediaPreview.tsx` | 响应体多媒体预览（图片/音频/视频），按 MIME 类型动态显示，支持右键复制图片/另存为/复制地址/在浏览器中打开 |
| `features/sessions/components/SessionContextMenu.tsx` | 会话右键菜单，承载复制、导出、重放、Host 操作、规则跳转（含 Map Local 直达） |
| `features/sessions/components/DomainContextMenu.tsx` | Host 节点右键菜单：复制 Host URL、保存该 host 下所有文件、导出 HAR、Focus / Ignore、加入包含列表、停用/启用 SSL 解密 |
| `features/sessions/components/EncryptedTunnelContextMenu.tsx` | Encrypted 子项右键菜单：加入包含列表、复制 Host、忽略/取消忽略 |
| `features/sessions/components/EncryptedTunnelOverview.tsx` | Encrypted 域名详情：未解密原因、连接计数、开始/最近活动/时间跨度/平均连接与双向流量 |
| `features/sessions/components/SessionFolderContextMenu.tsx` | URL 路径目录节点右键菜单，当前承载「保存所有文件」 |
| `features/sessions/components/SaveResponseFilesDialog.tsx` | 保存抓包文件的策略对话框（同名冲突：只保留最后一次 / 全部保留），无冲突时不出现 |
| `features/sessions/session-save-files.helpers.ts` | 可保存会话过滤（排除 WebSocket）与同名冲突检测 |
| `features/sessions/components/SessionExportDialog.tsx` | Selected / Filtered / All 导出范围与格式选择 |
| `features/sessions/encrypted-tunnels.helpers.ts` | Encrypted 聚组、快照合并（防回退）、Include 变更规划与字节/时长展示辅助 |

### 4.5 页面状态模型

```ts
type SessionsPageState = {
  bootstrap: {
    proxyStatusLoading: boolean;
    sessionsLoading: boolean;
    sessionDetailLoading: boolean;
  };
  query: {
    keyword: string;
  };
  selection: {
    selectedSessionId?: string;
    selectedEncryptedTunnelKey?: string; // 与 selectedSessionId 互斥
    contextMenuSessionId?: string;
  };
  tree: {
    expandedKeys: string[]; // host key + host::path branch key + "__encrypted__"
    listOptions: {
      sort: "capture" | "newest" | "duration" | "size";
      pinnedIds: ReadonlySet<string>;
      markedIds: ReadonlySet<string>;
    };
  };
  hostFilters: {
    focusedHost: string | null;
    ignoredHosts: string[];
  };
  persistence: {
    explorerWidth: number; // localStorage: aiproxy.sessions.explorerWidth
    requestCollapsed: boolean; // localStorage: aiproxy.sessions.requestCollapsed
  };
  ui: {
    requestTab: "overview" | "query" | "headers" | "body" | "form" | "raw";
    responseTab: "overview" | "headers" | "text" | "json" | "jsonText" | "raw";
    jsonTreeColumnRatios?: {
      nameRatio: number;
      typeRatio: number;
    };
    requestCollapsed: boolean;
    explorerWidth: number;
    exportDialogOpen: boolean;
    contextMenuAnchor?: { left: number; top: number };
    encryptedContextMenu?: { groupKey: string; anchor: { left: number; top: number } };
    snackbarMessage: string | null;
  };
  // SessionContainerStore 顶层状态（按连接 ID 保存）
  encryptedStore: {
    encryptedTunnelById: Record<string, EncryptedTunnelSummary>;
    encryptedTunnelOwnerById: Record<string, string>; // owner 绑定首次接收的容器
    removedEncryptedTunnelIds: string[]; // 已回收/已清空的连接 ID，阻止迟到快照复活
    encryptedTunnelCutoff: string; // 来自后端 sessions-cleared 的 RFC 3339 cutoff
  };
  // SessionsPage 的派生视图；groups 由 useMemo 计算，不是 store 字段
  encryptedDerived: {
    encryptedGroups: EncryptedTunnelGroup[]; // 当前活动工作区，按 host:port 聚合，受搜索/忽略/限速过滤
  };
  // SessionContainer 内：selectedEncryptedTunnelKey 与 selectedSessionId 互斥
};
```

### 4.6 页面事件流

```text
Sessions polling returns captured sessions
-> SessionsPage filters ignored hosts
-> SessionExplorerPane groups remaining sessions by host and path
-> Encrypted tunnel events/snapshot merge into the active container, then filter to the
   active workspace and group by host:port
-> SessionFilterChips renders one removable chip per focused/ignored host
   and a throttled-only toggle chip (renders nothing when no filter active)
-> user searches / expands host / selects session
-> SessionInspectorWorkspace renders selected summary and tabs
-> selecting an Encrypted host clears the session selection/multi-select and
   renders EncryptedTunnelOverview instead; selecting a session restores the Inspector
-> user drags split handle
-> explorer width updates and persists to localStorage
-> user toggles request panel collapse
-> requestCollapsed persists to localStorage
-> user clicks "Clear Session" (header) or menu "Clear All Sessions"
-> ConfirmDialog requires explicit confirmation (unless skipClearSessionsConfirm preference is on,
   in which case clearing fires immediately; opt-out is only offered in this dialog and can be
   re-enabled in Settings)
-> clear_sessions mutation succeeds -> sessions cache cleared + Snackbar
   (Encrypted tunnels are cleared with sessions in the same operation)
```

桌面全量清空保留命令发出后导入的 HAR、所属标签和详情。数据库回滚时，之前关闭的标签只恢复全局记录，等待刷新到界面的新抓包继续进入活动标签。更换端口未成功时，向导和清单卡都使用实际监听端口确认手动代理，启用 SSL 直接交给原生启动命令执行预检与重启。

**事件批处理**　`AppShell` 挂载 `useSessionEvents`，在 100ms 窗口内批量合并 `session-upsert`、`session-remove` 与 `session-completed`。容器状态和 React Query 缓存同步更新。完成索引只接收已提交的完成记录，同一会话保留最高序号，供 Inspector 与 Compare 按会话 ID 订阅。删除、容量回收和清空同步清理索引及待处理事件，清空会使先前的历史请求失效。清空失败收到 `sessions-restored` 后重新读取已提交的完成记录。

**组内排序与单条标记**　每个 `SessionContainer` 独立维护 `listOptions`。搜索框旁的下拉菜单控制同一目录下请求的排序。默认按抓包顺序，也可按开始时间、耗时或体积降序显示，值相同则保留抓包顺序。置顶优先于排序，旗帜只作提示。两种状态均按 ID 维护，不改变摘要内容、导出顺序和容量回收规则。移除请求或关闭容器时清理对应状态。

**搜索/筛选防抖（M1）：** SessionExplorer 全字段搜索输入和 WS Messages 搜索输入均使用 `useDebouncedValue` hook（150ms 延迟），避免高频输入触发不必要的重新渲染或查询。全字段搜索词随会话容器存储（`searchValue`），切换容器各自保留。

**键盘与多选（P1）：** 会话树支持 `↑/↓`、`Home/End`、`Esc`；`⌘/Ctrl+点击` 多选、`Shift+点击` 范围选择（按树可见顺序，`collectVisibleSessionIds` 与键盘导航共用同一顺序源）；多选批量条支持导出 / 保存响应 / 删除（删除需确认）。

**SSL 按 host 解密（P1）：** host 右键菜单可对 host 停用/启用 SSL 解密，写入 `Workspace.sslBlindHosts`（DB `ssl_blind_hosts` 列），代理运行时对列表内 host 直接盲通（`is_ssl_blind_tunnel` / `host_in_allowlist`），修改后自动重启代理生效。host 右键的 `Add to Include list` 会把 host 加入 `Workspace.sslProxying.include`（启用条目、打开 `includeEnabled`、并移除其 `sslBlindHosts` 盲通项），同样在代理运行时自动重启生效；若 host 已命中启用的 Exclude 条目则不得写入并提示冲突，避免白名单范围已收缩但目标仍不解密。

**Encrypted 分组（P1，2026-12）：** `useSessionEvents` 在 100ms 窗口内按连接 ID 合并 `encrypted-tunnel-upsert`，首次收到记录时绑定当前活动容器，之后切换容器仍更新原容器；`encrypted-tunnels-removed` 同步移除被容量上限回收的记录。`SessionsPage` 用 `listEncryptedTunnels()` 快照补齐页面挂载前的记录，只取当前活动工作区并在容器内按 `host:port` 聚合、应用搜索与忽略过滤；`Show only throttled` 开启时整组隐藏。选中 Encrypted 子项会清空普通会话选择与多选，右侧改为 `EncryptedTunnelOverview`；任何路径选回普通会话都会清除 Encrypted 选中并恢复 Inspector。清空会话会同时清空后端隧道缓存；后端在 `sessions-cleared` 中携带清空时记录的 cutoff，并在同一临界区先发清空事件再发任何清空后更新，早于 cutoff 的迟到事件被丢弃。清空窗口内针对旧隧道的更新会暂存，数据库清空失败时与快照合并后恢复，避免丢失终态或字节；成功则丢弃暂存。停止/重启代理会把仍活跃的隧道标记为 `interrupted`。

### 4.7 上下文菜单事件流

```text
User right clicks a session leaf node
-> SessionsPage stores pointer anchorPosition + target session
-> SessionContextMenu opens at cursor position
-> menu action executes one of:
   copy URL / request / response
   save response
   compose from session
   repeat request directly
   export selected session
   pin or unpin within group / mark or unmark request
   clear all other sessions
   focus or unfocus host
   ignore or stop ignoring host
   create rewrite rule / map local rule (seeds Rules page with request fields)
   go to Breakpoints / Rules page
-> actions that need body/raw payload fetch detail on demand
-> copy actions show Snackbar feedback
-> menu closes after action
```

```text
User right clicks a host node
-> SessionsPage stores pointer anchorPosition + target host
-> DomainContextMenu opens at cursor position
-> menu action executes one of:
   copy the host URL origin (latest captured scheme / explicit port)
   save all files under the host
   export host (HAR)
   focus or unfocus host
   ignore or stop ignoring host
   add host to the Include list (writes Workspace.sslProxying.include,
     enables includeEnabled, drops the host from sslBlindHosts, restarts the
     proxy when running)
   disable / enable SSL decryption (updates Workspace.sslBlindHosts,
     restarts the proxy when running)
-> menu closes after action
```

**保存目录下所有抓包文件事件流：**

```text
User right clicks a folder node (URL path branch) or a host node
-> SessionsPage stores pointer anchorPosition + folder target
   folder target = { label, sessions: collectBranchSessions(node) }
   host target   = { label: host, sessions: visibleSessions filtered by host }
-> SessionFolderContextMenu / DomainContextMenu opens at cursor position
-> "Save All Files..." branches on hasSaveTargetConflicts(saveableSessions):
   no collision -> skip the dialog; keepAll is the safe implicit choice (if the
                   backend's normalization still collides two paths, suffixes
                   preserve everything — see the heuristic note in UI_GUIDELINES)
   collision    -> SaveResponseFilesDialog asks for a conflict strategy
-> invoke save_response_files({ sessionIds, conflictStrategy, title })
   -> backend opens the OS directory picker (renderer never supplies a path)
   -> backend rebuilds the full URL path below the host, which is never
      itself a directory
   -> backend sanitizes every segment
   -> backend writes raw response bytes, no base64 across IPC
      latestOnly overwrites a previous export at the same path (refusing a
        symbolic link in the file slot); keepAll creates new files atomically
        (create_new) and suffixes on contention
   -> result summary separates saved / skipped / failed / truncated, and the
      page-level snackbar words each outcome accordingly (failed is never
      reported as skipped)
-> null result (picker cancelled) keeps the dialog open
-> otherwise dialog closes and Snackbar reports saved / skipped counts
```

**Code Block 右键菜单事件流：**

```text
User selects text and right clicks in a code block view (JSON Text / Raw / Text Body)
-> SearchableCodeBlock prevents browser native context menu
-> resolves the JSON token under the pointer (quoted string, literal, or key)
-> captures the selection as body offsets and drops the platform selection,
   so the block paints the only visible highlight while the menu is open
-> stores anchorPosition + selected text + token + captured selection
-> Context menu opens with the available options
   Copy  -> navigator.clipboard.writeText(selectedText)
   Copy Key / Copy Value -> navigator.clipboard.writeText(token copy text)
   Copy Path -> navigator.clipboard.writeText(token JSON path)
   Search -> onSearchWithText(selectedText)
          -> parent pane opens search bar with selected text as query
-> menu closes after action, then the captured selection is re-applied so the
   text stays selected and Cmd/Ctrl+C keeps working
   (Escape and the copy/search actions restore it, a click outside drops it)
```

JSON token 交互（JSON Text 视图）：

```text
User double clicks a token in the JSON Text view
-> SearchableCodeBlock maps the pointer position to a character offset
   (virtualized lines rebase through their data-line-start offset)
-> snaps the selection to the token, strings exclude their quotes
-> triple click selects the trimmed line instead of the whole body
-> modified double clicks (Option / Shift / Command) keep native behaviour
-> right click outlines the token under the pointer when nothing is selected,
   so the token actions always show what they would act on
```

### 4.8 当前实现说明

- 「清除其他会话」会检查目标是否仍在活动容器中。临时行不可用，目标消失时菜单关闭。保留已抓包会话时由后端在锁内复核目标，保留仅存在于前端的 HAR 会话时用 `delete_sessions` 提交操作时已有的其他会话 ID，排除临时行。
- `statusCode=0` 且无 `failure` 的可见请求行在两分钟后显示等待提示。计时只更新悬浮文案，不修改摘要、停用详情查询或影响长流检视。收到带 `failure` 的零状态码终态时也会刷新已打开的详情。
- Inspector Response Overview 的「时序」分组顶部内嵌 `WaterfallChart` 组件：一条 10px 高的细条水平堆叠图（连接等待 / dns / connect / tls / request_send / waiting / response_read），阶段使用低饱和主题色区分、Tooltip 显示「阶段 · 耗时 · 占比」。总耗时不再悬浮在条尾，而是显示在该分组标题的数值列（与其它字段共用键值网格）。每个阶段在下方字段行行首对应一个同色圆点，悬停该行会高亮对应阶段、其余阶段降透明度（行内联动，无需独立图例）。阶段字段行的排列顺序与时间轴一致，文案与字段行复用同一套 `inspector.request.overview.fields.*`。未采集到、以及耗时为 0 ms 的阶段都不绘制色块（0 ms 阶段若绘制会因 2px 最小宽度被误读成「花掉了时间」），仅在字段行给出取值。WaterfallChart 根据 `timingSource` 自动调整展示粒度：`"proxy"` 显示已采集的连接/等待/响应阶段，`"compose"` 仅显示已采集的阶段，`"har-import"` 取决于导入数据。
- 「时序」分组的连接类阶段（DNS / Connect / TLS Handshake）使用三态取值，避免同一件事出现三种说法：新建连接 → 实测毫秒；`connectionReused` 为 `true`（复用连接池连接）→「复用连接」，此时 DNS/Connect 不再显示 0 ms、TLS 不再显示缺数据；未观测到出网连接（mock / Map Local / script 合成响应、Compose）或字段缺省 → `N/A`。纯 HTTP 会话的 TLS 行始终为 `N/A`。`Request`（请求发送耗时）、`Request End Time`、`Request Speed` 三行仅在 `timing.requestSendMs` 有值时渲染——代理捕获会话无法观测「请求写完」边界，这三行此前对每条代理会话都恒显示 `Unavailable`。
- 「时序」分组在 `timing.connectionWaitMs > 0` 时增加一行「连接等待」，排在 DNS 之前（时间轴顺序：先等连接就绪，才轮到自己拨号或直接复用），色带同步多一段同色块。这段等待来自连接池（等另一条同主机请求的在途拨号完成，或等 h1 连接释放），并发冷连接时可达数百毫秒；它不属于本请求的 DNS/连接/TLS（本请求没有拨号，那三行只显示「复用连接」），也不属于 `Latency`，此前完全没有表达，导致「总时长 > 各阶段之和」。稳态下该值为 0，行与色块都不出现，界面不变。
- Inspector Request Overview 的 General 分组包含 `Route`（出网路径）行，取值为 `Direct`（直连）/ `Via upstream proxy`（经上游代理）/ `N/A`。`N/A` 对应 `viaUpstreamProxy` 为空的情况——mock / Map Local / script 合成响应根本没有出网，以及该字段存在之前抓的历史会话；这类会话不显示为 `Direct`，否则会被误读成「上游代理被绕过了」。
- Inspector Request Overview 的 General 分组在会话存在结构化 `failure` 时追加两行：`Failure` 展示 `origin · kind`（来源 · 类型），`Failure Message` 展示按当前视图规则截断/脱敏后的消息；无失败或迁移前历史会话不渲染空行，也不把失败消息拼进状态码列。
- 连接阶段失败且 `statusCode=0` 的会话在会话树使用独立的 `connectionFailed` 资源类型：`CloudOff` 图标、错误色与「连接失败」Tooltip，不能继续复用 Pending 的加载动画；有 HTTP 响应后失败的会话仍按错误状态码/`warning` 路径展示。
- 失败原因只作为只读证据展示；切换脱敏设置后重新读取会话详情，不在前端缓存中把已脱敏文本还原。
- JSON 树视图（Response JSON Tab）中右键节点弹出独立菜单，提供 `Copy Key`（复制字段名）和 `Copy Value`（复制字段值，字符串不带引号，对象/数组以格式化 JSON 输出）。
- 代码块视图（JSON Text、Raw、Text Body 等 Tab）中选中文字右键弹出独立菜单，提供 `Copy`（复制选中文字到剪贴板）和 `Search`（用选中文字激活搜索栏并填入搜索词）。仅当有文字选中且 `onSearchWithText` 回调存在时，`Search` 选项才显示。
- JSON Text 视图额外支持语义 token 交互：双击把选区吸附到指针下的 token（字符串不含引号），三击选中整行；右键按指针下的 token 提供 `Copy Key` / `Copy Value` 与 `Copy Path`（`$` 前缀的 JSON 路径，文本不可解析时不显示），选中内容与 token 相同时只保留一项 `Copy`。实现位于 `features/sessions/components/json-text-token.helpers.ts`，虚拟化代码块通过每行的 `data-line-start` 把指针位置映射回源文本偏移。
- 代码块视图（JSON Text / Raw / Text Body）的右键菜单打开期间，选区高亮由 `SearchableCodeBlock` 自己渲染（与主题 `::selection` 同色，见 `getSelectionHighlightColor`），因为 MUI 菜单的 modal 包装会清掉系统选区；关闭时按结果恢复，复制、`Search` 与 `Esc` 保留选区，点击菜单外则按系统语义清空。没有选中文字时高亮指针下的 token，明确 `Copy Key` / `Copy Value` / `Copy Path` 的作用对象。
- 会话树的三类节点各有一套右键菜单：叶子节点 → `SessionContextMenu`，host 节点 → `DomainContextMenu`，URL 路径目录节点 → `SessionFolderContextMenu`；三者共用同一套锚点状态，打开任一菜单会关闭另外两个。
- 「保存所有文件」的落盘范围覆盖所选节点的整个子树；WebSocket 会话、无响应体的请求，以及仅存在于渲染层的 HAR 导入会话不会落盘，计入 Snackbar 的跳过数。
- 落盘层级为去掉域名后的**完整 URL 路径**：右键 `assets` 得到 `所选目录/assets/...`。右键哪一层结果一致，同一站点多次保存到同一目录会自然合并。
- 策略对话框只在存在同名冲突时出现；每个请求都落到不同文件时直接拉起目录选择器，少一次无意义的确认。
- `Focus Host` 会把其他 Host 降低透明度；`Ignore Host` 会直接从当前列表中过滤对应 Host。
- Host 聚焦 / 忽略仅保留在当前页面内存状态，刷新页面后不会持久化。
- `Breakpoints...` 与 `Map Rules...` 当前都跳转到 `/rules`，尚未做规则页 tab 深链。
- 复制请求、复制响应、保存响应、Compose、Repeat 会在需要时按需调用 `get_session_detail`。
- `Cmd+F / Ctrl+F` 会把搜索焦点交给当前激活的 Inspector 面板。
- 详情读取错误按稳定错误码分类：仅 `SESSION_DETAIL_BUSY` / `SESSION_DETAIL_IO_ERROR` 自动重试（最多 2 次）；`SESSION_DETAIL_DECODE_ERROR`、`SESSION_DETAIL_FRAGMENT_NOT_FOUND`、`DB_POISONED`、`SESSION_NOT_FOUND` 与未分类的 `INTERNAL_ERROR` 首次失败即进入错误态。错误 Alert 提供 **重新加载详情**，触发整条详情查询的 `refetch`；按需内容提示的 **重试** 仍只重新加载缺失的 raw/正文片段。
- Protobuf / gRPC 会话的请求区与响应区各增加 **Protobuf** 标签页（仅 `isProtobufSession` 为真时显示），原有 Raw / Trailers 等标签保持；面板与描述符管理对话框详见 §4.11。
- 离线 Protobuf 解码查询只在会话存在权威完成记录时发起；已打开的 Inspector 在收到 `session-completed`（包括 HTTP 状态码 `0` 的已落库终态失败、重试提交成功）后刷新。普通 `session-upsert` 仅更新摘要/详情，不启用离线 Protobuf 查询；没有完成记录时不发起离线解码请求。进行中的 gRPC / gRPC-Web 另有独立的只读实时快照轮询与单帧显式预览（§4.11），不写入类型绑定，也不构成离线字段证据。

### 4.9 后续扩展位

- ~~`SessionExplorerPane` 增加树形虚拟滚动与分组模式切换~~ **已实现（M1）**：SessionExplorer 使用 `@tanstack/react-virtual` 实现树形虚拟滚动，host → path → session 三级树被展平为一维列表，虚拟化器只渲染可见窗口内的行。行高 26px，overscan 12 行。WS Messages 面板同样使用 `@tanstack/react-virtual`，行高 42px，overscan 8 行。
- `SessionContextMenu` 补充键盘触发入口与禁用态说明
- `Focus / Ignore Host` 升级为可持久化筛选策略
- `Rules` 跳转支持按动作类型直达对应 tab
- `list_sessions` 改为实时事件推送 + 增量合并
- `get_session_detail` 按需加载 Inspector 真正内容，列表与详情解耦

### 4.10 WebSocket Messages 面板 — `已实现`

当 Inspector 检测到 WebSocket 会话（`protocol: "ws"/"wss"` 或 `responseMimeType: "websocket"`）时，Response 面板显示 **Messages** 标签页替代 Text / JSON / Raw 标签。

组件：`SessionInspectorMessagesPane`

状态模型：

```ts
interface WsMessagesPaneState {
  messages: WsMessage[];           // 全部消息（truncated=true 表示重组达到捕获上限，负载仅为原始消息前缀）
  directionFilter: "all" | "clientToServer" | "serverToClient";
  opcodeFilter: "all" | "text" | "binary" | "control";
  search: string;                  // 客户端搜索
  selectedId: string | null;       // 选中消息 ID
  connectionStatus: "active" | "closed";
  composeOpen: boolean;            // 编写面板展开状态
  composeDirection: WsMessageDirection;
  composeOpcode: "text" | "ping" | "pong";
  composePayload: string;
}
```

事件流：

1. 挂载时调用 `listWsMessages(sessionId)` 加载历史消息
2. 订阅 `onWsMessage` 事件实时追加新帧
3. 订阅 `onWsConnectionStatus` 事件更新连接状态
4. 点击 Compose 或 Replay 按钮展开编写面板
5. 发送时调用 `injectWsMessage()` 注入帧，成功后面板关闭

UI 布局：

```text
┌──────────────────────────────────────────────────────────────────┐
│ [方向 Tabs] [类型 Tabs] [搜索框]     [状态●活跃] [✉Compose]     │
├─────────────────────────┬────────────────────────────────────────┤
│ Message List            │ Message Detail                         │
│ ┌─────────────────────┐ │ ┌──────────────────────────────────┐  │
│ │ 12:30:01 text ↑ 60B │ │ │ Frame Metadata Card              │  │
│ │ 12:30:02 text ↓ 1KB▶│ │ │ direction / opcode / fin / time  │  │
│ │ 12:30:03 ping ↑   ▶│ │ ├──────────────────────────────────┤  │
│ │         ...         │ │ │ [Text] [JSON] [Hex]    [Copy]    │  │
│ └─────────────────────┘ │ ├──────────────────────────────────┤  │
│                         │ │ Payload Content                   │  │
│                         │ └──────────────────────────────────┘  │
├─────────────────────────┴────────────────────────────────────────┤
│ ▼ Compose Message（折叠/展开）                                    │
│ [Send to Server ▾] [Text ▾]                                      │
│ ┌──────────────────────────────────────────────────────────────┐ │
│ │ payload textarea                                             │ │
│ └──────────────────────────────────────────────────────────────┘ │
│                                          [Cancel] [Send]         │
└──────────────────────────────────────────────────────────────────┘
```

**虚拟滚动（M1）：** WS Messages 消息列表使用 `@tanstack/react-virtual` 渲染，常量 `MESSAGE_ROW_HEIGHT = 42`，`MESSAGE_ROW_OVERSCAN = 8`。即使消息量达到上千条，滚动仍保持流畅。

先订阅实时帧再查询历史，合并后按 ID 去重。面板保留最多 10,000 帧，估算载荷最多 64 MiB。连接状态独立订阅，实时状态优先于迟到的查询结果。状态未知或关闭时仍可查看历史，禁用发送和重放。

**WS 重组截断标记（P2 4.1-7）：** 分片消息重组超过 20 MiB 捕获上限时，捕获负载仅为原始消息的精确前缀，`WsMessage.truncated` 置为 `true`；列表行显示 warning Chip「已截断」，详情视图顶部显示 Alert 提示。该标志经持久化（`ws_messages.truncated` 列）与实时 `ws-message` 事件全链路贯通，旧数据库通过迁移补列。

**Body 截断提示（M1）：** 当请求/响应 Body 在 20MB 处被截断时，Inspector 各面板会显示 MUI Alert 警告，提示用户 Body 已被截断。该提示文案通过 i18n 系统维护（`en.ts` / `zh-CN.ts`）。

### 4.11 Protobuf / gRPC Inspector 面板 — `已实现`

仅对 Protobuf / gRPC / gRPC-Web 会话（`isProtobufSession`，依据 protocol / applicationProtocol、响应与请求 Content-Type 或 MIME）在请求区与响应区各增加一个 **Protobuf** 标签页；普通 JSON / 文本 / WebSocket 会话不显示该标签页。入口只挂在 Inspector，不新增一级导航。

范围：分两条互不混淆的路径。**离线解码**只对**已落库完成**的会话执行（完成判定只认 `session_completions` 完成记录，不看 `finishedAt`），支持原始 Protobuf、native gRPC 与 gRPC-Web 多帧；需要会话级确认，候选预览显式标注。**实时时间线**只对进行中的 native gRPC / gRPC-Web 会话在桌面本地显示代理实际转发的完整到达帧（最多 256 帧 / 1 MiB、单帧 256 KiB、32 个活动会话），可筛选/暂停/单帧 Hex 与显式未确认预览，不持久化、不进入 MCP / AI / HAR / 导出，不提供双向流注入、字段改写或 headless 字段解码。描述符集除二进制 `.pb` / `.protoset` 外，可在描述符管理对话框或 Compose gRPC 模式选择本地根 `.proto` 文件由内置 `protox` 编译（imports 仅限根文件目录内，内置 well-known 类型，单文件 1 MiB / 合计 8 MiB / 最多 256 文件 / 输出 4 MiB；失败不落库，不保存源码，不支持反射、编辑/同步或自定义 include 根）。

低保真线框：

```text
┌─ Request / Response Inspector ───────────────────────────────────────────────┐
│ [Overview] [Headers] [Protobuf] [Raw] ...                                     │
├──────────────────────────────────────────────────────────────────────────────┤
│ Protobuf 解码                          [管理描述符集并确认类型 / 管理描述符集] │
│ [已确认类型] 或 [未确认（仅供查看） + 说明]                                   │
│ resolution · descriptor name · sha256 摘要 · messageType · service/method     │
├──────────────────────────────────────────────────────────────────────────────┤
│ 响应 gRPC 状态 Alert（仅 response）：ok / error(code,name,message,source) /    │
│ absent / invalid / conflicting                                                │
│ [部分结果] 正文覆盖不完整原因 · [正文内容不可用] · [未发送正文内容。]           │
├──────────────────────────────────────────────────────────────────────────────┤
│ ┌ Frame #0  data  offset=0  length=128  compressed=false ──────────────────┐ │
│ │ decoded JSON tree（折叠 / 搜索）或 error: code / message / offset        │ │
│ │ [显示十六进制预览]  仅本地显示原始字节前 1 KiB。 / 已在 1 KiB 处截断        │ │
│ └──────────────────────────────────────────────────────────────────────────┘ │
│ ┌ Frame #1  trailer  offset=128  length=12 ─ 占位：decoded=null ───────────┐ │
│ └──────────────────────────────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────────────────────┘
```

进行中的 gRPC / gRPC-Web 会话（同一 Protobuf 标签页，未完成时显示）：

```text
┌─ Protobuf ──────────────────────────────────────────────────────────────────┐
│ Protobuf 解码                                           [管理描述符集]       │
│ [实时 gRPC] [全部 N] [请求 n] [响应 n]                    [暂停视图]          │
│ 缓冲区淘汰 / 问题提示（httpEncoding、invalidBase64、invalidFrame、...）       │
├───────────────────────────────┬─────────────────────────────────────────────┤
│ #1 ↑ 请求 +12 ms  8 B  data   │ #2 · 响应 · index · offset · length · 压缩   │
│ #2 ↓ 响应 +51 ms  16 B data   │ [描述符集：按 RPC 路径匹配 ▼] [预览未确认候选] │
│ ...（虚拟列表 max-height）     │ 未确认（仅供查看）警告 · 解码 JSON / 错误码     │
│                               │ Hex 载荷前 1 KiB（本地，可能含敏感数据）        │
└───────────────────────────────┴─────────────────────────────────────────────┘
```

组件树与文件映射：

| 文件 | 职责 |
|------|------|
| `features/sessions/components/SessionInspectorRequestPane.tsx` / `SessionInspectorResponsePane.tsx` | 仅对 Protobuf 会话追加 `protobuf` 标签；传递会话、方向、查询与确认状态，保留已有标签与搜索行为 |
| `features/sessions/components/SessionInspectorProtobufPane.tsx` | 展示 resolution / selection、描述符摘要、确认入口、候选警示、帧列表、gRPC 状态 Alert、bodyAvailability / bodyCoverage / partial 与加载 / 错误状态；打开描述符管理对话框 |
| `features/sessions/components/LiveGrpcTimeline.tsx`、`LiveGrpcFrameDetails.tsx` | 进行中 gRPC 的实时时间线：两方向合并帧列表与虚拟窗口、全部/请求/响应筛选、自动跟随、暂停/恢复（冻结快照）、点选暂停并显示帧详情；帧详情展示本地 Hex 前 1 KiB、描述符下拉与显式候选预览、过期/不可用问题提示 |
| `features/sessions/components/ProtobufFrameCard.tsx` | 帧卡片：`index` / `kind` / `offset` / `length` / `compressed`、解码 JSON 复用 `SessionInspectorJsonTree`、失败帧 `error` 占位、可折叠的本地 Hex 预览（前 1 KiB、截断标记） |
| `features/sessions/components/ProtobufDescriptorManagerDialog.tsx` | 描述符集列表、**导入描述符集**（`.pb` / `.protoset`）/ **导入 .proto 源码** / 重复导入提示 / `PROTOBUF_PROTO_COMPILE_FAILED`、`PROTOBUF_PROTO_SOURCE_INVALID` 错误提示、删除二次确认、加载消息类型（上限提示）、当前会话方向绑定与 `确认用于此会话` / `移除绑定` |
| `features/sessions/session-inspector.helpers.ts` | `RequestInspectorTab` / `ResponseInspectorTab` 增加 `"protobuf"` 及标签可见性纯函数 |
| `hooks/protobuf/session-completion.store.ts`、`use-session-completion.ts` | 权威完成状态仓库：历史初始化与 `session-completed` 更新合并，`sequence` 单调、同会话保留最新；提供 `useSessionCompletion(sessionId)` / 版本 selector，测试可重置 |
| `hooks/protobuf/protobuf-version.store.ts`、`protobuf-query-keys.ts`、`use-protobuf-queries.ts`、`protobuf-helpers.ts` | 描述符 / 绑定查询与失效版本；解码查询键覆盖全部输入与完成版本；`useLiveGrpcFrames(sessionId, paused)` 仅在未暂停时约每 350ms 轮询 `list_live_grpc_frames`（失败停止，gcTime=0，不后台轮询），`useLiveGrpcFrame(input)` 按完整输入与描述符版本缓存且不轮询；导入、删除、确认、移除后的失效与候选切换隔离（共享层，供 Inspector、Compare 与 HAR 导出复用，避免跨 feature 引用） |
| `services/commands/protobuf.ts`、`services/commands/index.ts` | 命令客户端：`listProtobufDescriptorSets`、`importProtobufDescriptorSet` / `importProtobufProtoFile`（取消返回 `null`）、`deleteProtobufDescriptorSet`、`listProtobufMessageTypes`、`listProtobufSessionBindings`、`confirmProtobufSessionBinding`、`deleteProtobufSessionBinding`、`decodeSessionProtobuf`、`listLiveGrpcFrames`、`getLiveGrpcFrame`、`listSessionCompletionRecords`；统一 parser 与 `coerceAppError`。实时命令只在桌面运行时可用，读取载荷失败不回显原始 Hex；`parseLiveGrpcSnapshot` / `parseLiveGrpcFrameDetail` 严格校验计数、淘汰序号与 1 KiB Hex 上限 |
| `services/events/index.ts`、`features/sessions/use-session-events.ts` | `onSessionCompleted` 订阅 `session-completed`；parser 失败记日志且不调用回调；与完成状态仓库和查询失效联动 |

状态模型：

```ts
interface ProtobufInspectorState {
  // 完成信号：只来自已提交的完成记录 / 实时 session-completed，不来自 finishedAt 或 statusCode 推断
  completionBySessionId: Map<string, { sessionId: string; sequence: number }>;
  // 查询键包含全部输入与版本；不同参数 / 候选使用不同键
  decodeQueryKey: [
    "protobuf-decode",
    sessionId, part, descriptorSetId?, messageType?, allowUnconfirmedPreview,
    bindingVersion, descriptorsVersion, completionVersion,
  ];
  // 主查询：仅 completed &&（已确认绑定 或 用户显式点击候选预览 allowUnconfirmedPreview=true）
  // 未确认绑定时不自动发起预览请求；裸 Protobuf 在选择并确认前不查询
  selectedFrameIndex: number | null;
  hexPreviewOpen: Record<number, boolean>;
  managerOpen: boolean;
  // 仅进行中 gRPC 实时时间线（组件本地状态，不属于离线解码查询）
  liveDirection: "all" | "request" | "response";
  liveFrozenSnapshot: LiveGrpcSnapshot | undefined; // 暂停/点选时冻结
  liveSelectedSequence: number | undefined;
  livePreviewRequested: boolean;             // 默认 false，只取 Hex
  liveDescriptorId: string;                  // "" = 按 RPC 路径自动匹配
}
```

查询与事件流：

1. 应用启动订阅 `session-completed`；历史会话首次加载调用 `list_session_completion_records` 初始化同一完成状态仓库（旧库无完成记录时为空，不报错）。
2. 打开 Protobuf 标签页：加载描述符列表与当前会话绑定；只有 `useSessionCompletion(sessionId)` 为真且（存在已确认绑定或用户选择预览）时才请求 `decode_session_protobuf`。
3. 实时 `session-completed` 到达 → 更新完成仓库并递增完成版本 → 同 ID 已打开面板的解码查询启用 / 刷新（包括 `statusCode=0` 的已落库终态失败）；普通 `session-upsert`、详情缓存更新或非持久化更新不触发。
4. 同批写入中单条落库失败时后端不发该会话信号（同批其他成功会话正常）；重试提交成功后收到信号并刷新。切换会话后旧查询缓存按 key 隔离。
5. 用户切换候选或快速更换消息类型时，每个参数组合有独立查询键与请求令牌；只接受当前键的结果，乱序响应不渲染到当前候选。
6. 描述符管理对话框：导入成功后刷新列表（重复导入显示提示）；删除确认后刷新列表与绑定；确认 / 移除当前方向绑定后提升绑定与描述符版本，使解码查询按新绑定刷新或失效。
7. 解码错误以结构化错误展示（例如缺描述符、类型歧义、未完成、`HTTP_LAYER_UNRESOLVED`、`BODY_TOO_LARGE`、`PROTOBUF_DECODE_LIMIT`），不用空 JSON 冒充结果。
8. 进行中的 gRPC / gRPC-Web：面板挂载 `LiveGrpcTimeline`，约每 350ms 轮询实时快照；`null` 时显示无可用实时流，错误显示 retry 并停止定时轮询。无新帧时仍允许暂停；暂停后不再轮询 React Query，其他面板对同一快照的查询不受影响（本地冻结副本优先）。点选帧时冻结当前快照并按 `sequence` 读取单帧 Hex（默认不发解码预览）；只有用户点击候选预览才带 `allowUnconfirmedPreview=true` 和所选描述符重新查询。帧被淘汰后返回 `null` 显示过期提示，不显示为空载荷。会话 `session-completed` 到达后此视图卸载，切到上述离线解码流程。

界面状态规则：

- **未确认候选预览**必须显著标注 `未确认（仅供查看）` 及说明；不显示“已确认”。候选预览不改变绑定状态，不进入 Compare / 字段搜索 / HAR 扩展 / MCP。
- **裸 Protobuf**：只提供显式类型选择入口，提示“裸 Protobuf 不会自动猜测类型，请选择并确认该会话的消息类型。”，不自动解码。
- **未完成**：进行中的 gRPC / gRPC-Web 显示实时时间线，不发起离线解码；未完成的裸 Protobuf 仍显示“该会话尚未完成，终态数据落库后才能解码。”，且不轮询实时源。实时视图始终突出“实时 gRPC / 视图已暂停”和帧方向；帧详情始终带“未确认（仅供查看）”警示，不能出现“已确认”或“RPC 成功”。实时问题以警告列出（每方向去重），淘汰帧显示 `droppedCount`，不可用帧不能当空帧。实时 Hex 仅本地显示，最多 1 KiB，可能含敏感数据；实时状态不进入离线覆盖率 / 终止提示。
- **帧稳定结构**：`frames[]` 下标等于协议帧 `index`；trailer 帧和失败帧占位不重排；失败帧显示 `index`、offset、`error.code` / `message`。
- **Hex 预览**：仅桌面本地，读取帧原始载荷前 1 KiB 并显示截断标记；不进入 MCP、AI 载荷或导出。若无法取得原始帧载荷则不显示伪造的 Hex。
- **gRPC 状态 Alert**：`ok` 显示成功；`error` 显示 `grpc-status` 代码、名称、消息与来源；`absent` 显示状态未知；`invalid` / `conflicting` 明确提示不能视为成功；`trust != "valid"` 一律不显示成功（包括 code 为 0 的 invalid / conflicting）。`notApplicable` 对请求与裸 Protobuf 不视为错误、不置 `partial`。
- **部分 / 不可用**：`bodyCoverage.complete=false` 显示 `部分结果` 徽标、原因与“不能据此断言字段不存在”；`bodyUnavailable` 显示“正文内容不可用”及原因，不显示空 JSON 或零字段完整；只有 `provablyEmpty` 才显示“未发送正文内容。”。响应已有 Trailers 标签保持原始尾部字段展示，与 Protobuf 标签并存。

## 5. Compose Page — `已实现`

gRPC 模式的 `GrpcComposeWorkspace` 在客户端流或双向流消息框留空时省略 `initialMessageJson`。用户仍可随后发送、半关闭或取消。

### 5.1 页面目标

提供主动构造请求、发送请求、查看响应的完整工作台；顶部协议切换支持 **HTTP** 与 **gRPC**，gRPC 模式可直连发送一元、服务端流、客户端流与双向流 RPC。

### 5.2 低保真线框

```text
[Compose Page]
┌──────────────────────────────────────────────────────────────────────────────┐
│ Title: Compose                                          (Send) (Export cURL) │
├──────────────────────────────────────────────────────────────────────────────┤
│ [Request Builder]                                                            │
│ [Toolbar: <GET▼> [URL..............] [环境▼|⚙] [⎇|🔖|⧉] (Send) ]            │
│ [Headers] [Body] [Query]                                                     │
│ Body: (none | form-data | x-www-form-urlencoded | raw)  [raw 时: 语言选择▼]   │
│       EditableKeyValueTable（键值对） / multiline TextField（raw）             │
├──────────────────────────────────────────────────────────────────────────────┤
│ [Response Preview]                                                           │
│ Status • Duration • Size                                                     │
│ <Overview> <Headers> <Body> …（复用 Sessions Inspector 响应标签集合）         │
└──────────────────────────────────────────────────────────────────────────────┘
```

```text
[Compose Page — gRPC mode]
┌──────────────────────────────────────────────────────────────────────────────┐
│ [HTTP | gRPC]                                                                │
├──────────────────────────────────┬───────────────────────────────────────────┤
│ gRPC 请求                         │ gRPC 响应                                 │
│ [环境▼] [导入描述符集] [导入 .proto 源码] │ path · counts                         │
│ 描述符集 [echo ▼]  RPC 方法 [Chat ▼]│ [finished Alert: OK/NOT_FOUND/CANCELLED] │
│ [双向流] inputType → outputType     │ Response headers (name: value)            │
│ 服务器地址 [https://localhost:50051]│ ← Request / → Response 消息卡片           │
│ 元数据：EditableKeyValueTable        │   方向 · index · +ms · bytes · JSON       │
│ 消息（Protobuf JSON）多行编辑器       │ Trailers (name: value)                    │
│ [发起调用] [发送消息] [结束请求发送]   │ 省略事件计数 / 空态 / 解码错误            │
│ [取消调用] · 本地直连不进入抓包提示     │                                           │
└──────────────────────────────────┴───────────────────────────────────────────┘
```

### 5.3 实际 React 组件树

```text
ComposePage
├─ PageHeader (title + description)
├─ ProtocolToggleButtonGroup（HTTP | gRPC；切换时按条件卸载 HTTP 区或 gRPC 工作区）
├─ HTTP 分支（协议为 http）
├─ Toolbar（统一 36px 高控件的单行工具栏，窄窗口下 URL/环境选择器可收缩，避免溢出重叠）
│  ├─ MethodSelect (GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS)
│  ├─ UrlInput (OutlinedInput, Enter 键触发发送)
│  ├─ EnvironmentSelector (compact：环境 Select + 管理按钮)
│  ├─ 操作组（Import cURL / Save to Collection / Copy as cURL，共享边框的图标按钮组）
│  └─ Send 主按钮
├─ 垂直分栏（请求在上、响应在下，各自内部滚动）
│  ├─ SectionCard "Request Builder"
│  │  ├─ Tabs: Headers | Body | Query
│  │  │  ├─ Headers: EditableKeyValueTable
│  │  │  ├─ Body: ToggleButtonGroup (none | form-data | x-www-form-urlencoded | raw)
│  │  │  │  ├─ none: 空态提示
│  │  │  │  ├─ form-data / x-www-form-urlencoded: EditableKeyValueTable
│  │  │  │  └─ raw: 语言 Select (Text/JSON/XML/HTML/JavaScript) + multiline TextField
│  │  │  └─ Query: EditableKeyValueTable (自动从 URL 解析)
│  └─ SectionCard "Response Preview"
│     ├─ InspectorSummaryBar (复用 Sessions Inspector 组件)
│     └─ Tabs 复用 Sessions Inspector 的响应标签集合（Overview / Headers / Body / Timing 等）
└─ gRPC 分支（协议为 grpc）
   └─ GrpcComposeWorkspace（左右分栏；环境选择器由 ComposePage 传入）
      ├─ 描述符集 / RPC 方法 Select、streaming 类型 Chip、导入描述符集（.pb/.protoset）与导入 .proto 源码按钮
      ├─ 服务器 origin、metadata（EditableKeyValueTable）、消息 JSON（monospace multiline）
      ├─ 发起调用 / 发送消息 / 结束请求发送 / 取消调用
      └─ 响应头、请求/响应消息卡片、Trailers、finished Alert、事件省略提示
```

### 5.4 实现文件映射

| 文件 | 职责 |
|------|------|
| `pages/compose/index.tsx` | ComposePage 主页面 |
| `features/compose/use-compose-request.ts` | React Query mutation，调用 `sendComposedRequest` |
| `features/compose/compose-editor.store.ts` | Zustand store，管理 method/url/headers/body/bodyType/rawLanguage/activeTab |
| `features/compose/types.ts` | `BodyType`（none/formdata/urlencoded/raw）、`RawLanguage` 等类型 |
| `features/compose/curl-export.ts` | 纯函数 `generateCurlCommand()`，前端生成 cURL 命令 |
| `features/compose/components/ComposeRequestSection.tsx` | 请求构造区（含 body 类型切换） |
| `features/compose/components/ComposeResponseSection.tsx` | 响应预览区（复用 Inspector） |
| `features/compose/components/EditableKeyValueTable.tsx` | 可编辑键值对组件（Headers/Query/form-data 共用） |
| `features/compose/components/GrpcComposeWorkspace.tsx` | gRPC 模式的描述符/方法选择、metadata/JSON 编辑、调用控制、逐条消息与最终状态展示 |
| `features/compose/grpc-client-call.ts`、`use-grpc-client-call.ts` | gRPC 调用视图 reducer（按 sequence 排序/去重、最多 1024 条事件，消息历史预算 16 MiB，保留最新消息、requestOpen/ended、headers/trailers）与事件订阅/命令流程 hook；缓冲 `start` 返回前的事件，卸载时取消准备中和活动调用 |

### 5.5 页面状态模型

```ts
// Zustand store: compose-editor.store.ts
type ComposeEditorState = {
  method: string;           // 默认 "GET"
  url: string;
  headers: HeaderEntry[];
  body: string;             // raw 模式的文本内容
  bodyType: BodyType;       // "none" | "formdata" | "urlencoded" | "raw"，默认 "none"
  rawLanguage: RawLanguage; // raw 模式的语言（text/json/xml/html/javascript），默认 "json"
  formDataEntries: HeaderEntry[];        // form-data 键值对
  urlEncodedEntries: HeaderEntry[];      // x-www-form-urlencoded 键值对
  activeTab: "headers" | "body" | "query";
  setMethod / setUrl / setHeaders / setBody / setBodyType / setRawLanguage
  setFormDataEntries / setUrlEncodedEntries / setActiveTab
  loadFromSession(data)     // Repeat 按钮调用，预填数据（含 bodyType 等字段）
  reset()                   // 重置为初始状态
};

// React Query mutation: use-compose-request.ts
// mutation.data → SessionDetail（直接复用 Inspector 组件渲染）
// mutation.isPending → 加载状态
// mutation.isError → 错误提示

// GrpcComposeWorkspace 本地状态 + use-grpc-client-call.ts
type GrpcClientCallView = {
  callId: string;
  started: GrpcClientStarted;   // 含 inputType/outputType/clientStreaming/serverStreaming
  events: GrpcClientEvent[];    // 按 sequence 升序、最多 1024 条
  retainedMessageBytes: number;
  droppedThroughSequence: number;
  requestCount: number;
  responseCount: number;
  responseHeaders: Extract<GrpcClientEvent, { kind: "responseHeaders" }> | undefined;
  finished: Extract<GrpcClientEvent, { kind: "finished" }> | undefined;
  droppedEvents: number;
  lastSequence: number;
  requestOpen: boolean;         // 非 client-streaming 初始为 false；Finished 后强制 false
  ended: boolean;
};
```

### 5.6 页面事件流

```text
用户编辑请求 → 点击 Send
→ sendComposedRequest(input)
→ Rust: send_direct_request() 发送 HTTP 请求
→ 返回 ProxySessionDetail → 存入 AppState → 前端 mutation.data 更新
→ Response Preview 渲染结果（复用 Inspector 组件）
→ Sessions 页面列表自动刷新（包含组合请求）

Repeat 流程：
Sessions Inspector 选中会话 → 点击 "Repeat" 按钮
→ loadFromSession() 预填 Zustand store
→ navigate("/compose") → Compose 页面显示预填数据
→ 用户可编辑后发送

2026-08 增强（评审 §4.6）：
-> 顶栏：环境选择器（compact，与 Collections 共享 aiproxy.activeEnvironmentId）、
   cURL 导入（parseCurlCommand -> loadFromSession）、保存到 Collection（复用 SaveToCollectionDialog）
-> 发送与 cURL 导出共用 encodeComposedRequest：内联替换 {{var}}，编辑器保留模板原文
-> multipart 编辑器下半区附件行；附件只存文件名、大小和后端短生命周期 token（D1），发送时 Rust 重新校验路径并构建字节，
   支持 multipartEntries -> send_direct_request_bytes

gRPC 流程：
顶部切到 gRPC → 挂载 GrpcComposeWorkspace → onGrpcClientEvent 监听全局 grpc-client-event
→ 选择描述符方法并填 URL/metadata/Protobuf JSON → start_grpc_client_call（直连 h2，不写库）
→ 事件按 callId 过滤、按 sequence 合并；初始 requestMessage 若早于 start 返回则暂存在 pending 队列
→ unary/server-stream 自动半关闭；client-stream/bidi 可 send_grpc_client_message、half_close_grpc_client_call
→ cancel_grpc_client_call 或组件卸载取消活动调用；finished 后展示 grpc-status/本地 errorCode 并停止按钮
```

## 6. Rules Page — `规则中心首版已实现`

### 6.1 页面目标

统一管理断点、改写、映射（本地 / 远程 / DNS）与脚本规则。

### 6.2 低保真线框

```text
[Rules Page]
┌──────────────────────────────────────────────────────────────────────────────┐
│ Title: Rules                                                                │
├──────────────────────────────────────────────────────────────────────────────┤
│ <Breakpoint> <Rewrite> <Mapping (Map Local / Map Remote / DNS)> <Script>    │
├───────────────────────┬──────────────────────────────────────────────────────┤
│ [Rule List]           │ [Rule Editor]                                        │
│ (New Rule)            │ Name                                                 │
│ Search                │ Enabled                                              │
│ Rule A                │ Match Conditions                                     │
│ Rule B                │ Action Configuration                                 │
│ ...                   │ Priority                                             │
│                       │ Preview / Validation                                 │
└───────────────────────┴──────────────────────────────────────────────────────┘
```

### 6.3 React 组件树 — `规则中心首版已实现`

```text
RulesPage
├─ PageHeader
├─ SectionCard "Rule Center"
│  ├─ RuleTypeTabs (Breakpoint / Rewrite / Mapping / Script / Agent 实验；Mapping 内部分段 Map Local / Map Remote / DNS)
│  └─ ActiveWorkbench
│     ├─ BreakpointRulesPanel
│     │  ├─ ManagedRulesWorkbench
│     │  │  ├─ Left Pane
│     │  │  │  ├─ Create Actions（New Breakpoint Rule 主按钮 + Break on All Requests /
│     │  │  │  │   Break on All Responses 次按钮，已有对应阶段 catch-all 时禁用）
│     │  │  │  ├─ Rule Search Field
│     │  │  │  ├─ RuleBatchBar（行首 Checkbox 多选时出现）
│     │  │  │  ├─ ManagedRuleList（空态内嵌同一组创建按钮；无数值 chip；
│     │  │  │  │   列表顺序即匹配顺序，首个命中规则触发断点）
│     │  │  │  └─ List Footer（拖拽 / Alt+↑/↓ 重排一行提示）
│     │  │  └─ Right Pane
│     │  │     ├─ RuleEditorIdentity（Enabled 开关 + catch-all / regex 作用域提示；
│     │  │     │   断点规则无 name / priority 字段，身份行不含名称输入与 Advanced 折叠区）
│     │  │     ├─ RuleSection "Match Conditions"（URL Pattern（含 regex 校验）/ Match Type / Methods / Stage）
│     │  │     ├─ EditorActionBar（editorFooter：脏标记 + Save 主按钮（⌘S/Ctrl+S Tooltip）+ “...” 溢出菜单）
│     │  │     └─ Dialogs（单条删除确认 / 批量删除确认 / 溢出菜单（Duplicate / Remove））
│     ├─ RewriteRulesPanel
│     │  ├─ ManagedRulesWorkbench
│     │  │  ├─ Left Pane
│     │  │  │  ├─ Create Actions（New rule 主按钮 + Templates 次按钮，动作类型在 Then 卡片内选择）
│     │  │  │  ├─ Rule Search Field
│     │  │  │  ├─ RuleBatchBar（行首 Checkbox 多选时出现）
│     │  │  │  ├─ ManagedRuleList（空态内含 New rule / Browse templates 按钮）
│     │  │  │  └─ List Footer（拖拽 / Alt+↑/↓ 重排一行提示）
│     │  │  └─ Right Pane
│     │  │     ├─ RewriteEditorIdentity（规则名 + Enabled 开关；Advanced 折叠区收纳 Priority 数值）
│     │  │     ├─ RuleSection "When"（URL Pattern / Match Type / Methods / Stage）
│     │  │     ├─ RuleSection "Then"（动作卡片列表：类型 Select + per-action 表单）
│     │  │     ├─ RewriteRuleTester（与 When / Then 同级的整宽 Test 卡 + Pick from sessions 会话选择对话框）
│     │  │     ├─ EditorActionBar（editorFooter 固定页脚，不参与滚动：脏标记 + Save 唯一主按钮（Tooltip 含 ⌘S/Ctrl+S）+ “...” 溢出菜单）
│     │  │     └─ Dialogs（模板选择 / 单条删除确认 / 批量删除确认 / 会话选择 / 键盘快捷键）
│     ├─ MapRulesPanel (local / remote)
│        ├─ ManagedRulesWorkbench
│        │  ├─ Left Pane
│        │  │  ├─ Create Rule 主按钮（空态时表头隐藏，空态内嵌同一按钮）
│        │  │  ├─ Rule Search Field
│        │  │  ├─ RuleBatchBar（行首 Checkbox 多选时出现）
│        │  │  ├─ ManagedRuleList（列表顺序即优先级，不再显示优先级数字 chip）
│        │  │  └─ List Footer（拖拽 / Alt+↑/↓ 重排一行提示）
│        │  └─ Right Pane
│        │     ├─ RuleEditorIdentity（规则名 + Enabled 开关；Advanced 折叠区收纳 Priority 数值）
│        │     ├─ RuleSection "Match / Source & Target"（Source Pattern / Match Type / Target + Preserve 开关）
│        │     ├─ EditorActionBar（editorFooter：脏标记 + Save 主按钮（⌘S/Ctrl+S Tooltip）+ “...” 溢出菜单）
│        │     └─ Dialogs（单条删除确认 / 批量删除确认 / 溢出菜单（Duplicate / Remove））
│     ├─ DnsMappingsPanel
│        ├─ ManagedRulesWorkbench（结构同 MapRulesPanel：身份行 + Advanced Priority + editorFooter + 溢出菜单）
│        │  ├─ Left Pane（Create Rule 主按钮 / Search / BatchBar / ManagedRuleList / 重排提示）
│        │  └─ Right Pane（RuleEditorIdentity + RuleSection "Host Pattern / Target IP" + EditorActionBar + Dialogs）
│     ├─ ScriptRulesPanel
│        ├─ ManagedRulesWorkbench
│        │  ├─ Left Pane
│        │  │  ├─ Create Actions（New Script Rule 主按钮 + Templates 次按钮 + Import File 文本按钮；
│        │  │  │   Header / Mock / Extract 三个模板收进 Templates 对话框）
│        │  │  ├─ Rule Search Field
│        │  │  ├─ RuleBatchBar（行首 Checkbox 多选时出现）
│        │  │  ├─ ManagedRuleList（空态内嵌同一组创建按钮；不显示优先级数字 chip）
│        │  │  └─ List Footer（拖拽 / Alt+↑/↓ 重排一行提示）
│        │  └─ Right Pane
│        │     ├─ RuleEditorIdentity（规则名 + Enabled 开关；Advanced 折叠区收纳 Priority 数值）
│        │     ├─ RuleSection "Match Conditions"（URL Pattern / Match Type / Methods / Stage / Language）
│        │     ├─ RuleSection "Script Source"（TypeScript 单文件脚本编辑器）
│        │     ├─ EditorActionBar（editorFooter：脏标记 + Save 主按钮（⌘S/Ctrl+S Tooltip）+ “...” 溢出菜单）
│        │     └─ Dialogs（模板选择 / 单条删除确认 / 批量删除确认 / 溢出菜单（Duplicate / Remove））
│     └─ AutomationChangesPanel
│        ├─ Left Pane（最近 change set 列表：changeId / status / lifecycle / item 数 /
│        │   runtimeGeneration / 创建时间；空态说明 Agent 尚未应用自动化计划）
│        └─ Right Pane
│           ├─ ChangeSummary（status / lifecycle / scope / workspace / generation /
│           │   createdAt / activatedAt / expiresAt）
│           ├─ ExperimentSummary（objective / baseline sessions / experiment status / cleanup state）
│           ├─ ChangeItems（operation / versionBefore / versionAfter / before-after Accordion）
│           ├─ VerificationGroups（offline / proxy / external：请求、证据等级、断言、
│           │   命中规则、冲突诊断、证据会话、limitations）
│           ├─ ActionBar（Rollback / Promote / Clear Ephemeral，按状态与 lifecycle 禁用）
│           └─ Dialogs（滚动确认 / 转为用户规则确认 / 清理临时资源确认）
```

各规则面板通用的页面级快捷键：Cmd/Ctrl+S 保存、Alt+↑/↓ 键盘重排选中规则、方向键在列表行间移动焦点。

断点拦截面板（独立组件，在 AppShell 中渲染）：

```text
BreakpointInterceptPanel (在 AppShell 主内容区与状态栏之间渲染)
├─ SummaryBar (Method Chip + Stage Badge + Status / Mock Mode + Host + Path + 导航 1/N)
├─ Tabs (Request / Response)
│  ├─ Request Tab
│  │  └─ InspectorGrid
│  │     ├─ HeaderSection (标题 + 数量 + Add Header + 紧凑行编辑)
│  │     └─ BodySection (标题 + 字符数/空状态 + 固定高度编辑器)
│  └─ Response Tab
│     └─ InspectorGrid
│        ├─ HeaderSection (响应 Header 或 Mock Header)
│        └─ BodySection (响应 Body 或 Mock Body)
└─ ActionBar (左侧 Mock 模式控制，右侧 Drop / Forward 或 Send Mock)
```

### 6.3.1 实现文件映射

| 文件 | 职责 |
|------|------|
| `features/breakpoints/breakpoint.store.ts` | Zustand store，管理 pendingHits / activeHitId / rules |
| `features/breakpoints/use-breakpoint-events.ts` | 订阅 `breakpoint-hit` / `breakpoint-released` Tauri 事件的 React hook |
| `features/breakpoints/use-breakpoint-rules.ts` | React Query hooks，调用 `listBreakpointRules` / `setBreakpointRules` |
| `features/rules/use-rule-center.ts` | React Query hooks，管理 Rewrite / Mapping / Script 规则的读取、保存、删除 |
| `features/automation/AutomationChangesPanel.tsx` | Agent 实验 change set 列表、资源快照、验证证据、冲突解释与回滚 / 提升 / 清理操作 |
| `features/automation/use-automation-changes.ts` | change 列表 / 详情查询与 mutation，成功后同时刷新规则、Agent 设置与自动化查询 |
| `features/automation/automation-changes.helpers.ts` | 证据模式分组、日期格式化与快照敏感值再次脱敏 |
| `services/commands/automation.ts` | `list_automation_changes` / `get_automation_change` / `rollback_automation_change` / `promote_automation_change` / `clear_agent_automation` |
| `features/breakpoints/components/BreakpointInterceptPanel.tsx` | 断点拦截面板主组件，含 HeaderEditor、BodyEditor、Mock 编辑器、倒计时 chip |
| `pages/rules/index.tsx` | Rules 页面，规则中心工作台（Tabs + 列表 + 编辑器 + 预览） |
| `components/layout/AppShell.tsx` | 集成 BreakpointInterceptPanel 和状态栏断点计数指示器 |
| `services/events/index.ts` | `onBreakpointHit()` Tauri 事件订阅 |
| `services/commands/index.ts` | `listBreakpointRules` / `resolveBreakpoint` 以及 Rewrite / Map / Throttling 的命令与本地 fallback |

### 6.4 页面状态模型

```ts
type RulesPageState = {
  query: {
    ruleType: "breakpoint" | "rewrite" | "mapping" | "script" | "automation";
    mappingMode?: "local" | "remote" | "dns";
    keyword: string;
  };
  selection: {
    selectedRuleId?: string;
    selectedAutomationChangeId?: string;
  };
  editor: {
    dirty: boolean;
    enabled: boolean;
    priority: number;
  };
  automation: {
    changeLimit: number;
    evidenceExpanded: Record<"offline" | "proxy" | "external", boolean>;
    actionError?: string | null;
  };
  mutation: {
    saving: boolean;
    deleting: boolean;
    rollingBack: boolean;
    promoting: boolean;
    clearingAutomation: boolean;
  };
};
```

**开关语义：** 断点规则行内开关即时生效；Rewrite / Mapping / DNS / Script 列表行的开关也即时保存已保存规则版本，不是 draft 开关。编辑器顶部的 Enabled 仍属于 draft，需保存后才落盘。

**脏检查：** 规则 draft 通过 `useUnsavedChangesGuard` 挂载，切换 tab、切换规则、跳路由、关窗口都要先确认丢弃修改；Collections / Throttling / Settings 相关编辑页使用同一套脏检查约定。

### 6.5 页面事件流 — `断点与规则中心首版已实现`

```text
Rules 页面事件流：
User clicks "Break on All Requests"
-> setBreakpointRules([...existingRules, catchAllRule])
-> rule list refreshes
-> proxy pipeline now intercepts requests matching the rule

断点拦截事件流：
Proxy receives request
-> BreakpointManager.should_break() matches a rule
-> oneshot channel created, proxy task awaits
-> "breakpoint-hit" event emitted to frontend
-> Zustand store adds pending hit
-> countdown chip shows remaining wait time
-> BreakpointInterceptPanel renders with request details
-> User edits headers/body and clicks "Forward"
-> resolveBreakpoint({ action: "forward", modifiedRequestHeaders: [...] })
-> Rust resolves oneshot channel, proxy task resumes with modifications
-> pending hit removed from store
-> if wait window expires or sender drops, "breakpoint-released" event emits and the frontend removes the hit with a warning toast

规则中心事件流：
User switches rule type
-> active workbench changes
-> left rule list + right editor both switch to the selected domain
-> user selects or creates a rule
-> editor loads the draft model
-> preview card updates immediately as the draft changes
-> save command persists the rule
-> list refreshes and keeps the saved rule selected

2026-08 增强（评审 §4.6 / §4.7）：
-> Rewrite Then 区为动作卡片列表：类型 Select + per-action 表单 + 添加/删除/上下移，
   单规则可叠加多个动作（actions[]，rewriteType 派生自 actions[0]）
-> 空表单提交 -> 字段级 helperText 错误（ruleFieldProps），Alert 仅留 saveError + 跨字段组合
-> 行首 Checkbox 多选 -> 顶部批量条（启用/禁用/删除/完成）；删除循环 allSettled + 汇总 toast
-> 拖拽手柄（distance 4）-> computeReorderedPriorities((N-index)*10) -> bulk_update_rules
   -> 乐观 setQueryData 重排，失败回滚
-> Tabs 行右端 Export/Import：导出 downloadTextFile；导入后端 pick_and_read_rules_file
   -> 预览对话框（各类计数 + checkbox）-> 追加合并（全新 uuid、enabled=false）
-> 断点 Forward/Send Mock 前校验编辑过的 JSON body，坏 JSON 阻断
-> Map/DNS/Script/Throttle 编辑器补 matchType 选择器

2026-09 Rewrite 重构：
-> 创建入口收敛：左侧五个类型按钮合并为 New rule 主按钮 + Templates 次按钮，
   动作类型在 Then 卡片内通过类型 Select 切换；空态内直接提供 New rule / Browse templates
-> 新规则自动追加到列表末尾（resolveNewRulePriority 在保存时按当前最低优先级
   - 10 推导，而不是创建时写死：空白新草稿不会立刻变脏，创建后发生的重排也
   不会把新规则卡在中间；Advanced 里手改过则尊重用户值），列表顺序即优先级；
   拖拽为主，Alt+↑/↓ 键盘重排选中规则（moveRuleInOrder），Priority 数值字段
   移入编辑器 Advanced 折叠区
-> 编辑器头部分层：身份行（规则名 / Enabled）+ 吸底操作栏
   （Save 唯一主按钮 + 脏标记圆点（全局唯一一处）+ “...” 溢出菜单承载
   Duplicate / Remove / Keyboard shortcuts）；
   单条删除与批量删除都经确认对话框（批量删除此前无确认）
-> Rule tester 从窄侧栏提升为与 When / Then 同级的整宽卡片；支持
   Pick from sessions（复用 sessions 查询层的最近会话对话框，选中即填充
   Sample URL / Method / Stage 并立即评估）；Stage 下拉增加 Either；
   “规则未启用”“不命中”“命中但永远不会执行”是三种不同的图标、颜色与文案
   （第三种由持续评估的 getInvalidRewriteCombination 折叠进 verdict，
   无效组合警告随 draft 即时显示，不再等到点击 Save）
-> 页面级快捷键：Cmd/Ctrl+S 保存（输入框内也生效）、Cmd/Ctrl+D 复制当前规则、
   方向键在列表行间移动焦点、Alt+↑/↓ 重排；除 Cmd/Ctrl+S 外在输入控件聚焦时不触发；
   可发现性：Save 按钮 Tooltip 显示平台快捷键、溢出菜单含快捷键对话框、
   列表底部有一行重排提示
-> 无效组合警告附带“转到命中阶段”跳转链接，直达需要修改的控件

2026-09 工作台模式推广（Mapping / Scripts 对齐 Rewrite）：
-> 共享组件收敛到 RulesSharedUi：RuleEditorIdentity（身份行 + Advanced Priority）、
   EditorActionBar（editorFooter 固定页脚）、isEditableTarget、emptyActions、
   listControlsHidden（空列表时隐藏表头控件，空态成为唯一行动入口）
-> Map / DNS / Script 面板全部切换到：身份行 + Advanced 折叠 Priority +
   editorFooter（脏标记唯一一处 + Save 主按钮带 ⌘S/Ctrl+S Tooltip +
   “...” 溢出菜单承载 Duplicate / Remove）；新规则保存时由 resolveNewRulePriority
   追加到末尾（创建时只保留中性默认值，所以空白草稿不算未保存）；
   列表不再显示优先级数字 chip（列表顺序即优先级）
-> 过滤态重排：可见行的新顺序先经 applyOrderedIdsWithinList 映射回全量列表
   （隐藏行保持原槽位），再对全量规则重编号，避免隐藏规则被越位
-> Scripts 创建入口收敛：五个平级按钮（New Script Rule / Set Header / Mock Response /
   Extract Data / Import File）合并为 New Script Rule 主按钮 + Templates 次按钮
   （三个模板进对话框画廊）+ Import File 降级为文本按钮
-> 批量删除统一经确认对话框（Map / DNS / Script 此前与 Rewrite 一样直接执行）；
   各面板均支持 Cmd/Ctrl+S 保存与 Alt+↑/↓ 键盘重排（isEditableTarget 守卫）

2026-09 工作台模式补全（Breakpoint 对齐）：
-> 断点规则从“列表 + Add Rule 模态对话框”切换为与其他三个域一致的内联
   master-detail 工作台：RuleEditorIdentity（Enabled 开关）+ RuleSection
   （URL Pattern / Match Type / Methods / Stage）+ editorFooter 固定页脚
   （脏标记 + Save 主按钮 + “...” 溢出菜单承载 Duplicate / Remove）
-> 数据模型不变：BreakpointRule 无 name / priority 字段，因此身份行不渲染
   名称输入与 Advanced 折叠区（RuleEditorIdentity 的 name / advanced 变为可选）；
   持久化仍是整列表 setBreakpointRules，保存为 upsert（已存在则原位替换，
   新规则追加到列表末尾）
-> 匹配语义即排序语义：后端 find_matching_rule_id 按数组顺序首个命中即触发，
   因此保留拖拽 / Alt+↑/↓ 重排（applyOrderedIdsWithinList 在搜索过滤时只重排
   可见行、隐藏行保持原位），无数值 Priority 字段
-> 创建入口：New Breakpoint Rule 主按钮 + 两个快捷全局断点次按钮
   （Break on All Requests / Responses，已有对应阶段 catch-all 时禁用，
   仍即时落盘）；空态内嵌同一组按钮 + listControlsHidden
-> 单条删除保持确认；新增行首 Checkbox 多选与批量条（启用 / 禁用 / 删除 /
   完成），批量删除同样经确认对话框；未保存的新草稿 Remove 直接丢弃不确认
   （与其他域一致）；regex 校验保留为字段级 helperText

2026-10 Agent 临时规则：
-> Rewrite / Map 列表对 `source="agent"` 的行展示 warning 色「Agent」chip 与
   「到期 HH:mm:ss」chip；不渲染行首 Checkbox、拖拽手柄和启停 Switch
-> 选中 Agent 规则后编辑器整体降透明度并禁用指针事件，顶部显示只读说明与
   到期时间；Save 禁用，保存命令入口若被绕过则后端返回 `RULE_READ_ONLY`
-> “...” 溢出菜单仍提供 Duplicate / Remove：复制会去掉 source / expiresAt，
   生成普通持久化规则；删除走现有确认流程并同步删除注册表与 mock Body
-> 列表上方出现 warning Alert「N 条临时 Agent 规则将在到期后自动移除」，
   提供「清除全部 Agent 规则」按钮；点击后必须二次确认，再调用
   `clear_agent_rules` 并刷新 Rewrite / Map 查询
-> `use-agent-control-events` 在 create / remove / clear Agent 规则后刷新规则查询，
   确保 Agent 调用后规则页无需手动重载

2026-11 Agent 实验：
-> Agent 通过 validate / apply 创建 change 后，后端发出 `automation-changed`；
   AppShell 的 `useAutomationEvents` 失效 Rewrite / Map / DNS / Script / Breakpoint /
   Throttle / Agent 设置 / 审计 / automation changes / change detail 查询
-> Automation tab 读取最近 change set（默认 20，最多 50），用户选择后读取完整
   change 详情；选中 change 不因后台刷新丢失，列表更新后仍以 changeId 恢复
-> change 激活前由后端保证运行时已发布，因此详情显示的 `runtimeGeneration` 即
   本次证据对应的 generation；generation 或资源版本变化后旧验证记录只作为历史，
   不得展示成当前资源的已验证结论
-> rollback 携带 `rollbackScopeHash`；成功后 change 变为 reverted，重新读取列表与详情
-> promote 仅对 active persistent change 启用；成功后变为 promoted，回滚按钮禁用
-> clear ephemeral 清理当前 workspace scope 的 Agent 临时资源，不影响用户规则或
   常驻 Agent 资源；成功后刷新所有自动化与规则查询
-> 任何 mutation 失败都在详情内显示错误；`ROLLBACK_CONFLICT` 指引重新读取资源和
   change，不自动重试，也不清空当前草稿或用户搜索条件

## 6.6 Throttling Page — `已实现 P0/P1`

### 6.6.1 页面目标

让用户能够在“快速套预设”“精确调参数”和“只影响目标接口”三条路径之间自由切换，并能从 Session 侧确认弱网是否生效。

### 6.6.2 低保真线框

```text
[Throttling Page]
┌──────────────────────────────────────────────────────────────────────────────┐
│ Runtime Status: on/off · active profile · hits · drops · total delay         │
│ [15 min enable] [Disable]                                                    │
├──────────────────────────────────────────────────────────────────────────────┤
│ [Profiles | Rules]    │ [Editor]                                             │
│                       │                                                      │
│ Profiles              │ Profile Editor                                       │
│ - Fast 4G             │ - Name / Enable after save                           │
│ - Slow 3G             │ - Latency / Packet Loss                              │
│ - Custom A            │ - Download / Upload                                  │
│                       │ - Save / Save & Apply                                │
│ Rules                 │                                                      │
│ - GET api.example     │ Rule Scope Editor                                    │
│ - * checkout *        │ - URL / Host pattern                                 │
│                       │ - Methods / Stage / Priority                         │
│                       │ - Profile / Enabled                                  │
└───────────────────────┴──────────────────────────────────────────────────────┘
```

### 6.6.3 React 组件树

```text
ThrottlingPage
├─ RuntimeStatusBar
│  ├─ ActiveProfileSummary
│  ├─ RuntimeStatsPills
│  ├─ TemporaryEnableButton
│  ├─ DisableButton
│  └─ AgentThrottleEndpointsPanel
├─ Main Split Layout
│  ├─ Left Pane
│  │  ├─ Mode Toggle: Profiles / Rules
│  │  ├─ Profile List
│  │  │  ├─ Preset Profiles
│  │  │  └─ Custom Profiles
│  │  └─ Rule List
│  └─ Right Pane
│     ├─ ProfileEditor
│     └─ RuleScopeEditor
```

### 6.6.4 页面事件流

Agent 接口规则面板通过代理状态取得当前工作区。进入页面、切换工作区、收到 Agent 规则变更或定期刷新时，读取当前工作区的有效规则。单条停止按工作区和规则 ID 提交，批量停止按工作区提交，成功后刷新规则清单与数量。

```text
User clicks a preset
-> preset becomes selected in the left pane
-> editor loads the preset values on the right
-> user can apply it directly, or branch into a custom profile

User creates a custom profile
-> empty draft is created
-> user edits bandwidth / latency / loss
-> validation and preview update immediately
-> save persists the profile
-> save & apply persists then toggles global throttling on with this profile

User creates a targeted throttling rule
-> user starts from Throttling page or Session context menu
-> rule draft receives URL / host / method from the captured session when available
-> user chooses profile, stage, priority, and enabled state
-> save persists the rule
-> matching sessions record Throttling trace entries in Automation tab

**保存失败提示：** Throttling / Rules 编辑器与列表开关路径都要显式展示 mutation error，不允许只靠按钮 loading 结束来表示失败。

User wants to inspect impact
-> Sessions page can filter to throttled sessions
-> Session Automation tab shows request / response throttle traces
-> trace explains profile, optional rule, stage, delay, transfer delay, body size, and dropped outcome
```

## 6.7 Sessions Export Dialog — `已实现`

### 6.7.1 页面目标

在不离开 Sessions 工作台的前提下，让用户快速导出“当前选中 / 当前筛选 / 全部会话”。

### 6.7.2 低保真线框

```text
[Export Sessions Dialog]
┌──────────────────────────────────────────────────────────────────────────────┐
│ Export Sessions                                                             │
├──────────────────────────────────────────────────────────────────────────────┤
│ Scope: [Selected Session] [Filtered Sessions] [All Sessions]                │
│ Format: [Session Snapshot] [HAR] [cURL]                                     │
│ [ ] Include decoded Protobuf results (default off)                          │
│     └ warning shown when on: exported file may contain sensitive content    │
│ Summary: Ready to export N sessions as ...                                  │
│ Feedback / Error                                                            │
├──────────────────────────────────────────────────────────────────────────────┤
│ (Cancel)                                                     (Export / Copy)│
└──────────────────────────────────────────────────────────────────────────────┘
```

### 6.7.3 实现文件映射

| 文件 | 职责 |
|------|------|
| `pages/sessions/index.tsx` | 在 Sessions 页头部提供导出入口，并挂载导出对话框 |
| `features/sessions/components/SessionExportDialog.tsx` | 范围选择、格式选择、导出反馈；**包含解码后的 Protobuf 结果**开关默认关闭，开启时显示敏感内容警告，并把 `decodeSessionProtobuf` 作为批量解码器传入 helper |
| `features/sessions/session-export.helpers.ts` | 生成会话快照 JSON、HAR、cURL bundle；显式开启且存在已确认绑定结果时写入 `_aiproxy.protobuf` 扩展（快照为 `protobuf` 字段），原始 `postData` / `content` 不变；未确认 / 解码失败只写错误占位；批量解码受并发与预算约束，部分结果带 `partial` / `bodyCoverage` / `termination` |

### 6.7.4 页面事件流

桌面 HAR 使用 `services/commands/files.ts` 的分块写入流程。每次打开导出任务都分配独立的取消信号。取消、关闭、卸载均中止未提交的任务并丢弃临时文件，旧任务结束时不会关闭新对话框。最终提交时显示“正在保存…”，此时不可再取消。

```text
User clicks Export in Sessions header
-> dialog opens
-> user chooses scope: selected / filtered / all
-> user chooses format: snapshot / HAR / cURL
-> optional (snapshot/HAR): user explicitly enables "Include decoded Protobuf results"
   -> only completed sessions with confirmed bindings are batch-decoded (bounded concurrency / budget / cancel)
   -> results are attached to `_aiproxy.protobuf` (HAR) or `protobuf` (snapshot) using the default typed projection
   -> failed/over-limit parts carry error placeholders / partial + coverage + termination; original bodies stay unchanged
-> selected scope sessions are resolved into details
-> snapshot or HAR downloads as a file
-> cURL copies to clipboard as a bundle of commands
```
```

## 7. Certificates Page

### 7.1 页面目标

让用户完成 HTTPS 解密前的环境准备和风险理解。手机抓包是一级场景：进入证书页先在本机与手机/模拟器之间选择抓包对象。

### 7.2 低保真线框

```text
[Certificates Page]
┌──────────────────────────────────────────────────────────────────────────────┐
│ 你要抓哪里的流量？                                                            │
│ ┌───────────────────────────────┐ ┌────────────────────────────────────────┐ │
│ │ [电脑] 本机抓包    [待信任] ✓ │ │ [手机] 手机抓包                     ✓  │ │
│ │        浏览器与桌面应用        │ │        真机与模拟器 · 扫码 / USB       │ │
│ └───────────────────────────────┘ └────────────────────────────────────────┘ │
├──────────────────────────────────────────────────────────────────────────────┤
│ (本机抓包面板，默认)                                                          │
│ [Step 1 Certificate Status Card]                                             │
│ [生成证书 已完成] [信任证书 已完成] [就绪 HTTPS 解密可用]                      │
│ [安装证书] [重新生成根证书] [刷新状态] [移除证书]                              │
│ 平台 / 指纹（可复制） / 证书路径（可复制）                                     │
│ ── Remove Confirm Dialog；结果 Alert（success / partial+手动命令 / error）    │
│ [MobileCaptureCallout]（证书已信任后）还要抓手机或模拟器？ [配置手机抓包 →]     │
│ [Step 2 Install & Trust Guide]                                              │
│ 当前平台（Windows / macOS / Linux）+ 步骤；其他平台可展开                      │
│ [Diagnostics]（按需检查证书、adb、hdc 与模拟器环境）                           │
│ [Risk / FAQ]（MITM 设计说明 / 如何恢复 / 证书锁定）                           │
└──────────────────────────────────────────────────────────────────────────────┘

(手机抓包面板，?tab=mobile)
┌──────────────────────────────────────────────────────────────────────────────┐
│ [Step 1: Connect Proxy]              [Step 2: Install Root Certificate]      │
│ Wi-Fi Proxy: 192.168.x.x:8888 [Copy] [QR Code]  Cert URL [Copy]              │
│ Local IP: [192.168.x.x ▾]  Port: 8888                                       │
├──────────────────────────────────────────────────────────────────────────────┤
│ [Step 3: Finish Setup for Device]     [Step 4: Verify Traffic Capture]       │
│ iOS | Android | HarmonyOS tabs        Baseline snapshot + live new sessions  │
│ ┌ Desktop quick actions (active OS)                                        │
│ ├ Manual setup steps (active OS)                                           │
└──────────────────────────────────────────────────────────────────────────────┘
```

### 7.3 React 组件树

```text
CertificatesPage
├─ CaptureTargetSelector（两张整卡可点的选择卡片；value 来自 ?tab=）
│  ├─ 本机抓包卡片（ComputerRounded + 说明 + 证书状态 Chip + 选中勾）
│  └─ 手机抓包卡片（PhoneIphoneRounded + 说明 + 选中勾）
├─ 本机抓包面板（role=tabpanel，默认）
│  ├─ DesktopCertificateTab（Step 1 状态卡 + generate/install/refresh/remove）
│  │  ├─ 进度概览三格（生成证书 / 信任证书 / 就绪）
│  │  ├─ 证书详情（平台 / 指纹复制 / 证书路径复制）
│  │  ├─ ConfirmDialog（移除确认，不可逆 → 不提供「不再确认」）
│  │  └─ RemoveFeedbackAlert（success / partial+manualCommands / error）
│  ├─ MobileCaptureCallout（status.trusted 后出现；点击写入 ?tab=mobile）
│  ├─ PlatformTrustGuide（Step 2；当前平台步骤 + 展开“其他平台”）
│  ├─ DiagnosticsCard（按需运行，位于安装指南之后）
│  └─ CertificateRiskNotes
├─ 手机抓包面板（role=tabpanel，?tab=mobile）
│  └─ MobileSetupTab
│     ├─ Step 1 NetworkInfoPanel（连接代理；Wi-Fi 代理地址主操作 + 复制）
│     ├─ Step 2 QrCodePanel（安装证书；扫码 + 证书地址复制）
│     ├─ Step 3 MobilePlatformSetupCard（单一平台工作区）
│     │  ├─ iOS / Android / HarmonyOS 平台 Tabs（与下方内容联动）
│     │  ├─ 当前平台 QuickActionsPanel（embedded 模式，不嵌套卡片）
│     │  └─ 当前平台手动配置步骤
│     └─ Step 4 MobileTrafficCheckCard（验证抓包链路）
└─ BottomStatusStrip
```

> 抓包对象是页面级一级选择，不再使用小号文字标签页：选中卡片同时具备 `primary.main` 描边、浅色底与勾选图标；切换用 `replace` 写回 URL（手机为 `?tab=mobile`，本机省略 `tab`）并清除 `?panel=`。`?tab=mobile&panel=ios|android|harmony` 深链保持可用：进入手机面板时选中对应平台并滚动到统一的平台配置卡，用户切换平台后清除 `panel`；未指定 `panel` 时默认选中 Android。本机证书已信任时，本机面板显示 `MobileCaptureCallout` 引导到手机抓包。

> 移动端设备扫描（`IosQuickActionsPanel` / `AndroidQuickActionsPanel` / `HarmonyQuickActionsPanel`）为**静默自动探测**：进入面板时立即自动发起设备/模拟器查询。各面板用 `userRefreshed` 标志区分「自动/后台探测」与「用户主动刷新」：探测失败（未安装对应工具链 Xcode simctl / adb / hdc 等）时**静默降级**——只显示中性「点击刷新设备」提示，不弹红色「设备检测失败」，避免打扰未安装工具链或无该平台抓包需求（如纯网页抓包）的用户；只有用户主动点击「刷新」后查询仍失败，才在面板内显示错误。

> 全局 Tools 菜单的「通过 ADB 设置代理 / 清除代理」快捷操作（`adb_set_proxy` / `adb_clear_proxy`）在多台设备连接时弹出设备选择对话框（`AndroidAdbDevicePickerDialog`），选定设备后直接执行对应动作；单设备时直接执行，不弹对话框。证书页内的 `AndroidQuickActionsPanel` 仍保留设备下拉选择。

### 7.4 页面状态模型

```ts
type CertificatesPageState = {
  route: {
    captureTarget: "desktop" | "mobile"; // 来自 ?tab=mobile；缺省 desktop
    mobilePanel?: "ios" | "android" | "harmony"; // ?panel= 深链定位
  };
  query: {
    loadingStatus: boolean;
    loadingLocalIp: boolean;
    loadingProxyStatus: boolean;
  };
  ui: {
    activePlatformTab: "windows" | "macos" | "linux";
    activeMobileGuideTab: "ios" | "android" | "harmony";
    selectedIp?: string; // 多网卡时用户选择的地址，缺省取列表第一个
    removeConfirmOpen: boolean;
    removeFeedback?: { kind: "success" } | { kind: "partial"; failed: TrustRemovalFailure[]; systemProxyError?: string } | { kind: "error"; message: string };
    mobileVerify: { baselineCount: number | null; startedAtMs: number | null };
  };
  mutation: {
    generatingCertificate: boolean;
    refreshingStatus: boolean;
    removingCertificate: boolean;
  };
  data: {
    localIps?: string[];
    proxyPort?: number;
    certDownloadUrl?: string;
  };
};
```

**通知开关：** Settings 页新增 breakpoint system notifications 开关，开启时会 best-effort 请求系统权限；权限被拒绝只静默降级，不打断面板内通知链路。

## 8. Settings Page — `目录导航与搜索已实现`

### 8.1 页面目标

集中管理应用默认设置与代理启动配置，不再提供独立 Workspaces Page。

当前已实现目标：

- 管理代理预设（端口、SSL）
- 配置上游（链式）代理
- 配置逐域名 SSL proxying / blind tunneling 策略
- 在「General」区统一管理语言、主题、界面字体、内容字体与字号偏好
- 管理危险操作确认开关（Clear All Sessions 确认可关闭并在此恢复）
- 支持 `system` 级别的自动解析与持久化
- 通过页面内二级目录在 Proxy Presets、Upstream Proxy、SSL / TLS、Agent Access、AI Model、Appearance & Language、Notifications & Confirmations、Software Updates 与 About 之间切换
- 通过设置搜索定位具体设置项；结果按当前界面语言匹配标签、描述和补充关键词，并支持分区深链 `/settings?section=<sectionId>`

### 8.2 低保真线框

```text
[Settings Page]
┌──────────────────────────────────────────────────────────────────────────────┐
│ [Search settings.................]                                           │
├───────────────┬──────────────────────────────────────────────────────────────┤
│ Directory     │ Title: Settings                                              │
│ Proxy         ├──────────────────────────────────────────────────────────────┤
│ Upstream      │ Active section content                                       │
│ SSL / TLS     │ (Proxy / Upstream / SSL / AI / Appearance / Behavior /       │
│ Agent Access  │  Updates / About)                                            │
│ Appearance    │                                                              │
│ Behavior      │ Search result click => switch section => scroll/highlight    │
│ Updates       │ target row                                                   │
│ About         │                                                              │
└───────────────┴──────────────────────────────────────────────────────────────┘
```

目录状态使用 `section` query 参数表示；`/settings` 默认显示 `proxy`。搜索输入非空时替换目录为结果列表；清空后恢复目录。结果匹配当前语言的标签、描述与静态关键词，不复制第二套用户可见文案。

### 8.3 React 组件树

```text
SettingsPage
├─ SettingsSearchField
├─ SectionDirectory | SearchResultList
├─ SectionHeader
└─ ActiveSettingsSection
   ├─ ProxySettingsSection
   ├─ UpstreamProxySection
   ├─ SslProxyingSection
   ├─ AgentAccessSection
   ├─ AiModelSettingsSection
   ├─ AppearanceSettingsSection
   ├─ BehaviorSettingsSection
   ├─ UpdatesSection
   └─ AboutSection
```
**行组件约定：** `SettingsRow`（label/description 左、控件右，`stacked` 用于 TLS hosts 等宽输入）、`SettingsGroup`（Divider 分隔行列表）、`SettingsFooter`（hint 左、动作右）是 Settings 页统一的行级布局原语，各 Section 内部一律复用，不再手写行布局。

### 8.4 页面状态模型

```ts
type SettingsPageState = {
  navigation: {
    sectionId:
      | "proxy"
      | "upstream"
      | "ssl"
      | "agent"
      | "ai"
      | "appearance"
      | "behavior"
      | "updates"
      | "about";
    searchText: string;
    activeItemId: string | null;
  };
};
```

### 8.4.1 Agent Access Section — `已实现（读取 + 受控操作 + 限时授权 + 自动化实验 · 紧凑版）`

页面目标：

- 以低噪音状态头展示 sidecar、版本与连接状态
- 让用户用统一三态控制会话、Body、WebSocket、控制与自动化能力；高风险能力默认禁止，旧 `manageRules` 不自动迁移
- 让 Agent 在具体动作发生时请求限时授权，并让用户随时查看、撤销或立即收回控制
- 让用户管理 Map Local 批准根目录与两个独立的精确 origin 白名单
- 让用户配置格式识别、稳定哈希和自定义敏感字段
- 为 Codex、Claude Code、Cursor、Google Antigravity、DeepSeek Harness 提供一键连接（写 MCP 配置 + 安装 Skill）与断开
- 提供「验证连接」：真实 MCP 握手、工具调用与逐项检查结果
- 展示仅含元数据的审计日志

组件树：

```text
AgentAccessSection
├─ Step 1 StatusCard
│  ├─ Enable Switch + status label + one-line service summary + version chip
│  ├─ CapabilitySummary (preset chip + read / control / temporary-access tiles)
│  ├─ UnsavedChangesAlert (change count + high-risk count / Review / Discard / Save)
│  └─ Diagnostics (collapsed)
│     ├─ PathValue x5 (sidecar / headless CLI / data directory / config / audit; single-line + tooltip + copy, headless CLI hidden when unavailable)
│     ├─ Headless CLI hint (usage or unavailable message)
│     ├─ Diagnostic hint (diagnose_ai_proxy_issue)
│     ├─ Verify connection
│     └─ CheckList (sidecar / doctor / database / schema / enabled / body / handshake / tools / sessions / clients / controlChannel / controlPermissions)
├─ Step 2 ClientList
│  ├─ BatchUpdateButton（存在“需更新”客户端时显示“一键更新 (N)”）
│  ├─ BatchDisconnectButton（存在已配置或已安装 Skill 的客户端时显示“一键断开 (N)”）
│  ├─ DataFlowNotice
│  ├─ BatchUpdateResult / BatchDisconnectResult（逐客户端结果）
│  ├─ BodyDisabledNotice (已连接且 readBodies 关闭时)
│  ├─ AgentClientRow Codex
│  ├─ AgentClientRow Claude Code
│  ├─ AgentClientRow Cursor
│  ├─ AgentClientRow Google Antigravity
│  └─ AgentClientRow DeepSeek Harness
│     ├─ primary Connect / Update / Reconnect
│     └─ overflow menu (config only / Skill only / manual setup / disconnect)
├─ Step 3 PermissionsCard（权限设置）
│  ├─ Permission preset select (readOnly / fullControl / custom)
│  ├─ Permission matrix (collapsed by default)
│  │  ├─ Batch grant action + confirmation list（展开后显示）
│  │  ├─ Read data (metadata / bodies / WebSocket)
│  │  ├─ Control the desktop (capture / system proxy / certificate)
│  │  ├─ Dangerous operations (delete sessions)
│  │  ├─ Modify requests (replay / temporary rules / proxy verification)
│  │  └─ Agent automation (Agent automation / user automation)
│  │     └─ CapabilityModeSelect per capability: deny / ask / always
│  ├─ Advanced permissions (nested collapse)
│  │  ├─ Raw body access
│  │  ├─ Sensitive-value detection
│  │  ├─ Stable identifier hashing
│  │  ├─ Custom sensitive field names
│  │  └─ Query limits
│  ├─ Conditional automation boundaries
│  │  ├─ Migration hint
│  │  ├─ Approved Map Local roots (only when manageAutomation is on)
│  │  ├─ Proxied verification origins (only when manageProxiedVerification is on)
│  │  └─ Dependency warning when proxy verification is on without manageAutomation
│  └─ Sticky Save / Discard / Review changes
├─ GrantsCard (pending + active grants, refresh + single revoke)
├─ RevokeControlConfirmDialog
├─ RevokeResultCard (residual effects + stop capture / restore proxy / certificates / rules)
├─ AgentAuditTable (collapsed summary by default)
├─ SecurityNote
├─ AgentConnectDialog
│  ├─ target path + backup note
│  ├─ PresetPicker (read-only / full control / custom)
│  └─ data-flow notice
├─ ConfirmDialog (config overwrite)
├─ ConfirmDialog (custom Skill overwrite)
├─ ChangeSummaryDialog (field-level saved → draft diff)
├─ ConfirmDialog (high-risk permission save)
├─ ConfirmDialog (unsaved route leave)
└─ ConfirmDialog (disconnect)

AppShell
└─ AgentGrantApprovalHost (global pending dialog + system notification)
```

关键交互：

1. 顶部启用开关和权限选择器先写入本地草稿；只有 `Save changes` 才持久化。草稿与已保存值不一致时，状态头显示 `Unsaved`，并在状态头展示待保存项数量与高风险项数量；状态头与权限区同时提供审阅更改、保存和放弃。`CapabilitySummary` 始终读取已保存权限，并明确提示未保存更改尚未生效；已保存的接入开关关闭时不展示“可以读取/可以控制”，而是说明 Agent 当前不能读取或控制流量。关闭 `readBodies` 会立即在草稿中关闭 `readRawBodies`。存在未保存更改时离开设置路由必须二次确认。
1.1 可请求临时授权的能力使用同一个 `禁止 / 请求时询问 / 始终允许` 选择器；`readSessions` 没有独立 grant 消费链路，只提供 `禁止 / 始终允许`。`请求时询问` 表示静态权限关闭时可为具体动作弹出限时授权；高风险能力默认禁止，从禁止切到询问或始终允许都必须进入高风险确认。UI 不展示两套独立矩阵，也不提供“完整控制”快捷项。
1.2 设置页的权限预设使用下拉框，始终提供只读分析（默认值）、完全控制、自定义三项；新配置默认“只读分析”。预设行复用标准双栏设置布局，说明在左、下拉框在右，窄屏纵向堆叠，不允许控件嵌入说明文字。首次选择“自定义”复制只读分析；手动修改任一权限后自动切到“自定义”；三项始终可选，不渲染不可选的灰色项；选择其他预设后仍可返回“自定义”，恢复本次编辑中最近一次自定义的权限开关与请求授权策略。预设只填写草稿，不得自动保存。“完全控制”与“批量授权…”都只选择本版可用能力并写入草稿，保存阶段仍执行高风险确认。
2. 「验证连接」位于默认折叠的诊断区。它先运行 `aiproxy-mcp --doctor`，再执行真实 MCP 会话（initialize → tools/list → search_sessions），按 sidecar、诊断、数据库、schema、启用状态、Body 权限、握手、工具数、会话数、客户端连接、控制通道与控制权限逐项展示 ok / warning / error；失败项内联展示 detail，并提供「复制诊断」导出完整 JSON，不使用全局 toast。`sessions` 项同时展示最新会话时间；控制权限全关时只为 warning。
3. 诊断区在路径与验证操作之间展示低噪音说明：可让 Agent 调用 `diagnose_ai_proxy_issue`，获得 AIProxy 自身的状态、白名单脱敏日志摘要、元数据审计错误、可能原因和解决步骤。文案必须说明桌面端需运行，日志受限且不是完整日志导出；不得提供“打开日志目录”“任意文件读取”作为该工具的入口。诊断区同时展示与 AIProxy 可执行文件同目录的 `aiproxy-capture` 路径与复制操作，提示在终端加 `--help` 查看用法、`--data-dir` 使用桌面数据目录之外的独立绝对路径；同目录缺少该文件时隐藏路径与复制操作并显示不可用说明。`AIPROXY_MCP_PATH` 只覆盖 MCP sidecar，不影响该路径。设置搜索关键字 `aiproxy-capture` 命中此项时自动展开诊断区并滚动到该项。
4. 客户端主操作是“连接”，始终先打开 `AgentConnectDialog`：始终提供只读分析（默认值）、完全控制、自定义三项，新配置默认选中只读分析；确认后先保存对应权限，再写 MCP 配置并安装 Skill。模板会给出将授予的权限摘要；连接后仍可在权限分组中调整。首次选择“自定义”复制只读分析；若当前保存的是自定义组合，对话框默认选中「自定义」并保留当前权限与请求授权策略，确保重新连接不会重置部分控制权限。三个选项都精确显示为完整权限组合，匹配不到时显示“自定义”。
5. 目标文件不存在时直接创建；覆盖已有文件前在连接对话框中展示目标路径与备份说明。Skill 命中非 AIProxy 管理的同名文件时再次确认覆盖。
6. 连接流程必须处理部分成功：配置已写入但 Skill 安装失败或用户取消覆盖时，界面明确提示配置已生效、Skill 未完成，并保持该客户端为 `需更新`。
7. 更多菜单提供“仅写入 MCP 配置”“仅安装 Skill”“手动配置”“断开连接”。手动配置展开后展示单行路径、Skill 路径与版本、配置片段与复制操作；路径禁止跨行断词。断开仅在客户端已有配置或 Skill 时出现。
8. 客户端状态基于“aiproxy 条目是否存在 + Skill 内容是否为当前版本”，不使用“配置文件是否存在”判断；状态文案为 `已配置` / `需更新` / `未配置`。手动配置区展示已安装 Skill 版本与内置版本。桌面端启动时自动升级带 AIProxy 管理标记的 Skill，缺失文件不创建、自定义 Skill 不覆盖、安装版本高于内置版本时不降级；升级后由客户端重新加载或重启读取。
9. 断开连接需二次确认：说明将移除的配置路径、将删除的受管 Skill 路径与备份行为；自定义 Skill 保留并提示。移除后状态回到 `未配置`。
10. 客户端列表顶部固定展示数据流向说明：AIProxy 不上传抓包，但 Agent 读取后会把内容发送给对应模型服务商；读取默认保守，控制权限默认关闭。已连接且 Body 关闭时追加 `BodyDisabledNotice`，说明 Agent 无法分析响应体。
10.1 当存在处于 `需更新` 状态的客户端时，客户端卡片头部提供 `一键更新 (N)`。点击后先经过一次批量确认，说明将更新的客户端、配置备份与自定义 Skill 不覆盖；确认后依次写入 MCP 配置并安装或更新受管 Skill，不修改权限设置。完成后逐项展示已更新、已是最新、配置已更新但 Skill 未覆盖/失败、更新失败，并保持自定义 Skill 不被覆盖。
10.2 当存在已写入配置或已安装 Skill 的客户端时，客户端卡片头部提供 `一键断开 (N)`。点击后必须经过确认，说明将移除 aiproxy MCP 配置并删除 AIProxy 管理的 Skill、原配置先备份、自定义 Skill 保留；确认后依次执行并逐项展示已断开、无配置可移除、配置已移除但自定义 Skill 保留/删除失败、断开失败。批量断开不修改其他权限或控制状态。
11. 权限矩阵默认折叠，首屏只展示能力摘要和“查看权限分组”。展开后仅渲染本版可用能力，并按读取数据、控制桌面、危险操作、修改请求、Agent 自动化分组；每组显示风险标签与“已启用/可用总数”；“批量授权…”入口仅在展开权限矩阵后显示。`manageThrottling` 位于控制桌面分组，默认禁止，可通过弱网、限速、丢包等设置关键词定位。`sendRequests` 明确说明会发出真实外部请求，`composeRequests` 明确说明会构造请求并经本地代理发送、可访问任意主机，二者独立授权；`manageRules` 明确说明只创建内存临时规则但仍会影响经过代理的匹配流量；`manageUserAutomation` 使用 error 色并说明可修改用户资源；`manageProxiedVerification` 说明会通过本地代理发出受控请求。预留能力 `exportSnapshots`、`manageScripts`、`manageCrossHostMappings`、`manageGlobalAutomation` 不渲染选择器，也不出现在设置搜索中。开启高风险能力的询问或始终允许状态都必须二次确认；删除类操作、撤销证书信任、非幂等重放、用户资源修改/删除和规则提升仍由 Agent Skill 要求当前对话的明确用户请求。
11.1 新增权限迁移提示必须常驻：升级不会把 `manageRules` 迁移为任何自动化权限，也不会自动勾选新字段。用户必须显式开启并保存 `manageAutomation` 才能使用 8 个自动化工具。
11.2 Map Local 批准根目录最多 10 个，只能通过系统文件夹选择器添加，并且只在 `manageAutomation` 开启时展示；每一项显示单行路径与移除按钮，路径不存在或不是目录时显示 warning，且不会自动删除。代理验证 origin 白名单只在 `manageProxiedVerification` 开启时展示，只接受规范化后的精确 `http` / `https` origin，不支持通配 host。代理验证还需要 `manageAutomation`；缺少时在权限矩阵内显示依赖 warning。
11.3 自动化边界区必须说明首版仅开放 Rewrite 与 Map Local；`offline` / `proxy` / `external` 证据的差异由 Rules 页 Agent 实验展示，Settings 不重复渲染验证结果。
11.4 设置搜索命中具体权限时必须自动展开权限矩阵；命中未脱敏 Body、脱敏策略或查询上限时必须同时展开“高级权限”并滚动到目标项。搜索不得命中隐藏的预留能力。
11.5 保存前可打开字段级变更摘要，逐项展示 `已保存值 → 草稿值`；高风险权限启用项在摘要中使用对应风险标签，保存确认必须列出本次将开启的高风险权限名称。
11.6 待审批授权由 `AppShell` 全局对话框承载，系统通知只负责提醒；用户批准或拒绝后，原 sidecar 调用继续或结束，不能让用户回到聊天再重复“我批准了”。审批卡展示客户端、能力、动作摘要、范围、原因、一次性/15 分钟选项、动作指纹和资源生命周期提示。非幂等动作只显示“允许一次”并展示真实副作用警告。
11.7 `GrantsCard` 展示 pending、approved 与 executing 授权，支持刷新与单条撤销；撤销确认必须说明已执行动作和副作用不会回滚。授权到期只阻止后续调用，不自动清理已有抓包、系统代理、证书或 Agent 资源。
11.8 “立即收回控制”必须二次确认，成功后显示已收回能力、保留读取能力、仍生效的抓包、系统代理、证书和 Agent 资源。有效 Agent 接口弱网规则数按所有工作区汇总，回执开启时继续刷新。用户点击独立的停止入口后清理所有工作区的 Agent 接口弱网规则，其余副作用通过各自的入口处理。撤权操作清除全部临时授权，若清理失败，显示 `grantsCleared=false` 并提示重启。
12. 审计表默认只显示最近调用数量摘要；展开后按时间倒序展示明细，新增动作摘要列与 `agentControl` 写控制标记，刷新时重新读取 JSONL。
13. Cursor 行明确目标为 `~/.cursor/mcp.json`，连接后需重新加载 Cursor 窗口；Claude Code 目标为 `CLAUDE_CONFIG_DIR/.claude.json`（默认 `~/.claude.json`），连接后需重新启动 Claude Code。
14. `AppShell` 订阅 `agent-control-action` 并读取最近 20 条回放缓冲区：按 `eventId` 去重后刷新代理、工作区、证书、Session 与规则查询；删除类动作清除详情缓存；除 `getStatus` 外显示动作成功/失败通知，确保自动拉起后的首个 Agent 动作也可见。
15. `diagnose_ai_proxy_issue` 是只读诊断工具，不需要控制权限，也不触发 `agent-control-action` toast。它在桌面端不可达时返回明确的 `evidenceStatus=unavailable`；桌面端可达但日志不可读时返回 `statusOnly`，UI 文案不得把它描述成“已读取完整日志”。

状态：

```ts
type AgentAccessSectionState = {
  draft: {
    enabled: boolean;
    permissions: AgentAccessPermissions;
    limits: AgentAccessLimits;
    redaction: AgentAccessRedaction;
    automationApprovedRoots: string[];
    proxiedVerificationOrigins: string[];
    automationCrossHostOrigins: string[];
    grantRequestPolicy: AgentGrantRequestPolicyMap;
  };
  grants: {
    items: AgentGrant[];
    pendingCount: number;
    selectedGrant: AgentGrant | null;
  };
  revokeControl: {
    confirmOpen: boolean;
    result: RevokeAgentControlResult | null;
  };
  feedback: {
    area: "client" | "diagnostics" | "permissions" | "settings";
    severity: "success" | "info" | "warning" | "error";
    message: string;
  } | null;
  pendingConfigInstall: {
    info: AgentClientInfo;
    purpose: "config" | "connect";
  } | null;
  pendingSkillOverwrite: {
    info: AgentClientInfo;
    origin: "connect" | "skill";
    configPath?: string;
    backupPath?: string | null;
  } | null;
  diagnosticsOpen: boolean;
  permissionsOpen: boolean;
  advancedOpen: boolean;
  changesOpen: boolean;
  pendingHighRiskSave: SaveInput | null;
  pickingAutomationRoot: boolean;
};
```

## 8.5 Compare Page — `已实现发布硬化版`

Compare Page 是面向 AI 的会话对比工作台，用于回答“这两次请求 / 响应到底差在哪里，以及可能意味着什么”。

```text
[Compare Page]
┌──────────────────────────────────────────────────────────────────────────────┐
│ Compare                                      (Preview AI Payload) (Generate) │
├──────────────────────────────────────────────────────────────────────────────┤
│ Left Session [select........]        Right Session [select........]          │
│ [Include redacted body context in AI payload]                                │
├──────────────────────────────────────────────┬───────────────────────────────┤
│ Diff Workbench                               │ AI Summary                    │
│ ┌ Summary / Query / Headers / Body / Timing ┐│ Configure / Generate / Result │
│ │ added / removed / changed / unchanged      ││                               │
│ │ lazy Body diff / truncation warnings       ││                               │
│ └────────────────────────────────────────────┘│                               │
└──────────────────────────────────────────────┴───────────────────────────────┘
```

| 文件 | 职责 |
|------|------|
| `pages/compare/index.tsx` | ComparePage 主页面，管理会话选择、payload 预览、AI 总结（Markdown 渲染）、Body diff 按需展开和截断提示；Protobuf 类型未确认 / 解码失败时显示告警 |
| `features/session-compare/session-diff.helpers.ts` | 生成 summary / query / headers / body / timing diff；提供 lazy body diff、size guard、binary 状态和截断元数据；对已确认的 Protobuf 解码结果生成可见字段 diff、`omittedFields`、`schemaComparison`、`partial` 与未比较帧，并保持 `includeBodyForAi=false` 时不带入解码值、帧路径或正文派生状态 |
| `features/session-compare/use-session-compare.ts` | 仅对已确认绑定且已完成的 Protobuf 会话复用 Inspector 的 `useProtobufDecodeQuery` 与查询键；有界并发、取消与乱序隔离 |
| `features/session-compare/redaction.helpers.ts` | 对 AI payload 做默认脱敏，并覆盖 Protobuf 新增元信息（类型、描述符摘要、终止状态、schema 差异说明） |
| `services/commands/ai.ts` | AI settings、连接测试、diff 总结命令包装 |
| `pages/compare.test.tsx` | Compare 页面集成测试，覆盖 lazy Body diff、binary body 状态和截断展开 |

Body diff 行为：

- Compare 默认展示 Body 元数据摘要，包括 size、MIME、encoding、text availability 和 truncated 状态。
- 点击 `Compute body diff` 后才计算该 section 的 JSON path diff 或文本行级 diff，避免进入页面时解析大 body 卡顿。
- 单次 Body diff 有字符数 guard；超过 guard 时不计算详细 entries，并显示跳过原因。
- 详细 Body diff entries 有上限；被截断时 section 展示 warning，并通过 `Show all changes` 展开当前已装载 entries。
- 非文本 / binary body 明确显示 `Non-text or binary`，不再误报为未捕获 body。
- **Protobuf / gRPC 对比**（`已实现`）：只消费两侧已完成会话中已确认的类型绑定（`useProtobufDecodeQuery`，未确认候选不参与）；默认走类型感知投影后比较，结果显式区分“可见字段无差异”（`comparison.visibleFieldsEqual`）与完整相等，列出 `omittedFields`，并单独呈现 `schemaComparison`（描述符 SHA-256 / 消息类型 / 描述符集 / RPC 方法）；schema 不同即使投影相同也显示差异，不暗示业务含义相等。任一侧 `bodyCoverage.complete=false`（含 `outputTruncated`、`decodeLimit`、`captureTruncated`、`httpLayerUnresolved`、`decodeErrorFrames`、`unknownFields`、`bodyUnavailable`）时标记 `partial`、给出原因与未比较帧；`bodyUnavailable` 不显示为零帧完整；descriptor 未定义的未知字段按字段号列在 `omittedFields`（`unknownField`），不进入 JSON 也不得被视为完整字段证据。响应 `termination.trust` 非 `valid` 时单独展示状态缺失 / 无效 / 冲突，不显示成功；请求与裸 Protobuf 的 `notApplicable` 不阻止正文覆盖展示。AI 摘要沿用同一默认投影与覆盖标记；`includeBodyForAi` 关闭时预览与实际发送载荷都不含解码值、`frames[i]` 路径或正文派生状态。显式 raw 视图（需授权）才恢复原始字段值、bytes Base64 与真实 map 键，且不进入默认 AI 载荷。

事件流：

```text
Sessions 右键 Set as Compare Base
-> Sessions 右键 Compare with...
-> navigate /compare?left=<base>&right=<current>
-> ComparePage 按需加载两个 Session detail/body
-> Protobuf 会话：仅当两侧已完成且对应方向存在已确认绑定 → 复用 useProtobufDecodeQuery 解码；候选 / 未确认不请求
-> buildSessionDiffPayload(redacted, bodyDiffMode="summary") 生成默认工作台视图
-> Protobuf：payload 附带 coverage / comparison / schemaComparison；partial 或 schema 差异显式呈现
-> 用户展开 Body section 时 buildSessionDiffPayload(redacted, expandedBodySections=...)
-> 用户预览 payload 或手动 Generate Summary 时生成 bounded AI payload（includeBodyForAi 关闭时不含 Protobuf 解码值 / 路径 / 状态文本）
-> summarize_session_diff 返回 AI 总结
```

## 9. Proxy Presets（代理预设）— 已实现

> 原设计为独立 Workspaces Page，已降级为 Settings Page 内的 Proxy Presets section。
> 后端 API 不变（`list_workspaces` 等命令），用户面向概念从"工作区"简化为"代理预设"。

### 9.1 功能目标

保存常用代理启动配置（端口、SSL），支持一键切换。每个预设只携带端口和 SSL 开关，不承诺会话或规则隔离。

### 9.2 实现位置

Settings Page（`pages/settings/index.tsx`）内的 `ProxyPresetsSection` 组件。

### 9.3 实现文件映射

| 层级 | 文件 | 职责 |
| --- | --- | --- |
| 页面 | `pages/settings/index.tsx` — `ProxyPresetsSection` | 预设列表 + 新建/编辑表单 + Apply/Save 操作 |
| Feature Hooks | `features/workspace-manager/use-workspaces.ts` | `useWorkspaces`, `useCreateWorkspace`, `useLoadWorkspace`, `useUpdateWorkspace` |
| 服务层 | `services/commands/index.ts` | `listWorkspaces`, `createWorkspace`, `loadWorkspace`, `updateWorkspace` |
| 共享类型 | `packages/shared-types/src/index.ts` | `Workspace` 类型, `isWorkspace`, `parseWorkspaces` |
| Rust 命令 | `src-tauri/src/commands/mod.rs` | `list_workspaces`, `create_workspace`, `load_workspace`, `update_workspace` |
| Rust 领域 | `src-tauri/src/workspace.rs` | `WorkspaceManager` — 内存中预设 CRUD |
| i18n | `i18n/messages/en.ts`, `zh-CN.ts` | `proxyPresets.*` 文案键 |

### 9.4 页面事件流

| 用户操作 | 触发 | 结果 |
| --- | --- | --- |
| 点击列表中的预设 | `handleSelect(preset)` | 选中该预设，展开编辑区 |
| 点击 "New Preset" | `handleNew()` | 清空表单，进入新建模式 |
| 点击 "Save" (新建) | `createWorkspaceMutation.mutate()` | 调用 Rust `create_workspace` |
| 点击 "Save" (编辑) | `updateWorkspaceMutation.mutate()` | 调用 Rust `update_workspace` |
| 点击 "Apply" | `loadWorkspaceMutation.mutate()` | 切换当前活跃预设 |
| AppShell 底部状态栏预设切换 | `handleWorkspaceSwitch(id)` | 从底部状态栏打开预设列表；若代理运行中则以当前配置重启并切换到目标预设 |

## 9.5 Upstream Proxy（上游代理）— 已实现

### 功能目标

把抓包流量转发给另一个代理，而不是直接连接目标。典型场景：手机把代理指向 AIProxy 做抓包，实际出网由本机的规则代理（Clash / Surge / mitmproxy / Charles）按分流规则完成。

### 实现位置

Settings Page（`pages/settings/index.tsx`）内的独立 `UpstreamProxySection` 组件。

### 关键设计约束

- **统一拨号**：Rust 侧三个出站点（CONNECT 盲转发、HTTP/MITM 转发、WebSocket 上游）共用 `upstream_proxy::dial_target()`，所以四类流量的路由行为完全一致。
- **不回退直连**：上游代理不可用时请求失败。静默绕过会把用户明确要求经由代理的流量泄漏出去。
- **域名交给上游解析**：默认以主机名形式把目标交给代理（SOCKS5 `ATYP=domain` / CONNECT authority），否则 Clash 的域名分流规则无法匹配。存在 DNS 覆盖时覆盖 IP 优先。
- **重启才生效**：配置在代理服务器生命周期内固定；保存时若代理正在运行会自动重启。
- **测试忽略绕行列表**：`test_upstream_proxy` 探测的是代理本身，绕行命中不应被报成「连接成功」。

### 实现文件映射

| 层级 | 文件 | 职责 |
| --- | --- | --- |
| 页面 | `pages/settings/index.tsx` — `UpstreamProxySection` | 配置表单 + 连通性测试 + 保存/重启 |
| Feature Hooks | `features/workspace-manager/use-workspaces.ts` | `useUpdateWorkspace`（`upstreamProxy` 入参） |
| 服务层 | `services/commands/workspaces.ts` | `updateWorkspace`, `testUpstreamProxy`；日志脱敏密码 |
| 共享类型 | `packages/shared-types/src/workspaces.ts` | `UpstreamProxySettings`, `UpstreamProxyProtocol`, `UpstreamProxyProbeResult` 及其校验/解析函数 |
| Rust 命令 | `src-tauri/src/commands/proxy.rs` | `test_upstream_proxy`；`start_proxy` 中解析 workspace 配置 |
| Rust 领域 | `crates/proxy-core/src/upstream_proxy.rs` | 协议握手、绕行匹配、`dial_target`、连通性探测 |
| 存储 | `crates/db/src/workspaces.rs`, `schema.rs` | `workspaces.upstream_proxy` JSON 列；`session_details.via_upstream_proxy` |
| i18n | `i18n/messages/en.ts`, `zh-CN.ts` | `upstreamProxy.*`、`inspector.request.overview.route*` 文案键 |

## 9.6 SSL Proxying（逐域名解密策略）— 已实现

### 功能目标

决定哪些域名的 TLS 需要解密。对标 Charles 的 SSL Proxying Settings。

解决的问题：拦截是全局开关时，使用证书绑定（SSL Pinning）的 App 会拒绝 AIProxy 的证书，而**握手失败会直接断开连接**——结果不是「抓不到这个 App 的包」，而是「这个 App 在开着 AIProxy 时完全不能用」。Charles 默认不解密任何域名，所以不会出现这个问题；把域名排除后走盲转发即可获得同样的效果。

### 实现位置

Settings Page（`pages/settings/index.tsx`）内的独立 `SslProxyingSection` 组件。

### 关键设计约束

- **exclude 优先于 include**：exclude 是 App 出问题时的逃生舱，不能被宽泛的 include 规则击穿。
- **默认保持历史行为**：`includeEnabled` 默认关闭 ⇒ 解密所有未被排除的域名。若默认改为白名单模式，升级后用户会突然什么都抓不到。
- **总开关 + 条目开关**：每个列表一个总开关（`includeEnabled` / `excludeEnabled`），每条规则带独立 `enabled` 开关；关闭的条目保留但不生效。总开关内联在对应列表标题行右侧，与列表紧贴。「只看一个域名」= 打开 include 总开关并只启用该条目，「看全部」= 关闭 include 总开关，全程无需删除/重加规则。**总开关是列表的作用域开关**：关闭时整个列表不生效，因此 UI 必须让条目开关同步进入禁用态（置灰 + `sslProxying.listInactiveHint` 提示 + 列表整体降不透明度），条目 `enabled` 原始取值只作为保存的数据保留，绝不渲染成「貌似生效」的开启态。
- **旧数据迁移与缺字段回退**：升级前保存的 `{ include: string[], exclude: string[] }` 在 Rust 反序列化时自动迁移为条目形式（`includeEnabled = include 非空`、`excludeEnabled = true`、条目均 `enabled`），行为保持不变。新格式若缺少 `excludeEnabled`，必须回退为 `true`；若缺少 `exclude` 列表，必须回退为推荐排除表，禁止因部分/损坏 JSON 静默关闭安全网。
- **「从未配置」≠「两个空列表」**：DB 列为空串时回退到内置推荐排除表，因此已有 workspace 升级后能直接获得保护，而不必手动配置。
- **未解密仍然转发**：被排除的域名走 `tunnel_blind_relay`，与 `ssl_enabled=false` 是同一条代码路径，App 功能不受影响。
- **仅在 `ssl_enabled` 为 true 时生效**：拦截关闭时没有可缩放的范围，此时运行时策略为 `None`。
- **重启才生效**：策略在代理服务器生命周期内固定；保存时若代理正在运行会自动重启。
- **推荐列表单一事实源**：推荐项维护在 `packages/shared-types/src/ssl-proxying-defaults.json`；Rust 通过 `include_str!` 加载，前端 non-Tauri 回退直接导入同一文件，`default_ssl_proxying_exclusions` 命令返回其解析结果。推荐表只收已知会导致 App 或平台流程失败的绑定域名，不使用 `*.googleapis.com` 这类大范围 API 通配来降低噪音。
- **恢复推荐采用合并**：补充缺失推荐项并重新启用已有推荐项，保留用户自定义排除项及其顺序/启用状态，禁止整表覆盖。
- **右键加入 Include 的冲突保护**：若 host 命中启用中的 Exclude（含通配符/CIDR），先提示冲突并中止，不修改 `includeEnabled`、Include 或盲通列表。
- **推荐列表不可用时锁定保存**：从未配置过策略的工作区以推荐列表为草稿底稿；该列表加载失败（或尚未加载完）时保存按钮禁用并给出警示——否则会把空 exclude 列表持久化，静默丢掉对已知绑定证书域名的防护。已配置过的工作区不受影响（草稿来自已存设置）。
- **保存成功的提示不被工作区刷新擦除**：保存后 workspace 缓存失效重取会生成同 id 的新对象，重置草稿与反馈分别依赖不同信号（内容 vs id），成功消息因此保留。
- **握手失败按原因分级**：客户端以证书类 alert 拒绝记为 `debug`（多为证书绑定，无法通过配置解决；措辞不断言绑定——OpenSSL 系栈会把部分链校验失败也映射为 `bad_certificate`），客户端不信任根证书记为 `warn`（用户可修复）。此前两者都会各产生一条 WARN + 一条 ERROR，把真正的问题淹没掉。

### 实现文件映射

| 层级 | 文件 | 职责 |
| --- | --- | --- |
| 页面 | `pages/settings/index.tsx` — `SslProxyingSection` | 总开关 + 条目列表（含每条 Switch/删除/新增）+ 恢复推荐 + 保存/重启 |
| Feature Hooks | `features/workspace-manager/use-workspaces.ts` | `useUpdateWorkspace`（`sslProxying` 入参） |
| 服务层 | `services/commands/workspaces.ts` | `updateWorkspace`, `loadDefaultSslProxyingExclusions` |
| 共享类型 | `packages/shared-types/src/workspaces.ts` | `SslProxyingSettings` / `SslProxyEntry` 及其校验函数；推荐排除项常量 |
| 共享数据 | `packages/shared-types/src/ssl-proxying-defaults.json` | 前后端共用的推荐排除列表单一事实源 |
| 共享匹配 | `packages/shared-types/src/host-pattern.ts` | 前端冲突提示使用的 host pattern 匹配（与 Rust 语义对齐） |
| Rust 命令 | `src-tauri/src/commands/proxy.rs` | `default_ssl_proxying_exclusions`；`start_proxy` 中解析 workspace 策略 |
| Rust 领域 | `crates/proxy-core/src/ssl_proxying.rs` | `should_intercept()`（总开关 + 条目开关判定）、旧格式迁移与缺字段安全回退 |
| Rust 数据 | `crates/proxy-core/src/ssl_proxying_defaults.rs` | 编译期加载共享 JSON 推荐排除表 |
| Rust 领域 | `crates/proxy-core/src/host_pattern.rs` | 域名模式匹配（与上游代理绕行列表共用） |
| Rust 分流 | `crates/proxy-core/src/server.rs` | CONNECT 时按域名决定 MITM 还是盲转发 |
| 存储 | `crates/db/src/workspaces.rs`, `schema.rs` | `workspaces.ssl_proxying` JSON 列 |
| i18n | `i18n/messages/en.ts`, `zh-CN.ts` | `sslProxying.*` 文案键 |

## 10. Collections Page（集合页面）

### 10.1 页面结构

三栏布局：

```text
┌────────────────────────────────────────────────────────────┐
│ CollectionsPage                                             │
│ ┌─────────────┐ ┌──────────────┐ ┌──────────────────────┐ │
│ │ Collection  │ │  Item List   │ │   Item Editor        │ │
│ │   Tree      │ │   Pane       │ │   Pane               │ │
│ │             │ │              │ │                      │ │
│ │ ▸ Auth      │ │ GET Login    │ │ [URL Bar]            │ │
│ │ ▾ User      │ │ POST Create  │ │ [Request Section]    │ │
│ │   ▸ Profile │ │ GET Profile  │ │ [Response Section]   │ │
│ │   ▸ Orders  │ │              │ │                      │ │
│ │             │ │              │ │                      │ │
│ │ [+ New]     │ │ [+ Save]     │ │ [Send] [Save]        │ │
│ │             │ │              │ │                      │ │
│ │ [Env Select │ │              │ │                      │ │
│ │  ⚙ Manage]  │ │              │ │                      │ │
│ └─────────────┘ └──────────────┘ └──────────────────────┘ │
└────────────────────────────────────────────────────────────┘
```

### 10.2 组件树

```text
CollectionsPage
  ├── CollectionTreePane (左栏)
  │   ├── DndContext (PointerSensor 4px / KeyboardSensor + autoScroll)
  │   │   └── CollectionTreeNodeView (递归 folder)
  │   │       └── ItemRow (selected folder 下的请求项)
  │   ├── CreateCollectionDialog
  │   └── EnvironmentSelector + ManageButton
  ├── CollectionItemEditorPane (右栏，仅当 editor.collectionId 时显示)
  │   ├── EditorToolbar (name + save + send)
  │   ├── URLBar (method select + url input)
  │   ├── ComposeRequestSection (复用)
  │   └── ComposeResponseSection (复用)
  ├── EnvironmentManagerDialog (全局弹窗)
  │   ├── Tabs: Environments | Global Variables
  │   ├── EnvironmentList + VariableEditorTable
  │   └── GlobalVariableEditorTable
  └── Snackbar (移动失败提示)
```

### 10.3 状态模型

| 状态 | 类型 | 来源 |
| --- | --- | --- |
| `selectedCollectionId` | `string \| null` | 用户点击树节点 |
| `selectedItemId` | `string \| null` | 用户点击列表行 |
| `activeEnvironmentId` | `string \| null` | localStorage 恢复 + 用户下拉选择 |
| `editor` | Zustand store | `collection-editor.store.ts` |
| `requestTab` / `responseTab` | UI state | 用户切换标签 |
| `manageEnvDialogOpen` | UI state | 用户点击管理按钮 |
| `collapsedFolders` | `Set<string>` | 用户折叠/展开节点；spring-load 也写入 |
| `activeDnd` | `{ kind, id, sourceCollectionId? } \| null` | DnD 拖拽开始/结束 |
| `dropTarget` | `{ overDndId, position } \| null` | onDragOver 计算结果，驱动指示线渲染 |
| `moveError` | `string \| null` | 移动失败时弹出 Snackbar |

### 10.4 页面事件流

| 用户操作 | 触发 | 结果 |
| --- | --- | --- |
| 点击集合树节点 | `setSelectedCollectionId(id)` | 中栏加载该集合的请求列表 |
| 点击列表请求项 | `handleSelectItem(item)` | 右栏加载请求到编辑器 |
| 修改编辑器内容 + 点击 Send | `handleSend()` | 合并环境+全局变量 → `substituteVariables` → `sendComposedRequest` |
| 点击 Save | `handleSave()` | `upsertCollectionItem.mutate()` |
| 点击环境管理 ⚙ | `setManageEnvDialogOpen(true)` | 弹出 EnvironmentManagerDialog |
| 在弹窗中新建环境 | `upsertEnvironment.mutate()` | 环境列表刷新，自动选中新建环境 |
| 在弹窗中修改变量 | `debouncedSave` | 500ms 后自动保存到后端 |
| 在树中拖动节点 | `DndContext.onDragStart/Over/End` | `computeDropIntent` 计算 25/50/25 区域 + cycle check → `useMoveCollection` / `useMoveCollectionItem` 触发乐观更新 + IPC 调用 |
| 拖动悬停在折叠的文件夹中部 ≥500ms | spring-load timer | 自动展开该文件夹（写入 `collapsedFolders`） |

### 10.5 变量替换引擎

发送请求前，按以下优先级合并变量：

1. 全局变量（`api_global_variables`）作为基础层
2. 当前环境变量（`api_environment_variables`）覆盖同名全局变量
3. 对 URL、Headers、Body（raw）、FormData（name/value）、URL-encoded（name/value）执行 `{{key}}` → `value` 替换
4. 未匹配的 `{{key}}` 保持原样

### 10.6 实现文件映射

| 层级 | 文件 | 职责 |
| --- | --- | --- |
| 页面 | `pages/collections/index.tsx` — `CollectionsPage` | 三栏布局 + 状态管理 + DnD orchestration |
| Feature Store | `features/collections/collection-editor.store.ts` | Zustand：编辑器表单状态 |
| Feature Hooks | `features/collections/use-collections.ts` | 集合 React Query hooks（含 `useMoveCollection` 乐观更新） |
| Feature Hooks | `features/collections/use-collection-items.ts` | 请求项 React Query hooks（含 `useMoveCollectionItem` 乐观更新） |
| Feature Hooks | `features/environments/use-environments.ts` | 环境/全局变量 hooks + 替换引擎 |
| Feature Components | `features/collections/components/CollectionTreeNodeView.tsx` | 树节点（含 DnD draggable/droppable + 指示线 + 添加菜单） |
| Feature Components | `features/collections/components/ItemRow.tsx` | 请求项行（含 DnD） |
| Feature Components | `features/collections/components/dnd-helpers.ts` | `computeDropIntent` + `isFolderCycleViolation` 纯函数 |
| Feature Components | `features/environments/components/EnvironmentManagerDialog.tsx` | 环境管理弹窗 |
| Feature Components | `features/environments/components/VariableEditorTable.tsx` | 变量编辑表格（带启用开关） |
| 服务层 | `services/commands/index.ts` | Collection + Environment 命令包装（含 `moveApiCollection` / `moveApiCollectionItem`） |
| 共享类型 | `packages/shared-types/src/index.ts` | `ApiCollection`, `ApiCollectionItem`, `ApiEnvironment`, `ApiEnvironmentVariable`, `ApiGlobalVariable`, `MoveApiCollectionInput`, `MoveApiCollectionItemInput` |
| Rust DB | `crates/db/src/collections.rs` | Collection/Item CRUD + `move_collection` / `move_collection_item`（dense renumber + cycle check） |
| Rust DB | `crates/db/src/environments.rs` | Environment/Variable/Global CRUD |
| Rust 命令 | `src-tauri/src/commands/mod.rs` | `list_api_collections`, `upsert_api_collection`, `delete_api_collection`, `move_api_collection`, `list_api_collection_items`, `upsert_api_collection_item`, `delete_api_collection_item`, `move_api_collection_item`, `save_session_to_collection`, `list_api_environments`, `upsert_api_environment`, `delete_api_environment`, `list_api_environment_variables`, `set_api_environment_variables`, `list_api_global_variables`, `set_api_global_variables`, `batch_execute_collection_items` |
| i18n | `i18n/messages/en.ts`, `zh-CN.ts` | `collectionsPage.*` 文案键 |

## 11. Insights Page — `已实现首版`

### 11.1 页面目标

提供流量统计分析面板，基于已捕获会话的聚合数据展示概览、Host 维度分析、分布图和慢请求排名。

### 11.2 低保真线框

```text
[Insights Page]
┌──────────────────────────────────────────────────────────────────────────────┐
│ Title: Insights                                                               │
├──────────────────────────────────────────────────────────────────────────────┤
│ [Overview Cards]                                                             │
│ ┌─────────────┐ ┌─────────────┐ ┌─────────────┐ ┌─────────────┐            │
│ │ Total       │ │ Avg         │ │ Error       │ │ Total       │            │
│ │ Requests    │ │ Duration    │ │ Rate        │ │ Size        │            │
│ │ 1,234       │ │ 234 ms      │ │ 2.3%        │ │ 12.4 MB     │            │
│ └─────────────┘ └─────────────┘ └─────────────┘ └─────────────┘            │
├──────────────────────────────────────────────────────────────────────────────┤
│ [Host Breakdown Table]                                                       │
│ Host         │ Requests │ Avg (ms) │ P95 (ms) │ Size     │ Errors          │
│ api.exam.com │ 456      │ 123      │ 340      │ 5.2 MB   │ 2               │
│ cdn.exam.com │ 312      │ 45       │ 89       │ 3.1 MB   │ 0               │
│ ...                                                                          │
├──────────────────────────────────────────────────────────────────────────────┤
│ [Distributions]              │ [Slow Requests]                               │
│ Status Codes                 │ 1. GET api.example.com/users  2.3s           │
│ ┌────┐ ┌────┐ ┌────┐       │ 2. POST api.example.com/data 1.8s           │
│ │2xx │ │4xx │ │5xx │       │ 3. GET cdn.example.com/img   1.2s           │
│ │980 │ │ 30 │ │  4 │       │ ...                                           │
│ └────┘ └────┘ └────┘       │                                               │
│ Methods                      │                                               │
│ GET: 800  POST: 300  ...    │                                               │
└──────────────────────────────┴───────────────────────────────────────────────┘
```

### 11.3 React 组件树

```text
InsightsPage
├─ PageHeader (title)
├─ OverviewCardsSection
│  ├─ OverviewCard (Total Requests)
│  ├─ OverviewCard (Avg Duration)
│  ├─ OverviewCard (Error Rate)
│  └─ OverviewCard (Total Size)
├─ HostBreakdownTable
│  ├─ TableHead (Host / Requests / Avg / P95 / Size / Errors)
│  └─ TableBody (HostInsight rows, sortable columns)
├─ Bottom Split Layout
│  ├─ DistributionSection
│  │  ├─ StatusCodeDistribution (chips or mini bars)
│  │  └─ MethodDistribution (chips or mini bars)
│  └─ SlowRequestsSection (仅在有过滤时渲染，见 11.6)
│     └─ SlowRequestList (ranked list with method/host/path/duration)
```

### 11.4 实现文件映射

| 文件 | 职责 |
|------|------|
| `pages/insights/index.tsx` | InsightsPage 主页面，组合概览卡片、Host 表格、分布和慢请求 |
| `features/insights/use-insights-data.tsx` | Insights 状态与操作 hook；读取当前可见会话摘要并聚合 |
| `features/insights/compute-insights.helpers.ts` | 前端聚合、过滤、排序与空结果 |
| `crates/db/src/insights.rs` | `compute_insights()` SQLite 聚合；供 `get_insights` 命令使用，当前页面不调用 |

### 11.5 页面状态模型

```ts
type InsightsPageState = {
  ui: {
    hostSortField: "requestCount" | "avgDurationMs" | "p95DurationMs" | "totalSizeBytes" | "errorCount";
    hostSortOrder: "asc" | "desc";
  };
};
```

### 11.6 页面事件流

```text
User navigates to /insights
-> InsightsPage mounts
-> useInsightsData() reads activeSessionSummaries from Session Store (visible
   HAR imports, in-flight sessions and summaries from failed terminal writes)
-> computeInsightsFromSummaries() computes stats in the frontend (~150ms throttle)
-> OverviewCardsSection renders summary metrics
-> HostBreakdownTable renders per-host breakdown
-> DistributionSection renders status code and method distributions
-> SlowRequestsSection renders slowest requests list (only when a domain/host
   filter is active; with no filter the section is hidden and HostBreakdownTable
   flexes to fill the remaining space with its own scroll + sticky head)

User clicks Export dropdown
-> menu opens with Markdown / JSON options
-> selected export function generates content
-> save_text_file writes to Downloads directory
-> Snackbar confirms export success
```

## 12. 页面与模块映射

按[路由注册](../apps/desktop/src/app/router/index.tsx)查页面。第二列链接实际功能目录，第三列列举可搜索的命令和资源。完整定义见 [API 规范](API_SPEC.md)。

| 页面与路由 | 主要功能目录 | 定位线索 |
| --- | --- | --- |
| [Sessions](../apps/desktop/src/pages/sessions/) `/` | [sessions](../apps/desktop/src/features/sessions/) · [proxy-status](../apps/desktop/src/features/proxy-status/) | `list_sessions`、`list_encrypted_tunnels`、`start_proxy`、`stop_proxy`、`enable_system_proxy`、`disable_system_proxy` |
| [Compose](../apps/desktop/src/pages/compose/) `/compose` | [compose](../apps/desktop/src/features/compose/) | `send_composed_request`，Repeat 由前端编排 |
| [Collections](../apps/desktop/src/pages/collections/) `/collections` | [collections](../apps/desktop/src/features/collections/) · [environments](../apps/desktop/src/features/environments/) | `list_api_collections`、`save_session_to_collection`、`batch_execute_collection_items`。集合与变量的读写分别查 [collections.ts](../apps/desktop/src/services/commands/collections.ts) 和 [environments.ts](../apps/desktop/src/services/commands/environments.ts) |
| [Compare](../apps/desktop/src/pages/compare/) `/compare` | [session-compare](../apps/desktop/src/features/session-compare/) | `get_ai_settings`、`summarize_session_diff`。模型配置查 [AiModelSettingsSection](../apps/desktop/src/pages/settings/sections/AiModelSettingsSection.tsx) |
| [Rules](../apps/desktop/src/pages/rules/) `/rules` | [rules](../apps/desktop/src/features/rules/) · [automation](../apps/desktop/src/features/automation/) | [use-rule-center](../apps/desktop/src/features/rules/use-rule-center.ts) 和各规则面板，运行时拦截另查 [breakpoints](../apps/desktop/src/features/breakpoints/) |
| [Throttling](../apps/desktop/src/pages/throttling/) `/throttling` | [throttling](../apps/desktop/src/features/throttling/) | `list_throttle_profiles`、`set_active_throttle_profile`、`save_throttle_rule` |
| [Certificates](../apps/desktop/src/pages/certificates/) `/certificates` | [certificate-center](../apps/desktop/src/features/certificate-center/) | `get_certificate_status`、`generate_root_certificate`、`get_local_ip` |
| [Settings](../apps/desktop/src/pages/settings/SettingsPage.tsx) `/settings` | [设置分区](../apps/desktop/src/pages/settings/sections/) · [workspace-manager](../apps/desktop/src/features/workspace-manager/) · [agent-access](../apps/desktop/src/features/agent-access/) · [updater](../apps/desktop/src/features/updater/) | `list_workspaces`、`load_workspace`、`test_upstream_proxy`、`get_agent_access_settings`、`save_ai_settings`、`test_ai_connection` |
| [Insights](../apps/desktop/src/pages/insights/) `/insights` | [insights](../apps/desktop/src/features/insights/) | `get_insights` 的前端客户端在 [sessions.ts](../apps/desktop/src/services/commands/sessions.ts) |
| [Docs](../apps/desktop/src/pages/docs/) `/docs` | [docs](../apps/desktop/src/features/docs/) | `docs-manifest.ts` 定义清单，`docs-content.ts` 加载[双语 Markdown](../apps/desktop/user-guides/) |

## 13. 实现建议

- 先按页面蓝图搭稳定的 `layout + feature + shared component` 骨架
- 页面级状态与服务调用放入 `features/*`
- 页面容器只负责拼装，不承载复杂业务逻辑
- 所有分栏页优先实现拖拽宽度记忆和空状态统一策略

## 14. Setup Wizard & Setup Checklist — 首启引导

### 14.1 目标

让首次安装的新用户能走通"生成根证书 → 安装并信任 → 启动代理 → 开启系统代理/手动配置 → 抓到第一条 HTTPS 流量"。完成口径以 `captureReady` 为准(而非仅"证书已信任")。

### 14.2 状态模型(纯函数 `computeSetupProgress`)

派生自 `useCertificateStatus()` + `useProxyStatus()` + 持久化的 `manualProxyAcknowledgedFor`,无新增后端状态源:

```ts
httpsReady        = certGenerated && certTrusted;
manualProxyStillValid = ack.port === proxyStatus.port && ack.workspaceId === activeWorkspaceId;
proxySatisfied    = proxyRunning && (systemProxyOn || manualProxyStillValid);
captureReady      = httpsReady && proxySatisfied;
nextAction        = [certGenerated, certTrusted, proxyRunning, systemProxyOrManual] 中首个未完成项;
```

持久化字段(`app-preferences.store`,key `aiproxy.app-preferences`):`setupWizardCompleted`、`setupWizardDismissedAt`、`manualProxyAcknowledgedFor`(带 port+workspace 上下文,变化即失效)。

### 14.3 门控逻辑(`shouldShowSetupWizard`)

- 弹模态向导 iff `!completed && !dismissedAt && !captureReady`。
- 跳过 → 只写 `dismissedAt`,不再强弹;未完成项改由常驻清单承接。
- 完成 → `captureReady` 为真时写 `completed`。
- 回退(证书被删/代理停)→ `captureReady` 退回 false 时**不**重弹模态,由常驻清单指引自救。
- 常驻清单显示 iff `!captureReady`(与 dismiss/complete 无关)。

### 14.4 组件与文件映射

- 向导:`features/setup-wizard/SetupWizard.tsx`(常驻挂载于 AppShell,自管 open)+ `SetupWizardSteps.tsx`(9 步:欢迎/生成/安装/验证信任轮询/启动代理/SSL 解密/系统代理·手动/首条 HTTPS 流量检测/完成)+ `use-setup-wizard.ts`。
- 常驻清单:`components/shared/SetupChecklistCard.tsx`,挂载于 Sessions 页顶部;主按钮随 `nextAction` 动态化("启动代理"步骤→"启动代理"按钮,调用 `useStartProxy`),端口占用时 inline Alert + "更改端口";「打开设置向导」按钮调用 `resetSetupWizardState`——该 action **只重置** `setupWizardCompleted`/`setupWizardDismissedAt`,**不清** `manualProxyAcknowledgedFor`(手动代理用户的确认必须保留)。
- 端口占用状态:`features/proxy-status/proxy-start.store.ts`(非持久 Zustand),`useStartProxy` 在端口占用失败时写入、成功时清除;`requestOpenPortDialog` 为一次性信号,桥接清单卡(Outlet 外)到 `useProxyLifecycle` 拥有的端口对话框;判断/取值用 `features/proxy-status/proxy-start.helpers.ts`(`isPortInUseError`/`readPortFromError`)。
- 端口占用进程管理:`apps/desktop/src-tauri/src/port_manager/`(跨平台 `#[cfg]`:Unix `lsof`+`kill -9` / Windows `netstat`+`taskkill`,零新依赖),command `get_port_occupant` / `kill_proxy_port_process`(`src-tauri/src/commands/port_manager.rs`);前端 `services/commands/port-manager.ts`。`PortOccupant` / `KillPortProcessInput` / `parsePortOccupant` 契约在 `packages/shared-types/src/proxy.ts`。kill 前 re-verify PID 防 TOCTOU(`PROCESS_CHANGED`)。
- 错误闭环:`components/shared/CertificateErrorGuidance.tsx`(消费 `error-guidance.ts` 分类;`onOpenGuide` 回调由向导航航到 `/docs?doc=certificate-setup&anchor=<错误类锚点>`);routing 步在 Linux 且未满足代理路由时显示 info Alert 预告"仅 GNOME/KDE 支持自动接管,失败请改手动配置"。
- 代理启动默认值:`features/proxy-status/use-proxy-start-defaults.ts`(AppShell 与向导共用)。
- 移动端 preflight:`features/certificate-center/mobile-preflight.helpers.ts`,门控 `MobileSetupTab`。

### 14.5 事件流

- 各步动作调用既有 mutation(`useGenerateRootCertificate`/`useLaunchCertificateInstaller`/`useStartProxy`/`useEnableSystemProxy`),成功推进、失败经 `CertificateErrorGuidance` 渲染页面级指引;指引中的「打开排障指南」按错误类深链到应用内 Docs 页对应锚点(见 §15)。
- 验证信任步轮询 `useCertificateStatus().trusted`(2s);首条流量步复用 `useSessions()` + `session-upsert` 事件检测首条会话。
- 启动代理失败:端口占用经 `proxy-start.store` 汇聚;auto-start 弹端口对话框、清单卡 inline 提示(二者不重复,模态在前、关闭后清单卡承接);其他启动失败 auto-start 走全局 snackbar、引导链路内走页面级 `CertificateErrorGuidance`。
- 结束占用进程并重启:端口对话框(占用场景,标题「解决端口冲突」+ `Divider` 两路径)查 `get_port_occupant` 展示 `进程名 · PID` → MUI 二次确认 → `kill_proxy_port_process`(后端 re-verify PID 防 TOCTOU,失败含 `PROCESS_CHANGED`)→ 用 `retryWhilePortInUse`(`proxy-start.helpers`)带退避重试 `start_proxy`(SIGKILL 异步、端口释放有 race,默认 5 次 × 300ms)→ 成功则关对话框 + `clearPortInUse`;失败关确认窗回端口对话框、走 snackbar 并重查占用者。
- 命令层 `reportCommandFailure` 仅记日志;全局 snackbar 与页面级 Alert 不重复表达(引导链路内以页面级为权威)。

## 15. Docs Page — 应用内文档查看器 `已实现`

入口：Help → AIProxy 文档（macOS 原生菜单与 Windows/Linux 自定义菜单收敛到同一 `case "documentation" → navigate("/docs")`）。文档页不占用左侧主导航，也不提供主视图切换快捷键；设置向导、证书错误指引、快捷键帮助等内部入口仍可直接深链到 `/docs`。把 `apps/desktop/user-guides/` 的用户指南在构建时打包进应用，离线浏览。

### 15.1 页面目标

- 离线提供覆盖主要功能的用户指南，按四组组织（快速上手 / 抓包与检视 / 规则与改写 / 进阶），含证书安装、会话检视、DNS 映射、WebSocket、Protobuf / gRPC 解码、Rewrite、脚本、限速、断点、映射（本地/远程）、集合与环境变量、Compose、Insights、会话对比、设置、Agent 接入等，无需维护独立文档站。
- 文档源单一：`apps/desktop/user-guides/*.md` 是应用内置指南的事实源，经 Vite `@docs` 别名 + `import.meta.glob ?raw` eager 内联进前端 bundle。

### 15.2 低保真线框

```text
┌─────────────────────────────────────────────────┐
│ 📖 文档 / 离线浏览 AIProxy 用户指南             │
├──────────────┬──────────────────────────────────┤
│ 目录          │ <当前指南 Markdown 正文>          │
│ ▸ 快速上手    │ # H1                             │
│ ▾ 抓包与检视  │ 正文 / 列表 / 代码块 / 表格       │
│ ▸ 规则与改写  │                                  │
│ ▸ 进阶        │                                  │
└──────────────┴──────────────────────────────────┘
```

窄屏（`< md`）：左侧目录收起为顶部 `Select`（`ListSubheader` 分组）。

### 15.3 组件树

- `DocsPage`（`pages/docs/index.tsx`）
  - 页面标题区（icon + `docsPage.title` / `docsPage.subtitle`）
  - 窄屏 `FormControl` / `Select`（`ListSubheader` 分组，`flatMap` 扁平 children）
  - 两栏 `Box`（grid `260px minmax(0,1fr)`）
    - 侧栏 `Paper` + `List` / `ListSubheader` / `ListItemButton`
    - 正文 `Paper`（独立 `overflowY: auto`）+ `MarkdownRenderer`（`density="comfortable"`）

### 15.4 文件映射

- 页面：`pages/docs/index.tsx`、`pages/docs/index.test.tsx`
- 文档加载：`features/docs/docs-content.ts`（两个 `import.meta.glob("@docs/{en,zh-CN}/*.md", ?raw, eager)`，各按 basename 归一化 slug，导出 `getDocContent(slug, locale)` 与按 locale 的 slug 列表）
- 元数据清单：`features/docs/docs-manifest.ts`（`slug` / `titleKey` / `group` / `order`，标题与分组走 i18n；正文按 locale 取，两种语言 1:1，由 `docs-navigation.test.ts` 的 bilingual parity 用例锁死）
- 导航纯函数：`features/docs/docs-navigation.ts`（`groupDocsEntries` / `resolveInitialSlug` / `resolveDocLink`）+ `.test.ts`
- 共享渲染：`components/shared/MarkdownRenderer.tsx`（compact / comfortable，链接分派）

### 15.5 状态模型

- `activeSlug`：由 URL `?doc=` 派生，`resolveInitialSlug` 在缺失/未知时回退到清单第一项。
- 锚点深链：`?anchor=<id>`（如设置向导错误指引跳 `/docs?doc=certificate-setup&anchor=port-in-use`）。规范化回填 `?doc=` 时保留 `anchor`；文章渲染后按 `document.getElementById(anchor)` `scrollIntoView`（重试若干动画帧，markdown 虽同步渲染但需等元素进 DOM）；有 anchor 时跳过滚动复位。
- 切换文档：`setSearchParams({ doc: slug })`（同时清掉 anchor）；URL 缺失/无效时用 `replace` 回填规范化 slug。
- 正文滚动复位：`viewportRef.scrollTo({ top: 0 })`（依赖 `activeSlug` + `locale`，切文档或切语言都回到顶部；带 anchor 的深链跳过复位，由锚点滚动接管）。
- 正文按当前 `locale`（来自 `useI18n`）取；`MarkdownRenderer` 用 `key={activeSlug + locale}` 强制 remount，避免切语言时旧标题/锚点残留。

### 15.6 数据流

- 构建期：Vite 把 `apps/desktop/user-guides/{en,zh-CN}/*.md` 作为 raw 字符串内联；`docs-content.ts` 按 locale 分桶、各按 basename 归一化为 `slug → content`，两种语言必须 1:1 同名 slug（parity 测试强制）。
- 运行期：`DocsPage` 据 `activeSlug` + 当前 `locale` 调 `getDocContent(slug, locale)` 取对应语言正文（精确取，不回退），交 `MarkdownRenderer` 渲染；`MarkdownRenderer` 经 `resolveInternalLink`（`DocsPage` 注入 `resolveDocLink`）把 `*.md` 相对引用归一化为 slug → `onInternalLink` 站内切换（按当前 locale 重载）；`http(s)` 经 `onExternalLink`（`@tauri-apps/plugin-opener` 的 `openUrl`）交系统浏览器；`#anchor` 走默认行为。

## Sessions UX Constraints

- The host tree in `Session Explorer` must stay collapsed by default.
- A host group expands only after explicit user interaction on that host row.
- The Inspector must not auto-select and render an arbitrary request while every host group is collapsed.

## 菜单 locale 同步事件流

触发：`useAppPreferencesStore.languagePreference` 变更，或 `system` 偏好下系统语言变化（`navigator.languagechange`）。

```text
languagePreference/locale 变化
  → AppProviders useEffect([languagePreference, locale])
  → setMenuLocale(preference)            // 前端 service，fire-and-forget
  → invoke("set_menu_locale", { preference })
  → menu::apply_locale
      ├─ save_menu_locale(preference)     // 持久化 menu-locale.json
      ├─ rust_i18n::set_locale(resolved)  // 解析 system via sys-locale
      └─ build_menu(app)                  // macOS 重建（t! 读全局 locale）
```

冷启动：`main.rs setup()` → `load_menu_locale()` → `apply_locale`（同上，无需前端参与）。
