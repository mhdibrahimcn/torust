//! The segmented download engine.
//!
//! Probe: one `GET` with `Range: bytes=0-`. A well-formed 206 (Content-Range
//! `bytes 0-(N-1)/N`) means ranges work; its body becomes segment 0. A 200
//! means no ranges: one stream from 0. Then the file is cut into up to N
//! segments (1 MiB minimum), each its own connection with a validated
//! `Range` request carrying `If-Range`. A finished connection takes half of
//! the largest unfinished segment (work stealing). Bytes go with positioned
//! writes into a preallocated `<name>.part`; segment progress goes to
//! `<name>.part.torust` every 2 s (after an fsync of the data) so a crash or
//! restart continues each segment where it stopped. A changed file (new
//! ETag/Last-Modified, or a 200 to an If-Range request) restarts cleanly.
use super::limiter::Limiter;
use super::names;
use super::scope::{self, READ_IDLE_TIMEOUT};
use super::DownloadRequest;
use parking_lot::Mutex;
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, DATE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE, RETRY_AFTER};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// No split below this (each initial segment is at least this big).
pub const MIN_SEGMENT: u64 = 1024 * 1024;
/// Work stealing leaves both halves at least this big.
pub const MIN_STEAL: u64 = 512 * 1024;
/// Largest single positioned write. Must stay below MIN_STEAL so a steal
/// never overlaps a write already in flight.
const MAX_WRITE: usize = 256 * 1024;
pub const DEFAULT_CONNECTIONS: usize = 8;
pub const MAX_CONNECTIONS: usize = 16;
const SIDECAR_EVERY: Duration = Duration::from_secs(2);
const STEAL_MIN_SECONDS: f64 = 3.0;
const SEGMENT_ATTEMPTS: u32 = 8;

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub dir: PathBuf,
    /// 1-16.
    pub connections: usize,
    /// A fixed file name (a restored item's, or `--out`). None = from the
    /// request, Content-Disposition or URL.
    pub name: Option<String>,
    pub limiter: Arc<Limiter>,
    /// Total retries across all connections before giving up.
    pub max_retries: u32,
}

impl DownloadOptions {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), connections: DEFAULT_CONNECTIONS, name: None, limiter: Arc::new(Limiter::default()), max_retries: 40 }
    }
}

/// Live counters of one download, shared with whoever shows it.
#[derive(Default)]
pub struct Progress {
    downloaded: AtomicU64,
    /// u64::MAX = unknown.
    total: AtomicU64,
    connections: AtomicUsize,
    resumable: AtomicBool,
    name: Mutex<Option<String>>,
    started: Mutex<Option<Instant>>,
}

impl Progress {
    pub fn new() -> Arc<Self> {
        let p = Self::default();
        p.total.store(u64::MAX, SeqCst);
        Arc::new(p)
    }
    pub fn downloaded(&self) -> u64 {
        self.downloaded.load(SeqCst)
    }
    pub fn total(&self) -> Option<u64> {
        Some(self.total.load(SeqCst)).filter(|t| *t != u64::MAX)
    }
    pub fn connections(&self) -> usize {
        self.connections.load(SeqCst)
    }
    /// Ranges work, so a stop keeps the bytes.
    pub fn resumable(&self) -> bool {
        self.resumable.load(SeqCst)
    }
    /// The file name, once the probe has picked it.
    pub fn name(&self) -> Option<String> {
        self.name.lock().clone()
    }
    fn add(&self, n: u64) {
        self.downloaded.fetch_add(n, SeqCst);
    }
}

/// Smoothed speed (EMA) from periodic samples of a byte counter.
#[derive(Debug, Clone, Default)]
pub struct SpeedMeter {
    last: Option<(Instant, u64)>,
    ema: f64,
}

