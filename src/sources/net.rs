//! fetchResilient (util/net.ts) on top of `util::http::client()`, plus the small
//! JS-compatible helpers the sources share.
use crate::util::http;
use std::sync::OnceLock;
use std::time::Duration;

/// HttpError from util/net.ts: a status (0 = no HTTP answer) and a message.
#[derive(Debug, Clone)]
pub struct HttpError {
    pub status: u16,
    pub message: String,
}

impl HttpError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for HttpError {}

/// "HTTP 503" for an HttpError with a status, "no response" for anything else.
pub fn error_code(e: &anyhow::Error) -> String {
    match e.downcast_ref::<HttpError>() {
        Some(h) if h.status > 0 => format!("HTTP {}", h.status),
        _ => "no response".into(),
    }
}

/// The message a failed source shows (reqwest's own wording, without the URL).
pub fn error_message(e: &anyhow::Error) -> String {
    if let Some(r) = e.downcast_ref::<reqwest::Error>() {
        let msg = strip_url(r);
        return msg;
    }
    e.to_string()
}

fn strip_url(e: &reqwest::Error) -> String {
    // reqwest::Error isn't Clone; describe it by kind.
    let kind = if e.is_timeout() {
        "request timed out"
    } else if e.is_connect() {
        "connection failed"
    } else if e.is_decode() {
        "could not read the response"
    } else if e.is_body() {
        "the response broke off"
    } else {
        "fetch failed"
    };
    kind.to_string()
}

const RETRY_STATUS: [u16; 7] = [408, 425, 429, 500, 502, 503, 504];
pub const DEFAULT_RETRIES: u32 = 5;
const BASE_MS: u64 = 500;
const CAP_MS: u64 = 20_000;

fn jitter(max: u64) -> u64 {
    if max == 0 {
        return 0;
    }
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    // xorshift the nanos a little so concurrent callers spread.
    let mut x = n ^ 0x9e37_79b9_7f4a_7c15;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x % max
}

fn backoff(attempt: u32, retry_after_ms: Option<u64>) -> u64 {
    let exp = CAP_MS.min(BASE_MS.saturating_mul(1u64 << attempt.min(20)));
    let j = jitter(exp);
    match retry_after_ms {
        Some(r) => j.max(r),
        None => j,
    }
}

fn parse_retry_after(v: Option<&reqwest::header::HeaderValue>) -> Option<u64> {
    let s = v?.to_str().ok()?.trim();
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse::<u64>().ok().map(|n| n.saturating_mul(1000));
    }
    let d = chrono::DateTime::parse_from_rfc2822(s).ok()?;
    let ms = d.timestamp_millis() - crate::util::format::now_unix_ms();
    Some(ms.max(0) as u64)
}

/// True for a URL to this machine (127.x, ::1, localhost). Those skip the
/// interface bind (TS allowLocal/localhostAsAddress) so a local indexer stays
/// reachable while torlink is bound to a VPN.
pub fn is_loopback(url: &str) -> bool {
    let Ok(u) = url::Url::parse(url) else { return false };
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn local_client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(http::USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(45))
            .build()
            .expect("http client")
    })
}

pub fn client_for(url: &str) -> &'static reqwest::Client {
    if is_loopback(url) { local_client() } else { http::client() }
}

/// fetchResilient: retries network errors and 408/425/429/5xx with jittered
/// exponential backoff (Retry-After floors it, capped at 20s).
pub async fn fetch(url: &str, retries: u32, accept_json: bool) -> anyhow::Result<reqwest::Response> {
    let mut attempt = 0u32;
    loop {
        let mut req = client_for(url).get(url);
        if accept_json {
            req = req.header(reqwest::header::ACCEPT, "application/json");
        }
        let res = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                if attempt < retries {
                    tokio::time::sleep(Duration::from_millis(backoff(attempt, None))).await;
                    attempt += 1;
                    continue;
                }
                return Err(e.into());
            }
        };
        let status = res.status().as_u16();
        if !RETRY_STATUS.contains(&status) {
            return Ok(res);
        }
        let server = res
            .headers()
            .get(reqwest::header::SERVER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if status == 503 && (server.contains("ddos-guard") || server.contains("cloudflare")) {
            return Err(HttpError::new(status, format!("Request to {url} blocked by {server} (HTTP {status}).")).into());
        }
        if attempt >= retries {
            return Err(
                HttpError::new(status, format!("Request to {url} failed after {retries} retries (HTTP {status}).")).into(),
            );
        }
        let ra = parse_retry_after(res.headers().get(reqwest::header::RETRY_AFTER));
        if let Some(r) = ra {
            if r > CAP_MS {
                return Err(HttpError::new(
                    status,
                    format!("Request to {url} was told to retry in {}s (HTTP {status}).", r.div_ceil(1000)),
                )
                .into());
            }
        }
        drop(res);
        tokio::time::sleep(Duration::from_millis(backoff(attempt, ra))).await;
        attempt += 1;
    }
}

