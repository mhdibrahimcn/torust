//! .torrent / magnet helpers the engine needs on its own (independent of
//! sources::magnet so the engine stays testable).
use librqbit::dht::Id20;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq)]
pub struct TorrentInfo {
    /// Lowercase hex.
    pub info_hash: String,
    pub name: Option<String>,
    pub private: bool,
    pub total_bytes: u64,
    /// Multi-file torrents live in a folder named after the torrent.
    pub multi_file: bool,
    /// Paths relative to the download dir (incl. the torrent folder for
    /// multi-file torrents), "/"-separated, padding files skipped.
    pub files: Vec<String>,
    pub trackers: Vec<String>,
}

pub fn parse_torrent(bytes: &[u8]) -> Option<TorrentInfo> {
    let t = librqbit::torrent_from_bytes(bytes).ok()?;
    let info_hash = t.info_hash.as_string();
    let mut trackers: Vec<String> = Vec::new();
    for tr in t.iter_announce() {
        if let Ok(s) = std::str::from_utf8(tr.as_ref()) {
            if !s.is_empty() && !trackers.iter().any(|x| x == s) {
                trackers.push(s.to_string());
            }
        }
    }
    let v = t.info.data.validate().ok()?;
    let name = v.name().map(|n| n.into_owned());
    let multi_file = v.info().files.is_some();
    let private = v.info().private;
    let total_bytes = v.lengths().total_length();
    let top = folder_name(name.as_deref(), &info_hash);
    let mut files = Vec::new();
    for fd in v.iter_file_details() {
        if fd.attrs().padding {
            continue;
        }
        let rel = fd.filename.to_vec().join("/");
        if multi_file {
            files.push(format!("{top}/{rel}"));
        } else {
            files.push(rel);
        }
    }
    Some(TorrentInfo { info_hash, name, private, total_bytes, multi_file, files, trackers })
}

/// The folder a multi-file torrent is written into: its own name when that is
/// a single safe path component, the info hash otherwise.
pub fn folder_name(name: Option<&str>, id: &str) -> String {
    match name {
        Some(n) if is_safe_component(n) => n.to_string(),
        _ => id.to_string(),
    }
}

fn is_safe_component(n: &str) -> bool {
    if n.is_empty() || n.contains('/') || n.contains('\\') || n.contains('\0') {
        return false;
    }
    let mut c = Path::new(n).components();
    matches!((c.next(), c.next()), (Some(Component::Normal(_)), None))
}

/// librqbit writes file paths relative to the output folder without the
/// torrent's own folder, so a multi-file torrent gets `dir/<name>`.
pub fn output_folder(dir: &Path, name: Option<&str>, multi_file: bool, id: &str) -> PathBuf {
    if multi_file { dir.join(folder_name(name, id)) } else { dir.to_path_buf() }
}

pub fn normalize_hash(s: &str) -> Option<String> {
    let s = s.trim();
    if s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(s.to_ascii_lowercase());
    }
    None
}

pub fn id20(hex: &str) -> Option<Id20> {
    Id20::from_str(hex).ok()
}

pub fn magnet_hash(magnet: &str) -> Option<String> {
    librqbit::Magnet::parse(magnet).ok()?.as_id20().map(|i| i.as_string())
}

pub fn magnet_trackers(magnet: &str) -> Vec<String> {
    librqbit::Magnet::parse(magnet).map(|m| m.trackers).unwrap_or_default()
}

/// BEP 9 `x.pe` peer hints (`host:port`, IP literals only).
pub fn magnet_peers(magnet: &str) -> Vec<SocketAddr> {
    let Ok(u) = url::Url::parse(magnet) else { return vec![] };
    u.query_pairs().filter(|(k, _)| k == "x.pe").filter_map(|(_, v)| v.parse::<SocketAddr>().ok()).collect()
}

/// Append extra announce URLs (skipping ones already present).
pub fn append_trackers(magnet: &str, extra: &[String]) -> String {
    let have = magnet_trackers(magnet);
    let mut out = magnet.to_string();
    for t in extra {
        if t.is_empty() || have.iter().any(|h| h == t) {
            continue;
        }
        out.push(if out.contains('?') { '&' } else { '?' });
        out.push_str("tr=");
        out.push_str(&urlencoding::encode(t));
    }
    out
}

pub fn build_magnet(hash: &str, name: Option<&str>, trackers: &[String]) -> String {
    let mut m = format!("magnet:?xt=urn:btih:{hash}");
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        m.push_str("&dn=");
        m.push_str(&urlencoding::encode(n));
    }
    append_trackers(&m, trackers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnet_helpers() {
        let h = "0123456789abcdef0123456789abcdef01234567";
        let m = build_magnet(h, Some("a b"), &["udp://t.example:80/announce".into()]);
        assert_eq!(magnet_hash(&m).as_deref(), Some(h));
        assert_eq!(magnet_trackers(&m), vec!["udp://t.example:80/announce".to_string()]);
        let m2 = append_trackers(&m, &["udp://t.example:80/announce".into(), "http://x/a".into()]);
        assert_eq!(magnet_trackers(&m2).len(), 2);
        let m3 = format!("{m}&x.pe=127.0.0.1:6881");
        assert_eq!(magnet_peers(&m3), vec!["127.0.0.1:6881".parse().unwrap()]);
        assert!(normalize_hash("ABCDEF0123456789abcdef0123456789ABCDEF01").is_some());
        assert!(normalize_hash("xyz").is_none());
    }

    #[test]
    fn folders() {
        assert_eq!(output_folder(Path::new("/d"), Some("Show"), true, "id"), PathBuf::from("/d/Show"));
        assert_eq!(output_folder(Path::new("/d"), Some("../x"), true, "id"), PathBuf::from("/d/id"));
        assert_eq!(output_folder(Path::new("/d"), Some("f.mkv"), false, "id"), PathBuf::from("/d"));
    }
}
