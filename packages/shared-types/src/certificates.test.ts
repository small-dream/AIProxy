import { describe, expect, it } from "vitest";

import certificateStatusFixture from "./contract-fixtures/certificate-status.json";
import setupDiagnosticFixture from "./contract-fixtures/setup-diagnostic.json";
import {
  isCertificateStatus,
  isSetupDiagnostic,
  parseCertificateStatus,
  parseRemoveCertificateTrustOutput,
  parseSetupDiagnostic,
} from "./index";

function thrown(run: () => unknown): { code?: string } {
  try {
    run();
  } catch (error) {
    return error as { code?: string };
  }
  throw new Error("expected the parser to throw");
}

describe("CertificateStatus O-2 trust probe fields", () => {
  it("parses the Rust payload including trustCheckFailed and trustError", () => {
    expect(isCertificateStatus(certificateStatusFixture)).toBe(true);
    expect(parseCertificateStatus(certificateStatusFixture)).toEqual(certificateStatusFixture);
  });

  it("keeps trustCheckFailed=false and drops null/omitted trustError and paths", () => {
    const parsed = parseCertificateStatus({
      certPath: null,
      fingerprint: null,
      trusted: true,
      platform: "windows",
      trustCheckFailed: false,
    });
    expect(parsed).toEqual({
      trusted: true,
      platform: "windows",
      trustCheckFailed: false,
    });
    expect(parsed).not.toHaveProperty("trustError");
    expect(parsed).not.toHaveProperty("certPath");

    const nullError = parseCertificateStatus({
      certPath: "/tmp/ca.crt",
      trusted: false,
      platform: "macos",
      trustCheckFailed: false,
      trustError: null,
    });
    expect(nullError.trustCheckFailed).toBe(false);
    expect(nullError.trustError).toBeUndefined();
  });

  it("accepts legacy payloads without the optional trust fields", () => {
    const legacy = { certPath: null, fingerprint: null, trusted: false, platform: "linux" };
    expect(isCertificateStatus(legacy)).toBe(true);
    const parsed = parseCertificateStatus(legacy);
    expect(parsed).toEqual({ trusted: false, platform: "linux" });
    expect(parsed.trustCheckFailed).toBeUndefined();
    expect(parsed.trustError).toBeUndefined();
  });

  it.each([
    ["trustCheckFailed string", { ...certificateStatusFixture, trustCheckFailed: "yes" }],
    ["trustCheckFailed null", { ...certificateStatusFixture, trustCheckFailed: null }],
    ["trustCheckFailed number", { ...certificateStatusFixture, trustCheckFailed: 1 }],
    ["trustError number", { ...certificateStatusFixture, trustError: 42 }],
    ["trustError object", { ...certificateStatusFixture, trustError: { message: "x" } }],
    ["certPath number", { ...certificateStatusFixture, certPath: 42 }],
    ["fingerprint object", { ...certificateStatusFixture, fingerprint: {} }],
    ["trusted string", { ...certificateStatusFixture, trusted: "false" }],
    ["unknown platform", { ...certificateStatusFixture, platform: "android" }],
  ])("rejects %s", (_label, candidate) => {
    expect(isCertificateStatus(candidate)).toBe(false);
    const error = thrown(() => parseCertificateStatus(candidate));
    expect(error.code).toBe("UNKNOWN_ERROR");
  });

  it("carries the trust fields through remove_certificate_trust status parsing", () => {
    const output = parseRemoveCertificateTrustOutput({
      status: certificateStatusFixture,
      trustRemoval: { attempted: [], succeeded: [], failed: [] },
    });
    expect(output.status.trustCheckFailed).toBe(true);
    expect(output.status.trustError).toBe(certificateStatusFixture.trustError);
  });
});

describe("SetupDiagnostic O-2 trust probe fields", () => {
  it("parses the Rust payload with null check messages and keeps trust fields", () => {
    expect(isSetupDiagnostic(setupDiagnosticFixture)).toBe(true);
    const parsed = parseSetupDiagnostic(setupDiagnosticFixture);
    expect(parsed.platform).toBe("linux");
    expect(parsed.certPresent).toBe(true);
    expect(parsed.certPath).toBe("/tmp/aiproxy-data/ca.crt");
    expect(parsed.certTrusted).toBe(false);
    expect(parsed.trustCheckFailed).toBe(true);
    expect(parsed.trustError).toBe(setupDiagnosticFixture.trustError);
    expect(parsed.checks[0]).toEqual({ key: "cert_present", ok: true });
    expect(parsed.checks[1]?.message).toContain("Could not verify certificate trust");
  });

  it("accepts old backends without trust fields and normalizes null paths/messages", () => {
    const legacy = {
      platform: "windows",
      certPresent: false,
      certPath: null,
      certTrusted: false,
      adbAvailable: true,
      hdcAvailable: false,
      iosSimulatorTooling: false,
      checks: [{ key: "cert_present", ok: false, message: null }],
    };
    expect(isSetupDiagnostic(legacy)).toBe(true);
    const parsed = parseSetupDiagnostic(legacy);
    expect(parsed).toEqual({
      platform: "windows",
      certPresent: false,
      certTrusted: false,
      adbAvailable: true,
      hdcAvailable: false,
      iosSimulatorTooling: false,
      checks: [{ key: "cert_present", ok: false }],
    });
    expect(parsed.trustCheckFailed).toBeUndefined();
    expect(parsed.trustError).toBeUndefined();
  });

  it("keeps trustCheckFailed=false from a new backend that has no failure", () => {
    const parsed = parseSetupDiagnostic({
      ...setupDiagnosticFixture,
      certTrusted: true,
      trustCheckFailed: false,
      trustError: undefined,
    });
    expect(parsed.trustCheckFailed).toBe(false);
    expect(parsed.trustError).toBeUndefined();
  });

  it.each([
    ["trustCheckFailed string", { ...setupDiagnosticFixture, trustCheckFailed: "yes" }],
    ["trustCheckFailed null", { ...setupDiagnosticFixture, trustCheckFailed: null }],
    ["trustError number", { ...setupDiagnosticFixture, trustError: 42 }],
    ["certPath number", { ...setupDiagnosticFixture, certPath: 42 }],
    ["checks not array", { ...setupDiagnosticFixture, checks: "none" }],
    [
      "check message number",
      { ...setupDiagnosticFixture, checks: [{ key: "a", ok: true, message: 42 }] },
    ],
    [
      "check ok string",
      { ...setupDiagnosticFixture, checks: [{ key: "a", ok: "yes", message: null }] },
    ],
    ["missing certTrusted", { ...setupDiagnosticFixture, certTrusted: undefined }],
  ])("rejects %s", (_label, candidate) => {
    expect(isSetupDiagnostic(candidate)).toBe(false);
    expect(thrown(() => parseSetupDiagnostic(candidate)).code).toBe("UNKNOWN_ERROR");
  });
});
