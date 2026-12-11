//! Headless runtime: drive the download queue without the TUI. One Queue
//! startup shared by seed/watch/serve, and one `add_input` the watch folder
//! and the HTTP API share (ports daemon/runtime.ts).
use crate::config::agents::AgentPermissions;
use crate::engine::bandwidth::SpeedLimits;
use crate::engine::{AddOutcome, Queue, QueueOptions};
use crate::http::HttpItem;
use crate::sources::{magnet, torrent_file};
use crate::types::*;
use parking_lot::Mutex;
use std::path::{Path, PathBuf};

pub struct Runtime {
    pub queue: Queue,
    pub download_dir: PathBuf,
    /// The configured network options; POST /network patches these and hands
    /// the engine the full result.
    pub network: Mutex<NetworkOptions>,
}

/// TORUST_MAX_DOWNLOADS: 0 / unset / junk = unlimited.
pub fn max_downloads_from_env() -> usize {
    std::env::var("TORUST_MAX_DOWNLOADS")
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| v.floor() as usize)
        .unwrap_or(0)
}

/// Playlist default: on unless TORUST_NO_PLAYLIST is set non-empty.
pub fn playlist_default() -> bool {
    std::env::var("TORUST_NO_PLAYLIST").map(|v| v.is_empty()).unwrap_or(true)
}

pub struct RuntimeOptions {
    pub download_dir: Option<String>,
    pub playlist: Option<bool>,
    pub network: NetworkOptions,
    pub seed_time_ms: Option<u64>,
    pub delete_files: bool,
    /// Speed limits, seed ratio and UPnP (config.json + flags).
    pub transfer: crate::config::transfer::Transfer,
}

/// librqbit tuning for the transfer settings (UPnP).
pub fn start_config(t: &crate::config::transfer::Transfer) -> crate::engine::StartConfig {
    crate::engine::StartConfig { dirs: None, tuning: crate::engine::EngineTuning { upnp: t.upnp, ..Default::default() } }
}

pub async fn start_runtime(opts: RuntimeOptions) -> anyhow::Result<Runtime> {
    let cfg = crate::config::load_config();
    let queue = Queue::start_with(
        QueueOptions {
            max_downloads: max_downloads_from_env(),
            playlist: opts.playlist.unwrap_or_else(playlist_default),
            network: opts.network.clone(),
            seed_time_ms: opts.seed_time_ms.filter(|ms| *ms > 0),
            delete_files_on_reap: opts.delete_files,
            restore: true,
            trackers: cfg.trackers.clone(),
            default_trackers: cfg.default_trackers,
        },
        start_config(&opts.transfer),
    )
    .await?;
    queue.apply_transfer_settings(&opts.transfer).await;
    queue.set_trackers(cfg.trackers.clone());
    let download_dir = match opts.download_dir.as_deref().map(str::trim) {
        Some(d) if !d.is_empty() => crate::config::normalize_dir(d),
        _ => cfg.download_dir,
    };
    Ok(Runtime { queue, download_dir, network: Mutex::new(opts.network) })
}

/// What `add_input` is handed.
pub enum Input {
    Text(String),
    TorrentBytes(Vec<u8>),
}

#[derive(Debug, Clone, Default)]
pub struct AddOptions {
    /// Treat an input ending in .torrent as a local path. Only the watch
    /// folder opts in; the HTTP API must never reach the local filesystem.
    pub allow_torrent_path: bool,
    /// Per-torrent seed limit; None inherits the daemon-wide one.
    pub seed_time_ms: Option<u64>,
    /// The info hash a link is claimed to lead to.
    pub expect: Option<String>,
    /// Save here instead of the download folder (absolute).
    pub dir: Option<PathBuf>,
}

/// What an agent asks of a direct (HTTP) download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpControl {
    Pause,
    Resume,
    Remove { delete_files: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct AddResult {
    pub outcome: AddOutcome,
    pub info_hash: Option<String>,
}

/// POST /network body: outer None = key absent (keep), Some(None) = null (clear).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NetworkPatch {
    pub interface: Option<Option<String>>,
    pub peer_port: Option<Option<u16>>,
    pub dht_port: Option<Option<u16>>,
}

impl NetworkPatch {
    pub fn apply(&self, base: &NetworkOptions) -> NetworkOptions {
        let mut n = base.clone();
        if let Some(v) = &self.interface { n.interface = v.clone(); }
        if let Some(v) = self.peer_port { n.peer_port = v; }
        if let Some(v) = self.dht_port { n.dht_port = v; }
        n
    }
}

