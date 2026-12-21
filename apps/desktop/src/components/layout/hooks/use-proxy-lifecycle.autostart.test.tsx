import {
  createDefaultProxyStatus,
  type CertificateStatus,
  type ProxyStatus,
  type Workspace,
} from "@aiproxy/shared-types";
import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useProxyLifecycle } from "./use-proxy-lifecycle";

// --- Controllable fixture state (re-pointed per test) ---
const proxyStatusState: { current: ProxyStatus | undefined } = { current: undefined };
const certStatusState: { current: CertificateStatus | undefined } = { current: undefined };
const workspacesState: { current: Workspace[] } = { current: [] };
const startResultState: { current: ProxyStatus } = { current: createDefaultProxyStatus() };

const startMutateAsync = vi.fn(async () => startResultState.current);
const enableSystemProxyMutateAsync = vi.fn(async () => createDefaultProxyStatus());

function createWorkspace(overrides: Partial<Workspace>): Workspace {
  return {
    createdAt: "2026-01-01T00:00:00.000Z",
    id: "default",
    name: "Default",
    proxyPort: 8888,
    sslEnabled: true,
    systemProxyEnabled: false,
    storagePath: "/tmp/aiproxy-test",
    updatedAt: "2026-01-01T00:00:00.000Z",
    ...overrides,
  };
}

vi.mock("@/features/certificate-center/use-certificate-status", () => ({
  useCertificateStatus: () => ({ data: certStatusState.current }),
}));

vi.mock("@/features/proxy-status/use-proxy-status", () => ({
  useProxyStatus: () => ({ data: proxyStatusState.current }),
  useStartProxy: () => ({ mutateAsync: startMutateAsync, isPending: false }),
  useStopProxy: () => ({ mutateAsync: vi.fn(), isPending: false }),
  useEnableSystemProxy: () => ({ mutateAsync: enableSystemProxyMutateAsync, isPending: false }),
  useDisableSystemProxy: () => ({ mutateAsync: vi.fn(), isPending: false }),
}));

vi.mock("@/features/workspace-manager/use-workspaces", () => ({
  useWorkspaces: () => ({ data: workspacesState.current, isError: false }),
  useUpdateWorkspace: () => ({ mutateAsync: vi.fn(), isPending: false }),
}));

vi.mock("@/services/commands", () => ({
  getPortOccupant: vi.fn(),
  killProxyPortProcess: vi.fn(),
}));

// Auto-start only runs inside the Tauri runtime.
vi.mock("./helpers", () => ({
  isTauriRuntime: () => true,
  getErrorMessage: (error: unknown) => String(error),
}));

vi.mock("@/i18n", () => ({
  useI18n: () => ({ t: (key: string) => key, tList: (key: string) => [key], locale: "en-US" }),
}));

function primeLoadedState() {
  proxyStatusState.current = createDefaultProxyStatus();
  certStatusState.current = {
    certPath: "/tmp/root-ca.pem",
    trusted: false,
    platform: "macos",
  };
  startResultState.current = createDefaultProxyStatus();
}

beforeEach(() => {
  startMutateAsync.mockClear();
  enableSystemProxyMutateAsync.mockClear();
  primeLoadedState();
});

