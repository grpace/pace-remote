//! This computer's default gateways, asked of each system.

use std::net::{Ipv4Addr, Ipv6Addr};

/// The gateway of the default route, if there is one.
#[cfg(target_os = "linux")]
pub fn default_v4() -> Option<Ipv4Addr> {
    from_proc_route(&std::fs::read_to_string("/proc/net/route").ok()?)
}

/// Reads `/proc/net/route`: the default route with the lowest metric. Its
/// numbers are hexadecimal, in the machine's byte order.
#[cfg(any(target_os = "linux", test))]
fn from_proc_route(table: &str) -> Option<Ipv4Addr> {
    const UP_AND_GATEWAY: u32 = 0x1 | 0x2;
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let destination = u32::from_str_radix(fields.get(1)?, 16).ok()?;
            let gateway = u32::from_str_radix(fields.get(2)?, 16).ok()?;
            let flags = u32::from_str_radix(fields.get(3)?, 16).ok()?;
            let metric: u32 = fields.get(6)?.parse().ok()?;
            let mask = u32::from_str_radix(fields.get(7)?, 16).ok()?;
            (destination == 0 && mask == 0 && flags & UP_AND_GATEWAY == UP_AND_GATEWAY)
                .then(|| (metric, Ipv4Addr::from(gateway.to_ne_bytes())))
        })
        .min_by_key(|(metric, _)| *metric)
        .map(|(_, gateway)| gateway)
}

/// The gateway of the default route, if there is one.
#[cfg(target_os = "macos")]
pub fn default_v4() -> Option<Ipv4Addr> {
    let output = std::process::Command::new("/sbin/route")
        .args(["-n", "get", "default"])
        .output()
        .ok()?;
    from_route_get(&String::from_utf8_lossy(&output.stdout))
}

/// Reads what `route -n get default` prints.
#[cfg(any(target_os = "macos", test))]
fn from_route_get(text: &str) -> Option<Ipv4Addr> {
    text.lines().find_map(|line| {
        let (name, value) = line.trim().split_once(':')?;
        (name == "gateway").then(|| value.trim().parse().ok())?
    })
}

/// The gateway of the default route, if there is one.
#[cfg(windows)]
pub fn default_v4() -> Option<Ipv4Addr> {
    use windows::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};
    // Any address beyond the local network: nothing is sent to it.
    let beyond = u32::from_ne_bytes([192, 0, 2, 1]);
    let mut row = MIB_IPFORWARDROW::default();
    // SAFETY: `row` is a valid, writable MIB_IPFORWARDROW for the call.
    let status = unsafe { GetBestRoute(beyond, None, &mut row) };
    if status != 0 || row.dwForwardNextHop == 0 {
        return None;
    }
    Some(Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes()))
}

/// The gateway of the default route: not known on other systems.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn default_v4() -> Option<Ipv4Addr> {
    None
}

/// The IPv6 gateway of the default route and the interface it is on: a
/// router's address is mostly link-local, which means nothing without one.
#[cfg(target_os = "linux")]
pub fn default_v6() -> Option<(Ipv6Addr, u32)> {
    let (gateway, device) =
        from_proc_ipv6_route(&std::fs::read_to_string("/proc/net/ipv6_route").ok()?)?;
    let index = std::fs::read_to_string(format!("/sys/class/net/{device}/ifindex")).ok()?;
    Some((gateway, index.trim().parse().ok()?))
}

/// Reads `/proc/net/ipv6_route`: the default route with the lowest metric
/// that has a gateway, and its device.
#[cfg(any(target_os = "linux", test))]
fn from_proc_ipv6_route(table: &str) -> Option<(Ipv6Addr, String)> {
    const UP_AND_GATEWAY: u32 = 0x1 | 0x2;
    table
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (destination, length) = (*fields.first()?, *fields.get(1)?);
            let gateway = u128::from_str_radix(fields.get(4)?, 16).ok()?;
            let metric = u32::from_str_radix(fields.get(5)?, 16).ok()?;
            let flags = u32::from_str_radix(fields.get(8)?, 16).ok()?;
            let device = *fields.get(9)?;
            (destination.bytes().all(|c| c == b'0')
                && length == "00"
                && gateway != 0
                && flags & UP_AND_GATEWAY == UP_AND_GATEWAY)
                .then(|| (metric, Ipv6Addr::from(gateway), device.to_owned()))
        })
        .min_by_key(|(metric, ..)| *metric)
        .map(|(_, gateway, device)| (gateway, device))
}

