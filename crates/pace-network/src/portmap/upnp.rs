//! UPnP's Internet Gateway Device, as much of it as opening one UDP port
//! takes: find the router (SSDP), read its description, and call its
//! WAN connection service (SOAP over HTTP).
//!
//! The network is not trusted here. Only an answer from the gateway itself
//! is heard, its description and control address must be on the gateway,
//! and what is read is bounded.

use super::{DESCRIPTION, Target, six};
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, TcpStream, UdpSocket},
};

const SSDP: (Ipv4Addr, u16) = (Ipv4Addr::new(239, 255, 255, 250), 1900);
const SEARCH_FOR: [&str; 2] = [
    "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
    "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
];
/// The services that can open a port, best first.
const SERVICES: [&str; 3] = [
    "urn:schemas-upnp-org:service:WANIPConnection:2",
    "urn:schemas-upnp-org:service:WANIPConnection:1",
    "urn:schemas-upnp-org:service:WANPPPConnection:1",
];
const SEARCH_WAIT: Duration = Duration::from_millis(1500);
const HTTP_WAIT: Duration = Duration::from_secs(3);
/// The most of an answer that is read.
const MOST: usize = 128 * 1024;

/// UPnP's error for "that port is someone else's".
pub const CONFLICT: u16 = 718;
/// UPnP's error for "this router keeps no leases".
pub const ONLY_PERMANENT: u16 = 725;
const NO_SUCH_ENTRY: u16 = 714;

/// The service that opens pinholes in an IGD2 router's IPv6 firewall.
const FIREWALL_SERVICE: &str = "urn:schemas-upnp-org:service:WANIPv6FirewallControl:1";
/// Where IPv6 devices are searched for: the link's own group.
const SSDP_V6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xc);
/// WANIPv6FirewallControl's error for "this firewall is turned off".
pub const FIREWALL_OFF: u16 = 702;

/// The router's service that opens ports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Igd {
    pub gateway: Ipv4Addr,
    pub http_port: u16,
    pub path: String,
    pub service: String,
}

/// What a call to the router came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// The router's own UPnP error code.
    Upnp(u16),
    Other(String),
}

impl CallError {
    pub fn code(&self) -> Option<u16> {
        match self {
            Self::Upnp(code) => Some(*code),
            Self::Other(_) => None,
        }
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Upnp(code) => write!(f, "error {code}"),
            Self::Other(what) => f.write_str(what),
        }
    }
}

/// One line of the router's list of mappings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub internal_port: u16,
    pub client: String,
    pub description: String,
}

/// What is already at a port on the router's outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Existing {
    Free,
    /// A mapping of ours to this machine's guest port.
    Ours,
    /// Someone forwarded this port to this machine's guest port by hand:
    /// it serves, and it is theirs to remove.
    ForwardedToUs,
    /// It leads somewhere else: left alone.
    Someone,
}

/// Decides what may be done with what is there. Only a mapping that has
/// our name *and* leads to this machine's guest port is ever ours.
pub fn judge_entry(entry: Option<&Entry>, target: Target) -> Existing {
    let Some(entry) = entry else {
        return Existing::Free;
    };
    let to_us =
        entry.internal_port == target.port && entry.client.parse::<Ipv4Addr>() == Ok(target.local);
    match (to_us, entry.description == DESCRIPTION) {
        (true, true) => Existing::Ours,
        (true, false) => Existing::ForwardedToUs,
        (false, _) => Existing::Someone,
    }
}

/// The text between `<name>` and its end, whatever namespace prefix the
/// tags carry.
fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("{name}>");
    let mut from = 0;
    loop {
        let at = from + xml[from..].find(&open)?;
        let before = xml[..at].rfind('<')?;
        let prefix = &xml[before + 1..at];
        let after = at + open.len();
        // `<name>` or `<ns:name>`, not `</name>` or `<othername>`.
        if prefix.is_empty() || (prefix.ends_with(':') && !prefix.starts_with('/')) {
            let end = xml[after..].find('<')?;
            return Some(xml[after..after + end].trim());
        }
        from = after;
    }
}

/// The `LOCATION` of an SSDP answer.
pub fn ssdp_location(answer: &str) -> Option<&str> {
    answer.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("location")
            .then(|| value.trim())
    })
}

