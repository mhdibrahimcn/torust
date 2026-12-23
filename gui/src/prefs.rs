//! Desktop preferences. Download folder, trackers and the direct-download
//! settings live in torust's shared config.json (the TUI and `torust get`
//! read them too); the rest goes to `gui.json` beside it.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use torust::config::agents::AgentPermissions;
use torust::config::transfer::Transfer;
use torust::engine::bandwidth::{self, AltSchedule, SpeedLimits};
use torust::http::download::{DEFAULT_CONNECTIONS, MAX_CONNECTIONS};

/// What to do once every download has finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FinishAction {
    #[default]
    None,
    Quit,
    Sleep,
    Shutdown,
}

impl FinishAction {
    pub const ALL: [FinishAction; 4] = [Self::None, Self::Quit, Self::Sleep, Self::Shutdown];
    pub fn label(self) -> &'static str {
        match self {
            Self::None => torust::i18n::tr("Do nothing"),
            Self::Quit => torust::i18n::tr("Quit torust"),
            Self::Sleep => torust::i18n::tr("Sleep"),
            Self::Shutdown => torust::i18n::tr("Shut down"),
        }
    }

    /// "<this> in 30 s", for the countdown dialog, notification and tray.
    pub fn doing(self) -> &'static str {
        match self {
            Self::None => torust::i18n::tr("Nothing happens"),
            Self::Quit => torust::i18n::tr("torust quits"),
            Self::Sleep => torust::i18n::tr("This computer goes to sleep"),
            Self::Shutdown => torust::i18n::tr("This computer shuts down"),
        }
    }

    /// The tray menu item that stops the countdown.
    pub fn cancel_label(self) -> &'static str {
        match self {
            Self::None => torust::i18n::tr("Cancel"),
            Self::Quit => torust::i18n::tr("Cancel quit"),
            Self::Sleep => torust::i18n::tr("Cancel sleep"),
            Self::Shutdown => torust::i18n::tr("Cancel shutdown"),
        }
    }
}

/// gui.json `desktop`: how the app sits on the desktop. Read with defaults
/// for missing keys, so older files keep working.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Desktop {
    /// A login entry (LaunchAgent, Run key, XDG autostart) starts torust.
    pub open_at_login: bool,
    /// A login start opens to the tray without a window (`--minimized`).
    pub start_minimized: bool,
    /// The tray / menu bar icon.
    pub tray: bool,
    /// The close button hides the window while the tray icon is shown.
    pub close_to_tray: bool,
    /// A system notification when a download finishes or fails, while the
    /// window is in the background.
    pub notify: bool,
    /// Also for direct downloads under `SMALL_DOWNLOAD` bytes.
    pub notify_small: bool,
    /// Notify while the window is in front too.
    pub notify_in_front: bool,
    /// With the system's notification sound.
    pub notify_sound: bool,
    /// No idle sleep while something downloads (the display may sleep).
    pub keep_awake: bool,
    /// Glints, shimmers, rolling numbers and the other motion in the
    /// download list. Off: values still update, without motion.
    pub motion: bool,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            open_at_login: false,
            start_minimized: true,
            tray: true,
            close_to_tray: crate::shell::CLOSE_TO_TRAY_DEFAULT,
            notify: true,
            notify_small: false,
            notify_in_front: false,
            notify_sound: true,
            keep_awake: true,
            motion: true,
        }
    }
}

/// Direct downloads below this size don't notify unless `notify_small`.
pub const SMALL_DOWNLOAD: u64 = 10 * 1024 * 1024;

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
    /// Torrent speed limits, alternative limits and schedule, seed ratio,
    /// listen port and UPnP: config.json, shared with the TUI and daemon.
    pub transfer: Transfer,
    /// gui.json `onFinish`.
    pub on_finish: FinishAction,
    /// gui.json `desktop`.
    pub desktop: Desktop,
    /// gui.json `agents`: what AI agents may do (Integration page). Applied
    /// as soon as it changes, not through the Settings form.
    pub agents: AgentPermissions,
    /// config.json `language`; None follows the system locale.
    pub language: Option<torust::i18n::Lang>,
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
            transfer: Transfer::default(),
            on_finish: FinishAction::None,
            desktop: Desktop::default(),
            agents: AgentPermissions::default(),
            language: None,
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
    #[serde(default, skip_serializing_if = "is_none_action")]
    on_finish: FinishAction,
    #[serde(default)]
    desktop: Desktop,
    #[serde(default)]
    agents: AgentPermissions,
}

