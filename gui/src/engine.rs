//! Bridge to the torust core: starting the Queue, streaming its events as
//! snapshots, and running `Effect`s as background tasks. Nothing here blocks
//! the UI thread: engine calls are async tasks, disk work goes to
//! `spawn_blocking`.
use crate::prefs::Prefs;
use crate::state::*;
use iced::futures::{SinkExt, Stream};
use iced::Task;
use std::collections::HashMap;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use crate::prefs::FinishAction;
use torust::engine::{AddOutcome, EngineTuning, Queue, QueueOptions, StartConfig};
use torust::http::{HttpConfig, HttpEvent, HttpManager};
use torust::types::*;

pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(15);

/// The Queue plus the event receiver taken right after it started, so no
/// Completed / Failed notice is lost before the subscription runs.
#[derive(Clone)]
pub struct QueueHandle(pub Queue, pub Arc<Mutex<Option<broadcast::Receiver<QueueEvent>>>>);

impl QueueHandle {
    pub fn new(q: Queue) -> Self {
        let rx = q.subscribe();
        Self(q, Arc::new(Mutex::new(Some(rx))))
    }
}

impl std::fmt::Debug for QueueHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("QueueHandle")
    }
}

/// One Queue per process: the subscription identity is constant.
impl Hash for QueueHandle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "torust-queue".hash(state);
    }
}

/// TORUST_MAX_DOWNLOADS overrides the saved value for this run only (it is
/// never written back to gui.json).
pub fn effective_max_downloads(saved: usize, env: usize) -> usize {
    if env > 0 {
        env
    } else {
        saved
    }
}

pub fn start(prefs: &Prefs) -> Task<Message> {
    let opts = QueueOptions {
        max_downloads: effective_max_downloads(prefs.max_downloads, torust::engine::max_downloads_from_env()),
        playlist: std::env::var("TORUST_NO_PLAYLIST").map(|v| v.is_empty()).unwrap_or(true),
        network: NetworkOptions { interface: prefs.vpn_interface.clone(), peer_port: prefs.transfer.peer_port, ..Default::default() },
        seed_time_ms: prefs.seed_time_ms,
        delete_files_on_reap: false,
        restore: true,
        trackers: prefs.trackers.clone(),
        default_trackers: prefs.default_trackers,
    };
    let trackers = prefs.trackers.clone();
    let transfer = prefs.transfer.clone();
    let cfg = StartConfig { dirs: None, tuning: EngineTuning { upnp: transfer.upnp, ..Default::default() } };
    Task::future(async move {
        match Queue::start_with(opts, cfg).await {
            Ok(q) => {
                q.apply_transfer_settings(&transfer).await;
                let h = QueueHandle::new(q);
                h.0.set_trackers(trackers);
                Message::EngineReady(h)
            }
            Err(e) => Message::EngineFailed(format!("{e:#}")),
        }
    })
}

/// The lists as last saved, shown while `start` restores the session.
pub fn saved_lists() -> Task<Message> {
    Task::future(async {
        let r = tokio::task::spawn_blocking(|| torust::engine::saved_lists(&torust::engine::StateDirs::from_config())).await;
        match r {
            Ok((items, seeds, history)) => Message::SavedLists(Box::new(Snapshot {
                items,
                seeds,
                history,
                net: Default::default(),
                bw: None,
                at: Instant::now(),
            })),
            Err(_) => Message::Noop,
        }
    })
}

/// The direct-download queue (one per process).
#[derive(Clone)]
pub struct HttpHandle(pub Arc<HttpManager>);

impl std::fmt::Debug for HttpHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HttpHandle")
    }
}

impl Hash for HttpHandle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "torust-http".hash(state);
    }
}

/// The tokio runtime built in main before iced, which iced then runs on
/// (`Executor`), and the HTTP queue already started on it.
static EARLY_RUNTIME: Mutex<Option<tokio::runtime::Runtime>> = Mutex::new(None);
static EARLY_HTTP: Mutex<Option<Arc<HttpManager>>> = Mutex::new(None);

/// Start the HTTP queue and the inbox watcher before iced creates the
/// window: the inbox heartbeat a browser hand-off waits for (after it
/// launched this app) appears without waiting on window and GPU setup.
pub fn start_early() {
    let Ok(rt) = tokio::runtime::Runtime::new() else { return };
    let m = {
        let _in = rt.enter();
        let m = HttpManager::start(HttpConfig::from_config());
        m.watch_inbox();
        m
    };
    *EARLY_HTTP.lock().unwrap_or_else(|e| e.into_inner()) = Some(m);
    *EARLY_RUNTIME.lock().unwrap_or_else(|e| e.into_inner()) = Some(rt);
}

/// iced's tokio executor, on the runtime `start_early` built (a fresh one
/// when there is none, as iced's default does).
pub struct Executor(tokio::runtime::Runtime);

impl iced::Executor for Executor {
    fn new() -> Result<Self, std::io::Error> {
        match EARLY_RUNTIME.lock().unwrap_or_else(|e| e.into_inner()).take() {
            Some(rt) => Ok(Self(rt)),
            None => tokio::runtime::Runtime::new().map(Self),
        }
    }

    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        drop(self.0.spawn(future));
    }

    fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let _in = self.0.enter();
        f()
    }

    fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.0.block_on(future)
    }
}

/// Start the HTTP queue (inside the runtime) and feed it the browser
/// inbox: requests already waiting are drained first, new ones as they land.
/// Hands over the queue `start_early` started, if any.
pub fn start_http() -> Task<Message> {
    if let Some(m) = EARLY_HTTP.lock().unwrap_or_else(|e| e.into_inner()).take() {
        return Task::done(Message::HttpReady(HttpHandle(m)));
    }
    Task::future(async move {
        let cfg = tokio::task::spawn_blocking(HttpConfig::from_config).await.unwrap_or_else(|_| HttpConfig::from_config());
        let m = HttpManager::start(cfg);
        // Magnets from the browser extension open the picker like any link.
        m.watch_inbox_with(crate::links::post_claim);
        Message::HttpReady(HttpHandle(m))
    })
}

