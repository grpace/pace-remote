//! What a browser says at the guest port before it has proved anything
//! (docs/protocol.md, section 10.10, "A guest in a browser"): its first
//! TLS message, read for the protocols it offers before either TLS setup
//! is chosen, then its HTTP/3 settings, the request that opens its
//! session, and what follows that request on its stream. Anyone who can
//! reach the port sends these. None may panic, keep more than the one
//! frame it reads, or take the guest port's choice away from TLS.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_network::web::{h3, hello};

fuzz_target!(|data: &[u8]| {
    // The offer, from every prefix a packet could end at.
    let whole = hello::offer(data);
    if whole == hello::Offer::More {
        assert!(data.len() < hello::MAX_HELLO);
    }
    let _ = h3::takes_datagrams(data);
    if data.len() <= h3::MAX_REQUEST
        && let Ok(request) = h3::request(data)
    {
        let _ = request.is_web_transport();
    }
    // The request's stream, in two pieces split where the data says.
    let cut = data.first().map_or(0, |b| usize::from(*b) % (data.len() + 1));
    let mut capsules = h3::Capsules::default();
    if capsules.push(&data[..cut]).is_ok() {
        let _ = capsules.push(&data[cut..]);
    }
    let mut at = 0;
    while let Some((_, used)) = h3::number(&data[at..]) {
        at += used;
    }
});
