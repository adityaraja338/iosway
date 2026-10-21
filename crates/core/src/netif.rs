//! This PC's IPv4 interfaces and subnet arithmetic, for discovery (one query
//! socket per interface), Wake-on-LAN (directed broadcasts) and direct mode
//! (which local address the Mac can reach). Built on `if-addrs`.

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
    todo!("W3: if_addrs::get_if_addrs(), IPv4, !is_loopback()")
}

/// Whether `a` and `b` are on the same subnet under `netmask`
/// (`a & mask == b & mask`).
pub fn same_subnet(a: Ipv4Addr, b: Ipv4Addr, netmask: Ipv4Addr) -> bool {
    let _ = (a, b, netmask);
    todo!("W3")
}

/// The directed broadcast address of `addr`'s subnet: `addr | !netmask`
/// (192.168.1.40/255.255.255.0 → 192.168.1.255).
pub fn broadcast(addr: Ipv4Addr, netmask: Ipv4Addr) -> Ipv4Addr {
    let _ = (addr, netmask);
    todo!("W3")
}
