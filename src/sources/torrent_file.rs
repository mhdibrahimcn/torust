//! OWNER: sources agent.
use super::magnet::ParsedMagnet;

#[derive(Debug, Clone)]
pub struct TorrentFileInfo {
    pub parsed: ParsedMagnet,
    pub bytes: Vec<u8>,
    pub private: bool,
    pub size_bytes: u64,
}

pub fn magnet_from_torrent_bytes(bytes: Vec<u8>) -> Option<TorrentFileInfo> {
    let _ = bytes;
    todo!()
}

/// Fetch a row's `.torrent` link (only when the user picks it).
pub async fn read_torrent_link(url: &str) -> anyhow::Result<TorrentFileInfo> {
    let _ = url;
    todo!()
}
