//! Keep the computer from idle-sleeping while something downloads; the display
//! may still sleep. macOS takes an IOPM assertion, Windows
//! SetThreadExecutionState, Linux a logind idle inhibitor (keepawake).
//!
//! One thread holds the lock: Windows ties the request to the thread that
//! made it, and the Linux D-Bus calls block. The UI only sends a bool.
use std::sync::mpsc::{channel, Sender};

pub struct Awake {
    tx: Option<Sender<bool>>,
    on: bool,
}

impl Awake {
    pub fn new() -> Self {
        let (tx, rx) = channel::<bool>();
        let spawned = std::thread::Builder::new().name("torust-awake".into()).spawn(move || {
            let mut held: Option<keepawake::KeepAwake> = None;
            while let Ok(mut want) = rx.recv() {
                // Only the latest wish matters.
                while let Ok(w) = rx.try_recv() {
                    want = w;
                }
                if want == held.is_some() {
                    continue;
                }
                held = if want {
                    match keepawake::Builder::default()
                        .display(false)
                        .idle(true)
                        .sleep(false)
                        .reason(torust::i18n::tr("Downloading"))
                        .app_name("torust")
                        .app_reverse_domain("dev.mhdibrahimcn.torust")
                        .create()
                    {
                        Ok(k) => Some(k),
                        Err(e) => {
                            eprintln!("torust: can't keep the computer awake: {e}");
                            None
                        }
                    }
                } else {
                    None
                };
            }
        });
        Self { tx: spawned.ok().map(|_| tx), on: false }
    }

    /// Hold or release; does nothing when unchanged.
    pub fn set(&mut self, on: bool) {
        if on != self.on {
            self.on = on;
            if let Some(tx) = &self.tx {
                let _ = tx.send(on);
            }
        }
    }
}
