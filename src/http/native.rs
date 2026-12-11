//! `torust native-host`: the browser extension's native messaging host.
//!
//! Wire format (Chrome and Firefox): a 4-byte native-endian length, then
//! that many bytes of UTF-8 JSON, both ways. Requests:
//!   {"v":1,"type":"ping"}
//!   {"v":1,"type":"download","id":"<client id>","url":"https://...","filename":..,
//!    "referrer":..,"user_agent":..,"cookies":"k=v; k2=v2","size":..,"mime":..,
//!    "source":"chrome","private":false}
//!   {"v":1,"type":"withdraw","id":"<client id>"}
//!   {"v":1,"type":"download_many","items":[<download fields>, ...]}
//! Replies: {"ok":true,"id":".."} / {"ok":true,"version":"0.1.0","app_running":b}
//! / {"ok":true,"withdrawn":b} / {"ok":true,"results":[<download reply>, ...]}
//! (one per item, in order) / {"ok":false,"error":".."}.
//! "download_many" takes a whole selection in one host start; hosts older
//! than it answer "unknown message type", and the browser sends one by one.
//! A valid download goes into the inbox (inbox::push); when no app is
//! draining it, the desktop app is started if installed. "ok":true means an
//! app is draining the inbox; otherwise the request is taken back and the
//! reply is ok:false, so the browser keeps its own download. "withdraw"
//! takes back a request no app has claimed yet (after a browser timeout);
//! withdrawn:false means an app already has it. Nothing from the request is
//! ever executed.
use super::{inbox, DownloadRequest, MAX_URL_LEN};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;

/// Biggest message accepted from the browser.
pub const MAX_IN: usize = 1024 * 1024;
/// Chrome's cap on host-to-browser messages.
pub const MAX_OUT: usize = 1024 * 1024;
/// How long a download waits for a just-started app to show up.
pub const LAUNCH_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
const MAX_COOKIES: usize = 16 * 1024;
/// Most downloads in one "download_many".
pub const MAX_BATCH: usize = 500;
const NOT_RUNNING: &str = "torust is not running and could not be started";
const MAX_FIELD: usize = 4 * 1024;

/// One message, or None at a clean end of input.
pub fn read_frame(r: &mut impl Read) -> std::io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_ne_bytes(len) as usize;
    if n > MAX_IN {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("message of {n} bytes is too big")));
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf)?;
    Ok(Some(buf))
}

pub fn write_frame(w: &mut impl Write, body: &[u8]) -> std::io::Result<()> {
    if body.len() > MAX_OUT {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "reply too big"));
    }
    w.write_all(&(body.len() as u32).to_ne_bytes())?;
    w.write_all(body)?;
    w.flush()
}

fn err(msg: impl Into<String>) -> Value {
    json!({"ok": false, "error": msg.into()})
}

fn opt_str(v: &Value, k: &str, max: usize) -> Result<Option<String>, String> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.len() <= max => Ok(Some(s.clone()).filter(|s| !s.is_empty())),
        Some(Value::String(_)) => Err(format!("{k} is too long")),
        Some(_) => Err(format!("{k} must be a string")),
    }
}

