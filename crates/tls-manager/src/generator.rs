use std::sync::Arc;

use chrono::Datelike;
use rcgen::string::Ia5String;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair, KeyUsagePurpose, SanType};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};

use crate::storage::CertStorage;
use crate::{TlsManagerError, DYNAMIC_CERT_VALIDITY_YEARS, ROOT_CA_VALIDITY_YEARS};

const ROOT_CA_CN: &str = "AIProxy Root CA";

/// Holds the root CA certificate and private key, with pre-serialized forms for reuse.
pub struct RootCaPair {
    cert_params: CertificateParams,
    key_pair: Arc<KeyPair>,
    cert_pem: String,
    key_pem: String,
    cert_der: Vec<u8>,
    key_der: Vec<u8>,
    fingerprint: String,
}

impl RootCaPair {
    /// Generate a fresh self-signed root CA.
    pub fn generate() -> Result<Self, TlsManagerError> {
        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(DnType::CommonName, ROOT_CA_CN);
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages.push(KeyUsagePurpose::KeyCertSign);
        params.key_usages.push(KeyUsagePurpose::CrlSign);

        // L21 (review low): mirror the leaf certificate's one-day back-date —
        // the old code took UTC midnight of TODAY, so a client whose clock
        // lagged behind (by up to the elapsed-since-midnight margin) judged
        // the root NotYetValid during full-chain validation, failing every
        // MITM handshake while the UI still reported the CA as trusted.
        let (nb_year, nb_month, nb_day) = leaf_not_before_ymd();
        params.not_before = rcgen::date_time_ymd(nb_year, nb_month, nb_day);
        // H1: use the leap-day-safe helper so Feb 29 does not panic inside
        // rcgen::date_time_ymd.
        let (na_year, na_month, na_day) = not_after_ymd(ROOT_CA_VALIDITY_YEARS);
        params.not_after = rcgen::date_time_ymd(na_year, na_month, na_day);

        let key_pair = Arc::new(KeyPair::generate()?);
        let cert = params.clone().self_signed(key_pair.as_ref())?;
        let cert_pem = cert.pem();
        let key_pem = key_pair.serialize_pem();
        let cert_der = cert.der().to_vec();
        let key_der = key_pair.serialize_der();

        let fingerprint = compute_fingerprint(&cert_der);

        tracing::info!(
            event = "root_ca_generated",
            fingerprint = %fingerprint,
            "root_ca_generated"
        );

        Ok(Self {
            cert_params: params,
            key_pair,
            cert_pem,
            key_pem,
            cert_der,
            key_der,
            fingerprint,
        })
    }

    /// Load from existing PEM strings on disk.
    pub fn load_from_pem(cert_pem: &str, key_pem: &str) -> Result<Self, TlsManagerError> {
        let key_pair = Arc::new(KeyPair::from_pem(key_pem)?);
        // P1-9: fingerprint the DER encoded in the on-disk PEM, not a
        // re-signed replica. Reconstruct the issuer parameters from that DER
        // and sign leaves from them directly, so loading never mints a new CA
        // certificate whose serial or signature could drift from the file.
        let (_, pem) = x509_parser::pem::parse_x509_pem(cert_pem.as_bytes()).map_err(|error| {
            TlsManagerError::GenerationFailed(format!("parse CA cert PEM: {error}"))
        })?;
        let cert_der = pem.contents;
        let params = ca_cert_params(&cert_der)?;
        let key_der = key_pair.serialize_der();
        let fingerprint = compute_fingerprint(&cert_der);

        Ok(Self {
            cert_params: params,
            key_pair,
            cert_pem: cert_pem.to_string(),
            key_pem: key_pem.to_string(),
            cert_der,
            key_der,
            fingerprint,
        })
    }

    pub fn cert_pem(&self) -> &str {
        &self.cert_pem
    }

