//! Which protocols a caller's first TLS message offers: what decides, at
//! the guest port, whether an app or a browser is calling, before either's
//! TLS begins (`super::tls`).
//!
//! These are a stranger's bytes, read before anything is known of who
//! sends them. Nothing here is kept, allocated by a length the caller
//! names, or believed: the answer picks one of two TLS setups, and each
//! then reads the whole message for itself and holds the caller to its own
//! rules.

/// Most bytes of a ClientHello that are waited for. A browser's is under
/// two thousand, a post-quantum key share included.
pub const MAX_HELLO: usize = 8 * 1024;

/// What the bytes so far say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// The message is not whole yet.
    More,
    /// It offers Pace Remote's own protocol: an app, or anything that says
    /// it is one, whatever else it offers.
    App,
    /// It offers HTTP/3 and not Pace Remote's own: a browser.
    Web,
    /// It offers neither, or is not a ClientHello. The app's TLS setup
    /// turns it away as it always has.
    Neither,
}

/// The bytes after a length of `N` bytes, big-endian, and the rest.
fn taken<const N: usize>(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = bytes.split_first_chunk::<N>()?;
    let length = length
        .iter()
        .fold(0usize, |all, byte| all << 8 | usize::from(*byte));
    rest.split_at_checked(length)
}

/// Reads the start of a caller's handshake.
pub fn offer(bytes: &[u8]) -> Offer {
    let Some((&[kind, a, b, c], rest)) = bytes.split_first_chunk::<4>() else {
        return match bytes.first() {
            None | Some(1) => Offer::More,
            Some(_) => Offer::Neither,
        };
    };
    let length = usize::from(a) << 16 | usize::from(b) << 8 | usize::from(c);
    // 1 is client_hello, the only message a caller may open with.
    if kind != 1 || length > MAX_HELLO - 4 {
        return Offer::Neither;
    }
    let Some(hello) = rest.get(..length) else {
        return Offer::More;
    };
    let mut offer = Offer::Neither;
    for name in names(hello).into_iter().flatten() {
        match name {
            name if name == pace_protocol::ALPN => return Offer::App,
            b"h3" => offer = Offer::Web,
            _ => {}
        }
    }
    offer
}

/// The protocol names a ClientHello's body offers (RFC 8446, section
/// 4.1.2; RFC 7301, section 3.1).
fn names(hello: &[u8]) -> Option<impl Iterator<Item = &[u8]>> {
    // The old version, and the random.
    let rest = hello.get(34..)?;
    let (_session, rest) = taken::<1>(rest)?;
    let (_suites, rest) = taken::<2>(rest)?;
    let (_compression, rest) = taken::<1>(rest)?;
    let (mut extensions, _) = taken::<2>(rest)?;
    while let Some((&[a, b], rest)) = extensions.split_first_chunk::<2>() {
        let (body, rest) = taken::<2>(rest)?;
        // application_layer_protocol_negotiation
        if (a, b) == (0, 16) {
            let (mut list, _) = taken::<2>(body)?;
            return Some(std::iter::from_fn(move || {
                let (name, rest) = taken::<1>(list)?;
                list = rest;
                Some(name)
            }));
        }
        extensions = rest;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ClientHello that offers `protocols`.
    fn hello(protocols: &[&[u8]]) -> Vec<u8> {
        let with_length = |body: &[u8]| {
            let mut out = (body.len() as u16).to_be_bytes().to_vec();
            out.extend_from_slice(body);
            out
        };
        let mut list = Vec::new();
        for name in protocols {
            list.push(name.len() as u8);
            list.extend_from_slice(name);
        }
        let mut extensions = vec![0, 43, 0, 3, 2, 3, 4];
        extensions.extend_from_slice(&[0, 16]);
        extensions.extend(with_length(&with_length(&list)));
        let mut body = vec![3, 3];
        body.extend_from_slice(&[7; 32]);
        body.push(0);
        body.extend_from_slice(&[0, 2, 0x13, 1]);
        body.extend_from_slice(&[1, 0]);
        body.extend(with_length(&extensions));
        let mut out = vec![1, 0];
        out.extend(with_length(&body));
        out
    }

    /// The name decides, however the message is cut up on its way, and an
    /// app that also names HTTP/3 is an app.
    #[test]
    fn the_protocol_offered_picks_the_path() {
        let app = pace_protocol::ALPN;
        for (offered, expected) in [
            (&[app][..], Offer::App),
            (&[&b"h3"[..]], Offer::Web),
            (&[&b"h3"[..], app], Offer::App),
            (&[&b"h2"[..], b"http/1.1"], Offer::Neither),
            (&[], Offer::Neither),
        ] {
            let whole = hello(offered);
            assert_eq!(offer(&whole), expected);
            for cut in 0..whole.len() {
                assert_eq!(offer(&whole[..cut]), Offer::More, "cut at {cut}");
            }
        }
        // Not a ClientHello, one longer than any honest one, and lengths
        // that run past its end.
        assert_eq!(offer(&[2, 0, 0, 4]), Offer::Neither);
        assert_eq!(offer(&[1, 0xff, 0xff, 0xff]), Offer::Neither);
        let mut torn = hello(&[b"h3"]);
        let end = torn.len();
        torn[end - 3] = 200;
        assert_eq!(offer(&torn), Offer::Neither);
    }
}
