pub mod client;
pub mod generator;
pub mod resolver;
pub mod storage;
pub mod trust;

pub use generator::RootCaPair;
pub use storage::CertStorage;
pub use trust::{
    detect_platform, is_cert_trusted_on_platform, probe_cert_trust_on_platform,
    remove_cert_trust_on_platform, Platform, TrustDiagnostic, TrustProbeError, TrustRemovalFailure,
    TrustRemovalReport, TrustStatus,
};

use serde::Serialize;

const ROOT_CA_VALIDITY_YEARS: u32 = 10;
const DYNAMIC_CERT_VALIDITY_YEARS: u32 = 1;

/// Status of the root CA certificate.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificateStatus {
    pub cert_path: Option<String>,
    pub fingerprint: Option<String>,
    pub trusted: bool,
    pub platform: String,
    /// True when the platform trust probe failed, so `trusted` is only the
    /// conservative default and must not be presented as an explicit
    /// "not trusted" state (O-2). See [`TrustStatus::diagnostic`].
    pub trust_check_failed: bool,
    /// Why the trust probe failed; set only when `trust_check_failed` is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust_error: Option<String>,
}

impl CertificateStatus {
    /// Whether the user should be sent through the install/trust flow. An
    /// unknown trust state (`trust_check_failed`) must be diagnosed or retried
    /// instead of prompting a potentially unnecessary re-install.
    pub fn requires_trust_flow(&self) -> bool {
        !self.trusted && !self.trust_check_failed
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TlsManagerError {
    #[error("certificate generation failed: {0}")]
    GenerationFailed(String),
    #[error("certificate storage error: {0}")]
    StorageError(String),
    /// Explicit access-control hardening for the CA private key or cert
    /// directory failed. Saving fails closed (the freshly written key material
    /// is removed) rather than leaving the key with inherited permissions.
    #[error("failed to harden certificate {target} permissions at {path}: {reason}")]
    PermissionHardeningFailed {
        target: String,
        path: String,
        reason: String,
    },
    #[error("certificate not found")]
    NotFound,
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<rcgen::Error> for TlsManagerError {
    fn from(e: rcgen::Error) -> Self {
        TlsManagerError::GenerationFailed(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_that_untrusted_certificates_require_action() {
        let status = CertificateStatus {
            cert_path: Some("./fixtures/cert.pem".to_string()),
            fingerprint: Some("AA:BB".to_string()),
            trusted: false,
            platform: "windows".to_string(),
            trust_check_failed: false,
            trust_error: None,
        };
        assert!(status.requires_trust_flow());
    }

    #[test]
    fn reports_that_trusted_certificates_do_not_require_action() {
        let status = CertificateStatus {
            cert_path: Some("./fixtures/cert.pem".to_string()),
            fingerprint: Some("AA:BB".to_string()),
            trusted: true,
            platform: "windows".to_string(),
            trust_check_failed: false,
            trust_error: None,
        };
        assert!(!status.requires_trust_flow());
    }

    #[test]
    fn unknown_trust_probe_does_not_require_reinstall_flow() {
        let status = CertificateStatus {
            cert_path: Some("./fixtures/cert.pem".to_string()),
            fingerprint: Some("AA:BB".to_string()),
            trusted: false,
            platform: "windows".to_string(),
            trust_check_failed: true,
            trust_error: Some("powershell trust check: exit code Some(5): access denied".into()),
        };
        assert!(
            !status.requires_trust_flow(),
            "a failed trust probe must not present as explicitly untrusted or prompt re-install"
        );
    }

    #[test]
    fn certificate_status_serializes_trust_check_failure_reason() {
        let status = CertificateStatus {
            cert_path: None,
            fingerprint: None,
            trusted: false,
            platform: "linux".to_string(),
            trust_check_failed: true,
            trust_error: Some("read directory /etc/ssl/certs/: permission denied".into()),
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["trustCheckFailed"], true);
        assert_eq!(
            json["trustError"],
            "read directory /etc/ssl/certs/: permission denied"
        );

        let ok = CertificateStatus {
            cert_path: None,
            fingerprint: None,
            trusted: false,
            platform: "linux".to_string(),
            trust_check_failed: false,
            trust_error: None,
        };
        let json = serde_json::to_value(&ok).unwrap();
        assert_eq!(json["trustCheckFailed"], false);
        assert!(json.get("trustError").is_none());
    }
}
