//! Finding the running torust for `torust mcp`, in order:
//!   1. the desktop app: `agent-api.json` in the data folder (port + token);
//!   2. a `torust serve` daemon: TORUST_API_PORT (default 9161) and
//!      TORUST_API_TOKEN;
//!   3. start the desktop app if it is installed, and wait for (1) briefly.
//! Otherwise every call answers "Open torust first".
use super::Host;
use crate::config::agents::{self, AgentPermissions};
use crate::daemon::agent::{read_discovery, CLIENT_HEADER};
use crate::sources::{Source, SourceReport};
use crate::types::{SourceGroup, TorrentResult};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a just-started app gets to come up.
pub const LAUNCH_WAIT: Duration = Duration::from_secs(20);

pub const OPEN_FIRST: &str =
    "Open torust first: the torust app is not running and could not be started (no `torust serve` daemon either). Once it is open, try again.";

#[derive(Debug, Clone, PartialEq)]
enum Via {
    App,
    Daemon,
}

#[derive(Debug, Clone)]
struct Conn {
    base: String,
    token: Option<String>,
    via: Via,
}

pub struct Live {
    client: reqwest::Client,
    /// This process's id for the app's "agents connected" count.
    client_id: String,
    conn: tokio::sync::Mutex<Option<Conn>>,
}

impl Default for Live {
    fn default() -> Self {
        Self::new()
    }
}

impl Live {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            // loopback only: never through a proxy from the environment
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_default();
        let client_id = crate::daemon::agent::new_token()[..16].to_string();
        Self { client, client_id, conn: tokio::sync::Mutex::new(None) }
    }

    async fn healthy(&self, base: &str) -> bool {
        let r = self.client.get(format!("{base}/health")).timeout(Duration::from_millis(1500)).send().await;
        match r {
            Ok(res) if res.status().is_success() => res.json::<Value>().await.is_ok_and(|v| v["ok"] == Value::Bool(true)),
            _ => false,
        }
    }

    async fn find_app(&self) -> Option<Conn> {
        let d = read_discovery()?;
        let base = format!("http://127.0.0.1:{}", d.port);
        self.healthy(&base).await.then_some(Conn { base, token: Some(d.token), via: Via::App })
    }

    async fn find_daemon(&self) -> Option<Conn> {
        let port = std::env::var("TORUST_API_PORT").ok().and_then(|p| p.trim().parse::<u16>().ok()).unwrap_or(crate::daemon::serve::DEFAULT_API_PORT);
        let base = format!("http://127.0.0.1:{port}");
        let token = std::env::var("TORUST_API_TOKEN").ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        self.healthy(&base).await.then_some(Conn { base, token, via: Via::Daemon })
    }

    async fn connect(&self) -> Result<Conn, String> {
        if let Some(c) = self.find_app().await {
            return Ok(c);
        }
        if let Some(c) = self.find_daemon().await {
            return Ok(c);
        }
        let perms = tokio::task::spawn_blocking(agents::load).await.unwrap_or_default();
        if !perms.enabled {
            return Err(perms.refusal(crate::config::agents::Permission::See).unwrap_or_default());
        }
        if tokio::task::spawn_blocking(launch_app).await.unwrap_or(false) {
            eprintln!("torust mcp: started the torust app");
            let t0 = Instant::now();
            while t0.elapsed() < LAUNCH_WAIT {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Some(c) = self.find_app().await {
                    return Ok(c);
                }
            }
            return Err("torust was started but did not answer in time. If it is open, check that \"Allow AI agents\" is on in torust → Integration → AI agents, then try again.".into());
        }
        Err(OPEN_FIRST.into())
    }

    async fn send(&self, c: &Conn, method: &str, path: &str, body: &Option<Value>) -> Result<(u16, Value), reqwest::Error> {
        let url = format!("{}{path}", c.base);
        let mut req = match method {
            "POST" => self.client.post(url),
            _ => self.client.get(url),
        };
        req = req.header(CLIENT_HEADER, &self.client_id);
        if let Some(t) = &c.token {
            req = req.bearer_auth(t);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        let res = req.send().await?;
        let status = res.status().as_u16();
        let v = res.json::<Value>().await.unwrap_or(Value::Null);
        Ok((status, v))
    }
}

impl Host for Live {
    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value), String> {
        let mut guard = self.conn.lock().await;
        for attempt in 0..2 {
            let c = match guard.clone() {
                Some(c) => c,
                None => {
                    let c = self.connect().await?;
                    *guard = Some(c.clone());
                    c
                }
            };
            match self.send(&c, method, path, &body).await {
                // a new app run has another token: look again once
                Ok((401, _)) if attempt == 0 && c.via == Via::App => *guard = None,
                Ok(r) => return Ok(r),
                // gone (quit, restarted on another port): look again once
                Err(e) if attempt == 0 && (e.is_connect() || e.is_request()) => *guard = None,
                Err(e) if e.is_timeout() => return Err("torust did not answer in time.".into()),
                Err(_) => {
                    *guard = None;
                    return Err(OPEN_FIRST.into());
                }
            }
        }
        Err(OPEN_FIRST.into())
    }

    async fn search(&self, query: &str, source: Option<&str>) -> Result<(Vec<TorrentResult>, Vec<SourceReport>), String> {
        let sources = pick_sources(crate::sources::registry(), source)?;
        Ok(crate::sources::search_merged(sources, query.to_string(), super::SEARCH_TIMEOUT).await)
    }

    fn permissions(&self) -> AgentPermissions {
        agents::load()
    }
}

/// The sources a search_torrents call asks for: all of them, a category's,
/// or one by id. An error the agent can relay when none are set up or the
/// id is unknown.
pub fn pick_sources(all: Vec<Arc<dyn Source>>, source: Option<&str>) -> Result<Vec<Arc<dyn Source>>, String> {
    if all.is_empty() {
        return Err(crate::sources::NO_SOURCES.into());
    }
    Ok(match source {
        None => all,
        Some(s) => match SourceGroup::from_category(s) {
            Some(g) => all.into_iter().filter(|x| x.groups().contains(&g)).collect(),
            None => {
                let one: Vec<_> = all.iter().filter(|x| x.id().eq_ignore_ascii_case(s)).cloned().collect();
                if one.is_empty() {
                    let ids: Vec<String> = all.iter().map(|x| x.id()).collect();
                    return Err(format!("unknown source \"{s}\": use movies, tv, anime, games, or one of {}", ids.join(", ")));
                }
                one
            }
        },
    })
}

/// Start the desktop app in the background: this very app when we are
/// `torust-gui mcp`, else wherever the browser's native host finds it.
pub fn launch_app() -> bool {
    if let Ok(exe) = std::env::current_exe() {
        let stem = exe.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if stem == "torust-gui" {
            #[cfg(target_os = "macos")]
            if let Some(app) = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")) {
                return std::process::Command::new("/usr/bin/open")
                    .arg("-g")
                    .arg(app)
                    .args(["--args", "--minimized"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
            }
            // from an AppImage, its own mount goes when we exit: start the .AppImage
            let target = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from).filter(|p| p.is_file()).unwrap_or(exe);
            return spawn_detached(&target, &["--minimized"]);
        }
    }
    crate::http::native::launch_app()
}

/// A process that outlives this one (its own process group; on Windows
/// out of our console and, where allowed, our job).
fn spawn_detached(exe: &std::path::Path, args: &[&str]) -> bool {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        if cmd.spawn().is_ok() {
            return true;
        }
        // the job doesn't allow breaking away
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn().is_ok()
}
