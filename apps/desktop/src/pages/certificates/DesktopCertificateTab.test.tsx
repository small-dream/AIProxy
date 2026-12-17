import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CertificateStatus, SetupDiagnostic } from "@aiproxy/shared-types";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";

import { DesktopCertificateTab } from "./DesktopCertificateTab";

const diagnosticState = vi.hoisted(() => ({
  data: undefined as SetupDiagnostic | undefined,
  error: null as unknown,
  isError: false,
  isFetching: false,
  refetch: vi.fn(),
}));

vi.mock("@/features/certificate-center/use-certificate-status", () => ({
  useDiagnoseCertificateSetup: () => ({
    data: diagnosticState.data,
    error: diagnosticState.error,
    isError: diagnosticState.isError,
    isFetching: diagnosticState.isFetching,
    refetch: diagnosticState.refetch,
  }),
}));

const TRUST_ERROR = "powershell trust check: exit code Some(5): access denied";

function includesTrustError(content: string) {
  return content.includes(TRUST_ERROR);
}

function renderTab(
  status: CertificateStatus | undefined,
  overrides: Partial<React.ComponentProps<typeof DesktopCertificateTab>> = {},
) {
  const props: React.ComponentProps<typeof DesktopCertificateTab> = {
    status,
    loading: false,
    generating: false,
    installing: false,
    onGenerate: vi.fn(),
    onInstall: vi.fn(),
    onRefresh: vi.fn(),
    ...overrides,
  };
  return {
    ...render(
      <I18nProvider>
        <DesktopCertificateTab {...props} />
      </I18nProvider>,
    ),
    props,
  };
}

describe("DesktopCertificateTab tri-state trust (O-2)", () => {
  beforeEach(() => {
    useAppPreferencesStore.getState().setLanguagePreference("zh-CN");
    diagnosticState.data = undefined;
    diagnosticState.error = null;
    diagnosticState.isError = false;
    diagnosticState.isFetching = false;
    diagnosticState.refetch = vi.fn();
  });

  it("shows the unknown-trust reason and retry without install guidance when the probe failed", () => {
    const { props } = renderTab({
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: false,
      platform: "windows",
      trustCheckFailed: true,
      trustError: TRUST_ERROR,
    });

    expect(screen.getByText("无法验证证书信任状态")).toBeInTheDocument();
    expect(screen.getByText(includesTrustError)).toBeInTheDocument();
    expect(screen.getAllByText("无法验证").length).toBeGreaterThan(0);
    expect(screen.queryByText("未信任")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /安装证书/ })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(props.onRefresh).toHaveBeenCalledOnce();
  });

  it("uses the English unknown-trust copy and falls back to a generic reason when trustError is absent", () => {
    useAppPreferencesStore.getState().setLanguagePreference("en");
    renderTab({
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: false,
      platform: "macos",
      trustCheckFailed: true,
      trustError: null,
    });

    expect(screen.getByText("Unable to verify certificate trust")).toBeInTheDocument();
    expect(
      screen.getByText(/Could not verify certificate trust status: unknown\./),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Install Certificate/ })).not.toBeInTheDocument();
  });

  it("keeps the install flow for a definitive not-trusted status", () => {
    const { props } = renderTab({
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: false,
      platform: "windows",
    });

    expect(screen.getByText("未信任")).toBeInTheDocument();
    expect(screen.queryByText("无法验证证书信任状态")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重试" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /安装证书/ }));
    expect(props.onInstall).toHaveBeenCalledOnce();
  });

  it("keeps the trusted state with no install or retry guidance", () => {
    renderTab({
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: true,
      platform: "windows",
    });

    expect(screen.getByText("已信任")).toBeInTheDocument();
    expect(screen.queryByText("无法验证证书信任状态")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /安装证书/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重试" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重新生成根证书" })).toBeDisabled();
  });

  it("surfaces a failed trust probe in diagnostics as retryable unknown state", () => {
    diagnosticState.data = {
      platform: "windows",
      certPresent: true,
      certPath: "C:\\Users\\tester\\aiproxy-root-ca.pem",
      certTrusted: false,
      trustCheckFailed: true,
      trustError: TRUST_ERROR,
      adbAvailable: true,
      hdcAvailable: true,
      iosSimulatorTooling: false,
      checks: [
        { key: "cert_present", ok: true },
        { key: "cert_trusted", ok: false },
      ],
    };
    renderTab(undefined);

    // The diagnostic result renders both the warning title and the unknown
    // trust check label; neither tells the user to reinstall or trust again.
    expect(screen.getAllByText("无法验证证书信任状态").length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText(includesTrustError)).toBeInTheDocument();
    expect(screen.getByText(/不要仅凭此次失败重新安装证书/)).toBeInTheDocument();
    expect(screen.queryByText(/Complete the platform trust step/)).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "运行诊断" }));
    expect(diagnosticState.refetch).toHaveBeenCalledOnce();
  });
});