/// HTTP queue events -> item lists (coalesced, ~150 ms) and notices.
pub fn http_events(h: &HttpHandle) -> impl Stream<Item = Message> + use<> {
    let m = h.0.clone();
    iced::stream::channel(32, async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
        use tokio::sync::broadcast::error::RecvError;
        let mut rx = m.subscribe();
        let _ = out.send(Message::HttpItems(m.items(), Instant::now())).await;
        let notice = |m: &HttpManager, ev: &HttpEvent| -> Option<Notice> {
            match ev {
                HttpEvent::Completed { id, .. } => {
                    let it = m.item(id)?;
                    let small = it.total.unwrap_or(it.downloaded) < crate::prefs::SMALL_DOWNLOAD;
                    Some(Notice::Completed { name: http_name(&it), small, info: http_info(&it, true) })
                }
                HttpEvent::Failed { id, error } if error != "cancelled" => {
                    let it = m.item(id)?;
                    // an unknown size counts as large
                    let small = it.total.is_some_and(|t| t < crate::prefs::SMALL_DOWNLOAD);
                    Some(Notice::Failed { name: http_name(&it), error: error.clone(), small, info: http_info(&it, false) })
                }
                _ => None,
            }
        };
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Some(n) = notice(&m, &ev) {
                        let _ = out.send(Message::Notice(n)).await;
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            while let Ok(ev) = rx.try_recv() {
                if let Some(n) = notice(&m, &ev) {
                    let _ = out.send(Message::Notice(n)).await;
                }
            }
            if out.send(Message::HttpItems(m.items(), Instant::now())).await.is_err() {
                break;
            }
        }
    })
}

/// A direct download's notice numbers (its times are unix seconds).
fn http_info(it: &torust::http::HttpItem, done: bool) -> NoticeInfo {
    let end = if done { it.completed_at.unwrap_or_else(torust::util::format::now_unix_secs) } else { torust::util::format::now_unix_secs() };
    NoticeInfo {
        bytes: Some(it.downloaded),
        total: it.total,
        secs: NoticeInfo::span_ms(it.added_at.saturating_mul(1000), end.saturating_mul(1000)),
        path: if done { it.path.clone().or_else(|| it.name.as_ref().map(|n| it.dir.join(n))) } else { None },
    }
}

/// A torrent's notice numbers: `prev` is the last snapshot's queue (the
/// finished item has already left the live one).
fn torrent_info(q: &Queue, id: &str, prev: &[QueueItem], done: bool) -> NoticeInfo {
    if !done {
        return q.items().iter().find(|i| i.id == id).map(|it| failed_info(it, torust::util::format::now_unix_ms())).unwrap_or_default();
    }
    let h = q.history().into_iter().find(|h| h.id == id);
    let added = prev.iter().find(|p| p.id == id).map(|p| p.added_at);
    NoticeInfo {
        bytes: h.as_ref().map(|h| h.size_bytes),
        secs: added.zip(h.as_ref().map(|h| h.completed_at)).and_then(|(a, c)| NoticeInfo::span_ms(a, c)),
        path: q.content_path(id),
        ..Default::default()
    }
}

pub fn http_subscription(h: &HttpHandle) -> iced::Subscription<Message> {
    iced::Subscription::run_with(h.clone(), http_events)
}

/// Links from argv, later launches (single-instance socket) and the OS.
fn link_events() -> impl Stream<Item = Message> {
    iced::stream::channel(16, async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
        let Some(mut rx) = crate::links::take_receiver() else { return };
        tokio::spawn(crate::links::serve());
        while let Some(posted) = rx.recv().await {
            let msg = match posted {
                crate::links::Posted::Links(batch) => Message::LinksOpened(batch),
                crate::links::Posted::Inbox(url, ack) => Message::InboxLink(url, ack),
            };
            if out.send(msg).await.is_err() {
                break;
            }
        }
    })
}

pub fn links_subscription() -> iced::Subscription<Message> {
    iced::Subscription::run(link_events)
}

fn integration() -> Integration {
    use torust::http::browser;
    let ext = crate::links::extension_dir();
    Integration {
        loaded: true,
        browsers: browser::ALL.iter().map(|b| (*b, browser::host_state(*b))).collect(),
        extension_ready: ext.as_ref().is_some_and(|d| d.join("chrome").join("background.js").is_file()),
        extension_dir: ext,
        extension_id: browser::chrome_extension_id(),
        inbox_live: torust::http::inbox::app_running(),
        exe: own_exe(),
    }
}

/// The path that starts this app: the .AppImage itself (the exe inside is
/// in a mount that changes every run), else the exe with symlinks resolved
/// (not on Windows, where that adds a \\?\ prefix).
fn own_exe() -> Option<PathBuf> {
    if let Some(a) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(a);
    }
    let p = std::env::current_exe().ok()?;
    Some(if cfg!(windows) { p } else { p.canonicalize().unwrap_or(p) })
}

/// What agents do through the local API, for the app to show or save.
static AGENT_EVENTS: LazyLock<(
    tokio::sync::mpsc::UnboundedSender<torust::daemon::agent::AgentEvent>,
    Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<torust::daemon::agent::AgentEvent>>>,
)> = LazyLock::new(|| {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (tx, Mutex::new(Some(rx)))
});

/// Start the local API for AI agents (`AgentApi::start`).
pub fn start_agent_api(queue: Queue, http: Arc<HttpManager>, prefs: &Prefs) -> Task<Message> {
    let (perms, dir, tx) = (prefs.agents, prefs.download_dir.clone(), AGENT_EVENTS.0.clone());
    Task::future(async move {
        let r = torust::daemon::agent::AgentApi::start(queue, http, perms, dir, tx).await;
        Message::AgentApi(r.map_err(|e| format!("{e:#}")))
    })
}

fn agent_events() -> impl Stream<Item = Message> {
    iced::stream::channel(16, async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
        let Some(mut rx) = AGENT_EVENTS.1.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        while let Some(ev) = rx.recv().await {
            if out.send(Message::AgentEvent(ev)).await.is_err() {
                return;
            }
        }
    })
}

