//! `torust mcp` (and `torust-gui mcp`): an MCP server on stdio, so AI agents
//! (Claude, Cursor, Codex...) can search, add, watch and control downloads.
//!
//! JSON-RPC 2.0, one message per line, MCP 2025-06-18 (older versions a
//! client asks for are answered in kind). stdout carries protocol messages
//! only; anything else goes to stderr.
//!
//! Search runs here, with torust's own sources. Everything else goes to the
//! running torust over its local control API (`daemon::agent`): downloads
//! belong to the app (or a `torust serve` daemon) and keep going after the
//! agent's session ends. The app enforces its AI agents switches; search
//! reads the same saved switches.
pub mod connect;

use crate::config::agents::{AgentPermissions, Permission};
use crate::sources::SourceReport;
use crate::types::TorrentResult;
use crate::util::format::{format_bytes, format_bytes_per_sec, format_eta_short};
use serde_json::{json, Map, Value};
use std::time::Duration;

/// Newest first; the first is what we speak when a client asks for another.
pub const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Per source, like the desktop app's search.
pub const SEARCH_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_LIST: usize = 200;

/// What the tools need from the outside world (the real one is
/// `connect::Live`; tests use a fake).
#[allow(async_fn_in_trait)]
pub trait Host: Send + Sync {
    /// One call to the running torust's control API: (HTTP status, JSON).
    /// Err = torust can't be reached (a message for the user).
    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value), String>;
    /// Search torrent sources: `source` is a source id or category; None = all.
    async fn search(&self, query: &str, source: Option<&str>) -> Result<(Vec<TorrentResult>, Vec<SourceReport>), String>;
    /// The saved AI agents switches (search runs here, not in the app).
    fn permissions(&self) -> AgentPermissions;
}

pub struct Server<H: Host> {
    host: H,
}

fn rpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } })
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// A tool's answer: a one-line summary, the data as JSON text (for clients
/// that only read text), and the same data as structured content.
fn tool_ok(summary: String, data: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": summary }, { "type": "text", "text": data.to_string() }],
        "structuredContent": data,
        "isError": false,
    })
}

fn tool_err(msg: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": msg.into() }], "isError": true })
}

const ID_DESC: &str = "Download id from list_downloads or add_download";