/// Read a body up to `max` bytes; None once it runs past.
pub async fn read_capped(mut res: reqwest::Response, max: usize) -> anyhow::Result<Option<Vec<u8>>> {
    if res.content_length().is_some_and(|n| n as usize > max) {
        return Ok(None);
    }
    let mut out = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        out.extend_from_slice(&chunk);
        if out.len() > max {
            return Ok(None);
        }
    }
    Ok(Some(out))
}

const MAX_BODY: usize = 32 * 1024 * 1024;

/// GET, fail with "`{label} returned {status}`" on a non-2xx, return text.
pub async fn get_text(url: &str, retries: u32, label: &str) -> anyhow::Result<String> {
    let res = fetch(url, retries, false).await?;
    let status = res.status();
    if !status.is_success() {
        return Err(HttpError::new(status.as_u16(), format!("{label} returned {}", status.as_u16())).into());
    }
    let body = read_capped(res, MAX_BODY).await?.ok_or_else(|| anyhow::anyhow!("{label} answered with too much"))?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// GET JSON, same failure wording as `get_text`.
pub async fn get_json<T: serde::de::DeserializeOwned>(
    url: &str,
    retries: u32,
    label: &str,
    accept_json: bool,
) -> anyhow::Result<T> {
    let res = fetch(url, retries, accept_json).await?;
    let status = res.status();
    if !status.is_success() {
        return Err(HttpError::new(status.as_u16(), format!("{label} returned {}", status.as_u16())).into());
    }
    let body = read_capped(res, MAX_BODY).await?.ok_or_else(|| anyhow::anyhow!("{label} answered with too much"))?;
    serde_json::from_slice(&body).map_err(|e| anyhow::anyhow!("{label} sent invalid JSON: {e}"))
}

/// encodeURIComponent.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// URLSearchParams.toString() for ordered pairs.
pub fn search_params(pairs: &[(&str, &str)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

/// JS `Number(x)` over a JSON value (string or number); NaN -> None.
pub fn js_number(v: Option<&serde_json::Value>) -> Option<f64> {
    match v? {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Some(0.0);
            }
            t.parse::<f64>().ok().filter(|f| f.is_finite())
        }
        serde_json::Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        serde_json::Value::Null => Some(0.0),
        _ => None,
    }
}

/// parseUnixSeconds (util/format.ts): `new Date(text)` for the shapes feeds use.
pub fn parse_unix_seconds(value: Option<&str>) -> Option<i64> {
    use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone};
    let v = value?.trim();
    if v.is_empty() {
        return None;
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(v) {
        return Some(d.timestamp());
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(v) {
        return Some(d.timestamp());
    }
    // RFC 2822 with a weekday that does not match the date (JS ignores it).
    if let Some((_, rest)) = v.split_once(", ") {
        if let Ok(d) = DateTime::parse_from_rfc2822(rest) {
            return Some(d.timestamp());
        }
    }
    for f in ["%Y-%m-%dT%H:%M:%S%.f%:z", "%Y-%m-%d %H:%M:%S%.f%:z", "%Y-%m-%d %H:%M:%S%.f%z", "%Y-%m-%dT%H:%M:%S%.f%z"] {
        if let Ok(d) = DateTime::parse_from_str(v, f) {
            return Some(d.timestamp());
        }
    }
    let v_noz = v.strip_suffix('Z').or_else(|| v.strip_suffix(" UTC")).or_else(|| v.strip_suffix(" GMT"));
    for f in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M", "%m/%d/%Y %H:%M:%S", "%m/%d/%y %H:%M:%S"] {
        if let Some(z) = v_noz {
            if let Ok(n) = NaiveDateTime::parse_from_str(z, f) {
                return Some(n.and_utc().timestamp());
            }
        }
        if let Ok(n) = NaiveDateTime::parse_from_str(v, f) {
            // JS reads a date-time with no zone as local time.
            return chrono::Local.from_local_datetime(&n).earliest().map(|d| d.timestamp());
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(v, "%Y-%m-%d") {
        return Some(d.and_hms_opt(0, 0, 0)?.and_utc().timestamp());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_and_encoding() {
        assert_eq!(parse_unix_seconds(Some("Sat, 11 Apr 2026 21:34:00 -0600")), Some(1775964840));
        assert_eq!(parse_unix_seconds(Some("2026-12-03T20:33:27+00:00")), Some(1796330007));
        assert_eq!(parse_unix_seconds(Some("garbage")), None);
        assert_eq!(encode_uri_component("tom & jerry"), "tom%20%26%20jerry");
        assert_eq!(search_params(&[("q", "a b"), ("c", "0_0")]), "q=a+b&c=0_0");
        assert_eq!(js_number(Some(&serde_json::json!("12"))), Some(12.0));
    }
}
