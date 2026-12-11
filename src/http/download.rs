//! The segmented download engine.
//!
//! Probe: one `GET` with `Range: bytes=0-`. A well-formed 206 (Content-Range
//! `bytes 0-(N-1)/N`) means ranges work; its body becomes segment 0. A 200
//! means no ranges: one stream from 0. With several connections the first
//! wave of ranged requests (`[i*C, (i+1)*C-1]`, C = SPEC_CHUNK) goes out at
//! the same moment as the probe ("zero-RTT start"); each answer is used only
//! if it is exactly that range of the file the probe saw (see
//! accept_speculative), else it is dropped and the range fetched as usual.
//! The rest of the file is cut into up to N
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
pub const MIN_STEAL: u64 = 256 * 1024;
/// Largest single positioned write. Must stay below MIN_STEAL so a steal
/// never overlaps a write already in flight.
const MAX_WRITE: usize = 128 * 1024;
pub const DEFAULT_CONNECTIONS: usize = 16;
pub const MAX_CONNECTIONS: usize = 32;
/// How often a running download saves its resume sidecar, so a killed
/// process (Android does this often) redoes at most ~2 s. The page cache
/// keeps every byte a plain save claims, so a process crash is safe.
const SIDECAR_EVERY: Duration = Duration::from_secs(2);
/// How often that save also fdatasyncs the .part first. Only then is a
/// claim safe across a power cut; doing it every 2 s pushed the whole file
/// to disk inside the transfer (seconds per GiB on a busy disk). Between
/// syncs a power cut can leave claimed ranges unwritten, as with aria2.
const DURABLE_EVERY: Duration = Duration::from_secs(15);
/// Split a running segment only when its owner needs at least this long to
/// finish it at its own speed.
const STEAL_MIN_SECONDS: f64 = 0.75;
/// A new connection is counted as idle for this many times the median time
/// to first byte (handshakes, then the slow-start ramp).
const STEAL_DEAD_TTFB: f64 = 2.0;
/// How often the scheduler samples each connection's speed.
const SAMPLE_EVERY: Duration = Duration::from_millis(500);
/// After a 503/429 cut the connection count, try one more connection again
/// once the server went this long without refusing one; doubled (up to
/// REGROW_MAX) each time it refuses the extra one too. A refusal is often
/// only the server still counting a connection that just closed (a finished
/// segment, a dropped zero-RTT range), not its real limit.
const REGROW_FIRST: Duration = Duration::from_millis(500);
const REGROW_MAX: Duration = Duration::from_secs(8);
/// A refusal this soon after a segment finished is most likely the server
/// still counting that connection: the count stays, and the refused range
/// is tried again after LAG_RETRY, doubled per try, LAG_TRIES times before
/// the count is cut.
const LAG_WINDOW: Duration = Duration::from_secs(1);
const LAG_RETRY: Duration = Duration::from_millis(100);
const LAG_TRIES: u32 = 3;
/// Refused with nothing else running: wait this long before trying again.
const ALONE_RETRY: Duration = Duration::from_secs(1);
/// A connection this many samples old, slower than SLOW_FRACTION of the
/// median, reconnects (a new TCP connection often lands on a faster path or
/// backend). At most SLOW_RESTARTS times per segment.
const SLOW_AFTER_SAMPLES: u32 = 2;
const SLOW_FRACTION: f64 = 0.35;
const SLOW_RESTARTS: u32 = 4;
/// ...when a new connection at the median speed (after its start-up time)
/// would finish what is left at least this many seconds sooner.
const SLOW_MIN_SAVING: f64 = 1.0;
/// ...and only once it had time to leave TCP slow start: this many times
/// its time to first byte, up to SLOW_GRACE_MAX_MS (on a 300 ms path a new TLS
/// connection needs a few seconds to reach full speed; judging it after 1 s
/// only throws away a ramping connection for a new one that ramps again).
const SLOW_GRACE_TTFB: u64 = 8;
const SLOW_GRACE_MAX_MS: u64 = 8_000;
/// Time to first byte not known yet (headers still on the way).
const TTFB_UNKNOWN: u64 = u64::MAX;
const SEGMENT_ATTEMPTS: u32 = 8;
/// A connection that wrote this much since its last error gets its retries
/// back (see segment_worker).
const REFILL_AFTER: u64 = 1024 * 1024;
/// Zero-RTT start: chunk size of the first wave. Request i of the wave asks
/// for `[i*C, (i+1)*C-1]` together with the probe (which becomes `[0, C)`),
/// so every connection starts after one round trip instead of two.
pub const SPEC_CHUNK: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub dir: PathBuf,
    /// 1-32.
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
    /// Bumped whenever `downloaded` is set rather than added to (a resume
    /// from saved progress, a restart from 0), so speed meters start over.
    epoch: AtomicU64,
    /// (interface, bytes) per bonded path; empty without bonding.
    paths: Mutex<Vec<(String, u64)>>,
}

impl Progress {
    /// Bytes per interface when the download is bonded over several.
    pub fn paths(&self) -> Vec<(String, u64)> {
        self.paths.lock().clone()
    }
    fn add_path(&self, i: usize, n: u64) {
        let mut p = self.paths.lock();
        if let Some(x) = p.get_mut(i) {
            x.1 += n;
        }
    }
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
    /// Changes whenever the byte count jumps (see `SpeedMeter::sample_progress`).
    pub fn epoch(&self) -> u64 {
        self.epoch.load(SeqCst)
    }
    fn add(&self, n: u64) {
        self.downloaded.fetch_add(n, SeqCst);
    }
    pub(crate) fn set_downloaded(&self, n: u64) {
        self.downloaded.store(n, SeqCst);
        self.epoch.fetch_add(1, SeqCst);
    }
}

/// Smoothed speed (EMA) from periodic samples of a byte counter.
#[derive(Debug, Clone, Default)]
pub struct SpeedMeter {
    last: Option<(Instant, u64)>,
    ema: f64,
    epoch: u64,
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
    /// Sample a download's progress. A jump of the byte count (resumed bytes
    /// loaded, a restart from 0) starts the meter over instead of counting
    /// as speed.
    pub fn sample_progress(&mut self, p: &Progress) -> u64 {
        let e = p.epoch();
        if e != self.epoch {
            self.reset();
            self.epoch = e;
        }
        self.sample(p.downloaded())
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
    /// Internal: the scheduler asked a slow connection to reconnect.
    #[error("reconnecting a slow connection")]
    Reconnect,
    /// Internal: the server refused one more connection (503/429) while
    /// others still work; the segment goes back to the pool.
    #[error("server refused one more connection")]
    Yield,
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

/// Make the .part sparse before it is sized, so NTFS does not zero-fill up
/// to each far-offset segment write (a full extra write of the file for
/// multi-connection downloads). Best effort; other filesystems already
/// leave holes.
#[cfg(windows)]
fn set_sparse(f: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    // CTL_CODE(FILE_DEVICE_FILE_SYSTEM, 49, METHOD_BUFFERED, FILE_SPECIAL_ACCESS)
    const FSCTL_SET_SPARSE: u32 = 0x0009_00c4;
    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(
            device: *mut std::ffi::c_void,
            code: u32,
            in_buf: *const std::ffi::c_void,
            in_len: u32,
            out_buf: *mut std::ffi::c_void,
            out_len: u32,
            returned: *mut u32,
            overlapped: *mut std::ffi::c_void,
        ) -> i32;
    }
    let mut returned = 0u32;
    // SAFETY: a valid open file handle; no buffers; synchronous call.
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle().cast(),
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        tracing::debug!(target: "torust::http", "sparse .part: {}", std::io::Error::last_os_error());
    }
}

