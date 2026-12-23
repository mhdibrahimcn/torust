//! UI state machine: every key, paste and background message goes through
//! `App`, which mutates itself and returns `Effect`s for the runtime to run
//! (network, engine, clipboard...). Nothing here touches a `Queue`, so it is
//! fully testable. Ports App.tsx / store.ts and the per-view input handlers.
use super::list::{
    default_order, filter_results, next_sort, results_panel_outer, sort_results, stick_cursor, window_start, wrap_step,
    Sort,
};
use super::shims;
use super::text_field::{FieldEvent, TextField};
use super::theme::icon;
use crate::config::{normalize_dir, parse_trackers, Config};
use crate::sources::magnet::ParsedMagnet;
use crate::sources::{SearchEvent, SourceReport};
use crate::types::*;
use crate::util::format::{clean_text, format_bytes, truncate};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent, MouseEventKind};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const NOTICE_MS: u64 = 4000;
pub const PLACEHOLDER: &str = "Search, paste a magnet, or drop a .torrent…";
/// The results status when there is nothing to search, and the lines under it.
pub const NO_SOURCES_HEAD: &str = "No search sources are set up.";
pub const NO_SOURCES_HINT: [&str; 4] = [
    "Search uses indexers you add yourself.",
    "Add them under \"indexers\" in config.json: torust help config.",
    "Or bring back the old built-in list: \"builtinIndexers\": true.",
    "Magnets, info hashes, .torrent files and links still work.",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Splash,
    Browser,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    All,
    Games,
    Movies,
    Tv,
    Anime,
    Downloads,
    Seeding,
}