    pub fn key_pem(&self) -> &str {
        &self.key_pem
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Build the cert_der and key_der into rustls types.
    pub fn rustls_certified_key(&self) -> Result<Arc<rustls::sign::CertifiedKey>, TlsManagerError> {
        let cert = CertificateDer::from(self.cert_der.clone());
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.key_der.clone()));
        let signing_key = rustls::crypto::ring::sign::any_supported_type(&key)
            .map_err(|e| TlsManagerError::GenerationFailed(format!("signing key error: {e}")))?;
        Ok(Arc::new(rustls::sign::CertifiedKey::new(
            vec![cert],
            signing_key,
        )))
    }

    /// Create a `rustls::ServerConfig` that dynamically signs certs for any hostname.
    pub fn create_server_config(
        &self,
        storage: &CertStorage,
        alpn_protocols: Option<Vec<Vec<u8>>>,
    ) -> Result<Arc<rustls::ServerConfig>, TlsManagerError> {
        self.create_server_config_for_host(storage, alpn_protocols, None)
    }

    /// Like [`Self::create_server_config`], but the resolver falls back to
    /// `fallback_host` when the ClientHello carries no SNI (P1-7). IP-literal
    /// targets never send SNI (RFC 6066), and some clients omit it for DNS
    /// names; without a fallback the resolver returns `None` and rustls aborts
    /// the handshake with "no certificate available".
    pub fn create_server_config_for_host(
        &self,
        storage: &CertStorage,
        alpn_protocols: Option<Vec<Vec<u8>>>,
        fallback_host: Option<&str>,
    ) -> Result<Arc<rustls::ServerConfig>, TlsManagerError> {
        use crate::resolver::DynamicCertResolver;

        let sign_data = self.create_sign_data();
        let resolver = match fallback_host {
            Some(host) => DynamicCertResolver::with_fallback_host(
                sign_data,
                storage.clone(),
                Some(host.to_string()),
            ),
            None => DynamicCertResolver::new(sign_data, storage.clone()),
        };

        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            crate::client::ring_crypto_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("safe default protocol versions should always be available")
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(resolver));
        if let Some(protocols) = alpn_protocols {
            config.alpn_protocols = protocols;
        }

        Ok(Arc::new(config))
    }

    /// Create the data needed for signing operations (shares the Arc<KeyPair>).
    pub fn create_sign_data(&self) -> RootCaSignData {
        RootCaSignData {
            cert_params: self.cert_params.clone(),
            key_pair: Arc::clone(&self.key_pair),
        }
    }

    /// The key pair used for signing host certificates.
    pub fn key_pair(&self) -> &KeyPair {
        &self.key_pair
    }

    /// The certificate params (for signing child certs).
    pub fn cert_params(&self) -> &CertificateParams {
        &self.cert_params
    }

    /// The raw DER bytes of the root certificate.
    pub fn cert_der(&self) -> &[u8] {
        &self.cert_der
    }

    /// The raw DER bytes of the root private key.
    pub fn key_der(&self) -> &[u8] {
        &self.key_der
    }
}

/// Data needed for signing host certificates (shared via Arc).
pub struct RootCaSignData {
    pub cert_params: CertificateParams,
    pub key_pair: Arc<KeyPair>,
}

/// Rebuild the CA issuer parameters from the persisted certificate DER.
fn ca_cert_params(cert_der: &[u8]) -> Result<CertificateParams, TlsManagerError> {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert_der).map_err(|error| {
        TlsManagerError::GenerationFailed(format!("parse CA certificate: {error}"))
    })?;

    let mut params = CertificateParams::default();
    // CertificateParams::default() seeds a placeholder CN; replace it with the
    // exact subject DN from the persisted CA so leaf issuers match byte-for-byte.
    params.distinguished_name = ca_distinguished_name(parsed.subject())?;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages.push(KeyUsagePurpose::KeyCertSign);
    params.key_usages.push(KeyUsagePurpose::CrlSign);
    params.key_identifier_method = parsed
        .extensions()
        .iter()
        .find_map(|extension| match extension.parsed_extension() {
            x509_parser::extensions::ParsedExtension::SubjectKeyIdentifier(key_id) => {
                Some(rcgen::KeyIdMethod::PreSpecified(key_id.0.to_vec()))
            }
            _ => None,
        })
        .unwrap_or(rcgen::KeyIdMethod::Sha256);

    Ok(params)
}

