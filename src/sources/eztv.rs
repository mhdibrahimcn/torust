//! Port of sources/eztv.ts. EZTV's API takes no text query, so a show name is
//! matched against the recent feed (10 pages, shared for 5 minutes), then the
//! matched shows' catalogues are fetched by imdb_id.
use super::magnet::build_magnet;
use super::net::{get_json, search_params};
use super::BoxFut;
use crate::types::TorrentResult;
use serde::Deserialize;
use std::time::{Duration, Instant};

const API: &str = "https://eztvx.to/api/get-torrents";
const PAGE_LIMIT: &str = "100";
const INDEX_PAGES: u32 = 10;
const MAX_SHOWS: usize = 2;
const MAX_RESULTS: usize = 100;
const INDEX_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Deserialize, Default, Clone, Debug)]
pub struct EztvTorrent {
    pub title: Option<String>,
    pub filename: Option<String>,
    pub hash: Option<String>,
    pub magnet_url: Option<String>,
    pub imdb_id: Option<serde_json::Value>,
    pub seeds: Option<f64>,
    pub peers: Option<f64>,
    pub size_bytes: Option<serde_json::Value>,
    pub date_released_unix: Option<f64>,
}

#[derive(Deserialize, Default)]
struct EztvResponse {
    torrents: Option<Vec<EztvTorrent>>,
}

static INDEX: parking_lot::Mutex<Option<(Instant, Vec<EztvTorrent>)>> = parking_lot::Mutex::new(None);

async fn fetch_page(params: &[(&str, &str)], retries: u32) -> anyhow::Result<Vec<EztvTorrent>> {
    let mut all = vec![("limit", PAGE_LIMIT)];
    all.extend_from_slice(params);
    let url = format!("{API}?{}", search_params(&all));
    let json: EztvResponse = get_json(&url, retries, "EZTV", false).await?;
    Ok(json.torrents.unwrap_or_default())
}

async fn recent_index() -> anyhow::Result<Vec<EztvTorrent>> {
    if let Some((at, rows)) = INDEX.lock().as_ref() {
        if at.elapsed() < INDEX_TTL {
            return Ok(rows.clone());
        }
    }
    let now = Instant::now();
    // Page 1 decides whether the source is reachable; deeper pages only widen.
    let pages: Vec<String> = (1..=INDEX_PAGES).map(|i| i.to_string()).collect();
    let results = futures::future::join_all(pages.iter().enumerate().map(|(i, p)| async move {
        let r = fetch_page(&[("page", p.as_str())], if i == 0 { 1 } else { 0 }).await;
        if i == 0 { r } else { Ok(r.unwrap_or_default()) }
    }))
    .await;
    let mut rows = Vec::new();
    for r in results {
        rows.extend(r?);
    }
    *INDEX.lock() = Some((now, rows.clone()));
    Ok(rows)
}

fn haystack(t: &EztvTorrent) -> String {
    format!("{} {}", t.title.as_deref().unwrap_or(""), t.filename.as_deref().unwrap_or("")).to_lowercase()
}

fn matches(t: &EztvTorrent, tokens: &[String]) -> bool {
    let name = haystack(t);
    tokens.iter().all(|tok| name.contains(tok.as_str()))
}

