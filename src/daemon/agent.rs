//! The control API for AI agents (`torust mcp`): the `/agent/*` routes of
//! the shared router (`serve::handle_api`), the desktop app's backend for
//! them, and the app's local server.
//!
//! The desktop app serves it on 127.0.0.1 only, on a port the system picks,
//! with a random bearer token. Both go into `agent-api.json` in torust's
//! data folder (owner-only), which `torust mcp` reads; the file goes when
//! the app quits or "Allow AI agents" is turned off. A `torust serve`
//! daemon answers the same routes on its own port and token.
//!
//! Routes (JSON in and out; errors are `{"error": ".."}`, a switch that is
//! off answers 403 with `"code": "permission"`):
//!   GET  /agent/downloads        every torrent (queue, seeds, history) and direct download
//!   GET  /agent/downloads/<id>   one, with per-file progress, trackers and its own limits
//!   POST /agent/add              {link, folder?, kind?: "torrent"|"direct"}
//!   POST /agent/control          {id, action: "pause"|"resume"|"remove", deleteFiles?}
//!   POST /agent/limits           {id?, down?, up?}  (bytes/s or "2MB"; 0, "off", null = unlimited)
//!   GET  /agent/permissions      the switches
use super::runtime::*;
use crate::config::agents::{AgentPermissions, Permission};
use crate::engine::bandwidth::SpeedLimits;
use crate::engine::{AddOutcome, Queue};
use crate::http::{DownloadRequest, HttpItem, HttpManager, HttpStatus};
use crate::types::*;
use crate::util::format::format_bytes_per_sec;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Sent by each `torust mcp` process with its own random id, so the app can
/// count the agents talking to it.
pub const CLIENT_HEADER: &str = "x-torust-client";

// ---- discovery ---------------------------------------------------------------

/// `agent-api.json`: how `torust mcp` reaches the running app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Discovery {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub version: String,
}

pub fn discovery_file() -> PathBuf {
    crate::config::paths().data.join("agent-api.json")
}

pub fn read_discovery() -> Option<Discovery> {
    crate::config::read_json(&discovery_file())
}

/// 32 random bytes as hex, from the OS (urandom, or the random keys std
/// seeds its hash maps with), mixed with time and pid.
pub fn new_token() -> String {
    use sha2::Digest;
    use std::hash::{BuildHasher, Hasher};
    let mut h = sha2::Sha256::new();
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut b = [0u8; 32];
        if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_ok() {
            h.update(b);
        }
    }
    for i in 0..4u64 {
        let mut s = std::collections::hash_map::RandomState::new().build_hasher();
        s.write_u64(i);
        h.update(s.finish().to_le_bytes());
    }
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    h.update(t.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    hex::encode(h.finalize())
}

// ---- routes ------------------------------------------------------------------

fn err(status: u16, msg: impl Into<String>) -> (u16, Value) {
    (status, json!({ "error": msg.into() }))
}

/// 403 for a switch that is off, or None when allowed.
pub fn gate(perms: &AgentPermissions, p: Permission) -> Option<(u16, Value)> {
    perms.refusal(p).map(|msg| (403, json!({ "error": msg, "code": "permission", "permission": p.key() })))
}

fn percent(fraction: f64) -> f64 {
    (fraction.clamp(0.0, 1.0) * 1000.0).round() / 10.0
}

fn torrent_status(s: DownloadStatus) -> &'static str {
    match s {
        DownloadStatus::Downloading => "downloading",
        DownloadStatus::Queued => "queued",
        DownloadStatus::Paused => "paused",
        DownloadStatus::Completed => "finished",
        DownloadStatus::Failed => "failed",
    }
}

fn http_status(s: HttpStatus) -> &'static str {
    match s {
        HttpStatus::Queued => "queued",
        HttpStatus::Running => "downloading",
        HttpStatus::Paused => "paused",
        HttpStatus::Completed => "finished",
        HttpStatus::Failed => "failed",
    }
}

/// The file name an http(s) URL points at (its host when it has none).
fn url_name(raw: &str) -> String {
    let Ok(u) = url::Url::parse(raw) else { return raw.to_string() };
    u.path_segments()
        .and_then(|mut s| s.rfind(|x| !x.is_empty()).map(|x| urlencoding::decode(x).map(|c| c.into_owned()).unwrap_or_else(|_| x.to_string())))
        .unwrap_or_else(|| u.host_str().unwrap_or("download").to_string())
}

fn queue_entry(it: &QueueItem) -> Value {
    json!({
        "id": it.id, "kind": "torrent", "name": it.name, "status": torrent_status(it.status),
        "percent": percent(it.progress), "downSpeed": it.speed, "upSpeed": 0,
        "eta": it.eta, "peers": it.peers, "size": it.total_bytes, "downloaded": it.downloaded_bytes,
        "folder": it.dir, "files": it.files, "error": it.error,
    })
}

