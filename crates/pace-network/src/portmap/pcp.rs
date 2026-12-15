//! PCP (RFC 6887) and NAT-PMP (RFC 6886): one UDP request to the gateway's
//! port 5351 and one answer. Every request here maps UDP to the guest
//! port; there is no field for any other protocol.

use super::{Target, six};
use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6},
    time::Duration,
};
use tokio::{net::UdpSocket, time::Instant};

/// The port routers hear both on.
pub const PORT: u16 = 5351;

const PCP_VERSION: u8 = 2;
const PCP_MAP: u8 = 1;
const PCP_REQUEST_LEN: usize = 60;
const UDP: u8 = 17;

pub const SUCCESS: u8 = 0;
pub const UNSUPPORTED_VERSION: u8 = 1;

/// How long to wait for each of the two tries.
const WAITS: [Duration; 2] = [Duration::from_millis(250), Duration::from_millis(500)];

/// A socket that hears only the gateway.
pub async fn socket(target: Target) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((target.local, 0)).await?;
    socket.connect((target.gateway, PORT)).await?;
    Ok(socket)
}

/// Sends `request` and waits for an answer `read` accepts. `None` when
/// nothing answered.
async fn ask<T>(
    socket: &UdpSocket,
    request: &[u8],
    mut read: impl FnMut(&[u8]) -> Option<T>,
) -> Option<T> {
    let mut buffer = [0u8; 1100];
    for wait in WAITS {
        socket.send(request).await.ok()?;
        let until = Instant::now() + wait;
        loop {
            match tokio::time::timeout_at(until, socket.recv(&mut buffer)).await {
                Err(_) => break,
                // The port is closed there: no use asking again.
                Ok(Err(_)) => return None,
                Ok(Ok(n)) => {
                    if let Some(answer) = read(&buffer[..n]) {
                        return Some(answer);
                    }
                }
            }
        }
    }
    None
}

fn mapped(ip: Ipv4Addr) -> [u8; 16] {
    ip.to_ipv6_mapped().octets()
}

/// A PCP MAP request for UDP to `port`, asking for `external` outside.
/// A `lifetime` of 0 takes the mapping away.
pub fn pcp_request(
    client: Ipv4Addr,
    nonce: &[u8; 12],
    port: u16,
    external: u16,
    lifetime: u32,
) -> [u8; PCP_REQUEST_LEN] {
    request(
        mapped(client),
        mapped(Ipv4Addr::UNSPECIFIED),
        nonce,
        port,
        external,
        lifetime,
    )
}

/// The same request from an IPv6 client: a pinhole in the router's
/// firewall to this address and port.
pub fn pcp_request_v6(
    client: Ipv6Addr,
    nonce: &[u8; 12],
    port: u16,
    external: u16,
    lifetime: u32,
) -> [u8; PCP_REQUEST_LEN] {
    request(
        client.octets(),
        Ipv6Addr::UNSPECIFIED.octets(),
        nonce,
        port,
        external,
        lifetime,
    )
}

fn request(
    client: [u8; 16],
    suggested: [u8; 16],
    nonce: &[u8; 12],
    port: u16,
    external: u16,
    lifetime: u32,
) -> [u8; PCP_REQUEST_LEN] {
    let mut out = [0u8; PCP_REQUEST_LEN];
    out[0] = PCP_VERSION;
    out[1] = PCP_MAP;
    out[4..8].copy_from_slice(&lifetime.to_be_bytes());
    out[8..24].copy_from_slice(&client);
    out[24..36].copy_from_slice(nonce);
    out[36] = UDP;
    out[40..42].copy_from_slice(&port.to_be_bytes());
    out[42..44].copy_from_slice(&external.to_be_bytes());
    out[44..60].copy_from_slice(&suggested);
    out
}

/// A PCP answer to our request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcpReply {
    pub result: u8,
    pub lifetime: u32,
    pub external: SocketAddrV4,
}

/// Reads an answer to the MAP request with this `nonce` for this `port`.
/// Anything else (another nonce, another port, not UDP) is not an answer.
pub fn read_pcp(data: &[u8], nonce: &[u8; 12], port: u16) -> Option<PcpReply> {
    // A server of another version answers with a short error: read as far
    // as the result.
    if data.len() >= 4 && data[1] == 0x80 | PCP_MAP && data[3] == UNSUPPORTED_VERSION {
        return Some(PcpReply {
            result: UNSUPPORTED_VERSION,
            lifetime: 0,
            external: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0),
        });
    }
    if data.len() < PCP_REQUEST_LEN || data[0] != PCP_VERSION || data[1] != 0x80 | PCP_MAP {
        return None;
    }
    if &data[24..36] != nonce || data[36] != UDP {
        return None;
    }
    if u16::from_be_bytes([data[40], data[41]]) != port {
        return None;
    }
    let lifetime = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    let external = u16::from_be_bytes([data[42], data[43]]);
    let ip: [u8; 16] = data[44..60].try_into().ok()?;
    let ip = std::net::Ipv6Addr::from(ip).to_ipv4_mapped()?;
    Some(PcpReply {
        result: data[3],
        lifetime,
        external: SocketAddrV4::new(ip, external),
    })
}

