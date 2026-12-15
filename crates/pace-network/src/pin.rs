//! TLS certificate verifiers that pin public keys instead of walking a
//! certificate chain. The handshake signature is still checked, so a peer
//! must hold the private key of the certificate it shows.

use crate::identity::Fingerprint;
use rustls::{
    DigitallySignedStruct, DistinguishedName, Error, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{WebPkiSupportedAlgorithms, verify_tls13_signature},
    server::danger::{ClientCertVerified, ClientCertVerifier},
};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use std::{
    fmt,
    sync::{Arc, Mutex},
};

/// Decides whether a client key may connect. Called during the handshake.
pub type ClientPolicy = Arc<dyn Fn(&Fingerprint) -> bool + Send + Sync>;

/// How a viewer decides whether a host is the right one.
#[derive(Clone)]
pub enum ServerTrust {
    /// Only this key. Anything else fails the handshake.
    Pinned(Fingerprint),
    /// Accept whatever key is shown and report it, for a first connection.
    /// The caller must show or store the fingerprint before trusting the
    /// session with anything.
    FirstUse,
}

fn fingerprint_of(cert: &CertificateDer<'_>) -> Result<Fingerprint, Error> {
    Fingerprint::of_certificate(cert)
        .map_err(|_| Error::InvalidCertificate(rustls::CertificateError::BadEncoding))
}

fn refused() -> Error {
    Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure)
}

pub(crate) struct PinnedClients {
    pub policy: ClientPolicy,
    pub algorithms: WebPkiSupportedAlgorithms,
    /// The last key that was turned away, so the host can tell its owner
    /// which fingerprint to authorize.
    pub last_refused: Arc<Mutex<Option<Fingerprint>>>,
}

impl fmt::Debug for PinnedClients {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PinnedClients")
    }
}

impl ClientCertVerifier for PinnedClients {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        let fp = fingerprint_of(end_entity)?;
        if (self.policy)(&fp) {
            Ok(ClientCertVerified::assertion())
        } else {
            *self.last_refused.lock().unwrap() = Some(fp);
            Err(refused())
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.2 isn't offered".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

pub(crate) struct PinnedServer {
    pub trust: ServerTrust,
    pub algorithms: WebPkiSupportedAlgorithms,
}

impl fmt::Debug for PinnedServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PinnedServer")
    }
}

impl ServerCertVerifier for PinnedServer {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let fp = fingerprint_of(end_entity)?;
        match &self.trust {
            ServerTrust::Pinned(expected) if *expected != fp => Err(refused()),
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.2 isn't offered".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