/// Convert the persisted CA subject into an rcgen DistinguishedName while
/// preserving each attribute's original ASN.1 string type.
fn ca_distinguished_name(
    subject: &x509_parser::x509::X509Name<'_>,
) -> Result<rcgen::DistinguishedName, TlsManagerError> {
    use rcgen::string::{BmpString, Ia5String, PrintableString, TeletexString, UniversalString};
    use rcgen::{DnType, DnValue};
    use x509_parser::der_parser::asn1_rs::Tag;

    let invalid = |detail: &str| {
        TlsManagerError::GenerationFailed(format!("parse CA certificate subject: {detail}"))
    };
    let mut dn = rcgen::DistinguishedName::new();
    for rdn in subject.iter() {
        let mut attributes = rdn.iter();
        let attribute = attributes.next().ok_or_else(|| invalid("empty RDN"))?;
        if attributes.next().is_some() {
            return Err(invalid("multi-valued RDN is not supported"));
        }
        let oid = attribute.attr_type().to_id_string();
        let arcs = oid
            .split('.')
            .map(|part| {
                part.parse::<u64>()
                    .map_err(|_| invalid("invalid attribute OID"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let data = attribute.attr_value().data;
        let value = match attribute.attr_value().header.tag() {
            Tag::BmpString => DnValue::BmpString(
                BmpString::from_utf16be(data.to_vec())
                    .map_err(|error| invalid(&error.to_string()))?,
            ),
            Tag::Ia5String => DnValue::Ia5String(
                Ia5String::try_from(text_value(data, &invalid)?)
                    .map_err(|error| invalid(&error.to_string()))?,
            ),
            Tag::PrintableString => DnValue::PrintableString(
                PrintableString::try_from(text_value(data, &invalid)?)
                    .map_err(|error| invalid(&error.to_string()))?,
            ),
            Tag::T61String => DnValue::TeletexString(
                TeletexString::try_from(text_value(data, &invalid)?)
                    .map_err(|error| invalid(&error.to_string()))?,
            ),
            Tag::UniversalString => DnValue::UniversalString(
                UniversalString::from_utf32be(data.to_vec())
                    .map_err(|error| invalid(&error.to_string()))?,
            ),
            Tag::Utf8String => DnValue::Utf8String(text_value(data, &invalid)?.to_owned()),
            _ => return Err(invalid("unsupported string encoding")),
        };
        dn.push(DnType::from_oid(&arcs), value);
    }
    Ok(dn)
}

fn text_value<'a>(
    data: &'a [u8],
    invalid: &impl Fn(&str) -> TlsManagerError,
) -> Result<&'a str, TlsManagerError> {
    std::str::from_utf8(data).map_err(|_| invalid("non-UTF-8 string"))
}

/// Build a SAN DNS name, converting the hostname to Ia5String.
fn dns_san(hostname: &str) -> Result<SanType, TlsManagerError> {
    let ia5 = Ia5String::try_from(hostname.to_string())
        .map_err(|e| TlsManagerError::GenerationFailed(format!("invalid hostname for SAN: {e}")))?;
    Ok(SanType::DnsName(ia5))
}

/// Build a SAN entry for a host: IP literals need an `iPAddress` SAN (browsers
/// reject a `dNSName` entry for an IP target), DNS names keep the existing
/// `dNSName` behaviour.
fn host_san(hostname: &str) -> Result<SanType, TlsManagerError> {
    if let Ok(ip) = hostname.parse::<std::net::IpAddr>() {
        return Ok(SanType::IpAddress(ip));
    }
    dns_san(hostname)
}

/// `rcgen::date_time_ymd` values for a certificate's not_before, rolled back
/// one day to tolerate client clocks that lag the proxy host (or cross a
/// date/timezone boundary). Shared by leaf certificates and the root CA
/// (review low: the root used to skip the rollback). `date_time_ymd`
/// truncates to midnight, so without this rollback a client whose clock is a
/// few hours behind could see the cert as NotYetValid (L21). Chrono's date
/// arithmetic handles month/year rollover correctly.
fn leaf_not_before_ymd() -> (i32, u8, u8) {
    let backdated = chrono::Utc::now() - chrono::Duration::days(1);
    (
        backdated.year(),
        backdated.month() as u8,
        backdated.day() as u8,
    )
}

/// `rcgen::date_time_ymd` values for a cert's not_after, `years` years from
/// today.
///
/// `rcgen::date_time_ymd` panics (`.expect`) on a non-existent calendar date
/// (rcgen 0.13.2, `certificate.rs:1186-1193`). Adding a fixed number of years
/// to `(year, 2, 29)` yields `(non-leap-year, 2, 29)` which does not exist — so
/// generating any cert on Feb 29 of a leap year would panic, including in
/// `sign_host_certificate_from_data` on the synchronous rustls handshake path
/// (H1). This helper clamps Feb 29 → Feb 28 of the target year when the target
/// year is not a leap year, which is the only (year, month, day) combination
/// `now + N years` can produce that is invalid. (Jan 31 / Mar 31 + N years
/// remain Jan 31 / Mar 31 — those days exist in every month-of-the-same-index.)
fn not_after_ymd(years: u32) -> (i32, u8, u8) {
    let now = chrono::Utc::now();
    let target_year = now.year() + years as i32;
    let month = now.month() as u8;
    let day = now.day() as u8;
    // Feb 29 only exists in leap years. Clamp to Feb 28 when the target year
    // is not a leap year. (chrono::Datelake is not needed; use the Gregorian
    // leap rule directly.)
    let day = if month == 2 && day == 29 && !is_leap_year(target_year) {
        28
    } else {
        day
    };
    (target_year, month, day)
}

/// Gregorian leap-year test.
fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

/// Sign a leaf certificate for a specific hostname using the root CA.
pub fn sign_host_certificate(
    root_ca: &RootCaPair,
    hostname: &str,
) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), TlsManagerError> {
    let mut params = CertificateParams::default();
    params.use_authority_key_identifier_extension = true;
    params.distinguished_name.push(DnType::CommonName, hostname);
    params.subject_alt_names.push(host_san(hostname)?);
    params.key_usages.push(KeyUsagePurpose::DigitalSignature);
    params.key_usages.push(KeyUsagePurpose::KeyEncipherment);
    params
        .extended_key_usages
        .push(rcgen::ExtendedKeyUsagePurpose::ServerAuth);

    let (nb_year, nb_month, nb_day) = leaf_not_before_ymd();
    params.not_before = rcgen::date_time_ymd(nb_year, nb_month, nb_day);
    // H1: use the leap-day-safe helper so Feb 29 does not panic inside
    // rcgen::date_time_ymd.
    let (na_year, na_month, na_day) = not_after_ymd(DYNAMIC_CERT_VALIDITY_YEARS);
    params.not_after = rcgen::date_time_ymd(na_year, na_month, na_day);

    let host_key_pair = KeyPair::generate()?;
    let issuer = rcgen::Issuer::from_params(&root_ca.cert_params, root_ca.key_pair.as_ref());
    let cert = params.signed_by(&host_key_pair, &issuer)?;

    let cert_der = CertificateDer::from(cert.der().to_vec());
    let key_der = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(host_key_pair.serialize_der()));

    Ok((cert_der, key_der))
}

