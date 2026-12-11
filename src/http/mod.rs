//! Direct HTTP/HTTPS downloads: a segmented, resumable engine (download),
//! a persisted queue (manager), the browser hand-off inbox (inbox), the
//! native messaging host (native) and its per-browser manifests (browser).
pub mod browser;
pub mod download;
pub mod inbox;
pub mod limiter;
pub mod manager;
pub mod names;
pub mod native;
pub mod scope;

#[cfg(any(test, feature = "testserver"))]
pub mod testserver;
#[cfg(test)]
mod tests;

pub use download::{DownloadOptions, Progress};
pub use manager::{HttpConfig, HttpEvent, HttpItem, HttpManager, HttpStatus};

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Native messaging host name shared with the browser extension.
pub const NATIVE_HOST_NAME: &str = "dev.mhdibrahimcn.torust";
/// Firefox extension id (`browser_specific_settings.gecko.id`).
pub const FIREFOX_EXTENSION_ID: &str = "torust@mhdibrahimcn.dev";

/// One download to start. This is also the JSON of an inbox file.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadRequest {
    /// Set by whoever creates the request (the native host) so it can reply
    /// with the id before the app has read the inbox. None = assigned on add.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub url: String,
    /// The browser's suggested name (wins over Content-Disposition).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub referrer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// "k=v; k2=v2" for `url`'s host. Never logged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cookies: Option<String>,
    /// Size the browser saw, a hint only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    /// "chrome", "firefox", "cli", ...
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Folder override; None = the configured download folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// Connections override (1-32).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connections: Option<usize>,
    /// Expected SHA-256 (hex). A `#sha256=<hex>` URL fragment also works.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// From a private (incognito) window: cookies are kept in memory only,
    /// never in the saved queue.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub private: bool,
}

impl std::fmt::Debug for DownloadRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadRequest")
            .field("id", &self.id)
            .field("url", &self.url)
            .field("filename", &self.filename)
            .field("referrer", &self.referrer.as_ref().map(|_| "<set>"))
            .field("user_agent", &self.user_agent)
            .field("cookies", &self.cookies.as_ref().map(|_| "<redacted>"))
            .field("size", &self.size)
            .field("mime", &self.mime)
            .field("source", &self.source)
            .field("dir", &self.dir)
            .field("connections", &self.connections)
            .field("sha256", &self.sha256)
            .field("private", &self.private)
            .finish()
    }
}

impl DownloadRequest {
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into(), ..Default::default() }
    }

    /// http(s) only, at most 8 KB, parses. Returns the URL without its
    /// fragment.
    pub fn validate(&self) -> anyhow::Result<url::Url> {
        validate_url(&self.url)
    }

    /// The expected SHA-256 from the request or the URL fragment, lowercase.
    pub fn expected_sha256(&self) -> Option<String> {
        let from_frag = || {
            let u = url::Url::parse(&self.url).ok()?;
            let frag = u.fragment()?.to_string();
            frag.split('&').find_map(|kv| {
                let (k, v) = kv.split_once('=').or_else(|| kv.split_once(':'))?;
                k.eq_ignore_ascii_case("sha256").then(|| v.to_string())
            })
        };
        let s = self.sha256.clone().or_else(from_frag)?;
        let s = s.trim().to_ascii_lowercase();
        (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
    }
}

pub const MAX_URL_LEN: usize = 8 * 1024;

pub fn validate_url(raw: &str) -> anyhow::Result<url::Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        anyhow::bail!("missing url");
    }
    if raw.len() > MAX_URL_LEN {
        anyhow::bail!("url longer than 8 KB");
    }
    let mut u = url::Url::parse(raw).map_err(|e| anyhow::anyhow!("invalid url: {e}"))?;
    if !matches!(u.scheme(), "http" | "https") {
        anyhow::bail!("only http and https links can be downloaded (got {}:)", u.scheme());
    }
    if u.host_str().is_none_or(|h| h.is_empty()) {
        anyhow::bail!("url has no host");
    }
    u.set_fragment(None);
    Ok(u)
}

/// A short random-enough id: 12 hex chars from time, pid, a counter and an
/// address, hashed.
pub fn new_id() -> String {
    use sha2::Digest;
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let local = 0u8;
    let mut h = sha2::Sha256::new();
    h.update(t.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(n.to_le_bytes());
    h.update((&local as *const u8 as usize).to_le_bytes());
    hex::encode(&h.finalize()[..6])
}