fn seed_entry(s: &SeedItem) -> Value {
    let (status, error) = match s.status {
        SeedStatus::Seeding => ("seeding", None),
        SeedStatus::Paused => ("finished", None),
        SeedStatus::Missing => ("failed", Some("the downloaded files are missing")),
    };
    json!({
        "id": s.id, "kind": "torrent", "name": s.name, "status": status, "percent": 100.0,
        "downSpeed": 0, "upSpeed": s.upload_speed, "eta": null, "peers": s.peers, "size": s.size_bytes,
        "downloaded": s.size_bytes, "uploaded": s.uploaded, "folder": s.dir, "error": error,
    })
}

fn history_entry(h: &HistoryItem) -> Value {
    json!({
        "id": h.id, "kind": "torrent", "name": h.name, "status": "finished", "percent": 100.0,
        "downSpeed": 0, "upSpeed": 0, "eta": null, "peers": 0, "size": h.size_bytes,
        "downloaded": h.size_bytes, "folder": h.dir, "files": h.files, "completedAt": h.completed_at,
    })
}

fn http_entry(it: &HttpItem) -> Value {
    let done = it.status == HttpStatus::Completed;
    json!({
        "id": it.id, "kind": "direct", "name": it.name.clone().unwrap_or_else(|| url_name(it.url())),
        "status": http_status(it.status),
        "percent": if done { Some(100.0) } else { it.fraction().map(percent) },
        "downSpeed": it.speed, "upSpeed": 0, "eta": it.eta_secs, "peers": it.connections,
        "size": it.total, "downloaded": it.downloaded, "folder": it.dir, "error": it.error,
    })
}

/// Every download, newest lists first: torrents in the queue, seeds,
/// finished torrents, then direct downloads.
pub fn all_entries<B: Backend>(b: &B) -> Vec<Value> {
    let items = b.items();
    let seeds = b.seeds();
    let mut out: Vec<Value> = items.iter().map(queue_entry).collect();
    out.extend(seeds.iter().filter(|s| !items.iter().any(|i| i.id == s.id)).map(seed_entry));
    out.extend(
        b.history()
            .iter()
            .filter(|h| !items.iter().any(|i| i.id == h.id) && !seeds.iter().any(|s| s.id == h.id))
            .map(history_entry),
    );
    out.extend(b.http_items().iter().map(http_entry));
    out
}

fn limits_json(l: SpeedLimits) -> Value {
    json!({ "down": l.down, "up": l.up })
}

/// "2 MB/s down, unlimited up".
pub fn describe_limits(l: SpeedLimits) -> String {
    let one = |v: Option<u64>| v.map(format_bytes_per_sec).unwrap_or_else(|| "unlimited".into());
    format!("{} down, {} up", one(l.down), one(l.up))
}

fn details<B: Backend>(b: &B, id: &str) -> Option<Value> {
    let torrent = b
        .items()
        .iter()
        .find(|i| i.id == id)
        .map(|i| (queue_entry(i), i.magnet.clone()))
        .or_else(|| b.seeds().iter().find(|s| s.id == id).map(|s| (seed_entry(s), s.magnet.clone())))
        .or_else(|| b.history().iter().find(|h| h.id == id).map(|h| (history_entry(h), h.magnet.clone())));
    if let Some((mut v, magnet)) = torrent {
        let o = v.as_object_mut()?;
        o.insert("trackers".into(), json!(crate::sources::magnet::trackers_of(&magnet).unwrap_or_default()));
        o.insert("magnet".into(), json!(magnet));
        o.insert("limits".into(), limits_json(b.torrent_limits(id)));
        match b.file_progress(id) {
            Some(list) => {
                let files: Vec<Value> = list
                    .files
                    .iter()
                    .map(|f| {
                        let pct = if f.size == 0 { 100.0 } else { percent(f.done as f64 / f.size as f64) };
                        json!({ "path": f.path, "size": f.size, "done": f.done, "percent": pct, "selected": f.selected })
                    })
                    .collect();
                o.insert("filesTotal".into(), json!(list.total));
                o.insert("fileList".into(), json!(files));
            }
            // a magnet still fetching its metadata
            None => {
                o.insert("fileList".into(), Value::Null);
            }
        }
        return Some(v);
    }
    let it = b.http_items().into_iter().find(|h| h.id == id)?;
    let mut v = http_entry(&it);
    let o = v.as_object_mut()?;
    o.insert("url".into(), json!(it.url()));
    o.insert("connections".into(), json!(it.connections));
    o.insert("resumable".into(), json!(it.resumable));
    o.insert("path".into(), json!(it.path));
    o.insert("addedAt".into(), json!(it.added_at));
    o.insert("completedAt".into(), json!(it.completed_at));
    Some(v)
}

