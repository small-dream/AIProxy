# 桌面前端

补充[根规则](../../../AGENTS.md)，适用于 `apps/desktop/src/`。路径相对于本目录。

## 从页面找到功能

- 从 [React Router 路由](app/router/index.tsx) 定位 `pages/`，再查[页面与功能目录映射](../../../docs/PAGE_BLUEPRINTS.md#12-页面与模块映射)。页面编排布局，`features/<domain>/` 放业务组件、流程 hook 和纯计算 helper。
- 例如修改 Agent 权限，先看 [Settings 入口](pages/settings/sections/AgentAccessSection.tsx) 和 [现有权限逻辑及测试](features/agent-access/)。复用已有的草稿、策略和权限转换，避免在大页面里再写一份。
- 复用 MUI、`components/` 和现有主题，优先使用 `@/` 导入。跨功能共享的原语归入共享层，避免直接依赖另一个 feature 的内部实现。[依赖规则](../.dependency-cruiser.cjs) 对跨 feature 引用只告警，检查退出成功仍要看新增告警。

## 状态与边界

- 沿用 TanStack Query 管理服务数据、Zustand 管理客户端状态的分工。修改查询参数时一起检查 query key、缓存失效和事件合并，尤其是切换代理预设和清空会话。
- 命令走 [services/commands](services/commands/)，订阅走 [services/events](services/events/)，载荷核对[共享契约](../../../packages/shared-types/AGENTS.md)。区分浏览器开发模式与 Tauri 桌面，后端业务错误不能当作命令缺失降级。
- 按 [ADR-001](../../../docs/DECISIONS/ADR-001-frontend-i18n.md) 使用 `useI18n()` 和 [en.ts](i18n/messages/en.ts)、[zh-CN.ts](i18n/messages/zh-CN.ts)，禁止在组件中硬编码可见文案。涉及菜单时同时核对[原生菜单](../src-tauri/src/menu.rs)和[跨平台决策](../../../docs/DECISIONS/ADR-002-platform-titlebar-and-menu.md)。
- 按相邻 `*.test.ts(x)` 用 Vitest 和 Testing Library 验证可见行为。文案检查 [i18n 测试](i18n/index.test.ts)，帮助内容检查[双语清单](features/docs/docs-navigation.test.ts)，渲染或导航交互再查[文档页测试](pages/docs/index.test.tsx)。
