//! A tiny HTTP/1.1 file server for the download tests: byte ranges on or
//! off, ETag/Last-Modified with If-Range, Content-Disposition, redirects,
//! per-connection throttling, cut-off responses, and a log of what each
//! request carried.
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone)]
pub enum Body {
    Bytes(Arc<Vec<u8>>),
    /// `len` bytes of pattern(seed, i), generated on the fly.
    Pattern { len: u64, seed: u8 },
}

impl Body {
    pub fn len(&self) -> u64 {
        match self {
            Body::Bytes(b) => b.len() as u64,
            Body::Pattern { len, .. } => *len,
        }
    }
    fn fill(&self, off: u64, out: &mut [u8]) {
        match self {
            Body::Bytes(b) => out.copy_from_slice(&b[off as usize..off as usize + out.len()]),
            Body::Pattern { seed, .. } => {
                for (k, x) in out.iter_mut().enumerate() {
                    *x = pattern(*seed, off + k as u64);
                }
            }
        }
    }
    pub fn to_vec(&self) -> Vec<u8> {
        let mut v = vec![0u8; self.len() as usize];
        self.fill(0, &mut v);
        v
    }
}

pub fn pattern(seed: u8, i: u64) -> u8 {
    (i.wrapping_mul(2654435761) >> 7) as u8 ^ seed ^ (i as u8)
}

#[derive(Clone)]
pub struct Cfg {
    pub body: Body,
    pub ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub disposition: Option<String>,
    pub content_type: Option<String>,
    /// Bytes per second per connection.
    pub per_conn_rate: Option<u64>,
    /// path -> Location.
    pub redirects: HashMap<String, String>,
    /// Cut the next N body responses after half their bytes.
    pub cut_next: u32,
    /// Answer the next N requests with this status.
    pub fail_next: Option<(u16, u32)>,
    /// Redirects append "?sig=N" (a fresh N each time) and each signed URL
    /// works once; after that it answers 403 (an expired presigned URL).
    pub signed_redirects: bool,
    /// A different strong ETag on every response (load-balanced backends).
    pub etag_per_request: bool,
    /// After this many requests, switch to this body and ETag (the file
    /// changes between the probe and the segment requests).
    pub change_after: Option<(usize, Body, String)>,
    /// Requests shaped like a zero-RTT first wave (a Range not starting at 0,
    /// no If-Range) get this ETag / Last-Modified instead.
    pub spec_etag: Option<String>,
    pub spec_last_modified: Option<String>,
    /// ...or a Content-Range (and bytes) one byte later than asked.
    pub spec_shift: bool,
    /// ...or switch the file for everyone (body, ETag) on the first one.
    pub spec_switch: Option<(Body, String)>,
    /// ...and answer them only after this long.
    pub spec_delay: Option<Duration>,
    /// ...or serve the first N of them from this body (same size, other
    /// bytes). Only N: without a validator a later range request looks the
    /// same as a first-wave one.
    pub spec_body: Option<(Body, u32)>,
    /// Requests for `bytes=0-...` (the probe) get 503 this many times.
    pub probe_fail: u32,
    /// ...and are answered only after this long (so the whole first wave
    /// has reached the server before the client hears back).
    pub probe_delay: Option<Duration>,
    /// At most this many requests at once; more get 503 (no Retry-After).
    pub conn_limit: Option<u64>,
    /// At most one accepted request per this long, burst of `.1`; the rest
    /// get 503 (nginx limit_req, as on the Hetzner speed-test mirrors).
    pub req_rate: Option<(Duration, u32)>,
}

