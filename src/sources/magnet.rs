//! OWNER: sources agent. Port of sources/magnet.ts.
use super::net::encode_uri_component;
use regex::Regex;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMagnet {
    /// lowercase hex
    pub info_hash: String,
    /// `dn` when the magnet has one, else the info hash (always Some here).
    pub name: Option<String>,
    pub magnet: String,
    pub trackers: Vec<String>,
}

pub const TRACKERS: [&str; 11] = [
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://tracker.openbittorrent.com:6969/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.dler.org:6969/announce",
    // HTTP(S) endpoints so peer discovery still works where UDP is blocked.
    "http://tracker.opentrackr.org:1337/announce",
    "http://tracker.openbittorrent.com:80/announce",
    "http://tracker.dler.org:6969/announce",
    "https://tracker.tamersunion.org:443/announce",
];

/// Magnet URI, bare 40-hex or 32-base32 info hash. None otherwise.
pub fn parse_input(input: &str) -> Option<ParsedMagnet> {
    let s = input.trim();
    if let Some(m) = parse_magnet(s) {
        return Some(m);
    }
    if !is_info_hash(s) {
        return None;
    }
    let info_hash = normalize_info_hash(s)?;
    let magnet = build_magnet(&info_hash, Some(&info_hash), &[]);
    Some(ParsedMagnet { name: Some(info_hash.clone()), trackers: trackers_of(&magnet).unwrap_or_default(), info_hash, magnet })
}

/// extra trackers first (they win on duplicates), then the public defaults.
pub fn build_magnet(info_hash: &str, name: Option<&str>, trackers: &[String]) -> String {
    build_magnet_with(info_hash, name.unwrap_or(info_hash), trackers, &TRACKERS)
}

/// buildMagnet with an explicit fallback list (empty for a private torrent).
pub fn build_magnet_with(info_hash: &str, name: &str, extra: &[String], fallback: &[&str]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = format!("magnet:?xt=urn:btih:{info_hash}&dn={}", encode_uri_component(name));
    for t in extra.iter().map(|s| s.as_str()).chain(fallback.iter().copied()) {
        let url = t.trim();
        if url.is_empty() || !seen.insert(url.to_string()) {
            continue;
        }
        out.push_str("&tr=");
        // The TS filters on the trimmed form but encodes the original.
        out.push_str(&encode_uri_component(t));
    }
    out
}

const BASE32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn base32_to_hex(b32: &str) -> Option<String> {
    let mut bits = 0u32;
    let mut value: u32 = 0;
    let mut out = String::new();
    for c in b32.to_ascii_uppercase().bytes() {
        let idx = BASE32.iter().position(|&x| x == c)? as u32;
        value = (value << 5) | idx;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push_str(&format!("{:02x}", (value >> bits) & 0xff));
            value &= (1 << bits) - 1;
        }
    }
    (out.len() == 40).then_some(out)
}

/// normalizeInfoHash: 32-char base32 -> hex, else lowercase. Returns None for
/// an empty input only (the TS never fails; callers validate shape first).
pub fn normalize_info_hash(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    if raw.chars().count() == 32 {
        return Some(base32_to_hex(raw).unwrap_or_else(|| raw.to_lowercase()));
    }
    Some(raw.to_lowercase())
}

fn magnet_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)xt=urn:btih:([a-f0-9]{40}|[a-z2-7]{32})").unwrap())
}

pub fn is_info_hash(input: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)^(?:[a-f0-9]{40}|[a-z2-7]{32})$").unwrap()).is_match(input.trim())
}

fn starts_magnet(s: &str) -> bool {
    s.len() >= 8 && s.as_bytes()[..8].eq_ignore_ascii_case(b"magnet:?")
}

/// parseMagnet: a magnet URI (the whole input) with a btih hash.
pub fn parse_magnet(input: &str) -> Option<ParsedMagnet> {
    let s = input.trim();
    if !starts_magnet(s) {
        return None;
    }
    let m = magnet_re().captures(s)?;
    let info_hash = normalize_info_hash(&m[1])?;
    let mut name = info_hash.clone();
    if let Ok(u) = url::Url::parse(s) {
        if let Some((_, dn)) = u.query_pairs().find(|(k, _)| k == "dn") {
            if !dn.is_empty() {
                name = dn.into_owned();
            }
        }
    }
    Some(ParsedMagnet { info_hash, name: Some(name), magnet: s.to_string(), trackers: trackers_of(s).unwrap_or_default() })
}

