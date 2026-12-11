use super::download::{self, DlError, DownloadOptions, Progress, Sidecar};
use super::testserver::{temp_dir, Body, Cfg, Server};
use super::*;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1024 * 1024;

fn pattern_body(len: u64, seed: u8) -> Body {
    Body::Pattern { len, seed }
}

async fn fetch(req: &DownloadRequest, opts: &DownloadOptions) -> Result<std::path::PathBuf, DlError> {
    download::run(req, opts, &Progress::new(), &CancellationToken::new()).await
}

fn opts(dir: &std::path::Path, conns: usize) -> DownloadOptions {
    let mut o = DownloadOptions::new(dir);
    o.connections = conns;
    o
}

fn range_starts(s: &Server) -> Vec<u64> {
    s.log
        .lock()
        .iter()
        .filter_map(|l| l.headers.get("range").and_then(|r| r.strip_prefix("bytes=")).and_then(|r| r.split('-').next()?.parse().ok()))
        .collect()
}

#[tokio::test]
async fn ranged_multi_segment_matches_bytes() {
    let body = pattern_body(20 * MIB + 12345, 1);
    let s = Server::start(Cfg { body: body.clone(), ..Default::default() }).await;
    let dir = temp_dir("ranged");
    let p = fetch(&DownloadRequest::new(s.url("/files/data.bin")), &opts(&dir, 8)).await.unwrap();
    assert_eq!(p, dir.join("data.bin"));
    assert!(std::fs::read(&p).unwrap() == body.to_vec(), "bytes differ");
    let starts = range_starts(&s);
    assert!(starts.len() >= 8, "expected 8 ranged requests, got {starts:?}");
    assert!(!dir.join("data.bin.part").exists() && !dir.join("data.bin.part.torust").exists());
    // Every segment request carried If-Range with the ETag, except the probe
    // and the first wave sent along with it (which can't know the ETag yet).
    let log = s.log.lock().clone();
    for l in &log {
        let r = l.headers.get("range").unwrap();
        match l.headers.get("if-range") {
            Some(v) => assert_eq!(v, "\"v1\""),
            None => assert!(is_probe_range(r) || is_spec_range(r), "unvalidated request {r}"),
        }
    }
    let wave = log.iter().filter(|l| l.headers.get("range").is_some_and(|r| is_spec_range(r))).count();
    assert_eq!(wave, 7, "probe + 7 speculative requests for 8 connections");
    // The wave was used: nobody asked for those chunks again.
    let c = download::SPEC_CHUNK;
    for i in 1..8 {
        assert!(!log.iter().any(|l| l.headers.contains_key("if-range") && range_of(l) == Some(i * c)), "chunk {i} fetched twice");
    }
}

/// The probe: `bytes=0-`, or `bytes=0-(C-1)` when a first wave went with it.
fn is_probe_range(r: &str) -> bool {
    r == "bytes=0-" || r == format!("bytes=0-{}", download::SPEC_CHUNK - 1)
}

/// `bytes=iC-((i+1)C-1)` for i >= 1: a first-wave request.
fn is_spec_range(r: &str) -> bool {
    let c = download::SPEC_CHUNK;
    let Some((a, b)) = r.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else { return false };
    let (Ok(a), Ok(b)) = (a.parse::<u64>(), b.parse::<u64>()) else { return false };
    a > 0 && a % c == 0 && b == a + c - 1
}

fn range_of(l: &super::testserver::Logged) -> Option<u64> {
    l.headers.get("range")?.strip_prefix("bytes=")?.split('-').next()?.parse().ok()
}

fn sha(b: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(b))
}

fn assert_same_file(p: &std::path::Path, body: &Body) {
    let got = std::fs::read(p).unwrap();
    assert_eq!(got.len() as u64, body.len(), "size");
    assert_eq!(sha(&got), sha(&body.to_vec()), "sha256 of {}", p.display());
}

#[tokio::test]
async fn server_without_ranges_single_stream() {
    let body = pattern_body(3 * MIB + 7, 2);
    let s = Server::start(Cfg { body: body.clone(), ranges: false, etag: None, ..Default::default() }).await;
    let dir = temp_dir("norange");
    let progress = Progress::new();
    let p = download::run(&DownloadRequest::new(s.url("/x/plain.iso")), &opts(&dir, 8), &progress, &CancellationToken::new())
        .await
        .unwrap();
    assert_same_file(&p, &body);
    // The probe got the whole file; the first wave's 200s were dropped.
    let log = s.log.lock().clone();
    assert!(log.len() <= 8, "{} requests", log.len());
    assert!(log.iter().all(|l| l.headers.get("range").is_some_and(|r| is_probe_range(r) || is_spec_range(r))));
    assert!(!progress.resumable());
}

#[tokio::test]
async fn retries_cut_connections_and_503() {
    let body = pattern_body(6 * MIB, 3);
    let s = Server::start(Cfg { body: body.clone(), cut_next: 3, ..Default::default() }).await;
    let dir = temp_dir("retry");
    let p = fetch(&DownloadRequest::new(s.url("/r.bin")), &opts(&dir, 4)).await.unwrap();
    assert!(std::fs::read(&p).unwrap() == body.to_vec());

    s.set(|c| c.fail_next = Some((503, 2)));
    let p = fetch(&DownloadRequest::new(s.url("/r.bin")), &opts(&dir, 4)).await.unwrap();
    assert_eq!(p, dir.join("r (1).bin"));
    assert!(std::fs::read(&p).unwrap() == body.to_vec());

    s.set(|c| c.fail_next = Some((404, 1)));
    let e = fetch(&DownloadRequest::new(s.url("/r.bin")), &opts(&dir, 4)).await.unwrap_err();
    assert_eq!(e.to_string(), "server answered HTTP 404 (Not Found)");
}

