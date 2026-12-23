//! System notifications (notify-rust: NSUserNotificationCenter on macOS,
//! WinRT toasts on Windows, the freedesktop D-Bus service on Linux). Each
//! one is sent from its own short-lived thread, which waits for a click:
//! a click on the notification brings the app to the front; a finished
//! download's "Open" and "Show in folder" buttons open the file or select
//! it in the file manager (macOS shows them under one "Open" button with a
//! menu, and only on alerts or on hover).
use crate::state::Chime;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Threads still waiting for a click. Past this, notifications are sent
/// without waiting (a toast left in the notification centre may never answer).
const MAX_WAITING: usize = 4;
static WAITING: AtomicUsize = AtomicUsize::new(0);

/// Button ids.
const OPEN: &str = "open";
const REVEAL: &str = "reveal";

/// `sound`: None = silent. `open`: a finished download (adds the buttons).
pub fn send(title: String, body: String, sound: Option<Chime>, open: Option<PathBuf>) {
    let _ = std::thread::Builder::new().name("torust-notify".into()).stack_size(256 * 1024).spawn(move || show(&title, &body, sound, open));
}

fn show(title: &str, body: &str, sound: Option<Chime>, open: Option<PathBuf>) {
    let mut n = notify_rust::Notification::new();
    n.summary(title).body(body).appname("torust");
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // The freedesktop "default" action is a click on the notification.
        n.icon("torust").action("default", torust::i18n::tr("Open torust"));
        // freedesktop sound theme names; servers that play a sound of their
        // own are asked not to when sounds are off
        match sound {
            Some(Chime::Done) => n.sound_name("complete"),
            Some(Chime::Problem) => n.sound_name("dialog-warning"),
            None => n.hint(notify_rust::Hint::SuppressSound(true)),
        };
    }
    // the system's default notification sound; none = a silent one
    #[cfg(target_os = "macos")]
    if sound.is_some() {
        n.sound_name("NSUserNotificationDefaultSoundName");
    }
    #[cfg(windows)]
    if sound.is_some() {
        n.sound_name(torust::i18n::tr("Default"));
    }
    if open.is_some() {
        n.action(OPEN, torust::i18n::tr("Open")).action(REVEAL, torust::i18n::tr("Show in folder"));
        // two actions are one button with a menu: it reads "Open"
        #[cfg(target_os = "macos")]
        {
            use notify_rust::NsNotificationExt;
            n.actions_label(torust::i18n::tr("Open"));
        }
    }
    #[cfg(windows)]
    if installed_on_windows() {
        n.app_id(WINDOWS_APP_ID);
    }
    #[cfg(target_os = "macos")]
    set_macos_app();

    let wait = WAITING.fetch_add(1, Ordering::SeqCst) < MAX_WAITING;
    if !wait {
        WAITING.fetch_sub(1, Ordering::SeqCst);
    }
    match n.show() {
        Ok(handle) if wait => {
            let _ = handle.wait_for_response(|r: &notify_rust::NotificationResponse| {
                use notify_rust::NotificationResponse as R;
                match (r, open) {
                    (R::Action(a), Some(p)) if a == OPEN => crate::engine::open_path(p),
                    (R::Action(a), Some(p)) if a == REVEAL => crate::engine::reveal_path(p),
                    // An empty hand-off = "come to the front".
                    (R::Default | R::Action(_), _) => crate::links::post(vec![]),
                    _ => {}
                }
            });
        }
        Ok(_) => {}
        Err(e) => eprintln!("torust: notification failed: {e}"),
    }
    if wait {
        WAITING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Notifications carry the sending app's name and icon from its bundle id;
/// a binary run outside the .app (cargo run) keeps the default.
#[cfg(target_os = "macos")]
fn set_macos_app() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let bundled = std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
        if bundled {
            let _ = notify_rust::set_application("dev.mhdibrahimcn.torust");
        }
    });
}

/// The installer's Start menu shortcut carries this AppUserModelID.
#[cfg(windows)]
const WINDOWS_APP_ID: &str = "dev.mhdibrahimcn.torust";

/// Toasts need an AppUserModelID with a Start menu shortcut. Without the
/// installer's (a portable copy), notify-rust's default (PowerShell) is used.
#[cfg(windows)]
fn installed_on_windows() -> bool {
    ["APPDATA", "ProgramData"].iter().any(|v| {
        std::env::var_os(v).is_some_and(|d| {
            std::path::Path::new(&d).join("Microsoft").join("Windows").join("Start Menu").join("Programs").join("torust.lnk").is_file()
        })
    })
}
