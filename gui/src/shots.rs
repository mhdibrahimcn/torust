//! Headless screenshots (tiny-skia) of the main views with demo data.
//! Run with `TORUST_GUI_SHOTS=1 cargo test -p torust-gui shots`; PNGs go to
//! `report/gui-shots/` next to the repo (TORUST_GUI_SHOTS_DIR overrides).
use crate::state::{InspTab, Message, View};
use crate::{demo, theme, view};
use std::path::PathBuf;

fn out_dir() -> PathBuf {
    match std::env::var_os("TORUST_GUI_SHOTS_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../report/gui-shots"),
    }
}

fn render(name: &str, state: &crate::state::State, dir: &std::path::Path) -> PathBuf {
    render_at(name, state, dir, (1200.0, 760.0))
}

fn render_at(name: &str, state: &crate::state::State, dir: &std::path::Path, size: (f32, f32)) -> PathBuf {
    let settings = iced::Settings {
        fonts: vec![theme::FONT_REGULAR.into(), theme::FONT_MEDIUM.into(), theme::FONT_SEMIBOLD.into()],
        default_font: theme::INTER,
        ..Default::default()
    };
    let mut sim = iced_test::Simulator::with_size(settings, size, view::view(state));
    let snap = sim.snapshot(&theme::theme()).expect("snapshot");
    // matches_image writes `<stem>-<renderer>.png` when absent; clear old ones.
    let stem = dir.join(name);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let f = entry.file_name().to_string_lossy().into_owned();
        if f.starts_with(&format!("{name}-")) && f.ends_with(".png") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    assert!(snap.matches_image(&stem).expect("write png"));
    let written = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().starts_with(&format!("{name}-"))))
        .expect("png written");
    let fin = dir.join(format!("{name}.png"));
    std::fs::rename(&written, &fin).unwrap();
    fin
}

#[test]
fn screenshots() {
    if std::env::var("TORUST_GUI_SHOTS").ok().as_deref() != Some("1") {
        eprintln!("skipped: set TORUST_GUI_SHOTS=1 to render screenshots");
        return;
    }
    if std::env::var_os("ICED_TEST_BACKEND").is_none() {
        // SAFETY: set before any renderer is created; tests in this module run serially.
        std::env::set_var("ICED_TEST_BACKEND", "tiny-skia");
    }
    let dir = out_dir();
    std::fs::create_dir_all(&dir).unwrap();

    let mut s = demo::state();
    s.view = View::Downloads;
    s.tab = InspTab::Speed;
    let p = render("downloads", &s, &dir);
    assert!(std::fs::metadata(&p).unwrap().len() > 10_000);

    s.view = View::Search;
    render("search", &s, &dir);

    s.view = View::Seeding;
    render("seeding", &s, &dir);

    s.view = View::Settings;
    render("settings", &s, &dir);

    s.view = View::Downloads;
    s.selected = None;
    s.add_open = false;
    render("no-selection", &s, &dir);

    s.view = View::History;
    render("history", &s, &dir);

    // a direct download selected
    s.view = View::Downloads;
    s.selected = Some("7be2d55f9a10".into());
    render("http-selected", &s, &dir);

    s.view = View::Integration;
    render("integration", &s, &dir);
    // the whole scrolling pages, to check their lower sections
    render_at("tall-integration", &s, &dir, (1200.0, 1500.0));
    s.view = View::Settings;
    render_at("tall-settings", &s, &dir, (1200.0, 1500.0));
    render_at("tall-narrow-settings", &s, &dir, (960.0, 1500.0));
    s.view = View::Integration;
    render_at("tall-narrow-integration", &s, &dir, (960.0, 1500.0));

    // a link opened from a web page, two more waiting
    s.view = View::Downloads;
    s.selected = None;
    s.update(Message::LinksOpened(vec![
        "torust://add?url=https%3A%2F%2Fcdn.example.org%2Freleases%2Ftorust-0.2.0-universal.dmg".into(),
        "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Sintel%20(2010)%201080p".into(),
        "https://example.org/files/report.pdf".into(),
    ]));
    render("add-link-sheet", &s, &dir);
    s.incoming.clear();

    s.add_open = true;
    render("add-dialog", &s, &dir);
    s.add_open = false;

    // the smallest window the app allows
    let narrow = (960.0, 620.0);
    for (name, v, sel) in [
        ("narrow-downloads", View::Downloads, Some("7be2d55f9a10")),
        ("narrow-torrent", View::Downloads, s.items.first().map(|i| i.id.as_str()).map(|_| "")),
        ("narrow-search", View::Search, None),
        ("narrow-seeding", View::Seeding, None),
        ("narrow-history", View::History, None),
        ("narrow-settings", View::Settings, None),
        ("narrow-integration", View::Integration, None),
    ] {
        s.view = v;
        s.selected = match sel {
            Some("") => s.items.first().map(|i| i.id.clone()),
            Some(id) => Some(id.to_string()),
            None => None,
        };
        render_at(name, &s, &dir, narrow);
    }
    s.selected = None;
    s.view = View::Downloads;
    s.update(Message::LinksOpened(vec!["https://dl.example.com/very/long/path/Some-Really-Long-Installer-Name-For-Testing-Ellipsis-2026.12.01-x86_64.AppImage".into()]));
    render_at("narrow-add-link-sheet", &s, &dir, narrow);
}