fn json_obj(body: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(body.trim()) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

fn str_field<'a>(o: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    o.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// A speed field: absent = keep (None); number = bytes/s; string = "2MB",
/// "500KB/s", "off"; 0 / null = unlimited (Some(None)).
fn rate_field(o: &Map<String, Value>, k: &str) -> Result<Option<Option<u64>>, String> {
    let bad = || format!("{k}: use bytes per second or a rate like 500KB or 2MB (0 or \"off\" = unlimited)");
    match o.get(k) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if f.is_finite() && f >= 0.0 => Ok(Some((f >= 1.0).then_some(f as u64))),
            _ => Err(bad()),
        },
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() || t == "0" || ["off", "none", "unlimited", "no limit"].iter().any(|w| t.eq_ignore_ascii_case(w)) {
                return Ok(Some(None));
            }
            crate::http::limiter::parse_rate(t).map(|n| Some(Some(n))).ok_or_else(bad)
        }
        Some(_) => Err(bad()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LinkKind {
    Torrent,
    Direct,
}

/// What a link is: a magnet, info hash or http(s) .torrent is a torrent;
/// any other http(s) link a direct download (`kind` overrides for web links).
fn classify(link: &str, kind: Option<&str>) -> Result<LinkKind, String> {
    let lower = link.to_ascii_lowercase();
    if lower.starts_with("magnet:") || crate::cli::is_info_hash(link) {
        return Ok(LinkKind::Torrent);
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let u = crate::http::validate_url(link).map_err(|e| format!("invalid link: {e}"))?;
        return Ok(match kind {
            Some("torrent") => LinkKind::Torrent,
            Some("direct") => LinkKind::Direct,
            _ if u.path().to_ascii_lowercase().ends_with(".torrent") => LinkKind::Torrent,
            _ => LinkKind::Direct,
        });
    }
    Err("not a magnet link, info hash or http(s) link".into())
}

/// The `folder` of an add: absolute, `~` expanded.
fn folder_field(o: &Map<String, Value>) -> Result<Option<PathBuf>, String> {
    let Some(f) = str_field(o, "folder") else { return Ok(None) };
    if !(f == "~" || f.starts_with("~/") || std::path::Path::new(f).is_absolute()) {
        return Err("folder must be an absolute path (or start with ~/)".into());
    }
    Ok(Some(crate::config::normalize_dir(f)))
}

async fn add<B: Backend>(b: &B, body: &str) -> (u16, Value) {
    let Some(o) = json_obj(body) else { return err(400, "expected { link, folder?, kind? }") };
    let Some(link) = str_field(&o, "link") else { return err(400, "missing link") };
    if link.len() > crate::http::MAX_URL_LEN {
        return err(400, "link longer than 8 KB");
    }
    let dir = match folder_field(&o) {
        Ok(d) => d,
        Err(e) => return err(400, e),
    };
    let kind = match classify(link, str_field(&o, "kind")) {
        Ok(k) => k,
        Err(e) => return err(400, e),
    };
    match kind {
        LinkKind::Torrent => {
            let opts = AddOptions { dir: dir.clone(), ..Default::default() };
            let r = b.add_input(Input::Text(link.to_string()), opts).await;
            if r.outcome == AddOutcome::Invalid {
                return err(400, "that magnet, info hash or .torrent link did not lead to a torrent");
            }
            let id = r.info_hash.unwrap_or_default();
            let entry = all_entries(b).into_iter().find(|e| e["id"] == json!(id));
            let outcome = if r.outcome == AddOutcome::Added { "added" } else { "duplicate" };
            (200, json!({ "ok": true, "kind": "torrent", "id": id, "outcome": outcome, "download": entry }))
        }
        LinkKind::Direct => match b.add_http(link, dir) {
            Ok(id) => {
                let entry = all_entries(b).into_iter().find(|e| e["id"] == json!(id));
                (200, json!({ "ok": true, "kind": "direct", "id": id, "outcome": "added", "download": entry }))
            }
            Err(e) => err(400, e),
        },
    }
}

async fn control<B: Backend>(b: &B, perms: &AgentPermissions, body: &str) -> (u16, Value) {
    let Some(o) = json_obj(body) else { return err(400, "expected { id, action, deleteFiles? }") };
    let (Some(id), Some(action)) = (str_field(&o, "id"), str_field(&o, "action")) else {
        return err(400, "missing id or action");
    };
    let delete_files = o.get("deleteFiles") == Some(&Value::Bool(true));
    let need: &[Permission] = match action {
        "pause" | "resume" => &[Permission::PauseResume],
        "remove" if delete_files => &[Permission::Remove, Permission::DeleteFiles],
        "remove" => &[Permission::Remove],
        _ => return err(400, format!("unknown action: {action} (pause, resume or remove)")),
    };
    if let Some(denied) = need.iter().find_map(|p| gate(perms, *p)) {
        return denied;
    }
    let before = all_entries(b).into_iter().find(|e| e["id"] == json!(id));
    let Some(before) = before else { return err(404, format!("no download with id {id}")) };
    let direct = before["kind"] == json!("direct");
    let ok = match (action, direct) {
        ("pause", true) => b.http_control(id, HttpControl::Pause),
        ("resume", true) => b.http_control(id, HttpControl::Resume),
        ("remove", true) => b.http_control(id, HttpControl::Remove { delete_files }),
        ("remove", false) => b.remove(id, delete_files).await,
        ("pause", false) if b.has(id) => {
            b.pause(id).await;
            true
        }
        ("resume", false) if b.has(id) => {
            b.resume(id).await;
            true
        }
        // a finished torrent: pause stops seeding, resume seeds again
        ("pause", false) => {
            b.stop_seeding(id).await;
            true
        }
        _ => {
            b.start_seeding(id).await;
            true
        }
    };
    if !ok {
        return err(404, format!("no download with id {id}"));
    }
    let now = all_entries(b).into_iter().find(|e| e["id"] == json!(id));
    let status = now.as_ref().map(|e| e["status"].clone()).unwrap_or(json!("removed"));
    (200, json!({ "ok": true, "id": id, "action": action, "deleteFiles": delete_files, "name": before["name"], "status": status }))
}

fn limits<B: Backend>(b: &B, body: &str) -> (u16, Value) {
    let Some(o) = json_obj(body) else { return err(400, "expected { id?, down?, up? }") };
    let (down, up) = match (rate_field(&o, "down"), rate_field(&o, "up")) {
        (Ok(d), Ok(u)) => (d, u),
        (Err(e), _) | (_, Err(e)) => return err(400, e),
    };
    let patch = |base: SpeedLimits| SpeedLimits { down: down.unwrap_or(base.down), up: up.unwrap_or(base.up) };
    match str_field(&o, "id") {
        None => {
            let next = patch(b.global_limits());
            if down.is_some() || up.is_some() {
                b.set_global_limits(next);
            }
            (200, json!({ "ok": true, "scope": "global", "limits": limits_json(next), "text": describe_limits(next) }))
        }
        Some(id) => {
            if b.http_items().iter().any(|h| h.id == id) {
                return err(400, "direct downloads share one speed cap (torust Settings → Direct downloads); per-download limits are for torrents. Omit id to change the torrent limits.");
            }
            let next = patch(b.torrent_limits(id));
            if !b.set_torrent_limits(id, next) {
                return err(404, format!("no torrent with id {id}"));
            }
            (200, json!({ "ok": true, "scope": "torrent", "id": id, "limits": limits_json(next), "text": describe_limits(next) }))
        }
    }
}

/// The `/agent/*` routes (the caller has checked the token).
pub async fn route<B: Backend>(b: &B, method: &str, path: &str, body: &str) -> (u16, Value) {
    let perms = b.permissions();
    if !perms.enabled {
        return gate(&perms, Permission::See).unwrap_or_else(|| err(403, "AI agents are turned off"));
    }
    match (method, path) {
        ("GET", "/agent/permissions") => (200, json!(perms)),
        ("GET", "/agent/downloads") => match gate(&perms, Permission::See) {
            Some(d) => d,
            None => (200, json!({ "downloads": all_entries(b), "limits": limits_json(b.global_limits()) })),
        },
        ("GET", p) if p.starts_with("/agent/downloads/") => {
            if let Some(d) = gate(&perms, Permission::See) {
                return d;
            }
            let id = urlencoding::decode(&p["/agent/downloads/".len()..]).map(|c| c.into_owned()).unwrap_or_default();
            match details(b, id.trim()) {
                Some(v) => (200, v),
                None => err(404, format!("no download with id {id}")),
            }
        }
        ("POST", "/agent/add") => match gate(&perms, Permission::Add) {
            Some(d) => d,
            None => add(b, body).await,
        },
        ("POST", "/agent/control") => control(b, &perms, body).await,
        ("POST", "/agent/limits") => match gate(&perms, Permission::Limits) {
            Some(d) => d,
            None => limits(b, body),
        },
        _ => err(404, "not found"),
    }
}

// ---- the desktop app's backend ----------------------------------------------

/// What the app hears about agents' changes (shown, or folded into its prefs).
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// A download an agent added (its name).
    Added(String),
    /// An agent changed the normal torrent limits (save them in the prefs).
    Limits(SpeedLimits),
}

