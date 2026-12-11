//! Leading-edge throttle with a trailing flush: the first change after a
//! quiet period pushes at once, later ones within `min` coalesce into one
//! push at `last + min`.
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Throttle {
    min: Duration,
    last: Option<Instant>,
    dirty: bool,
}

impl Throttle {
    pub fn new(min: Duration) -> Self {
        Self { min, last: None, dirty: false }
    }

    /// Something changed. True = push now (and the push is recorded).
    pub fn changed(&mut self, now: Instant) -> bool {
        match self.last {
            Some(t) if now.duration_since(t) < self.min => {
                self.dirty = true;
                false
            }
            _ => {
                self.mark(now);
                true
            }
        }
    }

    /// When the pending trailing push is due, if any.
    pub fn deadline(&self) -> Option<Instant> {
        if self.dirty {
            self.last.map(|t| t + self.min)
        } else {
            None
        }
    }

    /// A push went out (trailing flush or forced).
    pub fn mark(&mut self, now: Instant) {
        self.last = Some(now);
        self.dirty = false;
    }
}
