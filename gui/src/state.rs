//! App state and the pure update function. No I/O here: `update` mutates the
//! state and returns `Effect`s that `main.rs` turns into engine calls. That
//! keeps everything below unit-testable without a running Queue.
use crate::links::Link;
use crate::prefs::{Form, Prefs};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use torust::sources::magnet::{self, ParsedMagnet};
use torust::http::browser::{Browser, HostState};
use torust::http::{DownloadRequest, HttpItem, HttpStatus};
use torust::sources::SourceReport;
use torust::types::*;

/// Speed samples kept per torrent (1/s -> one hour).
pub const SAMPLE_CAP: usize = 3600;
pub const TOAST_MS: u64 = 4000;
pub const RECENT_CAP: usize = 8;
/// Eased progress closer than this to the real value snaps to it (and stops
/// the frame ticks).
const EASE_SNAP: f32 = 0.002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Search,
    Downloads,
    Seeding,
    History,
    Integration,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlFilter {
    All,
    Active,
    Queued,
    Paused,
    Failed,
}

impl DlFilter {
    pub const ALL: [DlFilter; 5] = [Self::All, Self::Active, Self::Queued, Self::Paused, Self::Failed];
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Active => "Active",
            Self::Queued => "Queued",
            Self::Paused => "Paused",
            Self::Failed => "Failed",
        }
    }
    pub fn matches(self, s: DownloadStatus) -> bool {
        match self {
            Self::All => true,
            Self::Active => s == DownloadStatus::Downloading,
            Self::Queued => s == DownloadStatus::Queued,
            Self::Paused => s == DownloadStatus::Paused,
            Self::Failed => s == DownloadStatus::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspTab {
    Files,
    Peers,
    Trackers,
    Speed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphRange {
    M1,
    M10,
    H1,
}

impl GraphRange {
    pub fn samples(self) -> usize {
        match self {
            Self::M1 => 60,
            Self::M10 => 600,
            Self::H1 => 3600,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::M1 => "1m",
            Self::M10 => "10m",
            Self::H1 => "1h",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Seeders,
    Leechers,
    Age,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceStatus {
    Pending,
    Ok(usize),
    Offline(String),
}

#[derive(Debug, Clone)]
pub struct SourceInfo {
    pub id: String,
    pub label: String,
    pub groups: Vec<SourceGroup>,
}

#[derive(Debug, Clone)]
pub struct SourceState {
    pub id: String,
    pub label: String,
    pub status: SourceStatus,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub items: Vec<QueueItem>,
    pub seeds: Vec<SeedItem>,
    pub history: Vec<HistoryItem>,
    pub net: NetworkStatus,
    pub at: Instant,
}

#[derive(Debug, Clone)]
pub enum SearchUpdate {
    Results(Vec<TorrentResult>),
    Done(SourceReport),
    Finished,
}

#[derive(Debug, Clone)]
pub enum Notice {
    Completed { name: String },
    Failed { name: String, error: String },
}

/// A .torrent read from disk / a link, ready for `Queue::add`.
#[derive(Debug, Clone)]
pub struct LoadedTorrent {
    pub info_hash: String,
    pub name: String,
    pub magnet: String,
    pub bytes: Vec<u8>,
    pub size: u64,
    pub private: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddResult {
    Added,
    Duplicate,
    Invalid,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmKind {
    /// Remove a download / seed (optionally with its files).
    Remove,
    ClearHistory,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Confirm {
    pub kind: ConfirmKind,
    pub id: String,
    pub name: String,
    pub delete_files: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub error: bool,
}

/// An optimistic change the engine has not confirmed yet. Snapshots taken
/// before the engine call finished are overlaid with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingOp {
    Removed,
    HistoryRemoved,
    Paused,
    Resumed,
    Retried,
    Seed(SeedStatus),
}

#[derive(Debug, Clone)]
pub struct Pending {
    pub op: PendingOp,
    /// Engine calls for this id still running.
    pub outstanding: u32,
    /// When the last of them finished.
    pub done_at: Option<Instant>,
    pub since: Instant,
}

/// A pending overlay is dropped after this even if never confirmed.
pub const PENDING_MAX: Duration = Duration::from_secs(10);

/// Completed / Failed notices recovered by diffing two snapshots (used when
/// the event stream lagged and dropped events). `seen` ids were already
/// announced.
pub fn missed_notices(prev: &[QueueItem], next: &Snapshot, seen: &[String]) -> Vec<Notice> {
    let mut out = Vec::new();
    for p in prev {
        if seen.iter().any(|x| *x == p.id) {
            continue;
        }
        match next.items.iter().find(|i| i.id == p.id) {
            Some(n) if n.status == DownloadStatus::Failed && p.status != DownloadStatus::Failed => {
                out.push(Notice::Failed { name: n.name.clone(), error: n.error.clone().unwrap_or_else(|| "Failed".into()) })
            }
            None if next.history.iter().any(|h| h.id == p.id) => out.push(Notice::Completed { name: p.name.clone() }),
            _ => {}
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineState {
    Starting,
    Ready,
    Failed(String),
    Demo,
}

/// What the user can hand the app to download.
#[derive(Debug, Clone, PartialEq)]
pub enum AddRequest {
    Magnet(ParsedMagnet),
    TorrentFile(PathBuf),
    TorrentLink(String),
    /// Any other http(s) link: a direct download.
    Http(String),
}

/// Magnet / bare info hash / http(s) .torrent link / other http(s) link /
/// local .torrent path / torust://add link.
pub fn classify_input(text: &str) -> Option<AddRequest> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(m) = magnet::parse_input(t) {
        return Some(AddRequest::Magnet(m));
    }
    let lower = t.to_ascii_lowercase();
    if (lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("torust:")) && !t.contains(char::is_whitespace) {
        return match crate::links::parse_link(t).ok()? {
            Link::Magnet(m) => Some(AddRequest::Magnet(m)),
            Link::TorrentFile(p) => Some(AddRequest::TorrentFile(p)),
            Link::TorrentUrl(u) => Some(AddRequest::TorrentLink(u)),
            Link::Http(u) => Some(AddRequest::Http(u)),
        };
    }
    torust::sources::resolve_torrent_path(t).map(AddRequest::TorrentFile)
}

/// HTTP queue states in the torrent list's terms (filters, bars, chips).
pub fn http_status(s: HttpStatus) -> DownloadStatus {
    match s {
        HttpStatus::Queued => DownloadStatus::Queued,
        HttpStatus::Running => DownloadStatus::Downloading,
        HttpStatus::Paused => DownloadStatus::Paused,
        HttpStatus::Completed => DownloadStatus::Completed,
        HttpStatus::Failed => DownloadStatus::Failed,
    }
}

/// The name an HTTP item shows: its file name once known, else the URL's.
pub fn http_name(it: &HttpItem) -> String {
    let n = it.name.clone().or_else(|| it.request.filename.clone()).unwrap_or_else(|| crate::links::url_name(it.url()));
    crate::links::display_safe(&n)
}

/// One card in the Downloads list.
#[derive(Debug, Clone, Copy)]
pub enum DlRow<'a> {
    Torrent(&'a QueueItem),
    Http(&'a HttpItem),
}

impl DlRow<'_> {
    pub fn status(&self) -> DownloadStatus {
        match self {
            DlRow::Torrent(i) => i.status,
            DlRow::Http(h) => http_status(h.status),
        }
    }
    /// Unix ms (torrents keep ms, the HTTP queue seconds).
    pub fn added_ms(&self) -> i64 {
        match self {
            DlRow::Torrent(i) => i.added_at,
            DlRow::Http(h) => h.added_at * 1000,
        }
    }
}

/// A direct-download queue call (run synchronously by the app shell: the
/// manager only flips state and saves a small file).
#[derive(Debug, Clone, PartialEq)]
pub enum HttpOp {
    Add(DownloadRequest),
    Pause(String),
    Resume(String),
    Retry(String),
    Cancel(String),
    Remove { id: String, delete_files: bool },
    Configure { connections: usize, speed_limit: Option<u64>, dir: PathBuf },
}

/// What the Integration panel shows (gathered off the UI thread).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Integration {
    pub loaded: bool,
    pub browsers: Vec<(Browser, HostState)>,
    /// The unpacked extension, when this install can find it.
    pub extension_dir: Option<PathBuf>,
    /// The folder holds a loadable extension (built, not just manifests).
    pub extension_ready: bool,
    pub extension_id: String,
    /// An app drained the browser inbox in the last 15 s.
    pub inbox_live: bool,
}

/// A link opened from outside, waiting for "Add download?".
#[derive(Debug, Clone, PartialEq)]
pub struct Incoming {
    pub link: Link,
}

/// Links accepted from outside per minute; more are dropped (a page can't
/// bury the app in sheets).
pub const LINKS_PER_MINUTE: usize = 20;

#[derive(Debug, Clone)]
pub enum Message {
    Nav(View),
    /// Handled by the app shell (keeps the Queue); the state only flips a flag.
    EngineReady(crate::engine::QueueHandle),
    EngineFailed(String),
    /// An engine call for this id finished at this instant.
    EngineDone(String, Instant),
    CloseRequested,
    Snapshot(Box<Snapshot>),
    Notice(Notice),
    // downloads
    Filter(DlFilter),
    Select(String),
    Hover(String),
    Unhover(String),
    HoverResult(String),
    UnhoverResult(String),
    CloseInspector,
    Tab(InspTab),
    Range(GraphRange),
    Pause(String),
    Resume(String),
    Retry(String),
    AskRemove(String),
    ConfirmDeleteFiles(bool),
    ConfirmOk,
    ConfirmCancel,
    OpenFolder(String),
    CopyMagnet(String),
    CopyLink(String),
    /// Stop a direct download and drop its partial data.
    Cancel(String),
    // direct downloads
    /// Handled by the app shell (keeps the manager); the state flips a flag.
    HttpReady(crate::engine::HttpHandle),
    HttpItems(Vec<HttpItem>, Instant),
    // links opened from outside
    LinksOpened(Vec<String>),
    IncomingAdd,
    IncomingAddAll,
    IncomingSkip,
    // integration
    IntegrationLoaded(Integration),
    /// None = every browser.
    InstallBrowser(Option<Browser>),
    RemoveBrowser(Option<Browser>),
    BrowserDone(Result<String, String>),
    RegisterHandlers,
    HandlersDone(Result<String, String>),
    // seeding / history
    ToggleSeed(String),
    StartSeed(String),
    RemoveHistory(String),
    AskClearHistory,
    // search
    QueryChanged(String),
    SubmitSearch,
    RecentSearch(String),
    Category(Option<SourceGroup>),
    ToggleSource(String),
    SortBy(SortKey),
    Search(u64, SearchUpdate),
    ToggleMark(String),
    ClearMarks,
    DownloadMarked,
    DownloadResult(String),
    // adding
    OpenAdd,
    CloseAdd,
    MagnetInput(String),
    SubmitMagnet,
    BrowseTorrent,
    PasteShortcut,
    Pasted(Option<String>),
    FileHover(bool),
    WindowFocus(bool),
    FileDropped(PathBuf),
    TorrentLoaded(Result<LoadedTorrent, String>),
    Added { name: String, result: AddResult },
    // settings
    FormDir(String),
    FormMax(String),
    FormTrackers(String),
    FormIface(String),
    FormSeedTime(String),
    FormHttpConnections(String),
    FormHttpLimit(String),
    PickDir,
    DirPicked(Option<PathBuf>),
    SaveSettings,
    Saved(Result<(), String>),
    NetApplied(Result<NetworkStatus, String>),
    // misc
    Toast(String, bool),
    DismissToast(u64),
    Frame(Instant),
    DiskTick,
    DiskFree(Option<(u64, u64)>),
    Escape,
    Noop,
}

/// Side effects requested by `update`; executed by the app shell.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Pause(String),
    Resume(String),
    Retry(String),
    Remove { id: String, delete_files: bool },
    ToggleSeed(String),
    StartSeed(String),
    RemoveHistory(String),
    ClearHistory,
    Search { generation: u64, query: String },
    AddMagnet { magnet: ParsedMagnet, source: Option<String>, size: Option<u64> },
    AddResult(TorrentResult),
    AddTorrent(LoadedTorrentEq),
    LoadTorrentFile(PathBuf),
    LoadTorrentLink(String),
    ReadClipboard,
    WriteClipboard(String),
    OpenPath(PathBuf),
    PickTorrent,
    PickDir,
    SavePrefs(Prefs),
    SetTrackers(Vec<String>),
    ApplyNetwork(Option<String>),
    DismissLater(u64),
    CheckDisk(PathBuf),
    Http(HttpOp),
    LoadIntegration,
    /// Empty = every browser.
    InstallBrowsers(Vec<Browser>),
    UninstallBrowsers(Vec<Browser>),
    RegisterHandlers,
    /// Bring the window to the front (a link was opened from outside).
    Raise,
}

/// `LoadedTorrent` compared by info hash (Effect derives PartialEq for tests).
#[derive(Debug, Clone)]
pub struct LoadedTorrentEq(pub LoadedTorrent);
impl PartialEq for LoadedTorrentEq {
    fn eq(&self, o: &Self) -> bool {
        self.0.info_hash == o.0.info_hash
    }
}

pub struct State {
    pub view: View,
    pub engine: EngineState,
    pub items: Vec<QueueItem>,
    pub seeds: Vec<SeedItem>,
    pub history: Vec<HistoryItem>,
    pub net: NetworkStatus,

    pub filter: DlFilter,
    pub selected: Option<String>,
    /// Card under the pointer (reveals its actions).
    pub hovered: Option<String>,
    /// Search row under the pointer (reveals its copy / download buttons).
    pub hovered_result: Option<String>,
    pub tab: InspTab,
    pub range: GraphRange,
    /// Per-torrent download speed history (bytes/s), newest last.
    pub samples: HashMap<String, VecDeque<f32>>,
    /// Peak / sum for the inspector's averages.
    pub last_sample: Option<Instant>,
    /// Progress drawn on screen, eased toward the real value.
    pub shown: HashMap<String, f32>,
    pub last_frame: Option<Instant>,

    pub confirm: Option<Confirm>,
    pub add_open: bool,
    pub magnet_input: String,
    pub file_hover: bool,
    /// False while the window is unfocused (minimized or behind others):
    /// no eased frames then, bars show the real progress.
    pub window_focused: bool,

    pub query: String,
    pub searched: Option<String>,
    pub generation: u64,
    pub searching: bool,
    pub raw: Vec<TorrentResult>,
    pub results: Vec<TorrentResult>,
    pub also: HashMap<String, usize>,
    pub sources: Vec<SourceState>,
    pub source_info: Vec<SourceInfo>,
    pub category: Option<SourceGroup>,
    pub hidden_sources: HashSet<String>,
    pub sort: (SortKey, bool),
    pub marked: Vec<TorrentResult>,

    pub prefs: Prefs,
    /// Trackers / interface the engine currently runs with (start-up prefs
    /// until a change is applied); changes saved while it starts are applied
    /// when it is ready.
    pub engine_trackers: Vec<String>,
    pub engine_iface: Option<String>,
    pub pending: HashMap<String, Pending>,
    pub form: Form,
    pub form_error: Option<String>,

    pub toasts: Vec<Toast>,
    pub next_toast: u64,
    pub disk: Option<(u64, u64)>,

    /// Direct downloads, in add order.
    pub http: Vec<HttpItem>,
    /// The HTTP queue is running (false while starting and in demo mode).
    pub http_ready: bool,
    pub last_http_sample: Option<Instant>,
    pub integration: Integration,
    /// An install / remove for the browsers is running.
    pub integration_busy: bool,
    /// Links opened from outside, oldest first; the sheet shows the front.
    pub incoming: VecDeque<Incoming>,
    /// When recent outside links arrived (rate limit).
    pub link_times: VecDeque<Instant>,
}

impl State {
    pub fn new(prefs: Prefs, source_info: Vec<SourceInfo>, engine: EngineState) -> Self {
        Self {
            view: View::Downloads,
            engine,
            items: vec![],
            seeds: vec![],
            history: vec![],
            net: NetworkStatus { online: true, ..Default::default() },
            filter: DlFilter::All,
            selected: None,
            hovered: None,
            hovered_result: None,
            tab: InspTab::Speed,
            range: GraphRange::M10,
            samples: HashMap::new(),
            last_sample: None,
            shown: HashMap::new(),
            last_frame: None,
            confirm: None,
            add_open: false,
            magnet_input: String::new(),
            file_hover: false,
            window_focused: true,
            query: String::new(),
            searched: None,
            generation: 0,
            searching: false,
            raw: vec![],
            results: vec![],
            also: HashMap::new(),
            sources: vec![],
            source_info,
            category: None,
            hidden_sources: HashSet::new(),
            sort: (SortKey::Seeders, true),
            marked: vec![],
            form: Form::from_prefs(&prefs),
            engine_trackers: prefs.trackers.clone(),
            engine_iface: prefs.vpn_interface.clone(),
            pending: HashMap::new(),
            prefs,
            form_error: None,
            toasts: vec![],
            next_toast: 1,
            disk: None,
            http: vec![],
            http_ready: false,
            last_http_sample: None,
            integration: Integration::default(),
            integration_busy: false,
            incoming: VecDeque::new(),
            link_times: VecDeque::new(),
        }
    }

    // ---- derived -----------------------------------------------------------

    /// Torrents and direct downloads matching `f`.
    pub fn count(&self, f: DlFilter) -> usize {
        self.items.iter().filter(|i| f.matches(i.status)).count() + self.http.iter().filter(|h| f.matches(http_status(h.status))).count()
    }

    #[cfg(test)]
    pub fn visible_items(&self) -> Vec<&QueueItem> {
        self.items.iter().filter(|i| self.filter.matches(i.status)).collect()
    }

    /// Torrents and direct downloads under the current filter, newest first.
    pub fn visible_rows(&self) -> Vec<DlRow<'_>> {
        let mut v: Vec<DlRow<'_>> = self.items.iter().map(DlRow::Torrent).chain(self.http.iter().map(DlRow::Http)).collect();
        v.retain(|r| self.filter.matches(r.status()));
        v.sort_by_key(|r| std::cmp::Reverse(r.added_ms()));
        v
    }

    /// Cards in the Downloads list (finished direct downloads stay there;
    /// finished torrents move to History).
    pub fn download_count(&self) -> usize {
        self.items.len() + self.http.iter().filter(|h| h.status != HttpStatus::Completed).count()
    }

    pub fn selected_item(&self) -> Option<&QueueItem> {
        let id = self.selected.as_deref()?;
        self.items.iter().find(|i| i.id == id)
    }

    pub fn selected_http(&self) -> Option<&HttpItem> {
        let id = self.selected.as_deref()?;
        self.http.iter().find(|i| i.id == id)
    }

    fn is_http(&self, id: &str) -> bool {
        self.http.iter().any(|h| h.id == id)
    }

    pub fn total_down(&self) -> u64 {
        self.items.iter().filter(|i| i.status == DownloadStatus::Downloading).map(|i| i.speed).sum::<u64>()
            + self.http.iter().filter(|h| h.status == HttpStatus::Running).map(|h| h.speed).sum::<u64>()
    }

    /// Direct downloads transferring now, and their open connections.
    pub fn http_active(&self) -> (usize, usize) {
        let run = self.http.iter().filter(|h| h.status == HttpStatus::Running);
        (run.clone().count(), run.map(|h| h.connections).sum())
    }

    pub fn total_up(&self) -> u64 {
        self.seeds.iter().filter(|s| s.status == SeedStatus::Seeding).map(|s| s.upload_speed).sum()
    }

    pub fn total_peers(&self) -> u32 {
        self.items.iter().map(|i| i.peers).sum::<u32>() + self.seeds.iter().map(|s| s.peers).sum::<u32>()
    }

    pub fn seeding_count(&self) -> usize {
        self.seeds.iter().filter(|s| s.status == SeedStatus::Seeding).count()
    }

    pub fn shown_progress(&self, item: &QueueItem) -> f32 {
        if !self.window_focused {
            return item.progress as f32;
        }
        self.shown.get(&item.id).copied().unwrap_or(item.progress as f32)
    }

    /// Only the Downloads view draws eased bars; elsewhere nothing needs frames.
    pub fn animating(&self) -> bool {
        self.window_focused
            && self.view == View::Downloads
            && self.items.iter().any(|i| self.shown.get(&i.id).is_some_and(|s| (s - i.progress as f32).abs() > EASE_SNAP))
    }

    pub fn groups_of(&self, source: &str) -> &[SourceGroup] {
        self.source_info.iter().find(|s| s.id == source).map(|s| s.groups.as_slice()).unwrap_or(&[])
    }

    pub fn source_label(&self, source: &str) -> String {
        self.source_info
            .iter()
            .find(|s| s.id == source)
            .map(|s| s.label.clone())
            .unwrap_or_else(|| source.trim_start_matches(CUSTOM_SOURCE_PREFIX).to_string())
    }

    pub fn category_count(&self, c: Option<SourceGroup>) -> usize {
        self.results.iter().filter(|r| c.is_none_or(|g| self.groups_of(&r.source).contains(&g))).count()
    }

    /// Results after category / source filters, in the chosen order.
    pub fn visible_results(&self) -> Vec<&TorrentResult> {
        let mut v: Vec<&TorrentResult> = self
            .results
            .iter()
            .filter(|r| self.category.is_none_or(|g| self.groups_of(&r.source).contains(&g)))
            .filter(|r| !self.hidden_sources.contains(&r.source))
            .collect();
        let (key, desc) = self.sort;
        v.sort_by(|a, b| {
            let o = match key {
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::Size => a.size_bytes.cmp(&b.size_bytes),
                SortKey::Seeders => a.seeders.cmp(&b.seeders).then(a.leechers.cmp(&b.leechers)),
                SortKey::Leechers => a.leechers.cmp(&b.leechers),
                SortKey::Age => b.added.unwrap_or(0).cmp(&a.added.unwrap_or(0)),
            };
            if desc { o.reverse() } else { o }
        });
        v
    }

    pub fn is_marked(&self, key: &str) -> bool {
        self.marked.iter().any(|r| r.info_hash == key)
    }

    pub fn marked_total(&self) -> u64 {
        self.marked.iter().map(|r| r.size_bytes).sum()
    }

    /// Speed history of `id` for the current graph range.
    pub fn graph(&self, id: &str) -> Vec<f32> {
        let Some(s) = self.samples.get(id) else { return vec![] };
        let n = self.range.samples();
        s.iter().skip(s.len().saturating_sub(n)).copied().collect()
    }

    // ---- update ------------------------------------------------------------------

    fn toast(&mut self, text: impl Into<String>, error: bool) -> Effect {
        let id = self.next_toast;
        self.next_toast += 1;
        self.toasts.push(Toast { id, text: text.into(), error });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        Effect::DismissLater(id)
    }

    fn engine_ok(&self) -> bool {
        matches!(self.engine, EngineState::Ready | EngineState::Demo)
    }

    /// The engine is up: check the disk and apply settings saved while it started.
    pub fn engine_ready(&mut self) -> Vec<Effect> {
        self.engine = EngineState::Ready;
        let mut out = vec![Effect::CheckDisk(self.prefs.download_dir.clone())];
        self.sync_engine(&mut out);
        out
    }

    /// Push trackers / interface to the engine when they differ from what it runs with.
    fn sync_engine(&mut self, out: &mut Vec<Effect>) {
        if self.engine_trackers != self.prefs.trackers {
            self.engine_trackers = self.prefs.trackers.clone();
            out.push(Effect::SetTrackers(self.prefs.trackers.clone()));
        }
        if self.engine_iface != self.prefs.vpn_interface {
            self.engine_iface = self.prefs.vpn_interface.clone();
            out.push(Effect::ApplyNetwork(self.prefs.vpn_interface.clone()));
        }
    }

    fn expect(&mut self, id: &str, op: PendingOp) {
        let p = self.pending.entry(id.to_string()).or_insert(Pending { op, outstanding: 0, done_at: None, since: Instant::now() });
        p.op = op;
        p.outstanding += 1;
        p.done_at = None;
        p.since = Instant::now();
    }

    /// Keep optimistic changes over snapshots taken before the engine applied them.
    fn overlay_pending(&mut self, s: &mut Snapshot) {
        let at = s.at;
        self.pending.retain(|_, p| {
            let confirmed = p.outstanding == 0 && p.done_at.is_some_and(|t| at >= t);
            !confirmed && at.saturating_duration_since(p.since) < PENDING_MAX
        });
        for (id, p) in &self.pending {
            match p.op {
                PendingOp::Removed => {
                    s.items.retain(|i| i.id != *id);
                    s.seeds.retain(|x| x.id != *id);
                    s.history.retain(|h| h.id != *id);
                }
                PendingOp::HistoryRemoved => {
                    s.seeds.retain(|x| x.id != *id);
                    s.history.retain(|h| h.id != *id);
                }
                PendingOp::Paused | PendingOp::Resumed | PendingOp::Retried => {
                    if let Some(it) = s.items.iter_mut().find(|i| i.id == *id) {
                        match (p.op, it.status) {
                            (PendingOp::Paused, DownloadStatus::Downloading | DownloadStatus::Queued) => {
                                it.status = DownloadStatus::Paused;
                                it.speed = 0;
                                it.eta = None;
                            }
                            (PendingOp::Resumed, DownloadStatus::Paused) => it.status = DownloadStatus::Queued,
                            (PendingOp::Retried, DownloadStatus::Failed) => {
                                it.status = DownloadStatus::Queued;
                                it.error = None;
                            }
                            _ => {}
                        }
                    }
                }
                PendingOp::Seed(target) => {
                    if let Some(x) = s.seeds.iter_mut().find(|x| x.id == *id && x.status != SeedStatus::Missing) {
                        x.status = target;
                        if target == SeedStatus::Paused {
                            x.upload_speed = 0;
                            x.peers = 0;
                        }
                    }
                }
            }
        }
    }

    pub fn apply_snapshot(&mut self, mut s: Snapshot) {
        self.overlay_pending(&mut s);
        let sample = self.last_sample.is_none_or(|t| s.at.saturating_duration_since(t) >= Duration::from_millis(900));
        if sample {
            self.last_sample = Some(s.at);
        }
        let live: HashSet<&str> = s.items.iter().map(|i| i.id.as_str()).chain(self.http.iter().map(|h| h.id.as_str())).collect();
        self.shown.retain(|k, _| live.contains(k.as_str()));
        self.samples.retain(|k, _| live.contains(k.as_str()));
        // Unfocused windows draw no eased frames, so keep `shown` current too.
        let easing = self.view == View::Downloads && self.window_focused;
        for it in &s.items {
            let v = self.shown.entry(it.id.clone()).or_insert(it.progress as f32);
            if !easing {
                // Not drawn: keep it current so Downloads opens on the real value.
                *v = it.progress as f32;
            }
            if sample {
                let q = self.samples.entry(it.id.clone()).or_default();
                q.push_back(if it.status == DownloadStatus::Downloading { it.speed as f32 } else { 0.0 });
                while q.len() > SAMPLE_CAP {
                    q.pop_front();
                }
            }
        }
        if self.selected.as_deref().is_some_and(|id| !live.contains(id)) {
            self.selected = None;
        }
        self.items = s.items;
        self.seeds = s.seeds;
        self.history = s.history;
        self.net = s.net;
    }

    /// A fresh list from the HTTP queue: speed samples (1/s) and selection.
    pub fn apply_http(&mut self, items: Vec<HttpItem>, at: Instant) {
        let sample = self.last_http_sample.is_none_or(|t| at.saturating_duration_since(t) >= Duration::from_millis(900));
        if sample {
            self.last_http_sample = Some(at);
        }
        let gone: Vec<String> = self.http.iter().filter(|o| !items.iter().any(|n| n.id == o.id)).map(|o| o.id.clone()).collect();
        for id in &gone {
            self.samples.remove(id);
            if self.selected.as_deref() == Some(id) {
                self.selected = None;
            }
            if self.hovered.as_deref() == Some(id) {
                self.hovered = None;
            }
        }
        if sample {
            for it in items.iter().filter(|i| i.status != HttpStatus::Completed) {
                let q = self.samples.entry(it.id.clone()).or_default();
                q.push_back(if it.status == HttpStatus::Running { it.speed as f32 } else { 0.0 });
                while q.len() > SAMPLE_CAP {
                    q.pop_front();
                }
            }
        }
        self.http = items;
    }

    fn route_link(&mut self, link: Link, out: &mut Vec<Effect>) {
        match link {
            Link::Magnet(m) => out.push(Effect::AddMagnet { magnet: m, source: None, size: None }),
            Link::TorrentFile(p) => out.push(Effect::LoadTorrentFile(p)),
            Link::TorrentUrl(u) => out.push(Effect::LoadTorrentLink(u)),
            Link::Http(u) => out.push(Effect::Http(HttpOp::Add(DownloadRequest { source: Some("link".into()), ..DownloadRequest::new(u) }))),
        }
    }

    /// Links from argv, a second launch or the OS: each valid one waits for
    /// "Add download?"; bad ones and a flood past the rate limit are dropped.
    fn links_opened(&mut self, batch: Vec<String>, now: Instant, out: &mut Vec<Effect>) {
        out.push(Effect::Raise);
        while self.link_times.front().is_some_and(|t| now.saturating_duration_since(*t) > Duration::from_secs(60)) {
            self.link_times.pop_front();
        }
        let (mut dropped, mut bad) = (0usize, None::<String>);
        for raw in batch {
            if self.link_times.len() >= LINKS_PER_MINUTE {
                dropped += 1;
                continue;
            }
            match crate::links::parse_link(&raw) {
                Ok(link) => {
                    self.link_times.push_back(now);
                    if !self.incoming.iter().any(|i| i.link.same(&link)) {
                        self.incoming.push_back(Incoming { link });
                    }
                }
                Err(e) => bad = Some(e),
            }
        }
        if let Some(e) = bad {
            out.push(self.toast(format!("Can't open that link: {e}"), true));
        }
        if dropped > 0 {
            out.push(self.toast(format!("Too many links at once: {dropped} ignored"), true));
        }
    }

    /// Ease the drawn progress toward the real one (~150ms time constant).
    pub fn step_animation(&mut self, now: Instant) {
        let dt = self.last_frame.map(|t| now.saturating_duration_since(t).as_secs_f32()).unwrap_or(1.0 / 60.0).min(0.25);
        self.last_frame = Some(now);
        let k = 1.0 - (-dt / 0.15).exp();
        for it in &self.items {
            let target = it.progress as f32;
            let Some(v) = self.shown.get_mut(&it.id) else { continue };
            *v += (target - *v) * k;
            if (target - *v).abs() < EASE_SNAP {
                *v = target;
            }
        }
        if !self.animating() {
            self.last_frame = None;
        }
    }

    fn recompute_results(&mut self) {
        let mut per: HashMap<&str, HashSet<&str>> = HashMap::new();
        for r in &self.raw {
            per.entry(r.info_hash.as_str()).or_default().insert(r.source.as_str());
        }
        self.also = per.into_iter().map(|(k, v)| (k.to_string(), v.len().saturating_sub(1))).collect();
        self.results = torust::sources::dedupe_results(self.raw.clone());
    }

    fn start_search(&mut self, out: &mut Vec<Effect>) {
        let q = self.query.trim().to_string();
        self.generation += 1;
        self.searching = true;
        self.searched = Some(q.clone());
        self.raw.clear();
        self.results.clear();
        self.also.clear();
        self.sources = self
            .source_info
            .iter()
            .map(|s| SourceState { id: s.id.clone(), label: s.label.clone(), status: SourceStatus::Pending })
            .collect();
        if !q.is_empty() {
            self.prefs.recent.retain(|r| !r.eq_ignore_ascii_case(&q));
            self.prefs.recent.insert(0, q.clone());
            self.prefs.recent.truncate(RECENT_CAP);
            out.push(Effect::SavePrefs(self.prefs.clone()));
        }
        out.push(Effect::Search { generation: self.generation, query: q });
    }

    fn add_request(&mut self, req: AddRequest, out: &mut Vec<Effect>) {
        match req {
            AddRequest::Magnet(m) => out.push(Effect::AddMagnet { magnet: m, source: None, size: None }),
            AddRequest::TorrentFile(p) => out.push(Effect::LoadTorrentFile(p)),
            AddRequest::TorrentLink(u) => out.push(Effect::LoadTorrentLink(u)),
            AddRequest::Http(u) => out.push(Effect::Http(HttpOp::Add(DownloadRequest::new(u)))),
        }
    }

    pub fn update(&mut self, msg: Message) -> Vec<Effect> {
        let mut out = Vec::new();
        match msg {
            Message::Nav(v) => {
                self.view = v;
                if v == View::Settings {
                    self.form = Form::from_prefs(&self.prefs);
                    self.form_error = None;
                }
                if v == View::Integration && self.engine != EngineState::Demo {
                    out.push(Effect::LoadIntegration);
                }
            }
            Message::EngineReady(_) => out = self.engine_ready(),
            Message::EngineDone(id, at) => {
                if let Some(p) = self.pending.get_mut(&id) {
                    p.outstanding = p.outstanding.saturating_sub(1);
                    p.done_at = Some(at);
                }
            }
            Message::CloseRequested => {}
            Message::EngineFailed(e) => {
                self.engine = EngineState::Failed(e.clone());
                out.push(self.toast(format!("Engine failed to start: {e}"), true));
            }
            Message::Snapshot(s) => self.apply_snapshot(*s),
            Message::Notice(Notice::Completed { name }) => out.push(self.toast(format!("Finished: {name}"), false)),
            Message::Notice(Notice::Failed { name, error }) => out.push(self.toast(format!("{name}: {error}"), true)),

            Message::Filter(f) => self.filter = f,
            Message::Select(id) => {
                self.selected = if self.selected.as_deref() == Some(&id) { None } else { Some(id) };
            }
            Message::Hover(id) => self.hovered = Some(id),
            // the old card's exit can arrive after the new card's enter
            Message::Unhover(id) => {
                if self.hovered.as_deref() == Some(&id) {
                    self.hovered = None;
                }
            }
            Message::HoverResult(k) => self.hovered_result = Some(k),
            Message::UnhoverResult(k) => {
                if self.hovered_result.as_deref() == Some(&k) {
                    self.hovered_result = None;
                }
            }
            Message::CloseInspector => self.selected = None,
            Message::Tab(t) => self.tab = t,
            Message::Range(r) => self.range = r,
            Message::Pause(id) if self.is_http(&id) => {
                if let Some(h) = self.http.iter_mut().find(|h| h.id == id && matches!(h.status, HttpStatus::Running | HttpStatus::Queued)) {
                    h.status = HttpStatus::Paused;
                    h.speed = 0;
                    h.eta_secs = None;
                    h.connections = 0;
                }
                out.push(Effect::Http(HttpOp::Pause(id)));
            }
            Message::Resume(id) if self.is_http(&id) => {
                if let Some(h) = self.http.iter_mut().find(|h| h.id == id && h.status == HttpStatus::Paused) {
                    h.status = HttpStatus::Queued;
                }
                out.push(Effect::Http(HttpOp::Resume(id)));
            }
            Message::Retry(id) if self.is_http(&id) => {
                if let Some(h) = self.http.iter_mut().find(|h| h.id == id && matches!(h.status, HttpStatus::Failed | HttpStatus::Paused)) {
                    h.status = HttpStatus::Queued;
                    h.error = None;
                }
                out.push(Effect::Http(HttpOp::Retry(id)));
            }
            Message::Cancel(id) => {
                if let Some(h) = self.http.iter_mut().find(|h| h.id == id && !matches!(h.status, HttpStatus::Completed | HttpStatus::Failed)) {
                    h.status = HttpStatus::Failed;
                    h.error = Some("cancelled".into());
                    h.downloaded = 0;
                    h.speed = 0;
                    h.connections = 0;
                    out.push(Effect::Http(HttpOp::Cancel(id)));
                }
            }
            Message::Pause(id) => {
                if let Some(it) = self.items.iter_mut().find(|i| i.id == id) {
                    it.status = DownloadStatus::Paused;
                    it.speed = 0;
                    it.eta = None;
                }
                self.expect(&id, PendingOp::Paused);
                out.push(Effect::Pause(id));
            }
            Message::Resume(id) => {
                if let Some(it) = self.items.iter_mut().find(|i| i.id == id) {
                    it.status = DownloadStatus::Queued;
                }
                self.expect(&id, PendingOp::Resumed);
                out.push(Effect::Resume(id));
            }
            Message::Retry(id) => {
                if let Some(it) = self.items.iter_mut().find(|i| i.id == id) {
                    it.status = DownloadStatus::Queued;
                    it.error = None;
                }
                self.expect(&id, PendingOp::Retried);
                out.push(Effect::Retry(id));
            }
            Message::AskRemove(id) => {
                let name = self
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| i.name.clone())
                    .or_else(|| self.seeds.iter().find(|s| s.id == id).map(|s| s.name.clone()))
                    .or_else(|| self.history.iter().find(|h| h.id == id).map(|h| h.name.clone()))
                    .or_else(|| self.http.iter().find(|h| h.id == id).map(http_name));
                if let Some(name) = name {
                    self.confirm = Some(Confirm { kind: ConfirmKind::Remove, id, name, delete_files: false });
                }
            }
            Message::AskClearHistory => {
                if !self.history.is_empty() {
                    self.confirm =
                        Some(Confirm { kind: ConfirmKind::ClearHistory, id: String::new(), name: String::new(), delete_files: false });
                }
            }
            Message::ConfirmDeleteFiles(v) => {
                if let Some(c) = &mut self.confirm {
                    c.delete_files = v;
                }
            }
            Message::ConfirmOk => {
                if let Some(c) = self.confirm.take() {
                    match c.kind {
                        ConfirmKind::Remove if self.is_http(&c.id) => {
                            self.http.retain(|h| h.id != c.id);
                            self.samples.remove(&c.id);
                            if self.selected.as_deref() == Some(&c.id) {
                                self.selected = None;
                            }
                            out.push(Effect::Http(HttpOp::Remove { id: c.id, delete_files: c.delete_files }));
                            let msg = if c.delete_files { "Removed with files" } else { "Removed" };
                            out.push(self.toast(format!("{msg}: {}", c.name), false));
                        }
                        ConfirmKind::Remove => {
                            self.items.retain(|i| i.id != c.id);
                            self.seeds.retain(|s| s.id != c.id);
                            self.history.retain(|h| h.id != c.id);
                            if self.selected.as_deref() == Some(&c.id) {
                                self.selected = None;
                            }
                            self.expect(&c.id, PendingOp::Removed);
                            out.push(Effect::Remove { id: c.id, delete_files: c.delete_files });
                            let msg = if c.delete_files { "Removed with files" } else { "Removed" };
                            out.push(self.toast(format!("{msg}: {}", c.name), false));
                        }
                        ConfirmKind::ClearHistory => {
                            self.history.clear();
                            self.seeds.clear();
                            out.push(Effect::ClearHistory);
                        }
                    }
                }
            }
            Message::ConfirmCancel => self.confirm = None,
            Message::OpenFolder(dir) => out.push(Effect::OpenPath(PathBuf::from(dir))),
            Message::CopyMagnet(m) => {
                out.push(Effect::WriteClipboard(m));
                out.push(self.toast("Magnet link copied", false));
            }
            Message::CopyLink(u) => {
                out.push(Effect::WriteClipboard(u));
                out.push(self.toast("Link copied", false));
            }
            Message::HttpReady(_) => self.http_ready = true,
            Message::HttpItems(items, at) => self.apply_http(items, at),
            Message::LinksOpened(batch) => self.links_opened(batch, Instant::now(), &mut out),
            Message::IncomingAdd => {
                if let Some(i) = self.incoming.pop_front() {
                    self.route_link(i.link, &mut out);
                }
            }
            Message::IncomingAddAll => {
                for i in std::mem::take(&mut self.incoming) {
                    self.route_link(i.link, &mut out);
                }
            }
            Message::IncomingSkip => {
                self.incoming.pop_front();
            }
            Message::IntegrationLoaded(i) => self.integration = i,
            Message::InstallBrowser(b) => {
                self.integration_busy = true;
                out.push(Effect::InstallBrowsers(b.into_iter().collect()));
            }
            Message::RemoveBrowser(b) => {
                self.integration_busy = true;
                out.push(Effect::UninstallBrowsers(b.into_iter().collect()));
            }
            Message::BrowserDone(r) => {
                self.integration_busy = false;
                let (text, err) = match r {
                    Ok(t) => (t, false),
                    Err(e) => (e, true),
                };
                out.push(self.toast(text, err));
                if self.engine != EngineState::Demo {
                    out.push(Effect::LoadIntegration);
                }
            }
            Message::RegisterHandlers => out.push(Effect::RegisterHandlers),
            Message::HandlersDone(r) => {
                let (text, err) = match r {
                    Ok(t) => (t, false),
                    Err(e) => (e, true),
                };
                out.push(self.toast(text, err));
            }

            Message::ToggleSeed(id) => {
                let mut target = None;
                if let Some(s) = self.seeds.iter_mut().find(|s| s.id == id) {
                    s.status = if s.status == SeedStatus::Seeding { SeedStatus::Paused } else { SeedStatus::Seeding };
                    if s.status == SeedStatus::Paused {
                        s.upload_speed = 0;
                        s.peers = 0;
                    }
                    target = Some(s.status);
                }
                if let Some(t) = target {
                    self.expect(&id, PendingOp::Seed(t));
                }
                out.push(Effect::ToggleSeed(id));
            }
            Message::StartSeed(id) => out.push(Effect::StartSeed(id)),
            Message::RemoveHistory(id) => {
                self.history.retain(|h| h.id != id);
                self.seeds.retain(|s| s.id != id);
                self.expect(&id, PendingOp::HistoryRemoved);
                out.push(Effect::RemoveHistory(id));
            }

            Message::QueryChanged(q) => self.query = q,
            Message::SubmitSearch => {
                // A pasted magnet in the search box downloads instead.
                if let Some(AddRequest::Magnet(m)) = classify_input(&self.query) {
                    self.query.clear();
                    out.push(Effect::AddMagnet { magnet: m, source: None, size: None });
                } else {
                    self.start_search(&mut out);
                }
            }
            Message::RecentSearch(q) => {
                self.query = q;
                self.start_search(&mut out);
            }
            Message::Category(c) => self.category = c,
            Message::ToggleSource(id) => {
                if !self.hidden_sources.remove(&id) {
                    self.hidden_sources.insert(id);
                }
            }
            Message::SortBy(k) => {
                self.sort = if self.sort.0 == k { (k, !self.sort.1) } else { (k, !matches!(k, SortKey::Name)) };
            }
            Message::Search(generation, upd) => {
                if generation != self.generation {
                    return out;
                }
                match upd {
                    SearchUpdate::Results(results) => {
                        self.raw.extend(results);
                        self.recompute_results();
                    }
                    SearchUpdate::Done(r) => {
                        let status = if r.code == "ok" {
                            SourceStatus::Ok(r.count)
                        } else {
                            SourceStatus::Offline(r.error.clone().unwrap_or_else(|| r.code.clone()))
                        };
                        match self.sources.iter_mut().find(|s| s.id == r.id) {
                            Some(s) => s.status = status,
                            None => self.sources.push(SourceState { id: r.id, label: r.label, status }),
                        }
                    }
                    SearchUpdate::Finished => {
                        self.searching = false;
                        self.sources.retain(|s| s.status != SourceStatus::Pending);
                    }
                }
            }
            Message::ToggleMark(key) => {
                if let Some(pos) = self.marked.iter().position(|r| r.info_hash == key) {
                    self.marked.remove(pos);
                } else if let Some(r) = self.results.iter().find(|r| r.info_hash == key) {
                    self.marked.push(r.clone());
                }
            }
            Message::ClearMarks => self.marked.clear(),
            Message::DownloadMarked => {
                if self.marked.is_empty() {
                    return out;
                }
                let n = self.marked.len();
                for r in std::mem::take(&mut self.marked) {
                    out.push(Effect::AddResult(r));
                }
                out.push(self.toast(format!("Adding {n} torrent{}", if n == 1 { "" } else { "s" }), false));
            }
            Message::DownloadResult(key) => {
                if let Some(r) = self.results.iter().find(|r| r.info_hash == key).cloned() {
                    out.push(Effect::AddResult(r));
                }
            }

            Message::OpenAdd => self.add_open = true,
            Message::CloseAdd => self.add_open = false,
            Message::MagnetInput(s) => self.magnet_input = s,
            Message::SubmitMagnet => match classify_input(&self.magnet_input) {
                Some(req) => {
                    self.magnet_input.clear();
                    self.add_open = false;
                    self.add_request(req, &mut out);
                }
                None => out.push(self.toast("That is not a magnet, info hash, .torrent or web link", true)),
            },
            Message::BrowseTorrent => out.push(Effect::PickTorrent),
            Message::PasteShortcut => {
                if self.confirm.is_none() {
                    out.push(Effect::ReadClipboard);
                }
            }
            Message::Pasted(text) => match text.as_deref().and_then(classify_input) {
                Some(req) => {
                    self.add_open = false;
                    self.add_request(req, &mut out);
                }
                None => out.push(self.toast("Clipboard has no magnet, .torrent or web link", true)),
            },
            Message::FileHover(h) => self.file_hover = h,
            Message::WindowFocus(f) => {
                self.window_focused = f;
                if !f {
                    // Snap so refocusing doesn't replay a stale ease.
                    for it in &self.items {
                        if let Some(v) = self.shown.get_mut(&it.id) {
                            *v = it.progress as f32;
                        }
                    }
                    self.last_frame = None;
                }
            }
            Message::FileDropped(p) => {
                self.file_hover = false;
                let is_torrent = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"));
                if is_torrent {
                    out.push(Effect::LoadTorrentFile(p));
                } else {
                    out.push(self.toast("Only .torrent files can be dropped here", true));
                }
            }
            Message::TorrentLoaded(Ok(t)) => out.push(Effect::AddTorrent(LoadedTorrentEq(t))),
            Message::TorrentLoaded(Err(e)) => out.push(self.toast(e, true)),
            Message::Added { name, result } => {
                let (text, err) = match result {
                    AddResult::Added => (format!("Added: {name}"), false),
                    AddResult::Duplicate => (format!("Already in your list: {name}"), false),
                    AddResult::Invalid => (format!("Could not add {name}"), true),
                    AddResult::Error(e) => (format!("{name}: {e}"), true),
                };
                out.push(self.toast(text, err));
            }

            Message::FormDir(s) => self.form.download_dir = s,
            Message::FormMax(s) => self.form.max_downloads = s,
            Message::FormTrackers(s) => self.form.trackers = s,
            Message::FormIface(s) => self.form.vpn_interface = s,
            Message::FormSeedTime(s) => self.form.seed_time = s,
            Message::FormHttpConnections(s) => self.form.http_connections = s,
            Message::FormHttpLimit(s) => self.form.http_speed_limit = s,
            Message::PickDir => out.push(Effect::PickDir),
            Message::DirPicked(Some(p)) => self.form.download_dir = p.to_string_lossy().into_owned(),
            Message::DirPicked(None) => {}
            Message::SaveSettings => match self.form.to_prefs(&self.prefs) {
                Ok(p) => {
                    self.form_error = None;
                    let old = std::mem::replace(&mut self.prefs, p.clone());
                    self.form = Form::from_prefs(&p);
                    out.push(Effect::SavePrefs(p.clone()));
                    // While the engine starts this waits for EngineReady.
                    if self.engine_ok() {
                        self.sync_engine(&mut out);
                    }
                    if old.download_dir != p.download_dir {
                        out.push(Effect::CheckDisk(p.download_dir.clone()));
                    }
                    if (old.http_connections, old.http_speed_limit, &old.download_dir) != (p.http_connections, p.http_speed_limit, &p.download_dir) {
                        out.push(Effect::Http(HttpOp::Configure {
                            connections: p.http_connections,
                            speed_limit: p.http_speed_limit,
                            dir: p.download_dir.clone(),
                        }));
                    }
                    let note = if old.max_downloads != p.max_downloads {
                        "Settings saved. Max downloads applies after a restart"
                    } else {
                        "Settings saved"
                    };
                    out.push(self.toast(note, false));
                }
                Err(e) => self.form_error = Some(e),
            },
            Message::Saved(Ok(())) => {}
            Message::Saved(Err(e)) => out.push(self.toast(format!("Could not save settings: {e}"), true)),
            Message::NetApplied(Ok(st)) => {
                let text = match (&st.interface, st.online) {
                    (Some(i), true) => format!("Bound to {i}"),
                    (Some(i), false) => format!("{i} is down: torrents paused until it is back"),
                    (None, _) => "Using any network interface".to_string(),
                };
                let err = !st.online;
                self.net = st;
                out.push(self.toast(text, err));
            }
            Message::NetApplied(Err(e)) => out.push(self.toast(format!("Network change failed: {e}"), true)),

            Message::Toast(text, err) => out.push(self.toast(text, err)),
            Message::DismissToast(id) => self.toasts.retain(|t| t.id != id),
            Message::Frame(now) => self.step_animation(now),
            Message::DiskTick => {
                out.push(Effect::CheckDisk(self.prefs.download_dir.clone()));
                if self.view == View::Integration && self.engine != EngineState::Demo {
                    out.push(Effect::LoadIntegration);
                }
            }
            Message::DiskFree(d) => self.disk = d,
            Message::Escape => {
                if self.confirm.is_some() {
                    self.confirm = None;
                } else if !self.incoming.is_empty() {
                    self.incoming.pop_front();
                } else if self.add_open {
                    self.add_open = false;
                } else if self.selected.is_some() {
                    self.selected = None;
                } else if !self.marked.is_empty() && self.view == View::Search {
                    self.marked.clear();
                }
            }
            Message::Noop => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(id: &str, label: &str, g: &[SourceGroup]) -> SourceInfo {
        SourceInfo { id: id.into(), label: label.into(), groups: g.to_vec() }
    }

    fn st() -> State {
        State::new(
            Prefs { download_dir: "/tmp/dl".into(), ..Prefs::default() },
            vec![
                src("tpb-movies", "TPB", &[SourceGroup::Movies]),
                src("nyaa", "Nyaa", &[SourceGroup::Anime]),
                src("fitgirl", "FitGirl", &[SourceGroup::Games]),
            ],
            EngineState::Ready,
        )
    }

    fn item(id: &str, status: DownloadStatus, progress: f64, speed: u64) -> QueueItem {
        QueueItem {
            id: id.into(),
            name: format!("{id}.iso"),
            source: None,
            magnet: format!("magnet:?xt=urn:btih:{id}"),
            dir: "/tmp/dl".into(),
            status,
            progress,
            total_bytes: 1000,
            downloaded_bytes: (progress * 1000.0) as u64,
            speed,
            peers: 3,
            eta: Some(60),
            files: Some(1),
            error: None,
            added_at: 0,
            seed_time_ms: None,
            private: None,
            tracker_error: None,
        }
    }

    fn snap(items: Vec<QueueItem>, at: Instant) -> Message {
        Message::Snapshot(Box::new(Snapshot { items, seeds: vec![], history: vec![], net: NetworkStatus::default(), at }))
    }

    fn res(hash: &str, source: &str, seeders: u32, size: u64) -> TorrentResult {
        TorrentResult {
            info_hash: hash.into(),
            name: format!("ubuntu {hash}"),
            size_bytes: size,
            seeders,
            source: source.into(),
            magnet: format!("magnet:?xt=urn:btih:{hash}"),
            ..Default::default()
        }
    }

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn classify_inputs() {
        assert!(matches!(classify_input(&format!("magnet:?xt=urn:btih:{HASH}&dn=x")), Some(AddRequest::Magnet(_))));
        assert!(matches!(classify_input(HASH), Some(AddRequest::Magnet(m)) if m.info_hash == HASH));
        assert_eq!(
            classify_input("https://example.org/a.torrent"),
            Some(AddRequest::TorrentLink("https://example.org/a.torrent".into()))
        );
        assert!(matches!(classify_input("/home/u/x.torrent"), Some(AddRequest::TorrentFile(_))));
        assert_eq!(classify_input("the matrix 1999"), None);
        assert_eq!(classify_input("   "), None);
    }

    #[test]
    fn snapshot_filters_counts_and_totals() {
        let mut s = st();
        let now = Instant::now();
        s.update(snap(
            vec![
                item("a", DownloadStatus::Downloading, 0.64, 18_000_000),
                item("b", DownloadStatus::Downloading, 0.2, 2_000_000),
                item("c", DownloadStatus::Queued, 0.0, 0),
                item("d", DownloadStatus::Failed, 0.5, 0),
            ],
            now,
        ));
        assert_eq!(s.count(DlFilter::All), 4);
        assert_eq!(s.count(DlFilter::Active), 2);
        assert_eq!(s.total_down(), 20_000_000);
        s.update(Message::Filter(DlFilter::Failed));
        assert_eq!(s.visible_items().iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["d"]);
        // first sight: drawn progress = real progress (no sweep from 0)
        assert_eq!(s.shown["a"], 0.64);
        assert_eq!(s.samples["a"].len(), 1);
    }

    #[test]
    fn unfocused_window_stops_easing_and_shows_real_progress() {
        let mut s = st();
        s.update(Message::Nav(View::Downloads));
        let t0 = Instant::now();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.1, 100)], t0));
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 100)], t0 + Duration::from_secs(1)));
        assert!(s.animating(), "a jump eases while focused");
        s.update(Message::WindowFocus(false));
        assert!(!s.animating(), "no frames while unfocused");
        assert_eq!(s.shown_progress(&s.items[0].clone()), 0.5);
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.8, 100)], t0 + Duration::from_secs(2)));
        assert_eq!(s.shown_progress(&s.items[0].clone()), 0.8, "bars follow the real value while unfocused");
        s.update(Message::WindowFocus(true));
        assert!(s.window_focused);
        assert_eq!(s.shown["a"], 0.8, "refocus does not replay a stale ease");
        assert!(!s.animating());
    }

    #[test]
    fn speed_samples_are_rate_limited_and_pruned() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.1, 100)], t0));
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.1, 200)], t0 + Duration::from_millis(300)));
        assert_eq!(s.samples["a"].len(), 1);
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.2, 300)], t0 + Duration::from_millis(1000)));
        assert_eq!(s.samples["a"].iter().copied().collect::<Vec<_>>(), [100.0, 300.0]);
        s.update(Message::Select("a".into()));
        s.update(snap(vec![], t0 + Duration::from_secs(3)));
        assert!(s.samples.is_empty() && s.shown.is_empty());
        assert_eq!(s.selected, None, "selection cleared when the item disappears");
    }

    #[test]
    fn progress_eases_toward_target() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.1, 1)], t0));
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 1)], t0 + Duration::from_secs(1)));
        assert!(s.animating());
        s.update(Message::Frame(t0));
        s.update(Message::Frame(t0 + Duration::from_millis(50)));
        let mid = s.shown["a"];
        assert!(mid > 0.1 && mid < 0.5, "mid {mid}");
        let mut t = t0 + Duration::from_millis(50);
        for _ in 0..120 {
            t += Duration::from_millis(16);
            s.update(Message::Frame(t));
        }
        assert_eq!(s.shown["a"], 0.5);
        assert!(!s.animating());
    }

    #[test]
    fn easing_only_runs_on_downloads() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.1, 1)], t0));
        s.update(Message::Nav(View::History));
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 1)], t0 + Duration::from_secs(1)));
        assert!(!s.animating(), "no frames while the bars are not drawn");
        assert_eq!(s.shown["a"], 0.5, "kept current off-screen");
        s.update(Message::Nav(View::Downloads));
        assert!(!s.animating(), "Downloads opens on the real value");
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.9, 1)], t0 + Duration::from_secs(2)));
        assert!(s.animating());
        s.update(Message::Nav(View::Search));
        assert!(!s.animating());
    }

    #[test]
    fn pause_resume_retry_are_optimistic() {
        let mut s = st();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5), item("f", DownloadStatus::Failed, 0.3, 0)], Instant::now()));
        assert_eq!(s.update(Message::Pause("a".into())), vec![Effect::Pause("a".into())]);
        assert_eq!(s.items[0].status, DownloadStatus::Paused);
        assert_eq!(s.items[0].speed, 0);
        assert_eq!(s.update(Message::Resume("a".into())), vec![Effect::Resume("a".into())]);
        assert_eq!(s.items[0].status, DownloadStatus::Queued);
        s.items[1].error = Some("disk full".into());
        assert_eq!(s.update(Message::Retry("f".into())), vec![Effect::Retry("f".into())]);
        assert_eq!(s.items[1].error, None);
    }

    #[test]
    fn remove_needs_confirmation_and_can_delete_files() {
        let mut s = st();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5)], Instant::now()));
        s.update(Message::Select("a".into()));
        assert!(s.update(Message::AskRemove("a".into())).is_empty());
        assert_eq!(s.items.len(), 1, "nothing removed before confirming");
        s.update(Message::ConfirmCancel);
        assert!(s.confirm.is_none());
        s.update(Message::AskRemove("a".into()));
        s.update(Message::ConfirmDeleteFiles(true));
        let fx = s.update(Message::ConfirmOk);
        assert_eq!(fx[0], Effect::Remove { id: "a".into(), delete_files: true });
        assert!(s.items.is_empty());
        assert_eq!(s.selected, None);
        assert!(s.update(Message::AskRemove("missing".into())).is_empty());
        assert!(s.confirm.is_none());
    }

    #[test]
    fn search_streams_dedupes_and_ignores_stale_generations() {
        let mut s = st();
        s.update(Message::QueryChanged("ubuntu".into()));
        let fx = s.update(Message::SubmitSearch);
        assert!(fx.contains(&Effect::Search { generation: 1, query: "ubuntu".into() }));
        assert!(matches!(&fx[0], Effect::SavePrefs(p) if p.recent == ["ubuntu"]));
        assert!(s.searching);
        assert_eq!(s.sources.len(), 3);
        s.update(Message::Search(
            1,
            SearchUpdate::Results(vec![res("h1", "tpb-movies", 10, 5), res("h2", "tpb-movies", 0, 9)]),
        ));
        s.update(Message::Search(1, SearchUpdate::Results(vec![res("h1", "nyaa", 50, 5)])));
        // stale generation is dropped
        s.update(Message::Search(0, SearchUpdate::Results(vec![res("zz", "nyaa", 1, 1)])));
        assert_eq!(s.results.len(), 2);
        assert_eq!(s.also["h1"], 1);
        let v = s.visible_results();
        assert_eq!(v[0].info_hash, "h1");
        assert_eq!(v[0].seeders, 50, "the healthiest copy wins");
        s.update(Message::Search(
            1,
            SearchUpdate::Done(SourceReport { id: "fitgirl".into(), label: "FitGirl".into(), code: "error".into(), error: Some("HTTP 503".into()), count: 0, ms: 5 }),
        ));
        s.update(Message::Search(1, SearchUpdate::Finished));
        assert!(!s.searching);
        assert_eq!(s.sources.iter().find(|x| x.id == "fitgirl").unwrap().status, SourceStatus::Offline("HTTP 503".into()));
        assert!(s.sources.iter().all(|x| x.status != SourceStatus::Pending));
    }

    #[test]
    fn category_source_filters_and_sorting() {
        let mut s = st();
        s.update(Message::SubmitSearch);
        s.update(Message::Search(
            1,
            SearchUpdate::Results(vec![res("a", "tpb-movies", 5, 300), res("b", "nyaa", 9, 100), res("c", "nyaa", 1, 200)]),
        ));
        assert_eq!(s.category_count(Some(SourceGroup::Anime)), 2);
        assert_eq!(s.category_count(Some(SourceGroup::Games)), 0);
        s.update(Message::Category(Some(SourceGroup::Anime)));
        assert_eq!(s.visible_results().iter().map(|r| r.info_hash.as_str()).collect::<String>(), "bc");
        s.update(Message::Category(None));
        s.update(Message::SortBy(SortKey::Size));
        assert_eq!(s.visible_results().iter().map(|r| r.info_hash.as_str()).collect::<String>(), "acb");
        s.update(Message::SortBy(SortKey::Size));
        assert_eq!(s.visible_results().iter().map(|r| r.info_hash.as_str()).collect::<String>(), "bca");
        s.update(Message::ToggleSource("nyaa".into()));
        assert_eq!(s.visible_results().len(), 1);
        s.update(Message::ToggleSource("nyaa".into()));
        assert_eq!(s.visible_results().len(), 3);
    }

    #[test]
    fn marks_survive_a_new_search_and_batch_download() {
        let mut s = st();
        s.update(Message::SubmitSearch);
        s.update(Message::Search(1, SearchUpdate::Results(vec![res("a", "nyaa", 5, 300), res("b", "nyaa", 9, 100)])));
        s.update(Message::ToggleMark("a".into()));
        s.update(Message::ToggleMark("b".into()));
        s.update(Message::ToggleMark("b".into()));
        s.update(Message::ToggleMark("b".into()));
        assert_eq!(s.marked_total(), 400);
        s.update(Message::QueryChanged("other".into()));
        s.update(Message::SubmitSearch);
        assert_eq!(s.marked.len(), 2);
        let fx = s.update(Message::DownloadMarked);
        assert_eq!(fx.iter().filter(|e| matches!(e, Effect::AddResult(_))).count(), 2);
        assert!(s.marked.is_empty());
        assert_eq!(s.toasts.last().unwrap().text, "Adding 2 torrents");
        assert!(s.update(Message::DownloadMarked).is_empty());
    }

    #[test]
    fn magnet_in_search_box_downloads_instead() {
        let mut s = st();
        s.update(Message::QueryChanged(format!("magnet:?xt=urn:btih:{HASH}")));
        let fx = s.update(Message::SubmitSearch);
        assert!(matches!(&fx[0], Effect::AddMagnet { magnet, .. } if magnet.info_hash == HASH));
        assert!(s.query.is_empty());
        assert_eq!(s.generation, 0);
    }

    #[test]
    fn paste_and_drop_routing() {
        let mut s = st();
        assert_eq!(s.update(Message::PasteShortcut), vec![Effect::ReadClipboard]);
        let fx = s.update(Message::Pasted(Some(HASH.into())));
        assert!(matches!(&fx[0], Effect::AddMagnet { magnet, .. } if magnet.info_hash == HASH));
        let fx = s.update(Message::Pasted(Some("hello".into())));
        assert!(matches!(fx[0], Effect::DismissLater(_)));
        assert!(s.toasts.last().unwrap().error);
        s.update(Message::FileHover(true));
        let fx = s.update(Message::FileDropped("/x/a.TORRENT".into()));
        assert_eq!(fx, vec![Effect::LoadTorrentFile("/x/a.TORRENT".into())]);
        assert!(!s.file_hover);
        let fx = s.update(Message::FileDropped("/x/a.mp4".into()));
        assert!(matches!(fx[0], Effect::DismissLater(_)));
        // magnet field
        s.update(Message::OpenAdd);
        s.update(Message::MagnetInput("https://h/x.torrent".into()));
        assert_eq!(s.update(Message::SubmitMagnet), vec![Effect::LoadTorrentLink("https://h/x.torrent".into())]);
        assert!(!s.add_open && s.magnet_input.is_empty());
    }

    #[test]
    fn settings_validate_and_emit_effects() {
        let mut s = st();
        s.update(Message::Nav(View::Settings));
        s.update(Message::FormMax("abc".into()));
        assert!(s.update(Message::SaveSettings).is_empty());
        assert!(s.form_error.is_some());
        s.update(Message::FormMax("5".into()));
        s.update(Message::FormSeedTime("2h".into()));
        s.update(Message::FormIface("wg0".into()));
        s.update(Message::FormTrackers("udp://a:1/announce, junk https://b/announce".into()));
        let fx = s.update(Message::SaveSettings);
        assert_eq!(s.form_error, None);
        assert_eq!(s.prefs.seed_time_ms, Some(7_200_000));
        assert_eq!(s.prefs.max_downloads, 5);
        assert!(fx.contains(&Effect::ApplyNetwork(Some("wg0".into()))));
        assert!(fx.contains(&Effect::SetTrackers(vec!["udp://a:1/announce".into(), "https://b/announce".into()])));
        assert!(s.toasts.last().unwrap().text.contains("restart"));
        assert_eq!(s.form.seed_time, "2h");
    }

    #[test]
    fn toasts_cap_and_dismiss() {
        let mut s = st();
        for i in 0..5 {
            s.update(Message::CopyMagnet(format!("m{i}")));
        }
        assert_eq!(s.toasts.len(), 3);
        let id = s.toasts[0].id;
        s.update(Message::DismissToast(id));
        assert_eq!(s.toasts.len(), 2);
    }

    #[test]
    fn escape_closes_innermost_first() {
        let mut s = st();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5)], Instant::now()));
        s.update(Message::Select("a".into()));
        s.update(Message::AskRemove("a".into()));
        s.update(Message::Escape);
        assert!(s.confirm.is_none() && s.selected.is_some());
        s.update(Message::Escape);
        assert!(s.selected.is_none());
    }

    #[test]
    fn hover_exit_order_does_not_clear_new_hover() {
        let mut s = st();
        s.update(Message::Hover("a".into()));
        s.update(Message::Hover("b".into()));
        s.update(Message::Unhover("a".into()));
        assert_eq!(s.hovered.as_deref(), Some("b"));
        s.update(Message::Unhover("b".into()));
        assert_eq!(s.hovered, None);
    }

    #[test]
    fn graph_window_follows_range() {
        let mut s = st();
        s.samples.insert("a".into(), (0..700).map(|i| i as f32).collect());
        s.update(Message::Range(GraphRange::M1));
        assert_eq!(s.graph("a").len(), 60);
        assert_eq!(*s.graph("a").last().unwrap(), 699.0);
        s.update(Message::Range(GraphRange::H1));
        assert_eq!(s.graph("a").len(), 700);
    }

    #[test]
    fn settings_saved_while_starting_reach_the_engine_when_ready() {
        let mut s = st();
        s.engine = EngineState::Starting;
        s.update(Message::FormIface("wg0".into()));
        s.update(Message::FormTrackers("udp://t:1/announce".into()));
        let fx = s.update(Message::SaveSettings);
        // nothing can reach the engine yet
        assert!(!fx.iter().any(|e| matches!(e, Effect::ApplyNetwork(_) | Effect::SetTrackers(_))));
        let fx = s.engine_ready();
        assert!(fx.contains(&Effect::ApplyNetwork(Some("wg0".into()))));
        assert!(fx.contains(&Effect::SetTrackers(vec!["udp://t:1/announce".into()])));
        // already applied: saving again unchanged emits nothing for the engine
        let fx = s.update(Message::SaveSettings);
        assert!(!fx.iter().any(|e| matches!(e, Effect::ApplyNetwork(_) | Effect::SetTrackers(_))));
    }

    #[test]
    fn ready_engine_without_changes_gets_no_network_reset() {
        let mut s = st();
        s.engine = EngineState::Starting;
        let fx = s.engine_ready();
        assert!(!fx.iter().any(|e| matches!(e, Effect::ApplyNetwork(_) | Effect::SetTrackers(_))));
    }

    #[test]
    fn stale_snapshot_does_not_undo_pause_or_remove() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 100), item("b", DownloadStatus::Downloading, 0.2, 50)], t0));
        s.update(Message::Pause("a".into()));
        s.update(Message::AskRemove("b".into()));
        s.update(Message::ConfirmOk);
        let live = || vec![item("a", DownloadStatus::Downloading, 0.5, 100), item("b", DownloadStatus::Downloading, 0.2, 50)];
        // built before the engine calls ran
        s.update(snap(live(), Instant::now()));
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.items[0].status, DownloadStatus::Paused);
        assert_eq!(s.items[0].speed, 0);
        // calls finish; a snapshot taken before that is still stale
        let before = Instant::now();
        let done = before + Duration::from_millis(5);
        s.update(Message::EngineDone("a".into(), done));
        s.update(Message::EngineDone("b".into(), done));
        s.update(snap(live(), before));
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.items[0].status, DownloadStatus::Paused);
        // a snapshot taken after is authoritative again
        s.update(snap(vec![item("a", DownloadStatus::Paused, 0.5, 0)], done + Duration::from_millis(1)));
        assert!(s.pending.is_empty());
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 9)], done + Duration::from_millis(2)));
        assert_eq!(s.items[0].status, DownloadStatus::Downloading);
    }

    #[test]
    fn pause_then_resume_keeps_the_last_intent_until_both_finish() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 100)], t0));
        s.update(Message::Pause("a".into()));
        s.update(Message::Resume("a".into()));
        let d1 = Instant::now();
        s.update(Message::EngineDone("a".into(), d1));
        // the Resume is still running: a Paused snapshot is shown as Queued
        s.update(snap(vec![item("a", DownloadStatus::Paused, 0.5, 0)], d1 + Duration::from_millis(1)));
        assert_eq!(s.items[0].status, DownloadStatus::Queued);
    }

    #[test]
    fn lagged_stream_recovers_completed_and_failed() {
        let prev = vec![item("a", DownloadStatus::Downloading, 0.9, 1), item("b", DownloadStatus::Downloading, 0.1, 1), item("c", DownloadStatus::Paused, 0.1, 0)];
        let mut failed = item("b", DownloadStatus::Failed, 0.1, 0);
        failed.error = Some("disk full".into());
        let next = Snapshot {
            items: vec![failed, item("c", DownloadStatus::Paused, 0.1, 0)],
            seeds: vec![],
            history: vec![HistoryItem {
                id: "a".into(),
                name: "a.iso".into(),
                source: None,
                magnet: String::new(),
                dir: String::new(),
                size_bytes: 0,
                files: None,
                completed_at: 0,
                seed_time_ms: None,
                private: None,
            }],
            net: NetworkStatus::default(),
            at: Instant::now(),
        };
        let n = missed_notices(&prev, &next, &[]);
        assert_eq!(n.len(), 2);
        assert!(matches!(&n[0], Notice::Completed { name } if name == "a.iso"));
        assert!(matches!(&n[1], Notice::Failed { error, .. } if error == "disk full"));
        // already announced from a received event
        assert_eq!(missed_notices(&prev, &next, &["a".into(), "b".into()]).len(), 0);
    }

    #[test]
    fn result_hover_exit_order_does_not_clear_new_hover() {
        let mut s = st();
        s.update(Message::HoverResult("a".into()));
        s.update(Message::HoverResult("b".into()));
        s.update(Message::UnhoverResult("a".into()));
        assert_eq!(s.hovered_result.as_deref(), Some("b"));
        s.update(Message::UnhoverResult("b".into()));
        assert_eq!(s.hovered_result, None);
    }

    fn hitem(id: &str, status: HttpStatus, speed: u64, added_at: i64) -> HttpItem {
        HttpItem {
            id: id.into(),
            request: DownloadRequest::new(format!("https://cdn.example.org/{id}.bin")),
            name: None,
            dir: "/tmp/dl".into(),
            path: None,
            status,
            total: Some(1000),
            downloaded: 400,
            speed,
            eta_secs: Some(10),
            connections: if status == HttpStatus::Running { 16 } else { 0 },
            resumable: true,
            error: None,
            added_at,
            completed_at: None,
        }
    }

    #[test]
    fn add_field_routes_torrents_and_web_links() {
        assert_eq!(classify_input("https://cdn.example.org/a.iso"), Some(AddRequest::Http("https://cdn.example.org/a.iso".into())));
        assert_eq!(classify_input("torust://add?url=https://h/x.torrent"), Some(AddRequest::TorrentLink("https://h/x.torrent".into())));
        assert!(classify_input("ftp://h/x.iso").is_none());
        let mut s = st();
        s.update(Message::MagnetInput("https://cdn.example.org/a.iso".into()));
        let fx = s.update(Message::SubmitMagnet);
        assert_eq!(fx, vec![Effect::Http(HttpOp::Add(DownloadRequest::new("https://cdn.example.org/a.iso")))]);
        s.update(Message::MagnetInput(format!("magnet:?xt=urn:btih:{HASH}")));
        assert!(matches!(&s.update(Message::SubmitMagnet)[0], Effect::AddMagnet { .. }));
    }

    #[test]
    fn http_items_merge_into_the_list_newest_first() {
        let mut s = st();
        let now = Instant::now();
        let mut t = item("t", DownloadStatus::Downloading, 0.5, 1_000);
        t.added_at = 2_000_000; // ms
        s.update(snap(vec![t], now));
        s.update(Message::HttpItems(
            vec![hitem("h1", HttpStatus::Running, 5_000, 1_000), hitem("h2", HttpStatus::Completed, 0, 3_000), hitem("h3", HttpStatus::Paused, 0, 500)],
            now,
        ));
        let ids: Vec<String> = s
            .visible_rows()
            .iter()
            .map(|r| match r {
                DlRow::Torrent(i) => i.id.clone(),
                DlRow::Http(h) => h.id.clone(),
            })
            .collect();
        assert_eq!(ids, ["h2", "t", "h1", "h3"]);
        assert_eq!(s.count(DlFilter::Active), 2);
        assert_eq!(s.count(DlFilter::Paused), 1);
        assert_eq!(s.total_down(), 6_000);
        assert_eq!(s.download_count(), 3, "finished direct downloads are not counted");
        assert_eq!(s.http_active(), (1, 16));
        assert_eq!(s.samples["h1"].len(), 1);
        // a torrent snapshot keeps the HTTP samples and selection
        s.update(Message::Select("h1".into()));
        s.update(snap(vec![], now + Duration::from_secs(2)));
        assert!(s.samples.contains_key("h1"));
        assert_eq!(s.selected.as_deref(), Some("h1"));
        // gone from the queue: selection and samples go too
        s.update(Message::HttpItems(vec![], now + Duration::from_secs(3)));
        assert_eq!(s.selected, None);
        assert!(!s.samples.contains_key("h1"));
    }

    #[test]
    fn http_actions_go_to_the_http_queue() {
        let mut s = st();
        s.update(snap(vec![item("t", DownloadStatus::Downloading, 0.5, 1)], Instant::now()));
        s.update(Message::HttpItems(vec![hitem("h", HttpStatus::Running, 10, 1)], Instant::now()));
        assert_eq!(s.update(Message::Pause("h".into())), vec![Effect::Http(HttpOp::Pause("h".into()))]);
        assert_eq!((s.http[0].status, s.http[0].speed), (HttpStatus::Paused, 0));
        assert_eq!(s.update(Message::Resume("h".into())), vec![Effect::Http(HttpOp::Resume("h".into()))]);
        assert_eq!(s.http[0].status, HttpStatus::Queued);
        assert_eq!(s.update(Message::Cancel("h".into())), vec![Effect::Http(HttpOp::Cancel("h".into()))]);
        assert_eq!(s.http[0].status, HttpStatus::Failed);
        assert!(s.update(Message::Cancel("h".into())).is_empty(), "already stopped");
        assert_eq!(s.update(Message::Retry("h".into())), vec![Effect::Http(HttpOp::Retry("h".into()))]);
        // torrents still go to the torrent engine
        assert_eq!(s.update(Message::Pause("t".into())), vec![Effect::Pause("t".into())]);
        s.update(Message::AskRemove("h".into()));
        assert_eq!(s.confirm.as_ref().unwrap().name, "h.bin");
        s.update(Message::ConfirmDeleteFiles(true));
        let fx = s.update(Message::ConfirmOk);
        assert_eq!(fx[0], Effect::Http(HttpOp::Remove { id: "h".into(), delete_files: true }));
        assert!(s.http.is_empty());
        assert_eq!(s.items.len(), 1);
    }

    #[test]
    fn opened_links_wait_for_confirmation() {
        let mut s = st();
        let fx = s.update(Message::LinksOpened(vec![
            format!("magnet:?xt=urn:btih:{HASH}"),
            format!("magnet:?xt=urn:btih:{HASH}&dn=dup"),
            "https://cdn.example.org/a.iso".into(),
            "/x/b.torrent".into(),
            "javascript:alert(1)".into(),
        ]));
        // nothing starts: the window comes up and a bad link is reported
        assert_eq!(fx[0], Effect::Raise);
        assert!(!fx.iter().any(|e| matches!(e, Effect::AddMagnet { .. } | Effect::Http(_) | Effect::LoadTorrentFile(_))));
        assert!(s.toasts.last().unwrap().error);
        assert_eq!(s.incoming.len(), 3, "the duplicate magnet is merged");
        assert!(matches!(&s.update(Message::IncomingAdd)[0], Effect::AddMagnet { .. }));
        assert!(s.update(Message::IncomingSkip).is_empty());
        assert_eq!(s.update(Message::IncomingAddAll), vec![Effect::LoadTorrentFile("/x/b.torrent".into())]);
        assert!(s.incoming.is_empty());
        // Escape skips one
        s.update(Message::LinksOpened(vec!["https://a.example/x.zip".into()]));
        s.update(Message::Escape);
        assert!(s.incoming.is_empty());
        // a direct link from outside is tagged so the card says where it came from
        s.update(Message::LinksOpened(vec!["torust://add?url=https://a.example/y.zip".into()]));
        assert!(matches!(&s.update(Message::IncomingAdd)[0], Effect::Http(HttpOp::Add(r)) if r.source.as_deref() == Some("link")));
    }

    #[test]
    fn a_flood_of_links_is_capped() {
        let mut s = st();
        let batch: Vec<String> = (0..30).map(|i| format!("https://a.example/{i}.zip")).collect();
        s.update(Message::LinksOpened(batch));
        assert_eq!(s.incoming.len(), LINKS_PER_MINUTE);
        assert!(s.toasts.last().unwrap().text.contains("10 ignored"));
    }

    #[test]
    fn http_settings_reach_the_manager() {
        let mut s = st();
        s.update(Message::Nav(View::Settings));
        s.update(Message::FormHttpConnections("8".into()));
        s.update(Message::FormHttpLimit("2MB".into()));
        let fx = s.update(Message::SaveSettings);
        assert!(fx.contains(&Effect::Http(HttpOp::Configure { connections: 8, speed_limit: Some(2 << 20), dir: "/tmp/dl".into() })));
        // unchanged: nothing sent
        let fx = s.update(Message::SaveSettings);
        assert!(!fx.iter().any(|e| matches!(e, Effect::Http(_))));
    }

    #[test]
    fn integration_panel_loads_and_installs() {
        let mut s = st();
        assert_eq!(s.update(Message::Nav(View::Integration)), vec![Effect::LoadIntegration]);
        assert_eq!(s.update(Message::InstallBrowser(Some(Browser::Firefox))), vec![Effect::InstallBrowsers(vec![Browser::Firefox])]);
        assert!(s.integration_busy);
        assert_eq!(s.update(Message::RemoveBrowser(None)), vec![Effect::UninstallBrowsers(vec![])]);
        let fx = s.update(Message::BrowserDone(Ok("done".into())));
        assert!(!s.integration_busy);
        assert!(fx.contains(&Effect::LoadIntegration));
    }
}
