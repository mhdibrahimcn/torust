//! Argument parsing, help text and dispatch (ports cli/args.ts, cli/help.ts
//! and index.tsx). The `search` JSON lives in sources::run_search_cli.
pub mod args;
pub mod help;
mod netif;

pub use args::{is_info_hash, parse_cli_args, valid_port, CliCommand};

use crate::daemon::{self, runtime::RuntimeOptions};
use crate::types::NetworkOptions;
use std::path::PathBuf;
use std::time::Duration;

/// TORLINK_INTERFACE / TORLINK_PEER_PORT / TORLINK_DHT_PORT; junk ignored.
fn network_from_env() -> NetworkOptions {
    let port = |k: &str| {
        std::env::var(k).ok().and_then(|v| v.trim().parse::<u16>().ok()).filter(|p| *p > 0)
    };
    let interface = std::env::var("TORLINK_INTERFACE").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let peer_port = port("TORLINK_PEER_PORT");
    let dht_port = port("TORLINK_DHT_PORT").filter(|d| Some(*d) != peer_port);
    NetworkOptions { interface, peer_port, dht_port }
}

/// Flags win over the environment.
fn effective_network(flags: Option<&NetworkOptions>) -> NetworkOptions {
    let env = network_from_env();
    let Some(f) = flags else { return env };
    let peer_port = f.peer_port.or(env.peer_port);
    let dht_port = f.dht_port.or(env.dht_port).filter(|d| Some(*d) != peer_port);
    NetworkOptions { interface: f.interface.clone().or(env.interface), peer_port, dht_port }
}

// TODO(sources): replace with `crate::sources::resolve_torrent_path` once it
// lands. Unquotes, decodes file:// URIs, unescapes POSIX backslashes, expands ~.
fn resolve_torrent_path(raw: &str) -> Option<PathBuf> {
    let mut s = raw.trim();
    if s.len() >= 2 && (s.starts_with('"') || s.starts_with('\'')) && s.ends_with(&s[..1]) {
        s = s[1..s.len() - 1].trim();
    }
    if s.is_empty() {
        return None;
    }
    let bare = if let Some(rest) = s.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        urlencoding::decode(rest).ok()?.into_owned()
    } else if cfg!(windows) {
        s.to_string()
    } else {
        let mut out = String::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                if let Some(n) = it.next() {
                    out.push(n);
                }
            } else {
                out.push(c);
            }
        }
        out
    };
    if !bare.to_ascii_lowercase().ends_with(".torrent") {
        return None;
    }
    Some(if bare == "~" || bare.starts_with("~/") {
        crate::config::home().join(bare.trim_start_matches('~').trim_start_matches('/'))
    } else {
        PathBuf::from(bare)
    })
}

fn headless_echo(cmd: &CliCommand) -> bool {
    !matches!(cmd, CliCommand::Run(_) | CliCommand::Attach)
}

fn fail(err: anyhow::Error) -> ! {
    eprintln!("{err}");
    std::process::exit(1);
}

