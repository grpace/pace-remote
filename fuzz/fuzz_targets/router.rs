//! Answers from the local network's router, which anyone on that network
//! can send or forge: PCP and NAT-PMP replies, an SSDP answer, a UPnP
//! device description and its HTTP replies, and the mappings in them
//! (docs/architecture.md, "Opening the Door"). Whatever comes back must
//! never point this computer's requests away from its own gateway.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_network::portmap::{pcp, upnp};
use std::net::Ipv4Addr;

fuzz_target!(|data: &[u8]| {
    // The nonce and port a reply must echo, taken from where it would
    // echo them, so a reply can be read past those checks.
    let nonce: [u8; 12] = std::array::from_fn(|i| data.get(24 + i).copied().unwrap_or(0));
    let port = data
        .get(40..42)
        .map_or(0, |p| u16::from_be_bytes([p[0], p[1]]));
    let _ = pcp::read_pcp(data, &nonce, port);
    let _ = pcp::read_pcp_v6(data, &nonce, port);
    let nat_port = data
        .get(8..10)
        .map_or(0, |p| u16::from_be_bytes([p[0], p[1]]));
    let _ = pcp::read_natpmp(data, nat_port);
    let _ = pcp::read_outside(data);

    let gateway = Ipv4Addr::new(192, 168, 1, 1);
    if let Some((status, body)) = upnp::fuzzing::body_of(data) {
        let _ = status;
        let _ = upnp::fuzzing::read_entry(&body);
        let _ = upnp::fuzzing::tag(&body, "errorCode");
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Some(location) = upnp::ssdp_location(text)
        && let Some((port, path)) = upnp::on_gateway(location, gateway)
    {
        assert!(port != 0 && path.starts_with('/'));
    }
    if let Some(igd) = upnp::find_service(text, gateway, 5000) {
        assert_eq!(
            igd.gateway, gateway,
            "a description sent the calls elsewhere"
        );
        assert!(!igd.path.chars().any(|c| c.is_control() || c == ' '));
    }
    let _ = upnp::find_firewall(text, 5000);
    let _ = upnp::port_and_path(text);
    let _ = upnp::fuzzing::read_entry(text);
});
