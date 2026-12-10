//! Watch-folder ("blackhole") mode (ports daemon/watch.ts): download any
//! .torrent / .magnet / .txt dropped into a directory, then archive it.
use super::runtime::*;
use crate::engine::AddOutcome;
use crate::types::QueueEvent;
use std::path::Path;
use std::time::Duration;

pub const PROCESSED_DIR: &str = ".processed";
pub const FAILED_DIR: &str = ".failed";
const POLL: Duration = Duration::from_secs(2);

pub fn is_watch_candidate(name: &str) -> bool {
    if name.starts_with('.') {
        return false;
    }
    let l = name.to_ascii_lowercase();
    if l.ends_with(".part") {
        return false;
    }
    l.ends_with(".torrent") || l.ends_with(".magnet") || l.ends_with(".txt")
}

/// First non-blank, non-comment line.
pub fn first_meaningful_line(text: &str) -> Option<String> {
    text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(String::from)
}

fn move_into(dir: &Path, sub: &str, name: &str) {
    let dest_dir = dir.join(sub);
    let _ = std::fs::create_dir_all(&dest_dir);
    let dest = dest_dir.join(format!("{}-{name}", crate::util::format::now_unix_ms()));
    let _ = std::fs::rename(dir.join(name), dest);
}

fn resolve_input(dir: &Path, name: &str) -> Option<String> {
    let full = dir.join(name);
    if name.to_ascii_lowercase().ends_with(".torrent") {
        return Some(full.to_string_lossy().into_owned());
    }
    let bytes = std::fs::read(&full).ok()?;
    first_meaningful_line(&crate::config::decode_text(&bytes))
}

fn outcome_str(o: AddOutcome) -> &'static str {
    match o {
        AddOutcome::Added => "added",
        AddOutcome::Duplicate => "duplicate",
        AddOutcome::Invalid => "invalid",
    }
}

/// Add one candidate, then archive it by outcome. Never fails.
pub async fn process_file<B: Backend>(b: &B, dir: &Path, name: &str) -> AddOutcome {
    let outcome = match resolve_input(dir, name) {
        Some(input) => {
            b.add_input(Input::Text(input), AddOptions { allow_torrent_path: true, ..Default::default() }).await.outcome
        }
        None => AddOutcome::Invalid,
    };
    move_into(dir, if outcome == AddOutcome::Invalid { FAILED_DIR } else { PROCESSED_DIR }, name);
    outcome
}

async fn scan_once<B: Backend>(b: &B, dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for name in names {
        if !is_watch_candidate(&name) {
            continue;
        }
        match std::fs::metadata(dir.join(&name)) {
            Ok(m) if m.is_file() && m.len() > 0 => {}
            _ => continue, // dirs / in-flight writes
        }
        let outcome = process_file(b, dir, &name).await;
        log("watch", &format!("{}: {name}", outcome_str(outcome)));
    }
}

pub async fn run_watch(watch_dir: &str, opts: RuntimeOptions) -> anyhow::Result<()> {
    let dir = super::files::resolve_path(Path::new(watch_dir));
    let _ = std::fs::create_dir_all(&dir);
    let rt = start_runtime(opts).await?;
    let mut events = rt.queue.subscribe();
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(QueueEvent::Completed { name, .. }) => log("watch", &format!("done, now seeding: {name}")),
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => break,
            }
        }
    });
    log_network("watch", &rt.queue);
    log("watch", &format!("watching {}", dir.display()));
    log("watch", &format!("downloads -> {}", rt.download_dir.display()));
    let poll = async {
        loop {
            scan_once(&rt, &dir).await; // serialized: one scan at a time
            tokio::time::sleep(POLL).await;
        }
    };
    tokio::select! {
        _ = poll => {}
        _ = wait_for_shutdown() => {}
    }
    shutdown_queue(&rt.queue).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates() {
        for ok in ["Foo.torrent", "Foo.magnet", "Foo.txt", "Foo.MAGNET"] {
            assert!(is_watch_candidate(ok), "{ok}");
        }
        for bad in ["Foo.torrent.part", ".hidden.magnet", "movie.mkv"] {
            assert!(!is_watch_candidate(bad), "{bad}");
        }
    }

    #[test]
    fn meaningful_line() {
        assert_eq!(first_meaningful_line("\n\n# a comment\n  magnet:?x  \nsecond").as_deref(), Some("magnet:?x"));
        assert_eq!(first_meaningful_line("\r\n  \n# only a comment\n"), None);
    }

    #[test]
    fn empty_text_file_goes_to_failed() {
        let dir = std::env::temp_dir().join(format!("torlink-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("junk.txt"), "# nothing here\n").unwrap();
        assert!(resolve_input(&dir, "junk.txt").is_none());
        move_into(&dir, FAILED_DIR, "junk.txt");
        assert!(!dir.join("junk.txt").exists());
        let failed: Vec<_> = std::fs::read_dir(dir.join(FAILED_DIR)).unwrap().flatten().collect();
        assert!(failed.iter().any(|e| e.file_name().to_string_lossy().ends_with("junk.txt")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
