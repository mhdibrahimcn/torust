//! .torrent / magnet helpers the engine needs on its own (independent of
//! sources::magnet so the engine stays testable).
use crate::types::{FileList, FileProgress};
use librqbit::dht::Id20;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq)]
pub struct TorrentInfo {
    /// Lowercase hex.
    pub info_hash: String,
    pub name: Option<String>,
    pub private: bool,
    pub total_bytes: u64,
    /// Multi-file torrents live in a folder named after the torrent.
    pub multi_file: bool,
    /// Paths relative to the download dir (incl. the torrent folder for
    /// multi-file torrents), "/"-separated, padding files skipped.
    pub files: Vec<String>,
    /// Every non-padding file with its librqbit file id (padding counted, so
    /// ids can skip numbers). Same order as `files`.
    pub entries: Vec<FileEntry>,
    pub trackers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// librqbit file id (`AddTorrentOptions::only_files`), padding files counted.
    pub index: usize,
    /// Path inside the torrent, "/"-separated, without the torrent's own folder.
    pub path: String,
    pub size: u64,
}

pub fn parse_torrent(bytes: &[u8]) -> Option<TorrentInfo> {
    let t = librqbit::torrent_from_bytes(bytes).ok()?;
    let info_hash = t.info_hash.as_string();
    let mut trackers: Vec<String> = Vec::new();
    for tr in t.iter_announce() {
        if let Ok(s) = std::str::from_utf8(tr.as_ref()) {
            if !s.is_empty() && !trackers.iter().any(|x| x == s) {
                trackers.push(s.to_string());
            }
        }
    }
    let v = t.info.data.validate().ok()?;
    let name = v.name().map(|n| n.into_owned());
    let multi_file = v.info().files.is_some();
    let private = v.info().private;
    let total_bytes = v.lengths().total_length();
    let top = folder_name(name.as_deref(), &info_hash);
    let mut files = Vec::new();
    let mut entries = Vec::new();
    for (index, fd) in v.iter_file_details().enumerate() {
        if fd.attrs().padding {
            continue;
        }
        let rel = fd.filename.to_vec().join("/");
        if multi_file {
            files.push(format!("{top}/{rel}"));
        } else {
            files.push(rel.clone());
        }
        entries.push(FileEntry { index, path: rel, size: fd.len });
    }
    Some(TorrentInfo { info_hash, name, private, total_bytes, multi_file, files, entries, trackers })
}

/// Validate a file selection against a torrent: sorted, deduped, only real
/// (non-padding) file ids, not empty. Selecting every file maps to None (= all).
pub fn normalize_selection(info: &TorrentInfo, sel: Option<&[usize]>) -> Result<Option<Vec<usize>>, String> {
    let Some(sel) = sel else { return Ok(None) };
    let mut v = sel.to_vec();
    v.sort_unstable();
    v.dedup();
    if v.is_empty() {
        return Err("no files selected".into());
    }
    if let Some(bad) = v.iter().find(|i| !info.entries.iter().any(|e| e.index == **i)) {
        return Err(format!("file {bad} is not in this torrent"));
    }
    if v.len() == info.entries.len() {
        return Ok(None);
    }
    Ok(Some(v))
}

fn picked(sel: Option<&[usize]>, index: usize) -> bool {
    sel.is_none_or(|s| s.contains(&index))
}

/// Bytes of the selected files (None = whole torrent).
pub fn selected_bytes(info: &TorrentInfo, sel: Option<&[usize]>) -> u64 {
    match sel {
        None => info.total_bytes,
        Some(_) => info.entries.iter().filter(|e| picked(sel, e.index)).map(|e| e.size).sum(),
    }
}

/// `files` entries (download-dir relative) of the selected files.
pub fn selected_paths(info: &TorrentInfo, sel: Option<&[usize]>) -> Vec<String> {
    info.entries.iter().zip(&info.files).filter(|(e, _)| picked(sel, e.index)).map(|(_, f)| f.clone()).collect()
}

pub fn selected_count(info: &TorrentInfo, sel: Option<&[usize]>) -> usize {
    info.entries.iter().filter(|e| picked(sel, e.index)).count()
}

/// Most files `file_progress` lists; the rest are only counted, so a torrent
/// with thousands of files stays cheap to show.
pub const FILE_LIST_CAP: usize = 200;

