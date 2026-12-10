//! OWNER: sources agent. Port of sources/torrentFile.ts (parse-torrent replaced
//! by a small bencode reader; info hash = SHA-1 of the raw info dict bytes).
use super::magnet::{build_magnet_with, parse_magnet, trackers_of, ParsedMagnet, TRACKERS};
use super::net::{is_loopback, read_capped};
use sha1::{Digest, Sha1};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct TorrentFileInfo {
    pub parsed: ParsedMagnet,
    pub bytes: Vec<u8>,
    pub private: bool,
    pub size_bytes: u64,
}

/// A .torrent is metadata, not payload: anything larger is not one.
pub const MAX_TORRENT_BYTES: usize = 16 * 1024 * 1024;

// ---- bencode -------------------------------------------------------------

#[derive(Debug, Clone)]
enum B<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<B<'a>>),
    /// Values plus the raw span each value occupied (for the info hash).
    Dict(BTreeMap<&'a [u8], (B<'a>, &'a [u8])>),
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn value(&mut self) -> Option<B<'a>> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let c = *self.buf.get(self.pos)?;
        let v = match c {
            b'i' => {
                self.pos += 1;
                let end = self.pos + self.buf[self.pos..].iter().position(|&b| b == b'e')?;
                let s = std::str::from_utf8(&self.buf[self.pos..end]).ok()?;
                self.pos = end + 1;
                B::Int(s.parse().ok()?)
            }
            b'l' => {
                self.pos += 1;
                let mut items = Vec::new();
                while *self.buf.get(self.pos)? != b'e' {
                    items.push(self.value()?);
                }
                self.pos += 1;
                B::List(items)
            }
            b'd' => {
                self.pos += 1;
                let mut map = BTreeMap::new();
                while *self.buf.get(self.pos)? != b'e' {
                    let B::Bytes(k) = self.bytes()? else { return None };
                    let start = self.pos;
                    let v = self.value()?;
                    map.insert(k, (v, &self.buf[start..self.pos]));
                }
                self.pos += 1;
                B::Dict(map)
            }
            b'0'..=b'9' => self.bytes()?,
            _ => return None,
        };
        self.depth -= 1;
        Some(v)
    }

    fn bytes(&mut self) -> Option<B<'a>> {
        let colon = self.pos + self.buf[self.pos..].iter().position(|&b| b == b':')?;
        let len: usize = std::str::from_utf8(&self.buf[self.pos..colon]).ok()?.parse().ok()?;
        let start = colon + 1;
        let end = start.checked_add(len)?;
        if end > self.buf.len() {
            return None;
        }
        self.pos = end;
        Some(B::Bytes(&self.buf[start..end]))
    }
}

fn get<'b, 'a>(d: &'b BTreeMap<&'a [u8], (B<'a>, &'a [u8])>, k: &str) -> Option<&'b B<'a>> {
    d.get(k.as_bytes()).map(|(v, _)| v)
}

fn text(b: Option<&B>) -> Option<String> {
    match b? {
        B::Bytes(s) => Some(String::from_utf8_lossy(s).into_owned()),
        _ => None,
    }
}

fn int(b: Option<&B>) -> Option<i64> {
    match b? {
        B::Int(i) => Some(*i),
        _ => None,
    }
}

fn parse(bytes: &[u8]) -> Option<TorrentFileInfo> {
    // A .torrent is a bencoded dictionary (and parse-torrent takes any 20 bytes
    // for a raw info hash, a short error page included).
    if bytes.first() != Some(&b'd') || bytes.len() == 20 {
        return None;
    }
    let mut r = Reader { buf: bytes, pos: 0, depth: 0 };
    let B::Dict(root) = r.value()? else { return None };
    let (info, info_raw) = root.get(b"info".as_slice())?;
    let B::Dict(info) = info else { return None };

    // What parse-torrent insists on.
    let name = text(get(info, "name.utf-8")).or_else(|| text(get(info, "name")))?;
    int(get(info, "piece length"))?;
    if !matches!(get(info, "pieces"), Some(B::Bytes(_))) {
        return None;
    }
    let size_bytes: u64 = match get(info, "files") {
        Some(B::List(files)) => files
            .iter()
            .map(|f| match f {
                B::Dict(fd) => int(get(fd, "length")).unwrap_or(0).max(0) as u64,
                _ => 0,
            })
            .sum(),
        _ => int(get(info, "length"))?.max(0) as u64,
    };

    let info_hash = hex::encode(Sha1::digest(info_raw));
    let private = int(get(info, "private")).is_some_and(|p| p != 0);

    let mut announce: Vec<String> = Vec::new();
    if let Some(B::List(tiers)) = get(&root, "announce-list").filter(|b| matches!(b, B::List(l) if !l.is_empty())) {
        for tier in tiers {
            if let B::List(urls) = tier {
                for u in urls {
                    if let Some(s) = text(Some(u)) {
                        announce.push(s);
                    }
                }
            }
        }
    } else if let Some(s) = text(get(&root, "announce")) {
        announce.push(s);
    }
    let mut seen = std::collections::HashSet::new();
    announce.retain(|a| seen.insert(a.clone()));

    let name = if name.is_empty() { info_hash.clone() } else { name };
    let fallback: &[&str] = if private { &[] } else { &TRACKERS };
    let magnet = build_magnet_with(&info_hash, &name, &announce, fallback);
    Some(TorrentFileInfo {
        parsed: ParsedMagnet {
            trackers: trackers_of(&magnet).unwrap_or_default(),
            info_hash,
            name: Some(name),
            magnet,
        },
        bytes: bytes.to_vec(),
        private,
        size_bytes,
    })
}