#[cfg(not(windows))]
fn set_sparse(_f: &std::fs::File) {}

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
    /// The ETag and Last-Modified headers exactly as sent (weak ETags and
    /// unusable dates included), to compare speculative responses with.
    raw_etag: Option<String>,
    raw_last_modified: Option<String>,
    disposition: Option<String>,
    mime: Option<String>,
    /// Request to response headers of the attempt that succeeded.
    ttfb_ms: u64,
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
    send_via(scope::client(), req, origin, url, extra).await
}

async fn send_via(
    client: &reqwest::Client,
    req: &DownloadRequest,
    origin: &url::Url,
    url: &url::Url,
    extra: &HeaderMap,
) -> Result<(reqwest::Response, url::Url), DlError> {
    match tokio::time::timeout(scope::CONNECT_TIMEOUT + READ_IDLE_TIMEOUT, scope::get_following(client, req, origin, url, extra)).await {
        Err(_) => Err(DlError::Timeout),
        Ok(Err(e)) => Err(net_err(e)),
        Ok(Ok((r, u))) if r.status().is_redirection() => {
            let _ = u;
            Err(DlError::Fatal(format!("too many redirects (HTTP {})", r.status().as_u16())))
        }
        Ok(Ok(x)) => Ok(x),
    }
}

/// `bound`: ask only for `[0, bound)` (the probe's share of a zero-RTT
/// start), so its body ends there and the connection is kept for the next
/// segment instead of being dropped mid-stream. The Content-Range still
/// tells the total.
async fn probe_once(req: &DownloadRequest, origin: &url::Url, bound: Option<u64>) -> Result<Probe, DlError> {
    let mut extra = HeaderMap::new();
    let range = match bound {
        Some(b) => HeaderValue::from_str(&format!("bytes=0-{}", b.max(1) - 1)).expect("ascii"),
        None => HeaderValue::from_static("bytes=0-"),
    };
    extra.insert(RANGE, range);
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
            // The whole file, or exactly the bounded share of a larger one.
            Some((0, e, Some(t))) if (e + 1 == t || bound.is_some_and(|b| e + 1 == b && t > b)) && length.is_none_or(|l| l == e + 1) => Some(t),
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
            raw_etag: header_str(h, ETAG),
            raw_last_modified: header_str(h, LAST_MODIFIED),
            disposition: h.get(CONTENT_DISPOSITION).and_then(|v| names::parse_content_disposition(v.as_bytes())),
            mime: header_str(h, CONTENT_TYPE),
            ttfb_ms: 0,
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
        raw_etag: header_str(h, ETAG),
        raw_last_modified: header_str(h, LAST_MODIFIED),
        disposition: h.get(CONTENT_DISPOSITION).and_then(|v| names::parse_content_disposition(v.as_bytes())),
        mime: header_str(h, CONTENT_TYPE),
        ttfb_ms: 0,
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

/// `wave`: the first wave sent with the probe. While it is alive the probe
/// asks only for `[0, chunk)`. Any failed try drops the wave (closing its
/// connections, which a server limiting connections per client counts
/// against us) before the probe is retried alone, for the whole file.
async fn probe(
    req: &DownloadRequest,
    origin: &url::Url,
    opts: &DownloadOptions,
    wave: &mut Vec<Speculative>,
    chunk: u64,
    cancel: &CancellationToken,
) -> Result<Probe, DlError> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let bound = (!wave.is_empty()).then_some(chunk);
        let t0 = Instant::now();
        let r = tokio::select! {
            _ = cancel.cancelled() => return Err(DlError::Cancelled),
            r = probe_once(req, origin, bound) => r,
        };
        if r.is_err() && !wave.is_empty() {
            tracing::debug!(target: "torust::http", "probe failed, dropping the first wave");
            wave.clear();
        }
        match r {
            Ok(mut p) => {
                p.ttfb_ms = t0.elapsed().as_millis() as u64;
                if p.ranged_total.is_none() {
                    // No ranges: each wave request is streaming the whole
                    // file too. Close them now, not after the .part is set up.
                    wave.clear();
                }
                return Ok(p);
            }
            Err(e) if e.retryable() && attempt < SEGMENT_ATTEMPTS.min(opts.max_retries.max(1)) => {
                sleep_or_cancel(backoff(attempt, &e), cancel).await?;
            }
            Err(e) => return Err(e),
        }
    }
}

/// What a link gives before it is queued (an app's add preview).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInfo {
    /// None when the server sends no length (chunked body).
    pub size: Option<u64>,
    /// The server answered a byte range: pausing keeps the progress.
    pub resumable: bool,
    /// The name the download would get: `req.filename`, else
    /// Content-Disposition, else the final URL, plus a MIME extension.
    pub name: String,
}

/// One request for the first byte (redirects followed): size, ranges and
/// name, without reading the body. No retries; the caller shows the error.
pub async fn peek(req: &DownloadRequest) -> Result<LinkInfo, DlError> {
    let origin = req.validate().map_err(|e| DlError::Fatal(e.to_string()))?;
    let p = probe_once(req, &origin, Some(1)).await?;
    let name = names::choose_name(req.filename.as_deref(), p.disposition.as_deref(), Some(&p.final_url), p.mime.as_deref());
    Ok(LinkInfo { size: p.total(), resumable: p.ranged_total.is_some(), name })
}

// --- zero-RTT start ----------------------------------------------------------

/// A spawned request that is aborted (and its connection closed) when
/// dropped.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The answer, and when its headers arrived.
type SpecResult = (Result<(reqwest::Response, url::Url), DlError>, Instant);

/// One speculative ranged GET sent together with the probe, before the
/// size, name or validator are known. Nothing about it is trusted until
/// `accept_speculative` has compared it with the probe.
struct Speculative {
    /// The inclusive range asked for.
    start: u64,
    end_incl: u64,
    sent: Instant,
    task: AbortOnDrop<SpecResult>,
}

/// What a speculative response must match: the probe's answer.
struct SpecCheck {
    final_url: url::Url,
    total: u64,
    raw_etag: Option<String>,
    raw_last_modified: Option<String>,
    /// The probe had a usable validator (strong ETag or Last-Modified).
    /// Without one nothing ties a range to the probe's version of the file
    /// but its size, so no speculative answer is used.
    validated: bool,
}

/// TORUST_SPEC=0 turns the first wave off (for A/B benchmarks).
fn spec_enabled() -> bool {
    static E: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *E.get_or_init(|| std::env::var("TORUST_SPEC").map(|v| v != "0").unwrap_or(true))
}

/// First-wave chunk size (TORUST_SPEC_CHUNK_KB overrides it, for tuning).
fn spec_chunk() -> u64 {
    static C: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *C.get_or_init(|| {
        std::env::var("TORUST_SPEC_CHUNK_KB")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(|kb| (kb * 1024).clamp(64 * 1024, 64 * 1024 * 1024))
            .unwrap_or(SPEC_CHUNK)
    })
}

/// Send requests 1..k of the first wave (`[i*c, (i+1)*c-1]`), one per
/// connection, spread over the bonded paths like the segments will be.
fn launch_speculative(req: &DownloadRequest, origin: &url::Url, paths: &[scope::Path], k: usize, c: u64) -> Vec<Speculative> {
    (1..k as u64)
        .map(|i| {
            let (start, end_incl) = (i * c, (i + 1) * c - 1);
            let client = paths[i as usize % paths.len()].client.clone();
            let (req, origin) = (req.clone(), origin.clone());
            let task = tokio::spawn(async move {
                let mut extra = HeaderMap::new();
                extra.insert(RANGE, HeaderValue::from_str(&format!("bytes={start}-{end_incl}")).expect("ascii"));
                let r = send_via(&client, &req, &origin, &origin, &extra).await;
                (r, Instant::now())
            });
            Speculative { start, end_incl, sent: Instant::now(), task: AbortOnDrop(task) }
        })
        .collect()
}

