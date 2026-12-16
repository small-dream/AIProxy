# 打包与发布指南

本文档聚焦“正式交付”阶段，覆盖：

- 发版前准备
- 各平台打包
- 各平台签名 / 公证建议
- 各平台发布建议

当前仓库的桌面包由 Tauri 生成，核心配置位于 `apps/desktop/src-tauri/tauri.conf.json`。

## 1. 发布前统一检查

每次正式发布前，必须完成以下动作：

1. 更新版本号
2. 新增与 Git tag 同名的双语发布摘要（`docs/releases/v<版本号>.md`）
3. 执行 lint / test / typecheck / Rust tests / API 契约检查
4. 确认 GitHub Actions CI 已通过
5. 在目标平台本机或 Release workflow 中完成一次 `bundle`
6. 手工安装产物验证
7. 验证自动更新与系统代理恢复
8. 再上传到下载站点或 Release 页面

### 版本号需要同步的位置

- `package.json`
- `Cargo.toml`
- `Cargo.lock`
- `apps/desktop/package.json`
- `apps/desktop/src-tauri/tauri.conf.json`

> 说明：`81dfbfdc4fb91459630b8268308596d8cf9b29ce` 这次发版就是按这 5 处一起改的。以后发新版本先把这 5 个地方统一更新，再跑下面的检查和打包，避免版本号不一致导致 Settings 一直误报有新版本。

**版本号取值：** 先 `git fetch --tags` 以**远程**最新 tag 为准，目标版本 = 远程最新发布 tag + 1。本地 clone 可能落后远程（v0.4.6 发布时就出现过：远程已发布该版本而本地 master 无其历史），按本地历史定版本号会撞掉已发布的版本号。动手前用 `git ls-remote --tags origin` 确认目标版本不存在。

### Build Number 与唯一标识

- 桌面端 build script 会在编译时执行 `git rev-list --count HEAD`，并写入 `AIPROXY_BUILD_NUMBER`。
- CI 如需固定构建号，可显式设置环境变量 `AIPROXY_BUILD_NUMBER`；该值必须是纯数字。
- 软件唯一标识使用 `version+buildNumber` 格式，例如 `0.1.0+153`。
- 原生 `About AIProxy` 菜单显示 `0.1.0 (Build 153)`；Settings > About 同时显示 Version、Build Number 和 Version Identifier。
- 每次正式发布前，应确认工作区处于目标 commit，并在构建日志或应用 About 中核对 Build Number。

### 发布前质量命令

```bash
pnpm lint
pnpm test
pnpm typecheck
pnpm check:api-contract
node scripts/build-mcp-sidecar.mjs --profile debug
cargo test --workspace
```

> `pnpm check:api-contract` 会校验 `main.rs` 注册的 Tauri 命令、前端订阅的事件与 `docs/API_SPEC.md` 是否一致；注册新命令时必须同步补文档小节，否则该步骤失败。

> MCP 集成测试会启动本地 sidecar。先构建 debug sidecar，避免测试误用 `target/debug` 中遗留的旧版本。

独立抓包包：三端原生 CI 使用 `cargo build --locked -p aiproxy-capture -p aiproxy-mcp` 和 `python scripts/test-headless-capture.py target/debug` 验证，需要 Python 3 和 OpenSSL 命令行。Windows 的 CI 和发布任务先用 `scripts/resolve-headless-openssl.ps1` 检查 PATH、常见安装目录和 Git for Windows 中的 OpenSSL，将通过 `version` 检查的路径写入 `AIPROXY_TEST_OPENSSL`；也可在本地用 `--openssl` 显式指定。无控制台的 Windows 环境会记录跳过 Ctrl+Break 优雅退出检查，其余冒烟用例继续运行。发布工作流对 release 二进制重复验证，核对两个程序的 `--version` 与 tag 后生成 `aiproxy-headless-<tag>-<平台>-<架构>.zip`，随 Release 发布，不进入桌面自动更新清单。包内含两个可执行文件、托管 Skill 和双语使用指南。解压时保留 Unix 可执行权限。

桌面安装包同样通过 `bundle.externalBin` 附带同版本的 `aiproxy-mcp` 与 `aiproxy-capture`，部署在桌面可执行文件同目录。三端安装包冒烟时确认两个文件都在安装目录中，且 **设置 → Agent 接入 → 诊断信息** 能显示无界面抓包 CLI 路径并提供复制。

