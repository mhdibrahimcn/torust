//! Local stand-ins for two sources helpers being written in parallel.
//! TODO: switch callers to `crate::sources::dedupe::dedupe` and
//! `crate::sources::resolve_torrent_path` once they land, then delete this file.
use crate::types::TorrentResult;
use std::path::PathBuf;

/// TODO: replace with `crate::sources::dedupe::dedupe`.
/// One row per info hash; healthiest wins, losers' trackers/fields fold in.
pub fn dedupe(list: Vec<TorrentResult>) -> Vec<TorrentResult> {
    let mut order: Vec<String> = Vec::new();
    let mut by: std::collections::HashMap<String, TorrentResult> = Default::default();
    for r in list {
        match by.remove(&r.info_hash) {
            Some(existing) => {
                let key = r.info_hash.clone();
                by.insert(key, merge(existing, r));
            }
            None => {
                order.push(r.info_hash.clone());
                by.insert(r.info_hash.clone(), r);
            }
        }
    }
    order.into_iter().filter_map(|k| by.remove(&k)).collect()
}

fn merge(a: TorrentResult, b: TorrentResult) -> TorrentResult {
    let (mut win, lost) = if b.seeders > a.seeders { (b, a) } else { (a, b) };
    if win.magnet.is_empty() {
        win.magnet = lost.magnet.clone();
    } else if !lost.magnet.is_empty() {
        for tr in lost.magnet.split('&').filter(|p| p.starts_with("tr=")) {
            if !win.magnet.split('&').any(|p| p == tr) {
                win.magnet.push('&');
                win.magnet.push_str(tr);
            }
        }
    }
    win.num_files = win.num_files.or(lost.num_files);
    win.added = win.added.or(lost.added);
    win.link = win.link.or(lost.link);
    win
}

/// TODO: replace with `crate::sources::resolve_torrent_path`.
/// Dropped/pasted text -> a .torrent path (quotes, `\ ` escapes, file:// URIs,
/// `~`). None when it isn't a .torrent path at all. Existence isn't checked.
pub fn resolve_torrent_path(raw: &str) -> Option<PathBuf> {
    let mut s = raw.trim();
    if s.len() >= 2 {
        let f = s.as_bytes()[0];
        if (f == b'"' || f == b'\'') && s.as_bytes()[s.len() - 1] == f {
            s = s[1..s.len() - 1].trim();
        }
    }
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    let from_url = if lower.starts_with("file://") {
        let rest = &s[7..];
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        if !rest.starts_with('/') {
            return None;
        }
        Some(urlencoding::decode(rest).ok()?.into_owned())
    } else {
        None
    };
    let bare = match &from_url {
        Some(p) => p.clone(),
        None if cfg!(windows) => s.to_string(),
        None => {
            let mut out = String::new();
            let mut it = s.chars();
            while let Some(c) = it.next() {
                if c == '\\' {
                    if let Some(n) = it.next() {
                        out.push(n);
                    }
                } else {
                    out.push(c);
                }
            }
            out
        }
    };
    if !bare.to_ascii_lowercase().ends_with(".torrent") {
        return None;
    }
    if from_url.is_some() {
        return Some(PathBuf::from(bare));
    }
    if bare == "~" || bare.starts_with("~/") {
        return Some(crate::config::home().join(bare.trim_start_matches('~').trim_start_matches('/')));
    }
    Some(PathBuf::from(bare))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn torrent_paths() {
        assert_eq!(resolve_torrent_path("'/tmp/a b.torrent' "), Some(PathBuf::from("/tmp/a b.torrent")));
        assert_eq!(resolve_torrent_path("/tmp/My\\ Files/x.torrent"), Some(PathBuf::from("/tmp/My Files/x.torrent")));
        assert_eq!(resolve_torrent_path("file:///tmp/a%20b.torrent"), Some(PathBuf::from("/tmp/a b.torrent")));
        assert_eq!(resolve_torrent_path("ubuntu iso"), None);
    }
    #[test]
    fn dedupe_keeps_healthiest() {
        let a = TorrentResult { info_hash: "x".into(), seeders: 1, magnet: "magnet:?xt=urn:btih:x&tr=a".into(), source: "a".into(), ..Default::default() };
        let b = TorrentResult { info_hash: "x".into(), seeders: 5, magnet: "magnet:?xt=urn:btih:x&tr=b".into(), source: "b".into(), added: Some(3), ..Default::default() };
        let out = dedupe(vec![a, b]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source, "b");
        assert!(out[0].magnet.contains("tr=a"));
    }
}