/// The slice of the queue the HTTP API and watcher need, so both are testable
/// without an engine.
#[allow(async_fn_in_trait)]
pub trait Backend: Send + Sync {
    fn has(&self, id: &str) -> bool;
    fn items(&self) -> Vec<QueueItem>;
    fn seeds(&self) -> Vec<SeedItem>;
    fn history(&self) -> Vec<HistoryItem>;
    async fn pause(&self, id: &str);
    async fn resume(&self, id: &str);
    async fn start_seeding(&self, id: &str);
    async fn stop_seeding(&self, id: &str);
    async fn remove(&self, id: &str, delete_files: bool) -> bool;
    fn set_seed_time(&self, id: &str, ms: Option<u64>) -> bool;
    /// Hash the torrent's data on disk again. False = unknown id.
    async fn force_recheck(&self, _id: &str) -> bool {
        false
    }
    fn network_status(&self) -> NetworkStatus;
    async fn reconfigure_network(&self, patch: NetworkPatch) -> Result<NetworkStatus, String>;
    async fn add_input(&self, input: Input, opts: AddOptions) -> AddResult;

    // AI agents (`/agent/*`). The defaults fit a daemon: everything its
    // token allows, no direct downloads.

    /// What agents may do (the desktop app's switches).
    fn permissions(&self) -> AgentPermissions {
        AgentPermissions::default()
    }
    /// An authorized call carried this `X-Torust-Client` id.
    fn note_client(&self, _id: &str) {}
    /// Direct (HTTP) downloads.
    fn http_items(&self) -> Vec<HttpItem> {
        Vec::new()
    }
    /// False = unknown id.
    fn http_control(&self, _id: &str, _op: HttpControl) -> bool {
        false
    }
    /// Queue a direct download: its id, or why not.
    fn add_http(&self, _url: &str, _dir: Option<PathBuf>) -> Result<String, String> {
        Err("direct downloads need the torust desktop app (this is a torust serve daemon)".into())
    }
    fn file_progress(&self, _id: &str) -> Option<FileList> {
        None
    }
    fn torrent_limits(&self, _id: &str) -> SpeedLimits {
        SpeedLimits::default()
    }
    /// False = unknown id.
    fn set_torrent_limits(&self, _id: &str, _limits: SpeedLimits) -> bool {
        false
    }
    /// The normal torrent limits (not the alternative ones).
    fn global_limits(&self) -> SpeedLimits {
        SpeedLimits::default()
    }
    fn set_global_limits(&self, _limits: SpeedLimits) {}
}

impl Backend for Runtime {
    fn has(&self, id: &str) -> bool { self.queue.has(id) }
    fn items(&self) -> Vec<QueueItem> { self.queue.items() }
    fn seeds(&self) -> Vec<SeedItem> { self.queue.seeds() }
    fn history(&self) -> Vec<HistoryItem> { self.queue.history() }
    async fn pause(&self, id: &str) { self.queue.pause(id).await }
    async fn resume(&self, id: &str) { self.queue.resume(id).await }
    async fn start_seeding(&self, id: &str) { self.queue.start_seeding(id).await }
    async fn stop_seeding(&self, id: &str) { self.queue.stop_seeding(id).await }
    async fn remove(&self, id: &str, delete_files: bool) -> bool { self.queue.remove(id, delete_files).await }
    fn set_seed_time(&self, id: &str, ms: Option<u64>) -> bool { self.queue.set_seed_time(id, ms) }
    async fn force_recheck(&self, id: &str) -> bool { self.queue.force_recheck(id).await }
    fn network_status(&self) -> NetworkStatus { self.queue.network_status() }
    async fn reconfigure_network(&self, patch: NetworkPatch) -> Result<NetworkStatus, String> {
        let next = patch.apply(&self.network.lock());
        if next.peer_port.is_some() && next.peer_port == next.dht_port {
            return Err("dhtPort must differ from peerPort".into());
        }
        // The engine reads None as "keep"; send explicit clears ("" / 0) so a
        // field the patch nulled is actually cleared.
        let full = NetworkOptions {
            interface: Some(next.interface.clone().unwrap_or_default()),
            peer_port: Some(next.peer_port.unwrap_or(0)),
            dht_port: Some(next.dht_port.unwrap_or(0)),
        };
        let status = self.queue.reconfigure_network(full).await?;
        *self.network.lock() = next;
        Ok(status)
    }
    async fn add_input(&self, input: Input, opts: AddOptions) -> AddResult {
        add_input(self, input, opts).await
    }
    fn file_progress(&self, id: &str) -> Option<FileList> { self.queue.file_progress(id) }
    fn torrent_limits(&self, id: &str) -> SpeedLimits { self.queue.torrent_limits(id) }
    fn set_torrent_limits(&self, id: &str, limits: SpeedLimits) -> bool { self.queue.set_torrent_limits(id, limits) }
    fn global_limits(&self) -> SpeedLimits { self.queue.bandwidth().normal }
    /// For this run (config.json keeps its own).
    fn set_global_limits(&self, limits: SpeedLimits) {
        let mut bw = self.queue.bandwidth();
        bw.normal = limits;
        self.queue.set_bandwidth(bw);
    }
}