impl SpeedMeter {
    /// Feed the current byte count; returns bytes per second.
    pub fn sample(&mut self, bytes: u64) -> u64 {
        let now = Instant::now();
        if let Some((t, b)) = self.last {
            let dt = now.duration_since(t).as_secs_f64();
            if dt >= 0.2 {
                let inst = bytes.saturating_sub(b) as f64 / dt;
                self.ema = if self.ema == 0.0 { inst } else { 0.3 * inst + 0.7 * self.ema };
                self.last = Some((now, bytes));
            }
        } else {
            self.last = Some((now, bytes));
        }
        self.ema as u64
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

pub fn eta_secs(remaining: u64, speed: u64) -> Option<u64> {
    (speed > 0).then(|| remaining.div_ceil(speed))
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum DlError {
    #[error("cancelled")]
    Cancelled,
    #[error("server answered HTTP {code}{}", status_text(*code))]
    Status { code: u16, retry_after: Option<Duration> },
    #[error("network error: {0}")]
    Network(String),
    #[error("timed out: no data for 30 s")]
    Timeout,
    #[error("server closed the connection early ({got} of {want} bytes)")]
    ShortBody { got: u64, want: u64 },
    #[error("the file changed on the server")]
    Changed,
    #[error("server does not honor byte ranges")]
    RangesBroken,
    #[error("disk error: {0}")]
    Io(String),
    #[error("checksum mismatch: expected sha256 {expected}, got {actual}")]
    Checksum { expected: String, actual: String },
    #[error("{0}")]
    Fatal(String),
}

fn status_text(code: u16) -> String {
    reqwest::StatusCode::from_u16(code)
        .ok()
        .and_then(|s| s.canonical_reason())
        .map(|r| format!(" ({r})"))
        .unwrap_or_default()
}

impl DlError {
    pub fn retryable(&self) -> bool {
        match self {
            DlError::Status { code, .. } => matches!(code, 408 | 425 | 429 | 500 | 502 | 503 | 504),
            DlError::Network(_) | DlError::Timeout | DlError::ShortBody { .. } => true,
            _ => false,
        }
    }
}

impl From<std::io::Error> for DlError {
    fn from(e: std::io::Error) -> Self {
        DlError::Io(e.to_string())
    }
}

fn net_err(e: reqwest::Error) -> DlError {
    if e.is_timeout() {
        return DlError::Timeout;
    }
    // without_url: a signed URL's query is a credential.
    let e = e.without_url();
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(&e);
    while let Some(s) = src {
        msg = format!("{msg}: {s}");
        src = s.source();
    }
    DlError::Network(msg)
}

/// Backoff for attempt n (1-based): 0.5 s doubling, capped at 30 s, or the
/// server's Retry-After (capped at 120 s).
fn backoff(attempt: u32, err: &DlError) -> Duration {
    if let DlError::Status { retry_after: Some(d), .. } = err {
        return (*d).min(Duration::from_secs(120));
    }
    let ms = 500u64.saturating_mul(1 << attempt.min(6).saturating_sub(1));
    Duration::from_millis(ms.min(30_000))
}

/// Retry-After: seconds or an HTTP date.
pub fn parse_retry_after(v: &str) -> Option<Duration> {
    let v = v.trim();
    if let Ok(s) = v.parse::<u64>() {
        return Some(Duration::from_secs(s));
    }
    let t = chrono::DateTime::parse_from_rfc2822(v).ok()?;
    let secs = t.timestamp() - chrono::Utc::now().timestamp();
    Some(Duration::from_secs(secs.max(0) as u64))
}

fn status_err(resp: &reqwest::Response) -> DlError {
    let retry_after = resp.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(parse_retry_after);
    DlError::Status { code: resp.status().as_u16(), retry_after }
}

// --- sidecar -----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegState {
    pub start: u64,
    pub pos: u64,
    pub end: u64,
}

/// `<name>.part.torust`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sidecar {
    pub v: u32,
    pub url: String,
    pub final_url: String,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    pub size: Option<u64>,
    pub ranges: bool,
    pub segments: Vec<SegState>,
}

impl Sidecar {
    pub fn load(path: &Path) -> Option<Self> {
        let s: Sidecar = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        (s.v == 1).then_some(s)
    }
    pub fn done_bytes(&self) -> u64 {
        self.segments.iter().map(|s| s.pos.min(s.end).saturating_sub(s.start)).sum()
    }
}

fn write_sidecar(path: &Path, s: &Sidecar) -> std::io::Result<()> {
    let tmp = {
        let mut p = path.as_os_str().to_owned();
        p.push(".tmp");
        PathBuf::from(p)
    };
    std::fs::write(&tmp, serde_json::to_vec(s).map_err(std::io::Error::other)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
}

// --- positioned writes -------------------------------------------------------

#[cfg(unix)]
fn write_at(f: &std::fs::File, buf: &[u8], off: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    f.write_all_at(buf, off)
}

#[cfg(windows)]
fn write_at(f: &std::fs::File, mut buf: &[u8], mut off: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = f.seek_write(buf, off)?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "short write"));
        }
        buf = &buf[n..];
        off += n as u64;
    }
    Ok(())
}

// --- names in use ------------------------------------------------------------

fn reserved() -> &'static Mutex<HashSet<PathBuf>> {
    static R: std::sync::OnceLock<Mutex<HashSet<PathBuf>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

