//! Paths + config.json. Ports config/paths.ts and config/config.ts.
//! Custom indexers (`indexers` key) are parsed by sources::custom.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub mod agents;
pub mod transfer;

pub const APP_NAME: &str = "torust";

pub struct Paths {
    pub data: PathBuf,
    pub config: PathBuf,
}

static PATHS: OnceLock<Paths> = OnceLock::new();
static DOWNLOAD_DIR: OnceLock<PathBuf> = OnceLock::new();

impl Paths {
    /// `<base>/data` + `<base>/config` (TORUST_STATE_DIR / set_base_dir layout).
    pub fn under(base: &Path) -> Self {
        Paths { data: base.join("data"), config: base.join("config") }
    }
}

/// TORUST_STATE_DIR relocates everything (tests / portable).
pub fn paths() -> &'static Paths {
    PATHS.get_or_init(|| {
        if let Ok(o) = std::env::var("TORUST_STATE_DIR") {
            return Paths::under(&PathBuf::from(o));
        }
        let d = directories::ProjectDirs::from("", "", APP_NAME).expect("home dir");
        Paths { data: d.data_dir().to_path_buf(), config: d.config_dir().to_path_buf() }
    })
}

/// Put state + config under `base` (embedders without a home dir, e.g.
/// Android). Must run before the first `paths()` call; returns false when the
/// layout was already fixed somewhere else.
pub fn set_base_dir(base: PathBuf) -> bool {
    let want = Paths::under(&base);
    let got = PATHS.get_or_init(|| Paths::under(&base));
    got.data == want.data && got.config == want.config
}

/// Override the default download dir (used when config.json names none).
/// First call wins; returns false when a different dir was already set.
pub fn set_download_dir(dir: PathBuf) -> bool {
    DOWNLOAD_DIR.get_or_init(|| dir.clone()) == &dir
}

pub fn home() -> PathBuf {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
}
pub fn default_download_dir() -> PathBuf {
    match DOWNLOAD_DIR.get() {
        Some(d) => d.clone(),
        None => home().join("Downloads").join(APP_NAME),
    }
}
pub fn config_file() -> PathBuf { paths().config.join("config.json") }
pub fn queue_file() -> PathBuf { paths().data.join("queue.json") }
pub fn history_file() -> PathBuf { paths().data.join("history.json") }
pub fn seeds_file() -> PathBuf { paths().data.join("seeds.json") }
/// Per-torrent .torrent metadata kept for fast re-seed.
pub fn torrents_dir() -> PathBuf { paths().data.join("torrents") }
/// librqbit session persistence + fastresume.
pub fn session_dir() -> PathBuf { paths().data.join("session") }
pub fn boot_marker_file() -> PathBuf { paths().data.join("boot.marker") }
pub fn logs_dir() -> PathBuf { paths().data.join("logs") }
pub fn cache_dir() -> PathBuf { paths().data.join("cache") }
/// Unix socket the running TUI listens on for magnets handed over by a later launch.
pub fn handoff_endpoint() -> PathBuf { paths().data.join("handoff.sock") }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Corners {
    #[default]
    Round,
    Square,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub download_dir: PathBuf,
    pub trackers: Vec<String>,
    /// Add torust's short list of public trackers to public torrents
    /// (`defaultTrackers`, on unless set to false).
    pub default_trackers: bool,
    pub corners: Corners,
    /// Raw `indexers` value, handed to sources::custom.
    pub indexers: serde_json::Value,
    /// Search the old built-in sources too (`builtinIndexers`, off unless
    /// set to true; TORUST_BUILTIN_INDEXERS wins over it).
    pub builtin_indexers: bool,
    /// Interface language (`language`); None follows the system locale.
    pub language: Option<crate::i18n::Lang>,
}

