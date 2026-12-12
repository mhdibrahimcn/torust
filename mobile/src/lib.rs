//! UniFFI bindings (namespace `torust`) for Android/Kotlin.
//!
//! `TorustEngine` owns one multi-thread tokio runtime. The constructor only
//! builds the runtime and kicks off the queue start in the background; every
//! async method runs on that runtime and is awaited from the foreign side
//! (Kotlin `suspend`), so no call blocks the caller thread for long.
//!
//! Android specifics: state lives under the app's `data_dir`, LSD/UPnP are
//! off (multicast needs a MulticastLock), no interface binding (needs root).
//!
//! Direct HTTP/HTTPS downloads run in the core's `HttpManager` on the same
//! runtime, saved to `<data_dir>/data/http-queue.json` (see `http`). They
//! show up in `Snapshot::http`; segment bonding over several interfaces is
//! off on Android.
mod http;
mod model;
mod resolve;
mod settings;
mod throttle;
#[cfg(test)]
mod tests;

pub use model::*;

use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;
use torust::engine::{AddOutcome, EngineTuning, Queue, QueueOptions, StartConfig, StateDirs};
use torust::http::{DownloadRequest, HttpEvent, HttpManager, HttpStatus};
use torust::types::QueueEvent;

uniffi::setup_scaffolding!("torust");

/// Snapshot pushes per subscriber: at most one per this interval.
pub const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(500);
/// Per-source search timeout.
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Receives streamed search events (called on a Rust worker thread).
#[uniffi::export(with_foreign)]
pub trait SearchListener: Send + Sync {
    fn on_event(&self, event: SearchEvent);
}

/// Receives queue state (called on a Rust worker thread).
#[uniffi::export(with_foreign)]
pub trait SnapshotListener: Send + Sync {
    /// Full state, at most 2x per second.
    fn on_snapshot(&self, snapshot: Snapshot);
    fn on_completed(&self, id: String, name: String);
    fn on_failed(&self, id: String, name: String, error: String);
    /// A direct download finished; `path` is the saved file.
    fn on_http_completed(&self, id: String, name: String, path: String);
    /// A direct download failed (not called for a user cancel).
    fn on_http_failed(&self, id: String, name: String, error: String);
}

#[derive(Clone)]
enum Slot {
    Starting,
    Ready(Queue),
    Failed(String),
    Stopped,
}

struct Shared {
    config_file: PathBuf,
    dirs: StateDirs,
    tuning: EngineTuning,
    slot: watch::Sender<Slot>,
    /// Direct downloads; lives as long as the engine (not restarted with the
    /// torrent queue).
    http: Arc<HttpManager>,
    settings: Mutex<Settings>,
    /// Last snapshot built, served while the queue (re)starts.
    last: Mutex<Snapshot>,
    search: Mutex<Option<CancellationToken>>,
    /// Cancelled on shutdown; parent of every subscription token.
    root: CancellationToken,
    /// Serializes restarts / shutdown.
    restart: tokio::sync::Mutex<()>,
}

impl Shared {
    fn queue_options(s: &Settings, default_trackers: bool) -> QueueOptions {
        QueueOptions {
            max_downloads: s.max_downloads as usize,
            playlist: false,
            network: Default::default(),
            seed_time_ms: settings::seed_time_ms(s),
            delete_files_on_reap: false,
            restore: true,
            trackers: s.trackers.clone(),
            default_trackers,
        }
    }

    async fn start_queue(&self) -> Slot {
        let s = self.settings.lock().clone();
        let cfg = StartConfig { dirs: Some(self.dirs.clone()), tuning: self.tuning.clone() };
        let file = self.config_file.clone();
        let default_trackers = tokio::task::spawn_blocking(move || torust::config::load_config_from(&file).default_trackers)
            .await
            .unwrap_or(true);
        match Queue::start_with(Self::queue_options(&s, default_trackers), cfg).await {
            Ok(q) => {
                q.set_trackers(s.trackers.clone());
                Slot::Ready(q)
            }
            Err(e) => {
                tracing::error!("torust queue start failed: {e:#}");
                Slot::Failed(format!("{e:#}"))
            }
        }
    }

