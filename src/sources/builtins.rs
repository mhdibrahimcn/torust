//! YTS, Nyaa, SubsPlease, The Pirate Bay (apibay) and BitTorrented. Ports of the
//! matching files in src-ts/src/sources.
use super::magnet::{build_magnet, parse_magnet};
use super::net::{get_json, get_text, js_number, parse_unix_seconds, search_params, HttpError, DEFAULT_RETRIES};
use super::rss::unescape_entities;
use super::BoxFut;
use crate::types::TorrentResult;
use crate::util::format::parse_size;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::sync::OnceLock;

type Res = anyhow::Result<Vec<TorrentResult>>;

// ---- YTS -----------------------------------------------------------------

const YTS_HOSTS: [&str; 3] = ["yts.mx", "yts.am", "yts.rs"];

#[derive(Deserialize, Default)]
struct YtsTorrent {
    hash: Option<String>,
    quality: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    size_bytes: Option<f64>,
    seeds: Option<f64>,
    peers: Option<f64>,
}
#[derive(Deserialize, Default)]
struct YtsMovie {
    title_long: Option<String>,
    title: Option<String>,
    date_uploaded_unix: Option<f64>,
    torrents: Option<Vec<YtsTorrent>>,
}
#[derive(Deserialize, Default)]
struct YtsData {
    movies: Option<Vec<YtsMovie>>,
}
#[derive(Deserialize, Default)]
pub struct YtsResponse {
    data: Option<YtsData>,
}

pub fn map_yts(json: YtsResponse) -> Vec<TorrentResult> {
    let mut out = Vec::new();
    for movie in json.data.and_then(|d| d.movies).unwrap_or_default() {
        let base = movie
            .title_long
            .filter(|s| !s.is_empty())
            .or(movie.title.filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "Unknown".into());
        for t in movie.torrents.unwrap_or_default() {
            let Some(hash) = t.hash.filter(|h| !h.is_empty()) else { continue };
            let info_hash = hash.to_lowercase();
            let tag = [t.quality, t.kind].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
            let name = if tag.is_empty() { base.clone() } else { format!("{base} [{tag}]") };
            out.push(TorrentResult {
                magnet: build_magnet(&info_hash, Some(&name), &[]),
                info_hash,
                name,
                size_bytes: t.size_bytes.unwrap_or(0.0).max(0.0) as u64,
                seeders: t.seeds.unwrap_or(0.0).max(0.0) as u32,
                leechers: t.peers.unwrap_or(0.0).max(0.0) as u32,
                source: "yts".into(),
                added: movie.date_uploaded_unix.map(|d| d as i64),
                ..Default::default()
            });
        }
    }
    out
}

async fn yts(query: &str) -> Res {
    let q = query.trim();
    let params = if q.is_empty() {
        search_params(&[("limit", "50"), ("sort_by", "date_added")])
    } else {
        search_params(&[("limit", "50"), ("query_term", q)])
    };
    let mut last: Option<anyhow::Error> = None;
    for host in YTS_HOSTS {
        let url = format!("https://{host}/api/v2/list_movies.json?{params}");
        match get_json::<YtsResponse>(&url, 1, "YTS", false).await {
            Ok(json) => return Ok(map_yts(json)),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| HttpError::new(0, "YTS unreachable").into()))
}

pub fn yts_search(q: &str) -> BoxFut<'_, Res> {
    Box::pin(yts(q))
}

// ---- Nyaa ----------------------------------------------------------------

fn nyaa_tag(item: &str, name: &str) -> String {
    // `<name>(?:<![CDATA[)?(.*?)(?:]]>)?</name>` with the s flag.
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let Some(i) = item.find(&open) else { return String::new() };
    let rest = &item[i + open.len()..];
    let Some(j) = rest.find(&close) else { return String::new() };
    let mut inner = &rest[..j];
    if let Some(s) = inner.strip_prefix("<![CDATA[") {
        inner = s;
    }
    if let Some(s) = inner.strip_suffix("]]>") {
        inner = s;
    }
    inner.trim().to_string()
}

fn finite_count(s: &str) -> u32 {
    let t = s.trim();
    if t.is_empty() {
        return 0;
    }
    t.parse::<f64>().ok().filter(|f| f.is_finite() && *f > 0.0).map(|f| f as u32).unwrap_or(0)
}

