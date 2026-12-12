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
        source: Some("custom:films".into()),
        magnet: format!("magnet:?xt=urn:btih:{id}"),
        dir: "/sdcard/Download".into(),
        status: core::DownloadStatus::Downloading,
        progress: 1.5,
        total_bytes: 100,
        downloaded_bytes: 50,
        speed: 2048,
        peers: 7,
        peers_found: 0,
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
    assert_eq!(d.source, "custom:films");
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
        source: "custom:anime".into(),
        magnet: String::new(),
        link: Some("https://x/a.torrent".into()),
        added: Some(5),
        ..Default::default()
    };
    let groups: HashMap<String, Category> = [("custom:anime".to_string(), Category::Anime)].into();
    let ev = model::search_event(
        torust::sources::SearchEvent::Results { source: "custom:anime".into(), results: vec![r.clone()] },
        None,
        &groups,
    );
    let SearchEvent::Results { source, results } = ev else { panic!("results") };
    assert_eq!(source, "custom:anime");
    assert_eq!(results[0].magnet, "https://x/a.torrent", "link stands in for a missing magnet");
    assert_eq!(results[0].category, Category::Anime);
    assert_eq!(results[0].added, Some(5));
    // A category search labels every row with it.
    assert_eq!(model::result_category(Some(Category::Tv), "custom:anime", &groups), Category::Tv);
    assert_eq!(model::result_category(None, "unknown", &groups), Category::Movies);

    let rep = |code: &str, error: Option<&str>| SourceReport {
        id: "custom:films".into(),
        label: "Film feed".into(),
        code: code.into(),
        error: error.map(String::from),
        count: 0,
        ms: 1,
    };
    assert_eq!(
        model::search_event(torust::sources::SearchEvent::Done(rep("ok", None)), None, &groups),
        SearchEvent::SourceDone { id: "custom:films".into(), ok: true, error: None }
    );
    assert_eq!(
        model::search_event(torust::sources::SearchEvent::Done(rep("timeout", Some("timed out"))), None, &groups),
        SearchEvent::SourceDone { id: "custom:films".into(), ok: false, error: Some("timed out".into()) }
    );
    assert_eq!(model::search_event(torust::sources::SearchEvent::Finished, None, &groups), SearchEvent::Finished);
}

