//! HTTP client construction shared by the Notion, auth and updater clients, backed by
//! [`bitefoundry_runtime::tls`].
//!
//! On a network that inspects HTTPS (a corporate proxy), servers present certificates issued by a
//! private root. Besides the bundled and OS trust stores, clients built here trust the PEM
//! certificates named by `NOTION_EXTRA_CA_PEM`, `SSL_CERT_FILE` and `NODE_EXTRA_CA_CERTS`.
//!
//! Nothing here writes to stdout: `notion mcp` speaks JSON-RPC on it.

use std::error::Error as StdError;

use anyhow::Result;
use bitefoundry_runtime::tls::{self, ExtraCaConfig};

pub use bitefoundry_runtime::tls::{CaReport, TLS_UNTRUSTED_MARKER};

use crate::models::coded;

/// The variable owned by this tool: a PEM file path, or the PEM text itself.
pub const EXTRA_CA_ENV: &str = "NOTION_EXTRA_CA_PEM";

/// Returns the shared extra-CA TLS configuration for Notion clients.
pub fn extra_ca_config() -> ExtraCaConfig {
    ExtraCaConfig::new(EXTRA_CA_ENV)
}

/// Inspects configured extra CA sources in precedence order (for `notion doctor`).
pub fn inspect_ca_sources() -> Result<Vec<CaReport>> {
    tls::inspect_extra_cas(&extra_ca_config())
        .map_err(|err| coded("invalid_input", format!("{err:#}")))
}

/// A client builder that also trusts the extra root certificates. Fails when
/// `NOTION_EXTRA_CA_PEM` is set but cannot be loaded.
pub fn client_builder() -> Result<reqwest::ClientBuilder> {
    tls::client_builder(&extra_ca_config())
        .map_err(|err| coded("invalid_input", format!("{err:#}")))
}

