//! ratatui TUI. OWNER: ui agent.
//!
//! `state` holds the whole UI state machine (keys -> `Effect`s), `render`
//! draws it, and this module is the runtime: terminal setup, the event loop,
//! and running effects on background tasks so the UI never blocks on the
//! network or the engine.
mod clipboard;
mod handoff;
mod keymap;
mod list;
mod render;
mod shims;
mod state;
mod text_field;
mod theme;
#[cfg(test)]
mod tests;

use crate::config;
use crate::engine::{AddOutcome, Queue};
use crate::sources::{self, magnet::parse_input, torrent_file};
use crate::types::{AddInput, DownloadStatus, QueueEvent, LINK_KEY};
use crate::util::format::{clean_text, truncate};
use crossterm::event::{Event, EventStream};
use futures::StreamExt;
use state::{App, DownloadInput, Effect, Handoff, Msg, Place, QueueOp, Section, SourceMeta, View};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

pub struct LaunchArgs {
    /// Magnet / infohash / .torrent path given on the command line.
    pub initial_input: Option<String>,
    pub playlist: bool,
}

const SEARCH_TIMEOUT: Duration = Duration::from_secs(15);
const SNAPSHOT_MIN: Duration = Duration::from_millis(200);
/// Re-read the queue this often even when it sent no event (safety net; the
/// engine sends one every second while anything is active).
const SNAPSHOT_MAX: Duration = Duration::from_secs(10);
/// Idle screens still redraw this often (relative times, clocks).
const REDRAW_IDLE: Duration = Duration::from_secs(1);

/// Text from the command line / a handoff -> what to send.
fn handoff_for(input: &str) -> Handoff {
    if parse_input(input).is_some() {
        return Handoff::Magnet(input.trim().to_string());
    }
    let p = shims::resolve_torrent_path(input).unwrap_or_else(|| PathBuf::from(input.trim()));
    let abs = std::fs::canonicalize(&p).unwrap_or_else(|_| std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p));
    Handoff::Torrent(abs.to_string_lossy().into_owned())
}

/// Hand a magnet/.torrent to an already-running TUI over the handoff socket.
/// Returns true if a running TUI accepted it (caller then exits).
pub async fn handoff_send(input: &str) -> bool {
    let msg = handoff_for(input);
    handoff::send(Some(&msg), &config::handoff_endpoint()).await
}

struct TermGuard;
impl TermGuard {
    fn enter() -> anyhow::Result<(Self, ratatui::DefaultTerminal)> {
        let term = ratatui::try_init()?;
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::EnableMouseCapture,
            crossterm::event::EnableBracketedPaste,
            crossterm::terminal::SetTitle("torust")
        );
        Ok((TermGuard, term))
    }
}
impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::DisableMouseCapture,
            crossterm::event::DisableBracketedPaste
        );
        ratatui::restore();
    }
}

fn source_metas() -> Vec<SourceMeta> {
    sources::registry()
        .iter()
        .map(|s| SourceMeta { id: s.id(), label: s.label(), groups: s.groups().to_vec(), reports_health: s.reports_health() })
        .collect()
}

pub async fn run(queue: Queue, args: LaunchArgs) -> anyhow::Result<()> {
    let _ = args.playlist; // the engine was started with it
    let cfg = config::load_config();
    queue.set_trackers(cfg.trackers.clone());
    let mut app = App::new(cfg, source_metas(), parse_input);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Msg>();
    let _inbox = handoff::claim(&config::handoff_endpoint(), tx.clone()).await;
    let rt = Runtime { queue: queue.clone(), tx: tx.clone(), gen: Arc::new(AtomicU64::new(0)), links: Default::default() };

    let snapshot = |app: &mut App| {
        app.on_msg(Msg::Snapshot { items: queue.items(), seeds: queue.seeds(), history: queue.history() });
    };
    snapshot(&mut app);

    if let Some(input) = args.initial_input.as_deref().filter(|s| !s.trim().is_empty()) {
        app.view = View::Browser;
        app.section = Section::Downloads;
        let fx = app.on_msg(Msg::Handoff(handoff_for(input)));
        for e in fx {
            rt.exec(e, &app);
        }
    }

    let (guard, mut term) = TermGuard::enter()?;
    let result = event_loop(&mut app, &mut rx, &rt, &mut term).await;
    drop(term);
    drop(guard);
    queue.shutdown().await;
    result
}

