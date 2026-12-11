//! Shared data types. JSON shape (camelCase) matches the TypeScript torust so
//! `search` output and the serve API stay compatible.
use serde::{Deserialize, Serialize};

pub type SourceId = String;

pub const CUSTOM_SOURCE_PREFIX: &str = "custom:";
/// Key prefix for a row that has no info hash yet, only a .torrent link.
pub const LINK_KEY: &str = "link:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SourceGroup {
    Games,
    Movies,
    TV,
    Anime,
}

impl SourceGroup {
    pub const ORDER: [SourceGroup; 4] = [Self::Games, Self::Movies, Self::TV, Self::Anime];
    pub fn label(self) -> &'static str {
        match self {
            Self::Games => "Games",
            Self::Movies => "Movies",
            Self::TV => "TV",
            Self::Anime => "Anime",
        }
    }
    /// `--category` name.
    pub fn from_category(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "games" => Some(Self::Games),
            "movies" => Some(Self::Movies),
            "tv" => Some(Self::TV),
            "anime" => Some(Self::Anime),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentResult {
    pub info_hash: String,
    pub name: String,
    pub size_bytes: u64,
    pub seeders: u32,
    pub leechers: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_files: Option<u32>,
    pub source: SourceId,
    pub magnet: String,
    /// Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health_known: Option<bool>,
    /// The row's own .torrent URL when the source gave no magnet. Never shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadStatus {
    Downloading,
    Queued,
    Paused,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeedStatus {
    Seeding,
    Paused,
    Missing,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueItem {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceId>,
    pub magnet: String,
    pub dir: String,
    pub status: DownloadStatus,
    /// 0.0..=1.0
    pub progress: f64,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    /// bytes/sec
    pub speed: u64,
    pub peers: u32,
    /// Peers found (DHT, trackers, known ones) since it last started,
    /// connected or not; `peers` counts the connected ones.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub peers_found: u32,
    /// seconds
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// unix ms
    pub added_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_time_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeedItem {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceId>,
    pub magnet: String,
    pub dir: String,
    pub size_bytes: u64,
    pub status: SeedStatus,
    pub upload_speed: u64,
    pub uploaded: u64,
    pub peers: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracker_error: Option<String>,
}

/// A finished download ("Recently downloaded").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceId>,
    pub magnet: String,
    pub dir: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u32>,
    /// unix ms
    pub completed_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_time_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<bool>,
}

/// What a caller hands the queue to start a download.
#[derive(Debug, Clone, Default)]
pub struct AddInput {
    /// Lowercase hex info hash.
    pub id: String,
    pub name: String,
    /// Magnet URI. May be empty when `torrent_bytes` is set.
    pub magnet: String,
    /// Raw .torrent, when added from a file/link (skips metadata fetch).
    pub torrent_bytes: Option<Vec<u8>>,
    pub source: Option<SourceId>,
    pub size_bytes: Option<u64>,
    /// Some(0) = never stop seeding; None = daemon-wide default.
    pub seed_time_ms: Option<u64>,
    pub private: Option<bool>,
}

/// One file of a torrent, as shown in the add picker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFile {
    /// librqbit file id: pass these back as the selection. Padding files are
    /// left out of the list but still counted, so ids can skip numbers.
    pub index: usize,
    /// Path inside the torrent, "/"-separated, without the torrent's own
    /// folder (that is `TorrentPreview::folder`).
    pub path: String,
    pub size: u64,
}

/// One file of an added torrent with its progress (`Queue::file_progress`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileProgress {
    /// Path inside the torrent, "/"-separated, without the torrent's own folder.
    pub path: String,
    pub size: u64,
    /// Bytes verified on disk.
    pub done: u64,
    /// False = left out in the picker: not downloaded.
    pub selected: bool,
}

/// The first files of a torrent in torrent order (padding files left out).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileList {
    pub files: Vec<FileProgress>,
    /// Files in the torrent; more than `files.len()` when the list was cut.
    pub total: usize,
}

/// A torrent's metadata before it is added (`Queue::preview`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentPreview {
    /// Lowercase hex info hash.
    pub info_hash: String,
    pub name: String,
    /// Magnet to pass to the add (the input magnet, or one built from the
    /// .torrent's trackers).
    pub magnet: String,
    pub total_bytes: u64,
    pub private: bool,
    pub multi_file: bool,
    /// Folder a multi-file torrent is written into under the download dir
    /// ("" for a single file).
    pub folder: String,
    pub files: Vec<PreviewFile>,
    /// Raw .torrent. Put it in `AddInput::torrent_bytes` so the add skips a
    /// second metadata fetch.
    #[serde(skip)]
    pub torrent_bytes: Vec<u8>,
    /// Already known to the queue: "downloading", "queued", "paused",
    /// "failed", "seeding", "seed-paused", "seed-missing" or "completed".
    /// An add of a non-failed queue item returns Duplicate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkOptions {
    /// Interface name or IP to bind every connection to (VPN).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dht_port: Option<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkStatus {
    pub interface: Option<String>,
    pub address: Option<String>,
    pub online: bool,
    pub listen_port: Option<u16>,
    pub dht_port: Option<u16>,
    pub incoming_peers: u32,
}

/// Engine event pushed to UI / daemons.
#[derive(Debug, Clone)]
pub enum QueueEvent {
    /// Items / seeds / history changed (poll tick or action).
    Changed,
    Completed { id: String, name: String },
    Failed { id: String, name: String, error: String },
}