/// Check a "download" message and turn it into a request.
pub fn parse_download(v: &Value) -> Result<DownloadRequest, String> {
    let url = match v.get("url") {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => return Err("missing url".into()),
    };
    if url.len() > MAX_URL_LEN {
        return Err("url longer than 8 KB".into());
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("magnet:") {
        return parse_magnet(v, url);
    }
    for bad in ["file:", "javascript:", "data:", "blob:", "about:", "chrome:", "vbscript:"] {
        if lower.starts_with(bad) {
            return Err(format!("{bad} links are not downloadable"));
        }
    }
    super::validate_url(&url).map_err(|e| e.to_string())?;
    let referrer = opt_str(v, "referrer", MAX_URL_LEN)?.filter(|r| super::validate_url(r).is_ok());
    let size = match v.get("size") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => n.as_u64(),
        Some(_) => return Err("size must be a number".into()),
    };
    let source = opt_str(v, "source", 32)?;
    if let Some(s) = &source {
        if !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err("invalid source".into());
        }
    }
    let cookies = opt_str(v, "cookies", MAX_COOKIES)?;
    if cookies.as_deref().is_some_and(|c| c.chars().any(|ch| ch.is_control())) {
        return Err("invalid cookies".into());
    }
    // The browser's own id lets it withdraw the request after a timeout.
    let id = opt_str(v, "id", 64)?.filter(|i| i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    let private = match v.get("private") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("private must be a boolean".into()),
    };
    Ok(DownloadRequest {
        id: Some(id.unwrap_or_else(super::new_id)),
        private,
        url,
        filename: opt_str(v, "filename", MAX_FIELD)?.map(|f| super::names::sanitize_filename(&f)),
        referrer,
        user_agent: opt_str(v, "user_agent", 1024)?.filter(|u| !u.chars().any(|c| c.is_control())),
        cookies,
        size,
        mime: opt_str(v, "mime", 256)?,
        source,
        // The browser never picks the folder, the connections or a hash.
        dir: None,
        connections: None,
        sha256: None,
    })
}

