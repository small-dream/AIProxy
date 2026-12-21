import { fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "@/i18n";
import { useAppPreferencesStore } from "@/app/store/app-preferences.store";

import { CertificatesPage } from "./index";

const mockState = vi.hoisted(() => ({
  remove: vi.fn(),
  status: {
    certPath: "/tmp/aiproxy-root-ca.pem",
    trusted: false,
    platform: "linux",
  } as
    | {
        certPath?: string;
        trusted: boolean;
        platform: string;
        trustCheckFailed?: boolean;
        trustError?: string | null;
      }
    | undefined,
}));

vi.mock("@/features/certificate-center/use-certificate-status", () => ({
  useCertificateStatus: () => ({ data: mockState.status, isLoading: false, refetch: vi.fn() }),
  useGenerateRootCertificate: () => ({ isPending: false, mutate: vi.fn() }),
  useLaunchCertificateInstaller: () => ({ isPending: false, mutate: vi.fn() }),
  useRemoveCertificateTrust: () => ({ isPending: false, mutate: mockState.remove }),
}));

vi.mock("@/features/proxy-status/use-proxy-status", () => ({
  useProxyStatus: () => ({
    data: {
      port: 8888,
      running: true,
      sslEnabled: true,
    },
  }),
}));

vi.mock("./DesktopCertificateTab", () => ({
  DesktopCertificateTab: ({ onRemove }: { onRemove: () => void }) => (
    <div data-testid="desktop-panel">
      desktop panel<button onClick={onRemove}>Remove</button>
    </div>
  ),
  DiagnosticsCard: () => <div data-testid="diagnostics-card" />,
}));

vi.mock("./MobileSetupTab", () => ({
  MobileSetupTab: ({ onPlatformChange }: { onPlatformChange?: () => void }) => (
    <div data-testid="mobile-panel">
      mobile panel
      <button type="button" onClick={() => onPlatformChange?.()}>
        platform change
      </button>
    </div>
  ),
}));

vi.mock("./PlatformTrustGuide", () => ({
  PlatformTrustGuide: () => <div data-testid="platform-guide" />,
}));

vi.mock("./CertificateRiskNotes", () => ({
  CertificateRiskNotes: () => <div data-testid="risk-notes" />,
}));

function LocationProbe() {
  const location = useLocation();
  return <div data-testid="location">{`${location.pathname}${location.search}`}</div>;
}

function renderAt(path: string) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <I18nProvider>
        <CertificatesPage />
        <LocationProbe />
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("CertificatesPage capture target selector", () => {
  beforeEach(() => {
    mockState.status = {
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: false,
      platform: "linux",
    };
    useAppPreferencesStore.getState().setLanguagePreference("zh-CN");
  });

  it("presents both capture targets as first-class options and defaults to this computer", () => {
    renderAt("/certificates");

    const desktopTab = screen.getByRole("tab", { name: /本机抓包/ });
    const mobileTab = screen.getByRole("tab", { name: /手机抓包/ });

    expect(desktopTab).toHaveAttribute("aria-selected", "true");
    expect(mobileTab).toHaveAttribute("aria-selected", "false");
    // The two cards must stay visually separated; MUI v9 renamed the flex
    // container class, and an outdated selector silently collapsed this gap.
    expect(desktopTab.parentElement).toHaveAttribute("role", "tablist");
    expect(getComputedStyle(desktopTab.parentElement as HTMLElement).gap).toBe("12px");
    expect(screen.getByTestId("desktop-panel")).toBeInTheDocument();
    expect(screen.queryByTestId("mobile-panel")).not.toBeInTheDocument();

    // A certificate exists but is not trusted yet: the status chip says so,
    // and the "also capture phones?" callout stays hidden until the computer
    // setup is complete.
    expect(screen.getByText("待信任")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /配置手机抓包/ })).not.toBeInTheDocument();
  });

  it("switches to the phone panel and writes the selection to the URL", () => {
    renderAt("/certificates");

    fireEvent.click(screen.getByRole("tab", { name: /手机抓包/ }));

    expect(screen.getByTestId("mobile-panel")).toBeInTheDocument();
    expect(screen.queryByTestId("desktop-panel")).not.toBeInTheDocument();
    expect(screen.getByTestId("location")).toHaveTextContent("/certificates?tab=mobile");
    expect(screen.getByRole("tab", { name: /手机抓包/ })).toHaveAttribute("aria-selected", "true");
  });

  it("shows cleanup, restart and handback errors together after a partial removal", async () => {
    mockState.remove.mockImplementationOnce((_input, { onError }) =>
      onError({
        code: "INTERNAL_ERROR",
        message: "Removal incomplete",
        details: {
          fileRemovalError: "file busy",
          restartError: "port busy",
          systemProxyHandbackError: "restore failed",
          trustRemoval: {
            attempted: ["linux.anchors"],
            succeeded: [],
            failed: [{ store: "linux.anchors", error: "permission denied" }],
          },
        },
      }),
    );
    renderAt("/certificates");
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    fireEvent.click(await screen.findByRole("button", { name: "移除证书" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("file busy");
    expect(alert).toHaveTextContent("port busy");
    expect(alert).toHaveTextContent("restore failed");
    expect(alert).toHaveTextContent("permission denied");
    expect(alert).not.toHaveTextContent("证书已删除");
  });

  it("restores the phone panel from a deep link", () => {
    renderAt("/certificates?tab=mobile&panel=android");

    expect(screen.getByTestId("mobile-panel")).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /手机抓包/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByTestId("location")).toHaveTextContent(
      "/certificates?tab=mobile&panel=android",
    );
  });

  it("clears the deep-link panel when switching back to this computer", () => {
    renderAt("/certificates?tab=mobile&panel=ios");

    fireEvent.click(screen.getByRole("tab", { name: /本机抓包/ }));

    expect(screen.getByTestId("desktop-panel")).toBeInTheDocument();
    expect(screen.getByTestId("location")).toHaveTextContent(/^\/certificates$/);
  });

  it("clears the deep-link panel after the user picks a platform tab", () => {
    renderAt("/certificates?tab=mobile&panel=android");

    fireEvent.click(screen.getByRole("button", { name: "platform change" }));

    expect(screen.getByTestId("location")).toHaveTextContent("/certificates?tab=mobile");
  });

  it("shows the ready status and the mobile callout once the computer certificate is trusted", () => {
    mockState.status = {
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: true,
      platform: "linux",
    };
    renderAt("/certificates");

    expect(screen.getByText("已就绪")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /配置手机抓包/ }));

    expect(screen.getByTestId("mobile-panel")).toBeInTheDocument();
    expect(screen.getByTestId("location")).toHaveTextContent("/certificates?tab=mobile");
  });

  it("shows a trust-unverified badge instead of 'not trusted' when the probe failed", () => {
    mockState.status = {
      certPath: "/tmp/aiproxy-root-ca.pem",
      trusted: false,
      trustCheckFailed: true,
      trustError: "powershell trust check: exit code Some(5): access denied",
      platform: "linux",
    };
    renderAt("/certificates");

    expect(screen.getByText("信任状态未知")).toBeInTheDocument();
    expect(screen.queryByText("待信任")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /配置手机抓包/ })).not.toBeInTheDocument();
  });
});