    /// Wait for the queue (blocks only while it is starting).
    async fn queue(&self) -> Result<Queue, TorustError> {
        let mut rx = self.slot.subscribe();
        let slot = rx.wait_for(|s| !matches!(s, Slot::Starting)).await.map_err(|_| TorustError::ShutDown)?.clone();
        match slot {
            Slot::Ready(q) => Ok(q),
            Slot::Failed(msg) => Err(TorustError::Startup { msg }),
            Slot::Stopped => Err(TorustError::ShutDown),
            Slot::Starting => unreachable!(),
        }
    }

    /// Torrents from the queue (the last known state while it restarts),
    /// direct downloads always live.
    fn snapshot(&self) -> Snapshot {
        let q = match &*self.slot.borrow() {
            Slot::Ready(q) => Some(q.clone()),
            _ => None,
        };
        let mut snap = match q {
            Some(q) => {
                let snap = Snapshot::build(&q.items(), &q.seeds(), &q.history());
                *self.last.lock() = snap.clone();
                snap
            }
            None => self.last.lock().clone(),
        };
        snap.http = self.http.items().iter().map(http::item).collect();
        snap
    }

    fn http_event(&self, listener: &dyn SnapshotListener, ev: HttpEvent) {
        let name = |id: &str| self.http.item(id).map(|it| http::display_name(&it)).unwrap_or_default();
        match ev {
            HttpEvent::Completed { id, path } => {
                let n = name(&id);
                listener.on_http_completed(id, n, path.to_string_lossy().into_owned());
            }
            // A cancel is the user's own doing, not a failure to report.
            HttpEvent::Failed { id, error } if error != "cancelled" => {
                let n = name(&id);
                listener.on_http_failed(id, n, error);
            }
            _ => {}
        }
    }

    /// Push snapshots (throttled) + completion/failure events until `cancel`.
    async fn pump(self: Arc<Self>, listener: Arc<dyn SnapshotListener>, cancel: CancellationToken) {
        let mut slots = self.slot.subscribe();
        let mut throttle = throttle::Throttle::new(SNAPSHOT_INTERVAL);
        let mut http_events = self.http.subscribe();
        let mut http_open = true;
        loop {
            // While the torrent queue starts (launch, a settings restart),
            // direct downloads keep running: keep pushing those.
            while matches!(&*slots.borrow_and_update(), Slot::Starting) {
                let due = throttle.deadline();
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    r = slots.changed() => {
                        if r.is_err() { return; }
                    }
                    _ = async { tokio::time::sleep_until(due.unwrap().into()).await }, if due.is_some() => {
                        throttle.mark(Instant::now());
                        listener.on_snapshot(self.snapshot());
                    }
                    ev = http_events.recv(), if http_open => {
                        match ev {
                            Ok(ev) => self.http_event(listener.as_ref(), ev),
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => http_open = false,
                        }
                        if throttle.changed(Instant::now()) {
                            listener.on_snapshot(self.snapshot());
                        }
                    }
                }
            }
            let q = tokio::select! {
                _ = cancel.cancelled() => return,
                q = self.queue() => q,
            };
            // A torrent queue that failed to start still leaves the direct
            // downloads running: keep pushing those.
            let mut events = match q {
                Ok(q) => Some(q.subscribe()),
                Err(TorustError::Startup { .. }) => None,
                Err(_) => return,
            };
            slots.mark_unchanged();
            throttle.mark(Instant::now());
            listener.on_snapshot(self.snapshot());
            loop {
                let due = throttle.deadline();
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    // Queue restarted / shut down: re-attach (or end).
                    r = slots.changed() => {
                        if r.is_err() { return; }
                        break;
                    }
                    _ = async { tokio::time::sleep_until(due.unwrap().into()).await }, if due.is_some() => {
                        throttle.mark(Instant::now());
                        listener.on_snapshot(self.snapshot());
                    }
                    ev = async { events.as_mut().unwrap().recv().await }, if events.is_some() => {
                        match ev {
                            Ok(QueueEvent::Completed { id, name }) => listener.on_completed(id, name),
                            Ok(QueueEvent::Failed { id, name, error }) => listener.on_failed(id, name, error),
                            Ok(QueueEvent::Changed) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                        if throttle.changed(Instant::now()) {
                            listener.on_snapshot(self.snapshot());
                        }
                    }
                    ev = http_events.recv(), if http_open => {
                        match ev {
                            Ok(ev) => self.http_event(listener.as_ref(), ev),
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => http_open = false,
                        }
                        if throttle.changed(Instant::now()) {
                            listener.on_snapshot(self.snapshot());
                        }
                    }
                }
            }
        }
    }
}

