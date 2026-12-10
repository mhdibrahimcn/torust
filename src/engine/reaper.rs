//! Seed-time limits (ports daemon/seed-reaper.ts). The tick lives in the queue.
use crate::types::{HistoryItem, SeedItem, SeedStatus};
use std::collections::HashMap;

/// Reaper check interval.
pub const CHECK_MS: u64 = 30_000;

/// Per-torrent limit beats the daemon-wide one; 0 / None = no limit.
pub fn seed_limit_for(own: Option<u64>, daemon_wide: Option<u64>) -> u64 {
    own.or(daemon_wide).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueSeed {
    pub id: String,
    pub name: String,
    pub dir: String,
}

/// Actively seeding torrents whose completion (history.completedAt) is older
/// than their limit. Unknown completion counts as "just finished".
pub fn due_seeds(seeds: &[SeedItem], history: &[HistoryItem], daemon_wide: Option<u64>, now_ms: i64) -> Vec<DueSeed> {
    let h: HashMap<&str, &HistoryItem> = history.iter().map(|x| (x.id.as_str(), x)).collect();
    let mut out = Vec::new();
    for s in seeds {
        if s.status != SeedStatus::Seeding {
            continue;
        }
        let hi = h.get(s.id.as_str());
        let limit = seed_limit_for(hi.and_then(|x| x.seed_time_ms), daemon_wide);
        if limit == 0 {
            continue;
        }
        let since = hi.map(|x| x.completed_at).unwrap_or(now_ms);
        if now_ms - since >= limit as i64 {
            out.push(DueSeed { id: s.id.clone(), name: s.name.clone(), dir: s.dir.clone() });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(id: &str, status: SeedStatus) -> SeedItem {
        SeedItem {
            id: id.into(),
            name: format!("n{id}"),
            source: None,
            magnet: String::new(),
            dir: "/d".into(),
            size_bytes: 0,
            status,
            upload_speed: 0,
            uploaded: 0,
            peers: 0,
            tracker_error: None,
        }
    }
    fn hist(id: &str, completed_at: i64, own: Option<u64>) -> HistoryItem {
        HistoryItem {
            id: id.into(),
            name: id.into(),
            source: None,
            magnet: String::new(),
            dir: "/d".into(),
            size_bytes: 0,
            files: None,
            completed_at,
            seed_time_ms: own,
            private: None,
        }
    }

    #[test]
    fn limits() {
        assert_eq!(seed_limit_for(Some(5), Some(9)), 5);
        assert_eq!(seed_limit_for(Some(0), Some(9)), 0);
        assert_eq!(seed_limit_for(None, Some(9)), 9);
        assert_eq!(seed_limit_for(None, None), 0);
    }

    #[test]
    fn due() {
        let now = 1_000_000;
        let seeds = vec![
            seed("old", SeedStatus::Seeding),
            seed("fresh", SeedStatus::Seeding),
            seed("never", SeedStatus::Seeding),
            seed("own", SeedStatus::Seeding),
            seed("paused", SeedStatus::Paused),
            seed("nohist", SeedStatus::Seeding),
        ];
        let history = vec![
            hist("old", now - 10_000, None),
            hist("fresh", now - 10, None),
            hist("never", now - 10_000_000, Some(0)),
            hist("own", now - 100, Some(50)),
            hist("paused", 0, None),
        ];
        let ids: Vec<String> = due_seeds(&seeds, &history, Some(1000), now).into_iter().map(|d| d.id).collect();
        assert_eq!(ids, vec!["old", "own"]);
        let ids: Vec<String> = due_seeds(&seeds, &history, None, now).into_iter().map(|d| d.id).collect();
        assert_eq!(ids, vec!["own"]);
    }
}