async fn event_loop(
    app: &mut App,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>,
    rt: &Runtime,
    term: &mut ratatui::DefaultTerminal,
) -> anyhow::Result<()> {
    let mut events = EventStream::new();
    let mut qev = rt.queue.subscribe();
    let mut tick = tokio::time::interval(Duration::from_millis(theme::SHEEN_TICK_MS));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty_q = false;
    let mut last_snap = Instant::now();
    let mut last_draw = Instant::now();
    // Draw the first frame on the first pass, not after REDRAW_IDLE.
    let mut first_frame = true;
    let mut title_active = usize::MAX;
    if let Ok(sz) = term.size() {
        app.cols = sz.width;
        app.rows = sz.height;
    }
    loop {
        let mut redraw = false;
        tokio::select! {
            ev = events.next() => {
                let Some(Ok(ev)) = ev else { break };
                let fx = match ev {
                    Event::Key(k) => app.on_key(k),
                    Event::Mouse(m) => app.on_mouse(m),
                    Event::Paste(p) => app.on_paste(&p),
                    Event::Resize(w, h) => {
                        app.cols = w;
                        app.rows = h;
                        let _ = term.clear();
                        vec![]
                    }
                    _ => vec![],
                };
                for e in fx { rt.exec(e, app); }
                redraw = true;
            }
            Some(msg) = rx.recv() => {
                for e in app.on_msg(msg) { rt.exec(e, app); }
                redraw = true;
            }
            ev = qev.recv() => {
                match ev {
                    Ok(QueueEvent::Completed { name, .. }) => { app.on_msg(Msg::Completed(name)); dirty_q = true; }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => dirty_q = true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        qev = rt.queue.subscribe();
                    }
                }
            }
            _ = tick.tick() => {
                redraw = app.on_tick();
                let since = last_snap.elapsed();
                if (dirty_q && since >= SNAPSHOT_MIN) || since >= SNAPSHOT_MAX {
                    app.on_msg(Msg::Snapshot { items: rt.queue.items(), seeds: rt.queue.seeds(), history: rt.queue.history() });
                    last_snap = Instant::now();
                    dirty_q = false;
                    redraw = true;
                }
                redraw |= app.animating() || last_draw.elapsed() >= REDRAW_IDLE;
            }
        }
        if app.quit {
            break;
        }
        if redraw || std::mem::take(&mut first_frame) {
            last_draw = Instant::now();
            term.draw(|f| {
                render::draw(app, f);
                theme::fit_colors(f.buffer_mut());
            })?;
            let active = app.active_count();
            if active != title_active {
                title_active = active;
                let t = if active > 0 { format!("↓{active} · torust") } else { "torust".into() };
                let _ = crossterm::execute!(std::io::stdout(), crossterm::terminal::SetTitle(t));
            }
        }
    }
    Ok(())
}

// ---- effects ---------------------------------------------------------------

#[derive(Clone)]
struct Runtime {
    queue: Queue,
    tx: UnboundedSender<Msg>,
    gen: Arc<AtomicU64>,
    /// .torrent links already read this session (url -> file).
    links: Arc<tokio::sync::Mutex<HashMap<String, torrent_file::TorrentFileInfo>>>,
}

impl Runtime {
    fn notice(&self, s: impl Into<String>) {
        let _ = self.tx.send(Msg::Notice(s.into()));
    }

