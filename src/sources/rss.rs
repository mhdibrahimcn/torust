//! WordPress RSS (sources/rss.ts) and FitGirl (sources/fitgirl.ts).
use super::net::{encode_uri_component, fetch, parse_unix_seconds, read_capped, HttpError, DEFAULT_RETRIES};
use super::BoxFut;
use crate::types::TorrentResult;
use regex::Regex;
use std::sync::OnceLock;

pub fn unescape_entities(s: &str) -> String {
    static RES: OnceLock<[(Regex, &'static str); 6]> = OnceLock::new();
    let res = RES.get_or_init(|| {
        [
            (Regex::new(r"&#0?38;|&amp;").unwrap(), "&"),
            (Regex::new(r"&#8211;|&#8212;").unwrap(), "-"),
            (Regex::new(r"&#8217;|&#0?39;|&apos;").unwrap(), "'"),
            (Regex::new(r"&#8220;|&#8221;|&quot;").unwrap(), "\""),
            (Regex::new(r"&lt;").unwrap(), "<"),
            (Regex::new(r"&gt;").unwrap(), ">"),
        ]
    });
    let mut out = s.to_string();
    for (re, rep) in res.iter() {
        out = re.replace_all(&out, *rep).into_owned();
    }
    out
}

pub fn parse_rss_items(xml: &str, source: &str) -> Vec<TorrentResult> {
    static MAG: OnceLock<Regex> = OnceLock::new();
    static HASH: OnceLock<Regex> = OnceLock::new();
    static TITLE: OnceLock<Regex> = OnceLock::new();
    static DATE: OnceLock<Regex> = OnceLock::new();
    let mag = MAG.get_or_init(|| Regex::new(r#"(?i)href="(magnet:\?xt=urn:btih:[^"]+)""#).unwrap());
    let hash = HASH.get_or_init(|| Regex::new(r"urn:btih:([a-zA-Z0-9]+)").unwrap());
    let title = TITLE.get_or_init(|| Regex::new(r"<title>(.*?)</title>").unwrap());
    let date = DATE.get_or_init(|| Regex::new(r"<pubDate>(.*?)</pubDate>").unwrap());
    let mut out = Vec::new();
    for item in xml.split("<item>").skip(1) {
        let Some(m) = mag.captures(item) else { continue };
        let magnet = unescape_entities(&m[1]);
        let info_hash = hash.captures(&magnet).map(|c| c[1].to_lowercase()).unwrap_or_default();
        if info_hash.is_empty() {
            continue;
        }
        let name = unescape_entities(title.captures(item).map(|c| c.get(1).unwrap().as_str()).unwrap_or("Unknown Title"));
        // No pubDate reads as 0 in the TS, an unreadable one as nothing.
        let added = match date.captures(item) {
            Some(c) if !c[1].is_empty() => parse_unix_seconds(Some(&c[1])),
            _ => Some(0),
        };
        out.push(TorrentResult {
            info_hash,
            name,
            source: source.to_string(),
            magnet,
            added,
            ..Default::default()
        });
    }
    out
}

const WP_FEED_PAGE_SIZE: usize = 10;
const FEED_DEPTH: u32 = 3;
const DEEP_PAGE_RETRIES: u32 = 2;

pub fn feed_url(base: &str, query: &str, page: u32) -> String {
    let q = query.trim();
    let url = if q.is_empty() {
        format!("{base}/feed/")
    } else {
        format!("{base}/?s={}&feed=rss2&orderby=relevance", encode_uri_component(q))
    };
    if page <= 1 {
        return url;
    }
    format!("{url}{}paged={page}", if q.is_empty() { "?" } else { "&" })
}

async fn fetch_feed_page(url: &str, source: &str, retries: u32) -> anyhow::Result<String> {
    let res = fetch(url, retries, false).await?;
    let status = res.status().as_u16();
    if !res.status().is_success() {
        return Err(HttpError::new(status, format!("{source} feed returned {status}")).into());
    }
    let body = read_capped(res, 32 * 1024 * 1024).await?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Pages 2..=FEED_DEPTH are best-effort and only fetched when page 1 is full.
pub fn merge_wordpress_pages(first: &str, deeper: Vec<Vec<TorrentResult>>, source: &str) -> Vec<TorrentResult> {
    let mut results = parse_rss_items(first, source);
    let mut seen: std::collections::HashSet<String> = results.iter().map(|r| r.info_hash.clone()).collect();
    for r in deeper.into_iter().flatten() {
        if seen.insert(r.info_hash.clone()) {
            results.push(r);
        }
    }
    results
}

pub fn is_full_page(xml: &str) -> bool {
    xml.split("<item>").count() - 1 >= WP_FEED_PAGE_SIZE
}

pub async fn fetch_wordpress_rss(base: &str, source: &str, query: &str) -> anyhow::Result<Vec<TorrentResult>> {
    let first = fetch_feed_page(&feed_url(base, query, 1), source, DEFAULT_RETRIES).await?;
    if !is_full_page(&first) {
        return Ok(parse_rss_items(&first, source));
    }
    let deeper = futures::future::join_all((2..=FEED_DEPTH).map(|page| async move {
        fetch_feed_page(&feed_url(base, query, page), source, DEEP_PAGE_RETRIES)
            .await
            .map(|xml| parse_rss_items(&xml, source))
            .unwrap_or_default()
    }))
    .await;
    Ok(merge_wordpress_pages(&first, deeper, source))
}

pub const FITGIRL_HOME: &str = "https://fitgirl-repacks.site";

pub fn fitgirl_search(query: &str) -> BoxFut<'_, anyhow::Result<Vec<TorrentResult>>> {
    Box::pin(fetch_wordpress_rss(FITGIRL_HOME, "fitgirl", query))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(hash: &str) -> String {
        format!("<item><title>Game {hash}</title><pubDate>Tue, 30 Jun 2026 00:00:00 +0000</pubDate><a href=\"magnet:?xt=urn:btih:{hash}&amp;dn=x\">magnet</a></item>")
    }
    fn news(t: &str) -> String {
        format!("<item><title>{t}</title><pubDate>Tue, 30 Jun 2026 00:00:00 +0000</pubDate></item>")
    }

    #[test]
    fn parses_items_and_urls() {
        let h = format!("a{}", "0".repeat(39));
        let xml = format!("<rss><channel>{}{}</channel></rss>", news("Upcoming"), item(&h));
        let r = parse_rss_items(&xml, "fitgirl");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].info_hash, h);
        assert_eq!(r[0].magnet, format!("magnet:?xt=urn:btih:{h}&dn=x"));
        assert_eq!(r[0].name, format!("Game {h}"));
        assert_eq!(r[0].added, Some(1782777600));
        assert_eq!(feed_url("https://x.site", "", 1), "https://x.site/feed/");
        assert_eq!(feed_url("https://x.site", "", 2), "https://x.site/feed/?paged=2");
        assert_eq!(feed_url("https://x.site", "elden ring", 3), "https://x.site/?s=elden%20ring&feed=rss2&orderby=relevance&paged=3");
        let mut full = String::new();
        for _ in 0..2 {
            full.push_str(&news("n"));
        }
        for i in 0..8 {
            full.push_str(&item(&format!("{i}{}", "a".repeat(39))));
        }
        assert!(is_full_page(&full));
        assert_eq!(unescape_entities("Tom &amp; Jerry &#8211; &#8217;s"), "Tom & Jerry - 's");
    }
}
