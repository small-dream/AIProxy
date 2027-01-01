# AIProxy System Proxy Design

## 1. 文档信息

- 产品代号：`AIProxy`
- 文档类型：系统代理设计说明
- 当前阶段：`P0 系统代理闭环 / 实现同步`
- 文档状态：`Living Spec v1.1`
- 关联文档：
  - `docs/ARCHITECTURE.md`
  - `docs/API_SPEC.md`

## 2. 目标

让用户在桌面客户端中一键接管本机系统代理，而不是手动去浏览器或操作系统设置页配置 `127.0.0.1:port`。

## 3. 当前实现状态

### Windows

- 已实现真实系统代理开关
- 已实现原始系统代理快照保存与恢复
- 已在停止代理时自动尝试恢复系统代理
- 已通过 Tauri Command 接入桌面客户端

### macOS

- 已实现真实系统代理开关
- 已实现原始系统代理快照保存与恢复
- 通过 `/usr/sbin/networksetup` 遍历所有网络服务进行代理配置
- 应用失败时自动回滚到快照

### Linux

- 已实现 GNOME 和 KDE 双桌面环境支持
- 自动检测 `XDG_CURRENT_DESKTOP` / `DESKTOP_SESSION` 环境变量判断桌面环境
- GNOME：通过 `gsettings` 操作 `org.gnome.system.proxy` schema
- KDE Plasma：通过 `kwriteconfig6` / `kreadconfig6` 操作 `kioslaverc`
- 已实现原始系统代理快照保存与恢复
- 应用失败时自动回滚到快照（与 Windows / macOS 一致）
- 非 GNOME/KDE 桌面环境返回不支持的错误提示

## 4. 架构位置

系统代理能力位于：

- `apps/desktop/src-tauri/src/system_proxy/mod.rs`
- `apps/desktop/src-tauri/src/system_proxy/windows.rs`
- `apps/desktop/src-tauri/src/system_proxy/macos.rs`
- `apps/desktop/src-tauri/src/system_proxy/linux.rs`
- `apps/desktop/src-tauri/src/system_proxy/kde.rs`（平台中立的 KDE 配置后端与失败语义）

职责分层：

- `commands/mod.rs`：对前端暴露 Tauri Commands
- `bootstrap/mod.rs`：保存系统代理状态与恢复快照
- `system_proxy/*`：封装平台实现细节

## 5. 命令接口

### `enable_system_proxy`

用途：

- 将当前系统代理切换到 AIProxy 当前运行端口

输入：

```ts
type EnableSystemProxyInput = Record<string, never>;
```

输出：

```ts
type EnableSystemProxyOutput = ProxyStatus;
```

约束：

- 必须在本地代理已经启动时调用
- 若首次接管系统代理，需先保存原始系统代理快照
- 启用时将 workspace 的 `system_proxy_enabled` 持久化为 `true`（`disable_system_proxy` 对应写 `false`）
- 生命周期串行化：`start_proxy`、`stop_proxy`、`enable_system_proxy` 统一按 `proxy_op_lock → system_proxy_op_lock` 的顺序取锁，并覆盖整个快照/系统写入/持久化/置位过程；`stop_proxy` 在等待启用完成后重新读取标志，因此不会在启用过程中读到旧 `false` 并关闭监听器。独立 `disable_system_proxy` 只取 `system_proxy_op_lock`（`stop_proxy` 已持 `proxy_op_lock`，不能反向取锁）。
- 失败路径：读取原配置失败（GNOME `gsettings` 或 KDE `kreadconfig6` 启动失败/非零退出）直接中止 enable，不产生快照、不写入也不删除任何系统代理键。首次接管先持久化 pending snapshot 再 apply；apply 失败时尝试回滚，**回滚成功才清理 pending 文件并返回原始错误**；回滚失败会再重试一次 restore，仍失败则保留 pending/内存快照、置位内存标志为已启用并写入 `systemProxyRecoveryWarning` 与结构化日志，供下次启动恢复。apply 失败不会把持久化工作区标志置真。退出清理（`run_heavy_shutdown_cleanup` → `run_proxy_shutdown_cleanup`）同样按 `proxy_op_lock → system_proxy_op_lock` 取锁，与 enable/start/stop/disable 串行；退出时两把锁各自最多等待 5 秒（`SHUTDOWN_LIFECYCLE_LOCK_TIMEOUT`），超时记录 error 后按 best-effort 继续恢复，避免退出永久阻塞。**锁超时后的恢复语义按持有的锁区分**：拿到 `proxy_op_lock`（enable 不可能在跑，因为 enable 全程持有它）则恢复后照常清理 pending；连 `proxy_op_lock` 都超时未拿到时，恢复成功后**保留 pending 快照文件**（`RestoredPendingRetained`）并记 warning——一个挂起的 in-flight enable 可能在此清理之后才把平台命令落盘，若其晚到 apply 胜出，下次启动的 pending 恢复是唯一能回到用户原配置的路径（未发生晚到 apply 时重复恢复同一份设置是幂等的）。退出时的平台 restore 命令本身仍是同步调用、无独立超时。
- 退出/disable 恢复成功但 pending 文件清理失败时：`clear_pending_snapshot` 会尽力写 `invalidated` 标记（平台字段为 `invalidated`）使下次启动跳过旧快照；仍失败时 disable/stop 的返回状态携带 `systemProxyRecoveryWarning`（退出路径写入内存状态并记录 error 日志），提示重启前确认系统代理设置。极端磁盘/权限故障下旧 pending 仍可能残留，属于残余风险。