pub fn agent_subscription() -> iced::Subscription<Message> {
    iced::Subscription::run(agent_events)
}

fn http_op(m: &Arc<HttpManager>, op: HttpOp) -> Option<Message> {
    match op {
        HttpOp::Add(req) => {
            let name = crate::links::display_safe(&crate::links::url_name(&req.url));
            let result = match m.add(req) {
                Ok(_) => AddResult::Added,
                Err(e) => AddResult::Error(e.to_string()),
            };
            return Some(Message::Added { name, result });
        }
        HttpOp::Pause(id) => {
            m.pause(&id);
        }
        HttpOp::Resume(id) => {
            m.resume(&id);
        }
        HttpOp::Retry(id) => {
            m.retry(&id);
        }
        HttpOp::Cancel(id) => {
            m.cancel(&id);
        }
        HttpOp::Remove { id, delete_files } => {
            m.remove(&id, delete_files);
        }
        HttpOp::Configure { connections, speed_limit, dir } => {
            m.set_connections(connections);
            m.set_speed_limit(speed_limit);
            m.set_download_dir(dir);
        }
        HttpOp::Refresh { id, url } => {
            return Some(match m.replace_url(&id, &url) {
                Ok(()) => Message::Toast(torust::i18n::tr("New link set. It continues where it stopped if the file is the same").into(), false),
                Err(e) => Message::Toast(torust::i18n::trf("Link not changed: {e}", &[&e]), true),
            });
        }
    }
    None
}

/// macOS: shutting down goes through System Events, which needs the user's
/// one-time Automation consent for torust.
#[cfg(target_os = "macos")]
const MAC_SHUTDOWN: &str = "tell application \"System Events\" to shut down";
/// A harmless System Events call: asks for that consent while the user is
/// in Settings, not at the end of an unattended download.
#[cfg(target_os = "macos")]
const MAC_CONSENT_PROBE: &str = "tell application \"System Events\" to count processes";

/// Run a command to its end; Err says why it failed.
#[cfg(not(target_os = "windows"))]
fn run_cmd(prog: &str, args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new(prog).args(args).output().map_err(|e| format!("{prog}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() { format!("{prog} exited with {}", out.status) } else { err })
}

/// Sleep without hibernating: rundll32 does not pass SetSuspendState's
/// three BOOLEANs, so it hibernated wherever hibernation is on.
#[cfg(target_os = "windows")]
fn windows_sleep() -> Result<(), String> {
    #[link(name = "powrprof")]
    extern "system" {
        fn SetSuspendState(hibernate: u8, force: u8, wakeup_events_disabled: u8) -> u8;
    }
    // SAFETY: a plain Win32 call taking three BOOLEANs by value.
    if unsafe { SetSuspendState(0, 0, 0) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

/// Sleep or shut the computer down; waits for the command so a failure can
/// be reported.
pub fn system_action(a: FinishAction) -> Result<(), String> {
    match a {
        FinishAction::None | FinishAction::Quit => Ok(()),
        #[cfg(target_os = "macos")]
        FinishAction::Sleep => run_cmd("pmset", &["sleepnow"]),
        #[cfg(target_os = "macos")]
        FinishAction::Shutdown => run_cmd("osascript", &["-e", MAC_SHUTDOWN]),
        #[cfg(target_os = "windows")]
        FinishAction::Sleep => windows_sleep(),
        #[cfg(target_os = "windows")]
        FinishAction::Shutdown => std::process::Command::new("shutdown")
            .args(["/s", "/t", "0"])
            .status()
            .map_err(|e| e.to_string())
            .and_then(|s| if s.success() { Ok(()) } else { Err(torust::i18n::trf("shutdown exited with {s}", &[&s])) }),
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        FinishAction::Sleep => run_cmd("systemctl", &["suspend"]),
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        FinishAction::Shutdown => run_cmd("systemctl", &["poweroff"]),
    }
}

/// The user picked an action that needs a permission first: ask now, while
/// they are there (macOS Automation consent for Shut down). Err = refused.
pub fn prepare_system_action(a: FinishAction) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if a == FinishAction::Shutdown {
        return run_cmd("osascript", &["-e", MAC_CONSENT_PROBE]);
    }
    let _ = a;
    Ok(())
}

/// `at` is taken before reading, so a snapshot whose `at` is later than an
/// effect's completion is known to include that effect.
pub fn snapshot(q: &Queue) -> Snapshot {
    let at = Instant::now();
    Snapshot { items: q.items(), seeds: q.seeds(), history: q.history(), net: q.network_status(), bw: Some(SpeedState { status: q.bandwidth_status(), torrents: q.all_torrent_limits() }), at }
}

/// Queue events -> snapshots. Bursts are coalesced (one snapshot per ~120ms)
/// so a busy engine never floods the UI; the engine itself ticks every second.
pub fn queue_events(h: &QueueHandle) -> impl Stream<Item = Message> + use<> {
    let q = h.0.clone();
    let early = h.1.lock().unwrap_or_else(|e| e.into_inner()).take();
    iced::stream::channel(32, async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
        use tokio::sync::broadcast::error::{RecvError, TryRecvError};
        let mut rx = early.unwrap_or_else(|| q.subscribe());
        let first = snapshot(&q);
        let mut prev = first.items.clone();
        let _ = out.send(Message::Snapshot(Box::new(first))).await;
        // ids already announced in this burst (so a lag diff does not repeat them)
        let mut seen: Vec<String> = Vec::new();
        let notice = |ev: QueueEvent, seen: &mut Vec<String>, prev: &[QueueItem]| match ev {
            QueueEvent::Completed { id, name } => {
                let info = torrent_info(&q, &id, prev, true);
                seen.push(id);
                Some(Message::Notice(Notice::Completed { name, small: false, info }))
            }
            QueueEvent::Failed { id, name, error } => {
                let info = torrent_info(&q, &id, prev, false);
                seen.push(id);
                Some(Message::Notice(Notice::Failed { name, error, small: false, info }))
            }
            QueueEvent::Changed => None,
        };
        loop {
            let mut lagged = false;
            match rx.recv().await {
                Ok(ev) => {
                    if let Some(m) = notice(ev, &mut seen, &prev) {
                        let _ = out.send(m).await;
                    }
                }
                Err(RecvError::Lagged(_)) => lagged = true,
                Err(RecvError::Closed) => break,
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
            loop {
                match rx.try_recv() {
                    Ok(ev) => {
                        if let Some(m) = notice(ev, &mut seen, &prev) {
                            let _ = out.send(m).await;
                        }
                    }
                    Err(TryRecvError::Lagged(_)) => lagged = true,
                    Err(_) => break,
                }
            }
            let snap = snapshot(&q);
            if lagged {
                // Dropped events: recover Completed / Failed from the status change.
                for n in missed_notices(&prev, &snap, &seen, |id| q.content_path(id)) {
                    let _ = out.send(Message::Notice(n)).await;
                }
            }
            seen.clear();
            prev = snap.items.clone();
            if out.send(Message::Snapshot(Box::new(snap))).await.is_err() {
                break;
            }
        }
    })
}

/// Streaming search; dropping the task drops the receiver, which cancels
/// every source still running.
pub fn search(generation: u64, query: String, demo: bool) -> Task<Message> {
    if demo {
        let rows = crate::demo::search(&query);
        return Task::batch([
            Task::done(Message::Search(generation, SearchUpdate::Results(rows))),
            Task::done(Message::Search(generation, SearchUpdate::Finished)),
        ]);
    }
    let rx = torust::sources::search_all(query, None, SEARCH_TIMEOUT);
    let stream = iced::futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) });
    Task::run(stream, move |e| {
        let upd = match e {
            torust::sources::SearchEvent::Results { results, .. } => SearchUpdate::Results(results),
            torust::sources::SearchEvent::Done(r) => SearchUpdate::Done(r),
            torust::sources::SearchEvent::Finished => SearchUpdate::Finished,
        };
        Message::Search(generation, upd)
    })
}