/// A URL on the gateway: its port and path. Anything that is not plain
/// HTTP to the gateway's own address is refused, so an answer on the
/// network cannot send this computer's requests somewhere else.
pub fn on_gateway(url: &str, gateway: Ipv4Addr) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    let (ip, port) = match host.rsplit_once(':') {
        Some((ip, port)) => (ip, port.parse().ok()?),
        None => (host, 80),
    };
    if ip.parse::<Ipv4Addr>().ok()? != gateway || port == 0 {
        return None;
    }
    if path.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    Some((port, path.to_owned()))
}

/// Finds the service that opens ports in a device description, and where
/// to call it. A relative control address is relative to the gateway; an
/// absolute one must be on it.
pub fn find_service(xml: &str, gateway: Ipv4Addr, port: u16) -> Option<Igd> {
    let mut found: Vec<(usize, Igd)> = Vec::new();
    for block in xml.split("<service>").skip(1) {
        let block = block.split("</service>").next()?;
        let Some(service) = tag(block, "serviceType") else {
            continue;
        };
        let Some(rank) = SERVICES.iter().position(|s| *s == service) else {
            continue;
        };
        let Some(control) = tag(block, "controlURL") else {
            continue;
        };
        let (http_port, path) = if control.starts_with("http://") {
            match on_gateway(control, gateway) {
                Some(place) => place,
                None => continue,
            }
        } else {
            let path = if control.starts_with('/') {
                control.to_owned()
            } else {
                format!("/{control}")
            };
            if path.chars().any(|c| c.is_control() || c == ' ') {
                continue;
            }
            (port, path)
        };
        found.push((
            rank,
            Igd {
                gateway,
                http_port,
                path,
                service: service.to_owned(),
            },
        ));
    }
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().next().map(|(_, igd)| igd)
}

/// The SOAP call for `action`. Every value is a number, an address or our
/// own name for the mapping, and the protocol is always UDP.
fn soap(service: &str, action: &str, arguments: &[(&str, String)]) -> String {
    let arguments: String = arguments
        .iter()
        .map(|(name, value)| format!("<{name}>{value}</{name}>"))
        .collect();
    format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
         <u:{action} xmlns:u=\"{service}\">{arguments}</u:{action}></s:Body></s:Envelope>\r\n"
    )
}

pub(super) fn add_body(service: &str, external: u16, target: Target, lease: u32) -> String {
    soap(
        service,
        "AddPortMapping",
        &[
            ("NewRemoteHost", String::new()),
            ("NewExternalPort", external.to_string()),
            ("NewProtocol", "UDP".to_owned()),
            ("NewInternalPort", target.port.to_string()),
            ("NewInternalClient", target.local.to_string()),
            ("NewEnabled", "1".to_owned()),
            ("NewPortMappingDescription", DESCRIPTION.to_owned()),
            ("NewLeaseDuration", lease.to_string()),
        ],
    )
}

fn at_port(external: u16) -> [(&'static str, String); 3] {
    [
        ("NewRemoteHost", String::new()),
        ("NewExternalPort", external.to_string()),
        ("NewProtocol", "UDP".to_owned()),
    ]
}

/// The body of an HTTP response, with its chunks put together.
fn body_of(response: &[u8]) -> Result<(u16, String), CallError> {
    let bad = || CallError::Other("the router's answer isn't HTTP".to_owned());
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(bad)?;
    let head = std::str::from_utf8(&response[..split]).map_err(|_| bad())?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(bad)?;
    let chunked = head.lines().any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
        })
    });
    let mut rest = &response[split + 4..];
    let body = if chunked {
        let mut out = Vec::new();
        loop {
            let end = rest.windows(2).position(|w| w == b"\r\n").ok_or_else(bad)?;
            let size = std::str::from_utf8(&rest[..end]).map_err(|_| bad())?;
            let size = size.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(size, 16).map_err(|_| bad())?;
            rest = &rest[end + 2..];
            if size == 0 {
                break;
            }
            if rest.len() < size {
                return Err(bad());
            }
            out.extend_from_slice(&rest[..size]);
            rest = rest.get(size + 2..).unwrap_or(&[]);
        }
        out
    } else {
        rest.to_vec()
    };
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

async fn http(gateway: Ipv4Addr, port: u16, request: String) -> Result<(u16, String), CallError> {
    http_to(SocketAddr::from((gateway, port)), None, request).await
}