    fn exec(&self, e: Effect, app: &App) {
        let rt = self.clone();
        match e {
            Effect::Quit => {}
            Effect::Search { gen, query } => {
                self.gen.store(gen, Ordering::SeqCst);
                let current = self.gen.clone();
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let mut rx = sources::search_all(query, None, SEARCH_TIMEOUT);
                    while let Some(event) = rx.recv().await {
                        if current.load(Ordering::SeqCst) != gen || tx.send(Msg::Search { gen, event }).is_err() {
                            break; // dropping rx cancels the superseded search
                        }
                    }
                });
            }
            Effect::Download { inputs, dir, at, clear_marks } => {
                let default_dir = app.config.download_dir.clone();
                tokio::spawn(async move { rt.download(inputs, dir, default_dir, at, clear_marks).await });
            }
            Effect::AddTorrentFile { path, at } => {
                let default_dir = app.config.download_dir.clone();
                tokio::spawn(async move {
                    let shown = truncate(&path.to_string_lossy(), 48);
                    let bytes = tokio::fs::read(&path).await.ok();
                    let info = match bytes {
                        Some(b) => tokio::task::spawn_blocking(move || torrent_file::magnet_from_torrent_bytes(b)).await.ok().flatten(),
                        None => None,
                    };
                    let Some(info) = info else {
                        rt.notice(format!("Couldn't read a torrent from {shown}."));
                        return;
                    };
                    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let input = DownloadInput {
                        id: info.parsed.info_hash.clone(),
                        name: info.parsed.name.clone().unwrap_or(stem),
                        magnet: info.parsed.magnet.clone(),
                        size_bytes: Some(info.size_bytes),
                        private: info.private.then_some(true),
                        torrent_bytes: Some(info.bytes),
                        ..Default::default()
                    };
                    rt.download(vec![input], None, default_dir, at, false).await;
                });
            }
            Effect::CopyMagnet { name, magnet } => {
                if magnet.is_empty() {
                    self.notice(format!("No magnet link for {}. Add it to get its torrent.", truncate(&clean_text(&name), 32)));
                    return;
                }
                tokio::spawn(async move {
                    let m = magnet.clone();
                    let ok = tokio::task::spawn_blocking(move || clipboard::write(&m)).await.unwrap_or(false);
                    rt.notice(if ok {
                        format!("Copied magnet: {}", truncate(&clean_text(&magnet), 60))
                    } else {
                        format!("Couldn't copy magnet for {}.", truncate(&clean_text(&name), 32))
                    });
                });
            }
            Effect::PasteClipboard => {
                tokio::spawn(async move {
                    let text = tokio::task::spawn_blocking(clipboard::read).await.unwrap_or_default();
                    let _ = rt.tx.send(Msg::Pasted(text));
                });
            }
            Effect::OpenFolder(dir) => {
                tokio::spawn(async move {
                    let d = dir.clone();
                    let ok = Path::new(&dir).exists()
                        && tokio::task::spawn_blocking(move || open::that(&d).is_ok()).await.unwrap_or(false);
                    rt.notice(if ok {
                        format!("Opened: {}", truncate(&dir, 48))
                    } else {
                        format!("Couldn't open folder: {}", truncate(&dir, 48))
                    });
                });
            }
            Effect::ExportTorrent { id, name } => {
                tokio::spawn(async move {
                    match rt.queue.export_torrent_file(&id).await {
                        Some(p) => rt.notice(format!("Exported torrent file: {}", truncate(&p.to_string_lossy(), 48))),
                        None => rt.notice(format!("No torrent file yet for {}.", truncate(&clean_text(&name), 32))),
                    }
                });
            }
            Effect::FetchExport { input, dir } => {
                tokio::spawn(async move { rt.fetch_export(input, dir).await });
            }
            Effect::Queue(op) => {
                tokio::spawn(async move {
                    let q = &rt.queue;
                    match op {
                        QueueOp::TogglePause(id) => q.toggle_pause(&id).await,
                        QueueOp::Cancel(id) => q.cancel(&id).await,
                        QueueOp::RetryFailed => q.retry_failed().await,
                        QueueOp::RemoveHistory(id) => q.remove_history(&id),
                        QueueOp::ClearHistory => q.clear_history(),
                        QueueOp::ToggleSeeding(id) => q.toggle_seeding(&id).await,
                    }
                });
            }
            Effect::SaveConfig(cfg) => {
                self.queue.set_trackers(cfg.trackers.clone());
                tokio::task::spawn_blocking(move || {
                    let _ = config::save_config(&cfg);
                });
            }
            Effect::SetDownloadDir(dir) => {
                tokio::spawn(async move {
                    match tokio::fs::create_dir_all(&dir).await {
                        Ok(()) => {
                            let _ = rt.tx.send(Msg::DownloadDirReady(dir));
                        }
                        Err(_) => rt.notice(format!("Couldn't use folder: {}", truncate(&dir.to_string_lossy(), 48))),
                    }
                });
            }
        }
    }

    /// Read a row's .torrent link (once per session), held to its claimed hash.
    async fn resolve(&self, input: DownloadInput) -> Result<DownloadInput, String> {
        let Some(link) = input.link.clone() else { return Ok(input) };
        let claimed = (!input.id.starts_with(LINK_KEY)).then(|| input.id.to_lowercase());
        let mut cache = self.links.lock().await; // one read at a time
        let info = match cache.get(&link) {
            Some(i) => i.clone(),
            None => {
                let i = torrent_file::read_torrent_link(&link).await.map_err(|e| e.to_string())?;
                cache.insert(link.clone(), i.clone());
                i
            }
        };
        if claimed.is_some_and(|c| c != info.parsed.info_hash) {
            return Err("its torrent file is a different torrent".into());
        }
        Ok(DownloadInput {
            id: info.parsed.info_hash.clone(),
            magnet: info.parsed.magnet.clone(),
            private: info.private.then_some(true),
            size_bytes: input.size_bytes.filter(|s| *s > 0).or(Some(info.size_bytes)),
            torrent_bytes: Some(info.bytes),
            link: None,
            ..input
        })
    }

    async fn download(&self, inputs: Vec<DownloadInput>, dir: Option<PathBuf>, default_dir: PathBuf, at: Place, clear_marks: bool) {
        let custom = dir.is_some();
        let target = dir.unwrap_or(default_dir);
        let shown_dir = truncate(&target.to_string_lossy(), 36);
        let already = |q: &Queue, id: &str| q.items().iter().any(|it| it.id == id && it.status != DownloadStatus::Failed);
        let one_name = |i: &DownloadInput| truncate(&clean_text(&i.name), 40);
        let fresh: Vec<DownloadInput> = if custom { inputs.iter().filter(|i| !already(&self.queue, &i.id)).cloned().collect() } else { inputs.clone() };
        if fresh.is_empty() {
            if clear_marks {
                let _ = self.tx.send(Msg::ClearMarks);
            }
            self.notice(if inputs.len() == 1 {
                format!("Already in queue: {}", one_name(&inputs[0]))
            } else {
                format!("Already in queue: all {} torrents", inputs.len())
            });
            return;
        }
        if tokio::fs::create_dir_all(&target).await.is_err() && custom {
            self.notice(format!("Couldn't use folder: {}", truncate(&target.to_string_lossy(), 48)));
            return;
        }
        if custom {
            let _ = self.tx.send(Msg::LastDownloadToDir(target.to_string_lossy().into_owned()));
        }
        let mut failed: Vec<String> = vec![];
        let mut added: Vec<DownloadInput> = vec![];
        let mut dup: Vec<DownloadInput> = vec![];
        for input in fresh {
            let name = truncate(&clean_text(&input.name), 28);
            let ready = match self.resolve(input).await {
                Ok(r) => r,
                Err(why) => {
                    failed.push(format!("{name}: {why}"));
                    continue;
                }
            };
            if custom && already(&self.queue, &ready.id) {
                dup.push(ready);
                continue;
            }
            let add = AddInput {
                id: ready.id.clone(),
                name: ready.name.clone(),
                magnet: ready.magnet.clone(),
                torrent_bytes: ready.torrent_bytes.clone(),
                source: ready.source.clone(),
                size_bytes: ready.size_bytes.filter(|s| *s > 0),
                seed_time_ms: None,
                private: ready.private,
            };
            match self.queue.add(add, target.clone()).await {
                AddOutcome::Added => added.push(ready),
                AddOutcome::Duplicate => dup.push(ready),
                AddOutcome::Invalid => failed.push(format!("{name}: not a valid torrent")),
            }
        }
        let failure = match failed.len() {
            0 => None,
            1 => Some(format!("Couldn't add {}", failed[0])),
            n => Some(format!("Couldn't add {n} torrents. {}", failed[0])),
        };
        if added.is_empty() {
            if let Some(f) = failure {
                self.notice(f);
            } else if let Some(d) = dup.first() {
                if clear_marks {
                    let _ = self.tx.send(Msg::ClearMarks);
                }
                self.notice(format!("Already in queue: {}", one_name(d)));
            }
            return;
        }
        if clear_marks {
            let _ = self.tx.send(Msg::ClearMarks);
        }
        let text = failure.unwrap_or_else(|| match (added.len(), custom) {
            (1, false) => format!("Added: {}", one_name(&added[0])),
            (n, false) => format!("Added {n} torrents"),
            (1, true) => format!("Added: {} → {shown_dir}", truncate(&clean_text(&added[0].name), 28)),
            (n, true) => format!("Added {n} torrents → {shown_dir}"),
        });
        self.notice(text);
        let _ = self.tx.send(Msg::Follow(at));
    }

    async fn fetch_export(&self, input: DownloadInput, dir: PathBuf) {
        let name = truncate(&clean_text(&input.name), 32);
        if input.link.is_some() {
            match self.resolve(input.clone()).await {
                Ok(r) => {
                    let file = dir.join(export_name(&r.name, &r.id));
                    let ok = tokio::fs::create_dir_all(&dir).await.is_ok()
                        && tokio::fs::write(&file, r.torrent_bytes.unwrap_or_default()).await.is_ok();
                    if ok {
                        self.notice(format!("Exported torrent file: {}", truncate(&file.to_string_lossy(), 48)));
                    } else {
                        self.notice(format!("Couldn't export torrent file for {name}."));
                    }
                }
                Err(why) => self.notice(format!("Couldn't export {name}: {why}")),
            }
            return;
        }
        // No engine call fetches metadata for a magnet that isn't queued; export
        // only what the engine already holds.
        let file = if self.queue.has(&input.id) { self.queue.export_torrent_file(&input.id).await } else { None };
        match file {
            Some(p) => self.notice(format!("Exported torrent file: {}", truncate(&p.to_string_lossy(), 48))),
            None => self.notice(format!("Couldn't export torrent file for {name}. Add it first.")),
        }
    }
}

/// "<clean name>.torrent", filesystem-safe; falls back to the hash.
fn export_name(name: &str, id: &str) -> String {
    let base: String = clean_text(name)
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .take(120)
        .collect();
    let base = base.trim().trim_matches('.').to_string();
    format!("{}.torrent", if base.is_empty() || base == "Untitled" { id.to_string() } else { base })
}
