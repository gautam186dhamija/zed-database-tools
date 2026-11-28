use std::sync::Arc;

use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject as _},
};
use tokio_postgres_rustls::MakeRustlsConnect;
use zed_db_proto::{ConnectionSpec, TlsMode};

use crate::DriverError;

pub(crate) fn connector(spec: &ConnectionSpec) -> Result<MakeRustlsConnect, DriverError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|error| DriverError::Connect(error.to_string()))?;
    let config = if spec.tls == TlsMode::VerifyFull {
        builder
            .with_root_certificates(roots(spec.ca_file.as_deref())?)
            .with_no_client_auth()
    } else {
        // `prefer` and `require` mean what they do in libpq: encryption
        // without proof of who is on the other end.
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
            .with_no_client_auth()
    };
    Ok(MakeRustlsConnect::new(config))
}

/// The system's certificate authorities, plus those in `ca_file`.
pub(crate) fn root_certificates(
    ca_file: Option<&str>,
) -> Result<Vec<CertificateDer<'static>>, DriverError> {
    // A system certificate that cannot be used is left out, not an error.
    let mut found: Vec<_> = rustls_native_certs::load_native_certs()
        .certs
        .into_iter()
        .filter(|certificate| RootCertStore::empty().add(certificate.clone()).is_ok())
        .collect();
    if let Some(path) = ca_file {
        let failed =
            |error: String| DriverError::Connect(format!("cannot use ca_file {path}: {error}"));
        let certificates = CertificateDer::pem_file_iter(path)
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(|error| failed(error.to_string()))?;
        if certificates.is_empty() {
            return Err(failed("it contains no certificates".into()));
        }
        for certificate in certificates {
            RootCertStore::empty()
                .add(certificate.clone())
                .map_err(|error| failed(error.to_string()))?;
            found.push(certificate);
        }
    }
    Ok(found)
}

fn roots(ca_file: Option<&str>) -> Result<RootCertStore, DriverError> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(root_certificates(ca_file)?);
    Ok(roots)
}

#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