fn invalid() -> AddResult {
    AddResult { outcome: AddOutcome::Invalid, info_hash: None }
}

/// Magnet / bare info hash / http(s) .torrent link / local .torrent (opt-in) /
/// raw .torrent bytes -> queued download. Never panics on bad input: answers
/// Invalid. Deduplicates by info hash.
pub async fn add_input(rt: &Runtime, input: Input, opts: AddOptions) -> AddResult {
    add_to_queue(&rt.queue, &rt.download_dir, input, opts).await
}

/// `add_input` for any queue: saved into `opts.dir`, else `download_dir`.
pub async fn add_to_queue(queue: &Queue, download_dir: &Path, input: Input, opts: AddOptions) -> AddResult {
    let mut torrent: Option<torrent_file::TorrentFileInfo> = None;
    let parsed = match input {
        Input::TorrentBytes(b) => {
            torrent = torrent_file::magnet_from_torrent_bytes(b);
            torrent.as_ref().map(|t| t.parsed.clone())
        }
        Input::Text(s) => {
            let t = s.trim();
            let lower = t.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                torrent = torrent_file::read_torrent_link(t).await.ok();
                if let (Some(info), Some(want)) = (&torrent, &opts.expect) {
                    if &info.parsed.info_hash != want {
                        torrent = None;
                    }
                }
                torrent.as_ref().map(|t| t.parsed.clone())
            } else if lower.ends_with(".torrent") {
                if !opts.allow_torrent_path {
                    return invalid();
                }
                let Ok(bytes) = tokio::fs::read(t).await else { return invalid() };
                torrent = torrent_file::magnet_from_torrent_bytes(bytes);
                torrent.as_ref().map(|t| t.parsed.clone())
            } else {
                magnet::parse_input(t)
            }
        }
    };
    let Some(parsed) = parsed else { return invalid() };
    let id = parsed.info_hash.clone();
    if queue.has(&id) {
        return AddResult { outcome: AddOutcome::Duplicate, info_hash: Some(id) };
    }
    let dir = opts.dir.clone().unwrap_or_else(|| download_dir.to_path_buf());
    let _ = tokio::fs::create_dir_all(&dir).await;
    let add = AddInput {
        id: id.clone(),
        name: parsed.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone()),
        magnet: parsed.magnet.clone(),
        torrent_bytes: torrent.as_ref().map(|t| t.bytes.clone()),
        source: None,
        size_bytes: torrent.as_ref().map(|t| t.size_bytes).filter(|s| *s > 0),
        seed_time_ms: opts.seed_time_ms,
        private: torrent.as_ref().and_then(|t| t.private.then_some(true)),
    };
    let outcome = queue.add(add, dir).await;
    AddResult { outcome, info_hash: Some(id) }
}

/// `[torust <mode>] <iso time> <message>` on stdout.
pub fn log(mode: &str, message: &str) {
    let stamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    println!("[torust {mode}] {stamp} {message}");
}

/// One line about the network, when an interface is configured.
pub fn describe_network(s: &NetworkStatus) -> String {
    match (&s.interface, s.online, s.listen_port) {
        (Some(i), false, _) => format!("network: {i} down; peers paused"),
        (_, _, Some(p)) => format!("network: listening on {}:{p}", s.address.as_deref().unwrap_or("*")),
        (Some(i), true, None) => format!("network: {i} up on {}", s.address.as_deref().unwrap_or("?")),
        (None, _, None) => "network: unbound".into(),
    }
}

pub fn log_network(mode: &str, queue: &Queue) {
    let s = queue.network_status();
    if s.interface.is_some() {
        log(mode, &describe_network(&s));
    }
}

/// Wait for SIGINT / SIGTERM.
pub async fn wait_for_shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut term = match signal(SignalKind::terminate()) {
            Ok(s) => s,
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Flush state (bounded wait: never hang on engine teardown, #207).
pub async fn shutdown_queue(queue: &Queue) {
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), queue.shutdown()).await;
}
