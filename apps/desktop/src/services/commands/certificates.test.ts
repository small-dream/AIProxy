import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import certificateStatusFixture from "../../../../../packages/shared-types/src/contract-fixtures/certificate-status.json";
import setupDiagnosticFixture from "../../../../../packages/shared-types/src/contract-fixtures/setup-diagnostic.json";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("./runtime", () => ({
  isTauriRuntime: vi.fn(),
  reportCommandFailure: vi.fn(),
  detectBrowserPlatform: vi.fn(),
  withTimeout: vi.fn((promise: Promise<unknown>) => promise),
}));

import { invoke } from "@tauri-apps/api/core";

import { isTauriRuntime, reportCommandFailure } from "./runtime";
import {
  diagnoseCertificateSetup,
  getCertificateStatus,
  removeCertificateTrust,
} from "./certificates";

describe("certificate commands O-2 trust-check fields", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(isTauriRuntime).mockReturnValue(true);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("preserves trustCheckFailed/trustError from get_certificate_status", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(certificateStatusFixture);
    const status = await getCertificateStatus();
    expect(status.trustCheckFailed).toBe(true);
    expect(status.trustError).toBe(certificateStatusFixture.trustError);
    expect(status.certPath).toBe(certificateStatusFixture.certPath);
  });

  it("preserves trustCheckFailed/trustError from diagnose_certificate_setup", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(setupDiagnosticFixture);
    const diagnostic = await diagnoseCertificateSetup();
    expect(diagnostic.trustCheckFailed).toBe(true);
    expect(diagnostic.trustError).toBe(setupDiagnosticFixture.trustError);
    expect(diagnostic.checks[0]).toEqual({ key: "cert_present", ok: true });
  });

  it("preserves trust-check fields on the status inside remove_certificate_trust", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      status: certificateStatusFixture,
      trustRemoval: { attempted: [], succeeded: [], failed: [] },
    });
    const output = await removeCertificateTrust();
    expect(output.status.trustCheckFailed).toBe(true);
    expect(output.status.trustError).toBe(certificateStatusFixture.trustError);
  });

  it("rejects malformed trust fields and reports the failing command", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      ...certificateStatusFixture,
      trustCheckFailed: "yes",
    });
    await expect(getCertificateStatus()).rejects.toMatchObject({ code: "UNKNOWN_ERROR" });
    expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe("get_certificate_status");

    vi.mocked(invoke).mockResolvedValueOnce({
      ...setupDiagnosticFixture,
      trustError: 42,
    });
    await expect(diagnoseCertificateSetup()).rejects.toMatchObject({ code: "UNKNOWN_ERROR" });
    expect(vi.mocked(reportCommandFailure).mock.calls.at(-1)?.[0]).toBe(
      "diagnose_certificate_setup",
    );
  });
});