/// The magnet's `tr` values (decoded, trimmed, non-empty). None for a non-magnet.
pub fn trackers_of(magnet: &str) -> Option<Vec<String>> {
    let s = magnet.trim();
    if !starts_magnet(s) {
        return None;
    }
    let u = url::Url::parse(s).ok()?;
    Some(
        u.query_pairs()
            .filter(|(k, _)| k == "tr")
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect(),
    )
}

/// `primary` byte for byte with only the trackers it is missing appended.
pub fn merge_magnet_trackers(primary: &str, others: &[&str]) -> String {
    let Some(own) = trackers_of(primary) else { return primary.to_string() };
    let mut seen: std::collections::HashSet<String> = own.into_iter().collect();
    let mut extra = Vec::new();
    for other in others {
        for url in trackers_of(other).unwrap_or_default() {
            if seen.insert(url.clone()) {
                extra.push(url);
            }
        }
    }
    if extra.is_empty() {
        return primary.to_string();
    }
    let mut out = primary.trim().to_string();
    for t in extra {
        out.push_str("&tr=");
        out.push_str(&encode_uri_component(&t));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    const H: &str = "abcdef0123456789abcdef0123456789abcdef01";

    #[test]
    fn parses_magnets() {
        let m = parse_magnet(&format!("magnet:?xt=urn:btih:{H}&dn=Cool+Movie")).unwrap();
        assert_eq!(m.info_hash, H);
        assert_eq!(m.name.as_deref(), Some("Cool Movie"));
        let b = parse_magnet("magnet:?xt=urn:btih:MFRGGZDFMZTWQ2LKNNWG23TPOBYXE43U&dn=X").unwrap();
        assert_eq!(b.info_hash.len(), 40);
        assert!(b.info_hash.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(parse_magnet(&format!("magnet:?xt=urn:btih:{H}")).unwrap().name.as_deref(), Some(H));
        assert!(parse_magnet("not a magnet").is_none());
        assert!(parse_magnet("magnet:?xt=urn:btih:tooshort").is_none());
        assert!(parse_magnet(&format!("prefix magnet:?xt=urn:btih:{}", "a".repeat(40))).is_none());
    }

    #[test]
    fn input_and_build() {
        let p = parse_input(&H.to_uppercase()).unwrap();
        assert_eq!(p.info_hash, H);
        assert!(p.magnet.starts_with(&format!("magnet:?xt=urn:btih:{H}&dn={H}&tr=")));
        assert!(parse_input("the matrix").is_none());
        let out = build_magnet("abc123", Some("My Movie 2024"), &[]);
        assert!(out.contains("dn=My%20Movie%202024"));
        assert!(out.contains(&encode_uri_component("http://tracker.opentrackr.org:1337/announce")));
        let own = "http://private.example.org/announce?pk=xyz".to_string();
        let out = build_magnet("abc", Some("x"), &[own.clone(), TRACKERS[0].to_string()]);
        let first = out.find("&tr=").unwrap();
        assert!(out[first..].starts_with(&format!("&tr={}", encode_uri_component(&own))));
        assert_eq!(out.matches(&encode_uri_component(TRACKERS[0])).count(), 1);
        let private = build_magnet_with("abc", "x", &[own.clone()], &[]);
        assert_eq!(private.matches("&tr=").count(), 1);
    }

    #[test]
    fn merges_trackers() {
        let a = format!("magnet:?xt=urn:btih:{H}&tr=udp%3A%2F%2Fa");
        let b = format!("magnet:?xt=urn:btih:{H}&tr=udp%3A%2F%2Fa&tr=udp%3A%2F%2Fb&xl=5");
        assert_eq!(merge_magnet_trackers(&a, &[&b]), format!("{a}&tr=udp%3A%2F%2Fb"));
        assert_eq!(merge_magnet_trackers(&b, &[&a]), b);
        assert_eq!(merge_magnet_trackers("", &[&a]), "");
    }
}