fn outcome(name: String, o: AddOutcome) -> Message {
    let result = match o {
        AddOutcome::Added => AddResult::Added,
        AddOutcome::Duplicate => AddResult::Duplicate,
        AddOutcome::Invalid => AddResult::Invalid,
    };
    Message::Added { name, result }
}

fn loaded(info: torust::sources::torrent_file::TorrentFileInfo) -> LoadedTorrent {
    let p = info.parsed;
    LoadedTorrent {
        name: p.name.clone().filter(|n| *n != p.info_hash).unwrap_or_default(),
        info_hash: p.info_hash,
        magnet: p.magnet,
        bytes: info.bytes,
        size: info.size_bytes,
        private: info.private,
    }
}

async fn add_loaded(q: Queue, t: LoadedTorrent, source: Option<String>, dir: PathBuf, seed_time_ms: Option<u64>) -> Message {
    let label = if t.name.is_empty() { t.info_hash.clone() } else { t.name.clone() };
    let input = AddInput {
        id: t.info_hash,
        name: t.name,
        magnet: t.magnet,
        torrent_bytes: (!t.bytes.is_empty()).then_some(t.bytes),
        source,
        size_bytes: (t.size > 0).then_some(t.size),
        seed_time_ms,
        private: Some(t.private),
    };
    outcome(label, q.add(input, dir).await)
}

/// How long the picker waits for a file list before offering "Add without choosing".
pub const PICKER_SLOW: Duration = Duration::from_secs(15);

fn read_torrent_file(path: PathBuf) -> impl Future<Output = Result<torust::sources::torrent_file::TorrentFileInfo, String>> {
    async move {
        let shown = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let res = tokio::task::spawn_blocking(move || torust::sources::torrent_file::magnet_from_torrent_file(&path)).await.ok().flatten();
        res.ok_or_else(|| torust::i18n::trf("Not a readable .torrent: {shown}", &[&shown]))
    }
}

/// A preview failure in the picker's words.
pub fn preview_error(e: torust::engine::PreviewError) -> String {
    use torust::engine::PreviewError as E;
    let secs = torust::engine::PREVIEW_TIMEOUT.as_secs();
    match e {
        E::Timeout => torust::i18n::trf("No peer sent the file list in {secs} seconds. The torrent may have no seeds right now.", &[&secs]),
        E::Offline => torust::i18n::tr("The torrent network is offline. If torust is bound to a VPN, check that it is connected.").into(),
        E::Cancelled => torust::i18n::tr("Cancelled").into(),
        E::Invalid(m) | E::Failed(m) => {
            let mut c = m.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c).collect(),
                None => torust::i18n::tr("Could not read the torrent").into(),
            }
        }
    }
}

/// The file list for the picker. Dropping the future (abort) stops it.
async fn preview(q: Queue, source: PickSource) -> Result<TorrentPreview, String> {
    use torust::engine::PreviewSource;
    let src = match source {
        PickSource::Magnet(m) => PreviewSource::Text(m.magnet),
        PickSource::Link(u) => PreviewSource::Link(u),
        PickSource::File(p) => PreviewSource::Bytes(read_torrent_file(p).await?.bytes),
        PickSource::Result(r) if !r.magnet.is_empty() => PreviewSource::Text(r.magnet),
        PickSource::Result(r) => match r.link {
            Some(l) => PreviewSource::Link(l),
            None => return Err(torust::i18n::tr("This result has no magnet or .torrent link").into()),
        },
    };
    let token = tokio_util::sync::CancellationToken::new();
    q.preview(src, torust::engine::PREVIEW_TIMEOUT, token).await.map_err(preview_error)
}