/// Holds a final path for one running download so two never share a .part.
struct Reservation(PathBuf);

impl Reservation {
    fn take(p: PathBuf) -> Option<Self> {
        reserved().lock().insert(p.clone()).then_some(Self(p))
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        reserved().lock().remove(&self.0);
    }
}

// --- probe -------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Validator {
    ETag(String),
    LastModified(String),
}

impl Validator {
    fn header(&self) -> HeaderValue {
        let s = match self {
            Validator::ETag(s) | Validator::LastModified(s) => s,
        };
        HeaderValue::from_str(s).unwrap_or_else(|_| HeaderValue::from_static("\"\""))
    }
}

struct Probe {
    resp: reqwest::Response,
    final_url: url::Url,
    /// Some(total) when a valid 206 came back.
    ranged_total: Option<u64>,
    length: Option<u64>,
    etag: Option<String>,
    last_modified: Option<String>,
    disposition: Option<String>,
    mime: Option<String>,
}

impl Probe {
    fn total(&self) -> Option<u64> {
        self.ranged_total.or(self.length)
    }
    /// Strong ETag, else Last-Modified at least 1 s older than Date
    /// (RFC 9110 13.1.5).
    fn validator(&self) -> Option<Validator> {
        self.etag
            .clone()
            .map(Validator::ETag)
            .or_else(|| self.last_modified.clone().map(Validator::LastModified))
    }
}

fn header_str(h: &HeaderMap, k: reqwest::header::HeaderName) -> Option<String> {
    h.get(k).and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// `bytes s-e/total` -> (s, e, Some(total)) ("*" total -> None).
pub fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (s, e) = range.trim().split_once('-')?;
    let (s, e): (u64, u64) = (s.trim().parse().ok()?, e.trim().parse().ok()?);
    if e < s {
        return None;
    }
    let total = match total.trim() {
        "*" => None,
        t => {
            let t: u64 = t.parse().ok()?;
            if e >= t {
                return None;
            }
            Some(t)
        }
    };
    Some((s, e, total))
}

fn strong_etag(h: &HeaderMap) -> Option<String> {
    header_str(h, ETAG).filter(|e| !e.starts_with("W/") && e.starts_with('"'))
}

fn usable_last_modified(h: &HeaderMap) -> Option<String> {
    let lm = header_str(h, LAST_MODIFIED)?;
    let lm_t = chrono::DateTime::parse_from_rfc2822(&lm).ok()?;
    let date_t = header_str(h, DATE).and_then(|d| chrono::DateTime::parse_from_rfc2822(&d).ok())?;
    (date_t.timestamp() - lm_t.timestamp() >= 1).then_some(lm)
}

async fn send(
    req: &DownloadRequest,
    origin: &url::Url,
    url: &url::Url,
    extra: &HeaderMap,
) -> Result<(reqwest::Response, url::Url), DlError> {
    match tokio::time::timeout(scope::CONNECT_TIMEOUT + READ_IDLE_TIMEOUT, scope::get_following(req, origin, url, extra)).await {
        Err(_) => Err(DlError::Timeout),
        Ok(Err(e)) => Err(net_err(e)),
        Ok(Ok((r, u))) if r.status().is_redirection() => {
            let _ = u;
            Err(DlError::Fatal(format!("too many redirects (HTTP {})", r.status().as_u16())))
        }
        Ok(Ok(x)) => Ok(x),
    }
}

async fn probe_once(req: &DownloadRequest, origin: &url::Url) -> Result<Probe, DlError> {
    let mut extra = HeaderMap::new();
    extra.insert(RANGE, HeaderValue::from_static("bytes=0-"));
    let (mut resp, mut final_url) = send(req, origin, origin, &extra).await?;
    if resp.status().as_u16() == 416 {
        // An empty file, or a server that refuses open ranges.
        (resp, final_url) = send(req, origin, origin, &HeaderMap::new()).await?;
    }
    let status = resp.status().as_u16();
    if !(status == 200 || status == 206) {
        return Err(status_err(&resp));
    }
    let h = resp.headers();
    let length = header_str(h, CONTENT_LENGTH).and_then(|v| v.parse::<u64>().ok());
    let ranged_total = if status == 206 {
        match header_str(h, CONTENT_RANGE).and_then(|v| parse_content_range(&v)) {
            Some((0, e, Some(t))) if e + 1 == t && length.is_none_or(|l| l == t) => Some(t),
            _ => None,
        }
    } else {
        None
    };
    if status == 206 && ranged_total.is_none() {
        // A 206 we can't trust; start over without a Range header.
        (resp, final_url) = send(req, origin, origin, &HeaderMap::new()).await?;
        if !resp.status().is_success() {
            return Err(status_err(&resp));
        }
        let h = resp.headers();
        return Ok(Probe {
            length: header_str(h, CONTENT_LENGTH).and_then(|v| v.parse().ok()),
            etag: strong_etag(h),
            last_modified: usable_last_modified(h),
            disposition: h.get(CONTENT_DISPOSITION).and_then(|v| names::parse_content_disposition(v.as_bytes())),
            mime: header_str(h, CONTENT_TYPE),
            ranged_total: None,
            final_url,
            resp,
        });
    }
    let h = resp.headers();
    Ok(Probe {
        length,
        etag: strong_etag(h),
        last_modified: usable_last_modified(h),
        disposition: h.get(CONTENT_DISPOSITION).and_then(|v| names::parse_content_disposition(v.as_bytes())),
        mime: header_str(h, CONTENT_TYPE),
        ranged_total,
        final_url,
        resp,
    })
}

