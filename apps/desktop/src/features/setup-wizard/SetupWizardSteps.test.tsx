import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";

import { SetupWizardStepContent, type WizardStep } from "./SetupWizardSteps";

const TRUST_ERROR = "powershell trust check: exit code Some(5): access denied";

function renderStep(overrides: Partial<React.ComponentProps<typeof SetupWizardStepContent>> = {}) {
  const props: React.ComponentProps<typeof SetupWizardStepContent> = {
    step: "verifyTrust" as WizardStep,
    certTrusted: false,
    certTrustCheckFailed: false,
    certTrustError: undefined,
    certGenerated: true,
    proxyRunning: false,
    proxySatisfied: false,
    sslEnabled: false,
    hasFirstTraffic: false,
    platform: "windows",
    verifyTrustStuck: false,
    generating: false,
    openingInstaller: false,
    startingProxy: false,
    workspaceReady: true,
    enablingSystem: false,
    enablingSsl: false,
    onGenerate: vi.fn(),
    onOpenInstaller: vi.fn(),
    onInstalled: vi.fn(),
    onRetryTrustCheck: vi.fn(),
    onStartProxy: vi.fn(),
    onEnableSsl: vi.fn(),
    onEnableSystemProxy: vi.fn(),
    onManualProxy: vi.fn(),
    onOpenTestSite: vi.fn(),
    onOpenGuide: vi.fn(),
    onNext: vi.fn(),
    onBack: vi.fn(),
    onFinish: vi.fn(),
    onSetupMobile: vi.fn(),
    ...overrides,
  };
  return {
    ...render(
      <I18nProvider>
        <SetupWizardStepContent {...props} />
      </I18nProvider>,
    ),
    props,
  };
}

describe("SetupWizardStepContent trust tri-state (O-2)", () => {
  beforeEach(() => {
    useAppPreferencesStore.getState().setLanguagePreference("zh-CN");
  });

  it("blocks a start until the active workspace is available", () => {
    const { props } = renderStep({ step: "startProxy", workspaceReady: false });

    const button = screen.getByRole("button", { name: "启动代理" });
    fireEvent.click(button);

    expect(button).toBeDisabled();
    expect(props.onStartProxy).not.toHaveBeenCalled();
  });

  it("shows the unknown-trust reason and retry on verifyTrust instead of not-trusted guidance", () => {
    const { props } = renderStep({
      step: "verifyTrust",
      certTrustCheckFailed: true,
      certTrustError: TRUST_ERROR,
      verifyTrustStuck: true,
    });

    expect(screen.getByText("无法验证证书信任状态")).toBeInTheDocument();
    expect(screen.getByText(/powershell trust check/)).toBeInTheDocument();
    expect(screen.queryByText("正在验证信任...")).not.toBeInTheDocument();
    expect(screen.queryByText("等待系统报告该证书已被信任。")).not.toBeInTheDocument();
    // Even a stale stuck flag must not fall back to "Still not trusted? / Reopen installer".
    expect(screen.queryByText("仍未信任?")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重新打开安装器" })).not.toBeInTheDocument();
    expect(screen.queryByText("等待系统报告该证书已被信任。")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(props.onRetryTrustCheck).toHaveBeenCalledOnce();

    fireEvent.click(screen.getByRole("button", { name: "上一步" }));
    expect(props.onBack).toHaveBeenCalledOnce();
  });

  it("keeps the waiting and stuck recovery flow for a definitive not-trusted status", () => {
    renderStep({
      step: "verifyTrust",
      certTrustCheckFailed: false,
      verifyTrustStuck: true,
    });

    expect(screen.getByText("正在验证信任...")).toBeInTheDocument();
    expect(screen.queryByText("无法验证证书信任状态")).not.toBeInTheDocument();
    expect(screen.getByText("仍未信任?")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重新打开安装器" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "返回安装" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重试" })).not.toBeInTheDocument();
  });

  it("shows the waiting state without stuck guidance before the timeout for not-trusted", () => {
    renderStep({
      step: "verifyTrust",
      certTrustCheckFailed: false,
      verifyTrustStuck: false,
    });

    expect(screen.getByText("正在验证信任...")).toBeInTheDocument();
    expect(screen.getByText("等待系统报告该证书已被信任。")).toBeInTheDocument();
    expect(screen.queryByText("仍未信任?")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "上一步" })).toBeInTheDocument();
  });

  it("shows the trusted success state unchanged", () => {
    renderStep({ step: "verifyTrust", certTrusted: true });

    expect(screen.getByText("证书已被信任,就差最后一步。")).toBeInTheDocument();
    expect(screen.queryByText("无法验证证书信任状态")).not.toBeInTheDocument();
    expect(screen.queryByText("等待系统报告该证书已被信任。")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重试" })).not.toBeInTheDocument();
  });

  it("replaces the install step with the unknown-trust reason and retry when trust cannot be verified", () => {
    const { props } = renderStep({
      step: "install",
      certTrustCheckFailed: true,
      certTrustError: TRUST_ERROR,
    });

    expect(screen.getByText("无法验证证书信任状态")).toBeInTheDocument();
    expect(screen.getByText(/powershell trust check/)).toBeInTheDocument();
    expect(screen.queryByText("安装并信任证书")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "打开系统安装器" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "我已安装,去验证信任" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(props.onRetryTrustCheck).toHaveBeenCalledOnce();

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    expect(props.onNext).toHaveBeenCalledOnce();
  });

  it("keeps the install step flow unchanged for a definitive not-trusted status", () => {
    const { props } = renderStep({ step: "install", certTrustCheckFailed: false });

    expect(screen.getByText("安装并信任证书")).toBeInTheDocument();
    expect(screen.queryByText("无法验证证书信任状态")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重试" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "打开系统安装器" }));
    expect(props.onOpenInstaller).toHaveBeenCalledOnce();
  });
});
