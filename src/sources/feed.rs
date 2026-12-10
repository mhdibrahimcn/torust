//! Port of sources/feed.ts: an indexer the user added (a URL with a {query}
//! slot answering RSS or Atom), read by shape. See the TS for the rules:
//! a row offers, best first, a magnet link anywhere in it; else its own
//! .torrent file; else a field named like a hash holding an info hash.
use super::magnet::{build_magnet, normalize_info_hash, parse_magnet, ParsedMagnet};
use super::net::{encode_uri_component, fetch, read_capped, HttpError};
use super::{BoxFut, Source};
use crate::types::{SourceGroup, TorrentResult, LINK_KEY};
use crate::util::format::{clean_text, parse_size, truncate};
use regex::Regex;
use sha1::{Digest, Sha1};
use std::sync::OnceLock;
use std::time::Duration;

pub const QUERY_SLOT: &str = "{query}";
pub const FEED_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_ROWS: usize = 100;
const MAX_FEED_MB: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
pub struct FeedReport {
    /// Rows the feed held.
    pub read: usize,
    /// Rows dropped for offering no magnet link, .torrent file or info hash.
    pub skipped: usize,
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        fn $name() -> &'static Regex {
            static R: OnceLock<Regex> = OnceLock::new();
            R.get_or_init(|| Regex::new($pat).unwrap())
        }
    };
}