pub fn magnet_from_torrent_bytes(bytes: Vec<u8>) -> Option<TorrentFileInfo> {
    if bytes.is_empty() || bytes.len() > MAX_TORRENT_BYTES {
        return None;
    }
    parse(&bytes)
}

/// magnetFromTorrentFile: read a .torrent from disk (None if missing/invalid).
pub fn magnet_from_torrent_file(path: &std::path::Path) -> Option<TorrentFileInfo> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() as usize > MAX_TORRENT_BYTES {
        return None;
    }
    magnet_from_torrent_bytes(std::fs::read(path).ok()?)
}

/// How long a link gets, redirects and body together.
pub const LINK_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_HOPS: usize = 5;

fn link_client(local: bool) -> &'static reqwest::Client {
    // Redirects are followed by hand: a hop may pass on to a magnet link.
    static BOUND: OnceLock<reqwest::Client> = OnceLock::new();
    static LOCAL: OnceLock<reqwest::Client> = OnceLock::new();
    let make = |bind: Option<std::net::IpAddr>| {
        let mut b = reqwest::Client::builder()
            .user_agent(crate::util::http::USER_AGENT)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15));
        if let Some(ip) = bind {
            b = b.local_address(ip);
        }
        b.build().expect("http client")
    };
    if local {
        LOCAL.get_or_init(|| make(None))
    } else {
        BOUND.get_or_init(|| make(crate::util::http::bind_address()))
    }
}

/// A link that answered with a magnet (by redirect) rather than a file.
fn from_magnet(p: ParsedMagnet) -> TorrentFileInfo {
    TorrentFileInfo { parsed: p, bytes: Vec::new(), private: false, size_bytes: 0 }
}

/// Fetch a row's `.torrent` link (only when the user picks it). One request per
/// hop, no retry. Errors never quote the address (it can hold a key). When the
/// link redirects to a magnet, `bytes` is empty.
pub async fn read_torrent_link(url: &str) -> anyhow::Result<TorrentFileInfo> {
    read_torrent_link_within(url, LINK_TIMEOUT).await
}

pub async fn read_torrent_link_within(link: &str, limit: Duration) -> anyhow::Result<TorrentFileInfo> {
    let secs = limit.as_secs_f64();
    match tokio::time::timeout(limit, follow(link)).await {
        Ok(r) => r,
        Err(_) => anyhow::bail!("the torrent link did not answer in {secs}s"),
    }
}

async fn follow(link: &str) -> anyhow::Result<TorrentFileInfo> {
    let silent = || anyhow::anyhow!("the torrent link did not answer");
    let mut url = link.to_string();
    for _hop in 0..=MAX_HOPS {
        let at = url::Url::parse(&url).map_err(|_| silent())?;
        if !at.username().is_empty() || at.password().is_some() {
            anyhow::bail!("the torrent link carries a login, which torlink does not send");
        }
        let res = link_client(is_loopback(&url)).get(at.clone()).send().await.map_err(|_| silent())?;
        let status = res.status();
        if status.is_redirection() {
            if let Some(next) = res.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()) {
                let next = next.to_string();
                drop(res);
                if let Some(m) = parse_magnet(&next) {
                    return Ok(from_magnet(m));
                }
                let Ok(joined) = at.join(&next) else { break };
                if !matches!(joined.scheme(), "http" | "https") {
                    break;
                }
                url = joined.to_string();
                continue;
            }
        }
        if !status.is_success() {
            anyhow::bail!("the torrent link returned {}", status.as_u16());
        }
        let bytes = read_capped(res, MAX_TORRENT_BYTES).await.map_err(|_| silent())?;
        if let Some(info) = bytes.and_then(magnet_from_torrent_bytes) {
            return Ok(info);
        }
        break;
    }
    anyhow::bail!("the torrent link did not lead to a torrent")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn torrent(private: bool, announce_list: bool) -> (Vec<u8>, Vec<u8>) {
        let mut info = b"d6:lengthi1234e4:name5:hello12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaa".to_vec();
        if private {
            info.extend_from_slice(b"7:privatei1e");
        }
        info.push(b'e');
        let mut t = b"d8:announce19:http://a.example/an".to_vec();
        if announce_list {
            t.extend_from_slice(b"13:announce-listll19:http://b.example/anel19:http://a.example/anee");
        }
        t.extend_from_slice(b"4:info");
        t.extend_from_slice(&info);
        t.push(b'e');
        (t, info)
    }

    #[test]
    fn reads_a_torrent() {
        let (bytes, info) = torrent(false, false);
        let t = magnet_from_torrent_bytes(bytes.clone()).unwrap();
        assert_eq!(t.parsed.info_hash, hex::encode(Sha1::digest(&info)));
        assert_eq!(t.parsed.name.as_deref(), Some("hello"));
        assert_eq!(t.size_bytes, 1234);
        assert!(!t.private);
        assert_eq!(t.parsed.trackers[0], "http://a.example/an");
        assert!(t.parsed.trackers.len() > 1);
        assert_eq!(t.bytes, bytes);
    }

    #[test]
    fn private_torrent_keeps_only_its_trackers() {
        let (bytes, _) = torrent(true, true);
        let t = magnet_from_torrent_bytes(bytes).unwrap();
        assert!(t.private);
        assert_eq!(t.parsed.trackers, vec!["http://b.example/an", "http://a.example/an"]);
    }

    #[test]
    fn rejects_non_torrents() {
        assert!(magnet_from_torrent_bytes(b"<html>nope</html>".to_vec()).is_none());
        assert!(magnet_from_torrent_bytes(vec![]).is_none());
        assert!(magnet_from_torrent_bytes(b"d4:infod4:name1:xee".to_vec()).is_none());
        assert!(magnet_from_torrent_bytes(b"d4:infod".to_vec()).is_none());
    }
}
