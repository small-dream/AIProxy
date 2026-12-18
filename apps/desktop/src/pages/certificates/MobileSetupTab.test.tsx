import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createRef } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";

import { MobileSetupTab } from "./MobileSetupTab";

vi.mock("@/services/commands", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/services/commands")>();
  return {
    ...actual,
    getLocalIp: vi.fn().mockResolvedValue(["192.168.1.10"]),
    listAndroidAdbDevices: vi.fn().mockResolvedValue([]),
    listHarmonyHdcDevices: vi.fn().mockResolvedValue([]),
    listIosSimulators: vi.fn().mockResolvedValue([]),
    listSessions: vi.fn().mockResolvedValue([]),
  };
});

function renderTab(overrides: Partial<React.ComponentProps<typeof MobileSetupTab>> = {}) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });

  return render(
    <QueryClientProvider client={queryClient}>
      <I18nProvider>
        <MobileSetupTab proxyPort={8888} proxyRunning sslEnabled hasCert {...overrides} />
      </I18nProvider>
    </QueryClientProvider>,
  );
}

describe("MobileSetupTab guided layout", () => {
  beforeEach(() => {
    useAppPreferencesStore.getState().setLanguagePreference("zh-CN");
  });

  it("presents the four setup steps in order with only the active platform panel visible", async () => {
    renderTab();

    expect(await screen.findByText("连接代理")).toBeInTheDocument();
    const headings = screen
      .getAllByRole("heading", { level: 6 })
      .map((heading) => heading.textContent?.trim());
    const stepTitles = ["连接代理", "安装根证书", "按设备完成配置", "验证抓包链路"];
    const positions = stepTitles.map((title) => headings.indexOf(title));
    expect(positions.every((position) => position >= 0)).toBe(true);
    expect(positions).toEqual([...positions].sort((left, right) => left - right));

    expect(screen.getByRole("tab", { name: "Android" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getAllByText("ADB 设备")[0]).toBeVisible();
    expect(screen.getAllByText("iOS Simulator")[0]).not.toBeVisible();
    expect(screen.getAllByText("鸿蒙设备")[0]).not.toBeVisible();
    expect(screen.getByText(/Android 模拟器抓包可在/)).toBeInTheDocument();
  });

  it("switches the quick actions and manual steps together when a platform tab changes", async () => {
    const onPlatformChange = vi.fn();
    renderTab({ onPlatformChange });

    fireEvent.click(await screen.findByRole("tab", { name: "iOS" }));

    expect(screen.getAllByText("iOS Simulator")[0]).toBeVisible();
    expect(screen.getAllByText("ADB 设备")[0]).not.toBeVisible();
    expect(screen.getByText(/iOS 模拟器抓包必须启用系统代理/)).toBeInTheDocument();
    expect(onPlatformChange).toHaveBeenCalledWith("ios");
  });

  it("restores the deep-linked platform from the initial panel prop", async () => {
    renderTab({ initialPanel: "harmony" });

    expect((await screen.findAllByText("鸿蒙设备")).length).toBeGreaterThan(0);
    expect(screen.getByRole("tab", { name: "鸿蒙" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByText(/真机使用时，确认鸿蒙/)).toBeInTheDocument();
  });

  it("scrolls to the platform setup card after async readiness for a deep link", async () => {
    const scrollSpy = vi.spyOn(Element.prototype, "scrollIntoView");
    const platformSetupRef = createRef<HTMLDivElement>();
    try {
      renderTab({ initialPanel: "harmony", platformSetupRef });

      expect(await screen.findByText("按设备完成配置")).toBeInTheDocument();
      expect(platformSetupRef.current).not.toBeNull();
      await waitFor(() => expect(scrollSpy).toHaveBeenCalled());
    } finally {
      scrollSpy.mockRestore();
    }
  });
});