impl Default for Cfg {
    fn default() -> Self {
        Self {
            body: Body::Bytes(Arc::new(vec![])),
            ranges: true,
            etag: Some("\"v1\"".into()),
            last_modified: None,
            disposition: None,
            content_type: Some("application/octet-stream".into()),
            per_conn_rate: None,
            redirects: HashMap::new(),
            cut_next: 0,
            fail_next: None,
            signed_redirects: false,
            etag_per_request: false,
            change_after: None,
            spec_etag: None,
            spec_last_modified: None,
            spec_shift: false,
            spec_switch: None,
            spec_delay: None,
            spec_body: None,
            probe_fail: 0,
            probe_delay: None,
            conn_limit: None,
            req_rate: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Logged {
    pub path: String,
    pub host: Option<String>,
    pub headers: HashMap<String, String>,
}

pub struct Server {
    pub port: u16,
    pub cfg: Mutex<Cfg>,
    pub sent: AtomicU64,
    pub log: Mutex<Vec<Logged>>,
    pub counter: AtomicU64,
    pub used_sigs: Mutex<std::collections::HashSet<String>>,
    /// Requests being served now, and the most ever at once.
    pub live: AtomicU64,
    pub max_live: AtomicU64,
    /// req_rate's bucket: (tokens, last refill).
    bucket: Mutex<Option<(f64, std::time::Instant)>>,
}

struct Live<'a>(&'a AtomicU64);
impl Drop for Live<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Server {
    pub async fn start(cfg: Cfg) -> Arc<Server> {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let s = Arc::new(Server {
            port,
            cfg: Mutex::new(cfg),
            sent: AtomicU64::new(0),
            log: Mutex::new(vec![]),
            counter: AtomicU64::new(0),
            used_sigs: Mutex::new(Default::default()),
            live: AtomicU64::new(0),
            max_live: AtomicU64::new(0),
            bucket: Mutex::new(None),
        });
        let s2 = s.clone();
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = l.accept().await else { break };
                let s3 = s2.clone();
                tokio::spawn(async move {
                    let _ = s3.serve(sock).await;
                });
            }
        });
        s
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn set(&self, f: impl FnOnce(&mut Cfg)) {
        f(&mut self.cfg.lock());
    }