如果只想先验证桌面端，也可以执行：

```bash
pnpm --filter @aiproxy/desktop lint
pnpm --filter @aiproxy/desktop test
pnpm --filter @aiproxy/desktop typecheck
```

## 2. 当前仓库的打包行为

当前 `tauri.conf.json` 已开启 bundle，`targets` 为 `all`。updater artifacts（`.sig` 签名、macOS `.app.tar.gz`）默认关闭（`bundle.createUpdaterArtifacts: false`），由 Release workflow 在配置了签名私钥时通过 `AIPROXY_UPDATER_ARTIFACTS` 自动开启。

含义：

- 在 macOS 主机打包时，会生成 macOS 相关 bundle
- 在 Windows 主机打包时，会生成 Windows 相关 bundle
- 在 Linux 主机打包时，会生成 Linux 相关 bundle

注意：

- 当前仓库脚本不支持跨平台打包
- 必须在对应原生宿主机上执行发布构建
- updater artifacts 需要配置 `TAURI_SIGNING_PRIVATE_KEY`；未配置时 Release 仅产出普通安装包（无 `.sig` / `latest.json`，自动更新不可用，发布流程不受阻塞）
- 配置私钥后，Release workflow 自动设置 `AIPROXY_UPDATER_ARTIFACTS=true`，构建产出 updater artifacts 并生成 `latest.json`，无需再改代码
- updater endpoint 固定为 `https://github.com/small-dream/AIProxy/releases/latest/download/latest.json`

统一打包命令：

macOS：

```bash
pnpm desktop:bundle:macos
```

Windows：

```powershell
pnpm desktop:bundle:windows
```

Linux：

```bash
pnpm desktop:bundle:linux
```

## 3. macOS 打包与发布

### 打包产物

常见产物目录：

- `target/release/bundle/macos/AIProxy.app`
- `target/release/bundle/dmg/AIProxy_<version>_<arch>.dmg`

### 发布前建议

- 使用 Apple Developer 证书对 `.app` 与 `.dmg` 进行签名
- 走 Apple notarization 公证
- 公证通过后再对外分发

### 为什么建议签名与公证

如果不做签名 / 公证，用户从浏览器下载后会被 Gatekeeper 拦截：

- 未签名 app 经浏览器下载后会被打上 `com.apple.quarantine` 隔离标记
- 在新版 macOS 上，提示通常是 **“已损坏，无法打开，应移至废纸篓”**（而不是较温和的“无法验证开发者”）
- **“右键 → 打开”对新版 macOS 上的“已损坏”提示无效**，用户必须手动清除隔离属性才能运行：

  ```bash
  xattr -cr /Applications/AIProxy.app
  ```

- 安装摩擦较大，普通用户难以自行解决

### 推荐发布渠道

- GitHub Releases
- 自建官网下载页
- 企业内部分发平台

### App Store 说明

如果未来要上 Mac App Store，通常需要额外处理：

- entitlements
- 沙箱能力
- 签名与提交流程

这部分不是当前仓库默认配置的一部分，建议单独开一条交付线。

Tauri 官方参考：

- https://v2.tauri.app/distribute/
- https://v2.tauri.app/distribute/sign/macos/

## 4. Windows 打包与发布

### 打包产物

常见产物目录：

- `target/release/bundle/msi/`
- `target/release/bundle/nsis/`

最终常见产物：

- `.msi`
- `.exe`

### 发布前建议

- 使用代码签名证书对安装包签名
- 在干净 Windows 机器上做一次安装验证
- 验证 WebView2 运行时是否已满足目标用户环境

### 为什么建议签名

如果不签名，常见问题是：

- SmartScreen 告警更明显
- 企业环境落地阻力较大
- 安装包信任链较弱

### 推荐发布渠道

- GitHub Releases
- 官网下载页
- 企业软件分发平台
- Microsoft Store（如果未来需要单独适配）

Tauri 官方参考：

- https://v2.tauri.app/distribute/
- https://v2.tauri.app/distribute/sign/windows/

## 5. Linux 打包与发布

### 打包产物

常见产物目录：

- `target/release/bundle/appimage/`
- `target/release/bundle/deb/`
- `target/release/bundle/rpm/`

最终常见产物：

- `.AppImage`
- `.deb`
- `.rpm`

### 发布前建议

