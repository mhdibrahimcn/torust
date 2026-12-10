//! Interface name / IPv4 literal -> IPv4 address (util/bind.ts's
//! resolveInterface), via getifaddrs on unix.
use std::net::{IpAddr, Ipv4Addr};

/// (name, ipv4) for every interface with an IPv4 address.
fn table() -> Vec<(String, Option<Ipv4Addr>)> {
    #[cfg(unix)]
    {
        let mut out = Vec::new();
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills a list we walk read-only and then free.
        unsafe {
            if libc::getifaddrs(&mut head) != 0 {
                return out;
            }
            let mut cur = head;
            while !cur.is_null() {
                let ifa = &*cur;
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy().into_owned();
                let mut addr = None;
                if !ifa.ifa_addr.is_null() && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    addr = Some(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)));
                }
                out.push((name, addr));
                cur = ifa.ifa_next;
            }
            libc::freeifaddrs(head);
        }
        out
    }
    #[cfg(not(unix))]
    {
        Vec::new()
    }
}

/// (name, ipv4) of every interface that has an IPv4 address.
pub fn ipv4_table() -> Vec<(String, Ipv4Addr)> {
    table().into_iter().filter_map(|(n, a)| a.map(|a| (n, a))).collect()
}

pub fn interface_names() -> Vec<String> {
    let mut names: Vec<String> = table().into_iter().map(|(n, _)| n).collect();
    names.dedup();
    names
}

/// An IPv4 literal must be assigned to some interface; a name matches
/// case-insensitively and needs an IPv4 address. None = down.
pub fn resolve_interface(spec: &str) -> Option<IpAddr> {
    let spec = spec.trim();
    let t = table();
    if let Ok(ip) = spec.parse::<Ipv4Addr>() {
        return t.iter().any(|(_, a)| *a == Some(ip)).then_some(IpAddr::V4(ip));
    }
    t.iter().find(|(n, a)| n.eq_ignore_ascii_case(spec) && a.is_some()).and_then(|(_, a)| a.map(IpAddr::V4))
}

#[cfg(test)]
mod tests {
    #[test]
    fn loopback_resolves() {
        assert_eq!(super::resolve_interface("127.0.0.1"), Some("127.0.0.1".parse().unwrap()));
        assert_eq!(super::resolve_interface("no-such-if0"), None);
    }
}