/// Kept in step with the app's prefs (`AgentApi::sync`).
struct Shared {
    perms: AgentPermissions,
    download_dir: PathBuf,
    clients: HashMap<String, Instant>,
}

pub struct AppBackend {
    queue: Queue,
    http: Arc<HttpManager>,
    shared: Arc<Mutex<Shared>>,
    events: tokio::sync::mpsc::UnboundedSender<AgentEvent>,
}

impl AppBackend {
    fn added(&self, name: String) {
        let _ = self.events.send(AgentEvent::Added(name));
    }
}

impl Backend for AppBackend {
    fn has(&self, id: &str) -> bool { self.queue.has(id) }
    fn items(&self) -> Vec<QueueItem> { self.queue.items() }
    fn seeds(&self) -> Vec<SeedItem> { self.queue.seeds() }
    fn history(&self) -> Vec<HistoryItem> { self.queue.history() }
    async fn pause(&self, id: &str) { self.queue.pause(id).await }
    async fn resume(&self, id: &str) { self.queue.resume(id).await }
    async fn start_seeding(&self, id: &str) { self.queue.start_seeding(id).await }
    async fn stop_seeding(&self, id: &str) { self.queue.stop_seeding(id).await }
    async fn remove(&self, id: &str, delete_files: bool) -> bool { self.queue.remove(id, delete_files).await }
    fn set_seed_time(&self, id: &str, ms: Option<u64>) -> bool { self.queue.set_seed_time(id, ms) }
    async fn force_recheck(&self, id: &str) -> bool { self.queue.force_recheck(id).await }
    fn network_status(&self) -> NetworkStatus { self.queue.network_status() }
    async fn reconfigure_network(&self, _patch: NetworkPatch) -> Result<NetworkStatus, String> {
        Err("change the network in torust's Settings".into())
    }
    async fn add_input(&self, input: Input, opts: AddOptions) -> AddResult {
        let dir = self.shared.lock().download_dir.clone();
        let r = add_to_queue(&self.queue, &dir, input, opts).await;
        if r.outcome == AddOutcome::Added {
            let id = r.info_hash.clone().unwrap_or_default();
            let name = self.queue.items().into_iter().find(|i| i.id == id).map(|i| i.name).unwrap_or(id);
            self.added(name);
        }
        r
    }
    fn permissions(&self) -> AgentPermissions { self.shared.lock().perms }
    fn note_client(&self, id: &str) {
        let mut s = self.shared.lock();
        let now = Instant::now();
        s.clients.retain(|_, t| now.duration_since(*t) < Duration::from_secs(600));
        if s.clients.len() < 64 || s.clients.contains_key(id) {
            s.clients.insert(id.to_string(), now);
        }
    }
    fn http_items(&self) -> Vec<HttpItem> { self.http.items() }
    fn http_control(&self, id: &str, op: HttpControl) -> bool {
        match op {
            HttpControl::Pause => self.http.pause(id),
            HttpControl::Resume => self.http.resume(id),
            HttpControl::Remove { delete_files } => self.http.remove(id, delete_files),
        }
    }
    fn add_http(&self, url: &str, dir: Option<PathBuf>) -> Result<String, String> {
        let req = DownloadRequest { dir, ..DownloadRequest::new(url) };
        let id = self.http.add(req).map_err(|e| e.to_string())?;
        self.added(url_name(url));
        Ok(id)
    }
    fn file_progress(&self, id: &str) -> Option<FileList> { self.queue.file_progress(id) }
    fn torrent_limits(&self, id: &str) -> SpeedLimits { self.queue.torrent_limits(id) }
    fn set_torrent_limits(&self, id: &str, limits: SpeedLimits) -> bool { self.queue.set_torrent_limits(id, limits) }
    fn global_limits(&self) -> SpeedLimits { self.queue.bandwidth().normal }
    fn set_global_limits(&self, limits: SpeedLimits) {
        let mut bw = self.queue.bandwidth();
        bw.normal = limits;
        self.queue.set_bandwidth(bw);
        let _ = self.events.send(AgentEvent::Limits(limits));
    }
}