#[test]
fn source_list_has_groups() {
    // The opt-in built-in list (builtinIndexers) still maps to the app's shape.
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
    assert_eq!((s.http_connections, s.http_speed_limit), (16, 0));

    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, r#"{"indexers":[{"name":"x","url":"https://x/rss"}],"corners":"square"}"#).unwrap();
    let want = Settings {
        download_dir: "/storage/emulated/0/Download/torust".into(),
        max_downloads: 5,
        seed_minutes: 0,
        wifi_only: false,
        trackers: vec!["udp://t.example:80/announce".into(), "ftp://nope".into(), "udp://t.example:80/announce".into()],
        http_connections: 99,
        http_speed_limit: 5_000_000,
    };
    let want = settings::normalize(want).unwrap();
    assert_eq!(want.trackers, vec!["udp://t.example:80/announce"], "bad + duplicate trackers dropped");
    assert_eq!(want.http_connections, 32, "connections clamped to 1-32");
    settings::save(&file, &want).unwrap();
    assert_eq!(settings::load(&file, &fallback), want);
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(raw.get("indexers").is_some() && raw["corners"] == "square", "hand-written keys survive");
    assert_eq!(raw["mobile"]["maxDownloads"], 5);
    assert_eq!((raw["httpConnections"].as_u64(), raw["httpSpeedLimit"].as_u64()), (Some(32), Some(5_000_000)), "desktop keys");
    settings::save(&file, &Settings { http_speed_limit: 0, ..want.clone() }).unwrap();
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(raw.get("httpSpeedLimit").is_none(), "0 = no limit = no key");
    // The desktop's string form reads back too.
    std::fs::write(&file, r#"{"httpSpeedLimit":"2MB","httpConnections":0}"#).unwrap();
    let s = settings::load(&file, &fallback);
    assert_eq!((s.http_connections, s.http_speed_limit), (1, 2 * 1024 * 1024));
    settings::save(&file, &want).unwrap();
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
    fn on_http_completed(&self, _: String, _: String, _: String) {}
    fn on_http_failed(&self, _: String, _: String, _: String) {}
}

fn wait(secs: u64, mut f: impl FnMut() -> bool) -> bool {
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

/// No indexers and no `builtinIndexers` (the default): no sources, and a
/// search ends at once with just `Finished` for the app to explain.
#[test]
fn search_with_no_sources_just_finishes() {
    let root = tmp("nosrc");
    let e = TorustEngine::build(root.join("s").to_string_lossy().into(), root.join("d").to_string_lossy().into(), quiet()).unwrap();
    let sources = futures::executor::block_on(e.sources()).unwrap();
    if std::env::var_os(torust::sources::BUILTIN_ENV).is_some() || !sources.is_empty() {
        eprintln!("skipped: sources are set up in this environment");
        futures::executor::block_on(e.shutdown()).unwrap();
        return;
    }
    assert!(model::source_groups(&torust::sources::registry()).is_empty());
    let ev = Arc::new(Events(Mutex::new(vec![])));
    e.search("ubuntu".into(), None, ev.clone());
    assert!(wait(5, || ev.0.lock().iter().any(|e| matches!(e, SearchEvent::Finished))));
    assert_eq!(*ev.0.lock(), vec![SearchEvent::Finished]);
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

// ---- direct HTTP downloads against the core's test server ---------------------

use torust::http::testserver::{Body, Cfg as ServerCfg, Server};

/// The test server needs a tokio runtime of its own (the engine's is
/// private); it serves for as long as the returned runtime lives.
fn serve(cfg: ServerCfg) -> (tokio::runtime::Runtime, Arc<Server>) {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let srv = rt.block_on(Server::start(cfg));
    (rt, srv)
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(b))
}

fn http_row(e: &TorustEngine, id: &str) -> Option<HttpDownload> {
    e.snapshot().http.into_iter().find(|h| h.id == id)
}

#[derive(Default)]
struct HttpCalls {
    completed: Mutex<Vec<(String, String, String)>>,
    failed: Mutex<Vec<(String, String)>>,
    snaps: Mutex<Vec<Snapshot>>,
}

impl SnapshotListener for HttpCalls {
    fn on_snapshot(&self, snapshot: Snapshot) {
        self.snaps.lock().push(snapshot);
    }
    fn on_completed(&self, _: String, _: String) {}
    fn on_failed(&self, _: String, _: String, _: String) {}
    fn on_http_completed(&self, id: String, name: String, path: String) {
        self.completed.lock().push((id, name, path));
    }
    fn on_http_failed(&self, id: String, _: String, error: String) {
        self.failed.lock().push((id, error));
    }
}

fn engine_at(root: &Path) -> Arc<TorustEngine> {
    TorustEngine::build(root.join("state").to_string_lossy().into(), root.join("dl").to_string_lossy().into(), quiet()).unwrap()
}

/// A real segmented download: several connections at once, the file's
/// SHA-256 matches, snapshot + callbacks report it.
#[test]
fn http_segmented_download_matches_sha256() {
    use futures::executor::block_on;
    const LEN: u64 = 24 * 1024 * 1024;
    let body = Body::Pattern { len: LEN, seed: 7 };
    let want = sha256_hex(&body.to_vec());
    let (_srv_rt, srv) = serve(ServerCfg { body, per_conn_rate: Some(3 * 1024 * 1024), ..Default::default() });
    let root = tmp("http-seg");
    let e = engine_at(&root);
    let calls = Arc::new(HttpCalls::default());
    let _sub = e.subscribe(calls.clone());

    // Validation and the settings defaults.
    assert!(matches!(block_on(e.add_http("ftp://x/y".into(), None, None, None)).unwrap(), AddResult::Invalid { .. }));
    assert!(matches!(block_on(e.add_http("not a url".into(), None, None, None)).unwrap(), AddResult::Invalid { .. }));
    assert_eq!(block_on(e.settings()).http_connections, 16);

    let url = srv.url("/files/big%20file.bin");
    let r = block_on(e.add_http(url.clone(), None, None, Some("Shared".into()))).unwrap();
    let AddResult::Added { id, name } = r else { panic!("added: {r:?}") };
    assert_eq!((id.len(), name.as_str()), (12, "big file.bin"), "12-char id, name from the link");
    assert_eq!(block_on(e.add_http(format!("{url}#frag"), None, None, None)).unwrap(), AddResult::Duplicate { id: id.clone() });

    let mut max_conns = 0;
    let mut seen_running = false;
    assert!(
        wait(60, || {
            let Some(h) = http_row(&e, &id) else { return false };
            if h.status == DownloadStatus::Downloading {
                seen_running = true;
                max_conns = max_conns.max(h.connections);
            }
            h.status == DownloadStatus::Completed
        }),
        "completes: {:?}",
        http_row(&e, &id)
    );
    let h = http_row(&e, &id).unwrap();
    println!("segmented: max {} connections seen in snapshots, {} at the server", max_conns, srv.max_live.load(std::sync::atomic::Ordering::SeqCst));
    assert!(seen_running);
    assert!(max_conns > 1, "several connections reported: {max_conns}");
    assert!(srv.max_live.load(std::sync::atomic::Ordering::SeqCst) > 1, "several requests at once at the server");
    assert_eq!((h.downloaded_bytes, h.total_bytes), (LEN, Some(LEN)));
    assert_eq!((h.source.as_str(), h.host.as_str(), h.resumable), ("shared", "127.0.0.1", true));
    assert_eq!((h.speed_bps, h.connections, h.eta_seconds), (0, 0, None), "no live values once done");
    let path = PathBuf::from(h.saved_path.clone().unwrap());
    assert_eq!(path, root.join("dl").join("big file.bin"));
    assert_eq!(sha256_hex(&std::fs::read(&path).unwrap()), want, "file matches the server's bytes");
    assert!(wait(5, || calls.completed.lock().len() == 1), "completion callback");
    assert_eq!(calls.completed.lock()[0], (id.clone(), "big file.bin".into(), path.to_string_lossy().into_owned()));
    assert!(calls.snaps.lock().iter().any(|s| s.http.iter().any(|x| x.id == id && x.status == DownloadStatus::Downloading)));
    // Finished: the same link may be fetched again.
    assert!(matches!(block_on(e.add_http(url.clone(), Some("again.bin".into()), None, None)).unwrap(), AddResult::Added { .. }));

    // Remove with files deletes the finished file.
    assert!(block_on(e.http_remove(id.clone(), true)).unwrap());
    assert!(!path.exists());
    assert!(http_row(&e, &id).is_none());
    assert!(!block_on(e.http_remove(id, true)).unwrap(), "already gone");
    block_on(e.shutdown()).unwrap();
}

/// Pause keeps the bytes (no transfer while paused), a clean shutdown keeps
/// the pause, resume in a new engine continues from there; a failing server
/// reports through on_http_failed and retry recovers.
#[test]
fn http_pause_resume_keeps_bytes() {
    use futures::executor::block_on;
    use std::sync::atomic::Ordering::SeqCst;
    const LEN: u64 = 12 * 1024 * 1024;
    let body = Body::Pattern { len: LEN, seed: 3 };
    let want = sha256_hex(&body.to_vec());
    let (_srv_rt, srv) = serve(ServerCfg { body, per_conn_rate: Some(256 * 1024), ..Default::default() });
    let root = tmp("http-pause");
    let e = engine_at(&root);
    let mut s = block_on(e.settings());
    s.http_connections = 4;
    block_on(e.update_settings(s)).unwrap();

    let r = block_on(e.add_http(srv.url("/a.bin"), Some("paused.bin".into()), None, None)).unwrap();
    let AddResult::Added { id, name } = r else { panic!("{r:?}") };
    assert_eq!(name, "paused.bin", "caller's filename wins");
    assert!(wait(30, || http_row(&e, &id).is_some_and(|h| h.downloaded_bytes > 2 * 1024 * 1024)), "{:?}", http_row(&e, &id));
    let conns = http_row(&e, &id).unwrap().connections;
    assert!((2..=4).contains(&conns), "4-connection setting: {conns}");

    assert!(block_on(e.http_pause(id.clone())).unwrap());
    assert!(!block_on(e.http_pause(id.clone())).unwrap(), "already paused");
    assert!(wait(10, || http_row(&e, &id).is_some_and(|h| h.status == DownloadStatus::Paused && h.resumable)));
    std::thread::sleep(Duration::from_millis(1500));
    let kept = http_row(&e, &id).unwrap().downloaded_bytes;
    let sent = srv.sent.load(SeqCst);
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(srv.sent.load(SeqCst), sent, "nothing moves while paused");
    assert!(kept > 2 * 1024 * 1024 && kept < LEN, "bytes kept: {kept}");
    println!("paused at {kept} bytes");

    // A clean shutdown keeps the paused row and its bytes.
    block_on(e.shutdown()).unwrap();
    drop(e);
    let e = engine_at(&root);
    let h = http_row(&e, &id).expect("restored");
    assert_eq!((h.status, h.downloaded_bytes), (DownloadStatus::Paused, kept));
    assert_eq!(block_on(e.settings()).http_connections, 4, "setting persisted");

    srv.set(|c| c.per_conn_rate = Some(4 * 1024 * 1024));
    let before = srv.sent.load(SeqCst);
    assert!(block_on(e.http_resume(id.clone())).unwrap());
    assert!(wait(60, || http_row(&e, &id).is_some_and(|h| h.status == DownloadStatus::Completed)), "{:?}", http_row(&e, &id));
    let fetched = srv.sent.load(SeqCst) - before;
    println!("resumed: fetched {fetched} of {LEN} bytes after the resume");
    assert!(fetched <= LEN - kept + 2 * 1024 * 1024, "continued from the kept bytes, not from 0: {fetched}");
    let h = http_row(&e, &id).unwrap();
    assert_eq!(sha256_hex(&std::fs::read(h.saved_path.unwrap()).unwrap()), want);

    // Failure -> callback; retry -> done.
    let calls = Arc::new(HttpCalls::default());
    let _sub = e.subscribe(calls.clone());
    srv.set(|c| c.fail_next = Some((404, 100)));
    let AddResult::Added { id: bad, .. } = block_on(e.add_http(srv.url("/b.bin"), None, None, None)).unwrap() else { panic!() };
    assert!(wait(30, || http_row(&e, &bad).is_some_and(|h| h.status == DownloadStatus::Failed)), "{:?}", http_row(&e, &bad));
    assert!(wait(5, || calls.failed.lock().iter().any(|(i, _)| i == &bad)), "failure callback");
    srv.set(|c| c.fail_next = None);
    assert!(block_on(e.http_retry(bad.clone())).unwrap());
    assert!(wait(60, || http_row(&e, &bad).is_some_and(|h| h.status == DownloadStatus::Completed)), "{:?}", http_row(&e, &bad));

    // Cancel discards and leaves a retryable failed row, without a failure callback.
    srv.set(|c| c.per_conn_rate = Some(64 * 1024));
    let AddResult::Added { id: c, .. } = block_on(e.add_http(srv.url("/c.bin"), None, None, None)).unwrap() else { panic!() };
    assert!(wait(20, || http_row(&e, &c).is_some_and(|h| h.downloaded_bytes > 0)));
    assert!(block_on(e.http_cancel(c.clone())).unwrap());
    let h = http_row(&e, &c).unwrap();
    assert_eq!((h.status, h.error.as_deref(), h.downloaded_bytes), (DownloadStatus::Failed, Some("cancelled"), 0));
    std::thread::sleep(Duration::from_millis(600));
    assert!(!calls.failed.lock().iter().any(|(i, _)| i == &c), "no callback for a cancel");
    block_on(e.shutdown()).unwrap();
}

/// The process dies mid-download (runtime dropped, no shutdown): a new
/// engine on the same data dir picks the download up from its saved
/// segments and finishes it with the right bytes.
#[test]
fn http_resumes_after_process_death() {
    use futures::executor::block_on;
    use std::sync::atomic::Ordering::SeqCst;
    const LEN: u64 = 16 * 1024 * 1024;
    let body = Body::Pattern { len: LEN, seed: 11 };
    let want = sha256_hex(&body.to_vec());
    let (_srv_rt, srv) = serve(ServerCfg { body, per_conn_rate: Some(64 * 1024), ..Default::default() });
    let root = tmp("http-death");
    let e = engine_at(&root);
    let AddResult::Added { id, .. } = block_on(e.add_http(srv.url("/d.bin"), None, None, None)).unwrap() else { panic!() };
    // The queue is saved every 5 s and segment progress every 2 s.
    std::thread::sleep(Duration::from_millis(6500));
    let before = http_row(&e, &id).unwrap();
    assert_eq!(before.status, DownloadStatus::Downloading);
    assert!(before.downloaded_bytes > 2 * 1024 * 1024 && before.downloaded_bytes < LEN, "{before:?}");
    // Abrupt: no shutdown(), the runtime and its tasks just go away.
    drop(e);
    std::thread::sleep(Duration::from_millis(300));

    srv.set(|c| c.per_conn_rate = Some(4 * 1024 * 1024));
    let sent = srv.sent.load(SeqCst);
    let e = engine_at(&root);
    let h = http_row(&e, &id).expect("restored after the crash");
    assert!(matches!(h.status, DownloadStatus::Queued | DownloadStatus::Downloading), "{h:?}");
    assert!(wait(60, || http_row(&e, &id).is_some_and(|h| h.status == DownloadStatus::Completed)), "{:?}", http_row(&e, &id));
    let fetched = srv.sent.load(SeqCst) - sent;
    println!("after the crash: had {} bytes, fetched {fetched} more of {LEN}", before.downloaded_bytes);
    assert!(fetched < LEN, "resumed from saved segments, not from 0: {fetched}");
    let h = http_row(&e, &id).unwrap();
    assert_eq!(sha256_hex(&std::fs::read(h.saved_path.unwrap()).unwrap()), want);
    block_on(e.shutdown()).unwrap();
}

#[test]
fn http_rows_map() {
    use torust::http::{DownloadRequest, HttpItem, HttpStatus};
    let mut req = DownloadRequest::new("https://www.example.com/dl/My%20File.iso?x=1");
    req.source = None;
    let mut it = HttpItem {
        id: "abcdef012345".into(),
        request: req,
        name: None,
        dir: "/d".into(),
        path: None,
        status: HttpStatus::Running,
        total: None,
        downloaded: 10,
        speed: 5,
        eta_secs: Some(3),
        connections: 6,
        resumable: false,
        error: None,
        added_at: 1_700_000_000,
        completed_at: None,
    };
    let h = http::item(&it);
    assert_eq!((h.name.as_str(), h.host.as_str(), h.source.as_str()), ("My File.iso", "example.com", "link"));
    assert_eq!((h.status, h.total_bytes, h.connections, h.speed_bps, h.saved_path.clone()), (DownloadStatus::Downloading, None, 6, 5, None));
    assert_eq!(h.added_at, 1_700_000_000_000);
    it.status = HttpStatus::Paused;
    it.name = Some("final.iso".into());
    let h = http::item(&it);
    assert_eq!((h.status, h.connections, h.speed_bps, h.eta_seconds), (DownloadStatus::Paused, 0, 0, None));
    assert_eq!(h.saved_path.as_deref(), Some("/d/final.iso"));
    it.request.url = "https://example.com/".into();
    it.name = None;
    assert_eq!(http::display_name(&it), "example.com", "no path segment: the host");
    assert_eq!(http::clean_filename(Some("  ../evil/x.bin ".into())).as_deref(), Some("x.bin"));
    assert_eq!(http::clean_filename(Some("   ".into())), None);
}

/// probe_http reads size / ranges / the server's name without queueing, and a
/// link added without a filename is saved under the server's name (not the
/// script's path segment).
#[test]
fn http_probe_and_server_name() {
    use futures::executor::block_on;
    const LEN: u64 = 5000;
    let mut redirects = std::collections::HashMap::new();
    redirects.insert("/download.php".to_string(), "/files/blob".to_string());
    let (_srv_rt, srv) = serve(ServerCfg {
        body: Body::Pattern { len: LEN, seed: 3 },
        disposition: Some("attachment; filename=\"report.pdf\"".into()),
        redirects,
        ..Default::default()
    });
    let root = tmp("http-probe");
    let e = engine_at(&root);

    let p = block_on(e.probe_http(srv.url("/download.php?id=42"), 5000)).unwrap();
    assert_eq!(p, LinkProbe { name: "report.pdf".into(), size: Some(LEN), resumable: true, error: None });
    assert!(e.snapshot().http.is_empty(), "a probe queues nothing");

    let AddResult::Added { id, .. } = block_on(e.add_http(srv.url("/download.php?id=42"), None, None, None)).unwrap() else { panic!() };
    assert!(wait(30, || http_row(&e, &id).is_some_and(|h| h.status == DownloadStatus::Completed)), "{:?}", http_row(&e, &id));
    let h = http_row(&e, &id).unwrap();
    assert_eq!(h.name, "report.pdf");
    assert_eq!(PathBuf::from(h.saved_path.unwrap()), root.join("dl").join("report.pdf"));

    // No ranges, no Content-Disposition: the URL's name plus the MIME extension.
    srv.set(|c| {
        c.ranges = false;
        c.disposition = None;
        c.content_type = Some("application/pdf".into());
    });
    let p = block_on(e.probe_http(srv.url("/uc?export=download"), 5000)).unwrap();
    assert_eq!((p.name.as_str(), p.size, p.resumable, p.error), ("uc.pdf", Some(LEN), false, None));

    let bad = block_on(e.probe_http("ftp://x/y".into(), 5000)).unwrap();
    assert!(bad.error.is_some() && bad.size.is_none());
    let dead = block_on(e.probe_http("http://127.0.0.1:9/x.bin".into(), 3000)).unwrap();
    assert!(dead.error.is_some(), "closed port: {dead:?}");
    block_on(e.shutdown()).unwrap();
}