async fn sleep_or_cancel(d: Duration, cancel: &CancellationToken) -> Result<(), DlError> {
    tokio::select! {
        _ = cancel.cancelled() => Err(DlError::Cancelled),
        _ = tokio::time::sleep(d) => Ok(()),
    }
}

async fn probe(req: &DownloadRequest, origin: &url::Url, opts: &DownloadOptions, cancel: &CancellationToken) -> Result<Probe, DlError> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let r = tokio::select! {
            _ = cancel.cancelled() => return Err(DlError::Cancelled),
            r = probe_once(req, origin) => r,
        };
        match r {
            Ok(p) => return Ok(p),
            Err(e) if e.retryable() && attempt < SEGMENT_ATTEMPTS.min(opts.max_retries.max(1)) => {
                sleep_or_cancel(backoff(attempt, &e), cancel).await?;
            }
            Err(e) => return Err(e),
        }
    }
}

// --- segments ----------------------------------------------------------------

struct Seg {
    start: u64,
    pos: AtomicU64,
    end: AtomicU64,
}

impl Seg {
    fn new(start: u64, pos: u64, end: u64) -> Arc<Self> {
        Arc::new(Self { start, pos: AtomicU64::new(pos), end: AtomicU64::new(end) })
    }
    fn remaining(&self) -> u64 {
        self.end.load(SeqCst).saturating_sub(self.pos.load(SeqCst))
    }
    fn state(&self) -> SegState {
        SegState { start: self.start, pos: self.pos.load(SeqCst), end: self.end.load(SeqCst) }
    }
}

/// Even split into at most `conns` segments of at least MIN_SEGMENT.
pub fn plan_segments(total: u64, conns: usize) -> Vec<(u64, u64)> {
    if total == 0 {
        return vec![];
    }
    let n = (conns.clamp(1, MAX_CONNECTIONS) as u64).min((total / MIN_SEGMENT).max(1));
    let size = total / n;
    (0..n).map(|i| (i * size, if i == n - 1 { total } else { (i + 1) * size })).collect()
}

/// Which running segment to split, and where: the one with the most left,
/// at the middle of what is left, when both halves keep MIN_STEAL.
/// `segs` is (pos, end) of segments that have a connection.
pub fn pick_steal(segs: &[(u64, u64)]) -> Option<(usize, u64)> {
    let (i, (pos, end)) = segs.iter().enumerate().max_by_key(|(_, (p, e))| e.saturating_sub(*p))?;
    let rem = end.saturating_sub(*pos);
    if rem < 2 * MIN_STEAL {
        return None;
    }
    Some((i, pos + rem / 2))
}

struct Ctx {
    req: DownloadRequest,
    origin: url::Url,
    url: url::Url,
    file: Arc<std::fs::File>,
    total: u64,
    validator: Option<Validator>,
    progress: Arc<Progress>,
    limiter: Arc<Limiter>,
    retries_left: AtomicU32,
}

/// Decrements the live connection count on drop.
struct ConnGuard(Arc<Progress>);
impl ConnGuard {
    fn new(p: &Arc<Progress>) -> Self {
        p.connections.fetch_add(1, SeqCst);
        Self(p.clone())
    }
}
impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, SeqCst);
    }
}