re!(entity_re, r"(?i)&(#x[0-9a-f]+|#\d+|[a-z]+);");
re!(cdata_re, r"<!\[CDATA\[((?s).*?)\]\]>");
re!(
    token_re,
    r#"<!\[CDATA\[(?s:.*?)\]\]>|<(/?)([A-Za-z_][A-Za-z0-9_.:-]*)((?:\s+[A-Za-z0-9_.:-]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(/?)>"#
);
re!(attr_re, r#"([A-Za-z0-9_.:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#);
re!(placeholder_re, r"\x00(\d+)\x00");
re!(magnet_scan_re, r#"(?i)magnet:\?[^\s"'<>]+"#);
re!(xl_re, r"[?&]xl=(\d+)");
re!(open_item_re, r"(?i)<(item|entry)(?:\s[^>]*)?>");
re!(close_item_re, r"(?i)</item\s*>");
re!(close_entry_re, r"(?i)</entry\s*>");
re!(feed_root_re, r"(?i)<(rss|feed|rdf:rdf|channel)[\s>]");
re!(error_tag_re, r"(?i)<error\b([^>]*)>");
re!(typed_tail_re, r"(?i)^\S+$");
re!(link_tail_re, r"(?i)^[^\s?#]+\.torrent(?:[?#]\S*)?$");
re!(scheme_re, r"(?i)^[a-z][a-z0-9+.-]*:");
re!(hash_value_re, r"(?i)^(?:[a-f0-9]{40}|[a-z2-7]{32})$");
re!(count_value_re, r"^\d{1,9}$");
re!(charset_re, r#"(?i)charset\s*=\s*["']?([^"';\s]+)"#);
re!(xml_decl_re, r#"(?i)^\s*<\?xml\b[^>]*?\bencoding\s*=\s*["']([^"']+)["']"#);

/// One pass, so a doubly escaped value comes down one level and no further.
pub fn decode_entities(s: &str) -> String {
    entity_re()
        .replace_all(s, |c: &regex::Captures| {
            let whole = c[0].to_string();
            let body = &c[1];
            if !body.starts_with('#') {
                return match body.to_ascii_lowercase().as_str() {
                    "amp" => "&".into(),
                    "lt" => "<".into(),
                    "gt" => ">".into(),
                    "quot" => "\"".into(),
                    "apos" => "'".into(),
                    "nbsp" => "\u{a0}".into(),
                    _ => whole,
                };
            }
            let hex = body.as_bytes().get(1).is_some_and(|b| b.eq_ignore_ascii_case(&b'x'));
            let digits = if hex { &body[2..] } else { &body[1..] };
            match u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok().filter(|c| *c > 0 && *c <= 0x10ffff) {
                Some(code) => char::from_u32(code).map(String::from).unwrap_or(whole),
                None => whole,
            }
        })
        .into_owned()
}

/// The name after any namespace prefix, lowercased.
fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_lowercase()
}

#[derive(Debug, Clone)]
struct Field {
    name: String,
    value: String,
}

/// CDATA is literal, everything else is escaped.
fn text_of(inner: &str) -> String {
    let mut literal: Vec<String> = Vec::new();
    let escaped = cdata_re().replace_all(inner, |c: &regex::Captures| {
        literal.push(c[1].to_string());
        format!("\x00{}\x00", literal.len() - 1)
    });
    let decoded = decode_entities(&escaped);
    placeholder_re()
        .replace_all(&decoded, |c: &regex::Captures| {
            c[1].parse::<usize>().ok().and_then(|i| literal.get(i).cloned()).unwrap_or_default()
        })
        .trim()
        .to_string()
}

const TORRENT_FILE: &str = "torrent file";

fn fields_of(item: &str) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut open: Option<(String, usize)> = None;
    for m in token_re().captures_iter(item) {
        let Some(name) = m.get(2) else { continue };
        let name = name.as_str();
        let whole = m.get(0).unwrap();
        if !m[1].is_empty() {
            if let Some((o, from)) = &open {
                if o == name {
                    fields.push(Field { name: local(name), value: text_of(&item[*from..whole.start()]) });
                }
            }
            open = None;
            continue;
        }
        let mut attrs: Vec<(String, String)> = Vec::new();
        for a in attr_re().captures_iter(m.get(3).map(|x| x.as_str()).unwrap_or("")) {
            let v = a.get(2).or(a.get(3)).map(|x| x.as_str()).unwrap_or("");
            let k = local(&a[1]);
            let v = decode_entities(v).trim().to_string();
            // Map semantics: a later duplicate replaces the value in place.
            if let Some(slot) = attrs.iter_mut().find(|(ak, _)| *ak == k) {
                slot.1 = v;
            } else {
                attrs.push((k, v));
            }
        }
        let get = |k: &str| attrs.iter().find(|(ak, _)| ak == k).map(|(_, v)| v.clone());
        match (get("name"), get("value")) {
            (Some(key), Some(value)) => fields.push(Field { name: key.to_lowercase(), value }),
            _ => {
                for (k, v) in &attrs {
                    fields.push(Field { name: k.clone(), value: v.clone() });
                }
            }
        }
        if let Some(file) = get("url").or_else(|| get("href")) {
            if get("type").unwrap_or_default().to_ascii_lowercase().contains("bittorrent") {
                fields.push(Field { name: TORRENT_FILE.into(), value: file });
            }
        }
        open = if !m[4].is_empty() { None } else { Some((name.to_string(), whole.end())) };
    }
    fields
}

fn pick<'a>(fields: &'a [Field], name: impl Fn(&str) -> bool, value: impl Fn(&str) -> bool) -> Option<&'a str> {
    fields.iter().find(|f| name(&f.name) && value(&f.value)).map(|f| f.value.as_str())
}

fn non_blank(v: &str) -> bool {
    v.chars().any(|c| !c.is_whitespace())
}

fn count(fields: &[Field], name: impl Fn(&str) -> bool) -> Option<u32> {
    pick(fields, name, |v| count_value_re().is_match(v)).and_then(|v| v.parse().ok())
}

fn magnet_in(item: &str) -> Option<ParsedMagnet> {
    let flat = decode_entities(&item.replace("<![CDATA[", " ").replace("]]>", " "));
    for m in magnet_scan_re().find_iter(&flat) {
        if let Some(p) = parse_magnet(&decode_entities(m.as_str())) {
            return Some(p);
        }
    }
    None
}