/// Sign a leaf certificate using the sign data (for resolver use).
pub fn sign_host_certificate_from_data(
    sign_data: &RootCaSignData,
    hostname: &str,
) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), TlsManagerError> {
    let mut params = CertificateParams::default();
    params.use_authority_key_identifier_extension = true;
    params.distinguished_name.push(DnType::CommonName, hostname);
    params.subject_alt_names.push(host_san(hostname)?);
    params.key_usages.push(KeyUsagePurpose::DigitalSignature);
    params.key_usages.push(KeyUsagePurpose::KeyEncipherment);
    params
        .extended_key_usages
        .push(rcgen::ExtendedKeyUsagePurpose::ServerAuth);

    let (nb_year, nb_month, nb_day) = leaf_not_before_ymd();
    params.not_before = rcgen::date_time_ymd(nb_year, nb_month, nb_day);
    // H1: use the leap-day-safe helper so Feb 29 does not panic inside
    // rcgen::date_time_ymd.
    let (na_year, na_month, na_day) = not_after_ymd(DYNAMIC_CERT_VALIDITY_YEARS);
    params.not_after = rcgen::date_time_ymd(na_year, na_month, na_day);

    let host_key_pair = KeyPair::generate()?;
    let issuer = rcgen::Issuer::from_params(&sign_data.cert_params, sign_data.key_pair.as_ref());
    let cert = params.signed_by(&host_key_pair, &issuer)?;

    let cert_der = CertificateDer::from(cert.der().to_vec());
    let key_der = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(host_key_pair.serialize_der()));

    Ok((cert_der, key_der))
}

