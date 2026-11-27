//! This PC's IPv4 interfaces and subnet arithmetic, for discovery (one query
//! socket per interface), Wake-on-LAN (directed broadcasts) and direct mode
//! (which local address the Mac can reach: [`candidates_for`], which puts the
//! Mac's subnet first and leaves out Hyper-V, WSL, VM and VPN adapters).
//! Built on `if-addrs`.

use std::net::Ipv4Addr;

use serde::Serialize;

/// One IPv4 address of an up interface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Iface {
    /// The OS's interface name ("Ethernet", "Wi-Fi", "vEthernet (WSL)", "eth0").
    pub name: String,
    pub addr: Ipv4Addr,
    pub netmask: Ipv4Addr,
}

/// Every IPv4 address of an up, non-loopback interface, in the order the OS
/// lists them. An interface with two addresses gives two entries. Errors from
/// the OS give an empty list.
pub fn ipv4_interfaces() -> Vec<Iface> {
    let Ok(all) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    all.into_iter()
        .filter(|i| i.is_oper_up() && !i.is_loopback())
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_unspecified() => Some(Iface {
                name: i.name,
                addr: v4.ip,
                netmask: v4.netmask,
            }),
            _ => None,
        })
        .collect()
}

/// Whether `a` and `b` are on the same subnet under `netmask`
/// (`a & mask == b & mask`).
pub fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, netmask: Ipv4Addr) -> bool {
    let m = u32::from(netmask);
    u32::from(a) & m == u32::from(b) & m
}

/// The directed broadcast address of `addr`'s subnet: `addr | !netmask`
/// (192.168.1.40/255.255.255.0 → 192.168.1.255).
pub fn broadcast(addr: Ipv4Addr, netmask: Ipv4Addr) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(addr) | !u32::from(netmask))
}

/// Name fragments (lowercase) of adapters that are not the PC's own LAN
/// connection: Hyper-V and WSL switches, VM host-only networks, containers,
/// VPN clients and tunnels.
const VIRTUAL_HINTS: &[&str] = &[
    "vethernet",
    "hyper-v",
    "wsl",
    "virtualbox",
    "vbox",
    "vmware",
    "vmnet",
    "docker",
    "veth",
    "virbr",
    "br-",
    "tun",
    "tap",
    "utun",
    "wg",
    "wireguard",
    "tailscale",
    "zerotier",
    "hamachi",
    "vpn",
    "anyconnect",
    "fortinet",
    "forticlient",
    "globalprotect",
    "pangp",
    "openvpn",
    "nordlynx",
    "ppp",
    "bluetooth",
    "npcap",
];

/// Whether an interface name looks like a virtual, VM, container or VPN
/// adapter ("vEthernet (WSL)", "vEthernet (Default Switch)", "VMware Network
/// Adapter VMnet8", "Tailscale", "docker0", "utun3", "OpenVPN TAP-Windows6").
/// Case-insensitive. A guess from the name only: such an adapter still wins
/// when it is the one on the Mac's subnet (a Hyper-V external switch is).
pub fn is_virtual(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    VIRTUAL_HINTS.iter().any(|h| n.contains(h))
}

/// The address the OS routes from to reach `to`: a UDP socket "connected" to
/// it (no packet is sent), then its local address. None when there is no
/// route (or for an unspecified result).
pub fn route_to(to: Ipv4Addr) -> Option<Ipv4Addr> {
    let sock = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    sock.connect((to, 9)).ok()?;
    match sock.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(a) if !a.is_unspecified() => Some(a),
        _ => None,
    }
}

