//! A server's own certificate authority, which nobody but its users trusts.
//!
//! App Toolchest signs its certificate with one it made itself. Once a person
//! has compared its fingerprint, the connection keeps it
//! ([`super::server_config::McpServerConfig::own_ca`]) and trusts it beside
//! the public ones, for that server's address alone.

use base64::Engine;
use reqwest::redirect::Policy;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;

/// One certificate that can sign others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnCa(CertificateDer<'static>);

impl OwnCa {
    /// The certificate in `pem`. More than one is refused: a person compares
    /// one fingerprint, so there may be nothing beside it that they don't see.
    pub fn parse(pem: &str) -> Result<Self, String> {
        let bad = || "That isn't one certificate.".to_string();
        let mut all = CertificateDer::pem_slice_iter(pem.as_bytes());
        let first = all.next().ok_or_else(bad)?.map_err(|_| bad())?;
        if all.next().is_some() {
            return Err(bad());
        }
        rustls::RootCertStore::empty()
            .add(first.clone())
            .map_err(|_| bad())?;
        Ok(Self(first))
    }

    /// Written the same way each time, whatever it was read from.
    pub fn pem(&self) -> String {
        let text = base64::engine::general_purpose::STANDARD.encode(&self.0);
        let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
        for line in text.as_bytes().chunks(64) {
            pem.push_str(&String::from_utf8_lossy(line));
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
        pem
    }

    /// SHA-256, as browsers and App Toolchest show it (`AB:CD:…`).
    pub fn fingerprint(&self) -> String {
        crate::hash_util::fingerprint(&self.0)
    }

    pub fn certificate(&self) -> Result<reqwest::Certificate, reqwest::Error> {
        reqwest::Certificate::from_der(&self.0)
    }
}

/// `builder`, which may also reach a server whose certificate `pem` signed.
pub fn trust(
    builder: reqwest::ClientBuilder,
    pem: Option<&str>,
) -> Result<reqwest::ClientBuilder, String> {
    Ok(match pem {
        Some(pem) => builder.tls_certs_merge([OwnCa::parse(pem)?
            .certificate()
            .map_err(|e| e.to_string())?]),
        None => builder,
    })
}

/// Whether two addresses have the same scheme, host and port.
pub fn same_origin(a: &str, b: &str) -> bool {
    let origin = |url: &str| reqwest::Url::parse(url.trim()).ok().map(|u| u.origin());
    origin(a).is_some_and(|a| Some(a) == origin(b))
}

/// Follow redirects only within the origin of `url`, so that a client which
/// trusts its authority never talks to another server.
pub fn stay_at(url: &str) -> Policy {
    let home = url.to_string();
    Policy::custom(move |attempt| {
        if attempt.previous().len() > 5 {
            attempt.error("too many redirects")
        } else if same_origin(attempt.url().as_str(), &home) {
            attempt.follow()
        } else {
            attempt.error("the server sent the connection to another address")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_toolchest::test_support::Authority;

    #[test]
    fn exactly_one_certificate_is_read_and_written_the_same_way() {
        let pem = Authority::new().pem();
        let ca = OwnCa::parse(&format!("a note\n{pem}")).unwrap();
        assert_eq!(OwnCa::parse(&ca.pem()).unwrap(), ca);
        assert_eq!(ca.fingerprint().len(), 32 * 3 - 1);
        let two = format!("{pem}{}", Authority::new().pem());
        for bad in [
            "",
            "nonsense",
            two.as_str(),
            "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
        ] {
            assert!(OwnCa::parse(bad).is_err(), "{bad}");
        }
    }
}