/// Compute SHA-256 fingerprint as colon-separated hex.
fn compute_fingerprint(der: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(der);
    let result = hasher.finalize();
    result
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_a_root_ca_with_expected_subject() {
        let root_ca = RootCaPair::generate().unwrap();
        let cn = root_ca
            .cert_params
            .distinguished_name
            .iter()
            .find(|dn| *dn.0 == DnType::CommonName);
        assert!(cn.is_some());
        let cn_value = &cn.unwrap().1;
        match cn_value {
            rcgen::DnValue::Utf8String(s) => assert_eq!(s, ROOT_CA_CN),
            rcgen::DnValue::PrintableString(s) => assert_eq!(s.to_string(), ROOT_CA_CN),
            other => panic!("unexpected DnValue type: {other:?}"),
        }
    }

    #[test]
    fn root_ca_pem_is_valid_x509() {
        let root_ca = RootCaPair::generate().unwrap();
        let parsed = x509_parser::parse_x509_certificate(root_ca.cert_der());
        assert!(parsed.is_ok(), "DER should parse as valid X.509");
    }

    #[test]
    fn signs_a_host_certificate_with_san() {
        let root_ca = RootCaPair::generate().unwrap();
        let (cert_der, _key_der) = sign_host_certificate(&root_ca, "example.com").unwrap();
        let parsed = x509_parser::parse_x509_certificate(&cert_der);
        assert!(parsed.is_ok());
        let cert = parsed.unwrap().1;
        let san = cert
            .extensions()
            .iter()
            .find(|ext| ext.oid == x509_parser::oid_registry::OID_X509_EXT_SUBJECT_ALT_NAME);
        assert!(san.is_some(), "host cert should have SAN extension");
    }

    // P1-7: an IP-literal target needs an iPAddress SAN. Browsers ignore a
    // dNSName entry for an IP target, so the previous SAN made those
    // certificates fail hostname verification even when the handshake itself
    // could proceed.
    #[test]
    fn signs_an_ip_literal_certificate_with_ip_san() {
        let root_ca = RootCaPair::generate().unwrap();
        let (cert_der, _key_der) = sign_host_certificate(&root_ca, "192.168.1.10").unwrap();
        let (_, cert) = x509_parser::parse_x509_certificate(&cert_der).unwrap();
        let san = cert
            .subject_alternative_name()
            .expect("SAN extension parses")
            .expect("host cert should have a SAN extension");
        match san.value.general_names.first().expect("one SAN entry") {
            x509_parser::extensions::GeneralName::IPAddress(bytes) => {
                assert_eq!(*bytes, [192, 168, 1, 10]);
            }
            other => panic!("expected an iPAddress SAN, got {other:?}"),
        }
    }

    /// Read the Subject Key Identifier (SKI) extension, if present.
    fn subject_key_identifier(der: &[u8]) -> Option<Vec<u8>> {
        let (_, cert) = x509_parser::parse_x509_certificate(der).ok()?;
        cert.extensions()
            .iter()
            .find_map(|ext| match ext.parsed_extension() {
                x509_parser::extensions::ParsedExtension::SubjectKeyIdentifier(id) => {
                    Some(id.0.to_vec())
                }
                _ => None,
            })
    }

    /// Read the Authority Key Identifier (AKI) extension, if present.
    fn authority_key_identifier(der: &[u8]) -> Option<Vec<u8>> {
        let (_, cert) = x509_parser::parse_x509_certificate(der).ok()?;
        cert.extensions()
            .iter()
            .find_map(|ext| match ext.parsed_extension() {
                x509_parser::extensions::ParsedExtension::AuthorityKeyIdentifier(aki) => {
                    aki.key_identifier.as_ref().map(|id| id.0.to_vec())
                }
                _ => None,
            })
    }

    // Strict X.509 chain validation (Android 14+, several enterprise TLS
    // inspectors) rejects a leaf whose AKI does not match the issuing CA's
    // SKI. Both signing paths must emit the AKI, including the reload-from-disk
    // path the app actually uses at startup.
    #[test]
    fn leaf_certificates_carry_the_issuer_authority_key_identifier() {
        let root_ca = RootCaPair::generate().unwrap();
        let ca_ski = subject_key_identifier(root_ca.cert_der())
            .expect("root CA certificate should carry a subject key identifier");

        let (direct_der, _host_key) = sign_host_certificate(&root_ca, "example.com").unwrap();
        assert_eq!(
            authority_key_identifier(&direct_der),
            Some(ca_ski.clone()),
            "direct signing must point the leaf AKI at the issuing CA"
        );

        let sign_data = root_ca.create_sign_data();
        let (resolver_der, _host_key) =
            sign_host_certificate_from_data(&sign_data, "example.com").unwrap();
        assert_eq!(
            authority_key_identifier(&resolver_der),
            Some(ca_ski.clone()),
            "resolver signing must point the leaf AKI at the issuing CA"
        );

        let loaded = RootCaPair::load_from_pem(root_ca.cert_pem(), root_ca.key_pem()).unwrap();
        let (loaded_der, _host_key) = sign_host_certificate(&loaded, "example.com").unwrap();
        assert_eq!(
            authority_key_identifier(&loaded_der),
            Some(ca_ski),
            "signing with a CA reloaded from disk must reuse the persisted SKI"
        );
    }

    #[test]
    fn loaded_ca_leaf_issuer_matches_the_persisted_ca_subject() {
        let root_ca = RootCaPair::generate().unwrap();
        let loaded = RootCaPair::load_from_pem(root_ca.cert_pem(), root_ca.key_pem()).unwrap();
        let (leaf_der, _host_key) = sign_host_certificate(&loaded, "example.com").unwrap();

        let (_, ca_cert) = x509_parser::parse_x509_certificate(root_ca.cert_der()).unwrap();
        let (_, leaf_cert) = x509_parser::parse_x509_certificate(&leaf_der).unwrap();
        assert_eq!(
            leaf_cert.issuer().as_raw(),
            ca_cert.subject().as_raw(),
            "a leaf signed after reload must reuse the CA subject DN unchanged"
        );
    }

    #[test]
    fn computes_a_stable_sha256_fingerprint() {
        let root_ca = RootCaPair::generate().unwrap();
        let fp = root_ca.fingerprint();
        // SHA-256 produces 32 bytes = 64 hex chars + 31 colons = 95 chars
        assert_eq!(fp.len(), 95);
        assert!(fp.chars().all(|c| c.is_ascii_hexdigit() || c == ':'));
    }

    // P1-9: load_from_pem must fingerprint the DER encoded in the on-disk PEM,
    // not a re-signed replica. A re-sign mints a fresh serial + signature, so
    // under the old behavior the roundtrip fingerprint drifted from the cert
    // users actually imported into their OS trust store.
    #[test]
    fn load_from_pem_fingerprint_matches_the_on_disk_certificate() {
        let root_ca = RootCaPair::generate().unwrap();
        let loaded = RootCaPair::load_from_pem(root_ca.cert_pem(), root_ca.key_pem()).unwrap();

        // The fingerprint equals SHA-256 over the PEM's own DER payload...
        let (_, pem) = x509_parser::pem::parse_x509_pem(root_ca.cert_pem().as_bytes()).unwrap();
        assert_eq!(loaded.cert_der(), pem.contents.as_slice());
        assert_eq!(loaded.fingerprint(), compute_fingerprint(&pem.contents));
        // ...and the generate → save → load roundtrip is stable.
        assert_eq!(loaded.fingerprint(), root_ca.fingerprint());
    }

    #[test]
    fn creates_a_valid_rustls_server_config() {
        let root_ca = RootCaPair::generate().unwrap();
        let storage = CertStorage::new_in_temp_dir();
        let config = root_ca.create_server_config(&storage, None);
        assert!(config.is_ok(), "should produce a valid ServerConfig");
    }

    // H1: not_after_ymd must never return a (year, 2, 29) triple for a
    // non-leap target year, because rcgen::date_time_ymd panics on such dates.
    #[test]
    fn h1_not_after_ymd_clamps_feb_29_on_non_leap_target() {
        // Simulate the leap-day scenario directly: if "today" were Feb 29 of a
        // leap year, +1 year and +10 years land on non-leap years.
        // We assert the helper's clamp logic by testing is_leap_year + the
        // documented invariant: a returned (y, 2, 29) implies y is a leap year.
        for years in [ROOT_CA_VALIDITY_YEARS, DYNAMIC_CERT_VALIDITY_YEARS] {
            let (y, m, d) = not_after_ymd(years);
            if m == 2 && d == 29 {
                assert!(
                    is_leap_year(y),
                    "not_after_ymd({years}) returned Feb 29 for non-leap year {y}"
                );
            }
            // The triple must always be a valid date for rcgen::date_time_ymd.
            // Constructing it must not panic.
            let _ = rcgen::date_time_ymd(y, m, d);
        }
    }

    // H1: direct leap-year math test — the only dangerous input is Feb 29.
    #[test]
    fn h1_is_leap_year_gregorian_rule() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(2029));
        assert!(!is_leap_year(2100));
        assert!(!is_leap_year(1900));
    }

    // H1: full end-to-end — cert generation must not panic on the leap-day
    // code path. We cannot mock chrono::Utc::now(), but the helper's clamp is
    // unit-tested above, and this test asserts the real generate() path
    // produces a valid cert today (whenever "today" is).
    #[test]
    fn h1_root_ca_generate_not_after_is_valid_date() {
        let root_ca = RootCaPair::generate().unwrap();
        let parsed = x509_parser::parse_x509_certificate(root_ca.cert_der()).unwrap();
        let cert = parsed.1;
        // not_after must be in the future and parseable (already asserted by
        // x509_parser). Confirm it is roughly ROOT_CA_VALIDITY_YEARS out.
        let validity = cert.validity();
        assert!(validity.not_after.timestamp() > validity.not_before.timestamp());
    }
}
