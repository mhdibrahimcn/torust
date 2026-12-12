//! The JSON-RPC and tool layer against the real router (`handle_api`) over
//! a fake backend.
use super::*;
use crate::daemon::agent::tests::{http_item, item, Fake};
use crate::daemon::serve::handle_api;
use crate::types::DownloadStatus;
use parking_lot::Mutex;

struct Mock {
    fake: Fake,
    /// Answer every API call with this instead (torust not running).
    down: Option<String>,
    searched: Mutex<Vec<(String, Option<String>)>>,
}

impl Host for Mock {
    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value), String> {
        if let Some(e) = &self.down {
            return Err(e.clone());
        }
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        Ok(handle_api(&self.fake, Some("t"), method, path, Some("Bearer t"), &body).await)
    }
    async fn search(&self, query: &str, source: Option<&str>) -> Result<(Vec<TorrentResult>, Vec<SourceReport>), String> {
        self.searched.lock().push((query.into(), source.map(String::from)));
        let r = |name: &str, seeders: u32| TorrentResult {
            info_hash: "abcdef0123456789abcdef0123456789abcdef01".into(),
            name: name.into(),
            size_bytes: 2 << 30,
            seeders,
            leechers: 3,
            source: "yts".into(),
            magnet: format!("magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01&dn={name}"),
            ..Default::default()
        };
        let link_only = TorrentResult { info_hash: String::new(), magnet: String::new(), link: Some("https://idx.example/get?id=9".into()), ..r("Linked", 1) };
        let reports = vec![SourceReport { id: "eztv".into(), label: "EZTV".into(), code: "timeout".into(), error: Some("timed out".into()), count: 0, ms: 15000 }];
        Ok((vec![r("Big Buck Bunny 2008", 120), r("Sintel 2010", 80), link_only], reports))
    }
    fn permissions(&self) -> AgentPermissions {
        self.fake.perms
    }
}

fn server() -> Server<Mock> {
    let fake = Fake {
        items: vec![item("t1", DownloadStatus::Downloading), item("t2", DownloadStatus::Paused)],
        http: Mutex::new(vec![http_item("h1")]),
        ..Default::default()
    };
    Server::new(Mock { fake, down: None, searched: Mutex::new(vec![]) })
}

fn block<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
}

fn rpc(s: &Server<Mock>, msg: Value) -> Value {
    block(s.handle(msg)).expect("an answer")
}

fn tool(s: &Server<Mock>, name: &str, args: Value) -> Value {
    let r = rpc(s, json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": args } }));
    assert_eq!(r["id"], json!(7));
    r["result"].clone()
}

fn text(r: &Value) -> String {
    r["content"][0]["text"].as_str().unwrap_or_default().to_string()
}

#[test]
fn handshake() {
    let s = server();
    let r = rpc(&s, json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } } }));
    assert_eq!(r["result"]["protocolVersion"], json!("2025-03-26"));
    assert_eq!(r["result"]["serverInfo"]["name"], json!("torust"));
    assert!(r["result"]["capabilities"]["tools"].is_object());
    let r = rpc(&s, json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": { "protocolVersion": "2099-01-01" } }));
    assert_eq!(r["result"]["protocolVersion"], json!("2025-06-18"));
    // notifications get no answer
    assert_eq!(block(s.handle(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))), None);
    assert_eq!(rpc(&s, json!({ "jsonrpc": "2.0", "id": "p", "method": "ping" }))["result"], json!({}));
    assert_eq!(rpc(&s, json!({ "jsonrpc": "2.0", "id": 3, "method": "nope" }))["error"]["code"], json!(-32601));
    let bad = block(s.handle_line("{not json")).unwrap();
    assert!(bad.contains("-32700"), "{bad}");
    assert_eq!(rpc(&s, json!([1, 2]))["error"]["code"], json!(-32600));
    let r = rpc(&s, json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "format_disk", "arguments": {} } }));
    assert_eq!(r["error"]["code"], json!(-32602));
}

#[test]
fn tools_list_shape() {
    let s = server();
    let r = rpc(&s, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["search_torrents", "add_download", "list_downloads", "download_details", "pause", "resume", "remove", "set_speed_limit"]);
    for t in tools {
        assert_eq!(t["inputSchema"]["type"], json!("object"), "{t}");
        assert!(t["description"].as_str().unwrap().len() > 20);
        let a = &t["annotations"];
        let read_only = ["search_torrents", "list_downloads", "download_details"].contains(&t["name"].as_str().unwrap());
        assert_eq!(a["readOnlyHint"], json!(read_only), "{t}");
        // every required field is a declared property
        for req in t["inputSchema"]["required"].as_array().into_iter().flatten() {
            assert!(t["inputSchema"]["properties"][req.as_str().unwrap()].is_object(), "{t}");
        }
    }
    assert_eq!(tools[6]["annotations"]["destructiveHint"], json!(true));
}

