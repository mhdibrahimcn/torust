//! Who gets the browser's referrer, user agent and cookies, the download
//! client, and redirect following that applies those rules on every hop.
use super::DownloadRequest;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT_ENCODING, COOKIE, LOCATION, REFERER, USER_AGENT};
use std::sync::OnceLock;
use std::time::Duration;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const READ_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_REDIRECTS: usize = 10;

/// "dl.cdn.example.co.uk" -> "example.co.uk", from the full Public Suffix
/// List (private suffixes included, so "a.duckdns.org" and "b.duckdns.org"
/// are different sites). IPs, single labels and bare suffixes stay as they
/// are.
pub fn registrable_domain(host: &str) -> String {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h.parse::<std::net::IpAddr>().is_ok() || h.starts_with('[') {
        return h;
    }
    match psl::domain_str(&h) {
        Some(d) => d.to_string(),
        None => h,
    }
}

/// True when the browser's referrer and user agent may go to `target`: the
/// same registrable domain as the request URL, never from https to http.
pub fn same_site(origin: &url::Url, target: &url::Url) -> bool {
    // Never relax from https to http, not even on the same host.
    if origin.scheme() == "https" && target.scheme() != "https" {
        return false;
    }
    let (Some(a), Some(b)) = (origin.host_str(), target.host_str()) else { return false };
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    a == b || registrable_domain(&a) == registrable_domain(&b)
}

/// True when the browser's cookies may go to `target`: the exact host of the
/// request URL (cookies the browser gave are scoped to it, host-only ones
/// included), never from https to http.
pub fn same_host(origin: &url::Url, target: &url::Url) -> bool {
    if origin.scheme() == "https" && target.scheme() != "https" {
        return false;
    }
    match (origin.host_str(), target.host_str()) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && origin.port_or_known_default() == target.port_or_known_default(),
        _ => false,
    }
}

/// The headers one request to `target` carries. Referrer and user agent only
/// when `target` is the same site as the request's own URL; cookies only to
/// its exact host.
pub fn headers_for(req: &DownloadRequest, origin: &url::Url, target: &url::Url) -> HeaderMap {
    let mut h = HeaderMap::new();
    // Byte ranges and sizes are of the stored bytes, so never decode.
    h.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    let trusted = same_site(origin, target);
    let ua = req
        .user_agent
        .as_deref()
        .filter(|_| trusted)
        .and_then(|v| HeaderValue::from_str(v).ok())
        .unwrap_or_else(|| HeaderValue::from_static(crate::util::http::USER_AGENT));
    h.insert(USER_AGENT, ua);
    if trusted {
        if let Some(v) = req.referrer.as_deref().filter(|r| r.starts_with("http")).and_then(|v| HeaderValue::from_str(v).ok()) {
            h.insert(REFERER, v);
        }
        if let Some(c) = req.cookies.as_deref().map(str::trim).filter(|c| !c.is_empty() && same_host(origin, target)) {
            if let Ok(mut v) = HeaderValue::from_str(c) {
                v.set_sensitive(true);
                h.insert(COOKIE, v);
            }
        }
    }
    h
}

fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_gzip()
        .no_brotli()
        .pool_max_idle_per_host(32)
        .tcp_nodelay(true)
        .http1_only()
}

/// The download client: HTTP/1.1 (one TCP connection per segment), no
/// automatic decompression, no automatic redirects (followed by hand so the
/// header rules apply per hop), connect timeout 15 s, bound to --interface.
pub fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        let mut b = builder();
        if let Some(ip) = crate::util::http::bind_address() {
            b = b.local_address(ip);
        }
        b.build().expect("http download client")
    })
}

/// One way out: an interface and a client whose sockets leave through it.
#[derive(Clone)]
pub struct Path {
    pub name: String,
    pub client: reqwest::Client,
}

static BOND: parking_lot::Mutex<Option<Vec<String>>> = parking_lot::Mutex::new(None);

/// Spread segments over these interfaces ("en0", "en7", ... or "auto").
/// An empty list or a single interface means the default route. Overrides
/// config.json `httpBond` / TORUST_HTTP_BOND; takes effect for downloads
/// that start afterwards.
pub fn set_bond(interfaces: Vec<String>) {
    *BOND.lock() = Some(interfaces);
}

/// "auto" or "en0, en7" -> list.
pub fn parse_bond(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect()
}

/// The bonding setting: set_bond, else TORUST_HTTP_BOND, else config.json
/// `httpBond` (true = "auto", a string, or a list of names).
pub fn bond_setting() -> Vec<String> {
    let mut g = BOND.lock();
    g.get_or_insert_with(|| {
        let raw = std::env::var("TORUST_HTTP_BOND").ok().or_else(|| {
            let v: serde_json::Value = crate::config::read_json(&crate::config::config_file()).unwrap_or_default();
            match v.get("httpBond") {
                Some(serde_json::Value::Bool(true)) => Some("auto".into()),
                Some(serde_json::Value::String(s)) => Some(s.clone()),
                Some(serde_json::Value::Array(a)) => Some(a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(",")),
                _ => None,
            }
        });
        parse_bond(raw.as_deref().unwrap_or(""))
    })
    .clone()
}

