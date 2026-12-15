//! One kind of connection for a viewing session, whichever way its viewer
//! came: an app's, which is a QUIC connection as it is, or a guest's
//! browser's, which is a WebTransport session on one (`crate::web`).
//!
//! The session asks the same things of both, by quinn's own names. An
//! app's answers are quinn's, with nothing between: its video goes out as
//! the very bytes the picture was cut into. Only a browser's datagrams are
//! written again, since each starts with its session's number.

use crate::web::session::Web;
use bytes::Bytes;
use quinn::{Connection, ConnectionError, RecvStream, SendDatagramError, SendStream, VarInt};
use std::{net::SocketAddr, sync::Arc, time::Duration};

#[derive(Clone)]
pub struct Conn {
    conn: Connection,
    web: Option<Arc<Web>>,
}

impl From<Connection> for Conn {
    fn from(conn: Connection) -> Self {
        Self { conn, web: None }
    }
}

impl Conn {
    pub(crate) fn web(conn: Connection, web: Arc<Web>) -> Self {
        Self {
            conn,
            web: Some(web),
        }
    }

    /// The QUIC connection of an app's viewer, for what only an app has: a
    /// key proved in TLS, the clipboard and files. `None` for a browser.
    pub fn app(&self) -> Option<&Connection> {
        self.web.is_none().then_some(&self.conn)
    }

    /// The SHA-256 of the certificate a browser was shown; `None` for an
    /// app.
    pub fn certificate(&self) -> Option<[u8; 32]> {
        Some(self.web.as_ref()?.certificate)
    }

    /// The caller proved its invite: a browser's session stops counting
    /// what it reads past against the limits for strangers.
    pub fn proved(&self) {
        if let Some(web) = &self.web {
            web.proved();
        }
    }

    /// The certificate that will take that one's place, once there is one
    /// (`crate::web::Door::next`).
    pub fn next_certificate(&self, now: u64) -> Option<[u8; 32]> {
        let web = self.web.as_ref()?;
        web.door.next(now).filter(|next| *next != web.certificate)
    }

    pub async fn accept_bi(&self) -> Result<(SendStream, RecvStream), ConnectionError> {
        match &self.web {
            None => self.conn.accept_bi().await,
            Some(web) => web.accept_bi().await,
        }
    }

    pub async fn accept_uni(&self) -> Result<RecvStream, ConnectionError> {
        match &self.web {
            None => self.conn.accept_uni().await,
            Some(web) => web.accept_uni().await,
        }
    }

    /// The largest datagram that fits now, a browser's less its session's
    /// number.
    pub fn max_datagram_size(&self) -> Option<usize> {
        let most = self.conn.max_datagram_size()?;
        Some(match &self.web {
            None => most,
            Some(web) => most.saturating_sub(web.mark_len()),
        })
    }

    pub fn send_datagram(&self, data: Bytes) -> Result<(), SendDatagramError> {
        match &self.web {
            None => self.conn.send_datagram(data),
            Some(web) => {
                let data = marked(web, data)?;
                self.conn.send_datagram(data)
            }
        }
    }

    pub async fn send_datagram_wait(&self, data: Bytes) -> Result<(), SendDatagramError> {
        match &self.web {
            None => self.conn.send_datagram_wait(data).await,
            Some(web) => {
                let data = marked(web, data)?;
                self.conn.send_datagram_wait(data).await
            }
        }
    }

    pub async fn read_datagram(&self) -> Result<Bytes, ConnectionError> {
        let Some(web) = &self.web else {
            return self.conn.read_datagram().await;
        };
        loop {
            tokio::select! {
                biased;
                why = web.closed() => return Err(why),
                datagram = self.conn.read_datagram() => {
                    // Another session's, which there is none of, or no
                    // HTTP datagram at all.
                    if let Some(datagram) = web.unmarked(datagram?) {
                        return Ok(datagram);
                    }
                }
            }
        }
    }

    pub fn datagram_send_buffer_space(&self) -> usize {
        self.conn.datagram_send_buffer_space()
    }

    /// Ends it, with a code and a reason the viewer reads either way.
    pub fn close(&self, code: VarInt, reason: &[u8]) {
        match &self.web {
            None => self.conn.close(code, reason),
            Some(web) => web.close(code, reason),
        }
    }

    pub async fn closed(&self) -> ConnectionError {
        match &self.web {
            None => self.conn.closed().await,
            Some(web) => web.closed().await,
        }
    }

    pub fn close_reason(&self) -> Option<ConnectionError> {
        match &self.web {
            None => self.conn.close_reason(),
            Some(web) => web.close_reason(),
        }
    }

    pub fn rtt(&self) -> Duration {
        self.conn.rtt()
    }

    pub fn stats(&self) -> quinn::ConnectionStats {
        self.conn.stats()
    }

    pub fn remote_address(&self) -> SocketAddr {
        self.conn.remote_address()
    }

    pub fn stable_id(&self) -> usize {
        self.conn.stable_id()
    }
}

/// A browser's datagram as it is sent. Nothing leaves a session that is
/// over, though its connection stays a moment for its end to be read.
fn marked(web: &Web, data: Bytes) -> Result<Bytes, SendDatagramError> {
    match web.close_reason() {
        Some(why) => Err(SendDatagramError::ConnectionLost(why)),
        None => Ok(web.marked(&data)),
    }
}

impl std::fmt::Debug for Conn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.web.is_some() {
            "Conn(browser)"
        } else {
            "Conn(app)"
        })
    }
}
