//! Desktop shell: open at login, the tray / menu bar icon, notifications,
//! keeping the computer awake and download progress on the app icon.
//! Nothing here blocks the UI thread: file and registry writes, D-Bus calls
//! and notifications run on other threads.
pub mod autostart;
pub mod awake;
pub mod notify;
pub mod progress;
pub mod tray;

/// The argument a login start passes: open to the tray without a window.
pub const MINIMIZED_ARG: &str = "--minimized";

/// "menu bar" on macOS, "tray" elsewhere (for labels).
pub fn tray_name() -> &'static str {
    if cfg!(target_os = "macos") { torust::i18n::tr("menu bar") } else { torust::i18n::tr("tray") }
}

/// The close button hides to the tray unless set: off on macOS (the Dock icon
/// stays and brings the window back), on elsewhere (where it only applies
/// while a tray icon is shown).
pub const CLOSE_TO_TRAY_DEFAULT: bool = !cfg!(target_os = "macos");

/// Can the window be hidden and shown again? Not on Wayland (winit can't
/// hide a window there), so close-to-tray and start-minimized don't apply.
pub fn can_hide_window() -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    // winit picks Wayland whenever a compositor is there
    std::env::var_os("WAYLAND_DISPLAY").is_none_or(|v| v.is_empty())
}