/// Add every file of a torrent without a picker.
async fn add_direct(q: Queue, source: PickSource, dir: PathBuf, seed_time_ms: Option<u64>) -> Message {
    let label = source.label();
    match source {
        PickSource::Magnet(m) => {
            let name = m.name.clone().filter(|n| *n != m.info_hash).unwrap_or_default();
            let input = AddInput { id: m.info_hash, name, magnet: m.magnet, seed_time_ms, ..Default::default() };
            outcome(label, q.add(input, dir).await)
        }
        PickSource::File(p) => match read_torrent_file(p).await {
            Ok(info) => add_loaded(q, loaded(info), None, dir, seed_time_ms).await,
            Err(e) => Message::Added { name: label, result: AddResult::Error(e) },
        },
        PickSource::Link(u) => match torust::sources::torrent_file::read_torrent_link(&u).await {
            Ok(info) => add_loaded(q, loaded(info), None, dir, seed_time_ms).await,
            Err(e) => Message::Added { name: label, result: AddResult::Error(torust::i18n::trf("Link failed: {}", &[&(torust::sources::net::error_message(&e))])) },
        },
        PickSource::Result(r) => {
            let name = r.name.clone();
            if r.magnet.is_empty() {
                let Some(link) = r.link.clone() else {
                    return Message::Added { name, result: AddResult::Invalid };
                };
                return match torust::sources::torrent_file::read_torrent_link(&link).await {
                    Ok(info) => {
                        let mut t = loaded(info);
                        if t.name.is_empty() {
                            t.name = name;
                        }
                        add_loaded(q, t, Some(r.source.clone()), dir, seed_time_ms).await
                    }
                    Err(e) => Message::Added { name, result: AddResult::Error(torust::sources::net::error_message(&e)) },
                };
            }
            let input = AddInput {
                id: if r.info_hash.starts_with(LINK_KEY) { String::new() } else { r.info_hash.clone() },
                name: r.name.clone(),
                magnet: r.magnet.clone(),
                torrent_bytes: None,
                source: Some(r.source.clone()),
                size_bytes: (r.size_bytes > 0).then_some(r.size_bytes),
                seed_time_ms,
                private: None,
            };
            outcome(name, q.add(input, dir).await)
        }
    }
}

/// Bytes free / total on the volume holding `path` (nearest existing ancestor).
#[cfg(unix)]
pub fn disk_free(path: &Path) -> Option<(u64, u64)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let mut p = path.to_path_buf();
    while !p.exists() {
        p = p.parent()?.to_path_buf();
    }
    let c = CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: c is a valid NUL-terminated path and st a writable statvfs.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = st.f_frsize as u64;
    #[allow(clippy::unnecessary_cast)]
    Some((st.f_bavail as u64 * frsize, st.f_blocks as u64 * frsize))
}

#[cfg(not(unix))]
pub fn disk_free(_: &Path) -> Option<(u64, u64)> {
    None
}

pub(crate) fn open_path(p: PathBuf) {
    let mut target = p;
    while !target.exists() {
        match target.parent() {
            Some(parent) => target = parent.to_path_buf(),
            None => return,
        }
    }
    let _ = open::that_detached(target);
}

/// Select `p` in the file manager (Finder, Explorer; on Linux the
/// FileManager1 D-Bus service, else its folder opens). A path that is gone
/// opens its nearest folder that still exists.
pub(crate) fn reveal_path(p: PathBuf) {
    if !p.exists() {
        return open_path(p);
    }
    #[cfg(target_os = "macos")]
    let shown = std::process::Command::new("/usr/bin/open").arg("-R").arg(&p).status().is_ok_and(|s| s.success());
    #[cfg(windows)]
    let shown = {
        use std::os::windows::process::CommandExt;
        // explorer wants `/select,"C:\path"` as one argument, quotes inside
        let arg = format!("/select,\"{}\"", p.display());
        // explorer exits 1 even when it worked
        std::process::Command::new("explorer.exe").raw_arg(arg).spawn().is_ok()
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let shown = std::process::Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--reply-timeout=3000",
            "--dest=org.freedesktop.FileManager1",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
        ])
        .arg(format!("array:string:{}", file_uri(&p)))
        .arg("string:")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !shown {
        open_path(p.parent().map(Path::to_path_buf).unwrap_or(p));
    }
}

