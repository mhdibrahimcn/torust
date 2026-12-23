//! App state and the pure update function. No I/O here: `update` mutates the
//! state and returns `Effect`s that `main.rs` turns into engine calls. That
//! keeps everything below unit-testable without a running Queue.
use crate::links::Link;
use crate::motion;
use crate::prefs::{Desktop, FinishAction, Form, Prefs};
use crate::shell::progress::IconProgress;
use crate::shell::tray::{TrayAction, TrayView};
use torust::config::transfer::Transfer;
use torust::engine::bandwidth::{BandwidthStatus, SpeedLimits};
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
            Self::All => torust::i18n::tr("All"),
            Self::Active => torust::i18n::tr("Active"),
            Self::Queued => torust::i18n::tr("Queued"),
            Self::Paused => torust::i18n::tr("Paused"),
            Self::Failed => torust::i18n::tr("Failed"),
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

/// What `visible_results` depends on.
#[derive(Debug, Clone, PartialEq)]
struct VisKey {
    gen: u64,
    len: usize,
    ptr: usize,
    category: Option<SourceGroup>,
    sort: (SortKey, bool),
    hidden: Vec<String>,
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

/// The search page's empty state when no sources are set up (no
/// `indexers`, no `builtinIndexers`): title and body.
pub fn no_sources_text() -> (&'static str, &'static str) {
    (
        torust::i18n::tr("No search sources set up"),
        "Search uses indexers you add yourself: \"indexers\" in config.json, see torust help config. \
         Or turn the old built-in list back on with \"builtinIndexers\": true. Magnets, .torrent files and links still work.",
    )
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
    /// Speed limits in force (None: saved lists, read without an engine).
    pub bw: Option<SpeedState>,
    pub at: Instant,
}

/// The engine's speed limits: global ones in force, and per-torrent caps.
#[derive(Debug, Clone, Default)]
pub struct SpeedState {
    pub status: BandwidthStatus,
    pub torrents: HashMap<String, SpeedLimits>,
}

/// Editing one torrent's own speed caps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentLimitEdit {
    pub id: String,
    pub name: String,
    pub down: String,
    pub up: String,
    pub error: Option<String>,
}

/// How long "All downloads finished" waits before it acts.
pub const FINISH_COUNTDOWN: Duration = Duration::from_secs(30);

/// The countdown before the finish action runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finish {
    pub action: FinishAction,
    pub deadline: Instant,
    /// Whole seconds left, for the dialog (updated each tick).
    pub left: u64,
}

/// "Refresh link" for a direct download whose link stopped working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshLink {
    pub id: String,
    pub name: String,
    pub url: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum SearchUpdate {
    Results(Vec<TorrentResult>),
    Done(SourceReport),
    Finished,
}

#[derive(Debug, Clone)]
pub enum Notice {
    /// `small`: a direct download under `prefs::SMALL_DOWNLOAD` (its system
    /// notification is opt-in).
    Completed { name: String, small: bool, info: NoticeInfo },
    Failed { name: String, error: String, small: bool, info: NoticeInfo },
}

/// What a finished / failed download's notification says past its name, and
/// what its buttons open. Each part is left out when unknown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NoticeInfo {
    /// Bytes downloaded (a failed one: so far).
    pub bytes: Option<u64>,
    /// A failed one's full size.
    pub total: Option<u64>,
    /// Seconds from when it was added to when it finished or failed.
    pub secs: Option<u64>,
    /// The file, or a multi-file torrent's folder ("Open", "Show in folder").
    pub path: Option<PathBuf>,
}

impl NoticeInfo {
    /// Added at `added_ms` (unix ms), finished or failed at `end_ms`.
    pub fn span_ms(added_ms: i64, end_ms: i64) -> Option<u64> {
        (added_ms > 0 && end_ms >= added_ms).then(|| ((end_ms - added_ms) / 1000) as u64)
    }
}

/// The system notification's body: the name, then torust::i18n::tr("5.91 GB in 4m 12s ·
/// 23 MB/s avg") (a failed one: its error, then "1.20 GB of 5.91 GB in …").
pub fn notice_body(name: &str, error: Option<&str>, info: &NoticeInfo) -> String {
    use torust::util::format::{format_bytes, format_bytes_per_sec, format_eta_short};
    let mut out = name.to_string();
    if let Some(e) = error {
        out.push('\n');
        out.push_str(e);
    }
    let Some(bytes) = info.bytes.filter(|b| *b > 0) else { return out };
    let mut line = format_bytes(bytes);
    if let Some(total) = info.total.filter(|t| error.is_some() && *t > bytes) {
        line.push_str(&format!(" of {}", format_bytes(total)));
    }
    if let Some(secs) = info.secs.filter(|s| *s > 0) {
        line.push_str(&format!(" in {}", format_eta_short(Some(secs))));
        let rate = format_bytes_per_sec(bytes / secs);
        if !rate.is_empty() {
            line.push_str(&torust::i18n::trf(" · {rate} avg", &[&rate]));
        }
    }
    out.push('\n');
    out.push_str(&line);
    out
}

/// The notification's sound (when sounds are on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chime {
    Done,
    Problem,
}

/// Where a torrent shown in the picker comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum PickSource {
    Magnet(ParsedMagnet),
    /// A local .torrent file.
    File(PathBuf),
    /// An http(s) link to a .torrent.
    Link(String),
    /// A search result (magnet, or a .torrent link when it has none).
    Result(Box<TorrentResult>),
}