/// One HTTP exchange with the router at `to`, from the address `from` if
/// one is named (an IPv6 router lets an address open a pinhole only for
/// itself, so it must see the very address the pinhole is for).
async fn http_to(
    to: SocketAddr,
    from: Option<IpAddr>,
    request: String,
) -> Result<(u16, String), CallError> {
    let exchange = async {
        let mut stream = match from {
            None => TcpStream::connect(to).await?,
            Some(from) => {
                let socket = match from {
                    IpAddr::V4(_) => TcpSocket::new_v4()?,
                    IpAddr::V6(_) => TcpSocket::new_v6()?,
                };
                socket.bind(SocketAddr::new(from, 0))?;
                socket.connect(to).await?
            }
        };
        stream.write_all(request.as_bytes()).await?;
        let mut response = Vec::new();
        (&mut stream)
            .take(MOST as u64)
            .read_to_end(&mut response)
            .await?;
        std::io::Result::Ok(response)
    };
    let response = tokio::time::timeout(HTTP_WAIT, exchange)
        .await
        .map_err(|_| CallError::Other("the router didn't answer in time".to_owned()))?
        .map_err(|e| CallError::Other(e.to_string()))?;
    body_of(&response)
}

/// Finds the router's service, asking only the gateway. A trial's named
/// gateway is asked directly; otherwise the search goes to the local
/// network's multicast group, and only the gateway's answer is heard.
pub async fn discover(target: Target) -> Option<Igd> {
    let socket = search_socket(target).ok()?;
    let to: SocketAddr = if target.named {
        (target.gateway, SSDP.1).into()
    } else {
        SSDP.into()
    };
    for wanted in SEARCH_FOR {
        let search = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\n\
             MX: 1\r\nST: {wanted}\r\n\r\n"
        );
        socket.send_to(search.as_bytes(), to).await.ok()?;
    }
    let mut buffer = [0u8; 2048];
    let until = tokio::time::Instant::now() + SEARCH_WAIT;
    loop {
        let (n, from) = tokio::time::timeout_at(until, socket.recv_from(&mut buffer))
            .await
            .ok()?
            .ok()?;
        if from.ip() != std::net::IpAddr::V4(target.gateway) {
            continue;
        }
        let Ok(answer) = std::str::from_utf8(&buffer[..n]) else {
            continue;
        };
        let Some((port, path)) =
            ssdp_location(answer).and_then(|url| on_gateway(url, target.gateway))
        else {
            continue;
        };
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}:{port}\r\nConnection: close\r\n\r\n",
            target.gateway
        );
        let Ok((200, xml)) = http(target.gateway, port, request).await else {
            continue;
        };
        if let Some(igd) = find_service(&xml, target.gateway, port) {
            return Some(igd);
        }
    }
}

fn search_socket(target: Target) -> std::io::Result<UdpSocket> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    socket.bind(&SocketAddr::from((target.local, 0)).into())?;
    socket.set_multicast_if_v4(&target.local)?;
    socket.set_multicast_ttl_v4(2)?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}

impl Igd {
    async fn call(&self, action: &str, body: String) -> Result<String, CallError> {
        let request = format!(
            "POST {} HTTP/1.1\r\nHost: {}:{}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\n\
             SOAPAction: \"{}#{action}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.path,
            self.gateway,
            self.http_port,
            self.service,
            body.len()
        );
        let (status, xml) = http(self.gateway, self.http_port, request).await?;
        if status == 200 {
            return Ok(xml);
        }
        match tag(&xml, "errorCode").and_then(|code| code.parse().ok()) {
            Some(code) => Err(CallError::Upnp(code)),
            None => Err(CallError::Other(format!("HTTP {status}"))),
        }
    }

    /// The router's own address on the internet side.
    pub async fn outside(&self) -> Result<Ipv4Addr, CallError> {
        let body = soap(&self.service, "GetExternalIPAddress", &[]);
        let xml = self.call("GetExternalIPAddress", body).await?;
        tag(&xml, "NewExternalIPAddress")
            .and_then(|ip| ip.parse().ok())
            .ok_or_else(|| CallError::Other("the router gave no outside address".to_owned()))
    }