/// `file://` URI of an absolute path, every byte but unreserved ones and
/// `/` percent-encoded (so a comma can't split dbus-send's array either).
#[cfg(all(unix, not(target_os = "macos")))]
fn file_uri(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

struct Lane {
    next: u64,
    done: tokio::sync::watch::Sender<u64>,
}

static LANES: LazyLock<Mutex<HashMap<String, Lane>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Per-torrent ordering for engine calls. The ticket is taken now (in update
/// order); the future runs only after every earlier call for `key` finished,
/// so Pause then Resume can never interleave inside the Queue.
pub fn in_lane<T>(key: String, fut: impl Future<Output = T>) -> impl Future<Output = T> {
    let (n, mut rx) = {
        let mut m = LANES.lock().unwrap_or_else(|e| e.into_inner());
        let lane = m.entry(key.clone()).or_insert_with(|| Lane { next: 0, done: tokio::sync::watch::channel(0).0 });
        let n = lane.next;
        lane.next += 1;
        (n, lane.done.subscribe())
    };
    async move {
        let _ = rx.wait_for(|d| *d >= n).await;
        let _turn = Turn { key, n };
        fut.await
    }
}

/// Passes the lane on when the call ends (or is dropped mid-way).
struct Turn {
    key: String,
    n: u64,
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut m = LANES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(l) = m.get_mut(&self.key) {
            l.done.send_replace(self.n + 1);
            if l.next == self.n + 1 {
                m.remove(&self.key);
            }
        }
    }
}

/// Saves run one at a time and a save older than the last one written is
/// skipped, so parallel saves never race on the temp file or go back in time.
static SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SAVE_LOCK: Mutex<u64> = Mutex::new(0);

pub fn save_in_order<E>(seq: u64, lock: &Mutex<u64>, write: impl FnOnce() -> Result<(), E>) -> Result<(), E> {
    let mut last = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *last >= seq {
        return Ok(());
    }
    write()?;
    *last = seq;
    Ok(())
}

/// Run one effect. `queue` is None while the engine starts, after it failed,
/// or in demo mode.
pub fn run(effect: Effect, queue: Option<Queue>, http: Option<Arc<HttpManager>>, prefs: &Prefs, state: &EngineState) -> Task<Message> {
    let prefs = prefs.clone();
    let demo = *state == EngineState::Demo;
    let failed = match state {
        EngineState::Failed(e) => Some(e.clone()),
        _ => None,
    };
    let engine = |f: fn(Queue, String) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>, id: String| match queue.clone() {
        Some(q) => {
            let key = id.clone();
            Task::future(in_lane(key, async move {
                f(q, id.clone()).await;
                Message::EngineDone(id, Instant::now())
            }))
        }
        None if failed.is_some() => not_ready(false, failed.as_deref()),
        None => Task::none(),
    };
    match effect {
        Effect::Pause(id) => engine(|q, id| Box::pin(async move { q.pause(&id).await }), id),
        Effect::Resume(id) => engine(|q, id| Box::pin(async move { q.resume(&id).await }), id),
        Effect::Retry(id) => engine(|q, id| Box::pin(async move { q.retry(&id).await }), id),
        Effect::ToggleSeed(id) => engine(|q, id| Box::pin(async move { q.toggle_seeding(&id).await }), id),
        Effect::StartSeed(id) => engine(|q, id| Box::pin(async move { q.start_seeding(&id).await }), id),
        Effect::RemoveHistory(id) => engine(|q, id| Box::pin(async move { q.remove_history(&id) }), id),
        Effect::ClearHistory => engine(|q, _| Box::pin(async move { q.clear_history() }), String::new()),
        Effect::Remove { id, delete_files } => match queue {
            Some(q) => Task::future(in_lane(id.clone(), async move {
                q.remove(&id, delete_files).await;
                Message::EngineDone(id, Instant::now())
            })),
            None if failed.is_some() => not_ready(false, failed.as_deref()),
            None => Task::none(),
        },
        Effect::Search { generation, query } => search(generation, query, demo),
        Effect::Preview { gen, source } => {
            if demo {
                return Task::done(Message::PickerResolved(gen, Ok(Box::new(crate::demo::preview()))));
            }
            let Some(q) = queue else {
                return Task::done(Message::PickerResolved(gen, Err(not_ready_text(false, failed.as_deref()))));
            };
            Task::future(async move { Message::PickerResolved(gen, preview(q, source).await.map(Box::new)) })
        }
        // The app shell aborts the running preview; nothing to do here.
        Effect::CancelPreview => Task::none(),
        Effect::PickerSlowLater(gen) => Task::future(async move {
            tokio::time::sleep(PICKER_SLOW).await;
            Message::PickerSlow(gen)
        }),
        Effect::PickDirFor { gen, start } => Task::future(async move {
            let mut d = rfd::AsyncFileDialog::new().set_title(torust::i18n::tr("Save the download in"));
            if start.is_dir() {
                d = d.set_directory(&start);
            }
            let f = d.pick_folder().await;
            Message::PickerDirPicked(gen, f.map(|h| h.path().to_path_buf()))
        }),
        Effect::CheckDirFor { gen, dir } => {
            if demo {
                let free = crate::demo::DISK;
                return Task::done(Message::PickerDirChecked(gen, dir.clone(), Ok(dir), Some(free)));
            }
            let asked = dir.clone();
            Task::future(async move {
                let r = tokio::task::spawn_blocking(move || {
                    let r = torust::config::check_dir(&dir.to_string_lossy());
                    let disk = r.as_ref().ok().and_then(|d| disk_free(d));
                    (r, disk)
                })
                .await;
                match r {
                    Ok((r, disk)) => Message::PickerDirChecked(gen, asked, r, disk),
                    Err(e) => Message::PickerDirChecked(gen, asked, Err(e.to_string()), None),
                }
            })
        }
        Effect::AddPicked { preview, source, dir, only_files } => {
            let Some(q) = queue else { return not_ready(demo, failed.as_deref()) };
            let p = *preview;
            let label = if p.name.is_empty() { p.info_hash.clone() } else { p.name.clone() };
            let total: u64 = match &only_files {
                Some(ids) => p.files.iter().filter(|f| ids.contains(&f.index)).map(|f| f.size).sum(),
                None => p.total_bytes,
            };
            let input = AddInput {
                id: p.info_hash,
                name: p.name,
                magnet: p.magnet,
                torrent_bytes: (!p.torrent_bytes.is_empty()).then_some(p.torrent_bytes),
                source,
                size_bytes: (total > 0).then_some(total),
                seed_time_ms: prefs.seed_time_ms,
                private: Some(p.private),
            };
            Task::future(async move { outcome(label, q.add_selected(input, dir, only_files).await) })
        }
        Effect::AddDirect { source, dir } => {
            let Some(q) = queue else { return not_ready(demo, failed.as_deref()) };
            Task::future(add_direct(q, source, dir, prefs.seed_time_ms))
        }
        Effect::ReadClipboard => iced::clipboard::read().map(Message::Pasted),
        Effect::WriteClipboard(s) => iced::clipboard::write(s),
        Effect::OpenPath(p) => Task::future(async move {
            let _ = tokio::task::spawn_blocking(move || open_path(p)).await;
            Message::Noop
        }),
        Effect::PickTorrent => Task::future(async move {
            let f = rfd::AsyncFileDialog::new().add_filter("Torrent", &["torrent"]).set_title(torust::i18n::tr("Add a .torrent")).pick_file().await;
            match f {
                Some(h) => Message::FileDropped(h.path().to_path_buf()),
                None => Message::Noop,
            }
        }),
        Effect::PickDir => {
            let start = prefs.download_dir.clone();
            Task::future(async move {
                let mut d = rfd::AsyncFileDialog::new().set_title(torust::i18n::tr("Download folder"));
                if start.is_dir() {
                    d = d.set_directory(&start);
                }
                let f = d.pick_folder().await;
                Message::DirPicked(f.map(|h| h.path().to_path_buf()))
            })
        }
        Effect::ApplyDir(p) => {
            if demo {
                return Task::done(Message::DirApplied(Ok(torust::config::normalize_dir(&p.to_string_lossy()))));
            }
            Task::future(async move {
                let r = tokio::task::spawn_blocking(move || torust::config::check_dir(&p.to_string_lossy())).await;
                Message::DirApplied(r.unwrap_or_else(|e| Err(e.to_string())))
            })
        }
        Effect::CheckWritable(p) => {
            if demo {
                return Task::none();
            }
            Task::future(async move {
                let r = tokio::task::spawn_blocking(move || torust::config::check_dir(&p.to_string_lossy())).await;
                Message::DirWritable(r.unwrap_or_else(|e| Err(e.to_string())))
            })
        }
        Effect::SavePrefs(p) => {
            if demo {
                return Task::none();
            }
            let seq = SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Task::future(async move {
                let r = tokio::task::spawn_blocking(move || {
                    save_in_order(seq, &SAVE_LOCK, || crate::prefs::save(&p)).map_err(|e| format!("{e:#}"))
                })
                .await;
                Message::Saved(r.unwrap_or_else(|e| Err(e.to_string())))
            })
        }
        Effect::SetTrackers(t) => {
            if let Some(q) = queue {
                q.set_trackers(t);
            }
            Task::none()
        }
        Effect::ApplyTransfer { old, new } => match queue {
            Some(q) => Task::future(async move {
                q.set_bandwidth(new.bandwidth);
                q.set_seed_ratio(new.seed_ratio);
                let mut r = Ok(q.network_status());
                if old.upnp != new.upnp {
                    r = q.set_upnp(new.upnp).await;
                }
                if r.is_ok() && old.peer_port != new.peer_port {
                    let patch = NetworkOptions { peer_port: Some(new.peer_port.unwrap_or(0)), ..Default::default() };
                    r = q.reconfigure_network(patch).await;
                }
                Message::TransferApplied(r)
            }),
            None => Task::none(),
        },
        Effect::SetTorrentLimits { id, limits } => match queue {
            Some(q) => Task::future(in_lane(id.clone(), async move {
                q.set_torrent_limits(&id, limits);
                Message::EngineDone(id, Instant::now())
            })),
            None => Task::none(),
        },
        Effect::FileProgress(id) => {
            if demo {
                let list = crate::demo::files(&id);
                return Task::done(Message::Files(id, list));
            }
            let Some(q) = queue else { return Task::none() };
            Task::future(async move {
                let ask = id.clone();
                // may read the cached .torrent the first time
                let list = tokio::task::spawn_blocking(move || q.file_progress(&ask)).await.ok().flatten();
                Message::Files(id, list)
            })
        }
        Effect::SetAltSpeed(on) => {
            if let Some(q) = queue {
                q.set_alt_speed(on);
            }
            Task::none()
        }
        Effect::Recheck(id) => engine(|q, id| Box::pin(async move {
            q.force_recheck(&id).await;
        }), id),
        // The app shell runs it (it may close the window first).
        Effect::Finish(_) => Task::none(),
        Effect::PrepareFinish(a) if !demo => Task::future(async move {
            match tokio::task::spawn_blocking(move || prepare_system_action(a)).await {
                Ok(Err(e)) => Message::Toast(
                    torust::i18n::trf("macOS did not let torust shut down the computer ({e}). Allow it in System Settings, Privacy & Security, Automation", &[&e]),
                    true,
                ),
                _ => Message::Noop,
            }
        }),
        Effect::PrepareFinish(_) => Task::none(),
        Effect::ApplyNetwork(iface) => match queue {
            Some(q) => Task::future(async move {
                let patch = NetworkOptions { interface: Some(iface.unwrap_or_default()), ..Default::default() };
                Message::NetApplied(q.reconfigure_network(patch).await)
            }),
            None => Task::none(),
        },
        Effect::DismissLater(id) => Task::future(async move {
            tokio::time::sleep(Duration::from_millis(TOAST_MS)).await;
            Message::DismissToast(id)
        }),
        Effect::CheckDisk(p) => {
            if demo {
                return Task::none();
            }
            Task::future(async move { Message::DiskFree(tokio::task::spawn_blocking(move || disk_free(&p)).await.ok().flatten()) })
        }
        Effect::Http(op) => match http {
            Some(m) => http_op(&m, op).map(Task::done).unwrap_or_else(Task::none),
            None if demo => not_ready(true, None),
            None if matches!(op, HttpOp::Add(_)) => {
                Task::done(Message::Toast(torust::i18n::tr("Direct downloads are still starting, try again in a moment").into(), true))
            }
            None => Task::none(),
        },
        Effect::LoadIntegration => Task::future(async move {
            match tokio::task::spawn_blocking(integration).await {
                Ok(i) => Message::IntegrationLoaded(i),
                Err(_) => Message::Noop,
            }
        }),
        Effect::InstallBrowsers(list) => {
            if demo {
                return Task::done(Message::BrowserDone(Err(torust::i18n::tr("Demo mode: nothing is installed").into())));
            }
            Task::future(async move {
                let r = tokio::task::spawn_blocking(move || torust::http::browser::install(&list).map_err(|e| format!("Install failed: {e:#}")))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                Message::BrowserDone(r.map(|_| torust::i18n::tr("Browser connection installed. Restart the browser if the extension was open").into()))
            })
        }
        Effect::UninstallBrowsers(list) => {
            if demo {
                return Task::done(Message::BrowserDone(Err(torust::i18n::tr("Demo mode: nothing is removed").into())));
            }
            Task::future(async move {
                let r = tokio::task::spawn_blocking(move || torust::http::browser::uninstall(&list)).await;
                Message::BrowserDone(r.map(|_| torust::i18n::tr("Browser connection removed").to_string()).map_err(|e| e.to_string()))
            })
        }
        Effect::RegisterHandlers => {
            if demo {
                return Task::done(Message::HandlersDone(Err(torust::i18n::tr("Demo mode: nothing is registered").into())));
            }
            Task::future(async move {
                let r = tokio::task::spawn_blocking(crate::links::register_handlers).await.unwrap_or_else(|e| Err(e.to_string()));
                Message::HandlersDone(r)
            })
        }
        Effect::InboxDone(ack) => {
            ack.done();
            Task::none()
        }
        Effect::Raise => show_window(),
        Effect::Notify { title, body, sound, open } => {
            if !demo {
                crate::shell::notify::send(title, body, sound, open);
            }
            Task::none()
        }
        Effect::Autostart { on, minimized } => {
            if demo {
                return Task::none();
            }
            Task::future(async move {
                let r = tokio::task::spawn_blocking(move || crate::shell::autostart::apply(on, minimized)).await.unwrap_or_else(|e| Err(e.to_string()));
                Message::AutostartDone(r)
            })
        }
    }
}

/// Show the window (hidden to the tray, or minimized) and focus it.
pub fn show_window<T: Send + 'static>() -> Task<T> {
    iced::window::latest().and_then(|id| {
        Task::batch([iced::window::set_mode(id, iced::window::Mode::Windowed), iced::window::minimize(id, false), iced::window::gain_focus(id)])
    })
}

