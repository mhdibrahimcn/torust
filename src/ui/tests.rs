//! State-machine key tests and TestBackend render tests with fake data.
use super::render;
use super::state::*;
use crate::config::Config;
use crate::sources::magnet::ParsedMagnet;
use crate::sources::{SearchEvent, SourceReport};
use crate::types::*;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::Terminal;

fn fake_parse(s: &str) -> Option<ParsedMagnet> {
    let s = s.trim();
    let hash = if let Some(rest) = s.strip_prefix("magnet:?xt=urn:btih:") {
        rest.split('&').next()?.to_lowercase()
    } else if s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        s.to_lowercase()
    } else {
        return None;
    };
    Some(ParsedMagnet { info_hash: hash.clone(), name: Some("Pasted".into()), magnet: format!("magnet:?xt=urn:btih:{hash}"), trackers: vec![] })
}

fn metas() -> Vec<SourceMeta> {
    vec![
        SourceMeta { id: "yts".into(), label: "YTS".into(), groups: vec![SourceGroup::Movies], reports_health: true },
        SourceMeta { id: "eztv".into(), label: "EZTV".into(), groups: vec![SourceGroup::TV], reports_health: true },
        SourceMeta { id: "fitgirl".into(), label: "FitGirl".into(), groups: vec![SourceGroup::Games], reports_health: false },
    ]
}

fn res(hash: &str, name: &str, src: &str, seeders: u32, size: u64) -> TorrentResult {
    TorrentResult {
        info_hash: hash.into(),
        name: name.into(),
        size_bytes: size,
        seeders,
        leechers: seeders / 2,
        source: src.into(),
        magnet: format!("magnet:?xt=urn:btih:{hash}"),
        ..Default::default()
    }
}

fn key(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}
fn ch(c: char) -> KeyEvent {
    let m = if c.is_ascii_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE };
    KeyEvent::new(KeyCode::Char(c), m)
}

fn app() -> App {
    let cfg = Config { download_dir: "/tmp/torust-test".into(), ..Default::default() };
    let mut a = App::new(cfg, metas(), fake_parse);
    a.cols = 100;
    a.rows = 30;
    a
}

/// App in the browser with a finished search holding three rows.
fn browsing_app() -> App {
    let mut a = app();
    let fx = a.submit_query("ubuntu");
    let gen = match &fx[..] {
        [Effect::Search { gen, query }] => {
            assert_eq!(query, "ubuntu");
            *gen
        }
        other => panic!("expected a search, got {other:?}"),
    };
    a.on_msg(Msg::Search {
        gen,
        event: SearchEvent::Results {
            source: "yts".into(),
            results: vec![res("aa", "Ubuntu Movie 2024 1080p", "yts", 120, 2_000_000_000), res("bb", "Ubuntu Movie 720p", "yts", 30, 900_000_000)],
        },
    });
    a.on_msg(Msg::Search {
        gen,
        event: SearchEvent::Results { source: "eztv".into(), results: vec![res("cc", "Ubuntu Show S01E01", "eztv", 0, 300_000_000)] },
    });
    for id in ["yts", "eztv"] {
        a.on_msg(Msg::Search { gen, event: SearchEvent::Done(report(id, "ok")) });
    }
    a.on_msg(Msg::Search { gen, event: SearchEvent::Done(report("fitgirl", "timeout")) });
    a.on_msg(Msg::Search { gen, event: SearchEvent::Finished });
    a
}

fn report(id: &str, code: &str) -> SourceReport {
    SourceReport {
        id: id.into(),
        label: id.into(),
        code: code.into(),
        error: (code != "ok").then(|| "timed out".to_string()),
        count: 0,
        ms: 10,
    }
}

