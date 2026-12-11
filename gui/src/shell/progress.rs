//! Download progress on the app icon: one bar for everything unfinished.
//!
//! - macOS: the Dock icon is drawn dimmed with the colored icon filling it
//!   from the bottom, a badge counts the downloads running, and the Dock
//!   bounces once when everything has finished.
//! - Windows: the taskbar button's progress (ITaskbarList3): green while
//!   anything downloads, yellow when all is paused or queued, red when
//!   nothing downloads and something failed.
//! - Linux: the Unity LauncherEntry D-Bus signal (Ubuntu dock, KDE, Plank),
//!   sent from a background thread.
//!
//! Like the tray, an `IconProgress` is derived from the state after every
//! update and applied only when it changed. The fraction is whole percent,
//! and while the bar shows, changes are applied at most twice a second
//! (showing and clearing it are not held back).
use std::time::{Duration, Instant};
use torust::http::{HttpItem, HttpStatus};
use torust::types::{DownloadStatus, QueueItem};

#[cfg(any(target_os = "macos", test))]
mod fill;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;

/// Bytes and counts over the unfinished downloads (torrents and direct).
/// Seeding and finished ones are not in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Overall {
    /// Bytes done, over the items with a known size.
    pub done: u64,
    /// Their total size.
    pub total: u64,
    /// Downloading (or checking), queued, paused or failed.
    pub unfinished: usize,
    /// Moving data now: torrents downloading or checking, direct downloads running.
    pub downloading: usize,
    /// Failed (and not retried yet).
    pub failed: usize,
}

/// Sum up the downloads. A failed one counts toward the bytes only when it
/// kept partial data (retrying continues from there); one with an unknown
/// size (a magnet still fetching its file list, a server that sent no
/// length) counts toward the totals but not the bytes.
pub fn overall(torrents: &[QueueItem], direct: &[HttpItem]) -> Overall {
    let mut o = Overall::default();
    let mut add = |running: bool, failed: bool, done: u64, total: Option<u64>| {
        o.unfinished += 1;
        o.downloading += running as usize;
        o.failed += failed as usize;
        if let Some(t) = total.filter(|t| *t > 0) {
            if !failed || done > 0 {
                // A server can claim any length: saturate, never wrap.
                o.done = o.done.saturating_add(done.min(t));
                o.total = o.total.saturating_add(t);
            }
        }
    };
    for t in torrents {
        if t.status != DownloadStatus::Completed {
            add(t.status == DownloadStatus::Downloading, t.status == DownloadStatus::Failed, t.downloaded_bytes, Some(t.total_bytes));
        }
    }
    for h in direct {
        if h.status != HttpStatus::Completed {
            add(h.status == HttpStatus::Running, h.status == HttpStatus::Failed, h.downloaded, h.total);
        }
    }
    o
}

/// The bar's color on Windows (macOS and Linux show no tone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Something downloads (green).
    Normal,
    /// Nothing downloads; everything left is paused or queued (yellow).
    Paused,
    /// Nothing downloads and something failed (red).
    Error,
}

/// What the app icon shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IconProgress {
    /// Nothing unfinished: the plain icon.
    #[default]
    Idle,
    Bar {
        /// Whole percent done, 0..=100.
        percent: u8,
        /// Downloads running (the Dock badge and the Linux count).
        downloading: u32,
        tone: Tone,
    },
}

impl IconProgress {
    pub fn of(o: &Overall) -> Self {
        if o.unfinished == 0 {
            return Self::Idle;
        }
        // Rounded down: 100 only once every byte is there.
        let percent = match o.total {
            0 => 0,
            t => (u128::from(o.done.min(t)) * 100 / u128::from(t)) as u8,
        };
        let tone = match (o.downloading, o.failed) {
            (0, 0) => Tone::Paused,
            (0, _) => Tone::Error,
            _ => Tone::Normal,
        };
        Self::Bar { percent, downloading: u32::try_from(o.downloading).unwrap_or(u32::MAX), tone }
    }

    #[cfg(test)]
    fn percent(self) -> Option<u8> {
        match self {
            Self::Idle => None,
            Self::Bar { percent, .. } => Some(percent),
        }
    }
}

/// A change to a shown bar waits this long after the last one.
pub const MIN_GAP: Duration = Duration::from_millis(500);