/// A running `subscribe()` or `search()`; `cancel()` stops its callbacks.
#[derive(uniffi::Object)]
pub struct Subscription {
    token: CancellationToken,
}

#[uniffi::export]
impl Subscription {
    pub fn cancel(&self) {
        self.token.cancel();
    }
}

#[derive(uniffi::Object)]
pub struct TorustEngine {
    rt: Mutex<Option<tokio::runtime::Runtime>>,
    handle: tokio::runtime::Handle,
    shared: Arc<Shared>,
}

impl Drop for TorustEngine {
    fn drop(&mut self) {
        self.shared.root.cancel();
        if let Some(rt) = self.rt.lock().take() {
            rt.shutdown_background();
        }
    }
}

impl TorustEngine {
    /// Constructor with explicit librqbit tuning (tests turn DHT off).
    pub fn build(data_dir: String, download_dir: String, tuning: EngineTuning) -> Result<Arc<Self>, TorustError> {
        let data = PathBuf::from(data_dir.trim());
        let dl = PathBuf::from(download_dir.trim());
        for (what, p) in [("data dir", &data), ("download dir", &dl)] {
            if !p.is_absolute() {
                return Err(TorustError::Invalid { msg: format!("{what} must be an absolute path: {p:?}") });
            }
        }
        std::fs::create_dir_all(&data).map_err(|e| TorustError::Io { msg: format!("{data:?}: {e}") })?;
        // Process-wide layout (custom indexers read config.json through it).
        // A second engine in the same process keeps the first layout; this
        // engine still uses its own explicit paths below.
        if !torust::config::set_base_dir(data.clone()) {
            tracing::warn!("torust config dir already fixed elsewhere; custom indexers come from there");
        }
        torust::config::set_download_dir(dl.clone());
        let paths = torust::config::Paths::under(&data);
        let config_file = paths.config.join("config.json");
        let settings = settings::load(&config_file, &dl);

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("torust")
            .enable_all()
            .build()
            .map_err(|e| TorustError::Io { msg: format!("tokio runtime: {e}") })?;
        let handle = rt.handle().clone();
        // No segment bonding on Android: binding sockets to interfaces needs
        // privileges the app doesn't have (and config.json can't turn it on).
        torust::http::scope::set_bond(vec![]);
        let http = {
            let _rt = rt.enter();
            HttpManager::start(http::config(&settings, &paths.data.join("http-queue.json")))
        };
        let (slot, _) = watch::channel(Slot::Starting);
        let shared = Arc::new(Shared {
            config_file,
            dirs: StateDirs::under(&data),
            tuning,
            slot,
            http,
            settings: Mutex::new(settings),
            last: Mutex::new(Snapshot::default()),
            search: Mutex::new(None),
            root: CancellationToken::new(),
            restart: tokio::sync::Mutex::new(()),
        });
        let sh = shared.clone();
        handle.spawn(async move {
            let _g = sh.restart.lock().await;
            let s = sh.start_queue().await;
            sh.slot.send_replace(s);
        });
        Ok(Arc::new(Self { rt: Mutex::new(Some(rt)), handle, shared }))
    }

    /// Mobile defaults: DHT + uTP on, LSD/UPnP off.
    pub fn mobile_tuning() -> EngineTuning {
        EngineTuning { lsd: false, upnp: false, ..EngineTuning::default() }
    }

    /// Run `f` on the engine runtime and await it from any executor.
    async fn on_rt<F, T>(&self, f: F) -> Result<T, TorustError>
    where
        F: std::future::Future<Output = Result<T, TorustError>> + Send + 'static,
        T: Send + 'static,
    {
        match self.handle.spawn(f).await {
            Ok(r) => r,
            Err(e) if e.is_cancelled() => Err(TorustError::ShutDown),
            Err(e) => Err(TorustError::Io { msg: format!("engine task failed: {e}") }),
        }
    }