/// tools/list.
pub fn tools() -> Value {
    let id_only = json!({
        "type": "object",
        "properties": { "id": { "type": "string", "description": ID_DESC } },
        "required": ["id"],
    });
    json!([
        {
            "name": "search_torrents",
            "title": "Search torrents",
            "description": "Search the torrent search sources set up in torust (the user's own indexers; there may be none, and the tool then says how to add some). Returns name, size, seeders, leechers, source and a magnet (or a .torrent link) for each result, best first. Pass a result's magnet or link to add_download.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "What to look for, e.g. a title and year" },
                    "source": { "type": "string", "description": "Only this category (movies, tv, anime, games) or source id (custom:<name>, ...). Omit for all" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Most results to return (default 20)" },
                },
                "required": ["query"],
            },
            "annotations": { "title": "Search torrents", "readOnlyHint": true, "openWorldHint": true },
        },
        {
            "name": "add_download",
            "title": "Add a download",
            "description": "Start a download in torust: a magnet link, an info hash, a .torrent URL, or any http(s) link (a direct download). It keeps going in torust after this conversation ends. Returns its id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "link": { "type": "string", "description": "Magnet link, info hash, http(s) .torrent URL, or http(s) file URL" },
                    "folder": { "type": "string", "description": "Absolute folder to save into. Omit for torust's download folder" },
                    "kind": { "type": "string", "enum": ["torrent", "direct"], "description": "Only for http(s) links: torrent = the link serves a .torrent file (e.g. a search result's link), direct = download the file itself. Omit to decide by the link (.torrent paths are torrents)" },
                },
                "required": ["link"],
            },
            "annotations": { "title": "Add a download", "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": true },
        },
        {
            "name": "list_downloads",
            "title": "List downloads",
            "description": "Torrents and direct downloads in torust with id, name, status, percent, download/upload speed (bytes/s), eta (seconds), peers (connections for direct downloads) and size (bytes).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": {
                        "type": "string",
                        "enum": ["all", "active", "queued", "paused", "failed", "seeding", "finished"],
                        "description": "Only these. active = downloading right now. Default all",
                    },
                },
            },
            "annotations": { "title": "List downloads", "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "download_details",
            "title": "Download details",
            "description": "One download in full: everything list_downloads shows plus each file's progress (percent, skipped files marked), trackers, its own speed limits, the magnet or URL.",
            "inputSchema": id_only,
            "annotations": { "title": "Download details", "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "pause",
            "title": "Pause a download",
            "description": "Pause a download (a finished torrent stops seeding).",
            "inputSchema": id_only,
            "annotations": { "title": "Pause a download", "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "resume",
            "title": "Resume a download",
            "description": "Resume a paused download (a finished torrent seeds again).",
            "inputSchema": id_only,
            "annotations": { "title": "Resume a download", "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "remove",
            "title": "Remove a download",
            "description": "Remove a download from torust. The downloaded files stay on disk unless delete_files is true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": ID_DESC },
                    "delete_files": { "type": "boolean", "description": "Also delete the downloaded files. Default false" },
                },
                "required": ["id"],
            },
            "annotations": { "title": "Remove a download", "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "set_speed_limit",
            "title": "Set speed limits",
            "description": "Cap download and/or upload speed: for one torrent (id), or torust's torrent limits (omit id). Rates like \"2MB\" or \"500KB\" per second, or plain bytes per second; \"0\" or \"off\" = unlimited. A side left out keeps its value; with neither, returns the current limits.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "A torrent's id. Omit for the global torrent limits" },
                    "down": { "type": "string", "description": "Download cap, e.g. \"2MB\", \"500KB\", \"1048576\", or \"off\"" },
                    "up": { "type": "string", "description": "Upload cap, e.g. \"1MB\", or \"off\"" },
                },
            },
            "annotations": { "title": "Set speed limits", "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
    ])
}

const INSTRUCTIONS: &str = "torust is the torrent and download manager on this computer. search_torrents finds torrents; add_download starts one from a result's magnet (or link), or any http(s) file link; list_downloads and download_details show progress. Downloads run in the torust app and keep going after this conversation. If a tool says a switch is turned off, tell the user where to turn it on.";

fn arg_str<'a>(a: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn need_str<'a>(a: &'a Map<String, Value>, k: &str) -> Result<&'a str, Value> {
    arg_str(a, k).ok_or_else(|| tool_err(format!("{k} is required (a non-empty string)")))
}

/// A speed argument: strings as given, numbers as bytes/s.
fn rate_arg(a: &Map<String, Value>, k: &str) -> Result<Option<Value>, Value> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(v @ (Value::String(_) | Value::Number(_))) => Ok(Some(v.clone())),
        Some(_) => Err(tool_err(format!("{k} must be a rate like \"2MB\", bytes per second, or \"off\""))),
    }
}

fn pct_text(v: &Value) -> String {
    match v.as_f64() {
        Some(p) => format!("{p}%"),
        None => "?%".into(),
    }
}

fn speed_text(v: &Value) -> Option<String> {
    v.as_u64().filter(|n| *n > 0).map(format_bytes_per_sec)
}

/// "Name: downloading 45.7% at 2.0 MB/s, 30s left (id …)".
fn entry_line(e: &Value) -> String {
    let mut s = format!("{}: {} {}", e["name"].as_str().unwrap_or("?"), e["status"].as_str().unwrap_or("?"), pct_text(&e["percent"]));
    if let Some(d) = speed_text(&e["downSpeed"]) {
        s.push_str(&format!(" at {d}"));
    }
    if let Some(u) = speed_text(&e["upSpeed"]) {
        s.push_str(&format!(", up {u}"));
    }
    let eta = format_eta_short(e["eta"].as_u64());
    if !eta.is_empty() && e["status"] == json!("downloading") {
        s.push_str(&format!(", {eta} left"));
    }
    if let Some(err) = e["error"].as_str() {
        s.push_str(&format!(" ({err})"));
    }
    s.push_str(&format!(" [id {}]", e["id"].as_str().unwrap_or("?")));
    s
}

