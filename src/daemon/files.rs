//! Read-only HTTP file server over the downloads folder (ports daemon/files.ts):
//! JSON directory listing, Range support, no way out of the root.
use super::auth::{host_header_ok, is_authorized, is_loopback_host};
use super::runtime::{log, wait_for_shutdown};
use axum::body::Body;
use axum::http::{header, Method, Request, Response, StatusCode};
use serde_json::json;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub const DEFAULT_FILES_PORT: u16 = 9160;

pub fn content_type(name: &str) -> &'static str {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "m3u" => "audio/x-mpegurl; charset=utf-8",
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "ogg" => "audio/ogg",
        "opus" => "audio/opus",
        "wav" => "audio/wav",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "srt" | "txt" | "nfo" => "text/plain; charset=utf-8",
        "vtt" => "text/vtt",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// decodeURIComponent: a malformed escape or non-UTF-8 result is an error.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Lexical absolute path (like path.resolve): cwd-joined, `.`/`..` folded.
pub fn resolve_path(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Request path -> path inside root, or None if it escapes or won't decode.
pub fn safe_resolve(root: &Path, url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(url_path)?;
    let segments: Vec<&str> = decoded.split('/').filter(|s| !s.is_empty()).collect();
    if segments.iter().any(|s| *s == ".." || s.contains('\\') && cfg!(windows)) {
        return None;
    }
    let root = resolve_path(root);
    let mut full = root.clone();
    for s in segments {
        full.push(s);
    }
    let full = resolve_path(&full);
    (full == root || full.starts_with(&root)).then_some(full)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeResult {
    None,
    Unsatisfiable,
    Range { start: u64, end: u64 },
}

/// Single `bytes=start-end` range against a known size.
pub fn parse_range(header: Option<&str>, size: u64) -> RangeResult {
    let Some(h) = header else { return RangeResult::None };
    let Some(spec) = h.trim().strip_prefix("bytes=") else { return RangeResult::None };
    let Some((a, b)) = spec.split_once('-') else { return RangeResult::None };
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    if !digits(a) || !digits(b) || (a.is_empty() && b.is_empty()) {
        return RangeResult::None;
    }
    let (start, mut end);
    if a.is_empty() {
        let n: u64 = b.parse().unwrap_or(u64::MAX);
        if n == 0 {
            return RangeResult::Unsatisfiable;
        }
        start = size.saturating_sub(n);
        end = size.wrapping_sub(1);
    } else {
        start = a.parse().unwrap_or(u64::MAX);
        end = if b.is_empty() { size.wrapping_sub(1) } else { b.parse().unwrap_or(u64::MAX) };
    }
    if size == 0 || start > end || start >= size {
        return RangeResult::Unsatisfiable;
    }
    if end >= size {
        end = size - 1;
    }
    RangeResult::Range { start, end }
}

fn json_resp(status: StatusCode, v: serde_json::Value) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(v.to_string()))
        .unwrap()
}

async fn listing(dir: &Path, head: bool) -> Response<Body> {
    let mut entries = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            let md = tokio::fs::metadata(e.path()).await.ok();
            let mut v = json!({ "name": name, "type": if md.as_ref().is_some_and(|m| m.is_dir()) { "dir" } else { "file" } });
            if let Some(m) = md.filter(|m| m.is_file()) {
                v["size"] = json!(m.len());
            }
            entries.push(v);
        }
    }
    entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let body = json!({ "entries": entries }).to_string();
    Response::builder()
        .status(200)
        .header(header::CONTENT_TYPE, "application/json")
        .body(if head { Body::empty() } else { Body::from(body) })
        .unwrap()
}

/// Stream `len` bytes from `start`; dropping the body (client gone) closes the file.
fn file_body(file: tokio::fs::File, len: u64) -> Body {
    let stream = futures::stream::unfold((file, len), |(mut f, left)| async move {
        if left == 0 {
            return None;
        }
        let mut buf = vec![0u8; left.min(64 * 1024) as usize];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)), (f, left - n as u64)))
            }
            Err(e) => Some((Err(e), (f, 0))),
        }
    });
    Body::from_stream(stream)
}

async fn send_file(full: &Path, size: u64, range: Option<&str>, head: bool) -> Response<Body> {
    let ctype = content_type(&full.to_string_lossy());
    let (status, start, len, content_range) = match parse_range(range, size) {
        RangeResult::Unsatisfiable => {
            return Response::builder()
                .status(416)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())
                .unwrap();
        }
        RangeResult::Range { start, end } => (206, start, end - start + 1, Some(format!("bytes {start}-{end}/{size}"))),
        RangeResult::None => (200, 0, size, None),
    };
    let mut r = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, ctype)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len.to_string());
    if let Some(cr) = content_range {
        r = r.header(header::CONTENT_RANGE, cr);
    }
    if head {
        return r.body(Body::empty()).unwrap();
    }
    let mut file = match tokio::fs::File::open(full).await {
        Ok(f) => f,
        Err(_) => return json_resp(StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": "internal error" })),
    };
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return json_resp(StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": "internal error" }));
    }
    r.body(file_body(file, len)).unwrap()
}