/// Hide the window to the tray.
pub fn hide_window<T: Send + 'static>() -> Task<T> {
    iced::window::latest().and_then(|id| iced::window::set_mode(id, iced::window::Mode::Hidden))
}

/// Whether this desktop has a tray (Linux asks D-Bus, off the UI thread).
pub fn probe_tray() -> Task<Message> {
    if !cfg!(target_os = "linux") {
        return Task::done(Message::TrayHost(true));
    }
    Task::future(async {
        let probe = tokio::task::spawn_blocking(crate::shell::tray::host_available);
        let ok = matches!(tokio::time::timeout(Duration::from_secs(3), probe).await, Ok(Ok(true)));
        Message::TrayHost(ok)
    })
}

/// Tray menu and icon clicks.
fn tray_events() -> impl Stream<Item = Message> {
    iced::stream::channel(16, async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
        use iced::futures::StreamExt;
        let Some(mut rx) = crate::shell::tray::take_receiver() else { return };
        while let Some(a) = rx.next().await {
            if out.send(Message::Tray(a)).await.is_err() {
                break;
            }
        }
    })
}

pub fn tray_subscription() -> iced::Subscription<Message> {
    iced::Subscription::run(tray_events)
}

fn not_ready(demo: bool, failed: Option<&str>) -> Task<Message> {
    Task::done(Message::Toast(not_ready_text(demo, failed), !demo))
}