pub fn parse_nyaa(xml: &str) -> Vec<TorrentResult> {
    let mut out = Vec::new();
    for item in xml.split("<item>").skip(1) {
        let info_hash = nyaa_tag(item, "nyaa:infoHash").to_lowercase();
        let name = unescape_entities(&nyaa_tag(item, "title"));
        if info_hash.is_empty() || name.is_empty() {
            continue;
        }
        let date = nyaa_tag(item, "pubDate");
        out.push(TorrentResult {
            magnet: build_magnet(&info_hash, Some(&name), &[]),
            size_bytes: parse_size(&nyaa_tag(item, "nyaa:size")),
            seeders: finite_count(&nyaa_tag(item, "nyaa:seeders")),
            leechers: finite_count(&nyaa_tag(item, "nyaa:leechers")),
            source: "nyaa".into(),
            added: parse_unix_seconds(Some(&date)),
            info_hash,
            name,
            ..Default::default()
        });
    }
    out
}

async fn nyaa(query: &str) -> Res {
    let params = search_params(&[("page", "rss"), ("q", query.trim()), ("c", "0_0"), ("f", "0")]);
    let xml = get_text(&format!("https://nyaa.si/?{params}"), DEFAULT_RETRIES, "Nyaa").await?;
    Ok(parse_nyaa(&xml))
}

pub fn nyaa_search(q: &str) -> BoxFut<'_, Res> {
    Box::pin(nyaa(q))
}

// ---- SubsPlease ----------------------------------------------------------

const SP_RES: [&str; 3] = ["1080", "720", "480"];

#[derive(Deserialize, Default, Clone)]
struct SpDownload {
    res: Option<String>,
    magnet: Option<String>,
}
#[derive(Deserialize, Default)]
struct SpEntry {
    show: Option<String>,
    episode: Option<String>,
    release_date: Option<String>,
    downloads: Option<Vec<SpDownload>>,
}

/// The API answers an object keyed by release, in its own order (or `[]`).
struct Ordered(Vec<SpEntry>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object or array")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Ordered, A::Error> {
                let mut out = Vec::new();
                while let Some((_k, v)) = m.next_entry::<String, Value>()? {
                    out.push(serde_json::from_value(v).unwrap_or_default());
                }
                Ok(Ordered(out))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> Result<Ordered, A::Error> {
                while s.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(Ordered(Vec::new()))
            }
            fn visit_unit<E>(self) -> Result<Ordered, E> {
                Ok(Ordered(Vec::new()))
            }
        }
        d.deserialize_any(V)
    }
}

fn pick_best(downloads: &[SpDownload]) -> Option<&SpDownload> {
    for res in SP_RES {
        if let Some(d) = downloads.iter().find(|d| d.res.as_deref() == Some(res) && d.magnet.as_deref().is_some_and(|m| !m.is_empty())) {
            return Some(d);
        }
    }
    downloads.iter().find(|d| d.magnet.as_deref().is_some_and(|m| !m.is_empty()))
}

pub fn parse_subsplease(body: &str) -> anyhow::Result<Vec<TorrentResult>> {
    static XL: OnceLock<Regex> = OnceLock::new();
    let xl = XL.get_or_init(|| Regex::new(r"[?&]xl=(\d+)").unwrap());
    let Ordered(entries) = serde_json::from_str(body)?;
    let mut out = Vec::new();
    for entry in entries {
        let downloads = entry.downloads.unwrap_or_default();
        let Some(dl) = pick_best(&downloads) else { continue };
        let magnet = dl.magnet.clone().unwrap_or_default();
        let Some(parsed) = parse_magnet(&magnet) else { continue };
        let show = entry.show.unwrap_or_else(|| "Unknown".into());
        let ep = entry.episode.filter(|e| !e.is_empty()).map(|e| format!(" - {e}")).unwrap_or_default();
        out.push(TorrentResult {
            info_hash: parsed.info_hash,
            name: format!("{show}{ep} [{}p]", dl.res.as_deref().unwrap_or("?")),
            size_bytes: xl.captures(&magnet).and_then(|c| c[1].parse().ok()).unwrap_or(0),
            source: "subsplease".into(),
            magnet: parsed.magnet,
            added: parse_unix_seconds(entry.release_date.as_deref()),
            ..Default::default()
        });
    }
    Ok(out)
}

async fn subsplease(query: &str) -> Res {
    let q = query.trim();
    let params = if q.is_empty() {
        search_params(&[("tz", "UTC"), ("f", "latest")])
    } else {
        search_params(&[("tz", "UTC"), ("f", "search"), ("s", q)])
    };
    let body = get_text(&format!("https://subsplease.org/api/?{params}"), DEFAULT_RETRIES, "SubsPlease").await?;
    parse_subsplease(&body)
}

pub fn subsplease_search(q: &str) -> BoxFut<'_, Res> {
    Box::pin(subsplease(q))
}

// ---- The Pirate Bay (apibay) ----------------------------------------------

const APIBAY: &str = "https://apibay.org";
const MOVIE_CATS: [i64; 4] = [201, 202, 207, 209];
const TV_CATS: [i64; 2] = [205, 208];
const ZERO_HASH: &str = "0000000000000000000000000000000000000000";

