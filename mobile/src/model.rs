//! FFI records + mapping from the torust core types. Field names follow the
//! Kotlin contract (UniFFI turns snake_case into camelCase).
use std::collections::HashMap;
use torust::sources::{SearchEvent as CoreSearchEvent, Source};
use torust::types as core;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Category {
    Games,
    Movies,
    Tv,
    Anime,
}

impl From<core::SourceGroup> for Category {
    fn from(g: core::SourceGroup) -> Self {
        match g {
            core::SourceGroup::Games => Self::Games,
            core::SourceGroup::Movies => Self::Movies,
            core::SourceGroup::TV => Self::Tv,
            core::SourceGroup::Anime => Self::Anime,
        }
    }
}

impl From<Category> for core::SourceGroup {
    fn from(c: Category) -> Self {
        match c {
            Category::Games => Self::Games,
            Category::Movies => Self::Movies,
            Category::Tv => Self::TV,
            Category::Anime => Self::Anime,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DownloadStatus {
    Downloading,
    Queued,
    Paused,
    Completed,
    Failed,
}

impl From<core::DownloadStatus> for DownloadStatus {
    fn from(s: core::DownloadStatus) -> Self {
        match s {
            core::DownloadStatus::Downloading => Self::Downloading,
            core::DownloadStatus::Queued => Self::Queued,
            core::DownloadStatus::Paused => Self::Paused,
            core::DownloadStatus::Completed => Self::Completed,
            core::DownloadStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SeedStatus {
    Seeding,
    Paused,
    Missing,
}

impl From<core::SeedStatus> for SeedStatus {
    fn from(s: core::SeedStatus) -> Self {
        match s {
            core::SeedStatus::Seeding => Self::Seeding,
            core::SeedStatus::Paused => Self::Paused,
            core::SeedStatus::Missing => Self::Missing,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DownloadItem {
    pub id: String,
    pub name: String,
    /// Source id ("yts", "custom:x"); empty when added by hand.
    pub source: String,
    pub status: DownloadStatus,
    /// 0.0..=1.0
    pub progress: f64,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
    pub speed_bps: u64,
    /// Not tracked per download by the core (always 0 while downloading).
    pub upload_bps: u64,
    pub peers: u32,
    pub eta_seconds: Option<u64>,
    pub error: Option<String>,
    pub dir: String,
    /// unix ms
    pub added_at: i64,
}

impl From<&core::QueueItem> for DownloadItem {
    fn from(q: &core::QueueItem) -> Self {
        Self {
            id: q.id.clone(),
            name: q.name.clone(),
            source: q.source.clone().unwrap_or_default(),
            status: q.status.into(),
            progress: q.progress.clamp(0.0, 1.0),
            total_bytes: q.total_bytes,
            downloaded_bytes: q.downloaded_bytes,
            speed_bps: q.speed,
            upload_bps: 0,
            peers: q.peers,
            eta_seconds: q.eta,
            error: q.error.clone(),
            dir: q.dir.clone(),
            added_at: q.added_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SeedItem {
    pub id: String,
    pub name: String,
    pub source: String,
    pub dir: String,
    pub size_bytes: u64,
    pub status: SeedStatus,
    pub upload_bps: u64,
    pub uploaded_bytes: u64,
    pub peers: u32,
    pub tracker_error: Option<String>,
}

impl From<&core::SeedItem> for SeedItem {
    fn from(s: &core::SeedItem) -> Self {
        Self {
            id: s.id.clone(),
            name: s.name.clone(),
            source: s.source.clone().unwrap_or_default(),
            dir: s.dir.clone(),
            size_bytes: s.size_bytes,
            status: s.status.into(),
            upload_bps: s.upload_speed,
            uploaded_bytes: s.uploaded,
            peers: s.peers,
            tracker_error: s.tracker_error.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HistoryItem {
    pub id: String,
    pub name: String,
    pub source: String,
    pub dir: String,
    pub size_bytes: u64,
    pub files: Option<u32>,
    /// unix ms
    pub completed_at: i64,
    pub magnet: String,
}

impl From<&core::HistoryItem> for HistoryItem {
    fn from(h: &core::HistoryItem) -> Self {
        Self {
            id: h.id.clone(),
            name: h.name.clone(),
            source: h.source.clone().unwrap_or_default(),
            dir: h.dir.clone(),
            size_bytes: h.size_bytes,
            files: h.files,
            completed_at: h.completed_at,
            magnet: h.magnet.clone(),
        }
    }
}

/// One direct HTTP/HTTPS download (`TorustEngine::add_http`). Ids are 12 hex
/// characters, so they never collide with a torrent's 40-char info hash.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HttpDownload {
    pub id: String,
    /// The file name (final once the server named it), else from the link.
    pub name: String,
    pub url: String,
    /// The link's host without "www.".
    pub host: String,
    /// Where the link came from: "link" (typed / pasted), "shared" (share
    /// sheet), or what the app passed to add_http.
    pub source: String,
    pub status: DownloadStatus,
    pub downloaded_bytes: u64,
    /// None until the server reported a size (or never, for chunked bodies).
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub eta_seconds: Option<u64>,
    /// Connections open right now (0 unless downloading).
    pub connections: u32,
    /// The server takes byte ranges: pausing keeps the progress.
    pub resumable: bool,
    /// Folder the file is saved in.
    pub dir: String,
    /// The finished file, or where it will be once the name is known.
    pub saved_path: Option<String>,
    pub error: Option<String>,
    /// unix ms
    pub added_at: i64,
    /// unix ms
    pub completed_at: Option<i64>,
}

/// `TorustEngine::probe_http`: what a link would download, for the add
/// preview. `error` is set (and the rest empty) when the server could not be
/// asked; the link may still be added.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LinkProbe {
    pub name: String,
    pub size: Option<u64>,
    pub resumable: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct Snapshot {
    pub downloads: Vec<DownloadItem>,
    pub seeds: Vec<SeedItem>,
    pub history: Vec<HistoryItem>,
    /// Direct downloads, in add order. Finished ones stay here (Completed)
    /// until removed.
    pub http: Vec<HttpDownload>,
}

impl Snapshot {
    pub fn build(items: &[core::QueueItem], seeds: &[core::SeedItem], history: &[core::HistoryItem]) -> Self {
        Self {
            downloads: items.iter().map(Into::into).collect(),
            seeds: seeds.iter().map(Into::into).collect(),
            history: history.iter().map(Into::into).collect(),
            http: vec![],
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SearchResult {
    /// Lowercase hex info hash, or "link:<url>" for rows that only have a
    /// .torrent link.
    pub info_hash: String,
    pub name: String,
    pub size_bytes: u64,
    pub seeders: u32,
    pub leechers: u32,
    pub source: String,
    /// Magnet URI, or the http(s) .torrent link when the source gave no
    /// magnet. Either way it is a valid `TorustEngine::add` input.
    pub magnet: String,
    pub category: Category,
    /// Unix seconds.
    pub added: Option<i64>,
}

/// Which category a result belongs to: the searched one, else the source's
/// first group, else Movies.
pub fn result_category(searched: Option<Category>, source: &str, groups: &HashMap<String, Category>) -> Category {
    searched.or_else(|| groups.get(source).copied()).unwrap_or(Category::Movies)
}

pub fn search_result(r: &core::TorrentResult, category: Category) -> SearchResult {
    let magnet = if r.magnet.is_empty() { r.link.clone().unwrap_or_default() } else { r.magnet.clone() };
    SearchResult {
        info_hash: r.info_hash.clone(),
        name: r.name.clone(),
        size_bytes: r.size_bytes,
        seeders: r.seeders,
        leechers: r.leechers,
        source: r.source.clone(),
        magnet,
        category,
        added: r.added,
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum SearchEvent {
    Results { source: String, results: Vec<SearchResult> },
    SourceDone { id: String, ok: bool, error: Option<String> },
    Finished,
}

/// source id -> first group, for results of an all-category search.
pub fn source_groups(sources: &[std::sync::Arc<dyn Source>]) -> HashMap<String, Category> {
    sources.iter().filter_map(|s| s.groups().first().map(|g| (s.id(), Category::from(*g)))).collect()
}

pub fn search_event(ev: CoreSearchEvent, searched: Option<Category>, groups: &HashMap<String, Category>) -> SearchEvent {
    match ev {
        CoreSearchEvent::Results { source, results } => {
            let cat = result_category(searched, &source, groups);
            SearchEvent::Results { results: results.iter().map(|r| search_result(r, cat)).collect(), source }
        }
        CoreSearchEvent::Done(rep) => SearchEvent::SourceDone { ok: rep.code == "ok", error: rep.error, id: rep.id },
        CoreSearchEvent::Finished => SearchEvent::Finished,
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SourceInfo {
    pub id: String,
    pub label: String,
    pub groups: Vec<Category>,
}

pub fn source_info(s: &dyn Source) -> SourceInfo {
    SourceInfo { id: s.id(), label: s.label(), groups: s.groups().iter().map(|g| (*g).into()).collect() }
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum AddResult {
    Added { id: String, name: String },
    Duplicate { id: String },
    Invalid { reason: String },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Settings {
    /// Absolute path new downloads go to.
    pub download_dir: String,
    /// Concurrent downloads; 0 = unlimited.
    pub max_downloads: u32,
    /// Seed this long after a download completes; 0 = no limit.
    pub seed_minutes: u32,
    /// Stored for the app; the engine itself does not watch connectivity.
    pub wifi_only: bool,
    /// Extra trackers added to every magnet (udp/http/https/ws/wss).
    pub trackers: Vec<String>,
    /// Connections per direct download, 1-32 (config.json `httpConnections`,
    /// shared with the desktop app). Applies to downloads started afterwards.
    pub http_connections: u32,
    /// Cap for all direct downloads together, bytes per second; 0 = no limit
    /// (config.json `httpSpeedLimit`).
    pub http_speed_limit: u64,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum TorustError {
    #[error("invalid argument: {msg}")]
    Invalid { msg: String },
    #[error("engine failed to start: {msg}")]
    Startup { msg: String },
    #[error("engine is shut down")]
    ShutDown,
    #[error("i/o error: {msg}")]
    Io { msg: String },
}