async fn open_range(ctx: &Ctx, pos: u64, end: u64) -> Result<reqwest::Response, DlError> {
    let mut extra = HeaderMap::new();
    let v = format!("bytes={}-{}", pos, end - 1);
    extra.insert(RANGE, HeaderValue::from_str(&v).expect("ascii"));
    if let Some(val) = &ctx.validator {
        extra.insert(IF_RANGE, val.header());
    }
    let (resp, _) = send(&ctx.req, &ctx.origin, &ctx.url, &extra).await?;
    let status = resp.status().as_u16();
    if status == 200 {
        // The range was ignored: with If-Range that means a new file.
        return Err(if ctx.validator.is_some() { DlError::Changed } else { DlError::RangesBroken });
    }
    if status == 416 {
        return Err(DlError::Changed);
    }
    if status != 206 {
        return Err(status_err(&resp));
    }
    let h = resp.headers();
    let cr = header_str(h, CONTENT_RANGE).and_then(|v| parse_content_range(&v));
    let len = header_str(h, CONTENT_LENGTH).and_then(|v| v.parse::<u64>().ok());
    match cr {
        Some((s, e, Some(t))) if s == pos && e == end - 1 && len.is_none_or(|l| l == e - s + 1) => {
            if t != ctx.total {
                return Err(DlError::Changed);
            }
            Ok(resp)
        }
        Some((_, _, Some(t))) if t != ctx.total => Err(DlError::Changed),
        _ => Err(DlError::RangesBroken),
    }
}

/// Stream one response into `seg` until it reaches its (possibly moved) end.
async fn pump_segment(ctx: &Ctx, seg: &Seg, mut resp: reqwest::Response, cancel: &CancellationToken) -> Result<(), DlError> {
    loop {
        if seg.remaining() == 0 {
            return Ok(());
        }
        let chunk = tokio::select! {
            _ = cancel.cancelled() => return Err(DlError::Cancelled),
            c = tokio::time::timeout(READ_IDLE_TIMEOUT, resp.chunk()) => match c {
                Err(_) => return Err(DlError::Timeout),
                Ok(Err(e)) => return Err(net_err(e)),
                Ok(Ok(None)) => {
                    let p = seg.pos.load(SeqCst);
                    return Err(DlError::ShortBody { got: p - seg.start, want: seg.end.load(SeqCst) - seg.start });
                }
                Ok(Ok(Some(c))) => c,
            },
        };
        ctx.limiter.acquire(chunk.len()).await;
        let mut off = 0usize;
        while off < chunk.len() {
            let pos = seg.pos.load(SeqCst);
            let end = seg.end.load(SeqCst);
            if pos >= end {
                return Ok(());
            }
            let n = (chunk.len() - off).min(MAX_WRITE).min((end - pos) as usize);
            write_at(&ctx.file, &chunk[off..off + n], pos)?;
            seg.pos.store(pos + n as u64, SeqCst);
            ctx.progress.add(n as u64);
            off += n;
        }
    }
}

async fn segment_worker(ctx: Arc<Ctx>, seg: Arc<Seg>, first: Option<reqwest::Response>, cancel: CancellationToken) -> Result<(), DlError> {
    let mut first = first;
    let mut attempt = 0u32;
    loop {
        if seg.remaining() == 0 {
            return Ok(());
        }
        let _conn = ConnGuard::new(&ctx.progress);
        let r = async {
            let resp = match first.take() {
                Some(r) => r,
                None => {
                    let (pos, end) = (seg.pos.load(SeqCst), seg.end.load(SeqCst));
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(DlError::Cancelled),
                        r = open_range(&ctx, pos, end) => r?,
                    }
                }
            };
            pump_segment(&ctx, &seg, resp, &cancel).await
        }
        .await;
        drop(_conn);
        match r {
            Ok(()) => return Ok(()),
            Err(e) if e.retryable() => {
                attempt += 1;
                let had_budget = ctx.retries_left.fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok();
                if attempt >= SEGMENT_ATTEMPTS || !had_budget {
                    return Err(e);
                }
                tracing::debug!(target: "torust::http", "segment at {} retry {attempt}: {e}", seg.pos.load(SeqCst));
                sleep_or_cancel(backoff(attempt, &e), &cancel).await?;
            }
            Err(e) => return Err(e),
        }
    }
}

struct SidecarWriter {
    path: PathBuf,
    base: Sidecar,
}

impl SidecarWriter {
    async fn flush(&self, file: &Arc<std::fs::File>, segs: Vec<SegState>) -> Result<(), DlError> {
        let mut s = self.base.clone();
        s.segments = segs;
        s.segments.sort_by_key(|x| x.start);
        let path = self.path.clone();
        let file = file.clone();
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            // Data first, so the sidecar never claims bytes the disk lacks.
            file.sync_data()?;
            write_sidecar(&path, &s)
        })
        .await
        .map_err(|e| DlError::Io(e.to_string()))??;
        Ok(())
    }
}

