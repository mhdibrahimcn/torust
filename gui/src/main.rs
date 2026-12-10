//! torust desktop app (iced). `--demo` loads fake data and never touches the
//! network or the download engine.
mod demo;
mod engine;
mod graph;
mod icons;
mod prefs;
#[cfg(test)]
mod shots;
mod state;
mod theme;
mod view;

use iced::keyboard::{self, key::Named, Key};
use iced::{event, window, Element, Event, Size, Subscription, Task};
use state::{EngineState, Message, State};
use std::time::Duration;
use torust::engine::Queue;

struct App {
    state: State,
    queue: Option<Queue>,
    /// Kept for the subscription: it carries the receiver taken at start.
    handle: Option<engine::QueueHandle>,
    search: Option<iced::task::Handle>,
}

impl App {
    fn boot(demo: bool) -> (Self, Task<Message>) {
        if demo {
            let state = demo::state();
            return (Self { state, queue: None, handle: None, search: None }, Task::none());
        }
        let prefs = prefs::load();
        let sources = torust::sources::registry()
            .into_iter()
            .map(|s| state::SourceInfo { id: s.id(), label: s.label(), groups: s.groups().to_vec() })
            .collect();
        let start = engine::start(&prefs);
        let disk = engine::run(state::Effect::CheckDisk(prefs.download_dir.clone()), None, &prefs, &EngineState::Starting);
        let state = State::new(prefs, sources, EngineState::Starting);
        (Self { state, queue: None, handle: None, search: None }, Task::batch([start, disk]))
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match &msg {
            Message::EngineReady(h) => {
                self.queue = Some(h.0.clone());
                self.handle = Some(h.clone());
            }
            Message::CloseRequested => {
                if let Some(h) = self.search.take() {
                    h.abort();
                }
                self.handle = None;
                return match self.queue.take() {
                    Some(q) => Task::future(async move {
                        // Flush queue state; never hang the close on a stuck session.
                        let _ = tokio::time::timeout(Duration::from_secs(5), q.shutdown()).await;
                    })
                    .then(|_| iced::exit()),
                    None => iced::exit(),
                };
            }
            _ => {}
        }
        let effects = self.state.update(msg);
        Task::batch(effects.into_iter().map(|e| self.run(e)))
    }

    fn run(&mut self, effect: state::Effect) -> Task<Message> {
        if let state::Effect::Search { .. } = effect {
            if let Some(h) = self.search.take() {
                h.abort();
            }
            let (task, handle) = engine::run(effect, self.queue.clone(), &self.state.prefs, &self.state.engine).abortable();
            self.search = Some(handle);
            return task;
        }
        engine::run(effect, self.queue.clone(), &self.state.prefs, &self.state.engine)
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
        if self.state.animating() {
            subs.push(window::frames().map(Message::Frame));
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
        _ => None,
    }
}

fn main() -> iced::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("torust-gui [--demo]\n\n  --demo   show fake data (no network, no downloads)");
        return Ok(());
    }
    let demo = args.iter().any(|a| a == "--demo");
    iced::application(move || App::boot(demo), App::update, App::view)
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
            ..Default::default()
        })
        .run()
}
