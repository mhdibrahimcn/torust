//! Motion: eased ("rolling") numbers, loop phases and timings. Pure
//! functions of time, so the rules are unit-tested and screenshots can pin
//! any moment. Frames only run while `State::animating` says so.
use std::time::Duration;

/// Rolling numbers (speed, percent, peers found) settle this fast (s).
pub const ROLL_TAU: f32 = 0.25;
/// The time left settles slower: it follows a smoothed speed.
pub const ETA_TAU: f32 = 0.6;
/// Weight of each new speed sample (about one per second) in the smoothed
/// speed the time left is computed from.
pub const ETA_ALPHA: f32 = 0.3;

/// The glint: a soft white highlight this wide (px) runs along a moving bar.
pub const GLINT_W: f32 = 60.0;
/// One sweep takes this long at `GLINT_FAST_BPS` and up...
pub const GLINT_FAST: f32 = 0.9;
/// ...and this long at `GLINT_SLOW_BPS` and below (log scale between).
pub const GLINT_SLOW: f32 = 2.4;
pub const GLINT_FAST_BPS: f32 = 50.0 * 1024.0 * 1024.0;
pub const GLINT_SLOW_BPS: f32 = 256.0 * 1024.0;

/// Loading placeholders: one shine sweep (ease in-out).
pub const SHIMMER_PERIOD: f32 = 1.4;
/// Connecting: the orange blob in the empty part of the bar.
pub const SWEEP_PERIOD: f32 = 1.1;
/// Connecting: the network glyph's center beat.
pub const BEAT_PERIOD: f32 = 1.2;

/// A new row slides in over this long.
pub const SLIDE_SECS: f32 = 0.35;
/// How far above its place a new row starts (px).
pub const SLIDE_FROM: f32 = 14.0;
/// The finish check pops in (overshoot) over this long.
pub const POP_SECS: f32 = 0.45;
/// The finished row's green flash fades over this long.
pub const FLASH_SECS: f32 = 0.9;
/// A finished torrent's row stays this long before it leaves the list.
pub const FINISH_HOLD: Duration = Duration::from_millis(1200);

/// A started download shows "Connecting" until its first bytes, or until
/// it has had this long (then it is just stalled, shown as before).
pub const CONNECTING_MAX: Duration = Duration::from_secs(60);
/// A "Starting…" placeholder gives up after this long without its row
/// (the engine's answer, a toast, normally comes long before).
pub const STARTING_MAX: Duration = Duration::from_secs(45);

/// Values closer than this to their target snap to it (and stop frames).
pub const SNAP_SPEED: f32 = 64.0;
pub const SNAP_SECS: f32 = 0.5;
pub const SNAP_COUNT: f32 = 0.05;

/// Move `cur` toward `target` for `dt` seconds with time constant `tau`.
pub fn approach(cur: f32, target: f32, dt: f32, tau: f32) -> f32 {
    if !cur.is_finite() || tau <= 0.0 {
        return target;
    }
    cur + (target - cur) * (1.0 - (-dt.max(0.0) / tau).exp())
}

/// `approach`, then snap within `snap` of the target.
pub fn roll(cur: f32, target: f32, dt: f32, tau: f32, snap: f32) -> f32 {
    let v = approach(cur, target, dt, tau);
    if (target - v).abs() < snap {
        target
    } else {
        v
    }
}

/// Seconds for one glint sweep at `bps`: 0.9 s fast, 2.4 s slow, log
/// scale between, so speed is something you can see.
pub fn glint_period(bps: f32) -> f32 {
    if bps <= GLINT_SLOW_BPS {
        return GLINT_SLOW;
    }
    if bps >= GLINT_FAST_BPS {
        return GLINT_FAST;
    }
    let t = ((bps.ln() - GLINT_SLOW_BPS.ln()) / (GLINT_FAST_BPS.ln() - GLINT_SLOW_BPS.ln())).clamp(0.0, 1.0);
    GLINT_SLOW + (GLINT_FAST - GLINT_SLOW) * t
}

/// 0..1 position in a loop of `period` seconds.
pub fn phase(secs: f32, period: f32) -> f32 {
    (secs / period).rem_euclid(1.0)
}

pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Fast start, soft landing (the mockup's cubic-bezier(.2,.8,.2,1)).
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// 0 -> 1 with an overshoot (~1.1) before it settles: the check's pop.
pub fn overshoot(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

/// The shine's position across a placeholder, 0..1 (ease in-out loop).
pub fn shimmer(secs: f32) -> f32 {
    ease_in_out(phase(secs, SHIMMER_PERIOD))
}

/// The connecting blob's position across the empty part of a bar, 0..1.
pub fn sweep(secs: f32) -> f32 {
    ease_in_out(phase(secs, SWEEP_PERIOD))
}

/// The network glyph's center scale: 1 -> 0.75 -> 1 per beat.
pub fn beat(secs: f32) -> f32 {
    let s = (std::f32::consts::PI * phase(secs, BEAT_PERIOD)).sin();
    1.0 - 0.25 * s * s
}

/// The finished row's green tint, 1 at the finish fading to 0.
pub fn flash(age: f32) -> f32 {
    1.0 - ease_out(age / FLASH_SECS)
}

/// A new row's slide: (offset above its place in px, cover 1..0 that
/// fades it in).
pub fn slide(age: f32) -> (f32, f32) {
    let e = ease_out(age / SLIDE_SECS);
    (SLIDE_FROM * (1.0 - e), 1.0 - e)
}

/// The glint's left edge (px) on a fill `fill_w` wide at phase `p`: it
/// enters from the left (fully hidden at 0) and leaves on the right.
pub fn glint_x(p: f32, fill_w: f32) -> f32 {
    -GLINT_W + p.rem_euclid(1.0) * (fill_w + GLINT_W)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glint_period_follows_speed_on_a_log_scale() {
        const MB: f32 = 1024.0 * 1024.0;
        assert_eq!(glint_period(0.0), GLINT_SLOW);
        assert_eq!(glint_period(100.0 * 1024.0), GLINT_SLOW);
        assert_eq!(glint_period(80.0 * MB), GLINT_FAST);
        let (slow, mid, fast) = (glint_period(1.0 * MB), glint_period(6.3 * MB), glint_period(46.0 * MB));
        assert!(GLINT_SLOW > slow && slow > mid && mid > fast && fast > GLINT_FAST, "{slow} {mid} {fast}");
        // log scale: equal speed ratios, equal steps
        let a = glint_period(1.0 * MB) - glint_period(2.0 * MB);
        let b = glint_period(8.0 * MB) - glint_period(16.0 * MB);
        assert!((a - b).abs() < 1e-3, "{a} {b}");
    }

    #[test]
    fn rolling_values_ease_and_snap() {
        let mut v = 0.0;
        v = approach(v, 100.0, 0.25, 0.25);
        assert!((v - 63.2).abs() < 0.5, "one time constant gets ~63%: {v}");
        for _ in 0..100 {
            v = roll(v, 100.0, 0.033, ROLL_TAU, 0.05);
        }
        assert_eq!(v, 100.0, "settles exactly");
        assert_eq!(approach(f32::NAN, 5.0, 0.1, 0.2), 5.0, "a fresh value starts on its target");
        assert_eq!(approach(1.0, 5.0, 0.1, 0.0), 5.0);
        // never overshoots, even after a long pause between frames
        assert!(approach(0.0, 10.0, 30.0, 0.25) <= 10.0);
    }

    #[test]
    fn loops_and_one_shots_stay_in_range() {
        for i in 0..200 {
            let t = i as f32 * 0.037;
            for v in [shimmer(t), sweep(t), phase(t, 1.3)] {
                assert!((0.0..=1.0).contains(&v), "{v}");
            }
            assert!((0.75..=1.0).contains(&beat(t)));
        }
        assert_eq!(phase(1.4, SHIMMER_PERIOD), 0.0);
        assert_eq!(ease_in_out(0.5), 0.5);
        // the pop overshoots, then lands on 1
        assert_eq!(overshoot(0.0), 0.0);
        assert!((overshoot(1.0) - 1.0).abs() < 1e-5);
        assert!((0..100).map(|i| overshoot(i as f32 / 100.0)).fold(0.0, f32::max) > 1.05);
        assert_eq!(flash(0.0), 1.0);
        assert_eq!(flash(FLASH_SECS), 0.0);
        assert_eq!(slide(0.0), (SLIDE_FROM, 1.0));
        assert_eq!(slide(SLIDE_SECS), (0.0, 0.0));
        // the glint is hidden at both ends of its sweep
        assert_eq!(glint_x(0.0, 300.0), -GLINT_W);
        assert!((glint_x(0.999_999, 300.0) - 300.0).abs() < 0.1);
    }
}