/// This PC's addresses the Mac at `mac` may reach, best first, from `ifaces`
/// and `route` (the OS's route address to the Mac, [`route_to`]):
/// 1. addresses on the Mac's subnet: the route address first, then real
///    adapters, then virtual ones ([`is_virtual`]), each in OS order;
/// 2. then, when nothing is on the Mac's subnet (a routed network), the route
///    address unless it is on a virtual adapter;
/// 3. then the other real adapters' addresses (not link-local).
///
/// Virtual adapters off the Mac's subnet (WSL, Hyper-V, VPN) are left out, as
/// is a route address on one of them.
pub fn rank_candidates(ifaces: &[Iface], mac: Ipv4Addr, route: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    let push = |a: Ipv4Addr, out: &mut Vec<Ipv4Addr>| {
        if !out.contains(&a) {
            out.push(a);
        }
    };
    let on_subnet: Vec<&Iface> = ifaces
        .iter()
        .filter(|i| same_subnet(i.addr, mac, i.netmask) && i.addr != mac)
        .collect();
    if let Some(r) = route {
        if on_subnet.iter().any(|i| i.addr == r) {
            push(r, &mut out);
        }
    }
    for i in on_subnet.iter().filter(|i| !is_virtual(&i.name)) {
        push(i.addr, &mut out);
    }
    for i in on_subnet.iter().filter(|i| is_virtual(&i.name)) {
        push(i.addr, &mut out);
    }
    if let Some(r) = route {
        let on_virtual = ifaces.iter().any(|i| i.addr == r && is_virtual(&i.name));
        if !on_virtual && !r.is_loopback() && !r.is_unspecified() {
            push(r, &mut out);
        }
    }
    for i in ifaces
        .iter()
        .filter(|i| !is_virtual(&i.name) && !i.addr.is_link_local())
    {
        push(i.addr, &mut out);
    }
    out
}

/// [`rank_candidates`] for this PC: its interfaces and its route to `mac`.
pub fn candidates_for(mac: Ipv4Addr) -> Vec<Ipv4Addr> {
    rank_candidates(&ipv4_interfaces(), mac, route_to(mac))
}