/// A PCP answer to an IPv6 request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcpReplyV6 {
    pub result: u8,
    pub lifetime: u32,
    pub external: SocketAddrV6,
}

/// Reads an answer to the IPv6 MAP request with this `nonce` for this
/// `port`. As for IPv4, anything else is not an answer.
pub fn read_pcp_v6(data: &[u8], nonce: &[u8; 12], port: u16) -> Option<PcpReplyV6> {
    if data.len() >= 4 && data[1] == 0x80 | PCP_MAP && data[3] == UNSUPPORTED_VERSION {
        return Some(PcpReplyV6 {
            result: UNSUPPORTED_VERSION,
            lifetime: 0,
            external: SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 0, 0, 0),
        });
    }
    if data.len() < PCP_REQUEST_LEN || data[0] != PCP_VERSION || data[1] != 0x80 | PCP_MAP {
        return None;
    }
    if &data[24..36] != nonce || data[36] != UDP {
        return None;
    }
    if u16::from_be_bytes([data[40], data[41]]) != port {
        return None;
    }
    let ip: [u8; 16] = data[44..60].try_into().ok()?;
    Some(PcpReplyV6 {
        result: data[3],
        lifetime: u32::from_be_bytes([data[4], data[5], data[6], data[7]]),
        external: SocketAddrV6::new(
            Ipv6Addr::from(ip),
            u16::from_be_bytes([data[42], data[43]]),
            0,
            0,
        ),
    })
}

/// A socket that hears only the IPv6 gateway, from the address the
/// pinhole is for: a PCP server refuses a client field that is not the
/// packet's source.
pub async fn socket_v6(target: six::Target) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind(SocketAddrV6::new(target.local, 0, 0, 0)).await?;
    socket
        .connect(SocketAddrV6::new(target.gateway, PORT, 0, target.scope))
        .await?;
    Ok(socket)
}

/// Asks with PCP for a pinhole. A `lifetime` of 0 takes it away.
pub async fn map_v6(
    socket: &UdpSocket,
    target: six::Target,
    nonce: &[u8; 12],
    external: u16,
    lifetime: u32,
) -> Option<PcpReplyV6> {
    let request = pcp_request_v6(target.local, nonce, target.port, external, lifetime);
    ask(socket, &request, |data| {
        read_pcp_v6(data, nonce, target.port)
    })
    .await
}

/// Asks with PCP. A `lifetime` of 0 takes the mapping away.
pub async fn map(
    socket: &UdpSocket,
    target: Target,
    nonce: &[u8; 12],
    external: u16,
    lifetime: u32,
) -> Option<PcpReply> {
    let request = pcp_request(target.local, nonce, target.port, external, lifetime);
    ask(socket, &request, |data| read_pcp(data, nonce, target.port)).await
}

/// A NAT-PMP request for UDP to `port`. A `lifetime` of 0 takes it away,
/// and then `external` is 0 as the RFC says.
pub fn natpmp_request(port: u16, external: u16, lifetime: u32) -> [u8; 12] {
    let mut out = [0u8; 12];
    // Version 0, opcode 1: map UDP.
    out[1] = 1;
    out[4..6].copy_from_slice(&port.to_be_bytes());
    out[6..8].copy_from_slice(&external.to_be_bytes());
    out[8..12].copy_from_slice(&lifetime.to_be_bytes());
    out
}

/// A NAT-PMP answer to a mapping request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NatPmpReply {
    pub result: u16,
    pub external: u16,
    pub lifetime: u32,
}

/// Reads the answer to a mapping request for `port`.
pub fn read_natpmp(data: &[u8], port: u16) -> Option<NatPmpReply> {
    if data.len() < 8 || data[0] != 0 || data[1] != 0x80 | 1 {
        return None;
    }
    let result = u16::from_be_bytes([data[2], data[3]]);
    if result != 0 {
        return Some(NatPmpReply {
            result,
            external: 0,
            lifetime: 0,
        });
    }
    if data.len() < 16 || u16::from_be_bytes([data[8], data[9]]) != port {
        return None;
    }
    Some(NatPmpReply {
        result,
        external: u16::from_be_bytes([data[10], data[11]]),
        lifetime: u32::from_be_bytes([data[12], data[13], data[14], data[15]]),
    })
}

/// Asks with NAT-PMP.
pub async fn natpmp_map(
    socket: &UdpSocket,
    port: u16,
    external: u16,
    lifetime: u32,
) -> Option<NatPmpReply> {
    let request = natpmp_request(port, external, lifetime);
    ask(socket, &request, |data| read_natpmp(data, port)).await
}