fn size_of(fields: &[Field], magnet: &str) -> u64 {
    let bytes = match pick(fields, |n| n == "size" || n == "contentlength", non_blank) {
        None => 0,
        Some(raw) if !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()) => raw.parse().unwrap_or(0),
        Some(raw) => parse_size(raw),
    };
    if bytes > 0 {
        return bytes;
    }
    xl_re().captures(magnet).and_then(|c| c[1].parse().ok()).unwrap_or(0)
}

fn starts_http(s: &str) -> Option<&str> {
    let l = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    if l.starts_with("https://") {
        Some(&s[8..])
    } else if l.starts_with("http://") {
        Some(&s[7..])
    } else {
        None
    }
}

/// `^${lead}${tail}` where lead is https?:// or (with a base) no scheme at all.
fn address_matches(s: &str, relative_ok: bool, tail: &Regex) -> bool {
    if let Some(rest) = starts_http(s) {
        if tail.is_match(rest) {
            return true;
        }
    }
    relative_ok && !scheme_re().is_match(s) && tail.is_match(s)
}

fn torrent_file_of(fields: &[Field], base: Option<&str>) -> Option<String> {
    let rel = base.is_some();
    let raw = pick(fields, |n| n == TORRENT_FILE, |v| address_matches(v, rel, typed_tail_re()))
        .or_else(|| pick(fields, |n| matches!(n, "link" | "url" | "href"), |v| address_matches(v, rel, link_tail_re())))?;
    if starts_http(raw).is_some() {
        return Some(raw.to_string());
    }
    let base = url::Url::parse(base?).ok()?;
    base.join(raw).ok().map(|u| u.to_string())
}

/// An item cut at the first CDATA that never closes.
fn closed(item: &str) -> &str {
    let from = item.rfind("]]>").map(|i| i + 1).unwrap_or(0);
    match item[from..].find("<![CDATA[") {
        Some(i) => &item[..from + i],
        None => item,
    }
}

fn to_result(item: &str, source: &str, base: Option<&str>) -> Option<TorrentResult> {
    let fields = fields_of(closed(item));
    let title = pick(&fields, |n| n == "title", non_blank).map(String::from);

    let (info_hash, id_name, magnet, link) = match magnet_in(item) {
        Some(p) => (p.info_hash, p.name.unwrap_or_default(), p.magnet, None),
        None => {
            let hash = pick(&fields, |n| n.contains("hash") || n.contains("btih"), |v| hash_value_re().is_match(v));
            let info_hash = hash.and_then(normalize_info_hash);
            match torrent_file_of(&fields, base) {
                Some(link) => {
                    // Added through its file even when there is a hash: only the
                    // file says whether the torrent is private.
                    let key = info_hash.unwrap_or_else(|| format!("{LINK_KEY}{}", &hex::encode(Sha1::digest(link.as_bytes()))[..16]));
                    (key, "untitled".to_string(), String::new(), Some(link))
                }
                None => {
                    let h = info_hash?;
                    let magnet = build_magnet(&h, Some(title.as_deref().unwrap_or(&h)), &[]);
                    (h.clone(), h, magnet, None)
                }
            }
        }
    };

    let seeders = count(&fields, |n| matches!(n, "seed" | "seeds" | "seeder" | "seeders"));
    let peers = count(&fields, |n| n == "peer" || n == "peers");
    let leechers = count(&fields, |n| matches!(n, "leech" | "leechs" | "leecher" | "leechers"))
        .unwrap_or_else(|| peers.map(|p| p.saturating_sub(seeders.unwrap_or(0))).unwrap_or(0));
    let added = super::net::parse_unix_seconds(pick(&fields, |n| matches!(n, "pubdate" | "published" | "updated" | "date"), non_blank));

    Some(TorrentResult {
        size_bytes: size_of(&fields, &magnet),
        info_hash,
        name: title.unwrap_or(id_name),
        seeders: seeders.unwrap_or(0),
        leechers,
        source: source.to_string(),
        magnet,
        added,
        health_known: seeders.map(|_| true),
        link,
        num_files: None,
    })
}