/// The first `cap` files in torrent order with their progress. `have` is
/// librqbit's bytes on disk per file id (`TorrentStats::file_progress`, padding
/// files counted). A file it does not cover (torrent not in the session, or
/// still checking) counts as done when `complete` and picked, else as not
/// started.
pub fn file_progress(info: &TorrentInfo, sel: Option<&[usize]>, have: Option<&[u64]>, complete: bool, cap: usize) -> FileList {
    let files = info
        .entries
        .iter()
        .take(cap)
        .map(|e| {
            let selected = picked(sel, e.index);
            let done = match have.and_then(|h| h.get(e.index)) {
                Some(d) => (*d).min(e.size),
                None if complete && selected => e.size,
                None => 0,
            };
            FileProgress { path: e.path.clone(), size: e.size, done, selected }
        })
        .collect();
    FileList { files, total: info.entries.len() }
}

/// librqbit creates every file of a torrent, picked or not. Once the picked
/// files are done, delete the unpicked ones that stayed empty (and folders
/// left empty by that) under `dir`, the download folder. Files holding data
/// (a piece shared with a picked file) stay. Returns how many were deleted.
pub fn prune_unselected(dir: &Path, info: &TorrentInfo, sel: Option<&[usize]>) -> usize {
    let mut n = 0;
    for (e, rel) in info.entries.iter().zip(&info.files) {
        if picked(sel, e.index) || !rel.split('/').all(is_safe_component) {
            continue;
        }
        let path = dir.join(rel);
        let empty = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == 0);
        if !empty || std::fs::remove_file(&path).is_err() {
            continue;
        }
        n += 1;
        let mut d = path.parent();
        while let Some(p) = d.filter(|p| *p != dir && p.starts_with(dir)) {
            if std::fs::remove_dir(p).is_err() {
                break;
            }
            d = p.parent();
        }
    }
    n
}

/// The folder a multi-file torrent is written into: its own name when that is
/// a single safe path component, the info hash otherwise.
pub fn folder_name(name: Option<&str>, id: &str) -> String {
    match name {
        Some(n) if is_safe_component(n) => n.to_string(),
        _ => id.to_string(),
    }
}

fn is_safe_component(n: &str) -> bool {
    if n.is_empty() || n.contains('/') || n.contains('\\') || n.contains('\0') {
        return false;
    }
    let mut c = Path::new(n).components();
    matches!((c.next(), c.next()), (Some(Component::Normal(_)), None))
}

/// librqbit writes file paths relative to the output folder without the
/// torrent's own folder, so a multi-file torrent gets `dir/<name>`.
pub fn output_folder(dir: &Path, name: Option<&str>, multi_file: bool, id: &str) -> PathBuf {
    if multi_file { dir.join(folder_name(name, id)) } else { dir.to_path_buf() }
}

/// What "Open" opens for a torrent in `dir`: a multi-file torrent's folder,
/// a single-file torrent's file (its folder when the name is not a plain
/// file name).
pub fn content_path(dir: &Path, info: &TorrentInfo) -> PathBuf {
    if info.multi_file {
        return output_folder(dir, info.name.as_deref(), true, &info.info_hash);
    }
    match info.files.first() {
        Some(f) if is_safe_component(f) => dir.join(f),
        _ => dir.to_path_buf(),
    }
}

pub fn normalize_hash(s: &str) -> Option<String> {
    let s = s.trim();
    if s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(s.to_ascii_lowercase());
    }
    None
}

pub fn id20(hex: &str) -> Option<Id20> {
    Id20::from_str(hex).ok()
}

pub fn magnet_hash(magnet: &str) -> Option<String> {
    librqbit::Magnet::parse(magnet).ok()?.as_id20().map(|i| i.as_string())
}

pub fn magnet_trackers(magnet: &str) -> Vec<String> {
    librqbit::Magnet::parse(magnet).map(|m| m.trackers).unwrap_or_default()
}

/// BEP 9 `x.pe` peer hints (`host:port`, IP literals only).
pub fn magnet_peers(magnet: &str) -> Vec<SocketAddr> {
    let Ok(u) = url::Url::parse(magnet) else { return vec![] };
    u.query_pairs().filter(|(k, _)| k == "x.pe").filter_map(|(_, v)| v.parse::<SocketAddr>().ok()).collect()
}

/// Whether a torrent announcing to `have` (librqbit's parsed URLs) lacks any
/// of `want`. URLs librqbit cannot parse are skipped: it drops them on add, so
/// they would never show up in `have` and force a re-add on every start.
pub fn lacks_tracker(have: &[String], want: &[String]) -> bool {
    want.iter().filter_map(|t| url::Url::parse(t.trim()).ok()).any(|u| !have.iter().any(|x| x == u.as_str()))
}