async fn wait_for(m: &Arc<HttpManager>, id: &str, f: impl Fn(&HttpItem) -> bool, secs: u64) -> HttpItem {
    let t0 = std::time::Instant::now();
    loop {
        let it = m.item(id).unwrap();
        if f(&it) {
            return it;
        }
        assert!(t0.elapsed() < Duration::from_secs(secs), "timed out waiting: {:?} {:?}", it.status, it.error);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Download part way, shut the manager down (as on quit), then start a new
/// one from the saved queue. Returns (server, dir, sidecar at stop, final path).
async fn interrupted(change_file: bool) -> (Arc<Server>, std::path::PathBuf, Sidecar, std::path::PathBuf, Body) {
    let body = pattern_body(32 * MIB, 4);
    let s = Server::start(Cfg { body: body.clone(), per_conn_rate: Some(4 * MIB), ..Default::default() }).await;
    let root = temp_dir(if change_file { "etag" } else { "resume" });
    let mut cfg = HttpConfig::under(&root);
    cfg.connections = 4;
    let m = HttpManager::start(cfg.clone());
    let id = m.add(DownloadRequest::new(s.url("/big.bin"))).unwrap();
    wait_for(&m, &id, |i| i.downloaded >= 10 * MIB, 20).await;
    m.shutdown().await;
    let dir = root.join("downloads");
    let side = Sidecar::load(&dir.join("big.bin.part.torust")).expect("sidecar written");
    assert!(side.done_bytes() >= 10 * MIB, "sidecar has the progress");
    // Probe + first wave + the rest split in 4, back to back.
    assert!(side.segments.len() >= 4, "{:?}", side.segments);
    let mut segs = side.segments.clone();
    segs.sort_by_key(|g| g.start);
    assert_eq!(segs[0].start, 0);
    assert!(segs.windows(2).all(|w| w[0].end == w[1].start), "{segs:?}");
    assert_eq!(segs.last().unwrap().end, 32 * MIB);
    let saved: Vec<HttpItem> = serde_json::from_slice(&std::fs::read(&cfg.state_file).unwrap()).unwrap();
    assert_eq!(saved[0].status, HttpStatus::Running, "left running, comes back queued");

    let new_body = if change_file {
        let b = pattern_body(32 * MIB, 99);
        s.set(|c| {
            c.body = b.clone();
            c.etag = Some("\"v2\"".into());
        });
        b
    } else {
        body
    };
    s.set(|c| c.per_conn_rate = None);
    s.log.lock().clear();
    let m2 = HttpManager::start(cfg);
    let done = wait_for(&m2, &id, |i| matches!(i.status, HttpStatus::Completed | HttpStatus::Failed), 30).await;
    assert_eq!(done.status, HttpStatus::Completed, "{:?}", done.error);
    (s, dir, side, done.path.unwrap(), new_body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_after_interruption_from_sidecar() {
    let (s, dir, side, path, body) = interrupted(false).await;
    assert_eq!(path, dir.join("big.bin"));
    assert!(std::fs::read(&path).unwrap() == body.to_vec());
    // The second run asked for each unfinished segment from where it stopped.
    let starts = range_starts(&s);
    for seg in side.segments.iter().filter(|g| g.pos < g.end) {
        assert!(starts.contains(&seg.pos), "no request resumed at {} ({starts:?})", seg.pos);
    }
    assert!(!dir.join("big.bin.part.torust").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn etag_change_restarts_cleanly() {
    let (s, _dir, _side, path, body) = interrupted(true).await;
    assert!(std::fs::read(&path).unwrap() == body.to_vec(), "must be the new file, not a mix");
    let starts = range_starts(&s);
    assert!(starts.contains(&0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn if_range_200_mid_download_restarts() {
    // The probe sees v1; the file changes before the segment requests, so
    // they carry If-Range "v1" and get a 200 back.
    let body = pattern_body(8 * MIB, 5);
    let new = pattern_body(8 * MIB, 6);
    let s = Server::start(Cfg { body, change_after: Some((1, new.clone(), "\"v2\"".into())), ..Default::default() }).await;
    let dir = temp_dir("ifrange");
    let p = fetch(&DownloadRequest::new(s.url("/c.bin")), &opts(&dir, 4)).await.unwrap();
    assert!(std::fs::read(&p).unwrap() == new.to_vec(), "must be the new file, not v1 or a mix");
}

#[tokio::test]
async fn manager_pause_resume_cancel_remove() {
    let body = pattern_body(4 * MIB, 7);
    let s = Server::start(Cfg { body: body.clone(), per_conn_rate: Some(MIB), ..Default::default() }).await;
    let root = temp_dir("mgr");
    let mut cfg = HttpConfig::under(&root);
    cfg.max_downloads = 1;
    let m = HttpManager::start(cfg);
    let mut rx = m.subscribe();
    let a = m.add(DownloadRequest::new(s.url("/a.bin"))).unwrap();
    let b = m.add(DownloadRequest::new(s.url("/b.bin"))).unwrap();
    assert_eq!(m.item(&b).unwrap().status, HttpStatus::Queued, "max_downloads 1 queues the second");
    wait_for(&m, &a, |i| i.downloaded > 0, 10).await;
    assert!(m.pause(&a));
    wait_for(&m, &b, |i| i.status == HttpStatus::Running, 10).await;
    assert!(m.cancel(&b));
    assert_eq!(m.item(&b).unwrap().error.as_deref(), Some("cancelled"));
    s.set(|c| c.per_conn_rate = None);
    assert!(m.resume(&a));
    let it = wait_for(&m, &a, |i| i.status == HttpStatus::Completed, 20).await;
    assert!(std::fs::read(it.path.as_ref().unwrap()).unwrap() == body.to_vec());
    assert!(m.remove(&a, true));
    assert!(!it.path.unwrap().exists());
    assert!(m.item(&a).is_none());
    let mut seen = vec![];
    while let Ok(e) = rx.try_recv() {
        seen.push(match e {
            HttpEvent::Added { .. } => "added",
            HttpEvent::Progress { .. } => continue,
            HttpEvent::Completed { .. } => "completed",
            HttpEvent::Failed { .. } => "failed",
            HttpEvent::Paused { .. } => "paused",
            HttpEvent::Resumed { .. } => "resumed",
            HttpEvent::Removed { .. } => "removed",
        });
    }
    assert_eq!(seen, ["added", "added", "paused", "failed", "resumed", "completed", "removed"]);
    // b's partial data is gone.
    let left: Vec<_> = std::fs::read_dir(root.join("downloads")).unwrap().filter_map(|e| e.ok()).collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test]
async fn checksum_from_fragment() {
    use sha2::Digest;
    let body = pattern_body(MIB + 3, 8);
    let s = Server::start(Cfg { body: body.clone(), ..Default::default() }).await;
    let dir = temp_dir("sha");
    let good = hex::encode(sha2::Sha256::digest(body.to_vec()));
    let p = fetch(&DownloadRequest::new(format!("{}#sha256={good}", s.url("/s.bin"))), &opts(&dir, 2)).await.unwrap();
    assert!(p.exists());
    let mut req = DownloadRequest::new(s.url("/s.bin"));
    req.sha256 = Some("0".repeat(64));
    let e = fetch(&req, &opts(&dir, 2)).await.unwrap_err();
    assert!(matches!(e, DlError::Checksum { .. }), "{e}");
    assert!(!dir.join("s (1).bin.part").exists());
}

#[tokio::test]
async fn content_disposition_names_the_file() {
    let body = pattern_body(1000, 9);
    let s = Server::start(Cfg {
        body,
        disposition: Some("attachment; filename=\"fallback.txt\"; filename*=UTF-8''%E2%82%AC%20rates%20%C3%A9t%C3%A9.pdf".into()),
        ..Default::default()
    })
    .await;
    let dir = temp_dir("cd");
    let p = fetch(&DownloadRequest::new(s.url("/download?id=3")), &opts(&dir, 8)).await.unwrap();
    assert_eq!(p, dir.join("€ rates été.pdf"));
    // The browser's own name wins, sanitized.
    let mut req = DownloadRequest::new(s.url("/download?id=3"));
    req.filename = Some("../../etc/passwd".into());
    let p = fetch(&req, &opts(&dir, 8)).await.unwrap();
    assert_eq!(p, dir.join("passwd"));
}

#[test]
fn content_disposition_parsing() {
    let p = |s: &str| names::parse_content_disposition(s.as_bytes());
    assert_eq!(p("attachment; filename=\"a b.zip\""), Some("a b.zip".into()));
    assert_eq!(p("attachment; filename=plain.txt"), Some("plain.txt".into()));
    assert_eq!(p("attachment; filename=\"semi;colon \\\"q\\\".txt\""), Some("semi;colon \"q\".txt".into()));
    assert_eq!(p("attachment; filename*=UTF-8''na%C3%AFve%20file.txt; filename=\"naive.txt\""), Some("naïve file.txt".into()));
    assert_eq!(p("attachment; filename*=iso-8859-1'en'%A3%20rates.txt"), Some("£ rates.txt".into()));
    assert_eq!(p("INLINE; FILENAME= \"up.png\""), Some("up.png".into()));
    assert_eq!(p("attachment"), None);
    assert_eq!(p("attachment; filename=\"%E6%96%87.txt\""), Some("文.txt".into()));
    // Raw UTF-8 bytes.
    assert_eq!(names::parse_content_disposition("attachment; filename=\"日本.txt\"".as_bytes()), Some("日本.txt".into()));
    // Raw Latin-1 bytes.
    assert_eq!(names::parse_content_disposition(b"attachment; filename=\"caf\xe9.txt\""), Some("café.txt".into()));
}

#[test]
fn filename_sanitizing() {
    use names::sanitize_filename as s;
    assert_eq!(s("../../etc/passwd"), "passwd");
    assert_eq!(s("..\\..\\win.ini"), "win.ini");
    assert_eq!(s("C:evil.exe"), "evil.exe");
    assert_eq!(s(".."), "download");
    assert_eq!(s(""), "download");
    assert_eq!(s("a<b>c:d\"e|f?g*h.txt"), "abcdefgh.txt");
    assert_eq!(s("bell\u{7}\u{0}name.txt"), "bellname.txt");
    assert_eq!(s("CON"), "_CON");
    assert_eq!(s("nul.txt"), "_nul.txt");
    assert_eq!(s("com1.tar.gz"), "_com1.tar.gz");
    assert_eq!(s("trailing... "), "trailing");
    assert_eq!(s(".hidden"), "hidden");
    let long = format!("{}.mkv", "é".repeat(300));
    let out = s(&long);
    assert!(out.len() <= names::MAX_NAME_BYTES && out.ends_with(".mkv"));
    assert_eq!(names::choose_name(None, None, Some(&url::Url::parse("https://h/a/My%20File").unwrap()), Some("application/pdf")), "My File.pdf");
    assert_eq!(names::choose_name(None, None, Some(&url::Url::parse("https://host.example/").unwrap()), None), "host.example");
    assert!(names::safe_join(std::path::Path::new("/d"), "../x").is_err());
}

#[test]
fn filename_collisions() {
    let dir = temp_dir("collide");
    std::fs::write(dir.join("a.tar.gz"), b"x").unwrap();
    std::fs::write(dir.join("a (1).tar.gz.part"), b"x").unwrap();
    assert_eq!(names::unique_name(&dir, "a.tar.gz", |_| false), "a (2).tar.gz");
    assert_eq!(names::numbered("README", 3), "README (3)");
    // finalize_rename never replaces a file.
    std::fs::write(dir.join("f.bin"), b"old").unwrap();
    std::fs::write(dir.join("f.bin.part"), b"new").unwrap();
    let p = names::finalize_rename(&dir.join("f.bin.part"), &dir, "f.bin").unwrap();
    assert_eq!(p, dir.join("f (1).bin"));
    assert_eq!(std::fs::read(dir.join("f.bin")).unwrap(), b"old");
    assert_eq!(std::fs::read(&p).unwrap(), b"new");
}

#[tokio::test]
async fn same_name_downloads_do_not_collide() {
    let body = pattern_body(2 * MIB, 10);
    let s = Server::start(Cfg { body: body.clone(), ..Default::default() }).await;
    let dir = temp_dir("twice");
    let (ra, rb, o) = (DownloadRequest::new(s.url("/same.bin")), DownloadRequest::new(s.url("/x/same.bin")), opts(&dir, 2));
    let (a, b) = tokio::join!(fetch(&ra, &o), fetch(&rb, &o));
    let mut names: Vec<_> = [a.unwrap(), b.unwrap()].iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["same (1).bin", "same.bin"]);
}

#[tokio::test]
async fn redirect_cookie_scoping() {
    let body = pattern_body(1000, 11);
    let s = Server::start(Cfg { body, ..Default::default() }).await;
    let port = s.port;
    s.set(|c| {
        c.redirects.insert("/same".into(), "/final-same".into());
        c.redirects.insert("/cross".into(), format!("http://localhost:{port}/final-cross"));
    });
    let dir = temp_dir("cookies");
    let mk = |path: &str| {
        let mut r = DownloadRequest::new(s.url(path));
        r.cookies = Some("sid=SECRET".into());
        r.referrer = Some("http://127.0.0.1/page".into());
        r.user_agent = Some("BrowserUA/1".into());
        r
    };
    fetch(&mk("/same"), &opts(&dir, 1)).await.unwrap();
    fetch(&mk("/cross"), &opts(&dir, 1)).await.unwrap();
    let log = s.log.lock().clone();
    let get = |p: &str| log.iter().filter(|l| l.path == p).cloned().collect::<Vec<_>>();
    for l in get("/same").iter().chain(get("/final-same").iter()).chain(get("/cross").iter()) {
        assert_eq!(l.headers.get("cookie").map(String::as_str), Some("sid=SECRET"), "{}", l.path);
        assert_eq!(l.headers.get("user-agent").map(String::as_str), Some("BrowserUA/1"));
        assert!(l.headers.contains_key("referer"));
    }
    let cross = get("/final-cross");
    assert!(!cross.is_empty());
    for l in cross {
        assert!(l.host.as_deref().unwrap().starts_with("localhost"));
        assert!(!l.headers.contains_key("cookie"), "cookie leaked across sites");
        assert!(!l.headers.contains_key("referer"));
        assert_ne!(l.headers.get("user-agent").map(String::as_str), Some("BrowserUA/1"));
    }
    // Debug output never shows cookies.
    assert!(!format!("{:?}", mk("/x")).contains("SECRET"));
}

#[test]
fn site_rules() {
    use scope::{registrable_domain as rd, same_site};
    assert_eq!(rd("dl.cdn.example.com"), "example.com");
    assert_eq!(rd("a.b.example.co.uk"), "example.co.uk");
    assert_eq!(rd("user.github.io"), "user.github.io");
    assert_eq!(rd("127.0.0.1"), "127.0.0.1");
    let u = |s: &str| url::Url::parse(s).unwrap();
    assert!(same_site(&u("https://www.example.com/a"), &u("https://dl.example.com/b")));
    assert!(!same_site(&u("https://example.com/a"), &u("https://example.net/b")));
    assert!(!same_site(&u("https://a.github.io/"), &u("https://b.github.io/")));
    assert!(!same_site(&u("https://www.example.com/"), &u("http://dl.example.com/")));
    // Same host, https -> http: nothing goes out in cleartext.
    assert!(!same_site(&u("https://files.example.com/x"), &u("http://files.example.com/x")));
    assert!(!scope::same_host(&u("https://files.example.com/x"), &u("http://files.example.com/x")));
    // Private suffixes from the full PSL are separate sites.
    assert!(!same_site(&u("https://victim.duckdns.org/"), &u("https://attacker.duckdns.org/")));
    assert!(!same_site(&u("https://a.r2.dev/"), &u("https://b.r2.dev/")));
    assert_ne!(rd("a.s3.us-east-1.amazonaws.com"), rd("b.s3.us-east-1.amazonaws.com"));
    // Cookies stay on the exact host, not sibling subdomains.
    assert!(scope::same_host(&u("https://dl.example.com/a"), &u("https://DL.example.com/b")));
    assert!(!scope::same_host(&u("https://www.example.com/"), &u("https://dl.example.com/")));
}

#[test]
fn ranges_and_segments() {
    use download::{parse_content_range as cr, pick_steal, plan_segments};
    assert_eq!(cr("bytes 0-99/100"), Some((0, 99, Some(100))));
    assert_eq!(cr("bytes 5-9/*"), Some((5, 9, None)));
    assert_eq!(cr("bytes 0-100/100"), None);
    assert_eq!(cr("bytes 9-5/100"), None);
    assert_eq!(cr("items 0-1/2"), None);
    assert_eq!(plan_segments(0, 8), vec![]);
    assert_eq!(plan_segments(MIB / 2, 8), vec![(0, MIB / 2)]);
    let p = plan_segments(10 * MIB + 1, 8);
    assert_eq!(p.len(), 8);
    assert_eq!(p.last().unwrap().1, 10 * MIB + 1);
    assert!(p.windows(2).all(|w| w[0].1 == w[1].0));
    assert_eq!(plan_segments(3 * MIB, 8).len(), 3);
    assert_eq!(pick_steal(&[(0, MIB), (5 * MIB, 9 * MIB)]), Some((1, 7 * MIB)));
    assert_eq!(pick_steal(&[(0, 2 * download::MIN_STEAL - 1)]), None);
    // Timed: a slow owner keeps little, a new connection's dead time counts.
    use download::pick_steal_timed as pst;
    let mb = MIB as f64;
    assert_eq!(pst(&[(0, 10 * MIB, mb)], mb, 0.0), Some((0, 5 * MIB)));
    let (_, keep) = pst(&[(0, 10 * MIB, mb / 4.0)], mb, 0.0).unwrap();
    assert_eq!(keep, 2 * MIB);
    let (_, keep) = pst(&[(0, 10 * MIB, mb)], mb, 2.0).unwrap();
    assert_eq!(keep, 6 * MIB, "the owner keeps what it moves while the new one starts");
    assert_eq!(pst(&[(0, 2 * MIB, mb)], mb, 2.0), None, "nothing saved");
    assert_eq!(pst(&[(0, MIB / 2, mb)], mb, 0.0), None, "under 0.75 s left");
    assert_eq!(download::parse_retry_after("7"), Some(Duration::from_secs(7)));
    assert_eq!(limiter::parse_rate("5MB"), Some(5 * MIB));
    assert_eq!(limiter::parse_rate("off"), None);
}

#[tokio::test]
async fn speed_limit_caps_rate() {
    let body = pattern_body(2 * MIB, 12);
    let s = Server::start(Cfg { body, ..Default::default() }).await;
    let dir = temp_dir("limit");
    let mut o = opts(&dir, 4);
    o.limiter = Arc::new(limiter::Limiter::new(Some(2 * MIB)));
    let t0 = std::time::Instant::now();
    fetch(&DownloadRequest::new(s.url("/l.bin")), &o).await.unwrap();
    assert!(t0.elapsed() >= Duration::from_millis(700), "{:?}", t0.elapsed());
}

#[test]
fn native_messaging_framing_round_trip() {
    let msgs = [r#"{"v":1,"type":"ping"}"#.to_string(), format!(r#"{{"x":"{}"}}"#, "é".repeat(5000))];
    let mut wire = Vec::new();
    for m in &msgs {
        native::write_frame(&mut wire, m.as_bytes()).unwrap();
    }
    assert_eq!(&wire[..4], &(msgs[0].len() as u32).to_ne_bytes());
    let mut r = std::io::Cursor::new(wire);
    for m in &msgs {
        assert_eq!(native::read_frame(&mut r).unwrap().unwrap(), m.as_bytes());
    }
    assert!(native::read_frame(&mut r).unwrap().is_none());
    // Oversized length is refused before allocating.
    let mut big = std::io::Cursor::new((u32::MAX).to_ne_bytes().to_vec());
    assert!(native::read_frame(&mut big).is_err());
}

#[test]
fn native_host_messages() {
    let dir = temp_dir("native");
    let launched = std::sync::atomic::AtomicUsize::new(0);
    let launch = || {
        launched.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        false
    };
    let h = |s: &str| native::handle_message(s.as_bytes(), &dir, &launch);
    let pong = h(r#"{"v":1,"type":"ping"}"#);
    assert_eq!(pong["ok"], true);
    assert_eq!(pong["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(pong["app_running"], false);
    let dl = r#"{"v":1,"type":"download","url":"https://example.com/a.zip","filename":"../a.zip","cookies":"k=v","size":12,"source":"chrome"}"#;
    // No app and none could be started: refused and taken back, so the
    // browser keeps its own download.
    let no_app = h(dl);
    assert_eq!(no_app["ok"], false, "{no_app}");
    assert_eq!(launched.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(inbox::drain_in(&dir).is_empty(), "refused request left in the inbox");
    // A started app that never shows up: refused too.
    let r = native::handle_message_wait(dl.as_bytes(), &dir, &|| true, Duration::from_millis(200));
    assert_eq!(r["ok"], false, "{r}");
    assert!(inbox::drain_in(&dir).is_empty());
    // An app is draining the inbox.
    std::fs::write(dir.join(".app-alive"), "1").unwrap();
    let ok = h(dl);
    assert_eq!(ok["ok"], true, "{ok}");
    let id = ok["id"].as_str().unwrap().to_string();
    assert_eq!(launched.load(std::sync::atomic::Ordering::SeqCst), 1);
    for bad in [
        r#"{"v":1,"type":"download","url":"javascript:alert(1)"}"#,
        r#"{"v":1,"type":"download","url":"file:///etc/passwd"}"#,
        r#"{"v":1,"type":"download","url":"data:text/plain,hi"}"#,
        r#"{"v":1,"type":"download","url":"ftp://x/y"}"#,
        r#"{"v":1,"type":"download"}"#,
        r#"{"v":1,"type":"exec","cmd":"rm"}"#,
        r#"{"v":2,"type":"ping"}"#,
        r#"[1,2]"#,
    ] {
        let r = h(bad);
        assert_eq!(r["ok"], false, "{bad}");
        assert!(r["error"].as_str().is_some_and(|e| !e.is_empty()));
    }
    let long = format!(r#"{{"v":1,"type":"download","url":"https://e.com/{}"}}"#, "a".repeat(9000));
    assert_eq!(h(&long)["ok"], false);
    let got = inbox::drain_in(&dir);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id.as_deref(), Some(id.as_str()));
    assert_eq!(got[0].filename.as_deref(), Some("a.zip"));
    assert_eq!(got[0].cookies.as_deref(), Some("k=v"));
    assert_eq!(got[0].size, Some(12));
    assert!(!got[0].private);

    // The browser's id is kept, a waiting request can be withdrawn once, and
    // the private flag comes through.
    let r = h(r#"{"v":1,"type":"download","id":"rq-1","url":"https://example.com/b.zip","private":true}"#);
    assert_eq!(r["id"], "rq-1");
    assert_eq!(h(r#"{"v":1,"type":"withdraw","id":"rq-1"}"#)["withdrawn"], true);
    assert_eq!(h(r#"{"v":1,"type":"withdraw","id":"rq-1"}"#)["withdrawn"], false);
    assert!(inbox::drain_in(&dir).is_empty());
    h(r#"{"v":1,"type":"download","id":"rq-2","url":"https://example.com/c.zip","private":true}"#);
    let got = inbox::drain_in(&dir);
    assert!(got[0].private);
    // Already claimed by the app: not withdrawn.
    assert_eq!(h(r#"{"v":1,"type":"withdraw","id":"rq-2"}"#)["withdrawn"], false);
    assert_eq!(h(r#"{"v":1,"type":"download","url":"https://e.com/x","private":"yes"}"#)["ok"], false);

    // Extension magnets are queued for the app's torrent side (cookies and
    // file names are dropped); a magnet without a valid hash is refused.
    let m = r#"{"v":1,"type":"download","id":"mg-1","url":"magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x","cookies":"k=v","filename":"evil","source":"chrome"}"#;
    assert_eq!(h(m)["ok"], true);
    let got = inbox::drain_in(&dir);
    assert_eq!(got.len(), 1);
    assert!(native::is_magnet(&got[0].url));
    assert_eq!((got[0].cookies.as_deref(), got[0].filename.as_deref(), got[0].source.as_deref()), (None, None, Some("chrome")));
    assert_eq!(h(r#"{"v":1,"type":"download","url":"magnet:?xt=urn:btih:nothex"}"#)["ok"], false);
    assert!(!native::is_magnet("https://e.com/magnet:"));
}

#[test]
fn native_host_download_many() {
    let dir = temp_dir("native-many");
    let launched = std::sync::atomic::AtomicUsize::new(0);
    let launch = || {
        launched.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        false
    };
    let h = |s: &str| native::handle_message(s.as_bytes(), &dir, &launch);
    let batch = r#"{"v":1,"type":"download_many","items":[
        {"v":1,"type":"download","id":"m-1","url":"https://example.com/1.zip"},
        {"v":1,"type":"download","url":"javascript:alert(1)"},
        {"v":1,"type":"download","id":"m-3","url":"https://example.com/3.zip"}
    ]}"#;
    // No app: one launch attempt for the whole batch, every queued item
    // taken back, the bad one refused on its own.
    let r = h(batch);
    assert_eq!(r["ok"], true, "{r}");
    let res = r["results"].as_array().unwrap();
    assert_eq!(res.len(), 3);
    assert!(res.iter().all(|x| x["ok"] == false), "{r}");
    assert_eq!(launched.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(inbox::drain_in(&dir).is_empty());
    // An app is draining: results in order, the valid ones queued.
    std::fs::write(dir.join(".app-alive"), "1").unwrap();
    let r = h(batch);
    let res = r["results"].as_array().unwrap();
    assert_eq!((res[0]["ok"].clone(), res[0]["id"].clone()), (serde_json::json!(true), serde_json::json!("m-1")));
    assert_eq!(res[1]["ok"], false);
    assert!(res[1]["error"].as_str().is_some_and(|e| !e.is_empty()));
    assert_eq!(res[2]["id"], "m-3");
    let mut got: Vec<_> = inbox::drain_in(&dir).into_iter().filter_map(|r| r.id).collect();
    got.sort();
    assert_eq!(got, ["m-1", "m-3"]);
    assert_eq!(launched.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(h(r#"{"v":1,"type":"download_many"}"#)["ok"], false);
    let too_many = format!(r#"{{"v":1,"type":"download_many","items":[{}]}}"#, vec!["{}"; native::MAX_BATCH + 1].join(","));
    assert_eq!(h(&too_many)["ok"], false);
    assert!(inbox::drain_in(&dir).is_empty());
}

#[test]
fn native_host_args() {
    let a = |v: &[&str]| native::is_host_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert!(a(&["native-host"]));
    assert!(a(&["chrome-extension://pifnkoklaalmjkpehgeiggnbnchbjhjm/", "--parent-window=0"]));
    assert!(a(&[r"C:\x\dev.mhdibrahimcn.torust.json", FIREFOX_EXTENSION_ID]));
    assert!(!a(&[]));
    assert!(!a(&["config.json"]));
    assert!(!a(&["a.json", "someone@else"]));
    assert!(!a(&["magnet:?xt=urn:btih:abc"]));
}

#[test]
fn inbox_push_drain_atomic() {
    let dir = temp_dir("inbox");
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let drainers: Vec<_> = (0..3)
        .map(|_| {
            let (d, stop) = (dir.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut got = vec![];
                loop {
                    let done = stop.load(std::sync::atomic::Ordering::SeqCst);
                    got.extend(inbox::drain_in(&d));
                    if done {
                        return got;
                    }
                }
            })
        })
        .collect();
    let pushers: Vec<_> = (0..4)
        .map(|t| {
            let d = dir.clone();
            std::thread::spawn(move || {
                for i in 0..50 {
                    let mut r = DownloadRequest::new(format!("https://example.com/{t}/{i}"));
                    r.cookies = Some("x".repeat(2000));
                    inbox::push_in(&d, &r).unwrap();
                }
            })
        })
        .collect();
    for p in pushers {
        p.join().unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut all: Vec<String> = drainers.into_iter().flat_map(|d| d.join().unwrap()).map(|r| r.url).collect();
    all.extend(inbox::drain_in(&dir).into_iter().map(|r| r.url));
    let n = all.len();
    all.sort();
    all.dedup();
    assert_eq!(n, 200, "every request exactly once");
    assert_eq!(all.len(), 200);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no temp or claim files left");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let f = inbox::push_in(&dir, &DownloadRequest::new("https://e.com/")).unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[tokio::test]
async fn inbox_watch_feeds_requests() {
    let dir = temp_dir("watch");
    let mut rx = inbox::watch_in(dir.clone());
    inbox::push_in(&dir, &DownloadRequest::new("https://example.com/w")).unwrap();
    let c = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    assert_eq!(c.request.url, "https://example.com/w");
    assert!(inbox::app_running_in(&dir));
    // The claim file stays until the request is safely queued.
    let claims = || std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".claim-")).count();
    assert_eq!(claims(), 1);
    c.done();
    assert_eq!(claims(), 0);
}

#[tokio::test]
async fn inbox_watch_takes_a_burst_once_each() {
    let dir = temp_dir("watch-burst");
    let mut rx = inbox::watch_in(dir.clone());
    inbox::push_in(&dir, &DownloadRequest::new("https://example.com/first")).unwrap();
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap().done();
    let d = dir.clone();
    std::thread::spawn(move || {
        for i in 0..50 {
            inbox::push_in(&d, &DownloadRequest::new(format!("https://example.com/{i}"))).unwrap();
        }
    });
    let mut got = Vec::new();
    while got.len() < 50 {
        let c = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
        got.push(c.request.url.clone());
        c.done();
    }
    got.sort();
    got.dedup();
    assert_eq!(got.len(), 50, "every request exactly once");
}

#[tokio::test]
async fn inbox_magnets_stay_until_the_app_takes_them() {
    let root = temp_dir("inbox-magnet");
    let dir = root.join("inbox");
    let m = HttpManager::start(HttpConfig::under(&root));
    let (tx, mut got) = tokio::sync::mpsc::unbounded_channel();
    m.feed_from(inbox::watch_in(dir.clone()), move |c| {
        let _ = tx.send(c);
    });
    let magnet = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567";
    inbox::push_in(&dir, &DownloadRequest::new(magnet)).unwrap();
    let c = tokio::time::timeout(Duration::from_secs(5), got.recv()).await.unwrap().unwrap();
    assert_eq!(c.request.url, magnet);
    assert!(m.items().is_empty(), "a magnet is not an HTTP download");
    let files = || std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".claim-")).count();
    // not taken yet (the app dropped it or quit): the claim file stays and
    // is read again once stale
    assert_eq!(files(), 1);
    drop(c);
    assert_eq!(files(), 1);
    inbox::push_in(&dir, &DownloadRequest::new(magnet)).unwrap();
    let c = tokio::time::timeout(Duration::from_secs(5), got.recv()).await.unwrap().unwrap();
    assert_eq!(files(), 2);
    c.done();
    assert_eq!(files(), 1, "only the taken one is gone");
    m.shutdown().await;
}

#[test]
fn browser_manifests() {
    let id = browser::extension_id_from_key(browser::EXTENSION_PUBLIC_KEY).unwrap();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|b| (b'a'..=b'p').contains(&b)));
    let launcher = std::path::Path::new("/opt/torust-native-host");
    let c = browser::manifest_json(browser::Browser::Chrome, launcher, &id);
    assert_eq!(c["name"], NATIVE_HOST_NAME);
    assert_eq!(c["type"], "stdio");
    assert_eq!(c["allowed_origins"][0], format!("chrome-extension://{id}/"));
    let f = browser::manifest_json(browser::Browser::Firefox, launcher, &id);
    assert_eq!(f["allowed_extensions"][0], FIREFOX_EXTENSION_ID);
    assert!(f.get("allowed_origins").is_none());
    // The pinned key is the extension's: same id as packaging/browser/EXTENSION_ID.
    assert_eq!(id, browser::EXTENSION_ID);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(m) = crate::config::read_json::<serde_json::Value>(&root.join("extension/chrome/manifest.json")) {
        assert_eq!(m["key"].as_str(), Some(browser::EXTENSION_PUBLIC_KEY), "engine key differs from the extension manifest");
    }
    if let Ok(pinned) = std::fs::read_to_string(root.join("packaging/browser/EXTENSION_ID")) {
        assert_eq!(pinned.trim(), browser::EXTENSION_ID);
    }
}

/// cargo test --release -p torust bench_512mb -- --ignored --nocapture
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore]
async fn bench_512mb() {
    let len = 512 * MIB;
    for (label, rate) in [("unthrottled", None), ("25 MB/s per connection", Some(25 * MIB))] {
        let s = Server::start(Cfg { body: pattern_body(len, 13), per_conn_rate: rate, ..Default::default() }).await;
        for conns in [1usize, 8] {
            let dir = temp_dir("bench");
            let t0 = std::time::Instant::now();
            let p = fetch(&DownloadRequest::new(s.url("/bench.bin")), &opts(&dir, conns)).await.unwrap();
            let secs = t0.elapsed().as_secs_f64();
            assert_eq!(std::fs::metadata(&p).unwrap().len(), len);
            println!("bench {label}: {conns} connection(s): {:.0} MB/s ({secs:.2} s)", len as f64 / MIB as f64 / secs);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Start a slow download, cancel it once `at` bytes are in. Returns the progress.
async fn run_until(req: &DownloadRequest, o: &DownloadOptions, at: u64) -> (Result<std::path::PathBuf, DlError>, Arc<Progress>) {
    let progress = Progress::new();
    let cancel = CancellationToken::new();
    let (p2, c2) = (progress.clone(), cancel.clone());
    tokio::spawn(async move {
        while p2.downloaded() < at {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        c2.cancel();
    });
    let r = download::run(req, o, &progress, &cancel).await;
    (r, progress)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn numbered_partial_is_taken_over() {
    let body = pattern_body(8 * MIB, 20);
    let s = Server::start(Cfg { body: body.clone(), per_conn_rate: Some(2 * MIB), ..Default::default() }).await;
    let dir = temp_dir("takeover");
    std::fs::write(dir.join("t.bin"), b"someone else's").unwrap();
    let req = DownloadRequest::new(s.url("/t.bin"));
    let (r, _) = run_until(&req, &opts(&dir, 2), 2 * MIB).await;
    assert!(matches!(r, Err(DlError::Cancelled)), "{r:?}");
    assert!(dir.join("t (1).bin.part").exists());
    s.set(|c| c.per_conn_rate = None);
    s.log.lock().clear();
    let p = fetch(&req, &opts(&dir, 2)).await.unwrap();
    assert_eq!(p, dir.join("t (1).bin"), "resumed under its numbered name");
    assert!(std::fs::read(&p).unwrap() == body.to_vec());
    assert!(!dir.join("t (2).bin").exists() && !dir.join("t (2).bin.part").exists());
    assert_eq!(range_starts(&s).iter().filter(|x| **x == 0).count(), 1, "only the probe starts at 0");
}

#[test]
fn speed_meter_ignores_resumed_bytes() {
    let p = Progress::new();
    let mut m = download::SpeedMeter::default();
    assert_eq!(m.sample_progress(&p), 0);
    // Resume loads 3 GB of saved progress at once.
    p.set_downloaded(3 << 30);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(m.sample_progress(&p), 0, "loaded bytes are not speed");
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(m.sample_progress(&p), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expired_signed_url_is_re_resolved() {
    let body = pattern_body(8 * MIB, 21);
    let s = Server::start(Cfg { body: body.clone(), signed_redirects: true, ..Default::default() }).await;
    s.set(|c| {
        c.redirects.insert("/dl".into(), "/blob".into());
    });
    let dir = temp_dir("signed");
    let p = fetch(&DownloadRequest::new(s.url("/dl")), &opts(&dir, 4)).await.unwrap();
    assert!(std::fs::read(&p).unwrap() == body.to_vec());
    let origin_hits = s.log.lock().iter().filter(|l| l.path == "/dl").count();
    assert!(origin_hits >= 2, "segments went back through the origin ({origin_hits})");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unstable_etag_same_size_falls_back_to_one_stream() {
    let body = pattern_body(4 * MIB, 22);
    let s = Server::start(Cfg { body: body.clone(), etag_per_request: true, ..Default::default() }).await;
    let dir = temp_dir("lbetag");
    let progress = Progress::new();
    let p = download::run(&DownloadRequest::new(s.url("/m.bin")), &opts(&dir, 4), &progress, &CancellationToken::new()).await.unwrap();
    assert!(std::fs::read(&p).unwrap() == body.to_vec());
    assert!(!progress.resumable());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_validator_never_resumes() {
    let body = pattern_body(8 * MIB, 23);
    let s = Server::start(Cfg { body, etag: None, per_conn_rate: Some(2 * MIB), ..Default::default() }).await;
    let dir = temp_dir("novalid");
    let req = DownloadRequest::new(s.url("/n.bin"));
    let (r, progress) = run_until(&req, &opts(&dir, 2), 2 * MIB).await;
    assert!(matches!(r, Err(DlError::Cancelled)));
    assert!(!progress.resumable(), "no validator: not resumable");
    // Replaced by another file of the same size.
    let new = pattern_body(8 * MIB, 24);
    s.set(|c| {
        c.body = new.clone();
        c.per_conn_rate = None;
    });
    let p = fetch(&req, &opts(&dir, 2)).await.unwrap();
    assert_eq!(p, dir.join("n.bin"));
    assert!(std::fs::read(&p).unwrap() == new.to_vec(), "old and new bytes mixed");
}

#[tokio::test]
async fn fixed_name_never_takes_foreign_partial() {
    let body = pattern_body(2 * MIB, 25);
    let s = Server::start(Cfg { body: body.clone(), ..Default::default() }).await;
    let dir = temp_dir("fixed");
    std::fs::write(dir.join("x.bin.part"), vec![7u8; 100]).unwrap();
    let foreign = Sidecar {
        v: 1,
        url: "https://other.example/a".into(),
        final_url: "https://other.example/a".into(),
        etag: None,
        last_modified: None,
        size: Some(100),
        ranges: true,
        segments: vec![],
    };
    std::fs::write(dir.join("x.bin.part.torust"), serde_json::to_vec(&foreign).unwrap()).unwrap();
    let mut o = opts(&dir, 2);
    o.name = Some("x.bin".into());
    let e = fetch(&DownloadRequest::new(s.url("/x.bin")), &o).await.unwrap_err();
    assert!(e.to_string().contains("another download"), "{e}");
    assert_eq!(std::fs::read(dir.join("x.bin.part")).unwrap(), vec![7u8; 100], "foreign .part untouched");

    // Same URL but the .part is locked by another process: refused too.
    let url = s.url("/x.bin");
    let mine = Sidecar { url: url.clone(), final_url: url.clone(), ..foreign };
    std::fs::write(dir.join("x.bin.part.torust"), serde_json::to_vec(&mine).unwrap()).unwrap();
    let held = std::fs::OpenOptions::new().write(true).open(dir.join("x.bin.part")).unwrap();
    held.try_lock().unwrap();
    let e = fetch(&DownloadRequest::new(url), &o).await.unwrap_err();
    assert!(e.to_string().contains("in use"), "{e}");
    assert_eq!(std::fs::read(dir.join("x.bin.part")).unwrap(), vec![7u8; 100]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retries_come_back_after_progress() {
    // Six cuts, a budget of two: fine, since all but the last made progress.
    let body = pattern_body(32 * MIB, 26);
    let s = Server::start(Cfg { body: body.clone(), cut_next: 6, ..Default::default() }).await;
    let dir = temp_dir("refill");
    let mut o = opts(&dir, 1);
    o.max_retries = 2;
    let p = fetch(&DownloadRequest::new(s.url("/long.bin")), &o).await.unwrap();
    assert!(std::fs::read(&p).unwrap() == body.to_vec());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_is_never_downgraded_to_pause() {
    let body = pattern_body(8 * MIB, 27);
    let s = Server::start(Cfg { body, per_conn_rate: Some(MIB), ..Default::default() }).await;
    let root = temp_dir("sticky");
    let m = HttpManager::start(HttpConfig::under(&root));
    let id = m.add(DownloadRequest::new(s.url("/s.bin"))).unwrap();
    wait_for(&m, &id, |i| i.downloaded > 0 && i.name.is_some(), 10).await;
    assert!(m.cancel(&id));
    assert!(m.retry(&id));
    assert!(m.pause(&id));
    let dir = root.join("downloads");
    let t0 = std::time::Instant::now();
    loop {
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        if left.is_empty() {
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(5), "cancelled data kept: {left:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let it = m.item(&id).unwrap();
    assert_eq!(it.status, HttpStatus::Paused);
    assert_eq!(it.downloaded, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_cookies_stay_off_disk() {
    let body = pattern_body(2 * MIB, 28);
    let s = Server::start(Cfg { body, per_conn_rate: Some(2 * MIB), ..Default::default() }).await;
    let root = temp_dir("private");
    let cfg = HttpConfig::under(&root);
    let m = HttpManager::start(cfg.clone());
    let mut req = DownloadRequest::new(s.url("/p.bin"));
    req.cookies = Some("sid=PRIVATE".into());
    req.private = true;
    let a = m.add(req).unwrap();
    let mut req = DownloadRequest::new(s.url("/q.bin"));
    req.cookies = Some("sid=NORMAL".into());
    let b = m.add(req).unwrap();
    let saved = std::fs::read_to_string(&cfg.state_file).unwrap();
    assert!(!saved.contains("PRIVATE"), "private cookies saved");
    assert!(saved.contains("NORMAL"), "a normal download keeps its cookies for a restart");
    assert_eq!(m.item(&a).unwrap().request.cookies.as_deref(), Some("sid=PRIVATE"), "still used in memory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&cfg.state_file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    for id in [&a, &b] {
        let it = wait_for(&m, id, |i| i.status == HttpStatus::Completed, 20).await;
        assert!(it.request.cookies.is_none(), "finished items drop the session");
    }
    m.shutdown().await;
    let saved = std::fs::read_to_string(&cfg.state_file).unwrap();
    assert!(!saved.contains("sid="), "{saved}");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn browser_downloads_are_quarantined() {
    let body = pattern_body(1000, 29);
    let s = Server::start(Cfg { body, ..Default::default() }).await;
    let dir = temp_dir("quarantine");
    let xattr = |p: &std::path::Path| {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
        let mut buf = [0u8; 256];
        // SAFETY: valid C strings and buffer.
        let n = unsafe { libc::getxattr(c.as_ptr(), c"com.apple.quarantine".as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0) };
        (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
    };
    let mut req = DownloadRequest::new(s.url("/payload.dmg"));
    req.source = Some("chrome".into());
    let p = fetch(&req, &opts(&dir, 1)).await.unwrap();
    let q = xattr(&p).expect("quarantine flag set");
    assert!(q.starts_with("0083;") && q.contains(";torust;"), "{q}");
    req.source = Some("cli".into());
    let p = fetch(&req, &opts(&dir, 1)).await.unwrap();
    assert!(xattr(&p).is_none(), "cli downloads are the user's own");
}

// --- zero-RTT start ----------------------------------------------------------

/// True when some validated (If-Range) request asked for chunk i of the
/// first wave, i.e. the speculative answer for it was not used.
fn refetched(s: &Server, i: u64) -> bool {
    s.log.lock().iter().any(|l| l.headers.contains_key("if-range") && range_of(l) == Some(i * download::SPEC_CHUNK))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zrt_tiny_file_smaller_than_chunk() {
    for (len, seed) in [(100_000u64, 40u8), (download::SPEC_CHUNK, 41), (download::SPEC_CHUNK * 3 / 2, 42), (1, 43)] {
        let body = pattern_body(len, seed);
        let s = Server::start(Cfg { body: body.clone(), ..Default::default() }).await;
        let dir = temp_dir("zrt-tiny");
        let p = fetch(&DownloadRequest::new(s.url("/tiny.bin")), &opts(&dir, 16)).await.unwrap();
        assert_same_file(&p, &body);
        assert!(!dir.join("tiny.bin.part.torust").exists());
        // Past-EOF asks got 416s and were dropped; nothing was asked twice.
        let log = s.log.lock().clone();
        // Probe + 15 speculative + the second segment of a 2-segment file
        // + one steal near its end.
        assert!(log.len() <= 18, "{len}: {} requests", log.len());
        if len > download::SPEC_CHUNK {
            // The last chunk ran past EOF: its clamped 206 was used.
            assert!(!refetched(&s, 1), "{len}: clamped chunk refetched");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zrt_no_range_server_drops_the_wave() {
    let body = pattern_body(5 * MIB + 3, 44);
    let s = Server::start(Cfg { body: body.clone(), ranges: false, ..Default::default() }).await;
    let dir = temp_dir("zrt-norange");
    let progress = Progress::new();
    let p = download::run(&DownloadRequest::new(s.url("/n.iso")), &opts(&dir, 16), &progress, &CancellationToken::new()).await.unwrap();
    assert_same_file(&p, &body);
    assert!(!progress.resumable());
    assert!(s.log.lock().len() <= 16);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zrt_mismatched_wave_is_rejected() {
    let lm = "Sat, 21 Nov 2026 11:49:08 GMT".to_string();
    let cases: Vec<(&str, Box<dyn Fn(&mut Cfg)>)> = vec![
        ("etag differs", Box::new(|c: &mut Cfg| c.spec_etag = Some("\"v9\"".into()))),
        ("weak etag", Box::new(|c: &mut Cfg| c.etag = Some("W/\"w1\"".into()))),
        (
            "last-modified differs",
            Box::new(move |c: &mut Cfg| {
                c.etag = None;
                c.last_modified = Some(lm.clone());
                c.spec_last_modified = Some("Sun, 22 Nov 2026 11:49:08 GMT".into());
            }),
        ),
        ("range shifted", Box::new(|c: &mut Cfg| c.spec_shift = true)),
    ];
    for (k, (what, set)) in cases.into_iter().enumerate() {
        let body = pattern_body(6 * MIB + 77, 50 + k as u8);
        // The whole wave reaches the server (and is counted below) before
        // the probe's answer, even when it is dropped right after.
        let mut cfg = Cfg { body: body.clone(), probe_delay: Some(Duration::from_millis(300)), ..Default::default() };
        set(&mut cfg);
        let s = Server::start(cfg).await;
        let dir = temp_dir("zrt-mismatch");
        let p = fetch(&DownloadRequest::new(s.url("/m.bin")), &opts(&dir, 4)).await.unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_same_file(&p, &body);
        // Each wave chunk was asked for a second time: its first answer was
        // not used.
        for i in 1..4 {
            let c = i * download::SPEC_CHUNK;
            let asks = s.log.lock().iter().filter(|l| range_of(l) == Some(c)).count();
            assert!(asks >= 2, "{what}: chunk {i} asked {asks} times");
        }
        if what != "weak etag" {
            // A validator exists, so the second ask carries If-Range.
            for i in 1..4 {
                assert!(refetched(&s, i), "{what}: chunk {i} refetch without If-Range");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zrt_file_changes_mid_start() {
    let old = pattern_body(8 * MIB, 60);
    let new = pattern_body(8 * MIB, 61);
    let s = Server::start(Cfg { body: old, spec_switch: Some((new.clone(), "\"v2\"".into())), ..Default::default() }).await;
    let dir = temp_dir("zrt-change");
    let p = fetch(&DownloadRequest::new(s.url("/c.bin")), &opts(&dir, 8)).await.unwrap();
    assert_same_file(&p, &new);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zrt_cancel_during_start_then_resume() {
    let body = pattern_body(12 * MIB, 62);
    let s = Server::start(Cfg { body: body.clone(), per_conn_rate: Some(2 * MIB), spec_delay: Some(Duration::from_secs(3)), ..Default::default() })
        .await;
    let dir = temp_dir("zrt-cancel");
    let req = DownloadRequest::new(s.url("/k.bin"));
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        c2.cancel();
    });
    let t0 = std::time::Instant::now();
    let r = download::run(&req, &opts(&dir, 8), &Progress::new(), &cancel).await;
    assert!(matches!(r, Err(DlError::Cancelled)), "{r:?}");
    assert!(t0.elapsed() < Duration::from_secs(2), "cancel waited for the wave: {:?}", t0.elapsed());
    let side = Sidecar::load(&dir.join("k.bin.part.torust")).expect("sidecar kept");
    assert!(side.done_bytes() < 12 * MIB);
    s.set(|c| {
        c.per_conn_rate = None;
        c.spec_delay = None;
    });
    s.log.lock().clear();
    let p = fetch(&req, &opts(&dir, 8)).await.unwrap();
    assert_eq!(p, dir.join("k.bin"));
    assert_same_file(&p, &body);
    // The second run resumed: no new wave went out.
    assert!(!s.log.lock().iter().any(|l| !l.headers.contains_key("if-range") && l.headers.get("range").is_some_and(|r| is_spec_range(r))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zrt_refused_probe_drops_the_wave() {
    // Two connections per client. The wave waits for its headers and holds
    // the slots; the first probe is refused. The wave must go (freeing the
    // slots) before the probe tries again, or every retry is refused too.
    let body = pattern_body(6 * MIB + 5, 70);
    let s = Server::start(Cfg {
        body: body.clone(),
        conn_limit: Some(2),
        probe_fail: 1,
        spec_delay: Some(Duration::from_secs(60)),
        ..Default::default()
    })
    .await;
    let dir = temp_dir("zrt-refused");
    let p = tokio::time::timeout(Duration::from_secs(20), fetch(&DownloadRequest::new(s.url("/l.bin")), &opts(&dir, 16)))
        .await
        .expect("probe retried while the wave held the slots")
        .unwrap();
    assert_same_file(&p, &body);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Download, and the most connections that were open at once.
async fn fetch_peak(req: &DownloadRequest, o: &DownloadOptions) -> (std::path::PathBuf, usize) {
    let progress = Progress::new();
    let (p2, stop) = (progress.clone(), CancellationToken::new());
    let stop2 = stop.clone();
    let peak = tokio::spawn(async move {
        let mut max = 0;
        while !stop2.is_cancelled() {
            max = max.max(p2.connections());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        max
    });
    let p = download::run(req, o, &progress, &CancellationToken::new()).await.unwrap();
    stop.cancel();
    (p, peak.await.unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_opens_at_most_the_setting() {
    // A sidecar with far more unfinished segments than connections (a pause
    // right after a zero-RTT start).
    let body = pattern_body(40 * MIB, 71);
    let s = Server::start(Cfg { body: body.clone(), per_conn_rate: Some(8 * MIB), ..Default::default() }).await;
    let dir = temp_dir("resume-cap");
    let url = s.url("/cap.bin");
    let segments = (0..40).map(|i| download::SegState { start: i * MIB, pos: i * MIB, end: (i + 1) * MIB }).collect();
    let sc = Sidecar {
        v: 1,
        url: url.clone(),
        final_url: url.clone(),
        etag: Some("\"v1\"".into()),
        last_modified: None,
        size: Some(40 * MIB),
        ranges: true,
        segments,
    };
    std::fs::write(dir.join("cap.bin.part"), vec![0u8; (40 * MIB) as usize]).unwrap();
    std::fs::write(dir.join("cap.bin.part.torust"), serde_json::to_vec(&sc).unwrap()).unwrap();
    let (p, max) = fetch_peak(&DownloadRequest::new(url), &opts(&dir, 4)).await;
    assert_same_file(&p, &body);
    assert!(max <= 4, "{max} connections at once for a setting of 4");
    let _ = s;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zrt_no_validator_never_uses_the_wave() {
    // No ETag, no Last-Modified, and the first wave lands on a backend with
    // another file of the same size: nothing can tell them apart, so none of
    // its answers may be used.
    let body = pattern_body(8 * MIB, 72);
    let other = pattern_body(8 * MIB, 73);
    let s = Server::start(Cfg {
        body: body.clone(),
        etag: None,
        spec_body: Some((other, 3)),
        probe_delay: Some(Duration::from_millis(300)),
        ..Default::default()
    })
    .await;
    let dir = temp_dir("zrt-novalid");
    let p = fetch(&DownloadRequest::new(s.url("/v.bin")), &opts(&dir, 4)).await.unwrap();
    assert_same_file(&p, &body);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn zrt_size_hint_trims_the_wave() {
    let body = pattern_body(3 * MIB, 75);
    let s = Server::start(Cfg { body: body.clone(), ..Default::default() }).await;
    let dir = temp_dir("zrt-hint");
    let mut req = DownloadRequest::new(s.url("/h.bin"));
    req.size = Some(3 * MIB);
    let p = fetch(&req, &opts(&dir, 16)).await.unwrap();
    assert_same_file(&p, &body);
    let wave = s.log.lock().iter().filter(|l| !l.headers.contains_key("if-range") && l.headers.get("range").is_some_and(|r| is_spec_range(r))).count();
    assert_eq!(wave, 1, "one chunk past the probe's for a 3 MiB hint");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A server that takes two connections per client (and refuses the rest,
/// like the Hetzner speed-test mirrors): both stay busy the whole time. No
/// slot sits empty between segments, and a refusal never drops the count
/// for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn conn_limited_server_keeps_every_slot_busy() {
    let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_env("TORUST_TEST_LOG")).with_test_writer().try_init();
    const RATE: u64 = 4 * MIB;
    let body = pattern_body(32 * MIB, 72);
    let s = Server::start(Cfg { body: body.clone(), per_conn_rate: Some(RATE), conn_limit: Some(2), ..Default::default() }).await;
    let dir = temp_dir("conn-limit-busy");
    let progress = Progress::new();
    let (p2, stop) = (progress.clone(), CancellationToken::new());
    let stop2 = stop.clone();
    let samples = tokio::spawn(async move {
        let mut v = vec![];
        while !stop2.is_cancelled() {
            v.push(p2.connections());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        v
    });
    let t0 = std::time::Instant::now();
    let p = download::run(&DownloadRequest::new(s.url("/two.bin")), &opts(&dir, 16), &progress, &CancellationToken::new()).await.unwrap();
    let secs = t0.elapsed().as_secs_f64();
    stop.cancel();
    let v = samples.await.unwrap();
    assert_same_file(&p, &body);
    // Skip the start (probe, refused first wave).
    let tail = &v[v.len().min(25)..];
    let full = tail.iter().filter(|c| **c >= 2).count() as f64 / tail.len().max(1) as f64;
    let idle = tail.iter().filter(|c| **c == 0).count() as f64 / tail.len().max(1) as f64;
    let ideal = (32 * MIB) as f64 / (2 * RATE) as f64;
    println!("conn-limited: {secs:.2} s (ideal {ideal:.1} s), both slots busy {:.0}%, none {:.0}%", full * 100.0, idle * 100.0);
    // Before the count could grow back: stuck at one, both busy 0%, ~1.9x.
    assert!(idle < 0.05, "no connection open {:.0}% of the time", idle * 100.0);
    // 0.3, not higher: on a loaded 2-core CI runner a healthy run measured
    // 45-92%; the bug this guards against measured 0%.
    assert!(full > 0.3, "both slots busy only {:.0}% of the time", full * 100.0);
    assert!(secs < ideal * 1.5, "{secs:.2} s vs ideal {ideal:.1} s");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A server that takes one request every 2 s (burst 2) and refuses the rest
/// (nginx limit_req): the refused ranges are fetched with as few requests
/// as possible, not one 2 MiB piece per accepted request.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rate_limited_server_gets_few_long_requests() {
    let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_env("TORUST_TEST_LOG")).with_test_writer().try_init();
    const RATE: u64 = 8 * MIB;
    let body = pattern_body(32 * MIB, 73);
    let s = Server::start(Cfg { body: body.clone(), per_conn_rate: Some(RATE), req_rate: Some((Duration::from_secs(2), 2)), ..Default::default() }).await;
    let dir = temp_dir("rate-limit");
    let t0 = std::time::Instant::now();
    let p = tokio::time::timeout(Duration::from_secs(60), fetch(&DownloadRequest::new(s.url("/rate.bin")), &opts(&dir, 16)))
        .await
        .expect("finishes")
        .unwrap();
    let secs = t0.elapsed().as_secs_f64();
    assert_same_file(&p, &body);
    // One connection alone needs 4 s, plus ~3.5 s for the probe the first
    // wave's refusals push back. One request per 2 MiB piece (no merging):
    // about 30 s.
    println!("rate-limited: {secs:.2} s, {} requests", s.log.lock().len());
    assert!(secs < 15.0, "{secs:.2} s");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Pause part way, then keep retrying `replace_url` until the stopping run
/// let go of the item.
async fn refresh(m: &Arc<HttpManager>, id: &str, url: &str) {
    let t0 = std::time::Instant::now();
    loop {
        match m.replace_url(id, url) {
            Ok(()) => return,
            Err(e) if e.to_string().contains("still stopping") && t0.elapsed() < Duration::from_secs(10) => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(e) => panic!("replace_url: {e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refreshed_link_resumes_into_the_same_part() {
    let body = pattern_body(8 * MIB, 40);
    let s = Server::start(Cfg { body: body.clone(), per_conn_rate: Some(MIB), ..Default::default() }).await;
    let root = temp_dir("refresh");
    let mut cfg = HttpConfig::under(&root);
    cfg.connections = 2;
    let m = HttpManager::start(cfg);
    let id = m.add(DownloadRequest::new(s.url("/old.bin?sig=a"))).unwrap();
    wait_for(&m, &id, |i| i.downloaded >= 2 * MIB, 20).await;
    assert!(m.pause(&id));
    // A running download can't switch links.
    let running = m.add(DownloadRequest::new(s.url("/other.bin"))).unwrap();
    wait_for(&m, &running, |i| i.status == HttpStatus::Running, 10).await;
    assert!(m.replace_url(&running, &s.url("/x.bin")).is_err());
    assert!(m.remove(&running, true));
    // Bad links are refused before anything changes.
    assert!(m.replace_url(&id, "ftp://example.com/a").is_err());

    s.set(|c| c.per_conn_rate = None);
    refresh(&m, &id, &s.url("/new.bin?sig=b")).await;
    s.log.lock().clear();
    let done = wait_for(&m, &id, |i| matches!(i.status, HttpStatus::Completed | HttpStatus::Failed), 30).await;
    assert_eq!(done.status, HttpStatus::Completed, "{:?}", done.error);
    assert_eq!(done.path.as_deref(), Some(root.join("downloads").join("old.bin").as_path()), "same file, same name");
    assert!(std::fs::read(done.path.unwrap()).unwrap() == body.to_vec());
    assert_eq!(done.request.url, s.url("/new.bin?sig=b"));
    let log = s.log.lock();
    assert!(log.iter().all(|l| l.path.starts_with("/new.bin")), "the old link is not used again");
    drop(log);
    // Resumed: only the probe starts at 0.
    assert!(range_starts(&s).iter().filter(|x| **x == 0).count() <= 1, "{:?}", range_starts(&s));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refreshed_link_to_another_file_starts_over() {
    let body = pattern_body(8 * MIB, 41);
    let s = Server::start(Cfg { body, per_conn_rate: Some(MIB), ..Default::default() }).await;
    let root = temp_dir("refresh2");
    let m = HttpManager::start(HttpConfig::under(&root));
    let id = m.add(DownloadRequest::new(s.url("/f.bin"))).unwrap();
    wait_for(&m, &id, |i| i.downloaded >= MIB, 20).await;
    assert!(m.pause(&id));
    // The new link serves another file of the same size (new ETag).
    let other = pattern_body(8 * MIB, 42);
    s.set(|c| {
        c.body = other.clone();
        c.etag = Some("\"v2\"".into());
        c.per_conn_rate = None;
    });
    refresh(&m, &id, &s.url("/g.bin")).await;
    let done = wait_for(&m, &id, |i| matches!(i.status, HttpStatus::Completed | HttpStatus::Failed), 30).await;
    assert_eq!(done.status, HttpStatus::Completed, "{:?}", done.error);
    assert!(std::fs::read(done.path.unwrap()).unwrap() == other.to_vec(), "never a mix of the two files");
}

#[test]
fn expired_link_errors() {
    for code in [401u16, 403, 404, 410] {
        let e = DlError::Status { code, retry_after: None }.to_string();
        assert!(download::is_expired_link_error(&e), "{e}");
    }
    assert!(!download::is_expired_link_error(&DlError::Status { code: 500, retry_after: None }.to_string()));
    assert!(!download::is_expired_link_error("network error: reset"));
}

#[tokio::test]
async fn speed_cap_takes_the_lower_limit() {
    assert_eq!(manager::lower_rate(Some(5), Some(3)), Some(3));
    assert_eq!(manager::lower_rate(None, Some(3)), Some(3));
    assert_eq!(manager::lower_rate(Some(5), None), Some(5));
    assert_eq!(manager::lower_rate(None, None), None);
    let root = temp_dir("cap");
    let mut cfg = HttpConfig::under(&root);
    cfg.speed_limit = Some(2 * MIB);
    let m = HttpManager::start(cfg);
    assert_eq!(m.effective_speed_limit(), Some(2 * MIB));
    m.set_speed_cap(Some(MIB));
    assert_eq!(m.effective_speed_limit(), Some(MIB));
    m.set_speed_limit(Some(512 * 1024));
    assert_eq!(m.effective_speed_limit(), Some(512 * 1024));
    m.set_speed_cap(None);
    assert_eq!(m.effective_speed_limit(), Some(512 * 1024));
    m.set_speed_limit(None);
    assert_eq!(m.effective_speed_limit(), None);
}
