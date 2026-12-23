//! `torust get <url>`: one headless HTTP(S) download with a progress line,
//! and `torust browser ...`.
use super::args::{BrowserAction, BrowserCmd, GetCmd};
use crate::http::download::{self, DownloadOptions, Progress, SpeedMeter};
use crate::http::{browser, limiter::Limiter, DownloadRequest, HttpConfig};
use crate::util::format::{format_bytes, format_bytes_per_sec, format_eta_short, truncate};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn resolve_dir(d: &str) -> PathBuf {
    let t = d.trim();
    if t == "~" || t.starts_with("~/") {
        return crate::config::normalize_dir(t);
    }
    let p = PathBuf::from(t);
    if p.is_absolute() {
        p
    } else {
        std::env::current_dir().map(|c| c.join(&p)).unwrap_or(p)
    }
}

/// "[#######.......]  48%  1.20 GB / 2.50 GB  12.3 MB/s  eta 1m 46s  8 conn"
pub fn progress_line(name: &str, done: u64, total: Option<u64>, speed: u64, conns: usize, width: usize) -> String {
    let stats = match total {
        Some(t) if t > 0 => {
            let frac = (done as f64 / t as f64).min(1.0);
            let bar_w = 16;
            let fill = (frac * bar_w as f64).round() as usize;
            let eta = download::eta_secs(t.saturating_sub(done), speed).map(|s| format!("  eta {}", format_eta_short(Some(s)))).unwrap_or_default();
            format!(
                "[{}{}] {:>3}%  {} / {}  {}{}  {} conn",
                "#".repeat(fill),
                ".".repeat(bar_w - fill),
                (frac * 100.0).floor() as u64,
                format_bytes(done),
                format_bytes(t),
                format_bytes_per_sec(speed),
                eta,
                conns
            )
        }
        _ => format!("{}  {}  {} conn", format_bytes(done), format_bytes_per_sec(speed), conns),
    };
    let room = width.saturating_sub(stats.chars().count() + 2);
    if room >= 8 {
        format!("{}  {stats}", truncate(name, room))
    } else {
        truncate(&stats, width)
    }
}

pub async fn run_get(c: GetCmd) -> anyhow::Result<()> {
    let cfg = HttpConfig::from_config();
    if let Some(b) = &c.bond {
        crate::http::scope::set_bond(b.clone());
        let paths = crate::http::scope::paths();
        if paths.len() < 2 {
            eprintln!(
                "--bond: fewer than two usable interfaces ({}), using the default route",
                crate::http::scope::bond_candidates().join(", ")
            );
        }
    }
    let mut req = DownloadRequest::new(c.url.clone());
    req.validate()?;
    req.sha256 = c.sha256.clone();
    req.source = Some("cli".into());
    let opts = DownloadOptions {
        dir: c.dir.as_deref().map(resolve_dir).unwrap_or(cfg.download_dir),
        connections: c.connections.unwrap_or(cfg.connections),
        name: c.out.clone(),
        limiter: Arc::new(Limiter::new(c.limit.or(cfg.speed_limit))),
        max_retries: 40,
    };
    let progress = Progress::new();
    let cancel = CancellationToken::new();
    let task = {
        let (req, opts, p, k) = (req.clone(), opts.clone(), progress.clone(), cancel.clone());
        tokio::spawn(async move { download::run(&req, &opts, &p, &k).await })
    };
    let tty = std::io::stderr().is_terminal();
    let mut meter = SpeedMeter::default();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut interrupted = false;
    tokio::pin!(task);
    let result = loop {
        tokio::select! {
            r = &mut task => break r.map_err(|e| anyhow::anyhow!("{}", crate::i18n::trf("download task failed: {e}", &[&e])))?,
            _ = tokio::signal::ctrl_c(), if !interrupted => {
                interrupted = true;
                cancel.cancel();
            }
            _ = tick.tick() => {
                if tty {
                    let speed = meter.sample_progress(&progress);
                    let name = progress.name().unwrap_or_else(|| "connecting".into());
                    let line = progress_line(&name, progress.downloaded(), progress.total(), speed, progress.connections(), 79);
                    eprint!("\r\x1b[2K{line}");
                    let _ = std::io::stderr().flush();
                }
            }
        }
    };
    if tty {
        eprint!("\r\x1b[2K");
    }
    let per_path = progress.paths();
    if per_path.len() > 1 && result.is_ok() {
        let parts: Vec<String> = per_path.iter().map(|(n, b)| format!("{n} {}", format_bytes(*b))).collect();
        eprintln!("bonded: {}", parts.join(", "));
    }
    match result {
        Ok(path) => {
            println!("{}", path.display());
            Ok(())
        }
        Err(download::DlError::Cancelled) => {
            if progress.resumable() {
                eprintln!("stopped at {}; run the same command again to continue", format_bytes(progress.downloaded()));
            } else {
                eprintln!("stopped (this server can't resume; the next run starts over)");
            }
            std::process::exit(130);
        }
        Err(e) => {
            if progress.resumable() && e.retryable() {
                anyhow::bail!("{e}\nprogress is kept: run the same command again to continue");
            }
            anyhow::bail!("{e}")
        }
    }
}

pub fn run_browser(c: BrowserCmd) -> anyhow::Result<()> {
    let list: Vec<browser::Browser> = c.browsers.iter().filter_map(|b| browser::Browser::from_flag(b)).collect();
    let lines = match c.action {
        BrowserAction::Install => {
            if let Some(id) = browser::extension_id_override() {
                eprintln!("warning: TORUST_EXTENSION_ID is set: the browser manifests allow extension {id}, not the published torust extension ({})", browser::EXTENSION_ID);
            }
            let mut l = browser::install(&list)?;
            l.push(crate::i18n::trf("extension id {}", &[&(browser::chrome_extension_id())]));
            l
        }
        BrowserAction::Uninstall => browser::uninstall(&list),
        BrowserAction::Status => browser::status(),
    };
    for l in lines {
        println!("{l}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_line_fits() {
        let l = progress_line("ubuntu-24.04-desktop-amd64.iso", 1 << 30, Some(5 << 30), 12 << 20, 8, 79);
        assert!(l.chars().count() <= 79, "{l}");
        assert!(l.contains("20%") && l.contains("8 conn") && l.contains("eta"));
        let u = progress_line("x", 1000, None, 0, 1, 79);
        assert!(u.contains("1000 B"));
    }
}
