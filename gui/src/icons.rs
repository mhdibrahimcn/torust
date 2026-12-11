//! Stroke icons (24px grid, from the Studio mockup) rendered as tinted SVG.
use iced::widget::svg::{self, Svg};
use iced::Color;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Search,
    Down,
    Up,
    History,
    Gear,
    Plus,
    Magnet,
    Pause,
    Play,
    Folder,
    X,
    Alert,
    Check,
    Disc,
    Film,
    Shield,
    Peers,
    Hdd,
    Refresh,
    Caret,
    /// Points right (a folded tree folder).
    CaretRight,
    File,
    Copy,
    Trash,
    Archive,
    Game,
    Link,
    Globe,
    Plug,
    Bolt,
}

fn body(i: Icon) -> &'static str {
    match i {
        Icon::Search => r#"<circle cx="11" cy="11" r="6.5"/><path d="m16 16 4.5 4.5"/>"#,
        Icon::Down => r#"<path d="M12 4v12"/><path d="m6.5 10.5 5.5 5.5 5.5-5.5"/><path d="M5 20h14"/>"#,
        Icon::Up => r#"<path d="M12 20V8"/><path d="m6.5 13.5 5.5-5.5 5.5 5.5"/><path d="M5 4h14"/>"#,
        Icon::History => r#"<path d="M3.5 12a8.5 8.5 0 1 0 2.5-6"/><path d="M3.5 4v4h4"/><path d="M12 8v4.5l3 2"/>"#,
        Icon::Gear => r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>"#,
        Icon::Plus => r#"<path d="M12 5v14M5 12h14"/>"#,
        Icon::Magnet => r#"<path d="M6 3h4v8a2 2 0 0 0 4 0V3h4v8a6 6 0 0 1-12 0z"/><path d="M6 7h4M14 7h4"/>"#,
        Icon::Pause => r#"<path d="M9 6v12M15 6v12"/>"#,
        Icon::Play => r#"<path d="M8 5.5v13l10.5-6.5z"/>"#,
        Icon::Folder => r#"<path d="M3.5 7.5a2 2 0 0 1 2-2h4l2 2.5h7a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2z"/>"#,
        Icon::X => r#"<path d="m6 6 12 12M18 6 6 18"/>"#,
        Icon::Alert => r#"<path d="M12 4 2.8 19.5h18.4z"/><path d="M12 10v4.5M12 17.2v.1"/>"#,
        Icon::Check => r#"<path d="m5 12.5 4.5 4.5L19 7.5"/>"#,
        Icon::Disc => r#"<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="2.2"/><path d="M12 6.5a5.5 5.5 0 0 1 5.5 5.5"/>"#,
        Icon::Film => r#"<rect x="3.5" y="5" width="17" height="14" rx="2"/><path d="M7.5 5v14M16.5 5v14M3.5 9.5h4M3.5 14.5h4M16.5 9.5h4M16.5 14.5h4"/>"#,
        Icon::Shield => r#"<path d="M12 3.5 5 6v5.5c0 4.3 3 7.6 7 9 4-1.4 7-4.7 7-9V6z"/><path d="m9 12 2.2 2.2L15.5 10"/>"#,
        Icon::Peers => r#"<circle cx="9" cy="8.5" r="3.2"/><path d="M3.5 19c.6-3 2.8-4.8 5.5-4.8s4.9 1.8 5.5 4.8"/><path d="M15.5 5.6a3.2 3.2 0 0 1 0 5.8M17.5 14.5c1.6.6 2.7 2.2 3 4.5"/>"#,
        Icon::Hdd => r#"<rect x="3.5" y="13" width="17" height="6.5" rx="2"/><path d="M5 13 7.5 5h9L19 13"/><path d="M16.5 16.2h.1"/>"#,
        Icon::Refresh => r#"<path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3"/><path d="M19.5 4.5v4h-4"/>"#,
        Icon::Caret => r#"<path d="m7 10 5 5 5-5"/>"#,
        Icon::CaretRight => r#"<path d="m10 7 5 5-5 5"/>"#,
        Icon::File => r#"<path d="M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-10z"/><path d="M14 3.5v5h5"/>"#,
        Icon::Copy => r#"<rect x="8.5" y="8.5" width="11" height="11" rx="2"/><path d="M15.5 8.5v-2a2 2 0 0 0-2-2h-7a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h2"/>"#,
        Icon::Trash => r#"<path d="M4.5 7h15"/><path d="M9.5 7V4.5h5V7"/><path d="M6.5 7l1 12.5h9l1-12.5"/><path d="M10.5 11v5M13.5 11v5"/>"#,
        Icon::Archive => r#"<rect x="3.5" y="4.5" width="17" height="4.5" rx="1.5"/><path d="M5 9v9.5a1.5 1.5 0 0 0 1.5 1.5h11a1.5 1.5 0 0 0 1.5-1.5V9"/><path d="M10 13h4"/>"#,
        Icon::Game => r#"<rect x="2.5" y="7" width="19" height="11" rx="5.5"/><path d="M7.5 10.5v4M5.5 12.5h4"/><path d="M15.5 11.5h.1M17.5 13.5h.1"/>"#,
        Icon::Link => r#"<path d="M10 14a4.2 4.2 0 0 0 6 0l3-3a4.2 4.2 0 0 0-6-6l-1 1"/><path d="M14 10a4.2 4.2 0 0 0-6 0l-3 3a4.2 4.2 0 0 0 6 6l1-1"/>"#,
        Icon::Globe => r#"<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17"/><path d="M12 3.5c2.4 2.4 3.5 5.2 3.5 8.5s-1.1 6.1-3.5 8.5c-2.4-2.4-3.5-5.2-3.5-8.5s1.1-6.1 3.5-8.5z"/>"#,
        Icon::Plug => r#"<path d="M9 3.5v4M15 3.5v4"/><path d="M6.5 7.5h11v3a5.5 5.5 0 0 1-11 0z"/><path d="M12 16v4.5"/>"#,
        Icon::Bolt => r#"<path d="M13 3 5.5 13.5h6L10.5 21 18.5 10h-6z"/>"#,
    }
}

