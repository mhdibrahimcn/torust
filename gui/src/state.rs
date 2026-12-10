//! App state and the pure update function. No I/O here: `update` mutates the
//! state and returns `Effect`s that `main.rs` turns into engine calls. That
//! keeps everything below unit-testable without a running Queue.
use crate::prefs::{Form, Prefs};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use torust::sources::magnet::{self, ParsedMagnet};
use torust::sources::SourceReport;
use torust::types::*;

/// Speed samples kept per torrent (1/s -> one hour).
pub const SAMPLE_CAP: usize = 3600;
pub const TOAST_MS: u64 = 4000;
pub const RECENT_CAP: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Search,
    Downloads,
    Seeding,
    History,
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
}

/// Magnet / bare info hash / http(s) .torrent link / local .torrent path.
pub fn classify_input(text: &str) -> Option<AddRequest> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(m) = magnet::parse_input(t) {
        return Some(AddRequest::Magnet(m));
    }
    let lower = t.to_ascii_lowercase();
    if (lower.starts_with("http://") || lower.starts_with("https://")) && !t.contains(char::is_whitespace) {
        return Some(AddRequest::TorrentLink(t.to_string()));
    }
    torust::sources::resolve_torrent_path(t).map(AddRequest::TorrentFile)
}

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
    FileDropped(PathBuf),
    TorrentLoaded(Result<LoadedTorrent, String>),
    Added { name: String, result: AddResult },
    // settings
    FormDir(String),
    FormMax(String),
    FormTrackers(String),
    FormIface(String),
    FormSeedTime(String),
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
        }
    }

    // ---- derived -----------------------------------------------------------

    pub fn count(&self, f: DlFilter) -> usize {
        self.items.iter().filter(|i| f.matches(i.status)).count()
    }

    pub fn visible_items(&self) -> Vec<&QueueItem> {
        self.items.iter().filter(|i| self.filter.matches(i.status)).collect()
    }

    pub fn selected_item(&self) -> Option<&QueueItem> {
        let id = self.selected.as_deref()?;
        self.items.iter().find(|i| i.id == id)
    }

    pub fn total_down(&self) -> u64 {
        self.items.iter().filter(|i| i.status == DownloadStatus::Downloading).map(|i| i.speed).sum()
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
        self.shown.get(&item.id).copied().unwrap_or(item.progress as f32)
    }

    pub fn animating(&self) -> bool {
        self.items.iter().any(|i| self.shown.get(&i.id).is_some_and(|s| (s - i.progress as f32).abs() > 0.0005))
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
        let live: HashSet<&str> = s.items.iter().map(|i| i.id.as_str()).collect();
        self.shown.retain(|k, _| live.contains(k.as_str()));
        self.samples.retain(|k, _| live.contains(k.as_str()));
        for it in &s.items {
            self.shown.entry(it.id.clone()).or_insert(it.progress as f32);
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

    /// Ease the drawn progress toward the real one (~150ms time constant).
    pub fn step_animation(&mut self, now: Instant) {
        let dt = self.last_frame.map(|t| now.saturating_duration_since(t).as_secs_f32()).unwrap_or(1.0 / 60.0).min(0.25);
        self.last_frame = Some(now);
        let k = 1.0 - (-dt / 0.15).exp();
        for it in &self.items {
            let target = it.progress as f32;
            let v = self.shown.entry(it.id.clone()).or_insert(target);
            *v += (target - *v) * k;
            if (target - *v).abs() < 0.0005 {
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
                    .or_else(|| self.history.iter().find(|h| h.id == id).map(|h| h.name.clone()));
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
                None => out.push(self.toast("That is not a magnet link, info hash or .torrent", true)),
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
                None => out.push(self.toast("Clipboard has no magnet link or .torrent", true)),
            },
            Message::FileHover(h) => self.file_hover = h,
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
            Message::DiskTick => out.push(Effect::CheckDisk(self.prefs.download_dir.clone())),
            Message::DiskFree(d) => self.disk = d,
            Message::Escape => {
                if self.confirm.is_some() {
                    self.confirm = None;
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
}