### 运行中切换端口

启动前先验证 TLS 与上游配置。换端口时先绑定新端口并暂停接收连接，若系统代理已开启，再切换系统配置。成功后关闭旧监听并清理其断点，接好新采集器再开始接收连接。新端口不可用时旧监听继续工作。若系统配置应用失败且平台回滚失败，先重试切换前的快照，再尝试恢复用户接管前的配置。未能恢复时保留恢复信息和警告。

同端口重启必须先释放原监听。重新绑定失败时，如系统代理仍由应用接管，则在系统代理操作锁内尝试恢复原始快照。开启和关闭的偏好成功落库后同步工作区内存副本，界面刷新运行状态和工作区列表。自动启动、手动启动、引导页和换端口均保留工作区的 HTTP/2 配置。

根证书生成和移除使用独立的证书操作锁。平台信任命令每条限时 10 秒，等待命令期间不占用代理启停锁。证书文件与运行时变更、读取重启参数和切换监听使用代理启停锁。文件移除部分失败时仍停用旧签发器，尝试交还系统代理，并将运行中的代理切换为仅 HTTP。重启预检失败时停止旧的解密监听。

旧监听退出时取消仍在等待首个请求头、客户端 TLS 握手或断点的连接。已有的 HTTP/1.1 和 HTTP/2 连接不再接纳新请求。已经转发的请求、已升级的 WebSocket 和透传隧道可能继续到自然结束。

### 前端启动恢复语义

应用启动的 auto-start 只拉起代理监听，**不自动接管系统代理**：仅当 workspace 持久化字段 `systemProxyEnabled === true`（用户此前显式开启过）时才恢复接管（见 `use-proxy-lifecycle.ts`）。全新工作区默认 `false`——新用户在信任根证书之前系统流量不被劫持，由首启向导在证书信任完成后引导开启。`enable/disable_system_proxy` 改写该字段后，前端会失效 `workspaces` 查询缓存，保证下次启动读到最新值。

### 待恢复快照与启动校验

`system_proxy_recovery.rs` 在启动时读取 `pending-system-proxy-snapshot.json`：先校验外层元数据（`schema_version`、`platform`、可解析的 `captured_at`，最多容忍比当前时间超前 24 小时的时钟偏差），再解码平台快照，最后才调用平台 restore。畸形、不兼容、明显未来、`invalidated` 标记或解码失败的记录一律不调用 restore，只设置 `systemProxyRecoveryWarning`/结构化日志。只有成功恢复才清除 pending 文件并标记系统代理已关闭；恢复失败会保留快照与内存状态、设置 warning 以便重试。

数据库打不开（无法打开、迁移失败或 schema 版本过新被拒绝）时，桌面启动会在取得数据目录所有权后、向上返回原数据库错误之前执行独立恢复：它使用与正常启动相同的 `app_data_dir` 下 pending 快照路径和同一套读取/校验/平台 restore/清理逻辑，不创建 `AppState`、不打开或迁移数据库，恢复结果只写结构化日志；恢复成功仍删除快照（删除失败写 `invalidated` 标记），恢复失败保留快照以便下次启动重试。未取得所有权或第二实例不会执行该恢复；正常启动成功时仍只在原有启动恢复入口执行一次。

### `disable_system_proxy`

用途：

- 恢复 AIProxy 接管前的系统代理配置

输入：

```ts
type DisableSystemProxyInput = Record<string, never>;
```

输出：

```ts
type DisableSystemProxyOutput = ProxyStatus;
```

## 6. Windows 实现说明

Windows 当前实现基于：

- 注册表路径：`HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings`
- WinINet 刷新：`InternetSetOptionW`

接管流程：