async fn run_segmented(
    ctx: Arc<Ctx>,
    segs: Vec<Arc<Seg>>,
    first: Option<reqwest::Response>,
    sidecar: &SidecarWriter,
    cancel: &CancellationToken,
) -> Result<(), DlError> {
    let mut segs = segs;
    let workers_cancel = cancel.child_token();
    let mut set: tokio::task::JoinSet<(usize, Result<(), DlError>)> = tokio::task::JoinSet::new();
    let mut active: HashSet<usize> = HashSet::new();
    let mut first = first;
    for (i, s) in segs.iter().enumerate() {
        if s.remaining() == 0 {
            continue;
        }
        let f = if s.pos.load(SeqCst) == 0 { first.take() } else { None };
        let (c, s2, tok) = (ctx.clone(), s.clone(), workers_cancel.clone());
        set.spawn(async move { (i, segment_worker(c, s2, f, tok).await) });
        active.insert(i);
    }
    drop(first);
    let mut fatal: Option<DlError> = None;
    let mut tick = tokio::time::interval(SIDECAR_EVERY);
    tick.tick().await;
    let mut meter = SpeedMeter::default();
    loop {
        tokio::select! {
            joined = set.join_next() => {
                let Some(joined) = joined else { break };
                let (i, res) = joined.map_err(|e| DlError::Fatal(format!("worker crashed: {e}")))?;
                active.remove(&i);
                match res {
                    Ok(()) if fatal.is_none() && !cancel.is_cancelled() => {
                        // Work stealing: split the biggest running segment.
                        let speed = meter.sample(ctx.progress.downloaded());
                        let idx: Vec<usize> = active.iter().copied().collect();
                        let views: Vec<(u64, u64)> = idx.iter().map(|j| (segs[*j].pos.load(SeqCst), segs[*j].end.load(SeqCst))).collect();
                        if let Some((k, mid)) = pick_steal(&views) {
                            let per_conn = speed as f64 / active.len().max(1) as f64;
                            let secs = if per_conn > 0.0 { (views[k].1 - views[k].0) as f64 / per_conn } else { f64::INFINITY };
                            if secs >= STEAL_MIN_SECONDS {
                                let victim = &segs[idx[k]];
                                let old_end = victim.end.load(SeqCst);
                                // Only if the victim has not passed the split meanwhile.
                                if victim.pos.load(SeqCst) + MIN_STEAL <= mid && old_end > mid {
                                    victim.end.store(mid, SeqCst);
                                    let ns = Seg::new(mid, mid, old_end);
                                    segs.push(ns.clone());
                                    let j = segs.len() - 1;
                                    let (c, tok) = (ctx.clone(), workers_cancel.clone());
                                    set.spawn(async move { (j, segment_worker(c, ns, None, tok).await) });
                                    active.insert(j);
                                }
                            }
                        }
                    }
                    Ok(()) => {}
                    Err(DlError::Cancelled) => {}
                    Err(e) => {
                        if fatal.is_none() {
                            fatal = Some(e);
                            workers_cancel.cancel();
                        }
                    }
                }
            }
            _ = tick.tick() => {
                meter.sample(ctx.progress.downloaded());
                let st: Vec<SegState> = segs.iter().map(|s| s.state()).collect();
                sidecar.flush(&ctx.file, st).await?;
            }
        }
    }
    let st: Vec<SegState> = segs.iter().map(|s| s.state()).collect();
    let all_done = st.iter().all(|s| s.pos >= s.end);
    if let Some(e) = fatal {
        sidecar.flush(&ctx.file, st).await?;
        return Err(e);
    }
    if cancel.is_cancelled() && !all_done {
        sidecar.flush(&ctx.file, st).await?;
        return Err(DlError::Cancelled);
    }
    if !all_done {
        sidecar.flush(&ctx.file, st).await?;
        return Err(DlError::Fatal("download stopped with segments unfinished".into()));
    }
    Ok(())
}