    async fn with_queue<F, Fut, T>(&self, f: F) -> Result<T, TorustError>
    where
        F: FnOnce(Queue) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let sh = self.shared.clone();
        self.on_rt(async move {
            let q = sh.queue().await?;
            Ok(f(q).await)
        })
        .await
    }

    async fn add_resolved(&self, input: Result<torust::types::AddInput, String>, dir: Option<String>) -> Result<AddResult, TorustError> {
        let add = match input {
            Ok(a) => a,
            Err(reason) => return Ok(AddResult::Invalid { reason }),
        };
        let dir = match dir.map(|d| d.trim().to_string()).filter(|d| !d.is_empty()) {
            Some(d) if !Path::new(&d).is_absolute() => {
                return Err(TorustError::Invalid { msg: format!("dir must be an absolute path: {d:?}") })
            }
            Some(d) => PathBuf::from(d),
            None => PathBuf::from(self.shared.settings.lock().download_dir.clone()),
        };
        self.with_queue(move |q| async move {
            let id = add.id.clone();
            let name = add.name.clone();
            if q.has(&id) {
                return AddResult::Duplicate { id };
            }
            if let Err(e) = tokio::fs::create_dir_all(&dir).await {
                return AddResult::Invalid { reason: format!("cannot create {dir:?}: {e}") };
            }
            match q.add(add, dir).await {
                AddOutcome::Added => AddResult::Added { id, name },
                AddOutcome::Duplicate => AddResult::Duplicate { id },
                AddOutcome::Invalid => AddResult::Invalid { reason: "not a valid torrent".into() },
            }
        })
        .await
    }

    /// Stop the current queue and start a new one with the current settings.
    async fn restart_queue(&self) -> Result<(), TorustError> {
        let sh = self.shared.clone();
        self.on_rt(async move {
            let _g = sh.restart.lock().await;
            let old = match &*sh.slot.borrow() {
                Slot::Stopped => return Err(TorustError::ShutDown),
                Slot::Ready(q) => Some(q.clone()),
                _ => None,
            };
            sh.snapshot();
            sh.slot.send_replace(Slot::Starting);
            if let Some(q) = old {
                q.shutdown().await;
            }
            let s = sh.start_queue().await;
            sh.slot.send_replace(s);
            Ok(())
        })
        .await
    }
}

#[uniffi::export]
impl TorustEngine {
    /// `data_dir`: app-private state dir (queue, session, config.json).
    /// `download_dir`: default target when config.json names none.
    #[uniffi::constructor]
    pub fn new(data_dir: String, download_dir: String) -> Result<Arc<Self>, TorustError> {
        Self::build(data_dir, download_dir, Self::mobile_tuning())
    }

    /// Custom indexers from config.json (after the built-in sources when
    /// "builtinIndexers" is true). Empty when none are set up: the app says
    /// so, and a search then only sends `Finished`.
    pub async fn sources(&self) -> Result<Vec<SourceInfo>, TorustError> {
        self.on_rt(async { Ok(torust::sources::registry().iter().map(|s| model::source_info(s.as_ref())).collect()) }).await
    }

    /// Search every source (or one category) and stream events to
    /// `listener`, ending with `Finished`. Cancels the previous search.
    /// `cancel()` on the result stops just this search.
    pub fn search(&self, query: String, category: Option<Category>, listener: Arc<dyn SearchListener>) -> Arc<Subscription> {
        let token = self.shared.root.child_token();
        if let Some(prev) = self.shared.search.lock().replace(token.clone()) {
            prev.cancel();
        }
        let handle = Arc::new(Subscription { token: token.clone() });
        self.handle.spawn(async move {
            let groups = model::source_groups(&torust::sources::registry());
            let mut rx = torust::sources::search_all(query, category.map(Into::into), SEARCH_TIMEOUT);
            loop {
                let ev = tokio::select! {
                    // Dropping rx aborts the source searches.
                    _ = token.cancelled() => return,
                    ev = rx.recv() => ev,
                };
                let Some(ev) = ev else { return };
                let ev = model::search_event(ev, category, &groups);
                let done = matches!(ev, SearchEvent::Finished);
                if token.is_cancelled() {
                    return;
                }
                listener.on_event(ev);
                if done {
                    return;
                }
            }
        });
        handle
    }

    /// Stop the running search (no further events).
    pub fn cancel_search(&self) {
        if let Some(t) = self.shared.search.lock().take() {
            t.cancel();
        }
    }

    /// Magnet URI, info hash or http(s) .torrent link. `dir` = None: the
    /// settings' download dir.
    pub async fn add(&self, input: String, dir: Option<String>) -> Result<AddResult, TorustError> {
        let resolved = self.on_rt(async move { Ok(resolve::resolve(&input, None).await) }).await?;
        self.add_resolved(resolved, dir).await
    }