/// The PC address on the interface that reaches the Mac at `mac` (the first of
/// [`candidates_for`]), for direct mode's `devServerUrl`. None when this PC has no
/// usable IPv4 address.
pub fn address_for(mac: Ipv4Addr) -> Option<Ipv4Addr> {
    candidates_for(mac).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv4Addr {
        s.parse().unwrap()
    }

    #[test]
    fn subnets() {
        let m24 = ip("255.255.255.0");
        assert!(same_subnet(ip("192.168.1.40"), ip("192.168.1.7"), m24));
        assert!(!same_subnet(ip("192.168.1.40"), ip("192.168.2.40"), m24));
        let m22 = ip("255.255.252.0");
        assert!(same_subnet(ip("10.0.4.1"), ip("10.0.7.254"), m22));
        assert!(!same_subnet(ip("10.0.4.1"), ip("10.0.8.1"), m22));
        // /0 matches everything; /32 only itself.
        assert!(same_subnet(ip("1.2.3.4"), ip("200.1.1.1"), ip("0.0.0.0")));
        let m32 = ip("255.255.255.255");
        assert!(same_subnet(ip("1.2.3.4"), ip("1.2.3.4"), m32));
        assert!(!same_subnet(ip("1.2.3.4"), ip("1.2.3.5"), m32));
    }

    #[test]
    fn broadcasts() {
        let b = |a: &str, m: &str| broadcast(ip(a), ip(m)).to_string();
        assert_eq!(b("192.168.1.40", "255.255.255.0"), "192.168.1.255");
        assert_eq!(b("192.168.29.148", "255.255.255.0"), "192.168.29.255");
        assert_eq!(b("10.0.4.1", "255.255.252.0"), "10.0.7.255");
        assert_eq!(b("172.16.5.9", "255.240.0.0"), "172.31.255.255");
        assert_eq!(b("169.254.10.20", "255.255.0.0"), "169.254.255.255");
        assert_eq!(b("1.2.3.4", "255.255.255.255"), "1.2.3.4");
    }

    fn iface(name: &str, addr: &str, mask: &str) -> Iface {
        Iface {
            name: name.into(),
            addr: ip(addr),
            netmask: ip(mask),
        }
    }

    #[test]
    fn virtual_adapter_names() {
        for v in [
            "vEthernet (WSL)",
            "vEthernet (WSL (Hyper-V firewall))",
            "vEthernet (Default Switch)",
            "VMware Network Adapter VMnet8",
            "VirtualBox Host-Only Network",
            "Tailscale",
            "ZeroTier One [abcdef]",
            "OpenVPN TAP-Windows6",
            "NordLynx",
            "docker0",
            "br-1a2b3c",
            "utun3",
            "wg0",
            "Bluetooth Network Connection",
        ] {
            assert!(is_virtual(v), "{v}");
        }
        for real in [
            "Ethernet",
            "Ethernet 2",
            "Wi-Fi",
            "WLAN",
            "eth0",
            "enp3s0",
            "wlan0",
            "en0",
        ] {
            assert!(!is_virtual(real), "{real}");
        }
    }

    #[test]
    fn candidates_prefer_the_macs_subnet_and_skip_virtual_adapters() {
        let m24 = "255.255.255.0";
        let ifaces = vec![
            iface("vEthernet (WSL)", "172.29.16.1", "255.255.240.0"),
            iface(
                "vEthernet (Default Switch)",
                "172.20.112.1",
                "255.255.240.0",
            ),
            iface("Tailscale", "100.101.2.3", "255.192.0.0"),
            iface("Wi-Fi", "192.168.29.40", m24),
            iface("Ethernet", "10.0.0.5", m24),
        ];
        let mac = ip("192.168.29.148");

        // The route goes through Wi-Fi: Wi-Fi first, then the other real one.
        let c = rank_candidates(&ifaces, mac, Some(ip("192.168.29.40")));
        assert_eq!(c, [ip("192.168.29.40"), ip("10.0.0.5")]);

        // A VPN grabbed the route: the Mac's subnet still wins, the VPN is out.
        let c = rank_candidates(&ifaces, mac, Some(ip("100.101.2.3")));
        assert_eq!(c, [ip("192.168.29.40"), ip("10.0.0.5")]);

        // No route known.
        let c = rank_candidates(&ifaces, mac, None);
        assert_eq!(c, [ip("192.168.29.40"), ip("10.0.0.5")]);

        // Two addresses on the Mac's subnet: the route's first.
        let mut two = ifaces.clone();
        two.push(iface("Ethernet 2", "192.168.29.41", m24));
        let c = rank_candidates(&two, mac, Some(ip("192.168.29.41")));
        assert_eq!(c[..2], [ip("192.168.29.41"), ip("192.168.29.40")]);
    }

    #[test]
    fn candidates_on_a_routed_network_and_a_hyper_v_external_switch() {
        // The Mac is on another subnet: the route address leads.
        let ifaces = vec![
            iface("vEthernet (WSL)", "172.29.16.1", "255.255.240.0"),
            iface("Ethernet", "10.0.0.5", "255.255.255.0"),
            iface("Wi-Fi", "169.254.3.4", "255.255.0.0"),
        ];
        let c = rank_candidates(&ifaces, ip("10.0.9.9"), Some(ip("10.0.0.5")));
        assert_eq!(c, [ip("10.0.0.5")]);
        // A route through WSL's switch is not used.
        let c = rank_candidates(&ifaces, ip("10.0.9.9"), Some(ip("172.29.16.1")));
        assert_eq!(c, [ip("10.0.0.5")]);

        // A Hyper-V external switch carries the LAN address: it is used.
        let ext = vec![
            iface("vEthernet (WSL)", "172.29.16.1", "255.255.240.0"),
            iface("vEthernet (External)", "192.168.1.20", "255.255.255.0"),
        ];
        let c = rank_candidates(&ext, ip("192.168.1.7"), Some(ip("192.168.1.20")));
        assert_eq!(c, [ip("192.168.1.20")]);
        let c = rank_candidates(&ext, ip("192.168.1.7"), None);
        assert_eq!(c, [ip("192.168.1.20")]);
    }

    #[test]
    fn route_to_loopback_is_loopback() {
        assert_eq!(route_to(ip("127.0.0.1")), Some(ip("127.0.0.1")));
    }

    #[test]
    fn interfaces_are_ipv4_and_not_loopback() {
        for i in ipv4_interfaces() {
            assert!(!i.addr.is_loopback(), "{i:?}");
            assert!(!i.addr.is_unspecified(), "{i:?}");
        }
    }
}