/// No ranges (or unknown size): one stream from byte 0, restarted from 0 on
/// errors.
async fn run_single(
    req: &DownloadRequest,
    origin: &url::Url,
    first: reqwest::Response,
    file: &Arc<std::fs::File>,
    known: Option<u64>,
    progress: &Arc<Progress>,
    opts: &DownloadOptions,
    cancel: &CancellationToken,
) -> Result<(), DlError> {
    let mut first = Some(first);
    let mut attempt = 0u32;
    loop {
        let conn = ConnGuard::new(progress);
        let r: Result<(), DlError> = async {
            let mut resp = match first.take() {
                Some(r) => r,
                None => {
                    let none = HeaderMap::new();
                    let (r, _) = tokio::select! {
                        _ = cancel.cancelled() => return Err(DlError::Cancelled),
                        r = send(req, origin, origin, &none) => r?,
                    };
                    if !r.status().is_success() {
                        return Err(status_err(&r));
                    }
                    r
                }
            };
            file.set_len(0)?;
            progress.downloaded.store(0, SeqCst);
            let mut pos = 0u64;
            loop {
                let chunk = tokio::select! {
                    _ = cancel.cancelled() => return Err(DlError::Cancelled),
                    c = tokio::time::timeout(READ_IDLE_TIMEOUT, resp.chunk()) => match c {
                        Err(_) => return Err(DlError::Timeout),
                        Ok(Err(e)) => return Err(net_err(e)),
                        Ok(Ok(None)) => break,
                        Ok(Ok(Some(c))) => c,
                    },
                };
                opts.limiter.acquire(chunk.len()).await;
                write_at(file, &chunk, pos)?;
                pos += chunk.len() as u64;
                progress.add(chunk.len() as u64);
            }
            if let Some(k) = known {
                if pos < k {
                    return Err(DlError::ShortBody { got: pos, want: k });
                }
            }
            Ok(())
        }
        .await;
        drop(conn);
        match r {
            Err(e) if e.retryable() && attempt + 1 < SEGMENT_ATTEMPTS.min(opts.max_retries.max(1)) => {
                attempt += 1;
                sleep_or_cancel(backoff(attempt, &e), cancel).await?;
            }
            other => return other,
        }
    }
}

fn open_part(path: &Path, truncate: bool) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create(true);
    if truncate {
        o.truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o644);
    }
    o.open(path)
}

