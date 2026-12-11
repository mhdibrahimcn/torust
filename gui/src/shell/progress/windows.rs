//! Windows: the taskbar button's progress bar (ITaskbarList3). Green while
//! anything downloads, yellow when everything left is paused or queued, red
//! when nothing downloads and something failed, none when nothing is left.
//!
//! The COM object is made and used on the UI thread (where iced runs
//! `update`), on the main window's HWND, which iced hands out through a
//! task (`find_window`). Until the window and its taskbar button exist the
//! calls fail; the change is tried again on the next update.
use super::{IconProgress, Tone};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList, TBPF_ERROR, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED};

/// The main window's HWND (0 until known).
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Asking iced for the window again, while it is unknown.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// A window shown again from the tray gets a new taskbar button: draw the
/// bar on it this long after (the show runs after the update that asked).
const REDRAW_AFTER_SHOW: Duration = Duration::from_millis(500);

/// Store the main window's HWND (the callback runs on the UI thread).
pub fn find_window() -> iced::Task<()> {
    use iced::window::raw_window_handle::RawWindowHandle;
    iced::window::latest().and_then(|id| {
        iced::window::run(id, |w| {
            if let Ok(RawWindowHandle::Win32(h)) = w.window_handle().map(|h| h.as_raw()) {
                WINDOW.store(h.hwnd.get(), Ordering::Relaxed);
            }
        })
    })
}

pub struct Icon {
    list: Option<ITaskbarList3>,
    hidden: bool,
    redraw_at: Option<Instant>,
    asked: Option<Instant>,
}

impl Icon {
    pub fn new() -> Self {
        Self { list: None, hidden: false, redraw_at: None, asked: None }
    }

    pub fn apply(&mut self, v: IconProgress, _bounce: bool) -> bool {
        let raw = WINDOW.load(Ordering::Relaxed);
        if raw == 0 {
            return false;
        }
        let hwnd = HWND(raw as *mut core::ffi::c_void);
        if self.list.is_none() {
            self.list = taskbar_list();
        }
        let Some(list) = &self.list else { return false };
        let (state, percent) = match v {
            IconProgress::Idle => (TBPF_NOPROGRESS, None),
            IconProgress::Bar { percent, tone, .. } => {
                let state = match tone {
                    Tone::Normal => TBPF_NORMAL,
                    Tone::Paused => TBPF_PAUSED,
                    Tone::Error => TBPF_ERROR,
                };
                (state, Some(percent))
            }
        };
        // SAFETY: the object was made on this thread, and the HWND is our
        // own top-level window. The value goes first: setting a value on a
        // bar without one turns it to "normal", the state then sets the color.
        unsafe {
            if let Some(p) = percent {
                if list.SetProgressValue(hwnd, u64::from(p), 100).is_err() {
                    return false;
                }
            }
            list.SetProgressState(hwnd, state).is_ok()
        }
    }

    /// Ask iced for the window's handle now? (Unknown, and not asked in the
    /// last second.)
    pub fn wants_window(&mut self, now: Instant) -> bool {
        if WINDOW.load(Ordering::Relaxed) != 0 || self.asked.is_some_and(|t| now.saturating_duration_since(t) < ASK_EVERY) {
            return false;
        }
        self.asked = Some(now);
        true
    }

    /// Follow the window: true when it was shown again from the tray a
    /// moment ago, and its new taskbar button needs the bar again.
    pub fn shown_again(&mut self, hidden: bool, now: Instant) -> bool {
        if self.hidden && !hidden {
            self.redraw_at = Some(now + REDRAW_AFTER_SHOW);
        }
        self.hidden = hidden;
        if self.redraw_at.is_some_and(|t| now >= t) {
            self.redraw_at = None;
            return true;
        }
        false
    }

    /// A redraw after showing the window is waiting.
    pub fn refresh_due(&self) -> bool {
        self.redraw_at.is_some()
    }
}

fn taskbar_list() -> Option<ITaskbarList3> {
    // SAFETY: COM on the UI thread. winit has already made it a
    // single-threaded apartment (OLE, for drag and drop), so CoInitializeEx
    // only answers S_FALSE (or RPC_E_CHANGED_MODE): COM is usable either way.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
        list.HrInit().ok()?;
        Some(list)
    }
}
