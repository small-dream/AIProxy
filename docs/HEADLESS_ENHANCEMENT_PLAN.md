# Headless 增强规划与交付状态

状态日期：2026-12-24。对照 v0.20.0 基线和公开竞品文档。P0-a 与 P0-b 已实现，本文记录交付范围和未验证项。路线图中的 M5 仍负责完整案例、回放和 CI 流程；这里提供不依赖桌面进程的判定底座和受控调试。

## 目标

Headless 不以功能数量追平桌面代理，而是完成两个闭环：

1. **CI 可判定**：一次启动对应一个运行；只读检查已正常结束的运行。至少一项已确认断言且全部必需断言通过才成功，证据缺失、截断或只有草稿不能通过。输出稳定退出码、脱敏 JSON 和 JUnit。
2. **Agent 受控调试**：用户显式开放权限后，Agent 可以在自己启动的隔离 headless 会话中启停抓包、设置会随运行消失的规则并读取证据。默认只读契约不变，MCP 不改变系统代理或系统信任。

## 竞品对照

| 产品 | Headless 形态 | 自动化和调试能力 | 证据判定 | 参考 |
| --- | --- | --- | --- | --- |
| AIProxy | 原生 CLI，三端可用，含 ADB | 默认只读 MCP；运行过滤与受控调试（启动/停止、受限规则）已落地，其余控制见下方 P1 | 运行身份、只读 `verify`、JSON/JUnit 已落地 | [API 契约](./API_SPEC.md#独立抓包-cli-与-mcp-只读契约) |
| Charles | `-headless`，保留代理进程 | Web Interface 可启停录制、限速、开关工具、清空/导出会话；文档通过 HTML 调用，无 Agent 契约 | 导出会话，判定靠外围脚本 | [命令行](https://www.charlesproxy.com/documentation/using-charles/command-line-options/)、[Web Interface](https://www.charlesproxy.com/documentation/using-charles/web-interface/) |
| Reqable | 文档未给出独立无界面运行方式，MCP 依赖已运行的应用 | 上百个 MCP 工具覆盖抓包、规则、脚本、断点、重放、接口测试和集合 | 桌面工作台，不把 CI 判定作为主线 | [MCP 文档](https://reqable.com/zh-CN/docs/mcp) |
| Proxyman | `--headless`，MCP 可自启动 | 全功能 MCP，包括证书、SSL、规则和断点 | 可导出 HAR/会话；无界面访问控制需自行收紧 | [无界面模式](https://proxyman.com/docs/zh-cn/mcp/headless) |
| mitmproxy | 原生 CLI 为主 | 脚本、Map Local/Remote、客户端/服务端重放和流读写 | 用脚本组装 | [介绍](https://docs.mitmproxy.org/stable/)、[功能](https://docs.mitmproxy.org/stable/overview/features/) |
| Whistle | CLI 启停和后台运行 | 规则 DSL、插件和重放 | 以规则和插件为中心 | [命令行](https://github.com/avwo/whistle/blob/master/docs/docs/cli.md) |

Charles 证明无界面抓包有长期需求，但把自动化和判定留给使用方；Reqable 证明 Agent 愿意操作完整工作台，但依赖完整应用。AIProxy 的范围是两者的交集：真正不依赖桌面进程，权限收窄，结论可核对。不复制远程 Web 控制台、接口测试工作台、脚本/插件生态或私有会话格式。

## 三项决定

- 运行归属在请求写入时固定，不按时间范围推断；异常退出不是一个成功运行。
- 观察和实验分开；规则执行后的证据不能冒充未干预的基线。
- 权限只由用户明确给出。Headless 不监听非回环地址，不修改系统代理或信任；MCP 不给自己授权。权限只约束同一用户下工具的正常使用，不是对已取得该用户文件/进程权限的恶意程序的沙箱。

## P0-a：运行、判定和报告（已实现）

- `capture_runs` 保存状态、起止时间、代理地址和停止原因；`capture_run_sessions` 在写入时固定会话归属。新所有者取得目录锁后把遗留活动运行标为 `interrupted`。只有正常停止、排空并写完终态的运行为 `completed`。
- `run` 生成 UUID 或接受 `--run-id`；ready JSON、心跳和 `get_app_status.data.capture.runId` 返回它。MCP `search_sessions` 与 `wait_for_sessions` 增加可选 `runId`，`capabilities.captureRuns` 报告能力。
- `verify` 只读检查 `completed` 运行。支持 `status`、`durationMs` 与 `jsonPath`（`equals`／`exists`），按精确方法、主机、路径和可选出现次数选会话；每个案例必须显式 `confirmed`。无法完整读取或解析的 JSON 正文不能通过。
- 退出码 0/1/2/3 分别对应通过、断言失败或证据不足、输入错误、运行/读取/报告错误。报告写入指定目录，默认不复制响应字符串或对象。它不读取原文给 Agent，不启动代理，不发请求，也不执行规则。

验证记录见交付任务的实际测试输出：数据库与 CLI 单测、MCP 库测试通过；本机 Windows 已验证启动代理、抓取合成 JSON、正常停止、通过检查、失败退出与缺失运行退出，以及 MCP 启停和临时响应头规则的创建、生效、删除与停止。三端 CI 和 macOS / Linux 实际运行尚未执行。

尚未包含：HAR 导出、描述符供给、上游代理或跨平台实际运行证据。

## P0-b：受控 Agent 调试（生命周期与受限规则已实现）

终端可用 `agent-access enable --control` 明确开放 `controlCapture`，MCP 只能读取该目录配置；默认只读。已实现两个生命周期工具：

- `headless_start` 启动由当前 MCP 进程拥有的隔离运行；无 CA 时只生成到数据目录，从不安装信任。`headless_stop` 只停止自己拥有的运行并等待排空，不与终端运行形成竞争。

运行由 MCP 通过同版本子进程和标准输入输出管道拥有，不新增网络监听或共享守护进程。CLI 已拥有的运行不被接管；MCP 退出关闭管道，子进程按正常停止路径排空。`agent-access enable --rules` 开放 `manageRules` 后，可以创建、列出、删除本次运行的响应头改写、响应正文替换和本地文件映射规则；规则只在运行内存中，TTL 到期由抓包子进程移除，结束或崩溃后不保留。规则文件只位于该独立目录，工具在子进程确认应用后才成功。

仍不开放断点、脚本、任意重发、系统代理、证书安装、清历史或删会话。`verify` 遇到 `rewrite_runs` 或 `map_runs` 中有痕迹的会话会判为证据不足（`RULE_INTERVENTION`），不能充当无规则干预的干净基线。

## P1：后续顺序

1. 按运行导出 HAR，复用桌面脱敏；默认脱敏，原始导出显式选择。
2. 向独立目录导入 `.pb`／`.protoset`，支持只读 gRPC 解码；不做 `.proto` 编译。
3. 上游 HTTP(S) 代理与绕行列表，凭据只从环境读取。
4. 有独立授权的受控发送与重放；区分离线重放和经代理发送。

脚本与插件、断点、透明/反向/SOCKS 代理、HTTP/3、共享守护进程、远程控制、API 测试工作台不在本期。它们扩大权限和生命周期范围，也不是上述闭环的前提。