fn screen(a: &App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| render::draw(a, f)).unwrap();
    let buf = t.backend().buffer().clone();
    let mut out = String::new();
    for y in 0..h {
        let mut line = String::new();
        for x in 0..w {
            line.push_str(buf[(x, y)].symbol());
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

fn qitem(id: &str, name: &str, status: DownloadStatus, progress: f64) -> QueueItem {
    QueueItem {
        id: id.into(),
        name: name.into(),
        source: Some("yts".into()),
        magnet: String::new(),
        dir: "/tmp/dl".into(),
        status,
        progress,
        total_bytes: 4_000_000_000,
        downloaded_bytes: 0,
        speed: 3_500_000,
        peers: 12,
        peers_found: 0,
        eta: Some(754),
        files: None,
        error: None,
        added_at: 1,
        seed_time_ms: None,
        private: None,
        tracker_error: None,
    }
}

fn hist(id: &str, name: &str) -> HistoryItem {
    HistoryItem {
        id: id.into(),
        name: name.into(),
        source: None,
        magnet: format!("magnet:?xt=urn:btih:{id}"),
        dir: "/tmp/dl".into(),
        size_bytes: 1_500_000_000,
        files: None,
        completed_at: crate::util::format::now_unix_ms() - 3_600_000,
        seed_time_ms: None,
        private: None,
    }
}

// ---- key handling --------------------------------------------------------

#[test]
fn splash_typing_and_enter_searches() {
    let mut a = app();
    for c in "ubu".chars() {
        a.on_key(ch(c));
    }
    assert_eq!(a.splash_field.value(), "ubu");
    let fx = a.on_key(key(KeyCode::Enter));
    assert_eq!(a.view, View::Browser);
    assert_eq!(a.query, "ubu");
    assert!(matches!(&fx[..], [Effect::Search { query, .. }] if query == "ubu"));
}

#[test]
fn empty_enter_browses_library_and_esc_quits_splash() {
    let mut a = app();
    let fx = a.on_key(key(KeyCode::Enter));
    assert_eq!(a.view, View::Browser);
    assert!(a.browsing());
    assert!(matches!(&fx[..], [Effect::Search { query, .. }] if query.is_empty()));
    let mut b = app();
    assert_eq!(b.on_key(key(KeyCode::Esc)), vec![Effect::Quit]);
}

#[test]
fn pasted_magnet_on_splash_downloads() {
    let mut a = app();
    a.on_paste("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x\n");
    let fx = a.on_key(key(KeyCode::Enter));
    let dl = fx.iter().find_map(|e| match e {
        Effect::Download { inputs, dir: None, .. } => Some(inputs.clone()),
        _ => None,
    });
    assert_eq!(dl.unwrap()[0].id, "0123456789abcdef0123456789abcdef01234567");
    assert_eq!(a.view, View::Browser);
}

#[test]
fn no_sources_says_so_and_magnets_still_work() {
    let cfg = Config { download_dir: "/tmp/torust-test".into(), ..Default::default() };
    let mut a = App::new(cfg, vec![], fake_parse);
    a.cols = 100;
    a.rows = 30;
    let fx = a.submit_query("ubuntu");
    let gen = match &fx[..] {
        [Effect::Search { gen, .. }] => *gen,
        other => panic!("expected a search, got {other:?}"),
    };
    assert!(matches!(a.results_status(), Status::Warn(ref t) if t == NO_SOURCES_HEAD), "not a spinner before the answer");
    a.on_msg(Msg::Search { gen, event: SearchEvent::Finished });
    assert!(matches!(a.results_status(), Status::Warn(ref t) if t == NO_SOURCES_HEAD));
    let s = screen(&a, 120, 30);
    assert!(s.contains("No search sources are set up."), "{s}");
    assert!(s.contains("torust help config"), "{s}");
    assert!(s.contains("\"builtinIndexers\": true"), "{s}");

    let mut b = App::new(Config { download_dir: "/tmp/torust-test".into(), ..Default::default() }, vec![], fake_parse);
    b.on_paste("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x\n");
    let fx = b.on_key(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Download { inputs, .. } if inputs[0].id == "0123456789abcdef0123456789abcdef01234567")), "{fx:?}");
}

#[test]
fn dropped_torrent_path_reads_file() {
    let mut a = browsing_app();
    let fx = a.on_paste("'/tmp/My Files/linux.torrent' ");
    assert!(matches!(&fx[..], [Effect::AddTorrentFile { path, .. }] if path.to_str() == Some("/tmp/My Files/linux.torrent")));
}

#[test]
fn results_navigation_mark_and_download() {
    let mut a = browsing_app();
    assert_eq!(a.list.len(), 3);
    assert_eq!(a.list[0].info_hash, "aa"); // healthiest first
    a.on_key(ch('j'));
    assert_eq!(a.clamped(), 1);
    a.on_key(ch(' '));
    a.on_key(ch('j'));
    a.on_key(ch(' '));
    assert_eq!(a.marked.len(), 2);
    let fx = a.on_key(ch('d'));
    match &fx[..] {
        [Effect::Download { inputs, dir: None, .. }] => {
            assert_eq!(inputs.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["bb", "cc"]);
        }
        other => panic!("{other:?}"),
    }
    assert!(a.marked.is_empty());
    // Follow moves to downloads only if the user stayed put.
    let at = a.place();
    a.on_msg(Msg::Follow(at));
    assert_eq!(a.section, Section::Downloads);
}

