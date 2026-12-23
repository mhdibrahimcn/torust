//! The tray / menu bar icon: total speeds in the tooltip, and a menu with
//! Show torust, Pause all, Resume all, Alternative speed and Quit, and a
//! Cancel item on top while the "all downloads finished" countdown runs.
//!
//! Created on the main thread once the event loop runs (macOS requires that;
//! Windows pumps the icon's messages on the creating thread). Linux uses the
//! StatusNotifierItem D-Bus protocol (no GTK): a desktop without a tray host,
//! such as GNOME without the AppIndicator extension, gets no icon, and
//! `host_available` says so before one is made.
use iced::futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use std::sync::{LazyLock, Mutex, Once};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    PauseAll,
    ResumeAll,
    AltSpeed,
    /// Stop the finish-action countdown.
    CancelFinish,
    Quit,
}

/// What the icon shows; rebuilt from the state after every update and
/// applied only where it changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayView {
    pub tooltip: String,
    pub can_pause: bool,
    pub can_resume: bool,
    pub alt: bool,
    /// The countdown's Cancel item ("Cancel shutdown"), while it runs.
    pub cancel: Option<&'static str>,
}

type Bus = (UnboundedSender<TrayAction>, Mutex<Option<UnboundedReceiver<TrayAction>>>);
static BUS: LazyLock<Bus> = LazyLock::new(|| {
    let (tx, rx) = unbounded();
    (tx, Mutex::new(Some(rx)))
});

/// The menu and click events, for the app's subscription (taken once).
pub fn take_receiver() -> Option<UnboundedReceiver<TrayAction>> {
    BUS.1.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn send(a: TrayAction) {
    let _ = BUS.0.unbounded_send(a);
}

const SHOW: &str = "show";
const PAUSE: &str = "pause-all";
const RESUME: &str = "resume-all";
const ALT: &str = "alt-speed";
const QUIT: &str = "quit";
const CANCEL: &str = "cancel-finish";

/// tray-icon calls these on its own threads (or the main thread): they only
/// post to the channel.
fn install_handlers() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| {
            let a = match e.id.0.as_str() {
                SHOW => TrayAction::Show,
                PAUSE => TrayAction::PauseAll,
                RESUME => TrayAction::ResumeAll,
                ALT => TrayAction::AltSpeed,
                CANCEL => TrayAction::CancelFinish,
                QUIT => TrayAction::Quit,
                _ => return,
            };
            send(a);
        })));
        // A left click on Windows and Linux shows the window (the menu is on
        // the right button there); on macOS any click opens the menu.
        #[cfg(not(target_os = "macos"))]
        tray_icon::TrayIconEvent::set_event_handler(Some(|e: tray_icon::TrayIconEvent| {
            use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
            match e {
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => send(TrayAction::Show),
                _ => {}
            }
        }));
    });
}

pub struct Tray {
    icon: TrayIcon,
    pause: MenuItem,
    resume: MenuItem,
    alt: CheckMenuItem,
    menu: Menu,
    cancel: MenuItem,
    cancel_sep: PredefinedMenuItem,
    shown: TrayView,
}

