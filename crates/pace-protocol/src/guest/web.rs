//! A guest in a web browser (docs/protocol.md, section 10.10, "A guest in
//! a browser"): what its exchange has of its own, as bytes both ends
//! write the same.
//!
//! A browser reaches the computer by WebTransport, on the guest port an
//! app uses. It holds no certificate and gives its page no TLS exporter,
//! so where an app's proofs are bound to the connection's two device keys
//! and its exporter value, a browser's are bound to the one thing it
//! checked before anything was sent (the computer's certificate, by the
//! hash in the link), to a key the browser keeps, and to the two messages
//! of this very exchange. Every label differs from an app's and from a
//! joining machine's, so a proof made for one is never one for another.
//!
//! No hashing here: each end has its own library for it.

/// Where a browser asks for its session, after the computer's address.
pub const PATH: &str = "/paceremote/guest";

/// The origin the project's guest page is served from: the one a computer
/// takes a browser from unless its owner names another, and the start of
/// every invite's link (`crate::guest::PAGE`), so the two can't part.
/// `scripts/build-web.sh` reads it here to say where the page goes. It
/// must serve nothing but that page (docs/development.md, "Publishing the Guest Page"): any
/// script of the same origin could use what the page keeps.
#[macro_export]
macro_rules! guest_origin {
    () => {
        "https://remote.greg.tech"
    };
}

/// [`guest_origin!`], as a value.
pub const ORIGIN: &str = crate::guest_origin!();

/// What the SPAKE2 password of a browser's exchange starts with, before
/// the invite's number (4 bytes, big-endian) and its secret.
pub const PASSWORD: &[u8] = b"paceremote guest web v1\0";

/// What the browser's proof is made over, before the binding.
pub const DEVICE_LABEL: &[u8] = b"paceremote guest web device";
/// What the computer's is.
pub const HOST_LABEL: &[u8] = b"paceremote guest web host";

/// What the browser's key signs, before the binding: so the signature can
/// pass for nothing else that key is asked to sign.
pub const SIGNED: &[u8] = b"paceremote guest web key v1\0";

const BINDING: &[u8] = b"paceremote guest web binding v1\0";

/// Bytes of a SPAKE2 message: one side byte and a point.
pub const PAKE_LEN: usize = 33;

/// Most certificates a link names: the one shown now, and the one that
/// takes its place soon.
pub const MAX_CERTIFICATES: usize = 2;

/// The SPAKE2 password for `invite` and its `secret`.
pub fn password(invite: u32, secret: &[u8; super::SECRET_BYTES]) -> Vec<u8> {
    let mut out = PASSWORD.to_vec();
    out.extend_from_slice(&invite.to_be_bytes());
    out.extend_from_slice(secret);
    out
}

/// What the binding is the SHA-256 of: the certificate the browser
/// pinned and the key it proves, each by its own SHA-256, then the two
/// SPAKE2 messages as they were sent. The binding stands where an app's
/// exporter value does. `None` for a message that is not one whole SPAKE2
/// message, so that no two exchanges ever read the same.
pub fn binding(
    certificate: &[u8; 32],
    browser: &[u8; 32],
    from_browser: &[u8],
    from_host: &[u8],
) -> Option<Vec<u8>> {
    if from_browser.len() != PAKE_LEN || from_host.len() != PAKE_LEN {
        return None;
    }
    let mut out = Vec::with_capacity(BINDING.len() + 64 + 2 * PAKE_LEN);
    out.extend_from_slice(BINDING);
    out.extend_from_slice(certificate);
    out.extend_from_slice(browser);
    out.extend_from_slice(from_browser);
    out.extend_from_slice(from_host);
    Some(out)
}

/// The message the browser's key signs, for `binding` (its SHA-256).
pub fn signed(binding: &[u8; 32]) -> Vec<u8> {
    let mut out = SIGNED.to_vec();
    out.extend_from_slice(binding);
    out
}

/// A certificate's SHA-256 as a link carries it: base64url, no padding.
pub fn certificate_text(hash: &[u8; 32]) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    URL_SAFE_NO_PAD.encode(hash)
}

/// The reverse of [`certificate_text`].
pub fn certificate_of(text: &str) -> Option<[u8; 32]> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    URL_SAFE_NO_PAD.decode(text).ok()?.try_into().ok()
}