/// How to apply `next` over `shown` (applied at `last`): None = not now,
/// Some(bounce) = apply, and bounce the Dock icon when everything just
/// finished (`finished`: a download finished in this update; removing or
/// pausing the last one is not "finished").
fn plan(shown: IconProgress, last: Option<Instant>, next: IconProgress, finished: bool, now: Instant) -> Option<bool> {
    if next == shown {
        return None;
    }
    // The percent, the badge, the color: at most twice a second.
    let bar_to_bar = shown != IconProgress::Idle && next != IconProgress::Idle;
    if bar_to_bar && last.is_some_and(|t| now.saturating_duration_since(t) < MIN_GAP) {
        return None;
    }
    Some(finished && next == IconProgress::Idle && shown != IconProgress::Idle)
}

/// The app icon's progress (main thread only: AppKit and the taskbar's COM
/// object live there).
pub struct ProgressIcon {
    shown: IconProgress,
    /// When `shown` was applied.
    at: Option<Instant>,
    /// Downloads finished so far (`State::completed`) at the last update.
    completed: u64,
    /// A change is held back (`MIN_GAP`).
    held: bool,
    /// The platform did not take the last change (tried again on the next
    /// update).
    missed: bool,
    /// None in tests: nothing is drawn.
    icon: Option<platform::Icon>,
}

impl ProgressIcon {
    pub fn new() -> Self {
        Self { icon: Some(platform::Icon::new()), ..Self::detached() }
    }

    fn detached() -> Self {
        Self { shown: IconProgress::Idle, at: None, completed: 0, held: false, missed: false, icon: None }
    }

    /// Cheap when nothing changed (called after every update). `completed`
    /// counts the downloads finished so far; `hidden`: the window is hidden
    /// to the tray.
    pub fn update(&mut self, next: IconProgress, completed: u64, hidden: bool, now: Instant) {
        let finished = completed > self.completed;
        self.completed = completed;
        #[cfg(windows)]
        if self.icon.as_mut().is_some_and(|i| i.shown_again(hidden, now)) {
            // The window (and its taskbar button) came back: draw it again.
            self.shown = IconProgress::Idle;
            self.at = None;
        }
        #[cfg(not(windows))]
        let _ = hidden;
        let Some(bounce) = plan(self.shown, self.at, next, finished, now) else {
            self.held = next != self.shown;
            return;
        };
        self.held = false;
        self.missed = !self.apply(next, bounce);
        if !self.missed {
            self.shown = next;
            self.at = Some(now);
        }
    }

    /// A change is held back: call `update` again in a moment, or the last
    /// step would wait for the next change.
    pub fn waiting(&self) -> bool {
        #[cfg(windows)]
        if self.icon.as_ref().is_some_and(|i| i.refresh_due()) {
            return true;
        }
        self.held
    }

    /// Back to the plain icon (on quit).
    pub fn clear(&mut self) {
        if self.shown != IconProgress::Idle && self.apply(IconProgress::Idle, false) {
            self.shown = IconProgress::Idle;
        }
    }

    fn apply(&mut self, v: IconProgress, bounce: bool) -> bool {
        self.icon.as_mut().is_none_or(|i| i.apply(v, bounce))
    }

    /// Windows: the taskbar needs the window's handle, which iced hands out
    /// through a task (`find_window`): true when it is still unknown and a
    /// change is waiting for it (at most once a second).
    #[cfg(windows)]
    pub fn wants_window(&mut self, now: Instant) -> bool {
        self.missed && self.icon.as_mut().is_some_and(|i| i.wants_window(now))
    }

    #[cfg(not(windows))]
    pub fn wants_window(&mut self, _now: Instant) -> bool {
        false
    }
}

/// Windows: look up the main window's HWND for the taskbar (nothing
/// elsewhere). Ends with `()` once it is stored.
#[cfg(windows)]
pub fn find_window() -> iced::Task<()> {
    windows::find_window()
}

#[cfg(not(windows))]
pub fn find_window() -> iced::Task<()> {
    iced::Task::none()
}

