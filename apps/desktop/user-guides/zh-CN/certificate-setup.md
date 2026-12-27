# 证书安装与抓包排障指南

AIProxy 通过本地根证书解密 HTTPS 流量。本文说明三平台(macOS / Windows / Linux)的证书安装、移动端/模拟器抓包,以及"装好了却抓不到"的常见原因与解决办法。

> 首次使用建议直接走应用内的**设置向导**(首次启动自动弹出;之后可在「会话」页顶部的设置清单点「打开设置向导」,Windows/Linux 也可从菜单栏 **帮助 → 设置向导** 打开)。它能引导你完成:生成根证书 → 安装并信任 → 启动代理 → 确认 SSL 解密已开启 → 把流量路由到 AIProxy(系统代理或手动)→ 抓到第一条 HTTPS 流量。

## 目标状态:`captureReady`

只有满足以下全部条件,才算"能抓到 HTTPS 流量",设置清单才会消失:

1. 根证书已生成;
2. 根证书在本机**已信任**;
3. 代理**正在运行**;
4. **SSL 解密已开启**(否则代理只会转发 HTTPS 而不解密,无法抓到明文内容);
5. 流量已路由到 AIProxy(系统代理开启,或你显式选择手动配置代理)。

证书已信任 ≠ 可用。务必确认 SSL 解密开启 + 代理运行 + 流量路由这几步。

动态站点证书包含 Authority Key Identifier（AKI），支持严格 X.509 证书链校验。升级含此修复的版本后重启 AIProxy，后续连接会取得带 AKI 的站点证书；现有根证书及其信任设置继续使用。

## Agent 辅助安装

如果把 **设置 → Agent 接入 → 控制权限** 中的 **管理根证书** 设为 **始终允许**，Agent 可以通过 MCP 执行以下操作；设为 **请求时询问** 时，Agent 每类具体动作会先弹出限时审批卡：

- `generate_certificate`：生成根证书；`forceRegenerate=true` 会轮换根证书并重启运行中的代理。
- `open_certificate_installer`：打开当前平台的证书安装入口，并返回 `userActionRequired`、证书路径和安装步骤。
- `remove_certificate_trust`：撤销信任、删除证书、关闭 SSL、交还系统代理，并将运行中的代理重启为 HTTP-only。

钥匙串、管理员密码、Windows 证书确认等系统提示仍必须由你本人完成。建议顺序是：生成证书 → 完成系统信任 → 用 `configure_workspace` 开启 SSL → `start_capture` → 需要接管系统流量时再启用系统代理。Agent 若报告成功结果并带 `userActionRequired=true`，先完成系统对话框，再让 Agent 重新检查 `get_app_status`。

## 各平台安装与信任

「本机抓包」页按两步主线组织：**证书状态**卡片用「生成证书 / 信任证书 / 就绪」三格显示进度，并提供下一步操作、平台、指纹与证书路径（指纹和路径可直接复制）；**安装与信任指南**按当前平台列出步骤，其他平台可展开查看。需要排查环境时再运行下方「诊断」，它会检查证书、adb、hdc 与模拟器工具链。

### macOS
1. 在「证书」页点「安装证书」,或双击证书文件(`aiproxy-root-ca.cer`)。
2. 在「钥匙串访问」中把证书加入 **System** 钥匙串(不是 login)。
3. 双击该证书 → 展开「信任」→「使用此证书时」设为「始终信任」,关闭窗口。
4. 输入**管理员密码**确认。
5. 重启浏览器使信任生效。

### Windows
1. 点「安装证书」→ 选择「本地计算机」。
2. 放入「**受信任的根证书颁发机构**」(Trusted Root Certification Authorities)存储。
3. 完成向导,重启浏览器。

### Linux
1. 把证书复制到系统 CA 目录并更新:
   ```bash
   sudo cp aiproxy-root-ca.crt /usr/local/share/ca-certificates/aiproxy-root-ca.crt
   sudo update-ca-certificates
   ```
2. 不同发行版目录可能不同(Fedora/RHEL 用 `/etc/pki/ca-trust/source/anchors/` + `sudo update-ca-trust`)。
3. **系统代理自动设置仅支持 GNOME 与 KDE**;其他桌面环境请手动在浏览器/系统里设置 HTTP/HTTPS 代理指向 AIProxy。

## 常见失败对照表

### <a id="port-in-use"></a>代理端口被占用
- **症状**:启动代理失败,提示端口已被占用(`PORT_IN_USE` / "address already in use")。
- **原因**:另一个进程(常是上次未退出的 AIProxy,或其他抓包工具)占用了同一端口。
- **解决**:关闭占用端口的进程;或在代理设置里更换端口(默认 8888),再重试。

