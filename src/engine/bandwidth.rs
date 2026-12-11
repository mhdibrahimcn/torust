//! Speed limits: the normal pair, the alternative pair ("turtle mode"), a
//! weekly schedule that switches to the alternative pair, and the manual
//! toggle. Pure logic; `Queue` applies the result to librqbit's session
//! limiter (and the linked HTTP queue) without restarting anything.
use chrono::{Datelike, Timelike, Weekday};
use serde::{Deserialize, Serialize};

/// Bytes per second; None = unlimited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub down: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<u64>,
}

impl SpeedLimits {
    pub fn is_unlimited(&self) -> bool {
        self.down.is_none() && self.up.is_none()
    }

    /// librqbit's form (it counts in u32 bytes/s; larger values saturate).
    pub fn to_librqbit(self) -> librqbit::limits::LimitsConfig {
        librqbit::limits::LimitsConfig { download_bps: nz(self.down), upload_bps: nz(self.up) }
    }
}

/// u64 bytes/s -> librqbit's `NonZeroU32` (0 / None = unlimited).
pub fn nz(v: Option<u64>) -> Option<std::num::NonZeroU32> {
    v.and_then(|n| std::num::NonZeroU32::new(n.min(u32::MAX as u64) as u32))
}

/// Days are a bit mask, Monday = bit 0 ... Sunday = bit 6.
pub const EVERY_DAY: u8 = 0x7f;
pub const WEEKDAYS: u8 = 0x1f;
pub const WEEKENDS: u8 = 0x60;

/// When the alternative limits switch on by themselves. `from == to` means
/// the whole day; `from > to` runs past midnight (22:00-07:00 on Friday
/// covers Friday 22:00 to Saturday 07:00).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AltSchedule {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "every_day")]
    pub days: u8,
    /// Minutes after midnight, 0-1439.
    #[serde(default = "default_from")]
    pub from_min: u16,
    #[serde(default = "default_to")]
    pub to_min: u16,
}

fn every_day() -> u8 {
    EVERY_DAY
}
fn default_from() -> u16 {
    8 * 60
}
fn default_to() -> u16 {
    20 * 60
}

impl Default for AltSchedule {
    fn default() -> Self {
        Self { enabled: false, days: EVERY_DAY, from_min: default_from(), to_min: default_to() }
    }
}

pub fn day_bit(d: Weekday) -> u8 {
    1 << d.num_days_from_monday()
}

impl AltSchedule {
    fn has_day(&self, d: Weekday) -> bool {
        self.days & day_bit(d) != 0
    }

    /// Inside the window at this local weekday and minute of the day.
    pub fn active_at(&self, day: Weekday, minute: u16) -> bool {
        if !self.enabled || self.days & EVERY_DAY == 0 {
            return false;
        }
        let (from, to) = (self.from_min.min(1439), self.to_min.min(1439));
        if from == to {
            return self.has_day(day);
        }
        if from < to {
            return self.has_day(day) && minute >= from && minute < to;
        }
        // Past midnight: the evening part belongs to `day`, the morning part
        // to the day before.
        (self.has_day(day) && minute >= from) || (self.has_day(day.pred()) && minute < to)
    }

    pub fn active_on(&self, t: &impl Datelike, clock: &impl Timelike) -> bool {
        self.active_at(t.weekday(), (clock.hour() * 60 + clock.minute()) as u16)
    }

    pub fn active_now(&self) -> bool {
        let now = chrono::Local::now();
        self.active_on(&now, &now)
    }
}

/// Every speed setting, as saved in config.json.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Bandwidth {
    pub normal: SpeedLimits,
    pub alt: SpeedLimits,
    /// The manual turtle switch as last set (used at start only when the
    /// schedule is off; with a schedule the schedule decides at start).
    pub alt_on: bool,
    pub schedule: AltSchedule,
}

impl Bandwidth {
    pub fn limits(&self, alt: bool) -> SpeedLimits {
        if alt {
            self.alt
        } else {
            self.normal
        }
    }
}

/// The manual toggle on top of the schedule (like qBittorrent): a toggle
/// holds until the schedule's own state next changes, then the schedule
/// takes over again. Without a schedule a toggle holds for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AltSwitch {
    /// (on, what the schedule said when the user toggled)
    manual: Option<(bool, bool)>,
}

impl AltSwitch {
    pub fn set(&mut self, on: bool, scheduled_now: bool) {
        self.manual = Some((on, scheduled_now));
    }

    /// Alternative limits in force now.
    pub fn active(&mut self, scheduled_now: bool) -> bool {
        match self.manual {
            Some((on, at)) if at == scheduled_now => on,
            _ => {
                self.manual = None;
                scheduled_now
            }
        }
    }
}

/// What the queue runs with right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BandwidthStatus {
    pub alt_active: bool,
    /// The schedule (not the manual switch) has the alternative limits on.
    pub scheduled: bool,
    pub limits: SpeedLimits,
}