/// Same resource as the probe's: scheme, host, port and path (a signed
/// redirect's query may differ per request).
fn same_resource(a: &url::Url, b: &url::Url) -> bool {
    a.scheme() == b.scheme() && a.host_str() == b.host_str() && a.port_or_known_default() == b.port_or_known_default() && a.path() == b.path()
}

/// A speculative response is used only when it is exactly the asked range
/// of the very file the probe saw: 206, Content-Range start = asked start and
/// end = asked end (or the last byte, when the ask ran past it), the probe's
/// complete length, Content-Length (if any) matching, the probe's final URL,
/// and the probe's ETag (strong only) and Last-Modified, byte for byte. Never
/// when the probe had no validator.
fn accept_speculative(chk: &SpecCheck, start: u64, end_incl: u64, resp: &reqwest::Response, url: &url::Url) -> bool {
    if !chk.validated || resp.status().as_u16() != 206 || !same_resource(url, &chk.final_url) || start >= chk.total {
        return false;
    }
    let h = resp.headers();
    let want_end = end_incl.min(chk.total - 1);
    let len = header_str(h, CONTENT_LENGTH).map(|v| v.parse::<u64>().ok());
    match header_str(h, CONTENT_RANGE).and_then(|v| parse_content_range(&v)) {
        Some((s, e, Some(t))) if s == start && e == want_end && t == chk.total => {}
        _ => return false,
    }
    match len {
        None => {}
        Some(Some(l)) if l == want_end - start + 1 => {}
        _ => return false,
    }
    let etag = header_str(h, ETAG);
    if etag.as_deref().is_some_and(|e| e.starts_with("W/")) || chk.raw_etag.as_deref().is_some_and(|e| e.starts_with("W/")) {
        return false;
    }
    etag == chk.raw_etag && header_str(h, LAST_MODIFIED) == chk.raw_last_modified
}

/// True when a sidecar of this URL sits under the name this download will
/// most likely get: then the start resumes and a speculative wave would only
/// waste requests.
fn may_resume(req: &DownloadRequest, origin: &url::Url, opts: &DownloadOptions) -> bool {
    let base = match &opts.name {
        Some(n) => names::sanitize_filename(n),
        None => names::choose_name(req.filename.as_deref(), None, Some(origin), req.mime.as_deref()),
    };
    (0..4).any(|n| {
        let p = opts.dir.join(names::numbered(&base, n));
        Sidecar::load(&names::sidecar_path(&p)).is_some_and(|sc| sc.url == origin.as_str())
    })
}

// --- segments ----------------------------------------------------------------

struct Seg {
    start: u64,
    pos: AtomicU64,
    end: AtomicU64,
    /// Bumped on every new request, so speed samples start over.
    opened: AtomicU64,
    /// Set by the scheduler: drop this connection and open a new one.
    reconnect: AtomicBool,
    restarts: AtomicU32,
    /// Milliseconds from request to response headers of the current
    /// connection (TTFB_UNKNOWN while waiting).
    ttfb_ms: AtomicU64,
    /// Index into Ctx::paths (which interface this segment uses).
    path: AtomicUsize,
}

