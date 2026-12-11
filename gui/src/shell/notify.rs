//! System notifications (notify-rust: NSUserNotificationCenter on macOS,
//! WinRT toasts on Windows, the freedesktop D-Bus service on Linux). Each
//! one is sent from its own short-lived thread, which waits for a click and
//! then brings the app to the front.
use std::sync::atomic::{AtomicUsize, Ordering};

/// Threads still waiting for a click. Past this, notifications are sent
/// without waiting (a toast left in the notification centre may never answer).
const MAX_WAITING: usize = 4;
static WAITING: AtomicUsize = AtomicUsize::new(0);

pub fn send(title: String, body: String) {
    let _ = std::thread::Builder::new().name("torust-notify".into()).stack_size(256 * 1024).spawn(move || show(&title, &body));
}

fn show(title: &str, body: &str) {
    let mut n = notify_rust::Notification::new();
    n.summary(title).body(body).appname("torust");
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // The freedesktop "default" action is a click on the notification.
        n.icon("torust").action("default", "Open torust");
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
                if matches!(r, notify_rust::NotificationResponse::Default | notify_rust::NotificationResponse::Action(_)) {
                    // An empty hand-off = "come to the front".
                    crate::links::post(vec![]);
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