fn is_none_action(a: &FinishAction) -> bool {
    *a == FinishAction::None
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
    p.transfer = torust::config::transfer::from_value(&raw);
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
        on_finish: g.on_finish,
        desktop: g.desktop,
        agents: g.agents,
        language: cfg.language,
        ..Prefs::default()
    }
}

/// Blocking (small files); call from a background task.
pub fn save(p: &Prefs) -> anyhow::Result<()> {
    let mut cfg = torust::config::load_config();
    cfg.download_dir = p.download_dir.clone();
    cfg.trackers = p.trackers.clone();
    cfg.language = p.language;
    torust::config::save_config(&cfg)?;
    // save_config keeps keys it doesn't know; add the HTTP ones beside them.
    let file = torust::config::config_file();
    let mut raw: serde_json::Map<String, serde_json::Value> = torust::config::read_json(&file).unwrap_or_default();
    raw.insert("httpConnections".into(), p.http_connections.into());
    match p.http_speed_limit {
        Some(n) => raw.insert("httpSpeedLimit".into(), n.into()),
        None => raw.remove("httpSpeedLimit"),
    };
    torust::config::transfer::write_into(&mut raw, &p.transfer);
    torust::config::write_json_atomic(&file, &raw)?;
    let g = GuiFile {
        max_downloads: Some(p.max_downloads),
        vpn_interface: p.vpn_interface.clone(),
        seed_time_ms: p.seed_time_ms,
        recent: p.recent.clone(),
        on_finish: p.on_finish,
        desktop: p.desktop,
        agents: p.agents,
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
    pub down_limit: String,
    pub up_limit: String,
    pub alt_down: String,
    pub alt_up: String,
    pub sched_on: bool,
    /// Monday = bit 0 (`bandwidth::day_bit`).
    pub sched_days: u8,
    pub sched_from: String,
    pub sched_to: String,
    pub seed_ratio: String,
    /// Empty = automatic (this install's saved port).
    pub peer_port: String,
    pub upnp: bool,
    pub on_finish: FinishAction,
    pub desktop: Desktop,
    pub language: Option<torust::i18n::Lang>,
}

fn rate_text(v: Option<u64>) -> String {
    v.map(format_rate).unwrap_or_default()
}

/// A speed field: "" / "0" / "off" = unlimited, else 500KB, 5MB...
pub fn parse_limit(s: &str, what: &str) -> Result<Option<u64>, String> {
    rate_field(s, what)
}

/// "" / "0" / "off" = None; else a rate like 500KB or 5MB ("/s" allowed).
/// A bare number is refused: "500" would be 500 bytes/s, not what anyone
/// typing it means.
fn rate_field(s: &str, what: &str) -> Result<Option<u64>, String> {
    let s = s.trim();
    if s.is_empty() || s == "0" || s.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    let n = s.trim_end_matches("/s").trim();
    if n.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Err(format!("{what} needs a unit, e.g. {n}KB or {n}MB"));
    }
    torust::http::limiter::parse_rate(s).map(Some).ok_or_else(|| format!("{what} looks like 500KB, 5MB or 1.5MB"))
}

