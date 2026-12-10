//! Shared HTTP client. Honors the bound interface (VPN) when set.
use std::sync::OnceLock;
use std::time::Duration;

pub const USER_AGENT: &str = concat!("torlink-rs/", env!("CARGO_PKG_VERSION"), " (+https://github.com/baairon/torlink)");

static BIND: OnceLock<Option<std::net::IpAddr>> = OnceLock::new();
static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

/// Call once at startup (before any request) with the resolved --interface IP.
pub fn set_bind_address(ip: Option<std::net::IpAddr>) {
    let _ = BIND.set(ip);
}

/// The bound interface address, if one was set.
pub fn bind_address() -> Option<std::net::IpAddr> {
    BIND.get().copied().flatten()
}

pub fn client() -> &'static reqwest::Client {
    CLIENT.get_or_init(|| {
        let mut b = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(45))
            .pool_max_idle_per_host(4);
        if let Some(Some(ip)) = BIND.get() {
            b = b.local_address(*ip);
        }
        b.build().expect("http client")
    })
}

/// GET with retry on 408/425/429/5xx (Retry-After honored, capped), body capped.
pub async fn get_text(url: &str) -> anyhow::Result<String> {
    let bytes = get_bytes(url, 16 * 1024 * 1024).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub async fn get_bytes(url: &str, max: usize) -> anyhow::Result<Vec<u8>> {
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        let res = client().get(url).send().await;
        match res {
            Ok(r) => {
                let status = r.status().as_u16();
                if matches!(status, 408 | 425 | 429 | 500 | 502 | 503 | 504) && attempt < 3 {
                    let wait = r
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(1 << attempt)
                        .min(8);
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                    continue;
                }
                if !r.status().is_success() {
                    anyhow::bail!("HTTP {status}");
                }
                if r.content_length().is_some_and(|n| n as usize > max) {
                    anyhow::bail!("response too large");
                }
                let mut out = Vec::new();
                let mut r = r;
                while let Some(chunk) = r.chunk().await? {
                    out.extend_from_slice(&chunk);
                    if out.len() > max {
                        anyhow::bail!("response too large");
                    }
                }
                return Ok(out);
            }
            Err(e) if attempt < 3 && (e.is_connect() || e.is_timeout()) => {
                tokio::time::sleep(Duration::from_millis(500 * attempt as u64)).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
}