impl Section {
    pub const CATEGORIES: [Section; 5] = [Self::All, Self::Games, Self::Movies, Self::Tv, Self::Anime];
    pub const LIBRARY: [Section; 2] = [Self::Downloads, Self::Seeding];
    pub const NAV: [Section; 7] =
        [Self::All, Self::Games, Self::Movies, Self::Tv, Self::Anime, Self::Downloads, Self::Seeding];
    pub fn label(self) -> &'static str {
        match self {
            Self::All => crate::i18n::tr("All"),
            Self::Games => crate::i18n::tr("Games"),
            Self::Movies => crate::i18n::tr("Movies"),
            Self::Tv => "TV",
            Self::Anime => "Anime",
            Self::Downloads => "Downloads",
            Self::Seeding => crate::i18n::tr("Seeding"),
        }
    }
    pub fn group(self) -> Option<SourceGroup> {
        match self {
            Self::Games => Some(SourceGroup::Games),
            Self::Movies => Some(SourceGroup::Movies),
            Self::Tv => Some(SourceGroup::TV),
            Self::Anime => Some(SourceGroup::Anime),
            _ => None,
        }
    }
    pub fn is_category(self) -> bool {
        !matches!(self, Self::Downloads | Self::Seeding)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Sidebar,
    Content,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultMode {
    List,
    Search,
    Detail,
    Filter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadFocus {
    Downloading,
    Paused,
    Failed,
    Recent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedFocus {
    Seeding,
    Paused,
    Missing,
    Idle,
}

/// What a source tells the UI about itself (from `sources::registry()`).
#[derive(Debug, Clone)]
pub struct SourceMeta {
    pub id: SourceId,
    pub label: String,
    pub groups: Vec<SourceGroup>,
    pub reports_health: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DownloadInput {
    pub id: String,
    pub name: String,
    pub magnet: String,
    pub source: Option<SourceId>,
    pub size_bytes: Option<u64>,
    /// The row's own .torrent URL: read first when added.
    pub link: Option<String>,
    pub private: Option<bool>,
    /// Raw .torrent when added from a file.
    pub torrent_bytes: Option<Vec<u8>>,
}

impl DownloadInput {
    pub fn from_result(r: &TorrentResult) -> Self {
        Self {
            id: r.info_hash.clone(),
            name: r.name.clone(),
            magnet: r.magnet.clone(),
            source: Some(r.source.clone()),
            size_bytes: Some(r.size_bytes),
            link: r.link.clone(),
            ..Default::default()
        }
    }
    pub fn from_magnet(m: &ParsedMagnet) -> Self {
        Self {
            id: m.info_hash.clone(),
            name: m.name.clone().unwrap_or_else(|| m.info_hash.clone()),
            magnet: m.magnet.clone(),
            ..Default::default()
        }
    }
}

/// Where the user is; a slow add only moves the view if they haven't moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub view: View,
    pub section: Section,
    pub region: Region,
    pub typing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Handoff {
    Magnet(String),
    Torrent(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum QueueOp {
    TogglePause(String),
    Cancel(String),
    RetryFailed,
    RemoveHistory(String),
    ClearHistory,
    ToggleSeeding(String),
}

#[derive(Debug, Clone)]
pub enum Effect {
    /// Start a concurrent search (supersedes the previous `gen`).
    Search { gen: u64, query: String },
    /// Queue these; `dir` None = configured default (quiet "Added" notices).
    Download { inputs: Vec<DownloadInput>, dir: Option<PathBuf>, at: Place, clear_marks: bool },
    AddTorrentFile { path: PathBuf, at: Place },
    CopyMagnet { name: String, magnet: String },
    OpenFolder(String),
    ExportTorrent { id: String, name: String },
    FetchExport { input: DownloadInput, dir: PathBuf },
    PasteClipboard,
    Queue(QueueOp),
    /// Persist config and push trackers to the engine.
    SaveConfig(Config),
    /// mkdir, then report back with `Msg::DownloadDirReady`.
    SetDownloadDir(PathBuf),
    Quit,
}

// `Config` has no PartialEq; effects compare structurally via Debug (tests).
impl PartialEq for Effect {
    fn eq(&self, o: &Self) -> bool {
        format!("{self:?}") == format!("{o:?}")
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Notice(String),
    Follow(Place),
    Search { gen: u64, event: SearchEvent },
    Snapshot { items: Vec<QueueItem>, seeds: Vec<SeedItem>, history: Vec<HistoryItem> },
    Completed(String),
    Handoff(Handoff),
    Pasted(String),
    DownloadDirReady(PathBuf),
    LastDownloadToDir(String),
    ClearMarks,
}

pub enum Prompt {
    Folder(TextField),
    Trackers(TextField),
    DownloadTo { inputs: Vec<DownloadInput>, field: TextField, clear_marks: bool },
}

#[derive(Debug, Clone, Default)]
pub struct SourceState {
    pub loading: bool,
    pub error: Option<String>,
    pub code: Option<String>,
    pub count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct SearchState {
    pub gen: u64,
    pub query: Option<String>,
    pub collected: Vec<TorrentResult>,
    pub results: Vec<TorrentResult>,
    pub per_source: HashMap<SourceId, SourceState>,
    pub done: usize,
    pub total: usize,
}

/// One-line status above the results list.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Spinner(String),
    HeadSpinner(String),
    Dim(String),
    Warn(String),
    DimWarn(String, String),
}

fn outage_code(r: &SourceReport) -> String {
    if r.code == "error" {
        if let Some(e) = &r.error {
            if let Some(i) = e.find("HTTP ") {
                let digits: String = e[i + 5..].chars().take_while(|c| c.is_ascii_digit()).collect();
                if !digits.is_empty() {
                    return format!("HTTP {digits}");
                }
            }
        }
    }
    crate::i18n::tr("no response").into()
}

pub const RAIL_WIDTH: u16 = 2 + 9 + 5; // GUTTER + "Downloads" + " (00)"

pub struct App {
    pub view: View,
    pub section: Section,
    pub region: Region,
    pub query: String,
    pub config: Config,
    pub notice: Option<String>,
    notice_at: Option<Instant>,
    pub help: bool,
    pub prompt: Option<Prompt>,
    pub last_download_to_dir: Option<String>,
    pub recovered: bool,
    pub splash_field: TextField,

    pub sources: Vec<SourceMeta>,
    pub search: SearchState,
    pub sort: Sort,
    pub hide_dead: bool,
    pub text_filter: String,
    pub mode: ResultMode,
    pub cursor: usize,
    pub selected: Option<String>,
    pub detail: Option<TorrentResult>,
    pub marked: HashSet<String>,
    pub search_field: TextField,
    pub filter_field: TextField,
    /// Current tab's results after group/filter/sort.
    pub list: Vec<TorrentResult>,

    pub items: Vec<QueueItem>,
    pub seeds: Vec<SeedItem>,
    pub history: Vec<HistoryItem>,
    pub dl_cursor: usize,
    pub seed_cursor: usize,

    pub cols: u16,
    pub rows: u16,
    pub tick: u64,
    pub quit: bool,
    parse: fn(&str) -> Option<ParsedMagnet>,
}

impl App {
    pub fn new(config: Config, sources: Vec<SourceMeta>, parse: fn(&str) -> Option<ParsedMagnet>) -> Self {
        Self {
            view: View::Splash,
            section: Section::All,
            region: Region::Content,
            query: String::new(),
            config,
            notice: None,
            notice_at: None,
            help: false,
            prompt: None,
            last_download_to_dir: None,
            recovered: false,
            splash_field: TextField::default(),
            search: SearchState { total: sources.len(), ..Default::default() },
            sources,
            sort: Sort::None,
            hide_dead: false,
            text_filter: String::new(),
            mode: ResultMode::List,
            cursor: 0,
            selected: None,
            detail: None,
            marked: HashSet::new(),
            search_field: TextField::default(),
            filter_field: TextField::default(),
            list: Vec::new(),
            items: Vec::new(),
            seeds: Vec::new(),
            history: Vec::new(),
            dl_cursor: 0,
            seed_cursor: 0,
            cols: 80,
            rows: 24,
            tick: 0,
            quit: false,
            parse,
        }
    }

    // ---- layout (shared by keys and rendering) ----------------------------
    pub fn compact(&self) -> bool {
        self.rows < 18
    }
    pub fn show_footer(&self) -> bool {
        self.rows >= 12
    }
    pub fn body_h(&self) -> u16 {
        let c = self.compact();
        let chrome = 3 + u16::from(!c) + u16::from(!c) + u16::from(self.show_footer());
        (self.rows as i32 - 1 - chrome as i32).max(6) as u16
    }
    pub fn list_rows(&self) -> u16 {
        self.body_h().max(4)
    }
    pub fn content_width(&self) -> u16 {
        (self.cols as i32 - RAIL_WIDTH as i32 - 3).max(24) as u16
    }
    pub fn filter_visible(&self) -> bool {
        self.mode == ResultMode::Filter || !self.text_filter.trim().is_empty()
    }
    pub fn results_panel_outer(&self) -> u16 {
        results_panel_outer(self.list_rows(), 3 + u16::from(self.filter_visible()))
    }
    pub fn results_list_height(&self) -> usize {
        (self.results_panel_outer() as i32 - 4).max(3) as usize
    }
    pub fn downloads_panel_h(&self) -> u16 {
        (self.list_rows() as i32 - 1).max(5) as u16
    }

    // ---- derived ----------------------------------------------------------
    pub fn place(&self) -> Place {
        Place { view: self.view, section: self.section, region: self.region, typing: self.typing() }
    }
    /// A text field owns the keyboard.
    pub fn typing(&self) -> bool {
        self.view == View::Splash
            || self.prompt.is_some()
            || (self.results_focused() && matches!(self.mode, ResultMode::Search | ResultMode::Filter))
    }
    pub fn overlay_open(&self) -> bool {
        self.help || self.prompt.is_some()
    }
    pub fn results_focused(&self) -> bool {
        self.view == View::Browser && self.section.is_category() && self.region == Region::Content && !self.overlay_open()
    }
    pub fn content_focused(&self) -> bool {
        self.region == Region::Content && !self.overlay_open()
    }
    pub fn clamped(&self) -> usize {
        self.cursor.min(self.list.len().saturating_sub(1))
    }
    pub fn active(&self) -> Vec<&QueueItem> {
        let mut v: Vec<&QueueItem> = self.items.iter().filter(|i| i.status != DownloadStatus::Completed).collect();
        v.sort_by(|a, b| b.added_at.cmp(&a.added_at));
        v
    }
    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|i| i.status == DownloadStatus::Downloading).count()
    }
    pub fn seeding_count(&self) -> usize {
        self.seeds.iter().filter(|s| s.status == SeedStatus::Seeding).count()
    }
    pub fn seed_for(&self, id: &str) -> Option<&SeedItem> {
        self.seeds.iter().find(|s| s.id == id)
    }
    pub fn source_meta(&self, id: &str) -> Option<&SourceMeta> {
        self.sources.iter().find(|s| s.id == id)
    }
    fn in_group(&self, r: &TorrentResult, g: SourceGroup) -> bool {
        self.source_meta(&r.source).map(|m| m.groups.contains(&g)).unwrap_or(false)
    }
    pub fn tab_base(&self) -> Vec<TorrentResult> {
        match self.section.group() {
            Some(g) => self.search.results.iter().filter(|r| self.in_group(r, g)).cloned().collect(),
            None => self.search.results.clone(),
        }
    }
    pub fn tab_sources(&self) -> Vec<&SourceMeta> {
        match self.section.group() {
            Some(g) => self.sources.iter().filter(|s| s.groups.contains(&g)).collect(),
            None => self.sources.iter().collect(),
        }
    }
    pub fn download_focus(&self) -> Option<DownloadFocus> {
        if !self.content_focused() || self.section != Section::Downloads {
            return None;
        }
        let active = self.active();
        let total = active.len() + self.history.len();
        if total == 0 {
            return None;
        }
        let c = self.dl_cursor.min(total - 1);
        if c >= active.len() {
            return Some(DownloadFocus::Recent);
        }
        match active[c].status {
            DownloadStatus::Downloading => Some(DownloadFocus::Downloading),
            DownloadStatus::Paused => Some(DownloadFocus::Paused),
            DownloadStatus::Failed => Some(DownloadFocus::Failed),
            _ => None,
        }
    }
    pub fn seed_focus(&self) -> Option<SeedFocus> {
        if !self.content_focused() || self.section != Section::Seeding || self.history.is_empty() {
            return None;
        }
        let h = &self.history[self.seed_cursor.min(self.history.len() - 1)];
        Some(match self.seed_for(&h.id).map(|s| s.status) {
            Some(SeedStatus::Seeding) => SeedFocus::Seeding,
            Some(SeedStatus::Paused) => SeedFocus::Paused,
            Some(SeedStatus::Missing) => SeedFocus::Missing,
            None => SeedFocus::Idle,
        })
    }

    // ---- notices ----------------------------------------------------------
    pub fn set_notice(&mut self, s: impl Into<String>) {
        self.notice = Some(s.into());
        self.notice_at = Some(Instant::now());
    }
    /// Advance animation; expire the notice (never on the splash). True
    /// when the notice went away (the screen changed).
    pub fn on_tick(&mut self) -> bool {
        self.tick = self.tick.wrapping_add(1);
        if self.view == View::Browser {
            if let Some(at) = self.notice_at {
                if at.elapsed() >= Duration::from_millis(NOTICE_MS) {
                    self.notice = None;
                    self.notice_at = None;
                    return true;
                }
            }
        }
        false
    }

    /// Something on screen moves with the tick: a downloading bar's sheen
    /// or a search spinner. Otherwise the tick need not redraw.
    pub fn animating(&self) -> bool {
        self.items.iter().any(|i| i.status == DownloadStatus::Downloading) || self.search.per_source.values().any(|x| x.loading)
    }

    // ---- search / results -------------------------------------------------
    fn start_search(&mut self) -> Effect {
        self.search.gen += 1;
        self.search.query = Some(self.query.clone());
        self.search.collected.clear();
        self.search.results.clear();
        self.search.done = 0;
        self.search.total = self.sources.len();
        self.search.per_source = self
            .sources
            .iter()
            .map(|s| (s.id.clone(), SourceState { loading: true, ..Default::default() }))
            .collect();
        self.refresh_list();
        Effect::Search { gen: self.search.gen, query: self.query.clone() }
    }

    fn reset_results_ui(&mut self) {
        self.selected = None;
        self.cursor = 0;
        self.text_filter.clear();
        self.marked.clear();
        self.mode = ResultMode::List;
        self.detail = None;
    }

    /// The results view became visible again (TS remounts it): fresh state + search.
    fn remount_results(&mut self) -> Vec<Effect> {
        self.reset_results_ui();
        self.sort = Sort::None;
        self.hide_dead = false;
        vec![self.start_search()]
    }

    pub fn refresh_list(&mut self) {
        let base = self.tab_base();
        let filtered = filter_results(&base, self.hide_dead, &self.text_filter, |id| {
            self.source_meta(id).map(|m| m.reports_health).unwrap_or(true)
        });
        self.list = sort_results(filtered, self.sort);
        self.cursor = stick_cursor(&self.list, self.selected.as_deref(), self.cursor);
    }

    fn apply_search(&mut self, gen: u64, event: SearchEvent) {
        if gen != self.search.gen {
            return;
        }
        match event {
            SearchEvent::Results { source, results } => {
                let st = self.search.per_source.entry(source).or_default();
                st.count += results.len();
                self.search.collected.extend(results);
                let mut merged = shims::dedupe(self.search.collected.clone());
                default_order(&mut merged);
                self.search.results = merged;
            }
            SearchEvent::Done(report) => {
                let st = self.search.per_source.entry(report.id.clone()).or_default();
                st.loading = false;
                if report.code != "ok" {
                    st.error = Some(report.error.clone().unwrap_or_else(|| report.code.clone()));
                    st.code = Some(outage_code(&report));
                    st.count = 0;
                }
                self.search.done += 1;
            }
            SearchEvent::Finished => {
                for st in self.search.per_source.values_mut() {
                    st.loading = false;
                }
            }
        }
        self.refresh_list();
    }

    pub fn browsing(&self) -> bool {
        self.query.trim().is_empty()
    }

    /// Nothing to search: no indexers and no `builtinIndexers`.
    pub fn no_sources(&self) -> bool {
        self.sources.is_empty()
    }

    pub fn results_status(&self) -> Status {
        let s = &self.search;
        let errored: Vec<&SourceMeta> = self
            .sources
            .iter()
            .filter(|m| s.per_source.get(&m.id).map(|x| x.error.is_some()).unwrap_or(false))
            .collect();
        let tab = self.tab_sources();
        let tab_errored = !tab.is_empty() && tab.iter().all(|m| s.per_source.get(&m.id).map(|x| x.error.is_some()).unwrap_or(false));
        let pending = tab.iter().any(|m| s.per_source.get(&m.id).map(|x| x.loading).unwrap_or(false));
        let n = self.list.len();
        let sort_note = if self.sort == Sort::None { String::new() } else { crate::i18n::trf("  {} sort: {}", &[&(icon::DOT), &(super::list::sort_label(self.sort))]) };
        let filter_note = if self.hide_dead { crate::i18n::trf("  {} alive only", &[&(icon::DOT)]) } else { String::new() };
        let head = if self.browsing() { crate::i18n::tr("newest across all sources").to_string() } else { format!("{n} result{}", if n == 1 { "" } else { "s" }) };
        let codes = |list: &[&SourceMeta]| {
            let mut c: Vec<String> = Vec::new();
            for m in list {
                if let Some(code) = s.per_source.get(&m.id).and_then(|x| x.code.clone()) {
                    if !c.contains(&code) {
                        c.push(code);
                    }
                }
            }
            if c.is_empty() { String::new() } else { format!(" ({})", c.join(", ")) }
        };
        let own_failures = |list: &[&SourceMeta]| -> Vec<String> {
            list.iter()
                .filter(|m| m.id.starts_with(CUSTOM_SOURCE_PREFIX))
                .filter_map(|m| s.per_source.get(&m.id).and_then(|x| x.error.clone()))
                .collect()
        };
        let worded = |f: &[String]| if f.is_empty() { String::new() } else { clean_text(&f.join(", ")) };
        let status_room = (self.content_width() as usize).saturating_sub(4).max(24);

        if self.sources.is_empty() {
            return Status::Warn(crate::i18n::tr(NO_SOURCES_HEAD).into());
        }
        if pending {
            if n > 0 {
                return Status::HeadSpinner(format!("{head}{sort_note}{filter_note}"));
            }
            return Status::Spinner(if self.browsing() { crate::i18n::tr("Loading…").into() } else { crate::i18n::tr("Searching…").into() });
        }
        if n == 0 {
            if s.total > 0 && errored.len() >= s.total {
                return Status::Warn(crate::i18n::trf("Couldn't reach any source. They may be down{}.", &[&(codes(&errored))]));
            }
            if tab_errored && self.section.group().is_some() {
                let who = if tab.len() == 1 { crate::i18n::tr("The source").to_string() } else { crate::i18n::trf("All {} sources", &[&(tab.len())]) };
                return Status::Warn(crate::i18n::trf("Couldn't reach {}. {who} may be down{}.", &[&(self.section.label()), &who, &(codes(&tab))]));
            }
            if self.hide_dead {
                let base = self.tab_base();
                if !base.is_empty() && base.iter().all(|r| r.seeders == 0) {
                    return Status::Dim(crate::i18n::tr("All results have zero seeders. Press z to show them.").into());
                }
            }
            let own = worded(&own_failures(&tab));
            let elsewhere = !s.results.is_empty() && self.section.group().is_some();
            let none = if elsewhere {
                crate::i18n::trf("No {} results yet.{}", &[&(self.section.label().to_lowercase()), &(if own.is_empty() { crate::i18n::tr(" Try another tab or a search.") } else { "" })])
            } else if self.browsing() {
                crate::i18n::tr("Nothing new right now.").into()
            } else {
                format!("No results for \"{}\".", truncate(&self.query, 28))
            };
            if own.is_empty() {
                return Status::Dim(none);
            }
            let room = status_room.saturating_sub(none.chars().count() + 2).max(8);
            return Status::DimWarn(none, format!("  {}", truncate(&own, room)));
        }
        let tail = format!("{sort_note}{filter_note}");
        if errored.is_empty() {
            return Status::Dim(format!("{head}{tail}"));
        }
        let all: Vec<&SourceMeta> = self.sources.iter().collect();
        let failed = own_failures(&all);
        let own = worded(&failed);
        let ec = errored.len();
        let counted = format!("{ec} source{} down", if ec == 1 { "" } else { "s" });
        let alone = failed.len() == ec;
        let used = head.chars().count() + tail.chars().count() + if alone { 4 } else { counted.chars().count() + 6 };
        let room = status_room as i64 - used as i64;
        let said = if !own.is_empty() && room >= 8 { truncate(&own, room as usize) } else { String::new() };
        let note = if said.is_empty() { counted } else if alone { said } else { format!("{counted}: {said}") };
        Status::Dim(format!("{head}  ({note}){tail}"))
    }

    // ---- transitions ------------------------------------------------------
    fn set_region(&mut self, r: Region) {
        self.region = r;
        if r != Region::Content {
            self.mode = ResultMode::List;
        }
    }

    pub fn set_section(&mut self, s: Section) -> Vec<Effect> {
        if s == self.section {
            return vec![];
        }
        let was_cat = self.section.is_category();
        self.section = s;
        let mut fx = vec![];
        if s.is_category() {
            if was_cat && self.view == View::Browser {
                self.reset_results_ui();
                self.refresh_list();
            } else if self.view == View::Browser {
                fx = self.remount_results();
            }
        } else if s == Section::Downloads {
            self.dl_cursor = 0;
        } else {
            self.seed_cursor = 0;
        }
        fx
    }

    fn enter_browser(&mut self) -> Vec<Effect> {
        if self.view == View::Browser {
            return vec![];
        }
        self.view = View::Browser;
        if self.notice.is_some() {
            self.notice_at = Some(Instant::now());
        }
        if self.section.is_category() {
            return self.remount_results();
        }
        vec![]
    }

    fn go_splash(&mut self) {
        self.view = View::Splash;
        self.splash_field = TextField::default();
        self.mode = ResultMode::List;
    }

    fn follow_downloads(&mut self) -> Vec<Effect> {
        let fx = self.set_section(Section::Downloads);
        self.set_region(Region::Content);
        fx
    }

    /// Queue with the default folder (TS `startDownload`).
    fn start_download(&mut self, inputs: Vec<DownloadInput>, clear_marks: bool) -> Vec<Effect> {
        if inputs.is_empty() {
            return vec![];
        }
        if let [one] = inputs.as_slice() {
            if one.link.is_some() {
                self.set_notice(crate::i18n::trf("Reading torrent file: {}", &[&(truncate(&clean_text(&one.name), 40))]));
            }
        }
        vec![Effect::Download { inputs, dir: None, at: self.place(), clear_marks }]
    }

    /// A magnet / infohash / .torrent path typed, pasted, dropped or handed
    /// over. Returns None when the text is neither.
    fn open_input(&mut self, text: &str) -> Option<Vec<Effect>> {
        let t = text.trim();
        if t.is_empty() {
            return None;
        }
        if let Some(m) = (self.parse)(t) {
            let mut fx = self.enter_browser();
            fx.extend(self.start_download(vec![DownloadInput::from_magnet(&m)], false));
            return Some(fx);
        }
        if let Some(path) = shims::resolve_torrent_path(t) {
            return Some(self.start_from_torrent_file(path));
        }
        None
    }

    fn start_from_torrent_file(&mut self, path: PathBuf) -> Vec<Effect> {
        self.set_notice(crate::i18n::trf("Reading torrent file: {}", &[&(truncate(&path.to_string_lossy(), 48))]));
        let mut fx = self.enter_browser();
        fx.push(Effect::AddTorrentFile { path, at: self.place() });
        fx
    }

    pub fn submit_query(&mut self, raw: &str) -> Vec<Effect> {
        let q = raw.trim().to_string();
        if !q.is_empty() {
            if let Some(fx) = self.open_input(&q) {
                return fx;
            }
        }
        let changed = q != self.query;
        self.query = q;
        let mut fx = vec![];
        if !self.section.is_category() {
            self.section = Section::All;
            if self.view == View::Browser {
                fx = self.remount_results();
            }
        }
        if self.view != View::Browser {
            fx.extend(self.enter_browser());
        } else if changed && fx.is_empty() {
            self.reset_results_ui();
            fx.push(self.start_search());
        }
        self.set_region(Region::Content);
        fx
    }

    // ---- messages from the runtime ---------------------------------------
    pub fn on_msg(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Notice(s) => self.set_notice(s),
            Msg::Follow(at) => {
                if self.place() == at && !at.typing {
                    return self.follow_downloads();
                }
            }
            Msg::Search { gen, event } => self.apply_search(gen, event),
            Msg::Snapshot { items, seeds, history } => {
                self.items = items;
                self.seeds = seeds;
                self.history = history;
            }
            Msg::Completed(name) => self.set_notice(format!("{} {}", icon::DONE, truncate(&clean_text(&name), 40))),
            Msg::Handoff(Handoff::Torrent(p)) => return self.start_from_torrent_file(PathBuf::from(p)),
            Msg::Handoff(Handoff::Magnet(m)) => match (self.parse)(&m) {
                Some(_) => return self.open_input(&m).unwrap_or_default(),
                None => self.set_notice(crate::i18n::tr("Couldn't read that magnet link.")),
            },
            Msg::Pasted(text) => {
                let text = text.trim().to_string();
                if text.is_empty() {
                    self.set_notice(crate::i18n::tr("Clipboard is empty."));
                    return vec![];
                }
                let found = find_magnet(&text).unwrap_or(&text).to_string();
                if (self.parse)(&found).is_some() {
                    return self.open_input(&found).unwrap_or_default();
                }
                if let Some(p) = shims::resolve_torrent_path(&text) {
                    return self.start_from_torrent_file(p);
                }
                self.set_notice(crate::i18n::tr("No magnet link on the clipboard."));
            }
            Msg::DownloadDirReady(dir) => {
                self.config.download_dir = dir.clone();
                self.set_notice(crate::i18n::trf("Download folder: {}", &[&(truncate(&dir.to_string_lossy(), 48))]));
                return vec![Effect::SaveConfig(self.config.clone())];
            }
            Msg::LastDownloadToDir(d) => self.last_download_to_dir = Some(d),
            Msg::ClearMarks => self.marked.clear(),
        }
        vec![]
    }

    // ---- input ------------------------------------------------------------
    pub fn on_mouse(&mut self, m: MouseEvent) -> Vec<Effect> {
        let code = match m.kind {
            MouseEventKind::ScrollUp => KeyCode::Up,
            MouseEventKind::ScrollDown => KeyCode::Down,
            _ => return vec![],
        };
        self.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// Bracketed paste / drag-drop.
    pub fn on_paste(&mut self, text: &str) -> Vec<Effect> {
        if self.view == View::Splash {
            self.splash_field.insert(text);
            return vec![];
        }
        if let Some(p) = self.prompt.as_mut() {
            match p {
                Prompt::Folder(f) | Prompt::Trackers(f) => f.insert(text),
                Prompt::DownloadTo { field, .. } => field.insert(text),
            };
            return vec![];
        }
        if self.results_focused() && self.mode == ResultMode::Search {
            self.search_field.insert(text);
            return vec![];
        }
        if self.results_focused() && self.mode == ResultMode::Filter {
            if self.filter_field.insert(text) == FieldEvent::Changed {
                self.text_filter = self.filter_field.value();
                self.refresh_list();
            }
            return vec![];
        }
        // Dropped onto the list: take a magnet or .torrent, ignore anything else.
        let found = find_magnet(text).unwrap_or(text).to_string();
        self.open_input(&found).unwrap_or_default()
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.kind == KeyEventKind::Release {
            return vec![];
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            self.quit = true;
            return vec![Effect::Quit];
        }
        if self.view == View::Splash {
            if key.code == KeyCode::Esc {
                self.quit = true;
                return vec![Effect::Quit];
            }
            return match self.splash_field.handle_key(key) {
                FieldEvent::Submit(v) => self.submit_query(&v),
                FieldEvent::ExitDown => self.submit_query(""),
                _ => vec![],
            };
        }
        if self.prompt.is_some() {
            return self.prompt_key(key);
        }
        if self.results_focused() && matches!(self.mode, ResultMode::Search | ResultMode::Filter) {
            return self.field_key(key);
        }
        if self.help {
            self.help = false;
            return vec![];
        }
        let ch = match key.code {
            KeyCode::Char(c) if !ctrl => Some(c),
            _ => None,
        };
        match (key.code, ch) {
            (_, Some('?')) => {
                self.help = true;
                return vec![];
            }
            (_, Some('o')) => {
                self.prompt = Some(Prompt::Folder(TextField::new(&self.config.download_dir.to_string_lossy())));
                return vec![];
            }
            (_, Some('t')) => {
                self.prompt = Some(Prompt::Trackers(TextField::new(&self.config.trackers.join(", "))));
                return vec![];
            }
            (_, Some('m')) => return vec![Effect::PasteClipboard],
            (KeyCode::Tab | KeyCode::BackTab, _) => {
                let r = if self.region == Region::Sidebar { Region::Content } else { Region::Sidebar };
                self.set_region(r);
                return vec![];
            }
            (KeyCode::Right, _) | (_, Some('l')) => {
                if self.region == Region::Sidebar {
                    self.set_region(Region::Content);
                }
                return vec![];
            }
            (KeyCode::Left, _) | (_, Some('h')) => {
                if self.region == Region::Content {
                    self.set_region(Region::Sidebar);
                }
                return vec![];
            }
            (KeyCode::Esc, _) if !(self.results_focused() && self.mode == ResultMode::Detail) => {
                if self.region == Region::Content {
                    self.set_region(Region::Sidebar);
                } else {
                    self.go_splash();
                }
                return vec![];
            }
            (_, Some('q')) => {
                self.quit = true;
                return vec![Effect::Quit];
            }
            _ => {}
        }
        if self.region == Region::Sidebar {
            return self.sidebar_key(key);
        }
        match self.section {
            Section::Downloads => self.downloads_key(key),
            Section::Seeding => self.seeding_key(key),
            _ => self.results_key(key),
        }
    }

    fn prompt_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.code == KeyCode::Esc {
            self.prompt = None;
            return vec![];
        }
        let ev = match self.prompt.as_mut().unwrap() {
            Prompt::Folder(f) | Prompt::Trackers(f) => f.handle_key(key),
            Prompt::DownloadTo { field, .. } => field.handle_key(key),
        };
        let FieldEvent::Submit(raw) = ev else { return vec![] };
        match self.prompt.take().unwrap() {
            Prompt::Folder(_) => {
                if raw.trim().is_empty() {
                    return vec![];
                }
                let dir = normalize_dir(&raw);
                if dir == self.config.download_dir {
                    self.set_notice(crate::i18n::tr("Download folder unchanged."));
                    return vec![];
                }
                vec![Effect::SetDownloadDir(dir)]
            }
            Prompt::Trackers(_) => {
                let list = parse_trackers(&raw);
                if list == self.config.trackers {
                    self.set_notice(crate::i18n::tr("Trackers unchanged."));
                    return vec![];
                }
                self.set_notice(if list.is_empty() {
                    crate::i18n::tr("Cleared extra trackers.").to_string()
                } else {
                    crate::i18n::trf("Saved {} tracker{}.", &[&(list.len()), &(if list.len() == 1 { "" } else { "s" })])
                });
                self.config.trackers = list;
                vec![Effect::SaveConfig(self.config.clone())]
            }
            Prompt::DownloadTo { inputs, clear_marks, .. } => {
                if raw.trim().is_empty() {
                    return vec![];
                }
                let dir = normalize_dir(&raw);
                vec![Effect::Download { inputs, dir: Some(dir), at: self.place(), clear_marks }]
            }
        }
    }

    fn field_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if key.code == KeyCode::Esc {
            self.mode = ResultMode::List;
            return vec![];
        }
        if self.mode == ResultMode::Search {
            return match self.search_field.handle_key(key) {
                FieldEvent::Submit(v) => {
                    self.mode = ResultMode::List;
                    self.submit_query(&v)
                }
                FieldEvent::ExitDown => {
                    self.mode = ResultMode::List;
                    vec![]
                }
                FieldEvent::ExitLeft => {
                    self.set_region(Region::Sidebar);
                    vec![]
                }
                _ => vec![],
            };
        }
        match self.filter_field.handle_key(key) {
            FieldEvent::Changed => {
                self.text_filter = self.filter_field.value();
                self.refresh_list();
            }
            FieldEvent::Submit(v) => {
                self.text_filter = v.trim().to_string();
                self.mode = ResultMode::List;
                self.refresh_list();
            }
            FieldEvent::ExitDown | FieldEvent::ExitLeft => {
                self.text_filter = self.text_filter.trim().to_string();
                self.mode = ResultMode::List;
                self.refresh_list();
            }
            FieldEvent::None => {}
        }
        vec![]
    }

    fn sidebar_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let idx = Section::NAV.iter().position(|s| *s == self.section).unwrap_or(0);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.set_section(Section::NAV[wrap_step(idx, -1, Section::NAV.len())]),
            KeyCode::Down | KeyCode::Char('j') => self.set_section(Section::NAV[wrap_step(idx, 1, Section::NAV.len())]),
            KeyCode::Enter => {
                self.set_region(Region::Content);
                vec![]
            }
            _ => vec![],
        }
    }

    fn move_to(&mut self, n: usize) {
        self.cursor = n;
        self.selected = self.list.get(n).map(|r| r.info_hash.clone());
    }

    fn results_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        if self.mode == ResultMode::Detail {
            let Some(d) = self.detail.clone() else {
                self.mode = ResultMode::List;
                return vec![];
            };
            return match key.code {
                KeyCode::Esc => {
                    self.mode = ResultMode::List;
                    self.detail = None;
                    vec![]
                }
                KeyCode::Char('d') => self.start_download(vec![DownloadInput::from_result(&d)], false),
                KeyCode::Char('D') => self.request_download_to(vec![DownloadInput::from_result(&d)], false),
                KeyCode::Char('y') => vec![Effect::CopyMagnet { name: d.name.clone(), magnet: d.magnet.clone() }],
                KeyCode::Char('e') => {
                    self.set_notice(crate::i18n::tr("Fetching torrent metadata…"));
                    vec![Effect::FetchExport { input: DownloadInput::from_result(&d), dir: self.config.download_dir.clone() }]
                }
                _ => vec![],
            };
        }
        let clamped = self.clamped();
        let len = self.list.len();
        let page = self.results_list_height().saturating_sub(1).max(1);
        match key.code {
            KeyCode::Char('/') => self.enter_search_mode(),
            KeyCode::Up | KeyCode::Char('k') => {
                if len > 0 && clamped > 0 {
                    self.move_to(clamped - 1);
                } else {
                    self.enter_search_mode();
                }
            }
            KeyCode::Char('s') => {
                self.sort = next_sort(self.sort);
                self.refresh_list();
            }
            KeyCode::Char('z') => {
                self.hide_dead = !self.hide_dead;
                self.refresh_list();
            }
            KeyCode::Char('f') => {
                self.filter_field = TextField::new(&self.text_filter);
                self.mode = ResultMode::Filter;
            }
            _ if len == 0 => {}
            KeyCode::Down | KeyCode::Char('j') => self.move_to(wrap_step(clamped, 1, len)),
            KeyCode::PageUp => self.move_to(clamped.saturating_sub(page)),
            KeyCode::PageDown => self.move_to((clamped + page).min(len - 1)),
            KeyCode::Home => self.move_to(0),
            KeyCode::End => self.move_to(len - 1),
            KeyCode::Enter => {
                self.detail = self.list.get(clamped).cloned();
                if self.detail.is_some() {
                    self.mode = ResultMode::Detail;
                }
            }
            KeyCode::Char(' ') => {
                if let Some(r) = self.list.get(clamped) {
                    let id = r.info_hash.clone();
                    if !self.marked.remove(&id) {
                        self.marked.insert(id);
                    }
                }
            }
            KeyCode::Char(c @ ('d' | 'D')) => {
                let batch: Vec<DownloadInput> =
                    self.list.iter().filter(|r| self.marked.contains(&r.info_hash)).map(DownloadInput::from_result).collect();
                let targets = if !batch.is_empty() {
                    batch
                } else {
                    self.list.get(clamped).map(DownloadInput::from_result).into_iter().collect()
                };
                if targets.is_empty() {
                    return vec![];
                }
                if c == 'd' {
                    self.marked.clear();
                    return self.start_download(targets, false);
                }
                return self.request_download_to(targets, true);
            }
            KeyCode::Char('y') => {
                if let Some(r) = self.list.get(clamped) {
                    return vec![Effect::CopyMagnet { name: r.name.clone(), magnet: r.magnet.clone() }];
                }
            }
            _ => {}
        }
        vec![]
    }

    fn enter_search_mode(&mut self) {
        self.search_field = TextField::new(&self.query);
        self.mode = ResultMode::Search;
    }

    fn request_download_to(&mut self, inputs: Vec<DownloadInput>, clear_marks: bool) -> Vec<Effect> {
        if inputs.is_empty() {
            return vec![];
        }
        let start = self.last_download_to_dir.clone().unwrap_or_else(|| self.config.download_dir.to_string_lossy().into_owned());
        self.prompt = Some(Prompt::DownloadTo { inputs, field: TextField::new(&start), clear_marks });
        vec![]
    }

    fn downloads_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let active: Vec<QueueItem> = self.active().into_iter().cloned().collect();
        let total = active.len() + self.history.len();
        if total == 0 {
            return vec![];
        }
        let c = self.dl_cursor.min(total - 1);
        let in_active = c < active.len();
        let q = |op| vec![Effect::Queue(op)];
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.dl_cursor = wrap_step(c, -1, total),
            KeyCode::Down | KeyCode::Char('j') => self.dl_cursor = wrap_step(c, 1, total),
            KeyCode::Char('f') => return q(QueueOp::RetryFailed),
            KeyCode::Char('e') => {
                let dir = if in_active { active[c].dir.clone() } else { self.history[c - active.len()].dir.clone() };
                return vec![Effect::OpenFolder(dir)];
            }
            KeyCode::Char('s') => {
                let (id, name) = if in_active {
                    (active[c].id.clone(), active[c].name.clone())
                } else {
                    let h = &self.history[c - active.len()];
                    (h.id.clone(), h.name.clone())
                };
                return vec![Effect::ExportTorrent { id, name }];
            }
            _ if in_active => {
                let it = &active[c];
                match key.code {
                    KeyCode::Char('c') => return q(QueueOp::Cancel(it.id.clone())),
                    KeyCode::Char('p') => return q(QueueOp::TogglePause(it.id.clone())),
                    _ => {}
                }
            }
            _ => {
                let h = self.history[c - active.len()].clone();
                match key.code {
                    KeyCode::Enter | KeyCode::Char('d') => {
                        let input = DownloadInput {
                            id: h.id,
                            name: h.name,
                            magnet: h.magnet,
                            source: h.source,
                            size_bytes: Some(h.size_bytes),
                            ..Default::default()
                        };
                        return self.start_download(vec![input], false);
                    }
                    KeyCode::Char('c') => return q(QueueOp::RemoveHistory(h.id)),
                    KeyCode::Char('C') => return q(QueueOp::ClearHistory),
                    _ => {}
                }
            }
        }
        vec![]
    }

    fn seeding_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let total = self.history.len();
        if total == 0 {
            return vec![];
        }
        let c = self.seed_cursor.min(total - 1);
        let h = self.history[c].clone();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.seed_cursor = wrap_step(c, -1, total),
            KeyCode::Down | KeyCode::Char('j') => self.seed_cursor = wrap_step(c, 1, total),
            KeyCode::Char('p') => {
                if self.seed_for(&h.id).map(|s| s.status) == Some(SeedStatus::Missing) {
                    self.set_notice(format!("{} That file isn't on disk anymore.", icon::WARN));
                }
                return vec![Effect::Queue(QueueOp::ToggleSeeding(h.id))];
            }
            KeyCode::Char('c') => return vec![Effect::Queue(QueueOp::RemoveHistory(h.id))],
            KeyCode::Char('C') => return vec![Effect::Queue(QueueOp::ClearHistory)],
            KeyCode::Char('e') => return vec![Effect::OpenFolder(h.dir)],
            _ => {}
        }
        vec![]
    }
}