- 尽量在你要支持的较低版本 Linux 发行版上构建
- 分别验证 Debian/Ubuntu、Fedora/RHEL、Arch 系兼容性
- 如果要做仓库级分发，再补 GPG 签名与仓库元数据

### 推荐发布渠道

- GitHub Releases
- 官网下载页
- `.deb` APT 仓库
- `.rpm` YUM/DNF 仓库
- AppImage 直接下载

### Linux 特别说明

Linux 桌面依赖、GLIBC 版本、WebKitGTK 版本差异都可能影响可运行性，所以 Linux 发版最适合：

- 明确支持的发行版范围
- 明确最低版本
- 每个目标发行版各做一次安装验证

Tauri 官方参考：

- https://v2.tauri.app/distribute/

## 6. 建议的手工发布流程

### macOS

1. 更新版本号
2. 运行 `pnpm lint && pnpm test && pnpm typecheck`
3. 运行 `pnpm desktop:bundle:macos`
4. 安装并验证 `.app` / `.dmg`
5. 完成签名与公证
6. 上传到 GitHub Releases 或官网

### Windows

1. 更新版本号
2. 运行 `pnpm lint && pnpm test && pnpm typecheck`
3. 运行 `pnpm desktop:bundle:windows`
4. 安装并验证 `.msi` / `.exe`
5. 完成代码签名
6. 上传到 GitHub Releases 或官网

### Linux

1. 更新版本号
2. 运行 `pnpm lint && pnpm test && pnpm typecheck`
3. 运行 `pnpm desktop:bundle:linux`
4. 验证 `.AppImage` / `.deb` / `.rpm`
5. 按分发渠道补签名或仓库元数据
6. 上传到 GitHub Releases、官网或软件仓库

## 7. GitHub Release 说明与发布摘要

建议每个版本创建一个 Release，例如：

- `v0.1.0`
- `v0.1.0-test`（预发布验证）

建议上传：

- macOS：`.dmg`
- Windows：`.msi`，如有需要再附 `.exe`
- Linux：`.AppImage`、`.deb`、`.rpm`
- updater artifacts：macOS `.app.tar.gz`、Windows `.msi.sig` / `.exe.sig`、Linux `.AppImage.sig`
- `latest.json`

每个 Release 都必须在 `docs/releases/` 新增一个与 Git tag 同名的双语 Markdown 文件。例如 tag 为 `v0.1.19`，则必须提交 `docs/releases/v0.1.19.md`。完整格式、模板与写作规则见 [`docs/releases/README.md`](releases/README.md)。

发布摘要是 GitHub Release 和应用内更新弹窗共用的唯一用户可见更新内容来源。它只回答“本版本新增或改善了什么”，不应直接罗列 Git 提交。

Release workflow 会基于实际构建结果自动追加“安装与更新 / Install and update”部分：

- Windows、macOS、Linux 对应的安装包格式；
- 是否可使用应用内更新（仅 `latest.json` 成功生成时提示可用）；
- 仅在 macOS 或 Windows 实际未签名时显示对应的风险与操作提示。

不要维护独立的“Signing status”表格，也不要在摘要中硬编码 `unsigned`、自动更新可用性或 macOS Gatekeeper 命令。这些状态由工作流检测，以免发布说明与实际产物不一致。

## 8. GitHub Actions 自动发布

仓库已提供：

- `.github/workflows/ci.yml`：PR 与 `master` push 的质量门禁
- `.github/workflows/release.yml`：`v*` tag 触发的三端打包发布

Release workflow 的默认发布仓库为：

- `small-dream/AIProxy`

updater artifacts 为**条件性开启**：`release.yml` 检测到 `TAURI_SIGNING_PRIVATE_KEY` 已配置时，自动设置 `AIPROXY_UPDATER_ARTIFACTS=true`，`scripts/desktop.mjs` 据此在 `tauri build` 时注入 `--config {"bundle":{"createUpdaterArtifacts":true}}`；未配置时照常发布普通安装包，不会阻塞发版。

正式发布前必须配置：

