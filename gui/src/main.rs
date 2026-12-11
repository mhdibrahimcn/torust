//! torust desktop app (iced). `--demo` loads fake data and never touches the
//! network or the download engine.
mod demo;
mod engine;
mod graph;
mod icons;
mod links;
#[cfg(target_os = "macos")]
mod macos;
mod motion;
mod prefs;
mod shell;
#[cfg(test)]
mod shots;
mod state;
mod theme;
mod view;

use iced::keyboard::{self, key::Named, Key};
use iced::{event, window, Element, Event, Size, Subscription, Task};
use shell::progress::ProgressIcon;
use shell::tray::{Tray, TrayAction};
use prefs::FinishAction;
use state::{EngineState, Message, State};
use std::time::{Duration, Instant};
use torust::engine::Queue;

// Faster than the system allocator for view rebuilds and peer churn.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

struct App {
    state: State,
    queue: Option<Queue>,
    http: Option<std::sync::Arc<torust::http::HttpManager>>,
    http_handle: Option<engine::HttpHandle>,
    /// Kept for the subscription: it carries the receiver taken at start.
    handle: Option<engine::QueueHandle>,
    search: Option<iced::task::Handle>,
    /// The picker's running file-list fetch (aborted when it closes).
    preview: Option<iced::task::Handle>,
    /// The tray / menu bar icon (main thread only).
    tray: Option<Tray>,
    /// Making the icon failed: not tried again this run.
    tray_failed: bool,
    awake: Option<shell::awake::Awake>,
    /// Download progress on the Dock icon / taskbar button / launcher
    /// (main thread only).
    progress: Option<ProgressIcon>,
    /// The local API for AI agents, while "Allow AI agents" is on.
    agent_api: Option<torust::daemon::agent::AgentApi>,
    agent_starting: bool,
    /// It failed to start: not tried again until the switch goes off and on.
    agent_failed: bool,
}

impl App {
    fn new(state: State) -> Self {
        Self {
            state,
            queue: None,
            http: None,
            http_handle: None,
            handle: None,
            search: None,
            preview: None,
            tray: None,
            tray_failed: false,
            awake: None,
            progress: None,
            agent_api: None,
            agent_starting: false,
            agent_failed: false,
        }
    }

    /// `hidden`: a login start opens to the tray without a window.
    fn boot(demo: bool, hidden: bool) -> (Self, Task<Message>) {
        if demo {
            return (Self::new(demo::state()), Task::none());
        }
        let prefs = prefs::load();
        let sources = torust::sources::registry()
            .into_iter()
            .map(|s| state::SourceInfo { id: s.id(), label: s.label(), groups: s.groups().to_vec() })
            .collect();
        let start = engine::start(&prefs);
        let disk = engine::run(state::Effect::CheckDisk(prefs.download_dir.clone()), None, None, &prefs, &EngineState::Starting);
        // Say so now when the saved folder can't take downloads (missing
        // drive, no permission), not later as a failed torrent.
        let writable = engine::run(state::Effect::CheckWritable(prefs.download_dir.clone()), None, None, &prefs, &EngineState::Starting);
        // Refresh the login entry (the app may have moved since).
        let login = match prefs.desktop.open_at_login {
            true => engine::run(state::Effect::Autostart { on: true, minimized: prefs.desktop.start_minimized }, None, None, &prefs, &EngineState::Starting),
            false => Task::none(),
        };
        let mut state = State::new(prefs, sources, EngineState::Starting);
        state.can_hide = shell::can_hide_window();
        state.window_hidden = hidden;
        state.window_focused = !hidden;
        let mut app = Self::new(state);
        app.awake = Some(shell::awake::Awake::new());
        app.progress = Some(ProgressIcon::new());
        (app, Task::batch([start, engine::saved_lists(), engine::start_http(), disk, writable, login, engine::probe_tray()]))
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match &msg {
            Message::EngineReady(h) => {
                self.queue = Some(h.0.clone());
                self.handle = Some(h.clone());
                self.link_http();
            }
            Message::HttpReady(h) => {
                self.http = Some(h.0.clone());
                self.http_handle = Some(h.clone());
                self.link_http();
            }
            Message::CloseRequested if self.state.close_hides() => {
                self.state.window_hidden = true;
                return engine::hide_window();
            }
            Message::CloseRequested => return self.close(None),
            Message::Tray(TrayAction::Show) => return self.run(state::Effect::Raise),
            Message::Tray(TrayAction::Quit) => return self.close(None),
            Message::AgentApi(r) => {
                self.agent_starting = false;
                match r {
                    // turned off while it started
                    Ok(api) if !self.state.prefs.agents.enabled => api.stop(),
                    Ok(api) => self.agent_api = Some(api.clone()),
                    Err(e) => {
                        eprintln!("torust: AI agents' local API did not start: {e}");
                        self.agent_failed = true;
                    }
                }
            }
            Message::AgentTick => {
                self.state.agents_connected = self.agent_api.as_ref().map_or(0, |a| a.clients(Duration::from_secs(60)));
                return Task::none();
            }
            _ => {}
        }
        let effects = self.state.update(msg);
        let task = Task::batch(effects.into_iter().map(|e| self.run(e)));
        let shell = self.sync_shell();
        let agents = self.sync_agents();
        Task::batch([task, shell, agents])
    }