// ---- the app's server -------------------------------------------------------

struct ApiInner {
    port: u16,
    shared: Arc<Mutex<Shared>>,
    cancel: tokio_util::sync::CancellationToken,
}

impl ApiInner {
    fn stop(&self) {
        if self.cancel.is_cancelled() {
            return;
        }
        self.cancel.cancel();
        // Only our own file: a newer app may have written its own since.
        if read_discovery().is_some_and(|d| d.port == self.port && d.pid == std::process::id()) {
            let _ = std::fs::remove_file(discovery_file());
        }
    }
}

impl Drop for ApiInner {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The running local API (cheap to clone; stops when the last clone goes or
/// on `stop`).
#[derive(Clone)]
pub struct AgentApi(Arc<ApiInner>);

impl std::fmt::Debug for AgentApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AgentApi(127.0.0.1:{})", self.0.port)
    }
}

impl AgentApi {
    /// Bind 127.0.0.1 on a free port, serve, and write the discovery file.
    /// Call inside the tokio runtime.
    pub async fn start(
        queue: Queue,
        http: Arc<HttpManager>,
        perms: AgentPermissions,
        download_dir: PathBuf,
        events: tokio::sync::mpsc::UnboundedSender<AgentEvent>,
    ) -> anyhow::Result<AgentApi> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let token: Arc<str> = Arc::from(new_token());
        let shared = Arc::new(Mutex::new(Shared { perms, download_dir, clients: HashMap::new() }));
        let backend = Arc::new(AppBackend { queue, http, shared: shared.clone(), events });
        let cancel = tokio_util::sync::CancellationToken::new();
        let app = {
            let token = token.clone();
            axum::Router::new().fallback(move |req: axum::http::Request<axum::body::Body>| {
                let (b, t) = (backend.clone(), token.clone());
                async move { super::serve::respond(&*b, Some(&t), req, true, None).await }
            })
        };
        let stop = cancel.clone();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).with_graceful_shutdown(stop.cancelled_owned()).await;
        });
        let api = AgentApi(Arc::new(ApiInner { port, shared, cancel }));
        let d = Discovery { port, token: token.to_string(), pid: std::process::id(), version: env!("CARGO_PKG_VERSION").into() };
        let file = discovery_file();
        tokio::task::spawn_blocking(move || crate::config::write_json_atomic(&file, &d)).await??;
        Ok(api)
    }

    pub fn port(&self) -> u16 {
        self.0.port
    }

    /// Follow the app's prefs (cheap; call after every change).
    pub fn sync(&self, perms: AgentPermissions, download_dir: &std::path::Path) {
        let mut s = self.0.shared.lock();
        s.perms = perms;
        if s.download_dir != download_dir {
            s.download_dir = download_dir.to_path_buf();
        }
    }

    /// `torust mcp` processes that called in the last `within`.
    pub fn clients(&self, within: Duration) -> usize {
        let now = Instant::now();
        self.0.shared.lock().clients.values().filter(|t| now.duration_since(**t) < within).count()
    }

    /// Stop serving and remove the discovery file.
    pub fn stop(&self) {
        self.0.stop();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::daemon::serve::handle_api;

    #[derive(Default)]
    pub struct Fake {
        pub perms: AgentPermissions,
        pub items: Vec<QueueItem>,
        pub seeds: Vec<SeedItem>,
        pub http: Mutex<Vec<HttpItem>>,
        pub calls: Mutex<Vec<String>>,
        pub limits: Mutex<SpeedLimits>,
    }

    pub fn item(id: &str, status: DownloadStatus) -> QueueItem {
        QueueItem {
            id: id.into(), name: format!("{id} name"), source: None, magnet: format!("magnet:?xt=urn:btih:{id}&tr=udp%3A%2F%2Ft.example%3A1337"),
            dir: "/dl".into(), status, progress: 0.4567, total_bytes: 1000, downloaded_bytes: 456, speed: 2048, peers: 7,
            peers_found: 9, eta: Some(30), files: Some(2), error: None, added_at: 1, seed_time_ms: None, private: None, tracker_error: None,
        }
    }

    impl Backend for Fake {
        fn has(&self, id: &str) -> bool { self.items.iter().any(|i| i.id == id) }
        fn items(&self) -> Vec<QueueItem> { self.items.clone() }
        fn seeds(&self) -> Vec<SeedItem> { self.seeds.clone() }
        fn history(&self) -> Vec<HistoryItem> { vec![] }
        async fn pause(&self, id: &str) { self.calls.lock().push(format!("pause {id}")) }
        async fn resume(&self, id: &str) { self.calls.lock().push(format!("resume {id}")) }
        async fn start_seeding(&self, id: &str) { self.calls.lock().push(format!("start-seed {id}")) }
        async fn stop_seeding(&self, id: &str) { self.calls.lock().push(format!("stop-seed {id}")) }
        async fn remove(&self, id: &str, del: bool) -> bool {
            self.calls.lock().push(format!("remove {id} {del}"));
            self.has(id) || self.seeds.iter().any(|s| s.id == id)
        }
        fn set_seed_time(&self, _: &str, _: Option<u64>) -> bool { false }
        fn network_status(&self) -> NetworkStatus { NetworkStatus::default() }
        async fn reconfigure_network(&self, _: NetworkPatch) -> Result<NetworkStatus, String> { Err("no".into()) }
        async fn add_input(&self, input: Input, opts: AddOptions) -> AddResult {
            let Input::Text(t) = input else { unreachable!() };
            self.calls.lock().push(format!("add {t} {:?}", opts.dir));
            AddResult { outcome: AddOutcome::Added, info_hash: Some("abc".into()) }
        }
        fn permissions(&self) -> AgentPermissions { self.perms }
        fn http_items(&self) -> Vec<HttpItem> { self.http.lock().clone() }
        fn http_control(&self, id: &str, op: HttpControl) -> bool {
            self.calls.lock().push(format!("http {id} {op:?}"));
            self.http.lock().iter().any(|h| h.id == id)
        }
        fn add_http(&self, url: &str, dir: Option<PathBuf>) -> Result<String, String> {
            self.calls.lock().push(format!("add-http {url} {dir:?}"));
            Ok("h1".into())
        }
        fn file_progress(&self, id: &str) -> Option<FileList> {
            (id == "t1").then(|| FileList {
                files: vec![
                    FileProgress { path: "a.mkv".into(), size: 800, done: 400, selected: true },
                    FileProgress { path: "b.txt".into(), size: 200, done: 0, selected: false },
                ],
                total: 2,
            })
        }
        fn torrent_limits(&self, _: &str) -> SpeedLimits { SpeedLimits { down: Some(1024), up: None } }
        fn set_torrent_limits(&self, id: &str, l: SpeedLimits) -> bool {
            self.calls.lock().push(format!("tlimits {id} {l:?}"));
            self.has(id)
        }
        fn global_limits(&self) -> SpeedLimits { *self.limits.lock() }
        fn set_global_limits(&self, l: SpeedLimits) { *self.limits.lock() = l }
    }

    pub fn http_item(id: &str) -> HttpItem {
        HttpItem {
            id: id.into(), request: DownloadRequest::new("https://files.example/iso/disk%201.iso"), name: None, dir: "/dl".into(),
            path: None, status: HttpStatus::Running, total: Some(4000), downloaded: 1000, speed: 500, eta_secs: Some(6),
            connections: 8, resumable: true, error: None, added_at: 1, completed_at: None,
        }
    }

    fn fake() -> Fake {
        Fake {
            items: vec![item("t1", DownloadStatus::Downloading), item("t2", DownloadStatus::Paused)],
            seeds: vec![SeedItem {
                id: "s1".into(), name: "seed".into(), source: None, magnet: String::new(), dir: "/dl".into(), size_bytes: 10,
                status: SeedStatus::Seeding, upload_speed: 99, uploaded: 5, peers: 1, tracker_error: None,
            }],
            http: Mutex::new(vec![http_item("h1")]),
            ..Default::default()
        }
    }

    fn block<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
    }

    fn call(f: &Fake, method: &str, path: &str, body: &str) -> (u16, Value) {
        block(handle_api(f, Some("tok"), method, path, Some("Bearer tok"), body))
    }

    #[test]
    fn list_and_details() {
        let f = fake();
        assert_eq!(block(handle_api(&f, Some("tok"), "GET", "/agent/downloads", None, "")).0, 401);
        let (s, v) = call(&f, "GET", "/agent/downloads", "");
        assert_eq!(s, 200);
        let d = v["downloads"].as_array().unwrap();
        assert_eq!(d.len(), 4);
        assert_eq!((d[0]["status"].clone(), d[0]["percent"].clone()), (json!("downloading"), json!(45.7)));
        assert_eq!((d[2]["status"].clone(), d[2]["upSpeed"].clone()), (json!("seeding"), json!(99)));
        assert_eq!((d[3]["kind"].clone(), d[3]["name"].clone(), d[3]["percent"].clone()), (json!("direct"), json!("disk 1.iso"), json!(25.0)));
        let (s, v) = call(&f, "GET", "/agent/downloads/t1", "");
        assert_eq!(s, 200);
        assert_eq!(v["fileList"][0]["percent"], json!(50.0));
        assert_eq!(v["fileList"][1]["selected"], json!(false));
        assert_eq!(v["trackers"], json!(["udp://t.example:1337"]));
        assert_eq!(v["limits"], json!({ "down": 1024, "up": null }));
        let (s, v) = call(&f, "GET", "/agent/downloads/h1", "");
        assert_eq!((s, v["connections"].clone(), v["url"].clone()), (200, json!(8), json!("https://files.example/iso/disk%201.iso")));
        assert_eq!(call(&f, "GET", "/agent/downloads/nope", "").0, 404);
    }

    #[test]
    fn add_routes_by_link() {
        let f = fake();
        let (s, v) = call(&f, "POST", "/agent/add", r#"{"link":"magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01","folder":"/media/films"}"#);
        assert_eq!((s, v["kind"].clone(), v["outcome"].clone()), (200, json!("torrent"), json!("added")));
        let (s, v) = call(&f, "POST", "/agent/add", r#"{"link":"https://files.example/a.zip"}"#);
        assert_eq!((s, v["kind"].clone(), v["id"].clone()), (200, json!("direct"), json!("h1")));
        assert_eq!(call(&f, "POST", "/agent/add", r#"{"link":"https://idx.example/get?id=4","kind":"torrent"}"#).1["kind"], json!("torrent"));
        assert_eq!(call(&f, "POST", "/agent/add", r#"{"link":"https://idx.example/x.torrent"}"#).1["kind"], json!("torrent"));
        for bad in [r#"{"link":"ftp://x/y"}"#, r#"{"link":""}"#, "nope", r#"{"link":"magnet:?xt=urn:btih:abc","folder":"rel/dir"}"#] {
            assert_eq!(call(&f, "POST", "/agent/add", bad).0, 400, "{bad}");
        }
        let calls = f.calls.lock().clone();
        assert!(calls.iter().any(|c| c.contains("magnet:?xt") && c.contains("/media/films")), "{calls:?}");
        assert!(calls.contains(&"add-http https://files.example/a.zip None".to_string()), "{calls:?}");
    }

    #[test]
    fn control_and_limits() {
        let f = fake();
        assert_eq!(call(&f, "POST", "/agent/control", r#"{"id":"t1","action":"pause"}"#).0, 200);
        assert_eq!(call(&f, "POST", "/agent/control", r#"{"id":"s1","action":"pause"}"#).0, 200);
        assert_eq!(call(&f, "POST", "/agent/control", r#"{"id":"h1","action":"resume"}"#).0, 200);
        assert_eq!(call(&f, "POST", "/agent/control", r#"{"id":"t2","action":"remove","deleteFiles":true}"#).0, 200);
        assert_eq!(call(&f, "POST", "/agent/control", r#"{"id":"zz","action":"pause"}"#).0, 404);
        assert_eq!(call(&f, "POST", "/agent/control", r#"{"id":"t1","action":"explode"}"#).0, 400);
        let (s, v) = call(&f, "POST", "/agent/limits", r#"{"down":"2MB","up":0}"#);
        assert_eq!((s, v["scope"].clone(), v["limits"].clone()), (200, json!("global"), json!({ "down": 2 << 20, "up": null })));
        assert_eq!(v["text"], json!("2.0 MB/s down, unlimited up"));
        // absent keeps, null clears
        let (_, v) = call(&f, "POST", "/agent/limits", r#"{"up":"512KB"}"#);
        assert_eq!(v["limits"], json!({ "down": 2 << 20, "up": 512 << 10 }));
        let (s, v) = call(&f, "POST", "/agent/limits", r#"{"id":"t1","up":1000}"#);
        assert_eq!((s, v["limits"].clone()), (200, json!({ "down": 1024, "up": 1000 })));
        assert_eq!(call(&f, "POST", "/agent/limits", r#"{"id":"h1","down":"1MB"}"#).0, 400);
        assert_eq!(call(&f, "POST", "/agent/limits", r#"{"id":"nope","down":"1MB"}"#).0, 404);
        assert_eq!(call(&f, "POST", "/agent/limits", r#"{"down":"fast"}"#).0, 400);
        let calls = f.calls.lock().clone();
        for want in ["pause t1", "stop-seed s1", "http h1 Resume", "remove t2 true"] {
            assert!(calls.contains(&want.to_string()), "{want}: {calls:?}");
        }
    }

    #[test]
    fn switches_are_enforced() {
        let mut f = fake();
        f.perms.see = false;
        f.perms.delete_files = false;
        f.perms.add = false;
        let (s, v) = call(&f, "GET", "/agent/downloads", "");
        assert_eq!((s, v["code"].clone(), v["permission"].clone()), (403, json!("permission"), json!("see")));
        assert!(v["error"].as_str().unwrap().contains("Integration → AI agents"));
        assert_eq!(call(&f, "GET", "/agent/downloads/t1", "").0, 403);
        assert_eq!(call(&f, "POST", "/agent/add", r#"{"link":"https://x.example/a"}"#).0, 403);
        let (s, v) = call(&f, "POST", "/agent/control", r#"{"id":"t1","action":"remove","deleteFiles":true}"#);
        assert_eq!((s, v["permission"].clone()), (403, json!("deleteFiles")));
        // removing without the files is its own switch, still on
        assert_eq!(call(&f, "POST", "/agent/control", r#"{"id":"t1","action":"remove"}"#).0, 200);
        // the older routes follow the same switches
        assert_eq!(call(&f, "GET", "/downloads", "").0, 403);
        assert_eq!(call(&f, "POST", "/add", r#"{"magnet":"m"}"#).0, 403);
        assert_eq!(call(&f, "POST", "/control", r#"{"id":"t1","action":"delete"}"#).0, 403);
        f.perms = AgentPermissions { enabled: false, ..Default::default() };
        let (s, v) = call(&f, "GET", "/agent/permissions", "");
        assert_eq!(s, 403);
        assert!(v["error"].as_str().unwrap().contains("Allow AI agents"));
        assert!(!f.calls.lock().iter().any(|c| c.starts_with("add") || c.contains("true")));
    }

    #[test]
    fn rates_and_links() {
        let o = json_obj(r#"{"a":"2MB","b":0,"c":null,"d":"off","e":1536,"f":-1,"g":"soon"}"#).unwrap();
        assert_eq!(rate_field(&o, "a"), Ok(Some(Some(2 << 20))));
        assert_eq!(rate_field(&o, "b"), Ok(Some(None)));
        assert_eq!(rate_field(&o, "c"), Ok(Some(None)));
        assert_eq!(rate_field(&o, "d"), Ok(Some(None)));
        assert_eq!(rate_field(&o, "e"), Ok(Some(Some(1536))));
        assert_eq!(rate_field(&o, "zz"), Ok(None));
        assert!(rate_field(&o, "f").is_err() && rate_field(&o, "g").is_err());
        assert_eq!(classify("ABCDEF0123456789ABCDEF0123456789ABCDEF01", None), Ok(LinkKind::Torrent));
        assert_eq!(classify("https://x.example/a.TORRENT?x=1", None), Ok(LinkKind::Torrent));
        assert_eq!(classify("https://x.example/a.iso", None), Ok(LinkKind::Direct));
        assert!(classify("javascript:alert(1)", None).is_err());
        assert_eq!(url_name("https://h.example/"), "h.example");
        assert_eq!(describe_limits(SpeedLimits::default()), "unlimited down, unlimited up");
        assert_eq!(new_token().len(), 64);
        assert_ne!(new_token(), new_token());
    }
}
