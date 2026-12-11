//! Transfer settings in config.json, shared by the desktop app, the TUI and
//! the daemon (Android keeps its own settings and never reads these):
//!
//! - `downloadLimit` / `uploadLimit`: torrent speed caps (number of bytes/s
//!   or "5MB"); absent = unlimited.
//! - `altDownloadLimit` / `altUploadLimit`, `altSpeed` (the manual switch),
//!   `altSchedule` `{enabled, days, fromMin, toMin}`: the alternative limits.
//! - `seedRatio`: stop seeding at this upload/size ratio; absent = never.
//! - `peerPort`: fixed listen port; absent = this install's saved random port.
//! - `upnp`: false turns UPnP port forwarding off (on when absent).
//!
//! Every default keeps the behaviour from before these settings existed.
use crate::engine::bandwidth::{AltSchedule, Bandwidth, SpeedLimits};
use serde_json::{Map, Value};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct Transfer {
    pub bandwidth: Bandwidth,
    pub seed_ratio: Option<f64>,
    pub peer_port: Option<u16>,
    pub upnp: bool,
}

impl Default for Transfer {
    fn default() -> Self {
        Self { bandwidth: Bandwidth::default(), seed_ratio: None, peer_port: None, upnp: true }
    }
}

fn rate(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64().filter(|n| *n > 0),
        Value::String(s) => crate::http::limiter::parse_rate(s),
        _ => None,
    }
}

/// A usable ratio: finite and above zero.
pub fn valid_ratio(r: f64) -> Option<f64> {
    (r.is_finite() && r > 0.0).then_some(r)
}

pub fn from_value(raw: &Value) -> Transfer {
    let g = |k: &str| raw.get(k);
    Transfer {
        bandwidth: Bandwidth {
            normal: SpeedLimits { down: rate(g("downloadLimit")), up: rate(g("uploadLimit")) },
            alt: SpeedLimits { down: rate(g("altDownloadLimit")), up: rate(g("altUploadLimit")) },
            alt_on: g("altSpeed").and_then(Value::as_bool).unwrap_or(false),
            schedule: g("altSchedule").and_then(|v| serde_json::from_value::<AltSchedule>(v.clone()).ok()).unwrap_or_default(),
        },
        seed_ratio: g("seedRatio").and_then(Value::as_f64).and_then(valid_ratio),
        peer_port: g("peerPort").and_then(Value::as_u64).filter(|p| (1..=65535).contains(p)).map(|p| p as u16),
        upnp: g("upnp").and_then(Value::as_bool).unwrap_or(true),
    }
}

pub fn load() -> Transfer {
    load_from(&super::config_file())
}

pub fn load_from(file: &Path) -> Transfer {
    let raw: Value = super::read_json(file).unwrap_or_default();
    from_value(&raw)
}

/// `load`, then TORUST_DOWNLOAD_LIMIT / TORUST_UPLOAD_LIMIT ("5MB", "0" =
/// unlimited) on top. For the TUI and daemon; the desktop app shows and saves
/// the file's values.
pub fn load_with_env() -> Transfer {
    let mut t = load();
    if let Ok(v) = std::env::var("TORUST_DOWNLOAD_LIMIT") {
        t.bandwidth.normal.down = crate::http::limiter::parse_rate(&v);
    }
    if let Ok(v) = std::env::var("TORUST_UPLOAD_LIMIT") {
        t.bandwidth.normal.up = crate::http::limiter::parse_rate(&v);
    }
    t
}

fn put(m: &mut Map<String, Value>, k: &str, v: Option<Value>) {
    match v {
        Some(v) => {
            m.insert(k.into(), v);
        }
        None => {
            m.remove(k);
        }
    }
}

/// Lay the transfer keys over `m` (defaults remove their key).
pub fn write_into(m: &mut Map<String, Value>, t: &Transfer) {
    let bw = &t.bandwidth;
    put(m, "downloadLimit", bw.normal.down.map(Value::from));
    put(m, "uploadLimit", bw.normal.up.map(Value::from));
    put(m, "altDownloadLimit", bw.alt.down.map(Value::from));
    put(m, "altUploadLimit", bw.alt.up.map(Value::from));
    put(m, "altSpeed", bw.alt_on.then_some(Value::Bool(true)));
    put(m, "altSchedule", (bw.schedule != AltSchedule::default()).then(|| serde_json::to_value(bw.schedule).unwrap_or_default()));
    put(m, "seedRatio", t.seed_ratio.and_then(valid_ratio).map(Value::from));
    put(m, "peerPort", t.peer_port.map(Value::from));
    put(m, "upnp", (!t.upnp).then_some(Value::Bool(false)));
}

/// Save into config.json, keeping every other key. Blocking.
pub fn save(t: &Transfer) -> anyhow::Result<()> {
    save_to(&super::config_file(), t)
}

pub fn save_to(file: &Path, t: &Transfer) -> anyhow::Result<()> {
    let mut m: Map<String, Value> = super::read_json(file).unwrap_or_default();
    write_into(&mut m, t);
    super::write_json_atomic(file, &m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_keep_old_behaviour() {
        let t = from_value(&serde_json::json!({}));
        assert_eq!(t, Transfer::default());
        assert!(t.bandwidth.normal.is_unlimited() && t.upnp && t.seed_ratio.is_none() && t.peer_port.is_none());
        let mut m = Map::new();
        write_into(&mut m, &t);
        assert!(m.is_empty(), "defaults write nothing: {m:?}");
    }

    #[test]
    fn round_trip_keeps_other_keys() {
        let root = std::env::temp_dir().join(format!("torust-transfer-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let f = root.join("config.json");
        std::fs::write(&f, r#"{"mine": 1, "downloadLimit": "2MB", "seedRatio": -1, "peerPort": 70000}"#).unwrap();
        let mut t = load_from(&f);
        assert_eq!(t.bandwidth.normal.down, Some(2 << 20));
        assert_eq!((t.seed_ratio, t.peer_port), (None, None), "bad values are ignored");
        t.bandwidth.alt = SpeedLimits { down: Some(1000), up: Some(500) };
        t.bandwidth.schedule = AltSchedule { enabled: true, days: 0x60, from_min: 22 * 60, to_min: 7 * 60 };
        t.seed_ratio = Some(1.5);
        t.peer_port = Some(51413);
        t.upnp = false;
        save_to(&f, &t).unwrap();
        assert_eq!(load_from(&f), t);
        let raw = std::fs::read_to_string(&f).unwrap();
        assert!(raw.contains("\"mine\""));
        let _ = std::fs::remove_dir_all(root);
    }
}