/// Pick the file name and reserve it. A leftover sidecar for this same URL
/// under the natural name is taken over (resumed) rather than numbered past.
fn pick_name(req: &DownloadRequest, origin: &url::Url, probe: &Probe, opts: &DownloadOptions) -> Result<(String, Reservation), DlError> {
    if let Some(fixed) = &opts.name {
        let name = names::sanitize_filename(fixed);
        let p = opts.dir.join(&name);
        let r = Reservation::take(p).ok_or_else(|| DlError::Fatal(format!("{name} is already downloading")))?;
        return Ok((name, r));
    }
    let mime = probe.mime.as_deref().or(req.mime.as_deref());
    let base = names::choose_name(req.filename.as_deref(), probe.disposition.as_deref(), Some(&probe.final_url), mime);
    let p = opts.dir.join(&base);
    if !p.exists() {
        if let Some(sc) = Sidecar::load(&names::sidecar_path(&p)) {
            if sc.url == origin.as_str() {
                if let Some(r) = Reservation::take(p) {
                    return Ok((base, r));
                }
            }
        }
    }
    // Hold the lock across the check so two downloads can't pick one name.
    let set = reserved();
    let mut g = set.lock();
    let name = names::unique_name(&opts.dir, &base, |cand| g.contains(cand));
    let p = opts.dir.join(&name);
    g.insert(p.clone());
    drop(g);
    Ok((name, Reservation(p)))
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::Digest;
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Download `req` into `opts.dir`. Returns the final file path. Cancel with
/// `cancel`: the `.part` and its sidecar stay for a later resume.
pub async fn run(req: &DownloadRequest, opts: &DownloadOptions, progress: &Arc<Progress>, cancel: &CancellationToken) -> Result<PathBuf, DlError> {
    let origin = req.validate().map_err(|e| DlError::Fatal(e.to_string()))?;
    std::fs::create_dir_all(&opts.dir)?;
    *progress.started.lock() = Some(Instant::now());
    let mut restarts = 0;
    let mut single = false;
    let mut fixed: Option<String> = opts.name.clone();
    loop {
        let mut o = opts.clone();
        o.name = fixed.clone();
        match attempt(req, &origin, &o, progress, cancel, single, restarts > 0).await {
            Err(DlError::Changed) if restarts < 3 => {
                restarts += 1;
                tracing::info!(target: "torust::http", "{}: file changed on the server, restarting", origin.host_str().unwrap_or(""));
            }
            Err(DlError::RangesBroken) if !single => {
                single = true;
                restarts += 1;
            }
            other => return other,
        }
        // Keep the name across restarts.
        fixed = fixed.or_else(|| progress.name());
    }
}

async fn attempt(
    req: &DownloadRequest,
    origin: &url::Url,
    opts: &DownloadOptions,
    progress: &Arc<Progress>,
    cancel: &CancellationToken,
    force_single: bool,
    discard_old: bool,
) -> Result<PathBuf, DlError> {
    let probe = probe(req, origin, opts, cancel).await?;
    let (name, _reservation) = pick_name(req, origin, &probe, opts)?;
    *progress.name.lock() = Some(name.clone());
    let final_path = names::safe_join(&opts.dir, &name).map_err(|e| DlError::Fatal(e.to_string()))?;
    let part = names::part_path(&final_path);
    let side = names::sidecar_path(&final_path);
    let total = probe.total();
    if let Some(t) = total {
        progress.total.store(t, SeqCst);
    }
    let ranged = probe.ranged_total.is_some() && !force_single;
    progress.resumable.store(ranged, SeqCst);
    let validator = probe.validator();

    // Resume from the sidecar when it is the same file.
    let old = if discard_old { None } else { Sidecar::load(&side) };
    let resume = old.filter(|sc| {
        let same_file = match (&sc.etag, &sc.last_modified) {
            (Some(e), _) => probe.etag.as_deref() == Some(e.as_str()),
            (None, Some(lm)) => probe.last_modified.as_deref() == Some(lm.as_str()),
            (None, None) => true,
        };
        sc.url == origin.as_str()
            && sc.ranges
            && ranged
            && sc.size == total
            && same_file
            && std::fs::metadata(&part).map(|m| Some(m.len()) == total).unwrap_or(false)
    });
    if resume.is_none() && Sidecar::load(&side).is_some() {
        tracing::info!(target: "torust::http", "{name}: saved progress does not match the server file, starting over");
    }

    let base = Sidecar {
        v: 1,
        url: origin.to_string(),
        final_url: probe.final_url.to_string(),
        etag: probe.etag.clone(),
        last_modified: probe.last_modified.clone(),
        size: total,
        ranges: ranged,
        segments: vec![],
    };
    let writer = SidecarWriter { path: side.clone(), base };

    if ranged {
        let total = total.expect("ranged has a total");
        let (file, segs, first) = match resume {
            Some(sc) => {
                drop(probe.resp);
                let file = open_part(&part, false)?;
                let segs: Vec<Arc<Seg>> = sc.segments.iter().map(|s| Seg::new(s.start, s.pos.min(s.end), s.end)).collect();
                progress.downloaded.store(sc.done_bytes(), SeqCst);
                (file, segs, None)
            }
            None => {
                let file = open_part(&part, true)?;
                file.set_len(total)?;
                let segs: Vec<Arc<Seg>> = plan_segments(total, opts.connections).into_iter().map(|(s, e)| Seg::new(s, s, e)).collect();
                progress.downloaded.store(0, SeqCst);
                (file, segs, Some(probe.resp))
            }
        };
        let file = Arc::new(file);
        let ctx = Arc::new(Ctx {
            req: req.clone(),
            origin: origin.clone(),
            url: probe.final_url.clone(),
            file: file.clone(),
            total,
            validator,
            progress: progress.clone(),
            limiter: opts.limiter.clone(),
            retries_left: AtomicU32::new(opts.max_retries),
        });
        // Write the sidecar up front so even an instant crash can resume.
        writer.flush(&file, segs.iter().map(|s| s.state()).collect()).await?;
        run_segmented(ctx, segs, first, &writer, cancel).await?;
        file.sync_all()?;
    } else {
        let file = Arc::new(open_part(&part, true)?);
        // Not resumable, but marks the .part as ours.
        writer.flush(&file, vec![]).await?;
        run_single(req, origin, probe.resp, &file, total, progress, opts, cancel).await?;
        file.sync_all()?;
        if total.is_none() {
            progress.total.store(progress.downloaded(), SeqCst);
        }
    }

    if let Some(expected) = req.expected_sha256() {
        let p = part.clone();
        let actual = tokio::task::spawn_blocking(move || sha256_file(&p)).await.map_err(|e| DlError::Io(e.to_string()))??;
        if actual != expected {
            let _ = std::fs::remove_file(&part);
            let _ = std::fs::remove_file(&side);
            return Err(DlError::Checksum { expected, actual });
        }
    }
    let _ = std::fs::remove_file(&side);
    let done = names::finalize_rename(&part, &opts.dir, &name)?;
    Ok(done)
}

/// Remove a download's `.part` and sidecar.
pub fn discard_partial(dir: &Path, name: &str) {
    let p = dir.join(name);
    let _ = std::fs::remove_file(names::part_path(&p));
    let _ = std::fs::remove_file(names::sidecar_path(&p));
}
