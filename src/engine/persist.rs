//! queue.json / history.json / seeds.json, the per-torrent .torrent cache, the
//! boot marker and on-disk data deletion. Ports download/persist.ts,
//! history.ts, bootguard.ts and delete-data.ts.
use crate::config;
use crate::types::{HistoryItem, QueueItem};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const HISTORY_CAP: usize = 500;

/// Where one queue keeps its state. `from_config()` is the normal app layout;
/// `under(root)` mirrors TORUST_STATE_DIR for tests / several queues per process.
#[derive(Debug, Clone)]
pub struct StateDirs {
    pub queue_file: PathBuf,
    pub history_file: PathBuf,
    pub seeds_file: PathBuf,
    pub torrents_dir: PathBuf,
    pub session_dir: PathBuf,
    pub boot_marker: PathBuf,
}

impl StateDirs {
    pub fn from_config() -> Self {
        Self {
            queue_file: config::queue_file(),
            history_file: config::history_file(),
            seeds_file: config::seeds_file(),
            torrents_dir: config::torrents_dir(),
            session_dir: config::session_dir(),
            boot_marker: config::boot_marker_file(),
        }
    }

    pub fn under(root: &Path) -> Self {
        let d = root.join("data");
        Self {
            queue_file: d.join("queue.json"),
            history_file: d.join("history.json"),
            seeds_file: d.join("seeds.json"),
            torrents_dir: d.join("torrents"),
            session_dir: d.join("session"),
            boot_marker: d.join("boot.marker"),
        }
    }

    /// id -> selected librqbit file ids, for torrents not downloading every
    /// file. Lives beside queue.json; a missing entry means all files.
    pub fn selections_file(&self) -> PathBuf {
        self.queue_file.with_file_name("selections.json")
    }

    /// id -> per-torrent speed caps (`Queue::set_torrent_limits`), beside
    /// queue.json; a missing entry means no cap of its own.
    pub fn torrent_limits_file(&self) -> PathBuf {
        self.queue_file.with_file_name("torrent-limits.json")
    }

    /// The peer port this install listens on when none is configured.
    pub fn listen_port_file(&self) -> PathBuf {
        self.session_dir.join("listen-port")
    }