/// First `magnet:?xt=urn:btih:...` in free text.
pub fn find_magnet(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    let i = lower.find("magnet:?xt=urn:btih:")?;
    let rest = &text[i..];
    let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>')).unwrap_or(rest.len());
    Some(&rest[..end])
}

/// The "download to" prompt's subject line.
pub fn download_subject(inputs: &[DownloadInput]) -> String {
    if let [only] = inputs {
        return match only.size_bytes.filter(|s| *s > 0) {
            Some(s) => format!("{}  {}  {}", clean_text(&only.name), icon::DOT, format_bytes(s)),
            None => clean_text(&only.name),
        };
    }
    let total: u64 = inputs.iter().filter_map(|i| i.size_bytes).sum();
    if total > 0 {
        format!("{} torrents  {}  {}", inputs.len(), icon::DOT, format_bytes(total))
    } else {
        format!("{} torrents", inputs.len())
    }
}

/// One dim status line for the trackers prompt.
pub fn trackers_status(saved: &[String], field: &str) -> String {
    let next = parse_trackers(field);
    let tokens = field.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.trim().is_empty()).count();
    let ignored = tokens.saturating_sub(next.len());
    let saved_label = if saved.is_empty() { "none saved".to_string() } else { format!("{} saved", saved.len()) };
    if ignored == 0 && next == saved {
        return if saved.is_empty() {
            "none saved · comma or space separated".into()
        } else {
            format!("{saved_label} · comma or space separated · empty clears")
        };
    }
    if tokens == 0 {
        return format!("{saved_label} → empty clears all");
    }
    let mut line = format!("{saved_label} → will save {}", next.len());
    if ignored > 0 {
        line.push_str(&format!(" · {ignored} ignored"));
    }
    line
}

/// Results list window for rendering: (start, rows).
pub fn results_window(app: &App) -> (usize, usize) {
    let h = app.results_list_height();
    (window_start(app.clamped(), app.list.len(), h), h)
}
