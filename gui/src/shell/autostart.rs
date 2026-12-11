//! Open at login: a LaunchAgent on macOS (~/Library/LaunchAgents), the
//! current user's Run key on Windows, an XDG autostart .desktop file on Linux
//! (auto-launch). Blocking file / registry work: call off the UI thread.
use auto_launch::{AutoLaunch, AutoLaunchBuilder, MacOSLaunchMode, WindowsEnableMode};

/// The entry's name: the LaunchAgent label on macOS, the Run value and
/// .desktop file elsewhere.
const NAME: &str = if cfg!(target_os = "macos") { "dev.mhdibrahimcn.torust" } else { "torust" };

/// The program a login start runs. An AppImage is mounted at a new path every
/// run, so its entry points at the .AppImage file itself.
fn program() -> Result<String, String> {
    if cfg!(target_os = "linux") {
        if let Some(p) = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()) {
            return Ok(p.to_string_lossy().into_owned());
        }
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.canonicalize().unwrap_or(exe).to_string_lossy().into_owned())
}

fn entry(minimized: bool) -> Result<AutoLaunch, String> {
    let args: &[&str] = if minimized { &[super::MINIMIZED_ARG] } else { &[] };
    AutoLaunchBuilder::new()
        .set_app_name(NAME)
        .set_app_path(&program()?)
        .set_args(args)
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .build()
        .map_err(|e| e.to_string())
}

/// Write (or remove) the login entry. Writing again refreshes the program
/// path (the app moved, a new AppImage) and the start-minimized flag.
pub fn apply(on: bool, minimized: bool) -> Result<(), String> {
    let e = entry(minimized)?;
    if on {
        e.enable().map_err(|e| e.to_string())
    } else if e.is_enabled().unwrap_or(true) {
        e.disable().map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}