    pub fn torrent_meta(&self, id: &str) -> PathBuf {
        self.torrents_dir.join(format!("{id}.torrent"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PersistedSeedStatus {
    Seeding,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedRecord {
    pub id: String,
    pub status: PersistedSeedStatus,
}

fn read_array(file: &Path) -> Vec<serde_json::Value> {
    match config::read_json::<serde_json::Value>(file) {
        Some(serde_json::Value::Array(a)) => a,
        _ => vec![],
    }
}

/// Entries that don't parse are dropped (TS isQueueItem).
pub fn load_queue(file: &Path) -> Vec<QueueItem> {
    read_array(file).into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect()
}

pub fn load_history(file: &Path) -> Vec<HistoryItem> {
    let mut h: Vec<HistoryItem> =
        read_array(file).into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
    h.truncate(HISTORY_CAP);
    h
}

/// Legacy format was a bare id array (each = seeding).
pub fn load_seeds(file: &Path) -> Vec<SeedRecord> {
    read_array(file)
        .into_iter()
        .filter_map(|v| match v {
            serde_json::Value::String(id) => Some(SeedRecord { id, status: PersistedSeedStatus::Seeding }),
            other => serde_json::from_value(other).ok(),
        })
        .collect()
}

pub fn save_queue(file: &Path, items: &[QueueItem]) -> anyhow::Result<()> {
    config::write_json_atomic_compact(file, &items)
}

pub fn save_history(file: &Path, items: &[HistoryItem]) -> anyhow::Result<()> {
    config::write_json_atomic_compact(file, &&items[..items.len().min(HISTORY_CAP)])
}

pub fn save_seeds(file: &Path, records: &[SeedRecord]) -> anyhow::Result<()> {
    config::write_json_atomic_compact(file, &records)
}

pub fn load_selections(file: &Path) -> std::collections::HashMap<String, Vec<usize>> {
    config::read_json(file).unwrap_or_default()
}

pub fn save_selections(file: &Path, sel: &std::collections::BTreeMap<&String, &Vec<usize>>) -> anyhow::Result<()> {
    if sel.is_empty() {
        let _ = std::fs::remove_file(file);
        return Ok(());
    }
    config::write_json_atomic_compact(file, sel)
}

pub fn load_torrent_limits(file: &Path) -> std::collections::HashMap<String, super::bandwidth::SpeedLimits> {
    let mut m: std::collections::HashMap<String, super::bandwidth::SpeedLimits> = config::read_json(file).unwrap_or_default();
    m.retain(|_, l| !l.is_unlimited());
    m
}

pub fn save_torrent_limits(
    file: &Path,
    limits: &std::collections::BTreeMap<&String, &super::bandwidth::SpeedLimits>,
) -> anyhow::Result<()> {
    if limits.is_empty() {
        let _ = std::fs::remove_file(file);
        return Ok(());
    }
    config::write_json_atomic_compact(file, limits)
}

pub fn save_torrent_meta(dirs: &StateDirs, id: &str, bytes: &[u8]) {
    let _ = std::fs::create_dir_all(&dirs.torrents_dir);
    let file = dirs.torrent_meta(id);
    let tmp = file.with_extension("torrent.tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::rename(&tmp, &file);
    }
}

pub fn delete_torrent_meta(dirs: &StateDirs, id: &str) {
    let _ = std::fs::remove_file(dirs.torrent_meta(id));
}

/// `<name>.torrent`, filesystem-safe, max 180 chars of name.
pub fn torrent_export_name(name: &str, id: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20 { ' ' } else { c })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_end_matches(['.', ' ']);
    let base = if !trimmed.is_empty() { trimmed } else if !id.is_empty() { id } else { "torrent" };
    format!("{}.torrent", base.chars().take(180).collect::<String>())
}

pub fn export_torrent_meta(dirs: &StateDirs, id: &str, name: &str, dir: &Path) -> Option<PathBuf> {
    let src = dirs.torrent_meta(id);
    if !src.exists() {
        return None;
    }
    std::fs::create_dir_all(dir).ok()?;
    let target = dir.join(torrent_export_name(name, id));
    std::fs::copy(&src, &target).ok()?;
    Some(target)
}

// --- listen port ----------------------------------------------------------------

pub const LISTEN_PORT_MIN: u16 = 10_000;
pub const LISTEN_PORT_MAX: u16 = 65_000;

pub fn load_listen_port(file: &Path) -> Option<u16> {
    let t = std::fs::read_to_string(file).ok()?;
    t.trim().parse::<u16>().ok().filter(|p| (LISTEN_PORT_MIN..=LISTEN_PORT_MAX).contains(p))
}

pub fn save_listen_port(file: &Path, port: u16) {
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(file, port.to_string());
}

/// A port in LISTEN_PORT_MIN..=LISTEN_PORT_MAX (std's random hash keys).
pub fn random_listen_port() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let span = (LISTEN_PORT_MAX - LISTEN_PORT_MIN) as u64 + 1;
    LISTEN_PORT_MIN + (h.finish() % span) as u16
}

// --- boot guard ---------------------------------------------------------------

pub const BOOT_SETTLE_MS: u64 = 4000;

pub fn was_boot_interrupted(dirs: &StateDirs) -> bool {
    dirs.boot_marker.exists()
}

pub fn arm_boot_marker(dirs: &StateDirs) {
    if let Some(p) = dirs.boot_marker.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let body = serde_json::json!({ "at": crate::util::format::now_unix_ms(), "pid": std::process::id() });
    let _ = std::fs::write(&dirs.boot_marker, body.to_string());
}

pub fn disarm_boot_marker(dirs: &StateDirs) {
    let _ = std::fs::remove_file(&dirs.boot_marker);
}

// --- data deletion ------------------------------------------------------------

/// Best-effort delete of a torrent's own entry directly under `dir` (the file,
/// or the folder named after it). Never walks outside `dir`.
pub fn delete_seed_data(dir: &Path, name: &str) -> Option<PathBuf> {
    let base = Path::new(name.trim()).file_name()?.to_str()?.to_string();
    if base.is_empty() || base == "." || base == ".." {
        return None;
    }
    let target = dir.join(base);
    match std::fs::symlink_metadata(&target) {
        Ok(m) if m.is_dir() => {
            let _ = std::fs::remove_dir_all(&target);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(&target);
        }
        Err(_) => {}
    }
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("torust-persist-{tag}-{}-{}", std::process::id(), crate::util::format::now_unix_ms()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn round_trip() {
        let root = tmp("rt");
        let dirs = StateDirs::under(&root);
        let item = QueueItem {
            id: "a".repeat(40),
            name: "Thing".into(),
            source: Some("x".into()),
            magnet: "magnet:?xt=urn:btih:".to_string() + &"a".repeat(40),
            dir: "/tmp/d".into(),
            status: DownloadStatus::Paused,
            progress: 0.5,
            total_bytes: 100,
            downloaded_bytes: 50,
            speed: 0,
            peers: 0,
            peers_found: 0,
            eta: None,
            files: Some(2),
            error: None,
            added_at: 123,
            seed_time_ms: Some(0),
            private: Some(true),
            tracker_error: None,
        };
        save_queue(&dirs.queue_file, std::slice::from_ref(&item)).unwrap();
        assert_eq!(load_queue(&dirs.queue_file), vec![item.clone()]);
        // camelCase field names on disk, like the TS.
        let raw = std::fs::read_to_string(&dirs.queue_file).unwrap();
        assert!(raw.contains("\"totalBytes\"") && raw.contains("\"addedAt\"") && raw.contains("\"seedTimeMs\""));

        let h = HistoryItem {
            id: item.id.clone(),
            name: "Thing".into(),
            source: None,
            magnet: item.magnet.clone(),
            dir: "/tmp/d".into(),
            size_bytes: 100,
            files: None,
            completed_at: 5,
            seed_time_ms: None,
            private: None,
        };
        let many: Vec<HistoryItem> = (0..600).map(|_| h.clone()).collect();
        save_history(&dirs.history_file, &many).unwrap();
        assert_eq!(load_history(&dirs.history_file).len(), HISTORY_CAP);

        let recs = vec![SeedRecord { id: "x".into(), status: PersistedSeedStatus::Paused }];
        save_seeds(&dirs.seeds_file, &recs).unwrap();
        assert_eq!(load_seeds(&dirs.seeds_file), recs);
        std::fs::write(&dirs.seeds_file, r#"["legacy", {"id":"b","status":"seeding"}, {"id":"c","status":"missing"}]"#).unwrap();
        let l = load_seeds(&dirs.seeds_file);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0], SeedRecord { id: "legacy".into(), status: PersistedSeedStatus::Seeding });

        // garbage file -> empty, and an invalid entry is skipped
        std::fs::write(&dirs.queue_file, r#"[{"id":"x"}, 3]"#).unwrap();
        assert!(load_queue(&dirs.queue_file).is_empty());

        save_torrent_meta(&dirs, "abc", b"d4:infod");
        let out = export_torrent_meta(&dirs, "abc", "My: File?", &root.join("exp")).unwrap();
        assert!(out.ends_with("My File.torrent"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn listen_port_saved_and_validated() {
        let root = tmp("port");
        let f = StateDirs::under(&root).listen_port_file();
        assert_eq!(load_listen_port(&f), None);
        for _ in 0..200 {
            let p = random_listen_port();
            assert!((LISTEN_PORT_MIN..=LISTEN_PORT_MAX).contains(&p));
        }
        save_listen_port(&f, 51_234);
        assert_eq!(load_listen_port(&f), Some(51_234));
        std::fs::write(&f, "80").unwrap();
        assert_eq!(load_listen_port(&f), None, "out of range is ignored");
        std::fs::write(&f, "junk").unwrap();
        assert_eq!(load_listen_port(&f), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn export_names() {
        assert_eq!(torrent_export_name("a/b\\c", "id"), "a b c.torrent");
        assert_eq!(torrent_export_name(" ... ", "id"), "id.torrent");
    }

    #[test]
    fn delete_data_stays_inside() {
        let root = tmp("del");
        std::fs::create_dir_all(root.join("show/s1")).unwrap();
        std::fs::write(root.join("show/s1/e.mkv"), b"x").unwrap();
        assert_eq!(delete_seed_data(&root, "show"), Some(root.join("show")));
        assert!(!root.join("show").exists());
        assert_eq!(delete_seed_data(&root, ".."), None);
        assert!(root.exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