/// The IPv6 gateway of the default route and the interface it is on.
#[cfg(target_os = "macos")]
pub fn default_v6() -> Option<(Ipv6Addr, u32)> {
    let output = std::process::Command::new("/sbin/route")
        .args(["-n", "get", "-inet6", "default"])
        .output()
        .ok()?;
    let (gateway, device) = from_route_get_v6(&String::from_utf8_lossy(&output.stdout))?;
    Some((gateway, super::six::interface_index(&device)?))
}

/// Reads what `route -n get -inet6 default` prints: `gateway: fe80::1%en0`
/// and `interface: en0`.
#[cfg(any(target_os = "macos", test))]
fn from_route_get_v6(text: &str) -> Option<(Ipv6Addr, String)> {
    let field = |wanted: &str| {
        text.lines().find_map(|line| {
            let (name, value) = line.trim().split_once(':')?;
            (name == wanted).then(|| value.trim().to_owned())
        })
    };
    let gateway = field("gateway")?;
    let gateway = gateway.split('%').next()?.parse().ok()?;
    Some((gateway, field("interface")?))
}

/// The IPv6 gateway of the default route and the interface it is on.
#[cfg(windows)]
pub fn default_v6() -> Option<(Ipv6Addr, u32)> {
    use windows::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIpForwardTable2, MIB_IPFORWARD_TABLE2,
    };
    use windows::Win32::Networking::WinSock::AF_INET6;
    let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
    // SAFETY: the call fills `table` with a list it allocated, or fails
    // and leaves it null. Each row is read as the IPv6 entry the family
    // asked for says it is, and the list is freed once, after the walk.
    unsafe {
        if GetIpForwardTable2(AF_INET6, &mut table).is_err() || table.is_null() {
            return None;
        }
        let rows =
            std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        let best = rows
            .iter()
            .filter(|row| row.DestinationPrefix.PrefixLength == 0)
            .filter_map(|row| {
                let gateway = Ipv6Addr::from(row.NextHop.Ipv6.sin6_addr.u.Byte);
                (!gateway.is_unspecified()).then_some((row.Metric, gateway, row.InterfaceIndex))
            })
            .min_by_key(|(metric, ..)| *metric)
            .map(|(_, gateway, index)| (gateway, index));
        FreeMibTable(table as *const _);
        best
    }
}

/// The IPv6 gateway of the default route: not known on other systems.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn default_v6() -> Option<(Ipv6Addr, u32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_route_is_read_from_each_systems_table() {
        // 192.168.1.1, in the byte order this machine writes it.
        let hex = format!(
            "{:08X}",
            u32::from_ne_bytes(Ipv4Addr::new(192, 168, 1, 1).octets())
        );
        let table = format!(
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
             eth0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n\
             wlan0\t00000000\t01FFFFFF\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
             eth0\t00000000\t{hex}\t0003\t0\t0\t100\t00000000\t0\t0\t0\n"
        );
        assert_eq!(from_proc_route(&table), Some(Ipv4Addr::new(192, 168, 1, 1)));
        let route = "   route to: default\ndestination: default\n    gateway: 10.0.0.1\n";
        assert_eq!(from_route_get(route), Some(Ipv4Addr::new(10, 0, 0, 1)));

        let table = "20010db8000000000000000000000000 40 00000000000000000000000000000000 00 \
                     00000000000000000000000000000000 00000100 00000000 00000000 00000001 eth0\n\
                     00000000000000000000000000000000 00 00000000000000000000000000000000 00 \
                     fe800000000000000000000000000002 00000400 00000000 00000000 00000003 wlan0\n\
                     00000000000000000000000000000000 00 00000000000000000000000000000000 00 \
                     fe800000000000000000000000000001 00000064 00000000 00000000 00000003 eth0\n";
        assert_eq!(
            from_proc_ipv6_route(table),
            Some(("fe80::1".parse().unwrap(), "eth0".to_owned()))
        );
        let route = "   route to: ::\n    gateway: fe80::1%en0\n  interface: en0\n";
        assert_eq!(
            from_route_get_v6(route),
            Some(("fe80::1".parse().unwrap(), "en0".to_owned()))
        );
    }
}
