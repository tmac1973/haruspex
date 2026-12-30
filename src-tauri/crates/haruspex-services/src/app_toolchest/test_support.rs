//! Certificates for the tests: an authority of one's own, and servers with
//! certificates it signed.

use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa,
    KeyPair, KeyUsagePurpose,
};
use time::{Duration, OffsetDateTime};

use crate::owner::tls::{server_config, Identity};
use crate::owner::tls_listen::serve;
pub use crate::owner::tls_listen::Serving;

pub struct Authority(CertifiedIssuer<'static, KeyPair>);

impl Authority {
    pub fn new() -> Self {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        let name = format!("Test authority {}", uuid::Uuid::new_v4());
        params.distinguished_name.push(DnType::CommonName, name);
        Self(CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap())
    }

    pub fn pem(&self) -> String {
        self.0.pem()
    }

    /// A certificate for this computer, which ends `days` from now.
    fn issue(&self, days: i64) -> Arc<rustls::ServerConfig> {
        let names = ["localhost".to_string(), "127.0.0.1".to_string()];
        let mut params = CertificateParams::new(names).unwrap();
        let now = OffsetDateTime::now_utc();
        params.not_before = now - Duration::days(30);
        params.not_after = now + Duration::days(days);
        // macOS refuses a server's certificate that doesn't say it is for one.
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let key = KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.0).unwrap();
        server_config(&Identity {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
            names: Vec::new(),
            not_after: 0,
            fingerprint: String::new(),
        })
        .unwrap()
    }

    /// Serve `app` over HTTPS on this computer; plain HTTP is redirected.
    pub async fn serve(&self, app: axum::Router) -> Serving {
        self.serve_for(30, app).await
    }

    /// [`Self::serve`] with a certificate that ends `days` from now.
    pub async fn serve_for(&self, days: i64, app: axum::Router) -> Serving {
        serve("test", 0, false, self.issue(days), |_| app)
            .await
            .unwrap()
    }
}