/// "22:00" / "7:30" -> minutes after midnight.
pub fn parse_hhmm(s: &str) -> Option<u16> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.trim().parse::<u16>().ok()?, m.trim().parse::<u16>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

pub fn format_hhmm(min: u16) -> String {
    let m = min.min(1439);
    format!("{:02}:{:02}", m / 60, m % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Weekday::*;

    fn sched(days: u8, from: &str, to: &str) -> AltSchedule {
        AltSchedule { enabled: true, days, from_min: parse_hhmm(from).unwrap(), to_min: parse_hhmm(to).unwrap() }
    }
    fn hm(s: &str) -> u16 {
        parse_hhmm(s).unwrap()
    }

    #[test]
    fn daytime_window_boundaries() {
        let s = sched(EVERY_DAY, "08:00", "20:00");
        assert!(!s.active_at(Mon, hm("07:59")));
        assert!(s.active_at(Mon, hm("08:00")), "from is inclusive");
        assert!(s.active_at(Mon, hm("19:59")));
        assert!(!s.active_at(Mon, hm("20:00")), "to is exclusive");
        let off = AltSchedule { enabled: false, ..s };
        assert!(!off.active_at(Mon, hm("12:00")));
    }

    #[test]
    fn days_of_week() {
        let s = sched(WEEKDAYS, "09:00", "17:00");
        assert!(s.active_at(Fri, hm("12:00")));
        assert!(!s.active_at(Sat, hm("12:00")));
        assert!(!s.active_at(Sun, hm("12:00")));
        let none = AltSchedule { days: 0, ..s };
        assert!(!none.active_at(Mon, hm("12:00")));
    }

    #[test]
    fn overnight_window() {
        // Friday night only: Fri 22:00 -> Sat 07:00.
        let s = sched(day_bit(Fri), "22:00", "07:00");
        assert!(!s.active_at(Fri, hm("21:59")));
        assert!(s.active_at(Fri, hm("22:00")));
        assert!(s.active_at(Fri, hm("23:59")));
        assert!(s.active_at(Sat, hm("00:00")), "carries past midnight");
        assert!(s.active_at(Sat, hm("06:59")));
        assert!(!s.active_at(Sat, hm("07:00")));
        assert!(!s.active_at(Sat, hm("22:30")), "Saturday is not a scheduled day");
        assert!(!s.active_at(Fri, hm("03:00")), "Thursday night is not scheduled");
        // Sunday night wraps to Monday morning.
        let s = sched(day_bit(Sun), "23:00", "01:00");
        assert!(s.active_at(Mon, hm("00:30")));
        assert!(!s.active_at(Sun, hm("00:30")));
    }

    #[test]
    fn same_from_and_to_is_the_whole_day() {
        let s = sched(day_bit(Wed), "00:00", "00:00");
        assert!(s.active_at(Wed, 0));
        assert!(s.active_at(Wed, 1439));
        assert!(!s.active_at(Thu, 0));
    }

    #[test]
    fn manual_toggle_holds_until_the_schedule_changes() {
        let mut sw = AltSwitch::default();
        assert!(!sw.active(false));
        assert!(sw.active(true), "schedule alone");
        // Inside the window the user turns it off: stays off for the window...
        sw.set(false, true);
        assert!(!sw.active(true));
        assert!(!sw.active(true));
        // ...the window ends, the schedule takes over (off) and then on again.
        assert!(!sw.active(false));
        assert!(sw.active(true));
        // Without a schedule a toggle holds.
        let mut sw = AltSwitch::default();
        sw.set(true, false);
        for _ in 0..3 {
            assert!(sw.active(false));
        }
        sw.set(false, false);
        assert!(!sw.active(false));
    }

    #[test]
    fn limits_pick_and_convert() {
        let bw = Bandwidth {
            normal: SpeedLimits { down: Some(5 << 20), up: None },
            alt: SpeedLimits { down: Some(100 << 10), up: Some(10 << 10) },
            ..Default::default()
        };
        assert_eq!(bw.limits(false).down, Some(5 << 20));
        assert_eq!(bw.limits(true).up, Some(10 << 10));
        let l = bw.limits(true).to_librqbit();
        assert_eq!(l.download_bps.map(|n| n.get()), Some(100 << 10));
        assert_eq!(nz(Some(0)), None);
        assert_eq!(nz(Some(u64::MAX)).map(|n| n.get()), Some(u32::MAX));
    }

    #[test]
    fn hhmm() {
        assert_eq!(parse_hhmm("7:05"), Some(425));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12"), None);
        assert_eq!(format_hhmm(425), "07:05");
    }

    #[test]
    fn schedule_json_defaults() {
        let s: AltSchedule = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert_eq!((s.days, s.from_min, s.to_min), (EVERY_DAY, 480, 1200));
    }
}