    /// What the router holds at `external`, for UDP.
    pub async fn entry(&self, external: u16) -> Result<Option<Entry>, CallError> {
        let body = soap(
            &self.service,
            "GetSpecificPortMappingEntry",
            &at_port(external),
        );
        match self.call("GetSpecificPortMappingEntry", body).await {
            Ok(xml) => Ok(read_entry(&xml)),
            Err(CallError::Upnp(NO_SUCH_ENTRY)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn add(&self, external: u16, target: Target, lease: u32) -> Result<(), CallError> {
        let body = add_body(&self.service, external, target, lease);
        self.call("AddPortMapping", body).await.map(|_| ())
    }

    pub async fn delete(&self, external: u16) -> Result<(), CallError> {
        let body = soap(&self.service, "DeletePortMapping", &at_port(external));
        self.call("DeletePortMapping", body).await.map(|_| ())
    }
}

/// The port and path of a URL an IPv6 router gave. Its host is not used:
/// every request goes to the default gateway, whatever an answer on the
/// network says, so this reads only where on the gateway to ask.
pub fn port_and_path(url: &str) -> Option<(u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    let port = match host.rsplit_once(']') {
        // [address]:port, or [address] alone.
        Some((_, tail)) => match tail.strip_prefix(':') {
            Some(port) => port.parse().ok()?,
            None if tail.is_empty() => 80,
            None => return None,
        },
        None => match host.rsplit_once(':') {
            Some((_, port)) => port.parse().ok()?,
            None => 80,
        },
    };
    if port == 0 || path.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    Some((port, path.to_owned()))
}

/// Where a device description says its IPv6 firewall service is called:
/// the port and path on the gateway it was read from (`port`).
pub fn find_firewall(xml: &str, port: u16) -> Option<(u16, String)> {
    for block in xml.split("<service>").skip(1) {
        let block = block.split("</service>").next()?;
        if tag(block, "serviceType") != Some(FIREWALL_SERVICE) {
            continue;
        }
        let control = tag(block, "controlURL")?;
        if control.starts_with("http://") {
            return port_and_path(control);
        }
        let path = if control.starts_with('/') {
            control.to_owned()
        } else {
            format!("/{control}")
        };
        return (!path.chars().any(|c| c.is_control() || c == ' ')).then_some((port, path));
    }
    None
}

/// An IGD2 router's IPv6 firewall service, called only at the gateway and
/// only from the address its pinhole is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Firewall {
    pub target: six::Target,
    pub http_port: u16,
    pub path: String,
}

/// Finds the router's IPv6 firewall service. The search goes to the link's
/// group, or for a trial's named gateway to it alone; only the answer's
/// port and path are used, on the gateway.
pub async fn discover_firewall(target: six::Target) -> Option<Firewall> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV6,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .ok()?;
    socket
        .bind(&SocketAddr::from(SocketAddrV6::new(target.local, 0, 0, 0)).into())
        .ok()?;
    socket.set_multicast_if_v6(target.scope).ok()?;
    socket.set_nonblocking(true).ok()?;
    let socket = UdpSocket::from_std(socket.into()).ok()?;
    let to = if target.named {
        SocketAddrV6::new(target.gateway, SSDP.1, 0, target.scope)
    } else {
        SocketAddrV6::new(SSDP_V6, SSDP.1, 0, target.scope)
    };
    let search = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: [FF02::C]:1900\r\nMAN: \"ssdp:discover\"\r\n\
         MX: 1\r\nST: {FIREWALL_SERVICE}\r\n\r\n"
    );
    socket.send_to(search.as_bytes(), to).await.ok()?;
    let mut buffer = [0u8; 2048];
    let until = tokio::time::Instant::now() + SEARCH_WAIT;
    loop {
        let (n, _) = tokio::time::timeout_at(until, socket.recv_from(&mut buffer))
            .await
            .ok()?
            .ok()?;
        let Ok(answer) = std::str::from_utf8(&buffer[..n]) else {
            continue;
        };
        let Some((port, path)) = ssdp_location(answer).and_then(port_and_path) else {
            continue;
        };
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: [{}]:{port}\r\nConnection: close\r\n\r\n",
            target.gateway
        );
        let at = SocketAddrV6::new(target.gateway, port, 0, target.scope);
        let Ok((200, xml)) = http_to(at.into(), Some(target.local.into()), request).await else {
            continue;
        };
        if let Some((http_port, path)) = find_firewall(&xml, port) {
            return Some(Firewall {
                target,
                http_port,
                path,
            });
        }
    }
}

impl Firewall {
    async fn call(&self, action: &str, arguments: &[(&str, String)]) -> Result<String, CallError> {
        let body = soap(FIREWALL_SERVICE, action, arguments);
        let request = format!(
            "POST {} HTTP/1.1\r\nHost: [{}]:{}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\n\
             SOAPAction: \"{FIREWALL_SERVICE}#{action}\"\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            self.path,
            self.target.gateway,
            self.http_port,
            body.len()
        );
        let to = SocketAddrV6::new(self.target.gateway, self.http_port, 0, self.target.scope);
        let (status, xml) = http_to(to.into(), Some(self.target.local.into()), request).await?;
        if status == 200 {
            return Ok(xml);
        }
        match tag(&xml, "errorCode").and_then(|code| code.parse().ok()) {
            Some(code) => Err(CallError::Upnp(code)),
            None => Err(CallError::Other(format!("HTTP {status}"))),
        }
    }