#[test]
fn shift_d_opens_folder_prompt_and_submits() {
    let mut a = browsing_app();
    a.on_key(ch(' '));
    a.on_key(ch('D'));
    assert!(matches!(a.prompt, Some(Prompt::DownloadTo { .. })));
    // The prompt owns input: q types, it doesn't quit.
    a.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    for c in "/tmp/other".chars() {
        a.on_key(ch(c));
    }
    let fx = a.on_key(key(KeyCode::Enter));
    match &fx[..] {
        [Effect::Download { inputs, dir: Some(d), clear_marks: true, .. }] => {
            assert_eq!(d.to_str(), Some("/tmp/other"));
            assert_eq!(inputs.len(), 1);
        }
        other => panic!("{other:?}"),
    }
    assert!(a.prompt.is_none());
    assert_eq!(a.marked.len(), 1, "marks stay until queued");
    a.on_msg(Msg::ClearMarks);
    assert!(a.marked.is_empty());
}

#[test]
fn sort_filter_alive_and_categories() {
    let mut a = browsing_app();
    a.on_key(ch('s')); // size asc
    assert_eq!(a.list[0].info_hash, "cc");
    a.on_key(ch('z')); // alive only drops cc (0 seeders, health reported)
    assert_eq!(a.list.len(), 2);
    a.on_key(ch('f'));
    assert!(a.typing());
    for c in "720".chars() {
        a.on_key(ch(c));
    }
    assert_eq!(a.list.len(), 1);
    a.on_key(key(KeyCode::Enter));
    assert_eq!(a.mode, ResultMode::List);
    assert_eq!(a.text_filter, "720");
    // Category tab via sidebar resets filter + marks.
    a.on_key(key(KeyCode::Tab));
    assert_eq!(a.region, Region::Sidebar);
    a.on_key(ch('j')); // Games
    a.on_key(ch('j')); // Movies
    assert_eq!(a.section, Section::Movies);
    assert!(a.text_filter.is_empty());
    assert!(a.list.iter().all(|r| r.source == "yts"));
}

#[test]
fn detail_view_and_escape_chain() {
    let mut a = browsing_app();
    a.on_key(key(KeyCode::Enter));
    assert_eq!(a.mode, ResultMode::Detail);
    let fx = a.on_key(ch('y'));
    assert!(matches!(&fx[..], [Effect::CopyMagnet { .. }]));
    a.on_key(key(KeyCode::Esc)); // closes detail, not the pane
    assert_eq!(a.mode, ResultMode::List);
    assert_eq!(a.region, Region::Content);
    a.on_key(key(KeyCode::Esc));
    assert_eq!(a.region, Region::Sidebar);
    a.on_key(key(KeyCode::Esc));
    assert_eq!(a.view, View::Splash);
}

#[test]
fn up_from_top_edits_search() {
    let mut a = browsing_app();
    a.on_key(key(KeyCode::Up));
    assert_eq!(a.mode, ResultMode::Search);
    assert_eq!(a.search_field.value(), "ubuntu");
    a.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    for c in "arch".chars() {
        a.on_key(ch(c));
    }
    let fx = a.on_key(key(KeyCode::Enter));
    assert_eq!(a.query, "arch");
    assert!(matches!(&fx[..], [Effect::Search { query, .. }] if query == "arch"));
}

#[test]
fn stale_search_events_are_ignored() {
    let mut a = browsing_app();
    let old = a.search.gen;
    a.submit_query("new");
    a.on_msg(Msg::Search { gen: old, event: SearchEvent::Results { source: "yts".into(), results: vec![res("zz", "x", "yts", 1, 1)] } });
    assert!(a.list.is_empty());
}