/// A magnet from the extension: checked here, then handed to the app's
/// torrent side through the inbox (`HttpManager::watch_inbox_with`), where it
/// waits for the user to pick files. Only id, source and private are kept.
fn parse_magnet(v: &Value, url: String) -> Result<DownloadRequest, String> {
    if crate::sources::magnet::parse_input(&url).is_none() {
        return Err("this magnet link has no valid info hash".into());
    }
    let source = opt_str(v, "source", 32)?.filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    let id = opt_str(v, "id", 64)?.filter(|i| i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    let private = matches!(v.get("private"), Some(Value::Bool(true)));
    Ok(DownloadRequest { id: Some(id.unwrap_or_else(super::new_id)), private, source, ..DownloadRequest::new(url) })
}

/// A request that is a magnet (goes to the torrent engine, not the HTTP queue).
pub fn is_magnet(url: &str) -> bool {
    url.trim_start().get(..7).is_some_and(|p| p.eq_ignore_ascii_case("magnet:"))
}

/// Handle one message. `inbox_dir` is where downloads go; `launch` is called
/// when no app is draining the inbox.
pub fn handle_message(body: &[u8], inbox_dir: &Path, launch: &dyn Fn() -> bool) -> Value {
    handle_message_wait(body, inbox_dir, launch, LAUNCH_WAIT)
}

pub fn handle_message_wait(body: &[u8], inbox_dir: &Path, launch: &dyn Fn() -> bool, wait: std::time::Duration) -> Value {
    let v: Value = match serde_json::from_slice(body) {
        Ok(v @ Value::Object(_)) => v,
        _ => return err("message is not a JSON object"),
    };
    if let Some(ver) = v.get("v") {
        if ver.as_u64() != Some(1) {
            return err("unsupported protocol version");
        }
    }
    match v.get("type").and_then(Value::as_str) {
        Some("ping") => json!({"ok": true, "version": env!("CARGO_PKG_VERSION"), "app_running": inbox::app_running_in(inbox_dir)}),
        Some("download") => {
            let (id, file) = match queue(&v, inbox_dir) {
                Ok(x) => x,
                Err(e) => return err(e),
            };
            // Nobody will fetch it: take it back so the browser keeps its
            // own download. A failed delete means an app claimed it.
            if !app_up(inbox_dir, launch, wait) && std::fs::remove_file(&file).is_ok() {
                return err(NOT_RUNNING);
            }
            json!({"ok": true, "id": id})
        }
        Some("download_many") => {
            let Some(items) = v.get("items").and_then(Value::as_array) else { return err("missing items") };
            if items.len() > MAX_BATCH {
                return err(format!("more than {MAX_BATCH} downloads at once"));
            }
            let mut results = Vec::with_capacity(items.len());
            let mut queued = Vec::new();
            for it in items {
                match queue(it, inbox_dir) {
                    Ok((id, file)) => {
                        queued.push((results.len(), file));
                        results.push(json!({"ok": true, "id": id}));
                    }
                    Err(e) => results.push(err(e)),
                }
            }
            if !queued.is_empty() && !app_up(inbox_dir, launch, wait) {
                for (i, file) in queued {
                    if std::fs::remove_file(&file).is_ok() {
                        results[i] = err(NOT_RUNNING);
                    }
                }
            }
            json!({"ok": true, "results": results})
        }
        Some("withdraw") => match v.get("id").and_then(Value::as_str) {
            Some(id) => json!({"ok": true, "withdrawn": inbox::withdraw_in(inbox_dir, id)}),
            None => err("missing id"),
        },
        Some(t) => err(format!("unknown message type '{t}'")),
        None => err("missing type"),
    }
}

/// Check one download message and put it in the inbox: (id, inbox file).
fn queue(v: &Value, inbox_dir: &Path) -> Result<(String, std::path::PathBuf), String> {
    let req = parse_download(v)?;
    let id = req.id.clone().unwrap_or_default();
    let file = inbox::push_in(inbox_dir, &req).map_err(|e| format!("could not queue the download: {e}"))?;
    Ok((id, file))
}

/// Is an app draining the inbox? If not, start one and wait up to `wait`.
fn app_up(inbox_dir: &Path, launch: &dyn Fn() -> bool, wait: std::time::Duration) -> bool {
    if inbox::app_running_in(inbox_dir) {
        return true;
    }
    let t0 = std::time::Instant::now();
    if launch() {
        while !inbox::app_running_in(inbox_dir) && t0.elapsed() < wait {
            // Short: every step here delays a cold-start hand-off.
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }
    inbox::app_running_in(inbox_dir)
}

/// True when `args` (without argv[0]) are how a browser starts a native
/// host: Chrome passes its caller origin (`chrome-extension://<id>/`, and
/// `--parent-window=` on Windows), Firefox the manifest path and the
/// extension id. Lets a manifest point straight at the exe.
pub fn is_host_args(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        Some("native-host") => true,
        Some(a) if a.starts_with("chrome-extension://") => true,
        Some(a) => a.to_ascii_lowercase().ends_with(".json") && args.get(1).is_some_and(|id| id == super::FIREFOX_EXTENSION_ID),
        None => false,
    }
}

/// Start the desktop app, if installed, with no arguments.
pub fn launch_app() -> bool {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "macos")]
    {
        let home = crate::config::home();
        for app in [std::path::PathBuf::from("/Applications/torust.app"), home.join("Applications/torust.app")] {
            if app.exists() {
                return Command::new("/usr/bin/open")
                    .arg("-g")
                    .arg(&app)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .is_ok();
            }
        }
    }
    let exe = if cfg!(windows) { "torust-gui.exe" } else { "torust-gui" };
    let Some(path) = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join(exe))
        .find(|p| p.is_file())
    else {
        return false;
    };
    Command::new(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok()
}

/// The stdio loop. Extra arguments (Chrome's origin, Firefox's manifest
/// path and extension id) are accepted and ignored. Returns the exit code.
pub fn run_host() -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    let dir = inbox::dir();
    loop {
        let body = match read_frame(&mut input) {
            Ok(Some(b)) => b,
            Ok(None) => return 0,
            Err(e) => {
                let reply = err(e.to_string());
                let _ = write_frame(&mut output, reply.to_string().as_bytes());
                return 1;
            }
        };
        let reply = handle_message(&body, &dir, &launch_app);
        if write_frame(&mut output, reply.to_string().as_bytes()).is_err() {
            return 1;
        }
    }
}
