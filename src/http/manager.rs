//! The HTTP download queue: add/pause/resume/cancel/remove/retry, at most
//! `max_downloads` at once, events on a broadcast channel, and the list
//! saved to `http-queue.json` so unfinished downloads resume after a
//! restart.
use super::download::{self, DlError, DownloadOptions, Progress, SpeedMeter};
use super::limiter::Limiter;
use super::DownloadRequest;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone)]
pub struct HttpConfig {
    pub download_dir: PathBuf,
    /// 0 = no limit (same meaning as TORUST_MAX_DOWNLOADS for torrents).
    pub max_downloads: usize,
    /// Connections per download, 1-32 (default 16).
    pub connections: usize,
    /// Global cap in bytes per second; None = off.
    pub speed_limit: Option<u64>,
    /// Where the queue is saved.
    pub state_file: PathBuf,
    /// Load the saved queue and resume unfinished downloads.
    pub restore: bool,
}

impl HttpConfig {
    /// The app's settings: config.json `downloadDir`, TORUST_MAX_DOWNLOADS,
    /// config.json `httpConnections` / `httpSpeedLimit` (or the env vars
    /// TORUST_HTTP_CONNECTIONS / TORUST_HTTP_SPEED_LIMIT), the queue in the
    /// data dir.
    pub fn from_config() -> Self {
        let cfg = crate::config::load_config();
        let raw: serde_json::Value = crate::config::read_json(&crate::config::config_file()).unwrap_or_default();
        let conns = std::env::var("TORUST_HTTP_CONNECTIONS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .or_else(|| raw.get("httpConnections").and_then(|v| v.as_u64()).map(|v| v as usize))
            .unwrap_or(download::DEFAULT_CONNECTIONS);
        let limit = std::env::var("TORUST_HTTP_SPEED_LIMIT")
            .ok()
            .and_then(|v| super::limiter::parse_rate(&v))
            .or_else(|| match raw.get("httpSpeedLimit") {
                Some(serde_json::Value::Number(n)) => n.as_u64().filter(|n| *n > 0),
                Some(serde_json::Value::String(s)) => super::limiter::parse_rate(s),
                _ => None,
            });
        Self {
            download_dir: cfg.download_dir,
            max_downloads: crate::engine::max_downloads_from_env(),
            connections: conns.clamp(1, download::MAX_CONNECTIONS),
            speed_limit: limit,
            state_file: queue_file(),
            restore: true,
        }
    }

    /// Everything under `root` (tests, a second queue in one process).
    pub fn under(root: &Path) -> Self {
        Self {
            download_dir: root.join("downloads"),
            max_downloads: 0,
            connections: download::DEFAULT_CONNECTIONS,
            speed_limit: None,
            state_file: root.join("data").join("http-queue.json"),
            restore: true,
        }
    }
}

/// `<data dir>/http-queue.json`.
pub fn queue_file() -> PathBuf {
    crate::config::paths().data.join("http-queue.json")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HttpStatus {
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
}

/// One download as the UI shows it. `speed`, `eta_secs` and `connections`
/// are live values and are not saved.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpItem {
    pub id: String,
    pub request: DownloadRequest,
    /// The file name once known (the final one after completion).
    pub name: Option<String>,
    pub dir: PathBuf,
    /// The finished file.
    pub path: Option<PathBuf>,
    pub status: HttpStatus,
    pub total: Option<u64>,
    pub downloaded: u64,
    #[serde(skip)]
    pub speed: u64,
    #[serde(skip)]
    pub eta_secs: Option<u64>,
    #[serde(skip)]
    pub connections: usize,
    /// The server takes byte ranges, so pausing keeps the progress.
    #[serde(default)]
    pub resumable: bool,
    pub error: Option<String>,
    pub added_at: i64,
    pub completed_at: Option<i64>,
}

impl HttpItem {
    pub fn url(&self) -> &str {
        &self.request.url
    }
    /// Failed the way an expired or revoked link fails (HTTP 401, 403, 404
    /// or 410): a fresh link for the same file may fix it
    /// (`HttpManager::replace_url`).
    pub fn link_expired(&self) -> bool {
        self.status == HttpStatus::Failed && self.error.as_deref().is_some_and(super::download::is_expired_link_error)
    }
    /// 0.0-1.0, None while the size is unknown.
    pub fn fraction(&self) -> Option<f64> {
        self.total.filter(|t| *t > 0).map(|t| (self.downloaded as f64 / t as f64).min(1.0))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HttpEvent {
    Added { id: String },
    Progress { id: String, downloaded: u64, total: Option<u64>, speed: u64, eta_secs: Option<u64>, connections: usize },
    Completed { id: String, path: PathBuf },
    Failed { id: String, error: String },
    Paused { id: String },
    /// Back in the queue after resume() or retry().
    Resumed { id: String },
    Removed { id: String },
}

// Ordered by strength: a stop only ever moves up (fetch_max), so a later
// pause or shutdown can't turn a cancel's discard back into a keep.
const STOP_NONE: u8 = 0;
const STOP_PAUSE: u8 = 1;
const STOP_SHUTDOWN: u8 = 2;
const STOP_DISCARD: u8 = 3;

struct Running {
    cancel: CancellationToken,
    stop: Arc<AtomicU8>,
    progress: Arc<Progress>,
    meter: SpeedMeter,
    dir: PathBuf,
    join: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Default)]
struct State {
    items: Vec<HttpItem>,
    running: HashMap<String, Running>,
    closed: bool,
}

pub struct HttpManager {
    cfg: Mutex<HttpConfig>,
    state: Mutex<State>,
    tx: broadcast::Sender<HttpEvent>,
    limiter: Arc<Limiter>,
    /// An extra cap on top of `speed_limit` (the torrent queue's alternative
    /// download limit while it is on); the lower one wins.
    cap: Mutex<Option<u64>>,
    stop_ticker: CancellationToken,
}

/// The lower of two optional rates (None = no limit).
pub fn lower_rate(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (x, None) | (None, x) => x,
    }
}

impl HttpManager {
    /// Start the queue (inside a tokio runtime). With `restore`, the saved
    /// list comes back and unfinished downloads continue.
    pub fn start(cfg: HttpConfig) -> Arc<Self> {
        let mut items: Vec<HttpItem> = vec![];
        if cfg.restore {
            items = load_items(&cfg.state_file);
            for it in &mut items {
                if it.status == HttpStatus::Running {
                    it.status = HttpStatus::Queued;
                }
            }
        }
        let (tx, _) = broadcast::channel(1024);
        let me = Arc::new(Self {
            limiter: Arc::new(Limiter::new(cfg.speed_limit)),
            cap: Mutex::new(None),
            cfg: Mutex::new(cfg),
            state: Mutex::new(State { items, ..Default::default() }),
            tx,
            stop_ticker: CancellationToken::new(),
        });
        let weak = Arc::downgrade(&me);
        let stop = me.stop_ticker.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(500));
            let mut n = 0u64;
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tick.tick() => {}
                }
                let Some(m) = weak.upgrade() else { break };
                n += 1;
                m.tick(n % 10 == 0);
            }
        });
        me.pump();
        me
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HttpEvent> {
        self.tx.subscribe()
    }

    /// Snapshot of every item, in add order.
    pub fn items(&self) -> Vec<HttpItem> {
        self.state.lock().items.clone()
    }

    pub fn item(&self, id: &str) -> Option<HttpItem> {
        self.state.lock().items.iter().find(|i| i.id == id).cloned()
    }

    pub fn config(&self) -> HttpConfig {
        self.cfg.lock().clone()
    }

    pub fn set_speed_limit(&self, bytes_per_sec: Option<u64>) {
        self.cfg.lock().speed_limit = bytes_per_sec;
        self.limiter.set_rate(lower_rate(bytes_per_sec, *self.cap.lock()));
    }

    /// A temporary cap over the configured limit (None = lift it); the
    /// lower of the two applies. Live, like `set_speed_limit`.
    pub fn set_speed_cap(&self, cap: Option<u64>) {
        *self.cap.lock() = cap;
        let limit = self.cfg.lock().speed_limit;
        self.limiter.set_rate(lower_rate(limit, cap));
    }

    /// The rate the downloads are held to now (None = unlimited).
    pub fn effective_speed_limit(&self) -> Option<u64> {
        self.limiter.rate()
    }

    pub fn set_max_downloads(self: &Arc<Self>, n: usize) {
        self.cfg.lock().max_downloads = n;
        self.pump();
    }

    /// Applies to downloads started after the change.
    pub fn set_connections(&self, n: usize) {
        self.cfg.lock().connections = n.clamp(1, download::MAX_CONNECTIONS);
    }

    pub fn set_download_dir(&self, dir: PathBuf) {
        self.cfg.lock().download_dir = dir;
    }

    /// Queue a download. Returns its id (the request's own `id` when it has
    /// a usable, unused one).
    pub fn add(self: &Arc<Self>, req: DownloadRequest) -> anyhow::Result<String> {
        req.validate()?;
        let mut req = req;
        if req.expected_sha256().is_none() && req.sha256.is_some() {
            anyhow::bail!("sha256 must be 64 hex characters");
        }
        let cfg = self.config();
        let dir = req.dir.clone().unwrap_or(cfg.download_dir);
        let id = {
            let mut st = self.state.lock();
            if st.closed {
                anyhow::bail!("the download queue is shut down");
            }
            let wanted = req.id.clone().filter(|i| valid_id(i) && !st.items.iter().any(|x| &x.id == i));
            let id = wanted.unwrap_or_else(super::new_id);
            req.id = Some(id.clone());
            st.items.push(HttpItem {
                id: id.clone(),
                name: None,
                request: req,
                dir,
                path: None,
                status: HttpStatus::Queued,
                total: None,
                downloaded: 0,
                speed: 0,
                eta_secs: None,
                connections: 0,
                resumable: false,
                error: None,
                added_at: crate::util::format::now_unix_secs(),
                completed_at: None,
            });
            id
        };
        let _ = self.tx.send(HttpEvent::Added { id: id.clone() });
        // Start it first; the list write (a few ms with a long history)
        // then overlaps the download's connect.
        self.pump();
        self.save();
        Ok(id)
    }

    pub fn pause(&self, id: &str) -> bool {
        let ok = {
            let mut st = self.state.lock();
            let Some(i) = st.items.iter().position(|x| x.id == id) else { return false };
            match st.items[i].status {
                HttpStatus::Running | HttpStatus::Queued => {
                    st.items[i].status = HttpStatus::Paused;
                    st.items[i].speed = 0;
                    st.items[i].eta_secs = None;
                    st.items[i].connections = 0;
                    if let Some(r) = st.running.get(id) {
                        r.stop.fetch_max(STOP_PAUSE, Ordering::SeqCst);
                        r.cancel.cancel();
                    }
                    true
                }
                _ => false,
            }
        };
        if ok {
            let _ = self.tx.send(HttpEvent::Paused { id: id.into() });
            self.save();
        }
        ok
    }

    pub fn resume(self: &Arc<Self>, id: &str) -> bool {
        let ok = self.requeue(id, |s| s == HttpStatus::Paused);
        if ok {
            self.pump();
        }
        ok
    }

    /// Start a failed download again (from its saved progress when the file
    /// is unchanged).
    pub fn retry(self: &Arc<Self>, id: &str) -> bool {
        let ok = self.requeue(id, |s| matches!(s, HttpStatus::Failed | HttpStatus::Paused));
        if ok {
            self.pump();
        }
        ok
    }

    /// Point a failed or paused download at a new link for the same file
    /// (a signed link expired: HTTP 403 / 410). The saved progress is kept
    /// when the new link serves the same file (same size, and the same ETag
    /// or Last-Modified); otherwise the download starts over, never mixing
    /// two files. The download is queued again. Cookies and referrer stay.
    pub fn replace_url(self: &Arc<Self>, id: &str, url: &str) -> anyhow::Result<()> {
        let new = super::validate_url(url)?;
        {
            let mut st = self.state.lock();
            if st.closed {
                anyhow::bail!("the download queue is shut down");
            }
            if st.running.contains_key(id) {
                anyhow::bail!("the download is still stopping, try again in a moment");
            }
            let Some(it) = st.items.iter_mut().find(|x| x.id == id) else { anyhow::bail!("no such download") };
            if !matches!(it.status, HttpStatus::Failed | HttpStatus::Paused) {
                anyhow::bail!("only a failed or paused download can take a new link");
            }
            // A checksum from the old link's #sha256= fragment still applies.
            if it.request.sha256.is_none() {
                it.request.sha256 = it.request.expected_sha256();
            }
            it.request.url = url.trim().to_string();
            // The saved progress names the old link; point it at the new one,
            // the resume check then compares size and validator.
            if let Some(n) = &it.name {
                download::retarget_partial(&it.dir, n, &new);
            }
        }
        if self.requeue(id, |s| matches!(s, HttpStatus::Failed | HttpStatus::Paused)) {
            self.pump();
        }
        Ok(())
    }

    fn requeue(&self, id: &str, allowed: impl Fn(HttpStatus) -> bool) -> bool {
        let ok = {
            let mut st = self.state.lock();
            match st.items.iter_mut().find(|x| x.id == id) {
                Some(it) if allowed(it.status) => {
                    it.status = HttpStatus::Queued;
                    it.error = None;
                    true
                }
                _ => false,
            }
        };
        if ok {
            let _ = self.tx.send(HttpEvent::Resumed { id: id.into() });
            self.save();
        }
        ok
    }

    /// Stop and throw away the partial data. The item stays, failed with
    /// "cancelled", so retry() can start it over.
    pub fn cancel(&self, id: &str) -> bool {
        let ok = {
            let mut st = self.state.lock();
            let running = st.running.get(id).map(|r| {
                r.stop.fetch_max(STOP_DISCARD, Ordering::SeqCst);
                r.cancel.cancel();
            });
            let Some(it) = st.items.iter_mut().find(|x| x.id == id) else { return false };
            if matches!(it.status, HttpStatus::Completed | HttpStatus::Failed) {
                return false;
            }
            if running.is_none() {
                if let Some(n) = &it.name {
                    download::discard_partial(&it.dir, n);
                }
            }
            it.status = HttpStatus::Failed;
            it.error = Some("cancelled".into());
            it.downloaded = 0;
            it.speed = 0;
            it.connections = 0;
            it.name = None;
            true
        };
        if ok {
            let _ = self.tx.send(HttpEvent::Failed { id: id.into(), error: "cancelled".into() });
            self.save();
        }
        ok
    }

    /// Drop the item. With `delete_files`, also delete the finished file or
    /// the partial data.
    pub fn remove(self: &Arc<Self>, id: &str, delete_files: bool) -> bool {
        let removed = {
            let mut st = self.state.lock();
            let Some(i) = st.items.iter().position(|x| x.id == id) else { return false };
            let it = st.items.remove(i);
            match st.running.get(id) {
                Some(r) => {
                    r.stop.fetch_max(if delete_files { STOP_DISCARD } else { STOP_PAUSE }, Ordering::SeqCst);
                    r.cancel.cancel();
                }
                None if delete_files => match (&it.path, &it.name) {
                    (Some(p), _) if it.status == HttpStatus::Completed => {
                        if p.starts_with(&it.dir) {
                            let _ = std::fs::remove_file(p);
                        }
                    }
                    (_, Some(n)) => download::discard_partial(&it.dir, n),
                    _ => {}
                },
                None => {}
            }
            true
        };
        if removed {
            let _ = self.tx.send(HttpEvent::Removed { id: id.into() });
            self.save();
            self.pump();
        }
        removed
    }

    /// Stop every running download, keeping progress, and save. Running
    /// items come back queued on the next start.
    pub async fn shutdown(&self) {
        self.stop_ticker.cancel();
        let joins: Vec<tokio::task::JoinHandle<()>> = {
            let mut st = self.state.lock();
            st.closed = true;
            st.running
                .values_mut()
                .filter_map(|r| {
                    r.stop.fetch_max(STOP_SHUTDOWN, Ordering::SeqCst);
                    r.cancel.cancel();
                    r.join.take()
                })
                .collect()
        };
        for j in joins {
            let _ = tokio::time::timeout(Duration::from_secs(10), j).await;
        }
        self.save();
    }

    /// Feed browser hand-offs from the inbox into the queue until the
    /// manager is dropped. Marks the app as running for the native host.
    pub fn watch_inbox(self: &Arc<Self>) {
        self.watch_inbox_with(|claim| {
            tracing::warn!(target: "torust::http", "inbox magnet refused (no torrent handler): {}", crate::util::format::truncate(&claim.request.url, 80));
            claim.done();
        });
    }

    /// `watch_inbox`, with magnets (the browser extension sends those too)
    /// handed to `on_magnet` instead of the HTTP queue. The handler calls
    /// `Claim::done` once the app has taken the magnet; a claim dropped
    /// before that (rate limit, the app quitting) is read again later.
    pub fn watch_inbox_with(self: &Arc<Self>, on_magnet: impl Fn(super::inbox::Claim) + Send + Sync + 'static) {
        self.feed_from(super::inbox::watch(), on_magnet);
    }

    /// Queue the claims `rx` yields (an inbox watcher), magnets to `on_magnet`.
    pub fn feed_from(
        self: &Arc<Self>,
        mut rx: tokio::sync::mpsc::Receiver<super::inbox::Claim>,
        on_magnet: impl Fn(super::inbox::Claim) + Send + Sync + 'static,
    ) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(claim) = rx.recv().await {
                if super::native::is_magnet(&claim.request.url) {
                    on_magnet(claim);
                    continue;
                }
                // Dropping a claim unfinished keeps its file: it is picked up
                // again later, so a hand-off is never lost.
                let Some(m) = weak.upgrade() else { break };
                match m.add(claim.request.clone()) {
                    // add() has saved the queue: the inbox copy can go.
                    Ok(_) => claim.done(),
                    Err(e) if m.state.lock().closed => {
                        tracing::debug!(target: "torust::http", "inbox request kept for the next start: {e}");
                    }
                    Err(e) => {
                        tracing::warn!(target: "torust::http", "inbox request refused: {e}");
                        claim.done();
                    }
                }
            }
        });
    }

    fn pump(self: &Arc<Self>) {
        let cfg = self.config();
        let mut st = self.state.lock();
        if st.closed {
            return;
        }
        loop {
            let max = cfg.max_downloads;
            if max > 0 && st.running.len() >= max {
                break;
            }
            let running_ids: Vec<String> = st.running.keys().cloned().collect();
            let Some(i) = st.items.iter().position(|x| x.status == HttpStatus::Queued && !running_ids.contains(&x.id)) else {
                break;
            };
            st.items[i].status = HttpStatus::Running;
            st.items[i].error = None;
            let it = st.items[i].clone();
            let progress = Progress::new();
            let cancel = CancellationToken::new();
            let stop = Arc::new(AtomicU8::new(STOP_NONE));
            let opts = DownloadOptions {
                dir: it.dir.clone(),
                connections: it.request.connections.unwrap_or(cfg.connections).clamp(1, download::MAX_CONNECTIONS),
                name: it.name.clone(),
                limiter: self.limiter.clone(),
                max_retries: 40,
            };
            let me = self.clone();
            let (p2, c2, s2, id) = (progress.clone(), cancel.clone(), stop.clone(), it.id.clone());
            let req = it.request.clone();
            let join = tokio::spawn(async move {
                let res = download::run(&req, &opts, &p2, &c2).await;
                me.finished(&id, res, s2.load(Ordering::SeqCst), &p2);
            });
            st.running.insert(
                it.id.clone(),
                Running { cancel, stop, progress, meter: SpeedMeter::default(), dir: it.dir.clone(), join: Some(join) },
            );
        }
    }

    fn finished(self: &Arc<Self>, id: &str, res: Result<PathBuf, DlError>, stop: u8, progress: &Arc<Progress>) {
        let event = {
            let mut st = self.state.lock();
            let run = st.running.remove(id);
            let dir = run.as_ref().map(|r| r.dir.clone());
            let item = st.items.iter_mut().find(|x| x.id == id);
            match res {
                Ok(path) => item.map(|it| {
                    it.status = HttpStatus::Completed;
                    it.name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                    it.downloaded = progress.downloaded();
                    it.total = Some(progress.downloaded());
                    it.path = Some(path.clone());
                    it.speed = 0;
                    it.eta_secs = None;
                    it.connections = 0;
                    it.error = None;
                    it.completed_at = Some(crate::util::format::now_unix_secs());
                    // Finished: the browser's session is no longer needed.
                    it.request.cookies = None;
                    it.request.user_agent = None;
                    it.request.referrer = None;
                    HttpEvent::Completed { id: id.into(), path }
                }),
                Err(DlError::Cancelled) => {
                    if stop == STOP_DISCARD {
                        if let (Some(d), Some(n)) = (dir, progress.name()) {
                            download::discard_partial(&d, &n);
                        }
                    }
                    if let Some(it) = item {
                        it.speed = 0;
                        it.connections = 0;
                        it.eta_secs = None;
                        if stop == STOP_PAUSE || stop == STOP_SHUTDOWN {
                            it.name = progress.name().or(it.name.take());
                            it.downloaded = progress.downloaded();
                            it.total = progress.total().or(it.total);
                            it.resumable = progress.resumable();
                        }
                    }
                    None
                }
                Err(e) => item.map(|it| {
                    let msg = e.to_string();
                    it.status = HttpStatus::Failed;
                    it.error = Some(msg.clone());
                    it.name = progress.name().or(it.name.take());
                    it.downloaded = progress.downloaded();
                    it.speed = 0;
                    it.eta_secs = None;
                    it.connections = 0;
                    tracing::warn!(target: "torust::http", "download {id} failed: {msg}");
                    HttpEvent::Failed { id: id.into(), error: msg }
                }),
            }
        };
        if let Some(e) = event {
            let _ = self.tx.send(e);
        }
        if stop != STOP_SHUTDOWN {
            self.save();
            self.pump();
        }
    }

    fn tick(&self, save: bool) {
        let mut events = vec![];
        let any = {
            let mut guard = self.state.lock();
            let st = &mut *guard;
            for (id, r) in st.running.iter_mut() {
                let Some(it) = st.items.iter_mut().find(|x| &x.id == id) else { continue };
                if it.status != HttpStatus::Running {
                    continue;
                }
                let d = r.progress.downloaded();
                let speed = r.meter.sample_progress(&r.progress);
                it.downloaded = d;
                it.total = r.progress.total();
                it.speed = speed;
                it.connections = r.progress.connections();
                it.resumable = r.progress.resumable();
                if let Some(n) = r.progress.name() {
                    it.name = Some(n);
                }
                it.eta_secs = it.total.and_then(|t| download::eta_secs(t.saturating_sub(d), speed));
                events.push(HttpEvent::Progress {
                    id: id.clone(),
                    downloaded: d,
                    total: it.total,
                    speed,
                    eta_secs: it.eta_secs,
                    connections: it.connections,
                });
            }
            !st.running.is_empty()
        };
        for e in events {
            let _ = self.tx.send(e);
        }
        if save && any {
            self.save();
        }
    }

    fn save(&self) {
        let (file, mut items) = { (self.cfg.lock().state_file.clone(), self.state.lock().items.clone()) };
        // A private-window download's session never reaches the disk; after a
        // restart it continues without the browser's cookies.
        for it in items.iter_mut().filter(|i| i.request.private) {
            it.request.cookies = None;
            it.request.referrer = None;
        }
        if let Err(e) = crate::config::write_json_atomic_compact(&file, &items) {
            tracing::warn!(target: "torust::http", "saving the download list failed: {e}");
        }
    }
}

impl Drop for HttpManager {
    fn drop(&mut self) {
        self.stop_ticker.cancel();
    }
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn load_items(file: &Path) -> Vec<HttpItem> {
    match crate::config::read_json::<serde_json::Value>(file) {
        Some(serde_json::Value::Array(a)) => a.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
        _ => vec![],
    }
}
