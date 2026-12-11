//! Desktop preferences. Download folder, trackers and the direct-download
//! settings live in torust's shared config.json (the TUI and `torust get`
//! read them too); the rest goes to `gui.json` beside it.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use torust::http::download::{DEFAULT_CONNECTIONS, MAX_CONNECTIONS};

#[derive(Debug, Clone, PartialEq)]
pub struct Prefs {
    pub download_dir: PathBuf,
    pub trackers: Vec<String>,
    /// config.json `defaultTrackers` (read-only here: set by hand to opt out
    /// of torust's public tracker list). Applied when the engine starts.
    pub default_trackers: bool,
    /// 0 = unlimited. Applied when the engine starts.
    pub max_downloads: usize,
    /// Interface name or IP to bind to (VPN); None = any.
    pub vpn_interface: Option<String>,
    /// Seed limit for new downloads; None = seed until stopped.
    pub seed_time_ms: Option<u64>,
    pub recent: Vec<String>,
    /// Connections per direct (HTTP) download, 1-32.
    pub http_connections: usize,
    /// Cap for direct downloads in bytes/s; None = off.
    pub http_speed_limit: Option<u64>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            download_dir: torust::config::default_download_dir(),
            trackers: vec![],
            default_trackers: true,
            max_downloads: 3,
            vpn_interface: None,
            seed_time_ms: None,
            recent: vec![],
            http_connections: DEFAULT_CONNECTIONS,
            http_speed_limit: None,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GuiFile {
    #[serde(default)]
    max_downloads: Option<usize>,
    #[serde(default)]
    vpn_interface: Option<String>,
    #[serde(default)]
    seed_time_ms: Option<u64>,
    #[serde(default)]
    recent: Vec<String>,
}

pub fn gui_file() -> PathBuf {
    torust::config::paths().config.join("gui.json")
}

/// Saved prefs only. A TORUST_MAX_DOWNLOADS override is applied when the
/// engine starts (`engine::effective_max_downloads`) and never lands here, so
/// it is not written back to gui.json or shown as the saved setting.
pub fn load() -> Prefs {
    let cfg = torust::config::load_config();
    let g: GuiFile = torust::config::read_json(&gui_file()).unwrap_or_default();
    let raw: serde_json::Value = torust::config::read_json(&torust::config::config_file()).unwrap_or_default();
    let mut p = from_files(cfg, g);
    (p.http_connections, p.http_speed_limit) = http_from_raw(&raw);
    p
}

/// config.json `httpConnections` / `httpSpeedLimit` (number or "5MB").
fn http_from_raw(raw: &serde_json::Value) -> (usize, Option<u64>) {
    let conns = raw.get("httpConnections").and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(DEFAULT_CONNECTIONS);
    let limit = match raw.get("httpSpeedLimit") {
        Some(serde_json::Value::Number(n)) => n.as_u64().filter(|n| *n > 0),
        Some(serde_json::Value::String(s)) => torust::http::limiter::parse_rate(s),
        _ => None,
    };
    (conns.clamp(1, MAX_CONNECTIONS), limit)
}

fn from_files(cfg: torust::config::Config, g: GuiFile) -> Prefs {
    Prefs {
        download_dir: cfg.download_dir,
        trackers: cfg.trackers,
        default_trackers: cfg.default_trackers,
        max_downloads: g.max_downloads.unwrap_or(3),
        vpn_interface: g.vpn_interface.filter(|s| !s.trim().is_empty()),
        seed_time_ms: g.seed_time_ms.filter(|ms| *ms > 0),
        recent: g.recent,
        ..Prefs::default()
    }
}

/// Blocking (small files); call from a background task.
pub fn save(p: &Prefs) -> anyhow::Result<()> {
    let mut cfg = torust::config::load_config();
    cfg.download_dir = p.download_dir.clone();
    cfg.trackers = p.trackers.clone();
    torust::config::save_config(&cfg)?;
    // save_config keeps keys it doesn't know; add the HTTP ones beside them.
    let file = torust::config::config_file();
    let mut raw: serde_json::Map<String, serde_json::Value> = torust::config::read_json(&file).unwrap_or_default();
    raw.insert("httpConnections".into(), p.http_connections.into());
    match p.http_speed_limit {
        Some(n) => raw.insert("httpSpeedLimit".into(), n.into()),
        None => raw.remove("httpSpeedLimit"),
    };
    torust::config::write_json_atomic(&file, &raw)?;
    let g = GuiFile {
        max_downloads: Some(p.max_downloads),
        vpn_interface: p.vpn_interface.clone(),
        seed_time_ms: p.seed_time_ms,
        recent: p.recent.clone(),
    };
    torust::config::write_json_atomic(&gui_file(), &g)
}

/// Text-field form of the prefs (what the Settings view edits).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Form {
    pub download_dir: String,
    pub max_downloads: String,
    pub trackers: String,
    pub vpn_interface: String,
    pub seed_time: String,
    pub http_connections: String,
    pub http_speed_limit: String,
}