#[test]
fn help_overlay_and_global_keys() {
    let mut a = browsing_app();
    a.on_key(ch('?'));
    assert!(a.help);
    let fx = a.on_key(ch('q')); // any key closes help first
    assert!(fx.is_empty() && !a.help);
    a.on_key(ch('t'));
    assert!(matches!(a.prompt, Some(Prompt::Trackers(_))));
    for c in "udp://tr.example:1337/announce bogus".chars() {
        a.on_key(ch(c));
    }
    let fx = a.on_key(key(KeyCode::Enter));
    assert!(matches!(&fx[..], [Effect::SaveConfig(c)] if c.trackers == vec!["udp://tr.example:1337/announce".to_string()]));
    assert_eq!(a.notice.as_deref(), Some("Saved 1 tracker."));
    a.on_key(ch('o'));
    a.on_key(key(KeyCode::Esc));
    assert!(a.prompt.is_none());
    assert_eq!(a.on_key(ch('m')), vec![Effect::PasteClipboard]);
    assert_eq!(a.on_key(ch('q')), vec![Effect::Quit]);
}

#[test]
fn downloads_and_seeding_keys() {
    let mut a = browsing_app();
    a.on_msg(Msg::Snapshot {
        items: vec![qitem("d1", "Active One", DownloadStatus::Downloading, 0.42), qitem("d2", "Paused Two", DownloadStatus::Paused, 0.1)],
        seeds: vec![SeedItem {
            id: "h1".into(),
            name: "Done".into(),
            source: None,
            magnet: String::new(),
            dir: "/tmp/dl".into(),
            size_bytes: 1,
            status: SeedStatus::Seeding,
            upload_speed: 1000,
            uploaded: 5000,
            peers: 2,
            tracker_error: None,
        }],
        history: vec![hist("h1", "Done Thing")],
    });
    a.set_section(Section::Downloads);
    assert_eq!(a.download_focus(), Some(DownloadFocus::Downloading));
    assert_eq!(a.on_key(ch('p')), vec![Effect::Queue(QueueOp::TogglePause("d1".into()))]);
    a.on_key(ch('j'));
    assert_eq!(a.download_focus(), Some(DownloadFocus::Paused));
    a.on_key(ch('j'));
    assert_eq!(a.download_focus(), Some(DownloadFocus::Recent));
    assert_eq!(a.on_key(ch('c')), vec![Effect::Queue(QueueOp::RemoveHistory("h1".into()))]);
    assert!(matches!(&a.on_key(ch('d'))[..], [Effect::Download { .. }]));
    assert_eq!(a.on_key(ch('e')), vec![Effect::OpenFolder("/tmp/dl".into())]);
    a.set_section(Section::Seeding);
    assert_eq!(a.seed_focus(), Some(SeedFocus::Seeding));
    assert_eq!(a.on_key(ch('p')), vec![Effect::Queue(QueueOp::ToggleSeeding("h1".into()))]);
}

#[test]
fn handoff_magnet_queues_and_bad_one_notices() {
    let mut a = browsing_app();
    let fx = a.on_msg(Msg::Handoff(Handoff::Magnet("magnet:?xt=urn:btih:abcdefabcdefabcdefabcdefabcdefabcdefabcd".into())));
    assert!(matches!(&fx[..], [Effect::Download { .. }]));
    a.on_msg(Msg::Handoff(Handoff::Magnet("garbage".into())));
    assert_eq!(a.notice.as_deref(), Some("Couldn't read that magnet link."));
    a.on_msg(Msg::Pasted(String::new()));
    assert_eq!(a.notice.as_deref(), Some("Clipboard is empty."));
}

#[test]
fn mouse_wheel_moves_cursor() {
    use crossterm::event::{MouseEvent, MouseEventKind};
    let mut a = browsing_app();
    a.on_mouse(MouseEvent { kind: MouseEventKind::ScrollDown, column: 0, row: 0, modifiers: KeyModifiers::NONE });
    assert_eq!(a.clamped(), 1);
}

#[test]
fn offline_source_notice_in_status() {
    let a = browsing_app();
    assert_eq!(a.results_status(), Status::Dim("3 results  (1 source down)".into()));
    let mut b = app();
    let fx = b.submit_query("x");
    let Effect::Search { gen, .. } = fx[0].clone() else { panic!() };
    for id in ["yts", "eztv", "fitgirl"] {
        b.on_msg(Msg::Search { gen, event: SearchEvent::Done(report(id, "timeout")) });
    }
    assert_eq!(b.results_status(), Status::Warn("Couldn't reach any source. They may be down (no response).".into()));
}

// ---- rendering -------------------------------------------------------------

