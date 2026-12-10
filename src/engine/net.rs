//! Interface binding (ports util/bind.ts resolveInterface + download/network.ts).
//!
//! librqbit binds by *device* (`SessionOptions::bind_device_name`: IP_BOUND_IF
//! on macOS, SO_BINDTODEVICE on Linux) for DHT, TCP/uTP listen + outgoing,
//! trackers and LSD, so an IP spec is resolved to its interface name. Gap:
//! on Windows librqbit's HTTP tracker client is not device-bound.
use crate::types::NetworkOptions;
use network_interface::{Addr, NetworkInterface, NetworkInterfaceConfig};
use std::net::{IpAddr, Ipv4Addr};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundAddress {
    pub iface: String,
    pub address: Ipv4Addr,
}

/// (name, IPv4 addresses) of every interface.
pub type InterfaceTable = Vec<(String, Vec<Ipv4Addr>)>;

pub fn interface_table() -> InterfaceTable {
    let mut out: InterfaceTable = Vec::new();
    for ni in NetworkInterface::show().unwrap_or_default() {
        let v4: Vec<Ipv4Addr> = ni.addr.iter().filter_map(|a| if let Addr::V4(v) = a { Some(v.ip) } else { None }).collect();
        match out.iter_mut().find(|(n, _)| *n == ni.name) {
            Some((_, a)) => a.extend(v4),
            None => out.push((ni.name.clone(), v4)),
        }
    }
    out
}

pub fn interface_names(table: &InterfaceTable) -> Vec<String> {
    let mut n: Vec<String> = table.iter().map(|(n, _)| n.clone()).collect();
    n.sort();
    n
}

/// `spec` = interface name (exact, then case-insensitive) or IPv4 literal.
/// An interface without an IPv4 address counts as down.
pub fn resolve_interface(spec: &str, table: &InterfaceTable) -> Option<BoundAddress> {
    let want = spec.trim();
    if want.is_empty() {
        return None;
    }
    if let Ok(ip) = want.parse::<Ipv4Addr>() {
        return table.iter().find(|(_, a)| a.contains(&ip)).map(|(n, _)| BoundAddress { iface: n.clone(), address: ip });
    }
    let entry = table.iter().find(|(n, _)| n == want).or_else(|| table.iter().find(|(n, _)| n.eq_ignore_ascii_case(want)))?;
    entry.1.first().map(|ip| BoundAddress { iface: entry.0.clone(), address: *ip })
}

/// RFC 5737 address not assigned here: HTTP binds to it while the interface is
/// down, so requests fail closed instead of leaking out the default route.
pub fn unroutable_address(table: &InterfaceTable) -> IpAddr {
    const UNROUTABLE: [Ipv4Addr; 3] =
        [Ipv4Addr::new(192, 0, 2, 1), Ipv4Addr::new(198, 51, 100, 1), Ipv4Addr::new(203, 0, 113, 1)];
    let used: Vec<Ipv4Addr> = table.iter().flat_map(|(_, a)| a.iter().copied()).collect();
    IpAddr::V4(UNROUTABLE.into_iter().find(|a| !used.contains(a)).unwrap_or(UNROUTABLE[0]))
}

/// Patch semantics (NetworkOptions has no "null"): a `Some` field replaces the
/// current one; `Some("")` / `Some(0)` clears it; `None` keeps it.
pub fn apply_network_patch(current: &NetworkOptions, patch: &NetworkOptions) -> NetworkOptions {
    let mut next = current.clone();
    if let Some(i) = &patch.interface {
        next.interface = if i.trim().is_empty() { None } else { Some(i.trim().to_string()) };
    }
    if let Some(p) = patch.peer_port {
        next.peer_port = (p != 0).then_some(p);
    }
    if let Some(p) = patch.dht_port {
        next.dht_port = (p != 0).then_some(p);
    }
    next
}

fn port_env(name: &str) -> Option<u16> {
    std::env::var(name).ok()?.trim().parse::<u16>().ok().filter(|p| *p > 0)
}

/// TORLINK_INTERFACE / TORLINK_PEER_PORT / TORLINK_DHT_PORT (bad values ignored).
pub fn network_from_env() -> NetworkOptions {
    let interface = std::env::var("TORLINK_INTERFACE").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let peer_port = port_env("TORLINK_PEER_PORT");
    let dht_port = port_env("TORLINK_DHT_PORT").filter(|d| Some(*d) != peer_port);
    NetworkOptions { interface, peer_port, dht_port }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> InterfaceTable {
        vec![
            ("lo0".into(), vec![Ipv4Addr::LOCALHOST]),
            ("NordLynx".into(), vec![Ipv4Addr::new(10, 5, 0, 2)]),
            ("utun4".into(), vec![]),
        ]
    }

    #[test]
    fn resolves() {
        let t = table();
        assert_eq!(resolve_interface("nordlynx", &t).unwrap().iface, "NordLynx");
        assert_eq!(resolve_interface("10.5.0.2", &t).unwrap().iface, "NordLynx");
        assert!(resolve_interface("utun4", &t).is_none());
        assert!(resolve_interface("10.9.9.9", &t).is_none());
        assert!(resolve_interface("  ", &t).is_none());
        assert_eq!(unroutable_address(&t), IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)));
    }

    #[test]
    fn patches() {
        let cur = NetworkOptions { interface: Some("wg0".into()), peer_port: Some(1), dht_port: Some(2) };
        let p = NetworkOptions { interface: Some(String::new()), peer_port: None, dht_port: Some(0) };
        assert_eq!(apply_network_patch(&cur, &p), NetworkOptions { interface: None, peer_port: Some(1), dht_port: None });
    }
}