/// Interfaces worth bonding: up, with a routable IPv4 address, and not a
/// loopback, tunnel, bridge or container link.
pub fn bond_candidates() -> Vec<String> {
    let skip = ["lo", "utun", "awdl", "llw", "bridge", "docker", "veth", "br-", "virbr", "vbox", "vmnet", "tun", "tap", "wg", "zt", "tailscale", "anpi", "ap", "gif", "stf", "p2p", "ipsec"];
    let mut out: Vec<String> = Vec::new();
    for (name, ip) in crate::util::netif::ipv4_table() {
        let lower = name.to_ascii_lowercase();
        if skip.iter().any(|p| lower.starts_with(p)) || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
            continue;
        }
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The paths a download may use: one per bonded interface that is up, or
/// just the default client.
pub fn paths() -> Vec<Path> {
    let want = bond_setting();
    let want = if want.iter().any(|w| w == "auto") { bond_candidates() } else { want };
    let mut out = Vec::new();
    if want.len() >= 2 {
        for name in want {
            let Some(ip) = crate::util::netif::resolve_interface(&name) else { continue };
            if let Some(c) = bound_client(&name, ip) {
                out.push(Path { name, client: c });
            }
        }
    }
    if out.len() < 2 {
        return vec![Path { name: "default".into(), client: client().clone() }];
    }
    out
}

/// macOS and Linux: IP_BOUND_IF / SO_BINDTODEVICE, so the route lookup uses
/// that link (a source address alone still leaves through the default one).
/// Elsewhere: the source address (Windows' strong host model honors it).
type BoundKey = (String, std::net::IpAddr);

fn bound_cache() -> &'static parking_lot::Mutex<std::collections::HashMap<BoundKey, reqwest::Client>> {
    static CACHE: OnceLock<parking_lot::Mutex<std::collections::HashMap<BoundKey, reqwest::Client>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Cached per (interface, address), so later downloads reuse its pooled
/// connections and TLS sessions; an address change builds a new one.
fn bound_client(name: &str, ip: std::net::IpAddr) -> Option<reqwest::Client> {
    let key = (name.to_string(), ip);
    if let Some(c) = bound_cache().lock().get(&key) {
        return Some(c.clone());
    }
    let c = build_bound(name, ip)?;
    Some(bound_cache().lock().entry(key).or_insert(c).clone())
}

#[allow(unused_variables)]
fn build_bound(name: &str, ip: std::net::IpAddr) -> Option<reqwest::Client> {
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android", target_os = "ios"))]
    let b = builder().interface(name).local_address(ip);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android", target_os = "ios")))]
    let b = builder().local_address(ip);
    b.build().ok()
}

/// GET `url` with `extra` headers, following up to 10 redirects. Each hop
/// gets the browser headers only when it is the same site as `origin`.
/// Returns the response and the URL that answered.
pub async fn get_following(
    client: &reqwest::Client,
    req: &DownloadRequest,
    origin: &url::Url,
    url: &url::Url,
    extra: &HeaderMap,
) -> Result<(reqwest::Response, url::Url), reqwest::Error> {
    let mut cur = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let mut headers = headers_for(req, origin, &cur);
        for (k, v) in extra {
            headers.insert(k.clone(), v.clone());
        }
        let resp = client.get(cur.clone()).headers(headers).send().await?;
        if resp.status().is_redirection() {
            if let Some(next) = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|l| cur.join(l).ok())
                .filter(|u| matches!(u.scheme(), "http" | "https"))
            {
                cur = next;
                continue;
            }
        }
        return Ok((resp, cur));
    }
    // Out of hops: hand back the last redirect as is; the caller reports it.
    let resp = client.get(cur.clone()).headers(headers_for(req, origin, &cur)).send().await?;
    Ok((resp, cur))
}

#[cfg(test)]
mod tests {
    #[test]
    fn bound_clients_are_cached_per_interface_and_address() {
        // Building a client opens no socket, so any name will do.
        let ip = std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1));
        let other = std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 2));
        let has = |n: &str, ip| super::bound_cache().lock().contains_key(&(n.to_string(), ip));
        let count = || super::bound_cache().lock().keys().filter(|k| k.0 == "torust-test0").count();
        super::bound_client("torust-test0", ip).unwrap();
        assert!(has("torust-test0", ip));
        super::bound_client("torust-test0", ip).unwrap();
        assert_eq!(count(), 1, "same interface and address: the same client");
        super::bound_client("torust-test0", other).unwrap();
        assert_eq!(count(), 2, "a new address gets its own client");
    }
}