#[test]
fn render_splash() {
    let a = app();
    let s = screen(&a, 80, 24);
    assert!(s.contains("A curated, terminal-native torrent downloader."), "{s}");
    assert!(s.contains("games  ·  movies  ·  tv"), "{s}");
    assert!(s.contains("╭─ Search"), "{s}");
    assert!(s.contains("↵ search  ·  ⇥ browse  ·  ^c quit"), "{s}");
}

#[test]
fn render_results_list() {
    let mut a = browsing_app();
    a.on_key(ch(' '));
    let s = screen(&a, 100, 30);
    assert!(s.contains("╭─ Search"), "{s}");
    assert!(s.contains("❯ ubuntu"), "{s}");
    assert!(s.contains("╭─ Results (3)"), "{s}");
    assert!(s.contains("3 results  (1 source down)"), "{s}");
    assert!(s.contains("Name"), "{s}");
    assert!(s.contains("Seed:Lch"), "{s}");
    assert!(s.contains("❯ ✓  1 Ubuntu Movie 2024 1080p"), "{s}");
    assert!(s.contains("1.86 GB"), "{s}");
    assert!(s.contains("120:60"), "{s}");
    assert!(s.contains("EZTV"), "{s}");
    // sidebar + footer
    assert!(s.contains("▌ All"), "{s}");
    assert!(s.contains("Downloads"), "{s}");
    assert!(s.contains("d Download"), "{s}");
    // rounded by default, square when configured
    a.config.corners = crate::config::Corners::Square;
    let sq = screen(&a, 100, 30);
    assert!(sq.contains("┌─ Results (3)"), "{sq}");
}

#[test]
fn render_detail_and_filter() {
    let mut a = browsing_app();
    a.on_key(key(KeyCode::Enter));
    let s = screen(&a, 100, 30);
    assert!(s.contains("╭─ Details"), "{s}");
    assert!(s.contains("Health   120 seeders · 60 leechers"), "{s}");
    assert!(s.contains("Magnet   magnet:?xt=urn:btih:aa"), "{s}");
    a.on_key(key(KeyCode::Esc));
    a.on_key(ch('f'));
    a.on_key(ch('7'));
    let s = screen(&a, 100, 30);
    assert!(s.contains("Filter ❯ 7"), "{s}");
}

#[test]
fn render_downloads_pane() {
    let mut a = browsing_app();
    a.on_msg(Msg::Snapshot {
        items: vec![qitem("d1", "Big Linux ISO", DownloadStatus::Downloading, 0.42), qitem("d2", "Paused Thing", DownloadStatus::Paused, 0.1)],
        seeds: vec![],
        history: vec![hist("h1", "Finished Show"), hist("h2", "Older Movie")],
    });
    a.set_section(Section::Downloads);
    let s = screen(&a, 100, 30);
    assert!(s.contains("╭─ Downloads (2)"), "{s}");
    assert!(s.contains("❯ ↓ Big Linux ISO"), "{s}");
    assert!(s.contains("42%  3.3 MB/s  •12  12m 34s"), "{s}");
    assert!(s.contains("paused  10%"), "{s}");
    assert!(s.contains("Recently downloaded  (2)"), "{s}");
    assert!(s.contains("✓ Finished Show"), "{s}");
    assert!(s.contains("1hr ago"), "{s}");
    assert!(s.contains("mag"), "{s}");
    assert!(s.contains("█") && s.contains("░"), "{s}");
    assert!(s.contains("Downloads (1)"), "sidebar badge counts downloading items: {s}");
    assert!(s.contains("p Pause"), "{s}");
}

#[test]
fn render_empty_downloads_and_seeding() {
    let mut a = browsing_app();
    a.set_section(Section::Downloads);
    let s = screen(&a, 100, 30);
    assert!(s.contains("No downloads yet. Find something and press d to grab it."), "{s}");
    a.on_msg(Msg::Snapshot { items: vec![], seeds: vec![], history: vec![hist("h1", "Seed Me")] });
    a.set_section(Section::Seeding);
    let s = screen(&a, 100, 30);
    assert!(s.contains("╭─ Seeding"), "{s}");
    assert!(s.contains("Seed Me"), "{s}");
    assert!(s.contains("ready"), "{s}");
}

#[test]
fn render_help_overlay() {
    let mut a = browsing_app();
    a.on_key(ch('?'));
    let s = screen(&a, 120, 40);
    assert!(s.contains("Keyboard"), "{s}");
    for t in ["Navigate", "Search", "Downloads", "Seeding", "Mark for batch", "Hide dead torrents", "Press ? or esc to close"] {
        assert!(s.contains(t), "missing {t}: {s}");
    }
    assert!(!s.contains("╭─ Results"), "body hidden under help: {s}");
    // Narrow terminal falls back to fewer columns, condensed footer.
    let narrow = screen(&a, 50, 20);
    assert!(narrow.contains("Keyboard"), "{narrow}");
}