fn str_field(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn tpb_result(it: &Value, source: &str) -> Option<TorrentResult> {
    let info_hash = str_field(it, "info_hash").to_lowercase();
    if info_hash.is_empty() || info_hash == ZERO_HASH || str_field(it, "id") == "0" {
        return None;
    }
    let name = Some(str_field(it, "name")).filter(|s| !s.is_empty()).unwrap_or_else(|| "Unknown".into());
    let num = |k: &str| js_number(it.get(k)).filter(|n| *n > 0.0);
    Some(TorrentResult {
        magnet: build_magnet(&info_hash, Some(&name), &[]),
        info_hash,
        name,
        size_bytes: num("size").unwrap_or(0.0) as u64,
        seeders: num("seeders").unwrap_or(0.0) as u32,
        leechers: num("leechers").unwrap_or(0.0) as u32,
        num_files: num("num_files").map(|n| n as u32),
        source: source.into(),
        added: js_number(it.get("added")).filter(|n| *n != 0.0).map(|n| n as i64),
        ..Default::default()
    })
}

async fn tpb_items(url: &str) -> anyhow::Result<Vec<Value>> {
    let v: Value = get_json(url, 1, "Pirate Bay", false).await?;
    Ok(match v {
        Value::Array(a) => a,
        _ => Vec::new(),
    })
}

fn is_sentinel(items: &[Value]) -> bool {
    items.len() == 1 && str_field(&items[0], "id") == "0"
}

pub fn map_tpb(items: &[Value], query: &str, cats: &[i64], source: &str) -> Vec<TorrentResult> {
    let q = query.trim();
    items
        .iter()
        .filter(|it| q.is_empty() || js_number(it.get("category")).is_some_and(|c| cats.contains(&(c as i64)) && c.fract() == 0.0))
        .filter_map(|it| tpb_result(it, source))
        .collect()
}

async fn tpb(query: &str, cats: &'static [i64], browse: &'static str, source: &'static str) -> Res {
    let q = query.trim();
    let items = if q.is_empty() {
        tpb_items(&format!("{APIBAY}/precompiled/data_top100_{browse}.json")).await?
    } else {
        let enc = super::net::encode_uri_component(q);
        let first = tpb_items(&format!("{APIBAY}/q.php?q={enc}")).await?;
        if is_sentinel(&first) {
            // Re-roll apibay's per-URL cache with the explicit-category form.
            tpb_items(&format!("{APIBAY}/q.php?q={enc}&cat=0")).await?
        } else {
            first
        }
    };
    Ok(map_tpb(&items, q, cats, source))
}

pub fn tpb_movies_search(q: &str) -> BoxFut<'_, Res> {
    Box::pin(tpb(q, &MOVIE_CATS, "207", "tpb-movies"))
}
pub fn tpb_tv_search(q: &str) -> BoxFut<'_, Res> {
    Box::pin(tpb(q, &TV_CATS, "208", "tpb-tv"))
}

// ---- BitTorrented --------------------------------------------------------

pub const BITTORRENTED: &str = "https://bittorrented.com";
const BT_MIN_QUERY: usize = 3;

#[derive(Deserialize, Default)]
pub struct BtResult {
    torrent_infohash: Option<String>,
    torrent_name: Option<String>,
    torrent_total_size: Option<f64>,
    torrent_seeders: Option<f64>,
    torrent_leechers: Option<f64>,
    torrent_file_count: Option<f64>,
    torrent_created_at: Option<String>,
}
#[derive(Deserialize, Default)]
struct BtResponse {
    results: Option<Vec<BtResult>>,
}

pub fn map_bittorrented(results: Vec<BtResult>, id: &str) -> Vec<TorrentResult> {
    let mut out = Vec::new();
    for r in results {
        let Some(info_hash) = r.torrent_infohash.map(|h| h.to_lowercase()) else { continue };
        if info_hash.len() != 40 || !info_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = r.torrent_name.filter(|n| !n.is_empty()).unwrap_or_else(|| info_hash.clone());
        out.push(TorrentResult {
            magnet: build_magnet(&info_hash, Some(&name), &[]),
            size_bytes: r.torrent_total_size.unwrap_or(0.0).max(0.0) as u64,
            seeders: r.torrent_seeders.unwrap_or(0.0).max(0.0) as u32,
            leechers: r.torrent_leechers.unwrap_or(0.0).max(0.0) as u32,
            num_files: r.torrent_file_count.map(|n| n.max(0.0) as u32),
            source: id.into(),
            added: r.torrent_created_at.as_deref().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp()).or_else(|| parse_unix_seconds(Some(s)))),
            info_hash,
            name,
            ..Default::default()
        });
    }
    out
}

