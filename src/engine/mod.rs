//! Download engine on librqbit. OWNER: engine agent.
//!
//! Contract used by ui/ and daemon/ (keep these signatures). `Queue` is cheap
//! to clone (Arc inside) and every method is safe from any task.
use crate::types::*;
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct QueueOptions {
    /// 0 = unlimited (TORLINK_MAX_DOWNLOADS).
    pub max_downloads: usize,
    pub playlist: bool,
    pub network: NetworkOptions,
    /// Daemon-wide --seed-time; None = seed forever.
    pub seed_time_ms: Option<u64>,
    /// With seed_time: delete data when the limit hits.
    pub delete_files_on_reap: bool,
    /// Restore saved queue/seeds/history from disk at start.
    pub restore: bool,
}

#[derive(Clone)]
pub struct Queue {
    _p: (),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddOutcome {
    Added,
    Duplicate,
    Invalid,
}

impl Queue {
    pub async fn start(opts: QueueOptions) -> anyhow::Result<Self> { let _ = opts; todo!() }
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<QueueEvent> { todo!() }
    pub fn items(&self) -> Vec<QueueItem> { todo!() }
    pub fn seeds(&self) -> Vec<SeedItem> { todo!() }
    pub fn history(&self) -> Vec<HistoryItem> { todo!() }
    pub fn has(&self, id: &str) -> bool { let _ = id; todo!() }
    pub async fn add(&self, input: AddInput, dir: PathBuf) -> AddOutcome { let _ = (input, dir); todo!() }
    pub async fn pause(&self, id: &str) { let _ = id; todo!() }
    pub async fn resume(&self, id: &str) { let _ = id; todo!() }
    pub async fn toggle_pause(&self, id: &str) { let _ = id; todo!() }
    pub async fn retry(&self, id: &str) { let _ = id; todo!() }
    pub async fn retry_failed(&self) { todo!() }
    /// Cancel an active download (keeps files).
    pub async fn cancel(&self, id: &str) { let _ = id; todo!() }
    /// Remove from any list; optionally delete data on disk.
    pub async fn remove(&self, id: &str, delete_files: bool) -> bool { let _ = (id, delete_files); todo!() }
    pub async fn start_seeding(&self, id: &str) { let _ = id; todo!() }
    pub async fn stop_seeding(&self, id: &str) { let _ = id; todo!() }
    pub async fn toggle_seeding(&self, id: &str) { let _ = id; todo!() }
    /// None = inherit daemon-wide; Some(0) = never stop.
    pub fn set_seed_time(&self, id: &str, ms: Option<u64>) -> bool { let _ = (id, ms); todo!() }
    pub fn remove_history(&self, id: &str) { let _ = id; todo!() }
    pub fn clear_history(&self) { todo!() }
    /// Write <name>.torrent into dir; returns its path.
    pub async fn export_torrent_file(&self, id: &str) -> Option<PathBuf> { let _ = id; todo!() }
    pub fn set_trackers(&self, trackers: Vec<String>) { let _ = trackers; todo!() }
    pub fn network_status(&self) -> NetworkStatus { todo!() }
    pub async fn reconfigure_network(&self, patch: NetworkOptions) -> Result<NetworkStatus, String> { let _ = patch; todo!() }
    /// Create a .torrent for local data (for `seed`), save it beside the data,
    /// and seed it. Returns (magnet, torrent path).
    pub async fn seed_path(&self, path: PathBuf, seed_time_ms: Option<u64>) -> anyhow::Result<(String, PathBuf)> { let _ = (path, seed_time_ms); todo!() }
    /// Flush state to disk and stop the session.
    pub async fn shutdown(&self) { todo!() }
}
