import {
  availablePermissionDefinitions,
  type AgentPermissionKey,
} from "@/features/agent-access/agent-access.permissions";
import type { TranslationKey } from "@/i18n";

import type { SettingsSectionId } from "./settings-navigation";

export type SettingsSearchEntry = {
  id: string;
  targetId?: string;
  sectionId: SettingsSectionId;
  labelKey: TranslationKey;
  descriptionKeys: readonly TranslationKey[];
  keywords?: readonly string[];
};

const AGENT_PERMISSION_SEARCH_KEYWORDS: Partial<Record<AgentPermissionKey, readonly string[]>> = {
  readSessions: ["session", "traffic", "metadata", "会话", "流量", "元数据"],
  readBodies: ["body", "response", "request", "响应体", "请求体"],
  readRawBodies: ["raw", "unredacted", "原始", "未脱敏", "高风险"],
  readWebSocket: ["websocket", "ws", "消息"],
  controlCapture: ["capture", "proxy", "start", "stop", "restart", "抓包", "启动", "停止"],
  controlSystemProxy: ["system proxy", "os proxy", "network", "系统代理", "系统网络"],
  manageThrottling: ["throttling", "bandwidth", "packet loss", "弱网", "限速", "丢包"],
  manageCertificates: [
    "certificate",
    "root ca",
    "trust",
    "install",
    "remove",
    "证书",
    "根证书",
    "信任",
    "安装",
    "移除",
  ],
  deleteSessions: ["delete", "clear", "sessions", "bodies", "删除", "清空", "会话", "响应体"],
  sendRequests: ["replay", "request", "upstream", "重放", "请求", "上游"],
  composeRequests: ["compose", "send", "request", "proxy", "发送", "构造", "请求", "代理"],
  manageRules: ["rule", "rewrite", "map", "temporary", "规则", "改写", "映射", "临时"],
  manageAutomation: ["automation", "rewrite", "map", "mock", "自动化", "改写", "映射"],
  manageUserAutomation: ["user", "automation", "rollback", "用户", "自动化", "回滚"],
  manageProxiedVerification: ["verify", "proxy", "verification", "验证", "代理"],
};

const AGENT_PERMISSION_SEARCH_ENTRIES: readonly SettingsSearchEntry[] =
  availablePermissionDefinitions().map((definition) => {
    const keywords = AGENT_PERMISSION_SEARCH_KEYWORDS[definition.key];
    return {
      id: `agent-permission-${definition.key}`,
      targetId: definition.targetId,
      sectionId: "agent",
      labelKey: definition.labelKey,
      descriptionKeys: [definition.descriptionKey],
      ...(keywords ? { keywords } : {}),
    };
  });