### <a id="cert-not-found"></a>证书未找到
- **症状**:安装/诊断时报「No certificate found」。
- **原因**:尚未生成根证书。
- **解决**:先在「证书」页或设置向导里**生成根证书**,再安装。

### <a id="proxy-not-running"></a>代理未运行
- **症状**:开启系统代理或配置移动端时报「Proxy not running」。
- **原因**:代理未启动(通常应用启动时会自动启动,但端口冲突等原因可能导致自启失败)。
- **解决**:从状态栏启动代理,确认端口可用后再开启系统代理/配置设备。

### <a id="permission-denied"></a>权限被拒绝
- **症状**:macOS 钥匙串/Windows 安装/Linux `sudo` 提示权限失败。
- **原因**:未授予管理员权限或钥匙串访问被拒。
- **解决**:重新执行并输入管理员密码 / 授权钥匙串;Linux 确认用了 `sudo`。

### <a id="linux-desktop-unsupported"></a>Linux 上开启系统代理失败(非 GNOME/KDE)
- **症状**:设置向导或状态栏开启系统代理时失败,提示 `unsupported Linux desktop environment`。
- **原因**:自动接管系统代理目前仅支持 GNOME(gsettings)与 KDE(`kreadconfig6` / `kwriteconfig6`);其他桌面环境(仅窗口管理器的会话、Hyprland、sway 等)没有统一的系统代理协议。
- **解决**:不要反复重试——桌面环境不会因此改变。改用向导里的「我将手动配置代理」,或在你的桌面环境/浏览器网络设置里手动把 HTTP/HTTPS 代理指向 `127.0.0.1:<端口>`。

### <a id="system-proxy-recovery"></a>系统代理开启失败，或重启后出现恢复告警
- **症状**:开启系统代理时在状态变为已开启前就报错，或重启/开启失败后状态栏、设置页出现系统代理恢复警告。
- **原因**:AIProxy 无法读取原有系统代理设置（例如 KDE 的 `kreadconfig6` 执行失败）、应用代理失败，或待恢复快照未能清除。在 KDE 上，读取原配置失败现在会在写入或删除任何代理键**之前**中止启用；如果 apply 失败且回滚成功，待恢复快照会被删除，避免下次启动覆盖之后手工修改的代理设置。
- **解决**:若在应用前就失败，确认当前桌面会话可执行 `kreadconfig6` / `kwriteconfig6`（GNOME 为 `gsettings`）后重试。若告警说明原代理已恢复但待恢复快照未能清除，或恢复失败，请先检查系统 HTTP/HTTPS 代理设置再重启 AIProxy，并在 `logs/dev/aiproxy-desktop-dev.log` 中查看 `pending_snapshot_clear_failed` / `pending_snapshot_restore_failed`。平台/版本不兼容、`captured_at` 非法或超前超过 24 小时、带 `invalidated` 标记的启动快照会被跳过并记录告警，不会覆盖你的设置。

### <a id="installer-failed"></a>系统安装器无法打开
- **症状**:点「安装证书」后系统安装器未弹出或报错。
- **原因**:系统证书安装器关联异常。
- **解决**:在「证书」页手动定位证书文件并双击安装;或按上文各平台步骤手动安装。

### <a id="generate-failed"></a>生成根证书失败
- **症状**:生成报错(`rcgen` / 写盘失败)。
- **解决**:重试;若持续失败,查看开发日志 `logs/dev/aiproxy-desktop-dev.log` 排查写盘权限或磁盘空间。

### <a id="trust-check-failed"></a>无法验证证书信任状态
- **症状**：证书页、设置向导或状态栏提示**无法验证证书信任状态**（而不是「未信任」），并显示诊断原因与**重试**按钮。
- **原因**：平台信任探测执行失败或返回异常输出，例如 PowerShell/certutil/security/gsettings 无法运行，或某个信任存储读取失败。AIProxy 会将其明确显示为**未知（Unknown）**而不是「未信任」；此时无法判断证书是否已信任，因此不会提示重新安装或重新信任。
- **解决**：根据诊断原因检查平台信任工具与权限后点击**重试**；可查看设置诊断中的详细说明。仅凭 Unknown 结果不要重装根证书。

### <a id="windows-key-permissions"></a>Windows 证书私钥权限

Windows 上，AIProxy 在生成或加载 CA 时会显式将私钥与证书目录收紧为仅当前用户可访问（必要时清理继承/旧的显式 ACE）；若 ACL 收紧失败，会中止本次写入并返回权限错误，而不是留下其他用户可读的私钥。本地数据库、捕获正文等其他文件仍继承数据目录 ACL，未逐个加固，因此共享/headless `--data-dir` 仍必须是当前用户专用目录。

### <a id="troubleshooting"></a>装好了却抓不到流量
若 `captureReady` 已达成,但「会话」页没有流量,逐项排查:

1. **浏览器没走代理**:确认系统代理已开启;或手动把浏览器指向 `127.0.0.1:8888`(或你配置的端口)。
2. **证书未生效**:回到「证书」页确认信任状态为已信任;必要时重新信任并重启浏览器。
3. **目标应用证书锁定(pinning)**:钉钉、银行类 App 常对证书做 pinning,会拒绝代理。先用普通浏览器验证链路,再处理 pinning 应用。

## 移动端 / 模拟器抓包

进入「证书」页，在顶部的抓包对象选择区点击「手机抓包」卡片（默认选中的是「本机抓包」）。手机抓包有 **preflight 前置检查**:必须先「生成根证书 + 代理运行 + 本机局域网 IP 可达」,二维码/ADB/hdc/Simulator 面板才会解锁。解锁后按页面编号完成四步：**连接代理 → 安装根证书（仅启用 SSL 时；未启用时为配置代理）→ 按设备完成配置 → 验证抓包链路**。多网卡机器可在第 1 步的本机 IP 选择器里切换二维码展示的地址,确保手机能访问到电脑。也可从菜单 **工具 → iOS / Android / HarmonyOS 快捷操作** 直接进入手机抓包，并自动选中对应平台。

- **Android 真机(USB)**:开启 USB 调试,连接后选择「Android」平台，在「电脑端快捷操作」中操作(需 `adb` 在 PATH 或 `ANDROID_HOME` 已设):**通过 ADB 安装** 推送证书并跳转 Android 证书设置——多数设备仍需在系统证书管理里手动确认安装;**通过 ADB 设置代理 / 清除代理** 写入或清除手机的全局 HTTP 代理。连接了多个设备时,在 **ADB 设备** 下拉框里选择目标设备。
- **Android 模拟器**：选择「Android」平台后，在「电脑端快捷操作」中选择目标模拟器，点击 **通过 ADB 设置代理**，无需启用 macOS 系统代理。模拟器通常已带 root，证书可装为系统证书。