- `TAURI_SIGNING_PRIVATE_KEY`
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`

注意：`tauri.conf.json` 中的 updater `pubkey`（当前为正式公钥，key id `F5F73F956781BB2C`）必须与正式发布使用的私钥匹配。私钥由发布负责人通过 `cargo tauri signer generate` 生成并妥善保管（建议存入密码管理器），仅将私钥与密码写入 GitHub Secrets，不要提交到仓库。

平台签名 / 公证 Secrets 可按阶段补齐：

- macOS：`APPLE_CERTIFICATE`、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY`、`APPLE_API_ISSUER`、`APPLE_API_KEY_ID`、`APPLE_API_KEY`
- Windows：`WINDOWS_CERTIFICATE`、`WINDOWS_CERTIFICATE_PASSWORD`

如果未配置平台签名证书，Release workflow 仍允许产出未签名安装包。工作流会仅针对受影响的平台追加用户可执行的风险提示；不会生成单独的签名状态表格。

> 注意：`cargo audit` 只在 `ci.yml` 质量门禁中执行，`release.yml` **不跑**。RustSec advisory 数据库滚动更新，新的已披露漏洞会随时让 master CI 变红（与代码改动无关，v0.4.6 / v0.4.7 发布时都遇到）。处理方式是 `cargo update -p <crate> --precise <patched>` 补丁升级、本地测试通过后推送到 `master`，CI 即恢复绿色；`release.yml` 不受影响，无需为此阻塞发布。

## 9. 自动更新验证

每次发布前至少验证：

1. 安装旧版本
2. 发布更高版本到 GitHub Releases
3. 打开 `Settings -> Software Updates`
4. 点击 `Check for Updates`
5. 确认能检测到新版本
6. 点击 `Install & Restart`
7. 确认应用重启后版本已更新

Windows 上应用内更新以静默模式运行：`tauri.conf.json` 的 `plugins.updater.windows.installMode` 为 `quiet`（NSIS `/S /R`），安装器不显示任何界面，安装成功后由安装器重新启动应用。前端 `relaunch()` 在 Windows 上执行不到，不要把它当作重启来源。安装参数由发起更新的旧版本决定，因此修改该配置后必须对下一个版本重新验证。

若 `latest.json` 缺失、签名错误或 updater artifact 不完整，应用应显示失败状态，不应破坏当前安装。

## 10. 系统代理恢复验证

每次正式发布前至少验证：

1. 启动代理并启用系统代理
2. 正常关闭系统代理，确认系统代理恢复且 pending snapshot 被清理
3. 启用系统代理后模拟应用异常退出
4. 重新启动 AIProxy，确认启动时自动恢复系统代理
5. 若恢复失败，确认 `Settings` 中出现恢复警告，并且下次启动仍会重试

## 11. 回滚流程

如果发布后发现阻断问题：

1. 在 GitHub Releases 中将问题版本标记为 pre-release 或撤下下载说明
2. 将 `latest.json` 回滚到上一稳定版本
3. 发布修复版本，例如 `v0.1.1`
4. 在 Release Notes 中说明受影响版本、回滚建议和系统代理手动恢复方式

### 已发布版本需要补充修复（重打 tag）

如果 tag 已推送并触发发布，但随后需要把一个补丁纳入**同一版本**（例如发布后 master CI 才被新的 RustSec advisory 挂红，v0.4.6 / v0.4.7 均按此处理）：

1. 先把补丁提交推送到 `master`，确认 CI 转绿
2. 等当前 release workflow 跑完、GitHub Release 发布完成——**不要在首次构建仍在进行时移动 tag**，两个 run 会竞争发布
3. 本地删除并重建同名 annotated tag 指向含补丁的 commit：`git tag -d vX.Y.Z && git tag -a vX.Y.Z -m "Release vX.Y.Z" <commit>`
4. `git push origin vX.Y.Z --force` 重新触发 release workflow，`softprops/action-gh-release` 会覆盖资产与 `latest.json`（双语发布摘要取自新的 tag 指向的 `docs/releases/vX.Y.Z.md`）
5. 重跑完成后按第 9 节验证 `latest.json` 与各平台包 URL

窗口期说明：重打 tag 期间已自动更新的客户端可能拿到首次构建，两个构建功能等价、只差补丁，可接受；如果补丁本身是行为修复而非安全补丁，也可以选择不重打 tag，让补丁随下一版本发布。

## 12. 当前仓库的已知发布边界

- 当前仓库已经具备本地运行、调试编译、正式 bundle 的能力
- 当前仓库已提供 CI/CD 自动发布工作流
- updater 签名密钥必须由发布负责人生成并注入 GitHub Secrets
- macOS notarization 与 Windows code signing 仍依赖外部开发者账号和证书
