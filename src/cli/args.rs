//! Command-line parsing. Ports cli/args.ts: same commands, flags and error
//! strings (`error: unknown argument '<arg>'`).
use super::help::is_help_topic;
use crate::types::{NetworkOptions, SourceGroup};
use crate::util::format::parse_duration;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunCmd {
    pub initial_magnet: Option<String>,
    pub initial_torrent: Option<String>,
    pub playlist: Option<bool>,
    pub network: Option<NetworkOptions>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WatchCmd {
    pub dir: String,
    pub download_dir: Option<String>,
    pub seed_time_ms: Option<u64>,
    pub delete_files: bool,
    pub daemon: bool,
    pub playlist: Option<bool>,
    pub network: Option<NetworkOptions>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServeCmd {
    pub port: Option<u16>,
    pub host: Option<String>,
    pub token: Option<String>,
    pub download_dir: Option<String>,
    pub seed_time_ms: Option<u64>,
    pub delete_files: bool,
    pub daemon: bool,
    pub playlist: Option<bool>,
    pub network: Option<NetworkOptions>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeedCmd {
    pub path: String,
    pub seed_time_ms: Option<u64>,
    pub delete_files: bool,
    pub daemon: bool,
    pub network: Option<NetworkOptions>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilesCmd {
    pub port: Option<u16>,
    pub host: Option<String>,
    pub token: Option<String>,
    pub dir: Option<String>,
    pub daemon: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchCmd {
    pub query: String,
    pub category: Option<SourceGroup>,
    pub timeout_ms: Option<u64>,
    pub network: Option<NetworkOptions>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GetCmd {
    pub url: String,
    pub dir: Option<String>,
    pub connections: Option<usize>,
    pub out: Option<String>,
    pub sha256: Option<String>,
    /// Bytes per second.
    pub limit: Option<u64>,
    pub network: Option<NetworkOptions>,
    /// --bond: "auto" or interface names to spread connections over.
    pub bond: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserAction {
    Install,
    Uninstall,
    Status,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BrowserCmd {
    pub action: BrowserAction,
    /// Flags without the dashes ("chrome", "firefox", ...); empty = all.
    pub browsers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CliCommand {
    Version,
    Help(Option<&'static str>),
    Run(RunCmd),
    Watch(WatchCmd),
    Serve(ServeCmd),
    Seed(SeedCmd),
    Files(FilesCmd),
    Attach,
    Update { force: bool },
    Search(SearchCmd),
    Get(GetCmd),
    Browser(BrowserCmd),
    /// The browser extension's native messaging host (stdio).
    NativeHost,
    /// MCP server for AI agents (stdio).
    Mcp,
    Invalid(String),
}

fn invalid(s: impl Into<String>) -> CliCommand {
    CliCommand::Invalid(s.into())
}

/// Valueless boolean flags for the headless subcommands.
const BOOL_FLAGS: [&str; 2] = ["delete-files", "daemon"];

fn split_booleans(args: &[String]) -> (Vec<&'static str>, Vec<String>) {
    let mut bools = Vec::new();
    let mut rest = Vec::new();
    for arg in args {
        match arg.strip_prefix("--").and_then(|f| BOOL_FLAGS.iter().find(|b| **b == f)) {
            Some(b) => bools.push(*b),
            None => rest.push(arg.clone()),
        }
    }
    (bools, rest)
}

/// `--flag value` pairs in first-seen order (a repeated flag keeps its slot,
/// the last value wins), and everything else.
struct Flags {
    pairs: Vec<(String, String)>,
    rest: Vec<String>,
}

impl Flags {
    fn get(&self, k: &str) -> Option<&str> {
        self.pairs.iter().find(|(f, _)| f == k).map(|(_, v)| v.as_str())
    }
    fn owned(&self, k: &str) -> Option<String> {
        self.get(k).map(String::from)
    }
}

fn read_flags(args: &[String]) -> Flags {
    let mut pairs: Vec<(String, String)> = Vec::new();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg.starts_with("--") && i + 1 < args.len() {
            let k = arg[2..].to_string();
            let v = args[i + 1].clone();
            match pairs.iter_mut().find(|(f, _)| *f == k) {
                Some(slot) => slot.1 = v,
                None => pairs.push((k, v)),
            }
            i += 2;
        } else {
            rest.push(arg.clone());
            i += 1;
        }
    }
    Flags { pairs, rest }
}

/// parseInt(raw, 10) > 0, lenient like the TS (`--port abc` is ignored).
fn parse_port(raw: Option<&str>) -> Option<u16> {
    let raw = raw?.trim_start();
    let (sign, digits) = match raw.strip_prefix('-') {
        Some(r) => (-1i64, r),
        None => (1, raw.strip_prefix('+').unwrap_or(raw)),
    };
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    let n: i64 = digits[..end].parse().ok()?;
    let n = n * sign;
    if n > 0 { u16::try_from(n).ok() } else { None }
}

fn seed_time_from(raw: Option<&str>) -> Option<u64> {
    parse_duration(raw?)
}

/// 40-hex or 32-base32 info hash (sources/magnet.ts isInfoHash).
pub fn is_info_hash(input: &str) -> bool {
    let s = input.trim();
    (s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        || (s.len() == 32 && s.bytes().all(|b| b.is_ascii_alphabetic() || (b'2'..=b'7').contains(&b)))
}

pub fn valid_port(n: f64) -> bool {
    n.fract() == 0.0 && (1.0..=65535.0).contains(&n)
}

/// JS `Number(value)` closely enough for a port.
fn js_number(value: &str) -> f64 {
    let t = value.trim();
    if t.is_empty() {
        return 0.0;
    }
    if t.chars().any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E') {
        return f64::NAN;
    }
    t.parse::<f64>().unwrap_or(f64::NAN)
}

pub fn parse_cli_args(argv: &[String]) -> CliCommand {
    parse_cli_args_with_transfer(argv).0
}

/// `parse_cli_args` plus the global transfer flags.
pub fn parse_cli_args_with_transfer(argv: &[String]) -> (CliCommand, TransferFlags) {
    let (argv, tf) = match take_transfer_flags(argv) {
        Ok(v) => v,
        Err(e) => return (CliCommand::Invalid(e), TransferFlags::default()),
    };
    let cmd = match take_network_flags(&argv) {
        Err(e) => CliCommand::Invalid(e),
        Ok((rest, network)) => with_network(with_playlist(&rest), network),
    };
    if !tf.is_empty() && !transfer_flags_allowed(&cmd) {
        return (invalid("--down-limit / --up-limit / --seed-ratio / --no-upnp (use with the TUI, watch, serve, or seed)"), tf);
    }
    (cmd, tf)
}

fn with_playlist(argv: &[String]) -> CliCommand {
    let no_playlist = argv.iter().any(|a| a == "--no-playlist");
    let filtered: Vec<String> = argv.iter().filter(|a| *a != "--no-playlist").cloned().collect();
    let cmd = parse_command(&filtered);
    if !no_playlist {
        return cmd;
    }
    match cmd {
        CliCommand::Invalid(_) | CliCommand::Help(_) | CliCommand::Version => cmd,
        CliCommand::Run(mut c) => {
            c.playlist = Some(false);
            CliCommand::Run(c)
        }
        CliCommand::Watch(mut c) => {
            c.playlist = Some(false);
            CliCommand::Watch(c)
        }
        CliCommand::Serve(mut c) => {
            c.playlist = Some(false);
            CliCommand::Serve(c)
        }
        _ => invalid("--no-playlist (use with the TUI, watch, or serve)"),
    }
}

/// Global `--interface/--peer-port/--dht-port <value>`, taken out before the
/// command is read. Strict on purpose: a dropped kill-switch flag would run
/// unbound.
fn take_network_flags(argv: &[String]) -> Result<(Vec<String>, Option<NetworkOptions>), String> {
    let mut rest = Vec::new();
    let mut network = NetworkOptions::default();
    let mut any = false;
    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        if !matches!(arg.as_str(), "--interface" | "--peer-port" | "--dht-port") {
            rest.push(arg.clone());
            i += 1;
            continue;
        }
        let value = match argv.get(i + 1) {
            Some(v) if !v.starts_with("--") && !v.trim().is_empty() => v,
            _ => return Err(format!("{arg} (missing value)")),
        };
        i += 2;
        if arg == "--interface" {
            if value.trim().parse::<std::net::Ipv6Addr>().is_ok() {
                return Err(format!("{arg} (IPv4 only: '{value}')"));
            }
            network.interface = Some(value.trim().to_string());
        } else {
            let n = js_number(value);
            if !valid_port(n) {
                return Err(format!("{arg} (invalid port '{value}')"));
            }
            if arg == "--peer-port" {
                network.peer_port = Some(n as u16);
            } else {
                network.dht_port = Some(n as u16);
            }
        }
        any = true;
    }
    if network.peer_port.is_some() && network.peer_port == network.dht_port {
        return Err("--dht-port (must differ from --peer-port)".into());
    }
    Ok((rest, any.then_some(network)))
}

/// Global transfer flags, laid over config.json's transfer settings
/// (`config::transfer`). Outer None = flag absent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransferFlags {
    /// `--down-limit <rate>`: Some(None) = unlimited ("0" / "off").
    pub down: Option<Option<u64>>,
    pub up: Option<Option<u64>>,
    /// `--seed-ratio <n>`: Some(None) = no ratio limit ("0").
    pub seed_ratio: Option<Option<f64>>,
    /// `--no-upnp`.
    pub no_upnp: bool,
}

impl TransferFlags {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn apply(&self, t: &mut crate::config::transfer::Transfer) {
        if let Some(v) = self.down {
            t.bandwidth.normal.down = v;
        }
        if let Some(v) = self.up {
            t.bandwidth.normal.up = v;
        }
        if let Some(v) = self.seed_ratio {
            t.seed_ratio = v;
        }
        if self.no_upnp {
            t.upnp = false;
        }
    }
}

/// `--down-limit/--up-limit <rate>`, `--seed-ratio <n>`, `--no-upnp`, taken
/// out before the command is read. Only the TUI, watch, serve and seed run
/// torrents; `torust get` keeps its own `--limit`.
pub fn take_transfer_flags(argv: &[String]) -> Result<(Vec<String>, TransferFlags), String> {
    let mut rest = Vec::new();
    let mut f = TransferFlags::default();
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg == "--no-upnp" {
            f.no_upnp = true;
            i += 1;
            continue;
        }
        if !matches!(arg, "--down-limit" | "--up-limit" | "--seed-ratio") {
            rest.push(argv[i].clone());
            i += 1;
            continue;
        }
        let value = match argv.get(i + 1) {
            Some(v) if !v.starts_with("--") && !v.trim().is_empty() => v.trim(),
            _ => return Err(format!("{arg} (missing value)")),
        };
        i += 2;
        let off = value == "0" || value.eq_ignore_ascii_case("off");
        match arg {
            "--seed-ratio" => {
                let r = if off {
                    None
                } else {
                    Some(value.parse::<f64>().ok().and_then(crate::config::transfer::valid_ratio).ok_or_else(|| format!("{arg} (invalid ratio '{value}')"))?)
                };
                f.seed_ratio = Some(r);
            }
            _ => {
                let r = if off {
                    None
                } else {
                    Some(crate::http::limiter::parse_rate(value).ok_or_else(|| format!("{arg} (invalid rate '{value}')"))?)
                };
                if arg == "--down-limit" {
                    f.down = Some(r);
                } else {
                    f.up = Some(r);
                }
            }
        }
    }
    Ok((rest, f))
}

/// Transfer flags only go with commands that run torrents.
pub fn transfer_flags_allowed(cmd: &CliCommand) -> bool {
    matches!(
        cmd,
        CliCommand::Run(_) | CliCommand::Watch(_) | CliCommand::Serve(_) | CliCommand::Seed(_) | CliCommand::Help(_) | CliCommand::Version | CliCommand::Invalid(_)
    )
}

fn with_network(cmd: CliCommand, network: Option<NetworkOptions>) -> CliCommand {
    let Some(network) = network else { return cmd };
    match cmd {
        CliCommand::Run(mut c) => {
            c.network = Some(network);
            CliCommand::Run(c)
        }
        CliCommand::Watch(mut c) => {
            c.network = Some(network);
            CliCommand::Watch(c)
        }
        CliCommand::Serve(mut c) => {
            c.network = Some(network);
            CliCommand::Serve(c)
        }
        CliCommand::Seed(mut c) => {
            c.network = Some(network);
            CliCommand::Seed(c)
        }
        CliCommand::Search(mut c) => {
            if network.peer_port.is_some() || network.dht_port.is_some() {
                return invalid("--peer-port / --dht-port (use with the TUI, watch, serve, or seed)");
            }
            c.network = Some(network);
            CliCommand::Search(c)
        }
        CliCommand::Get(mut c) => {
            if network.peer_port.is_some() || network.dht_port.is_some() {
                return invalid("--peer-port / --dht-port (use with the TUI, watch, serve, or seed)");
            }
            c.network = Some(network);
            CliCommand::Get(c)
        }
        CliCommand::Invalid(_) | CliCommand::Help(_) | CliCommand::Version => cmd,
        _ => invalid("--interface (use with the TUI, watch, serve, seed, search, or get)"),
    }
}

fn parse_command(argv: &[String]) -> CliCommand {
    let args: Vec<String> = argv.iter().filter(|a| !a.trim().is_empty()).cloned().collect();
    let Some(a) = args.first().map(String::as_str) else {
        return CliCommand::Run(RunCmd::default());
    };
    if a == "--version" || a == "-v" {
        return CliCommand::Version;
    }
    // Browsers start the host with their own arguments (Chrome: the caller
    // origin; Firefox: manifest path + extension id); accept and ignore them.
    if crate::http::native::is_host_args(&args) {
        return CliCommand::NativeHost;
    }
    if a == "help" {
        return match args.get(1) {
            None => CliCommand::Help(None),
            Some(t) => match is_help_topic(t) {
                Some(t) => CliCommand::Help(Some(t)),
                None => invalid(crate::i18n::trf("help (no topic '{t}')", &[&t])),
            },
        };
    }
    // Asking a command for help opens its page instead of running it.
    if args.iter().any(|x| x == "--help" || x == "-h") {
        return CliCommand::Help(is_help_topic(a));
    }
    let tail = &args[1..];
    match a {
        "attach" => return CliCommand::Attach,
        "mcp" => return CliCommand::Mcp,
        "update" => return CliCommand::Update { force: tail.iter().any(|x| x == "--force") },
        "search" => return parse_search(tail),
        "get" => return parse_get(tail),
        "browser" => return parse_browser(tail),
        "watch" => {
            let (bools, r0) = split_booleans(tail);
            let f = read_flags(&r0);
            let Some(dir) = f.rest.first().cloned() else { return invalid(crate::i18n::tr("watch (missing directory)")) };
            return CliCommand::Watch(WatchCmd {
                dir,
                download_dir: f.owned("to").or_else(|| f.owned("dir")),
                seed_time_ms: seed_time_from(f.get("seed-time")),
                delete_files: bools.contains(&"delete-files"),
                daemon: bools.contains(&"daemon"),
                ..Default::default()
            });
        }
        "serve" => {
            let (bools, r0) = split_booleans(tail);
            let f = read_flags(&r0);
            return CliCommand::Serve(ServeCmd {
                port: parse_port(f.get("port")),
                host: f.owned("host"),
                token: f.owned("token"),
                download_dir: f.owned("to").or_else(|| f.owned("dir")),
                seed_time_ms: seed_time_from(f.get("seed-time")),
                delete_files: bools.contains(&"delete-files"),
                daemon: bools.contains(&"daemon"),
                ..Default::default()
            });
        }
        "seed" => {
            let (bools, r0) = split_booleans(tail);
            let f = read_flags(&r0);
            let Some(path) = f.rest.first().cloned() else { return invalid(crate::i18n::tr("seed (missing path)")) };
            return CliCommand::Seed(SeedCmd {
                path,
                seed_time_ms: seed_time_from(f.get("seed-time")),
                delete_files: bools.contains(&"delete-files"),
                daemon: bools.contains(&"daemon"),
                network: None,
            });
        }
        "files" => {
            let (bools, r0) = split_booleans(tail);
            let f = read_flags(&r0);
            return CliCommand::Files(FilesCmd {
                port: parse_port(f.get("port")),
                host: f.owned("host"),
                token: f.owned("token"),
                dir: f.owned("dir"),
                daemon: bools.contains(&"daemon"),
            });
        }
        _ => {}
    }
    if a.len() >= 8 && a[..8].eq_ignore_ascii_case("magnet:?") {
        return CliCommand::Run(RunCmd { initial_magnet: Some(a.to_string()), ..Default::default() });
    }
    if is_info_hash(a) {
        return CliCommand::Run(RunCmd { initial_magnet: Some(a.to_string()), ..Default::default() });
    }
    if a.to_ascii_lowercase().ends_with(".torrent") {
        return CliCommand::Run(RunCmd { initial_torrent: Some(a.to_string()), ..Default::default() });
    }
    invalid(a)
}

fn parse_get(tail: &[String]) -> CliCommand {
    let f = read_flags(tail);
    if let Some((k, _)) = f.pairs.iter().find(|(k, _)| !matches!(k.as_str(), "dir" | "to" | "connections" | "out" | "sha256" | "limit" | "bond")) {
        return invalid(crate::i18n::trf("get (unknown --{k})", &[&k]));
    }
    if let Some(d) = f.rest.iter().find(|a| a.starts_with("--")) {
        return invalid(crate::i18n::trf("get (invalid {d})", &[&d]));
    }
    let url = match f.rest.as_slice() {
        [u] => u.trim().to_string(),
        [] => return invalid(crate::i18n::tr("get (missing url)")),
        _ => return invalid(crate::i18n::tr("get (one url at a time)")),
    };
    let connections = match f.get("connections") {
        None => None,
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(n) if (1..=32).contains(&n) => Some(n),
            _ => return invalid(crate::i18n::trf("get (invalid connections '{raw}', 1-32)", &[&raw])),
        },
    };
    let limit = match f.get("limit") {
        None => None,
        Some(raw) => match crate::http::limiter::parse_rate(raw) {
            Some(n) => Some(n),
            None => return invalid(crate::i18n::trf("get (invalid limit '{raw}')", &[&raw])),
        },
    };
    let sha256 = match f.get("sha256") {
        None => None,
        Some(h) if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) => Some(h.to_ascii_lowercase()),
        Some(h) => return invalid(crate::i18n::trf("get (invalid sha256 '{h}')", &[&h])),
    };
    CliCommand::Get(GetCmd {
        url,
        dir: f.owned("dir").or_else(|| f.owned("to")),
        connections,
        out: f.owned("out"),
        sha256,
        limit,
        network: None,
        bond: f.get("bond").map(crate::http::scope::parse_bond).filter(|b| !b.is_empty()),
    })
}

fn parse_browser(tail: &[String]) -> CliCommand {
    let action = match tail.first().map(String::as_str) {
        Some("install") => BrowserAction::Install,
        Some("uninstall") => BrowserAction::Uninstall,
        Some("status") | None => BrowserAction::Status,
        Some(o) => return invalid(crate::i18n::trf("browser (unknown action '{o}')", &[&o])),
    };
    let mut browsers = vec![];
    for a in tail.iter().skip(1) {
        match a.strip_prefix("--").filter(|b| crate::http::browser::Browser::from_flag(b).is_some()) {
            Some(b) if action != BrowserAction::Status => browsers.push(b.to_string()),
            _ => return invalid(crate::i18n::trf("browser (invalid {a})", &[&a])),
        }
    }
    CliCommand::Browser(BrowserCmd { action, browsers })
}

fn parse_search(tail: &[String]) -> CliCommand {
    let f = read_flags(tail);
    if let Some((k, _)) = f.pairs.iter().find(|(k, _)| k != "category" && k != "timeout") {
        return invalid(crate::i18n::trf("search (unknown --{k})", &[&k]));
    }
    if let Some(d) = f.rest.iter().find(|a| a.starts_with("--")) {
        return invalid(crate::i18n::trf("search (invalid {d})", &[&d]));
    }
    let query = f.rest.join(" ").trim().to_string();
    if query.is_empty() {
        return invalid(crate::i18n::tr("search (missing query)"));
    }
    // 0 is refused rather than read as "no limit".
    let timeout_ms = match f.get("timeout") {
        None => None,
        Some(raw) => match parse_duration(raw) {
            Some(n) if n > 0 => Some(n),
            _ => return invalid(crate::i18n::trf("search (invalid timeout '{raw}')", &[&raw])),
        },
    };
    let category = match f.get("category") {
        None => None,
        Some(c @ ("games" | "movies" | "tv" | "anime")) => SourceGroup::from_category(c),
        Some(c) => return invalid(crate::i18n::trf("search (invalid category '{c}')", &[&c])),
    };
    CliCommand::Search(SearchCmd { query, category, timeout_ms, network: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> CliCommand {
        parse_cli_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }
    fn inv(s: &str) -> CliCommand {
        CliCommand::Invalid(s.into())
    }
    #[test]
    fn transfer_flags() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        let (cmd, tf) = parse_cli_args_with_transfer(&a(&["serve", "--down-limit", "5MB", "--up-limit", "off", "--seed-ratio", "2", "--no-upnp"]));
        assert!(matches!(cmd, CliCommand::Serve(_)), "{cmd:?}");
        assert_eq!(tf, TransferFlags { down: Some(Some(5 << 20)), up: Some(None), seed_ratio: Some(Some(2.0)), no_upnp: true });
        let mut t = crate::config::transfer::Transfer::default();
        t.bandwidth.normal.up = Some(1);
        tf.apply(&mut t);
        assert_eq!((t.bandwidth.normal.down, t.bandwidth.normal.up, t.seed_ratio, t.upnp), (Some(5 << 20), None, Some(2.0), false));
        assert_eq!(parse_cli_args_with_transfer(&a(&["--down-limit", "fast"])).0, inv("--down-limit (invalid rate 'fast')"));
        assert_eq!(parse_cli_args_with_transfer(&a(&["--seed-ratio"])).0, inv("--seed-ratio (missing value)"));
        assert_eq!(parse_cli_args_with_transfer(&a(&["--seed-ratio", "-2"])).0, inv("--seed-ratio (invalid ratio '-2')"));
        assert!(matches!(parse_cli_args_with_transfer(&a(&["get", "https://e.com/a", "--down-limit", "1MB"])).0, CliCommand::Invalid(_)));
        // No flags: same as before.
        assert_eq!(parse_cli_args_with_transfer(&a(&["watch", "./w"])).1, TransferFlags::default());
        assert!(matches!(parse_cli_args(&a(&["--down-limit", "1MB"])), CliCommand::Run(_)));
    }

    fn net() -> NetworkOptions {
        NetworkOptions { interface: Some("wg0".into()), peer_port: Some(51413), dht_port: Some(6881) }
    }
    fn with_pl(c: CliCommand) -> CliCommand {
        match c {
            CliCommand::Run(mut c) => { c.playlist = Some(false); CliCommand::Run(c) }
            CliCommand::Watch(mut c) => { c.playlist = Some(false); CliCommand::Watch(c) }
            CliCommand::Serve(mut c) => { c.playlist = Some(false); CliCommand::Serve(c) }
            other => panic!("{other:?}"),
        }
    }
    fn with_net(c: CliCommand, n: NetworkOptions) -> CliCommand {
        match c {
            CliCommand::Run(mut c) => { c.network = Some(n); CliCommand::Run(c) }
            CliCommand::Watch(mut c) => { c.network = Some(n); CliCommand::Watch(c) }
            CliCommand::Serve(mut c) => { c.network = Some(n); CliCommand::Serve(c) }
            CliCommand::Seed(mut c) => { c.network = Some(n); CliCommand::Seed(c) }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn no_playlist_before_or_after() {
        let cases: Vec<Vec<&str>> = vec![
            vec![],
            vec!["magnet:?xt=urn:btih:abc"],
            vec!["./course.torrent"],
            vec!["watch", "/srv/incoming", "--to", "/srv/downloads", "--daemon"],
            vec!["serve", "--port", "9161", "--daemon"],
        ];
        for args in cases {
            let expected = with_pl(p(&args));
            let mut before = vec!["--no-playlist"];
            before.extend(&args);
            let mut after = args.clone();
            after.push("--no-playlist");
            assert_eq!(p(&before), expected, "{args:?}");
            assert_eq!(p(&after), expected, "{args:?}");
        }
    }

    #[test]
    fn no_playlist_rejected_elsewhere() {
        for a in [&["files", "--no-playlist"][..], &["attach", "--no-playlist"], &["seed", "./course", "--no-playlist"]] {
            assert!(matches!(p(a), CliCommand::Invalid(_)), "{a:?}");
        }
    }

    #[test]
    fn basics() {
        assert_eq!(p(&[]), CliCommand::Run(RunCmd::default()));
        assert_eq!(p(&["--version"]), CliCommand::Version);
        assert_eq!(p(&["-v"]), CliCommand::Version);
        assert_eq!(p(&["--help"]), CliCommand::Help(None));
        assert_eq!(p(&["-h"]), CliCommand::Help(None));
        assert_eq!(
            p(&["magnet:?xt=urn:btih:abc"]),
            CliCommand::Run(RunCmd { initial_magnet: Some("magnet:?xt=urn:btih:abc".into()), ..Default::default() })
        );
        assert_eq!(
            p(&["./Foo.torrent"]),
            CliCommand::Run(RunCmd { initial_torrent: Some("./Foo.torrent".into()), ..Default::default() })
        );
        let hash = "abcdef0123456789abcdef0123456789abcdef01";
        assert_eq!(p(&[hash]), CliCommand::Run(RunCmd { initial_magnet: Some(hash.into()), ..Default::default() }));
        assert_eq!(p(&["--nope"]), inv("--nope"));
        assert_eq!(p(&["hello"]), inv("hello"));
        assert_eq!(p(&["attach"]), CliCommand::Attach);
        assert_eq!(p(&["mcp"]), CliCommand::Mcp);
        assert_eq!(p(&["mcp", "--help"]), CliCommand::Help(Some("mcp")));
        assert_eq!(p(&["help", "mcp"]), CliCommand::Help(Some("mcp")));
        assert_eq!(p(&["update"]), CliCommand::Update { force: false });
        assert_eq!(p(&["update", "--force"]), CliCommand::Update { force: true });
    }

    #[test]
    fn search() {
        let s = |q: &str, c: Option<SourceGroup>, t: Option<u64>| {
            CliCommand::Search(SearchCmd { query: q.into(), category: c, timeout_ms: t, network: None })
        };
        assert_eq!(p(&["search", "ubuntu"]), s("ubuntu", None, None));
        assert_eq!(p(&["search", "example", "movie", "--category", "movies"]), s("example movie", Some(SourceGroup::Movies), None));
        assert_eq!(p(&["search", "--category", "games", "ubuntu"]), s("ubuntu", Some(SourceGroup::Games), None));
        assert_eq!(p(&["search", "ubuntu", "--timeout", "30s"]), s("ubuntu", None, Some(30_000)));
        assert_eq!(p(&["search", "ubuntu", "--timeout", "90"]), s("ubuntu", None, Some(90_000)));
        assert_eq!(
            p(&["search", "--timeout", "2m", "example", "movie", "--category", "movies"]),
            s("example movie", Some(SourceGroup::Movies), Some(120_000))
        );
        assert_eq!(p(&["search", "ubuntu", "--timeout", "soon"]), inv("search (invalid timeout 'soon')"));
        assert_eq!(p(&["search", "ubuntu", "--timeout", "0"]), inv("search (invalid timeout '0')"));
        assert_eq!(p(&["search", "ubuntu", "--timeout"]), inv("search (invalid --timeout)"));
        assert_eq!(p(&["search"]), inv("search (missing query)"));
        assert_eq!(p(&["search", "ubuntu", "--category", "books"]), inv("search (invalid category 'books')"));
        assert_eq!(p(&["search", "ubuntu", "--limit", "10"]), inv("search (unknown --limit)"));
        assert_eq!(p(&["search", "ubuntu", "--category"]), inv("search (invalid --category)"));
    }

    #[test]
    fn watch() {
        let w = |dl: Option<&str>, st: Option<u64>, del: bool, d: bool, dir: &str| {
            CliCommand::Watch(WatchCmd {
                dir: dir.into(),
                download_dir: dl.map(String::from),
                seed_time_ms: st,
                delete_files: del,
                daemon: d,
                ..Default::default()
            })
        };
        assert_eq!(p(&["watch", "/srv/blackhole"]), w(None, None, false, false, "/srv/blackhole"));
        assert_eq!(p(&["watch", "/srv/blackhole", "--to", "/mnt/media"]), w(Some("/mnt/media"), None, false, false, "/srv/blackhole"));
        assert_eq!(p(&["watch", "--dir", "/mnt/media", "/srv/blackhole"]), w(Some("/mnt/media"), None, false, false, "/srv/blackhole"));
        assert_eq!(
            p(&["watch", "/srv/bh", "--seed-time", "1h", "--delete-files", "--daemon"]),
            w(None, Some(3_600_000), true, true, "/srv/bh")
        );
        assert_eq!(p(&["watch", "/srv/bh", "--seed-time", "soon"]), w(None, None, false, false, "/srv/bh"));
        assert_eq!(p(&["watch"]), inv("watch (missing directory)"));
    }

    #[test]
    fn serve_and_files() {
        assert_eq!(p(&["serve"]), CliCommand::Serve(ServeCmd::default()));
        assert_eq!(
            p(&["serve", "--port", "9999", "--host", "0.0.0.0", "--token", "s3cret", "--to", "/mnt/media", "--seed-time", "30m"]),
            CliCommand::Serve(ServeCmd {
                port: Some(9999),
                host: Some("0.0.0.0".into()),
                token: Some("s3cret".into()),
                download_dir: Some("/mnt/media".into()),
                seed_time_ms: Some(1_800_000),
                ..Default::default()
            })
        );
        match p(&["serve", "--port", "abc"]) {
            CliCommand::Serve(s) => assert_eq!(s.port, None),
            o => panic!("{o:?}"),
        }
        assert_eq!(p(&["files"]), CliCommand::Files(FilesCmd::default()));
        assert_eq!(
            p(&["files", "--port", "9160", "--host", "0.0.0.0", "--token", "s3cret", "--dir", "/mnt/media", "--daemon"]),
            CliCommand::Files(FilesCmd {
                port: Some(9160),
                host: Some("0.0.0.0".into()),
                token: Some("s3cret".into()),
                dir: Some("/mnt/media".into()),
                daemon: true,
            })
        );
    }

    #[test]
    fn seed() {
        assert_eq!(p(&["seed", "./album"]), CliCommand::Seed(SeedCmd { path: "./album".into(), ..Default::default() }));
        assert_eq!(
            p(&["seed", "--seed-time", "2h", "--daemon", "./album"]),
            CliCommand::Seed(SeedCmd { path: "./album".into(), seed_time_ms: Some(7_200_000), daemon: true, ..Default::default() })
        );
        assert_eq!(p(&["seed"]), inv("seed (missing path)"));
    }

    #[test]
    fn network_flags_anywhere() {
        let cases: Vec<Vec<&str>> = vec![
            vec![],
            vec!["magnet:?xt=urn:btih:abc"],
            vec!["watch", "/srv/incoming", "--to", "/srv/downloads", "--daemon"],
            vec!["serve", "--port", "9161", "--daemon"],
            vec!["seed", "./album", "--seed-time", "1h"],
        ];
        let flags = ["--interface", "wg0", "--peer-port", "51413", "--dht-port", "6881"];
        for args in cases {
            let expected = with_net(p(&args), net());
            let before: Vec<&str> = flags.iter().copied().chain(args.iter().copied()).collect();
            let after: Vec<&str> = args.iter().copied().chain(flags.iter().copied()).collect();
            assert_eq!(p(&before), expected);
            assert_eq!(p(&after), expected);
        }
    }

    #[test]
    fn network_flag_values() {
        assert_eq!(
            p(&["--interface", "10.2.0.2"]),
            CliCommand::Run(RunCmd { network: Some(NetworkOptions { interface: Some("10.2.0.2".into()), ..Default::default() }), ..Default::default() })
        );
        match p(&["serve", "--interface", "Proton VPN"]) {
            CliCommand::Serve(s) => assert_eq!(s.network.unwrap().interface.as_deref(), Some("Proton VPN")),
            o => panic!("{o:?}"),
        }
        assert_eq!(
            p(&["search", "ubuntu", "--interface", "wg0"]),
            CliCommand::Search(SearchCmd {
                query: "ubuntu".into(),
                network: Some(NetworkOptions { interface: Some("wg0".into()), ..Default::default() }),
                ..Default::default()
            })
        );
        assert!(matches!(p(&["search", "ubuntu", "--peer-port", "51413"]), CliCommand::Invalid(_)));
        assert!(matches!(p(&["files", "--interface", "wg0"]), CliCommand::Invalid(_)));
        assert!(matches!(p(&["attach", "--interface", "wg0"]), CliCommand::Invalid(_)));
        assert!(matches!(p(&["update", "--peer-port", "51413"]), CliCommand::Invalid(_)));
        assert_eq!(p(&["serve", "--interface"]), inv("--interface (missing value)"));
        assert_eq!(p(&["--interface", "--daemon", "serve"]), inv("--interface (missing value)"));
        assert_eq!(p(&["--interface", "fd00::2"]), inv("--interface (IPv4 only: 'fd00::2')"));
        assert_eq!(p(&["serve", "--peer-port", "abc"]), inv("--peer-port (invalid port 'abc')"));
        assert_eq!(p(&["serve", "--dht-port", "70000"]), inv("--dht-port (invalid port '70000')"));
        assert_eq!(p(&["serve", "--peer-port", "0"]), inv("--peer-port (invalid port '0')"));
        assert_eq!(p(&["serve", "--peer-port", "51413", "--dht-port", "51413"]), inv("--dht-port (must differ from --peer-port)"));
        assert_eq!(p(&["serve"]), CliCommand::Serve(ServeCmd::default()));
    }

    #[test]
    fn get_browser_native() {
        let g = |url: &str| GetCmd { url: url.into(), ..Default::default() };
        assert_eq!(p(&["get", "https://e.com/a.iso"]), CliCommand::Get(g("https://e.com/a.iso")));
        assert_eq!(
            p(&["get", "--dir", "/tmp/d", "https://e.com/a.iso", "--connections", "4", "--out", "x.iso"]),
            CliCommand::Get(GetCmd {
                dir: Some("/tmp/d".into()),
                connections: Some(4),
                out: Some("x.iso".into()),
                ..g("https://e.com/a.iso")
            })
        );
        assert_eq!(p(&["get", "https://e.com/a", "--limit", "2MB"]), CliCommand::Get(GetCmd { limit: Some(2 * 1024 * 1024), ..g("https://e.com/a") }));
        assert_eq!(p(&["get"]), inv("get (missing url)"));
        assert_eq!(p(&["get", "u", "--connections", "33"]), inv("get (invalid connections '33', 1-32)"));
        assert_eq!(p(&["get", "u", "--nope", "1"]), inv("get (unknown --nope)"));
        assert_eq!(p(&["get", "https://e.com/a", "--bond", "en0, en7"]), CliCommand::Get(GetCmd { bond: Some(vec!["en0".into(), "en7".into()]), ..g("https://e.com/a") }));
        assert_eq!(p(&["get", "https://e.com/a", "--bond", "auto"]), CliCommand::Get(GetCmd { bond: Some(vec!["auto".into()]), ..g("https://e.com/a") }));
        match p(&["get", "https://e.com/a", "--interface", "wg0"]) {
            CliCommand::Get(c) => assert_eq!(c.network.unwrap().interface.as_deref(), Some("wg0")),
            o => panic!("{o:?}"),
        }
        assert_eq!(p(&["browser"]), CliCommand::Browser(BrowserCmd { action: BrowserAction::Status, browsers: vec![] }));
        assert_eq!(
            p(&["browser", "install", "--chrome", "--firefox"]),
            CliCommand::Browser(BrowserCmd { action: BrowserAction::Install, browsers: vec!["chrome".into(), "firefox".into()] })
        );
        assert_eq!(p(&["browser", "install", "--opera"]), inv("browser (invalid --opera)"));
        assert_eq!(p(&["native-host"]), CliCommand::NativeHost);
        assert_eq!(p(&["native-host", "chrome-extension://abc/"]), CliCommand::NativeHost);
        assert_eq!(p(&["chrome-extension://abc/"]), CliCommand::NativeHost);
        assert_eq!(p(&["native-host", "/path/manifest.json", "torust@mhdibrahimcn.dev"]), CliCommand::NativeHost);
        // Windows manifests point at the exe itself: the browser's own arguments.
        assert_eq!(p(&["chrome-extension://abc/", "--parent-window=0"]), CliCommand::NativeHost);
        assert_eq!(p(&[r"C:\Users\a\dev.mhdibrahimcn.torust.json", "torust@mhdibrahimcn.dev"]), CliCommand::NativeHost);
        assert_eq!(p(&["get", "--help"]), CliCommand::Help(Some("get")));
        assert_eq!(p(&["browser", "-h"]), CliCommand::Help(Some("browser")));
    }

    #[test]
    fn help_requests() {
        use super::super::help::{help_text, HELP_TEXT, HELP_TOPICS};
        assert_eq!(p(&["help"]), CliCommand::Help(None));
        assert_eq!(help_text(None), HELP_TEXT);
        for t in HELP_TOPICS {
            assert_eq!(p(&["help", t]), CliCommand::Help(Some(t)));
        }
        assert_eq!(p(&["serve", "--help"]), CliCommand::Help(Some("serve")));
        assert_eq!(p(&["serve", "--port", "9161", "--help"]), CliCommand::Help(Some("serve")));
        assert_eq!(p(&["watch", "-h"]), CliCommand::Help(Some("watch")));
        assert_eq!(p(&["seed", "-h"]), CliCommand::Help(Some("seed")));
        assert_eq!(p(&["attach", "--help"]), CliCommand::Help(None));
        assert_eq!(p(&["update", "-h"]), CliCommand::Help(None));
        assert_eq!(p(&["help", "nope"]), inv("help (no topic 'nope')"));
        assert!(matches!(p(&["help", "constructor"]), CliCommand::Invalid(_)));
    }

    #[test]
    fn help_pages_shape() {
        use super::super::help::{help_text, HELP_TEXT, HELP_TOPICS};
        assert!(HELP_TEXT.trim_end().lines().count() <= 48);
        let cfg = crate::config::config_file().display().to_string();
        let pages: Vec<String> =
            std::iter::once(HELP_TEXT.to_string()).chain(HELP_TOPICS.iter().map(|t| help_text(Some(t)))).collect();
        for page in &pages {
            for line in page.lines() {
                assert!(line.chars().count() <= 80 || line.contains(&cfg), "too wide: {line}");
            }
        }
        for flag in [
            "--category", "--timeout", "--to", "--seed-time", "--delete-files", "--daemon", "--port", "--host",
            "--token", "--dir", "--no-playlist", "--interface", "--peer-port", "--dht-port", "--force", "--version",
        ] {
            let re = regex::Regex::new(&format!(r"\s{flag}\s")).unwrap();
            assert!(re.is_match(HELP_TEXT), "{flag}");
        }
        let more = &HELP_TEXT[HELP_TEXT.find("\nmore\n").unwrap()..];
        for t in HELP_TOPICS {
            assert!(more.contains(t), "{t}");
        }
        assert!(help_text(Some("config")).contains(&cfg));
    }
}
