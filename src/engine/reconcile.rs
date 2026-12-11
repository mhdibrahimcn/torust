//! Clean a loaded queue (ports download/reconcile.ts).
use crate::types::{DownloadStatus, QueueItem};
use std::collections::HashSet;

/// Drop dupes / empty ids / completed rows, zero live stats. Progress written
/// by the TS version (0-100) is scaled to 0..=1.
pub fn reconcile_queue(items: Vec<QueueItem>) -> Vec<QueueItem> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for mut it in items {
        if it.id.is_empty() || !seen.insert(it.id.clone()) {
            continue;
        }
        if it.status == DownloadStatus::Completed {
            continue;
        }
        it.speed = 0;
        it.peers = 0;
        it.eta = None;
        it.tracker_error = None;
        if it.progress > 1.0 {
            it.progress = (it.progress / 100.0).min(1.0);
        }
        if !it.progress.is_finite() || it.progress < 0.0 {
            it.progress = 0.0;
        }
        out.push(it);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, status: DownloadStatus) -> QueueItem {
        QueueItem {
            id: id.into(),
            name: id.into(),
            source: None,
            magnet: String::new(),
            dir: "/d".into(),
            status,
            progress: 0.0,
            total_bytes: 0,
            downloaded_bytes: 0,
            speed: 500,
            peers: 4,
            peers_found: 0,
            eta: Some(9),
            files: None,
            error: None,
            added_at: 0,
            seed_time_ms: None,
            private: None,
            tracker_error: Some("x".into()),
        }
    }

    #[test]
    fn reconciles() {
        let mut legacy = item("c", DownloadStatus::Paused);
        legacy.progress = 42.0;
        let out = reconcile_queue(vec![
            item("a", DownloadStatus::Downloading),
            item("a", DownloadStatus::Failed),
            item("", DownloadStatus::Queued),
            item("b", DownloadStatus::Completed),
            legacy,
            item("d", DownloadStatus::Failed),
            item("e", DownloadStatus::Queued),
        ]);
        let ids: Vec<(&str, DownloadStatus)> = out.iter().map(|i| (i.id.as_str(), i.status)).collect();
        assert_eq!(
            ids,
            vec![("a", DownloadStatus::Downloading), ("c", DownloadStatus::Paused), ("d", DownloadStatus::Failed), ("e", DownloadStatus::Queued)]
        );
        assert!(out.iter().all(|i| i.speed == 0 && i.peers == 0 && i.eta.is_none() && i.tracker_error.is_none()));
        assert!((out[1].progress - 0.42).abs() < 1e-9);
    }
}