    /// Opens UDP to the guest port on this address, from anywhere. The
    /// router's number for the pinhole.
    pub async fn add(&self, lease: u32) -> Result<u32, CallError> {
        let xml = self
            .call("AddPinhole", &pinhole_arguments(self.target, lease))
            .await?;
        tag(&xml, "UniqueID")
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| CallError::Other("the router gave the pinhole no number".to_owned()))
    }

    pub async fn renew(&self, id: u32, lease: u32) -> Result<(), CallError> {
        self.call(
            "UpdatePinhole",
            &[
                ("UniqueID", id.to_string()),
                ("NewLeaseTime", lease.to_string()),
            ],
        )
        .await
        .map(|_| ())
    }

    pub async fn delete(&self, id: u32) -> Result<(), CallError> {
        self.call("DeletePinhole", &[("UniqueID", id.to_string())])
            .await
            .map(|_| ())
    }
}

/// `AddPinhole`'s arguments: UDP (17), from any address and port, to this
/// machine's guest port and no other.
fn pinhole_arguments(target: six::Target, lease: u32) -> [(&'static str, String); 6] {
    [
        ("RemoteHost", String::new()),
        ("RemotePort", "0".to_owned()),
        ("InternalClient", target.local.to_string()),
        ("InternalPort", target.port.to_string()),
        ("Protocol", "17".to_owned()),
        ("LeaseTime", lease.to_string()),
    ]
}

fn read_entry(xml: &str) -> Option<Entry> {
    Some(Entry {
        internal_port: tag(xml, "NewInternalPort")?.parse().ok()?,
        client: tag(xml, "NewInternalClient")?.to_owned(),
        description: tag(xml, "NewPortMappingDescription")
            .unwrap_or_default()
            .to_owned(),
    })
}

/// What the fuzz targets read that nothing else needs in public
/// (`fuzz/`, docs/fuzzing.md): a router's HTTP answer and a mapping in it.
#[cfg(fuzzing)]
pub mod fuzzing {
    pub fn body_of(response: &[u8]) -> Option<(u16, String)> {
        super::body_of(response).ok()
    }

    pub fn read_entry(xml: &str) -> Option<super::Entry> {
        super::read_entry(xml)
    }

    pub fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
        super::tag(xml, name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            gateway: "192.168.1.1".parse().unwrap(),
            local: "192.168.1.20".parse().unwrap(),
            port: 47603,
            named: false,
        }
    }

    /// The one call that opens anything says UDP, the guest port and this
    /// machine, whatever port it lands on outside.
    #[test]
    fn an_add_is_for_udp_to_the_guest_port_here() {
        let body = add_body(SERVICES[1], 50000, target(), 3600);
        for part in [
            "<NewProtocol>UDP</NewProtocol>",
            "<NewInternalPort>47603</NewInternalPort>",
            "<NewExternalPort>50000</NewExternalPort>",
            "<NewInternalClient>192.168.1.20</NewInternalClient>",
            "<NewLeaseDuration>3600</NewLeaseDuration>",
        ] {
            assert!(body.contains(part), "{part} in {body}");
        }
        assert!(!body.contains("TCP"));
    }

    /// A rule of someone else's is never ours to change or remove: only
    /// our name on a mapping to this very port and machine is.
    #[test]
    fn only_our_own_mapping_is_ours() {
        let entry = |port, client: &str, description: &str| Entry {
            internal_port: port,
            client: client.to_owned(),
            description: description.to_owned(),
        };
        let t = target();
        assert_eq!(judge_entry(None, t), Existing::Free);
        assert_eq!(
            judge_entry(Some(&entry(47603, "192.168.1.20", DESCRIPTION)), t),
            Existing::Ours
        );
        assert_eq!(
            judge_entry(Some(&entry(47603, "192.168.1.20", "my forward")), t),
            Existing::ForwardedToUs
        );
        for other in [
            entry(47603, "192.168.1.30", DESCRIPTION),
            entry(22, "192.168.1.20", DESCRIPTION),
            entry(47603, "not an address", DESCRIPTION),
        ] {
            assert_eq!(judge_entry(Some(&other), t), Existing::Someone, "{other:?}");
        }
    }

    /// An answer on the network cannot point this computer's requests at
    /// anything but the gateway.
    #[test]
    fn the_router_is_only_ever_called_at_the_gateway() {
        let gateway = "192.168.1.1".parse().unwrap();
        assert_eq!(
            on_gateway("http://192.168.1.1:5000/desc.xml", gateway),
            Some((5000, "/desc.xml".to_owned()))
        );
        assert_eq!(
            on_gateway("http://192.168.1.1/", gateway),
            Some((80, "/".to_owned()))
        );
        for bad in [
            "http://192.168.1.2:5000/desc.xml",
            "http://evil.example/desc.xml",
            "https://192.168.1.1/desc.xml",
            "http://192.168.1.1@203.0.113.9/x",
            "http://192.168.1.1:5000/a b",
            "http://192.168.1.1:5000/a\r\nHost: x",
            "file:///etc/passwd",
        ] {
            assert_eq!(on_gateway(bad, gateway), None, "{bad}");
        }
        let xml = "<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1\
                   </serviceType><controlURL>http://203.0.113.9/ctl</controlURL></service>";
        assert_eq!(find_service(xml, gateway, 5000), None);
    }

    /// However an answer names the router, only a port and a path are
    /// taken from it, and a path that could smuggle a request is refused.
    #[test]
    fn an_ipv6_answer_only_says_where_on_the_gateway() {
        assert_eq!(
            port_and_path("http://[2001:db8::1]:5000/rootDesc.xml"),
            Some((5000, "/rootDesc.xml".to_owned()))
        );
        assert_eq!(
            port_and_path("http://[fe80::1]/x"),
            Some((80, "/x".to_owned()))
        );
        for bad in [
            "https://[2001:db8::1]:5000/x",
            "http://[2001:db8::1]:0/x",
            "http://[2001:db8::1]junk/x",
            "http://[2001:db8::1]:5000/a b",
            "http://[2001:db8::1]:5000/a\r\nHost: x",
            "file:///etc/passwd",
        ] {
            assert_eq!(port_and_path(bad), None, "{bad}");
        }
        let xml = "<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:2\
                   </serviceType><controlURL>/ctl/IPConn</controlURL></service>\
                   <service><serviceType>urn:schemas-upnp-org:service:WANIPv6FirewallControl:1\
                   </serviceType><controlURL>/ctl/IP6FCtl</controlURL></service>";
        assert_eq!(
            find_firewall(xml, 5000),
            Some((5000, "/ctl/IP6FCtl".to_owned()))
        );
    }

    /// The one call that opens a pinhole says UDP, this address and the
    /// guest port.
    #[test]
    fn a_pinhole_is_for_udp_to_the_guest_port_here() {
        let target = six::Target {
            gateway: "fe80::1".parse().unwrap(),
            scope: 2,
            local: "2001:db8:1::20".parse().unwrap(),
            port: 47603,
            named: false,
        };
        let body = soap(
            FIREWALL_SERVICE,
            "AddPinhole",
            &pinhole_arguments(target, 3600),
        );
        for part in [
            "<Protocol>17</Protocol>",
            "<InternalPort>47603</InternalPort>",
            "<InternalClient>2001:db8:1::20</InternalClient>",
            "<RemotePort>0</RemotePort>",
            "<LeaseTime>3600</LeaseTime>",
        ] {
            assert!(body.contains(part), "{part} in {body}");
        }
    }

    #[test]
    fn a_description_and_its_answers_are_read() {
        let gateway = "192.168.1.1".parse().unwrap();
        let xml = "<root><service><serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1\
                   </serviceType><controlURL>/l3f</controlURL></service>\
                   <service><serviceType>urn:schemas-upnp-org:service:WANPPPConnection:1\
                   </serviceType><controlURL>/ppp</controlURL></service>\
                   <service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1\
                   </serviceType><controlURL>ctl/IPConn</controlURL></service></root>";
        let igd = find_service(xml, gateway, 5000).unwrap();
        assert_eq!((igd.path.as_str(), igd.http_port), ("/ctl/IPConn", 5000));
        assert!(igd.service.contains("WANIPConnection"));

        let fault = "HTTP/1.1 500 Internal Server Error\r\nTransfer-Encoding: chunked\r\n\r\n\
                     1e\r\n<u:errorCode>718</u:errorCode>\r\n0\r\n\r\n";
        let (status, body) = body_of(fault.as_bytes()).unwrap();
        assert_eq!((status, tag(&body, "errorCode")), (500, Some("718")));
    }
}