    /// The local API for AI agents follows "Allow AI agents" and the prefs
    /// it reads (switches, download folder). Cheap when nothing changed.
    fn sync_agents(&mut self) -> Task<Message> {
        if self.state.engine == EngineState::Demo {
            return Task::none();
        }
        let p = self.state.prefs.agents;
        if !p.enabled {
            if let Some(a) = self.agent_api.take() {
                a.stop();
            }
            self.agent_failed = false;
            self.state.agent_status = state::AgentStatus::Off;
            self.state.agents_connected = 0;
            return Task::none();
        }
        if let Some(a) = &self.agent_api {
            a.sync(p, &self.state.prefs.download_dir);
            return Task::none();
        }
        if self.agent_failed || self.agent_starting {
            return Task::none();
        }
        // It serves the engine and the direct downloads: wait for both.
        let (Some(q), Some(h)) = (self.queue.clone(), self.http.clone()) else {
            self.state.agent_status = state::AgentStatus::Starting;
            return Task::none();
        };
        self.agent_starting = true;
        self.state.agent_status = state::AgentStatus::Starting;
        engine::start_agent_api(q, h, &self.state.prefs)
    }

    /// Tray icon, keep-awake lock, progress on the app icon: follow the
    /// prefs and the downloads. Cheap when nothing changed (runs after every
    /// update).
    fn sync_shell(&mut self) -> Task<Message> {
        if self.state.engine == EngineState::Demo {
            return Task::none();
        }
        let now = Instant::now();
        let d = self.state.prefs.desktop;
        if let Some(a) = self.awake.as_mut() {
            a.set(d.keep_awake && self.state.holds_awake(now));
        }
        // Windows asks iced for the window's handle first (an update follows).
        let mut find = Task::none();
        if let Some(p) = self.progress.as_mut() {
            p.update(self.state.icon_progress(), self.state.completed, self.state.window_hidden, now);
            if p.wants_window(now) {
                find = shell::progress::find_window().map(|()| Message::Noop);
            }
        }
        let want = d.tray && self.state.tray_host == Some(true);
        match (&mut self.tray, want) {
            (Some(t), true) => t.update(&self.state.tray_view()),
            (Some(_), false) => self.tray = None,
            (None, true) if !self.tray_failed => match Tray::new(&self.state.tray_view()) {
                Ok(t) => self.tray = Some(t),
                Err(e) => {
                    eprintln!("torust: no tray icon: {e}");
                    self.tray_failed = true;
                }
            },
            _ => {}
        }
        self.state.tray_shown = self.tray.is_some();
        // Hidden with no icon to bring it back (no tray here, or it was
        // turned off): show the window.
        if self.state.window_hidden && !self.state.tray_shown && self.state.tray_host.is_some() {
            return Task::batch([find, self.run(state::Effect::Raise)]);
        }
        find
    }

    /// The alternative download limit also caps direct downloads.
    fn link_http(&self) {
        if let (Some(q), Some(h)) = (&self.queue, &self.http) {
            q.link_http(h);
        }
    }