1. 读取并保存当前 `ProxyEnable`、`ProxyServer`、`ProxyOverride`、`AutoConfigURL`、`AutoDetect`
2. 写入 AIProxy 代理地址，例如 `127.0.0.1:8888`
3. 设置 `ProxyEnable=1`
4. 设置 `ProxyOverride=<local>`
5. 临时关闭 `AutoConfigURL` 与 `AutoDetect`
6. 通知 WinINet 刷新系统代理

恢复流程：

1. 读取 AIProxy 运行时保存的快照
2. 逐项恢复原系统代理配置
3. 通知 WinINet 刷新系统代理

## 7. macOS 实现说明

`apps/desktop/src-tauri/src/system_proxy/macos.rs` 通过 `/usr/sbin/networksetup` 实现：

接管流程：

1. 列出所有活动网络服务
2. 保存每个服务的 HTTP Proxy / HTTPS Proxy / Auto Proxy / Bypass Domains 快照
3. 设置 Web Proxy 和 Secure Web Proxy 到 AIProxy 代理地址
4. 关闭 Auto Proxy Discovery 和 Auto Proxy URL
5. 设置 bypass domains 为 `localhost, 127.0.0.1, ::1`

恢复流程：

1. 逐服务恢复原始代理配置
2. 恢复 Auto Proxy / Bypass Domains

## 8. Linux 实现说明

`apps/desktop/src-tauri/src/system_proxy/linux.rs` 支持 GNOME 和 KDE 两种桌面环境。

桌面环境检测：

- 读取 `XDG_CURRENT_DESKTOP` 和 `DESKTOP_SESSION` 环境变量
- 包含 `gnome`/`ubuntu`/`pop`/`unity` → 使用 gsettings
- 包含 `kde`/`plasma` → 使用 kwriteconfig6
- 其他桌面环境返回不支持的错误

### GNOME (gsettings)

接管流程：

1. 通过 `gsettings get` 保存 `org.gnome.system.proxy` 的 mode、http/https host/port、ignore-hosts
2. 设置 http/https host 和 port 到 AIProxy 代理地址
3. 设置 ignore-hosts 为 `['localhost', '127.0.0.1', '::1']`
4. 设置 mode 为 `'manual'`

恢复流程：

1. 从快照恢复所有 gsettings 键值（mode、http/https 的 host/port、ignore-hosts，以及 ftp/socks/use-same-proxy）
2. 原本为空（`None`）的 host/port 会显式写回空串 / `0`，而不是跳过；否则该协议槽位会残留 AIProxy 地址，关闭系统代理后整机流量仍指向已停止的代理端口

### KDE Plasma (kwriteconfig6)

接管流程：

1. 通过 `kreadconfig6 --default <sentinel>` 读取 `kioslaverc` 中 Proxy Settings 组的 ProxyType、httpProxy、httpsProxy、NoProxyFor，并区分三种结果：退出码 0 且输出 sentinel → 键缺失（`Ok(None)`）；退出码 0 且空输出 → 键存在但值为空（`Ok(Some(""))`）；退出码 0 且其他输出 → 有值。命令启动失败或非零退出 → `Err`，整次捕获立即中止，不 apply、不产生会删除配置的快照
2. 设置 ProxyType=1 (手动代理)
3. 设置 httpProxy 和 httpsProxy 到 AIProxy 代理地址
4. 设置 NoProxyFor

恢复流程：

1. 从快照恢复所有 kioslaverc 键值（含 httpProxy、httpsProxy、NoProxyFor、ProxyType）：捕获到的值写回（空串也写回空串），只有键确实缺失（`None`）才执行 `kwriteconfig6 --delete`；每个键都会尝试恢复并聚合错误
2. 读取失败不会退化成 `None`，因此不会误删用户原有的 `ProxyType`/`httpProxy`/`httpsProxy`/`NoProxyFor`

> 注：`httpsProxy` 在接管时会被改写为代理地址，必须在快照捕获与恢复中成对处理，否则用户关闭系统代理后 httpsProxy 会残留为 AIProxy 地址。

### GNOME 取值归一化

`gsettings_get_optional` 把空串 / `''` 视为「未设置」（`None`）；`gsettings get` 调用失败、或 port/布尔键返回无法解析的值时，**整次快照捕获返回错误**，不会生成「看似合法」的空快照。这样既不会把 GNOME 表达「无代理」的空值误当成有效 host，也不会因一次读取失败而在恢复时清空用户配置。

恢复时 `None` 会写回空串（host）与 `0`（port），确保原本为空的协议槽位也会被清空，不残留 AIProxy 地址。

## 9. 已知限制

