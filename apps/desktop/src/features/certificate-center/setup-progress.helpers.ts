import {
  DEFAULT_WORKSPACE_ID,
  type CertificateStatus,
  type ProxyStatus,
} from "@aiproxy/shared-types";

import { certificateTrustError, resolveCertificateTrustState } from "@/lib/certificate-trust";

// Trust is tri-state (O-2): a failed platform probe is "unknown", not an
// explicit "not trusted". The pure helpers live in the shared lib layer so
// setup-wizard can use them without a new cross-feature dependency.
export {
  certificateTrustError,
  resolveCertificateTrustState,
  type CertificateTrustState,
} from "@/lib/certificate-trust";

// Ordered setup checklist. The first incomplete step becomes `nextAction`.
export type SetupStepKey =
  | "certGenerated"
  | "certTrusted"
  | "proxyRunning"
  | "sslDecryption"
  | "systemProxyOrManual";

// Persisted "user chose to configure the proxy manually" acknowledgement.
// Bound to a port+workspace so it invalidates when either changes, preventing
// a stale acknowledgement from masking a regressed proxy configuration.
export type ManualProxyAck = {
  port: number;
  workspaceId: string;
  acknowledgedAt: string;
};

export type SetupProgress = {
  certGenerated: boolean;
  certTrusted: boolean;
  /** True when the platform trust probe failed (O-2); `certTrusted` is then false conservatively. */
  trustCheckFailed: boolean;
  /** Reason reported by the failed trust probe, when present. */
  trustError: string | undefined;
  httpsReady: boolean;
  proxyRunning: boolean;
  sslEnabled: boolean;
  systemProxyOn: boolean;
  manualProxyStillValid: boolean;
  proxySatisfied: boolean;
  captureReady: boolean;
  steps: Record<SetupStepKey, boolean>;
  nextAction: SetupStepKey | null;
};

const STEP_ORDER: readonly SetupStepKey[] = [
  "certGenerated",
  "certTrusted",
  "proxyRunning",
  "sslDecryption",
  "systemProxyOrManual",
];

// Derives the full setup state machine from existing hooks. No new backend state:
// everything comes from `useCertificateStatus()` + `useProxyStatus()` + the
// persisted manual-proxy acknowledgement. The terminal goal is `captureReady`
// ("the user can capture their first HTTPS request"), not just `httpsReady`.
export function computeSetupProgress(
  certStatus: CertificateStatus | undefined,
  proxyStatus: ProxyStatus | undefined,
  manualProxyAcknowledgedFor: ManualProxyAck | undefined,
): SetupProgress {
  const certGenerated = !!certStatus?.certPath;
  const trustState = resolveCertificateTrustState(certStatus);
  const trustCheckFailed = trustState === "unknown";
  const certTrusted = trustState === "trusted";
  const trustError = certificateTrustError(certStatus);
  const httpsReady = certGenerated && certTrusted;

  const proxyRunning = !!proxyStatus?.running;
  const sslEnabled = !!proxyStatus?.sslEnabled;
  const systemProxyOn = !!proxyStatus?.systemProxyEnabled;
  const manualProxyStillValid = isManualProxyAckValid(manualProxyAcknowledgedFor, proxyStatus);

  const proxySatisfied = proxyRunning && (systemProxyOn || manualProxyStillValid);
  // SSL decryption must be on, otherwise the proxy only forwards HTTPS without
  // decrypting it — captureReady must not claim HTTPS capture is possible.
  const captureReady = httpsReady && sslEnabled && proxySatisfied;

  const steps: Record<SetupStepKey, boolean> = {
    certGenerated,
    certTrusted,
    proxyRunning,
    sslDecryption: sslEnabled,
    systemProxyOrManual: systemProxyOn || manualProxyStillValid,
  };

  // When trust cannot be verified we must not steer the user into the
  // install/trust step (O-2). Leave `nextAction` empty so the checklist
  // surfaces the retryable trust-check failure instead of an install prompt.
  const nextAction =
    trustCheckFailed && certGenerated ? null : (STEP_ORDER.find((step) => !steps[step]) ?? null);

  return {
    certGenerated,
    certTrusted,
    trustCheckFailed,
    trustError,
    httpsReady,
    proxyRunning,
    sslEnabled,
    systemProxyOn,
    manualProxyStillValid,
    proxySatisfied,
    captureReady,
    steps,
    nextAction,
  };
}

function isManualProxyAckValid(
  ack: ManualProxyAck | undefined,
  proxyStatus: ProxyStatus | undefined,
): boolean {
  if (!ack || !proxyStatus) {
    return false;
  }

  const activeWorkspaceId = proxyStatus.activeWorkspaceId ?? DEFAULT_WORKSPACE_ID;
  return ack.port === proxyStatus.port && ack.workspaceId === activeWorkspaceId;
}

export type SetupWizardGateInput = {
  setupWizardCompleted: boolean;
  setupWizardDismissedAt: string | undefined;
  captureReady: boolean;
};

// The modal wizard shows once for a fresh user who has neither dismissed it,
// completed it, nor reached captureReady. After a dismiss/complete it never
// auto-reshows; a later regression (cert deleted, proxy stopped) is handled by
// the persistent checklist instead of re-nagging the user with a modal.
export function shouldShowSetupWizard(input: SetupWizardGateInput): boolean {
  return !input.setupWizardCompleted && !input.setupWizardDismissedAt && !input.captureReady;
}
