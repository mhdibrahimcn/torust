//! Port of ui/dedupe.ts (+ defaultOrder from ui/sort.ts). One row per torrent:
//! the healthiest row wins and the rows it beats are folded into it (their
//! trackers; numFiles/added where the winner has none; a .torrent link).
use super::magnet::merge_magnet_trackers;
use crate::types::TorrentResult;
use std::collections::HashMap;

fn merge(a: TorrentResult, b: TorrentResult) -> TorrentResult {
    let (win, lost) = if b.seeders > a.seeders { (b, a) } else { (a, b) };
    let magnet = if win.magnet.is_empty() { lost.magnet.clone() } else { merge_magnet_trackers(&win.magnet, &[&lost.magnet]) };
    TorrentResult {
        magnet,
        num_files: win.num_files.or(lost.num_files),
        added: win.added.or(lost.added),
        link: win.link.clone().or(lost.link),
        ..win
    }
}

/// Merge rows sharing an info hash; first-seen order is kept.
pub fn dedupe_results(list: Vec<TorrentResult>) -> Vec<TorrentResult> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<TorrentResult> = Vec::with_capacity(list.len());
    for r in list {
        match index.get(&r.info_hash) {
            Some(&i) => {
                let existing = std::mem::take(&mut out[i]);
                out[i] = merge(existing, r);
            }
            None => {
                index.insert(r.info_hash.clone(), out.len());
                out.push(r);
            }
        }
    }
    out
}

/// torlink's default order: most seeders first, then newest (stable).
pub fn default_order(list: &mut [TorrentResult]) {
    list.sort_by(|a, b| b.seeders.cmp(&a.seeders).then_with(|| b.added.unwrap_or(0).cmp(&a.added.unwrap_or(0))));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(hash: &str, seeders: u32, magnet: &str, src: &str) -> TorrentResult {
        TorrentResult { info_hash: hash.into(), name: hash.into(), seeders, magnet: magnet.into(), source: src.into(), ..Default::default() }
    }

    #[test]
    fn merges() {
        let a = row("h", 5, "magnet:?xt=urn:btih:h&tr=udp%3A%2F%2Fa", "eztv");
        let mut b = row("h", 10, "magnet:?xt=urn:btih:h&tr=udp%3A%2F%2Fb", "tpb-tv");
        b.added = None;
        let mut a2 = a.clone();
        a2.num_files = Some(3);
        a2.added = Some(7);
        let out = dedupe_results(vec![a2, row("x", 1, "", "yts"), b]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].source, "tpb-tv");
        assert_eq!(out[0].magnet, "magnet:?xt=urn:btih:h&tr=udp%3A%2F%2Fb&tr=udp%3A%2F%2Fa");
        assert_eq!((out[0].num_files, out[0].added), (Some(3), Some(7)));

        let mut linked = row("k", 50, "", "custom:x");
        linked.link = Some("https://x/1.torrent".into());
        let out = dedupe_results(vec![linked, row("k", 1, "magnet:?xt=urn:btih:k", "yts")]);
        assert_eq!(out[0].magnet, "magnet:?xt=urn:btih:k");
        assert_eq!(out[0].link.as_deref(), Some("https://x/1.torrent"));

        let mut l = vec![row("a", 1, "", "s"), row("b", 3, "", "s"), row("c", 1, "", "s")];
        l[2].added = Some(9);
        default_order(&mut l);
        assert_eq!(l.iter().map(|r| r.info_hash.as_str()).collect::<String>(), "bca");
    }
}