#[test]
fn render_prompts() {
    let mut a = browsing_app();
    a.on_key(ch('D'));
    let s = screen(&a, 100, 30);
    assert!(s.contains("╭─ Download to"), "{s}");
    assert!(s.contains("Ubuntu Movie 2024 1080p  ·  1.86 GB"), "{s}");
    assert!(s.contains("❯ /tmp/torust-test"), "{s}");
    assert!(s.contains("↵ download  ·  esc cancel"), "{s}");
    a.on_key(key(KeyCode::Esc));
    a.on_key(ch('t'));
    let s = screen(&a, 100, 30);
    assert!(s.contains("╭─ Extra trackers"), "{s}");
    assert!(s.contains("none saved · comma or space separated"), "{s}");
}

#[test]
fn render_notice_and_tiny_terminal() {
    let mut a = browsing_app();
    a.set_notice("Added: Ubuntu");
    let s = screen(&a, 100, 30);
    assert!(s.lines().next().unwrap().ends_with("Added: Ubuntu"), "{s}");
    // Small sizes never panic.
    for (w, h) in [(20, 8), (40, 12), (30, 17), (12, 5)] {
        let _ = screen(&a, w, h);
        a.set_section(Section::Downloads);
        let _ = screen(&a, w, h);
        a.set_section(Section::All);
    }
}

/// Dev aid: `TORUST_SCREENS=/path/out.html cargo test export_screens -- --ignored`
/// writes the splash, results and downloads screens as colored HTML.
#[test]
#[ignore]
fn export_screens() {
    use ratatui::style::{Color, Modifier};
    fn html(a: &App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| render::draw(a, f)).unwrap();
        let buf = t.backend().buffer().clone();
        let css = |c: Color, d: &str| match c {
            Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            Color::Reset => d.to_string(),
            other => format!("{other}").to_lowercase(),
        };
        let mut out = String::new();
        for y in 0..h {
            for x in 0..w {
                let c = &buf[(x, y)];
                let mut st = format!("color:{}", css(c.fg, "#f2e8e1"));
                if c.bg != Color::Reset {
                    st += &format!(";background:{}", css(c.bg, "transparent"));
                }
                if c.modifier.contains(Modifier::BOLD) { st += ";font-weight:700"; }
                if c.modifier.contains(Modifier::DIM) { st += ";opacity:.55"; }
                let sym = c.symbol().replace('&', "&amp;").replace('<', "&lt;");
                out += &format!("<span style=\"{st}\">{sym}</span>");
            }
            out.push('\n');
        }
        out
    }
    let path = std::env::var("TORUST_SCREENS").expect("set TORUST_SCREENS");
    let splash = app();
    let results = browsing_app();
    let mut dl = browsing_app();
    dl.on_msg(Msg::Snapshot {
        items: vec![qitem("d1", "Big Linux ISO", DownloadStatus::Downloading, 0.42), qitem("d2", "Paused Thing", DownloadStatus::Paused, 0.1)],
        seeds: vec![],
        history: vec![hist("h1", "Finished Show"), hist("h2", "Older Movie")],
    });
    dl.set_section(Section::Downloads);
    let mut page = String::new();
    for (n, a) in [("splash", &splash), ("results", &results), ("downloads", &dl)] {
        page += &format!("<pre class=\"term\" data-screen=\"{n}\">{}</pre>\n", html(a, 100, 30));
    }
    std::fs::write(path, page).unwrap();
}

