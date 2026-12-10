//! Global download speed limit: one token bucket shared by every connection.
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Limiter {
    /// Bytes per second; 0 = off.
    rate: AtomicU64,
    state: Mutex<(f64, Instant)>,
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new(None)
    }
}

impl Limiter {
    pub fn new(rate: Option<u64>) -> Self {
        Self { rate: AtomicU64::new(rate.unwrap_or(0)), state: Mutex::new((0.0, Instant::now())) }
    }

    pub fn set_rate(&self, rate: Option<u64>) {
        self.rate.store(rate.unwrap_or(0), Ordering::Relaxed);
        *self.state.lock() = (0.0, Instant::now());
    }

    pub fn rate(&self) -> Option<u64> {
        Some(self.rate.load(Ordering::Relaxed)).filter(|r| *r > 0)
    }

    /// Take `n` bytes from the bucket, sleeping off any debt. Burst is one
    /// quarter second of rate.
    pub async fn acquire(&self, n: usize) {
        let rate = self.rate.load(Ordering::Relaxed);
        if rate == 0 {
            return;
        }
        let wait = {
            let mut s = self.state.lock();
            let now = Instant::now();
            let burst = (rate as f64 / 4.0).max(16_384.0);
            let refill = now.duration_since(s.1).as_secs_f64() * rate as f64;
            s.0 = (s.0 + refill).min(burst) - n as f64;
            s.1 = now;
            if s.0 < 0.0 { Duration::from_secs_f64(-s.0 / rate as f64) } else { Duration::ZERO }
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait.min(Duration::from_secs(5))).await;
        }
    }
}

/// "5MB", "800k", "1.5 MiB", "1048576" (bytes per second) -> bytes; 0/"off"
/// -> None.
pub fn parse_rate(s: &str) -> Option<u64> {
    let t = s.trim().trim_end_matches("/s").trim();
    if t.is_empty() || t.eq_ignore_ascii_case("off") || t == "0" {
        return None;
    }
    if let Ok(n) = t.parse::<u64>() {
        return Some(n).filter(|n| *n > 0);
    }
    let lower = t.to_ascii_lowercase();
    let digits_end = lower.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(lower.len());
    let n: f64 = lower[..digits_end].parse().ok()?;
    let unit = lower[digits_end..].trim();
    let mult = match unit {
        "b" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * mult) as u64).filter(|n| *n > 0)
}