- Linux 仅支持 GNOME 和 KDE 桌面环境，其他桌面环境（如 Sway、i3、XFCE）暂不支持
- Linux 系统代理不会设置环境变量 `http_proxy`/`https_proxy`，仅影响桌面应用
- HTTPS 解密链路已接入；系统代理只负责将 HTTP/HTTPS 流量导入 AIProxy，是否解密取决于代理启动模式、根证书生成状态与系统/设备信任状态
- 正常退出/崩溃后启动恢复依赖 pending snapshot；恢复前只校验快照自身元数据，不探测当前系统代理是否仍指向 AIProxy。若用户在异常退出后、重新启动前手工改过系统代理，有效且新鲜的 pending snapshot 仍可能按恢复语义覆盖本次手工设置；时钟回拨超过 24 小时时快照会被拒绝并保留 warning
- 若 pending 文件删除与 `invalidated` 标记写入同时失败（权限/磁盘/杀软锁定等极端故障），旧快照仍可能在下次启动被恢复，仅能通过告警排查

## 10. 开发期排障日志

开发阶段排查系统代理切换失败或“已接管但未见请求”时，优先查看：

- `logs/dev/aiproxy-desktop-dev.log`
- 若仓库日志目录未生成，则查看：`%TEMP%\\aiproxy-dev\\logs\\dev\\aiproxy-desktop-dev.log`

重点事件：

- `desktop.commands event=start_proxy_requested`
- `desktop.commands event=start_proxy_succeeded`
- `desktop.commands event=enable_system_proxy_succeeded`
- `desktop.system_proxy.windows event=snapshot_captured`
- `desktop.system_proxy.windows event=proxy_settings_applied`
- `proxy-core event=listener_started`
- `proxy-core event=connect_received`
- `proxy-core event=connect_mitm_started`
- `proxy-core event=tls_handshake_succeeded`
- `proxy-core event=upstream_request_started`
- `proxy-core event=upstream_request_succeeded`
- `proxy-core event=https_request_forwarded`

说明：

- `logs/dev/aiproxy-desktop-dev.log` 会在每次桌面端启动时自动清空，只保留当前运行日志
- 若证书已信任，主界面会以 HTTPS 解密模式启动代理

若点击 `Enable System Proxy` 后仍无请求，按以下顺序判断：

1. 若没有 `listener_started`，说明代理未真正绑定监听端口
2. 若有 `listener_started` 但没有 `proxy_settings_applied`，说明系统代理接管失败
3. 若访问 `https://` 站点但没有 `connect_received`，说明流量尚未进入代理
4. 若有 `connect_received` 但出现 `connect_tunneling_without_mitm`，说明当前不是 HTTPS 解密模式启动
5. 若有 `connect_mitm_started` 但没有 `tls_handshake_succeeded`，优先查看 `tls_handshake_failed`
6. 若 TLS 成功但没有 `upstream_request_started`，优先排查解密后的请求解析
7. 若出现 `upstream_request_send_failed` 或 `https_upstream_request_failed`，说明请求已进入代理但访问目标站失败

## 11. 下一步建议

1. 在应用退出事件中强制恢复系统代理
2. 增加”恢复系统代理失败”的用户提示和手动恢复说明
3. 持续加强 HTTPS 解密失败诊断与证书状态联动
4. 考虑支持 Linux 环境变量 `http_proxy`/`https_proxy` 设置

## 12. 应用内更新与系统代理

`tauri-plugin-updater` 的 `reqwest` 客户端只读取 `HTTP(S)_PROXY` 环境变量，不会自动沿用系统代理，因此浏览器能经代理快速访问 GitHub 时，应用内更新仍会直连而变得极慢。桌面端在每次检查更新前调用 `get_update_proxy`（实现见 `apps/desktop/src-tauri/src/update_proxy.rs`），把「系统显式代理」作为 `proxy` 传给 updater，使检查与下载走与浏览器相同的线路：

- Windows 读取 `Internet Settings` 的 `ProxyEnable` / `ProxyServer`；macOS 解析 `scutil --proxy`；Linux 读取 `https_proxy` / `http_proxy` 等环境变量。
- 仅接受 HTTP(S) 代理：updater 的 reqwest 未启用 SOCKS 传输，PAC 脚本也无法在进程内求值，两种情况都退回直连。
- 若系统代理就是 AIProxy 自己的监听端口，则不传给 updater：updater 只信任 WebPKI 根证书，AIProxy 动态签发的证书会导致下载失败，绕回自身也没有意义。
- 代理检查失败（含代理不可用或需要认证）时，前端自动回退为直连复查，避免过期代理设置让「检查更新」整体失效。