fn items_of(document: &str) -> Vec<&str> {
    let xml = match document.rfind('>') {
        Some(i) => &document[..=i],
        None => "",
    };
    let mut out = Vec::new();
    let mut unclosed: Vec<String> = Vec::new();
    let mut pos = 0;
    while let Some(m) = open_item_re().captures_at(xml, pos) {
        let whole = m.get(0).unwrap();
        pos = whole.end();
        let tag = m[1].to_ascii_lowercase();
        if unclosed.contains(&tag) {
            continue;
        }
        let close = if tag == "item" { close_item_re() } else { close_entry_re() };
        match close.find_at(xml, pos) {
            Some(end) => {
                out.push(&xml[pos..end.start()]);
                pos = end.end();
            }
            None => unclosed.push(tag),
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct ReadFeed {
    pub is_feed: bool,
    pub read: usize,
    pub skipped: usize,
    pub results: Vec<TorrentResult>,
}

/// Pure: read a feed document. `base` resolves relative .torrent addresses.
pub fn read_feed(xml: &str, source: &str, base: Option<&str>) -> ReadFeed {
    let mut results: Vec<TorrentResult> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let (mut read, mut skipped) = (0, 0);
    for item in items_of(xml) {
        read += 1;
        match to_result(item, source, base) {
            None => skipped += 1,
            Some(r) => {
                if seen.insert(r.info_hash.clone()) {
                    results.push(r);
                }
            }
        }
    }
    results.sort_by(|a, b| b.seeders.cmp(&a.seeders));
    results.truncate(MAX_ROWS);
    ReadFeed { is_feed: read > 0 || feed_root_re().is_match(xml), read, skipped, results }
}

/// What a non-feed document says about itself, with request keys taken out.
fn complaint_in(xml: &str, url: &str) -> String {
    let Some(c) = error_tag_re().captures(xml) else { return String::new() };
    for a in attr_re().captures_iter(&c[1]) {
        if local(&a[1]) != "description" {
            continue;
        }
        let mut text = decode_entities(a.get(2).or(a.get(3)).map(|x| x.as_str()).unwrap_or("")).trim().to_string();
        if let Ok(asked) = url::Url::parse(url) {
            let mut keys: Vec<String> = asked.query_pairs().map(|(_, v)| v.into_owned()).filter(|v| v.chars().count() >= 4).collect();
            keys.extend(asked.path().split('/').filter(|s| s.chars().count() >= 16).map(String::from));
            for k in keys {
                text = text.split(k.as_str()).collect::<Vec<_>>().join("…");
            }
        }
        if !text.is_empty() {
            return format!(": {}", truncate(&clean_text(&text), 80));
        }
    }
    String::new()
}

/// decodeText (util/decode.ts): UTF-8 if valid, else UTF-16LE by BOM, else the
/// first declared encoding known, else lossy UTF-8.
pub fn decode_text(bytes: &[u8], declared: &[Option<&str>]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.strip_prefix('\u{feff}').unwrap_or(s).to_string();
    }
    let marked = (bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0xfe).then_some("utf-16le");
    for label in std::iter::once(marked).chain(declared.iter().copied()) {
        let Some(name) = label.map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let lower = name.to_ascii_lowercase();
        if lower == "utf-8" || lower == "utf8" {
            continue;
        }
        if let Some(enc) = encoding_rs::Encoding::for_label(name.as_bytes()) {
            let (cow, _) = enc.decode_with_bom_removal(bytes);
            return cow.into_owned();
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn declared_encoding(body: &[u8]) -> Option<String> {
    let head: String = body.iter().take(200).map(|&b| b as char).collect();
    xml_decl_re().captures(&head).map(|c| c[1].to_string())
}

pub struct FeedSource {
    pub id: String,
    pub label: String,
    pub url: String,
    pub groups: Vec<SourceGroup>,
}

impl FeedSource {
    /// The search, with its read/skipped counts (feedReportOf in the TS).
    pub async fn search_report(&self, query: &str) -> anyhow::Result<(Vec<TorrentResult>, FeedReport)> {
        let url = self.url.split(QUERY_SLOT).collect::<Vec<_>>().join(&encode_uri_component(query.trim()));
        let label = &self.label;
        let fetched = tokio::time::timeout(FEED_TIMEOUT, async {
            let res = fetch(&url, 1, false).await?;
            let status = res.status();
            if !status.is_success() {
                return Err(HttpError::new(status.as_u16(), "").into());
            }
            let ct = res.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(String::from);
            let body = read_capped(res, MAX_FEED_MB * 1024 * 1024).await?;
            Ok::<_, anyhow::Error>((ct, body))
        })
        .await;
        // Every failure is reworded by label alone: the URL can hold a key.
        let (ct, body) = match fetched {
            Err(_) => return Err(HttpError::new(0, format!("{label} did not answer in {}s", FEED_TIMEOUT.as_secs())).into()),
            Ok(Err(e)) => {
                let status = e.downcast_ref::<HttpError>().map(|h| h.status).unwrap_or(0);
                let msg = if status > 0 { format!("{label} returned {status}") } else { format!("{label} did not answer") };
                return Err(HttpError::new(status, msg).into());
            }
            Ok(Ok(v)) => v,
        };
        let Some(body) = body else {
            return Err(HttpError::new(0, format!("{label} answered with more than {MAX_FEED_MB} MB")).into());
        };
        let charset = ct.as_deref().and_then(|c| charset_re().captures(c)).map(|c| c[1].to_string());
        let xml = decode_text(&body, &[declared_encoding(&body).as_deref(), charset.as_deref()]);
        let feed = read_feed(&xml, &self.id, Some(&url));
        if !feed.is_feed {
            return Err(HttpError::new(0, format!("{label} did not answer with a feed{}", complaint_in(&xml, &url))).into());
        }
        if feed.read > 0 && feed.results.is_empty() {
            let n = feed.read;
            return Err(HttpError::new(
                0,
                format!(
                    "{label} answered with {n} row{}, none with a magnet link, a .torrent file or an info hash",
                    if n == 1 { "" } else { "s" }
                ),
            )
            .into());
        }
        Ok((feed.results, FeedReport { read: feed.read, skipped: feed.skipped }))
    }
}

impl Source for FeedSource {
    fn id(&self) -> String {
        self.id.clone()
    }
    fn label(&self) -> String {
        self.label.clone()
    }
    fn groups(&self) -> &[SourceGroup] {
        &self.groups
    }
    fn homepage(&self) -> String {
        // The origin alone: the path and query can hold the user's key.
        url::Url::parse(&self.url).map(|u| u.origin().ascii_serialization()).unwrap_or_default()
    }
    fn reports_health(&self) -> bool {
        // Decided row by row (TorrentResult.health_known).
        false
    }
    fn search<'a>(&'a self, query: &'a str) -> BoxFut<'a, anyhow::Result<Vec<TorrentResult>>> {
        Box::pin(async move { self.search_report(query).await.map(|(r, _)| r) })
    }
    fn search_with_report<'a>(&'a self, query: &'a str) -> BoxFut<'a, anyhow::Result<(Vec<TorrentResult>, Option<FeedReport>)>> {
        Box::pin(async move { self.search_report(query).await.map(|(r, rep)| (r, Some(rep))) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccc";

    fn rss(items: &[&str]) -> String {
        format!(r#"<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"><channel><title>Index</title>{}</channel></rss>"#, items.join(""))
    }

    fn pairs_magnet() -> String {
        format!(
            r#"<item>
  <title>Alpha Release 1080p</title>
  <pubDate>Sat, 11 Apr 2026 21:34:00 -0600</pubDate>
  <size>388895872</size>
  <link>magnet:?xt=urn:btih:{A}&amp;dn=Alpha+Release&amp;tr=udp:%2F%2Ft.example:1337</link>
  <enclosure url="magnet:?xt=urn:btih:{A}&amp;dn=Alpha+Release&amp;tr=udp:%2F%2Ft.example:1337" length="388895872" type="application/x-bittorrent" />
  <x:attr name="seeders" value="120" />
  <x:attr name="peers" value="150" />
  <x:attr name="infohash" value="{A}" />
  <x:attr name="minimumseedtime" value="172800" />
</item>"#
        )
    }
    fn pairs_hash() -> String {
        format!(
            r#"<item>
  <title>Beta Release</title>
  <link>https://tracker.example/download.php?torrent=7&amp;passkey=s3cret</link>
  <enclosure url="https://tracker.example/download.php?torrent=7&amp;passkey=s3cret" length="0" type="application/x-bittorrent" />
  <x:attr name="size" value="316477946" />
  <x:attr name="seeders" value="7" />
  <x:attr name="peers" value="7" />
  <x:attr name="infohash" value="{B}" />
</item>"#
        )
    }
    fn elements() -> String {
        format!(
            r#"<item>
  <title>Gamma Episode 06</title>
  <link>https://index.example/download/1.torrent</link>
  <pubDate>Fri, 02 Oct 2026 03:05:48 -0000</pubDate>
  <n:seeders>38</n:seeders>
  <n:leechers>4</n:leechers>
  <n:infoHash>{C}</n:infoHash>
  <n:size>1.5 GiB</n:size>
  <description><![CDATA[<a href="https://index.example/view/1">#1 | Gamma</a> | <title>not the title</title>]]></description>
</item>"#
        )
    }
    const LINK_ONLY: &str = r#"<item>
  <title>Delta Release</title>
  <link>https://proxy.example/dl/site/?apikey=s3cret&amp;path=abc</link>
  <enclosure url="https://proxy.example/dl/site/?apikey=s3cret&amp;path=abc" length="2538463390" type="application/x-bittorrent" />
  <x:attr name="seeders" value="9" />
</item>"#;
    const PAGE_ONLY: &str = r#"<item>
  <title>Zeta Release</title>
  <link>https://index.example/view/9?name=zeta.torrent</link>
  <enclosure url="https://index.example/cover/9.jpg" length="1024" type="image/jpeg" />
  <x:attr name="seeders" value="3" />
</item>"#;

    #[test]
    fn pairs_and_peers() {
        let r = read_feed(&rss(&[&pairs_magnet()]), "custom:mine", None).results;
        assert_eq!(r.len(), 1);
        let r = &r[0];
        assert_eq!(r.info_hash, A);
        assert_eq!(r.name, "Alpha Release 1080p");
        assert_eq!((r.size_bytes, r.seeders, r.leechers), (388895872, 120, 30));
        assert_eq!(r.magnet, format!("magnet:?xt=urn:btih:{A}&dn=Alpha+Release&tr=udp:%2F%2Ft.example:1337"));
        assert_eq!(r.added, Some(1775964840));
        assert_eq!(r.health_known, Some(true));
    }

    #[test]
    fn hash_link_and_elements() {
        let bare = format!(r#"<item><title>Beta Release</title><x:attr name="infohash" value="{B}" /></item>"#);
        let r = &read_feed(&rss(&[&bare]), "c", None).results[0];
        assert!(r.magnet.contains(&format!("magnet:?xt=urn:btih:{B}&dn=Beta%20Release")));
        assert!(r.link.is_none());

        let r = &read_feed(&rss(&[&pairs_hash()]), "c", None).results[0];
        assert_eq!((r.info_hash.as_str(), r.size_bytes, r.seeders, r.leechers, r.magnet.as_str()), (B, 316477946, 7, 0, ""));
        assert_eq!(r.link.as_deref(), Some("https://tracker.example/download.php?torrent=7&passkey=s3cret"));

        let r = &read_feed(&rss(&[&elements()]), "c", None).results[0];
        assert_eq!((r.info_hash.as_str(), r.name.as_str(), r.seeders, r.leechers), (C, "Gamma Episode 06", 38, 4));
        assert_eq!(r.size_bytes, 1610612736);
    }

    #[test]
    fn link_only_rows() {
        let f = read_feed(&rss(&[LINK_ONLY]), "c", None);
        assert_eq!((f.read, f.skipped), (1, 0));
        let r = &f.results[0];
        assert_eq!((r.name.as_str(), r.seeders, r.magnet.as_str()), ("Delta Release", 9, ""));
        assert_eq!(r.link.as_deref(), Some("https://proxy.example/dl/site/?apikey=s3cret&path=abc"));
        assert!(r.info_hash.starts_with("link:") && r.info_hash.len() == 5 + 16);
        let other = LINK_ONLY.replace("path=abc", "path=xyz");
        assert_eq!(read_feed(&rss(&[LINK_ONLY, &other, LINK_ONLY]), "c", None).results.len(), 2);

        let plain = "<item><title>One</title><link>https://index.example/dl/1.torrent?k=v</link></item>";
        let atom = r#"<entry><title>Two</title>
      <link href="https://forum.example/viewtopic.php?t=2"/>
      <link rel="enclosure" type="application/x-bittorrent" href="https://forum.example/dl.php?t=2"/>
    </entry>"#;
        let f = read_feed(&format!("<feed>{plain}{atom}</feed>"), "c", None);
        assert_eq!(
            f.results.iter().map(|r| r.link.clone().unwrap()).collect::<Vec<_>>(),
            vec!["https://index.example/dl/1.torrent?k=v", "https://forum.example/dl.php?t=2"]
        );
    }

    #[test]
    fn magnets_in_descriptions_and_atom() {
        let upper = A.to_uppercase();
        let escaped = format!("<item><title>One</title><description>&lt;a href=&quot;magnet:?xt=urn:btih:{upper}&amp;amp;dn=One&quot;&gt;get&lt;/a&gt;</description></item>");
        let cdata = format!(r#"<item><title>Two</title><content:encoded><![CDATA[<a href="magnet:?xt=urn:btih:{B}&#038;dn=Two">get</a>]]></content:encoded></item>"#);
        let r = read_feed(&rss(&[&escaped, &cdata]), "c", None).results;
        assert_eq!(
            r.iter().map(|r| (r.info_hash.clone(), r.magnet.clone())).collect::<Vec<_>>(),
            vec![(A.to_string(), format!("magnet:?xt=urn:btih:{upper}&dn=One")), (B.to_string(), format!("magnet:?xt=urn:btih:{B}&dn=Two"))]
        );
        let atom = format!(
            r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Forum</title><entry>
      <title>Epsilon [2017, BDRemux 1080p]</title>
      <author><name>someone</name></author>
      <link href="https://forum.example/viewtopic.php?t=1"/>
      <link rel="enclosure" href="magnet:?xt=urn:btih:{A}&amp;tr=http%3A%2F%2Fbt.example%2Fann" type="application/x-bittorrent"/>
      <updated>2026-12-03T20:33:27+00:00</updated>
    </entry></feed>"#
        );
        let r = read_feed(&atom, "c", None).results;
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].info_hash.as_str(), r[0].name.as_str(), r[0].added), (A, "Epsilon [2017, BDRemux 1080p]", Some(1796330007)));
    }

    #[test]
    fn unknown_counts_skips_order() {
        let bare = format!("<item><title>Bare</title><link>magnet:?xt=urn:btih:{A}&amp;xl=2048</link></item>");
        let r = &read_feed(&rss(&[&bare]), "c", None).results[0];
        assert_eq!((r.seeders, r.leechers, r.size_bytes, r.health_known, r.added), (0, 0, 2048, None, None));

        let f = read_feed(&rss(&[PAGE_ONLY, &pairs_magnet(), &pairs_magnet()]), "c", None);
        assert_eq!((f.is_feed, f.read, f.skipped, f.results.len(), f.results[0].seeders), (true, 3, 1, 1, 120));

        let b = |h: &str| format!("<item><title>{}</title><link>magnet:?xt=urn:btih:{h}</link></item>", &h[..1]);
        let f = read_feed(&rss(&[&b(B), &b(C), &pairs_magnet()]), "c", None);
        assert_eq!(f.results.iter().map(|r| r.info_hash.as_str()).collect::<Vec<_>>(), vec![A, B, C]);

        let e = read_feed(&rss(&[]), "c", None);
        assert!(e.is_feed && e.read == 0);
        assert!(!read_feed("<html><body>Sign in</body></html>", "c", None).is_feed);
    }

    #[test]
    fn malformed_and_relative() {
        let t = std::time::Instant::now();
        assert!(read_feed(&format!("<rss>{}", "<item>".repeat(80_000)), "c", None).read == 0);
        assert_eq!(read_feed(&format!("<rss>{}", "<item x".repeat(80_000)), "c", None).read, 0);
        let open = format!("<item><title>T</title><link>magnet:?xt=urn:btih:{A}</link>{}</item>", "<![CDATA[".repeat(40_000));
        assert_eq!(read_feed(&rss(&[&open]), "c", None).results[0].info_hash, A);
        assert!(t.elapsed().as_secs() < 3);

        let whole = format!("<item><title>One</title><link>magnet:?xt=urn:btih:{A}</link></item>");
        let f = read_feed(&rss(&[&whole, "<entry><title>Never closed", &whole.replace(A, B)]), "c", None);
        assert_eq!(f.results.iter().map(|r| r.info_hash.as_str()).collect::<Vec<_>>(), vec![A, B]);

        let row = |u: &str| rss(&[&format!(r#"<item><title>Row</title><enclosure url="{u}" type="application/x-bittorrent" /></item>"#)]);
        let base = "https://index.example/api?q=x&key=s3cret";
        assert_eq!(read_feed(&row("/dl/2.torrent?t=1"), "c", Some(base)).results[0].link.as_deref(), Some("https://index.example/dl/2.torrent?t=1"));
        assert_eq!(read_feed(&row("/dl/2.torrent?t=1"), "c", None).skipped, 1);
        assert_eq!(read_feed(&row("ftp://index.example/2.torrent"), "c", Some(base)).skipped, 1);
    }

    #[test]
    fn complaints_and_decoding() {
        let url = "https://proxy.example/api?q=x&cat=2000&key=s3cret";
        assert_eq!(
            complaint_in(r#"<?xml version="1.0" encoding="UTF-8"?><error code="100" description="Incorrect user credentials"/>"#, url),
            ": Incorrect user credentials"
        );
        assert_eq!(complaint_in(r#"<error code="100" description="No access for key s3cret"/>"#, url), ": No access for key …");
        assert_eq!(
            complaint_in(r#"<error description="Unknown key 0123456789abcdef0123"/>"#, "https://proxy.example/0123456789abcdef0123/api?q=x"),
            ": Unknown key …"
        );
        let name = [0xcfu8, 0xf0, 0xe8, 0xe2, 0xe5, 0xf2];
        let mut body = br#"<?xml version="1.0" encoding="windows-1251"?><rss><title>"#.to_vec();
        body.extend_from_slice(&name);
        body.extend_from_slice(b"</title></rss>");
        let dec = declared_encoding(&body);
        assert!(decode_text(&body, &[dec.as_deref(), None]).contains("Привет"));
        let utf = "<rss>Привет</rss>".as_bytes();
        assert_eq!(decode_text(utf, &[Some("iso-8859-1")]), "<rss>Привет</rss>");
    }
}
