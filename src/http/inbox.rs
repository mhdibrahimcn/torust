//! The hand-off inbox: `<data dir>/inbox/`, one JSON file per download
//! request. Writers (the native host, a second torust) push; the running
//! app drains. A push writes a hidden temp file and renames it into place,
//! so a reader never sees half a file; a drain claims each file by renaming
//! it first, so two readers never take the same request.
use super::DownloadRequest;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

const ALIVE_FILE: &str = ".app-alive";
const HEARTBEAT: Duration = Duration::from_secs(5);
const ALIVE_FOR: Duration = Duration::from_secs(15);
const STALE_CLAIM: Duration = Duration::from_secs(300);
/// Inbox files bigger than this are junk.
const MAX_FILE: u64 = 64 * 1024;

pub fn dir() -> PathBuf {
    crate::config::paths().data.join("inbox")
}

fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Queue `req` for the app. Returns the inbox file.
pub fn push(req: &DownloadRequest) -> std::io::Result<PathBuf> {
    push_in(&dir(), req)
}

pub fn push_in(dir: &Path, req: &DownloadRequest) -> std::io::Result<PathBuf> {
    static N: AtomicU64 = AtomicU64::new(0);
    ensure_dir(dir)?;
    let ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    // Ends in the request id so a writer can take back a request nobody has
    // claimed yet (withdraw_in).
    let tag = req.id.clone().filter(|i| valid_tag(i)).unwrap_or_else(super::new_id);
    let stem = format!("{ms:013}-{}-{}-{tag}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
    let tmp = dir.join(format!(".{stem}.tmp"));
    let target = dir.join(format!("{stem}.json"));
    let body = serde_json::to_vec(req).map_err(std::io::Error::other)?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp)?;
    // No fsync: the file only lives until the app takes it, and the rename
    // already makes it appear whole to readers.
    let r = f.write_all(&body);
    drop(f);
    if let Err(e) = r.and_then(|_| std::fs::rename(&tmp, &target)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(target)
}

fn valid_tag(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Take back the request with this id if no reader has claimed it yet.
/// True when it was still waiting (and is now gone).
pub fn withdraw_in(dir: &Path, id: &str) -> bool {
    if !valid_tag(id) {
        return false;
    }
    let suffix = format!("-{id}.json");
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && n.ends_with(&suffix))
        .any(|n| std::fs::remove_file(dir.join(n)).is_ok())
}

/// One request taken from the inbox. Its file stays (as a hidden claim)
/// until `done()`, so a crash before the request is safely queued loses
/// nothing: the claim goes stale and is read again.
#[derive(Debug)]
pub struct Claim {
    pub request: DownloadRequest,
    path: PathBuf,
}

impl Claim {
    /// The request is safe elsewhere (queued and saved): delete the file.
    pub fn done(self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Take every waiting request, oldest first. Unreadable files are dropped.
pub fn drain() -> Vec<DownloadRequest> {
    drain_in(&dir())
}

/// Take and delete every waiting request (for callers that need no
/// crash safety; the app uses `drain_claims_in`).
pub fn drain_in(dir: &Path) -> Vec<DownloadRequest> {
    drain_claims_in(dir)
        .into_iter()
        .map(|c| {
            let r = c.request.clone();
            c.done();
            r
        })
        .collect()
}

/// Claim every waiting request, oldest first, without deleting them.
pub fn drain_claims_in(dir: &Path) -> Vec<Claim> {
    static N: AtomicU64 = AtomicU64::new(0);
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| (!n.starts_with('.') && n.ends_with(".json")) || is_stale_claim(dir, n))
        .collect();
    names.sort();
    let mut out = vec![];
    for n in names {
        let src = dir.join(&n);
        let claim = dir.join(format!(".{n}.claim-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        // Losing the race (NotFound) means another reader has it.
        if std::fs::rename(&src, &claim).is_err() {
            continue;
        }
        // Fresh mtime: a claim is stale only 5 min after it was taken.
        let _ = std::fs::File::options().write(true).open(&claim).and_then(|f| f.set_modified(SystemTime::now()));
        let parsed = std::fs::metadata(&claim)
            .ok()
            .filter(|m| m.len() <= MAX_FILE)
            .and_then(|_| std::fs::read(&claim).ok())
            .and_then(|b| serde_json::from_slice::<DownloadRequest>(&b).ok());
        match parsed {
            Some(r) => out.push(Claim { request: r, path: claim }),
            None => {
                let _ = std::fs::remove_file(&claim);
                tracing::warn!(target: "torust::http", "dropped an unreadable inbox file {n}");
            }
        }
    }
    out
}

/// A claim left by a reader that died mid-drain.
fn is_stale_claim(dir: &Path, name: &str) -> bool {
    name.contains(".claim-")
        && std::fs::metadata(dir.join(name))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_CLAIM)
}

/// True when an app drained this inbox in the last 15 s.
pub fn app_running() -> bool {
    app_running_in(&dir())
}

pub fn app_running_in(dir: &Path) -> bool {
    std::fs::metadata(dir.join(ALIVE_FILE))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < ALIVE_FOR)
}

fn heartbeat(dir: &Path) {
    let _ = ensure_dir(dir);
    let _ = std::fs::write(dir.join(ALIVE_FILE), std::process::id().to_string());
}

/// Watch the inbox: every request pushed (and any already waiting) arrives
/// on the receiver. Keeps the app-running heartbeat fresh. Needs a tokio
/// runtime; stops when the receiver is dropped.
/// Call `Claim::done` once each request is safely queued; a claim dropped
/// without it is read again once it is 5 minutes old.
pub fn watch() -> tokio::sync::mpsc::Receiver<Claim> {
    watch_in(dir())
}

pub fn watch_in(dir: PathBuf) -> tokio::sync::mpsc::Receiver<Claim> {
    let (tx, rx) = tokio::sync::mpsc::channel(256);
    tokio::spawn(async move {
        let _ = ensure_dir(&dir);
        let (ntx, mut nrx) = tokio::sync::mpsc::unbounded_channel::<()>();
        // File watching needs `notify` (tui feature); the lean core polls.
        #[cfg(feature = "tui")]
        let _keep = {
            use notify::Watcher;
            let watcher = notify::recommended_watcher(move |_res: notify::Result<notify::Event>| {
                let _ = ntx.send(());
            })
            .and_then(|mut w| w.watch(&dir, notify::RecursiveMode::NonRecursive).map(|_| w));
            if let Err(e) = &watcher {
                tracing::debug!(target: "torust::http", "inbox watcher unavailable, polling: {e}");
            }
            watcher.ok()
        };
        #[cfg(not(feature = "tui"))]
        let _keep = ntx;
        let mut poll = tokio::time::interval(Duration::from_secs(2));
        let mut last_beat: Option<std::time::Instant> = None;
        loop {
            if last_beat.is_none_or(|t| t.elapsed() >= HEARTBEAT) {
                heartbeat(&dir);
                last_beat = Some(std::time::Instant::now());
            }
            for c in drain_claims_in(&dir) {
                // On a closed receiver the claims are dropped, not done: their
                // files stay and are read again later.
                if tx.send(c).await.is_err() {
                    return;
                }
            }
            tokio::select! {
                _ = tx.closed() => return,
                _ = poll.tick() => {}
                _ = nrx.recv() => {
                    // Drain now; one pass covers every event already queued
                    // (a burst costs at most a few extra empty reads).
                    while nrx.try_recv().is_ok() {}
                }
            }
        }
    });
    rx
}