describe("useProxyLifecycle auto-start", () => {
  it("waits for the active preset before a manual start even if the default is loaded", async () => {
    proxyStatusState.current = {
      ...createDefaultProxyStatus(),
      activeWorkspaceId: "custom",
      launchSource: "agent",
    };
    workspacesState.current = [createWorkspace({ http2Enabled: true })];
    const { result, rerender } = renderHook(() =>
      useProxyLifecycle({ onSnackbarMessage: vi.fn() }),
    );
    await result.current.handleStartProxy();
    expect(startMutateAsync).not.toHaveBeenCalled();

    workspacesState.current = [createWorkspace({ id: "custom", http2Enabled: false })];
    rerender();
    await result.current.handleStartProxy();
    expect(startMutateAsync).toHaveBeenCalledWith(
      expect.objectContaining({ workspaceId: "custom", enableHttp2: false }),
    );
  });

  it("preserves a disabled HTTP/2 setting across automatic and manual starts", async () => {
    workspacesState.current = [createWorkspace({ http2Enabled: false })];

    const { result } = renderHook(() => useProxyLifecycle({ onSnackbarMessage: vi.fn() }));
    await waitFor(() => expect(startMutateAsync).toHaveBeenCalledTimes(1));
    await result.current.handleStartProxy();

    for (const call of [1, 2]) {
      expect(startMutateAsync).toHaveBeenNthCalledWith(
        call,
        expect.objectContaining({ enableHttp2: false }),
      );
    }
  });

  it("starts the proxy but does not take over the system proxy on first run", async () => {
    workspacesState.current = [createWorkspace({ systemProxyEnabled: false })];

    renderHook(() => useProxyLifecycle({ onSnackbarMessage: vi.fn() }));

    await waitFor(() => expect(startMutateAsync).toHaveBeenCalledTimes(1));
    expect(startMutateAsync).toHaveBeenCalledWith({
      enableSsl: true,
      enableHttp2: true,
      port: 8888,
      workspaceId: "default",
    });
    // Let any (unexpected) trailing enable call flush before asserting absence.
    await waitFor(() => expect(enableSystemProxyMutateAsync).not.toHaveBeenCalled());
  });

  it("restores the system proxy when the workspace persisted it as enabled", async () => {
    workspacesState.current = [createWorkspace({ systemProxyEnabled: true })];

    renderHook(() => useProxyLifecycle({ onSnackbarMessage: vi.fn() }));

    await waitFor(() => expect(startMutateAsync).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(enableSystemProxyMutateAsync).toHaveBeenCalledTimes(1));
  });

  it("skips the extra enable when startProxy already reports the system proxy on", async () => {
    workspacesState.current = [createWorkspace({ systemProxyEnabled: true })];
    startResultState.current = { ...createDefaultProxyStatus(), systemProxyEnabled: true };

    renderHook(() => useProxyLifecycle({ onSnackbarMessage: vi.fn() }));

    await waitFor(() => expect(startMutateAsync).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(enableSystemProxyMutateAsync).not.toHaveBeenCalled());
  });

  it("does not auto-start when the proxy is already running", async () => {
    workspacesState.current = [createWorkspace({ systemProxyEnabled: true })];
    proxyStatusState.current = { ...createDefaultProxyStatus(), running: true };

    renderHook(() => useProxyLifecycle({ onSnackbarMessage: vi.fn() }));

    await waitFor(() => expect(proxyStatusState.current?.running).toBe(true));
    expect(startMutateAsync).not.toHaveBeenCalled();
    expect(enableSystemProxyMutateAsync).not.toHaveBeenCalled();
  });

  it("does not auto-start or restore the system proxy when launched by an Agent", async () => {
    workspacesState.current = [createWorkspace({ systemProxyEnabled: true })];
    proxyStatusState.current = { ...createDefaultProxyStatus(), launchSource: "agent" };

    renderHook(() => useProxyLifecycle({ onSnackbarMessage: vi.fn() }));

    await waitFor(() => expect(proxyStatusState.current?.launchSource).toBe("agent"));
    expect(startMutateAsync).not.toHaveBeenCalled();
    expect(enableSystemProxyMutateAsync).not.toHaveBeenCalled();
  });

  it("does not auto-start before workspaces are loaded", async () => {
    workspacesState.current = [];

    renderHook(() => useProxyLifecycle({ onSnackbarMessage: vi.fn() }));

    await waitFor(() => expect(certStatusState.current?.trusted).toBe(false));
    expect(startMutateAsync).not.toHaveBeenCalled();
    expect(enableSystemProxyMutateAsync).not.toHaveBeenCalled();
  });

  // Regression: a re-render while `startProxy` is still in flight must not
  // cancel the restore. React Query's `useMutation` returns a fresh object on
  // every render, so the auto-start effect re-runs (and re-creates these mock
  // objects) — the previous implementation flipped a per-run `cancelled` flag
  // in the effect cleanup, which the continuation then read after the IPC
  // resolved and silently skipped `enableSystemProxy`.
  it("restores the system proxy when a re-render lands while start is in flight", async () => {
    workspacesState.current = [createWorkspace({ systemProxyEnabled: true })];

    let resolveStart: (status: ProxyStatus) => void = () => {};
    const started = new Promise<ProxyStatus>((resolve) => {
      resolveStart = resolve;
    });
    startMutateAsync.mockImplementationOnce(() => started);

    const { rerender } = renderHook(() => useProxyLifecycle({ onSnackbarMessage: vi.fn() }));

    await waitFor(() => expect(startMutateAsync).toHaveBeenCalledTimes(1));

    // Re-render while the start promise is still pending.
    rerender();

    resolveStart(createDefaultProxyStatus());

    await waitFor(() => expect(enableSystemProxyMutateAsync).toHaveBeenCalledTimes(1));
  });
});
