//! Fake data for `--demo` and the screenshot test. No network, no engine.
use crate::prefs::Prefs;
use crate::state::*;
use std::collections::VecDeque;
use std::time::Instant;
use torust::http::browser::{Browser, HostState};
use torust::types::*;
use torust::util::format::{now_unix_ms, now_unix_secs};

const MB: u64 = 1024 * 1024;
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

fn gb(x: f64) -> u64 {
    (x * GB) as u64
}

fn hash(seed: u32) -> String {
    let mut out = String::new();
    let mut v = seed.wrapping_mul(2654435761);
    for _ in 0..40 {
        v ^= v << 13;
        v ^= v >> 17;
        v ^= v << 5;
        out.push(char::from_digit(v % 16, 16).unwrap());
    }
    out
}

fn magnet(h: &str, name: &str) -> String {
    torust::sources::magnet::build_magnet(h, Some(name), &[])
}

/// Custom feeds (config.json "indexers") the demo pretends are set up.
pub fn sources() -> Vec<SourceInfo> {
    let feed = |id: &str, label: &str, groups: &[SourceGroup]| SourceInfo { id: id.into(), label: label.into(), groups: groups.to_vec() };
    vec![
        feed("custom:games", "Games feed", &[SourceGroup::Games]),
        feed("custom:films", "Film feed", &[SourceGroup::Movies]),
        feed("custom:archive", "Archive feed", &[SourceGroup::Movies]),
        feed("custom:shows", "Shows feed", &[SourceGroup::TV]),
        feed("custom:anime", "Anime feed", &[SourceGroup::Anime]),
        feed("custom:mirror", "Mirror feed", &[SourceGroup::Movies, SourceGroup::TV]),
    ]
}

#[allow(clippy::too_many_arguments)]
fn item(n: u32, name: &str, src: &str, st: DownloadStatus, p: f64, total: u64, speed: u64, peers: u32, mins_ago: i64) -> QueueItem {
    let id = hash(n);
    let downloaded = (total as f64 * p) as u64;
    let eta = (st == DownloadStatus::Downloading && speed > 0).then(|| (total - downloaded) / speed);
    QueueItem {
        magnet: magnet(&id, name),
        id,
        name: name.into(),
        source: Some(src.into()),
        dir: torust::config::default_download_dir().to_string_lossy().into_owned(),
        status: st,
        progress: p,
        total_bytes: total,
        downloaded_bytes: downloaded,
        speed,
        peers,
        peers_found: peers,
        eta,
        files: Some(if name.contains("Bunny") { 3 } else { 1 }),
        error: None,
        added_at: now_unix_ms() - mins_ago * 60_000,
        seed_time_ms: None,
        private: None,
        tracker_error: None,
    }
}

fn seed(n: u32, name: &str, src: &str, st: SeedStatus, size: u64, up: u64, uploaded: u64, peers: u32) -> SeedItem {
    let id = hash(n);
    SeedItem {
        magnet: magnet(&id, name),
        id,
        name: name.into(),
        source: Some(src.into()),
        dir: torust::config::default_download_dir().to_string_lossy().into_owned(),
        size_bytes: size,
        status: st,
        upload_speed: up,
        uploaded,
        peers,
        tracker_error: None,
    }
}

