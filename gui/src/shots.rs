//! Headless screenshots (tiny-skia) of the main views with demo data.
//! Run with `TORUST_GUI_SHOTS=1 cargo test -p torust-gui shots`; PNGs go to
//! `report/gui-shots/` next to the repo (TORUST_GUI_SHOTS_DIR overrides).
use crate::state::{InspTab, Message, View};
use std::time::Duration;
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
    render_with(name, state, dir, size, None)
}

fn render_with(name: &str, state: &crate::state::State, dir: &std::path::Path, size: (f32, f32), cursor: Option<(f32, f32)>) -> PathBuf {
    let settings = iced::Settings {
        fonts: vec![theme::FONT_REGULAR.into(), theme::FONT_MEDIUM.into(), theme::FONT_SEMIBOLD.into()],
        default_font: theme::INTER,
        ..Default::default()
    };
    let mut sim = iced_test::Simulator::with_size(settings, size, view::view(state));
    if let Some(p) = cursor {
        sim.point_at(p);
    }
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
    // every row (active, queued, paused, failed, done) and the finished list
    render_at("tall-downloads", &s, &dir, (1200.0, 1300.0));

    s.view = View::Search;
    render("search", &s, &dir);
    // the pointer over an unmarked row shows its copy / download buttons
    render_with("search-hover", &s, &dir, (1200.0, 760.0), Some((640.0, 352.0)));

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
    render_at("tall-settings", &s, &dir, (1200.0, 2700.0));
    render_at("tall-narrow-settings", &s, &dir, (960.0, 2700.0));
    // the System section: open at login ticked (its sub-option shows), the
    // tray found; then a desktop with no tray and no window hiding (Wayland)
    s.tray_host = Some(true);
    let mut d = s.form.desktop;
    d.open_at_login = true;
    s.update(Message::FormDesktop(d));
    render_at("system-on", &s, &dir, (1200.0, 1100.0));
    render_at("narrow-system-on", &s, &dir, (960.0, 1100.0));
    s.tray_host = Some(false);
    s.can_hide = false;
    render_at("system-no-tray", &s, &dir, (1200.0, 1100.0));
    s.tray_host = None;
    s.can_hide = true;
    s.form = crate::prefs::Form::from_prefs(&s.prefs);
    // the alternative-limits schedule open
    s.update(Message::Nav(View::Settings));
    s.update(Message::FormSchedOn(true));
    s.update(Message::FormSchedDay(1 << 5));
    s.update(Message::FormSchedDay(1 << 6));
    s.update(Message::FormSchedFrom("22:00".into()));
    s.update(Message::FormSchedTo("07:00".into()));
    s.update(Message::FormAltDown("500KB".into()));
    render_at("tall-settings-schedule", &s, &dir, (1200.0, 2800.0));
    s.form = crate::prefs::Form::from_prefs(&s.prefs);
    // the status bar with the alternative limits on
    s.view = View::Downloads;
    s.bw.alt_active = true;
    render("alt-speed-on", &s, &dir);
    s.bw.alt_active = false;
    // "All downloads finished" before a shutdown
    s.finish = Some(crate::state::Finish {
        action: crate::prefs::FinishAction::Shutdown,
        deadline: std::time::Instant::now() + Duration::from_secs(24),
        left: 24,
    });
    render("finish-countdown", &s, &dir);
    s.finish = None;
    // a new link for an expired direct download
    s.refresh = Some(crate::state::RefreshLink {
        id: "7be2d55f9a10".into(),
        name: "torust-0.2.0-universal.dmg".into(),
        url: "https://cdn.example.org/releases/torust-0.2.0-universal.dmg?X-Amz-Signature=…".into(),
        error: None,
    });
    render("refresh-link", &s, &dir);
    s.refresh = None;
    // one torrent's own caps
    if let Some(it) = s.items.first().cloned() {
        s.selected = Some(it.id.clone());
        s.torrent_limits.insert(it.id.clone(), torust::engine::bandwidth::SpeedLimits { down: Some(2 << 20), up: Some(256 << 10) });
        render("torrent-limit", &s, &dir);
        s.update(Message::AskTorrentLimits(it.id.clone()));
        render("torrent-limit-dialog", &s, &dir);
        s.limit_edit = None;
        s.torrent_limits.clear();
        s.selected = None;
    }
    // a direct download whose signed link expired (HTTP 403)
    let keep = s.http.clone();
    let mut dead = s.http[0].clone();
    dead.id = "e0e0e0e0e0e0".into();
    dead.status = torust::http::HttpStatus::Failed;
    dead.speed = 0;
    dead.connections = 0;
    dead.error = Some("server answered HTTP 403 (Forbidden)".into());
    dead.added_at += 600;
    s.http.push(dead);
    s.selected = Some("e0e0e0e0e0e0".into());
    render("expired-link", &s, &dir);
    s.http = keep;
    s.selected = None;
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
    s.incoming.clear();
    picker_shots(&dir);
}