#[test]
fn search_with_no_sources_explains() {
    let err = match connect::pick_sources(vec![], None) {
        Err(e) => e,
        Ok(_) => panic!("no sources must not search"),
    };
    assert!(err.contains("No search sources") && err.contains("torust help config") && err.contains("builtinIndexers"), "{err}");
    assert!(connect::pick_sources(vec![], Some("movies")).is_err());
    let feeds = crate::sources::custom::parse_indexers(&json!([{"name": "mine", "url": "https://h/rss?q={query}", "categories": ["tv"]}])).sources;
    let all: Vec<std::sync::Arc<dyn crate::sources::Source>> = feeds.into_iter().map(|f| std::sync::Arc::new(f) as _).collect();
    assert_eq!(connect::pick_sources(all.clone(), None).unwrap().len(), 1);
    assert_eq!(connect::pick_sources(all.clone(), Some("tv")).unwrap().len(), 1);
    assert!(connect::pick_sources(all.clone(), Some("movies")).unwrap().is_empty());
    assert_eq!(connect::pick_sources(all.clone(), Some("CUSTOM:MINE")).unwrap()[0].id(), "custom:mine");
    let unknown = connect::pick_sources(all, Some("yts")).err().expect("an unknown id is an error");
    assert!(unknown.contains("custom:mine"), "{unknown}");
}

#[test]
fn search_tool() {
    let s = server();
    let r = tool(&s, "search_torrents", json!({ "query": "big buck bunny", "source": "Movies", "limit": 2 }));
    assert_eq!(r["isError"], json!(false));
    let data = &r["structuredContent"];
    assert_eq!((data["count"].clone(), data["results"].as_array().unwrap().len()), (json!(3), 2));
    assert_eq!(data["results"][0]["seeders"], json!(120));
    assert!(data["results"][0]["magnet"].as_str().unwrap().starts_with("magnet:?"));
    assert_eq!(data["failedSources"][0]["source"], json!("eztv"));
    assert!(text(&r).contains("Big Buck Bunny 2008 (2.00 GB, 120 seeders, yts)"), "{}", text(&r));
    // the summary lists no more than the limit
    assert_eq!(text(&r).lines().filter(|l| l.starts_with("- ")).count(), 2, "{}", text(&r));
    // the JSON is in the text too, for clients that ignore structured content
    assert_eq!(serde_json::from_str::<Value>(r["content"][1]["text"].as_str().unwrap()).unwrap(), *data);
    let r = tool(&s, "search_torrents", json!({ "query": "x" }));
    let linked = &r["structuredContent"]["results"][2];
    assert_eq!(linked["addWith"], json!({ "link": "https://idx.example/get?id=9", "kind": "torrent" }));
    assert!(linked.get("magnet").is_none() && linked.get("infoHash").is_none());
    assert_eq!(s.host().searched.lock()[0], ("big buck bunny".into(), Some("Movies".into())));
    // "all" is no filter
    tool(&s, "search_torrents", json!({ "query": "x", "source": "all" }));
    assert_eq!(s.host().searched.lock()[2].1, None);
    for bad in [json!({}), json!({ "query": "  " }), json!({ "query": "x", "limit": 0 }), json!({ "query": "x", "limit": "lots" }), json!({ "query": "x", "limit": 2.5 })] {
        assert_eq!(tool(&s, "search_torrents", bad.clone())["isError"], json!(true), "{bad}");
    }
}

#[test]
fn add_list_details() {
    let s = server();
    let r = tool(&s, "add_download", json!({ "link": "magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01", "folder": "/media/films" }));
    assert_eq!((r["isError"].clone(), r["structuredContent"]["kind"].clone()), (json!(false), json!("torrent")));
    let r = tool(&s, "add_download", json!({ "link": "https://files.example/a.iso" }));
    assert!(text(&r).starts_with("Added disk 1.iso (direct download) [id h1]"), "{}", text(&r));
    assert_eq!(tool(&s, "add_download", json!({ "link": "https://x.example/a", "kind": "maybe" }))["isError"], json!(true));
    assert_eq!(tool(&s, "add_download", json!({ "link": "gopher://x" }))["isError"], json!(true));
    assert_eq!(tool(&s, "add_download", json!({}))["isError"], json!(true));

    let r = tool(&s, "list_downloads", json!({}));
    assert_eq!(r["structuredContent"]["count"], json!(3));
    assert!(text(&r).contains("t1 name: downloading 45.7% at 2.0 KB/s, 30s left [id t1]"), "{}", text(&r));
    let r = tool(&s, "list_downloads", json!({ "status": "active" }));
    let ids: Vec<&str> = r["structuredContent"]["downloads"].as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["t1", "h1"]);
    assert_eq!(tool(&s, "list_downloads", json!({ "status": "paused" }))["structuredContent"]["count"], json!(1));
    assert_eq!(text(&tool(&s, "list_downloads", json!({ "status": "seeding" }))), "No seeding downloads.");
    assert_eq!(tool(&s, "list_downloads", json!({ "status": "sleeping" }))["isError"], json!(true));

    let r = tool(&s, "download_details", json!({ "id": "t1" }));
    assert_eq!(r["structuredContent"]["fileList"][0]["percent"], json!(50.0));
    assert!(text(&r).contains("- a.mkv 50%") && text(&r).contains("- b.txt 0% (skipped)"), "{}", text(&r));
    let r = tool(&s, "download_details", json!({ "id": "nope" }));
    assert_eq!(r["isError"], json!(true));
    assert!(text(&r).contains("no download with id nope"));
}

