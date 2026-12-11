use super::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use torust::sources::SourceReport;
use torust::types as core;

fn tmp(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!(
        "torust-mobile-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn quiet() -> EngineTuning {
    EngineTuning { dht: false, lsd: false, upnp: false, utp: false, peer_limit: 20 }
}

fn queue_item(id: &str) -> core::QueueItem {
    core::QueueItem {
        id: id.into(),
        name: "Big Buck Bunny".into(),
        source: Some("yts".into()),
        magnet: format!("magnet:?xt=urn:btih:{id}"),
        dir: "/sdcard/Download".into(),
        status: core::DownloadStatus::Downloading,
        progress: 1.5,
        total_bytes: 100,
        downloaded_bytes: 50,
        speed: 2048,
        peers: 7,
        eta: Some(42),
        files: Some(2),
        error: None,
        added_at: 1_700_000_000_000,
        seed_time_ms: None,
        private: None,
        tracker_error: None,
    }
}

#[test]
fn maps_queue_item() {
    let d = DownloadItem::from(&queue_item("ab"));
    assert_eq!(d.status, DownloadStatus::Downloading);
    assert_eq!(d.progress, 1.0, "progress is clamped to 0..1");
    assert_eq!((d.speed_bps, d.upload_bps, d.peers, d.eta_seconds), (2048, 0, 7, Some(42)));
    assert_eq!(d.source, "yts");
    let mut q = queue_item("cd");
    q.source = None;
    q.status = core::DownloadStatus::Failed;
    q.error = Some("boom".into());
    let d = DownloadItem::from(&q);
    assert_eq!((d.source.as_str(), d.status, d.error.as_deref()), ("", DownloadStatus::Failed, Some("boom")));
}

#[test]
fn maps_search_rows_and_events() {
    let r = core::TorrentResult {
        info_hash: "link:https://x/a.torrent".into(),
        name: "A".into(),
        size_bytes: 10,
        seeders: 3,
        leechers: 1,
        source: "nyaa".into(),
        magnet: String::new(),
        link: Some("https://x/a.torrent".into()),
        added: Some(5),
        ..Default::default()
    };
    let groups: HashMap<String, Category> = [("nyaa".to_string(), Category::Anime)].into();
    let ev = model::search_event(
        torust::sources::SearchEvent::Results { source: "nyaa".into(), results: vec![r.clone()] },
        None,
        &groups,
    );
    let SearchEvent::Results { source, results } = ev else { panic!("results") };
    assert_eq!(source, "nyaa");
    assert_eq!(results[0].magnet, "https://x/a.torrent", "link stands in for a missing magnet");
    assert_eq!(results[0].category, Category::Anime);
    assert_eq!(results[0].added, Some(5));
    // A category search labels every row with it.
    assert_eq!(model::result_category(Some(Category::Tv), "nyaa", &groups), Category::Tv);
    assert_eq!(model::result_category(None, "unknown", &groups), Category::Movies);

    let rep = |code: &str, error: Option<&str>| SourceReport {
        id: "yts".into(),
        label: "YTS".into(),
        code: code.into(),
        error: error.map(String::from),
        count: 0,
        ms: 1,
    };
    assert_eq!(
        model::search_event(torust::sources::SearchEvent::Done(rep("ok", None)), None, &groups),
        SearchEvent::SourceDone { id: "yts".into(), ok: true, error: None }
    );
    assert_eq!(
        model::search_event(torust::sources::SearchEvent::Done(rep("timeout", Some("timed out"))), None, &groups),
        SearchEvent::SourceDone { id: "yts".into(), ok: false, error: Some("timed out".into()) }
    );
    assert_eq!(model::search_event(torust::sources::SearchEvent::Finished, None, &groups), SearchEvent::Finished);
}

#[test]
fn source_list_has_groups() {
    let all = torust::sources::built_ins();
    let infos: Vec<SourceInfo> = all.iter().map(|s| model::source_info(s.as_ref())).collect();
    let bt = infos.iter().find(|s| s.id == "bittorrented").unwrap();
    assert_eq!(bt.groups, vec![Category::Movies, Category::Tv]);
    assert_eq!(model::source_groups(&all).get("eztv"), Some(&Category::Tv));
}

#[test]
fn resolves_inputs() {
    let h = "0123456789abcdef0123456789abcdef01234567";
    let a = resolve::from_text(h, None).unwrap();
    assert_eq!(a.id, h);
    assert!(a.magnet.starts_with("magnet:?xt=urn:btih:"));
    let a = resolve::from_text(&format!("magnet:?xt=urn:btih:{}&dn=Hello%20World", h.to_uppercase()), None).unwrap();
    assert_eq!((a.id.as_str(), a.name.as_str()), (h, "Hello World"));
    assert!(resolve::from_text("not a torrent", None).is_err());
    assert!(resolve::from_bytes(b"garbage".to_vec(), None, None).is_err());
    assert_eq!(resolve::classify(" HTTPS://x/y.torrent"), resolve::Kind::Link);
    assert_eq!(resolve::classify("magnet:?xt"), resolve::Kind::Text);
}

#[test]
fn resolves_torrent_bytes() {
    let t = b"d8:announce19:http://a.example/an4:infod6:lengthi5e4:name5:hello12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee".to_vec();
    let a = resolve::from_bytes(t.clone(), None, None).unwrap();
    assert_eq!(a.id.len(), 40);
    assert_eq!(a.name, "hello");
    assert_eq!(a.size_bytes, Some(5));
    assert!(a.torrent_bytes.is_some());
    let a = resolve::from_bytes(t, Some(" Mine ".into()), None).unwrap();
    assert_eq!(a.name, "Mine", "caller's name wins");
}

#[test]
fn throttle_limits_rate() {
    let t0 = Instant::now();
    let ms = |n| t0 + Duration::from_millis(n);
    let mut t = throttle::Throttle::new(Duration::from_millis(500));
    assert!(t.changed(ms(0)), "first change pushes at once");
    assert!(!t.changed(ms(100)));
    assert!(!t.changed(ms(300)));
    assert_eq!(t.deadline(), Some(ms(500)), "one trailing push");
    t.mark(ms(500));
    assert_eq!(t.deadline(), None);
    assert!(!t.changed(ms(800)));
    assert!(t.changed(ms(1001)) || t.deadline() == Some(ms(1000)));
    let mut t = throttle::Throttle::new(Duration::from_millis(500));
    t.mark(ms(0));
    assert!(t.changed(ms(600)), "quiet period over: push at once");
}

#[test]
fn settings_round_trip_keeps_other_keys() {
    let root = tmp("settings");
    let file = root.join("config").join("config.json");
    let fallback = root.join("dl");
    let s = settings::load(&file, &fallback);
    assert_eq!(s.download_dir, fallback.to_string_lossy());
    assert_eq!((s.max_downloads, s.seed_minutes, s.wifi_only), (3, 60, true));

    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, r#"{"indexers":[{"name":"x","url":"https://x/rss"}],"corners":"square"}"#).unwrap();
    let want = Settings {
        download_dir: "/storage/emulated/0/Download/torust".into(),
        max_downloads: 5,
        seed_minutes: 0,
        wifi_only: false,
        trackers: vec!["udp://t.example:80/announce".into(), "ftp://nope".into(), "udp://t.example:80/announce".into()],
    };
    let want = settings::normalize(want).unwrap();
    assert_eq!(want.trackers, vec!["udp://t.example:80/announce"], "bad + duplicate trackers dropped");
    settings::save(&file, &want).unwrap();
    assert_eq!(settings::load(&file, &fallback), want);
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(raw.get("indexers").is_some() && raw["corners"] == "square", "hand-written keys survive");
    assert_eq!(raw["mobile"]["maxDownloads"], 5);
    assert_eq!(settings::seed_time_ms(&want), None);
    assert_eq!(settings::seed_time_ms(&Settings { seed_minutes: 2, ..want.clone() }), Some(120_000));
    assert!(settings::normalize(Settings { download_dir: "relative/dir".into(), ..want }).is_err());
}

struct Collect {
    snaps: Mutex<Vec<Snapshot>>,
}

impl SnapshotListener for Collect {
    fn on_snapshot(&self, snapshot: Snapshot) {
        self.snaps.lock().push(snapshot);
    }
    fn on_completed(&self, _: String, _: String) {}
    fn on_failed(&self, _: String, _: String, _: String) {}
}

fn wait(secs: u64, f: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    f()
}

/// Full engine on a real (offline) librqbit session, driven like Kotlin
/// would: async calls polled by a foreign executor, not tokio.
#[test]
fn engine_lifecycle() {
    use futures::executor::block_on;
    let root = tmp("engine");
    let dl = root.join("downloads");
    assert!(TorustEngine::build("rel".into(), dl.to_string_lossy().into(), quiet()).is_err());
    let e = TorustEngine::build(root.join("state").to_string_lossy().into(), dl.to_string_lossy().into(), quiet()).unwrap();

    let listener = Arc::new(Collect { snaps: Mutex::new(vec![]) });
    let sub = e.subscribe(listener.clone());
    assert!(wait(20, || e.is_ready()), "queue starts");

    let h = "c".repeat(40);
    let r = block_on(e.add(format!("magnet:?xt=urn:btih:{h}&dn=Test&tr=udp%3A%2F%2F127.0.0.1%3A9%2Fannounce"), None)).unwrap();
    assert_eq!(r, AddResult::Added { id: h.clone(), name: "Test".into() });
    assert_eq!(block_on(e.add(h.clone(), None)).unwrap(), AddResult::Duplicate { id: h.clone() });
    assert!(matches!(block_on(e.add("nope".into(), None)).unwrap(), AddResult::Invalid { .. }));
    assert!(matches!(block_on(e.add_torrent_bytes(vec![1, 2, 3], None)).unwrap(), AddResult::Invalid { .. }));

    let snap = e.snapshot();
    assert_eq!(snap.downloads.len(), 1);
    assert_eq!(snap.downloads[0].dir, dl.to_string_lossy());
    assert!(wait(5, || listener.snaps.lock().iter().any(|s| s.downloads.len() == 1)), "listener sees the add");

    block_on(e.pause(h.clone())).unwrap();
    let d0 = e.snapshot().downloads[0].clone();
    assert_eq!(d0.status, DownloadStatus::Paused, "{:?}", d0.error);

    // Settings persist; a maxDownloads change restarts the queue, keeping state.
    let mut s = block_on(e.settings());
    s.max_downloads = 1;
    s.trackers = vec!["udp://t.example:80/announce".into()];
    block_on(e.update_settings(s.clone())).unwrap();
    assert_eq!(block_on(e.settings()), s);
    assert!(wait(20, || e.is_ready()));
    let snap = e.snapshot();
    assert_eq!(snap.downloads.len(), 1, "restored after restart");
    assert_eq!(snap.downloads[0].status, DownloadStatus::Paused, "{:?}", snap.downloads[0].error);
    let n = listener.snaps.lock().len();
    block_on(e.resume(h.clone())).unwrap();
    assert!(wait(5, || listener.snaps.lock().len() > n), "subscription survives the restart");

    // Throttle: no more than ~2 pushes/s over a busy second.
    sub.cancel();
    let listener2 = Arc::new(Collect { snaps: Mutex::new(vec![]) });
    let sub2 = e.subscribe(listener2.clone());
    for _ in 0..10 {
        block_on(e.pause(h.clone())).unwrap();
        block_on(e.resume(h.clone())).unwrap();
    }
    std::thread::sleep(Duration::from_millis(1100));
    let pushes = listener2.snaps.lock().len();
    assert!((1..=4).contains(&pushes), "throttled pushes: {pushes}");
    sub2.cancel();

    assert!(block_on(e.remove(h.clone(), true)).unwrap());
    assert!(e.snapshot().downloads.is_empty());
    block_on(e.shutdown()).unwrap();
    assert!(matches!(block_on(e.pause(h)), Err(TorustError::ShutDown)));

    // A new engine on the same dir reads the saved settings back.
    let e2 = TorustEngine::build(root.join("state").to_string_lossy().into(), "/elsewhere".into(), quiet()).unwrap();
    assert_eq!(block_on(e2.settings()), s);
    block_on(e2.shutdown()).unwrap();
}

struct Events(Mutex<Vec<SearchEvent>>);
impl SearchListener for Events {
    fn on_event(&self, event: SearchEvent) {
        self.0.lock().push(event);
    }
}

#[test]
fn new_search_cancels_previous() {
    let root = tmp("search");
    let e = TorustEngine::build(root.join("s").to_string_lossy().into(), root.join("d").to_string_lossy().into(), quiet()).unwrap();
    let first = Arc::new(Events(Mutex::new(vec![])));
    let h1 = e.search("ubuntu".into(), Some(Category::Games), first.clone());
    let second = Arc::new(Events(Mutex::new(vec![])));
    let _h2 = e.search("debian".into(), Some(Category::Games), second.clone());
    // Cancelling a stale handle is harmless; cancel_search stops the live one.
    h1.cancel();
    e.cancel_search();
    std::thread::sleep(Duration::from_millis(300));
    let a = first.0.lock().len();
    let b = second.0.lock().len();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!((first.0.lock().len(), second.0.lock().len()), (a, b), "no events after cancel");
    futures::executor::block_on(e.shutdown()).unwrap();
}

/// Hits the network: `cargo test -p torust-mobile live_search -- --ignored`.
#[test]
#[ignore]
fn live_search() {
    let root = tmp("live");
    let e = TorustEngine::build(root.join("s").to_string_lossy().into(), root.join("d").to_string_lossy().into(), quiet()).unwrap();
    let ev = Arc::new(Events(Mutex::new(vec![])));
    e.search("ubuntu".into(), None, ev.clone());
    assert!(wait(60, || ev.0.lock().iter().any(|e| matches!(e, SearchEvent::Finished))));
    let n: usize = ev.0.lock().iter().map(|e| if let SearchEvent::Results { results, .. } = e { results.len() } else { 0 }).sum();
    println!("live search rows: {n}");
}