fn status_matches(filter: &str, status: &str) -> bool {
    match filter {
        "all" => true,
        "active" | "downloading" => status == "downloading",
        f => f == status,
    }
}

impl<H: Host> Server<H> {
    pub fn new(host: H) -> Self {
        Self { host }
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    /// One line from the client -> the line to answer with (None for
    /// notifications and responses).
    pub async fn handle_line(&self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => return Some(rpc_error(Value::Null, -32700, format!("parse error: {e}")).to_string()),
        };
        self.handle(msg).await.map(|v| v.to_string())
    }

    pub async fn handle(&self, msg: Value) -> Option<Value> {
        let Value::Object(m) = msg else {
            return Some(rpc_error(Value::Null, -32600, "expected one JSON-RPC object (batches are not supported)"));
        };
        let id = m.get("id").cloned();
        let Some(method) = m.get("method").and_then(Value::as_str) else {
            // a response to something we never send, or junk
            return id.filter(|_| !m.contains_key("result") && !m.contains_key("error")).map(|id| rpc_error(id, -32600, "missing method"));
        };
        // notifications (initialized, cancelled, ...) get no answer
        let id = id?;
        let params = m.get("params").cloned().unwrap_or(Value::Null);
        Some(match method {
            "initialize" => {
                let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
                let version = PROTOCOL_VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(PROTOCOL_VERSIONS[0]);
                rpc_ok(
                    id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": { "name": "torust", "title": "torust", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": INSTRUCTIONS,
                    }),
                )
            }
            "ping" => rpc_ok(id, json!({})),
            "tools/list" => rpc_ok(id, json!({ "tools": tools() })),
            "tools/call" => {
                let Some(name) = params.get("name").and_then(Value::as_str) else {
                    return Some(rpc_error(id, -32602, "missing tool name"));
                };
                let args = match params.get("arguments") {
                    None | Some(Value::Null) => Map::new(),
                    Some(Value::Object(a)) => a.clone(),
                    Some(_) => return Some(rpc_error(id, -32602, "arguments must be an object")),
                };
                match self.call_tool(name, &args).await {
                    Some(r) => rpc_ok(id, r),
                    None => rpc_error(id, -32602, format!("Unknown tool: {name}")),
                }
            }
            "resources/list" => rpc_ok(id, json!({ "resources": [] })),
            "prompts/list" => rpc_ok(id, json!({ "prompts": [] })),
            other => rpc_error(id, -32601, format!("method not found: {other}")),
        })
    }

    /// A tool call's result (errors included as isError results), or None
    /// for an unknown tool.
    pub async fn call_tool(&self, name: &str, a: &Map<String, Value>) -> Option<Value> {
        let r = match name {
            "search_torrents" => self.search(a).await,
            "add_download" => self.add(a).await,
            "list_downloads" => self.list(a).await,
            "download_details" => self.details(a).await,
            "pause" | "resume" => self.control(a, name, false).await,
            "remove" => {
                let del = match a.get("delete_files") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => return Some(tool_err("delete_files must be true or false")),
                };
                self.control(a, "remove", del).await
            }
            "set_speed_limit" => self.limits(a).await,
            _ => return None,
        };
        Some(r.unwrap_or_else(|e| e))
    }

    /// The API, with its errors turned into tool errors.
    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Value> {
        match self.host.api(method, path, body).await {
            Err(e) => Err(tool_err(e)),
            Ok((200, v)) => Ok(v),
            Ok((401, _)) => Err(tool_err(
                "torust refused the request (wrong access token). For a torust serve daemon, set TORUST_API_TOKEN to its token.",
            )),
            Ok((s, v)) => Err(tool_err(v["error"].as_str().map(String::from).unwrap_or_else(|| format!("torust answered HTTP {s}")))),
        }
    }

    async fn search(&self, a: &Map<String, Value>) -> Result<Value, Value> {
        if let Some(why) = self.host.permissions().refusal(Permission::Search) {
            return Err(tool_err(why));
        }
        let query = need_str(a, "query")?;
        let limit = match a.get("limit") {
            None | Some(Value::Null) => 20,
            Some(v) => match v.as_f64() {
                Some(n) if (1.0..=100.0).contains(&n) && n.fract() == 0.0 => n as usize,
                _ => return Err(tool_err("limit is a whole number from 1 to 100")),
            },
        };
        let source = arg_str(a, "source").filter(|s| !s.eq_ignore_ascii_case("all"));
        let (results, reports) = self.host.search(query, source).await.map_err(tool_err)?;
        let total = results.len();
        let rows: Vec<Value> = results
            .iter()
            .take(limit)
            .map(|r| {
                let mut o = json!({
                    "name": r.name, "size": r.size_bytes, "sizeText": format_bytes(r.size_bytes),
                    "seeders": r.seeders, "leechers": r.leechers, "source": r.source,
                });
                if !r.magnet.is_empty() {
                    o["magnet"] = json!(r.magnet);
                }
                if let Some(l) = r.link.as_ref().filter(|_| r.magnet.is_empty()) {
                    o["link"] = json!(l);
                    o["addWith"] = json!({ "link": l, "kind": "torrent" });
                }
                if !r.info_hash.is_empty() {
                    o["infoHash"] = json!(r.info_hash);
                }
                if let Some(t) = r.added {
                    o["added"] = json!(t);
                }
                o
            })
            .collect();
        let failed: Vec<Value> = reports.iter().filter(|r| r.code != "ok").map(|r| json!({ "source": r.id, "error": r.error })).collect();
        let mut summary = if total == 0 {
            format!("No results for \"{query}\".")
        } else {
            format!("{total} results for \"{query}\", showing {}.", rows.len())
        };
        for r in results.iter().take(limit.min(5)) {
            summary.push_str(&format!("\n- {} ({}, {} seeders, {})", r.name, format_bytes(r.size_bytes), r.seeders, r.source));
        }
        if !failed.is_empty() {
            summary.push_str(&format!("\n{} source(s) did not answer.", failed.len()));
        }
        Ok(tool_ok(summary, json!({ "query": query, "count": total, "results": rows, "failedSources": failed })))
    }

    async fn add(&self, a: &Map<String, Value>) -> Result<Value, Value> {
        let link = need_str(a, "link")?;
        let mut body = json!({ "link": link });
        if let Some(f) = arg_str(a, "folder") {
            body["folder"] = json!(f);
        }
        match arg_str(a, "kind") {
            None => {}
            Some(k @ ("torrent" | "direct")) => body["kind"] = json!(k),
            Some(_) => return Err(tool_err("kind is \"torrent\" or \"direct\"")),
        }
        let v = self.api("POST", "/agent/add", Some(body)).await?;
        let name = v["download"]["name"].as_str().unwrap_or("the download").to_string();
        let id = v["id"].as_str().unwrap_or("?");
        let summary = if v["outcome"] == json!("duplicate") {
            format!("Already in torust: {name} [id {id}]")
        } else {
            format!("Added {name} ({}) [id {id}]", if v["kind"] == json!("direct") { "direct download" } else { "torrent" })
        };
        Ok(tool_ok(summary, v))
    }

    async fn list(&self, a: &Map<String, Value>) -> Result<Value, Value> {
        let filter = arg_str(a, "status").unwrap_or("all");
        if !["all", "active", "downloading", "queued", "paused", "failed", "seeding", "finished"].contains(&filter) {
            return Err(tool_err("status is one of all, active, queued, paused, failed, seeding, finished"));
        }
        let v = self.api("GET", "/agent/downloads", None).await?;
        let all = v["downloads"].as_array().cloned().unwrap_or_default();
        let picked: Vec<Value> = all.into_iter().filter(|e| status_matches(filter, e["status"].as_str().unwrap_or(""))).collect();
        let count = picked.len();
        let shown: Vec<Value> = picked.into_iter().take(MAX_LIST).collect();
        let mut summary = match (count, filter) {
            (0, "all") => "No downloads in torust.".to_string(),
            (0, f) => format!("No {f} downloads."),
            (n, "all") => format!("{n} download(s):"),
            (n, f) => format!("{n} {f} download(s):"),
        };
        for e in shown.iter().take(30) {
            summary.push_str(&format!("\n- {}", entry_line(e)));
        }
        if count > 30 {
            summary.push_str(&format!("\n… and {} more in the data", count - 30));
        }
        Ok(tool_ok(summary, json!({ "status": filter, "count": count, "downloads": shown })))
    }

    async fn details(&self, a: &Map<String, Value>) -> Result<Value, Value> {
        let id = need_str(a, "id")?;
        let v = self.api("GET", &format!("/agent/downloads/{}", urlencoding::encode(id)), None).await?;
        let mut summary = entry_line(&v);
        if let Some(files) = v["fileList"].as_array() {
            let total = v["filesTotal"].as_u64().unwrap_or(files.len() as u64);
            summary.push_str(&format!("\n{total} file(s):"));
            for f in files.iter().take(15) {
                let skip = if f["selected"] == json!(false) { " (skipped)" } else { "" };
                summary.push_str(&format!("\n- {} {}{skip}", f["path"].as_str().unwrap_or("?"), pct_text(&f["percent"])));
            }
            if total > 15 {
                summary.push_str(&format!("\n… {} more", total - 15));
            }
        } else if v["kind"] == json!("torrent") {
            summary.push_str("\nFile list not known yet (still fetching the torrent's metadata).");
        }
        Ok(tool_ok(summary, v))
    }

    async fn control(&self, a: &Map<String, Value>, action: &str, delete_files: bool) -> Result<Value, Value> {
        let id = need_str(a, "id")?;
        let v = self.api("POST", "/agent/control", Some(json!({ "id": id, "action": action, "deleteFiles": delete_files }))).await?;
        let name = v["name"].as_str().unwrap_or(id);
        let summary = match action {
            "remove" if delete_files => format!("Removed {name} and deleted its files."),
            "remove" => format!("Removed {name} from torust (its files stay on disk)."),
            _ => format!("{name} is now {}.", v["status"].as_str().unwrap_or("updated")),
        };
        Ok(tool_ok(summary, v))
    }

    async fn limits(&self, a: &Map<String, Value>) -> Result<Value, Value> {
        let mut body = json!({});
        if let Some(id) = arg_str(a, "id") {
            body["id"] = json!(id);
        }
        for k in ["down", "up"] {
            if let Some(r) = rate_arg(a, k)? {
                body[k] = r;
            }
        }
        let v = self.api("POST", "/agent/limits", Some(body)).await?;
        let whose = match v["id"].as_str() {
            Some(id) => format!("Torrent {id}"),
            None => "torust's torrent limits".to_string(),
        };
        Ok(tool_ok(format!("{whose}: {}", v["text"].as_str().unwrap_or("")), v))
    }
}