/// Dev aid: `TORUST_SHOTS=/path/out.html cargo test export_marketing -- --ignored`
/// writes a search and a downloads screen with open-content demo data.
#[test]
#[ignore]
fn export_marketing() {
    use ratatui::style::{Color, Modifier};
    fn html(a: &App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| render::draw(a, f)).unwrap();
        let buf = t.backend().buffer().clone();
        let css = |c: Color, d: &str| match c {
            Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            Color::Reset => d.to_string(),
            other => format!("{other}").to_lowercase(),
        };
        let mut out = String::new();
        for y in 0..h {
            for x in 0..w {
                let c = &buf[(x, y)];
                let mut st = format!("color:{}", css(c.fg, "#f2e8e1"));
                if c.bg != Color::Reset {
                    st += &format!(";background:{}", css(c.bg, "transparent"));
                }
                if c.modifier.contains(Modifier::BOLD) { st += ";font-weight:700"; }
                if c.modifier.contains(Modifier::DIM) { st += ";opacity:.55"; }
                let sym = c.symbol().replace('&', "&amp;").replace('<', "&lt;");
                out += &format!("<span style=\"{st}\">{sym}</span>");
            }
            out.push('\n');
        }
        out
    }
    let (w, h) = (100u16, 26u16);
    let mut s = app();
    s.cols = w;
    s.rows = h;
    let fx = s.submit_query("blender open movie");
    let gen = match &fx[..] {
        [Effect::Search { gen, .. }] => *gen,
        other => panic!("expected a search, got {other:?}"),
    };
    let rows = vec![
        res("a1", "Tears of Steel 2012 4K", "yts", 842, 6_480_000_000),
        res("a2", "Sintel 2010 1080p", "yts", 611, 1_210_000_000),
        res("a3", "Big Buck Bunny 2008 4K 60fps", "yts", 1_532, 2_140_000_000),
        res("a4", "Cosmos Laundromat 2015 1080p", "yts", 257, 1_640_000_000),
        res("a5", "Spring 2019 1080p", "yts", 188, 820_000_000),
        res("a6", "Agent 327 Operation Barbershop 2017", "yts", 143, 560_000_000),
        res("a7", "Charge 2022 4K", "yts", 96, 3_020_000_000),
    ];
    s.on_msg(Msg::Search { gen, event: SearchEvent::Results { source: "yts".into(), results: rows } });
    for id in ["yts", "eztv", "fitgirl"] {
        s.on_msg(Msg::Search { gen, event: SearchEvent::Done(report(id, "ok")) });
    }
    s.on_msg(Msg::Search { gen, event: SearchEvent::Finished });

    let mut d = app();
    d.cols = w;
    d.rows = h;
    let _ = d.submit_query("");
    let mut a = qitem("d1", "ubuntu-24.04.1-desktop-amd64.iso", DownloadStatus::Downloading, 0.64);
    a.total_bytes = 2_100_000_000;
    a.downloaded_bytes = 1_344_000_000;
    a.speed = 104_000_000;
    a.peers = 48;
    a.eta = Some(7);
    a.source = None;
    let mut b = qitem("d2", "Big Buck Bunny 2008 4K 60fps", DownloadStatus::Downloading, 0.31);
    b.total_bytes = 2_140_000_000;
    b.downloaded_bytes = 663_000_000;
    b.speed = 61_000_000;
    b.peers = 33;
    b.eta = Some(24);
    let mut c = qitem("d3", "debian-12.8.0-amd64-DVD-1.iso", DownloadStatus::Queued, 0.0);
    c.speed = 0;
    c.peers = 0;
    c.eta = None;
    c.source = None;
    d.on_msg(Msg::Snapshot { items: vec![a, b, c], seeds: vec![], history: vec![hist("h1", "Sintel 2010 1080p")] });
    d.set_section(Section::Downloads);

    let path = std::env::var("TORUST_SHOTS").expect("set TORUST_SHOTS");
    let mut page = String::new();
    for (n, a) in [("search", &s), ("downloads", &d)] {
        page += &format!("<pre class=\"term\" data-screen=\"{n}\">{}</pre>\n", html(a, w, h));
    }
    std::fs::write(path, page).unwrap();
}

#[test]
fn idle_screen_does_not_animate() {
    let mut a = browsing_app();
    assert!(!a.animating(), "finished search, no downloads");
    a.on_msg(Msg::Snapshot { items: vec![qitem("p", "Paused", DownloadStatus::Paused, 0.3)], seeds: vec![], history: vec![] });
    assert!(!a.animating(), "a paused bar has no sheen");
    a.on_msg(Msg::Snapshot { items: vec![qitem("d", "Active", DownloadStatus::Downloading, 0.3)], seeds: vec![], history: vec![] });
    assert!(a.animating(), "a downloading bar shimmers");
    let mut s = app();
    for c in "ubu".chars() {
        s.on_key(ch(c));
    }
    s.on_key(key(KeyCode::Enter));
    assert!(s.animating(), "search spinner");
    assert!(!s.on_tick(), "no notice to expire");
}