impl Tray {
    pub fn new(v: &TrayView) -> Result<Self, String> {
        install_handlers();
        let show = MenuItem::with_id(SHOW, torust::i18n::tr("Show torust"), true, None);
        let pause = MenuItem::with_id(PAUSE, torust::i18n::tr("Pause all"), v.can_pause, None);
        let resume = MenuItem::with_id(RESUME, torust::i18n::tr("Resume all"), v.can_resume, None);
        let alt = CheckMenuItem::with_id(ALT, torust::i18n::tr("Alternative speed"), true, v.alt, None);
        let quit = MenuItem::with_id(QUIT, torust::i18n::tr("Quit torust"), true, None);
        let menu = Menu::new();
        menu.append_items(&[&show, &PredefinedMenuItem::separator(), &pause, &resume, &alt, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| e.to_string())?;
        let cancel = MenuItem::with_id(CANCEL, torust::i18n::tr("Cancel"), true, None);
        let cancel_sep = PredefinedMenuItem::separator();
        let rgba = logo_rgba(ICON_PX).ok_or(torust::i18n::tr("could not draw the tray icon"))?;
        let image = Icon::from_rgba(rgba, ICON_PX, ICON_PX).map_err(|e| e.to_string())?;
        let icon = TrayIconBuilder::new()
            .with_id("torust")
            .with_icon(image)
            .with_tooltip(&v.tooltip)
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .build()
            .map_err(|e| e.to_string())?;
        let t = Self { icon, pause, resume, alt, menu, cancel, cancel_sep, shown: v.clone() };
        if v.cancel.is_some() {
            t.set_cancel(v.cancel);
        }
        Ok(t)
    }

    /// Cheap when nothing changed (called after every update).
    pub fn update(&mut self, v: &TrayView) {
        if self.shown == *v {
            return;
        }
        if self.shown.tooltip != v.tooltip {
            let _ = self.icon.set_tooltip(Some(&v.tooltip));
        }
        if self.shown.can_pause != v.can_pause {
            self.pause.set_enabled(v.can_pause);
        }
        if self.shown.can_resume != v.can_resume {
            self.resume.set_enabled(v.can_resume);
        }
        if self.shown.alt != v.alt {
            self.alt.set_checked(v.alt);
        }
        match (self.shown.cancel, v.cancel) {
            (None, Some(_)) | (Some(_), None) => self.set_cancel(v.cancel),
            (Some(a), Some(b)) if a != b => self.cancel.set_text(b),
            _ => {}
        }
        self.shown = v.clone();
    }

    /// Put the Cancel item (and a separator) on top of the menu, or take
    /// them out.
    fn set_cancel(&self, label: Option<&str>) {
        match label {
            Some(l) => {
                self.cancel.set_text(l);
                let _ = self.menu.insert_items(&[&self.cancel, &self.cancel_sep], 0);
            }
            None => {
                let _ = self.menu.remove(&self.cancel);
                let _ = self.menu.remove(&self.cancel_sep);
            }
        }
    }
}

const ICON_PX: u32 = 64;

/// The app mark (assets/logo.svg, logo D) cropped to its tile, as straight
/// RGBA `px` x `px`.
pub fn logo_rgba(px: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(include_bytes!("../../assets/logo.svg"), &usvg::Options::default()).ok()?;
    let mut pm = tiny_skia::Pixmap::new(px, px)?;
    // The tile spans 32..480 of the 512 viewBox.
    let s = px as f32 / 448.0;
    resvg::render(&tree, tiny_skia::Transform::from_row(s, 0.0, 0.0, s, -32.0 * s, -32.0 * s), &mut pm.as_mut());
    Some(
        pm.pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

/// Is there a tray to put an icon in? Linux asks the session bus for a
/// StatusNotifierItem host (blocking: call off the UI thread).
#[cfg(target_os = "linux")]
pub fn host_available() -> bool {
    use zbus::zvariant::{OwnedValue, Value};
    let Ok(conn) = zbus::blocking::Connection::session() else { return false };
    let reply = conn.call_method(
        Some("org.kde.StatusNotifierWatcher"),
        "/StatusNotifierWatcher",
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.kde.StatusNotifierWatcher", "IsStatusNotifierHostRegistered"),
    );
    let Ok(msg) = reply else { return false };
    let Ok(v) = msg.body().deserialize::<OwnedValue>() else { return false };
    matches!(&*v, Value::Bool(true))
}

#[cfg(not(target_os = "linux"))]
pub fn host_available() -> bool {
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn tray_icon_draws_the_logo() {
        let px = 32u32;
        let rgba = super::logo_rgba(px).expect("logo renders");
        assert_eq!(rgba.len(), (px * px * 4) as usize);
        let at = |x: u32, y: u32| &rgba[((y * px + x) * 4) as usize..][..4];
        // the corner is outside the rounded tile; the middle is the orange disc
        assert_eq!(at(0, 0)[3], 0);
        let mid = at(px / 2, px / 2 - 6);
        assert_eq!(mid[3], 255);
        assert!(mid[0] > mid[2], "{mid:?}");
    }
}
