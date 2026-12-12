//! Download engine on librqbit. OWNER: engine agent.
//!
//! Contract used by ui/ and daemon/ (keep these signatures). `Queue` is cheap
//! to clone (Arc inside) and every method is safe from any task.
//!
//! Ports download/{queue,engine,persist,history,playlist,create,delete-data,
//! reconcile,bootguard,network}.ts and daemon/seed-reaper.ts.
//!
//! One librqbit `Session` serves every torrent across its life (download ->
//! seed -> missing). Magnets are resolved with a `list_only` add first, so the
//! .torrent is cached in `torrents_dir()` before any data is written and the
//! real add always starts from metadata (correct output folder, private flag
//! known, fast re-seed). Session persistence + fastresume live in
//! `session_dir()` so restarts skip the full re-hash.
//!
//! librqbit gaps (documented, not worked around): tracker refusals are only
//! logged by librqbit (no `tracker_error`), incoming-vs-outgoing peer counts
//! are not exposed (`incoming_peers` = 0), private torrents use only their
//! first tracker (librqbit limitation), and the HTTP search client's bind
//! address (`util::http::set_bind_address`) is fixed at first start.
pub mod bandwidth;
pub mod meta;
pub mod net;
pub mod persist;
pub mod playlist;
pub mod reaper;
pub mod reconcile;
#[cfg(test)]
mod tests;

use crate::types::*;
use anyhow::Context;
use librqbit::api::TorrentIdOrHash;
use librqbit::dht::DhtPersistenceConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ConnectionOptions, CreateTorrentOptions, DhtSessionConfig,
    ListenerMode, ListenerOptions, ManagedTorrent, PeerConnectionOptions, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStats, TorrentStatsState,
};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use persist::StateDirs;

const POLL: Duration = Duration::from_secs(1);
const HISTORY_MAX: usize = persist::HISTORY_CAP;
/// Consecutive stray polls before a seed is flagged missing.
const STRAY_TICKS: u32 = 2;
/// Grace after a seed's on-disk check ends before stray detection applies.
const SEED_GRACE: Duration = Duration::from_secs(10);
const REAP_EVERY_TICKS: u64 = reaper::CHECK_MS / 1000;
const GUARD_EVERY_TICKS: u64 = 2;
/// A download holds a `max_downloads` slot while it is starting (this long
/// after it was started) or reached `SLOW_RATE` within this window. Dead
/// magnets and stalled torrents keep running but free their slot, so healthy
/// queued torrents start (like qBittorrent's "slow torrents" option).
const SLOT_GRACE: Duration = Duration::from_secs(60);
/// Bytes/s a download must reach to keep its slot.
const SLOW_RATE: u64 = 2 * 1024;
/// Default wait for a magnet's file list (`Queue::preview`).
pub const PREVIEW_TIMEOUT: Duration = Duration::from_secs(90);
/// Previews kept in memory so the add after a preview skips a second fetch.
const PREVIEW_CAP: usize = 16;
const PREVIEW_TTL: Duration = Duration::from_secs(15 * 60);
/// Connected peers remembered per torrent for its next (re-)add.
const KEEP_PEERS: usize = 64;

/// Peer addresses as librqbit lists them ("1.2.3.4:6881", "[::1]:6881"),
/// at most `KEEP_PEERS`; anything else is skipped.
fn peer_addrs<'a>(keys: impl IntoIterator<Item = &'a String>) -> Vec<SocketAddr> {
    keys.into_iter().filter_map(|k| k.parse().ok()).take(KEEP_PEERS).collect()
}

/// Add `new` to the remembered peers `kept` (no duplicates), keeping the
/// newest `KEEP_PEERS`.
fn merge_peers(kept: &mut Vec<SocketAddr>, new: Vec<SocketAddr>) {
    for a in new {
        if !kept.contains(&a) {
            kept.push(a);
        }
    }
    if kept.len() > KEEP_PEERS {
        let extra = kept.len() - KEEP_PEERS;
        kept.drain(..extra);
    }
}

#[derive(Debug, Clone, Default)]
pub struct QueueOptions {
    /// 0 = unlimited (TORUST_MAX_DOWNLOADS).
    pub max_downloads: usize,
    pub playlist: bool,
    pub network: NetworkOptions,
    /// Daemon-wide --seed-time; None = seed forever.
    pub seed_time_ms: Option<u64>,
    /// With seed_time: delete data when the limit hits.
    pub delete_files_on_reap: bool,
    /// Restore saved queue/seeds/history from disk at start.
    pub restore: bool,
    /// Extra announce URLs (config `trackers`) from the first attach on, so a
    /// restored torrent is not re-added for them; `Queue::set_trackers`
    /// replaces them later.
    pub trackers: Vec<String>,
    /// Also announce public torrents to `DEFAULT_TRACKERS` (config
    /// `defaultTrackers`, on unless the user opted out). Off by default here
    /// so tests and embedders never reach public trackers by accident.
    pub default_trackers: bool,
}

/// A short list of long-lived public UDP trackers, added to every public
/// torrent unless opted out: magnets with few or no trackers find metadata
/// and their first peers sooner. Private torrents never get them (BEP 27).
pub const DEFAULT_TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://explodie.org:6969/announce",
];

/// TORUST_MAX_DOWNLOADS (0 / bad = unlimited).
pub fn max_downloads_from_env() -> usize {
    std::env::var("TORUST_MAX_DOWNLOADS").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0)
}

/// DHT routers: librqbit's two plus the classic ones, so a first start (or
/// one after a long time offline) fills the routing table sooner.
const DHT_BOOTSTRAP: &[&str] = &[
    "dht.transmissionbt.com:6881",
    "dht.libtorrent.org:25401",
    "router.bittorrent.com:6881",
    "router.utorrent.com:6881",
];
const PEER_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PEER_REQUEST_WINDOW: usize = 500;

/// Blocking permits for librqbit: max(16, 2 x cores).
fn blocking_permits() -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    (2 * cores).max(16)
}

/// librqbit knobs. Defaults are tuned for throughput.
#[derive(Debug, Clone)]
pub struct EngineTuning {
    pub dht: bool,
    /// Local service discovery (multicast).
    pub lsd: bool,
    /// UPnP port forwarding (skipped while bound to an interface).
    pub upnp: bool,
    /// uTP besides TCP (TORUST_NO_UTP disables).
    pub utp: bool,
    /// Max connected peers per torrent.
    pub peer_limit: usize,
}

impl Default for EngineTuning {
    fn default() -> Self {
        Self { dht: true, lsd: true, upnp: true, utp: std::env::var_os("TORUST_NO_UTP").is_none(), peer_limit: 200 }
    }
}

/// Extra start knobs (tests, several queues in one process).
#[derive(Debug, Clone, Default)]
pub struct StartConfig {
    /// None = the config::paths() layout.
    pub dirs: Option<StateDirs>,
    pub tuning: EngineTuning,
}

#[derive(Clone)]
pub struct Queue {
    inner: Arc<Inner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddOutcome {
    Added,
    Duplicate,
    Invalid,
}

/// What to read a torrent's file list from (`Queue::preview`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewSource {
    /// Magnet URI or bare info hash (fetches metadata from peers).
    Text(String),
    /// http(s) link to a .torrent file (a redirect to a magnet works too).
    Link(String),
    /// Raw .torrent file (no network).
    Bytes(Vec<u8>),
}