    /// Flush both queues, run `then` (shut down), and exit.
    fn close(&mut self, then: Option<FinishAction>) -> Task<Message> {
        if let Some(p) = self.progress.as_mut() {
            p.clear();
        }
        for h in [self.search.take(), self.preview.take()].into_iter().flatten() {
            h.abort();
        }
        self.handle = None;
        self.http_handle = None;
        // agents can't reach a closing app (and the discovery file goes)
        if let Some(a) = self.agent_api.take() {
            a.stop();
        }
        let (q, h) = (self.queue.take(), self.http.take());
        Task::future(async move {
            // Flush queue state; never hang the close on a stuck session.
            let torrents = async {
                if let Some(q) = q {
                    let _ = tokio::time::timeout(Duration::from_secs(5), q.shutdown()).await;
                }
            };
            let direct = async {
                if let Some(h) = h {
                    let _ = tokio::time::timeout(Duration::from_secs(5), h.shutdown()).await;
                }
            };
            tokio::join!(torrents, direct);
            if let Some(a) = then {
                // The window is gone by now: say it in a notification.
                if let Ok(Err(e)) = tokio::task::spawn_blocking(move || engine::system_action(a)).await {
                    eprintln!("torust: {} failed: {e}", a.label());
                    crate::shell::notify::send(format!("Could not {}", a.label().to_lowercase()), e, None, None);
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        })
        .then(|_| iced::exit())
    }

    fn run(&mut self, effect: state::Effect) -> Task<Message> {
        if let state::Effect::Search { .. } = effect {
            if let Some(h) = self.search.take() {
                h.abort();
            }
            let (task, handle) = engine::run(effect, self.queue.clone(), None, &self.state.prefs, &self.state.engine).abortable();
            self.search = Some(handle);
            return task;
        }
        match effect {
            state::Effect::Preview { .. } => {
                if let Some(h) = self.preview.take() {
                    h.abort();
                }
                let (task, handle) = engine::run(effect, self.queue.clone(), None, &self.state.prefs, &self.state.engine).abortable();
                self.preview = Some(handle);
                return task;
            }
            state::Effect::CancelPreview => {
                if let Some(h) = self.preview.take() {
                    h.abort();
                }
                return Task::none();
            }
            state::Effect::Raise => {
                self.state.window_hidden = false;
                return engine::show_window();
            }
            state::Effect::Finish(a) => {
                return match a {
                    FinishAction::None => Task::none(),
                    FinishAction::Sleep => Task::future(async move {
                        match tokio::task::spawn_blocking(move || engine::system_action(a)).await {
                            Ok(Err(e)) => Message::Toast(format!("Could not sleep: {e}"), true),
                            _ => Message::Noop,
                        }
                    }),
                    FinishAction::Quit => self.close(None),
                    FinishAction::Shutdown => self.close(Some(a)),
                };
            }
            _ => {}
        }
        engine::run(effect, self.queue.clone(), self.http.clone(), &self.state.prefs, &self.state.engine)
    }

    fn view(&self) -> Element<'_, Message> {
        view::view(&self.state)
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            event::listen_with(on_event),
            iced::time::every(Duration::from_secs(30)).map(|_| Message::DiskTick),
        ];
        if let Some(h) = &self.handle {
            subs.push(engine::subscription(h));
        }
        if let Some(h) = &self.http_handle {
            subs.push(engine::http_subscription(h));
        }
        if self.state.engine != EngineState::Demo {
            subs.push(engine::links_subscription());
            subs.push(engine::tray_subscription());
            subs.push(engine::agent_subscription());
        }
        if self.agent_api.is_some() && self.state.view == state::View::Integration {
            // the "N agents connected" line
            subs.push(iced::time::every(Duration::from_secs(3)).map(|_| Message::AgentTick));
        }
        if self.state.finish.is_some() {
            subs.push(iced::time::every(Duration::from_millis(500)).map(Message::FinishTick));
        }
        if self.progress.as_ref().is_some_and(ProgressIcon::waiting) {
            // A change to the icon's bar was held back: apply it soon.
            subs.push(iced::time::every(shell::progress::MIN_GAP).map(|_| Message::Noop));
        }
        if self.state.animating() {
            // ~30 Hz is smooth for a 150 ms ease and half the vsync rebuilds.
            subs.push(iced::time::every(Duration::from_millis(33)).map(Message::Frame));
        }
        Subscription::batch(subs)
    }
}

