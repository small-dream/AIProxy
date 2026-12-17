import { act, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";

import { SetupWizard } from "./SetupWizard";

const TRUST_ERROR = "powershell trust check: exit code Some(5): access denied";

const state = vi.hoisted(() => ({
  refetchCertStatus: vi.fn(),
  certStatus: {
    certPath: "/tmp/aiproxy-root-ca.pem",
    trusted: false,
    platform: "windows" as const,
    trustCheckFailed: true,
    trustError: "powershell trust check: exit code Some(5): access denied",
  },
  proxyStatus: {
    running: true,
    port: 8888,
    sslEnabled: true,
    systemProxyEnabled: true,
    activeWorkspaceId: "default",
  },
}));

vi.mock("./use-setup-wizard", () => ({
  useSetupWizard: () => ({
    progress: {
      captureReady: false,
      proxySatisfied: true,
      trustCheckFailed: true,
      trustError: TRUST_ERROR,
    },
    setupWizardCompleted: false,
    shouldShowWizard: true,
    acknowledgeManualProxy: vi.fn(),
    dismiss: vi.fn(),
    complete: vi.fn(),
  }),
}));

vi.mock("@/features/certificate-center/use-certificate-status", () => ({
  useCertificateStatus: () => ({ data: state.certStatus, refetch: state.refetchCertStatus }),
  useGenerateRootCertificate: () => ({ mutate: vi.fn(), isPending: false }),
  useLaunchCertificateInstaller: () => ({ mutate: vi.fn(), isPending: false }),
}));

vi.mock("@/features/proxy-status/use-proxy-start-defaults", () => ({
  useProxyStartDefaults: () => ({ enableSsl: true, port: 8888, workspaceId: "default" }),
}));

vi.mock("@/features/proxy-status/use-proxy-status", () => ({
  useEnableSystemProxy: () => ({ mutate: vi.fn(), isPending: false }),
  useProxyStatus: () => ({ data: state.proxyStatus }),
  useStartProxy: () => ({ mutate: vi.fn(), mutateAsync: vi.fn(), isPending: false }),
  useStopProxy: () => ({ mutate: vi.fn(), mutateAsync: vi.fn(), isPending: false }),
}));

vi.mock("@/features/sessions/use-sessions", () => ({
  useSessions: () => ({ data: [] }),
}));

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

describe("SetupWizard tri-state trust (O-2)", () => {
  beforeEach(() => {
    useAppPreferencesStore.getState().setLanguagePreference("zh-CN");
    state.refetchCertStatus.mockReset();
  });

  it("shows unknown trust in the install and verify steps and only rechecks on explicit retry", async () => {
    render(
      <MemoryRouter>
        <I18nProvider>
          <SetupWizard />
        </I18nProvider>
      </MemoryRouter>,
    );

    // welcome -> generate -> install
    fireEvent.click(await screen.findByRole("button", { name: "下一步" }));
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));

    expect(screen.getByText("无法验证证书信任状态")).toBeInTheDocument();
    expect(screen.getByText(/powershell trust check/)).toBeInTheDocument();
    expect(screen.queryByText("安装并信任证书")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "打开系统安装器" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(state.refetchCertStatus).toHaveBeenCalledTimes(1);

    // install -> verifyTrust: unknown must not start the 2s auto-poll.
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    expect(screen.getByText("无法验证证书信任状态")).toBeInTheDocument();
    expect(screen.getByText(/powershell trust check/)).toBeInTheDocument();

    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 2200));
    });
    expect(state.refetchCertStatus).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(state.refetchCertStatus).toHaveBeenCalledTimes(2);
  });
});
