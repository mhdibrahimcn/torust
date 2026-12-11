//! Direct HTTP/HTTPS downloads: the core's `HttpManager` queue mapped to FFI
//! records. The queue runs on the engine's tokio runtime and is saved to
//! `<data dir>/data/http-queue.json`, so unfinished downloads continue after
//! the process is killed.
use crate::model::{DownloadStatus, HttpDownload, Settings};
use std::path::Path;
use torust::http::{download, HttpConfig, HttpItem, HttpStatus};

/// `source` for a link typed or pasted in the app.
pub const SOURCE_LINK: &str = "link";

pub const DEFAULT_CONNECTIONS: u32 = download::DEFAULT_CONNECTIONS as u32;
pub const MAX_CONNECTIONS: u32 = download::MAX_CONNECTIONS as u32;

/// The queue's config from the app settings. Bonding stays off on Android
/// (see `TorustEngine::build`).
pub fn config(s: &Settings, state_file: &Path) -> HttpConfig {
    HttpConfig {
        download_dir: s.download_dir.clone().into(),
        max_downloads: s.max_downloads as usize,
        connections: s.http_connections.clamp(1, MAX_CONNECTIONS) as usize,
        speed_limit: speed_limit(s),
        state_file: state_file.to_path_buf(),
        restore: true,
    }
}

/// httpSpeedLimit 0 = no limit.
pub fn speed_limit(s: &Settings) -> Option<u64> {
    (s.http_speed_limit > 0).then_some(s.http_speed_limit)
}

pub fn status(s: HttpStatus) -> DownloadStatus {
    match s {
        HttpStatus::Queued => DownloadStatus::Queued,
        HttpStatus::Running => DownloadStatus::Downloading,
        HttpStatus::Paused => DownloadStatus::Paused,
        HttpStatus::Completed => DownloadStatus::Completed,
        HttpStatus::Failed => DownloadStatus::Failed,
    }
}

/// The file name to show: the final one, else the requested one, else the
/// link's last path segment, else the host.
pub fn display_name(it: &HttpItem) -> String {
    let from_url = || url::Url::parse(it.url()).ok().and_then(|u| torust::http::names::name_from_url(&u));
    it.name
        .clone()
        .or_else(|| it.request.filename.clone())
        .or_else(from_url)
        .filter(|n| !n.trim().is_empty())
        .map(|n| torust::http::names::sanitize_filename(&n))
        .unwrap_or_else(|| host(it.url()))
}

/// "example.com" (no "www."), or "" when the link has no host.
pub fn host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
        .unwrap_or_default()
}

pub fn item(it: &HttpItem) -> HttpDownload {
    let done = it.status == HttpStatus::Completed;
    let name = display_name(it);
    let saved_path = match &it.path {
        Some(p) => Some(p.to_string_lossy().into_owned()),
        None => it.name.as_ref().map(|n| it.dir.join(n).to_string_lossy().into_owned()),
    };
    HttpDownload {
        id: it.id.clone(),
        name,
        url: it.url().to_string(),
        host: host(it.url()),
        source: it.request.source.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| SOURCE_LINK.into()),
        status: status(it.status),
        downloaded_bytes: it.downloaded,
        total_bytes: if done { Some(it.downloaded) } else { it.total },
        speed_bps: if it.status == HttpStatus::Running { it.speed } else { 0 },
        eta_seconds: if it.status == HttpStatus::Running { it.eta_secs } else { None },
        connections: if it.status == HttpStatus::Running { it.connections as u32 } else { 0 },
        resumable: it.resumable,
        dir: it.dir.to_string_lossy().into_owned(),
        saved_path,
        error: it.error.clone(),
        added_at: it.added_at.saturating_mul(1000),
        completed_at: it.completed_at.map(|t| t.saturating_mul(1000)),
    }
}

/// Trimmed, non-empty, and without path separators.
pub fn clean_filename(name: Option<String>) -> Option<String> {
    name.filter(|n| !n.trim().is_empty()).map(|n| torust::http::names::sanitize_filename(n.trim()))
}