/// Reads the answer to asking the router's outside address: the address,
/// or the router's error code.
pub fn read_outside(data: &[u8]) -> Option<Result<Ipv4Addr, u16>> {
    if data.len() < 4 || data[0] != 0 || data[1] != 0x80 {
        return None;
    }
    let result = u16::from_be_bytes([data[2], data[3]]);
    if result != 0 {
        return Some(Err(result));
    }
    if data.len() < 12 {
        return None;
    }
    Some(Ok(Ipv4Addr::new(data[8], data[9], data[10], data[11])))
}

/// Asks the router's outside address with NAT-PMP.
pub async fn natpmp_outside(socket: &UdpSocket) -> Option<Result<Ipv4Addr, u16>> {
    ask(socket, &[0, 0], read_outside).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: [u8; 12] = [7; 12];

    /// Every request says UDP and the guest port, and nothing else can be
    /// put in one.
    #[test]
    fn a_request_is_for_udp_to_the_guest_port() {
        let client = "192.168.1.20".parse().unwrap();
        let pcp = pcp_request(client, &NONCE, 47603, 47603, 3600);
        assert_eq!((pcp[0], pcp[1], pcp[36]), (2, 1, 17));
        assert_eq!(u16::from_be_bytes([pcp[40], pcp[41]]), 47603);
        assert_eq!(&pcp[24..36], &NONCE);
        assert_eq!(&pcp[8..24], &client.to_ipv6_mapped().octets());
        let nat = natpmp_request(47603, 47603, 3600);
        assert_eq!((nat[0], nat[1]), (0, 1), "version 0, opcode 1 is UDP");
        assert_eq!(u16::from_be_bytes([nat[4], nat[5]]), 47603);
    }

    /// Taking a mapping away is a lifetime of zero, for the same port.
    #[test]
    fn a_removal_names_the_same_port_with_no_time_left() {
        let client = "192.168.1.20".parse().unwrap();
        let pcp = pcp_request(client, &NONCE, 47603, 50000, 0);
        assert_eq!(&pcp[4..8], &[0; 4]);
        assert_eq!(u16::from_be_bytes([pcp[40], pcp[41]]), 47603);
        let nat = natpmp_request(47603, 0, 0);
        assert_eq!(&nat[6..12], &[0; 6]);
        assert_eq!(u16::from_be_bytes([nat[4], nat[5]]), 47603);
    }

    /// An answer about another port or from another request opens nothing
    /// we would believe in.
    #[test]
    fn an_answer_about_something_else_is_not_believed() {
        let client: Ipv4Addr = "192.168.1.20".parse().unwrap();
        let mut good = pcp_request(client, &NONCE, 47603, 47603, 3600);
        good[1] = 0x80 | PCP_MAP;
        good[44..60].copy_from_slice(&mapped("203.0.113.7".parse().unwrap()));
        let read = read_pcp(&good, &NONCE, 47603).unwrap();
        assert_eq!(read.external, "203.0.113.7:47603".parse().unwrap());
        assert!(read_pcp(&good, &[8; 12], 47603).is_none(), "another nonce");
        assert!(read_pcp(&good, &NONCE, 47600).is_none(), "another port");
        let mut tcp = good;
        tcp[36] = 6;
        assert!(read_pcp(&tcp, &NONCE, 47603).is_none(), "TCP");

        let mut nat = [0u8; 16];
        nat[1] = 0x81;
        nat[8..10].copy_from_slice(&47603u16.to_be_bytes());
        nat[10..12].copy_from_slice(&50000u16.to_be_bytes());
        assert_eq!(read_natpmp(&nat, 47603).unwrap().external, 50000);
        assert!(read_natpmp(&nat, 47600).is_none(), "another port");
        nat[1] = 0x82;
        assert!(read_natpmp(&nat, 47603).is_none(), "a TCP mapping's answer");
    }

    /// An IPv6 pinhole is asked for this address and UDP to the guest
    /// port, and an answer about anything else is not believed.
    #[test]
    fn an_ipv6_request_is_for_this_address_and_the_guest_port() {
        let client: Ipv6Addr = "2001:db8:1::20".parse().unwrap();
        let mut good = pcp_request_v6(client, &NONCE, 47603, 47603, 3600);
        assert_eq!((good[0], good[1], good[36]), (2, 1, 17));
        assert_eq!(&good[8..24], &client.octets());
        assert_eq!(u16::from_be_bytes([good[40], good[41]]), 47603);
        good[1] = 0x80 | PCP_MAP;
        good[44..60].copy_from_slice(&client.octets());
        let read = read_pcp_v6(&good, &NONCE, 47603).unwrap();
        assert_eq!(*read.external.ip(), client);
        assert_eq!(read.external.port(), 47603);
        assert!(
            read_pcp_v6(&good, &[8; 12], 47603).is_none(),
            "another nonce"
        );
        assert!(read_pcp_v6(&good, &NONCE, 47600).is_none(), "another port");
        let mut tcp = good;
        tcp[36] = 6;
        assert!(read_pcp_v6(&tcp, &NONCE, 47603).is_none(), "TCP");
    }
}