impl Seg {
    fn new(start: u64, pos: u64, end: u64) -> Arc<Self> {
        Arc::new(Self {
            start,
            pos: AtomicU64::new(pos),
            end: AtomicU64::new(end),
            opened: AtomicU64::new(0),
            reconnect: AtomicBool::new(false),
            restarts: AtomicU32::new(0),
            ttfb_ms: AtomicU64::new(TTFB_UNKNOWN),
            path: AtomicUsize::new(0),
        })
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

/// Speed-aware split. `segs` is (pos, end, bytes/s) of running segments;
/// `fresh` is what a new connection should get (the median); `dead` is how
/// long a new connection takes before it moves at that speed (handshakes,
/// request, slow start). Picks the segment that would finish last and cuts
/// it where both connections end together: the new one gets
/// (rem - v·dead)·fresh/(v+fresh), the owner keeps the rest. None when that
/// saves less than STEAL_MIN_SECONDS or a side would drop under MIN_STEAL.
pub fn pick_steal_timed(segs: &[(u64, u64, f64)], fresh: f64, dead: f64) -> Option<(usize, u64)> {
    let fresh = fresh.max(1.0);
    let dead = dead.max(0.0);
    let eta = |&(p, e, v): &(u64, u64, f64)| e.saturating_sub(p) as f64 / v.max(1.0);
    let (i, seg) = segs.iter().enumerate().max_by(|a, b| eta(a.1).total_cmp(&eta(b.1)))?;
    let (pos, end, v) = *seg;
    let v = v.max(1.0);
    let rem = end.saturating_sub(pos);
    if rem < 2 * MIN_STEAL || eta(seg) < STEAL_MIN_SECONDS {
        return None;
    }
    let give = (rem as f64 - v * dead) * fresh / (v + fresh);
    if give < MIN_STEAL as f64 {
        return None;
    }
    let keep = (rem - give as u64).clamp(MIN_STEAL, rem - MIN_STEAL);
    if eta(seg) - keep as f64 / v < STEAL_MIN_SECONDS {
        return None;
    }
    Some((i, pos + keep))
}

/// Samples a connection gets before its speed is judged: SLOW_AFTER_SAMPLES,
/// or SLOW_GRACE_TTFB times its time to first byte (at most
/// SLOW_GRACE_MAX_MS; 10 s while the headers are still on the way).
fn slow_after_samples(ttfb_ms: u64) -> u32 {
    let per = SAMPLE_EVERY.as_millis() as u64;
    let ms = if ttfb_ms == TTFB_UNKNOWN { 10_000 } else { ttfb_ms.saturating_mul(SLOW_GRACE_TTFB).min(SLOW_GRACE_MAX_MS) };
    (ms.div_ceil(per) as u32).max(SLOW_AFTER_SAMPLES)
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Per-connection speed, sampled by the scheduler.
#[derive(Default, Clone, Copy)]
struct Rate {
    opened: u64,
    last_pos: u64,
    ewma: f64,
    samples: u32,
}

struct Ctx {
    req: DownloadRequest,
    origin: url::Url,
    /// Where range requests go: the probe's final URL, re-resolved from
    /// `origin` when a signed redirect target expires.
    url: Mutex<url::Url>,
    file: Arc<std::fs::File>,
    /// Held around each write to `file`. Many workers writing one file at
    /// once all queue on its inode lock in the kernel, which spins: 4.4 s
    /// of system time per GiB on 12 threads against 0.9 s on one (S1).
    /// Waiting here parks the thread instead.
    write_lock: Mutex<()>,
    /// When the transfer started, and the bytes done then (a resume).
    t0: Instant,
    bytes0: u64,
    total: u64,
    validator: Option<Validator>,
    progress: Arc<Progress>,
    limiter: Arc<Limiter>,
    retries_left: AtomicU32,
    /// Segment workers alive, waiting out a retry included.
    workers: AtomicUsize,
    /// The probe's time to first byte (for segments that start on it).
    probe_ttfb_ms: u64,
    /// One client per bonded interface (or just the default one).
    paths: Vec<scope::Path>,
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

async fn open_range(ctx: &Ctx, path: usize, pos: u64, end: u64) -> Result<reqwest::Response, DlError> {
    let client = &ctx.paths[path % ctx.paths.len()].client;
    let mut extra = HeaderMap::new();
    let v = format!("bytes={}-{}", pos, end - 1);
    extra.insert(RANGE, HeaderValue::from_str(&v).expect("ascii"));
    if let Some(val) = &ctx.validator {
        extra.insert(IF_RANGE, val.header());
    }
    let url = ctx.url.lock().clone();
    let (mut resp, _) = send_via(client, &ctx.req, &ctx.origin, &url, &extra).await?;
    if matches!(resp.status().as_u16(), 401 | 403 | 404 | 410) && url != ctx.origin {
        // Presigned redirect targets (S3, CDN tokens) expire. Go through the
        // origin again for a fresh one; If-Range and the total below still
        // check that it is the same file.
        drop(resp);
        let (r, fresh) = send_via(client, &ctx.req, &ctx.origin, &ctx.origin, &extra).await?;
        tracing::debug!(target: "torust::http", "range request refused, re-resolved through the original URL");
        *ctx.url.lock() = fresh;
        resp = r;
    }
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
        if seg.reconnect.swap(false, SeqCst) {
            // Keep this chunk (it is valid), then reconnect.
            write_chunk(ctx, seg, &chunk)?;
            return Err(DlError::Reconnect);
        }
        if write_chunk(ctx, seg, &chunk)? {
            return Ok(());
        }
    }
}

/// Writes `chunk` at the segment's position. True when the segment is done
/// (its end may have moved down under a steal).
fn write_chunk(ctx: &Ctx, seg: &Seg, chunk: &[u8]) -> Result<bool, DlError> {
    {
        let mut off = 0usize;
        while off < chunk.len() {
            let pos = seg.pos.load(SeqCst);
            let end = seg.end.load(SeqCst);
            if pos >= end {
                return Ok(true);
            }
            let n = (chunk.len() - off).min(MAX_WRITE).min((end - pos) as usize);
            {
                let _w = ctx.write_lock.lock();
                write_at(&ctx.file, &chunk[off..off + n], pos)?;
            }
            seg.pos.store(pos + n as u64, SeqCst);
            ctx.progress.add(n as u64);
            if ctx.paths.len() > 1 {
                ctx.progress.add_path(seg.path.load(SeqCst), n as u64);
            }
            off += n;
        }
    }
    Ok(false)
}

/// A response a segment starts with instead of opening its own request.
enum First {
    /// The probe's body (bytes from 0, capped at the segment's end).
    Probe(reqwest::Response),
    /// A first-wave request still in flight; checked before use.
    Spec(Speculative, Arc<SpecCheck>),
}

/// Wait for a speculative response and keep it (with its time to first
/// byte) only if it passes `accept_speculative`; anything else is dropped
/// (connection closed). A 429/503 comes back as that error, so the worker
/// backs off (or yields) instead of asking again at once.
async fn take_speculative(sp: Speculative, chk: &SpecCheck, cancel: &CancellationToken) -> Result<Option<(reqwest::Response, u64)>, DlError> {
    let Speculative { start, end_incl, sent, mut task } = sp;
    let got = tokio::select! {
        _ = cancel.cancelled() => return Err(DlError::Cancelled),
        r = &mut task.0 => r,
    };
    Ok(match got {
        Ok((Ok((resp, url)), at)) if accept_speculative(chk, start, end_incl, &resp, &url) => {
            Some((resp, at.saturating_duration_since(sent).as_millis() as u64))
        }
        Ok((Ok((resp, _)), _)) if matches!(resp.status().as_u16(), 429 | 503) => return Err(status_err(&resp)),
        Ok((Ok((resp, _)), _)) => {
            tracing::debug!(target: "torust::http", "speculative range at {start} not used (HTTP {})", resp.status().as_u16());
            None
        }
        Ok((Err(e), _)) => {
            tracing::debug!(target: "torust::http", "speculative range at {start} failed: {e}");
            None
        }
        Err(_) => None,
    })
}

async fn segment_worker(ctx: Arc<Ctx>, seg: Arc<Seg>, first: Option<First>, cancel: CancellationToken) -> Result<(), DlError> {
    struct Alive<'a>(&'a AtomicUsize);
    impl Drop for Alive<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, SeqCst);
        }
    }
    ctx.workers.fetch_add(1, SeqCst);
    let _alive = Alive(&ctx.workers);
    let mut first = first;
    let mut attempt = 0u32;
    // Where the last error happened: progress since then earns the retries back.
    let mut last_fail_pos = seg.pos.load(SeqCst);
    loop {
        if seg.remaining() == 0 {
            return Ok(());
        }
        let _conn = ConnGuard::new(&ctx.progress);
        seg.opened.fetch_add(1, SeqCst);
        seg.reconnect.store(false, SeqCst);
        seg.ttfb_ms.store(TTFB_UNKNOWN, SeqCst);
        // Set when this try streams an accepted speculative answer.
        let spec_used = AtomicBool::new(false);
        let pos_before = seg.pos.load(SeqCst);
        let r = async {
            let t0 = Instant::now();
            let ready = match first.take() {
                Some(First::Probe(r)) => {
                    seg.ttfb_ms.store(ctx.probe_ttfb_ms, SeqCst);
                    Some(r)
                }
                Some(First::Spec(sp, chk)) => match take_speculative(sp, &chk, &cancel).await? {
                    Some((r, ttfb)) => {
                        seg.ttfb_ms.store(ttfb, SeqCst);
                        spec_used.store(true, SeqCst);
                        Some(r)
                    }
                    None => {
                        // Measure the real connection below, and restart its
                        // speed samples (the wait was not its time).
                        seg.opened.fetch_add(1, SeqCst);
                        None
                    }
                },
                None => None,
            };
            let t0 = if ready.is_some() { t0 } else { Instant::now() };
            let resp = match ready {
                Some(r) => r,
                None => {
                    let (pos, end) = (seg.pos.load(SeqCst), seg.end.load(SeqCst));
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(DlError::Cancelled),
                        r = open_range(&ctx, seg.path.load(SeqCst), pos, end) => r?,
                    }
                }
            };
            if seg.ttfb_ms.load(SeqCst) == TTFB_UNKNOWN {
                seg.ttfb_ms.store(t0.elapsed().as_millis() as u64, SeqCst);
            }
            pump_segment(&ctx, &seg, resp, &cancel).await
        }
        .await;
        drop(_conn);
        match r {
            Ok(()) => return Ok(()),
            Err(DlError::Reconnect) => continue,
            // An accepted speculative answer that broke before its first
            // byte (the server closed it while it waited for the probe):
            // like a rejected one, fetch the range anew, at no retry cost.
            Err(e) if e.retryable() && !matches!(e, DlError::Status { .. }) && spec_used.load(SeqCst) && seg.pos.load(SeqCst) == pos_before => {
                tracing::debug!(target: "torust::http", "speculative range at {pos_before} broke before data: {e}");
                continue;
            }
            // Other workers are around (downloading, or waiting to retry
            // too): give the segment back and let the scheduler pace the
            // retries, instead of each one hammering a server that limits
            // connections or requests on its own.
            Err(DlError::Status { code: 429 | 503, .. }) if ctx.workers.load(SeqCst) > 1 => return Err(DlError::Yield),
            Err(e) if e.retryable() => {
                let pos = seg.pos.load(SeqCst);
                // A connection that moved REFILL_AFTER since its last error
                // worked fine for a while: a fresh failure is a new incident,
                // not one more retry of the same one.
                let progressed = pos >= last_fail_pos + REFILL_AFTER;
                last_fail_pos = pos;
                if progressed {
                    attempt = 0;
                }
                attempt += 1;
                let had_budget = progressed || ctx.retries_left.fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_ok();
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
    /// `durable`: fdatasync the data first, so the sidecar never claims
    /// bytes the disk lacks even after a power cut. The periodic save (off the
    /// scheduler loop) asks for it every DURABLE_EVERY, the last save of a
    /// stopped download always; the up-front writes claim nothing.
    fn job(&self, file: &Arc<std::fs::File>, segs: Vec<SegState>, durable: bool) -> impl FnOnce() -> std::io::Result<()> + Send + 'static {
        let mut s = self.base.clone();
        s.segments = segs;
        s.segments.sort_by_key(|x| x.start);
        let path = self.path.clone();
        let file = file.clone();
        move || {
            if durable {
                file.sync_data()?;
            }
            write_sidecar(&path, &s)
        }
    }

    async fn flush(&self, file: &Arc<std::fs::File>, segs: Vec<SegState>, durable: bool) -> Result<(), DlError> {
        tokio::task::spawn_blocking(self.job(file, segs, durable)).await.map_err(|e| DlError::Io(e.to_string()))??;
        Ok(())
    }
}