async fn bittorrented(query: &str) -> Res {
    let q = query.trim();
    // The API rejects fewer than 3 characters, so a short query is no results.
    if q.chars().count() < BT_MIN_QUERY {
        return Ok(Vec::new());
    }
    let params = search_params(&[("q", q), ("type", "video"), ("limit", "50"), ("sortBy", "seeders"), ("sortOrder", "desc")]);
    let json: BtResponse = get_json(&format!("{BITTORRENTED}/api/search/torrents?{params}"), 1, "BitTorrented", true).await?;
    Ok(map_bittorrented(json.results.unwrap_or_default(), "bittorrented"))
}

pub fn bittorrented_search(q: &str) -> BoxFut<'_, Res> {
    Box::pin(bittorrented(q))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const A: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    #[test]
    fn yts_maps() {
        let j: YtsResponse = serde_json::from_value(json!({"data":{"movies":[{"title_long":"Movie (2020)","date_uploaded_unix":1700000000,
            "torrents":[{"hash":A,"quality":"1080p","type":"web","size_bytes":1000,"seeds":5,"peers":2},{"quality":"720p"}]}]}}))
        .unwrap();
        let r = map_yts(j);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "Movie (2020) [1080p web]");
        assert_eq!(r[0].info_hash, A.to_lowercase());
        assert_eq!((r[0].seeders, r[0].leechers, r[0].size_bytes, r[0].added), (5, 2, 1000, Some(1700000000)));
    }

    #[test]
    fn nyaa_parses() {
        let xml = format!(
            "<rss><channel><item><title><![CDATA[[Grp] Show &amp; Co - 01]]></title><pubDate>Tue, 30 Jun 2026 00:00:00 -0000</pubDate>\
             <nyaa:seeders>12</nyaa:seeders><nyaa:leechers>x</nyaa:leechers><nyaa:infoHash>{A}</nyaa:infoHash><nyaa:size>1.5 GiB</nyaa:size></item>\
             <item><title>no hash</title></item></channel></rss>"
        );
        let r = parse_nyaa(&xml);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "[Grp] Show & Co - 01");
        assert_eq!((r[0].seeders, r[0].leechers), (12, 0));
        assert_eq!(r[0].size_bytes, 1610612736);
        assert_eq!(r[0].added, Some(1782777600));
    }

    #[test]
    fn subsplease_parses() {
        let h = "b".repeat(40);
        let body = format!(
            r#"{{"z":{{"show":"Zed","episode":"03","release_date":"Wed, 10 Dec 2025 15:31:23 +0000","downloads":[{{"res":"720","magnet":"magnet:?xt=urn:btih:{h}&xl=99"}},{{"res":"1080","magnet":"magnet:?xt=urn:btih:{h}&xl=500"}}]}},
               "a":{{"show":"Ay","downloads":[{{"res":"480"}}]}}}}"#
        );
        let r = parse_subsplease(&body).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].name, "Zed - 03 [1080p]");
        assert_eq!(r[0].size_bytes, 500);
        assert!(r[0].added.is_some());
        assert!(parse_subsplease("[]").unwrap().is_empty());
    }

    #[test]
    fn tpb_maps() {
        let items = vec![
            json!({"id":"1","name":"Movie","info_hash":A,"seeders":"10","leechers":"2","num_files":"3","size":"1234","added":"1700000000","category":"207"}),
            json!({"id":"2","name":"Album","info_hash":"c".repeat(40),"seeders":"1","category":"101"}),
            json!({"id":"3","name":"Zero","info_hash":ZERO_HASH,"category":"207"}),
        ];
        let r = map_tpb(&items, "movie", &MOVIE_CATS, "tpb-movies");
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].seeders, r[0].num_files, r[0].size_bytes, r[0].added), (10, Some(3), 1234, Some(1700000000)));
        assert_eq!(map_tpb(&items, "", &MOVIE_CATS, "tpb-movies").len(), 2);
        assert!(is_sentinel(&[json!({"id":"0","name":"No results returned","info_hash":ZERO_HASH})]));
    }

    #[test]
    fn bittorrented_maps() {
        let rows: Vec<BtResult> = serde_json::from_value(json!([
            {"torrent_infohash":A,"torrent_name":"Film","torrent_total_size":2048,"torrent_seeders":null,"torrent_leechers":4,"torrent_file_count":2,"torrent_created_at":"2025-01-02T03:04:05.000Z"},
            {"torrent_infohash":"nothex","torrent_name":"Bad"}
        ]))
        .unwrap();
        let r = map_bittorrented(rows, "bittorrented");
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].seeders, r[0].leechers, r[0].num_files), (0, 4, Some(2)));
        assert_eq!(r[0].added, Some(1735787045));
    }
}