async fn handle(root: Arc<PathBuf>, token: Option<Arc<str>>, req: Request<Body>) -> Response<Body> {
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        let mut r = json_resp(StatusCode::METHOD_NOT_ALLOWED, json!({ "error": "method not allowed" }));
        r.headers_mut().insert(header::ALLOW, header::HeaderValue::from_static("GET, HEAD"));
        return r;
    }
    let headers = req.headers().clone();
    let h = |n: header::HeaderName| headers.get(n).and_then(|v| v.to_str().ok()).map(String::from);
    let path = req.uri().path().to_string();
    drop(req);
    if token.is_none() && !host_header_ok(h(header::HOST).as_deref()) {
        return json_resp(StatusCode::FORBIDDEN, json!({ "error": "forbidden host" }));
    }
    if !is_authorized(token.as_deref(), h(header::AUTHORIZATION).as_deref()) {
        return json_resp(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }));
    }
    let Some(full) = safe_resolve(&root, &path) else {
        return json_resp(StatusCode::FORBIDDEN, json!({ "error": "forbidden" }));
    };
    let Ok(md) = tokio::fs::metadata(&full).await else {
        return json_resp(StatusCode::NOT_FOUND, json!({ "error": "not found" }));
    };
    let head = method == Method::HEAD;
    if md.is_dir() {
        listing(&full, head).await
    } else {
        send_file(&full, md.len(), h(header::RANGE).as_deref(), head).await
    }
}

pub struct FilesOptions {
    pub port: Option<u16>,
    pub host: Option<String>,
    pub token: Option<String>,
    pub dir: Option<String>,
}

pub async fn run_files(opts: FilesOptions) -> anyhow::Result<()> {
    let port = opts.port.unwrap_or(DEFAULT_FILES_PORT);
    let host = opts.host.unwrap_or_else(|| "127.0.0.1".into());
    let token: Option<Arc<str>> = opts.token.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(Arc::from);
    if !is_loopback_host(&host) && token.is_none() {
        eprintln!(
            "error: refusing to bind {host} without a token. Pass --token <secret> (or set TORLINK_FILES_TOKEN), or bind 127.0.0.1."
        );
        std::process::exit(1);
    }
    let root = match opts.dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => resolve_path(Path::new(d)),
        None => resolve_path(&crate::config::load_config().download_dir),
    };
    let _ = tokio::fs::create_dir_all(&root).await;
    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    log("files", &format!("serving {} on http://{host}:{port}", root.display()));
    log("files", if token.is_some() { "auth: token required" } else { "auth: none (loopback only)" });
    let root = Arc::new(root);
    let app = axum::Router::new().fallback(move |req: Request<Body>| handle(root.clone(), token.clone(), req));
    axum::serve(listener, app).with_graceful_shutdown(wait_for_shutdown()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types() {
        assert_eq!(content_type("Movie.mp4"), "video/mp4");
        assert_eq!(content_type("track.MP3"), "audio/mpeg");
        assert_eq!(content_type("clip.mkv"), "video/x-matroska");
        assert_eq!(content_type("playlist.m3u"), "audio/x-mpegurl; charset=utf-8");
        assert_eq!(content_type("archive.xyz"), "application/octet-stream");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }

    #[test]
    fn resolve() {
        let root = Path::new("/srv/downloads");
        assert_eq!(safe_resolve(root, "/Movie/Movie.mkv"), Some(root.join("Movie").join("Movie.mkv")));
        assert_eq!(safe_resolve(root, "/My%20Show/a.mkv"), Some(root.join("My Show").join("a.mkv")));
        assert_eq!(safe_resolve(root, "/"), Some(root.to_path_buf()));
        assert_eq!(safe_resolve(root, "/../etc/passwd"), None);
        assert_eq!(safe_resolve(root, "/%2e%2e/secret"), None);
        assert_eq!(safe_resolve(root, "/a/../../b"), None);
        assert_eq!(safe_resolve(root, "/%"), None);
    }

    #[test]
    fn ranges() {
        use RangeResult::*;
        let size = 1000;
        assert_eq!(parse_range(Option::None, size), None);
        assert_eq!(parse_range(Some("bytes=-"), size), None);
        assert_eq!(parse_range(Some("bytes=0-499"), size), Range { start: 0, end: 499 });
        assert_eq!(parse_range(Some("bytes=500-"), size), Range { start: 500, end: 999 });
        assert_eq!(parse_range(Some("bytes=-200"), size), Range { start: 800, end: 999 });
        assert_eq!(parse_range(Some("bytes=900-5000"), size), Range { start: 900, end: 999 });
        assert_eq!(parse_range(Some("bytes=2000-3000"), size), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), size), Unsatisfiable);
        assert_eq!(parse_range(Some("chunks=0-1"), size), None);
        assert_eq!(parse_range(Some("bytes=0-1,5-6"), size), None);
    }
}