#[test]
fn control_tools() {
    let s = server();
    assert_eq!(text(&tool(&s, "pause", json!({ "id": "t1" }))), "t1 name is now downloading.");
    assert_eq!(tool(&s, "resume", json!({ "id": "h1" }))["isError"], json!(false));
    assert_eq!(text(&tool(&s, "remove", json!({ "id": "t2" }))), "Removed t2 name from torust (its files stay on disk).");
    assert_eq!(text(&tool(&s, "remove", json!({ "id": "t2", "delete_files": true }))), "Removed t2 name and deleted its files.");
    assert_eq!(tool(&s, "remove", json!({ "id": "t2", "delete_files": "yes" }))["isError"], json!(true));
    assert_eq!(tool(&s, "pause", json!({}))["isError"], json!(true));
    let calls = s.host().fake.calls.lock().clone();
    assert!(calls.contains(&"pause t1".into()) && calls.contains(&"remove t2 false".into()) && calls.contains(&"remove t2 true".into()), "{calls:?}");

    let r = tool(&s, "set_speed_limit", json!({ "down": "2MB" }));
    assert_eq!(text(&r), "torust's torrent limits: 2.0 MB/s down, unlimited up");
    let r = tool(&s, "set_speed_limit", json!({ "id": "t1", "up": 1048576 }));
    assert_eq!(r["structuredContent"]["limits"], json!({ "down": 1024, "up": 1048576 }));
    // neither side: just the current limits
    assert_eq!(text(&tool(&s, "set_speed_limit", json!({}))), "torust's torrent limits: 2.0 MB/s down, unlimited up");
    assert_eq!(tool(&s, "set_speed_limit", json!({ "down": "warp 9" }))["isError"], json!(true));
    assert_eq!(tool(&s, "set_speed_limit", json!({ "down": true }))["isError"], json!(true));
}

#[test]
fn switches_off() {
    let mut s = server();
    s.host.fake.perms = AgentPermissions { search: false, add: false, see: false, pause_resume: false, remove: false, delete_files: false, limits: false, enabled: true };
    for (name, args, label) in [
        ("search_torrents", json!({ "query": "x" }), "Search"),
        ("add_download", json!({ "link": "https://x.example/a.iso" }), "Add downloads"),
        ("list_downloads", json!({}), "See downloads"),
        ("download_details", json!({ "id": "t1" }), "See downloads"),
        ("pause", json!({ "id": "t1" }), "Pause and resume"),
        ("resume", json!({ "id": "t1" }), "Pause and resume"),
        ("remove", json!({ "id": "t1" }), "Remove downloads"),
        ("set_speed_limit", json!({ "down": "1MB" }), "Change speed limits"),
    ] {
        let r = tool(&s, name, args);
        assert_eq!(r["isError"], json!(true), "{name}");
        let t = text(&r);
        assert!(t.contains(&format!("\"{label}\" is turned off in torust → Integration → AI agents")), "{name}: {t}");
    }
    s.host.fake.perms.remove = true;
    let t = text(&tool(&s, "remove", json!({ "id": "t1", "delete_files": true })));
    assert!(t.contains("\"Delete files on remove\" is turned off"), "{t}");
    assert!(s.host.fake.calls.lock().is_empty(), "nothing ran");
    s.host.fake.perms = AgentPermissions { enabled: false, ..Default::default() };
    assert!(text(&tool(&s, "search_torrents", json!({ "query": "x" }))).contains("Allow AI agents"));
    assert!(text(&tool(&s, "list_downloads", json!({}))).contains("Allow AI agents"));
}

#[test]
fn torust_not_running() {
    let mut s = server();
    s.host.down = Some(connect::OPEN_FIRST.into());
    let r = tool(&s, "list_downloads", json!({}));
    assert_eq!(r["isError"], json!(true));
    assert!(text(&r).starts_with("Open torust first"));
    // search needs no app
    assert_eq!(tool(&s, "search_torrents", json!({ "query": "x" }))["isError"], json!(false));
}