pub async fn main() -> anyhow::Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let cmd = parse_cli_args(&argv);

    match &cmd {
        CliCommand::Help(topic) => {
            println!("{}", help::help_text(*topic));
            std::process::exit(0);
        }
        CliCommand::Version => {
            println!("torlink v{}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        CliCommand::Invalid(arg) => {
            eprintln!("error: unknown argument '{arg}'\n");
            eprintln!("{}", help::HELP_TEXT);
            std::process::exit(1);
        }
        _ => {}
    }

    daemon::crashlog::install(headless_echo(&cmd));

    // Arm the HTTP client's bind before anything opens a socket.
    let flags_net = match &cmd {
        CliCommand::Run(c) => c.network.as_ref(),
        CliCommand::Watch(c) => c.network.as_ref(),
        CliCommand::Serve(c) => c.network.as_ref(),
        CliCommand::Seed(c) => c.network.as_ref(),
        CliCommand::Search(c) => c.network.as_ref(),
        _ => None,
    };
    let network = effective_network(flags_net);
    if let Some(spec) = &network.interface {
        if let Some(ip) = netif::resolve_interface(spec) {
            crate::util::http::set_bind_address(Some(ip));
        }
    }

    let rt_opts = |download_dir: Option<String>, playlist: Option<bool>, seed: Option<u64>, delete: bool| RuntimeOptions {
        download_dir,
        playlist,
        network: network.clone(),
        seed_time_ms: seed,
        delete_files: delete,
    };

    let exit = |r: anyhow::Result<()>| -> ! {
        match r {
            Ok(()) => std::process::exit(0),
            Err(e) => fail(e),
        }
    };

    match cmd {
        CliCommand::Attach => daemon::attach::run_attach(),
        CliCommand::Update { force } => exit(daemon::update::run_update(force).await),
        CliCommand::Watch(c) => {
            if c.daemon {
                daemon::daemonize::daemonize("watch");
            }
            let opts = rt_opts(c.download_dir, c.playlist, c.seed_time_ms, c.delete_files);
            exit(daemon::watch::run_watch(&c.dir, opts).await)
        }
        CliCommand::Seed(c) => {
            if c.daemon {
                daemon::daemonize::daemonize("seed");
            }
            let opts = rt_opts(None, Some(false), c.seed_time_ms, c.delete_files);
            exit(daemon::seed::run_seed(&c.path, opts).await)
        }
        CliCommand::Serve(c) => {
            if c.daemon {
                daemon::daemonize::daemonize("serve");
            }
            let opts = daemon::serve::ServeOptions {
                port: c.port,
                host: c.host,
                token: c.token.or_else(|| std::env::var("TORLINK_API_TOKEN").ok()),
                runtime: rt_opts(c.download_dir, c.playlist, c.seed_time_ms, c.delete_files),
            };
            exit(daemon::serve::run_serve(opts).await)
        }
        CliCommand::Files(c) => {
            if c.daemon {
                daemon::daemonize::daemonize("files");
            }
            let opts = daemon::files::FilesOptions {
                port: c.port,
                host: c.host,
                token: c.token.or_else(|| std::env::var("TORLINK_FILES_TOKEN").ok()),
                dir: c.dir,
            };
            exit(daemon::files::run_files(opts).await)
        }
        CliCommand::Search(c) => {
            // A bound search with its interface down would only report every
            // source unreachable; say why instead.
            if let Some(spec) = &network.interface {
                if netif::resolve_interface(spec).is_none() {
                    fail(anyhow::anyhow!(
                        "interface {spec} is down (interfaces: {})",
                        netif::interface_names().join(", ")
                    ));
                }
            }
            let timeout = Duration::from_millis(c.timeout_ms.unwrap_or(45_000));
            match crate::sources::run_search_cli(c.query, c.category, timeout).await {
                Ok(code) => std::process::exit(code),
                Err(e) => fail(e),
            }
        }
        CliCommand::Run(c) => exit(run_tui(c, network).await),
        CliCommand::Help(_) | CliCommand::Version | CliCommand::Invalid(_) => unreachable!(),
    }
}

async fn run_tui(c: args::RunCmd, network: NetworkOptions) -> anyhow::Result<()> {
    // A magnet or .torrent given while torlink is already open goes to that
    // window; the path is made absolute because that window has its own cwd.
    let handoff = if let Some(m) = &c.initial_magnet {
        Some(m.clone())
    } else {
        c.initial_torrent.as_ref().map(|t| {
            let p = resolve_torrent_path(t).unwrap_or_else(|| PathBuf::from(t));
            daemon::files::resolve_path(&p).to_string_lossy().into_owned()
        })
    };
    if let Some(input) = &handoff {
        if crate::ui::handoff_send(input).await {
            println!("Sent to the running torlink.");
            std::process::exit(0);
        }
    }
    let cfg = crate::config::load_config();
    let playlist = c.playlist.unwrap_or_else(daemon::runtime::playlist_default);
    let queue = crate::engine::Queue::start(crate::engine::QueueOptions {
        max_downloads: daemon::runtime::max_downloads_from_env(),
        playlist,
        network,
        seed_time_ms: None,
        delete_files_on_reap: false,
        restore: true,
    })
    .await?;
    queue.set_trackers(cfg.trackers);
    let result = crate::ui::run(queue.clone(), crate::ui::LaunchArgs { initial_input: handoff, playlist }).await;
    daemon::runtime::shutdown_queue(&queue).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torrent_path_shim() {
        assert_eq!(resolve_torrent_path("\"/a b/x.torrent\" "), Some(PathBuf::from("/a b/x.torrent")));
        assert_eq!(resolve_torrent_path("file:///home/u/My%20x.torrent"), Some(PathBuf::from("/home/u/My x.torrent")));
        #[cfg(unix)]
        assert_eq!(resolve_torrent_path(r"/My\ Files/a\(1\).torrent"), Some(PathBuf::from("/My Files/a(1).torrent")));
        assert_eq!(resolve_torrent_path("ubuntu"), None);
    }

    #[test]
    fn flags_beat_env() {
        let f = NetworkOptions { interface: Some("wg0".into()), peer_port: Some(1000), dht_port: Some(1000) };
        let n = effective_network(Some(&f));
        assert_eq!(n.interface.as_deref(), Some("wg0"));
        assert_eq!((n.peer_port, n.dht_port), (Some(1000), None));
    }
}