fn hist(n: u32, name: &str, src: &str, size: u64, mins_ago: i64) -> HistoryItem {
    let id = hash(n);
    HistoryItem {
        magnet: magnet(&id, name),
        id,
        name: name.into(),
        source: Some(src.into()),
        dir: torust::config::default_download_dir().to_string_lossy().into_owned(),
        size_bytes: size,
        files: Some(1),
        completed_at: now_unix_ms() - mins_ago * 60_000,
        seed_time_ms: None,
        private: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn http(id: &str, url: &str, source: Option<&str>, st: torust::http::HttpStatus, total: u64, p: f64, speed: u64, conns: usize, mins_ago: i64) -> torust::http::HttpItem {
    let downloaded = (total as f64 * p) as u64;
    let running = st == torust::http::HttpStatus::Running;
    torust::http::HttpItem {
        id: id.into(),
        request: torust::http::DownloadRequest { source: source.map(String::from), ..torust::http::DownloadRequest::new(url) },
        name: crate::links::url_name(url).into(),
        dir: torust::config::default_download_dir(),
        path: None,
        status: st,
        total: Some(total),
        downloaded,
        speed,
        eta_secs: (running && speed > 0).then(|| (total - downloaded) / speed),
        connections: if running { conns } else { 0 },
        resumable: true,
        error: None,
        added_at: now_unix_secs() - mins_ago * 60,
        completed_at: None,
    }
}

/// Direct downloads: one the Chrome extension sent, one fast 16-connection
/// mirror pull, one finished.
pub fn http_items() -> Vec<torust::http::HttpItem> {
    use torust::http::HttpStatus;
    let mut done = http("d3a9c1e07b44", "https://download.blender.org/release/Blender5.0/blender-5.0.1-macos-arm64.dmg", Some("firefox"), HttpStatus::Completed, 412 * MB, 1.0, 0, 0, 90);
    done.completed_at = Some(now_unix_secs() - 80 * 60);
    vec![
        http("a41f0c9e2b71", "https://dl.google.com/android/studio/android-studio-2026.1.1-mac_arm.dmg", Some("chrome"), HttpStatus::Running, gb(1.32), 0.38, 6 * MB + 300 * 1024, 8, 2),
        http("7be2d55f9a10", "https://mirror.example.net/fedora/43/Fedora-KDE-Live-x86_64-43.iso", None, HttpStatus::Running, gb(2.61), 0.72, 46 * MB, 16, 6),
        done,
    ]
}

fn result(n: u32, name: &str, src: &str, size: f64, seeders: u32, leechers: u32, days: i64) -> TorrentResult {
    let h = hash(n);
    TorrentResult {
        magnet: magnet(&h, name),
        info_hash: h,
        name: name.into(),
        size_bytes: if size < 1.0 { (size * 1024.0 * MB as f64) as u64 } else { gb(size) },
        seeders,
        leechers,
        source: src.into(),
        added: Some(now_unix_secs() - days * 86_400),
        ..Default::default()
    }
}

/// Every demo search result (the demo "search" filters these by query).
pub fn results() -> Vec<TorrentResult> {
    let mut v = vec![
        result(101, "ubuntu-26.04-desktop-amd64.iso", "custom:archive", 5.91, 1204, 88, 2),
        result(102, "ubuntu-26.04-live-server-amd64.iso", "custom:anime", 2.14, 311, 12, 2),
        result(103, "ubuntu-24.04.3-desktop-amd64.iso", "custom:archive", 6.10, 896, 40, 120),
        result(104, "kubuntu-26.04-desktop-amd64.iso", "custom:archive", 4.30, 140, 9, 2),
        result(105, "Free as in Freedom: The Ubuntu Story (2009) 1080p", "custom:films", 1.21, 46, 7, 400),
        result(106, "Ubuntu 26.04 LTS Desktop arm64", "custom:archive", 5.42, 42, 3, 3),
        result(107, "Linux Weekly S03E12 Ubuntu 26.04 Review 720p", "custom:shows", 0.40, 22, 5, 6),
        result(108, "ubuntustudio-26.04-dvd-amd64.iso", "custom:anime", 4.82, 18, 2, 6),
        result(109, "ubuntu-18.04-desktop-amd64.iso", "custom:archive", 1.95, 0, 1, 2600),
        result(110, "Big Buck Bunny (2008) 2160p 60fps", "custom:films", 4.23, 512, 31, 900),
        result(111, "Sintel (2010) 1080p", "custom:films", 1.12, 288, 14, 1200),
        result(112, "Tears of Steel (2012) 4K", "custom:archive", 6.70, 97, 11, 1500),
        result(113, "fedora-workstation-43-x86_64.iso", "custom:archive", 2.31, 640, 22, 30),
        result(114, "debian-13.2.0-amd64-DVD-1.iso", "custom:archive", 3.98, 233, 8, 20),
    ];
    // the same Ubuntu ISO also listed on two more sources (merged by dedupe)
    let mut dup = v[0].clone();
    dup.source = "custom:anime".into();
    dup.seeders = 640;
    v.push(dup);
    let mut dup = v[0].clone();
    dup.source = "custom:mirror".into();
    dup.seeders = 210;
    v.push(dup);
    v
}

fn wave(n: usize, base: f32, amp: f32, seed: f32, end: f32) -> VecDeque<f32> {
    (0..n)
        .map(|i| {
            let x = i as f32;
            let v = base + amp * ((x / 23.0 + seed).sin() * 0.6 + (x / 7.3 + seed * 2.0).sin() * 0.3 + (x / 3.1).cos() * 0.1);
            if i == n - 1 { end } else { v.max(0.0) }
        })
        .collect()
}

fn items() -> Vec<QueueItem> {
    vec![
        item(1, "ubuntu-26.04-desktop-amd64.iso", "custom:archive", DownloadStatus::Downloading, 0.64, gb(5.91), 18 * MB, 38, 4),
        item(2, "Big Buck Bunny (2008) 2160p 60fps", "custom:films", DownloadStatus::Downloading, 0.87, gb(4.23), 4 * MB + 100 * 1024, 21, 9),
        item(3, "debian-13.2.0-amd64-DVD-1.iso", "custom:archive", DownloadStatus::Queued, 0.0, gb(3.98), 0, 0, 12),
        item(4, "Night of the Living Dead (1968) 1080p", "custom:films", DownloadStatus::Paused, 0.31, gb(1.67), 0, 0, 20),
        {
            let mut f = item(5, "archlinux-2026.12.01-x86_64.iso", "custom:archive", DownloadStatus::Failed, 0.41, gb(1.38), 0, 0, 40);
            f.error = Some("Disk full: 410 MB short on Media".into());
            f
        },
    ]
}

/// The Files tab of a demo torrent: the 4K film has a few files (one left
/// out), the rest one file each.
pub fn files(id: &str) -> Option<FileList> {
    let it = items().into_iter().find(|i| i.id == id)?;
    let f = |path: &str, size: u64, done: u64, selected: bool| FileProgress { path: path.into(), size, done, selected };
    let files = if it.name.contains("Bunny") {
        vec![
            f("Big Buck Bunny (2008) 2160p 60fps HDR10 10bit x265 [Blender Foundation].mkv", gb(4.05), gb(3.49), true),
            f("Extras/Behind the Scenes/The Making of Big Buck Bunny.mkv", gb(0.18), gb(0.18), true),
            f("Subs/English (SDH).srt", 96 * 1024, 96 * 1024, true),
            f("Sample/bbb-sample.mkv", 48 * MB, 0, false),
        ]
    } else {
        vec![f(&it.name, it.total_bytes, it.downloaded_bytes, true)]
    };
    Some(FileList { total: files.len(), files })
}

pub fn state() -> State {
    let prefs = Prefs {
        recent: vec!["fedora 43".into(), "sintel".into(), "debian dvd".into(), "public domain noir".into()],
        vpn_interface: Some("wg0".into()),
        ..Prefs::default()
    };
    let mut s = State::new(prefs, sources(), EngineState::Demo);
    let items = items();
    let seeds = vec![
        seed(20, "Sintel (2010) 1080p", "custom:films", SeedStatus::Seeding, gb(1.12), 1100 * 1024, gb(1.59), 9),
        seed(21, "Fedora-Workstation-Live-x86_64-43.iso", "custom:archive", SeedStatus::Seeding, gb(2.31), 820 * 1024, gb(2.03), 14),
        seed(22, "Tears of Steel (2012) 4K", "custom:archive", SeedStatus::Paused, gb(6.70), 0, gb(3.1), 0),
    ];
    let history = vec![
        hist(20, "Sintel (2010) 1080p", "custom:films", gb(1.12), 12),
        hist(21, "Fedora-Workstation-Live-x86_64-43.iso", "custom:archive", gb(2.31), 64),
        hist(22, "Tears of Steel (2012) 4K", "custom:archive", gb(6.70), 60 * 26),
        hist(23, "Elephants Dream (2006) 1080p", "custom:films", gb(0.81), 60 * 50),
        hist(24, "linuxmint-22.2-cinnamon-64bit.iso", "custom:archive", gb(2.89), 60 * 24 * 6),
    ];
    s.apply_snapshot(Snapshot {
        items,
        seeds,
        history,
        net: NetworkStatus {
            interface: Some("wg0".into()),
            address: Some("10.64.0.2".into()),
            online: true,
            listen_port: Some(6881),
            dht_port: Some(6881),
            incoming_peers: 0,
        },
        bw: None,
        at: Instant::now(),
    });
    let ubuntu = s.items[0].id.clone();
    let bunny = s.items[1].id.clone();
    s.samples.insert(ubuntu.clone(), wave(600, 14.5 * MB as f32, 4.0 * MB as f32, 0.3, 18.0 * MB as f32));
    s.samples.insert(bunny, wave(600, 3.6 * MB as f32, 1.2 * MB as f32, 1.7, 4.1 * MB as f32));
    s.selected = Some(ubuntu);
    s.disk = Some((gb(218.0), gb(500.0)));

    let t0 = Instant::now();
    s.apply_http(http_items(), t0);
    s.samples.insert("a41f0c9e2b71".into(), wave(600, 5.2 * MB as f32, 1.6 * MB as f32, 2.4, 6.3 * MB as f32));
    s.samples.insert("7be2d55f9a10".into(), wave(600, 41.0 * MB as f32, 7.0 * MB as f32, 0.9, 46.0 * MB as f32));
    s.integration = Integration {
        loaded: true,
        browsers: vec![
            (Browser::Chrome, HostState::Installed),
            (Browser::Chromium, HostState::NotInstalled),
            (Browser::Edge, HostState::NotInstalled),
            (Browser::Brave, HostState::OtherExtension),
            (Browser::Firefox, HostState::Installed),
        ],
        extension_dir: Some(torust::config::home().join("src/torust/extension")),
        extension_ready: true,
        extension_id: torust::http::browser::EXTENSION_ID.into(),
        inbox_live: true,
        exe: Some(if cfg!(windows) {
            r"C:\Program Files\torust\torust-gui.exe".into()
        } else {
            "/Applications/torust.app/Contents/MacOS/torust-gui".into()
        }),
    };
    s.agent_status = crate::state::AgentStatus::Ready;
    s.agents_connected = 1;

    // a finished "ubuntu" search with two rows picked for batch download
    s.query = "ubuntu".into();
    s.searched = Some("ubuntu".into());
    s.generation = 1;
    let all = results();
    let ubuntu_rows: Vec<TorrentResult> = all.into_iter().filter(|r| r.name.to_lowercase().contains("ubuntu")).collect();
    s.update(Message::Search(1, SearchUpdate::Results(ubuntu_rows)));
    s.sources = vec![
        SourceState { id: "custom:archive".into(), label: "Archive feed".into(), status: SourceStatus::Ok(14) },
        SourceState { id: "custom:anime".into(), label: "Anime feed".into(), status: SourceStatus::Ok(3) },
        SourceState { id: "custom:films".into(), label: "Film feed".into(), status: SourceStatus::Ok(2) },
        SourceState { id: "custom:shows".into(), label: "Shows feed".into(), status: SourceStatus::Ok(1) },
        SourceState { id: "custom:games".into(), label: "Games feed".into(), status: SourceStatus::Offline("HTTP 503".into()) },
    ];
    let first: Vec<String> = s.visible_results().iter().take(2).map(|r| r.info_hash.clone()).collect();
    for k in first {
        s.update(Message::ToggleMark(k));
    }
    s
}

/// Free / total space the demo reports for any folder.
pub const DISK: (u64, u64) = (218 * 1024 * MB, 500 * 1024 * MB);

/// A season pack for the picker: nested folders, a sample, an .nfo, a long
/// name, padding ids skipped (librqbit counts padding files).
pub fn preview() -> TorrentPreview {
    let name = "Pioneer One (2010) Season 1 1080p WEB-DL";
    let mut files = Vec::new();
    let mut idx = 0;
    let mut add = |path: String, size: u64| {
        files.push(PreviewFile { index: idx, path, size });
        idx += 2; // a padding file after each
    };
    for (e, title, mb) in [
        (1, "Earthfall", 1460),
        (2, "Alone in the Dark", 1390),
        (3, "Sea of Tranquility", 1412),
        (4, "The Man Who Fell to Earth", 1505),
        (5, "Triangulation", 1388),
        (6, "The Very Long Episode Title That Keeps On Going Into the Director's Extended Cut", 1622),
    ] {
        add(format!("Pioneer.One.S01E0{e}.{}.1080p.WEB-DL.DD5.1.H.264.mkv", title.replace(' ', ".")), mb * MB);
    }
    add("Featurettes/Making.Of.Pioneer.One.1080p.mkv".into(), 612 * MB);
    add("Featurettes/Cast.Interviews.720p.mkv".into(), 288 * MB);
    add("Subs/English.srt".into(), 84 * 1024);
    add("Subs/Spanish.srt".into(), 88 * 1024);
    add("Subs/Commentary/Director.Commentary.English.srt".into(), 120 * 1024);
    add("Sample/pioneer.one.s01e01.sample.mkv".into(), 42 * MB);
    add("Pioneer.One.S01.nfo".into(), 6 * 1024);
    let total = files.iter().map(|f| f.size).sum();
    let h = hash(300);
    TorrentPreview {
        magnet: magnet(&h, name),
        info_hash: h,
        name: name.into(),
        total_bytes: total,
        private: false,
        multi_file: true,
        folder: name.into(),
        files,
        torrent_bytes: vec![],
        existing: None,
    }
}

/// The demo's answer to a search: rows whose name contains every word.
pub fn search(query: &str) -> Vec<TorrentResult> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    results().into_iter().filter(|r| words.iter().all(|w| r.name.to_lowercase().contains(w))).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn demo_state_is_consistent() {
        let s = super::state();
        assert_eq!(s.items.len(), 5);
        assert_eq!(s.http.len(), 3);
        assert_eq!(s.visible_rows().len(), 8);
        assert_eq!(s.download_count(), 7);
        assert_eq!(s.http_active(), (2, 24));
        assert_eq!(s.items[0].progress, 0.64);
        assert_eq!(s.marked.len(), 2);
        assert!(s.selected_item().is_some());
        assert_eq!(s.also.values().copied().max(), Some(2));
        assert_eq!(super::search("sintel").len(), 1);
    }
}