impl Default for Config {
    fn default() -> Self {
        Self { download_dir: default_download_dir(), trackers: vec![], default_trackers: true, corners: Corners::Round, indexers: serde_json::Value::Null, builtin_indexers: false, language: None }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawConfig {
    download_dir: Option<serde_json::Value>,
    trackers: Option<serde_json::Value>,
    default_trackers: Option<serde_json::Value>,
    corners: Option<serde_json::Value>,
    indexers: Option<serde_json::Value>,
    builtin_indexers: Option<serde_json::Value>,
    language: Option<serde_json::Value>,
}

/// Decode bytes a hand editor may have saved as UTF-8 (BOM) or UTF-16.
pub fn decode_text(bytes: &[u8]) -> String {
    let (cow, _, _) = match encoding_rs::Encoding::for_bom(bytes) {
        Some((enc, _)) => enc.decode(bytes),
        None => encoding_rs::UTF_8.decode(bytes),
    };
    cow.into_owned()
}

/// "~/x" -> home/x; relative stays relative to home.
pub fn normalize_dir(input: &str) -> PathBuf {
    let t = input.trim();
    if t == "~" { return home(); }
    if let Some(rest) = t.strip_prefix("~/") { return home().join(rest); }
    let p = PathBuf::from(t);
    if p.is_absolute() { p } else { home().join(p) }
}

/// Make sure downloads can land in `input` ("~/x", relative = under home):
/// create it, then write and delete a probe file. Returns the absolute folder,
/// or a message naming the folder and the OS error. Blocking.
pub fn check_dir(input: &str) -> Result<PathBuf, String> {
    if input.trim().is_empty() {
        return Err("Pick a folder".into());
    }
    let dir = normalize_dir(input);
    let shown = dir.display();
    if dir.exists() && !dir.is_dir() {
        return Err(format!("{shown} is a file, not a folder"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {shown}: {e}"))?;
    let probe = dir.join(format!(".torust-probe-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|e| format!("Can't write to {shown}: {e}"))?;
    let _ = std::fs::remove_file(&probe);
    Ok(dir)
}

pub fn load_config() -> Config {
    load_config_from(&config_file())
}

/// `load_config` for an explicit config.json path.
pub fn load_config_from(file: &Path) -> Config {
    let Ok(bytes) = std::fs::read(file) else { return Config::default() };
    let Ok(raw) = serde_json::from_str::<RawConfig>(&decode_text(&bytes)) else { return Config::default() };
    let mut cfg = Config::default();
    if let Some(serde_json::Value::String(d)) = raw.download_dir {
        if !d.is_empty() { cfg.download_dir = normalize_dir(&d); }
    }
    if let Some(serde_json::Value::Array(a)) = raw.trackers {
        cfg.trackers = a.into_iter().filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(String::from)).collect();
    }
    if let Some(serde_json::Value::Bool(false)) = raw.default_trackers {
        cfg.default_trackers = false;
    }
    if let Some(serde_json::Value::String(c)) = raw.corners {
        if c.trim().eq_ignore_ascii_case("square") { cfg.corners = Corners::Square; }
    }
    cfg.indexers = raw.indexers.unwrap_or(serde_json::Value::Null);
    if let Some(serde_json::Value::Bool(true)) = raw.builtin_indexers {
        cfg.builtin_indexers = true;
    }
    if let Some(serde_json::Value::String(l)) = raw.language {
        cfg.language = crate::i18n::Lang::parse(&l);
    }
    crate::i18n::set(cfg.language.unwrap_or_else(crate::i18n::Lang::system));
    cfg
}

/// Lay known fields over whatever the file has (keeps hand-written keys).
pub fn save_config(cfg: &Config) -> anyhow::Result<()> {
    save_config_to(&config_file(), cfg)
}

/// `save_config` for an explicit config.json path.
pub fn save_config_to(file: &Path, cfg: &Config) -> anyhow::Result<()> {
    let mut obj = match std::fs::read(file) {
        Ok(b) => {
            let text = decode_text(&b);
            match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(serde_json::Value::Object(m)) => m,
                Ok(_) => Default::default(),
                Err(_) => {
                    let _ = std::fs::write(file.with_extension("json.invalid"), text);
                    Default::default()
                }
            }
        }
        Err(_) => Default::default(),
    };
    obj.insert("downloadDir".into(), cfg.download_dir.to_string_lossy().into());
    obj.insert("trackers".into(), cfg.trackers.clone().into());
    if cfg.corners == Corners::Square { obj.insert("corners".into(), "square".into()); }
    if cfg.default_trackers { obj.remove("defaultTrackers"); } else { obj.insert("defaultTrackers".into(), false.into()); }
    match cfg.language {
        Some(l) => { obj.insert("language".into(), l.code().into()); }
        None => { obj.remove("language"); }
    }
    write_json_atomic(file, &serde_json::Value::Object(obj))
}

/// Write via temp file + rename, owner-only perms. Pretty-printed (for
/// files people edit by hand); see `write_json_atomic_compact`.
pub fn write_json_atomic(file: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    write_bytes_atomic(file, &serde_json::to_vec_pretty(value)?)
}

/// `write_json_atomic` without the indentation (state files the app
/// rewrites often: smaller and faster to write and parse).
pub fn write_json_atomic_compact(file: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    write_bytes_atomic(file, &serde_json::to_vec(value)?)
}

fn write_bytes_atomic(file: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(dir) = file.parent() { std::fs::create_dir_all(dir)?; }
    let tmp = file.with_extension(format!("tmp{}", std::process::id()));
    // Created 0600 from the start (it may hold cookies), never readable by
    // others even for a moment. A stale temp from a crash is replaced.
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    {
        use std::io::Write;
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
    }
    std::fs::rename(&tmp, file)?;
    Ok(())
}

pub fn read_json<T: serde::de::DeserializeOwned>(file: &Path) -> Option<T> {
    let b = std::fs::read(file).ok()?;
    serde_json::from_str(&decode_text(&b)).ok()
}

/// Parse a textarea of trackers (whitespace/comma separated, udp/http/https/wss only).
pub fn parse_trackers(input: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in input.split(|c: char| c.is_whitespace() || c == ',') {
        let t = t.trim();
        if t.is_empty() { continue; }
        let ok = ["udp://", "http://", "https://", "wss://", "ws://"].iter().any(|p| t.to_ascii_lowercase().starts_with(p));
        if ok && !out.iter().any(|x| x == t) { out.push(t.to_string()); }
    }
    out
}

#[cfg(test)]
mod check_dir_tests {
    use super::*;

    #[test]
    fn default_trackers_opt_out_round_trips() {
        let root = std::env::temp_dir().join(format!("torust-cfg-dt-{}", std::process::id()));
        let f = root.join("config.json");
        assert!(load_config_from(&f).default_trackers, "on when there is no file");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&f, r#"{"defaultTrackers": false, "mine": 1}"#).unwrap();
        let mut c = load_config_from(&f);
        assert!(!c.default_trackers);
        save_config_to(&f, &c).unwrap();
        assert!(!load_config_from(&f).default_trackers);
        c.default_trackers = true;
        save_config_to(&f, &c).unwrap();
        let raw = std::fs::read_to_string(&f).unwrap();
        assert!(!raw.contains("defaultTrackers") && raw.contains("mine"));
        assert!(load_config_from(&f).default_trackers);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn builtin_indexers_opt_in() {
        let root = std::env::temp_dir().join(format!("torust-cfg-bi-{}", std::process::id()));
        let f = root.join("config.json");
        assert!(!load_config_from(&f).builtin_indexers, "off when there is no file");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&f, r#"{"indexers": []}"#).unwrap();
        assert!(!load_config_from(&f).builtin_indexers, "off when not set");
        std::fs::write(&f, r#"{"builtinIndexers": "yes"}"#).unwrap();
        assert!(!load_config_from(&f).builtin_indexers, "only a real true turns it on");
        std::fs::write(&f, r#"{"builtinIndexers": true}"#).unwrap();
        let c = load_config_from(&f);
        assert!(c.builtin_indexers);
        save_config_to(&f, &c).unwrap();
        assert!(load_config_from(&f).builtin_indexers, "a save keeps the hand-written key");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn check_dir_creates_and_rejects_files() {
        let root = std::env::temp_dir().join(format!("torust-checkdir-{}", std::process::id()));
        let d = root.join("a/b");
        assert_eq!(check_dir(&d.to_string_lossy()), Ok(d.clone()));
        assert!(d.is_dir());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        let f = root.join("file");
        std::fs::write(&f, b"x").unwrap();
        assert!(check_dir(&f.to_string_lossy()).is_err());
        assert!(check_dir("  ").is_err());
        let _ = std::fs::remove_dir_all(root);
    }
}
