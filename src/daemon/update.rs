//! `torust update` for the Rust build: say how to install the latest, then
//! bring running --daemon processes onto the installed binary. A daemon is
//! restarted when the binary on disk is newer than the daemon, or always with
//! --force.
use super::restart::{is_alive, list_run_descriptors, restart_daemon};

/// Set `repository` in Cargo.toml once torust has a home; until then the
/// update hint points at a local checkout.
fn repo() -> Option<&'static str> {
    match env!("CARGO_PKG_REPOSITORY") {
        "" => None,
        r => Some(r),
    }
}

pub async fn run_update(force: bool) -> anyhow::Result<()> {
    println!("torust v{}", env!("CARGO_PKG_VERSION"));
    println!("This is the Rust build. Update it with cargo, then run torust update again:");
    match repo() {
        Some(r) => println!("  cargo install --locked --force --git {r} torust"),
        None => println!("  cargo install --locked --force --path <your torust checkout>"),
    }
    let exe_mtime_ms = std::env::current_exe()
        .and_then(std::fs::metadata)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let running: Vec<_> =
        list_run_descriptors(&crate::config::logs_dir()).into_iter().filter(|d| is_alive(d.pid)).collect();
    if running.is_empty() {
        println!("No running daemon to restart.");
        return Ok(());
    }
    for d in running {
        if !force && d.started_at >= exe_mtime_ms {
            println!("{} daemon (pid {}) already runs this build.", d.name, d.pid);
            continue;
        }
        print!("Restarting {} daemon (pid {})… ", d.name, d.pid);
        let res = restart_daemon(&d).await;
        println!(
            "{}",
            if res.still_running {
                "still shutting down; skipped (stop it, then rerun torust update --force).".to_string()
            } else if let Some(p) = res.new_pid {
                format!("now pid {p}.")
            } else {
                "it had already stopped.".to_string()
            }
        );
    }
    Ok(())
}