fn imdb(t: &EztvTorrent) -> String {
    match &t.imdb_id {
        Some(serde_json::Value::String(s)) => s.trim().to_string(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn to_result(t: &EztvTorrent) -> Option<TorrentResult> {
    let hash = t.hash.clone().unwrap_or_default().to_lowercase();
    let name = t
        .title
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| t.filename.clone().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| hash.clone());
    let magnet = match t.magnet_url.clone().filter(|m| !m.is_empty()) {
        Some(m) => m,
        None if !hash.is_empty() => build_magnet(&hash, Some(&name), &[]),
        None => String::new(),
    };
    if magnet.is_empty() || hash.is_empty() {
        return None;
    }
    Some(TorrentResult {
        size_bytes: super::net::js_number(t.size_bytes.as_ref()).filter(|n| *n > 0.0).unwrap_or(0.0) as u64,
        seeders: t.seeds.unwrap_or(0.0).max(0.0) as u32,
        leechers: t.peers.unwrap_or(0.0).max(0.0) as u32,
        source: "eztv".into(),
        added: t.date_released_unix.map(|d| d as i64),
        info_hash: hash,
        name,
        magnet,
        ..Default::default()
    })
}

pub fn to_results(rows: &[EztvTorrent]) -> Vec<TorrentResult> {
    let mut seen = std::collections::HashSet::new();
    rows.iter().filter_map(to_result).filter(|r| seen.insert(r.info_hash.clone())).collect()
}

fn show_ids(hits: &[EztvTorrent]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for t in hits {
        let id = imdb(t);
        if id.is_empty() || id == "0" || ids.contains(&id) {
            continue;
        }
        ids.push(id);
        if ids.len() == MAX_SHOWS {
            break;
        }
    }
    ids
}

/// The query's matches in `recent` plus the matched shows' catalogues, ranked.
pub fn rank(recent: &[EztvTorrent], catalogues: Vec<Vec<EztvTorrent>>, tokens: &[String]) -> Vec<TorrentResult> {
    let mut rows: Vec<EztvTorrent> = recent.iter().filter(|t| matches(t, tokens)).cloned().collect();
    rows.extend(catalogues.into_iter().flatten().filter(|t| matches(t, tokens)));
    let mut out = to_results(&rows);
    out.sort_by(|a, b| b.seeders.cmp(&a.seeders));
    out.truncate(MAX_RESULTS);
    out
}

async fn search(query: &str) -> anyhow::Result<Vec<TorrentResult>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(to_results(&fetch_page(&[("page", "1")], 1).await?));
    }
    let tokens: Vec<String> = q.to_lowercase().split_whitespace().map(String::from).collect();
    let recent = recent_index().await?;
    let hits: Vec<EztvTorrent> = recent.iter().filter(|t| matches(t, &tokens)).cloned().collect();
    let catalogues = futures::future::join_all(
        show_ids(&hits)
            .into_iter()
            .map(|id| async move { fetch_page(&[("page", "1"), ("imdb_id", id.as_str())], 0).await.unwrap_or_default() }),
    )
    .await;
    Ok(rank(&hits, catalogues, &tokens))
}

pub fn eztv_search(q: &str) -> BoxFut<'_, anyhow::Result<Vec<TorrentResult>>> {
    Box::pin(search(q))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &str, hash: &str, seeds: f64, imdb: &str) -> EztvTorrent {
        EztvTorrent {
            title: Some(title.into()),
            hash: Some(hash.into()),
            magnet_url: Some(format!("magnet:?xt=urn:btih:{hash}")),
            imdb_id: Some(serde_json::Value::String(imdb.into())),
            seeds: Some(seeds),
            peers: Some(1.0),
            size_bytes: Some(serde_json::Value::String("1000".into())),
            date_released_unix: Some(1_700_000_000.0),
            ..Default::default()
        }
    }

    #[test]
    fn matches_and_ranks() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let judy = row("Judy Justice S04E79 1080p WEB h264", &a, 10.0, "111");
        let old = row("Judy Justice S01E01 720p WEB h264", &b, 50.0, "111");
        let other = row("Other Show S01E01", &"c".repeat(40), 99.0, "222");
        let tokens = vec!["judy".to_string(), "justice".to_string()];
        let recent = vec![judy.clone(), other];
        let hits: Vec<_> = recent.iter().filter(|t| matches(t, &tokens)).cloned().collect();
        assert_eq!(show_ids(&hits), vec!["111"]);
        let out = rank(&hits, vec![vec![judy, old]], &tokens);
        assert_eq!(out.iter().map(|r| r.info_hash.clone()).collect::<Vec<_>>(), vec![b, a]);
        assert_eq!(out[0].size_bytes, 1000);
    }
}