    async fn serve(&self, mut sock: tokio::net::TcpStream) -> std::io::Result<()> {
        let _ = sock.set_nodelay(true);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = sock.read(&mut tmp).await?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.len() > 64 * 1024 {
                return Ok(());
            }
        }
        let now = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        let _live = Live(&self.live);
        self.max_live.fetch_max(now, Ordering::SeqCst);
        let head = String::from_utf8_lossy(&buf).to_string();
        let mut lines = head.split("\r\n");
        let first = lines.next().unwrap_or("");
        let path = first.split(' ').nth(1).unwrap_or("/").to_string();
        let mut headers = HashMap::new();
        for l in lines {
            if let Some((k, v)) = l.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let seen = {
            let mut log = self.log.lock();
            log.push(Logged { path: path.clone(), host: headers.get("host").cloned(), headers: headers.clone() });
            log.len()
        };
        let spec = !headers.contains_key("if-range")
            && headers.get("range").and_then(|r| r.strip_prefix("bytes=")).is_some_and(|r| !r.starts_with("0-"));
        let (cfg, cut, fail, spec_body) = {
            let mut c = self.cfg.lock();
            let spec_body = match c.spec_body.as_mut().filter(|_| spec) {
                Some((b, n)) if *n > 0 => {
                    *n -= 1;
                    Some(b.clone())
                }
                _ => None,
            };
            if spec {
                if let Some((body, etag)) = c.spec_switch.take() {
                    c.body = body;
                    c.etag = Some(etag);
                }
            }
            if matches!(&c.change_after, Some((n, _, _)) if seen > *n) {
                let (_, body, etag) = c.change_after.take().unwrap();
                c.body = body;
                c.etag = Some(etag);
            }
            let cut = c.cut_next > 0;
            if cut {
                c.cut_next -= 1;
            }
            let mut fail = match &mut c.fail_next {
                Some((code, n)) if *n > 0 => {
                    *n -= 1;
                    Some(*code)
                }
                _ => None,
            };
            let probe = headers.get("range").is_some_and(|r| r.starts_with("bytes=0-"));
            if fail.is_none() && probe && c.probe_fail > 0 {
                c.probe_fail -= 1;
                fail = Some(503);
            }
            if fail.is_none() && c.conn_limit.is_some_and(|l| now > l) {
                fail = Some(0);
            }
            if let Some((every, burst)) = c.req_rate.filter(|_| fail.is_none()) {
                let mut b = self.bucket.lock();
                let t = std::time::Instant::now();
                let (tokens, at) = b.get_or_insert((burst as f64, t));
                *tokens = (*tokens + t.duration_since(*at).as_secs_f64() / every.as_secs_f64()).min(burst as f64);
                *at = t;
                if *tokens >= 1.0 {
                    *tokens -= 1.0;
                } else {
                    fail = Some(0);
                }
            }
            (c.clone(), cut, fail, spec_body)
        };
        if fail == Some(0) {
            let r = "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            sock.write_all(r.as_bytes()).await?;
            return Ok(());
        }
        if let Some(code) = fail {
            let r = format!("HTTP/1.1 {code} Nope\r\nContent-Length: 0\r\nRetry-After: 0\r\nConnection: close\r\n\r\n");
            sock.write_all(r.as_bytes()).await?;
            return Ok(());
        }
        if let Some(d) = cfg.spec_delay.filter(|_| spec) {
            // Waits, but notices the client hanging up (and frees its slot).
            let mut one = [0u8; 1];
            tokio::select! {
                _ = tokio::time::sleep(d) => {}
                _ = sock.read(&mut one) => return Ok(()),
            }
        }
        if let Some(d) = cfg.probe_delay.filter(|_| headers.get("range").is_some_and(|r| r.starts_with("bytes=0-"))) {
            tokio::time::sleep(d).await;
        }
        let body = spec_body.unwrap_or_else(|| cfg.body.clone());
        let route = path.split('?').next().unwrap_or("/").to_string();
        if cfg.signed_redirects {
            if let Some(sig) = path.split_once("sig=").map(|(_, v)| v.to_string()) {
                if !self.used_sigs.lock().insert(sig) {
                    let r = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    sock.write_all(r.as_bytes()).await?;
                    return Ok(());
                }
            }
        }
        if let Some(loc) = cfg.redirects.get(&route) {
            let loc = if cfg.signed_redirects { format!("{loc}?sig={}", self.counter.fetch_add(1, Ordering::SeqCst)) } else { loc.clone() };
            let r = format!("HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            sock.write_all(r.as_bytes()).await?;
            return Ok(());
        }
        let total = cfg.body.len();
        let mut range: Option<(u64, u64)> = None;
        if cfg.ranges {
            if let Some(r) = headers.get("range").and_then(|v| v.strip_prefix("bytes=")) {
                let fresh = match headers.get("if-range") {
                    None => true,
                    Some(_) if cfg.etag_per_request => false,
                    Some(v) => Some(v) == cfg.etag.as_ref() || Some(v) == cfg.last_modified.as_ref(),
                };
                if fresh {
                    let (s, e) = r.split_once('-').unwrap();
                    let s: u64 = s.parse().unwrap();
                    let e: u64 = if e.is_empty() { total.saturating_sub(1) } else { e.parse::<u64>().unwrap().min(total - 1) };
                    if s >= total {
                        let r = format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        sock.write_all(r.as_bytes()).await?;
                        return Ok(());
                    }
                    range = Some(if spec && cfg.spec_shift && e > s { (s + 1, e) } else { (s, e) });
                }
            }
        }
        let (status, start, len) = match range {
            Some((s, e)) => ("206 Partial Content", s, e - s + 1),
            None => ("200 OK", 0, total),
        };
        let mut h = format!("HTTP/1.1 {status}\r\nContent-Length: {len}\r\nConnection: close\r\n");
        if let Some((s, e)) = range {
            h.push_str(&format!("Content-Range: bytes {s}-{e}/{total}\r\n"));
        }
        if cfg.ranges {
            h.push_str("Accept-Ranges: bytes\r\n");
        }
        if cfg.etag_per_request {
            h.push_str(&format!("ETag: \"b{}\"\r\n", self.counter.fetch_add(1, Ordering::SeqCst)));
        } else if let Some(e) = cfg.spec_etag.as_ref().filter(|_| spec).or(cfg.etag.as_ref()) {
            h.push_str(&format!("ETag: {e}\r\n"));
        }
        if let Some(lm) = cfg.spec_last_modified.as_ref().filter(|_| spec).or(cfg.last_modified.as_ref()) {
            h.push_str(&format!("Last-Modified: {lm}\r\nDate: {}\r\n", chrono::Utc::now().to_rfc2822().replace("+0000", "GMT")));
        }
        if let Some(d) = &cfg.disposition {
            h.push_str(&format!("Content-Disposition: {d}\r\n"));
        }
        if let Some(t) = &cfg.content_type {
            h.push_str(&format!("Content-Type: {t}\r\n"));
        }
        h.push_str("\r\n");
        sock.write_all(h.as_bytes()).await?;
        let send_len = if cut { len / 2 } else { len };
        let mut off = 0u64;
        let mut chunk = vec![0u8; 64 * 1024];
        let t0 = std::time::Instant::now();
        while off < send_len {
            let n = (send_len - off).min(chunk.len() as u64) as usize;
            body.fill(start + off, &mut chunk[..n]);
            sock.write_all(&chunk[..n]).await?;
            off += n as u64;
            self.sent.fetch_add(n as u64, Ordering::Relaxed);
            if let Some(rate) = cfg.per_conn_rate {
                let due = Duration::from_secs_f64(off as f64 / rate as f64);
                let el = t0.elapsed();
                if due > el {
                    tokio::time::sleep(due - el).await;
                }
            }
        }
        let _ = sock.shutdown().await;
        Ok(())
    }
}

/// A fresh empty folder under the system temp dir.
pub fn temp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("torust-http-{tag}-{}-{}", std::process::id(), super::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}