/// Append extra announce URLs (skipping ones already present).
pub fn append_trackers(magnet: &str, extra: &[String]) -> String {
    let have = magnet_trackers(magnet);
    let mut out = magnet.to_string();
    for t in extra {
        if t.is_empty() || have.iter().any(|h| h == t) {
            continue;
        }
        out.push(if out.contains('?') { '&' } else { '?' });
        out.push_str("tr=");
        out.push_str(&urlencoding::encode(t));
    }
    out
}

pub fn build_magnet(hash: &str, name: Option<&str>, trackers: &[String]) -> String {
    let mut m = format!("magnet:?xt=urn:btih:{hash}");
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        m.push_str("&dn=");
        m.push_str(&urlencoding::encode(n));
    }
    append_trackers(&m, trackers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lacks_tracker_ignores_unparsable_and_matches_normalized() {
        let have = vec!["udp://t.example:80/announce".to_string(), "http://h.example/announce".to_string()];
        assert!(!lacks_tracker(&have, &[]));
        assert!(!lacks_tracker(&have, &["udp://t.example:80/announce".into()]));
        // librqbit stores the normalized form ("http://h.example" -> ".../")
        assert!(!lacks_tracker(&["http://h.example/".to_string()], &["http://h.example".into()]));
        // garbage never reaches librqbit: not "missing"
        assert!(!lacks_tracker(&have, &["not a url".into(), "".into()]));
        assert!(lacks_tracker(&have, &["udp://new.example:1337/announce".into()]));
    }

    #[test]
    fn magnet_helpers() {
        let h = "0123456789abcdef0123456789abcdef01234567";
        let m = build_magnet(h, Some("a b"), &["udp://t.example:80/announce".into()]);
        assert_eq!(magnet_hash(&m).as_deref(), Some(h));
        assert_eq!(magnet_trackers(&m), vec!["udp://t.example:80/announce".to_string()]);
        let m2 = append_trackers(&m, &["udp://t.example:80/announce".into(), "http://x/a".into()]);
        assert_eq!(magnet_trackers(&m2).len(), 2);
        let m3 = format!("{m}&x.pe=127.0.0.1:6881");
        assert_eq!(magnet_peers(&m3), vec!["127.0.0.1:6881".parse().unwrap()]);
        assert!(normalize_hash("ABCDEF0123456789abcdef0123456789ABCDEF01").is_some());
        assert!(normalize_hash("xyz").is_none());
    }

    #[test]
    fn folders() {
        assert_eq!(output_folder(Path::new("/d"), Some("Show"), true, "id"), PathBuf::from("/d/Show"));
        assert_eq!(output_folder(Path::new("/d"), Some("../x"), true, "id"), PathBuf::from("/d/id"));
        assert_eq!(output_folder(Path::new("/d"), Some("f.mkv"), false, "id"), PathBuf::from("/d"));
        let info = |multi_file, name: &str, files: &[&str]| TorrentInfo {
            info_hash: "id".into(),
            name: Some(name.into()),
            private: false,
            total_bytes: 0,
            multi_file,
            files: files.iter().map(|f| f.to_string()).collect(),
            entries: vec![],
            trackers: vec![],
        };
        let d = Path::new("/d");
        assert_eq!(content_path(d, &info(true, "Show", &["Show/a.mkv", "Show/b.mkv"])), PathBuf::from("/d/Show"));
        assert_eq!(content_path(d, &info(true, "../x", &["id/a.mkv"])), PathBuf::from("/d/id"));
        assert_eq!(content_path(d, &info(false, "f.mkv", &["f.mkv"])), PathBuf::from("/d/f.mkv"));
        assert_eq!(content_path(d, &info(false, "..", &[".."])), PathBuf::from("/d"));
    }

    #[test]
    fn selections_use_librqbit_ids() {
        // id 1 is a padding file: not listed, not selectable.
        let e = |index, path: &str, size| FileEntry { index, path: path.into(), size };
        let info = TorrentInfo {
            info_hash: "a".repeat(40),
            name: Some("T".into()),
            private: false,
            total_bytes: 60,
            multi_file: true,
            files: vec!["T/a".into(), "T/b".into(), "T/c".into()],
            entries: vec![e(0, "a", 10), e(2, "b", 20), e(3, "c", 30)],
            trackers: vec![],
        };
        assert_eq!(normalize_selection(&info, None), Ok(None));
        assert_eq!(normalize_selection(&info, Some(&[3, 0, 3])), Ok(Some(vec![0, 3])));
        assert_eq!(normalize_selection(&info, Some(&[0, 2, 3])), Ok(None));
        assert!(normalize_selection(&info, Some(&[])).is_err());
        assert!(normalize_selection(&info, Some(&[1])).is_err());
        assert!(normalize_selection(&info, Some(&[9])).is_err());
        assert_eq!(selected_bytes(&info, Some(&[0, 3])), 40);
        assert_eq!(selected_bytes(&info, None), 60);
        assert_eq!(selected_paths(&info, Some(&[2])), vec!["T/b".to_string()]);
        assert_eq!(selected_count(&info, Some(&[2, 3])), 2);
    }

    #[test]
    fn file_progress_maps_librqbit_ids_selection_and_the_cap() {
        // id 1 is a padding file: librqbit's per-file bytes count it, the list does not.
        let e = |index, path: &str, size| FileEntry { index, path: path.into(), size };
        let info = TorrentInfo {
            info_hash: "a".repeat(40),
            name: Some("T".into()),
            private: false,
            total_bytes: 60,
            multi_file: true,
            files: vec!["T/a".into(), "T/d/b".into(), "T/c".into()],
            entries: vec![e(0, "a", 10), e(2, "d/b", 20), e(3, "c", 30)],
            trackers: vec![],
        };
        let f = |path: &str, size, done, selected| FileProgress { path: path.into(), size, done, selected };
        // live: bytes by librqbit id (the padding's 5 is skipped), clamped to the size
        let l = file_progress(&info, Some(&[0, 3]), Some(&[10, 5, 4, 12]), false, FILE_LIST_CAP);
        assert_eq!(l.files, vec![f("a", 10, 10, true), f("d/b", 20, 4, false), f("c", 30, 12, true)]);
        assert_eq!(l.total, 3);
        assert_eq!(file_progress(&info, None, Some(&[99, 0, 0, 0]), false, 9).files[0].done, 10);
        // not in the session: a finished torrent has its picked files, others none
        let l = file_progress(&info, Some(&[2]), None, true, FILE_LIST_CAP);
        assert_eq!(l.files.iter().map(|x| x.done).collect::<Vec<_>>(), vec![0, 20, 0]);
        let l = file_progress(&info, None, None, false, FILE_LIST_CAP);
        assert!(l.files.iter().all(|x| x.done == 0 && x.selected));
        // still checking (no per-file bytes yet) counts like not in the session
        assert_eq!(file_progress(&info, None, Some(&[]), true, FILE_LIST_CAP).files[2].done, 30);

        // a big torrent lists the first `cap` files and counts the rest
        let many: Vec<FileEntry> = (0..450).map(|i| e(i, &format!("f{i}"), 1)).collect();
        let big = TorrentInfo { files: many.iter().map(|x| format!("T/{}", x.path)).collect(), entries: many, total_bytes: 450, ..info };
        let l = file_progress(&big, None, Some(&[1; 450]), false, FILE_LIST_CAP);
        assert_eq!((l.files.len(), l.total), (200, 450));
        assert_eq!(l.files.last().unwrap().path, "f199", "torrent order");
    }

    #[test]
    fn unpicked_empty_files_are_deleted() {
        let dir = std::env::temp_dir().join(format!("torust-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let e = |index, path: &str| FileEntry { index, path: path.into(), size: 10 };
        let info = TorrentInfo {
            info_hash: "a".repeat(40),
            name: Some("T".into()),
            private: false,
            total_bytes: 50,
            multi_file: true,
            files: vec!["T/a".into(), "T/b".into(), "T/x/c".into(), "T/y/d".into(), "T/../e".into()],
            entries: vec![e(0, "a"), e(1, "b"), e(2, "x/c"), e(3, "y/d"), e(4, "../e")],
            trackers: vec![],
        };
        std::fs::create_dir_all(dir.join("T/x")).unwrap();
        std::fs::create_dir_all(dir.join("T/y")).unwrap();
        std::fs::write(dir.join("T/a"), b"picked").unwrap();
        std::fs::write(dir.join("T/b"), b"").unwrap(); // unpicked, empty
        std::fs::write(dir.join("T/x/c"), b"").unwrap(); // unpicked, empty, alone in x
        std::fs::write(dir.join("T/y/d"), b"edge").unwrap(); // unpicked, shares a piece
        std::fs::write(dir.join("e"), b"").unwrap(); // outside the torrent folder
        // every file picked: nothing to do
        assert_eq!(prune_unselected(&dir, &info, None), 0);
        assert_eq!(prune_unselected(&dir, &info, Some(&[0])), 2);
        assert!(dir.join("T/a").exists() && dir.join("T/y/d").exists() && dir.join("e").exists());
        assert!(!dir.join("T/b").exists() && !dir.join("T/x").exists(), "empty folder left by it goes too");
        assert!(dir.join("T").is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