/// `firsts[i]` is what segment i starts with; segments from `queued` start
/// only as connections free up (at most `cap` run at once), in order.
type Workers = tokio::task::JoinSet<(usize, Result<(), DlError>)>;

/// Put one more connection to work: a segment given back (or not started
/// yet) first, else a split of the one that would finish last. False when
/// nothing is worth splitting. `merge`: the server has refused connections;
/// such servers often cap requests per second too (nginx limit_req), so a
/// queued range takes every queued range right after it, and one accepted
/// request covers the lot.
#[allow(clippy::too_many_arguments)]
fn fill_slot(
    ctx: &Arc<Ctx>,
    segs: &mut Vec<Arc<Seg>>,
    rates: &mut Vec<Rate>,
    active: &mut HashSet<usize>,
    orphans: &mut Vec<usize>,
    set: &mut Workers,
    workers_cancel: &CancellationToken,
    merge: bool,
) -> bool {
    if merge {
        // The lowest one first: it takes the whole run after it.
        orphans.sort_by_key(|o| std::cmp::Reverse(segs[*o].pos.load(SeqCst)));
    }
    if let Some(o) = orphans.pop() {
        if merge {
            loop {
                let end = segs[o].end.load(SeqCst);
                let Some(k) = orphans.iter().position(|b| segs[*b].pos.load(SeqCst) == end && segs[*b].remaining() > 0) else { break };
                let b = orphans.remove(k);
                segs[o].end.store(segs[b].end.load(SeqCst), SeqCst);
                segs[b].end.store(end, SeqCst);
            }
        }
        let (c, s2, tok) = (ctx.clone(), segs[o].clone(), workers_cancel.clone());
        rates[o] = Rate::default();
        set.spawn(async move { (o, segment_worker(c, s2, None, tok).await) });
        active.insert(o);
        return true;
    }
    // Work stealing: split the segment that would finish last.
    let idx: Vec<usize> = active.iter().copied().collect();
    let speeds: Vec<f64> = idx.iter().map(|j| rates[*j].ewma).collect();
    // A new connection's speed: the median of those past their
    // ramp-up (of all moving ones early on).
    let settled: Vec<f64> = idx
        .iter()
        .filter(|j| rates[**j].samples >= slow_after_samples(segs[**j].ttfb_ms.load(SeqCst)) && rates[**j].ewma > 0.0)
        .map(|j| rates[*j].ewma)
        .collect();
    let known: Vec<f64> = speeds.iter().copied().filter(|v| *v > 0.0).collect();
    let fresh = if !settled.is_empty() { median(settled) } else if known.is_empty() { 0.0 } else { median(known) };
    // Connections still ramping up are counted at that speed (at
    // least), or every split would be split again right away.
    let views: Vec<(u64, u64, f64)> = idx
        .iter()
        .zip(&speeds)
        .map(|(j, v)| {
            let ramping = rates[*j].samples < slow_after_samples(segs[*j].ttfb_ms.load(SeqCst));
            // Past it, a stalled one (0 B/s) is the first to split.
            let v = if ramping { v.max(fresh) } else { *v };
            (segs[*j].pos.load(SeqCst), segs[*j].end.load(SeqCst), v)
        })
        .collect();
    // A new connection moves nothing for about its time to first byte,
    // then ramps up for a few more round trips. Every connection so far,
    // finished ones included.
    let ttfbs: Vec<f64> = segs
        .iter()
        .map(|s| s.ttfb_ms.load(SeqCst))
        .filter(|t| *t != TTFB_UNKNOWN)
        .map(|t| t as f64 / 1000.0)
        .collect();
    let dead = STEAL_DEAD_TTFB * median(ttfbs);
    let pick = if fresh > 0.0 {
        pick_steal_timed(&views, fresh, dead)
    } else {
        // No per-connection speed yet (the first samples only set a
        // baseline, so a transfer under about a second has none). Assume
        // the bytes moved so far were shared evenly: plain halving here
        // split a 1 GiB local download into ~35 tail requests down to
        // 280 KB, dropping ~65 MB mid-body (S1).
        let moved = ctx.progress.downloaded().saturating_sub(ctx.bytes0) as f64;
        let secs = ctx.t0.elapsed().as_secs_f64();
        let per = if secs > 0.0 { moved / secs / (idx.len().max(1) as f64) } else { 0.0 };
        if per >= 1.0 {
            let even: Vec<(u64, u64, f64)> = views.iter().map(|(p, e, _)| (*p, *e, per)).collect();
            pick_steal_timed(&even, per, dead)
        } else {
            pick_steal(&views.iter().map(|(p, e, _)| (*p, *e)).collect::<Vec<_>>())
        }
    };
    if let Some((k, mid)) = pick {
        let victim = &segs[idx[k]];
        let old_end = victim.end.load(SeqCst);
        // Only if the victim has not passed the split meanwhile.
        if victim.pos.load(SeqCst) + MIN_STEAL <= mid && old_end > mid {
            victim.end.store(mid, SeqCst);
            let ns = Seg::new(mid, mid, old_end);
            let mut load = vec![0usize; ctx.paths.len()];
            for j in active.iter() {
                let n = load.len();
                load[segs[*j].path.load(SeqCst) % n] += 1;
            }
            let best = (0..load.len()).min_by_key(|p| load[*p]).unwrap_or(0);
            ns.path.store(best, SeqCst);
            segs.push(ns.clone());
            rates.push(Rate::default());
            let j = segs.len() - 1;
            let (c, tok) = (ctx.clone(), workers_cancel.clone());
            set.spawn(async move { (j, segment_worker(c, ns, None, tok).await) });
            active.insert(j);
            return true;
        }
    }
    false
}