impl PickSource {
    /// What the picker calls it before the metadata arrives.
    pub fn label(&self) -> String {
        let s = match self {
            PickSource::Magnet(m) => m.name.clone().filter(|n| *n != m.info_hash).unwrap_or_else(|| m.info_hash.clone()),
            PickSource::File(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            PickSource::Link(u) => crate::links::url_name(u),
            PickSource::Result(r) => r.name.clone(),
        };
        crate::links::display_safe(&s)
    }
    /// Can be added before its file list is known (it has a magnet).
    pub fn has_magnet(&self) -> bool {
        match self {
            PickSource::Magnet(_) => true,
            PickSource::Result(r) => !r.magnet.is_empty(),
            _ => false,
        }
    }
    /// The search source the item is tagged with.
    pub fn source_id(&self) -> Option<String> {
        match self {
            PickSource::Result(r) => Some(r.source.clone()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PickStage {
    /// Waiting for the file list (from peers for a magnet).
    Loading,
    Ready(Box<TorrentPreview>),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DirCheck {
    Checking,
    Ok,
    Err(String),
}

/// A checkbox that can stand for a whole folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tri {
    Off,
    Partial,
    On,
}

/// "Choose files" for a torrent before it starts (every torrent entry point
/// goes through it, except batch adds).
#[derive(Debug, Clone)]
pub struct Picker {
    /// Results for an older picker (or attempt) are dropped.
    pub gen: u64,
    pub source: PickSource,
    pub label: String,
    pub stage: PickStage,
    /// The preview was sent to the engine (it waits while the engine starts).
    pub sent: bool,
    /// Loading for a while: offer to add without choosing.
    pub slow: bool,
    pub since: Instant,
    /// Turn of the loading spinner, 0..1.
    pub phase: f32,
    pub dir: PathBuf,
    pub dir_check: DirCheck,
    /// Free / total bytes on `dir`'s volume.
    pub disk: Option<(u64, u64)>,
    /// One per `TorrentPreview::files` entry.
    pub checked: Vec<bool>,
    /// Folder prefixes ("a/b") folded shut.
    pub collapsed: HashSet<String>,
    /// Make `dir` the download folder for later downloads too.
    pub make_default: bool,
    /// Opened from a link from outside (the footer counts the rest waiting).
    pub from_link: bool,
}

impl Picker {
    pub fn preview(&self) -> Option<&TorrentPreview> {
        match &self.stage {
            PickStage::Ready(p) => Some(p),
            _ => None,
        }
    }
    pub fn loading(&self) -> bool {
        self.stage == PickStage::Loading
    }
    pub fn selected_count(&self) -> usize {
        self.checked.iter().filter(|c| **c).count()
    }
    pub fn selected_bytes(&self) -> u64 {
        let Some(p) = self.preview() else { return 0 };
        p.files.iter().zip(&self.checked).filter(|(_, c)| **c).map(|(f, _)| f.size).sum()
    }
    /// Positions of the files under folder `prefix` ("a/b"), at any depth.
    pub fn folder_files(&self, prefix: &str) -> Vec<usize> {
        let Some(p) = self.preview() else { return vec![] };
        let pre = format!("{prefix}/");
        p.files.iter().enumerate().filter(|(_, f)| f.path.starts_with(&pre)).map(|(i, _)| i).collect()
    }
    pub fn folder_state(&self, prefix: &str) -> Tri {
        let v = self.folder_files(prefix);
        let on = v.iter().filter(|i| self.checked.get(**i).copied().unwrap_or(false)).count();
        match on {
            0 => Tri::Off,
            n if n == v.len() => Tri::On,
            _ => Tri::Partial,
        }
    }
    /// librqbit file ids to fetch; None = every file.
    pub fn only_files(&self) -> Option<Vec<usize>> {
        let p = self.preview()?;
        if self.checked.iter().all(|c| *c) {
            return None;
        }
        Some(p.files.iter().zip(&self.checked).filter(|(_, c)| **c).map(|(f, _)| f.index).collect())
    }
    /// The selection does not fit in the free space of `dir`.
    pub fn short_of_space(&self) -> bool {
        self.disk.is_some_and(|(free, _)| self.selected_bytes() > free)
    }
    /// A spinner shows: the file list or the folder check is pending.
    pub fn busy(&self) -> bool {
        self.loading() || self.dir_check == DirCheck::Checking
    }
    /// Only once the folder check passed (a folder still being checked may
    /// turn out unusable, and "use from now on" would save it).
    pub fn can_download(&self) -> bool {
        self.preview().is_some() && self.selected_count() > 0 && self.dir_check == DirCheck::Ok
    }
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

/// What a download's row shows in motion: numbers rolling toward the real
/// ones, the glint's phase, and when it last started (for "Connecting").
#[derive(Debug, Clone, Copy)]
pub struct Roll {
    /// Speed drawn (bytes/s).
    pub speed: f32,
    /// Smoothed speed (about one sample a second) the time left comes from.
    pub avg: f32,
    /// Time left the smoothed speed gives (s), counting down between
    /// snapshots; NaN = unknown.
    pub eta_target: f32,
    /// Time left drawn (s); NaN = unknown.
    pub eta: f32,
    /// Peers found drawn.
    pub found: f32,
    /// The glint's sweep position (0..1); its pace follows the speed.
    pub glint: f32,
    /// When it last started (added, resumed, app start, a slot freed up).
    pub since: Option<Instant>,
    /// Moved payload bytes since `since`.
    pub flowed: bool,
}

impl Roll {
    fn new(speed: f32, found: f32) -> Self {
        Self { speed, avg: speed, eta_target: f32::NAN, eta: f32::NAN, found, glint: 0.0, since: None, flowed: speed > 0.0 }
    }
    fn start(&mut self, now: Instant) {
        self.since = Some(now);
        self.flowed = false;
        self.speed = 0.0;
        self.avg = 0.0;
        self.eta = f32::NAN;
        self.eta_target = f32::NAN;
    }
}

/// A download just asked for, shown at the top of the list ("Starting…")
/// until its real row arrives.
#[derive(Debug, Clone, PartialEq)]
pub struct Starting {
    /// The info hash (lowercase) or URL its row will carry; empty when only
    /// the engine can tell (a .torrent file or link).
    pub key: String,
    pub name: String,
    pub http: bool,
    pub at: Instant,
    /// The engine answered "added" at this instant: the next list has it.
    pub added: Option<Instant>,
}

/// A torrent that just finished, kept in the list (green, with its check)
/// for `motion::FINISH_HOLD` before it leaves for History.
#[derive(Debug, Clone)]
pub struct Finishing {
    pub item: QueueItem,
    pub at: Instant,
}

/// The right-click menu of a download row, opened at `at` (window px).
#[derive(Debug, Clone, PartialEq)]
pub struct RowMenu {
    pub id: String,
    pub at: (f32, f32),
}

/// The inspector's Files tab: per-file progress of one torrent, read from
/// the engine only while the tab is on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct FileTab {
    pub id: String,
    /// None = no metadata yet (a magnet still asking peers).
    pub list: Option<FileList>,
    /// Per file: bytes arrived since the last read (its bar glints).
    pub moving: Vec<bool>,
}

/// Keep awake lets go after this long without a byte downloaded.
pub const AWAKE_IDLE: Duration = Duration::from_secs(180);

/// A pending overlay is dropped after this even if never confirmed.
pub const PENDING_MAX: Duration = Duration::from_secs(10);

/// A failed torrent's notice numbers, at `now_ms`.
pub fn failed_info(it: &QueueItem, now_ms: i64) -> NoticeInfo {
    NoticeInfo {
        bytes: Some(it.downloaded_bytes),
        total: (it.total_bytes > 0).then_some(it.total_bytes),
        secs: NoticeInfo::span_ms(it.added_at, now_ms),
        path: None,
    }
}

/// Completed / Failed notices recovered by diffing two snapshots (used when
/// the event stream lagged and dropped events). `seen` ids were already
/// announced; `path` finds a finished torrent on disk.
pub fn missed_notices(prev: &[QueueItem], next: &Snapshot, seen: &[String], path: impl Fn(&str) -> Option<PathBuf>) -> Vec<Notice> {
    let mut out = Vec::new();
    for p in prev {
        if seen.iter().any(|x| *x == p.id) {
            continue;
        }
        match next.items.iter().find(|i| i.id == p.id) {
            Some(n) if n.status == DownloadStatus::Failed && p.status != DownloadStatus::Failed => out.push(Notice::Failed {
                name: n.name.clone(),
                error: n.error.clone().unwrap_or_else(|| torust::i18n::tr("Failed").into()),
                small: false,
                info: failed_info(n, torust::util::format::now_unix_ms()),
            }),
            None => {
                let Some(h) = next.history.iter().find(|h| h.id == p.id) else { continue };
                let info = NoticeInfo {
                    bytes: Some(h.size_bytes),
                    secs: NoticeInfo::span_ms(p.added_at, h.completed_at),
                    path: path(&p.id),
                    ..Default::default()
                };
                out.push(Notice::Completed { name: p.name.clone(), small: false, info })
            }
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

/// Files that got bytes since the last read (same list order; a new or
/// different list has none moving yet).
fn files_moving(before: Option<&FileList>, now: &FileList) -> Vec<bool> {
    now.files
        .iter()
        .enumerate()
        .map(|(i, f)| before.and_then(|b| b.files.get(i)).is_some_and(|b| b.path == f.path && f.done > b.done && f.done < f.size))
        .collect()
}

/// A direct download's progress for its bar (finished = full, unknown size = 0).
pub fn http_progress(h: &HttpItem) -> f32 {
    if h.status == HttpStatus::Completed {
        1.0
    } else {
        h.fraction().unwrap_or(0.0) as f32
    }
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
    /// Point a failed / paused download at a new link (`replace_url`).
    Refresh { id: String, url: String },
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
    /// This app's own executable: what an AI agent's config runs (`<exe> mcp`).
    pub exe: Option<PathBuf>,
}

/// The local API AI agents talk to (`torust mcp`).
#[derive(Debug, Clone, Default, PartialEq)]
pub enum AgentStatus {
    /// "Allow AI agents" is off (or demo mode).
    #[default]
    Off,
    /// On, waiting for the engine or the port.
    Starting,
    Ready,
    /// It could not start: why.
    Failed(String),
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
    /// The lists as last saved, read while the engine starts.
    SavedLists(Box<Snapshot>),
    Notice(Notice),
    // downloads
    Filter(DlFilter),
    Select(String),
    Hover(String),
    Unhover(String),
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
    /// A magnet from the browser extension; its inbox file goes once the
    /// link was taken (not when the rate limit dropped it).
    InboxLink(String, crate::links::InboxAck),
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
    // AI agents
    /// The switches as they should be now (saved at once).
    AgentPerms(torust::config::agents::AgentPermissions),
    /// The local API started (the app shell keeps the handle), or why not.
    AgentApi(Result<torust::daemon::agent::AgentApi, String>),
    /// Something an agent did that the app shows or saves.
    AgentEvent(torust::daemon::agent::AgentEvent),
    /// Recount the agents connected (the app shell fills it in).
    AgentTick,
    /// Copy a setup command or config block.
    CopyCommand(String),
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
    // the torrent picker
    PickerResolved(u64, Result<Box<TorrentPreview>, String>),
    PickerSlow(u64),
    /// A file, by position in the preview's list.
    PickerToggle(usize),
    PickerToggleFolder(String),
    PickerAll(bool),
    PickerCollapse(String),
    PickerChangeDir,
    PickerDirPicked(u64, Option<PathBuf>),
    /// The folder check of the folder asked about: the folder (made
    /// absolute) or why it can't be used, and the free / total space there.
    PickerDirChecked(u64, PathBuf, Result<PathBuf, String>, Option<(u64, u64)>),
    PickerMakeDefault(bool),
    PickerConfirm,
    /// Add every file without waiting for the list (magnets only).
    PickerAddAll,
    PickerRetry,
    PickerCancel,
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
    Added { name: String, result: AddResult },
    // settings
    FormDir(String),
    FormMax(String),
    FormTrackers(String),
    FormIface(String),
    FormSeedTime(String),
    FormHttpConnections(String),
    FormHttpLimit(String),
    FormDownLimit(String),
    FormUpLimit(String),
    FormAltDown(String),
    FormAltUp(String),
    FormSchedOn(bool),
    /// Flip one day (`bandwidth::day_bit`) of the schedule.
    FormSchedDay(u8),
    FormSchedFrom(String),
    FormSchedTo(String),
    FormSeedRatio(String),
    FormPeerPort(String),
    FormUpnp(bool),
    FormOnFinish(FinishAction),
    /// Open at login, tray, notifications, keep awake (the whole group).
    FormDesktop(Desktop),
    FormLanguage(Option<torust::i18n::Lang>),
    PickDir,
    DirPicked(Option<PathBuf>),
    /// The new download folder passed the write check (or why it failed).
    DirApplied(Result<PathBuf, String>),
    /// Start-up check of the saved download folder.
    DirWritable(Result<PathBuf, String>),
    SaveSettings,
    Saved(Result<(), String>),
    NetApplied(Result<NetworkStatus, String>),
    /// Port / UPnP changes were applied (the session was rebuilt).
    TransferApplied(Result<NetworkStatus, String>),
    // speed, recheck, refreshed links, finish action
    ToggleAltSpeed,
    AskTorrentLimits(String),
    LimitDown(String),
    LimitUp(String),
    LimitSave,
    LimitCancel,
    Recheck(String),
    AskRefreshLink(String),
    RefreshUrl(String),
    RefreshSubmit,
    RefreshCancel,
    FinishTick(Instant),
    FinishCancel,
    FinishNow,
    // desktop shell
    PauseAll,
    ResumeAll,
    /// Handled by the app shell (window, quit); the rest map to messages.
    Tray(TrayAction),
    /// Whether this desktop has a tray to show an icon in.
    TrayHost(bool),
    AutostartDone(Result<(), String>),
    // misc
    Toast(String, bool),
    DismissToast(u64),
    Frame(Instant),
    DiskTick,
    DiskFree(Option<(u64, u64)>),
    Escape,
    Noop,
    // the row menu
    /// Where the last right press happened (window px); the row's own
    /// right press (`RowMenu`) follows it.
    Pointer(f32, f32),
    RowMenu(String),
    MenuClose,
    /// A menu item: close the menu, then run it.
    MenuPick(Box<Message>),
    /// A torrent's per-file progress for the Files tab.
    Files(String, Option<FileList>),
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
    /// Delete the inbox file of a browser-extension link the app took.
    InboxDone(crate::links::InboxAck),
    /// Read a torrent's file list for the picker (abortable).
    Preview { gen: u64, source: PickSource },
    /// Stop a running preview (the picker closed).
    CancelPreview,
    /// After a while, `PickerSlow(gen)`.
    PickerSlowLater(u64),
    /// Folder dialog for the picker, opened at `start`.
    PickDirFor { gen: u64, start: PathBuf },
    /// Create + write-test a folder and read its free space.
    CheckDirFor { gen: u64, dir: PathBuf },
    /// Add with the picker's choice: `only_files` None = all files.
    AddPicked { preview: Box<TorrentPreview>, source: Option<String>, dir: PathBuf, only_files: Option<Vec<usize>> },
    /// Add every file without a picker (batch adds, "Add all", "Add without choosing").
    AddDirect { source: PickSource, dir: PathBuf },
    ReadClipboard,
    WriteClipboard(String),
    OpenPath(PathBuf),
    PickTorrent,
    PickDir,
    /// Write-check a new download folder -> `DirApplied`.
    ApplyDir(PathBuf),
    /// Write-check the saved download folder -> `DirWritable`.
    CheckWritable(PathBuf),
    SavePrefs(Prefs),
    SetTrackers(Vec<String>),
    ApplyNetwork(Option<String>),
    /// Speed limits, schedule, seed ratio live; port / UPnP rebuild the
    /// session when they changed from `old`.
    ApplyTransfer { old: Box<Transfer>, new: Box<Transfer> },
    SetAltSpeed(bool),
    SetTorrentLimits { id: String, limits: SpeedLimits },
    /// Read a torrent's per-file progress (the Files tab is on screen).
    FileProgress(String),
    /// Hash a torrent's data again.
    Recheck(String),
    /// Every download finished: quit, sleep or shut down (after the countdown).
    Finish(FinishAction),
    /// The user picked this finish action: ask for any permission it needs.
    PrepareFinish(FinishAction),
    DismissLater(u64),
    CheckDisk(PathBuf),
    Http(HttpOp),
    LoadIntegration,
    /// Empty = every browser.
    InstallBrowsers(Vec<Browser>),
    UninstallBrowsers(Vec<Browser>),
    RegisterHandlers,
    /// Bring the window to the front (a link was opened from outside), and
    /// show it if it was hidden to the tray.
    Raise,
    /// A system notification. `sound`: None = silent. `open`: the finished
    /// download, for the Open and Show in folder buttons.
    Notify { title: String, body: String, sound: Option<Chime>, open: Option<PathBuf> },
    /// Write or remove the login entry.
    Autostart { on: bool, minimized: bool },
}

impl Effect {
    /// Runs on the torrent queue (so it waits while the engine starts).
    pub fn needs_engine(&self) -> bool {
        matches!(
            self,
            Effect::Pause(_)
                | Effect::Resume(_)
                | Effect::Retry(_)
                | Effect::Remove { .. }
                | Effect::ToggleSeed(_)
                | Effect::StartSeed(_)
                | Effect::RemoveHistory(_)
                | Effect::ClearHistory
                | Effect::AddPicked { .. }
                | Effect::AddDirect { .. }
                | Effect::Recheck(_)
                | Effect::SetTorrentLimits { .. }
        )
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
    /// Hidden to the tray (closed with "close to tray", or a login start).
    pub window_hidden: bool,
    /// The tray / menu bar icon is up (set by the app shell).
    pub tray_shown: bool,
    /// This desktop has a tray (None until checked; Linux needs a
    /// StatusNotifierItem host).
    pub tray_host: Option<bool>,
    /// The window can be hidden and shown again (not on Wayland).
    pub can_hide: bool,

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
    /// Bumped whenever `results` is rebuilt (invalidates `visible_cache`).
    pub results_gen: u64,
    visible_cache: std::sync::Mutex<Option<(VisKey, Vec<usize>)>>,
    pub marked: Vec<TorrentResult>,

    pub prefs: Prefs,
    /// Trackers / interface the engine currently runs with (start-up prefs
    /// until a change is applied); changes saved while it starts are applied
    /// when it is ready.
    pub engine_trackers: Vec<String>,
    pub engine_iface: Option<String>,
    /// Transfer settings the engine runs with (like `engine_trackers`).
    pub engine_transfer: Transfer,
    /// Speed limits in force (from the engine).
    pub bw: BandwidthStatus,
    /// "All downloads finished" countdown.
    pub finish: Option<Finish>,
    /// Downloads (torrent and direct) seen finishing in this run. Counted
    /// per id as it moves to history or Completed, not from list lengths:
    /// lists arrive at start-up, history is capped and entries get removed.
    pub completed: u64,
    /// `completed` when the queue last became busy (None = idle).
    pub busy_mark: Option<u64>,
    /// Last time a download moved bytes (or the queue became busy): keep
    /// awake only holds while this is recent.
    pub last_transfer: Option<Instant>,
    pub refresh: Option<RefreshLink>,
    /// Torrents' own speed caps (from the engine).
    pub torrent_limits: HashMap<String, SpeedLimits>,
    pub limit_edit: Option<TorrentLimitEdit>,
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
    pub agent_status: AgentStatus,
    /// `torust mcp` processes that called the local API in the last minute.
    pub agents_connected: usize,
    /// Links opened from outside, oldest first; the sheet shows the front.
    pub incoming: VecDeque<Incoming>,
    /// When recent outside links arrived (rate limit).
    pub link_times: VecDeque<Instant>,
    /// "Choose files" for the torrent being added.
    pub picker: Option<Picker>,
    pub picker_gen: u64,
    /// Engine work asked for while the engine starts, run on EngineReady.
    pub deferred: Vec<Effect>,

    /// Rolling numbers and motion clocks per download.
    pub rolls: HashMap<String, Roll>,
    /// The last frame (or list) time; loops are drawn at `now - epoch`.
    pub now: Instant,
    pub epoch: Instant,
    /// Downloads asked for whose rows have not arrived yet, newest last.
    pub starting: Vec<Starting>,
    /// Torrents that just finished, still shown.
    pub finishing: Vec<Finishing>,
    /// Direct downloads that just finished (their check and flash).
    pub http_done: HashMap<String, Instant>,
    pub menu: Option<RowMenu>,
    pub pointer: (f32, f32),
    /// Pause / resume / remove the engine did not carry out ("pause: name").
    pub refused: Vec<String>,
    /// Downloads the engine runs at once (0 = no limit), for a resume's
    /// first guess at Downloading or Queued.
    pub run_max: usize,
    /// The Files tab's list, while that tab is on screen.
    pub files: Option<FileTab>,
    /// The torrent whose files were last asked for.
    files_asked: Option<String>,
}

impl State {
    pub fn new(prefs: Prefs, source_info: Vec<SourceInfo>, engine: EngineState) -> Self {
        let run_max = crate::engine::effective_max_downloads(prefs.max_downloads, torust::engine::max_downloads_from_env());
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
            window_hidden: false,
            tray_shown: false,
            tray_host: None,
            can_hide: true,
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
            results_gen: 0,
            visible_cache: Default::default(),
            marked: vec![],
            form: Form::from_prefs(&prefs),
            engine_trackers: prefs.trackers.clone(),
            engine_iface: prefs.vpn_interface.clone(),
            engine_transfer: prefs.transfer.clone(),
            bw: BandwidthStatus { alt_active: prefs.transfer.bandwidth.alt_on, ..Default::default() },
            finish: None,
            completed: 0,
            busy_mark: None,
            last_transfer: None,
            refresh: None,
            torrent_limits: HashMap::new(),
            limit_edit: None,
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
            agent_status: AgentStatus::Off,
            agents_connected: 0,
            incoming: VecDeque::new(),
            link_times: VecDeque::new(),
            picker: None,
            picker_gen: 0,
            deferred: vec![],
            rolls: HashMap::new(),
            now: Instant::now(),
            epoch: Instant::now(),
            starting: vec![],
            finishing: vec![],
            http_done: HashMap::new(),
            menu: None,
            pointer: (0.0, 0.0),
            refused: vec![],
            run_max,
            files: None,
            files_asked: None,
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

    /// Torrents and direct downloads under the current filter, newest first
    /// (with torrents that just finished, under All and Active).
    pub fn visible_rows(&self) -> Vec<DlRow<'_>> {
        let mut v: Vec<DlRow<'_>> = self.items.iter().map(DlRow::Torrent).chain(self.http.iter().map(DlRow::Http)).collect();
        v.retain(|r| self.filter.matches(r.status()));
        if matches!(self.filter, DlFilter::All | DlFilter::Active) {
            v.extend(self.finishing.iter().map(|f| DlRow::Torrent(&f.item)));
        }
        v.sort_by_key(|r| std::cmp::Reverse(r.added_ms()));
        v
    }

    /// "Starting…" rows shown above the list (newest first).
    pub fn starting_rows(&self) -> Vec<&Starting> {
        if !matches!(self.filter, DlFilter::All | DlFilter::Active) {
            return vec![];
        }
        self.starting.iter().rev().collect()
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

    /// A direct download's drawn progress (0 while its size is unknown).
    pub fn shown_frac(&self, h: &HttpItem) -> f32 {
        let real = http_progress(h);
        if !self.window_focused {
            return real;
        }
        self.shown.get(&h.id).copied().unwrap_or(real)
    }

    /// Motion is on and can be seen (the window is in front).
    pub fn motion(&self) -> bool {
        self.prefs.desktop.motion && self.window_focused
    }

    /// Seconds on the motion clock (loops are drawn at this time).
    pub fn secs(&self) -> f32 {
        self.now.saturating_duration_since(self.epoch).as_secs_f32()
    }

    fn roll(&self, id: &str) -> Option<&Roll> {
        self.rolls.get(id).filter(|_| self.motion())
    }

    /// The speed to draw: rolling toward `real`.
    pub fn shown_speed(&self, id: &str, real: u64) -> u64 {
        self.roll(id).map(|r| r.speed.max(0.0).round() as u64).unwrap_or(real)
    }

    /// The time left to draw: from the smoothed speed, counting down
    /// between lists (the engine's own guess without motion).
    pub fn shown_eta(&self, id: &str, real: Option<u64>) -> Option<u64> {
        match self.roll(id) {
            Some(r) if r.eta.is_finite() => Some(r.eta.max(0.0).ceil() as u64),
            _ => real,
        }
    }

    /// Peers found so far, rolling up.
    pub fn shown_found(&self, id: &str, real: u32) -> u32 {
        self.roll(id).map(|r| r.found.max(0.0).round() as u32).unwrap_or(real)
    }

    /// The glint's position on a moving bar, None when it has none (not
    /// moving, or motion off).
    pub fn glint(&self, id: &str, moving: bool) -> Option<f32> {
        self.roll(id).filter(|_| moving).map(|r| r.glint)
    }

    /// Started (added, resumed, app start, a slot freed up) and no payload
    /// byte yet, for at most `motion::CONNECTING_MAX` (then it is just
    /// stalled). Values only: drawn with or without motion.
    pub fn connecting(&self, id: &str, active: bool) -> bool {
        active
            && self
                .rolls
                .get(id)
                .is_some_and(|r| !r.flowed && r.since.is_some_and(|t| self.now.saturating_duration_since(t) < motion::CONNECTING_MAX))
    }

    /// How long ago this torrent / direct download finished, while its
    /// finish is still shown.
    pub fn finished_age(&self, id: &str) -> Option<f32> {
        let at = self.finishing.iter().find(|f| f.item.id == id).map(|f| f.at).or_else(|| self.http_done.get(id).copied())?;
        Some(self.now.saturating_duration_since(at).as_secs_f32())
    }

    /// A row on screen moves: a glint, the connecting sweep, a number still
    /// rolling.
    fn rows_moving(&self) -> bool {
        let shown = |id: &str, ok: bool| ok || self.selected.as_deref() == Some(id);
        let torrents = self.items.iter().filter(|i| shown(&i.id, self.filter.matches(i.status))).any(|i| {
            let active = i.status == DownloadStatus::Downloading;
            (active && (i.speed > 0 || self.connecting(&i.id, true))) || self.rolls.get(&i.id).is_some_and(|r| !Self::settled(r, i.speed, i.peers_found))
        });
        let http = self.http.iter().filter(|h| shown(&h.id, self.filter.matches(http_status(h.status)))).any(|h| {
            let active = h.status == HttpStatus::Running;
            (active && (h.speed > 0 || self.connecting(&h.id, true))) || self.rolls.get(&h.id).is_some_and(|r| !Self::settled(r, h.speed, 0))
        });
        torrents || http
    }

    fn settled(r: &Roll, speed: u64, found: u32) -> bool {
        let eta = (r.eta.is_nan() && r.eta_target.is_nan()) || (r.eta - r.eta_target).abs() < motion::SNAP_SECS;
        r.speed == speed as f32 && r.found == found as f32 && eta
    }

    /// Frames only for what moves on screen: eased bars, glints, rolling
    /// numbers and loading shimmers on Downloads, the picker's spinner, the
    /// search placeholders; none while the window is in the background.
    pub fn animating(&self) -> bool {
        if !self.window_focused || self.window_hidden {
            return false;
        }
        if self.picker.as_ref().is_some_and(|p| p.busy()) {
            return true;
        }
        let m = self.prefs.desktop.motion;
        match self.view {
            View::Search => m && self.searching && self.results.is_empty(),
            View::Downloads => {
                let bars = self.items.iter().any(|i| self.shown.get(&i.id).is_some_and(|s| (s - i.progress as f32).abs() > EASE_SNAP))
                    || self.http.iter().any(|h| self.shown.get(&h.id).is_some_and(|s| (s - http_progress(h)).abs() > EASE_SNAP));
                bars || (m && (!self.starting.is_empty() || !self.finishing.is_empty() || !self.http_done.is_empty() || self.rows_moving()))
            }
            _ => false,
        }
    }

    /// The Settings form differs from the saved settings.
    pub fn settings_dirty(&self) -> bool {
        self.form != Form::from_prefs(&self.prefs)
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

    /// Results after category / source filters, in the chosen order. The
    /// order is computed once per change of the results, filters or sort
    /// (not on every view rebuild).
    pub fn visible_results(&self) -> Vec<&TorrentResult> {
        let mut hidden: Vec<String> = self.hidden_sources.iter().cloned().collect();
        hidden.sort_unstable();
        let key = VisKey {
            gen: self.results_gen,
            len: self.results.len(),
            ptr: self.results.as_ptr() as usize,
            category: self.category,
            sort: self.sort,
            hidden,
        };
        let mut cache = self.visible_cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.as_ref().is_none_or(|(k, _)| *k != key) {
            *cache = Some((key, self.order_results()));
        }
        let idx = &cache.as_ref().expect("just filled").1;
        idx.iter().filter_map(|i| self.results.get(*i)).collect()
    }

    /// Indexes into `results` for `visible_results`.
    fn order_results(&self) -> Vec<usize> {
        let mut groups: HashMap<&str, bool> = HashMap::new();
        let mut v: Vec<usize> = (0..self.results.len())
            .filter(|i| {
                let r = &self.results[*i];
                !self.hidden_sources.contains(&r.source)
                    && *groups.entry(r.source.as_str()).or_insert_with(|| self.category.is_none_or(|g| self.groups_of(&r.source).contains(&g)))
            })
            .collect();
        let (key, desc) = self.sort;
        let r = &self.results;
        if key == SortKey::Name {
            // lowercased once per row, not per comparison (stable, like sort_by)
            if desc {
                v.sort_by_cached_key(|i| std::cmp::Reverse(r[*i].name.to_lowercase()));
            } else {
                v.sort_by_cached_key(|i| r[*i].name.to_lowercase());
            }
            return v;
        }
        v.sort_by(|a, b| {
            let (a, b) = (&r[*a], &r[*b]);
            let o = match key {
                SortKey::Name => unreachable!("sorted above"),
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
        out.append(&mut self.deferred);
        self.sync_engine(&mut out);
        // A picker opened while the engine started gets its file list now.
        if let Some(p) = self.picker.as_mut().filter(|p| p.loading() && !p.sent) {
            p.sent = true;
            p.since = Instant::now();
            out.push(Effect::Preview { gen: p.gen, source: p.source.clone() });
            out.push(Effect::PickerSlowLater(p.gen));
        }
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
        if self.engine_transfer != self.prefs.transfer {
            let old = std::mem::replace(&mut self.engine_transfer, self.prefs.transfer.clone());
            out.push(Effect::ApplyTransfer { old: Box::new(old), new: Box::new(self.prefs.transfer.clone()) });
        }
    }

    /// A system notification for a finished / failed download: while the
    /// window is in the background (the in-app toast covers the rest), or
    /// always with "Even while torust is in front".
    fn notify(&self, notice: &Notice, out: &mut Vec<Effect>) {
        let d = &self.prefs.desktop;
        let background = self.window_hidden || !self.window_focused;
        let (title, body, small, chime, open) = match notice {
            Notice::Completed { name, small, info } => (torust::i18n::tr("Download finished"), notice_body(name, None, info), *small, Chime::Done, info.path.clone()),
            Notice::Failed { name, error, small, info } => (torust::i18n::tr("Download failed"), notice_body(name, Some(error), info), *small, Chime::Problem, None),
        };
        if self.engine != EngineState::Demo && d.notify && (!small || d.notify_small) && (background || d.notify_in_front) {
            out.push(Effect::Notify { title: title.to_string(), body, sound: d.notify_sound.then_some(chime), open });
        }
    }

    /// The close button hides the window instead of quitting.
    pub fn close_hides(&self) -> bool {
        self.prefs.desktop.close_to_tray && self.tray_shown && self.can_hide
    }

    /// Torrents and direct downloads that Pause all would stop.
    fn pausable(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|i| matches!(i.status, DownloadStatus::Downloading | DownloadStatus::Queued))
            .map(|i| i.id.clone())
            .chain(self.http.iter().filter(|h| matches!(h.status, HttpStatus::Running | HttpStatus::Queued)).map(|h| h.id.clone()))
            .collect()
    }

    fn resumable(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|i| i.status == DownloadStatus::Paused)
            .map(|i| i.id.clone())
            .chain(self.http.iter().filter(|h| h.status == HttpStatus::Paused).map(|h| h.id.clone()))
            .collect()
    }

    /// What the tray icon shows: the status bar's totals and which menu
    /// items apply.
    pub fn tray_view(&self) -> TrayView {
        let (down, up) = (crate::view::rate(self.total_down()), crate::view::rate(self.total_up()));
        let tooltip = match self.engine {
            EngineState::Failed(_) => "torust: engine offline".to_string(),
            _ => format!("torust\n↓ {down}  ↑ {up}"),
        };
        let pausable = self.items.iter().any(|i| matches!(i.status, DownloadStatus::Downloading | DownloadStatus::Queued))
            || self.http.iter().any(|h| matches!(h.status, HttpStatus::Running | HttpStatus::Queued));
        let resumable = self.items.iter().any(|i| i.status == DownloadStatus::Paused) || self.http.iter().any(|h| h.status == HttpStatus::Paused);
        let (tooltip, cancel) = match self.finish {
            Some(f) => (format!("torust: {} in {} s", f.action.doing(), f.left), Some(f.action.cancel_label())),
            None => (tooltip, None),
        };
        TrayView { tooltip, can_pause: pausable, can_resume: resumable, alt: self.bw.alt_active, cancel }
    }

    /// The app icon's progress: one bar over every unfinished download.
    pub fn icon_progress(&self) -> IconProgress {
        IconProgress::of(&crate::shell::progress::overall(&self.items, &self.http))
    }

    /// A torrent or direct download is transferring or waiting for a slot.
    pub fn busy(&self) -> bool {
        self.items.iter().any(|i| matches!(i.status, DownloadStatus::Downloading | DownloadStatus::Queued))
            || self.http.iter().any(|h| matches!(h.status, HttpStatus::Running | HttpStatus::Queued))
    }

    /// The saved `alt_on` is what a start without a schedule turns on: a
    /// manual "on" that still holds. Once the schedule has the alternative
    /// limits on, the engine drops the manual switch the next time the
    /// schedule changes (`AltSwitch`), so the saved "on" would come back
    /// at the next start with the schedule turned off. Clear it then.
    fn sync_alt_pref(&mut self, out: &mut Vec<Effect>) {
        if self.prefs.transfer.bandwidth.alt_on && self.bw.scheduled {
            self.prefs.transfer.bandwidth.alt_on = false;
            self.engine_transfer.bandwidth.alt_on = false;
            out.push(Effect::SavePrefs(self.prefs.clone()));
        }
    }

    /// Hold the keep-awake lock: something is downloading and moved bytes in
    /// the last `AWAKE_IDLE`. Stalled torrents (no peers) and torrents paused
    /// by a bound VPN interface going down let the computer sleep.
    pub fn holds_awake(&self, now: Instant) -> bool {
        if !self.busy() {
            return false;
        }
        let http = self.http.iter().any(|h| matches!(h.status, HttpStatus::Running | HttpStatus::Queued));
        if !http && self.engine == EngineState::Ready && !self.net.online {
            return false;
        }
        self.last_transfer.is_some_and(|t| now.saturating_duration_since(t) < AWAKE_IDLE)
    }

    /// Start the finish-action countdown when the queue goes idle after at
    /// least one download finished (pausing or failing everything is not
    /// "finished"); cancel it when something starts again.
    pub fn check_finished(&mut self, now: Instant) {
        if self.engine == EngineState::Demo {
            return;
        }
        if self.busy() {
            self.finish = None;
            if self.busy_mark.is_none() {
                self.busy_mark = Some(self.completed);
                // A fresh download is still finding peers: give it the
                // keep-awake window before it moves its first byte.
                self.last_transfer = Some(now);
            }
            return;
        }
        let Some(mark) = self.busy_mark.take() else { return };
        if self.completed > mark && self.prefs.on_finish != FinishAction::None && self.finish.is_none() {
            self.finish = Some(Finish { action: self.prefs.on_finish, deadline: now + FINISH_COUNTDOWN, left: FINISH_COUNTDOWN.as_secs() });
        }
    }

    /// The engine would start one more download now (as `Queue::resume`
    /// decides it).
    fn slot_free(&self, items: &[QueueItem]) -> bool {
        self.run_max == 0 || items.iter().filter(|i| i.status == DownloadStatus::Downloading).count() < self.run_max
    }

    /// A download (re)starts: its row shows "Connecting" until bytes flow.
    fn start_clock(&mut self, id: &str) {
        let now = Instant::now();
        self.now = self.now.max(now);
        self.rolls.entry(id.to_string()).or_insert_with(|| Roll::new(0.0, 0.0)).start(now);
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
        let mut refused = Vec::new();
        self.pending.retain(|id, p| {
            let confirmed = p.outstanding == 0 && p.done_at.is_some_and(|t| at >= t);
            if confirmed {
                // The engine finished the call and the list still disagrees:
                // it did not carry it out (the list now shows what is true).
                let item = s.items.iter().find(|i| i.id == *id);
                let word = match (p.op, item.map(|i| i.status)) {
                    (PendingOp::Paused, Some(DownloadStatus::Downloading | DownloadStatus::Queued)) => Some("pause"),
                    (PendingOp::Resumed, Some(DownloadStatus::Paused)) => Some("resume"),
                    (PendingOp::Removed, Some(_)) => Some("remove"),
                    _ => None,
                };
                if let (Some(w), Some(it)) = (word, item) {
                    refused.push(format!("Couldn't {w} {}", it.name));
                }
            }
            !confirmed && at.saturating_duration_since(p.since) < PENDING_MAX
        });
        self.refused.extend(refused);
        let slots = self.slot_free(&s.items);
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
                            (PendingOp::Resumed, DownloadStatus::Paused) => {
                                it.status = if slots { DownloadStatus::Downloading } else { DownloadStatus::Queued };
                            }
                            (PendingOp::Retried, DownloadStatus::Failed) => {
                                it.status = if slots { DownloadStatus::Downloading } else { DownloadStatus::Queued };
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

    /// The Downloads list is on screen with motion (finishes are shown).
    fn list_in_view(&self) -> bool {
        self.motion() && !self.window_hidden && self.view == View::Downloads && matches!(self.filter, DlFilter::All | DlFilter::Active)
    }

    /// Rolls follow a fresh list: the smoothed speed and time left (about
    /// once a second), the first payload bytes end "Connecting", and a
    /// start (new, or into the running state from another) starts its
    /// clock. `was_active`: None = not in the last list.
    #[allow(clippy::too_many_arguments)]
    fn track_roll(&mut self, id: &str, was_active: Option<bool>, active: bool, speed: u64, found: u32, moved: bool, left: Option<u64>, sample: bool) {
        let now = self.now;
        let r = self.rolls.entry(id.to_string()).or_insert_with(|| Roll::new(speed as f32, found as f32));
        // added, app start, resumed from the tray or "Resume all", a slot freed up
        if active && speed == 0 && was_active != Some(true) {
            r.start(now);
        }
        if active && (speed > 0 || moved) {
            r.flowed = true;
        }
        if !active {
            r.avg = 0.0;
            r.eta_target = f32::NAN;
            return;
        }
        if sample {
            r.avg = if r.avg <= 0.0 { speed as f32 } else { r.avg + motion::ETA_ALPHA * (speed as f32 - r.avg) };
            r.eta_target = match left {
                Some(0) => 0.0,
                Some(l) if r.avg >= 1.0 => l as f32 / r.avg,
                _ => f32::NAN,
            };
            if r.eta.is_nan() {
                r.eta = r.eta_target;
            }
        }
    }

    /// Without motion every rolling number is its real value.
    fn snap_rolls(&mut self) {
        for it in &self.items {
            if let Some(r) = self.rolls.get_mut(&it.id) {
                r.speed = if it.status == DownloadStatus::Downloading { it.speed as f32 } else { 0.0 };
                r.found = it.peers_found as f32;
                r.eta = r.eta_target;
            }
        }
        for h in &self.http {
            if let Some(r) = self.rolls.get_mut(&h.id) {
                r.speed = if h.status == HttpStatus::Running { h.speed as f32 } else { 0.0 };
                r.eta = r.eta_target;
            }
        }
    }

    pub fn apply_snapshot(&mut self, mut s: Snapshot) {
        self.overlay_pending(&mut s);
        self.now = self.now.max(s.at);
        let sample = self.last_sample.is_none_or(|t| s.at.saturating_duration_since(t) >= Duration::from_millis(900));
        if sample {
            self.last_sample = Some(s.at);
        }
        // Torrents that left the queue for history finished just now; on
        // screen they stay a moment, green, before they go.
        let finished: Vec<QueueItem> =
            self.items.iter().filter(|p| !s.items.iter().any(|i| i.id == p.id) && s.history.iter().any(|h| h.id == p.id)).cloned().collect();
        self.completed += finished.len() as u64;
        if self.list_in_view() {
            for mut it in finished {
                if self.finishing.iter().any(|f| f.item.id == it.id) {
                    continue;
                }
                it.status = DownloadStatus::Completed;
                it.progress = 1.0;
                it.downloaded_bytes = it.total_bytes;
                it.speed = 0;
                it.eta = None;
                self.finishing.push(Finishing { item: it, at: self.now });
            }
        }
        let now = self.now;
        self.finishing.retain(|f| now.saturating_duration_since(f.at) < motion::FINISH_HOLD && !s.items.iter().any(|i| i.id == f.item.id));
        self.match_starting(&s);

        let live: HashSet<&str> = s
            .items
            .iter()
            .map(|i| i.id.as_str())
            .chain(self.http.iter().map(|h| h.id.as_str()))
            .chain(self.finishing.iter().map(|f| f.item.id.as_str()))
            .collect();
        self.shown.retain(|k, _| live.contains(k.as_str()));
        self.samples.retain(|k, _| live.contains(k.as_str()));
        self.rolls.retain(|k, _| live.contains(k.as_str()));
        if self.selected.as_deref().is_some_and(|id| !live.contains(id)) {
            self.selected = None;
        }
        // Unfocused windows draw no eased frames, so keep `shown` current too.
        let easing = self.view == View::Downloads && self.motion();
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
        for it in &s.items {
            let was = self.items.iter().find(|p| p.id == it.id).map(|p| p.status == DownloadStatus::Downloading);
            let active = it.status == DownloadStatus::Downloading;
            let left = (it.total_bytes > 0).then(|| it.total_bytes.saturating_sub(it.downloaded_bytes));
            self.track_roll(&it.id, was, active, it.speed, it.peers_found, false, left, sample);
        }
        if self.menu.as_ref().is_some_and(|m| !s.items.iter().any(|i| i.id == m.id) && !self.is_http(&m.id)) {
            self.menu = None;
        }
        if s.items.iter().any(|i| i.status == DownloadStatus::Downloading && i.speed > 0) {
            self.last_transfer = Some(Instant::now());
        }
        self.items = s.items;
        self.seeds = s.seeds;
        self.history = s.history;
        self.net = s.net;
        if let Some(b) = s.bw {
            self.bw = b.status;
            self.torrent_limits = b.torrents;
        }
        self.check_finished(Instant::now());
    }

    /// A fresh list from the HTTP queue: speed samples (1/s) and selection.
    pub fn apply_http(&mut self, items: Vec<HttpItem>, at: Instant) {
        let listed = self.last_http_sample.is_some();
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
        // Finished since the last list (a short one can go from absent to
        // Completed between two lists; the first list is yesterday's).
        let done = items
            .iter()
            .filter(|n| n.status == HttpStatus::Completed)
            .filter(|n| match self.http.iter().find(|o| o.id == n.id) {
                Some(o) => o.status != HttpStatus::Completed,
                None => listed,
            })
            .count();
        self.completed += done as u64;
        if items.iter().any(|i| i.status == HttpStatus::Running && i.speed > 0) {
            self.last_transfer = Some(Instant::now());
        }
        self.now = self.now.max(at);
        let now = self.now;
        // just finished: its check pops and the row flashes
        if self.list_in_view() {
            for n in items.iter().filter(|n| n.status == HttpStatus::Completed) {
                if self.http.iter().any(|o| o.id == n.id && o.status != HttpStatus::Completed) {
                    self.http_done.insert(n.id.clone(), now);
                }
            }
        }
        self.http_done.retain(|id, t| now.saturating_duration_since(*t) < motion::FINISH_HOLD && items.iter().any(|n| n.id == *id));
        self.starting.retain(|p| {
            let arrived = p.http && (items.iter().any(|n| n.url() == p.key) || p.added.is_some_and(|t| at >= t));
            !arrived && now.saturating_duration_since(p.at) < motion::STARTING_MAX
        });
        for id in &gone {
            self.shown.remove(id);
            self.rolls.remove(id);
        }
        let easing = self.view == View::Downloads && self.motion();
        for n in &items {
            let real = http_progress(n);
            let v = self.shown.entry(n.id.clone()).or_insert(real);
            if !easing {
                *v = real;
            }
            let old = self.http.iter().find(|o| o.id == n.id);
            let was = old.map(|o| o.status == HttpStatus::Running);
            let moved = old.is_some_and(|o| n.downloaded > o.downloaded);
            let left = n.total.map(|t| t.saturating_sub(n.downloaded));
            self.track_roll(&n.id, was, n.status == HttpStatus::Running, n.speed, 0, moved, left, sample);
        }
        self.http = items;
        if !self.motion() {
            self.snap_rolls();
        }
        if self.menu.as_ref().is_some_and(|m| !self.items.iter().any(|i| i.id == m.id) && !self.is_http(&m.id)) {
            self.menu = None;
        }
        self.check_finished(Instant::now());
    }

    /// Placeholders whose rows arrived leave: by info hash, the engine's
    /// "added" (the list after it has the row), or a row the list did not
    /// have before (for adds whose hash only the engine knows).
    fn match_starting(&mut self, s: &Snapshot) {
        if self.starting.iter().all(|p| p.http) {
            return;
        }
        let has = |key: &str| s.items.iter().any(|i| i.id.eq_ignore_ascii_case(key)) || s.seeds.iter().any(|x| x.id.eq_ignore_ascii_case(key));
        let keyed: Vec<String> = self.starting.iter().filter(|p| !p.http && !p.key.is_empty()).map(|p| p.key.clone()).collect();
        let fresh = s
            .items
            .iter()
            .filter(|i| !self.items.iter().any(|p| p.id == i.id) && !keyed.iter().any(|k| i.id.eq_ignore_ascii_case(k)))
            .count();
        let (at, now) = (s.at, self.now);
        self.starting.retain(|p| p.http || !((!p.key.is_empty() && has(&p.key)) || p.added.is_some_and(|t| at >= t)));
        for _ in 0..fresh {
            match self.starting.iter().position(|p| !p.http && p.key.is_empty()) {
                Some(i) => {
                    self.starting.remove(i);
                }
                None => break,
            }
        }
        self.starting.retain(|p| now.saturating_duration_since(p.at) < motion::STARTING_MAX);
    }

    /// The torrent whose Files tab is on screen.
    pub fn files_tab(&self) -> Option<&str> {
        if self.view != View::Downloads || self.tab != InspTab::Files || self.window_hidden {
            return None;
        }
        self.selected_item().map(|i| i.id.as_str())
    }

    /// Per-file progress is read only for the torrent whose Files tab is on
    /// screen: when the tab shows up, then with each engine snapshot. The
    /// list is dropped when the tab goes away.
    fn ask_files(&mut self, tick: bool, out: &mut Vec<Effect>) {
        let want = self.files_tab().map(str::to_string);
        if self.files.as_ref().is_some_and(|f| Some(&f.id) != want.as_ref()) {
            self.files = None;
        }
        if let Some(id) = want.as_ref().filter(|w| tick || self.files_asked.as_ref() != Some(*w)) {
            out.push(Effect::FileProgress(id.clone()));
        }
        self.files_asked = want;
    }

    /// Adds just asked for get their "Starting…" row at once (not when
    /// they can't run: demo, a failed engine, direct downloads still
    /// starting).
    fn note_starting(&mut self, out: &[Effect]) {
        let torrents = matches!(self.engine, EngineState::Ready | EngineState::Starting);
        for e in out {
            let (key, name, http) = match e {
                Effect::AddPicked { preview, .. } if torrents => {
                    let name = if preview.name.is_empty() { preview.info_hash.clone() } else { preview.name.clone() };
                    (preview.info_hash.to_ascii_lowercase(), crate::links::display_safe(&name), false)
                }
                Effect::AddDirect { source, .. } if torrents => {
                    let key = match source {
                        PickSource::Magnet(m) => m.info_hash.to_ascii_lowercase(),
                        PickSource::Result(r) if !r.magnet.is_empty() && !r.info_hash.starts_with(LINK_KEY) => r.info_hash.to_ascii_lowercase(),
                        _ => String::new(),
                    };
                    (key, source.label(), false)
                }
                Effect::Http(HttpOp::Add(req)) if self.http_ready => {
                    (req.url.clone(), crate::links::display_safe(&crate::links::url_name(&req.url)), true)
                }
                _ => continue,
            };
            let listed = !key.is_empty()
                && if http {
                    self.http.iter().any(|h| h.url() == key)
                } else {
                    self.items.iter().any(|i| i.id.eq_ignore_ascii_case(&key)) || self.seeds.iter().any(|x| x.id.eq_ignore_ascii_case(&key))
                };
            if listed || (!key.is_empty() && self.starting.iter().any(|p| p.key == key)) {
                continue;
            }
            self.starting.push(Starting { key, name, http, at: Instant::now(), added: None });
        }
    }

    /// The engine answered an add: a failed one's placeholder goes now, an
    /// added one's with the next list. Matched by name, else the oldest
    /// placeholder only the engine can name (a .torrent file or link).
    fn answer_starting(&mut self, name: &str, added: bool) {
        let name = crate::links::display_safe(name);
        let open = |p: &Starting| p.added.is_none();
        let Some(i) = self
            .starting
            .iter()
            .position(|p| open(p) && p.name == name)
            .or_else(|| self.starting.iter().position(|p| open(p) && !p.http && p.key.is_empty()))
        else {
            return;
        };
        if added {
            self.starting[i].added = Some(Instant::now());
        } else {
            self.starting.remove(i);
        }
    }

    /// A link from outside: torrents open the picker, web links download.
    fn route_link(&mut self, link: Link, out: &mut Vec<Effect>) {
        match link {
            Link::Magnet(m) => self.open_picker(PickSource::Magnet(m), true, out),
            Link::TorrentFile(p) => self.open_picker(PickSource::File(p), true, out),
            Link::TorrentUrl(u) => self.open_picker(PickSource::Link(u), true, out),
            Link::Http(u) => out.push(Effect::Http(HttpOp::Add(DownloadRequest { source: Some("link".into()), ..DownloadRequest::new(u) }))),
        }
    }

    /// "Add all": every link at once, torrents with all their files.
    fn add_link_directly(&mut self, link: Link, out: &mut Vec<Effect>) {
        let dir = self.prefs.download_dir.clone();
        match link {
            Link::Magnet(m) => out.push(Effect::AddDirect { source: PickSource::Magnet(m), dir }),
            Link::TorrentFile(p) => out.push(Effect::AddDirect { source: PickSource::File(p), dir }),
            Link::TorrentUrl(u) => out.push(Effect::AddDirect { source: PickSource::Link(u), dir }),
            Link::Http(u) => out.push(Effect::Http(HttpOp::Add(DownloadRequest { source: Some("link".into()), ..DownloadRequest::new(u) }))),
        }
    }

    /// The picker is the confirmation for a torrent link from outside: the
    /// front torrent link opens it as soon as no picker is showing. Web
    /// links wait in the "Add download?" sheet.
    fn pump_incoming(&mut self, out: &mut Vec<Effect>) {
        if self.picker.is_some() {
            return;
        }
        if self.incoming.front().is_some_and(|i| !matches!(i.link, Link::Http(_))) {
            if let Some(i) = self.incoming.pop_front() {
                self.route_link(i.link, out);
            }
        }
    }

    /// Show "Choose files" for a torrent (replacing a picker already open).
    fn open_picker(&mut self, source: PickSource, from_link: bool, out: &mut Vec<Effect>) {
        if self.picker.take().is_some() {
            out.push(Effect::CancelPreview);
        }
        self.picker_gen += 1;
        let gen = self.picker_gen;
        let dir = self.prefs.download_dir.clone();
        let mut p = Picker {
            gen,
            label: source.label(),
            source,
            stage: PickStage::Loading,
            sent: false,
            slow: false,
            since: Instant::now(),
            phase: 0.0,
            dir: dir.clone(),
            dir_check: DirCheck::Checking,
            disk: None,
            checked: vec![],
            collapsed: HashSet::new(),
            make_default: false,
            from_link,
        };
        match &self.engine {
            EngineState::Ready | EngineState::Demo => {
                p.sent = true;
                out.push(Effect::Preview { gen, source: p.source.clone() });
                out.push(Effect::PickerSlowLater(gen));
            }
            // sent by engine_ready
            EngineState::Starting => {}
            EngineState::Failed(e) => p.stage = PickStage::Failed(crate::engine::not_ready_text(false, Some(e))),
        }
        out.push(Effect::CheckDirFor { gen, dir });
        self.picker = Some(p);
    }

    fn close_picker(&mut self, out: &mut Vec<Effect>) {
        if let Some(p) = self.picker.take() {
            if p.loading() && p.sent {
                out.push(Effect::CancelPreview);
            }
        }
        self.pump_incoming(out);
    }

    /// The open picker, when `gen` is its generation.
    fn picker_at(&mut self, gen: u64) -> Option<&mut Picker> {
        self.picker.as_mut().filter(|p| p.gen == gen)
    }

    /// Make `dir` (already write-checked) the download folder: saved, sent
    /// to the direct-download queue, shown in the sidebar.
    fn set_download_dir(&mut self, dir: PathBuf, out: &mut Vec<Effect>) {
        self.form.download_dir = dir.to_string_lossy().into_owned();
        if self.prefs.download_dir == dir {
            return;
        }
        self.prefs.download_dir = dir.clone();
        out.push(Effect::SavePrefs(self.prefs.clone()));
        out.push(Effect::CheckDisk(dir.clone()));
        out.push(Effect::Http(HttpOp::Configure {
            connections: self.prefs.http_connections,
            speed_limit: self.prefs.http_speed_limit,
            dir: dir.clone(),
        }));
        let shown = crate::view::short_dir(&dir.to_string_lossy());
        out.push(self.toast(format!("New downloads go to {shown}"), false));
    }

    /// Validate and apply the Settings form. A changed download folder is
    /// write-checked first and applied by `DirApplied`.
    fn save_settings(&mut self, out: &mut Vec<Effect>) -> Result<(), String> {
        let mut p = self.form.to_prefs(&self.prefs)?;
        self.form_error = None;
        let new_dir = p.download_dir.clone();
        let dir_changed = new_dir != self.prefs.download_dir;
        p.download_dir = self.prefs.download_dir.clone();
        torust::i18n::set(p.language.unwrap_or_else(torust::i18n::Lang::system));
        let old = std::mem::replace(&mut self.prefs, p.clone());
        self.form = Form::from_prefs(&p);
        if old != p {
            out.push(Effect::SavePrefs(p.clone()));
        }
        // While the engine starts this waits for EngineReady.
        if self.engine_ok() {
            self.sync_engine(out);
        }
        if (old.http_connections, old.http_speed_limit) != (p.http_connections, p.http_speed_limit) {
            out.push(Effect::Http(HttpOp::Configure { connections: p.http_connections, speed_limit: p.http_speed_limit, dir: p.download_dir.clone() }));
        }
        if dir_changed {
            self.form.download_dir = new_dir.to_string_lossy().into_owned();
            out.push(Effect::ApplyDir(new_dir));
        }
        let (a, b) = (&old.desktop, &p.desktop);
        if a.open_at_login != b.open_at_login || (b.open_at_login && a.start_minimized != b.start_minimized) {
            out.push(Effect::Autostart { on: b.open_at_login, minimized: b.start_minimized });
        }
        let note = if old.max_downloads != p.max_downloads {
            "Settings saved. Max downloads applies after a restart"
        } else {
            "Settings saved"
        };
        out.push(self.toast(note, false));
        Ok(())
    }

    /// Links from argv, a second launch or the OS: each valid one waits for
    /// "Add download?"; bad ones and a flood past the rate limit are dropped.
    /// Returns how many the rate limit dropped.
    fn links_opened(&mut self, batch: Vec<String>, now: Instant, out: &mut Vec<Effect>) -> usize {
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
        dropped
    }

    /// Ease the drawn progress toward the real one (~150ms time constant).
    pub fn step_animation(&mut self, now: Instant) {
        let dt = self.last_frame.map(|t| now.saturating_duration_since(t).as_secs_f32()).unwrap_or(1.0 / 60.0).min(0.25);
        self.last_frame = Some(now);
        let k = 1.0 - (-dt / 0.15).exp();
        if let Some(p) = self.picker.as_mut().filter(|p| p.busy()) {
            p.phase = (now.saturating_duration_since(p.since).as_secs_f32() / 0.8).fract();
        }
        self.now = self.now.max(now);
        let bars = self
            .items
            .iter()
            .map(|i| (&i.id, i.progress as f32))
            .chain(self.finishing.iter().map(|f| (&f.item.id, 1.0)))
            .chain(self.http.iter().map(|h| (&h.id, http_progress(h))));
        for (id, target) in bars {
            let Some(v) = self.shown.get_mut(id) else { continue };
            *v += (target - *v) * k;
            if (target - *v).abs() < EASE_SNAP {
                *v = target;
            }
        }
        self.step_rolls(dt);
        let now = self.now;
        self.finishing.retain(|f| now.saturating_duration_since(f.at) < motion::FINISH_HOLD);
        self.http_done.retain(|_, t| now.saturating_duration_since(*t) < motion::FINISH_HOLD);
        self.starting.retain(|p| now.saturating_duration_since(p.at) < motion::STARTING_MAX);
        if !self.animating() {
            self.last_frame = None;
        }
    }

    /// Roll the numbers toward the real ones and run the glints.
    fn step_rolls(&mut self, dt: f32) {
        if !self.prefs.desktop.motion {
            self.snap_rolls();
            return;
        }
        let targets = self
            .items
            .iter()
            .map(|i| (&i.id, i.status == DownloadStatus::Downloading, i.speed, i.peers_found))
            .chain(self.http.iter().map(|h| (&h.id, h.status == HttpStatus::Running, h.speed, 0)));
        for (id, active, speed, found) in targets {
            let Some(r) = self.rolls.get_mut(id) else { continue };
            let speed = if active { speed as f32 } else { 0.0 };
            r.speed = motion::roll(r.speed, speed, dt, motion::ROLL_TAU, motion::SNAP_SPEED);
            r.found = motion::roll(r.found, found as f32, dt, motion::ROLL_TAU, motion::SNAP_COUNT);
            if r.eta_target.is_finite() {
                r.eta_target = (r.eta_target - dt).max(0.0);
            }
            r.eta = if r.eta.is_nan() || r.eta_target.is_nan() { r.eta_target } else { motion::roll(r.eta, r.eta_target, dt, motion::ETA_TAU, motion::SNAP_SECS) };
            if active && speed > 0.0 {
                r.glint = (r.glint + dt / motion::glint_period(speed)).fract();
            }
        }
    }

    fn recompute_results(&mut self) {
        let mut per: HashMap<&str, HashSet<&str>> = HashMap::new();
        for r in &self.raw {
            per.entry(r.info_hash.as_str()).or_default().insert(r.source.as_str());
        }
        self.also = per.into_iter().map(|(k, v)| (k.to_string(), v.len().saturating_sub(1))).collect();
        self.results = torust::sources::dedupe_results(self.raw.clone());
        self.results_gen += 1;
    }

    fn start_search(&mut self, out: &mut Vec<Effect>) {
        let q = self.query.trim().to_string();
        self.generation += 1;
        self.searching = true;
        self.searched = Some(q.clone());
        self.raw.clear();
        self.results.clear();
        self.results_gen += 1;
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
            AddRequest::Magnet(m) => self.open_picker(PickSource::Magnet(m), false, out),
            AddRequest::TorrentFile(p) => self.open_picker(PickSource::File(p), false, out),
            AddRequest::TorrentLink(u) => self.open_picker(PickSource::Link(u), false, out),
            AddRequest::Http(u) => out.push(Effect::Http(HttpOp::Add(DownloadRequest::new(u)))),
        }
    }

    pub fn update(&mut self, msg: Message) -> Vec<Effect> {
        let counting = self.finish.is_some();
        let tick = matches!(msg, Message::Snapshot(_));
        let mut out = self.update_msg(msg);
        self.note_starting(&out);
        self.ask_files(tick, &mut out);
        // The countdown just started: the window may be in the tray or behind
        // another app, so bring it up and say so where it shows.
        if let (false, Some(f)) = (counting, self.finish) {
            if self.window_hidden || !self.window_focused {
                out.push(Effect::Notify {
                    title: format!("{} in {} s", f.action.doing(), f.left),
                    body: "All downloads finished. Open torust to cancel.".into(),
                    sound: None,
                    open: None,
                });
            }
            out.push(Effect::Raise);
        }
        // Adds and list actions wait for the engine instead of failing.
        if self.engine == EngineState::Starting && out.iter().any(Effect::needs_engine) {
            let (wait, now): (Vec<Effect>, Vec<Effect>) = out.into_iter().partition(Effect::needs_engine);
            self.deferred.extend(wait);
            out = now;
        }
        out
    }

    fn update_msg(&mut self, msg: Message) -> Vec<Effect> {
        let mut out = Vec::new();
        match msg {
            Message::Nav(v) => {
                // Leaving Settings saves what was changed there (never lost quietly).
                if self.view == View::Settings && v != View::Settings && self.settings_dirty() {
                    if let Err(e) = self.save_settings(&mut out) {
                        out.push(self.toast(format!("Settings not saved: {e}"), true));
                    }
                }
                let entering = self.view != v;
                self.view = v;
                if v == View::Settings && entering {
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
                // Each says why it could not run.
                out.append(&mut self.deferred);
                self.starting.retain(|p| p.http);
                if let Some(p) = self.picker.as_mut().filter(|p| p.loading()) {
                    p.stage = PickStage::Failed(crate::engine::not_ready_text(false, Some(&e)));
                }
                out.push(self.toast(format!("Engine failed to start: {e}"), true));
            }
            Message::Snapshot(s) => {
                self.apply_snapshot(*s);
                self.sync_alt_pref(&mut out);
                for text in std::mem::take(&mut self.refused) {
                    out.push(self.toast(text, true));
                }
            }
            // Only until the engine's own lists arrive.
            Message::SavedLists(s) => {
                if self.engine == EngineState::Starting && self.items.is_empty() && self.seeds.is_empty() && self.history.is_empty() {
                    self.apply_snapshot(Snapshot { net: self.net.clone(), ..*s });
                }
            }
            Message::Notice(n) => {
                self.notify(&n, &mut out);
                out.push(match n {
                    Notice::Completed { name, .. } => self.toast(format!("Finished: {name}"), false),
                    Notice::Failed { name, error, .. } => self.toast(format!("{name}: {error}"), true),
                });
            }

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
            // Downloading at once when a slot is free (as the engine
            // decides), so the row goes straight to "Connecting".
            Message::Resume(id) => {
                let slot = self.slot_free(&self.items);
                let found = self.items.iter_mut().find(|i| i.id == id && i.status == DownloadStatus::Paused).map(|it| {
                    it.status = if slot { DownloadStatus::Downloading } else { DownloadStatus::Queued };
                });
                if found.is_some() && slot {
                    self.start_clock(&id);
                }
                self.expect(&id, PendingOp::Resumed);
                out.push(Effect::Resume(id));
            }
            Message::Retry(id) => {
                let slot = self.slot_free(&self.items);
                let found = self.items.iter_mut().find(|i| i.id == id).map(|it| {
                    it.status = if slot { DownloadStatus::Downloading } else { DownloadStatus::Queued };
                    it.error = None;
                });
                if found.is_some() && slot {
                    self.start_clock(&id);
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
            Message::LinksOpened(batch) => {
                self.links_opened(batch, Instant::now(), &mut out);
                self.pump_incoming(&mut out);
            }
            Message::InboxLink(url, ack) => {
                if self.links_opened(vec![url], Instant::now(), &mut out) == 0 {
                    out.push(Effect::InboxDone(ack));
                }
                self.pump_incoming(&mut out);
            }
            Message::IncomingAdd => {
                if let Some(i) = self.incoming.pop_front() {
                    self.route_link(i.link, &mut out);
                }
                self.pump_incoming(&mut out);
            }
            Message::IncomingAddAll => {
                let all = std::mem::take(&mut self.incoming);
                let n = all.len();
                for i in all {
                    self.add_link_directly(i.link, &mut out);
                }
                if n > 1 {
                    out.push(self.toast(format!("Adding {n} downloads"), false));
                }
            }
            Message::IncomingSkip => {
                self.incoming.pop_front();
                self.pump_incoming(&mut out);
            }
            Message::IntegrationLoaded(i) => self.integration = i,
            Message::AgentPerms(p) => {
                if p == self.prefs.agents {
                    return out;
                }
                let was = self.prefs.agents.enabled;
                self.prefs.agents = p;
                out.push(Effect::SavePrefs(self.prefs.clone()));
                if was != p.enabled {
                    if !p.enabled {
                        self.agents_connected = 0;
                    }
                    let note = if p.enabled { "AI agents can use torust" } else { "AI agents turned off: the local API is closed" };
                    out.push(self.toast(note, false));
                }
            }
            Message::AgentApi(Ok(_)) => {
                if self.prefs.agents.enabled {
                    self.agent_status = AgentStatus::Ready;
                }
            }
            Message::AgentApi(Err(e)) => self.agent_status = AgentStatus::Failed(e),
            Message::AgentEvent(ev) => match ev {
                torust::daemon::agent::AgentEvent::Added(name) => {
                    out.push(self.toast(format!("An AI agent added {}", torust::util::format::truncate(&name, 60)), false));
                }
                torust::daemon::agent::AgentEvent::Limits(l) => {
                    // already in force: keep the prefs and the form in step
                    self.prefs.transfer.bandwidth.normal = l;
                    self.engine_transfer.bandwidth.normal = l;
                    self.form.down_limit = l.down.map(crate::prefs::format_rate).unwrap_or_default();
                    self.form.up_limit = l.up.map(crate::prefs::format_rate).unwrap_or_default();
                    out.push(Effect::SavePrefs(self.prefs.clone()));
                    out.push(self.toast(format!("An AI agent set the speed limits: {}", torust::daemon::agent::describe_limits(l)), false));
                }
            },
            Message::AgentTick => {}
            Message::CopyCommand(c) => {
                out.push(Effect::WriteClipboard(c));
                out.push(self.toast("Copied", false));
            }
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
                    self.open_picker(PickSource::Magnet(m), false, &mut out);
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
                let dir = self.prefs.download_dir.clone();
                for r in std::mem::take(&mut self.marked) {
                    out.push(Effect::AddDirect { source: PickSource::Result(Box::new(r)), dir: dir.clone() });
                }
                out.push(self.toast(format!("Adding {n} torrent{}", if n == 1 { "" } else { "s" }), false));
            }
            Message::DownloadResult(key) => {
                if let Some(r) = self.results.iter().find(|r| r.info_hash == key).cloned() {
                    self.open_picker(PickSource::Result(Box::new(r)), false, &mut out);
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
                // not over an open picker (a stray paste would replace it)
                if self.confirm.is_none() && self.picker.is_none() {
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
                    // finishes are shown only while they can be seen
                    self.finishing.clear();
                    self.http_done.clear();
                    self.menu = None;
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
                    self.add_open = false;
                    self.open_picker(PickSource::File(p), false, &mut out);
                } else {
                    out.push(self.toast("Only .torrent files can be dropped here", true));
                }
            }
            Message::PickerResolved(gen, r) => {
                if let Some(p) = self.picker_at(gen).filter(|p| p.loading()) {
                    match r {
                        Ok(pv) => {
                            p.checked = vec![true; pv.files.len()];
                            p.label = pv.name.clone();
                            p.stage = PickStage::Ready(pv);
                        }
                        Err(e) => p.stage = PickStage::Failed(e),
                    }
                }
            }
            Message::PickerSlow(gen) => {
                if let Some(p) = self.picker_at(gen).filter(|p| p.loading()) {
                    p.slow = true;
                }
            }
            Message::PickerToggle(i) => {
                if let Some(c) = self.picker.as_mut().and_then(|p| p.checked.get_mut(i)) {
                    *c = !*c;
                }
            }
            Message::PickerToggleFolder(prefix) => {
                if let Some(p) = self.picker.as_mut() {
                    let on = p.folder_state(&prefix) != Tri::On;
                    for i in p.folder_files(&prefix) {
                        p.checked[i] = on;
                    }
                }
            }
            Message::PickerAll(on) => {
                if let Some(p) = self.picker.as_mut() {
                    p.checked.iter_mut().for_each(|c| *c = on);
                }
            }
            Message::PickerCollapse(prefix) => {
                if let Some(p) = self.picker.as_mut() {
                    if !p.collapsed.remove(&prefix) {
                        p.collapsed.insert(prefix);
                    }
                }
            }
            Message::PickerChangeDir => {
                if let Some(p) = &self.picker {
                    out.push(Effect::PickDirFor { gen: p.gen, start: p.dir.clone() });
                }
            }
            Message::PickerDirPicked(gen, Some(dir)) => {
                if let Some(p) = self.picker_at(gen) {
                    p.dir = dir.clone();
                    p.dir_check = DirCheck::Checking;
                    p.disk = None;
                    out.push(Effect::CheckDirFor { gen, dir });
                }
            }
            Message::PickerDirPicked(_, None) => {}
            Message::PickerDirChecked(gen, asked, r, disk) => {
                // a late check of a folder the user has since changed away from
                if let Some(p) = self.picker_at(gen).filter(|p| p.dir == asked && p.dir_check == DirCheck::Checking) {
                    p.disk = disk;
                    match r {
                        Ok(d) => {
                            p.dir = d;
                            p.dir_check = DirCheck::Ok;
                        }
                        Err(e) => p.dir_check = DirCheck::Err(e),
                    }
                }
            }
            Message::PickerMakeDefault(v) => {
                if let Some(p) = self.picker.as_mut() {
                    p.make_default = v;
                }
            }
            Message::PickerConfirm => {
                let Some(p) = self.picker.as_ref().filter(|p| p.can_download()) else { return out };
                let (Some(pv), only_files) = (p.preview().cloned(), p.only_files()) else { return out };
                let (dir, make_default, source) = (p.dir.clone(), p.make_default, p.source.source_id());
                if make_default {
                    self.set_download_dir(dir.clone(), &mut out);
                }
                out.push(Effect::AddPicked { preview: Box::new(pv), source, dir, only_files });
                self.picker = None;
                self.pump_incoming(&mut out);
            }
            Message::PickerAddAll => {
                let Some(p) = self
                    .picker
                    .as_ref()
                    .filter(|p| p.source.has_magnet() && p.preview().is_none() && p.dir_check == DirCheck::Ok)
                else {
                    return out;
                };
                out.push(Effect::AddDirect { source: p.source.clone(), dir: p.dir.clone() });
                self.close_picker(&mut out);
            }
            Message::PickerRetry => {
                if self.picker.as_ref().is_some_and(|p| matches!(p.stage, PickStage::Failed(_))) {
                    self.picker_gen += 1;
                    let gen = self.picker_gen;
                    let ready = matches!(self.engine, EngineState::Ready | EngineState::Demo);
                    if let Some(p) = self.picker.as_mut() {
                        p.gen = gen;
                        p.stage = PickStage::Loading;
                        p.slow = false;
                        p.since = Instant::now();
                        p.sent = ready;
                        p.dir_check = DirCheck::Checking;
                        out.push(Effect::CheckDirFor { gen, dir: p.dir.clone() });
                        if ready {
                            out.push(Effect::Preview { gen, source: p.source.clone() });
                            out.push(Effect::PickerSlowLater(gen));
                        }
                    }
                    if let EngineState::Failed(e) = &self.engine {
                        let text = crate::engine::not_ready_text(false, Some(e));
                        if let Some(p) = self.picker.as_mut() {
                            p.stage = PickStage::Failed(text);
                        }
                    }
                }
            }
            Message::PickerCancel => self.close_picker(&mut out),
            Message::Added { name, result } => {
                self.answer_starting(&name, result == AddResult::Added);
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
            Message::FormDownLimit(s) => self.form.down_limit = s,
            Message::FormUpLimit(s) => self.form.up_limit = s,
            Message::FormAltDown(s) => self.form.alt_down = s,
            Message::FormAltUp(s) => self.form.alt_up = s,
            Message::FormSchedOn(on) => self.form.sched_on = on,
            Message::FormSchedDay(bit) => self.form.sched_days ^= bit,
            Message::FormSchedFrom(s) => self.form.sched_from = s,
            Message::FormSchedTo(s) => self.form.sched_to = s,
            Message::FormSeedRatio(s) => self.form.seed_ratio = s,
            Message::FormPeerPort(s) => self.form.peer_port = s,
            Message::FormUpnp(on) => self.form.upnp = on,
            Message::FormOnFinish(a) => {
                if a != self.form.on_finish && a == FinishAction::Shutdown {
                    out.push(Effect::PrepareFinish(a));
                }
                self.form.on_finish = a;
            }
            Message::FormDesktop(d) => self.form.desktop = d,
            Message::FormLanguage(l) => self.form.language = l,
            Message::PickDir => out.push(Effect::PickDir),
            // Browse… applies the folder at once (after a write check).
            Message::DirPicked(Some(p)) => {
                self.form.download_dir = p.to_string_lossy().into_owned();
                self.form_error = None;
                out.push(Effect::ApplyDir(p));
            }
            Message::DirPicked(None) => {}
            Message::DirApplied(Ok(dir)) => {
                self.form_error = None;
                self.set_download_dir(dir, &mut out);
            }
            Message::DirApplied(Err(e)) => {
                if self.view != View::Settings {
                    out.push(self.toast(format!("Download folder not changed: {e}"), true));
                }
                self.form_error = Some(e);
            }
            Message::DirWritable(Ok(_)) => {}
            Message::DirWritable(Err(e)) => out.push(self.toast(format!("{e}. Pick another download folder in Settings"), true)),
            Message::SaveSettings => {
                if let Err(e) = self.save_settings(&mut out) {
                    self.form_error = Some(e);
                }
            }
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
            Message::TransferApplied(Ok(st)) => self.net = st,
            Message::TransferApplied(Err(e)) => out.push(self.toast(format!("Port change failed: {e}"), true)),
            Message::ToggleAltSpeed => {
                let on = !self.bw.alt_active;
                self.bw.alt_active = on;
                // Saved only as the switch without a schedule (see `sync_alt_pref`).
                let keep = on && !self.bw.scheduled;
                self.prefs.transfer.bandwidth.alt_on = keep;
                self.engine_transfer.bandwidth.alt_on = keep;
                if self.engine_ok() {
                    out.push(Effect::SetAltSpeed(on));
                } else {
                    self.deferred.push(Effect::SetAltSpeed(on));
                }
                out.push(Effect::SavePrefs(self.prefs.clone()));
                out.push(self.toast(if on { "Alternative speed limits on" } else { "Alternative speed limits off" }, false));
            }
            Message::Recheck(id) => {
                let name = self
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| i.name.clone())
                    .or_else(|| self.seeds.iter().find(|s| s.id == id).map(|s| s.name.clone()));
                if let Some(name) = name {
                    out.push(Effect::Recheck(id));
                    out.push(self.toast(format!("Checking the files of {name}"), false));
                }
            }
            Message::AskRefreshLink(id) => {
                if let Some(h) = self.http.iter().find(|h| h.id == id && matches!(h.status, HttpStatus::Failed | HttpStatus::Paused)) {
                    self.refresh = Some(RefreshLink { id, name: http_name(h), url: String::new(), error: None });
                }
            }
            Message::RefreshUrl(u) => {
                if let Some(r) = self.refresh.as_mut() {
                    r.url = u;
                    r.error = None;
                }
            }
            Message::RefreshSubmit => {
                if let Some(r) = self.refresh.as_mut() {
                    match torust::http::validate_url(&r.url) {
                        Ok(_) => {
                            let (id, url) = (r.id.clone(), r.url.trim().to_string());
                            self.refresh = None;
                            out.push(Effect::Http(HttpOp::Refresh { id, url }));
                        }
                        Err(e) => r.error = Some(format!("{e}")),
                    }
                }
            }
            Message::RefreshCancel => self.refresh = None,
            Message::AskTorrentLimits(id) => {
                let name = self
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| i.name.clone())
                    .or_else(|| self.seeds.iter().find(|s| s.id == id).map(|s| s.name.clone()));
                if let Some(name) = name {
                    let l = self.torrent_limits.get(&id).copied().unwrap_or_default();
                    let txt = |v: Option<u64>| v.map(crate::prefs::format_rate).unwrap_or_default();
                    self.limit_edit = Some(TorrentLimitEdit { id, name, down: txt(l.down), up: txt(l.up), error: None });
                }
            }
            Message::LimitDown(v) => {
                if let Some(e) = self.limit_edit.as_mut() {
                    e.down = v;
                    e.error = None;
                }
            }
            Message::LimitUp(v) => {
                if let Some(e) = self.limit_edit.as_mut() {
                    e.up = v;
                    e.error = None;
                }
            }
            Message::LimitSave => {
                if let Some(e) = self.limit_edit.as_mut() {
                    let parsed = crate::prefs::parse_limit(&e.down, "Download limit")
                        .and_then(|down| crate::prefs::parse_limit(&e.up, "Upload limit").map(|up| SpeedLimits { down, up }));
                    match parsed {
                        Ok(limits) => {
                            let id = e.id.clone();
                            self.limit_edit = None;
                            if limits.is_unlimited() {
                                self.torrent_limits.remove(&id);
                            } else {
                                self.torrent_limits.insert(id.clone(), limits);
                            }
                            out.push(Effect::SetTorrentLimits { id, limits });
                        }
                        Err(msg) => e.error = Some(msg),
                    }
                }
            }
            Message::LimitCancel => self.limit_edit = None,
            Message::FinishTick(now) => {
                if let Some(f) = self.finish.as_mut() {
                    if now >= f.deadline {
                        let a = f.action;
                        self.finish = None;
                        out.push(Effect::Finish(a));
                    } else {
                        f.left = f.deadline.saturating_duration_since(now).as_secs_f64().ceil() as u64;
                    }
                }
            }
            Message::FinishCancel => self.finish = None,
            Message::PauseAll => {
                for id in self.pausable() {
                    out.extend(self.update_msg(Message::Pause(id)));
                }
            }
            Message::ResumeAll => {
                for id in self.resumable() {
                    out.extend(self.update_msg(Message::Resume(id)));
                }
            }
            Message::Tray(a) => match a {
                TrayAction::PauseAll => out.extend(self.update_msg(Message::PauseAll)),
                TrayAction::ResumeAll => out.extend(self.update_msg(Message::ResumeAll)),
                TrayAction::AltSpeed => out.extend(self.update_msg(Message::ToggleAltSpeed)),
                TrayAction::CancelFinish => self.finish = None,
                // the app shell shows the window and quits
                TrayAction::Show | TrayAction::Quit => {}
            },
            Message::TrayHost(ok) => self.tray_host = Some(ok),
            Message::AutostartDone(Ok(())) => {}
            Message::AutostartDone(Err(e)) => {
                // Say so, and show the box unticked (the entry isn't there).
                let was_on = self.prefs.desktop.open_at_login;
                if was_on {
                    self.prefs.desktop.open_at_login = false;
                    self.form.desktop.open_at_login = false;
                    out.push(Effect::SavePrefs(self.prefs.clone()));
                }
                out.push(self.toast(format!("Open at login: {e}"), true));
            }
            Message::FinishNow => {
                if let Some(f) = self.finish.take() {
                    out.push(Effect::Finish(f.action));
                }
            }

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
                if self.menu.is_some() {
                    self.menu = None;
                } else if self.finish.is_some() {
                    self.finish = None;
                } else if self.limit_edit.is_some() {
                    self.limit_edit = None;
                } else if self.refresh.is_some() {
                    self.refresh = None;
                } else if self.confirm.is_some() {
                    self.confirm = None;
                } else if self.picker.is_some() {
                    self.close_picker(&mut out);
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
            Message::Pointer(x, y) => self.pointer = (x, y),
            Message::RowMenu(id) => {
                if self.items.iter().any(|i| i.id == id) || self.is_http(&id) {
                    self.menu = Some(RowMenu { id, at: self.pointer });
                }
            }
            Message::MenuClose => self.menu = None,
            Message::Files(id, list) => {
                if self.files_tab() == Some(id.as_str()) {
                    let before = self.files.take().filter(|f| f.id == id).and_then(|f| f.list);
                    let moving = list.as_ref().map(|l| files_moving(before.as_ref(), l)).unwrap_or_default();
                    self.files = Some(FileTab { id, list, moving });
                }
            }
            Message::MenuPick(m) => {
                self.menu = None;
                out = self.update_msg(*m);
            }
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
            peers_found: 0,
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
        Message::Snapshot(Box::new(Snapshot { items, seeds: vec![], history: vec![], net: NetworkStatus::default(), bw: None, at }))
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
        // queued: only the bar moves (no glint)
        s.update(snap(vec![item("a", DownloadStatus::Queued, 0.1, 0)], t0));
        s.update(snap(vec![item("a", DownloadStatus::Queued, 0.5, 0)], t0 + Duration::from_secs(1)));
        assert!(s.animating(), "a jump eases while focused");
        s.update(Message::WindowFocus(false));
        assert!(!s.animating(), "no frames while unfocused");
        assert_eq!(s.shown_progress(&s.items[0].clone()), 0.5);
        s.update(snap(vec![item("a", DownloadStatus::Queued, 0.8, 0)], t0 + Duration::from_secs(2)));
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
        s.update(snap(vec![item("a", DownloadStatus::Queued, 0.1, 0)], t0));
        s.update(snap(vec![item("a", DownloadStatus::Queued, 0.5, 0)], t0 + Duration::from_secs(1)));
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
        s.update(snap(vec![item("a", DownloadStatus::Queued, 0.1, 0)], t0));
        s.update(Message::Nav(View::History));
        s.update(snap(vec![item("a", DownloadStatus::Queued, 0.5, 0)], t0 + Duration::from_secs(1)));
        assert!(!s.animating(), "no frames while the bars are not drawn");
        assert_eq!(s.shown["a"], 0.5, "kept current off-screen");
        s.update(Message::Nav(View::Downloads));
        assert!(!s.animating(), "Downloads opens on the real value");
        s.update(snap(vec![item("a", DownloadStatus::Queued, 0.9, 0)], t0 + Duration::from_secs(2)));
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
        assert_eq!(s.items[0].status, DownloadStatus::Downloading, "a slot is free: it starts at once");
        assert!(s.connecting("a", true), "and connects");
        s.items[1].error = Some("disk full".into());
        assert_eq!(s.update(Message::Retry("f".into())), vec![Effect::Retry("f".into())]);
        assert_eq!(s.items[1].error, None);
        // with every slot taken a resume waits in the queue
        let mut s = st();
        s.run_max = 1;
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5), item("p", DownloadStatus::Paused, 0.3, 0)], Instant::now()));
        s.update(Message::Resume("p".into()));
        assert_eq!(s.items[1].status, DownloadStatus::Queued);
        assert!(!s.connecting("p", false));
    }

    /// A list of `items` taken at `at`, as the engine sends it.
    fn list(items: Vec<QueueItem>, history: Vec<HistoryItem>, at: Instant) -> Message {
        Message::Snapshot(Box::new(Snapshot { items, seeds: vec![], history, net: NetworkStatus::default(), bw: None, at }))
    }

    fn frames(s: &mut State, from: Instant, n: u32) -> Instant {
        let mut t = from;
        for _ in 0..n {
            t += Duration::from_millis(33);
            s.update(Message::Frame(t));
        }
        t
    }

    #[test]
    fn connecting_lasts_from_a_start_to_the_first_bytes() {
        let mut s = st();
        let t0 = Instant::now();
        // app start: an active download with no byte yet
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 0), item("q", DownloadStatus::Queued, 0.0, 0)], t0));
        assert!(s.connecting("a", true));
        assert!(!s.connecting("q", false), "queued is not connecting");
        let mut a = item("a", DownloadStatus::Downloading, 0.3, 0);
        a.peers_found = 9;
        s.update(snap(vec![a.clone(), item("q", DownloadStatus::Queued, 0.0, 0)], t0 + Duration::from_secs(1)));
        assert!(s.connecting("a", true), "peers found, no bytes yet");
        let t = frames(&mut s, t0 + Duration::from_secs(1), 60);
        assert_eq!(s.shown_found("a", 9), 9, "peers found roll up to the real count");
        // a slot frees up: the queued one starts connecting
        a.speed = 20_000;
        s.update(snap(vec![a.clone(), item("q", DownloadStatus::Downloading, 0.0, 0)], t + Duration::from_secs(1)));
        assert!(!s.connecting("a", true), "first bytes end it");
        assert!(s.connecting("q", true));
        // the speed then rolls up from zero
        assert!(s.shown_speed("a", 20_000) < 20_000);
        // stalled past the limit: shown as before (0 B/s)
        s.rolls.get_mut("q").unwrap().since = Some(s.now - motion::CONNECTING_MAX - Duration::from_secs(1));
        assert!(!s.connecting("q", true));
        // paused and resumed: connecting again
        s.update(Message::Pause("a".into()));
        assert!(!s.connecting("a", false));
        s.update(Message::Resume("a".into()));
        assert!(s.connecting("a", true));
    }

    #[test]
    fn numbers_roll_and_the_time_left_is_smooth() {
        let mut s = st();
        let t0 = Instant::now();
        let mut a = item("a", DownloadStatus::Downloading, 0.5, 1_000);
        a.total_bytes = 100_000;
        a.downloaded_bytes = 50_000;
        s.update(snap(vec![a.clone()], t0));
        assert_eq!(s.shown_speed("a", 1_000), 1_000, "a first value shows as is");
        let t = frames(&mut s, t0, 3);
        assert!((s.shown_eta("a", None).unwrap() as i64 - 50).abs() <= 1, "{:?}", s.shown_eta("a", None));
        a.speed = 3_000;
        s.update(snap(vec![a.clone()], t0 + Duration::from_secs(1)));
        let t = frames(&mut s, t.max(t0 + Duration::from_secs(1)), 2);
        let mid = s.shown_speed("a", 3_000);
        assert!(mid > 1_000 && mid < 3_000, "rolling: {mid}");
        // the time left follows the smoothed speed, not the jump
        let eta = s.shown_eta("a", None).unwrap();
        assert!(eta > 17 && eta < 49, "{eta}");
        frames(&mut s, t, 60);
        assert_eq!(s.shown_speed("a", 3_000), 3_000, "settles on the real speed");
        // motion off: real values at once
        let mut s = st();
        s.prefs.desktop.motion = false;
        s.update(snap(vec![a.clone()], t0));
        a.speed = 9_000;
        s.update(snap(vec![a.clone()], t0 + Duration::from_secs(1)));
        assert_eq!(s.shown_speed("a", 9_000), 9_000);
        assert_eq!(s.shown_eta("a", Some(7)), Some(7), "the engine's own guess");
        assert_eq!(s.glint("a", true), None);
    }

    #[test]
    fn glints_run_on_moving_bars_only_and_frames_follow() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(snap(vec![item("fast", DownloadStatus::Downloading, 0.5, 60 << 20), item("slow", DownloadStatus::Downloading, 0.5, 100 << 10), item("p", DownloadStatus::Paused, 0.5, 0)], t0));
        assert!(s.animating(), "moving bars glint");
        frames(&mut s, t0, 10);
        let (fast, slow) = (s.rolls["fast"].glint, s.rolls["slow"].glint);
        assert!(fast > slow && slow > 0.0, "faster downloads sweep faster: {fast} {slow}");
        assert!(s.glint("p", false).is_none());
        // nothing moves: no frames
        s.update(snap(vec![item("p", DownloadStatus::Paused, 0.5, 0)], t0 + Duration::from_secs(1)));
        frames(&mut s, t0 + Duration::from_secs(1), 3);
        assert!(!s.animating());
        // off screen, in the background, or with motion off: no frames
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 5_000)], t0 + Duration::from_secs(2)));
        assert!(s.animating());
        s.update(Message::Nav(View::Settings));
        assert!(!s.animating());
        s.update(Message::Nav(View::Downloads));
        s.update(Message::WindowFocus(false));
        assert!(!s.animating());
        s.update(Message::WindowFocus(true));
        s.prefs.desktop.motion = false;
        assert!(!s.animating());
        // the search placeholders shimmer until the first results
        s.prefs.desktop.motion = true;
        s.update(Message::Nav(View::Search));
        s.update(Message::QueryChanged("ubuntu".into()));
        s.update(Message::SubmitSearch);
        assert!(s.animating());
        let gen = s.generation;
        s.update(Message::Search(gen, SearchUpdate::Results(vec![res(HASH, "tpb-movies", 5, 1)])));
        assert!(!s.animating());
    }

    #[test]
    fn a_refused_pause_or_remove_comes_back_with_an_error() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5), item("b", DownloadStatus::Paused, 0.3, 0)], t0));
        s.update(Message::Pause("a".into()));
        // a list taken before the engine finished keeps the optimistic state
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5), item("b", DownloadStatus::Paused, 0.3, 0)], Instant::now()));
        assert_eq!(s.items[0].status, DownloadStatus::Paused);
        let done = Instant::now();
        s.update(Message::EngineDone("a".into(), done));
        // the engine did not pause it: the row comes back, with a toast
        let fx = s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5), item("b", DownloadStatus::Paused, 0.3, 0)], done + Duration::from_millis(10)));
        assert_eq!(s.items[0].status, DownloadStatus::Downloading);
        assert!(s.toasts.iter().any(|t| t.error && t.text == "Couldn't pause a.iso"), "{:?}", s.toasts);
        assert!(fx.iter().any(|e| matches!(e, Effect::DismissLater(_))));
        // a confirmed resume that took: no toast
        s.toasts.clear();
        s.update(Message::Resume("b".into()));
        let done = Instant::now();
        s.update(Message::EngineDone("b".into(), done));
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5), item("b", DownloadStatus::Downloading, 0.3, 0)], done + Duration::from_millis(10)));
        assert!(s.toasts.is_empty());
        // a remove the engine did not carry out
        s.update(Message::AskRemove("b".into()));
        s.update(Message::ConfirmOk);
        assert!(s.items.iter().all(|i| i.id != "b"));
        let done = Instant::now();
        s.update(Message::EngineDone("b".into(), done));
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5), item("b", DownloadStatus::Downloading, 0.3, 0)], done + Duration::from_millis(10)));
        assert!(s.items.iter().any(|i| i.id == "b"));
        assert!(s.toasts.iter().any(|t| t.text == "Couldn't remove b.iso"));
    }

    #[test]
    fn an_add_shows_a_starting_row_until_its_own_arrives() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(Message::Nav(View::Search));
        s.update(Message::QueryChanged("x".into()));
        s.update(Message::SubmitSearch);
        let gen = s.generation;
        s.update(Message::Search(gen, SearchUpdate::Results(vec![res(HASH, "tpb-movies", 5, 1), res("feed", "tpb-movies", 5, 1)])));
        s.update(Message::ToggleMark(HASH.into()));
        s.update(Message::DownloadMarked);
        assert_eq!(s.starting.len(), 1);
        assert_eq!(s.starting[0].key, HASH);
        assert!(s.animating() || s.view != View::Downloads);
        // its row arrives: the placeholder goes, nothing else changes
        s.update(Message::Nav(View::Downloads));
        assert!(s.animating(), "the placeholder shimmers");
        s.update(snap(vec![item(HASH, DownloadStatus::Downloading, 0.0, 0)], t0 + Duration::from_secs(1)));
        assert!(s.starting.is_empty());
        assert!(s.connecting(HASH, true), "and the new row connects");
        // an add that failed: its placeholder goes with the error
        s.update(Message::ToggleMark("feed".into()));
        s.update(Message::DownloadMarked);
        assert_eq!(s.starting.len(), 1);
        s.update(Message::Added { name: "ubuntu feed".into(), result: AddResult::Error("boom".into()) });
        assert!(s.starting.is_empty());
        // a .torrent file: only the engine knows its hash
        s.update(Message::FileDropped("/tmp/x.torrent".into()));
        let gen = s.picker_gen;
        s.picker.as_mut().unwrap().dir_check = DirCheck::Ok;
        let mut pv = crate::demo::preview();
        pv.info_hash = String::new();
        s.update(Message::PickerResolved(gen, Ok(Box::new(pv))));
        s.update(Message::PickerConfirm);
        assert_eq!(s.starting.len(), 1);
        assert!(s.picker.is_none(), "the dialog closes at once");
        s.update(Message::Added { name: "Some other name".into(), result: AddResult::Added });
        assert!(s.starting[0].added.is_some());
        let mut n = item("new", DownloadStatus::Queued, 0.0, 0);
        n.added_at = 5;
        s.update(snap(vec![item(HASH, DownloadStatus::Downloading, 0.0, 0), n], Instant::now() + Duration::from_secs(1)));
        assert!(s.starting.is_empty());
        // demo mode adds nothing, so no placeholder
        let mut d = st();
        d.engine = EngineState::Demo;
        d.update(Message::Pasted(Some(format!("magnet:?xt=urn:btih:{HASH}"))));
        let gen = d.picker_gen;
        let dir = d.picker.as_ref().unwrap().dir.clone();
        d.update(Message::PickerDirChecked(gen, dir.clone(), Ok(dir), None));
        d.update(Message::PickerAddAll);
        assert!(d.starting.is_empty());
        // a web link: until the queue lists its URL
        let mut h = st();
        h.http_ready = true;
        h.update(Message::MagnetInput("https://cdn.example.org/z.bin".into()));
        h.update(Message::SubmitMagnet);
        assert!(h.starting.len() == 1 && h.starting[0].http);
        h.update(Message::HttpItems(vec![hitem("z", HttpStatus::Queued, 0, 1)], Instant::now()));
        assert!(h.starting.is_empty());
    }

    #[test]
    fn a_finished_torrent_stays_green_a_moment() {
        let mut s = st();
        let t0 = Instant::now();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.98, 5_000), item("b", DownloadStatus::Downloading, 0.5, 5_000)], t0));
        let h = hist_item("a");
        s.update(list(vec![item("b", DownloadStatus::Downloading, 0.5, 5_000)], vec![h.clone()], t0 + Duration::from_secs(1)));
        assert_eq!(s.finishing.len(), 1);
        let ids: Vec<&str> = s.visible_rows().iter().map(|r| match r { DlRow::Torrent(i) => i.id.as_str(), DlRow::Http(h) => h.id.as_str() }).collect();
        assert!(ids.contains(&"a"), "still listed: {ids:?}");
        assert!(s.finished_age("a").is_some());
        assert_eq!(s.completed, 1);
        let t = frames(&mut s, t0 + Duration::from_secs(1), 10);
        assert!(s.shown["a"] > 0.98, "its bar fills");
        frames(&mut s, t, 40);
        assert!(s.finishing.is_empty(), "gone after the hold");
        // not while another filter, view or motion off hides it
        let mut s = st();
        s.prefs.desktop.motion = false;
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.98, 5_000)], t0));
        s.update(list(vec![], vec![h], t0 + Duration::from_secs(1)));
        assert!(s.finishing.is_empty());
    }

    #[test]
    fn file_progress_is_read_only_while_the_files_tab_shows() {
        let asks = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::FileProgress(_))).count();
        let t0 = Instant::now();
        let at = |n: u64| t0 + Duration::from_secs(n);
        let items = || vec![item("a", DownloadStatus::Downloading, 0.3, 5), item("b", DownloadStatus::Paused, 0.5, 0)];
        let mut s = st();
        s.update(snap(items(), t0));
        s.update(Message::Select("a".into()));
        assert_eq!(asks(&s.update(snap(items(), at(1)))), 0, "Speed tab: never read");
        // opening Files reads at once, then once per engine snapshot
        assert_eq!(s.update(Message::Tab(InspTab::Files)), vec![Effect::FileProgress("a".into())]);
        assert_eq!(asks(&s.update(Message::Hover("b".into()))), 0);
        assert_eq!(asks(&s.update(snap(items(), at(2)))), 1);
        // the next list shows which files got bytes since the last
        let f = |path: &str, done, selected| FileProgress { path: path.into(), size: 100, done, selected };
        let l = |d| Some(FileList { files: vec![f("x/1.mkv", d, true), f("2.nfo", 100, true), f("3.txt", 0, false)], total: 3 });
        s.update(Message::Files("a".into(), l(10)));
        assert_eq!(s.files.as_ref().unwrap().moving, vec![false; 3]);
        s.update(Message::Files("a".into(), l(40)));
        assert_eq!(s.files.as_ref().unwrap().moving, vec![true, false, false]);
        // a late answer for another torrent is dropped
        s.update(Message::Files("b".into(), l(50)));
        assert_eq!(s.files.as_ref().unwrap().id, "a");
        // another torrent: read at once, the old list not shown for it
        assert_eq!(s.update(Message::Select("b".into())), vec![Effect::FileProgress("b".into())]);
        assert!(s.files.is_none());
        s.update(Message::Files("b".into(), None));
        assert!(s.files.as_ref().is_some_and(|f| f.id == "b" && f.list.is_none()), "no metadata yet");
        // another tab, view or a closed inspector: no reads, the list dropped
        s.update(Message::Tab(InspTab::Peers));
        assert!(s.files.is_none());
        assert_eq!(asks(&s.update(snap(items(), at(3)))), 0);
        assert_eq!(asks(&s.update(Message::Tab(InspTab::Files))), 1);
        s.update(Message::Nav(View::History));
        assert_eq!(asks(&s.update(snap(items(), at(4)))), 0);
        assert_eq!(asks(&s.update(Message::Nav(View::Downloads))), 1);
        s.update(Message::CloseInspector);
        assert_eq!(asks(&s.update(snap(items(), at(5)))), 0);
    }

    #[test]
    fn the_row_menu_opens_at_the_pointer_and_runs_one_action() {
        let mut s = st();
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.3, 5)], Instant::now()));
        s.update(Message::Select("a".into()));
        // the window reports the pointer first, then the row its right press
        s.update(Message::Pointer(310.0, 220.0));
        s.update(Message::RowMenu("a".into()));
        assert_eq!(s.menu, Some(RowMenu { id: "a".into(), at: (310.0, 220.0) }));
        let fx = s.update(Message::MenuPick(Box::new(Message::Pause("a".into()))));
        assert_eq!(fx, vec![Effect::Pause("a".into())]);
        assert!(s.menu.is_none(), "an item closes it");
        assert_eq!(s.items[0].status, DownloadStatus::Paused);
        // Speed limit… opens the limit dialog
        s.update(Message::RowMenu("a".into()));
        s.update(Message::MenuPick(Box::new(Message::AskTorrentLimits("a".into()))));
        assert!(s.limit_edit.as_ref().is_some_and(|e| e.id == "a"));
        s.update(Message::LimitCancel);
        // Esc closes the menu first, and only the menu
        s.update(Message::RowMenu("a".into()));
        s.update(Message::Escape);
        assert!(s.menu.is_none());
        assert_eq!(s.selected.as_deref(), Some("a"));
        // a click outside
        s.update(Message::RowMenu("a".into()));
        s.update(Message::MenuClose);
        assert!(s.menu.is_none());
        // no menu for a row that is gone
        s.update(Message::RowMenu("zz".into()));
        assert!(s.menu.is_none());
        s.update(Message::RowMenu("a".into()));
        s.update(snap(vec![], Instant::now() + Duration::from_secs(1)));
        assert!(s.menu.is_none(), "closes when its row leaves");
        // it stays inside the window
        assert_eq!(crate::view::menu_origin((100.0, 100.0), (200.0, 150.0), (1200.0, 760.0)), (100.0, 100.0));
        assert_eq!(crate::view::menu_origin((1150.0, 700.0), (200.0, 150.0), (1200.0, 760.0)), (950.0, 550.0));
        assert_eq!(crate::view::menu_origin((5.0, 740.0), (200.0, 900.0), (1200.0, 760.0)), (8.0, 8.0));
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
    fn visible_results_cache_follows_every_input() {
        let mut s = st();
        s.update(Message::SubmitSearch);
        let mut a = res("a", "nyaa", 5, 300);
        a.name = "beta".into();
        let mut b = res("b", "tpb-movies", 9, 100);
        b.name = "Alpha".into();
        let mut c = res("c", "nyaa", 1, 200);
        c.name = "alpha".into();
        s.update(Message::Search(1, SearchUpdate::Results(vec![a, b, c])));
        let order = |s: &State| s.visible_results().iter().map(|r| r.info_hash.as_str()).collect::<String>();
        assert_eq!(order(&s), "bac");
        s.update(Message::SortBy(SortKey::Name));
        // case-insensitive; equal names keep their earlier order
        assert_eq!(order(&s), "bca");
        s.update(Message::SortBy(SortKey::Name));
        assert_eq!(order(&s), "abc");
        s.update(Message::Search(1, SearchUpdate::Results(vec![res("d", "nyaa", 1, 1)])));
        assert_eq!(order(&s).len(), 4, "new results show");
        s.update(Message::ToggleSource("nyaa".into()));
        assert_eq!(order(&s), "b");
        s.hidden_sources.clear();
        s.category = Some(SourceGroup::Movies);
        assert_eq!(order(&s), "b");
        s.category = None;
        s.results.truncate(1);
        assert_eq!(order(&s).len(), 1, "direct edits are seen too");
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
        assert_eq!(fx.iter().filter(|e| matches!(e, Effect::AddDirect { source: PickSource::Result(_), .. })).count(), 2);
        assert!(s.marked.is_empty());
        assert_eq!(s.toasts.last().unwrap().text, "Adding 2 torrents");
        assert!(s.update(Message::DownloadMarked).is_empty());
    }

    #[test]
    fn no_sources_search_finishes_and_magnets_still_work() {
        let mut s = State::new(Prefs { download_dir: "/tmp/dl".into(), ..Prefs::default() }, vec![], EngineState::Ready);
        let (title, body) = no_sources_text();
        assert!(title.contains("No search sources"));
        assert!(body.contains("torust help config") && body.contains("\"builtinIndexers\": true"));
        s.update(Message::QueryChanged("ubuntu".into()));
        s.update(Message::SubmitSearch);
        assert!(s.sources.is_empty());
        s.update(Message::Search(1, SearchUpdate::Finished));
        assert!(!s.searching);
        assert!(s.results.is_empty());
        s.update(Message::QueryChanged(format!("magnet:?xt=urn:btih:{HASH}")));
        let fx = s.update(Message::SubmitSearch);
        assert!(matches!(&fx[0], Effect::Preview { source: PickSource::Magnet(m), .. } if m.info_hash == HASH));
    }

    #[test]
    fn magnet_in_search_box_downloads_instead() {
        let mut s = st();
        s.update(Message::QueryChanged(format!("magnet:?xt=urn:btih:{HASH}")));
        let fx = s.update(Message::SubmitSearch);
        assert!(matches!(&fx[0], Effect::Preview { source: PickSource::Magnet(m), .. } if m.info_hash == HASH));
        assert!(s.picker.is_some());
        assert!(s.query.is_empty());
        assert_eq!(s.generation, 0);
    }

    #[test]
    fn paste_and_drop_routing() {
        let mut s = st();
        assert_eq!(s.update(Message::PasteShortcut), vec![Effect::ReadClipboard]);
        let fx = s.update(Message::Pasted(Some(HASH.into())));
        assert!(matches!(&fx[0], Effect::Preview { source: PickSource::Magnet(m), .. } if m.info_hash == HASH));
        // a paste over an open picker does nothing (it would replace it)
        assert!(s.update(Message::PasteShortcut).is_empty());
        s.update(Message::PickerCancel);
        let fx = s.update(Message::Pasted(Some("hello".into())));
        assert!(matches!(fx[0], Effect::DismissLater(_)));
        assert!(s.toasts.last().unwrap().error);
        s.update(Message::FileHover(true));
        let fx = s.update(Message::FileDropped("/x/a.TORRENT".into()));
        let gen = s.picker_gen;
        assert_eq!(
            fx,
            vec![
                Effect::Preview { gen, source: PickSource::File("/x/a.TORRENT".into()) },
                Effect::PickerSlowLater(gen),
                Effect::CheckDirFor { gen, dir: "/tmp/dl".into() },
            ]
        );
        assert!(!s.file_hover);
        let fx = s.update(Message::FileDropped("/x/a.mp4".into()));
        assert!(matches!(fx[0], Effect::DismissLater(_)));
        // magnet field: a new picker replaces the open one
        s.update(Message::OpenAdd);
        s.update(Message::MagnetInput("https://h/x.torrent".into()));
        let fx = s.update(Message::SubmitMagnet);
        assert_eq!(fx[0], Effect::CancelPreview);
        assert!(matches!(&fx[1], Effect::Preview { source: PickSource::Link(u), .. } if u == "https://h/x.torrent"));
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
    fn adds_and_actions_wait_for_the_engine_instead_of_failing() {
        let mut s = st();
        s.engine = EngineState::Starting;
        let saved = Snapshot { items: vec![item("a", DownloadStatus::Paused, 0.5, 0)], seeds: vec![], history: vec![], net: NetworkStatus::default(), bw: None, at: Instant::now() };
        s.update(Message::SavedLists(Box::new(saved.clone())));
        assert_eq!(s.items.len(), 1, "saved lists show while the engine starts");
        assert!(s.net.online, "the provisional lists keep the network state");
        let fx = s.update(Message::Resume("a".into()));
        assert!(!fx.iter().any(Effect::needs_engine));
        s.update(Message::SubmitSearch);
        s.update(Message::Search(1, SearchUpdate::Results(vec![res("b", "nyaa", 5, 300)])));
        s.update(Message::ToggleMark("b".into()));
        let fx = s.update(Message::DownloadMarked);
        assert!(!fx.iter().any(Effect::needs_engine));
        assert_eq!(s.deferred.len(), 2);
        let fx = s.engine_ready();
        assert!(fx.contains(&Effect::Resume("a".into())));
        assert!(fx.iter().any(|e| matches!(e, Effect::AddDirect { .. })));
        assert!(s.deferred.is_empty());
        // ready: nothing is held back, and saved lists no longer apply
        assert!(s.update(Message::Pause("a".into())).contains(&Effect::Pause("a".into())));
        s.update(snap(vec![], Instant::now()));
        s.update(Message::SavedLists(Box::new(saved)));
        assert!(s.items.is_empty());
        // failed engine: held work comes out (each run says why it failed)
        let mut s = st();
        s.engine = EngineState::Starting;
        s.update(Message::Retry("x".into()));
        let fx = s.update(Message::EngineFailed("boom".into()));
        assert!(fx.contains(&Effect::Retry("x".into())));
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
        // the Resume is still running: a Paused snapshot is shown resumed
        // (Downloading: a slot is free)
        s.update(snap(vec![item("a", DownloadStatus::Paused, 0.5, 0)], d1 + Duration::from_millis(1)));
        assert_eq!(s.items[0].status, DownloadStatus::Downloading);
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
            bw: None,
            at: Instant::now(),
        };
        let path = |id: &str| Some(PathBuf::from(format!("/d/{id}")));
        let n = missed_notices(&prev, &next, &[], path);
        assert_eq!(n.len(), 2);
        assert!(matches!(&n[0], Notice::Completed { name, info, .. } if name == "a.iso" && info.path == Some(PathBuf::from("/d/a"))));
        assert!(matches!(&n[1], Notice::Failed { error, info, .. } if error == "disk full" && info.path.is_none()));
        // already announced from a received event
        assert_eq!(missed_notices(&prev, &next, &["a".into(), "b".into()], path).len(), 0);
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
        assert!(matches!(&s.update(Message::SubmitMagnet)[0], Effect::Preview { source: PickSource::Magnet(_), .. }));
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
        // nothing starts: the window comes up, a bad link is reported, and
        // the magnet opens the picker (its file list is only read)
        assert_eq!(fx[0], Effect::Raise);
        assert!(!fx.iter().any(|e| matches!(e, Effect::AddDirect { .. } | Effect::AddPicked { .. } | Effect::Http(_))));
        assert!(fx.iter().any(|e| matches!(e, Effect::Preview { source: PickSource::Magnet(_), .. })));
        assert!(s.toasts.last().unwrap().error);
        assert!(s.picker.as_ref().unwrap().from_link);
        assert_eq!(s.incoming.len(), 2, "the duplicate magnet is merged; the picker took the first");
        // cancelling the picker leaves the web link in the sheet
        let fx = s.update(Message::PickerCancel);
        assert_eq!(fx, vec![Effect::CancelPreview]);
        assert!(s.picker.is_none());
        assert!(matches!(s.incoming.front().unwrap().link, Link::Http(_)));
        // adding it: the .torrent behind it opens the picker
        let fx = s.update(Message::IncomingAdd);
        assert!(matches!(&fx[0], Effect::Http(HttpOp::Add(r)) if r.source.as_deref() == Some("link")));
        assert!(matches!(&fx[1], Effect::Preview { source: PickSource::File(p), .. } if p == std::path::Path::new("/x/b.torrent")));
        assert!(s.incoming.is_empty());
        s.update(Message::Escape);
        assert!(s.picker.is_none(), "Escape closes the picker");
        // "Add all" adds torrents with every file, no picker
        s.update(Message::LinksOpened(vec!["https://a.example/x.zip".into(), format!("magnet:?xt=urn:btih:{HASH}")]));
        assert!(s.picker.is_none(), "a web link in front keeps the sheet");
        let fx = s.update(Message::IncomingAddAll);
        assert!(matches!(&fx[0], Effect::Http(_)));
        assert!(matches!(&fx[1], Effect::AddDirect { source: PickSource::Magnet(_), dir } if dir == std::path::Path::new("/tmp/dl")));
        assert!(s.incoming.is_empty() && s.picker.is_none());
        // Escape skips one
        s.update(Message::LinksOpened(vec!["https://a.example/y.zip".into()]));
        s.update(Message::Escape);
        assert!(s.incoming.is_empty());
    }

    fn preview(files: &[(usize, &str, u64)]) -> Box<TorrentPreview> {
        Box::new(TorrentPreview {
            info_hash: HASH.into(),
            name: "Pack".into(),
            magnet: format!("magnet:?xt=urn:btih:{HASH}"),
            total_bytes: files.iter().map(|f| f.2).sum(),
            private: false,
            multi_file: true,
            folder: "Pack".into(),
            files: files.iter().map(|(i, p, n)| PreviewFile { index: *i, path: (*p).into(), size: *n }).collect(),
            torrent_bytes: vec![1, 2, 3],
            existing: None,
        })
    }

    fn open_magnet(s: &mut State) -> u64 {
        s.update(Message::Pasted(Some(format!("magnet:?xt=urn:btih:{HASH}&dn=Pack"))));
        s.picker_gen
    }

    #[test]
    fn picker_selects_files_and_adds_the_choice() {
        let mut s = st();
        let gen = open_magnet(&mut s);
        let p = s.picker.as_ref().unwrap();
        assert!(p.loading() && p.label == "Pack");
        assert!(s.animating(), "the loading bar runs");
        // a stale answer is ignored
        s.update(Message::PickerResolved(gen - 1, Err("old".into())));
        assert!(s.picker.as_ref().unwrap().loading());
        s.update(Message::PickerDirChecked(gen, "/tmp/dl".into(), Ok("/tmp/dl".into()), Some((100, 1000))));
        s.update(Message::PickerResolved(gen, Ok(preview(&[(0, "S1/e1.mkv", 40), (2, "S1/e2.mkv", 40), (4, "S1/Subs/en.srt", 1), (5, "x.nfo", 1)]))));
        let p = s.picker.as_ref().unwrap();
        assert!(!s.animating());
        assert_eq!((p.selected_count(), p.selected_bytes(), p.only_files()), (4, 82, None));
        assert!(!p.short_of_space() && p.can_download());
        // folders: partial, then all off / on
        s.update(Message::PickerToggle(3));
        s.update(Message::PickerToggle(2));
        let p = s.picker.as_ref().unwrap();
        assert_eq!(p.folder_state("S1"), Tri::Partial);
        assert_eq!(p.folder_state("S1/Subs"), Tri::Off);
        s.update(Message::PickerToggleFolder("S1".into()));
        assert_eq!(s.picker.as_ref().unwrap().folder_state("S1"), Tri::On);
        s.update(Message::PickerToggleFolder("S1".into()));
        assert_eq!(s.picker.as_ref().unwrap().folder_state("S1"), Tri::Off);
        s.update(Message::PickerAll(false));
        assert!(!s.picker.as_ref().unwrap().can_download());
        assert!(s.update(Message::PickerConfirm).is_empty(), "nothing selected: no add");
        s.update(Message::PickerToggle(0));
        s.update(Message::PickerToggle(2));
        // a folder chosen in the picker; first a stale check, then the real one
        assert_eq!(s.update(Message::PickerChangeDir), vec![Effect::PickDirFor { gen, start: "/tmp/dl".into() }]);
        assert_eq!(s.update(Message::PickerDirPicked(gen, Some("/media/big".into()))), vec![Effect::CheckDirFor { gen, dir: "/media/big".into() }]);
        s.update(Message::PickerDirChecked(gen, "/media/big".into(), Ok("/media/big".into()), Some((10, 1000))));
        assert!(s.picker.as_ref().unwrap().short_of_space(), "41 bytes picked, 10 free");
        s.update(Message::PickerCollapse("S1".into()));
        assert!(s.picker.as_ref().unwrap().collapsed.contains("S1"));
        let fx = s.update(Message::PickerConfirm);
        assert_eq!(fx.len(), 1);
        match &fx[0] {
            Effect::AddPicked { preview, dir, only_files, source } => {
                assert_eq!(preview.torrent_bytes, vec![1, 2, 3]);
                assert_eq!(dir, std::path::Path::new("/media/big"));
                assert_eq!(only_files.as_deref(), Some(&[0usize, 4][..]), "librqbit ids, not positions");
                assert_eq!(*source, None);
            }
            e => panic!("{e:?}"),
        }
        assert!(s.picker.is_none());
        assert_eq!(s.prefs.download_dir, std::path::Path::new("/tmp/dl"), "the default folder stays");
    }

    #[test]
    fn picker_cancel_failure_and_folder_errors() {
        let mut s = st();
        let gen = open_magnet(&mut s);
        assert_eq!(s.update(Message::PickerCancel), vec![Effect::CancelPreview]);
        assert!(s.picker.is_none());
        // late answers for a closed picker do nothing
        s.update(Message::PickerResolved(gen, Ok(preview(&[(0, "a", 1)]))));
        assert!(s.picker.is_none());
        let gen = open_magnet(&mut s);
        s.update(Message::PickerSlow(gen));
        assert!(s.picker.as_ref().unwrap().slow);
        // an unusable folder blocks adding
        s.update(Message::PickerDirChecked(gen, "/tmp/dl".into(), Err("Can't write to /ro: Permission denied".into()), None));
        assert!(s.update(Message::PickerAddAll).is_empty());
        s.update(Message::PickerDirPicked(gen, Some("/ok".into())));
        s.update(Message::PickerDirChecked(gen, "/ok".into(), Ok("/ok".into()), None));
        // add without choosing (the magnet, every file, into the picked folder)
        let fx = s.update(Message::PickerAddAll);
        assert!(matches!(&fx[0], Effect::AddDirect { source: PickSource::Magnet(_), dir } if dir == std::path::Path::new("/ok")));
        assert!(fx.contains(&Effect::CancelPreview));
        assert!(s.picker.is_none());
        // failure, then retry under a new generation
        let gen = open_magnet(&mut s);
        s.update(Message::PickerResolved(gen, Err("No peer sent the file list".into())));
        assert!(matches!(s.picker.as_ref().unwrap().stage, PickStage::Failed(_)));
        let fx = s.update(Message::PickerRetry);
        let g2 = s.picker.as_ref().unwrap().gen;
        assert!(g2 > gen && fx.contains(&Effect::Preview { gen: g2, source: s.picker.as_ref().unwrap().source.clone() }));
        s.update(Message::PickerResolved(gen, Err("stale".into())));
        assert!(s.picker.as_ref().unwrap().loading());
    }

    #[test]
    fn picker_drops_late_folder_checks_and_waits_for_the_check() {
        let mut s = st();
        let gen = open_magnet(&mut s);
        s.update(Message::PickerResolved(gen, Ok(preview(&[(0, "a.iso", 5)]))));
        // the first folder's check is still out: no Download, no add-all
        let p = s.picker.as_ref().unwrap();
        assert!(p.dir_check == DirCheck::Checking && !p.can_download() && p.busy());
        assert!(s.animating(), "the button's spinner runs");
        assert!(s.update(Message::PickerConfirm).is_empty());
        // the user picks /b, then /c; checks come back out of order
        s.update(Message::PickerDirPicked(gen, Some("/b".into())));
        s.update(Message::PickerDirPicked(gen, Some("/c".into())));
        s.update(Message::PickerDirChecked(gen, "/b".into(), Ok("/b".into()), Some((1, 2))));
        s.update(Message::PickerDirChecked(gen, "/tmp/dl".into(), Err("gone".into()), None));
        let p = s.picker.as_ref().unwrap();
        assert_eq!(p.dir, std::path::Path::new("/c"), "a late check does not replace the folder just picked");
        assert_eq!((&p.dir_check, p.disk), (&DirCheck::Checking, None), "nor block it");
        s.update(Message::PickerMakeDefault(true));
        assert!(s.update(Message::PickerConfirm).is_empty(), "an unchecked folder is never saved as the default");
        assert_eq!(s.prefs.download_dir, std::path::Path::new("/tmp/dl"));
        s.update(Message::PickerDirChecked(gen, "/c".into(), Ok("/abs/c".into()), Some((9, 10))));
        let p = s.picker.as_ref().unwrap();
        assert!(p.dir == std::path::Path::new("/abs/c") && p.dir_check == DirCheck::Ok && p.can_download());
        // a repeated old answer after it passed changes nothing
        s.update(Message::PickerDirChecked(gen, "/b".into(), Err("late".into()), None));
        assert_eq!(s.picker.as_ref().unwrap().dir_check, DirCheck::Ok);
        let fx = s.update(Message::PickerConfirm);
        assert!(fx.iter().any(|e| matches!(e, Effect::AddPicked { dir, .. } if dir == std::path::Path::new("/abs/c"))));
        assert_eq!(s.prefs.download_dir, std::path::Path::new("/abs/c"));
        // add without choosing also waits for the check
        let gen = open_magnet(&mut s);
        s.update(Message::PickerSlow(gen));
        assert!(s.update(Message::PickerAddAll).is_empty(), "folder still being checked");
        s.update(Message::PickerDirChecked(gen, "/abs/c".into(), Ok("/abs/c".into()), None));
        assert!(s.update(Message::PickerAddAll).iter().any(|e| matches!(e, Effect::AddDirect { .. })));
    }

    #[test]
    fn picker_waits_for_the_engine_and_can_set_the_default_folder() {
        let mut s = st();
        s.engine = EngineState::Starting;
        open_magnet(&mut s);
        assert!(!s.picker.as_ref().unwrap().sent, "no preview before the engine runs");
        let fx = s.engine_ready();
        let gen = s.picker_gen;
        assert!(fx.iter().any(|e| matches!(e, Effect::Preview { gen: g, .. } if *g == gen)));
        s.update(Message::PickerResolved(gen, Ok(preview(&[(0, "a.iso", 5)]))));
        s.update(Message::PickerDirPicked(gen, Some("/new".into())));
        s.update(Message::PickerDirChecked(gen, "/new".into(), Ok("/new".into()), Some((99, 100))));
        s.update(Message::PickerMakeDefault(true));
        let fx = s.update(Message::PickerConfirm);
        assert_eq!(s.prefs.download_dir, std::path::Path::new("/new"));
        assert!(fx.iter().any(|e| matches!(e, Effect::SavePrefs(p) if p.download_dir == std::path::Path::new("/new"))));
        assert!(fx.iter().any(|e| matches!(e, Effect::Http(HttpOp::Configure { dir, .. }) if dir == std::path::Path::new("/new"))));
        assert!(fx.iter().any(|e| matches!(e, Effect::AddPicked { only_files: None, .. })));
        // engine failed: the picker says so instead of spinning
        let mut s = st();
        s.engine = EngineState::Starting;
        open_magnet(&mut s);
        s.update(Message::EngineFailed("port in use".into()));
        assert!(matches!(&s.picker.as_ref().unwrap().stage, PickStage::Failed(e) if e.contains("port in use")));
    }

    #[test]
    fn search_result_opens_the_picker_and_batches_add_directly() {
        let mut s = st();
        s.update(Message::SubmitSearch);
        s.update(Message::Search(1, SearchUpdate::Results(vec![res("a", "nyaa", 5, 300), res("b", "nyaa", 9, 100)])));
        let fx = s.update(Message::DownloadResult("a".into()));
        assert!(matches!(&fx[0], Effect::Preview { source: PickSource::Result(r), .. } if r.info_hash == "a"));
        assert_eq!(s.picker.as_ref().unwrap().source.source_id().as_deref(), Some("nyaa"));
        s.update(Message::PickerCancel);
        s.update(Message::ToggleMark("a".into()));
        s.update(Message::ToggleMark("b".into()));
        let fx = s.update(Message::DownloadMarked);
        assert_eq!(fx.iter().filter(|e| matches!(e, Effect::AddDirect { .. })).count(), 2);
        assert!(s.picker.is_none());
    }

    #[test]
    fn browsing_a_download_folder_applies_it_at_once() {
        let mut s = st();
        s.update(Message::Nav(View::Settings));
        assert_eq!(s.update(Message::DirPicked(Some("/media/dl".into()))), vec![Effect::ApplyDir("/media/dl".into())]);
        assert!(s.settings_dirty());
        // the write check failed: nothing changes, the error shows
        s.update(Message::DirApplied(Err("Can't write to /media/dl: Read-only file system".into())));
        assert_eq!(s.prefs.download_dir, std::path::Path::new("/tmp/dl"));
        assert!(s.form_error.as_deref().unwrap().contains("Read-only"));
        // it passed: saved, sent to the direct-download queue, disk re-read
        let fx = s.update(Message::DirApplied(Ok("/media/dl".into())));
        assert_eq!(s.prefs.download_dir, std::path::Path::new("/media/dl"));
        assert!(fx.contains(&Effect::SavePrefs(s.prefs.clone())));
        assert!(fx.contains(&Effect::CheckDisk("/media/dl".into())));
        assert!(fx.iter().any(|e| matches!(e, Effect::Http(HttpOp::Configure { dir, .. }) if dir == std::path::Path::new("/media/dl"))));
        assert!(s.toasts.last().unwrap().text.starts_with("New downloads go to"));
        assert!(!s.settings_dirty() && s.form_error.is_none());
        // a typed folder goes through the same check on Save
        s.update(Message::FormDir("/srv/t".into()));
        let fx = s.update(Message::SaveSettings);
        assert!(fx.contains(&Effect::ApplyDir("/srv/t".into())));
        assert_eq!(s.prefs.download_dir, std::path::Path::new("/media/dl"), "not before the check");
        assert_eq!(s.form.download_dir, "/srv/t");
    }

    #[test]
    fn leaving_settings_saves_changes() {
        let mut s = st();
        s.update(Message::Nav(View::Settings));
        s.update(Message::FormSeedTime("2h".into()));
        assert!(s.settings_dirty());
        // re-selecting Settings does not reset the form
        s.update(Message::Nav(View::Settings));
        assert_eq!(s.form.seed_time, "2h");
        let fx = s.update(Message::Nav(View::Downloads));
        assert_eq!(s.prefs.seed_time_ms, Some(7_200_000));
        assert!(fx.iter().any(|e| matches!(e, Effect::SavePrefs(_))));
        // an invalid form is not saved, and the user is told
        s.update(Message::Nav(View::Settings));
        s.update(Message::FormMax("lots".into()));
        s.update(Message::Nav(View::Search));
        assert!(s.toasts.last().unwrap().text.starts_with("Settings not saved"));
        assert_eq!(s.prefs.max_downloads, Prefs::default().max_downloads);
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
    fn extension_magnets_leave_the_inbox_only_once_taken() {
        use torust::http::{inbox, DownloadRequest};
        let dir = std::env::temp_dir().join(format!("torust-gui-inbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let magnet = format!("magnet:?xt=urn:btih:{HASH}&dn=Pack");
        let claim = || {
            inbox::push_in(&dir, &DownloadRequest::new(magnet.clone())).unwrap();
            crate::links::InboxAck::new(inbox::drain_claims_in(&dir).pop().unwrap())
        };
        let claims = || std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".claim-")).count();
        let mut s = st();
        // taken: it opens the picker and its inbox file goes
        let ack = claim();
        let fx = s.update(Message::InboxLink(magnet.clone(), ack.clone()));
        assert!(fx.contains(&Effect::InboxDone(ack.clone())));
        assert!(s.picker.is_some());
        ack.done();
        assert_eq!(claims(), 0);
        // past the rate limit: the user is told and the file stays for later
        s.update(Message::LinksOpened((0..LINKS_PER_MINUTE).map(|i| format!("https://a.example/{i}.zip")).collect()));
        let ack = claim();
        let fx = s.update(Message::InboxLink(magnet.clone(), ack.clone()));
        assert!(!fx.iter().any(|e| matches!(e, Effect::InboxDone(_))));
        assert!(s.toasts.last().unwrap().text.contains("1 ignored"));
        drop(ack);
        assert_eq!(claims(), 1);
        let _ = std::fs::remove_dir_all(&dir);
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
    fn hist_item(id: &str) -> HistoryItem {
        HistoryItem {
            id: id.into(),
            name: format!("{id}.iso"),
            source: None,
            magnet: String::new(),
            dir: "/tmp/dl".into(),
            size_bytes: 1000,
            files: None,
            completed_at: 0,
            seed_time_ms: None,
            private: None,
        }
    }

    fn snap_h(items: Vec<QueueItem>, history: Vec<HistoryItem>) -> Message {
        Message::Snapshot(Box::new(Snapshot { items, seeds: vec![], history, net: NetworkStatus::default(), bw: None, at: Instant::now() }))
    }

    #[test]
    fn finish_action_counts_down_after_the_last_download() {
        let mut s = st();
        // Off by default: nothing happens.
        s.update(snap_h(vec![item("a", DownloadStatus::Downloading, 0.5, 9)], vec![]));
        s.update(snap_h(vec![], vec![hist_item("a")]));
        assert!(s.finish.is_none());
        s.prefs.on_finish = FinishAction::Shutdown;
        s.update(snap_h(vec![item("b", DownloadStatus::Downloading, 0.5, 9), item("c", DownloadStatus::Queued, 0.0, 0)], vec![hist_item("a")]));
        // One finishes, another is still queued: no countdown yet.
        s.update(snap_h(vec![item("c", DownloadStatus::Downloading, 0.1, 9)], vec![hist_item("b"), hist_item("a")]));
        assert!(s.finish.is_none());
        s.update(snap_h(vec![], vec![hist_item("c"), hist_item("b"), hist_item("a")]));
        let f = s.finish.expect("countdown");
        assert_eq!((f.action, f.left), (FinishAction::Shutdown, 30));
        // Ticks count down; Cancel stops it.
        s.update(Message::FinishTick(f.deadline - Duration::from_millis(9_500)));
        assert_eq!(s.finish.unwrap().left, 10);
        s.update(Message::FinishCancel);
        assert!(s.finish.is_none());
        // Pausing everything is not "finished".
        s.update(snap_h(vec![item("d", DownloadStatus::Downloading, 0.1, 9)], vec![]));
        s.update(snap_h(vec![item("d", DownloadStatus::Paused, 0.1, 0)], vec![]));
        assert!(s.finish.is_none());
        // At the deadline the action runs, once.
        s.update(snap_h(vec![item("e", DownloadStatus::Downloading, 0.1, 9)], vec![]));
        s.update(snap_h(vec![], vec![hist_item("e")]));
        let f = s.finish.unwrap();
        assert_eq!(s.update(Message::FinishTick(f.deadline)), vec![Effect::Finish(FinishAction::Shutdown)]);
        assert!(s.finish.is_none());
        // A new download during the countdown cancels it.
        s.update(snap_h(vec![item("f", DownloadStatus::Downloading, 0.1, 9)], vec![]));
        s.update(snap_h(vec![], vec![hist_item("f")]));
        assert!(s.finish.is_some());
        s.update(snap_h(vec![item("g", DownloadStatus::Queued, 0.0, 0)], vec![hist_item("f")]));
        assert!(s.finish.is_none());
        // Direct downloads count too.
        s.update(snap_h(vec![], vec![]));
        s.update(Message::HttpItems(vec![hitem("h", HttpStatus::Running, 10, 1)], Instant::now()));
        s.update(Message::HttpItems(vec![hitem("h", HttpStatus::Completed, 0, 1)], Instant::now()));
        assert!(s.finish.is_some());
        assert_eq!(s.update(Message::FinishNow), vec![Effect::Finish(FinishAction::Shutdown)]);
    }

    #[test]
    fn finish_counts_real_finishes_not_list_lengths() {
        let mut s = st();
        s.prefs.on_finish = FinishAction::Shutdown;
        // A restored torrent downloading; yesterday's direct downloads arrive
        // in a later list. Pausing it is not "finished".
        s.update(snap_h(vec![item("a", DownloadStatus::Downloading, 0.5, 9)], vec![hist_item("x")]));
        s.update(Message::HttpItems(vec![hitem("old1", HttpStatus::Completed, 0, 1), hitem("old2", HttpStatus::Completed, 0, 2)], Instant::now()));
        s.update(snap_h(vec![item("a", DownloadStatus::Paused, 0.5, 0)], vec![hist_item("x")]));
        assert!(s.finish.is_none(), "lists arriving are not finishes");
        // History at its cap: the finished one goes in, the oldest drops out.
        let full: Vec<HistoryItem> = (0..500).map(|i| hist_item(&format!("h{i}"))).collect();
        s.update(snap_h(vec![item("b", DownloadStatus::Downloading, 0.5, 9)], full.clone()));
        let mut after = vec![hist_item("b")];
        after.extend(full[..499].iter().cloned());
        s.update(snap_h(vec![], after));
        assert!(s.finish.is_some(), "a finish at the history cap counts");
        s.update(Message::FinishCancel);
        // A history entry removed while the last download runs, and that
        // download removed (not finished): no countdown.
        s.update(snap_h(vec![item("c", DownloadStatus::Downloading, 0.5, 9)], vec![hist_item("b")]));
        s.update(snap_h(vec![item("c", DownloadStatus::Downloading, 0.5, 9)], vec![]));
        s.update(snap_h(vec![], vec![]));
        assert!(s.finish.is_none());
        // A direct download that finishes between two lists counts.
        s.update(Message::HttpItems(vec![hitem("d", HttpStatus::Running, 10, 3)], Instant::now()));
        s.update(Message::HttpItems(vec![hitem("d", HttpStatus::Completed, 0, 3), hitem("e", HttpStatus::Completed, 0, 4)], Instant::now()));
        assert!(s.finish.is_some());
    }

    #[test]
    fn finish_countdown_shows_from_the_tray() {
        let mut s = st();
        s.prefs.on_finish = FinishAction::Shutdown;
        s.window_hidden = true;
        s.update(snap_h(vec![item("a", DownloadStatus::Downloading, 0.5, 9)], vec![]));
        let fx = s.update(snap_h(vec![], vec![hist_item("a")]));
        assert!(fx.contains(&Effect::Raise), "{fx:?}");
        assert!(fx.iter().any(|e| matches!(e, Effect::Notify { title, .. } if title == "This computer shuts down in 30 s")), "{fx:?}");
        let v = s.tray_view();
        assert_eq!(v.cancel, Some("Cancel shutdown"));
        assert!(v.tooltip.contains("shuts down in 30 s"));
        // Ticks raise nothing more; the tray item cancels.
        let f = s.finish.unwrap();
        assert!(s.update(Message::FinishTick(f.deadline - Duration::from_secs(5))).is_empty());
        s.update(Message::Tray(TrayAction::CancelFinish));
        assert!(s.finish.is_none());
        assert_eq!(s.tray_view().cancel, None);
        // Picking Shut down in Settings asks for any permission it needs then.
        assert_eq!(s.update(Message::FormOnFinish(FinishAction::Shutdown)), vec![Effect::PrepareFinish(FinishAction::Shutdown)]);
        assert!(s.update(Message::FormOnFinish(FinishAction::Shutdown)).is_empty());
        assert!(s.update(Message::FormOnFinish(FinishAction::Sleep)).is_empty());
    }

    #[test]
    fn keep_awake_lets_go_when_nothing_moves() {
        let mut s = st();
        s.prefs.desktop.keep_awake = true;
        let online = NetworkStatus { online: true, ..Default::default() };
        let snap = |items: Vec<QueueItem>, net: &NetworkStatus| {
            Message::Snapshot(Box::new(Snapshot { items, seeds: vec![], history: vec![], net: net.clone(), bw: None, at: Instant::now() }))
        };
        assert!(!s.holds_awake(Instant::now()));
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 900)], &online));
        let now = Instant::now();
        assert!(s.holds_awake(now));
        // Stalled (no peers): held for a while, then let go.
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 0)], &online));
        assert!(s.holds_awake(now));
        assert!(!s.holds_awake(now + AWAKE_IDLE + Duration::from_secs(1)));
        // The bound VPN interface went down: let go at once.
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 900)], &NetworkStatus::default()));
        assert!(!s.holds_awake(Instant::now()));
    }

    #[test]
    fn manual_alt_speed_is_not_saved_once_the_schedule_takes_over() {
        let mut s = st();
        let bw = |alt_active, scheduled| {
            Message::Snapshot(Box::new(Snapshot {
                items: vec![],
                seeds: vec![],
                history: vec![],
                net: NetworkStatus::default(),
                bw: Some(SpeedState { status: BandwidthStatus { alt_active, scheduled, ..Default::default() }, torrents: HashMap::new() }),
                at: Instant::now(),
            }))
        };
        // Outside the schedule's hours: the manual "on" is saved.
        s.update(bw(false, false));
        s.update(Message::ToggleAltSpeed);
        assert!(s.prefs.transfer.bandwidth.alt_on);
        assert!(!s.update(bw(true, false)).iter().any(|e| matches!(e, Effect::SavePrefs(_))));
        // The schedule switches on and takes over: the saved "on" goes.
        let fx = s.update(bw(true, true));
        assert!(!s.prefs.transfer.bandwidth.alt_on);
        assert!(fx.iter().any(|e| matches!(e, Effect::SavePrefs(p) if !p.transfer.bandwidth.alt_on)));
        // A manual switch inside the schedule's hours is not saved either.
        s.update(Message::ToggleAltSpeed);
        s.update(Message::ToggleAltSpeed);
        assert!(s.bw.alt_active && !s.prefs.transfer.bandwidth.alt_on);
    }

    #[test]
    fn transfer_settings_reach_the_engine() {
        let mut s = st();
        s.update(Message::Nav(View::Settings));
        s.update(Message::FormDownLimit("2MB".into()));
        s.update(Message::FormSeedRatio("1.5".into()));
        s.update(Message::FormPeerPort("51413".into()));
        s.update(Message::FormSchedOn(true));
        s.update(Message::FormSchedDay(1));
        let fx = s.update(Message::SaveSettings);
        let applied = fx.iter().find_map(|e| match e {
            Effect::ApplyTransfer { old, new } => Some((old.clone(), new.clone())),
            _ => None,
        });
        let (old, new) = applied.expect("transfer applied");
        assert_eq!(*old, Transfer::default());
        assert_eq!(new.bandwidth.normal.down, Some(2 << 20));
        assert_eq!((new.seed_ratio, new.peer_port), (Some(1.5), Some(51413)));
        assert!(new.bandwidth.schedule.enabled);
        assert_eq!(new.bandwidth.schedule.days, 0x7e, "Monday flipped off");
        // Saving again without changes sends nothing new.
        assert!(!s.update(Message::SaveSettings).iter().any(|e| matches!(e, Effect::ApplyTransfer { .. })));
        // The status bar switch: engine + saved, without a re-apply.
        let fx = s.update(Message::ToggleAltSpeed);
        assert!(fx.contains(&Effect::SetAltSpeed(true)));
        assert!(s.prefs.transfer.bandwidth.alt_on && s.bw.alt_active);
        assert!(fx.iter().any(|e| matches!(e, Effect::SavePrefs(p) if p.transfer.bandwidth.alt_on)));
        assert!(!s.settings_dirty());
        assert!(!s.update(Message::SaveSettings).iter().any(|e| matches!(e, Effect::ApplyTransfer { .. })));
    }

    #[test]
    fn refresh_link_and_recheck() {
        let mut s = st();
        let mut h = hitem("h", HttpStatus::Failed, 0, 1);
        h.error = Some("server answered HTTP 403 (Forbidden)".into());
        assert!(h.link_expired());
        s.update(Message::HttpItems(vec![h, hitem("r", HttpStatus::Running, 5, 2)], Instant::now()));
        s.update(Message::AskRefreshLink("r".into()));
        assert!(s.refresh.is_none(), "a running download keeps its link");
        s.update(Message::AskRefreshLink("h".into()));
        assert_eq!(s.refresh.as_ref().unwrap().name, "h.bin");
        s.update(Message::RefreshUrl("not a link".into()));
        assert!(s.update(Message::RefreshSubmit).is_empty());
        assert!(s.refresh.as_ref().unwrap().error.is_some());
        s.update(Message::RefreshUrl("https://cdn.example.org/h.bin?sig=new".into()));
        let fx = s.update(Message::RefreshSubmit);
        assert_eq!(fx, vec![Effect::Http(HttpOp::Refresh { id: "h".into(), url: "https://cdn.example.org/h.bin?sig=new".into() })]);
        assert!(s.refresh.is_none());
        // A torrent's own caps.
        s.update(snap(vec![item("t", DownloadStatus::Downloading, 0.5, 9)], Instant::now()));
        s.update(Message::AskTorrentLimits("t".into()));
        assert_eq!(s.limit_edit.as_ref().map(|e| e.down.as_str()), Some(""));
        s.update(Message::LimitDown("1MB".into()));
        s.update(Message::LimitUp("lots".into()));
        assert!(s.update(Message::LimitSave).is_empty());
        assert!(s.limit_edit.as_ref().unwrap().error.as_deref().unwrap().contains("Upload limit"));
        s.update(Message::LimitUp("".into()));
        let fx = s.update(Message::LimitSave);
        assert_eq!(fx, vec![Effect::SetTorrentLimits { id: "t".into(), limits: SpeedLimits { down: Some(1 << 20), up: None } }]);
        assert!(fx[0].needs_engine() && s.limit_edit.is_none());
        assert_eq!(s.torrent_limits.get("t").and_then(|l| l.down), Some(1 << 20));
        // Recheck only for torrents the app knows.
        s.update(snap(vec![item("t", DownloadStatus::Paused, 0.5, 0)], Instant::now()));
        let fx = s.update(Message::Recheck("t".into()));
        assert_eq!(fx[0], Effect::Recheck("t".into()));
        assert!(fx[0].needs_engine());
        assert!(s.update(Message::Recheck("nope".into())).is_empty());
    }


    #[test]
    fn notifications_only_in_the_background_and_small_ones_opt_in() {
        let mut s = st();
        let notes = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Notify { .. })).count();
        let done = |small| Message::Notice(Notice::Completed { name: "a.iso".into(), small, info: NoticeInfo::default() });
        // in front: the toast is enough
        assert_eq!(notes(&s.update(done(false))), 0);
        s.update(Message::WindowFocus(false));
        let fx = s.update(done(false));
        let want = Effect::Notify { title: "Download finished".into(), body: "a.iso".into(), sound: Some(Chime::Done), open: None };
        assert!(fx.contains(&want), "{fx:?}");
        // a direct download under 10 MB: only when asked for
        assert_eq!(notes(&s.update(done(true))), 0);
        s.prefs.desktop.notify_small = true;
        assert_eq!(notes(&s.update(done(true))), 1);
        let fx = s.update(Message::Notice(Notice::Failed { name: "b".into(), error: "disk full".into(), small: false, info: NoticeInfo::default() }));
        let want = Effect::Notify { title: "Download failed".into(), body: "b\ndisk full".into(), sound: Some(Chime::Problem), open: None };
        assert!(fx.contains(&want), "{fx:?}");
        // hidden to the tray counts as background even if focus says otherwise
        s.update(Message::WindowFocus(true));
        s.window_hidden = true;
        assert_eq!(notes(&s.update(done(false))), 1);
        s.prefs.desktop.notify = false;
        assert_eq!(notes(&s.update(done(false))), 0);
    }

    #[test]
    fn finished_notifications_say_how_long_and_open_the_download() {
        let mut s = st();
        s.update(Message::WindowFocus(false));
        let info = NoticeInfo {
            bytes: Some(6_345_000_000),
            secs: Some(252),
            path: Some(PathBuf::from("/d/Show")),
            ..Default::default()
        };
        let fx = s.update(Message::Notice(Notice::Completed { name: "Show".into(), small: false, info: info.clone() }));
        let want = Effect::Notify {
            title: "Download finished".into(),
            body: "Show\n5.91 GB in 4m 12s · 24 MB/s avg".into(),
            sound: Some(Chime::Done),
            open: Some(PathBuf::from("/d/Show")),
        };
        assert!(fx.contains(&want), "{fx:?}");
        // the in-app toast is unchanged
        assert!(s.toasts.iter().any(|t| t.text == "Finished: Show"));

        // a failure: its error, how far it got, no buttons
        let failed = NoticeInfo { bytes: Some(1_288_490_189), total: Some(6_345_000_000), secs: Some(600), path: None };
        let fx = s.update(Message::Notice(Notice::Failed { name: "Show".into(), error: "disk full".into(), small: false, info: failed }));
        let want = Effect::Notify {
            title: "Download failed".into(),
            body: "Show\ndisk full\n1.20 GB of 5.91 GB in 10m · 2.0 MB/s avg".into(),
            sound: Some(Chime::Problem),
            open: None,
        };
        assert!(fx.contains(&want), "{fx:?}");

        // "With sound" off: silent
        s.prefs.desktop.notify_sound = false;
        let fx = s.update(Message::Notice(Notice::Completed { name: "Show".into(), small: false, info: info.clone() }));
        assert!(fx.iter().any(|e| matches!(e, Effect::Notify { sound: None, open: Some(_), .. })), "{fx:?}");

        // in front: only with "Even while torust is in front"
        s.update(Message::WindowFocus(true));
        let notes = |fx: &[Effect]| fx.iter().filter(|e| matches!(e, Effect::Notify { .. })).count();
        let done = || Message::Notice(Notice::Completed { name: "Show".into(), small: false, info: info.clone() });
        assert_eq!(notes(&s.update(done())), 0);
        s.prefs.desktop.notify_in_front = true;
        assert_eq!(notes(&s.update(done())), 1);
        // the master switch still wins
        s.prefs.desktop.notify = false;
        assert_eq!(notes(&s.update(done())), 0);
    }

    #[test]
    fn notice_bodies_leave_out_what_is_not_known() {
        let info = |bytes, total, secs| NoticeInfo { bytes, total, secs, path: None };
        assert_eq!(notice_body("a", None, &info(None, None, None)), "a");
        assert_eq!(notice_body("a", None, &info(Some(0), None, Some(9))), "a");
        assert_eq!(notice_body("a", None, &info(Some(5 << 20), None, None)), "a\n5.00 MB");
        // under a second: no time or speed
        assert_eq!(notice_body("a", None, &info(Some(5 << 20), None, Some(0))), "a\n5.00 MB");
        assert_eq!(notice_body("a", None, &info(Some(5 << 20), None, Some(2))), "a\n5.00 MB in 2s · 2.5 MB/s avg");
        assert_eq!(notice_body("a", None, &info(Some(3 << 30), None, Some(3 * 3600 + 60))), "a\n3.00 GB in 3hr 1m · 290 KB/s avg");
        // a finished one never says "of"
        assert_eq!(notice_body("a", None, &info(Some(1 << 20), Some(2 << 20), None)), "a\n1.00 MB");
        assert_eq!(notice_body("a", Some("disk full"), &info(Some(1 << 20), Some(2 << 20), Some(1))), "a\ndisk full\n1.00 MB of 2.00 MB in 1s · 1.0 MB/s avg");
        assert_eq!(notice_body("a", Some("disk full"), &info(Some(0), Some(2 << 20), Some(1))), "a\ndisk full");
        assert_eq!(NoticeInfo::span_ms(1_000, 253_500), Some(252));
        assert_eq!(NoticeInfo::span_ms(0, 253_500), None);
        assert_eq!(NoticeInfo::span_ms(9_000, 1_000), None);
    }

    #[test]
    fn tray_pause_resume_all_and_alt_speed() {
        let mut s = st();
        s.http_ready = true;
        s.update(snap(
            vec![item("a", DownloadStatus::Downloading, 0.5, 100), item("b", DownloadStatus::Queued, 0.0, 0), item("c", DownloadStatus::Paused, 0.2, 0)],
            Instant::now(),
        ));
        s.update(Message::HttpItems(vec![hitem("h", HttpStatus::Running, 50, 1), hitem("p", HttpStatus::Paused, 0, 2)], Instant::now()));
        let v = s.tray_view();
        assert!(v.can_pause && v.can_resume && !v.alt);
        assert!(v.tooltip.starts_with("torust\n↓ "), "{}", v.tooltip);
        let fx = s.update(Message::Tray(TrayAction::PauseAll));
        for e in [Effect::Pause("a".into()), Effect::Pause("b".into()), Effect::Http(HttpOp::Pause("h".into()))] {
            assert!(fx.contains(&e), "{e:?} in {fx:?}");
        }
        assert!(!s.tray_view().can_pause, "everything shows paused at once");
        let fx = s.update(Message::Tray(TrayAction::ResumeAll));
        for id in ["a", "b", "c"] {
            assert!(fx.contains(&Effect::Resume(id.into())), "{id}");
        }
        assert!(fx.contains(&Effect::Http(HttpOp::Resume("p".into()))));
        let fx = s.update(Message::Tray(TrayAction::AltSpeed));
        assert!(fx.contains(&Effect::SetAltSpeed(true)));
        assert!(s.tray_view().alt);
        // the shell handles these two
        assert!(s.update(Message::Tray(TrayAction::Show)).is_empty());
        assert!(s.update(Message::Tray(TrayAction::Quit)).is_empty());
    }

    #[test]
    fn icon_progress_follows_the_downloads() {
        use crate::shell::progress::Tone;
        let mut s = st();
        s.http_ready = true;
        assert_eq!(s.icon_progress(), IconProgress::Idle);
        s.update(snap(vec![item("a", DownloadStatus::Downloading, 0.5, 100), item("b", DownloadStatus::Queued, 0.0, 0)], Instant::now()));
        s.update(Message::HttpItems(vec![hitem("h", HttpStatus::Running, 50, 1), hitem("d", HttpStatus::Completed, 0, 2)], Instant::now()));
        // 500 + 0 + 400 of 3000 bytes; the finished direct download is out
        assert_eq!(s.icon_progress(), IconProgress::Bar { percent: 30, downloading: 2, tone: Tone::Normal });
        s.update(Message::Tray(TrayAction::PauseAll));
        assert_eq!(s.icon_progress(), IconProgress::Bar { percent: 30, downloading: 0, tone: Tone::Paused }, "paused at once");
    }

    #[test]
    fn close_hides_only_with_a_tray_icon_that_can_bring_it_back() {
        let mut s = st();
        s.prefs.desktop.close_to_tray = true;
        assert!(!s.close_hides(), "no icon yet");
        s.tray_shown = true;
        assert!(s.close_hides());
        s.can_hide = false;
        assert!(!s.close_hides(), "Wayland");
        s.can_hide = true;
        s.prefs.desktop.close_to_tray = false;
        assert!(!s.close_hides());
    }

    #[test]
    fn open_at_login_writes_the_entry_on_save_and_unticks_on_failure() {
        let mut s = st();
        let mut d = s.form.desktop;
        d.open_at_login = true;
        s.update(Message::FormDesktop(d));
        assert!(s.settings_dirty());
        let fx = s.update(Message::SaveSettings);
        assert!(fx.contains(&Effect::Autostart { on: true, minimized: true }), "{fx:?}");
        assert!(s.prefs.desktop.open_at_login);
        // other changes don't touch the entry
        s.update(Message::FormMax("4".into()));
        assert!(!s.update(Message::SaveSettings).iter().any(|e| matches!(e, Effect::Autostart { .. })));
        // start in the window instead: written again
        d.start_minimized = false;
        s.update(Message::FormDesktop(d));
        assert!(s.update(Message::SaveSettings).contains(&Effect::Autostart { on: true, minimized: false }));
        let fx = s.update(Message::AutostartDone(Err("permission denied".into())));
        assert!(!s.prefs.desktop.open_at_login && !s.form.desktop.open_at_login);
        assert!(fx.iter().any(|e| matches!(e, Effect::SavePrefs(p) if !p.desktop.open_at_login)));
    }

    #[test]
    fn agent_switches_save_at_once_and_agent_limits_reach_the_prefs() {
        use torust::config::agents::AgentPermissions;
        use torust::daemon::agent::AgentEvent;
        let mut s = st();
        let mut p = s.prefs.agents;
        p.delete_files = false;
        let fx = s.update(Message::AgentPerms(p));
        assert!(fx.iter().any(|e| matches!(e, Effect::SavePrefs(x) if !x.agents.delete_files)), "{fx:?}");
        // nothing changed: nothing saved
        assert!(s.update(Message::AgentPerms(p)).is_empty());
        // the master switch says so
        s.agents_connected = 2;
        s.update(Message::AgentPerms(AgentPermissions { enabled: false, ..p }));
        assert_eq!(s.agents_connected, 0);
        assert!(s.toasts.iter().any(|t| t.text.contains("AI agents turned off")));
        s.update(Message::AgentApi(Err("address in use".into())));
        assert_eq!(s.agent_status, AgentStatus::Failed("address in use".into()));
        // an agent's limits are already in force: prefs, form and engine follow
        let l = SpeedLimits { down: Some(2 << 20), up: None };
        let fx = s.update(Message::AgentEvent(AgentEvent::Limits(l)));
        assert_eq!((s.prefs.transfer.bandwidth.normal, s.engine_transfer.bandwidth.normal), (l, l));
        assert_eq!((s.form.down_limit.as_str(), s.form.up_limit.as_str()), ("2 MB/s", ""));
        assert!(fx.iter().any(|e| matches!(e, Effect::SavePrefs(x) if x.transfer.bandwidth.normal == l)));
        assert!(!s.settings_dirty());
        s.update(Message::AgentEvent(AgentEvent::Added("Sintel (2010)".into())));
        assert!(s.toasts.iter().any(|t| t.text == "An AI agent added Sintel (2010)"));
    }
}
