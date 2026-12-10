//! Headless screenshots (tiny-skia) of the main views with demo data.
//! Run with `TORUST_GUI_SHOTS=1 cargo test -p torust-gui shots`; PNGs go to
//! `report/gui-shots/` next to the repo (TORUST_GUI_SHOTS_DIR overrides).
use crate::state::{InspTab, View};
use crate::{demo, theme, view};
use std::path::PathBuf;

fn out_dir() -> PathBuf {
    match std::env::var_os("TORUST_GUI_SHOTS_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../report/gui-shots"),
    }
}

fn render(name: &str, state: &crate::state::State, dir: &std::path::Path) -> PathBuf {
    let settings = iced::Settings {
        fonts: vec![theme::FONT_REGULAR.into(), theme::FONT_MEDIUM.into(), theme::FONT_SEMIBOLD.into()],
        default_font: theme::INTER,
        ..Default::default()
    };
    let mut sim = iced_test::Simulator::with_size(settings, (1200.0, 760.0), view::view(state));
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
    render("downloads-no-selection", &s, &dir);
}