    /// Raw .torrent file contents (e.g. read from a content:// uri).
    pub async fn add_torrent_bytes(&self, bytes: Vec<u8>, name: Option<String>) -> Result<AddResult, TorustError> {
        self.add_resolved(resolve::from_bytes(bytes, name, None), None).await
    }

    pub async fn pause(&self, id: String) -> Result<(), TorustError> {
        self.with_queue(move |q| async move { q.pause(&id).await }).await
    }

    pub async fn resume(&self, id: String) -> Result<(), TorustError> {
        self.with_queue(move |q| async move { q.resume(&id).await }).await
    }

    pub async fn retry(&self, id: String) -> Result<(), TorustError> {
        self.with_queue(move |q| async move { q.retry(&id).await }).await
    }

    /// Remove a download, seed or history row. False when nothing matched.
    pub async fn remove(&self, id: String, delete_files: bool) -> Result<bool, TorustError> {
        self.with_queue(move |q| async move { q.remove(&id, delete_files).await }).await
    }

    pub async fn stop_seeding(&self, id: String) -> Result<(), TorustError> {
        self.with_queue(move |q| async move { q.stop_seeding(&id).await }).await
    }

    pub async fn start_seeding(&self, id: String) -> Result<(), TorustError> {
        self.with_queue(move |q| async move { q.start_seeding(&id).await }).await
    }

    // ---- direct HTTP/HTTPS downloads ----------------------------------------

