//! Who gets the browser's referrer, user agent and cookies, the download
//! client, and redirect following that applies those rules on every hop.
use super::DownloadRequest;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT_ENCODING, COOKIE, LOCATION, REFERER, USER_AGENT};
use std::sync::OnceLock;
use std::time::Duration;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const READ_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_REDIRECTS: usize = 10;

/// "dl.cdn.example.co.uk" -> "example.co.uk", from the full Public Suffix
/// List (private suffixes included, so "a.duckdns.org" and "b.duckdns.org"
/// are different sites). IPs, single labels and bare suffixes stay as they
/// are.
pub fn registrable_domain(host: &str) -> String {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if h.parse::<std::net::IpAddr>().is_ok() || h.starts_with('[') {
        return h;
    }
    match psl::domain_str(&h) {
        Some(d) => d.to_string(),
        None => h,
    }
}

/// True when the browser's referrer and user agent may go to `target`: the
/// same registrable domain as the request URL, never from https to http.
pub fn same_site(origin: &url::Url, target: &url::Url) -> bool {
    // Never relax from https to http, not even on the same host.
    if origin.scheme() == "https" && target.scheme() != "https" {
        return false;
    }
    let (Some(a), Some(b)) = (origin.host_str(), target.host_str()) else { return false };
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    a == b || registrable_domain(&a) == registrable_domain(&b)
}

/// True when the browser's cookies may go to `target`: the exact host of the
/// request URL (cookies the browser gave are scoped to it, host-only ones
/// included), never from https to http.
pub fn same_host(origin: &url::Url, target: &url::Url) -> bool {
    if origin.scheme() == "https" && target.scheme() != "https" {
        return false;
    }
    match (origin.host_str(), target.host_str()) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && origin.port_or_known_default() == target.port_or_known_default(),
        _ => false,
    }
}

/// The headers one request to `target` carries. Referrer and user agent only
/// when `target` is the same site as the request's own URL; cookies only to
/// its exact host.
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
        if let Some(c) = req.cookies.as_deref().map(str::trim).filter(|c| !c.is_empty() && same_host(origin, target)) {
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
