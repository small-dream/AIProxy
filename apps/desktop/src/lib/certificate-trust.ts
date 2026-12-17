import type { CertificateStatus } from "@aiproxy/shared-types";

/**
 * Three-state view of the platform trust probe (O-2).
 *
 * `trustCheckFailed` takes precedence even if a payload also carries
 * `trusted: true`: an unverifiable probe is never evidence of trust or of
 * missing trust, so callers must show a retry/diagnostic state instead of the
 * install/trust flow.
 */
export type CertificateTrustState = "trusted" | "notTrusted" | "unknown";

export function resolveCertificateTrustState(
  status: CertificateStatus | undefined,
): CertificateTrustState {
  if (status?.trustCheckFailed === true) {
    return "unknown";
  }
  return status?.trusted === true ? "trusted" : "notTrusted";
}

export function certificateTrustError(status: CertificateStatus | undefined): string | undefined {
  return status?.trustCheckFailed === true ? (status.trustError ?? undefined) : undefined;
}
