//! Desktop preferences. Download folder and trackers live in torust's shared
//! config.json (the TUI reads them too); the rest goes to `gui.json` beside it.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct Prefs {
    pub download_dir: PathBuf,
    pub trackers: Vec<String>,
    /// 0 = unlimited. Applied when the engine starts.
    pub max_downloads: usize,
    /// Interface name or IP to bind to (VPN); None = any.
    pub vpn_interface: Option<String>,
    /// Seed limit for new downloads; None = seed until stopped.
    pub seed_time_ms: Option<u64>,
    pub recent: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            download_dir: torust::config::default_download_dir(),
            trackers: vec![],
            max_downloads: 3,
            vpn_interface: None,
            seed_time_ms: None,
            recent: vec![],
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
    from_files(cfg, g)
}

fn from_files(cfg: torust::config::Config, g: GuiFile) -> Prefs {
    Prefs {
        download_dir: cfg.download_dir,
        trackers: cfg.trackers,
        max_downloads: g.max_downloads.unwrap_or(3),
        vpn_interface: g.vpn_interface.filter(|s| !s.trim().is_empty()),
        seed_time_ms: g.seed_time_ms.filter(|ms| *ms > 0),
        recent: g.recent,
    }
}

/// Blocking (small files); call from a background task.
pub fn save(p: &Prefs) -> anyhow::Result<()> {
    let mut cfg = torust::config::load_config();
    cfg.download_dir = p.download_dir.clone();
    cfg.trackers = p.trackers.clone();
    torust::config::save_config(&cfg)?;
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
}

impl Form {
    pub fn from_prefs(p: &Prefs) -> Self {
        Self {
            download_dir: p.download_dir.to_string_lossy().into_owned(),
            max_downloads: p.max_downloads.to_string(),
            trackers: p.trackers.join(" "),
            vpn_interface: p.vpn_interface.clone().unwrap_or_default(),
            seed_time: p.seed_time_ms.map(format_duration).unwrap_or_default(),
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
        let iface = self.vpn_interface.trim();
        Ok(Prefs {
            download_dir: torust::config::normalize_dir(dir),
            trackers: torust::config::parse_trackers(&self.trackers),
            max_downloads,
            vpn_interface: (!iface.is_empty()).then(|| iface.to_string()),
            seed_time_ms,
            recent: base.recent.clone(),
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
}
