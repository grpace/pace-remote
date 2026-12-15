//! Two TLS setups on one port: an app's, with a key proved on both sides,
//! and a browser's, with the computer's web certificate and nothing asked
//! of the caller. The ClientHello's protocol list picks one
//! (`super::hello`), and quinn, which has no way to pick, is given this in
//! place of either.
//!
//! The pick gives a caller nothing. The setup it lands in reads the same
//! bytes from the start and accepts its own protocol alone, so a caller
//! that names one and speaks the other fails its handshake; and what each
//! kind of caller may do after it is decided by the kind of connection it
//! then has (`crate::Listener`), never by what it claimed.

use super::hello::{self, Offer};
use quinn::crypto::{
    ExportKeyingMaterialError, HeaderKey, KeyPair, Keys, PacketKey, ServerConfig, Session,
    UnsupportedVersion, rustls::QuicServerConfig,
};
use quinn_proto::{
    ConnectionId, Side, TransportError, TransportErrorCode,
    transport_parameters::TransportParameters,
};
use std::{any::Any, sync::Arc};

/// The setups a guest port picks from. With no `web`, every caller is an
/// app's.
pub(crate) struct Choice {
    pub app: Arc<QuicServerConfig>,
    pub web: Arc<QuicServerConfig>,
}

impl ServerConfig for Choice {
    fn initial_keys(
        &self,
        version: u32,
        dst_cid: &ConnectionId,
    ) -> Result<Keys, UnsupportedVersion> {
        // The same for every QUIC connection of this version: no TLS yet.
        ServerConfig::initial_keys(&*self.app, version, dst_cid)
    }

    fn retry_tag(&self, version: u32, orig_dst_cid: &ConnectionId, packet: &[u8]) -> [u8; 16] {
        self.app.retry_tag(version, orig_dst_cid, packet)
    }

    fn start_session(
        self: Arc<Self>,
        version: u32,
        params: &TransportParameters,
    ) -> Box<dyn Session> {
        Box::new(Choosing {
            choice: self,
            version,
            params: *params,
            heard: Vec::new(),
            chosen: None,
        })
    }
}

/// A connection whose ClientHello is still arriving, and then whichever
/// setup it picked.
struct Choosing {
    choice: Arc<Choice>,
    version: u32,
    params: TransportParameters,
    /// What has arrived of the ClientHello: [`hello::MAX_HELLO`] at most.
    heard: Vec<u8>,
    chosen: Option<Box<dyn Session>>,
}

impl Session for Choosing {
    fn initial_keys(&self, dst_cid: &ConnectionId, side: Side) -> Keys {
        match &self.chosen {
            Some(chosen) => chosen.initial_keys(dst_cid, side),
            // `version` is one the endpoint took: it asked for these same
            // keys before it made the session.
            None => ServerConfig::initial_keys(&*self.choice.app, self.version, dst_cid)
                .expect("a version this computer speaks"),
        }
    }

    fn read_handshake(&mut self, buf: &[u8]) -> Result<bool, TransportError> {
        if let Some(chosen) = &mut self.chosen {
            return chosen.read_handshake(buf);
        }
        if self.heard.len() + buf.len() > hello::MAX_HELLO {
            return Err(TransportError {
                code: TransportErrorCode::CRYPTO_BUFFER_EXCEEDED,
                frame: None,
                reason: "a ClientHello longer than any is".to_owned(),
            });
        }
        self.heard.extend_from_slice(buf);
        let config = match hello::offer(&self.heard) {
            Offer::More => return Ok(false),
            Offer::Web => &self.choice.web,
            Offer::App | Offer::Neither => &self.choice.app,
        };
        let mut chosen = config.clone().start_session(self.version, &self.params);
        let ready = chosen.read_handshake(&std::mem::take(&mut self.heard));
        self.chosen = Some(chosen);
        ready
    }

    fn write_handshake(&mut self, buf: &mut Vec<u8>) -> Option<Keys> {
        self.chosen.as_mut()?.write_handshake(buf)
    }

    fn transport_parameters(&self) -> Result<Option<TransportParameters>, TransportError> {
        match &self.chosen {
            Some(chosen) => chosen.transport_parameters(),
            None => Ok(None),
        }
    }

    fn handshake_data(&self) -> Option<Box<dyn Any>> {
        self.chosen.as_ref()?.handshake_data()
    }

    fn peer_identity(&self) -> Option<Box<dyn Any>> {
        self.chosen.as_ref()?.peer_identity()
    }

    fn early_crypto(&self) -> Option<(Box<dyn HeaderKey>, Box<dyn PacketKey>)> {
        self.chosen.as_ref()?.early_crypto()
    }

    fn early_data_accepted(&self) -> Option<bool> {
        self.chosen.as_ref()?.early_data_accepted()
    }

    fn is_handshaking(&self) -> bool {
        self.chosen.as_ref().is_none_or(|c| c.is_handshaking())
    }

    fn next_1rtt_keys(&mut self) -> Option<KeyPair<Box<dyn PacketKey>>> {
        self.chosen.as_mut()?.next_1rtt_keys()
    }

    fn is_valid_retry(&self, orig_dst_cid: &ConnectionId, header: &[u8], payload: &[u8]) -> bool {
        self.chosen
            .as_ref()
            .is_some_and(|c| c.is_valid_retry(orig_dst_cid, header, payload))
    }

    fn export_keying_material(
        &self,
        output: &mut [u8],
        label: &[u8],
        context: &[u8],
    ) -> Result<(), ExportKeyingMaterialError> {
        self.chosen
            .as_ref()
            .ok_or(ExportKeyingMaterialError)?
            .export_keying_material(output, label, context)
    }
}

/// Whether a finished handshake was a browser's: its TLS agreed on HTTP/3,
/// which only the browser's setup accepts.
pub(crate) fn is_web(conn: &quinn::Connection) -> bool {
    conn.handshake_data()
        .and_then(|data| data.downcast::<quinn::crypto::rustls::HandshakeData>().ok())
        .is_some_and(|data| data.protocol.as_deref() == Some(b"h3"))
}