/// Returns a recovery hint when `err`, or an error it wraps, is an untrusted-issuer failure.
pub fn tls_trust_hint(err: &(dyn StdError + 'static)) -> Option<String> {
    tls::is_unknown_issuer(err).then(|| tls::tls_trust_hint(EXTRA_CA_ENV))
}

/// Turns a failed request into an error whose message is `message`, followed by the trust hint
/// when the cause is an untrusted issuer.
pub fn transport_error(err: reqwest::Error, message: impl Into<String>) -> anyhow::Error {
    let mut message = message.into();
    if let Some(hint) = tls_trust_hint(&err) {
        message.push('\n');
        message.push_str(&hint);
    }
    anyhow::Error::new(err).context(message)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use anyhow::anyhow;

    use super::*;

    // Self-signed test roots (certificates only), valid until 2126.
    const TEST_ROOT_A: &str = "-----BEGIN CERTIFICATE-----\n\
MIIBmTCCAT+gAwIBAgIUQASxcLqbTK53zimIfCDkEgcQVVYwCgYIKoZIzj0EAwIw\n\
ITEfMB0GA1UEAwwWbm90aW9uLWNsaSB0ZXN0IHJvb3QgQTAgFw0yNjExMjMwNzQ5\n\
MjBaGA8yMTI2MTAzMDA3NDkyMFowITEfMB0GA1UEAwwWbm90aW9uLWNsaSB0ZXN0\n\
IHJvb3QgQTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABJTdKJFfrlLddi2yoryy\n\
f4LZfwrYvGwq/ggIi8Js817u4wWu+UNALkBzVcSSVuGY6yrZ9Ja5879mvyqTB89t\n\
RrijUzBRMB0GA1UdDgQWBBSm/pSbv10mVdLRjg4CG+j5RVyYIjAfBgNVHSMEGDAW\n\
gBSm/pSbv10mVdLRjg4CG+j5RVyYIjAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49\n\
BAMCA0gAMEUCIQDHR+HQTfDha4hKFHoAVWqy6mocd+7KS0t6LX1rBFnx1AIgNSaa\n\
Lenw0Rn7IX0blcdybNoeWcybVI6xMmOqIP+PSZ0=\n\
-----END CERTIFICATE-----\n";
    const TEST_ROOT_B: &str = "-----BEGIN CERTIFICATE-----\n\
MIIBmDCCAT+gAwIBAgIUM0VSwYfItuHvPQR+VnOEHJeedXcwCgYIKoZIzj0EAwIw\n\
ITEfMB0GA1UEAwwWbm90aW9uLWNsaSB0ZXN0IHJvb3QgQjAgFw0yNjExMjMwNzQ5\n\
MjBaGA8yMTI2MTAzMDA3NDkyMFowITEfMB0GA1UEAwwWbm90aW9uLWNsaSB0ZXN0\n\
IHJvb3QgQjBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABNkw5xb6RK7jU96F2WV8\n\
CgdyA/uoIpPd493r8AWLI6b+glLlvzY9KMyJwWTplcjQer46TOzUZwA9ilyn44Un\n\
vkyjUzBRMB0GA1UdDgQWBBS2Gj9XimD3VTGPa6S0vuQ2L+SRqzAfBgNVHSMEGDAW\n\
gBS2Gj9XimD3VTGPa6S0vuQ2L+SRqzAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49\n\
BAMCA0cAMEQCIEaX+qVJDf1MKJd2ZGMhP9KhVkFxVJz19Bjiut4NDdiFAiBhJMIC\n\
ML51SCZp6W9ArN6b813CPGlfCIJiMUsrQFjm5Q==\n\
-----END CERTIFICATE-----\n";

    fn fake_env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_string())
        }
    }

    fn pem_file(contents: &str) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(contents.as_bytes()).unwrap();
        file.flush().unwrap();
        file
    }

    #[test]
    fn extra_ca_bundle_and_inline_pem_load_and_build() {
        let cfg = extra_ca_config();
        let bundle = pem_file(&format!("{TEST_ROOT_A}{TEST_ROOT_B}"));
        let single = pem_file(TEST_ROOT_B);
        let bundle_path = bundle.path().display().to_string();
        let single_path = single.path().display().to_string();

        let (builder, reports) = tls::client_builder_with(
            &cfg,
            fake_env(&[
                (EXTRA_CA_ENV, &bundle_path),
                ("NODE_EXTRA_CA_CERTS", &single_path),
            ]),
        )
        .unwrap();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].env_var, EXTRA_CA_ENV);
        assert_eq!(reports[0].loaded_certs, 2);
        assert_eq!(reports[1].env_var, "NODE_EXTRA_CA_CERTS");
        assert_eq!(reports[1].loaded_certs, 1);
        builder.build().unwrap();

        let (builder, reports) =
            tls::client_builder_with(&cfg, fake_env(&[(EXTRA_CA_ENV, TEST_ROOT_A)])).unwrap();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].source, "inline PEM");
        assert_eq!(reports[0].loaded_certs, 1);
        builder.build().unwrap();
    }

    #[test]
    fn bad_notion_source_is_an_error_and_bad_shared_source_is_skipped() {
        let cfg = extra_ca_config();
        let garbage = pem_file("this is not a certificate\n");
        let garbage_path = garbage.path().display().to_string();
        let good = pem_file(TEST_ROOT_A);
        let good_path = good.path().display().to_string();

        let err = tls::client_builder_with(&cfg, fake_env(&[(EXTRA_CA_ENV, &garbage_path)]))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(EXTRA_CA_ENV) && err.contains(&garbage_path),
            "{err}"
        );

        let err =
            tls::client_builder_with(&cfg, fake_env(&[(EXTRA_CA_ENV, "does-not-exist/ca.pem")]))
                .unwrap_err()
                .to_string();
        assert!(err.contains("cannot read file"), "{err}");

        let (builder, reports) = tls::client_builder_with(
            &cfg,
            fake_env(&[
                (EXTRA_CA_ENV, &good_path),
                ("SSL_CERT_FILE", &garbage_path),
                ("NODE_EXTRA_CA_CERTS", "does-not-exist/ca.pem"),
            ]),
        )
        .unwrap();
        assert_eq!(reports[0].loaded_certs, 1);
        assert_eq!(reports[1].loaded_certs, 0);
        assert!(!reports[1].warnings.is_empty());
        assert_eq!(reports[2].loaded_certs, 0);
        assert!(!reports[2].warnings.is_empty());
        builder.build().unwrap();
    }

    #[test]
    fn trust_hint_finds_unknown_issuer_and_is_absent_for_other_failures() {
        let unknown_issuer =
            || rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer);
        let wrapped = anyhow::Error::new(unknown_issuer())
            .context("error sending request")
            .context("Notion API request failed: GET https://api.notion.com/v1/users/me");
        let as_std: &(dyn StdError + 'static) = wrapped.as_ref();
        let hint = tls_trust_hint(as_std).expect("unknown issuer gets the hint");
        assert!(
            hint.starts_with(TLS_UNTRUSTED_MARKER) && hint.contains(EXTRA_CA_ENV),
            "{hint}"
        );

        let io = std::io::Error::new(std::io::ErrorKind::InvalidData, unknown_issuer());
        let wrapped = anyhow::Error::new(io).context("client error (Connect)");
        let as_std: &(dyn StdError + 'static) = wrapped.as_ref();
        assert!(tls_trust_hint(as_std).is_some());

        let opaque = anyhow!("invalid peer certificate: UnknownIssuer").context("connect");
        let as_std: &(dyn StdError + 'static) = opaque.as_ref();
        assert!(tls_trust_hint(as_std).is_some());

        let timeout = std::io::Error::new(std::io::ErrorKind::TimedOut, "operation timed out");
        let wrapped = anyhow::Error::new(timeout).context("Notion API request failed");
        let as_std: &(dyn StdError + 'static) = wrapped.as_ref();
        assert_eq!(tls_trust_hint(as_std), None);

        let expired = rustls::Error::InvalidCertificate(rustls::CertificateError::Expired);
        assert_eq!(tls_trust_hint(&expired), None);
    }
}