/// No icon progress on this platform.
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod platform {
    pub struct Icon;

    impl Icon {
        pub fn new() -> Self {
            Self
        }

        pub fn apply(&mut self, _: super::IconProgress, _: bool) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use torust::http::DownloadRequest;

    fn torrent(status: DownloadStatus, done: u64, total: u64) -> QueueItem {
        QueueItem {
            id: format!("t{done}-{total}-{status:?}"),
            name: "a.iso".into(),
            source: None,
            magnet: "magnet:?xt=urn:btih:00".into(),
            dir: "/tmp/dl".into(),
            status,
            progress: if total > 0 { done as f64 / total as f64 } else { 0.0 },
            total_bytes: total,
            downloaded_bytes: done,
            speed: 0,
            peers: 0,
            peers_found: 0,
            eta: None,
            files: None,
            error: None,
            added_at: 0,
            seed_time_ms: None,
            private: None,
            tracker_error: None,
        }
    }

    fn direct(status: HttpStatus, done: u64, total: Option<u64>) -> HttpItem {
        HttpItem {
            id: format!("h{done}-{total:?}-{status:?}"),
            request: DownloadRequest::new("https://cdn.example.org/a.bin"),
            name: None,
            dir: "/tmp/dl".into(),
            path: None,
            status,
            total,
            downloaded: done,
            speed: 0,
            eta_secs: None,
            connections: 0,
            resumable: true,
            error: None,
            added_at: 0,
            completed_at: None,
        }
    }

    fn bar(percent: u8, downloading: u32, tone: Tone) -> IconProgress {
        IconProgress::Bar { percent, downloading, tone }
    }

    fn icon(t: &[QueueItem], h: &[HttpItem]) -> IconProgress {
        IconProgress::of(&overall(t, h))
    }

    #[test]
    fn nothing_unfinished_is_the_plain_icon() {
        assert_eq!(overall(&[], &[]), Overall::default());
        assert_eq!(icon(&[], &[]), IconProgress::Idle);
        // finished ones don't count (seeds aren't passed in at all)
        let t = [torrent(DownloadStatus::Completed, 100, 100)];
        let h = [direct(HttpStatus::Completed, 50, Some(50))];
        assert_eq!(icon(&t, &h), IconProgress::Idle);
    }

    #[test]
    fn one_bar_over_torrents_and_direct_downloads() {
        let t = [
            torrent(DownloadStatus::Downloading, 300, 1000),
            torrent(DownloadStatus::Queued, 0, 1000),
            torrent(DownloadStatus::Completed, 5000, 5000),
        ];
        let h = [direct(HttpStatus::Running, 1200, Some(2000)), direct(HttpStatus::Paused, 0, Some(1000))];
        let o = overall(&t, &h);
        assert_eq!((o.done, o.total, o.unfinished, o.downloading, o.failed), (1500, 5000, 4, 2, 0));
        assert_eq!(IconProgress::of(&o), bar(30, 2, Tone::Normal));
    }

    #[test]
    fn unknown_sizes_count_as_unfinished_but_not_in_bytes() {
        // a magnet still fetching its file list, a server without a length
        let t = [torrent(DownloadStatus::Downloading, 0, 0), torrent(DownloadStatus::Downloading, 500, 1000)];
        let h = [direct(HttpStatus::Running, 700, None)];
        let o = overall(&t, &h);
        assert_eq!((o.done, o.total, o.unfinished, o.downloading), (500, 1000, 3, 3));
        assert_eq!(IconProgress::of(&o), bar(50, 3, Tone::Normal));
        // nothing with a known size yet: an empty bar
        assert_eq!(icon(&t[..1], &h), bar(0, 2, Tone::Normal));
    }

    #[test]
    fn percent_rounds_down_and_is_clamped() {
        let t = [torrent(DownloadStatus::Downloading, 999, 1000)];
        assert_eq!(icon(&t, &[]), bar(99, 1, Tone::Normal));
        // all bytes there, not yet moved to history (finishing)
        let t = [torrent(DownloadStatus::Downloading, 1000, 1000)];
        assert_eq!(icon(&t, &[]), bar(100, 1, Tone::Normal));
        // a stale count above the size doesn't overflow the bar
        let h = [direct(HttpStatus::Running, 3000, Some(1000))];
        assert_eq!(icon(&[], &h), bar(100, 1, Tone::Normal));
        // huge sizes don't overflow the arithmetic
        let t = [torrent(DownloadStatus::Downloading, u64::MAX / 2, u64::MAX)];
        assert_eq!(icon(&t, &[]), bar(49, 1, Tone::Normal));
        let h = [direct(HttpStatus::Running, 10, Some(u64::MAX)), direct(HttpStatus::Running, 10, Some(u64::MAX))];
        assert_eq!(icon(&[], &h), bar(0, 2, Tone::Normal));
    }

    #[test]
    fn all_paused_or_queued_is_the_paused_tone_without_a_badge() {
        let t = [torrent(DownloadStatus::Paused, 250, 1000), torrent(DownloadStatus::Queued, 0, 1000)];
        let h = [direct(HttpStatus::Queued, 0, None), direct(HttpStatus::Paused, 250, Some(1000))];
        assert_eq!(icon(&t, &h), bar(16, 0, Tone::Paused));
    }

    #[test]
    fn failures() {
        // failed with partial data: in the bytes; with none: only in the counts
        let t = [torrent(DownloadStatus::Failed, 400, 1000), torrent(DownloadStatus::Failed, 0, 1000)];
        let o = overall(&t, &[]);
        assert_eq!((o.done, o.total, o.unfinished, o.downloading, o.failed), (400, 1000, 2, 0, 2));
        // nothing downloading and something failed: red
        assert_eq!(IconProgress::of(&o), bar(40, 0, Tone::Error));
        let h = [direct(HttpStatus::Failed, 0, Some(1000)), direct(HttpStatus::Paused, 100, Some(1000))];
        assert_eq!(icon(&[], &h), bar(10, 0, Tone::Error));
        // failed beats paused, but anything downloading is green
        let t = [torrent(DownloadStatus::Failed, 400, 1000), torrent(DownloadStatus::Downloading, 100, 1000)];
        assert_eq!(icon(&t, &[]), bar(25, 1, Tone::Normal));
        // a failed one alone with no data: an empty red bar
        assert_eq!(icon(&[torrent(DownloadStatus::Failed, 0, 1000)], &[]), bar(0, 0, Tone::Error));
    }

    #[test]
    fn bar_changes_are_throttled_showing_and_clearing_are_not() {
        let t0 = Instant::now();
        let soon = t0 + Duration::from_millis(200);
        let later = t0 + MIN_GAP;
        let a = bar(10, 1, Tone::Normal);
        // unchanged: nothing to do
        assert_eq!(plan(a, Some(t0), a, false, soon), None);
        // the percent, the badge, the tone: not twice within MIN_GAP
        for b in [bar(11, 1, Tone::Normal), bar(11, 2, Tone::Normal), bar(10, 0, Tone::Paused)] {
            assert_eq!(plan(a, Some(t0), b, false, soon), None, "{b:?}");
            assert_eq!(plan(a, Some(t0), b, false, later), Some(false), "{b:?}");
        }
        // showing and clearing the bar: at once
        assert_eq!(plan(IconProgress::Idle, Some(t0), a, false, soon), Some(false));
        assert_eq!(plan(a, Some(t0), IconProgress::Idle, false, soon), Some(false));
    }

    #[test]
    fn bounces_only_when_the_last_download_finishes() {
        let t0 = Instant::now();
        let a = bar(99, 1, Tone::Normal);
        assert_eq!(plan(a, Some(t0), IconProgress::Idle, true, t0), Some(true));
        // removed or the last one taken away without finishing: no bounce
        assert_eq!(plan(a, Some(t0), IconProgress::Idle, false, t0), Some(false));
        // one finished while others remain: no bounce
        assert_eq!(plan(a, Some(t0), bar(50, 1, Tone::Normal), true, t0 + MIN_GAP), Some(false));
        // already idle (a short direct download that came and went)
        assert_eq!(plan(IconProgress::Idle, None, IconProgress::Idle, true, t0), None);
    }

    #[test]
    fn a_held_back_step_is_applied_later() {
        let t0 = Instant::now();
        let mut p = ProgressIcon::detached();
        p.update(bar(10, 1, Tone::Normal), 0, false, t0);
        assert!(!p.waiting());
        p.update(bar(11, 1, Tone::Normal), 0, false, t0 + Duration::from_millis(100));
        assert!(p.waiting(), "held back");
        assert_eq!(p.shown.percent(), Some(10));
        p.update(bar(11, 1, Tone::Normal), 0, false, t0 + MIN_GAP);
        assert!(!p.waiting());
        assert_eq!(p.shown.percent(), Some(11));
    }
}