/// The "Choose files" picker: loading, slow, file list, low space, failed,
/// the smallest window, and Settings after a folder was picked.
fn picker_shots(dir: &std::path::Path) {
    let narrow = (960.0, 620.0);
    let mut s = demo::state();
    s.selected = None;
    s.engine = crate::state::EngineState::Ready; // keep the picker loading
    s.update(Message::Pasted(Some(
        "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Pioneer%20One%20(2010)%20Season%201%201080p%20WEB-DL".into(),
    )));
    let gen = s.picker_gen;
    let d = s.picker.as_ref().unwrap().dir.clone();
    s.update(Message::PickerDirChecked(gen, d.clone(), Ok(d), Some(demo::DISK)));
    let since = s.picker.as_ref().unwrap().since;
    s.update(Message::Frame(since + Duration::from_millis(700)));
    render("picker-loading", &s, dir);
    s.update(Message::PickerSlow(gen));
    render("picker-slow", &s, dir);

    s.update(Message::PickerResolved(gen, Ok(Box::new(demo::preview()))));
    // skip the sample and one featurette
    let files = demo::preview().files;
    for (i, f) in files.iter().enumerate() {
        if f.path.starts_with("Sample/") || f.path.contains("Cast.Interviews") || f.path.contains("Commentary") {
            s.update(Message::PickerToggle(i));
        }
    }
    s.update(Message::PickerCollapse("Subs/Commentary".into()));
    render("picker-files", &s, dir);
    render_at("narrow-picker-files", &s, dir, narrow);

    // another folder, on a nearly full drive
    s.update(Message::PickerDirPicked(gen, Some("/Volumes/Media/TV".into())));
    render("picker-checking", &s, dir);
    s.update(Message::PickerDirChecked(gen, "/Volumes/Media/TV".into(), Ok("/Volumes/Media/TV".into()), Some((3 * 1024 * 1024 * 1024, 500 * 1024 * 1024 * 1024))));
    render("picker-lowspace", &s, dir);
    render_at("narrow-picker-lowspace", &s, dir, narrow);

    s.update(Message::PickerCancel);
    s.update(Message::Pasted(Some("magnet:?xt=urn:btih:89abcdef0123456789abcdef0123456789abcdef&dn=rare.collection.1987".into())));
    let gen = s.picker_gen;
    let d = s.picker.as_ref().unwrap().dir.clone();
    s.update(Message::PickerDirChecked(gen, d.clone(), Ok(d), Some(demo::DISK)));
    s.update(Message::PickerResolved(gen, Err(crate::engine::preview_error(torust::engine::PreviewError::Timeout))));
    render("picker-failed", &s, dir);
    s.update(Message::PickerCancel);

    // Settings: a folder picked with Browse… was applied; another change is unsaved
    s.view = View::Settings;
    s.update(Message::Nav(View::Settings));
    s.update(Message::DirApplied(Ok("/Volumes/Media/torust".into())));
    s.toasts.clear();
    s.update(Message::FormSeedTime("2h".into()));
    render_at("tall-settings-dir", &s, dir, (1200.0, 1500.0));
    render_at("narrow-settings-dir", &s, dir, narrow);
}