async fn run_segmented(
    ctx: Arc<Ctx>,
    segs: Vec<Arc<Seg>>,
    firsts: Vec<Option<First>>,
    queued: Vec<usize>,
    cap: usize,
    sidecar: &SidecarWriter,
    cancel: &CancellationToken,
) -> Result<(), DlError> {
    let mut segs = segs;
    let workers_cancel = cancel.child_token();
    let mut set: Workers = tokio::task::JoinSet::new();
    let mut active: HashSet<usize> = HashSet::new();
    let mut firsts = firsts;
    firsts.resize_with(segs.len(), || None);
    // Segments given back after a 503/429 or not started yet: the next free
    // connection takes one (from the end) before splitting anything.
    let mut orphans: Vec<usize> = queued.iter().rev().copied().filter(|i| segs[*i].remaining() > 0).collect();
    let cap = cap.max(1);
    for (i, s) in segs.iter().enumerate() {
        if s.remaining() == 0 || queued.contains(&i) {
            continue;
        }
        let f = firsts[i].take();
        let (c, s2, tok) = (ctx.clone(), s.clone(), workers_cancel.clone());
        set.spawn(async move { (i, segment_worker(c, s2, f, tok).await) });
        active.insert(i);
    }
    while active.len() < cap {
        let Some(o) = orphans.pop() else { break };
        let (c, s2, tok) = (ctx.clone(), segs[o].clone(), workers_cancel.clone());
        set.spawn(async move { (o, segment_worker(c, s2, None, tok).await) });
        active.insert(o);
    }
    drop(firsts);
    let mut fatal: Option<DlError> = None;
    let mut tick = tokio::time::interval(SIDECAR_EVERY);
    tick.tick().await;
    let mut sample = tokio::time::interval(SAMPLE_EVERY);
    sample.tick().await;
    let mut rates: Vec<Rate> = vec![Rate::default(); segs.len()];
    // After a 503/429 the connection count drops to what the server
    // accepted, then grows back one at a time (see REGROW_FIRST).
    let ceiling = cap;
    let mut cap = cap;
    let mut regrow_wait = REGROW_FIRST;
    let mut last_yield: Option<Instant> = None;
    let mut last_regrow: Option<Instant> = None;
    let mut last_done: Option<Instant> = None;
    let mut lag_tries = 0u32;
    let mut hold_until: Option<Instant> = None;
    let mut refused = false;
    let mut saving: Option<tokio::task::JoinHandle<std::io::Result<()>>> = None;
    let mut last_durable = Instant::now();
    loop {
        tokio::select! {
            // With every worker gone but a retry pending, wait for the retry.
            joined = set.join_next(), if !set.is_empty() || hold_until.is_none() || fatal.is_some() || cancel.is_cancelled() => {
                let Some(joined) = joined else { break };
                let (i, res) = joined.map_err(|e| DlError::Fatal(format!("worker crashed: {e}")))?;
                active.remove(&i);
                let free = match res {
                    Ok(()) => {
                        last_done = Some(Instant::now());
                        lag_tries = 0;
                        true
                    }
                    Err(DlError::Yield) => {
                        orphans.push(i);
                        refused = true;
                        let now = Instant::now();
                        // Not while a grown count is on trial: then the
                        // refusal is the answer.
                        let trial = last_regrow.is_some();
                        if !trial && lag_tries < LAG_TRIES && last_done.is_some_and(|t| now.duration_since(t) < LAG_WINDOW) {
                            hold_until = Some(now + LAG_RETRY * (1 << lag_tries));
                            lag_tries += 1;
                            tracing::debug!(target: "torust::http", "refused right after a segment finished, trying again shortly");
                        } else {
                            cap = active.len().max(1);
                            // The extra connection was refused as well: wait
                            // longer before the next one.
                            if last_regrow.is_some_and(|t| now.duration_since(t) < regrow_wait) {
                                regrow_wait = (regrow_wait * 2).min(REGROW_MAX);
                                last_regrow = None;
                            }
                            last_yield = Some(now);
                            tracing::debug!(target: "torust::http", "server limits connections, keeping {cap}");
                        }
                        if active.is_empty() && hold_until.is_none() {
                            // Nobody left to hand it to: retry it after a pause.
                            hold_until = Some(now + ALONE_RETRY);
                        }
                        false
                    }
                    Err(DlError::Cancelled) => false,
                    Err(e) => {
                        if fatal.is_none() {
                            fatal = Some(e);
                            workers_cancel.cancel();
                        }
                        false
                    }
                };
                if !free || fatal.is_some() || cancel.is_cancelled() || active.len() >= cap || hold_until.is_some() {
                    continue;
                }
                fill_slot(&ctx, &mut segs, &mut rates, &mut active, &mut orphans, &mut set, &workers_cancel, refused);
            }
            // Stopped while waiting to retry with no worker left: end now.
            _ = cancel.cancelled(), if hold_until.is_some() && set.is_empty() => {
                hold_until = None;
            }
            _ = async { tokio::time::sleep_until(hold_until.unwrap().into()).await }, if hold_until.is_some() => {
                hold_until = None;
                if fatal.is_none() && !cancel.is_cancelled() {
                    while active.len() < cap && fill_slot(&ctx, &mut segs, &mut rates, &mut active, &mut orphans, &mut set, &workers_cancel, refused) {}
                }
            }
            _ = sample.tick() => {
                if fatal.is_none() && !cancel.is_cancelled() {
                    let now = Instant::now();
                    // A grown count that drew no refusal: the next one may
                    // come soon again.
                    if last_regrow.is_some_and(|t| now.duration_since(t) >= regrow_wait && last_yield.is_none_or(|y| y < t)) {
                        regrow_wait = REGROW_FIRST;
                        last_regrow = None;
                    }
                    if cap < ceiling
                        && active.len() >= cap
                        && last_yield.is_some_and(|y| now.duration_since(y) >= regrow_wait)
                        && last_regrow.is_none_or(|t| now.duration_since(t) >= regrow_wait)
                    {
                        cap += 1;
                        last_regrow = Some(now);
                        tracing::debug!(target: "torust::http", "trying {cap} connections again");
                    }
                    // Slots left free (a grown count) on a server that
                    // refused us: fill them. Elsewhere a slot is filled when
                    // a segment ends, as before.
                    while refused && hold_until.is_none() && active.len() < cap && fill_slot(&ctx, &mut segs, &mut rates, &mut active, &mut orphans, &mut set, &workers_cancel, refused) {}
                }
                let dt = SAMPLE_EVERY.as_secs_f64();
                for &j in &active {
                    let s = &segs[j];
                    let (opened, pos) = (s.opened.load(SeqCst), s.pos.load(SeqCst));
                    let r = &mut rates[j];
                    if r.opened != opened {
                        *r = Rate { opened, last_pos: pos, ewma: 0.0, samples: 0 };
                        continue;
                    }
                    let inst = pos.saturating_sub(r.last_pos) as f64 / dt;
                    r.ewma = if r.samples == 0 { inst } else { 0.6 * r.ewma + 0.4 * inst };
                    r.samples += 1;
                    r.last_pos = pos;
                }
                // Slow connections reconnect, unless the limiter is what
                // holds everyone back.
                if active.len() >= 3 && ctx.limiter.rate().is_none() {
                    let judged = |j: usize| rates[j].samples >= slow_after_samples(segs[j].ttfb_ms.load(SeqCst));
                    let ready: Vec<f64> = active.iter().filter(|j| judged(**j)).map(|j| rates[*j].ewma).collect();
                    if ready.len() >= 3 {
                        let med = median(ready);
                        // What a new connection loses before it moves (see
                        // the steal below).
                        let ttfbs: Vec<f64> = segs.iter().map(|s| s.ttfb_ms.load(SeqCst)).filter(|t| *t != TTFB_UNKNOWN).map(|t| t as f64 / 1000.0).collect();
                        let dead = STEAL_DEAD_TTFB * median(ttfbs);
                        for &j in &active {
                            let (s, r) = (&segs[j], &rates[j]);
                            let left = s.remaining() as f64;
                            if judged(j)
                                && r.ewma < SLOW_FRACTION * med
                                && left / r.ewma.max(1.0) - (dead + left / med.max(1.0)) >= SLOW_MIN_SAVING
                                && s.restarts.load(SeqCst) < SLOW_RESTARTS
                            {
                                s.restarts.fetch_add(1, SeqCst);
                                s.reconnect.store(true, SeqCst);
                                tracing::debug!(target: "torust::http", "reconnecting a slow connection ({:.0} KB/s vs median {:.0} KB/s)", r.ewma / 1e3, med / 1e3);
                            }
                        }
                    }
                }
            }
            // Off the loop: a slow disk must not keep free slots empty.
            // One at a time (they share the .tmp name); a tick that finds
            // the last one still running skips.
            _ = tick.tick() => {
                if let Some(h) = &saving {
                    if !h.is_finished() {
                        continue;
                    }
                }
                if let Some(h) = saving.take() {
                    h.await.map_err(|e| DlError::Io(e.to_string()))??;
                }
                let st: Vec<SegState> = segs.iter().map(|s| s.state()).collect();
                let durable = last_durable.elapsed() >= DURABLE_EVERY;
                if durable {
                    last_durable = Instant::now();
                }
                saving = Some(tokio::task::spawn_blocking(sidecar.job(&ctx.file, st, durable)));
            }
        }
    }
    // Finish the periodic write before the last one (or the caller's
    // removal of the sidecar) so it can't land after them.
    if let Some(h) = saving.take() {
        h.await.map_err(|e| DlError::Io(e.to_string()))??;
    }
    let st: Vec<SegState> = segs.iter().map(|s| s.state()).collect();
    let all_done = st.iter().all(|s| s.pos >= s.end);
    if let Some(e) = fatal {
        sidecar.flush(&ctx.file, st, true).await?;
        return Err(e);
    }
    if cancel.is_cancelled() && !all_done {
        sidecar.flush(&ctx.file, st, true).await?;
        return Err(DlError::Cancelled);
    }
    if !all_done {
        sidecar.flush(&ctx.file, st, true).await?;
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
            empty(file)?;
            progress.set_downloaded(0);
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

/// Open (or create) the `.part` and take an exclusive lock on it, so a
/// second process (the app and `torust get`) can never write the same file.
/// Truncates only once the lock is held.
fn open_part(path: &Path, truncate: bool) -> Result<std::fs::File, DlError> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o644);
    }
    let f = o.open(path)?;
    match f.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            return Err(DlError::Fatal(format!("{name} is in use by another torust download")));
        }
        Err(std::fs::TryLockError::Error(e)) => {
            // Filesystems without locks (some network mounts): go on unlocked.
            tracing::debug!(target: "torust::http", "no lock on the .part: {e}");
        }
    }
    if truncate {
        empty(&f)?;
    }
    Ok(f)
}