/// 1.0 -> "1", 1.5 -> "1.5".
pub fn format_ratio(r: f64) -> String {
    let s = format!("{r:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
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
            down_limit: rate_text(p.transfer.bandwidth.normal.down),
            up_limit: rate_text(p.transfer.bandwidth.normal.up),
            alt_down: rate_text(p.transfer.bandwidth.alt.down),
            alt_up: rate_text(p.transfer.bandwidth.alt.up),
            sched_on: p.transfer.bandwidth.schedule.enabled,
            sched_days: p.transfer.bandwidth.schedule.days,
            sched_from: bandwidth::format_hhmm(p.transfer.bandwidth.schedule.from_min),
            sched_to: bandwidth::format_hhmm(p.transfer.bandwidth.schedule.to_min),
            seed_ratio: p.transfer.seed_ratio.map(format_ratio).unwrap_or_default(),
            peer_port: p.transfer.peer_port.map(|p| p.to_string()).unwrap_or_default(),
            upnp: p.transfer.upnp,
            on_finish: p.on_finish,
            desktop: p.desktop,
            language: p.language,
        }
    }

    /// Validate into prefs (recent searches carried over from `base`).
    pub fn to_prefs(&self, base: &Prefs) -> Result<Prefs, String> {
        let dir = self.download_dir.trim();
        if dir.is_empty() {
            return Err(torust::i18n::tr("Pick a download folder").into());
        }
        let max_downloads = match self.max_downloads.trim() {
            "" => 0,
            s => s.parse::<usize>().map_err(|_| torust::i18n::tr("Max downloads must be a whole number (0 = unlimited)").to_string())?,
        };
        let seed_time_ms = match self.seed_time.trim() {
            "" | "0" => None,
            s => Some(torust::util::format::parse_duration(s).ok_or_else(|| torust::i18n::tr("Seed time looks like 30m, 2h or 1d").to_string())?),
        };
        let conns_err = || torust::i18n::trf("Connections per download is a number from 1 to {MAX_CONNECTIONS}", &[&MAX_CONNECTIONS]);
        let http_connections = match self.http_connections.trim() {
            "" => DEFAULT_CONNECTIONS,
            s => s.parse::<usize>().ok().filter(|n| (1..=MAX_CONNECTIONS).contains(n)).ok_or_else(conns_err)?,
        };
        let http_speed_limit = match self.http_speed_limit.trim() {
            "" | "0" => None,
            s if s.eq_ignore_ascii_case("off") => None,
            s => Some(torust::http::limiter::parse_rate(s).ok_or_else(|| torust::i18n::tr("Speed limit looks like 500KB, 5MB or 1.5MB").to_string())?),
        };
        let seed_ratio = match self.seed_ratio.trim() {
            "" | "0" => None,
            s => Some(
                s.parse::<f64>()
                    .ok()
                    .and_then(torust::config::transfer::valid_ratio)
                    .ok_or_else(|| torust::i18n::tr("Share ratio is a number like 1 or 2.5 (empty = no limit)").to_string())?,
            ),
        };
        let peer_port = match self.peer_port.trim() {
            "" | "0" => None,
            s => Some(
                s.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| torust::i18n::tr("Listening port is a number from 1 to 65535 (empty = automatic)").to_string())?,
            ),
        };
        let time = |s: &str| bandwidth::parse_hhmm(s).ok_or_else(|| torust::i18n::tr("Schedule times look like 08:00 or 22:30").to_string());
        let schedule = AltSchedule { enabled: self.sched_on, days: self.sched_days, from_min: time(&self.sched_from)?, to_min: time(&self.sched_to)? };
        if schedule.enabled && schedule.days & bandwidth::EVERY_DAY == 0 {
            return Err(torust::i18n::tr("Pick at least one day for the schedule").into());
        }
        let transfer = Transfer {
            bandwidth: bandwidth::Bandwidth {
                normal: SpeedLimits { down: rate_field(&self.down_limit, torust::i18n::tr("Download limit"))?, up: rate_field(&self.up_limit, torust::i18n::tr("Upload limit"))? },
                alt: SpeedLimits { down: rate_field(&self.alt_down, torust::i18n::tr("Alternative download limit"))?, up: rate_field(&self.alt_up, torust::i18n::tr("Alternative upload limit"))? },
                alt_on: base.transfer.bandwidth.alt_on,
                schedule,
            },
            seed_ratio,
            peer_port,
            upnp: self.upnp,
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
            transfer,
            on_finish: self.on_finish,
            desktop: self.desktop,
            agents: base.agents,
            language: self.language,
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

/// bytes/s -> "5 MB/s" / "512 KB/s" / "1000 B/s" (what parse_rate reads back).
pub fn format_rate(n: u64) -> String {
    const K: u64 = 1024;
    if n >= K * K && n % (K * K) == 0 {
        format!("{} MB/s", n / (K * K))
    } else if n >= K && n % K == 0 {
        format!("{} KB/s", n / K)
    } else {
        format!("{n} B/s")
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
        assert_eq!(Form::from_prefs(&p).http_speed_limit, "5 MB/s");
        // What the form shows reads back the same.
        f.http_speed_limit = "5 MB/s".into();
        assert_eq!(f.to_prefs(&base).unwrap().http_speed_limit, Some(5 * 1024 * 1024));
        f.http_speed_limit = "fast".into();
        assert!(f.to_prefs(&base).is_err());
        f.http_speed_limit = "off".into();
        assert_eq!(f.to_prefs(&base).unwrap().http_speed_limit, None);
        assert_eq!(format_rate(1536), "1536 B/s");
        assert_eq!(format_rate(512 * 1024), "512 KB/s");
        for n in [1536, 512 * 1024, 5 << 20] {
            assert_eq!(parse_limit(&format_rate(n), "x"), Ok(Some(n)));
        }
        // A bare number would be bytes/s: refused, with a hint.
        assert_eq!(parse_limit("500", "Download limit"), Err("Download limit needs a unit, e.g. 500KB or 500MB".into()));
        assert!(parse_limit("1.5", "x").is_err());
        assert_eq!(parse_limit("0", "x"), Ok(None));
        assert_eq!(parse_limit("500kb/s", "x"), Ok(Some(500 * 1024)));
    }

    #[test]
    fn transfer_settings_validate_and_round_trip() {
        let base = Prefs::default();
        let f0 = Form::from_prefs(&base);
        // Defaults keep the old behaviour: no limits, automatic port, UPnP on.
        assert_eq!(f0.to_prefs(&base).unwrap().transfer, Transfer::default());
        assert_eq!((f0.down_limit.as_str(), f0.peer_port.as_str(), f0.upnp), ("", "", true));
        let mut f = f0.clone();
        f.down_limit = "5MB".into();
        f.up_limit = "512KB".into();
        f.alt_down = "100KB".into();
        f.sched_on = true;
        f.sched_days = bandwidth::WEEKDAYS;
        f.sched_from = "22:00".into();
        f.sched_to = "7:00".into();
        f.seed_ratio = "1.5".into();
        f.peer_port = "51413".into();
        f.upnp = false;
        f.on_finish = FinishAction::Sleep;
        let p = f.to_prefs(&base).unwrap();
        let t = &p.transfer;
        assert_eq!(t.bandwidth.normal, SpeedLimits { down: Some(5 << 20), up: Some(512 << 10) });
        assert_eq!(t.bandwidth.alt, SpeedLimits { down: Some(100 << 10), up: None });
        assert_eq!((t.bandwidth.schedule.from_min, t.bandwidth.schedule.to_min), (22 * 60, 7 * 60));
        assert_eq!((t.seed_ratio, t.peer_port, t.upnp), (Some(1.5), Some(51413), false));
        let back = Form::from_prefs(&p);
        assert_eq!((back.sched_to.as_str(), back.seed_ratio.as_str(), back.on_finish), ("07:00", "1.5", FinishAction::Sleep));
        assert_eq!(back.to_prefs(&p).unwrap(), p);
        for (field, bad, msg) in [
            (0, "fast", "Download limit"),
            (1, "-1", "Share ratio"),
            (2, "70000", "Listening port"),
            (3, "25:00", "Schedule times"),
        ] {
            let mut g = f.clone();
            match field {
                0 => g.down_limit = bad.into(),
                1 => g.seed_ratio = bad.into(),
                2 => g.peer_port = bad.into(),
                _ => g.sched_from = bad.into(),
            }
            assert!(g.to_prefs(&base).unwrap_err().contains(msg), "{bad}");
        }
        let mut g = f.clone();
        g.sched_days = 0;
        assert!(g.to_prefs(&base).unwrap_err().contains("at least one day"));
        assert_eq!(format_ratio(2.0), "2");
    }

    #[test]
    fn desktop_settings_default_and_round_trip() {
        let d = Desktop::default();
        assert!(!d.open_at_login && d.start_minimized && d.tray && d.notify && !d.notify_small && d.keep_awake);
        assert!(!d.notify_in_front && d.notify_sound);
        assert_eq!(d.close_to_tray, !cfg!(target_os = "macos"));
        // an old gui.json has no `desktop`; a partial one keeps the other defaults
        let g: GuiFile = serde_json::from_str(r#"{"maxDownloads":2}"#).unwrap();
        assert_eq!(g.desktop, d);
        let g: GuiFile = serde_json::from_str(r#"{"desktop":{"openAtLogin":true,"keepAwake":false}}"#).unwrap();
        assert!(g.desktop.open_at_login && !g.desktop.keep_awake && g.desktop.tray && g.desktop.notify_sound);
        let base = Prefs::default();
        let mut f = Form::from_prefs(&base);
        f.desktop.notify_small = true;
        f.desktop.notify_in_front = true;
        f.desktop.notify_sound = false;
        let p = f.to_prefs(&base).unwrap();
        assert!(p.desktop.notify_small && p.desktop.notify_in_front && !p.desktop.notify_sound);
        let json = serde_json::to_value(GuiFile { desktop: p.desktop, ..Default::default() }).unwrap();
        assert_eq!(json["desktop"]["notifySmall"], true);
        assert_eq!((json["desktop"]["notifyInFront"].clone(), json["desktop"]["notifySound"].clone()), (true.into(), false.into()));
        let back: GuiFile = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back.desktop, p.desktop);
        assert_eq!(json["desktop"]["closeToTray"], !cfg!(target_os = "macos"));
    }

    #[test]
    fn agent_switches_default_on_and_round_trip() {
        // an older gui.json has no `agents`: every switch on
        let g: GuiFile = serde_json::from_str(r#"{"maxDownloads":2}"#).unwrap();
        assert_eq!(g.agents, AgentPermissions::default());
        assert!(g.agents.enabled && g.agents.delete_files);
        let g: GuiFile = serde_json::from_str(r#"{"agents":{"deleteFiles":false,"limits":false}}"#).unwrap();
        assert!(g.agents.enabled && g.agents.remove && !g.agents.delete_files && !g.agents.limits);
        let p = from_files(torust::config::Config::default(), g);
        // the Settings form leaves them alone
        let mut f = Form::from_prefs(&p);
        f.max_downloads = "5".into();
        assert_eq!(f.to_prefs(&p).unwrap().agents, p.agents);
        let json = serde_json::to_value(GuiFile { agents: p.agents, ..Default::default() }).unwrap();
        assert_eq!(json["agents"]["deleteFiles"], false);
        assert_eq!(json["agents"]["pauseResume"], true);
    }

    #[test]
    fn http_settings_from_config_json() {
        let raw = serde_json::json!({ "httpConnections": 64, "httpSpeedLimit": "2MB" });
        assert_eq!(http_from_raw(&raw), (32, Some(2 * 1024 * 1024)));
        assert_eq!(http_from_raw(&serde_json::json!({})), (16, None));
        assert_eq!(http_from_raw(&serde_json::json!({ "httpSpeedLimit": 0 })), (16, None));
    }
}