fn on_event(ev: Event, status: event::Status, _: window::Id) -> Option<Message> {
    match ev {
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => match key.as_ref() {
            Key::Character(c) if c.eq_ignore_ascii_case("v") && modifiers.command() && status == event::Status::Ignored => {
                Some(Message::PasteShortcut)
            }
            Key::Named(Named::Escape) => Some(Message::Escape),
            _ => None,
        },
        Event::Window(window::Event::FileHovered(_)) => Some(Message::FileHover(true)),
        Event::Window(window::Event::FilesHoveredLeft) => Some(Message::FileHover(false)),
        Event::Window(window::Event::FileDropped(p)) => Some(Message::FileDropped(p)),
        Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested),
        Event::Window(window::Event::Focused) => Some(Message::WindowFocus(true)),
        Event::Window(window::Event::Unfocused) => Some(Message::WindowFocus(false)),
        _ => None,
    }
}

/// A relative .torrent path from the command line, made absolute (a running
/// app has another working directory).
fn absolute(arg: String) -> String {
    let p = std::path::Path::new(&arg);
    if !arg.contains("://") && !arg.to_ascii_lowercase().starts_with("magnet:") && p.is_relative() && p.exists() {
        if let Ok(abs) = p.canonicalize() {
            return abs.to_string_lossy().into_owned();
        }
    }
    arg
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // AI agents start `torust-gui mcp` (the macOS app ships no torust CLI):
    // the MCP server on stdio, no window. It controls the running app.
    if args.first().map(String::as_str) == Some("mcp") {
        std::process::exit(torust::mcp::run_stdio_blocking());
    }
    // Browsers start the extension's native host through the launcher that
    // Install (Integration panel) writes (`torust-gui native-host ...`), or on
    // Windows this exe directly with the browser's own arguments.
    if torust::http::native::is_host_args(&args) {
        std::process::exit(torust::http::native::run_host());
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "torust-gui [--demo] [--minimized] [magnet:… | file.torrent | https://… | torust://add?url=…]\n       torust-gui mcp\n\n  --demo        show fake data (no network, no downloads)\n  --minimized   start in the tray / menu bar without a window (open at login uses it)\n  links         open in the running app (or this one), each after an Add download? check\n  mcp           MCP server on stdio for AI agents (Claude, Cursor, Codex): it controls\n                the running app (Integration → AI agents has the setup)"
        );
        return Ok(());
    }
    let demo = args.iter().any(|a| a == "--demo");
    // Without a tray icon there would be no way back to a hidden window.
    let hidden = !demo && args.iter().any(|a| a == shell::MINIMIZED_ARG) && shell::can_hide_window() && prefs::load().desktop.tray;
    if !demo {
        // Finder/Dock launches get 256 descriptors; peers need far more.
        torust::util::rlimit::raise_nofile();
        let opened: Vec<String> = links::links_in_args(&args).into_iter().map(absolute).collect();
        // A second launch hands its links (or just "come to the front") to
        // the running app and exits.
        if links::send_to_running(&opened) {
            return Ok(());
        }
        if !opened.is_empty() {
            links::post(opened);
        }
        links::first_run();
        #[cfg(target_os = "macos")]
        macos::install();
        engine::start_early();
    }
    iced::application(move || App::boot(demo, hidden), App::update, App::view)
        .executor::<engine::Executor>()
        .title(|_: &App| "torust".to_string())
        .subscription(App::subscription)
        .theme(|_: &App| theme::theme())
        .font(theme::FONT_REGULAR)
        .font(theme::FONT_MEDIUM)
        .font(theme::FONT_SEMIBOLD)
        .default_font(theme::INTER)
        .antialiasing(true)
        .exit_on_close_request(false)
        .window(window::Settings {
            size: Size::new(1200.0, 760.0),
            min_size: Some(Size::new(960.0, 620.0)),
            // Title bar and taskbar (Windows, Linux); macOS uses the bundle's.
            icon: window::icon::from_file_data(include_bytes!("../../packaging/linux/torust.png"), None).ok(),
            visible: !hidden,
            ..Default::default()
        })
        .run()
}
