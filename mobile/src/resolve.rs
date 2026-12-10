//! Turn an add() input (magnet, info hash, http(s) .torrent link, raw
//! .torrent bytes) into the queue's AddInput. Mirrors daemon::runtime::add_input,
//! which is behind the `tui` feature.
use torust::sources::{magnet, torrent_file};
use torust::types::AddInput;

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Link,
    Text,
}

pub fn classify(input: &str) -> Kind {
    let l = input.trim().to_ascii_lowercase();
    if l.starts_with("http://") || l.starts_with("https://") {
        Kind::Link
    } else {
        Kind::Text
    }
}

fn from_parts(parsed: magnet::ParsedMagnet, torrent: Option<torrent_file::TorrentFileInfo>, name: Option<String>, seed_time_ms: Option<u64>) -> AddInput {
    let id = parsed.info_hash.clone();
    let name = name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .or_else(|| parsed.name.clone().filter(|n| !n.is_empty()))
        .unwrap_or_else(|| id.clone());
    AddInput {
        id,
        name,
        magnet: parsed.magnet,
        size_bytes: torrent.as_ref().map(|t| t.size_bytes).filter(|s| *s > 0),
        private: torrent.as_ref().and_then(|t| t.private.then_some(true)),
        torrent_bytes: torrent.map(|t| t.bytes),
        source: None,
        seed_time_ms,
    }
}

/// Magnet or bare info hash (no network).
pub fn from_text(input: &str, seed_time_ms: Option<u64>) -> Result<AddInput, String> {
    magnet::parse_input(input)
        .map(|p| from_parts(p, None, None, seed_time_ms))
        .ok_or_else(|| "not a magnet link, info hash or http(s) .torrent link".to_string())
}

/// Raw .torrent bytes.
pub fn from_bytes(bytes: Vec<u8>, name: Option<String>, seed_time_ms: Option<u64>) -> Result<AddInput, String> {
    let t = torrent_file::magnet_from_torrent_bytes(bytes).ok_or_else(|| "not a valid .torrent file".to_string())?;
    Ok(from_parts(t.parsed.clone(), Some(t), name, seed_time_ms))
}

/// Any add() input; fetches http(s) links.
pub async fn resolve(input: &str, seed_time_ms: Option<u64>) -> Result<AddInput, String> {
    match classify(input) {
        Kind::Link => {
            let t = torrent_file::read_torrent_link(input.trim()).await.map_err(|e| format!("{e:#}"))?;
            Ok(from_parts(t.parsed.clone(), Some(t), None, seed_time_ms))
        }
        Kind::Text => from_text(input, seed_time_ms),
    }
}
