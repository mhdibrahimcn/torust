//! Who gets the browser's referrer, user agent and cookies, the download
//! client, and redirect following that applies those rules on every hop.
use super::DownloadRequest;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT_ENCODING, COOKIE, LOCATION, REFERER, USER_AGENT};
use std::sync::OnceLock;
use std::time::Duration;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const READ_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_REDIRECTS: usize = 10;

/// Second-level suffixes where the registrable domain takes three labels.
/// A short list, not the full Public Suffix List: it only has to keep a
/// browser's cookies from following a redirect to a different site.
const MULTI_LABEL_SUFFIXES: &[&str] = &[
    "co.uk", "org.uk", "ac.uk", "gov.uk", "me.uk", "net.uk", "com.au", "net.au", "org.au", "edu.au", "co.jp", "ne.jp",
    "or.jp", "co.nz", "co.in", "co.kr", "co.za", "co.id", "co.il", "com.br", "com.cn", "com.mx", "com.tr", "com.sg",
    "com.hk", "com.tw", "com.ar", "com.my", "com.pk", "com.ua", "github.io", "gitlab.io", "herokuapp.com",
    "appspot.com", "blogspot.com", "cloudfront.net", "s3.amazonaws.com", "azurewebsites.net", "netlify.app",
    "vercel.app", "pages.dev", "workers.dev", "web.app", "firebaseapp.com", "fly.dev", "onrender.com",
];

/// "dl.cdn.example.co.uk" -> "example.co.uk"; IPs and single labels stay as
/// they are.
pub fn registrable_domain(host: &str) -> String {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h.parse::<std::net::IpAddr>().is_ok() || h.starts_with('[') {
        return h;
    }
    let labels: Vec<&str> = h.split('.').collect();
    if labels.len() <= 2 {
        return h;
    }
    let suffix_len = MULTI_LABEL_SUFFIXES
        .iter()
        .map(|s| s.split('.').count())
        .zip(MULTI_LABEL_SUFFIXES)
        .filter(|(n, s)| labels.len() > *n && labels[labels.len() - n..].join(".") == **s)
        .map(|(n, _)| n)
        .max()
        .unwrap_or(1);
    let take = suffix_len + 1;
    labels[labels.len().saturating_sub(take)..].join(".")
}

/// True when the browser's headers may go to `target`: the same host as the
/// request URL, or the same registrable domain.
pub fn same_site(origin: &url::Url, target: &url::Url) -> bool {
    let (Some(a), Some(b)) = (origin.host_str(), target.host_str()) else { return false };
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    if a == b {
        return true;
    }
    // Never relax from https to http for credentials.
    if origin.scheme() == "https" && target.scheme() == "http" {
        return false;
    }
    registrable_domain(&a) == registrable_domain(&b)
}

/// The headers one request to `target` carries. Browser headers only when
/// `target` is the same site as the request's own URL.
pub fn headers_for(req: &DownloadRequest, origin: &url::Url, target: &url::Url) -> HeaderMap {
    let mut h = HeaderMap::new();
    // Byte ranges and sizes are of the stored bytes, so never decode.
    h.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    let trusted = same_site(origin, target);
    let ua = req
        .user_agent
        .as_deref()
        .filter(|_| trusted)
        .and_then(|v| HeaderValue::from_str(v).ok())
        .unwrap_or_else(|| HeaderValue::from_static(crate::util::http::USER_AGENT));
    h.insert(USER_AGENT, ua);
    if trusted {
        if let Some(v) = req.referrer.as_deref().filter(|r| r.starts_with("http")).and_then(|v| HeaderValue::from_str(v).ok()) {
            h.insert(REFERER, v);
        }
        if let Some(c) = req.cookies.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            if let Ok(mut v) = HeaderValue::from_str(c) {
                v.set_sensitive(true);
                h.insert(COOKIE, v);
            }
        }
    }
    h
}

/// The download client: HTTP/1.1 (one TCP connection per segment), no
/// automatic decompression, no automatic redirects (followed by hand so the
/// header rules apply per hop), connect timeout 15 s, bound to --interface.
pub fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        let mut b = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_gzip()
            .no_brotli()
            .pool_max_idle_per_host(32)
            .tcp_nodelay(true)
            .http1_only();
        if let Some(ip) = crate::util::http::bind_address() {
            b = b.local_address(ip);
        }
        b.build().expect("http download client")
    })
}

/// GET `url` with `extra` headers, following up to 10 redirects. Each hop
/// gets the browser headers only when it is the same site as `origin`.
/// Returns the response and the URL that answered.
pub async fn get_following(
    req: &DownloadRequest,
    origin: &url::Url,
    url: &url::Url,
    extra: &HeaderMap,
) -> Result<(reqwest::Response, url::Url), reqwest::Error> {
    let mut cur = url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let mut headers = headers_for(req, origin, &cur);
        for (k, v) in extra {
            headers.insert(k.clone(), v.clone());
        }
        let resp = client().get(cur.clone()).headers(headers).send().await?;
        if resp.status().is_redirection() {
            if let Some(next) = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|l| cur.join(l).ok())
                .filter(|u| matches!(u.scheme(), "http" | "https"))
            {
                cur = next;
                continue;
            }
        }
        return Ok((resp, cur));
    }
    // Out of hops: hand back the last redirect as is; the caller reports it.
    let resp = client().get(cur.clone()).headers(headers_for(req, origin, &cur)).send().await?;
    Ok((resp, cur))
}
