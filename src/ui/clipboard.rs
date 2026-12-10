//! Clipboard (ports util/clipboard.ts): arboard, with OSC 52 for SSH sessions
//! and as the last resort. Blocking: call from `spawn_blocking`.
use base64::Engine;
use std::io::Write;
use std::sync::Mutex;

// Kept alive for the whole run: on X11 the selection dies with its owner.
static CLIP: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

fn with_clip<T>(f: impl FnOnce(&mut arboard::Clipboard) -> Option<T>) -> Option<T> {
    let mut g = CLIP.lock().ok()?;
    if g.is_none() {
        *g = arboard::Clipboard::new().ok();
    }
    f(g.as_mut()?)
}

fn remote() -> bool {
    std::env::var_os("SSH_TTY").is_some() || std::env::var_os("SSH_CONNECTION").is_some()
}

const OSC52_MAX_BASE64: usize = 100_000;

fn osc52(text: &str) -> bool {
    let payload = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    if payload.len() > OSC52_MAX_BASE64 {
        return false;
    }
    let seq = format!("\x1b]52;c;{payload}\x07");
    let seq = if std::env::var_os("TMUX").is_some() { format!("\x1bPtmux;\x1b{seq}\x1b\\") } else { seq };
    let mut out = std::io::stdout();
    out.write_all(seq.as_bytes()).and_then(|_| out.flush()).is_ok()
}

pub fn write(text: &str) -> bool {
    if remote() && osc52(text) {
        return true;
    }
    if with_clip(|c| c.set_text(text.to_string()).ok()).is_some() {
        return true;
    }
    osc52(text)
}

pub fn read() -> String {
    with_clip(|c| c.get_text().ok()).unwrap_or_default().trim().to_string()
}