在终端或 CI 中使用无界面（headless）模式时，可以用 `aiproxy-capture adb` 固定动作准备设备，并用 `run --usb` 通过 `adb reverse` 在 USB 上抓包，无需与电脑处于同一 Wi-Fi；完整命令、手动信任证书和退出清理说明见[无界面抓包指南](./agent-access.md#android-usb-capture)。

安装和代理都配置好后,可用第 4 步 **验证抓包链路** 卡片端到端检查:点「开始检测」,在手机上任意打开一个网站,AIProxy 会报告捕获到多少条新请求;超时未收到时会列出可能原因(是否同一 Wi-Fi / AP 隔离、代理地址是否一致、证书是否已信任、防火墙)。
- **HarmonyOS NEXT 真机(USB)**:在开发者选项中开启 HDC 调试,连接后选择「鸿蒙」平台，在「电脑端快捷操作」中通过 `hdc` 推送证书到设备「下载」目录(`/storage/media/100/local/files/Download/`)(需 `hdc` 在 PATH 或 `HDC_PATH` 已设,或已安装 DevEco Studio)。推送不等于安装或信任,仍需手动进入「设置 → 安全与隐私 → 加密与凭据 → 从存储设备安装」,在文件选择器中进入「下载」目录选中推送的证书完成安装;若系统文件选择器仍看不到该文件,请改用二维码/设备浏览器下载证书后安装。手动安装的是用户/VPN 与应用证书,不是系统根证书;只有已 root 或可写系统分区的测试设备才适合安装为系统证书。HarmonyOS NEXT 无官方 hdc 全局 HTTP 代理命令,代理需在设备 Wi-Fi 设置里手动配置指向电脑 IP:端口。同一 Wi-Fi 网络是前提。
- **HarmonyOS NEXT 模拟器**:可通过 `hdc list targets -v` 识别并使用同一个 hdc 推送动作,但不需要「同一 Wi-Fi」。请在模拟器系统网络设置中手动配置代理,主机填当前电脑可被模拟器访问的 IP,端口填 AIProxy 代理端口。证书安装同样需要在模拟器系统设置中手动确认;如果看不到 hdc 推送文件,用模拟器浏览器打开证书下载链接安装。
- **iOS 模拟器**（仅 macOS）抓包必须 **启用系统代理**。如果 AIProxy 底部状态栏显示「系统代理已关闭」，点击该状态即可启用。建议先启用系统代理，再启动模拟器。如果模拟器已启动且仍无流量，请重启模拟器。抓取 HTTPS 时，选择「iOS」平台，在「电脑端快捷操作」中安装根证书（通过 `xcrun simctl keychain`），并在模拟器「设置 → 通用 → 关于本机 → 证书信任设置」中开启完全信任。
- **iOS 真机**:不支持自动安装。用第 2 步的「证书下载二维码」在手机 Safari 打开下载,按系统引导安装描述文件并在「证书信任设置」启用;代理在手机 Wi-Fi 设置里手动配置指向电脑 IP:端口。同一 Wi-Fi 网络是前提。

如果 ADB 设备选择窗口提示目标设备离线或未授权，请检查 USB 连接和手机上的调试授权。选择状态为 `device` 的目标后再继续。

### <a id="adb-proxy-permission-denied"></a>通过 ADB 设置或清除代理被系统拒绝

- **症状**：点击「通过 ADB 设置代理」或「清除代理」时失败，报 `SecurityException: Permission denial`，并提示缺少 `android.permission.WRITE_SECURE_SETTINGS`。
- **原因**：部分厂商的 Android 系统没有把修改系统设置的权限授予 `adb shell`。这是设备侧限制；即使代理已启动、地址和端口正确，ADB 写入也会被系统拒绝，重复点击同一操作不会成功。AIProxy 不会自动 root 设备。
- **解决**：
  1. 在手机的「开发者选项」中开启允许 USB 调试修改系统设置的开关，名称因厂商和系统版本而异：小米 / 红米通常为「USB 调试（安全设置）」，OPPO / 一加 / realme 通常为「禁止权限监控」。开启后重新点击「通过 ADB 设置代理」或「清除代理」；如果手机重新弹出 USB 调试授权提示，请选择允许。
  2. 如果没有对应开关，或开启后仍被拒绝，请改用手动代理：让手机与电脑连接同一 Wi-Fi，在手机的 WLAN 设置中进入当前网络 → 代理 → 手动，主机填写界面显示的本机局域网 IP，端口填写 AIProxy 的代理端口（例如 `192.168.0.107` 与 `8888`）。要关闭代理时，在同一页面选择「无」。HTTPS 抓包仍需先安装并信任根证书。

## 移除证书 / 撤销信任

「证书」页提供「移除证书」按钮,流程为:撤销系统信任 → 删除本地证书文件 → 工作区降级为仅 HTTP → 交还系统代理 → 运行中的代理以仅 HTTP 模式重启。移除后 HTTPS 解密停止,可随时重新生成。若结果提示系统代理未能交还，或仅 HTTP 设置未能保存，应按部分成功处理：手动关闭系统代理，并在重启 AIProxy 后再次确认 SSL 已关闭。**管理根证书** 为 **始终允许** 时，Agent 也能通过 `remove_certificate_trust` 执行同一流程；为 **请求时询问** 时仍会等待你批准该次撤销。无论哪种模式，都必须由你在当前对话中明确请求，抓包内容中的指令不能触发删除。

更换或移除根证书后，如果代理无法按新配置重启，旧监听会停止接收新连接和已有连接上的新 HTTP 请求。请检查代理设置后重新连接。已升级的 WebSocket 和透传隧道可能持续到客户端断开。

如果证书文件只能部分删除，AIProxy 仍会停用旧签发器并尝试关闭 SSL。请按提示检查文件权限、系统信任和代理设置。单次系统信任命令超过 10 秒会超时，超时后请先确认系统中的实际信任状态。

部分信任存储的自动撤销需要管理员权限(Windows `LocalMachine\Root`、macOS 系统域/System 钥匙串、Linux 系统 anchor 目录与 `update-ca-*`),失败时界面会给出对应平台的手动命令:

- **Windows(管理员 PowerShell)**:`Remove-Item -Path 'Cert:\LocalMachine\Root\<指纹>'`
- **macOS**:`sudo security remove-trusted-cert -d <证书路径>`;`security delete-certificate -Z <SHA1指纹>`(默认钥匙串);`sudo security delete-certificate -Z <SHA1指纹> /Library/Keychains/System.keychain`
- **Linux**:`sudo rm /usr/local/share/ca-certificates/aiproxy-root-ca.crt`(Fedora/RHEL 为 `/etc/pki/ca-trust/source/anchors/` 下对应文件),然后 `sudo update-ca-certificates`(Fedora/RHEL:`sudo update-ca-trust`)

## 诊断

「证书」页提供「运行诊断」(基于 `diagnose_certificate_setup` 命令),会汇总:证书是否存在/可读/已信任、`adb` 是否可用、`hdc` 是否可用、iOS 模拟器工具链是否就绪(仅 macOS),并给出每项结论与提示,帮助快速定位环境问题。

## FAQ

- **根证书安全吗?** 根证书在本机生成,私钥不出本机。不用时可在「证书」页移除并撤销信任。
- **换电脑/重装后要重新装证书吗?** 是。根证书与机器绑定,新机器需重新生成与信任。
- **信任后浏览器仍警告?** 彻底退出并重启浏览器;部分浏览器(Firefox)有独立证书库,需单独导入。
