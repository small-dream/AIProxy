import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  createDefaultProxyStatus,
  type CertificateStatus,
  type ProxyStatus,
} from "@aiproxy/shared-types";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";

import { AppShellStatusBar } from "./AppShellStatusBar";

const TRUST_ERROR = "powershell trust check: exit code Some(5): access denied";

const readyProxyStatus = (overrides: Partial<ProxyStatus> = {}): ProxyStatus => ({
  ...createDefaultProxyStatus(),
  running: true,
  sslEnabled: true,
  systemProxyEnabled: true,
  ...overrides,
});

function renderBar(
  certificateStatus: CertificateStatus | undefined,
  overrides: Partial<React.ComponentProps<typeof AppShellStatusBar>> = {},
) {
  const props: React.ComponentProps<typeof AppShellStatusBar> = {
    certificateStatus,
    locale: "zh-CN",
    onCertificatesClick: vi.fn(),
    onPortClick: vi.fn(),
    onRulesClick: vi.fn(),
    onSystemProxyToggle: vi.fn(),
    onSystemProxyWarningClick: vi.fn(),
    pendingBreakpointCount: 0,
    port: 8888,
    proxyStatus: readyProxyStatus(),
    ...overrides,
  };
  return {
    ...render(
      <I18nProvider>
        <AppShellStatusBar {...props} />
      </I18nProvider>,
    ),
    props,
  };
}

describe("AppShellStatusBar certificate trust tri-state (O-2)", () => {
  beforeEach(() => {
    useAppPreferencesStore.getState().setLanguagePreference("zh-CN");
  });

  it("labels a failed trust probe as unverified rather than not trusted", () => {
    const { props } = renderBar({
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: false,
      platform: "windows",
      trustCheckFailed: true,
      trustError: TRUST_ERROR,
    });

    expect(screen.getByText("证书:信任状态无法验证")).toBeInTheDocument();
    expect(screen.queryByText("证书:未信任")).not.toBeInTheDocument();
    expect(screen.queryByText("HTTPS 就绪")).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("证书:信任状态无法验证"));
    expect(props.onCertificatesClick).toHaveBeenCalledOnce();
  });

  it("keeps the unknown label when the probe error reason is missing", () => {
    renderBar({
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: false,
      platform: "macos",
      trustCheckFailed: true,
    });

    expect(screen.getByText("证书:信任状态无法验证")).toBeInTheDocument();
    expect(screen.queryByText("证书:未信任")).not.toBeInTheDocument();
  });

  it("keeps the not-trusted label and click-through for a definitive result", () => {
    const { props } = renderBar({
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: false,
      platform: "linux",
    });

    expect(screen.getByText("证书:未信任")).toBeInTheDocument();
    expect(screen.queryByText("证书:信任状态无法验证")).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("证书:未信任"));
    expect(props.onCertificatesClick).toHaveBeenCalledOnce();
  });

  it("keeps the ready label when trust is confirmed and the proxy is ready", () => {
    renderBar({
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: true,
      platform: "linux",
    });

    expect(screen.getByText("HTTPS 就绪")).toBeInTheDocument();
    expect(screen.queryByText("证书:信任状态无法验证")).not.toBeInTheDocument();
  });

  it("still shows not installed when no certificate exists", () => {
    renderBar({ trusted: false, platform: "linux" });

    expect(screen.getByText("证书:未安装")).toBeInTheDocument();
    expect(screen.queryByText("证书:信任状态无法验证")).not.toBeInTheDocument();
  });
});