impl Form {
    pub fn from_prefs(p: &Prefs) -> Self {
        Self {
            download_dir: p.download_dir.to_string_lossy().into_owned(),
            max_downloads: p.max_downloads.to_string(),
            trackers: p.trackers.join(" "),
            vpn_interface: p.vpn_interface.clone().unwrap_or_default(),
            seed_time: p.seed_time_ms.map(format_duration).unwrap_or_default(),
            http_connections: p.http_connections.to_string(),
            http_speed_limit: p.http_speed_limit.map(format_rate).unwrap_or_default(),
        }
    }

    /// Validate into prefs (recent searches carried over from `base`).
    pub fn to_prefs(&self, base: &Prefs) -> Result<Prefs, String> {
        let dir = self.download_dir.trim();
        if dir.is_empty() {
            return Err("Pick a download folder".into());
        }
        let max_downloads = match self.max_downloads.trim() {
            "" => 0,
            s => s.parse::<usize>().map_err(|_| "Max downloads must be a whole number (0 = unlimited)".to_string())?,
        };
        let seed_time_ms = match self.seed_time.trim() {
            "" | "0" => None,
            s => Some(torust::util::format::parse_duration(s).ok_or_else(|| "Seed time looks like 30m, 2h or 1d".to_string())?),
        };
        let conns_err = || format!("Connections per download is a number from 1 to {MAX_CONNECTIONS}");
        let http_connections = match self.http_connections.trim() {
            "" => DEFAULT_CONNECTIONS,
            s => s.parse::<usize>().ok().filter(|n| (1..=MAX_CONNECTIONS).contains(n)).ok_or_else(conns_err)?,
        };
        let http_speed_limit = match self.http_speed_limit.trim() {
            "" | "0" => None,
            s if s.eq_ignore_ascii_case("off") => None,
            s => Some(torust::http::limiter::parse_rate(s).ok_or_else(|| "Speed limit looks like 500KB, 5MB or 1.5MB".to_string())?),
        };
        let iface = self.vpn_interface.trim();
        Ok(Prefs {
            download_dir: torust::config::normalize_dir(dir),
            trackers: torust::config::parse_trackers(&self.trackers),
            max_downloads,
            vpn_interface: (!iface.is_empty()).then(|| iface.to_string()),
            seed_time_ms,
            recent: base.recent.clone(),
            default_trackers: base.default_trackers,
            http_connections,
            http_speed_limit,
        })
    }
}

/// ms -> "2h" / "90m" / "45s" (the largest exact unit).
pub fn format_duration(ms: u64) -> String {
    let s = ms / 1000;
    if s > 0 && s % 86_400 == 0 {
        format!("{}d", s / 86_400)
    } else if s > 0 && s % 3600 == 0 {
        format!("{}h", s / 3600)
    } else if s > 0 && s % 60 == 0 {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

/// bytes/s -> "5MB" / "512KB" / "1000" (what parse_rate reads back).
pub fn format_rate(n: u64) -> String {
    const K: u64 = 1024;
    if n >= K * K && n % (K * K) == 0 {
        format!("{}MB", n / (K * K))
    } else if n >= K && n % K == 0 {
        format!("{}KB", n / K)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_max_downloads_is_not_saved() {
        // The env override only reaches the engine options.
        assert_eq!(crate::engine::effective_max_downloads(5, 20), 20);
        assert_eq!(crate::engine::effective_max_downloads(5, 0), 5);
        // Prefs keep the file value whatever the environment says.
        let g = GuiFile { max_downloads: Some(5), ..Default::default() };
        let p = from_files(torust::config::Config::default(), g);
        assert_eq!(p.max_downloads, 5);
        assert_eq!(Form::from_prefs(&p).max_downloads, "5");
    }

    #[test]
    fn http_settings_validate_and_round_trip() {
        let base = Prefs::default();
        let mut f = Form::from_prefs(&base);
        assert_eq!(f.http_connections, "16");
        assert_eq!(f.http_speed_limit, "");
        f.http_connections = "33".into();
        assert!(f.to_prefs(&base).unwrap_err().contains("1 to 32"));
        f.http_connections = "0".into();
        assert!(f.to_prefs(&base).is_err());
        f.http_connections = "8".into();
        f.http_speed_limit = "5MB".into();
        let p = f.to_prefs(&base).unwrap();
        assert_eq!((p.http_connections, p.http_speed_limit), (8, Some(5 * 1024 * 1024)));
        assert_eq!(Form::from_prefs(&p).http_speed_limit, "5MB");
        f.http_speed_limit = "fast".into();
        assert!(f.to_prefs(&base).is_err());
        f.http_speed_limit = "off".into();
        assert_eq!(f.to_prefs(&base).unwrap().http_speed_limit, None);
        assert_eq!(format_rate(1536), "1536");
        assert_eq!(format_rate(512 * 1024), "512KB");
    }

    #[test]
    fn http_settings_from_config_json() {
        let raw = serde_json::json!({ "httpConnections": 64, "httpSpeedLimit": "2MB" });
        assert_eq!(http_from_raw(&raw), (32, Some(2 * 1024 * 1024)));
        assert_eq!(http_from_raw(&serde_json::json!({})), (16, None));
        assert_eq!(http_from_raw(&serde_json::json!({ "httpSpeedLimit": 0 })), (16, None));
    }
}
