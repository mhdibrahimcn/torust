//! Headless HTTP add API (ports daemon/serve.ts): POST /add, POST /control,
//! GET /downloads, GET /health, GET/POST /network, and the AI agents'
//! `/agent/*` routes (`daemon::agent`), which the desktop app serves too.
use super::auth::{host_header_ok, is_authorized, is_loopback_host, local_request_ok};
use super::runtime::*;
use crate::config::agents::Permission;
use crate::engine::AddOutcome;
use crate::util::format::parse_duration;
use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use base64::Engine as _;
use serde_json::{json, Map, Value};
use std::sync::Arc;

pub const DEFAULT_API_PORT: u16 = 9161;
const MAX_BODY_BYTES: usize = 1024 * 1024;

fn json_obj(body: &str) -> Option<Map<String, Value>> {
    let raw = body.trim();
    if !raw.starts_with('{') {
        return None;
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

fn non_blank_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

/// A base64 .torrent (or data: URI) under torrent/torrentFile/file, or None.
pub fn extract_torrent_bytes(body: &str) -> Option<Vec<u8>> {
    let obj = json_obj(body)?;
    let v = obj.get("torrent").or_else(|| obj.get("torrentFile")).or_else(|| obj.get("file"))?;
    let s = v.as_str().filter(|s| !s.trim().is_empty())?;
    let b64 = match s.strip_prefix("data:") {
        Some(rest) => rest.split_once(',').map(|(_, b)| b).unwrap_or(rest),
        None => s,
    };
    // Lenient like Buffer.from: drop anything outside the alphabet.
    let cleaned: String = b64
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '-' | '_'))
        .map(|c| match c { '-' => '+', '_' => '/', c => c })
        .collect();
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(cleaned.trim_end_matches('='))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&cleaned[..cleaned.len() / 4 * 4]))
        .ok()?;
    (bytes.first() == Some(&b'd')).then_some(bytes)
}

/// link, magnet, infohash, infoHash, hash (first non-blank) from JSON, or the
/// raw body itself.
pub fn extract_magnet(body: &str) -> Option<String> {
    let raw = body.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('{') {
        let obj = json_obj(raw)?;
        return ["link", "magnet", "infohash", "infoHash", "hash"]
            .iter()
            .find_map(|k| non_blank_str(obj.get(*k)))
            .map(|s| s.trim().to_string());
    }
    Some(raw.to_string())
}

fn normalize_hash(h: &str) -> String {
    if h.len() == 32 {
        let up = h.to_ascii_uppercase();
        if let Ok(b) = data_encoding::BASE32_NOPAD.decode(up.as_bytes()) {
            return hex::encode(b);
        }
    }
    h.to_ascii_lowercase()
}

/// The info hash a body names beside its link.
pub fn extract_claimed_hash(body: &str) -> Option<String> {
    let obj = json_obj(body)?;
    non_blank_str(obj.get("link"))?;
    ["infohash", "infoHash", "hash"]
        .iter()
        .filter_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .find(|v| crate::cli::is_info_hash(v) && !v.is_empty())
        .map(normalize_hash)
}

/// Absent = Ok(None) (inherit), unusable = Err(()), else Ok(Some(ms)).
fn seed_time_field(v: Option<&Value>) -> Result<Option<u64>, ()> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) if f.is_finite() && f >= 0.0 => Ok(Some(f.floor() as u64 * 1000)),
            _ => Err(()),
        },
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => parse_duration(s).map(Some).ok_or(()),
        Some(_) => Err(()),
    }
}