fn handles() -> &'static HashMap<(Icon, u8), svg::Handle> {
    static H: OnceLock<HashMap<(Icon, u8), svg::Handle>> = OnceLock::new();
    H.get_or_init(|| {
        use Icon::*;
        let all = [
            Search, Down, Up, History, Gear, Plus, Magnet, Pause, Play, Folder, X, Alert, Check, Disc, Film, Shield,
            Peers, Hdd, Refresh, Caret, CaretRight, File, Copy, Trash, Archive, Game, Link, Globe, Plug, Bolt,
        ];
        let mut m = HashMap::new();
        for i in all {
            for w in [16u8, 22, 28] {
                let doc = format!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="#000" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
                    w as f32 / 10.0,
                    body(i)
                );
                m.insert((i, w), svg::Handle::from_memory(doc.into_bytes()));
            }
        }
        m
    })
}

/// A tinted icon of `size` logical px.
pub fn icon<'a>(i: Icon, size: f32, color: Color) -> Svg<'a> {
    icon_w(i, size, color, 1.6)
}

/// Same with an explicit stroke width (1.6, 2.2 or 2.8).
pub fn icon_w<'a>(i: Icon, size: f32, color: Color, stroke: f32) -> Svg<'a> {
    let key = if stroke >= 2.5 { 28 } else if stroke >= 2.0 { 22 } else { 16 };
    let h = handles().get(&(i, key)).cloned().expect("icon");
    iced::widget::svg(h).width(size).height(size).style(crate::theme::tint(color))
}

/// The app mark (logo D, the simplified swarm gear on its orange tile) as a `size` px square.
/// The sidebar sets the word "torust" next to it as a text widget.
pub fn logo<'a>(size: f32) -> Svg<'a> {
    static H: OnceLock<svg::Handle> = OnceLock::new();
    let h = H.get_or_init(|| svg::Handle::from_memory(include_bytes!("../assets/logo.svg").to_vec())).clone();
    iced::widget::svg(h).width(size).height(size)
}