pub fn not_ready_text(demo: bool, failed: Option<&str>) -> String {
    match (demo, failed) {
        (true, _) => torust::i18n::tr("Demo mode: nothing is downloaded").into(),
        (false, Some(e)) => torust::i18n::trf("Download engine failed to start: {e}. Restart the app to try again", &[&e]),
        (false, None) => torust::i18n::tr("The download engine is still starting, try again in a moment").into(),
    }
}

/// Snapshot stream as a subscription (one per process).
pub fn subscription(h: &QueueHandle) -> iced::Subscription<Message> {
    iced::Subscription::run_with(h.clone(), queue_events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn file_uris_escape_what_dbus_send_would_split() {
        assert_eq!(file_uri(Path::new("/d/Big Buck, Bunny/ä.mkv")), "file:///d/Big%20Buck%2C%20Bunny/%C3%A4.mkv");
    }

    #[test]
    fn executor_runs_on_the_early_runtime() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let early = rt.handle().id();
        *EARLY_RUNTIME.lock().unwrap() = Some(rt);
        let ex = <Executor as iced::Executor>::new().unwrap();
        assert!(EARLY_RUNTIME.lock().unwrap().is_none(), "taken once");
        assert_eq!(iced::Executor::block_on(&ex, async { tokio::runtime::Handle::current().id() }), early);
        // Nothing left: a fresh runtime, as iced's default executor makes.
        let other = <Executor as iced::Executor>::new().unwrap();
        assert_ne!(other.0.handle().id(), early);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lane_runs_calls_for_one_id_in_order() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (l1, l2, l3) = (log.clone(), log.clone(), log.clone());
        // Created in order Pause, Resume; polled in reverse.
        let pause = in_lane("lane-test".into(), async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            l1.lock().unwrap().push("pause");
        });
        let resume = in_lane("lane-test".into(), async move { l2.lock().unwrap().push("resume") });
        let other = in_lane("lane-other".into(), async move { l3.lock().unwrap().push("other") });
        let r = tokio::spawn(resume);
        let o = tokio::spawn(other);
        tokio::time::sleep(Duration::from_millis(5)).await;
        let p = tokio::spawn(pause);
        r.await.unwrap();
        p.await.unwrap();
        o.await.unwrap();
        let log = log.lock().unwrap().clone();
        // another id is not held back; the same id keeps creation order
        assert_eq!(log, vec!["other", "pause", "resume"]);
        assert!(!LANES.lock().unwrap().contains_key("lane-test"));
    }

    #[test]
    fn saves_are_serialized_and_never_go_back() {
        let lock = Mutex::new(0);
        let mut written = Vec::new();
        save_in_order::<()>(2, &lock, || {
            written.push(2);
            Ok(())
        })
        .unwrap();
        // an older save finishing later is dropped
        save_in_order::<()>(1, &lock, || {
            written.push(1);
            Ok(())
        })
        .unwrap();
        save_in_order::<()>(3, &lock, || {
            written.push(3);
            Ok(())
        })
        .unwrap();
        assert_eq!(written, vec![2, 3]);
        // a failed write does not mark the sequence as written
        assert!(save_in_order(4, &lock, || Err("disk full")).is_err());
        assert_eq!(*lock.lock().unwrap(), 3);
    }

    #[test]
    fn failed_engine_says_so() {
        assert!(not_ready_text(false, Some("port in use")).contains("failed to start: port in use"));
        assert!(not_ready_text(false, None).contains("still starting"));
        assert!(not_ready_text(true, Some("x")).starts_with("Demo mode"));
    }
}