pub fn extract_seed_time(body: &str) -> Result<Option<u64>, ()> {
    match json_obj(body) {
        Some(obj) => seed_time_field(obj.get("seedTime")),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlRequest {
    pub id: String,
    pub action: String,
    pub delete_files: bool,
    /// Ok(None) absent/blank (clear), Err unusable.
    pub seed_time_ms: Result<Option<u64>, ()>,
}

pub fn parse_control(body: &str) -> Option<ControlRequest> {
    let obj = json_obj(body)?;
    let id = obj.get("id").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let action = obj.get("action").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if id.is_empty() || action.is_empty() {
        return None;
    }
    Some(ControlRequest {
        id,
        action,
        delete_files: obj.get("deleteFiles") == Some(&Value::Bool(true)),
        seed_time_ms: seed_time_field(obj.get("seedTime")),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlOutcome {
    Ok,
    NotFound,
    UnknownAction,
    InvalidSeedTime,
}

pub async fn apply_control<B: Backend>(b: &B, req: &ControlRequest) -> ControlOutcome {
    let id = req.id.as_str();
    match req.action.as_str() {
        "pause" | "resume" => {
            if !b.has(id) {
                return ControlOutcome::NotFound;
            }
            if req.action == "pause" { b.pause(id).await } else { b.resume(id).await }
            ControlOutcome::Ok
        }
        "stop-seed" => {
            if !b.seeds().iter().any(|s| s.id == id) {
                return ControlOutcome::NotFound;
            }
            b.stop_seeding(id).await;
            ControlOutcome::Ok
        }
        "start-seed" => {
            if !b.history().iter().any(|h| h.id == id) {
                return ControlOutcome::NotFound;
            }
            b.start_seeding(id).await;
            ControlOutcome::Ok
        }
        "remove" | "delete" => {
            if b.remove(id, req.action == "delete" || req.delete_files).await {
                ControlOutcome::Ok
            } else {
                ControlOutcome::NotFound
            }
        }
        "recheck" => {
            if b.force_recheck(id).await {
                ControlOutcome::Ok
            } else {
                ControlOutcome::NotFound
            }
        }
        "seed-time" => match req.seed_time_ms {
            Err(()) => ControlOutcome::InvalidSeedTime,
            Ok(ms) => if b.set_seed_time(id, ms) { ControlOutcome::Ok } else { ControlOutcome::NotFound },
        },
        _ => ControlOutcome::UnknownAction,
    }
}

fn status_payload<B: Backend>(b: &B) -> Value {
    use crate::types::{DownloadStatus, SeedStatus};
    let downloads: Vec<Value> = b
        .items()
        .into_iter()
        .map(|it| {
            let mut o = json!({
                "id": it.id, "name": it.name, "status": it.status,
                "progress": it.progress, "peers": it.peers, "speed": it.speed,
            });
            if it.status == DownloadStatus::Downloading {
                if let Some(e) = &it.tracker_error { o["trackerError"] = json!(e); }
            }
            if let Some(ms) = it.seed_time_ms { o["seedTimeMs"] = json!(ms); }
            o
        })
        .collect();
    let history = b.history();
    let seeds: Vec<Value> = b
        .seeds()
        .into_iter()
        .map(|s| {
            let mut o = json!({
                "id": s.id, "name": s.name, "status": s.status, "peers": s.peers, "uploaded": s.uploaded,
            });
            if s.status == SeedStatus::Seeding {
                if let Some(e) = &s.tracker_error { o["trackerError"] = json!(e); }
            }
            if let Some(h) = history.iter().find(|h| h.id == s.id) {
                if let Some(ms) = h.seed_time_ms {
                    o["seedTimeMs"] = json!(ms);
                    o["seedUntil"] = if ms > 0 { json!(h.completed_at + ms as i64) } else { Value::Null };
                }
            }
            o
        })
        .collect();
    json!({ "downloads": downloads, "seeds": seeds, "network": b.network_status() })
}

fn valid_port_value(v: &Value) -> Option<u16> {
    let f = v.as_f64()?;
    crate::cli::valid_port(f).then_some(f as u16)
}

/// POST /network body; None when unusable or empty.
pub fn parse_network_patch(body: &str) -> Option<NetworkPatch> {
    let Ok(Value::Object(raw)) = serde_json::from_str::<Value>(body) else { return None };
    let mut patch = NetworkPatch::default();
    let mut any = false;
    if let Some(v) = raw.get("interface") {
        patch.interface = Some(match v {
            Value::Null => None,
            Value::String(s) if !s.trim().is_empty() && !s.contains(':') => Some(s.trim().to_string()),
            _ => return None,
        });
        any = true;
    }
    for (key, slot) in [("peerPort", &mut patch.peer_port), ("dhtPort", &mut patch.dht_port)] {
        if let Some(v) = raw.get(key) {
            *slot = Some(if v.is_null() { None } else { Some(valid_port_value(v)?) });
            any = true;
        }
    }
    any.then_some(patch)
}

fn outcome_str(o: AddOutcome) -> &'static str {
    match o {
        AddOutcome::Added => "added",
        AddOutcome::Duplicate => "duplicate",
        AddOutcome::Invalid => "invalid",
    }
}

fn err(status: u16, msg: impl Into<String>) -> (u16, Value) {
    (status, json!({ "error": msg.into() }))
}

/// Pure request router.
pub async fn handle_api<B: Backend>(
    b: &B,
    token: Option<&str>,
    method: &str,
    path: &str,
    auth: Option<&str>,
    body: &str,
) -> (u16, Value) {
    if method == "GET" && path == "/health" {
        return (200, json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") }));
    }
    if !is_authorized(token, auth) {
        return err(401, "unauthorized");
    }
    if path.starts_with("/agent/") {
        return super::agent::route(b, method, path, body).await;
    }
    // The desktop app's switches cover these too (a daemon allows them all).
    let perms = b.permissions();
    let need: &[Permission] = match (method, path) {
        ("GET", "/downloads" | "/status" | "/network") => &[Permission::See],
        ("POST", "/add") => &[Permission::Add],
        ("POST", "/network") => &[Permission::Limits],
        ("POST", "/control") => match parse_control(body) {
            Some(c) if c.action == "delete" || (c.action == "remove" && c.delete_files) => &[Permission::Remove, Permission::DeleteFiles],
            Some(c) if c.action == "remove" => &[Permission::Remove],
            _ => &[Permission::PauseResume],
        },
        _ => &[],
    };
    if let Some(denied) = need.iter().find_map(|p| super::agent::gate(&perms, *p)) {
        return denied;
    }
    match (method, path) {
        ("GET", "/downloads" | "/status") => (200, status_payload(b)),
        ("GET", "/network") => (200, json!(b.network_status())),
        ("POST", "/network") => {
            let Some(patch) = parse_network_patch(body) else {
                return err(400, "expected { interface?: string|null, peerPort?: 1-65535|null, dhtPort?: 1-65535|null }");
            };
            match b.reconfigure_network(patch).await {
                Err(e) => err(400, e),
                Ok(status) => {
                    let mut v = json!({ "ok": true });
                    if let Value::Object(m) = json!(status) {
                        v.as_object_mut().unwrap().extend(m);
                    }
                    (200, v)
                }
            }
        }
        ("POST", "/add") => {
            let Ok(seed_time_ms) = extract_seed_time(body) else { return err(400, "invalid seedTime") };
            if let Some(bytes) = extract_torrent_bytes(body) {
                let opts = AddOptions { seed_time_ms, ..Default::default() };
                let r = b.add_input(Input::TorrentBytes(bytes), opts).await;
                if r.outcome == AddOutcome::Invalid {
                    return err(400, "invalid .torrent");
                }
                return (200, json!({ "ok": true, "outcome": outcome_str(r.outcome), "infoHash": r.info_hash }));
            }
            let Some(m) = extract_magnet(body) else {
                return err(400, "missing magnet, info hash, torrent link or .torrent");
            };
            let opts = AddOptions { seed_time_ms, expect: extract_claimed_hash(body), allow_torrent_path: false, dir: None };
            let r = b.add_input(Input::Text(m), opts).await;
            if r.outcome == AddOutcome::Invalid {
                return err(400, "invalid magnet, info hash or torrent link");
            }
            (200, json!({ "ok": true, "outcome": outcome_str(r.outcome) }))
        }
        ("POST", "/control") => {
            let Some(req) = parse_control(body) else { return err(400, "missing or invalid { id, action }") };
            match apply_control(b, &req).await {
                ControlOutcome::UnknownAction => err(400, format!("unknown action: {}", req.action)),
                ControlOutcome::InvalidSeedTime => err(400, "invalid seedTime"),
                ControlOutcome::NotFound => err(404, "no such torrent"),
                ControlOutcome::Ok => (200, json!({ "ok": true, "id": req.id, "action": req.action })),
            }
        }
        _ => err(404, "not found"),
    }
}

pub struct ServeOptions {
    pub port: Option<u16>,
    pub host: Option<String>,
    pub token: Option<String>,
    pub runtime: RuntimeOptions,
}

fn json_response(status: u16, body: &Value, close: bool) -> Response<Body> {
    let mut r = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(header::CONTENT_TYPE, "application/json");
    if close {
        r = r.header(header::CONNECTION, "close");
    }
    r.body(Body::from(body.to_string())).unwrap()
}

fn hdr<'a>(req: &'a Request<Body>, name: header::HeaderName) -> Option<&'a str> {
    req.headers().get(name).and_then(|v| v.to_str().ok())
}

async fn handle(rt: Arc<Runtime>, token: Option<Arc<str>>, req: Request<Body>) -> Response<Body> {
    let local_only = token.is_none();
    respond(&*rt, token.as_deref(), req, local_only, Some("serve")).await
}

/// One HTTP request through `handle_api`. `local_only`: refuse a non-loopback
/// Host header or any Origin (DNS rebinding, web pages). `log_mode`: log the
/// request on stdout under this mode (None = quiet).
pub async fn respond<B: Backend>(b: &B, token: Option<&str>, req: Request<Body>, local_only: bool, log_mode: Option<&str>) -> Response<Body> {
    let method = req.method().as_str().to_string();
    let path = req.uri().path().to_string();
    let say = |m: String| {
        if let Some(mode) = log_mode {
            log(mode, &m);
        }
    };
    if local_only && !local_request_ok(hdr(&req, header::HOST), hdr(&req, header::ORIGIN)) {
        let why = if host_header_ok(hdr(&req, header::HOST)) { "origin" } else { "host" };
        say(format!("{method} {path} -> 403 ({why})"));
        return json_response(403, &json!({ "error": format!("forbidden {why}") }), false);
    }
    let auth = hdr(&req, header::AUTHORIZATION).map(String::from);
    if is_authorized(token, auth.as_deref()) {
        if let Some(id) = req.headers().get(super::agent::CLIENT_HEADER).and_then(|v| v.to_str().ok()) {
            let id = id.trim();
            if !id.is_empty() && id.len() <= 64 {
                b.note_client(id);
            }
        }
    }
    let body = if method == "POST" {
        match axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES).await {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(_) => {
                say(format!("{method} {path} -> 413"));
                return json_response(413, &json!({ "error": "body too large" }), true);
            }
        }
    } else {
        String::new()
    };
    let (status, out) = handle_api(b, token, &method, &path, auth.as_deref(), &body).await;
    if method != "GET" || path != "/health" {
        say(format!("{method} {path} -> {status}"));
    }
    json_response(status, &out, false)
}

pub async fn run_serve(opts: ServeOptions) -> anyhow::Result<()> {
    let port = opts.port.unwrap_or(DEFAULT_API_PORT);
    let host = opts.host.clone().unwrap_or_else(|| "127.0.0.1".into());
    let token: Option<Arc<str>> = opts.token.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(Arc::from);
    if !is_loopback_host(&host) && token.is_none() {
        eprintln!(
            "error: refusing to bind {host} without a token. Pass --token <secret> (or set TORUST_API_TOKEN), or bind 127.0.0.1."
        );
        std::process::exit(1);
    }
    let rt = Arc::new(start_runtime(opts.runtime).await?);
    log_network("serve", &rt.queue);
    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    log("serve", &format!("listening on http://{host}:{port}  (downloads -> {})", rt.download_dir.display()));
    log("serve", if token.is_some() { "auth: token required" } else { "auth: none (loopback only)" });
    let app = {
        let rt = rt.clone();
        axum::Router::new().fallback(move |req: Request<Body>| handle(rt.clone(), token.clone(), req))
    };
    let server = axum::serve(listener, app).with_graceful_shutdown(wait_for_shutdown());
    let _ = server.await;
    shutdown_queue(&rt.queue).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::*;
    use parking_lot::Mutex;

    const HASH: &str = "abcdef0123456789abcdef0123456789abcdef01";

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<String>>,
        known: Vec<String>,
        seeds: Vec<SeedItem>,
        history: Vec<HistoryItem>,
        items: Vec<QueueItem>,
    }
    impl Backend for Fake {
        fn has(&self, id: &str) -> bool { self.known.iter().any(|k| k == id) }
        fn items(&self) -> Vec<QueueItem> { self.items.clone() }
        fn seeds(&self) -> Vec<SeedItem> { self.seeds.clone() }
        fn history(&self) -> Vec<HistoryItem> { self.history.clone() }
        async fn pause(&self, id: &str) { self.calls.lock().push(format!("pause {id}")) }
        async fn resume(&self, id: &str) { self.calls.lock().push(format!("resume {id}")) }
        async fn start_seeding(&self, id: &str) { self.calls.lock().push(format!("start-seed {id}")) }
        async fn stop_seeding(&self, id: &str) { self.calls.lock().push(format!("stop-seed {id}")) }
        async fn remove(&self, id: &str, del: bool) -> bool {
            self.calls.lock().push(format!("remove {id} {del}"));
            self.has(id)
        }
        fn set_seed_time(&self, id: &str, ms: Option<u64>) -> bool {
            self.calls.lock().push(format!("seed-time {id} {ms:?}"));
            self.has(id)
        }
        fn network_status(&self) -> NetworkStatus { NetworkStatus { online: true, listen_port: Some(51413), ..Default::default() } }
        async fn reconfigure_network(&self, p: NetworkPatch) -> Result<NetworkStatus, String> {
            self.calls.lock().push(format!("net {p:?}"));
            Ok(self.network_status())
        }
        async fn add_input(&self, input: Input, opts: AddOptions) -> AddResult {
            let what = match input { Input::Text(s) => s, Input::TorrentBytes(b) => format!("bytes {}", b.len()) };
            self.calls.lock().push(format!("add {what} {:?} {:?}", opts.seed_time_ms, opts.expect));
            AddResult { outcome: AddOutcome::Added, info_hash: Some(HASH.into()) }
        }
    }

    fn block<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
    }

    #[test]
    fn magnet_extraction() {
        let magnet = format!("magnet:?xt=urn:btih:{HASH}&dn=Example");
        let link = "https://indexer.example/dl/1.torrent";
        assert_eq!(extract_magnet(&json!({ "magnet": magnet }).to_string()), Some(magnet.clone()));
        assert_eq!(extract_magnet(&json!({ "infohash": HASH }).to_string()).as_deref(), Some(HASH));
        assert_eq!(extract_magnet(&magnet), Some(magnet.clone()));
        assert_eq!(extract_magnet(&json!({ "link": link }).to_string()).as_deref(), Some(link));
        assert_eq!(extract_magnet(&json!({ "infoHash": "", "magnet": "", "link": link }).to_string()).as_deref(), Some(link));
        assert_eq!(extract_magnet(&json!({ "magnet": magnet, "link": link }).to_string()).as_deref(), Some(link));
        assert_eq!(extract_magnet(""), None);
        assert_eq!(extract_magnet(r#"{"magnet":"","link":" "}"#), None);
        assert_eq!(extract_magnet(r#"{"link":7}"#), None);
        assert_eq!(extract_magnet("{bad json"), None);
        assert_eq!(extract_magnet(r#"{"other":1}"#), None);
    }

    #[test]
    fn claimed_hash() {
        let link = "https://indexer.example/dl/1.torrent";
        assert_eq!(
            extract_claimed_hash(&json!({ "infoHash": HASH.to_uppercase(), "magnet": "", "link": link }).to_string()).as_deref(),
            Some(HASH)
        );
        assert_eq!(extract_claimed_hash(&json!({ "infoHash": "", "link": link }).to_string()), None);
        assert_eq!(extract_claimed_hash(&json!({ "infoHash": HASH }).to_string()), None);
        assert_eq!(extract_claimed_hash("{bad json"), None);
    }

    #[test]
    fn torrent_bytes() {
        let b64 = base64::engine::general_purpose::STANDARD.encode("d4:name4:teste");
        assert_eq!(extract_torrent_bytes(&json!({ "torrent": b64 }).to_string()).unwrap()[0], b'd');
        let uri = format!("data:application/x-bittorrent;base64,{b64}");
        assert!(extract_torrent_bytes(&json!({ "torrent": uri }).to_string()).is_some());
        assert!(extract_torrent_bytes(&json!({ "torrent": "hello world" }).to_string()).is_none());
        assert!(extract_torrent_bytes(&json!({ "torrent": "" }).to_string()).is_none());
        assert!(extract_torrent_bytes(&json!({ "magnet": "x" }).to_string()).is_none());
        assert!(extract_torrent_bytes("not json").is_none());
    }

    #[test]
    fn seed_time() {
        assert_eq!(extract_seed_time(r#"{"magnet":"m"}"#), Ok(None));
        assert_eq!(extract_seed_time(r#"{"magnet":"m","seedTime":""}"#), Ok(None));
        assert_eq!(extract_seed_time(r#"{"magnet":"m","seedTime":null}"#), Ok(None));
        assert_eq!(extract_seed_time("magnet:?xt=urn:btih:abc"), Ok(None));
        assert_eq!(extract_seed_time("{not json"), Ok(None));
        assert_eq!(extract_seed_time(r#"{"seedTime":"30d"}"#), Ok(Some(30 * 86_400_000)));
        assert_eq!(extract_seed_time(r#"{"seedTime":"90m"}"#), Ok(Some(90 * 60_000)));
        assert_eq!(extract_seed_time(r#"{"seedTime":"45"}"#), Ok(Some(45_000)));
        assert_eq!(extract_seed_time(r#"{"seedTime":3600}"#), Ok(Some(3_600_000)));
        assert_eq!(extract_seed_time(r#"{"seedTime":0}"#), Ok(Some(0)));
        assert_eq!(extract_seed_time(r#"{"seedTime":"0"}"#), Ok(Some(0)));
        for bad in [r#""a month""#, r#""1w""#, "-5", "true", "{}"] {
            assert_eq!(extract_seed_time(&format!(r#"{{"seedTime":{bad}}}"#)), Err(()), "{bad}");
        }
    }

    #[test]
    fn control_parsing() {
        assert_eq!(
            parse_control(r#"{"id":"abc","action":"pause"}"#),
            Some(ControlRequest { id: "abc".into(), action: "pause".into(), delete_files: false, seed_time_ms: Ok(None) })
        );
        assert!(parse_control(r#"{"id":"abc","action":"delete","deleteFiles":true}"#).unwrap().delete_files);
        assert_eq!(parse_control(r#"{"id":"abc","action":"seed-time","seedTime":"1d"}"#).unwrap().seed_time_ms, Ok(Some(86_400_000)));
        assert_eq!(parse_control(r#"{"id":"abc","action":"seed-time","seedTime":""}"#).unwrap().seed_time_ms, Ok(None));
        assert_eq!(parse_control(r#"{"id":"abc","action":"seed-time","seedTime":"1 week"}"#).unwrap().seed_time_ms, Err(()));
        for bad in [r#"{"id":"abc"}"#, r#"{"action":"pause"}"#, r#"{"id":"  ","action":"pause"}"#, "pause abc", ""] {
            assert!(parse_control(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn network_patch() {
        assert_eq!(
            parse_network_patch(r#"{"interface":"wg0","peerPort":51413,"dhtPort":null}"#),
            Some(NetworkPatch { interface: Some(Some("wg0".into())), peer_port: Some(Some(51413)), dht_port: Some(None) })
        );
        assert_eq!(parse_network_patch(r#"{"interface":null}"#), Some(NetworkPatch { interface: Some(None), ..Default::default() }));
        assert_eq!(parse_network_patch(r#"{"peerPort":51413,"other":1}"#), Some(NetworkPatch { peer_port: Some(Some(51413)), ..Default::default() }));
        for bad in ["{}", "[]", "nope", r#"{"peerPort":0}"#, r#"{"peerPort":"51413"}"#, r#"{"dhtPort":70000}"#, r#"{"interface":""}"#, r#"{"interface":"fd00::2"}"#] {
            assert!(parse_network_patch(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn router() {
        let f = Fake { known: vec!["k".into()], ..Default::default() };
        block(async {
            let (s, b) = handle_api(&f, Some("tok"), "GET", "/health", None, "").await;
            assert_eq!((s, b["ok"].clone()), (200, json!(true)));
            assert_eq!(handle_api(&f, Some("tok"), "POST", "/add", None, HASH).await.0, 401);
            assert_eq!(handle_api(&f, Some("tok"), "GET", "/network", None, "").await.0, 401);
            let (s, b) = handle_api(&f, None, "POST", "/add", None, r#"{"magnet":"m","seedTime":"2h"}"#).await;
            assert_eq!((s, b["outcome"].clone()), (200, json!("added")));
            assert_eq!(handle_api(&f, None, "POST", "/add", None, r#"{"magnet":"m","seedTime":"x"}"#).await, err(400, "invalid seedTime"));
            assert_eq!(handle_api(&f, None, "POST", "/add", None, "{}").await, err(400, "missing magnet, info hash, torrent link or .torrent"));
            let (s, b) = handle_api(&f, None, "GET", "/downloads", None, "").await;
            assert_eq!((s, b["downloads"].clone(), b["seeds"].clone()), (200, json!([]), json!([])));
            assert_eq!(handle_api(&f, None, "GET", "/nope", None, "").await.0, 404);
            assert_eq!(handle_api(&f, None, "POST", "/control", None, "x").await.0, 400);
            let (s, b) = handle_api(&f, None, "POST", "/control", None, r#"{"id":"k","action":"nope"}"#).await;
            assert_eq!(s, 400);
            assert!(b["error"].as_str().unwrap().contains("unknown action"));
            assert_eq!(handle_api(&f, None, "POST", "/control", None, r#"{"id":"z","action":"pause"}"#).await.0, 404);
            let (s, b) = handle_api(&f, None, "POST", "/control", None, r#"{"id":"k","action":"pause"}"#).await;
            assert_eq!((s, b["action"].clone()), (200, json!("pause")));
            assert_eq!(handle_api(&f, None, "POST", "/control", None, r#"{"id":"k","action":"seed-time","seedTime":"bad"}"#).await.0, 400);
            assert_eq!(handle_api(&f, None, "POST", "/control", None, r#"{"id":"k","action":"delete"}"#).await.0, 200);
            assert_eq!(handle_api(&f, None, "POST", "/network", None, "{}").await.0, 400);
            let (s, b) = handle_api(&f, None, "POST", "/network", None, r#"{"peerPort":51414,"interface":null}"#).await;
            assert_eq!((s, b["ok"].clone(), b["listenPort"].clone()), (200, json!(true), json!(51413)));
        });
        let calls = f.calls.lock().clone();
        assert!(calls.contains(&"add m Some(7200000) None".to_string()));
        assert!(calls.contains(&"pause k".to_string()));
        assert!(calls.contains(&"remove k true".to_string()));
    }

    #[test]
    fn downloads_payload_reports_own_limits() {
        let seed = |id: &str| SeedItem {
            id: id.into(), name: id.into(), source: None, magnet: String::new(), dir: "/d".into(), size_bytes: 1,
            status: SeedStatus::Seeding, upload_speed: 0, uploaded: 0, peers: 0, tracker_error: None,
        };
        let hist = |id: &str, ms: Option<u64>| HistoryItem {
            id: id.into(), name: id.into(), source: None, magnet: String::new(), dir: "/d".into(), size_bytes: 1,
            files: None, completed_at: 1000, seed_time_ms: ms, private: None,
        };
        let f = Fake {
            seeds: vec![seed("own"), seed("forever"), seed("plain")],
            history: vec![hist("own", Some(3_600_000)), hist("forever", Some(0)), hist("plain", None)],
            ..Default::default()
        };
        let v = status_payload(&f);
        assert_eq!(v["seeds"][0]["seedUntil"], json!(1000 + 3_600_000));
        assert_eq!(v["seeds"][1]["seedUntil"], Value::Null);
        assert!(v["seeds"][2].get("seedTimeMs").is_none());
    }
}
