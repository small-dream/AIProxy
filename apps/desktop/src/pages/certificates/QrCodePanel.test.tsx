import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useAppPreferencesStore } from "@/app/store/app-preferences.store";
import { I18nProvider } from "@/i18n";
import { copyText } from "@/lib/clipboard";

import { QrCodePanel } from "./QrCodePanel";

vi.mock("@/lib/clipboard", () => ({
  copyText: vi.fn().mockResolvedValue(undefined),
}));

const CERT_URL = "http://192.168.1.10:8888/aiproxy-ca.crt";

describe("QrCodePanel", () => {
  beforeEach(() => {
    useAppPreferencesStore.getState().setLanguagePreference("zh-CN");
    vi.mocked(copyText).mockClear();
  });

  it("renders the certificate download card and copies the certificate URL", () => {
    render(
      <I18nProvider>
        <QrCodePanel
          certDownloadUrl={CERT_URL}
          proxyAddress="192.168.1.10:8888"
          sslEnabled
          hasCert
        />
      </I18nProvider>,
    );

    expect(screen.getByText("安装根证书")).toBeInTheDocument();
    expect(screen.getByText(CERT_URL)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "复制证书地址" }));

    expect(copyText).toHaveBeenCalledWith(
      CERT_URL,
      expect.objectContaining({
        successMessage: "已复制到剪贴板",
        failureMessage: "复制失败",
      }),
    );
  });

  it("switches to the proxy QR card when SSL is disabled", () => {
    render(
      <I18nProvider>
        <QrCodePanel
          certDownloadUrl={null}
          proxyAddress="192.168.1.10:8888"
          sslEnabled={false}
          hasCert
        />
      </I18nProvider>,
    );

    expect(screen.getByText("配置代理")).toBeInTheDocument();
    expect(screen.getByText("扫码配置代理")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "复制证书地址" })).not.toBeInTheDocument();
  });
});