/// Serve MCP on stdin/stdout until stdin closes. Returns the exit code.
pub async fn serve_stdio() -> i32 {
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let server = Arc::new(Server::new(connect::Live::new()));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    // One writer: whole lines, never interleaved.
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(line) = rx.recv().await {
            if out.write_all(line.as_bytes()).await.is_err() || out.write_all(b"\n").await.is_err() || out.flush().await.is_err() {
                return;
            }
        }
    });
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        match lines.next_line().await {
            Ok(Some(line)) if line.trim().is_empty() => continue,
            Ok(Some(line)) => {
                // Each request on its own: a slow search never holds up a ping.
                let (s, tx) = (server.clone(), tx.clone());
                tasks.spawn(async move {
                    if let Some(r) = s.handle_line(&line).await {
                        let _ = tx.send(r);
                    }
                });
            }
            Ok(None) => break,
            Err(e) => {
                eprintln!("torust mcp: reading stdin: {e}");
                break;
            }
        }
    }
    // Answer what is in flight, briefly.
    let _ = tokio::time::timeout(Duration::from_secs(5), async { while tasks.join_next().await.is_some() {} }).await;
    drop(tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    0
}

/// `torust-gui mcp`: the same server, with its own runtime.
pub fn run_stdio_blocking() -> i32 {
    match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt.block_on(serve_stdio()),
        Err(e) => {
            eprintln!("torust mcp: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests;