/// Truncate to 0, but only a file that has bytes. On ext4 any truncate to
/// 0 (an already empty file included) marks the file for the
/// "replace via truncate" heuristic, which makes the last close() write
/// all its data out: 2 s for 1 GiB on the benchmark box (S2), on the
/// exit path.
fn empty(f: &std::fs::File) -> std::io::Result<()> {
    if f.metadata()?.len() > 0 {
        f.set_len(0)?;
    }
    Ok(())
}

/// Run blocking file work off the async workers (fsync of GBs to a slow
/// disk can take many seconds).
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, DlError> + Send + 'static) -> Result<T, DlError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| DlError::Io(e.to_string()))?
}

/// Pick the file name and reserve it. A leftover sidecar for this same URL
/// under the natural name or one of its numbered variants ("x (1).bin") is
/// taken over (resumed) rather than numbered past.
fn pick_name(req: &DownloadRequest, origin: &url::Url, probe: &Probe, opts: &DownloadOptions) -> Result<(String, Reservation), DlError> {
    if let Some(fixed) = &opts.name {
        let name = names::sanitize_filename(fixed);
        let p = opts.dir.join(&name);
        // Never take over another download's partial data.
        let part = names::part_path(&p);
        let side = names::sidecar_path(&p);
        if part.exists() || side.exists() {
            let ours = Sidecar::load(&side).is_some_and(|sc| sc.url == origin.as_str());
            if !ours {
                return Err(DlError::Fatal(format!("{name}.part belongs to another download; pick another name")));
            }
        }
        let r = Reservation::take(p).ok_or_else(|| DlError::Fatal(format!("{name} is already downloading")))?;
        return Ok((name, r));
    }
    let mime = probe.mime.as_deref().or(req.mime.as_deref());
    let base = names::choose_name(req.filename.as_deref(), probe.disposition.as_deref(), Some(&probe.final_url), mime);
    for n in 0..10_000 {
        let cand = names::numbered(&base, n);
        let p = opts.dir.join(&cand);
        let side = names::sidecar_path(&p);
        let has_partial = side.exists() || names::part_path(&p).exists();
        if !has_partial {
            if p.exists() {
                continue;
            }
            // The first free slot: unique_name below picks it anyway.
            break;
        }
        if p.exists() {
            continue;
        }
        if Sidecar::load(&side).is_some_and(|sc| sc.url == origin.as_str()) {
            if let Some(r) = Reservation::take(p) {
                return Ok((cand, r));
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
    let mut changed = 0;
    let mut restarted = false;
    let mut single = false;
    let mut last_total: Option<u64> = None;
    let mut fixed: Option<String> = opts.name.clone();
    loop {
        let mut o = opts.clone();
        o.name = fixed.clone();
        match attempt(req, &origin, &o, progress, cancel, single, restarted).await {
            Err(DlError::Changed) if changed < 3 => {
                changed += 1;
                restarted = true;
                let total = progress.total();
                if changed >= 2 && !single && total.is_some() && total == last_total {
                    // The same size every time but the validator never holds:
                    // mirrors whose backends send different ETags. One stream
                    // needs no validator.
                    single = true;
                    tracing::info!(target: "torust::http", "{}: validator keeps changing at the same size, using one connection", origin.host_str().unwrap_or(""));
                } else {
                    tracing::info!(target: "torust::http", "{}: file changed on the server, restarting", origin.host_str().unwrap_or(""));
                }
                last_total = total;
            }
            Err(DlError::RangesBroken) if !single => {
                single = true;
                restarted = true;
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
    let paths = scope::paths();
    // Zero-RTT start: the first wave of ranged requests goes out with the
    // probe. They are dropped unless the probe says ranges work and each
    // one matches it exactly (see accept_speculative).
    let conns = opts.connections.clamp(1, MAX_CONNECTIONS);
    let chunk = spec_chunk();
    // The browser's size hint, when there is one, keeps past-EOF asks (and
    // the whole wave for a file under two chunks) from going out.
    let k = match req.size.filter(|s| *s > 0) {
        Some(s) => conns.min(s.div_ceil(chunk).min(MAX_CONNECTIONS as u64) as usize),
        None => conns,
    };
    let mut wave = if k > 1 && spec_enabled() && !force_single && !may_resume(req, origin, opts) {
        launch_speculative(req, origin, &paths, k, chunk)
    } else {
        vec![]
    };
    let probe = probe(req, origin, opts, &mut wave, chunk, cancel).await?;
    let probe_ttfb_ms = probe.ttfb_ms;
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
    let validator = probe.validator();
    // Without an ETag or Last-Modified a same-size replacement can't be told
    // apart, so saved progress is only trusted with a validator.
    progress.resumable.store(ranged && validator.is_some(), SeqCst);

    // Resume from the sidecar when it is the same file.
    let old = if discard_old { None } else { Sidecar::load(&side) };
    let resume = old.filter(|sc| {
        let same_file = match (&sc.etag, &sc.last_modified) {
            (Some(e), _) => probe.etag.as_deref() == Some(e.as_str()),
            (None, Some(lm)) => probe.last_modified.as_deref() == Some(lm.as_str()),
            (None, None) => false,
        };
        sc.url == origin.as_str()
            && sc.ranges
            && ranged
            && sc.size == total
            && same_file
            && std::fs::metadata(&part).map(|m| Some(m.len()) == total).unwrap_or(false)
    });
    let resume = resume.filter(|_| validator.is_some());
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
        let (file, segs, firsts, queued) = match resume {
            Some(sc) => {
                drop(probe.resp);
                wave.clear();
                let p = part.clone();
                let file = blocking(move || open_part(&p, false)).await?;
                let segs: Vec<Arc<Seg>> = sc.segments.iter().map(|s| Seg::new(s.start, s.pos.min(s.end), s.end)).collect();
                progress.set_downloaded(sc.done_bytes());
                // Up to `conns` unfinished segments start at once; the rest
                // wait in line (a sidecar may hold twice as many).
                let queued: Vec<usize> = (0..segs.len()).filter(|i| segs[*i].remaining() > 0).skip(conns).collect();
                (file, segs, vec![], queued)
            }
            None => {
                let p = part.clone();
                let file = blocking(move || {
                    let f = open_part(&p, true)?;
                    set_sparse(&f);
                    f.set_len(total)?;
                    Ok(f)
                })
                .await?;
                progress.set_downloaded(0);
                let wave: Vec<Speculative> = std::mem::take(&mut wave).into_iter().filter(|w| w.start < total).collect();
                // The wave was sent iff the probe asked for [0, chunk) only.
                if wave.is_empty() || total <= chunk {
                    // Old layout: an even split, the probe streams segment 0.
                    let segs: Vec<Arc<Seg>> = plan_segments(total, conns).into_iter().map(|(s, e)| Seg::new(s, s, e)).collect();
                    let mut firsts: Vec<Option<First>> = segs.iter().map(|_| None).collect();
                    if let Some(f) = firsts.first_mut() {
                        *f = Some(First::Probe(probe.resp));
                    }
                    (file, segs, firsts, vec![])
                } else {
                    // The probe streams [0, C), the wave [iC, (i+1)C), the rest
                    // is split as usual and taken over by the first connections
                    // to finish (reusing them, kept alive).
                    let chk = Arc::new(SpecCheck {
                        final_url: probe.final_url.clone(),
                        total,
                        raw_etag: probe.raw_etag.clone(),
                        raw_last_modified: probe.raw_last_modified.clone(),
                        validated: validator.is_some(),
                    });
                    let mut segs = vec![Seg::new(0, 0, chunk)];
                    let mut firsts = vec![Some(First::Probe(probe.resp))];
                    let mut tail = chunk;
                    for w in wave {
                        let end = (w.end_incl + 1).min(total);
                        tail = tail.max(end);
                        segs.push(Seg::new(w.start, w.start, end));
                        // No validator: drop the answer now, fetch the range.
                        firsts.push(chk.validated.then(|| First::Spec(w, chk.clone())));
                    }
                    let mut queued = vec![];
                    for (s, e) in plan_segments(total - tail, conns) {
                        queued.push(segs.len());
                        segs.push(Seg::new(tail + s, tail + s, tail + e));
                        firsts.push(None);
                    }
                    (file, segs, firsts, queued)
                }
            }
        };
        // At most the setting at once. A file of a few first-wave chunks is
        // not split further up front: on a slow-start path fewer, longer
        // connections finish sooner (S9: 27 MB/s, 17 MB/s split to 16).
        let cap = conns;
        let file = Arc::new(file);
        let ctx = Arc::new(Ctx {
            req: req.clone(),
            origin: origin.clone(),
            url: Mutex::new(probe.final_url.clone()),
            file: file.clone(),
            write_lock: Mutex::new(()),
            t0: Instant::now(),
            bytes0: progress.downloaded(),
            total,
            validator,
            progress: progress.clone(),
            limiter: opts.limiter.clone(),
            retries_left: AtomicU32::new(opts.max_retries),
            workers: AtomicUsize::new(0),
            probe_ttfb_ms,
            paths,
        });
        // Write the sidecar up front so even an instant crash can resume.
        writer.flush(&file, segs.iter().map(|s| s.state()).collect(), false).await?;
        if ctx.paths.len() > 1 {
            *progress.paths.lock() = ctx.paths.iter().map(|p| (p.name.clone(), 0)).collect();
            tracing::info!(target: "torust::http", "bonding {} interfaces: {}", ctx.paths.len(), ctx.paths.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "));
        }
        for (i, sg) in segs.iter().enumerate() {
            sg.path.store(i % ctx.paths.len(), SeqCst);
        }
        // No fsync at the end: like curl, wget, aria2 and axel, a finished
        // file is left to the kernel's writeback. Waiting for 1 GiB to reach
        // a busy disk cost 1-3 s of every run (S1, S3, S6 benchmarks).
        run_segmented(ctx, segs, firsts, queued, cap, &writer, cancel).await?;
        drop(file);
    } else {
        drop(wave);
        let p = part.clone();
        let file = Arc::new(blocking(move || open_part(&p, true)).await?);
        // Not resumable, but marks the .part as ours.
        writer.flush(&file, vec![], false).await?;
        run_single(req, origin, probe.resp, &file, total, progress, opts, cancel).await?;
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
    let (p, dir, n) = (part.clone(), opts.dir.clone(), name.clone());
    let done = blocking(move || Ok(names::finalize_rename(&p, &dir, &n)?)).await?;
    if req.source.as_deref() != Some("cli") {
        mark_downloaded(&done, req, origin);
    }
    Ok(done)
}

/// Tag a file fetched for the browser (or the app) as downloaded from the
/// internet, as the browser itself would: the com.apple.quarantine xattr on
/// macOS (Gatekeeper checks it), a Zone.Identifier stream on Windows
/// (SmartScreen). Best effort; failures are logged.
pub fn mark_downloaded(path: &Path, req: &DownloadRequest, origin: &url::Url) {
    #[cfg(target_os = "macos")]
    {
        let _ = (req, origin);
        use std::os::unix::ffi::OsStrExt;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        // flags;hex time;agent;event id. 0083 = downloaded, user-approved
        // launch still required (the browser's own value).
        let value = format!("0083;{secs:08x};torust;");
        let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return };
        let name = c"com.apple.quarantine";
        // SAFETY: valid C strings and a buffer of the given length.
        let r = unsafe { libc::setxattr(cpath.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) };
        if r != 0 {
            tracing::warn!(target: "torust::http", "could not set the quarantine flag: {}", std::io::Error::last_os_error());
        }
    }
    #[cfg(windows)]
    {
        let mut ads = path.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        let mut body = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");
        if let Some(r) = req.referrer.as_deref().filter(|r| !r.contains(['\r', '\n'])) {
            body.push_str(&format!("ReferrerUrl={r}\r\n"));
        }
        body.push_str(&format!("HostUrl={origin}\r\n"));
        if let Err(e) = std::fs::write(std::path::PathBuf::from(ads), body) {
            tracing::warn!(target: "torust::http", "could not write Zone.Identifier: {e}");
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (path, req, origin);
    }
}

/// Remove a download's `.part` and sidecar.
/// Make the saved progress of `dir/name` belong to `origin` (a refreshed
/// link). Nothing else changes: resuming still needs the same size and
/// validator from the new link. False when there is no saved progress.
pub fn retarget_partial(dir: &Path, name: &str, origin: &url::Url) -> bool {
    let Ok(p) = names::safe_join(dir, name) else { return false };
    let side = names::sidecar_path(&p);
    let Some(mut sc) = Sidecar::load(&side) else { return false };
    sc.url = origin.to_string();
    write_sidecar(&side, &sc).is_ok()
}

/// A download error text from an expired, revoked or removed link
/// (`DlError::Status` 401 / 403 / 404 / 410).
pub fn is_expired_link_error(e: &str) -> bool {
    ["HTTP 401", "HTTP 403", "HTTP 404", "HTTP 410"].iter().any(|c| e.contains(c))
}

pub fn discard_partial(dir: &Path, name: &str) {
    let p = dir.join(name);
    let _ = std::fs::remove_file(names::part_path(&p));
    let _ = std::fs::remove_file(names::sidecar_path(&p));
}
