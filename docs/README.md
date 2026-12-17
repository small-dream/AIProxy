# AIProxy 文档索引

开发 AIProxy 时先读[协作规则](../AGENTS.md)。想用 AIProxy 接入 Agent，从应用内的 [Agent 接入指南](../apps/desktop/user-guides/zh-CN/agent-access.md) 开始。

| 我要做什么 | 先看这里 |
| --- | --- |
| 开工、分工或交接 | [协作任务卡](AI_TASK_CARD.md) · [按任务定位代码](ARCHITECTURE.md#12-ai-友好型目录结构) · [并行开发](ENGINEERING_GUIDELINES.md#111-接手与分工) |
| 验证或审查改动 | [任务级验证](ENGINEERING_GUIDELINES.md#112-选择验证范围) · [独立审查](AI_REVIEW.md) · [PR 检查](../CONTRIBUTING.md#pull-request-checks) |
| 了解产品或使用帮助 | [中文介绍](../README.md) · [English](../README.en.md) · [中文指南](../apps/desktop/user-guides/zh-CN/) · [English guides](../apps/desktop/user-guides/en/) |
| 构建、运行、打包或发布 | [构建指南](BUILD_RUN_PACKAGE_GUIDE.md) · [发布指南](RELEASE_GUIDE.md) · [双语发布摘要](releases/README.md) |

## 现行规范

| 关注点 | 维护位置 |
| --- | --- |
| 产品目标与能力边界 | [产品需求](PRD.md) |
| 模块职责、依赖、状态与数据流 | [系统架构](ARCHITECTURE.md) · [架构决策索引](DECISIONS/README.md) |
| Tauri 命令、事件、共享数据与独立抓包 | [API 规范](API_SPEC.md) |
| MCP 与 Agent Access | [工具契约](API_SPEC.md#mcp-stdio-tool-contract) · [接入架构](MCP_AGENT_SKILL_ARCHITECTURE.md) |
| 界面、交互与页面状态 | [UI 规范](UI_GUIDELINES.md) · [页面蓝图](PAGE_BLUEPRINTS.md) · [界面截图](screenshots/) |
| 系统代理与平台差异 | [系统代理](SYSTEM_PROXY.md) |
| 代码质量、测试与文档维护 | [工程规范](ENGINEERING_GUIDELINES.md) |

## 规划与提案

| 要做的决定 | 参考文档 |
| --- | --- |
| 优先服务哪些用户、解决哪些问题、如何验证产品价值 | [产品分析与发展方向](PRODUCT_STRATEGY.md) |
| 2026 年 12 月至 2027 年 5 月每阶段交付什么、如何验收和取舍 | [半年路线图](NEXT_6_MONTH_ROADMAP.md) |
| M1 怎样验证目标手机、定位连接问题、建立三端基线并保存偏好 | [M1 实施方案](M1_IMPLEMENTATION_PLAN.md) |
| 回溯 MCP v4.0 的设计与候选项 | [MCP v4.0 提案](aiproxy-mcp-proposal.md) |

规划中的功能与指标需逐项验收。确认已交付范围时，查对应规范、实现、测试和[发布记录](releases/)。

## 专题实施与历史记录

以下材料用于回溯当时的决定和验收范围。引用时核对文内版本、状态和后续 ADR。

- [Encrypted 域名分组与 Overview](ENCRYPTED_HOST_OVERVIEW_PLAN.md)
- [Agent Access 权限体验](AGENT_ACCESS_PERMISSION_UX_PLAN.md)
- [自动化资源、实验与回滚](MCP_AGENT_AUTOMATION_CONTROL_PLAN.md)
- [大 JSON 字段按需提取](MCP_LARGE_JSON_FIELD_EXTRACTION_PLAN.md)
- [MCP v3.2 Agent 闭环](MCP_AGENT_LOOP_PLAN.md)
- [早期只读 MCP 与 Agent Skill 规划](MCP_AGENT_SKILL_PLAN.md)
- [v0.4.5 代码审查与后续修复记录](CODE_REVIEW_v0.4.5.md)
- [v0.15.0 架构与代码质量审查](CODE_REVIEW_v0.15.0.md)