impl PreviewSource {
    /// http(s) links become `Link`, anything else `Text`.
    pub fn from_input(input: &str) -> Self {
        let t = input.trim();
        let l = t.to_ascii_lowercase();
        if l.starts_with("http://") || l.starts_with("https://") {
            Self::Link(t.to_string())
        } else {
            Self::Text(t.to_string())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewError {
    /// Not a magnet / info hash / .torrent; message is user-facing.
    Invalid(String),
    /// No torrent session (offline, or the bound VPN interface is down).
    Offline,
    /// No peer sent the metadata in time.
    Timeout,
    /// The caller's CancellationToken fired.
    Cancelled,
    /// Anything else (link fetch failed, no way to find peers, ...).
    Failed(String),
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(m) | Self::Failed(m) => f.write_str(m),
            Self::Offline => f.write_str("offline: the torrent network is not running"),
            Self::Timeout => f.write_str("no peer sent the file list in time"),
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for PreviewError {}

// ---------------------------------------------------------------------------

#[derive(Default)]
struct State {
    items: HashMap<String, QueueItem>,
    history: Vec<HistoryItem>,
    seeds: Vec<SeedItem>,
    handles: HashMap<String, Arc<ManagedTorrent>>,
    tasks: HashMap<String, JoinHandle<()>>,
    gens: HashMap<String, u64>,
    stray_hits: HashMap<String, u32>,
    /// None while a (re)started seed is still checking its files.
    seed_started: HashMap<String, Option<Instant>>,
    files: HashMap<String, Vec<String>>,
    no_playlist: HashSet<String>,
    trackers: Vec<String>,
    /// Add `DEFAULT_TRACKERS` to public torrents.
    default_trackers: bool,
    /// Selected librqbit file ids per torrent (queue, seed and history share
    /// one entry). Absent = every file. Persisted in selections.json.
    selections: HashMap<String, Vec<usize>>,
    /// Peers a preview already found, handed to the first attach.
    seen_peers: HashMap<String, Vec<SocketAddr>>,
    /// Downloads: when it was last started or last at `SLOW_RATE`+.
    last_active: HashMap<String, Instant>,
    /// Per-torrent speed caps (queue, seed and history share one entry).
    /// Persisted in torrent-limits.json.
    torrent_limits: HashMap<String, bandwidth::SpeedLimits>,
    /// The caps each torrent now in the session was added with: librqbit
    /// fixes them at add time, so a change means a re-add. Torrents librqbit
    /// restored from its own saved session have none (it does not save them).
    applied_limits: HashMap<String, bandwidth::SpeedLimits>,
    /// Torrents whose next attach hashes all data on disk (force recheck).
    recheck: HashSet<String>,
}

impl State {
    /// Downloads holding a slot (see `SLOT_GRACE`).
    fn active_count(&self) -> usize {
        self.active_count_at(Instant::now())
    }
    fn active_count_at(&self, now: Instant) -> usize {
        self.items
            .values()
            .filter(|i| i.status == DownloadStatus::Downloading)
            .filter(|i| self.last_active.get(&i.id).is_none_or(|t| now.saturating_duration_since(*t) < SLOT_GRACE))
            .count()
    }
    /// Without a session no download can move: restart every download's
    /// stall clock so none loses its slot (and the queue is not promoted past
    /// `max_downloads`) while offline.
    fn hold_slots(&mut self, now: Instant) {
        let ids: Vec<String> =
            self.items.values().filter(|i| i.status == DownloadStatus::Downloading).map(|i| i.id.clone()).collect();
        for id in ids {
            self.last_active.insert(id, now);
        }
    }
    /// Configured extra trackers, then the defaults when enabled (no dupes).
    fn extra_trackers(&self) -> Vec<String> {
        let mut out = self.trackers.clone();
        if self.default_trackers {
            for t in DEFAULT_TRACKERS {
                if !out.iter().any(|x| x == t) {
                    out.push(t.to_string());
                }
            }
        }
        out
    }
    fn has_slot(&self, max: usize) -> bool {
        max == 0 || self.active_count() < max
    }
    fn seed(&self, id: &str) -> Option<&SeedItem> {
        self.seeds.iter().find(|s| s.id == id)
    }
    fn seed_mut(&mut self, id: &str) -> Option<&mut SeedItem> {
        self.seeds.iter_mut().find(|s| s.id == id)
    }
    fn hist(&self, id: &str) -> Option<&HistoryItem> {
        self.history.iter().find(|h| h.id == id)
    }
    fn wanted(&self, id: &str) -> bool {
        self.items.get(id).is_some_and(|i| i.status == DownloadStatus::Downloading)
            || self.seed(id).is_some_and(|s| s.status == SeedStatus::Seeding)
    }
    fn tracked(&self, id: &str) -> bool {
        self.items.contains_key(id) || self.seed(id).is_some()
    }
    fn gen(&self, id: &str) -> u64 {
        self.gens.get(id).copied().unwrap_or(0)
    }
    fn bump(&mut self, id: &str) -> u64 {
        let g = self.gens.entry(id.to_string()).or_insert(0);
        *g += 1;
        *g
    }
    /// Stop tracking the live torrent (abort a pending attach).
    /// Forget everything tied to the old librqbit session before a rebuild.
    /// The new session restores torrents from librqbit's saved state without
    /// their own speed caps, so `applied_limits` goes too: the next attach
    /// then re-adds each capped torrent with its caps.
    fn drop_session(&mut self) {
        let ids: Vec<String> = self.handles.keys().chain(self.tasks.keys()).cloned().collect();
        for id in ids {
            self.take_handle(&id);
        }
        self.applied_limits.clear();
        let seeding: Vec<String> = self.seeds.iter().filter(|x| x.status == SeedStatus::Seeding).map(|x| x.id.clone()).collect();
        for id in seeding {
            self.seed_started.insert(id, None);
        }
        self.zero_live_stats();
    }
    fn take_handle(&mut self, id: &str) -> Option<Arc<ManagedTorrent>> {
        self.bump(id);
        if let Some(t) = self.tasks.remove(id) {
            t.abort();
        }
        self.handles.remove(id)
    }
    fn selection(&self, id: &str) -> Option<&[usize]> {
        self.selections.get(id).map(|v| v.as_slice())
    }
    fn set_selection(&mut self, id: &str, sel: Option<Vec<usize>>) {
        match sel {
            Some(v) => {
                self.selections.insert(id.to_string(), v);
            }
            None => {
                self.selections.remove(id);
            }
        }
    }
    /// Drop selections of torrents no longer in the queue, seeds or history.
    fn prune_selections(&mut self) {
        let live: HashSet<&String> =
            self.items.keys().chain(self.seeds.iter().map(|x| &x.id)).chain(self.history.iter().map(|x| &x.id)).collect();
        let dead: Vec<String> = self.selections.keys().filter(|k| !live.contains(k)).cloned().collect();
        for k in dead {
            self.selections.remove(&k);
        }
        let dead: Vec<String> = self.torrent_limits.keys().filter(|k| !live.contains(k)).cloned().collect();
        for k in dead {
            self.torrent_limits.remove(&k);
        }
    }
    fn sorted_items(&self) -> Vec<QueueItem> {
        let mut v: Vec<QueueItem> = self.items.values().cloned().collect();
        v.sort_by(|a, b| b.added_at.cmp(&a.added_at).then_with(|| a.id.cmp(&b.id)));
        v
    }
    fn seed_records(&self) -> Vec<persist::SeedRecord> {
        self.seeds
            .iter()
            .map(|s| persist::SeedRecord {
                id: s.id.clone(),
                status: if s.status == SeedStatus::Seeding {
                    persist::PersistedSeedStatus::Seeding
                } else {
                    persist::PersistedSeedStatus::Paused
                },
            })
            .collect()
    }
    fn zero_live_stats(&mut self) {
        for it in self.items.values_mut() {
            if it.status == DownloadStatus::Downloading {
                it.speed = 0;
                it.peers = 0;
                it.peers_found = 0;
                it.eta = None;
            }
            it.tracker_error = None;
        }
        for sd in &mut self.seeds {
            if sd.status == SeedStatus::Seeding {
                sd.upload_speed = 0;
                sd.peers = 0;
            }
            sd.tracker_error = None;
        }
    }
    fn record_history(&mut self, it: &QueueItem) {
        let rec = HistoryItem {
            id: it.id.clone(),
            name: it.name.clone(),
            source: it.source.clone(),
            magnet: it.magnet.clone(),
            dir: it.dir.clone(),
            size_bytes: it.total_bytes,
            files: it.files,
            completed_at: crate::util::format::now_unix_ms(),
            seed_time_ms: it.seed_time_ms,
            private: it.private.filter(|p| *p),
        };
        self.history.retain(|h| h.id != it.id);
        self.history.insert(0, rec);
        self.history.truncate(HISTORY_MAX);
    }
    fn seed_from_history(h: &HistoryItem, status: SeedStatus) -> SeedItem {
        SeedItem {
            id: h.id.clone(),
            name: h.name.clone(),
            source: h.source.clone(),
            magnet: h.magnet.clone(),
            dir: h.dir.clone(),
            size_bytes: h.size_bytes,
            status,
            upload_speed: 0,
            uploaded: 0,
            peers: 0,
            tracker_error: None,
        }
    }
    fn upsert_seed(&mut self, seed: SeedItem) {
        match self.seed_mut(&seed.id) {
            Some(s) => *s = seed,
            None => self.seeds.push(seed),
        }
    }
    fn drop_seed(&mut self, id: &str) -> bool {
        let before = self.seeds.len();
        self.seeds.retain(|s| s.id != id);
        self.stray_hits.remove(id);
        self.seed_started.remove(id);
        before != self.seeds.len()
    }
}

#[derive(Debug, Clone, Default)]
struct NetState {
    opts: NetworkOptions,
    bound: Option<net::BoundAddress>,
    online: bool,
}

#[derive(Default)]
struct BwState {
    cfg: bandwidth::Bandwidth,
    switch: bandwidth::AltSwitch,
    /// What the session (and the linked HTTP queue) run with.
    applied: Option<bandwidth::BandwidthStatus>,
    http: Option<Weak<crate::http::HttpManager>>,
}

struct CachedPreview {
    bytes: Vec<u8>,
    peers: Vec<SocketAddr>,
    at: Instant,
}

struct Inner {
    previews: Mutex<HashMap<String, CachedPreview>>,
    opts: QueueOptions,
    dirs: StateDirs,
    /// Mutable for `Queue::set_upnp` (applied on the next session build).
    tuning: Mutex<EngineTuning>,
    lib_persistence: bool,
    bw: Mutex<BwState>,
    /// Global share-ratio limit for seeds; None = none.
    seed_ratio: Mutex<Option<f64>>,
    tx: broadcast::Sender<QueueEvent>,
    st: Mutex<State>,
    session: Mutex<Option<Arc<Session>>>,
    net: Mutex<NetState>,
    rebuild: tokio::sync::Mutex<()>,
    cancel: CancellationToken,
    write_lock: Mutex<()>,
    /// State changed since the last write (see `persist`).
    dirty: std::sync::atomic::AtomicBool,
    /// The parsed .torrent of the last `file_progress` call: the details
    /// panel shows one torrent's files at a time and asks every second.
    file_info: Mutex<Option<(String, Arc<meta::TorrentInfo>)>>,
}

struct Spec {
    magnet: String,
    dir: PathBuf,
    private: bool,
    extra: Vec<String>,
    /// librqbit file ids; None = all.
    only_files: Option<Vec<usize>>,
    limits: bandwidth::SpeedLimits,
    /// Hash the data on disk (no fastresume).
    recheck: bool,
}

fn spec_for(s: &State, id: &str) -> Option<Spec> {
    if let Some(it) = s.items.get(id) {
        if it.status != DownloadStatus::Downloading {
            return None;
        }
        return Some(Spec {
            magnet: it.magnet.clone(),
            dir: PathBuf::from(&it.dir),
            private: it.private == Some(true),
            extra: s.extra_trackers(),
            only_files: s.selection(id).map(|v| v.to_vec()),
            limits: s.torrent_limits.get(id).copied().unwrap_or_default(),
            recheck: s.recheck.contains(id),
        });
    }
    let sd = s.seed(id).filter(|s| s.status == SeedStatus::Seeding)?;
    Some(Spec {
        magnet: sd.magnet.clone(),
        dir: PathBuf::from(&sd.dir),
        private: s.hist(id).and_then(|h| h.private) == Some(true),
        extra: s.extra_trackers(),
        only_files: s.selection(id).map(|v| v.to_vec()),
        limits: s.torrent_limits.get(id).copied().unwrap_or_default(),
        recheck: s.recheck.contains(id),
    })
}

fn hash_of(id: &str) -> Option<TorrentIdOrHash> {
    meta::id20(id).map(TorrentIdOrHash::Hash)
}

impl Inner {
    /// A torrent's parsed metadata: from its handle, else the cached .torrent.
    /// None while a magnet is still fetching it.
    fn file_info(&self, id: &str, h: Option<&ManagedTorrent>) -> Option<Arc<meta::TorrentInfo>> {
        if let Some((k, v)) = &*self.file_info.lock() {
            if k == id {
                return Some(v.clone());
            }
        }
        let info = h
            .and_then(|h| h.with_metadata(|m| meta::parse_torrent(&m.torrent_bytes)).ok().flatten())
            .or_else(|| std::fs::read(self.dirs.torrent_meta(id)).ok().and_then(|b| meta::parse_torrent(&b)))?;
        let info = Arc::new(info);
        *self.file_info.lock() = Some((id.to_string(), info.clone()));
        Some(info)
    }

    fn emit(&self, ev: QueueEvent) {
        let _ = self.tx.send(ev);
    }
    fn changed(&self) {
        self.emit(QueueEvent::Changed);
    }
    fn session(&self) -> Option<Arc<Session>> {
        self.session.lock().clone()
    }
    /// Remember the peers a live torrent is connected to. librqbit drops its
    /// peer table on pause and delete, and takes peers only when a torrent
    /// is added (`initial_peers`): a re-add (new speed caps, trackers, a
    /// restored session) then dials these at once instead of waiting for
    /// DHT and trackers to find them again.
    fn remember_peers(&self, id: &str, h: &ManagedTorrent) {
        let Some(live) = h.live() else { return };
        let addrs = peer_addrs(live.per_peer_stats_snapshot(Default::default()).peers.keys());
        if addrs.is_empty() {
            return;
        }
        let mut s = self.st.lock();
        if s.items.contains_key(id) {
            merge_peers(s.seen_peers.entry(id.to_string()).or_default(), addrs);
        }
    }

    /// Work out the speed limits in force (normal or alternative, schedule
    /// and manual switch) and, when they changed, hand them to librqbit's
    /// session limiter and the linked HTTP queue. Live: nothing restarts.
    fn apply_bandwidth(&self) {
        // (the guard must drop before apply_bandwidth_at locks again)
        let cfg = self.bw.lock().cfg;
        self.apply_bandwidth_at(bandwidth_scheduled(&cfg));
    }

    fn apply_bandwidth_at(&self, scheduled: bool) {
        let (st, http) = {
            let mut b = self.bw.lock();
            let alt = b.switch.active(scheduled);
            let st = bandwidth::BandwidthStatus { alt_active: alt, scheduled, limits: b.cfg.limits(alt) };
            if b.applied == Some(st) {
                return;
            }
            b.applied = Some(st);
            (st, b.http.clone())
        };
        if let Some(sess) = self.session() {
            sess.ratelimits.set_download_bps(bandwidth::nz(st.limits.down));
            sess.ratelimits.set_upload_bps(bandwidth::nz(st.limits.up));
        }
        if let Some(m) = http.and_then(|w| w.upgrade()) {
            // The alternative download limit also caps direct downloads.
            m.set_speed_cap(if st.alt_active { st.limits.down } else { None });
        }
        tracing::debug!(
            "speed limits now down {:?} up {:?}{}",
            st.limits.down,
            st.limits.up,
            if st.alt_active { " (alternative)" } else { "" }
        );
        self.changed();
    }

    fn cached_preview(&self, id: &str) -> Option<(Vec<u8>, Vec<SocketAddr>)> {
        let mut p = self.previews.lock();
        p.retain(|_, c| c.at.elapsed() < PREVIEW_TTL);
        p.get(id).map(|c| (c.bytes.clone(), c.peers.clone()))
    }

    fn put_preview(&self, id: &str, bytes: Vec<u8>, peers: Vec<SocketAddr>) {
        let mut p = self.previews.lock();
        p.retain(|_, c| c.at.elapsed() < PREVIEW_TTL);
        while p.len() >= PREVIEW_CAP && !p.contains_key(id) {
            let Some(old) = p.iter().min_by_key(|(_, c)| c.at).map(|(k, _)| k.clone()) else { break };
            p.remove(&old);
        }
        p.insert(id.to_string(), CachedPreview { bytes, peers, at: Instant::now() });
    }

    /// Fetch a magnet's .torrent: preview cache, torrents_dir, the live
    /// session, then a `list_only` add (peers from DHT / trackers / x.pe).
    /// Writes nothing to disk.
    async fn fetch_meta(&self, id: &str, magnet: &str) -> Result<(Vec<u8>, Vec<SocketAddr>), PreviewError> {
        if let Some(hit) = self.cached_preview(id) {
            return Ok(hit);
        }
        if let Some(b) = std::fs::read(self.dirs.torrent_meta(id))
            .ok()
            .filter(|b| meta::parse_torrent(b).is_some_and(|i| i.info_hash == id))
        {
            return Ok((b, vec![]));
        }
        let sess = self.session().ok_or(PreviewError::Offline)?;
        let key = hash_of(id).ok_or_else(|| PreviewError::Invalid("invalid info hash".into()))?;
        if let Some(h) = sess.get(key) {
            if let Ok(b) = h.with_metadata(|m| m.torrent_bytes.to_vec()) {
                return Ok((b, vec![]));
            }
        }
        let extra = self.st.lock().extra_trackers();
        let magnet = meta::append_trackers(magnet, &extra);
        let peers = meta::magnet_peers(&magnet);
        let resp = sess
            .add_torrent(
                AddTorrent::from_url(magnet),
                Some(AddTorrentOptions {
                    list_only: true,
                    initial_peers: (!peers.is_empty()).then_some(peers),
                    ..Default::default()
                }),
            )
            .await
            .map_err(|e| PreviewError::Failed(format!("{e:#}")))?;
        let AddTorrentResponse::ListOnly(r) = resp else {
            return Err(PreviewError::Failed("unexpected add response".into()));
        };
        Ok((r.torrent_bytes.to_vec(), r.seen_peers))
    }

    /// librqbit's fastresume bitfield for a torrent (JSON persistence).
    fn bitv_file(&self, id: &str) -> Option<PathBuf> {
        if !self.lib_persistence {
            return None;
        }
        meta::id20(id).map(|h| self.dirs.session_dir.join(format!("{h:?}.bitv")))
    }

    fn existing_status(&self, id: &str) -> Option<String> {
        let s = self.st.lock();
        if let Some(it) = s.items.get(id) {
            return Some(
                match it.status {
                    DownloadStatus::Downloading => "downloading",
                    DownloadStatus::Queued => "queued",
                    DownloadStatus::Paused => "paused",
                    DownloadStatus::Completed => "completed",
                    DownloadStatus::Failed => "failed",
                }
                .into(),
            );
        }
        if let Some(sd) = s.seed(id) {
            return Some(
                match sd.status {
                    SeedStatus::Seeding => "seeding",
                    SeedStatus::Paused => "seed-paused",
                    SeedStatus::Missing => "seed-missing",
                }
                .into(),
            );
        }
        s.hist(id).map(|_| "completed".into())
    }

    async fn preview_inner(&self, src: PreviewSource) -> Result<TorrentPreview, PreviewError> {
        let (bytes, magnet, peers, name_hint) = match src {
            PreviewSource::Bytes(b) => (b, None, vec![], None),
            PreviewSource::Link(url) => {
                let t = crate::sources::torrent_file::read_torrent_link(&url)
                    .await
                    .map_err(|e| PreviewError::Failed(crate::sources::net::error_message(&e)))?;
                if t.bytes.is_empty() {
                    // The link redirected to a magnet.
                    let id = t.parsed.info_hash.clone();
                    let (b, peers) = self.fetch_meta(&id, &t.parsed.magnet).await?;
                    (b, Some(t.parsed.magnet), peers, t.parsed.name)
                } else {
                    (t.bytes, None, vec![], None)
                }
            }
            PreviewSource::Text(text) => {
                let p = crate::sources::magnet::parse_input(&text)
                    .ok_or_else(|| PreviewError::Invalid("not a magnet link or info hash".into()))?;
                let (b, peers) = self.fetch_meta(&p.info_hash, &p.magnet).await?;
                let info = meta::parse_torrent(&b);
                if info.is_none_or(|i| i.info_hash != p.info_hash) {
                    return Err(PreviewError::Failed("the metadata peers sent does not match the magnet".into()));
                }
                (b, Some(p.magnet), peers, p.name.filter(|n| *n != p.info_hash))
            }
        };
        let info = meta::parse_torrent(&bytes).ok_or_else(|| PreviewError::Invalid("not a valid .torrent file".into()))?;
        let id = info.info_hash.clone();
        let name = info.name.clone().or(name_hint).unwrap_or_else(|| id.clone());
        let magnet = magnet.unwrap_or_else(|| meta::build_magnet(&id, Some(&name), &info.trackers));
        self.put_preview(&id, bytes.clone(), peers);
        Ok(TorrentPreview {
            existing: self.existing_status(&id),
            info_hash: id.clone(),
            folder: if info.multi_file { meta::folder_name(info.name.as_deref(), &id) } else { String::new() },
            files: info
                .entries
                .iter()
                .map(|e| PreviewFile { index: e.index, path: e.path.clone(), size: e.size })
                .collect(),
            name,
            magnet,
            total_bytes: info.total_bytes,
            private: info.private,
            multi_file: info.multi_file,
            torrent_bytes: bytes,
        })
    }

    /// Save soon: the next poll (within ~1 s) writes the state files once,
    /// however many changes came in between. Adds and removals use
    /// `persist_now`.
    fn persist(&self) {
        self.dirty.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Flush a pending `persist` off the runtime.
    fn flush_soon(self: &Arc<Self>) {
        if self.dirty.load(std::sync::atomic::Ordering::SeqCst) {
            let me = self.clone();
            tokio::task::spawn_blocking(move || {
                if me.dirty.load(std::sync::atomic::Ordering::SeqCst) {
                    me.persist_now();
                }
            });
        }
    }

    /// Write queue / history / seeds / selections now.
    fn persist_now(&self) {
        // The snapshot is taken under the write lock so a later snapshot is
        // never overwritten by an earlier one.
        let _w = self.write_lock.lock();
        self.dirty.store(false, std::sync::atomic::Ordering::SeqCst);
        let (items, history, seeds, sel, lim) = {
            let mut s = self.st.lock();
            s.prune_selections();
            (s.sorted_items(), s.history.clone(), s.seed_records(), s.selections.clone(), s.torrent_limits.clone())
        };
        let sel_map: std::collections::BTreeMap<&String, &Vec<usize>> = sel.iter().map(|(k, v)| (k, v)).collect();
        if let Err(e) = persist::save_selections(&self.dirs.selections_file(), &sel_map) {
            tracing::warn!("saving file selections: {e:#}");
        }
        let lim_map: std::collections::BTreeMap<&String, &bandwidth::SpeedLimits> = lim.iter().map(|(k, v)| (k, v)).collect();
        if let Err(e) = persist::save_torrent_limits(&self.dirs.torrent_limits_file(), &lim_map) {
            tracing::warn!("saving torrent speed limits: {e:#}");
        }
        if let Err(e) = persist::save_queue(&self.dirs.queue_file, &items) {
            tracing::warn!("saving queue: {e:#}");
        }
        let _ = persist::save_history(&self.dirs.history_file, &history);
        let _ = persist::save_seeds(&self.dirs.seeds_file, &seeds);
    }

    fn spawn_attach(self: &Arc<Self>, s: &mut State, id: &str) {
        if s.items.contains_key(id) {
            s.last_active.insert(id.to_string(), Instant::now());
        }
        let gen = s.bump(id);
        if let Some(t) = s.tasks.remove(id) {
            t.abort();
        }
        let me = self.clone();
        let idc = id.to_string();
        let t = tokio::spawn(async move { me.attach(idc, gen).await });
        s.tasks.insert(id.to_string(), t);
    }

    /// Pause (or with `forget`, drop from the session; files stay) a torrent.
    async fn release(&self, id: &str, handle: Option<Arc<ManagedTorrent>>, forget: bool) {
        let Some(sess) = self.session() else { return };
        let Some(key) = hash_of(id) else { return };
        let Some(h) = handle.or_else(|| sess.get(key)) else { return };
        if !forget {
            self.remember_peers(id, &h);
            if h.is_paused() || sess.pause(&h).await.is_ok() {
                return;
            }
        }
        if let Some(key) = hash_of(id) {
            self.st.lock().applied_limits.remove(id);
            let _ = sess.delete(key, false).await;
        }
    }

    fn spawn_release(self: &Arc<Self>, id: String, handle: Option<Arc<ManagedTorrent>>, forget: bool) {
        let me = self.clone();
        tokio::spawn(async move { me.release(&id, handle, forget).await });
    }

    async fn attach(self: Arc<Self>, id: String, gen: u64) {
        let res = self.attach_inner(&id, gen).await;
        {
            let mut s = self.st.lock();
            if s.gen(&id) == gen {
                s.tasks.remove(&id);
            }
        }
        if let Err(e) = res {
            self.attach_failed(&id, gen, format!("{e:#}"));
        }
    }

    async fn attach_inner(self: &Arc<Self>, id: &str, gen: u64) -> anyhow::Result<()> {
        let Some(sess) = self.session() else { return Ok(()) };
        let Some(spec) = spec_for(&self.st.lock(), id) else { return Ok(()) };
        let key = || hash_of(id).context("invalid info hash");

        // Already in the session (restored by librqbit persistence, or paused).
        if let Some(h) = sess.get(key()?) {
            let info = h.with_metadata(|m| meta::parse_torrent(&m.torrent_bytes)).ok().flatten();
            let want = info.as_ref().map(|i| meta::output_folder(&spec.dir, i.name.as_deref(), i.multi_file, id));
            // A torrent restored from librqbit's saved session keeps the
            // trackers it had back then. If the torrent file, magnet or config
            // now list more, re-add it (files are kept) so it announces there.
            let have: Vec<String> = h.shared().trackers.iter().map(|u| u.to_string()).collect();
            let wanted_trackers: Vec<String> = info
                .as_ref()
                .map(|i| i.trackers.clone())
                .unwrap_or_default()
                .into_iter()
                .chain(meta::magnet_trackers(&spec.magnet))
                .chain(spec.extra.iter().cloned())
                .collect();
            let missing_tracker = !spec.private && meta::lacks_tracker(&have, &wanted_trackers);
            let same_folder = want.as_deref().is_none_or(|w| w == h.output_folder());
            // librqbit fixes a torrent's own speed caps when it is added.
            let have_limits = self.st.lock().applied_limits.get(id).copied().unwrap_or_default();
            let keep = !missing_tracker && same_folder && have_limits == spec.limits && !spec.recheck;
            // Same folder: switch the file selection in place when it changed
            // (fails while librqbit is still initializing: re-add instead).
            let keep = keep
                && match &info {
                    Some(i) => self.sync_only_files(&sess, &h, i, spec.only_files.as_deref()).await?,
                    None => true,
                };
            if keep {
                if !self.dirs.torrent_meta(id).exists() {
                    let _ = h.with_metadata(|m| persist::save_torrent_meta(&self.dirs, id, &m.torrent_bytes));
                }
                if let Some(i) = &info {
                    self.learned(id, i);
                }
                let errored = matches!(h.stats().state, TorrentStatsState::Error);
                if h.is_paused() || errored {
                    sess.unpause(&h).await?;
                }
                self.attached(id, gen, h, info);
                return Ok(());
            }
            // Re-added to another folder: start over there. In the same
            // folder the data is unchanged: keep librqbit's fastresume
            // bitfield across the delete so the re-add skips a full re-hash.
            // A recheck drops it: without fastresume librqbit hashes every piece.
            let bitv = (same_folder && !spec.recheck).then(|| self.bitv_file(id)).flatten();
            let saved = bitv.as_ref().and_then(|f| std::fs::read(f).ok());
            self.remember_peers(id, &h);
            self.st.lock().applied_limits.remove(id);
            let _ = sess.delete(key()?, false).await;
            if let (Some(f), Some(b)) = (bitv, saved) {
                if let Err(e) = std::fs::write(&f, b) {
                    tracing::debug!("keeping fastresume for {id}: {e}");
                }
            }
        }

        let stored = std::fs::read(self.dirs.torrent_meta(id))
            .ok()
            .filter(|b| meta::parse_torrent(b).is_some_and(|i| i.info_hash == id));
        let mut seen: Vec<SocketAddr> = self.st.lock().seen_peers.remove(id).unwrap_or_default();
        let bytes = match stored {
            Some(b) => b,
            None => {
                let mut magnet =
                    if spec.magnet.is_empty() { meta::build_magnet(id, None, &[]) } else { spec.magnet.clone() };
                if !spec.private {
                    magnet = meta::append_trackers(&magnet, &spec.extra);
                }
                let peers = meta::magnet_peers(&magnet);
                let resp = sess
                    .add_torrent(
                        AddTorrent::from_url(magnet),
                        Some(AddTorrentOptions {
                            list_only: true,
                            initial_peers: (!peers.is_empty()).then_some(peers),
                            ..Default::default()
                        }),
                    )
                    .await?;
                let AddTorrentResponse::ListOnly(r) = resp else { anyhow::bail!("unexpected add response") };
                seen.extend(r.seen_peers);
                let b = r.torrent_bytes.to_vec();
                persist::save_torrent_meta(&self.dirs, id, &b);
                b
            }
        };
        let info = meta::parse_torrent(&bytes).context("invalid torrent metadata")?;
        let only_files = meta::normalize_selection(&info, spec.only_files.as_deref())
            .map_err(|e| anyhow::anyhow!("selected files are not in this torrent ({e})"))?;
        self.learned(id, &info);
        let private = spec.private || info.private;
        // BEP 27: a private torrent is announced to its own trackers only.
        let mut trackers: Vec<String> = Vec::new();
        if !private {
            for t in meta::magnet_trackers(&spec.magnet).into_iter().chain(spec.extra.iter().cloned()) {
                if !trackers.contains(&t) && !info.trackers.contains(&t) {
                    trackers.push(t);
                }
            }
        }
        let folder = meta::output_folder(&spec.dir, info.name.as_deref(), info.multi_file, id);
        let mut peers = meta::magnet_peers(&spec.magnet);
        peers.extend(seen);
        if spec.recheck {
            if let Some(f) = self.bitv_file(id) {
                let _ = std::fs::remove_file(f);
            }
        }
        let opts = || AddTorrentOptions {
            overwrite: true,
            output_folder: Some(folder.to_string_lossy().into_owned()),
            trackers: (!trackers.is_empty()).then(|| trackers.clone()),
            initial_peers: (!peers.is_empty()).then(|| peers.clone()),
            only_files: only_files.clone(),
            ratelimits: spec.limits.to_librqbit(),
            ..Default::default()
        };
        // librqbit returns a torrent it already holds as-is, ignoring the
        // folder and file selection asked for (e.g. an earlier add of the same
        // hash still settling). Drop that copy and add once more with ours.
        let h = match sess.add_torrent(AddTorrent::from_bytes(bytes.clone()), Some(opts())).await? {
            AddTorrentResponse::Added(_, h) => h,
            AddTorrentResponse::AlreadyManaged(tid, old) => {
                tracing::debug!("{id} was already in the session: re-adding with the requested files");
                self.remember_peers(id, &old);
                let _ = sess.delete(tid.into(), false).await;
                sess.add_torrent(AddTorrent::from_bytes(bytes), Some(opts()))
                    .await?
                    .into_handle()
                    .context("torrent was not added")?
            }
            AddTorrentResponse::ListOnly(_) => anyhow::bail!("torrent was not added"),
        };
        {
            let mut s = self.st.lock();
            s.applied_limits.insert(id.to_string(), spec.limits);
            s.recheck.remove(id);
        }
        if h.is_paused() {
            sess.unpause(&h).await?;
        }
        self.attached(id, gen, h, Some(info));
        Ok(())
    }

    /// Make a torrent already in the session download exactly the selected
    /// files. Ok(false) = could not change it in place (delete + re-add).
    async fn sync_only_files(
        &self,
        sess: &Arc<Session>,
        h: &Arc<ManagedTorrent>,
        info: &meta::TorrentInfo,
        sel: Option<&[usize]>,
    ) -> anyhow::Result<bool> {
        let want = meta::normalize_selection(info, sel)
            .map_err(|e| anyhow::anyhow!("selected files are not in this torrent ({e})"))?;
        // librqbit's list may hold padding ids or every file: compare on the
        // real files only.
        let have = h.only_files().map(|v| {
            let mut v: Vec<usize> = v.into_iter().filter(|i| info.entries.iter().any(|e| e.index == *i)).collect();
            v.sort_unstable();
            v.dedup();
            v
        });
        let have = have.filter(|v| v.len() != info.entries.len());
        if have == want {
            return Ok(true);
        }
        let set: HashSet<usize> = match &want {
            Some(v) => v.iter().copied().collect(),
            None => info.entries.iter().map(|e| e.index).collect(),
        };
        match sess.update_only_files(h, &set).await {
            Ok(()) => Ok(true),
            Err(e) => {
                tracing::debug!("update_only_files failed, re-adding: {e:#}");
                Ok(false)
            }
        }
    }

    /// Metadata arrived: name / size / files / private flag.
    fn learned(&self, id: &str, info: &meta::TorrentInfo) {
        let mut dirty = false;
        {
            let mut s = self.st.lock();
            let sel = match meta::normalize_selection(info, s.selection(id)) {
                Ok(v) => v,
                Err(_) => s.selection(id).map(|v| v.to_vec()),
            };
            if sel.as_deref() != s.selection(id) {
                s.set_selection(id, sel.clone());
                dirty = true;
            }
            let sel = sel.as_deref();
            let (sel_bytes, sel_count) = (meta::selected_bytes(info, sel), meta::selected_count(info, sel));
            s.files.insert(id.to_string(), meta::selected_paths(info, sel));
            if let Some(it) = s.items.get_mut(id) {
                if let Some(n) = &info.name {
                    if it.name != *n {
                        it.name = n.clone();
                        dirty = true;
                    }
                }
                if sel_bytes > 0 && it.total_bytes != sel_bytes {
                    it.total_bytes = sel_bytes;
                    dirty = true;
                }
                let files = Some(sel_count as u32);
                if it.files != files {
                    it.files = files;
                    dirty = true;
                }
                if info.private && it.private != Some(true) {
                    it.private = Some(true);
                    dirty = true;
                }
            }
            if info.private {
                if let Some(h) = s.history.iter_mut().find(|h| h.id == id) {
                    if h.private != Some(true) {
                        h.private = Some(true);
                        dirty = true;
                    }
                }
            }
        }
        if dirty {
            self.persist();
            self.changed();
        }
    }

    fn attached(self: &Arc<Self>, id: &str, gen: u64, h: Arc<ManagedTorrent>, info: Option<meta::TorrentInfo>) {
        let (wanted, current, tracked) = {
            let mut s = self.st.lock();
            let wanted = s.wanted(id);
            let current = s.gen(id) == gen;
            if wanted && current {
                s.handles.insert(id.to_string(), h);
                if let Some(i) = info {
                    let paths = meta::selected_paths(&i, s.selection(id));
                    s.files.insert(id.to_string(), paths);
                }
                return;
            }
            (wanted, current, s.tracked(id))
        };
        if !wanted {
            self.spawn_release(id.to_string(), Some(h), !tracked);
        }
        let _ = current;
    }

    fn attach_failed(self: &Arc<Self>, id: &str, gen: u64, err: String) {
        let mut events = Vec::new();
        {
            let mut s = self.st.lock();
            if s.gen(id) != gen {
                return;
            }
            if let Some(it) = s.items.get_mut(id) {
                if it.status != DownloadStatus::Downloading {
                    return;
                }
                it.status = DownloadStatus::Failed;
                it.error = Some(err.clone());
                it.speed = 0;
                it.peers = 0;
                it.peers_found = 0;
                it.eta = None;
                events.push(QueueEvent::Failed { id: id.to_string(), name: it.name.clone(), error: err });
                self.promote(&mut s);
            } else if let Some(sd) = s.seed_mut(id) {
                if sd.status != SeedStatus::Seeding {
                    return;
                }
                sd.status = SeedStatus::Missing;
                sd.upload_speed = 0;
                sd.peers = 0;
                s.seed_started.remove(id);
            } else {
                return;
            }
        }
        for e in events {
            self.emit(e);
        }
        self.persist();
        self.changed();
    }

    /// Start queued items (oldest first) while slots are free.
    fn promote(self: &Arc<Self>, s: &mut State) -> bool {
        let max = self.opts.max_downloads;
        let mut started = false;
        while max == 0 || s.active_count() < max {
            let next = s
                .items
                .values()
                .filter(|i| i.status == DownloadStatus::Queued)
                .min_by(|a, b| a.added_at.cmp(&b.added_at).then_with(|| a.id.cmp(&b.id)))
                .map(|i| i.id.clone());
            let Some(id) = next else { break };
            if let Some(it) = s.items.get_mut(&id) {
                it.status = DownloadStatus::Downloading;
                it.speed = 0;
            }
            self.spawn_attach(s, &id);
            started = true;
        }
        started
    }

    /// Download finished: history + keep seeding (+ playlist).
    fn complete(&self, s: &mut State, id: &str) -> Option<(QueueEvent, Option<(PathBuf, Vec<String>)>)> {
        let mut it = s.items.remove(id)?;
        s.last_active.remove(id);
        if it.total_bytes > 0 {
            it.downloaded_bytes = it.total_bytes;
        }
        it.progress = 1.0;
        s.record_history(&it);
        s.upsert_seed(SeedItem {
            id: it.id.clone(),
            name: it.name.clone(),
            source: it.source.clone(),
            magnet: it.magnet.clone(),
            dir: it.dir.clone(),
            size_bytes: it.total_bytes,
            status: SeedStatus::Seeding,
            upload_speed: 0,
            uploaded: 0,
            peers: 0,
            tracker_error: None,
        });
        s.stray_hits.insert(id.to_string(), 0);
        s.seed_started.insert(id.to_string(), Some(Instant::now()));
        let playlist = (self.opts.playlist && !s.no_playlist.contains(id))
            .then(|| s.files.get(id).cloned().map(|f| (PathBuf::from(&it.dir), f)))
            .flatten();
        Some((QueueEvent::Completed { id: it.id.clone(), name: it.name.clone() }, playlist))
    }

    async fn tick(self: &Arc<Self>, n: u64) {
        let snap: Vec<(String, Arc<ManagedTorrent>)> =
            self.st.lock().handles.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let stats: Vec<(String, TorrentStats)> = snap.into_iter().map(|(id, h)| (id, h.stats())).collect();
        // Offline (bound interface down) or between session rebuilds nothing
        // can move: the stall clock must not run then (see `hold_slots`).
        let has_session = self.session().is_some();
        let now = Instant::now();
        let mut any = false;
        let mut dirty = false;
        let mut events = Vec::new();
        let mut playlists = Vec::new();
        let mut releases = Vec::new();
        let mut prunes = Vec::new();
        {
            let mut guard = self.st.lock();
            let s = &mut *guard;
            let mut completed = Vec::new();
            let mut failed = Vec::new();
            for (id, st) in &stats {
                let (down, up, peers, found) = st
                    .live
                    .as_ref()
                    .map(|l| {
                        let p = &l.snapshot.peer_stats;
                        (l.download_speed.as_bytes(), l.upload_speed.as_bytes(), p.live, p.seen)
                    })
                    .unwrap_or((0, 0, 0, 0));
                let errored = matches!(st.state, TorrentStatsState::Error);
                if let Some(it) = s.items.get_mut(id) {
                    if it.status != DownloadStatus::Downloading {
                        continue;
                    }
                    any = true;
                    if errored {
                        failed.push((id.clone(), st.error.clone().unwrap_or_else(|| "torrent error".into())));
                        continue;
                    }
                    let total = st.total_bytes;
                    if total > 0 {
                        it.total_bytes = total;
                        it.progress = (st.progress_bytes as f64 / total as f64).clamp(0.0, 1.0);
                        it.downloaded_bytes = st.progress_bytes;
                    }
                    it.speed = down;
                    it.peers = peers;
                    it.peers_found = found.max(peers);
                    // Hashing existing data, or waiting for one of librqbit's
                    // init permits, is not stalling: it keeps the slot.
                    if down >= SLOW_RATE || matches!(st.state, TorrentStatsState::Initializing { .. }) {
                        s.last_active.insert(id.clone(), now);
                    }
                    it.eta = (down > 0 && total > st.progress_bytes).then(|| (total - st.progress_bytes) / down);
                    if st.finished && total > 0 && matches!(st.state, TorrentStatsState::Live | TorrentStatsState::Paused)
                    {
                        completed.push(id.clone());
                    }
                    continue;
                }
                let started = s.seed_started.get(id).copied();
                let Some(sd) = s.seeds.iter_mut().find(|x| x.id == *id) else { continue };
                if sd.status != SeedStatus::Seeding {
                    continue;
                }
                any = true;
                if errored {
                    sd.status = SeedStatus::Missing;
                    sd.upload_speed = 0;
                    sd.peers = 0;
                    s.seed_started.remove(id);
                    s.handles.remove(id);
                    dirty = true;
                    continue;
                }
                if !matches!(st.state, TorrentStatsState::Live) {
                    continue;
                }
                // Its on-disk check just ended: the grace clock starts now.
                let started = match started {
                    Some(None) => {
                        s.seed_started.insert(id.clone(), Some(now));
                        // librqbit recreated the unpicked files while checking
                        if let Some(sel) = s.selections.get(id.as_str()) {
                            prunes.push((PathBuf::from(&sd.dir), self.dirs.torrent_meta(id), sel.clone()));
                        }
                        Some(now)
                    }
                    Some(Some(t)) => Some(t),
                    None => None,
                };
                let age = started.map(|t| now.duration_since(t)).unwrap_or(Duration::MAX);
                let stray = st.total_bytes > 0 && st.progress_bytes < st.total_bytes && down > 0;
                if age > SEED_GRACE && stray {
                    let hits = s.stray_hits.entry(id.clone()).or_insert(0);
                    *hits += 1;
                    if *hits >= STRAY_TICKS {
                        sd.status = SeedStatus::Missing;
                        sd.upload_speed = 0;
                        sd.peers = 0;
                        s.stray_hits.remove(id);
                        s.seed_started.remove(id);
                        releases.push((id.clone(), s.handles.remove(id)));
                        s.bump(id);
                        dirty = true;
                    }
                    continue;
                }
                s.stray_hits.insert(id.clone(), 0);
                if st.finished && started.is_some() && age > SEED_GRACE {
                    s.seed_started.remove(id);
                }
                sd.upload_speed = up;
                sd.uploaded = st.uploaded_bytes;
                sd.peers = peers;
            }
            for (id, err) in failed {
                if let Some(it) = s.items.get_mut(&id) {
                    it.status = DownloadStatus::Failed;
                    it.error = Some(err.clone());
                    it.speed = 0;
                    it.peers = 0;
                    it.peers_found = 0;
                    it.eta = None;
                    events.push(QueueEvent::Failed { id: id.clone(), name: it.name.clone(), error: err });
                }
                s.handles.remove(&id);
                dirty = true;
            }
            for id in completed {
                if let (Some(it), Some(sel)) = (s.items.get(&id), s.selections.get(&id)) {
                    prunes.push((PathBuf::from(&it.dir), self.dirs.torrent_meta(&id), sel.clone()));
                }
                if let Some((ev, pl)) = self.complete(s, &id) {
                    events.push(ev);
                    if let Some(p) = pl {
                        playlists.push(p);
                    }
                    dirty = true;
                }
            }
            if !has_session {
                s.hold_slots(now);
            }
            // Also when nothing changed: a slot holder may have gone slow.
            if self.promote(s) {
                dirty = true;
            }
        }
        for (id, h) in releases {
            self.spawn_release(id, h, false);
        }
        for (dir, meta_file, sel) in prunes {
            tokio::task::spawn_blocking(move || {
                let Some(info) = std::fs::read(&meta_file).ok().and_then(|b| meta::parse_torrent(&b)) else { return };
                let n = meta::prune_unselected(&dir, &info, Some(&sel));
                if n > 0 {
                    tracing::debug!("deleted {n} empty unpicked file(s) of {}", info.info_hash);
                }
            });
        }
        for (dir, files) in playlists {
            tokio::task::spawn_blocking(move || playlist::write_playlists(&dir, &files));
        }
        for e in events {
            self.emit(e);
        }
        if dirty {
            self.persist();
        }
        if any || dirty {
            self.changed();
        }

        self.flush_soon();
        // The schedule is checked every tick: a switch lands within a second.
        self.apply_bandwidth();
        if n % REAP_EVERY_TICKS == 0 {
            self.reap().await;
        }
        if n % GUARD_EVERY_TICKS == 0 {
            self.guard().await;
        }
    }

    async fn reap(self: &Arc<Self>) {
        let ratio = *self.seed_ratio.lock();
        let due = {
            let s = self.st.lock();
            reaper::due_seeds_with(&s.seeds, &s.history, self.opts.seed_time_ms, ratio, crate::util::format::now_unix_ms())
        };
        for d in due {
            self.stop_seeding(&d.id).await;
            let why = match d.reason {
                reaper::DueReason::SeedTime => "seed time reached",
                reaper::DueReason::Ratio => "share ratio reached",
            };
            if self.opts.delete_files_on_reap {
                let (dir, name) = (PathBuf::from(&d.dir), d.name.clone());
                let _ = tokio::task::spawn_blocking(move || persist::delete_seed_data(&dir, &name)).await;
                tracing::info!("{why}, stopped seeding + deleted files: {}", d.name);
            } else {
                tracing::info!("{why}, stopped seeding (files kept): {}", d.name);
            }
        }
    }

    /// Watch a bound interface; rebuild the session when its address changes.
    async fn guard(self: &Arc<Self>) {
        let (spec, prev) = {
            let n = self.net.lock();
            (n.opts.interface.clone(), n.bound.clone())
        };
        let Some(spec) = spec else { return };
        let table = net::interface_table();
        let now = net::resolve_interface(&spec, &table);
        if now == prev {
            return;
        }
        {
            let mut n = self.net.lock();
            n.online = now.is_some();
            n.bound = now;
        }
        if let Err(e) = self.restart_session().await {
            tracing::warn!("network: rebuilding the session failed: {e}");
        }
    }

    async fn stop_seeding(self: &Arc<Self>, id: &str) {
        let h = {
            let mut s = self.st.lock();
            if s.seed(id).is_none() {
                return;
            }
            let h = s.take_handle(id);
            s.stray_hits.remove(id);
            s.seed_started.remove(id);
            if let Some(sd) = s.seed_mut(id) {
                if sd.status == SeedStatus::Seeding {
                    sd.status = SeedStatus::Paused;
                    sd.upload_speed = 0;
                    sd.peers = 0;
                }
            }
            h
        };
        self.release(id, h, false).await;
        self.persist();
        self.changed();
    }

    fn start_seeding_locked(self: &Arc<Self>, s: &mut State, id: &str) {
        let Some(h) = s.hist(id).cloned() else { return };
        if s.seed(id).is_some_and(|x| x.status == SeedStatus::Seeding) || s.items.contains_key(id) {
            return;
        }
        if h.magnet.is_empty() && !self.dirs.torrent_meta(id).exists() {
            s.upsert_seed(State::seed_from_history(&h, SeedStatus::Missing));
            return;
        }
        s.upsert_seed(State::seed_from_history(&h, SeedStatus::Seeding));
        s.stray_hits.insert(id.to_string(), 0);
        s.seed_started.insert(id.to_string(), None);
        self.spawn_attach(s, id);
    }

    /// The session on the configured peer port, or else on this install's
    /// saved port (picked at random on first use) so restarts keep incoming
    /// peers and port forwards. A saved port that cannot be bound is replaced.
    async fn build_session(&self) -> anyhow::Result<Arc<Session>> {
        let n = self.net.lock().clone();
        if n.opts.peer_port.is_some() {
            return self.build_session_on(&n, n.opts.peer_port).await;
        }
        let file = self.dirs.listen_port_file();
        let port = persist::load_listen_port(&file).unwrap_or_else(|| {
            let p = persist::random_listen_port();
            persist::save_listen_port(&file, p);
            p
        });
        match self.build_session_on(&n, Some(port)).await {
            Ok(s) => Ok(s),
            Err(e) => {
                let next = persist::random_listen_port();
                tracing::info!("peer port {port} unavailable ({e:#}); moving to {next}");
                let s = self.build_session_on(&n, Some(next)).await?;
                persist::save_listen_port(&file, next);
                Ok(s)
            }
        }
    }

    async fn build_session_on(&self, n: &NetState, peer_port: Option<u16>) -> anyhow::Result<Arc<Session>> {
        let t = self.tuning.lock().clone();
        let t = &t;
        let bound_ip = n.bound.as_ref().map(|b| IpAddr::V4(b.address));
        let mut so = SessionOptions::default();
        let dht_port = n.opts.dht_port.filter(|p| !(t.utp && Some(*p) == peer_port));
        so.dht = t.dht.then(|| DhtSessionConfig {
            bootstrap_addrs: Some(DHT_BOOTSTRAP.iter().map(|s| s.to_string()).collect()),
            port: dht_port,
            persistence: Some(DhtPersistenceConfig {
                dump_interval: None,
                config_filename: Some(self.dirs.session_dir.join("dht.json")),
            }),
        });
        if self.lib_persistence {
            so.persistence = Some(SessionPersistenceConfig::Json { folder: Some(self.dirs.session_dir.clone()) });
            so.fastresume = true;
        }
        so.bind_device_name = n.bound.as_ref().map(|b| b.iface.clone());
        so.ipv4_only = bound_ip.is_some();
        so.listen = Some(ListenerOptions {
            mode: if t.utp { ListenerMode::TcpAndUtp } else { ListenerMode::TcpOnly },
            listen_addr: SocketAddr::new(bound_ip.unwrap_or(IpAddr::V6(Ipv6Addr::UNSPECIFIED)), peer_port.unwrap_or(0)),
            enable_upnp_port_forwarding: t.upnp && bound_ip.is_none(),
            ipv4_only: bound_ip.is_some(),
            ..Default::default()
        });
        so.peer_limit = Some(t.peer_limit);
        so.connect = Some(ConnectionOptions {
            peer_opts: Some(PeerConnectionOptions {
                // librqbit waits 10 s; swarms are full of dead addresses.
                connect_timeout: Some(PEER_CONNECT_TIMEOUT),
                // librqbit keeps 128 requests in flight (capped by the peer's
                // reqq): too few for fast seeds far away (window / RTT).
                max_request_window: Some(PEER_REQUEST_WINDOW),
                ..Default::default()
            }),
            ..Default::default()
        });
        // librqbit's pool for disk writes, hashing and rechecks (default 8,
        // shared by every torrent).
        so.runtime_worker_threads = Some(blocking_permits());
        so.concurrent_init_limit = Some(3);
        so.disable_local_service_discovery = !t.lsd;
        so.ratelimits = self.bw.lock().applied.map(|a| a.limits).unwrap_or_default().to_librqbit();
        so.cancellation_token = Some(self.cancel.child_token());
        std::fs::create_dir_all(&self.dirs.session_dir).ok();
        Session::new_with_opts(self.dirs.session_dir.clone(), so).await
    }

    /// Tear the session down and bring it back with the current network
    /// options, re-attaching everything that should be running.
    async fn restart_session(self: &Arc<Self>) -> Result<(), String> {
        let _g = self.rebuild.lock().await;
        let old = self.session.lock().take();
        self.st.lock().drop_session();
        if let Some(o) = old {
            o.stop().await;
        }
        let online = self.net.lock().online;
        if !online {
            self.changed();
            return Ok(());
        }
        let mut last = String::new();
        let mut built = None;
        for _ in 0..5 {
            match self.build_session().await {
                Ok(sess) => {
                    built = Some(sess);
                    break;
                }
                Err(e) => {
                    last = format!("{e:#}");
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            }
        }
        let Some(sess) = built else { return Err(last) };
        *self.session.lock() = Some(sess);
        self.attach_all_wanted();
        self.prune_session().await;
        self.changed();
        Ok(())
    }

    fn attach_all_wanted(self: &Arc<Self>) {
        let mut s = self.st.lock();
        let ids: Vec<String> = s
            .items
            .values()
            .filter(|i| i.status == DownloadStatus::Downloading)
            .map(|i| i.id.clone())
            .chain(s.seeds.iter().filter(|x| x.status == SeedStatus::Seeding).map(|x| x.id.clone()))
            .collect();
        for id in ids {
            self.spawn_attach(&mut s, &id);
        }
    }

    /// Pause / forget torrents librqbit restored that we don't want running.
    async fn prune_session(&self) {
        let Some(sess) = self.session() else { return };
        let ids: Vec<String> = sess.with_torrents(|it| it.map(|(_, h)| h.info_hash().as_string()).collect());
        for id in ids {
            let (wanted, tracked) = {
                let s = self.st.lock();
                (s.wanted(&id), s.tracked(&id))
            };
            if !wanted {
                self.release(&id, None, !tracked).await;
            }
        }
    }

    fn restore(self: &Arc<Self>, safe: bool) {
        let history = persist::load_history(&self.dirs.history_file);
        let selections = persist::load_selections(&self.dirs.selections_file());
        let torrent_limits = persist::load_torrent_limits(&self.dirs.torrent_limits_file());
        let items = reconcile::reconcile_queue(persist::load_queue(&self.dirs.queue_file));
        let seeds = persist::load_seeds(&self.dirs.seeds_file);
        {
            let mut s = self.st.lock();
            s.history = history;
            s.selections = selections;
            s.torrent_limits = torrent_limits;
            if safe {
                for mut it in items {
                    if matches!(it.status, DownloadStatus::Downloading | DownloadStatus::Queued) {
                        it.status = DownloadStatus::Paused;
                    }
                    s.items.insert(it.id.clone(), it);
                }
            } else {
                let max = self.opts.max_downloads;
                let mut active = 0;
                for mut it in items {
                    let id = it.id.clone();
                    let start = it.status == DownloadStatus::Downloading;
                    if start && max != 0 && active >= max {
                        it.status = DownloadStatus::Queued;
                    }
                    let go = it.status == DownloadStatus::Downloading;
                    s.items.insert(id.clone(), it);
                    if go {
                        active += 1;
                        self.spawn_attach(&mut s, &id);
                    }
                }
                self.promote(&mut s);
            }
            for rec in seeds {
                let Some(h) = s.hist(&rec.id).cloned() else { continue };
                if rec.status == persist::PersistedSeedStatus::Seeding && !safe {
                    self.start_seeding_locked(&mut s, &h.id);
                } else if s.seed(&h.id).is_none() {
                    s.seeds.push(State::seed_from_history(&h, SeedStatus::Paused));
                }
            }
        }
        self.persist_now();
        self.changed();
    }
}

/// The queue, seeds and history as last saved under `dirs`, read without a
/// session (newest first, live stats zeroed). Lets a UI show the lists while
/// `Queue::start` is still restoring; the queue's own lists replace them.
/// The schedule says "alternative limits" now (local time).
fn bandwidth_scheduled(cfg: &bandwidth::Bandwidth) -> bool {
    cfg.schedule.enabled && cfg.schedule.active_now()
}

pub fn saved_lists(dirs: &StateDirs) -> (Vec<QueueItem>, Vec<SeedItem>, Vec<HistoryItem>) {
    let history = persist::load_history(&dirs.history_file);
    let mut items = reconcile::reconcile_queue(persist::load_queue(&dirs.queue_file));
    items.sort_by(|a, b| b.added_at.cmp(&a.added_at).then_with(|| a.id.cmp(&b.id)));
    let mut seeds: Vec<SeedItem> = Vec::new();
    for rec in persist::load_seeds(&dirs.seeds_file) {
        let Some(h) = history.iter().find(|h| h.id == rec.id) else { continue };
        if seeds.iter().any(|s| s.id == h.id) {
            continue;
        }
        let st = if rec.status == persist::PersistedSeedStatus::Seeding { SeedStatus::Seeding } else { SeedStatus::Paused };
        seeds.push(State::seed_from_history(h, st));
    }
    (items, seeds, history)
}

impl Queue {
    pub async fn start(opts: QueueOptions) -> anyhow::Result<Self> {
        Self::start_with(opts, StartConfig::default()).await
    }

    /// `start` with explicit state dirs / librqbit tuning.
    pub async fn start_with(opts: QueueOptions, cfg: StartConfig) -> anyhow::Result<Self> {
        let dirs = cfg.dirs.unwrap_or_else(StateDirs::from_config);
        std::fs::create_dir_all(&dirs.session_dir).ok();
        std::fs::create_dir_all(&dirs.torrents_dir).ok();
        let safe = opts.restore && persist::was_boot_interrupted(&dirs);
        if safe {
            tracing::warn!("previous start died while restoring: restoring everything paused (safe mode)");
        }

        let mut netst = NetState { opts: opts.network.clone(), bound: None, online: true };
        if let Some(spec) = &opts.network.interface {
            let table = net::interface_table();
            netst.bound = net::resolve_interface(spec, &table);
            netst.online = netst.bound.is_some();
            let ip = netst.bound.as_ref().map(|b| IpAddr::V4(b.address)).unwrap_or_else(|| net::unroutable_address(&table));
            crate::util::http::set_bind_address(Some(ip));
        }

        let (tx, _) = broadcast::channel(256);
        let inner = Arc::new(Inner {
            previews: Mutex::new(HashMap::new()),
            lib_persistence: opts.restore && !safe,
            opts,
            dirs,
            tuning: Mutex::new(cfg.tuning),
            bw: Mutex::new(BwState::default()),
            seed_ratio: Mutex::new(None),
            tx,
            st: Mutex::new(State::default()),
            session: Mutex::new(None),
            net: Mutex::new(netst.clone()),
            rebuild: tokio::sync::Mutex::new(()),
            cancel: CancellationToken::new(),
            write_lock: Mutex::new(()),
            dirty: std::sync::atomic::AtomicBool::new(false),
            file_info: Mutex::new(None),
        });
        {
            let mut s = inner.st.lock();
            s.trackers = inner.opts.trackers.clone();
            s.default_trackers = inner.opts.default_trackers;
        }
        if netst.online {
            let sess = inner.build_session().await.context("starting the torrent session")?;
            *inner.session.lock() = Some(sess);
        }
        if inner.opts.restore {
            persist::arm_boot_marker(&inner.dirs);
            inner.restore(safe);
            let weak = Arc::downgrade(&inner);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(persist::BOOT_SETTLE_MS)).await;
                if let Some(i) = weak.upgrade() {
                    persist::disarm_boot_marker(&i.dirs);
                }
            });
        }
        inner.prune_session().await;

        let weak: Weak<Inner> = Arc::downgrade(&inner);
        let cancel = inner.cancel.clone();
        tokio::spawn(async move {
            let mut iv = tokio::time::interval(POLL);
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut n: u64 = 0;
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = iv.tick() => {}
                }
                n += 1;
                let Some(i) = weak.upgrade() else { break };
                i.tick(n).await;
            }
        });
        Ok(Self { inner })
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<QueueEvent> {
        self.inner.tx.subscribe()
    }

    /// Newest first.
    pub fn items(&self) -> Vec<QueueItem> {
        self.inner.st.lock().sorted_items()
    }

    pub fn seeds(&self) -> Vec<SeedItem> {
        self.inner.st.lock().seeds.clone()
    }

    /// Newest first, capped at 500.
    pub fn history(&self) -> Vec<HistoryItem> {
        self.inner.st.lock().history.clone()
    }

    pub fn has(&self, id: &str) -> bool {
        self.inner.st.lock().items.contains_key(id)
    }

    /// Read a torrent's name, size and file list without adding it. Magnets
    /// and info hashes fetch the metadata from peers (the live session's DHT,
    /// the magnet's trackers + the configured extra trackers, x.pe peers);
    /// .torrent links are downloaded; bytes are parsed locally. Gives up after
    /// `timeout` (`PREVIEW_TIMEOUT` is a good default) or when `cancel` fires;
    /// dropping the future also stops it. Nothing is queued or written to
    /// disk; the metadata is kept in memory for ~15 min so a following
    /// `add_selected` of the same hash starts without a second fetch.
    pub async fn preview(
        &self,
        src: PreviewSource,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<TorrentPreview, PreviewError> {
        tokio::select! {
            _ = cancel.cancelled() => Err(PreviewError::Cancelled),
            r = tokio::time::timeout(timeout, self.inner.preview_inner(src)) => r.unwrap_or(Err(PreviewError::Timeout)),
        }
    }

    /// Selected librqbit file ids of a queue item / seed / history entry
    /// (None = every file).
    pub fn selection(&self, id: &str) -> Option<Vec<usize>> {
        self.inner.st.lock().selection(id).map(|v| v.to_vec())
    }

    /// Per-file progress of a queue item, seed or history entry for the
    /// details panel: the first `meta::FILE_LIST_CAP` files in torrent order,
    /// skipped ones marked. A torrent in the session (live or paused) reports
    /// librqbit's bytes per file; one that is not counts its picked files done
    /// when finished, else not started. None = unknown id, or a magnet whose
    /// metadata has not arrived yet. Cheap enough to call every second for one
    /// torrent (its metadata is parsed once).
    pub fn file_progress(&self, id: &str) -> Option<FileList> {
        let i = &self.inner;
        let (handle, sel, complete) = {
            let s = i.st.lock();
            let complete = match s.items.get(id) {
                Some(it) => it.status == DownloadStatus::Completed,
                None if s.seed(id).is_some() || s.hist(id).is_some() => true,
                None => return None,
            };
            (s.handles.get(id).cloned(), s.selection(id).map(|v| v.to_vec()), complete)
        };
        let h = handle.or_else(|| i.session().and_then(|s| hash_of(id).and_then(|k| s.get(k))));
        let info = i.file_info(id, h.as_deref())?;
        let have = h.map(|h| h.stats().file_progress);
        Some(meta::file_progress(&info, sel.as_deref(), have.as_deref(), complete, meta::FILE_LIST_CAP))
    }

    /// Where a queue item, seed or history entry is on disk: a multi-file
    /// torrent's folder, a single-file torrent's file. None = unknown id, or
    /// no metadata yet.
    pub fn content_path(&self, id: &str) -> Option<PathBuf> {
        let i = &self.inner;
        let (dir, handle) = {
            let s = i.st.lock();
            let dir = s
                .items
                .get(id)
                .map(|x| x.dir.clone())
                .or_else(|| s.seed(id).map(|x| x.dir.clone()))
                .or_else(|| s.hist(id).map(|x| x.dir.clone()))?;
            (dir, s.handles.get(id).cloned())
        };
        let h = handle.or_else(|| i.session().and_then(|s| hash_of(id).and_then(|k| s.get(k))));
        let info = i.file_info(id, h.as_deref())?;
        Some(meta::content_path(Path::new(&dir), &info))
    }

    /// Add with every file selected. Same as `add_selected(input, dir, None)`.
    pub async fn add(&self, input: AddInput, dir: PathBuf) -> AddOutcome {
        self.add_selected(input, dir, None).await
    }

    /// Add a torrent into `dir`, downloading only `only_files` (librqbit file
    /// ids from `TorrentPreview::files[].index`; None = all files). The
    /// selection is kept across pause / resume / restart and carries over to
    /// the seed and history entry. With metadata known (torrent bytes, or a
    /// recent `preview` of the same hash) a bad selection (empty, unknown ids)
    /// returns Invalid; otherwise it is checked once the metadata arrives and
    /// the item fails with "selected files are not in this torrent".
    ///
    /// Duplicate: the torrent is already in the queue and not Failed (its
    /// folder and selection stay as they were). A Failed item or a seed is
    /// re-added with the new folder and selection.
    pub async fn add_selected(&self, input: AddInput, dir: PathBuf, only_files: Option<Vec<usize>>) -> AddOutcome {
        let i = &self.inner;
        let mut input = input;
        let tinfo = match input.torrent_bytes.as_deref() {
            Some(b) => match meta::parse_torrent(b) {
                Some(t) => Some(t),
                None => return AddOutcome::Invalid,
            },
            None => None,
        };
        let id = match &tinfo {
            Some(t) => t.info_hash.clone(),
            None => match meta::normalize_hash(&input.id).or_else(|| meta::magnet_hash(&input.magnet)) {
                Some(id) => id,
                None => return AddOutcome::Invalid,
            },
        };
        // A recent preview of this hash: use its metadata (no second fetch).
        let mut preview_peers = Vec::new();
        let tinfo = match tinfo {
            Some(t) => Some(t),
            None => match i.cached_preview(&id) {
                Some((b, peers)) => {
                    let t = meta::parse_torrent(&b).filter(|t| t.info_hash == id);
                    if t.is_some() {
                        input.torrent_bytes = Some(b);
                        preview_peers = peers;
                    }
                    t
                }
                None => None,
            },
        };
        let selection = match (&tinfo, only_files) {
            (Some(t), sel) => match meta::normalize_selection(t, sel.as_deref()) {
                Ok(v) => v,
                Err(_) => return AddOutcome::Invalid,
            },
            (None, Some(mut v)) => {
                v.sort_unstable();
                v.dedup();
                if v.is_empty() {
                    return AddOutcome::Invalid;
                }
                Some(v)
            }
            (None, None) => None,
        };
        let sel_bytes = tinfo.as_ref().map(|t| meta::selected_bytes(t, selection.as_deref()));
        let sel_count = tinfo.as_ref().map(|t| meta::selected_count(t, selection.as_deref()) as u32);
        let name = if !input.name.trim().is_empty() {
            input.name.clone()
        } else {
            tinfo.as_ref().and_then(|t| t.name.clone()).unwrap_or_else(|| id.clone())
        };
        let magnet = if !input.magnet.trim().is_empty() {
            input.magnet.clone()
        } else {
            let trackers = tinfo.as_ref().map(|t| t.trackers.clone()).unwrap_or_default();
            meta::build_magnet(&id, Some(&name), &trackers)
        };
        let private_in = input.private == Some(true) || tinfo.as_ref().is_some_and(|t| t.private);
        let dir_s = dir.to_string_lossy().into_owned();
        let mut release = None;
        {
            let mut s = i.st.lock();
            let had_seed = s.seed(&id).is_some();
            let existing = s.items.get(&id).cloned();
            if existing.as_ref().is_some_and(|e| e.status != DownloadStatus::Failed) {
                return AddOutcome::Duplicate;
            }
            if let Some(b) = &input.torrent_bytes {
                persist::save_torrent_meta(&i.dirs, &id, b);
            }
            let seed_handle = if had_seed {
                let h = s.take_handle(&id);
                s.drop_seed(&id);
                Some(h)
            } else {
                None
            };
            let is_private = private_in
                || existing.as_ref().is_some_and(|e| e.private == Some(true))
                || s.hist(&id).is_some_and(|h| h.private == Some(true));
            let mut item = match existing {
                Some(mut e) => {
                    if e.dir != dir_s || s.selection(&id) != selection.as_deref() {
                        e.progress = 0.0;
                        e.downloaded_bytes = 0;
                        e.eta = None;
                    }
                    if let Some(b) = sel_bytes.filter(|b| *b > 0) {
                        e.total_bytes = b;
                    }
                    if sel_count.is_some() {
                        e.files = sel_count;
                    }
                    e.dir = dir_s;
                    e.error = None;
                    e.speed = 0;
                    if input.seed_time_ms.is_some() {
                        e.seed_time_ms = input.seed_time_ms;
                    }
                    e
                }
                None => QueueItem {
                    id: id.clone(),
                    name,
                    source: input.source.clone(),
                    magnet,
                    dir: dir_s,
                    status: DownloadStatus::Downloading,
                    progress: 0.0,
                    total_bytes: sel_bytes.filter(|b| *b > 0).or(input.size_bytes).unwrap_or(0),
                    downloaded_bytes: 0,
                    speed: 0,
                    peers: 0,
                    peers_found: 0,
                    eta: None,
                    files: sel_count,
                    error: None,
                    added_at: crate::util::format::now_unix_ms(),
                    seed_time_ms: input.seed_time_ms,
                    private: None,
                    tracker_error: None,
                },
            };
            if is_private {
                item.private = Some(true);
            }
            let start = s.has_slot(i.opts.max_downloads);
            item.status = if start { DownloadStatus::Downloading } else { DownloadStatus::Queued };
            s.items.insert(id.clone(), item);
            s.set_selection(&id, selection.clone());
            if !preview_peers.is_empty() {
                s.seen_peers.insert(id.clone(), preview_peers);
            }
            if let Some(t) = &tinfo {
                s.files.insert(id.clone(), meta::selected_paths(t, selection.as_deref()));
            }
            if start {
                i.spawn_attach(&mut s, &id);
            } else if let Some(h) = seed_handle {
                release = Some(h);
            }
        }
        if let Some(h) = release {
            i.release(&id, h, false).await;
        }
        i.persist_now();
        i.changed();
        AddOutcome::Added
    }

    pub async fn pause(&self, id: &str) {
        let i = &self.inner;
        let h = {
            let mut s = i.st.lock();
            let Some(it) = s.items.get_mut(id) else { return };
            if !matches!(it.status, DownloadStatus::Downloading | DownloadStatus::Queued) {
                return;
            }
            let was_dl = it.status == DownloadStatus::Downloading;
            it.status = DownloadStatus::Paused;
            it.speed = 0;
            it.peers = 0;
            it.peers_found = 0;
            it.eta = None;
            it.tracker_error = None;
            if was_dl {
                let h = s.take_handle(id);
                i.promote(&mut s);
                Some(h)
            } else {
                None
            }
        };
        if let Some(h) = h {
            i.release(id, h, false).await;
        }
        i.persist();
        i.changed();
    }

    pub async fn resume(&self, id: &str) {
        let i = &self.inner;
        {
            let mut s = i.st.lock();
            let start = s.has_slot(i.opts.max_downloads);
            let Some(it) = s.items.get_mut(id) else { return };
            if it.status != DownloadStatus::Paused {
                return;
            }
            it.status = if start { DownloadStatus::Downloading } else { DownloadStatus::Queued };
            if start {
                i.spawn_attach(&mut s, id);
            }
        }
        i.persist();
        i.changed();
    }

    pub async fn toggle_pause(&self, id: &str) {
        let status = self.inner.st.lock().items.get(id).map(|i| i.status);
        match status {
            Some(DownloadStatus::Downloading | DownloadStatus::Queued) => self.pause(id).await,
            Some(DownloadStatus::Paused) => self.resume(id).await,
            _ => {}
        }
    }

    pub async fn retry(&self, id: &str) {
        let i = &self.inner;
        {
            let mut s = i.st.lock();
            let start = s.has_slot(i.opts.max_downloads);
            let Some(it) = s.items.get_mut(id) else { return };
            if it.status != DownloadStatus::Failed {
                return;
            }
            it.error = None;
            it.status = if start { DownloadStatus::Downloading } else { DownloadStatus::Queued };
            if start {
                i.spawn_attach(&mut s, id);
            }
        }
        i.persist();
        i.changed();
    }

    pub async fn retry_failed(&self) {
        let ids: Vec<String> = self
            .inner
            .st
            .lock()
            .items
            .values()
            .filter(|i| i.status == DownloadStatus::Failed)
            .map(|i| i.id.clone())
            .collect();
        for id in ids {
            self.retry(&id).await;
        }
    }

    /// Cancel an active download (keeps files).
    pub async fn cancel(&self, id: &str) {
        let i = &self.inner;
        let h = {
            let mut s = i.st.lock();
            if !s.items.contains_key(id) {
                return;
            }
            let h = s.take_handle(id);
            s.items.remove(id);
            s.files.remove(id);
            s.last_active.remove(id);
            // peer hints a preview left for an attach that never ran
            s.seen_peers.remove(id);
            s.recheck.remove(id);
            i.promote(&mut s);
            h
        };
        persist::delete_torrent_meta(&i.dirs, id);
        i.release(id, h, true).await;
        i.persist_now();
        i.changed();
    }

    /// Remove from any list; optionally delete data on disk.
    pub async fn remove(&self, id: &str, delete_files: bool) -> bool {
        let i = &self.inner;
        let (h, live, dir, name) = {
            let mut s = i.st.lock();
            let it = s.items.get(id).map(|x| (x.dir.clone(), x.name.clone()));
            let sd = s.seed(id).map(|x| (x.dir.clone(), x.name.clone()));
            let hi = s.hist(id).map(|x| (x.dir.clone(), x.name.clone()));
            let had_item = it.is_some();
            let live = it.is_some() || sd.is_some();
            let Some((dir, name)) = it.or(sd).or(hi) else { return false };
            let h = s.take_handle(id);
            s.items.remove(id);
            s.drop_seed(id);
            s.history.retain(|x| x.id != id);
            s.files.remove(id);
            s.no_playlist.remove(id);
            s.seen_peers.remove(id);
            s.last_active.remove(id);
            s.recheck.remove(id);
            if had_item {
                i.promote(&mut s);
            }
            (h, live, dir, name)
        };
        persist::delete_torrent_meta(&i.dirs, id);
        if live {
            i.release(id, h, true).await;
        }
        if delete_files {
            let d = PathBuf::from(dir);
            let _ = tokio::task::spawn_blocking(move || persist::delete_seed_data(&d, &name)).await;
        }
        i.persist_now();
        i.changed();
        true
    }

    pub async fn start_seeding(&self, id: &str) {
        let i = &self.inner;
        {
            let mut s = i.st.lock();
            i.start_seeding_locked(&mut s, id);
        }
        i.persist();
        i.changed();
    }

    pub async fn stop_seeding(&self, id: &str) {
        self.inner.stop_seeding(id).await;
    }

    pub async fn toggle_seeding(&self, id: &str) {
        let seeding = self.inner.st.lock().seed(id).is_some_and(|s| s.status == SeedStatus::Seeding);
        if seeding {
            self.stop_seeding(id).await;
        } else {
            self.start_seeding(id).await;
        }
    }

    /// None = inherit daemon-wide; Some(0) = never stop.
    pub fn set_seed_time(&self, id: &str, ms: Option<u64>) -> bool {
        let i = &self.inner;
        let found = {
            let mut s = i.st.lock();
            let mut found = false;
            if let Some(it) = s.items.get_mut(id) {
                it.seed_time_ms = ms;
                found = true;
            }
            if let Some(h) = s.history.iter_mut().find(|h| h.id == id) {
                h.seed_time_ms = ms;
                found = true;
            }
            found
        };
        if found {
            i.persist();
            i.changed();
        }
        found
    }

    pub fn remove_history(&self, id: &str) {
        let i = &self.inner;
        let h = {
            let mut s = i.st.lock();
            let before = s.history.len();
            s.history.retain(|h| h.id != id);
            if s.history.len() == before {
                return;
            }
            if s.seed(id).is_some() {
                let h = s.take_handle(id);
                s.drop_seed(id);
                Some(h)
            } else {
                None
            }
        };
        persist::delete_torrent_meta(&i.dirs, id);
        if let Some(h) = h {
            i.spawn_release(id.to_string(), h, true);
        }
        i.persist_now();
        i.changed();
    }

    pub fn clear_history(&self) {
        let i = &self.inner;
        let released = {
            let mut s = i.st.lock();
            if s.history.is_empty() {
                return;
            }
            let ids: Vec<String> = s.history.iter().map(|h| h.id.clone()).collect();
            for id in &ids {
                persist::delete_torrent_meta(&i.dirs, id);
            }
            s.history.clear();
            let seed_ids: Vec<String> = s.seeds.iter().map(|x| x.id.clone()).collect();
            let mut out = Vec::new();
            for id in seed_ids {
                let h = s.take_handle(&id);
                s.drop_seed(&id);
                out.push((id, h));
            }
            out
        };
        for (id, h) in released {
            i.spawn_release(id, h, true);
        }
        i.persist_now();
        i.changed();
    }

    /// Write <name>.torrent into dir; returns its path.
    pub async fn export_torrent_file(&self, id: &str) -> Option<PathBuf> {
        let i = &self.inner;
        let (name, dir, handle) = {
            let s = i.st.lock();
            let (name, dir) = s
                .items
                .get(id)
                .map(|x| (x.name.clone(), x.dir.clone()))
                .or_else(|| s.seed(id).map(|x| (x.name.clone(), x.dir.clone())))
                .or_else(|| s.hist(id).map(|x| (x.name.clone(), x.dir.clone())))?;
            (name, dir, s.handles.get(id).cloned())
        };
        if !i.dirs.torrent_meta(id).exists() {
            let h = handle.or_else(|| i.session().and_then(|s| hash_of(id).and_then(|k| s.get(k))));
            if let Some(h) = h {
                let _ = h.with_metadata(|m| persist::save_torrent_meta(&i.dirs, id, &m.torrent_bytes));
            }
        }
        persist::export_torrent_meta(&i.dirs, id, &name, Path::new(&dir))
    }

    /// Extra announce URLs for torrents added / resumed / re-seeded from now on
    /// (never for private torrents).
    pub fn set_trackers(&self, trackers: Vec<String>) {
        self.inner.st.lock().trackers = trackers;
    }

    /// Turn `DEFAULT_TRACKERS` on or off for torrents added / resumed /
    /// re-seeded from now on (never for private torrents).
    pub fn set_default_trackers(&self, on: bool) {
        self.inner.st.lock().default_trackers = on;
    }

    pub fn network_status(&self) -> NetworkStatus {
        let n = self.inner.net.lock().clone();
        let sess = self.inner.session();
        NetworkStatus {
            interface: n.opts.interface.clone(),
            address: n.bound.as_ref().map(|b| b.address.to_string()),
            online: n.online,
            listen_port: sess.as_ref().and_then(|s| s.listen_addr().map(|a| a.port())),
            dht_port: sess.as_ref().and_then(|s| s.get_dht().map(|d| d.listen_addr().port())),
            incoming_peers: 0,
        }
    }

    /// Patch: `Some` replaces, `Some("")` / `Some(0)` clears, `None` keeps.
    pub async fn reconfigure_network(&self, patch: NetworkOptions) -> Result<NetworkStatus, String> {
        let i = &self.inner;
        let old = i.net.lock().clone();
        let next = net::apply_network_patch(&old.opts, &patch);
        if next == old.opts {
            return Ok(self.network_status());
        }
        {
            let mut n = i.net.lock();
            n.opts = next.clone();
            match &next.interface {
                Some(spec) => {
                    n.bound = net::resolve_interface(spec, &net::interface_table());
                    n.online = n.bound.is_some();
                }
                None => {
                    n.bound = None;
                    n.online = true;
                }
            }
        }
        match i.restart_session().await {
            Ok(()) => Ok(self.network_status()),
            Err(e) => {
                *i.net.lock() = old;
                let _ = i.restart_session().await;
                Err(e)
            }
        }
    }

    /// Create a .torrent for local data (for `seed`), save it beside the data,
    /// and seed it. Returns (magnet, torrent path).
    pub async fn seed_path(&self, path: PathBuf, seed_time_ms: Option<u64>) -> anyhow::Result<(String, PathBuf)> {
        let full = std::fs::canonicalize(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let parent = full.parent().context("path has no parent folder")?.to_path_buf();
        let base = full.file_name().context("path has no name")?.to_string_lossy().into_owned();
        let mut trackers = self.inner.st.lock().trackers.clone();
        for t in crate::config::load_config().trackers {
            if !trackers.contains(&t) {
                trackers.push(t);
            }
        }
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(4);
        let created = librqbit::create_torrent(
            &full,
            CreateTorrentOptions { name: None, trackers: trackers.clone(), piece_length: None },
            &spawner,
        )
        .await?;
        let bytes = created.as_bytes()?.to_vec();
        let info = meta::parse_torrent(&bytes).context("created a torrent that could not be parsed back")?;
        let torrent_path = parent.join(format!("{base}.torrent"));
        std::fs::write(&torrent_path, &bytes).with_context(|| format!("writing {}", torrent_path.display()))?;
        persist::save_torrent_meta(&self.inner.dirs, &info.info_hash, &bytes);
        let magnet = meta::build_magnet(&info.info_hash, info.name.as_deref(), &trackers);
        // The folder is the user's own: no playlist.m3u (it would change the next hash).
        self.inner.st.lock().no_playlist.insert(info.info_hash.clone());
        let outcome = self
            .add(
                AddInput {
                    id: info.info_hash.clone(),
                    name: info.name.clone().unwrap_or_else(|| base.clone()),
                    magnet: magnet.clone(),
                    torrent_bytes: Some(bytes),
                    source: None,
                    size_bytes: Some(info.total_bytes),
                    seed_time_ms,
                    private: None,
                },
                parent,
            )
            .await;
        if outcome == AddOutcome::Invalid {
            anyhow::bail!("could not seed {}", torrent_path.display());
        }
        Ok((magnet, torrent_path))
    }

    /// Replace the speed settings (normal and alternative limits, schedule).
    /// Applied live. `bw.alt_on` is not read here: see `set_alt_speed` and
    /// `apply_transfer_settings`.
    pub fn set_bandwidth(&self, bw: bandwidth::Bandwidth) {
        self.inner.bw.lock().cfg = bw;
        self.inner.apply_bandwidth();
    }

    pub fn bandwidth(&self) -> bandwidth::Bandwidth {
        self.inner.bw.lock().cfg
    }

    /// Turn the alternative limits on or off by hand. With a schedule this
    /// holds until the schedule next switches (see `AltSwitch`).
    pub fn set_alt_speed(&self, on: bool) {
        {
            let mut b = self.inner.bw.lock();
            let scheduled = bandwidth_scheduled(&b.cfg);
            b.switch.set(on, scheduled);
        }
        self.inner.apply_bandwidth();
    }

    /// The limits in force right now.
    pub fn bandwidth_status(&self) -> bandwidth::BandwidthStatus {
        self.inner.bw.lock().applied.unwrap_or_default()
    }

    /// Let the alternative download limit also cap this HTTP queue.
    pub fn link_http(&self, m: &Arc<crate::http::HttpManager>) {
        let st = {
            let mut b = self.inner.bw.lock();
            b.http = Some(Arc::downgrade(m));
            b.applied
        };
        if let Some(st) = st {
            m.set_speed_cap(if st.alt_active { st.limits.down } else { None });
        }
    }

    /// Stop seeding once uploaded / size reaches `ratio` (None = never). The
    /// upload counted is librqbit's since the torrent last started.
    pub fn set_seed_ratio(&self, ratio: Option<f64>) {
        *self.inner.seed_ratio.lock() = ratio.and_then(crate::config::transfer::valid_ratio);
    }

    pub fn seed_ratio(&self) -> Option<f64> {
        *self.inner.seed_ratio.lock()
    }

    /// Speed limits, seed ratio and UPnP from config.json's transfer keys
    /// (`config::transfer`). The peer port is a `NetworkOptions` field: pass
    /// it there at start or through `reconfigure_network`.
    pub async fn apply_transfer_settings(&self, t: &crate::config::transfer::Transfer) {
        self.set_bandwidth(t.bandwidth);
        if !t.bandwidth.schedule.enabled {
            self.set_alt_speed(t.bandwidth.alt_on);
        }
        self.set_seed_ratio(t.seed_ratio);
        if let Err(e) = self.set_upnp(t.upnp).await {
            tracing::warn!("network: applying the UPnP setting failed: {e}");
        }
    }

    /// A torrent's own speed caps (on top of the global ones). librqbit sets
    /// these when a torrent is added, so a running torrent is re-added (its
    /// files and verified pieces are kept). Unknown id = false.
    pub fn set_torrent_limits(&self, id: &str, limits: bandwidth::SpeedLimits) -> bool {
        let i = &self.inner;
        {
            let mut s = i.st.lock();
            if !s.tracked(id) && s.hist(id).is_none() {
                return false;
            }
            if s.torrent_limits.get(id).copied().unwrap_or_default() == limits {
                return true;
            }
            if limits.is_unlimited() {
                s.torrent_limits.remove(id);
            } else {
                s.torrent_limits.insert(id.to_string(), limits);
            }
            if s.wanted(id) {
                // the attach finds it in the session with other caps: re-add
                s.take_handle(id);
                i.spawn_attach(&mut s, id);
            }
        }
        i.persist();
        i.changed();
        true
    }

    pub fn torrent_limits(&self, id: &str) -> bandwidth::SpeedLimits {
        self.inner.st.lock().torrent_limits.get(id).copied().unwrap_or_default()
    }

    /// Every torrent with caps of its own.
    pub fn all_torrent_limits(&self) -> HashMap<String, bandwidth::SpeedLimits> {
        self.inner.st.lock().torrent_limits.clone()
    }

    /// Hash every piece on disk again (like qBittorrent's "Force recheck"):
    /// the torrent is re-added without its fastresume data. A paused or
    /// failed download starts so the check can run, a stopped seed starts
    /// seeding; files are never deleted. Unknown id = false.
    pub async fn force_recheck(&self, id: &str) -> bool {
        let i = &self.inner;
        enum Then {
            Attach,
            Resume,
            Retry,
            Seed,
        }
        let then = {
            let mut s = i.st.lock();
            let then = if let Some(it) = s.items.get(id) {
                match it.status {
                    DownloadStatus::Downloading | DownloadStatus::Queued => Then::Attach,
                    DownloadStatus::Paused => Then::Resume,
                    DownloadStatus::Failed => Then::Retry,
                    DownloadStatus::Completed => return false,
                }
            } else if s.seed(id).is_some() || s.hist(id).is_some() {
                if s.seed(id).is_some_and(|x| x.status == SeedStatus::Seeding) {
                    Then::Attach
                } else {
                    Then::Seed
                }
            } else {
                return false;
            };
            s.recheck.insert(id.to_string());
            if s.seed(id).is_some_and(|x| x.status == SeedStatus::Seeding) {
                // its on-disk check starts over (stray grace)
                s.seed_started.insert(id.to_string(), None);
                s.stray_hits.insert(id.to_string(), 0);
            }
            if matches!(then, Then::Attach) && s.wanted(id) {
                s.take_handle(id);
                i.spawn_attach(&mut s, id);
            }
            then
        };
        match then {
            Then::Attach => {}
            Then::Resume => self.resume(id).await,
            Then::Retry => self.retry(id).await,
            Then::Seed => self.start_seeding(id).await,
        }
        i.changed();
        true
    }

    /// UPnP port forwarding on or off. Rebuilds the session when it changes
    /// (torrents are re-attached, verified pieces kept).
    pub async fn set_upnp(&self, on: bool) -> Result<NetworkStatus, String> {
        {
            let mut t = self.inner.tuning.lock();
            if t.upnp == on {
                return Ok(self.network_status());
            }
            t.upnp = on;
        }
        let online = self.inner.session().is_some();
        if online {
            self.inner.restart_session().await?;
        }
        Ok(self.network_status())
    }

    pub fn upnp(&self) -> bool {
        self.inner.tuning.lock().upnp
    }

    /// Flush state to disk and stop the session.
    pub async fn shutdown(&self) {
        let i = &self.inner;
        {
            let mut s = i.st.lock();
            s.zero_live_stats();
            for (_, t) in s.tasks.drain() {
                t.abort();
            }
        }
        i.persist_now();
        persist::disarm_boot_marker(&i.dirs);
        let sess = i.session.lock().take();
        if let Some(sess) = sess {
            sess.stop().await;
        }
        i.cancel.cancel();
    }
}