export const SETTINGS_SEARCH_ENTRIES: readonly SettingsSearchEntry[] = [
  {
    id: "proxy-port",
    sectionId: "proxy",
    labelKey: "proxyPresets.proxyPort",
    descriptionKeys: [],
    keywords: ["port", "http", "https", "端口"],
  },
  {
    id: "ssl-enabled",
    sectionId: "proxy",
    labelKey: "proxyPresets.sslEnabled",
    descriptionKeys: [],
    keywords: ["tls", "decrypt", "intercept", "解密", "抓包"],
  },
  {
    id: "http2",
    sectionId: "proxy",
    labelKey: "proxyPresets.http2Enabled",
    descriptionKeys: ["proxyPresets.http2EnabledDescription"],
    keywords: ["protocol", "h2", "协议"],
  },
  {
    id: "upstream-tls-verification",
    sectionId: "proxy",
    labelKey: "proxyPresets.verifyUpstreamTls",
    descriptionKeys: ["proxyPresets.verifyUpstreamTlsDescription"],
    keywords: ["certificate", "ca", "证书", "校验"],
  },
  {
    id: "tls-hosts",
    sectionId: "proxy",
    labelKey: "proxyPresets.tlsVerifyHosts",
    descriptionKeys: [],
    keywords: ["allowlist", "hosts", "域名"],
  },
  {
    id: "upstream-enabled",
    sectionId: "upstream",
    labelKey: "upstreamProxy.enabled",
    descriptionKeys: ["upstreamProxy.enabledDescription"],
    keywords: ["chain", "forward", "链式", "转发"],
  },
  {
    id: "upstream-host",
    sectionId: "upstream",
    labelKey: "upstreamProxy.host",
    descriptionKeys: ["upstreamProxy.hostValidation"],
    keywords: ["address", "server", "地址"],
  },
  {
    id: "upstream-bypass",
    sectionId: "upstream",
    labelKey: "upstreamProxy.bypass",
    descriptionKeys: ["upstreamProxy.bypassDescription"],
    keywords: ["exclude", "direct", "直连", "绕过"],
  },
  {
    id: "ssl-include",
    sectionId: "ssl",
    labelKey: "sslProxying.includeEnabledLabel",
    descriptionKeys: ["sslProxying.includeEnabledDescription"],
    keywords: ["decrypt", "host list", "解密", "域名"],
  },
  {
    id: "ssl-exclude",
    sectionId: "ssl",
    labelKey: "sslProxying.excludeEnabledLabel",
    descriptionKeys: ["sslProxying.excludeEnabledDescription"],
    keywords: ["pinning", "skip", "排除", "证书锁定"],
  },
  {
    id: "agent-access",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.title",
    descriptionKeys: ["settingsPage.agentAccess.description"],
    keywords: [
      "mcp",
      "agent",
      "skill",
      "codex",
      "claude",
      "cursor",
      "antigravity",
      "google",
      "deepseek",
      "harness",
      "dsh",
      "代理",
      "智能体",
    ],
  },
  {
    id: "agent-permission-overview",
    targetId: "agent-permissions",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.permissionsTitle",
    descriptionKeys: ["settingsPage.agentAccess.permissionsDescription"],
    keywords: ["permission", "body", "websocket", "raw", "权限"],
  },
  {
    id: "agent-data-redaction",
    targetId: "agent-detect-sensitive-values",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.redactionTitle",
    descriptionKeys: [
      "settingsPage.agentAccess.detectSensitiveValuesDescription",
      "settingsPage.agentAccess.hashIdentifiersDescription",
      "settingsPage.agentAccess.customSensitiveKeysDescription",
    ],
    keywords: [
      "redaction",
      "sensitive",
      "jwt",
      "email",
      "phone",
      "device id",
      "hash",
      "pseudonym",
      "regex",
      "脱敏",
      "敏感",
      "邮箱",
      "手机号",
      "设备",
      "哈希",
      "正则",
    ],
  },
  ...AGENT_PERMISSION_SEARCH_ENTRIES,
  {
    id: "agent-cursor",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.clientCursor",
    descriptionKeys: ["settingsPage.agentAccess.cursorHint"],
    keywords: ["cursor", "mcp.json", "config", "配置"],
  },
  {
    id: "agent-antigravity",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.clientAntigravity",
    descriptionKeys: ["settingsPage.agentAccess.clientAntigravityHint"],
    keywords: ["google", "antigravity", "gemini", "mcp_config.json", "config", "配置"],
  },
  {
    id: "agent-deepseek-harness",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.clientDeepSeekHarness",
    descriptionKeys: ["settingsPage.agentAccess.clientDeepSeekHarnessHint"],
    keywords: ["deepseek", "harness", "dsh", "cordis.patch.yml", "config", "配置"],
  },
  {
    id: "agent-automation-roots",
    targetId: "agent-manage-automation",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.automationRootsTitle",
    descriptionKeys: ["settingsPage.agentAccess.automationRootsDescription"],
    keywords: ["map local", "root", "folder", "path", "映射", "根目录", "文件夹"],
  },
  {
    id: "agent-proxied-verification-origins",
    targetId: "agent-manage-proxied-verification",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.proxiedVerificationOriginsTitle",
    descriptionKeys: ["settingsPage.agentAccess.proxiedVerificationOriginsDescription"],
    keywords: ["origin", "allowlist", "verify", "验证", "白名单", "来源"],
  },
  {
    id: "agent-audit",
    sectionId: "agent",
    labelKey: "settingsPage.agentAccess.auditTitle",
    descriptionKeys: ["settingsPage.agentAccess.auditDescription"],
    keywords: ["audit", "log", "审计", "日志"],
  },
  {
    id: "ai-provider",
    sectionId: "ai",
    labelKey: "settingsPage.aiProvider",
    descriptionKeys: [],
    keywords: ["openai", "provider", "供应商"],
  },
  {
    id: "ai-model",
    sectionId: "ai",
    labelKey: "settingsPage.aiModel",
    descriptionKeys: [],
    keywords: ["llm", "model", "模型"],
  },
  {
    id: "ai-api-key",
    sectionId: "ai",
    labelKey: "settingsPage.aiApiKey",
    descriptionKeys: [],
    keywords: ["token", "secret", "密钥"],
  },
  {
    id: "language",
    sectionId: "appearance",
    labelKey: "settingsPage.languageLabel",
    descriptionKeys: [],
    keywords: ["english", "locale", "chinese", "语言", "中文"],
  },
  {
    id: "theme",
    sectionId: "appearance",
    labelKey: "settingsPage.themeLabel",
    descriptionKeys: [],
    keywords: ["dark", "light", "theme", "暗色", "浅色"],
  },
  {
    id: "ui-font",
    sectionId: "appearance",
    labelKey: "settingsPage.fontLabel",
    descriptionKeys: [],
    keywords: ["typeface", "ui font", "字体"],
  },
  {
    id: "content-font",
    sectionId: "appearance",
    labelKey: "settingsPage.contentFontLabel",
    descriptionKeys: [],
    keywords: ["code font", "monospace", "等宽"],
  },
  {
    id: "font-size",
    sectionId: "appearance",
    labelKey: "settingsPage.fontSizeLabel",
    descriptionKeys: [],
    keywords: ["text size", "zoom", "字号"],
  },
  {
    id: "clear-confirmations",
    sectionId: "behavior",
    labelKey: "settingsPage.clearSessionsConfirmLabel",
    descriptionKeys: ["settingsPage.clearSessionsConfirmDescription"],
    keywords: ["dangerous action", "sessions", "危险操作", "确认"],
  },
  {
    id: "breakpoint-notifications",
    sectionId: "behavior",
    labelKey: "settingsPage.breakpointNotificationsLabel",
    descriptionKeys: ["settingsPage.breakpointNotificationsDescription"],
    keywords: ["os notification", "system notification", "系统通知", "断点"],
  },
];
