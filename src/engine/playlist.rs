//! playlist.m3u for finished downloads (ports download/playlist.ts).
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::Path;

const MEDIA_EXTENSIONS: &[&str] = &[
    "aac", "aiff", "avi", "flac", "flv", "m2ts", "m4a", "m4v", "mka", "mkv", "mov", "mp3", "mp4", "mpeg", "mpg",
    "oga", "ogg", "ogv", "opus", "wav", "webm", "wma", "wmv",
];

fn is_media(file: &str) -> bool {
    let base = file.rsplit('/').next().unwrap_or(file);
    match base.rfind('.') {
        Some(i) if i > 0 => MEDIA_EXTENSIONS.contains(&base[i + 1..].to_ascii_lowercase().as_str()),
        _ => false,
    }
}

/// Natural, case-insensitive order (Intl.Collator numeric/base), ties broken
/// by plain byte order.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    natord::compare_ignore_case(a, b).then_with(|| a.cmp(b))
}

/// Group media under each ancestor folder of the torrent's files; every folder
/// with >= 2 media files gets `<dir>/playlist.m3u`. Keys are relative paths.
pub fn build_playlists(file_paths: &[String]) -> BTreeMap<String, String> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let files: Vec<String> = {
        let mut seen = HashSet::new();
        file_paths.iter().map(|f| f.replace(std::path::MAIN_SEPARATOR, "/")).filter(|f| seen.insert(f.clone())).collect()
    };
    for file in &files {
        let parts: Vec<&str> = file.split('/').collect();
        let bad_char = file.chars().any(|c| c == '\\' || (c as u32) < 0x20);
        let drive = file.len() >= 2 && file.as_bytes()[0].is_ascii_alphabetic() && file.as_bytes()[1] == b':';
        if bad_char || drive || parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
            continue;
        }
        if !is_media(file) {
            continue;
        }
        for i in 1..parts.len() {
            groups.entry(parts[..i].join("/")).or_default().push(parts[i..].join("/"));
        }
    }
    let occupied: HashSet<String> = files.iter().map(|f| f.to_lowercase()).collect();
    let mut out = BTreeMap::new();
    for (dir, mut entries) in groups {
        let target = format!("{dir}/playlist.m3u");
        if entries.len() < 2 || occupied.contains(&target.to_lowercase()) {
            continue;
        }
        entries.sort_by(|a, b| natural_cmp(a, b));
        let lines: Vec<String> = entries.iter().map(|e| format!("./{e}")).collect();
        out.insert(target, format!("#EXTM3U\n{}\n", lines.join("\n")));
    }
    out
}

/// Create playlists inside existing folders under `download_dir` only; never
/// overwrite an existing file (user playlists survive), never mkdir.
pub fn write_playlists(download_dir: &Path, file_paths: &[String]) {
    let playlists = build_playlists(file_paths);
    if playlists.is_empty() {
        return;
    }
    let Ok(root) = std::fs::canonicalize(download_dir) else { return };
    for (rel, content) in playlists {
        let target = root.join(&rel);
        let Some(parent) = target.parent() else { continue };
        let Ok(parent) = std::fs::canonicalize(parent) else { continue };
        match parent.strip_prefix(&root) {
            Ok(inside) if !inside.as_os_str().is_empty() => {}
            _ => continue,
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(parent.join("playlist.m3u")) {
            let _ = f.write_all(content.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn natural_order() {
        let p = build_playlists(&s(&["Show/Ep 10.mkv", "Show/ep 2.mkv", "Show/Ep 1.mkv", "Show/notes.txt"]));
        assert_eq!(p.len(), 1);
        assert_eq!(p["Show/playlist.m3u"], "#EXTM3U\n./Ep 1.mkv\n./ep 2.mkv\n./Ep 10.mkv\n");
    }

    #[test]
    fn nested_course_and_skips() {
        let p = build_playlists(&s(&[
            "Course/Module 1/1.mp4",
            "Course/Module 1/2.mp4",
            "Course/Module 2/1.mp4",
            "Single/one.mp3",
            "Bad/../x.mp4",
            "Bad/y\n.mp4",
        ]));
        let keys: Vec<&String> = p.keys().collect();
        assert_eq!(keys, vec!["Course/Module 1/playlist.m3u", "Course/playlist.m3u"]);
        assert_eq!(p["Course/playlist.m3u"], "#EXTM3U\n./Module 1/1.mp4\n./Module 1/2.mp4\n./Module 2/1.mp4\n");
    }

    #[test]
    fn keeps_torrent_supplied_playlist() {
        let p = build_playlists(&s(&["A/1.mp3", "A/2.mp3", "A/Playlist.M3U"]));
        assert!(p.is_empty());
    }

    #[test]
    fn writes_without_overwrite() {
        let root = std::env::temp_dir().join(format!("torlink-pl-{}-{}", std::process::id(), crate::util::format::now_unix_ms()));
        std::fs::create_dir_all(root.join("A")).unwrap();
        std::fs::create_dir_all(root.join("B")).unwrap();
        std::fs::write(root.join("B/playlist.m3u"), "mine").unwrap();
        write_playlists(&root, &s(&["A/1.mp3", "A/2.mp3", "B/1.mp3", "B/2.mp3", "C/1.mp3", "C/2.mp3"]));
        assert!(std::fs::read_to_string(root.join("A/playlist.m3u")).unwrap().starts_with("#EXTM3U"));
        assert_eq!(std::fs::read_to_string(root.join("B/playlist.m3u")).unwrap(), "mine");
        assert!(!root.join("C").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