    /// Queue a direct download of an http(s) link into the settings' download
    /// dir. `filename` overrides the name from the server / link;
    /// `source` tags where the link came from ("link", "shared"; default
    /// "link"). The same link while still queued / running / paused is a
    /// `Duplicate`.
    pub async fn add_http(
        &self,
        url: String,
        filename: Option<String>,
        referrer: Option<String>,
        source: Option<String>,
    ) -> Result<AddResult, TorustError> {
        let sh = self.shared.clone();
        self.on_rt(async move {
            let u = match torust::http::validate_url(&url) {
                Ok(u) => u,
                Err(e) => return Ok(AddResult::Invalid { reason: format!("{e:#}") }),
            };
            let live = |s: HttpStatus| matches!(s, HttpStatus::Queued | HttpStatus::Running | HttpStatus::Paused);
            let same = |it: &torust::http::HttpItem| torust::http::validate_url(it.url()).is_ok_and(|x| x == u);
            if let Some(it) = sh.http.items().iter().find(|it| live(it.status) && same(it)) {
                return Ok(AddResult::Duplicate { id: it.id.clone() });
            }
            let dir = PathBuf::from(sh.settings.lock().download_dir.clone());
            if let Err(e) = tokio::fs::create_dir_all(&dir).await {
                return Ok(AddResult::Invalid { reason: format!("cannot create {dir:?}: {e}") });
            }
            let mut req = DownloadRequest::new(url.trim());
            req.filename = http::clean_filename(filename);
            req.referrer = referrer.map(|r| r.trim().to_string()).filter(|r| torust::http::validate_url(r).is_ok());
            req.source = Some(source.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).unwrap_or_else(|| http::SOURCE_LINK.into()));
            req.dir = Some(dir);
            match sh.http.add(req) {
                Ok(id) => {
                    let name = sh.http.item(&id).map(|it| http::display_name(&it)).unwrap_or_default();
                    Ok(AddResult::Added { id, name })
                }
                Err(e) => Ok(AddResult::Invalid { reason: format!("{e:#}") }),
            }
        })
        .await
    }

    /// Ask the server about a link without queueing it: size, whether ranges
    /// work (pausing keeps the progress), and the name it would be saved as.
    /// One request for the first byte, at most ~`timeout_ms`.
    pub async fn probe_http(&self, url: String, timeout_ms: u64) -> Result<LinkProbe, TorustError> {
        self.on_rt(async move {
            let req = DownloadRequest::new(url.trim());
            let fail = |e: String| LinkProbe { name: String::new(), size: None, resumable: false, error: Some(e) };
            if let Err(e) = req.validate() {
                return Ok(fail(format!("{e:#}")));
            }
            let t = Duration::from_millis(timeout_ms.clamp(500, 30_000));
            Ok(match tokio::time::timeout(t, torust::http::download::peek(&req)).await {
                Ok(Ok(i)) => LinkProbe { name: i.name, size: i.size, resumable: i.resumable, error: None },
                Ok(Err(e)) => fail(e.to_string()),
                Err(_) => fail("the server didn't answer in time".into()),
            })
        })
        .await
    }

    /// Pause a queued or running direct download (progress kept when the
    /// server takes ranges). False when nothing changed.
    pub async fn http_pause(&self, id: String) -> Result<bool, TorustError> {
        let sh = self.shared.clone();
        self.on_rt(async move { Ok(sh.http.pause(&id)) }).await
    }

    /// Queue a paused download again.
    pub async fn http_resume(&self, id: String) -> Result<bool, TorustError> {
        let sh = self.shared.clone();
        self.on_rt(async move { Ok(sh.http.resume(&id)) }).await
    }

    /// Start a failed (or paused) download again, from its saved progress
    /// when the file is unchanged.
    pub async fn http_retry(&self, id: String) -> Result<bool, TorustError> {
        let sh = self.shared.clone();
        self.on_rt(async move { Ok(sh.http.retry(&id)) }).await
    }

    /// Stop and discard the partial data; the row stays as failed
    /// ("cancelled") so it can be retried.
    pub async fn http_cancel(&self, id: String) -> Result<bool, TorustError> {
        let sh = self.shared.clone();
        self.on_rt(async move { Ok(sh.http.cancel(&id)) }).await
    }

    /// Drop the row; `delete_files` also deletes the file or partial data.
    pub async fn http_remove(&self, id: String, delete_files: bool) -> Result<bool, TorustError> {
        let sh = self.shared.clone();
        self.on_rt(async move { Ok(sh.http.remove(&id, delete_files)) }).await
    }

    pub fn clear_history(&self) {
        if let Slot::Ready(q) = &*self.shared.slot.borrow() {
            q.clear_history();
        }
    }

    /// Current state; never blocks (last known state while starting).
    pub fn snapshot(&self) -> Snapshot {
        self.shared.snapshot()
    }

    /// True once the queue runs; false while starting or after a failure.
    pub fn is_ready(&self) -> bool {
        matches!(&*self.shared.slot.borrow(), Slot::Ready(_))
    }

    /// Push the state to `listener` now and on every change (at most 2x/s),
    /// plus completion / failure events, until cancelled or shutdown.
    pub fn subscribe(&self, listener: Arc<dyn SnapshotListener>) -> Arc<Subscription> {
        let token = self.shared.root.child_token();
        self.handle.spawn(self.shared.clone().pump(listener, token.clone()));
        Arc::new(Subscription { token })
    }

    pub async fn settings(&self) -> Settings {
        self.shared.settings.lock().clone()
    }

    /// Persist to config.json and apply. Trackers / download dir apply at
    /// once; a maxDownloads or seedMinutes change restarts the queue
    /// (state is kept).
    pub async fn update_settings(&self, settings: Settings) -> Result<(), TorustError> {
        let s = settings::normalize(settings)?;
        let sh = self.shared.clone();
        let s2 = s.clone();
        let restart = self
            .on_rt(async move {
                let file = sh.config_file.clone();
                let s3 = s2.clone();
                tokio::task::spawn_blocking(move || settings::save(&file, &s3))
                    .await
                    .map_err(|e| TorustError::Io { msg: e.to_string() })??;
                let old = std::mem::replace(&mut *sh.settings.lock(), s2.clone());
                if let Slot::Ready(q) = &*sh.slot.borrow() {
                    q.set_trackers(s2.trackers.clone());
                }
                sh.http.set_connections(s2.http_connections as usize);
                sh.http.set_speed_limit(http::speed_limit(&s2));
                sh.http.set_download_dir(PathBuf::from(&s2.download_dir));
                if old.max_downloads != s2.max_downloads {
                    sh.http.set_max_downloads(s2.max_downloads as usize);
                }
                Ok(old.max_downloads != s2.max_downloads || old.seed_minutes != s2.seed_minutes)
            })
            .await?;
        if restart {
            self.restart_queue().await?;
        }
        Ok(())
    }

    /// Persist and stop everything. The engine is unusable afterwards.
    pub async fn shutdown(&self) -> Result<(), TorustError> {
        let sh = self.shared.clone();
        self.on_rt(async move {
            let _g = sh.restart.lock().await;
            sh.root.cancel();
            let slot = sh.slot.send_replace(Slot::Stopped);
            if let Slot::Ready(q) = slot {
                q.shutdown().await;
            }
            sh.http.shutdown().await;
            Ok(())
        })
        .await
    }
}

