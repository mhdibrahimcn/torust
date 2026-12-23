//! Linux: the launcher's progress bar and count through the Unity
//! LauncherEntry D-Bus signal (Ubuntu dock, Dash to Dock, KDE, Plank).
//! Sent from a thread of its own (D-Bus calls block); without a session
//! bus nothing is sent.
use super::IconProgress;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use zbus::zvariant::Value;

/// The desktop file docks know torust by (packaging/linux/torust.desktop).
const APP_URI: &str = "application://torust.desktop";
const PATH: &str = "/com/canonical/unity/launcherentry/torust";
const IFACE: &str = "com.canonical.Unity.LauncherEntry";

pub struct Icon {
    /// The sending thread, started with the first change.
    tx: Option<Sender<IconProgress>>,
}

impl Icon {
    pub fn new() -> Self {
        Self { tx: None }
    }

    pub fn apply(&mut self, v: IconProgress, _bounce: bool) -> bool {
        let _ = self.tx.get_or_insert_with(spawn).send(v);
        true
    }
}

fn spawn() -> Sender<IconProgress> {
    let (tx, rx) = channel::<IconProgress>();
    let _ = std::thread::Builder::new().name("torust-launcher".into()).spawn(move || {
        let Ok(conn) = zbus::blocking::Connection::session() else { return };
        while let Ok(mut v) = rx.recv() {
            // Only the latest matters.
            while let Ok(n) = rx.try_recv() {
                v = n;
            }
            let _ = conn.emit_signal(None::<&str>, PATH, IFACE, torust::i18n::tr("Update"), &(APP_URI, props(v)));
        }
    });
    tx
}

/// The bar while anything is unfinished, the count while something downloads.
fn props(v: IconProgress) -> HashMap<&'static str, Value<'static>> {
    let (progress, count) = match v {
        IconProgress::Idle => (None, 0),
        IconProgress::Bar { percent, downloading, .. } => (Some(f64::from(percent) / 100.0), downloading),
    };
    HashMap::from([
        ("progress", Value::from(progress.unwrap_or(0.0))),
        ("progress-visible", Value::from(progress.is_some())),
        ("count", Value::from(i64::from(count))),
        ("count-visible", Value::from(count > 0)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::progress::Tone;

    #[test]
    fn launcher_entry_properties() {
        let p = props(IconProgress::Bar { percent: 42, downloading: 3, tone: Tone::Normal });
        assert_eq!(p["progress"], Value::from(0.42));
        assert_eq!(p["progress-visible"], Value::from(true));
        assert_eq!(p["count"], Value::from(3i64));
        assert_eq!(p["count-visible"], Value::from(true));
        // all paused: the bar stays, no count
        let p = props(IconProgress::Bar { percent: 10, downloading: 0, tone: Tone::Paused });
        assert_eq!((&p["progress-visible"], &p["count-visible"]), (&Value::from(true), &Value::from(false)));
        let p = props(IconProgress::Idle);
        assert_eq!((&p["progress-visible"], &p["count-visible"]), (&Value::from(false), &Value::from(false)));
    }
}
