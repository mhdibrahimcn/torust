//! Settings <-> config.json. downloadDir + trackers are the shared torust
//! keys (`config::save_config_to`); the mobile-only knobs live under a
//! "mobile" object in the same file, which save_config keeps intact.
//! httpConnections / httpSpeedLimit are top-level keys shared with the
//! desktop app.
use crate::model::{Settings, TorustError};
use std::path::{Path, PathBuf};
use torust::config;

pub const DEFAULT_MAX_DOWNLOADS: u32 = 3;
pub const DEFAULT_SEED_MINUTES: u32 = 60;
pub const DEFAULT_WIFI_ONLY: bool = true;
const MOBILE_KEY: &str = "mobile";

fn read_obj(file: &Path) -> serde_json::Map<String, serde_json::Value> {
    match config::read_json::<serde_json::Value>(file) {
        Some(serde_json::Value::Object(m)) => m,
        _ => Default::default(),
    }
}

/// Settings from `file`; `fallback_dir` when config.json names no download dir.
pub fn load(file: &Path, fallback_dir: &Path) -> Settings {
    let cfg = config::load_config_from(file);
    let obj = read_obj(file);
    let has_dir = obj.get("downloadDir").and_then(|v| v.as_str()).is_some_and(|s| !s.trim().is_empty());
    let m = obj.get(MOBILE_KEY).and_then(|v| v.as_object());
    let num = |k: &str, d: u32| m.and_then(|m| m.get(k)).and_then(|v| v.as_u64()).map(|v| v.min(u32::MAX as u64) as u32).unwrap_or(d);
    Settings {
        download_dir: if has_dir { cfg.download_dir } else { fallback_dir.to_path_buf() }.to_string_lossy().into_owned(),
        max_downloads: num("maxDownloads", DEFAULT_MAX_DOWNLOADS),
        seed_minutes: num("seedMinutes", DEFAULT_SEED_MINUTES),
        wifi_only: m.and_then(|m| m.get("wifiOnly")).and_then(|v| v.as_bool()).unwrap_or(DEFAULT_WIFI_ONLY),
        trackers: cfg.trackers,
        http_connections: obj
            .get("httpConnections")
            .and_then(|v| v.as_u64())
            .map(|v| v.clamp(1, crate::http::MAX_CONNECTIONS as u64) as u32)
            .unwrap_or(crate::http::DEFAULT_CONNECTIONS),
        http_speed_limit: match obj.get("httpSpeedLimit") {
            Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
            Some(serde_json::Value::String(s)) => torust::http::limiter::parse_rate(s).unwrap_or(0),
            _ => 0,
        },
    }
}

/// Validate + normalize what the app hands in.
pub fn normalize(mut s: Settings) -> Result<Settings, TorustError> {
    let dir = s.download_dir.trim();
    if dir.is_empty() || !Path::new(dir).is_absolute() {
        return Err(TorustError::Invalid { msg: format!("download dir must be an absolute path: {:?}", s.download_dir) });
    }
    s.download_dir = dir.to_string();
    s.trackers = config::parse_trackers(&s.trackers.join("\n"));
    s.http_connections = s.http_connections.clamp(1, crate::http::MAX_CONNECTIONS);
    Ok(s)
}

pub fn save(file: &Path, s: &Settings) -> Result<(), TorustError> {
    let io = |e: anyhow::Error| TorustError::Io { msg: format!("{e:#}") };
    let mut cfg = config::load_config_from(file);
    cfg.download_dir = PathBuf::from(&s.download_dir);
    cfg.trackers = s.trackers.clone();
    config::save_config_to(file, &cfg).map_err(io)?;
    let mut obj = read_obj(file);
    obj.insert(
        MOBILE_KEY.into(),
        serde_json::json!({ "maxDownloads": s.max_downloads, "seedMinutes": s.seed_minutes, "wifiOnly": s.wifi_only }),
    );
    // Top-level keys, the same ones the desktop app reads.
    obj.insert("httpConnections".into(), s.http_connections.into());
    if s.http_speed_limit > 0 {
        obj.insert("httpSpeedLimit".into(), s.http_speed_limit.into());
    } else {
        obj.remove("httpSpeedLimit");
    }
    config::write_json_atomic(file, &serde_json::Value::Object(obj)).map_err(io)
}

/// seedMinutes -> the queue's daemon-wide seed limit (None = no limit).
pub fn seed_time_ms(s: &Settings) -> Option<u64> {
    (s.seed_minutes > 0).then(|| s.seed_minutes as u64 * 60_000)
}
