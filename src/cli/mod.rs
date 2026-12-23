//! Argument parsing, help text and dispatch (ports cli/args.ts, cli/help.ts
//! and index.tsx). The `search` JSON lives in sources::run_search_cli.
pub mod args;
pub mod get;
pub mod help;
pub mod help_pt;
pub use crate::util::netif;

pub use args::{is_info_hash, parse_cli_args, valid_port, CliCommand};

use crate::daemon::{self, runtime::RuntimeOptions};
use crate::types::NetworkOptions;
use std::path::PathBuf;
use std::time::Duration;

/// TORUST_INTERFACE / TORUST_PEER_PORT / TORUST_DHT_PORT; junk ignored.
fn network_from_env() -> NetworkOptions {
    let port = |k: &str| {
        std::env::var(k).ok().and_then(|v| v.trim().parse::<u16>().ok()).filter(|p| *p > 0)
    };
    let interface = std::env::var("TORUST_INTERFACE").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let peer_port = port("TORUST_PEER_PORT");
    let dht_port = port("TORUST_DHT_PORT").filter(|d| Some(*d) != peer_port);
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

use crate::sources::resolve_torrent_path;

fn headless_echo(cmd: &CliCommand) -> bool {
    !matches!(cmd, CliCommand::Run(_) | CliCommand::Attach)
}

fn fail(err: anyhow::Error) -> ! {
    eprintln!("{err}");
    std::process::exit(1);
}

pub async fn main() -> anyhow::Result<()> {
    let _ = crate::config::load_config();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, transfer_flags) = args::parse_cli_args_with_transfer(&argv);

    match &cmd {
        CliCommand::Help(topic) => {
            println!("{}", help::help_text(*topic));
            std::process::exit(0);
        }
        CliCommand::Version => {
            println!("torust v{}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        CliCommand::NativeHost => {
            // stdout is the browser's channel: nothing else may print there.
            std::process::exit(crate::http::native::run_host());
        }
        CliCommand::Mcp => {
            // stdout carries MCP messages only.
            std::process::exit(crate::mcp::serve_stdio().await);
        }
        CliCommand::Invalid(arg) => {
            eprintln!("{}", crate::i18n::trf("error: unknown argument '{arg}'", &[&arg]));
            eprintln!("{}", help::help_text(None));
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
        CliCommand::Get(c) => c.network.as_ref(),
        _ => None,
    };
    let mut network = effective_network(flags_net);
    // config.json transfer settings (speed limits, seed ratio, peerPort,
    // upnp), then TORUST_DOWNLOAD_LIMIT / TORUST_UPLOAD_LIMIT, then flags.
    let mut transfer = crate::config::transfer::load_with_env();
    transfer_flags.apply(&mut transfer);
    if network.peer_port.is_none() && transfer.peer_port.is_some_and(|p| Some(p) != network.dht_port) {
        network.peer_port = transfer.peer_port;
    }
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
        transfer: transfer.clone(),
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
                token: c.token.or_else(|| std::env::var("TORUST_API_TOKEN").ok()),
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
                token: c.token.or_else(|| std::env::var("TORUST_FILES_TOKEN").ok()),
                dir: c.dir,
            };
            exit(daemon::files::run_files(opts).await)
        }
        CliCommand::Search(c) => {
            // A bound search with its interface down would only report every
            // source unreachable; say why instead.
            if let Some(spec) = &network.interface {
                if netif::resolve_interface(spec).is_none() {
                    fail(anyhow::anyhow!("{}", crate::i18n::trf(
                        "interface {spec} is down (interfaces: {})",
                        &[&spec, &netif::interface_names().join(", ")]
                    )));
                }
            }
            let timeout = Duration::from_millis(c.timeout_ms.unwrap_or(45_000));
            match crate::sources::run_search_cli(c.query, c.category, timeout).await {
                Ok(code) => std::process::exit(code),
                Err(e) => fail(e),
            }
        }
        CliCommand::Get(c) => {
            if let Some(spec) = &network.interface {
                if netif::resolve_interface(spec).is_none() {
                    fail(anyhow::anyhow!("{}", crate::i18n::trf(
                        "interface {spec} is down (interfaces: {})",
                        &[&spec, &netif::interface_names().join(", ")]
                    )));
                }
            }
            exit(get::run_get(c).await)
        }
        CliCommand::Browser(c) => exit(get::run_browser(c)),
        CliCommand::Run(c) => exit(run_tui(c, network, transfer).await),
        CliCommand::Help(_) | CliCommand::Version | CliCommand::Invalid(_) | CliCommand::NativeHost | CliCommand::Mcp => unreachable!(),
    }
}

async fn run_tui(c: args::RunCmd, network: NetworkOptions, transfer: crate::config::transfer::Transfer) -> anyhow::Result<()> {
    // A magnet or .torrent given while torust is already open goes to that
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
            println!("Sent to the running torust.");
            std::process::exit(0);
        }
    }
    let cfg = crate::config::load_config();
    let playlist = c.playlist.unwrap_or_else(daemon::runtime::playlist_default);
    let queue = crate::engine::Queue::start_with(
        crate::engine::QueueOptions {
            max_downloads: daemon::runtime::max_downloads_from_env(),
            playlist,
            network,
            seed_time_ms: None,
            delete_files_on_reap: false,
            restore: true,
            trackers: cfg.trackers.clone(),
            default_trackers: cfg.default_trackers,
        },
        daemon::runtime::start_config(&transfer),
    )
    .await?;
    queue.apply_transfer_settings(&transfer).await;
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
